//! Big files. In the open folder they are ordinary Git LFS files; at the forge their locked form is an ordinary Git LFS file of the repository, so
//! the forge's own store, limits and copies apply. The note under `l/` leads from one to the other.

use crate::{
    copies,
    exchange::Journal,
    git::{self, plain, Repo, SECRET},
    keys::KeyServer,
    seal, side_by_side,
    store::{Head, Scratch, Store},
    unit::{names, os, shown, Unit},
};
use anyhow::{bail, ensure, Context, Result};
use hmac::{Hmac, KeyInit, Mac};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    cell::Cell,
    collections::{BTreeMap, BTreeSet},
    ffi::{OsStr, OsString},
    fs::File,
    io::{BufRead, BufReader, BufWriter, Read, Write},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::OnceLock,
};

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// `l/<xx>/<rest>`: a keyed hash, so that the forge cannot test whether a file it knows lies in the folder.
pub fn note_name(head: &Head, oid: &str) -> Result<String> {
    let mut m = Hmac::<Sha256>::new_from_slice(head.name_key.as_bytes())?;
    m.update(oid.as_bytes());
    let h = hex(&m.finalize().into_bytes());
    Ok(format!("l/{}/{}", &h[..2], &h[2..]))
}

/// The LFS notes among the objects that `tips` reach and `known` do not: hash and size of each big file.
pub fn big_files(unit: &Unit, tips: &[String], known: &[String]) -> Result<BTreeMap<String, u64>> {
    let mut revs: String = tips.iter().map(|t| format!("{t}\n")).collect();
    revs.extend(known.iter().map(|t| format!("^{t}\n")));
    let all = unit
        .git
        .out_in(&["rev-list", "--objects", "--stdin"], revs.as_bytes())?;
    // "<object> <name>"; a commit has no name
    let all: BTreeMap<&str, &str> = all
        .lines()
        .map(|l| l.split_once(' ').unwrap_or((l, "")))
        .collect();
    let mut out = BTreeMap::new();
    small_ones(
        &unit.git,
        &all.keys().copied().collect::<Vec<_>>(),
        |id, text| {
            // committed with git's own means while git-lfs was told to change big files, see `git::no_lfs_extension`: its note says so in lines of its own
            if text.starts_with(b"version https://git-lfs.github.com/spec/v1\next-") {
                let place = &unit.place;
                let back = known_state(unit).map(|c| {
                    format!(
                        "; `cflk git {place} reset {c}`, and `cflk save` takes it as it lies there"
                    )
                });
                bail!("{place}: {} went through an extension of git-lfs (`git lfs ext`) on its way into git's list, and `cflk` cannot carry that{}", shown(all[id]), back.unwrap_or_default());
            }
            out.extend(read_note(&text));
            Ok(())
        },
    )?;
    Ok(out)
}

/// The state that the forge knows and this branch stands on, for whoever has to take back what was committed with git's own means. Not the branch there: with that,
/// what others have sent meanwhile would be taken back too.
fn known_state(unit: &Unit) -> Result<String> {
    let c = unit.git.out(&["merge-base", "HEAD", "@{upstream}"])?;
    Ok(c[..12].to_string())
}

/// Which of these Git objects are LFS notes: the object, and hash and size of the big file.
pub fn among(git: &Repo, ids: &[&str]) -> Result<BTreeMap<String, (String, u64)>> {
    let mut out = BTreeMap::new();
    small_ones(git, ids, |id, text| {
        out.extend(read_note(&text).map(|big| (id.to_string(), big)));
        Ok(())
    })?;
    Ok(out)
}

/// Reads those of these Git objects that are small enough for an LFS note.
fn small_ones(
    git: &Repo,
    ids: &[&str],
    mut f: impl FnMut(&str, Vec<u8>) -> Result<()>,
) -> Result<()> {
    let sizes = git.objects(&ids.iter().copied().collect())?;
    let small = |id: &&str| {
        sizes
            .get(*id)
            .is_some_and(|(k, n)| k == "blob" && *n < 1024)
    };
    let small: Vec<&str> = ids.iter().copied().filter(small).collect();
    git.each(&small, |id, from| {
        let mut text = Vec::new();
        from.read_to_end(&mut text)?;
        f(id, text)
    })
}

/// What git-lfs writes in the place of a big file.
fn note_text(oid: &str, size: u64) -> String {
    format!("version https://git-lfs.github.com/spec/v1\noid sha256:{oid}\nsize {size}\n")
}

/// Hash and size of the big file that a note names. Only what git-lfs writes counts, to the letter: everything else is a text that somebody has written, and it is
/// kept as one.
pub fn read_note(text: &[u8]) -> Option<(String, u64)> {
    let said = std::str::from_utf8(text).ok()?;
    let rest = said.strip_prefix("version https://git-lfs.github.com/spec/v1\noid sha256:")?;
    let (oid, size) = rest.split_once("\nsize ")?;
    let size = size.trim_end().parse().ok()?;
    let is_hash = oid.len() == 64 && oid.bytes().all(|b| b.is_ascii_hexdigit());
    (is_hash && note_text(oid, size) == said).then(|| (oid.to_string(), size))
}

fn object_path(root: PathBuf, oid: &str) -> PathBuf {
    root.join("lfs/objects")
        .join(&oid[..2])
        .join(&oid[2..4])
        .join(oid)
}

/// Counts and hashes what passes through, in either direction.
struct Hashing<T> {
    inner: T,
    sum: Sha256,
    n: u64,
}
impl<T> Hashing<T> {
    fn new(inner: T) -> Hashing<T> {
        Hashing {
            inner,
            sum: Sha256::new(),
            n: 0,
        }
    }
    fn passed(&mut self, b: &[u8]) {
        self.sum.update(b);
        self.n += b.len() as u64;
    }
    fn oid(self) -> String {
        hex(&self.sum.finalize())
    }
}
impl<T: Write> Write for Hashing<T> {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        let n = self.inner.write(b)?;
        self.passed(&b[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}
impl<T: Read> Read for Hashing<T> {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(b)?;
        self.passed(&b[..n]);
        Ok(n)
    }
}

/// A big file, locked and ready to be sent.
struct Locked {
    oid: String,
    at: PathBuf,
    name: String,
    note: String,
}

/// How `hand_over` goes about it.
pub struct Way<'a> {
    /// The notes of those that were sent, see `arrived`.
    pub kept: PathBuf,
    /// Locked ones lie in there until they are sent, and those that are fetched for it. Not by `git -c lfs.storage=…`: for a forge that is a folder on this computer
    /// git-lfs starts a helper, and that would take the setting for the forge's own.
    pub store: &'a Store,
    /// They lie here as long as they are being locked.
    pub aside: PathBuf,
    /// A state at the forge that has all of them: from there comes what is not on this computer. Without one that is an error.
    pub old: Option<(&'a str, &'a Head)>,
    /// Asked before each group of them goes out, see `Unit::same_keys`.
    pub same: &'a (dyn Fn() -> Result<bool> + Sync),
}

/// Where a big file can be had.
struct Sources<'a> {
    unit: &'a Unit,
    lying: OnceLock<BTreeMap<String, Vec<PathBuf>>>,
    /// The head of the old state, and its notes.
    old: Option<(&'a Head, BTreeMap<String, String>)>,
}

