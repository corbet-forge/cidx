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

use leakscan::history::{private_hits, stale_entries, Found};
use leakscan::pyish::Glob;
use leakscan::rules::{load_patterns, parse_allow, ConfigError, Res, ALLOW_FILE};
use leakscan::scan::{mask_path, Finding};
use leakscan::source::{
    git_tree_entries, git_tree_heads, git_tree_links, index_links, iter_directory, Entry,
};
use leakscan::walk::What;
use leakscan::walk::{parse_refs, refs_within, walk_since};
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
    /// A list of one expression per line (see `leakscan::rules::parse_pattern_list`).
    #[serde(default)]
    pub pattern_list_file: Option<String>,
    /// History mode: a file of `<object id> <ref name>` lines, the branches and tags to read
    /// instead of those within the revision.
    #[serde(default)]
    pub refs_file: Option<String>,
    /// History mode: commits reachable from these are not read.
    #[serde(default)]
    pub not: Vec<String>,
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

fn glob_covers(glob: &Glob, path: &str) -> bool {
    glob.matches(path) || path.starts_with(&format!("{}/", glob.raw().trim_end_matches('/')))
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
    let rules = load_patterns(
        opts.patterns_file.as_deref(),
        opts.pattern_list_file.as_deref(),
    )?;
    if rules.is_none() && opts.require_patterns {
        return Err(ConfigError(
            "no pattern file supplied and patterns are required".to_string(),
        ));
    }
    Ok(rules)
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
    links: Vec<Entry>,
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
            // a submodule publishes its path and no file: only the private part reads it
            let mut all;
            let published = if links.is_empty() {
                entries
            } else {
                all = entries.to_vec();
                all.extend(links);
                &all
            };
            let mut fs = run_private_tree(published, r, &mut allow, &exclude)?;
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
    if let Some(rules) = &rules {
        secret_findings.retain(|found| {
            !entries
                .iter()
                .find(|(path, _)| *path == found.path)
                .and_then(|(_, data)| {
                    let text = String::from_utf8_lossy(data);
                    let line = text.split('\n').nth(found.line.checked_sub(1)?)?;
                    Some(leakscan::scan::secret_allowed(
                        &found.path,
                        line,
                        &found.kind,
                        rules,
                    ))
                })
                .unwrap_or(false)
        });
    }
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
    evaluate(&entries, index_links(root)?, opts, None)
}

/// Check the tree of a git revision.
pub fn check_git(repo: &str, rev: &str, opts: &CheckOptions) -> Res<CheckReport> {
    let entries = git_tree_entries(repo, rev)?;
    evaluate(&entries, git_tree_links(repo, rev)?, opts, None)
}

/// The files of a tree the licence part and the allow-list read whole.
fn read_whole(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    path == "REUSE.toml" || path == ALLOW_FILE || name == "Cargo.toml" || name.ends_with(".license")
}

/// The open findings of one part; the excerpt starts with the oldest commit that has it.
fn history_findings(found: &Found, part: Part) -> impl Iterator<Item = CheckFinding> + '_ {
    found.open().map(move |group| CheckFinding {
        path: group.path.clone(),
        line: group.line,
        part,
        kind: group.kind.clone(),
        excerpt: format!("{}: {}", group.commit, group.excerpt),
    })
}

/// Check the history of `rev` and of the branches and tags within it (or of those of
/// `refs_file`), plus the licence part on the tree at `rev`.
pub fn check_history(repo: &str, rev: &str, opts: &CheckOptions) -> Res<CheckReport> {
    let entries = git_tree_heads(repo, rev, read_whole)?;
    let exclude = exclude_globs(opts);
    let mut allow = load_allow(opts, &entries)?;
    let rules = load_rules(opts)?;
    let refs = match &opts.refs_file {
        Some(path) => {
            let text = std::fs::read_to_string(path)
                .map_err(|e| ConfigError(format!("cannot read the list of refs: {path}: {e}")))?;
            parse_refs(&text, path)?
        }
        None => refs_within(repo, rev)?,
    };

    let mut private = Found::default();
    let mut secrets = Found::default();
    walk_since(repo, rev, &refs, &opts.not, &mut |item| {
        if let Some(rules) = &rules {
            for hit in private_hits(item, rules, &exclude, false)? {
                let shown = mask_path(item.path, rules, false)?;
                private.add(item, hit, shown, &mut allow);
            }
        }
        let excluded = !item.meta && exclude.iter().any(|g| glob_covers(g, item.path));
        if excluded {
            return Ok(());
        }
        for hit in secrets::history_hits(item, &allow) {
            if let (Some(rules), What::Line { text, .. }) = (&rules, &item.what) {
                if leakscan::scan::secret_allowed(item.path, text, &hit.kind, rules) {
                    continue;
                }
            }
            let shown = match &rules {
                Some(rules) => mask_path(item.path, rules, false)?,
                None => item.path.to_string(),
            };
            let found = Finding::new(&hit.path, hit.line, &hit.kind, &hit.excerpt);
            secrets.add(item, found, shown, &mut allow);
        }
        Ok(())
    })?;

    let mut findings: Vec<CheckFinding> = history_findings(&private, Part::Private)
        .chain(history_findings(&secrets, Part::Secrets))
        .collect();

    // an entry that accepted nothing is reported, unless its part was not looked at
    let origin = opts.allow_file.as_deref().unwrap_or(ALLOW_FILE);
    let is_private = |kind: &str| rules.as_ref().is_some_and(|r| r.has_kind(kind));
    let judged = |kind: &str| rules.is_some() || secrets::is_secret_kind(kind) || is_private(kind);
    // with commits left unread, an entry that accepted nothing may name one of them
    let stale = if opts.not.is_empty() {
        stale_entries(&allow, origin, judged)
    } else {
        Vec::new()
    };
    for (kind, stale) in stale {
        findings.push(CheckFinding {
            path: stale.path,
            line: stale.line,
            part: if is_private(&kind) {
                Part::Private
            } else {
                Part::Secrets
            },
            kind: stale.kind,
            excerpt: stale.excerpt,
        });
    }

    findings.append(&mut licence::check_licence(
        &entries,
        &exclude,
        &opts.allow_licences,
    )?);
    findings.sort();
    findings.dedup();

    let mut parts: BTreeMap<Part, PartStatus> = BTreeMap::new();
    for part in [Part::Private, Part::Secrets, Part::Licence] {
        let has = findings.iter().any(|f| f.part == part);
        parts.insert(part, status_for(has));
    }
    if rules.is_none() {
        parts.insert(Part::Private, PartStatus::Skipped);
    }

    Ok(CheckReport { parts, findings })
}
