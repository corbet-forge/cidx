//! Joining what somebody else has saved with what is saved here.
//!
//! Git only works out what comes of it (`git merge-tree`); it does not write the files. `git merge` writes them in place, one after the other, and leaves the
//! one that it was killed in cut short: the next `cflk save` would take that for somebody's work and pass it on to everybody. It also writes over files that an
//! ignore list names, without a word, although those are in no version.
//!
//! So everything is made ready first: the new files beside their place, and the commit that holds both sides. Then the files change places with the old ones,
//! each whole and in one step (exchange.rs), then git's list, and last the branch. Whatever dies before the branch has moved is taken back, all of it; after
//! that it is over.

use crate::{
    exchange::{Journal, Step},
    git::{self, away, lies, Repo},
    keys::KeyServer,
    lfs,
    outer::Outer,
    place::{between, Mark},
    unit::{beneath, list, names, os, shown, Rule, Unit},
};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    ffi::{OsStr, OsString},
    os::unix::ffi::OsStrExt,
    path::PathBuf,
};

/// A version of a file: its kind (`100644`, `100755`, `120000`) and its content, as git names them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    pub kind: String,
    pub object: String,
}

impl Version {
    /// Whether that is what lies there. `called`: by what names git knows its content. `modes`: whether this disk tells programs from other files.
    pub fn lies(&self, here: Option<Mark>, called: &[String; 2], modes: bool) -> bool {
        let file = |kind: &str| !modes && kind.starts_with("100");
        let same = |kind: &str| kind == self.kind || (file(kind) && file(&self.kind));
        called.contains(&self.object) && here.is_some_and(|m| same(m.kind()))
    }
}

/// Whether this disk tells programs from other files.
pub fn modes(g: &Repo) -> Result<bool> {
    Ok(g.get("core.filemode")?.is_none_or(|v| v != "false"))
}

/// Whether git's list, which says so with zeros, means that version, or that there is no such file.
fn listed(kind: &str, object: &str, version: &Option<Version>) -> bool {
    match version {
        Some(v) => (&*v.kind, &*v.object) == (kind, object),
        None => object.bytes().all(|b| b == b'0'),
    }
}

/// A file that is not the same after joining. No version: there is no such file.
struct Change {
    name: OsString,
    old: Option<Version>,
    new: Option<Version>,
    /// What lies in its place now.
    here: Option<Mark>,
    /// Nothing is to be done with that: it is the new version already, or no file of the folder any more.
    done: bool,
    /// Git's list says already what comes of it, because somebody has noted the same.
    noted: bool,
}

/// What git's list says about a file: a line for each version, "<kind> <object> <which>". None for one that goes, up to three when somebody has to decide.
type Lines = Vec<String>;

/// What a join has to know again after a death.
#[derive(Serialize, Deserialize)]
pub struct Joins {
    /// The version of the other side.
    with: String,
    /// Everything that it writes into git's list, and so what goes again after a death. Not what stood there before: that is somebody's.
    noted: Vec<(OsString, Lines)>,
}

impl Joins {
    fn new(with: &str, all: &[Change], undecided: BTreeMap<OsString, Lines>) -> Joins {
        let mut noted = undecided;
        for c in all.iter().filter(|c| !c.noted) {
            let new = c.new.iter().map(|v| format!("{} {} 0", v.kind, v.object));
            noted.entry(c.name.clone()).or_insert_with(|| new.collect());
        }
        Joins {
            with: with.into(),
            noted: noted.into_iter().collect(),
        }
    }

    /// Writes it, in one step. The rest of the list stays as it is, also what somebody has noted for the next commit.
    fn note(&self, g: &Repo) -> Result<()> {
        let line =
            |what: &str, name: &OsStr| [what.as_bytes(), b"\t", name.as_bytes(), b"\0"].concat();
        let gone = format!("0 {} 0", "0".repeat(self.with.len()));
        // First everything goes: a name may stand for a file only when nothing lies beneath it any more, and for several versions only when there is none.
        let mut lines: Vec<u8> = self
            .noted
            .iter()
            .flat_map(|(n, _)| line(&gone, n))
            .collect();
        for (n, new) in &self.noted {
            lines.extend(new.iter().flat_map(|l| line(l, n)));
        }
        g.feed(&["update-index", "-z", "--index-info"], &lines)?;
        // their sizes and times, or the next question reads all of them
        let _ = g.ok(&["update-index", "-q", "--refresh"]);
        Ok(())
    }

