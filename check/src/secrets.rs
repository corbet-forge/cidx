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
use leakscan::rules::{AllowEntry, ConfigError, Res};
use leakscan::scan::{is_binary, MASK};
use leakscan::source::Entry;
use regex::Regex;

use crate::{CheckFinding, Part};

const INLINE_MARKER: &str = "push-guard: allow";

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
        .any(|e| (e.kind == "*" || e.kind == kind) && e.glob.matches(path))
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

/// Scan one text (a file's content) at `path`. `allow` entries are consulted
/// for token/generic/file-name classes only, never for strict.
fn scan_text(path: &str, text: &str, allow: &[AllowEntry]) -> Vec<CheckFinding> {
    let r = rules();
    let fixture = is_fixture_path(path);
    let mut out: Vec<CheckFinding> = Vec::new();
    let mut prev_had_marker = false;
    for (index, raw) in text.split('\n').enumerate() {
        let line_no = index + 1;
        let line = raw.trim_end_matches('\r');
        let inline_ok = line.contains(INLINE_MARKER) || prev_had_marker;
        prev_had_marker = line.contains(INLINE_MARKER);
        if line.is_empty() {
            continue;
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
                let val_trim =
                    value.trim_matches(|c| c == '"' || c == '\'' || c == ',' || c == ';');
                let distinct: HashSet<char> = val_trim.chars().collect();
                let has_digit = val_trim.chars().any(|c| c.is_ascii_digit());
                let placeholder = val_trim.contains("${");
                if val_trim.chars().count() >= 20
                    && distinct.len() >= 10
                    && has_digit
                    && !placeholder
                    && !r.sealed.is_match(val_trim)
                    && !r.kebab.is_match(val_trim)
                    && !r.dotted.is_match(val_trim)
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
        if is_binary(data) {
            continue;
        }
        let text = String::from_utf8_lossy(data).into_owned();
        out.extend(scan_text(path, &text, allow));
    }
    out.sort();
    out.dedup();
    out
}

/// Mask a commit-message or added-line text for history findings: reuse the
/// same line scanner but against a synthetic path.
fn scan_history_lines(path: &str, lines: &[String], allow: &[AllowEntry]) -> Vec<CheckFinding> {
    // Join with newlines so the previous-line marker logic works, then scan.
    let text = lines.join("\n");
    scan_text(path, &text, allow)
}

/// Scan every added line and commit message reachable from `rev`.
pub fn scan_history(repo: &str, rev: &str, allow: &[AllowEntry]) -> Res<Vec<CheckFinding>> {
    use leakscan::source::git;

    let format = "--format=%x01%H%x00%B%x02";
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
    let text = String::from_utf8_lossy(&proc.stdout).into_owned();
    let mut out: Vec<CheckFinding> = Vec::new();
    let mut seen: HashSet<(String, usize, String)> = HashSet::new();

    fn push_all(
        out: &mut Vec<CheckFinding>,
        seen: &mut HashSet<(String, usize, String)>,
        fs: Vec<CheckFinding>,
    ) {
        for f in fs {
            let key = (f.path.clone(), f.line, f.kind.clone());
            if seen.insert(key) {
                out.push(f);
            }
        }
    }

    for chunk in text.split('\u{1}').filter(|c| !c.is_empty()) {
        let (head, rest) = chunk.split_once('\u{2}').unwrap_or((chunk, ""));
        let (_sha, message) = head.split_once('\0').unwrap_or((head, ""));
        // commit message lines
        let msg_lines: Vec<String> = message
            .trim_end_matches('\n')
            .lines()
            .map(str::to_string)
            .collect();
        push_all(
            &mut out,
            &mut seen,
            scan_history_lines("<message>", &msg_lines, allow),
        );

        let empty_allow: &[AllowEntry] = &[];
        let _ = empty_allow;
        let mut path: Option<String> = None;
        let mut newline: usize = 0;
        let mut in_hunk = false;
        let mut prev_added: Vec<(String, usize)> = Vec::new(); // (text, line number)
        let flush = |prev: &mut Vec<(String, usize)>,
                     path: &Option<String>,
                     out: &mut Vec<CheckFinding>,
                     seen: &mut HashSet<(String, usize, String)>| {
            if let (Some(p), true) = (path, !prev.is_empty()) {
                let lines: Vec<String> = prev.iter().map(|(t, _)| t.clone()).collect();
                // scan with the real line numbers: scan line by line via a
                // joined text, then remap. Simpler: scan each added run as a
                // block and offset line numbers.
                let base = prev[0].1;
                let mut fs = scan_text(p, &lines.join("\n"), allow);
                for f in &mut fs {
                    f.line = base + f.line - 1;
                }
                push_all(out, seen, fs);
                prev.clear();
            }
        };
        for raw in rest.split('\n') {
            if raw.starts_with("diff --git ") {
                flush(&mut prev_added, &path, &mut out, &mut seen);
                path = None;
                in_hunk = false;
            } else if !in_hunk && raw.starts_with("+++ ") {
                flush(&mut prev_added, &path, &mut out, &mut seen);
                let target = &raw[4..];
                path = if target == "/dev/null" {
                    None
                } else {
                    Some(target.strip_prefix("b/").unwrap_or(target).to_string())
                };
                // file-name rules for the added file
                if let Some(p) = &path {
                    if secret_file_name(p) && !allow_matches(allow, p, "secret-file-name") {
                        push_all(
                            &mut out,
                            &mut seen,
                            vec![CheckFinding {
                                path: p.clone(),
                                line: 0,
                                part: Part::Secrets,
                                kind: "secret-file-name".to_string(),
                                excerpt: "***".to_string(),
                            }],
                        );
                    }
                }
            } else if raw.starts_with("@@") {
                flush(&mut prev_added, &path, &mut out, &mut seen);
                if let Some(start) = hunk_start(raw) {
                    newline = start;
                    in_hunk = true;
                }
            } else if in_hunk && raw.starts_with('+') {
                if let Some(_p) = &path {
                    prev_added.push((raw[1..].to_string(), newline));
                    newline += 1;
                }
            } else if in_hunk && !raw.starts_with('\\') {
                // a context/deleted line breaks the previous-line chain only
                // if it is not an added line; flush so line numbers stay right
                flush(&mut prev_added, &path, &mut out, &mut seen);
            }
        }
        flush(&mut prev_added, &path, &mut out, &mut seen);
    }
    out.sort();
    out.dedup();
    Ok(out)
}

fn hunk_start(raw: &str) -> Option<usize> {
    static HUNK: StdOnceLock<Regex> = StdOnceLock::new();
    let re = HUNK.get_or_init(|| {
        Regex::new(r"^@@ -\d+(?:,\d+)? \+(\d+)(?:,\d+)? @@").expect("the hunk pattern is valid")
    });
    re.captures(raw)?.get(1)?.as_str().parse().ok()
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
