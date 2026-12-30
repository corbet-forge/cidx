//! What people do with locked folders, and what the forge gets to see of it.

mod world;
use world::{files, holds, lfs_is_here, Person, World};

#[test]
fn a_folder_is_locked_and_the_next_person_opens_it() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write(
        "lawsuits/Contract with Miller.txt",
        "the secret sum is 4711\n",
    );
    anna.write("lawsuits/more/b.txt", "second secret\n");
    let said = anna.run("cflk", &["lock", "lawsuits"]);
    assert!(!said.contains("WARNING"), "{said}");

    // for the outer repository the folder is not there, and nothing of it can be committed by accident
    anna.run("git", &["add", "-A"]);
    assert_eq!(anna.run("git", &["status", "--porcelain"]), "");
    let all = w.all_the_forge_sees();
    // none of them too short: three letters stand by chance in any large block
    for secret in ["sum is 4711", "Miller", "second secret", "lawsuits", "anna"] {
        // "anna" stands in the open first commit
        assert_eq!(holds(&all, secret), secret == "anna", "{secret}");
    }

    let ben = w.person("ben");
    assert!(!ben.has("lawsuits"));
    let said = ben.run("cflk", &["open"]);
    assert!(said.contains("1 newly opened"), "{said}");
    assert_eq!(
        ben.read("lawsuits/Contract with Miller.txt"),
        "the secret sum is 4711\n"
    );

    // ordinary git in the folder, in both directions
    ben.write("lawsuits/more/b.txt", "changed by ben\n");
    ben.run("git", &["-C", "lawsuits", "commit", "-qam", "ben's change"]);
    ben.run("git", &["-C", "lawsuits", "push", "-q"]);
    anna.run("git", &["-C", "lawsuits", "pull", "-q"]);
    assert_eq!(anna.read("lawsuits/more/b.txt"), "changed by ben\n");
    assert!(anna
        .run("git", &["-C", "lawsuits", "log", "--format=%an %s"])
        .starts_with("ben ben's change\nanna Lock"));
    assert!(anna.run("cflk", &["status"]).contains("lawsuits  saved"));
}

#[test]
fn a_folder_in_a_folder_has_its_own_key() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("law/open to the office.txt", "office\n");
    anna.write("law/divorce/letter.txt", "only for anna\n");
    anna.run("cflk", &["lock", "law/divorce"]);
    anna.run("cflk", &["lock", "law"]);
    let inner = anna.id("law/divorce");
    // the outer folder does not hold the inner one
    assert_eq!(
        anna.run("git", &["-C", "law", "ls-files"]),
        "open to the office.txt\n"
    );

    let ben = w.person("ben");
    w.keys
        .lock()
        .unwrap()
        .refused
        .insert(("ben".into(), format!("cflk-{inner}")));
    let said = ben.run("cflk", &["open"]);
    assert!(
        said.contains("1 newly opened, 1 open here, 1 stay locked"),
        "{said}"
    );
    assert!(ben.has("law/open to the office.txt") && !ben.has("law/divorce"));

    // the right to the inner one alone is enough for the inner one
    let carl = w.person("carl");
    w.keys
        .lock()
        .unwrap()
        .refused
        .insert(("carl".into(), format!("cflk-{}", anna.id("law"))));
    carl.run("cflk", &["open"]);
    assert_eq!(carl.read("law/divorce/letter.txt"), "only for anna\n");
    assert!(!carl.has("law/open to the office.txt"));
    assert_eq!(carl.run("git", &["status", "--porcelain"]), "");
    // and when the other right comes later, both lie in each other
    w.keys.lock().unwrap().refused.clear();
    carl.run("cflk", &["open"]);
    assert!(carl.has("law/open to the office.txt"));
    assert_eq!(carl.run("git", &["-C", "law", "status", "--porcelain"]), "");

    // locked the other way round: first the outer folder, then one in it
    anna.write("law/will/w.txt", "the will\n");
    anna.run("cflk", &["save", "-m", "will"]);
    anna.run("cflk", &["lock", "law/will"]);
    assert_eq!(
        anna.run("git", &["-C", "law", "ls-files"]),
        "open to the office.txt\n"
    );
}

