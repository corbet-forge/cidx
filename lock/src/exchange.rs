//! Many files get into their place, and a death in the middle must not leave anything that looks like somebody's work.
//!
//! The new files lie beside it, whole. Before the first one moves it is written down which file lies where and which one comes there: by its number on the disk,
//! its size and its time, so each is known again wherever it lies (`Journal`). After a death that is enough: what is exactly one of ours goes, the very file that
//! lay there before comes back, and everything else was written by somebody meanwhile and stays. Nothing is compared by its content, so no rule for line ends or
//! big files matters, and neither does what somebody has committed since.

use crate::{
    git::{self, away, lies, Repo},
    join::Joins,
    place::{
        between, is_free, keep, lay_beside, make_way, mark, no_empty_folders, on_disk, put, swap,
        take_out, Mark,
    },
    unit::{names, shown, Unit},
};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    ffi::{OsStr, OsString},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

/// One file: what lies in its place, and what comes there. None: nothing.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Step {
    pub name: OsString,
    /// Under this one it lies aside. Not under its own name: that may lead over a link that is one of the files itself, and then to files that are none of ours.
    pub number: usize,
    pub here: Option<Mark>,
    pub comes: Option<Mark>,
}

/// What is about to change its place. Written before the first file moves, and the last thing that goes.
#[derive(Default, Serialize, Deserialize)]
pub struct Journal {
    /// In the order in which it is done.
    pub steps: Vec<Step>,
    /// They only make sense together, so after a death all of them are taken back (join.rs). None: each is good by itself, a film in the place of its note.
    pub joins: Option<Joins>,
}

/// Where a file may lie aside. `ready`: the new one, and after that what it has changed places with. `out`: what was taken away. `back`: what was taken back.
/// There is also `new`, for files that are still being written, with their names.
const PARTS: [&str; 3] = ["ready", "out", "back"];

impl Unit {
    /// Beside the files, so that they only have to be renamed. It is on the ignore list of the folder.
    pub fn aside(&self) -> PathBuf {
        self.tree().join(format!(".cflk-new-{}", self.id))
    }

    fn part(&self, part: &str, s: &Step) -> PathBuf {
        self.aside().join(part).join(s.number.to_string())
    }

    /// What lies aside of this file, but for the new one: what lay in its place, or what somebody has written there since.
    fn lying_aside(&self, s: &Step) -> Result<Vec<(PathBuf, Mark)>> {
        let mut out = Vec::new();
        for p in PARTS.map(|p| self.part(p, s)) {
            let there = mark(&p)?.filter(|m| Some(*m) != s.comes);
            out.extend(there.map(|m| (p, m)));
        }
        Ok(out)
    }

