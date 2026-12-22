// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! End-to-end integration tests for the `cidx` binary (`cidx check`).
//!
//! Secret-shaped test strings are assembled at run time from pieces on
//! separate lines so that no single source line carries a full secret shape.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use tempfile::TempDir;

fn secret_pieces() -> (String, String, String) {
    // Each piece is joined only at run time; no single line below holds a
    // complete secret shape.
    let aws = format!("{}{}", "AK", concat!("IA", "0123456789ABCDEF"));
    let gh = format!(
        "{}{}",
        "gh",
        concat!("p_", "abcdefghijklmnopqrstuvwxyz0123456789")
    );
    let pem = format!("{}{}", "-----BEGIN ", concat!("RSA ", "PRIVATE KEY-----"));
    (aws, gh, pem)
}

struct RunOut {
    status: i32,
    stdout: String,
    stderr: String,
}

fn run_bin(args: &[&str]) -> RunOut {
    let out: Output = Command::new(env!("CARGO_BIN_EXE_cidx"))
        .args(args)
        .env_remove("LEAK_PATTERNS_FILE")
        .output()
        .expect("cidx binary runs");
    RunOut {
        status: out.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

struct Fixture {
    _tmp: TempDir,
    root: PathBuf,
    tree: PathBuf,
}

impl Fixture {
    fn new() -> Fixture {
        let tmp = tempfile::tempdir().expect("tempdir");
        let root = tmp.path().to_path_buf();
        let tree = root.join("tree");
        fs::create_dir_all(&tree).expect("tree dir");
        Fixture {
            _tmp: tmp,
            root,
            tree,
        }
    }

    fn put(&self, rel: &str, text: &str) {
        let path = self.tree.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("dirs");
        }
        fs::write(&path, text).expect("write");
    }

    fn patterns(&self, text: &str) -> String {
        let path = self.root.join("patterns.txt");
        fs::write(&path, text).expect("write patterns");
        path.to_str().expect("utf-8").to_string()
    }

    fn tree_s(&self) -> String {
        self.tree.to_str().expect("utf-8").to_string()
    }

    fn run(&self, extra: &[&str]) -> RunOut {
        let tree = self.tree_s();
        let mut args: Vec<&str> = vec!["check"];
        args.extend_from_slice(extra);
        args.push(&tree);
        run_bin(&args)
    }
}

fn licensed_tree(f: &Fixture) {
    f.put(
        "REUSE.toml",
        "version = 1\n[[annotations]]\npath = \"**\"\nprecedence = \"aggregate\"\nSPDX-License-Identifier = \"MIT OR Apache-2.0\"\n",
    );
    f.put("LICENSES/MIT.txt", "MIT licence text\n");
    f.put("LICENSES/Apache-2.0.txt", "Apache licence text\n");
}

// ── Help ───────────────────────────────────────────────────────────────────────

#[test]
fn help_top_and_check() {
    let top = run_bin(&["--help"]);
    assert_eq!(top.status, 0, "{top:?}", top = top.stderr);
    assert!(top.stdout.contains("Usage: cidx"), "{}", top.stdout);
    let chk = run_bin(&["check", "--help"]);
    assert_eq!(chk.status, 0, "{}", chk.stderr);
    assert!(chk.stdout.contains("Usage: cidx check"), "{}", chk.stdout);
}

// ── Tree mode ──────────────────────────────────────────────────────────────────

#[test]
fn clean_tree_with_patterns_passes_all_parts() {
    let f = Fixture::new();
    licensed_tree(&f);
    f.put("a.txt", "a perfectly ordinary sentence\n");
    let pats = f.patterns("host box-secret-host\n");
    let r = f.run(&["--patterns", &pats]);
    assert_eq!(r.status, 0, "stdout={} stderr={}", r.stdout, r.stderr);
    assert!(r.stdout.contains("private: pass"), "{}", r.stdout);
    assert!(r.stdout.contains("secrets: pass"), "{}", r.stdout);
    assert!(r.stdout.contains("licence: pass"), "{}", r.stdout);
}

#[test]
fn clean_tree_without_patterns_skips_private_and_require_refuses() {
    let f = Fixture::new();
    licensed_tree(&f);
    f.put("a.txt", "hello\n");
    let r = f.run(&[]);
    assert_eq!(r.status, 0, "stdout={} stderr={}", r.stdout, r.stderr);
    assert!(r.stdout.contains("private: skipped"), "{}", r.stdout);
    assert!(!r.stdout.contains("private: pass"), "{}", r.stdout);

    let r2 = f.run(&["--require-patterns"]);
    assert_eq!(r2.status, 2, "stdout={} stderr={}", r2.stdout, r2.stderr);
    assert!(
        r2.stderr.contains("patterns") || r2.stdout.contains("patterns"),
        "out={} err={}",
        r2.stdout,
        r2.stderr
    );
}

#[test]
fn dirty_tree_reports_all_three_parts_masked() {
    let (aws, _, _) = secret_pieces();
    let f = Fixture::new();
    f.put("good.rs", "// SPDX-License-Identifier: MIT\nfn main() {}\n");
    f.put("LICENSES/MIT.txt", "MIT text\n");
    f.put(
        "priv.txt",
        "// SPDX-License-Identifier: MIT\nconnect to box-secret-host now\n",
    );
    f.put(
        "sec.txt",
        &format!("// SPDX-License-Identifier: MIT\nk = {aws}\n"),
    );
    f.put("lic.txt", "no licence anywhere\n");
    let pats = f.patterns("host box-secret-host\n");
    let r = f.run(&["--patterns", &pats]);
    assert_eq!(r.status, 1, "stdout={} stderr={}", r.stdout, r.stderr);
    assert!(r.stdout.contains("priv.txt:2: private:"), "{}", r.stdout);
    assert!(r.stdout.contains("sec.txt:2: secrets:"), "{}", r.stdout);
    assert!(r.stdout.contains("lic.txt:0: licence:"), "{}", r.stdout);
    assert!(
        !r.stdout.contains("box-secret-host"),
        "leaked private value"
    );
    assert!(!r.stdout.contains(&aws), "leaked secret value");
    assert!(!r.stderr.contains("box-secret-host"));
    assert!(!r.stderr.contains(&aws));
}

#[test]
fn allow_licence_restricts_spdx_ids() {
    let f = Fixture::new();
    f.put("a.txt", "// SPDX-License-Identifier: Apache-2.0\nbody\n");
    f.put("LICENSES/Apache-2.0.txt", "Apache text\n");
    let r = f.run(&["--allow-licence", "MIT"]);
    assert_eq!(r.status, 1, "stdout={} stderr={}", r.stdout, r.stderr);
    assert!(r.stdout.contains("licence: fail"), "{}", r.stdout);

    let r2 = f.run(&["--allow-licence", "MIT", "--allow-licence", "Apache-2.0"]);
    assert_eq!(r2.status, 0, "stdout={} stderr={}", r2.stdout, r2.stderr);
    assert!(r2.stdout.contains("licence: pass"), "{}", r2.stdout);
}

#[test]
fn conflicting_targets_are_usage_errors() {
    let f = Fixture::new();
    licensed_tree(&f);
    let r = run_bin(&["check", "--git", &f.tree_s(), &f.tree_s()]);
    assert_eq!(r.status, 2, "stdout={} stderr={}", r.stdout, r.stderr);
}

#[test]
fn json_format_single_target() {
    let (aws, _, _) = secret_pieces();
    let f = Fixture::new();
    licensed_tree(&f);
    f.put("a.txt", &format!("k = {aws}\n"));
    let r = f.run(&["--format", "json"]);
    assert_eq!(r.status, 1, "stdout={} stderr={}", r.stdout, r.stderr);
    let data: serde_json::Value = serde_json::from_str(&r.stdout).expect("valid json");
    assert_eq!(data["parts"]["secrets"]["status"], "fail", "{data}");
    assert_eq!(data["parts"]["secrets"]["findings"], 1, "{data}");
    assert_eq!(data["parts"]["private"]["status"], "skipped", "{data}");
    assert_eq!(data["parts"]["licence"]["status"], "pass", "{data}");
    let findings = data["findings"].as_array().expect("findings array");
    assert_eq!(findings.len(), 1, "{data}");
    assert_eq!(findings[0]["path"], "a.txt", "{data}");
    assert_eq!(findings[0]["line"], 1, "{data}");
    assert_eq!(findings[0]["part"], "secrets", "{data}");
    assert!(!findings[0]["excerpt"].as_str().unwrap().contains(&aws));
    assert!(!r.stdout.contains(&aws));
}

// ── Git helpers ────────────────────────────────────────────────────────────────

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
        .env("GIT_CONFIG_COUNT", "1")
        .env("GIT_CONFIG_KEY_0", "commit.gpgsign")
        .env("GIT_CONFIG_VALUE_0", "false")
        .stdout(std::process::Stdio::null())
        .status()
        .expect("git runs");
    assert!(status.success(), "git {args:?}");
}

