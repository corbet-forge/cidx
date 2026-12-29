//! One locked folder (or file) on this computer.
//!
//! The open folder is an ordinary Git repository: its repository lies in `<outer .git>/cflk/<number>/git`, and a `.git` file in the folder points
//! there. So everything git can do works inside (history, merges, blame), and the outer repository sees none of it, not even the name: the
//! folder is on the outer repository's own ignore list on this computer. A locked folder in a locked folder is simply the same thing again.

use crate::{
    git::{self, Repo},
    keys::{KeyError, KeyServer},
    store::{check_place, is_number, random_hex, Head, Store},
    sync::{Want, FETCH_FIRST},
};
use anyhow::{bail, ensure, Context, Result};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{Read, Write},
    path::{Path, PathBuf},
    process::Stdio,
};

/// From this size on a file that is not text goes through Git LFS, with all others of its ending. Such files do not shrink against their earlier
/// version, so a pack gains nothing; one by one they can be sent on where an upload broke off, and fetched only when they are wanted.
const BIG: u64 = 1 << 20;
/// From here on everything does, text too: git holds a file it packs in memory.
const HUGE: u64 = 64 << 20;

pub struct Unit {
    pub id: String,
    pub at: PathBuf,
    pub git: Repo,
    pub store: Store,
    /// These two are written once and never change, so they are read once.
    place: String,
    file: bool,
}

impl Unit {
    pub fn load(at: &Path) -> Result<Unit> {
        let id = at
            .file_name()
            .and_then(|n| n.to_str())
            .context("no locked folder")?
            .to_string();
        ensure!(is_number(&id), "not the number of a locked folder: {id}");
        let common = at
            .parent()
            .and_then(Path::parent)
            .context("no repository around the locked folder")?;
        let git = Repo::bare(at.join("git"));
        let remote = git
            .get("cflk.remote")?
            .context("this is no locked folder")?;
        let place = git
            .get("cflk.place")?
            .context("the place of the locked folder is not known")?;
        let file = git.get("cflk.file")?.as_deref() == Some("true");
        let store = Store::at(common, &remote)?;
        Ok(Unit {
            id,
            at: at.into(),
            git,
            store,
            place,
            file,
        })
    }

    pub fn place(&self) -> Result<String> {
        Ok(self.place.clone())
    }

    pub fn is_file(&self) -> bool {
        self.file
    }

    /// The highest state seen so far.
    pub fn turn(&self) -> Result<u64> {
        let t = self.git.get("cflk.turn")?;
        t.map_or(Ok(0), |t| {
            t.parse()
                .with_context(|| format!("cflk.turn of {}: {t:?}", self.place))
        })
    }

