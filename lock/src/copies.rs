//! Several working copies of one repository (`git worktree`).
//!
//! Each of them is like a computer of its own: it has its own copy of every locked folder that is open in it, and `cflk save` in one and `cflk open` in the
//! other bring them together, by way of the forge. So nothing here has to know what two of them do at the same time, and two people who lock and save on two
//! computers are the same case. What belongs to the main one lies in `.git/cflk/`, what belongs to a further one in `.git/cflk/worktrees/<name>/`, by the name that
//! git has for it.
//!
//! They share three things: the ignore list and the settings of the repository, which git keeps once for all of them, and this computer. Hence the rest of
//! this file: the guard has to know what is open in the others, and what lies in one need not come from the forge for the next.

use crate::{
    git::{self, Repo},
    memo::{places, Memo},
    outer::Outer,
    store::{is_number, Store},
    unit::Unit,
};
use anyhow::{bail, ensure, Context, Result};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::{OsStr, OsString},
    fs::File,
    io::ErrorKind,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    sync::Arc,
};

/// Where the repository of a locked folder lies, taken from its way: `<.git>/cflk/<number>/git`, or `<.git>/cflk/worktrees/<name>/<number>/git`.
#[derive(Debug, PartialEq, Eq)]
pub struct Spot {
    /// The number of the locked folder.
    pub id: String,
    /// The `.git` of the repository around it.
    pub common: PathBuf,
    /// The further working copy that it is open in; none for the main one.
    pub of: Option<OsString>,
}

/// None when that is not the repository of a locked folder.
pub fn spot(git: &Path) -> Option<Spot> {
    let at = git.parent().filter(|_| git.ends_with("git"))?;
    let id = at.file_name()?.to_str().filter(|n| is_number(n))?;
    let home = at.parent()?;
    let further = home.parent().filter(|p| p.ends_with("cflk/worktrees"));
    let (common, of) = match further {
        Some(all) => (all.parent()?.parent()?, Some(home.file_name()?.into())),
        None => (home.parent().filter(|_| home.ends_with("cflk"))?, None),
    };
    Some(Spot {
        id: id.into(),
        common: common.into(),
        of,
    })
}

impl Spot {
    pub fn home(&self) -> PathBuf {
        home(&self.common, self.of.as_deref())
    }

    /// The working copy that it is open in.
    pub fn top(&self) -> Result<PathBuf> {
        if let Some(name) = &self.of {
            return lies_at(&self.common, name);
        }
        let memo = Memo::read(&self.home().join(&self.id))?;
        Ok(self
            .common
            .join(memo.context("the locked folder has no memo")?.top))
    }
}

/// Where everything lies that belongs to the locked folders of one working copy.
pub fn home(common: &Path, of: Option<&OsStr>) -> PathBuf {
    let all = common.join("cflk");
    of.map_or(all.clone(), |name| all.join("worktrees").join(name))
}

/// Where a further working copy lies. Git has that in its own notes and changes it with `git worktree move`: `.git/worktrees/<name>/gitdir` names the `.git` file
/// in it, by its whole way or (`worktree.useRelativePaths`) by the one from there.
fn lies_at(common: &Path, name: &OsStr) -> Result<PathBuf> {
    let notes = common.join("worktrees").join(name);
    let file = notes.join("gitdir");
    let text = std::fs::read(&file).with_context(|| file.display().to_string())?;
    let way = notes.join(OsStr::from_bytes(text.trim_ascii_end()));
    Ok(way.parent().context("git worktree")?.into())
}

