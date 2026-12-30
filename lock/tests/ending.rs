//! A locked folder becomes an ordinary one again.

mod world;
use world::{Person, World};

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

#[test]
fn what_was_unlocked_in_one_working_copy_is_free_there() {
    let w = World::new();
    let (anna, _) = world(&w);
    let repo = anna.home.join("second");
    anna.run("git", &["worktree", "add", "-q", repo.to_str().unwrap()]);
    let there = Person {
        world: &w,
        name: "anna".into(),
        home: anna.home.clone(),
        repo,
        more: vec![],
    };
    there.run("cflk", &["open"]);
    anna.run("cflk", &["unlock", "law"]);
    send(&anna);
    assert!(there.has("law/.git"));
    let main = anna.run("git", &["branch", "--show-current"]);
    // the two share the ignore list, so git sees the files here and would not write over them
    let said = there.fails("git", &["merge", "-q", main.trim()]);
    assert!(said.contains("would be overwritten"), "{said}");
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
    assert!(anna.fails("git", &remove).contains("contains modified"));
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
    let repo = ben.home.join("second");
    ben.run("git", &["worktree", "add", "-q", repo.to_str().unwrap()]);
    let there = Person {
        world: &w,
        name: "ben".into(),
        home: ben.home.clone(),
        repo,
        more: vec![],
    };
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
