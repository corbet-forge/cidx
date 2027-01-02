// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! `clean-copy`: a public repository `cln-<name>` holds the tools of the private `<name>` beside it, never its works.
//! A push to it is judged against that private twin: only the folders and file types its `clean.toml` names, nothing that
//! those rules keep private there, no text copied from it and no name of it. Every new commit counts, not only the last state.
//!
//! The rules come from the TWIN's default branch, so a push to the public repository cannot widen its own. A refusal
//! names the place in the pushed repository and never what was found in the twin: the message reaches whoever pushes.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use unicode_normalization::{char::is_combining_mark, UnicodeNormalization};

use crate::git::{self, read_updates, ZERO};

const PREFIX: &str = "cln-";
/// Words of the twin's works that may appear in public all the same; the file itself never leaves the twin.
const NAMES_OK: &str = "clean-names-ok.txt";
/// The only files a works folder may hold in the public repository: they keep the empty folder and explain it.
const PLACEHOLDERS: [&str; 2] = ["README.md", ".gitkeep"];
/// Text is compared in pieces of this many characters. A shorter run is shared by chance too often to prove a copy.
const PIECE: usize = 40;
/// One private piece starts at every line and at every STEP characters: a copied line of PIECE characters is always found, and so
/// is any copied run of PIECE + STEP, wherever it stands and however it is wrapped or indented.
const STEP: usize = 20;
/// The house licence as every public repository carries it. Its words are never private, wherever the twin repeats them
/// (a register of licences, the twin's own LICENSE.md).
const HOUSE: [&str; 2] = [
    include_str!("../house/LICENSE.md"),
    include_str!("../house/REUSE.toml"),
];
/// Shorter names ("a", "v2") are in every text.
const SHORTEST_NAME: usize = 3;
/// Pictures and fonts are no UTF-8; any other file that is not would hide its text (UTF-16) from this check.
const PICTURES: [&str; 10] = [
    "png", "jpg", "jpeg", "gif", "webp", "ico", "woff", "woff2", "ttf", "otf",
];

type Judged<T> = Result<T, String>;

struct Rules {
    folders: Vec<String>,
    types: Vec<String>,
    works: Vec<String>,
}

impl Rules {
    fn parse(text: &str) -> Judged<Rules> {
        let table: toml::Table = text
            .parse()
            .map_err(|_| "its clean.toml is not valid TOML".to_string())?;
        let list = |key: &str| -> Judged<Vec<String>> {
            let values = table.get(key).and_then(toml::Value::as_array);
            let items: Option<Vec<String>> = values.map(|v| {
                v.iter()
                    .filter_map(|i| i.as_str())
                    .map(|s| s.trim_matches('/').to_string())
                    .filter(|s| !s.is_empty())
                    .collect()
            });
            match items {
                // `works = []` says that there are none; without folders or types nothing could ever be public, so an
                // empty list of those is a mistake. A folder of works that was taken off the list is private as every
                // folder that `folders` does not name.
                Some(i)
                    if (!i.is_empty() || key == "works")
                        && Some(i.len()) == values.map(Vec::len) =>
                {
                    Ok(i)
                }
                _ => Err(format!("its clean.toml needs `{key}`, a list of names")),
            }
        };
        if let Some(other) = table
            .keys()
            .find(|k| !["folders", "types", "works"].contains(&k.as_str()))
        {
            return Err(format!("its clean.toml has an unknown key `{other}`"));
        }
        Ok(Rules {
            folders: list("folders")?,
            types: list("types")?,
            works: list("works")?,
        })
    }

