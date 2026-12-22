// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! Sources of content: a directory tree, or the tree of a git revision read through
//! `git cat-file` (the working tree is never touched).

use std::fs;
use std::io::{BufRead, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use crate::rules::{ConfigError, Res};
use crate::walk::Objects;

pub type Entry = (String, Vec<u8>);

fn io_err(what: &str, path: &Path, e: std::io::Error) -> ConfigError {
    ConfigError(format!("{what} {}: {e}", path.display()))
}

/// Every file and symbolic link below `root` (a link yields the bytes of its target, links are
/// never followed), `.git` skipped.
pub fn iter_directory(root: &Path) -> Res<Vec<Entry>> {
    let mut out = Vec::new();
    walk(root, root, &mut out)?;
    Ok(out)
}

fn walk(root: &Path, dir: &Path, out: &mut Vec<Entry>) -> Res<()> {
    let listing = fs::read_dir(dir).map_err(|e| io_err("cannot read the directory", dir, e))?;
    for item in listing {
        let item = item.map_err(|e| io_err("cannot read the directory", dir, e))?;
        if item.file_name() == ".git" {
            continue;
        }
        let full = item.path();
        let meta = fs::symlink_metadata(&full).map_err(|e| io_err("cannot stat", &full, e))?;
        let rel = || {
            let rel = full.strip_prefix(root).unwrap_or(&full);
            String::from_utf8_lossy(rel.as_os_str().as_bytes()).into_owned()
        };
        if meta.file_type().is_symlink() {
            let target =
                fs::read_link(&full).map_err(|e| io_err("cannot read the link", &full, e))?;
            out.push((rel(), target.as_os_str().as_bytes().to_vec()));
        } else if meta.is_dir() {
            walk(root, &full, out)?;
        } else if meta.is_file() {
            let data = fs::read(&full).map_err(|e| io_err("cannot read", &full, e))?;
            out.push((rel(), data));
        }
    }
    Ok(())
}

pub fn git(repo: &str, args: &[&str]) -> Res<Output> {
    Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| ConfigError(format!("cannot run git: {e}")))
}

pub fn rev_exists(repo: &str, rev: &str) -> Res<bool> {
    let spec = format!("{rev}^{{commit}}");
    Ok(git(repo, &["rev-parse", "--verify", "--quiet", &spec])?
        .status
        .success())
}

/// The longest start of a file that [`git_tree_heads`] keeps.
const HEAD_BYTES: usize = 64 * 1024;
const HEAD_LINES: usize = 64;

/// The submodule entries of `rev`, as entries without content: a submodule publishes its path,
/// which no blob holds.
pub fn git_tree_links(repo: &str, rev: &str) -> Res<Vec<Entry>> {
    Ok(git_tree_list(repo, rev)?
        .into_iter()
        .filter(|(kind, _, _)| kind == "commit")
        .map(|(_, path, _)| (path, Vec::new()))
        .collect())
}

/// The submodule entries in the index under `root`, none when it is in no work tree:
/// a submodule that is not checked out is an empty directory, which a walk does not list.
pub fn index_links(root: &Path) -> Res<Vec<Entry>> {
    // a `.git` directory without a HEAD is no repository, and git would answer for one above it
    let full = fs::canonicalize(root).map_err(|e| io_err("cannot read the directory", root, e))?;
    let marks = |dir: &Path| dir.join(".git").is_file() || dir.join(".git/HEAD").is_file();
    if !full.ancestors().any(marks) {
        return Ok(Vec::new());
    }
    let repo = root.to_string_lossy();
    // the directory's own configuration may not start a program
    let args = ["-c", "core.fsmonitor=false", "ls-files", "--stage", "-z"];
    let listing = git(&repo, &args)?;
    if !listing.status.success() {
        return Err(ConfigError(format!(
            "git ls-files failed in {repo}: {}",
            String::from_utf8_lossy(&listing.stderr).trim()
        )));
    }
    Ok(listing
        .stdout
        .split(|&b| b == 0)
        .filter(|record| record.starts_with(b"160000 "))
        .filter_map(|record| {
            let tab = record.iter().position(|&b| b == b'\t')?;
            let path = String::from_utf8_lossy(&record[tab + 1..]).into_owned();
            Some((path, Vec::new()))
        })
        .collect())
}

/// Path and blob id of every blob and symbolic link of `rev`.
fn git_tree_blobs(repo: &str, rev: &str) -> Res<Vec<(String, String)>> {
    Ok(git_tree_list(repo, rev)?
        .into_iter()
        // submodules and anything that is not file content
        .filter(|(kind, _, _)| kind == "blob")
        .map(|(_, path, id)| (path, id))
        .collect())
}

