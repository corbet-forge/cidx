//! A locked folder becomes an ordinary one again.

mod world;
use world::{bad_git, with_bad_git, Person, World};

fn film() -> Vec<u8> {
    (0..3u32 << 17)
        .flat_map(|n| n.wrapping_mul(2654435761).to_le_bytes())
        .collect()
}

/// Anna has locked a folder, one in it and a file; Ben has them open.
fn world(w: &World) -> (Person<'_>, Person<'_>) {
    let anna = w.person("anna");
    anna.write(".gitignore", "secret*\n");
    anna.begin();
    anna.write("law/a.txt", "one\n");
    anna.write("law/Über uns.txt", "two\n");
    anna.write("law/film.mp4", film());
    anna.write("law/run.sh", "#!/bin/sh\n");
    anna.write("law/court/b.txt", "deep\n");
    anna.write("pass.txt", "a number\n");
    anna.write("card.txt", "another number\n");
    anna.run(
        "cflk",
        &["lock", "law/court", "law", "pass.txt", "card.txt"],
    );
    // a file that the repository around it would leave out
    anna.write("law/secret.txt", "in it all the same\n");
    anna.run("cflk", &["git", "law", "add", "-f", "secret.txt"]);
    anna.run("cflk", &["save"]);
    let ben = w.person("ben");
    ben.run("cflk", &["open"]);
    (anna, ben)
}

/// A further working copy of the same repository.
fn beside<'a>(p: &Person<'a>, name: &str) -> Person<'a> {
    let repo = p.home.join(name);
    p.run("git", &["worktree", "add", "-q", repo.to_str().unwrap()]);
    Person {
        world: p.world,
        name: p.name.clone(),
        home: p.home.clone(),
        repo,
        more: vec![],
    }
}

fn send(p: &Person) {
    p.run("git", &["commit", "-qm", "an ordinary folder again"]);
    p.run("git", &["push", "-q", "origin", "HEAD"]);
}

#[test]
fn a_folder_is_an_ordinary_one_again_for_everybody() {
    let w = World::new();
    let (anna, ben) = world(&w);
    let number = anna.id("law");
    anna.write("law/a.txt", "not saved yet\n");
    anna.write("law/.gitignore", "*.log\n");
    anna.write("law/noise.log", "stays out\n");
    let said = anna.run("cflk", &["unlock", "law"]);
    assert!(said.contains("law is an ordinary one again"), "{said}");
    assert!(!anna.has("law/.git"));
    let noted = anna.run(
        "git",
        &[
            "-c",
            "core.quotePath=false",
            "diff",
            "--cached",
            "--name-only",
        ],
    );
    for n in [
        "law/a.txt",
        "law/Über uns.txt",
        "law/film.mp4",
        "law/run.sh",
        "law/secret.txt",
        "law/.gitattributes",
    ] {
        assert!(noted.lines().any(|l| l == n), "{n}: {noted}");
    }
    // what is locked in it stays locked and out of sight, and so does everything else
    assert!(
        !noted.contains("court") && !noted.contains("noise"),
        "{noted}"
    );
    send(&anna);
    assert_eq!(anna.run("git", &["status", "--porcelain"]), "");
    let status = anna.run("cflk", &["status"]);
    assert_eq!(
        status.lines().filter(|l| l.ends_with("saved")).count(),
        3,
        "{status}"
    );
    assert!(!status.contains(&number), "{status}");
    // the forge has the film openly now, and git lays it out by its own means
    assert!(anna
        .run("git", &["lfs", "ls-files"])
        .contains("law/film.mp4"));

    // Ben pulls first: git would write over what lies there, so it refuses; then as it says
    let said = ben.fails("git", &["pull", "-q"]);
    assert!(said.contains("law/a.txt"), "{said}");
    let said = ben.run("cflk", &["open"]);
    assert!(said.contains("law is an ordinary one again, somebody has unlocked it; its files come with the next `git pull`"), "{said}");
    assert!(!ben.has("law/.git") && !ben.has("law/a.txt") && ben.has("law/court/b.txt"));
    ben.run("git", &["pull", "-q"]);
    assert_eq!(ben.read("law/a.txt"), "not saved yet\n");
    assert!(std::fs::read(ben.repo.join("law/film.mp4")).unwrap() == film());
    assert_eq!(ben.run("git", &["status", "--porcelain"]), "");
    // from here on it is worked with as with every other one
    ben.write("law/a.txt", "from Ben\n");
    ben.run("git", &["commit", "-qam", "open"]);
    ben.write("law/court/b.txt", "still locked\n");
    ben.run("cflk", &["save"]);
    anna.run("cflk", &["open"]);
    assert_eq!(anna.read("law/court/b.txt"), "still locked\n");
    ben.run("git", &["push", "-q"]);

    // whoever comes later never hears of it
    let carl = w.person("carl");
    assert!(carl
        .run("cflk", &["open"])
        .contains("3 newly opened, 3 open here, 0 stay locked"));
    assert_eq!(carl.read("law/court/b.txt"), "still locked\n");
    assert!(!carl.has("law/.git"));
    let status = carl.run("cflk", &["status"]);
    assert!(status.lines().all(|l| l.ends_with("saved")), "{status}");
    // its name is free for a new lock
    carl.run("cflk", &["lock", "law"]);
    assert_ne!(carl.id("law"), number);
}

