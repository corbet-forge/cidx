//! Fetching and pushing: between the open repository and the locked blocks at the forge.

use crate::{
    ending::ENDED,
    git::Repo,
    keys::KeyServer,
    lfs,
    place::on_disk,
    seal,
    store::{beside, check, is_reference, random_hex, Block, Head, Older, Parts, Scratch, PART},
    unit::{split, Unit},
};
use anyhow::{bail, ensure, Context, Result};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{BufReader, Read, Write},
    process::Stdio,
};

/// A block of this size is left alone when smaller ones are packed anew.
const LEAVE: u64 = 32 << 20;

/// One line of `git push`: `from` is a commit or tag here, none deletes `to`.
pub struct Want {
    pub from: Option<String>,
    pub to: String,
    pub force: bool,
}

/// The one refusal that joining the other side's work helps against.
pub const FETCH_FIRST: &str = "fetch first";

/// A state at the forge: its commit, and its head when that was opened.
pub type Seen = (String, Option<Head>);

/// How much of what the forge should have already is looked at once more.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Again {
    /// Nothing: it has what its newest state names.
    Nothing,
    /// Its big files: it is asked for each of them, and gets anew what it has lost.
    Big,
    /// These too, and everything small goes out again in one block.
    All,
}

/// For each reference: done, or why not.
pub type Answers = Vec<(String, Option<String>)>;

impl Unit {
    /// Brings every block that is not here yet into the open repository. Git's own branches are not moved. `there`: the commit the forge has, when
    /// that was asked just now for all folders, and its head, if it was opened already.
    pub fn bring(&self, keys: &dyn KeyServer, there: Option<Seen>) -> Result<Option<Head>> {
        let _one = self.alone()?;
        Ok(self.bring_in(keys, there)?.map(|(_, h)| h))
    }

    pub(crate) fn bring_in(
        &self,
        keys: &dyn KeyServer,
        mut there: Option<Seen>,
    ) -> Result<Option<(String, Head)>> {
        let (place, mut before) = (&self.place, None);
        loop {
            let (commit, head) = match there.take() {
                Some((c, h)) => (Some(c), h),
                None => (self.store.fetch(&self.id)?, None),
            };
            let memo = self.memo()?;
            let Some(commit) = commit else {
                ensure!(
                    memo.head.turn == 0,
                    "the forge no longer has the locked blocks of {place}. `cflk lock {place}` puts them back from here"
                );
                return Ok(None);
            };
            if commit == memo.commit {
                return Ok(Some((commit, memo.head)));
            }
            let head = match head {
                Some(h) => h,
                None => self.store.head(keys, &self.id, &commit)?,
            };
            // The number counts up with every push, so for the same number there is one state only. Anything else means that the forge shows different
            // people different things, or that it was set back to an old copy of itself.
            ensure!(
                head.turn > memo.head.turn,
                "the forge offers {} state of {place} ({}) than was seen before ({}). If it was set back to a backup: `cflk lock {place}` joins both and puts that there",
                if head.turn < memo.head.turn { "an older" } else { "another" },
                head.turn,
                memo.head.turn
            );
            match self.unpack(keys, &commit, &head) {
                Ok(()) => {
                    self.seen(&commit, &head, false)?;
                    self.check_emergency(&head)?;
                    return Ok(Some((commit, head)));
                }
                // somebody may have packed the blocks anew in this moment, and the forge no longer gives the old ones: look again, once per state
                Err(e) if before.as_ref() == Some(&commit) => return Err(e),
                Err(_) => before = Some(commit),
            }
        }
    }

    /// Whoever may change a folder could also put an emergency key of their own in place of the right one; that must not go unnoticed.
    fn check_emergency(&self, head: &Head) -> Result<()> {
        let mine = crate::git::emergency_keys()?;
        if !mine.is_empty() && !head.emergency.iter().all(|e| mine.contains(e)) {
            eprintln!(
                "cflk: WARNING: {} is also locked for an emergency key that is not set on this computer",
                self.place
            );
        }
        if !mine.iter().any(|m| head.emergency.contains(m)) && !mine.is_empty() {
            eprintln!(
                "cflk: WARNING: the emergency key set on this computer does not open {}",
                self.place
            );
        }
        Ok(())
    }

