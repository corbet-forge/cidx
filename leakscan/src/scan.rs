// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! Matching: findings of one text, of one path, of a list of (path, content) pairs.

use std::collections::BTreeSet;

use crate::pyish;
use fancy_regex::Regex;

use crate::rules::{AllowEntry, Res, Rules, ALLOW_FILE};

pub const MASK: &str = "***";
pub const EXCERPT_WIDTH: usize = 160;
pub const BINARY_PROBE: usize = 8000;
/// The kind of a line or path an expression gave up on: it was not judged, so it is never a pass.
pub const NOT_JUDGED: &str = "not-judged";
/// A line an expression gives up on as a whole is read in windows of this many bytes,
const WINDOW: usize = 4096;
/// that overlap by this many: a match of up to half of it is found whole, wherever it stands.
const OVERLAP: usize = 1024;

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Finding {
    pub path: String,
    pub line: usize,
    pub kind: String,
    pub excerpt: String,
}

impl Finding {
    pub fn new(path: &str, line: usize, kind: &str, excerpt: &str) -> Finding {
        Finding {
            path: path.to_string(),
            line,
            kind: kind.to_string(),
            excerpt: excerpt.to_string(),
        }
    }

    pub fn render(&self) -> String {
        format!(
            "{}:{}: {}: {}",
            self.path, self.line, self.kind, self.excerpt
        )
    }
}

/// The matches of `regex` in one piece of text, and whether it gave up on the way.
fn matches(regex: &Regex, text: &str) -> (Vec<(usize, usize)>, bool) {
    let mut found = Vec::new();
    for one in regex.find_iter(text) {
        match one {
            Ok(one) => found.push((one.start(), one.end())),
            Err(_) => return (found, true),
        }
    }
    (found, false)
}

/// The matches of `regex` in `text`: of the whole text, or, where the expression gives up on that, of overlapping windows.
/// A match of a window counts if it starts away from a cut, where the window shows the text as it is. The second value says
/// that a window was given up on too: what stands there is not judged.
fn matches_in(regex: &Regex, text: &str) -> (Vec<(usize, usize)>, bool) {
    let (mut found, gave_up) = matches(regex, text);
    if !gave_up || text.len() <= WINDOW {
        return (found, gave_up);
    }
    let boundary = |mut at: usize| {
        while !text.is_char_boundary(at) {
            at -= 1;
        }
        at
    };
    let mut gave_up = false;
    let mut start = 0;
    loop {
        let last = start + WINDOW >= text.len();
        let end = if last {
            text.len()
        } else {
            boundary(start + WINDOW)
        };
        let from = if start == 0 { 0 } else { OVERLAP / 2 };
        let next = if last {
            text.len()
        } else {
            boundary(end - OVERLAP)
        };
        let to = if last {
            end - start + 1
        } else {
            next - start + OVERLAP / 2
        };
        let (window, failed) = matches(regex, &text[start..end]);
        gave_up |= failed;
        found.extend(
            window
                .into_iter()
                .filter(|(at, _)| (from..to).contains(at))
                .map(|(a, b)| (start + a, start + b)),
        );
        if last {
            return (found, gave_up);
        }
        start = next;
    }
}

/// What one line or path holds: the kinds, and the kinds whose expression could not judge it.
fn judge<'r>(text: &str, rules: &'r Rules) -> (BTreeSet<&'r str>, BTreeSet<&'r str>) {
    let mut kinds = BTreeSet::new();
    let mut unjudged = BTreeSet::new();
    for pattern in &rules.patterns {
        let kind = pattern.kind.as_str();
        // most lines hold nothing: ask once whether there is anything
        let hit = match pattern.regex.is_match(text) {
            Ok(hit) => hit,
            Err(_) => {
                let (found, gave_up) = matches_in(&pattern.regex, text);
                if gave_up {
                    unjudged.insert(kind);
                }
                !found.is_empty()
            }
        };
        if hit {
            kinds.insert(kind);
        }
    }
    (kinds, unjudged)
}

/// The findings for what could not be judged; the line is not quoted, since nothing says what in it is private.
fn not_judged(path: &str, line: usize, text: &str, kinds: BTreeSet<&str>) -> Option<Finding> {
    if kinds.is_empty() {
        return None;
    }
    let kinds: Vec<&str> = kinds.into_iter().collect();
    Some(Finding::new(
        path,
        line,
        NOT_JUDGED,
        &format!(
            "{} characters: not judged by the expression of kind {}",
            text.chars().count(),
            kinds.join(", ")
        ),
    ))
}

/// Every private span of `text` (byte offsets), overlapping or touching spans merged; `None` where an expression could not
/// judge all of it, so that nothing of it may be shown.
fn spans(text: &str, rules: &Rules) -> Option<Vec<(usize, usize)>> {
    let mut all: Vec<(usize, usize)> = Vec::new();
    for pattern in &rules.patterns {
        let (found, gave_up) = matches_in(&pattern.regex, text);
        if gave_up {
            return None;
        }
        all.extend(found.into_iter().filter(|(start, end)| end > start));
    }
    all.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (start, end) in all {
        match merged.last_mut() {
            Some(last) if start <= last.1 => last.1 = last.1.max(end),
            _ => merged.push((start, end)),
        }
    }
    Some(merged)
}