    /// Takes it out again, file by file, and only where the list still says exactly that: the rest is somebody's. Not `git reset` with their names: when a file came
    /// in the place of a folder, that would take back everything beneath the name, also what somebody has noted there.
    pub fn take_back(&self, g: &Repo) -> Result<()> {
        let now = by_name(names(&g.bytes(&["ls-files", "--stage", "-z"], None)?))?;
        let ours = |n: &OsString, new: &Lines| now.get(n).map_or(new.is_empty(), |l| l == new);
        let mut before = by_name(names(&g.bytes(&["ls-tree", "-r", "-z", "HEAD"], None)?))?;
        // "<kind> blob <object>" there, "<kind> <object> 0" here. Git could write them so by itself (`--format`), but then it puts every name with an umlaut in
        // quotes, also with `-z`, and that would be taken for a file that was not there.
        for l in before.values_mut().flatten() {
            let w: Vec<&str> = l.split(' ').collect();
            ensure!(w.len() == 3, "git ls-tree says something unknown: {l}");
            *l = format!("{} {} 0", w[0], w[2]);
        }
        let all = self.noted.iter().filter(|(n, new)| ours(n, new));
        let noted: Vec<_> = all
            .map(|(n, _)| (n.clone(), before.remove(n).unwrap_or_default()))
            .collect();
        if noted.is_empty() {
            return Ok(());
        }
        Joins {
            with: self.with.clone(),
            noted,
        }
        .note(g)
    }

    /// Whether the branch holds it, or git knows that somebody is merging it: from there on it is not taken back any more.
    pub fn is_over(&self, g: &Repo) -> Result<bool> {
        let merging = git::read_or_empty(&g.dir.join("MERGE_HEAD"))?;
        let merging = String::from_utf8_lossy(&merging);
        Ok(merging.lines().any(|l| l == self.with)
            || (g.has(&self.with)?
                && g.yes(&["merge-base", "--is-ancestor", &self.with, "HEAD"])?))
    }
}

/// Lines of git's list, "<kind> <object> <which>\t<name>", put together for each name.
fn by_name(lines: Vec<OsString>) -> Result<BTreeMap<OsString, Lines>> {
    let mut out: BTreeMap<OsString, Lines> = BTreeMap::new();
    for l in &lines {
        let l = l.as_bytes();
        let at = l.iter().position(|b| *b == b'\t');
        let (what, name) = l.split_at(at.context("git says something unknown")?);
        let what = String::from_utf8_lossy(what).into();
        out.entry(os(&name[1..]).into()).or_default().push(what);
    }
    Ok(out)
}

