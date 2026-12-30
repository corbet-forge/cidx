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

/// The same, and `side` beside it, which has nothing to do with it, and two others who have all of this.
fn locked_for_three(w: &World) -> (Person<'_>, Person<'_>, Person<'_>) {
    let anna = w.person("anna");
    locked(&anna);
    anna.run("git", &["switch", "-q", "--orphan", "side"]);
    anna.write("side.txt", "beside\n");
    by(&anna, "Anna", "2024-01-02", "beside");
    anna.run("git", &["push", "-q", "-u", "origin", "side"]);
    anna.run("git", &["switch", "-q", "main"]);
    anna.run("cflk", &["open"]);
    let others = ["ben", "cleo"].map(|name| {
        let p = w.person(name);
        p.run("cflk", &["open"]);
        p.run("git", &["branch", "-q", "side", "origin/side"]);
        p
    });
    let [ben, cleo] = others;
    (anna, ben, cleo)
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
    assert!(no_older(&anna, &["--clear"]).contains("something new on top of it"));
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
    // Anna may let go of the old one now, and has what is new. Not while a branch here still has it: her guard would not know that history any more when that one is pushed.
    anna.run("git", &["pull", "-q", "--ff-only"]);
    let old = ben.run("git", &["rev-parse", "old"]);
    let old = [ben.repo.to_str().unwrap(), old.trim()];
    anna.run("git", &[&["fetch", "-q", "--no-tags"], &old[..]].concat());
    anna.run("git", &["branch", "left", "FETCH_HEAD"]);
    assert!(no_older(&anna, &["--clear"]).contains("the old history is still in left"));
    anna.run("git", &["branch", "-qD", "left"]);
    // nor when it cannot be told what the forge says
    let dir = bad_git(
        &anna,
        "ls-remote",
        "echo 'warning: a new version of me'; exit 0",
    );
    let (done, said) = with_bad_git(&anna, &dir, &["lock", "--older", "law", "--clear"]);
    assert!(
        !done && said.contains("the forge does not say what it has"),
        "{said}"
    );
    assert_ne!(anna.run("git", &["for-each-ref", "refs/cflk/before"]), "");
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

/// Ben has not fetched since: his computer still remembers the old history at the forge, and by that memory nothing in it is new there. Git asks him nothing either: for a
/// new branch or tag there is nothing at the forge that it would not go on from.
#[test]
fn the_old_history_does_not_come_back_by_a_new_branch_of_somebody_who_has_not_heard() {
    for heard in [true, false] {
        let w = World::new();
        let (anna, ben, cleo) = locked_for_three(&w);
        let said = older(&anna, &["--yes"]);
        push(&anna, &said);
        assert_eq!(open_at_the_forge(&w, "law"), "");
        let told = |no: String| {
            assert!(
                no.contains("the old history") && no.contains("reset --keep"),
                "{heard}: {no}"
            );
            assert_eq!(open_at_the_forge(&w, "law"), "", "{heard}");
        };
        if heard {
            ben.run("cflk", &["open"]); // the folder's newest state, and with it what the old history is; git's branches stay
        }
        ben.run("git", &["tag", "of-ben"]);
        let ways: [&[&str]; 5] = [
            &["HEAD:refs/heads/new"],
            &["of-ben"],
            &["--tags"],
            &["--force", "HEAD:main"],
            &["HEAD:refs/heads/one", "side:refs/heads/two"],
        ];
        for how in ways {
            told(ben.fails("git", &[&["push", "-q", "origin"], how].concat()));
        }
        // by its address alone, and into a branch that has nothing of that history and is well known here
        let address = ben.run("git", &["remote", "get-url", "origin"]);
        let no = ben.fails(
            "git",
            &["push", "-q", address.trim(), "HEAD:refs/heads/new"],
        );
        assert!(no.contains("old history"), "{no}");
        ben.run("git", &["switch", "-q", "side"]);
        ben.run(
            "git",
            &[
                "merge",
                "-q",
                "--no-edit",
                "--allow-unrelated-histories",
                "main",
            ],
        );
        told(ben.fails("git", &["push", "-q", "origin", "side"]));

        without_keys(&cleo, &["push", "-q", "origin", "HEAD:refs/heads/new"]);
        assert_eq!(open_at_the_forge(&w, "law"), "");

        // He goes over, as he was told, and everything goes out again.
        ben.run("git", &["fetch", "-q"]);
        for b in ["main", "side"] {
            ben.run("git", &["switch", "-q", b]);
            ben.run("git", &["reset", "-q", "--keep", &format!("origin/{b}")]);
        }
        ben.write("ben.txt", "of Ben\n");
        by(&ben, "Ben", "2024-05-01", "something of Ben");
        ben.run(
            "git",
            &["push", "-q", "origin", "HEAD:refs/heads/new", "side"],
        );
        assert_eq!(open_at_the_forge(&w, "law"), "");
    }
}

/// The same on a computer where the guard looks at every clone, in one in which nothing is open.
#[test]
fn nor_out_of_a_clone_in_which_nothing_is_open() {
    let w = World::new();
    let (anna, ben, _) = locked_for_three(&w);
    everywhere(&ben);
    let repo = ben.home.join("another");
    let address = ben.run("git", &["remote", "get-url", "origin"]);
    ben.run(
        "git",
        &["clone", "-q", address.trim(), repo.to_str().unwrap()],
    );
    let there = Person {
        world: &w,
        name: ben.name.clone(),
        home: ben.home.clone(),
        repo,
        more: vec![],
    };
    let said = older(&anna, &["--yes"]);
    push(&anna, &said);
    let no = there.fails("git", &["push", "-q", "origin", "HEAD:refs/heads/new"]);
    assert!(no.contains("this has the old history in it"), "{no}");
    assert_eq!(open_at_the_forge(&w, "law"), "");
}

/// The key server does not answer, and at the forge something locked has a state that was never read here. What is told by that is told in no other way, so nothing goes out.
fn without_keys(p: &Person, push: &[&str]) {
    let mut c = p.command("git", push);
    for name in ["BAO_ADDR", "VAULT_ADDR"] {
        c.env(name, "http://127.0.0.1:9");
    }
    let o = c.output().unwrap();
    let no = String::from_utf8_lossy(&o.stderr);
    assert!(
        !o.status.success() && no.contains("cannot be read here at this moment"),
        "{push:?}: {no}"
    );
}

/// The folder had another name while it stood openly, and what was in it then is in no file any more. Somebody who has not heard of its new history does not know the name either: only
/// the folder's newest state tells it.
#[test]
fn a_name_from_before_does_not_come_back_from_somebody_who_never_knew_it() {
    let w = World::new();
    let anna = w.person("anna");
    let git = |args: &[&str]| anna.run("git", args);
    anna.write("README.md", "open\n");
    by(&anna, "Ada", "2022-01-01", "first");
    anna.write("old/law.txt", "old-name-words\n");
    by(&anna, "Ada", "2022-02-01", "a law");
    anna.write("README.md", "open, more\n");
    by(&anna, "Ada", "2022-03-01", "readme");
    std::fs::rename(anna.repo.join("old"), anna.repo.join("law")).unwrap();
    anna.write("law/law.txt", "new-name-words\n");
    anna.run("cflk", &["lock", "law"]);
    by(&anna, "Anna", "2024-01-01", "law is locked");
    git(&["push", "-q", "origin", "HEAD:main"]);
    git(&["switch", "-q", "--orphan", "side"]);
    anna.write("side.txt", "beside\n");
    by(&anna, "Anna", "2024-01-02", "beside");
    git(&["push", "-q", "origin", "side"]);
    git(&["switch", "-q", "main"]);
    anna.run("cflk", &["open"]);
    let ben = w.person("ben");
    ben.run("cflk", &["open"]);
    let said = older(&anna, &["--was", "old", "--yes"]);
    push(&anna, &said);
    assert_eq!(open_at_the_forge(&w, "old"), "");

    // By its address alone it is asked too, and into a branch that is well known here: what goes there is only remembered to be at the forge.
    ben.run("git", &["switch", "-q", "side"]);
    let join = ["--no-edit", "--allow-unrelated-histories", "main"];
    ben.run("git", &[&["merge", "-q"], &join[..]].concat());
    let address = ben.run("git", &["remote", "get-url", "origin"]);
    let ways: [&[&str]; 4] = [
        &["origin", "main:refs/heads/new"],
        &["origin", "side"],
        &[address.trim(), "main:refs/heads/new"],
        &[address.trim(), "side"],
    ];
    for how in ways {
        without_keys(&ben, &[&["push", "-q"], how].concat());
        assert_eq!(open_at_the_forge(&w, "old"), "", "{how:?}");
    }
    // Each time as somebody who has not heard: what was read once is known from then on.
    let at = ben.repo.join(".git/cflk").join(anna.id("law"));
    let kept = ben.home.join("kept");
    let copy = |from: &std::path::Path, to: &std::path::Path| {
        let _ = std::fs::remove_dir_all(to);
        let (from, to) = (from.to_str().unwrap(), to.to_str().unwrap());
        ben.run("cp", &["-a", from, to]);
    };
    copy(&at, &kept);
    for how in ways {
        copy(&kept, &at);
        let no = ben.fails("git", &[&["push", "-q"], how].concat());
        assert!(
            no.contains("this has the old history in it"),
            "{how:?}: {no}"
        );
        assert_eq!(open_at_the_forge(&w, "old"), "", "{how:?}");
    }

    // Then he gets the new history with plain git, and that says nothing about what is locked. From then on all is new in what this computer remembers of `main`, also when he
    // fetches only that one; and what was taken out goes on lying in his own.
    ben.run("git", &["switch", "-q", "main"]);
    let main = ben.run("git", &["rev-parse", "main"]);
    let seen = ben.run("git", &["rev-parse", "origin/main"]);
    for fetch in [&["fetch", "-q"][..], &["fetch", "-q", "origin", "main"]] {
        for join in [&["merge", "-q", "--no-edit"][..], &["rebase", "-q"]] {
            copy(&kept, &at);
            for (name, was) in [("refs/remotes/origin/main", &seen), ("HEAD", &main)] {
                ben.run("git", &["update-ref", name, was.trim()]);
            }
            ben.run("git", &["reset", "-q", "--hard"]);
            ben.run("git", fetch);
            ben.run("git", &[join, &["origin/main"]].concat());
            let new = ["log", "--oneline", "origin/main..", "--", "old"];
            assert!(!ben.run("git", &new).is_empty(), "{fetch:?} {join:?}");
            // by a rebase they are other commits, and it is the content that tells it
            let no = ben.fails("git", &["push", "-q", "origin", "main"]);
            assert!(
                no.contains("nothing was pushed"),
                "{fetch:?} {join:?}: {no}"
            );
            assert_eq!(open_at_the_forge(&w, "old"), "", "{fetch:?} {join:?}");
        }
    }
}

/// Somebody works in the repository and knows one of the locked folders. Then somebody else locks another one, and he hears nothing of it: `git` does not say it, and he has not
/// said `cflk open` since. At his place all of that still lies openly.
#[test]
fn what_is_locked_by_somebody_else_meanwhile_does_not_come_back_either() {
    let w = World::new();
    let anna = w.person("anna");
    two_years(&anna);
    anna.run("git", &["push", "-q", "origin", "HEAD:main"]);
    anna.write("own/a.txt", "mine\n");
    anna.run("cflk", &["lock", "own"]);
    let [ben, dora] = ["ben", "dora"].map(|n| w.person(n));
    for p in [&ben, &dora] {
        p.run("cflk", &["open"]);
        p.write(&format!("{}.txt", p.name), "open to everybody\n");
        by(p, &p.name, "2023-03-01", "one that is not sent yet");
    }
    let old = ben.run("git", &["rev-parse", "HEAD"]);
    let old = old.trim();
    // what he is working at in that moment
    ben.write("law/contract.txt", "words of a new contract\n");
    by(&ben, "Ben", "2023-03-02", "contract");

    anna.run("cflk", &["lock", "law"]);
    by(&anna, "Anna", "2024-01-01", "law is locked");
    anna.run("git", &["push", "-q"]);
    let to_main = ["push", "-q", "origin", "HEAD:main"];
    let pull = ["pull", "-q", "--no-rebase", "--no-edit"];
    ben.fails("git", &pull);
    let both = ben.run("git", &["ls-files", "-u"]);
    assert!(both.contains("law/contract.txt"), "{both}");
    by(&ben, "Ben", "2024-01-02", "both, and mine stays");
    let no = ben.fails("git", &to_main);
    let why = "law/contract.txt lies in law, which somebody else has locked";
    assert!(no.contains(why), "{no}");
    // The same when his login has just run out, and somebody renews it in that moment: the key server refuses `law`, which is asked for first, and opens his own folder.
    w.keys.lock().unwrap().next = vec![403];
    let no = ben.fails("git", &to_main);
    assert!(no.contains(why), "{no}");
    assert!(!holds(&w.all_the_forge_sees(), "new contract"));
    // nothing of that is in this one, and the forge has the old history itself: it goes
    ben.run(
        "git",
        &["push", "-q", "origin", &format!("{old}:refs/heads/topic")],
    );
    ben.run("git", &["push", "-q", "origin", ":topic"]);

    let said = older(&anna, &["--yes"]);
    push(&anna, &said);
    assert_eq!(open_at_the_forge(&w, "law"), "");
    let id = format!("cflk-{}", anna.id("law"));
    for (p, may) in [(&ben, true), (&dora, false)] {
        if !may {
            // who has no right to it is not told what it is, and can go on working
            let mut keys = w.keys.lock().unwrap();
            keys.refused.insert((p.name.clone(), id.clone()));
        }
        if may {
            p.run("git", &["reset", "-q", "--hard", old]);
            p.run("git", &pull);
            let no = p.fails("git", &to_main);
            assert!(no.contains("this has the old history in it"), "{no}");
            assert!(no.contains("in which law stands openly"), "{no}");
            assert_eq!(open_at_the_forge(&w, "law"), "");
        }
        p.run("git", &["fetch", "-q"]);
        p.run("git", &["reset", "-q", "--hard", "origin/main"]);
        p.write("more.txt", &p.name);
        by(p, &p.name, "2024-02-01", "goes on");
        w.keys.lock().unwrap().off = true;
        let no = p.fails("git", &to_main);
        let why = "somebody else has locked something in this repository; it cannot be read";
        assert!(no.contains(why), "{no}");
        w.keys.lock().unwrap().off = false;
        // With a login that has run out it says the same to both of them as it says to Dora about this one folder.
        w.keys.lock().unwrap().holds = Some(1);
        let mut c = p.command("git", &to_main);
        let o = c.env("BAO_TOKEN", format!("{}@1", p.name)).output();
        let o = o.unwrap();
        let no = String::from_utf8_lossy(&o.stderr);
        let why = "the key server opens nothing for you at this moment";
        assert!(!o.status.success() && no.contains(why), "{no}");
        w.keys.lock().unwrap().holds = None;
        p.run("git", &to_main);
    }
    assert_eq!(open_at_the_forge(&w, "law"), "");
}

/// He has only another folder open. A `git rebase` and a `git cherry-pick` make the old commits anew, with other numbers, and what lay in them he cannot compare with anything. So
/// it is the place that tells it: the one where it lay openly, which is not where it lies now.
#[test]
fn a_place_from_before_does_not_come_back_in_a_commit_made_anew() {
    for renamed_before in [true, false] {
        let w = World::new();
        let anna = w.person("anna");
        // nothing may be locked under this name, and it had it all the same
        let place = if renamed_before { "git~old" } else { "law" };
        anna.write("README.md", "open\n");
        by(&anna, "Ada", "2022-01-01", "first");
        anna.write(&format!("{place}/law.txt"), "words of the law\n");
        by(&anna, "Ada", "2022-02-01", "a law");
        let law = anna.run("git", &["rev-parse", "HEAD"]);
        anna.write("README.md", "open, more\n");
        by(&anna, "Ada", "2022-03-01", "readme");
        anna.run("git", &["push", "-q", "-u", "origin", "HEAD:main"]);
        anna.write("own/a.txt", "mine\n");
        anna.run("cflk", &["lock", "own"]);
        let ben = w.person("ben");
        ben.run("cflk", &["open"]);

        if renamed_before {
            anna.run("git", &["mv", place, "law"]);
        }
        anna.run("cflk", &["lock", "law"]);
        by(&anna, "Anna", "2024-01-01", "law is locked");
        anna.run("git", &["push", "-q"]);
        let was: &[&str] = if renamed_before {
            &["--was", place, "--yes"]
        } else {
            &["--yes"]
        };
        let said = older(&anna, was);
        push(&anna, &said);
        if !renamed_before {
            anna.run("cflk", &["move", "law", "contracts"]);
        }
        assert_eq!(open_at_the_forge(&w, place), "");

        ben.run("git", &["fetch", "-q"]);
        let refused = |why: &str| {
            assert!(ben.has(&format!("{place}/law.txt")));
            let no = ben.fails("git", &["push", "-q", "origin", "HEAD:main"]);
            assert!(no.contains(why), "{no}");
            assert_eq!(open_at_the_forge(&w, place), "");
        };
        let by_place = format!("{place}/law.txt lies in {place}: what stood openly there is");
        ben.run("git", &["rebase", "-q", "origin/main"]);
        refused(&by_place);
        ben.run("git", &["reset", "-q", "--hard", "origin/main"]);
        ben.run("git", &["cherry-pick", law.trim()]);
        refused(&by_place);
        // With the folder open here it is the content that tells it, and the old place is as free as any other.
        ben.run("cflk", &["open"]);
        refused("law.txt has the same content as a file in");
        ben.run("git", &["reset", "-q", "--hard", "origin/main"]);
        ben.write(&format!("{place}/plan.txt"), "a plan of Ben\n");
        if renamed_before {
            by(&ben, "Ben", "2024-02-01", "a plan");
            ben.run("git", &["push", "-q", "origin", "HEAD:main"]);
        }
    }
}

/// Two folders, one after the other. What came in the place of the first one's old history still holds the second one openly. At the forge the head of the first one goes on calling
/// that clean, until somebody saves it.
#[test]
fn what_is_clean_for_one_folder_is_not_for_the_next() {
    for heard in [true, false] {
        let w = World::new();
        let anna = w.person("anna");
        anna.write("README.md", "open\n");
        by(&anna, "Ada", "2022-01-01", "first");
        anna.write("law/a.txt", "words of the law\n");
        anna.write("tax/b.txt", "words about taxes\n");
        by(&anna, "Ada", "2022-02-01", "both");
        anna.write("README.md", "open, more\n");
        by(&anna, "Ada", "2022-03-01", "readme");
        anna.run("git", &["push", "-q", "-u", "origin", "HEAD:main"]);
        let lock = |place: &str| {
            anna.run("cflk", &["lock", place]);
            by(&anna, "Anna", "2024-01-01", &format!("{place} is locked"));
            anna.run("git", &["push", "-q"]);
        };
        let take_out = |place: &str| {
            let said = anna.run("cflk", &["lock", "--older", place, "--yes"]);
            push(&anna, &said);
            assert_eq!(open_at_the_forge(&w, place), "");
        };
        lock("law");
        take_out("law");
        let ben = w.person("ben");
        ben.run("cflk", &["open"]);
        lock("tax");
        if heard {
            ben.run("git", &["pull", "-q"]);
            ben.run("cflk", &["open"]);
        }
        take_out("tax");
        ben.run("git", &["fetch", "-q"]);
        ben.run("git", &["rebase", "-q", "origin/main"]);
        let new = ["log", "--oneline", "origin/main..", "--", "tax"];
        assert!(!ben.run("git", &new).is_empty());
        let no = ben.fails("git", &["push", "-q", "origin", "HEAD:main"]);
        let why = if heard { "is locked" } else { "has locked" };
        assert!(no.contains("tax/b.txt lies in tax, which"), "{no}");
        assert!(no.contains(why), "{no}");
        assert_eq!(open_at_the_forge(&w, "tax"), "");
    }
}

/// A licence lay in the folder and beside it too, in all its versions. What came in the place of the old history has nothing new in it for the forge, however that is named in the push.
#[test]
fn what_always_lay_beside_it_too_goes_out_again() {
    let w = World::new();
    let anna = w.person("anna");
    for (n, day) in ["2022-01-01", "2022-02-01", "2022-03-01"]
        .iter()
        .enumerate()
    {
        for name in ["LICENCE.txt", "law/LICENCE.txt"] {
            anna.write(name, format!("words of the licence, {n}\n"));
        }
        by(&anna, "Ada", day, "licence");
    }
    anna.run("git", &["push", "-q", "-u", "origin", "HEAD:main"]);
    anna.run("cflk", &["lock", "law"]);
    by(&anna, "Anna", "2024-01-01", "law is locked");
    anna.run("git", &["push", "-q"]);
    let said = older(&anna, &["--yes"]);
    let was = w.git(&["-C", "forge.git", "rev-parse", "main"]);
    let address = anna.run("git", &["remote", "get-url", "origin"]);
    let address = address.trim();
    let other = address.replace("/forge.git", "/./forge.git");
    assert_ne!(other, address);
    let by_address = said.replace("    origin \\\n", &format!("    {address} \\\n"));
    assert_ne!(by_address, said);
    // by its name; with an address of its own for a push; by the address alone
    for (said, own) in [(&said, None), (&said, Some(&other)), (&by_address, None)] {
        w.git(&[
            "-C",
            "forge.git",
            "update-ref",
            "refs/heads/main",
            was.trim(),
        ]);
        assert_ne!(open_at_the_forge(&w, "law"), "");
        if let Some(own) = own {
            anna.run("git", &["config", "remote.origin.pushurl", own]);
        }
        push(&anna, said);
        assert_eq!(open_at_the_forge(&w, "law"), "");
        if own.is_some() {
            anna.run("git", &["config", "--unset", "remote.origin.pushurl"]);
        }
    }
}

/// Forges have copies of themselves, and these may lag behind. This one says that there is something new, and when that is fetched another one answers that has not heard of it.
#[test]
fn a_forge_that_shows_the_old_state_a_moment_later() {
    let w = World::new();
    let (anna, ben, _) = locked_for_three(&w);
    let dir = w.dir.path().to_str().unwrap();
    ben.run(
        "cp",
        &[
            "-a",
            &format!("{dir}/forge.git"),
            &format!("{dir}/lagging.git"),
        ],
    );
    let said = older(&anna, &["--yes"]);
    push(&anna, &said);
    let answers = format!(
        "f() {{ if [ -e {dir}/asked ]; then git-upload-pack {dir}/lagging.git; else touch {dir}/asked; git-upload-pack \"$1\"; fi; }}; f"
    );
    ben.run("git", &["config", "remote.origin.uploadpack", &answers]);
    let to = ["push", "-q", "origin", "HEAD:refs/heads/new"];
    let no = ben.fails("git", &to);
    assert!(no.contains("and it did not come here"), "{no}");
    assert_eq!(open_at_the_forge(&w, "law"), "");
    ben.run("git", &["config", "--unset", "remote.origin.uploadpack"]);
    let no = ben.fails("git", &to);
    assert!(no.contains("this has the old history in it"), "{no}");
}

/// Such a copy may also have heard of something, only not of the last. So it does not do that something new has come: it has to be what the forge has named, or a later one.
#[test]
fn a_forge_that_shows_a_state_in_between() {
    let w = World::new();
    let (anna, ben, cleo) = locked_for_three(&w);
    let dir = w.dir.path().to_str().unwrap();
    let (real, lagging) = (format!("{dir}/forge.git"), format!("{dir}/lagging.git"));
    // The guard asks which states there are, and then for the new one. These two answer that, and all that follows is answered by the forge itself.
    let answers = |p: &Person, first: &str, second: &str| {
        let asked = p.home.join("asked");
        let asked = asked.to_str().unwrap();
        let answers = format!(
            "f() {{ echo >> {asked}; case $(wc -l < {asked}) in 1) git-upload-pack {first};; 2) git-upload-pack {second};; *) git-upload-pack \"$1\";; esac; }}; f"
        );
        p.run("git", &["config", "remote.origin.uploadpack", &answers]);
    };
    let to = ["push", "-q", "origin", "HEAD:refs/heads/new"];
    anna.write("law/contract.txt", "words from in between\n");
    anna.run("cflk", &["save"]);
    anna.run("cp", &["-a", &real, &lagging]);
    // Somebody has saved again since the forge was asked: that is a later one, and nobody has to wait.
    anna.write("law/contract.txt", "words from after that\n");
    anna.run("cflk", &["save"]);
    answers(&cleo, &lagging, &real);
    cleo.write("cleo.txt", "of Cleo\n");
    by(&cleo, "Cleo", "2024-02-01", "something of Cleo");
    cleo.run("git", &to);
    cleo.run("git", &["push", "-q", "origin", ":new"]);

    let said = older(&anna, &["--yes"]);
    push(&anna, &said);
    answers(&ben, &real, &lagging);
    let no = ben.fails("git", &to);
    assert!(no.contains("and it did not come here"), "{no}");
    assert_eq!(open_at_the_forge(&w, "law"), "");
}

/// Unlocked after its older versions were taken out. From then on everybody may push what is in it, and those from before stay out all the same: whoever still has the old history
/// would bring them back with his next push, and it does not matter whether he ever had the folder open.
#[test]
fn what_was_taken_out_stays_out_of_an_ordinary_folder_too() {
    let w = World::new();
    let (anna, ben, cleo) = locked_for_three(&w);
    let dora = w.person("dora");
    everywhere(&dora);
    let said = older(&anna, &["--yes"]);
    push(&anna, &said);
    anna.run("cflk", &["unlock", "law"]);
    by(&anna, "Anna", "2024-03-01", "an ordinary one again");
    anna.run("git", &["push", "-q"]);
    let since = open_at_the_forge(&w, "law");
    assert_eq!(since.lines().count(), 1, "{since}");
    // Ben has let go of it, Cleo has not heard of that yet, and Dora never had it
    let said = ben.run("cflk", &["open"]);
    assert!(said.contains("law is an ordinary one again"), "{said}");
    for p in [&ben, &cleo, &dora] {
        let no = p.fails("git", &["push", "-q", "origin", "HEAD:refs/heads/old"]);
        assert!(
            no.contains("this has the old history in it"),
            "{}: {no}",
            p.name
        );
        assert_eq!(open_at_the_forge(&w, "law"), since);
    }
    cleo.run("cflk", &["open"]);
    for p in [&ben, &cleo, &dora] {
        p.run("git", &["fetch", "-q"]);
        p.run("git", &["reset", "-q", "--keep", "origin/main"]);
        p.write(&format!("law/{}.txt", p.name), "open to everybody\n");
        by(p, &p.name, "2024-03-02", "goes on in it");
        p.run("git", &["push", "-q", "origin", "HEAD:main"]);
    }
    assert_eq!(open_at_the_forge(&w, "law").lines().count(), 4);
}

/// Two people change what is known of the old history, and the one has not told the forge yet. The next time he saves both are right: what he has taken back is gone, and what the
/// other one has added stays. Else nobody would hold that back any more.
#[test]
fn what_two_people_say_about_the_old_history_is_joined() {
    // both names from the same commit on, or one after the other; and whether the second one was faster than the way back of the first
    for (together, late) in [(false, false), (false, true), (true, false), (true, true)] {
        let w = World::new();
        let anna = w.person("anna");
        anna.write("README.md", "open\n");
        anna.write("old/contract.txt", "words of the first name\n");
        if together {
            anna.write("law/contract.txt", "words of the second name\n");
        }
        by(&anna, "Ada", "2022-01-01", "first");
        if !together {
            anna.run("git", &["mv", "old", "law"]);
            by(&anna, "Ada", "2022-02-01", "another name");
        } else {
            anna.run("git", &["rm", "-qr", "old"]);
        }
        anna.write("law/contract.txt", "more words of the second name\n");
        by(&anna, "Ada", "2022-03-01", "changed");
        anna.run("git", &["push", "-q", "origin", "HEAD:main"]);
        anna.run("cflk", &["lock", "law"]);
        by(&anna, "Anna", "2024-01-01", "law is locked");
        anna.run("git", &["push", "-q", "-u", "origin", "HEAD:main"]);
        let [ben, cleo] = ["ben", "cleo"].map(|n| w.person(n));
        for p in [&ben, &cleo] {
            p.run("cflk", &["open"]);
        }
        older(&anna, &["--yes"]);
        if !late {
            w.refuse(true);
            older(&anna, &["--back"]);
            w.refuse(false);
        }
        let said = older(&ben, &["--was", "old", "--yes"]);
        push(&ben, &said);
        if late {
            older(&anna, &["--back"]);
        }
        let when = format!("together: {together}, late: {late}");
        assert_eq!(open_at_the_forge(&w, "old"), "", "{when}");
        assert_ne!(open_at_the_forge(&w, "law"), "", "{when}");
        anna.write("law/contract.txt", "and on it goes\n");
        anna.run("cflk", &["save"]);
        let mut c = cleo.command("git", &["push", "-q", "origin", "HEAD:refs/heads/new"]);
        let no = String::from_utf8_lossy(&c.output().unwrap().stderr).into_owned();
        assert_eq!(open_at_the_forge(&w, "old"), "", "{when}: {no}");
        // where both came with one commit, only what is in it tells the two apart
        let known = no.contains("this has the old history in it");
        assert!(known || together, "{when}: {no}");
    }
}

/// Two people take something out of the same history at the same time: one folder and another one, or the two names that one folder had. What came in the place of it for the one still
/// holds openly what the other one has taken out. The second one's push is refused by the forge, and it must not get there by another branch either: not where the commits in it are
/// still the old ones, and not where they got other numbers.
#[test]
fn two_people_take_something_out_at_the_same_time() {
    // what is there one after the other, before it is locked; what the first one takes out, and what the second one does
    let (law, old, tax) = ("law", "old", "tax");
    for (days, first, second) in [
        ([old, law, law], [law, law], [law, old]),
        ([law, old, law], [law, law], [law, old]),
        ([tax, law, law], [law, law], [tax, tax]),
        ([law, tax, law], [law, law], [tax, tax]),
    ] {
        let w = World::new();
        let anna = w.person("anna");
        anna.write("README.md", "open\n");
        by(&anna, "Ada", "2022-01-01", "first");
        for (n, place) in days.iter().enumerate() {
            anna.write(
                &format!("{place}/{n}.txt"),
                format!("words of {place}, {n}\n"),
            );
            by(&anna, "Ada", &format!("2022-02-0{}", n + 1), place);
            if *place == old {
                anna.run("git", &["rm", "-qr", old]);
                by(&anna, "Ada", "2022-02-09", "away");
            }
        }
        anna.run("git", &["push", "-q", "-u", "origin", "HEAD:main"]);
        for place in [law, tax].iter().filter(|p| anna.has(p)) {
            anna.run("cflk", &["lock", place]);
        }
        by(&anna, "Anna", "2024-01-01", "locked");
        anna.run("git", &["push", "-q"]);
        let [ben, cleo] = ["ben", "cleo"].map(|n| w.person(n));
        ben.run("cflk", &["open"]);
        everywhere(&cleo);
        let take = |p: &Person, [place, was]: [&str; 2]| {
            let mut all = vec!["lock", "--older", place, "--yes"];
            if was != place {
                all.extend(["--was", was]);
            }
            p.run("cflk", &all)
        };
        take(&anna, first);
        let said = take(&ben, second);
        push(&ben, &said);
        let gone = second[1];
        assert_eq!(open_at_the_forge(&w, gone), "");
        let hers = anna.run("git", &["log", "--oneline", "main", "--", gone]);
        assert!(!hers.is_empty(), "{days:?}");
        let to = ["push", "-q", "origin", "main:refs/heads/new"];
        let no = anna.fails("git", &to);
        assert_eq!(open_at_the_forge(&w, gone), "", "{days:?}: {no}");
        // By the number of the commit, as long as nothing that lay before it was taken out. After that only by what is in it.
        let known = no.contains("this has the old history in it");
        assert_eq!(known, days[0] == gone, "{days:?}: {no}");
        // she goes over to his, and takes hers out of that
        anna.run("cflk", &["lock", "--older", first[0], "--back"]);
        anna.run("git", &["fetch", "-q"]);
        anna.run("git", &["reset", "-q", "--keep", "origin/main"]);
        anna.run("cflk", &["open"]);
        let said = take(&anna, first);
        push(&anna, &said);
        for place in [law, old, tax] {
            assert_eq!(open_at_the_forge(&w, place), "", "{days:?}");
        }
        anna.run("git", &to);
        // somebody still has the old history: no part of it goes to the forge in which one of them stood openly
        for id in cleo.run("git", &["rev-list", "main"]).lines() {
            let ask = ["log", "--oneline", id, "--", law, old, tax];
            let open = cleo.run("git", &ask);
            let to = format!("{id}:refs/heads/part");
            let mut c = cleo.command("git", &["push", "-qf", "origin", &to]);
            let o = c.output().unwrap();
            let said = String::from_utf8_lossy(&o.stderr);
            assert_eq!(
                o.status.success(),
                open.is_empty(),
                "{days:?} {open}: {said}"
            );
        }
    }
}

/// The same, and an old branch at the forge still has the first version of what the second one has taken out. That one is open to everybody, but no later one is.
#[test]
fn an_old_branch_has_only_the_versions_that_it_has() {
    let w = World::new();
    let anna = w.person("anna");
    anna.write("README.md", "open\n");
    by(&anna, "Ada", "2022-01-01", "first");
    for (day, place, text) in [
        ("2022-02-01", "law", "the first words\n"),
        ("2022-02-02", "tax", "a number\n"),
        ("2022-02-03", "law", "later words\n"),
    ] {
        anna.write(&format!("{place}/a.txt"), text);
        by(&anna, "Ada", day, place);
    }
    let first = anna.run("git", &["rev-parse", "HEAD~2"]);
    anna.run("git", &["push", "-q", "-u", "origin", "HEAD:main"]);
    anna.run("cflk", &["lock", "law", "tax"]);
    by(&anna, "Anna", "2024-01-01", "locked");
    anna.run("git", &["push", "-q"]);
    let ben = w.person("ben");
    ben.run("cflk", &["open"]);
    anna.run("cflk", &["lock", "--older", "tax", "--yes"]);
    let said = older(&ben, &["--yes"]);
    push(&ben, &said);
    let set = ["update-ref", "refs/heads/draft", first.trim()];
    w.git(&[&["-C", "forge.git"], &set[..]].concat());
    let open = open_at_the_forge(&w, "law");
    assert_eq!(open.lines().count(), 1);
    let to = ["push", "-q", "origin", "main:refs/heads/new"];
    let o = anna.command("git", &to).output().unwrap();
    let said = String::from_utf8_lossy(&o.stderr);
    assert_eq!(open_at_the_forge(&w, "law"), open, "{said}");
    assert!(!o.status.success(), "{said}");
}

/// The only locked folder is an ordinary one again, and nobody has fetched here since it was locked. So git knows of no branch of something locked; only `cflk` remembers what was taken
/// out of the history.
#[test]
fn what_was_taken_out_stays_out_where_nobody_has_fetched() {
    let w = World::new();
    let anna = w.person("anna");
    locked(&anna);
    let old = anna.run("git", &["rev-parse", "HEAD"]);
    let said = older(&anna, &["--yes"]);
    push(&anna, &said);
    anna.run("cflk", &["unlock", "law"]);
    by(&anna, "Anna", "2024-03-01", "an ordinary one again");
    anna.run("git", &["push", "-q"]);
    let ask = ["for-each-ref", "refs/remotes/origin/cflk"];
    assert_eq!(anna.run("git", &ask), "");
    let since = open_at_the_forge(&w, "law");
    let again = format!("{}:refs/heads/again", old.trim());
    let no = anna.fails("git", &["push", "-q", "origin", &again]);
    assert!(no.contains("this has the old history in it"), "{no}");
    assert_eq!(open_at_the_forge(&w, "law"), since);
    anna.write("law/more.txt", "open to everybody\n");
    by(&anna, "Anna", "2024-03-02", "goes on in it");
    anna.run("git", &["push", "-q"]);
    // the forge gets another name here, and there is a second one: which of them has something locked is seen as always
    anna.run("git", &["remote", "rename", "origin", "upstream"]);
    w.git(&["init", "-q", "--bare", "copy.git"]);
    let copy = w.dir.path().join("copy.git");
    let copy = ["remote", "add", "copy", copy.to_str().unwrap()];
    anna.run("git", &copy);
    anna.run("git", &["fetch", "-q", "upstream"]);
    anna.write("law/more.txt", "open to everybody, and more\n");
    by(&anna, "Anna", "2024-03-03", "and on");
    anna.run("git", &["push", "-q", "upstream", "HEAD:main"]);
    let no = anna.fails("git", &["push", "-q", "upstream", &again]);
    assert!(no.contains("this has the old history in it"), "{no}");
}

/// Older versions stand openly at the forge, and nobody has taken them out. Then every branch may go on from them, and everybody else has pushed in the meantime.
#[test]
fn a_new_branch_goes_on_from_what_the_forge_has() {
    let w = World::new();
    let (anna, ben, _) = locked_for_three(&w);
    anna.write("anna.txt", "of Anna\n");
    by(&anna, "Anna", "2024-03-01", "something of Anna");
    anna.run("git", &["push", "-q"]);

    ben.write("ben.txt", "of Ben\n");
    by(&ben, "Ben", "2024-03-01", "something of Ben");
    // The forge has more in `main` than Ben knows of, and what he sends is new there but for what that stands on: he is not told that `law` would go out.
    assert_eq!(
        asks(&ben, &["origin", "HEAD:refs/heads/topic"], true).0,
        ["ls-remote", "fetch"]
    );
    // what was fetched for it is only looked at
    assert_eq!(
        ben.run("git", &["log", "--oneline", "HEAD..origin/main"]),
        ""
    );
    ben.write("ben.txt", "of Ben, more\n");
    by(&ben, "Ben", "2024-03-02", "more of Ben");
    // The everyday push costs one question and nothing else.
    assert_eq!(
        asks(&ben, &["origin", "HEAD:refs/heads/topic"], true).0,
        ["ls-remote"]
    );
    // Also when something goes there that is only remembered to be in another branch.
    ben.run("git", &["fetch", "-q"]);
    ben.run("git", &["merge", "-q", "--no-edit", "origin/main"]);
    assert_eq!(
        asks(&ben, &["origin", "HEAD:refs/heads/topic"], true).0,
        ["ls-remote"]
    );
    ben.run("git", &["tag", "of-ben"]);
    assert_eq!(asks(&ben, &["origin", "of-ben"], true).0, ["ls-remote"]);
    // Somebody has pushed something openly on purpose, and Ben has that from another place. It is there, so he is not refused either.
    anna.run("git", &["switch", "-qc", "open"]);
    anna.write("copy.txt", anna.read("law/contract.txt"));
    anna.run("git", &["add", "copy.txt"]);
    anna.run("git", &["commit", "-qnm", "open on purpose"]);
    anna.run("git", &["push", "-q", "--no-verify", "origin", "open"]);
    let from = anna.repo.display().to_string();
    ben.run(
        "git",
        &["pull", "-q", "--no-rebase", "--no-edit", &from, "open"],
    );
    assert_eq!(
        asks(&ben, &["origin", "HEAD:refs/heads/topic"], true).0,
        ["ls-remote"]
    );
    // taking something away there sends nothing
    assert_eq!(
        asks(&ben, &["origin", ":refs/heads/topic", ":of-ben"], true).0,
        [""; 0]
    );

    // Another forge has nothing yet, so everything goes out there, the older versions too.
    ben.run("git", &["init", "-q", "--bare", "../second.git"]);
    ben.run("git", &["remote", "add", "second", "../second.git"]);
    ben.run("git", &["config", "cflk.remote", "origin"]);
    let no = asks(&ben, &["second", "HEAD:refs/heads/main"], false).1;
    assert!(
        no.contains("law/contract.txt lies in law, which is locked"),
        "{no}"
    );
    ben.run(
        "git",
        &[
            "push",
            "-q",
            "--no-verify",
            "second",
            "HEAD:refs/heads/main",
        ],
    );
    // and the first one is asked too: the newest word on what is locked lies only there
    assert_eq!(
        asks(&ben, &["second", "HEAD:refs/heads/topic"], true).0,
        ["ls-remote", "ls-remote"]
    );

    // It does not answer when it is asked: then nothing goes there, for nobody can tell.
    let mute = "echo 'not now' >&2; false";
    ben.run("git", &["config", "remote.origin.uploadpack", mute]);
    let no = ben.fails("git", &["push", "-q", "origin", "HEAD:refs/heads/other"]);
    assert!(
        no.contains("does not say what it has") && no.contains("not now"),
        "{no}"
    );
}

/// The older versions lie in the folder now, and before they are sent somebody does something else in it. They have to be at the forge before the open history goes.
#[test]
fn somebody_goes_to_another_branch_of_the_folder_in_that_moment() {
    // "HEAD^2": as it was a moment before
    for (what, goes_on) in [
        ("switch -q -c other HEAD^2", true),
        ("reset -q --hard HEAD^2", false),
    ] {
        let w = World::new();
        let anna = w.person("anna");
        locked(&anna);
        let c = anna.command("true", &[]);
        let set = |name: &str| {
            let mut all = c.get_envs();
            let value = all.find(|(k, _)| *k == name).unwrap().1.unwrap();
            format!("{name}='{}'", value.to_str().unwrap())
        };
        // `env -i`: this git is called with the variables of the other one
        let (home, path) = (set("HOME"), set("PATH"));
        let law = anna.repo.join("law");
        let then = format!(
            "REAL \"$@\"; (cd '{}' && env -i {home} {path} git {what}) >&2; exit 0",
            law.display()
        );
        let dir = bad_git(&anna, "-m cflk: older versions refs/heads/", &then);
        let was = anna.run("git", &["rev-parse", "main"]);
        let (done, said) = with_bad_git(&anna, &dir, &["lock", "--older", "law", "--yes"]);
        assert_eq!(done, goes_on, "{what}: {said}");
        if !done {
            assert!(said.contains("have not come to the forge"), "{said}");
            assert_eq!(anna.run("git", &["rev-parse", "main"]), was);
            older(&anna, &["--yes"]);
        }
        let line = older(&anna, &[]); // the push once more
        push(&anna, &line);
        assert_eq!(open_at_the_forge(&w, "law"), "");
        let carl = w.person("carl");
        carl.run("cflk", &["open"]);
        let all = inner(&carl, &["--all"]);
        for one in ["a contract", "contract and note"] {
            assert!(all.iter().any(|l| l.ends_with(one)), "{what}: {all:?}");
        }
    }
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
    let of_it = ["-q", "--no-ff", "--no-log", "-m", "draft taken over"];
    git(&[&["merge"], &of_it[..], &["draft"]].concat());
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
    // Many a forge writes down where its branches were, and what is named there is not cleared away.
    let forget = ["reflog", "expire", "--expire=now", "--all"];
    w.git(&[&["-C", "forge.git"], &forget[..]].concat());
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
                                                 // the forge has to hear of it, because everybody's guard looks for the old history now; when it does not, the next save says it
    w.refuse(true);
    let o = anna
        .command("cflk", &["lock", "--older", "law", "--back"])
        .output()
        .unwrap();
    let told = String::from_utf8_lossy(&o.stderr).into_owned();
    assert!(
        o.status.success() && told.contains("the next `cflk save` tells it"),
        "{told}"
    );
    w.refuse(false);
    assert_eq!(anna.run("cflk", &["save"]), "law: saved\n");
    assert_eq!(anna.run("cflk", &["save"]), "law: nothing new\n");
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

/// Git asks nobody before it makes a branch. One that comes up while the history is read is not in the plan, and would keep the old one without anybody hearing of it; and so
/// would one that somebody else pushes before the new history is at the forge.
#[test]
fn a_branch_that_comes_up_meanwhile_is_named() {
    let w = World::new();
    let anna = w.person("anna");
    locked(&anna);
    anna.run("git", &["push", "-q", "origin", "HEAD:refs/heads/draft"]);
    let ben = w.person("ben");
    ben.run("cflk", &["open"]);
    let at = |branch: &str| w.git(&["-C", "forge.git", "rev-parse", branch]);
    let old = at("main");

    let make = format!("env -i REAL -C '{}' branch sudden", anna.repo.display());
    let dir = bad_git(&anna, "push --no-verify", &make);
    let mut c = anna.command("cflk", &["lock", "--older", "law", "--yes"]);
    let path = c.get_envs().find(|(k, _)| *k == "PATH").unwrap().1.unwrap();
    let path = format!("{dir}:{}", path.to_str().unwrap());
    let o = c.env("PATH", path).output().unwrap();
    let said = String::from_utf8_lossy(&o.stdout).into_owned();
    assert!(
        o.status.success() && said.contains("Done here but for sudden:"),
        "{said}"
    );
    assert_ne!(
        anna.run("git", &["log", "--oneline", "sudden", "--", "law"]),
        ""
    );
    let said = older(&anna, &["--yes"]);
    assert!(said.contains("Done here: no version"), "{said}");
    assert_eq!(
        anna.run("git", &["log", "--oneline", "sudden", "--", "law"]),
        ""
    );

    // Somebody goes on in one of the branches. Then none of them goes over, or the forge would have one half of the old history and one of the new.
    ben.run("git", &["switch", "-q", "draft"]);
    ben.write("ben.txt", "of Ben\n");
    by(&ben, "Ben", "2024-02-01", "something of Ben");
    ben.run("git", &["push", "-q"]);
    let line = |said: &str| {
        let line = &said[said.find("  git push").unwrap()..];
        line[..line.find("\n\n").unwrap()].to_string()
    };
    assert!(anna
        .fails("sh", &["-c", &line(&said)])
        .contains("stale info"));
    assert_eq!(at("main"), old);
    ben.run("git", &["push", "-q", "-f", "origin", "origin/main:draft"]);
    // and in one that nobody here knows of
    ben.run("git", &["push", "-q", "origin", "HEAD:refs/heads/topic"]);
    push(&anna, &said);
    assert_ne!(at("main"), old);
    let no = no_older(&anna, &["--clear"]);
    assert!(
        no.contains("something newer of topic") && no.contains("git fetch"),
        "{no}"
    );
    anna.run("git", &["fetch", "-q"]);
    let no = no_older(&anna, &["--clear"]);
    assert!(no.contains("still in topic at the forge"), "{no}");
    let said = older(&anna, &["--yes"]);
    push(&anna, &said);
    assert_eq!(open_at_the_forge(&w, "law"), "");
    older(&anna, &["--clear"]);
}

/// A note at the forge is not the file. What it has lost of the locked ones is made good as long as the open one is there: afterwards nobody has it any more.
#[test]
fn what_the_forge_has_lost_is_made_good_before_the_open_one_goes() {
    if !lfs_is_here() {
        return;
    }
    // not to be packed smaller, as films are
    let film = |n: u32| -> Vec<u8> {
        let byte = |k: u32| (k.wrapping_mul(2_654_435_761).wrapping_add(n) >> 13) as u8;
        (0..1_100_000).map(byte).collect()
    };
    for left in ["openly at the forge", "in the folder", "nowhere"] {
        let w = World::new();
        let anna = w.person("anna");
        anna.run("git", &["lfs", "install", "--local"]);
        let rule = "*.mkv filter=lfs diff=lfs merge=lfs -text\n";
        anna.write(".gitattributes", rule);
        anna.write("law/a.mkv", film(1));
        by(&anna, "Ada", "2022-01-01", "a film");
        anna.run("git", &["push", "-q", "origin", "HEAD:main"]);
        let there = w.forge().join("lfs/objects");
        let open = files(&there);
        anna.run("cflk", &["lock", "law"]);
        by(&anna, "Anna", "2024-01-01", "locked");
        anna.run("git", &["push", "-q"]);
        let locked = files(&there).into_iter().find(|f| !open.contains(f));
        if left != "in the folder" {
            anna.write("law/a.mkv", film(2));
            anna.run("cflk", &["save"]);
        }
        anna.run("cflk", &["tidy", "law"]);
        std::fs::remove_file(locked.unwrap()).unwrap();
        let clear_open_ones = || {
            for f in files(&there) {
                if std::fs::read(&f).unwrap() == film(1) {
                    std::fs::remove_file(f).unwrap();
                }
            }
        };
        if left != "openly at the forge" {
            clear_open_ones();
            for f in files(&anna.repo.join(".git/lfs/objects")) {
                std::fs::remove_file(f).unwrap();
            }
        }
        if left == "nowhere" {
            let was = anna.run("git", &["for-each-ref"]);
            let no = no_older(&anna, &["--yes"]);
            assert!(
                no.contains("a.mkv") && no.contains("Nothing was changed"),
                "{no}"
            );
            assert_eq!(anna.run("git", &["for-each-ref"]), was);
            continue;
        }
        let said = older(&anna, &["--yes"]);
        push(&anna, &said);
        older(&anna, &["--clear"]);
        clear_open_ones();
        let cleo = w.person("cleo");
        cleo.run("cflk", &["open"]);
        let ask = [
            "git",
            "law",
            "log",
            "--format=%H",
            "--root",
            "--no-follow",
            "--diff-filter=A",
            "--",
            "a.mkv",
        ];
        let first = cleo.run("cflk", &ask);
        let from = format!("--source={}", first.trim());
        cleo.run("cflk", &["git", "law", "restore", &from, "a.mkv"]);
        let has = std::fs::read(cleo.repo.join("law/a.mkv")).unwrap();
        assert!(has == film(1), "{left}");
    }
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
    let ask = ["log", "-p", "--root", "--no-color", "--format=%s"];
    let own = anna.run("cflk", &[&["git", "a/b/pay.txt"], &ask[..]].concat());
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
    let ask = ["log", "-p", "--root", "--no-color", "--format=%an"];
    let all = anna.run("cflk", &[&["git", "law/court"], &ask[..]].concat());
    assert!(
        all.contains("Ada") && all.contains("against the city"),
        "{all}"
    );
    assert_eq!(open_at_the_forge(&w, "law"), "");
}

/// As long as the forge does not have them, locked, no branch lets go of them.
#[test]
fn nothing_moves_before_the_forge_has_the_older_versions() {
    let w = World::new();
    let anna = w.person("anna");
    locked(&anna);
    let was = anna.run("git", &["for-each-ref", "refs/heads"]);
    w.refuse(true);
    let no = no_older(&anna, &["--yes"]);
    assert!(no.contains("no room"), "{no}");
    assert_eq!(anna.run("git", &["for-each-ref", "refs/heads"]), was);
    assert_eq!(anna.run("git", &["for-each-ref", "refs/cflk"]), "");
    w.refuse(false);
    push(&anna, &older(&anna, &["--yes"]));
    assert_eq!(open_at_the_forge(&w, "law"), "");
}

/// Two folders, and a branch that only the forge has: the second one would begin with the old history of that branch again.
#[test]
fn one_folder_after_the_other() {
    let w = World::new();
    let anna = w.person("anna");
    anna.write("med/a.txt", "med-words\n");
    two_years(&anna);
    let old = anna.run("git", &["rev-parse", "HEAD"]);
    anna.run(
        "git",
        &["push", "-q", "origin", "HEAD:main", "HEAD:refs/heads/far"],
    );
    let law = older(&anna, &["--yes"]);
    let med = ["lock", "--older", "med", "--yes"];
    let no = anna.fails("cflk", &med);
    assert!(
        no.contains("`cflk lock --older law` is not at the forge yet"),
        "{no}"
    );
    push(&anna, &law);
    let med = anna.run("cflk", &med);
    push(&anna, &med);
    let new = anna.run("git", &["rev-parse", "HEAD"]);
    for place in ["law", "med"] {
        assert_eq!(open_at_the_forge(&w, place), "");
        anna.run("cflk", &["lock", "--older", place, "--clear"]);
        // for the guard the newest history is the clean one, also of the folder that went first
        let memo = anna
            .repo
            .join(".git/cflk")
            .join(anna.id(place))
            .join("memo.json");
        let memo: serde_json::Value =
            serde_json::from_slice(&std::fs::read(memo).unwrap()).unwrap();
        let older = memo.get("older").unwrap_or(&memo["head"]["older"]);
        assert_eq!(
            older["instead"],
            serde_json::json!([new.trim()]),
            "{place}: {memo}"
        );
    }
    anna.run("git", &["branch", "old", old.trim()]);
    assert!(anna
        .fails("git", &["push", "-q", "origin", "old"])
        .contains("the old history"));
}

/// Has somebody renamed a file, or has git taken it away? Git's diary says it (taken.rs), and that the branches went over and back is no reason to ask: no file was
/// touched in that. Where there is no diary, the history says it; the old one that is only kept for the way back does not count any more once the forge has the new one.
#[test]
fn a_renamed_file_is_saved_without_a_question() {
    for diary in [true, false] {
        let w = World::new();
        let anna = w.person("anna");
        let git = |args: &[&str]| anna.run("git", args);
        if !diary {
            git(&["config", "core.logAllRefUpdates", "false"]);
        }
        for n in 0..6 {
            anna.write(&format!("law/{n}.txt"), format!("paper {n}\n"));
        }
        two_years(&anna);
        // What lies open in the end joins a branch in which the folder still stood openly. Git may lay out the files of both when it joins, but not when it goes back there
        git(&["switch", "-q", "-c", "draft"]);
        anna.write("draft.txt", "draft\n");
        by(&anna, "Cleo", "2023-02-01", "a draft");
        git(&["switch", "-q", "main"]);
        git(&["push", "-q", "origin", "main", "draft"]);
        anna.run("cflk", &["lock", "law"]);
        by(&anna, "Anna", "2024-01-01", "law is locked");
        git(&["merge", "-q", "--no-edit", "draft"]);
        assert!(git(&["log", "-1", "--format=%P"]).trim().contains(' '));
        git(&["push", "-q"]);
        // a save sees all of it, and notes how far the diary has come
        anna.write("law/more.txt", "more\n");
        anna.run("cflk", &["save"]);
        assert_eq!(anna.has(".git/logs/HEAD"), diary);
        let rename = |n: usize, when: &str| {
            let of = |end: &str| anna.repo.join(format!("law/{n}{end}"));
            std::fs::rename(of(".txt"), of("-renamed.txt")).unwrap();
            let o = anna.command("cflk", &["save"]).output().unwrap();
            let said = String::from_utf8_lossy(&o.stderr);
            assert!(o.status.success(), "{when}, diary: {diary}: {said}");
        };
        if diary {
            rename(0, "locked");
            older(&anna, &["--yes"]);
            rename(1, "gone over");
            older(&anna, &["--back"]);
            rename(2, "gone back");
        }
        let said = older(&anna, &["--yes"]);
        push(&anna, &said);
        rename(3, "at the forge");
        older(&anna, &["--clear"]);
        rename(4, "nothing is kept");
        rename(5, "an ordinary day");
        if diary {
            // It still asks when there is a reason: git lays the open files of an old version over the locked ones, and takes them away with it on the way back.
            let old = git(&[
                "log",
                "-g",
                "--format=%H",
                "--grep=^contract and note",
                "HEAD",
            ]);
            git(&["switch", "-q", "--detach", old.lines().next().unwrap()]);
            git(&["switch", "-q", "main"]);
            assert!(!anna.has("law/contract.txt"));
            let no = anna.fails("cflk", &["save"]);
            assert!(no.contains("contract.txt is missing here"), "{no}");
            anna.run("cflk", &["open"]);
            assert!(anna.has("law/contract.txt"));
        }
    }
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
    let ben = w.person("ben");
    ben.run("cflk", &["open"]);
    anna.run("cflk", &["unlock", "law"]);
    // where somebody has something in it that is not saved it waits, and has no newer state any more
    ben.write("law/ben.txt", "not saved\n");
    ben.run("cflk", &["open"]);
    let no = no_older(&ben, &["--yes"]);
    assert!(
        no.contains("somebody has made an ordinary one of it again"),
        "{no}"
    );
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
            "--root",
            "--no-follow",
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
