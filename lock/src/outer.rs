//! The ordinary repository around all locked folders: which of them are here, where they lie, and how they are locked and opened.

use crate::{
    copies, ending,
    git::{self, Repo},
    guard,
    keys::{key_name, KeyError, KeyServer},
    lfs,
    memo::{Laying, Memo, Where},
    older::word,
    place::no_link_on,
    side_by_side,
    store::{check_place, is_number, random_hex, Head, Store},
    sync::{Again, Want},
    unit::{about, all_seen, beneath, foreign, names, os, shown, split, Look, Unit},
};
use anyhow::{anyhow, bail, ensure, Context, Result};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::OsString,
    fs::File,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, Mutex, PoisonError},
};

/// The number of a locking that came to nothing.
const UNUSED: &str = "cflk/unused";

pub struct Outer {
    /// `.git`, the same for all working copies of a repository.
    pub common: PathBuf,
    /// Where everything lies that belongs to the locked folders of this working copy, see copies.rs.
    pub home: PathBuf,
    /// The working copy we are in.
    pub top: PathBuf,
    /// The repository as this working copy sees it: with its own list of files.
    pub git: Repo,
    pub store: Arc<Store>,
    /// The locked folder we were started in, if in one.
    pub from: Option<String>,
    /// The newest lines of git's diary for each repository, from when somebody first asked in this run; see taken.rs.
    stood: Mutex<BTreeMap<PathBuf, Vec<String>>>,
}

/// What lies around a place: the ordinary repository, or a locked folder.
pub struct Around {
    pub git: Repo,
    /// Where its settings lie and its own ignore list. All working copies of the ordinary repository share them.
    dir: PathBuf,
    /// The way in there.
    pub inside: String,
    /// The locked folder: its number and its place.
    pub unit: Option<(String, String)>,
}

impl Around {
    /// Its own ignore list on this computer.
    pub fn list(&self) -> PathBuf {
        self.dir.join("info/exclude")
    }

    /// Whether it holds something at that place itself, so openly for everybody who has it.
    pub fn holds(&self) -> Result<bool> {
        let all = self
            .git
            .bytes(&["ls-files", "-z", "--", &self.inside], None)?;
        Ok(!all.is_empty())
    }

    /// Whether these are files. A pointer alone is none: `git add -A` notes one where a locked folder lies and is not hidden, because that is a repository of its own.
    pub fn holds_files(&self) -> Result<bool> {
        let ask = ["ls-files", "--stage", "-z", "--", &self.inside];
        // "<mode> <object> <stage>\t<name>"
        let all = split(&self.git.bytes(&ask, None)?);
        let pointer = format!("\t{}", self.inside);
        Ok(all
            .iter()
            .any(|l| !(l.starts_with("160000 ") && l.ends_with(&pointer))))
    }

    /// The branch of the forge that the open one follows. None: it follows none, as mostly in a further working copy; or one on this computer (`.`) or of another remote, and those
    /// say nothing about the forge.
    fn follows(&self, forge: &str) -> Option<String> {
        let git = &self.git;
        let branch = git.out(&["symbolic-ref", "--short", "HEAD"]).ok()?;
        let ask = |what| {
            let name = format!("branch.{branch}.{what}");
            git.out(&["config", "--get", &name]).ok()
        };
        ask("remote").filter(|r| r == forge)?;
        Some(ask("merge")?.strip_prefix("refs/heads/")?.into())
    }

    /// Fetches the branch that this one follows, or else all branches of the forge, and gives their newest commits. What git still has of other branches (`refs/remotes`) may be gone there long
    /// since, so it says nothing about the forge.
    pub fn fetch(&self, forge: &str) -> Result<Vec<String>> {
        self.fetch_only(forge, &self.follows(forge).unwrap_or("*".into()))
    }

    /// One branch of the forge, or all of them (`*`). Never the locked ones: with an archive in them that would take hours.
    pub fn fetch_only(&self, forge: &str, one: &str) -> Result<Vec<String>> {
        let one = format!("+refs/heads/{one}:refs/remotes/{forge}/{one}");
        let locked = "^refs/heads/cflk/*";
        // `--verbose`: also those in which nothing is new. `--no-prune`: a person may have set that, but then lines come too that name no commit
        let how = [
            "fetch",
            "--porcelain",
            "--verbose",
            "--no-tags",
            "--no-prune",
        ];
        let all = self.git.out(&[&how[..], &[forge, &one, locked]].concat())?;
        // "<what> <commit before> <commit> <its name here>", and the first of these may be a space
        let new = all.lines().filter_map(|l| l.rsplit(' ').nth(1));
        Ok(new.map(String::from).collect())
    }

    /// The same in a locked folder, without asking: `cflk` has brought its newest state already.
    pub fn newest_known(&self) -> Result<Vec<String>> {
        let at = match self.follows("origin") {
            Some(one) => format!("refs/remotes/origin/{one}"),
            None => "refs/remotes/origin".into(),
        };
        let ask = ["for-each-ref", "--format=%(objectname)", &at];
        Ok(self.git.out(&ask)?.lines().map(String::from).collect())
    }

    /// Whether the forge has the commit that brings the ordinary one there. Also when that one is gone from there again by now, renamed or locked anew, and also when it is joined here
    /// already: then nothing more comes, and nothing has to be waited for.
    ///
    /// Before that commit there was nothing at that place, and it is none of those that were known when the folder was unlocked (`before`, see `stands`). Many a branch has brought
    /// something there before it was locked: a draft that nobody has joined, or the one that somebody has not pulled yet. With these alone the files would go here long before the
    /// others come. `newest`: what the forge has at this moment, see `fetch`. Of all its branches when this one follows none, because which one he will join cannot be known.
    pub fn comes(&self, newest: &[String], before: &BTreeSet<String>) -> Result<bool> {
        // as far as they are here: one that was never sent only the one has who made it
        let before = before.iter().map(String::as_str).collect();
        let known = self.git.objects(&before)?;
        let known = known.keys().map(|id| format!("^{id}"));
        let from: Vec<String> = newest.iter().cloned().chain(known).collect();
        Ok(!newest.is_empty() && !self.bring(&from)?.is_empty())
    }

    /// What this repository has when something in it becomes an ordinary folder again, for `comes` on the computers of the others: all those that have brought something to its place
    /// until now, in any branch. And the commit that lies open, so that they need not go through all of the history before it.
    pub fn stands(&self) -> Result<BTreeSet<String>> {
        let mut all = self.bring(&["--all".into()])?;
        if self.git.there("HEAD")? {
            all.insert(self.git.out(&["rev-parse", "HEAD"])?);
        }
        Ok(all)
    }

