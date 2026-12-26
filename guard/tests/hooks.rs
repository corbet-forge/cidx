// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! A hook that cannot judge must reject. Each case breaks one thing and expects a refusal that
//! says so; the same push without the break is accepted.

mod common;
use common::*;

#[test]
fn a_clean_push_is_accepted_by_every_hook() {
    let f = Forge::new();
    let c = f.commit(&f.base, "a change", &[("a.txt", "hello")]);
    let list = f.guard.join("forbidden-commits.list");
    std::fs::write(&list, "# none\n").unwrap();
    for hook in ["secret-scan", "ai-attribution", "credential-paths"] {
        let o = f.hook(hook, &c, "refs/heads/main");
        assert_eq!(o.code, 0, "{hook}: {}", o.stderr);
    }
}

#[test]
fn secret_scan_rejects_a_rule_line_with_fewer_than_three_fields() {
    let f = Forge::new();
    let c = f.commit(&f.base, "x", &[("a.txt", "hello")]);
    f.edit_policy("aws-key token (AKIA|ASIA)[0-9A-Z]{16}", "aws-key token");
    let o = f.hook("secret-scan", &c, "refs/heads/main");
    assert_eq!(o.code, 1);
    assert!(
        o.stderr.contains("could not run") && o.stderr.contains("fewer than three fields"),
        "{}",
        o.stderr
    );
}

#[test]
fn secret_scan_rejects_a_rule_with_an_unknown_class() {
    let f = Forge::new();
    let c = f.commit(&f.base, "x", &[("a.txt", "hello")]);
    f.edit_policy("aws-key token ", "aws-key tokn ");
    let o = f.hook("secret-scan", &c, "refs/heads/main");
    assert_eq!(o.code, 1);
    assert!(o.stderr.contains("unknown class 'tokn'"), "{}", o.stderr);
}

#[test]
fn secret_scan_rejects_a_rule_with_an_escape_that_would_never_fire() {
    let f = Forge::new();
    let c = f.commit(&f.base, "x", &[("a.txt", "hello")]);
    f.edit_policy("aws-key token (AKIA", "aws-key token \\s(AKIA");
    let o = f.hook("secret-scan", &c, "refs/heads/main");
    assert_eq!(o.code, 1);
    assert!(
        o.stderr.contains("could not run") && o.stderr.contains("not supported"),
        "{}",
        o.stderr
    );
}

#[test]
fn secret_scan_rejects_a_file_name_pattern_with_an_unknown_escape() {
    let f = Forge::new();
    let c = f.commit(&f.base, "x", &[("a.txt", "hello")]);
    f.edit_policy("secret_path_ok='/", "secret_path_ok='\\</");
    let o = f.hook("secret-scan", &c, "refs/heads/main");
    assert_eq!(o.code, 1);
    assert!(o.stderr.contains("not supported"), "{}", o.stderr);
}

#[test]
fn ai_attribution_rejects_when_its_pattern_has_an_unknown_escape() {
    let f = Forge::new();
    let c = f.commit(&f.base, "x", &[("a.txt", "hello")]);
    f.edit_policy("ai_pat='", "ai_pat='\\w");
    let o = f.hook("ai-attribution", &c, "refs/heads/main");
    assert_eq!(o.code, 1);
    assert!(
        o.stderr.contains("cannot read its patterns"),
        "{}",
        o.stderr
    );
}

#[test]
fn the_valid_rules_still_catch_a_token() {
    let f = Forge::new();
    let c = f.commit(&f.base, "x", &[("a.txt", &format!("k = {}", fake_token()))]);
    assert_eq!(f.hook("secret-scan", &c, "refs/heads/main").code, 1);
}

/// A push of many commits: the old hook read the first 2000 of them and let the rest pass.
#[test]
fn ai_attribution_reads_every_new_commit_beyond_two_thousand() {
    let f = Forge::new();
    let work = f.work.to_str().unwrap().to_string();
    // build 2105 commits with one fast-import stream; the oldest one carries it, which rev-list lists last
    let mut stream = String::new();
    let trailer = format!(
        "a change\n\nCo-Authored-By: {} <noreply@example.invalid>",
        ai_name()
    );
    let n = 2105;
    for i in 1..=n {
        let msg = if i == 1 {
            trailer.clone()
        } else {
            format!("c{i}")
        };
        stream.push_str(&format!(
            "commit refs/heads/many\ncommitter t <t@example.invalid> {} +0000\ndata {}\n{msg}\n",
            1_700_000_000 + i,
            msg.len()
        ));
        if i == 1 {
            stream.push_str(&format!("from {}\n", f.base));
        }
    }
    stream.push_str("done\n");
    run_with_stdin(&work, &["fast-import", "--done", "--quiet"], &stream);
    let tip = git(&f.work, &["rev-parse", "refs/heads/many"]);
    f.objects(&tip);
    let o = f.hook("ai-attribution", &tip, "refs/heads/main");
    assert_eq!(o.code, 1, "{}", o.stderr);
    assert!(o.stderr.contains("AI attribution"), "{}", o.stderr);
}

