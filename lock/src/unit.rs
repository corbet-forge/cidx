//! One locked folder (or file) on this computer.
//!
//! The open folder is an ordinary Git repository: its repository lies in `<outer .git>/cflk/<number>/git`, and a `.git` file in the folder points
//! there. So everything git can do works inside (history, merges, blame), and the outer repository sees none of it, not even the name: the
//! folder is on the outer repository's own ignore list on this computer. A locked folder in a locked folder is simply the same thing again.
//! What else has to be remembered about it stands in its memo (memo.rs).

use crate::{
    ending::ENDED,
    git::{self, lock_file, Hold, Repo},
    guard,
    join::{modes, Version},
    keys::KeyServer,
    lfs,
    memo::{Laying, Memo, Where},
    older::word,
    outer::Outer,
    place::{is_free, mark, no_link_on, on_disk, put, write_over},
    store::{Head, Store},
    sync::{Again, Want, FETCH_FIRST},
};
use anyhow::{anyhow, bail, ensure, Context, Result};
use std::{
    collections::BTreeSet,
    ffi::{OsStr, OsString},
    fs::File,
    io::Read,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
};

/// From this size on a file that is not text goes through Git LFS, with all others of its ending. Such files do not shrink against their earlier
/// version, so a pack gains nothing; one by one they can be sent on where an upload broke off, and fetched only when they are wanted.
pub const BIG: u64 = 1 << 20;
/// From here on everything does, text too: git holds a file it packs in memory.
pub const HUGE: u64 = 64 << 20;

pub struct Unit {
    pub id: String,
    /// `.git/cflk/<number>`, or below that of a further working copy (`git worktree`), see copies.rs
    pub at: PathBuf,
    /// Where it lies, from the top of the repository.
    pub place: String,
    /// A single file instead of a folder.
    pub file: bool,
    /// The working copy of the repository around it that it is open in.
    pub top: PathBuf,
    pub git: Repo,
    pub store: Arc<Store>,
}

/// What git says about a folder, from one single question: with ten folders each further one is felt.
#[derive(Default)]
pub struct Look {
    /// None when no branch lies open but an older version (`git checkout <commit>`), or in the middle of a rebase.
    pub branch: Option<String>,
    /// The branch that git compares this one with. A person may name any (`git switch -c draft origin/main`).
    pub upstream: Option<String>,
    /// How many commits the forge does not have of the branch that lies open, and how many it has that are not in here. None: the forge does not know the
    /// branch.
    pub apart: Option<(u64, u64)>,
    /// Everything that is not as in the last commit.
    pub changed: usize,
    /// Of these the ones that were written: new or with other content. Names are kept byte for byte: old archives have some that are no valid text, and
    /// such a file must not be left out without a word.
    pub written: Vec<OsString>,
    /// Belong here and are not there.
    pub missing: Vec<OsString>,
    /// Nothing of it lies here any more. Git takes the files away when the repository around it is switched to a version from before the locking and
    /// back. That does not mean that somebody deleted them. Also when other files lie here now: it may be a folder that was renamed with all that is in it,
    /// or the first file that somebody made in the empty one, and a wrong guess would delete everything for everybody. So somebody has to say it.
    pub gone: bool,
    /// Both sides changed it, and nobody has decided yet.
    pub undecided: Vec<OsString>,
    /// What somebody has noted for the next commit with git's own means: its kind and its content as git names them; only zeros: it is to go.
    pub staged: Vec<(OsString, String, String)>,
    /// In place of a big file lies only the note that names it. For git that is the file, unchanged.
    pub notes: bool,
}

impl Look {
    /// Commits that the forge does not have, or the whole branch: also one without a commit of its own.
    pub fn unsent(&self) -> bool {
        self.apart.is_none_or(|(own, _)| own > 0)
    }

    /// Something that the forge does not have.
    pub fn news(&self) -> bool {
        self.gone || self.changed > 0 || self.unsent()
    }

    /// Nothing would be lost if all of it went from here. That nothing of it lies here any more is no loss.
    pub fn clean(&self) -> bool {
        !self.unsent() && self.written.is_empty() && (self.gone || self.changed == 0)
    }
}

/// The files (at these places; none: all) of which git says nothing, whether they were changed or are missing here, because somebody has told it so: `git update-index --assume-unchanged`
/// or `--skip-worktree`, and a clone that leaves some of them out (`git sparse-checkout`).
pub fn unseen(g: &Repo, places: &[&str]) -> Result<BTreeSet<OsString>> {
    let ask = [&["ls-files", "-v", "-z", "--"], places].concat();
    let all = names(&g.bytes(&ask, None)?);
    // "H <name>"; S when it is left out here, and a small letter when it counts as unchanged
    let all = all.iter().map(|l| l.as_bytes().split_at(2));
    let told = all.filter(|(what, _)| what[0] == b'S' || what[0].is_ascii_lowercase());
    Ok(told.map(|(_, name)| os(name).to_os_string()).collect())
}

/// Refuses while there is such a file. Locking and unlocking hand over what lies here, for everybody. What is left out on this computer would stay in the open repository after the one, and
/// be deleted for all after the other; and a change that somebody wanted to keep to himself would go to all of them. `git`: how a person calls it there.
pub fn all_seen(g: &Repo, places: &[&str], git: &str) -> Result<()> {
    match unseen(g, places)?.first() {
        None => Ok(()),
        Some(n) => {
            let n = shown(n);
            bail!("git was told to say nothing about {n}, not even when it was changed or is missing here. First end that, then the same command again: `{git} sparse-checkout disable` when this clone leaves files out, otherwise `{git} update-index --no-skip-worktree {n}` and `{git} update-index --no-assume-unchanged {n}`")
        }
    }
}

impl Unit {
    pub fn memo(&self) -> Result<Memo> {
        Memo::read(&self.at)?.with_context(|| format!("{} has no memo", self.at.display()))
    }

    pub fn change(&self, how: impl FnOnce(&mut Memo)) -> Result<()> {
        Memo::change(&self.at, how)
    }

    /// The last part of its place.
    pub fn name(&self) -> &str {
        self.place.rsplit('/').next().unwrap_or(&self.place)
    }

    /// Whether the locked folder that it hangs on is open here too. Then the way in there says where it lies, and not the whole one.
    pub fn around_is_open(&self, at: &Where) -> Result<bool> {
        let Some(id) = &at.inside else {
            return Ok(false);
        };
        let memo = Memo::read(&self.at.with_file_name(id))?;
        Ok(memo.is_some_and(|m| m.head.turn > 0))
    }

    /// The folder or file itself.
    pub fn way(&self) -> PathBuf {
        self.top.join(&self.place)
    }

    /// The folder git works in: for a single file the one it lies in.
    pub fn tree(&self) -> PathBuf {
        let mut way = self.way();
        if self.file {
            way.pop();
        }
        way
    }