    /// Those of these commits, and of all before them, that have brought something to this place where there was nothing.
    fn bring(&self, from: &[String]) -> Result<BTreeSet<String>> {
        // All of the history: where it was brought and locked anew on a branch of its own, git would follow only the other side of that, which never had anything there.
        let mut ask = vec!["rev-list", "--full-history"];
        ask.extend(from.iter().map(String::as_str));
        ask.extend(["--", &self.inside]);
        let commits = self.git.out(&ask)?;
        // `-t`: a folder counts as added too, when there was none. `-c`: also by a commit that joins others, when none of those has it.
        let how = ["-c", "-t", "--diff-filter=A"];
        let new = self.git.brought(&commits, &how, &[&self.inside])?;
        let new = new.into_iter().filter(|(_, name)| *name == self.inside);
        Ok(new.map(|(commit, _)| commit).collect())
    }

    /// Takes back a `git add -A` that came after something locked was moved there by hand. Not when its last version has something there too: that is another thing.
    pub fn take_back(&self) -> Result<()> {
        let old = ["ls-tree", "-z", "HEAD", "--", &self.inside];
        if self.git.there("HEAD")? && !self.git.bytes(&old, None)?.is_empty() {
            return Ok(());
        }
        let noted = ["ls-files", "--stage", "-z", "--", &self.inside];
        match self.git.bytes(&noted, None)? {
            n if n.is_empty() => Ok(()),
            // A folder whose pointer still fits: git has noted the number of its last commit, and that is in there. `git rm` would ask whether it is clean.
            n if n.starts_with(b"160000 ") => self
                .git
                .out(&["update-index", "--force-remove", "--", &self.inside])
                .map(drop),
            _ => self.let_go(false),
        }
    }

    /// Takes that place out of its list; the files stay. `ask`: only whether it can be done. Not when what was noted for the next commit is neither in the last one
    /// nor in the file, for then it would be nowhere any more. And not while git was told to say nothing about some of it, for then it would not say that either.
    fn let_go(&self, ask: bool) -> Result<()> {
        let (_, git) = self.called();
        all_seen(&self.git, &[&self.inside], &git)?;
        let lost = |what: &str| {
            anyhow!("something in it was noted for the next commit and has changed since then; `{git} add` it once more, then the same command again: {what}")
        };
        // Git says nothing when there is no file at all any more, and then nobody would hear that this was the only version.
        let which = |how: &[&str]| -> Result<BTreeSet<OsString>> {
            let here = ["-z", "--", self.inside.as_str()];
            Ok(names(&self.git.bytes(&[how, &here].concat(), None)?)
                .into_iter()
                .collect())
        };
        let noted = which(&[
            "diff",
            "--cached",
            "--name-only",
            "--diff-filter=d",
            "--no-renames",
            "--no-ext-diff",
            "--ignore-submodules=none",
        ])?;
        let gone = which(&["ls-files", "--deleted"])?;
        if let Some(n) = noted.intersection(&gone).next() {
            return Err(lost(&n.to_string_lossy()));
        }
        // Git compares the files by the rules (`.gitattributes`) that lie there now. In the folder these are by now those of the locked one, and by them a photo that
        // was noted as it is would be a big file, so another one. What counts are the rules that were noted with it. In the middle of a merge git cannot say these.
        let mut g = self.git.clone();
        if let Ok(rules) = g.out(&["write-tree", "--missing-ok"]) {
            g.env.push(("GIT_ATTR_SOURCE".into(), rules.into()));
        }
        let mut how = vec!["rm", "-r", "-q", "--cached"];
        if ask {
            how.push("--dry-run");
        }
        how.extend(["--", &self.inside]);
        let o = g.cmd(&how).output().context("git cannot be started")?;
        let said = String::from_utf8_lossy(&o.stderr);
        let said = said.trim();
        match o.status.code() {
            Some(0) => Ok(()),
            // this number is its refusal, and it names the files; every other one is a git that could not work at all
            Some(1) => Err(lost(said)),
            _ => bail!("git rm: {} {said}", o.status),
        }
    }

    /// Whether an ignore list hides that place from it.
    pub fn hides(&self) -> Result<bool> {
        // this one command refuses "literal" paths and takes them so anyway; only a leading `:` would mean something
        let way = format!("./{}", self.inside);
        let ask = ["check-ignore", "-q", "--no-index", "--", &way];
        let mut c = self.git.cmd(ask);
        let c = c.env_remove("GIT_LITERAL_PATHSPECS");
        match c.status()? {
            s if s.success() => Ok(true),
            s if s.code() == Some(1) => Ok(false),
            s => bail!("git check-ignore {way}: {s}"),
        }
    }

    /// For a message: what it is, and how somebody calls git in it.
    pub fn called(&self) -> (String, String) {
        match &self.unit {
            Some((_, place)) => (
                format!("the locked folder {place}"),
                format!("cflk git {place}"),
            ),
            None => ("the repository around it".into(), "git".into()),
        }
    }
}

/// What git says of the working copy that this folder lies in: the folder all its working copies share, the own one of this one, and its top.
fn repository_at(from: &Path) -> Result<[PathBuf; 3]> {
    let dir = from
        .ancestors()
        .find(|p| p.is_dir())
        .context("no such folder")?;
    let o = git::plain()
        .current_dir(dir)
        .args([
            "rev-parse",
            "--path-format=absolute",
            "--git-common-dir",
            "--git-dir",
            "--show-toplevel",
        ])
        .stdin(Stdio::null())
        .output()?;
    let said = String::from_utf8(o.stdout)?;
    let said: Vec<&str> = said.lines().collect();
    match (o.status.success(), &said[..]) {
        (true, &[common, git, top]) => Ok([common, git, top].map(PathBuf::from)),
        _ => bail!(
            "not in a working copy of a Git repository: {}",
            dir.display()
        ),
    }
}

impl Outer {
    pub fn here(from: &Path) -> Result<Outer> {
        let [common, git, top] = repository_at(from)?;
        match copies::spot(&common) {
            // from inside a locked folder: up to the repository that holds them all
            Some(spot) => Outer::from_inside(spot),
            None => Ok(Outer::of(common, git, top)),
        }
    }

    fn of(common: PathBuf, git: PathBuf, top: PathBuf) -> Outer {
        // of a further working copy it is `.git/worktrees/<name>`
        let further = (git != common).then(|| git.file_name()).flatten();
        let home = copies::home(&common, further);
        Outer {
            git: Repo::bare(git).on(&top),
            store: Arc::new(Store::at(&common, &home)),
            from: None,
            stood: Mutex::default(),
            top,
            common,
            home,
        }
    }

