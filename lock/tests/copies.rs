//! Several working copies of one repository (`git worktree`): each is like a computer of its own.

mod world;
use std::path::Path;
use world::{Person, World};

/// A further working copy of somebody's repository, as if it were one more person who works there.
fn second<'a>(p: &Person<'a>, name: &str) -> Person<'a> {
    let repo = p.home.join(name);
    p.run("git", &["worktree", "add", "-q", repo.to_str().unwrap()]);
    at(p, &repo)
}

fn at<'a>(p: &Person<'a>, repo: &Path) -> Person<'a> {
    Person {
        world: p.world,
        name: p.name.clone(),
        home: p.home.clone(),
        repo: repo.into(),
        more: p.more.clone(),
    }
}

/// Anna has locked a folder, one in it and a file; Ben has them open, and a second working copy.
fn world(w: &World) -> (Person<'_>, Person<'_>, Person<'_>) {
    let anna = w.person("anna");
    anna.begin();
    anna.write("law/a.txt", "one\n");
    anna.write("law/court/b.txt", "deep\n");
    anna.write("pass.txt", "a number\n");
    anna.run("cflk", &["lock", "law/court", "law", "pass.txt"]);
    let ben = w.person("ben");
    ben.run("cflk", &["open"]);
    let there = second(&ben, "second");
    (anna, ben, there)
}

#[test]
fn each_has_its_own_and_they_meet_at_the_forge() {
    let w = World::new();
    let (anna, ben, there) = world(&w);
    assert!(!there.has("law"));
    assert!(there
        .run("cflk", &["status"])
        .contains("3 locked at the forge and not open here"));
    assert!(there
        .run("cflk", &["open"])
        .contains("3 newly opened, 3 open here"));
    for (name, text) in [
        ("law/a.txt", "one\n"),
        ("law/court/b.txt", "deep\n"),
        ("pass.txt", "a number\n"),
    ] {
        assert_eq!(there.read(name), text);
    }
    // what is written in one is not in the other before both have asked the forge
    there.write("law/a.txt", "from the second\n");
    there.write("law/court/b.txt", "deeper\n");
    assert!(ben
        .run("cflk", &["status"])
        .lines()
        .all(|l| l.ends_with("saved")));
    there.run("cflk", &["save"]);
    assert_eq!(ben.read("law/a.txt"), "one\n");
    ben.write("law/c.txt", "from the first\n");
    ben.run("cflk", &["save"]);
    assert_eq!(ben.read("law/a.txt"), "from the second\n");
    ben.run("cflk", &["open"]);
    assert_eq!(ben.read("law/court/b.txt"), "deeper\n");
    for p in [&anna, &there] {
        p.run("cflk", &["open"]);
        assert_eq!(p.read("law/c.txt"), "from the first\n");
        assert_eq!(p.read("law/court/b.txt"), "deeper\n");
    }
    // git itself works in there too, and so do the commands from inside
    there.write("law/d.txt", "with git\n");
    let inside = |args: &[&str], program: &str| {
        let o = there
            .command(program, args)
            .current_dir(there.repo.join("law"))
            .output();
        world::good(o.unwrap(), args)
    };
    inside(&["add", "d.txt"], "git");
    inside(&["commit", "-qm", "with git"], "git");
    inside(&["push", "-q"], "git");
    assert!(inside(&["status"], "cflk")
        .lines()
        .all(|l| l.ends_with("saved")));
    ben.run("cflk", &["open"]);
    assert_eq!(ben.read("law/d.txt"), "with git\n");
    assert_eq!(there.run("git", &["status", "--porcelain"]), "");
}

