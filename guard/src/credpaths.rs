// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! `credential-paths`: refuse a push in which a new commit adds or changes a file inside a
//! runner credential directory (a path component that starts with a dot and names
//! credentials, at any depth). Deletions pass.

use std::io::{BufRead, BufReader};

use regex::Regex;

use crate::git::{self, read_updates, ZERO};

pub fn run(stdin: &str) -> i32 {
    let component = Regex::new(r"/\.[^/]*credentials[^/]*/").expect("a fixed expression");
    let mut bad = false;
    for update in read_updates(stdin) {
        if update.new == ZERO {
            continue;
        }
        // what the ref ends up pointing at, tags peeled: a commit, a tree (a tag of a tree) or a blob
        let peeled = format!("{}^{{}}", update.new);
        let Some(target) = git::stdout(&["rev-parse", "-q", "--verify", &peeled])
            .map(|s| s.trim_end().to_string())
        else {
            return git_failed(&format!("reading {}", update.name));
        };
        let Some(kind) =
            git::stdout(&["cat-file", "-t", &target]).map(|s| s.trim_end().to_string())
        else {
            return git_failed(&format!("reading {}", update.name));
        };
        if kind == "blob" {
            continue;
        }
        if kind == "tree" {
            let Some(listing) = git::stdout(&["ls-tree", "-r", "-z", "--name-only", &target])
            else {
                return git_failed(&format!("listing the tree of {}", update.name));
            };
            let hits: Vec<&str> = listing
                .split_terminator('\0')
                .filter(|line| component.is_match(&format!("/{line}")))
                .collect();
            if !hits.is_empty() {
                eprintln!(
                    "REJECTED {}: the tree {target} holds files of a runner credential directory, which must never be committed:",
                    update.name
                );
                for line in hits {
                    eprintln!("  {}", git::printable(line));
                }
                bad = true;
            }
            continue;
        }
        let tip = target;
        // All commits new to the repository (the refs are not updated yet, so --all is what the
        // forge already has), with no cap; a merge is judged against its first parent. With -z the
        // names are as they are; a record of \001 and an object id is a commit.
        let Some(new) = git::stdout(&["rev-list", &tip, "--not", "--all"]) else {
            return git_failed(&format!("listing the new commits of {}", update.name));
        };
        if new.is_empty() {
            continue;
        }
        let Some(mut child) = git::spawn_with_input(
            &[
                "diff-tree",
                "--stdin",
                "-r",
                "--root",
                "--name-only",
                "-z",
                "--diff-filter=ACMRT",
                "-m",
                "--first-parent",
                "--format=%x01%H",
            ],
            new,
        ) else {
            return git_failed("starting git diff-tree");
        };
        let mut out = String::new();
        let mut commit = String::new();
        let mut seen = std::collections::HashSet::new();
        if let Some(stdout) = child.stdout.take() {
            let mut first = false;
            for record in BufReader::new(stdout).split(0).map_while(Result::ok) {
                let mut line = String::from_utf8_lossy(&record).into_owned();
                if let Some(c) = line.strip_prefix('\u{1}').filter(|c| is_object_id(c)) {
                    commit = c.to_string();
                    first = true;
                    continue;
                }
                // git ends the commit's own line before its first name
                if std::mem::take(&mut first) && line.starts_with('\n') {
                    line.remove(0);
                }
                if line.is_empty() {
                    continue;
                }
                if component.is_match(&format!("/{line}")) {
                    if seen.insert(commit.clone()) {
                        out.push_str(&format!(
                            "REJECTED {}: commit {commit} adds or changes files of a runner credential directory, which must never be committed:\n",
                            update.name
                        ));
                    }
                    out.push_str(&format!("  {}\n", git::printable(&line)));
                }
            }
        }
        if !child.wait().is_ok_and(|s| s.success()) {
            return git_failed(&format!("reading the new commits of {}", update.name));
        }
        if !out.is_empty() {
            eprint!("{out}");
            bad = true;
        }
    }
    i32::from(bad)
}

fn is_object_id(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// A hook that cannot read the objects cannot judge them: refuse.
fn git_failed(what: &str) -> i32 {
    eprintln!("REJECTED: credential-paths could not run git ({what}); the push is refused because it cannot be judged.");
    1
}
