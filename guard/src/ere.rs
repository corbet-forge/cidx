// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! The guards' patterns are POSIX extended regular expressions (what `grep -E` and `awk`
//! read). This turns one into the dialect of the `regex` crate: bracket expressions are
//! rebuilt (a `[` or a `\` inside one is a plain character there), an interval that is not
//! one is a plain brace, and `\x` means the character x.

use regex::Regex;

pub fn compile(ere: &str) -> Result<Regex, String> {
    Regex::new(&translate(ere)?).map_err(|e| {
        format!(
            "bad regular expression: {}",
            e.to_string().lines().last().unwrap_or("")
        )
    })
}

/// The same, case-insensitive (`grep -iE`).
pub fn compile_nocase(ere: &str) -> Result<Regex, String> {
    Regex::new(&format!("(?i){}", translate(ere)?)).map_err(|e| {
        format!(
            "bad regular expression: {}",
            e.to_string().lines().last().unwrap_or("")
        )
    })
}

/// grep and awk give a backslash before a letter, a digit, `<` or `>` a meaning of their own (`\s`, `\w`, `\b`,
/// `\<`, `\>`, `\1`, ...). Translating such an escape to the plain character would make a pattern that compiles
/// and never fires, so it is an error that the caller turns into a rejection.
fn check_escape(c: char) -> Result<(), String> {
    if c.is_ascii_alphanumeric() || c == '<' || c == '>' {
        return Err(format!(
            "the escape \\{c} is not supported in a guard pattern (write the character class out)"
        ));
    }
    Ok(())
}

fn class_char(out: &mut String, c: char) {
    if matches!(c, '\\' | '[' | ']' | '^' | '-' | '&' | '~') {
        out.push('\\');
    }
    out.push(c);
}

fn is_interval(chars: &[char], at: usize) -> Option<usize> {
    // `{n}`, `{n,}` or `{n,m}` starting at chars[at] == '{': the index of the closing brace
    let mut j = at + 1;
    let digits = |j: &mut usize| {
        let s = *j;
        while *j < chars.len() && chars[*j].is_ascii_digit() {
            *j += 1;
        }
        *j > s
    };
    if !digits(&mut j) {
        return None;
    }
    if j < chars.len() && chars[j] == ',' {
        j += 1;
        digits(&mut j);
    }
    (j < chars.len() && chars[j] == '}').then_some(j)
}

pub fn translate(ere: &str) -> Result<String, String> {
    let chars: Vec<char> = ere.chars().collect();
    let n = chars.len();
    let mut out = String::new();
    let mut i = 0;
    while i < n {
        let c = chars[i];
        i += 1;
        match c {
            '\\' => {
                if i < n {
                    let next = chars[i];
                    i += 1;
                    check_escape(next)?;
                    out.push_str(&regex::escape(&next.to_string()));
                } else {
                    out.push_str("\\\\");
                }
            }
            '[' => {
                // a bracket expression: ^ negates, a first ] is a plain character
                let mut j = i;
                let mut negate = false;
                if j < n && chars[j] == '^' {
                    negate = true;
                    j += 1;
                }
                let body_start = j;
                let mut body = String::new();
                let mut first = true;
                let mut closed = false;
                while j < n {
                    let b = chars[j];
                    if b == ']' && !first {
                        closed = true;
                        break;
                    }
                    first = false;
                    if b == '[' && j + 1 < n && matches!(chars[j + 1], ':' | '.' | '=') {
                        let kind = chars[j + 1];
                        let mut k = j + 2;
                        while k + 1 < n && !(chars[k] == kind && chars[k + 1] == ']') {
                            k += 1;
                        }
                        if k + 1 < n && kind == ':' {
                            let name: String = chars[j + 2..k].iter().collect();
                            body.push_str(&format!("[:{name}:]"));
                            j = k + 2;
                            continue;
                        }
                    }
                    if b == '\\' && j + 1 < n {
                        check_escape(chars[j + 1])?;
                        class_char(&mut body, chars[j + 1]);
                        j += 2;
                        continue;
                    }
                    if b == '-' && j > body_start && j + 1 < n && chars[j + 1] != ']' {
                        body.push('-');
                    } else {
                        class_char(&mut body, b);
                    }
                    j += 1;
                }
                if closed {
                    out.push('[');
                    if negate {
                        out.push('^');
                    }
                    out.push_str(&body);
                    out.push(']');
                    i = j + 1;
                } else {
                    out.push_str("\\[");
                }
            }
            '{' => match is_interval(&chars, i - 1) {
                Some(end) => {
                    out.extend(&chars[i - 1..=end]);
                    i = end + 1;
                }
                None => out.push_str("\\{"),
            },
            '}' => out.push_str("\\}"),
            c => out.push(c),
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn brackets_keep_their_posix_meaning() {
        let re = compile("[^a-z0-9$<{(+/_.[:space:]-]?[a-z0-9+/_.-]{4,}").unwrap();
        assert!(re.is_match("\"abcd1"));
        assert!(re.is_match("abcd"));
        let re = compile("[][]x").unwrap();
        assert!(re.is_match("]x") && re.is_match("[x"));
        let re = compile(r"/(\.env(\.[^/]*)?|[^/]*\.(p12|pfx))$").unwrap();
        assert!(re.is_match("/a/.env.prod") && re.is_match("/x.p12") && !re.is_match("/a/env"));
    }

    #[test]
    fn an_escape_with_a_meaning_of_its_own_is_an_error() {
        for bad in [
            r"a\sb", r"\w+", r"\bword", r"\<x", r"x\>", r"(a)\1", r"[\s]", r"\S", r"\d", r"\B",
            r"\y",
        ] {
            let e = compile(bad).expect_err(bad);
            assert!(e.contains("not supported"), "{bad}: {e}");
            assert!(compile_nocase(bad).is_err(), "{bad}");
        }
        // an escaped punctuation character is still the character
        assert!(compile(r"a\.b\/c\+\[").unwrap().is_match("a.b/c+["));
    }

    #[test]
    fn a_brace_that_is_no_interval_is_plain() {
        assert!(compile("a{b").unwrap().is_match("a{b"));
        assert!(compile("a{2}").unwrap().is_match("aa"));
    }
}
