//! Older versions. A folder that is locked today stood openly in the history of the repository until then, and whoever may read that history reads all of it there.
//! `cflk lock --older` takes what the history holds of the folder into the folder's own, locked one, and gives the repository a history in which it never was.
//!
//! Both histories come out of one way through the old commits, the ones before first. A commit is copied as it is, byte for byte; only the folder it names, the commits
//! before it and a signature are not. One that keeps both keeps its number too, and so does everything from before the folder first appeared. From the same old commits
//! the same new ones come every time: that is why a run that was killed can simply be made again.
//!
//! The order is what makes it safe. First all of it lies beside the old history, and no branch knows of it. Then the older versions have to be at the forge, locked. Then the
//! old branches get a second name (`refs/cflk/before/…`), and only after that they move, in one step of git. No file and no list of files is touched in that, because
//! `cflk lock` has taken the place out of them already. And nothing of it goes to the forge by itself: that push takes something away from everybody who has a clone,
//! so it is for the person to say when.

use crate::{
    ending::still_locked,
    git::{self, Repo},
    keys::KeyServer,
    lfs::{self, hex},
    outer::Outer,
    pack::{Kind, Pack, Reader, Sum},
    place::between,
    store::{check_place, Older, Scratch},
    sync::{Again, Want, FETCH_FIRST},
    unit::{beneath, shown, split, Unit},
};
use anyhow::{bail, ensure, Context, Result};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::Path,
    process::Stdio,
};

/// The commits by which the old history of a folder is known again (`store::Older`), as far as they are here.
pub struct Old {
    first: BTreeSet<String>,
    instead: BTreeSet<String>,
    /// Where it stood openly. None once it is an ordinary folder again: then something lies at that place that everybody may see.
    places: BTreeSet<String>,
}

impl Old {
    pub fn of(g: &Repo, u: &Unit) -> Result<Old> {
        let memo = u.memo()?;
        let older = memo.older.unwrap_or(memo.head.older);
        Old::here(g, older, memo.head.ended)
    }

    /// `ended`: it is an ordinary folder again.
    pub fn here(g: &Repo, older: Older, ended: bool) -> Result<Old> {
        // what git has cleared away by now, nothing here can hold any more
        let all = older.first.iter().chain(&older.instead);
        let there = g.objects(&all.map(String::as_str).collect())?;
        let there = |ids: BTreeSet<String>| {
            let ids = ids.into_iter();
            ids.filter(|id| there.contains_key(id)).collect()
        };
        Ok(Old {
            first: there(older.first),
            instead: there(older.instead),
            places: older.places.into_iter().filter(|_| !ended).collect(),
        })
    }

    /// Of what came in its place only these count from now on.
    pub fn only(&mut self, clean: &BTreeSet<String>) {
        self.instead.retain(|id| clean.contains(id));
    }

    /// What came in its place at the forge, as "^<commit>": to be left out.
    fn clean(&self) -> String {
        self.instead.iter().map(|id| format!("^{id}\n")).collect()
    }

    /// What came in the place of the old history of these folders, of all in a repository, as far as it brings none of them back. `has`: what the other side has, as "^<commit>".
    ///
    /// It may hold one of them openly all the same. When a second folder goes out later, the head of the first does not say so at the forge before somebody saves that one again. And two
    /// people can take something out at the same time, two folders or two names of the same one: each of them starts from the old history, and neither knows what the other one has
    /// taken out. Such a commit is as old as any other, and does not count here.
    pub fn all_clean(g: &Repo, all: &[&Old], has: &str) -> Result<BTreeSet<String>> {
        let mut clean: BTreeSet<&String> = all.iter().flat_map(|o| &o.instead).collect();
        let places = all.iter().flat_map(|o| &o.places).map(String::as_str);
        let places = places.collect();
        // By the numbers of the first commits that held a folder. And by what lay at its places, but for `open`: after something else was taken out before them these commits got other
        // numbers, and nobody has written those down.
        let brings = |ids: &BTreeSet<&String>, open: &BTreeSet<String>| -> Result<bool> {
            let ask: String = ids.iter().map(|id| format!("{id}\n")).collect();
            let ask = ask + has;
            let new = g.out_in(&["rev-list", "--stdin"], ask.as_bytes())?;
            let old = |id| all.iter().any(|o| o.first.contains(id));
            Ok(new.lines().any(old) || !ever_there(g, &ask, &places)?.is_subset(open))
        };
        // one question for all of them; which one it is only when there is one
        if !clean.is_empty() && brings(&clean, &BTreeSet::new())? {
            // What still stands openly in the history that the other side has is not brought back. Everybody goes on with that, also whoever has just taken something else out of it. But
            // only what stands there: of a folder that may be one old version, in a branch that somebody has left behind.
            let open = ever_there(g, &has.replace('^', ""), &places)?;
            for id in clean.clone() {
                if brings(&[id].into(), &open)? {
                    clean.remove(id);
                }
            }
        }
        Ok(clean.into_iter().cloned().collect())
    }

    /// Whether one of these commits has the old history before it. It looks only at what is new since that was taken out, so that this costs nothing in a repository
    /// with a hundred thousand commits.
    pub fn is_in<'a>(&self, g: &Repo, tips: impl IntoIterator<Item = &'a String>) -> Result<bool> {
        let tips: String = tips.into_iter().map(|id| format!("{id}\n")).collect();
        if self.first.is_empty() || tips.is_empty() {
            return Ok(false);
        }
        let all = g.out_in(&["rev-list", "--stdin"], (tips + &self.clean()).as_bytes())?;
        Ok(all.lines().any(|l| self.first.contains(l)))
    }

    /// Whether something goes to a branch at the forge that this one does not have yet: of the old history, or of the new one. `has`: what is there already, as "^<commit>".
    pub fn goes_to(&self, g: &Repo, id: &str, has: &str) -> Result<bool> {
        let all = g.out_in(&["rev-list", "--stdin"], format!("{id}\n{has}").as_bytes())?;
        Ok(all
            .lines()
            .any(|l| self.first.contains(l) || self.instead.contains(l)))
    }
}

/// The content of every file that ever lay at one of these places, by its number: in these commits or before them (one in each line; "^<commit>": not that one, and nothing before it).
fn ever_there(g: &Repo, commits: &str, places: &BTreeSet<&str>) -> Result<BTreeSet<String>> {
    if places.is_empty() {
        return Ok(BTreeSet::new());
    }
    let at = |how: &[&'static str]| -> Vec<&str> { how.iter().chain(places).copied().collect() };
    // all of the history: where it came and went on a branch of its own, git would follow only the other side of that
    let ask = at(&["rev-list", "--full-history", "--stdin", "--"]);
    let commits = g.out_in(&ask, commits.as_bytes())?;
    if commits.is_empty() {
        return Ok(BTreeSet::new());
    }
    // What each of them has brought there. Not `rev-list --objects`: that names each content once, and where a whole folder was moved one level down, only at its old place.
    let ask = at(&[
        "diff-tree",
        "--stdin",
        "--root",
        "-r",
        "-m",
        "--no-commit-id",
        "--no-renames",
        "--diff-filter=d",
        "--",
    ]);
    let all = g.out_in(&ask, format!("{commits}\n").as_bytes())?;
    // ":<kind before> <kind> <content before> <content> <what>", and the name
    let new = all.lines().filter_map(|l| l.split(' ').nth(3));
    Ok(new.map(String::from).collect())
}

/// What `cflk lock --older` is to do.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum How {
    /// Only say what it would do.
    Show,
    Do,
    /// The branches here as they were before.
    Back,
    /// Let go of what is kept for going back.
    Clear,
}

/// The old commits, the ones before first; everything about them by their number in here.
#[derive(Default)]
struct History {
    ids: Vec<String>,
    days: Vec<String>,
    before: Vec<Vec<usize>>,
    depth: Vec<usize>,
    /// Which of `states` it is. Many commits have the same one.
    state: Vec<usize>,
    states: Vec<State>,
}

/// One state of the whole repository.
#[derive(Default)]
struct State {
    tree: String,
    /// The same without the place.
    without: String,
    /// What lies at the place: its kind and its number, as git writes them down (`40000 <number>`). Empty: nothing.
    held: String,
}

impl History {
    fn read(g: &Repo, tips: &BTreeSet<&str>) -> Result<History> {
        let ask: String = tips.iter().map(|t| format!("{t}\n")).collect();
        let how = [
            "rev-list",
            "--topo-order",
            "--reverse",
            "--no-commit-header",
            "--format=%H %T %as %P",
            "--stdin",
        ];
        let said = g.out_in(&how, ask.as_bytes())?;
        let (mut h, mut known, mut trees) = (
            History::default(),
            HashMap::new(),
            HashMap::<&str, usize>::new(),
        );
        for l in said.lines() {
            let mut w = l.split(' ');
            let (Some(id), Some(tree), Some(day)) = (w.next(), w.next(), w.next()) else {
                bail!("git rev-list: {l}");
            };
            let before = w.filter(|p| !p.is_empty()).map(|p| known.get(p).copied());
            let before: Option<Vec<usize>> = before.collect();
            let before = before.with_context(|| format!("something before {id} is missing"))?;
            h.depth.push(depth(&before, &h.depth));
            h.before.push(before);
            let new = h.states.len();
            h.state.push(*trees.entry(tree).or_insert(new));
            if h.state.last() == Some(&new) {
                h.states.push(State {
                    tree: tree.into(),
                    ..State::default()
                });
            }
            known.insert(id, h.ids.len());
            h.ids.push(id.into());
            h.days.push(day.into());
        }
        Ok(h)
    }

    fn of(&self, commit: usize) -> &State {
        &self.states[self.state[commit]]
    }

    /// Looks into every state: what lies at the place, and what is the whole thing without it. `to`: the folders that are new because of that are written there.
    fn cut(&mut self, g: &Repo, place: &str, sum: &Sum, to: Option<&mut Pack>) -> Result<()> {
        let mut c = Cut {
            way: place.split('/').map(str::as_bytes).collect(),
            nothing: hex(&sum.name(Kind::Tree, b"")),
            deeper: Reader::new(g)?,
            known: HashMap::new(),
            sum: sum.clone(),
            to,
        };
        let ids: Vec<String> = self.states.iter().map(|s| s.tree.clone()).collect();
        let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
        let (mut all, mut text) = (self.states.iter_mut(), Vec::new());
        g.each(&ids, |id, from| {
            text.clear();
            from.read_to_end(&mut text)?;
            let s = all
                .next()
                .context("git has given more than it was asked for")?;
            (s.without, s.held) = c.cut(id, &text, 0)?;
            Ok(())
        })
    }
}