    /// The repository together with its open files, for the calls of this program. In these git asks `cflk filter` about big files instead of git-lfs:
    /// what git writes is only the note, and `fill` then fetches all of them at once; and a mere question does not write a second copy of a film.
    pub fn open(&self) -> Result<Repo> {
        let mut g = self.for_people()?;
        g.set.push("filter.lfs.process=cflk filter");
        Ok(g)
    }

    /// For a question about what it holds, also when its folder is gone. Git wants a folder all the same and gets an empty one elsewhere: a new one at the old place
    /// would look to people as if something had come back, and stand in the way of `cflk move` after they have moved it by hand.
    pub fn ask(&self) -> Result<Repo> {
        if self.tree().is_dir() {
            return self.open();
        }
        let nowhere = self.at.join("nowhere");
        std::fs::create_dir_all(&nowhere)?;
        Ok(self.git.on(nowhere))
    }

    /// The same for somebody's own git commands, and for `git add`: git-lfs keeps a copy of what is added, because the file may be changed again before it is
    /// sent.
    pub fn for_people(&self) -> Result<Repo> {
        let tree = self.tree();
        // git refuses every answer about a repository whose folder is not there; and who deleted the folder has not deleted what is in here
        std::fs::create_dir_all(&tree).with_context(|| tree.display().to_string())?;
        Ok(self.git.on(tree))
    }

