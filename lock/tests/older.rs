//! `cflk lock --older`: what stood openly in the history of the repository goes into the locked history of the folder, and out of the open one.

mod world;

use std::collections::{BTreeMap, BTreeSet};
use world::{good, holds, World, *};

/// A commit of everything, by this person on this day.
fn by(p: &Person, who: &str, day: &str, message: &str) {
    p.run("git", &["add", "-A"]);
    let mut c = p.command("git", &["commit", "-q", "-m", message]);
    let when = format!("{day}T12:00:00+0100");
    c.env("GIT_AUTHOR_NAME", who).env("GIT_AUTHOR_DATE", &when);
    c.env("GIT_COMMITTER_NAME", who)
        .env("GIT_COMMITTER_DATE", &when);
    good(c.output().unwrap(), &["commit"]);
}

/// The push that `cflk lock --older` has shown, done as a person does it: copied into a shell.
fn push(p: &Person, said: &str) -> String {
    let from = said
        .find("  git push")
        .unwrap_or_else(|| panic!("no push in: {said}"));
    let line = &said[from..];
    let line = &line[..line.find("\n\n").unwrap()];
    p.run("sh", &["-c", line])
}

fn log(p: &Person, how: &[&str]) -> Vec<String> {
    let all = p.run("git", &[&["log", "--format=%an %as %s"], how].concat());
    all.lines().map(String::from).collect()
}

/// Everything that is in the locked folder's own history.
fn inner(p: &Person, how: &[&str]) -> Vec<String> {
    let all = p.run(
        "cflk",
        &[&["git", "law", "log", "--format=%an %as %s"], how].concat(),
    );
    all.lines().map(String::from).collect()
}

/// A repository in which a folder stood openly for two years. The numbers of the commits before that.
fn two_years(p: &Person) -> String {
    p.write("README.md", "open to everybody\n");
    by(p, "Ada", "2022-01-01", "first");
    let before = p.run("git", &["rev-parse", "HEAD"]);
    p.write("law/contract.txt", "one\ntwo secret-words\nthree\n");
    p.write("law/court/file.txt", "against the city\n");
    by(p, "Ada", "2022-02-01", "a contract");
    p.write("README.md", "open to everybody, more\n");
    by(p, "Bob", "2022-03-01", "readme");
    p.write(
        "law/contract.txt",
        "one\ntwo secret-words\nthree and four\n",
    );
    p.write("notes.txt", "a note\n");
    by(p, "Bob", "2023-01-01", "contract and note");
    before.trim().into()
}

#[test]
fn older_versions_are_locked_and_gone_from_the_open_history() {
    let w = World::new();
    let anna = w.person("anna");
    let before = two_years(&anna);
    anna.run("git", &["push", "-q", "origin", "HEAD:main"]);
    let said = anna.run("cflk", &["lock", "law"]);
    assert!(said.contains("cflk lock --older law"), "{said}");
    by(&anna, "Anna", "2024-01-01", "law is locked");
    anna.run("git", &["push", "-q"]);
    assert!(holds(&w.all_the_forge_sees(), "secret-words"));

    // only shown, and nothing is changed by that
    let all = || anna.run("git", &["for-each-ref"]) + &anna.run("git", &["count-objects", "-v"]);
    let was = all();
    let said = anna.run("cflk", &["lock", "--older", "law"]);
    println!("{said}");
    assert!(
        said.contains("3 version(s)") && said.contains("--yes"),
        "{said}"
    );
    assert_eq!(all(), was);

    let said = anna.run("cflk", &["lock", "--older", "law", "--yes"]);
    println!("{said}");
    assert_eq!(
        log(&anna, &["--reverse"]),
        [
            "Ada 2022-01-01 first",
            "Bob 2022-03-01 readme",
            "Bob 2023-01-01 contract and note"
        ]
    );
    assert_eq!(
        anna.run("git", &["rev-list", "--max-parents=0", "HEAD"])
            .trim(),
        before
    );
    assert_eq!(
        anna.run("git", &["log", "--oneline", "main", "--", "law"]),
        ""
    );
    assert_eq!(anna.run("git", &["status", "--porcelain"]), "");
    assert_eq!(
        inner(&anna, &["--reverse", "--no-merges"])[..2],
        [
            "Ada 2022-02-01 a contract",
            "Bob 2023-01-01 contract and note"
        ]
    );
    let blame = anna.run("cflk", &["git", "law", "blame", "-e", "contract.txt"]);
    println!("{blame}");
    let blame = anna.run("cflk", &["git", "law", "blame", "contract.txt"]);
    let who: Vec<bool> = blame.lines().map(|l| l.contains("Bob")).collect();
    assert_eq!(who, [false, false, true], "{blame}");
    assert!(blame.contains("Ada"), "{blame}");

    // the forge has the locked ones already, and the open ones until the push
    println!("{}", push(&anna, &said));
    let bob = w.person("bob");
    assert_eq!(log(&bob, &["--all", "--", "law"]), Vec::<String>::new());
    bob.run("cflk", &["open"]);
    assert_eq!(
        bob.read("law/contract.txt"),
        "one\ntwo secret-words\nthree and four\n"
    );
    assert_eq!(
        inner(&bob, &["--reverse", "--no-merges"]),
        inner(&anna, &["--reverse", "--no-merges"])
    );
    let said = anna.run("cflk", &["lock", "--older", "law"]);
    assert!(said.contains("--clear"), "{said}");
}

/// One version: who and when, what was said before it, and its files with their content.
#[derive(Clone, Debug, PartialEq)]
struct Version {
    who: String,
    before: Vec<String>,
    files: BTreeMap<String, String>,
}

type Versions = BTreeMap<String, Version>;

/// All that these branches lead to, by what is said in each commit; in these tests that is something else each time.
fn versions(git: impl Fn(&[&str]) -> String, tips: &[&str]) -> Versions {
    let form = "--format=%H%x00%an <%ae> %ad, %cn <%ce> %cd%x00%P%x00%B%x01";
    let ask = ["log", "--no-show-signature", "--date=raw", form];
    let said = git(&[&ask[..], tips, &["--"]].concat());
    let one = |l: &str| {
        l.trim_start_matches('\n')
            .split('\0')
            .map(String::from)
            .collect()
    };
    let all: Vec<Vec<String>> = said.split_terminator('\u{1}').map(one).collect();
    let all: Vec<_> = all.into_iter().filter(|w| w.len() == 4).collect();
    let text: BTreeMap<&str, &str> = all.iter().map(|w| (&w[0][..], &w[3][..])).collect();
    let one = |w: &Vec<String>| {
        let files = git(&["ls-tree", "-r", "-z", &w[0]]);
        let files = files.split_terminator('\0').map(|l| {
            let (what, name) = l.split_once('\t').unwrap();
            (name.to_string(), what.to_string())
        });
        // with `-1` only the last one is asked for
        let known = |p| text.get(p).map(|t| t.to_string());
        let before = w[2].split_whitespace().filter_map(known);
        let v = Version {
            who: w[1].clone(),
            before: before.collect(),
            files: files.collect(),
        };
        (w[3].clone(), v)
    };
    let out: Versions = all.iter().map(one).collect();
    assert_eq!(out.len(), all.len(), "two of the same name");
    out
}