    /// Before something is locked anew. A key that somebody slipped in would open it for them, also after their right was taken away. So this computer
    /// locks only for the keys that are set on it, and for none that a folder brings along.
    fn trust(&self, head: &Head) -> Result<()> {
        let mine = crate::git::emergency_keys()?;
        match head.emergency.iter().find(|e| !mine.contains(e)) {
            None => Ok(()),
            Some(e) if mine.is_empty() => bail!("no emergency key is set on this computer, so nothing is locked here and nothing was sent. {} brings this one; if you know it is right: git config --global --add cflk.emergency {e}", self.place),
            Some(e) => bail!("{} is also locked for an emergency key that is not set on this computer; nothing was sent. If that key is right: git config --global --add cflk.emergency {e}", self.place),
        }
    }

    /// The working copy of a single locked file is the folder it lies in, so a version of it may hold nothing else: git would lay that out among
    /// the neighbours, and over some of them.
    fn too_much(&self, tip: &str) -> Result<Option<String>> {
        if !self.file {
            return Ok(None);
        }
        let name = self.name();
        let all = split(&self.git.bytes(&["ls-tree", "-z", tip], None)?);
        let good =
            |l: &String| l.starts_with("100") && l.split_once('\t').is_some_and(|(_, n)| n == name);
        Ok((all.len() > 1 || !all.iter().all(good))
            .then(|| "it holds something else than this one file".to_string()))
    }

    /// Whether the forge still goes by the keys of this state (`mine`). Asked before big files go out, because they go before the state that names them: a computer that has not
    /// heard of a new key yet would send a film for the old emergency key, and that may be in the wrong hands. What is small goes in one push with the state, and is refused with it.
    ///
    /// `at`: what the forge had when this work began; as long as it has that, nobody was there since. That may be a state with other keys than `mine`, when a forge that was set
    /// back gets the newer state again. Never by the memo: another `cflk` here may have taken in the new keys meanwhile, and then the memo fits to the forge, but `mine` does not.
    pub fn same_keys(&self, keys: &dyn KeyServer, at: Option<&str>, mine: &Head) -> Result<bool> {
        match self.store.fetch(&self.id)? {
            new if new.as_deref() == at => Ok(true),
            None => Ok(true), // the forge has lost it: the push finds out
            Some(new) => {
                let new = self.store.head(keys, &self.id, &new)?;
                Ok(new.name_key == mine.name_key && new.emergency == mine.emergency)
            }
        }
    }

    /// The state as it was left by the last fetch or push. Whether the forge still has it is decided by the push.
    pub fn last(&self) -> Result<Option<(String, Head)>> {
        let memo = self.memo()?;
        // the store is only a copy: when somebody has deleted it, the state comes from the forge again
        Ok((memo.head.turn > 0 && self.store.repo.has(&memo.commit)?)
            .then_some((memo.commit, memo.head)))
    }

