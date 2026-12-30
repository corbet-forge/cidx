//! Killed at every single step of its work: nothing is lost, nothing lies open around it, and the next command finishes it.
//!
//! Four deaths: cflk itself at the n-th call of git, that git alone (a full disk, no memory), then whoever makes the n-th change on the disk, and everybody
//! at this moment (no power). The last two need strace; where that is missing they are left out.

mod world;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::PathBuf,
};
use world::{lfs_is_here, program, script, twins, Person, World, ODD};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Death {
    Cflk,
    Git,
    One,
    All,
}

const CHANGES: &str =
    "rename,renameat2,linkat,link,symlinkat,symlink,unlink,unlinkat,rmdir,mkdir,mkdirat,fsync";

/// Runs cflk and lets something die at moment `n`. False: that moment never came, and it went to its end.
fn dies(p: &Person, how: Death, n: usize, args: &[&str]) -> bool {
    let mut c = p.command("cflk", args);
    let path = c.get_envs().find(|(k, _)| *k == "PATH").unwrap().1.unwrap();
    let path = path.to_str().unwrap().to_string();
    // one for each moment: a git that outlived cflk may still write into the last one
    let dir = p.home.join(format!("bad-{}", world::next()));
    fs::create_dir_all(&dir).unwrap();
    if let Death::One | Death::All = how {
        let cflk = std::env::split_paths(&path).map(|d| d.join("cflk"));
        let cflk = cflk.into_iter().find(|p| p.exists()).unwrap();
        // strace counts for each process and each kind of call by itself. So it only holds everybody for a moment after each change, and one that reads along
        // counts them all. A file that is made is counted too, but not held: that death comes somewhere in the middle of writing it.
        let whom = if how == Death::All { "P" } else { "$1" };
        let count = format!(
            "|awk -v P=$PPID '/O_CREAT|O_TRUNC/ || (/\\(/ && !/openat/) {{ if (++k == {n}) {{ print > \"{0}/done\"; close(\"{0}/done\"); system(\"kill -9 \" {whom}) }} }}'",
            dir.display()
        );
        let mut s = p.command(program("strace").unwrap().to_str().unwrap(), &[]);
        s.args(["-f", "--seccomp-bpf", "--kill-on-exit", "-o", &count])
            .args(["-e", &format!("trace={CHANGES},openat")])
            .args(["-e", &format!("inject={CHANGES}:delay_exit=2000")])
            .arg(cflk)
            .args(args);
        let o = s.output().unwrap();
        let came = dir.join("done").exists();
        assert!(
            came || o.status.success(),
            "{args:?} without a death: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        return came && the_forge_starts_again(p);
    }
    let git = program("git").unwrap();
    // one for each moment: a git that outlived cflk may still write into the last one
    let dir = p.home.join(format!("bad-{}", world::next()));
    fs::create_dir_all(&dir).unwrap();
    let who = if how == Death::Cflk { "$PPID" } else { "$$" };
    // two may count in the same moment, so the first one from there on
    let text = format!(
        "#!/bin/sh\necho x >> '{0}/n'\n[ $(wc -l < '{0}/n') -ge {n} ] && mkdir '{0}/done' 2>/dev/null && {{ kill -9 {who}; exit 9; }}\nexec {1} \"$@\"\n",
        dir.display(),
        git.display()
    );
    script(&dir.join("git"), &text);
    let o = c
        .env("PATH", format!("{}:{path}", dir.display()))
        .output()
        .unwrap();
    let came = dir.join("done").exists();
    assert!(
        came || o.status.success(),
        "{args:?} without a death: {}",
        String::from_utf8_lossy(&o.stderr)
    );
    came && the_forge_starts_again(p)
}

/// It is another computer, and clears away by itself what a death has left there. A twin has one of its own.
fn the_forge_starts_again(p: &Person) -> bool {
    let its_own = p.home.parent().unwrap().join("forge.git");
    let forge = Some(its_own).filter(|f| f.exists());
    for f in world::files(&forge.unwrap_or(p.world.forge())) {
        if f.extension().is_some_and(|e| e == "lock") {
            let _ = fs::remove_file(f);
        }
    }
    true
}

/// The next command. Locks of dead gits are cleared away by itself, but for the few moments in which nobody could know whose it is: then git says that somebody
/// has to do it. Or a git that outlived cflk is still at work, and then waiting helps.
fn go_on(p: &Person, args: &[&str]) -> std::process::Output {
    let mut seen = String::new();
    for _ in 0..9 {
        let o = p.command("cflk", args).output().unwrap();
        let said = String::from_utf8_lossy(&o.stderr).into_owned();
        let left = said.split(['\'', '"', ' ']).find(|w| w.ends_with(".lock"));
        let left = left.filter(|_| !o.status.success() && said.contains("File exists"));
        let Some(f) = left.map(String::from) else {
            return o;
        };
        if f == seen && p.repo.join(&f).exists() {
            LEFT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            eprintln!("a lock is left after {args:?}: {}", said.trim());
            fs::remove_file(p.repo.join(&f)).unwrap();
        }
        seen = f;
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
    panic!("{args:?}: one lock after the other");
}

static LEFT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn goes_on(p: &Person, args: &[&str], when: &str) {
    let o = go_on(p, args);
    assert!(
        o.status.success(),
        "{when}: {args:?}: {}",
        String::from_utf8_lossy(&o.stderr)
    );
}

/// The same for locks that no command has met yet: the next death shall find an ordinary day.
fn tidy_up(p: &Person) {
    for f in world::files(&p.repo.join(".git")) {
        let of_git = f
            .components()
            .any(|c| c.as_os_str() == "git" || c.as_os_str() == "store");
        if of_git && f.extension().is_some_and(|e| e == "lock") {
            fs::remove_file(f).unwrap();
        }
    }
}

/// `one(how, first, step)` goes through the moments first, first + step, … and gives how many came.
///
/// All of them take a quarter of an hour of processor time. So each run takes every sixteenth, and each time others; `CFLK_KILLS=all` takes all, which is
/// due before a release and after a change to the order of the steps.
fn every_moment(one: impl Fn(Death, usize, usize) -> usize + Sync) {
    let mut deaths = vec![Death::Cflk, Death::Git];
    if program("strace").is_some() {
        deaths.extend([Death::One, Death::All]);
    } else {
        eprintln!("strace is not installed: deaths at a change on the disk not tested");
    }
    // side by side in up to eight worlds for each kind of death: no moment depends on another one
    let (firsts, step): (Vec<usize>, usize) =
        if std::env::var("CFLK_KILLS").is_ok_and(|v| v == "all") {
            ((1..=8).collect(), 8)
        } else {
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
            let some = now.unwrap().subsec_micros() as usize % 16 + 1;
            ((0..6).map(|k| some + 16 * k).collect(), 16 * 6)
        };
    let one = &one;
    // one moment alone, to look at it: `CFLK_MOMENT="All 94"`
    if let Ok(m) = std::env::var("CFLK_MOMENT") {
        let (how, n) = m.split_once(' ').unwrap();
        let how = deaths.iter().find(|d| format!("{d:?}") == how).unwrap();
        one(*how, n.parse().unwrap(), 100_000);
        return;
    }
    std::thread::scope(|s| {
        for how in deaths {
            let all = firsts.iter().map(|&k| s.spawn(move || one(how, k, step)));
            let all: Vec<_> = all.collect();
            let came = all.into_iter().map(|t| t.join().unwrap()).sum::<usize>();
            eprintln!("{how:?}: {came} moments, from {firsts:?} on every {step}th");
            assert!(came > 0, "{how:?}: no moment came");
        }
    });
    let left = LEFT.load(std::sync::atomic::Ordering::Relaxed);
    eprintln!("{left} times a lock of git was left behind");
}

/// The repository around it sees nothing of what is locked. And nobody has written anything meanwhile, so no version was kept beside its place.
fn quiet(p: &Person, when: &str) {
    let seen = p.run("git", &["status", "--porcelain", "-uall"]);
    assert_eq!(seen, "", "{when}");
    let of = |f: &PathBuf| f.extension().map(|e| e.to_string_lossy().into_owned());
    let kept = |e: String| e.len() == 8 && e.bytes().all(|b| b.is_ascii_hexdigit());
    let mut all = world::files(&p.repo).into_iter();
    let odd = all.find(|f| !f.starts_with(p.repo.join(".git")) && of(f).is_some_and(kept));
    assert_eq!(odd, None, "{when}: somebody's work, for cflk");
}

type Files = BTreeMap<PathBuf, Vec<u8>>;

/// What lies in the folder at this moment, without what cflk has beside it.
fn lying(p: &Person, folder: &str) -> Files {
    let top = p.repo.join(folder);
    let all = world::files(&top).into_iter();
    // What cflk writes beside a file before it changes places with it. A death between the two leaves the one beside `.git` there for good, some forty bytes; the ignore list of the folder
    // names all of these, so nothing of them is ever saved.
    let ours = |f: &PathBuf| {
        f.components().any(|c| {
            let name = c.as_os_str().to_string_lossy();
            name.starts_with(".cflk-new-") || name.starts_with(".git.cflk-")
        })
    };
    let all = all.filter(|f| !ours(f) && !f.ends_with(".git"));
    all.map(|f| (f.strip_prefix(&top).unwrap().into(), fs::read(&f).unwrap()))
        .collect()
}

/// Right after a death, before anything is put right: each file is one version of it as a whole, or the note of a big file.
fn whole(at_the_death: &Files, versions: &[&Files], when: &str) {
    for (f, text) in at_the_death {
        let known = versions.iter().any(|v| v.get(f) == Some(text));
        let note = text.starts_with(b"version https://git-lfs.github.com/spec/v1\n");
        assert!(
            known || note,
            "{when}: {} is no version: {} bytes",
            f.display(),
            text.len()
        );
    }
}

fn film(seed: u8) -> Vec<u8> {
    (0..1_100_000u32)
        .map(|n| (n.wrapping_mul(2_654_435_761) >> 13) as u8 ^ seed)
        .collect()
}

/// `law` with `law/in` locked in it, a single file, and a film.
fn begin(w: &World) -> Person<'_> {
    let anna = w.person("anna");
    anna.begin();
    for n in 0..5 {
        anna.write(&format!("law/{n}/a.txt"), format!("text {n}\n"));
    }
    anna.write(&format!("law/{ODD}"), "odd\n");
    anna.write("law/in/i.txt", "inner\n");
    anna.write("own/pay.txt", "4711\n");
    if lfs_is_here() {
        anna.write("law/film.mkv", film(1));
    }
    anna.run("cflk", &["lock", "law/in", "law", "own/pay.txt"]);
    anna
}

fn all_there(p: &Person, law: &str, when: &str) {
    for n in 0..5 {
        assert_eq!(
            p.read(&format!("{law}/{n}/a.txt")),
            format!("text {n}\n"),
            "{when}"
        );
    }
    assert_eq!(p.read(&format!("{law}/in/i.txt")), "inner\n", "{when}");
    assert_eq!(p.read("own/pay.txt"), "4711\n", "{when}");
    if lfs_is_here() {
        let f = fs::read(p.repo.join(format!("{law}/film.mkv"))).unwrap();
        assert!(f == film(1), "{when}: {} bytes", f.len());
    }
    for d in [law.to_string(), format!("{law}/in")] {
        let changed = p.run("git", &["-C", &d, "status", "--porcelain"]);
        assert_eq!(changed, "", "{when}: {d}");
    }
}

#[test]
fn opening() {
    let w = World::new();
    begin(&w);
    every_moment(|how, first, step| {
        let mut came = 0;
        for n in (first..).step_by(step) {
            let when = format!("{how:?} {n}");
            // one person, and a computer for each moment
            let ben = w.person(&format!("ben{}{n}", how as usize));
            let died = dies(&ben, how, n, &["open"]);
            quiet(&ben, &when);
            let then = lying(&ben, "law");
            if died {
                came += 1;
                goes_on(&ben, &["open"], &when);
            }
            quiet(&ben, &when);
            whole(&then, &[&lying(&ben, "law")], &when);
            all_there(&ben, "law", &when);
            let said = ben.run("cflk", &["save"]);
            assert_eq!(said.matches("nothing new").count(), 3, "{when}: {said}");
            fs::remove_dir_all(&ben.home).unwrap();
            if !died {
                break;
            }
        }
        came
    });
}

/// Each death in a world of its own, here and wherever something is locked: with one more folder for each of them every command would have more to do than the one before, and the last
/// moment would never come.
#[test]
fn locking() {
    let w = World::new();
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    anna.write("law/a.txt", "tracked\n");
    anna.run("git", &["add", "law"]);
    anna.run("git", &["commit", "-qm", "open so far"]);
    let mut all = vec![
        ("a.txt", b"tracked\n".to_vec()),
        ("sub/b.txt", b"new\n".to_vec()),
        ("in/i.txt", b"inner\n".to_vec()),
    ];
    if lfs_is_here() {
        all.push(("film.mkv", film(7)));
    }
    for (name, what) in &all {
        anna.write(&format!("law/{name}"), what);
    }
    anna.run("cflk", &["lock", "law/in"]);
    every_moment(|how, first, step| {
        let mut came = 0;
        for n in (first..).step_by(step) {
            let when = format!("{how:?} {n}");
            let [anna, ben] = twins(&w, [&anna, &ben]);
            let died = dies(&anna, how, n, &["lock", "law"]);
            if died {
                came += 1;
                // it may have come to its end but for the last word
                let o = go_on(&anna, &["lock", "law"]);
                let said = String::from_utf8_lossy(&o.stderr).into_owned();
                assert!(
                    o.status.success() || said.contains("is locked already"),
                    "{when}: {said}"
                );
            }
            assert_eq!(anna.run("git", &["ls-files", "law"]), "", "{when}");
            assert_eq!(
                anna.run("git", &["ls-files", "-o", "--exclude-standard"]),
                "",
                "{when}"
            );
            anna.run("git", &["commit", "-qm", "locked"]);
            // at most the word that the inner one hangs on it now was still to be sent
            goes_on(&anna, &["save"], &when);
            let said = anna.run("cflk", &["save"]);
            assert!(said.contains("law: nothing new"), "{when}: {said}");
            tidy_up(&anna);
            // everything that belongs to it is at the forge, and nothing else
            ben.run("cflk", &["open"]);
            for p in [&anna, &ben] {
                for (name, what) in &all {
                    let is = fs::read(p.repo.join("law").join(name)).unwrap();
                    assert!(is == *what, "{when}, {}: {name}", p.name);
                }
            }
            assert_eq!(ben.run("cflk", &["status"]), anna.run("cflk", &["status"]));
            fs::remove_dir_all(anna.home.parent().unwrap()).unwrap();
            if !died {
                break;
            }
        }
        came
    });
}

#[test]
fn saving_and_joining() {
    every_moment(|how, first, step| {
        let w = World::new();
        let (anna, ben) = (begin(&w), w.person("ben"));
        for k in 0..6 {
            anna.write(
                &format!("law/case0/{k}.txt"),
                format!("case {k}, and more of it\n").repeat(9),
            );
        }
        anna.run("cflk", &["save"]);
        ben.run("cflk", &["open"]);
        let mut came = 0;
        for n in (first..).step_by(step) {
            let when = format!("{how:?} {n}");
            // both have something new, so theirs has to be joined with what is here
            // one renames a folder in there, and the other one writes in a file of it: for a moment some of these lie neither here nor there
            let law = ben.repo.join("law");
            let [old, new] = [came, came + 1].map(|k| format!("case{k}"));
            fs::rename(law.join(&old), law.join(&new)).unwrap();
            let case = anna.read(&format!("law/{old}/3.txt")) + &format!("anna {n}\n");
            anna.write(&format!("law/{old}/3.txt"), &case);
            ben.write(&format!("law/ben{n}.txt"), format!("ben {n}\n"));
            ben.write("law/in/i.txt", format!("ben {n}, inner\n"));
            ben.write(&format!("law/{ODD}"), format!("ben {n}\n"));
            if lfs_is_here() {
                ben.write("law/ben.mkv", film(n as u8));
            }
            ben.run("cflk", &["save"]);
            anna.write(&format!("law/{n}/anna.txt"), format!("anna {n}\n"));
            anna.write("own/pay.txt", format!("anna {n}, pay\n"));
            fs::remove_file(
                anna.repo
                    .join(format!("law/{}/anna.txt", n.wrapping_sub(step))),
            )
            .ok();
            let before = lying(&anna, "law");
            let died = dies(&anna, how, n, &["save", "-m", "x"]);
            quiet(&anna, &when);
            let then = lying(&anna, "law");
            if died {
                came += 1;
                // whatever was laid out only in part is said, and `open` goes on with it
                let o = go_on(&anna, &["save"]);
                if !o.status.success() {
                    let said = String::from_utf8_lossy(&o.stderr);
                    assert!(said.contains("`cflk open`"), "{when}: {said}");
                    goes_on(&anna, &["open"], &when);
                    goes_on(&anna, &["save"], &when);
                }
            }
            goes_on(&anna, &["open"], &when);
            ben.run("cflk", &["open"]);
            whole(&then, &[&before, &lying(&anna, "law")], &when);
            for p in [&anna, &ben] {
                let read = |f: &str| p.read(&f.replace('N', &n.to_string()));
                assert_eq!(
                    read("law/benN.txt"),
                    format!("ben {n}\n"),
                    "{when} {}",
                    p.name
                );
                assert_eq!(
                    read("law/N/anna.txt"),
                    format!("anna {n}\n"),
                    "{when} {}",
                    p.name
                );
                assert_eq!(
                    read("law/in/i.txt"),
                    format!("ben {n}, inner\n"),
                    "{when} {}",
                    p.name
                );
                assert_eq!(
                    read("own/pay.txt"),
                    format!("anna {n}, pay\n"),
                    "{when} {}",
                    p.name
                );
                assert_eq!(read("law/3/a.txt"), "text 3\n", "{when} {}", p.name);
                assert!(!p.has(&format!("law/{old}")), "{when} {}", p.name);
                for k in 0..6 {
                    let right = format!("case {k}, and more of it\n").repeat(9);
                    let right = if k == 3 { case.clone() } else { right };
                    assert_eq!(
                        read(&format!("law/{new}/{k}.txt")),
                        right,
                        "{when} {}",
                        p.name
                    );
                }
                if lfs_is_here() {
                    let f = fs::read(p.repo.join("law/ben.mkv")).unwrap();
                    assert!(f == film(n as u8), "{when} {}: {} bytes", p.name, f.len());
                }
                if n > step {
                    assert!(
                        !p.has(&format!("law/{}/anna.txt", n - step)),
                        "{when} {}",
                        p.name
                    );
                }
                quiet(p, &when);
            }
            tidy_up(&anna);
            if !died {
                break;
            }
        }
        came
    });
}

#[test]
fn renaming() {
    every_moment(|how, first, step| {
        let w = World::new();
        let (anna, ben) = (begin(&w), w.person("ben"));
        ben.run("cflk", &["open"]);
        let (mut at, mut came) = ("law".to_string(), 0);
        for n in (first..).step_by(step) {
            let (when, to) = (format!("{how:?} {n}"), format!("new{n}/law"));
            let died = dies(&anna, how, n, &["move", &at, &to]);
            quiet(&anna, &when);
            goes_on(&anna, &["open"], &when);
            let both = [&at, &to].map(|p| anna.has(&format!("{p}/0/a.txt")));
            assert!(both[0] != both[1], "{when}: {both:?}");
            if both[1] {
                at = to;
            }
            all_there(&anna, &at, &when);
            quiet(&anna, &when);
            // and for everybody else, with the next save at the latest
            goes_on(&anna, &["save"], &when);
            let killed = dies(&ben, how, n, &["open"]);
            quiet(&ben, &when);
            goes_on(&ben, &["open"], &when);
            all_there(&ben, &at, &when);
            quiet(&ben, &when);
            tidy_up(&anna);
            tidy_up(&ben);
            came += usize::from(died);
            if !died && !killed {
                break;
            }
        }
        came
    });
}

/// Two working copies of one repository. In the further one git has to keep its hands off (`git worktree remove`) before anything there is hidden from it.
#[test]
fn in_a_further_working_copy() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    every_moment(|how, first, step| {
        let mut came = 0;
        for n in (first..).step_by(step) {
            let when = format!("{how:?} {n}");
            let [anna] = twins(&w, [&anna]);
            let repo = anna.home.join("second");
            anna.run("git", &["worktree", "add", "-q", repo.to_str().unwrap()]);
            let there = Person {
                world: &w,
                name: anna.name.clone(),
                home: anna.home.clone(),
                repo,
                more: anna.more.clone(),
            };
            let told = anna.repo.join(".git/worktrees/second/locked");
            let list = anna.repo.join(".git/info/exclude");
            let kept = |f: &str| {
                let hidden = fs::read_to_string(&list).unwrap();
                let hidden = hidden.lines().any(|l| l == format!("/{f}"));
                assert!(!hidden || told.exists(), "{when}: {f} is hidden, not kept");
            };
            let lift = || {
                if told.exists() {
                    anna.run("git", &["worktree", "unlock", "../second"]);
                }
            };
            // locked in the further one, then opened in the first one; and the other way round
            let mut died = false;
            for (f, p, q) in [("one", &there, &anna), ("two", &anna, &there)] {
                p.write(&format!("{f}/a.txt"), format!("text {n}\n"));
                p.write(&format!("{f}/in/i.txt"), "inner\n");
                p.run("cflk", &["lock", &format!("{f}/in")]);
                lift();
                let first = dies(p, how, n, &["lock", f]);
                if p.repo == there.repo {
                    kept(f);
                }
                if first {
                    let o = go_on(p, &["lock", f]);
                    let said = String::from_utf8_lossy(&o.stderr).into_owned();
                    assert!(
                        o.status.success() || said.contains("is locked already"),
                        "{when}: {said}"
                    );
                }
                goes_on(p, &["save"], &when);
                assert!(told.exists() || p.repo != there.repo, "{when}");
                tidy_up(p);
                lift();
                let second = dies(q, how, n, &["open"]);
                if q.repo == there.repo && q.repo.join(f).exists() {
                    kept(f);
                }
                goes_on(q, &["open"], &when);
                tidy_up(q);
                for one in [p, q] {
                    assert_eq!(
                        one.read(&format!("{f}/a.txt")),
                        format!("text {n}\n"),
                        "{when}"
                    );
                    assert_eq!(one.read(&format!("{f}/in/i.txt")), "inner\n", "{when}");
                    quiet(one, &when);
                }
                assert!(told.exists() || q.repo != there.repo, "{when}");
                died |= first || second;
            }
            came += usize::from(died);
            fs::remove_dir_all(anna.home.parent().unwrap()).unwrap();
            if !died {
                break;
            }
        }
        came
    });
}