/// Reads all memos of one working copy, in the order of their places. With each, whether the forge has something of it. `top`: where that working copy lies.
/// `over`: only those of which nothing but the history lies here, because they are ordinary folders again.
pub fn read(
    common: &Path,
    home: &Path,
    store: &Arc<Store>,
    over: bool,
    top: impl Fn(&Memo) -> PathBuf,
) -> Result<Vec<(Unit, bool)>> {
    let mut memos = BTreeMap::new();
    let all = match std::fs::read_dir(home) {
        Err(e) if e.kind() == ErrorKind::NotFound => None, // nothing was ever locked here
        all => Some(all.with_context(|| home.display().to_string())?),
    };
    for e in all.into_iter().flatten() {
        let at = e?.path();
        let id = at.file_name().and_then(|n| n.to_str()).unwrap_or_default();
        if is_number(id) {
            // one without a memo was never made to its end, see `Outer::open_new`
            if let Some(m) = Memo::read(&at)?.filter(|m| m.over == over) {
                memos.insert(id.to_string(), (at.clone(), m));
            }
        }
    }
    let at = memos.iter().map(|(id, (_, m))| (id.clone(), m.at.clone()));
    let mut places = places(&at.collect());
    let mut out: Vec<(Unit, bool)> = memos
        .into_iter()
        .map(|(id, (at, m))| {
            let (top, sent) = (common.join(top(&m)), m.head.turn > 0);
            let unit = Unit {
                place: places.remove(&id).unwrap_or(m.at.place),
                file: m.file,
                top: top.canonicalize().unwrap_or(top),
                git: Repo::bare(at.join("git")),
                store: store.clone(),
                id,
                at,
            };
            (unit, sent)
        })
        .collect();
    out.sort_by(|(a, _), (b, _)| a.place.cmp(&b.place));
    Ok(out)
}

/// An error when a folder that was open here has no memo any more: a bad disk, or somebody who tidies up. Nobody knows then where it lies, and the guard would let its files
/// out. One that was killed while it was made has none either, and nothing of it is open yet: its memo was never changed (`memo.lock`), and its repository has no branch.
pub fn none_lost(home: &Path) -> Result<()> {
    let all = match std::fs::read_dir(home) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()), // nothing was ever locked here
        all => all.with_context(|| home.display().to_string())?,
    };
    for at in all {
        let at = at?.path();
        let number = at
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(is_number);
        if !number || Memo::read(&at)?.is_some() {
            continue;
        }
        if at.join("memo.lock").exists() || has_something(&at.join("git")) {
            bail!("{}/memo.json is missing, and with it where that locked folder lies; nothing goes on without it, or its files could get out openly. It may hold work that is nowhere else: the README says under \"When something breaks off\" how to get it anew", at.display());
        }
    }
    Ok(())
}

/// Whether this repository has a branch, or anything else with a name.
fn has_something(dir: &Path) -> bool {
    match Repo::bare(dir).out(&["for-each-ref", "--count=1"]) {
        Ok(one) => !one.is_empty(),
        // damaged, or git was killed while it made it: in a damaged one the branches still lie there as files
        Err(_) => {
            dir.join("packed-refs").exists()
                || match std::fs::read_dir(dir.join("refs/heads")) {
                    Ok(mut all) => all.next().is_some(),
                    Err(e) => e.kind() != ErrorKind::NotFound,
                }
        }
    }
}

/// The names of the further working copies that something locked was opened in.
fn further(common: &Path) -> Result<Vec<OsString>> {
    match std::fs::read_dir(common.join("cflk/worktrees")) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Vec::new()),
        all => all?.map(|e| Ok(e?.file_name())).collect(),
    }
}

/// What is open in the other working copies of a repository than the one with this home. With each, whether the forge has something of it.
fn elsewhere(common: &Path, but: &Path) -> Result<Vec<(Unit, bool)>> {
    let further = further(common)?;
    let mut out = Vec::new();
    for of in std::iter::once(None).chain(further.iter().map(Some)) {
        let home = home(common, of.map(OsString::as_os_str));
        if home == but {
            continue;
        }
        none_lost(&home)?;
        let store = Arc::new(Store::at(common, &home));
        // of one that is gone nothing lies there any more, but what was saved in it still counts
        let gone = home.join("nowhere");
        let top = of.map(|name| lies_at(common, name).unwrap_or(gone));
        out.extend(read(common, &home, &store, false, |m| {
            top.clone().unwrap_or_else(|| PathBuf::from(&m.top))
        })?);
    }
    Ok(out)
}

