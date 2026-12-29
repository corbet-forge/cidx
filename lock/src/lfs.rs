//! Big files. In the open folder they are ordinary Git LFS files; at the forge their locked form is an ordinary Git LFS file of the repository, so
//! the forge's own store, limits and copies apply. The note under `l/` leads from one to the other.

use crate::{
    git::Repo,
    keys::KeyServer,
    seal,
    store::{Head, Scratch},
    unit::Unit,
};
use anyhow::{bail, ensure, Context, Result};
use hmac::{Hmac, KeyInit, Mac};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{BufRead, BufReader, BufWriter, Write},
    path::{Path, PathBuf},
    process::Stdio,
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
    let ids = unit
        .git
        .out_in(&["rev-list", "--objects", "--stdin"], revs.as_bytes())?;
    let ids: Vec<&str> = ids.lines().filter_map(|l| l.split(' ').next()).collect();
    Ok(among(&unit.git, &ids)?.into_values().collect())
}

/// Which of these Git objects are LFS notes: the object, and hash and size of the big file.
pub fn among(git: &Repo, ids: &[&str]) -> Result<BTreeMap<String, (String, u64)>> {
    let ids: String = ids.iter().map(|i| format!("{i}\n")).collect();
    let small: String = git
        .out_in(
            &[
                "cat-file",
                "--batch-check=%(objecttype) %(objectsize) %(objectname)",
            ],
            ids.as_bytes(),
        )?
        .lines()
        .filter_map(|l| {
            let mut w = l.split(' ');
            (w.next()? == "blob" && w.next()?.parse::<u64>().ok()? < 1024)
                .then(|| format!("{}\n", w.next().unwrap_or("")))
        })
        .collect();
    let text = git.bytes(&["cat-file", "--batch"], Some(small.as_bytes()))?;
    let (mut out, mut rest) = (BTreeMap::new(), &text[..]);
    while let Some(end) = rest.iter().position(|b| *b == b'\n') {
        let first = String::from_utf8_lossy(&rest[..end]).into_owned(); // "<object> blob <size>"
        let mut w = first.split(' ');
        let id = w.next().context("git cat-file")?;
        let size: usize = w
            .nth(1)
            .and_then(|s| s.parse().ok())
            .context("git cat-file")?;
        if let Some(big) = read_note(rest.get(end + 1..end + 1 + size).context("git cat-file")?) {
            out.insert(id.to_string(), big);
        }
        rest = rest.get(end + 2 + size..).unwrap_or(&[]);
    }
    Ok(out)
}

pub fn read_note(text: &[u8]) -> Option<(String, u64)> {
    let t = std::str::from_utf8(text).ok()?;
    if !t.starts_with("version https://git-lfs.github.com/spec/v1\n") {
        return None;
    }
    let oid = t.lines().find_map(|l| l.strip_prefix("oid sha256:"))?;
    let size = t
        .lines()
        .find_map(|l| l.strip_prefix("size "))?
        .parse()
        .ok()?;
    (oid.len() == 64 && oid.bytes().all(|b| b.is_ascii_hexdigit())).then(|| (oid.to_string(), size))
}

fn object_path(root: PathBuf, oid: &str) -> PathBuf {
    root.join("lfs/objects")
        .join(&oid[..2])
        .join(&oid[2..4])
        .join(oid)
}

struct Hashing<W> {
    to: W,
    sum: Sha256,
    n: u64,
}
impl<W: Write> Write for Hashing<W> {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        let n = self.to.write(b)?;
        self.sum.update(&b[..n]);
        self.n += n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.to.flush()
    }
}

