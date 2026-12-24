// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! `secret-scan`: refuse a push whose NEW commits ADD a secret.
//!
//! Scans only the added lines of the new commits (`git rev-list <tip> --not --all` through
//! `git diff-tree -p -U0`) and the added file names; deletions pass, binary files have no added
//! lines. The message names the rule, file:line and the way out, NEVER the matched value.
//!
//! Per class (`secret_scan_enforce` of the policy file; `SECRET_SCAN_MODE=enforce|warn` or
//! `SECRET_SCAN_ENFORCE='<classes>'` for tests) a finding of an enforced class is a REJECT, any
//! other finding a WARN. Every finding is appended as one value-free line to the findings log.
//! A FAULT (policy file missing or broken, a git error, a bad regular expression) rejects the
//! push in every case (fail closed).
//!
//! Waivers: `# push-guard: allow <reason>` on the line or the line above (the only waiver that
//! also covers class strict), `.push-guard-allow` at the pushed tip (`path-glob [rule-id]`,
//! never for class strict), `testdata/` and `fixtures/` paths skip class generic only, a
//! declared commit in the allow list skips that commit. Moved history: a finding in a blob that
//! is in the history of the PINNED commit of the declared source of a moved repository
//! (`moved-from.list`) adds nothing new to the forge and is waived (strict included, never the
//! file-name class): its lines are not read again.

use std::collections::HashSet;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Command, Stdio};

use regex::Regex;

use crate::git::{self, read_updates, ZERO};
use crate::{ere, guard_dir, shdata, Fault};

const CLASSES: [&str; 5] = ["strict", "token", "generic", "path", "yaml"];
/// the classes a rule of `secret_rules` may have (path and yaml findings come from the file-name rules)
const RULE_CLASSES: [&str; 3] = ["strict", "token", "generic"];

struct Rule {
    id: String,
    cls: String,
    rx: Regex,
}

struct Config {
    rules: Vec<Rule>,
    path_pat: Regex,
    path_ok: Regex,
    yaml_pat: Regex,
    marker: String,
    allow_sha_file: String,
    repo_allow_file: String,
    findings_log: String,
    enforce: String,
}

fn fault<T>(why: impl AsRef<str>) -> Result<T, Fault> {
    Err(Fault(format!(
        "REJECTED: secret-scan could not run ({}). The push is refused (fail closed) until the guard is repaired; tell the orchestrator.",
        why.as_ref()
    )))
}

pub fn run(stdin: &str) -> i32 {
    match scan_push(stdin) {
        Ok(bad) => i32::from(bad),
        Err(Fault(message)) => {
            eprintln!("{message}");
            1
        }
    }
}

