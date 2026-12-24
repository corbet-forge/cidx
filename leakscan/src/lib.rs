// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! leak-scan: find private values in a source tree, a git revision or git history.
//!
//! The tool knows nothing about any particular private value. Everything it looks for comes
//! from a pattern file that the caller supplies, so the file that lists private names can stay
//! private while the tool is public.
//!
//! Pattern file (UTF-8, one directive per line; blank lines and lines starting with `#` are
//! ignored):
//!
//! ```text
//! <kind> <regex>             a pattern; <kind> is a lowercase word such as "host" or
//!                            "address"; <regex> is a regular expression that runs to the end
//!                            of the line
//! @ignore-path <glob>        files whose path matches are never scanned
//! @allow-line <kind> <regex> a line that matches <regex> is never reported for <kind>
//!                            (licence and authorship lines)
//! ```
//!
//! A pattern file without a single pattern is an error: a scan with nothing to look for must
//! not pass.
//!
//! Allow-list (`.leak-allow` at the root of the scanned tree, or the file given with
//! `--allow`): one entry per line, `<path-glob> <kind|*> <reason>`. The reason is mandatory.
//! The allow-list is public text: name paths and kinds, never the private value itself. An
//! entry that matches no finding is reported as `stale-allow`, so the list cannot rot.
//!
//! A judged finding of a history scan is accepted by an entry of its own form:
//! `@commit <full commit id> <path> <kind> <reason>`, with the path as the finding shows it
//! (`"quoted"` when it has blanks).
//!
//! A binary file (a NUL byte in its first 8000) is read by its readable strings, each as a line: runs of 4 bytes or more
//! without control bytes and within UTF-8, in a tree and in a history. What it holds compressed, encrypted or as UTF-16
//! is not read.
//!
//! Output: `path:line: kind: excerpt`, sorted, with every matched string replaced by `***`
//! unless `--reveal` is given. Line 0 means the path itself matched.
//!
//! Exit status: 0 clean, 1 findings, 2 usage or configuration error.

pub mod cli;
pub mod history;
pub mod json;
pub mod pyish;
pub mod rules;
pub mod scan;
pub mod source;
pub mod walk;

pub use rules::{parse_allow, parse_patterns, AllowEntry, ConfigError, Pattern, Rules};
pub use scan::{scan_entries, scan_path_name, scan_text, Finding};