#[test]
fn both_at_once_do_not_disturb_each_other() {
    let w = World::new();
    let (anna, ben, there) = world(&w);
    there.run("cflk", &["open"]);
    for round in 0..4 {
        std::thread::scope(|s| {
            for p in [&ben, &there] {
                s.spawn(move || {
                    let who = p.repo.file_name().unwrap().to_str().unwrap();
                    p.write(&format!("law/{who}-{round}.txt"), format!("{round}\n"));
                    p.run("cflk", &["save"]);
                    p.run("cflk", &["open"]);
                });
            }
        });
    }
    anna.run("cflk", &["open"]);
    for (who, round) in ["work", "second"]
        .iter()
        .flat_map(|w| (0..4).map(move |r| (w, r)))
    {
        assert_eq!(
            anna.read(&format!("law/{who}-{round}.txt")),
            format!("{round}\n")
        );
    }
}

#[test]
fn a_renaming_reaches_the_other_one_with_its_next_open() {
    let w = World::new();
    let (_, ben, there) = world(&w);
    there.run("cflk", &["open"]);
    there.write("law/new.txt", "not saved yet\n");
    ben.run("cflk", &["move", "law", "trial"]);
    assert!(there.has("law/a.txt") && !there.has("trial"));
    there.run("cflk", &["open"]);
    assert_eq!(there.read("trial/court/b.txt"), "deep\n");
    assert_eq!(there.read("trial/new.txt"), "not saved yet\n");
    assert!(!there.has("law"));
    // here it lies elsewhere now, so the old place is free, also while the other one had not heard of it yet
    ben.run("cflk", &["move", "trial", "court"]);
    ben.write("trial/plan.txt", "an ordinary one\n");
    let list = ben.repo.join(".git/info/exclude");
    let text = std::fs::read_to_string(&list).unwrap();
    std::fs::write(&list, text.replace("/trial\n", "")).unwrap();
    ben.run("git", &["add", "trial/plan.txt"]);
    ben.run("git", &["commit", "-qm", "a plan"]);
}

/// Nothing was ever opened in the second one, so there is nothing of `cflk` for it on this computer yet, and somebody else has locked a folder that nobody here has heard of.
#[test]
fn a_push_from_one_in_which_nothing_was_ever_opened() {
    let w = World::new();
    let (anna, ben, there) = world(&w);
    anna.write("med/c.txt", "something new\n");
    anna.run("cflk", &["lock", "med"]);
    let goes = ["push", "-q", "origin", "HEAD:refs/heads/plan"];
    // the very first thing there: a commit would have asked `cflk` already
    there.run("git", &goes);
    // and it has not taken the lock of a `cflk open`: one that starts in that moment would be refused
    let mine = ben.repo.join(".git/cflk/worktrees/second");
    assert!(mine.join("store.lock").exists() && !mine.join("open.lock").exists());
    for (name, well) in [("plan.txt", true), ("med/mine.txt", false)] {
        there.write(name, format!("words of mine for {name}\n"));
        there.run("git", &["add", name]);
        there.run("git", &["commit", "-qm", name]);
        if well {
            there.run("git", &goes);
            continue;
        }
        let no = there.fails("git", &goes);
        let why = "med/mine.txt lies in med, which somebody else has locked";
        assert!(no.contains(why), "{no}");
    }
    // what it has made for itself there is in nobody's way
    there.run("cflk", &["status"]);
    let way = there.repo.to_str().unwrap();
    ben.run("git", &["worktree", "remove", way]);
    ben.run("cflk", &["open"]);
    assert_eq!(ben.read("med/c.txt"), "something new\n");
}