    /// The path below the works folder that holds it.
    fn work<'a>(&self, path: &'a str) -> Option<&'a str> {
        self.works
            .iter()
            .find_map(|w| path.strip_prefix(w.as_str())?.strip_prefix('/'))
    }

    /// Why the path may not be public, or None.
    fn refusal(&self, path: &str) -> Option<&'static str> {
        let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
        if name == NAMES_OK {
            return Some("this file belongs to the private repository only");
        }
        if let Some(below) = self.work(path) {
            return (!PLACEHOLDERS.contains(&below)).then_some("a works folder stays empty here");
        }
        let inside = |f: &String| match f.as_str() {
            "." => folder.is_empty(),
            f => folder == f || folder.strip_prefix(f).is_some_and(|r| r.starts_with('/')),
        };
        if !self.folders.iter().any(inside) {
            return Some("its folder is not one of `folders` in clean.toml");
        }
        let ending = name.rsplit_once('.').map(|(_, e)| e);
        if !self
            .types
            .iter()
            .any(|t| t == name || Some(t.as_str()) == ending)
        {
            return Some("its type is not one of `types` in clean.toml");
        }
        None
    }
}

/// One file of a commit as `git ... --raw -z` lists it.
struct Entry {
    mode: String,
    blob: String,
    path: String,
}

/// The records of `--raw --no-abbrev -z`: `:<old mode> <mode> <old id> <id> <status>`, then the path as the next record.
fn entries(raw: &[u8]) -> Vec<Entry> {
    let mut found = Vec::new();
    let mut records = raw.split(|b| *b == 0);
    while let Some(record) = records.next() {
        let head = String::from_utf8_lossy(record);
        let Some(head) = head.trim_start_matches('\n').strip_prefix(':') else {
            continue;
        };
        let fields: Vec<&str> = head.split(' ').collect();
        let (Some(mode), Some(blob), Some(path)) = (fields.get(1), fields.get(3), records.next())
        else {
            continue;
        };
        found.push(Entry {
            mode: mode.to_string(),
            blob: blob.to_string(),
            path: String::from_utf8_lossy(path).into_owned(),
        });
    }
    found
}

/// Reads each blob once.
fn contents(mut git: Command, blobs: &[String], mut each: impl FnMut(&str, &[u8])) -> Judged<()> {
    let failed = || "a file could not be read".to_string();
    let mut child = git
        .args(["cat-file", "--batch"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| failed())?;
    let (stdin, stdout) = (child.stdin.take(), child.stdout.take());
    let (Some(mut stdin), Some(stdout)) = (stdin, stdout) else {
        return Err(failed());
    };
    let asked: String = blobs.iter().map(|b| format!("{b}\n")).collect();
    let writer = std::thread::spawn(move || {
        let _ = std::io::Write::write_all(&mut stdin, asked.as_bytes());
    });
    let mut stdout = BufReader::new(stdout);
    for blob in blobs {
        let mut head = String::new();
        stdout.read_line(&mut head).map_err(|_| failed())?;
        let size: usize = match head.split_whitespace().collect::<Vec<_>>()[..] {
            [_, "blob", size] => size.parse().map_err(|_| failed())?,
            _ => return Err(failed()),
        };
        let mut bytes = vec![0; size + 1];
        stdout.read_exact(&mut bytes).map_err(|_| failed())?;
        bytes.pop();
        each(blob, &bytes);
    }
    let _ = writer.join();
    match child.wait() {
        Ok(s) if s.success() => Ok(()),
        _ => Err(failed()),
    }
}

/// The words of a text with the line each stands in, as a reader takes them: neither case nor accents, nor how these are encoded, count.
fn words(text: &str) -> Vec<(String, usize)> {
    let (mut found, mut word, mut line) = (Vec::new(), String::new(), 1);
    for c in text.nfkd().filter(|c| !is_combining_mark(*c)).chain(['\n']) {
        match c {
            'ß' | 'ẞ' => word.push_str("ss"),
            c if c.is_alphanumeric() => word.extend(c.to_lowercase()),
            _ if !word.is_empty() => found.push((std::mem::take(&mut word), line)),
            _ => {}
        }
        line += usize::from(c == '\n');
    }
    found
}

fn name(text: &str) -> Vec<String> {
    words(text).into_iter().map(|(w, _)| w).collect()
}

/// The names in a path: each folder, and the file without its ending.
fn names(path: &str) -> Vec<Vec<String>> {
    let (folders, file) = path.rsplit_once('/').unwrap_or(("", path));
    let stem = match file.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => stem,
        _ => file,
    };
    let folders = folders.split('/');
    folders.chain([stem]).map(name).collect()
}