    /// One program at a time works on the blocks of a folder.
    pub fn alone(&self) -> Result<(File, File)> {
        let f = File::create(self.at.join("lock"))?;
        f.lock()?;
        // what an earlier run left behind when it was killed; nobody else is here now
        for e in std::fs::read_dir(&self.at)?
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("tmp-"))
        {
            std::fs::remove_dir_all(e.path())?;
        }
        Ok((f, self.store.hold()?))
    }

    /// The repository together with its open files.
    pub fn open(&self, top: &Path) -> Result<Repo> {
        let place = top.join(self.place()?);
        let tree = if self.is_file() {
            place.parent().context("no folder")?.to_path_buf()
        } else {
            place
        };
        // one repository can have several working copies (`git worktree`); a locked folder is open in one of them only
        let own = self.git.dir.join(
            self.git
                .get("core.worktree")?
                .context("no folder is named")?,
        );
        if let Ok(own) = own.canonicalize() {
            ensure!(
                tree.canonicalize().is_ok_and(|t| t == own),
                "{} is open in another working copy: {}",
                self.place()?,
                own.display()
            );
        }
        Ok(Repo::with_tree(&self.git.dir, tree))
    }

    /// Held while a folder is locked for the first time, which can take hours for an archive.
    fn making(&self) -> Result<File> {
        let f = File::create(self.at.join("making"))?;
        ensure!(
            f.try_lock().is_ok(),
            "{} is being locked at this moment",
            self.place()?
        );
        Ok(f)
    }

    /// None when no branch lies open but an older version (`git checkout <commit>`), or in the middle of a rebase.
    fn branch(&self) -> Option<String> {
        // not `--short`: with a tag of the same name that gives `heads/main`
        let all = self.git.out(&["symbolic-ref", "-q", "HEAD"]).ok()?;
        all.strip_prefix("refs/heads/").map(String::from)
    }

    /// How far the forge is with the branch that lies open: what it does not have yet, as arguments for `git rev-list`.
    pub fn ahead(&self) -> Vec<String> {
        let up = format!("refs/remotes/origin/{}", self.branch().unwrap_or_default());
        if self.git.there(&up).unwrap_or(false) {
            vec!["HEAD".into(), "--not".into(), up]
        } else {
            vec!["HEAD".into()]
        }
    }

    /// It is at the forge, but the repository around it does not leave it alone yet: the end of `lock` was interrupted.
    fn half_locked(&self) -> Result<bool> {
        Ok(self.git.get("cflk.locking")?.is_some())
    }

    /// Its files are still being laid out, or that was interrupted: a missing file does not mean that somebody deleted it.
    pub fn unfinished(&self) -> Result<bool> {
        Ok(self.git.get("cflk.unfinished")?.is_some())
    }

    /// Creates the repository of a new or newly opened folder.
    fn create(
        outer: &Outer,
        id: &str,
        place: &str,
        file: bool,
        remote: &str,
        emergency: &[String],
    ) -> Result<Unit> {
        let at = outer.common.join("cflk").join(id);
        std::fs::create_dir_all(&at)?;
        let dir = at.join("git");
        let made = git::plain()
            .args([
                "init",
                "-q",
                "--bare",
                "--template=",
                "--initial-branch=main",
            ])
            .arg(&dir)
            .stdout(Stdio::null())
            .status()?;
        ensure!(made.success(), "git init failed");
        let g = Repo::bare(&dir);
        let spot = outer.top.join(place);
        let tree = if file {
            spot.parent().context("no folder")?
        } else {
            &spot
        };
        let tree = git::relative(&dir, tree).to_string_lossy().into_owned();
        let url = format!("cflk::{id}");
        let mut set: Vec<(&str, &str)> = vec![
            ("cflk.remote", remote),
            ("cflk.place", place),
            ("cflk.file", if file { "true" } else { "false" }),
            ("remote.origin.url", &url),
            ("remote.origin.fetch", "+refs/heads/*:refs/remotes/origin/*"),
            ("branch.main.remote", "origin"),
            ("branch.main.merge", "refs/heads/main"),
            // big files: cflk itself moves them, git-lfs only asks for them
            ("lfs.url", "https://locked.invalid"),
            ("lfs.pushurl", "https://locked.invalid"), // or a `.lfsconfig` in the folder could name one
            ("lfs.locksverify", "false"),
            ("lfs.standalonetransferagent", "cflk"),
            ("lfs.customtransfer.cflk.path", "cflk"),
            ("lfs.customtransfer.cflk.args", "lfs-agent"),
            ("filter.lfs.clean", "git-lfs clean -- %f"),
            ("filter.lfs.smudge", "git-lfs smudge -- %f"),
            ("filter.lfs.process", "git-lfs filter-process"),
            ("filter.lfs.required", "true"),
        ];
        if file {
            set.push(("status.showUntrackedFiles", "no")); // the neighbours of a single locked file are not its business
        }
        for (k, v) in set {
            g.out(&["config", k, v])?;
        }
        let from = Repo::bare(&outer.common);
        for k in ["user.name", "user.email"] {
            if let Ok(v) = from.out(&["config", "--local", "--get", k]) {
                g.out(&["config", k, &v])?;
            }
        }
        for e in emergency {
            g.out(&["config", "--add", "cflk.emergency", e])?;
        }
        // last: from here on git wants the folder to be there
        g.out(&["config", "core.bare", "false"])?;
        std::fs::create_dir_all(if file {
            spot.parent().context("no folder")?
        } else {
            &spot
        })?;
        g.out(&["config", "core.worktree", &tree])?;
        Unit::load(&at)
    }

    /// The pointer in the folder: from here on git works in there.
    fn point(&self, outer: &Outer) -> Result<()> {
        if !self.is_file() {
            let spot = outer.top.join(self.place()?);
            let way = git::relative(&spot, &self.git.dir);
            std::fs::write(spot.join(".git"), format!("gitdir: {}\n", way.display()))?;
        }
        Ok(())
    }

    /// The line in the ignore list of whatever lies around it.
    fn hide(&self, outer: &Outer) -> Result<()> {
        let place = self.place()?;
        self.cover(outer)?;
        let (around, inside) = outer.around(&place)?;
        git::set_excluded(&around, &inside, true)?;
        // this one command refuses "literal" paths and takes them so anyway; only a leading `:` would mean something
        let hidden = around
            .cmd([
                "check-ignore",
                "-q",
                "--no-index",
                "--",
                &format!("./{inside}"),
            ])
            .env_remove("GIT_LITERAL_PATHSPECS")
            .stdin(Stdio::null())
            .status()?;
        if !hidden.success() {
            eprintln!("cflk: WARNING: a .gitignore of the repository brings {place} back in; take that line out, or its open content can be committed by accident");
        }
        Ok(())
    }

    /// Locked folders that lie in this one are not its business.
    fn cover(&self, outer: &Outer) -> Result<()> {
        for inside in self.inner(outer)? {
            git::set_excluded(&self.git, &inside, true)?;
        }
        Ok(())
    }

    /// The locked folders and files in this one that are open here, as ways in it.
    fn inner(&self, outer: &Outer) -> Result<Vec<String>> {
        let over = format!("{}/", self.place()?);
        let mut all = Vec::new();
        for u in outer.units()?.iter().filter(|_| !self.is_file()) {
            all.extend(u.place()?.strip_prefix(&over).map(String::from));
        }
        Ok(all)
    }

    fn outer(&self, top: &Path) -> Result<Outer> {
        let common = self.at.parent().and_then(Path::parent);
        Ok(Outer {
            common: common
                .context("no repository around the locked folder")?
                .into(),
            top: top.into(),
        })
    }

    /// Files the open branch has, and not one of them lies here: git takes them away when the repository around it is switched to a version from
    /// before the locking and back. That does not mean that somebody deleted them.
    pub fn gone(&self, top: &Path) -> Result<bool> {
        let g = self.open(top)?;
        let tree = g.tree.as_deref().context("no folder")?;
        std::fs::create_dir_all(tree)?;
        let all = g.bytes(&["ls-files", "-z"], None)?;
        let mut some = false;
        for n in all.split(|b| *b == 0).filter(|n| !n.is_empty()) {
            if git::lies(&tree.join(os(n)))? {
                return Ok(false);
            }
            some = true;
        }
        Ok(some)
    }

    /// Files that are missing here and that the repository around it once held open: git may have taken them away in the same way as above, when
    /// only a part of the folder was there before the locking. Or somebody deleted them. That cannot be told apart, so it is asked.
    fn taken(&self, outer: &Outer) -> Result<Vec<String>> {
        let g = self.open(&outer.top)?;
        let missing = split(&g.bytes(&["ls-files", "--deleted", "-z"], None)?);
        if missing.is_empty() || self.is_file() {
            return Ok(Vec::new());
        }
        let (around, inside) = outer.around(&self.place()?)?;
        let once = around.bytes(
            &[
                "log",
                "--all",
                "--reflog",
                "-m",
                "--format=",
                "--name-only",
                "--no-renames",
                "--diff-filter=A",
                "-z",
                "--",
                &inside,
            ],
            None,
        )?;
        let once: BTreeSet<String> = split(&once)
            .iter()
            .filter_map(|n| {
                n.trim_start()
                    .strip_prefix(&format!("{inside}/"))
                    .map(String::from)
            })
            .collect();
        let missing: BTreeSet<String> = missing.into_iter().collect();
        Ok(missing.into_iter().filter(|n| once.contains(n)).collect())
    }

    /// Joins what the other side has. False: git could not, or would not without a decision.
    fn take(&self, g: &Repo, outer: &Outer, up: &str) -> Result<bool> {
        for i in self.inner(outer)? {
            // git holds ignored files for worthless and would write over the open files of the inner one
            ensure!(!g.there(&format!("{up}:{i}"))?, "{}: somebody has put {i} into it again, which is locked by itself; that was not taken over, it has to be taken out there first", self.place()?);
        }
        if !g.yes(&["merge-base", "--is-ancestor", "HEAD", up])? {
            return Ok(g.ok(&["merge", "-q", "--no-edit", up]));
        }
        if g.ok(&["merge", "-q", "--ff-only", up]) {
            return Ok(true);
        }
        // a single file that has become big: by the new rule git takes the small one that lies here for changed
        if self.is_file() && self.as_committed(g)? && g.yes(&["diff", "--cached", "--quiet"])? {
            return self.exchange(g, up);
        }
        Ok(false)
    }

    /// Puts the single file of version `up` in the place of the one that lies here, if that is what the open branch has. Somebody may save it in
    /// this very moment: so the old one is moved aside and looked at there, and the new one only goes where nothing lies. Killed in between, the
    /// file is missing, which `save` never takes for deleted, and `open` lays it out again.
    fn exchange(&self, g: &Repo, up: &str) -> Result<bool> {
        let tree = g.tree.clone().context("no folder")?;
        let name = self.place.rsplit('/').next().unwrap_or(&self.place);
        let new = tree.join(format!(".cflk-new-{}", self.id));
        let _ = std::fs::remove_dir_all(&new);
        let mut other = g.clone(); // git's own list of files changes only when the file has
        other
            .env
            .push(("GIT_INDEX_FILE".into(), g.dir.join("cflk-index")));
        other.out(&["read-tree", up])?;
        other.out(&[
            "checkout-index",
            "-q",
            &format!("--prefix=.cflk-new-{}/", self.id),
            "--",
            name,
        ])?;
        let (to, aside) = (tree.join(name), new.join(format!("{name}.old")));
        let old = g.out(&["rev-parse", "--verify", &format!("HEAD:{name}")])?;
        std::fs::rename(&to, &aside).with_context(|| to.display().to_string())?;
        let was = Repo::bare(&g.dir).out(&[
            "hash-object",
            "--no-filters",
            "--",
            &aside.to_string_lossy(),
        ]);
        let same = was.is_ok_and(|w| w == old);
        if !same {
            // saved in this moment, or it cannot be read: back with it
            if !place_free(&aside, &to)? {
                let kept = tree.join(format!("{name}.{}", random_hex(4)));
                std::fs::rename(&aside, &kept)?;
                bail!("{} was saved twice while it was brought up to date; the earlier one lies beside it: {}", to.display(), kept.display());
            }
        }
        let done = same && place_free(&new.join(name), &to)?;
        if done {
            // git's list and the branch in one step: with only one of the two the next save would bring the old version back
            g.out(&["reset", "-q", "--mixed", up])?;
        }
        std::fs::remove_dir_all(&new)?;
        let _ = std::fs::remove_file(g.dir.join("cflk-index"));
        Ok(done)
    }

    /// Whether a single locked file is, byte for byte, what the open branch has.
    fn as_committed(&self, g: &Repo) -> Result<bool> {
        let place = self.place()?;
        let name = place.rsplit('/').next().unwrap_or(&place);
        let has = g.out(&["rev-parse", "-q", "--verify", &format!("HEAD:{name}")]);
        let lies = g.out(&["hash-object", "--no-filters", "--", name]);
        Ok(matches!((has, lies), (Ok(a), Ok(b)) if a == b))
    }

    /// Files that both sides changed and that nobody has put right yet. Only `git add` tells: git may leave both versions in the file, with marks
    /// of any length, or just one of them (a film, or deleted on one side).
    fn joined(&self, g: &Repo) -> Result<()> {
        let open = split(&g.bytes(&["diff", "--name-only", "--diff-filter=U", "-z"], None)?);
        if let Some(n) = open.first() {
            let place = self.place()?;
            let n = n.replace(|c: char| c.is_control(), "?");
            bail!("{place}: both sides changed {n}. Put it right, then `cflk git {place} add {n}`, and save again");
        }
        Ok(())
    }

    /// Everything that changed becomes a commit. `also`: files that belong in it even if an ignore list names them.
    pub fn commit(&self, top: &Path, message: &str, also: &[Vec<u8>]) -> Result<bool> {
        let g = self.open(top)?;
        let place = self.place()?;
        self.joined(&g)?;
        if self.is_file() {
            let name = place.rsplit('/').next().unwrap_or(&place);
            // not there: then either it was taken out with git's own means, and what git has noted counts, or `gone` has stopped it before
            if git::lies(&top.join(&place))? {
                if !self.as_committed(&g)? {
                    self.by_size(&g, &[name.to_string()], true)?;
                    g.out(&["add", "-f", "--", name])?;
                }
            } else {
                ensure!(g.there("HEAD")?, "{place} does not lie here");
            }
        } else {
            let new = g.bytes(
                &[
                    "ls-files",
                    "-z",
                    "--others",
                    "--modified",
                    "--exclude-standard",
                ],
                None,
            )?;
            let changed = self.by_size(&g, &split(&new), false)?;
            g.out(&["add", "-A"])?;
            if changed {
                g.out(&["add", "--renormalize", "."])?; // earlier files of the same ending follow the new rule at once
            }
            let lacking = |g: &Repo| -> Result<Vec<&Vec<u8>>> {
                let have = g.bytes(&["ls-files", "-z"], None)?;
                let have: BTreeSet<&[u8]> = have.split(|b| *b == 0).collect();
                Ok(also
                    .iter()
                    .filter(|n| !have.contains(n.as_slice()))
                    .collect())
            };
            let more = lacking(&g)?;
            if !more.is_empty() {
                let names: Vec<String> = more
                    .iter()
                    .map(|n| String::from_utf8_lossy(n).into())
                    .collect();
                self.by_size(&g, &names, false)?;
                let list: Vec<u8> = more
                    .iter()
                    .flat_map(|n| [n.as_slice(), b"\0"].concat())
                    .collect();
                g.bytes(
                    &["add", "-f", "--pathspec-from-file=-", "--pathspec-file-nul"],
                    Some(&list),
                )?;
                g.out(&["add", "-A"])?;
                ensure!(
                    lacking(&g)?.is_empty(),
                    "not every file of {place} could be taken in"
                );
            }
            if let Some(l) = g
                .out(&["ls-files", "-s"])?
                .lines()
                .find(|l| l.starts_with("160000 "))
            {
                bail!(
                    "{place}/{} is a repository of its own; its content would not be locked. Lock it by itself, or put it elsewhere",
                    l.split_once('\t').map_or("", |(_, n)| n)
                );
            }
            for i in self.inner(&self.outer(top)?)? {
                // it would travel with this folder's key, to people who may not open that one
                ensure!(g.out(&["ls-files", "--", &i])?.is_empty(), "{place} still holds {i}, which is locked by itself: `cflk git {place} rm -r -q --cached {i}`, and save again");
            }
        }
        // both sides joined, and the result is what was here before: that has to be written down too, or the next try joins them again
        let joining = g.there("MERGE_HEAD")?;
        if g.there("HEAD")? && !joining && g.yes(&["diff", "--cached", "--quiet"])? {
            return Ok(false);
        }
        let less = g.bytes(
            &["diff", "--cached", "--name-only", "--diff-filter=D", "-z"],
            None,
        );
        match less.map_or(0, |l| split(&l).len()) {
            0 => {}
            n => eprintln!("cflk: {place}: {n} file(s) less than before"),
        }
        g.out(&["commit", "-q", "--allow-empty", "-m", message])?;
        Ok(true)
    }

    /// Writes the rule for big files into the folder's `.gitattributes`; a single locked file has it beside the repository. True: a new rule.
    fn by_size(&self, g: &Repo, names: &[String], single: bool) -> Result<bool> {
        let top = g.tree.as_deref().context("no folder")?;
        let big: Vec<&String> = names
            .iter()
            .filter(|n| {
                let p = top.join(n);
                std::fs::symlink_metadata(&p).is_ok_and(|m| {
                    m.is_file() && (m.len() >= HUGE || (m.len() >= BIG && !is_text(&p)))
                })
            })
            .collect();
        if big.is_empty() {
            return Ok(false);
        }
        let ask: Vec<u8> = big
            .iter()
            .flat_map(|n| [n.as_bytes(), b"\0"].concat())
            .collect();
        let known = g.bytes(&["check-attr", "-z", "--stdin", "filter"], Some(&ask))?;
        let known = split(&known); // name, "filter", value, name, …
        let mut lines = BTreeSet::new();
        for (n, _) in big
            .iter()
            .zip(known.chunks(3))
            .filter(|(_, k)| k[2] != "lfs")
        {
            let ending = n
                .rsplit('/')
                .next()
                .and_then(|f| f.rsplit_once('.'))
                .map(|(_, e)| e)
                .filter(|e| {
                    !e.is_empty()
                        && e.bytes().all(|b| b.is_ascii_alphanumeric())
                        && !is_text(&top.join(n))
                });
            let name = match ending {
                _ if single => "*".into(),
                Some(e) => format!("*.{e}"),
                None => {
                    let name = git::exclude_line(n).replace("\\ ", " ");
                    format!("\"{}\"", name.replace('\\', "\\\\").replace('"', "\\\""))
                }
            };
            lines.insert(format!("{name} filter=lfs diff=lfs merge=lfs -text\n"));
        }
        if lines.is_empty() {
            return Ok(false);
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
            return Ok(false);
        }
        let file = if single {
            g.dir.join("info/attributes")
        } else {
            top.join(".gitattributes")
        };
        ensure!(
            !std::fs::symlink_metadata(&file).is_ok_and(|m| m.file_type().is_symlink()),
            "{} is a link; what is written there would go elsewhere",
            file.display()
        );
        let mut all = git::read_or_empty(&file)?;
        if !all.is_empty() && !all.ends_with(b"\n") {
            all.push(b'\n');
        }
        all.extend(lines.into_iter().flat_map(String::into_bytes));
        std::fs::create_dir_all(file.parent().context("no folder")?)?;
        std::fs::write(&file, all)?;
        Ok(true)
    }

    /// Whether there are changes, or commits of the open branch, that the forge does not have.
    pub fn has_news(&self, top: &Path) -> Result<bool> {
        if self.gone(top)? {
            return Ok(true);
        }
        let g = self.open(top)?;
        let mut args = vec!["rev-list".to_string(), "-n1".into()];
        args.extend(self.ahead());
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let up = format!("refs/remotes/origin/{}", self.branch().unwrap_or_default());
        Ok(self.unfinished()?
            || !g.there(&up)? // a new branch, even one without a commit of its own
            || !g.out(&["status", "--porcelain"])?.is_empty()
            || !g.out(&args)?.is_empty())
    }

    /// Commit and push; when somebody else was faster, theirs is joined first.
    pub fn save(&self, keys: &dyn KeyServer, top: &Path, message: &str) -> Result<bool> {
        let place = self.place()?;
        ensure!(
            !self.unfinished()?,
            "{place} was not opened completely; `cflk open` goes on with it"
        );
        let b = self.branch().with_context(|| format!("{place}: no branch lies open but an older version; `git switch main` in there, or a new branch, then save"))?;
        let outer = self.outer(top)?;
        let (around, inside) = outer.around(&place)?;
        if !around.out(&["ls-files", "--", &inside])?.is_empty() {
            ensure!(
                !self.half_locked()?,
                "{place} is not locked completely; `cflk lock {place}` once more finishes it"
            );
            bail!("the repository around it holds {place} open again, and git may have written that over what lay here. Look at it with `cflk git {place} diff`, then `git rm -r --cached {place}`, and save again");
        }
        ensure!(!self.gone(top)?, "nothing of {place} lies here any more; `cflk open` brings it back. If all of it is to go: `cflk git {place} rm -r -q --cached .`, and save again");
        if let Some(n) = self.taken(&outer)?.first() {
            let n = n.replace(|c: char| c.is_control(), "?");
            bail!("{place}: {n} is missing here, and the repository around it once held it open; switching that one to an old version and back takes such files away. `cflk open` brings back what is missing. What is to go: `cflk git {place} rm -q --cached {n}`, and save again");
        }
        let new = self.commit(top, message, &[])?;
        let want = Want {
            from: Some(format!("refs/heads/{b}")),
            to: format!("refs/heads/{b}"),
            force: false,
        };
        for _ in 0..20 {
            let said = self.push(keys, std::slice::from_ref(&want), false, None)?;
            if said.iter().all(|(_, no)| no.is_none()) {
                return Ok(new);
            }
            if let Some(no) = said
                .iter()
                .filter_map(|(_, no)| no.as_ref())
                .find(|no| *no != FETCH_FIRST)
            {
                bail!("{place}, {b}: {no}");
            }
            // somebody pushed before: theirs is here already, join it and try again
            let g = self.open(top)?;
            if !self.take(&g, &outer, &format!("refs/remotes/origin/{b}"))? {
                bail!("somebody else changed the same lines in {place}: put the file right, then `cflk git {place} add <file>`, and save again");
            }
        }
        bail!(
            "others save in {} all the time; try again later",
            self.place()?
        )
    }

    /// Takes over what the forge has; own unsaved work is never touched.
    fn renew(&self, keys: &dyn KeyServer, top: &Path) -> Result<String> {
        self.bring(keys, false)?;
        let g = self.open(top)?;
        let Some(b) = self.branch() else {
            return Ok("shows an older version and was left as it is".into());
        };
        let up = format!("refs/remotes/origin/{b}");
        if !g.there(&up)? || g.yes(&["merge-base", "--is-ancestor", &up, "HEAD"])? {
            return Ok("is up to date".into());
        }
        if g.yes(&["merge-base", "--is-ancestor", "HEAD", &up])? {
            let mut files =
                crate::lfs::big_files(self, std::slice::from_ref(&up), &["HEAD".into()])?;
            let mut bytes = 0;
            files.retain(|_, size| {
                bytes += *size;
                bytes < 1 << 30 // the others one by one, or they would lie on the disk twice
            });
            let got = crate::lfs::bring(self, keys, &files)?;
            let done = self.take(&g, &self.outer(top)?, &up);
            for p in got {
                std::fs::remove_file(p)?;
            }
            if done? {
                return Ok("brought up to date".into());
            }
        }
        Ok("has changes on both sides: `cflk save` joins them".into())
    }

    /// Lays the files of a newly opened folder out. In this order: hidden from the repository around it, the files, and last the pointer that
    /// makes git work in there. Killed in between, the next `cflk open` goes on; until then nothing can be saved, missing files would count as
    /// deleted. `head`: only the first time. What was begun is finished as it was begun, and brought up to date afterwards: files of two
    /// states side by side would look like somebody's changes.
    fn lay_out(&self, keys: &dyn KeyServer, outer: &Outer, head: Option<&Head>) -> Result<()> {
        no_link_on(&outer.top, Path::new(&self.place()?))?;
        let g = self.open(&outer.top)?;
        std::fs::create_dir_all(g.tree.as_deref().context("no folder")?)?;
        if let Some(head) = head {
            let branch = format!("refs/heads/{}", head.branch);
            g.out(&["symbolic-ref", "HEAD", &branch])?;
            if let Some(tip) = head.refs.get(&branch) {
                g.out(&["update-ref", &branch, tip])?;
            }
            for (k, v) in [("remote", "origin"), ("merge", branch.as_str())] {
                g.out(&["config", &format!("branch.{}.{k}", head.branch), v])?;
            }
            if let Some(n) = self.foreign(&g, outer)? {
                bail!("something else lies there already ({n}); it was left alone. Move it away, then `cflk open` again");
            }
            self.hide(outer)?;
            g.out(&["config", "cflk.unfinished", "files"])?;
        } else {
            self.hide(outer)?;
        }
        if g.there("HEAD")? {
            self.check_out(keys, outer)?;
        }
        self.point(outer)?;
        self.git
            .out(&["config", "--unset-all", "cflk.unfinished"])?;
        Ok(())
    }

    /// Something at the place of a folder that is about to be opened, and not the same in it. It must not stay there: the next `cflk save` would
    /// take it in, for everybody who has the right to that folder. And its place was chosen by somebody else, perhaps for that very reason.
    fn foreign(&self, g: &Repo, outer: &Outer) -> Result<Option<String>> {
        let show = |n: &String| n.replace(|c: char| c.is_control(), "?");
        g.out(if g.there("HEAD")? {
            &["read-tree", "HEAD"]
        } else {
            &["read-tree", "--empty"]
        })?;
        if self.is_file() {
            let place = self.place()?;
            let name = place.rsplit('/').next().unwrap_or(&place);
            let there = git::lies(&outer.top.join(&place))?;
            let same =
                g.yes(&["diff", "--quiet", "--no-ext-diff"])? && !g.out(&["ls-files"])?.is_empty();
            return Ok((there && !same).then(|| name.to_string()));
        }
        let inner = self.inner(outer)?;
        let more = split(&g.bytes(&["ls-files", "--others", "-z"], None)?);
        let more = more.iter().find(|n| {
            let n = n.trim_end_matches('/');
            !inner.iter().any(|i| n == i || beneath(n, i))
        });
        if let Some(n) = more {
            return Ok(Some(show(n)));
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
        Ok(split(&other).first().map(show))
    }

    fn check_out(&self, keys: &dyn KeyServer, outer: &Outer) -> Result<()> {
        let g = self.open(&outer.top)?;
        let tree = g.tree.clone().context("no folder")?;
        let place = self.place()?;
        // git's list is there already: `foreign` has read it, or it is the one of a folder whose files are gone, with what was noted for the next
        // commit and is in no commit yet. In the middle of joining it names a file up to three times.
        let undecided = split(&g.bytes(&["diff", "--name-only", "--diff-filter=U", "-z"], None)?);

        // Written beside their place and then moved there whole: a file that is there is complete, also after a power cut. What already lay there
        // stays as it is.
        let all = g.bytes(&["ls-files", "-z"], None)?;
        let all: BTreeSet<&[u8]> = all.split(|b| *b == 0).filter(|n| !n.is_empty()).collect();
        let new = tree.join(format!(".cflk-new-{}", self.id));
        let _ = std::fs::remove_dir_all(&new);
        for n in &undecided {
            if !git::lies(&tree.join(n))? {
                // git writes over what lies there, so it writes beside it
                std::fs::create_dir_all(&new)?;
                let aside = Repo::with_tree(&g.dir, &new);
                if aside.ok(&["checkout", "-q", "-m", "--", n]) && git::lies(&new.join(n))? {
                    put(&new, &tree, n.as_ref())?;
                }
            }
        }
        let absent = |all: &BTreeSet<&[u8]>| -> Result<Vec<Vec<u8>>> {
            let mut out = Vec::new();
            for n in all {
                if !git::lies(&tree.join(os(n)))? {
                    out.push(n.to_vec());
                }
            }
            Ok(out)
        };
        let first = absent(&all)?;
        let mut want: Vec<&[u8]> = first.iter().map(Vec::as_slice).collect();
        let ids = g.bytes(&["ls-files", "-s", "-z"], None)?; // "<mode> <object> <stage>\t<name>"
        let ids: BTreeMap<&[u8], String> = ids
            .split(|b| *b == 0)
            .filter_map(|l| {
                let tab = l.iter().position(|b| *b == b'\t')?;
                let id = String::from_utf8_lossy(&l[..tab])
                    .split(' ')
                    .nth(1)?
                    .to_string();
                Some((&l[tab + 1..], id))
            })
            .collect();
        let big = crate::lfs::among(&g, &ids.values().map(String::as_str).collect::<Vec<_>>())?;
        let big_of = |n: &[u8]| ids.get(n).and_then(|id| big.get(id));
        let mut lost = 0;
        while !want.is_empty() {
            // in portions, so that big files do not lie on the disk twice for longer than a moment
            let (mut files, mut n, mut bytes) = (BTreeMap::new(), 0, 0);
            while n < want.len() && n < 500 && bytes < 1 << 30 {
                if let Some((oid, size)) = big_of(want[n]) {
                    files.insert(oid.clone(), *size);
                    bytes += size;
                }
                n += 1;
            }
            let rest = want.split_off(n);
            let got = crate::lfs::bring(self, keys, &files)?;
            let (now, note): (Vec<&[u8]>, Vec<&[u8]>) = want
                .into_iter()
                .partition(|n| big_of(n).is_none_or(|(oid, _)| crate::lfs::is_here(self, oid)));
            lost += note.len();
            for (some, skip) in [(now, "0"), (note, "1")] {
                if some.is_empty() {
                    continue;
                }
                self.install(&g, &tree, &new, &some, skip)?;
            }
            for p in got {
                std::fs::remove_file(p)?; // it came from the forge, and lies open now
            }
            want = rest;
        }
        let _ = std::fs::remove_dir_all(&new);
        if lost > 0 {
            eprintln!("cflk: {lost} big file(s) of {place} could not be fetched; notes lie in their place. `git lfs pull` in there tries again");
        }
        let _ = g.ok(&["update-index", "-q", "--refresh"]);
        let missing = absent(&all)?.len();
        ensure!(
            missing == 0,
            "{missing} files of {place} could not be written"
        );
        let differ = g.out(&["diff", "--name-only", "--no-ext-diff"])?;
        if !differ.is_empty() {
            eprintln!("cflk: {} file(s) that already lay in {place} differ from the locked ones and were left as they are", differ.lines().count());
        }
        Ok(())
    }
}