fn load_config(gd: &str) -> Result<Config, Fault> {
    let text = match std::fs::read_to_string(format!("{gd}/patterns.sh")) {
        Ok(t) => t,
        Err(_) => return fault("patterns.sh is missing or unreadable"),
    };
    let vars = match shdata::parse(&text) {
        Ok(v) => v,
        Err(_) => return fault("patterns.sh does not load"),
    };
    for v in [
        "secret_rules",
        "secret_path_pat",
        "secret_path_ok",
        "secret_yaml_pat",
        "allow_marker",
        "allow_sha_file",
        "repo_allow_file",
        "secret_scan_enforce",
        "findings_log",
    ] {
        if vars.non_empty(v).is_none() {
            return fault(format!("patterns.sh does not define {v}"));
        }
    }
    let get = |n: &str| vars.get(n).unwrap_or("").to_string();
    let mut enforce = get("secret_scan_enforce");
    match std::env::var("SECRET_SCAN_MODE")
        .unwrap_or_default()
        .as_str()
    {
        "" => {}
        "enforce" => enforce = "strict token generic path yaml".to_string(),
        "warn" => enforce = String::new(),
        other => return fault(format!("unknown mode '{other}'")),
    }
    if let Ok(list) = std::env::var("SECRET_SCAN_ENFORCE") {
        enforce = list;
    }
    for c in enforce.split_whitespace() {
        if !CLASSES.contains(&c) {
            return fault(format!("unknown class '{c}' in the enforce list"));
        }
    }
    // the rules, as the awk read them: `id class regex` per line, three fields at least
    let mut rules = Vec::new();
    for line in get("secret_rules").split('\n') {
        if line == "#" || line.trim().is_empty() {
            continue;
        }
        // a rule line that is not `id class expression` would be a rule that silently does not exist
        if line.split_whitespace().count() < 3 {
            return fault(format!("a rule line of patterns.sh has fewer than three fields (id class expression): {line:?}"));
        }
        let mut f = line.split_whitespace();
        let (id, cls) = (f.next().unwrap_or(""), f.next().unwrap_or(""));
        if !RULE_CLASSES.contains(&cls) {
            return fault(format!(
                "rule {id} of patterns.sh has the unknown class '{cls}'"
            ));
        }
        let rx_text = strip_two_fields(line);
        match ere::compile(rx_text) {
            Ok(rx) => rules.push(Rule {
                id: id.to_string(),
                cls: cls.to_string(),
                rx,
            }),
            Err(e) => return fault(format!("the scanner failed (rule {id}: {e})")),
        }
    }
    let compile = |name: &str| -> Result<Regex, Fault> {
        ere::compile(vars.get(name).unwrap_or(""))
            .or_else(|e| fault(format!("the scanner failed ({e})")))
    };
    Ok(Config {
        rules,
        path_pat: compile("secret_path_pat")?,
        path_ok: compile("secret_path_ok")?,
        yaml_pat: compile("secret_yaml_pat")?,
        marker: get("allow_marker"),
        allow_sha_file: get("allow_sha_file"),
        repo_allow_file: get("repo_allow_file"),
        findings_log: get("findings_log"),
        enforce,
    })
}

/// awk: `sub(/^[^ ]+ [^ ]+ /, "")`, the rest of a rule line after its id and class
fn strip_two_fields(line: &str) -> &str {
    let mut rest = line;
    for _ in 0..2 {
        match rest.find(' ') {
            Some(0) | None => return line,
            Some(i) => rest = &rest[i + 1..],
        }
    }
    rest
}

/// A `.push-guard-allow` path glob as a regular expression: `**` crosses `/`, `*` does not.
fn glob(g: &str) -> Regex {
    let chars: Vec<char> = g.chars().collect();
    let mut r = String::from("^");
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '*' && chars.get(i + 1) == Some(&'*') {
            r.push_str(".*");
            i += 1;
        } else if c == '*' {
            r.push_str("[^/]*");
        } else if c == '?' {
            // one ASCII character: over HTTP the shell hook's awk counted bytes, so `?` never
            // waived a name with a longer character in that place
            r.push_str(r"[^/\x{80}-\x{10FFFF}]");
        } else {
            r.push_str(&regex::escape(&c.to_string()));
        }
        i += 1;
    }
    r.push('$');
    Regex::new(&r)
        .unwrap_or_else(|_| Regex::new("[^\\x00-\\x{10FFFF}]").expect("a never-matching class"))
}

struct Allow {
    globs: Vec<(Regex, String)>,
}

/// The fields of a line of the allow or moved list, as the forge's awk split them: at blanks and
/// tabs only. A carriage return or a no-break space is part of a field, so it waives nothing.
fn fields(line: &str) -> impl Iterator<Item = &str> {
    line.split([' ', '\t']).filter(|f| !f.is_empty())
}

impl Allow {
    fn parse(text: &str) -> Allow {
        let mut globs = Vec::new();
        for line in text.split('\n') {
            if line.starts_with('#') {
                continue;
            }
            let mut f = fields(line);
            if let Some(g) = f.next() {
                globs.push((glob(g), f.next().unwrap_or("").to_string()));
            }
        }
        Allow { globs }
    }

    fn allowed(&self, file: &str, id: &str, cls: &str) -> bool {
        if cls == "strict" {
            return false;
        }
        self.globs
            .iter()
            .any(|(g, rule)| g.is_match(file) && (rule.is_empty() || rule == id))
    }
}

