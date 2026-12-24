// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! Integration tests for the unified `check` library.
//!
//! Secret-shaped test strings are assembled at run time from pieces on
//! separate lines so that no single source line carries a full secret shape.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use check::{check_tree, CheckOptions, Part, PartStatus};
use tempfile::TempDir;

fn secret_pieces() -> (
    String,
    String,
    String,
    String,
    String,
    String,
    String,
    String,
) {
    // Each piece is joined only at run time; no single line below holds a
    // complete secret shape.
    let pem = format!("{}{}", "-----BEGIN ", concat!("RSA ", "PRIVATE KEY-----"));
    let age = format!(
        "{}{}",
        "AGE-SECRET-KEY-",
        concat!("1", "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA")
    );
    let gh = format!(
        "{}{}",
        "gh",
        concat!("p_", "abcdefghijklmnopqrstuvwxyz0123456789")
    );
    let aws = format!("{}{}", "AK", concat!("IA", "0123456789ABCDEF"));
    let google = format!(
        "{}{}",
        "AI",
        concat!("za", "abcdefghijklmnopqrstuvwxyz012345678")
    );
    let slack = format!("{}{}", "xox", concat!("b-", "1234567890abcdef"));
    let stripe = format!("{}{}", "sk_live_", "abcdefghijklmnopqrst");
    let generic_value = "Zx9Qw8Er7Ty6Ui5Op4As".to_string();
    (pem, age, gh, aws, google, slack, stripe, generic_value)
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

    fn put_bytes(&self, rel: &str, data: &[u8]) {
        let path = self.tree.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("dirs");
        }
        fs::write(&path, data).expect("write");
    }

    fn check(&self, opts: &CheckOptions) -> check::CheckReport {
        check_tree(&self.tree, opts).expect("check runs")
    }

    fn patterns(&self, text: &str) -> String {
        let path = self.root.join("patterns.txt");
        fs::write(&path, text).expect("write patterns");
        path.to_str().expect("utf-8").to_string()
    }

    fn has_kind(&self, report: &check::CheckReport, kind: &str) -> bool {
        report.findings.iter().any(|f| f.kind == kind)
    }
}

fn base_opts() -> CheckOptions {
    CheckOptions {
        patterns_file: None,
        pattern_list_file: None,
        refs_file: None,
        not: Vec::new(),
        require_patterns: false,
        allow_file: None,
        no_allow: false,
        exclude: Vec::new(),
        allow_licences: Vec::new(),
    }
}

fn licensed_tree(f: &Fixture) {
    // Minimal REUSE-clean tree: REUSE.toml aggregate covers everything, and
    // both licence texts exist.
    f.put(
        "REUSE.toml",
        "version = 1\n[[annotations]]\npath = \"**\"\nprecedence = \"aggregate\"\nSPDX-License-Identifier = \"MIT OR Apache-2.0\"\n",
    );
    f.put("LICENSES/MIT.txt", "MIT licence text\n");
    f.put("LICENSES/Apache-2.0.txt", "Apache licence text\n");
}

// ── Private part ─────────────────────────────────────────────────────────────

#[test]
fn private_clean_and_dirty_masked() {
    let f = Fixture::new();
    licensed_tree(&f);
    let pats = f.patterns("host box-secret-host\n");
    f.put("a.txt", "a perfectly ordinary sentence\n");
    let opts = CheckOptions {
        patterns_file: Some(pats.clone()),
        ..base_opts()
    };
    let r = f.check(&opts);
    assert_eq!(r.parts[&Part::Private], PartStatus::Pass, "{r:?}");
    assert!(r.is_clean(), "{r:?}");

    f.put("a.txt", "connect to box-secret-host now\n");
    let r = f.check(&opts);
    assert_eq!(r.parts[&Part::Private], PartStatus::Fail);
    assert!(!r.is_clean());
    assert!(r.findings.iter().any(|x| x.part == Part::Private));
    for finding in &r.findings {
        assert!(
            !finding.excerpt.contains("box-secret-host"),
            "excerpt leaked the value: {}",
            finding.excerpt
        );
        assert!(!finding.path.contains("box-secret-host"));
    }
}

