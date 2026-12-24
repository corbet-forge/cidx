// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! Everything the history of a revision and of its refs publishes, one line at a time: the lines
//! each commit added (also a merge commit's own), every path it added or changed, its message,
//! author and committer, and the names and tag objects of the refs.
//!
//! The objects themselves are read (`git cat-file`), not the text of a patch: no byte of a file,
//! no attribute and no diff setting can change what is seen. A blob is streamed; of the version
//! before it only one number per line is held.

use std::collections::hash_map::RandomState;
use std::collections::HashMap;
use std::hash::BuildHasher;
use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use crate::rules::{ConfigError, Res};
use crate::scan::{readable, BINARY_PROBE};

/// A line that follows one with this text is not the same line as one that does not (the
/// inline waiver of the secret rules).
pub const MARKER: &str = "push-guard: allow";

/// What one [`Item`] shows.
#[derive(Debug, Clone, Copy)]
pub enum What<'a> {
    /// A path the commit added or changed.
    Path,
    /// A line the commit added, or a line of its message, author, tag or ref name.
    Line {
        number: usize,
        text: &'a str,
        previous: &'a str,
    },
}

#[derive(Debug, Clone, Copy)]
pub struct Item<'a> {
    /// The position of the commit, 0 = newest.
    pub index: usize,
    /// The full id of the commit.
    pub commit: &'a str,
    /// Its author date, as `%aI`.
    pub date: &'a str,
    /// The file, or `<message>`, `<author>`, `<committer>`, `<tag>`, `<ref>`, `<blob>` (the content of a blob a ref names).
    pub path: &'a str,
    /// The path is not a file of the repository.
    pub meta: bool,
    pub what: What<'a>,
}

/// Branch or tag: object id and full name.
pub type Ref = (String, String);

type Visit<'v> = dyn FnMut(&Item<'_>) -> Res<()> + 'v;

fn command(repo: &str) -> Command {
    let mut command = Command::new("git");
    // replace refs are never pushed, so they must not stand in for what is; the limits keep
    // git's own caches small
    command.args([
        "--no-replace-objects",
        "-c",
        "core.deltaBaseCacheLimit=16m",
        "-c",
        "core.packedGitLimit=128m",
        "-c",
        "core.packedGitWindowSize=16m",
        "-C",
        repo,
    ]);
    command
}

fn failed(what: &str, e: impl std::fmt::Display) -> ConfigError {
    ConfigError(format!("{what}: {e}"))
}

