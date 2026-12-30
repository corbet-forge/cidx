//! Renaming: a locked folder gets another place in its repository.
//!
//! Its number, its key and its blocks stay; at the forge only the head changes, which names the place. On a computer the open folder is moved as a
//! whole, unsaved work and folders locked inside it included: here at once for whoever renames, for everybody else with their next `cflk open`.
//! What is locked inside it hangs on it (`Where`) and needs nothing of its own, so it does not matter whether somebody may change that too.
//!
//! A folder on its way is written down in its memo first. Every step after that can be done twice, so the next command finishes what was killed. The
//! new place is on the ignore list before anything lies there, so the repository around it never sees the open files. The old place stays on it: a
//! program that still knows the old name may save a file there again, and that must not be committed openly by accident.

use crate::{
    copies::spot,
    ending::still_locked,
    git::{self, lies},
    keys::KeyServer,
    memo::{Laying, Moving, Where},
    outer::Outer,
    place::{mark, no_empty_folders, no_link_on, on_disk, rename_beside},
    store::check_place,
    unit::{beneath, Unit},
};
use anyhow::{bail, ensure, Context, Result};
use std::{collections::BTreeSet, io::ErrorKind, path::Path};

impl Outer {
    /// `cflk move`: here, and then at the forge. Gives the old and the new place.
    pub fn rename(&self, keys: &dyn KeyServer, from: &Path, to: &Path) -> Result<(String, String)> {
        let _one = self.opening()?;
        let (from, mut to) = (self.place_of(from)?, self.place_of(to)?);
        let u = self.units()?.into_iter().find(|u| u.place == from);
        let u = u.with_context(|| format!("{from} is not locked, or not open here"))?;
        // into a folder that is there already, as `mv` does it; unless that is the locked folder itself, moved by hand before
        if self.top.join(&to).is_dir() && !points_to(&self.top.join(&to), &u) {
            to = format!("{to}/{}", u.name());
        }
        // Where that one is to go comes first: it may be into this very folder, and then each would lie in the other.
        if let Some(o) = self.holder(&to)?.filter(|o| o.id != u.id) {
            ensure!(
                o.memo()?.wanted.is_none(),
                "somebody has renamed {}; first `cflk open`, which takes that over",
                o.place
            );
        }
        self.carry(&u, &to, self.where_is(&to, &u.id)?, true)?;
        self.tell(keys)?;
        // somebody else may have been faster at the forge, and then their name counts
        let now = self.units()?.into_iter().find(|n| n.id == u.id);
        ensure!(
            now.is_some_and(|n| n.memo().is_ok_and(|m| m.wanted.is_none())),
            "somebody else has renamed {from} in this moment; `cflk open` takes their name over"
        );
        Ok((from, to))
    }

    /// For somebody who misses it: where it lies now, because it was moved by hand, alone or with the folder around it (`git mv`, a file manager), and what to do
    /// then. And whether that is certain: a folder is known by its pointer, a single file only by its name and what is in it. Nothing when git may have taken it
    /// away. To be asked only when nothing lies at its place: git looks through everything for it.
    pub fn moved_by_hand(&self, u: &Unit) -> Result<Option<(String, bool)>> {
        let units = self.units()?;
        // one that lies in a folder which is gone: that one comes first, and this one goes along
        for o in units.iter().filter(|o| beneath(&u.place, &o.place)) {
            if !points_to(&o.way(), o) && self.found(o, &units)?.is_some() {
                return Ok(Some((format!("it went along with {}", o.place), true)));
            }
        }
        let Some((to, certain)) = self.found(u, &units)? else {
            return Ok(None);
        };
        let how = format!("`cflk move {} {to}`", u.place);
        let said = match (u.file, certain) {
            (false, _) => {
                format!("it lies at {to} now; when it was moved there by hand, {how} tells everybody. When that is only a copy, take it away, then `cflk open` brings this one back")
            }
            (_, true) => format!("the same file lies at {to}; when it was moved there by hand, {how} tells everybody. When that is only a copy, give it another name, then `cflk open` brings this one back"),
            _ => format!("a file of the same name lies at {to}, but not as it was saved last. When that is the one, move it back by hand, then {how}; otherwise `cflk open` brings this one back"),
        };
        Ok(Some((said, certain)))
    }

