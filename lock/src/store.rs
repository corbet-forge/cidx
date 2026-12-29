//! What lies at the forge for one locked folder: the Git reference `refs/cflk/<number>`, a commit without parent and without history, with
//!
//!   h                    the head: where the folder belongs, its branches, the list of its blocks (locked)
//!   b/<name>.<part>      a block: a Git pack with new commits, trees and small files (locked, cut into parts of 48 MiB)
//!   l/<xx>/<rest>        a big file: the Git LFS note that names its locked form; the path is a keyed hash, so it says nothing
//!
//! A new state is a new commit that names the old blocks again and the new ones; blocks that were packed anew are no longer named, and the forge's
//! own tidying frees them. Only new things travel: the reference is fetched without big blobs, and when it is pushed the old commit is marked
//! as "shallow", which makes git leave out everything that the old commit names (without the mark git sends it all again).

use crate::{
    git::{self, Repo},
    keys::KeyServer,
    seal,
};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{IsTerminal, Read},
    path::{Path, PathBuf},
    process::{Child, ChildStdout, Stdio},
};

pub const PART: u64 = 48 << 20; // GitHub takes no file above 100 MiB, and warns above 50

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Block {
    pub name: String,
    pub parts: u32,
    pub bytes: u64,
    /// The commits the branches stood at after this block: everything they reach is in this block and those before it.
    pub tips: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Head {
    pub v: u32,
    pub unit: String,
    /// The way from the top of the repository, for a folder in a locked folder too.
    pub place: String,
    /// A single locked file instead of a folder.
    pub file: bool,
    /// Counts up with every change: an older state that is offered again is recognised.
    pub turn: u64,
    pub branch: String,
    pub refs: BTreeMap<String, String>,
    pub blocks: Vec<Block>,
    /// For the names below `l/`.
    pub name_key: String,
    /// The emergency keys, public halves. They travel with the folder, inside the lock: the forge cannot put in one of its own.
    pub emergency: Vec<String>,
}

/// Blobs up to this size come along when the state is fetched, so small folders need one request; bigger ones wait until somebody opens them.
const SMALL: &str = "blob:limit=64k";

/// The place on this computer for what the forge holds: one bare repository for all locked folders of a repository, `.git/cflk/store`. It is only a
/// copy, it can be deleted at any time.
#[derive(Clone)]
pub struct Store {
    pub repo: Repo,
    pub remote: String,
}

fn quoted(p: &Path) -> String {
    format!(
        "\"{}\"",
        p.to_string_lossy()
            .replace('\\', "\\\\")
            .replace('"', "\\\"")
    )
}

impl Store {
    /// `common`: the folder with the outer repository's settings; address and credentials are taken from there.
    pub fn at(common: &Path, remote: &str) -> Result<Store> {
        let s = Store {
            repo: Repo::bare(common.join("cflk/store")),
            remote: remote.into(),
        };
        s.set_up(common, &s.repo.dir)?;
        Ok(s)
    }

    fn set_up(&self, common: &Path, dir: &Path) -> Result<()> {
        let remote = &self.remote;
        let kind = Repo::bare(common).out(&["rev-parse", "--show-object-format"])?;
        if !dir.join("HEAD").exists() {
            std::fs::create_dir_all(dir)?;
            git::plain()
                .args(["init", "-q", "--bare", "--template="])
                .arg(format!("--object-format={kind}"))
                .arg(dir)
                .status()?;
        }
        // Locked bytes do not get smaller, so git need not try. No tidying by git: the own states name blocks that were never kept here, which
        // git takes for damage; `renew` below replaces the whole store instead.
        let text = format!(
            "[include]\n\tpath = {}\n[core]\n\trepositoryformatversion = 1\n\tbare = true\n\tcompression = 0\n[pack]\n\tcompression = 0\n[gc]\n\tauto = 0\n[maintenance]\n\tauto = false\n[lfs]\n\tstorage = lfs\n\tlocksverify = false\n[extensions]\n\tpartialClone = {remote}\n\tobjectFormat = {kind}\n[remote \"{remote}\"]\n\tpromisor = true\n\tpartialCloneFilter = {SMALL}\n",
            quoted(&common.join("config")),
        );
        if std::fs::read_to_string(dir.join("config")).ok().as_deref() != Some(&text) {
            std::fs::write(dir.join("config"), text)?;
        }
        Ok(())
    }

    /// Whoever works with the store holds this; it only keeps `fetch_all` from replacing the store meanwhile.
    pub fn hold(&self) -> Result<File> {
        let f = File::create(self.repo.dir.with_extension("lock"))?;
        f.lock_shared()?;
        Ok(f)
    }

    /// The commit that was fetched or pushed last.
    pub fn local(&self, unit: &str) -> Option<String> {
        self.repo
            .out(&["rev-parse", "-q", "--verify", &reference(unit)])
            .ok()
    }

    /// The commit at the forge, or none when there is nothing yet.
    pub fn fetch(&self, unit: &str) -> Result<Option<String>> {
        let r = reference(unit);
        let got = self.get(&[&format!("+{r}:{r}")]);
        if let Err(e) = got {
            // not there, or no answer at all? Only the first is an answer.
            if !self.repo.out(&["ls-remote", &self.remote, &r])?.is_empty() {
                return Err(e);
            }
            let _ = self.repo.ok(&["update-ref", "-d", &r]);
        }
        Ok(self.local(unit))
    }

    fn get(&self, what: &[&str]) -> Result<()> {
        let mut args = vec!["fetch", "-q", "--no-tags", "--no-write-fetch-head"];
        let filter = format!("--filter={SMALL}");
        args.extend([filter.as_str(), &self.remote]);
        args.extend(what);
        self.repo.out(&args).map(drop)
    }

    /// All locked folders of the repository in one request; gives their numbers.
    pub fn fetch_all(&self, common: &Path) -> Result<Vec<String>> {
        // many small packs make git slow: then the store is made anew, if nobody is working with it
        let packs = std::fs::read_dir(self.repo.dir.join("objects/pack")).map_or(0, |d| d.count());
        let alone = File::create(self.repo.dir.with_extension("lock"))?;
        if packs > 300 && alone.try_lock().is_ok() {
            let new = common.join("cflk/store.new");
            let _ = std::fs::remove_dir_all(&new);
            self.set_up(common, &new)?;
            let there = Store {
                repo: Repo::bare(&new),
                remote: self.remote.clone(),
            };
            there.get(&["+refs/cflk/*:refs/cflk/*"])?;
            std::fs::remove_dir_all(&self.repo.dir)?;
            std::fs::rename(&new, &self.repo.dir)?;
        } else {
            alone.lock_shared()?;
            self.get(&["--prune", "+refs/cflk/*:refs/cflk/*"])?;
        }
        let list = self
            .repo
            .out(&["for-each-ref", "--format=%(refname)", "refs/cflk/"])?;
        Ok(list
            .lines()
            .filter_map(|l| l.strip_prefix("refs/cflk/"))
            .filter(|id| is_number(id))
            .map(String::from)
            .collect())
    }

    pub fn head(&self, keys: &dyn KeyServer, unit: &str, commit: &str) -> Result<Head> {
        let locked = self
            .repo
            .bytes(&["cat-file", "blob", &format!("{commit}:h")], None)?;
        let mut text = Vec::new();
        seal::open(keys, unit, "h", &locked[..])?.read_to_end(&mut text)?;
        read_head(&text, unit)
    }

    /// The store with a place of its own for the time of one operation, where git puts big blocks it fetches or is about to push.
    pub fn beside(&self, scratch: &Scratch) -> Result<Repo> {
        let objects = scratch.0.join("objects");
        std::fs::create_dir_all(&objects)?;
        let mut repo = self.repo.clone();
        repo.env = vec![
            ("GIT_OBJECT_DIRECTORY".into(), objects),
            (
                "GIT_ALTERNATE_OBJECT_DIRECTORIES".into(),
                self.repo.dir.join("objects"),
            ),
        ];
        Ok(repo)
    }

    /// Fetches the blocks that are not here yet, all in one request, and gives the pieces of each block.
    pub fn blocks(&self, there: &Repo, commit: &str, blocks: &[Block]) -> Result<Vec<Vec<String>>> {
        let tree = there.out(&["ls-tree", &format!("{commit}:b")])?;
        let ids: BTreeMap<&str, &str> = tree
            .lines()
            .filter_map(|l| {
                let (what, name) = l.split_once('\t')?;
                Some((name, what.rsplit(' ').next()?))
            })
            .collect();
        let mut out = Vec::new();
        for b in blocks {
            let parts = (0..b.parts).map(|k| {
                ids.get(format!("{}.{k}", b.name).as_str())
                    .map(|i| i.to_string())
            });
            out.push(
                parts
                    .collect::<Option<Vec<_>>>()
                    .with_context(|| format!("block {} is not at the forge", b.name))?,
            );
        }
        let all: String = out.iter().flatten().map(|i| format!("{i}\n")).collect();
        let mut quiet = there.clone();
        quiet.env.push(("GIT_NO_LAZY_FETCH".into(), "1".into()));
        let missing: String = quiet
            .out_in(&["cat-file", "--batch-check"], all.as_bytes())?
            .lines()
            .filter_map(|l| l.strip_suffix(" missing"))
            .map(|i| format!("{i}\n"))
            .collect();
        if !missing.is_empty() {
            there.out_in(
                &[
                    "-c",
                    "fetch.negotiationAlgorithm=noop",
                    "fetch",
                    "-q",
                    "--no-tags",
                    "--no-write-fetch-head",
                    "--filter=blob:none",
                    "--stdin",
                    &self.remote,
                ],
                missing.as_bytes(),
            )?;
        }
        Ok(out)
    }

    /// A commit that says nothing: neither who nor when. The forge knows who pushed, nobody else has to.
    pub fn commit(&self, tree: &str) -> Result<String> {
        let who = [
            "GIT_AUTHOR_NAME",
            "GIT_AUTHOR_EMAIL",
            "GIT_COMMITTER_NAME",
            "GIT_COMMITTER_EMAIL",
        ];
        let o = self
            .repo
            .cmd([
                "-c",
                "commit.gpgsign=false",
                "commit-tree",
                tree,
                "-m",
                "locked",
            ])
            .stdin(Stdio::null())
            .envs(who.map(|w| (w, "locked")))
            .envs(["GIT_AUTHOR_DATE", "GIT_COMMITTER_DATE"].map(|d| (d, "@1 +0000")))
            .output()?;
        ensure!(
            o.status.success(),
            "git commit-tree: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        Ok(String::from_utf8(o.stdout)?.trim().to_string())
    }

    /// Pushes `new` in place of `old`. False when somebody else was faster. No hooks: what they could look at is locked, and git-lfs would put
    /// one there that looks for the big files, which are at the forge already.
    pub fn push(
        &self,
        there: &Repo,
        scratch: &Scratch,
        unit: &str,
        new: &str,
        old: Option<&str>,
    ) -> Result<bool> {
        let r = reference(unit);
        let mut there = there.clone();
        if let Some(o) = old {
            let mark = scratch.0.join("shallow");
            std::fs::write(&mark, format!("{o}\n"))?;
            there.env.push(("GIT_SHALLOW_FILE".into(), mark));
        }
        // `new:ref`, never `+new:ref`: a plus would lift the condition "only if it still stands at `old`", and two people saving in the same
        // moment would overwrite each other without a word (seen on 2026-12-29, tests/people.rs holds it)
        let o = there
            .cmd([
                "push",
                "--no-verify",
                &format!("--force-with-lease={r}:{}", old.unwrap_or("")),
                &self.remote,
                &format!("{new}:{r}"),
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(if std::io::stderr().is_terminal() {
                Stdio::inherit()
            } else {
                Stdio::piped()
            })
            .output()
            .context("git push")?;
        if o.status.success() {
            self.repo.out(&["update-ref", &r, new])?;
            return Ok(true);
        }
        // What git says about it differs by version and language; whether somebody was faster is asked directly.
        let now = self.repo.out(&["ls-remote", &self.remote, &r])?;
        if now.split_whitespace().next() != old {
            return Ok(false);
        }
        bail!(
            "the forge did not take the locked blocks. {}",
            String::from_utf8_lossy(&o.stderr).trim()
        )
    }
}

pub fn reference(unit: &str) -> String {
    format!("refs/cflk/{unit}")
}

pub fn is_number(id: &str) -> bool {
    id.len() == 16 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

pub fn read_head(text: &[u8], unit: &str) -> Result<Head> {
    let h: Head = serde_json::from_slice(text).context("the head cannot be read")?;
    if h.v != 1 {
        bail!(
            "this folder was locked by a newer cflk (form {}); update the program",
            h.v
        );
    }
    if h.unit != unit {
        bail!("the head belongs to another folder");
    }
    check(&h)?;
    Ok(h)
}

/// The head was written by somebody with the right to change this folder, which is not yet the right to do something on the computers of the
/// others. Its words end up in calls of git, so each may only be what it is meant to be.
/// Also asked before a head is sent: what the next reader would refuse must not get there.
pub fn check(h: &Head) -> Result<()> {
    check_place(&h.place)?;
    let id = |t: &String| matches!(t.len(), 40 | 64) && t.bytes().all(|b| b.is_ascii_hexdigit());
    for (name, tip) in &h.refs {
        ensure!(
            is_reference(name) && id(tip),
            "not a branch or tag: {name:?} {tip:?}"
        );
    }
    ensure!(
        is_reference(&format!("refs/heads/{}", h.branch)),
        "not a branch: {:?}",
        h.branch
    );
    for name in h.refs.keys() {
        if let Some(other) = beside(&h.refs, name) {
            bail!("{name} and {other} cannot exist side by side in git");
        }
    }
    for b in &h.blocks {
        let good = !b.name.is_empty() && b.name.bytes().all(|c| c.is_ascii_hexdigit());
        ensure!(
            good && b.parts < 1 << 20 && b.tips.iter().all(id),
            "not a block: {:?}",
            b.name
        );
    }
    Ok(())
}

/// A branch `draft` excludes a branch `draft/a`: git would refuse the one or the other, and with it the whole state.
pub fn beside<'a>(refs: &'a BTreeMap<String, String>, name: &str) -> Option<&'a String> {
    let under = |a: &str, b: &str| a.strip_prefix(b).is_some_and(|r| r.starts_with('/'));
    refs.keys().find(|k| under(k, name) || under(name, k))
}

/// The rules of `git check-ref-format`, a little stricter.
pub fn is_reference(name: &str) -> bool {
    let Some(rest) = name
        .strip_prefix("refs/heads/")
        .or(name.strip_prefix("refs/tags/"))
    else {
        return false;
    };
    let part = |p: &str| {
        !p.is_empty() && !p.starts_with(['.', '-']) && !p.ends_with(['.']) && !p.ends_with(".lock")
    };
    let sign = |c: char| c.is_control() || c.is_whitespace() || "~^:?*[\\".contains(c);
    rest.split('/').all(part)
        && !rest.contains(sign)
        && !rest.contains("..")
        && !rest.contains("@{")
}

/// The place comes from whoever may write the folder; it must not lead out of the repository or into git's own files.
pub fn check_place(place: &str) -> Result<()> {
    let bad = |s: &str| {
        s.is_empty()
            || s == "."
            || s == ".."
            || s.trim_end_matches([' ', '.']).eq_ignore_ascii_case(".git")
            || s.to_ascii_lowercase().starts_with("git~") // the short name of .git on Windows disks
            || s.contains(|c: char| c.is_control() || c == '\\') // a name is also shown in a terminal, which obeys some signs
    };
    if place.split('/').any(bad) {
        bail!("not a place in a repository: {place:?}");
    }
    Ok(())
}

pub struct Scratch(pub PathBuf);

impl Scratch {
    pub fn new(at: &Path) -> Result<Scratch> {
        let p = at.join(format!("tmp-{}", random_hex(6)));
        std::fs::create_dir_all(&p)?;
        Ok(Scratch(p))
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub fn random_hex(bytes: usize) -> String {
    (0..bytes)
        .map(|_| format!("{:02x}", rand::random::<u8>()))
        .collect()
}

/// Reads the parts of a block one after the other out of git.
pub struct Parts {
    repo: Repo,
    left: Vec<String>,
    now: Option<(Child, ChildStdout)>,
}

impl Parts {
    pub fn new(repo: &Repo, mut ids: Vec<String>) -> Parts {
        ids.reverse();
        Parts {
            repo: repo.clone(),
            left: ids,
            now: None,
        }
    }
}

impl Read for Parts {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        loop {
            if let Some((child, out)) = &mut self.now {
                let n = out.read(buf)?;
                if n > 0 || buf.is_empty() {
                    return Ok(n);
                }
                let ended = child.wait()?;
                self.now = None;
                if !ended.success() {
                    return Err(std::io::Error::other(
                        "a locked block could not be fetched from the forge",
                    ));
                }
            }
            let Some(next) = self.left.pop() else {
                return Ok(0);
            };
            let mut c = self
                .repo
                .cmd(["cat-file", "blob", &next])
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .spawn()?;
            let out = c
                .stdout
                .take()
                .ok_or_else(|| std::io::Error::other("git gives nothing"))?;
            self.now = Some((c, out));
        }
    }
}

impl Drop for Parts {
    fn drop(&mut self) {
        if let Some((c, _)) = &mut self.now {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_head_may_only_name_branches_blocks_and_places() {
        for good in ["refs/heads/main", "refs/tags/v1.0", "refs/heads/a/b-c"] {
            assert!(is_reference(good), "{good}");
        }
        for bad in [
            "HEAD",
            "refs/cflk/x",
            "refs/heads/",
            "refs/heads/a b",
            "refs/heads/a\ndelete refs/heads/main",
            "refs/heads/../x",
            "refs/heads/-x",
            "refs/heads/a.lock",
            "refs/heads/x@{1}",
        ] {
            assert!(!is_reference(bad), "{bad}");
        }
        for bad in [
            "",
            "/etc",
            "a/../b",
            ".git/hooks",
            "a/.GIT/x",
            "a/.git./x",
            "a//b",
            "GIT~1/x",
        ] {
            assert!(check_place(bad).is_err(), "{bad}");
        }
        assert!(check_place("law/court [1]/.github").is_ok());
        let head = |tips: &str, refs: &str| {
            format!(
                r#"{{"v":1,"unit":"u","place":"a","file":false,"turn":1,"branch":"main","refs":{refs},"blocks":[{{"name":"ab","parts":1,"bytes":1,"tips":[{tips}]}}],"name_key":"","emergency":[]}}"#
            )
        };
        let c = "0123456789012345678901234567890123456789";
        assert!(read_head(
            head(
                &format!("\"{c}\""),
                &format!(r#"{{"refs/heads/main":"{c}"}}"#)
            )
            .as_bytes(),
            "u"
        )
        .is_ok());
        assert!(read_head(head(r#""--output=/tmp/x""#, "{}").as_bytes(), "u").is_err());
        assert!(read_head(head("", r#"{"refs/heads/main":"--all"}"#).as_bytes(), "u").is_err());
    }
}