/// A piece of text: its fingerprint, its line, and whether it starts one or stands at a STEP.
struct Piece {
    print: u64,
    line: usize,
    indexed: bool,
}

/// Every piece of a text, at each character. White space of any kind and length counts as one space.
fn pieces(text: &str) -> Vec<Piece> {
    let (mut chars, mut line, mut gap, mut start) = (Vec::new(), 1, false, true);
    for c in text.chars() {
        if c.is_whitespace() {
            line += usize::from(c == '\n');
            start |= c == '\n' || c == '\r';
            gap = true;
            continue;
        }
        if std::mem::take(&mut gap) && !chars.is_empty() {
            chars.push((' ', line, false));
        }
        chars.push((c, line, std::mem::take(&mut start)));
    }
    // The fingerprint rolls from one character to the next: a private repository's whole history is millions of pieces.
    let first = (1..PIECE).fold(1, |power, _| times(power, BASE));
    let letter = |c: char| usize::from(c.is_alphanumeric());
    let (mut print, mut letters, mut found) = (0, 0, Vec::new());
    for (end, (c, ..)) in chars.iter().enumerate() {
        if let Some((gone, ..)) = end.checked_sub(PIECE).map(|at| chars[at]) {
            print = (print + PRIME - times(u64::from(gone), first)) % PRIME;
            letters -= letter(gone);
        }
        print = (times(print, BASE) + u64::from(*c)) % PRIME;
        letters += letter(*c);
        // a ruler or the edge of a table is no text
        if end + 1 >= PIECE && letters >= PIECE / 2 {
            let at = end + 1 - PIECE;
            let (_, line, start) = chars[at];
            found.push(Piece {
                print,
                line,
                indexed: start || at % STEP == 0,
            });
        }
    }
    found
}

/// The fingerprint is the piece read as a number to this base, modulo a prime (2^61 - 1) that leaves room for a sum in 64 bits.
const PRIME: u64 = (1 << 61) - 1;
const BASE: u64 = 0x0b5a_d4ce_da1c_e2a9;

fn times(a: u64, b: u64) -> u64 {
    (u128::from(a) * u128::from(b) % u128::from(PRIME)) as u64
}

fn is_picture(path: &str) -> bool {
    path.rsplit_once('.')
        .is_some_and(|(_, e)| PICTURES.contains(&e.to_lowercase().as_str()))
}

/// What the private twin holds that must stay there: every file, now or ever, at a path its own rules keep out of the public
/// repository. A folder nobody thought of is therefore private, not public. Outside the works folders, what the twin also has at a
/// public path (a file that was moved, a licence line, the word "styles") is public; a work is private wherever else it stands.
struct Twin {
    rules: Rules,
    blobs: HashSet<String>,
    /// fingerprints of the pieces of its texts
    pieces: HashSet<u64>,
    /// names of its files and folders as word sequences, by first word
    names: HashMap<String, Vec<Vec<String>>>,
    /// a refusal says which name it found: only by hand, never in the hook
    show: bool,
}

impl Twin {
    fn git(dir: &Path) -> Command {
        let mut c = Command::new("git");
        // a hook runs with the pushed repository in its environment: without this git would read that one instead of the twin
        for name in [
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_INDEX_FILE",
            "GIT_OBJECT_DIRECTORY",
            "GIT_ALTERNATE_OBJECT_DIRECTORIES",
            "GIT_QUARANTINE_PATH",
            "GIT_PREFIX",
        ] {
            c.env_remove(name);
        }
        c.arg("--no-replace-objects").arg("-C").arg(dir);
        c
    }