impl Unit {
    /// Joins `up`, what the forge has, with what is saved here. False: somebody has to save or to decide something first.
    pub fn take(&self, keys: &dyn KeyServer, outer: &Outer, up: &str) -> Result<bool> {
        let g = self.open()?;
        let said = g.out(&["rev-parse", "HEAD", up])?;
        let (from, with) = said.split_once('\n').context("git rev-parse")?;
        // nothing of our own: then what comes of it is simply theirs
        let only_theirs = g.yes(&["merge-base", "--is-ancestor", from, with])?;
        let (made, undecided) = if only_theirs {
            (with.to_string(), BTreeMap::new())
        } else {
            ensure!(g.yes(&["merge-base", from, with])?, "{0}: what the forge has is another history, with another beginning, and nothing was joined. If both are to stay: `cflk git {0} merge --allow-unrelated-histories {up}`, and save again", self.place);
            self.joined(&g, up)?
        };
        let mut all = self.changes(&g, from, &made)?;
        for i in outer.within(self)? {
            // it would lie there for everybody who has only the key of this folder
            let i = &i.place[self.place.len() + 1..];
            let over = |c: &Change| {
                let n = c.name.to_string_lossy();
                c.new.is_some() && (n == i || beneath(&n, i))
            };
            ensure!(!all.iter().any(over), "{}: somebody has put {i} into it again, which is locked by itself; that was not taken over, it has to be taken out there first", self.place);
        }
        if !self.way_is_free(&g, &mut all, &undecided)? {
            return Ok(false);
        }

        let message = format!("Merge remote-tracking branch '{up}'");
        let all_decided = undecided.is_empty();
        let tip = match all_decided {
            _ if only_theirs => Some(with.to_string()),
            true => Some(commit_of_both(&g, &made, [from, with], &message)?),
            false => None,
        };
        let steps = self.write_beside(&g, &made, &all);
        if steps.is_err() {
            let _ = self.beside(); // perhaps the disk is full
        }
        let j = Journal {
            steps: steps?,
            joins: Some(Joins::new(with, &all, undecided)),
        };
        // Notes will lie in the place of big files. Killed before `fill` has replaced them, nobody would know otherwise that the files are missing.
        self.change(|m| m.notes = true)?;
        self.begin(&j)?;
        let done = (|| {
            for s in &j.steps {
                ensure!(self.exchange(s)?, "{}: {} was written in this very moment, and nothing was joined; the same command again", self.place, shown(&s.name));
            }
            between();
            j.joins.iter().try_for_each(|new| new.note(&g))?;
            between();
            // The files and git's list are on the disk before the branch says so. The other way round, everything that is still the old one after a power cut would
            // look like somebody's change, and marks would be sent without anybody having decided.
            self.on_disk()?;
            if let Some(tip) = &tip {
                let wait = "core.fsync=reference"; // or it may be an empty file after a power cut
                g.out(&[
                    "-c",
                    wait,
                    "update-ref",
                    "-m",
                    "cflk: joined",
                    "HEAD",
                    tip,
                    from,
                ])?;
            } else {
                git::write_whole(&g.dir.join("MERGE_MSG"), format!("{message}\n").as_bytes())?;
                between();
                git::write_whole(&g.dir.join("MERGE_HEAD"), format!("{with}\n").as_bytes())?;
            }
            anyhow::Ok(())
        })();
        if done.is_err() {
            self.recover()?;
        }
        done?;
        self.end(&j)?;
        self.fill(keys, None)?;
        Ok(all_decided)
    }