#[derive(Default)]
struct ScanOut {
    out: String,
    rej: bool,
    log: String,
    moved: String,
}

struct Context<'a> {
    cfg: &'a Config,
    ts: &'a str,
    repo: &'a str,
}

struct Awk<'a> {
    cx: &'a Context<'a>,
    allow: &'a Allow,
    known: &'a HashSet<String>,
    res: ScanOut,
    shown: HashSet<String>,
    skipped: HashSet<String>,
    commit: String,
    file: String,
    blob: String,
    lineno: i64,
    hunk: bool,
    isnew: bool,
    enc: bool,
    yaml: bool,
    fix: bool,
    prev: String,
}

struct Shapes {
    hunk_plus: Regex,
    kind_other: Regex,
    kind_secret: Regex,
    kind_declares: Regex,
    fixtures: Regex,
    sealed: Regex,
    kebab: Regex,
    dotted: Regex,
    has_digit: Regex,
    strip_head: Regex,
    strip_prefix: Regex,
}

fn shapes() -> Shapes {
    let r = |s: &str| Regex::new(s).expect("a fixed expression");
    // the two where a space MORE means a finding more: with the Unicode spaces, as the rules have them
    let wide = |s: &str| ere::compile(s).expect("a fixed expression");
    Shapes {
        hunk_plus: r(r"\+[0-9]+"),
        kind_other: r(r"^kind:[[:space:]]*[A-Za-z]"),
        kind_secret: wide(r"^kind:[[:space:]]*Secret[[:space:]]*$"),
        kind_declares: r(
            r"^[[:space:]]*(kind:[[:space:]]*(SealedSecret|ExternalSecret|ClusterExternalSecret|SecretStore|ClusterSecretStore|ksops|KSOPS|ViaductSecret)|encryptedData:|sops:)",
        ),
        fixtures: r(r"/(testdata|fixtures)/"),
        sealed: r(r"^ag[a-z0-9+/=]{100,}$"),
        kebab: r(r"^[a-z][a-z0-9]*(-[a-z0-9]+){2,}$"),
        dotted: r(r"^[a-z_][a-z0-9_]*(\.[a-z_][a-z0-9_]*)+[,;)]*$"),
        has_digit: r("[0-9]"),
        strip_head: r(r"^[^:=]*[:=]"),
        strip_prefix: wide(r"^[[:space:]]*[^a-z0-9$<{(+/_.[:space:]-]?"),
    }
}