impl Sources<'_> {
    /// The copy that git-lfs keeps of what was added here. There is none of what was fetched, and `cflk tidy` clears them away.
    fn copy(&self, oid: &str) -> PathBuf {
        object_path(self.unit.git.dir.clone(), oid)
    }

    /// The files as they lie in the folder. Looked up once, when the first copy is missing or damaged: in an archive that takes a moment.
    fn lying(&self, oid: &str) -> Result<&[PathBuf]> {
        if self.lying.get().is_none() {
            let (tree, mut all) = (self.unit.tree(), BTreeMap::<_, Vec<_>>::new());
            for f in tracked(&self.unit.ask()?)? {
                let at = tree.join(&f.name);
                if !is_only_a_note(&tree, &f) && at.is_file() {
                    all.entry(f.oid).or_default().push(at);
                }
            }
            let _ = self.lying.set(all);
        }
        let all = self.lying.get().and_then(|all| all.get(oid));
        Ok(all.map_or(&[], Vec::as_slice))
    }

    /// The locked forms of these at the forge: the names they were locked under, and the objects with the notes.
    fn locked(&self, oids: &[&String]) -> Result<Vec<(String, String)>> {
        let Some((head, notes)) = &self.old else {
            return Ok(Vec::new());
        };
        let mut out = Vec::new();
        for oid in oids {
            let name = note_name(head, oid)?;
            out.extend(notes.get(&name).map(|id| (name.clone(), id.clone())));
        }
        Ok(out)
    }
}

/// Locks one big file. What is locked is hashed on the way: a copy that a bad disk or a full one has damaged would otherwise take the
/// place of the good file at the forge, and the next `cflk tidy` would clear the rest away.
fn lock_one(
    unit: &Unit,
    keys: &dyn KeyServer,
    head: &Head,
    (oid, size, name): &(String, u64, String),
    way: &Way,
    sources: &Sources,
) -> Result<Locked> {
    let scratch = Scratch::new(&way.aside)?;
    let tmp = scratch.0.join("locked");
    let damaged = Cell::new(false);
    let lock = |from: &mut dyn Read| -> Result<Option<Locked>> {
        let mut from = Hashing::new(from);
        let mut to = Hashing::new(BufWriter::with_capacity(1 << 20, File::create(&tmp)?));
        seal::seal(keys, &unit.id, name, &head.emergency, &mut from, &mut to)?;
        to.flush()?;
        if (from.n, from.oid()) != (*size, oid.clone()) {
            damaged.set(true);
            return Ok(None);
        }
        let (n, locked) = (to.n, to.oid());
        let at = object_path(way.store.repo.dir.clone(), &locked);
        std::fs::create_dir_all(at.parent().context("no folder")?)?;
        std::fs::rename(&tmp, &at)?;
        Ok(Some(Locked {
            note: note_text(&locked, n),
            oid: locked,
            at,
            name: name.clone(),
        }))
    };
    let from_here = |from: &Path| match File::open(from) {
        Ok(file) => lock(&mut BufReader::with_capacity(1 << 20, file)),
        Err(_) => Ok(None),
    };
    // git-lfs's own copy; and when that was cleared away or is damaged, the file as it lies in the folder
    if let Some(done) = from_here(&sources.copy(oid))? {
        return Ok(done);
    }
    for from in sources.lying(oid)? {
        if let Some(done) = from_here(from)? {
            return Ok(done);
        }
    }
    // As it lies at the forge. It is opened and locked again piece by piece: whoever leaves big files out on this computer does not get one onto his disk by this.
    let from_forge = |name: &str, id: &String| -> Result<Option<Locked>> {
        let note = unit.store.repo.bytes(&["cat-file", "blob", id], None)?;
        let (locked, _) = read_note(&note).context("the note of a big file cannot be read")?;
        let locked = object_path(way.store.repo.dir.clone(), &locked);
        if damaged.get() {
            // only now it was seen that it is not the right one any more; all others were fetched before
            fetch_named(way.store, &[(name.into(), id.clone())])?;
        }
        let from = BufReader::with_capacity(1 << 20, File::open(&locked)?);
        let done = seal::open(keys, &unit.id, name, from).and_then(|mut open| lock(&mut open));
        std::fs::remove_file(&locked)?;
        done
    };
    for (name, id) in sources.locked(&[oid])? {
        let done = from_forge(&name, &id).with_context(|| {
            let (place, name) = (&unit.place, called(unit, oid).unwrap_or_default());
            format!("{place}: {name}, a big file of {size} bytes, does not come from the forge, and there is no good one on this computer")
        });
        if let Some(done) = done? {
            return Ok(done);
        }
    }
    let why = if damaged.get() {
        "is damaged on this computer"
    } else {
        "is not on this computer"
    };
    let (place, name) = (&unit.place, called(unit, oid)?);
    // committed with git's own means; `cflk save` does not let that happen, see `without_content`
    let back = known_state(unit).map(|c| {
        format!(", or `cflk git {place} reset --soft {c}`, take away what lies in its place")
    });
    bail!(
        "{place}: {name}, a big file of {size} bytes, {why}, and the forge does not have it. Put it there{}, and `cflk save`",
        back.unwrap_or_default()
    )
}

/// Under which name the folder has a big file, now or in an older version.
fn called(unit: &Unit, oid: &str) -> Result<String> {
    let all = unit.git.out(&["rev-list", "--objects", "HEAD", "--all"])?;
    let all: Vec<(&str, &str)> = all.lines().filter_map(|l| l.split_once(' ')).collect();
    let big = among(
        &unit.git,
        &all.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
    )?;
    let one = all
        .iter()
        .find(|(id, _)| big.get(*id).is_some_and(|(o, _)| o == oid));
    Ok(one.map_or_else(|| oid.to_string(), |(_, name)| shown(name)))
}

/// These objects are texts, and are to be kept as big files from now on: the content goes to where git-lfs keeps its copies, and for each there is a note. An
/// empty file stays what it is, as with git-lfs.
pub fn into_notes<'a>(
    unit: &Unit,
    g: &Repo,
    texts: &[&'a str],
) -> Result<BTreeMap<&'a str, String>> {
    let aside = unit.git.dir.join("lfs/tmp");
    std::fs::create_dir_all(&aside)?;
    let mut notes = Vec::new();
    g.each(texts, |id, from| {
        let at = aside.join(format!("cflk-{}", crate::store::random_hex(8)));
        let mut to = Hashing::new(BufWriter::new(File::create(&at)?));
        std::io::copy(from, &mut to)?;
        to.flush()?;
        let (n, oid) = (to.n, to.oid());
        if n == 0 {
            return git::away(&at);
        }
        let place = object_path(unit.git.dir.clone(), &oid);
        std::fs::create_dir_all(place.parent().context("no folder")?)?;
        std::fs::rename(&at, &place)?;
        notes.push((id, note_text(&oid, n)));
        Ok(())
    })?;
    let write = |(id, note): (&'a str, String)| {
        let new = g.out_in(&["hash-object", "-w", "--stdin"], note.as_bytes())?;
        Ok((id, new))
    };
    notes.into_iter().map(write).collect()
}

/// The files of these that are only the note of a big one, and which one.
pub fn notes_among<'a>(tree: &Path, all: &'a [OsString]) -> BTreeMap<&'a OsStr, String> {
    let note = |n: &'a OsString| {
        let (oid, _) = read_note(&small(&tree.join(n))?)?;
        Some((n.as_os_str(), oid))
    };
    all.iter().filter_map(note).collect()
}

/// Those of these notes whose big file neither this computer nor the forge has. On a computer that leaves big files out notes lie everywhere, and one is soon moved
/// in here from another repository. Once a commit names it, nobody could open that file, and the forge would get nothing more from here.
pub fn without_content(unit: &Unit, notes: &BTreeMap<&OsStr, String>) -> Result<Vec<OsString>> {
    let mut all = notes.clone();
    all.retain(|_, oid| !object_path(unit.git.dir.clone(), oid).exists());
    if all.is_empty() {
        return Ok(Vec::new());
    }
    // moved about within the folder: the forge has it
    unit.store.make()?; // somebody may have cleared it away
    let there = match unit.last()? {
        Some((commit, head)) => Some((notes_in(unit, &commit)?, head)),
        // what the forge has was known here once, and is fetched again before anything is sent
        None if unit.memo()?.head.turn > 0 => return Ok(Vec::new()),
        None => None,
    };
    let mut out = Vec::new();
    for (n, oid) in all {
        let known = match &there {
            Some((notes, head)) => notes.contains_key(&note_name(head, &oid)?),
            None => false,
        };
        if !known {
            out.push(n.to_os_string());
        }
    }
    Ok(out)
}

