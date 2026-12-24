// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! The pattern file and the allow-list: parsing and the checks that refuse an unusable one.

use std::collections::BTreeMap;
use std::fmt;

use fancy_regex::Regex;

use crate::pyish::{self, Glob};

pub const ALLOW_FILE: &str = ".leak-allow";
pub const MIN_REASON: usize = 8;

/// A pattern file, an allow-list or a command line that cannot be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError(pub String);

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ConfigError {}

pub type Res<T> = Result<T, ConfigError>;

pub fn is_kind(s: &str) -> bool {
    let mut chars = s.chars();
    matches!(chars.next(), Some('a'..='z'))
        && chars.all(|c| matches!(c, 'a'..='z' | '0'..='9' | '-'))
}

#[derive(Debug)]
pub struct Pattern {
    pub kind: String,
    pub regex: Regex,
}

#[derive(Debug, Default)]
pub struct Rules {
    pub patterns: Vec<Pattern>,
    pub ignore_paths: Vec<Glob>,
    pub allow_lines: BTreeMap<String, Vec<Regex>>,
    pub allow_in: Vec<AllowIn>,
}

/// `@allow-in`: in the files of `glob`, what `regex` matches is not reported for `kind`.
#[derive(Debug)]
pub struct AllowIn {
    pub glob: Glob,
    /// a kind, or `*` for every kind of the patterns
    pub kind: String,
    pub regex: Regex,
}

/// The kind every line of a pattern list reports.
pub const LISTED_KIND: &str = "private-identifier";

impl Rules {
    /// Adds the rules of `other`.
    pub fn extend(&mut self, other: Rules) {
        self.patterns.extend(other.patterns);
        self.ignore_paths.extend(other.ignore_paths);
        self.allow_in.extend(other.allow_in);
        for (kind, lines) in other.allow_lines {
            self.allow_lines.entry(kind).or_default().extend(lines);
        }
    }

    pub fn has_kind(&self, kind: &str) -> bool {
        self.patterns.iter().any(|p| p.kind == kind)
    }
}

/// Search with a regular expression; an expression that gives up (too much backtracking) fails
/// the scan, because a scan that could not look must not pass.
pub fn search(regex: &Regex, text: &str) -> Res<bool> {
    regex
        .is_match(text)
        .map_err(|e| ConfigError(format!("a regular expression gave up on a line: {e}")))
}

fn compile(regex: &str, origin: &str, lineno: usize) -> Res<Regex> {
    let translated = translate_dialect(regex);
    let compiled = Regex::new(&translated)
        .map_err(|e| ConfigError(format!("{origin}:{lineno}: bad regular expression: {e}")))?;
    if search(&compiled, "")? {
        return Err(ConfigError(format!(
            "{origin}:{lineno}: the expression matches the empty string"
        )));
    }
    Ok(compiled)
}

/// The one spelling the reference dialect has and this engine spells differently: `\Z` (end of
/// text) is `\z` here.
fn translate_dialect(regex: &str) -> String {
    let mut out = String::with_capacity(regex.len());
    let mut chars = regex.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some('Z') => out.push_str("\\z"),
                Some(next) => {
                    out.push('\\');
                    out.push(next);
                }
                None => out.push('\\'),
            }
        } else {
            out.push(c);
        }
    }
    out
}

pub fn parse_patterns(text: &str, origin: &str) -> Res<Rules> {
    let mut rules = Rules::default();
    for (index, raw) in text.split('\n').enumerate() {
        let lineno = index + 1;
        let line = raw.trim_end_matches('\r');
        if pyish::strip(line).is_empty() || pyish::lstrip(line).starts_with('#') {
            continue;
        }
        let parts = pyish::split_ws(line, 1);
        let head = parts[0];
        let rest = parts.get(1).map(|s| pyish::strip(s)).unwrap_or("");
        if head == "@ignore-path" {
            if rest.is_empty() {
                return Err(ConfigError(format!(
                    "{origin}:{lineno}: @ignore-path needs a glob"
                )));
            }
            rules.ignore_paths.push(Glob::new(rest));
        } else if head == "@allow-line" {
            let sub = pyish::split_ws(rest, 1);
            if sub.len() != 2 || !is_kind(sub[0]) {
                return Err(ConfigError(format!(
                    "{origin}:{lineno}: @allow-line needs a kind and a regex"
                )));
            }
            let regex = compile(pyish::strip(sub[1]), origin, lineno)?;
            rules
                .allow_lines
                .entry(sub[0].to_string())
                .or_default()
                .push(regex);
        } else if head == "@allow-in" {
            let sub = pyish::split_ws(rest, 2);
            if sub.len() != 3 || !(sub[1] == "*" || is_kind(sub[1])) {
                return Err(ConfigError(format!(
                    "{origin}:{lineno}: @allow-in needs a path glob, a kind and a regex"
                )));
            }
            let regex = compile(pyish::strip(sub[2]), origin, lineno)?;
            rules.allow_in.push(AllowIn {
                glob: Glob::new(sub[0]),
                kind: sub[1].to_string(),
                regex,
            });
        } else if head.starts_with('@') {
            return Err(ConfigError(format!(
                "{origin}:{lineno}: unknown directive {head}"
            )));
        } else {
            if !is_kind(head) {
                return Err(ConfigError(format!(
                    "{origin}:{lineno}: kind {} must be lowercase letters, digits and dashes",
                    pyish::repr(head)
                )));
            }
            if rest.is_empty() {
                return Err(ConfigError(format!(
                    "{origin}:{lineno}: kind {} has no regular expression",
                    pyish::repr(head)
                )));
            }
            rules.patterns.push(Pattern {
                kind: head.to_string(),
                regex: compile(rest, origin, lineno)?,
            });
        }
    }
    if rules.patterns.is_empty() {
        return Err(ConfigError(format!(
            "{origin}: no patterns; a scan with nothing to look for must not pass"
        )));
    }
    Ok(rules)
}