/// The files at a place, as the locked folder has them; or all others.
fn at(files: &BTreeMap<String, String>, place: &str, inside: bool) -> BTreeMap<String, String> {
    let last = place.rsplit('/').next().unwrap();
    let own = |n: &str| match n.strip_prefix(place)? {
        "" => Some(last.to_string()),
        rest => rest.strip_prefix('/').map(String::from),
    };
    let one = |(n, what): (&String, &String)| match (own(n), inside) {
        (Some(n), true) => Some((n, what.clone())),
        (None, false) => Some((n.clone(), what.clone())),
        _ => None,
    };
    files.iter().filter_map(one).collect()
}

/// For each: all that came before it.
fn all_before(all: &Versions) -> BTreeMap<&str, BTreeSet<&str>> {
    let one = |m: &'_ str| {
        let (mut seen, mut open) = (BTreeSet::new(), vec![m.to_string()]);
        while let Some(m) = open.pop() {
            for b in &all[&m].before {
                if seen.insert(all.get_key_value(b).unwrap().0.as_str()) {
                    open.push(b.clone());
                }
            }
        }
        seen
    };
    all.keys().map(|m| (m.as_str(), one(m))).collect()
}

/// What `cflk lock --older` promises for one of the two histories. `inside`: the locked one, which holds only the place; otherwise the open one, which holds all but that.
fn as_promised(old: &Versions, new: &Versions, place: &str, inside: bool) {
    let what = |v: &Version| at(&v.files, place, inside);
    for (m, v) in old {
        let files = what(v);
        let before: Vec<_> = v.before.iter().map(|b| what(&old[b])).collect();
        match new.get(m) {
            Some(n) => {
                assert_eq!((&n.who, &n.files), (&v.who, &files), "{m}");
            }
            // it goes only when nothing of this was changed in it
            None if before.is_empty() || files.is_empty() && inside => {
                assert!(files.is_empty(), "{m} is missing")
            }
            None => assert!(before.contains(&files), "{m} is missing"),
        }
        // somebody has made an empty one on purpose
        if !inside && v.before.len() == 1 && v.files == old[&v.before[0]].files {
            assert!(new.contains_key(m), "{m} is missing");
        }
    }
    let (was, is) = (all_before(old), all_before(new));
    for m in new.keys().filter(|m| old.contains_key(*m)) {
        let both = |all: &BTreeSet<&str>| -> BTreeSet<String> {
            let both = |b: &&&str| new.contains_key(**b) && old.contains_key(**b);
            all.iter().filter(both).map(|b| b.to_string()).collect()
        };
        assert_eq!(both(&is[m.as_str()]), both(&was[m.as_str()]), "before {m}");
    }
}

/// A history that nobody has thought of: `n` commits, in branches that are merged, with whatever people do in it. `place` is a folder or a single file.
fn any_history(p: &Person, dice: &mut Dice, n: usize, place: &str, file: bool) {
    use std::{fmt::Write as _, io::Write as _};
    let mut all = String::new();
    let mut tips = vec![1];
    for mark in 1..=n {
        let branch = dice.next(tips.len());
        let when = 1_600_000_000 + mark * 5000 - dice.next(3) * 9000;
        let who = dice.of(&["Ada <ada@example.invalid>", "B\u{f6}b  O. <>", "<c@d>"]);
        let text = format!(
            "commit {mark}\n\n{}",
            dice.of(&["", "why\n", "no line end"])
        );
        let _ = write!(all, "commit refs/heads/b{branch}\nmark :{mark}\n");
        let _ = write!(
            all,
            "author {who} {when} +0100\ncommitter {who} {} -0330\n",
            when + 7
        );
        let _ = writeln!(all, "data {}\n{text}", text.len());
        if mark > 1 {
            // mostly it goes on, sometimes from somewhere else, sometimes a branch is merged
            let from = if dice.next(9) == 0 {
                1 + dice.next(mark - 1)
            } else {
                tips[branch]
            };
            let _ = writeln!(all, "from :{from}");
            let other = *dice.of(&tips);
            if dice.next(4) == 0 && other != from {
                let _ = writeln!(all, "merge :{other}");
            }
        }
        for _ in 0..dice.next(3) {
            let name = match dice.next(5) {
                0 | 1 if file => place.to_string(),
                0 | 1 => format!("{place}/{}", dice.of(&["a.txt", "b/c.txt", "b/d.txt"])),
                2 => format!("{}.txt", place.split('/').next().unwrap()), // close to it by name
                _ => dice.of(&["r.txt", "s/t.txt", "s/law/x.txt"]).to_string(),
            };
            let text = format!("{}\n", dice.next(4));
            let _ = match dice.next(6) {
                0 => writeln!(all, "D {name}"),
                1 if name.starts_with(place) => writeln!(all, "D {place}"),
                _ => writeln!(all, "M 100644 inline {name}\ndata {}\n{text}", text.len()),
            };
        }
        tips[branch] = mark;
        if tips.len() < 5 && dice.next(6) == 0 {
            tips.push(mark);
            let _ = writeln!(all, "reset refs/heads/b{}\nfrom :{mark}\n", tips.len() - 1);
        }
        if dice.next(12) == 0 {
            let _ = writeln!(
                all,
                "tag t{mark}\nfrom :{mark}\ntagger T <t> {when} +0000\ndata 4\ntag\n"
            );
        }
    }
    all.push_str("done\n");
    let mut c = p.command("git", &["fast-import", "--quiet", "--force", "--done"]);
    let mut c = c.stdin(std::process::Stdio::piped()).spawn().unwrap();
    c.stdin.take().unwrap().write_all(all.as_bytes()).unwrap();
    assert!(c.wait().unwrap().success(), "{all}");
    p.run("git", &["checkout", "-q", "-f", "b0"]);
}

