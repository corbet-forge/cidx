// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! History mode of `cidx check` over real repositories: every place a value can be published
//! from. The private value here is made up.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;
use tempfile::TempDir;

/// Matches the pattern below; no line of this file does.
fn value() -> String {
    format!("zyx{}", "host42")
}

struct Repo {
    tmp: TempDir,
    dir: PathBuf,
}

impl Repo {
    fn new() -> Repo {
        let tmp = tempfile::tempdir().expect("tempdir");
        let dir = tmp.path().join("repo");
        fs::create_dir(&dir).expect("dir");
        let repo = Repo { tmp, dir };
        repo.git(&["init", "-q", "-b", "main", "."]);
        repo.put("readme", "hello\n");
        repo.commit("start");
        repo
    }

    fn git(&self, args: &[&str]) -> String {
        let out = Command::new("git")
            .arg("-C")
            .arg(&self.dir)
            .args(["-c", "commit.gpgsign=false", "-c", "tag.gpgsign=false"])
            .args(args)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_AUTHOR_NAME", "Some One")
            .env("GIT_AUTHOR_EMAIL", "one@example.org")
            .env("GIT_COMMITTER_NAME", "Some One")
            .env("GIT_COMMITTER_EMAIL", "one@example.org")
            .stderr(Stdio::inherit())
            .output()
            .expect("git runs");
        assert!(out.status.success(), "git {args:?}");
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn put(&self, path: &str, text: &str) {
        let path = self.dir.join(path);
        fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
        fs::write(path, text).expect("write");
    }

    fn commit(&self, message: &str) -> String {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "--allow-empty", "-m", message]);
        self.git(&["rev-parse", "HEAD"])
    }

    /// Runs `cidx check --history` and returns its report.
    fn check(&self, extra: &[&str]) -> Value {
        let patterns = self.tmp.path().join("patterns");
        fs::write(&patterns, "host zyxhost[0-9]+\n").expect("patterns");
        report(
            &[
                &["--history", self.dir.to_str().expect("utf-8")],
                &["--patterns", patterns.to_str().expect("utf-8")],
                extra,
            ]
            .concat(),
        )
    }

    /// The findings of the private and secrets parts as (path, kind, excerpt).
    fn found(&self, extra: &[&str]) -> Vec<(String, String, String)> {
        found(&self.check(extra))
    }
}

fn report(args: &[&str]) -> Value {
    let out = Command::new(env!("CARGO_BIN_EXE_cidx"))
        .args(["check", "--format", "json"])
        .args(args)
        .env_remove("LEAK_PATTERNS_FILE")
        .output()
        .expect("cidx runs");
    serde_json::from_slice(&out.stdout)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)))
}

