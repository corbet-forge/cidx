//! Three people do whatever comes to their mind with the same locked folders, one after the other or at the same time, and `cflk` is killed under their
//! hands now and then. A book is kept of every word that somebody wrote. After each step each word is still there: in the files of whoever wrote it or in
//! the history. In the end all have the same, a newcomer too, and nothing of it can be read at the forge or in the repository around. In every second storm the
//! second one sits in a further working copy (`git worktree`) on the first one's computer.
//!
//! `CFLK_STORM=<seed>` repeats one storm, `CFLK_STORMS=<how many>` runs more of them, `CFLK_STEPS` makes them longer.

mod world;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
};
use world::{files, holds, Dice, Person, World, ODD};

/// The files in a folder are called f0.txt, f1.txt and so on, and one as nobody should call a file.
fn called(n: usize) -> String {
    if n == 6 {
        ODD.into()
    } else {
        format!("f{n}.txt")
    }
}

struct Who<'a> {
    p: Person<'a>,
    /// Words this person wrote and that have to be somewhere.
    wrote: BTreeSet<String>,
    /// Those of them that are known to be at the forge.
    safe: BTreeSet<String>,
}

struct Storm<'a> {
    seed: u64,
    dice: Dice,
    words: usize,
    log: Vec<String>,
    all: Vec<Who<'a>>,
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.lines().filter(|l| l.starts_with("word-"))
}

/// Everything that lies in the working copy, without git's own files.
fn lying(dir: &Path) -> String {
    let mut out = String::new();
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        let (p, name) = (e.path(), e.file_name());
        if name == ".git" {
            continue;
        }
        if p.is_dir() {
            out += &lying(&p);
        } else {
            out += &fs::read_to_string(&p).unwrap_or_default();
            out.push('\n');
        }
    }
    out
}

/// Every version of every file that a branch or git's list still names, of all locked folders of this person.
fn history(p: &Person, only_forge: bool) -> String {
    let mut out = String::new();
    for e in fs::read_dir(p.inside()).into_iter().flatten().flatten() {
        let git = e.path().join("git");
        if !git.is_dir() {
            continue;
        }
        let which = if only_forge {
            "git rev-list --objects --remotes"
        } else {
            // also what is only noted for the next commit, and a commit no branch names
            "git rev-list --objects --all; git ls-files -s | cut -d' ' -f2; git rev-list --objects HEAD 2>/dev/null; true"
        };
        let script = format!("{{ {which}; }} | cut -d' ' -f1 | sort -u | git cat-file --batch");
        let mut c = p.command("sh", &["-c", &script]);
        let o = c.env("GIT_DIR", &git).output().unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        out += &String::from_utf8_lossy(&o.stdout);
    }
    out
}