/// Locks the big files that the forge does not have yet and hands them to it. Returns the notes for the next commit. `sure`: also asks whether
/// it really has those it should have, and sends them again if not. `at`: what the forge had when this push began. `commits`: the states whose notes count, mostly that one.
pub fn send(
    unit: &Unit,
    keys: &dyn KeyServer,
    head: &Head,
    at: Option<&str>,
    commits: &[&str],
    files: &BTreeMap<String, u64>,
    sure: bool,
) -> Result<Option<BTreeMap<String, String>>> {
    if files.is_empty() {
        return Ok(Some(BTreeMap::new()));
    }
    let mut there = BTreeMap::new();
    for c in commits {
        there.extend(notes_in(unit, c)?);
    }
    if sure {
        let mut asked = Vec::new();
        for oid in files.keys() {
            if let Some((name, id)) = there.get_key_value(&note_name(head, oid)?) {
                asked.push((name.clone(), id.clone()));
            }
        }
        for name in lacking(unit, &asked)? {
            there.remove(&name);
        }
    }
    let mut left = files.clone();
    for oid in files.keys() {
        if there.contains_key(&note_name(head, oid)?) {
            left.remove(oid);
        }
    }
    let way = Way {
        kept: unit.at.join("notes"),
        store: &unit.store,
        aside: unit.at.clone(),
        old: None,
        same: &|| unit.same_keys(keys, at, head),
    };
    let mut notes = arrived(unit, head, &left, &way.kept)?;
    let wanted = lacking_in(head, &left, &notes)?;
    Ok(hand_over(unit, keys, head, wanted, &way)?.map(|new| {
        notes.extend(new);
        notes
    }))
}

/// Those of these big files that an earlier push has sent which did not come to its end: their notes. An archive takes hours over a home line; what has arrived is not
/// sent again.
pub fn arrived(
    unit: &Unit,
    head: &Head,
    files: &BTreeMap<String, u64>,
    kept: &Path,
) -> Result<BTreeMap<String, String>> {
    let mut notes = BTreeMap::new();
    if !kept.exists() {
        return Ok(notes);
    }
    for oid in files.keys() {
        let name = note_name(head, oid)?;
        if let Some(text) = noted(&kept.join(as_file(&name))) {
            notes.insert(name, text);
        }
    }
    // the line may have broken before it was there, and a forge may clear away files that nobody names
    for name in lacking(unit, &as_objects(unit, kept, notes.keys())?)? {
        notes.remove(&name);
    }
    Ok(notes)
}

/// Whether the forge has any big file of a push that did not come to its end.
pub fn some_arrived(unit: &Unit) -> Result<bool> {
    let kept = unit.at.join("notes");
    if !kept.exists() {
        return Ok(false);
    }
    let all = std::fs::read_dir(&kept)?.collect::<std::io::Result<Vec<_>>>()?;
    let all = all.iter().filter(|e| noted(&e.path()).is_some());
    let all: Vec<String> = all
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    let asked = as_objects(unit, &kept, &all)?;
    Ok(lacking(unit, &asked)?.len() < asked.len())
}

/// The note in this file, unless a power cut has left only a part of it.
fn noted(file: &Path) -> Option<String> {
    let text = std::fs::read_to_string(file).ok()?;
    read_note(text.as_bytes()).is_some().then_some(text)
}

/// The file for a note: all of them lie in one folder.
fn as_file(name: &str) -> String {
    name.replace('/', "-")
}

/// Puts these notes into the store and gives the names with the objects, as `lacking` wants them. One git for all: an archive has tens of thousands.
fn as_objects<'a>(
    unit: &Unit,
    kept: &Path,
    names: impl IntoIterator<Item = &'a String>,
) -> Result<Vec<(String, String)>> {
    let names: Vec<&String> = names.into_iter().collect();
    let files: String = names.iter().map(|n| as_file(n) + "\n").collect();
    let write = ["hash-object", "-w", "--no-filters", "--stdin-paths"];
    let ids = unit.store.repo.on(kept).out_in(&write, files.as_bytes())?;
    let ids: Vec<&str> = ids.lines().collect();
    ensure!(ids.len() == names.len(), "git hash-object");
    let both = names.into_iter().zip(ids);
    Ok(both.map(|(n, id)| (n.clone(), id.into())).collect())
}

/// Notes down what a big file is called at the forge.
pub fn note_down(kept: &Path, name: &str, note: &str) -> Result<()> {
    std::fs::create_dir_all(kept)?;
    Ok(std::fs::write(kept.join(as_file(name)), note)?)
}

/// A big file, its size and the name for its note.
type Wanted = (String, u64, String);

/// The big files for which there is no note yet.
pub fn lacking_in(
    head: &Head,
    files: &BTreeMap<String, u64>,
    notes: &BTreeMap<String, String>,
) -> Result<Vec<Wanted>> {
    let mut out = Vec::new();
    for (oid, size) in files {
        let name = note_name(head, oid)?;
        if !notes.contains_key(&name) {
            out.push((oid.clone(), *size, name));
        }
    }
    Ok(out)
}

/// Locks these big files and hands them to the forge. Gives their notes. None: somebody has given the folder other keys meanwhile, and from then on nothing went out.
pub fn hand_over(
    unit: &Unit,
    keys: &dyn KeyServer,
    head: &Head,
    wanted: Vec<Wanted>,
    way: &Way,
) -> Result<Option<BTreeMap<String, String>>> {
    let old = way
        .old
        .map(|(commit, head)| Ok::<_, anyhow::Error>((head, notes_in(unit, commit)?)));
    let sources = Sources {
        unit,
        lying: OnceLock::new(),
        old: old.transpose()?,
    };
    let mut notes = BTreeMap::new();
    // in groups, so that a long list does not lie on the disk a second time as a whole
    for group in portions(wanted, 100, |(_, size, _)| *size) {
        if !(way.same)()? {
            return Ok(None);
        }
        let mut far = Vec::new();
        for (oid, ..) in &group {
            if !sources.copy(oid).exists() && sources.lying(oid)?.is_empty() {
                far.push(oid);
            }
        }
        let far = sources.locked(&far)?;
        if !far.is_empty() {
            // one that is missing after this is named by `lock_one`
            if let Err(e) = fetch_named(way.store, &far) {
                eprintln!("cflk: not every big file could be fetched: {e:#}");
            }
        }
        let (mut ready, mut bad) = (Vec::new(), None);
        for l in side_by_side(&group, |f| lock_one(unit, keys, head, f, way, &sources)) {
            match l {
                Ok(l) => ready.push(l),
                Err(e) => bad = Some(e),
            }
        }
        // Noted down before they are sent, and `arrived` asks the forge which of these it has. The other way round all of the group would be sent again after a death.
        for l in ready.iter().filter(|_| bad.is_none()) {
            note_down(&way.kept, &l.name, &l.note)?;
        }
        let sent = match bad {
            Some(e) => Err(e),
            None => {
                let mut args = vec!["lfs", "push", "--object-id", way.store.remote()?];
                args.extend(ready.iter().map(|l| l.oid.as_str()));
                let sent = way.store.repo.run(&args);
                sent.context("the forge did not take a big file")
            }
        };
        for l in &ready {
            let _ = std::fs::remove_file(&l.at);
        }
        sent?;
        notes.extend(ready.into_iter().map(|l| (l.name, l.note)));
    }
    Ok(Some(notes))
}