    fn unpack(&self, keys: &dyn KeyServer, commit: &str, head: &Head) -> Result<()> {
        let have = head
            .blocks
            .iter()
            .rposition(|b| self.whole(&b.tips))
            .map_or(0, |k| k + 1);
        let new = &head.blocks[have..];
        if !new.is_empty() {
            let scratch = Scratch::new(&self.at)?;
            let there = self.store.beside(&scratch)?;
            for (b, parts) in new.iter().zip(self.store.blocks(&there, commit, new)?) {
                let from = BufReader::with_capacity(1 << 20, Parts::new(&there, parts));
                let mut open = seal::open(keys, &self.id, &format!("b/{}", b.name), from)
                    .context("a locked block")?;
                let mut to = self
                    .git
                    .cmd(["index-pack", "--stdin", "--fix-thin"])
                    .stdin(Stdio::piped())
                    .stdout(Stdio::null())
                    .stderr(Stdio::piped())
                    .spawn()?;
                let copied = std::io::copy(&mut open, &mut to.stdin.take().context("no input")?);
                let ended = to.wait_with_output()?;
                copied.with_context(|| format!("block {} of {}", b.name, self.place))?;
                ensure!(
                    ended.status.success(),
                    "git does not accept block {} of {}: {}",
                    b.name,
                    self.place,
                    String::from_utf8_lossy(&ended.stderr).trim()
                );
            }
        }
        for (name, tip) in &head.refs {
            ensure!(
                self.whole(std::slice::from_ref(tip)),
                "the blocks of {} do not hold everything of {name}",
                self.place
            );
            if let Some(no) = self.too_much(tip)? {
                bail!("{}, {name}: {no}", self.place);
            }
        }
        Ok(())
    }

    /// Whether everything these commits reach is here. What the own references reach is complete, that is git's own promise.
    fn whole(&self, tips: &[String]) -> bool {
        let mut args = vec!["rev-list", "--objects", "-n1"];
        args.extend(tips.iter().map(String::as_str));
        args.extend(["--not", "--all"]);
        self.git.out(&args).is_ok_and(|o| o.is_empty()) || self.counted(tips)
    }

    fn counted(&self, tips: &[String]) -> bool {
        // not reachable from a reference yet, but perhaps just unpacked: then the whole way is walked once
        let mut args = vec!["rev-list", "--objects", "--quiet"];
        args.extend(tips.iter().map(String::as_str));
        args.extend(["--not", "--all"]);
        self.git.ok(&args)
    }

    /// Remembers the state: as references of its own (so nothing of it is tidied away here), as git's view of the other side, and in the memo.
    /// `own`: it was pushed from here.
    fn seen(&self, commit: &str, head: &Head, own: bool) -> Result<()> {
        let old = self.git.out(&[
            "for-each-ref",
            "--format=%(refname) %(objectname)",
            "refs/cflk/seen",
            "refs/remotes/origin",
        ])?;
        let old: BTreeMap<&str, &str> = old.lines().filter_map(|l| l.split_once(' ')).collect();
        let mut new = BTreeMap::new();
        for (name, tip) in &head.refs {
            new.insert(name.replacen("refs/", "refs/cflk/seen/", 1), tip);
            if let Some(b) = name.strip_prefix("refs/heads/") {
                new.insert(format!("refs/remotes/origin/{b}"), tip);
            }
        }
        // The commits the blocks were cut at as well, also those no branch names any more: the next block leaves out what they hold, and git here
        // must not have tidied them away until then.
        let tips: Vec<&String> = head.blocks.iter().flat_map(|b| &b.tips).collect();
        let have = self.having(&tips)?;
        for t in tips.into_iter().filter(|t| have.contains(*t)) {
            new.insert(format!("refs/cflk/seen/tips/{t}"), t);
        }
        // first away with the old ones, by themselves: a `draft` that is gone and a `draft/a` that is new cannot be done in one step
        let gone = old.keys().filter(|o| !new.contains_key(**o));
        let gone: String = gone.map(|o| format!("delete {o}\n")).collect();
        let new: String = new
            .iter()
            .filter(|(n, t)| old.get(n.as_str()) != Some(&t.as_str()))
            .map(|(n, t)| format!("update {n} {t}\n"))
            .collect();
        for lines in [gone, new] {
            if !lines.is_empty() {
                self.git
                    .feed(&["update-ref", "--no-deref", "--stdin"], lines.as_bytes())?;
            }
        }
        self.know_big(head)?;
        let around = self.around_is_open(&head.at)?;
        // Before the memo says that this state is here, or after a power cut nobody would fetch again what is missing of it.
        on_disk(&self.git.dir)?;
        self.change(|m| {
            if own {
                // unless it was renamed once more meanwhile
                m.renamed &= m.at.differs(&head.at, true);
                m.older = m.older.take().filter(|o| *o != head.older);
            } else {
                if head.at.differs(&m.head.at, around) {
                    // Somebody gave it another place, and whoever is first at the forge is right: a name given here in the same moment is dropped.
                    m.renamed = false;
                    m.wanted = (m.at != head.at).then(|| head.at.clone());
                }
                // somebody else has taken something out of the history too, and everybody's guard has to know both
                let both = |mine: Older| mine.joined(&m.head.older, &head.older);
                m.older = m.older.take().map(both).filter(|o| *o != head.older);
            }
            m.commit = commit.into();
            m.head = head.clone();
        })
    }