    /// What git makes of two histories: a tree with all files, and those that somebody has to decide on, with each of their versions.
    fn joined(&self, g: &Repo, up: &str) -> Result<(String, BTreeMap<OsString, Lines>)> {
        // By the name of the other side, because git writes that beside the marks. And not by git's usual way to compare lines, "histogram": when every other line of
        // an export is new, or its lines come in another order, the time that takes grows with the square of their number, 36 s for 100,000 lines and minutes for
        // 300,000. This way takes 0.2 s and 1 s, and 7 s for the longest text that is kept as one.
        let ask = |g: &Repo, how: &[&str]| {
            let lines = [
                "merge-tree",
                "--write-tree",
                "-X",
                "diff-algorithm=patience",
            ];
            g.cmd([&lines, how, &["HEAD", up]].concat()).output()
        };
        let mut o = ask(g, &["--no-messages", "-z"])?;
        // Has somebody made a rule for big files since both began? Then a small film is a note on that side and a text on the other one or before, and git takes it for
        // changed. So once more, by all the rules together, and git compares what the files hold.
        let began = g.out(&["merge-base", "HEAD", up])?;
        let rules = ["HEAD", up, &began].map(|at| format!("{at}:.gitattributes\n"));
        let ask_rules = ["cat-file", "--batch-check=%(objectname)"];
        let rules = g.out_in(&ask_rules, rules.concat().as_bytes())?;
        let rules: BTreeSet<Option<&str>> = rules
            .lines()
            .map(|l| Some(l).filter(|l| !l.ends_with(" missing")))
            .collect();
        let new_rules = rules.len() > 1;
        if new_rules && matches!(o.status.code(), Some(0 | 1)) {
            let first = names(&o.stdout).into_iter().next();
            let first = first.context("git merge-tree")?;
            // what was a text goes to where git-lfs keeps its copies then, so git-lfs has to do it; and it need not fetch any film for that
            let mut with = self.for_people()?;
            with.set.push("merge.renormalize=true");
            with.env.push(("GIT_LFS_SKIP_SMUDGE".into(), "1".into()));
            with.env.push(("GIT_ATTR_SOURCE".into(), first.into()));
            o = ask(&with, &["--no-messages", "-z"])?;
        }
        // 1: not everything goes together by itself
        ensure!(
            matches!(o.status.code(), Some(0 | 1)),
            "git merge-tree: {}",
            String::from_utf8_lossy(&o.stderr).trim()
        );
        let mut all = names(&o.stdout).into_iter();
        let tree = all.next().context("git merge-tree")?;
        let undecided = by_name(all.collect())?;
        if undecided.is_empty() && !o.status.success() {
            // There is no file with two versions. Only git was not sure where some of them belong: one side has given one folder two new names, and the other has
            // put a file into the old one. Everything is there, so that is said and not asked.
            let mut in_english = g.clone(); // or "CONFLICT" is another word
            in_english.env.push(("LC_ALL".into(), "C".into()));
            let said = ask(&in_english, &["--messages"])?.stdout;
            let said = String::from_utf8_lossy(&said);
            for l in said.lines().filter(|l| l.starts_with("CONFLICT")) {
                eprintln!("cflk: {}: please have a look: {}", self.place, shown(l));
            }
        }
        let mut tree = tree.to_string_lossy().to_string();
        if new_rules {
            tree = self.by_new_rules(g, tree, &undecided)?;
        }
        Ok((tree, undecided))
    }

    /// The same files, all of them as the rules for big files want them that hold from now on. What only one side has written, git takes as it is; and when that
    /// side did not know a rule yet, every git would say from now on that the file has been changed.
    fn by_new_rules(
        &self,
        g: &Repo,
        tree: String,
        undecided: &BTreeMap<OsString, Lines>,
    ) -> Result<String> {
        let all = names(&g.bytes(&["ls-tree", "-r", "-z", &tree], None)?);
        // "<kind> blob <object>\t<name>"; not the links
        let mut files = Vec::new();
        for l in &all {
            let l = l.as_bytes();
            let at = l.iter().position(|b| *b == b'\t');
            let (what, name) = l.split_at(at.context("git ls-tree says something unknown")?);
            let what = std::str::from_utf8(what)?;
            let (kind, id) = what.split_once(" blob ").unwrap_or_default();
            if kind.starts_with("100") && !undecided.contains_key(os(&name[1..])) {
                files.push((kind, id, os(&name[1..])));
            }
        }
        let ask = ["check-attr", "-z", "--stdin", "--source", &tree, "filter"];
        let asked: Vec<&OsStr> = files.iter().map(|(.., name)| *name).collect();
        let known = names(&g.bytes(&ask, Some(&list(&asked)))?); // name, "filter", value, name, …
        let ids: Vec<&str> = files.iter().map(|(_, id, _)| *id).collect();
        let notes = lfs::among(g, &ids)?;
        let (mut texts, mut alone) = (Vec::new(), String::new());
        for (f, k) in files.iter().zip(known.chunks(3)) {
            match (k[2] == "lfs", notes.contains_key(f.1)) {
                (true, false) => texts.push(f),
                // one side has made a note of it by a new rule, and the other has given it a name for which that does not hold
                (false, true) => alone += &Rule::Name(f.2.into()).line(),
                _ => {}
            }
        }
        let ids: Vec<&str> = texts.iter().map(|(_, id, _)| *id).collect();
        let new = lfs::into_notes(self, g, &ids)?;
        let texts = texts.into_iter().filter_map(|f| Some((f, new.get(f.1)?)));
        let mut lines: Vec<u8> = texts
            .flat_map(|((kind, _, name), note)| {
                let what = format!("{kind} {note} 0\t");
                [what.as_bytes(), name.as_bytes(), b"\0"].concat()
            })
            .collect();
        let rules = files.iter().find(|(.., name)| *name == ".gitattributes");
        if let (false, Some((kind, id, _))) = (alone.is_empty(), rules) {
            let mut text = g.bytes(&["cat-file", "blob", id], None)?;
            if !text.ends_with(b"\n") {
                text.push(b'\n');
            }
            text.extend(alone.as_bytes());
            let new = g.out_in(&["hash-object", "-w", "--stdin"], &text)?;
            lines.extend(format!("{kind} {new} 0\t.gitattributes\0").bytes());
        }
        if lines.is_empty() {
            return Ok(tree);
        }
        let other = with_own_list(g)?;
        other.out(&["read-tree", &tree])?;
        other.feed(&["update-index", "-z", "--index-info"], &lines)?;
        let tree = other.out(&["write-tree"])?;
        away(&own_list(g))?;
        Ok(tree)
    }