impl Awk<'_> {
    fn report(&mut self, id: &str, why: &str, cls: &str) {
        let act_reject = format!(" {} ", self.cx.cfg.enforce).contains(&format!(" {cls} "));
        let way = match cls {
            "strict" => "only the inline marker on a fixture line: # push-guard: allow <reason>".to_string(),
            "token" => format!(
                "the inline marker (# push-guard: allow <reason>) on a fixture, or a line \"path-glob {id}\" in .push-guard-allow"
            ),
            "path" => format!("a line \"path-glob {id}\" in .push-guard-allow (a fixture file name), or do not commit the file"),
            "yaml" => "encrypt the file with sops (it must add ENC[ lines)".to_string(),
            _ => format!(
                "the inline marker (# push-guard: allow <reason>) on a fake value, or a line \"path-glob {id}\" in .push-guard-allow"
            ),
        };
        if self.shown.insert(self.commit.clone()) {
            self.res
                .out
                .push_str(&format!("secret-scan: commit {} adds:\n", self.commit));
        }
        self.res.out.push_str(&format!(
            "  {} [{}] {}:{} {}. Way out: {}\n",
            if act_reject { "REJECT" } else { "WARN  " },
            id,
            git::printable(&self.file),
            self.lineno,
            why,
            way
        ));
        self.res.log.push_str(&format!(
            "ts={} repo={} rule={} class={} action={} file={}\n",
            self.cx.ts,
            self.cx.repo,
            id,
            cls,
            if act_reject { "reject" } else { "warn" },
            git::printable(&self.file)
        ));
        if act_reject {
            self.res.rej = true;
        }
    }

    /// Whether the content of the file at hand is in a declared source already: it is not read again.
    fn known_blob(&self) -> bool {
        !self.blob.is_empty() && self.known.contains(&self.blob)
    }

    fn endfile(&mut self) {
        if !self.file.is_empty() && self.yaml && self.isnew && !self.enc && !self.known_blob() {
            self.lineno = 1;
            self.report(
                "unencrypted-secrets-yaml",
                "a secrets YAML file without ENC[ lines (use sops)",
                "yaml",
            );
        }
        self.file.clear();
    }

    fn feed(&mut self, line: &str, s: &Shapes) {
        let cfg = self.cx.cfg;
        if let Some(c) = line.strip_prefix('\u{1}') {
            self.endfile();
            self.commit = c.to_string();
            self.hunk = false;
            return;
        }
        if line.starts_with("diff --git ") {
            self.endfile();
            self.isnew = false;
            self.blob.clear();
            self.hunk = false;
            return;
        }
        if line.starts_with("index ") {
            let second = line
                .split([' ', '\t'])
                .filter(|f| !f.is_empty())
                .nth(1)
                .unwrap_or("");
            self.blob = second.split("..").nth(1).unwrap_or("").to_string();
            return;
        }
        if line.starts_with("new file mode ") {
            self.isnew = true;
            return;
        }
        // a file header only BEFORE the first hunk of a file: after it an added line that starts
        // with `++ ` also shows as `+++ `
        if !self.hunk && line.starts_with("+++ ") {
            // a type change has a section that only deletes: it names no new file
            self.file = git::header_path(&line[4..]).unwrap_or_default();
            self.prev.clear();
            self.enc = false;
            let slashed = format!("/{}", self.file);
            self.yaml = cfg.yaml_pat.is_match(&slashed);
            if !self.file.is_empty()
                && cfg.path_pat.is_match(&slashed)
                && !cfg.path_ok.is_match(&slashed)
                && !self.allow.allowed(&self.file, "secret-file-name", "path")
            {
                self.lineno = 0;
                self.report(
                    "secret-file-name",
                    "a file name that must not be committed",
                    "path",
                );
            }
            self.fix = s.fixtures.is_match(&slashed);
            return;
        }
        if line.starts_with("@@ ") {
            self.hunk = true;
            self.prev.clear();
            if let Some(m) = s.hunk_plus.find(line) {
                self.lineno = line[m.start() + 1..m.end()].parse::<i64>().unwrap_or(0) - 1;
            }
            return;
        }
        if let Some(added) = line.strip_prefix('+') {
            self.lineno += 1;
            if self.known_blob() {
                if self.skipped.insert(self.blob.clone()) {
                    self.res.moved.push_str(&format!(
                        "ts={} repo={} rule=moved-blob action=moved file={} blob={}\n",
                        self.cx.ts,
                        self.cx.repo,
                        git::printable(&self.file),
                        self.blob
                    ));
                }
                return;
            }
            // the shell hook's awk ended a record at a NUL: what follows one never waived a
            // finding or vouched for a secrets file
            let head = added.split('\0').next().unwrap_or_default();
            if (s.kind_other.is_match(head) && !s.kind_secret.is_match(head))
                || head.contains("ENC[")
                || s.kind_declares.is_match(head)
            {
                self.enc = true;
            }
            let ok = head.contains(cfg.marker.as_str()) || self.prev.contains(cfg.marker.as_str());
            self.prev = head.to_string();
            if ok {
                return;
            }
            let low = added.to_ascii_lowercase();
            for r in &cfg.rules {
                if r.cls == "generic" {
                    // each part between NULs by itself, with its own length
                    if self.fix || !low.split('\0').any(|part| assigns_secret(&r.rx, part, s)) {
                        continue;
                    }
                } else if !r.rx.is_match(added) && !added.split('\0').any(|p| r.rx.is_match(p)) {
                    continue;
                }
                if self.allow.allowed(&self.file, &r.id, &r.cls) {
                    continue;
                }
                let why = format!("matches rule {}", r.id);
                self.report(&r.id.clone(), &why, &r.cls.clone());
            }
        }
    }
}

