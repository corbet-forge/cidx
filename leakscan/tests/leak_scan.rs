// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! The cases of the reference program's own test suite, ported one for one (same names, same
//! invented values), plus the cases that pin the engine differences: look-around and
//! back-references, the JSON layout, widths counted in characters.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use leakscan::cli::run_with_env;
use tempfile::TempDir;

const PATTERNS: &str = r"
# invented values only
host     \bbox-alpha\b
host     \bbox-beta\b
address  \b203\.0\.113\.\d+\b
person   \bAlice\b
path     /home/alice
@ignore-path vendor/*
@allow-line person (?i)copyright|spdx|author
";

struct Run {
    status: i32,
    out: String,
    err: String,
}

fn run_env(argv: &[&str], env: Option<&str>) -> Run {
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let status = run_with_env(
        argv.iter().copied(),
        env.map(str::to_string),
        &mut out,
        &mut err,
    );
    Run {
        status,
        out: String::from_utf8_lossy(&out).into_owned(),
        err: String::from_utf8_lossy(&err).into_owned(),
    }
}

fn run(argv: &[&str]) -> Run {
    run_env(argv, None)
}

struct Fixture {
    _tmp: TempDir,
    tmp: PathBuf,
    patterns: PathBuf,
    tree: PathBuf,
}

impl Fixture {
    fn new() -> Fixture {
        let tmp = tempfile::tempdir().expect("a temporary directory");
        let root = tmp.path().to_path_buf();
        let tree = root.join("tree");
        fs::create_dir_all(&tree).expect("tree");
        let f = Fixture {
            patterns: root.join("patterns.txt"),
            tmp: root,
            tree,
            _tmp: tmp,
        };
        fs::write(&f.patterns, PATTERNS).expect("patterns");
        f
    }

    fn write(&self, rel: &str, text: &str, base: Option<&Path>) -> PathBuf {
        let path = base.unwrap_or(&self.tmp).join(rel);
        fs::create_dir_all(path.parent().expect("parent")).expect("dirs");
        fs::write(&path, text).expect("write");
        path
    }

    fn put(&self, rel: &str, text: &str) -> PathBuf {
        self.write(rel, text, Some(&self.tree.clone()))
    }

    fn scan(&self, extra: &[&str]) -> Run {
        let mut argv = vec!["--patterns", self.patterns.to_str().expect("utf-8")];
        argv.extend_from_slice(extra);
        argv.push(self.tree.to_str().expect("utf-8"));
        run(&argv)
    }
}

fn s(p: &Path) -> &str {
    p.to_str().expect("utf-8 path")
}

// ── PatternFile ──────────────────────────────────────────────────────────────

#[test]
fn test_empty_pattern_file_is_refused() {
    let f = Fixture::new();
    let bad = f.write("empty.txt", "# nothing\n", None);
    let r = run(&["--patterns", s(&bad), s(&f.tree)]);
    assert_eq!(r.status, 2);
    assert!(r.err.contains("no patterns"), "{}", r.err);
}

#[test]
fn test_missing_pattern_file_is_refused() {
    let f = Fixture::new();
    let r = run(&[s(&f.tree)]);
    assert_eq!(r.status, 2);
    assert!(r.err.contains("no pattern file"), "{}", r.err);
}

#[test]
fn test_environment_supplies_the_pattern_file() {
    let f = Fixture::new();
    f.put("a.txt", "see bax-alpha\nbox-alpha here\n");
    let r = run_env(&[s(&f.tree)], Some(s(&f.patterns)));
    assert_eq!(r.status, 1);
    assert!(r.out.contains("a.txt:2: host:"), "{}", r.out);
}

#[test]
fn test_bad_regex_and_empty_match_are_refused() {
    let f = Fixture::new();
    for text in [
        "host (unclosed\n",
        "host x*\n",
        "Host abc\n",
        "host\n",
        "@what x\n",
    ] {
        let bad = f.write("bad.txt", text, None);
        let r = run(&["--patterns", s(&bad), s(&f.tree)]);
        assert_eq!(r.status, 2, "{text}");
        assert!(r.err.contains("bad.txt:1"), "{text}: {}", r.err);
    }
}

// ── DirectoryScan ────────────────────────────────────────────────────────────

#[test]
fn test_clean_tree_exits_zero() {
    let f = Fixture::new();
    f.put("a.txt", "192.0.2.7 is fine\nexample.org\n");
    let r = f.scan(&[]);
    assert_eq!((r.status, r.out.as_str()), (0, ""));
    assert!(r.err.contains("clean"));
}

#[test]
fn test_hit_reports_file_line_kind_and_masks_the_value() {
    let f = Fixture::new();
    f.put("sub/a.txt", "ok\nconnect to box-alpha on 203.0.113.9\n");
    let r = f.scan(&[]);
    assert_eq!(r.status, 1);
    let lines: Vec<&str> = r.out.trim().split('\n').collect();
    assert_eq!(
        lines,
        [
            "sub/a.txt:2: address: connect to *** on ***",
            "sub/a.txt:2: host: connect to *** on ***"
        ]
    );
    assert!(!r.out.contains("box-alpha"));
    assert!(!r.out.contains("203.0.113"));
}

#[test]
fn test_reveal_prints_the_value() {
    let f = Fixture::new();
    f.put("a.txt", "box-alpha\n");
    assert!(f.scan(&["--reveal"]).out.contains("box-alpha"));
}

#[test]
fn test_path_name_is_scanned_and_reported_at_line_zero() {
    let f = Fixture::new();
    f.put("box-beta.nix", "clean content\n");
    let r = f.scan(&[]);
    assert_eq!(r.status, 1);
    assert_eq!(r.out.trim(), "***.nix:0: host: ***.nix");
}

#[test]
fn test_output_is_sorted_and_deterministic() {
    let f = Fixture::new();
    f.put("z.txt", "box-alpha\n");
    f.put("a.txt", "x\nbox-beta\nbox-alpha\n");
    let first = f.scan(&[]);
    let second = f.scan(&[]);
    assert_eq!(
        (first.status, &first.out, &first.err),
        (second.status, &second.out, &second.err)
    );
    let order: Vec<&str> = first
        .out
        .trim()
        .split('\n')
        .map(|l| l.split(": ").next().unwrap())
        .collect();
    assert_eq!(order, ["a.txt:2", "a.txt:3", "z.txt:1"]);
}

#[test]
fn test_readable_strings_of_a_binary_file_are_scanned() {
    let f = Fixture::new();
    fs::write(f.tree.join("blob.bin"), b"\0\x01\xff box-alpha \0").unwrap();
    let r = f.scan(&[]);
    assert_eq!(r.status, 1);
    assert!(r.out.contains("blob.bin:1: "), "{}", r.out);
}

#[test]
fn test_dot_git_is_skipped() {
    let f = Fixture::new();
    f.put(".git/config", "box-alpha\n");
    assert_eq!(f.scan(&[]).status, 0);
}

#[test]
fn test_symlink_target_is_scanned() {
    let f = Fixture::new();
    std::os::unix::fs::symlink("/home/alice/secret", f.tree.join("link")).unwrap();
    let r = f.scan(&[]);
    assert_eq!(r.status, 1);
    assert!(r.out.contains("link:1: path:"), "{}", r.out);
}

#[test]
fn test_ignore_path_from_the_pattern_file_and_exclude_option() {
    let f = Fixture::new();
    f.put("vendor/x.txt", "box-alpha\n");
    f.put("docs/y.txt", "box-alpha\n");
    let r = f.scan(&[]);
    assert_eq!(r.out.trim().split(':').next().unwrap(), "docs/y.txt");
    assert_eq!(f.scan(&["--exclude", "docs"]).status, 0);
}

#[test]
fn test_allow_line_exempts_only_its_kind() {
    let f = Fixture::new();
    f.put("LICENSE", "Copyright 2026 Alice\n");
    f.put("n.md", "Alice decided this\nCopyright Alice, box-alpha\n");
    let r = f.scan(&[]);
    assert_eq!(r.status, 1);
    assert!(!r.out.contains("LICENSE"));
    assert!(r.out.contains("n.md:1: person:"));
    assert!(!r.out.contains("n.md:2: person"));
    assert!(r.out.contains("n.md:2: host:"));
}

#[test]
fn test_json_format() {
    let f = Fixture::new();
    f.put("a.txt", "box-alpha\n");
    let r = f.scan(&["--format", "json"]);
    let data: serde_json::Value = serde_json::from_str(&r.out).unwrap();
    assert_eq!(r.status, 1);
    assert_eq!(data["scanned"], 1);
    assert_eq!(
        data["findings"],
        serde_json::json!([{"path": "a.txt", "line": 1, "kind": "host", "excerpt": "***"}])
    );
    // the layout of the reference: one space of indent, keys sorted
    assert_eq!(
        r.out,
        "{\n \"findings\": [\n  {\n   \"excerpt\": \"***\",\n   \"kind\": \"host\",\n   \"line\": 1,\n   \"path\": \"a.txt\"\n  }\n ],\n \"scanned\": 1\n}\n"
    );
}

#[test]
fn test_long_line_is_trimmed_around_the_hit() {
    let f = Fixture::new();
    f.put(
        "a.txt",
        &format!("{} box-alpha {}\n", "x".repeat(400), "y".repeat(400)),
    );
    let r = f.scan(&[]);
    let excerpt = r.out.trim().splitn(3, ": ").nth(2).unwrap().to_string();
    assert!(excerpt.contains("***"));
    assert!(excerpt.chars().count() <= 160 + 2);
}

// ── AllowList ────────────────────────────────────────────────────────────────

#[test]
fn test_entry_with_a_reason_suppresses_matching_kind_and_path() {
    let f = Fixture::new();
    f.put("docs/a.md", "box-alpha\n203.0.113.4\n");
    f.put(
        ".leak-allow",
        "docs/*.md host the document explains the scheme with a sample name\n",
    );
    let r = f.scan(&[]);
    assert_eq!(r.status, 1);
    assert!(!r.out.contains("host"));
    assert!(r.out.contains("docs/a.md:2: address:"));
}

#[test]
fn test_star_kind_suppresses_every_kind() {
    let f = Fixture::new();
    f.put("docs/a.md", "box-alpha 203.0.113.4\n");
    f.put(
        ".leak-allow",
        "docs/a.md * the whole file is a captured fixture\n",
    );
    assert_eq!(f.scan(&[]).status, 0);
}

#[test]
fn test_entry_without_reason_is_a_configuration_error() {
    let f = Fixture::new();
    f.put(".leak-allow", "docs/a.md host\n");
    let r = f.scan(&[]);
    assert_eq!(r.status, 2);
    assert!(r.err.contains(".leak-allow:1"));
}

#[test]
fn test_too_short_reason_is_refused() {
    let f = Fixture::new();
    f.put(".leak-allow", "docs/a.md host ok\n");
    assert_eq!(f.scan(&[]).status, 2);
}

#[test]
fn test_stale_entry_is_a_finding() {
    let f = Fixture::new();
    f.put("a.txt", "clean\n");
    f.put(
        ".leak-allow",
        "# header\nold/*.md host this file was removed long ago\n",
    );
    let r = f.scan(&[]);
    assert_eq!(r.status, 1);
    assert!(r.out.contains(".leak-allow:2: stale-allow:"), "{}", r.out);
}

#[test]
fn test_entry_for_a_kind_without_pattern_is_not_stale() {
    let f = Fixture::new();
    f.put("a.txt", "clean\n");
    f.put(
        ".leak-allow",
        "a.txt serial a serial pattern may exist elsewhere\n",
    );
    assert_eq!(f.scan(&[]).status, 0);
}

#[test]
fn test_explicit_allow_file_and_no_allow() {
    let f = Fixture::new();
    f.put("a.txt", "box-alpha\n");
    let other = f.write(
        "elsewhere.allow",
        "a.txt host sample name used in the walkthrough\n",
        None,
    );
    assert_eq!(f.scan(&["--allow", s(&other)]).status, 0);
    f.put(
        ".leak-allow",
        "a.txt host sample name used in the walkthrough\n",
    );
    assert_eq!(f.scan(&["--no-allow"]).status, 1);
}

// ── GitModes ─────────────────────────────────────────────────────────────────

struct Repo {
    f: Fixture,
    repo: PathBuf,
}

fn git(repo: &Path, args: &[&str]) {
    let status = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .env("GIT_AUTHOR_NAME", "Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.org")
        .env("GIT_COMMITTER_NAME", "Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.org")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .stdout(std::process::Stdio::null())
        .status()
        .expect("git runs");
    assert!(status.success(), "git {args:?}");
}

impl Repo {
    fn new() -> Repo {
        let f = Fixture::new();
        let repo = f.tmp.join("repo");
        fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        git(&repo, &["config", "commit.gpgsign", "false"]);
        Repo { f, repo }
    }

    fn write(&self, rel: &str, text: &str) {
        self.f.write(rel, text, Some(&self.repo));
    }

    fn commit(&self, message: &str) {
        git(&self.repo, &["add", "-A"]);
        git(&self.repo, &["commit", "-q", "-m", message]);
    }

    fn run(&self, extra: &[&str]) -> Run {
        let mut argv = vec!["--patterns", s(&self.f.patterns)];
        argv.extend_from_slice(extra);
        run(&argv)
    }
}

#[test]
fn test_git_mode_reads_the_revision_not_the_working_tree() {
    let r = Repo::new();
    r.write("a.txt", "box-alpha\n");
    r.commit("first");
    r.write("a.txt", "clean now\n"); // uncommitted fix
    let out = r.run(&["--git", s(&r.repo), "--rev", "HEAD"]);
    assert_eq!(out.status, 1);
    assert!(out.out.contains("a.txt:1: host:"));
}

#[test]
fn test_git_mode_reads_the_allow_list_of_the_revision() {
    let r = Repo::new();
    r.write("a.txt", "box-alpha\n");
    r.write(
        ".leak-allow",
        "a.txt host sample name used in the walkthrough\n",
    );
    r.commit("first");
    assert_eq!(r.run(&["--git", s(&r.repo)]).status, 0);
}

#[test]
fn test_history_finds_a_value_that_was_removed_again() {
    let r = Repo::new();
    r.write("a.txt", "fine\n");
    r.commit("start");
    r.write("a.txt", "fine\nline two box-alpha\n");
    r.commit("add a host named box-beta");
    r.write("a.txt", "fine\n");
    r.commit("remove it");
    let out = r.run(&["--history", s(&r.repo), "--format", "json"]);
    let data: serde_json::Value = serde_json::from_str(&out.out).unwrap();
    assert_eq!(out.status, 1);
    assert_eq!(data["commits"], 3);
    assert_eq!(data["commits_with_hits"], 1);
    let host = &data["kinds"]["host"];
    assert_eq!(host["commits"], 1);
    assert_eq!(host["lines"], 2); // the added line and the message
    assert_eq!(host["first"]["commit"], host["last"]["commit"]);
    let example = &host["examples"][0];
    assert!(!data.to_string().contains("box-"));
    let paths: std::collections::BTreeSet<&str> = host["examples"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["path"].as_str().unwrap())
        .collect();
    assert_eq!(paths, ["<message>", "a.txt"].into_iter().collect());
    assert!(matches!(example["line"].as_u64(), Some(1 | 2)));
    // the working tree at HEAD is clean even though history is not
    assert_eq!(r.run(&["--git", s(&r.repo)]).status, 0);
}

#[test]
fn test_history_reports_line_number_of_the_added_line() {
    let r = Repo::new();
    r.write("a.txt", "one\ntwo\n");
    r.commit("start");
    r.write("a.txt", "one\ntwo\nthree\nbox-alpha\n");
    r.commit("more");
    let out = r.run(&["--history", s(&r.repo), "--format", "json"]);
    let data: serde_json::Value = serde_json::from_str(&out.out).unwrap();
    let example = &data["kinds"]["host"]["examples"][0];
    assert_eq!(
        (
            example["path"].as_str().unwrap(),
            example["line"].as_u64().unwrap()
        ),
        ("a.txt", 4)
    );
}

#[test]
fn test_history_first_and_last() {
    let r = Repo::new();
    for (index, text) in ["box-alpha\n", "x\n", "box-beta\n"].iter().enumerate() {
        r.write(&format!("f{index}.txt"), text);
        r.commit(&format!("c{index}"));
    }
    let out = r.run(&["--history", s(&r.repo), "--format", "json"]);
    let data: serde_json::Value = serde_json::from_str(&out.out).unwrap();
    let host = &data["kinds"]["host"];
    assert_eq!(host["commits"], 2);
    assert_ne!(host["first"]["commit"], host["last"]["commit"]);
}

#[test]
fn test_clean_history_exits_zero() {
    let r = Repo::new();
    r.write("a.txt", "fine\n");
    r.commit("start");
    assert_eq!(r.run(&["--history", s(&r.repo)]).status, 0);
}

#[test]
fn test_sweep_covers_every_repository_under_a_parent() {
    let r = Repo::new();
    r.write("a.txt", "box-alpha\n");
    r.commit("first");
    git(&r.repo, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    let parent = r.repo.parent().unwrap().to_path_buf();
    let out = r.run(&["--sweep", s(&parent)]);
    assert_eq!(out.status, 1);
    assert_eq!(out.out.trim(), "repo: 1 findings  host 1");
    let out = r.run(&["--sweep", s(&parent), "--history"]);
    assert_eq!(out.status, 1);
    assert!(
        out.out.contains("repo: 1/1 commits  host 1c/1l"),
        "{}",
        out.out
    );
}

#[test]
fn test_sweep_reports_a_repository_without_the_revision() {
    let r = Repo::new();
    r.write("a.txt", "fine\n");
    r.commit("first");
    let parent = r.repo.parent().unwrap().to_path_buf();
    let out = r.run(&["--sweep", s(&parent)]);
    assert_eq!(out.status, 2);
    assert!(out.out.contains("repo: no origin/main"), "{}", out.out);
}

// ── The engine: look-around, back-references, characters ─────────────────────
// The reference dialect has them; the real list uses them. Every expression here is invented.

fn scan_with(pattern_lines: &str, text: &str) -> Run {
    let f = Fixture::new();
    let patterns = f.write("p.txt", pattern_lines, None);
    f.put("t.txt", text);
    run(&["--patterns", s(&patterns), s(&f.tree)])
}

#[test]
fn lookahead_matches_only_where_the_context_follows() {
    let p = r"host \bnode\d+(?=\.lan\b)";
    assert_eq!(scan_with(p, "see node7.lan now\n").status, 1);
    assert_eq!(scan_with(p, "see node7.example now\n").status, 0);
    // the context is not part of the masked string
    assert_eq!(
        scan_with(p, "node7.lan\n").out.trim(),
        "t.txt:1: host: ***.lan"
    );
}

#[test]
fn negative_lookbehind_matches_only_without_the_prefix() {
    let p = r"host (?<!old-)\bgate\d\b";
    assert_eq!(scan_with(p, "the gate1 box\n").status, 1);
    assert_eq!(scan_with(p, "the old-gate1 box\n").status, 0);
}

#[test]
fn back_reference_matches_a_repeated_group() {
    let p = r"token \b([a-f0-9]{4})-\1\b";
    assert_eq!(scan_with(p, "id abcd-abcd here\n").status, 1);
    assert_eq!(scan_with(p, "id abcd-abce here\n").status, 0);
}

#[test]
fn end_of_text_spelling_of_the_reference_is_accepted() {
    let p = r"host box-gamma\Z";
    assert_eq!(scan_with(p, "x box-gamma\n").status, 1);
    assert_eq!(scan_with(p, "x box-gamma y\n").status, 0);
}

#[test]
fn width_and_position_are_counted_in_characters() {
    // 100 two-byte characters before the hit: the window is 160 characters, not bytes
    let text = format!("{}box-alpha{}\n", "é".repeat(100), "ü".repeat(100));
    let r = scan_with("host box-alpha", &text);
    let excerpt = r.out.trim().splitn(3, ": ").nth(2).unwrap().to_string();
    assert_eq!(excerpt.chars().count(), 160 + 2);
    assert!(excerpt.starts_with('…') && excerpt.ends_with('…') && excerpt.contains("***"));
}

#[test]
fn json_escapes_every_non_ascii_character_like_the_reference() {
    let f = Fixture::new();
    let patterns = f.write("p.txt", "host box-alpha\n", None);
    f.put("t.txt", "é box-alpha \u{1F600}\n");
    let r = run(&["--patterns", s(&patterns), "--format", "json", s(&f.tree)]);
    assert!(r.out.contains("\\u00e9 *** \\ud83d\\ude00"), "{}", r.out);
    assert!(r.out.is_ascii());
}

#[test]
fn invalid_utf8_is_replaced_not_fatal() {
    let f = Fixture::new();
    fs::write(f.tree.join("b.txt"), b"ok\nbox-alpha \xff\xfe tail\n").unwrap();
    let r = f.scan(&["--reveal"]);
    assert_eq!(r.status, 1);
    assert!(
        r.out
            .contains("b.txt:2: host: box-alpha \u{fffd}\u{fffd} tail"),
        "{}",
        r.out
    );
}

#[test]
fn an_unknown_option_is_a_usage_error() {
    let f = Fixture::new();
    let r = run(&["--patterns", s(&f.patterns), "--nonsense", s(&f.tree)]);
    assert_eq!(r.status, 2);
}

// ── The fixtures of the reference's build-time check ─────────────────────────

fn fixture_dir(name: &str) -> String {
    format!("{}/tests/fixtures/leak/{name}", env!("CARGO_MANIFEST_DIR"))
}

fn fixture_patterns() -> String {
    format!(
        "{}/tests/fixtures/leak/patterns.txt",
        env!("CARGO_MANIFEST_DIR")
    )
}

#[test]
fn fixture_clean_tree_passes() {
    let r = run(&["--patterns", &fixture_patterns(), &fixture_dir("clean")]);
    assert_eq!(r.status, 0, "{}{}", r.out, r.err);
}

#[test]
fn fixture_dirty_tree_fails_with_three_hits_and_prints_no_value() {
    let r = run(&["--patterns", &fixture_patterns(), &fixture_dir("dirty")]);
    assert_eq!(r.status, 1);
    assert_eq!(
        r.out
            .lines()
            .filter(|l| l.starts_with("private.txt:"))
            .count(),
        3,
        "{}",
        r.out
    );
    for value in ["box-alpha", "203.0.113", "/home/alice"] {
        assert!(!r.out.contains(value));
    }
}

#[test]
fn fixture_allowed_tree_passes_and_fails_without_its_allow_list() {
    let r = run(&["--patterns", &fixture_patterns(), &fixture_dir("allowed")]);
    assert_eq!(r.status, 0, "{}{}", r.out, r.err);
    let r = run(&[
        "--patterns",
        &fixture_patterns(),
        "--no-allow",
        &fixture_dir("allowed"),
    ]);
    assert_eq!(r.status, 1);
}

#[test]
fn fixture_without_patterns_is_refused() {
    let r = run(&[&fixture_dir("clean")]);
    assert_eq!(r.status, 2);
}

#[test]
fn test_pattern_list_alone_or_beside_a_pattern_file() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let list = tmp.path().join("list");
    fs::write(&list, "# one expression per line\n\nZyxHost[0-9]+\n").expect("write");
    let tree = tmp.path().join("tree");
    fs::create_dir(&tree).expect("tree");
    fs::write(tree.join("a"), "see zyxhost7 and zzword\n").expect("write");
    let alone = run(&["--pattern-list", s(&list), s(&tree)]);
    assert_eq!(alone.status, 1);
    assert_eq!(alone.out, "a:1: private-identifier: see *** and zzword\n");
    let kinds = tmp.path().join("patterns");
    fs::write(&kinds, "word zzword\n").expect("write");
    let both = run(&[
        "--pattern-list",
        s(&list),
        "--patterns",
        s(&kinds),
        s(&tree),
    ]);
    assert_eq!(both.status, 1);
    assert_eq!(both.out.lines().count(), 2, "{}", both.out);
}

/// Look-around and a back-reference: the engine counts its steps for these, and a long line runs out of them.
const HARD: &str = r"
serial   (?<![0-9a-f:])(?:[0-9a-f]{2}:){5}[0-9a-f]{2}(?![0-9a-f:])
host     (?<![a-z])zyxhost[0-9]+(?![a-z])
@allow-line serial \b([0-9a-f]{2})(?::\1){5}\b
";

fn scan_of(patterns: &str, files: &[(&str, &str)]) -> Run {
    let tmp = tempfile::tempdir().expect("tempdir");
    let tree = tmp.path().join("tree");
    fs::create_dir(&tree).expect("tree");
    for (name, text) in files {
        fs::write(tree.join(name), text).expect("write");
    }
    let git = Command::new("git")
        .args(["init", "-q"])
        .arg(&tree)
        .status()
        .expect("git");
    assert!(git.success());
    let list = tmp.path().join("patterns");
    fs::write(&list, patterns).expect("patterns");
    run(&[
        "--patterns",
        list.to_str().expect("utf-8"),
        tree.to_str().expect("utf-8"),
    ])
}

#[test]
fn a_value_in_the_middle_of_a_very_long_line_is_found_and_so_is_the_rest() {
    let address = ["3c", "5a", "7d", "91", "0e", "44"].join(":");
    let half = "ab \u{e9} ".repeat(125_000);
    let long = format!("{half}{address} {half}\n");
    assert!(long.len() > 1_500_000);
    let run = scan_of(
        HARD,
        &[("golden.json", &long), ("other", "on zyxhost7 today\n")],
    );
    assert_eq!(run.status, 1, "{}{}", run.out, run.err);
    assert!(run.out.contains("golden.json:1: serial: "), "{}", run.out);
    assert!(run.out.contains("other:1: host: "), "{}", run.out);
    assert!(!run.out.contains("not-judged"), "{}", run.out);
    assert!(!run.out.contains(&address), "the value is not shown");
}

#[test]
fn a_value_anywhere_in_a_long_line_is_found_once() {
    // longer than the engine's own number of steps
    for at in [0, 3060, 3071, 3580, 4090, 7160, 1_199_990] {
        let line = format!("{}zyxhost7 {}", " ".repeat(at), " ".repeat(1_200_000 - at));
        let run = scan_of(HARD, &[("f", &line)]);
        assert_eq!(
            run.out.matches("f:1: host: ").count(),
            1,
            "at {at}: {}{}",
            run.out,
            run.err
        );
    }
}

#[test]
fn a_line_an_expression_cannot_judge_is_a_finding_and_hides_nothing_else() {
    let hopeless = format!("{}!\n", "a".repeat(5000));
    let run = scan_of(
        "host (?:(a)|\\1)+(?=b)\nperson \\bAlice\\b\n",
        &[("bad", &hopeless), ("other", "Alice\n")],
    );
    assert_eq!(run.status, 1, "{}{}", run.out, run.err);
    assert!(
        run.out.contains(
            "bad:1: not-judged: 5001 characters: not judged by the expression of kind host"
        ),
        "{}",
        run.out
    );
    assert!(run.out.contains("other:1: person: "), "{}", run.out);
    assert!(!run.out.contains("aaaaaaaa"), "{}", run.out);
}

const APART: &str = "(?<![a-z])zyxowner\\b[^\\n]{0,2000}?\\bzyxsecret(?![a-z])";

#[test]
fn a_match_longer_than_any_piece_of_a_long_line_is_found_and_not_printed() {
    let value = format!("zyxowner {} zyxsecret", "q7 ".repeat(300));
    // begins late in a piece of 4 KiB and ends beyond it, where reading a long line in pieces lost it
    let line = format!("{}zyxhost7 {value} end\n", " ".repeat(3072 * 600 + 3571));
    let patterns = format!("person {APART}\nhost zyxhost[0-9]+\n");
    let run = scan_of(&patterns, &[("f", &line)]);
    assert!(run.out.contains("f:1: person: "), "{}{}", run.out, run.err);
    assert!(run.out.contains("f:1: host: "), "{}", run.out);
    assert!(!run.out.contains("q7 q7"), "{}", run.out);
    assert!(!run.out.contains("zyxowner"), "{}", run.out);
}

#[test]
fn an_allow_line_holds_on_the_whole_line_or_not_at_all() {
    let line = format!("zyxexample {}zyxhost7\n", "ab ".repeat(700_000));
    let patterns = "host (?<![a-z])zyxhost[0-9]+\n@allow-line host zyxexample(?![^\\n]*zyxhost)\n";
    let run = scan_of(patterns, &[("f", &line)]);
    assert_eq!(run.status, 1, "{}{}", run.out, run.err);
    assert!(run.out.contains("f:1: host: "), "{}", run.out);
}

#[test]
fn allow_in_takes_out_what_it_matches_in_the_named_files_only() {
    let rules = "person \\bAlice\\b\nperson \\balic\\b\nmail [a-z]+@example\\.org\n\
                 @allow-in *CLA.md person \\bAlice\\b\n@allow-in * mail \\bbot@example\\.org\n";
    let run = scan_of(
        rules,
        &[
            ("CLA.md", "Alice\n"),
            ("other", "Alice\n"),
            ("LICENSE", "bot@example.org\n"),
            ("m", "bot@example.org and eve@example.org\n"),
        ],
    );
    assert!(!run.out.contains("CLA.md"), "{}", run.out);
    assert!(run.out.contains("other:1: person"), "{}", run.out);
    assert!(!run.out.contains("LICENSE"), "{}", run.out);
    assert!(run.out.contains("m:1: mail"), "{}", run.out);
    // the rest of an allowed line is still judged
    let run = scan_of(rules, &[("CLA.md", "Alice, login alic\n")]);
    assert!(run.out.contains("CLA.md:1: person"), "{}", run.out);
}

#[test]
fn an_allow_in_expression_that_gives_up_takes_out_nothing() {
    let rules = "host zyxhost[0-9]+\n@allow-in * host zyxhost7|(?:(a)|\\1)+(?=b)\n";
    let run = scan_of(rules, &[("f", "zyxhost7\n")]);
    assert_eq!(run.status, 0, "{}{}", run.out, run.err);
    let line = format!("zyxhost7 {}\n", "a".repeat(60));
    let run = scan_of(rules, &[("f", &line)]);
    assert!(run.out.contains("f:1: host: "), "{}{}", run.out, run.err);
}