    fn from_inside(spot: copies::Spot) -> Result<Outer> {
        let mut outer = Outer::here(&spot.top()?)?;
        outer.from = Some(spot.id);
        Ok(outer)
    }

    /// The repository for which git calls a hook. It calls it at the top of the working copy, and mostly that says it. But git may have been told a repository, in any folder
    /// whatever (`git --git-dir=<it> push`), and then the one that lies around here is another one, or there is none. `cflk git` tells it too: beside a single locked
    /// file lies the repository around it, and not its own.
    ///
    /// None: it has no working copy, as a mirror, so nobody writes anything in it. With the guard set for the whole computer those come by here too, and are none of our business.
    pub fn of_hook(here: &Path) -> Result<Option<Outer>> {
        let Some(told) = std::env::var_os("GIT_DIR") else {
            return Outer::here(here).map(Some);
        };
        let told = here.join(told).canonicalize()?;
        if let Some(spot) = copies::spot(&told) {
            return Outer::from_inside(spot).map(Some);
        }
        let tree = std::env::var_os("GIT_WORK_TREE").map(|t| here.join(t));
        // here, or where git was told as well, or where `.git` lies
        for at in [Some(here), tree.as_deref(), told.parent()]
            .into_iter()
            .flatten()
        {
            let Ok([_, git, _]) = repository_at(at) else {
                continue;
            };
            if git.canonicalize()? == told {
                return Outer::here(at).map(Some);
            }
        }
        // Nobody says where it lies (`git worktree`, `git clone --separate-git-dir`). Where nothing is open in it, nobody has to know.
        let ask = [
            "rev-parse",
            "--path-format=absolute",
            "--is-bare-repository",
            "--git-common-dir",
        ];
        let said = Repo::bare(&told).out(&ask)?;
        let (bare, common) = said.split_once('\n').context("git rev-parse")?;
        let outer = Outer::of(Path::new(common).canonicalize()?, told.clone(), told);
        ensure!(
            outer.all()?.is_empty(),
            "something locked is open in this repository, and its working copy is not to be found from here. Once more from inside that one (`git -C <folder> …`)"
        );
        // some people have only such a one and all their working copies beside it
        let mirror = bare == "true" && !outer.common.join("worktrees").is_dir();
        Ok((!mirror).then_some(outer))
    }

    /// For a call by git from inside a locked folder: every fetch and push there comes by here, so nothing is asked, only looked up. Of the repository around it
    /// just its place on the disk is needed.
    pub fn around_this(spot: copies::Spot) -> Result<Outer> {
        let home = spot.home();
        Ok(Outer {
            top: spot.top()?,
            git: Repo::bare(&spot.common),
            store: Arc::new(Store::at(&spot.common, &home)),
            from: Some(spot.id),
            stood: Mutex::default(),
            common: spot.common,
            home,
        })
    }

    /// What `ask` says about this repository, asked only once in a run.
    pub fn stood(&self, g: &Repo, ask: impl Fn(&Repo) -> Vec<String>) -> Vec<String> {
        let mut all = self.stood.lock().unwrap_or_else(PoisonError::into_inner);
        let line = all.entry(g.dir.clone()).or_insert_with(|| ask(g));
        line.clone()
    }

    /// One after the other: whatever changes which folders are here, where they lie, or the list of the repository around them.
    pub fn alone(&self) -> Result<File> {
        private(&self.common.join("cflk"))?;
        let f = File::create(self.common.join("cflk/lock"))?;
        f.lock()?;
        git::clear_dead_locks(&self.common, false)?;
        if self.git.dir != self.common {
            // a further working copy (`git worktree`) has its list of files for itself
            git::clear_dead_locks(&self.git.dir, false)?;
        }
        Ok(f)
    }

    /// One `cflk open`, `cflk move` or `cflk unlock` at a time in a working copy.
    pub fn opening(&self) -> Result<File> {
        private(&self.common.join("cflk"))?;
        std::fs::create_dir_all(&self.home)?;
        let f = File::create(self.home.join("open.lock"))?;
        ensure!(
            f.try_lock().is_ok(),
            "another `cflk open`, `cflk move` or `cflk unlock` is at work here"
        );
        Ok(f)
    }

    /// Every locked folder that was begun in this working copy, in the order of their places: so one comes after those around it.
    pub fn all(&self) -> Result<Vec<Unit>> {
        Ok(self.read()?.into_iter().map(|(u, _)| u).collect())
    }

    /// With each, whether the forge has something of it.
    fn read(&self) -> Result<Vec<(Unit, bool)>> {
        copies::none_lost(&self.home)?;
        copies::read(&self.common, &self.home, &self.store, false, |_| {
            self.top.clone()
        })
    }

    /// The locked folders that are open here: without those whose first push never came to its end.
    pub fn units(&self) -> Result<Vec<Unit>> {
        let all = self.read()?.into_iter();
        Ok(all.filter(|(_, sent)| *sent).map(|(u, _)| u).collect())
    }

    /// What has to be said about folders whose locking was begun, and of which the forge has nothing yet: they are hidden from the repository around them already, so
    /// nobody else would say that they are nowhere else. With each, whether another cflk is at it in this moment; that one will tell how it ends.
    pub fn begun(&self) -> Result<Vec<(String, bool)>> {
        let mut out = Vec::new();
        for u in self.all()? {
            let m = u.memo()?;
            if m.locking && m.head.turn == 0 {
                let (place, at_work) = (&u.place, u.being_made()?);
                let said = if at_work {
                    format!("{place} is being locked at this moment")
                } else {
                    // with its number: whoever does not want it any more needs that ("The way back" in the README)
                    let key = key_name(&u.id);
                    format!("{place} is not locked completely ({key}), and until then what is in it is only on this computer; `cflk lock {place}` once more finishes it")
                };
                out.push((said, at_work));
            }
        }
        Ok(out)
    }

    /// Everything that is locked inside this one and open here.
    pub fn within(&self, u: &Unit) -> Result<Vec<Unit>> {
        let mut out = Vec::new();
        for i in self.units()? {
            // one that is about to become a part of this one lies in it like every other folder
            if !u.file && beneath(&i.place, &u.place) && !i.memo()?.ending {
                out.push(i);
            }
        }
        Ok(out)
    }

