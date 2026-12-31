// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! `cidx-guard holds`: the answers of a private repository, and whether they are true.
mod common;
use common::{git, Gated};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use tempfile::TempDir;

const LOCK: &str = "cflk/0123456789abcdef";
const AGE: &str = "age-encryption.org/v1\n-> X25519 something\n";

struct Forge(TempDir);
impl Forge {
    fn new() -> Self {
        Forge(TempDir::new().unwrap())
    }
    fn dir(&self, name: &str) -> PathBuf {
        self.0.path().join("own").join(format!("{name}.git"))
    }
    /// One commit with these files on `branch`; the branches of a bare repository, as on the forge.
    fn commit(&self, name: &str, branch: &str, files: &[(&str, &str)]) {
        let (dir, work) = (self.dir(name), TempDir::new().unwrap());
        if !dir.exists() {
            fs::create_dir_all(&dir).unwrap();
            git(&dir, &["init", "-q", "--bare", "-b", "main"]);
        }
        let w = work.path();
        git(w, &["init", "-q", "-b", "x"]);
        git(w, &["remote", "add", "o", dir.to_str().unwrap()]);
        let full = format!("refs/heads/{branch}");
        if !git(&dir, &["for-each-ref", &full]).trim().is_empty() {
            git(w, &["pull", "-q", "o", branch]);
        }
        for (path, text) in files {
            let p = w.join(path);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, text).unwrap();
        }
        git(w, &["add", "-A"]);
        git(
            w,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.org",
                "commit",
                "-q",
                "-m",
                "t",
            ],
        );
        git(w, &["push", "-q", "o", &format!("HEAD:{full}")]);
    }
    fn ask(&self, list: &str) -> (i32, String) {
        ask(self.0.path(), list)
    }
}

fn ask(root: &Path, list: &str) -> (i32, String) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_cidx-guard"))
        .args(["holds", "--root"])
        .arg(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .gated_spawn()
        .unwrap();
    c.stdin.take().unwrap().write_all(list.as_bytes()).unwrap();
    let out = c.wait_with_output().unwrap();
    (
        out.status.code().unwrap(),
        String::from_utf8(out.stdout).unwrap(),
    )
}

const NO: &str =
    "clean = false\nclean_why = \"letters only\"\nlocked = 0\nlocked_why = \"nothing personal\"\n";

#[test]
fn a_true_answer_is_silent_and_a_missing_one_is_an_error() {
    let f = Forge::new();
    f.commit("a", "main", &[(".holds", NO)]);
    f.commit("b", "main", &[("README.md", "x")]);
    assert_eq!(
        f.ask("own/a\n"),
        (
            0,
            "holds: 1 repositories asked, 0 of them empty, 0 without a true answer\n".into()
        )
    );
    let (code, out) = f.ask("own/a\nown/b\n");
    assert_eq!(code, 1);
    assert!(out.contains("own/b: has no .holds"), "{out}");
    assert!(!out.contains("own/a:"), "{out}");
}

#[test]
fn a_no_needs_its_reason_and_unknown_words_are_refused() {
    let f = Forge::new();
    for (name, text, want) in [
        ("a", "clean = false\nlocked = 0\nlocked_why = \"x\"\n", "clean_why"),
        ("b", "clean = false\nclean_why = \" \"\nlocked = 0\nlocked_why = \"x\"\n", "clean_why"),
        ("c", "clean = false\nclean_why = \"x\"\nlocked = 0\n", "locked_why"),
        ("d", "clean = false\nclean_why = \"x\"\nlocked = 0\nlocked_why = \"x\"\nplace = \"secret\"\n", "unknown field"),
        ("e", "clean = \"no\"\n", ".holds:"),
    ] {
        f.commit(name, "main", &[(".holds", text)]);
        let (code, out) = f.ask(&format!("own/{name}"));
        assert_eq!(code, 1);
        assert!(out.contains(want), "{name}: {out}");
        assert!(!out.contains("secret"), "a message repeats what the file says: {out}");
    }
}

#[test]
fn the_clean_version_must_exist_when_declared_and_only_then() {
    let f = Forge::new();
    let yes = NO.replace(
        "clean = false\nclean_why = \"letters only\"",
        "clean = true",
    );
    f.commit("a", "main", &[(".holds", &yes)]);
    assert!(f.ask("own/a").1.contains("and there is none"));
    // an empty one is not there yet
    fs::create_dir_all(f.dir("cln-a")).unwrap();
    git(&f.dir("cln-a"), &["init", "-q", "--bare"]);
    assert_eq!(f.ask("own/a").0, 1);
    f.commit("cln-a", "main", &[("README.md", "x")]);
    assert_eq!(f.ask("own/a").0, 0);
    f.commit("a", "main", &[(".holds", NO)]);
    assert!(f.ask("own/a").1.contains("and there is one"));
}

#[test]
fn locked_places_are_counted_and_every_version_of_them_is_encrypted() {
    let f = Forge::new();
    let one = NO.replace(
        "locked = 0\nlocked_why = \"nothing personal\"",
        "locked = 1",
    );
    f.commit("a", "main", &[(".holds", &one)]);
    assert!(f.ask("own/a").1.contains("says 1 locked, and there are 0"));
    f.commit(
        "a",
        LOCK,
        &[
            ("x/1", AGE),
            ("2", "version https://git-lfs.github.com/spec/v1\noid x\n"),
        ],
    );
    // a branch that only looks similar is none of cflk's
    f.commit("a", "cflk/notes", &[("1", "open")]);
    assert_eq!(f.ask("own/a").0, 0, "{}", f.ask("own/a").1);
    // a file that was open in an old version stays readable there, whatever stands in it today
    f.commit("a", LOCK, &[("hidden-name", "an open letter")]);
    f.commit("a", LOCK, &[("hidden-name", AGE)]);
    let (code, out) = f.ask("own/a");
    assert_eq!(code, 1);
    assert!(
        out.contains("1 files in its locked branches are not encrypted"),
        "{out}"
    );
    assert!(
        !out.contains("hidden-name") && !out.contains("0123456789abcdef"),
        "names a place: {out}"
    );
}

#[test]
fn empty_repositories_wait_and_what_cannot_be_judged_is_red() {
    let f = Forge::new();
    fs::create_dir_all(f.dir("new")).unwrap();
    git(&f.dir("new"), &["init", "-q", "--bare"]);
    assert_eq!(f.ask("own/new").0, 0);
    // An organisation's profile is a repository like any other.
    fs::create_dir_all(f.dir(".github")).unwrap();
    git(&f.dir(".github"), &["init", "-q", "--bare"]);
    assert_eq!(f.ask("own/.github").0, 0);
    for odd in [
        "own/gone",
        "../own/new",
        "own",
        "own/",
        "own/..",
        "own/new/x",
    ] {
        assert_eq!(f.ask(odd).0, 1, "{odd}");
    }
    assert_eq!(f.ask("").0, 1, "an empty list is no proof");
    fs::create_dir_all(f.dir("broken")).unwrap();
    assert!(f.ask("own/broken").1.contains("cannot be read"));
}
