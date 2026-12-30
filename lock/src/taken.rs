//! Something of a locked folder is missing here. Has somebody deleted it, or has git taken it away?
//!
//! When the repository around a folder is switched to a version from before the locking, git writes the files of that version over the ones in the folder. On the way back it
//! takes them away. Then nobody has deleted them, and `cflk save` must not pass that on to everybody.
//!
//! For each working copy git keeps a diary of where it has been, the reflog of HEAD. Whenever a folder is seen whole, the newest lines of that diary are noted down in
//! `<number>/whole`. When something is missing later, the lines after these say which versions the repository around it has left or joined since. Only what those held
//! openly at the place can git have taken away; everything else somebody has deleted or renamed, and nobody has to be asked about that.
//!
//! Sometimes the diary does not say it: somebody has switched it off, the lines are no longer in it after some months, or there was a `git reset --hard`, which also takes
//! away what stood only in git's list (`git checkout <old version> -- law`). Then everything counts that ever stood openly in the history. In a folder that was an ordinary
//! one for years that is nearly every file, so somebody is asked who need not be, but nothing is lost.

use crate::{
    git::Repo,
    outer::{Around, Outer},
    unit::{names, os, Look, Unit},
};
use anyhow::Result;
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    os::unix::ffi::OsStrExt,
};

const WHOLE: &str = "whole";
/// So many lines of the diary are noted down. One could stand there twice: whoever switches to an old version and back twice within a second gets the same lines again.
const LINES: usize = 9;

/// The newest lines of the diary of each repository around a folder, by the number of the locked one; the ordinary one has none.
type Stand = BTreeMap<String, Vec<String>>;

impl Unit {
    /// Those of the missing files that git may have taken away. When none is missing, that is noted down.
    pub fn taken(&self, outer: &Outer, look: &Look) -> Result<Vec<OsString>> {
        if self.file || look.gone {
            return Ok(Vec::new()); // when all of it is gone, somebody is asked in any case, see `Look::gone`
        }
        if look.missing.is_empty() {
            self.all_here(outer)?;
            return Ok(Vec::new());
        }
        let noted = std::fs::read(self.at.join(WHOLE)).unwrap_or_default();
        let noted: Stand = serde_json::from_slice(&noted).unwrap_or_default();
        let mut once = BTreeSet::new();
        // under every name it had: an older version around it knows the older one
        for place in std::iter::once(&self.place).chain(&self.memo()?.former) {
            for around in outer.all_around(place, &self.id)? {
                let since = noted.get(&number(&around));
                let versions = since.and_then(|lines| left(&around.git, lines));
                let there = match versions.and_then(|v| held(&around, &v).ok()) {
                    Some(there) => there,
                    None => ever(&around)?,
                };
                let over = format!("{}/", around.inside);
                for n in there {
                    let n = n.as_bytes().strip_prefix(over.as_bytes());
                    once.extend(n.map(|n| os(n).to_os_string()));
                }
            }
        }
        let missing: BTreeSet<&OsString> = look.missing.iter().collect();
        let taken = missing.into_iter().filter(|n| once.contains(*n));
        Ok(taken.cloned().collect())
    }

    /// All of it lies here: what git does around it from now on counts.
    pub fn all_here(&self, outer: &Outer) -> Result<()> {
        let now = serde_json::to_vec(&self.stand(outer)?)?;
        let at = self.at.join(WHOLE);
        // Without waiting for the disk: when a power cut damages it, or brings back an older one, only more is asked.
        if std::fs::read(&at).ok().as_ref() != Some(&now) {
            std::fs::write(&at, now)?;
        }
        Ok(())
    }

    /// Where the repositories around it stand in their diaries. To be called before anybody looks at the folder: each diary is asked only once in a run, and what git does
    /// after that is news the next time.
    pub fn stand(&self, outer: &Outer) -> Result<Stand> {
        let mut out = Stand::new();
        for around in outer.all_around(&self.place, &self.id)? {
            let lines = outer.stood(&around.git, |g| diary(g, Some(LINES)));
            if !lines.is_empty() {
                out.insert(number(&around), lines);
            }
        }
        Ok(out)
    }
}