    /// The way of a path from the top of the repository; the top itself is an empty text.
    pub fn place_of(&self, path: &Path) -> Result<String> {
        let abs = std::path::absolute(path)?;
        let (dir, name) = (
            abs.parent().context("the root cannot be locked")?,
            abs.file_name().context("say it by its name")?,
        );
        // the last folders of the way may not be there yet (`cflk move` makes them)
        let there = dir
            .ancestors()
            .find(|d| d.is_dir())
            .context("no such folder")?;
        let real = std::fs::canonicalize(there)
            .with_context(|| there.display().to_string())?
            .join(dir.strip_prefix(there)?)
            .join(name);
        let place = real
            .strip_prefix(std::fs::canonicalize(&self.top)?)
            .context("the path lies outside the repository")?;
        let place = place.to_str().context("the name is not UTF-8")?;
        Ok(place.to_string())
    }

    /// The locked thing that `place` belongs to, itself included.
    pub fn holder(&self, place: &str) -> Result<Option<Unit>> {
        let mut all = self.units()?;
        all.retain(|u| u.place == place || (!u.file && beneath(place, &u.place)));
        Ok(all.into_iter().max_by_key(|u| u.place.len()))
    }

    /// Everything that lies around `place`, from the inside out; the last one is the ordinary repository. `but`: whose place it is or shall be, it does not
    /// lie in itself.
    pub fn all_around(&self, place: &str, but: &str) -> Result<Vec<Around>> {
        self.around_in(&self.units()?, place, but)
    }

    /// The same for somebody who asks for each of them, and so has read them already: a hundred folders would read a hundred memos each.
    fn around_in(&self, units: &[Unit], place: &str, but: &str) -> Result<Vec<Around>> {
        let holds = |u: &&Unit| !u.file && u.id != but && beneath(place, &u.place);
        let mut all: Vec<&Unit> = units.iter().filter(holds).collect();
        all.sort_by_key(|u| std::cmp::Reverse(u.place.len()));
        let mut out = Vec::new();
        for u in all {
            out.push(Around {
                git: u.ask()?,
                dir: u.git.dir.clone(),
                inside: place[u.place.len() + 1..].into(),
                unit: Some((u.id.clone(), u.place.clone())),
            });
        }
        out.push(Around {
            git: self.git.clone(),
            dir: self.common.clone(),
            inside: place.into(),
            unit: None,
        });
        Ok(out)
    }

    /// What lies directly around it.
    pub fn around(&self, place: &str, but: &str) -> Result<Around> {
        Ok(self.all_around(place, but)?.swap_remove(0))
    }

    /// Which of these something around them holds openly too, by their numbers: it was switched to a version from before the locking, or nobody has taken them
    /// out of it yet. Git may write such a version over the files here. Also one that is not directly around them: the ordinary repository knows nothing of the
    /// folder that was locked in between.
    pub fn also_open(&self, units: &[Unit]) -> Result<BTreeSet<String>> {
        // one question for all that lie side by side
        let (all, mut asked) = (self.units()?, Vec::<(Repo, Vec<(&Unit, String)>)>::new());
        for u in units {
            for a in self.around_in(&all, &u.place, &u.id)? {
                match asked.iter_mut().find(|(git, _)| git.dir == a.git.dir) {
                    Some((_, all)) => all.push((u, a.inside)),
                    None => asked.push((a.git, vec![(u, a.inside)])),
                }
            }
        }
        let mut out = BTreeSet::new();
        for (git, all) in asked {
            let mut ask = vec!["ls-files", "-z", "--"];
            ask.extend(all.iter().map(|(_, i)| i.as_str()));
            for n in split(&git.bytes(&ask, None)?) {
                // one name may count for several: they can lie in one another
                let of = all.iter().filter(|(_, i)| n == *i || beneath(&n, i));
                out.extend(of.map(|(u, _)| u.id.clone()));
            }
        }
        Ok(out)
    }

    /// A place, written down so that it hangs on the locked folder around it.
    pub fn where_is(&self, place: &str, but: &str) -> Result<Where> {
        self.where_in(&self.units()?, place, but)
    }

    fn where_in(&self, units: &[Unit], place: &str, but: &str) -> Result<Where> {
        let around = self.around_in(units, place, but)?.swap_remove(0);
        let way = around.unit.is_some().then_some(around.inside);
        Ok(Where {
            place: place.into(),
            inside: around.unit.map(|(id, _)| id),
            way: way.unwrap_or_default(),
        })
    }

    /// The other way round: where that is on this computer.
    pub fn place_at(&self, at: &Where) -> Result<String> {
        let Some(id) = &at.inside else {
            return Ok(at.place.clone());
        };
        let all = self.units()?;
        let outer = all.iter().find(|u| u.id == *id);
        Ok(outer.map_or(at.place.clone(), |u| format!("{}/{}", u.place, at.way)))
    }

    /// Hides a place from what lies around it, and sets the guard up there: both before the first open file lies at that place. False: an ignore file brings it
    /// back in. Whoever calls this holds the lock of `alone`.
    pub fn hide(&self, place: &str, file: bool, id: &str) -> Result<bool> {
        self.keep()?;
        let around = self.around(place, id)?;
        git::set_excluded(&around.list(), &git::hiding(&around.inside, file), true)?;
        guard::set_up(&around.dir)?;
        around.hides()
    }

    /// Makes the ignore lists fit the place of a folder: the one around it, and its own for what is locked in it. Can be done at any time again.
    pub fn fit(&self, u: &Unit) -> Result<()> {
        if !self.hide(&u.place, u.file, &u.id)? {
            eprintln!("cflk: WARNING: a .gitignore of the repository brings {} back in; take that line out, or its open content can be committed by accident", u.place);
        }
        for i in self.within(u)? {
            self.hide(&i.place, i.file, &i.id)?;
        }
        u.change(|m| {
            m.fitted = u.place.clone();
            m.at.place = u.place.clone();
        })
    }

    /// Folders that lie in a locked one hang on it from now on, and go along when it gets another place. `tell`: the forge shall know that too.
    fn anchor(&self, tell: bool) -> Result<()> {
        let all = self.units()?;
        for u in &all {
            let (at, had) = (self.where_in(&all, &u.place, &u.id)?, u.memo()?.at);
            if (&at.inside, &at.way) != (&had.inside, &had.way) && at.inside.is_some() {
                u.change(|m| {
                    m.renamed |= tell;
                    m.at = at;
                })?;
            }
        }
        Ok(())
    }