    /// What is not the same in these two versions.
    fn changes(&self, g: &Repo, from: &str, made: &str) -> Result<Vec<Change>> {
        let ask = ["diff-tree", "-r", "-z", "--raw", "--no-renames", from, made];
        let said = names(&g.bytes(&ask, None)?);
        let mut all = Vec::new();
        for pair in said.chunks(2) {
            // ":<kind before> <kind> <object before> <object> <what>", and the name
            let what = pair[0].to_string_lossy();
            let what: Vec<&str> = what.trim_start_matches(':').split(' ').collect();
            let (&[a, b, x, y, _], Some(name)) = (&what[..], pair.get(1)) else {
                bail!("git diff-tree says something unknown");
            };
            let version = |kind: &str, object: &str| {
                (kind != "000000").then(|| Version {
                    kind: kind.into(),
                    object: object.into(),
                })
            };
            all.push(Change {
                name: name.clone(),
                old: version(a, x),
                new: version(b, y),
                here: self.lies_here(name)?,
                done: false,
                noted: false,
            });
        }
        Ok(all)
    }

    /// Whether all of these may be written. False: somebody's unsaved work lies there. An error: something lies there that `cflk save` would leave out too.
    fn way_is_free(
        &self,
        g: &Repo,
        all: &mut [Change],
        undecided: &BTreeMap<OsString, Lines>,
    ) -> Result<bool> {
        // after `lies_here`: what is written from now on is noticed when the files change places
        let look = self.look()?;
        // two versions that somebody is joining with git's own means are his to finish
        if !look.undecided.is_empty() || lies(&g.dir.join("MERGE_HEAD"))? {
            return Ok(false);
        }
        // git's list will have several versions of these, and then what somebody has noted there would be gone
        let staged = look.staged.iter().map(|(name, ..)| name);
        let mut touched = staged.chain(&look.written).chain(&look.missing);
        if touched.any(|n| undecided.contains_key(n)) {
            return Ok(false);
        }
        // what somebody has noted for the next commit has to be one of the two versions
        let staged = look.staged.iter();
        let staged: BTreeMap<&OsString, _> = staged.map(|(n, kind, id)| (n, (kind, id))).collect();
        for c in all.iter_mut() {
            let Some((kind, object)) = staged.get(&c.name) else {
                continue;
            };
            c.noted = listed(kind, object, &c.new);
            if !c.noted && !listed(kind, object, &c.old) {
                return Ok(false);
            }
            // Taken out of git's list, and the other side has deleted it: what lies here under that name is only this computer's from now on, and git does not even
            // name it when an ignore list does. It stays.
            c.done = c.noted && c.new.is_none();
        }

        let written: BTreeSet<&OsString> = look.written.iter().collect();
        let in_the_way = |n: &OsStr| -> Result<bool> {
            if written.contains(&n.to_os_string()) {
                return Ok(false);
            }
            bail!("{}: somebody has saved {}, and here lies something of that name that only this computer has: an ignore list names it, or git was told not to look at it. Nothing was joined; move it away, then the same command again", self.place, shown(n))
        };

        // What git takes for changed, or does not know, may still be one of the two versions: the new one when somebody has put the same file here, and the old
        // one when a new rule for big files counts for it. And of some git says nothing, whatever is in them (`git update-index --skip-worktree`).
        let modes = modes(g)?;
        let said = names(&g.bytes(&["ls-files", "-v", "-z"], None)?); // "H <name>", and another letter when there is something special about it
        let special = said.iter().map(|l| l.as_bytes().split_at(2));
        let special = special.filter(|(what, _)| *what != b"H ");
        let special: BTreeSet<&OsStr> = special.map(|(_, name)| os(name)).collect();
        let doubtful = |c: &&mut Change| {
            let sure = c.old.is_some()
                && !written.contains(&c.name)
                && !special.contains(c.name.as_os_str());
            !c.done && c.here.is_some() && !sure
        };
        let mut doubtful: Vec<&mut Change> = all.iter_mut().filter(doubtful).collect();
        for some in doubtful.chunks_mut(200) {
            let ask: Vec<&OsStr> = some.iter().map(|c| c.name.as_os_str()).collect();
            let said = called(g, &ask)?;
            for (c, called) in some.iter_mut().zip(said) {
                let is = |v: &Option<Version>| {
                    let v = v.as_ref();
                    v.is_some_and(|v| v.lies(c.here, &called, modes))
                };
                let (old, new) = (is(&c.old), is(&c.new));
                c.done = new;
                if !old && !new {
                    return in_the_way(&c.name);
                }
            }
        }

        // A file in the place of a folder, or the other way round, or a link that leads elsewhere. That can only be where nothing lies yet.
        let new: BTreeSet<&OsStr> = all
            .iter()
            .filter(|c| c.new.is_some() && c.here.is_none())
            .map(|c| c.name.as_os_str())
            .collect();
        if self.file || new.is_empty() {
            return Ok(true); // the versions of a single file hold nothing but that one
        }
        let mine = names(&g.bytes(&["ls-files", "--others", "-z"], None)?);
        // what is locked in it by itself lies there as `name/`, and was looked at before
        let mine = mine.iter().filter(|n| !n.as_bytes().ends_with(b"/"));
        let mine: BTreeSet<&OsStr> = mine.map(|n| n.as_os_str()).collect();
        let over = mine.iter().find(|n| way_to(n).any(|w| new.contains(w)));
        let under = || {
            let mut ways = new.iter().flat_map(|n| way_to(n));
            ways.find(|w| mine.contains(w))
        };
        match over.copied().or_else(under) {
            Some(n) => in_the_way(n),
            None => Ok(true),
        }
    }