    /// Which of these objects are here.
    fn having(&self, ids: &[&String]) -> Result<BTreeSet<String>> {
        if ids.is_empty() {
            return Ok(BTreeSet::new());
        }
        let ask: String = ids.iter().map(|i| format!("{i}\n")).collect();
        let said = self
            .git
            .out_in(&["cat-file", "--batch-check=%(objectname)"], ask.as_bytes())?;
        Ok(said
            .lines()
            .filter(|l| !l.ends_with(" missing"))
            .map(String::from)
            .collect())
    }

    /// A single locked file has its rule for big files beside the repository, where nobody else gets it from: whoever sees the first big version
    /// writes it down, before git lays that version out.
    fn know_big(&self, head: &Head) -> Result<()> {
        if !self.file {
            return Ok(());
        }
        let mut ids = String::new();
        for tip in head.refs.values() {
            ids += &self.git.out(&["ls-tree", "--object-only", tip])?;
            ids.push('\n');
        }
        let ids: Vec<&str> = ids.lines().filter(|l| !l.is_empty()).collect();
        if !lfs::among(&self.git, &ids)?.is_empty() {
            let rule = b"* filter=lfs diff=lfs merge=lfs -text\n";
            crate::git::write_whole(&self.git.dir.join("info/attributes"), rule)?;
        }
        Ok(())
    }

    /// Clears the second copies of big files that are at the forge.
    pub fn make_room(&self) -> Result<u64> {
        self.clear_after_rekey(false)?;
        let _one = self.alone()?;
        match self.last()? {
            Some((commit, head)) => lfs::make_room(self, &head, &commit),
            None => Ok(0),
        }
    }

    /// Pushes; for each wish the answer is "done" or the reason why not.
    /// `first`: the branches as they were shown to whoever wants this, if they were.
    pub fn push(
        &self,
        keys: &dyn KeyServer,
        wants: &[Want],
        again: Again,
        mut first: Option<BTreeMap<String, String>>,
    ) -> Result<Answers> {
        let _one = self.alone()?;
        self.store.make()?;
        // The first try goes without asking the forge anything: mostly nobody else was there, and each question costs a journey.
        for round in 0..20 {
            if let Some(said) = self.push_once(keys, wants, again, round > 0, &mut first)? {
                return Ok(said);
            }
            if round == 0 {
                continue;
            }
            // somebody else was faster: take in theirs and try again, not in step with them
            std::thread::sleep(std::time::Duration::from_millis(
                50 + u64::from(rand::random::<u8>()) * 4,
            ));
        }
        bail!(
            "others push to {} all the time; try again later",
            self.place
        )
    }

