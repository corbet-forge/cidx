//! What lies at the forge for one locked folder: the branch `cflk/<number>`, a commit without parent and without history, with
//!
//!   h                    the head: where the folder belongs, its branches, the list of its blocks (locked)
//!   b/<name>.<part>      a block: a Git pack with new commits, trees and small files (locked, cut into parts of 48 MiB)
//!   l/<xx>/<rest>        a big file: the Git LFS note that names its locked form; the path is a keyed hash, so it says nothing
//!
//! An ordinary branch, not a hidden reference: so every clone, every mirror and every backup of the repository has the locked folders too, by itself.
//! A forge's push mirrors carry branches and tags and nothing else.
//!
//! A new state is a new commit that names the old blocks again and the new ones; blocks that were packed anew are no longer named, and the forge's
//! own tidying frees them. Only new things travel: the branch is fetched without big blobs, and when it is pushed the old commit is marked
//! as "shallow", which makes git leave out everything that the old commit names (without the mark git sends it all again).

use crate::{
    git::{self, Repo},
    keys::KeyServer,
    memo::Where,
    seal, side_by_side,
};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{IsTerminal, Read},
    path::{Path, PathBuf},
    process::{Child, ChildStdout, Stdio},
    sync::OnceLock,
};

pub const PART: u64 = 48 << 20; // GitHub takes no file above 100 MiB, and warns above 50

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Block {
    pub name: String,
    pub parts: u32,
    pub bytes: u64,
    /// The commits the branches stood at after this block: everything they reach is in this block and those before it.
    pub tips: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Head {
    pub v: u32,
    pub unit: String,
    #[serde(flatten)]
    pub at: Where,
    /// A single locked file instead of a folder.
    pub file: bool,
    /// Counts up with every change: an older state that is offered again is recognised.
    pub turn: u64,
    pub branch: String,
    pub refs: BTreeMap<String, String>,
    pub blocks: Vec<Block>,
    /// The Git trees `b/` and `l/` of this state, empty when there is none. What lies in them is not bound to the head by itself; without this the forge could
    /// put something of an older state beside the newest head, or a damaged block, and the next save would pass that on to everybody.
    pub b: String,
    pub l: String,
    /// For the names below `l/`.
    pub name_key: String,
    /// The emergency keys, public halves. They travel with the folder, inside the lock: the forge cannot put in one of its own.
    pub emergency: Vec<String>,
    /// It is an ordinary folder again (`cflk unlock`), and this is its last state. Such a head has the form 2: a `cflk` that does not know this word would leave it out
    /// and go on saving, and then there would be two folders at one place.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ended: bool,
    /// What the repository around it had when that happened: the commit that lay open there, and all those that had brought something to this place until then, in whatever branch. The
    /// ordinary one comes with none of them and with nothing before them, see `Around::comes`.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub before: BTreeSet<String>,
    /// Its older versions stood openly in the history of the repository around it, and were taken out of there.
    #[serde(default, skip_serializing_if = "Older::is_none")]
    pub older: Older,
}

/// What must not come back into the history of the repository around it, see older.rs and guard.rs. It travels with the folder, because the old history still lies on the
/// computers of all others, and one `git pull` there is enough.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Older {
    /// The first commits that held the place openly. Every later one of the old history has one of them before it.
    pub first: BTreeSet<String>,
    /// What came in the place of the commits that the forge had at that time, without those that lie before another one. It holds nothing of the place, and nothing that
    /// was not open at the forge already.
    pub instead: BTreeSet<String>,
    /// The places at which it stood openly in the old history. A `git rebase` gives an old commit another number, and then its place is the only thing by which somebody
    /// knows it who has not opened the folder. It may have got another place since (`cflk move`), or had another one before (`--was`).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub places: BTreeSet<String>,
}

impl Older {
    pub fn is_none(&self) -> bool {
        self.first.is_empty()
    }