impl Unit {
    /// Lets git write these files beside their place, and moves them there. When git was killed or failed, any of them may be cut short: then
    /// none is taken, and each half is tried by itself, down to the one file that cannot be written.
    fn install(
        &self,
        g: &Repo,
        tree: &Path,
        new: &Path,
        names: &[&[u8]],
        skip: &str,
    ) -> Result<()> {
        let _ = std::fs::remove_dir_all(new);
        let list: Vec<u8> = names
            .iter()
            .flat_map(|n| [n, &b"\0"[..]].concat())
            .collect();
        let mut c = g
            .cmd(["checkout-index", "-q", "-z", "--stdin"])
            .arg(format!("--prefix=.cflk-new-{}/", self.id))
            .env("GIT_LFS_SKIP_SMUDGE", skip)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()?;
        let fed = c.stdin.take().context("no input")?.write_all(&list);
        if !c.wait()?.success() || fed.is_err() {
            if names.len() > 1 {
                let (a, b) = names.split_at(names.len() / 2);
                self.install(g, tree, new, a, skip)?;
                self.install(g, tree, new, b, skip)?;
            }
            return Ok(()); // what is missing is counted at the end
        }
        for n in names {
            put(new, tree, os(n))?;
        }
        std::fs::remove_dir_all(new)?;
        Ok(())
    }
}