/// Object type, path and id of every entry of `rev`.
fn git_tree_list(repo: &str, rev: &str) -> Res<Vec<(String, String, String)>> {
    let listing = git(repo, &["ls-tree", "-r", "-z", "--full-tree", rev])?;
    if !listing.status.success() {
        return Err(ConfigError(format!(
            "git ls-tree {rev} failed in {repo}: {}",
            String::from_utf8_lossy(&listing.stderr).trim()
        )));
    }
    let mut wanted: Vec<(String, String, String)> = Vec::new();
    for record in listing.stdout.split(|&b| b == 0) {
        if record.is_empty() {
            continue;
        }
        let tab = record
            .iter()
            .position(|&b| b == b'\t')
            .unwrap_or(record.len());
        let meta = String::from_utf8_lossy(&record[..tab]).into_owned();
        let path = record.get(tab + 1..).unwrap_or(&[]);
        let fields: Vec<&str> = meta.split_whitespace().collect();
        if fields.len() != 3 {
            return Err(ConfigError(
                "git ls-tree returned an unexpected record".to_string(),
            ));
        }
        wanted.push((
            fields[1].to_string(),
            String::from_utf8_lossy(path).into_owned(),
            fields[2].to_string(),
        ));
    }
    Ok(wanted)
}

/// The tree of `rev` in little memory: whole content where `whole` says so, else the first 64
/// lines (at most 64 KiB). A head of a file that is not UTF-8 anywhere is not UTF-8 either.
pub fn git_tree_heads(repo: &str, rev: &str, whole: impl Fn(&str) -> bool) -> Res<Vec<Entry>> {
    let mut objects = Objects::open(repo)?;
    let mut out = Vec::new();
    for (path, id) in git_tree_blobs(repo, rev)? {
        let all = whole(&path);
        let data = objects.with(&id, |_, _, content| {
            let lost = |e: std::io::Error| ConfigError(format!("git cat-file: {e}"));
            let mut kept = Vec::new();
            if all {
                content.read_to_end(&mut kept).map_err(lost)?;
                return Ok(kept);
            }
            let mut lines = 0;
            let mut text = true;
            // the unfinished character at the end of a chunk
            let mut rest: Vec<u8> = Vec::new();
            loop {
                let chunk = content.fill_buf().map_err(lost)?;
                if chunk.is_empty() {
                    break;
                }
                let taken = chunk.len();
                for &byte in chunk {
                    if lines < HEAD_LINES && kept.len() < HEAD_BYTES {
                        kept.push(byte);
                        lines += usize::from(byte == b'\n');
                    }
                }
                if text {
                    rest.extend_from_slice(chunk);
                    match std::str::from_utf8(&rest) {
                        Ok(_) => rest.clear(),
                        Err(e) if e.error_len().is_none() => {
                            rest.drain(..e.valid_up_to());
                        }
                        Err(_) => text = false,
                    }
                }
                content.consume(taken);
            }
            // cut at the byte limit, a character can be left unfinished
            if let Err(e) = std::str::from_utf8(&kept) {
                if e.error_len().is_none() {
                    kept.truncate(e.valid_up_to());
                }
            }
            if !text || !rest.is_empty() {
                kept.push(0xff);
            }
            Ok(kept)
        })?;
        out.push((path, data));
    }
    out.sort();
    Ok(out)
}

/// Every blob and symbolic link of `rev`, sorted by path.
pub fn git_tree_entries(repo: &str, rev: &str) -> Res<Vec<Entry>> {
    let wanted = git_tree_blobs(repo, rev)?;
    if wanted.is_empty() {
        return Ok(Vec::new());
    }
    let mut child = Command::new("git")
        .args(["-C", repo, "cat-file", "--batch"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| ConfigError(format!("cannot run git: {e}")))?;
    let mut stdin = child.stdin.take().expect("piped stdin");
    let mut stdout = std::io::BufReader::new(child.stdout.take().expect("piped stdout"));
    let shas: Vec<String> = wanted.iter().map(|(_, sha)| format!("{sha}\n")).collect();
    let feeder = std::thread::spawn(move || {
        for sha in shas {
            if stdin.write_all(sha.as_bytes()).is_err() {
                break;
            }
        }
    });
    let mut out: Vec<Entry> = Vec::with_capacity(wanted.len());
    let mut failure = None;
    for (path, _) in &wanted {
        let mut header = Vec::new();
        let _ = stdout.read_until(b'\n', &mut header);
        let header = String::from_utf8_lossy(&header).into_owned();
        let fields: Vec<&str> = header.split_whitespace().collect();
        let size = fields.get(2).and_then(|s| s.parse::<usize>().ok());
        let Some(size) = size.filter(|_| fields.len() == 3) else {
            failure = Some(ConfigError(format!(
                "git cat-file returned an unexpected answer for {path}"
            )));
            break;
        };
        let mut data = vec![0u8; size];
        if stdout.read_exact(&mut data).is_err() {
            failure = Some(ConfigError(format!("git cat-file ended early at {path}")));
            break;
        }
        let mut newline = [0u8; 1];
        let _ = stdout.read(&mut newline);
        out.push((path.clone(), data));
    }
    drop(stdout);
    let _ = feeder.join();
    let _ = child.wait();
    if let Some(e) = failure {
        return Err(e);
    }
    out.sort();
    Ok(out)
}