#[test]
fn every_version_stays_what_it_was_whatever_the_history_looks_like() {
    let one = |k: usize| {
        let (w, mut dice) = (World::new(), Dice::new(k));
        let anna = w.person("anna");
        let (place, file) = [("law", false), ("a/b/law", false), ("a/pay.txt", true)][k % 3];
        any_history(&anna, &mut dice, 30 + 10 * (k % 4), place, file);
        let git = |args: &[&str]| anna.run("git", args);
        git(&["push", "-q", "origin", "--all"]);
        git(&["push", "-q", "origin", "--tags"]);
        // the newest state need not be in the repository at all
        anna.write(
            if file {
                place.into()
            } else {
                format!("{place}/new.txt")
            }
            .as_str(),
            "new\n",
        );
        git(&["config", "--global", "user.email", "x@example.invalid"]);
        let names = git(&[
            "for-each-ref",
            "--format=%(refname)",
            "refs/heads",
            "refs/tags",
        ]);
        let names: Vec<&str> = names.lines().collect();
        let old = versions(git, &names);
        let tips: Vec<_> = names.iter().map(|n| versions(git, &[n, "-1"])).collect();
        let said = anna.run("cflk", &["lock", "--older", place, "--yes"]);
        if !old.values().any(|v| !at(&v.files, place, true).is_empty()) {
            assert!(said.contains("Nothing of"), "{said}");
            return false;
        }
        let new = versions(git, &names);
        as_promised(&old, &new, place, false);
        for (name, was) in names.iter().zip(tips) {
            // the branches stand where the same files lie
            let is = versions(git, &[name, "-1"]);
            let [was, is] = [&was, &is].map(|v| v.values().next().unwrap().files.clone());
            assert_eq!(at(&was, place, false), is, "{name}");
        }
        let inner = |args: &[&str]| anna.run("cflk", &[&["git", place], args].concat());
        as_promised(&old, &versions(inner, &["HEAD"]), place, true);
        // and the same at the forge, for somebody who comes new
        push(&anna, &said);
        assert_eq!(
            w.git(&["-C", "forge.git", "log", "--all", "--oneline", "--", place]),
            ""
        );
        let ben = w.person("ben");
        ben.run("cflk", &["open"]);
        let inner = |args: &[&str]| ben.run("cflk", &[&["git", place], args].concat());
        as_promised(&old, &versions(inner, &["HEAD"]), place, true);
        assert_eq!(ben.run("git", &["fsck", "--strict", "--no-dangling"]), "");
        true
    };
    let from = std::env::var("CFLK_FROM").map_or(1, |n| n.parse().unwrap());
    let all: Vec<usize> = (from..from + 9).collect();
    let done = cflk::side_by_side(&all, |k| {
        std::panic::catch_unwind(|| one(*k))
            .unwrap_or_else(|_| panic!("history {k}, CFLK_FROM={k}"))
    });
    assert!(done.iter().filter(|d| **d).count() > 4);
}

/// The folder is locked, and everybody has that; the old history is still at the forge.
fn locked(p: &Person) {
    two_years(p);
    p.run("git", &["push", "-q", "origin", "HEAD:main"]);
    p.run("cflk", &["lock", "law"]);
    by(p, "Anna", "2024-01-01", "law is locked");
    p.run("git", &["push", "-q"]);
}

fn older(p: &Person, more: &[&str]) -> String {
    p.run("cflk", &[&["lock", "--older", "law"], more].concat())
}

fn no_older(p: &Person, more: &[&str]) -> String {
    p.fails("cflk", &[&["lock", "--older", "law"], more].concat())
}

/// What the forge has openly of a place, in any branch or tag.
fn open_at_the_forge(w: &World, place: &str) -> String {
    let ask = ["-C", "forge.git", "log", "--all", "--oneline", "--", place];
    w.git(&ask)
}

/// Everybody else has the old history too, and one `git pull` is enough to bring it back. So everybody's guard knows it.
#[test]
fn another_clone_goes_over_to_the_new_history_and_cannot_bring_the_old_one_back() {
    let w = World::new();
    let anna = w.person("anna");
    locked(&anna);
    let ben = w.person("ben");
    ben.run("cflk", &["open"]);
    let said = older(&anna, &["--yes"]);

    // Until the push the forge has the old history itself. Ben's guard knows already what will go, and he goes on all the same, also in a new branch.
    ben.run("cflk", &["open"]);
    assert_eq!(inner(&ben, &[]), inner(&anna, &[]));
    ben.write("ben.txt", "of Ben\n");
    by(&ben, "Ben", "2024-02-01", "something of Ben");
    ben.run("git", &["push", "-q"]);
    ben.run("git", &["push", "-q", "origin", "HEAD:refs/heads/topic"]);

    // So the push that was shown does not fit any more, and takes nothing of Ben away.
    let line = &said[said.find("  git push").unwrap()..];
    let line = &line[..line.find("\n\n").unwrap()];
    assert!(anna.fails("sh", &["-c", line]).contains("stale info"));
    assert!(no_older(&anna, &[]).contains("`git fetch`, and then this again"));
    anna.run("git", &["fetch", "-q"]);
    assert!(no_older(&anna, &["--clear"]).contains("does not stand on the new history"));
    assert!(no_older(&anna, &[]).contains("cflk lock --older law --back"));
    older(&anna, &["--back"]);
    anna.run("git", &["pull", "-q", "--no-rebase"]);
    let said = older(&anna, &["--yes"]);
    assert!(said.contains("topic at the forge"), "{said}");
    push(&anna, &said);
    assert_eq!(open_at_the_forge(&w, "law"), "");

    // git itself says to Ben that he shall pull
    ben.write("more.txt", "of Ben, more\n");
    by(&ben, "Ben", "2024-03-01", "more of Ben");
    ben.run("git", &["pull", "-q", "--no-rebase", "--no-edit"]);
    let told = |no: String| {
        assert!(
            no.contains("the old history") && no.contains("reset --keep"),
            "{no}"
        );
        assert_eq!(open_at_the_forge(&w, "law"), "");
    };
    told(ben.fails("git", &["push", "-q"]));
    // also as a new branch, in place of the new one, and in one push with one that is well
    ben.run("git", &["branch", "old", "HEAD^1"]);
    told(ben.fails("git", &["push", "-q", "origin", "old"]));
    told(ben.fails("git", &["push", "-qf", "origin", "old:main"]));
    told(ben.fails(
        "git",
        &["push", "-q", "origin", "origin/main:refs/heads/well", "old"],
    ));
    // what is told helps
    let mine = ben.run("git", &["rev-parse", "HEAD^1"]);
    ben.run("git", &["reset", "-q", "--keep", "origin/main"]);
    ben.run("git", &["cherry-pick", mine.trim()]);
    ben.run("git", &["push", "-q"]);
    assert_eq!(ben.read("more.txt"), "of Ben, more\n");
    assert_eq!(open_at_the_forge(&w, "law"), "");
    // Anna may let go of the old one now, and has what is new
    anna.run("git", &["pull", "-q", "--ff-only"]);
    older(&anna, &["--clear"]);
    assert_eq!(
        anna.run(
            "git",
            &["for-each-ref", "refs/cflk/before", "refs/cflk/after"]
        ),
        ""
    );
    // it is a warning and no wall
    ben.run("git", &["push", "-q", "--no-verify", "origin", "old"]);
    assert_ne!(open_at_the_forge(&w, "law"), "");
}

