//! A locked folder becomes an ordinary one again (`cflk unlock`), for everybody.
//!
//! Its last state at the forge says so (`Head::ended`), and nothing more can be saved in it after that. The files go into the repository around it as they lie; its older
//! versions stay locked at the forge, and nothing is deleted anywhere. Only what kept the folder apart on a computer goes: the pointer, the lines in the ignore list,
//! and its place among the open ones.
//!
//! When that happens is the only thing that takes care. On the computer where somebody unlocks it: at once, and its files go into the list of what is around it. On all
//! others the files that lie there are still hidden, and git writes over hidden files without asking. So `cflk open` takes them away first, which it does only when all of
//! them are saved and the ordinary folder is there to come. Whoever has something in there that is not saved gives the same command as the one who unlocked it: then his
//! files go into the list of his repository, and git joins both when he pulls. A folder that lies in a locked one is joined by `cflk`, which writes over nothing.

use crate::{
    copies,
    exchange::Journal,
    git::{self, Repo},
    guard::pointed_at,
    join::{own_list, with_own_list},
    keys::KeyServer,
    lfs,
    memo::Memo,
    outer::{Around, Outer},
    unit::{all_seen, list, names, unseen, Look, Unit},
};
use anyhow::{ensure, Context, Result};
use std::{
    collections::BTreeSet,
    ffi::OsString,
    path::{Path, PathBuf},
};

/// For whoever has something in it that is not saved.
pub const ENDED: &str = "somebody has made an ordinary one of it again (`cflk unlock`), and nothing more is saved in it this way. The same command here too, then `git commit` and `git pull`: so git joins what is new here with that";

impl Outer {
    /// `cflk unlock`. Gives its place, and what to do next.
    pub fn unlock(&self, keys: &dyn KeyServer, path: &Path) -> Result<(String, String)> {
        let _one = self.opening()?;
        let place = self.place_of(path)?;
        let u = self.all()?.into_iter().find(|u| u.place == place);
        let u = u.with_context(|| format!("{place} is not locked, or not open here"))?;
        let around = self.around(&place, &u.id)?;
        let git = format!("cflk git {place}");
        all_seen(&u.open()?, &[], &git).with_context(|| place.clone())?;
        if u.memo()?.head.turn == 0 {
            // Locking it broke off, or is still on its way. Killed in the moment in which the forge had just got it, this computer does not know that; then everybody else could
            // open a locked folder there while an ordinary one lies here. So the forge is asked, and before that nothing of ours may still be sending: `making` is a `cflk lock`,
            // `alone` a git that has outlived one.
            let _making = u.making()?;
            drop(u.alone()?);
            let there = self.store.fetch(&u.id).with_context(|| format!("{place} is not locked completely, and only the forge knows whether something of it has arrived"))?;
            ensure!(there.is_none(), "{place} has arrived at the forge, only this computer has not finished it: first `cflk lock {place}`, then this again");
            // so nobody else has to hear of this
            u.change(|m| m.ending = true)?;
            self.let_go(&u)?;
            return Ok((place, "Nothing of it was at the forge yet".into()));
        }
        if around.holds()? {
            self.brought(keys, [&u])?;
            if self.is_over(&u.id) {
                return Ok((
                    place,
                    "Somebody was faster, and its files are here already".into(),
                ));
            }
        }
        if around.unit.is_none() && !lfs::tracked(&u.open()?)?.is_empty() {
            let known = around.git.get("filter.lfs.clean")?.unwrap_or_default();
            ensure!(
                !known.is_empty(),
                "{place} has big files, and git-lfs is not set up here: first `git lfs install`"
            );
            // it has a hook of its own in each repository; without that a push would send only the notes of them
            let hook = around.git.out(&["lfs", "update"]);
            hook.with_context(|| {
                format!("{place} has big files, and git-lfs cannot get ready here to send them")
            })?;
        }
        if around.unit.is_none() {
            // for `stands`: also the branches of others that nobody has fetched here yet
            around.fetch_only(self.store.remote()?, "*")?;
        }
        for round in 0.. {
            ensure!(
                round < 20,
                "others save in {place} all the time; try again later"
            );
            // Before anything is sent: killed after that, the next command goes on as whoever unlocks it, and not as somebody who has to wait. And when somebody else has
            // done it already, `save` joins his last state with what is new here, and keeps it here.
            u.change(|m| m.ending = true)?;
            let done = (|| {
                u.save(keys, self, "Save")?;
                // The repository around it takes the files as they lie here. The note of a big one would name a file there that nobody has.
                let missing = u.fill(keys, Some(""))?;
                ensure!(
                    missing == 0,
                    "{place}: not every big file could be fetched, so it stays locked"
                );
                Ok(u.memo()?.head.ended || u.end_for_all(keys, around.stands()?)?)
            })();
            if matches!(done, Ok(true)) {
                break;
            }
            u.change(|m| m.ending = false)?;
            done?;
            u.bring(keys, None)?; // somebody has saved something in this moment, that belongs to it too
        }
        self.let_go(&u)?;
        self.tell(keys)?;
        let (it, _) = around.called();
        let next = match &around.unit {
            Some(_) => format!("It belongs to {it} from now on: `cflk save` sends that"),
            None => format!("Its files are noted for the next `git commit`, and after `git push` the others get them with `cflk open` and then `git pull`. Its older versions stay locked: `cflk git cflk/{} log`", u.id),
        };
        Ok((place, next))
    }