#[test]
fn a_single_file_is_locked() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("office/list [1].txt", "numbers\n");
    anna.write("office/lunch.txt", "soup\n");
    let said = anna.run("cflk", &["lock", "office/list [1].txt"]);
    assert!(!said.contains("WARNING"), "{said}");
    anna.run("git", &["add", "-A"]);
    anna.run("git", &["commit", "-qm", "lunch"]);
    anna.run("git", &["push", "-q", "origin", "HEAD:main"]);
    assert_eq!(
        anna.run("git", &["ls-files"]),
        "README.md\noffice/lunch.txt\n"
    );
    assert!(!holds(&w.all_the_forge_sees(), "numbers"));

    let ben = w.person("ben");
    ben.run("cflk", &["open"]);
    assert_eq!(ben.read("office/list [1].txt"), "numbers\n");
    ben.write("office/list [1].txt", "numbers\nmore\n");
    assert!(ben
        .run("cflk", &["save", "-m", "more", "office/list [1].txt"])
        .contains("saved"));
    anna.run("cflk", &["open"]);
    assert_eq!(anna.read("office/list [1].txt"), "numbers\nmore\n");
    assert_eq!(
        anna.run(
            "cflk",
            &["git", "office/list [1].txt", "log", "--format=%s"]
        ),
        "more\nLock\n"
    );
}

#[test]
fn a_big_file_goes_through_the_big_file_store_and_stays_neutral_in_size() {
    if !lfs_is_here() {
        return;
    }
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    let film: Vec<u8> = (0u32..3_000_000)
        .flat_map(|n| n.wrapping_mul(2_654_435_761).to_le_bytes())
        .collect();
    anna.write("films/holiday 1.mkv", &film);
    anna.write("films/note.txt", "small\n");
    anna.run("cflk", &["lock", "films"]);
    let there = files(&w.forge().join("lfs/objects"));
    assert_eq!(there.len(), 1);
    let size = there[0].metadata().unwrap().len();
    assert!(
        size > film.len() as u64 && size < film.len() as u64 + film.len() as u64 / 1000,
        "{size}"
    );
    assert!(!holds(&w.all_the_forge_sees(), "holiday"));

    let ben = w.person("ben");
    ben.run("cflk", &["open"]);
    assert!(std::fs::read(ben.repo.join("films/holiday 1.mkv")).unwrap() == film);
    // saved again without a change: nothing is sent a second time
    ben.write("films/note.txt", "changed\n");
    ben.run("cflk", &["save"]);
    assert_eq!(files(&w.forge().join("lfs/objects")).len(), 1);
    // no locked copy stays behind
    assert!(files(&ben.repo.join(".git/cflk/store/lfs/objects")).is_empty());
    // a second film with ordinary git: git-lfs asks cflk
    ben.write("films/second.mkv", &film[8..]);
    ben.run("git", &["-C", "films", "lfs", "track", "*.mkv"]);
    ben.run("git", &["-C", "films", "add", "."]);
    ben.run("git", &["-C", "films", "commit", "-qm", "second"]);
    ben.run("git", &["-C", "films", "push", "-q"]);
    anna.run("git", &["-C", "films", "pull", "-q"]);
    assert!(std::fs::read(anna.repo.join("films/second.mkv")).unwrap() == film[8..]);
    // a film that no version names any more: its note goes with the next tidying (the forge then clears the file)
    let notes = || {
        w.git(&[
            "-C",
            "forge.git",
            "ls-tree",
            "-r",
            "--name-only",
            &format!("refs/heads/cflk/{}", anna.id("films")),
            "l/",
        ])
        .lines()
        .count()
    };
    ben.run("git", &["-C", "films", "reset", "-q", "--hard", "HEAD~1"]);
    ben.run("git", &["-C", "films", "push", "-qf"]);
    assert_eq!(notes(), 2);
    ben.run("cflk", &["tidy", "films"]);
    assert_eq!(notes(), 1);

    // the second copies git-lfs keeps: gone, and everything goes on, an older version too
    let copies = |p: &world::Person| {
        files(
            &p.repo
                .join(".git/cflk")
                .join(p.id("films"))
                .join("git/lfs/objects"),
        )
        .len()
    };
    assert!(copies(&ben) > 0 || copies(&anna) > 0);
    assert!(anna
        .run("git", &["-C", "films", "status", "--porcelain"])
        .is_empty());
    anna.run("git", &["-C", "films", "reset", "-q", "--hard", "HEAD~1"]);
    anna.run("cflk", &["open"]);
    let said = anna.run("cflk", &["tidy", "films"]);
    assert!(said.contains("MB of second copies cleared here"), "{said}");
    anna.run("git", &["-C", "films", "mv", "holiday 1.mkv", "summer.mkv"]);
    anna.run("git", &["-C", "films", "commit", "-qm", "a better name"]);
    anna.run("git", &["-C", "films", "push", "-q"]);
    std::fs::remove_file(anna.repo.join("films/summer.mkv")).unwrap();
    anna.run(
        "git",
        &["-C", "films", "checkout", "-q", "--", "summer.mkv"],
    );
    assert!(std::fs::read(anna.repo.join("films/summer.mkv")).unwrap() == film);
    ben.run("cflk", &["open"]);
    assert!(std::fs::read(ben.repo.join("films/summer.mkv")).unwrap() == film);

    // a single big file
    anna.write("cinema/f.mkv", &film[4..]);
    anna.run("cflk", &["lock", "cinema/f.mkv"]);
    ben.run("cflk", &["open"]);
    assert!(std::fs::read(ben.repo.join("cinema/f.mkv")).unwrap() == film[4..]);
}