/// One more than the deepest of those before it.
fn depth(before: &[usize], all: &[usize]) -> usize {
    before.iter().map(|p| all[*p] + 1).max().unwrap_or(0)
}

/// Cuts one place out of folders as git writes them down.
struct Cut<'a> {
    /// The names on the way there.
    way: Vec<&'a [u8]>,
    /// The number of an empty folder.
    nothing: String,
    deeper: Reader,
    /// What came of the folders on the way, by how deep they lie and their number. Below the top they seldom change.
    known: HashMap<(usize, String), (String, String)>,
    sum: Sum,
    to: Option<&'a mut Pack>,
}

impl Cut<'_> {
    /// The number of this folder without the place, and what lies there.
    fn cut(&mut self, id: &str, text: &[u8], level: usize) -> Result<(String, String)> {
        let whole = || Ok((id.to_string(), String::new()));
        let Some(e) = Entry::find(text, self.way[level], self.sum.bytes()) else {
            return whole();
        };
        let (front, end, held) = (&text[..e.start], &text[e.end..], e.held(text));
        let mut held = (held, None);
        if level + 1 < self.way.len() {
            let Some(child) = held.0.strip_prefix("40000 ") else {
                return whole(); // a file or a link lies on the way, so nothing can lie behind it
            };
            let key = (level, child.to_string());
            if !self.known.contains_key(&key) {
                let (_, text) = self.deeper.get(child)?;
                let done = self.cut(child, &text, level + 1)?;
                self.known.insert(key.clone(), done);
            }
            let (without, there) = &self.known[&key];
            if there.is_empty() {
                return whole();
            }
            // git knows no empty folders: the one around it goes too
            let rest = (*without != self.nothing).then(|| without.clone());
            held = (there.clone(), rest);
        }
        let (held, rest) = held;
        let mut new = front.to_vec();
        if let Some(rest) = rest {
            new.extend(&text[e.start..e.id]);
            new.extend(bytes(&rest)?);
        }
        new.extend(end);
        let without = match &mut self.to {
            Some(to) => to.put_tree(&new, level)?,
            None => hex(&self.sum.name(Kind::Tree, &new)),
        };
        Ok((without, held))
    }
}

/// Where a line begins in a folder as git writes it down (`<kind> <name>`, a zero byte, and the number as bytes), where its number does, and where it ends.
struct Entry {
    start: usize,
    id: usize,
    end: usize,
}

impl Entry {
    fn find(text: &[u8], name: &[u8], bytes: usize) -> Option<Entry> {
        let mut start = 0;
        while start < text.len() {
            let id = start + text[start..].iter().position(|b| *b == 0)? + 1;
            let end = id + bytes;
            let line = &text[start..id - 1];
            let from = line.iter().position(|b| *b == b' ')? + 1;
            if &line[from..] == name {
                return (end <= text.len()).then_some(Entry { start, id, end });
            }
            start = end;
        }
        None
    }

    fn held(&self, text: &[u8]) -> String {
        let kind = text[self.start..].split(|b| *b == b' ').next();
        let kind = String::from_utf8_lossy(kind.unwrap_or_default());
        format!("{kind} {}", hex(&text[self.id..self.end]))
    }
}

/// A number as git writes it into a folder.
fn bytes(id: &str) -> Result<Vec<u8>> {
    let two = |k| u8::from_str_radix(id.get(k..k + 2).unwrap_or_default(), 16);
    let all: std::result::Result<_, _> = (0..id.len()).step_by(2).map(two).collect();
    all.with_context(|| format!("{id} is no number of git"))
}

/// What is left of a history when only one thing counts in it.
struct Left {
    /// The commit that stands for each from now on: itself, when it stays; or one before it; or none.
    by: Vec<Option<usize>>,
    /// The ones before each that stays.
    before: Vec<Vec<usize>>,
    depth: Vec<usize>,
}

impl Left {
    /// A commit goes when it changes nothing of what counts, unless it joins two lines that are both still there. `what`: what counts in each, `nothing`: before the
    /// first one. `stays`: whether it stays all the same; it is also told whether nothing at all would be left there.
    fn new<'a>(
        h: &History,
        what: impl Fn(usize) -> &'a str,
        nothing: &'a str,
        stays: impl Fn(usize, bool) -> bool,
    ) -> Left {
        let mut l = Left {
            by: Vec::with_capacity(h.ids.len()),
            before: Vec::with_capacity(h.ids.len()),
            depth: Vec::with_capacity(h.ids.len()),
        };
        for (i, old) in h.before.iter().enumerate() {
            let now = l.lines(h, old);
            let one = now.first().copied();
            let same = what(i) == one.map_or(nothing, &what);
            let goes = now.len() < 2 && same && !stays(i, one.is_none());
            l.by.push(if goes { one } else { Some(i) });
            l.depth.push(depth(&now, &l.depth));
            l.before.push(now);
        }
        l
    }

    /// What stands before a commit now.
    fn lines(&self, h: &History, old: &[usize]) -> Vec<usize> {
        if old.iter().all(|p| self.by[*p] == Some(*p)) {
            return old.to_vec();
        }
        let mut all: Vec<(usize, usize)> = Vec::new();
        for p in old {
            if let Some(q) = self.by[*p] {
                if all.iter().all(|(_, r)| *r != q) {
                    all.push((*p, q));
                }
            }
        }
        // One side of a merge may have held nothing else, and what is left of it now lies before the other side: then there is only one side. Where it was so from the
        // beginning (`git merge --no-ff`) somebody wanted it so.
        let behind = |(p, q): &(usize, usize), (a, b): &(usize, usize)| {
            q != b
                && leads(*b, *q, &self.before, &self.depth)
                && !leads(*a, *p, &h.before, &h.depth)
        };
        let stays = |s: &&(usize, usize)| !all.iter().any(|o| behind(s, o));
        all.iter().filter(stays).map(|(_, q)| *q).collect()
    }

    fn is_left(&self, i: usize) -> bool {
        self.by[i] == Some(i)
    }
}

/// Whether a way leads back from one commit to the other. What lies deeper than that one is not looked at.
fn leads(from: usize, to: usize, before: &[Vec<usize>], depth: &[usize]) -> bool {
    let (mut seen, mut open) = (HashSet::new(), vec![from]);
    while let Some(i) = open.pop() {
        if i == to {
            return true;
        }
        let next = before[i].iter().filter(|p| depth[**p] >= depth[to]);
        open.extend(next.filter(|p| seen.insert(**p)));
    }
    false
}

/// A branch or a tag, here or at the forge.
struct Tip {
    /// `heads/main`, `tags/v1`; one that only the forge has begins with `forge/`.
    name: String,
    /// What it points to, and the commit that this leads to.
    id: String,
    commit: String,
}

impl Tip {
    /// How it is called here.
    fn own(&self) -> Option<String> {
        own(&self.name)
    }
}

const FORGE: &str = "forge/";

fn own(name: &str) -> Option<String> {
    (!name.starts_with(FORGE)).then(|| format!("refs/{name}"))
}

/// How it is called at the forge.
fn there(name: &str) -> String {
    format!("refs/{}", name.strip_prefix(FORGE).unwrap_or(name))
}

/// For people: `main`, `the tag v1`, `draft at the forge`.
fn called(name: &str) -> String {
    let all = name.strip_prefix(FORGE).unwrap_or(name);
    let mut out = match all.strip_prefix("tags/") {
        Some(tag) => format!("the tag {tag}"),
        None => all.trim_start_matches("heads/").to_string(),
    };
    if name.starts_with(FORGE) {
        out += " at the forge";
    }
    out
}

/// What is kept for going back: where the branches stood, and where they stand since. By their names, see `Tip`.
#[derive(Default)]
struct Kept {
    before: BTreeMap<String, String>,
    after: BTreeMap<String, String>,
}

/// Everything that comes of a history, ready to be written or only counted.
struct Plan {
    h: History,
    outer: Left,
    /// Those that are still exactly what they were.
    same: Vec<bool>,
    inner: Left,
    /// The last older versions, no other one comes after them; the one of the branch that lies open is the first.
    ends: Vec<usize>,
    /// Which of the branches and tags get another commit.
    moved: Vec<usize>,
    /// The big files of the older versions: size and a name.
    big: BTreeMap<String, (u64, String)>,
    /// What of them has to be copied: "<number> <name>" of files and folders.
    objects: Vec<String>,
    refs: Refs,
}

/// What may lead to older versions.
struct Refs {
    /// The branches and tags here, and those that only the forge has. The branch that lies open is the first.
    tips: Vec<Tip>,
    /// The commits that the forge has: a branch may stand further back there.
    there: Vec<String>,
    /// Tags of something that is no commit.
    odd: Vec<String>,
}

