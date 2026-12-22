// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! The one-source rule of the policy file (the old `ci/check-guard-patterns.sh`, the part that
//! is about the data): `patterns.sh` defines everything the hooks read, every rule compiles,
//! and the AI pattern reaches a program outside the forge through `cidx-guard patterns`.

use std::path::Path;
use std::process::Command;

use guard::{ere, shdata};

fn data() -> shdata::Vars {
    let text = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/patterns.sh"),
    )
    .unwrap();
    shdata::parse(&text).expect("patterns.sh loads")
}

#[test]
fn every_variable_a_hook_reads_is_defined() {
    let vars = data();
    for v in [
        "ai_pat",
        "ai_branch",
        "secret_rules",
        "secret_path_pat",
        "secret_path_ok",
        "secret_yaml_pat",
        "allow_marker",
        "allow_sha_file",
        "repo_allow_file",
        "secret_scan_enforce",
        "findings_log",
    ] {
        assert!(vars.non_empty(v).is_some(), "{v} is not defined");
    }
}

#[test]
fn every_pattern_compiles() {
    let vars = data();
    ere::compile_nocase(vars.get("ai_pat").unwrap()).expect("ai_pat");
    ere::compile(vars.get("ai_branch").unwrap()).expect("ai_branch");
    for name in ["secret_path_pat", "secret_path_ok", "secret_yaml_pat"] {
        ere::compile(vars.get(name).unwrap()).unwrap_or_else(|e| panic!("{name}: {e}"));
    }
    let mut rules = 0;
    for line in vars.get("secret_rules").unwrap().lines() {
        let fields: Vec<&str> = line.splitn(3, ' ').collect();
        assert_eq!(
            fields.len(),
            3,
            "a rule line has an id, a class and an expression: {line}"
        );
        assert!(
            ["strict", "token", "generic"].contains(&fields[1]),
            "{}",
            fields[1]
        );
        ere::compile(fields[2]).unwrap_or_else(|e| panic!("{}: {e}", fields[0]));
        rules += 1;
    }
    assert!(rules >= 8);
}

#[test]
fn the_ai_pattern_is_exposed_for_programs_outside_the_forge() {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/patterns.sh");
    let out = Command::new(env!("CARGO_BIN_EXE_cidx-guard"))
        .args(["patterns", "ai", "--file"])
        .arg(&file)
        .output()
        .unwrap();
    assert!(out.status.success());
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim_end_matches('\n'),
        data().get("ai_pat").unwrap()
    );
    let out = Command::new(env!("CARGO_BIN_EXE_cidx-guard"))
        .args(["patterns", "nothing"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn the_ai_pattern_matches_what_it_is_for_and_not_the_rest() {
    let vars = data();
    let ai = ere::compile_nocase(vars.get("ai_pat").unwrap()).unwrap();
    let tool = ["cl", "aude"].concat();
    assert!(ai.is_match(&format!("Co-Authored-By: {tool} <x@y.z>")));
    assert!(ai.is_match(&format!("  {tool}-Session: abc")));
    assert!(ai.is_match(&format!("Generated with [{tool} Code]")));
    assert!(ai.is_match("bot <noreply@anthropic.com>"));
    assert!(ai.is_match("  \u{1F916} robot"));
    assert!(!ai.is_match("a plain message about co-authored work"));
    let branch = ere::compile(vars.get("ai_branch").unwrap()).unwrap();
    assert!(
        branch.is_match(&format!("refs/heads/{tool}/x"))
            && branch.is_match("refs/heads/copilot-fix")
    );
    assert!(!branch.is_match("refs/heads/main") && !branch.is_match("refs/heads/claudex/y"));
}
