// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! A small, strict TOML reader for the two shapes the licence checker needs.
//!
//! It is not a general TOML implementation. It understands comments outside
//! quotes, double-quoted strings with escapes, literal single-quoted strings,
//! integers, booleans, string-or-array-of-strings values (single- or
//! multi-line arrays), table headers (`[section]`) and array-of-tables
//! headers (`[[annotations]]`). Anything else is rejected with
//! [`ConfigError`] so a malformed configuration fails closed instead of being
//! silently mis-read.

use leakscan::rules::{ConfigError, Res};

/// One `[[annotations]]` entry of a REUSE.toml.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Annotation {
    pub paths: Vec<String>,
    pub precedence: String,
    pub identifiers: Vec<String>,
    pub copyrights: Vec<String>,
}

/// The subset of REUSE.toml the checker understands.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReuseConfig {
    pub annotations: Vec<Annotation>,
}

/// The subset of Cargo.toml the checker understands.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CargoLicence {
    /// `[package]` `license = "..."`
    pub package_license: Option<String>,
    /// `[package]` `license.workspace = true`
    pub package_license_workspace: bool,
    /// `[package]` `license-file = "..."`
    pub package_license_file: Option<String>,
    /// `[workspace.package]` `license = "..."`
    pub workspace_package_license: Option<String>,
}

fn err(origin: &str, line: usize, what: &str) -> ConfigError {
    ConfigError(format!("{origin}:{line}: {what}"))
}

/// Strip a `#` comment that starts outside any quoted string.
fn strip_comment(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    let mut in_double = false;
    let mut in_single = false;
    while let Some(c) = chars.next() {
        if in_double {
            out.push(c);
            if c == '\\' {
                if let Some(n) = chars.next() {
                    out.push(n);
                }
            } else if c == '"' {
                in_double = false;
            }
        } else if in_single {
            out.push(c);
            if c == '\'' {
                in_single = false;
            }
        } else if c == '#' {
            break;
        } else {
            out.push(c);
            if c == '"' {
                in_double = true;
            } else if c == '\'' {
                in_single = true;
            }
        }
    }
    out
}

/// Parse a quoted string starting at byte `start` of `s`.
/// Returns the decoded value and the byte index just past the closing quote.
fn parse_quoted(s: &str, start: usize, origin: &str, line: usize) -> Res<(String, usize)> {
    let bytes = s.as_bytes();
    let quote = bytes[start];
    if quote == b'\'' {
        let mut i = start + 1;
        while i < bytes.len() {
            if bytes[i] == b'\'' {
                return Ok((s[start + 1..i].to_string(), i + 1));
            }
            i += 1;
        }
        return Err(err(origin, line, "unterminated literal string"));
    }
    if quote != b'"' {
        return Err(err(origin, line, "expected a quoted string"));
    }
    let mut out = String::new();
    let mut i = start + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => return Ok((out, i + 1)),
            b'\\' => {
                i += 1;
                if i >= bytes.len() {
                    break;
                }
                match bytes[i] {
                    b'n' => out.push('\n'),
                    b't' => out.push('\t'),
                    b'r' => out.push('\r'),
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'u' | b'U' => {
                        let n = if bytes[i] == b'u' { 4 } else { 8 };
                        i += 1;
                        if i + n > bytes.len() {
                            return Err(err(origin, line, "bad unicode escape"));
                        }
                        let hex = &s[i..i + n];
                        let code = u32::from_str_radix(hex, 16)
                            .map_err(|_| err(origin, line, "bad unicode escape"))?;
                        let ch = char::from_u32(code)
                            .ok_or_else(|| err(origin, line, "bad unicode escape"))?;
                        out.push(ch);
                        i += n - 1;
                    }
                    other => {
                        out.push('\\');
                        out.push(other as char);
                    }
                }
                i += 1;
            }
            _ => {
                // copy one UTF-8 character
                let ch_len = utf8_len(bytes[i]);
                let end = (i + ch_len).min(bytes.len());
                out.push_str(&s[i..end]);
                i = end;
            }
        }
    }
    Err(err(origin, line, "unterminated string"))
}

fn utf8_len(first: u8) -> usize {
    if first < 0x80 {
        1
    } else if first >= 0xF0 {
        4
    } else if first >= 0xE0 {
        3
    } else if first >= 0xC0 {
        2
    } else {
        1
    }
}

