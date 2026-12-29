//! What people do with locked folders, and what the forge gets to see of it.

mod world;
use world::{files, holds, lfs_is_here, World};

#[test]
fn a_folder_is_locked_and_the_next_person_opens_it() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("law/Contract with Miller.txt", "the secret sum is 4711\n");
    anna.write("law/more/b.txt", "second secret\n");
    let said = anna.run("cflk", &["lock", "law"]);
    assert!(!said.contains("WARNING"), "{said}");

    // for the outer repository the folder is not there, and nothing of it can be committed by accident
    anna.run("git", &["add", "-A"]);
    assert_eq!(anna.run("git", &["status", "--porcelain"]), "");
    let all = w.all_the_forge_sees();
    for secret in ["4711", "Miller", "second secret", "law", "anna"] {
        // "anna" stands in the open first commit
        assert_eq!(holds(&all, secret), secret == "anna", "{secret}");
    }

    let ben = w.person("ben");
    assert!(!ben.has("law"));
    let said = ben.run("cflk", &["open"]);
    assert!(said.contains("1 newly opened"), "{said}");
    assert_eq!(
        ben.read("law/Contract with Miller.txt"),
        "the secret sum is 4711\n"
    );

    // ordinary git in the folder, in both directions
    ben.write("law/more/b.txt", "changed by ben\n");
    ben.run("git", &["-C", "law", "commit", "-qam", "ben's change"]);
    ben.run("git", &["-C", "law", "push", "-q"]);
    anna.run("git", &["-C", "law", "pull", "-q"]);
    assert_eq!(anna.read("law/more/b.txt"), "changed by ben\n");
    assert!(anna
        .run("git", &["-C", "law", "log", "--format=%an %s"])
        .starts_with("ben ben's change\nanna Lock"));
    assert!(anna.run("cflk", &["status"]).contains("law  saved"));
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
            &format!("refs/cflk/{}", anna.id("films")),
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
        .contains("changed the same lines in law"));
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
    let r = format!("refs/cflk/{}", anna.id("law"));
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
    // the forge takes the big files and then refuses the push
    w.refuse(true);
    let said = anna.fails("cflk", &["lock", "photos"]);
    assert!(said.contains("what has been uploaded stays"), "{said}");
    assert!(anna.run("cflk", &["status"]).is_empty() && !anna.has("photos/.git"));
    let there = || {
        let mut f = files(&w.forge().join("lfs/objects"));
        f.sort();
        f
    };
    let before = there();
    assert_eq!(before.len(), 3);

    w.refuse(false);
    anna.run("cflk", &["lock", "photos"]);
    assert_eq!(there(), before);
    let ben = w.person("ben");
    ben.run("cflk", &["open"]);
    assert!(std::fs::read(ben.repo.join("photos/b.jpg")).unwrap() == photo[4..]);
    assert_eq!(ben.read("photos/small.jpg"), "\0tiny");
    assert_eq!(
        ben.run("git", &["-C", "photos", "status", "--porcelain"]),
        ""
    );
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