/// The same locked folder in the other working copies, first the one with the newest state.
pub fn near(u: &Unit) -> Result<Vec<Unit>> {
    let at = spot(&u.git.dir).context("no locked folder")?;
    let mut all = Vec::new();
    for (n, sent) in elsewhere(&at.common, &at.home())? {
        if sent && n.id == u.id {
            all.push((n.memo()?.head.turn, n));
        }
    }
    all.sort_by_key(|(turn, _)| std::cmp::Reverse(*turn));
    Ok(all.into_iter().map(|(_, n)| n).collect())
}

/// What git says to somebody who wants to remove such a working copy.
const WHY: &str = "something locked is open in here, and git does not see what is not saved of it. So in there first: `cflk save && git worktree unlock .`";

impl Outer {
    /// What is open in the other working copies. Not what is an ordinary folder again here: that others have not heard of it yet does not lock it.
    pub fn elsewhere(&self) -> Result<Vec<(Unit, bool)>> {
        let mut all = elsewhere(&self.common, &self.home)?;
        all.retain(|(u, _)| !self.is_over(&u.id));
        Ok(all)
    }

    fn is_further(&self) -> bool {
        self.git.dir != self.common
    }

    /// `git worktree remove` asks before it deletes changed files, but not for ignored ones, and to git everything in a locked folder is that. So git is told to leave
    /// this working copy alone, before the first place in it is hidden (`Outer::hide`), and again with each `cflk save`. Only a person lifts that: after a save somebody
    /// goes on writing, and nobody would be there to notice it.
    pub fn keep(&self) -> Result<()> {
        let told = self.git.dir.join("locked");
        if !self.is_further() || told.exists() {
            return Ok(()); // a person may have said so before, for his own reasons
        }
        let top = self.top.to_str().context("the name is not UTF-8")?;
        let done = self.git.ok(&["worktree", "lock", "--reason", WHY, top]);
        ensure!(
            done || told.exists(),
            "git does not lock this working copy, and `git worktree remove` would delete what is not saved in here"
        );
        Ok(())
    }

    /// Nothing locked is open in here any more, so git sees again all that lies here. Only when it was us who told it to leave this one alone.
    pub fn need_not_keep(&self) -> Result<()> {
        let told = std::fs::read_to_string(self.git.dir.join("locked"));
        if self.is_further() && self.all()?.is_empty() && told.is_ok_and(|t| t.trim_end() == WHY) {
            if let Some(top) = self.top.to_str() {
                self.git.ok(&["worktree", "unlock", top]);
            }
        }
        Ok(())
    }

    /// What is left of working copies that are gone. It holds the open content of locked folders, and for an archive that is a lot; so it goes too, unless something
    /// in it is nowhere else.
    pub fn clear_gone(&self) -> Result<()> {
        for name in further(&self.common)? {
            let there = || self.common.join("worktrees").join(&name).exists();
            let home = home(&self.common, Some(&name));
            if there() || home == self.home {
                continue;
            }
            // whoever makes one of that name again and opens something in it takes this lock too
            let one = File::create(home.join("open.lock"))?;
            if one.try_lock().is_err() || there() || at_work(&home) {
                continue;
            }
            let name = name.to_string_lossy();
            match only_there(&self.common, &home) {
                Ok(only) if only.is_empty() => std::fs::remove_dir_all(&home)?,
                Ok(only) => eprintln!("cflk: {}: this was open in the working copy {name}, which is gone, and something that was committed or put aside there never came to the forge. `git worktree add <folder>/{name}` makes that one again; then `cflk open` and `cflk save` in it. If nobody needs that any more: `rm -r {}`", only.join(", "), home.display()),
                Err(e) => eprintln!("cflk: {} is what is left of a working copy that is gone, and it cannot be read: {e:#}", home.display()),
            }
        }
        Ok(())
    }
}

/// Whether a program is still busy with something in there: the working copy was taken away while it ran.
fn at_work(home: &Path) -> bool {
    let all = std::fs::read_dir(home).into_iter().flatten().flatten();
    let held = |f: PathBuf| File::open(f).is_ok_and(|f| f.try_lock().is_err());
    all.map(|e| e.path())
        .any(|at| ["making", "work", "lock"].iter().any(|n| held(at.join(n))))
}