/// Does `text` end mid-quote or inside an unclosed array? Used to decide
/// whether a logical line continues on the next physical line.
fn is_incomplete(text: &str) -> bool {
    let mut in_double = false;
    let mut in_single = false;
    let mut depth: i32 = 0;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if in_double {
            if c == '\\' {
                let _ = chars.next();
            } else if c == '"' {
                in_double = false;
            }
        } else if in_single {
            if c == '\'' {
                in_single = false;
            }
        } else {
            match c {
                '"' => in_double = true,
                '\'' => in_single = true,
                '[' => depth += 1,
                ']' => depth -= 1,
                '#' => break,
                _ => {}
            }
        }
    }
    in_double || in_single || depth > 0
}

/// Read one value: returns (strings, next_byte). `strings` has one entry for a
/// scalar string, many for an array of strings, and is empty for a non-string
/// scalar (integers and booleans are consumed but not returned here).
fn read_value(
    s: &str,
    at: usize,
    origin: &str,
    line: usize,
    first_line: &str,
) -> Res<(Vec<String>, usize, bool)> {
    let bytes = s.as_bytes();
    let mut i = at;
    while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t') {
        i += 1;
    }
    if i >= bytes.len() {
        return Err(err(origin, line, "missing value"));
    }
    match bytes[i] {
        b'"' | b'\'' => {
            let (v, next) = parse_quoted(s, i, origin, line)?;
            Ok((vec![v], next, true))
        }
        b'[' => {
            let mut out: Vec<String> = Vec::new();
            i += 1;
            loop {
                while i < bytes.len()
                    && (bytes[i] == b' '
                        || bytes[i] == b'\t'
                        || bytes[i] == b'\n'
                        || bytes[i] == b'\r')
                {
                    i += 1;
                }
                if i < bytes.len() && bytes[i] == b']' {
                    i += 1;
                    break;
                }
                if i >= bytes.len() {
                    return Err(err(origin, line, "unterminated array"));
                }
                if bytes[i] == b'\'' || bytes[i] == b'"' {
                    let (v, next) = parse_quoted(s, i, origin, line)?;
                    out.push(v);
                    i = next;
                } else {
                    return Err(err(
                        origin,
                        line,
                        "only arrays of strings are supported here",
                    ));
                }
                while i < bytes.len()
                    && (bytes[i] == b' '
                        || bytes[i] == b'\t'
                        || bytes[i] == b'\n'
                        || bytes[i] == b'\r')
                {
                    i += 1;
                }
                if i < bytes.len() && bytes[i] == b',' {
                    i += 1;
                } else if i < bytes.len() && bytes[i] == b']' {
                    i += 1;
                    break;
                } else {
                    return Err(err(origin, line, "expected ',' or ']' in array"));
                }
            }
            Ok((out, i, true))
        }
        _ => {
            let start = i;
            while i < bytes.len()
                && bytes[i] != b'#'
                && bytes[i] != b'\n'
                && bytes[i] != b','
                && bytes[i] != b']'
            {
                i += 1;
            }
            let raw = s[start..i].trim();
            let _ = first_line;
            if raw.is_empty() {
                return Err(err(origin, line, "missing value"));
            }
            // integers and booleans are consumed; callers that need them
            // re-read the raw text themselves.
            Ok((Vec::new(), i, false))
        }
    }
}

/// Split the document into logical lines (continued while an array or a
/// quoted string is open), keeping the first physical line number of each.
fn logical_lines(text: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    let raw_lines: Vec<&str> = text.lines().collect();
    let mut i = 0;
    while i < raw_lines.len() {
        let start_line = i + 1;
        let mut buf = raw_lines[i].to_string();
        while is_incomplete(&buf) && i + 1 < raw_lines.len() {
            i += 1;
            buf.push('\n');
            buf.push_str(raw_lines[i]);
        }
        out.push((start_line, buf));
        i += 1;
    }
    out
}

/// Split a logical `key = value` line into key and value text.
/// The key may itself be dotted (`license.workspace`).
fn split_kv(line: &str) -> Option<(&str, &str)> {
    let mut in_double = false;
    let mut in_single = false;
    let mut prev = '\0';
    for (idx, c) in line.char_indices() {
        if in_double {
            if c == '"' && prev != '\\' {
                in_double = false;
            }
        } else if in_single {
            if c == '\'' {
                in_single = false;
            }
        } else if c == '"' {
            in_double = true;
        } else if c == '\'' {
            in_single = true;
        } else if c == '=' {
            return Some((
                line[..idx].trim(),
                line[idx + 1..].trim_start_matches([' ', '\t']),
            ));
        } else if c == '#' {
            return None;
        }
        prev = c;
    }
    None
}

