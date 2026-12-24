// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! Built-in generic secret-shape rules.
//!
//! These are public shapes only: no deployment values, host names or private
//! patterns. Findings never contain the matched secret value: every matched
//! span is replaced with `***` (the same mask `leakscan` uses).
//!
//! Waiver classes mirror the forge push guard:
//! - `strict` rules are waived only by an inline `# push-guard: allow <reason>`
//!   marker on the same line or the immediately preceding line; `.leak-allow`
//!   path entries and `testdata/`/`fixtures/` paths never waive them.
//! - `token` rules are waived by the inline marker or a matching `.leak-allow`
//!   entry.
//! - `generic` rules are additionally skipped under `testdata/`/`fixtures/`.
//! - file-name rules are waived by a matching `.leak-allow` entry only.

use std::collections::HashSet;
use std::sync::OnceLock as StdOnceLock;

use leakscan::pyish::Glob;
use leakscan::rules::AllowEntry;
use leakscan::scan::{is_binary, readable, MASK};
use leakscan::source::Entry;
use leakscan::walk::{Item, What};
use regex::Regex;

use crate::{CheckFinding, Part};

const INLINE_MARKER: &str = leakscan::walk::MARKER;

struct Rules {
    strict: Vec<(&'static str, Regex)>,
    token: Vec<(&'static str, Regex)>,
    generic_rx: Regex,
    fixtures: Regex,
    sealed: Regex,
    kebab: Regex,
    dotted: Regex,
}

fn rules() -> &'static Rules {
    static RULES: StdOnceLock<Rules> = StdOnceLock::new();
    RULES.get_or_init(|| {
        let make = |kind: &str, pat: &str| -> (&'static str, Regex) {
            let kind: &'static str = match kind {
                "private-key" => "private-key",
                "age-key" => "age-key",
                "github-token" => "github-token",
                "aws-key" => "aws-key",
                "google-api-key" => "google-api-key",
                "slack-token" => "slack-token",
                "stripe-key" => "stripe-key",
                other => panic!("unexpected rule kind {other}"),
            };
            (
                kind,
                Regex::new(pat).expect("a fixed secret-shape expression"),
            )
        };
        Rules {
            strict: vec![
                make("private-key", r"-----BEGIN ([A-Z0-9]+ )*PRIVATE KEY( BLOCK)?-----"),
                // X25519, and the post-quantum form that age makes by default from 1.4
                make("age-key", r"AGE-SECRET-KEY-(PQ-)?1[0-9A-Z]{50,}"),
                make(
                    "github-token",
                    r"(gh[pousr]_[A-Za-z0-9]{36,}|github_pat_[A-Za-z0-9_]{50,})",
                ),
            ],
            token: vec![
                make("aws-key", r"(AKIA|ASIA)[0-9A-Z]{16}"),
                make("google-api-key", r"AIza[0-9A-Za-z_-]{35}"),
                make("slack-token", r"xox[abprs]-[0-9A-Za-z-]{10,}"),
                make("stripe-key", r"(sk|rk)_live_[0-9A-Za-z]{20,}"),
            ],
            generic_rx: Regex::new(
                r"(?i)(password|passwd|secret|api_?key|token)[[:space:]]*[:=][[:space:]]*[^A-Za-z0-9$<{(+/_.[:space:]-]?[A-Za-z0-9+/_.\-]{20,}",
            )
            .expect("a fixed generic expression"),
            fixtures: Regex::new(r"(^|/)(testdata|fixtures)/").expect("a fixed expression"),
            sealed: Regex::new(r"^ag[A-Za-z0-9+/=]{100,}$").expect("a fixed expression"),
            kebab: Regex::new(r"^[a-z][a-z0-9]*(-[a-z0-9]+){2,}$").expect("a fixed expression"),
            dotted: Regex::new(r"^[a-z_][a-z0-9_]*(\.[a-z_][a-z0-9_]*)+[,;)]*$")
                .expect("a fixed expression"),
        }
    })
}

fn is_fixture_path(path: &str) -> bool {
    rules().fixtures.is_match(path)
}