fn found(report: &Value) -> Vec<(String, String, String)> {
    let word = |f: &Value, key: &str| f[key].as_str().expect("a word").to_string();
    report["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .filter(|f| f["part"] != "licence")
        .map(|f| (word(f, "path"), word(f, "kind"), word(f, "excerpt")))
        .collect()
}

/// Exactly one finding, at `path`, of the commit `commit`; the value is not in the report.
fn assert_one(repo: &Repo, path: &str, commit: &str) {
    let findings = repo.found(&[]);
    assert_eq!(findings.len(), 1, "{findings:?}");
    let (at, kind, excerpt) = &findings[0];
    assert_eq!((at.as_str(), kind.as_str()), (path, "host"), "{findings:?}");
    assert!(excerpt.starts_with(&format!("{commit}: ")), "{excerpt}");
    assert!(!format!("{findings:?}").contains(&value()), "{findings:?}");
}

#[test]
fn a_value_that_a_merge_commit_brings_in() {
    let repo = Repo::new();
    repo.git(&["checkout", "-q", "-b", "side"]);
    repo.put("side", "side\n");
    repo.commit("side");
    repo.git(&["checkout", "-q", "main"]);
    repo.put("main", "main\n");
    repo.commit("main");
    repo.git(&["merge", "-q", "--no-commit", "--no-ff", "side"]);
    repo.put("readme", &format!("hello\nat {}\n", value()));
    let merge = repo.commit("merge");
    repo.put("readme", "hello\n");
    repo.commit("gone again");
    assert_one(&repo, "readme", &merge);
}

#[test]
fn what_a_merge_takes_over_is_the_finding_of_the_commit_that_wrote_it() {
    let repo = Repo::new();
    repo.git(&["checkout", "-q", "-b", "side"]);
    repo.put("side", &format!("{}\n", value()));
    let wrote = repo.commit("side");
    repo.git(&["checkout", "-q", "main"]);
    repo.put("main", "main\n");
    repo.commit("main");
    repo.git(&["merge", "-q", "--no-ff", "side", "-m", "merge"]);
    assert_one(&repo, "side", &wrote);
}

#[test]
fn a_value_after_a_control_byte() {
    let repo = Repo::new();
    repo.put("blob", &format!("a\x01b\n{}\n", value()));
    let commit = repo.commit("add");
    assert_one(&repo, "blob", &commit);
}

/// A submodule entry whose commit this repository does not hold, committed on the current branch.
fn submodule(repo: &Repo, path: &str) {
    let entry = format!("160000,{},{path}", "1".repeat(40));
    repo.git(&["update-index", "--add", "--cacheinfo", &entry]);
    repo.git(&["commit", "-q", "-m", "submodule"]);
}

#[test]
fn a_file_that_takes_the_place_of_a_submodule() {
    let repo = Repo::new();
    submodule(&repo, "lib");
    repo.put("lib", &format!("at {}\n", value()));
    let commit = repo.commit("a file now");
    assert_one(&repo, "lib", &commit);
}

#[test]
fn a_merge_that_puts_a_file_where_one_side_has_a_submodule() {
    let repo = Repo::new();
    repo.git(&["checkout", "-q", "-b", "side"]);
    repo.put("lib", "plain\n");
    repo.commit("side");
    repo.git(&["checkout", "-q", "main"]);
    submodule(&repo, "lib");
    repo.git(&[
        "merge",
        "-q",
        "--no-commit",
        "--no-ff",
        "-s",
        "ours",
        "side",
    ]);
    repo.git(&["rm", "-q", "--cached", "lib"]);
    repo.put("lib", &format!("plain\nat {}\n", value()));
    let merge = repo.commit("merge");
    assert_one(&repo, "lib", &merge);
}

#[test]
fn the_path_of_a_pure_rename() {
    let repo = Repo::new();
    repo.git(&["mv", "readme", &value()]);
    let commit = repo.commit("rename");
    let findings = repo.found(&[]);
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert_eq!(findings[0].0, "***");
    assert!(findings[0].2.starts_with(&commit), "{findings:?}");
}

#[test]
fn the_path_of_an_empty_file() {
    let repo = Repo::new();
    repo.put(&format!("dir/{}", value()), "");
    let commit = repo.commit("add");
    let findings = repo.found(&[]);
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert_eq!(findings[0].0, "dir/***");
    assert!(findings[0].2.starts_with(&commit), "{findings:?}");
}

#[test]
fn an_annotated_tag_message() {
    let repo = Repo::new();
    repo.git(&["tag", "-a", "v1", "-m", &format!("built on {}", value())]);
    let head = repo.git(&["rev-parse", "HEAD"]);
    assert_one(&repo, "<tag>", &head);
}

#[test]
fn a_branch_name() {
    let repo = Repo::new();
    repo.git(&["branch", &format!("fix/{}", value())]);
    let head = repo.git(&["rev-parse", "HEAD"]);
    assert_one(&repo, "<ref>", &head);
}

#[test]
fn an_author_and_a_committer() {
    let repo = Repo::new();
    let who = format!("Some One <one@{}>", value());
    repo.git(&["commit", "-q", "--allow-empty", "-m", "x", "--author", &who]);
    let commit = repo.git(&["rev-parse", "HEAD"]);
    assert_one(&repo, "<author>", &commit);
}

#[test]
fn a_secret_in_a_merge_commit_and_one_in_a_tag() {
    let repo = Repo::new();
    let token = format!("{}{}", "gh", "p_abcdefghijklmnopqrstuvwxyz0123456789");
    repo.git(&["checkout", "-q", "-b", "side"]);
    repo.put("side", "side\n");
    repo.commit("side");
    repo.git(&["checkout", "-q", "main"]);
    repo.git(&["merge", "-q", "--no-commit", "--no-ff", "side"]);
    repo.put("conf", &format!("{token}\n"));
    repo.commit("merge");
    repo.git(&["rm", "-q", "conf"]);
    repo.commit("gone");
    repo.git(&["tag", "-a", "v1", "-m", &token]);
    let findings = repo.found(&[]);
    let paths: Vec<&str> = findings.iter().map(|f| f.0.as_str()).collect();
    assert_eq!(paths, ["<tag>", "conf"], "{findings:?}");
    assert!(!format!("{findings:?}").contains(&token), "{findings:?}");
}

#[test]
fn neither_an_attribute_nor_a_replace_ref_hides_a_value() {
    let repo = Repo::new();
    repo.put(".gitattributes", "hidden -diff\n");
    repo.put("hidden", &format!("{}\n", value()));
    let commit = repo.commit("add");
    let clean = repo.git(&[
        "commit-tree",
        "-m",
        "clean",
        &repo.git(&["rev-parse", "HEAD~1^{tree}"]),
    ]);
    repo.git(&["replace", &commit, &clean]);
    assert_one(&repo, "hidden", &commit);
}

#[test]
fn a_line_counts_once_at_the_oldest_commit_and_a_new_path_counts_again() {
    let repo = Repo::new();
    repo.put("a", &format!("one\n{}\n", value()));
    let first = repo.commit("add");
    repo.put("a", &format!("two\n{}\n", value()));
    repo.commit("edit beside it");
    assert_one(&repo, "a", &first);
    repo.git(&["mv", "a", "b"]);
    repo.commit("move");
    let paths: Vec<String> = repo.found(&[]).into_iter().map(|f| f.0).collect();
    assert_eq!(paths, ["a", "b"]);
}

#[test]
fn the_readable_strings_of_a_binary_file_are_judged_as_in_a_tree() {
    let repo = Repo::new();
    let value = value();
    repo.put("image", &format!("\0\x01\x02 at {value}\x07 and so on\0"));
    repo.commit("add");
    let paths: Vec<String> = repo.found(&[]).into_iter().map(|f| f.0).collect();
    assert_eq!(paths, ["image"]);
    let tree = report(&[
        repo.dir.to_str().expect("utf-8"),
        "--patterns",
        repo.tmp.path().join("patterns").to_str().expect("utf-8"),
    ]);
    assert_eq!(found(&tree).len(), 1);
}

#[test]
fn a_string_a_binary_file_had_before_is_not_added_again() {
    let repo = Repo::new();
    let value = value();
    repo.put("image", &format!("\0{value}\0one\0"));
    let first = repo.commit("add");
    repo.put("image", &format!("\0two more\0{value}\0"));
    repo.commit("change");
    assert_eq!(repo.found(&["--not", &first]), Vec::new());
}

#[test]
fn a_ref_that_names_no_commit_history_is_refused() {
    let repo = Repo::new();
    let tree = repo.git(&["rev-parse", "HEAD^{tree}"]);
    let out = Command::new(env!("CARGO_BIN_EXE_cidx"))
        .args(["check", "--history"])
        .arg(&repo.dir)
        .args(["--rev", &tree])
        .env_remove("LEAK_PATTERNS_FILE")
        .output()
        .expect("cidx runs");
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn the_licence_part_still_reads_the_tree() {
    let repo = Repo::new();
    let report = repo.check(&[]);
    assert_eq!(report["parts"]["licence"]["status"], "fail", "{report}");
    assert_eq!(report["parts"]["private"]["status"], "pass", "{report}");
    assert!(Path::new(&repo.dir).join("readme").is_file());
    // REUSE.toml, a sidecar and a header far down are read as before
    repo.put("LICENSES/MIT.txt", "text\n");
    repo.put("REUSE.toml", "version = 1\n[[annotations]]\npath = \"readme\"\nSPDX-License-Identifier = \"MIT\"\nSPDX-FileCopyrightText = \"x\"\n");
    let header = format!(
        "{}SPDX-License-Identifier: MIT\n{}",
        "\n".repeat(10),
        "x\n".repeat(100_000)
    );
    repo.put("long", &header);
    repo.commit("licensed");
    let report = repo.check(&[]);
    assert_eq!(report["parts"]["licence"]["status"], "pass", "{report}");
}

#[test]
fn a_judged_finding_is_accepted_by_commit_path_and_kind() {
    let repo = Repo::new();
    repo.put("a", &format!("{}\n", value()));
    let first = repo.commit("add");
    let list = repo.tmp.path().join("accepted");
    let allow = list.to_str().expect("utf-8").to_string();
    let found = |entries: &str| {
        fs::write(&list, entries).expect("list");
        repo.found(&["--allow", &allow])
    };
    let entry = format!("@commit {first} a host a test machine\n");
    assert!(found(&entry).is_empty());
    // the wrong commit, path or kind accepts nothing and is itself reported
    let other = repo.git(&["rev-parse", "HEAD~1"]);
    for wrong in [
        format!("@commit {other} a host a test machine\n"),
        format!("@commit {first} b host a test machine\n"),
        format!("@commit {first} a generic-secret a test machine\n"),
    ] {
        let findings = found(&wrong);
        let mut kinds: Vec<&str> = findings.iter().map(|f| f.1.as_str()).collect();
        kinds.sort_unstable();
        assert_eq!(kinds, ["host", "stale-allow"], "{wrong} {findings:?}");
        assert!(!format!("{findings:?}").contains(&value()), "{findings:?}");
    }
    // in the tree's own list, and with a later commit that only moves around the line
    repo.put(".leak-allow", &entry);
    repo.commit("accept it");
    repo.put("a", &format!("# more\n{}\n", value()));
    repo.commit("edit beside it");
    assert!(repo.found(&[]).is_empty(), "{:?}", repo.found(&[]));
}

#[test]
fn every_finding_of_a_history_can_be_named_by_an_entry() {
    let repo = Repo::new();
    repo.put(&format!("dir with blanks/{}", value()), "x\n");
    repo.commit(&format!("add {}", value()));
    repo.git(&["tag", "-a", "v1", "-m", &value()]);
    repo.git(&["branch", &value()]);
    let findings = repo.found(&[]);
    assert_eq!(findings.len(), 4, "{findings:?}");
    let entries: String = findings
        .iter()
        .map(|(path, kind, excerpt)| {
            let commit = excerpt.split(':').next().expect("a commit");
            format!("@commit {commit} \"{path}\" {kind} made up for this test\n")
        })
        .collect();
    let list = repo.tmp.path().join("accepted");
    fs::write(&list, &entries).expect("list");
    let allow = list.to_str().expect("utf-8");
    let left = repo.found(&["--allow", allow]);
    assert!(left.is_empty(), "{left:?}\n{entries}");
}

#[test]
fn an_entry_of_the_history_form_says_nothing_about_a_tree() {
    let repo = Repo::new();
    let head = repo.git(&["rev-parse", "HEAD"]);
    repo.put(
        ".leak-allow",
        &format!("@commit {head} a host a test machine\n"),
    );
    let patterns = repo.tmp.path().join("patterns");
    fs::write(&patterns, "host zyxhost[0-9]+\n").expect("patterns");
    let tree = report(&[
        "--patterns",
        patterns.to_str().expect("utf-8"),
        repo.dir.to_str().expect("utf-8"),
    ]);
    assert!(found(&tree).is_empty(), "{tree}");
}

#[test]
fn a_list_of_one_expression_per_line_is_read_as_grep_reads_it() {
    let repo = Repo::new();
    repo.put("a", &format!("{}\n", value().to_uppercase()));
    repo.commit("add");
    let list = repo.tmp.path().join("list");
    fs::write(
        &list,
        "# names of machines\n\nzyxhost[0-9]+\nother (one|two)\n",
    )
    .expect("list");
    let list = list.to_str().expect("utf-8");
    let dir = repo.dir.to_str().expect("utf-8");
    // the history, the tree and the program leak-scan is made of read the same list
    for target in [&["--history", dir][..], &[dir][..]] {
        let report = report(&[target, &["--pattern-list", list, "--require-patterns"]].concat());
        let findings = found(&report);
        assert_eq!(findings.len(), 1, "{report}");
        assert_eq!(findings[0].1, "private-identifier", "{report}");
        assert!(
            !report.to_string().to_lowercase().contains(&value()),
            "{report}"
        );
    }
    let empty = repo.tmp.path().join("empty");
    fs::write(&empty, "# nothing\n").expect("list");
    let out = Command::new(env!("CARGO_BIN_EXE_cidx"))
        .args(["check", dir, "--pattern-list"])
        .arg(&empty)
        .env_remove("LEAK_PATTERNS_FILE")
        .output()
        .expect("cidx runs");
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn the_refs_of_a_list_are_read_as_they_stand_in_it() {
    let repo = Repo::new();
    let head = repo.git(&["rev-parse", "HEAD"]);
    repo.git(&["checkout", "-q", "-b", "side"]);
    repo.put("a", &format!("{}\n", value()));
    let side = repo.commit("side");
    repo.git(&["tag", "-a", "v1", "-m", "release"]);
    let tag = repo.git(&["rev-parse", "v1"]);
    repo.git(&["checkout", "-q", "main"]);
    // not part of main: only a list names it
    assert!(repo.found(&[]).is_empty());
    let list = repo.tmp.path().join("refs");
    let named = format!("fix-{}", value());
    fs::write(
        &list,
        format!("{head} refs/heads/main\n{tag} refs/tags/v1\n{head} refs/heads/{named}\n"),
    )
    .expect("list");
    let list = list.to_str().expect("utf-8");
    let found = repo.found(&["--refs", list]);
    let places: Vec<(&str, bool)> = found
        .iter()
        .map(|f| (f.0.as_str(), f.2.starts_with(&side)))
        .collect();
    assert_eq!(places, [("<ref>", false), ("a", true)], "{found:?}");
    // a ref that has moved since is not read: the ids of the list are
    repo.git(&["checkout", "-q", "main"]);
    repo.put("b", &format!("{}\n", value()));
    repo.commit("after the list");
    assert_eq!(repo.found(&["--refs", list]).len(), 3, "rev is read too");
    assert_eq!(repo.found(&["--refs", list, "--rev", &head]), found);
}

#[test]
fn a_tree_publishes_the_path_and_the_address_of_a_submodule() {
    let repo = Repo::new();
    submodule(&repo, &value());
    let dir = repo.dir.to_str().expect("utf-8");
    let patterns = repo.tmp.path().join("patterns");
    fs::write(&patterns, "host zyxhost[0-9]+\n").expect("patterns");
    let patterns = patterns.to_str().expect("utf-8");
    // the commit, and the work tree where the submodule is not checked out
    for target in [vec!["--git", dir], vec![dir]] {
        let args = [target, vec!["--patterns", patterns]].concat();
        let findings = found(&report(&args));
        assert_eq!(findings.len(), 1, "{args:?}: {findings:?}");
        assert_eq!(findings[0].0, "***");
        assert!(!format!("{findings:?}").contains(&value()), "{findings:?}");
    }

    // a directory inside the work tree, checked by hand before it is made public
    let repo = Repo::new();
    submodule(&repo, &format!("sub/{}", value()));
    fs::create_dir(repo.dir.join("sub")).expect("dir");
    let inner = repo.dir.join("sub");
    let findings = found(&report(&[
        inner.to_str().expect("utf-8"),
        "--patterns",
        patterns,
    ]));
    assert_eq!(findings.len(), 1, "{findings:?}");

    let repo = Repo::new();
    let address = format!("../{}/lib", value());
    repo.put(
        ".gitmodules",
        &format!("[submodule \"lib\"]\n\tpath = lib\n\turl = {address}\n"),
    );
    repo.commit("address");
    let dir = repo.dir.to_str().expect("utf-8");
    let findings = found(&report(&["--git", dir, "--patterns", patterns]));
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert_eq!(findings[0].0, ".gitmodules");
}

#[test]
fn commits_that_are_there_already_are_not_read() {
    let repo = Repo::new();
    repo.put("old", &format!("{}\n", value()));
    let there = repo.commit("old");
    repo.put("old", "gone\n");
    repo.commit("gone");
    assert_eq!(repo.found(&[]).len(), 1);
    assert_eq!(repo.found(&["--not", &there]), Vec::new());
    repo.put("new", &format!("{}\n", value()));
    let added = repo.commit("new");
    let findings = repo.found(&["--not", &there]);
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert_eq!(findings[0].0, "new");
    assert!(findings[0].2.starts_with(&added), "{findings:?}");
    // the line a commit did not add is not added by the push either
    repo.put("new", &format!("{}\nmore\n", value()));
    repo.commit("more");
    assert_eq!(repo.found(&["--not", &there, "--not", &added]), Vec::new());
}

#[test]
fn an_entry_for_a_commit_that_is_not_read_is_not_stale() {
    let repo = Repo::new();
    repo.put("old", &format!("{}\n", value()));
    let old = repo.commit("old");
    repo.put("old", "gone\n");
    repo.commit("gone");
    let allow = repo.tmp.path().join("allow");
    fs::write(&allow, format!("@commit {old} old host judged long ago\n")).expect("allow");
    let allow = allow.to_str().expect("utf-8");
    assert_eq!(repo.found(&["--allow", allow, "--not", &old]), Vec::new());
}

#[test]
fn a_tag_of_a_tree_is_read_whole() {
    let repo = Repo::new();
    repo.put("dir/file", &format!("at {}\n", value()));
    repo.git(&["add", "-A"]);
    let tree = repo.git(&["write-tree"]);
    repo.git(&["reset", "-q", "--hard"]);
    repo.git(&["tag", "snapshot", &tree]);
    let refs = repo.tmp.path().join("refs");
    fs::write(&refs, format!("{tree} refs/tags/snapshot\n")).expect("refs");
    let findings = repo.found(&["--refs", refs.to_str().expect("utf-8")]);
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert_eq!(findings[0].0, "dir/file");
    let findings = repo.found(&["--refs", refs.to_str().expect("utf-8"), "--not", "HEAD"]);
    assert_eq!(findings.len(), 1, "{findings:?}");
}

#[test]
fn what_is_excused_in_ref_names_is_not_excused_in_the_content_of_a_tagged_blob() {
    let repo = Repo::new();
    repo.put("kept-outside", &format!("{}\n", value()));
    let blob = repo.git(&["hash-object", "-w", "kept-outside"]);
    fs::remove_file(repo.dir.join("kept-outside")).expect("remove");
    repo.git(&["tag", "note", &blob]);
    let refs = repo.tmp.path().join("refs");
    fs::write(&refs, format!("{blob} refs/tags/note\n")).expect("refs");
    let patterns = repo.tmp.path().join("excused");
    fs::write(&patterns, "host zyxhost[0-9]+\n@allow-in <ref> host .+\n").expect("patterns");
    let findings = found(&report(&[
        "--history",
        repo.dir.to_str().expect("utf-8"),
        "--refs",
        refs.to_str().expect("utf-8"),
        "--patterns",
        patterns.to_str().expect("utf-8"),
    ]));
    assert_eq!(findings.len(), 1, "{findings:?}");
    assert_eq!(findings[0].0, "<blob>");
}

#[test]
fn a_kind_that_is_only_reported_does_not_stop() {
    let repo = Repo::new();
    repo.put("a", &format!("{}\n", value()));
    repo.commit("a");
    let run = |extra: &[&str]| {
        let patterns = repo.tmp.path().join("patterns");
        fs::write(&patterns, "host zyxhost[0-9]+\ndate 19[0-9]{2}-01-01\n").expect("patterns");
        let out = Command::new(env!("CARGO_BIN_EXE_cidx"))
            .args([
                "check",
                "--format",
                "json",
                "--exclude",
                "LICENSES",
                "--history",
            ])
            .arg(&repo.dir)
            .arg("--patterns")
            .arg(&patterns)
            .args(extra)
            .env_remove("LEAK_PATTERNS_FILE")
            .output()
            .expect("cidx runs");
        let report: Value = serde_json::from_slice(&out.stdout).expect("a report");
        (out.status.code(), report)
    };
    let (code, report) = run(&["--report-only", "host"]);
    let private: Vec<&Value> = report["findings"]
        .as_array()
        .expect("findings")
        .iter()
        .filter(|f| f["part"] == "private")
        .collect();
    assert_eq!(private.len(), 1);
    assert_eq!(private[0]["report_only"], true);
    assert_eq!(report["parts"]["private"]["status"], "pass");
    // the licence finding of this tree still stops
    assert_eq!(code, Some(1));
    let (_, report) = run(&[]);
    assert_eq!(report["parts"]["private"]["status"], "fail");
    let mut others = vec!["--report-only", "host"];
    for f in report["findings"].as_array().expect("findings") {
        if f["part"] == "licence" {
            others.extend(["--report-only", f["kind"].as_str().expect("a kind")]);
        }
    }
    let (code, report) = run(&others);
    assert_eq!(code, Some(0), "{report}");
}

/// The forge's hooks judge the shape of a value on its line in lower case.
#[test]
fn a_resource_name_in_any_case_is_no_secret() {
    let repo = Repo::new();
    let name = ["Fictional", "Resource", "Name2", "Tls"].join("-");
    repo.put("a", &format!("secret_name: {name}\n"));
    repo.commit("a");
    assert_eq!(repo.found(&[]), Vec::new());
}