    /// Writes the new files beside their place, each whole and with its own way in the folder, and gives what is to be done with them.
    fn write_beside(&self, g: &Repo, made: &str, all: &[Change]) -> Result<Vec<Step>> {
        let new = self.beside()?.join("new");
        std::fs::create_dir_all(&new)?;
        let mut lines = Vec::new();
        for c in all.iter().filter(|c| !c.done) {
            if let Some(v) = &c.new {
                let what = format!("{} {} 0\t", v.kind, v.object);
                lines.extend([what.as_bytes(), c.name.as_bytes(), b"\0"].concat());
            }
        }
        if !lines.is_empty() {
            // with a list of its own, that holds only these; and by the rules for line ends that come with them
            let mut other = with_own_list(g)?;
            other.env.push(("GIT_ATTR_SOURCE".into(), made.into()));
            // git refuses names here that lead out of the folder, or into `.git`
            other.feed(&["update-index", "-z", "--index-info"], &lines)?;
            let to = format!("--prefix=.cflk-new-{}/new/", self.id);
            other.out(&["checkout-index", "-q", "-a", &to])?;
            away(&own_list(g))?;
        }
        // first what goes and then what comes: where a file was, a folder may come
        let moves = |c: &&Change| !c.done && (c.here.is_some() || c.new.is_some());
        let (come, go): (Vec<_>, Vec<_>) = all.iter().filter(moves).partition(|c| c.new.is_some());
        let all = go.into_iter().chain(come).enumerate();
        all.map(|(k, c)| {
            let made = c.new.is_some().then(|| new.join(&c.name));
            self.step(k, &c.name, c.here, made.as_deref())
        })
        .collect()
    }
}