    /// The place aside, empty. What lies there without a journal was only prepared: `work` has put everything else right before.
    pub fn beside(&self) -> Result<PathBuf> {
        let aside = self.aside();
        match std::fs::remove_dir_all(&aside) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                Err(e).with_context(|| aside.display().to_string())
            }
            _ => Ok(aside),
        }
    }

    fn journal_file(&self) -> PathBuf {
        self.at.join("journal.json")
    }

    /// Whether files are on their way at this moment, or were when something died.
    pub fn broke_off(&self) -> Result<bool> {
        lies(&self.journal_file())
    }

    pub fn journal(&self) -> Result<Option<Journal>> {
        if !self.broke_off()? {
            return Ok(None);
        }
        let file = self.journal_file();
        let text = std::fs::read(&file).with_context(|| file.display().to_string())?;
        let journal = serde_json::from_slice(&text);
        journal.with_context(|| format!("{} is damaged", file.display()))
    }

    /// Waits until all of it is on the disk: the files, and the repository, which may lie on another one (`git worktree`).
    pub fn on_disk(&self) -> Result<()> {
        let tree = self.tree();
        on_disk(&tree)?;
        if tree.metadata()?.dev() != self.at.metadata()?.dev() {
            on_disk(&self.at)?;
        }
        Ok(())
    }

    /// A step for a new file that lies there whole: `made`. None: the file goes.
    pub fn step(
        &self,
        number: usize,
        name: &OsStr,
        here: Option<Mark>,
        made: Option<&Path>,
    ) -> Result<Step> {
        let mut s = Step {
            name: name.into(),
            number,
            here,
            comes: None,
        };
        if let Some(made) = made {
            let ready = self.part("ready", &s);
            make_way(&ready)?;
            std::fs::rename(made, &ready).with_context(|| made.display().to_string())?;
            s.comes = mark(&ready)?;
        }
        Ok(s)
    }

    /// From here on a death is noticed. First what the journal speaks of, or half a file would be taken for somebody's after a power cut; then the journal; and
    /// only when that is on the disk too, the first file may move.
    pub fn begin(&self, j: &Journal) -> Result<()> {
        self.on_disk()?;
        git::write_whole(&self.journal_file(), &serde_json::to_vec(j)?)
    }

    /// The first thing on the way to a file that is no folder: a link, which leads elsewhere, or another file.
    pub fn blocked(&self, name: &OsStr) -> Result<Option<PathBuf>> {
        let mut at = self.tree();
        for part in Path::new(name).parent().into_iter().flatten() {
            at.push(part);
            match mark(&at)? {
                None => return Ok(None), // and nothing further on
                Some(m) if !m.is_dir() => return Ok(Some(at)),
                Some(_) => {}
            }
        }
        Ok(None)
    }

    /// What lies at this place in the folder. Behind a link lies something else, and a folder is no file.
    pub fn lies_here(&self, name: &OsStr) -> Result<Option<Mark>> {
        if self.blocked(name)?.is_some() {
            return Ok(None);
        }
        Ok(mark(&self.tree().join(name))?.filter(|m| !m.is_dir()))
    }

    /// Brings one file into its place; what lay there lies aside then. False: somebody has written there since it was looked at, and that stays.
    pub fn exchange(&self, s: &Step) -> Result<bool> {
        between();
        let (tree, at) = (self.tree(), self.tree().join(&s.name));
        let now = self.lies_here(&s.name)?;
        if now != s.here || now.zip(s.here).is_some_and(|(a, b)| !a.untouched(&b)) {
            return Ok(false);
        }
        let (ready, out) = (self.part("ready", s), self.part("out", s));
        let as_before = |p: &Path| Ok(mark(p)? == s.here);
        Ok(match (s.here, s.comes) {
            (Some(_), Some(_)) => swap(&ready, &at, &out, as_before)?,
            (Some(_), None) => {
                let done = take_out(&at, &out, as_before)?;
                no_empty_folders(&at, &tree);
                done
            }
            (None, Some(_)) => put(&ready, &tree, &s.name)?,
            (None, None) => true,
        })
    }

    /// Puts right what a death has left in the middle of this. Every step of it can be done twice, so it may die too.
    pub fn recover(&self) -> Result<()> {
        let Some(j) = self.journal()? else {
            // then nothing has moved yet
            return if lies(&self.aside())? {
                self.beside().map(drop)
            } else {
                Ok(())
            };
        };
        if !self.tree().is_dir() {
            // Taken away, or moved by hand with everything that lies aside in it. It is put right where it lies then, or when it is laid out again.
            return Ok(());
        }
        let g = self.open()?;
        if j.joins
            .as_ref()
            .map_or(Ok(false), |with| with.is_over(&g))?
        {
            return self.end(&j);
        }
        if self.all_gone(&g, &j)? {
            // The next command says so, and `lay_out` goes on from here. With only the files of this journal back in it, all others would count as deleted.
            return Ok(());
        }
        self.undo(&j)?;
        self.forget(&g, &j)
    }

    /// Whether somebody has taken away everything meanwhile, and not only we what is on its way.
    fn all_gone(&self, g: &Repo, j: &Journal) -> Result<bool> {
        let mut ours = BTreeSet::new();
        for s in &j.steps {
            if !self.lying_aside(s)?.is_empty() {
                ours.insert(&s.name);
            }
        }
        let mut missing = false;
        for n in names(&g.bytes(&["ls-files", "-z"], None)?) {
            // not only `lies`: an empty folder may be left in the place of a file
            if self.lies_here(&n)?.is_some() {
                return Ok(false);
            }
            missing |= !ours.contains(&n);
        }
        Ok(missing)
    }

    /// Everything as it was before. Or, when each is good by itself: only what lay in a place comes back, if nothing lies there any more or somebody had saved it
    /// in that very moment.
    fn undo(&self, j: &Journal) -> Result<()> {
        let (tree, all) = (self.tree(), j.joins.is_some());
        let ours = |p: &Path, s: &Step| anyhow::Ok(mark(p)? == s.comes);
        // first what came to where nothing was: it may be a whole folder, in the place of a file that comes back
        for s in j.steps.iter().filter(|s| all && s.here.is_none()) {
            between();
            if s.comes.is_some() && self.lies_here(&s.name)? == s.comes {
                let at = tree.join(&s.name);
                take_out(&at, &self.part("back", s), |p| ours(p, s))?;
                no_empty_folders(&at, &tree);
            }
        }
        for s in j.steps.iter().filter(|s| s.here.is_some()) {
            between();
            // the first one is what lay in its place; none: this one has not moved yet
            let Some((was, m)) = self.lying_aside(s)?.into_iter().next() else {
                continue;
            };
            let old = Some(m) == s.here;
            let at = tree.join(&s.name);
            let free = is_free(&at)?;
            let folder = !free && mark(&at)?.is_some_and(|m| m.is_dir());
            let folder = folder.then(|| at.clone());
            if let Some(p) = self.blocked(&s.name)?.or(folder) {
                // somebody has made that since; what is in no version is laid beside it at the end
                if old {
                    eprintln!("cflk: {}: {} did not come back, because {} is in the way by now; the last version that was saved has it", self.place, shown(&s.name), p.display());
                }
            } else if free {
                put(&was, &tree, &s.name)?;
            } else if (all || !old) && ours(&at, s)? {
                swap(&was, &at, &self.part("back", s), |p| ours(p, s))?;
            }
        }
        Ok(())
    }

    /// Git's list too says nothing of it any more, and then it is over.
    pub fn forget(&self, g: &Repo, j: &Journal) -> Result<()> {
        if let Some(with) = &j.joins {
            with.take_back(g)?;
        }
        self.end(j)
    }

    /// The last step: what lies aside goes. But not what somebody has written: a program that has a file open goes on writing in the old one, and an editor may
    /// have saved in the moment between two of our steps.
    pub fn end(&self, j: &Journal) -> Result<()> {
        for s in &j.steps {
            let at = self.tree().join(&s.name);
            for (was, m) in self.lying_aside(s)? {
                if Some(m) == s.here {
                    continue;
                }
                match self.blocked(&s.name)? {
                    // the same file, with two names for a moment
                    None if mark(&at)?.is_some_and(|there| there.number == m.number) => {}
                    None => keep(&was, &at)?,
                    Some(p) => {
                        let name = at.file_name().context("no name")?;
                        lay_beside(&was, &at, &p.with_file_name(name))?;
                    }
                }
            }
        }
        // First everything is on the disk: without the journal nobody would know after a power cut that a file is missing only because it was on its way.
        self.on_disk()?;
        between();
        self.beside()?;
        between();
        away(&self.journal_file())
    }
}