    /// Sends the new places of folders that got one here. Whoever may not change a folder cannot say it for that one; then its old name stays there,
    /// which matters only to people who may not open the folder around it.
    pub fn tell(&self, keys: &dyn KeyServer) -> Result<()> {
        for u in self.units()? {
            if !u.memo()?.renamed {
                continue;
            }
            match u.push(keys, &[], Again::Nothing, None) {
                Ok(_) => {}
                Err(e) if matches!(e.downcast_ref(), Some(KeyError::NoRight(_))) => {
                    eprintln!("cflk: {}: no right to change it, so the forge still names its old place", u.place);
                    u.change(|m| m.renamed = false)?;
                }
                Err(e) => {
                    return Err(e.context(format!(
                        "{} has its new place here, but not at the forge yet; the next `cflk save` sends it",
                        u.place
                    )))
                }
            }
        }
        Ok(())
    }

    pub fn lock(&self, keys: &dyn KeyServer, path: &Path, message: &str) -> Result<String> {
        let place = self.place_of(path)?;
        ensure!(
            !place.is_empty(),
            "the top of a repository cannot be locked, only something in it"
        );
        check_place(&place)?;
        let kind =
            std::fs::symlink_metadata(path).with_context(|| format!("{}", path.display()))?;
        ensure!(
            kind.is_dir() || kind.is_file(),
            "{place} is neither a folder nor a file"
        );
        let emergency = git::emergency_keys()?;
        let one = self.alone()?;
        // looked for once, and judged only when nobody else is locking it
        let begun = self.all()?.into_iter().find(|u| u.place == place);
        let making = begun.as_ref().map(Unit::making).transpose()?;
        if begun.is_none() {
            // Locked once more from here it would have two numbers, and with two of them for one place nobody could open either.
            let there = self.elsewhere()?.into_iter();
            let mut there = there.filter(|(u, sent)| u.place == place && (*sent || u.top.is_dir()));
            if let Some((u, sent)) = there.next() {
                let next = if sent {
                    "`cflk open` opens it here too"
                } else {
                    "`cflk lock` there finishes that"
                };
                bail!(
                    "{place} is locked in another working copy of this repository, {}; {next}",
                    u.top.display()
                );
            }
        }
        if let Some(u) = &begun {
            let memo = u.memo()?;
            if memo.head.turn > 0 {
                drop(one);
                if memo.locking {
                    self.end_lock(keys, u, true)?;
                } else {
                    ensure!(u.put_back(keys)?, "{place} is locked already");
                    eprintln!("cflk: the forge has {place} again, as it was known here; `cflk save` adds what was not saved yet");
                }
                return Ok(u.id.clone());
            }
        }
        // with a pointer of ours in it the files were laid out again after an earlier try, and then that broke off too
        let ours = guard::pointed_at(path)?;
        ensure!(
            !path.join(".git").exists()
                || begun.as_ref().is_some_and(|u| ours == Some(u.id.clone())),
            "{place} is a repository of its own"
        );
        for e in &emergency {
            crate::seal::emergency(e)?;
        }
        ensure!(
            !emergency.is_empty(),
            "no emergency key is named: `git config --global --add cflk.emergency age1pq…`"
        );
        let id = begun.map_or_else(|| self.new_number(&place), |u| u.id);
        let around = self.around(&place, &id)?;
        // now, and not after hours of sending
        if around.holds()? {
            around.let_go(true).with_context(|| place.clone())?;
        }
        // What the repository around it ignores in there stays ignored, on this computer. But not when it ignores the folder itself, by a line of a person or, after
        // an interrupted try, by ours: then everything in it would be left out without a word.
        let ignored = if around.hides()? {
            Vec::new()
        } else {
            around.git.bytes(
                &[
                    "ls-files",
                    "-z",
                    "-o",
                    "-i",
                    "--exclude-standard",
                    "--directory",
                    "--",
                    &around.inside,
                ],
                None,
            )?
        };
        let tracked = tracked(&around, path, &place)?;
        if making.is_none() {
            let at = self.where_is(&place, &id)?;
            let head = Head::first(&id, at.clone(), kind.is_file(), emergency);
            let memo = Memo {
                locking: true,
                ..Memo::new(self.way_here(), at, head)
            };
            Unit::create(self, memo)?;
        }
        let unit = self.all()?.into_iter().find(|u| u.id == id);
        let unit = unit.context("the new folder is gone")?;
        let _making = match making {
            Some(m) => m,
            None => unit.making()?,
        };
        if kind.is_dir() {
            for i in self.units()? {
                if beneath(&i.place, &place) {
                    let lines = git::hiding(&i.place[place.len() + 1..], i.file);
                    git::set_excluded(&unit.git.dir.join("info/exclude"), &lines, true)?;
                }
            }
            let (ignored, over) = (split(&ignored), format!("{}/", around.inside));
            let mut names: Vec<&str> = Vec::new();
            for n in ignored.iter().filter_map(|n| n.strip_prefix(&over)) {
                // Git also names a folder when only everything that lies in it now is ignored, and after it those things. Such a folder is not ignored itself: on the
                // list, whatever is put into it later would be missing for everybody without a word.
                names.pop_if(|folder| folder.ends_with('/') && n.starts_with(*folder));
                if !n.is_empty() {
                    names.push(n);
                }
            }
            let lines: Vec<String> = names.iter().map(|n| git::exclude_line(n)).collect();
            git::set_excluded(&unit.git.dir.join("info/exclude"), &lines, true)?;
            if !names.is_empty() {
                // Said, because somebody may lock a folder just to have it saved: with `law/*` in a `.gitignore` nothing of it would be.
                let some: Vec<String> = names.iter().take(5).map(shown).collect();
                let more = match names.len().saturating_sub(5) {
                    0 => String::new(),
                    n => format!(" and {n} more"),
                };
                eprintln!("cflk: {place}: an ignore list names {}{more}; that stays out of what is locked, and only on this computer", some.join(", "));
            }
        }
        // Hidden before anything is sent: the upload of an archive takes hours, and meanwhile somebody else may say `git add -A` here. First the note that these
        // lines are ours (a person may have hidden the folder already): when it comes to nothing, exactly they go again.
        let (list, lines) = (around.list(), git::hiding(&around.inside, unit.file));
        let new = git::lacking(&list, &lines)?;
        if !new.is_empty() {
            unit.change(|m| m.hidden.extend(new))?;
        }
        let hidden = unit.memo()?.hidden;
        self.hide(&place, unit.file, &unit.id)?;
        drop(one);
        let result = (|| {
            // an earlier try may have come as far as a commit in here
            if unit.git.there("HEAD")? {
                self.back(keys, &unit)?;
            }
            unit.commit(self, &unit.look()?, message, &tracked)?;
            keys.create(&unit.id)?;
            unit.push(
                keys,
                &[Want {
                    from: Some("refs/heads/main".into()),
                    to: "refs/heads/main".into(),
                    force: false,
                }],
                Again::Nothing,
                None,
            )
        })();
        if let Err(e) = result {
            // Has it arrived all the same? The line may break after that, or git here may fail. Begun anew it would get another number, and with two of
            // them for one place nobody could open either.
            let sent = unit.memo().map_or(true, |m| m.head.turn > 0);
            let there = if sent {
                Ok(true)
            } else {
                self.store.fetch(&unit.id).map(|c| c.is_some())
            };
            match there {
                Ok(true) => return Err(e.context(format!("{place} is at the forge, but not locked here yet; `cflk lock` again finishes it"))),
                Ok(false) => {}
                Err(_) => return Err(e.context(format!("{place} is not locked yet, and the forge does not say whether something of it has arrived; `cflk lock` again goes on from there"))),
            }
            if lfs::some_arrived(&unit).unwrap_or(true) {
                return Err(e.context(format!("{place} is not locked yet; what has been uploaded stays, `cflk lock` again goes on from there")));
            }
            if !hidden.is_empty() {
                let _one = self.alone()?;
                git::set_excluded(&list, &hidden, false)?;
            }
            // Only what was made here; the folder itself was not touched.
            let _ = std::fs::remove_dir_all(&unit.at);
            // As a whole: half of the line could name another place.
            let noted = format!("{} {place}", unit.id);
            let _ = git::write_whole(&self.common.join(UNUSED), noted.as_bytes());
            return Err(e);
        }
        self.end_lock(keys, &unit, false)?;
        Ok(unit.id)
    }

