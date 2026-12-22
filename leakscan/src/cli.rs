// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! The command line: the same options, defaults, output and exit statuses the tool has always
//! had (0 clean, 1 findings, 2 usage or configuration error).

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;

use clap::{ArgAction, Parser, ValueEnum};
use serde_json::{json, Map, Value};

use crate::history::scan_history;
use crate::pyish::Glob;
use crate::rules::{load_patterns, parse_allow, AllowEntry, ConfigError, Res, Rules, ALLOW_FILE};
use crate::scan::{scan_entries, Finding};
use crate::source::{
    git_tree_entries, git_tree_links, index_links, iter_directory, rev_exists, Entry,
};

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Format {
    Text,
    Json,
}

/// Find private values in a tree, a git revision or git history.
#[derive(Parser)]
#[command(
    name = "leak-scan",
    infer_long_args = true,
    disable_version_flag = true
)]
struct Cli {
    /// directory to scan
    root: Option<String>,
    /// pattern file (default: $LEAK_PATTERNS_FILE)
    #[arg(long)]
    patterns: Option<String>,
    /// a list of one expression per line, matched without regard to case
    #[arg(long, value_name = "FILE")]
    pattern_list: Option<String>,
    /// allow-list file (default: .leak-allow in the scanned tree)
    #[arg(long)]
    allow: Option<String>,
    /// ignore every allow-list
    #[arg(long)]
    no_allow: bool,
    /// skip matching paths
    #[arg(long, value_name = "GLOB", action = ArgAction::Append)]
    exclude: Vec<String>,
    /// scan the tree of --rev in this repository
    #[arg(long, value_name = "REPO")]
    git: Option<String>,
    /// scan every added line and commit message reachable from --rev
    #[arg(long, value_name = "REPO", num_args = 0..=1)]
    history: Option<Option<String>>,
    /// scan every git repository directly under PARENT
    #[arg(long, value_name = "PARENT")]
    sweep: Option<String>,
    /// revision for --git/--history/--sweep (default HEAD; origin/main for --sweep)
    #[arg(long)]
    rev: Option<String>,
    #[arg(long, value_enum, default_value = "text")]
    format: Format,
    /// print matched strings instead of masking them
    #[arg(long)]
    reveal: bool,
}

struct Opts {
    rev: String,
    allow: Option<String>,
    no_allow: bool,
    exclude: Vec<Glob>,
    reveal: bool,
    json: bool,
}

/// Run with the real environment; returns the exit status.
pub fn run<I, S>(argv: I, out: &mut dyn Write, err: &mut dyn Write) -> i32
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    run_with_env(argv, std::env::var("LEAK_PATTERNS_FILE").ok(), out, err)
}

/// Run with the value of `$LEAK_PATTERNS_FILE` given by the caller.
pub fn run_with_env<I, S>(
    argv: I,
    env_patterns: Option<String>,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let args = std::iter::once("leak-scan".to_string()).chain(argv.into_iter().map(Into::into));
    let cli = match Cli::try_parse_from(args) {
        Ok(cli) => cli,
        Err(e) => {
            let text = e.render().to_string();
            let status = e.exit_code();
            let _ = if e.use_stderr() {
                err.write_all(text.as_bytes())
            } else {
                out.write_all(text.as_bytes())
            };
            return status;
        }
    };
    match execute(cli, env_patterns, out, err) {
        Ok(status) => status,
        Err(ConfigError(message)) => {
            let _ = writeln!(err, "leak-scan: {message}");
            2
        }
    }
}

fn load_rules(path: Option<&str>, list: Option<&str>, env: Option<String>) -> Res<Rules> {
    // the environment names a file only when the command line names no patterns at all
    let env = env.filter(|_| list.is_none_or(str::is_empty));
    let path = path.map(str::to_string).or(env).filter(|p| !p.is_empty());
    load_patterns(path.as_deref(), list)?.ok_or_else(|| {
        ConfigError("no pattern file: pass --patterns FILE or set LEAK_PATTERNS_FILE".into())
    })
}

fn load_allow(
    explicit: Option<&str>,
    disabled: bool,
    tree_text: Option<String>,
) -> Res<(Vec<AllowEntry>, String)> {
    if disabled {
        return Ok((Vec::new(), ALLOW_FILE.to_string()));
    }
    if let Some(path) = explicit.filter(|p| !p.is_empty()) {
        let bytes = std::fs::read(path)
            .map_err(|e| ConfigError(format!("cannot read the allow-list: {e}")))?;
        let text = String::from_utf8(bytes)
            .map_err(|e| ConfigError(format!("cannot read the allow-list: {path}: {e}")))?;
        return Ok((parse_allow(&text, path)?, path.to_string()));
    }
    if let Some(text) = tree_text {
        return Ok((parse_allow(&text, ALLOW_FILE)?, ALLOW_FILE.to_string()));
    }
    Ok((Vec::new(), ALLOW_FILE.to_string()))
}