impl Storm<'_> {
    fn word(&mut self, who: usize) -> String {
        self.words += 1;
        let w = format!("word-{:x}-{}-end", self.seed, self.words);
        self.all[who].wrote.insert(w.clone());
        w
    }

    /// Whoever takes a word out again may lose it.
    fn dropped(&mut self, who: usize, text: &str) {
        for w in words(text) {
            self.all[who].wrote.remove(w);
        }
    }

    /// Number and place of all locked things that are open there.
    fn places(&self, who: usize) -> BTreeMap<String, (String, bool)> {
        let o = self.all[who].p.command("cflk", &["status"]).output();
        let said = String::from_utf8(o.unwrap().stdout).unwrap();
        said.lines()
            .filter_map(|l| {
                let w: Vec<&str> = l.split_whitespace().collect();
                let id = w.get(1)?.strip_prefix("cflk-")?;
                Some((id.to_string(), (w[2].to_string(), w[0] == "file")))
            })
            .collect()
    }

    /// Runs cflk; `mortal`: it, or one of the gits it starts, may be killed at some moment.
    fn cflk(&mut self, who: usize, args: &[&str], mortal: bool) -> (bool, String) {
        let p = &self.all[who].p;
        let mut c = p.command("cflk", args);
        let mut note = String::new();
        if mortal && self.dice.next(3) == 0 {
            let n = self.dice.next(70) + 1;
            let dir = p.home.join(format!("bad-{}", world::next()));
            fs::create_dir_all(&dir).unwrap();
            let git = std::env::split_paths(&std::env::var_os("PATH").unwrap())
                .map(|d| d.join("git"))
                .find(|p| p.exists())
                .unwrap();
            // cflk itself, that git before it begins, that git after a few thousandths of a second, or both of them then
            let how = self.dice.next(4);
            let git = git.display();
            let short = format!("timeout -s KILL 0.00{} {git} \"$@\"", self.dice.next(9) + 1);
            let end = match how {
                0 => "kill -9 $PPID; exit 9".to_string(),
                1 => "exit 137".into(),
                2 => format!("{short}; exit $?"),
                _ => format!("{short}; kill -9 $PPID; exit 9"),
            };
            let text = format!(
                "#!/bin/sh\necho x >> '{0}/n'\n[ $(wc -l < '{0}/n') -ge {n} ] && mkdir '{0}/done' 2>/dev/null && {{ {end}; }}\nexec {git} \"$@\"\n",
                dir.display(),
            );
            fs::write(dir.join("git"), text).unwrap();
            fs::set_permissions(dir.join("git"), fs::Permissions::from_mode(0o755)).unwrap();
            let path = c.get_envs().find(|(k, _)| *k == "PATH").unwrap().1.unwrap();
            let path = format!("{}:{}", dir.display(), path.to_str().unwrap());
            c.env("PATH", path);
            note = format!(" [death {how} at {n}]");
        }
        let o = c.output().unwrap();
        let said =
            String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr);
        self.log.push(format!(
            "{}: cflk {}{note}: {:?}\n      {}",
            self.all[who].p.name,
            args.join(" "),
            o.status.code(),
            said.trim().replace('\n', "\n      ")
        ));
        // a git that was killed before it could say whose lock it is: git asks the person to take it away
        if said.contains("File exists") {
            let left = said
                .split(['\'', '"', ' '])
                .filter(|w| w.ends_with(".lock"));
            for f in left {
                let _ = fs::remove_file(self.all[who].p.repo.join(f));
            }
        }
        (o.status.success(), said)
    }

    /// Decides whatever git left undecided, and keeps what both wrote.
    fn decide(&mut self, who: usize) {
        for (place, file) in self.places(who).into_values() {
            let ask = ["diff", "--name-only", "--diff-filter=U", "-z"];
            let ask = [&["git", &place][..], &ask].concat();
            let p = &self.all[who].p;
            let (o, repo) = (p.command("cflk", &ask).output().unwrap(), p.repo.clone());
            let names: BTreeSet<String> = String::from_utf8_lossy(&o.stdout)
                .split_terminator('\0')
                .map(String::from)
                .collect();
            for n in names {
                let at = if file {
                    repo.join(&place)
                } else {
                    repo.join(&place).join(&n)
                };
                if let Ok(text) = fs::read_to_string(&at) {
                    let sign = ["<<<<<<<", "=======", ">>>>>>>", "|||||||"];
                    let keep = |l: &&str| !sign.iter().any(|s| l.starts_with(s));
                    let text: Vec<&str> = text.lines().filter(keep).collect();
                    fs::write(&at, text.join("\n") + "\n").unwrap();
                }
                // this one meets a lock that was left behind, too
                self.cflk(who, &["git", &place, "add", "-A", "-f", "--", &n], false);
            }
        }
    }

    fn step(&mut self) {
        let who = self.dice.next(self.all.len());
        let mut places: Vec<(String, bool)> = self.places(who).into_values().collect();
        places.sort();
        let name = self.all[who].p.name.clone();
        match self.dice.next(21) {
            // write, take away, rename: as an editor and a person do it
            0..=8 => {
                if places.is_empty() {
                    return;
                }
                let (place, file) = self.dice.of(&places).clone();
                let at = self.all[who].p.repo.join(&place);
                let f = match (file, self.dice.next(7)) {
                    (true, _) => at.clone(),
                    (_, n @ 0..=1) => at.join("sub").join(called(n)),
                    (_, n) => at.join(called(n)),
                };
                if !file && !at.is_dir() {
                    return; // taken away by a kill; nobody writes there now
                }
                let old = fs::read_to_string(&f).ok();
                match (self.dice.next(9), old) {
                    (0, Some(old)) if !file => {
                        fs::remove_file(&f).unwrap();
                        self.dropped(who, &old);
                        self.log.push(format!("{name}: deletes {}", f.display()));
                    }
                    (1, Some(_)) if !file => {
                        let to = f.with_file_name(called(self.dice.next(5) + 2));
                        if !to.exists() {
                            fs::rename(&f, &to).unwrap();
                            self.log
                                .push(format!("{name}: {} -> {}", f.display(), to.display()));
                        }
                    }
                    (n, old) => {
                        let mut lines: Vec<String> = old
                            .iter()
                            .flat_map(|o| o.lines().map(String::from))
                            .collect();
                        if n == 2 && !lines.is_empty() {
                            let away = lines.remove(self.dice.next(lines.len()));
                            self.dropped(who, &away);
                        }
                        let w = self.word(who);
                        let at = self.dice.next(lines.len() + 1);
                        lines.insert(at, w.clone());
                        fs::create_dir_all(f.parent().unwrap()).unwrap();
                        let text = lines.join("\n") + "\n";
                        if n % 2 == 0 {
                            fs::write(&f, text).unwrap();
                        } else {
                            let new = f.with_extension("new~");
                            fs::write(&new, text).unwrap();
                            fs::rename(&new, &f).unwrap();
                        }
                        self.log
                            .push(format!("{name}: writes {w} into {}", f.display()));
                    }
                }
            }
            9..=11 => {
                let (ok, said) = self.cflk(who, &["save", "-m", "storm"], true);
                if !ok && said.contains("add ") {
                    self.decide(who);
                    self.cflk(who, &["save"], true);
                }
            }
            12..=13 => {
                self.cflk(who, &["open"], true);
            }
            14 => {
                let folders: Vec<&String> =
                    places.iter().filter(|(_, f)| !f).map(|(p, _)| p).collect();
                if folders.is_empty() {
                    return;
                }
                let from = self.dice.of(&folders).to_string();
                let last = format!("moved{}", self.dice.next(3));
                let to = match (self.dice.next(3), from.rsplit_once('/')) {
                    (0, _) => format!("deep/er/{last}"),
                    (1, Some((over, _))) => format!("{over}/{last}"),
                    _ => last,
                };
                self.cflk(who, &["move", &from, &to], true);
            }
            // git's own commands in a folder
            15 => {
                let Some((place, _)) = places.iter().find(|(_, f)| !f).cloned() else {
                    return;
                };
                for args in [
                    &["git", &place, "add", "-A"][..],
                    &["git", &place, "commit", "-qm", "by hand"],
                    &["git", &place, "pull", "-q", "--no-rebase", "--no-edit"],
                    &["git", &place, "push", "-q"],
                ] {
                    self.cflk(who, args, false);
                }
            }
            // two at the same moment, or two windows of one person
            16 | 17 => {
                let other = self.dice.next(self.all.len());
                let what = ["save", "open"];
                let (a, b) = (*self.dice.of(&what), *self.dice.of(&what));
                let run = |w: usize, what: &str| self.all[w].p.command("cflk", &[what]);
                let (a, b) = (run(who, a), run(other, b));
                let [a, b] = [a, b].map(|mut c| {
                    c.stdout(std::process::Stdio::piped())
                        .stderr(std::process::Stdio::piped())
                        .spawn()
                        .unwrap()
                });
                for (w, o) in [(who, a), (other, b)] {
                    let o = o.wait_with_output().unwrap();
                    let said = String::from_utf8_lossy(&o.stdout).into_owned()
                        + &String::from_utf8_lossy(&o.stderr);
                    let said = said.trim().replace('\n', "\n      ");
                    self.log.push(format!(
                        "{}: at once: {:?}\n      {said}",
                        self.all[w].p.name,
                        o.status.code()
                    ));
                }
            }
            18 => {
                if let Some((place, _)) = places.first().cloned() {
                    self.cflk(who, &["tidy", &place], true);
                }
            }
            // moved or copied by hand, and then everything around it is committed
            19 => {
                let all: Vec<&String> = places.iter().filter(|(_, f)| !f).map(|(p, _)| p).collect();
                if all.is_empty() {
                    return;
                }
                let from = self.dice.of(&all).to_string();
                let to = ["by-hand", "deep/by-hand"][self.dice.next(2)];
                let p = &self.all[who].p;
                let moved = self.dice.next(2) == 0;
                if !p.has(&from) || p.has(to) {
                    return;
                }
                fs::create_dir_all(p.repo.join("deep")).unwrap();
                p.run(
                    if moved { "mv" } else { "cp" },
                    &if moved {
                        vec![from.as_str(), to]
                    } else {
                        vec!["-r", &from, to]
                    },
                );
                self.log
                    .push(format!("{name}: {from} -> {to} by hand, moved: {moved}"));
                for args in [
                    &["add", "-A"][..],
                    &["commit", "-qm", "by hand"],
                    &["push", "-q", "origin", "HEAD:main"],
                    &["reset", "-q"],
                ] {
                    let o = self.all[who].p.command("git", args).output().unwrap();
                    self.log.push(format!(
                        "{name}: git {}: {:?} {}",
                        args.join(" "),
                        o.status.code(),
                        String::from_utf8_lossy(&o.stderr).trim()
                    ));
                }
                if !moved {
                    fs::remove_dir_all(self.all[who].p.repo.join(to)).unwrap();
                } else {
                    self.cflk(who, &["move", &from, to], false);
                    // refused, because something lies there or its name is another one: back with it
                    let still = self.places(who).into_values().any(|(p, _)| p == from);
                    let p = &self.all[who].p;
                    if still && p.has(to) && !p.has(&from) {
                        p.run("mv", &[to, &from]);
                    }
                }
            }
            // the repository around it goes on too, and by accident something locked is put into it
            _ => {
                let p = &self.all[who].p;
                let outer = p.repo.join("outer.txt");
                fs::write(&outer, format!("{}\n", self.words)).unwrap();
                let mut locked = files(&p.repo);
                locked.retain(|f| {
                    !f.components().any(|c| c.as_os_str() == ".git")
                        && words(&fs::read_to_string(f).unwrap_or_default())
                            .next()
                            .is_some()
                });
                if !locked.is_empty() {
                    let f = self.dice.of(&locked);
                    self.log.push(format!("{name}: copies {}", f.display()));
                    fs::copy(f, p.repo.join("copy.txt")).unwrap();
                }
                for args in [
                    &["add", "outer.txt"][..],
                    &["add", "-f", "copy.txt"],
                    &["commit", "-qm", "outer"],
                    &["reset", "-q", "--", "copy.txt"],
                    &["commit", "-qm", "outer"],
                    &["pull", "-q", "--rebase", "-X", "ours", "origin", "main"],
                    &["push", "-q", "origin", "HEAD:main"],
                ] {
                    let o = p.command("git", args).output().unwrap();
                    let said = String::from_utf8_lossy(&o.stderr);
                    self.log.push(format!(
                        "{name}: git {}: {:?} {}",
                        args.join(" "),
                        o.status.code(),
                        said.trim().replace('\n', "\n      ")
                    ));
                }
                let _ = fs::remove_file(p.repo.join("copy.txt"));
            }
        }
        self.check(who);
    }

    /// All words of this person are there.
    fn check(&mut self, who: usize) {
        let w = &mut self.all[who];
        let lie = lying(&w.p.repo);
        let there: BTreeSet<&str> = words(&lie).collect();
        let open: Vec<String> = w
            .wrote
            .iter()
            .filter(|t| !there.contains(t.as_str()) && !w.safe.contains(*t))
            .cloned()
            .collect();
        if open.is_empty() {
            return;
        }
        let sent = history(&w.p, true);
        let sent: BTreeSet<&str> = words(&sent).collect();
        w.safe
            .extend(open.iter().filter(|t| sent.contains(t.as_str())).cloned());
        let here = history(&w.p, false);
        let here: BTreeSet<&str> = words(&here).collect();
        for t in &open {
            assert!(
                w.safe.contains(t) || here.contains(t.as_str()),
                "{t} of {} is lost",
                w.p.name
            );
        }
    }

    /// Everybody saves and opens until nothing is left to do, without being killed.
    fn calm(&mut self) {
        for round in 0..6 {
            let mut done = true;
            for who in 0..self.all.len() {
                self.decide(who);
                let (saved, said) = self.cflk(who, &["save"], false);
                let new = said.lines().any(|l| l.ends_with(": saved"));
                let (mut opened, mut said) = self.cflk(who, &["open"], false);
                // two folders in each other: the way out is said, and works
                if let Some((_, l)) = said.split_once("which lies in it here. `cflk move ") {
                    let from = l.split(" <another").next().unwrap().to_string();
                    let to = format!("parted{round}{who}");
                    self.cflk(who, &["move", &from, &to], false);
                    (opened, said) = (false, String::new());
                }
                // carl does not see the inner folder, and may have given another one its name: then somebody has to decide
                if said.contains("is the place of another") {
                    let line = said.lines().find(|l| l.contains("is the place of another"));
                    let line = line.unwrap().trim().trim_start_matches("cflk: ");
                    let from = line.split(": ").next().unwrap().to_string();
                    let to = format!("parted{round}{who}");
                    self.cflk(who, &["move", &from, &to], false);
                    (opened, said) = (false, String::new());
                }
                let news =
                    said.contains("brought up to date") || said.contains("somebody has renamed");
                done &= saved && opened && !new && !news;
                self.check(who);
            }
            if done {
                return;
            }
            assert!(round < 5, "it never comes to rest");
        }
    }
}

