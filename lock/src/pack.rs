//! Many new objects for git at once, and old ones read one after the other.
//!
//! A history that is written anew has a hundred thousand new commits and folders. Git's own commands make them one by one, each with a program of its own or at least
//! a file of its own, and `git fast-import` knows only some of what can stand in a commit. So the objects are made here, byte for byte as they were but for what
//! changes, and handed to git as one pack. Git checks that pack from end to end (`git index-pack`) and says by itself what each object is called.

use crate::git::Repo;
use anyhow::{bail, ensure, Context, Result};
use sha1::Sha1;
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    fs::File,
    io::{BufRead, BufReader, BufWriter, Read, Seek, SeekFrom, Write},
    path::PathBuf,
    process::{Child, ChildStdin, ChildStdout, Stdio},
};

/// By what git names a content in a repository.
#[derive(Clone)]
pub enum Sum {
    Sha1(Sha1),
    Sha256(Sha256),
}

impl Sum {
    pub fn of(g: &Repo) -> Result<Sum> {
        Ok(match &*g.out(&["rev-parse", "--show-object-format"])? {
            "sha1" => Sum::Sha1(Sha1::new()),
            "sha256" => Sum::Sha256(Sha256::new()),
            other => bail!(
                "this repository names its contents by {other}, and `cflk` does not know that yet"
            ),
        })
    }

    fn update(&mut self, b: &[u8]) {
        match self {
            Sum::Sha1(s) => s.update(b),
            Sum::Sha256(s) => s.update(b),
        }
    }

    fn end(self) -> Vec<u8> {
        match self {
            Sum::Sha1(s) => s.finalize().to_vec(),
            Sum::Sha256(s) => s.finalize().to_vec(),
        }
    }

    /// What git calls this.
    pub fn name(&self, kind: Kind, text: &[u8]) -> Vec<u8> {
        let mut sum = self.clone();
        sum.update(format!("{} {}\0", kind.word(), text.len()).as_bytes());
        sum.update(text);
        sum.end()
    }

    /// How many bytes a name has.
    pub fn bytes(&self) -> usize {
        match self {
            Sum::Sha1(_) => 20,
            Sum::Sha256(_) => 32,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Commit = 1,
    Tree = 2,
    Tag = 4,
}

impl Kind {
    fn word(self) -> &'static str {
        match self {
            Kind::Commit => "commit",
            Kind::Tree => "tree",
            Kind::Tag => "tag",
        }
    }
}

/// So many differences may stand one behind the other until a whole tree comes again. As git does it by itself: whoever wants the last one has to go through all.
const DEEP: usize = 50;

/// The tree that was written last of a kind: the next one is mostly the same but for a line.
struct Last {
    id: Vec<u8>,
    text: Vec<u8>,
    deep: usize,
}

pub struct Pack {
    pub at: PathBuf,
    to: BufWriter<File>,
    sum: Sum,
    n: u32,
    there: HashSet<String>,
    last: Vec<Option<Last>>,
}

impl Pack {
    pub fn new(at: PathBuf, sum: Sum) -> Result<Pack> {
        let how = File::options()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&at);
        let mut to = BufWriter::new(how.with_context(|| at.display().to_string())?);
        // "PACK", version 2, and how many: that is written over it at the end
        to.write_all(b"PACK\0\0\0\x02\0\0\0\0")?;
        Ok(Pack {
            at,
            to,
            sum,
            n: 0,
            there: HashSet::new(),
            last: Vec::new(),
        })
    }

    pub fn put(&mut self, kind: Kind, text: &[u8]) -> Result<String> {
        self.put_one(kind, text, None)
    }

    /// `level`: only the difference to the last one of the same level is written.
    pub fn put_tree(&mut self, text: &[u8], level: usize) -> Result<String> {
        self.put_one(Kind::Tree, text, Some(level))
    }