    /// The locked history of one that is an ordinary one again: only the history, no file of it is laid out anywhere.
    pub fn older(&self, keys: impl Fn() -> Result<Box<dyn KeyServer>>, id: &str) -> Result<Repo> {
        let memo = Memo::read(&self.home.join(id))?.filter(|m| m.over);
        let mut memo = memo.with_context(|| {
            format!("cflk/{id} is not the number of a folder that was unlocked; for a locked one: `cflk git <folder>`")
        })?;
        if !git::lies(&self.home.join(id).join("git"))? {
            // unlocked before it was ever open here
            let _one = self.opening()?;
            (memo.commit, memo.head.turn) = (String::new(), 0);
            Unit::create(self, memo)?;
        }
        let u = self.ended()?.into_iter().find(|u| u.id == id);
        let u = u.context("it is gone")?;
        u.bring(keys()?.as_ref(), None)?;
        let git = u.git.clone();
        git.out(&["config", "--replace-all", "core.bare", "true"])?; // it has no files any more, and the folder somebody stands in is none of its own
        let head = u.memo()?.head;
        if let Some(tip) = head.refs.get(&format!("refs/heads/{}", head.branch)) {
            git.out(&["update-ref", "--no-deref", "HEAD", tip])?;
        }
        Ok(git)
    }

    /// Those that are ordinary ones again here. Nothing of them lies here but their history.
    pub fn ended(&self) -> Result<Vec<Unit>> {
        let all = copies::read(&self.common, &self.home, &self.store, true, |_| {
            self.top.clone()
        })?;
        Ok(all.into_iter().map(|(u, _)| u).collect())
    }

    /// Whether this is an ordinary one again here, or becomes one in this moment.
    pub fn is_over(&self, id: &str) -> bool {
        let memo = Memo::read(&self.home.join(id));
        memo.is_ok_and(|m| m.is_some_and(|m| m.over || m.ending))
    }

    /// Whether what is around it will bring its files, or whether they went into a locked folder that is not open here. Then they stay hidden: that one has them locked.
    pub fn comes_back(&self, u: &Unit) -> Result<bool> {
        let at = u.memo()?.at;
        Ok(at.inside.is_none() || u.around_is_open(&at)?)
    }

