//! Joining what somebody else has saved with what is saved here: it leaves what git itself would leave, and nothing that anybody has written is lost.

mod world;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    os::{
        fd::AsRawFd,
        unix::fs::{MetadataExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed},
};
use world::{bad_git, dies_at, lfs_is_here, speaks, twins, with_bad_git, Person, World, ODD};

/// What lies in a folder: links and programs too, without the pointer. Of a film only its sum.
fn all_in(top: &Path) -> BTreeMap<PathBuf, String> {
    let mut out = BTreeMap::new();
    let mut folders = vec![top.to_path_buf()];
    while let Some(d) = folders.pop() {
        for e in fs::read_dir(d).unwrap().map(|e| e.unwrap().path()) {
            let what = fs::symlink_metadata(&e).unwrap();
            let name = e.strip_prefix(top).unwrap().to_path_buf();
            if what.is_dir() {
                folders.push(e);
            } else if name != Path::new(".git") {
                let text = if what.is_symlink() {
                    format!("-> {}", fs::read_link(&e).unwrap().display())
                } else {
                    let program = what.permissions().mode() & 0o100 != 0;
                    let text = fs::read(&e).unwrap();
                    let text = if text.len() > 100_000 {
                        let sum = |all: u64, b: &u8| all.wrapping_mul(31) + u64::from(*b);
                        format!("{} bytes, {}", text.len(), text.iter().fold(0, sum))
                    } else {
                        String::from_utf8_lossy(&text).into_owned()
                    };
                    format!("{}{text}", if program { "program: " } else { "" })
                };
                out.insert(name, text);
            }
        }
    }
    out
}

/// Commits in the folder and gets what the forge has, without joining it.
fn commit_and_fetch(p: &Person, own: bool) {
    if own {
        p.run("git", &["-C", "law", "add", "-A"]);
        p.run("git", &["-C", "law", "commit", "-qm", "own"]);
    }
    p.run("git", &["-C", "law", "fetch", "-q"]);
}

fn link(p: &Person, name: &str, to: &str) {
    let at = p.repo.join(name);
    let _ = fs::remove_file(&at);
    std::os::unix::fs::symlink(to, at).unwrap();
}

fn remove(p: &Person, name: &str) {
    let at = p.repo.join(name);
    if at.is_dir() {
        fs::remove_dir_all(at).unwrap();
    } else {
        fs::remove_file(at).unwrap();
    }
}

fn numbers(change: &[(usize, &str)]) -> String {
    let line = |n| change.iter().find(|(k, _)| *k == n).map(|(_, t)| *t);
    let all = (1..60).map(|n| line(n).map_or(format!("{n}\n"), |t| format!("{t}\n")));
    all.collect()
}