#[test]
fn private_absent_patterns_skipped_unless_required() {
    let f = Fixture::new();
    licensed_tree(&f);
    f.put("a.txt", "hello\n");
    let r = f.check(&base_opts());
    assert_eq!(r.parts[&Part::Private], PartStatus::Skipped, "{r:?}");

    let mut opts = base_opts();
    opts.require_patterns = true;
    let err = check_tree(&f.tree, &opts).expect_err("must error");
    assert!(err.0.contains("patterns"), "{err}");
}

// ── Secrets part ─────────────────────────────────────────────────────────────

#[test]
fn secrets_strict_rules() {
    let (pem, age, gh, _, _, _, _, _) = secret_pieces();
    // the post-quantum form of an age identity, joined at run time like the other pieces
    let age_pq = format!(
        "{}{}",
        "AGE-SECRET-KEY-PQ-",
        format_args!("1{}", "Q".repeat(58))
    );
    for (name, value, kind) in [
        ("pem.txt", pem.as_str(), "private-key"),
        ("age.txt", age.as_str(), "age-key"),
        ("age-pq.txt", age_pq.as_str(), "age-key"),
        ("gh.txt", gh.as_str(), "github-token"),
    ] {
        let f = Fixture::new();
        licensed_tree(&f);
        f.put(name, &format!("value is {value} here\n"));
        let r = f.check(&base_opts());
        assert_eq!(r.parts[&Part::Secrets], PartStatus::Fail, "{name}: {r:?}");
        assert!(f.has_kind(&r, kind), "{name} missing {kind}: {r:?}");
        for finding in &r.findings {
            assert!(
                !finding.excerpt.contains(value),
                "leaked: {}",
                finding.excerpt
            );
        }
    }
}

#[test]
fn secrets_token_rules_and_allow() {
    let (_, _, _, aws, google, slack, stripe, _) = secret_pieces();
    for (name, value, kind) in [
        ("aws.txt", aws.as_str(), "aws-key"),
        ("g.txt", google.as_str(), "google-api-key"),
        ("sl.txt", slack.as_str(), "slack-token"),
        ("st.txt", stripe.as_str(), "stripe-key"),
    ] {
        let f = Fixture::new();
        licensed_tree(&f);
        f.put(name, &format!("k = {value}\n"));
        let r = f.check(&base_opts());
        assert!(f.has_kind(&r, kind), "{name} missing {kind}: {r:?}");
        for finding in &r.findings {
            assert!(
                !finding.excerpt.contains(value),
                "leaked: {}",
                finding.excerpt
            );
        }
        // .leak-allow waives token class for that path+kind
        f.put(
            ".leak-allow",
            &format!("{name} {kind} documented fixture value for testing\n"),
        );
        let r2 = f.check(&base_opts());
        assert!(!f.has_kind(&r2, kind), "{name} should be waived: {r2:?}");
    }
}

#[test]
fn secrets_generic_and_fixture_skip() {
    let (_, _, _, _, _, _, _, generic_value) = secret_pieces();
    let f = Fixture::new();
    licensed_tree(&f);
    f.put("cfg.txt", &format!("password = {generic_value}\n"));
    let r = f.check(&base_opts());
    assert!(f.has_kind(&r, "generic-secret"), "{r:?}");
    for finding in &r.findings {
        assert!(!finding.excerpt.contains(&generic_value), "leaked");
    }

    // under testdata/ the generic rule is skipped
    let f2 = Fixture::new();
    licensed_tree(&f2);
    f2.put("testdata/cfg.txt", &format!("password = {generic_value}\n"));
    let r2 = f2.check(&base_opts());
    assert!(!f2.has_kind(&r2, "generic-secret"), "{r2:?}");

    // placeholder and short values are not findings
    let f3 = Fixture::new();
    licensed_tree(&f3);
    f3.put(
        "cfg.txt",
        "password = ${SOME_PLACEHOLDER_VALUE}\ntoken = short\n",
    );
    let r3 = f3.check(&base_opts());
    assert!(!f3.has_kind(&r3, "generic-secret"), "{r3:?}");
}