/// The line with every private string masked, trimmed to a readable width.
pub fn excerpt_of(text: &str, rules: &Rules, reveal: bool) -> Res<String> {
    let mut shown = String::new();
    let mut cursor = 0;
    let mut first_hit: Option<usize> = None;
    let Some(found) = spans(text, rules) else {
        return Ok(MASK.to_string());
    };
    for (start, end) in found {
        shown.push_str(&text[cursor..start]);
        if first_hit.is_none() {
            first_hit = Some(shown.chars().count());
        }
        shown.push_str(if reveal { &text[start..end] } else { MASK });
        cursor = end;
    }
    shown.push_str(&text[cursor..]);
    let shown: Vec<char> = pyish::strip(&shown).chars().collect();
    if shown.len() > EXCERPT_WIDTH {
        let centre = first_hit.unwrap_or(0) as i64;
        let limit = (shown.len() - EXCERPT_WIDTH) as i64;
        let begin = (centre - (EXCERPT_WIDTH / 2) as i64).min(limit).max(0) as usize;
        let mut out = String::new();
        if begin > 0 {
            out.push('…');
        }
        out.extend(&shown[begin..begin + EXCERPT_WIDTH]);
        out.push('…');
        return Ok(out);
    }
    Ok(shown.into_iter().collect())
}

/// A path as shown to the reader: a file name can carry a private value too.
pub fn mask_path(path: &str, rules: &Rules, reveal: bool) -> Res<String> {
    if reveal {
        return Ok(path.to_string());
    }
    let mut out = String::new();
    let mut cursor = 0;
    let Some(found) = spans(path, rules) else {
        return Ok(MASK.to_string());
    };
    for (start, end) in found {
        out.push_str(&path[cursor..start]);
        out.push_str(MASK);
        cursor = end;
    }
    out.push_str(&path[cursor..]);
    Ok(out)
}

pub fn is_ignored(path: &str, rules: &Rules, extra: &[pyish::Glob]) -> bool {
    rules.ignore_paths.iter().chain(extra.iter()).any(|glob| {
        glob.matches(path) || {
            let mut prefix = glob.raw().trim_end_matches('/').to_string();
            prefix.push('/');
            path.starts_with(&prefix)
        }
    })
}

pub fn scan_text(path: &str, text: &str, rules: &Rules, reveal: bool) -> Res<Vec<Finding>> {
    let mut found = Vec::new();
    for (index, raw) in text.split('\n').enumerate() {
        let line = raw.trim_end_matches('\r');
        if line.is_empty() {
            continue;
        }
        let (mut kinds, unjudged) = judge(line, rules);
        kinds.retain(|kind| {
            // a line an allow expression gives up on is not allowed
            !rules.allow_lines.get(*kind).is_some_and(|list| {
                list.iter()
                    .any(|regex| !matches_in(regex, line).0.is_empty())
            })
        });
        found.extend(not_judged(path, index + 1, line, unjudged));
        if !kinds.is_empty() {
            let shown = excerpt_of(line, rules, reveal)?;
            for kind in kinds {
                found.push(Finding::new(path, index + 1, kind, &shown));
            }
        }
    }
    Ok(found)
}

pub fn scan_path_name(path: &str, rules: &Rules, reveal: bool) -> Res<Vec<Finding>> {
    let (kinds, unjudged) = judge(path, rules);
    let mut found: Vec<Finding> = not_judged(path, 0, path, unjudged).into_iter().collect();
    if kinds.is_empty() {
        return Ok(found);
    }
    let shown = excerpt_of(path, rules, reveal)?;
    found.extend(
        kinds
            .into_iter()
            .map(|kind| Finding::new(path, 0, kind, &shown)),
    );
    Ok(found)
}

pub fn is_binary(data: &[u8]) -> bool {
    data.iter().take(BINARY_PROBE).any(|&b| b == 0)
}

/// Scan (path, content) pairs. Returns (findings, files scanned).
pub fn scan_entries(
    entries: &[(String, Vec<u8>)],
    rules: &Rules,
    allow: &mut [AllowEntry],
    extra_ignore: &[pyish::Glob],
    reveal: bool,
    allow_origin: &str,
) -> Res<(Vec<Finding>, usize)> {
    let mut findings = Vec::new();
    let mut scanned = 0;
    for (path, data) in entries {
        if is_ignored(path, rules, extra_ignore) {
            continue;
        }
        scanned += 1;
        findings.extend(scan_path_name(path, rules, reveal)?);
        if is_binary(data) {
            continue;
        }
        findings.extend(scan_text(
            path,
            &String::from_utf8_lossy(data),
            rules,
            reveal,
        )?);
    }
    let mut kept = apply_allow(findings, allow);
    for entry in allow.iter().filter(|e| e.commit.is_none()) {
        if !entry.used && (entry.kind == "*" || rules.has_kind(&entry.kind)) {
            kept.push(Finding::new(
                allow_origin,
                entry.lineno,
                "stale-allow",
                &format!(
                    "{} {}: the entry matches no finding",
                    entry.glob.raw(),
                    entry.kind
                ),
            ));
        }
    }
    kept.sort();
    let mut shown = Vec::with_capacity(kept.len());
    for f in kept {
        let path = mask_path(&f.path, rules, reveal)?;
        shown.push(Finding {
            path,
            line: f.line,
            kind: f.kind,
            excerpt: f.excerpt,
        });
    }
    Ok((shown, scanned))
}

fn apply_allow(findings: Vec<Finding>, allow: &mut [AllowEntry]) -> Vec<Finding> {
    let mut kept = Vec::new();
    for finding in findings {
        let mut allowed = false;
        // entries of the history form say nothing about a tree
        for entry in allow.iter_mut().filter(|e| e.commit.is_none()) {
            if (entry.kind == "*" || entry.kind == finding.kind)
                && entry.glob.matches(&finding.path)
            {
                entry.used = true;
                allowed = true;
            }
        }
        if !allowed {
            kept.push(finding);
        }
    }
    kept
}

pub fn default_allow_origin() -> &'static str {
    ALLOW_FILE
}