#[test]
fn a_right_that_was_taken_away_opens_nothing_new() {
    let w = World::new();
    let (anna, ben) = {
        let anna = w.person("anna");
        anna.begin();
        (anna, w.person("ben"))
    };
    anna.write("law/a.txt", "one\n");
    anna.run("cflk", &["lock", "law"]);
    ben.run("cflk", &["open"]);
    w.keys
        .lock()
        .unwrap()
        .refused
        .insert(("ben".into(), format!("cflk-{}", anna.id("law"))));
    anna.write("law/a.txt", "two\n");
    anna.run("cflk", &["save"]);
    assert!(ben
        .fails("git", &["-C", "law", "pull"])
        .contains("no right to"));
    assert_eq!(ben.read("law/a.txt"), "one\n");
    let ben2 = w.person("ben2");
    assert!(ben2
        .run("cflk", &["open"])
        .contains("0 newly opened, 0 open here, 1 stay locked"));
}

#[test]
fn without_the_key_server_work_goes_on_and_nothing_is_lost() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("law/a.txt", "one\n");
    anna.run("cflk", &["lock", "law"]);
    w.keys.lock().unwrap().off = true;
    anna.write("law/a.txt", "two\n");
    let said = anna.fails("cflk", &["save", "-m", "offline"]);
    assert!(said.contains("does not answer"), "{said}");
    assert!(anna
        .run("cflk", &["status"])
        .contains("1 commit(s) not at the forge yet"));
    // locking something new fails whole: no half-locked folder
    anna.write("new/b.txt", "three\n");
    anna.fails("cflk", &["lock", "new"]);
    assert!(!anna.has("new/.git") && anna.run("git", &["status", "--porcelain"]).contains("new/"));
    let ben = w.person("ben");
    assert!(ben.fails("cflk", &["open"]).contains("does not answer"));
    w.keys.lock().unwrap().off = false;
    anna.run("cflk", &["save"]);
    ben.run("cflk", &["open"]);
    assert_eq!(ben.read("law/a.txt"), "two\n");
}

#[test]
fn two_people_save_at_the_same_time() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("law/a.txt", "one\n");
    anna.run("cflk", &["lock", "law"]);
    let people: Vec<_> = ["ben", "carl", "dora"].map(|n| w.person(n)).into();
    for p in &people {
        p.run("cflk", &["open"]);
    }
    std::thread::scope(|s| {
        for p in &people {
            s.spawn(|| {
                for n in 0..4 {
                    p.write(&format!("law/{} {n}.txt", p.name), format!("{n}\n"));
                    p.run("cflk", &["save", "-m", &format!("{} {n}", p.name)]);
                }
            });
        }
    });
    let said = anna.run("cflk", &["open"]);
    let log = anna.run(
        "git",
        &[
            "-C",
            "law",
            "log",
            "--graph",
            "--format=%h %an %s %p",
            "--all",
        ],
    );
    for p in &people {
        assert_eq!(
            log.matches(&format!(" {} {} ", p.name, p.name)).count(),
            4,
            "{said}\n{log}\n{}",
            p.run(
                "git",
                &[
                    "-C",
                    "law",
                    "log",
                    "--graph",
                    "--format=%h %an %s %p",
                    "--all"
                ]
            )
        );
        for n in 0..4 {
            assert_eq!(
                anna.read(&format!("law/{} {n}.txt", p.name)),
                format!("{n}\n")
            );
        }
    }
    // the same line changed on both sides: said clearly, solved with git's own means
    people[0].write("law/a.txt", "ben says\n");
    people[0].run("cflk", &["save"]);
    anna.write("law/a.txt", "anna says\n");
    assert!(anna
        .fails("cflk", &["save"])
        .contains("law: both sides changed a.txt"));
    // saved again without looking at it: the marks of both sides do not get in
    assert!(anna
        .fails("cflk", &["save"])
        .contains("both sides changed a.txt"));
    anna.write("law/a.txt", "both say\n");
    anna.run("cflk", &["git", "law", "add", "a.txt"]);
    anna.run("cflk", &["save", "-m", "joined"]);
    people[0].run("cflk", &["open"]);
    assert_eq!(people[0].read("law/a.txt"), "both say\n");
}