/// Whoever has just written it anew is told by git to pull, when he pushes without force.
#[test]
fn a_pull_before_the_push_does_not_spoil_it() {
    let w = World::new();
    let anna = w.person("anna");
    locked(&anna);
    let said = older(&anna, &["--yes"]);
    anna.write("more.txt", "more\n");
    by(&anna, "Anna", "2024-02-01", "more");
    let new = anna.run("git", &["rev-parse", "HEAD"]);
    anna.run("git", &["pull", "-q", "--no-rebase", "--no-edit"]);
    let no = anna.fails("git", &["push", "-q"]);
    let way = format!("refs/cflk/after/{}/heads/main", anna.id("law"));
    assert!(no.contains(&format!("git reset --keep {way}")), "{no}");
    anna.run("git", &["reset", "-q", "--keep", &way]);
    anna.run("git", &["cherry-pick", new.trim()]);
    // it sends what was looked at, and what came later goes the ordinary way
    push(&anna, &said);
    assert_eq!(open_at_the_forge(&w, "law"), "");
    anna.run("git", &["push", "-q"]);
    assert_eq!(
        anna.run("git", &["status", "-sb", "--porcelain"]),
        "## main...origin/main\n"
    );
}

fn side<'a>(p: &Person<'a>, name: &str) -> Person<'a> {
    Person {
        world: p.world,
        name: p.name.clone(),
        home: p.home.clone(),
        repo: p.home.join(name),
        more: p.more.clone(),
    }
}

/// Its files lie there for the old commits, so nothing may be changed under it. And its guard knows as much as the one of the first.
#[test]
fn a_further_working_copy() {
    let w = World::new();
    let anna = w.person("anna");
    locked(&anna);
    let there = side(&anna, "side");
    let way = there.repo.to_str().unwrap();
    // one from before the folder is in nobody's way
    let first = anna.run("git", &["rev-list", "--max-parents=0", "HEAD"]);
    let early = side(&anna, "early");
    let at = early.repo.to_str().unwrap();
    anna.run(
        "git",
        &["worktree", "add", "-q", "-b", "early", at, first.trim()],
    );
    let all = || anna.run("git", &["for-each-ref"]);
    for how in [&["-b", "side", way][..], &["--detach", way]] {
        anna.run("git", &[&["worktree", "add", "-q"], how].concat());
        let was = all();
        for more in [&[][..], &["--yes"]] {
            let no = no_older(&anna, more);
            assert!(
                no.contains(way) && no.contains("git worktree remove"),
                "{no}"
            );
        }
        assert_eq!(all(), was);
        anna.run("git", &["worktree", "remove", way]);
    }
    let said = older(&anna, &["--yes"]);
    push(&anna, &said);
    // a new one stands on the new history, and somebody brings the old one there
    anna.run("git", &["worktree", "add", "-q", "-b", "side2", way]);
    there.run("cflk", &["open"]);
    assert_eq!(there.read("law/court/file.txt"), "against the city\n");
    let old = format!("refs/cflk/before/{}/heads/main", anna.id("law"));
    there.run("git", &["merge", "-q", "--no-edit", &old]);
    for p in [&there, &anna] {
        let no = p.fails("git", &["push", "-q", "origin", "side2"]);
        assert!(no.contains("the old history"), "{no}");
    }
    assert_eq!(open_at_the_forge(&w, "law"), "");
}

/// Each of these would bring something into disorder. The command says what, and changes nothing.
#[test]
fn refuses_with_a_reason_and_changes_nothing() {
    let w = World::new();
    let anna = w.person("anna");
    locked(&anna);
    let git = |args: &[&str]| anna.run("git", args);
    let all =
        || git(&["for-each-ref"]) + &git(&["status", "--porcelain"]) + &git(&["rev-parse", "HEAD"]);
    let no = |what: &str| {
        let was = all();
        for more in [&[][..], &["--yes"]] {
            let said = no_older(&anna, more);
            assert!(said.contains(what), "{what}: {said}");
        }
        assert_eq!(all(), was, "{what}");
    };
    anna.write("README.md", "changed\n");
    no("README.md has changes that are not committed");
    git(&["add", "README.md"]);
    no("README.md has changes that are not committed");
    git(&["reset", "-q", "--hard"]);
    // each unfinished thing has its own name, also where no branch lies open meanwhile
    let head = git(&["rev-parse", "HEAD"]);
    for what in ["merge", "cherry-pick", "revert"] {
        let file = what.replace('-', "_").to_uppercase();
        let file = anna.repo.join(".git").join(file + "_HEAD");
        std::fs::write(&file, &head).unwrap();
        no(&format!("git {what}"));
        std::fs::remove_file(file).unwrap();
    }
    git(&["bisect", "start"]);
    no("git bisect");
    git(&["bisect", "reset"]);
    git(&["switch", "-q", "--detach"]);
    no("no branch lies open");
    git(&["switch", "-q", "main"]);
    let stops = anna
        .command("git", &["rebase", "-q", "--exec", "false", "HEAD~1"])
        .output();
    assert!(!stops.unwrap().status.success());
    no("git rebase");
    git(&["rebase", "--abort"]);

    // the forge has something that this computer has not: a commit on the branch, a branch, a tag
    let ben = w.person("ben");
    ben.write("ben.txt", "ben\n");
    by(&ben, "Ben", "2024-02-01", "of Ben");
    ben.run("git", &["push", "-q", "origin", "HEAD:new"]);
    no("the forge has something newer of new");
    git(&["fetch", "-q"]);
    ben.run("git", &["push", "-q"]);
    no("the forge has something newer of main");
    git(&["pull", "-q", "--ff-only"]);
    git(&["tag", "v1", "HEAD~1"]);
    ben.run("git", &["push", "-q", "origin", "HEAD:refs/tags/v1"]);
    no("v1");
    git(&["tag", "-d", "v1"]);
    git(&["fetch", "-q", "--tags"]);

    // of two names for the same place at once nobody could say what is an older version of what
    let said = anna.fails("cflk", &["lock", "--older", "law", "--was", "notes.txt"]);
    assert!(
        said.contains("notes.txt still lies in the repository"),
        "{said}"
    );
    let said = anna.fails("cflk", &["lock", "--older", "nothing"]);
    assert!(said.contains("nothing"), "{said}");
    assert!(no_older(&anna, &["--back"]).contains("nothing is kept"));

    // half of a history
    git(&["fetch", "-q", "--depth", "2"]);
    no("git fetch --unshallow");
    git(&["fetch", "-q", "--unshallow"]);
    assert!(older(&anna, &[]).contains("--yes"));
}

/// Something that has gone into the repository unfinished (`git clone --filter`) can be missing here. Git does not fetch it bit by bit in the middle of this.
#[test]
fn a_clone_without_old_files_says_what_brings_them() {
    let w = World::new();
    let anna = w.person("anna");
    locked(&anna);
    let part = side(&anna, "part");
    let from = format!("file://{}", w.forge().display());
    anna.run(
        "git",
        &[
            "clone",
            "-q",
            "--filter=blob:none",
            &from,
            part.repo.to_str().unwrap(),
        ],
    );
    part.run("cflk", &["open"]);
    let no = no_older(&part, &["--yes"]);
    assert!(no.contains("git fetch --refetch --no-filter"), "{no}");
    part.run("git", &["fetch", "-q", "--refetch", "--no-filter"]);
    push(&part, &older(&part, &["--yes"]));
    assert_eq!(open_at_the_forge(&w, "law"), "");
}