    /// One program at a time works on the blocks of a folder.
    pub fn alone(&self) -> Result<(Hold, File)> {
        let f = lock_file(&self.at.join("lock"))?;
        f.lock()?;
        let hold = self.git.hold(f)?;
        // what an earlier run left behind when it was killed; nobody else is here now
        for e in std::fs::read_dir(&self.at)?
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("tmp-"))
        {
            std::fs::remove_dir_all(e.path())?;
        }
        git::clear_dead_locks(&self.git.dir, false)?;
        // The same for big files that git-lfs asked us for. That way does not hold this lock, so only what nobody has written to for a day.
        for e in std::fs::read_dir(self.git.dir.join("lfs/tmp"))
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("cflk-"))
        {
            let age = e.metadata()?.modified()?.elapsed().unwrap_or_default();
            if age > std::time::Duration::from_secs(24 * 3600) {
                std::fs::remove_file(e.path())?;
            }
        }
        Ok((hold, self.store.hold()?))
    }

    /// Held while a folder is locked for the first time, which can take hours for an archive.
    pub fn making(&self) -> Result<File> {
        let f = File::create(self.at.join("making"))?;
        // `being_made` has it for an instant, and that is nobody who locks
        for _ in 0..20 {
            if f.try_lock().is_ok() {
                return Ok(f);
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        bail!("{} is being locked at this moment", self.place)
    }

    /// Whether somebody holds that. Only a look; several may take it at once.
    pub fn being_made(&self) -> Result<bool> {
        let f = File::create(self.at.join("making"))?;
        Ok(f.try_lock_shared().is_err())
    }

    /// One `cflk` at a time changes the files of a folder or git's list of them; a second one waits. `wait`: or gives up.
    pub fn work(&self, wait: bool) -> Result<Hold> {
        let f = lock_file(&self.at.join("work"))?;
        if wait {
            f.lock()?;
        } else {
            ensure!(
                f.try_lock().is_ok(),
                "another cflk is at work in {} at this moment",
                self.place
            );
        }
        let hold = self.git.hold(f)?;
        // Another cflk may have moved it while this one waited, or while it was busy with other folders. What lies at the old place by now is something else.
        let fitted = self.memo()?.fitted;
        ensure!(
            fitted.is_empty() || fitted == self.place,
            "{} was moved in this moment; the same command again",
            self.place
        );
        // what an earlier run left behind when it was killed; nobody else is here now, and no git that one has started either
        git::clear_dead_locks(&self.git.dir, false)?;
        self.recover()?;
        Ok(hold)
    }

    /// Before git works in here for somebody: whether every file lies where it belongs. Until then git takes some for deleted, and a commit made of that would
    /// delete them for everybody.
    pub fn complete(&self) -> Result<()> {
        let place = &self.place;
        ensure!(
            self.memo()?.laying == Laying::Over,
            "{place} was not opened completely; `cflk open` goes on with it"
        );
        ensure!(
            !self.broke_off()?,
            "{place} is being brought up to date at this moment, or that broke off; `cflk open` goes on with it"
        );
        Ok(())
    }

    /// Creates the repository of a new or newly opened folder. The memo comes last: without one it was never made to its end.
    pub fn create(outer: &Outer, memo: Memo) -> Result<()> {
        let id = &memo.head.unit;
        let at = outer.home.join(id);
        std::fs::create_dir_all(&at)?;
        let dir = at.join("git");
        git::init(&outer.common, &dir)?;
        let mut text = std::fs::read(dir.join("config"))?;
        // Who commits is the same as in the repository around it. The rest of its settings stays there: they are made for that one.
        let who = Repo::bare(&outer.common)
            .cmd([
                "config",
                "--local",
                "-z",
                "--get-regexp",
                r"^(user\.|gpg\.|commit\.gpgsign$)",
            ])
            .stdin(Stdio::null())
            .output()?;
        for one in split(&who.stdout) {
            // "section.name\nvalue", or "section.sub.name\nvalue"
            let Some((key, value)) = one.split_once('\n') else {
                continue;
            };
            let Some((section, name)) = key.rsplit_once('.') else {
                continue;
            };
            let section = match section.split_once('.') {
                Some((s, sub)) => format!("{s} {}", git::quoted(sub)),
                None => section.into(),
            };
            text.extend(format!("[{section}]\n\t{name} = {}\n", git::quoted(value)).bytes());
        }
        // Big files: cflk itself moves them, git-lfs only asks for them. The addresses are there because a `.lfsconfig` in the folder could name others.
        // `storage`: git-lfs may be told to keep its copies in one place for all repositories of a computer, or of several people. The open content of a
        // locked folder has to stay in here. The version: git-lfs would add that by itself, with `git config`, see `git::add_settings`.
        text.extend(
            format!(
                "[core]\n\tbare = false\n\tlogallrefupdates = true\n\tlockfilePid = true\n[remote \"origin\"]\n\turl = cflk::{id}\n\tfetch = +refs/heads/*:refs/remotes/origin/*\n[branch \"main\"]\n\tremote = origin\n\tmerge = refs/heads/main\n[lfs]\n\turl = https://locked.invalid\n\tpushurl = https://locked.invalid\n\tlocksverify = false\n\trepositoryformatversion = 0\n\tstorage = lfs\n\tstandalonetransferagent = cflk\n[lfs \"customtransfer.cflk\"]\n\tpath = cflk\n\targs = lfs-agent\n[filter \"lfs\"]\n\tclean = git-lfs clean -- %f\n\tsmudge = git-lfs smudge -- %f\n\tprocess = git-lfs filter-process\n\trequired = true\n"
            )
            .bytes(),
        );
        // Git would put its marks into the notes of two versions of a film, and then no film would lie there, only a broken note. See `lfs::merge`.
        let merge = "[merge \"lfs\"]\n\tname = big files\n\tdriver = cflk merge-notes %O %A %B\n";
        text.extend(merge.bytes());
        git::write_whole(&dir.join("config"), &text)?;
        // what lies beside a file while it is laid out, or after that was killed: open content, and no file of the folder
        git::set_excluded(
            &dir.join("info/exclude"),
            &["/.cflk-new-*".to_string(), "/.git*.cflk-*".to_string()],
            true,
        )?;
        if !memo.file {
            // `cflk` itself writes rules for big files in there. When two people save the first film and the first photo at the same time, both rules hold, and
            // nobody has to decide anything.
            let rule = b"/.gitattributes merge=union\n";
            git::write_whole(&dir.join("info/attributes"), rule)?;
        }
        on_disk(&at)?;
        memo.write(&at)
    }

    /// The pointer in the folder: from here on git works in there.
    pub fn point(&self) -> Result<()> {
        if !self.file {
            let spot = self.way();
            let text = format!(
                "gitdir: {}\n",
                git::relative(&spot, &self.git.dir).display()
            );
            let at = spot.join(".git");
            if std::fs::read(&at).ok().as_deref() != Some(text.as_bytes()) {
                git::write_whole(&at, text.as_bytes())?;
            }
        }
        Ok(())
    }

    /// The state of the folder, see `Look`.
    pub fn look(&self) -> Result<Look> {
        if !self.tree().is_dir() {
            return Ok(Look {
                gone: true,
                ..Look::default()
            });
        }
        self.look_by(&self.open()?)
    }

    /// The same by this list of its files. Its folder is there.
    pub fn look_by(&self, g: &Repo) -> Result<Look> {
        let mut look = Look::default();
        let mut ask = vec![
            "status",
            "--porcelain=v2",
            "--branch",
            "-z",
            "--no-renames",
            "--untracked-files=all",
            "--ignore-submodules=none",
        ];
        if self.file {
            // only the file itself, not its neighbours; and also when an ignore list of this person names it
            ask.extend(["--ignored=matching", "--", self.name()]);
        }
        for l in names(&g.bytes(&ask, None)?) {
            let l = l.as_bytes();
            let (kind, rest) = (l.first(), l.get(2..).unwrap_or_default());
            // the name is the last field; before it stand 7 more in a changed one, and 9 in one that both sides changed
            let name = |fields: usize| {
                let mut all = rest.splitn(fields + 1, |b| *b == b' ');
                all.nth(fields).map(|n| os(n).to_os_string())
            };
            match kind {
                Some(b'#') => {
                    let rest = String::from_utf8_lossy(rest);
                    if let Some(b) = rest.strip_prefix("branch.head ") {
                        look.branch = (b != "(detached)").then(|| b.to_string());
                    } else if let Some(u) = rest.strip_prefix("branch.upstream ") {
                        look.upstream = Some(u.to_string());
                    } else if let Some(ab) = rest.strip_prefix("branch.ab ") {
                        let (a, b) = ab.split_once(' ').context("git status")?;
                        let n = |t: &str| t[1..].parse::<u64>().context("git status");
                        look.apart = Some((n(a)?, n(b)?));
                    }
                    continue;
                }
                Some(b'1') => {
                    let name = name(7).context("git status")?;
                    if rest.first() != Some(&b'.') {
                        // "<what> <sub> <kind before> <kind noted> <kind here> <object before> <object noted> <name>"
                        let field = |n| {
                            let one = rest.split(|b| *b == b' ').nth(n);
                            one.map(|f| String::from_utf8_lossy(f).to_string())
                        };
                        let (Some(kind), Some(object)) = (field(3), field(6)) else {
                            bail!("git status says something unknown");
                        };
                        look.staged.push((name.clone(), kind, object));
                    }
                    match rest.get(1) {
                        Some(b'D') => look.missing.push(name),
                        _ if rest.starts_with(b"D") => {} // taken out of git's list
                        _ => look.written.push(name),
                    }
                }
                Some(b'u') => look.undecided.push(name(9).context("git status")?),
                Some(b'?' | b'!') => look.written.push(os(rest).to_os_string()),
                _ => bail!("git status says something unknown: {}", shown(os(l))),
            }
            look.changed += 1;
        }
        // A single file gets the rule for big files the moment somebody else's first big version arrives (`know_big`). The small one that lies here and is saved would
        // be a note by that rule, so when git looks into it once more, it says from then on that it has changed. Believed, that would be the end: there is nothing
        // to save, and theirs could never be joined, because something unsaved seems to lie in its way.
        if self.file
            && look.staged.is_empty()
            && !look.written.is_empty()
            && self.as_committed(g)?
        {
            look.written.clear();
            look.changed = 0;
        }
        if look.missing.len() + look.undecided.len() > 0 {
            let mut there = false;
            for n in names(&g.bytes(&["ls-files", "-z"], None)?) {
                if self.lies_here(&n)?.is_some() {
                    there = true;
                    break;
                }
            }
            look.gone = !there;
        }
        // What counts is the branch of the same name at the forge. Compared with another one, a new branch would look as if it were there already.
        let same = look.branch.as_ref().map(|b| format!("origin/{b}"));
        if look.upstream != same {
            look.apart = None;
        }
        if let (None, Some(b)) = (look.apart, &look.branch) {
            let up = format!("refs/remotes/origin/{b}");
            if g.there("HEAD")? && g.there(&up)? {
                let n = g.out(&[
                    "rev-list",
                    "--count",
                    "--left-right",
                    &format!("{up}...HEAD"),
                ])?;
                let (behind, ahead) = n.split_once('\t').context("git rev-list")?;
                look.apart = Some((ahead.parse()?, behind.parse()?));
            }
        }
        look.notes = lfs::notes_lie(self, g)?;
        Ok(look)
    }

    /// Whether a single locked file is, byte for byte, what the open branch has.
    fn as_committed(&self, g: &Repo) -> Result<bool> {
        // "<kind> blob <object> <size>\t<name>", with more spaces before a short size
        let has = g
            .out(&["ls-tree", "-l", "HEAD", "--", self.name()])
            .unwrap_or_default();
        let has = has.split('\t').next().unwrap_or_default();
        let has: Vec<&str> = has.split_whitespace().collect();
        let &[kind, _, object, size] = &has[..] else {
            return Ok(false); // nothing was committed yet
        };
        let len = std::fs::symlink_metadata(self.way()).map(|m| m.len());
        if !len.is_ok_and(|l| l.to_string() == size) {
            return Ok(false); // without reading a film for that
        }
        let has = Version {
            kind: kind.into(),
            object: object.into(),
        };
        let called = g.out(&["hash-object", "--no-filters", "--", self.name()])?;
        let called = [called.clone(), called];
        Ok(has.lies(mark(&self.way())?, &called, modes(g)?))
    }

    /// An error when somebody has to decide between two versions.
    fn decided(&self, look: &Look) -> Result<()> {
        if let Some((n, more)) = first_of(&look.undecided) {
            // only in a merge: when git puts one commit after the other (`git rebase`), the two sides are called the other way round
            let merge = self.git.there("MERGE_HEAD")?;
            let big = merge.then(|| lfs::undecided(&self.git)).transpose()?;
            let big = first_of(&big.unwrap_or_default()).map(|(n, _)| {
                format!(". Of the big file {n} yours lies there; `cflk git {} checkout --theirs {n}` takes the other one", self.place)
            });
            let big = big.unwrap_or_default();
            bail!("{0}: both sides changed {n}{more}. Put it right, then `cflk git {0} add {n}`, and save again{big}", self.place);
        }
        Ok(())
    }

    /// Everything that changed becomes a commit. `also`: files that belong in it even if an ignore list names them.
    pub fn commit(
        &self,
        outer: &Outer,
        look: &Look,
        message: &str,
        also: &[OsString],
    ) -> Result<bool> {
        let (g, place) = (self.open()?, &self.place);
        // Only `git add` tells that somebody has decided: git may leave both versions in the file, with marks of any length, or just one of them (a film,
        // or deleted on one side).
        self.decided(look)?;
        git::no_lfs_extension()?;
        let mut written = look.written.iter().map(|n| n.as_bytes());
        // git gives it a `/` at the end, and no other name has that
        if let Some(n) = written.find_map(|n| n.strip_suffix(b"/")) {
            return Err(foreign(place, &shown(os(n))));
        }
        if self.file {
            let name = self.name();
            // not there: then either it was taken out with git's own means, and what git has noted counts, or `gone` has stopped it before
            if git::lies(&self.way())? {
                if !self.as_committed(&g)? {
                    self.by_size(&g, &[name.into()])?;
                    let add = self.for_people()?;
                    add.out(&["add", "-f", "--", name])?;
                    if !in_another_form(&g, &look.staged)?.is_empty() {
                        add.out(&["add", "--renormalize", "--", name])?;
                    }
                }
            } else {
                ensure!(g.there("HEAD")?, "{place} does not lie here");
            }
        } else {
            self.stage(&g, look, also)?;
        }
        // "<mode before> <mode> <object before> <object> <what>", and the name
        let staged = split(&g.bytes(
            &[
                "diff",
                "--cached",
                "--raw",
                "-z",
                "--no-renames",
                "--no-ext-diff",
                "--ignore-submodules=none",
            ],
            None,
        )?);
        let less = staged.chunks(2).filter(|p| p[0].ends_with(" D"));
        let less: Vec<OsString> = less.filter_map(|p| p.get(1)).map(OsString::from).collect();
        for pair in staged.chunks(2) {
            // somebody has noted one himself, or the repository around it had it
            if pair[0].split(' ').nth(1) == Some("160000") {
                return Err(foreign(place, pair.get(1).map_or("", |n| n)));
            }
        }
        for i in outer.within(self)? {
            // it would travel with this folder's key, to people who may not open that one
            let i = &i.place[place.len() + 1..];
            ensure!(g.out(&["ls-files", "--", i])?.is_empty(), "{place} still holds {i}, which is locked by itself: `cflk git {place} rm -r -q --cached {i}`, and save again");
        }
        // Both sides joined, and the result is what was here before: that has to be written down too, or the next try joins them again.
        if staged.is_empty() && !g.there("MERGE_HEAD")? && g.there("HEAD")? {
            return Ok(false);
        }
        // By name, because it need not have been a person: git takes files away too when somebody names them to it (`git restore`), and says nothing about it (taken.rs).
        if !less.is_empty() {
            const MOST: usize = 50; // of a deleted archive nobody reads a hundred thousand
            let names = less.iter().take(MOST);
            let names: String = names.map(|n| format!("\n  {}", shown(n))).collect();
            let rest = match less.len().checked_sub(MOST + 1) {
                None => String::new(),
                Some(n) => format!(
                    "\n  and {} more; `cflk git {} log --name-status` names all of them",
                    n + 1,
                    word(place)
                ),
            };
            eprintln!(
                "cflk: {place}: {} file(s) deleted or renamed:{names}{rest}",
                less.len()
            );
        }
        // Git by itself waits for nothing, and after a power cut the branch could name a commit of which something is missing. So first everything that the commit
        // stands on, then itself, and last the branch.
        g.out(&["write-tree"])?;
        on_disk(&g.dir)?;
        let wait = "core.fsync=loose-object,reference";
        g.out(&["-c", wait, "commit", "-q", "--allow-empty", "-m", message])?;
        on_disk(&g.dir)?;
        Ok(true)
    }

    /// Notes all changes of a folder in git's list.
    fn stage(&self, g: &Repo, look: &Look, also: &[OsString]) -> Result<()> {
        // By name, and not `git add -A`: that reads every file once more that is as young as git's list, which takes its time with a film. And not `git add` with
        // these names: that compares every file with every name, which takes three minutes for 100,000 mails and hours for a million.
        let (add, tree) = (self.for_people()?, self.tree());
        let take = |names: &[&OsStr]| -> Result<Vec<Listed>> {
            if !names.is_empty() {
                // An archive takes minutes, and an editor deletes files of its own meanwhile. What is gone when git gets to it (`--remove`) is not there, as if this had
                // begun a moment later; without that git would give up on all the others too.
                let how = ["--add", "--remove", "--replace", "-z", "--stdin"];
                add.feed(&[&["update-index"], &how[..]].concat(), &list(names))?;
            }
            // For a name that it does not allow git has only a remark, and goes on. Nobody would hear that this file is saved nowhere.
            let now = listed_now(g)?;
            let have: BTreeSet<&OsStr> = now.iter().map(|(n, ..)| n.as_os_str()).collect();
            for n in names.iter().filter(|n| !have.contains(*n)) {
                ensure!(
                    !git::lies(&tree.join(n))?,
                    "{}/{}: git takes no file of that name; it needs another one",
                    self.place,
                    shown(n)
                );
            }
            Ok(now)
        };
        let rule_file = OsStr::new(".gitattributes");
        let mut rules = self.by_size(g, &look.written)?;
        // Some editors take a file away and write it again, so by now it may be back. Git looks at each of them once more here and writes its list only once. In two
        // steps, a death between them would leave a list without a file that lies here, and when an ignore list names that too, nobody would ever see it.
        // Not `git add` with their names: where the file was there may be a folder now, and all of that would go along, also what an ignore list names.
        let (mut near, mut behind) = (Vec::new(), Vec::new());
        for n in &look.missing {
            // git refuses to look behind a link
            let which = self.blocked(n)?.map_or(&mut near, |_| &mut behind);
            which.push(n.as_os_str());
        }
        for (how, some) in [
            (&["--add", "--remove"][..], near),
            (&["--force-remove"], behind),
        ] {
            if !some.is_empty() {
                let how = [&["update-index"], how, &["-z", "--stdin"]].concat();
                add.feed(&how, &list(&some))?;
            }
        }
        // Somebody has changed the rules himself, or has deleted the file with them because he does not know what it is. Then every file may have another form than they
        // want, and whoever opens the folder on another computer would find films changed that nobody has touched. So what is big gets its rule back, before anything is
        // taken in by the wrong ones. And only here: as long as git's list still has the file with the rules, git goes by that one when none lies there.
        let is_rules = |n: &OsString| Path::new(n).file_name() == Some(rule_file);
        let mut changed = look.written.iter().chain(&look.missing);
        let changed = changed.any(is_rules) || look.staged.iter().any(|(n, ..)| is_rules(n));
        if changed {
            let listed = listed_now(g)?;
            let others = in_another_form(g, &listed)?;
            let others = others.into_iter().map(|n| n.to_os_string());
            let all: Vec<OsString> = look.written.iter().cloned().chain(others).collect();
            let back = self.by_size(g, &all)?;
            if !back.is_empty() {
                eprintln!("cflk: {}: .gitattributes says what is kept as a big file, and big ones without a rule are here; the rules are back", self.place);
            }
            rules.extend(back);
        }
        let mut all: Vec<&OsStr> = Vec::new();
        for n in &look.missing {
            // back only now; what comes even later is a new file, and the next save takes it in
            if self.lies_here(n)?.is_some() {
                all.push(n);
            }
        }
        for n in &look.written {
            // and one that an editor needs only for a moment may be gone again
            if git::lies(&tree.join(n))? {
                all.push(n);
            }
        }
        if !rules.is_empty() {
            all.push(rule_file);
        }
        let now = take(&all)?;
        let noted = in_another_form(g, if changed { &now } else { &look.staged })?;
        if !rules.is_empty() || !noted.is_empty() {
            // Earlier files of the same ending follow a new rule at once, or git would show them as changed from now on. Only these, not the whole folder.
            let done: BTreeSet<&OsStr> = all.into_iter().collect();
            let follows = |n: &OsStr| !done.contains(n) && rules.iter().any(|r| r.meets(n));
            let (mut again, mut blank) = (Vec::new(), Vec::new());
            for (n, kind, id) in now.iter().filter(|(_, kind, _)| kind.starts_with("100")) {
                if (noted.contains(n.as_os_str()) || follows(n)) && git::lies(&tree.join(n))? {
                    again.push(n.as_os_str());
                    blank.extend(format!("{kind} {id} 0\t").bytes());
                    blank.extend(n.as_bytes());
                    blank.push(0);
                }
            }
            // For git nothing has changed in them. So first it forgets what it knows of the files, then it reads them again, by the rules that hold now.
            add.feed(&["update-index", "-z", "--index-info"], &blank)?;
            take(&again)?;
        }
        if also.is_empty() {
            return Ok(());
        }
        let have = names(&g.bytes(&["ls-files", "-z"], None)?);
        let have: BTreeSet<&OsString> = have.iter().collect();
        let more: Vec<OsString> = also.iter().filter(|n| !have.contains(n)).cloned().collect();
        if !more.is_empty() {
            let rules = self.by_size(g, &more)?;
            let mut all: Vec<&OsStr> = more.iter().map(|n| n.as_os_str()).collect();
            if !rules.is_empty() {
                all.push(rule_file);
            }
            take(&all)?;
        }
        Ok(())
    }

    /// Writes the rule for big files into the folder's `.gitattributes`; a single locked file has it beside the repository. Returns the new rules. An error when
    /// one of these files is only the note of a big one that is nowhere.
    fn by_size(&self, g: &Repo, all: &[OsString]) -> Result<Vec<Rule>> {
        let top = self.tree();
        let notes = lfs::notes_among(&top, all);
        if let Some((n, more)) = first_of(&lfs::without_content(self, &notes)?) {
            let n = if self.file {
                self.place.clone()
            } else {
                format!("{}/{n}", self.place)
            };
            bail!("{n}{more} is only the note of a big file, and the file itself has never been in {}. Fetch it where the note comes from (`cflk open <file>` in a locked folder, `git lfs pull` in an ordinary repository) and put it here, or take the note away; then once more", self.place);
        }
        let big: Vec<&OsStr> = all
            .iter()
            .map(|n| n.as_os_str())
            .filter(|n| {
                let p = top.join(n);
                // Also the note of one, on a computer that leaves big files out. Where no rule holds for its new name, the others would get the film and git would
                // tell them that it was changed. It is a text, so the rule is for this name alone.
                notes.contains_key(*n)
                    || std::fs::symlink_metadata(&p).is_ok_and(|m| {
                        m.is_file() && (m.len() >= HUGE || (m.len() >= BIG && !is_text(&p)))
                    })
            })
            .collect();
        if big.is_empty() {
            return Ok(Vec::new());
        }
        let file = if self.file {
            g.dir.join("info/attributes")
        } else {
            top.join(".gitattributes")
        };
        let was = mark(&file)?;
        let mut all = git::read_or_empty(&file)?;
        let known = g.bytes(
            &["check-attr", "-z", "--stdin", "filter"],
            Some(&list(&big)),
        )?;
        let known = names(&known); // name, "filter", value, name, …
        let mut rules = BTreeSet::new();
        for (n, _) in big
            .iter()
            .zip(known.chunks(3))
            .filter(|(_, k)| k[2] != "lfs")
        {
            let mut parts = n.as_bytes().rsplitn(2, |b| *b == b'.');
            let ending = parts.next().filter(|e| {
                parts.next().is_some()
                    && !e.is_empty()
                    && e.iter().all(|b| b.is_ascii_alphanumeric())
                    && !is_text(&top.join(n))
            });
            rules.insert(match ending {
                _ if self.file => Rule::All,
                Some(e) => Rule::Ending(String::from_utf8_lossy(e).into()),
                None => Rule::Name(n.to_os_string()),
            });
        }
        if rules.is_empty() {
            return Ok(Vec::new());
        }
        if !git::plain()
            .args(["lfs", "version"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
        {
            eprintln!(
                "cflk: git-lfs is not installed: {} big file(s) are stored like small ones",
                big.len()
            );
            return Ok(Vec::new());
        }
        ensure!(
            was.is_none_or(|m| m.kind() != "120000"),
            "{} is a link; what is written there would go elsewhere",
            file.display()
        );
        if !all.is_empty() && !all.ends_with(b"\n") {
            all.push(b'\n');
        }
        all.extend(rules.iter().flat_map(|r| r.line().into_bytes()));
        ensure!(
            write_over(&file, was, &all)?,
            "{}: {} was written in this very moment; the same command again",
            self.place,
            file.display()
        );
        Ok(rules.into_iter().collect())
    }

    /// Commit and push; when somebody else was faster, theirs is joined first.
    pub fn save(&self, keys: &dyn KeyServer, outer: &Outer, message: &str) -> Result<bool> {
        let place = &self.place;
        let _work = self.work(true)?;
        let memo = self.memo()?;
        ensure!(
            memo.laying == Laying::Over,
            "{place} was not opened completely; `cflk open` goes on with it"
        );
        self.stand(outer)?; // before the look, see there
        let look = self.look()?;
        for around in outer.all_around(place, &self.id)? {
            if !around.holds()? {
                continue;
            }
            ensure!(
                !memo.locking,
                "{place} is not locked completely; `cflk lock {place}` once more finishes it"
            );
            let (it, git) = around.called();
            bail!("{it} holds {place} open again, and git may have written that over what lay here. Look at it with `cflk git {place} diff`; `cflk git {place} restore <file>` brings back what was saved. Then `{git} rm -r --cached {}`, and save again", around.inside);
        }
        if look.gone {
            if let Some((what, _)) = outer.moved_by_hand(self)? {
                bail!("{place}: {what}");
            }
        }
        ensure!(!look.gone, "nothing of {place} lies here any more, at least not under the old names; `cflk open` brings it back. If all of it has other names now, or is to go: `cflk git {place} rm -r -q --cached .`, and save again");
        let b = look.branch.clone().with_context(|| format!("{place}: no branch lies open but an older version; `git switch main` in there, or a new branch, then save"))?;
        if let Some(n) = self.taken(outer, &look)?.first() {
            let n = shown(n);
            bail!("{place}: {n} is missing here, and a repository around it once held it open; switching that one to an old version and back takes such files away. `cflk open` brings back what is missing. What is to go: `cflk git {place} rm -q --cached {n}`, and save again");
        }
        // Somebody may have deleted the `.git` file in there because he does not know it. Without it git works in the repository around it, and the guard, which git asks
        // before this commit, would take what is saved here for something that lies open out there.
        self.point()?;
        // commits made by hand and a branch that is new are news for the forge too
        let new = self.commit(outer, &look, message, &[])?
            || look.unsent()
            || memo.renamed
            || memo.older.is_some();
        guard::save(outer, self)?;
        let want = Want {
            from: Some(format!("refs/heads/{b}")),
            to: format!("refs/heads/{b}"),
            force: false,
        };
        let up = format!("refs/remotes/origin/{b}");
        for _ in 0..20 {
            let said = self.push(keys, std::slice::from_ref(&want), Again::Nothing, None)?;
            if said.iter().all(|(_, no)| no.is_none()) {
                if look.upstream.is_none() {
                    // as `git push -u` would: from now on `git pull` in there knows where to look
                    self.git
                        .out(&["branch", "-q", &format!("--set-upstream-to={up}"), &b])?;
                }
                return Ok(new);
            }
            if let Some(no) = said
                .iter()
                .filter_map(|(_, no)| no.as_ref())
                .find(|no| *no != FETCH_FIRST)
            {
                if no == ENDED && self.memo()?.ending {
                    return Ok(new); // from here it goes into the repository around it
                }
                bail!("{place}, {b}: {no}");
            }
            // somebody pushed before: theirs is here already, join it and try again
            if !self.take(keys, outer, &up)? {
                self.decided(&self.look()?)?;
                bail!("{place}: something was written in it just now, in a file that somebody else has saved too; the same command again");
            }
        }
        bail!("others save in {place} all the time; try again later")
    }

    /// Puts right what was killed while files changed their places. False: nothing was.
    pub fn mend(&self) -> Result<bool> {
        let broken = self.broke_off()? || git::lies(&self.aside())?;
        if broken {
            drop(self.work(true)?); // it does that first
        }
        Ok(broken)
    }

    /// Takes over what the forge has; own unsaved work is never touched. `look`: from just now.
    pub fn renew(
        &self,
        keys: &dyn KeyServer,
        outer: &Outer,
        mut look: Look,
    ) -> Result<&'static str> {
        if self.mend()? {
            look = self.look()?; // what was seen just now is nobody's work
        }
        let both = "has changes on both sides: `cflk save` joins them";
        match (&look.branch, look.apart) {
            (None, _) => return Ok("shows an older version and was left as it is"),
            (_, None | Some((_, 0))) => return Ok("is up to date"),
            (_, Some((0, _))) => {}
            _ => return Ok(both),
        }
        let _work = self.work(true)?;
        // a `cflk save` may have been at work here until now
        let look = self.look()?;
        Ok(match (&look.branch, look.apart) {
            (Some(b), Some((0, _)))
                if self.take(keys, outer, &format!("refs/remotes/origin/{b}"))? =>
            {
                "brought up to date"
            }
            _ => both,
        })
    }

    /// Lays the files of a newly opened folder out. In this order: hidden from the repository around it, the files, and last the pointer that
    /// makes git work in there. Killed in between, the next `cflk open` goes on; until then nothing can be saved, missing files would count as
    /// deleted. `head`: only the first time. What was begun is finished as it was begun, and brought up to date afterwards: files of two
    /// states side by side would look like somebody's changes.
    pub fn lay_out(&self, keys: &dyn KeyServer, outer: &Outer, head: Option<&Head>) -> Result<()> {
        no_link_on(&self.top, Path::new(&self.place))?;
        std::fs::create_dir_all(self.tree())?; // first, or `work` leaves alone what broke off in it
        self.stand(outer)?;
        let _work = self.work(true)?;
        let g = self.open()?;
        if let Some(head) = head {
            let branch = format!("refs/heads/{}", head.branch);
            g.out(&["symbolic-ref", "HEAD", &branch])?;
            if let Some(tip) = head.refs.get(&branch) {
                g.out(&["update-ref", &branch, tip])?;
            }
            if head.branch != "main" {
                let section = format!("[branch {}]\n", git::quoted(&head.branch));
                let merge = git::quoted(&branch);
                git::add_settings(&self.git.dir, |text| {
                    if text.contains(&section) {
                        String::new()
                    } else {
                        format!("{section}\tremote = origin\n\tmerge = {merge}\n")
                    }
                })?;
            }
            if let Some(n) = self.foreign(&g, outer)? {
                bail!("something else lies there already ({n}); it was left alone. Move it away, then `cflk open` again");
            }
        }
        if let Some(j) = self.journal()? {
            // Killed while it was joined, and then somebody took all of it away. Git's list may speak of that join already, and by that list the files are written now.
            self.forget(&g, &j)?;
        }
        on_disk(&self.git.dir)?;
        let one = outer.alone()?;
        outer.fit(self)?;
        drop(one);
        self.change(|m| (m.laying, m.notes) = (Laying::Files, true))?;
        if g.there("HEAD")? {
            self.check_out(&g)?;
        }
        self.point()?;
        on_disk(&self.tree())?;
        self.change(|m| m.laying = Laying::Over)?;
        self.all_here(outer)?;
        // The big ones last, and their notes before: whatever is missing then is named, and the next `cflk open` tries again.
        self.fill(keys, None).map(drop)
    }

    /// Something at the place of a folder that is about to be opened, and not the same in it. It must not stay there: the next `cflk save` would
    /// take it in, for everybody who has the right to that folder. And its place was chosen by somebody else, perhaps for that very reason.
    fn foreign(&self, g: &Repo, outer: &Outer) -> Result<Option<String>> {
        g.out(if g.there("HEAD")? {
            &["read-tree", "HEAD"]
        } else {
            &["read-tree", "--empty"]
        })?;
        if self.file {
            let same =
                g.yes(&["diff", "--quiet", "--no-ext-diff"])? && !g.out(&["ls-files"])?.is_empty();
            return Ok((git::lies(&self.way())? && !same).then(|| self.name().to_string()));
        }
        let inner = outer.within(self)?;
        for i in &inner {
            // they would get into that one, and with its next `cflk save` to others
            let n = &i.place[self.place.len() + 1..];
            ensure!(g.out(&["ls-files", "--", n])?.is_empty(), "{0} still holds {n}, which is locked by itself; whoever locked that has to `cflk save` {0} too, then `cflk open` again", self.place);
        }
        let more = split(&g.bytes(&["ls-files", "--others", "-z"], None)?);
        let more = more.iter().find(|n| {
            let n = format!("{}/{}", self.place, n.trim_end_matches('/'));
            !inner.iter().any(|i| n == i.place || beneath(&n, &i.place))
        });
        if let Some(n) = more {
            return Ok(Some(shown(n)));
        }
        let other = g.bytes(
            &[
                "diff",
                "--name-only",
                "--no-ext-diff",
                "--diff-filter=d",
                "-z",
            ],
            None,
        )?;
        Ok(split(&other).first().map(shown))
    }

    fn check_out(&self, g: &Repo) -> Result<()> {
        let tree = self.tree();
        // git's list is there already: `foreign` has read it, or it is the one of a folder whose files are gone, with what was noted for the next
        // commit and is in no commit yet. In the middle of joining it names a file up to three times.
        let undecided = names(&g.bytes(&["diff", "--name-only", "--diff-filter=U", "-z"], None)?);

        // Written beside their place and then moved there whole: a file that is there is complete, also after a power cut. What already lay there
        // stays as it is.
        let all = g.bytes(&["ls-files", "-z"], None)?;
        let all: BTreeSet<&[u8]> = all.split(|b| *b == 0).filter(|n| !n.is_empty()).collect();
        let aside = self.beside()?;
        let new = aside.join("new");
        for n in &undecided {
            if is_free(&tree.join(n))? {
                // git writes over what lies there, so it writes beside it
                std::fs::create_dir_all(&new)?;
                let mut aside = g.clone();
                aside.tree = Some(new.clone());
                // both together; or the only one there is, when the other side has deleted it
                for which in ["-m", "--ours", "--theirs"] {
                    let mut c = aside.cmd(["checkout", "-q", which, "--"]);
                    let c = c.arg(n).stderr(Stdio::null());
                    if c.status()?.success() && git::lies(&new.join(n))? {
                        on_disk(&tree)?;
                        put(&new.join(n), &tree, n)?;
                        break;
                    }
                }
            }
        }
        let absent = || -> Result<Vec<&[u8]>> {
            let mut out = Vec::new();
            for n in &all {
                if is_free(&tree.join(os(n)))? {
                    out.push(*n);
                }
            }
            Ok(out)
        };
        let want = absent()?;
        if !want.is_empty() {
            self.install(g, &tree, &new, &want)?;
        }
        let _ = std::fs::remove_dir_all(&aside);
        let _ = g.ok(&["update-index", "-q", "--refresh"]);
        let missing = absent()?.len();
        ensure!(
            missing == 0,
            "{missing} files of {} could not be written",
            self.place
        );
        let differ = g.out(&["diff", "--name-only", "--no-ext-diff"])?;
        if !differ.is_empty() {
            eprintln!("cflk: {} file(s) that already lay in {} differ from the locked ones and were left as they are", differ.lines().count(), self.place);
        }
        Ok(())
    }

    /// Lets git write these files beside their place, and moves them there. When git was killed or failed, any of them may be cut short: then
    /// none is taken, and each half is tried by itself, down to the one file that cannot be written.
    fn install(&self, g: &Repo, tree: &Path, new: &Path, names: &[&[u8]]) -> Result<()> {
        let _ = std::fs::remove_dir_all(new);
        let list: Vec<u8> = names
            .iter()
            .flat_map(|n| [n, &b"\0"[..]].concat())
            .collect();
        let to = format!("--prefix=.cflk-new-{}/new/", self.id);
        if let Err(e) = g.feed(&["checkout-index", "-q", "-z", "--stdin", &to], &list) {
            if names.len() > 1 {
                let (a, b) = names.split_at(names.len() / 2);
                self.install(g, tree, new, a)?;
                self.install(g, tree, new, b)?;
            } else {
                eprintln!("cflk: {}: {e:#}", self.place);
            }
            return Ok(()); // what is missing is counted at the end
        }
        on_disk(tree)?;
        for n in names {
            put(&new.join(os(n)), tree, os(n))?;
        }
        std::fs::remove_dir_all(new)?;
        Ok(())
    }

    /// Puts the big files in the place of their notes. For git such a note counts as the file, unchanged; so the memo says that some may still lie here, and
    /// each `cflk open` tries again until none does. `asked`: only at this place in the folder ("" is all of it), because somebody has asked for exactly that;
    /// without it a computer that leaves big files out gets none that would have to be fetched. How many are still missing there.
    pub fn fill(&self, keys: &dyn KeyServer, asked: Option<&str>) -> Result<usize> {
        let (g, tree) = (self.open()?, self.tree());
        let note = |f: &lfs::Tracked| lfs::is_only_a_note(&tree, f);
        let (mut all, before) = (lfs::tracked(&g)?, self.memo()?.notes);
        if before && !all.is_empty() {
            // An earlier run may have been killed after it had placed a file and before git knew, and then git takes that one for changed.
            let young = names(&g.bytes(&["diff-files", "--name-only", "-z"], None)?);
            let there = all.iter().filter(|f| young.contains(&f.name) && !note(f));
            lfs::known(&g, &there.collect::<Vec<_>>())?;
        }
        all.retain(note);
        let left_out = asked.is_none() && !all.is_empty() && lfs::on_demand(self)?;
        if let Some(place) = asked.filter(|p| !p.is_empty()) {
            all.retain(|f| {
                let n = f.name.to_string_lossy();
                n == place || beneath(&n, place)
            });
        }
        let some = |f: &lfs::Tracked| !left_out || lfs::is_copied(self, f);
        let (now, later): (Vec<_>, Vec<_>) = all.into_iter().partition(some);
        if !now.is_empty() {
            self.change(|m| m.notes = true)?;
        }
        let these: BTreeSet<OsString> = now.iter().map(|f| f.name.clone()).collect();
        // in portions, so that they do not lie on the disk twice for longer than a moment
        for some in lfs::portions(now, 500, |f| f.size) {
            lfs::bring(self, keys, &some)?;
        }
        let missing = match these.len() {
            0 => 0,
            _ => lfs::tracked(&g)?
                .iter()
                .filter(|f| these.contains(&f.name) && note(f))
                .count(),
        };
        self.change(|m| m.notes = missing > 0)?;
        if missing > 0 {
            eprintln!("cflk: {missing} big file(s) of {} could not be fetched; notes lie in their place. `cflk open` tries again", self.place);
        }
        if !later.is_empty() {
            let size = later.iter().fold(0u64, |n, f| n.saturating_add(f.size));
            eprintln!("cflk: {}: {} big file(s), {} MB, were left out, as git-lfs is set on this computer; `cflk open <file or folder>` fetches them", self.place, later.len(), size.div_ceil(1_000_000));
        }
        Ok(missing)
    }
}

/// A file in git's list: name, kind and object.
type Listed = (OsString, String, String);

fn listed_now(g: &Repo) -> Result<Vec<Listed>> {
    let mut out = Vec::new();
    for l in &names(&g.bytes(&["ls-files", "--stage", "-z"], None)?) {
        // "<kind> <object> 0\t<name>"
        let at = l.as_bytes().iter().position(|b| *b == b'\t');
        let (what, name) = l.as_bytes().split_at(at.context("git ls-files")?);
        let mut what = std::str::from_utf8(what)?.split(' ');
        let (Some(kind), Some(id)) = (what.next(), what.next()) else {
            bail!("git ls-files says something unknown");
        };
        out.push((os(&name[1..]).to_os_string(), kind.into(), id.into()));
    }
    Ok(out)
}

/// Which of the files that somebody has noted with git's own means have another form there than the rules for big files want by now: a film as it is, from before there
/// was a rule, or only a note under a name without one. `git add` leaves that so, because the file has not changed since; and everybody else would find it changed.
fn in_another_form<'a>(g: &Repo, noted: &'a [Listed]) -> Result<BTreeSet<&'a OsStr>> {
    let mut files: Vec<_> = noted.iter().collect();
    files.retain(|(_, kind, _)| kind.starts_with("100"));
    if files.is_empty() {
        return Ok(BTreeSet::new());
    }
    let called: Vec<&OsStr> = files.iter().map(|(n, ..)| n.as_os_str()).collect();
    let ask = ["check-attr", "-z", "--stdin", "filter"];
    let known = names(&g.bytes(&ask, Some(&list(&called)))?); // name, "filter", value, name, …
    let ids: Vec<&str> = files.iter().map(|(.., id)| id.as_str()).collect();
    let notes = lfs::among(g, &ids)?;
    let all = files.iter().zip(known.chunks(3));
    let wrong = all.filter(|((.., id), k)| (k[2] == "lfs") != notes.contains_key(id));
    Ok(wrong.map(|((n, ..), _)| n.as_os_str()).collect())
}