#[test]
fn files_that_already_lie_there_are_never_overwritten() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("law/a.txt", "one\n");
    anna.write("law/b.txt", "one\n");
    anna.run("cflk", &["lock", "law"]);
    let ben = w.person("ben");
    ben.write("law/a.txt", "ben's own notes\n");
    assert!(ben
        .fails("cflk", &["open"])
        .contains("something else lies there already (a.txt)"));
    assert_eq!(ben.read("law/a.txt"), "ben's own notes\n");
    assert!(!ben.has("law/b.txt") && !ben.has("law/.git"));
    // the same as the locked one may lie there
    ben.write("law/a.txt", "one\n");
    ben.run("cflk", &["open"]);
    assert_eq!(ben.read("law/b.txt"), "one\n");
}

#[test]
fn many_saves_make_few_blocks_and_tidying_lets_old_versions_go() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("law/a.txt", "start\n");
    anna.run("cflk", &["lock", "law"]);
    let r = format!("refs/heads/cflk/{}", anna.id("law"));
    let blocks = || {
        w.git(&[
            "-C",
            "forge.git",
            "ls-tree",
            "--name-only",
            &format!("{r}:b"),
        ])
        .lines()
        .count()
    };
    for n in 0..24 {
        anna.write("law/a.txt", format!("version {n} {}\n", "x".repeat(n * 7)));
        anna.run("cflk", &["save"]);
    }
    assert!(blocks() <= 6, "{}", blocks());
    let ben = w.person("ben");
    ben.run("cflk", &["open"]);
    assert_eq!(
        ben.run("git", &["-C", "law", "rev-list", "--count", "HEAD"]),
        "25\n"
    );
    ben.run("git", &["-C", "law", "fsck", "--strict"]);

    anna.run("cflk", &["tidy", "law"]);
    assert_eq!(blocks(), 1);
    ben.write("law/a.txt", "after tidying\n");
    ben.run("cflk", &["save"]);
    let carl = w.person("carl");
    carl.run("cflk", &["open"]);
    assert_eq!(carl.read("law/a.txt"), "after tidying\n");
}

#[test]
fn a_repository_inside_the_folder_is_not_silently_left_out() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    let quiet = ["config", "--global", "diff.ignoreSubmodules", "all"];
    anna.run("git", &quiet);
    anna.write("law/a.txt", "one\n");
    anna.write("law/tool/x.txt", "other\n");
    anna.run("git", &["init", "-q", "law/tool"]);
    anna.run("git", &["-C", "law/tool", "add", "."]);
    anna.run("git", &["-C", "law/tool", "commit", "-qm", "x"]);
    let said = anna.fails("cflk", &["lock", "law"]);
    assert!(
        said.contains("law/tool is a repository of its own"),
        "{said}"
    );
    assert!(!anna.has("law/.git") && anna.run("cflk", &["status"]).is_empty());
    // A submodule that nobody has fetched here: an empty folder lies there, or not even that. Its number in the repository around it is all there is of it.
    anna.run("git", &["add", "law"]);
    anna.run("git", &["commit", "-qm", "a submodule"]);
    std::fs::remove_dir_all(anna.repo.join("law/tool")).unwrap();
    for lies in [false, true] {
        if lies {
            std::fs::create_dir(anna.repo.join("law/tool")).unwrap();
        }
        let said = anna.fails("cflk", &["lock", "law"]);
        let why = "law/tool is a repository of its own";
        assert!(said.contains(why), "{lies}: {said}");
        assert!(!anna.has("law/.git") && anna.run("cflk", &["status"]).is_empty());
        let index = anna.run("git", &["ls-files", "-s", "law/tool"]);
        assert!(index.starts_with("160000 "), "{lies}: {index}");
    }
    // and named itself
    let said = anna.fails("cflk", &["lock", "law/tool"]);
    let why = "law/tool is a repository of its own";
    assert!(said.contains(why), "{said}");
    let index = anna.run("git", &["ls-files", "-s", "law/tool"]);
    assert!(index.starts_with("160000 ") && !anna.has("law/tool/.git"));
    assert!(anna.run("cflk", &["status"]).is_empty());
    anna.run("git", &["rm", "-q", "--cached", "law/tool"]);
    anna.run("git", &["commit", "-qm", "no submodule"]);
    // also one without any commit, and one that was noted with git's own means
    anna.run("cflk", &["lock", "law"]);
    let refused = || {
        let said = anna.fails("cflk", &["save"]);
        assert!(
            said.contains("law/tool is a repository of its own"),
            "{said}"
        );
    };
    anna.write("law/tool/x.txt", "other\n");
    anna.run("git", &["init", "-q", "law/tool"]);
    refused();
    anna.run("git", &["-C", "law/tool", "add", "."]);
    anna.run("git", &["-C", "law/tool", "commit", "-qm", "x"]);
    anna.run("git", &["-C", "law", "add", "tool"]);
    refused();
}