#[test]
fn whoever_has_not_saved_loses_nothing() {
    let w = World::new();
    let (anna, ben) = world(&w);
    // Anna has saved something since that Ben has not seen
    anna.write("law/run.sh", "#!/bin/sh -e\n");
    ben.write("law/a.txt", "Ben is at it\n");
    ben.write("law/new.txt", "from Ben\n");
    anna.run("cflk", &["unlock", "law"]);
    // the ordinary one is not at the forge yet
    assert!(ben
        .run("cflk", &["open"])
        .contains("The same command here too"));
    send(&anna);
    for _ in 0..2 {
        let said = ben.fails("cflk", &["save"]);
        assert!(
            said.contains("law, main: somebody has made an ordinary one of it again"),
            "{said}"
        );
        assert_eq!(ben.read("law/a.txt"), "Ben is at it\n");
    }
    let status = ben.run("cflk", &["status"]);
    assert!(
        status.contains("1 commit(s) not at the forge yet"),
        "{status}"
    );
    for how in [&["save"][..], &["move", "law", "rights"]] {
        assert!(ben.fails("cflk", how).contains("The same command here too"));
    }
    // git itself in there is told the same, and out here it writes over nothing
    let push = ben
        .command("git", &["push"])
        .current_dir(ben.repo.join("law"))
        .output();
    let said = String::from_utf8_lossy(&push.unwrap().stderr).to_string();
    assert!(said.contains("The same command here too"), "{said}");
    ben.fails("git", &["pull", "-q"]);
    ben.run("cflk", &["open"]);
    assert_eq!(ben.read("law/a.txt"), "Ben is at it\n");
    // as it says
    ben.run("cflk", &["unlock", "law"]);
    assert_eq!(ben.read("law/run.sh"), "#!/bin/sh -e\n");
    ben.run("git", &["commit", "-qm", "what was not saved"]);
    let said = ben.fails("git", &["pull", "-q", "--no-rebase"]);
    assert!(said.contains("law/a.txt"), "{said}");
    let both = ben.read("law/a.txt");
    assert!(
        both.contains("Ben is at it") && both.contains("one\n"),
        "{both}"
    );
    // only what both have changed
    let left = ben.run("git", &["diff", "--name-only", "--diff-filter=U"]);
    assert_eq!(left, "law/a.txt\n");
    ben.write("law/a.txt", "both\n");
    ben.run("git", &["commit", "-qam", "joined"]);
    ben.run("git", &["push", "-q"]);
    anna.run("git", &["pull", "-q"]);
    assert_eq!(anna.read("law/new.txt"), "from Ben\n");
}

/// Somebody pulls before he has asked `cflk`, and git joins: there it writes over hidden files without asking.
#[test]
fn git_has_brought_the_ordinary_one_already() {
    let w = World::new();
    let (anna, ben) = world(&w);
    let number = anna.id("law");
    ben.write("own.txt", "Ben\n");
    ben.run("git", &["add", "own.txt"]);
    ben.run("git", &["commit", "-qm", "of his own"]);
    anna.write("law/a.txt", "newer\n");
    for what in ["law", "pass.txt", "card.txt"] {
        anna.run("cflk", &["unlock", what]);
    }
    send(&anna);
    // refused at the forge, and so only here
    ben.write("law/b.txt", "too late\n");
    ben.fails("cflk", &["save"]);
    ben.run("git", &["pull", "-q", "--no-rebase"]);
    assert_eq!(ben.read("law/a.txt"), "newer\n");
    // known to be unlocked since the forge has refused it: any command lets go of it
    let said = ben.run("cflk", &["status"]);
    assert!(said.contains("law is an ordinary one again"), "{said}");
    // The others are not known to be. Both commands ask the forge first: the usual advice, to take it out of git's list, would be wrong here.
    assert!(said.contains("lies open in the repository around it too"));
    let done = ben.run("cflk", &["unlock", "pass.txt"]);
    assert!(done.contains("its files are here already"), "{done}");
    let done = ben.run("cflk", &["save"]);
    assert!(done.contains("card.txt is an ordinary one again"), "{done}");
    let history = format!("cflk/{number}");
    let word = format!(
        "What was saved here and never came to the forge is not in it: `cflk git {history} log main`"
    );
    assert!(said.contains(&word), "{said}");
    let mine = ben.run("cflk", &["git", &history, "show", "main:b.txt"]);
    assert_eq!(mine, "too late\n");
    assert!(!ben.has("law/.git"));
    let seen = ben.run("git", &["status", "--porcelain"]);
    assert_eq!(seen, "?? law/b.txt\n");
    ben.write("law/a.txt", "from Ben\n");
    ben.run("git", &["add", "law"]);
    ben.run("git", &["commit", "-qm", "as always"]);
    assert!(ben.run("cflk", &["open"]).contains("1 open here"));
}

#[test]
fn nothing_goes_before_the_ordinary_one_can_come() {
    let w = World::new();
    let (anna, ben) = world(&w);
    anna.run("cflk", &["unlock", "law"]);
    for _ in 0..2 {
        let said = ben.run("cflk", &["open"]);
        assert!(
            said.contains(
                "law: somebody has unlocked it; as soon as the ordinary one is at the forge"
            ),
            "{said}"
        );
        assert_eq!(ben.read("law/a.txt"), "one\n");
        assert!(ben.run("cflk", &["save"]).contains("law: nothing new"));
    }
    // Before Ben looks again it is locked anew, so the ordinary one never comes to him
    send(&anna);
    anna.run("cflk", &["lock", "law"]);
    send(&anna);
    let said = ben.run("cflk", &["open"]);
    assert!(said.contains("law is an ordinary one again"), "{said}");
    assert_eq!(ben.id("law"), anna.id("law"));
    assert_eq!(ben.read("law/a.txt"), "one\n");
    assert_eq!(ben.read("law/court/b.txt"), "deep\n");
    ben.run("git", &["pull", "-q"]);
    assert_eq!(ben.run("git", &["status", "--porcelain"]), "");
}