#[derive(Debug)]
pub struct AllowEntry {
    /// `Some` for an entry of the history form: it accepts one commit, path and kind, and `glob`
    /// holds the path, taken as it stands.
    pub commit: Option<String>,
    pub glob: Glob,
    pub kind: String,
    pub reason: String,
    pub lineno: usize,
    pub used: bool,
}

/// The other form of a list of private values, the one `grep -i -E -f` reads: one expression
/// per line, matched without regard to case; blank lines and lines that start with `#` are
/// left out. Every match is of the kind [`LISTED_KIND`].
pub fn parse_pattern_list(text: &str, origin: &str) -> Res<Rules> {
    let mut rules = Rules::default();
    for (index, raw) in text.split('\n').enumerate() {
        let line = raw.trim_end_matches('\r');
        if pyish::strip(line).is_empty() || line.starts_with('#') {
            continue;
        }
        rules.patterns.push(Pattern {
            kind: LISTED_KIND.to_string(),
            regex: compile(&format!("(?i){line}"), origin, index + 1)?,
        });
    }
    if rules.patterns.is_empty() {
        return Err(ConfigError(format!(
            "{origin}: no patterns; a scan with nothing to look for must not pass"
        )));
    }
    Ok(rules)
}

/// The rules of a pattern file, a pattern list, or both; `None` when neither is given.
pub fn load_patterns(file: Option<&str>, list: Option<&str>) -> Res<Option<Rules>> {
    type Parse = fn(&str, &str) -> Res<Rules>;
    let sources: [(Option<&str>, Parse); 2] = [(file, parse_patterns), (list, parse_pattern_list)];
    let mut rules: Option<Rules> = None;
    for (path, parse) in sources {
        let Some(path) = path.filter(|p| !p.is_empty()) else {
            continue;
        };
        let bytes = std::fs::read(path)
            .map_err(|e| ConfigError(format!("cannot read the pattern file: {e}")))?;
        let text = String::from_utf8(bytes)
            .map_err(|e| ConfigError(format!("cannot read the pattern file: {path}: {e}")))?;
        let read = parse(&text, path)?;
        match &mut rules {
            Some(rules) => rules.extend(read),
            None => rules = Some(read),
        }
    }
    Ok(rules)
}

pub fn parse_allow(text: &str, origin: &str) -> Res<Vec<AllowEntry>> {
    let mut entries = Vec::new();
    for (index, raw) in text.split('\n').enumerate() {
        let lineno = index + 1;
        let line = raw.trim_end_matches('\r');
        if pyish::strip(line).is_empty() || pyish::lstrip(line).starts_with('#') {
            continue;
        }
        if pyish::split_ws(line, 1)[0] == "@commit" {
            entries.push(parse_accept(line, origin, lineno)?);
            continue;
        }
        let parts = pyish::split_ws(line, 2);
        if parts.len() < 3 {
            return Err(ConfigError(format!(
                "{origin}:{lineno}: expected '<path-glob> <kind|*> <reason>'"
            )));
        }
        let (glob, kind, reason) = (parts[0], parts[1], pyish::strip(parts[2]));
        if kind != "*" && !is_kind(kind) {
            return Err(ConfigError(format!(
                "{origin}:{lineno}: bad kind {}",
                pyish::repr(kind)
            )));
        }
        if reason.chars().count() < MIN_REASON {
            return Err(ConfigError(format!(
                "{origin}:{lineno}: the reason is too short to be one"
            )));
        }
        entries.push(AllowEntry {
            commit: None,
            glob: Glob::new(glob),
            kind: kind.to_string(),
            reason: reason.to_string(),
            lineno,
            used: false,
        });
    }
    Ok(entries)
}

/// `@commit <full commit id> <path> <kind> <reason>`.
fn parse_accept(line: &str, origin: &str, lineno: usize) -> Res<AllowEntry> {
    let bad = || {
        ConfigError(format!(
            "{origin}:{lineno}: expected '@commit <full commit id> <path> <kind> <reason>'"
        ))
    };
    let parts = pyish::split_ws(line, 2);
    let [_, commit, rest] = parts[..] else {
        return Err(bad());
    };
    if !matches!(commit.len(), 40 | 64)
        || !commit
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    {
        return Err(bad());
    }
    let rest = pyish::lstrip(rest);
    let (path, rest) = match rest.strip_prefix('"') {
        Some(quoted) => quoted.split_once('"').ok_or_else(bad)?,
        None => rest.split_once(char::is_whitespace).ok_or_else(bad)?,
    };
    let parts = pyish::split_ws(pyish::lstrip(rest), 1);
    let [kind, reason] = parts[..] else {
        return Err(bad());
    };
    if !is_kind(kind) {
        return Err(bad());
    }
    let reason = pyish::strip(reason);
    if reason.chars().count() < MIN_REASON {
        return Err(ConfigError(format!(
            "{origin}:{lineno}: the reason is too short to be one"
        )));
    }
    Ok(AllowEntry {
        commit: Some(commit.to_string()),
        glob: Glob::new(path),
        kind: kind.to_string(),
        reason: reason.to_string(),
        lineno,
        used: false,
    })
}
