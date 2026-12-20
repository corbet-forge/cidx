// SPDX-License-Identifier: MIT OR Apache-2.0
//! The production shape, end to end: one binary beside the policy files, reached through four
//! symlinks named like the hooks inside a bare repository's `hooks/pre-receive.d/`, run by a
//! dispatcher script that does what Forgejo's does, driven by a real `git push`. No `GUARD_DIR`:
//! the data directory is found from the binary's own location, as on the forge.
//!
//! `CIDX_GUARD_BIN` names the binary under test (the release build for musl runs this same file
//! with that variable set); without it the binary cargo built is used.

mod common;
use common::*;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;
use std::process::Command;

/// What Forgejo writes as `hooks/pre-receive`: run every executable regular file of
/// `pre-receive.d`, hand each the same stdin, fail with the first non-zero exit.
const DISPATCHER: &str = r#"#!/usr/bin/env bash
data=$(cat)
exitcodes=""
hookname=$(basename $0)
GIT_DIR=${GIT_DIR:-$(dirname $0)}
for hook in ${GIT_DIR}/hooks/${hookname}.d/*; do
test -x "${hook}" && test -f "${hook}" || continue
echo "${data}" | "${hook}"
exitcodes="${exitcodes} $?"
done
for i in ${exitcodes}; do
[ ${i} -eq 0 ] || exit ${i}
done
"#;

const HOOKS: [&str; 4] = [
    "secret-scan",
    "ai-attribution",
    "forbidden-commits",
    "credential-paths",
];

fn binary() -> PathBuf {
    std::env::var_os("CIDX_GUARD_BIN")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(bin()))
}

struct Pushed {
    ok: bool,
    stderr: String,
}

struct Shape {
    forge: Forge,
}

impl Shape {
    fn new() -> Shape {
        let forge = Forge::new();
        // the data directory of the forge: the program, the policy files and the generated list
        fs::copy(binary(), forge.guard.join("cidx-guard")).unwrap();
        executable(&forge.guard.join("cidx-guard"));
        fs::write(
            forge.guard.join("forbidden-commits.list"),
            "# declared: none\n",
        )
        .unwrap();
        let hooks = forge.bare.join("hooks");
        fs::create_dir_all(hooks.join("pre-receive.d")).unwrap();
        fs::write(hooks.join("pre-receive"), DISPATCHER).unwrap();
        executable(&hooks.join("pre-receive"));
        for name in HOOKS {
            symlink(
                forge.guard.join("cidx-guard"),
                hooks.join("pre-receive.d").join(name),
            )
            .unwrap();
        }
        Shape { forge }
    }

    fn push(&self, sha: &str, branch: &str) -> Pushed {
        self.push_with(sha, branch, true)
    }

    fn push_with(&self, sha: &str, branch: &str, list: bool) -> Pushed {
        let mut cmd = Command::new("git");
        cmd.arg("-C").arg(&self.forge.work).args([
            "push",
            self.forge.bare.to_str().unwrap(),
            &format!("{sha}:refs/heads/{branch}"),
        ]);
        cmd.env_remove("GUARD_DIR")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null");
        if list {
            // the default list path is fixed on the forge; a test cannot create it
            cmd.env(
                "GUARD_FORBIDDEN_LIST",
                self.forge.guard.join("forbidden-commits.list"),
            );
        } else {
            cmd.env_remove("GUARD_FORBIDDEN_LIST");
        }
        let out = cmd.output().expect("git push runs");
        Pushed {
            ok: out.status.success(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        }
    }

    fn has_ref(&self, branch: &str) -> bool {
        Command::new("git")
            .arg("-C")
            .arg(&self.forge.bare)
            .args([
                "rev-parse",
                "-q",
                "--verify",
                &format!("refs/heads/{branch}"),
            ])
            .output()
            .unwrap()
            .status
            .success()
    }
}

#[test]
fn the_data_directory_is_found_from_the_binary_through_the_symlinks() {
    let s = Shape::new();
    let link = s.forge.bare.join("hooks/pre-receive.d/ai-attribution");
    assert!(fs::symlink_metadata(&link)
        .unwrap()
        .file_type()
        .is_symlink());
    // the hook names are dispatched by argv[0]; the program itself answers `patterns` (the installer's probe)
    let out = Command::new(s.forge.guard.join("cidx-guard"))
        .args(["patterns", "ai"])
        .env_remove("GUARD_DIR")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!out.stdout.is_empty());
}

#[test]
fn a_clean_push_through_the_dispatcher_is_accepted() {
    let s = Shape::new();
    let c = s
        .forge
        .commit(&s.forge.base, "a clean change", &[("src/a.txt", "hello")]);
    let p = s.push(&c, "clean");
    assert!(p.ok, "{}", p.stderr);
    assert!(s.has_ref("clean"));
}

#[test]
fn a_push_with_an_invented_secret_is_rejected_by_secret_scan() {
    let s = Shape::new();
    let c = s.forge.commit(
        &s.forge.base,
        "add config",
        &[("conf/app.env", &format!("key = {}", fake_token()))],
    );
    let p = s.push(&c, "leak");
    assert!(!p.ok);
    assert!(
        p.stderr.contains("secret-scan") && p.stderr.contains("REJECTED"),
        "{}",
        p.stderr
    );
    assert!(!s.has_ref("leak"));
}

#[test]
fn a_push_with_an_ai_trailer_is_rejected_by_ai_attribution() {
    let s = Shape::new();
    let msg = format!(
        "a change\n\nCo-Authored-By: {} <noreply@example.invalid>",
        ai_name()
    );
    let c = s.forge.commit(&s.forge.base, &msg, &[("a.txt", "hello")]);
    let p = s.push(&c, "attributed");
    assert!(!p.ok);
    assert!(p.stderr.contains("REJECTED"), "{}", p.stderr);
    assert!(!s.has_ref("attributed"));
}

#[test]
fn a_push_that_adds_a_credential_directory_file_is_rejected_by_credential_paths() {
    let s = Shape::new();
    let c = s
        .forge
        .commit(&s.forge.base, "oops", &[(".runner-credentials/token", "x")]);
    let p = s.push(&c, "cred");
    assert!(!p.ok, "{}", p.stderr);
    assert!(
        p.stderr.contains("runner credential directory"),
        "{}",
        p.stderr
    );
    assert!(!s.has_ref("cred"));
}

#[test]
fn a_push_naming_a_forbidden_commit_is_rejected_by_forbidden_commits() {
    let s = Shape::new();
    let c = s
        .forge
        .commit(&s.forge.base, "come back", &[("a.txt", "hello")]);
    fs::write(
        s.forge.guard.join("forbidden-commits.list"),
        format!("org/repo {c}\n"),
    )
    .unwrap();
    let p = s.push(&c, "forbidden");
    assert!(!p.ok, "{}", p.stderr);
    assert!(p.stderr.contains("forbidden"), "{}", p.stderr);
    assert!(!s.has_ref("forbidden"));
}

#[test]
fn without_the_generated_list_every_push_is_refused() {
    let s = Shape::new();
    let c = s
        .forge
        .commit(&s.forge.base, "a clean change", &[("a.txt", "hello")]);
    // the fixed path of the forge's volume does not exist here
    let p = s.push_with(&c, "nolist", false);
    assert!(!p.ok, "{}", p.stderr);
    assert!(p.stderr.contains("cannot read its list"), "{}", p.stderr);
}