fn write_repo(repo: &Path, rel: &str, text: &str) {
    let path = repo.join(rel);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("dirs");
    }
    fs::write(&path, text).expect("write");
}

fn init_repo(parent: &Path, name: &str) -> PathBuf {
    let repo = parent.join(name);
    fs::create_dir_all(&repo).expect("repo dir");
    git(&repo, &["init", "-q", "-b", "main"]);
    write_repo(
        &repo,
        "REUSE.toml",
        "version = 1\n[[annotations]]\npath = \"**\"\nprecedence = \"aggregate\"\nSPDX-License-Identifier = \"MIT OR Apache-2.0\"\n",
    );
    write_repo(&repo, "LICENSES/MIT.txt", "MIT licence text\n");
    write_repo(&repo, "LICENSES/Apache-2.0.txt", "Apache licence text\n");
    repo
}

fn commit_all(repo: &Path, msg: &str) {
    git(repo, &["add", "-A"]);
    git(repo, &["commit", "-q", "-m", msg]);
}

// ── Git, history and sweep modes ───────────────────────────────────────────────

#[test]
fn git_mode_reads_committed_tree_not_working_tree() {
    let (aws, _, _) = secret_pieces();
    let f = Fixture::new();
    let repo = init_repo(&f.root, "repo");
    write_repo(&repo, "a.txt", "clean start\n");
    commit_all(&repo, "start");
    // Uncommitted dirty change in the working tree.
    write_repo(&repo, "a.txt", &format!("clean start\nkey = {aws}\n"));
    let repo_s = repo.to_str().expect("utf-8");
    let r = run_bin(&["check", "--git", repo_s, "--rev", "HEAD"]);
    assert_eq!(r.status, 0, "stdout={} stderr={}", r.stdout, r.stderr);
    assert!(r.stdout.contains("secrets: pass"), "{}", r.stdout);
    // Committing the dirty change makes the same invocation fail.
    commit_all(&repo, "add a key");
    let r2 = run_bin(&["check", "--git", repo_s, "--rev", "HEAD"]);
    assert_eq!(r2.status, 1, "stdout={} stderr={}", r2.stdout, r2.stderr);
    assert!(r2.stdout.contains("a.txt:2: secrets:"), "{}", r2.stdout);
    assert!(!r2.stdout.contains(&aws), "leaked secret");
}