#[test]
fn ai_attribution_rejects_when_it_cannot_read_the_new_commits() {
    let f = Forge::new();
    // a new tip whose objects are not in the repository: git cannot list its commits
    let missing = "1234567890123456789012345678901234567890";
    let o = f.hook("ai-attribution", missing, "refs/heads/main");
    assert_eq!(o.code, 1, "{}", o.stderr);
    assert!(o.stderr.contains("could not run git"), "{}", o.stderr);
}

#[test]
fn ai_attribution_accepts_a_tag_of_a_tree() {
    let f = Forge::new();
    let tree = git(&f.work, &["rev-parse", "HEAD^{tree}"]);
    f.objects_of(&tree);
    let o = f.hook("ai-attribution", &tree, "refs/tags/t");
    assert_eq!(o.code, 0, "{}", o.stderr);
}

/// An annotated tag of a TREE: no commit, the old hook let it pass without a look.
fn tag_of_tree(f: &Forge, tree: &str) -> String {
    let body = format!(
        "object {tree}\ntype tree\ntag t\ntagger t <t@example.invalid> 1700000000 +0000\n\nm\n"
    );
    let tag = git_stdin(&f.work, &["mktag"], &body);
    git(
        &f.bare,
        &[
            "fetch",
            "-q",
            f.work.to_str().unwrap(),
            &format!("{tag}:refs/scratch/t"),
        ],
    );
    git(&f.bare, &["update-ref", "-d", "refs/scratch/t"]);
    tag
}

#[test]
fn credential_paths_judges_an_annotated_tag_of_a_tree() {
    let f = Forge::new();
    let c = f.commit(&f.base, "oops", &[(".runner-credentials/token", "x")]);
    let tree = git(&f.work, &["rev-parse", &format!("{c}^{{tree}}")]);
    let tag = tag_of_tree(&f, &tree);
    let o = f.hook("credential-paths", &tag, "refs/tags/t");
    assert_eq!(o.code, 1, "{}", o.stderr);
    assert!(
        o.stderr.contains("runner credential directory"),
        "{}",
        o.stderr
    );
    // a tag of a clean tree passes
    let clean = git(&f.work, &["rev-parse", &format!("{}^{{tree}}", f.base)]);
    let tag = tag_of_tree(&f, &clean);
    assert_eq!(f.hook("credential-paths", &tag, "refs/tags/t").code, 0);
}

#[test]
fn credential_paths_rejects_when_it_cannot_read_the_new_tip() {
    let f = Forge::new();
    let o = f.hook(
        "credential-paths",
        "1234567890123456789012345678901234567890",
        "refs/heads/main",
    );
    assert_eq!(o.code, 1, "{}", o.stderr);
    assert!(o.stderr.contains("could not run git"), "{}", o.stderr);
}

#[test]
fn forbidden_commits_rejects_when_its_list_is_missing() {
    let f = Forge::new();
    let c = f.commit(&f.base, "a change", &[("a.txt", "hello")]);
    let missing = f.guard.join("no-such.list");
    let o = f.run(
        bin(),
        "forbidden-commits",
        &format!("{} {c} refs/heads/main", f.base),
        &[("GUARD_FORBIDDEN_LIST", missing.to_str().unwrap())],
    );
    assert_eq!(o.code, 1, "{}", o.stderr);
    assert!(o.stderr.contains("cannot read its list"), "{}", o.stderr);
    // with the list present and empty of this repository the same push is accepted
    std::fs::write(f.guard.join("empty.list"), "# none\n").unwrap();
    let ok = f.run(
        bin(),
        "forbidden-commits",
        &format!("{} {c} refs/heads/main", f.base),
        &[(
            "GUARD_FORBIDDEN_LIST",
            f.guard.join("empty.list").to_str().unwrap(),
        )],
    );
    assert_eq!(ok.code, 0, "{}", ok.stderr);
}

#[test]
fn forbidden_commits_refuses_a_push_whose_history_it_cannot_walk() {
    let f = Forge::new();
    let old = f.commit(&f.base, "the old history", &[("a.txt", "one")]);
    let middle = f.commit(&f.base, "a change", &[("b.txt", "two")]);
    let tip = f.commit(&middle, "another", &[("c.txt", "three")]);
    git(
        &f.work,
        &[
            "push",
            "-q",
            f.bare.to_str().unwrap(),
            &format!("{old}:refs/heads/old"),
            &format!("{tip}:refs/heads/next"),
        ],
    );
    let list = f.guard.join("forbidden.list");
    std::fs::write(&list, format!("org/repo {old}\n")).unwrap();
    let env = [("GUARD_FORBIDDEN_LIST", list.to_str().unwrap())];
    let push = format!("{} {tip} refs/heads/main", f.base);
    let ok = f.run(bin(), "forbidden-commits", &push, &env);
    assert_eq!(ok.code, 0, "{}", ok.stderr);
    // the commit between the tip and the root is gone: git cannot say whether the old one is an ancestor
    let gone = find_object(&f.bare, &middle);
    std::fs::remove_file(gone).unwrap();
    let o = f.run(bin(), "forbidden-commits", &push, &env);
    assert_eq!(o.code, 1, "{}", o.stderr);
    assert!(o.stderr.contains("cannot be judged"), "{}", o.stderr);
}

/// The loose object of `oid` in a bare repository.
fn find_object(bare: &std::path::Path, oid: &str) -> std::path::PathBuf {
    bare.join("objects").join(&oid[..2]).join(&oid[2..])
}