/// Two years on three branches, with tags, a merge, a signature, and some of it only at the forge.
#[test]
fn all_branches_and_tags_go_over_and_nothing_else_changes() {
    let w = World::new();
    let anna = w.person("anna");
    let git = |args: &[&str]| anna.run("git", args);
    let before = two_years(&anna);
    git(&["branch", "early", &before]);
    // a draft with versions of its own, joined with what others did
    git(&["switch", "-q", "-c", "draft", "HEAD~1"]);
    anna.write("law/draft.txt", "draft-words\n");
    anna.write("draft.txt", "beside it\n");
    by(&anna, "Cleo", "2023-02-01", "a draft");
    git(&["tag", "light"]);
    git(&["tag", "-a", "v1", "-m", "the first one"]);
    git(&["tag", "-a", "v2", "v1", "-m", "a tag on a tag"]);
    git(&["switch", "-q", "main"]);
    git(&["merge", "-q", "--no-ff", "-m", "draft taken over", "draft"]);
    git(&["commit", "-q", "--allow-empty", "-m", "empty on purpose"]);
    // Somebody has signed: a commit and a tag. What counts is where git keeps that, so any text will do.
    let signature = "-----BEGIN PGP SIGNATURE-----\n\nabc\n-----END PGP SIGNATURE-----\n";
    let text = git(&["cat-file", "commit", "HEAD"]);
    let (head, rest) = text.split_once("\n\n").unwrap();
    let lines = signature.trim_end().replace('\n', "\n ");
    let signed = |kind: &str, text: String| {
        anna.write("../signed", text);
        let file = anna.home.join("signed");
        let id = git(&[
            "hash-object",
            "-w",
            "--literally",
            "-t",
            kind,
            file.to_str().unwrap(),
        ]);
        id.trim().to_string()
    };
    let id = signed("commit", format!("{head}\ngpgsig {lines}\n\n{rest}"));
    git(&["reset", "-q", "--keep", &id]);
    let tag = format!("object {id}\ntype commit\ntag signed\ntagger T <t@example.invalid> 1 +0000\n\nby me\n{signature}");
    git(&["update-ref", "refs/tags/signed", &signed("tag", tag)]);
    // nothing but the folder on this one
    git(&["switch", "-q", "--orphan", "only"]);
    anna.write("law/only.txt", "only-words\n");
    by(&anna, "Dora", "2023-03-01", "only law");
    git(&["switch", "-q", "main"]);
    git(&["push", "-q", "origin", "--all"]);
    git(&["push", "-q", "origin", "--tags"]);
    // and what only the forge has
    git(&[
        "push",
        "-q",
        "origin",
        "draft:refs/heads/a/far",
        "draft:refs/tags/far",
    ]);
    git(&["push", "-q", "origin", "HEAD~2:refs/heads/behind"]);
    git(&["branch", "behind", "main"]);
    let blob = git(&["rev-parse", "HEAD:README.md"]);
    git(&["tag", "text", blob.trim()]);

    let was = git(&["for-each-ref", "refs/heads", "refs/tags"]);
    let names: Vec<&str> = was.lines().filter_map(|l| l.split('\t').nth(1)).collect();
    let names: Vec<&str> = names
        .into_iter()
        .filter(|n| *n != "refs/tags/text")
        .collect();
    let old = versions(git, &names);
    let said = older(&anna, &["--yes"]);
    println!("{said}");
    assert!(
        said.contains("1 commit(s) and 1 tag(s) lose their signature"),
        "{said}"
    );
    assert!(said.contains("Nobody looks into the tag text"), "{said}");
    assert!(
        said.contains("a/far at the forge") && said.contains("the tag far at the forge"),
        "{said}"
    );
    let new = versions(git, &names);
    as_promised(&old, &new, "law", false);
    assert!(
        new.contains_key("empty on purpose\n") && new.contains_key("draft taken over\n"),
        "{:?}",
        new.keys()
    );
    // the branch without anything else keeps one commit, so that it can stay
    assert_eq!(git(&["log", "--format=%an %s", "only"]), "Dora only law\n");
    assert_eq!(git(&["ls-tree", "only"]), "");
    assert_eq!(git(&["rev-parse", "early"]).trim(), before);
    assert_eq!(
        git(&["cat-file", "tag", "v2"]).split("\n\n").last(),
        Some("a tag on a tag\n")
    );
    assert_eq!(git(&["rev-parse", "v2^{}"]), git(&["rev-parse", "light"]));
    let own = |args: &[&str]| anna.run("cflk", &[&["git", "law"], args].concat());
    as_promised(&old, &versions(own, &["HEAD"]), "law", true);
    assert_eq!(git(&["status", "--porcelain"]), "");

    push(&anna, &said);
    for place in ["law", "law/only.txt"] {
        assert_eq!(open_at_the_forge(&w, place), "");
    }
    // when the forge has cleaned up, nobody there can read a word of it
    let words = [
        "secret-words",
        "against the city",
        "draft-words",
        "only-words",
    ];
    assert!(words.iter().all(|t| holds(&w.all_the_forge_sees(), t)));
    w.git(&["-C", "forge.git", "gc", "-q", "--prune=now"]);
    assert!(!words.iter().any(|t| holds(&w.all_the_forge_sees(), t)));
    w.git(&["-C", "forge.git", "fsck", "--no-dangling"]);
    // here neither, after letting go and when git has cleaned up
    older(&anna, &["--clear"]);
    git(&[
        "fetch",
        "-q",
        "--prune",
        "origin",
        "+refs/tags/*:refs/tags/*",
    ]);
    git(&["reflog", "expire", "--expire=now", "--all"]);
    git(&["gc", "-q", "--prune=now"]);
    let all = git(&["cat-file", "--batch-all-objects", "--batch"]);
    assert!(!words.iter().any(|t| all.contains(t)));
    // and it is all there for whoever has the right to it
    let ben = w.person("ben");
    ben.run("cflk", &["open"]);
    let own = |args: &[&str]| ben.run("cflk", &[&["git", "law"], args].concat());
    as_promised(&old, &versions(own, &["HEAD"]), "law", true);
}

