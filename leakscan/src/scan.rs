// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! Matching: findings of one text, of one path, of a list of (path, content) pairs.

use std::collections::BTreeSet;

use crate::pyish;
use fancy_regex::{Regex, RegexBuilder};

use crate::rules::{AllowEntry, Res, Rules, ALLOW_FILE};

pub const MASK: &str = "***";
pub const EXCERPT_WIDTH: usize = 160;
pub const BINARY_PROBE: usize = 8000;
/// The kind of a line or path an expression gave up on: it was not judged, so it is never a pass.
pub const NOT_JUDGED: &str = "not-judged";
/// The steps an expression with look-around or back-references may take on a line: the engine's own number, or this many for each
/// byte of a longer line.
const STEPS_PER_BYTE: usize = 16;
const STEPS: usize = 1_000_000;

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

/// `regex` with a number of steps that fits `text`, where that is more than it has already.
fn longer(regex: &Regex, text: &str) -> Option<Regex> {
    let steps = text.len().saturating_mul(STEPS_PER_BYTE);
    if steps <= STEPS {
        return None;
    }
    RegexBuilder::new(regex.as_str())
        .backtrack_limit(steps)
        .build()
        .ok()
}

/// The matches of `regex` in the whole of `text`, and whether it gave up on the way, also with the steps a long line gets:
/// then nothing is said about the rest of it. A line is never read in pieces: a piece can show a match, never that there is none.
fn matches_in(regex: &Regex, text: &str) -> (Vec<(usize, usize)>, bool) {
    let (found, gave_up) = matches(regex, text);
    match longer(regex, text) {
        Some(regex) if gave_up => matches(&regex, text),
        _ => (found, gave_up),
    }
}

/// Whether `regex` matches somewhere in the whole of `text`; `None` where it gave up.
fn holds(regex: &Regex, text: &str) -> Option<bool> {
    match regex.is_match(text) {
        Ok(hit) => Some(hit),
        Err(_) => longer(regex, text)?.is_match(text).ok(),
    }
}

/// What one line or path holds: the kinds, and the kinds whose expression could not judge it.
fn judge<'r>(text: &str, rules: &'r Rules) -> (BTreeSet<&'r str>, BTreeSet<&'r str>) {
    let mut kinds = BTreeSet::new();
    let mut unjudged = BTreeSet::new();
    for pattern in &rules.patterns {
        let kind = pattern.kind.as_str();
        // most lines hold nothing: ask once whether there is anything
        let hit = match holds(&pattern.regex, text) {
            Some(hit) => hit,
            None => {
                unjudged.insert(kind);
                !matches_in(&pattern.regex, text).0.is_empty()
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

/// Whether `kind` is still found in `line` once what `@allow-in` allows in this file is taken out of it; the rest of the
/// line is judged as before.
fn still_holds(path: &str, line: &str, kind: &str, rules: &Rules) -> bool {
    let mut left = line.as_bytes().to_vec();
    let mut taken = false;
    for allow in &rules.allow_in {
        if (allow.kind == "*" || allow.kind == kind) && allow.glob.matches(path) {
            // an expression that could not judge the line as a whole takes nothing out of it
            let (spans, gave_up) = matches_in(&allow.regex, line);
            for (start, end) in spans.into_iter().filter(|_| !gave_up) {
                left[start..end].fill(b' ');
                taken |= end > start;
            }
        }
    }
    if !taken {
        return true;
    }
    // whole matches are replaced, so no character is cut in two
    let left = String::from_utf8_lossy(&left);
    rules
        .patterns
        .iter()
        .filter(|pattern| pattern.kind == kind)
        .any(|pattern| {
            let (found, gave_up) = matches_in(&pattern.regex, &left);
            gave_up || !found.is_empty()
        })
}

/// Whether `@allow-in` names this kind of key or token (by name, `*` does not reach them), this file and something in this line.
pub fn secret_allowed(path: &str, line: &str, kind: &str, rules: &Rules) -> bool {
    rules.allow_in.iter().any(|allow| {
        allow.kind == kind && allow.glob.matches(path) && holds(&allow.regex, line) == Some(true)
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
            !rules
                .allow_lines
                .get(*kind)
                .is_some_and(|list| list.iter().any(|regex| holds(regex, line) == Some(true)))
        });
        kinds.retain(|kind| still_holds(path, line, kind, rules));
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

/// The shortest run of a binary file that is read as text.
const READABLE: usize = 4;

/// The readable strings of binary data, as strings(1) finds them but with UTF-8 text kept whole: the runs of at least
/// `READABLE` bytes that hold no control byte (a tab is none) and no byte outside UTF-8.
pub fn readable(data: &[u8]) -> impl Iterator<Item = &str> {
    data.split(|&b| b != b'\t' && b.is_ascii_control())
        .flat_map(|run| run.utf8_chunks().map(|chunk| chunk.valid()))
        .filter(|text| text.len() >= READABLE)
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
        let text = if is_binary(data) {
            readable(data).collect::<Vec<_>>().join("\n").into()
        } else {
            String::from_utf8_lossy(data)
        };
        findings.extend(scan_text(path, &text, rules, reveal)?);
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