    /// The number for something that is locked for the first time. When the forge has refused it before, there is a key for it at the server already, and who may lock cannot
    /// delete that: so it is used now. Only for the same place, because somebody may have been given the right to that key meanwhile, and it was meant for that and nothing else.
    /// Whoever calls this holds the lock of `alone`, or two would take the same.
    fn new_number(&self, place: &str) -> String {
        let at = self.common.join(UNUSED);
        let noted = std::fs::read_to_string(&at).unwrap_or_default();
        let old = noted.split_once(' ').filter(|(_, of)| *of == place);
        let Some((old, _)) = old.filter(|(n, _)| is_number(n)) else {
            return random_hex(8);
        };
        let _ = std::fs::remove_file(at);
        // it may have arrived after all, late
        match self.store.fetch(old) {
            Ok(None) => old.into(),
            _ => random_hex(8),
        }
    }

    /// Before an interrupted locking goes on: the repository around it may have been switched to another version meanwhile, and then git took files away.
    /// Nobody has deleted them, and what was in here already lies there again after this.
    fn back(&self, keys: &dyn KeyServer, u: &Unit) -> Result<()> {
        u.stand(self)?;
        let look = u.look()?;
        if look.gone || !u.taken(self, &look)?.is_empty() {
            u.lay_out(keys, self, None)?;
        }
        Ok(())
    }

    /// The last part of locking: from here on the repository around it leaves the folder alone. `again`: an earlier run was killed before this.
    fn end_lock(&self, keys: &dyn KeyServer, u: &Unit, again: bool) -> Result<()> {
        let place = &u.place;
        let around = self.around(place, &u.id)?;
        if again {
            self.back(keys, u)?;
            // what was committed around it meanwhile would otherwise be nowhere after this
            let tracked = tracked(&around, &u.way(), place)?;
            if u.commit(self, &u.look()?, "Save", &tracked)? {
                eprintln!("cflk: {place} has changed since; `cflk save` sends that");
            }
        }
        let one = self.alone()?;
        self.fit(u)?;
        u.point()?;
        if around.holds()? {
            let (it, _) = around.called();
            around.let_go(false).with_context(|| {
                format!("{place} is locked, but {it} still holds it open; `cflk lock` once more")
            })?;
            let next = if around.unit.is_some() {
                "`cflk save` tells the others"
            } else {
                "that still has to be committed there"
            };
            eprintln!("cflk: {it} no longer holds {place}; {next}");
        }
        u.change(|m| m.locking = false)?;
        // what is locked in it hangs on it from now on
        self.anchor(true)?;
        drop(one);
        u.stand(self)?;
        u.taken(self, &u.look()?)?; // all of it lies here, and that is noted down
        let old = around
            .git
            .out(&["rev-list", "-1", "HEAD", "--", &around.inside]);
        if !old.unwrap_or_default().is_empty() {
            let whose = match &around.unit {
                Some((_, it)) => format!("in the history of {it}, for everybody who may open that"),
                None => format!("open in the repository's history, at the forge too; `cflk lock --older {}` shows how these are locked as well", word(place)),
            };
            eprintln!(
                "cflk: {place} is locked from now on. Its older versions still stand {whose}."
            );
        }
        self.tell(keys)
    }

    /// The guard belongs into every repository that has something locked in it. `hide` sets it up; this is for one that somebody has taken out since.
    fn watch(&self) -> Result<()> {
        let units = self.units()?;
        if !units.is_empty() {
            guard::set_up(&self.common)?;
            self.not_over_hidden()?;
        }
        for u in units.iter().filter(|u| !u.file) {
            if units.iter().any(|i| beneath(&i.place, &u.place)) {
                guard::set_up(&u.git.dir)?;
            }
        }
        Ok(())
    }

    /// Git writes over a file that an ignore list hides without asking, when a commit comes that has one of that name. All that is locked is hidden, and a commit may bring
    /// it openly, by mistake or because somebody has unlocked it: what is not saved in there would be gone. With this `git pull` refuses. Git has it only for a pull that
    /// just goes forward, not for a real merge or a rebase.
    fn not_over_hidden(&self) -> Result<()> {
        let head = std::fs::read_to_string(self.git.dir.join("HEAD"))?;
        let Some(branch) = head.trim_end().strip_prefix("ref: refs/heads/") else {
            return Ok(());
        };
        let ours = format!(
            "[branch {}]\n\tmergeOptions = --no-overwrite-ignore\n",
            git::quoted(branch)
        );
        let lacks = |text: &str| !text.contains(&ours);
        let text = git::read_or_empty(&self.common.join("config"))?;
        let own = || self.git.get_all(&format!("branch.{branch}.mergeOptions"));
        // whoever has options of his own there knows what he wants
        if lacks(&String::from_utf8_lossy(&text)) && own()?.is_empty() {
            git::add_settings(&self.common, |text| match lacks(text) {
                true => ours.clone(),
                false => String::new(),
            })?;
        }
        Ok(())
    }