/// Until the push nothing has happened yet that could not be taken back, and also after it as long as nobody has let go.
#[test]
fn the_way_back() {
    let w = World::new();
    let anna = w.person("anna");
    locked(&anna);
    let refs = || anna.run("git", &["for-each-ref", "refs/heads", "refs/tags"]);
    anna.run("git", &["branch", "draft"]);
    let was = refs();
    let said = older(&anna, &["--yes"]);
    let new = refs();
    // twice: only once the first is over
    assert!(no_older(&anna, &["--clear"]).contains("the forge still has the old history"));
    assert!(
        older(&anna, &[]).contains("  git push"),
        "it shows the push once more"
    );
    assert_eq!(refs(), new);
    // not over something that came later
    anna.write("more.txt", "more\n");
    by(&anna, "Anna", "2024-05-01", "more");
    assert!(no_older(&anna, &["--back"]).contains("main has got something new since then"));
    anna.run("git", &["reset", "-q", "--keep", "HEAD~1"]);
    anna.run("git", &["branch", "-D", "draft"]); // deleted: it stays so
    older(&anna, &["--back"]);
    assert_eq!(
        refs(),
        was.lines()
            .filter(|l| !l.ends_with("draft"))
            .map(|l| l.to_string() + "\n")
            .collect::<String>()
    );
    // it is the ordinary history again, for the guard here and for that of others
    let ben = w.person("ben");
    ben.run("cflk", &["open"]);
    for p in [&anna, &ben] {
        p.run(
            "git",
            &[
                "push",
                "-q",
                "origin",
                &format!("HEAD:refs/heads/of-{}", p.name),
            ],
        );
    }
    w.git(&["-C", "forge.git", "update-ref", "-d", "refs/heads/of-ben"]);
    w.git(&["-C", "forge.git", "update-ref", "-d", "refs/heads/of-anna"]);
    // and again, to the same end
    assert_eq!(
        older(&anna, &["--yes"]).split("git push").nth(1),
        said.split("git push").nth(1)
    );
    // nothing comes twice into the locked history
    let all = inner(&anna, &["--no-merges"]);
    assert_eq!(
        all.iter().collect::<BTreeSet<_>>().len(),
        all.len(),
        "{all:?}"
    );
}

/// Git moves one branch after the other, so a death in between leaves some of them on the old history. And somebody may go on there before he gives the command again.
#[test]
fn a_branch_that_stayed_behind_goes_over_the_next_time() {
    let w = World::new();
    let anna = w.person("anna");
    let git = |args: &[&str]| anna.run("git", args);
    locked(&anna);
    git(&["branch", "draft"]);
    git(&["push", "-q", "origin", "draft"]);
    let old = git(&["rev-parse", "main"]);
    let old = old.trim();
    older(&anna, &["--yes"]);
    let new = git(&["rev-parse", "main"]);
    let kept = git(&["for-each-ref", "refs/cflk"]);
    for go_on in [false, true] {
        git(&["update-ref", "refs/heads/draft", old]);
        if go_on {
            git(&["switch", "-q", "draft"]);
            anna.write("on.txt", "on the old one\n");
            by(&anna, "Anna", "2024-06-01", "on the old one");
        }
        let no = no_older(&anna, &["--clear"]);
        assert!(no.contains("has not come to its end"), "{no}");
        let said = older(&anna, &[]);
        assert!(said.contains(": in draft.\n"), "{said}");
        let said = older(&anna, &["--yes"]);
        assert_eq!(git(&["rev-parse", "main"]), new);
        assert_eq!(git(&["log", "--oneline", "draft", "--", "law"]), "");
        for b in ["main", "draft"] {
            assert!(
                said.contains(&format!("/heads/{b}:refs/heads/{b}")),
                "{said}"
            );
        }
        let kept_now = git(&["for-each-ref", "refs/cflk"]);
        assert!(go_on || kept_now == kept, "{kept_now}");
    }
    assert_eq!(
        log(&anna, &["draft", "-1"]),
        ["Anna 2024-06-01 on the old one"]
    );
    // the push sends what was looked at, also when somebody has put something else into the branch meanwhile
    let said = older(&anna, &[]);
    git(&["update-ref", "refs/heads/main", old]);
    push(&anna, &said);
    assert_eq!(open_at_the_forge(&w, "law"), "");
    git(&["update-ref", "refs/heads/main", new.trim()]);
    older(&anna, &["--clear"]);
}

/// A word that it had another name at some time; and a single file; and one that was not locked before; and one with a strange name.
#[test]
fn another_name_a_file_and_what_is_not_locked_yet() {
    let w = World::new();
    let anna = w.person("anna");
    let git = |args: &[&str]| anna.run("git", args);
    anna.write("README.md", "open\n");
    anna.write("old/law.txt", "old-name-words\n");
    anna.write("a/b/pay.txt", "pay-words\n");
    let odd = "a/\u{e4} \"b\".txt"; // a tab, as in `ODD`, is refused for a place
    anna.write(odd, "odd-words\n");
    anna.write(&format!("old/{ODD}"), "odd\n");
    anna.write("a/*", "star-words\n");
    by(&anna, "Ada", "2022-01-01", "first");
    git(&["mv", "old", "law"]);
    by(&anna, "Ada", "2022-02-01", "another name");
    anna.write("law/law.txt", "new-name-words\n");
    anna.write("a/b/pay.txt", "pay-words more\n");
    by(&anna, "Ada", "2022-03-01", "both");
    git(&["push", "-q", "origin", "HEAD:main"]);

    // it is locked by the way
    let said = older(&anna, &[]);
    assert!(said.contains("law itself is locked first"), "{said}");
    assert!(!anna.has("law/.git"));
    // and nothing is left that somebody would have to commit
    let said = older(&anna, &["--yes"]);
    assert_eq!(git(&["status", "--porcelain"]), "");
    push(&anna, &said);
    assert_eq!(open_at_the_forge(&w, "law"), "");
    assert_ne!(open_at_the_forge(&w, "old"), "");
    assert!(no_older(&anna, &["--was", "old", "--yes"]).contains("--clear"));
    older(&anna, &["--clear"]);
    let said = older(&anna, &["--was", "old", "--yes"]);
    push(&anna, &said);
    older(&anna, &["--clear"]);
    assert_eq!(open_at_the_forge(&w, "old"), "");
    let all = anna.run("cflk", &["git", "law", "log", "--format=%s", "--no-merges"]);
    for one in ["first", "another name", "both"] {
        assert!(all.lines().any(|l| l == one), "{one}: {all}");
    }

    // a file, with the folder around it that holds nothing else
    for place in ["a/b/pay.txt", odd, "a/*"] {
        let said = anna.run("cflk", &["lock", "--older", place, "--yes"]);
        push(&anna, &said);
        anna.run("cflk", &["lock", "--older", place, "--clear"]);
    }
    let left = w.git(&["-C", "forge.git", "ls-tree", "-r", "--name-only", "main"]);
    assert_eq!(left, "README.md\n");
    assert_eq!(open_at_the_forge(&w, "a"), "");
    let own = anna.run("cflk", &["git", "a/b/pay.txt", "log", "-p", "--format=%s"]);
    assert!(
        own.contains("+pay-words more") && own.contains("+pay-words\n"),
        "{own}"
    );
    // whichever was first and whichever last: nobody can bring the old history of any of them
    let guard = |place: &str| {
        let no = anna.fails("git", &["push", "-q", "origin", "gone:refs/heads/gone"]);
        assert!(no.contains(place), "{place}: {no}");
    };
    let ben = w.person("ben");
    ben.run("cflk", &["open"]);
    assert_eq!(ben.read("a/b/pay.txt"), "pay-words more\n");
    let log = git(&["reflog", "--format=%H", "main"]);
    let first = log
        .lines()
        .find(|id| git(&["log", "--format=%s", id, "--", "a/b/pay.txt"]).contains("both"));
    git(&["branch", "gone", first.unwrap()]);
    guard("a/b/pay.txt");
}

