//! Files on the disk. A file is put in its place whole or not at all, and nothing that lies there is thrown away before somebody has looked at it.
//!
//! Editors and other programs save whenever they like, also between two of our steps. So nothing is looked at first and written over then: the new file and
//! the old one change places in one step, and after that the old one is looked at. If it is not what was expected, it goes back.

use crate::{
    git::{away, lies, names_on_disk, what_lies, write_whole},
    store::random_hex,
};
use anyhow::{bail, Context, Result};
use rustix::{
    fs::{renameat_with, RenameFlags, CWD},
    io::Errno,
};
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsStr,
    io::ErrorKind::{AlreadyExists, NotFound},
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

/// By what a file is known again after it was moved. Whoever writes in it changes its time, and whoever puts another one in its place the number.
#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct Mark {
    pub number: u64,
    size: u64,
    time: (i64, i64),
    mode: u32,
    /// The disk has a number too, but that may be another one after the next start of the computer. So it is not written down.
    #[serde(skip)]
    pub disk: u64,
    /// When anything about it was last changed. Moving it is such a change, so by this it is not known again.
    #[serde(skip)]
    touched: (i64, i64),
}

impl PartialEq for Mark {
    fn eq(&self, o: &Mark) -> bool {
        (self.number, self.size, self.time, self.mode) == (o.number, o.size, o.time, o.mode)
    }
}

impl Mark {
    /// Whether nobody has done anything to it, as long as it lies where it lay. Some programs write in a file and then set its old time again (the title of a piece
    /// of music); only this tells.
    pub fn untouched(&self, before: &Mark) -> bool {
        self == before && self.touched == before.touched
    }

    pub fn is_dir(&self) -> bool {
        self.mode & 0o170000 == 0o040000
    }

    /// The kind as git writes it: a link, a program, any other file.
    pub fn kind(&self) -> &'static str {
        match self.mode {
            m if m & 0o170000 == 0o120000 => "120000",
            m if m & 0o100 != 0 => "100755",
            _ => "100644",
        }
    }
}

/// None: nothing lies there. A link counts as itself.
pub fn mark(p: &Path) -> Result<Option<Mark>> {
    Ok(what_lies(p)?.map(|m| Mark {
        number: m.ino(),
        size: m.len(),
        time: (m.mtime(), m.mtime_nsec()),
        mode: m.mode(),
        disk: m.dev(),
        touched: (m.ctime(), m.ctime_nsec()),
    }))
}

/// Puts `new` in the place of `to`, where something lies. What lay there is afterwards where `new` was, or under `third` on a disk that cannot do that in one
/// step. Then it is looked at, and when it is not `right`, it goes back. False: that happened, or nothing lay there any more; `to` is as somebody else has left it.
pub fn swap(
    new: &Path,
    to: &Path,
    third: &Path,
    right: impl Fn(&Path) -> Result<bool>,
) -> Result<bool> {
    match swap_at_once(new, to, &right)? {
        Some(done) => Ok(done),
        None => swap_by_hand(new, to, third, right),
    }
}

/// None: this disk cannot do that, and nothing has happened.
fn swap_at_once(
    new: &Path,
    to: &Path,
    right: impl Fn(&Path) -> Result<bool>,
) -> Result<Option<bool>> {
    let ours = mark(new)?;
    match exchange(new, to)? {
        Some(true) => {}
        other => return Ok(other),
    }
    between();
    let is = right(new);
    if !matches!(is, Ok(true)) && (exchange(new, to)? != Some(true) || mark(new)? != ours) {
        // it was saved once more in between, or taken away
        keep(new, to)?;
    }
    is.map(Some) // that it cannot be looked at is no answer
}

/// Two files change places. False: nothing lies at `b`. None: this disk cannot do that.
fn exchange(a: &Path, b: &Path) -> Result<Option<bool>> {
    if simple_disk() {
        return Ok(None);
    }
    match renameat_with(CWD, a, CWD, b, RenameFlags::EXCHANGE) {
        Ok(()) => Ok(Some(true)),
        Err(Errno::NOENT) => Ok(Some(false)),
        Err(Errno::INVAL | Errno::NOSYS | Errno::OPNOTSUPP) => Ok(None),
        Err(e) => Err(e).with_context(|| b.display().to_string()),
    }
}