#[test]
fn the_older_versions_can_still_be_read() {
    let w = World::new();
    let (anna, ben) = world(&w);
    anna.write("law/a.txt", "newer\n");
    anna.write("law/film.mp4", b"a small one now\0");
    anna.run("cflk", &["save"]);
    let old = format!("cflk/{}", anna.id("law"));
    assert!(anna
        .fails("cflk", &["git", &old, "log"])
        .contains("for a locked one"));
    anna.run("cflk", &["unlock", "law"]);
    send(&anna);
    ben.run("cflk", &["open"]);
    let carl = w.person("carl");
    carl.run("cflk", &["open"]);
    for p in [&anna, &ben, &carl] {
        let all = p.run("cflk", &["git", &old, "log", "--format=%s"]);
        assert_eq!(all.lines().count(), 3, "{all}");
        assert_eq!(
            p.run("cflk", &["git", &old, "show", "HEAD~2:a.txt"]),
            "one\n"
        );
        // there is nothing to lay out, and the folder somebody stands in is another one
        p.fails("cflk", &["git", &old, "checkout", "HEAD", "--", "a.txt"]);
        assert_eq!(p.run("git", &["status", "--porcelain"]), "");
        assert!(!p.run("cflk", &["status"]).contains(&old[5..]));
    }
    // a big file of an older version, by the way of git-lfs
    let tar = carl.home.join("old.tar");
    let made = [
        "git",
        &old,
        "archive",
        "-o",
        tar.to_str().unwrap(),
        "HEAD~2",
        "film.mp4",
    ];
    carl.run("cflk", &made);
    let tar = std::fs::read(tar).unwrap();
    let film = film();
    assert!(tar.windows(4096).any(|w| w == &film[..4096]));
}

#[test]
fn a_single_file_too_and_its_neighbour_stays_hidden() {
    let w = World::new();
    let (anna, ben) = world(&w);
    anna.run("cflk", &["unlock", "pass.txt"]);
    anna.write("card.txt~", "a copy of an editor\n");
    anna.write("card.txt.bak", "another one\n");
    anna.write(".goutputstream-1", "content of the locked one\n");
    assert_eq!(anna.run("git", &["status", "--porcelain"]), "A  pass.txt\n");
    send(&anna);
    ben.run("cflk", &["open"]);
    assert!(!ben.has("pass.txt"));
    ben.run("git", &["pull", "-q"]);
    assert_eq!(ben.read("pass.txt"), "a number\n");
    assert_eq!(ben.run("git", &["status", "--porcelain"]), "");
    ben.write("pass.txt", "a new number\n");
    ben.run("git", &["commit", "-qam", "open"]);
    assert!(!ben.run("cflk", &["status"]).contains("pass.txt"));
}

#[test]
fn one_in_a_locked_folder_goes_into_that() {
    let w = World::new();
    let (anna, ben) = world(&w);
    // Carl may open only the inner one
    let carl = w.person("carl");
    w.keys
        .lock()
        .unwrap()
        .refused
        .insert(("carl".into(), format!("cflk-{}", anna.id("law"))));
    carl.run("cflk", &["open"]);
    assert!(carl.has("law/court/b.txt") && !carl.has("law/a.txt"));
    ben.write("law/a.txt", "Ben is at it out here\n");
    let said = anna.run("cflk", &["unlock", "law/court"]);
    assert!(said.contains("belongs to the locked folder law"), "{said}");
    anna.write("law/court/b.txt", "with the key of law\n");
    anna.run("cflk", &["save"]);
    assert_eq!(anna.run("git", &["status", "--porcelain"]), "");
    ben.run("cflk", &["open"]);
    assert!(!ben.has("law/court/.git"));
    ben.run("cflk", &["save"]);
    assert_eq!(ben.read("law/court/b.txt"), "with the key of law\n");
    assert_eq!(
        ben.run("cflk", &["git", "law", "status", "--porcelain"]),
        ""
    );
    anna.run("cflk", &["open"]);
    assert_eq!(anna.read("law/a.txt"), "Ben is at it out here\n");
    // for Carl it is still nothing that may go into the repository openly
    let said = carl.run("cflk", &["open"]);
    assert!(said.contains("which is not open here"), "{said}");
    carl.write("law/court/b.txt", "changed\n");
    assert_eq!(carl.run("git", &["status", "--porcelain"]), "");
    assert!(carl
        .run("cflk", &["status"])
        .contains("which is not open here"));
}

/// Somebody is on a branch of his own in the folder around it, and that follows none. Which one he will join cannot be known, so any branch that has it there counts.
#[test]
fn one_in_a_locked_folder_comes_by_any_branch_of_that() {
    let w = World::new();
    let (anna, ben) = world(&w);
    ben.run("cflk", &["git", "law", "switch", "-q", "-c", "own"]);
    anna.run("cflk", &["unlock", "law/court"]);
    // it is said there, but no branch has the files yet
    let said = ben.run("cflk", &["open"]);
    assert!(
        ben.has("law/court/.git") && ben.has("law/court/b.txt"),
        "{said}"
    );
    anna.run("cflk", &["save"]);
    let said = ben.run("cflk", &["open"]);
    assert!(
        !ben.has("law/court/.git") && !ben.has("law/court/b.txt"),
        "{said}"
    );
    ben.run("cflk", &["git", "law", "merge", "-q", "origin/main"]);
    assert_eq!(ben.read("law/court/b.txt"), "deep\n");
}

#[test]
fn what_was_unlocked_in_one_working_copy_is_free_there() {
    let w = World::new();
    let (anna, _) = world(&w);
    let there = beside(&anna, "second");
    there.run("cflk", &["open"]);
    anna.run("cflk", &["unlock", "law"]);
    send(&anna);
    assert!(there.has("law/.git"));
    let main = anna.run("git", &["branch", "--show-current"]);
    // the two share the ignore list, so git sees the files here and would not write over them
    let said = there.fails("git", &["merge", "-q", main.trim()]);
    assert!(said.contains("\tlaw/"), "{said}");
    let said = there.run("cflk", &["open"]);
    assert!(said.contains("its files come with the next"), "{said}");
    assert!(!there.has("law/a.txt") && there.has("law/court/b.txt"));
    there.run("git", &["merge", "-q", main.trim()]);
    assert_eq!(there.read("law/a.txt"), "one\n");
    assert_eq!(there.run("git", &["status", "--porcelain"]), "");
    let status = there.run("cflk", &["status"]);
    assert!(status.lines().all(|l| l.ends_with("saved")), "{status}");
    // with nothing locked in it any more git sees all that lies there, and may remove it again
    let remove = ["worktree", "remove", "../second"];
    for what in ["law/court", "pass.txt", "card.txt"] {
        assert!(anna.fails("git", &remove).contains("cflk save"));
        there.run("cflk", &["unlock", what]);
    }
    // git has a reason of its own: nobody has committed that yet
    assert!(!anna.fails("git", &remove).contains("cflk save"));
    there.run("git", &["commit", "-qm", "all open"]);
    anna.run("git", &remove);
    let left = anna.repo.join(".git/cflk/worktrees/second");
    assert!(left.exists());
    assert!(!anna.run("cflk", &["open"]).contains("this was open"));
    assert!(!left.exists());
}