struct Scanned {
    scanned: usize,
    findings: Vec<Finding>,
}

fn scan_one(opts: &Opts, rules: &Rules, entries: Vec<Entry>) -> Res<Scanned> {
    let tree_text = entries
        .iter()
        .find(|(path, _)| path == ALLOW_FILE)
        .map(|(_, data)| String::from_utf8_lossy(data).into_owned());
    let (mut allow, origin) = load_allow(opts.allow.as_deref(), opts.no_allow, tree_text)?;
    let (findings, scanned) = scan_entries(
        &entries,
        rules,
        &mut allow,
        &opts.exclude,
        opts.reveal,
        &origin,
    )?;
    Ok(Scanned { scanned, findings })
}

/// The files of `rev` and the paths of its submodules.
fn tree_of(repo: &str, rev: &str) -> Res<Vec<Entry>> {
    let mut entries = git_tree_entries(repo, rev)?;
    entries.extend(git_tree_links(repo, rev)?);
    Ok(entries)
}

/// The history report of one repository, with the allow-list of its revision.
fn history_of(repo: &str, opts: &Opts, rules: &Rules) -> Res<Value> {
    let tree_text = crate::source::git(repo, &["show", &format!("{}:{ALLOW_FILE}", opts.rev)])?;
    let tree_text = tree_text
        .status
        .success()
        .then(|| String::from_utf8_lossy(&tree_text.stdout).into_owned());
    let (mut allow, origin) = load_allow(opts.allow.as_deref(), opts.no_allow, tree_text)?;
    scan_history(
        repo,
        &opts.rev,
        rules,
        &opts.exclude,
        &mut allow,
        &origin,
        opts.reveal,
    )
}

fn has_findings(history: &Value) -> bool {
    history["kinds"].as_object().is_some_and(|k| !k.is_empty())
        || history.get("stale_allow").is_some()
}

fn summarise(findings: &[Finding]) -> BTreeMap<String, usize> {
    let mut counts = BTreeMap::new();
    for finding in findings {
        *counts.entry(finding.kind.clone()).or_insert(0) += 1;
    }
    counts
}

fn finding_json(f: &Finding) -> Value {
    json!({"path": f.path, "line": f.line, "kind": f.kind, "excerpt": f.excerpt})
}

