// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! Matching: findings of one text, of one path, of a list of (path, content) pairs.

use std::collections::BTreeSet;

use crate::pyish;
use crate::rules::{search, AllowEntry, Res, Rules, ALLOW_FILE};

pub const MASK: &str = "***";
pub const EXCERPT_WIDTH: usize = 160;
pub const BINARY_PROBE: usize = 8000;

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

/// Every private span of `text` (byte offsets), overlapping or touching spans merged.
fn spans(text: &str, rules: &Rules) -> Res<Vec<(usize, usize)>> {
    let mut all: Vec<(usize, usize)> = Vec::new();
    for pattern in &rules.patterns {
        for found in pattern.regex.find_iter(text) {
            let found = found.map_err(|e| {
                crate::rules::ConfigError(format!("a regular expression gave up on a line: {e}"))
            })?;
            if found.end() > found.start() {
                all.push((found.start(), found.end()));
            }
        }
    }
    all.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (start, end) in all {
        match merged.last_mut() {
            Some(last) if start <= last.1 => last.1 = last.1.max(end),
            _ => merged.push((start, end)),
        }
    }
    Ok(merged)
}

/// The line with every private string masked, trimmed to a readable width.
pub fn excerpt_of(text: &str, rules: &Rules, reveal: bool) -> Res<String> {
    let mut shown = String::new();
    let mut cursor = 0;
    let mut first_hit: Option<usize> = None;
    for (start, end) in spans(text, rules)? {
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
    for (start, end) in spans(path, rules)? {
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
        let mut kinds: BTreeSet<&str> = BTreeSet::new();
        for pattern in &rules.patterns {
            if search(&pattern.regex, line)? {
                let mut allowed = false;
                if let Some(list) = rules.allow_lines.get(&pattern.kind) {
                    for regex in list {
                        if search(regex, line)? {
                            allowed = true;
                            break;
                        }
                    }
                }
                if !allowed {
                    kinds.insert(pattern.kind.as_str());
                }
            }
        }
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
    let mut kinds: BTreeSet<&str> = BTreeSet::new();
    for pattern in &rules.patterns {
        if search(&pattern.regex, path)? {
            kinds.insert(pattern.kind.as_str());
        }
    }
    if kinds.is_empty() {
        return Ok(Vec::new());
    }
    let shown = excerpt_of(path, rules, reveal)?;
    Ok(kinds
        .into_iter()
        .map(|kind| Finding::new(path, 0, kind, &shown))
        .collect())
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