/// Somebody else has given the folder another name. While a push asks the forge here, somebody says `cflk open` in the other working copy, the only one it is open in: from then on
/// it lies at its new place there, and that one has to stay free too.
#[test]
fn it_moves_in_the_other_one_in_the_middle_of_a_push() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("law/a.txt", "one\n");
    anna.run("cflk", &["lock", "law"]);
    let ben = w.person("ben");
    let there = second(&ben, "second");
    there.run("cflk", &["open"]);
    anna.run("cflk", &["move", "law", "rights"]);
    ben.write("rights/mine.txt", "words of mine\n");
    ben.run("git", &["add", "rights"]);
    ben.run("git", &["commit", "-qm", "rights of my own"]);
    let done = ben.home.join("done");
    let (done, way) = (done.to_str().unwrap(), there.repo.to_str().unwrap());
    let answers = format!(
        "f() {{ if [ ! -e {done} ]; then touch {done}; (unset $(git rev-parse --local-env-vars); cd {way} && cflk open) >&2; fi; git-upload-pack \"$1\"; }}; f"
    );
    ben.run("git", &["config", "remote.origin.uploadpack", &answers]);
    let no = ben.fails("git", &["push", "-q", "origin", "HEAD:refs/heads/mine"]);
    assert_eq!(there.read("rights/a.txt"), "one\n", "{no}");
    let why = "rights/mine.txt lies in rights, which somebody else has locked";
    assert!(no.contains(why), "{no}");
}

#[test]
fn the_guard_knows_what_is_open_in_the_others() {
    let w = World::new();
    let (_, ben, there) = world(&w);
    ben.write(
        "law/secret.txt",
        "not saved, and only open in the first one\n",
    );
    // nothing is open in the second one, and all the same nothing of it may go into the repository from there
    let copied = std::fs::read(ben.repo.join("law/secret.txt")).unwrap();
    for (name, why) in [
        ("notes.txt", "has the same content as a file in law"),
        ("law/other.txt", "lies in law, which is locked"),
    ] {
        there.write(name, &copied);
        there.run("git", &["add", "-f", name]);
        let said = there.fails("git", &["commit", "-qm", "oops"]);
        assert!(said.contains(why), "{said}");
        there.run("git", &["rm", "-qf", "--cached", name]);
        std::fs::remove_file(there.repo.join(name)).unwrap();
    }
    // a whole folder carried over is known by its pointer
    let cp = ["-r", ben.repo.join("law").to_str().unwrap(), "mine"].map(String::from);
    there.run("cp", &cp.iter().map(String::as_str).collect::<Vec<_>>());
    there.write("mine/a.txt", "changed since\n");
    there.run("rm", &["-r", "mine/secret.txt", "mine/court"]);
    there.run("git", &["add", "-f", "mine/a.txt"]);
    let said = there.fails("git", &["commit", "-qm", "oops"]);
    assert!(said.contains("moved or copied by hand"), "{said}");
    // and it is not taken for the one that is open here
    there.run("git", &["rm", "-qf", "--cached", "mine/a.txt"]);
    there.run("cflk", &["open"]);
    std::fs::rename(there.repo.join("law"), there.home.join("away")).unwrap();
    let said = there.fails("cflk", &["move", "law", "mine"]);
    assert!(said.contains("nothing of law lies here any more"), "{said}");
    assert_eq!(there.read("mine/a.txt"), "changed since\n");
}

#[test]
fn git_does_not_remove_one_with_unsaved_work_in_it() {
    let w = World::new();
    let (anna, ben, there) = world(&w);
    let remove = ["worktree", "remove", "../second"];
    there.run("cflk", &["open"]);
    let said = ben.fails("git", &remove);
    assert!(
        said.contains("`cflk save && git worktree unlock .`"),
        "{said}"
    );
    there.write("law/a.txt", "nearly lost\n");
    assert!(ben.fails("git", &remove).contains("cflk save"));
    // a save does not lift it: somebody goes on writing after that, and nobody would notice
    there.run("cflk", &["save"]);
    assert!(ben.fails("git", &remove).contains("cflk save"));
    // and whoever has lifted it and then stays has it back with the next one
    there.run("git", &["worktree", "unlock", "."]);
    there.run("cflk", &["save"]);
    assert!(ben.fails("git", &remove).contains("cflk save"));
    there.run("git", &["worktree", "unlock", "."]);
    ben.run("git", &remove);
    assert!(!there.repo.exists());
    // what was left of it goes with the next `cflk open`; it held the open content
    let left = ben.repo.join(".git/cflk/worktrees/second");
    assert!(left.exists());
    ben.run("cflk", &["open"]);
    assert!(!left.exists());
    anna.run("cflk", &["open"]);
    assert_eq!(anna.read("law/a.txt"), "nearly lost\n");
    // one that somebody keeps for his own reasons stays kept
    let third = second(&ben, "third");
    ben.run("git", &["worktree", "lock", "--reason", "mine", "../third"]);
    third.run("cflk", &["open"]);
    third.run("cflk", &["save"]);
    assert!(ben
        .fails("git", &["worktree", "remove", "../third"])
        .contains("mine"));
}