fn own_list(g: &Repo) -> PathBuf {
    g.dir.join("cflk-index")
}

/// The same repository with an empty list of files, for work on the side. Nobody else uses that one, so what lies there, also a lock, is left from a death.
fn with_own_list(g: &Repo) -> Result<Repo> {
    for left in ["cflk-index", "cflk-index.lock", "cflk-index~pid.lock"] {
        away(&g.dir.join(left))?;
    }
    let mut other = g.clone();
    other.env.push(("GIT_INDEX_FILE".into(), own_list(g)));
    Ok(other)
}

/// A commit of exactly these files, after both sides. Not `git commit` when they are in their place: that takes whatever git's list says by then, also what
/// somebody has just noted there. Its hooks are not asked: nothing in it is new, and what another one has saved cannot be refused here any more.
fn commit_of_both(g: &Repo, made: &str, sides: [&str; 2], message: &str) -> Result<String> {
    let [a, b] = sides;
    let mut ask = vec!["commit-tree", "-p", a, "-p", b, "-m", message];
    // the one setting for commits that this command leaves to whoever calls it
    let sign = g.out(&["config", "--type=bool", "--get", "commit.gpgsign"]);
    if sign.is_ok_and(|v| v == "true") {
        ask.push("-S");
    }
    ask.push(made);
    g.out(&ask)
}

/// What git would call the content of these files, by both of its names: as it would be saved, by the rules for line ends and big files, and byte for byte.
fn called(g: &Repo, files: &[&OsStr]) -> Result<Vec<[String; 2]>> {
    let tree = g.tree.as_ref().context("no folder")?;
    let mut out = vec![[String::new(), String::new()]; files.len()];
    let mut plain = Vec::new();
    for (k, n) in files.iter().enumerate() {
        let to = std::fs::read_link(tree.join(n));
        match to {
            // of a link the way itself is saved
            Ok(to) => {
                let id = g.out_in(&["hash-object", "--stdin"], to.as_os_str().as_bytes())?;
                out[k] = [id.clone(), id];
            }
            Err(_) => plain.push(k),
        }
    }
    for (which, how) in [
        &["hash-object", "--"][..],
        &["hash-object", "--no-filters", "--"],
    ]
    .into_iter()
    .enumerate()
    {
        if plain.is_empty() {
            break;
        }
        let ask = plain.iter().map(|k| files[*k]);
        let ask: Vec<&OsStr> = how.iter().map(OsStr::new).chain(ask).collect();
        let o = g.cmd(ask).output()?;
        let said = String::from_utf8_lossy(&o.stdout);
        let ids: Vec<&str> = said.lines().collect();
        ensure!(
            o.status.success() && ids.len() == plain.len(),
            "git hash-object: {}",
            String::from_utf8_lossy(&o.stderr).trim()
        );
        for (k, id) in plain.iter().zip(ids) {
            out[*k][which] = id.into();
        }
    }
    Ok(out)
}

/// The folders on the way to a file, and the file: `a`, `a/b`, `a/b/c`.
fn way_to(name: &OsStr) -> impl Iterator<Item = &OsStr> {
    let all = name.as_bytes();
    let ends = (0..all.len()).filter(|i| all[*i] == b'/');
    ends.chain([all.len()]).map(|i| os(&all[..i]))
}
