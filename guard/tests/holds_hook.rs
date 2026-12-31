// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! `holds` as a hook: a push to the default branch of a private repository brings a true `.holds`, or is refused.

mod common;
use common::*;
use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::os::unix::fs::symlink;
use std::process::Command;

const MAIN: &str = "refs/heads/main";
const LOCK: &str = "refs/heads/cflk/0123456789abcdef";
/// Nobody listens here: whoever asks gets no answer.
const NOBODY: &str = "127.0.0.1:1";
const NO: &str =
    "clean = false\nclean_why = \"letters only\"\nlocked = 0\nlocked_why = \"nothing personal\"";
const ONE_LOCKED: &str = "clean = false\nclean_why = \"letters only\"\nlocked = 1";

/// A forge that answers every question with this status, as long as the test runs.
fn answers(status: &'static str) -> String {
    let forge = TcpListener::bind("127.0.0.1:0").unwrap();
    let at = forge.local_addr().unwrap().to_string();
    std::thread::spawn(move || {
        for asked in forge.incoming() {
            let mut asked = asked.unwrap();
            let mut question = [0; 512];
            let n = asked.read(&mut question).unwrap();
            let question = String::from_utf8_lossy(&question[..n]).into_owned();
            let known = question.starts_with("GET /api/v1/repos/org/repo HTTP/1.0\r\n");
            let status = if known {
                status
            } else {
                "500 Another question"
            };
            write!(asked, "HTTP/1.0 {status}\r\n\r\n{{}}").unwrap();
        }
    });
    at
}

fn judged(f: &Forge, updates: &str, forge: &str) -> Outcome {
    f.run(bin(), "holds", updates, &[("GUARD_FORGE", forge)])
}

fn push(f: &Forge, files: &[(&str, &str)], forge: &str) -> Outcome {
    let c = f.commit(&f.base, "change", files);
    judged(f, &format!("{} {c} {MAIN}", f.base), forge)
}

#[test]
fn a_true_answer_passes_and_the_forge_is_not_even_asked() {
    let o = push(&Forge::new(), &[(".holds", NO)], NOBODY);
    assert_eq!((o.code, o.stderr.as_str()), (0, ""));
}

#[test]
fn a_private_repository_without_a_true_answer_is_refused_and_told_what_to_write() {
    let f = Forge::new();
    let private = answers("404 Not Found");
    for (text, says) in [
        (None, "this repository has no .holds"),
        (
            Some("clean = true\nlocked = 0\nlocked_why = \"x\""),
            "there is none",
        ),
        (Some(ONE_LOCKED), "says 1 locked, and there are 0"),
        (
            Some("clean = false\nlocked = 0\nlocked_why = \"x\""),
            "has a .holds that does not hold: clean = false needs its reason",
        ),
    ] {
        let files: Vec<_> = text.map(|t| (".holds", t)).into_iter().collect();
        let o = push(&f, &files, &private);
        assert_eq!(o.code, 1, "{text:?} passed");
        assert!(o.stderr.contains(says), "{text:?}: {}", o.stderr);
        assert!(o.stderr.contains("clean_why ="), "no help: {}", o.stderr);
    }
}

#[test]
fn a_public_repository_needs_no_answer_and_without_an_answer_from_the_forge_nothing_passes() {
    let f = Forge::new();
    assert_eq!(push(&f, &[], &answers("200 OK")).code, 0);
    for silent in [NOBODY.to_string(), answers("502 Bad Gateway")] {
        let o = push(&f, &[], &silent);
        assert_eq!(o.code, 1);
        assert!(o.stderr.contains("could not judge"), "{}", o.stderr);
    }
}

#[test]
fn only_the_default_branch_is_judged() {
    let f = Forge::new();
    let c = f.commit(&f.base, "change", &[("a", "x")]);
    for update in [
        format!("{ZERO} {c} refs/heads/side"),
        format!("{ZERO} {c} refs/tags/v1"),
        format!("{} {ZERO} {MAIN}", f.base),
        format!("{ZERO} {c} {LOCK}"),
    ] {
        assert_eq!(judged(&f, &update, NOBODY).code, 0, "{update}");
    }
    // whatever it is called
    git(&f.bare, &["symbolic-ref", "HEAD", "refs/heads/trunk"]);
    let private = answers("404 Not Found");
    let main = format!("{} {c} {MAIN}", f.base);
    let trunk = format!("{ZERO} {c} refs/heads/trunk");
    assert_eq!(judged(&f, &main, &private).code, 0);
    assert_eq!(judged(&f, &trunk, &private).code, 1);
}