/// Locks the big files that the forge does not have yet and hands them to it. Returns the notes for the next commit. `sure`: also asks whether
/// it really has those it should have, and sends them again if not.
pub fn send(
    unit: &Unit,
    keys: &dyn KeyServer,
    head: &Head,
    commit: Option<&str>,
    files: &BTreeMap<String, u64>,
    sure: bool,
) -> Result<BTreeMap<String, String>> {
    let mut there = match commit {
        Some(c) => notes_in(unit, c)?,
        None => BTreeMap::new(),
    };
    if sure {
        let mut asked = Vec::new();
        for oid in files.keys() {
            if let Some((name, id)) = there.get_key_value(&note_name(head, oid)?) {
                if is_here(unit, oid) {
                    asked.push((name.clone(), id.clone()));
                }
            }
        }
        for name in lacking(unit, &asked)? {
            there.remove(&name);
        }
    }
    // Uploads of an earlier push that did not come to its end. An archive takes hours over a home line; what has arrived is not sent again.
    let kept = unit.at.join("notes");
    let mut notes = BTreeMap::new();
    if kept.exists() {
        let mut asked = Vec::new();
        for oid in files.keys() {
            let name = note_name(head, oid)?;
            if there.contains_key(&name) {
                continue;
            }
            let text =
                std::fs::read_to_string(kept.join(name.replace('/', "-"))).unwrap_or_default();
            if read_note(text.as_bytes()).is_some() {
                let id = unit
                    .store
                    .repo
                    .out_in(&["hash-object", "-w", "--stdin"], text.as_bytes())?;
                asked.push((name.clone(), id));
                notes.insert(name, text);
            }
        }
        // a forge may clear away files that nobody names
        for name in lacking(unit, &asked)? {
            notes.remove(&name);
        }
    }
    let mut waiting: Vec<(String, PathBuf, String)> = Vec::new();
    let mut bytes = 0;
    for (k, (oid, size)) in files.iter().enumerate() {
        let name = note_name(head, oid)?;
        if !there.contains_key(&name) && !notes.contains_key(&name) {
            let open = object_path(unit.git.dir.clone(), oid);
            let from = File::open(&open).with_context(|| {
                format!(
                    "a big file ({oid}, {size} bytes) is not on this computer and not at the forge"
                )
            })?;
            let scratch = Scratch::new(&unit.at)?;
            let tmp = scratch.0.join("locked");
            let mut to = Hashing {
                to: BufWriter::new(File::create(&tmp)?),
                sum: Sha256::new(),
                n: 0,
            };
            seal::seal(
                keys,
                &unit.id,
                &name,
                &head.emergency,
                &mut BufReader::with_capacity(1 << 20, from),
                &mut to,
            )?;
            to.flush()?;
            let locked = hex(&to.sum.finalize());
            let place = object_path(unit.store.repo.dir.clone(), &locked);
            std::fs::create_dir_all(place.parent().context("no folder")?)?;
            std::fs::rename(&tmp, &place)?;
            notes.insert(
                name.clone(),
                format!(
                    "version https://git-lfs.github.com/spec/v1\noid sha256:{locked}\nsize {}\n",
                    to.n
                ),
            );
            waiting.push((locked, place, name));
            bytes += to.n;
        }
        // in groups, so that a long list does not lie on the disk a second time as a whole
        if !waiting.is_empty() && (bytes > 1 << 30 || waiting.len() >= 100 || k + 1 == files.len())
        {
            let mut args = vec!["lfs", "push", "--object-id", unit.store.remote.as_str()];
            args.extend(waiting.iter().map(|(o, _, _)| o.as_str()));
            let sent = unit.store.repo.run(&args);
            std::fs::create_dir_all(&kept)?;
            for (_, place, name) in waiting.drain(..) {
                std::fs::remove_file(place)?;
                if sent.is_ok() {
                    std::fs::write(kept.join(name.replace('/', "-")), &notes[&name])?;
                }
            }
            sent.context("the forge did not take a big file")?;
            bytes = 0;
        }
    }
    Ok(notes)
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
    unit: &Unit,
    notes: &[(String, String)],
    f: impl FnOnce(&str) -> Result<T>,
) -> Result<T> {
    let r = &unit.store.repo;
    let list = notes.iter().enumerate();
    let list: String = list
        .map(|(k, (_, id))| format!("100644 blob {id}\t{k}\n"))
        .collect();
    let commit = unit
        .store
        .commit(&r.out_in(&["mktree"], list.as_bytes())?)?;
    let name = format!("refs/ask/{}", crate::store::random_hex(8));
    r.out(&["update-ref", &name, &commit])?;
    let done = f(&commit);
    r.out(&["update-ref", "-d", &name])?;
    done
}