    /// What is around these holds them openly too. Either it was switched to an old version, or somebody has unlocked them and git has brought the ordinary ones
    /// already. The forge knows which, and those that were unlocked are let go.
    pub fn brought<'a>(
        &self,
        keys: &dyn KeyServer,
        these: impl IntoIterator<Item = &'a Unit>,
    ) -> Result<()> {
        for u in these {
            u.bring(keys, None)?;
        }
        self.let_go_ended(false).map(drop)
    }

    /// Takes away here what keeps ended folders apart, where the time has come for that. `open`: only a person's own `cflk open` may take files away. What it gives back is said to
    /// him at the end: which ones have to wait because the forge could not be asked. Without a word he would pull next, and git would refuse that for the files that still lie here.
    pub fn let_go_ended(&self, open: bool) -> Result<Vec<String>> {
        let (mut asked, mut waiting) = (None, Vec::new());
        for u in self.units()? {
            let memo = u.memo()?;
            if memo.ending && !memo.head.ended {
                u.change(|m| m.ending = false)?; // killed before the forge had it: it is locked as before, and the guard has to know that
            }
            if !memo.head.ended || !self.comes_back(&u)? {
                continue;
            }
            let around = self.around(&u.place, &u.id)?;
            let mut more = String::new();
            if memo.ending {
                // it was unlocked here, and killed in the middle of that
            } else if around.holds_files()? {
                // git has brought the ordinary one already. What was saved here and refused at the forge is in none of the two
                let look = u.look()?;
                if let (true, Some(b)) = (look.unsent(), &look.branch) {
                    more = format!(". What was saved here and never came to the forge is not in it: `cflk git cflk/{} log {b}`", u.id);
                }
            } else {
                if !open {
                    continue;
                }
                u.mend()?;
                if !u.may_go(&u.look()?)? {
                    continue;
                }
                // Also when another working copy of this repository has let go of it already, and has perhaps committed the ordinary one: that may go away again there, and until the
                // forge has it, the files here are the only open ones.
                let newest = match &around.unit {
                    Some(_) => around.newest_known()?,
                    None => {
                        let forge = self.store.remote()?;
                        match asked.get_or_insert_with(|| around.fetch(forge)) {
                            Ok(all) => all.clone(),
                            // The line was there a moment ago, so mostly it is a lock that a killed `git fetch` has left behind, or another one is at work; git says which. The next
                            // `cflk open` asks again.
                            Err(e) => {
                                waiting.push(format!("{}: somebody has unlocked it, but whether the ordinary one is at the forge could not be asked, so it stays as it is until the next `cflk open`: {e:#}", u.place));
                                continue;
                            }
                        }
                    }
                };
                if !around.comes(&newest, &memo.head.before)? {
                    continue;
                }
                // Also in a locked folder, which `cflk` itself joins: as new files on both sides, all that has changed since would have to be decided by hand.
                if !u.clear()? {
                    // somebody has gone on writing while the forge was asked, or git does not see by itself that something was changed
                    waiting.push(format!("{}: {ENDED}", u.place));
                    continue;
                }
                if around.unit.is_none() {
                    more = "; its files come with the next `git pull`".into();
                }
            }
            self.let_go(&u)?;
            eprintln!(
                "cflk: {} is an ordinary one again, somebody has unlocked it{more}",
                u.place
            );
        }
        Ok(waiting)
    }

    /// Every step can be done twice: killed in between, the next command does it again.
    fn let_go(&self, u: &Unit) -> Result<()> {
        let around = self.around(&u.place, &u.id)?;
        let one = self.alone()?;
        // What is locked in it stays locked, and hangs on what lies around it from now on. It is hidden there first.
        for i in self.within(u)? {
            let at = self.where_is(&i.place, &u.id)?;
            let own = u.memo()?.ending;
            // not by its memo: that may know already where it belongs from now on, from whoever has unlocked this one
            let now = self.around(&i.place, &i.id)?.unit;
            if now.is_some_and(|(id, _)| id == u.id) {
                self.hide(&i.place, i.file, &u.id)?;
                i.change(|m| (m.at, m.renamed) = (at, m.renamed | own))?;
            }
        }
        if pointed_at(&u.way())?.as_ref() == Some(&u.id) {
            std::fs::remove_file(u.way().join(".git"))?;
        }
        self.show(u, &around)?;
        drop(one);
        if u.memo()?.ending {
            self.hand_over(u, &around)?;
        }
        u.clear_after_rekey(true)?;
        u.change(|m| (m.over, m.ending) = (true, false))?;
        self.need_not_keep()
    }

    /// Takes the lines out of the ignore list that hid it, and where it lay before. Not those that something else needs which is locked beside it.
    fn show(&self, u: &Unit, around: &Around) -> Result<()> {
        let mut lines = BTreeSet::new();
        for place in u.memo()?.former.iter().chain([&u.place]) {
            let a = self.around(place, &u.id)?;
            if a.list() == around.list() {
                lines.extend(git::hiding(&a.inside, u.file));
            }
        }
        for o in self.all()?.iter().filter(|o| o.id != u.id) {
            let a = self.around(&o.place, &o.id)?;
            if a.list() == around.list() {
                let needed = git::hiding(&a.inside, o.file);
                lines.retain(|l| !needed.contains(l));
            }
        }
        let lines: Vec<String> = lines.into_iter().collect();
        git::set_excluded(&around.list(), &lines, false)
    }

    /// Puts its files into the list of what is around it: exactly what was locked, also when an ignore list there names some of it.
    fn hand_over(&self, u: &Unit, around: &Around) -> Result<()> {
        let all = names(&u.ask()?.bytes(&["ls-files", "-z"], None)?);
        // from the top of what is around it; the place of a single file ends with its name
        let over: PathBuf = match u.file {
            true => Path::new(&around.inside)
                .parent()
                .map(PathBuf::from)
                .unwrap_or_default(),
            false => (&around.inside).into(),
        };
        let all: Vec<OsString> = all.iter().map(|n| over.join(n).into()).collect();
        if let Some((id, place)) = &around.unit {
            let o = self.units()?.into_iter().find(|o| o.id == *id);
            let o = o.with_context(|| format!("{place} is not open here any more"))?;
            let _work = o.work(true)?;
            return o.commit(self, &o.look()?, "Save", &all).map(drop);
        }
        let there: Vec<&std::ffi::OsStr> = all.iter().map(|n| n.as_os_str()).collect();
        let how = [
            "update-index",
            "--add",
            "--remove",
            "--replace",
            "-z",
            "--stdin",
        ];
        around.git.feed(&how, &list(&there)).with_context(|| {
            format!(
                "{} is no longer locked, but git does not take its files; `git add -f {}`",
                u.place, u.place
            )
        })
    }
}

