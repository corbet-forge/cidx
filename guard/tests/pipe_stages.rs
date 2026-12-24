// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! Every pipe stage of the old shell hooks, with the left stage failing.
//!
//! The old hooks (`ai-attribution`, `credential-paths`, `secret-scan`, `forbidden-commits`) ran
//! under plain `sh` with no `pipefail`: a pipeline's status was its LAST stage, so a failing
//! `git rev-list | head`, `git rev-list | git diff-tree | awk` or `git for-each-ref | grep` left
//! the hook with an empty list and an accepted push. The program refuses instead of judging
//! nothing (the hooks' own rule: a guard that cannot read what it must judge fails closed); the
//! one stage whose old status was also the verdict, `git rev-list --objects | awk` of the moved
//! history waiver, keeps the old result: no waiver, the refusal stands.
//!
//! Each test puts a `git` stub in front of the real one. It fails the named verbs and runs
//! everything else through the real git, so exactly one stage of one pipeline fails. The stub
//! uses POSIX shell builtins only and its directory comes before the inherited PATH.

mod common;

use std::path::{Path, PathBuf};

use common::{bin, fake_token, git, write_exec, Forge, Outcome};

/// The real `git` on the inherited PATH.
fn real_git() -> PathBuf {
    let path = std::env::var("PATH").unwrap_or_default();
    path.split(':')
        .map(|d| Path::new(d).join("git"))
        .find(|p| p.is_file())
        .expect("git is on the PATH")
}

/// A directory holding a `git` that exits 128 when its argument list matches `pattern` (a shell
/// `case` pattern over ` $* `) and is the real git otherwise; returns the PATH to hand the hook.
fn failing_git(f: &Forge, pattern: &str) -> String {
    let dir = f.tmp.path().join("stub");
    std::fs::create_dir_all(&dir).unwrap();
    write_exec(
        &dir.join("git"),
        &format!(
            "#!/usr/bin/env sh\ncase \" $* \" in\n  {pattern}) exit 128 ;;\nesac\nexec {} \"$@\"\n",
            real_git().display()
        ),
    );
    format!(
        "{}:{}",
        dir.display(),
        std::env::var("PATH").unwrap_or_default()
    )
}

fn hook_with(f: &Forge, hook: &str, new: &str, path: &str) -> Outcome {
    f.run(
        bin(),
        hook,
        &format!("{} {new} refs/heads/main", f.base),
        &[("PATH", path)],
    )
}

fn assert_refused_not_judged(o: &Outcome) {
    assert_eq!(o.code, 1, "{}", o.stderr);
    assert!(o.stderr.contains("could not run git"), "{}", o.stderr);
}

#[test]
fn ai_attribution_refuses_when_listing_the_refs_fails() {
    // old: `base_refs=$(git for-each-ref ... | grep -vE ...)`; a failing left stage left it empty
    let f = Forge::new();
    let c = f.commit(&f.base, "a change", &[("a.txt", "hello")]);
    assert_eq!(f.hook("ai-attribution", &c, "refs/heads/main").code, 0);
    let path = failing_git(&f, "*\" for-each-ref \"*");
    assert_refused_not_judged(&hook_with(&f, "ai-attribution", &c, &path));
}

#[test]
fn ai_attribution_refuses_when_listing_the_new_commits_fails() {
    // old: `for c in $(git rev-list "$new" --not $base_refs | head -2000)`: no commit, no check
    let f = Forge::new();
    let c = f.commit(&f.base, "a change", &[("a.txt", "hello")]);
    let path = failing_git(&f, "*\" rev-list \"*");
    assert_refused_not_judged(&hook_with(&f, "ai-attribution", &c, &path));
}

