// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! The test suite of the shell guards (`tests/old/secret-scan.test.sh`, text unchanged from the
//! repository that held them) runs against this program: the suite finds its hooks as
//! `<root>/guard/<name>`, so that layout is built in a temporary directory
//! with the policy data and, in place of the hooks, one-line shims that exec the program.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

#[test]
fn the_shell_suite_passes_against_the_program() {
    let manifest = Path::new(env!("CARGO_MANIFEST_DIR"));
    let bin = env!("CARGO_BIN_EXE_cidx-guard");
    let root = tempfile::tempdir().expect("a temporary directory");
    let guard = root.path().join("guard");
    let suite_dir = root.path().join("ci/tests");
    fs::create_dir_all(&guard).unwrap();
    fs::create_dir_all(&suite_dir).unwrap();
    fs::copy(
        manifest.join("tests/old/secret-scan.test.sh"),
        suite_dir.join("secret-scan.test.sh"),
    )
    .unwrap();
    for data in ["patterns.sh", "secret-scan-allow.list", "moved-from.list"] {
        fs::copy(manifest.join("tests/data").join(data), guard.join(data)).unwrap();
    }
    for hook in guard::HOOKS {
        let shim = guard.join(hook);
        fs::write(&shim, format!("#!/bin/sh\nexec \"{bin}\" {hook} \"$@\"\n")).unwrap();
        fs::set_permissions(&shim, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let out = Command::new("bash")
        .arg(suite_dir.join("secret-scan.test.sh"))
        .output()
        .expect("bash runs");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "the suite failed:\n{text}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!text.contains("FAIL"), "{text}");
    assert!(
        text.lines().filter(|l| l.starts_with("ok ")).count() >= 100,
        "too few checks ran:\n{text}"
    );
    assert!(text.contains("secret-scan tests passed"));
}