/// The same files, the same list and the same history as after `git merge`, whatever has become of a file: with nothing of our own, with changes on both sides
/// that go together, and with some that do not.
#[test]
fn it_leaves_what_git_would_leave() {
    for (case, own_way) in [
        ("only theirs", false),
        ("both", false),
        ("to decide", false),
        ("to decide", true),
    ] {
        let w = World::new();
        let (anna, ben) = (w.person("anna"), w.person("ben"));
        if own_way {
            // what somebody has set for all his repositories counts here too
            for (key, value) in [
                ("merge.directoryRenames", "true"),
                ("merge.conflictStyle", "zdiff3"),
                ("diff.algorithm", "patience"),
            ] {
                anna.run("git", &["config", "--global", key, value]);
            }
        }
        anna.begin();
        anna.write("law/long.txt", numbers(&[]));
        anna.write("law/one", "a file\n");
        anna.write("law/two/x/y.txt", "in a folder\n");
        anna.write("law/link", "a file\n");
        link(&anna, "law/plain", "long.txt");
        for n in [
            "program", "gone", "kept", "fought", "dir/a", "dir/b", "dir/c",
        ] {
            anna.write(&format!("law/{n}"), format!("{n}\n"));
        }
        anna.write("law/line\nend \u{fc}", "odd\n");
        anna.run("cflk", &["lock", "law"]);
        ben.run("cflk", &["open"]);

        ben.write("law/long.txt", numbers(&[(5, "ben"), (30, "both, ben")]));
        remove(&ben, "law/one");
        ben.write("law/one/x/y.txt", "in a folder now\n");
        remove(&ben, "law/two");
        ben.write("law/two", "a file now\n");
        link(&ben, "law/link", "long.txt");
        remove(&ben, "law/plain");
        ben.write("law/plain", "a file now\n");
        let program = ben.repo.join("law/program");
        fs::set_permissions(program, fs::Permissions::from_mode(0o755)).unwrap();
        remove(&ben, "law/gone");
        remove(&ben, "law/kept");
        ben.write("law/fought", "ben's\n");
        ben.write("law/new.txt", "ben's\n");
        ben.write("law/line\nend \u{fc}", "odd, ben\n");
        ben.write("law/dir/d", "new in there\n");
        ben.run("cflk", &["save"]);

        if case != "only theirs" {
            anna.write("law/long.txt", numbers(&[(50, "anna")]));
            anna.write("law/own.txt", "anna's\n");
        }
        if case == "to decide" {
            anna.write("law/long.txt", numbers(&[(30, "both, anna"), (50, "anna")]));
            anna.write("law/kept", "changed by anna, and gone for ben\n");
            remove(&anna, "law/fought");
            anna.write("law/new.txt", "anna's\n");
            let law = anna.repo.join("law");
            fs::rename(law.join("dir"), law.join("other")).unwrap();
        }
        commit_and_fetch(&anna, case != "only theirs");
        // git's own way, in a copy of everything
        let copy = anna.home.join("copy");
        let (from, to) = (anna.repo.to_str().unwrap(), copy.to_str().unwrap());
        anna.run("cp", &["-a", from, to]);
        let there = copy.join("law").display().to_string();
        let up = "refs/remotes/origin/main";
        let merge = ["-C", &there, "merge", "-q", "--no-edit", up];
        let merged = anna.command("git", &merge).output().unwrap();
        assert_eq!(merged.status.success(), case != "to decide", "{case}");
        // a new file in a folder that was renamed here goes along: by default git asks about it, and with that setting it does not
        let asked = anna.run("git", &["-C", &there, "ls-files", "--unmerged"]);
        let asked = asked.contains("other/d");
        assert_eq!(asked, case == "to decide" && !own_way, "{case}");

        if case == "to decide" {
            let said = anna.fails("cflk", &["save"]);
            assert!(said.contains("both sides changed"), "{said}");
        } else {
            anna.run("cflk", &[if case == "both" { "save" } else { "open" }]);
        }
        assert_eq!(all_in(&anna.repo.join("law")), all_in(&copy.join("law")));
        for ask in [
            &["status", "--porcelain=v2", "-z"][..],
            &["ls-files", "--stage", "-z"],
            &["log", "--format=%T"],
            &["rev-parse", "HEAD~0^{tree}"],
        ] {
            let of = |at: &str| anna.run("git", &[&["-C", at][..], ask].concat());
            assert_eq!(of("law"), of(&there), "{case}: {ask:?}");
        }
        let parents = |at: &str| {
            let all = anna.run("git", &["-C", at, "log", "-1", "--format=%P"]);
            all.split(' ').count()
        };
        assert_eq!(parents("law"), if case == "both" { 2 } else { 1 }, "{case}");
        assert!(!anna.has(&format!("law/.cflk-new-{}", anna.id("law"))));
        if case == "to decide" {
            // git's own way out of it
            anna.run("git", &["-C", "law", "merge", "--abort"]);
            assert_eq!(anna.run("git", &["-C", "law", "status", "--short"]), "");
            assert_eq!(anna.read("law/new.txt"), "anna's\n");
            assert!(anna.fails("cflk", &["save"]).contains("both sides changed"));
            anna.write("law/new.txt", "both\n");
            anna.run("cflk", &["git", "law", "add", "-A"]);
            anna.run("cflk", &["save"]);
            ben.run("cflk", &["open"]);
            assert_eq!(
                all_in(&ben.repo.join("law")),
                all_in(&anna.repo.join("law"))
            );
        }
    }
}

/// Something that somebody does after a death, before the next command.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Then {
    Nothing,
    /// Writes in every file, or in one of them.
    WritesInAll,
    WritesInOne,
    /// A program that had the old ones open writes in them, wherever they lie by now.
    WritesTooLate,
    DeletesOne,
    DeletesFiles,
    DeletesFolder,
    /// Gives it another name by hand, with everything that still lies aside in it.
    MovesFolder,
    CommitsByHand,
}
use Then::*;
const THEN: [Then; 9] = [
    Nothing,
    WritesInAll,
    WritesInOne,
    WritesTooLate,
    DeletesOne,
    DeletesFiles,
    DeletesFolder,
    MovesFolder,
    CommitsByHand,
];

