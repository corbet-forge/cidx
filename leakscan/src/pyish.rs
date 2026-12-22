// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! The few text helpers whose exact behaviour the output depends on: whitespace as the
//! reference implementation (Python) understands it, `fnmatch` globs, and `repr` of a string.

use regex::Regex;

/// Python's `str.isspace` for one character: Unicode white space plus the four information
/// separators U+001C to U+001F.
pub fn is_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

/// `str.strip()`.
pub fn strip(s: &str) -> &str {
    s.trim_matches(is_space)
}

/// `str.lstrip()`.
pub fn lstrip(s: &str) -> &str {
    s.trim_start_matches(is_space)
}

/// `str.split(None, maxsplit)`: runs of white space separate, the rest after `maxsplit`
/// splits is kept whole (its leading white space dropped, its trailing white space kept).
pub fn split_ws(s: &str, maxsplit: usize) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut rest = s;
    loop {
        rest = lstrip(rest);
        if rest.is_empty() {
            break;
        }
        if parts.len() == maxsplit {
            parts.push(rest);
            break;
        }
        match rest.find(is_space) {
            Some(end) => {
                parts.push(&rest[..end]);
                rest = &rest[end..];
            }
            None => {
                parts.push(rest);
                break;
            }
        }
    }
    parts
}

/// `repr()` of a string as a diagnostic shows it.
pub fn repr(s: &str) -> String {
    let quote = if s.contains('\'') && !s.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::new();
    out.push(quote);
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                out.push_str(&format!("\\x{:02x}", c as u32))
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

/// A shell-style glob (`*`, `?`, `[seq]`, `[!seq]`) compiled once; `*` also crosses `/`,
/// exactly like `fnmatch.fnmatchcase`.
#[derive(Debug, Clone)]
pub struct Glob {
    raw: String,
    re: Regex,
}

impl Glob {
    pub fn new(raw: &str) -> Glob {
        let re = Regex::new(&translate(raw)).unwrap_or_else(|_| {
            Regex::new("[^\\x00-\\x{10FFFF}]").expect("a never-matching class")
        });
        Glob {
            raw: raw.to_string(),
            re,
        }
    }

    pub fn raw(&self) -> &str {
        &self.raw
    }

    /// `fnmatch.fnmatchcase(path, glob)`.
    pub fn matches(&self, path: &str) -> bool {
        self.re.is_match(path)
    }
}

fn class_escape(c: char) -> String {
    if matches!(c, '\\' | '[' | ']' | '&' | '~' | '^' | '-') {
        format!("\\{c}")
    } else {
        c.to_string()
    }
}

fn translate(pat: &str) -> String {
    let p: Vec<char> = pat.chars().collect();
    let n = p.len();
    let mut i = 0;
    let mut res = String::from("(?s)^(?:");
    while i < n {
        let c = p[i];
        i += 1;
        match c {
            '*' => {
                while i < n && p[i] == '*' {
                    i += 1;
                }
                res.push_str(".*");
            }
            '?' => res.push('.'),
            '[' => {
                let mut j = i;
                if j < n && p[j] == '!' {
                    j += 1;
                }
                if j < n && p[j] == ']' {
                    j += 1;
                }
                while j < n && p[j] != ']' {
                    j += 1;
                }
                if j >= n {
                    res.push_str("\\[");
                } else {
                    let stuff = &p[i..j];
                    i = j + 1;
                    let (negate, body) = match stuff.first() {
                        Some('!') => (true, &stuff[1..]),
                        _ => (false, stuff),
                    };
                    let mut class = String::new();
                    let mut k = 0;
                    while k < body.len() {
                        if k + 2 < body.len() && body[k + 1] == '-' {
                            class.push_str(&class_escape(body[k]));
                            class.push('-');
                            class.push_str(&class_escape(body[k + 2]));
                            k += 3;
                        } else {
                            class.push_str(&class_escape(body[k]));
                            k += 1;
                        }
                    }
                    if class.is_empty() {
                        res.push_str(if negate { "." } else { "[^\\x00-\\x{10FFFF}]" });
                    } else if negate {
                        res.push_str(&format!("[^{class}]"));
                    } else {
                        res.push_str(&format!("[{class}]"));
                    }
                }
            }
            c => res.push_str(&regex::escape(&c.to_string())),
        }
    }
    res.push_str(")$");
    res
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_keeps_the_rest_whole() {
        assert_eq!(split_ws("  a  b   c d  ", 1), vec!["a", "b   c d  "]);
        assert_eq!(split_ws("a b c d", 2), vec!["a", "b", "c d"]);
        assert_eq!(split_ws("a   ", 2), vec!["a"]);
        assert_eq!(split_ws("", 1), Vec::<&str>::new());
    }

    #[test]
    fn globs_follow_fnmatch() {
        assert!(Glob::new("docs/*.md").matches("docs/a/b.md"));
        assert!(Glob::new("a?c").matches("abc"));
        assert!(!Glob::new("a?c").matches("a/"));
        assert!(Glob::new("[!x]y").matches("ay"));
        assert!(!Glob::new("[!x]y").matches("xy"));
        assert!(Glob::new("f[0-9].txt").matches("f7.txt"));
        assert!(Glob::new("a[").matches("a["));
        assert!(!Glob::new("*.md").matches("a.mdx"));
    }

    #[test]
    fn repr_quotes_like_the_reference() {
        assert_eq!(repr("Host"), "'Host'");
        assert_eq!(repr("it's"), "\"it's\"");
    }
}
