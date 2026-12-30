//! What people do on an ordinary day, by chance: files of all kinds come, change, go and get other names, on three computers, and the third one leaves big files
//! out. On every second day the second one is no computer but a further working copy on the first (`git worktree`). Now and then something happens to the folder as
//! a whole: it moves, or it is an ordinary one for a while. Nothing dies here. After every save all of them have the same, and nobody is told about any
//! trouble, but for two who have changed the same file at once. In the evening somebody opens all of it on a new computer.
//! `CFLK_DAYS=200` makes more of them; one that went wrong comes again with `CFLK_DAY=<its number>`.

mod world;

use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering::Relaxed},
};
use world::{lfs_is_here, Dice, Person, World};

/// What lies in a folder. Of each file its hash and size, and a note counts as the big file that it names.
fn all_in(top: &Path) -> BTreeMap<PathBuf, String> {
    let mut out = BTreeMap::new();
    let mut folders = vec![top.to_path_buf()];
    while let Some(d) = folders.pop() {
        for at in fs::read_dir(d).unwrap().map(|e| e.unwrap().path()) {
            let kind = fs::symlink_metadata(&at).unwrap();
            let name = at.strip_prefix(top).unwrap().to_path_buf();
            if kind.is_dir() {
                folders.push(at);
            } else if kind.is_symlink() {
                let to = fs::read_link(&at).unwrap();
                out.insert(name, format!("-> {}", to.display()));
            } else if at.file_name().is_some_and(|n| n != ".git")
                && at.extension().is_none_or(|e| e != "tmp")
            {
                let program = kind.permissions().mode() & 0o100 != 0;
                let what = named(&fs::read(&at).unwrap());
                out.insert(name, format!("{what}, program: {program}"));
            }
        }
    }
    out
}

fn named(content: &[u8]) -> String {
    let note = std::str::from_utf8(content).unwrap_or_default();
    let note = note.strip_prefix("version https://git-lfs.github.com/spec/v1\noid sha256:");
    if let Some((oid, size)) = note.and_then(|n| n.split_once("\nsize ")) {
        if let Ok(size) = size.trim_end().parse::<u64>() {
            return format!("{oid} {size}");
        }
    }
    let sum: String = Sha256::digest(content)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("{sum} {}", content.len())
}

/// Lies in the folder that gets a key of its own, and nobody touches it: when all of a folder is gone, `cflk` asks whether that is meant.
const STAYS: &str = "stays.txt";

/// The one file that is locked by itself.
const SINGLE: &str = "scan.pdf";

struct Day<'a> {
    number: usize,
    dice: Dice,
    all: Vec<Person<'a>>,
    log: Vec<String>,
    /// So that no two contents are the same by chance.
    made: usize,
    /// Where the locked folder is by now, and which folder or file in there has a key of its own.
    place: String,
    inner: Option<String>,
}

