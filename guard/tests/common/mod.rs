// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! A bare repository, a working repository, and the guard data directory, for tests that run a
//! hook the way the forge does. Every secret-like or attribution-like text a test needs is
//! assembled at run time from halves, so no file here carries a literal of either shape.
#![allow(dead_code)]

use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::{RwLock, RwLockReadGuard};

use tempfile::TempDir;

/// One process-wide lock from writing an executable until the fork. A thread that forks while
/// another still holds a stub's write handle passes that handle to its child, and the exec of the
/// stub then fails with ETXTBSY. A writer holds the lock exclusively until the file is closed and
/// marked executable; every spawn of these tests holds it shared for the fork only.
static FORK_GATE: RwLock<()> = RwLock::new(());

fn shared() -> RwLockReadGuard<'static, ()> {
    FORK_GATE.read().unwrap_or_else(|e| e.into_inner())
}

/// Write a stub executable under the exclusive gate.
pub fn write_exec(path: &Path, body: &str) {
    let _exclusive = FORK_GATE.write().unwrap_or_else(|e| e.into_inner());
    fs::write(path, body).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

pub trait Gated {
    fn gated_spawn(&mut self) -> std::io::Result<Child>;
    fn gated_output(&mut self) -> std::io::Result<Output>;
}

impl Gated for Command {
    fn gated_spawn(&mut self) -> std::io::Result<Child> {
        let _shared = shared();
        self.spawn()
    }

    fn gated_output(&mut self) -> std::io::Result<Output> {
        let child = self
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .gated_spawn()?;
        child.wait_with_output()
    }
}

pub const ZERO: &str = "0000000000000000000000000000000000000000";

pub fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .gated_output()
        .expect("git runs");
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim_end().to_string()
}

pub struct Outcome {
    pub code: i32,
    pub stderr: String,
}

pub struct Forge {
    pub tmp: TempDir,
    pub bare: PathBuf,
    pub work: PathBuf,
    /// the guard data directory: policy files, and where `install_program` puts the binary
    pub guard: PathBuf,
    pub base: String,
}

pub fn policy(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data")
        .join(name)
}

impl Forge {
    pub fn new() -> Forge {
        let tmp = tempfile::tempdir().expect("a temporary directory");
        let bare = tmp.path().join("repositories/org/repo.git");
        let work = tmp.path().join("work");
        let guard = tmp.path().join("guard");
        fs::create_dir_all(bare.parent().unwrap()).unwrap();
        fs::create_dir_all(&work).unwrap();
        fs::create_dir_all(&guard).unwrap();
        git(
            tmp.path(),
            &["init", "-q", "--bare", "-b", "main", bare.to_str().unwrap()],
        );
        git(
            tmp.path(),
            &["init", "-q", "-b", "main", work.to_str().unwrap()],
        );
        for data in ["patterns.sh", "secret-scan-allow.list", "moved-from.list"] {
            fs::copy(policy(data), guard.join(data)).unwrap();
        }
        fs::write(work.join("README"), "base\n").unwrap();
        git(&work, &["add", "-A"]);
        git(&work, &["commit", "-q", "-m", "base"]);
        let base = git(&work, &["rev-parse", "HEAD"]);
        git(
            &work,
            &["push", "-q", bare.to_str().unwrap(), "main:refs/heads/main"],
        );
        Forge {
            tmp,
            bare,
            work,
            guard,
            base,
        }
    }

    /// A commit on top of `parent` with the given files and message; its objects reach the bare
    /// repository WITHOUT a ref, as in pre-receive.
    pub fn commit(&self, parent: &str, message: &str, files: &[(&str, &str)]) -> String {
        git(&self.work, &["reset", "-q", "--hard", parent]);
        git(&self.work, &["clean", "-qfd"]);
        for (path, content) in files {
            let full = self.work.join(path);
            fs::create_dir_all(full.parent().unwrap()).unwrap();
            fs::write(full, format!("{content}\n")).unwrap();
        }
        git(&self.work, &["add", "-A"]);
        git(
            &self.work,
            &["commit", "-q", "--allow-empty", "-m", message],
        );
        let sha = git(&self.work, &["rev-parse", "HEAD"]);
        self.objects(&sha);
        sha
    }

    pub fn objects(&self, sha: &str) {
        // a fetch into the bare repository runs no pre-receive hook, even when one is installed
        git(
            &self.bare,
            &[
                "fetch",
                "-q",
                self.work.to_str().unwrap(),
                &format!("{sha}:refs/scratch/x"),
            ],
        );
        git(&self.bare, &["update-ref", "-d", "refs/scratch/x"]);
    }

    /// The same for a tree or any object that no commit holds.
    pub fn objects_of(&self, oid: &str) {
        git(&self.work, &["tag", "-f", "keep-tree", oid]);
        git(
            &self.bare,
            &[
                "fetch",
                "-q",
                self.work.to_str().unwrap(),
                "refs/tags/keep-tree:refs/scratch/t",
            ],
        );
        git(&self.bare, &["update-ref", "-d", "refs/scratch/t"]);
    }

    /// Run `<program> <hook>` inside the bare repository with one pushed ref on stdin.
    pub fn run(&self, program: &str, hook: &str, update: &str, env: &[(&str, &str)]) -> Outcome {
        let mut cmd = Command::new(program);
        cmd.arg(hook)
            .current_dir(&self.bare)
            .env("GUARD_DIR", &self.guard);
        for (k, v) in env {
            cmd.env(k, v);
        }
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .gated_spawn()
            .expect("the program starts");
        child
            .stdin
            .take()
            .unwrap()
            .write_all(format!("{update}\n").as_bytes())
            .unwrap();
        let out = child.wait_with_output().unwrap();
        Outcome {
            code: out.status.code().unwrap_or(-1),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        }
    }

    pub fn hook(&self, hook: &str, new: &str, refname: &str) -> Outcome {
        self.run(bin(), hook, &format!("{} {new} {refname}", self.base), &[])
    }

    pub fn edit_policy(&self, from: &str, to: &str) {
        let path = self.guard.join("patterns.sh");
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains(from), "the policy has no {from:?}");
        fs::write(path, text.replacen(from, to, 1)).unwrap();
    }
}

pub fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_cidx-guard")
}

/// Copy a program into place as an executable, under the same exclusive gate as `write_exec`.
pub fn copy_exec(from: &Path, to: &Path) {
    let _exclusive = FORK_GATE.write().unwrap_or_else(|e| e.into_inner());
    fs::copy(from, to).unwrap();
    fs::set_permissions(to, fs::Permissions::from_mode(0o755)).unwrap();
}

/// The two halves of an attribution line and of a token, joined here.
pub fn ai_name() -> String {
    ["Cl", "aude"].concat()
}

pub fn fake_token() -> String {
    ["AKIA", "IOSFODNN7EXAMPLE"].concat()
}

/// Run git in `dir` with `input` on stdin.
pub fn run_with_stdin(dir: &str, args: &[&str], input: &str) {
    let mut child = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .stdin(Stdio::piped())
        .gated_spawn()
        .expect("git runs");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    assert!(child.wait().unwrap().success(), "git {args:?}");
}

/// Run git in `dir` with `input` on stdin and return its stdout.
pub fn git_stdin(dir: &Path, args: &[&str], input: impl AsRef<[u8]>) -> String {
    let mut child = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .gated_spawn()
        .expect("git runs");
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_ref())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success(), "git {args:?}");
    String::from_utf8_lossy(&out.stdout).trim_end().to_string()
}