#[test]
fn history_mode_catches_secret_added_then_removed() {
    let (_, gh, _) = secret_pieces();
    let f = Fixture::new();
    let repo = init_repo(&f.root, "repo");
    write_repo(&repo, "a.txt", "clean start\n");
    commit_all(&repo, "start");
    write_repo(&repo, "a.txt", &format!("clean start\ntoken = {gh}\n"));
    commit_all(&repo, "add a token");
    write_repo(&repo, "a.txt", "clean start\n");
    commit_all(&repo, "remove it");
    let repo_s = repo.to_str().expect("utf-8");
    let r = run_bin(&["check", "--history", repo_s, "--rev", "HEAD"]);
    assert_eq!(r.status, 1, "stdout={} stderr={}", r.stdout, r.stderr);
    assert!(r.stdout.contains("secrets: fail"), "{}", r.stdout);
    assert!(r.stdout.contains("a.txt:2: secrets:"), "{}", r.stdout);
    assert!(!r.stdout.contains(&gh), "leaked secret");
    // The tree at HEAD is clean.
    let r2 = run_bin(&["check", "--git", repo_s, "--rev", "HEAD"]);
    assert_eq!(r2.status, 0, "stdout={} stderr={}", r2.stdout, r2.stderr);
}

#[test]
fn sweep_text_and_json_are_deterministic() {
    let (aws, _, _) = secret_pieces();
    let f = Fixture::new();
    let parent = f.root.join("parent");
    fs::create_dir_all(&parent).expect("parent dir");

    let clean = init_repo(&parent, "aclean");
    write_repo(&clean, "a.txt", "clean\n");
    commit_all(&clean, "start");
    git(&clean, &["update-ref", "refs/remotes/origin/main", "HEAD"]);

    let dirty = init_repo(&parent, "bdirty");
    write_repo(&dirty, "a.txt", &format!("k = {aws}\n"));
    commit_all(&dirty, "start");
    git(&dirty, &["update-ref", "refs/remotes/origin/main", "HEAD"]);

    let plain = parent.join("cplain");
    fs::create_dir_all(&plain).expect("plain dir");
    fs::write(plain.join("note.txt"), "not a repository\n").expect("note");

    let parent_s = parent.to_str().expect("utf-8");
    let r = run_bin(&["check", "--sweep", parent_s]);
    assert_eq!(r.status, 1, "stdout={} stderr={}", r.stdout, r.stderr);
    assert!(r.stdout.contains("aclean:"), "{}", r.stdout);
    assert!(r.stdout.contains("clean"), "{}", r.stdout);
    assert!(r.stdout.contains("bdirty:"), "{}", r.stdout);
    assert!(r.stdout.contains("findings"), "{}", r.stdout);
    assert!(!r.stdout.contains("cplain"), "non-repo must be ignored");
    assert!(!r.stdout.contains(&aws), "leaked secret");

    let r_again = run_bin(&["check", "--sweep", parent_s]);
    assert_eq!(r.stdout, r_again.stdout, "text sweep must be deterministic");

    let rj = run_bin(&["check", "--sweep", parent_s, "--format", "json"]);
    assert_eq!(rj.status, 1, "stdout={} stderr={}", rj.stdout, rj.stderr);
    let data: serde_json::Value = serde_json::from_str(&rj.stdout).expect("valid json");
    let repos = data["repos"].as_array().expect("repos array");
    assert_eq!(repos.len(), 2, "{data}");
    assert_eq!(repos[0]["repo"], "aclean", "{data}");
    assert_eq!(repos[0]["verdict"], "clean", "{data}");
    assert_eq!(repos[1]["repo"], "bdirty", "{data}");
    assert_eq!(repos[1]["verdict"], "findings", "{data}");
    assert_eq!(repos[1]["parts"]["secrets"]["status"], "fail", "{data}");
    assert!(!rj.stdout.contains(&aws), "leaked secret in json");
}

// ── Self-check ─────────────────────────────────────────────────────────────────

#[test]
fn self_check_on_workspace_passes() {
    let ws = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("workspace dir")
        .to_str()
        .expect("utf-8")
        .to_string();
    let r = run_bin(&[
        "check",
        "--allow-licence",
        "LGPL-3.0-only",
        "--allow-licence",
        "LGPL-3.0-linking-exception",
        "--format",
        "json",
        &ws,
    ]);
    assert_eq!(r.status, 0, "stdout={} stderr={}", r.stdout, r.stderr);
    let data: serde_json::Value = serde_json::from_str(&r.stdout).expect("valid json");
    assert_eq!(data["parts"]["secrets"]["status"], "pass", "{data}");
    assert_eq!(data["parts"]["licence"]["status"], "pass", "{data}");
    assert_eq!(data["parts"]["private"]["status"], "skipped", "{data}");
}