/// For a moment nothing lies there. Whoever calls this has written down before what belongs there (exchange.rs).
fn swap_by_hand(
    new: &Path,
    to: &Path,
    third: &Path,
    right: impl Fn(&Path) -> Result<bool>,
) -> Result<bool> {
    if !lies(to)? || !take_out(to, third, right)? {
        return Ok(false);
    }
    between();
    place_free(new, to).with_context(|| to.display().to_string())
}

/// Takes a file away from its place to `out`, and looks at it there. False: it is not `right` and went back.
pub fn take_out(from: &Path, out: &Path, right: impl Fn(&Path) -> Result<bool>) -> Result<bool> {
    make_way(out)?;
    match std::fs::rename(from, out) {
        Err(e) if e.kind() == NotFound => return Ok(true),
        r => r.with_context(|| from.display().to_string())?,
    }
    between();
    let is = right(out);
    if !matches!(is, Ok(true)) {
        keep(out, from)?;
    }
    is
}

/// Writes a file of somebody anew. `was`: what it was when it was read. False: it was written since then, and stays.
pub fn write_over(file: &Path, was: Option<Mark>, text: &[u8]) -> Result<bool> {
    let new = beside(file, &format!("cflk-{}", random_hex(4)));
    let mut ours = None;
    let done = (|| {
        write_whole(&new, text)?;
        if let (Some(_), Ok(m)) = (was, std::fs::metadata(file)) {
            std::fs::set_permissions(&new, m.permissions())?;
        }
        ours = mark(&new)?;
        if was.is_none() {
            return place_free(&new, file).with_context(|| file.display().to_string());
        }
        if let Some(done) = swap_at_once(&new, file, |p| Ok(mark(p)? == was))? {
            return Ok(done);
        }
        // Not `swap_by_hand`: there would be a moment without this file, and nobody would know after a death where it is. So a look right before, as every other
        // program does it.
        let same = mark(file)? == was;
        if same {
            std::fs::rename(&new, file).with_context(|| file.display().to_string())?;
        }
        Ok(same)
    })();
    if done.is_err() && mark(&new)? != ours {
        // the disk failed when the two should change back
        return done.with_context(|| {
            format!(
                "what somebody has written in {} lies in {} now",
                file.display(),
                new.display()
            )
        });
    }
    away(&new)?;
    names_on_disk(file.parent().context("no folder")?)?;
    done
}

/// The folders on the way to `p`.
pub fn make_way(p: &Path) -> Result<()> {
    let d = p.parent().context("no folder")?;
    std::fs::create_dir_all(d).with_context(|| d.display().to_string())
}

/// Some disks (network drives above all) know neither of the two careful ways to rename. For the tests, which have none, every disk can be such a one.
fn simple_disk() -> bool {
    cfg!(debug_assertions) && std::env::var_os("CFLK_SIMPLE_DISK").is_some()
}

/// A moment between two changes on the disk. The tests let the program die in each of them, one after the other; in a finished program this is empty.
pub fn between() {
    #[cfg(debug_assertions)]
    {
        use rustix::process::{getpid, kill_process, Signal};
        use std::sync::atomic::{AtomicUsize, Ordering};
        static COUNT: AtomicUsize = AtomicUsize::new(1);
        let n = COUNT.fetch_add(1, Ordering::Relaxed);
        if std::env::var("CFLK_DIES_AT").is_ok_and(|v| v == n.to_string()) {
            let _ = kill_process(getpid(), Signal::KILL);
        }
    }
}

/// Something that somebody has written, and that may be nowhere else: it goes back to its place, or beside it when something lies there again.
pub fn keep(aside: &Path, to: &Path) -> Result<()> {
    make_way(to)?;
    if place_free(aside, to).with_context(|| to.display().to_string())? {
        return Ok(());
    }
    lay_beside(aside, to, to)
}

/// Under the name of `near` with something at its end.
pub fn lay_beside(aside: &Path, to: &Path, near: &Path) -> Result<()> {
    let kept = beside(near, &random_hex(4));
    std::fs::rename(aside, &kept).with_context(|| kept.display().to_string())?;
    eprintln!(
        "cflk: {} was written while it was brought up to date; that version lies beside it: {}",
        to.display(),
        kept.display()
    );
    Ok(())
}