/// The ordinary repository around all locked folders.
pub struct Outer {
    pub common: PathBuf,
    pub top: PathBuf,
}

impl Outer {
    pub fn here(from: &Path) -> Result<Outer> {
        let dir = from
            .ancestors()
            .find(|p| p.is_dir())
            .context("no such folder")?;
        let ask = |what: &str| -> Result<PathBuf> {
            let o = git::plain()
                .current_dir(dir)
                .args(["rev-parse", "--path-format=absolute", what])
                .output()?;
            ensure!(
                o.status.success(),
                "not in a Git repository: {}",
                dir.display()
            );
            Ok(PathBuf::from(
                String::from_utf8(o.stdout)?.trim_end_matches('\n'),
            ))
        };
        let (common, top) = (ask("--git-common-dir")?, ask("--show-toplevel")?);
        // from inside a locked folder: up to the repository that holds them all
        if common.file_name().is_some_and(|n| n == "git") {
            if let Some(all) = common
                .parent()
                .and_then(Path::parent)
                .filter(|p| p.file_name().is_some_and(|n| n == "cflk"))
            {
                let place = Unit::load(common.parent().context("no folder")?)?.place()?;
                let up = place.split('/').count();
                let top = top
                    .ancestors()
                    .nth(up)
                    .context("the folder is not at its place")?
                    .to_path_buf();
                return Ok(Outer {
                    common: all.parent().context("no repository")?.to_path_buf(),
                    top,
                });
            }
        }
        Ok(Outer { common, top })
    }