impl Unit {
    /// Whether nothing would be lost if its files went from here. `Look::clean` is what git says, and a file of which it says nothing may have been changed.
    fn may_go(&self, look: &Look) -> Result<bool> {
        if !look.clean() {
            return Ok(false);
        }
        for n in unseen(&self.open()?, &[])? {
            if self.lies_here(&n)?.is_some() {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Whether every file that lies here is what was saved last. Each of them is read once more for that, by a list of its own that knows none of them yet. The one of this folder knows a file
    /// again by its size and its time, and a program may give it its old time back after it was changed; and of some git may have been told to say nothing at all.
    fn all_saved(&self) -> Result<bool> {
        let g = self.open()?;
        let by = with_own_list(&g)?;
        by.out(&["read-tree", "HEAD"])?;
        // what does not lie here is no loss
        let saved = self.look_by(&by)?.written.is_empty();
        git::away(&own_list(&g))?;
        Ok(saved)
    }

    /// Takes away all of its files that lie here as they were saved last. What somebody writes meanwhile stays. False: something in here is not saved, and nothing has happened.
    fn clear(&self) -> Result<bool> {
        let _work = self.work(true)?;
        // The marks first, then the look: what is written after a mark was taken is seen by the look, or by `exchange`. The other way round a file that was written in between would
        // have the mark of a saved one, and go for good.
        let mut here = Vec::new();
        for n in names(&self.open()?.bytes(&["ls-files", "-z"], None)?) {
            here.extend(self.lies_here(&n)?.map(|m| (n, m)));
        }
        if !self.may_go(&self.look()?)? || !self.all_saved()? {
            return Ok(false);
        }
        let mut j = Journal::default();
        for (n, m) in here {
            j.steps.push(self.step(j.steps.len(), &n, Some(m), None)?);
        }
        self.begin(&j)?;
        for s in &j.steps {
            self.exchange(s)?;
        }
        self.end(&j)?;
        Ok(true)
    }
}

/// What to say about one that has ended and still waits here.
pub fn waits(outer: &Outer, u: &Unit, look: &Look) -> Result<Option<&'static str>> {
    Ok(match u.memo()?.head.ended {
        false => None,
        true if !outer.comes_back(u)? => Some("somebody has unlocked it into the locked folder around it, which is not open here; so nothing new comes here any more"),
        true if !u.may_go(look)? => Some(ENDED),
        true => Some("somebody has unlocked it; as soon as the ordinary one is at the forge, `cflk open` and then `git pull` bring it"),
    })
}

/// Refuses what no longer makes sense.
pub fn still_locked(u: &Unit) -> Result<()> {
    ensure!(!u.memo()?.head.ended, "{}: {ENDED}", u.place);
    Ok(())
}