fn counts_text(counts: &BTreeMap<String, usize>) -> String {
    counts
        .iter()
        .map(|(k, v)| format!("{k} {v}"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn emit_json(out: &mut dyn Write, value: &Value) {
    let _ = writeln!(out, "{}", crate::json::to_string(value));
}

fn sweep(parent: &str, history: bool, opts: &Opts, rules: &Rules, out: &mut dyn Write) -> Res<i32> {
    let mut names: Vec<String> = std::fs::read_dir(parent)
        .map_err(|e| ConfigError(format!("cannot read {parent}: {e}")))?
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    let mut rows: Vec<Value> = Vec::new();
    let mut status = 0;
    for name in names {
        let repo = Path::new(parent).join(&name);
        if !repo.join(".git").exists() {
            continue;
        }
        let repo = repo.to_string_lossy().into_owned();
        if !rev_exists(&repo, &opts.rev)? {
            rows.push(json!({"repo": name, "error": format!("no {}", opts.rev)}));
            status = 2;
            continue;
        }
        if history {
            let hist = history_of(&repo, opts, rules)?;
            let hits = has_findings(&hist);
            let mut row = Map::new();
            row.insert("repo".into(), json!(name));
            if let Value::Object(map) = hist {
                row.extend(map);
            }
            rows.push(Value::Object(row));
            status = status.max(i32::from(hits));
        } else {
            let result = scan_one(opts, rules, tree_of(&repo, &opts.rev)?)?;
            rows.push(json!({
                "repo": name,
                "scanned": result.scanned,
                "total": result.findings.len(),
                "kinds": summarise(&result.findings),
                "findings": result.findings.iter().map(finding_json).collect::<Vec<_>>(),
            }));
            status = status.max(i32::from(!result.findings.is_empty()));
        }
    }
    if opts.json {
        emit_json(
            out,
            &json!({"rev": opts.rev, "history": history, "repos": rows}),
        );
    } else {
        for row in &rows {
            let repo = row["repo"].as_str().unwrap_or("");
            if let Some(error) = row.get("error") {
                let _ = writeln!(out, "{repo}: {}", error.as_str().unwrap_or(""));
            } else if history {
                let detail = row["kinds"]
                    .as_object()
                    .map(|kinds| {
                        kinds
                            .iter()
                            .map(|(k, v)| format!("{k} {}c/{}l", v["commits"], v["lines"]))
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .unwrap_or_default();
                let _ = writeln!(
                    out,
                    "{repo}: {}/{} commits  {detail}",
                    row["commits_with_hits"], row["commits"]
                );
            } else {
                let detail = row["kinds"]
                    .as_object()
                    .map(|kinds| {
                        kinds
                            .iter()
                            .map(|(k, v)| format!("{k} {v}"))
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .unwrap_or_default();
                let line = format!("{repo}: {} findings  {detail}", row["total"]);
                let _ = writeln!(out, "{}", line.trim_end());
            }
        }
    }
    Ok(status)
}

fn execute(
    cli: Cli,
    env_patterns: Option<String>,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Res<i32> {
    let rules = load_rules(
        cli.patterns.as_deref(),
        cli.pattern_list.as_deref(),
        env_patterns,
    )?;
    let history_flag = match &cli.history {
        None => false,
        Some(None) => true,
        Some(Some(repo)) => !repo.is_empty(),
    };
    let mut opts = Opts {
        rev: String::new(),
        allow: cli.allow.clone(),
        no_allow: cli.no_allow,
        exclude: cli.exclude.iter().map(|g| Glob::new(g)).collect(),
        reveal: cli.reveal,
        json: cli.format == Format::Json,
    };
    let truthy = |s: &Option<String>| s.as_deref().is_some_and(|v| !v.is_empty());
    if truthy(&cli.sweep) {
        if truthy(&cli.root) || truthy(&cli.git) || matches!(cli.history, Some(Some(_))) {
            return Err(ConfigError("--sweep takes no other target".into()));
        }
        opts.rev = cli
            .rev
            .clone()
            .filter(|r| !r.is_empty())
            .unwrap_or_else(|| "origin/main".into());
        return sweep(
            cli.sweep.as_deref().unwrap_or(""),
            history_flag,
            &opts,
            &rules,
            out,
        );
    }
    opts.rev = cli
        .rev
        .clone()
        .filter(|r| !r.is_empty())
        .unwrap_or_else(|| "HEAD".into());
    if history_flag {
        let repo = match &cli.history {
            Some(Some(repo)) => Some(repo.clone()),
            _ => cli.git.clone().filter(|g| !g.is_empty()),
        };
        let Some(repo) = repo else {
            return Err(ConfigError("--history needs a repository".into()));
        };
        let hist = history_of(&repo, &opts, &rules)?;
        let kinds = hist["kinds"].as_object().cloned().unwrap_or_default();
        if opts.json {
            emit_json(out, &hist);
        } else {
            let _ = writeln!(
                out,
                "{} of {} commits carry private values",
                hist["commits_with_hits"], hist["commits"]
            );
            for (kind, row) in &kinds {
                let short = |v: &Value| {
                    v["commit"]
                        .as_str()
                        .unwrap_or("")
                        .chars()
                        .take(12)
                        .collect::<String>()
                };
                let _ = writeln!(
                    out,
                    "{kind}: {} commits, {} lines, first {} {}, last {} {}",
                    row["commits"],
                    row["lines"],
                    short(&row["first"]),
                    row["first"]["date"].as_str().unwrap_or(""),
                    short(&row["last"]),
                    row["last"]["date"].as_str().unwrap_or(""),
                );
            }
            for stale in hist["stale_allow"].as_array().into_iter().flatten() {
                let _ = writeln!(out, "{}", stale.as_str().unwrap_or(""));
            }
        }
        return Ok(i32::from(has_findings(&hist)));
    }
    let root = cli.root.clone().filter(|r| !r.is_empty());
    let git = cli.git.clone().filter(|g| !g.is_empty());
    if root.is_some() == git.is_some() {
        return Err(ConfigError(
            "give exactly one of: a directory, --git REPO, --history REPO, --sweep PARENT".into(),
        ));
    }
    let entries = match (&git, &root) {
        (Some(repo), _) => tree_of(repo, &opts.rev)?,
        (None, Some(root)) => {
            let mut entries = iter_directory(Path::new(root))?;
            entries.extend(index_links(Path::new(root))?);
            entries
        }
        (None, None) => Vec::new(),
    };
    let result = scan_one(&opts, &rules, entries)?;
    if opts.json {
        emit_json(
            out,
            &json!({"scanned": result.scanned, "findings": result.findings.iter().map(finding_json).collect::<Vec<_>>()}),
        );
    } else {
        for finding in &result.findings {
            let _ = writeln!(out, "{}", finding.render());
        }
        let verdict = if result.findings.is_empty() {
            "clean".to_string()
        } else {
            format!(
                "{} finding(s): {}",
                result.findings.len(),
                counts_text(&summarise(&result.findings))
            )
        };
        let _ = writeln!(
            err,
            "leak-scan: {} files scanned, {verdict}",
            result.scanned
        );
    }
    Ok(i32::from(!result.findings.is_empty()))
}