    /// One after the other: whatever changes the list of the repository around the locked folders.
    fn alone(&self) -> Result<File> {
        std::fs::create_dir_all(self.common.join("cflk"))?;
        let f = File::create(self.common.join("cflk/lock"))?;
        f.lock()?;
        Ok(f)
    }

    /// The locked folders that are open here.
    pub fn units(&self) -> Result<Vec<Unit>> {
        let mut out = Vec::new();
        for u in self.all()? {
            if u.turn()? > 0 {
                out.push(u);
            }
        }
        Ok(out)
    }

    /// With those whose first push never came to its end.
    fn all(&self) -> Result<Vec<Unit>> {
        let mut out = Vec::new();
        if let Ok(all) = std::fs::read_dir(self.common.join("cflk")) {
            for e in all {
                let p = e?.path();
                if !p
                    .file_name()
                    .is_some_and(|n| n.to_str().is_some_and(is_number))
                {
                    continue;
                }
                // this setting is written last: before that it is being made
                if !p.join("git/config").exists() {
                    continue;
                }
                let Some(tree) = git::of_file(&p.join("git/config"), "core.worktree")? else {
                    continue;
                };
                // git refuses every answer about a repository whose folder is not there; and who deleted the folder has not deleted what is in here
                let tree = p.join("git").join(tree);
                std::fs::create_dir_all(&tree).with_context(|| tree.display().to_string())?;
                out.push(Unit::load(&p)?);
            }
        }
        out.sort_by_cached_key(|u| u.place().unwrap_or_default());
        Ok(out)
    }