/// Fetches the big files that these notes name, as they lie at the forge, into this store.
fn fetch_named(store: &Store, notes: &[(String, String)]) -> Result<()> {
    with_notes(store, notes, |c| {
        // only these, also where git-lfs is set to bring whatever is new anywhere
        let only = ["-c", "lfs.fetchrecentalways=false"];
        let fetch = ["lfs", "fetch", "-I", "", "-X", "", store.remote()?, c];
        store.repo.run(&[&only[..], &fetch].concat())
    })
}

/// Cuts a list into groups of at most `most` pieces and about a gigabyte. The sizes stand in notes that somebody else has written, so any number may come.
pub fn portions<T>(all: Vec<T>, most: usize, size: impl Fn(&T) -> u64) -> Vec<Vec<T>> {
    let (mut out, mut now, mut bytes) = (Vec::new(), Vec::new(), 0u64);
    for t in all {
        let n = size(&t);
        if !now.is_empty() && (now.len() >= most || bytes.saturating_add(n) > 1 << 30) {
            out.push(std::mem::take(&mut now));
            bytes = 0;
        }
        bytes = bytes.saturating_add(n);
        now.push(t);
    }
    if !now.is_empty() {
        out.push(now);
    }
    out
}

/// A big file as the folder's own list names it.
pub struct Tracked {
    pub name: OsString,
    pub oid: String,
    pub size: u64,
    /// How git's list has it: its kind (`100755`: may be run as a program) and the object with the note.
    mode: String,
    id: String,
}

/// The big files among the tracked ones. Of one that both sides changed, and nobody has decided about yet, the version whose note lies there: git's list may not even
/// have that one, when the file was a small one on this side and has become a note only in the joining.
pub fn tracked(g: &Repo) -> Result<Vec<Tracked>> {
    let all = names(&g.bytes(&["ls-files", "-s", "-z"], None)?);
    // "<mode> <object> <stage>\t<name>"
    let all = all.iter().filter_map(|l| {
        let l = l.as_bytes();
        let (what, name) = l.split_at(l.iter().position(|b| *b == b'\t')?);
        let mut w = std::str::from_utf8(what).ok()?.split(' ');
        Some((w.next()?, w.next()?, w.next()?, os(&name[1..])))
    });
    let (all, undecided): (Vec<_>, Vec<_>) = all.partition(|(_, _, stage, _)| *stage == "0");
    let big = among(g, &all.iter().map(|(_, id, ..)| *id).collect::<Vec<_>>())?;
    let one = |mode: &str, id: &str, name: &OsStr, (oid, size): (String, u64)| Tracked {
        name: name.to_os_string(),
        oid,
        size,
        mode: mode.to_string(),
        id: id.to_string(),
    };
    let mut out: Vec<Tracked> = all
        .iter()
        .filter_map(|(mode, id, _, name)| Some(one(mode, id, name, big.get(*id)?.clone())))
        .collect();
    let tree = g.tree.as_deref().context("no folder")?;
    let modes: BTreeMap<&OsStr, &str> = undecided.iter().map(|(m, .., n)| (*n, *m)).collect();
    for (name, mode) in modes {
        let note = small(&tree.join(name)).and_then(|text| read_note(&text));
        out.extend(note.map(|big| one(mode, "", name, big)));
    }
    Ok(out)
}

/// Whether a note lies somewhere in place of its big file. Git says nothing about that: for it the note is the file, unchanged.
pub fn notes_lie(unit: &Unit, g: &Repo) -> Result<bool> {
    // without a rule there are none, and most folders cost no question then
    let rules = if unit.file {
        unit.git.dir.join("info/attributes")
    } else {
        unit.tree().join(".gitattributes")
    };
    if !rules.exists() {
        return Ok(false);
    }
    let mut c = g.cmd(["ls-files", "-z", "--", ":(attr:filter=lfs)"]);
    let o = c.env_remove("GIT_LITERAL_PATHSPECS").output()?;
    ensure!(
        o.status.success(),
        "git ls-files: {}",
        String::from_utf8_lossy(&o.stderr).trim()
    );
    let tree = unit.tree();
    Ok(names(&o.stdout)
        .iter()
        .any(|n| small(&tree.join(n)).is_some_and(|t| read_note(&t).is_some())))
}

/// Whether git-lfs is told on this computer to leave the notes until somebody asks for a big file: a notebook on a mobile line must not fetch an archive with
/// each `cflk open`. It has two ways to say so, and there is no third one of ours: what holds for the big files of the repository around it holds for locked ones.
pub fn on_demand(unit: &Unit) -> Result<bool> {
    let said = std::env::var("GIT_LFS_SKIP_SMUDGE").unwrap_or_default();
    if !said.is_empty() {
        let yes = ["1", "true", "t", "yes", "y", "on"];
        return Ok(yes.contains(&said.to_lowercase().as_str()));
    }
    // `git lfs install --skip-smudge`. Not asked in the locked folder: that has a filter of its own, so that big files are kept apart on every computer.
    let mut c = plain();
    let o = c
        .args(["config", "--get", "filter.lfs.process"])
        .current_dir(&unit.top)
        .stdin(Stdio::null())
        .output()?;
    let set = String::from_utf8_lossy(&o.stdout);
    Ok(set.split_whitespace().any(|w| w == "--skip"))
}

/// Whether git-lfs has its copy of a big file here, so that it need not be fetched.
pub fn is_copied(unit: &Unit, f: &Tracked) -> bool {
    object_path(unit.git.dir.clone(), &f.oid).exists()
}

/// The hash of the content of a Git object.
pub fn content(g: &Repo, object: &str) -> Result<String> {
    let mut c = g
        .cmd(["cat-file", "blob", object])
        .stdout(Stdio::piped())
        .spawn()?;
    let sum = hash(c.stdout.take().context("no output")?)?;
    ensure!(c.wait()?.success(), "git cat-file failed");
    Ok(sum)
}

/// As git-lfs names a content.
pub fn hash(mut from: impl Read) -> Result<String> {
    let mut sum = Hashing::new(std::io::sink());
    std::io::copy(&mut from, &mut sum)?;
    Ok(sum.oid())
}

/// What lies at this place, when it is so small that it can be a note.
fn small(file: &Path) -> Option<Vec<u8>> {
    let small = std::fs::symlink_metadata(file).is_ok_and(|m| m.is_file() && m.len() < 1024);
    small.then(|| std::fs::read(file).ok()).flatten()
}

/// The note that lies at this place instead of its big file: hash and size of that one.
pub fn note_at(file: &Path) -> Option<(String, u64)> {
    small(file).and_then(|text| read_note(&text))
}

/// Whether in the place of a big file lies not that one but the small note that names it.
pub fn is_only_a_note(tree: &Path, f: &Tracked) -> bool {
    let note = note_at(&tree.join(&f.name));
    note.is_some_and(|(oid, size)| oid == f.oid && size == f.size)
}

/// Git asks this when both sides have another note than the one before (`merge.lfs.driver`). Two versions of a film cannot be joined. So this side's stays, as with
/// every other file that is no text, and somebody has to decide: false. But one side may only have made a note of what was a small file before, and then git has
/// turned the old one into the same note by now, and there is only one new version.
pub fn merge(began: &Path, ours: &Path, theirs: &Path) -> Result<bool> {
    let [old, own, new] = [began, ours, theirs].map(std::fs::read);
    let (old, own, new) = (old?, own?, new?);
    if own == old && new != old {
        std::fs::write(ours, &new)?; // where git looks for what comes of it
    }
    Ok(own == old || new == old || own == new)
}

