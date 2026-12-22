// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! REUSE 3.3 compatible licence checking over `(path, content)` entries.
//!
//! A file is covered when any of these gives it an SPDX identifier:
//! a `<path>.license` sidecar, an inline `SPDX-License-Identifier:` header in
//! the first 64 lines of a UTF-8 text file, or a matching `REUSE.toml`
//! `[[annotations]]` entry honouring its `precedence`. Every referenced SPDX
//! identifier must have `LICENSES/<ID>.txt`; every such file must be
//! referenced. Binary files are covered the same way (sidecar / REUSE.toml),
//! so an uncovered binary file is flagged like any other.

use std::collections::{BTreeMap, BTreeSet};

use leakscan::pyish::Glob;
use leakscan::rules::Res;
use leakscan::source::Entry;

use crate::toml_lite;
use crate::{CheckFinding, Part};

/// Does `id` look like a licence text file name under LICENSES/?
fn licence_text_id(path: &str) -> Option<String> {
    let rest = path.strip_prefix("LICENSES/")?;
    if rest.contains('/') {
        return None;
    }
    let stem = rest.strip_suffix(".txt")?;
    if stem.is_empty() {
        return None;
    }
    Some(stem.to_string())
}

fn is_reuse_metadata(path: &str) -> bool {
    if path.starts_with("LICENSES/") {
        return true;
    }
    if path == "REUSE.toml" {
        return true;
    }
    if path.ends_with(".license") {
        return true;
    }
    let base = path.rsplit('/').next().unwrap_or(path);
    base == "LICENSE"
        || base.starts_with("LICENSE.")
        || base == "COPYING"
        || base.starts_with("COPYING.")
}

fn glob_matches(pattern: &str, path: &str) -> bool {
    // REUSE globs: `*` and `**`. leakscan's Glob treats `*` as crossing `/`
    // (fnmatch), so `*.rs` would also match `src/a.rs`. For REUSE that is
    // wrong: `*` must not cross `/`, `**` must. Compile a small matcher.
    reuse_glob_matches(pattern, path)
}

fn reuse_glob_matches(pattern: &str, path: &str) -> bool {
    DocGlob::new(pattern).matches(path)
}

struct DocGlob {
    parts: Vec<GlobPart>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum GlobPart {
    Literal(String),
    Star,     // *  (no /)
    StarStar, // ** (any, including /)
    Question, // ?  (no /)
    Slash,
}

impl DocGlob {
    fn new(pattern: &str) -> DocGlob {
        let mut parts = Vec::new();
        let mut lit = String::new();
        let chars: Vec<char> = pattern.chars().collect();
        let mut i = 0;
        while i < chars.len() {
            match chars[i] {
                '*' => {
                    if !lit.is_empty() {
                        parts.push(GlobPart::Literal(std::mem::take(&mut lit)));
                    }
                    if chars.get(i + 1) == Some(&'*') {
                        parts.push(GlobPart::StarStar);
                        i += 2;
                    } else {
                        parts.push(GlobPart::Star);
                        i += 1;
                    }
                }
                '?' => {
                    if !lit.is_empty() {
                        parts.push(GlobPart::Literal(std::mem::take(&mut lit)));
                    }
                    parts.push(GlobPart::Question);
                    i += 1;
                }
                '/' => {
                    if !lit.is_empty() {
                        parts.push(GlobPart::Literal(std::mem::take(&mut lit)));
                    }
                    parts.push(GlobPart::Slash);
                    i += 1;
                }
                c => {
                    lit.push(c);
                    i += 1;
                }
            }
        }
        if !lit.is_empty() {
            parts.push(GlobPart::Literal(lit));
        }
        DocGlob { parts }
    }

    fn matches(&self, path: &str) -> bool {
        let text: Vec<char> = path.chars().collect();
        self.go(0, 0, &text)
    }