/// A value read from one logical line: either strings or a raw scalar.
struct ParsedValue {
    strings: Vec<String>,
    raw: String,
}

fn parse_value(line: &str, value_at: usize, origin: &str, lineno: usize) -> Res<ParsedValue> {
    let (strings, next, is_strings) = read_value(line, value_at, origin, lineno, line)?;
    let tail = strip_comment(&line[next..]);
    if !tail.trim().is_empty() {
        return Err(err(origin, lineno, "unexpected text after the value"));
    }
    let raw = line[value_at..next].trim().to_string();
    let _ = is_strings;
    Ok(ParsedValue { strings, raw })
}

/// Parse REUSE.toml text. `origin` is used in error messages.
pub fn parse_reuse(text: &str, origin: &str) -> Res<ReuseConfig> {
    let mut config = ReuseConfig::default();
    let mut section = String::new();
    let mut current: Option<Annotation> = None;
    let mut seen_version = false;

    let finish = |config: &mut ReuseConfig, current: &mut Option<Annotation>| {
        if let Some(a) = current.take() {
            if a.paths.is_empty() {
                // validated when the entry closes; keep the check in one place below
            }
            config.annotations.push(a);
        }
    };

    for (lineno, raw) in logical_lines(text) {
        let trimmed = strip_comment(&raw);
        let line = trimmed.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with("[[") {
            if !line.ends_with("]]") {
                return Err(err(origin, lineno, "malformed array-of-tables header"));
            }
            let name = line[2..line.len() - 2].trim();
            finish(&mut config, &mut current);
            if name != "annotations" {
                return Err(err(
                    origin,
                    lineno,
                    &format!("unsupported table [[{name}]]"),
                ));
            }
            section = "annotations".to_string();
            current = Some(Annotation {
                paths: Vec::new(),
                precedence: "closest".to_string(),
                identifiers: Vec::new(),
                copyrights: Vec::new(),
            });
            continue;
        }
        if line.starts_with('[') {
            if !line.ends_with(']') {
                return Err(err(origin, lineno, "malformed table header"));
            }
            finish(&mut config, &mut current);
            section = line[1..line.len() - 1].trim().to_string();
            continue;
        }
        let Some((key, _rest)) = split_kv(line) else {
            return Err(err(origin, lineno, "expected 'key = value'"));
        };
        let eq = line
            .find('=')
            .ok_or_else(|| err(origin, lineno, "expected '='"))?;
        let value = parse_value(line, eq + 1, origin, lineno)?;
        match section.as_str() {
            "" => {
                if key == "version" {
                    let v: i64 = value
                        .raw
                        .trim()
                        .parse()
                        .map_err(|_| err(origin, lineno, "unsupported REUSE.toml version"))?;
                    if v != 1 {
                        return Err(err(
                            origin,
                            lineno,
                            &format!("unsupported REUSE.toml version {v}"),
                        ));
                    }
                    seen_version = true;
                } else {
                    return Err(err(
                        origin,
                        lineno,
                        &format!("unsupported key {key} before any table"),
                    ));
                }
            }
            "annotations" => {
                let a = current.as_mut().expect("annotations section has an entry");
                match key {
                    "path" => {
                        if value.strings.is_empty() {
                            return Err(err(
                                origin,
                                lineno,
                                "path must be a string or an array of strings",
                            ));
                        }
                        a.paths = value.strings;
                    }
                    "precedence" => {
                        if value.strings.len() != 1 {
                            return Err(err(origin, lineno, "precedence must be one string"));
                        }
                        let p = value.strings[0].clone();
                        if !matches!(p.as_str(), "closest" | "aggregate" | "override") {
                            return Err(err(
                                origin,
                                lineno,
                                &format!("unsupported precedence {p}"),
                            ));
                        }
                        a.precedence = p;
                    }
                    "SPDX-License-Identifier" => {
                        if value.strings.is_empty() {
                            return Err(err(
                                origin,
                                lineno,
                                "SPDX-License-Identifier must be a string or an array of strings",
                            ));
                        }
                        a.identifiers = value.strings;
                    }
                    "SPDX-FileCopyrightText" => {
                        a.copyrights = value.strings;
                    }
                    other => {
                        return Err(err(
                            origin,
                            lineno,
                            &format!("unsupported key {other} in [[annotations]]"),
                        ));
                    }
                }
            }
            other => {
                return Err(err(
                    origin,
                    lineno,
                    &format!("unsupported table [{other}] in REUSE.toml"),
                ));
            }
        }
    }
    finish(&mut config, &mut current);
    if !seen_version {
        return Err(err(origin, 1, "missing 'version = 1'"));
    }
    for a in &config.annotations {
        if a.paths.is_empty() {
            return Err(err(origin, 1, "an [[annotations]] entry has no path"));
        }
        if a.identifiers.is_empty() {
            return Err(err(
                origin,
                1,
                "an [[annotations]] entry has no SPDX-License-Identifier",
            ));
        }
    }
    Ok(config)
}