    /// The way of a path from the top of the repository.
    pub fn place_of(&self, path: &Path) -> Result<String> {
        let abs = std::path::absolute(path)?;
        let (dir, name) = (
            abs.parent().context("the root cannot be locked")?,
            abs.file_name().context("no name")?,
        );
        let real = std::fs::canonicalize(dir)
            .with_context(|| dir.display().to_string())?
            .join(name);
        let place = real
            .strip_prefix(std::fs::canonicalize(&self.top)?)
            .context("the path lies outside the repository")?;
        let place = place.to_str().context("the name is not UTF-8")?.to_string();
        check_place(&place)
            .context("the top of a repository cannot be locked, only something in it")?;
        Ok(place)
    }

    /// The locked thing that `place` belongs to, itself included.
    pub fn holder(&self, place: &str) -> Result<Option<Unit>> {
        Ok(self
            .units()?
            .into_iter()
            .filter(|u| {
                u.place()
                    .is_ok_and(|p| p == place || (!u.is_file() && beneath(place, &p)))
            })
            .max_by_key(|u| u.place().map(|p| p.len()).unwrap_or(0)))
    }

    /// The repository that lies directly around `place`, and the way inside it.
    fn around(&self, place: &str) -> Result<(Repo, String)> {
        let up = place.rsplit_once('/').map(|(u, _)| u);
        if let Some(u) = up.map(|u| self.holder(u)).transpose()?.flatten() {
            let p = u.place()?;
            return Ok((u.open(&self.top)?, place[p.len() + 1..].to_string()));
        }
        // the ignore list belongs to all working copies of the repository, the working copy is this one
        let dir = git::plain()
            .current_dir(&self.top)
            .args(["rev-parse", "--absolute-git-dir"])
            .output()?;
        Ok((
            Repo::with_tree(String::from_utf8(dir.stdout)?.trim_end(), &self.top),
            place.to_string(),
        ))
    }