/// Two sides of a folder, and Anna is about to join them. Ben has made a file where a folder was and the other way round, has given a folder another name, has
/// changed a rule for line ends and a film, and more. `own`: Anna has something too, also in the folder with the other name. `decide`: and in the same line.
fn two_sides(w: &World, own: bool, decide: bool) -> [Person<'_>; 2] {
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    for n in ["less.txt", "own.txt", "rest.txt", "link", "both", ODD] {
        anna.write(&format!("law/{n}"), format!("{n}\n"));
    }
    anna.write("law/one", "a file\n");
    anna.write("law/two/x/y.txt", "in a folder\n");
    anna.write("law/long.txt", numbers(&[]));
    anna.write("law/.gitattributes", "*.csv text eol=crlf\n");
    anna.write("law/a.csv", "1\r\n");
    for n in ["a.txt", "b.txt"] {
        anna.write(&format!("law/dir/{n}"), numbers(&[(9, n)]));
    }
    if lfs_is_here() {
        anna.write("law/a.mkv", film(1));
    }
    anna.run("cflk", &["lock", "law"]);
    ben.run("cflk", &["open"]);

    let law = ben.repo.join("law");
    for n in ["one", "two", "less.txt"] {
        remove(&ben, &format!("law/{n}"));
    }
    ben.write("law/one/x/y.txt", "in a folder now\n");
    ben.write("law/two", "a file now\n");
    link(&ben, "law/link", "rest.txt");
    ben.write("law/new.txt", "new\n");
    ben.write(&format!("law/{ODD}"), "ben's\n");
    ben.write("law/long.txt", numbers(&[(5, "ben")]));
    fs::rename(law.join("dir"), law.join("renamed")).unwrap();
    let rules = ben.read("law/.gitattributes") + "both text eol=crlf\n";
    ben.write("law/.gitattributes", rules);
    ben.write("law/a.csv", "2\r\n");
    ben.write("law/both", "both\r\nand more\r\n");
    if lfs_is_here() {
        ben.write("law/a.mkv", film(2));
    }
    ben.run("cflk", &["save"]);
    if own {
        anna.write("law/own.txt", "anna's\n");
        anna.write("law/dir/b.txt", numbers(&[(9, "b.txt"), (30, "anna")]));
        let hers = if decide { (5, "anna") } else { (50, "anna") };
        anna.write("law/long.txt", numbers(&[hers]));
    }
    [anna, ben]
}

/// What is not the same in these two, for a message.
fn differ(a: &BTreeMap<PathBuf, String>, b: &BTreeMap<PathBuf, String>) -> Vec<String> {
    let names: BTreeSet<&PathBuf> = a.keys().chain(b.keys()).collect();
    let short = |t: Option<&String>| t.map(|t| t.chars().take(200).collect::<String>());
    let names = names.into_iter().filter(|n| a.get(*n) != b.get(*n));
    let all = names.map(|n| {
        format!(
            "{}: {:?} | {:?}",
            n.display(),
            short(a.get(n)),
            short(b.get(n))
        )
    });
    all.collect()
}

/// Saves, and decides whatever has to be decided for both sides at once.
fn save(p: &Person, when: &str) {
    for _ in 0..3 {
        let o = p.command("cflk", &["save"]).output().unwrap();
        if o.status.success() {
            return;
        }
        let said = String::from_utf8_lossy(&o.stderr);
        if said.contains("nothing of law lies here any more") || said.contains("`cflk open`") {
            p.run("cflk", &["open"]);
            continue;
        }
        assert!(said.contains("both sides changed"), "{when}: {said}");
        for (n, text) in all_in(&p.repo.join("law")) {
            if text.contains("<<<<<<<") {
                let marks = ["<<<<<<<", "=======", ">>>>>>>"];
                let text = text.split_inclusive('\n');
                let text = text.filter(|l| !marks.iter().any(|m| l.starts_with(m)));
                let text: String = text.collect();
                fs::write(p.repo.join("law").join(n), text).unwrap();
            }
        }
        p.run("cflk", &["git", "law", "add", "-A"]);
    }
    panic!("{when}: it cannot be saved");
}

/// It dies at every single moment in which files change their place, on ordinary disks and on simple ones, and then somebody does something. The next command puts
/// everything right: nothing that was written is lost, and nothing is saved that nobody has written.
#[test]
fn a_death_at_every_moment() {
    let cases = [(false, false), (true, false), (true, true)];
    // All of it takes some minutes, so like the kills (kills.rs) only a part each time. Or one alone, to look at it: `CFLK_MOMENT='simple disk false: (26,
    // DeletesFiles, "open"'`
    let only = std::env::var("CFLK_MOMENT").ok();
    let all = std::env::var("CFLK_KILLS").is_ok_and(|v| v == "all");
    let every = if all || only.is_some() { 1 } else { 23 };
    let only = &only;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    let some = now.unwrap().subsec_micros() as usize;
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    std::thread::scope(|s| {
        for (case, simple) in cases.iter().flat_map(|c| [(c, false), (c, true)]) {
            s.spawn(move || {
                let w = World::new();
                let [mut anna, ben] = two_sides(&w, case.0, case.1);
                if simple {
                    anna.more.push(("CFLK_SIMPLE_DISK".into(), "1".into()));
                }
                let from = anna.run("git", &["-C", "law", "rev-parse", "HEAD"]);
                // how it is when nothing dies
                let [a, b] = twins(&w, [&anna, &ben]);
                save(&a, "no death");
                a.run("cflk", &["open"]);
                b.run("cflk", &["open"]);
                let [hers, right] = [&a, &b].map(|p| all_in(&p.repo.join("law")));
                assert!(hers == right, "{case:?}: {:#?}", differ(&hers, &right));
                assert_eq!(right[Path::new("a.csv")], "2\r\n");
                let (next, over) = (AtomicUsize::new(some % every), AtomicBool::new(false));
                let (anna, ben, w) = (&anna, &ben, &w);
                std::thread::scope(|s| {
                    for _ in 0..(cores / 6).max(1) {
                        s.spawn(|| loop {
                            let k = next.fetch_add(every, Relaxed);
                            let (n, k) = (k / (2 * THEN.len()) + 1, k % (2 * THEN.len()));
                            let command = if k % 2 == 0 { "open" } else { "save" };
                            let what = (n, THEN[k / 2], command, some + k + n);
                            let when = format!("{case:?}, simple disk {simple}: {what:?}");
                            if only.as_ref().is_some_and(|o| n < 200 && !when.contains(o)) {
                                continue;
                            }
                            if over.load(Relaxed)
                                || !dies_and_goes_on(w, [anna, ben], what, &from, &right, &when)
                            {
                                over.store(true, Relaxed);
                                return;
                            }
                        });
                    }
                });
                let moments = next.load(Relaxed) / (2 * THEN.len());
                eprintln!("{case:?}, simple disk {simple}: about {moments} moments");
            });
        }
    });
}