    /// What this computer has changed since `base` and not said at the forge yet, together with what somebody else has said there meanwhile (`theirs`).
    pub fn joined(&self, base: &Older, theirs: &Older) -> Older {
        let one = |of: fn(&Older) -> &BTreeSet<String>| -> BTreeSet<String> {
            let [base, mine, theirs] = [base, self, theirs].map(of);
            let gone =
                |id: &String| base.contains(id) && !(mine.contains(id) && theirs.contains(id));
            let all = mine.union(theirs);
            all.filter(|id| !gone(id)).cloned().collect()
        };
        Older {
            first: one(|o| &o.first),
            instead: one(|o| &o.instead),
            places: one(|o| &o.places),
        }
    }
}

impl Head {
    /// Of a folder that was never at the forge.
    pub fn first(unit: &str, at: Where, file: bool, emergency: Vec<String>) -> Head {
        Head {
            v: 1,
            unit: unit.into(),
            at,
            file,
            turn: 0,
            branch: "main".into(),
            refs: BTreeMap::new(),
            blocks: vec![],
            b: String::new(),
            l: String::new(),
            name_key: random_hex(32),
            emergency,
            ended: false,
            before: BTreeSet::new(),
            older: Older::default(),
        }
    }
}

/// Blobs up to this size come along when the state is fetched, so small folders need one request; bigger ones wait until somebody opens them.
const SMALL: &str = "blob:limit=64k";
/// Far more than any head needs. Whoever may push to the repository can put a branch there, also without a right to anything that is locked in it.
const MOST: u64 = 16 << 20;
const ALL: &str = "+refs/heads/cflk/*:refs/heads/cflk/*";

/// The other repositories that the outer one knows by a name.
#[derive(Default)]
pub struct Remotes {
    /// Somebody has said which of them is the forge (`git config cflk.remote`).
    pub set: Option<String>,
    pub all: BTreeSet<String>,
}

impl Remotes {
    pub fn usual(&self) -> Result<&str> {
        Ok(match (&self.set, self.all.len()) {
            (Some(set), _) => set,
            (_, 0) => bail!("this repository has no forge yet: `git remote add origin <address>`"),
            (_, 1) => self.all.first().context("no remote")?,
            _ if self.all.contains("origin") => "origin",
            _ => bail!("which of the remotes of this repository is the forge? `git config cflk.remote <name>`"),
        })
    }
}

/// The place on this computer for what the forge holds: one bare repository for all locked folders of a working copy, `.git/cflk/store`. It is only a
/// copy, it can be deleted at any time. A further working copy (`git worktree`) has one of its own: with a common one a slow fetch of the one could put back
/// what a push of the other has just noted, and one of the two would believe that the forge shows it an old state.
pub struct Store {
    pub repo: Repo,
    common: PathBuf,
    remote: OnceLock<String>,
}

impl Store {
    /// `common`: the folder with the outer repository's settings; address and credentials are taken from there. `home`: see copies.rs.
    pub fn at(common: &Path, home: &Path) -> Store {
        Store::in_folder(common, home.join("store"))
    }

    /// One more for a single task that takes long. Big files that are on their way for it lie apart from those of all others, and after a death they go together with
    /// its folder. It sees the objects that this one has.
    pub fn another(&self, dir: PathBuf) -> Result<Store> {
        let mut there = Store::in_folder(&self.common, dir);
        there.make()?;
        let see = "GIT_ALTERNATE_OBJECT_DIRECTORIES".to_string();
        there.repo.env = vec![(see, self.repo.dir.join("objects"))];
        Ok(there)
    }

    fn in_folder(common: &Path, dir: PathBuf) -> Store {
        Store {
            repo: Repo::bare(dir),
            common: common.into(),
            remote: OnceLock::new(),
        }
    }

    /// The name of the forge in the outer repository's settings: `origin`, or the only one that there is. Somebody may have renamed it (`git remote rename`) or have
    /// given it another name from the beginning (`git clone -o`).
    pub fn remote(&self) -> Result<&str> {
        if self.remote.get().is_none() {
            let _ = self.remote.set(self.remotes()?.usual()?.into());
        }
        self.remote.get().map(String::as_str).context("no remote")
    }

    /// Only for a clone in which nothing is open: there the guard finds out which one has something locked, by whatever name.
    pub fn take(&self, remote: &str) -> Result<()> {
        // it is only known before when the last one that was open has become an ordinary folder again a moment ago, in the same call
        let one = self.remote.get_or_init(|| remote.into());
        ensure!(one == remote, "{remote} has something locked, and until now {one} was the forge here; the same push again");
        Ok(())
    }