/// The same name with something at its end.
pub fn beside(p: &Path, end: &str) -> PathBuf {
    let mut name = p.as_os_str().to_os_string();
    name.push(".");
    name.push(end);
    name.into()
}

/// Whether nothing lies there. Folders that hold nothing but folders are nothing: git does not know them, and they are what is left when somebody deletes files.
pub fn is_free(p: &Path) -> Result<bool> {
    let Some(m) = mark(p)? else {
        return Ok(true);
    };
    if m.is_dir() {
        for e in std::fs::read_dir(p).with_context(|| p.display().to_string())? {
            if !is_free(&e?.path())? {
                return Ok(false);
            }
        }
    }
    Ok(m.is_dir())
}

/// Takes such folders away. Each only while it is empty, so a file that somebody puts there meanwhile stays.
fn clear(p: &Path) -> Result<()> {
    if mark(p)?.is_some_and(|m| m.is_dir()) && is_free(p)? {
        for e in std::fs::read_dir(p)?.flatten() {
            clear(&e.path())?;
        }
        let _ = std::fs::remove_dir(p);
    }
    Ok(())
}

/// Brings a whole file to its place in the folder. False: something lies there already, and stays.
pub fn put(from: &Path, tree: &Path, name: &OsStr) -> Result<bool> {
    let to = tree.join(name);
    no_link_on(tree, Path::new(name))?;
    make_way(&to)?;
    clear(&to)?;
    place_free(from, &to).with_context(|| to.display().to_string())
}

/// Brings `from` to `to`; false, and nothing is changed, when something lies there already. Never simply `rename`: that takes the place of a file that somebody has
/// put there meanwhile.
fn place_free(from: &Path, to: &Path) -> std::io::Result<bool> {
    let free = |r: std::io::Result<()>| match r {
        Err(e) if e.kind() == AlreadyExists => Ok(false),
        r => r.map(|()| true),
    };
    free(rename_beside(from, to))
        .or_else(|_| {
            // a disk that cannot do that: a second name, and then the first one goes
            let done = free(std::fs::hard_link(from, to))?;
            if done {
                between();
                std::fs::remove_file(from)?;
            }
            Ok(done)
        })
        .or_else(|_: std::io::Error| {
            // Nor that. Then only a look right before is left, as every other program does it.
            match std::fs::symlink_metadata(to) {
                Ok(_) => Ok(false),
                Err(e) if e.kind() == NotFound => free(std::fs::rename(from, to)),
                Err(e) => Err(e),
            }
        })
}

/// Moves something to a place where nothing lies; if something does, it is an error and that stays.
pub fn rename_beside(from: &Path, to: &Path) -> std::io::Result<()> {
    if simple_disk() {
        return Err(std::io::ErrorKind::Unsupported.into());
    }
    Ok(renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE)?)
}

/// A link on the way would let whoever made it decide where on the disk something is written, or taken away.
pub fn no_link_on(top: &Path, way: &Path) -> Result<()> {
    if let Some(p) = link_on(top, way) {
        bail!(
            "a link lies on the way to it ({}); it is not opened there",
            p.display()
        );
    }
    Ok(())
}

pub fn link_on(top: &Path, way: &Path) -> Option<PathBuf> {
    let mut p = top.to_path_buf();
    way.components().find_map(|part| {
        p.push(part);
        let link = std::fs::symlink_metadata(&p).is_ok_and(|m| m.file_type().is_symlink());
        link.then(|| p.clone())
    })
}

/// Takes away the folders on the way to `p` that hold nothing any more, up to `top`.
pub fn no_empty_folders(p: &Path, top: &Path) {
    for d in p.ancestors().skip(1).take_while(|d| *d != top) {
        if std::fs::remove_dir(d).is_err() {
            break;
        }
    }
}