#[test]
fn secrets_inline_marker_waives_strict_but_allow_file_does_not() {
    let (pem, _, _, aws, _, _, _, _) = secret_pieces();
    // inline marker on the same line waives strict
    let f = Fixture::new();
    licensed_tree(&f);
    f.put(
        "k.txt",
        &format!("{pem} # push-guard: allow fixture key for tests\n"),
    );
    let r = f.check(&base_opts());
    assert!(!f.has_kind(&r, "private-key"), "{r:?}");

    // marker on the preceding line waives strict
    let f2 = Fixture::new();
    licensed_tree(&f2);
    f2.put(
        "k.txt",
        &format!("# push-guard: allow fixture key for tests\n{pem}\n"),
    );
    let r2 = f2.check(&base_opts());
    assert!(!f2.has_kind(&r2, "private-key"), "{r2:?}");

    // .leak-allow never waives strict
    let f3 = Fixture::new();
    licensed_tree(&f3);
    f3.put("k.txt", &format!("{pem}\n"));
    f3.put(
        ".leak-allow",
        "k.txt private-key documented fixture key for testing\n",
    );
    let r3 = f3.check(&base_opts());
    assert!(f3.has_kind(&r3, "private-key"), "{r3:?}");

    // testdata/ never waives strict either
    let f4 = Fixture::new();
    licensed_tree(&f4);
    f4.put("testdata/k.txt", &format!("{pem}\n"));
    let r4 = f4.check(&base_opts());
    assert!(f4.has_kind(&r4, "private-key"), "{r4:?}");

    // inline marker also waives token class
    let f5 = Fixture::new();
    licensed_tree(&f5);
    f5.put(
        "k.txt",
        &format!("{aws} # push-guard: allow fixture token\n"),
    );
    let r5 = f5.check(&base_opts());
    assert!(!f5.has_kind(&r5, "aws-key"), "{r5:?}");
}

#[test]
fn secrets_file_name_rules() {
    let f = Fixture::new();
    licensed_tree(&f);
    f.put(".env", "EXAMPLE=1\n");
    let r = f.check(&base_opts());
    assert!(f.has_kind(&r, "secret-file-name"), "{r:?}");

    let f2 = Fixture::new();
    licensed_tree(&f2);
    f2.put(".env.example", "EXAMPLE=1\n");
    let r2 = f2.check(&base_opts());
    assert!(!f2.has_kind(&r2, "secret-file-name"), "{r2:?}");

    let f3 = Fixture::new();
    licensed_tree(&f3);
    f3.put("id_rsa", "not really a key\n");
    f3.put("cert.p12", "binary-ish\n");
    let r3 = f3.check(&base_opts());
    assert!(f3.has_kind(&r3, "secret-file-name"), "{r3:?}");

    // .leak-allow waives the file-name rule for that path
    let f4 = Fixture::new();
    licensed_tree(&f4);
    f4.put("id_rsa", "not really a key\n");
    f4.put(
        ".leak-allow",
        "id_rsa secret-file-name documented fixture file name\n",
    );
    let r4 = f4.check(&base_opts());
    assert!(!f4.has_kind(&r4, "secret-file-name"), "{r4:?}");
}