/// The big files of which both sides have a version, and nobody has decided yet.
pub fn undecided(g: &Repo) -> Result<Vec<OsString>> {
    let all = names(&g.bytes(&["ls-files", "--unmerged", "-z"], None)?);
    // "<kind> <object> <2: this side, 3: the other one>\t<name>"
    let all: Vec<(&str, &OsStr)> = all
        .iter()
        .filter_map(|l| {
            let at = l.as_bytes().iter().position(|b| *b == b'\t')?;
            let (what, name) = l.as_bytes().split_at(at);
            let what = std::str::from_utf8(what).ok()?.strip_suffix(" 3")?;
            Some((what.split_once(' ')?.1, os(&name[1..])))
        })
        .collect();
    let notes = among(g, &all.iter().map(|(id, _)| *id).collect::<Vec<_>>())?;
    let big = all.iter().filter(|(id, _)| notes.contains_key(*id));
    Ok(big.map(|(_, name)| name.to_os_string()).collect())
}

/// The notes of a state: name and Git object.
fn notes_in(unit: &Unit, commit: &str) -> Result<BTreeMap<String, String>> {
    let all = unit.store.repo.out(&["ls-tree", "-r", commit, "l/"])?;
    all.lines()
        .map(|l| {
            let (what, name) = l.split_once('\t').context("git ls-tree")?;
            let id = what.rsplit(' ').next().context("git ls-tree")?;
            Ok((name.to_string(), id.to_string()))
        })
        .collect()
}

/// A commit in the store that holds only these notes, for git-lfs, which works by commits; with a reference, without one it does nothing.
fn with_notes<T>(
    store: &Store,
    notes: &[(String, String)],
    f: impl FnOnce(&str) -> Result<T>,
) -> Result<T> {
    let r = &store.repo;
    let list = notes.iter().enumerate();
    let list: String = list
        .map(|(k, (_, id))| format!("100644 blob {id}\t{k}\n"))
        .collect();
    let commit = store.commit(&r.out_in(&["mktree"], list.as_bytes())?)?;
    let name = format!("refs/ask/{}", crate::store::random_hex(8));
    r.out(&["update-ref", &name, &commit])?;
    let done = f(&commit);
    r.out(&["update-ref", "-d", &name])?;
    done
}

/// Which of these locked big files (name and Git object of the note) the forge does not have.
fn lacking(unit: &Unit, notes: &[(String, String)]) -> Result<BTreeSet<String>> {
    let mut gone = BTreeSet::new();
    if notes.is_empty() {
        return Ok(gone);
    }
    if let Some(dir) = on_this_disk(&address(unit)?)? {
        // git-lfs does not ask there, it copies
        for (name, id) in notes {
            let note = ["cat-file", "blob", id];
            let note = unit.store.repo.bytes(&note, None)?;
            let (locked, size) =
                read_note(&note).context("the note of a big file cannot be read")?;
            // cut short or damaged counts as lost; a real forge compares the size too, and checked the content when it came in
            if !is_whole(&object_path(dir.clone(), &locked), &locked, size) {
                gone.insert(name.clone());
            }
        }
        return Ok(gone);
    }
    // Git-lfs asks for a hundred at a time, and of each hundred it names only the first one that is missing. So the rest is asked for again, one by one, until nothing
    // more is missing: whoever took a missing one for a good one would clear away the last copy of it.
    let mut left = notes.to_vec();
    for at_a_time in std::iter::once("100").chain(std::iter::repeat("1")) {
        let named = named_as_lacking(unit, &left, at_a_time)?;
        if named.is_empty() {
            break;
        }
        left.retain(|(name, _)| !named.contains(name));
        gone.extend(named);
        if left.is_empty() {
            break;
        }
    }
    Ok(gone)
}

/// Some that the forge lacks; none when it has all of them. Asked for a commit whose big files are not on this computer, `git lfs push` sends nothing and fails with
/// the name of such a one.
fn named_as_lacking(
    unit: &Unit,
    notes: &[(String, String)],
    at_a_time: &str,
) -> Result<BTreeSet<String>> {
    let (r, remote) = (&unit.store.repo, unit.store.remote()?);
    with_notes(&unit.store, notes, |commit| {
        let few = format!("lfs.transfer.batchSize={at_a_time}");
        let all = ["-c", "lfs.allowincompletepush=false", "-c", &few];
        let mut c = r.cmd(all);
        let o = c.args(["lfs", "push", remote, commit]);
        let o = o.env("LC_ALL", "C").output()?;
        if o.status.success() {
            return Ok(BTreeSet::new());
        }
        let said = String::from_utf8_lossy(&o.stdout);
        // "  (missing) <name> (<hash>)", and the names are the numbers that `with_notes` gave them
        let which = |l: &str| {
            let name = l.trim().strip_prefix("(missing) ")?.split(' ').next()?;
            Some(notes.get(name.parse::<usize>().ok()?)?.0.clone())
        };
        let gone: BTreeSet<String> = said.lines().filter_map(which).collect();
        ensure!(
            !gone.is_empty(),
            "the forge does not say which big files it has: {}",
            String::from_utf8_lossy(&o.stderr).trim()
        );
        Ok(gone)
    })
}

/// Where git-lfs asks for the big files of this repository: beside the repository itself, or where the settings say (`lfs.url`, `remote.<name>.lfsurl`).
fn address(unit: &Unit) -> Result<String> {
    let remote = unit.store.remote()?;
    let said = unit.store.repo.out(&["lfs", "env"])?;
    // "Endpoint=<address> (auth=…)" for `origin`, "Endpoint (<name>)=…" for another one
    let of = |l: &str| {
        let (name, rest) = l.strip_prefix("Endpoint")?.split_once('=')?;
        let ours = match name.trim() {
            "" => remote == "origin",
            n => n == format!("({remote})"),
        };
        let url = rest.rsplit_once(" (auth=").map_or(rest, |(url, _)| url);
        (ours && !url.is_empty()).then(|| url.to_string())
    };
    let one = said.lines().find_map(of);
    one.with_context(|| format!("git-lfs does not say where the big files of {remote} are"))
}

/// The repository of a forge that is only a folder on this computer or on a drive.
fn on_this_disk(url: &str) -> Result<Option<PathBuf>> {
    let folder = Path::new(url.strip_prefix("file://").unwrap_or(url));
    if !folder.is_absolute() || !folder.is_dir() {
        return Ok(None);
    }
    let ask = ["rev-parse", "--path-format=absolute", "--git-common-dir"];
    let dir = Repo::bare(folder).out(&ask);
    let dir = dir.or_else(|_| Repo::bare(folder.join(".git")).out(&ask))?;
    Ok(Some(dir.into()))
}

/// Where the locked form of a big file can be read.
pub enum At {
    Disk(File),
    /// Where the forge is asked for big files, and by which hash and size it knows this one.
    Forge {
        url: String,
        oid: String,
        size: u64,
    },
}

/// The locked form of a big file, and the name it was locked under.
pub fn locked_form(unit: &Unit, oid: &str) -> Result<(String, At)> {
    let memo = unit.memo()?;
    let (r, name) = (&unit.store.repo, note_name(&memo.head, oid)?);
    ensure!(
        !memo.commit.is_empty(),
        "the forge has nothing of this folder"
    );
    if !r.has(&memo.commit)? {
        unit.store.fetch(&unit.id)?; // somebody has cleared the store away
    }
    let note = r.bytes(
        &["cat-file", "blob", &format!("{}:{name}", memo.commit)],
        None,
    );
    let note = note.context("the forge does not have this big file")?;
    let locked = read_note(&note).filter(|(_, size)| *size > 0);
    let (oid, size) = locked.context("the note of a big file cannot be read")?;
    let url = address(unit)?;
    let Some(dir) = on_this_disk(&url)? else {
        return Ok((name, At::Forge { url, oid, size }));
    };
    let file = File::open(object_path(dir, &oid));
    let file = file.context("the forge does not have this big file")?;
    Ok((name, At::Disk(file)))
}

