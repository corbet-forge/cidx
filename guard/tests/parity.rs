// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! What the old shell hooks refused under BusyBox, the image the forge runs, and the program let
//! pass, or judged differently. Each test is one such push.

mod common;
use common::*;

use std::fs;
use std::path::Path;

/// A commit whose message is exactly these bytes (`git commit` would tidy them), present in the
/// bare repository without a ref.
fn commit_with_message(f: &Forge, message: &str) -> String {
    let tree = git(&f.work, &["rev-parse", &format!("{}^{{tree}}", f.base)]);
    let body = format!(
        "tree {tree}\nparent {}\nauthor t <t@example.invalid> 1700000000 +0000\ncommitter t <t@example.invalid> 1700000000 +0000\n\n{message}",
        f.base
    );
    let sha = git_stdin(
        &f.work,
        &["hash-object", "-t", "commit", "-w", "--stdin"],
        &body,
    );
    f.objects(&sha);
    sha
}

fn trailer() -> String {
    format!("Co-Authored-By: {} <x@example.invalid>", ai_name())
}

#[test]
fn a_control_byte_in_a_message_hides_nothing_after_it() {
    let f = Forge::new();
    for byte in ['\u{1}', '\u{2}', '\u{3}', '\u{1f}'] {
        let c = commit_with_message(&f, &format!("work {byte}\n\n{}\n", trailer()));
        let o = f.hook("ai-attribution", &c, "refs/heads/main");
        assert_eq!(o.code, 1, "{byte:?}: {}", o.stderr);
        assert!(o.stderr.contains(&c), "the commit is named: {}", o.stderr);
    }
}

/// A ref name is bytes. One that is not UTF-8 must neither block every push of its repository
/// nor hide the commits it holds from the question of what is new.
#[test]
fn a_ref_name_that_is_not_utf8_blocks_nothing_and_still_counts() {
    let f = Forge::new();
    let old = commit_with_message(&f, &format!("imported\n\n{}\n", trailer()));
    let mut packed = b"# pack-refs with: peeled fully-peeled sorted \n".to_vec();
    packed.extend_from_slice(old.as_bytes());
    packed.extend_from_slice(b" refs/heads/caf\xe9\n");
    fs::write(Path::new(&f.bare).join("packed-refs"), packed).unwrap();
    let clean = f.commit(&f.base, "a change", &[("a.txt", "hello")]);
    let o = f.hook("ai-attribution", &clean, "refs/heads/main");
    assert_eq!(o.code, 0, "{}", o.stderr);
    // what that branch already holds is not new
    let on_top = f.commit(&old, "another change", &[("b.txt", "hello")]);
    let o = f.hook("ai-attribution", &on_top, "refs/heads/main");
    assert_eq!(o.code, 0, "{}", o.stderr);
}

/// More refs than a command line holds: they reach git on its standard input.
#[test]
fn very_many_refs_do_not_stop_the_check() {
    let f = Forge::new();
    let mut packed = String::from("# pack-refs with: peeled fully-peeled sorted \n");
    for n in 0..60_000 {
        packed.push_str(&format!("{} refs/tags/release-candidate-{n:07}\n", f.base));
    }
    fs::write(f.bare.join("packed-refs"), packed).unwrap();
    let clean = f.commit(&f.base, "a change", &[("a.txt", "hello")]);
    let o = f.hook("ai-attribution", &clean, "refs/heads/topic");
    assert_eq!(o.code, 0, "{}", o.stderr);
    let marked = commit_with_message(&f, &format!("work\n\n{}\n", trailer()));
    let o = f.hook("ai-attribution", &marked, "refs/heads/topic");
    assert_eq!(o.code, 1, "{}", o.stderr);
}

fn refused_with_allow(allow: &str) {
    let f = Forge::new();
    let token = fake_token();
    let c = f.commit(
        &f.base,
        "x",
        &[(".push-guard-allow", allow), ("a.txt", &token)],
    );
    let o = f.hook("secret-scan", &c, "refs/heads/main");
    assert_eq!(o.code, 1, "{allow:?}: {}", o.stderr);
}

#[test]
fn an_allow_line_splits_on_blanks_and_tabs_only() {
    refused_with_allow("a.txt\r");
    refused_with_allow("a.txt aws-key\r");
    refused_with_allow("a.txt\u{a0}aws-key");
    refused_with_allow("*.txt\u{3000}aws-key");
}

#[test]
fn a_declared_commit_is_one_whole_line() {
    let f = Forge::new();
    let c = f.commit(&f.base, "x", &[("a.txt", &fake_token())]);
    let list = f.guard.join("secret-scan-allow.list");
    for text in [format!("{c}\r\n"), format!("{c} \n"), format!(" {c}\n")] {
        fs::write(&list, &text).unwrap();
        let o = f.hook("secret-scan", &c, "refs/heads/main");
        assert_eq!(o.code, 1, "{text:?}: {}", o.stderr);
    }
    fs::write(&list, format!("# declared\n{c}\n")).unwrap();
    assert_eq!(f.hook("secret-scan", &c, "refs/heads/main").code, 0);
}

