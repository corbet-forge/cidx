// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! History: the private values in everything a revision and its branches and tags publish (see
//! [`crate::walk`]), and the judged findings that are accepted.

use std::collections::{BTreeMap, BTreeSet};
use std::hash::{DefaultHasher, Hash, Hasher};

use serde_json::{json, Map, Value};

use crate::pyish::Glob;
use crate::rules::{AllowEntry, Res, Rules};
use crate::scan::{is_ignored, mask_path, scan_path_name, scan_text, Finding};
use crate::walk::{refs_within, walk, Item, What};

/// The private values of one walked item; `path` of each finding is the real one.
pub fn private_hits(
    item: &Item<'_>,
    rules: &Rules,
    extra_ignore: &[Glob],
    reveal: bool,
) -> Res<Vec<Finding>> {
    if !item.meta && is_ignored(item.path, rules, extra_ignore) {
        return Ok(Vec::new());
    }
    match item.what {
        What::Path => scan_path_name(item.path, rules, reveal),
        What::Line { number, text, .. } => Ok(scan_text(item.path, text, rules, reveal)?
            .into_iter()
            .map(|found| Finding {
                line: number,
                ..found
            })
            .collect()),
    }
}

/// One place a finding was committed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Occurrence {
    /// The position of the commit, 0 = newest.
    pub index: usize,
    order: usize,
    pub line: usize,
}

/// One finding: the same text in the same file for the same kind, however often it was
/// committed.
#[derive(Debug)]
pub struct Group {
    pub kind: String,
    /// The path as shown: a private value in it is masked.
    pub path: String,
    pub excerpt: String,
    /// The oldest commit that has it, its date and the line there.
    pub commit: String,
    pub date: String,
    pub line: usize,
    oldest: usize,
    pub occurrences: Vec<Occurrence>,
    accepted: bool,
}

/// The findings of a walk, less the accepted ones.
#[derive(Debug, Default)]
pub struct Found {
    groups: BTreeMap<(String, String, u64), Group>,
    commits: BTreeMap<usize, (String, String)>,
    order: usize,
}

impl Found {
    /// Takes one finding of `item`. `shown` is the path as it may be printed. An entry of
    /// `allow` that names this commit, path and kind accepts the finding.
    pub fn add(
        &mut self,
        item: &Item<'_>,
        found: Finding,
        shown: String,
        allow: &mut [AllowEntry],
    ) {
        let mut accepted = false;
        for entry in allow.iter_mut() {
            if entry.commit.as_deref() == Some(item.commit)
                && entry.kind == found.kind
                && (entry.glob.raw() == item.path || entry.glob.raw() == shown)
            {
                entry.used = true;
                accepted = true;
            }
        }
        let mut text = DefaultHasher::new();
        match item.what {
            What::Path => item.path.hash(&mut text),
            What::Line { text: line, .. } => line.hash(&mut text),
        }
        let key = (found.kind.clone(), item.path.to_string(), text.finish());
        self.commits
            .entry(item.index)
            .or_insert_with(|| (item.commit.to_string(), item.date.to_string()));
        self.order += 1;
        let group = self.groups.entry(key).or_insert_with(|| Group {
            kind: found.kind,
            path: shown,
            excerpt: found.excerpt,
            commit: String::new(),
            date: String::new(),
            line: 0,
            oldest: 0,
            occurrences: Vec::new(),
            accepted: false,
        });
        group.accepted |= accepted;
        if group.commit.is_empty() || item.index > group.oldest {
            group.oldest = item.index;
            group.commit = item.commit.to_string();
            group.date = item.date.to_string();
            group.line = found.line;
        }
        group.occurrences.push(Occurrence {
            index: item.index,
            order: self.order,
            line: found.line,
        });
    }

    /// The findings nobody accepted.
    pub fn open(&self) -> impl Iterator<Item = &Group> {
        self.groups.values().filter(|g| !g.accepted)
    }

    /// The commit at a position and its date.
    pub fn commit(&self, index: usize) -> (&str, &str) {
        self.commits
            .get(&index)
            .map_or(("", ""), |(id, date)| (id, date))
    }
}

/// The entries of the history form that accepted nothing, of the kinds that `judged` says were
/// looked for.
pub fn stale_entries(
    allow: &[AllowEntry],
    origin: &str,
    judged: impl Fn(&str) -> bool,
) -> Vec<(String, Finding)> {
    allow
        .iter()
        .filter(|e| !e.used && judged(&e.kind))
        .filter_map(|e| {
            let commit = e.commit.as_deref()?;
            let found = Finding::new(
                origin,
                e.lineno,
                "stale-allow",
                &format!(
                    "@commit {commit} {} {}: the entry matches no finding",
                    e.glob.raw(),
                    e.kind
                ),
            );
            Some((e.kind.clone(), found))
        })
        .collect()
}

fn kinds(found: &Found, rules: &Rules, reveal: bool) -> Res<Map<String, Value>> {
    let mut by_kind: BTreeMap<&str, Vec<(Occurrence, &Group)>> = BTreeMap::new();
    for group in found.open() {
        by_kind
            .entry(&group.kind)
            .or_default()
            .extend(group.occurrences.iter().map(|o| (*o, group)));
    }
    let mut out = Map::new();
    for (kind, mut hits) in by_kind {
        hits.sort_by_key(|(at, _)| *at);
        let commits: BTreeSet<usize> = hits.iter().map(|(at, _)| at.index).collect();
        let hit = |index: usize| {
            let (commit, date) = found.commit(index);
            json!({"commit": commit, "date": date})
        };
        let mut examples = Vec::new();
        for (at, group) in hits.iter().take(3) {
            let (commit, _) = found.commit(at.index);
            examples.push(json!({
                "commit": commit.chars().take(12).collect::<String>(),
                "path": mask_path(&group.path, rules, reveal)?,
                "line": at.line,
                "excerpt": group.excerpt,
            }));
        }
        out.insert(
            kind.to_string(),
            json!({
                "commits": commits.len(),
                "lines": hits.len(),
                "first": commits.last().map_or(Value::Null, |&i| hit(i)),
                "last": commits.first().map_or(Value::Null, |&i| hit(i)),
                "examples": examples,
            }),
        );
    }
    Ok(out)
}

/// The report of `rev` and of the branches and tags within it. `allow` entries of the history
/// form accept findings; those that accept nothing are listed under `stale_allow`.
pub fn scan_history(
    repo: &str,
    rev: &str,
    rules: &Rules,
    extra_ignore: &[Glob],
    allow: &mut [AllowEntry],
    allow_origin: &str,
    reveal: bool,
) -> Res<Value> {
    let refs = refs_within(repo, rev)?;
    let mut found = Found::default();
    let commits = walk(repo, rev, &refs, &mut |item| {
        for hit in private_hits(item, rules, extra_ignore, reveal)? {
            let shown = mask_path(item.path, rules, reveal)?;
            found.add(item, hit, shown, allow);
        }
        Ok(())
    })?;
    let hit_commits: BTreeSet<usize> = found
        .open()
        .flat_map(|g| g.occurrences.iter().map(|o| o.index))
        .collect();
    let mut report = json!({
        "commits": commits,
        "commits_with_hits": hit_commits.len(),
        "kinds": kinds(&found, rules, reveal)?,
    });
    let stale = stale_entries(allow, allow_origin, |kind| rules.has_kind(kind));
    if !stale.is_empty() {
        report["stale_allow"] = stale.iter().map(|(_, found)| found.render()).collect();
    }
    Ok(report)
}