#[test]
fn ai_attribution_refuses_when_reading_a_commit_fails() {
    // old: `git log -1 --format=... "$c" | grep -qiE "$pat"`: a failing git log read as "no match"
    let f = Forge::new();
    let attributed = format!(
        "a change\n\nCo-Authored-By: {} <noreply@example.invalid>",
        common::ai_name()
    );
    let c = f.commit(&f.base, &attributed, &[("a.txt", "hello")]);
    // the same push with a working git is refused for the attribution itself
    let o = f.hook("ai-attribution", &c, "refs/heads/main");
    assert_eq!(o.code, 1, "{}", o.stderr);
    assert!(o.stderr.contains("AI attribution"), "{}", o.stderr);
    let path = failing_git(&f, "*\" log \"*");
    let o = hook_with(&f, "ai-attribution", &c, &path);
    assert_refused_not_judged(&o);
    assert!(!o.stderr.contains("AI attribution"), "{}", o.stderr);
}

#[test]
fn credential_paths_refuses_when_listing_the_new_commits_fails() {
    // old: `git rev-list "$tip" --not --all | git diff-tree --stdin ... | awk`: only awk's status
    let f = Forge::new();
    let c = f.commit(
        &f.base,
        "a change",
        &[(".ci-credentials/token", "not for the forge")],
    );
    let o = f.hook("credential-paths", &c, "refs/heads/main");
    assert_eq!(o.code, 1, "{}", o.stderr);
    assert!(
        o.stderr.contains("runner credential directory"),
        "{}",
        o.stderr
    );
    let path = failing_git(&f, "*\" rev-list \"*");
    let o = hook_with(&f, "credential-paths", &c, &path);
    assert_refused_not_judged(&o);
    assert!(
        !o.stderr.contains("runner credential directory"),
        "{}",
        o.stderr
    );
}

#[test]
fn credential_paths_refuses_when_reading_the_diffs_fails() {
    // the middle stage of the same pipeline: `git diff-tree --stdin -r --root --name-only ...`
    let f = Forge::new();
    let c = f.commit(
        &f.base,
        "a change",
        &[(".ci-credentials/token", "not for the forge")],
    );
    let path = failing_git(&f, "*\" diff-tree \"*");
    let o = hook_with(&f, "credential-paths", &c, &path);
    assert_refused_not_judged(&o);
    assert!(
        !o.stderr.contains("runner credential directory"),
        "{}",
        o.stderr
    );
}

#[test]
fn secret_scan_keeps_its_refusal_when_the_moved_source_listing_fails() {
    // old: `git_src rev-list --objects "$at" 2>/dev/null | awk '{ print $1 }' >> "$tmp/known"`:
    // a failing left stage adds no blob to the known set, so nothing is waived and the refusal of
    // the first scan stands (not a fault: the guard still ran)
    let f = Forge::new();
    let key = format!("key = {}", fake_token());
    let c = f.commit(&f.base, "an old key", &[("fixture.txt", key.as_str())]);
    // the declared source holds the commit, and the destination declares it with that pin
    let source = f.tmp.path().join("repositories/org/src.git");
    git(
        f.tmp.path(),
        &[
            "init",
            "-q",
            "--bare",
            "-b",
            "main",
            source.to_str().unwrap(),
        ],
    );
    git(
        &source,
        &[
            "fetch",
            "-q",
            f.work.to_str().unwrap(),
            &format!("{c}:refs/heads/main"),
        ],
    );
    std::fs::write(
        f.guard.join("moved-from.list"),
        format!("# header\norg/repo org/src {c}\n"),
    )
    .unwrap();
    // control: with a working git the waiver lets the old commit through and says so
    let o = f.hook("secret-scan", &c, "refs/heads/main");
    assert_eq!(o.code, 0, "{}", o.stderr);
    assert!(o.stderr.contains("were not read again"), "{}", o.stderr);
    // the stage fails: nothing is waived, the push is refused as the old hook refused it
    let path = failing_git(&f, "*\" rev-list --objects \"*");
    let o = hook_with(&f, "secret-scan", &c, &path);
    assert_eq!(o.code, 1, "{}", o.stderr);
    assert!(o.stderr.contains("REJECT"), "{}", o.stderr);
    assert!(!o.stderr.contains("could not run"), "{}", o.stderr);
    assert!(!o.stderr.contains("were not read again"), "{}", o.stderr);
}