    /// Opens every locked folder this person has the right to, and brings the open ones up to date. How many are new, and how many stay locked.
    pub fn open(&self, keys: &dyn KeyServer) -> Result<(usize, usize)> {
        let _one = self.opening()?;
        let at_forge = self.store.fetch_all()?;
        let mut failed = Vec::new();
        // first the names that somebody else has given meanwhile: everything after it works at the new places
        let here = self.units()?;
        let news = side_by_side(&here, |u| {
            // unchanged at the forge: nothing to fetch, and no key to ask for
            let there = at_forge.get(&u.id).map(|c| (c.clone(), None));
            u.bring(keys, there).map(drop)
        });
        let mut stay = Vec::new();
        for (u, r) in here.iter().zip(news) {
            if let Err(e) = r {
                if let Some(KeyError::Unreachable(_)) = e.downcast_ref() {
                    return Err(e);
                }
                failed.push(about(&u.place, &e));
                stay.push(u.id.clone());
            }
        }
        failed.extend(self.take_over()?);
        failed.extend(self.let_go_ended(true)?);
        let mut opened = 0;
        let mut here = self.units()?;
        here.retain(|u| !stay.contains(&u.id));
        for u in &here {
            u.stand(self)?; // before the looks, see there
        }
        let looks = side_by_side(&here, Unit::look);
        for (u, look) in here.iter().zip(looks) {
            match look.and_then(|l| self.refresh(keys, u, l)) {
                Ok((said, new)) => {
                    opened += usize::from(new);
                    eprintln!("{}: {said}", u.place);
                }
                Err(e) if matches!(e.downcast_ref(), Some(KeyError::Unreachable(_))) => {
                    return Err(e)
                }
                Err(e) => failed.push(about(&u.place, &e)),
            }
        }

        let here = self.units()?;
        let new = at_forge.iter().map(|(id, c)| (id.as_str(), c.as_str()));
        let new = new.filter(|(id, _)| !here.iter().any(|u| u.id == *id) && !self.is_over(id));
        let all: Vec<_> = new.collect();
        let new = self.store.locked(all.clone())?;
        for (id, _) in all.iter().filter(|one| !new.contains(one)) {
            eprintln!("cflk: cflk/{id} is an ordinary branch, nothing is locked in it");
        }
        let heads = side_by_side(&new, |(id, commit)| self.store.head(keys, id, commit));
        let (mut found, mut closed) = (Vec::new(), 0);
        for ((id, commit), head) in new.into_iter().zip(heads) {
            match head {
                // an ordinary folder again since before this computer knew it; noted, so that it is not asked for each time
                Ok(h) if h.ended => {
                    let mut memo = Memo::new(self.way_here(), h.at.clone(), h);
                    (memo.commit, memo.over) = (commit.to_string(), true);
                    let at = self.home.join(id);
                    std::fs::create_dir_all(&at)?;
                    memo.write(&at)?;
                }
                Ok(h) => found.push((h, commit)),
                Err(e) => match e.downcast_ref::<KeyError>() {
                    Some(KeyError::NoRight(_)) => closed += 1,
                    Some(KeyError::Unreachable(_)) => return Err(e),
                    _ => failed.push(format!("{id}: {e:#}")),
                },
            }
        }
        // In rounds: first those around which nothing else is to be opened any more. Until then the place of an inner one is only what it was when somebody last gave
        // it one; the folder around it may lie elsewhere since.
        while !found.is_empty() {
            let still: BTreeSet<String> = found.iter().map(|(h, _)| h.unit.clone()).collect();
            let waits = |h: &Head| h.at.inside.as_ref().is_some_and(|o| still.contains(o));
            let (mut now, mut later): (Vec<_>, Vec<_>) =
                found.into_iter().partition(|(h, _)| !waits(h));
            if now.is_empty() {
                // a ring: two people have put them into each other at the same moment
                now = std::mem::take(&mut later);
            }
            found = later;
            let mut round = Vec::new();
            for (h, commit) in now {
                round.push((self.place_at(&h.at)?, h, commit));
            }
            round.sort_by(|a, b| a.0.cmp(&b.0));
            // which one is meant cannot be known, and whatever is put into the wrong one is open to the wrong people
            let twice = |p: &String| round.iter().filter(|(q, ..)| p == q).count() > 1;
            let claimed: BTreeSet<&String> = round.iter().map(|(p, ..)| p).collect();
            for p in claimed.into_iter().filter(|p| twice(p)) {
                failed.push(format!(
                    "{p}: two locked folders claim this place; neither was opened"
                ));
            }
            for (place, head, commit) in round.iter().filter(|(p, ..)| !twice(p)) {
                // What hangs on this one and is open here already lies where its whole way says. With this one open it belongs into it: so it is moved there
                // afterwards, like one that somebody has renamed.
                for u in self.units()? {
                    if u.memo()?.at.inside.as_ref() == Some(&head.unit) {
                        u.change(|m| {
                            let at = std::mem::replace(&mut m.at, Where::top(&u.place));
                            m.wanted.get_or_insert(at);
                        })?;
                    }
                }
                match self.open_new(keys, head, commit, place) {
                    Ok(()) => {
                        opened += 1;
                        eprintln!("{place}: open");
                    }
                    Err(e) => failed.push(about(place, &e)),
                }
            }
        }
        if opened > 0 {
            let more = self.take_over()?;
            failed.extend(
                more.into_iter()
                    .filter(|m| !failed.contains(m))
                    .collect::<Vec<_>>(),
            );
        }
        if !self.units()?.is_empty() {
            let _alone = self.alone()?;
            self.anchor(false)?;
            self.watch()?;
            self.keep()?;
        }
        self.strays()?;
        self.clear_gone()?;
        ensure!(failed.is_empty(), "{}", failed.join("\n"));
        Ok((opened, closed))
    }

    /// Fetches the big files at this place, on a computer that leaves them out otherwise: in a locked folder, or in all that lie beneath it.
    pub fn fetch(&self, keys: &dyn KeyServer, path: &Path) -> Result<()> {
        let (place, mut missing) = (self.place_of(path)?, 0);
        let called = if place.is_empty() {
            ".".into()
        } else {
            shown(&place)
        };
        ensure!(git::lies(path)?, "{called}: nothing lies there");
        let mut all = self.units()?;
        all.retain(|u| {
            place.is_empty()
                || u.place == place
                || beneath(&u.place, &place)
                || (!u.file && beneath(&place, &u.place))
        });
        ensure!(!all.is_empty(), "{called} is not in a locked folder that is open here; `cflk open` without a path opens everything you have the right to");
        for u in all {
            let asked = place
                .strip_prefix(&u.place)
                .map_or("", |rest| rest.trim_start_matches('/'));
            let _work = u.work(true)?;
            missing += u.fill(keys, Some(asked))?;
        }
        ensure!(
            missing == 0,
            "{called}: not every big file could be fetched"
        );
        eprintln!("{called}: its big files are here");
        Ok(())
    }