#[test]
fn a_big_upload_that_broke_off_goes_on_where_it_was() {
    if !lfs_is_here() {
        return;
    }
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    let photo: Vec<u8> = (0u32..500_000)
        .flat_map(|n| n.wrapping_mul(2_654_435_761).to_le_bytes())
        .collect();
    anna.write("photos/a.jpg", &photo);
    anna.write("photos/b.jpg", &photo[4..]);
    anna.write("photos/small.jpg", b"\0tiny");
    anna.run("git", &["add", "photos/small.jpg"]); // a part of it lies open around it already
                                                   // the forge takes the big files and then refuses the push
    w.refuse(true);
    let said = anna.fails("cflk", &["lock", "photos"]);
    assert!(said.contains("what has been uploaded stays"), "{said}");
    let said = anna.run("cflk", &["status"]);
    let what = "photos is not locked completely";
    assert!(said.contains(what), "{said}");
    // whoever saves everything hears it too
    let said = anna.fails("cflk", &["save"]);
    assert!(said.contains(what), "{said}");
    assert!(!anna.has("photos/.git"));
    let there = || {
        let mut f = files(&w.forge().join("lfs/objects"));
        f.sort();
        f
    };
    let before = there();
    assert_eq!(before.len(), 3);

    // The folder is hidden from the repository around it by now, which names the new things in it one by one because it holds a file of it. They must not count
    // as "ignored, so they stay out of what is locked".
    anna.write("photos/list/new.txt", "written since\n");
    w.refuse(false);
    anna.run("cflk", &["lock", "photos"]);
    assert_eq!(there(), before);
    let ben = w.person("ben");
    ben.run("cflk", &["open"]);
    assert!(std::fs::read(ben.repo.join("photos/b.jpg")).unwrap() == photo[4..]);
    assert_eq!(ben.read("photos/small.jpg"), "\0tiny");
    assert_eq!(ben.read("photos/list/new.txt"), "written since\n");
    assert_eq!(
        ben.run("git", &["-C", "photos", "status", "--porcelain"]),
        ""
    );
}

/// A version that was noted for the next commit, and in the file there is another one by now: it would be nowhere any more when the repository around it lets go.
#[test]
fn a_version_that_was_only_noted_is_not_lost_by_locking() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("law/a.txt", "the first draft\n");
    anna.run("git", &["add", "law/a.txt"]);
    anna.write("law/a.txt", "another one\n");
    let said = anna.fails("cflk", &["lock", "law"]);
    assert!(
        said.contains("law/a.txt") && said.contains("`git add` it once more"),
        "{said}"
    );
    // nothing was begun, here or at the forge
    assert_eq!(anna.run("cflk", &["status"]), "");
    let there = w.git(&["-C", "forge.git", "for-each-ref", "refs/heads/cflk"]);
    assert_eq!(there, "");
    let noted = anna.run("git", &["show", ":law/a.txt"]);
    assert_eq!(noted, "the first draft\n");
    // a git that somebody has at work there is something else, and is called that
    anna.write(".git/index.lock", "");
    let said = anna.fails("cflk", &["lock", "law"]);
    assert!(
        said.contains("index.lock") && !said.contains("noted"),
        "{said}"
    );
    std::fs::remove_file(anna.repo.join(".git/index.lock")).unwrap();
    anna.run("git", &["add", "law/a.txt"]);
    // the same when the file itself is gone, of which git says nothing
    anna.write("law/b.txt", "noted and deleted\n");
    anna.run("git", &["add", "law/b.txt"]);
    std::fs::remove_file(anna.repo.join("law/b.txt")).unwrap();
    let said = anna.fails("cflk", &["lock", "law"]);
    assert!(
        said.contains("law/b.txt") && said.contains("`git add` it once more"),
        "{said}"
    );
    anna.run("git", &["add", "law/b.txt"]);
    anna.run("cflk", &["lock", "law"]);
    assert_eq!(anna.run("git", &["ls-files", "law"]), "");
}