#[test]
fn secrets_yaml_rule() {
    let f = Fixture::new();
    licensed_tree(&f);
    f.put("secrets.yaml", "password: hunter2hunter2hunter2\n");
    let r = f.check(&base_opts());
    assert!(f.has_kind(&r, "unencrypted-secrets-yaml"), "{r:?}");

    // a non-Secret kind carries no value
    let f2 = Fixture::new();
    licensed_tree(&f2);
    f2.put(
        "secrets.yaml",
        "apiVersion: bitnami.com/v1alpha1\nkind: SealedSecret\nmetadata:\n  name: x\n",
    );
    let r2 = f2.check(&base_opts());
    assert!(!f2.has_kind(&r2, "unencrypted-secrets-yaml"), "{r2:?}");

    // encrypted (ENC[) passes
    let f3 = Fixture::new();
    licensed_tree(&f3);
    f3.put("secrets.yaml", "data: ENC[AES256_GCM,data:xyz]\n");
    let r3 = f3.check(&base_opts());
    assert!(!f3.has_kind(&r3, "unencrypted-secrets-yaml"), "{r3:?}");

    // plain kind: Secret is still flagged
    let f4 = Fixture::new();
    licensed_tree(&f4);
    f4.put("secrets.yaml", "kind: Secret\nstringData:\n  k: v\n");
    let r4 = f4.check(&base_opts());
    assert!(f4.has_kind(&r4, "unencrypted-secrets-yaml"), "{r4:?}");
}

// ── Licence part ─────────────────────────────────────────────────────────────

#[test]
fn licence_inline_sidecar_and_missing() {
    // inline header
    let f = Fixture::new();
    f.put("a.rs", "// SPDX-License-Identifier: MIT\nfn main() {}\n");
    f.put("LICENSES/MIT.txt", "MIT text\n");
    let r = f.check(&base_opts());
    assert_eq!(r.parts[&Part::Licence], PartStatus::Pass, "{r:?}");

    // sidecar
    let f2 = Fixture::new();
    f2.put("data.bin", "not text but covered\n");
    f2.put("data.bin.license", "SPDX-License-Identifier: Apache-2.0\n");
    f2.put("LICENSES/Apache-2.0.txt", "Apache text\n");
    let r2 = f2.check(&base_opts());
    assert_eq!(r2.parts[&Part::Licence], PartStatus::Pass, "{r2:?}");

    // missing
    let f3 = Fixture::new();
    f3.put("a.txt", "no licence anywhere\n");
    let r3 = f3.check(&base_opts());
    assert_eq!(r3.parts[&Part::Licence], PartStatus::Fail);
    assert!(f3.has_kind(&r3, "missing-licence"), "{r3:?}");
}

#[test]
fn licence_reuse_precedence() {
    // closest: REUSE.toml only fills in when the file has none
    let f = Fixture::new();
    f.put(
        "REUSE.toml",
        "version = 1\n[[annotations]]\npath = \"**\"\nprecedence = \"closest\"\nSPDX-License-Identifier = \"MIT\"\n",
    );
    f.put("a.txt", "// SPDX-License-Identifier: Apache-2.0\nbody\n");
    f.put("b.txt", "plain body\n");
    f.put("LICENSES/MIT.txt", "MIT\n");
    f.put("LICENSES/Apache-2.0.txt", "Apache\n");
    let r = f.check(&base_opts());
    assert_eq!(r.parts[&Part::Licence], PartStatus::Pass, "{r:?}");

    // aggregate: merges with the file header -> both texts required
    let f2 = Fixture::new();
    f2.put(
        "REUSE.toml",
        "version = 1\n[[annotations]]\npath = \"**\"\nprecedence = \"aggregate\"\nSPDX-License-Identifier = \"MIT\"\n",
    );
    f2.put("a.txt", "// SPDX-License-Identifier: Apache-2.0\nbody\n");
    f2.put("LICENSES/MIT.txt", "MIT\n");
    // Apache-2.0.txt deliberately missing
    let r2 = f2.check(&base_opts());
    assert!(f2.has_kind(&r2, "missing-licence-text"), "{r2:?}");

    // override: REUSE.toml replaces the file header
    let f3 = Fixture::new();
    f3.put(
        "REUSE.toml",
        "version = 1\n[[annotations]]\npath = \"**\"\nprecedence = \"override\"\nSPDX-License-Identifier = \"MIT\"\n",
    );
    f3.put("a.txt", "// SPDX-License-Identifier: GPL-3.0-only\nbody\n");
    f3.put("LICENSES/MIT.txt", "MIT\n");
    let r3 = f3.check(&base_opts());
    assert_eq!(r3.parts[&Part::Licence], PartStatus::Pass, "{r3:?}");
}

