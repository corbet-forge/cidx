// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! `ai-attribution`: refuse pushes whose NEW commits carry AI attribution in message or
//! identity. A branch named after an AI tool is exempt; commits reachable only from such
//! branches count as new for every other ref, so attribution never reaches main through a
//! merge.

use crate::git::{self, read_updates, ZERO};
use crate::{ere, guard_dir, shdata};

fn cannot_read(gd: &str) -> i32 {
    eprintln!(
        "REJECTED: ai-attribution cannot read its patterns ({gd}/patterns.sh); the push is refused until the guard is repaired."
    );
    1
}

pub fn run(stdin: &str) -> i32 {
    let gd = guard_dir();
    let vars = match std::fs::read_to_string(format!("{gd}/patterns.sh"))
        .ok()
        .and_then(|t| shdata::parse(&t).ok())
    {
        Some(v) => v,
        None => return cannot_read(&gd),
    };
    let (Some(ai_pat), Some(ai_branch)) = (vars.non_empty("ai_pat"), vars.non_empty("ai_branch"))
    else {
        return cannot_read(&gd);
    };
    let (Ok(pat), Ok(branch)) = (ere::compile_nocase(ai_pat), ere::compile(ai_branch)) else {
        return cannot_read(&gd);
    };
    let mut bad = false;
    // refs that are not AI branches: commits reachable from them are already checked
    let Some(refs) = git::stdout(&[
        "for-each-ref",
        "--format=%(objectname) %(refname)",
        "refs/heads",
        "refs/tags",
    ]) else {
        return git_failed("listing the refs");
    };
    // what those refs hold, for git's standard input and by object id: a ref name is bytes that
    // need not be text, and many refs are longer than a command line may be
    let known: String = refs
        .lines()
        .filter_map(|l| l.split_once(' '))
        .filter(|(_, name)| !branch.is_match(name))
        .map(|(oid, _)| format!("^{oid}\n"))
        .collect();
    for update in read_updates(stdin) {
        if update.new == ZERO {
            continue;
        }
        if !(update.name.starts_with("refs/heads/") || update.name.starts_with("refs/tags/")) {
            continue;
        }
        if branch.is_match(&update.name) {
            continue;
        }
        // commits new to the non-AI refs (an AI branch being merged counts as new); every one is
        // read, however many there are: a push too big to judge would otherwise pass unchecked
        let wanted = format!("{}\n{known}", update.new);
        let Some(listed) = git::stdout_with_input(&["rev-list", "--stdin"], wanted) else {
            return git_failed(&format!("listing the new commits of {}", update.name));
        };
        if listed.trim().is_empty() {
            continue;
        }
        let mut input = listed;
        if !input.ends_with('\n') {
            input.push('\n');
        }
        // one record per commit, ended by a NUL: the one byte no message can hold in git's output,
        // so no byte of a message can cut a record and hide what follows it
        let Some(mut child) = git::spawn_with_input(
            &[
                "log",
                "-z",
                "--no-walk=unsorted",
                "--stdin",
                "--format=%H%n%an <%ae>%n%cn <%ce>%n%B",
            ],
            input,
        ) else {
            return git_failed("starting git log");
        };
        let mut raw = Vec::new();
        if let Some(mut out) = child.stdout.take() {
            if std::io::Read::read_to_end(&mut out, &mut raw).is_err() {
                return git_failed("reading git log");
            }
        }
        if !child.wait().is_ok_and(|s| s.success()) {
            return git_failed(&format!("reading the new commits of {}", update.name));
        }
        let text = String::from_utf8_lossy(&raw).into_owned();
        for record in text.split('\0').filter(|r| !r.is_empty()) {
            let (sha, body) = record.split_once('\n').unwrap_or((record, ""));
            if body.lines().any(|line| pat.is_match(line)) {
                eprintln!(
                    "REJECTED {sha}: AI attribution (Co-Authored-By AI, Claude-Session, Generated with Claude, noreply@anthropic.com) is not allowed outside AI branches (claude-*, chatgpt-*, codex-*, copilot/*, ...)."
                );
                bad = true;
            }
        }
    }
    i32::from(bad)
}

/// A hook that cannot read the commits cannot judge them: refuse.
fn git_failed(what: &str) -> i32 {
    eprintln!("REJECTED: ai-attribution could not run git ({what}); the push is refused because it cannot be judged.");
    1
}