    /// Where something that is known to no repository here is this locked folder, or has the name of this file. Nothing when there are several.
    fn found(&self, u: &Unit, units: &[Unit]) -> Result<Option<(String, bool)>> {
        let mut all = vec![(String::new(), self.git.clone())];
        for o in units.iter().filter(|o| !o.file && o.id != u.id) {
            if o.way().is_dir() {
                all.push((format!("{}/", o.place), o.open()?));
            }
        }
        let (mut found, mut seen) = (BTreeSet::new(), BTreeSet::new());
        for (over, g) in all {
            let ask = ["ls-files", "--others", "--exclude-standard", "-z"];
            let list = g.bytes(&ask, None)?;
            // a place is always UTF-8
            let names = list
                .split(|b| *b == 0)
                .filter_map(|n| std::str::from_utf8(n).ok());
            for n in names.filter(|n| !n.is_empty()) {
                let place = format!("{over}{n}");
                if u.file {
                    if place.rsplit('/').next() == Some(u.name()) {
                        found.insert(place);
                    }
                    continue;
                }
                // git names a folder with a pointer that still fits as one, and everything in one whose pointer leads nowhere now
                for (i, _) in place.match_indices('/') {
                    let dir = &place[..i];
                    if seen.insert(dir.to_string()) && points_to(&self.top.join(dir), u) {
                        found.insert(dir.to_string());
                    }
                }
            }
        }
        let one = found.pop_first().filter(|_| found.is_empty());
        let Some(at) = one else {
            return Ok(None);
        };
        if !u.file {
            return Ok(Some((at, true)));
        }
        let there = self.top.join(&at);
        if !is_file(&there)? {
            return Ok(None);
        }
        Ok(Some((at, same(u, &there)?)))
    }

    /// Names that somebody else has given: the folders go there on this computer too. Gives what could not be done; everything else goes on as it is.
    pub fn take_over(&self) -> Result<Vec<String>> {
        let mut failed = Vec::new();
        for id in self.units()?.into_iter().map(|u| u.id) {
            // read anew each time: it may have gone along with the folder around it
            let Some(u) = self.units()?.into_iter().find(|u| u.id == id) else {
                continue;
            };
            let Some(at) = u.memo()?.wanted else {
                continue;
            };
            let to = self.place_at(&at)?;
            let done = if to == u.place {
                u.change(|m| (m.at, m.wanted) = (at, None))
            } else if let Some(in_it) = self.ring(&u, &at)? {
                failed.push(format!("{0}: somebody has put it into {in_it}, which lies in it here. `cflk move {in_it} <another place>` parts the two; then `cflk open` again", u.place));
                continue;
            } else {
                let done = self.carry(&u, &to, at, false);
                done.map(|()| eprintln!("{}: somebody has renamed it, it is {to} now", u.place))
            };
            if let Err(e) = done {
                failed.push(format!(
                    "{}: somebody has renamed it to {to}: {e:#}",
                    u.place
                ));
            }
        }
        Ok(failed)
    }

    /// Two people have put two folders into each other at the same moment: this one shall go into one that lies in it here. Gives the place of that.
    fn ring(&self, u: &Unit, at: &Where) -> Result<Option<String>> {
        let within = self.within(u)?.into_iter();
        let mut it = within.filter(|i| at.inside.as_ref() == Some(&i.id));
        Ok(it.next().map(|i| i.place))
    }

    fn carry(&self, u: &Unit, to: &str, at: Where, own: bool) -> Result<()> {
        let from = &u.place;
        still_locked(u)?;
        check_place(to)?;
        ensure!(from != to, "{to} is where it lies already");
        ensure!(!beneath(to, from), "{from} cannot be moved into itself");
        // its name also stands in its own versions
        ensure!(
            !u.file || to.rsplit('/').next() == Some(u.name()),
            "{from}: a single locked file can be moved to another folder, but not get another name yet; a folder can"
        );
        // nobody may be at work in it: a save that finds the files gone in the middle would take them for deleted
        let mut held = Vec::new();
        for i in std::iter::once(u).chain(&self.within(u)?) {
            let (memo, p) = (i.memo()?, &i.place);
            ensure!(
                !memo.locking,
                "{p} is not locked completely; `cflk lock {p}` once more finishes it"
            );
            ensure!(
                memo.laying == Laying::Over,
                "{p} was not opened completely; `cflk open` goes on with it"
            );
            held.push((i.making()?, i.work(false)?));
        }
        let _one = self.alone()?;
        // Also when that one's files are missing at the moment: what lies there would be saved with its key. It also happens to people who do nothing wrong:
        // nobody sees the place of a folder that he has no right to.
        ensure!(
            !self.all()?.iter().any(|o| o.id != u.id && o.place == to),
            "{to} is the place of another locked file or folder; `cflk move` can give one of the two another one"
        );
        let new = self.top.join(to);
        no_link_on(&self.top, Path::new(to))?;
        // Moved there by hand before: a folder says that by its pointer, a single file by what is in it. Another file of that name must not be taken for it, it would
        // be its next version, for everybody.
        let by_hand = own
            && (points_to(&new, u) || (u.file && is_file(&new)? && same(u, &new)?))
            && nothing_at(&u.way())?;
        if own && !by_hand && !lies(&u.way())? {
            let other = u.file && is_file(&new)?;
            let but = if other {
                format!(", and at {to} lies something else than was saved last. When that is the one, move it back by hand, then use `cflk move`; otherwise")
            } else {
                ";".into()
            };
            bail!("nothing of {from} lies here any more{but} `cflk open` brings it back");
        }
        ensure!(
            by_hand || !lies(&new)?,
            "something lies at {to} already; it was left alone"
        );
        for around in self.all_around(to, &u.id)? {
            if by_hand {
                around.take_back()?;
            }
            let (it, _) = around.called();
            ensure!(!around.holds()?, "{it} has files of its own at {to}");
        }
        let old = u.way();
        let is = number(if by_hand { &new } else { &old })?;
        u.change(|m| m.moving = Some(Moving { to: at, own, is }))?;
        self.go(u)
    }