/// Whether the keyword rule finds a secret in this lower-cased line: a line of at most 500
/// characters whose first match carries a value of >= 10 distinct characters with a digit; not
/// SealedSecret ciphertext (AgB...); not a kebab-case resource name (secretName: my-app-tls); not a
/// dotted code expression (c.env.k9_signing_secret,).
fn assigns_secret(rx: &Regex, line: &str, s: &Shapes) -> bool {
    if line.chars().count() > 500 {
        return false;
    }
    let Some(m) = rx.find(line) else {
        return false;
    };
    let v = s.strip_head.replace(m.as_str(), "");
    let v = s.strip_prefix.replace(&v, "");
    v.chars().collect::<HashSet<_>>().len() >= 10
        && s.has_digit.is_match(&v)
        && !s.sealed.is_match(&v)
        && !s.kebab.is_match(&v)
        && !s.dotted.is_match(&v)
}

/// Scan the diff of one push once. `known` = blob ids that count as already on the forge.
fn scan(
    cx: &Context<'_>,
    allow: &Allow,
    known: &HashSet<String>,
    todo: &str,
) -> Result<ScanOut, Fault> {
    let s = shapes();
    let args = [
        "-c",
        "core.quotePath=false",
        "diff-tree",
        "--stdin",
        "-r",
        "--root",
        "-p",
        "-m",
        "--first-parent",
        "-U0",
        "--no-color",
        "--no-ext-diff",
        "--full-index",
        "--diff-filter=ACMRT",
        "--format=%x01%H",
    ];
    let Some(mut child) = git::spawn_with_input(&args, todo.to_string()) else {
        return fault("git diff-tree failed");
    };
    let mut awk = Awk {
        cx,
        allow,
        known,
        res: ScanOut::default(),
        shown: HashSet::new(),
        skipped: HashSet::new(),
        commit: String::new(),
        file: String::new(),
        blob: String::new(),
        lineno: 0,
        hunk: false,
        isnew: false,
        enc: false,
        yaml: false,
        fix: false,
        prev: String::new(),
    };
    if let Some(stdout) = child.stdout.take() {
        for raw in BufReader::new(stdout).split(b'\n') {
            // a diff read in part is not a diff judged
            let Ok(raw) = raw else {
                return fault("git diff-tree could not be read");
            };
            awk.feed(&String::from_utf8_lossy(&raw), &s);
        }
    }
    let ok = child.wait().map(|st| st.success()).unwrap_or(false);
    if !ok {
        return fault("git diff-tree failed");
    }
    awk.endfile();
    Ok(awk.res)
}

