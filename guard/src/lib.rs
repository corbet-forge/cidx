// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! The forge's pre-receive guards: what a push may not bring in, decided before the content is
//! on the forge. Five hooks (`secret-scan`, `ai-attribution`, `forbidden-commits`,
//! `credential-paths`, `clean-copy`) in one program; the policy data (`patterns.sh`, the lists) stays beside
//! it as files, read when the hook runs. Beside them `holds`, which is no hook: it asks all private repositories what they hold.

pub mod aiattr;
pub mod cleancopy;
pub mod credpaths;
pub mod ere;
pub mod forbidden;
pub mod git;
pub mod holds;
pub mod secretscan;
pub mod shdata;

use std::io::Read;

/// A hook that cannot decide must refuse (fail closed): the message and exit status 1.
#[derive(Debug)]
pub struct Fault(pub String);

pub const HOOKS: [&str; 5] = [
    "secret-scan",
    "ai-attribution",
    "forbidden-commits",
    "credential-paths",
    "clean-copy",
];

/// The directory of the guard's data files: `$GUARD_DIR`, else the directory of the program
/// (the symbolic links the installer makes are followed).
pub fn guard_dir() -> String {
    match std::env::var("GUARD_DIR") {
        Ok(d) if !d.is_empty() => d,
        _ => std::env::current_exe()
            .ok()
            .and_then(|p| p.canonicalize().ok())
            .and_then(|p| p.parent().map(|d| d.to_string_lossy().into_owned()))
            .unwrap_or_else(|| ".".to_string()),
    }
}

pub fn read_stdin() -> String {
    let mut buf = Vec::new();
    let _ = std::io::stdin().read_to_end(&mut buf);
    String::from_utf8_lossy(&buf).into_owned()
}

/// Run one hook against the lines of a pre-receive push on stdin; returns the exit status.
pub fn run_hook(hook: &str, stdin: &str) -> i32 {
    match hook {
        "secret-scan" => secretscan::run(stdin),
        "ai-attribution" => aiattr::run(stdin),
        "forbidden-commits" => forbidden::run(stdin),
        "credential-paths" => credpaths::run(stdin),
        "clean-copy" => cleancopy::run(stdin),
        other => {
            eprintln!("cidx-guard: unknown hook {other}");
            2
        }
    }
}

/// `cidx-guard patterns ai|ai-branch [--file FILE]`: one pattern of the policy file, so a
/// program outside the forge can use the same source instead of a copy.
pub fn patterns_command(args: &[String]) -> i32 {
    let mut which = None;
    let mut file = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--file" => file = it.next().cloned(),
            other => which = Some(other.to_string()),
        }
    }
    let path = file.unwrap_or_else(|| format!("{}/patterns.sh", guard_dir()));
    let var = match which.as_deref() {
        Some("ai") => "ai_pat",
        Some("ai-branch") => "ai_branch",
        _ => {
            eprintln!("usage: cidx-guard patterns ai|ai-branch [--file patterns.sh]");
            return 2;
        }
    };
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("cidx-guard: cannot read {path}: {e}");
            return 2;
        }
    };
    match shdata::parse(&text) {
        Ok(vars) => match vars.non_empty(var) {
            Some(v) => {
                println!("{v}");
                0
            }
            None => {
                eprintln!("cidx-guard: {path} does not define {var}");
                2
            }
        },
        Err(e) => {
            eprintln!("cidx-guard: {path} does not load: {e}");
            2
        }
    }
}