fn dies_and_goes_on(
    w: &World,
    people: [&Person; 2],
    (n, then, command, some): (usize, Then, &str, usize),
    from: &str,
    right: &BTreeMap<PathBuf, String>,
    when: &str,
) -> bool {
    let [anna, ben] = twins(w, people);
    let law = anna.repo.join("law");
    let before = all_in(&law);
    let numbers = files_and_numbers(&law).into_iter();
    let numbers = numbers.map(|(at, n)| (n, at.strip_prefix(&law).unwrap().to_path_buf()));
    let numbers: BTreeMap<u64, PathBuf> = numbers.collect();
    // only `open` takes in what others have saved when she has nothing of her own
    let first = if right[Path::new("own.txt")] == "own.txt\n" {
        "open"
    } else {
        "save"
    };
    if !dies_at(&anna, n, &[first]) {
        return false;
    }
    let mut lying = all_in(&law);
    let aside = law.join(format!(".cflk-new-{}", number_of(&law)));
    lying.retain(|n, _| !law.join(n).starts_with(&aside));
    for (n, text) in &lying {
        let whole = [&before, right].iter().any(|v| v.get(n) == Some(text));
        let known =
            whole || text.starts_with("version https://git-lfs") || text.contains("<<<<<<<");
        assert!(known, "{when}: {} is no version", n.display());
    }
    // what she does then
    let mut wrote = Vec::new();
    let mut touched = BTreeSet::new();
    let texts: Vec<&PathBuf> = lying
        .iter()
        .filter(|(n, t)| {
            !t.starts_with("->") && !n.starts_with(".gitattributes") && !n.ends_with("a.mkv")
        })
        .map(|(n, _)| n)
        .collect();
    let one = texts[some % texts.len()];
    let write = |at: &Path, text: &str| {
        let mut all = fs::read(at).unwrap();
        let end = if all.ends_with(b"\r\n") { "\r\n" } else { "\n" };
        all.extend(format!("{text}{end}").bytes());
        // half of all programs write in the file, and the others put a new one in its place
        if some % 2 == 0 {
            fs::write(at, all).unwrap();
        } else {
            fs::write(at.with_extension("part"), all).unwrap();
            fs::rename(at.with_extension("part"), at).unwrap();
        }
    };
    match then {
        Nothing => {}
        WritesInAll | WritesInOne => {
            for n in texts.iter().filter(|n| then == WritesInAll || **n == one) {
                let text = format!("later, in {}", n.display());
                write(&law.join(n), &text);
                wrote.push(text);
                touched.insert((*n).clone());
            }
        }
        WritesTooLate => {
            for (at, _) in files_and_numbers(&law)
                .iter()
                .filter(|(p, number)| p.starts_with(&aside) && numbers.contains_key(number))
            {
                let n = &numbers[&fs::symlink_metadata(at).unwrap().ino()];
                if n.ends_with(".gitattributes") || n.ends_with("a.mkv") {
                    continue;
                }
                let text = format!("too late, in {}\n", n.display());
                let f = fs::File::options().append(true).open(at);
                std::io::Write::write_all(&mut f.unwrap(), text.as_bytes()).unwrap();
                wrote.push(text);
                touched.insert(n.clone());
            }
        }
        DeletesOne => {
            fs::remove_file(law.join(one)).unwrap();
            touched.insert(one.clone());
        }
        DeletesFiles => {
            for n in lying.keys() {
                fs::remove_file(law.join(n)).unwrap();
            }
        }
        DeletesFolder => fs::remove_dir_all(&law).unwrap(),
        MovesFolder => {
            fs::rename(&law, anna.repo.join("court")).unwrap();
            let said = anna.fails("cflk", &[command]);
            assert!(said.contains("`cflk move law court`"), "{when}: {said}");
            assert!(!law.exists(), "{when}");
            anna.run("cflk", &["move", "law", "court"]);
            // back again, for everything that is looked at below
            anna.run("cflk", &["move", "court", "law"]);
        }
        // with marks in a file it would be her decision
        CommitsByHand if lying.values().any(|t| t.contains("<<<<<<<")) => {}
        CommitsByHand => {
            let git = |args: &[&str]| {
                anna.command("git", &[&["-C", "law"], args].concat())
                    .output()
            };
            git(&["add", "-A"]).unwrap();
            git(&["commit", "-qm", "by hand"]).unwrap();
        }
    }
    if command == "open" {
        anna.run("cflk", &["open"]);
        assert!(
            !anna
                .repo
                .join(".git/cflk")
                .join(number_of(&law))
                .join("journal.json")
                .exists(),
            "{when}"
        );
    }
    save(&anna, when);
    anna.run("cflk", &["open"]); // a film may still be missing
    ben.run("cflk", &["open"]);
    let [hers, his] = [&anna, &ben].map(|p| all_in(&p.repo.join("law")));
    assert!(hers == his, "{when}: {:#?}", differ(&hers, &his));
    for text in &wrote {
        let there = his.values().any(|t| t.contains(text.trim_end()));
        assert!(there, "{when}: {text:?} is lost: {:?}", his.keys());
    }
    // everything that she has not touched is as if nothing had died
    let hers = |n: &Path| {
        // git gives a file and a folder of the same name an end, `~HEAD` or the name of the other side
        let n = n.to_string_lossy();
        let n = n.split('~').next().unwrap().to_string();
        touched.iter().any(|t| {
            let t = t.to_string_lossy();
            let name = t.rsplit('/').next().unwrap();
            n.starts_with(&*t)
                || t.starts_with(&n)
                || n.rsplit('/').next().unwrap().starts_with(name)
        })
    };
    for (n, text) in right {
        assert!(
            his.get(n) == Some(text) || hers(n),
            "{when}: {:#?}",
            differ(right, &his)
        );
    }
    let odd = his.keys().find(|n| !right.contains_key(*n) && !hers(n));
    assert_eq!(odd, None, "{when}");
    if then != CommitsByHand {
        let since = format!("{}..", from.trim());
        let log = [
            "-C",
            "law",
            "log",
            "--no-merges",
            "--author=anna",
            "--format=",
            "--name-only",
            "-z",
            &since,
        ];
        let log = anna.run("git", &log);
        let own = ["own.txt", "dir/b.txt", "long.txt"];
        let odd = log
            .split('\0')
            .find(|n| !n.is_empty() && !own.contains(n) && !hers(Path::new(n)));
        assert_eq!(odd, None, "{when}: nobody has changed that: {log:?}");
    }
    fs::remove_dir_all(anna.home.parent().unwrap()).unwrap();
    true
}