    fn go(&self, pi: usize, ti: usize, text: &[char]) -> bool {
        if pi == self.parts.len() {
            return ti == text.len();
        }
        match &self.parts[pi] {
            GlobPart::Literal(lit) => {
                let lit_chars: Vec<char> = lit.chars().collect();
                if ti + lit_chars.len() > text.len() {
                    return false;
                }
                if text[ti..ti + lit_chars.len()] != lit_chars[..] {
                    return false;
                }
                self.go(pi + 1, ti + lit_chars.len(), text)
            }
            GlobPart::Slash => {
                if ti < text.len() && text[ti] == '/' {
                    self.go(pi + 1, ti + 1, text)
                } else {
                    false
                }
            }
            GlobPart::Question => {
                if ti < text.len() && text[ti] != '/' {
                    self.go(pi + 1, ti + 1, text)
                } else {
                    false
                }
            }
            GlobPart::Star => {
                let mut k = ti;
                loop {
                    if self.go(pi + 1, k, text) {
                        return true;
                    }
                    if k < text.len() && text[k] != '/' {
                        k += 1;
                    } else {
                        return false;
                    }
                }
            }
            GlobPart::StarStar => {
                // `**/` may match zero directories; `/**` at the end matches
                // everything below.
                let mut k = ti;
                loop {
                    if self.go(pi + 1, k, text) {
                        return true;
                    }
                    if k < text.len() {
                        k += 1;
                    } else {
                        return false;
                    }
                }
            }
        }
    }
}

/// Split an SPDX expression into atomic licence IDs.
pub fn spdx_ids(expr: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for token in expr.split(|c: char| c.is_whitespace() || c == '(' || c == ')') {
        if token.is_empty() {
            continue;
        }
        match token {
            "AND" | "OR" | "WITH" | "+" => continue,
            _ => {
                // strip a trailing '+' (the "or later" marker)
                let id = token.trim_end_matches('+');
                if !out.iter().any(|x| x == id) {
                    out.push(id.to_string());
                }
            }
        }
    }
    out
}

fn inline_identifier(data: &[u8]) -> Option<String> {
    let text = String::from_utf8(data.to_vec()).ok()?;
    for line in text.lines().take(64) {
        if let Some(pos) = line.find("SPDX-License-Identifier:") {
            let rest = &line[pos + "SPDX-License-Identifier:".len()..];
            let expr = rest.trim();
            if !expr.is_empty() {
                return Some(expr.to_string());
            }
        }
    }
    None
}

fn sidecar_identifier(by_path: &BTreeMap<&str, &[u8]>, path: &str) -> Option<String> {
    let side = format!("{path}.license");
    let data = by_path.get(side.as_str())?;
    let text = String::from_utf8_lossy(data);
    for line in text.lines() {
        if let Some(pos) = line.find("SPDX-License-Identifier:") {
            let rest = &line[pos + "SPDX-License-Identifier:".len()..];
            let expr = rest.trim();
            if !expr.is_empty() {
                return Some(expr.to_string());
            }
        }
    }
    None
}

fn covering_expressions(
    path: &str,
    data: &[u8],
    by_path: &BTreeMap<&str, &[u8]>,
    reuse: &toml_lite::ReuseConfig,
) -> Vec<String> {
    let mut file_ids: Vec<String> = Vec::new();
    if let Some(expr) = sidecar_identifier(by_path, path) {
        file_ids.extend(spdx_ids(&expr));
    }
    if let Some(expr) = inline_identifier(data) {
        for id in spdx_ids(&expr) {
            if !file_ids.contains(&id) {
                file_ids.push(id);
            }
        }
    }
    // REUSE.toml annotations, in order
    let mut result = file_ids.clone();
    for ann in &reuse.annotations {
        let hit = ann.paths.iter().any(|p| glob_matches(p, path));
        if !hit {
            continue;
        }
        match ann.precedence.as_str() {
            "override" => {
                result = ann.identifiers.iter().flat_map(|e| spdx_ids(e)).collect();
            }
            "aggregate" => {
                for id in ann.identifiers.iter().flat_map(|e| spdx_ids(e)) {
                    if !result.contains(&id) {
                        result.push(id);
                    }
                }
            }
            // closest (default)
            _ => {
                if result.is_empty() {
                    result = ann.identifiers.iter().flat_map(|e| spdx_ids(e)).collect();
                }
            }
        }
    }
    result
}

fn finding(path: &str, kind: &str, excerpt: &str) -> CheckFinding {
    CheckFinding {
        path: path.to_string(),
        line: 0,
        part: Part::Licence,
        kind: kind.to_string(),
        excerpt: excerpt.to_string(),
    }
}

/// Check licence coverage over `entries`. `exclude` globs skip entries.
pub fn check_licence(
    entries: &[Entry],
    exclude: &[Glob],
    allow_licences: &[String],
) -> Res<Vec<CheckFinding>> {
    let excluded = |p: &str| {
        exclude
            .iter()
            .any(|g| g.matches(p) || p.starts_with(&format!("{}/", g.raw().trim_end_matches('/'))))
    };
    let live: Vec<&Entry> = entries.iter().filter(|(p, _)| !excluded(p)).collect();
    let by_path: BTreeMap<&str, &[u8]> = live
        .iter()
        .map(|(p, d)| (p.as_str(), d.as_slice()))
        .collect();

    let mut reuse = toml_lite::ReuseConfig::default();
    if let Some(data) = by_path.get("REUSE.toml") {
        let text = String::from_utf8_lossy(data).into_owned();
        reuse = toml_lite::parse_reuse(&text, "REUSE.toml")?;
    }

    // licence texts present
    let mut present_texts: BTreeMap<String, String> = BTreeMap::new(); // id -> path
    for (path, _) in &live {
        if let Some(id) = licence_text_id(path) {
            present_texts.insert(id, path.clone());
        }
    }

    let mut findings: Vec<CheckFinding> = Vec::new();
    let mut referenced: BTreeSet<String> = BTreeSet::new();

    for (path, data) in &live {
        if is_reuse_metadata(path) {
            continue;
        }
        let ids = covering_expressions(path, data, &by_path, &reuse);
        if ids.is_empty() {
            findings.push(finding(path, "missing-licence", "***"));
            continue;
        }
        for id in &ids {
            referenced.insert(id.clone());
        }
        // disallowed check happens below per referenced id
    }

    // Cargo.toml licence expressions count as references too.
    let mut cargo_exprs: BTreeMap<String, Vec<String>> = BTreeMap::new(); // path -> ids
    let mut root_workspace_licence: Option<String> = None;
    for (path, data) in &live {
        if path.rsplit('/').next() != Some("Cargo.toml") {
            continue;
        }
        let text = String::from_utf8_lossy(data).into_owned();
        let parsed = toml_lite::parse_cargo_licence(&text, path)?;
        if path == "Cargo.toml" {
            root_workspace_licence = parsed.workspace_package_license.clone();
        }
        // A workspace-inherited licence is resolved after the root is known,
        // in the second pass below.
        let expr: Option<String> = parsed.package_license.clone();
        if let Some(e) = expr {
            let ids = spdx_ids(&e);
            for id in &ids {
                referenced.insert(id.clone());
            }
            cargo_exprs.insert(path.clone(), ids);
        }
    }
    // second pass for workspace-inherited Cargo licences
    for (path, data) in &live {
        if path.rsplit('/').next() != Some("Cargo.toml") {
            continue;
        }
        let text = String::from_utf8_lossy(data).into_owned();
        let parsed = toml_lite::parse_cargo_licence(&text, path)?;
        if parsed.package_license.is_none() && parsed.package_license_workspace {
            if let Some(ws) = &root_workspace_licence {
                let ids = spdx_ids(ws);
                for id in &ids {
                    referenced.insert(id.clone());
                }
                cargo_exprs.insert(path.clone(), ids);
            } else {
                findings.push(finding(path, "cargo-licence-mismatch", "***"));
            }
        }
    }

    // missing licence texts
    for id in &referenced {
        if !present_texts.contains_key(id) {
            findings.push(finding(
                &format!("LICENSES/{id}.txt"),
                "missing-licence-text",
                "***",
            ));
        }
    }
    // unused licence texts
    for (id, path) in &present_texts {
        if !referenced.contains(id) {
            findings.push(finding(path, "unused-licence-text", "***"));
        }
    }
    // disallowed
    if !allow_licences.is_empty() {
        let allow_set: BTreeSet<&str> = allow_licences.iter().map(|s| s.as_str()).collect();
        for id in &referenced {
            if !allow_set.contains(id.as_str()) {
                findings.push(finding(
                    &format!("LICENSES/{id}.txt"),
                    "disallowed-licence",
                    "***",
                ));
            }
        }
        // Cargo mismatch: a Cargo licence naming a disallowed licence
        for (path, ids) in &cargo_exprs {
            if ids.iter().any(|id| !allow_set.contains(id.as_str())) {
                findings.push(finding(path, "cargo-licence-mismatch", "***"));
            }
        }
    }
    // Cargo mismatch: declared Cargo licence ids must be in the covered set
    // (referenced by files) — if a Cargo id is neither present as a text nor
    // referenced by any covered file, it is still a referenced id above, so
    // the meaningful check is: Cargo ids that are disallowed (handled) or
    // whose text is missing (handled as missing-licence-text). Additionally,
    // if a Cargo.toml declares a licence but no file is covered by it and no
    // LICENSES text exists, flag the mismatch directly on the Cargo path.
    for (path, ids) in &cargo_exprs {
        for id in ids {
            if !present_texts.contains_key(id) {
                // already reported as missing-licence-text; also point at Cargo
                let already = findings
                    .iter()
                    .any(|f| f.kind == "cargo-licence-mismatch" && &f.path == path);
                if !already {
                    findings.push(finding(path, "cargo-licence-mismatch", "***"));
                }
                break;
            }
        }
        let _ = ids;
    }

    findings.sort();
    findings.dedup();
    Ok(findings)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spdx_expression_splits_to_ids() {
        assert_eq!(spdx_ids("MIT OR Apache-2.0"), ["MIT", "Apache-2.0"]);
        assert_eq!(
            spdx_ids("(MIT AND Apache-2.0) WITH Classpath-exception-2.0"),
            ["MIT", "Apache-2.0", "Classpath-exception-2.0"]
        );
        assert_eq!(spdx_ids("GPL-2.0+"), ["GPL-2.0"]);
        assert_eq!(
            spdx_ids("LicenseRef-Proprietary"),
            ["LicenseRef-Proprietary"]
        );
    }

    #[test]
    fn reuse_globs() {
        assert!(reuse_glob_matches("**", "a/b/c.txt"));
        assert!(reuse_glob_matches("*.rs", "a.rs"));
        assert!(!reuse_glob_matches("*.rs", "src/a.rs"));
        assert!(reuse_glob_matches("src/**", "src/a/b.rs"));
        assert!(reuse_glob_matches("docs/*.md", "docs/a.md"));
        assert!(!reuse_glob_matches("docs/*.md", "docs/x/a.md"));
        assert!(reuse_glob_matches("**/*.md", "a/b.md"));
        assert!(reuse_glob_matches("a?c.txt", "abc.txt"));
        assert!(!reuse_glob_matches("a?c.txt", "a/c.txt"));
    }
}
