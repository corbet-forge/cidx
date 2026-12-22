// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! The policy data of the guards lives in `patterns.sh`: plain `name='value'` assignments that
//! the old hooks sourced with `.`. This reads exactly that dialect (single-quoted,
//! double-quoted without expansion, or a bare word, a trailing `# comment`) and refuses
//! anything else: a file that a shell would run as code is a fault, never data.

use std::collections::HashMap;

#[derive(Debug, Default, Clone)]
pub struct Vars(HashMap<String, String>);

impl Vars {
    pub fn get(&self, name: &str) -> Option<&str> {
        self.0.get(name).map(String::as_str)
    }

    /// `[ -n "${name:-}" ]`
    pub fn non_empty(&self, name: &str) -> Option<&str> {
        self.get(name).filter(|v| !v.is_empty())
    }
}

pub fn parse(text: &str) -> Result<Vars, String> {
    let chars: Vec<char> = text.chars().collect();
    let mut vars = HashMap::new();
    let mut i = 0;
    let n = chars.len();
    while i < n {
        let c = chars[i];
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if c == '#' {
            while i < n && chars[i] != '\n' {
                i += 1;
            }
            continue;
        }
        let start = i;
        while i < n && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
            i += 1;
        }
        let name: String = chars[start..i].iter().collect();
        if name.is_empty()
            || name.starts_with(|c: char| c.is_ascii_digit())
            || i >= n
            || chars[i] != '='
        {
            return Err(format!(
                "unexpected text near {:?}",
                chars[start..n.min(start + 20)].iter().collect::<String>()
            ));
        }
        i += 1;
        let mut value = String::new();
        while i < n && !chars[i].is_whitespace() {
            match chars[i] {
                '\'' => {
                    i += 1;
                    while i < n && chars[i] != '\'' {
                        value.push(chars[i]);
                        i += 1;
                    }
                    if i >= n {
                        return Err(format!("unterminated quote in {name}"));
                    }
                    i += 1;
                }
                '"' => {
                    i += 1;
                    loop {
                        if i >= n {
                            return Err(format!("unterminated quote in {name}"));
                        }
                        match chars[i] {
                            '"' => {
                                i += 1;
                                break;
                            }
                            '\\' if i + 1 < n && matches!(chars[i + 1], '"' | '\\' | '$' | '`') => {
                                value.push(chars[i + 1]);
                                i += 2;
                            }
                            '\\' if i + 1 < n && chars[i + 1] == '\n' => i += 2,
                            '$' | '`' => return Err(format!("an expansion in {name} is not data")),
                            c => {
                                value.push(c);
                                i += 1;
                            }
                        }
                    }
                }
                '$' | '`' | '\\' | ';' | '&' | '|' | '<' | '>' | '(' | ')' => {
                    return Err(format!("{name} is not plain data"));
                }
                c => {
                    value.push(c);
                    i += 1;
                }
            }
        }
        // after the value: blanks, then the end of the line or a comment
        while i < n && (chars[i] == ' ' || chars[i] == '\t') {
            i += 1;
        }
        if i < n && chars[i] != '\n' && chars[i] != '#' {
            return Err(format!("unexpected text after {name}"));
        }
        vars.insert(name, value);
    }
    Ok(Vars(vars))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_three_forms_and_comments() {
        let v = parse("# c\na='x y'  # note\nb=\"p\\\"q\"\nc=bare\nd='multi\nline'\n").unwrap();
        assert_eq!(v.get("a"), Some("x y"));
        assert_eq!(v.get("b"), Some("p\"q"));
        assert_eq!(v.get("c"), Some("bare"));
        assert_eq!(v.get("d"), Some("multi\nline"));
        assert_eq!(v.non_empty("zz"), None);
    }

    #[test]
    fn refuses_code() {
        assert!(parse("#!/bin/sh\nexit 3\n").is_err());
        assert!(parse("a=$(id)\n").is_err());
        assert!(parse("a=\"$x\"\n").is_err());
        assert!(parse("a='x\n").is_err());
        assert!(parse("a='x' b='y'\n").is_err());
    }
}