/// A further working copy has a new branch, and mostly that follows none at the forge. The ordinary folder comes from another computer.
#[test]
fn a_branch_that_follows_nothing_gets_it_too() {
    let w = World::new();
    let (anna, ben) = world(&w);
    let there = beside(&ben, "second");
    there.run("cflk", &["open"]);
    anna.run("cflk", &["unlock", "law"]);
    let said = there.run("cflk", &["open"]);
    assert!(said.contains("as soon as the ordinary one"), "{said}");
    assert!(there.has("law/a.txt"));
    send(&anna);
    let locked = || there.run("git", &["for-each-ref", "refs/remotes/origin/cflk"]);
    let before = locked();
    let said = there.run("cflk", &["open"]);
    assert!(said.contains("its files come with the next"), "{said}");
    assert!(!there.has("law/a.txt") && there.has("law/court/b.txt"));
    // all branches of the forge were asked for, but not the locked ones: an archive would come along
    assert_eq!(locked(), before);
    // it goes forward only, so git would not have written over hidden files
    there.run("git", &["merge", "-q", "--ff-only", "origin/main"]);
    assert_eq!(there.read("law/a.txt"), "one\n");
    assert_eq!(there.run("git", &["status", "--porcelain"]), "");
}

#[test]
fn others_are_faster_or_the_line_breaks() {
    let w = World::new();
    let (anna, ben) = world(&w);
    ben.write("law/from-ben.txt", "just before\n");
    ben.run("cflk", &["save"]);
    w.refuse(true);
    anna.fails("cflk", &["unlock", "law"]);
    w.refuse(false);
    assert!(anna.has("law/.git"));
    assert!(anna.run("cflk", &["status"]).contains("law  "));
    anna.run("cflk", &["unlock", "law"]);
    assert_eq!(anna.read("law/from-ben.txt"), "just before\n");
    let noted = anna.run("git", &["diff", "--cached", "--name-only"]);
    assert!(noted.contains("law/from-ben.txt"), "{noted}");
    assert!(anna
        .fails("cflk", &["unlock", "law"])
        .contains("is not locked, or not open here"));
}

/// Before the files go, the forge is asked whether the ordinary ones are there, and that can take long. Meanwhile somebody goes on writing.
#[test]
fn what_is_written_while_the_forge_is_asked_stays() {
    let w = World::new();
    let (anna, ben) = world(&w);
    anna.run("cflk", &["unlock", "law"]);
    send(&anna);
    let file = ben.repo.join("law/a.txt");
    let write = format!("REAL \"$@\"; echo mine >> '{}'; exit 0", file.display());
    let dir = bad_git(&ben, "--no-prune origin +refs/heads/main:", &write);
    let (_, said) = with_bad_git(&ben, &dir, &["open"]);
    assert_eq!(ben.read("law/a.txt"), "one\nmine\n", "{said}");
    assert!(ben.has("law/run.sh") && ben.has("law/.git"), "{said}");
    // and it goes the way of all that is not saved
    ben.run("cflk", &["unlock", "law"]);
    assert_eq!(ben.read("law/a.txt"), "one\nmine\n");
    assert!(!ben.has("law/.git"));
}

/// Two working copies share the ignore list. When the one has unlocked a folder, the other one does not lose its files before the ordinary ones are at the forge: until then
/// nobody has committed them, or that commit may still be taken back.
#[test]
fn another_working_copy_waits_for_the_ordinary_one_too() {
    let w = World::new();
    let (anna, _) = world(&w);
    let there = beside(&anna, "second");
    there.run("cflk", &["open"]);
    anna.run("cflk", &["unlock", "law"]);
    for _ in 0..2 {
        there.run("cflk", &["open"]);
        assert!(there.has("law/a.txt") && there.has("law/.git"));
        // it is not hidden here any more, so git would note a pointer to it, which nobody could follow
        there.run("git", &["add", "-A"]);
        let said = there.fails("git", &["commit", "-qm", "all"]);
        assert!(said.contains("lies in law, which is locked"), "{said}");
        there.run("git", &["reset", "-q"]);
    }
    let main = anna.run("git", &["branch", "--show-current"]);
    anna.run("git", &["commit", "-qm", "ordinary, and not sent"]);
    there.run("cflk", &["open"]);
    assert!(there.has("law/a.txt") && there.has("law/.git"));
    // nor by a branch that follows that one, and not the forge; nor because the last thing that was fetched here came from there, while the forge does not answer
    there.run("git", &["branch", "-q", "--set-upstream-to", main.trim()]);
    there.run("cflk", &["open"]);
    assert!(there.has("law/a.txt") && there.has("law/.git"));
    there.run("git", &["branch", "-q", "--unset-upstream"]);
    there.run("git", &["fetch", "-q", ".", main.trim()]);
    let dir = bad_git(&there, "+refs/heads/*:refs/remotes/origin/*", "exit 1");
    with_bad_git(&there, &dir, &["open"]);
    assert!(there.has("law/a.txt") && there.has("law/.git"));
    // it goes away again, and the only open files are those here
    anna.run("git", &["reset", "-q", "--soft", "HEAD~1"]);
    there.run("cflk", &["open"]);
    assert_eq!(there.read("law/a.txt"), "one\n");
    anna.run("git", &["commit", "-qm", "ordinary"]);
    anna.run(
        "git",
        &["push", "-q", "origin", &format!("HEAD:{}", main.trim())],
    );
    there.run("cflk", &["open"]);
    assert!(!there.has("law/a.txt"));
    there.run("git", &["merge", "-q", "--ff-only", main.trim()]);
    assert_eq!(there.read("law/a.txt"), "one\n");
}