#[test]
fn licence_missing_text_unused_text_and_disallowed() {
    // missing LICENSES/<ID>.txt
    let f = Fixture::new();
    f.put("a.txt", "// SPDX-License-Identifier: MIT\nbody\n");
    let r = f.check(&base_opts());
    assert!(f.has_kind(&r, "missing-licence-text"), "{r:?}");
    assert!(!f.has_kind(&r, "cargo-licence-mismatch"), "{r:?}");

    // unused LICENSES/<ID>.txt
    let f2 = Fixture::new();
    f2.put("a.txt", "// SPDX-License-Identifier: MIT\nbody\n");
    f2.put("LICENSES/MIT.txt", "MIT\n");
    f2.put("LICENSES/GPL-3.0-only.txt", "never referenced\n");
    let r2 = f2.check(&base_opts());
    assert!(f2.has_kind(&r2, "unused-licence-text"), "{r2:?}");

    // --allow-licence rejection and acceptance
    let f3 = Fixture::new();
    f3.put("a.txt", "// SPDX-License-Identifier: GPL-3.0-only\nbody\n");
    f3.put("LICENSES/GPL-3.0-only.txt", "GPL\n");
    let mut opts = base_opts();
    opts.allow_licences = vec!["MIT".to_string()];
    let r3 = f3.check(&opts);
    assert!(f3.has_kind(&r3, "disallowed-licence"), "{r3:?}");
    opts.allow_licences = vec!["GPL-3.0-only".to_string()];
    let r4 = f3.check(&opts);
    assert!(!f3.has_kind(&r4, "disallowed-licence"), "{r4:?}");
    assert_eq!(r4.parts[&Part::Licence], PartStatus::Pass, "{r4:?}");
}

#[test]
fn licence_cargo_match_and_mismatch() {
    // match: Cargo licence agrees with the covered set
    let f = Fixture::new();
    f.put("src.rs", "// SPDX-License-Identifier: MIT\nfn f() {}\n");
    f.put("LICENSES/MIT.txt", "MIT\n");
    f.put(
        "Cargo.toml",
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nlicense = \"MIT\"\n",
    );
    // Cargo.toml itself needs coverage (inline header here)
    f.put(
        "Cargo.toml",
        "// SPDX-License-Identifier: MIT\n[package]\nname = \"demo\"\nversion = \"0.1.0\"\nlicense = \"MIT\"\n",
    );
    let r = f.check(&base_opts());
    assert!(!f.has_kind(&r, "cargo-licence-mismatch"), "{r:?}");
    assert_eq!(r.parts[&Part::Licence], PartStatus::Pass, "{r:?}");

    // mismatch: Cargo declares a licence with no text in the tree
    let f2 = Fixture::new();
    f2.put("src.rs", "// SPDX-License-Identifier: MIT\nfn f() {}\n");
    f2.put("LICENSES/MIT.txt", "MIT\n");
    f2.put(
        "Cargo.toml",
        "// SPDX-License-Identifier: MIT\n[package]\nname = \"demo\"\nversion = \"0.1.0\"\nlicense = \"GPL-3.0-only\"\n",
    );
    let r2 = f2.check(&base_opts());
    assert!(f2.has_kind(&r2, "cargo-licence-mismatch"), "{r2:?}");

    // workspace-inherited licence
    let f3 = Fixture::new();
    f3.put("src.rs", "// SPDX-License-Identifier: MIT\nfn f() {}\n");
    f3.put("LICENSES/MIT.txt", "MIT\n");
    f3.put(
        "Cargo.toml",
        "// SPDX-License-Identifier: MIT\n[workspace]\nmembers = [\"demo\"]\n[workspace.package]\nlicense = \"MIT\"\n",
    );
    f3.put(
        "demo/Cargo.toml",
        "// SPDX-License-Identifier: MIT\n[package]\nname = \"demo\"\nlicense.workspace = true\n",
    );
    let r3 = f3.check(&base_opts());
    assert!(!f3.has_kind(&r3, "cargo-licence-mismatch"), "{r3:?}");

    // disallowed Cargo licence
    let f4 = Fixture::new();
    f4.put(
        "src.rs",
        "// SPDX-License-Identifier: GPL-3.0-only\nfn f() {}\n",
    );
    f4.put("LICENSES/GPL-3.0-only.txt", "GPL\n");
    f4.put(
        "Cargo.toml",
        "// SPDX-License-Identifier: GPL-3.0-only\n[package]\nname = \"demo\"\nlicense = \"GPL-3.0-only\"\n",
    );
    let mut opts = base_opts();
    opts.allow_licences = vec!["MIT".to_string()];
    let r4 = f4.check(&opts);
    assert!(f4.has_kind(&r4, "cargo-licence-mismatch"), "{r4:?}");
    assert!(f4.has_kind(&r4, "disallowed-licence"), "{r4:?}");
}