    pub fn remotes(&self) -> Result<Remotes> {
        let g = Repo::bare(&self.common);
        let mut out = Remotes::default();
        for l in g.get_like(r"^(cflk\.remote|remote\..*\.url)$")? {
            let Some((name, value)) = l.split_once('\n') else {
                continue;
            };
            match name.strip_prefix("remote.") {
                Some(n) => drop(out.all.insert(n.trim_end_matches(".url").into())),
                None => out.set = Some(value.to_string()).filter(|v| !v.is_empty()),
            }
        }
        Ok(out)
    }

    /// Those of them that have something locked, as far as this clone has heard: git keeps each branch of another repository as `refs/remotes/<its name here>/…`.
    pub fn heard_of(&self, remotes: &Remotes) -> Result<BTreeSet<String>> {
        let ask = [
            "for-each-ref",
            "--format=%(refname)",
            "refs/remotes/**/cflk/*",
        ];
        let list = Repo::bare(&self.common).out(&ask)?;
        let of = |name: &'_ str| {
            let (remote, id) = name.strip_prefix("refs/remotes/")?.rsplit_once("/cflk/")?;
            (is_number(id) && remotes.all.contains(remote)).then(|| remote.to_string())
        };
        Ok(list.lines().filter_map(of).collect())
    }

    /// Makes it, if it is not there yet or was made for another forge.
    pub fn make(&self) -> Result<()> {
        let (dir, remote) = (&self.repo.dir, self.remote()?);
        let made = format!("\n[cflk]\n\tmadeFor = {}\n", git::quoted(remote));
        let ready = || std::fs::read_to_string(dir.join("config")).is_ok_and(|t| t.contains(&made));
        if ready() {
            return Ok(());
        }
        // several may lock their first folder in the same moment
        let one = self.beside_it("making")?;
        one.lock()?;
        if ready() {
            return Ok(());
        }
        let _ = std::fs::remove_dir_all(dir);
        std::fs::create_dir_all(dir)?;
        git::init(&self.common, dir)?;
        // Below what git wrote itself, so ours counts. Locked bytes do not get smaller, so git need not try. No tidying by git: the own states name
        // blocks that were never kept here, which git takes for damage; `fetch_all` replaces the whole store instead.
        // `lfs.storage`: a store for big files that this computer shares among its repositories may be readable to others.
        let settings = git::relative(dir, &self.common.join("config"));
        let mut text = std::fs::read(dir.join("config"))?;
        text.extend(
            format!(
                "[include]\n\tpath = {1}\n[core]\n\trepositoryformatversion = 1\n\tbare = true\n\tcompression = 0\n[pack]\n\tcompression = 0\n[gc]\n\tauto = 0\n[maintenance]\n\tauto = false\n[lfs]\n\tstorage = lfs\n\tlocksverify = false\n\trepositoryformatversion = 0\n[extensions]\n\tpartialClone = {0}\n[remote {0}]\n\tpromisor = true\n\tpartialCloneFilter = {SMALL}{made}",
                git::quoted(remote),
                git::quoted(&settings.to_string_lossy()),
            )
            .bytes(),
        );
        git::write_whole(&dir.join("config"), &text)
    }

    /// A file beside the store that is only locked. In a further working copy in which nothing was ever opened its folder is missing too, and the first one to come by is the
    /// guard of a `git push`.
    fn beside_it(&self, what: &str) -> Result<File> {
        let at = self.repo.dir.with_extension(what);
        at.parent().map_or(Ok(()), std::fs::create_dir_all)?;
        Ok(File::create(at)?)
    }

    /// Whoever works with the store holds this; it only keeps `fetch_all` from replacing the store meanwhile.
    pub fn hold(&self) -> Result<File> {
        let f = self.beside_it("lock")?;
        self.share(&f)?;
        Ok(f)
    }

    fn share(&self, lock: &File) -> Result<()> {
        // What an earlier run left behind when it was killed. Only while nobody else is in here: two that clear away at the same time could take away the lock
        // that the git of the other one has got in between.
        if lock.try_lock().is_ok() {
            git::clear_dead_locks(&self.repo.dir, true)?;
        }
        Ok(lock.lock_shared()?)
    }

    /// The commit at the forge, or none when it has none.
    pub fn fetch(&self, unit: &str) -> Result<Option<String>> {
        self.make()?;
        let r = reference(unit);
        if let Err(e) = self.get(&[&format!("+{r}:{r}")]) {
            // not there, or no answer at all? Only the first is an answer.
            if !self
                .repo
                .out(&["ls-remote", self.remote()?, &r])?
                .is_empty()
            {
                return Err(e);
            }
            let _ = self.repo.ok(&["update-ref", "-d", &r]);
            return Ok(None);
        }
        self.repo.out(&["rev-parse", "--verify", &r]).map(Some)
    }

    fn get(&self, what: &[&str]) -> Result<()> {
        // `--refmap=`: only what is asked for, and not also what the settings of the repository around it say
        let mut args = vec![
            "fetch",
            "-q",
            "--no-tags",
            "--no-write-fetch-head",
            "--refmap=",
        ];
        let filter = format!("--filter={SMALL}");
        args.extend([filter.as_str(), self.remote()?]);
        args.extend(what);
        self.repo.out(&args).map(drop)
    }

    /// All locked folders of the repository in one request: their numbers, each with its commit.
    pub fn fetch_all(&self) -> Result<BTreeMap<String, String>> {
        // many small packs make git slow: then the store is made anew, if nobody is working with it
        let packs = std::fs::read_dir(self.repo.dir.join("objects/pack")).map_or(0, |d| d.count());
        let alone = self.beside_it("lock")?;
        if packs > 300 && alone.try_lock().is_ok() {
            let new = self.repo.dir.with_extension("new");
            let _ = std::fs::remove_dir_all(&new);
            let there = Store::in_folder(&self.common, new.clone());
            there.make()?;
            there.get(&[ALL])?;
            std::fs::remove_dir_all(&self.repo.dir)?;
            std::fs::rename(&new, &self.repo.dir)?;
        } else {
            self.share(&alone)?;
            self.make()?;
            self.get(&["--prune", ALL])?;
        }
        let list = "--format=%(refname:lstrip=3) %(objectname)";
        let list = self.repo.out(&["for-each-ref", list, "refs/heads/cflk/"])?;
        Ok(list
            .lines()
            .filter_map(|l| l.split_once(' '))
            .filter(|(id, _)| is_number(id))
            .map(|(id, c)| (id.to_string(), c.to_string()))
            .collect())
    }

    /// The heads of these states, each with the number of its folder, whether this computer has heard of them before or not.
    pub fn heads(
        &self,
        keys: &dyn KeyServer,
        states: &[(&str, &str)],
    ) -> Result<Vec<Result<Head>>> {
        let _hold = self.hold()?;
        self.bring(states)?;
        Ok(side_by_side(states, |(unit, commit)| {
            self.head(keys, unit, commit)
        }))
    }

    /// Those of these states that hold something locked. Whoever may push to the repository can give an ordinary branch such a name too. In that there is nothing that a key opens, and nobody
    /// has to wait for one.
    pub fn locked<'a>(&self, states: Vec<(&'a str, &'a str)>) -> Result<Vec<(&'a str, &'a str)>> {
        let _hold = self.hold()?;
        self.bring(&states)?;
        let has = |(_, commit): &(&str, &str)| self.repo.out(&["ls-tree", commit, "--", "h"]);
        let mut out = Vec::new();
        for (one, h) in states.iter().zip(side_by_side(&states, has)) {
            if !h?.is_empty() {
                out.push(*one);
            }
        }
        Ok(out)
    }

    /// Fetches these states as far as they are not here. No reference is moved for that: another `cflk` may be at work in here, and with those it says what it has seen itself.
    fn bring(&self, states: &[(&str, &str)]) -> Result<()> {
        self.make()?;
        let mut far: BTreeSet<&str> = states.iter().map(|(_, commit)| *commit).collect();
        let here = self.repo.objects(&far)?;
        far.retain(|commit| !here.contains_key(*commit));
        match far.is_empty() {
            true => Ok(()),
            false => self.get(&Vec::from_iter(far)),
        }
    }

    /// The head of a state, opened, and compared with what lies beside it.
    pub fn head(&self, keys: &dyn KeyServer, unit: &str, commit: &str) -> Result<Head> {
        let list = self.repo.out(&["ls-tree", commit])?; // "<mode> <kind> <object>\t<name>"
        let id = |name: &str| {
            let mut all = list.lines().filter_map(|l| l.split_once('\t'));
            let what = all.find(|(_, n)| *n == name)?.0;
            what.rsplit(' ').next()
        };
        let h = id("h").with_context(|| format!("no head lies in cflk/{unit}"))?;
        let locked = Parts::new(&self.repo, vec![h.into()]).take(MOST);
        let mut text = Vec::new();
        seal::open(keys, unit, "h", locked)?.read_to_end(&mut text)?;
        let head = read_head(&text, unit)?;
        for (what, own, name) in [("blocks", &head.b, "b"), ("notes", &head.l, "l")] {
            ensure!(
                own == id(name).unwrap_or_default(),
                "the forge has put the {what} of another state beside the head of {}",
                head.at.place
            );
        }
        Ok(head)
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
            let remote = self.remote()?;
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
                    remote,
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
                // Many have set that (`push.followTags`). Git would compare its tags with all that the forge has, and fetch every commit into the store that it does not know here.
                "--no-follow-tags",
                &format!("--force-with-lease={r}:{}", old.unwrap_or("")),
                self.remote()?,
                &format!("{new}:{r}"),
            ])
            // not without an input: that is the lock of the folder (`Repo::hold`). A push goes on when `cflk` is killed, and whoever comes next has to wait for it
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
        let now = git::listed(&self.repo.out(&["ls-remote", self.remote()?, &r])?)?;
        if now.get(&r).map(String::as_str) != old {
            return Ok(false);
        }
        // A forge that looks for secrets in what it gets sees only random bytes here, and these may look like one. Each lock is made with a new key, so the next try sends others.
        bail!(
            "the forge did not take the locked blocks. If it says that it has found a secret in them: they look like one by chance, and the same command once more sends other bytes; refused again, it is something else. {}",
            String::from_utf8_lossy(&o.stderr).trim()
        )
    }
}