    /// From the note in the memo on; every step can be done twice.
    fn go(&self, u: &Unit) -> Result<()> {
        let Some(m) = u.memo()?.moving else {
            return Ok(());
        };
        let to = self.place_at(&m.to)?;
        let (old, new) = (u.way(), u.top.join(&to));
        let done = (|| {
            ensure!(self.hide(&to, u.file, &u.id)?, "a .gitignore of the repository brings {to} back in, so its open content could be committed there by accident");
            let (here, there) = (number(&old)?, number(&new)?);
            // An editor puts a new file in the place of the old one, so only a folder is always the same; and that one can be known by its pointer.
            let ours = |n: Option<(u64, u64)>, p: &Path| {
                n.is_some() && (n == m.is || u.file || points_to(p, u))
            };
            // There already: killed after this step, or moved by hand before.
            if m.is.is_none()
                || (there.is_some() && there == m.is)
                || (here.is_none() && ours(there, &new))
            {
                return Ok(());
            }
            ensure!(
                there.is_none(),
                "something lies at {to} already; it was left alone"
            );
            if !ours(here, &old) {
                return Ok(()); // it lies nowhere, and `cflk open` lays it out at the new place
            }
            std::fs::create_dir_all(new.parent().context("no folder")?)?;
            match rename_beside(&old, &new) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                    bail!("something lies at {to} already; it was left alone")
                }
                // A disk that cannot do that. A file gets a second name and loses the first; a folder may be renamed as it is, because it can take the place
                // of an empty folder only, never of one that holds something.
                Err(_) if u.file => {
                    std::fs::hard_link(&old, &new).with_context(|| format!("this disk cannot rename a file without the danger of writing over another one; move it by hand to {to}"))?;
                    Ok(std::fs::remove_file(&old)?)
                }
                Err(_) => {
                    ensure!(
                        !lies(&new)?,
                        "something lies at {to} already; it was left alone"
                    );
                    std::fs::rename(&old, &new).with_context(|| new.display().to_string())
                }
            }
        })();
        if let Err(e) = done {
            // Nothing has moved, and everything goes on at the old place. The line in the ignore list stays: hiding too much only leaves something out of
            // the next commit, hiding too little cannot be taken back.
            u.change(|n| n.moving = None)?;
            return Err(e.context(format!("{} was not renamed", u.place)));
        }
        // the disk has it there before the memo says so; it may be another disk than that of the memo
        on_disk(new.parent().context("no folder")?)?;
        u.change(|n| {
            n.former.retain(|f| *f != to && *f != u.place);
            if u.place != to {
                n.former.push(u.place.clone());
            }
            n.renamed |= m.own;
            (n.at, n.wanted, n.moving) = (m.to, None, None);
        })?;
        if !m.own {
            // as git does it when files go; whoever moves something himself sees what is left
            no_empty_folders(&old, &u.top);
        }
        // From here on it lies at its new place, and with it whatever is locked in it.
        for i in self.all()? {
            if i.id == u.id || beneath(&i.place, &to) {
                self.refit(&i)?;
                i.change(|n| n.renamed |= m.own)?;
            }
        }
        Ok(())
    }

    fn refit(&self, u: &Unit) -> Result<()> {
        if u.way().is_dir() {
            u.point()?;
        }
        self.fit(u)?;
        u.change(|m| m.top = self.way_here())
    }

    /// The way from `.git` to this working copy, as the memo has it.
    pub fn way_here(&self) -> String {
        let way = git::relative(&self.common, &self.top);
        way.to_string_lossy().into()
    }

    /// Finishes what was killed in the middle of a renaming, and makes the pointers in the folders fit again when the whole working copy lies elsewhere since
    /// (`git worktree move`): until then git does not work in there. It is asked at the start of every command, so it costs nothing when there is nothing to do,
    /// and what cannot be finished is told but stops only what concerns that folder.
    pub fn settle(&self) -> Result<()> {
        let top = self.way_here();
        let open = |u: &Unit| -> Result<(bool, bool)> {
            let m = u.memo()?;
            let laid = m.head.turn > 0 && m.laying == Laying::Over && !m.locking;
            let fits = m.fitted == u.place && m.top == top;
            Ok((m.moving.is_some(), laid && !fits))
        };
        let (mut any, mut ended) = (false, false);
        for u in self.all()? {
            let (moving, unfit) = open(&u)?;
            any |= moving || unfit;
            let m = u.memo()?;
            ended |= m.head.ended || m.ending;
        }
        // A pull may have brought the ordinary folder; and what was killed in the middle of that goes on. Not while a `cflk unlock` is at work here: it holds this lock, and
        // when it saves something, git asks the guard, which comes by here too and would wait for it for ever. And only when there is something to do: every command comes by here,
        // and a `cflk open` that starts in the same moment would be told that another one is at work.
        if ended {
            if let Ok(_one) = self.opening() {
                if let Err(e) = self.let_go_ended(false) {
                    eprintln!("cflk: {e:#}");
                }
            }
        }
        if !any {
            return Ok(());
        }
        let _one = self.alone()?;
        for id in self.all()?.into_iter().map(|u| u.id) {
            let Some(u) = self.all()?.into_iter().find(|u| u.id == id) else {
                continue;
            };
            let done = match open(&u)? {
                (true, _) => self.go(&u),
                (_, true) => self.refit(&u),
                _ => Ok(()),
            };
            if let Err(e) = done {
                eprintln!("cflk: {e:#}");
            }
        }
        Ok(())
    }

    /// Says when something lies at a former place.
    pub fn strays(&self) -> Result<()> {
        let units = self.units()?;
        for u in &units {
            for f in u.memo()?.former {
                if !lies(&self.top.join(&f))? || units.iter().any(|u| u.place == f) {
                    continue;
                }
                let around = self.around(&f, &u.id)?;
                // an older version of the repository around it, from before the locking
                if around.holds()? {
                    continue;
                }
                // whoever wants an ordinary folder there from now on takes the line out, and this is over
                let line = git::exclude_line(&around.inside);
                let list = git::read_or_empty(&around.list())?;
                if list.split(|b| *b == b'\n').any(|l| l == line.as_bytes()) {
                    eprintln!("cflk: WARNING: something lies at {f}, where {} lay before it was renamed. Perhaps a program that still had the old name has saved it there. It is locked by nobody, and the repository around it does not see it: move it to where it belongs. (If {f} is to be an ordinary place from now on: take the line {line} out of {})", u.place, around.list().display());
                }
            }
        }
        Ok(())
    }
}