fn scan_push(stdin: &str) -> Result<bool, Fault> {
    let gd = guard_dir();
    let cfg = load_config(&gd)?;
    let cwd = std::env::current_dir().unwrap_or_default();
    let repo = match (
        std::env::var("GITEA_REPO_USER_NAME"),
        std::env::var("GITEA_REPO_NAME"),
    ) {
        (Ok(u), Ok(n)) if !u.is_empty() && !n.is_empty() => format!("{u}/{n}"),
        _ => {
            let p = cwd.to_string_lossy().into_owned();
            let tail = p
                .rfind("/repositories/")
                .map(|i| &p[i + "/repositories/".len()..])
                .unwrap_or(&p);
            tail.strip_suffix(".git").unwrap_or(tail).to_string()
        }
    };
    // tr -c 'A-Za-z0-9._/-' '_': every other BYTE becomes an underscore
    let repo: String = repo
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'/' | b'-') {
                b as char
            } else {
                '_'
            }
        })
        .collect();
    let repo_lc = repo.to_ascii_lowercase();
    let ts = utc_now();
    let allow_sha = match std::fs::read_to_string(format!("{gd}/{}", cfg.allow_sha_file)) {
        Ok(t) => t,
        Err(_) => return fault(format!("{} is missing or unreadable", cfg.allow_sha_file)),
    };
    // a declared commit is one whole line, byte for byte
    let declared: HashSet<&str> = allow_sha.split('\n').collect();
    let moved_file = "moved-from.list";
    // the repositories directory (owner/repo.git below it); the hook runs inside <root>/<owner>/<repo>.git
    let root = std::env::var("GUARD_REPO_ROOT")
        .ok()
        .filter(|r| !r.is_empty())
        .unwrap_or_else(|| {
            let phys = cwd.canonicalize().unwrap_or(cwd.clone());
            phys.parent()
                .and_then(Path::parent)
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default()
        });
    let cx = Context {
        cfg: &cfg,
        ts: &ts,
        repo: &repo,
    };
    let mut bad = false;
    for update in read_updates(stdin) {
        if update.new == ZERO {
            continue;
        }
        let Some(tip) = git::verify_commit(&update.new) else {
            return fault(format!(
                "the pushed object {} is not a readable commit",
                update.new
            ));
        };
        let Some(commits) = git::stdout(&["rev-list", &tip, "--not", "--all"]) else {
            return fault("git rev-list failed");
        };
        // declared commits skip the scan
        let todo: Vec<&str> = commits.lines().filter(|c| !declared.contains(c)).collect();
        if todo.is_empty() {
            continue;
        }
        let mut todo_text = todo.join("\n");
        todo_text.push('\n');
        let allow_text =
            git::stdout(&["show", &format!("{tip}:{}", cfg.repo_allow_file)]).unwrap_or_default();
        let allow = Allow::parse(&allow_text);
        // moved history: the blobs the pinned declared sources hold are collected first, and their
        // lines are not read again (their file names are)
        let mut known = HashSet::new();
        let wiki = std::env::var("GITEA_REPO_IS_WIKI").is_ok_and(|w| w == "true");
        if !wiki {
            if let Ok(list) = std::fs::read_to_string(format!("{gd}/{moved_file}")) {
                for line in list.split('\n') {
                    let f: Vec<&str> = fields(line).collect();
                    if f.len() != 3 || f[0] != repo_lc || f[1] == repo_lc {
                        continue;
                    }
                    let (src, at) = (f[1], f[2]);
                    if !valid_source(src) || !valid_commit_id(at) {
                        continue;
                    }
                    let git_dir = format!("{root}/{src}.git");
                    if !Path::new(&git_dir).is_dir() {
                        continue;
                    }
                    // read the source's own storage (quarantine, alternates, namespace and replace
                    // refs of this push ignored), only the history of the pinned commit
                    let source = |args: &[&str]| {
                        let mut c = Command::new("git");
                        c.arg(format!("--git-dir={git_dir}")).args(args);
                        for v in [
                            "GIT_DIR",
                            "GIT_OBJECT_DIRECTORY",
                            "GIT_ALTERNATE_OBJECT_DIRECTORIES",
                            "GIT_QUARANTINE_PATH",
                            "GIT_COMMON_DIR",
                            "GIT_NAMESPACE",
                        ] {
                            c.env_remove(v);
                        }
                        c.env("GIT_NO_REPLACE_OBJECTS", "1")
                            .stdin(Stdio::null())
                            .stderr(Stdio::null())
                            .output()
                            .ok()
                    };
                    let kind = source(&["cat-file", "-t", at]).map(|o| {
                        String::from_utf8_lossy(&o.stdout)
                            .trim_end_matches('\n')
                            .to_string()
                    });
                    if kind.as_deref() != Some("commit") {
                        continue;
                    }
                    if let Some(o) = source(&["rev-list", "--objects", at]) {
                        for l in String::from_utf8_lossy(&o.stdout).lines() {
                            if let Some(id) = l.split_whitespace().next() {
                                known.insert(id.to_string());
                            }
                        }
                    }
                }
            }
        }
        let result = scan(&cx, &allow, &known, &todo_text)?;
        if !result.moved.is_empty() {
            eprintln!(
                "secret-scan: {} files of the moved history are already in the declared source and were not read again (moved_from; new or changed lines are still scanned).",
                result.moved.lines().count()
            );
            append_log(&gd, &cfg.findings_log, &result.moved);
        }
        if !result.out.is_empty() {
            eprint!("{}", result.out);
            // best effort: a log that cannot be written never changes the verdict
            if !result.log.is_empty() {
                append_log(&gd, &cfg.findings_log, &result.log);
            }
            if result.rej {
                eprintln!(
                    "REJECTED {}: possible secret in a new commit (the matched text is never printed; fix every REJECT line above in one go, WARN lines do not block). Ways out are listed per finding; class strict (keys) is waived only by the inline marker, never by .push-guard-allow.",
                    update.name
                );
                bad = true;
            } else {
                eprintln!("secret-scan: only WARN findings, the push is accepted; the class of a WARN finding is not enforced yet.");
            }
        }
    }
    Ok(bad)
}