/// Which files go through Git LFS.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
pub enum Rule {
    /// A single locked file.
    All,
    Ending(String),
    /// One without an ending, or a text of 64 MiB: only that one.
    Name(OsString),
}

impl Rule {
    fn meets(&self, name: &OsStr) -> bool {
        match self {
            Rule::All => true,
            Rule::Ending(e) => {
                let n = name.as_bytes().strip_suffix(e.as_bytes());
                n.is_some_and(|n| n.ends_with(b"."))
            }
            Rule::Name(n) => n == name,
        }
    }

    pub fn line(&self) -> String {
        let name = match self {
            Rule::All => "*".into(),
            Rule::Ending(e) => format!("*.{e}"),
            Rule::Name(n) => {
                let mut one = vec![b'/'];
                for b in n.as_bytes() {
                    // a sign in the name is only that sign, and the name no pattern
                    if b"*?[]\\!#".contains(b) {
                        one.push(b'\\');
                    }
                    one.push(*b);
                }
                git::quoted_name(&one)
            }
        };
        format!("{name} filter=lfs diff=lfs merge=lfs -text\n")
    }
}

/// A name as git gives it: any bytes.
pub fn os(name: &[u8]) -> &std::ffi::OsStr {
    std::os::unix::ffi::OsStrExt::from_bytes(name)
}