    /// One that is open here already. True: files had to be laid out.
    fn refresh(
        &self,
        keys: &dyn KeyServer,
        u: &Unit,
        mut look: Look,
    ) -> Result<(&'static str, bool)> {
        if u.memo()?.locking {
            let _making = u.making()?;
            self.end_lock(keys, u, true)?;
            look = u.look()?;
        }
        let memo = u.memo()?;
        if look.gone && memo.laying == Laying::Over {
            // laid out here, there would be two of them
            if let Some((what, true)) = self.moved_by_hand(u)? {
                bail!(what);
            }
        }
        let lay = memo.laying != Laying::Over || look.gone || !u.taken(self, &look)?.is_empty();
        if lay {
            let begun = memo.laying == Laying::Begun;
            u.lay_out(keys, self, begun.then_some(&memo.head))?;
            look = u.look()?;
        } else if memo.notes || look.notes {
            let work = u.work(true)?;
            u.fill(keys, None)?;
            drop(work);
            look = u.look()?; // `work` may have put something right, too
        }
        u.point()?; // somebody may have deleted it, see `Unit::save`
        let waits = ending::waits(self, u, &look)?;
        let said = u.renew(keys, self, look)?;
        Ok((waits.unwrap_or(said), lay))
    }

    fn open_new(&self, keys: &dyn KeyServer, h: &Head, commit: &str, place: &str) -> Result<()> {
        // a link on the way would let the repository decide where on the disk the open files go
        no_link_on(&self.top, Path::new(place))?;
        check_place(place)?;
        let way = self.top.join(place);
        ensure!(
            !way.join(".git").exists() || h.file,
            "a repository lies there already"
        );
        ensure!(
            !self.units()?.iter().any(|u| u.place == place),
            "another locked folder has the same place"
        );
        // left behind by a run that was killed before anything lay open here, or after its push had arrived: either way all of it is at the forge
        let old = self.home.join(&h.unit);
        let begun = self.all()?.into_iter().find(|u| u.id == h.unit);
        let around = self.around(place, &h.unit)?;
        if around.holds()? {
            // git would take those files away with the next pull, and they would be missing from the locked folder
            ensure!(
                begun.is_none(),
                "it is not locked completely; `cflk lock {place}` once more finishes it"
            );
            ensure!(
                around.unit.is_none(),
                "the locked folder around it still holds it open; whoever locked it has to `cflk save` that one too, then `cflk open` again"
            );
            bail!("the repository around it still holds it open here: first get the newest state of that one (`git pull`), then `cflk open` again. If it still does then, whoever locked it has not saved that around it yet");
        }
        if old.exists() {
            // Only what a killed `cflk open` began goes, and that has no branch yet. Everything else may be work that is nowhere else.
            let _making = begun.as_ref().map(Unit::making).transpose()?;
            match Repo::bare(old.join("git")).out(&["for-each-ref", "refs/heads"]) {
                Ok(b) if b.is_empty() => std::fs::remove_dir_all(old)?,
                Ok(_) => bail!("{} is there and may hold work that is nowhere else; if it is this computer that locked it: `cflk lock {place}` once more finishes it", old.display()),
                Err(_) => {
                    // no repository that git knows: killed while it was being made, or damaged. Kept, but not in the way
                    let kept = old.with_extension(format!("kept-{}", random_hex(4)));
                    std::fs::rename(&old, &kept)?;
                    eprintln!("cflk: something incomplete lay at {}; it was put aside: {}", old.display(), kept.display());
                }
            }
        }
        // The ignore list may name this place already, for another working copy of this repository: so not only with the lines of this one (`hide`).
        self.keep()?;
        // the head only counts as taken in when all its blocks are here
        let mut first = Head::first(&h.unit, h.at.clone(), h.file, vec![]);
        first.name_key.clear();
        let memo = Memo {
            laying: Laying::Begun,
            ..Memo::new(self.way_here(), h.at.clone(), first)
        };
        Unit::create(self, memo)?;
        let unit = self.all()?.into_iter().find(|u| u.id == h.unit);
        let unit = unit.context("the new folder is gone")?;
        copies::from_next_door(&unit);
        let done = (|| {
            let head = unit.bring(keys, Some((commit.into(), Some(h.clone()))))?;
            let head = head.context("the forge no longer has it")?;
            unit.lay_out(keys, self, Some(&head))
        })();
        if done.is_err() && unit.memo().is_ok_and(|m| m.laying == Laying::Begun) {
            // nothing of it was laid out yet
            let _ = std::fs::remove_dir_all(&unit.at);
            let _ = std::fs::remove_dir(&way); // only when it is empty
        }
        done
    }
}

/// The open content of all locked folders of a repository, and their names, lie in here: nobody else on this computer has to be able to look.
fn private(dir: &Path) -> Result<()> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    if !dir.is_dir() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
    }
    if dir.metadata()?.permissions().mode() & 0o077 != 0 {
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// What the repository around it holds of a folder, as names in the folder. It goes along, also when an ignore list names it.
fn tracked(around: &Around, path: &Path, place: &str) -> Result<Vec<OsString>> {
    let ask = ["ls-files", "-s", "-z", "--", &around.inside];
    let all = around.git.bytes(&ask, None)?;
    let over = format!("{}/", around.inside);
    let mut out = Vec::new();
    // "<mode> <object> <stage>", a tab, and the name
    for l in all.split(|b| *b == 0) {
        let mut parts = l.splitn(2, |b| *b == b'\t');
        let Some(name) = parts.nth(1) else { continue };
        // A submodule. When it was never fetched here, an empty folder lies there or nothing at all, and its number would go out of the repository without a word.
        let submodule = |at: &Path| {
            Ok::<_, anyhow::Error>(l.starts_with(b"160000 ") && guard::pointed_at(at)?.is_none())
        };
        ensure!(
            name != around.inside.as_bytes() || !submodule(path)?,
            "{place} is a repository of its own"
        );
        let Some(n) = name.strip_prefix(over.as_bytes()).map(os) else {
            continue;
        };
        let at = path.join(n);
        if submodule(&at)? {
            return Err(foreign(place, &shown(n)));
        }
        if git::lies(&at)? {
            out.push(n.to_os_string());
        }
    }
    Ok(out)
}