/// An ordinary folder again: for whoever unlocks it, and then for somebody else.
#[test]
fn unlocking() {
    let w = World::new();
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    for (name, text) in [
        ("a.txt", "old\n"),
        ("sub/b.txt", "deep\n"),
        ("in/i.txt", "inner\n"),
    ] {
        anna.write(&format!("law/{name}"), text);
    }
    if lfs_is_here() {
        anna.write("law/film.mkv", film(7));
    }
    anna.run("cflk", &["lock", "law/in", "law"]);
    ben.run("cflk", &["open"]);
    anna.write("law/a.txt", "newer\n");
    let right = |p: &Person, when: &str| {
        assert_eq!(p.read("law/a.txt"), "newer\n", "{when}");
        assert_eq!(p.read("law/sub/b.txt"), "deep\n", "{when}");
        assert_eq!(p.read("law/in/i.txt"), "inner\n", "{when}");
        if lfs_is_here() {
            let there = fs::read(p.repo.join("law/film.mkv")).unwrap();
            assert!(there == film(7), "{when}: {} bytes", there.len());
        }
    };
    every_moment(|how, first, step| {
        let mut came = 0;
        for n in (first..).step_by(step) {
            let when = format!("{how:?} {n}");
            let [anna, ben] = twins(&w, [&anna, &ben]);
            let its_own = anna.home.parent().unwrap().to_path_buf();
            let died = dies(&anna, how, n, &["unlock", "law"]);
            right(&anna, &when);
            if died {
                came += 1;
                // it may have come to its end but for the last word
                let o = go_on(&anna, &["unlock", "law"]);
                let said = String::from_utf8_lossy(&o.stderr).into_owned();
                assert!(
                    o.status.success() || said.contains("is not locked, or not open here"),
                    "{when}: {said}"
                );
                right(&anna, &when);
            }
            // all of it goes into the repository around it, and nothing of the one that stays locked
            let noted = anna.run("git", &["status", "--porcelain", "-uall"]);
            let has = |name: &str| noted.contains(&format!("A  law/{name}\n"));
            assert!(has("a.txt") && has("sub/b.txt"), "{when}: {noted}");
            assert!(!lfs_is_here() || has("film.mkv"), "{when}: {noted}");
            assert!(
                !noted.contains("??") && !noted.contains("/in/"),
                "{when}: {noted}"
            );
            tidy_up(&anna);
            anna.run("git", &["commit", "-qm", "open again"]);
            anna.run("git", &["push", "-q", "origin", "HEAD"]);

            let killed = dies(&ben, how, n, &["open"]);
            goes_on(&ben, &["open"], &when);
            tidy_up(&ben);
            // the one git that cflk starts out there, `git fetch`; for that git itself says what to do
            for f in world::files(&ben.repo.join(".git/refs/remotes")) {
                if f.extension().is_some_and(|e| e == "lock") {
                    fs::remove_file(f).unwrap();
                }
            }
            ben.run("git", &["pull", "-q"]);
            right(&ben, &format!("{when}, ben"));
            for p in [&anna, &ben] {
                quiet(p, &when);
                goes_on(p, &["save"], &when);
                let status = p.run("cflk", &["status"]);
                assert!(
                    status.lines().all(|l| l.ends_with("saved")),
                    "{when}: {status}"
                );
            }
            fs::remove_dir_all(its_own).unwrap();
            if !died && !killed {
                break;
            }
        }
        came
    });
}