/// It would arrive as an empty folder with a number, and its content would be missing for everybody else without a word.
pub fn foreign(place: &str, n: &str) -> anyhow::Error {
    anyhow!("{place}/{n} is a repository of its own; its content would not be locked. Lock what is in it there (`cflk lock` in that repository), or put it elsewhere")
}

/// A name for the terminal, which obeys some signs.
pub fn shown(name: impl AsRef<OsStr>) -> String {
    name.as_ref()
        .to_string_lossy()
        .replace(|c: char| c.is_control(), "?")
}

/// The first of these names, and how many more there are.
fn first_of(all: &[OsString]) -> Option<(String, String)> {
    let more = match all.len().checked_sub(1)? {
        0 => String::new(),
        n => format!(" (and {n} more)"),
    };
    Some((shown(&all[0]), more))
}

/// An error of one folder among several, with its name in front, but not twice.
pub fn about(place: &str, e: &anyhow::Error) -> String {
    let (name, said) = (format!("{place}: "), format!("{e:#}"));
    match said.starts_with(&name) {
        true => said,
        false => name + &said,
    }
}

pub fn beneath(place: &str, over: &str) -> bool {
    place.strip_prefix(over).is_some_and(|r| r.starts_with('/'))
}

/// Git's lists with a zero byte after each name. Byte for byte: for every name that leads back to a file.
pub fn names(list: &[u8]) -> Vec<OsString> {
    let all = list.strip_suffix(b"\0").unwrap_or(list);
    if all.is_empty() {
        return Vec::new();
    }
    all.split(|b| *b == 0)
        .map(|n| os(n).to_os_string())
        .collect()
}

