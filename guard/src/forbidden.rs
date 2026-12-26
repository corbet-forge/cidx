// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! `forbidden-commits`: refuse a ref update whose new tip has a commit of the generated list as
//! an ancestor (or is one). Deletions pass. A missing or unreadable list refuses the push: with
//! no list nothing could be judged.

use crate::git::{self, read_updates, ZERO};

pub const DEFAULT_LIST: &str = "/var/lib/gitea/guard/forbidden-commits.list";

pub fn run(stdin: &str) -> i32 {
    // GUARD_FORBIDDEN_LIST exists for the tests only; the installed hook reads the fixed path.
    let list = std::env::var("GUARD_FORBIDDEN_LIST")
        .ok()
        .filter(|p| !p.is_empty())
        .unwrap_or_else(|| DEFAULT_LIST.to_string());
    let text = match std::fs::read_to_string(&list) {
        Ok(text) => text,
        Err(e) => {
            eprintln!(
                "REJECTED: forbidden-commits cannot read its list ({list}: {e}); the push is refused because it cannot be judged."
            );
            return 1;
        }
    };
    let dir = std::env::current_dir()
        .ok()
        .and_then(|p| p.canonicalize().ok())
        .unwrap_or_default();
    let base = |p: &std::path::Path| {
        p.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    let repo = format!(
        "{}/{}",
        dir.parent().map(base).unwrap_or_default(),
        base(&dir).trim_end_matches(".git")
    )
    .to_lowercase();
    let oids: Vec<&str> = text
        .lines()
        .filter_map(|l| {
            let mut f = l.split_whitespace();
            (f.next() == Some(repo.as_str()))
                .then(|| f.next())
                .flatten()
        })
        .collect();
    if oids.is_empty() {
        return 0;
    }
    let mut bad = false;
    for update in read_updates(stdin) {
        if update.new == ZERO {
            continue;
        }
        let Some(tip) = git::verify_commit(&update.new) else {
            continue;
        };
        for c in &oids {
            let spec = format!("{c}^{{commit}}");
            if !git::output(&["cat-file", "-e", &spec]).is_some_and(|o| o.status.success()) {
                continue;
            }
            // 0 it is an ancestor, 1 it is not; anything else is no answer, and no answer refuses
            match git::output(&["merge-base", "--is-ancestor", c, &tip]).and_then(|o| o.status.code()) {
                Some(1) => continue,
                Some(0) => eprintln!(
                    "REJECTED {}: it contains {c}, a commit that must never come back to {repo} (forbidden_commits in the forge's state file).",
                    update.name
                ),
                _ => eprintln!(
                    "REJECTED {}: git could not say whether it contains {c}; the push is refused because it cannot be judged.",
                    update.name
                ),
            }
            bad = true;
        }
    }
    i32::from(bad)
}
