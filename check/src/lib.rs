// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! Unified exchange check: may this repository be public?
//!
//! Three parts, one report:
//! - `private`: caller-supplied private patterns, via the workspace
//!   `leakscan` library (always masked).
//! - `secrets`: built-in generic secret shapes (strict / token / generic /
//!   file-name rules), never printing a matched secret value.
//! - `licence`: REUSE 3.3 compatible licence coverage.
//!
//! A part with no patterns to run is `Skipped`, never silently `Pass`.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;

use leakscan::pyish::Glob;
use leakscan::rules::{parse_allow, parse_patterns, ConfigError, Res, ALLOW_FILE};
use leakscan::source::{git_tree_entries, iter_directory, Entry};
use serde::{Deserialize, Serialize};

pub mod cli;
pub mod licence;
pub mod secrets;
pub mod toml_lite;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Part {
    Private,
    Secrets,
    Licence,
}

impl fmt::Display for Part {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Part::Private => "private",
            Part::Secrets => "secrets",
            Part::Licence => "licence",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PartStatus {
    Pass,
    Fail,
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct CheckFinding {
    pub path: String,
    pub line: usize,
    pub part: Part,
    pub kind: String,
    pub excerpt: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CheckOptions {
    pub patterns_file: Option<String>,
    pub require_patterns: bool,
    pub allow_file: Option<String>,
    pub no_allow: bool,
    pub exclude: Vec<String>,
    pub allow_licences: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckReport {
    // BTreeMap serializes with string keys via serde's map support for
    // integer/string keys only; Part is an enum, so serialize through a
    // helper below. Plain derive would fail, so this field uses a custom
    // (de)serializer.
    #[serde(serialize_with = "ser_parts", deserialize_with = "de_parts")]
    pub parts: BTreeMap<Part, PartStatus>,
    pub findings: Vec<CheckFinding>,
}

fn ser_parts<S>(m: &BTreeMap<Part, PartStatus>, s: S) -> Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    use serde::ser::SerializeMap;
    let mut map = s.serialize_map(Some(m.len()))?;
    for (k, v) in m {
        map.serialize_entry(&k.to_string(), v)?;
    }
    map.end()
}

fn de_parts<'de, D>(d: D) -> Result<BTreeMap<Part, PartStatus>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let m = BTreeMap::<String, PartStatus>::deserialize(d)?;
    let mut out = BTreeMap::new();
    for (k, v) in m {
        let part = match k.as_str() {
            "private" => Part::Private,
            "secrets" => Part::Secrets,
            "licence" => Part::Licence,
            other => {
                return Err(serde::de::Error::unknown_field(
                    Box::leak(other.to_string().into_boxed_str()),
                    &["private", "secrets", "licence"],
                ))
            }
        };
        out.insert(part, v);
    }
    Ok(out)
}

impl CheckReport {
    pub fn is_clean(&self) -> bool {
        self.findings.is_empty() && !self.parts.values().any(|s| matches!(s, PartStatus::Fail))
    }
}

fn exclude_globs(opts: &CheckOptions) -> Vec<Glob> {
    opts.exclude.iter().map(|g| Glob::new(g)).collect()
}

fn load_allow(opts: &CheckOptions, entries: &[Entry]) -> Res<Vec<leakscan::rules::AllowEntry>> {
    if opts.no_allow {
        return Ok(Vec::new());
    }
    if let Some(path) = opts.allow_file.as_deref().filter(|p| !p.is_empty()) {
        let bytes = std::fs::read(path)
            .map_err(|e| ConfigError(format!("cannot read the allow-list: {e}")))?;
        let text = String::from_utf8(bytes)
            .map_err(|e| ConfigError(format!("cannot read the allow-list: {path}: {e}")))?;
        return parse_allow(&text, path);
    }
    if let Some((_, data)) = entries.iter().find(|(p, _)| p == ALLOW_FILE) {
        let text = String::from_utf8_lossy(data).into_owned();
        return parse_allow(&text, ALLOW_FILE);
    }
    Ok(Vec::new())
}

fn load_rules(opts: &CheckOptions) -> Res<Option<leakscan::rules::Rules>> {
    match opts.patterns_file.as_deref().filter(|p| !p.is_empty()) {
        Some(path) => {
            let bytes = std::fs::read(path)
                .map_err(|e| ConfigError(format!("cannot read the pattern file: {e}")))?;
            let text = String::from_utf8(bytes)
                .map_err(|e| ConfigError(format!("cannot read the pattern file: {path}: {e}")))?;
            Ok(Some(parse_patterns(&text, path)?))
        }
        None => {
            if opts.require_patterns {
                Err(ConfigError(
                    "no pattern file supplied and patterns are required".to_string(),
                ))
            } else {
                Ok(None)
            }
        }
    }
}

fn status_for(has_findings: bool) -> PartStatus {
    if has_findings {
        PartStatus::Fail
    } else {
        PartStatus::Pass
    }
}

fn run_private_tree(
    entries: &[Entry],
    rules: &leakscan::rules::Rules,
    allow: &mut [leakscan::rules::AllowEntry],
    exclude: &[Glob],
) -> Res<Vec<CheckFinding>> {
    let (found, _) =
        leakscan::scan::scan_entries(entries, rules, allow, exclude, false, ALLOW_FILE)?;
    Ok(found
        .into_iter()
        .map(|f| CheckFinding {
            path: f.path,
            line: f.line,
            part: Part::Private,
            kind: f.kind,
            excerpt: f.excerpt,
        })
        .collect())
}

fn evaluate(
    entries: &[Entry],
    opts: &CheckOptions,
    history_findings: Option<Vec<CheckFinding>>,
) -> Res<CheckReport> {
    let exclude = exclude_globs(opts);
    let mut parts: BTreeMap<Part, PartStatus> = BTreeMap::new();
    let mut findings: Vec<CheckFinding> = Vec::new();

    let rules = load_rules(opts)?;

    // Private
    match (&rules, &history_findings) {
        (Some(r), None) => {
            let mut allow = load_allow(opts, entries)?;
            let mut fs = run_private_tree(entries, r, &mut allow, &exclude)?;
            findings.append(&mut fs);
        }
        (Some(r), Some(hist_priv)) => {
            // history mode: private findings come from the history scan
            let _ = r;
            findings.extend(hist_priv.iter().cloned());
        }
        (None, _) => {
            parts.insert(Part::Private, PartStatus::Skipped);
        }
    }

    // Secrets
    let allow_for_secrets = load_allow(opts, entries)?;
    let mut secret_findings: Vec<CheckFinding> = Vec::new();
    if let Some(hist) = &history_findings {
        // `history_findings` here carries the secrets history findings when
        // the caller passes them separately; see check_history. For the
        // tree path history_findings is None.
        let _ = hist;
    }
    secret_findings.extend(secrets::scan_entries(entries, &allow_for_secrets, &exclude));
    findings.extend(secret_findings);

    // Licence (tree at the revision / directory)
    let mut lic = licence::check_licence(entries, &exclude, &opts.allow_licences)?;
    findings.append(&mut lic);

    findings.sort();
    findings.dedup();

    parts.entry(Part::Private).or_insert_with(|| {
        let has = findings.iter().any(|f| f.part == Part::Private);
        status_for(has)
    });
    let has_secrets = findings.iter().any(|f| f.part == Part::Secrets);
    parts.insert(Part::Secrets, status_for(has_secrets));
    let has_licence = findings.iter().any(|f| f.part == Part::Licence);
    parts.insert(Part::Licence, status_for(has_licence));

    Ok(CheckReport { parts, findings })
}

/// Check a directory tree.
pub fn check_tree(root: &Path, opts: &CheckOptions) -> Res<CheckReport> {
    let entries = iter_directory(root)?;
    evaluate(&entries, opts, None)
}

/// Check the tree of a git revision.
pub fn check_git(repo: &str, rev: &str, opts: &CheckOptions) -> Res<CheckReport> {
    let entries = git_tree_entries(repo, rev)?;
    evaluate(&entries, opts, None)
}

/// Check git history plus the licence part on the tree at `rev`.
pub fn check_history(repo: &str, rev: &str, opts: &CheckOptions) -> Res<CheckReport> {
    let entries = git_tree_entries(repo, rev)?;
    let exclude = exclude_globs(opts);
    let allow = load_allow(opts, &entries)?;

    let mut parts: BTreeMap<Part, PartStatus> = BTreeMap::new();
    let mut findings: Vec<CheckFinding> = Vec::new();

    // Private via leakscan history (examples become findings, masked).
    let rules = load_rules(opts)?;
    match &rules {
        Some(r) => {
            let hist = leakscan::history::scan_history(repo, rev, r, &exclude, false)?;
            let kinds = hist["kinds"].as_object().cloned().unwrap_or_default();
            for (kind, row) in &kinds {
                if let Some(examples) = row["examples"].as_array() {
                    for ex in examples {
                        let path = ex["path"].as_str().unwrap_or("<message>").to_string();
                        let line = ex["line"].as_u64().unwrap_or(0) as usize;
                        let excerpt = ex["excerpt"].as_str().unwrap_or("***").to_string();
                        findings.push(CheckFinding {
                            path,
                            line,
                            part: Part::Private,
                            kind: kind.clone(),
                            excerpt,
                        });
                    }
                }
            }
            // If a kind had hits but no examples were captured (should not
            // happen), still fail the part via a synthetic finding.
            if findings.iter().all(|f| f.part != Part::Private) && !kinds.is_empty() {
                for kind in kinds.keys() {
                    findings.push(CheckFinding {
                        path: "<history>".to_string(),
                        line: 0,
                        part: Part::Private,
                        kind: kind.clone(),
                        excerpt: "***".to_string(),
                    });
                }
            }
        }
        None => {
            parts.insert(Part::Private, PartStatus::Skipped);
        }
    }

    // Secrets across history.
    let mut secret_hist = secrets::scan_history(repo, rev, &allow)?;
    findings.append(&mut secret_hist);

    // Licence on the tree at rev.
    let mut lic = licence::check_licence(&entries, &exclude, &opts.allow_licences)?;
    findings.append(&mut lic);

    findings.sort();
    findings.dedup();

    parts.entry(Part::Private).or_insert_with(|| {
        let has = findings.iter().any(|f| f.part == Part::Private);
        status_for(has)
    });
    let has_secrets = findings.iter().any(|f| f.part == Part::Secrets);
    parts.insert(Part::Secrets, status_for(has_secrets));
    let has_licence = findings.iter().any(|f| f.part == Part::Licence);
    parts.insert(Part::Licence, status_for(has_licence));

    Ok(CheckReport { parts, findings })
}