impl Outer {
    /// `cflk lock --older`. `was`: the name it had at that time, if it had another one.
    pub fn lock_older(
        &self,
        keys: impl Fn() -> Result<Box<dyn KeyServer>>,
        path: &Path,
        was: Option<&Path>,
        how: How,
    ) -> Result<()> {
        let place = self.place_of(path)?;
        ensure!(
            !place.is_empty(),
            "the top of a repository cannot be locked, only something in it"
        );
        check_place(&place)?;
        let find = |all: Vec<Unit>| all.into_iter().find(|u| u.place == place);
        let mut unit = find(self.units()?);
        let _one = match how {
            How::Show => None,
            _ => Some(self.opening()?),
        };
        if let How::Back | How::Clear = how {
            if unit.is_none() {
                // also of one that was unlocked since then
                for u in self.ended()? {
                    if u.place == place && !self.kept(&u.id)?.before.is_empty() {
                        unit = Some(u);
                    }
                }
            }
            let u = unit.with_context(|| format!("{place} is not locked, or not open here"))?;
            return match how {
                How::Back => self.go_back(keys, &u),
                _ => self.let_go_of_old(&u),
            };
        }
        let file = match &unit {
            Some(u) => {
                still_locked(u)?;
                u.file
            }
            None => {
                let kind = std::fs::symlink_metadata(path)
                    .with_context(|| format!("{}", path.display()))?;
                ensure!(
                    kind.is_dir() || kind.is_file(),
                    "{place} is neither a folder nor a file"
                );
                kind.is_file()
            }
        };
        let old = match was {
            Some(w) => self.place_of(w)?,
            None => place.clone(),
        };
        if was.is_some() {
            let now = self.git.bytes(&["ls-files", "-z", "--", &old], None)?;
            ensure!(!old.is_empty() && now.is_empty(), "{old} still lies in the repository; `--was` is for a name that {place} had at an earlier time");
        }
        self.can_be_written_anew(&place)?;
        let mut kept = Kept::default();
        if let Some(u) = &unit {
            let half;
            (kept, half) = self.gone_over(u)?;
            if how == How::Do && !half.is_none() {
                let _alone = self.alone()?;
                self.forget(&u.id, &half)?;
            }
        }
        let at_forge = self.at_forge()?;
        let refs = self.refs(unit.as_ref(), &place, &kept, &at_forge)?;

        // Only this makes folders of that name, and only one at a time (`opening`): what lies there was left behind by a run that was killed.
        for e in std::fs::read_dir(&self.home)
            .into_iter()
            .flatten()
            .flatten()
        {
            if how == How::Do && e.file_name().to_string_lossy().starts_with("tmp-") {
                std::fs::remove_dir_all(e.path())?;
            }
        }
        let g = self.raw();
        let sum = Sum::of(&g)?;
        let scratch = match how {
            How::Do => {
                std::fs::create_dir_all(&self.home)?;
                Some(Scratch::new(&self.home)?)
            }
            _ => None,
        };
        let pack = |name: &str| {
            let new = |s: &Scratch| Pack::new(s.0.join(name), sum.clone());
            scratch.as_ref().map(new).transpose()
        };
        let (mut to_outer, mut to_unit) = (pack("outer")?, pack("unit")?);
        let plan = self.plan(&g, &old, file, &sum, refs, to_outer.as_mut())?;
        if plan.moved.is_empty() {
            if how == How::Do && unit.is_none() {
                self.lock(keys()?.as_ref(), path, "Lock")?;
            }
            println!("Nothing of {old} stands openly in the history of this repository.");
            if let Some(u) = &unit {
                self.next(u, &kept, &at_forge)?;
            }
            return Ok(());
        }
        let written = plan.write(&g, &sum, &place, file, to_outer.as_mut(), to_unit.as_mut())?;
        print!("{}", plan.said(&place, &old, unit.is_some(), &written));
        let (Some(to_outer), Some(to_unit)) = (to_outer.as_mut(), to_unit.as_mut()) else {
            let was = was.map_or(String::new(), |_| format!(" --was {}", word(&old)));
            println!(
                "Nothing was changed yet. To do it: cflk lock --older {}{was} --yes",
                word(&place)
            );
            return Ok(());
        };
        let twice = |k: &usize| kept.after.contains_key(&plan.refs.tips[*k].name);
        ensure!(
            !plan.moved.iter().any(twice),
            "what was there before the last time is still kept; `cflk lock --older {place} --clear` lets go of it (or `--back` goes back), and then this again"
        );
        between();

        let keys = keys()?;
        let unit = match unit {
            Some(u) if !u.memo()?.locking => u,
            _ => {
                self.lock(keys.as_ref(), path, "Lock")?;
                find(self.units()?).context("it is not locked")?
            }
        };
        plan.give(self, &g, &unit)?;
        to_unit.end()?;
        to_unit.take(&unit.git)?;
        between();
        unit.save(keys.as_ref(), self, "Save")?;
        let ends = plan.ends.iter().map(|i| written.inner[i].as_str());
        let ends: Vec<_> = ends.collect();
        let branch = join(&unit, &ends)?;
        between();
        self.not_again(&unit, &old, &plan, &written)?;
        between();
        // from here on the forge has them, whatever happens to this computer
        self.send(
            &unit,
            keys.as_ref(),
            &branch,
            match plan.big.is_empty() {
                true => Again::Nothing,
                false => Again::Big, // what it has lost of them is made good now, or never
            },
        )?;
        ensure!(arrived(&unit, &ends)?, "the older versions of {place} have not come to the forge, because somebody has done something else in it in this moment; the same command again");
        eprintln!("cflk: the older versions of {place} are at the forge, locked");
        between();

        to_outer.end()?;
        to_outer.take(&self.git)?;
        plan.check(&g, &written, &old)?;
        between();
        self.switch(&unit, &plan, &written, &place)?;
        let left = self.still_old(&unit, &BTreeMap::new())?;
        if left.is_empty() {
            println!("Done here: no version in this repository holds {old} openly any more. What was there before is kept until you let go of it.");
        } else {
            // it was not there when the history was read, and git asks nobody before it makes a branch
            println!("Done here but for {}: that has come up in the meantime, on the old history. The same command once more takes it over too. What was there before is kept until you let go of it.", left.join(", "));
        }
        self.next(&unit, &self.kept(&unit.id)?, &at_forge)
    }

    /// The repository as it really is, and not what somebody has put in its place on this computer (`git replace`, grafts): the forge has the real one. Nor does it
    /// fetch one by one what is missing here.
    fn raw(&self) -> Repo {
        let mut g = self.git.clone();
        for (k, v) in [
            ("GIT_NO_REPLACE_OBJECTS", "1"),
            ("GIT_GRAFT_FILE", "/dev/null"),
            ("GIT_NO_LAZY_FETCH", "1"),
        ] {
            g.env.push((k.into(), v.into()));
        }
        g
    }

    /// For branches: they are on the disk before anything goes on, so that after a power cut each of them is there, the old one or the new one.
    fn sure(&self) -> Repo {
        let mut g = self.git.clone();
        g.set.push("core.fsync=reference");
        g
    }

    /// Refuses where something would get into disorder.
    fn can_be_written_anew(&self, place: &str) -> Result<()> {
        let g = &self.git;
        ensure!(
            g.out(&["rev-parse", "--is-shallow-repository"])? == "false",
            "this clone does not have the whole history; `git fetch --unshallow` brings the rest"
        );
        for (name, what) in [
            ("MERGE_HEAD", "merge"),
            ("CHERRY_PICK_HEAD", "cherry-pick"),
            ("REVERT_HEAD", "revert"),
            ("rebase-merge", "rebase"),
            ("rebase-apply", "rebase"),
            ("BISECT_LOG", "bisect"),
        ] {
            let begun =
                git::lies(&g.dir.join(name))? || (name.ends_with("HEAD") && g.there(name)?);
            ensure!(!begun, "a `git {what}` is not finished here; first `git {what} --continue`, or take it back");
        }
        // in the middle of a rebase none does either, so this comes after it
        ensure!(
            g.yes(&["symbolic-ref", "-q", "HEAD"])?,
            "no branch lies open here but an older version; first `git switch <branch>`"
        );
        // "XY <name>": X what is noted for the next commit, Y what has changed since
        let ask = [
            "status",
            "--porcelain",
            "-z",
            "--no-renames",
            "--untracked-files=no",
            "--ignore-submodules=dirty",
        ];
        for l in split(&g.bytes(&ask, None)?) {
            let (what, name) = l.split_at_checked(3).context("git status")?;
            // what `cflk lock` itself has noted: that the place is no longer in there
            let ours = name == place || beneath(name, place);
            ensure!(
                ours,
                "{} has changes that are not committed ({}); first `git commit` or `git stash`",
                shown(name),
                what.trim()
            );
        }
        Ok(())
    }

    /// No other working copy may have something open that gets another commit: its files would no longer fit to it.
    fn nobody_else_has(&self, plan: &Plan) -> Result<()> {
        let all = self.git.out(&["worktree", "list", "--porcelain"])?;
        for one in all.split("\n\n") {
            let line = |what: &str| one.lines().find_map(|l| l.strip_prefix(what));
            let (Some(way), Some(head)) = (line("worktree "), line("HEAD ")) else {
                continue;
            };
            let way = Path::new(way);
            let same = |a: &Path, b: &Path| a.canonicalize().ok() == b.canonicalize().ok();
            if way == self.top || (way.exists() && same(way, &self.top)) {
                continue;
            }
            let stands = plan.h.ids.iter().position(|id| id == head);
            ensure!(
                stands.is_none_or(|i| plan.same[i]),
                "the working copy {} has {} open, which gets another history; first commit there, and then `git worktree remove` it (the main one cannot be removed: then all of this has to be done there)",
                way.display(),
                line("branch refs/heads/").unwrap_or("an older version")
            );
        }
        Ok(())
    }

    /// The branches and tags that the forge has now, without those that hold locked blocks.
    fn at_forge(&self) -> Result<BTreeMap<String, String>> {
        let remote = self.store.remote()?;
        let ask = ["ls-remote", "--heads", "--tags", "--refs", remote];
        let all = self.git.out(&ask);
        let all = all.and_then(|said| git::listed(&said));
        let all = all.context("the forge does not say what it has")?;
        let own = |(n, id): (String, String)| Some((n.strip_prefix("refs/")?.to_string(), id));
        let mut all: BTreeMap<_, _> = all.into_iter().filter_map(own).collect();
        all.retain(|name, _| !name.starts_with("heads/cflk/"));
        Ok(all)
    }