impl Day<'_> {
    fn law(&self, who: usize) -> PathBuf {
        self.all[who].repo.join(&self.place)
    }

    /// Git's own command in the locked folder.
    fn git(&self, who: usize, args: &[&str]) -> String {
        let p = &self.all[who];
        p.run("git", &[&["-C", &self.place][..], args].concat())
    }

    /// `git add` for one of the files in there, with the repository it belongs to.
    fn note(&mut self, who: usize, f: &str) {
        let (place, name) = match &self.inner {
            Some(i) if i == f => (i.clone(), Path::new(f).file_name().unwrap().to_str()),
            Some(i) if self.in_inner(f) => (i.clone(), f.get(i.len() + 1..)),
            _ => (String::new(), Some(f)),
        };
        let place = format!("{}/{place}", self.place);
        let name = format!("./{}", name.unwrap());
        // `-f`: beside a single locked file everything is on the ignore list, and it too
        let add = ["git", place.trim_end_matches('/'), "add", "-f", "--", &name];
        self.cflk(who, &add);
    }

    /// Whether the folder with a key of its own is this one, or lies in it.
    fn holds_inner(&self, name: &str) -> bool {
        let inner = self.inner.as_deref().map(Path::new);
        inner.is_some_and(|i| i.starts_with(name))
    }

    /// A name in there. Some stand for a file at one time and for a folder at another, and some nobody should give to a file.
    fn name(&mut self, area: &str) -> String {
        loop {
            let folder = self.dice.of(&["", "", "a/", "a/b/", "c \u{fc}/"]);
            let stem = self.dice.of(&["a", "b", "one", "\u{e4} \"b\"\t"]);
            let ending = self.dice.of(&["", ".txt", ".mkv", ".pdf", ".CR2"]);
            let name = format!("{area}{folder}{stem}{ending}");
            if !self.holds_inner(&name) {
                return name;
            }
        }
    }

    fn content(&mut self) -> Vec<u8> {
        self.made += 1;
        let n = self.made as u32;
        let big = (0..300_000).map(|k: u32| (k ^ n).wrapping_mul(0x9e37_79b1));
        match self.dice.next(10) {
            0 => Vec::new(),
            1..=3 => format!("text {n}\n").into(),
            4 => format!("text {n}\r\nand more\r\n").into(),
            5 | 6 => format!("\0 no text {n}").into(),
            7 | 8 => big.flat_map(u32::to_le_bytes).collect(),
            _ => big.map(|k| format!("{k}\n")).collect::<String>().into(),
        }
    }

    /// One that differs from every other, an empty one before it too.
    fn never_empty(&mut self, who: usize) -> Vec<u8> {
        let content = self.content();
        [content, format!("{who}, {}\n", self.made).into()].concat()
    }

    /// Everything of one kind in this area.
    fn there(&self, who: usize, area: &str, folders: bool) -> Vec<String> {
        let top = self.law(who);
        let (mut out, mut todo) = (Vec::new(), vec![top.join(area)]);
        while let Some(d) = todo.pop() {
            for at in fs::read_dir(d).into_iter().flatten().flatten() {
                let (name, dir) = (at.file_name(), at.file_type().unwrap().is_dir());
                if dir {
                    todo.push(at.path());
                }
                let hidden = name.to_string_lossy();
                let ours = hidden.starts_with(".git") || hidden == "mine.tmp" || hidden == STAYS;
                if dir == folders && !ours {
                    let name = at.path().strip_prefix(&top).unwrap().to_path_buf();
                    out.push(name.to_str().unwrap().into());
                }
            }
        }
        out.retain(|n: &String| !folders || !self.holds_inner(n));
        out.sort();
        out
    }

    /// Whether nothing lies in the way of a new file there.
    fn is_free(&self, who: usize, name: &str) -> bool {
        let (law, name) = (self.law(who), Path::new(name));
        let over = name.ancestors().skip(1);
        let kind = |n: &Path| fs::symlink_metadata(law.join(n));
        over.into_iter()
            .all(|d| kind(d).is_ok_and(|m| m.is_dir()) || kind(d).is_err())
            && kind(name).is_err()
    }

    /// The place for a file or folder: what lies in its way goes.
    fn free(&self, who: usize, name: &str) -> PathBuf {
        let mut at = self.law(who);
        let parts: Vec<&str> = name.split('/').collect();
        for (k, part) in parts.iter().enumerate() {
            at.push(part);
            let last = k + 1 == parts.len();
            match fs::symlink_metadata(&at) {
                Ok(m) if !m.is_dir() => fs::remove_file(&at).unwrap(),
                Ok(_) if last => fs::remove_dir_all(&at).unwrap(),
                _ => {}
            }
            if !last {
                fs::create_dir_all(&at).unwrap();
            }
        }
        at
    }

    /// One thing that somebody does, in one part of the folder or in all of it.
    fn step(&mut self, who: usize, area: &str) {
        let law = self.law(who);
        let (files, folders) = (self.there(who, area, false), self.there(who, area, true));
        let new = self.name(area);
        let what = self.dice.next(22);
        let one = (!files.is_empty()).then(|| self.dice.of(&files).clone());
        let dir = (!folders.is_empty()).then(|| self.dice.of(&folders).clone());
        // What has lain open in the folder around it before goes only when somebody says so clearly, and the guard lets nothing out.
        let of_inner = |n: &Option<String>| n.as_ref().is_some_and(|n| self.in_inner(n));
        if matches!(what, 8..=12 if of_inner(&one))
            || matches!(what, 13 | 14 if of_inner(&dir))
            || (self.in_inner(&new) && !self.is_free(who, &new))
        {
            return;
        }
        // From one locked folder into another goes the file itself, and not its note.
        if self.in_inner(&new) {
            for n in one.iter().chain(&dir) {
                self.cflk(who, &["open", &format!("{}/{n}", self.place)]);
            }
        }
        let what = match (what, one, dir) {
            (0..=5, ..) => {
                let content = self.content();
                fs::write(self.free(who, &new), &content).unwrap();
                format!("writes {new:?}, {} bytes", content.len())
            }
            (6 | 7, Some(f), _)
                if law
                    .join(&f)
                    .metadata()
                    .is_ok_and(|m| m.is_file() && m.len() < 9999) =>
            {
                let mut all = fs::read(law.join(&f)).unwrap();
                all.extend(format!("one more line, {}\n", self.log.len()).bytes());
                fs::write(law.join(&f), all).unwrap();
                format!("writes in {f:?}")
            }
            (8 | 9, Some(f), _) => {
                fs::remove_file(law.join(&f)).unwrap();
                format!("deletes {f:?}")
            }
            // While somebody else is at work too, the ending stays. The other one may just be saving the first big file of that ending, which makes a note of this one;
            // and when it gets another ending and is changed at the same time, git cannot know that only one side has changed it. `cflk` asks then.
            (10 | 11, Some(f), _)
                if !new.starts_with(&format!("{f}/"))
                    && new != f
                    && (area.is_empty()
                        || Path::new(&f).extension() == Path::new(&new).extension()) =>
            {
                let aside = self.all[who].home.join("aside");
                fs::rename(law.join(&f), &aside).unwrap();
                fs::rename(&aside, self.free(who, &new)).unwrap();
                format!("{f:?} -> {new:?}")
            }
            (12, Some(f), _) if law.join(&f).is_file() => {
                // what is new out here and in there as well lies open here, and the guard would rightly not let that out
                let which = format!("./{f}");
                if self.in_inner(&new)
                    && !self
                        .git(who, &["status", "--porcelain", "--", &which])
                        .is_empty()
                {
                    return;
                }
                let content = fs::read(law.join(&f)).unwrap();
                fs::write(self.free(who, &new), content).unwrap();
                format!("copies {f:?} to {new:?}")
            }
            (13, _, Some(d)) => {
                fs::remove_dir_all(law.join(&d)).unwrap();
                format!("deletes {d:?} with all that is in it")
            }
            (14, _, Some(d)) => {
                let aside = self.all[who].home.join("aside");
                fs::rename(law.join(&d), &aside).unwrap();
                fs::rename(&aside, self.free(who, &new)).unwrap();
                format!("{d:?} -> {new:?}, a folder")
            }
            (15, Some(f), _) if law.join(&f).is_file() => {
                let mode = self.dice.of(&[0o644, 0o755]);
                fs::set_permissions(law.join(&f), fs::Permissions::from_mode(*mode)).unwrap();
                format!("{f:?} gets {mode:o}")
            }
            (16, ..) => {
                // each with a text of its own: the guard lets nothing out that says the same as something in the folder in the folder
                let (to, way) = (self.name(""), "./".repeat(self.log.len()));
                std::os::unix::fs::symlink(way + &to, self.free(who, &new)).unwrap();
                format!("{new:?} leads to {to:?}")
            }
            // `cflk lock` begins nothing when something was noted and has changed since
            (17, Some(f), _) if law.join(".git").exists() => {
                self.note(who, &f);
                format!("notes {f:?} for the next commit")
            }
            (18, Some(f), _) if law.join(".git").exists() && !self.in_inner(&f) => {
                let which = format!("./{f}");
                // by this name: somebody may have set `log.follow`, and then git lists versions too in which it had another one
                let own = ["log", "--no-follow", "--format=%H", "--diff-filter=d"];
                let all = self.git(who, &[&own[..], &["--", &which]].concat());
                let all: Vec<&str> = all.lines().collect();
                if all.is_empty() {
                    return;
                }
                let one = *self.dice.of(&all);
                self.git(who, &["checkout", "-q", one, "--", &which]);
                format!("takes back {f:?} as it was in {}", &one[..12])
            }
            (19, ..) if law.join(".git").exists() => {
                // git itself cannot do it when a folder has come where a file was, or the other way round; and of a file behind a link that leads to itself its
                // `status` does not even say that it is gone
                let now = self.git(who, &["status", "--porcelain"]);
                let all = self.git(who, &["ls-files", "-z"]);
                let gone = |n: &str| fs::symlink_metadata(law.join(n)).is_err();
                if now.is_empty()
                    || now.lines().any(|l| l[..2].contains(['D', 'T']))
                    || all.split_terminator('\0').any(gone)
                {
                    return;
                }
                self.git(who, &["stash", "-q", "-u"]);
                self.git(who, &["stash", "pop", "-q"]);
                "puts everything away and takes it back".into()
            }
            // he does not know what it is; when somebody else makes a rule in there at the same time, both have changed it, and he is asked
            (20, ..) if area.is_empty() && law.join(".gitattributes").exists() => {
                fs::remove_file(law.join(".gitattributes")).unwrap();
                "deletes .gitattributes".into()
            }
            (21, ..) => {
                let inner = self.inner.iter().map(|i| format!("{i}/.git"));
                let mut all: Vec<String> = inner.chain([".git".into()]).collect();
                all.retain(|n| law.join(n).exists());
                if all.is_empty() {
                    return;
                }
                let one = self.dice.of(&all).clone();
                fs::remove_file(law.join(&one)).unwrap();
                format!("deletes {one:?}")
            }
            _ => return,
        };
        let who = &self.all[who].name;
        self.log.push(format!("{who}: {what}"));
    }

    fn in_inner(&self, name: &str) -> bool {
        let inner = self.inner.as_deref();
        inner.is_some_and(|i| Path::new(name).starts_with(i))
    }

    /// What happens to the folder as a whole, or beside it. Everything is saved then, and everybody has it. No file in there changes.
    fn seldom(&mut self, who: usize) -> Option<String> {
        let new = format!(
            "{}{}",
            self.dice.of(&["papers", "deep/er/"]),
            self.log.len()
        );
        let p = &self.all[who];
        match self.dice.next(8) {
            // work in the repository around it, on a branch, and then for everybody
            0 | 1 => {
                p.write(&format!("{new}.txt"), "open\n");
                let own = p.run("git", &["branch", "--show-current"]);
                for args in [
                    &["switch", "-q", "-c", "draft"][..],
                    &["add", "-A"],
                    &["commit", "-qm", "open"],
                    &["switch", "-q", own.trim()],
                    &["merge", "-q", "--no-ff", "--no-edit", "draft"],
                    &["branch", "-q", "-d", "draft"],
                ] {
                    p.run("git", args);
                }
                self.around(who);
                for other in 0..3 {
                    self.pull(other);
                    assert!(self.all[other].has(&format!("{new}.txt")));
                }
                let name = &self.all[who].name;
                self.log.push(format!("{name}: {new}.txt around it"));
            }
            6 | 7 => self.for_a_while(who),
            2 if self.inner.is_none() => {
                let folder = self.dice.next(3) > 0;
                let mut all = self.there(who, "", folder);
                all.retain(|n| !n.contains('\t')); // `cflk` says that nothing locked can be called so
                all.retain(|n| !self.law(who).join(n).is_symlink());
                if !all.is_empty() {
                    let one = self.dice.of(&all).clone();
                    if folder {
                        p.write(&format!("{}/{one}/{STAYS}", self.place), "stays\n");
                    }
                    self.cflk(who, &["save"]);
                    self.cflk(who, &["open", &self.place.clone()]); // its big files too, or they could not get the new key
                    self.cflk(who, &["lock", &format!("{}/{one}", self.place)]);
                    self.cflk(who, &["save"]);
                    self.inner = Some(one);
                }
            }
            3 => {
                // half of the time by hand first, and `cflk` is told later
                if self.dice.next(2) == 0 {
                    let to = self.all[who].repo.join(&new);
                    fs::create_dir_all(to.parent().unwrap()).unwrap();
                    fs::rename(self.law(who), to).unwrap();
                    let said = self.all[who].fails("cflk", &["open"]);
                    let how = format!("`cflk move {} {new}`", self.place);
                    assert!(said.contains(&how), "{how}: {said}");
                }
                self.cflk(who, &["move", &self.place.clone(), &new]);
                for other in (0..3).filter(|o| *o != who) {
                    self.cflk(other, &["open"]);
                }
                self.place = new;
            }
            // a branch in the folder itself, by git's own means, while the main one goes on
            4 => {
                self.git(who, &["switch", "-q", "-c", "own"]);
                self.by_hand(who);
                self.git(who, &["switch", "-q", "main"]);
                self.by_hand(who);
                self.git(who, &["merge", "-q", "--no-edit", "own"]);
                self.git(who, &["branch", "-q", "-d", "own"]);
                self.cflk(who, &["save"]);
            }
            _ => {
                self.cflk(who, &["tidy", &self.place.clone()]);
            }
        }
        None
    }

    /// The repository around it, to the forge and from there. A further working copy has a branch of its own.
    fn around(&self, who: usize) {
        self.all[who].run("git", &["push", "-q", "origin", "HEAD:main"]);
    }

    fn pull(&self, who: usize) {
        self.all[who].run("git", &["pull", "-q", "--ff-only", "origin", "main"]);
    }

    /// An ordinary folder, for everybody, and then somebody locks it again. The one in it stays locked all the time.
    fn for_a_while(&mut self, who: usize) {
        let place = self.place.clone();
        self.cflk(who, &["unlock", &place]);
        // By chance one of its files may be the same as one in the folder that stays locked in it. That would be open for everybody then, so the guard asks for a word, before
        // the commit and once more before the push: whoever pushes may be somebody else.
        let mut asked = Vec::new();
        for how in [
            &["commit", "-qm", "an ordinary one"][..],
            &["push", "-q", "origin", "HEAD:main"],
        ] {
            let o = self.all[who].command("git", how).output().unwrap();
            asked.push(!o.status.success());
            if o.status.success() {
                continue;
            }
            let said = String::from_utf8_lossy(&o.stderr);
            assert!(
                said.contains("has the same content as a file in"),
                "{said}\n{}",
                self.told()
            );
            // as it says; `--no-verify` would leave the big files here
            let guard = format!("hook.cflk-{}.enabled=false", how[0]);
            self.all[who].run("git", &[&["-c", &guard], how].concat());
        }
        assert_eq!(asked[0], asked[1], "{}", self.told());
        for other in (0..3).filter(|o| *o != who) {
            self.cflk(other, &["open"]);
            self.pull(other);
        }
        let right = all_in(&self.law(who));
        for p in &self.all {
            let (has, said) = (all_in(&p.repo.join(&place)), p.run("cflk", &["status"]));
            let seen = p.run("git", &["status", "--porcelain"]);
            let good = has == right && !p.repo.join(&place).join(".git").exists();
            assert!(
                good && seen.is_empty() && !said.contains(&format!("  {place}  ")),
                "{}: {seen}\n{said}\n{has:#?}\n{right:#?}\n{}",
                p.name,
                self.told()
            );
        }
        // one of those who have the big files
        let again = self.dice.next(2);
        self.cflk(again, &["lock", &place]);
        self.all[again].run("git", &["commit", "-qm", "locked again"]);
        self.around(again);
        for other in (0..3).filter(|o| *o != again) {
            self.pull(other);
            self.clear_the_way(other);
            self.cflk(other, &["open"]);
        }
    }

    /// `git pull` leaves what only this person has, and `cflk` opens nothing around it: it says what lies there, and the person moves it away.
    fn clear_the_way(&mut self, who: usize) {
        let mine = self.law(who).join("mine.tmp");
        if !mine.exists() {
            return;
        }
        let said = self.all[who].fails("cflk", &["open"]);
        let told = format!(
            "{}: something else lies there already (mine.tmp)",
            self.place
        );
        assert!(said.contains(&told), "{said}\n{}", self.told());
        fs::remove_file(mine).unwrap();
        self.log
            .push(format!("{}: moves mine.tmp away", self.all[who].name));
    }

    /// A new file, committed with git's own commands.
    fn by_hand(&mut self, who: usize) {
        let (name, content) = (format!("by hand {}.mkv", self.log.len()), self.content());
        fs::write(self.law(who).join(&name), &content).unwrap();
        self.git(who, &["add", "-A"]);
        self.git(who, &["commit", "-qm", "by hand"]);
        let (who, n) = (&self.all[who].name, content.len());
        self.log.push(format!("{who}: commits {name:?}, {n} bytes"));
    }

    /// Two change the same file at once, each in his own way. The second one is told so, and decides. Returns which file.
    fn both(&mut self, one: usize, two: usize) -> Option<String> {
        let mut all = self.there(one, "", false);
        all.retain(|f| !self.law(one).join(f).is_symlink());
        if all.is_empty() {
            return None;
        }
        let f = self.dice.of(&all).clone();
        for who in [one, two] {
            let content = self.never_empty(who);
            fs::write(self.law(who).join(&f), &content).unwrap();
            let (who, n) = (&self.all[who].name, content.len());
            self.log
                .push(format!("{who}: {f:?}, {n} bytes, at the same time"));
        }
        self.cflk(one, &["save"]);
        self.second(two);
        let content = self.content();
        fs::write(self.law(two).join(&f), &content).unwrap();
        self.note(two, &f);
        self.cflk(two, &["save"]);
        Some(f)
    }

    /// The one who saves later is told.
    fn second(&mut self, who: usize) {
        let p = &self.all[who];
        let said = p.command("cflk", &["save"]).output().unwrap().stderr;
        let said = String::from_utf8(said).unwrap();
        self.log.push(format!("{}: cflk save: {said}", p.name));
        assert!(said.contains("both sides changed"), "{}", self.told());
    }

    /// The same with the single file. He takes one of the two as it is, or makes a third one of them.
    fn both_single(&mut self, one: usize, two: usize) {
        for who in [one, two] {
            let content = self.never_empty(who);
            self.all[who].write(SINGLE, &content);
            let n = content.len();
            self.log
                .push(format!("{who}: {SINGLE}, {n} bytes, at the same time"));
        }
        self.cflk(one, &["save"]);
        self.second(two);
        match self.dice.next(3) {
            0 => {
                let content = self.content();
                self.all[two].write(SINGLE, content);
            }
            which => {
                let which = ["--ours", "--theirs"][which - 1];
                self.cflk(two, &["git", SINGLE, "checkout", "-q", which, "--", SINGLE]);
            }
        }
        self.cflk(two, &["git", SINGLE, "add", "-f", SINGLE]);
        self.cflk(two, &["save"]);
    }

    /// `cflk` with these words; nobody may be told about trouble.
    fn cflk(&mut self, who: usize, args: &[&str]) -> String {
        let p = &self.all[who];
        let o = p.command("cflk", args).output().unwrap();
        let said = String::from_utf8_lossy(&o.stderr) + String::from_utf8_lossy(&o.stdout);
        self.log.push(format!("{}: cflk {args:?}: {said}", p.name));
        let bad = ["error", "fatal", "warning", "panicked"];
        let fine = o.status.success() && !bad.iter().any(|b| said.contains(b));
        assert!(fine, "{}", self.told());
        said.into_owned()
    }

    fn told(&self) -> String {
        let last = self.log.len().saturating_sub(60);
        format!(
            "CFLK_DAY={}\n{}",
            self.number,
            self.log[last..].join("\n").trim_end()
        )
    }

    fn single(&self, who: usize) -> String {
        let at = self.all[who].repo.join(SINGLE);
        let program = at.metadata().unwrap().permissions().mode() & 0o100 != 0;
        format!("{}, program: {program}", named(&fs::read(at).unwrap()))
    }

    /// Somebody does something with that one.
    fn with_single(&mut self, who: usize) {
        let at = self.all[who].repo.join(SINGLE);
        let what = match self.dice.next(7) {
            0..=2 => {
                let content = self.content();
                fs::write(&at, &content).unwrap();
                format!("{} bytes", content.len())
            }
            // so do most editors
            3 => {
                let (content, aside) = (self.content(), self.all[who].home.join("aside"));
                fs::write(&aside, &content).unwrap();
                fs::rename(&aside, &at).unwrap();
                format!("another file, {} bytes", content.len())
            }
            4 => {
                let mode = *self.dice.of(&[0o644, 0o755]);
                fs::set_permissions(&at, fs::Permissions::from_mode(mode)).unwrap();
                format!("gets {mode:o}")
            }
            5 => {
                let all = self.all[who].run("cflk", &["git", SINGLE, "log", "--format=%H"]);
                let all: Vec<&str> = all.lines().collect();
                let one = *self.dice.of(&all);
                self.cflk(who, &["git", SINGLE, "checkout", "-q", one, "--", SINGLE]);
                format!("as it was in {}", &one[..12])
            }
            _ => {
                fs::remove_file(&at).unwrap();
                self.cflk(who, &["open"]);
                "deleted by mistake, and brought back".into()
            }
        };
        self.log.push(format!("{who}: {SINGLE}: {what}"));
        if self.dice.next(3) == 0 {
            self.cflk(who, &["git", SINGLE, "add", "-f", SINGLE]);
        }
    }

    /// Everybody has this. The rules for big files are written by `cflk` itself, so only that all have the same ones.
    fn all_same(&self, mut right: BTreeMap<PathBuf, String>, single: &str) {
        let rules = |n: &Path| n.file_name().is_some_and(|n| n == ".gitattributes");
        right.retain(|n, _| !rules(n));
        right.extend(all_in(&self.law(0)).into_iter().filter(|(n, _)| rules(n)));
        for who in 0..self.all.len() {
            self.same(&right, single, who);
        }
    }

    fn same(&self, right: &BTreeMap<PathBuf, String>, single: &str, who: usize) {
        assert_eq!(self.single(who), single, "{SINGLE}: {}", self.told());
        let p = &self.all[who];
        let has = all_in(&self.law(who));
        let names = right.keys().chain(has.keys());
        let differ: Vec<String> = names
            .filter(|n| right.get(*n) != has.get(*n))
            .map(|n| format!("{}: {:?} | {:?}", n.display(), right.get(n), has.get(n)))
            .collect();
        assert!(
            differ.is_empty(),
            "{}: {differ:#?}\n{}",
            p.name,
            self.told()
        );
        for at in [".", &self.place] {
            let said = p.run("git", &["-C", at, "status", "--porcelain"]);
            assert_eq!(said, "", "{}, {at}: {}", p.name, self.told());
        }
        let said = p.run("cflk", &["status"]);
        let all = 2 + self.inner.iter().len();
        let good = said.lines().filter(|l| l.contains("  saved")).count(); // and perhaps that big files were left out
        assert_eq!(good, all, "{}: {said}\n{}", p.name, self.told());
    }
}