/// A branch from before the locking lies at the forge, and in it somebody has changed something in the folder. It was never joined, and it brings no ordinary folder back: going by
/// that one the files here would leave long before the others come.
#[test]
fn an_old_branch_brings_nothing_back() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    let commit = |name: &str, text: &str| {
        anna.write(name, text);
        anna.run("git", &["add", "-A"]);
        anna.run("git", &["commit", "-qm", text.trim()]);
        anna.run("git", &["push", "-q", "origin", "HEAD"]);
    };
    commit("law/a.txt", "one\n");
    anna.run("git", &["switch", "-qc", "draft"]);
    commit("law/a.txt", "a draft\n");
    anna.run("git", &["switch", "-q", "main"]);
    anna.run("cflk", &["lock", "law"]);
    commit("README.md", "law is locked\n");
    let ben = w.person("ben");
    ben.run("cflk", &["open"]);
    // it follows none at the forge, so all of them count
    ben.run("git", &["switch", "-q", "--no-track", "-c", "own"]);
    anna.run("cflk", &["unlock", "law"]);
    let said = ben.run("cflk", &["open"]);
    assert!(said.contains("as soon as the ordinary one"), "{said}");
    assert!(ben.has("law/a.txt") && ben.has("law/.git"));
    send(&anna);
    // It was fetched, and now that does not go: nobody knows whether it still holds. He hears why, or he would pull next, and git refuses that for the files that still lie here.
    ben.run("git", &["fetch", "-q"]);
    let left = ben.repo.join(".git/refs/remotes/origin/main.lock"); // as a killed `git fetch` leaves it
    std::fs::write(&left, "").unwrap();
    commit("more.txt", "more\n"); // or that lock is in nobody's way
    let said = ben.fails("cflk", &["open"]);
    assert!(
        said.contains("law: somebody has unlocked it, but") && said.contains("main.lock"),
        "{said}"
    );
    assert!(ben.has("law/a.txt") && ben.has("law/.git"));
    std::fs::remove_file(left).unwrap();
    let said = ben.run("cflk", &["open"]);
    assert!(said.contains("its files come with the next"), "{said}");
    ben.run("git", &["merge", "-q", "--ff-only", "origin/main"]);
    assert_eq!(ben.read("law/a.txt"), "one\n");
}

/// It was unlocked and locked anew on a branch of its own, and that one was joined afterwards. The branch it came into never had an ordinary one.
#[test]
fn it_came_and_went_on_a_branch_of_its_own() {
    let w = World::new();
    let (anna, ben) = world(&w);
    let first = anna.id("law");
    let main = anna.run("git", &["branch", "--show-current"]);
    let main = main.trim();
    anna.run("git", &["push", "-q", "origin", "HEAD"]);
    ben.run("git", &["pull", "-q"]);
    anna.run("git", &["switch", "-qc", "side"]);
    anna.run("cflk", &["unlock", "law"]);
    send(&anna);
    // his own branch has nothing of that
    ben.run("cflk", &["open"]);
    assert!(ben.has("law/a.txt") && ben.has("law/.git"));
    anna.run("cflk", &["lock", "law"]);
    send(&anna);
    anna.run("git", &["switch", "-q", main]);
    anna.run("git", &["merge", "-q", "--no-ff", "-m", "both", "side"]);
    anna.run("git", &["push", "-q", "origin", "HEAD"]);
    let said = ben.run("cflk", &["open"]);
    assert!(said.contains("law is an ordinary one again"), "{said}");
    assert!(ben.id("law") == anna.id("law") && ben.id("law") != first);
    assert_eq!(ben.read("law/a.txt"), "one\n");
}

/// Somebody unlocks it while he joins two branches, and commits both at once: neither of the two had it before.
#[test]
fn a_commit_that_joins_two_brings_it() {
    let w = World::new();
    let (anna, ben) = world(&w);
    let main = anna.run("git", &["branch", "--show-current"]);
    let main = main.trim();
    anna.run("git", &["push", "-q", "origin", "HEAD"]);
    ben.run("git", &["pull", "-q"]);
    anna.run("git", &["switch", "-qc", "side"]);
    for (branch, name) in [("side", "side.txt"), (main, "main.txt")] {
        anna.run("git", &["switch", "-q", branch]);
        anna.write(name, name);
        anna.run("git", &["add", name]);
        anna.run("git", &["commit", "-qm", name]);
    }
    anna.run("git", &["merge", "-q", "--no-ff", "--no-commit", "side"]);
    anna.run("cflk", &["unlock", "law"]);
    send(&anna);
    let said = ben.run("cflk", &["open"]);
    assert!(said.contains("law is an ordinary one again"), "{said}");
    ben.run("git", &["pull", "-q"]);
    assert_eq!(ben.read("law/a.txt"), "one\n");
}

/// Somebody works with a copy of the repository somewhere else (a fork), and his branch follows that one. Only the forge itself counts: what lies in the fork may be gone tomorrow.
#[test]
fn a_fork_does_not_say_that_the_ordinary_one_is_there() {
    let w = World::new();
    let (anna, ben) = world(&w);
    w.git(&["init", "-q", "--bare", "fork.git"]);
    let fork = w.forge().with_file_name("fork.git");
    let fork = &format!("file://{}", fork.display());
    ben.run("git", &["remote", "add", "fork", fork]);
    ben.run("git", &["push", "-q", "-u", "fork", "HEAD:main"]);
    anna.run("cflk", &["unlock", "law"]);
    anna.run("git", &["commit", "-qm", "an ordinary folder again"]);
    anna.run("git", &["push", "-q", fork, "HEAD:main"]);
    for _ in 0..2 {
        ben.run("cflk", &["open"]);
        assert!(ben.has("law/a.txt") && ben.has("law/.git"));
        ben.run("git", &["fetch", "-q", "fork"]);
    }
    anna.run("git", &["push", "-q", "origin", "HEAD:main"]);
    ben.run("cflk", &["open"]);
    assert!(!ben.has("law/a.txt"));
    ben.run("git", &["pull", "-q", "--ff-only"]);
    assert_eq!(ben.read("law/a.txt"), "one\n");
}