    fn push_once(
        &self,
        keys: &dyn KeyServer,
        wants: &[Want],
        again: Again,
        ask: bool,
        first: &mut Option<BTreeMap<String, String>>,
    ) -> Result<Option<Answers>> {
        let known = if ask { None } else { self.last()? };
        let known = match known {
            Some(k) => Some(k),
            // a folder that never was at the forge: its number is new, so nobody else can have pushed
            None if !ask && self.memo()?.head.turn == 0 => None,
            None => self.bring_in(keys, None)?,
        };
        let (old, mut head) = match known {
            Some((c, h)) => (Some(c), h),
            None => (None, self.memo()?.head),
        };
        let before = head.refs.clone();
        // What the branches stood at when this began. Deleting and overwriting were meant for that state, not for what somebody pushed meanwhile.
        let first = first.get_or_insert_with(|| before.clone());
        let mut said = Vec::new();
        // what goes makes room for what comes
        for w in wants
            .iter()
            .filter(|w| w.from.is_none())
            .chain(wants.iter().filter(|w| w.from.is_some()))
        {
            let no = match &w.from {
                _ if !is_reference(&w.to) => Some("only branches and tags are kept".to_string()),
                f if (f.is_none() || w.force) && head.refs.get(&w.to) != first.get(&w.to) => {
                    Some("changed by somebody else in this moment, fetch first".to_string())
                }
                Some(_) if beside(&head.refs, &w.to).is_some() => {
                    Some("a branch or tag of that name stands above or below it".to_string())
                }
                None => head
                    .refs
                    .remove(&w.to)
                    .is_none()
                    .then(|| "not there".to_string()),
                Some(from) => {
                    let new = self.git.out(&["rev-parse", "--verify", from])?;
                    let too_much = self.too_much(&new)?;
                    match head.refs.get(&w.to) {
                        _ if too_much.is_some() => too_much,
                        Some(there)
                            if !w.force
                                && *there != new
                                && !self.git.yes(&[
                                    "merge-base",
                                    "--is-ancestor",
                                    there,
                                    &new,
                                ])? =>
                        {
                            Some(FETCH_FIRST.to_string())
                        }
                        _ => {
                            head.refs.insert(w.to.clone(), new);
                            None
                        }
                    }
                }
            };
            said.push((w.to.clone(), no));
        }
        if !ask && said.iter().any(|(_, no)| no.is_some()) {
            return Ok(None); // refused only by what the forge has now, not by what was seen some time ago
        }
        if head.ended {
            // what the forge has already is well; for everything else there is no next state
            for (name, no) in &mut said {
                if no.is_none() && head.refs.get(name) != before.get(name) {
                    *no = Some(ENDED.to_string());
                }
            }
            return Ok(Some(said));
        }
        let memo = self.memo()?;
        // Its whole way goes along with every push, also when only the folder around it was renamed: it is for those who may not open that one.
        let same = memo.wanted.is_none() && !head.at.differs(&memo.at, true);
        if memo.renamed || (same && self.around_is_open(&memo.at)?) {
            head.at = memo.at.clone();
            head.at.place = self.place.clone();
        }
        let older = memo.older.filter(|o| *o != head.older);
        let news =
            head.refs != before || (memo.renamed && head.at != memo.head.at) || older.is_some();
        head.older = older.unwrap_or(head.older);
        if !news && again == Again::Nothing && (old.is_some() || before.is_empty()) {
            if memo.renamed {
                self.change(|m| m.renamed = false)?; // the forge has that name already
            }
            return Ok(Some(said));
        }
        if !head
            .refs
            .contains_key(&format!("refs/heads/{}", head.branch))
        {
            if let Some(b) = head.refs.keys().find_map(|r| r.strip_prefix("refs/heads/")) {
                head.branch = b.to_string();
            }
        }
        Ok(self
            .send(keys, head, old.as_deref(), old.as_slice(), again)?
            .then_some(said))
    }

    /// The last state of a folder that is an ordinary one from now on. `before`: see `Head`. False: somebody was faster, and theirs has to be taken in first.
    pub fn end_for_all(&self, keys: &dyn KeyServer, before: BTreeSet<String>) -> Result<bool> {
        let _one = self.alone()?;
        self.store.make()?;
        let known = match self.last()? {
            Some(k) => Some(k),
            None => self.bring_in(keys, None)?,
        };
        let (commit, mut head) = known.context("the forge has nothing of it")?;
        (head.v, head.ended, head.before) = (2, true, before);
        self.send(
            keys,
            head,
            Some(&commit),
            std::slice::from_ref(&commit),
            Again::Nothing,
        )
    }