    pub fn lock(
        &self,
        keys: &dyn KeyServer,
        path: &Path,
        remote: &str,
        emergency: &[String],
        message: &str,
    ) -> Result<String> {
        let place = self.place_of(path)?;
        let kind =
            std::fs::symlink_metadata(path).with_context(|| format!("{}", path.display()))?;
        ensure!(
            kind.is_dir() || kind.is_file(),
            "{place} is neither a folder nor a file"
        );
        let one = self.alone()?;
        // looked for once, and judged only when nobody else is locking it
        let begun = self
            .all()?
            .into_iter()
            .find(|u| u.place().is_ok_and(|p| p == place));
        let making = begun.as_ref().map(Unit::making).transpose()?;
        let at_forge = begun
            .as_ref()
            .map(Unit::turn)
            .transpose()?
            .is_some_and(|t| t > 0);
        if let Some(u) = begun.as_ref().filter(|_| at_forge) {
            ensure!(u.half_locked()?, "{place} is locked already");
            drop(one);
            self.end_lock(u, true)?;
            return Ok(u.id.clone());
        }
        ensure!(
            !path.join(".git").exists(),
            "{place} is a repository of its own"
        );
        for e in emergency {
            crate::seal::emergency(e)?;
        }
        ensure!(
            !emergency.is_empty(),
            "no emergency key is named: `git config --global --add cflk.emergency age1pq…`"
        );
        let (around, inside) = self.around(&place)?;
        let ignored = around.bytes(
            &[
                "ls-files",
                "-z",
                "-o",
                "-i",
                "--exclude-standard",
                "--directory",
                "--",
                &inside,
            ],
            None,
        )?;
        let tracked = tracked(&around, &inside, path)?;
        let unit = match begun {
            Some(u) => u,
            None => Unit::create(
                self,
                &random_hex(8),
                &place,
                kind.is_file(),
                remote,
                emergency,
            )?,
        };
        let _making = match making {
            Some(m) => m,
            None => unit.making()?,
        };
        unit.git.out(&["config", "cflk.locking", "true"])?;
        drop(one);
        let result = (|| {
            if kind.is_dir() {
                unit.cover(self)?;
                // what the repository around ignored stays ignored here, on this computer
                for n in String::from_utf8_lossy(&ignored)
                    .split('\0')
                    .filter_map(|n| n.strip_prefix(&format!("{inside}/")))
                    .filter(|n| !n.is_empty())
                {
                    git::set_excluded(&unit.git, n, true)?;
                }
            }
            unit.commit(&self.top, message, &tracked)?;
            keys.create(&unit.id)?;
            unit.push(
                keys,
                &[Want {
                    from: Some("refs/heads/main".into()),
                    to: "refs/heads/main".into(),
                    force: false,
                }],
                false,
                None,
            )
        })();
        if let Err(e) = result {
            if unit.turn().map_or(true, |t| t > 0) {
                return Err(e.context(format!("{place} is at the forge, but not locked here yet; `cflk lock` again finishes it")));
            }
            if unit.at.join("notes").exists() {
                return Err(e.context(format!("{place} is not locked yet; what has been uploaded stays, `cflk lock` again goes on from there")));
            }
            let _ = std::fs::remove_dir_all(&unit.at); // only what was made here; the folder itself was not touched
            return Err(e);
        }
        self.end_lock(&unit, false)?;
        Ok(unit.id)
    }

    /// The last part of locking: from here on the repository around it leaves the folder alone. `again`: an earlier run was killed before this.
    fn end_lock(&self, unit: &Unit, again: bool) -> Result<()> {
        let place = unit.place()?;
        let (around, inside) = self.around(&place)?;
        if again {
            // what was committed around it meanwhile would otherwise be nowhere after this
            let tracked = tracked(&around, &inside, &self.top.join(&place))?;
            if unit.commit(&self.top, "Save", &tracked)? {
                eprintln!("cflk: {place} has changed since; `cflk save` sends that");
            }
        }
        unit.hide(self)?;
        unit.point(self)?;
        let _one = self.alone()?;
        if !around.out(&["ls-files", "--", &inside])?.is_empty() {
            around.out(&["rm", "-r", "-q", "--cached", "--", &inside])
                .with_context(|| format!("{place} is locked, but the repository around it still holds it open; `cflk lock` once more"))?;
            eprintln!("cflk: the repository around it no longer holds {place}; that still has to be committed there");
        }
        unit.git.out(&["config", "--unset-all", "cflk.locking"])?;
        let old = around.out(&["log", "--oneline", "-1", "--", &inside]);
        if !old.unwrap_or_default().is_empty() {
            eprintln!("cflk: {place} is locked from now on. Its older versions still stand open in the repository's history, at the forge too, until that history is rewritten.");
        }
        Ok(())
    }

    /// Opens every locked folder this person has the right to, and brings the open ones up to date.
    pub fn open(&self, keys: &dyn KeyServer, remote: &str) -> Result<(usize, usize)> {
        let store = Store::at(&self.common, remote)?;
        let one = File::create(self.common.join("cflk/open.lock"))?;
        ensure!(
            one.try_lock().is_ok(),
            "another `cflk open` is at work here"
        );
        let all = store.fetch_all(&self.common)?;
        let here = self.units()?;
        let (mut found, mut closed, mut failed, mut opened) = (Vec::new(), 0, Vec::new(), 0);
        for id in all.iter().filter(|a| !here.iter().any(|u| u.id == **a)) {
            let commit = store.local(id).context("just gone from the forge")?;
            match store.head(keys, id, &commit) {
                Ok(h) => found.push(h),
                Err(e) => match e.downcast_ref::<KeyError>() {
                    Some(KeyError::NoRight(_)) => closed += 1,
                    Some(KeyError::Unreachable(_)) => return Err(e),
                    _ => failed.push(format!("{id}: {e:#}")),
                },
            }
        }
        for u in here {
            let done = (|| {
                if !u.unfinished()?
                    && !u.half_locked()?
                    && (u.gone(&self.top)? || !u.taken(self)?.is_empty())
                {
                    u.git.out(&["config", "cflk.unfinished", "files"])?;
                }
                if u.half_locked()? {
                    let _making = u.making()?;
                    self.end_lock(&u, true)?;
                }
                if u.unfinished()? {
                    let head = u
                        .bring(keys, false)?
                        .context("the forge no longer has it")?;
                    let begun = u.git.get("cflk.unfinished")?.as_deref() == Some("files");
                    u.lay_out(keys, self, (!begun).then_some(&head))?;
                    opened += 1;
                }
                u.renew(keys, &self.top)
            })();
            match done {
                Ok(s) => eprintln!("{}: {s}", u.place()?),
                Err(e) => match e.downcast_ref::<KeyError>() {
                    Some(KeyError::Unreachable(_)) => return Err(e),
                    _ => failed.push(format!("{}: {e:#}", u.place()?)),
                },
            }
        }
        // the outer ones first: a folder in a folder needs it around itself
        found.sort_by(|a, b| a.place.cmp(&b.place));
        // which one is meant cannot be known, and whatever is put into the wrong one is open to the wrong people
        let twice: Vec<String> = found
            .windows(2)
            .filter(|w| w[0].place == w[1].place)
            .map(|w| w[0].place.clone())
            .collect();
        for t in &twice {
            failed.push(format!(
                "{t}: two locked folders claim this place; neither was opened"
            ));
        }
        found.retain(|h| !twice.contains(&h.place));
        for h in found {
            match self.open_new(keys, remote, &h) {
                Ok(()) => {
                    opened += 1;
                    eprintln!("{}: open", h.place);
                }
                Err(e) => failed.push(format!("{}: {e:#}", h.place)),
            }
        }
        ensure!(failed.is_empty(), "{}", failed.join("\n"));
        Ok((opened, closed))
    }