/// What lies in it with a lock of its own has a key of its own: whoever may open the outer one must not find it in there.
#[test]
fn what_is_locked_in_it_goes_first() {
    let w = World::new();
    let anna = w.person("anna");
    two_years(&anna);
    anna.run("git", &["push", "-q", "origin", "HEAD:main"]);
    anna.run("cflk", &["lock", "law/court", "law"]);
    by(&anna, "Anna", "2024-01-01", "locked");
    let no = no_older(&anna, &["--yes"]);
    assert!(no.contains("`cflk lock --older law/court`"), "{no}");
    let court = anna.run("cflk", &["lock", "--older", "law/court", "--yes"]);
    push(&anna, &court);
    push(&anna, &older(&anna, &["--yes"]));
    let all = anna.run("cflk", &["git", "law", "log", "--name-only", "--format="]);
    assert!(
        all.contains("contract.txt") && !all.contains("court"),
        "{all}"
    );
    let all = anna.run("cflk", &["git", "law/court", "log", "-p", "--format=%an"]);
    assert!(
        all.contains("Ada") && all.contains("against the city"),
        "{all}"
    );
    assert_eq!(open_at_the_forge(&w, "law"), "");
}

/// Something else once stood at this place. That is no older version of a folder.
#[test]
fn a_place_that_was_of_another_kind() {
    let w = World::new();
    let anna = w.person("anna");
    anna.write("law", "a file\n");
    by(&anna, "Ada", "2022-01-01", "a file");
    anna.run("git", &["rm", "-q", "law"]);
    anna.write("law/a.txt", "a\n");
    by(&anna, "Ada", "2022-02-01", "a folder");
    anna.run("git", &["push", "-q", "origin", "HEAD:main"]);
    anna.run("cflk", &["lock", "law"]);
    by(&anna, "Anna", "2024-01-01", "locked");
    let no = no_older(&anna, &["--yes"]);
    assert!(
        no.contains("was not a folder in every version") && no.contains("2022-01-01"),
        "{no}"
    );
}

/// An ordinary folder again: from then on its versions belong into the open history. And locked once more it can have older ones again.
#[test]
fn unlocked_again() {
    let w = World::new();
    let anna = w.person("anna");
    locked(&anna);
    push(&anna, &older(&anna, &["--yes"]));
    let id = anna.id("law");
    anna.run("cflk", &["unlock", "law"]);
    // a last word about the history that is kept here is still possible
    older(&anna, &["--clear"]);
    by(&anna, "Anna", "2024-02-01", "an ordinary one again");
    anna.run("git", &["push", "-q"]);
    assert_ne!(open_at_the_forge(&w, "law"), "");
    anna.write("law/contract.txt", "five\n");
    by(&anna, "Anna", "2024-03-01", "five");
    let said = older(&anna, &["--yes"]);
    assert!(said.contains("2 version(s)"), "{said}");
    push(&anna, &said);
    assert_ne!(anna.id("law"), id);
    assert_eq!(open_at_the_forge(&w, "law"), "");
    assert_eq!(
        inner(&anna, &["--no-merges", "-2"])[1],
        "Anna 2024-03-01 five"
    );
}

/// Big files of that time go along as big ones, wherever they lie. One that nobody has any more is named before anything is changed.
#[test]
fn big_files_go_along() {
    if !lfs_is_here() {
        return;
    }
    let w = World::new();
    let anna = w.person("anna");
    // not to be packed smaller, as films are
    let film = |n: u32| -> Vec<u8> {
        let byte = |k: u32| (k.wrapping_mul(2_654_435_761).wrapping_add(n) >> 13) as u8;
        (0..1_100_000).map(byte).collect()
    };
    anna.run("git", &["lfs", "install", "--local"]);
    anna.write(
        ".gitattributes",
        "*.mkv filter=lfs diff=lfs merge=lfs -text\n",
    );
    anna.write("law/a.mkv", film(1));
    anna.write("law/b.mkv", film(2));
    by(&anna, "Ada", "2022-01-01", "films");
    anna.write("law/a.mkv", film(3));
    anna.write("law/text.txt", "text\n");
    by(&anna, "Ada", "2022-02-01", "another one");
    std::fs::remove_file(anna.repo.join("law/b.mkv")).unwrap();
    by(&anna, "Ada", "2022-03-01", "one is gone");
    anna.run("git", &["push", "-q", "origin", "HEAD:main"]);
    // Ben has only the newest ones here, the others are at the forge
    let ben = w.person("ben");
    ben.run("git", &["lfs", "install", "--local"]);
    ben.run("cflk", &["lock", "law"]);
    by(&ben, "Ben", "2024-01-01", "locked");
    ben.run("git", &["push", "-q"]);
    let there = w.forge().join("lfs/objects");
    let first = files(&there)
        .into_iter()
        .find(|f| std::fs::read(f).unwrap() == film(2))
        .unwrap();
    let aside = w.dir.path().join("aside");
    std::fs::rename(&first, &aside).unwrap();
    let was = ben.run("git", &["for-each-ref", "refs/heads"]);
    let no = no_older(&ben, &["--yes"]);
    assert!(no.contains("b.mkv"), "{no}");
    assert_eq!(ben.run("git", &["for-each-ref", "refs/heads"]), was);
    std::fs::rename(&aside, &first).unwrap();
    let said = older(&ben, &["--yes"]);
    assert!(said.contains("3 big file(s)"), "{said}");
    push(&ben, &said);
    // the open ones may be cleared away at the forge now
    for f in files(&there) {
        if [1, 2, 3].map(film).contains(&std::fs::read(&f).unwrap()) {
            std::fs::remove_file(f).unwrap();
        }
    }
    let cleo = w.person("cleo");
    cleo.run("cflk", &["open"]);
    assert!(std::fs::read(cleo.repo.join("law/a.mkv")).unwrap() == film(3));
    // In those days the rule for big files stood outside of the folder. So when a whole old version is laid out it has only the notes, as `git show` has them.
    let first = cleo.run(
        "cflk",
        &[
            "git",
            "law",
            "log",
            "--format=%H",
            "--diff-filter=A",
            "--",
            "b.mkv",
        ],
    );
    let first = first.trim();
    let show = format!("cflk git law show {first}:b.mkv | cflk git law lfs smudge > law/old.mkv");
    cleo.run("sh", &["-c", &show]);
    // or by the rule that the newest one has for this ending
    let from = format!("--source={first}");
    cleo.run("cflk", &["git", "law", "restore", &from, "a.mkv"]);
    for (name, n) in [("a", 1), ("old", 2)] {
        let has = std::fs::read(cleo.repo.join(format!("law/{name}.mkv"))).unwrap();
        assert!(has == film(n), "{name}: {} bytes", has.len());
    }
}