    fn put_one(&mut self, kind: Kind, text: &[u8], level: Option<usize>) -> Result<String> {
        let id = self.sum.name(kind, text);
        let name = crate::lfs::hex(&id);
        // two old trees that differ only in what goes become the same one
        if !self.there.insert(name.clone()) {
            return Ok(name);
        }
        self.n = self.n.checked_add(1).context("too many objects")?;
        let mut deep = 0;
        let last = level
            .and_then(|l| self.last.get(l))
            .and_then(Option::as_ref);
        let less = last.filter(|l| l.deep < DEEP).map(|l| {
            deep = l.deep + 1;
            (&l.id, difference(&l.text, text))
        });
        if let Some((from, less)) = less.filter(|(_, d)| d.len() < text.len() / 2) {
            self.to.write_all(&front(7, less.len()))?;
            self.to.write_all(from)?;
            self.to.write_all(&zlib(&less))?;
        } else {
            deep = 0;
            self.to.write_all(&front(kind as u8, text.len()))?;
            self.to.write_all(&zlib(text))?;
        }
        if let Some(l) = level {
            if self.last.len() <= l {
                self.last.resize_with(l + 1, || None);
            }
            self.last[l] = Some(Last {
                id,
                text: text.to_vec(),
                deep,
            });
        }
        Ok(name)
    }

    /// Its last bytes. After this git can have it, see `take`.
    pub fn end(&mut self) -> Result<()> {
        self.to.flush()?;
        let f = self.to.get_mut();
        f.seek(SeekFrom::Start(8))?;
        f.write_all(&self.n.to_be_bytes())?;
        f.rewind()?;
        let (mut sum, mut from) = (self.sum.clone(), BufReader::with_capacity(1 << 20, &*f));
        loop {
            let some = from.fill_buf()?;
            if some.is_empty() {
                break;
            }
            sum.update(some);
            let n = some.len();
            from.consume(n);
        }
        // reading has come to the end, and there it goes
        f.write_all(&sum.end())?;
        Ok(())
    }

    /// Git takes all of it into this repository, and has it on the disk when this comes back.
    pub fn take(&self, g: &Repo) -> Result<()> {
        if self.n == 0 {
            return Ok(());
        }
        let o = g
            .cmd(["index-pack", "--stdin"])
            .stdin(File::open(&self.at)?)
            .output()
            .context("git cannot be started")?;
        ensure!(
            o.status.success(),
            "git index-pack: {}",
            String::from_utf8_lossy(&o.stderr).trim()
        );
        Ok(())
    }
}

/// What stands before an object in a pack: its kind and its size, seven bits at a time.
fn front(kind: u8, mut size: usize) -> Vec<u8> {
    let mut out = vec![kind << 4 | (size & 15) as u8];
    size >>= 4;
    while size > 0 {
        if let Some(b) = out.last_mut() {
            *b |= 0x80;
        }
        out.push((size & 0x7f) as u8);
        size >>= 7;
    }
    out
}

/// In the envelope of zlib, but not made smaller: most of it are names of contents, and those cannot be.
fn zlib(text: &[u8]) -> Vec<u8> {
    let mut out = vec![0x78, 0x01];
    let mut all = text.chunks(0xffff).peekable();
    if text.is_empty() {
        out.extend([1, 0, 0, 0xff, 0xff]);
    }
    while let Some(some) = all.next() {
        let n = some.len() as u16;
        out.push(all.peek().is_none().into());
        out.extend(n.to_le_bytes());
        out.extend((!n).to_le_bytes());
        out.extend(some);
    }
    let (mut a, mut b) = (1u32, 0u32);
    // so many fit in before the numbers have to be cut down
    for some in text.chunks(5552) {
        for x in some {
            a += u32::from(*x);
            b += a;
        }
        (a, b) = (a % 65521, b % 65521);
    }
    out.extend((b << 16 | a).to_be_bytes());
    out
}

/// How git writes down that something is like something else: the beginning that both have, what is new, the end that both have.
fn difference(old: &[u8], new: &[u8]) -> Vec<u8> {
    let same = |(a, b): &(&u8, &u8)| a == b;
    let head = old.iter().zip(new).take_while(same).count();
    let ends = old[head..].iter().rev().zip(new[head..].iter().rev());
    let tail = ends.take_while(same).count();
    let mut out = Vec::new();
    for mut n in [old.len(), new.len()] {
        while n >= 0x80 {
            out.push((n & 0x7f) as u8 | 0x80);
            n >>= 7;
        }
        out.push(n as u8);
    }
    let copy = |out: &mut Vec<u8>, mut from: usize, mut n: usize| {
        while n > 0 {
            let some = n.min(0xffff);
            out.push(0b1011_1111); // four bytes that say from where, two that say how many
            out.extend((from as u32).to_le_bytes());
            out.extend((some as u16).to_le_bytes());
            (from, n) = (from + some, n - some);
        }
    };
    copy(&mut out, 0, head);
    for some in new[head..new.len() - tail].chunks(0x7f) {
        out.push(some.len() as u8);
        out.extend(some);
    }
    copy(&mut out, old.len() - tail, tail);
    out
}