#[test]
fn licence_binary_uncovered_is_flagged() {
    let f = Fixture::new();
    licensed_tree(&f);
    // covered binary via REUSE.toml aggregate passes
    f.put_bytes("blob.bin", b"\x00\x01\x02\x03");
    let r = f.check(&base_opts());
    assert!(!f.has_kind(&r, "missing-licence"), "{r:?}");

    let f2 = Fixture::new();
    f2.put_bytes("blob.bin", b"\x00\x01\x02\x03");
    let r2 = f2.check(&base_opts());
    assert!(f2.has_kind(&r2, "missing-licence"), "{r2:?}");
}

// ── History ──────────────────────────────────────────────────────────────────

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

#[test]
fn history_catches_secret_added_then_removed() {
    let (_, _, _, aws, _, _, _, _) = secret_pieces();
    let f = Fixture::new();
    let repo = f.root.join("repo");
    fs::create_dir_all(&repo).expect("repo dir");
    git(&repo, &["init", "-q", "-b", "main"]);
    let write = |rel: &str, text: &str| {
        let path = repo.join(rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("dirs");
        }
        fs::write(&path, text).expect("write");
    };
    // Write the REUSE-clean licence files directly into the repo.
    write(
        "REUSE.toml",
        "version = 1\n[[annotations]]\npath = \"**\"\nprecedence = \"aggregate\"\nSPDX-License-Identifier = \"MIT OR Apache-2.0\"\n",
    );
    write("LICENSES/MIT.txt", "MIT licence text\n");
    write("LICENSES/Apache-2.0.txt", "Apache licence text\n");
    write("a.txt", "clean start\n");
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "start"]);
    write("a.txt", &format!("clean start\nkey = {aws}\n"));
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "add a key"]);
    write("a.txt", "clean start\n");
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "remove it"]);

    let repo_s = repo.to_str().expect("utf-8");
    let report = check::check_history(repo_s, "HEAD", &base_opts()).expect("history check runs");
    assert_eq!(report.parts[&Part::Secrets], PartStatus::Fail, "{report:?}");
    assert!(
        report.findings.iter().any(|x| x.kind == "aws-key"),
        "{report:?}"
    );
    for finding in &report.findings {
        assert!(
            !finding.excerpt.contains(&aws),
            "leaked: {}",
            finding.excerpt
        );
    }
    // the tree at HEAD is clean for secrets
    let tree_report = check::check_git(repo_s, "HEAD", &base_opts()).expect("git check runs");
    assert!(
        !tree_report
            .findings
            .iter()
            .any(|x| x.part == Part::Secrets && x.kind == "aws-key"),
        "{tree_report:?}"
    );
}