/// The other way round.
pub fn list(names: &[&OsStr]) -> Vec<u8> {
    names
        .iter()
        .flat_map(|n| [n.as_bytes(), b"\0"].concat())
        .collect()
}

/// The same as text: for places, which are always text, and for people.
pub fn split(list: &[u8]) -> Vec<String> {
    let all = String::from_utf8_lossy(list);
    all.split_terminator('\0').map(String::from).collect()
}

/// As git decides it: no zero byte near the beginning.
fn is_text(p: &Path) -> bool {
    let mut start = Vec::new();
    File::open(p).is_ok_and(|f| f.take(8000).read_to_end(&mut start).is_ok()) && !start.contains(&0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rule_meets_what_its_line_means() {
        let pdf = |n: &str| Rule::Ending("pdf".into()).meets(OsStr::new(n));
        assert!(pdf("a/b.pdf") && pdf(".pdf"));
        assert!(!pdf("a/bpdf") && !pdf("a/b.PDF"));
        let line = |n: &[u8]| Rule::Name(os(n).to_os_string()).line();
        let end = "filter=lfs diff=lfs merge=lfs -text\n";
        assert_eq!(line(b"a b/x\"y"), format!("\"/a b/x\\\"y\" {end}"));
        assert_eq!(line(b"F\xfcr"), format!("\"/F\\374r\" {end}"));
        assert_eq!(line(b"a*"), format!("\"/a\\\\*\" {end}"));
    }
}