fn files_and_numbers(top: &Path) -> BTreeMap<PathBuf, u64> {
    let all = world::files(top).into_iter();
    all.map(|f| (f.clone(), fs::symlink_metadata(f).unwrap().ino()))
        .collect()
}

/// The number of the locked folder, by the pointer in it, also when it lies there no more.
fn number_of(law: &Path) -> String {
    let all = fs::read_dir(law.parent().unwrap().join(".git/cflk")).unwrap();
    let mut all = all.map(|e| e.unwrap().file_name().into_string().unwrap());
    all.find(|n| n.len() == 16 && n.bytes().all(|b| b.is_ascii_hexdigit()))
        .unwrap()
}

/// What somebody writes after a death is work, also when it is the beginning of the new version, or empty.
#[test]
fn what_is_written_after_a_death_is_never_taken_for_half_a_file() {
    for hers in ["draft", ""] {
        let w = World::new();
        let (anna, ben) = (w.person("anna"), w.person("ben"));
        anna.begin();
        anna.write("law/a.txt", "one\n");
        anna.write("law/b.txt", "one\n");
        anna.run("cflk", &["lock", "law"]);
        ben.run("cflk", &["open"]);
        ben.write("law/a.txt", "draft, and the rest of it\n");
        ben.write("law/b.txt", "two\n");
        ben.run("cflk", &["save"]);
        let whole = "draft, and the rest of it\n";
        assert!((1..99).any(|n| dies_at(&anna, n, &["open"]) && anna.read("law/a.txt") == whole));
        anna.write("law/a.txt", hers);
        let said = anna.run("cflk", &["open"]);
        assert!(said.contains("changes on both sides"), "{said}");
        assert_eq!(anna.read("law/a.txt"), hers);
        let said = anna.fails("cflk", &["save"]);
        assert!(said.contains("both sides changed a.txt"), "{said}");
        let both = anna.read("law/a.txt");
        assert!(both.contains("the rest of it"), "{both}");
        assert!(both.contains(&format!("<<<<<<< HEAD\n{hers}")), "{both}");
    }
}