/// The branches of the repository go over to another history (`cflk lock --older`). Whatever dies, each of them stands on the old one or on the new one, and the same
/// command brings all of it to the same end.
#[test]
fn older_versions() {
    let w = World::new();
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    let git = |args: &[&str]| anna.run("git", args);
    for n in 0..4 {
        anna.write("a.txt", format!("open {n}\n"));
        anna.write(&format!("law/{n}/a.txt"), format!("text {n}\n"));
        anna.write("law/same.txt", format!("again {n}\n"));
        git(&["add", "-A"]);
        git(&["commit", "-qm", &format!("version {n}")]);
        git(&["branch", &format!("b{n}")]);
        git(&["tag", "-a", "-m", "a tag", &format!("t{n}")]);
    }
    let all = ["main", "b0", "b1", "b2", "t0", "t1", "HEAD:refs/heads/far"];
    git(&[&["push", "-q", "origin"], &all[..]].concat());
    let args = ["lock", "--older", "law", "--yes"];
    // from the same old commits come the same new ones, so there is only one right end
    let end = |p: &Person| {
        let refs = p.run("git", &["for-each-ref"]);
        let refs = refs
            .lines()
            .filter(|l| !l.contains("refs/remotes/origin/cflk/"));
        let mut refs: Vec<String> = refs.map(String::from).collect();
        let id = p.id("law");
        refs.iter_mut().for_each(|l| *l = l.replace(&id, "ID"));
        let older = ["git", "law", "log", "--format=%H %s", "--grep=^version"];
        (refs, p.run("cflk", &older), lying(p, "law"))
    };
    let [right, _] = twins(&w, [&anna, &ben]);
    right.run("cflk", &args);
    let right = end(&right);
    assert!(right.0.len() > 20 && right.1.lines().count() == 4);
    every_moment(|how, first, step| {
        let mut came = 0;
        for n in (first..).step_by(step) {
            let when = format!("{how:?} {n}");
            let [p, _] = twins(&w, [&anna, &ben]);
            let its_own = p.home.parent().unwrap();
            let died = dies(&p, how, n, &args);
            if died {
                came += 1;
                goes_on(&p, &args, &when);
            }
            let is = end(&p);
            assert!(is.0 == right.0, "{when}: {:#?}, not {:#?}", is.0, right.0);
            assert!(is.1 == right.1 && is.2 == right.2, "{when}: {is:?}");
            quiet(&p, &when);
            fs::remove_dir_all(its_own).unwrap();
            if !died {
                break;
            }
        }
        came
    });
}