    fn output(dir: &Path, args: &[&str]) -> Option<Vec<u8>> {
        let out = Twin::git(dir)
            .args(args)
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        out.status.success().then_some(out.stdout)
    }

    fn read(dir: &Path) -> Judged<Twin> {
        if Twin::output(dir, &["rev-parse", "-q", "--verify", "HEAD^{commit}"]).is_none() {
            return Err("there is no private repository of the same name beside it".into());
        }
        let Some(rules) = Twin::output(dir, &["cat-file", "blob", "HEAD:clean.toml"]) else {
            return Err("the private repository has no clean.toml on its default branch".into());
        };
        let rules = Rules::parse(&String::from_utf8_lossy(&rules))
            .map_err(|e| format!("the private repository: {e}"))?;
        let allowed = Twin::output(dir, &["cat-file", "blob", &format!("HEAD:{NAMES_OK}")]);
        let allowed = String::from_utf8_lossy(&allowed.unwrap_or_default()).into_owned();
        let history = [
            "log",
            "--all",
            "-m",
            "--root",
            "--raw",
            "--no-abbrev",
            "--no-renames",
            "-z",
            "--diff-filter=ACMT",
            "--format=",
        ];
        let Some(raw) = Twin::output(dir, &history) else {
            return Err("the history of the private repository could not be read".into());
        };
        let (mut works, mut others, mut public) = (HashSet::new(), HashSet::new(), HashSet::new());
        let (mut private_names, mut other_names) = (HashSet::new(), HashSet::new());
        let mut public_names: HashSet<Vec<String>> = allowed.lines().map(name).collect();
        for folder in &rules.folders {
            public_names.extend(folder.split('/').map(name));
        }
        public_names.extend(PLACEHOLDERS.iter().flat_map(|p| names(p)));
        for entry in entries(&raw) {
            // a submodule's id is a commit, not a file
            if entry.path == NAMES_OK || entry.mode == "160000" {
                continue;
            }
            if rules.refusal(&entry.path).is_none() {
                public_names.extend(names(&entry.path));
                public.insert(entry.blob);
            } else if let Some(below) = rules.work(&entry.path) {
                private_names.extend(names(below));
                works.insert(entry.blob);
            } else {
                // the machinery's own paths (`.ci`, `.gitattributes`) are named alike in every repository
                if !entry.path.starts_with('.') {
                    other_names.extend(names(&entry.path));
                }
                others.insert(entry.blob);
            }
        }
        others.retain(|b| !public.contains(b));
        let mut twin = Twin {
            rules,
            blobs: works.union(&others).cloned().collect(),
            pieces: HashSet::new(),
            names: HashMap::new(),
            show: false,
        };
        let ok_names: HashSet<Vec<String>> = allowed.lines().map(name).collect();
        private_names.retain(|n| !ok_names.contains(n) && n != &name("README"));
        private_names.extend(other_names.difference(&public_names).cloned());
        for name in private_names {
            let length: usize = name.iter().map(|w| w.chars().count()).sum();
            let number = name.iter().all(|w| w.chars().all(|c| c.is_ascii_digit()));
            if length >= SHORTEST_NAME && !number {
                twin.names.entry(name[0].clone()).or_default().push(name);
            }
        }
        // the order matters: first the texts outside the works, less what is public, then the works
        let (mut empty, mut found) = (Vec::new(), HashSet::new());
        for (blobs, private) in [(others, true), (public, false), (works, true)] {
            let blobs: Vec<String> = blobs.into_iter().collect();
            contents(Twin::git(dir), &blobs, |blob, bytes| {
                if bytes.is_empty() {
                    empty.push(blob.to_string());
                }
                // an old text that is not UTF-8 is read as Latin-1
                let text = match std::str::from_utf8(bytes) {
                    Ok(text) => text.to_string(),
                    Err(_) => bytes.iter().map(|b| *b as char).collect(),
                };
                for piece in pieces(&text) {
                    if !private {
                        found.remove(&piece.print);
                    } else if piece.indexed {
                        found.insert(piece.print);
                    }
                }
            })
            .map_err(|e| format!("the private repository: {e}"))?;
        }
        for text in allowed.lines().chain(HOUSE) {
            for piece in pieces(text) {
                found.remove(&piece.print);
            }
        }
        twin.pieces = found;
        for blob in empty {
            twin.blobs.remove(&blob);
        }
        Ok(twin)
    }