/// Of the disk, and of what lies there; none when nothing does.
fn number(p: &Path) -> Result<Option<(u64, u64)>> {
    Ok(mark(p)?.map(|m| (m.disk, m.number)))
}

/// Whether this file is what was saved last of a single locked one. Git compares them by the rules of the locked one: a big file with its note.
fn same(u: &Unit, file: &Path) -> Result<bool> {
    let mut g = u.git.on(file.parent().context("no folder")?);
    g.env.push(("GIT_OPTIONAL_LOCKS".into(), "0".into()));
    g.yes(&["diff", "--quiet", "--no-ext-diff", "HEAD", "--", u.name()])
}

/// Nothing, or an empty folder, which goes now: `cflk git` makes one for git to work in.
fn nothing_at(p: &Path) -> Result<bool> {
    Ok(!lies(p)? || std::fs::remove_dir(p).is_ok())
}

fn is_file(p: &Path) -> Result<bool> {
    Ok(git::what_lies(p)?.is_some_and(|m| m.is_file()))
}

/// Whether this folder is the locked one: its pointer names the number, also when it was moved by hand and the way in it no longer fits. And the working copy: the
/// same folder out of another one may be older or newer, and would be taken for somebody's changes here.
fn points_to(folder: &Path, u: &Unit) -> bool {
    let text = std::fs::read_to_string(folder.join(".git")).unwrap_or_default();
    let named = |way: &Path| spot(way).map(|s| (s.id, s.of));
    let there = text.strip_prefix("gitdir: ").map(|t| t.trim_end().as_ref());
    !u.file && there.is_some_and(|t| named(t).is_some_and(|n| Some(n) == named(&u.git.dir)))
}