fn is_whole(file: &Path, oid: &str, size: u64) -> bool {
    let mut sum = Hashing::new(std::io::sink());
    let read = File::open(file).and_then(|mut f| {
        if f.metadata()?.len() == size {
            std::io::copy(&mut f, &mut sum)
        } else {
            Ok(0)
        }
    });
    read.is_ok() && sum.n == size && sum.oid() == oid
}

/// git-lfs keeps a copy of every big file beside the open one, so an archive takes its size twice on this disk. Those copies go that the forge
/// holds locked, after asking it for each; git-lfs fetches one again when an older version is wanted. `git lfs prune` would not do: it keeps the
/// copies of the files that lie open right now, which are nearly all of them. Returns the bytes that became free.
pub fn make_room(unit: &Unit, head: &Head, commit: &str) -> Result<u64> {
    let there = notes_in(unit, commit)?;
    let below = |p: &Path| -> Vec<PathBuf> {
        let all = std::fs::read_dir(p).into_iter().flatten().flatten();
        all.map(|e| e.path()).collect()
    };
    let (mut copies, mut asked) = (Vec::new(), Vec::new());
    let shelves = below(&unit.git.dir.join("lfs/objects"));
    for file in shelves
        .iter()
        .flat_map(|a| below(a))
        .flat_map(|b| below(&b))
    {
        let oid = file
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        if let Some((name, id)) = there.get_key_value(&note_name(head, oid)?) {
            asked.push((name.clone(), id.clone()));
            copies.push((name, file));
        }
    }
    let gone = lacking(unit, &asked)?;
    let mut bytes = 0;
    for (_, file) in copies.iter().filter(|(name, _)| !gone.contains(*name)) {
        bytes += file.metadata()?.len();
        std::fs::remove_file(file)?;
    }
    if !gone.is_empty() {
        eprintln!("cflk: WARNING: the forge does not have {} big file(s) that it should have; the copies here stay", gone.len());
    }
    Ok(bytes)
}