    /// Sends a new state in place of `old`. False: somebody else was faster. `notes_of`: the states whose big files count as known, that one alone except
    /// after a loss at the forge.
    pub(crate) fn send(
        &self,
        keys: &dyn KeyServer,
        mut head: Head,
        old: Option<&str>,
        notes_of: &[String],
        again: Again,
    ) -> Result<bool> {
        let (sure, anew) = (again != Again::Nothing, again == Again::All);
        head.turn += 1;
        self.trust(&head)?;
        let tips: Vec<String> = head
            .refs
            .values()
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let known = head
            .blocks
            .last()
            .map(|b| b.tips.clone())
            .unwrap_or_default();
        let files = lfs::big_files(self, &tips, if sure { &[] } else { &known })?;
        let known: Vec<&str> = notes_of.iter().map(String::as_str).collect();
        let Some(mut notes) = lfs::send(self, keys, &head, old, &known, &files, sure)? else {
            return Ok(false);
        };

        let scratch = Scratch::new(&self.at)?;
        let there = self.store.beside(&scratch)?.held_with(&self.git);
        let pack = scratch.0.join("pack");
        let mut keep = if anew { 0 } else { head.blocks.len() };
        let mut size = self.pack(&tips, head.blocks.get(keep.wrapping_sub(1)), &pack)?;
        // The blocks grow like the digits of a number: a new one takes in its younger neighbours that are smaller than twice its own size. So
        // there are few blocks however often is saved, and every byte is sent again only a few times in its life.
        let first = keep;
        let mut sum = size.unwrap_or(0);
        while keep > 0
            && sum > 0
            && head.blocks[keep - 1].bytes < 2 * sum
            && head.blocks[keep - 1].bytes < LEAVE
        {
            keep -= 1;
            sum += head.blocks[keep].bytes;
        }
        if keep < first {
            size = self.pack(&tips, head.blocks.get(keep.wrapping_sub(1)), &pack)?;
        }
        head.blocks.truncate(keep);
        let mut parts = Vec::new();
        if let Some(bytes) = size {
            let name = random_hex(16);
            let mut out = Cut {
                repo: &there,
                full: Vec::new(),
                parts: Vec::new(),
            };
            seal::seal(
                keys,
                &self.id,
                &format!("b/{name}"),
                &head.emergency,
                &mut File::open(&pack)?,
                &mut out,
            )?;
            out.cut()?;
            parts = out
                .parts
                .iter()
                .enumerate()
                .map(|(k, id)| format!("100644 blob {id}\t{name}.{k}\n"))
                .collect();
            head.blocks.push(Block {
                name,
                parts: parts.len() as u32,
                bytes,
                tips,
            });
        }
        if anew {
            // big files that no version names any more are let go as well
            let names = files
                .keys()
                .map(|o| lfs::note_name(&head, o))
                .collect::<Result<BTreeSet<_>>>()?;
            for o in notes_of {
                for l in self.store.repo.out(&["ls-tree", "-r", o, "l/"])?.lines() {
                    let (what, name) = l.split_once('\t').context("git ls-tree")?;
                    if names.contains(name) {
                        let id = what.rsplit(' ').next().context("git ls-tree")?;
                        if !notes.contains_key(name) {
                            let text = self.store.repo.out(&["cat-file", "blob", id])? + "\n";
                            notes.insert(name.to_string(), text);
                        }
                    }
                }
            }
            ensure!(
                names.iter().all(|n| notes.contains_key(n)),
                "the note of a big file is missing"
            );
        }
        check(&head)?;
        let new = self.state(
            keys,
            &mut head,
            if anew { None } else { old },
            &parts,
            &notes,
        )?;
        if !self.store.push(&there, &scratch, &self.id, &new, old)? {
            return Ok(false);
        }
        self.seen(&new, &head, true)?;
        lfs::done(self)?;
        Ok(true)
    }