/// Locking it was killed in the moment in which the forge had just got it. With ordinary files beside that there would be two of them.
#[test]
fn a_locking_that_has_arrived_all_the_same_does_not_go_back() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("law/a.txt", "one\n");
    let dir = bad_git(
        &anna,
        "push --no-verify",
        "REAL \"$@\"; kill -9 $PPID; exit 0",
    );
    let (done, _) = with_bad_git(&anna, &dir, &["lock", "law"]);
    assert!(!done);
    let there = || w.git(&["-C", "forge.git", "for-each-ref", "refs/heads/cflk"]);
    assert!(!there().is_empty());
    let said = anna.fails("cflk", &["unlock", "law"]);
    assert!(said.contains("`cflk lock law`"), "{said}");
    assert!(anna.run("git", &["status", "--porcelain"]).is_empty());
    // as it says
    anna.run("cflk", &["lock", "law"]);
    anna.run("cflk", &["unlock", "law"]);
    send(&anna);
    let ben = w.person("ben");
    ben.run("cflk", &["open"]);
    assert_eq!(ben.read("law/a.txt"), "one\n");
    assert!(!ben.has("law/.git"));
}

/// The same, and this time the push itself is still at work: git does not end with the `cflk` that has started it. Whoever asks the forge now is told that it has nothing, and a
/// moment later it has. So the push is waited for.
#[test]
fn a_push_that_has_outlived_its_cflk_is_waited_for() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("law/a.txt", "one\n");
    let at = anna.home.join("on-its-way");
    let wait = format!(
        "kill -9 $PPID; : > '{0}'; while [ -e '{0}' ]; do sleep 0.05; done; exec REAL \"$@\"",
        at.display()
    );
    let dir = bad_git(&anna, "push --no-verify", &wait);
    let pause = || std::thread::sleep(std::time::Duration::from_millis(20));
    std::thread::scope(|s| {
        let locks = s.spawn(|| with_bad_git(&anna, &dir, &["lock", "law"]));
        while !at.exists() {
            pause();
        }
        let unlocks = s.spawn(|| anna.command("cflk", &["unlock", "law"]).output().unwrap());
        // long enough for one that does not wait
        for _ in 0..150 {
            pause();
            if unlocks.is_finished() {
                break;
            }
        }
        let early = unlocks.is_finished();
        std::fs::remove_file(&at).unwrap();
        let o = unlocks.join().unwrap();
        assert!(!locks.join().unwrap().0);
        let said = String::from_utf8_lossy(&o.stderr);
        assert!(!early, "{said}");
        assert!(
            !o.status.success() && said.contains("has arrived at the forge"),
            "{said}"
        );
    });
    // so there is one of it, and not two
    anna.run("cflk", &["lock", "law"]);
    assert!(anna.has("law/.git"));
    assert!(anna.run("cflk", &["status"]).contains("saved"));
}

/// An archive is on its way to the forge for hours. Whoever unlocks it meanwhile would leave a locked one there and an ordinary one here.
#[test]
fn nothing_is_unlocked_while_it_is_being_locked() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("law/a.txt", "one\n");
    let at = anna.home.join("on-its-way");
    let wait = format!(
        ": > '{0}'; while [ -e '{0}' ]; do sleep 0.05; done; exec REAL \"$@\"",
        at.display()
    );
    let dir = bad_git(&anna, "push --no-verify", &wait);
    std::thread::scope(|s| {
        let locks = s.spawn(|| with_bad_git(&anna, &dir, &["lock", "law"]));
        while !at.exists() {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let o = anna.command("cflk", &["unlock", "law"]).output().unwrap();
        std::fs::remove_file(&at).unwrap(); // first, or the other one waits for ever
        let (done, all) = locks.join().unwrap();
        let said = String::from_utf8_lossy(&o.stderr);
        assert!(
            !o.status.success() && said.contains("at this moment"),
            "{said}"
        );
        assert!(done, "{all}");
    });
    assert!(anna.run("cflk", &["status"]).contains("saved"));
}

/// Killed when this computer had only noted that it begins: the forge has heard nothing, so it is locked as before. The locked folder around it has to know that too,
/// or it would take in what only those may read who have the right to the inner one.
#[test]
fn one_that_only_began_is_locked_as_before() {
    let w = World::new();
    let (anna, _) = world(&w);
    anna.write(
        "law/court/c.txt",
        "what only the court may read, and nobody else\n",
    );
    anna.run("cflk", &["save"]);
    anna.remembers("law/court", "ending", true.into());
    std::fs::copy(
        anna.repo.join("law/court/c.txt"),
        anna.repo.join("law/copy.txt"),
    )
    .unwrap();
    let said = anna.fails("cflk", &["save"]);
    assert!(said.contains("has the same content as a file in"), "{said}");
    std::fs::remove_file(anna.repo.join("law/copy.txt")).unwrap();
    anna.run("cflk", &["save"]);
    anna.run("cflk", &["unlock", "law/court"]);
    assert!(!anna.has("law/court/.git") && anna.has("law/.git"));
}

#[test]
fn a_locking_that_broke_off_goes_back_too() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("law/a.txt", "one\n");
    anna.run("git", &["add", "law"]);
    anna.run("git", &["commit", "-qm", "open"]);
    // big files are at the forge, but no block of the folder: from here on a locking stays begun
    anna.write("law/film.mp4", film());
    w.refuse(true);
    anna.fails("cflk", &["lock", "law"]);
    w.refuse(false);
    if anna.has("law/.git") || anna.run("cflk", &["status"]).contains("law") {
        let said = anna.run("cflk", &["unlock", "law"]);
        assert!(
            said.contains("Nothing of it was at the forge yet"),
            "{said}"
        );
    }
    assert!(!anna.has("law/.git"));
    assert_eq!(anna.read("law/a.txt"), "one\n");
    let status = anna.run("git", &["status", "--porcelain"]);
    assert!(status.contains("law/film.mp4"), "{status}");
    anna.run("git", &["add", "law"]);
    anna.run("git", &["commit", "-qm", "still open"]);
    assert_eq!(anna.run("cflk", &["status"]).lines().count(), 0);
}

