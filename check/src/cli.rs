// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! The `cidx check` command line: thin wiring over the unified `check`
//! library (private, secrets and licence parts), with deterministic text
//! and JSON output and exit codes 0 (clean), 1 (findings) and 2 (usage or
//! configuration error).

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use clap::{ArgAction, CommandFactory, Parser, Subcommand, ValueEnum};
use leakscan::rules::ConfigError;
use leakscan::source::rev_exists;
use serde_json::{json, Map, Value};

use crate::{CheckOptions, CheckReport, Part, PartStatus};

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Format {
    Text,
    Json,
}

/// Unified exchange check: may this repository be public?
#[derive(Parser)]
#[command(name = "cidx", infer_long_args = true, disable_version_flag = true)]
struct TopCli {
    #[command(subcommand)]
    command: Option<TopCommand>,
}

#[derive(Subcommand)]
enum TopCommand {
    /// Check a tree, a git revision, git history, or a sweep of repositories.
    Check(CheckArgs),
}

#[derive(clap::Args)]
struct CheckArgs {
    /// directory to scan (tree mode; defaults to the current directory)
    path: Option<String>,
    /// pattern file (default: $LEAK_PATTERNS_FILE)
    #[arg(long)]
    patterns: Option<String>,
    /// a list of one expression per line, matched without regard to case
    #[arg(long, value_name = "FILE")]
    pattern_list: Option<String>,
    /// with --history: the branches and tags to read, one `<object id> <ref name>` per line
    #[arg(
        long,
        value_name = "FILE",
        requires = "history",
        conflicts_with = "sweep"
    )]
    refs: Option<String>,
    /// with --history: commits reachable from REV are not read (repeatable)
    #[arg(
        long,
        value_name = "REV",
        action = ArgAction::Append,
        requires = "history",
        conflicts_with = "sweep"
    )]
    not: Vec<String>,
    /// findings of this kind are reported and do not stop (repeatable)
    #[arg(
        long,
        value_name = "KIND",
        action = ArgAction::Append,
        conflicts_with = "sweep"
    )]
    report_only: Vec<String>,
    /// require a pattern file (exit 2 when none is supplied)
    #[arg(long)]
    require_patterns: bool,
    /// allow-list file (default: .leak-allow in the scanned tree)
    #[arg(long)]
    allow: Option<String>,
    /// ignore every allow-list
    #[arg(long)]
    no_allow: bool,
    /// skip matching paths (repeatable)
    #[arg(long, value_name = "GLOB", action = ArgAction::Append)]
    exclude: Vec<String>,
    /// restrict allowed SPDX licence identifiers (repeatable)
    #[arg(long, value_name = "ID", action = ArgAction::Append)]
    allow_licence: Vec<String>,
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
    /// output format
    #[arg(long, value_enum, default_value = "text")]
    format: Format,
}

struct SweepRow {
    repo: String,
    verdict: String,
    parts: BTreeMap<Part, PartStatus>,
    counts: BTreeMap<Part, usize>,
    findings: Vec<crate::CheckFinding>,
    error: Option<String>,
}

fn truthy(s: &Option<String>) -> bool {
    s.as_deref().is_some_and(|v| !v.is_empty())
}

fn status_word(s: &PartStatus) -> &'static str {
    match s {
        PartStatus::Pass => "pass",
        PartStatus::Fail => "fail",
        PartStatus::Skipped => "skipped",
    }
}

fn part_counts(report: &CheckReport) -> BTreeMap<Part, usize> {
    let mut counts: BTreeMap<Part, usize> = BTreeMap::new();
    for f in &report.findings {
        *counts.entry(f.part).or_insert(0) += 1;
    }
    counts
}

