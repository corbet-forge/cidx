// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! What the old shell hooks refused under BusyBox, the image the forge runs, and the program let
//! pass, or judged differently. Each test is one such push.

mod common;
use common::*;

use std::fs;
use std::path::Path;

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

/// A ref name is bytes. One that is not UTF-8 must neither block every push of its repository
/// nor hide the commits it holds from the question of what is new.
#[test]
fn a_ref_name_that_is_not_utf8_blocks_nothing_and_still_counts() {
    let f = Forge::new();
    let old = commit_with_message(&f, &format!("imported\n\n{}\n", trailer()));
    let mut packed = b"# pack-refs with: peeled fully-peeled sorted \n".to_vec();
    packed.extend_from_slice(old.as_bytes());
    packed.extend_from_slice(b" refs/heads/caf\xe9\n");
    fs::write(Path::new(&f.bare).join("packed-refs"), packed).unwrap();
    let clean = f.commit(&f.base, "a change", &[("a.txt", "hello")]);
    let o = f.hook("ai-attribution", &clean, "refs/heads/main");
    assert_eq!(o.code, 0, "{}", o.stderr);
    // what that branch already holds is not new
    let on_top = f.commit(&old, "another change", &[("b.txt", "hello")]);
    let o = f.hook("ai-attribution", &on_top, "refs/heads/main");
    assert_eq!(o.code, 0, "{}", o.stderr);
}

/// More refs than a command line holds: they reach git on its standard input.
#[test]
fn very_many_refs_do_not_stop_the_check() {
    let f = Forge::new();
    let mut packed = String::from("# pack-refs with: peeled fully-peeled sorted \n");
    for n in 0..60_000 {
        packed.push_str(&format!("{} refs/tags/release-candidate-{n:07}\n", f.base));
    }
    fs::write(f.bare.join("packed-refs"), packed).unwrap();
    let clean = f.commit(&f.base, "a change", &[("a.txt", "hello")]);
    let o = f.hook("ai-attribution", &clean, "refs/heads/topic");
    assert_eq!(o.code, 0, "{}", o.stderr);
    let marked = commit_with_message(&f, &format!("work\n\n{}\n", trailer()));
    let o = f.hook("ai-attribution", &marked, "refs/heads/topic");
    assert_eq!(o.code, 1, "{}", o.stderr);
}