/// Which of these locked big files (name and Git object of the note) the forge does not have. Asked for a commit whose big files are not on this
/// computer, `git lfs push` sends nothing and names those that the forge lacks.
fn lacking(unit: &Unit, notes: &[(String, String)]) -> Result<BTreeSet<String>> {
    if notes.is_empty() {
        return Ok(BTreeSet::new());
    }
    let (r, remote) = (&unit.store.repo, unit.store.remote.as_str());
    let url = r.out(&["ls-remote", "--get-url", remote])?;
    let folder = Path::new(url.strip_prefix("file://").unwrap_or(&url));
    if folder.is_absolute() && folder.is_dir() {
        // a forge that is only a folder: git-lfs does not ask there, it copies
        let dir =
            Repo::bare(folder).out(&["rev-parse", "--path-format=absolute", "--git-common-dir"]);
        let dir = PathBuf::from(dir.or_else(|_| {
            Repo::bare(folder.join(".git")).out(&[
                "rev-parse",
                "--path-format=absolute",
                "--git-common-dir",
            ])
        })?);
        let mut gone = BTreeSet::new();
        for (name, id) in notes {
            let note = r.bytes(&["cat-file", "blob", id], None)?;
            let (locked, size) =
                read_note(&note).context("the note of a big file cannot be read")?;
            // cut short or damaged counts as lost; a real forge compares the size too, and checked the content when it came in
            if !is_whole(&object_path(dir.clone(), &locked), &locked, size) {
                gone.insert(name.clone());
            }
        }
        return Ok(gone);
    }
    with_notes(unit, notes, |commit| {
        let o = r
            .cmd([
                "-c",
                "lfs.allowincompletepush=false",
                "lfs",
                "push",
                remote,
                commit,
            ])
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .output()?;
        if o.status.success() {
            return Ok(BTreeSet::new());
        }
        let gone: BTreeSet<String> = String::from_utf8_lossy(&o.stdout)
            .lines()
            .filter_map(|l| {
                l.trim()
                    .strip_prefix("(missing) ")?
                    .split(' ')
                    .next()?
                    .parse()
                    .ok()
            })
            .filter_map(|k: usize| Some(notes.get(k)?.0.clone()))
            .collect();
        ensure!(
            !gone.is_empty(),
            "the forge does not say which big files it has: {}",
            String::from_utf8_lossy(&o.stderr).trim()
        );
        Ok(gone)
    })
}