    /// Everything that may hold older versions.
    fn refs(
        &self,
        unit: Option<&Unit>,
        place: &str,
        kept: &Kept,
        at_forge: &BTreeMap<String, String>,
    ) -> Result<Refs> {
        let g = &self.git;
        let ask = "--format=%(refname:lstrip=1) %(objectname) %(symref)";
        let here = g.out(&["for-each-ref", ask, "refs/heads", "refs/tags"])?;
        let mut all = BTreeMap::new();
        for l in here.lines() {
            let mut w = l.split(' ');
            let (Some(name), Some(id)) = (w.next(), w.next()) else {
                bail!("git for-each-ref: {l}");
            };
            // a branch that is only another name for one goes where that one goes
            if w.next().unwrap_or_default().is_empty() {
                all.insert(name.to_string(), id.to_string());
            }
        }
        let is_before = |a: &str, b: &str| g.yes(&["merge-base", "--is-ancestor", a, b]);
        let known = g.objects(&at_forge.values().map(String::as_str).collect())?;
        let begun = self.begun_elsewhere(unit)?;
        for (name, id) in at_forge {
            let (what, known) = (called(name), known.contains_key(id));
            let fetch = format!("the forge has something newer of {what} than this computer; first get that (`git fetch`, `git pull`)");
            let Some(own) = all.get(name) else {
                ensure!(known, fetch);
                let name = format!("{FORGE}{name}");
                if let Some(place) = begun.get(&(name.clone(), id.clone())) {
                    // A second folder would begin with the old history again, and the push for that one would bring back what the first one has taken out.
                    bail!("the new history from `cflk lock --older {place}` is not at the forge yet; first that push (the same command shows it once more)");
                }
                // what comes in its place may lie ready already, and wait for the push
                if kept.before.get(&name) != Some(id) {
                    all.insert(name, id.clone());
                }
                continue;
            };
            // It may also stand where it stood before the last time, because the push is still to come.
            let old = kept.before.get(name);
            if own == id || old == Some(id) {
                continue;
            }
            ensure!(name.starts_with("heads/"), "{what} is another one at the forge than here; first make up which one counts (`git tag -d`, `git fetch --tags`)");
            if let Some(old) = old {
                ensure!(known, "the forge has something newer of {what} than this computer; `git fetch`, and then this again");
                ensure!(!is_before(old, id)?, "somebody has sent something to {what} that stands on the old history. `cflk lock --older {place} --back`, then `git pull`, and then all of it again");
            }
            let older = known
                && (is_before(id, own)? || old.is_some_and(|o| is_before(id, o).unwrap_or(false)));
            ensure!(older, fetch);
        }
        // the branch that lies open is the first: the newest of what was open comes from there
        let head = g.out(&["symbolic-ref", "HEAD"])?;
        let mut all: Vec<_> = all.into_iter().collect();
        all.sort_by_key(|(name, _)| own(name).as_ref() != Some(&head));
        let ids = all.iter().map(|(_, id)| id).chain(at_forge.values());
        let ask: String = ids.map(|id| format!("{id}^{{}}\n")).collect();
        let how = "--batch-check=%(objectname) %(objecttype)";
        let said = self.raw().out_in(&["cat-file", how], ask.as_bytes())?;
        let mut said = said
            .lines()
            .map(|l| l.strip_suffix(" commit").map(String::from));
        let (mut tips, mut odd) = (Vec::new(), Vec::new());
        for (name, id) in all {
            match said.next().context("git cat-file")? {
                Some(commit) => tips.push(Tip { name, id, commit }),
                None => odd.push(called(&name)),
            }
        }
        let there = said.flatten().collect();
        Ok(Refs { tips, there, odd })
    }

    /// A branch that only the forge has gets its new history here under a name of its own, and keeps the old one there until the push. Which of these wait for that because
    /// of another folder: their name and where they stand, and the place of that folder.
    fn begun_elsewhere(&self, but: Option<&Unit>) -> Result<BTreeMap<(String, String), String>> {
        let mut out = BTreeMap::new();
        for u in self.units()? {
            if but.is_none_or(|own| own.id != u.id) {
                let before = self.kept(&u.id)?.before.into_iter();
                out.extend(before.map(|one| (one, u.place.clone())));
            }
        }
        Ok(out)
    }

    /// Whether the push of a branch (its name at the forge) is still to come that `cflk lock --older` has shown here. Then: the name of its new history.
    pub fn older_waits(&self, u: &Unit, name: &str) -> Result<Option<String>> {
        let name = name.trim_start_matches("refs/");
        let (kept, own) = (
            self.kept(&u.id)?,
            format!("refs/cflk/after/{}/{name}", u.id),
        );
        let old = kept
            .before
            .get(name)
            .filter(|_| kept.after.contains_key(name));
        let remote = format!("refs/remotes/{}/", self.store.remote()?);
        let seen = name.replacen("heads/", &remote, 1);
        // as far as this computer knows
        let still = |old: &String| self.git.yes(&["merge-base", "--is-ancestor", &seen, old]);
        Ok(old.map(still).transpose()?.unwrap_or(false).then_some(own))
    }

    /// Before anybody can fetch the new history, everybody's guard has to know the old one. That goes to the others with the older versions, in the head of the folder.
    fn not_again(&self, unit: &Unit, was: &str, plan: &Plan, new: &Written) -> Result<()> {
        let at: HashMap<&str, usize> = plan.h.ids.iter().map(String::as_str).zip(0..).collect();
        for u in self.units()? {
            let (memo, own) = (u.memo()?, u.id == unit.id);
            let mut older = memo.older.unwrap_or(memo.head.older);
            if !own && older.is_none() {
                continue;
            }
            // What came in the place of something for one folder gets another number again because of the next one. The guard is only fast when it knows the newest.
            let now = |id: String| match at.get(id.as_str()) {
                Some(i) => plan.now(*i, new),
                None => (!own).then_some(id),
            };
            older.instead = older.instead.into_iter().filter_map(now).collect();
            if own {
                older.first.extend(plan.first());
                older.instead.extend(plan.instead(new));
                older.places.insert(was.into());
            }
            u.change(|m| m.older = Some(older).filter(|o| *o != m.head.older))?;
        }
        Ok(())
    }

    fn kept(&self, id: &str) -> Result<Kept> {
        let mut out = Kept::default();
        let [before, after] = ["before", "after"].map(|w| format!("refs/cflk/{w}/{id}/"));
        let ask = ["for-each-ref", "--format=%(refname) %(objectname)"];
        let all = [&ask[..], &[&before, &after]].concat();
        for l in self.git.out(&all)?.lines() {
            let (name, id) = l.split_once(' ').context("git for-each-ref")?;
            if let Some(n) = name.strip_prefix(&before) {
                out.before.insert(n.into(), id.into());
            } else if let Some(n) = name.strip_prefix(&after) {
                out.after.insert(n.into(), id.into());
            }
        }
        Ok(out)
    }

    /// Git moves one branch after the other, so a death can leave some of them on the old history. What is kept for these (the second) means nothing, and the same
    /// command makes it once more; the others (the first) wait for the push, and for a word of the person.
    fn gone_over(&self, u: &Unit) -> Result<(Kept, Kept)> {
        let (mut gone, mut half) = (Kept::default(), Kept::default());
        let (g, all) = (&self.git, self.kept(&u.id)?);
        let went = |name: &str, old: &String, new: &String| -> Result<bool> {
            let Some(own) = own(name) else {
                return Ok(true); // only the forge has it, and there it goes over with the push
            };
            let now = g.out(&["for-each-ref", "--format=%(objectname)", &own])?;
            if now.is_empty() || now == *new || now == *old {
                return Ok(now != *old);
            }
            // somebody has gone on with it since, or the next folder was taken out of it: the old history or a new one?
            Ok(!Old::of(g, u)?.is_in(g, [&now])?)
        };
        let names: BTreeSet<&String> = all.before.keys().chain(all.after.keys()).collect();
        for name in names {
            let both = (all.before.get(name), all.after.get(name));
            let to = match both {
                (Some(old), Some(new)) if went(name, old, new)? => &mut gone,
                _ => &mut half,
            };
            to.before
                .extend(both.0.map(|id| (name.clone(), id.clone())));
            to.after.extend(both.1.map(|id| (name.clone(), id.clone())));
        }
        Ok((gone, half))
    }

    /// Reads the history and works out what comes of it.
    fn plan(
        &self,
        g: &Repo,
        old: &str,
        file: bool,
        sum: &Sum,
        refs: Refs,
        to: Option<&mut Pack>,
    ) -> Result<Plan> {
        let tips = &refs.tips;
        let mut h = History::read(g, &tips.iter().map(|t| t.commit.as_str()).collect())?;
        for i in self.units()? {
            if beneath(&i.place, old) {
                h.cut(g, &i.place, sum, None)?;
                ensure!(h.states.iter().all(|s| s.held.is_empty()), "{0} is locked by itself, and its older versions stand openly in the history too. First `cflk lock --older {0}`, or everybody who may open {old} could read them", i.place);
            }
        }
        h.cut(g, old, sum, to)?;
        let right = |s: &State| {
            s.held.is_empty() || s.held.starts_with(if file { "100" } else { "40000 " })
        };
        if let Some(i) = (0..h.ids.len()).find(|i| !right(h.of(*i))) {
            let kind = if file { "a file" } else { "a folder" };
            bail!("{old} was not {kind} in every version: in {} of {} something else lies there. `cflk` cannot take such a history over", &h.ids[i][..12], h.days[i]);
        }
        let nothing = hex(&sum.name(Kind::Tree, b""));
        let ends: HashSet<&str> = tips.iter().map(|t| t.commit.as_str()).collect();
        let outer = Left::new(
            &h,
            |i| h.of(i).without.as_str(),
            &nothing,
            |i, nothing_left| {
                // Somebody has made an empty commit on purpose; and a branch needs one, also when nothing at all is left of it.
                let was = h.before[i].first().map_or(&nothing, |p| &h.of(*p).tree);
                (h.before[i].len() < 2 && h.of(i).tree == *was)
                    || (nothing_left && ends.contains(h.ids[i].as_str()))
            },
        );
        let mut same: Vec<bool> = Vec::with_capacity(h.ids.len());
        for i in 0..h.ids.len() {
            let s = h.of(i);
            same.push(s.tree == s.without && h.before[i].iter().all(|p| same[*p]));
        }
        let inner = Left::new(&h, |i| h.of(i).held.as_str(), "", |_, _| false);
        let at: HashMap<&str, usize> = h.ids.iter().map(String::as_str).zip(0..).collect();
        let tip = |t: &Tip| at.get(t.commit.as_str()).copied().context("git rev-list");
        let commits = tips.iter().map(tip).collect::<Result<Vec<usize>>>()?;
        let ends = last_ones(&h, &inner, &commits);
        let moved = (0..tips.len()).filter(|k| !same[commits[*k]]).collect();
        let mut plan = Plan {
            h,
            outer,
            same,
            inner,
            ends,
            moved,
            big: BTreeMap::new(),
            objects: Vec::new(),
            refs,
        };
        if !plan.moved.is_empty() {
            self.nobody_else_has(&plan)?;
            plan.look_inside(g)?;
        }
        Ok(plan)
    }