/// Gives one object after the other. Which one is needed next is mostly known only when the last one has been read.
pub struct Reader {
    child: Child,
    to: Option<ChildStdin>,
    from: BufReader<ChildStdout>,
}

impl Reader {
    pub fn new(g: &Repo) -> Result<Reader> {
        let mut c = g.cmd(["cat-file", "--batch"]);
        let c = c.stdin(Stdio::piped()).stdout(Stdio::piped());
        // what is really there, and not what somebody has put in its place on this computer (`git replace`)
        let c = c
            .env("GIT_NO_REPLACE_OBJECTS", "1")
            .env("GIT_NO_LAZY_FETCH", "1");
        let mut child = c.spawn().context("git cannot be started")?;
        let (to, from) = (child.stdin.take(), child.stdout.take());
        Ok(Reader {
            to,
            from: BufReader::with_capacity(1 << 16, from.context("no output")?),
            child,
        })
    }

    /// Its kind and its content.
    pub fn get(&mut self, id: &str) -> Result<(String, Vec<u8>)> {
        let to = self.to.as_mut().context("no input")?;
        to.write_all(format!("{id}\n").as_bytes())?;
        let mut line = String::new();
        self.from.read_line(&mut line)?;
        // "<object> <kind> <size>", or "<object> missing"
        let mut w = line.trim_end().split(' ').skip(1);
        let (kind, size) = (w.next().unwrap_or_default(), w.next());
        let size: usize = size.and_then(|n| n.parse().ok()).with_context(|| {
            format!("git does not have {id}, so something of this repository is missing here")
        })?;
        let mut text = vec![0; size + 1]; // and the end of the line
        self.from.read_exact(&mut text)?;
        text.truncate(size);
        Ok((kind.into(), text))
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        self.to = None; // that is how it ends
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Git reads what was written here, whole and as a difference, and calls it by the same names.
    #[test]
    fn git_reads_it() {
        let d = tempfile::tempdir().unwrap();
        for kind in ["sha1", "sha256"] {
            let dir = d.path().join(kind);
            let how = format!("--object-format={kind}");
            let made = crate::git::plain()
                .args(["init", "-q", "--bare", &how])
                .arg(&dir)
                .status();
            assert!(made.unwrap().success());
            let g = Repo::bare(&dir);
            let mut p = Pack::new(dir.join("made"), Sum::of(&g).unwrap()).unwrap();
            let raw = p.sum.bytes();
            let line = |k: usize, v: usize| {
                let mut l = format!("100644 file-{k:05}\0").into_bytes();
                l.extend((0..raw).map(|b| (b * k + v) as u8));
                l
            };
            let mut all = Vec::new();
            for v in 0..120 {
                // one line is another one each time, now and then the whole thing is, one is empty, and one is larger than a piece may be
                let n = [3000, 40, 0][(v % 30 == 7) as usize + (v == 60) as usize];
                let t: Vec<u8> = (0..n)
                    .flat_map(|k| line(k, if k == v { v } else { 0 }))
                    .collect();
                let id = p.put_tree(&t, v % 2).unwrap();
                assert_eq!(p.put_tree(&t, 0).unwrap(), id);
                all.push((id, "tree", t));
            }
            let text = format!(
                "tree {}\nauthor A <a> 1 +0000\ncommitter A <a> 1 +0000\n\nx",
                all[0].0
            );
            all.push((
                p.put(Kind::Commit, text.as_bytes()).unwrap(),
                "commit",
                text.into(),
            ));
            p.end().unwrap();
            p.take(&g).unwrap();
            let size = std::fs::metadata(&p.at).unwrap().len();
            assert!(size < 2_500_000, "{size}");
            let mut r = Reader::new(&g).unwrap();
            for (id, kind, text) in all {
                assert!(r.get(&id).unwrap() == (kind.into(), text), "{id}");
            }
            assert!(r.get(&"0".repeat(2 * raw)).is_err());
        }
    }
}