    /// What of the private repository stands in a text, by line.
    fn found_in(&self, text: &str) -> BTreeMap<usize, String> {
        let mut found = self.copied_in(text);
        let text = words(text);
        for (i, (first, line)) in text.iter().enumerate() {
            let here = |n: &&Vec<String>| {
                let rest = text[i..].iter().map(|(w, _)| w);
                n.len() <= text.len() - i && n.iter().zip(rest).all(|(a, b)| a == b)
            };
            let same_start = self.names.get(first).into_iter().flatten();
            if let Some(name) = same_start.filter(here).max_by_key(|n| n.len()) {
                found.entry(*line).or_insert_with(|| match self.show {
                    true => format!("a name of the private repository ({})", name.join(" ")),
                    false => "a name of the private repository".into(),
                });
            }
        }
        found
    }

    fn copied_in(&self, text: &str) -> BTreeMap<usize, String> {
        let copied = pieces(text)
            .into_iter()
            .filter(|p| self.pieces.contains(&p.print));
        copied
            .map(|p| (p.line, "a text of the private repository".to_string()))
            .collect()
    }

    /// The same for a path or the name of a branch.
    fn found_in_name(&self, text: &str) -> Option<String> {
        self.found_in(text).into_values().next()
    }

    /// The findings of the given commits (one id per line) of the repository in the working directory.
    fn judge(&self, commits: &str) -> Judged<Vec<String>> {
        let mut findings = Vec::new();
        let failed = |what: &str| format!("git could not read {what} of the push");
        let log = git::stdout_with_input(
            &[
                "log",
                "--no-walk=unsorted",
                "--stdin",
                "-z",
                "--format=%H%n%B",
            ],
            commits.to_string(),
        )
        .ok_or_else(|| failed("the messages"))?;
        for record in log.split('\0') {
            let (id, message) = record.split_once('\n').unwrap_or((record, ""));
            let short = id.get(..12).unwrap_or(id);
            for (line, found) in self.found_in(message) {
                findings.push(format!(
                    "commit {short}, line {line} of its message: {found}"
                ));
            }
        }
        let raw = git::spawn_with_input(
            &[
                "diff-tree",
                "--stdin",
                "-r",
                "-m",
                "--root",
                "--raw",
                "--no-abbrev",
                "--no-renames",
                "-z",
                "--diff-filter=ACMT",
                "--no-commit-id",
            ],
            commits.to_string(),
        )
        .and_then(|c| c.wait_with_output().ok())
        .filter(|o| o.status.success())
        .ok_or_else(|| failed("the files"))?;
        let mut paths: HashMap<String, String> = HashMap::new();
        let mut seen = HashSet::new();
        for e in entries(&raw.stdout) {
            if !seen.insert((e.path.clone(), e.blob.clone())) {
                continue;
            }
            let shown = git::printable(&e.path);
            // no name of a work stands in a refusal: a path that holds one is not repeated
            if let Some(found) = self.found_in_name(&e.path) {
                findings.push(match self.show {
                    true => format!("{shown}: {found}"),
                    false => format!("a path of {} characters: {found}", e.path.chars().count()),
                });
                continue;
            }
            if !matches!(e.mode.as_str(), "100644" | "100755") {
                findings.push(format!("{shown}: a symbolic link or submodule"));
                continue;
            }
            if let Some(why) = self.rules.refusal(&e.path) {
                findings.push(format!("{shown}: {why}"));
            } else if self.blobs.contains(&e.blob) {
                findings.push(format!(
                    "{shown}: the same file is or was private in the other repository"
                ));
            } else {
                // of two places with the same bytes the one that is no picture is asked for a text
                let place = paths.entry(e.blob).or_insert_with(|| shown.clone());
                if is_picture(place) {
                    *place = shown;
                }
            }
        }
        let blobs: Vec<String> = paths.keys().cloned().collect();
        contents(git::command(&[]), &blobs, |blob, bytes| {
            let Some(path) = paths.get(blob) else {
                return;
            };
            // UTF-16 is often valid UTF-8 too, full of control characters
            let odd = |c: char| c.is_control() && !"\n\r\t\x0c\x1b".contains(c);
            let text = std::str::from_utf8(bytes).ok().filter(|t| !t.contains(odd));
            let found = match text {
                Some(t) if t.starts_with("version https://git-lfs.github.com/spec/") => {
                    findings.push(format!("{path}: a file in Git LFS"));
                    return;
                }
                Some(text) => self.found_in(text),
                // a picture carries text in its description; a short name is there by chance
                None if is_picture(path) => self.copied_in(&String::from_utf8_lossy(bytes)),
                None => {
                    findings.push(format!("{path}: not a UTF-8 text, and no picture or font"));
                    return;
                }
            };
            for (line, found) in found {
                findings.push(format!("{path}:{line}: {found}"));
            }
        })
        .map_err(|_| failed("a file"))?;
        findings.sort();
        findings.dedup();
        Ok(findings)
    }