fn append_log(gd: &str, name: &str, text: &str) {
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(format!("{gd}/{name}"))
    {
        let _ = f.write_all(text.as_bytes());
    }
}

/// `^[a-z0-9_-][a-z0-9_.-]*/[a-z0-9_-][a-z0-9_.-]*$`: a component never starts with a dot, so
/// there is no `..`.
fn valid_source(src: &str) -> bool {
    let ok_first = |c: char| matches!(c, 'a'..='z' | '0'..='9' | '_' | '-');
    let ok_rest = |c: char| ok_first(c) || c == '.';
    let mut parts = src.split('/');
    let (Some(a), Some(b), None) = (parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    [a, b]
        .iter()
        .all(|p| p.chars().next().is_some_and(ok_first) && p.chars().all(ok_rest))
}

/// a full commit id: 40 or 64 lower-case hex digits
fn valid_commit_id(s: &str) -> bool {
    matches!(s.len(), 40 | 64)
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// `date -u +%Y-%m-%dT%H:%M:%SZ`
fn utc_now() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0) as i64;
    let (days, rem) = (secs.div_euclid(86400), secs.rem_euclid(86400));
    // civil from days (Howard Hinnant)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_source_name_is_strict() {
        assert!(valid_source("org/src") && valid_source("a_b-1/c.d"));
        for bad in [
            "org/../x",
            "../x/y",
            "org/.hidden",
            "ORG/src",
            "org/src/x",
            "org/sr c",
            "src",
            "",
        ] {
            assert!(!valid_source(bad), "{bad}");
        }
    }

    #[test]
    fn a_pin_is_a_full_commit_id() {
        assert!(valid_commit_id(&"a".repeat(40)) && valid_commit_id(&"0".repeat(64)));
        assert!(!valid_commit_id(&"a".repeat(12)) && !valid_commit_id(&"A".repeat(40)));
    }

    #[test]
    fn globs_cross_slashes_only_with_two_stars() {
        assert!(glob("app/*.txt").is_match("app/a.txt"));
        assert!(!glob("app/*.txt").is_match("app/x/a.txt"));
        assert!(glob("app/**").is_match("app/x/y"));
        assert!(glob("a?c").is_match("abc") && !glob("a?c").is_match("a/c"));
        assert!(!glob("a?c").is_match("a\u{e9}c") && glob("a*c").is_match("a\u{e9}c"));
        assert!(glob("cfg/.env").is_match("cfg/.env") && !glob("cfg/.env").is_match("cfg/xenv"));
    }

    #[test]
    fn the_expression_of_a_rule_line_is_what_follows_two_fields() {
        assert_eq!(strip_two_fields("id strict a b  c"), "a b  c");
        assert_eq!(strip_two_fields("id\tstrict x"), "id\tstrict x");
    }

    #[test]
    fn the_timestamp_has_the_shape_of_date_u() {
        let t = utc_now();
        assert_eq!(t.len(), 20);
        assert!(t.ends_with('Z') && t.as_bytes()[10] == b'T');
    }
}