#[test]
fn a_moved_line_with_a_carriage_return_waives_nothing() {
    let f = Forge::new();
    let token = fake_token();
    let c = f.commit(&f.base, "x", &[("a.txt", &token)]);
    let source = f.bare.parent().unwrap().join("src.git");
    git(
        f.tmp.path(),
        &["init", "-q", "--bare", source.to_str().unwrap()],
    );
    git(
        &f.work,
        &[
            "push",
            "-q",
            source.to_str().unwrap(),
            &format!("{c}:refs/heads/main"),
        ],
    );
    let list = f.guard.join("moved-from.list");
    fs::write(&list, format!("org/repo org/src {c}\r\n")).unwrap();
    assert_eq!(f.hook("secret-scan", &c, "refs/heads/main").code, 1);
    fs::write(&list, format!("org/repo org/src {c}\n")).unwrap();
    assert_eq!(f.hook("secret-scan", &c, "refs/heads/main").code, 0);
}

#[test]
fn a_unicode_space_before_an_attribution_line_counts_as_space() {
    let f = Forge::new();
    for space in ['\u{85}', '\u{2003}', '\u{2028}', '\u{205f}', '\u{3000}'] {
        let c = commit_with_message(&f, &format!("work\n\n{space}{}\n", trailer()));
        let o = f.hook("ai-attribution", &c, "refs/heads/main");
        assert_eq!(o.code, 1, "{space:?}: {}", o.stderr);
    }
}

#[test]
fn unicode_spaces_count_in_the_keyword_rule_and_after_a_secret_kind() {
    let f = Forge::new();
    let line = ["pass", "word\u{3000}=\u{2003}", "Zq8xK2mPv9", "LrT4wYh7Nc"].concat();
    let c = f.commit(
        &f.base,
        "x",
        &[("a.txt", &line), ("secrets.yaml", "kind: Secret\u{3000}")],
    );
    let o = f.hook("secret-scan", &c, "refs/heads/main");
    assert!(
        o.stderr.contains("[generic-secret] a.txt:1"),
        "{}",
        o.stderr
    );
    assert!(
        o.stderr
            .contains("[unencrypted-secrets-yaml] secrets.yaml:1"),
        "{}",
        o.stderr
    );
}

/// `ab+?c` is "a, then b one or more times or not at all, then c" to grep and awk, and "a, one or
/// more b as few as possible, c" to the program's engine; `(?i)` is an error to grep and a flag
/// to the engine. A pattern that would change its meaning refuses the push instead.
#[test]
fn a_stacked_quantifier_refuses_the_push() {
    for rule in ["qqq-ab+?c", "qqq-b*?c", "qqq-b{2}?c", "qqq-b?+c", "(?i)qqq"] {
        let f = Forge::new();
        let c = f.commit(&f.base, "x", &[("a.txt", "qqq-ac")]);
        f.edit_policy(
            "aws-key token (AKIA|ASIA)[0-9A-Z]{16}",
            &format!("aws-key token {rule}"),
        );
        let o = f.hook("secret-scan", &c, "refs/heads/main");
        assert_eq!(o.code, 1, "{rule}: {}", o.stderr);
        assert!(o.stderr.contains("could not run"), "{rule}: {}", o.stderr);
    }
}

/// The forge's awk ended a record at a NUL byte (git shows such a file as text when the NUL comes
/// after its first 8000 bytes): a marker or `ENC[` behind one was never seen, and only the part
/// before it counted toward the length of a keyword line.
#[test]
fn nothing_behind_a_nul_byte_waives_a_finding() {
    let f = Forge::new();
    let filler = "word\n".repeat(2000);
    let token = fake_token();
    let keyword = ["pass", "word: Zq8xK2mPv9", "LrT4wYh7Nc"].concat();
    let marker = ["push-guard", ": allow"].concat();
    let content = format!(
        "{filler}{token}\0 # {marker} x\n{keyword}\0{}\n",
        "y".repeat(600)
    );
    let yaml = format!("{}data: 1\0 ENC[x]", "a: 1\n".repeat(2000));
    let c = f.commit(
        &f.base,
        "x",
        &[("a.txt", &content), ("secrets.yaml", &yaml)],
    );
    let o = f.hook("secret-scan", &c, "refs/heads/main");
    assert_eq!(o.code, 1, "{}", o.stderr);
    for found in [
        "[aws-key] a.txt:2001",
        "[generic-secret] a.txt:2002",
        "[unencrypted-secrets-yaml] secrets.yaml:1",
    ] {
        assert!(o.stderr.contains(found), "{found}: {}", o.stderr);
    }
}