/// A folder comes to where a link was. What lies behind the link is not in the locked folder and no business of cflk, whatever it looks like.
#[test]
fn a_link_that_becomes_a_folder_leaves_alone_what_lies_behind_it() {
    let w = World::new();
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    let away = anna.home.join("away");
    fs::create_dir_all(&away).unwrap();
    fs::write(away.join("b.txt"), "begun").unwrap();
    fs::write(away.join("c.txt"), "the same\n").unwrap();
    link(&anna, "law.txt", "x");
    anna.write("law/rest.txt", "rest\n");
    link(&anna, "law/a", away.to_str().unwrap());
    anna.run("cflk", &["lock", "law"]);
    ben.run("cflk", &["open"]);
    remove(&ben, "law/a");
    ben.write("law/a/b.txt", "begun, and brought to its end\n");
    ben.write("law/a/c.txt", "the same\n");
    ben.run("cflk", &["save"]);
    anna.run("cflk", &["open"]);
    assert_eq!(
        all_in(&ben.repo.join("law")),
        all_in(&anna.repo.join("law"))
    );
    assert_eq!(fs::read_to_string(away.join("b.txt")).unwrap(), "begun");
    assert_eq!(
        fs::read_to_string(away.join("c.txt")).unwrap(),
        "the same\n"
    );
    // and a link that somebody has put in the place of a folder just now
    fs::rename(anna.repo.join("law/a"), anna.home.join("moved")).unwrap();
    link(&anna, "law/a", anna.home.join("moved").to_str().unwrap());
    ben.write("law/a/b.txt", "another one\n");
    ben.run("cflk", &["save"]);
    let said = anna.run("cflk", &["open"]);
    assert!(said.contains("changes on both sides"), "{said}");
    let there = fs::read_to_string(anna.home.join("moved/b.txt")).unwrap();
    assert_eq!(there, "begun, and brought to its end\n");
}

/// What somebody has noted for the next commit with git's own means is still noted afterwards.
#[test]
fn what_was_noted_for_the_next_commit_stays_noted() {
    let w = World::new();
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    anna.write("law/mine.txt", "one\n");
    anna.write("law/his.txt", "one\n");
    anna.run("cflk", &["lock", "law"]);
    ben.run("cflk", &["open"]);
    ben.write("law/his.txt", "two\n");
    ben.run("cflk", &["save"]);
    anna.write("law/mine.txt", "first draft\n");
    anna.run("cflk", &["git", "law", "add", "mine.txt"]);
    anna.write("law/mine.txt", "second draft\n");
    let said = anna.run("cflk", &["open"]);
    assert!(said.contains("brought up to date"), "{said}");
    assert_eq!(anna.read("law/his.txt"), "two\n");
    assert_eq!(anna.read("law/mine.txt"), "second draft\n");
    let noted = anna.run("git", &["-C", "law", "show", ":mine.txt"]);
    assert_eq!(noted, "first draft\n");
    // in a file that somebody else has changed too, only a decision helps
    ben.write("law/mine.txt", "ben's\n");
    ben.run("cflk", &["save"]);
    anna.write("law/mine.txt", "one\n");
    let said = anna.run("cflk", &["open"]);
    assert!(said.contains("changes on both sides"), "{said}");
    let noted = anna.run("git", &["-C", "law", "show", ":mine.txt"]);
    assert_eq!(noted, "first draft\n");
}

/// An editor saves between the look at a file and the moment in which the new one takes its place.
#[test]
fn a_file_that_is_saved_in_that_very_moment_stays() {
    // the file itself changed, another one put in its place, one put where none was, one taken away
    for (k, how) in [
        "printf 'just now' > law/a.txt",
        "printf 'just now' > law/x && mv law/x law/a.txt",
        "printf 'just now' > law/new.txt",
        "printf 'just now' > law/gone.txt",
    ]
    .iter()
    .enumerate()
    {
        let w = World::new();
        let (anna, ben) = (w.person("anna"), w.person("ben"));
        anna.begin();
        anna.write("law/a.txt", "one\n");
        anna.write("law/gone.txt", "one\n");
        anna.run("cflk", &["lock", "law"]);
        ben.run("cflk", &["open"]);
        ben.write("law/a.txt", "two\n");
        ben.write("law/new.txt", "two\n");
        remove(&ben, "law/gone.txt");
        ben.run("cflk", &["save"]);
        let how = format!("(cd '{}' && {how})", anna.repo.display());
        let bad = bad_git(&anna, "checkout-index", &how);
        let (done, said) = with_bad_git(&anna, &bad, &["open"]);
        assert!(!done && said.contains("in this very moment"), "{k}: {said}");
        let name = ["a.txt", "a.txt", "new.txt", "gone.txt"][k];
        assert_eq!(anna.read(&format!("law/{name}")), "just now", "{k}: {said}");
        let said = anna.fails("cflk", &["save"]);
        assert!(
            said.contains(&format!("both sides changed {name}")),
            "{said}"
        );
        let both = anna.read(&format!("law/{name}"));
        assert!(both.contains("just now"), "{k}: {both}");
    }
}