#[test]
fn big_files_need_git_lfs_out_there_too() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("law/film.mp4", film());
    anna.run("cflk", &["lock", "law"]);
    let hook = anna.repo.join(".git/hooks/pre-push");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(&hook, "#!/bin/sh\n# somebody's own\n").unwrap();
    let said = anna.fails("cflk", &["unlock", "law"]);
    assert!(said.contains("Hook already exists"), "{said}");
    std::fs::remove_file(&hook).unwrap();
    anna.run("git", &["config", "filter.lfs.clean", ""]);
    let said = anna.fails("cflk", &["unlock", "law"]);
    assert!(said.contains("git lfs install"), "{said}");
    // nothing has begun
    assert!(anna.has("law/.git"));
    assert!(w
        .person("ben")
        .run("cflk", &["open"])
        .contains("1 newly opened"));
    assert_eq!(anna.run("git", &["status", "--porcelain"]), "");
}

#[test]
fn big_files_that_were_left_out_are_fetched_first() {
    let w = World::new();
    let (_, mut ben) = world(&w);
    ben.more = vec![("GIT_LFS_SKIP_SMUDGE".into(), "1".into())];
    ben.write(
        "law/film.mp4",
        b"another one, and Anna has not seen it\0".repeat(40_000),
    );
    ben.run("cflk", &["save"]);
    let mut carl = w.person("carl");
    carl.more = ben.more.clone();
    carl.run("cflk", &["open"]);
    let size = |p: &Person| {
        std::fs::metadata(p.repo.join("law/film.mp4"))
            .unwrap()
            .len()
    };
    assert!(size(&carl) < 1000);
    // one that the forge does not give: it would go into the repository as a note that names nothing
    let there = w.forge().join("lfs");
    let aside = w.forge().join("lfs-aside");
    std::fs::rename(&there, &aside).unwrap();
    let said = carl.fails("cflk", &["unlock", "law"]);
    assert!(said.contains("so it stays locked"), "{said}");
    assert!(carl.has("law/.git"));
    std::fs::remove_dir_all(&there).ok();
    std::fs::rename(&aside, &there).unwrap();
    carl.run("cflk", &["unlock", "law"]);
    assert!(size(&carl) > 1_000_000);
}

/// Git was told not to look at a file (`git update-index --assume-unchanged`, or a clone that leaves out files), so it says nothing when somebody changes it. That is no saved one: it
/// stays, and with the same command here too it gets into the ordinary folder.
#[test]
fn a_change_that_git_was_told_not_to_see_stays() {
    for mark in ["--assume-unchanged", "--skip-worktree"] {
        let w = World::new();
        let (anna, ben) = world(&w);
        ben.run("cflk", &["git", "law", "update-index", mark, "a.txt"]);
        // one that is left out here is no loss
        let gone = ["git", "law", "update-index", "--skip-worktree", "run.sh"];
        ben.run("cflk", &gone);
        std::fs::remove_file(ben.repo.join("law/run.sh")).unwrap();
        ben.write("law/a.txt", "only on this computer\n");
        anna.run("cflk", &["unlock", "law"]);
        send(&anna);
        let said = ben.run("cflk", &["open"]);
        assert_eq!(ben.read("law/a.txt"), "only on this computer\n", "{said}");
        assert!(ben.has("law/.git"), "{mark}: {said}");
        let said = ben.run("cflk", &["status"]);
        assert!(said.contains("The same command here too"), "{mark}: {said}");
        // as it says; but everybody would get what he keeps to himself, and lose what is left out here
        for (name, see) in [("a.txt", mark), ("run.sh", "--skip-worktree")] {
            let no = ben.fails("cflk", &["unlock", "law"]);
            let told = format!("git was told to say nothing about {name}");
            assert!(no.contains(&told), "{mark}: {no}");
            let see = see.replacen("--", "--no-", 1);
            ben.run("cflk", &["git", "law", "update-index", &see, name]);
        }
        ben.run("cflk", &["git", "law", "restore", "run.sh"]);
        ben.run("cflk", &["unlock", "law"]);
        let now = ben.run("git", &["show", ":law/a.txt"]);
        assert_eq!(now, "only on this computer\n", "{mark}");
        assert_eq!(ben.read("law/run.sh"), "#!/bin/sh\n");
    }
}

/// Git knows a saved file again by its size and its time, and where somebody has set it so by nothing else. What a program has changed that gives the file its old time back is not seen by
/// that. So each of them is read once more before it goes.
#[test]
fn a_change_that_git_does_not_see_by_itself_stays() {
    let w = World::new();
    let (anna, ben) = world(&w);
    for (name, value) in [("core.trustctime", "false"), ("core.checkStat", "minimal")] {
        ben.run("git", &["config", "--global", name, value]);
    }
    let look = || ben.run("cflk", &["git", "law", "status", "--porcelain"]);
    // a while ago: git reads a file once more by itself when it is no older than its own list
    let time = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    let long_ago = || {
        let mut how = std::fs::File::options();
        let f = how.write(true).open(ben.repo.join("law/a.txt")).unwrap();
        f.set_modified(time).unwrap();
    };
    long_ago();
    assert_eq!(look(), "");
    ben.write("law/a.txt", "two\n");
    long_ago();
    assert_eq!(look(), "", "this does not show anything any more");
    anna.run("cflk", &["unlock", "law"]);
    send(&anna);
    // git would not tell him, so it is said here
    let said = ben.fails("cflk", &["open"]);
    assert!(
        said.contains("law: somebody has made an ordinary one"),
        "{said}"
    );
    assert_eq!(ben.read("law/a.txt"), "two\n");
    assert!(ben.has("law/.git") && ben.has("law/run.sh"));
    // as it says
    ben.run("cflk", &["unlock", "law"]);
    assert_eq!(ben.run("git", &["show", ":law/a.txt"]), "two\n");
}