/// Replace every matched span in `line` with the mask. Spans are merged so
/// overlapping matches collapse into one mask.
fn masked_excerpt(line: &str, spans: &[(usize, usize)]) -> String {
    let mut merged: Vec<(usize, usize)> = Vec::new();
    let mut sorted: Vec<(usize, usize)> = spans.to_vec();
    sorted.sort_unstable();
    for (start, end) in sorted {
        match merged.last_mut() {
            Some(last) if start <= last.1 => last.1 = last.1.max(end),
            _ => merged.push((start, end)),
        }
    }
    let mut out = String::new();
    let mut cursor = 0;
    for (start, end) in merged {
        if start > line.len() || end > line.len() {
            continue;
        }
        if !line.is_char_boundary(start) || !line.is_char_boundary(end) {
            continue;
        }
        out.push_str(&line[cursor..start]);
        out.push_str(MASK);
        cursor = end;
    }
    out.push_str(&line[cursor.min(line.len())..]);
    let trimmed = out.trim();
    if trimmed.chars().count() > 160 {
        trimmed.chars().take(160).collect()
    } else {
        trimmed.to_string()
    }
}

fn allow_matches(allow: &[AllowEntry], path: &str, kind: &str) -> bool {
    allow
        .iter()
        .any(|e| e.commit.is_none() && (e.kind == "*" || e.kind == kind) && e.glob.matches(path))
}

fn secret_file_name(path: &str) -> bool {
    let base = path.rsplit('/').next().unwrap_or(path);
    if base == ".env.example"
        || base == ".env.sample"
        || base == ".env.template"
        || base == ".env.dist"
    {
        return false;
    }
    if base == ".env"
        || base == "id_rsa"
        || base == "id_dsa"
        || base == "id_ecdsa"
        || base == "id_ed25519"
    {
        return true;
    }
    base.ends_with(".p12") || base.ends_with(".pfx") || base.ends_with(".kdbx")
}

fn is_secrets_yaml_name(path: &str) -> bool {
    let base = path.rsplit('/').next().unwrap_or(path);
    let lower = base.to_ascii_lowercase();
    let stem_ok = lower.starts_with("secrets") || lower.starts_with("secret");
    // guard pattern was `/(secrets?[^/]*|secrets?/[^/]*)\.ya?ml$`; here the
    // brief asks for `secrets*.yml|yaml` or under `secrets/`.
    let under_secrets_dir = path
        .split('/')
        .any(|seg| seg == "secrets" || seg == "secret");
    if under_secrets_dir && (lower.ends_with(".yml") || lower.ends_with(".yaml")) {
        return true;
    }
    stem_ok && (lower.ends_with(".yml") || lower.ends_with(".yaml"))
}

fn yaml_is_encrypted(data: &[u8]) -> bool {
    let text = String::from_utf8_lossy(data);
    if text.contains("ENC[") {
        return true;
    }
    // Non-Secret Kubernetes kinds carry no value. A plain `kind: Secret` does.
    for raw in text.lines() {
        let line = raw.trim();
        if let Some(rest) = line.strip_prefix("kind:") {
            let kind = rest.trim();
            if kind == "Secret" {
                continue;
            }
            if kind == "SealedSecret"
                || kind == "ExternalSecret"
                || kind == "ClusterExternalSecret"
                || kind == "SecretStore"
                || kind == "ClusterSecretStore"
                || kind == "ksops"
                || kind == "KSOPS"
                || kind == "Application"
            {
                return true;
            }
        }
        if line.starts_with("sops:") || line.starts_with("encryptedData:") {
            return true;
        }
        if line.contains("sops:") && line.trim_start().starts_with("sops:") {
            return true;
        }
    }
    false
}

