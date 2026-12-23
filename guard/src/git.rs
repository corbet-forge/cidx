// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! The `git` binary, called the way the shell hooks called it (no library: the hooks must read
//! the same repository the same way, quarantine environment included).

use std::io::Write;
use std::process::{Child, Command, Output, Stdio};

pub fn command(args: &[&str]) -> Command {
    let mut c = Command::new("git");
    c.args(args);
    c
}

/// Run to the end with stdin closed; stderr is discarded (`2>/dev/null`).
pub fn output(args: &[&str]) -> Option<Output> {
    command(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()
}

/// stdout of a successful run, or None.
pub fn stdout(args: &[&str]) -> Option<String> {
    let out = output(args)?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// stdout of a successful run that reads `input` on its standard input, or None.
pub fn stdout_with_input(args: &[&str], input: String) -> Option<String> {
    let out = spawn_with_input(args, input)?.wait_with_output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// `git rev-parse -q --verify "<oid>^{commit}"`
pub fn verify_commit(oid: &str) -> Option<String> {
    let spec = format!("{oid}^{{commit}}");
    stdout(&["rev-parse", "-q", "--verify", &spec]).map(|s| s.trim_end_matches('\n').to_string())
}

/// Start a git process that reads `input` on stdin and whose stdout the caller reads.
pub fn spawn_with_input(args: &[&str], input: String) -> Option<Child> {
    let mut child = command(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdin = child.stdin.take()?;
    std::thread::spawn(move || {
        let _ = stdin.write_all(input.as_bytes());
    });
    Some(child)
}

/// One `old new ref` line of a pre-receive hook, split like `read -r old new ref`.
pub struct RefUpdate {
    pub old: String,
    pub new: String,
    pub name: String,
}

pub const ZERO: &str = "0000000000000000000000000000000000000000";

pub fn read_updates(text: &str) -> Vec<RefUpdate> {
    text.lines()
        .map(|line| {
            let (old, rest) = take_field(line);
            let (new, rest) = take_field(rest);
            RefUpdate {
                old: old.to_string(),
                new: new.to_string(),
                name: rest.trim().to_string(),
            }
        })
        .collect()
}

/// `read -r a b c`: the first field, and what follows it (white space between fields is one separator).
fn take_field(s: &str) -> (&str, &str) {
    let s = s.trim_start();
    match s.find(char::is_whitespace) {
        Some(i) => (&s[..i], s[i..].trim_start()),
        None => (s, ""),
    }
}