fn parts_json(report: &CheckReport) -> Value {
    let counts = part_counts(report);
    let mut map = Map::new();
    for part in [Part::Private, Part::Secrets, Part::Licence] {
        let status = report
            .parts
            .get(&part)
            .copied()
            .unwrap_or(PartStatus::Skipped);
        map.insert(
            part.to_string(),
            json!({
                "status": status_word(&status),
                "findings": counts.get(&part).copied().unwrap_or(0),
            }),
        );
    }
    Value::Object(map)
}

fn findings_json(report: &CheckReport, report_only: &[String]) -> Value {
    Value::Array(
        report
            .findings
            .iter()
            .map(|f| {
                let mut value = json!({
                    "path": f.path,
                    "line": f.line,
                    "part": f.part.to_string(),
                    "kind": f.kind,
                    "excerpt": f.excerpt,
                });
                if report_only.contains(&f.kind) {
                    value["report_only"] = Value::Bool(true);
                }
                value
            })
            .collect(),
    )
}

fn emit_text(out: &mut dyn Write, report: &CheckReport, report_only: &[String]) {
    let counts = part_counts(report);
    for f in &report.findings {
        let note = if report_only.contains(&f.kind) {
            " (reported only)"
        } else {
            ""
        };
        let _ = writeln!(
            out,
            "{}:{}: {}: {}: {}{note}",
            f.path, f.line, f.part, f.kind, f.excerpt
        );
    }
    for part in [Part::Private, Part::Secrets, Part::Licence] {
        let status = report
            .parts
            .get(&part)
            .copied()
            .unwrap_or(PartStatus::Skipped);
        let n = counts.get(&part).copied().unwrap_or(0);
        let _ = writeln!(out, "{part}: {} ({n} finding(s))", status_word(&status));
    }
}

fn emit_json(out: &mut dyn Write, report: &CheckReport, report_only: &[String]) {
    let value = json!({
        "parts": parts_json(report),
        "findings": findings_json(report, report_only),
    });
    let _ = writeln!(out, "{}", leakscan::json::to_string(&value));
}

/// Writes the report; the status says whether a finding of a kind that stops is in it. The
/// kinds of `report_only` are listed, marked, and do not fail their part.
fn emit_report(
    out: &mut dyn Write,
    report: &CheckReport,
    report_only: &[String],
    json: bool,
) -> i32 {
    let stops = |f: &crate::CheckFinding| !report_only.contains(&f.kind);
    let mut shown = report.clone();
    for (part, status) in &mut shown.parts {
        if *status == PartStatus::Fail
            && !report.findings.iter().any(|f| f.part == *part && stops(f))
        {
            *status = PartStatus::Pass;
        }
    }
    if json {
        emit_json(out, &shown, report_only);
    } else {
        emit_text(out, &shown, report_only);
    }
    i32::from(report.findings.iter().any(stops))
}

fn sweep_row_text(row: &SweepRow) -> String {
    match &row.error {
        Some(error) => format!("{}: error: {error}", row.repo),
        None => {
            let get = |p: Part| {
                let status = row.parts.get(&p).copied().unwrap_or(PartStatus::Skipped);
                (
                    status_word(&status).to_string(),
                    row.counts.get(&p).copied().unwrap_or(0),
                )
            };
            let (ps, pn) = get(Part::Private);
            let (ss, sn) = get(Part::Secrets);
            let (ls, ln) = get(Part::Licence);
            format!(
                "{}: private {ps} ({pn}), secrets {ss} ({sn}), licence {ls} ({ln}): {}",
                row.repo, row.verdict
            )
        }
    }
}