    /// An annotated tag carries text of its own: judge it and return what it points at.
    fn judge_tag(&self, id: &str, findings: &mut Vec<String>) -> Judged<String> {
        let kind = git::stdout(&["cat-file", "-t", id]).ok_or("git could not read the push")?;
        match kind.trim_end() {
            "commit" => Ok(id.to_string()),
            "tag" => {
                let text =
                    git::stdout(&["cat-file", "tag", id]).ok_or("git could not read a tag")?;
                if let Some(found) = self.found_in_name(&text) {
                    findings.push(format!("the tag's text: {found}"));
                }
                let target = text
                    .lines()
                    .find_map(|l| l.strip_prefix("object "))
                    .ok_or("git could not read a tag")?;
                self.judge_tag(target, findings)
            }
            _ => Err("a ref that points at no commit".into()),
        }
    }
}

fn report(findings: &[String]) -> i32 {
    if findings.is_empty() {
        return 0;
    }
    eprintln!("REJECTED by clean-copy: this public repository must hold nothing of its private twin's content:");
    for finding in findings {
        eprintln!("  {finding}");
    }
    eprintln!("Take it out of EVERY new commit (rewrite them; a later commit that removes it is not enough). A common word may be listed in {NAMES_OK} of the private repository.");
    1
}

fn refused(why: &str) -> i32 {
    eprintln!("REJECTED by clean-copy: {why}; the push is refused because it cannot be judged.");
    1
}