/// Parse the licence fields of a Cargo.toml.
pub fn parse_cargo_licence(text: &str, origin: &str) -> Res<CargoLicence> {
    let mut out = CargoLicence::default();
    let mut section = String::new();
    for (lineno, raw) in logical_lines(text) {
        let trimmed = strip_comment(&raw);
        let line = trimmed.trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with("[[") {
            section = line[2..line.len().saturating_sub(2)].trim().to_string();
            continue;
        }
        if line.starts_with('[') {
            if !line.ends_with(']') {
                return Err(err(origin, lineno, "malformed table header"));
            }
            section = line[1..line.len() - 1].trim().to_string();
            continue;
        }
        let Some((key, _)) = split_kv(line) else {
            continue;
        };
        let eq = match line.find('=') {
            Some(e) => e,
            None => continue,
        };
        let value = match parse_value_lenient(line, eq + 1) {
            Some(v) => v,
            None => {
                if section == "package" || section == "workspace.package" {
                    return Err(err(origin, lineno, "malformed value"));
                }
                continue;
            }
        };
        match section.as_str() {
            "package" => match key {
                "license" => {
                    if value.strings.len() == 1 {
                        out.package_license = Some(value.strings[0].clone());
                    } else if value.raw.starts_with('{') {
                        // inline table form, handled below by key
                    }
                }
                "license.workspace" => {
                    out.package_license_workspace = value.raw.trim() == "true";
                }
                "license-file" if value.strings.len() == 1 => {
                    out.package_license_file = Some(value.strings[0].clone());
                }
                _ => {}
            },
            "workspace.package" if key == "license" && value.strings.len() == 1 => {
                out.workspace_package_license = Some(value.strings[0].clone());
            }
            _ => {}
        }
        // inline-table spellings: license = { workspace = true }
        if section == "package"
            && key == "license"
            && value.raw.contains("workspace")
            && value.raw.contains("true")
        {
            out.package_license_workspace = true;
        }
    }
    Ok(out)
}