/// A program that has a file open goes on writing in it, although another one lies in its place by now.
#[test]
fn what_a_program_writes_too_late_is_kept_beside_it() {
    let w = World::new();
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    for n in ["a.txt", "gone.txt"] {
        anna.write(&format!("law/{n}"), "one\n");
    }
    anna.run("cflk", &["lock", "law"]);
    ben.run("cflk", &["open"]);
    ben.write("law/a.txt", "two\n");
    remove(&ben, "law/gone.txt");
    ben.run("cflk", &["save"]);
    let open = |n: &str| {
        let at = anna.repo.join("law").join(n);
        fs::File::options().append(true).open(at).unwrap()
    };
    let (a, gone) = (open("a.txt"), open("gone.txt"));
    let write = |f: &fs::File| {
        let (p, n) = (std::process::id(), f.as_raw_fd());
        format!("printf 'and more' >> /proc/{p}/fd/{n}")
    };
    let how = format!("{} && {}", write(&a), write(&gone));
    let bad = bad_git(&anna, "update-index -q --refresh", &how);
    let (done, said) = with_bad_git(&anna, &bad, &["open"]);
    assert!(done && said.contains("lies beside it"), "{said}");
    let mut all = all_in(&anna.repo.join("law"));
    assert_eq!(all.remove(Path::new("a.txt")).unwrap(), "two\n");
    // nothing lies in the place of the other one, so it went back there
    let back = all.remove(Path::new("gone.txt")).unwrap();
    assert_eq!(back, "one\nand more");
    let (name, text) = all.pop_first().unwrap();
    assert!(name.to_str().unwrap().starts_with("a.txt."), "{name:?}");
    assert_eq!(text, "one\nand more");
    assert!(all.is_empty(), "{all:?}");
}

fn film(seed: u8) -> Vec<u8> {
    (0..1_100_000u32)
        .map(|n| (n.wrapping_mul(2_654_435_761) >> 13) as u8 ^ seed)
        .collect()
}

/// The rarest of all: killed in the middle of a join with something to decide, and then all files of the folder are gone. What git's list says about that join must
/// not come back as files, with marks that nobody asked for.
#[test]
fn a_killed_join_and_a_folder_that_is_gone() {
    let w = World::new();
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    anna.write("law/a.txt", "one\n");
    anna.write("law/b.txt", "one\n");
    anna.write("law/c.txt", "one\n");
    anna.run("cflk", &["lock", "law"]);
    ben.run("cflk", &["open"]);
    ben.write("law/a.txt", "ben's\n");
    ben.write("law/b.txt", "ben's\n");
    ben.run("cflk", &["save"]);
    anna.write("law/a.txt", "anna's\n");
    let said = anna.fails("cflk", &["save"]);
    assert!(said.contains("both sides changed a.txt"), "{said}");
    anna.run("git", &["-C", "law", "merge", "--abort"]);
    // it dies when git's list has both versions already, and nobody has said yet that they are being joined
    let half = || {
        let both = anna.run("git", &["-C", "law", "ls-files", "--unmerged"]);
        !both.is_empty() && !Path::new(&git_of(&anna)).join("MERGE_HEAD").exists()
    };
    assert!((1..99).any(|n| dies_at(&anna, n, &["save"]) && half()));
    for n in ["a.txt", "b.txt", "c.txt"] {
        remove(&anna, &format!("law/{n}"));
    }
    let said = anna.fails("cflk", &["save"]);
    assert!(said.contains("nothing of law lies here any more"), "{said}");
    let said = anna.run("cflk", &["open"]);
    assert!(said.contains("changes on both sides"), "{said}");
    assert_eq!(anna.read("law/a.txt"), "anna's\n");
    for n in ["b.txt", "c.txt"] {
        assert_eq!(anna.read(&format!("law/{n}")), "one\n");
    }
    assert_eq!(anna.run("git", &["-C", "law", "status", "--short"]), "");
    let said = anna.fails("cflk", &["save"]);
    assert!(said.contains("both sides changed a.txt"), "{said}");
    assert!(anna.read("law/a.txt").contains("<<<<<<<"));
}

fn git_of(p: &Person) -> String {
    let at = p.run("git", &["-C", "law", "rev-parse", "--absolute-git-dir"]);
    at.trim().to_string()
}