/// Returns what has happened.
fn a_day(number: usize, rounds: usize) -> String {
    let w = World::new();
    let all: Vec<Person> = ["anna", "ben", "carl"].map(|n| w.person(n)).into();
    let mut day = Day {
        number,
        dice: Dice::new(number),
        all,
        log: Vec::new(),
        made: 0,
        place: "law".into(),
        inner: None,
    };
    day.all[2].more = vec![("GIT_LFS_SKIP_SMUDGE".into(), "1".into())];
    day.all[0].begin();
    if number % 2 == 0 {
        let (anna, others) = day.all.split_at_mut(1);
        others[0].sits_beside(&anna[0]);
    }
    day.all[0].write("law/.gitignore", "*.tmp\n");
    for _ in 0..day.dice.next(6) {
        day.step(0, "");
    }
    day.all[0].write(SINGLE, "a small one\n");
    day.cflk(0, &["lock", "law", SINGLE]);
    for who in [1, 2] {
        day.pull(who);
        day.cflk(who, &["open"]);
    }
    for _ in 0..rounds {
        let first = day.dice.next(3);
        // alone, and all over the folder; or two at once, each in a part of his own
        let two = day.dice.next(3) == 0;
        let second = (first + 1 + day.dice.next(2)) % 3;
        let who = if two {
            vec![first, second]
        } else {
            vec![first]
        };
        let mut right = all_in(&day.law(first));
        for who in &who {
            let own = format!("{}/", day.all[*who].name);
            let area = if two { own.as_str() } else { "" };
            for _ in 0..=day.dice.next(6) {
                day.step(*who, area);
            }
            let law = day.law(*who);
            fs::write(law.join("mine.tmp"), "stays here\n").unwrap();
            right.retain(|n, _| !n.starts_with(area) && two);
            let has = all_in(&law).into_iter();
            right.extend(has.filter(|(n, _)| !two || n.starts_with(area)));
        }
        if day.dice.next(3) == 0 {
            day.with_single(first);
        }
        let mut single = day.single(first);
        for who in &who {
            day.cflk(*who, &["save"]);
        }
        for who in 0..3 {
            day.cflk(who, &["open"]);
        }
        day.all_same(right, &single);
        let before = all_in(&day.law(first));
        let changed = match day.dice.next(7) {
            0 | 1 => day.seldom(first),
            2 => day.both(first, second),
            3 => {
                day.both_single(first, second);
                single = day.single(second);
                None
            }
            _ => continue,
        };
        for who in 0..3 {
            day.cflk(who, &["open"]);
        }
        let now = all_in(&day.law(second));
        for (n, what) in before {
            let kept = now.get(&n) == Some(&what) || n.ends_with(".gitattributes");
            let meant = changed.as_deref().map(Path::new) == Some(&n);
            assert!(kept || meant, "{}: {}", n.display(), day.told());
        }
        day.all_same(now, &single);
        for who in 0..3 {
            fs::remove_file(day.law(who).join("mine.tmp")).ok();
        }
    }
    let (right, single) = (all_in(&day.law(0)), day.single(0));
    day.all.push(w.person("dora"));
    day.cflk(3, &["open"]);
    day.all_same(right, &single);
    day.log.join("\n")
}

#[test]
fn ordinary_days() {
    if !lfs_is_here() {
        return;
    }
    let number = |name: &str| std::env::var(name).ok().and_then(|n| n.parse().ok());
    if let Some(n) = number("CFLK_DAY") {
        return eprintln!("{}", a_day(n, 12));
    }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    let (first, days) = (now.unwrap().as_micros() as usize, number("CFLK_DAYS"));
    let next = AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..std::thread::available_parallelism().map_or(1, |n| n.get() / 4) {
            s.spawn(|| loop {
                let n = next.fetch_add(1, Relaxed);
                if n >= days.unwrap_or(2) {
                    return;
                }
                a_day(first + n, 12);
            });
        }
    });
}