/// The branch of a locked folder, at the forge and in the store.
pub fn reference(unit: &str) -> String {
    format!("refs/heads/cflk/{unit}")
}

pub fn is_number(id: &str) -> bool {
    id.len() == 16 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

pub fn read_head(text: &[u8], unit: &str) -> Result<Head> {
    let h: Head = serde_json::from_slice(text).context("the head cannot be read")?;
    if h.v != 1 + u32::from(h.ended) {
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
    check_place(&h.at.place)?;
    match &h.at.inside {
        Some(outer) => {
            ensure!(is_number(outer), "not a number: {outer:?}");
            check_place(&h.at.way)?;
        }
        None => ensure!(h.at.way.is_empty(), "a way from nowhere"),
    }
    // each new state adds one to it, and a number that starts anew at 0 would mean "never at the forge"
    ensure!(h.turn < 1 << 62, "not a turn: {}", h.turn);
    let hex = |t: &str| t.bytes().all(|b| b.is_ascii_hexdigit());
    let id = |t: &String| matches!(t.len(), 40 | 64) && hex(t);
    ensure!(
        [&h.b, &h.l].iter().all(|t| t.is_empty() || id(t)),
        "not a tree: {:?} {:?}",
        h.b,
        h.l
    );
    // a short one would let the forge try out which files lie in the folder
    ensure!(
        h.name_key.len() == 64 && hex(&h.name_key),
        "not a key for names"
    );
    for e in &h.emergency {
        seal::emergency(e)?;
    }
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
    // Not its places: nothing is ever laid out there, they are only compared. A folder may have had a name that nothing may be locked under, and it would be closed for good.
    let mut old = h.older.first.iter().chain(&h.older.instead);
    let good = old.all(id) && h.before.iter().all(id);
    ensure!(good, "not commits: {:?} {:?}", h.older, h.before);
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
    // Git obeys these wherever they lie, in the repository around it too: with one of them a single locked file could bring other locked folders back out of the
    // ignore list, or send big files elsewhere.
    const RULES: [&str; 4] = [".gitignore", ".gitattributes", ".gitmodules", ".lfsconfig"];
    // as git and some disks compare names: without the end, and capitals are like small letters
    let is = |s: &str, name: &str| s.trim_end_matches([' ', '.']).eq_ignore_ascii_case(name);
    let bad = |s: &str| {
        s.is_empty()
            || s == "."
            || s == ".."
            || is(s, ".git")
            || s.to_ascii_lowercase().starts_with("git~") // the short name of .git on Windows disks
            || s.contains(|c: char| c.is_control() || c == '\\') // a name is also shown in a terminal, which obeys some signs
    };
    if place.split('/').any(bad) {
        bail!("{place:?} cannot be the place of something locked: it leads elsewhere, or has a sign in it that a terminal obeys, as a tab");
    }
    if let Some(r) = RULES.iter().find(|r| place.split('/').any(|s| is(s, r))) {
        bail!("{place}: git itself reads a {r}, so nothing of that name can be locked");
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

    const C: &str = "0123456789012345678901234567890123456789";

    /// What one has taken back is gone, what one has added stays, and what both have done counts once.
    #[test]
    fn two_words_about_the_old_history() {
        let of = |all: &str| Older {
            first: all.split(' ').map(String::from).collect(),
            ..Older::default()
        };
        let (base, mine, theirs) = (of("a b c"), of("b c d e"), of("a c e f"));
        assert_eq!(mine.joined(&base, &theirs), of("c d e f"));
        assert_eq!(theirs.joined(&base, &mine), of("c d e f"));
        assert_eq!(mine.joined(&base, &base), mine);
        assert_eq!(base.joined(&base, &theirs), theirs);
    }

    #[test]
    fn a_head_may_only_name_branches_blocks_and_places() {
        for good in ["refs/heads/main", "refs/tags/v1.0", "refs/heads/a/b-c"] {
            assert!(is_reference(good), "{good}");
        }
        for bad in [
            "HEAD",
            "refs/cflk/x",
            "refs/notes/commits",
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
        for bad in [
            ".gitignore",
            "a/.GitAttributes",
            "a/.gitmodules.",
            ".lfsconfig",
        ] {
            assert!(check_place(bad).is_err(), "{bad}");
        }
        assert!(check_place("law/court [1]/.github").is_ok());
        let head = |tips: &str, refs: &str| {
            let key = "ab".repeat(32);
            format!(
                r#"{{"v":1,"unit":"u","place":"a","file":false,"turn":1,"branch":"main","refs":{refs},"blocks":[{{"name":"ab","parts":1,"bytes":1,"tips":[{tips}]}}],"b":"{C}","l":"","name_key":"{key}","emergency":[]}}"#
            )
        };
        let good = head(
            &format!("\"{C}\""),
            &format!(r#"{{"refs/heads/main":"{C}"}}"#),
        );
        assert!(read_head(good.as_bytes(), "u").is_ok());
        for (from, to) in [
            (r#""turn":1"#, r#""turn":18446744073709551615"#),
            ("abab", ""),
            (r#""l":"""#, r#""l":"--all""#),
            (r#""emergency":[]"#, r#""emergency":["\u001b]0;x"]"#),
            (
                r#""emergency":[]"#,
                r#""emergency":[],"older":{"first":["HEAD"],"instead":[]}"#,
            ),
            (
                r#""emergency":[]"#,
                r#""emergency":[],"older":{"first":[],"instead":["--all"]}"#,
            ),
            (
                r#""emergency":[]"#,
                r#""emergency":[],"before":["--output=/tmp/x"]"#,
            ),
            (r#""place":"a""#, r#""place":".gitignore""#),
        ] {
            let bad = good.replace(from, to);
            assert!(
                bad != good && read_head(bad.as_bytes(), "u").is_err(),
                "{to}"
            );
        }
        assert!(read_head(head(r#""--output=/tmp/x""#, "{}").as_bytes(), "u").is_err());
        assert!(read_head(head("", r#"{"refs/heads/main":"--all"}"#).as_bytes(), "u").is_err());
    }
}