/// Somebody has joined another branch with git's own means, has decided everything and not committed yet. That is his to finish.
#[test]
fn a_merge_of_his_own_is_finished_first() {
    let w = World::new();
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    anna.write("law/a.txt", "one\n");
    anna.write("law/b.txt", "one\n");
    anna.run("cflk", &["lock", "law"]);
    ben.run("cflk", &["open"]);
    let git = |args: &[&str]| {
        ben.command("git", &[&["-C", "law"], args].concat())
            .output()
            .unwrap()
    };
    git(&["switch", "-qc", "draft"]);
    ben.write("law/a.txt", "draft\n");
    git(&["commit", "-qam", "draft"]);
    git(&["switch", "-q", "main"]);
    git(&["merge", "-q", "--no-ff", "--no-commit", "draft"]);
    anna.write("law/b.txt", "two\n");
    anna.run("cflk", &["save"]);
    let said = ben.run("cflk", &["open"]);
    assert!(said.contains("changes on both sides"), "{said}");
    assert_eq!(ben.read("law/b.txt"), "one\n");
    ben.run("cflk", &["save", "-m", "both"]);
    let parents = String::from_utf8(git(&["log", "--format=%P", "--grep=both"]).stdout).unwrap();
    assert_eq!(parents.split_whitespace().count(), 2, "{parents}");
    anna.run("cflk", &["open"]);
    for p in [&anna, &ben] {
        assert_eq!(p.read("law/a.txt"), "draft\n", "{}", p.name);
        assert_eq!(p.read("law/b.txt"), "two\n", "{}", p.name);
    }
}

/// The list that cflk uses for itself is nobody else's, so a lock on it can only be left from a death.
#[test]
fn a_lock_on_our_own_list_stops_nothing() {
    let w = World::new();
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    anna.write("law/a.txt", "one\n");
    anna.run("cflk", &["lock", "law"]);
    ben.run("cflk", &["open"]);
    ben.write("law/a.txt", "two\n");
    ben.run("cflk", &["save"]);
    let git = PathBuf::from(git_of(&anna));
    fs::write(git.join("cflk-index"), "cut sho").unwrap();
    fs::write(git.join("cflk-index.lock"), "").unwrap();
    anna.run("cflk", &["open"]);
    assert_eq!(anna.read("law/a.txt"), "two\n");
    let left = fs::read_dir(git).unwrap().map(|e| e.unwrap().file_name());
    let left: Vec<_> = left
        .filter(|n| n.to_string_lossy().starts_with("cflk-index"))
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

/// A long export, changed by both: every other line of it is new on one side. By git's usual way to compare lines this takes minutes.
#[test]
fn a_long_text_is_joined_at_once() {
    let w = World::new();
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    let export = |new: usize, name: &str| -> String {
        let line = |k: usize| match k {
            0 => format!("made by {name}\n"),
            k if k % 2 == 0 => format!("{k}; {}\n", k * 7919 + new),
            k => format!("{k}; the same line\n"),
        };
        (0..200_000).map(line).collect()
    };
    anna.write("law/export.csv", export(0, "both"));
    anna.run("cflk", &["lock", "law"]);
    ben.run("cflk", &["open"]);
    anna.write("law/export.csv", export(0, "anna"));
    anna.run("cflk", &["save"]);
    ben.write("law/export.csv", export(1, "both"));
    let began = std::time::Instant::now();
    ben.run("cflk", &["save"]);
    let took = began.elapsed().as_secs();
    assert!(took < 60, "{took} s");
    anna.run("cflk", &["open"]);
    let right = export(1, "anna");
    for p in [&anna, &ben] {
        assert!(p.read("law/export.csv") == right, "{}", p.name);
    }
}

/// One has made two folders out of one, and somebody else has put a new file into the old one. Git does not know where it belongs then and leaves it in the old one,
/// but nobody has to decide between two versions: it is said, whatever language git speaks, and the work goes on.
#[test]
fn a_file_for_a_folder_that_became_two() {
    let w = World::new();
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    for n in ["a", "b", "c", "d"] {
        anna.write(
            &format!("law/old/{n}.txt"),
            format!("a text, {n}\n").repeat(9),
        );
    }
    anna.write("law/stays.txt", "stays\n"); // when all names are new, `cflk` asks whether that is meant
    anna.run("cflk", &["lock", "law"]);
    ben.run("cflk", &["open"]);
    let law = anna.repo.join("law");
    for (n, to) in [("a", "one"), ("b", "one"), ("c", "two"), ("d", "two")] {
        fs::create_dir_all(law.join(to)).unwrap();
        let name = format!("{n}.txt");
        fs::rename(law.join("old").join(&name), law.join(to).join(&name)).unwrap();
    }
    anna.run("cflk", &["save"]);
    ben.write("law/old/new.txt", "ben's\n");
    let mut save = ben.command("cflk", &["save"]);
    speaks(&mut save, "de".as_ref());
    let said = save.output().unwrap();
    let said = String::from_utf8_lossy(&said.stderr);
    assert!(said.contains("please have a look: CONFLICT"), "{said}");
    anna.run("cflk", &["open"]);
    for p in [&anna, &ben] {
        assert_eq!(p.read("law/old/new.txt"), "ben's\n");
        assert!(p.has("law/one/b.txt") && p.has("law/two/d.txt") && !p.has("law/old/a.txt"));
    }
}