    /// Not with `Unit::save`: that asks the guard whether something goes in that is locked by itself in there. Here all of it stood openly for everybody who may open this
    /// folder, so nobody gets to see anything new; and a refusal after the joining would leave a folder that nobody could save any more.
    fn send(&self, u: &Unit, keys: &dyn KeyServer, branch: &str, again: Again) -> Result<()> {
        let up = branch.replacen("refs/heads/", "refs/remotes/origin/", 1);
        for _ in 0..20 {
            let want = Want {
                from: Some(branch.into()),
                to: branch.into(),
                force: false,
            };
            let said = u.push(keys, &[want], again, None)?;
            match said.into_iter().find_map(|(_, no)| no) {
                None => return Ok(()),
                Some(no) => ensure!(no == FETCH_FIRST, "{}: {no}", u.place),
            }
            // Somebody has saved something in it in this moment. That is joined with the branch that lies open, so it has to be this one still.
            let open = u.git.out(&["symbolic-ref", "-q", "HEAD"]);
            ensure!(open.is_ok_and(|o| o == branch), "{}: somebody has gone to another branch in it just now; back to {} there, and then this again", u.place, called(branch.trim_start_matches("refs/")));
            ensure!(u.take(keys, self, &up)?, "{}: something was written in it just now that somebody else has saved too; `cflk save`, and then this again", u.place);
        }
        bail!("others save in {} all the time; try again later", u.place)
    }

    /// The branches get their new history: first a second name for the old one, then all of them in one step.
    fn switch(&self, u: &Unit, plan: &Plan, new: &Written, place: &str) -> Result<()> {
        let g = self.sure();
        let _alone = self.alone()?;
        let moved = || {
            plan.moved
                .iter()
                .map(|k| (&plan.refs.tips[*k], &new.tips[k]))
        };
        let mut lines = String::new();
        for (t, id) in moved() {
            lines += &format!("update refs/cflk/after/{}/{} {id}\n", u.id, t.name);
            lines += &format!("update refs/cflk/before/{}/{} {}\n", u.id, t.name, t.id);
        }
        g.feed(&["update-ref", "--stdin"], lines.as_bytes())?;
        between();
        self.can_be_written_anew(place)?;
        self.nobody_else_has(plan)?;
        let mut lines = String::new();
        for (t, id) in moved() {
            if let Some(name) = t.own() {
                lines += &format!("update {name} {id} {}\n", t.id);
            }
        }
        let why = format!("cflk: older versions of {place} are locked");
        g.feed(&["update-ref", "-m", &why, "--stdin"], lines.as_bytes())
            .context("a branch has got something new in this moment; the same command again")?;
        between();
        Ok(())
    }

    /// What the forge still has of the old history, and what is to be done about that.
    fn next(&self, u: &Unit, kept: &Kept, at_forge: &BTreeMap<String, String>) -> Result<()> {
        if kept.after.is_empty() {
            return Ok(());
        }
        let (place, remote) = (word(&u.place), self.store.remote()?);
        let waits = self.waits(u, kept, at_forge)?;
        if waits.is_empty() {
            println!("The forge has the new history too. `cflk lock --older {place} --clear` lets go of the old one here; `--back` goes back to it.");
            return Ok(());
        }
        // All of it or nothing: with half of it some branches at the forge would stand on the one history and some on the other.
        println!("\nThe forge still has the old history. This takes it away there, for everybody:\n\n  git push --atomic \\");
        for name in &waits {
            let old = at_forge.get(there(name).trim_start_matches("refs/"));
            let lease = format!(
                "--force-with-lease={}:{}",
                there(name),
                old.context("gone")?
            );
            println!("    {} \\", word(&lease));
        }
        print!("    {remote}");
        for name in &waits {
            // exactly what was looked at here, whatever is done with the branch until then
            let from = format!("refs/cflk/after/{}/{name}", u.id);
            print!(" \\\n    {}", word(&format!("{from}:{}", there(name))));
        }
        println!("\n");
        println!("- Before that, everybody sends what only they have. After it, nobody may `git pull` in an old clone: that joins the old history with the new one again. In each clone, on each branch: `git fetch`, then `git reset --keep {remote}/<branch>`; or a new clone.");
        println!("- A forge keeps old versions for a while: in its caches, in forks and in pull requests, and open big files in its store for them. GitHub clears them away when its support is asked. And whoever has a clone has them all.");
        println!("- `cflk lock --older {place} --back` goes back here. Once the forge has the new history, `--clear` lets go of the old one.");
        let others = self.git.out(&["remote"])?;
        let others: Vec<&str> = others.lines().filter(|r| *r != remote).collect();
        if !others.is_empty() {
            println!(
                "- This repository also knows {}; nobody has looked there.",
                others.join(", ")
            );
        }
        Ok(())
    }

    /// The branches and tags with the old history: here, and those at the forge that do not wait for the push.
    fn still_old(&self, u: &Unit, at_forge: &BTreeMap<String, String>) -> Result<Vec<String>> {
        let (g, old, kept) = (&self.git, Old::of(&self.git, u)?, self.kept(&u.id)?);
        let here = g.out(&[
            "for-each-ref",
            "--format=%(refname:lstrip=1) %(objectname)",
            "refs/heads",
            "refs/tags",
        ])?;
        let here = here.lines().filter_map(|l| l.split_once(' '));
        let mut all: BTreeMap<String, String> = here.map(|(n, id)| (n.into(), id.into())).collect();
        for (name, id) in at_forge {
            let there = format!("{FORGE}{name}");
            if kept.after.contains_key(name) || kept.after.contains_key(&there) {
                continue;
            }
            ensure!(g.has(id)?, "the forge has something newer of {} than this computer; `git fetch`, and then this again", called(name));
            all.insert(there, id.clone());
        }
        let mut out = Vec::new();
        for (name, id) in all {
            // a tag may name something that is no commit
            if g.there(&format!("{id}^{{commit}}"))? && old.is_in(g, [&id])? {
                out.push(called(&name));
            }
        }
        Ok(out)
    }

    /// The branches and tags for which the forge still has what was there before.
    fn waits(
        &self,
        u: &Unit,
        kept: &Kept,
        at_forge: &BTreeMap<String, String>,
    ) -> Result<Vec<String>> {
        let (g, place) = (&self.git, &u.place);
        let mut out = Vec::new();
        for (name, new) in &kept.after {
            let there = at_forge.get(name.strip_prefix(FORGE).unwrap_or(name));
            let (Some(there), Some(old)) = (there, kept.before.get(name)) else {
                continue; // it is gone at the forge
            };
            if there == new {
                continue;
            }
            // also when the forge had got nothing yet of the last commits here
            let before = ["merge-base", "--is-ancestor", there, old];
            if there == old || (g.has(there)? && g.yes(&before)?) {
                out.push(name.clone());
            } else {
                let what = called(name);
                ensure!(g.has(there)?, "the forge has something newer of {what} than this computer; `git fetch`, and then this again");
                ensure!(!Old::of(g, u)?.is_in(g, [there])?, "the forge still has the old history in {what}, and something new on top of it: `cflk lock --older {place}` says more");
            }
        }
        Ok(out)
    }

    /// `--back`.
    fn go_back(&self, keys: impl Fn() -> Result<Box<dyn KeyServer>>, u: &Unit) -> Result<()> {
        let kept = self.kept(&u.id)?;
        let place = &u.place;
        ensure!(
            !kept.before.is_empty(),
            "nothing is kept here from before `cflk lock --older {place}`"
        );
        self.can_be_written_anew(place)?;
        let one = self.alone()?;
        let (mut lines, mut n) = (String::new(), 0);
        for (name, old) in &kept.before {
            let (Some(own), Some(new)) = (own(name), kept.after.get(name)) else {
                continue;
            };
            let now = self
                .git
                .out(&["for-each-ref", "--format=%(objectname)", &own])?;
            let stayed = || self.git.yes(&["merge-base", "--is-ancestor", old, &now]);
            if now.is_empty() || (now != *new && stayed()?) {
                continue; // somebody has deleted it since, or it never went
            }
            ensure!(now == *new, "{} has got something new since then, and that would be gone. What is new there has to go onto the old history by hand: that is refs/cflk/before/{}/{name}", called(name), u.id);
            lines += &format!("update {own} {old} {new}\n");
            n += 1;
        }
        let g = self.sure();
        let why = format!("cflk: back to before the older versions of {place} were locked");
        g.feed(&["update-ref", "-m", &why, "--stdin"], lines.as_bytes())?;
        between();
        // Nobody's guard shall look for a history that counts again. Unless somebody else has taken another name of it out of the same history at the same time: what this computer
        // had made still holds that one, and it stays out for everybody.
        let memo = u.memo()?;
        let mut older = memo.older.unwrap_or(memo.head.older);
        let tips = |of: &BTreeMap<String, String>| -> String {
            of.values().map(|id| format!("{id}\n")).collect()
        };
        let places = older.places.iter().map(String::as_str).collect();
        if !ever_there(&self.git, &tips(&kept.after), &places)?.is_empty() {
            eprintln!("cflk: somebody else has taken another part of the old history out in the meantime, so nothing goes on from it any more: `git fetch`, and each branch over to theirs (`git reset --keep {}/<branch>`)", self.store.remote()?);
        } else {
            let ask = tips(&kept.before);
            let all = self.git.out_in(&["rev-list", "--stdin"], ask.as_bytes())?;
            let all: HashSet<&str> = all.lines().collect();
            older.first.retain(|id| !all.contains(id.as_str()));
            older.instead = match older.is_none() {
                true => BTreeSet::new(),
                false => kept.before.values().cloned().collect(),
            };
            if older.is_none() {
                older.places.clear();
            }
            u.change(|m| m.older = Some(older).filter(|o| *o != m.head.older))?;
        }
        between();
        self.forget(&u.id, &kept)?;
        drop(one);
        if u.memo()?.older.is_some() {
            let told = keys().and_then(|k| u.push(k.as_ref(), &[], Again::Nothing, None));
            if let Err(e) = told {
                eprintln!("cflk: the guard of the others does not know that yet, the next `cflk save` tells it: {e:#}");
            }
        }
        match n {
            0 => println!("No branch had gone over to a new history here; nothing of it is left."),
            n => println!("{n} branch(es) and tag(s) are back where they were, and {place} stands openly in their history again. What was taken into the locked folder stays there. If the forge has the new history already, it still has that."),
        }
        Ok(())
    }

