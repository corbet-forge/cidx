// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! History: every line a commit added, every added or renamed path and every commit message on
//! the way to a revision.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

use regex::Regex;

use serde_json::{json, Map, Value};

use crate::pyish::Glob;
use crate::rules::{ConfigError, Res, Rules};
use crate::scan::{is_ignored, mask_path, scan_path_name, scan_text, Finding};
use crate::source::git;

#[derive(Default)]
struct KindHistory {
    commits: BTreeSet<String>,
    lines: usize,
    /// (index from newest, sha, date) of the OLDEST hit
    first: Option<(usize, String, String)>,
    /// (index from newest, sha, date) of the NEWEST hit
    last: Option<(usize, String, String)>,
    examples: Vec<Value>,
}

/// The hunk header `@@ -a,b +c,d @@`: the first line number of the new side.
fn hunk_start(raw: &str) -> Option<usize> {
    static HUNK: OnceLock<Regex> = OnceLock::new();
    let re = HUNK.get_or_init(|| {
        Regex::new(r"^@@ -\d+(?:,\d+)? \+(\d+)(?:,\d+)? @@").expect("the hunk pattern is valid")
    });
    re.captures(raw)?.get(1)?.as_str().parse().ok()
}

pub fn scan_history(
    repo: &str,
    rev: &str,
    rules: &Rules,
    extra_ignore: &[Glob],
    reveal: bool,
) -> Res<Value> {
    let format = "--format=%x01%H%x00%aI%x00%B%x02";
    let proc = git(
        repo,
        &[
            "log",
            "-p",
            "-U0",
            "-M",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            format,
            rev,
        ],
    )?;
    if !proc.status.success() {
        return Err(ConfigError(format!(
            "git log {rev} failed in {repo}: {}",
            String::from_utf8_lossy(&proc.stderr).trim()
        )));
    }
    let text = String::from_utf8_lossy(&proc.stdout);
    let mut by_kind: BTreeMap<String, KindHistory> = BTreeMap::new();
    let mut commits = 0usize;

    let mut record =
        |index: usize, sha: &str, date: &str, found: &Finding, path: &str| -> Res<()> {
            let hist = by_kind.entry(found.kind.clone()).or_default();
            hist.commits.insert(sha.to_string());
            hist.lines += 1;
            if hist.first.as_ref().is_none_or(|f| index > f.0) {
                hist.first = Some((index, sha.to_string(), date.to_string()));
            }
            if hist.last.as_ref().is_none_or(|l| index < l.0) {
                hist.last = Some((index, sha.to_string(), date.to_string()));
            }
            if hist.examples.len() < 3 {
                hist.examples.push(json!({
                    "commit": sha.chars().take(12).collect::<String>(),
                    "path": mask_path(path, rules, reveal)?,
                    "line": found.line,
                    "excerpt": found.excerpt,
                }));
            }
            Ok(())
        };

    for (index, chunk) in text.split('\u{1}').filter(|c| !c.is_empty()).enumerate() {
        commits += 1;
        let (head, rest) = chunk.split_once('\u{2}').unwrap_or((chunk, ""));
        let (sha, tail) = head.split_once('\0').unwrap_or((head, ""));
        let (date, message) = tail.split_once('\0').unwrap_or((tail, ""));
        for found in scan_text("<message>", message, rules, reveal)? {
            record(index, sha, date, &found, "<message>")?;
        }
        let mut path: Option<String> = None;
        let mut newline = 0usize;
        let mut in_hunk = false;
        for raw in rest.split('\n') {
            if raw.starts_with("diff --git ") {
                path = None;
                in_hunk = false;
            } else if !in_hunk && raw.starts_with("+++ ") {
                let target = &raw[4..];
                path = if target == "/dev/null" {
                    None
                } else {
                    Some(target.strip_prefix("b/").unwrap_or(target).to_string())
                };
                if let Some(p) = &path {
                    if !is_ignored(p, rules, extra_ignore) {
                        for found in scan_path_name(p, rules, reveal)? {
                            record(index, sha, date, &found, &found.path.clone())?;
                        }
                    }
                }
            } else if raw.starts_with("@@") {
                if let Some(start) = hunk_start(raw) {
                    newline = start;
                    in_hunk = true;
                }
            } else if in_hunk && raw.starts_with('+') {
                if let Some(p) = &path {
                    if !is_ignored(p, rules, extra_ignore) {
                        for found in scan_text(p, &raw[1..], rules, reveal)? {
                            let at = Finding {
                                path: p.clone(),
                                line: newline,
                                ..found
                            };
                            record(index, sha, date, &at, p)?;
                        }
                    }
                    newline += 1;
                } else {
                    // a hunk line whose file is unknown does not count a line, as before
                }
            }
        }
    }

    let mut kinds_out = Map::new();
    let mut hit_commits: BTreeSet<&String> = BTreeSet::new();
    for (kind, hist) in &by_kind {
        hit_commits.extend(hist.commits.iter());
        let hit = |h: &Option<(usize, String, String)>| match h {
            Some((_, commit, date)) => json!({"commit": commit, "date": date}),
            None => Value::Null,
        };
        kinds_out.insert(
            kind.clone(),
            json!({
                "commits": hist.commits.len(),
                "lines": hist.lines,
                "first": hit(&hist.first),
                "last": hit(&hist.last),
                "examples": hist.examples,
            }),
        );
    }
    Ok(json!({"commits": commits, "commits_with_hits": hit_commits.len(), "kinds": kinds_out}))
}