/// Waits until everything that was written there is on the disk. A new name may be there before the content is, and after a power cut an empty file would lie in
/// its place and look like somebody's change. So before files get into their place, and before something is written down that speaks of them.
pub fn on_disk(tree: &Path) -> Result<()> {
    #[cfg(target_os = "linux")]
    {
        use rustix::io::Errno;
        match rustix::fs::syncfs(std::fs::File::open(tree)?) {
            // Some containers do not know this call, or do not allow it. Every other error says that something has not got onto the disk.
            Err(Errno::NOSYS | Errno::PERM) => {}
            done => return Ok(done?),
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = tree;
    rustix::fs::sync(); // all disks
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{read_to_string, write};

    /// What lies in a folder and below it.
    fn all_in(top: &Path) -> Vec<String> {
        let mut out = Vec::new();
        for e in std::fs::read_dir(top).unwrap().map(|e| e.unwrap().path()) {
            if e.is_dir() {
                out.extend(all_in(&e));
            } else {
                out.push(read_to_string(e).unwrap());
            }
        }
        out.sort();
        out
    }

    type Way = fn(&Path, &Path, &Path, &dyn Fn(&Path) -> Result<bool>) -> Result<bool>;
    const WAYS: [Way; 2] = [
        |a, b, c, r| swap(a, b, c, r),
        |a, b, c, r| swap_by_hand(a, b, c, r),
    ];

    #[test]
    fn two_files_change_places() {
        for swap in WAYS {
            let d = tempfile::tempdir().unwrap();
            let [new, to, third] = ["new", "to", "out/third"].map(|n| d.path().join(n));
            write(&new, "new").unwrap();
            write(&to, "old").unwrap();
            let is_old = |p: &Path| Ok(read_to_string(p)? == "old");
            assert!(swap(&new, &to, &third, &is_old).unwrap());
            assert_eq!(read_to_string(&to).unwrap(), "new");
            assert_eq!(all_in(d.path()), ["new", "old"]);
        }
    }

    /// Whatever somebody saves while two files change places is still there afterwards.
    #[test]
    fn what_was_saved_in_between_is_kept() {
        for swap in WAYS {
            let d = tempfile::tempdir().unwrap();
            let [new, to, third] = ["new", "to", "out/third"].map(|n| d.path().join(n));
            write(&new, "new").unwrap();
            write(&to, "somebody's").unwrap();
            // not what was expected: it goes back
            assert!(!swap(&new, &to, &third, &|_| Ok(false)).unwrap());
            assert_eq!(read_to_string(&to).unwrap(), "somebody's");
            assert_eq!(all_in(d.path()), ["new", "somebody's"]);
            // and saved once more, before it could go back
            let once_more = |_: &Path| {
                write(&to, "somebody's second").unwrap();
                Ok(false)
            };
            assert!(!swap(&new, &to, &third, &once_more).unwrap());
            let all = all_in(d.path());
            for text in ["somebody's", "somebody's second"] {
                assert!(all.iter().any(|a| a == text), "{all:?}");
            }
            // taken away in between
            let d = tempfile::tempdir().unwrap();
            let [new, to, third] = ["new", "to", "out/third"].map(|n| d.path().join(n));
            write(&new, "new").unwrap();
            assert!(!swap(&new, &to, &third, &|_| Ok(true)).unwrap());
            assert!(!lies(&to).unwrap());
            write(&to, "somebody's").unwrap();
            let away = |_: &Path| {
                let _ = std::fs::remove_file(&to);
                Ok(false)
            };
            assert!(!swap(&new, &to, &third, &away).unwrap());
            assert_eq!(read_to_string(&to).unwrap(), "somebody's");
        }
    }

    /// That a file cannot be looked at says nothing about whose it is: it goes back to where it was, and the caller gets to know it.
    #[test]
    fn what_cannot_be_looked_at_goes_back() {
        let broken = |_: &Path| -> Result<bool> { bail!("the disk does not answer") };
        for swap in WAYS {
            let d = tempfile::tempdir().unwrap();
            let [new, to, third] = ["new", "to", "out/third"].map(|n| d.path().join(n));
            write(&new, "new").unwrap();
            write(&to, "somebody's").unwrap();
            assert!(swap(&new, &to, &third, &broken).is_err());
            assert_eq!(read_to_string(&to).unwrap(), "somebody's");
            assert_eq!(all_in(d.path()), ["new", "somebody's"]);
            assert!(take_out(&to, &third, broken).is_err());
            assert_eq!(read_to_string(&to).unwrap(), "somebody's");
        }
    }

    /// A file of somebody gets a new text only when it is still the one that was read.
    #[test]
    fn a_file_is_written_over_only_as_it_was_read() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("rules");
        assert!(write_over(&file, None, b"first").unwrap());
        assert_eq!(read_to_string(&file).unwrap(), "first");
        // meanwhile there is one
        assert!(!write_over(&file, None, b"second").unwrap());
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o640)).unwrap();
        let was = mark(&file).unwrap();
        assert!(write_over(&file, was, b"third").unwrap());
        assert_eq!(read_to_string(&file).unwrap(), "third");
        assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o640);
        // read before, and written since then
        assert!(!write_over(&file, was, b"fourth").unwrap());
        assert_eq!(all_in(d.path()), ["third"]);
    }

    #[test]
    fn a_file_is_known_again_until_somebody_writes_in_it() {
        let d = tempfile::tempdir().unwrap();
        let [a, b] = ["a", "b"].map(|n| d.path().join(n));
        write(&a, "one").unwrap();
        let then = std::time::SystemTime::now() - std::time::Duration::from_secs(5);
        let old = |p: &Path| {
            let f = std::fs::File::options().write(true).open(p).unwrap();
            f.set_modified(then).unwrap();
        };
        old(&a);
        let was = mark(&a).unwrap();
        // it is written down in between
        let text = serde_json::to_string(&was).unwrap();
        std::fs::rename(&a, &b).unwrap();
        assert_eq!(mark(&b).unwrap(), was);
        assert_eq!(mark(&b).unwrap(), serde_json::from_str(&text).unwrap());
        assert_eq!(mark(&a).unwrap(), None);
        // as many signs, and its old time given back
        let before = mark(&b).unwrap().unwrap();
        assert!(mark(&b).unwrap().unwrap().untouched(&before));
        std::thread::sleep(std::time::Duration::from_millis(50)); // the clock of a disk has steps
        write(&b, "two").unwrap();
        assert_ne!(mark(&b).unwrap(), was);
        old(&b);
        assert_eq!(mark(&b).unwrap(), was);
        assert!(!mark(&b).unwrap().unwrap().untouched(&before));
    }

    #[test]
    fn nothing_takes_the_place_of_something() {
        let d = tempfile::tempdir().unwrap();
        let [from, to] = ["from", "to"].map(|n| d.path().join(n));
        write(&from, "from").unwrap();
        write(&to, "to").unwrap();
        assert!(!place_free(&from, &to).unwrap());
        assert_eq!(read_to_string(&to).unwrap(), "to");
        std::fs::remove_file(&to).unwrap();
        assert!(place_free(&from, &to).unwrap());
        assert_eq!(all_in(d.path()), ["from"]);
        assert!(place_free(&from, &d.path().join("more")).is_err());
    }

    #[test]
    fn empty_folders_are_nothing() {
        let d = tempfile::tempdir().unwrap();
        let (from, top) = (d.path().join("from"), d.path().join("top"));
        for full in [true, false] {
            write(&from, "new").unwrap();
            std::fs::create_dir_all(top.join("a/b/c")).unwrap();
            std::fs::create_dir_all(top.join("a/d")).unwrap();
            if full {
                write(top.join("a/d/x"), "somebody's").unwrap();
            }
            assert_eq!(is_free(&top.join("a")).unwrap(), !full);
            assert_eq!(put(&from, &top, OsStr::new("a")).unwrap(), !full);
            assert_eq!(all_in(&top), [if full { "somebody's" } else { "new" }]);
            assert_eq!(top.join("a/b/c").exists(), full);
            if full {
                std::fs::remove_file(top.join("a/d/x")).unwrap();
            }
        }
    }

    #[test]
    fn only_empty_folders_go() {
        let d = tempfile::tempdir().unwrap();
        let top = d.path().join("top");
        std::fs::create_dir_all(top.join("a/b/c")).unwrap();
        write(top.join("a/x"), "x").unwrap();
        no_empty_folders(&top.join("a/b/c/gone"), &top);
        assert!(top.join("a/x").exists() && !top.join("a/b").exists());
        assert_eq!(all_in(&top), ["x"]);
        std::fs::remove_file(top.join("a/x")).unwrap();
        no_empty_folders(&top.join("a/x"), &top);
        assert!(top.exists() && !top.join("a").exists());
    }
}