/// Without power everything goes that is not on the disk yet, and of a file it may be the content that goes and the name that stays: then it lies there empty,
/// and looks like somebody's change. So whatever cflk writes is flushed before it gets into its place, and before anything speaks of it: the journal of the new
/// files, a branch of its commit, the memo of the branches and of what lies in its place. That cannot be tried here; but strace tells the order.
#[test]
fn nothing_gets_into_its_place_before_it_is_on_the_disk() {
    let Some(strace) = program("strace") else {
        return eprintln!("strace is not installed: the order of writing and flushing not tested");
    };
    let w = World::new();
    let (anna, ben) = (begin(&w), w.person("ben"));
    let watched = |p: &Person, args: &[&str]| {
        let order = p.home.join("order");
        let path = p.command("cflk", args);
        let path = path.get_envs().find(|(k, _)| *k == "PATH").unwrap().1;
        let cflk = std::env::split_paths(path.unwrap()).map(|d| d.join("cflk"));
        let cflk = cflk.into_iter().find(|p| p.exists()).unwrap();
        let mut s = p.command(strace.to_str().unwrap(), &["-f", "-y", "-o"]);
        let calls = "trace=openat,rename,renameat,renameat2,unlink,syncfs,fsync,fdatasync";
        s.arg(&order).args(["-e", calls]).arg(cflk).args(args);
        let o = s.output().unwrap();
        let said = String::from_utf8_lossy(&o.stderr);
        assert!(o.status.success(), "{args:?}: {said}");
        let beside = |n: &str| n.contains("/.cflk-new-") || n.starts_with(".cflk-new-");
        // of the locked folders; what lies in `store` is only a copy
        let objects = |n: &str| n.contains("/git/objects/");
        let refs = |n: &str| n.contains("/git/refs/") || n.ends_with("/git/HEAD.lock");
        type Kind<'a> = &'a dyn Fn(&str) -> bool;
        let kinds: [Kind; 3] = [&beside, &objects, &refs];
        let mut written: BTreeSet<String> = BTreeSet::new();
        // what got a new name in the open folders, and git's list; and whether a journal was there, by which a death would be noticed
        let (mut placed, mut journal) = (BTreeMap::new(), false);
        // files in their place; journals, branches and memos written
        let mut came = [0; 4];
        for l in fs::read_to_string(order).unwrap().lines() {
            let names: Vec<&str> = l.split('"').skip(1).step_by(2).collect();
            if l.contains("syncfs(") {
                written.clear();
                placed.clear();
            } else if l.contains(" fsync(") || l.contains(" fdatasync(") {
                // "fsync(5</way/of/the/file>)"; of a folder it is about the names in it
                let at = l.split_once('<').and_then(|(_, r)| r.rsplit_once('>'));
                let at = at.unwrap().0;
                written.remove(at);
                placed.retain(|n: &String, _| n.rsplit_once('/').unwrap().0 != at);
            } else if l.contains(" = -1 ") {
                // nothing was made: the folder for it was not there yet, and git tries again
            } else if l.contains(" unlink(") {
                journal &= !names[0].ends_with("/journal.json");
            } else if l.contains("O_CREAT") {
                let name = names.first().filter(|n| kinds.iter().any(|k| k(n)));
                written.extend(name.map(|n| n.to_string()));
            } else if let &[from, to] = &names[..] {
                journal |= to.ends_with("/journal.json");
                let list = journal && to.ends_with("/git/index");
                if list || !beside(to) && !to.contains("/.git/") {
                    placed.insert(to.to_string(), journal);
                }
                // The memo says that all of it lies there, and with the branch a join is over.
                let branch = journal && to.contains("/git/refs/heads/");
                if branch || to.ends_with("/memo.json") {
                    let open = placed.iter().find(|(_, with)| **with == branch);
                    assert_eq!(open, None, "{args:?}: not on the disk: {l}");
                }
                let (what, first): (usize, &[Kind]) = match to {
                    _ if beside(from) && !beside(to) => (0, &kinds[..1]),
                    _ if to.ends_with("/journal.json") => (1, &kinds[..1]),
                    _ if to.contains("/git/refs/heads/") => (2, &kinds[1..2]),
                    // a content that no branch names yet may still be missing after a power cut: it is made again
                    _ if to.ends_with("/memo.json") => (3, &kinds[2..]),
                    _ => continue,
                };
                let open = written.iter().find(|n| first.iter().any(|k| k(n)));
                assert_eq!(open, None, "{args:?}: not on the disk, and then: {l}");
                came[what] += 1;
            }
        }
        came
    };
    let films = usize::from(lfs_is_here());
    let [files, journals, branches, memos] = watched(&ben, &["open"]);
    assert_eq!(files, 5 + 1 + 1 + 2 * films + films);
    assert!(journals == films && branches == 3 && memos > 6);
    for p in [&anna, &ben] {
        p.write(&format!("law/{}.txt", p.name), "new\n");
    }
    anna.write("law/1/a.txt", "changed\n");
    if lfs_is_here() {
        anna.write("law/film.mkv", film(2));
    }
    let [files, journals, branches, memos] = watched(&anna, &["save"]);
    assert!(files + journals == 0 && branches == 1 && memos > 0);
    // its own note first and then the film; and the branch goes on twice: by what is saved, and by both sides
    let [files, journals, branches, memos] = watched(&ben, &["save"]);
    assert_eq!(files, 2 + 2 * films);
    assert!(journals == 1 + films && branches == 2 && memos > 0);
    let [files, journals, branches, _] = watched(&anna, &["open"]);
    assert_eq!([files, journals, branches], [1, 1, 1]);
    let [.., memos] = watched(&anna, &["move", "law", "papers"]);
    assert!(memos > 0 && anna.has("papers/in/i.txt"));
}