/// The findings of one line at `path`. `inline_ok`: this line or the one before carries the
/// inline waiver. `allow` entries are consulted for token/generic classes only, never for strict.
fn scan_line(
    path: &str,
    line_no: usize,
    line: &str,
    inline_ok: bool,
    allow: &[AllowEntry],
) -> Vec<CheckFinding> {
    let r = rules();
    let fixture = is_fixture_path(path);
    let mut out: Vec<CheckFinding> = Vec::new();
    let line = line.trim_end_matches('\r');
    if line.is_empty() {
        return out;
    }
    // strict
    if !inline_ok {
        let mut spans: Vec<(usize, usize)> = Vec::new();
        let mut hit_kinds: Vec<&'static str> = Vec::new();
        for (kind, rx) in &r.strict {
            let mut found = false;
            for m in rx.find_iter(line) {
                spans.push((m.start(), m.end()));
                found = true;
            }
            if found {
                hit_kinds.push(kind);
            }
        }
        if !hit_kinds.is_empty() {
            let excerpt = masked_excerpt(line, &spans);
            for kind in hit_kinds {
                out.push(CheckFinding {
                    path: path.to_string(),
                    line: line_no,
                    part: Part::Secrets,
                    kind: kind.to_string(),
                    excerpt: excerpt.clone(),
                });
            }
        }
    }
    // token
    if !inline_ok && !fixture {
        // fixture paths do not waive token class in the brief; only
        // .leak-allow and the inline marker do. (Fixture skipping is
        // specified for generic only.)
        let mut spans: Vec<(usize, usize)> = Vec::new();
        let mut hit_kinds: Vec<&'static str> = Vec::new();
        for (kind, rx) in &r.token {
            if allow_matches(allow, path, kind) {
                continue;
            }
            let mut found = false;
            for m in rx.find_iter(line) {
                spans.push((m.start(), m.end()));
                found = true;
            }
            if found {
                hit_kinds.push(kind);
            }
        }
        if !hit_kinds.is_empty() {
            let excerpt = masked_excerpt(line, &spans);
            for kind in hit_kinds {
                out.push(CheckFinding {
                    path: path.to_string(),
                    line: line_no,
                    part: Part::Secrets,
                    kind: kind.to_string(),
                    excerpt: excerpt.clone(),
                });
            }
        }
    } else if !inline_ok && fixture {
        // token rules still apply under fixtures (only generic is skipped)
        let mut spans: Vec<(usize, usize)> = Vec::new();
        let mut hit_kinds: Vec<&'static str> = Vec::new();
        for (kind, rx) in &r.token {
            if allow_matches(allow, path, kind) {
                continue;
            }
            let mut found = false;
            for m in rx.find_iter(line) {
                spans.push((m.start(), m.end()));
                found = true;
            }
            if found {
                hit_kinds.push(kind);
            }
        }
        if !hit_kinds.is_empty() {
            let excerpt = masked_excerpt(line, &spans);
            for kind in hit_kinds {
                out.push(CheckFinding {
                    path: path.to_string(),
                    line: line_no,
                    part: Part::Secrets,
                    kind: kind.to_string(),
                    excerpt: excerpt.clone(),
                });
            }
        }
    }
    // generic
    if !inline_ok
        && !fixture
        && !allow_matches(allow, path, "generic-secret")
        && line.chars().count() <= 500
    {
        if let Some(m) = r.generic_rx.find(line) {
            let matched = m.as_str();
            // value = text after the first ':' or '=' inside the match
            let sep = matched.find([':', '=']).unwrap_or(0);
            let mut value = matched[sep + 1..].trim();
            // strip one leading punctuation character, like the guard
            if !value.is_empty() {
                let first = value.chars().next().expect("a value");
                if matches!(first, '"' | '\'' | '`') {
                    value = &value[first.len_utf8()..];
                }
            }
            // trim a trailing quote/comma/semicolon for the shape checks
            let val_trim = value.trim_matches(|c| c == '"' || c == '\'' || c == ',' || c == ';');
            let distinct: HashSet<char> = val_trim.chars().collect();
            let has_digit = val_trim.chars().any(|c| c.is_ascii_digit());
            let placeholder = val_trim.contains("${");
            // the forge's hooks judge the shapes on the line in lower case
            let lower = val_trim.to_ascii_lowercase();
            if val_trim.chars().count() >= 20
                && distinct.len() >= 10
                && has_digit
                && !placeholder
                && !r.sealed.is_match(&lower)
                && !r.kebab.is_match(&lower)
                && !r.dotted.is_match(&lower)
            {
                let excerpt = masked_excerpt(line, &[(m.start(), m.end())]);
                out.push(CheckFinding {
                    path: path.to_string(),
                    line: line_no,
                    part: Part::Secrets,
                    kind: "generic-secret".to_string(),
                    excerpt,
                });
            }
        }
    }
    out
}

