// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! What the old shell hooks refused under BusyBox, the image the forge runs, and the program let
//! pass, or judged differently. Each test is one such push.

mod common;
use common::*;

/// A commit whose message is exactly these bytes (`git commit` would tidy them), present in the
/// bare repository without a ref.
fn commit_with_message(f: &Forge, message: &str) -> String {
    let tree = git(&f.work, &["rev-parse", &format!("{}^{{tree}}", f.base)]);
    let body = format!(
        "tree {tree}\nparent {}\nauthor t <t@example.invalid> 1700000000 +0000\ncommitter t <t@example.invalid> 1700000000 +0000\n\n{message}",
        f.base
    );
    let sha = git_stdin(
        &f.work,
        &["hash-object", "-t", "commit", "-w", "--stdin"],
        &body,
    );
    f.objects(&sha);
    sha
}

fn trailer() -> String {
    format!("Co-Authored-By: {} <x@example.invalid>", ai_name())
}

#[test]
fn a_control_byte_in_a_message_hides_nothing_after_it() {
    let f = Forge::new();
    for byte in ['\u{1}', '\u{2}', '\u{3}', '\u{1f}'] {
        let c = commit_with_message(&f, &format!("work {byte}\n\n{}\n", trailer()));
        let o = f.hook("ai-attribution", &c, "refs/heads/main");
        assert_eq!(o.code, 1, "{byte:?}: {}", o.stderr);
        assert!(o.stderr.contains(&c), "the commit is named: {}", o.stderr);
    }
}