/// Like [`parse_value`] but tolerant: returns `None` on anything unrecognised
/// instead of an error, since Cargo.toml carries far more than we read.
fn parse_value_lenient(line: &str, value_at: usize) -> Option<ParsedValue> {
    let bytes = line.as_bytes();
    let mut i = value_at;
    while i < bytes.len() && (bytes[i] == b' ' || bytes[i] == b'\t') {
        i += 1;
    }
    if i >= bytes.len() {
        return None;
    }
    match bytes[i] {
        b'"' | b'\'' => parse_quoted(line, i, "<cargo>", 1)
            .ok()
            .map(|(v, next)| ParsedValue {
                strings: vec![v],
                raw: line[..next].trim().to_string(),
            }),
        b'[' => {
            // string arrays only; anything else is not a licence value
            let end = {
                let e = line[i..].find(']')?;
                i + e
            };
            let inner = &line[i + 1..end];
            let mut parts: Vec<String> = Vec::new();
            let mut j = 0;
            let b = inner.as_bytes();
            while j < b.len() {
                while j < b.len()
                    && (b[j] == b' ' || b[j] == b'\t' || b[j] == b',' || b[j] == b'\n')
                {
                    j += 1;
                }
                if j >= b.len() {
                    break;
                }
                if b[j] == b'"' || b[j] == b'\'' {
                    match parse_quoted(inner, j, "<cargo>", 1) {
                        Ok((v, next)) => {
                            parts.push(v);
                            j = next;
                        }
                        Err(_) => return None,
                    }
                } else {
                    return None;
                }
            }
            Some(ParsedValue {
                strings: parts,
                raw: line[..=end].trim().to_string(),
            })
        }
        b'{' => {
            // inline table: capture to the matching close (best effort)
            let end = {
                let e = line[i..].rfind('}')?;
                i + e
            };
            Some(ParsedValue {
                strings: Vec::new(),
                raw: line[i..=end].trim().to_string(),
            })
        }
        _ => {
            let mut end = i;
            while end < bytes.len() && bytes[end] != b'#' && bytes[end] != b',' {
                end += 1;
            }
            let raw = line[i..end].trim().to_string();
            if raw.is_empty() {
                None
            } else {
                Some(ParsedValue {
                    strings: Vec::new(),
                    raw,
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comments_and_quoted_hashes_are_handled() {
        let text = "version = 1 # the format version\n\
                    [[annotations]]\n\
                    path = \"a#b.txt\" # a file with a hash\n\
                    SPDX-License-Identifier = \"MIT\" # done\n";
        let c = parse_reuse(text, "REUSE.toml").expect("parses");
        assert_eq!(c.annotations.len(), 1);
        assert_eq!(c.annotations[0].paths, ["a#b.txt"]);
        assert_eq!(c.annotations[0].identifiers, ["MIT"]);
        assert_eq!(c.annotations[0].precedence, "closest");
    }

    #[test]
    fn multi_line_arrays_and_literal_strings() {
        let text = concat!(
            "version = 1\n",
            "[[annotations]]\n",
            "path = [\n",
            "  'docs/**',\n",
            "  \"src/**\",\n",
            "]\n",
            "precedence = \"aggregate\"\n",
            "SPDX-License-Identifier = [\n",
            "  \"MIT\",\n",
            "  \"Apache-2.0\",\n",
            "]\n",
            "SPDX-FileCopyrightText = \"2026 Someone\"\n",
        );
        let c = parse_reuse(text, "REUSE.toml").expect("parses");
        let a = &c.annotations[0];
        assert_eq!(a.paths, ["docs/**", "src/**"]);
        assert_eq!(a.identifiers, ["MIT", "Apache-2.0"]);
        assert_eq!(a.precedence, "aggregate");
        assert_eq!(a.copyrights, ["2026 Someone"]);
    }

    #[test]
    fn escaped_strings_are_decoded() {
        let text = "version = 1\n[[annotations]]\npath = \"a\\\"b.txt\"\nSPDX-License-Identifier = \"MIT\\u0020OR Apache-2.0\"\n";
        let c = parse_reuse(text, "REUSE.toml").expect("parses");
        assert_eq!(c.annotations[0].paths, ["a\"b.txt"]);
        assert_eq!(c.annotations[0].identifiers, ["MIT OR Apache-2.0"]);
    }

    #[test]
    fn unsupported_version_is_rejected() {
        assert!(parse_reuse("version = 2\n", "REUSE.toml").is_err());
        assert!(parse_reuse(
            "[[annotations]]\npath = \"x\"\nSPDX-License-Identifier = \"MIT\"\n",
            "REUSE.toml"
        )
        .is_err());
    }

    #[test]
    fn malformed_syntax_is_rejected() {
        assert!(parse_reuse(
            "version = 1\n[[annotations]]\npath = \"unterminated\n",
            "REUSE.toml"
        )
        .is_err());
        assert!(parse_reuse("version = 1\n[[annotations]]\npath \"x\"\n", "REUSE.toml").is_err());
        assert!(parse_reuse("version = 1\n[[annotations]]\npath = \"x\"\nprecedence = \"sideways\"\nSPDX-License-Identifier = \"MIT\"\n", "REUSE.toml").is_err());
    }

    #[test]
    fn cargo_licence_forms() {
        let dotted = parse_cargo_licence(
            "[package]\nname = \"x\"\nlicense.workspace = true\n[workspace.package]\nlicense = \"MIT\"\n",
            "Cargo.toml",
        )
        .expect("parses");
        assert!(dotted.package_license_workspace);
        assert_eq!(dotted.workspace_package_license.as_deref(), Some("MIT"));

        let inline =
            parse_cargo_licence("[package]\nlicense = { workspace = true }\n", "Cargo.toml")
                .expect("parses");
        assert!(inline.package_license_workspace);

        let plain = parse_cargo_licence("[package]\nlicense = \"Apache-2.0\"\n", "Cargo.toml")
            .expect("parses");
        assert_eq!(plain.package_license.as_deref(), Some("Apache-2.0"));

        let file = parse_cargo_licence("[package]\nlicense-file = \"LICENSE.txt\"\n", "Cargo.toml")
            .expect("parses");
        assert_eq!(file.package_license_file.as_deref(), Some("LICENSE.txt"));
    }
}