/// The hook: decides for itself whether the repository is a public twin; every other repository passes.
pub fn run(stdin: &str) -> i32 {
    // `refs/replace/*` could show this check another commit than the one that is published
    std::env::set_var("GIT_NO_REPLACE_OBJECTS", "1");
    let Some(dir) = git::stdout(&["rev-parse", "--absolute-git-dir"]) else {
        return refused("git does not know this repository");
    };
    let dir = PathBuf::from(dir.trim_end_matches('\n'));
    let name = dir.file_name().map(|n| n.to_string_lossy().into_owned());
    let name = name.unwrap_or_default();
    let name = name.strip_suffix(".git").unwrap_or(&name);
    let Some(private) = name.strip_prefix(PREFIX) else {
        return 0;
    };
    let updates: Vec<_> = read_updates(stdin)
        .into_iter()
        .filter(|u| u.new != ZERO)
        .collect();
    if updates.is_empty() {
        return 0;
    }
    if private.ends_with(".wiki") {
        eprintln!("REJECTED by clean-copy: a public twin has no wiki; write into its files.");
        return 1;
    }
    let twin = match Twin::read(&dir.with_file_name(format!("{private}.git"))) {
        Ok(twin) => twin,
        Err(why) => return refused(&why),
    };
    let mut findings = Vec::new();
    for update in updates {
        if let Some(found) = twin.found_in_name(update.name.trim_start_matches("refs/")) {
            findings.push(format!("the name of a branch or tag: {found}"));
        }
        let judged = twin
            .judge_tag(&update.new, &mut findings)
            .and_then(|tip| {
                git::stdout(&["rev-list", &tip, "--not", "--all"])
                    .ok_or_else(|| "git could not list the new commits".into())
            })
            .and_then(|new| {
                if new.is_empty() {
                    Ok(Vec::new())
                } else {
                    twin.judge(&new)
                }
            });
        match judged {
            Ok(more) => findings.extend(more),
            Err(why) => return refused(&why),
        }
    }
    report(&findings)
}

/// `cidx-guard clean-copy --twin DIR [--repo DIR] [--show] [REV]`: the same judgement by hand, over the whole history of REV
/// (default HEAD), before any public repository exists. `--show` prints the private names it found.
pub fn by_hand(args: &[String]) -> i32 {
    let (mut twin, mut repo, mut rev, mut show) = (None, None, None, false);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let slot = match a.as_str() {
            "--twin" => &mut twin,
            "--repo" => &mut repo,
            "--show" => {
                show = true;
                continue;
            }
            r if !r.starts_with('-') => {
                rev = Some(r.to_string());
                continue;
            }
            _ => return usage(),
        };
        match it.next() {
            Some(v) => *slot = Some(v.clone()),
            None => return usage(),
        }
    }
    let Some(twin) = twin.and_then(|t| Path::new(&t).canonicalize().ok()) else {
        return usage();
    };
    if repo.is_some_and(|r| std::env::set_current_dir(r).is_err()) {
        return usage();
    }
    let rev = rev.unwrap_or_else(|| "HEAD".into());
    let judged = Twin::read(&twin).and_then(|mut twin| {
        twin.show = show;
        let commits = git::stdout(&["rev-list", &rev, "--"])
            .filter(|c| !c.is_empty())
            .ok_or("no such revision")?;
        let findings = twin.judge(&commits)?;
        Ok((commits.lines().count(), findings))
    });
    match judged {
        Ok((commits, findings)) if findings.is_empty() => {
            println!(
                "clean-copy: {commits} commits judged, nothing of the private repository found"
            );
            0
        }
        Ok((_, findings)) => report(&findings),
        Err(why) => refused(&why),
    }
}

fn usage() -> i32 {
    eprintln!(
        "usage: cidx-guard clean-copy --twin PRIVATE_REPOSITORY [--repo PUBLIC_REPOSITORY] [--show] [REV]"
    );
    2
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A piece has the same fingerprint wherever it stands, and another text has another one.
    #[test]
    fn a_fingerprint_does_not_depend_on_the_place() {
        let copied = "Ein Satz, der überall denselben Abdruck hat, wo er auch steht.";
        let prints = |text: &str| -> Vec<u64> { pieces(text).iter().map(|p| p.print).collect() };
        let alone = prints(copied);
        assert_eq!(alone.len(), copied.chars().count() + 1 - PIECE);
        assert_eq!(alone.iter().collect::<HashSet<_>>().len(), alone.len());
        let within = prints(&format!("{}\n  {copied} und weiter", "x9 ".repeat(100)));
        assert!(within.windows(alone.len()).any(|w| w == alone));
    }
}