    fn open_new(&self, keys: &dyn KeyServer, remote: &str, h: &Head) -> Result<()> {
        // a link on the way would let the repository decide where on the disk the open files go
        no_link_on(&self.top, Path::new(&h.place))?;
        let way = self.top.join(&h.place);
        ensure!(
            !way.join(".git").exists() || h.file,
            "a repository lies there already"
        );
        ensure!(
            !self
                .units()?
                .iter()
                .any(|u| u.place().is_ok_and(|p| p == h.place)),
            "another locked folder has the same place"
        );
        // left behind by a run that was killed before anything lay open here, or after its push had arrived: either way all of it is at the forge
        let old = self.common.join("cflk").join(&h.unit);
        let (around, inside) = self.around(&h.place)?;
        if !around.out(&["ls-files", "--", &inside])?.is_empty() {
            // git would take those files away with the next pull, and they would be missing from the locked folder
            ensure!(
                !Unit::load(&old).is_ok_and(|u| u.half_locked().unwrap_or(true)),
                "it is not locked completely; `cflk lock {}` once more finishes it",
                h.place
            );
            bail!("the repository around it still holds it open here: first get the newest state of that one (`git pull`), then `cflk open` again. If it still does then, whoever locked it has not saved that around it yet");
        }
        if old.exists() {
            // Only what a killed `cflk open` began goes, and that has no branch yet. Everything else may be work that is nowhere else.
            let _making = Unit::load(&old).ok().map(|u| u.making()).transpose()?;
            match Repo::bare(old.join("git")).out(&["for-each-ref", "refs/heads"]) {
                Ok(b) if b.is_empty() => std::fs::remove_dir_all(old)?,
                Ok(_) => bail!("{} is there and may hold work that is nowhere else; if it is this computer that locked it: `cflk lock {}` once more finishes it", old.display(), h.place),
                Err(_) => {
                    // no repository that git knows: killed while it was being made, or damaged. Kept, but not in the way
                    let kept = old.with_extension(format!("kept-{}", random_hex(4)));
                    std::fs::rename(&old, &kept)?;
                    eprintln!("cflk: something incomplete lay at {}; it was put aside: {}", old.display(), kept.display());
                }
            }
        }
        let unit = Unit::create(self, &h.unit, &h.place, h.file, remote, &h.emergency)?;
        unit.git.out(&["config", "cflk.unfinished", "true"])?;
        let head = match unit.bring(keys, false) {
            Ok(Some(h)) => h,
            no => {
                let _ = std::fs::remove_dir_all(&unit.at);
                let _ = std::fs::remove_dir(&way); // only when it is empty
                return no.and_then(|_| bail!("the forge no longer has it"));
            }
        };
        let done = unit.lay_out(keys, self, Some(&head));
        if done.is_err() && matches!(unit.git.get("cflk.unfinished"), Ok(Some(v)) if v == "true") {
            // nothing of it was laid out yet
            let _ = std::fs::remove_dir_all(&unit.at);
            let _ = std::fs::remove_dir(&way);
        }
        done
    }
}

/// What the repository around it holds of a folder, as names in the folder. It goes along, also when an ignore list names it.
fn tracked(around: &Repo, inside: &str, path: &Path) -> Result<Vec<Vec<u8>>> {
    let all = around.bytes(&["ls-files", "-z", "--", inside], None)?;
    let over = format!("{inside}/");
    let mut out = Vec::new();
    for n in all
        .split(|b| *b == 0)
        .filter_map(|n| n.strip_prefix(over.as_bytes()))
    {
        if git::lies(&path.join(os(n)))? {
            out.push(n.to_vec());
        }
    }
    Ok(out)
}

/// A link on the way would let whoever may write there decide where on the disk the open files go.
fn no_link_on(top: &Path, way: &Path) -> Result<()> {
    let mut p = top.to_path_buf();
    for part in way.components() {
        p.push(part);
        if std::fs::symlink_metadata(&p).is_ok_and(|m| m.file_type().is_symlink()) {
            bail!(
                "a link lies on the way to it ({}); it is not opened there",
                p.display()
            );
        }
    }
    Ok(())
}

/// Brings a file that was written whole under `new` to its place in the folder. What lies there already stays.
fn put(new: &Path, tree: &Path, name: &std::ffi::OsStr) -> Result<()> {
    let to = tree.join(name);
    no_link_on(tree, Path::new(name))?;
    std::fs::create_dir_all(to.parent().context("no folder")?)?;
    place_free(&new.join(name), &to).map(|_| ())
}

/// Brings `from` to `to`; false, and nothing is changed, when something lies there already.
fn place_free(from: &Path, to: &Path) -> Result<bool> {
    let taken = |e: &std::io::Error| e.kind() == std::io::ErrorKind::AlreadyExists;
    // a second name and then away with the first, not `rename`: that would replace a file somebody has put there meanwhile
    match std::fs::hard_link(from, to) {
        Ok(()) => Ok(true),
        Err(e) if taken(&e) => Ok(false),
        // a disk that knows no second names (exFAT, some network drives)
        Err(_) => match rename_beside(from, to) {
            Ok(()) => Ok(true),
            Err(e) if taken(&e) => Ok(false),
            Err(e) => Err(e).with_context(|| to.display().to_string()),
        },
    }
}

/// Moves a file to a place where nothing lies; if something does, it is an error and that stays.
fn rename_beside(from: &Path, to: &Path) -> std::io::Result<()> {
    use rustix::fs::{renameat_with, RenameFlags, CWD};
    Ok(renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE)?)
}

/// A name as git gives it: any bytes.
fn os(name: &[u8]) -> &std::ffi::OsStr {
    std::os::unix::ffi::OsStrExt::from_bytes(name)
}

pub fn beneath(place: &str, over: &str) -> bool {
    place.strip_prefix(over).is_some_and(|r| r.starts_with('/'))
}

/// Git's lists with a zero byte after each name.
fn split(list: &[u8]) -> Vec<String> {
    let all = String::from_utf8_lossy(list);
    all.split_terminator('\0').map(String::from).collect()
}

/// As git decides it: no zero byte near the beginning.
fn is_text(p: &Path) -> bool {
    let mut start = Vec::new();
    File::open(p).is_ok_and(|f| f.take(8000).read_to_end(&mut start).is_ok()) && !start.contains(&0)
}