    /// `--clear`.
    fn let_go_of_old(&self, u: &Unit) -> Result<()> {
        let (kept, half) = self.gone_over(u)?;
        ensure!(half.is_none(), "`cflk lock --older {0}` has not come to its end; `cflk lock --older {0} --yes` once more, or `--back`", u.place);
        let at_forge = self.at_forge()?;
        if !self.waits(u, &kept, &at_forge)?.is_empty() {
            self.next(u, &kept, &at_forge)?;
            bail!("the forge still has the old history, so nothing is cleared here");
        }
        // somebody may have made or pushed another branch with it since
        let left = self.still_old(u, &at_forge)?;
        ensure!(left.is_empty(), "the old history is still in {}, so nothing is cleared here; `cflk lock --older {}` takes it over too", left.join(", "), word(&u.place));
        let _alone = self.alone()?;
        self.forget(&u.id, &kept)?;
        println!("Nothing here holds on to the old history any more. Git itself still keeps it for some weeks, for whoever wants something back (`git reflog`), and then clears it away.");
        Ok(())
    }

    fn forget(&self, id: &str, kept: &Kept) -> Result<()> {
        // what came after goes first, see `gone_over`: half of it is as good as nothing
        for (what, all) in [("after", &kept.after), ("before", &kept.before)] {
            let one = |n: &String| format!("delete refs/cflk/{what}/{id}/{n}\n");
            let lines: String = all.keys().map(one).collect();
            self.git
                .feed(&["update-ref", "--stdin"], lines.as_bytes())?;
            between();
        }
        Ok(())
    }
}

impl Kept {
    fn is_none(&self) -> bool {
        self.before.is_empty() && self.after.is_empty()
    }
}

/// The last older versions that hold something: that the place was taken out at the end is no version of it. Without those that lie before another one.
fn last_ones(h: &History, inner: &Left, tips: &[usize]) -> Vec<usize> {
    let (mut out, mut seen) = (Vec::new(), HashSet::new());
    for t in tips {
        let mut open: Vec<usize> = inner.by[*t].into_iter().collect();
        while let Some(i) = open.pop() {
            if !seen.insert(i) {
                continue;
            }
            if h.of(i).held.is_empty() {
                open.extend(inner.before[i].iter().rev());
            } else {
                out.push(i);
            }
        }
    }
    let (mut before, mut open) = (HashSet::new(), out.clone());
    while let Some(i) = open.pop() {
        open.extend(inner.before[i].iter().filter(|p| before.insert(**p)));
    }
    out.retain(|i| !before.contains(i));
    out
}

/// The numbers of what was written.
#[derive(Default)]
struct Written {
    outer: HashMap<usize, String>,
    inner: HashMap<usize, String>,
    /// By their place in `Refs::tips`.
    tips: HashMap<usize, String>,
    /// So many commits and tags had a signature.
    signed: [usize; 2],
}

impl Plan {
    /// What of the older versions has to be copied, and which big files belong to them.
    fn look_inside(&mut self, g: &Repo) -> Result<()> {
        let held = self.h.states.iter().filter_map(|s| s.held.split_once(' '));
        let held: BTreeSet<&str> = held.map(|(_, id)| id).collect();
        let ask: String = held.iter().map(|id| format!("{id}\n")).collect();
        let all = g.out_in(&["rev-list", "--objects", "--stdin"], ask.as_bytes());
        self.objects = all.with_context(lacks)?.lines().map(String::from).collect();
        let ids: Vec<&str> = self.objects.iter().map(|l| first_word(l)).collect();
        let big = lfs::among(g, &ids)?;
        for (l, id) in self.objects.iter().zip(&ids) {
            if let Some((oid, size)) = big.get(*id) {
                let name = l.split_once(' ').map_or("", |(_, name)| name);
                self.big.entry(oid.clone()).or_insert((*size, shown(name)));
            }
        }
        Ok(())
    }

    /// Writes the new commits and tags, or only looks at the old ones for what will be lost.
    fn write(
        &self,
        g: &Repo,
        sum: &Sum,
        place: &str,
        file: bool,
        mut to_outer: Option<&mut Pack>,
        mut to_unit: Option<&mut Pack>,
    ) -> Result<Written> {
        let mut w = Written::default();
        let new = |i: &usize| self.outer.is_left(*i) && !self.same[*i];
        let all: Vec<usize> = (0..self.h.ids.len())
            .filter(|i| new(i) || self.inner.is_left(*i))
            .collect();
        let ids: Vec<&str> = all.iter().map(|i| self.h.ids[*i].as_str()).collect();
        let (mut next, mut text) = (all.iter(), Vec::new());
        g.each(&ids, |_, from| {
            text.clear();
            from.read_to_end(&mut text)?;
            let i = *next
                .next()
                .context("git has given more than it was asked for")?;
            let s = self.h.of(i);
            if new(&i) {
                let before = self.outer.before[i].iter();
                let before = before.map(|p| w.outer.get(p).unwrap_or(&self.h.ids[*p]).as_str());
                let (new, signed) = commit(&text, &s.without, before);
                w.signed[0] += usize::from(signed);
                if let Some(to) = &mut to_outer {
                    w.outer.insert(i, to.put(Kind::Commit, &new)?);
                }
            }
            if let (Some(to), true) = (&mut to_unit, self.inner.is_left(i)) {
                let tree = match s.held.split_once(' ') {
                    None => to.put(Kind::Tree, b"")?,
                    Some((kind, id)) if file => {
                        let name = place.rsplit('/').next().unwrap_or(place);
                        let line = [kind.as_bytes(), b" ", name.as_bytes(), b"\0", &bytes(id)?];
                        to.put(Kind::Tree, &line.concat())?
                    }
                    Some((_, id)) => id.to_string(),
                };
                let before = self.inner.before[i].iter().map(|p| w.inner[p].as_str());
                let (new, _) = commit(&text, &tree, before);
                let id = to.put(Kind::Commit, &new)?;
                w.inner.insert(i, id);
            }
            Ok(())
        })?;
        let at: HashMap<&str, usize> = self.h.ids.iter().map(String::as_str).zip(0..).collect();
        let mut from = Reader::new(g)?;
        for k in &self.moved {
            let t = &self.refs.tips[*k];
            let commit = self.outer.by[at[t.commit.as_str()]].context("nothing is left of it")?;
            let mut new = match (w.outer.get(&commit), self.same[commit]) {
                (Some(id), _) => id.clone(),
                (None, true) => self.h.ids[commit].clone(),
                (None, false) => String::new(), // nothing is written this time
            };
            // a tag with a text is a thing of its own, and can even stand on another tag
            let (mut tags, mut id) = (Vec::new(), t.id.clone());
            while id != t.commit {
                let (_, text) = from.get(&id)?;
                let line = text.split(|b| *b == b'\n').next().unwrap_or_default();
                let line = String::from_utf8_lossy(line);
                id = line.strip_prefix("object ").context("git tag")?.into();
                tags.push(text);
            }
            for text in tags.iter().rev() {
                let (text, signed) = tag(text, &new);
                w.signed[1] += usize::from(signed);
                new = match &mut to_outer {
                    Some(to) => to.put(Kind::Tag, &text)?,
                    None => hex(&sum.name(Kind::Tag, &text)),
                };
            }
            w.tips.insert(*k, new);
        }
        Ok(w)
    }

    /// Asked of git, and not taken from what was worked out here: every version is what it was but for the place, none holds that any more, and none is missing.
    fn check(&self, g: &Repo, new: &Written, old: &str) -> Result<()> {
        let bad = "the new history is not what it should be, so no branch was changed. Please report this";
        let states = self.h.states.iter().filter(|s| s.tree != s.without);
        let pairs = states.map(|s| format!("{} {}\n", s.tree, s.without));
        let pairs: String = pairs.collect();
        let but = format!(":(exclude,literal){old}");
        let how = [
            "diff-tree",
            "--stdin",
            "-r",
            "--name-only",
            "--no-renames",
            "--",
            ".",
            &but,
        ];
        let mut c = g.cmd(how);
        c.env_remove("GIT_LITERAL_PATHSPECS"); // with it nothing can be left out
                                               // It repeats each pair, and after it comes what differs. Nothing may.
        let said = git::answer(c, &how, Some(pairs.as_bytes()))?;
        ensure!(said == pairs.as_bytes(), bad);
        let now = |(k, t): (usize, &Tip)| new.tips.get(&k).unwrap_or(&t.commit).clone() + "\n";
        let tips: String = self.refs.tips.iter().enumerate().map(now).collect();
        let how = ["rev-list", "-n1", "--full-history", "--stdin", "--", old];
        ensure!(g.out_in(&how, tips.as_bytes())?.is_empty(), bad);
        let n = g.out_in(&["rev-list", "--count", "--stdin"], tips.as_bytes())?;
        // each number once: a branch that has gone over already has the same commits that another one gets now
        let left = (0..self.h.ids.len()).filter(|i| self.outer.is_left(*i));
        let left: HashSet<String> = left.filter_map(|i| self.now(i, new)).collect();
        ensure!(n == left.len().to_string(), bad);
        Ok(())
    }