fn sweep_row_json(row: &SweepRow) -> Value {
    match &row.error {
        Some(error) => json!({
            "repo": row.repo,
            "verdict": "error",
            "error": error,
            "parts": {
                "private": {"status": "skipped", "findings": 0},
                "secrets": {"status": "skipped", "findings": 0},
                "licence": {"status": "skipped", "findings": 0},
            },
            "findings": [],
        }),
        None => {
            let mut map = Map::new();
            for part in [Part::Private, Part::Secrets, Part::Licence] {
                let status = row.parts.get(&part).copied().unwrap_or(PartStatus::Skipped);
                map.insert(
                    part.to_string(),
                    json!({
                        "status": status_word(&status),
                        "findings": row.counts.get(&part).copied().unwrap_or(0),
                    }),
                );
            }
            json!({
                "repo": row.repo,
                "verdict": row.verdict,
                "parts": Value::Object(map),
                "findings": row.findings.iter().map(|f| json!({
                    "path": f.path,
                    "line": f.line,
                    "part": f.part.to_string(),
                    "kind": f.kind,
                    "excerpt": f.excerpt,
                })).collect::<Vec<_>>(),
            })
        }
    }
}

fn run_sweep(
    parent: &str,
    rev: &str,
    history: bool,
    opts: &CheckOptions,
    json: bool,
    out: &mut dyn Write,
) -> Result<i32, ConfigError> {
    let parent_path = Path::new(parent);
    let mut names: Vec<String> = std::fs::read_dir(parent_path)
        .map_err(|e| ConfigError(format!("cannot read {parent}: {e}")))?
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    let mut rows: Vec<SweepRow> = Vec::new();
    let mut status = 0i32;
    for name in &names {
        let repo_path: PathBuf = parent_path.join(name);
        if !repo_path.join(".git").exists() {
            continue;
        }
        let repo = repo_path.to_string_lossy().into_owned();
        match rev_exists(&repo, rev) {
            Ok(false) => {
                rows.push(SweepRow {
                    repo: name.clone(),
                    verdict: "error".to_string(),
                    parts: BTreeMap::new(),
                    counts: BTreeMap::new(),
                    findings: Vec::new(),
                    error: Some(format!("no {rev}")),
                });
                status = 2;
            }
            Ok(true) => {
                let result = if history {
                    crate::check_history(&repo, rev, opts)
                } else {
                    crate::check_git(&repo, rev, opts)
                };
                match result {
                    Ok(report) => {
                        let verdict = if report.findings.is_empty() {
                            "clean".to_string()
                        } else {
                            "findings".to_string()
                        };
                        if !report.findings.is_empty() {
                            status = status.max(1);
                        }
                        rows.push(SweepRow {
                            repo: name.clone(),
                            verdict,
                            parts: report.parts.clone(),
                            counts: part_counts(&report),
                            findings: report.findings.clone(),
                            error: None,
                        });
                    }
                    Err(e) => {
                        rows.push(SweepRow {
                            repo: name.clone(),
                            verdict: "error".to_string(),
                            parts: BTreeMap::new(),
                            counts: BTreeMap::new(),
                            findings: Vec::new(),
                            error: Some(e.0),
                        });
                        status = 2;
                    }
                }
            }
            Err(e) => {
                rows.push(SweepRow {
                    repo: name.clone(),
                    verdict: "error".to_string(),
                    parts: BTreeMap::new(),
                    counts: BTreeMap::new(),
                    findings: Vec::new(),
                    error: Some(e.0),
                });
                status = 2;
            }
        }
    }
    if json {
        let repos: Vec<Value> = rows.iter().map(sweep_row_json).collect();
        let value = json!({"rev": rev, "history": history, "repos": repos});
        let _ = writeln!(out, "{}", leakscan::json::to_string(&value));
    } else {
        for row in &rows {
            let _ = writeln!(out, "{}", sweep_row_text(row));
        }
    }
    Ok(status)
}