/// What the repository around it ignores in a folder stays out of it: what a build has made is not to be locked. But somebody may lock a folder just to have it
/// saved, so it is said.
#[test]
fn what_is_ignored_in_a_folder_stays_out_and_is_named() {
    let w = World::new();
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    let list = "*.log\nmodules/\n/all/*\n!/all/.gitkeep\n/hidden/\n";
    anna.write(".gitignore", list);
    anna.write("all/.gitkeep", "");
    anna.begin();
    anna.write("law/a.txt", "one\n");
    anna.write("law/build/b.log", "log\n");
    anna.write("all/a.txt", "one\n");
    anna.write("hidden/a.txt", "one\n");
    anna.write("law/modules/x/y.txt", "made\n");
    let said = anna.run("cflk", &["lock", "law"]);
    let what = "an ignore list names build/b.log, modules/;";
    assert!(said.contains(what), "{said}");
    let said = anna.run("cflk", &["lock", "all"]);
    assert!(said.contains("an ignore list names a.txt;"), "{said}");
    // the folder itself is ignored: whoever locks it means all of it
    let said = anna.run("cflk", &["lock", "hidden"]);
    assert!(!said.contains("ignore"), "{said}");
    anna.run("git", &["commit", "-qm", "all is locked"]);
    anna.run("git", &["push", "-q", "origin", "HEAD:main"]);
    ben.run("git", &["pull", "-q", "origin", "main"]);
    ben.run("cflk", &["open"]);
    assert!(ben.has("law/a.txt") && ben.has("hidden/a.txt"));
    assert!(!ben.has("law/build") && !ben.has("law/modules") && !ben.has("all/a.txt"));
    // everything in this folder was ignored, but not the folder: what comes into it later is not
    anna.write("law/build/notes.txt", "written by hand\n");
    anna.run("cflk", &["save"]);
    ben.run("cflk", &["open"]);
    assert_eq!(ben.read("law/build/notes.txt"), "written by hand\n");
    assert!(!ben.has("law/build/b.log") && anna.has("law/build/b.log"));
}

#[test]
fn an_emergency_key_that_somebody_exchanged_is_reported() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("law/a.txt", "one\n");
    anna.run("cflk", &["lock", "law"]);
    let ben = w.person("ben");
    let other = age::pq::Identity::generate().to_public().to_string();
    ben.run("git", &["config", "--global", "cflk.emergency", &other]);
    let said = ben.run("cflk", &["open"]);
    assert!(
        said.contains("not set on this computer") && said.contains("does not open law"),
        "{said}"
    );
    // and nothing new is locked for it
    ben.write("law/a.txt", "two\n");
    let there = w.git(&["-C", "forge.git", "for-each-ref"]);
    assert!(ben.fails("cflk", &["save"]).contains("nothing was sent"));
    assert_eq!(w.git(&["-C", "forge.git", "for-each-ref"]), there);
    let one = anna.run("git", &["config", "--global", "cflk.emergency"]);
    ben.run(
        "git",
        &["config", "--global", "--add", "cflk.emergency", one.trim()],
    );
    ben.run("cflk", &["save"]);
}

/// Three megabytes that nothing makes smaller.
fn film(seed: u32) -> Vec<u8> {
    (seed..seed + 800_000)
        .flat_map(|n| n.wrapping_mul(2_654_435_761).to_le_bytes())
        .collect()
}

/// Ben saves the first big film, and from then on all films are kept as big files: also the small ones that Anna changes, takes away and adds at the same moment.
/// She saves the first big photo.
#[test]
fn a_new_rule_meets_what_somebody_does_meanwhile() {
    if !lfs_is_here() {
        return;
    }
    let w = World::new();
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    for n in ["changed", "gone", "stays", "named"] {
        anna.write(&format!("law/{n}.mkv"), format!("{n}\n"));
    }
    anna.write("law/photo.jpg", "a small one\n");
    anna.run("cflk", &["lock", "law"]);
    ben.run("cflk", &["open"]);
    anna.write("law/changed.mkv", "anna's\n");
    let law = anna.repo.join("law");
    std::fs::remove_file(law.join("gone.mkv")).unwrap();
    std::fs::rename(law.join("named.mkv"), law.join("named so.txt")).unwrap();
    anna.write("law/new.mkv", "new\n");
    anna.write("law/empty.mkv", "");
    anna.write("law/big.jpg", film(1));
    ben.write("law/big.mkv", film(2));
    ben.write("law/photo.jpg", "ben's\n");
    ben.run("cflk", &["save"]);
    anna.run("cflk", &["save"]);
    ben.run("cflk", &["open"]);
    for p in [&anna, &ben] {
        assert_eq!(p.run("git", &["-C", "law", "status", "--short"]), "");
        for (n, text) in [
            ("changed.mkv", "anna's\n"),
            ("new.mkv", "new\n"),
            ("empty.mkv", ""),
            ("stays.mkv", "stays\n"),
            ("named so.txt", "named\n"),
            ("photo.jpg", "ben's\n"),
        ] {
            assert_eq!(p.read(&format!("law/{n}")), text, "{}: {n}", p.name);
        }
        assert!(!p.has("law/gone.mkv"));
        for (n, k) in [("big.jpg", 1), ("big.mkv", 2)] {
            assert_eq!(std::fs::read(p.repo.join("law").join(n)).unwrap(), film(k));
        }
    }
}