    /// The files of the older versions, for the repository of the locked folder.
    fn give(&self, outer: &Outer, g: &Repo, u: &Unit) -> Result<()> {
        lfs::take_over(u, &outer.git, &self.big)?;
        let ids: Vec<&str> = self.objects.iter().map(|l| first_word(l)).collect();
        // a photo that lies in there in every version is not copied once more
        let there = u.git.objects(&ids.iter().copied().collect())?;
        let new = self.objects.iter().zip(ids);
        let new = new.filter(|(_, id)| !there.contains_key(*id));
        let new: String = new.map(|(l, _)| format!("{l}\n")).collect();
        if new.is_empty() {
            return Ok(());
        }
        let mut from = g
            .cmd(["pack-objects", "--stdout", "-q", "--delta-base-offset"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let (list, pack) = (from.stdin.take(), from.stdout.take());
        let mut list = list.context("no input")?;
        let mut to = u.git.cmd(["index-pack", "--stdin"]);
        // a pack that is cut off is refused by git, so a death in here leaves nothing behind
        let to = to.stdin(pack.context("no output")?);
        let (to, from) = std::thread::scope(|s| {
            s.spawn(move || std::io::Write::write_all(&mut list, new.as_bytes()).ok());
            (to.output(), from.wait_with_output())
        });
        let (to, from) = (to?, from?);
        for o in [&from, &to] {
            let said = String::from_utf8_lossy(&o.stderr);
            ensure!(o.status.success(), "{}: {}", lacks(), said.trim());
        }
        Ok(())
    }

    /// What has come in the place of a commit, as far as anything of it is left.
    fn now(&self, i: usize, new: &Written) -> Option<String> {
        let i = self.outer.by[i]?;
        let same = self.same[i].then(|| self.h.ids[i].clone());
        same.or_else(|| new.outer.get(&i).cloned())
    }

    /// The first commits that get another number.
    fn first(&self) -> impl Iterator<Item = String> + '_ {
        let first = |i: &usize| {
            let mut before = self.h.before[*i].iter();
            !self.same[*i] && before.all(|p| self.same[*p])
        };
        let all = (0..self.h.ids.len()).filter(first);
        all.map(|i| self.h.ids[i].clone())
    }

    /// What comes in the place of the commits that the forge has: the last ones, everything else lies before these.
    fn instead(&self, new: &Written) -> Vec<String> {
        let at: HashMap<&str, usize> = self.h.ids.iter().map(String::as_str).zip(0..).collect();
        let there = self.refs.there.iter().filter_map(|c| at.get(c.as_str()));
        let there: BTreeSet<usize> = there.filter_map(|i| self.outer.by[*i]).collect();
        let (mut before, mut open) = (HashSet::new(), there.iter().copied().collect::<Vec<_>>());
        while let Some(i) = open.pop() {
            let new = self.outer.before[i].iter().filter(|p| before.insert(**p));
            open.extend(new);
        }
        let last = there.into_iter().filter(|i| !before.contains(i));
        last.filter_map(|i| self.now(i, new)).collect()
    }

    /// In a few lines what comes of it.
    fn said(&self, place: &str, old: &str, locked: bool, w: &Written) -> String {
        let held = |i: &usize| !self.h.of(*i).held.is_empty();
        let all: Vec<usize> = (0..self.h.ids.len()).filter(held).collect();
        let days = all.iter().map(|i| self.h.days[*i].as_str());
        let (from, to) = (days.clone().min().unwrap_or(""), days.max().unwrap_or(""));
        let names: Vec<String> = self
            .moved
            .iter()
            .map(|k| called(&self.refs.tips[*k].name))
            .collect();
        let more = match names.len().saturating_sub(12) {
            0 => String::new(),
            n => format!(" and {n} more"),
        };
        let names = names[..names.len().min(12)].join(", ");
        let count =
            |what: &dyn Fn(usize) -> bool| (0..self.h.ids.len()).filter(|i| what(*i)).count();
        let own = count(&|i| self.inner.is_left(i) && held(&i));
        let gone = count(&|i| !self.outer.is_left(i));
        let new = count(&|i| self.outer.is_left(i) && !self.same[i]);
        let mut out = format!("{old} stands openly in {} version(s) of this repository, {from} to {to}: in {names}{more}.\n", all.len());
        if !locked {
            out += &format!("- {place} itself is locked first.\n");
        }
        out += &format!("- The {own} of them that change something in it go into its own history, locked, with their authors, dates and messages");
        if !self.big.is_empty() {
            let size: u64 = self.big.values().map(|(size, _)| size).sum();
            out += &format!(
                "; {} big file(s), {} MB, go along",
                self.big.len(),
                size.div_ceil(1 << 20)
            );
        }
        out += ". First of all the forge gets these.\n";
        out += &format!("- The repository gets a history in which {old} never was: {new} commit(s) get a new number, {gone} in which nothing else was changed go, {} stay exactly as they are.\n", self.h.ids.len() - new - gone);
        if w.signed != [0, 0] {
            out += &format!("- {} commit(s) and {} tag(s) lose their signature: it was made for the old number.\n", w.signed[0], w.signed[1]);
        }
        if !self.refs.odd.is_empty() {
            out += &format!(
                "- Nobody looks into {}: that is no commit.\n",
                self.refs.odd.join(", ")
            );
        }
        out
    }
}

fn first_word(l: &str) -> &str {
    l.split_once(' ').map_or(l, |(w, _)| w)
}

/// The older versions come before the newest one of the locked folder, by a commit that changes no file. Gives the branch that has them now.
fn join(u: &Unit, ends: &[&str]) -> Result<String> {
    let _work = u.work(true)?;
    let g = &u.git;
    // Its name from now on, and not "the one that lies open": a person may go to another one at any moment, and then that would be sent, without the older versions.
    let branch = g.out(&["symbolic-ref", "HEAD"])?;
    let head = g.out(&["rev-parse", "--verify", &branch])?;
    let tree = format!("{head}^{{tree}}");
    let mut how = vec![
        "commit-tree",
        &tree,
        "-m",
        "Older versions, from before it was locked",
    ];
    for e in ends {
        if !g.yes(&["merge-base", "--is-ancestor", e, &head])? {
            how.extend(["-p", e]);
        }
    }
    if how.len() == 4 {
        return Ok(branch); // an earlier run came as far as this
    }
    // The locked state is the last one of them: git asks the first one first who wrote a line, and the older ones know that, while in the other everything came in one
    // piece with the locking.
    how.extend(["-p", &head]);
    let new = g.out(&how)?;
    let why = "cflk: older versions";
    g.out(&[
        "-c",
        "core.fsync=reference",
        "update-ref",
        "-m",
        why,
        &branch,
        &new,
        &head,
    ])?;
    Ok(branch)
}

/// Whether the forge has all of these commits, by the state that it has taken last. Before anything open goes this is asked, and not concluded from a push that went well.
fn arrived(u: &Unit, ends: &[&str]) -> Result<bool> {
    let Some((_, head)) = u.last()? else {
        return Ok(false);
    };
    let tips = head.refs.values().map(|t| format!("^{t}\n"));
    let ask: String = ends.iter().map(|e| format!("{e}\n")).chain(tips).collect();
    let left = ["rev-list", "-n1", "--stdin"];
    Ok(u.git.out_in(&left, ask.as_bytes())?.is_empty())
}

/// A commit with another folder, and with others before it. Everything else stays byte for byte, but not what signed it: that would be wrong from now on. Also whether
/// something did.
fn commit<'a>(old: &[u8], tree: &str, before: impl Iterator<Item = &'a str>) -> (Vec<u8>, bool) {
    let mut new = format!("tree {tree}\n");
    for p in before {
        new += &format!("parent {p}\n");
    }
    rest_of(old, new, &[b"tree", b"parent"])
}

/// A tag with a text, for something else.
fn tag(old: &[u8], object: &str) -> (Vec<u8>, bool) {
    let (mut new, mut signed) = rest_of(old, format!("object {object}\n"), &[b"object"]);
    // its signature is the end of its text; which line begins that is decided as in git: the last one of these
    let begin = [
        "-----BEGIN PGP SIGNATURE-----",
        "-----BEGIN PGP MESSAGE-----",
        "-----BEGIN SSH SIGNATURE-----",
        "-----BEGIN SIGNED MESSAGE-----",
    ];
    let (mut at, mut end) = (0, new.len());
    for line in new.split_inclusive(|b| *b == b'\n') {
        if begin.iter().any(|b| line.starts_with(b.as_bytes())) {
            (end, signed) = (at, true);
        }
        at += line.len();
    }
    new.truncate(end);
    (new, signed)
}

/// `new`, and then what else stands in the old one: without these lines of its head, and without signatures.
fn rest_of(old: &[u8], new: String, but: &[&[u8]]) -> (Vec<u8>, bool) {
    let end = old.windows(2).position(|w| w == b"\n\n");
    let (head, text) = old.split_at(end.map_or(old.len(), |e| e + 1));
    let (mut new, mut signed, mut goes) = (new.into_bytes(), false, false);
    for line in head.split_inclusive(|b| *b == b'\n') {
        // with a space it goes on with the line before
        if !line.starts_with(b" ") {
            let name = line.split(|b| *b == b' ').next().unwrap_or_default();
            // the last one: a signed tag that was merged, as a whole
            let seal = [&b"gpgsig"[..], b"gpgsig-sha256", b"mergetag"].contains(&name);
            signed |= seal;
            goes = seal || but.contains(&name);
        }
        if !goes {
            new.extend(line);
        }
    }
    new.extend(text);
    (new, signed)
}

/// For a line that somebody copies into a shell.
pub fn word(w: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "_-./:=@%+,".contains(c);
    match w.chars().all(plain) {
        true => w.into(),
        false => format!("'{}'", w.replace('\'', r"'\''")),
    }
}