/// The same the other way round: a clone that leaves out files, and a change that somebody keeps to himself.
#[test]
fn what_git_was_told_not_to_see_is_said_before_locking() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    for name in ["law/a.txt", "law/deep/b.txt", "tax/1.txt"] {
        anna.write(name, "one\n");
    }
    anna.run("git", &["add", "-A"]);
    anna.run("git", &["commit", "-qm", "three"]);
    let some = ["sparse-checkout", "set", "--no-cone", "/*", "!/law/deep/"];
    anna.run("git", &some);
    assert!(!anna.has("law/deep"));
    let mine = ["update-index", "--assume-unchanged", "tax/1.txt"];
    anna.run("git", &mine);
    anna.write("tax/1.txt", "only for me\n");
    let before = anna.run("git", &["ls-files", "-s"]);
    for (place, name) in [("law", "law/deep/b.txt"), ("tax", "tax/1.txt")] {
        let no = anna.fails("cflk", &["lock", place]);
        let told = format!("git was told to say nothing about {name}");
        assert!(no.contains(&told), "{no}");
        assert!(!anna.has(&format!("{place}/.git")));
    }
    assert_eq!(anna.run("git", &["ls-files", "-s"]), before);
    // as it says
    anna.run("git", &["sparse-checkout", "disable"]);
    let see = ["update-index", "--no-assume-unchanged", "tax/1.txt"];
    anna.run("git", &see);
    for place in ["law", "tax"] {
        anna.run("cflk", &["lock", place]);
    }
    let ben = w.person("ben");
    ben.run("cflk", &["open"]);
    assert_eq!(ben.read("law/deep/b.txt"), "one\n");
    assert_eq!(ben.read("tax/1.txt"), "only for me\n");
}

/// What the forge had of the place before it was locked does not bring the ordinary folder. Not a draft that was never joined and in which somebody had made the folder by himself, nor
/// the commit that made it first, when somebody has only not pulled that one yet.
#[test]
fn what_was_there_before_the_locking_brings_nothing() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    let [ben, cleo] = ["ben", "cleo"].map(|n| w.person(n));
    let commit = |p: &Person, name: &str, text: &str| {
        p.write(name, text);
        p.run("git", &["add", "-A"]);
        p.run("git", &["commit", "-qm", text.trim()]);
        p.run("git", &["push", "-q", "origin", "HEAD"]);
    };
    // whoever unlocks it later has never heard of this one
    cleo.run("git", &["switch", "-qc", "draft"]);
    commit(&cleo, "law/a.txt", "a draft\n");
    commit(&anna, "law/a.txt", "one\n");
    anna.run("cflk", &["lock", "law"]);
    commit(&anna, "README.md", "law is locked\n");
    // one is on a branch that follows none, the other one has not pulled yet
    let own = ["switch", "-q", "--no-track", "-c", "own", "origin/main"];
    // nor of this one: the forge does not have it any more by then, only who has fetched it before
    ben.run("git", &["switch", "-qc", "gone"]);
    commit(&ben, "law/a.txt", "another draft\n");
    ben.run("git", &["switch", "-q", "main"]);
    cleo.run("git", &["fetch", "-q"]);
    cleo.run("git", &own);
    w.git(&["-C", "forge.git", "update-ref", "-d", "refs/heads/gone"]);
    for p in [&ben, &cleo] {
        p.run("cflk", &["open"]);
    }
    assert!(!ben.run("git", &["log", "--oneline"]).contains("locked"));
    anna.run("cflk", &["unlock", "law"]);
    for p in [&ben, &cleo] {
        let said = p.run("cflk", &["open"]);
        assert!(
            p.has("law/a.txt") && p.has("law/.git"),
            "{}: {said}",
            p.name
        );
    }
    send(&anna);
    // with this git clears away by itself what the forge does not have any more
    cleo.run("git", &["config", "fetch.prune", "true"]);
    for p in [&ben, &cleo] {
        let said = p.run("cflk", &["open"]);
        assert!(said.contains("its files come with the next"), "{said}");
        p.run("git", &["merge", "-q", "--ff-only", "origin/main"]);
        assert_eq!(p.read("law/a.txt"), "one\n");
    }
}

/// Nobody has sent the repository around it yet, so the forge has only what is locked, and no branch that could bring the ordinary folder.
#[test]
fn a_forge_that_has_only_what_is_locked_brings_nothing() {
    let w = World::new();
    let anna = w.person("anna");
    anna.write("law/a.txt", "one\n");
    anna.write("README.md", "open to everybody\n");
    anna.run("git", &["add", "README.md"]);
    anna.run("git", &["commit", "-qm", "first"]);
    anna.run("cflk", &["lock", "law"]);
    let ben = w.person("ben");
    ben.run("cflk", &["open"]);
    // he is on a branch that follows none
    ben.run("git", &["config", "--remove-section", "branch.main"]);
    anna.run("cflk", &["unlock", "law"]);
    let said = ben.run("cflk", &["open"]);
    assert!(
        said.contains("as soon as the ordinary one is at the forge"),
        "{said}"
    );
    assert_eq!(ben.read("law/a.txt"), "one\n");
    send(&anna);
    let said = ben.run("cflk", &["open"]);
    assert!(!ben.has("law/a.txt") && !ben.has("law/.git"), "{said}");
    ben.run("git", &["pull", "-q", "origin", "main"]);
    assert_eq!(ben.read("law/a.txt"), "one\n");
}

/// It was unlocked and locked anew, and somebody has pulled both before he says `cflk open`. The ordinary one came and went for him without a file of it ever lying here.
#[test]
fn both_came_with_one_pull() {
    let w = World::new();
    let (anna, ben) = world(&w);
    let first = anna.id("law");
    anna.run("git", &["push", "-q", "origin", "HEAD"]);
    ben.run("git", &["pull", "-q"]);
    anna.run("cflk", &["unlock", "law"]);
    send(&anna);
    anna.run("cflk", &["lock", "law"]);
    send(&anna);
    ben.run("git", &["pull", "-q"]);
    let said = ben.run("cflk", &["open"]);
    assert!(said.contains("law is an ordinary one again"), "{said}");
    assert!(ben.id("law") == anna.id("law") && ben.id("law") != first);
    assert_eq!(ben.read("law/a.txt"), "one\n");
}
