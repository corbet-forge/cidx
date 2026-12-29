//! Fetching and pushing: between the open repository and the locked blocks at the forge.

use crate::{
    git::Repo,
    keys::KeyServer,
    lfs, seal,
    store::{beside, check, is_reference, random_hex, Block, Head, Parts, Scratch, PART},
    unit::Unit,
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

/// For each reference: done, or why not.
pub type Answers = Vec<(String, Option<String>)>;

impl Unit {
    /// Brings every block that is not here yet into the open repository. Git's own branches are not moved. `ask`: fetch the state from the
    /// forge first; not needed when that has just happened for all folders.
    pub fn bring(&self, keys: &dyn KeyServer, ask: bool) -> Result<Option<Head>> {
        let _one = self.alone()?;
        Ok(self.bring_in(keys, ask)?.map(|(_, h)| h))
    }

    fn bring_in(&self, keys: &dyn KeyServer, mut ask: bool) -> Result<Option<(String, Head)>> {
        let mut before = None;
        loop {
            let commit = if ask {
                self.store.fetch(&self.id)?
            } else {
                self.store.local(&self.id)
            };
            let Some(commit) = commit else {
                ensure!(
                    self.turn()? == 0,
                    "the forge no longer has the locked blocks of {}",
                    self.place()?
                );
                return Ok(None);
            };
            let head = self.store.head(keys, &self.id, &commit)?;
            let turn = self.turn()?;
            ensure!(
                head.turn >= turn,
                "the forge offers an older state of {} ({}) than was seen before ({})",
                head.place,
                head.turn,
                turn
            );
            match self.unpack(keys, &commit, &head) {
                Ok(()) => {
                    self.seen(&head)?;
                    self.check_emergency(&head)?;
                    return Ok(Some((commit, head)));
                }
                // somebody may have packed the blocks anew in this moment, and the forge no longer gives the old ones: look again, once per state
                Err(e) if before.as_ref() == Some(&commit) => return Err(e),
                Err(_) => (before, ask) = (Some(commit), true),
            }
        }
    }

    /// Whoever may change a folder could also put an emergency key of their own in place of the right one; that must not go unnoticed.
    fn check_emergency(&self, head: &Head) -> Result<()> {
        let mine = crate::git::emergency_keys();
        if !mine.is_empty() && !head.emergency.iter().all(|e| mine.contains(e)) {
            eprintln!(
                "cflk: WARNING: {} is also locked for an emergency key that is not set on this computer",
                head.place
            );
        }
        if !mine.iter().any(|m| head.emergency.contains(m)) && !mine.is_empty() {
            eprintln!(
                "cflk: WARNING: the emergency key set on this computer does not open {}",
                head.place
            );
        }
        Ok(())
    }

    /// Before something is locked anew. A key that somebody slipped in would open it for them, also after their right was taken away.
    fn trust(&self, head: &Head) -> Result<()> {
        let mut mine = crate::git::emergency_keys();
        if mine.is_empty() {
            // none is set here: then those count that the folder had when it was opened
            let had = self.git.out(&["config", "--get-all", "cflk.emergency"]);
            mine = had?.lines().map(String::from).collect();
        }
        match head.emergency.iter().find(|e| !mine.contains(e)) {
            None => Ok(()),
            Some(e) => bail!("{} is also locked for an emergency key that is not set on this computer; nothing was sent. If that key is right: git config --global --add cflk.emergency {e}", self.place()?),
        }
    }

    /// The working copy of a single locked file is the folder it lies in, so a version of it may hold nothing else: git would lay that out among
    /// the neighbours, and over some of them.
    fn too_much(&self, tip: &str) -> Result<Option<String>> {
        if !self.is_file() {
            return Ok(None);
        }
        let place = self.place()?;
        let name = place.rsplit('/').next().unwrap_or(&place);
        let all = self.git.bytes(&["ls-tree", "-z", tip], None)?;
        let good = |l: &[u8]| {
            let l = String::from_utf8_lossy(l);
            l.starts_with("100") && l.split_once('\t').is_some_and(|(_, n)| n == name)
        };
        let all: Vec<&[u8]> = all.split(|b| *b == 0).filter(|l| !l.is_empty()).collect();
        Ok((all.len() > 1 || !all.iter().all(|l| good(l)))
            .then(|| "it holds something else than this one file".to_string()))
    }

    /// The state as it was left by the last fetch or push, if everything of it is here. Whether the forge still has it is decided by the push.
    fn last(&self, keys: &dyn KeyServer) -> Result<Option<(String, Head)>> {
        let Some(commit) = self.store.local(&self.id) else {
            return Ok(None);
        };
        let head = self.store.head(keys, &self.id, &commit)?;
        let tips: Vec<String> = head.refs.values().cloned().collect();
        Ok((head.turn == self.turn()? && self.whole(&tips)).then_some((commit, head)))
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
                copied.with_context(|| format!("block {} of {}", b.name, head.place))?;
                ensure!(
                    ended.status.success(),
                    "git does not accept block {} of {}: {}",
                    b.name,
                    head.place,
                    String::from_utf8_lossy(&ended.stderr).trim()
                );
            }
        }
        for (name, tip) in &head.refs {
            ensure!(
                self.whole(std::slice::from_ref(tip)),
                "the blocks of {} do not hold everything of {name}",
                head.place
            );
            if let Some(no) = self.too_much(tip)? {
                bail!("{}, {name}: {no}", self.place()?);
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

    /// Remembers the state: as references of its own (so nothing of it is tidied away here), as git's view of the other side, and as a number.
    fn seen(&self, head: &Head) -> Result<()> {
        let old = self.git.out(&[
            "for-each-ref",
            "--format=%(refname)",
            "refs/cflk/seen",
            "refs/remotes/origin",
        ])?;
        let mut new = BTreeMap::new();
        for (name, tip) in &head.refs {
            new.insert(name.replacen("refs/", "refs/cflk/seen/", 1), tip);
            if let Some(b) = name.strip_prefix("refs/heads/") {
                new.insert(format!("refs/remotes/origin/{b}"), tip);
            }
        }
        // The commits the blocks were cut at as well, also those no branch names any more: the next block leaves out what they hold, and git here
        // must not have tidied them away until then.
        for t in head.blocks.iter().flat_map(|b| &b.tips) {
            if self.git.has(t)? {
                new.insert(format!("refs/cflk/seen/tips/{t}"), t);
            }
        }
        // first away with the old ones, by themselves: a `draft` that is gone and a `draft/a` that is new cannot be done in one step
        let gone = old.lines().filter(|o| !new.contains_key(*o));
        let gone: String = gone.map(|o| format!("delete {o}\n")).collect();
        let new: String = new
            .iter()
            .map(|(n, t)| format!("update {n} {t}\n"))
            .collect();
        for lines in [gone, new] {
            self.git
                .out_in(&["update-ref", "--no-deref", "--stdin"], lines.as_bytes())?;
        }
        self.know_big(head)?;
        self.git
            .out(&["config", "cflk.turn", &head.turn.to_string()])?;
        Ok(())
    }

    /// A single locked file has its rule for big files beside the repository, where nobody else gets it from: whoever sees the first big version
    /// writes it down, before git lays that version out.
    fn know_big(&self, head: &Head) -> Result<()> {
        if !self.is_file() {
            return Ok(());
        }
        let mut ids = String::new();
        for tip in head.refs.values() {
            ids += &self.git.out(&["ls-tree", "--object-only", tip])?;
            ids.push('\n');
        }
        let ids: Vec<&str> = ids.lines().filter(|l| !l.is_empty()).collect();
        if !lfs::among(&self.git, &ids)?.is_empty() {
            std::fs::create_dir_all(self.git.dir.join("info"))?;
            let rule = "* filter=lfs diff=lfs merge=lfs -text\n";
            std::fs::write(self.git.dir.join("info/attributes"), rule)?;
        }
        Ok(())
    }

    /// After a push: clears the second copies of big files that are at the forge.
    pub fn make_room(&self, keys: &dyn KeyServer) -> Result<u64> {
        let _one = self.alone()?;
        match self.last(keys)? {
            Some((commit, head)) => lfs::make_room(self, &head, &commit),
            None => Ok(0), // somebody else pushed in between; next time
        }
    }

    /// Pushes; for each wish the answer is "done" or the reason why not. `anew` packs everything into one block again.
    /// `first`: the branches as they were shown to whoever wants this, if they were.
    pub fn push(
        &self,
        keys: &dyn KeyServer,
        wants: &[Want],
        anew: bool,
        mut first: Option<BTreeMap<String, String>>,
    ) -> Result<Answers> {
        let _one = self.alone()?;
        // The first try goes without asking the forge anything: mostly nobody else was there, and each question costs a journey.
        for round in 0..20 {
            if let Some(said) = self.push_once(keys, wants, anew, round > 0, &mut first)? {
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
            self.place()?
        )
    }

    fn push_once(
        &self,
        keys: &dyn KeyServer,
        wants: &[Want],
        anew: bool,
        ask: bool,
        first: &mut Option<BTreeMap<String, String>>,
    ) -> Result<Option<Answers>> {
        let known = if ask { None } else { self.last(keys)? };
        let known = match known {
            Some(k) => Some(k),
            // a folder that never was at the forge: its number is new, so nobody else can have pushed
            None if self.turn()? == 0 && !ask && self.store.local(&self.id).is_none() => None,
            None => self.bring_in(keys, true)?,
        };
        let (old, mut head) = match known {
            Some((c, h)) => (Some(c), h),
            None => (None, self.first_head()?),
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
        if head.refs == before && !anew && (old.is_some() || before.is_empty()) {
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
        let files = lfs::big_files(self, &tips, if anew { &[] } else { &known })?;
        let mut notes = lfs::send(self, keys, &head, old.as_deref(), &files, anew)?;

        let scratch = Scratch::new(&self.at)?;
        let there = self.store.beside(&scratch)?;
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
            if let Some(o) = &old {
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
            &head,
            if anew { None } else { old.as_deref() },
            &parts,
            &notes,
        )?;
        if !self
            .store
            .push(&there, &scratch, &self.id, &new, old.as_deref())?
        {
            return Ok(None);
        }
        self.seen(&head)?;
        lfs::done(self)?;
        Ok(Some(said))
    }

    /// Written down before the first push: when that is interrupted, the big files that did arrive are found again by it.
    fn name_key(&self) -> Result<String> {
        if let Some(k) = self.git.get("cflk.namekey")? {
            return Ok(k);
        }
        let k = random_hex(32);
        self.git.out(&["config", "cflk.namekey", &k])?;
        Ok(k)
    }

    fn first_head(&self) -> Result<Head> {
        Ok(Head {
            v: 1,
            unit: self.id.clone(),
            place: self.place()?,
            file: self.is_file(),
            turn: 0,
            branch: "main".into(),
            refs: BTreeMap::new(),
            blocks: vec![],
            name_key: self.name_key()?,
            emergency: self
                .git
                .out(&["config", "--get-all", "cflk.emergency"])?
                .lines()
                .map(String::from)
                .collect(),
        })
    }

    /// Everything `tips` reach and the block before does not, as one pack. None when there is nothing new.
    fn pack(
        &self,
        tips: &[String],
        before: Option<&Block>,
        to: &std::path::Path,
    ) -> Result<Option<u64>> {
        let mut revs: String = tips.iter().map(|t| format!("{t}\n")).collect();
        for t in before.iter().flat_map(|b| &b.tips) {
            // left out it only makes the block bigger, never incomplete
            if self.git.has(t)? {
                revs += &format!("^{t}\n");
            }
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
        head: &Head,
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
        if !blocks.is_empty() {
            top.push(format!("040000 tree {}\tb\n", tree(&blocks)?));
        }
        if !shelves.is_empty() {
            top.push(format!(
                "040000 tree {}\tl\n",
                tree(&shelves.into_values().collect::<Vec<_>>())?
            ));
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