fn number(around: &Around) -> String {
    let unit = around.unit.as_ref();
    unit.map_or(String::new(), |(id, _)| id.clone())
}

/// Git's diary of a working copy, the newest line first: "<version> <the ones before it>|<when>|<what was done>". Empty: it keeps none.
fn diary(g: &Repo, most: Option<usize>) -> Vec<String> {
    let most = most.map(|n| format!("-n{n}"));
    // `git rev-list` does not say what was done
    let mut ask = vec!["log", "-g", "--no-show-signature", "--date=raw"];
    ask.extend(["--format=%H %P|%gd|%gs"]);
    ask.extend(most.as_deref());
    ask.push("HEAD");
    let all = g.out(&ask).unwrap_or_default(); // an error: nothing was committed there yet
    all.lines().map(String::from).collect()
}

/// The versions that a repository has left or joined since these lines were the newest of its diary. None: the diary does not say it.
///
/// One thing nobody can see here: `git restore --source=<old version> <file>` and the same once more from today's version put a single file there and take it away again
/// without a line in the diary. To ask for a word whenever that is possible would be to ask at every deleted file, and that is what the diary is for. Whoever does it has named the
/// file to git, `cflk save` names it again, and the version before still has it.
fn left(g: &Repo, since: &[String]) -> Option<BTreeSet<String>> {
    let all = diary(g, None);
    let same = |k: &usize| all[*k..].iter().zip(since).all(|(a, b)| a == b);
    let first = (0..all.len()).find(same)?;
    let mut out = BTreeSet::new();
    // each step, from the version of an older line to that of the next one
    for (to, from) in all.iter().zip(&all[1..]).take(first) {
        let (versions, what) = (to.split('|').next()?, to.splitn(3, '|').nth(2)?);
        if what.starts_with("reset") {
            return None;
        }
        // `cflk lock --older` gives the branches another history, or the old one back. It touches no file, also when a merge is the last commit of that one
        if what.starts_with("cflk: ") {
            continue;
        }
        // what a merge joins may have been laid out here too, when both sides had changed it
        out.extend(versions.split(' ').skip(2).map(String::from));
        // a commit touches no file
        if !what.starts_with("commit") {
            out.extend(from.split(' ').next().map(String::from));
        }
    }
    Some(out)
}

/// What these versions hold openly at the place.
fn held(around: &Around, versions: &BTreeSet<String>) -> Result<Vec<OsString>> {
    let (over, mut out) = (format!("{}/", around.inside), Vec::new());
    for v in versions {
        let ask = ["ls-tree", "-r", "-z", "--name-only", "--full-tree", v];
        let ask = [&ask[..], &["--", &over]].concat();
        out.extend(names(&around.git.bytes(&ask, None)?));
    }
    Ok(out)
}

/// What ever stood openly at the place, in the whole history.
fn ever(around: &Around) -> Result<Vec<OsString>> {
    let g = &around.git;
    // not `git log`, which a person's settings change: it may leave out the first commit, or put words about signatures between the names
    // `--full-history`: otherwise it leaves out a whole side branch when joining it has changed nothing here
    // Without what `cflk lock --older` keeps for the way back: nobody works in that, and everything of the folder stands openly there until somebody lets go of it.
    let old = [
        "rev-list",
        "--exclude=refs/cflk/before/*",
        "--all",
        "--reflog",
        "--full-history",
        "--",
        &around.inside,
    ];
    let old = g.bytes(&old, None)?;
    let ask = [
        "diff-tree",
        "--stdin",
        "--root",
        "-r",
        "-m",
        "--no-commit-id",
        "--name-only",
        "--no-renames",
        "--diff-filter=A",
        "-z",
        "--",
        &around.inside,
    ];
    Ok(names(&g.bytes(&ask, Some(&old))?))
}