    /// `cflk lock` for something that is locked already. The forge has lost it (somebody deleted the branch), or it shows an older or another state than this
    /// computer has seen (it came back from a backup): what it has is joined with what is known here, and that is sent. Nobody else has to do anything;
    /// for them it is simply the next state. False: all is well there.
    pub fn put_back(&self, keys: &dyn KeyServer) -> Result<bool> {
        let _one = self.alone()?;
        for _ in 0..20 {
            let there = self.store.fetch(&self.id)?;
            let memo = self.memo()?;
            if there.as_ref() == Some(&memo.commit) {
                return Ok(false);
            }
            let mut head = memo.head.clone();
            if let Some(commit) = &there {
                let theirs = self.store.head(keys, &self.id, commit)?;
                if theirs.turn > head.turn {
                    return Ok(false); // simply newer; `cflk open` takes it in
                }
                self.unpack(keys, commit, &theirs)?;
                for (name, tip) in theirs.refs {
                    let older =
                        |a: &str, b: &str| self.git.yes(&["merge-base", "--is-ancestor", a, b]);
                    match head.refs.get(&name).cloned() {
                        Some(ours) if older(&tip, &ours)? => {}
                        Some(ours) if !older(&ours, &tip)? => {
                            // both went on from there: theirs keeps the name, what was known here gets one of its own
                            head.refs.insert(format!("{name}-{}", memo.head.turn), ours);
                            head.refs.insert(name, tip);
                        }
                        _ => {
                            head.refs.insert(name, tip);
                        }
                    }
                }
            }
            // The state known here may name big files whose notes the forge has lost with it; the store still has them, unless it was made anew. And what the
            // forge has now may name some that were never here.
            let mut known: Vec<String> = there.iter().cloned().collect();
            if self.store.repo.has(&memo.commit)? {
                known.push(memo.commit);
            }
            if self.send(keys, head, there.as_deref(), &known, Again::All)? {
                return Ok(true);
            }
        }
        bail!(
            "others push to {} all the time; try again later",
            self.place
        )
    }

    /// Everything `tips` reach and the block before does not, as one pack. None when there is nothing new.
    fn pack(
        &self,
        tips: &[String],
        before: Option<&Block>,
        to: &std::path::Path,
    ) -> Result<Option<u64>> {
        let mut revs: String = tips.iter().map(|t| format!("{t}\n")).collect();
        // one that is not here any more is left out: that only makes the block bigger, never incomplete
        let before: Vec<&String> = before.iter().flat_map(|b| &b.tips).collect();
        for t in self.having(&before)? {
            revs += &format!("^{t}\n");
        }
        let mut c = self
            .git
            .cmd([
                "pack-objects",
                "--revs",
                "--thin",
                "--stdout",
                "--delta-base-offset",
                "-q",
            ])
            .stdin(Stdio::piped())
            .stdout(File::create(to)?)
            .stderr(Stdio::inherit())
            .spawn()?;
        c.stdin
            .take()
            .context("no input")?
            .write_all(revs.as_bytes())?;
        ensure!(c.wait()?.success(), "git pack-objects failed");
        let mut start = [0u8; 12]; // "PACK", version, number of objects
        File::open(to)?
            .read_exact(&mut start)
            .context("git pack-objects gave no pack")?;
        Ok((start[8..12] != [0; 4]).then_some(std::fs::metadata(to)?.len()))
    }