#[test]
fn a_commit_that_never_came_to_the_forge_outlives_its_working_copy() {
    let w = World::new();
    let (anna, ben, there) = world(&w);
    there.run("cflk", &["open"]);
    there.write("law/a.txt", "only here\n");
    w.refuse(true);
    there.fails("cflk", &["save"]);
    w.refuse(false);
    assert!(ben
        .fails("git", &["worktree", "remove", "../second"])
        .contains("cflk save"));
    ben.run("git", &["worktree", "remove", "-f", "-f", "../second"]);
    let said = ben.run("cflk", &["open"]);
    assert!(
        said.contains("law: this was open in the working copy second, which is gone"),
        "{said}"
    );
    assert!(!said.contains("pass.txt: this"), "{said}");
    // as it says: make it again
    let again = second(&ben, "second");
    again.run("cflk", &["open"]);
    assert_eq!(again.read("law/a.txt"), "only here\n");
    again.run("cflk", &["save"]);
    anna.run("cflk", &["open"]);
    assert_eq!(anna.read("law/a.txt"), "only here\n");
}

#[test]
fn it_may_be_moved() {
    let w = World::new();
    let (anna, ben, there) = world(&w);
    there.run("cflk", &["open"]);
    there.run("git", &["worktree", "unlock", "."]); // or git leaves it where it is
    std::fs::create_dir(ben.home.join("deep")).unwrap();
    ben.run("git", &["worktree", "move", "../second", "../deep/third"]);
    let there = at(&ben, &ben.home.join("deep/third"));
    there.write("law/a.txt", "from another place\n");
    assert!(there
        .run("cflk", &["status"])
        .contains("1 change(s) not saved yet"));
    let mut c = there.command("git", &["status", "--porcelain"]);
    let o = c.current_dir(there.repo.join("law")).output().unwrap();
    assert_eq!(world::good(o, &["status"]), " M a.txt\n");
    there.run("cflk", &["save"]);
    anna.run("cflk", &["open"]);
    assert_eq!(anna.read("law/a.txt"), "from another place\n");
}

#[test]
fn what_lies_next_door_is_not_fetched_again() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    let film: Vec<u8> = (0..3u32 << 18)
        .flat_map(|n| n.wrapping_mul(2654435761).to_le_bytes())
        .collect();
    anna.write("law/film.mp4", &film);
    let text: String = (0..40_000u64)
        .map(|n| format!("{}\n", n.wrapping_mul(0x9E37_79B9_7F4A_7C15)))
        .collect();
    anna.write("law/long.txt", &text);
    anna.run("cflk", &["lock", "law"]);
    let mut ben = w.person("ben");
    ben.run("cflk", &["open"]);
    // now the forge has lost the film, and is asked for no block
    std::fs::remove_dir_all(w.forge().join("lfs")).unwrap();
    let trace = ben.home.join("trace");
    ben.more
        .push(("GIT_TRACE".into(), trace.display().to_string()));
    let there = second(&ben, "second");
    there.run("cflk", &["open"]);
    assert!(std::fs::read(there.repo.join("law/film.mp4")).unwrap() == film);
    assert!(there.read("law/long.txt") == text);
    let asked = std::fs::read_to_string(&trace).unwrap();
    // git was sent to the first working copy for it
    let there_it_lies = format!("/work/.git/cflk/{}/git ", ben.id("law"));
    let sent = |l: &str| l.contains(" fetch ") && l.contains(&there_it_lies);
    assert!(asked.lines().any(sent), "not fetched from next door");
    assert!(
        !asked.contains("--filter=blob:none"),
        "a block came from the forge"
    );
    assert!(there.run("cflk", &["status"]).trim_end().ends_with("saved"));
}