/// Killed between any two steps: nothing is lost, and the same command brings it to its end.
#[test]
fn killed_at_every_step() {
    let w = World::new();
    let anna = w.person("anna");
    two_years(&anna);
    anna.run("git", &["branch", "draft"]);
    anna.run(
        "git",
        &["push", "-q", "origin", "HEAD:main", "HEAD~1:refs/heads/far"],
    );
    let ben = w.person("ben");
    let args = ["lock", "--older", "law", "--yes"];
    let names = [
        "refs/heads/main",
        "refs/heads/draft",
        "refs/remotes/origin/far",
    ];
    let git = |p: &Person, names: &[&str]| versions(|args| p.run("git", args), names);
    let old = git(&anna, &names);
    let one = |n: &usize| {
        let when = format!("step {n}");
        let [p, _] = twins(&w, [&anna, &ben]);
        let died = dies_at(&p, *n, &args);
        // nothing is gone: the branches are the old ones or the new ones, all of them
        let now = p.run("git", &["for-each-ref", "refs/heads"]);
        assert_eq!(now.lines().count(), 2, "{when}: {now}");
        assert!(
            now.lines().map(|l| &l[..40]).collect::<BTreeSet<_>>().len() == 1,
            "{when}: {now}"
        );
        assert_eq!(p.read("law/court/file.txt"), "against the city\n", "{when}");
        if died {
            // whatever somebody does then, the way back is open, too
            let o = p.command("cflk", &args).output().unwrap();
            let no = String::from_utf8_lossy(&o.stderr).into_owned();
            assert!(o.status.success() || no.contains("--clear"), "{when}: {no}");
        }
        let said = older(&p, &[]);
        assert!(said.contains("git push"), "{when}: {said}");
        push(&p, &said);
        let there = |args: &[&str]| p.run("git", args);
        as_promised(
            &old,
            &versions(there, &["main", "draft", "origin/far"]),
            "law",
            false,
        );
        let own = |args: &[&str]| p.run("cflk", &[&["git", "law"], args].concat());
        let own = versions(own, &["HEAD"]);
        as_promised(&old, &own, "law", true);
        older(&p, &["--clear"]);
        let left = p.run("git", &["for-each-ref", "refs/cflk"]);
        assert_eq!(left, "", "{when}");
        let home = files(&p.repo.join(".git/cflk"));
        assert!(
            !home.iter().any(|f| f.to_string_lossy().contains("/tmp-")),
            "{when}"
        );
        std::fs::remove_dir_all(p.home.parent().unwrap()).unwrap();
        died
    };
    let mut n = 1;
    loop {
        let some: Vec<usize> = (n..n + 8).collect();
        let done = cflk::side_by_side(&some, one);
        n += 8;
        if done.contains(&false) {
            assert!(n > 9, "it does not die");
            break;
        }
    }
    println!("{n} steps at most");
}

/// Commits as many as wanted, in one stream for git: 40 folders with 25 files each beside `law`, which a commit in twenty changes; now and then a branch that is merged.
fn a_large_one(p: &Person, commits: usize) {
    use std::{fmt::Write as _, io::Write as _};
    let (mut dice, mut all, mut mark) = (Dice::new(7), String::new(), 0);
    let mut commit = |from: &[usize], files: &[(String, String)]| {
        mark += 1;
        let day = 1_500_000_000 + mark * 1000;
        let who = format!("Ada <ada@example.invalid> {day} +0100");
        let text = format!("change {mark}\n\nWhy it had to be.\n");
        let _ = write!(
            all,
            "commit refs/heads/main\nmark :{mark}\nauthor {who}\ncommitter {who}\ndata {}\n{text}",
            text.len()
        );
        for (k, f) in from.iter().enumerate() {
            let _ = writeln!(all, "{} :{f}", if k == 0 { "from" } else { "merge" });
        }
        for (name, text) in files {
            let _ = writeln!(all, "M 100644 inline {name}\ndata {}\n{text}", text.len());
        }
        mark
    };
    let first = (0..1000).map(|k| {
        (
            format!("part-{}/file-{}.txt", k / 25, k % 25),
            format!("{k}\n"),
        )
    });
    let law = (0..200).map(|k| {
        (
            format!("law/{}/case-{k}.txt", k % 10),
            format!("case {k}\n"),
        )
    });
    let mut tip = commit(&[], &first.chain(law).collect::<Vec<_>>());
    while tip < commits {
        let mut one = |k: usize| match dice.next(20) {
            0 => (
                format!("law/{}/case-{}.txt", k % 10, dice.next(20) * 10 + k % 10),
                format!("version {k}\n"),
            ),
            _ => (
                format!("part-{}/file-{}.txt", dice.next(40), dice.next(25)),
                format!("version {k}\n"),
            ),
        };
        let (a, b) = (one(tip), one(tip + 1));
        let side = commit(&[tip], &[a]);
        tip = match side % 10 {
            0 => {
                let own = commit(&[tip], std::slice::from_ref(&b));
                commit(&[own, side], &[b])
            }
            _ => side,
        };
    }
    all.push_str("done\n");
    let mut c = p.command("git", &["fast-import", "--quiet", "--force", "--done"]);
    let mut c = c.stdin(std::process::Stdio::piped()).spawn().unwrap();
    c.stdin.take().unwrap().write_all(all.as_bytes()).unwrap();
    assert!(c.wait().unwrap().success());
    p.run("git", &["reset", "-q", "--hard", "main"]);
}

/// `cargo test --release --test older -- --ignored --nocapture fast`: how long it takes in a large repository.
#[test]
#[ignore]
fn fast_in_a_large_repository() {
    let n = std::env::var("CFLK_COMMITS").map_or(50_000, |n| n.parse().unwrap());
    let w = World::new();
    let anna = w.person("anna");
    let timed = |what: &str, args: &[&str]| {
        let (begun, program) = (std::time::Instant::now(), args[0]);
        let said = anna.run(program, &args[1..]);
        println!("{what}: {:.1} s", begun.elapsed().as_secs_f32());
        said
    };
    a_large_one(&anna, n);
    anna.run("git", &["push", "-q", "origin", "main"]);
    timed("cflk lock law", &["cflk", "lock", "law"]);
    anna.run("git", &["commit", "-qm", "law is locked"]);
    println!(
        "{}",
        timed("only shown", &["cflk", "lock", "--older", "law"])
    );
    let said = timed("done", &["cflk", "lock", "--older", "law", "--yes"]);
    println!("{said}");
    let begun = std::time::Instant::now();
    push(&anna, &said);
    println!("the push: {:.1} s", begun.elapsed().as_secs_f32());
    // what the guard adds to every later push
    anna.write("README.md", "more\n");
    by(&anna, "Anna", "2027-01-01", "more");
    timed("a later push", &["git", "push", "-q"]);
    anna.write("README.md", "more and more\n");
    by(&anna, "Anna", "2027-01-02", "more and more");
    timed(
        "the same without the guard",
        &["git", "push", "-q", "--no-verify"],
    );
    let size = |dir: &str| anna.run("du", &["-sm", dir]);
    println!("{}{}", size(".git/objects"), size(".git/cflk"));
}