    /// The commit for the forge: head, blocks, notes. `from`: whose blocks and notes are named again.
    fn state(
        &self,
        keys: &dyn KeyServer,
        head: &mut Head,
        from: Option<&str>,
        parts: &[String],
        notes: &BTreeMap<String, String>,
    ) -> Result<String> {
        let r = &self.store.repo;
        // What cannot be read is an error, never an empty list: the new state would leave out blocks that are still needed.
        let list = |tree: &str| -> Result<Vec<String>> {
            let all = r.out(&["ls-tree", tree])?;
            Ok(all.lines().map(|l| format!("{l}\n")).collect())
        };
        let name_of = |l: &str| {
            l.trim_end()
                .split_once('\t')
                .map(|(_, n)| n.to_string())
                .unwrap_or_default()
        };
        let tree = |lines: &[String]| r.out_in(&["mktree", "--missing"], lines.concat().as_bytes());
        let top: BTreeSet<String> = match from {
            Some(c) => list(c)?.iter().map(|l| name_of(l)).collect(),
            None => BTreeSet::new(),
        };
        let below = |name: &str| match from {
            Some(c) if top.contains(name) => list(&format!("{c}:{name}")),
            _ => Ok(Vec::new()),
        };

        let kept: BTreeSet<&str> = head.blocks.iter().map(|b| b.name.as_str()).collect();
        let mut blocks = below("b")?;
        blocks.retain(|l| {
            name_of(l)
                .rsplit_once('.')
                .is_some_and(|(n, _)| kept.contains(n))
        });
        blocks.extend_from_slice(parts);
        let need: usize = head.blocks.iter().map(|b| b.parts as usize).sum();
        ensure!(
            blocks.len() == need,
            "{} of {need} pieces are there; nothing was sent",
            blocks.len()
        );

        let mut shelves: BTreeMap<String, String> =
            below("l")?.into_iter().map(|l| (name_of(&l), l)).collect();
        let mut new: BTreeMap<&str, BTreeMap<String, String>> = BTreeMap::new();
        for (name, text) in notes {
            let (shelf, rest) = name
                .strip_prefix("l/")
                .and_then(|n| n.split_once('/'))
                .context("the name of a note")?;
            let id = r.out_in(&["hash-object", "-w", "--stdin"], text.as_bytes())?;
            new.entry(shelf)
                .or_default()
                .insert(rest.to_string(), format!("100644 blob {id}\t{rest}\n"));
        }
        for (shelf, mut lines) in new {
            if let (Some(c), true) = (from, shelves.contains_key(shelf)) {
                for l in list(&format!("{c}:l/{shelf}"))? {
                    lines.entry(name_of(&l)).or_insert(l);
                }
            }
            let id = tree(&lines.into_values().collect::<Vec<_>>())?;
            shelves.insert(shelf.into(), format!("040000 tree {id}\t{shelf}\n"));
        }

        let shelves: Vec<String> = shelves.into_values().collect();
        for (lines, id) in [(blocks, &mut head.b), (shelves, &mut head.l)] {
            *id = match lines.is_empty() {
                true => String::new(),
                false => tree(&lines)?,
            };
        }
        let mut text = Vec::new();
        seal::seal(
            keys,
            &self.id,
            "h",
            &head.emergency,
            &mut &serde_json::to_vec(head)?[..],
            &mut text,
        )?;
        let mut top = vec![format!(
            "100644 blob {}\th\n",
            r.out_in(&["hash-object", "-w", "--stdin"], &text)?
        )];
        for (id, name) in [(&head.b, "b"), (&head.l, "l")] {
            if !id.is_empty() {
                top.push(format!("040000 tree {id}\t{name}\n"));
            }
        }
        self.store.commit(&tree(&top)?)
    }
}

/// Takes the locked bytes and puts them into git in parts.
struct Cut<'a> {
    repo: &'a Repo,
    full: Vec<u8>,
    parts: Vec<String>,
}

impl Cut<'_> {
    fn cut(&mut self) -> std::io::Result<()> {
        if !self.full.is_empty() {
            let id = self
                .repo
                .out_in(&["hash-object", "-w", "--stdin"], &self.full)
                .map_err(std::io::Error::other)?;
            self.parts.push(id);
            self.full.clear();
        }
        Ok(())
    }
}

impl Write for Cut<'_> {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        let n = b.len().min(PART as usize - self.full.len());
        self.full.extend_from_slice(&b[..n]);
        if self.full.len() as u64 == PART {
            self.cut()?;
        }
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