fn execute(
    args: CheckArgs,
    env_patterns: Option<String>,
    out: &mut dyn Write,
) -> Result<i32, ConfigError> {
    let pattern_list_file = args.pattern_list.clone().filter(|p| !p.is_empty());
    // the environment names a file only when the command line names no patterns at all
    let env_patterns = env_patterns.filter(|_| pattern_list_file.is_none());
    let patterns_file = args
        .patterns
        .clone()
        .filter(|p| !p.is_empty())
        .or_else(|| env_patterns.filter(|p| !p.is_empty()));
    let opts = CheckOptions {
        patterns_file,
        pattern_list_file,
        refs_file: args.refs.clone(),
        not: args.not.clone(),
        require_patterns: args.require_patterns,
        allow_file: args.allow.clone(),
        no_allow: args.no_allow,
        exclude: args.exclude.clone(),
        allow_licences: args.allow_licence.clone(),
    };
    let json = args.format == Format::Json;

    // Sweep mode.
    if truthy(&args.sweep) {
        let bad = truthy(&args.path) || truthy(&args.git) || matches!(args.history, Some(Some(_)));
        if bad {
            return Err(ConfigError("--sweep takes no other target".into()));
        }
        let rev = args
            .rev
            .clone()
            .filter(|r| !r.is_empty())
            .unwrap_or_else(|| "origin/main".to_string());
        let history = args.history.is_some();
        return run_sweep(
            args.sweep.as_deref().unwrap_or(""),
            &rev,
            history,
            &opts,
            json,
            out,
        );
    }

    let rev_default = "HEAD";
    let rev = args
        .rev
        .clone()
        .filter(|r| !r.is_empty())
        .unwrap_or_else(|| rev_default.to_string());

    // History mode (standalone, or combined with --git).
    if args.history.is_some() {
        let repo = match &args.history {
            Some(Some(repo)) => Some(repo.clone()),
            _ => args.git.clone().filter(|g| !g.is_empty()),
        };
        let Some(repo) = repo.filter(|r| !r.is_empty()) else {
            return Err(ConfigError("--history needs a repository".into()));
        };
        if truthy(&args.path) {
            return Err(ConfigError(
                "conflicting targets: give exactly one of a directory, --git REPO, --history REPO or --sweep PARENT".into(),
            ));
        }
        let report = crate::check_history(&repo, &rev, &opts)?;
        return Ok(emit_report(out, &report, &args.report_only, json));
    }

    // --git mode.
    if truthy(&args.git) {
        if truthy(&args.path) {
            return Err(ConfigError(
                "conflicting targets: give exactly one of a directory, --git REPO, --history REPO or --sweep PARENT".into(),
            ));
        }
        if args.rev.is_none() && args.history.is_none() {
            // --git without --rev defaults to HEAD (already applied above).
        }
        let repo = args.git.clone().expect("checked above");
        let report = crate::check_git(&repo, &rev, &opts)?;
        return Ok(emit_report(out, &report, &args.report_only, json));
    }

    // --rev without a git target is a usage error.
    if truthy(&args.rev) {
        return Err(ConfigError(
            "--rev needs --git, --history or --sweep".into(),
        ));
    }

    // Tree mode.
    let root = args
        .path
        .clone()
        .filter(|p| !p.is_empty())
        .unwrap_or_else(|| ".".to_string());
    let report = crate::check_tree(Path::new(&root), &opts)?;
    Ok(emit_report(out, &report, &args.report_only, json))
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
    let args: Vec<String> = std::iter::once("cidx".to_string())
        .chain(argv.into_iter().map(Into::into))
        .collect();
    let cli = match TopCli::try_parse_from(args) {
        Ok(cli) => cli,
        Err(e) => {
            let text = e.render().to_string();
            let status = e.exit_code();
            let _ = if e.use_stderr() {
                err.write_all(text.as_bytes())
            } else {
                out.write_all(text.as_bytes())
            };
            if status == 0 {
                return 0;
            }
            return if status == 2 { 2 } else { status };
        }
    };
    let Some(TopCommand::Check(check_args)) = cli.command else {
        // No subcommand: print the top-level help to stdout and exit 0.
        let mut cmd = TopCli::command();
        let _ = write!(out, "{}", cmd.render_long_help());
        return 0;
    };
    match execute(check_args, env_patterns, out) {
        Ok(status) => status,
        Err(ConfigError(message)) => {
            let _ = writeln!(err, "cidx check: {message}");
            2
        }
    }
}