/// Scan one text (a file's content) at `path`.
fn scan_text(path: &str, text: &str, allow: &[AllowEntry]) -> Vec<CheckFinding> {
    let mut out = Vec::new();
    let mut prev_had_marker = false;
    for (index, line) in text.split('\n').enumerate() {
        let marker = line.contains(INLINE_MARKER);
        let inline_ok = marker || prev_had_marker;
        out.extend(scan_line(path, index + 1, line, inline_ok, allow));
        prev_had_marker = marker;
    }
    out
}

/// Scan entries (path, content) pairs for generic secrets.
pub fn scan_entries(
    entries: &[Entry],
    allow: &[AllowEntry],
    exclude: &[Glob],
) -> Vec<CheckFinding> {
    let mut out: Vec<CheckFinding> = Vec::new();
    for (path, data) in entries {
        // `exclude` globs skip the entry entirely, like leakscan ignores.
        if exclude.iter().any(|g| {
            g.matches(path) || path.starts_with(&format!("{}/", g.raw().trim_end_matches('/')))
        }) {
            continue;
        }
        // file-name rules (line 0)
        if secret_file_name(path) && !allow_matches(allow, path, "secret-file-name") {
            out.push(CheckFinding {
                path: path.clone(),
                line: 0,
                part: Part::Secrets,
                kind: "secret-file-name".to_string(),
                excerpt: "***".to_string(),
            });
        }
        if is_secrets_yaml_name(path) && !yaml_is_encrypted(data) {
            // waived by .leak-allow for that path and kind
            if !allow_matches(allow, path, "unencrypted-secrets-yaml") {
                out.push(CheckFinding {
                    path: path.clone(),
                    line: 0,
                    part: Part::Secrets,
                    kind: "unencrypted-secrets-yaml".to_string(),
                    excerpt: "***".to_string(),
                });
            }
        }
        let text = if is_binary(data) {
            readable(data).collect::<Vec<_>>().join("\n")
        } else {
            String::from_utf8_lossy(data).into_owned()
        };
        out.extend(scan_text(path, &text, allow));
    }
    out.sort();
    out.dedup();
    out
}

/// The secrets of one item of a history walk.
pub fn history_hits(item: &Item<'_>, allow: &[AllowEntry]) -> Vec<CheckFinding> {
    match item.what {
        What::Path => {
            let named = !item.meta
                && secret_file_name(item.path)
                && !allow_matches(allow, item.path, "secret-file-name");
            if !named {
                return Vec::new();
            }
            vec![CheckFinding {
                path: item.path.to_string(),
                line: 0,
                part: Part::Secrets,
                kind: "secret-file-name".to_string(),
                excerpt: "***".to_string(),
            }]
        }
        What::Line {
            number,
            text,
            previous,
        } => {
            let inline_ok = text.contains(INLINE_MARKER) || previous.contains(INLINE_MARKER);
            scan_line(item.path, number, text, inline_ok, allow)
        }
    }
}

/// Whether `kind` is one the secret rules can report.
pub fn is_secret_kind(kind: &str) -> bool {
    let r = rules();
    r.strict.iter().chain(&r.token).any(|(k, _)| *k == kind)
        || [
            "generic-secret",
            "secret-file-name",
            "unencrypted-secrets-yaml",
        ]
        .contains(&kind)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(path: &str, text: &str) -> Entry {
        (path.to_string(), text.as_bytes().to_vec())
    }

    fn kinds(findings: &[CheckFinding]) -> Vec<&str> {
        findings.iter().map(|f| f.kind.as_str()).collect()
    }

    #[test]
    fn strict_rules_match_and_mask() {
        let pem = format!("{}BEGIN {}PRIVATE KEY{}", "-----", "RSA ", "-----");
        let f = scan_entries(&[entry("a.txt", &format!("key = {pem}\n"))], &[], &[]);
        assert!(kinds(&f).contains(&"private-key"), "{f:?}");
        assert!(
            f.iter().all(|x| !x.excerpt.contains("PRIVATE KEY")),
            "{f:?}"
        );
        assert!(f.iter().all(|x| x.excerpt.contains(MASK)), "{f:?}");
    }
}