/// The same with a single file, for which the rule lies beside the repository and so comes before the two versions are joined. Git takes the small one for changed
/// then, as soon as it reads it once more, and it does that when the file is as young as its list: somebody has written and saved in one go.
#[test]
fn a_new_rule_meets_a_small_version_of_a_single_file() {
    if !lfs_is_here() {
        return;
    }
    let w = World::new();
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    let names = ["both.pdf", "branch.pdf"];
    for n in names {
        anna.write(n, "small\n");
    }
    anna.run("cflk", &[&["lock"], &names[..]].concat());
    ben.run("cflk", &["open"]);
    let just_now = |name: &str| {
        let mut how = std::fs::File::options();
        let file = how.write(true).open(ben.repo.join(name)).unwrap();
        let soon = std::time::SystemTime::now() + std::time::Duration::from_secs(2);
        file.set_modified(soon).unwrap();
    };
    // both have a new version
    anna.write("both.pdf", film(1));
    // and only a branch has a big one
    anna.run(
        "cflk",
        &["git", "branch.pdf", "switch", "-q", "-c", "draft"],
    );
    anna.write("branch.pdf", film(2));
    anna.run("cflk", &["save"]);
    ben.write("both.pdf", "ben's, small\n");
    names.iter().for_each(|n| just_now(n));
    for _ in 0..3 {
        let said = ben.fails("cflk", &["save"]);
        assert!(said.contains("both sides changed both.pdf"), "{said}");
        let said = ben.run("cflk", &["status"]);
        let lines: Vec<&str> = said.lines().collect();
        assert!(lines[0].contains("both sides changed 1 file(s)"), "{said}");
        assert!(lines[0].ends_with("of others, `cflk save` joins them"));
        assert!(lines[1].ends_with("branch.pdf  saved"), "{said}");
    }
    let add = ["git", "both.pdf", "add", "-f", "both.pdf"];
    ben.run("cflk", &add);
    ben.run("cflk", &["save"]);
    anna.run("cflk", &["open"]);
    assert_eq!(anna.read("both.pdf"), "ben's, small\n");
    for p in [&anna, &ben] {
        let said = p.run("cflk", &["status"]);
        assert!(said.lines().all(|l| l.ends_with("  saved")), "{said}");
    }
}

/// Both save their first film at the same moment, so both make the same rule, and Ben takes a small film away that Anna has not touched.
#[test]
fn both_save_their_first_film_at_once() {
    if !lfs_is_here() {
        return;
    }
    let w = World::new();
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    anna.write("law/a.txt", "a\n");
    anna.write("law/small.mkv", "small\n");
    anna.run("cflk", &["lock", "law"]);
    ben.run("cflk", &["open"]);
    anna.write("law/anna.mkv", film(1));
    ben.write("law/ben.mkv", film(2));
    std::fs::remove_file(ben.repo.join("law/small.mkv")).unwrap();
    for p in [&anna, &ben] {
        p.run("cflk", &["save"]);
    }
    anna.run("cflk", &["open"]);
    for p in [&anna, &ben] {
        assert_eq!(p.run("git", &["-C", "law", "status", "--short"]), "");
        assert!(!p.has("law/small.mkv"));
        assert!(p.has("law/anna.mkv") && p.has("law/ben.mkv"));
    }
}