/// What lies in the locked folders: number of the folder, name in it, content.
fn content(s: &Storm, who: usize) -> BTreeMap<(String, String), String> {
    let places = s.places(who);
    let mut out = BTreeMap::new();
    for (id, (place, file)) in &places {
        let at = s.all[who].p.repo.join(place);
        if *file {
            out.insert((id.clone(), String::new()), fs::read_to_string(at).unwrap());
            continue;
        }
        for f in files(&at) {
            let abs = f.strip_prefix(&s.all[who].p.repo).unwrap();
            let abs = abs.to_str().unwrap().to_string();
            let inner = places
                .values()
                .any(|(p, _)| p.len() > place.len() && abs.starts_with(&format!("{p}/")));
            if inner || abs.ends_with("/.git") {
                continue;
            }
            let name = f.strip_prefix(&at).unwrap().to_str().unwrap().to_string();
            out.insert((id.clone(), name), fs::read_to_string(f).unwrap());
        }
    }
    out
}

fn storm(seed: u64, steps: usize) {
    let w = World::new();
    let mut s = Storm {
        seed,
        dice: Dice::new(seed as usize),
        words: 0,
        log: vec![],
        all: vec![],
    };
    for name in ["anna", "ben", "carl"] {
        s.all.push(Who {
            p: w.person(name),
            wrote: BTreeSet::new(),
            safe: BTreeSet::new(),
        });
    }
    let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let a = &s.all[0].p;
        a.begin();
        a.write("law/f2.txt", "first\nsecond\n");
        a.write("law/sub/f0.txt", "third\n");
        a.write("law/inner/f3.txt", "fourth\n");
        a.write("pass.txt", "fifth\n");
        a.run("cflk", &["lock", "law/inner", "law", "pass.txt"]);
        let inner = a.id("law/inner");
        let mut keys = w.keys.lock().unwrap();
        keys.refused
            .insert(("carl".into(), format!("cflk-{inner}")));
        drop(keys);
        if seed % 2 == 0 {
            let (anna, others) = s.all.split_at_mut(1);
            others[0].p.sits_beside(&anna[0].p);
        }
        for who in &s.all {
            who.p.run("git", &["pull", "-q", "origin", "main"]);
            who.p.run("cflk", &["open"]);
        }
        for _ in 0..steps {
            s.step();
        }
        s.log.push("---- calm".into());
        s.calm();
        // a newcomer sees what all see
        let n = s.all.len();
        s.all.push(Who {
            p: w.person("dora"),
            wrote: BTreeSet::new(),
            safe: BTreeSet::new(),
        });
        let (ok, said) = s.cflk(n, &["open"], false);
        assert!(ok, "{said}");
        let right = content(&s, n);
        assert!(right.len() > 3 || steps < 10, "{right:?}");
        for who in 0..n {
            let mut has = content(&s, who);
            let mut right = right.clone();
            if s.all[who].p.name == "carl" {
                has.retain(|(id, _), _| *id != inner);
                right.retain(|(id, _), _| *id != inner);
            }
            assert_eq!(has, right, "{} has something else", s.all[who].p.name);
        }
        let sent = history(&s.all[n].p, true);
        let sent: BTreeSet<&str> = words(&sent).collect();
        for who in &s.all[..n] {
            let lie = lying(&who.p.repo);
            for t in &who.wrote {
                let kept = words(&lie).any(|l| l == t);
                assert!(sent.contains(t.as_str()) || kept, "{t} is lost");
            }
        }
        // nothing outside
        assert!(
            !holds(&w.all_the_forge_sees(), "word-"),
            "open at the forge"
        );
        for who in &s.all {
            // in what it has committed; `git add` alone leaves an object behind that goes nowhere and that git clears away
            let all = "git rev-list --objects --all | cut -d' ' -f1 | git cat-file --batch";
            let o = who.p.command("sh", &["-c", all]).output().unwrap();
            assert!(
                !holds(&o.stdout, "word-"),
                "open in {}'s repository",
                who.p.name
            );
            let seen = who.p.run("git", &["status", "--porcelain", "-uall"]);
            let seen: Vec<&str> = seen
                .lines()
                // what was put beside a file that was saved twice in one moment
                .filter(|l| !l.contains("pass.txt.") && !l.contains("outer.txt"))
                .collect();
            assert!(seen.is_empty(), "{} sees {seen:?}", who.p.name);
        }
    }));
    if done.is_err() {
        let from = s.log.len().saturating_sub(60);
        let dir = std::env::temp_dir().join(format!("cflk-storm-{seed}.log"));
        let _ = fs::write(&dir, s.log.join("\n"));
        panic!(
            "CFLK_STORM={seed} (all of it in {}):\n{}",
            dir.display(),
            s.log[from..].join("\n")
        );
    }
}

#[test]
fn nobody_loses_anything() {
    let number = |k: &str| std::env::var(k).ok().map(|v| v.parse::<u64>().unwrap());
    let steps = number("CFLK_STEPS").unwrap_or(40) as usize;
    if let Some(seed) = number("CFLK_STORM") {
        return storm(seed, steps);
    }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    let now = now.unwrap().as_micros() as u64;
    let many = number("CFLK_STORMS").unwrap_or(4);
    std::thread::scope(|t| {
        let all =
            (0..many).map(|k| t.spawn(move || storm((now + k * 7919) % 1_000_000_007, steps)));
        let all: Vec<_> = all.collect();
        let bad = all.into_iter().filter_map(|h| h.join().err()).count();
        assert_eq!(bad, 0, "storms went wrong, see above");
    });
}