fn output(repo: &str, args: &[&str]) -> Res<String> {
    let out = command(repo)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| failed("cannot run git", e))?;
    if !out.status.success() {
        return Err(ConfigError(format!(
            "git {} failed in {repo}: {}",
            args[0],
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// A git command that reads `lines` on its standard input while its output is read.
fn fed(repo: &str, args: &[&str], lines: Vec<String>) -> Res<(Child, BufReader<ChildStdout>)> {
    let mut child = command(repo)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| failed("cannot run git", e))?;
    let mut stdin = child.stdin.take().expect("piped stdin");
    std::thread::spawn(move || {
        for line in lines {
            if writeln!(stdin, "{line}").is_err() {
                break;
            }
        }
    });
    let stdout = BufReader::new(child.stdout.take().expect("piped stdout"));
    Ok((child, stdout))
}

fn finish(mut child: Child, what: &str) -> Res<()> {
    let status = child.wait().map_err(|e| failed(what, e))?;
    if status.success() {
        Ok(())
    } else {
        Err(failed(what, status))
    }
}

/// One `git cat-file --batch` process.
pub struct Objects {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl Objects {
    pub fn open(repo: &str) -> Res<Objects> {
        let mut child = command(repo)
            .args(["cat-file", "--batch"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| failed("cannot run git", e))?;
        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = BufReader::new(child.stdout.take().expect("piped stdout"));
        Ok(Objects {
            child,
            stdin,
            stdout,
        })
    }

    /// Hands the kind and the content of one object to `read`; what it leaves is skipped.
    pub fn with<T>(
        &mut self,
        id: &str,
        read: impl FnOnce(&str, u64, &mut dyn BufRead) -> Res<T>,
    ) -> Res<T> {
        let lost = |e: std::io::Error| failed("git cat-file", e);
        writeln!(self.stdin, "{id}").map_err(lost)?;
        self.stdin.flush().map_err(lost)?;
        let mut header = String::new();
        self.stdout.read_line(&mut header).map_err(lost)?;
        let fields: Vec<&str> = header.split_whitespace().collect();
        let (kind, size) = match fields[..] {
            [_, kind, size] => (kind.to_string(), size.parse::<u64>().ok()),
            _ => (String::new(), None),
        };
        let Some(size) = size else {
            return Err(ConfigError(format!("git cat-file has no object {id}")));
        };
        let mut content = (&mut self.stdout).take(size);
        let result = read(&kind, size, &mut content);
        std::io::copy(&mut content, &mut std::io::sink()).map_err(lost)?;
        if content.limit() != 0 {
            return Err(ConfigError(format!("git cat-file ended early at {id}")));
        }
        self.stdout.read_exact(&mut [0u8; 1]).map_err(lost)?;
        result
    }

    fn whole(&mut self, id: &str) -> Res<(String, String)> {
        self.with(id, |kind, _, content| {
            let mut data = Vec::new();
            content
                .read_to_end(&mut data)
                .map_err(|e| failed("git cat-file", e))?;
            Ok((
                kind.to_string(),
                String::from_utf8_lossy(&data).into_owned(),
            ))
        })
    }
}

impl Drop for Objects {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Calls `line` for every line of a blob, without its line feed; for a binary one, for every readable string of it.
fn lines(objects: &mut Objects, id: &str, mut line: impl FnMut(&[u8]) -> Res<()>) -> Res<()> {
    objects.with(id, |_, size, content| {
        let lost = |e: std::io::Error| failed("git cat-file", e);
        let mut head = vec![0u8; size.min(BINARY_PROBE as u64) as usize];
        content.read_exact(&mut head).map_err(lost)?;
        let binary = head.contains(&0);
        let mut all = BufReader::new(head.as_slice().chain(content));
        let mut buffer = Vec::new();
        loop {
            buffer.clear();
            if all.read_until(b'\n', &mut buffer).map_err(lost)? == 0 {
                return Ok(());
            }
            if binary {
                for text in readable(&buffer) {
                    line(text.as_bytes())?;
                }
            } else {
                line(buffer.strip_suffix(b"\n").unwrap_or(&buffer))?;
            }
        }
    })
}

fn has_marker(line: &[u8]) -> bool {
    line.windows(MARKER.len()).any(|w| w == MARKER.as_bytes())
}

/// The lines of the versions before: how often each one occurs in the parent that has it most.
fn before(objects: &mut Objects, ids: &[&str], hasher: &RandomState) -> Res<HashMap<u64, u32>> {
    let mut most: HashMap<u64, u32> = HashMap::new();
    for id in ids {
        let mut counts: HashMap<u64, u32> = HashMap::new();
        let mut marked = false;
        lines(objects, id, |line| {
            *counts.entry(hasher.hash_one((marked, line))).or_default() += 1;
            marked = has_marker(line);
            Ok(())
        })?;
        for (line, count) in counts {
            let seen = most.entry(line).or_default();
            *seen = (*seen).max(count);
        }
    }
    Ok(most)
}

struct Commit {
    id: String,
    date: String,
}

/// The lines of one meta text, each as an [`Item`].
fn text_items<'t>(
    index: usize,
    commit: &Commit,
    path: &str,
    text: impl Iterator<Item = &'t str>,
    visit: &mut Visit<'_>,
) -> Res<()> {
    let mut previous = "";
    for (number, line) in text.enumerate() {
        visit(&Item {
            index,
            commit: &commit.id,
            date: &commit.date,
            path,
            meta: true,
            what: What::Line {
                number: number + 1,
                text: line,
                previous,
            },
        })?;
        previous = line;
    }
    Ok(())
}

/// `Name <email>` of an author, committer or tagger line, without time and zone.
fn identity(value: &str) -> &str {
    value.rsplitn(3, ' ').nth(2).unwrap_or(value)
}

/// The headers and the message of a commit or tag object.
fn object_items(
    index: usize,
    commit: &Commit,
    object: &str,
    content: &str,
    visit: &mut Visit<'_>,
) -> Res<()> {
    let (head, message) = content.split_once("\n\n").unwrap_or((content, ""));
    let mut headers: Vec<(&str, Vec<&str>)> = Vec::new();
    for line in head.lines() {
        match (line.strip_prefix(' '), headers.last_mut()) {
            (Some(more), Some((_, values))) => values.push(more),
            _ => {
                let (key, value) = line.split_once(' ').unwrap_or((line, ""));
                headers.push((key, vec![value]));
            }
        }
    }
    for (key, values) in headers {
        match key {
            // ids, and signatures: nothing a person wrote
            "tree" | "parent" | "object" | "type" | "encoding" | "gpgsig" | "gpgsig-sha256" => {}
            "author" | "committer" | "tagger" => {
                let path = format!("<{key}>");
                let who = values.first().copied().map(identity);
                text_items(index, commit, &path, who.into_iter(), visit)?;
            }
            // a merged tag travels inside the commit
            "mergetag" => object_items(index, commit, "<tag>", &values.join("\n"), visit)?,
            "tag" => text_items(index, commit, "<tag>", values.into_iter(), visit)?,
            _ => text_items(index, commit, "<header>", values.into_iter(), visit)?,
        }
    }
    text_items(index, commit, object, message.lines(), visit)
}

struct Target {
    name: Option<String>,
    id: String,
    kind: String,
    tags: Vec<String>,
}

/// Follows tag objects to what they name.
fn target(objects: &mut Objects, id: &str, name: Option<String>) -> Res<Target> {
    let mut id = id.to_string();
    let mut tags = Vec::new();
    loop {
        let (kind, content) = objects.whole(&id)?;
        if kind != "tag" {
            return Ok(Target {
                name,
                id,
                kind,
                tags,
            });
        }
        let next = content
            .lines()
            .next()
            .and_then(|l| l.strip_prefix("object "))
            .ok_or_else(|| ConfigError(format!("the tag {id} names no object")))?
            .to_string();
        tags.push(content);
        id = next;
    }
}

fn object_id(repo: &str, rev: &str, kind: &str) -> Res<String> {
    let spec = format!("{rev}^{{{kind}}}");
    let out = output(repo, &["rev-parse", "--verify", "--end-of-options", &spec])?;
    Ok(out.trim().to_string())
}

/// The branches and tags whose commits are all part of `rev`.
pub fn refs_within(repo: &str, rev: &str) -> Res<Vec<Ref>> {
    let commit = object_id(repo, rev, "commit")?;
    let listing = output(
        repo,
        &[
            "for-each-ref",
            "--format=%(objectname) %(refname)",
            &format!("--merged={commit}"),
            "refs/heads",
            "refs/tags",
        ],
    )?;
    parse_refs(&listing, "git for-each-ref")
}

/// Lines of `<object id> <ref name>`.
pub fn parse_refs(text: &str, origin: &str) -> Res<Vec<Ref>> {
    text.lines()
        .filter(|line| !line.trim().is_empty())
        .map(|line| {
            line.split_once(' ')
                .filter(|(id, name)| {
                    matches!(id.len(), 40 | 64)
                        && id.bytes().all(|b| b.is_ascii_hexdigit())
                        && name.starts_with("refs/")
                })
                .map(|(id, name)| (id.to_string(), name.to_string()))
                .ok_or_else(|| {
                    ConfigError(format!("{origin}: expected '<object id> <ref name>' lines"))
                })
        })
        .collect()
}

/// Walks everything `rev` and `refs` reach and hands it to `visit`. Returns the number of
/// commits.
pub fn walk(repo: &str, rev: &str, refs: &[Ref], visit: &mut Visit<'_>) -> Res<usize> {
    walk_since(repo, rev, refs, &[], visit)
}

/// [`walk`], less the commits that one of `not` reaches: what is added to a place that has those.
/// A tag, a ref name and a tagged tree or blob of `refs` are read whatever `not` says, so the
/// caller passes the refs that are new there.
pub fn walk_since(
    repo: &str,
    rev: &str,
    refs: &[Ref],
    not: &[String],
    visit: &mut Visit<'_>,
) -> Res<usize> {
    let mut objects = Objects::open(repo)?;
    let mut targets = vec![target(
        &mut objects,
        &object_id(repo, rev, "object")?,
        None,
    )?];
    for (id, name) in refs {
        targets.push(target(&mut objects, id, Some(name.clone()))?);
    }
    let mut tips = Vec::new();
    for t in &targets {
        match t.kind.as_str() {
            "commit" => tips.push(t.id.clone()),
            "blob" | "tree" => {}
            kind => {
                return Err(ConfigError(format!(
                    "a ref names a {kind}, whose history cannot be read"
                )))
            }
        }
    }
    for rev in not {
        tips.push(format!("^{}", object_id(repo, rev, "commit")?));
    }
    let (child, listing) = fed(
        repo,
        &[
            "rev-list",
            "--no-commit-header",
            "--format=%H %aI",
            "--stdin",
        ],
        tips,
    )?;
    let mut commits = Vec::new();
    for line in listing.lines() {
        let line = line.map_err(|e| failed("git rev-list", e))?;
        let (id, date) = line.split_once(' ').unwrap_or((&line, ""));
        commits.push(Commit {
            id: id.to_string(),
            date: date.to_string(),
        });
    }
    finish(child, "git rev-list")?;
    let index: HashMap<&str, usize> = commits
        .iter()
        .enumerate()
        .map(|(i, c)| (c.id.as_str(), i))
        .collect();

    for t in &targets {
        let at = index.get(t.id.as_str()).copied();
        let own;
        let commit = match at {
            Some(i) => &commits[i],
            None => {
                own = Commit {
                    id: t.id.clone(),
                    date: String::new(),
                };
                &own
            }
        };
        let at = at.unwrap_or(0);
        if let Some(name) = &t.name {
            text_items(at, commit, "<ref>", std::iter::once(name.as_str()), visit)?;
        }
        for tag in &t.tags {
            object_items(at, commit, "<tag>", tag, visit)?;
        }
        if t.kind == "blob" {
            let mut content = Vec::new();
            lines(&mut objects, &t.id, |line| {
                content.push(String::from_utf8_lossy(line).into_owned());
                Ok(())
            })?;
            let content = content.iter().map(String::as_str);
            // the content of a blob a ref names is no ref name: what is excused for names must not excuse it
            text_items(at, commit, "<blob>", content, visit)?;
        }
        if t.kind == "tree" {
            tree_items(repo, at, commit, &t.id, &mut objects, visit)?;
        }
    }
    for (i, commit) in commits.iter().enumerate() {
        let (_, content) = objects.whole(&commit.id)?;
        object_items(i, commit, "<message>", &content, visit)?;
    }
    files(repo, &commits, &index, &mut objects, visit)?;
    Ok(commits.len())
}

/// Every path and line of a tree a tag names: all of it is published.
fn tree_items(
    repo: &str,
    index: usize,
    commit: &Commit,
    tree: &str,
    objects: &mut Objects,
    visit: &mut Visit<'_>,
) -> Res<()> {
    let listing = output(repo, &["ls-tree", "-r", "-z", "--full-tree", tree])?;
    for record in listing.split_terminator('\0') {
        let (meta, path) = record
            .split_once('\t')
            .ok_or_else(|| ConfigError("git ls-tree returned an unexpected record".to_string()))?;
        let mut fields = meta.split_whitespace();
        let (kind, id) = (fields.nth(1), fields.next());
        let item = Item {
            index,
            commit: &commit.id,
            date: &commit.date,
            path,
            meta: false,
            what: What::Path,
        };
        visit(&item)?;
        let (Some("blob"), Some(id)) = (kind, id) else {
            continue;
        };
        let mut previous = String::new();
        let mut number = 0;
        lines(objects, id, |line| {
            number += 1;
            let text = String::from_utf8_lossy(line);
            visit(&Item {
                what: What::Line {
                    number,
                    text: &text,
                    previous: &previous,
                },
                ..item
            })?;
            previous.clear();
            previous.push_str(&text);
            Ok(())
        })?;
    }
    Ok(())
}

fn token(from: &mut impl BufRead) -> Res<Option<String>> {
    let mut buffer = Vec::new();
    if from
        .read_until(0, &mut buffer)
        .map_err(|e| failed("git diff-tree", e))?
        == 0
    {
        return Ok(None);
    }
    if buffer.last() == Some(&0) {
        buffer.pop();
    }
    Ok(Some(String::from_utf8_lossy(&buffer).into_owned()))
}

/// Every path and added line. For a merge commit `-c` names the files that differ from every
/// parent, and a line counts when no parent has it.
fn files(
    repo: &str,
    commits: &[Commit],
    index: &HashMap<&str, usize>,
    objects: &mut Objects,
    visit: &mut Visit<'_>,
) -> Res<()> {
    let ids = commits.iter().map(|c| c.id.clone()).collect();
    let (child, mut changes) = fed(
        repo,
        &[
            "diff-tree",
            "--stdin",
            "-r",
            "-z",
            "-c",
            "--root",
            "--no-renames",
            "--no-abbrev",
        ],
        ids,
    )?;
    let hasher = RandomState::new();
    let zero = |id: &str| id.bytes().all(|b| b == b'0');
    let odd = || ConfigError("git diff-tree returned an unexpected record".to_string());
    let mut at = 0;
    while let Some(record) = token(&mut changes)? {
        let meta = record.trim_start_matches(':');
        let parents = record.len() - meta.len();
        if parents == 0 {
            at = *index.get(record.trim()).ok_or_else(odd)?;
            continue;
        }
        let path = token(&mut changes)?.ok_or_else(odd)?;
        let fields: Vec<&str> = meta.split_whitespace().collect();
        if fields.len() != 2 * parents + 3 {
            return Err(odd());
        }
        let (mode, new) = (fields[parents], fields[2 * parents + 1]);
        let old = &fields[parents + 1..2 * parents + 1];
        if zero(new) || old.contains(&new) {
            continue;
        }
        let commit = &commits[at];
        let item = Item {
            index: at,
            commit: &commit.id,
            date: &commit.date,
            path: &path,
            meta: false,
            what: What::Path,
        };
        visit(&item)?;
        if mode == "160000" {
            continue;
        }
        // the commit a submodule entry names is another repository's object
        let present: Vec<&str> = old
            .iter()
            .zip(&fields[..parents])
            .filter(|(id, mode)| !zero(id) && **mode != "160000")
            .map(|(id, _)| *id)
            .collect();
        let mut known = before(objects, &present, &hasher)?;
        let mut previous = String::new();
        let mut marked = false;
        let mut number = 0;
        lines(objects, new, |line| {
            number += 1;
            let added = match known.get_mut(&hasher.hash_one((marked, line))) {
                Some(left) if *left > 0 => {
                    *left -= 1;
                    false
                }
                _ => true,
            };
            marked = has_marker(line);
            let text = String::from_utf8_lossy(line);
            if added {
                visit(&Item {
                    what: What::Line {
                        number,
                        text: &text,
                        previous: &previous,
                    },
                    ..item
                })?;
            }
            previous.clear();
            previous.push_str(&text);
            Ok(())
        })?;
    }
    finish(child, "git diff-tree")
}