#[test]
fn a_clean_version_and_a_wiki_declare_nothing() {
    for name in ["cln-repo.git", "repo.wiki.git"] {
        let mut f = Forge::new();
        let to = f.bare.with_file_name(name);
        fs::rename(&f.bare, &to).unwrap();
        f.bare = to;
        assert_eq!(push(&f, &[], NOBODY).code, 0, "{name}");
    }
}

#[test]
fn what_is_locked_counts_as_it_is_after_the_push() {
    let f = Forge::new();
    let private = answers("404 Not Found");
    // a locked branch has no common past with main
    let place = |file: &str, text: &str| {
        f.commit(&f.base, "place", &[(file, text)]);
        git(&f.work, &["rm", "-q", "--cached", "README"]);
        let tree = git(&f.work, &["write-tree"]);
        let c = git(&f.work, &["commit-tree", "-m", "place", &tree]);
        f.objects(&c);
        c
    };
    let sealed = place("letter", "age-encryption.org/v1");
    let opened = place("letter", "an open letter");
    let one = f.commit(&f.base, "one", &[(".holds", ONE_LOCKED)]);
    let none = f.commit(&f.base, "none", &[(".holds", NO)]);
    let main = |c: &str| format!("{} {c} {MAIN}", f.base);
    // the locked place and its number come together
    let both = format!("{}\n{ZERO} {sealed} {LOCK}", main(&one));
    assert_eq!(judged(&f, &both, NOBODY).code, 0);
    assert_eq!(judged(&f, &main(&one), &private).code, 1);
    // and go together
    git(&f.bare, &["update-ref", LOCK, &sealed]);
    assert_eq!(judged(&f, &main(&one), NOBODY).code, 0);
    assert_eq!(judged(&f, &main(&none), &private).code, 1);
    let away = format!("{}\n{sealed} {ZERO} {LOCK}", main(&none));
    assert_eq!(judged(&f, &away, NOBODY).code, 0);
    // an open file in a locked place is named by number only
    let open = format!("{}\n{sealed} {opened} {LOCK}", main(&one));
    let o = judged(&f, &open, &private);
    assert_eq!(o.code, 1);
    assert!(
        o.stderr.contains("has 1 open files in its locked branches"),
        "{}",
        o.stderr
    );
    for name in ["letter", "0123456789abcdef"] {
        assert!(!o.stderr.contains(name), "names a place: {}", o.stderr);
    }
}

/// With a real `git push`: git names the pushed repository to the hook by variables, and its new objects wait elsewhere.
#[test]
fn a_real_push_is_judged_the_same_way() {
    let f = Forge::new();
    let hooks = f.bare.join("hooks");
    fs::create_dir_all(&hooks).unwrap();
    copy_exec(bin().as_ref(), &f.guard.join("cidx-guard"));
    write_exec(
        &hooks.join("pre-receive"),
        "#!/bin/sh\nexec \"${0%/*}/holds\"\n",
    );
    symlink(f.guard.join("cidx-guard"), hooks.join("holds")).unwrap();
    let private = answers("404 Not Found");
    let real = |c: &str| {
        let out = Command::new("git")
            .arg("-C")
            .arg(&f.work)
            .args(["push", f.bare.to_str().unwrap(), &format!("{c}:{MAIN}")])
            .env("GUARD_FORGE", &private)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .gated_output()
            .unwrap();
        let said = String::from_utf8_lossy(&out.stderr).into_owned();
        (out.status.success(), said)
    };
    let on_work = |parent: &str, files: &[(&str, &str)]| {
        git(&f.work, &["reset", "-q", "--hard", parent]);
        for (path, text) in files {
            fs::write(f.work.join(path), format!("{text}\n")).unwrap();
        }
        git(&f.work, &["add", "-A"]);
        git(&f.work, &["commit", "-q", "-m", "change"]);
        git(&f.work, &["rev-parse", "HEAD"])
    };
    let (ok, said) = real(&on_work(&f.base, &[("a", "x")]));
    assert!(!ok && said.contains("has no .holds"), "{said}");
    let answered = on_work(&f.base, &[(".holds", NO)]);
    let (ok, said) = real(&answered);
    assert!(ok, "{said}");
    // the clean version appears beside it: the answer grew old
    let clean = f.bare.with_file_name("cln-repo.git");
    let from = f.work.to_str().unwrap();
    git(
        &f.work,
        &["clone", "-q", "--bare", from, clean.to_str().unwrap()],
    );
    let (ok, said) = real(&on_work(&answered, &[("b", "x")]));
    assert!(!ok && said.contains("and there is one"), "{said}");
    let yes = NO.replace(
        "clean = false\nclean_why = \"letters only\"",
        "clean = true",
    );
    let (ok, said) = real(&on_work(&answered, &[(".holds", &yes)]));
    assert!(ok, "{said}");
}