/// The push that names them has succeeded.
pub fn done(unit: &Unit) -> Result<()> {
    match std::fs::remove_dir_all(unit.at.join("notes")) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

/// Writes the content of a big file to `to`, and checks on the way that it is the right one. What is not is taken away again.
fn write_checked(mut from: impl Read, oid: &str, to: &Path) -> Result<()> {
    let done = (|| {
        let mut out = Hashing::new(BufWriter::with_capacity(1 << 20, File::create(to)?));
        std::io::copy(&mut from, &mut out)?;
        out.flush()?;
        ensure!(
            out.oid() == oid,
            "the opened big file is not the one that was asked for"
        );
        Ok(())
    })();
    if done.is_err() {
        let _ = std::fs::remove_file(to);
    }
    done
}

/// Where the big files of a folder lie in the other working copies of the repository (`git worktree`), by their hash. Whoever is at work there may be changing one,
/// so each is checked. When these cannot be read, all of it comes from the forge, as on another computer.
fn next_door(unit: &Unit) -> BTreeMap<String, Vec<PathBuf>> {
    let mut out: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
    for n in copies::near(unit).unwrap_or_default() {
        let tree = n.tree();
        let there = n.ask().and_then(|g| tracked(&g)).unwrap_or_default();
        for f in there.iter().filter(|f| !is_only_a_note(&tree, f)) {
            out.entry(f.oid.clone())
                .or_default()
                .extend([tree.join(&f.name), object_path(n.git.dir.clone(), &f.oid)]);
        }
    }
    out
}

/// Copies a file from this disk, if it is the right one. The system does it: on a disk that can give two files the same blocks (btrfs, XFS, ZFS) it takes no room.
fn cloned(from: &Path, oid: &str, to: &Path) -> bool {
    let copy = || -> std::io::Result<bool> {
        std::io::copy(&mut File::open(from)?, &mut File::create(to)?)?;
        let mut sum = Hashing::new(std::io::sink());
        std::io::copy(&mut File::open(to)?, &mut sum)?;
        Ok(sum.oid() == oid)
    };
    let good = copy().unwrap_or(false);
    if !good {
        let _ = std::fs::remove_file(to);
    }
    good
}

/// The big files of older versions, on their way from the repository around a folder into its own: they go where git-lfs keeps the folder's copies, and `send` locks
/// them from there. `files`: their size, and a name. What this computer does not have comes from the forge, where it is still an open big file of that repository. One
/// that cannot be had stops everything, because without it nobody could ever open that version.
pub fn take_over(
    unit: &Unit,
    around: &Repo,
    files: &BTreeMap<String, (u64, String)>,
) -> Result<()> {
    if files.is_empty() {
        return Ok(());
    }
    unit.store.make()?;
    let there = match unit.last()? {
        Some((commit, head)) => Some((notes_in(unit, &commit)?, head)),
        None => None,
    };
    let place = |oid: &str| object_path(unit.git.dir.clone(), oid);
    // Of some the forge has the locked form already: a version from after the locking names them too. But a note is not the file, and it may have lost that. So it is asked: once
    // the open history is let go of there is nothing left to make it good with. `send` locks those anew, see `Again::Big`.
    let mut known = BTreeMap::new();
    if let Some((notes, head)) = &there {
        for oid in files.keys() {
            let note = notes.get_key_value(&note_name(head, oid)?);
            known.extend(note.map(|(name, id)| (oid, (name.clone(), id.clone()))));
        }
    }
    let gone = lacking(unit, &known.values().cloned().collect::<Vec<_>>())?;
    known.retain(|_, (name, _)| !gone.contains(name));
    let wanted: Vec<_> = files
        .iter()
        .filter(|(oid, _)| !known.contains_key(oid) && !place(oid).exists())
        .map(|(oid, (size, name))| (oid, *size, name))
        .collect();
    let said = around.out(&["lfs", "env"])?;
    let media = said.lines().find_map(|l| l.strip_prefix("LocalMediaDir="));
    let media = Path::new(media.context("git-lfs does not say where it keeps its copies")?);
    let aside = unit.git.dir.join("lfs/tmp");
    std::fs::create_dir_all(&aside)?;
    // a file has its name only when all of it is there: a death in the middle must not leave half a film behind as the whole one
    let into = |made: &Path, oid: &str| -> Result<()> {
        let to = place(oid);
        std::fs::create_dir_all(to.parent().context("no folder")?)?;
        std::fs::rename(made, to)?;
        Ok(())
    };
    let copied = side_by_side(&wanted, |(oid, ..)| {
        let from = media.join(&oid[..2]).join(&oid[2..4]).join(oid);
        let made = aside.join(format!("cflk-{}", crate::store::random_hex(8)));
        let good = cloned(&from, oid, &made);
        if good {
            into(&made, oid)?;
        }
        anyhow::Ok(good)
    });
    let mut missing = Vec::new();
    for (one, copied) in wanted.into_iter().zip(copied) {
        if !copied? {
            missing.push(one);
        }
    }
    let r = &unit.store.repo;
    let here = Sources {
        unit,
        lying: OnceLock::new(),
        old: None,
    };
    for some in portions(missing, 100, |(_, size, _)| *size) {
        let mut notes = Vec::new();
        for (oid, size, _) in &some {
            let note = note_text(oid, *size);
            let id = r.out_in(&["hash-object", "-w", "--stdin"], note.as_bytes())?;
            notes.push((oid.to_string(), id));
        }
        let got = fetch_named(&unit.store, &notes);
        for (oid, size, name) in some {
            let from = object_path(r.dir.clone(), oid);
            if !is_whole(&from, oid, size) {
                if !here.lying(oid)?.is_empty() {
                    continue; // the newest version has it too, and `send` takes it from there
                }
                let why = got.err().map_or(String::new(), |e| format!(" ({e:#})"));
                bail!("{name}, a big file of {size} bytes in an older version, is not on this computer, and the forge does not give it{why}. Nothing was changed. Without it that version could never be opened again; `git lfs fetch --all` in another clone may still have it");
            }
            into(&from, oid)?;
        }
    }
    Ok(())
}

/// Opens one locked big file.
fn unlock(
    unit: &Unit,
    keys: &dyn KeyServer,
    name: &str,
    oid: &str,
    from: impl Read,
    to: &Path,
) -> Result<()> {
    let from = BufReader::with_capacity(1 << 20, from);
    write_checked(seal::open(keys, &unit.id, name, from)?, oid, to)
}

/// Puts big files in the place of their notes, many at once: one by one, as git asks for them while it writes files, each would cost its own journeys
/// to the forge. And git would hold each file in memory as a whole, which ends with a film of 20 GB. What cannot be had is left out, and its note stays.
pub fn bring(unit: &Unit, keys: &dyn KeyServer, files: &[Tracked]) -> Result<()> {
    let mut places: BTreeMap<&str, Vec<&Tracked>> = BTreeMap::new();
    for f in files {
        places.entry(&f.oid).or_default().push(f);
    }
    let memo = unit.memo()?;
    // before the first push has arrived the forge has none, but git-lfs has its copies here
    let there = match memo.commit.as_str() {
        "" => BTreeMap::new(),
        c => notes_in(unit, c)?,
    };
    let (new, tree) = (unit.beside()?.join("new"), unit.tree());
    std::fs::create_dir_all(&new)?;
    let all: Vec<(&str, Vec<&Tracked>)> = places.into_iter().collect();
    // git-lfs may have a copy here from before. It is hashed too: one that is damaged would lie there as the right file, and nobody would notice.
    let mut copied = side_by_side(&all, |(oid, _)| {
        let copy = File::open(object_path(unit.git.dir.clone(), oid));
        copy.is_ok_and(|c| write_checked(c, oid, &new.join(oid)).is_ok())
    });
    // Another working copy on this computer may have it: that costs the disk only, and no journey.
    if copied.contains(&false) {
        let near = next_door(unit);
        let one = |((oid, _), copied): &(&(&str, Vec<&Tracked>), bool)| {
            let from = near.get(*oid).into_iter().flatten();
            *copied || from.into_iter().any(|f| cloned(f, oid, &new.join(oid)))
        };
        copied = side_by_side(&all.iter().zip(copied).collect::<Vec<_>>(), one);
    }
    let (mut list, mut notes) = (Vec::new(), Vec::new());
    for ((oid, places), copied) in all.into_iter().zip(copied) {
        let name = note_name(&memo.head, oid)?;
        let note = there.get(&name);
        if let (false, Some(id)) = (copied, note) {
            notes.push((name.clone(), id.clone()));
        }
        list.push((oid, name, note, copied, places));
    }
    let r = &unit.store.repo;
    if !notes.is_empty() {
        if let Err(e) = fetch_named(&unit.store, &notes) {
            eprintln!("cflk: not every big file could be fetched: {e:#}");
        }
    }
    let done = side_by_side(&list, |(oid, name, note, copied, places)| {
        let (made, mut whole) = (new.join(oid), Vec::new());
        if !copied {
            let Some(id) = note else {
                return Ok(whole);
            };
            let note = r.bytes(&["cat-file", "blob", id], None)?;
            let (locked, _) = read_note(&note).context("the note of a big file cannot be read")?;
            let locked = object_path(r.dir.clone(), &locked);
            let Ok(from) = File::open(&locked) else {
                return Ok(whole);
            };
            let done = unlock(unit, keys, name, oid, from, &made);
            std::fs::remove_file(&locked)?;
            done?;
        }
        for (k, f) in places.iter().enumerate() {
            let one = new.join(format!("{oid}.{k}"));
            if k + 1 < places.len() {
                std::fs::copy(&made, &one)?;
            } else {
                std::fs::rename(&made, &one)?;
            }
            if f.mode == "100755" {
                use std::os::unix::fs::PermissionsExt;
                let mode = one.metadata()?.permissions().mode();
                // whoever may read it may run it, as git does it
                let mode = mode | (mode & 0o444) >> 2;
                std::fs::set_permissions(&one, std::fs::Permissions::from_mode(mode))?;
            }
            // A file as young as git's list could be changed in the same moment, so git reads it once more with the next question, and through git-lfs that
            // writes a second copy. This one is older, and any change makes it younger.
            let then = std::time::SystemTime::now() - std::time::Duration::from_secs(2);
            File::options().write(true).open(&one)?.set_modified(then)?;
            whole.push((*f, one));
        }
        anyhow::Ok(whole)
    });
    // Only a file that is whole and on the disk takes the place of its note, or half a film would be taken for somebody's change.
    let (mut j, mut failed) = (Journal::default(), Vec::new());
    for one in done {
        match one {
            Err(e) => failed.push(e),
            Ok(all) => {
                for (f, made) in all {
                    // first the mark: only the note gives way, and not what an editor saves there in this very moment
                    let here = unit.lies_here(&f.name)?;
                    if is_only_a_note(&tree, f) {
                        let step = unit.step(j.steps.len(), &f.name, here, Some(&made))?;
                        j.steps.push(step);
                    }
                }
            }
        }
    }
    unit.begin(&j)?;
    for s in &j.steps {
        unit.exchange(s)?;
    }
    unit.end(&j)?;
    for e in failed {
        // without the key server or the right none of the others will open either
        if e.downcast_ref::<crate::keys::KeyError>().is_some() {
            return Err(e);
        }
        eprintln!("cflk: {e:#}");
    }
    let there = files.iter().filter(|f| !is_only_a_note(&tree, f));
    known(&unit.open()?, &there.collect::<Vec<_>>())
}

/// Tells git that these big files lie there. It has noted the size of the note, so it takes the file for changed without looking at it. Written into its
/// list once more, an entry has no size; then git reads the file, compares and notes the right one. Not `git add`: that would take in what somebody may
/// have saved there just now. And only the lines that still stand there: a film is on its way for a while, and meanwhile somebody may have taken it out, or have
/// noted another one.
pub fn known(g: &Repo, files: &[&Tracked]) -> Result<()> {
    if files.is_empty() {
        return Ok(());
    }
    let now = names(&g.bytes(&["ls-files", "--stage", "-z"], None)?);
    let now: BTreeSet<&[u8]> = now.iter().map(|l| l.as_bytes()).collect();
    let line = |f: &&Tracked| {
        let what = format!("{} {} 0\t", f.mode, f.id);
        [what.as_bytes(), f.name.as_bytes()].concat()
    };
    let mut all = files.iter().map(line).collect::<Vec<_>>();
    all.retain(|l| now.contains(&l[..]));
    let all = all
        .iter()
        .flat_map(|l| [l, &b"\0"[..]].concat())
        .collect::<Vec<u8>>();
    if !all.is_empty() {
        g.feed(&["update-index", "-z", "--index-info"], &all)?;
        let _ = g.ok(&["update-index", "-q", "--refresh"]);
    }
    Ok(())
}

/// Stands in for git-lfs in our own calls of git. For a file it gives the note, as git-lfs does, but keeps no copy; and in place of a file it leaves the
/// note, which `bring` then replaces. The conversation is described in gitattributes(5), "Long Running Filter Process": packets, each with its length in
/// front as four hexadecimal digits; 0000 ends a list.
pub fn filter(from: impl Read, to: impl Write) -> Result<()> {
    let (mut from, mut to) = (
        BufReader::with_capacity(1 << 17, from),
        BufWriter::with_capacity(1 << 17, to),
    );
    // false: the end of a list
    let mut packet = |buf: &mut Vec<u8>| -> std::io::Result<bool> {
        let mut size = [0; 4];
        from.read_exact(&mut size)?;
        let size = std::str::from_utf8(&size).ok();
        let size = size.and_then(|s| usize::from_str_radix(s, 16).ok());
        let size = size.ok_or(std::io::ErrorKind::InvalidData)?;
        buf.resize(size.saturating_sub(4), 0);
        from.read_exact(buf)?;
        Ok(size > 0)
    };
    let mut say = |list: &[&[u8]]| -> std::io::Result<()> {
        for p in list {
            write!(to, "{:04x}", p.len() + 4)?;
            to.write_all(p)?;
        }
        to.write_all(b"0000")?;
        to.flush()
    };
    let mut buf = Vec::new();
    while packet(&mut buf)? {} // git-filter-client, version=2
    say(&[b"git-filter-server\n", b"version=2\n"])?;
    while packet(&mut buf)? {} // what git could ask for
    say(&[b"capability=clean\n", b"capability=smudge\n"])?;
    loop {
        match packet(&mut buf) {
            // git has hung up: that is how it ends
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(()),
            more => ensure!(more?, "git asks for nothing"),
        }
        let clean = match buf.as_slice() {
            b"command=clean\n" => true,
            b"command=smudge\n" => false,
            _ => bail!("git asks for something unknown"),
        };
        while packet(&mut buf)? {} // the name and more, which does not matter
        let (mut sum, mut text) = (Hashing::new(std::io::sink()), Vec::new());
        while packet(&mut buf)? {
            // of a film only the beginning is kept, which is enough to see that it is no note
            if !clean || text.len() < 1024 {
                text.extend(&buf);
            }
            if clean {
                sum.write_all(&buf)?;
            }
        }
        // a note stays what it is, and an empty file too
        if clean && sum.n > 0 && (sum.n >= 1024 || read_note(&text).is_none()) {
            let n = sum.n;
            text = if n < 1024 && in_doubt(&text) {
                by_git_lfs(&text)?
            } else {
                note_text(&sum.oid(), n).into()
            };
        }
        say(&[b"status=success\n"])?;
        say(&text.chunks(65516).collect::<Vec<_>>())?;
        say(&[])?; // nothing to add to the status
    }
}

/// Whether git-lfs might take a text for a note that it would not write like this itself: with an empty line in it, for example. It looks for these words first.
fn in_doubt(text: &[u8]) -> bool {
    let words: [&[u8]; 3] = [b"git-lfs", b"git-media", b"hawser"];
    let holds = |w: &&[u8]| text.windows(w.len()).any(|t| t == *w);
    words.iter().any(holds)
}

/// What `git add` makes of a small text. The filter has to say the same, or such a file would look changed for ever; so in doubt git-lfs itself is asked.
fn by_git_lfs(text: &[u8]) -> Result<Vec<u8>> {
    // git has told us its repository (`GIT_DIR`), and git-lfs has to be told the same: beside a single locked file it would find the one around it
    let mut c = Command::new("git-lfs");
    for v in SECRET {
        c.env_remove(v);
    }
    c.arg("clean").stdin(Stdio::piped()).stdout(Stdio::piped());
    let mut c = c.spawn().context("git-lfs cannot be started")?;
    c.stdin.take().context("no input")?.write_all(text)?;
    let o = c.wait_with_output()?;
    ensure!(o.status.success(), "git-lfs clean: {}", o.status);
    Ok(o.stdout)
}

/// Fetches one big file, opened, into the open repository's own place for such files in progress.
fn fetch(
    unit: &Unit,
    keys: &dyn KeyServer,
    head: &Head,
    commit: &str,
    oid: &str,
) -> Result<PathBuf> {
    let (r, name) = (&unit.store.repo, note_name(head, oid)?);
    let note = r
        .bytes(&["cat-file", "blob", &format!("{commit}:{name}")], None)
        .context("the forge does not have this big file")?;
    let (locked, _) = read_note(&note).context("the note of a big file cannot be read")?;
    let mut c = r
        .cmd(["lfs", "smudge"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()?;
    c.stdin.take().context("no input")?.write_all(&note)?;
    let dir = unit.git.dir.join("lfs/tmp");
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!("cflk-{}", crate::store::random_hex(8)));
    let from = c.stdout.take().context("no output")?;
    let got = unlock(unit, keys, &name, oid, from, &path);
    let ended = c.wait()?;
    let _ = std::fs::remove_file(object_path(r.dir.clone(), &locked)); // git-lfs keeps the locked form; nobody needs it here
    if !ended.success() {
        got.context("git-lfs could not fetch a locked big file")?;
    } else {
        got?;
    }
    Ok(path)
}

/// The conversation with git-lfs (its "custom transfer agent"). Uploads were already done by the push itself.
pub fn agent(unit: &Unit) -> Result<()> {
    let mut ready: Option<(Box<dyn KeyServer>, Head, String)> = None;
    let _hold = unit.store.hold()?;
    let mut out = std::io::stdout().lock();
    for line in std::io::stdin().lock().lines() {
        let v: Value = serde_json::from_str(&line?)?;
        let oid = v["oid"].as_str().unwrap_or("").to_string();
        let answer = match v["event"].as_str().unwrap_or("") {
            "init" => json!({}),
            "terminate" => break,
            "upload" => json!({"event": "complete", "oid": oid}),
            "download" => {
                let got = (|| {
                    if ready.is_none() {
                        let keys = crate::keys::from_environment()?;
                        // whoever asks for big files has just fetched the state that names them
                        let memo = unit.memo()?;
                        ensure!(
                            !memo.commit.is_empty(),
                            "the forge has nothing of this folder"
                        );
                        ready = Some((keys, memo.head, memo.commit));
                    }
                    let (keys, head, commit) = ready.as_ref().context("not ready")?;
                    if read_note(note_text(&oid, 0).as_bytes()).is_none() {
                        bail!("git-lfs asked for something that is no big file");
                    }
                    fetch(unit, keys.as_ref(), head, commit, &oid)
                })();
                match got {
                    Ok(p) => json!({"event": "complete", "oid": oid, "path": p}),
                    Err(e) => {
                        json!({"event": "complete", "oid": oid, "error": {"code": 1, "message": format!("{e:#}")}})
                    }
                }
            }
            _ => continue,
        };
        writeln!(out, "{answer}")?;
        out.flush()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What git-lfs writes is a note, and nothing else: whatever else it is, somebody has written it.
    #[test]
    fn a_note_is_what_git_lfs_writes() {
        let oid = "0a".repeat(32);
        let good = note_text(&oid, 7);
        let (first, rest) = good.split_once('\n').unwrap();
        let (which, size) = rest.split_once('\n').unwrap();
        assert_eq!(read_note(good.as_bytes()), Some((oid.clone(), 7)));
        for bad in [
            format!("{good}see page 3\n"),
            format!("{first}\nsee page 3\n{rest}"),
            format!("{first}\next-0-pack sha256:{oid}\n{rest}"),
            format!("{first}\n\n{rest}"),
            format!("{first}\n{size}{which}\n"),
            format!("{first}\n{which}\n"),
            good.trim_end().into(),
            rest.into(),
        ] {
            assert_eq!(read_note(bad.as_bytes()), None, "{bad}");
        }
    }
}