/// A commit that turns the link `name` into a regular file with `content`; its objects reach the bare repository.
fn link_becomes_file(f: &Forge, name: &str, content: &str) -> (String, String) {
    git(&f.work, &["reset", "-q", "--hard", &f.base]);
    let full = f.work.join(name);
    fs::create_dir_all(full.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink("README", &full).unwrap();
    git(&f.work, &["add", "-A"]);
    git(&f.work, &["commit", "-q", "-m", "a link"]);
    let linked = git(&f.work, &["rev-parse", "HEAD"]);
    fs::remove_file(&full).unwrap();
    fs::write(&full, format!("{content}\n")).unwrap();
    git(&f.work, &["add", "-A"]);
    git(&f.work, &["commit", "-q", "-m", "a file"]);
    let changed = git(&f.work, &["rev-parse", "HEAD"]);
    f.objects(&changed);
    (linked, changed)
}

#[test]
fn a_link_that_becomes_a_file_is_scanned() {
    let f = Forge::new();
    let (_, c) = link_becomes_file(&f, "a.txt", &fake_token());
    let o = f.hook("secret-scan", &c, "refs/heads/main");
    assert_eq!(o.code, 1, "{}", o.stderr);
    assert!(o.stderr.contains("a.txt:1"), "{}", o.stderr);
    let (_, clean) = link_becomes_file(&f, "a.txt", "hello");
    let o = f.hook("secret-scan", &clean, "refs/heads/main");
    assert_eq!(o.code, 0, "{}", o.stderr);
}

#[test]
fn a_link_that_becomes_a_file_in_a_credential_directory_is_refused() {
    let f = Forge::new();
    let (linked, c) = link_becomes_file(&f, ".ci-credentials/key", "hello");
    // the commit with the link alone is refused as an added file; judge the change by itself
    git(&f.bare, &["update-ref", "refs/heads/linked", &linked]);
    let o = f.hook("credential-paths", &c, "refs/heads/main");
    assert_eq!(o.code, 1, "{}", o.stderr);
    assert!(o.stderr.contains(".ci-credentials/key"), "{}", o.stderr);
}

#[test]
fn a_name_with_a_space_or_a_quotation_mark_hides_no_file_name() {
    let f = Forge::new();
    for name in [
        "my dir/.env",
        "a\"b/.env",
        "a\\b/.env",
        "a b\"c/.env",
        "a\nb/.env",
    ] {
        let c = f.commit(&f.base, "x", &[(name, "hello")]);
        let o = f.hook("secret-scan", &c, "refs/heads/main");
        assert_eq!(o.code, 1, "{name:?}: {}", o.stderr);
        assert!(
            o.stderr.contains("secret-file-name"),
            "{name:?}: {}",
            o.stderr
        );
    }
}

#[test]
fn a_quoted_name_hides_nothing_in_a_credential_directory() {
    let f = Forge::new();
    for name in [
        ".ci-credentials/a\"b",
        ".ci-credentials/a\\b",
        ".ci-credentials/a b",
        ".ci-credentials/a\nb",
        "x\"y/.ci-credentials/z",
    ] {
        let c = f.commit(&f.base, "x", &[(name, "hello")]);
        let o = f.hook("credential-paths", &c, "refs/heads/main");
        assert_eq!(o.code, 1, "{name:?}: {}", o.stderr);
        // the same names in a tagged tree
        let tree = git(&f.work, &["rev-parse", &format!("{c}^{{tree}}")]);
        f.objects_of(&tree);
        let o = f.hook("credential-paths", &tree, "refs/tags/t");
        assert_eq!(o.code, 1, "tree {name:?}: {}", o.stderr);
    }
}

#[test]
fn an_ordinary_file_with_a_space_or_a_quotation_mark_passes() {
    let f = Forge::new();
    for name in [
        "my dir/notes.txt",
        "say \"hello\".txt",
        "back\\slash",
        "a b",
    ] {
        let c = f.commit(&f.base, "x", &[(name, "hello")]);
        for hook in ["secret-scan", "credential-paths"] {
            let o = f.hook(hook, &c, "refs/heads/main");
            assert_eq!(o.code, 0, "{hook} {name:?}: {}", o.stderr);
        }
    }
}

/// The finding names the file as it is, so that the waiver a pusher writes for it matches.
#[test]
fn a_waiver_matches_the_name_as_it_is() {
    let f = Forge::new();
    let c = f.commit(
        &f.base,
        "x",
        &[
            (".push-guard-allow", "my*/.env secret-file-name"),
            ("my dir/.env", "hello"),
        ],
    );
    let o = f.hook("secret-scan", &c, "refs/heads/main");
    assert_eq!(o.code, 0, "{}", o.stderr);
}