fn is_whole(file: &Path, oid: &str, size: u64) -> bool {
    let mut sum = Hashing {
        to: std::io::sink(),
        sum: Sha256::new(),
        n: 0,
    };
    let read = File::open(file).and_then(|mut f| {
        if f.metadata()?.len() == size {
            std::io::copy(&mut f, &mut sum)
        } else {
            Ok(0)
        }
    });
    read.is_ok() && sum.n == size && hex(&sum.sum.finalize()) == oid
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

/// Opens one locked big file into the open repository's own place for such files in progress, and checks that it is the right one.
fn unlock(
    unit: &Unit,
    keys: &dyn KeyServer,
    name: &str,
    oid: &str,
    from: impl std::io::Read,
) -> Result<PathBuf> {
    let dir = unit.git.dir.join("lfs/tmp");
    std::fs::create_dir_all(&dir)?;
    let path = dir.join(format!("cflk-{}", crate::store::random_hex(8)));
    let done = (|| {
        let mut from = seal::open(
            keys,
            &unit.id,
            name,
            BufReader::with_capacity(1 << 20, from),
        )?;
        let mut to = Hashing {
            to: BufWriter::new(File::create(&path)?),
            sum: Sha256::new(),
            n: 0,
        };
        std::io::copy(&mut from, &mut to)?;
        to.flush()?;
        ensure!(
            hex(&to.sum.finalize()) == oid,
            "the opened big file is not the one that was asked for"
        );
        Ok(())
    })();
    if done.is_err() {
        let _ = std::fs::remove_file(&path);
    }
    done.map(|()| path)
}

/// Brings many big files at once, opened, to where git-lfs looks for them: one by one, as git asks for them while it writes the files, each
/// would cost its own journeys to the forge. What cannot be had is left out and seen by its absence. Returns what was put there.
pub fn bring(
    unit: &Unit,
    keys: &dyn KeyServer,
    files: &BTreeMap<String, u64>,
) -> Result<Vec<PathBuf>> {
    let mut wanted = Vec::new();
    let commit = unit
        .store
        .local(&unit.id)
        .context("nothing is there for this folder")?;
    let head = unit.store.head(keys, &unit.id, &commit)?;
    let there = notes_in(unit, &commit)?;
    for oid in files.keys().filter(|o| !is_here(unit, o)) {
        if let Some((name, id)) = there.get_key_value(&note_name(&head, oid)?) {
            wanted.push((oid, (name.clone(), id.clone())));
        }
    }
    if wanted.is_empty() {
        return Ok(Vec::new());
    }
    let (r, remote) = (&unit.store.repo, unit.store.remote.as_str());
    let notes: Vec<_> = wanted.iter().map(|(_, n)| n.clone()).collect();
    if let Err(e) = with_notes(unit, &notes, |c| {
        r.run(&["lfs", "fetch", "-I", "", "-X", "", remote, c])
    }) {
        eprintln!("cflk: not every big file could be fetched: {e:#}");
    }
    let mut got = Vec::new();
    for (oid, (name, id)) in wanted {
        let note = r.bytes(&["cat-file", "blob", &id], None)?;
        let (locked, _) = read_note(&note).context("the note of a big file cannot be read")?;
        let locked = object_path(r.dir.clone(), &locked);
        let Ok(from) = File::open(&locked) else {
            continue;
        };
        let open = unlock(unit, keys, &name, oid, from);
        std::fs::remove_file(&locked)?;
        match open {
            Ok(p) => {
                let place = object_path(unit.git.dir.clone(), oid);
                std::fs::create_dir_all(place.parent().context("no folder")?)?;
                std::fs::rename(p, &place)?;
                got.push(place);
            }
            Err(e) if e.downcast_ref::<crate::keys::KeyError>().is_some() => return Err(e),
            Err(e) => eprintln!("cflk: {e:#}"),
        }
    }
    Ok(got)
}

/// Whether git-lfs has this big file here.
pub fn is_here(unit: &Unit, oid: &str) -> bool {
    object_path(unit.git.dir.clone(), oid).exists()
}

/// Fetches one big file, opened.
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
    let got = unlock(
        unit,
        keys,
        &name,
        oid,
        c.stdout.take().context("no output")?,
    );
    let ended = c.wait()?;
    let _ = std::fs::remove_file(object_path(r.dir.clone(), &locked)); // git-lfs keeps the locked form; nobody needs it here
    if ended.success() {
        got
    } else {
        got.context("git-lfs could not fetch a locked big file")
    }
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
                        let commit = unit
                            .store
                            .local(&unit.id)
                            .context("the forge has no locked blocks for this folder")?;
                        let head = unit.store.head(keys.as_ref(), &unit.id, &commit)?;
                        ready = Some((keys, head, commit));
                    }
                    let (keys, head, commit) = ready.as_ref().context("not ready")?;
                    if read_note(format!("version https://git-lfs.github.com/spec/v1\noid sha256:{oid}\nsize 0\n").as_bytes()).is_none() {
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