/// The places of what was locked in a working copy and has something that the forge does not have.
fn only_there(common: &Path, home: &Path) -> Result<Vec<String>> {
    let (mut out, mut known) = (Vec::new(), BTreeSet::new());
    let store = Arc::new(Store::at(common, home));
    // also of those that are ordinary folders again: what was committed in them before may never have come to the forge
    for over in [false, true] {
        for (u, sent) in read(common, home, &store, over, |_| home.join("nowhere"))? {
            // branches, tags, a commit that no branch names; and with the reflog what was put aside: of several stashes only the last one has a name of its own
            let mine = ["rev-list", "-n1", "--all", "--reflog"];
            let ask = [&mine[..], &["--not", "--glob=refs/cflk/seen"]].concat();
            let noted = ["diff", "--cached", "--quiet", "--no-ext-diff"];
            if git::lies(&u.git.dir)?
                && (!sent || !u.git.out(&ask)?.is_empty() || !(over || u.git.yes(&noted)?))
            {
                out.push(u.place);
            }
            known.insert(u.id);
        }
    }
    for e in std::fs::read_dir(home)? {
        // put aside by `Outer::open_new`, or without a memo: nobody can tell what it is
        let e = e?;
        let name = e.file_name().to_string_lossy().into_owned();
        if name.contains(".kept-") || (is_number(&name) && !known.contains(&name)) {
            out.push(name);
        }
    }
    Ok(out)
}

/// Another working copy on this computer has this folder: then what that one has of it need not come from the forge once more. Git checks each object on its way. When it
/// does not work, or something is missing in there, it comes from the forge as always.
pub fn from_next_door(u: &Unit) {
    let near = near(u).unwrap_or_default();
    if let Some(from) = near.first().and_then(|n| n.git.dir.to_str()) {
        let how = ["fetch", "-q", "--no-tags", "--no-write-fetch-head"];
        let refs = "+refs/cflk/seen/*:refs/cflk/seen/*";
        let what = ["--no-auto-maintenance", from, refs];
        u.git.ok(&[&how[..], &what].concat());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_way_says_what_it_is() {
        let id = "0123456789abcdef";
        let one = |way: String| spot(Path::new(&way)).map(|s| (s.common, s.of));
        let main = one(format!("../.git/cflk/{id}/git"));
        assert_eq!(main, Some(("../.git".into(), None)));
        // git's name for a working copy may be anything, also ours
        for name in ["second", "cflk", "worktrees", id] {
            let way = format!("/r/.git/cflk/worktrees/{name}/{id}/git");
            let s = spot(Path::new(&way)).unwrap();
            assert_eq!((s.id.as_str(), s.common.to_str()), (id, Some("/r/.git")));
            assert_eq!(s.home().join(id).join("git"), Path::new(&way));
            assert_eq!(s.of, Some(name.into()));
        }
        for other in [
            format!("/r/.git/cflk/{id}"),
            format!("/r/.git/{id}/git"),
            "/r/.git/cflk/store/git".into(),
            format!("/r/.git/worktrees/second/{id}/git"),
        ] {
            assert_eq!(one(other.clone()), None, "{other}");
        }
    }

    #[test]
    fn git_says_where_a_further_working_copy_lies() {
        let d = tempfile::tempdir().unwrap();
        let notes = d.path().join("r/.git/worktrees/second");
        std::fs::create_dir_all(&notes).unwrap();
        std::fs::create_dir_all(d.path().join("second")).unwrap();
        let whole = d.path().join("second/.git").display().to_string();
        for way in [whole.as_str(), "../../../../second/.git"] {
            std::fs::write(notes.join("gitdir"), format!("{way}\n")).unwrap();
            let at = lies_at(&d.path().join("r/.git"), "second".as_ref()).unwrap();
            let there = d.path().join("second").canonicalize().unwrap();
            assert_eq!(at.canonicalize().unwrap(), there);
        }
    }

    #[test]
    fn a_working_copy_that_git_does_not_know_lies_nowhere() {
        let d = tempfile::tempdir().unwrap();
        assert!(lies_at(d.path(), "second".as_ref()).is_err());
    }
}