#[test]
fn what_is_locked_in_one_is_not_locked_once_more_in_the_other() {
    let w = World::new();
    let anna = w.person("anna");
    anna.write("law/a.txt", "one\n");
    anna.begin();
    let there = second(&anna, "second");
    assert!(there.has("law/a.txt"));
    anna.run("cflk", &["lock", "law"]);
    let said = there.fails("cflk", &["lock", "law"]);
    assert!(said.contains("is locked in another working copy"), "{said}");
    // and the other way round: locked in the second one, opened in the first
    there.write("tax/b.txt", "two\n");
    there.run("cflk", &["lock", "tax"]);
    let said = anna.fails("git", &["worktree", "remove", "../second"]);
    assert!(said.contains("cflk save"), "{said}");
    anna.run("cflk", &["open"]);
    assert_eq!(anna.read("tax/b.txt"), "two\n");
}

#[test]
fn a_repository_without_a_main_working_copy_has_them_too() {
    let w = World::new();
    let (anna, ben, _) = world(&w);
    let bare = ben.home.join("bare.git");
    let url = format!("file://{}", w.forge().display());
    ben.run(
        "git",
        &["clone", "-q", "--bare", &url, bare.to_str().unwrap()],
    );
    for relative in ["false", "true"] {
        let repo = ben.home.join(format!("of-{relative}"));
        let mut c = ben.command(
            "git",
            &[
                "-c",
                &format!("worktree.useRelativePaths={relative}"),
                "worktree",
                "add",
                "-q",
            ],
        );
        let o = c.arg(&repo).current_dir(&bare).output().unwrap();
        world::good(o, &["worktree"]);
        let there = at(&ben, &repo);
        there.run("cflk", &["open"]);
        there.write("law/a.txt", relative);
        let o = there
            .command("cflk", &["save"])
            .current_dir(repo.join("law"))
            .output();
        world::good(o.unwrap(), &["save"]);
        anna.run("cflk", &["open"]);
        assert_eq!(anna.read("law/a.txt"), relative);
    }
}

/// What stands on no branch any more, and what nobody can tell.
#[test]
fn what_was_put_aside_outlives_its_working_copy_too() {
    let w = World::new();
    let (_, ben, there) = world(&w);
    there.run("cflk", &["open"]);
    let law = |args: &[&str]| there.run("cflk", &[&["git", "law"], args].concat());
    law(&["checkout", "-q", "--detach"]);
    there.write("law/a.txt", "a try\n");
    law(&["commit", "-qam", "a try"]);
    law(&["checkout", "-q", "main"]);
    ben.run("git", &["worktree", "remove", "-f", "-f", "../second"]);
    let said = ben.run("cflk", &["open"]);
    let left = ben.repo.join(".git/cflk/worktrees/second");
    assert!(
        said.contains("cflk: law: this was open in the working copy second"),
        "{said}"
    );
    assert!(said.contains(&format!("`rm -r {}`", left.display())));
    // as it says: whoever does not need it
    std::fs::remove_dir_all(&left).unwrap();
    assert!(!ben.run("cflk", &["open"]).contains("put aside"));
    // one without a memo is not even known by name
    let third = second(&ben, "third");
    third.run("cflk", &["open"]);
    let home = ben.repo.join(".git/cflk/worktrees/third");
    let id = third.id("pass.txt");
    std::fs::remove_file(home.join(&id).join("memo.json")).unwrap();
    ben.run("git", &["worktree", "remove", "-f", "-f", "../third"]);
    let said = ben.run("cflk", &["open"]);
    assert!(
        said.contains(&format!("cflk: {id}: this was open")),
        "{said}"
    );
    assert!(home.join(&id).join("git").exists());
}