fn lacks() -> String {
    "something of the older versions is missing in this clone; if it was made with `--filter`: `git fetch --refetch --no-filter` brings it".into()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A history by its lines: for each commit the ones before it.
    fn history(before: Vec<Vec<usize>>) -> History {
        let mut h = History::default();
        for one in before {
            h.depth.push(depth(&one, &h.depth));
            h.ids.push(h.ids.len().to_string());
            h.before.push(one);
        }
        h
    }

    /// What is left, written as `<commit><<the ones before it>`.
    fn left(before: &[&[usize]], what: &[&str]) -> String {
        let h = history(before.iter().map(|b| b.to_vec()).collect());
        let l = Left::new(&h, |i| what[i], "", |_, _| false);
        let all = (0..what.len()).filter(|i| l.is_left(*i));
        let one = |i: usize| {
            let before: Vec<String> = l.before[i].iter().map(usize::to_string).collect();
            format!("{i}<{}", before.join("+"))
        };
        all.map(one).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn what_is_clean_for_one_folder_is_looked_at_for_all() {
        let d = tempfile::tempdir().unwrap();
        let mut g = Repo::bare(d.path());
        for name in [
            "AUTHOR_NAME",
            "AUTHOR_EMAIL",
            "COMMITTER_NAME",
            "COMMITTER_EMAIL",
        ] {
            g.env.push((format!("GIT_{name}"), "nobody".into()));
        }
        let new = std::process::Command::new("git")
            .args(["init", "-q", "--bare"])
            .arg(d.path())
            .status();
        assert!(new.unwrap().success());
        let nothing = g.out_in(&["mktree"], b"").unwrap();
        let commit = |before: &[&String], what: &str| {
            let mut ask = vec!["commit-tree", nothing.trim()];
            for id in before {
                ask.extend(["-p", id]);
            }
            g.out_in(&ask, what.as_bytes()).unwrap().trim().to_string()
        };
        let first = commit(&[], "nothing of them");
        let both = commit(&[&first], "law and tax");
        let tax = commit(&[&first], "tax alone, after law was taken out");
        let more = commit(&[&tax], "more, after law was taken out");
        let none = commit(&[&first], "more, after tax was taken out too");
        let old = |first: &String, instead: &String| Old {
            first: [first.clone()].into(),
            instead: [instead.clone()].into(),
            places: BTreeSet::new(),
        };
        let (law, tax) = (old(&both, &more), old(&tax, &none));
        let clean = |all: &[&Old], has: &str| Old::all_clean(&g, all, has).unwrap();
        assert_eq!(clean(&[&law], ""), [more.clone()].into());
        for all in [[&law, &tax], [&tax, &law]] {
            assert_eq!(clean(&all, ""), [none.clone()].into());
            // what the other side has is open there already
            let has = format!("^{more}\n");
            assert_eq!(clean(&all, &has), [more.clone(), none.clone()].into());
        }

        // Somebody else has taken something out before it, so the commits that hold it have other numbers now, and nobody has written those down. Also when it came and went on a
        // side that was joined later.
        let text = g.out_in(&["hash-object", "-w", "--stdin"], b"one\n");
        let there = format!("100644 blob {}\tlaw\n", text.unwrap().trim());
        let open = g.out_in(&["mktree"], there.as_bytes()).unwrap();
        let came = ["commit-tree", open.trim(), "-p", &first];
        let came = g.out_in(&came, b"law").unwrap().trim().to_string();
        let gone = commit(&[&came], "law is gone again");
        let joined = commit(&[&none, &gone], "both");
        let law = |ended| {
            let older = Older {
                first: [both.clone()].into(),
                instead: [joined.clone()].into(),
                places: ["law".into()].into(),
            };
            Old::here(&g, older, ended).unwrap()
        };
        // once it is an ordinary folder again, everybody may see what lies there
        assert_eq!(clean(&[&law(true)], ""), [joined.clone()].into());
        let law = law(false);
        assert_eq!(clean(&[&law], ""), BTreeSet::new());
        assert_eq!(clean(&[&law, &tax], ""), [none.clone()].into());
        // as long as the other side has it openly itself, that is not brought back by anything
        let has = format!("^{gone}\n");
        assert_eq!(clean(&[&law], &has), [joined.clone()].into());
        // but only that: another version of it is not open there
        let text = g.out_in(&["hash-object", "-w", "--stdin"], b"another one\n");
        let there = format!("100644 blob {}\tlaw\n", text.unwrap().trim());
        let other = g.out_in(&["mktree"], there.as_bytes()).unwrap();
        let other = ["commit-tree", other.trim(), "-p", &first];
        let other = g.out_in(&other, b"law").unwrap().trim().to_string();
        assert_eq!(clean(&[&law], &format!("^{other}\n")), BTreeSet::new());
        // whoever only takes it away there brings nothing
        let has = format!("^{came}\n");
        assert_eq!(clean(&[&law], &has), [joined].into());
        // what a commit brings that joins two others, and what the very first one does
        let ways = [&["-p", &none, "-p", &gone][..], &[]];
        for (before, has) in ways
            .iter()
            .zip([format!("^{none}\n^{gone}\n"), String::new()])
        {
            let new = [&["commit-tree", open.trim()], *before].concat();
            let new = g.out_in(&new, b"law, and nobody had it").unwrap();
            let all = ever_there(&g, &(new + "\n" + &has), &["law"].into());
            assert_eq!(all.unwrap().len(), 1, "{before:?}");
        }

        // All that lay in a folder went one level down in it: the one that is locked now is what the whole one was before, and git names that only once.
        let tree = |lines: String| g.out_in(&["mktree"], lines.as_bytes()).unwrap();
        let law = tree(there).trim().to_string();
        let mut last = first.clone();
        for way in [&["acts"][..], &["acts", "old"]] {
            let mut all = law.clone();
            for name in way.iter().rev() {
                all = tree(format!("040000 tree {all}\t{name}\n"));
                all = all.trim().to_string();
            }
            let new = ["commit-tree", &all, "-p", &last];
            last = g.out_in(&new, b"acts").unwrap().trim().to_string();
        }
        let old = ever_there(&g, &format!("{last}\n"), &["acts/old"].into());
        assert_eq!(old.unwrap().len(), 1);
    }

    #[test]
    fn what_is_left_when_only_one_thing_counts() {
        // one line: what changes nothing goes, also at the beginning
        assert_eq!(
            left(&[&[], &[0], &[1], &[2]], &["", "a", "a", "b"]),
            "1< 3<1"
        );
        // a side that held nothing else (1 is the main line, 2 and 3 the side): the merge goes with it
        let one_side: [&[usize]; 5] = [&[], &[0], &[0], &[2], &[1, 3]];
        assert_eq!(left(&one_side, &["a", "b", "a", "a", "b"]), "0< 1<0");
        // both sides held something
        assert_eq!(
            left(&one_side, &["a", "b", "a", "c", "d"]),
            "0< 1<0 3<0 4<1+3"
        );
        // the merge itself changed something: it stays, as an ordinary commit
        assert_eq!(left(&one_side, &["a", "b", "a", "a", "d"]), "0< 1<0 4<1");
        // `git merge --no-ff`: nothing had happened on the main line, and the merge is there all the same. So it stays as long as something of the side does.
        let no_ff: [&[usize]; 4] = [&[], &[0], &[1], &[0, 2]];
        assert_eq!(left(&no_ff, &["a", "b", "b", "b"]), "0< 1<0 3<0+1");
        assert_eq!(left(&no_ff, &["a", "a", "a", "a"]), "0<");
        // two beginnings, of which one held nothing
        assert_eq!(left(&[&[], &[], &[0, 1]], &["a", "", "a"]), "0<");
    }

    /// The same for thousands of histories that nobody has thought of, against what the words in front of `Left` say.
    #[test]
    fn whatever_the_history_looks_like() {
        let mut dice = 7u64;
        let mut roll = move |n: usize| {
            dice = dice
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (dice >> 33) as usize % n
        };
        for round in 0..20_000 {
            let (n, kinds) = (2 + roll(12), 1 + roll(4));
            let (mut before, mut what) = (Vec::<Vec<usize>>::new(), Vec::new());
            for i in 0..n {
                let mut b: Vec<usize> = Vec::new();
                for _ in 0..[0, 1, 1, 1, 1, 2, 2, 3][roll(8)].min(i) {
                    let p = i - 1 - roll(i.min(4));
                    if !b.contains(&p) {
                        b.push(p);
                    }
                }
                let same = b.first().filter(|_| roll(2) == 0).map(|p| what[*p]);
                what.push(same.unwrap_or_else(|| ["", "a", "b", "c"][roll(kinds)]));
                before.push(b);
            }
            let h = history(before);
            let l = Left::new(&h, |i| what[i], "", |_, _| false);
            let old = |a, b| a != b && leads(b, a, &h.before, &h.depth);
            let new = |a, b| a != b && leads(b, a, &l.before, &l.depth);
            let told = || {
                format!(
                    "round {round}: {:?} {what:?} -> {:?} {:?}",
                    h.before, l.by, l.before
                )
            };
            for i in 0..n {
                // whoever looks at the commit that stands for one sees the same
                assert_eq!(l.by[i].map_or("", |p| what[p]), what[i], "{}", told());
                if !l.is_left(i) {
                    continue;
                }
                let b = &l.before[i];
                assert!(b.iter().all(|p| l.is_left(*p)), "{}", told());
                // nothing stays without a reason
                let same = b.first().map_or("", |p| what[*p]) == what[i];
                assert!(b.len() > 1 || !same, "{}", told());
                // what came before what is as it was
                for j in (0..n).filter(|j| l.is_left(*j)) {
                    assert_eq!(old(j, i), new(j, i), "{j} before {i}, {}", told());
                }
                // no side of a merge lies before another one, unless it was so from the beginning
                let by = &l.by;
                let was = |p: usize| h.before[i].iter().filter(move |o| by[**o] == Some(p));
                for (p, q) in b.iter().flat_map(|p| b.iter().map(move |q| (*p, *q))) {
                    let so = was(p).any(|x| was(q).any(|y| old(*x, *y)));
                    assert!(!new(p, q) || so, "{p} before {q} in {i}, {}", told());
                }
            }
        }
    }

    #[test]
    fn a_commit_keeps_every_byte_but_the_ones_that_are_wrong_now() {
        let old = b"tree 1\nparent 2\nparent 3\nauthor A  <a@b> 1 +0000\ncommitter  <> 2 -0030\nencoding ISO-8859-1\nmergetag object 3\n type commit\n tag x\n \n -----BEGIN PGP SIGNATURE-----\n x\nodd: header\ngpgsig -----BEGIN PGP SIGNATURE-----\n \n abc\n -----END PGP SIGNATURE-----\n\nf\xfcnf\n\ngpgsig is only a word here\n no newline";
        let (new, signed) = commit(old, "9", ["8"].into_iter());
        let want = b"tree 9\nparent 8\nauthor A  <a@b> 1 +0000\ncommitter  <> 2 -0030\nencoding ISO-8859-1\nodd: header\n\nf\xfcnf\n\ngpgsig is only a word here\n no newline";
        assert!(signed && new == want, "{}", String::from_utf8_lossy(&new));
        // one without a text, and without anything before it
        let (new, signed) = commit(b"tree 1\nauthor A <a> 1 +0000\n\n", "2", [].into_iter());
        assert!(!signed && new == b"tree 2\nauthor A <a> 1 +0000\n\n");
    }

    #[test]
    fn a_tag_loses_only_its_signature() {
        let head = "type commit\ntag v1\ntagger A <a> 1 +0000\n\n";
        for (text, rest, is) in [
            ("one\n", "one\n", false),
            (
                "one\n-----BEGIN PGP SIGNATURE-----\nx\n-----END PGP SIGNATURE-----\n",
                "one\n",
                true,
            ),
            ("one\n-----BEGIN SSH SIGNATURE-----\nx\n", "one\n", true),
            // somebody quotes one, and the last one is the real one
            (
                "-----BEGIN PGP SIGNATURE-----\nold\n-----BEGIN SSH SIGNATURE-----\nx\n",
                "-----BEGIN PGP SIGNATURE-----\nold\n",
                true,
            ),
        ] {
            let (new, signed) = tag(format!("object 1\n{head}{text}").as_bytes(), "2");
            assert_eq!(
                String::from_utf8(new).unwrap(),
                format!("object 2\n{head}{rest}")
            );
            assert_eq!(signed, is, "{text}");
        }
    }

    #[test]
    fn a_line_for_the_shell() {
        assert_eq!(
            word("refs/heads/main:refs/heads/a-b_c"),
            "refs/heads/main:refs/heads/a-b_c"
        );
        assert_eq!(word("it's $(here)"), r"'it'\''s $(here)'");
    }
}