/// Git's list may have a film before there is a rule for films: somebody has noted it by hand. And it may get a name for which no rule holds on a computer where
/// only its note lies. For the others both are films all the same, and nothing looks changed.
#[test]
fn a_film_is_one_whatever_was_done_with_it() {
    if !lfs_is_here() {
        return;
    }
    let w = World::new();
    let (anna, mut ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    anna.write("law/a.txt", "a\n");
    anna.run("cflk", &["lock", "law"]);
    ben.more = vec![("GIT_LFS_SKIP_SMUDGE".into(), "1".into())];
    anna.write("law/film.mkv", film(1));
    // not from this very moment, or git would look into it once more
    let one = std::fs::File::options()
        .write(true)
        .open(anna.repo.join("law/film.mkv"));
    let before = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
    one.unwrap().set_modified(before).unwrap();
    anna.run("git", &["-C", "law", "add", "film.mkv"]);
    anna.run("cflk", &["save"]);
    ben.run("cflk", &["open"]);
    assert!(ben
        .read("law/film.mkv")
        .starts_with("version https://git-lfs"));
    let law = ben.repo.join("law");
    std::fs::rename(law.join("film.mkv"), law.join("the film")).unwrap();
    ben.run("cflk", &["save"]);
    anna.run("cflk", &["open"]);
    let there = std::fs::read(anna.repo.join("law/the film")).unwrap();
    assert_eq!(there, film(1));
    for p in [&anna, &ben] {
        assert_eq!(p.run("git", &["-C", "law", "status", "--short"]), "");
    }
}

/// A notebook on a mobile line: git-lfs is told to leave big files out until somebody asks for one. That holds for locked ones too.
#[test]
fn big_files_come_when_they_are_asked_for() {
    if !lfs_is_here() {
        return;
    }
    let w = World::new();
    let (anna, mut ben, carl) = (w.person("anna"), w.person("ben"), w.person("carl"));
    anna.begin();
    let all = [
        "photos/a/1.mkv",
        "photos/a/2.mkv",
        "photos/b/3\t.mkv", // nobody should call a file so, but some do
        "scan.mkv",
    ];
    for (k, n) in all.iter().enumerate() {
        anna.write(n, film(k as u32));
    }
    anna.write("photos/list.txt", "one\n");
    anna.run("cflk", &["lock", "photos", "scan.mkv"]);
    let lie = |p: &Person| -> Vec<&str> {
        let whole = |n: &&&str| p.repo.join(n).metadata().unwrap().len() > 1024;
        all.iter().filter(whole).copied().collect()
    };
    let none: [&str; 0] = [];

    ben.more = vec![("GIT_LFS_SKIP_SMUDGE".into(), "1".into())];
    let said = ben.run("cflk", &["open"]);
    assert!(said.contains("photos: 3 big file(s)"), "{said}");
    assert_eq!(lie(&ben), none);
    let said = ben.run("cflk", &["status"]);
    let what = "photos  saved; big files were left out here";
    assert!(said.contains(what), "{said}");
    // work goes on, and nobody loses a film by it
    ben.write("photos/list.txt", "two\n");
    ben.run("cflk", &["save"]);
    anna.run("cflk", &["open"]);
    assert_eq!(anna.read("photos/list.txt"), "two\n");
    assert_eq!(lie(&anna), all);

    // only what is asked for, and it stays when the next news come
    ben.run("cflk", &["open", "photos/a"]);
    assert_eq!(lie(&ben), all[..2]);
    ben.run("cflk", &["open", "scan.mkv"]);
    anna.write("photos/list.txt", "three\n");
    anna.run("cflk", &["save"]);
    ben.run("cflk", &["open"]);
    assert_eq!(ben.read("photos/list.txt"), "three\n");
    assert_eq!(lie(&ben), [all[0], all[1], all[3]]);
    ben.run("cflk", &["open", all[2]]);
    assert_eq!(lie(&ben), all);
    let said = ben.run("cflk", &["status"]);
    assert!(!said.contains("big files"), "{said}");
    // a newer version comes as its note again
    anna.write(all[2], film(9));
    anna.run("cflk", &["save"]);
    ben.run("cflk", &["open"]);
    assert_eq!(lie(&ben), [all[0], all[1], all[3]]);
    let said = ben.fails("cflk", &["open", "photos/c"]);
    assert!(said.contains("photos/c: nothing lies there"), "{said}");

    // the other way git-lfs can be told so
    let skip = "git-lfs filter-process --skip";
    carl.run("git", &["config", "--global", "filter.lfs.process", skip]);
    carl.run("cflk", &["open"]);
    assert_eq!(lie(&carl), none);
    carl.run("cflk", &["open", "."]); // all there is, from the top of the repository
    assert_eq!(lie(&carl), all);
    // and no longer told so
    ben.more.clear();
    ben.run("cflk", &["open"]);
    assert_eq!(lie(&ben), all);
    assert_eq!(std::fs::read(ben.repo.join(all[2])).unwrap(), film(9));
}
