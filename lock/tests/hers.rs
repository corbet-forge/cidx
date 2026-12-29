//! What somebody has set aside for this computer alone, or is doing in this very moment, is neither taken away, nor passed on, nor undone by a join.

mod world;
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::PathBuf,
    process::Stdio,
    sync::atomic::{AtomicUsize, Ordering::Relaxed},
    time::Duration,
};
use world::{bad_git, dies_at, lfs_is_here, program, with_bad_git, Person, World, ODD};

/// Two megabytes and more that nothing makes smaller.
fn film(seed: u32) -> Vec<u8> {
    (seed..seed + 600_000)
        .flat_map(|n| n.wrapping_mul(2_654_435_761).to_le_bytes())
        .collect()
}

/// Anna has locked these files of `law`, and Ben has opened it.
fn both<'a>(w: &'a World, files: &[&str]) -> [Person<'a>; 2] {
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    for n in files {
        anna.write(&format!("law/{n}"), format!("{n}\n"));
    }
    anna.run("cflk", &["lock", "law"]);
    ben.run("cflk", &["open"]);
    [anna, ben]
}

/// Her own list of names that git leaves alone, on her computer only.
fn ignores(p: &Person, names: &str) {
    let list = p.home.join("ignore");
    fs::write(&list, names).unwrap();
    let list = list.display().to_string();
    p.run("git", &["config", "--global", "core.excludesFile", &list]);
}

/// She has taken a file out of the folder, for herself, and has gone on writing in it. Somebody else has deleted it: that means the one that was saved.
#[test]
fn a_file_that_was_taken_out_of_the_folder_stays_here() {
    // 0: nothing dies; otherwise in this moment
    let next = AtomicUsize::new(0);
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    let all = || while taken_out(next.fetch_add(1, Relaxed)) {};
    std::thread::scope(|s| {
        for _ in 0..(cores / 4).max(1) {
            s.spawn(all);
        }
    });
}

/// False: there is no such moment.
fn taken_out(n: usize) -> bool {
    let w = World::new();
    let [anna, ben] = both(&w, &["a.txt", "b.txt"]);
    ignores(&anna, "a.txt\n");
    anna.run("git", &["-C", "law", "rm", "-q", "--cached", "a.txt"]);
    anna.write("law/a.txt", "only anna has this\n");
    fs::remove_file(ben.repo.join("law/a.txt")).unwrap();
    ben.write("law/b.txt", "ben's\n");
    ben.run("cflk", &["save"]);
    if n > 0 && !dies_at(&anna, n, &["open"]) {
        assert!(n > 5, "it never dies");
        return false;
    }
    anna.run("cflk", &["open"]);
    assert_eq!(anna.read("law/b.txt"), "ben's\n", "{n}");
    assert_eq!(anna.read("law/a.txt"), "only anna has this\n", "{n}");
    anna.write("law/b.txt", "anna's\n");
    anna.run("cflk", &["save"]);
    assert_eq!(anna.read("law/a.txt"), "only anna has this\n", "{n}");
    ben.run("cflk", &["open"]);
    assert_eq!(ben.read("law/b.txt"), "anna's\n", "{n}");
    assert!(!ben.has("law/a.txt"), "{n}");
    true
}

/// She has noted that a file goes; for the others a file lies now where its folder was. When joining that is taken back, what she has noted stays noted, and
/// nothing else is, whatever its name.
#[test]
fn what_was_noted_beneath_a_name_stays_noted() {
    for n in 1.. {
        let w = World::new();
        let [anna, ben] = both(&w, &["d/a.txt", "d/b.txt", ODD]);
        anna.run("git", &["-C", "law", "rm", "-q", "d/a.txt"]);
        fs::remove_dir_all(ben.repo.join("law/d")).unwrap();
        ben.write("law/d", "a file now\n");
        ben.write(&format!("law/{ODD}"), "ben's\n");
        ben.run("cflk", &["save"]);
        if !dies_at(&anna, n, &["open"]) {
            assert!(n > 5, "it never dies");
            return;
        }
        // only puts it right, and joins nothing
        anna.run("cflk", &["git", "law", "status"]);
        let noted = ["-C", "law", "diff", "--cached", "--name-status"];
        let noted = anna.run("git", &noted);
        let said = anna.run("git", &["-C", "law", "status", "--porcelain"]);
        assert!(
            noted == "D\td/a.txt\n" || said.is_empty(),
            "{n}: {noted}{said}"
        );
    }
}

/// Git can be told not to look at a file any more, and then says nothing when it is changed.
#[test]
fn a_file_that_git_shall_not_look_at_is_not_written_over() {
    for mark in ["--skip-worktree", "--assume-unchanged"] {
        let w = World::new();
        let [anna, ben] = both(&w, &["a.txt", "b.txt"]);
        anna.run("git", &["-C", "law", "update-index", mark, "a.txt"]);
        anna.write("law/a.txt", "only anna has this\n");
        ben.write("law/a.txt", "ben's\n");
        ben.run("cflk", &["save"]);
        let said = anna.fails("cflk", &["open"]);
        assert_eq!(anna.read("law/a.txt"), "only anna has this\n", "{mark}");
        assert!(said.contains("somebody has saved a.txt"), "{said}");
        // moved away, and it goes on
        fs::rename(anna.repo.join("law/a.txt"), anna.home.join("kept")).unwrap();
        anna.run("cflk", &["open"]);
        assert_eq!(anna.read("law/a.txt"), "ben's\n", "{mark}");
    }
}

/// A file becomes a folder, and in that lies something that an ignore list names.
#[test]
fn what_is_ignored_stays_out_also_where_a_file_was() {
    let w = World::new();
    let [anna, ben] = both(&w, &["notes", "rest.txt"]);
    ignores(&anna, "private\n");
    fs::remove_file(anna.repo.join("law/notes")).unwrap();
    anna.write("law/notes/private", "only anna has this\n");
    anna.write("law/notes/open", "for both\n");
    anna.run("cflk", &["save"]);
    ben.run("cflk", &["open"]);
    assert_eq!(ben.read("law/notes/open"), "for both\n");
    assert!(!ben.has("law/notes/private"));
    assert_eq!(anna.read("law/notes/private"), "only anna has this\n");
}

/// A folder becomes a link to another one. Under its old name a file seems to lie in there still.
#[test]
fn a_folder_becomes_a_link() {
    let w = World::new();
    let [anna, ben] = both(&w, &["old/a.txt", "new/a.txt"]);
    fs::remove_dir_all(anna.repo.join("law/old")).unwrap();
    std::os::unix::fs::symlink("new", anna.repo.join("law/old")).unwrap();
    anna.run("cflk", &["save"]);
    ben.run("cflk", &["open"]);
    let there = fs::read_link(ben.repo.join("law/old")).unwrap();
    assert_eq!(there.to_str(), Some("new"));
    for p in [&anna, &ben] {
        assert_eq!(p.run("git", &["-C", "law", "status", "--short"]), "");
    }
}

/// Somebody writes something under the note that lies in the place of a film.
#[test]
fn a_note_that_somebody_has_written_in_is_no_note() {
    if !lfs_is_here() {
        return;
    }
    let w = World::new();
    let (anna, mut ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    anna.write("law/a.mkv", film(1));
    anna.run("cflk", &["lock", "law"]);
    ben.more = vec![("GIT_LFS_SKIP_SMUDGE".into(), "1".into())];
    ben.run("cflk", &["open"]);
    let note = ben.read("law/a.mkv");
    let (first, rest) = note.split_once('\n').unwrap();
    for mine in [
        format!("{note}see page 3\n"),
        format!("{note}ext-note see page 3\n"),
        format!("{first}\next-0-note see page 3\n{rest}"),
    ] {
        ben.write("law/a.mkv", &mine);
        ben.run("cflk", &["open", "law/a.mkv"]);
        assert_eq!(ben.read("law/a.mkv"), mine);
    }
    let mine = ben.read("law/a.mkv");
    ben.more.clear();
    ben.run("cflk", &["open"]);
    assert_eq!(ben.read("law/a.mkv"), mine);
    // git-lfs itself takes some texts for a note that it would not write like this. For the others it is what lies here, a text, and no film is missing.
    anna.write("scan.mkv", film(2));
    anna.run("cflk", &["lock", "scan.mkv"]);
    for mine in [mine, format!("{first}\n\n{rest}"), format!("\n{note}")] {
        ben.write("law/a.mkv", &mine);
        ben.run("cflk", &["save"]);
        anna.run("cflk", &["open"]);
        assert_eq!(anna.read("law/a.mkv"), mine);
        anna.write("scan.mkv", &mine);
        anna.run("cflk", &["save"]);
        for p in [&anna, &ben] {
            let said = p.run("cflk", &["status"]);
            assert!(said.lines().all(|l| l.ends_with("  saved")), "{said}");
            // and nothing of it lies in the repository around it
            assert!(!p.has(".git/lfs/objects"));
        }
    }
}

/// On a computer that leaves big files out, their notes lie everywhere, and one is soon moved in here from another repository. The film itself is not here then,
/// and nobody could ever open it.
#[test]
fn a_note_from_elsewhere_is_not_saved_without_its_film() {
    let note = |n: u32| {
        let first = "version https://git-lfs.github.com/spec/v1";
        format!("{first}\noid sha256:{n:064}\nsize 7000000\n")
    };
    let w = World::new();
    let [anna, ben] = both(&w, &["a.txt"]);
    let film = anna.repo.join("law/new/film.mkv");
    anna.write("law/today.txt", "work of today\n");
    anna.write("law/new/film.mkv", note(1));
    let said = anna.fails("cflk", &["save"]);
    assert!(said.contains("new/film.mkv is only the note"), "{said}");
    fs::remove_file(&film).unwrap();
    anna.run("cflk", &["save"]);
    ben.run("cflk", &["open"]);
    assert_eq!(ben.read("law/today.txt"), "work of today\n");

    // she has committed it herself: it is said how that is taken back
    anna.write("law/today.txt", "more\n");
    anna.write("law/new/film.mkv", note(2));
    anna.run("git", &["-C", "law", "add", "-A"]);
    anna.run("git", &["-C", "law", "commit", "-qm", "by hand"]);
    let said = anna.fails("cflk", &["save"]);
    assert!(said.contains("law: new/film.mkv, a big file"), "{said}");
    fs::remove_file(&film).unwrap();
    let how = said.split('`').find(|t| t.contains("--soft")).unwrap();
    let how: Vec<&str> = how.split(' ').skip(1).collect();
    anna.run("cflk", &how);
    anna.run("cflk", &["save"]);
    ben.run("cflk", &["open"]);
    assert_eq!(ben.read("law/today.txt"), "more\n");
    assert!(!ben.has("law/new"));

    // and when a folder is locked, before anything begins
    anna.write("films/film.mkv", note(3));
    let said = anna.fails("cflk", &["lock", "films"]);
    assert!(said.contains("film.mkv is only the note"), "{said}");
    assert!(!anna.run("cflk", &["status"]).contains("films"));
    anna.write("films/film.mkv", "the film itself\n");
    anna.run("cflk", &["lock", "films"]);
}

/// While a film comes, somebody puts another one there and notes it for the next commit.
#[test]
fn what_is_noted_while_a_film_comes_stays_noted() {
    if !lfs_is_here() {
        return;
    }
    let w = World::new();
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    anna.write("law/a.mkv", film(1));
    anna.run("cflk", &["lock", "law"]);
    let (own, law) = (ben.home.join("own.mkv"), ben.repo.join("law"));
    fs::write(&own, film(2)).unwrap();
    let wrong = format!(
        "cp '{}' '{1}/a.mkv'; env -u GIT_DIR -u GIT_WORK_TREE REAL -C '{1}' add a.mkv",
        own.display(),
        law.display()
    );
    let dir = bad_git(&ben, "lfs fetch", &wrong);
    with_bad_git(&ben, &dir, &["open"]);
    assert_eq!(fs::read(law.join("a.mkv")).unwrap(), film(2));
    let said = ben.run("git", &["-C", "law", "status", "--porcelain"]);
    assert_eq!(said, "M  a.mkv\n");
}

/// While a film comes, somebody takes it out of git's list: it shall stay here only.
#[test]
fn what_is_taken_out_while_a_film_comes_stays_out() {
    if !lfs_is_here() {
        return;
    }
    let w = World::new();
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    anna.write("law/a.mkv", film(1));
    anna.run("cflk", &["lock", "law"]);
    let law = ben.repo.join("law");
    let wrong = format!(
        "env -u GIT_DIR -u GIT_WORK_TREE REAL -C '{}' rm -q --cached a.mkv",
        law.display()
    );
    let dir = bad_git(&ben, "lfs fetch", &wrong);
    with_bad_git(&ben, &dir, &["open"]);
    assert_eq!(fs::read(law.join("a.mkv")).unwrap(), film(1));
    let listed = ben.run("git", &["-C", "law", "ls-files"]);
    assert_eq!(listed, ".gitattributes\n");
}

/// A small film goes, and in the same moment the first big one comes. From then on all films are kept as big files, but one that is gone is not to be had again.
#[test]
fn a_small_file_goes_when_the_first_big_one_comes() {
    if !lfs_is_here() {
        return;
    }
    let w = World::new();
    let [anna, ben] = both(&w, &["small.mkv", "stays.mkv", "a.txt"]);
    fs::remove_file(anna.repo.join("law/small.mkv")).unwrap();
    anna.write("law/film.mkv", film(1));
    anna.run("cflk", &["save"]);
    assert_eq!(anna.run("git", &["-C", "law", "status", "--short"]), "");
    ben.run("cflk", &["open"]);
    assert!(!ben.has("law/small.mkv"));
    assert_eq!(ben.read("law/stays.mkv"), anna.read("law/stays.mkv"));
    assert_eq!(fs::read(ben.repo.join("law/film.mkv")).unwrap(), film(1));
}

/// Some editors take a file away and write it again; `cflk` looks in between, and goes on afterwards.
#[test]
fn a_file_that_is_back_again_is_not_noted_as_deleted() {
    // `cflk` looks twice: whether there is anything to do, and then once nobody else is at it. What counts is the second one. Or it is back only in the moment
    // in which git's list lets go of it.
    let second = "[ -e 'SEEN' ] || { : > 'SEEN'; LATER; }; ";
    for (at, first) in [
        ("status --porcelain", second),
        ("update-index --add --remove", ""),
    ] {
        let w = World::new();
        let [anna, ben] = both(&w, &["a.txt", "b.txt"]);
        fs::remove_file(anna.repo.join("law/a.txt")).unwrap();
        let back = anna.repo.join("law/a.txt").display().to_string();
        let first = first.replace("SEEN", &anna.home.join("seen").display().to_string());
        let wrong = format!("{first}REAL \"$@\"; echo back > '{back}'; exit 0");
        let dir = bad_git(&anna, at, &wrong);
        let (done, said) = with_bad_git(&anna, &dir, &["save"]);
        assert!(done, "{said}");
        ben.run("cflk", &["open"]);
        assert_eq!(ben.read("law/a.txt"), "back\n", "{at}");
        let gone = "log --diff-filter=D --name-only --format=";
        let gone: Vec<&str> = ["-C", "law"].into_iter().chain(gone.split(' ')).collect();
        assert_eq!(ben.run("git", &gone), "", "{at}");
    }
}

/// It is back already when git's list is written, and `cflk` dies then. On her computer an ignore list names it, so nobody would see that the list has lost it.
#[test]
fn a_file_that_is_back_never_leaves_the_list() {
    let w = World::new();
    let [anna, ben] = both(&w, &["a.txt", "b.txt"]);
    ignores(&anna, "a.txt\n");
    fs::remove_file(anna.repo.join("law/a.txt")).unwrap();
    anna.write("law/b.txt", "new\n");
    let [back, seen, done] =
        ["work/law/a.txt", "seen", "bad/done"].map(|n| anna.home.join(n).display().to_string());
    let wrong = format!(
        "case \"$*\" in \
         *'status --porcelain'*) REAL \"$@\"; [ -e '{seen}' ] && echo back > '{back}'; : > '{seen}'; rm -f '{done}'; exit 0;; \
         *'update-index '*) REAL \"$@\"; kill -9 $PPID; exit 0;; \
         *) LATER;; esac"
    );
    let dir = bad_git(&anna, "", &wrong);
    let mut c = anna.command("cflk", &["save"]);
    let path = std::env::var("PATH").unwrap();
    let bin = w.dir.path().join("bin");
    c.env("PATH", format!("{dir}:{}:{path}", bin.display()));
    c.output().unwrap();
    assert_eq!(anna.read("law/a.txt"), "back\n");
    anna.run("cflk", &["save"]);
    ben.run("cflk", &["open"]);
    assert_eq!(ben.read("law/a.txt"), "back\n");
    assert_eq!(ben.read("law/b.txt"), "new\n");
}

/// While `cflk` writes its rule for big files, somebody saves rules of his own.
#[test]
fn rules_that_somebody_writes_meanwhile_stay() {
    if !lfs_is_here() {
        return;
    }
    for simple_disk in [false, true] {
        rules_meanwhile(simple_disk);
    }
}

fn rules_meanwhile(simple_disk: bool) {
    let w = World::new();
    let [mut anna, _] = both(&w, &["a.txt", ".gitattributes"]);
    if simple_disk {
        anna.more.push(("CFLK_SIMPLE_DISK".into(), "1".into()));
    }
    anna.write("law/a.mkv", film(1));
    let rules = anna.repo.join("law/.gitattributes").display().to_string();
    let dir = bad_git(
        &anna,
        "check-attr",
        &format!("echo '*.csv text' > '{rules}'"),
    );
    with_bad_git(&anna, &dir, &["save"]);
    assert!(anna.read("law/.gitattributes").contains("*.csv text\n"));
    anna.run("cflk", &["save"]);
    let now = anna.read("law/.gitattributes");
    assert!(
        now.contains("*.csv text\n") && now.contains("*.mkv"),
        "{now}"
    );
}

/// The same, and the disk fails in the moment in which his rules should go back to their place. They are still there then, and it is said where.
#[test]
fn rules_that_cannot_go_back_are_kept() {
    if !lfs_is_here() || program("strace").is_none() {
        return;
    }
    let w = World::new();
    let [anna, _] = both(&w, &["a.txt", ".gitattributes"]);
    anna.write("law/a.mkv", film(1));
    let law = anna.repo.join("law");
    let rules = law.join(".gitattributes").display().to_string();
    let wrong = format!("echo '*.csv text' > '{rules}'");
    let dir = bad_git(&anna, "check-attr", &wrong);
    // the first exchange works, the second one does not
    let fails = "inject=renameat2:error=EIO:when=2";
    let only = ["-P", &rules, "-e", "trace=renameat2", "-e", fails];
    let mut c = anna.command("strace", &["-f", "-o", "/dev/null"]);
    c.args(only).args(["cflk", "save"]);
    let path = std::env::var("PATH").unwrap();
    let bin = w.dir.path().join("bin");
    c.env("PATH", format!("{dir}:{}:{path}", bin.display()));
    let o = c.output().unwrap();
    let said = String::from_utf8_lossy(&o.stderr);
    assert!(!o.status.success(), "{said}");
    let all = fs::read_dir(&law).unwrap().map(|e| e.unwrap().path());
    let his = |f: &PathBuf| fs::read(f).is_ok_and(|t| t == b"*.csv text\n");
    let kept: Vec<PathBuf> = all.filter(|f| f.is_file()).filter(his).collect();
    assert_eq!(kept.len(), 1, "{said}");
    assert!(said.contains(&*kept[0].to_string_lossy()), "{said}");
}

/// `cflk` is killed, and the git that it has started goes on by itself for a moment.
#[test]
fn the_next_one_waits_for_a_git_that_outlives_its_cflk() {
    // the branch moves; git's list is written, and not the one that is only made to lay the files out
    for (at, wrong) in [
        ("update-ref -m", ""),
        ("update-ref --no-deref", ""),
        (
            "update-index -z --index-info",
            "[ -z \"$GIT_INDEX_FILE\" ] || LATER; ",
        ),
    ] {
        let w = World::new();
        let [anna, ben] = both(&w, &["a.txt", "b.txt"]);
        let go = anna.home.join("go");
        let wrong = format!(
            "{wrong}kill -9 $PPID; until [ -e '{}' ]; do sleep 0.05; done",
            go.display()
        );
        ben.write("law/new.txt", "ben's\n");
        ben.write("law/a.txt", "ben's\n");
        fs::remove_file(ben.repo.join("law/b.txt")).unwrap();
        // so many that the list of them is longer than what a pipe holds: the end of a dead `cflk` must not look like the end of the list
        for n in 0..400 {
            ben.write(&format!("law/many/{n}{}", "x".repeat(200)), "ben's\n");
        }
        ben.run("cflk", &["save"]);
        let dir = bad_git(&anna, at, &wrong);
        let mut c = anna.command("cflk", &["open"]);
        let path = std::env::var("PATH").unwrap();
        let bin = w.dir.path().join("bin");
        c.env("PATH", format!("{dir}:{}:{path}", bin.display()));
        let done = c.stdout(Stdio::null()).stderr(Stdio::null()).status();
        assert!(!done.unwrap().success(), "{at}: it was not killed");
        // No clock here: on a busy machine everything takes its time, and the test would see nothing.
        let folder = anna.repo.join(".git/cflk").join(anna.id("law"));
        let held = |lock: &str| {
            let f = fs::File::open(folder.join(lock));
            f.is_ok_and(|f| f.try_lock().is_err())
        };
        assert!(
            held("work") || held("lock"),
            "{at}: a git is at work there, and nobody could know"
        );
        let mut next = anna.command("cflk", &["open"]).spawn().unwrap();
        std::thread::sleep(Duration::from_millis(300)); // so that it waits already
        fs::write(go, "").unwrap();
        assert!(next.wait().unwrap().success(), "{at}");
        let said = anna.run("git", &["-C", "law", "status", "--porcelain"]);
        assert_eq!(said, "", "{at}");
        assert_eq!(anna.read("law/new.txt"), "ben's\n", "{at}");
        assert_eq!(anna.read("law/a.txt"), "ben's\n", "{at}");
        assert!(!anna.has("law/b.txt"), "{at}");
    }
}

/// A single locked file becomes a program, and nothing else about it changes.
#[test]
fn a_single_file_that_becomes_a_program_is_saved() {
    let w = World::new();
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    anna.write("deploy.sh", "#!/bin/sh\n");
    anna.run("cflk", &["lock", "deploy.sh"]);
    ben.run("cflk", &["open"]);
    let program = |p: &Person| {
        let what = p.repo.join("deploy.sh").metadata().unwrap();
        what.permissions().mode() & 0o100 != 0
    };
    let file = anna.repo.join("deploy.sh");
    fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
    anna.run("cflk", &["save"]);
    ben.run("cflk", &["open"]);
    assert!(program(&anna) && program(&ben));
}

/// The first locking breaks off, files are taken away, and it breaks off once more after they were laid out again.
#[test]
fn locking_goes_on_after_it_broke_off_twice() {
    if !lfs_is_here() {
        return;
    }
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("law/a.mkv", film(1));
    anna.write("law/a.txt", "one\n");
    w.refuse(true);
    anna.fails("cflk", &["lock", "law"]);
    for f in world::files(&anna.repo.join("law")) {
        fs::remove_file(f).unwrap();
    }
    anna.fails("cflk", &["lock", "law"]);
    assert_eq!(anna.read("law/a.txt"), "one\n");
    w.refuse(false);
    anna.run("cflk", &["lock", "law"]);
    let ben = w.person("ben");
    ben.run("cflk", &["open"]);
    assert_eq!(ben.read("law/a.txt"), "one\n");
    assert_eq!(fs::read(ben.repo.join("law/a.mkv")).unwrap(), film(1));
}

/// Locking comes to nothing. Then only those lines go from the ignore list that came with it.
#[test]
fn a_line_that_stood_there_before_stays() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("one.txt", "one\n");
    anna.write("two.txt", "two\n");
    anna.run("cflk", &["lock", "one.txt"]);
    let list = anna.repo.join(".git/info/exclude");
    let before = fs::read_to_string(&list).unwrap() + "/two.txt\n";
    fs::write(&list, &before).unwrap();
    w.keys.lock().unwrap().off = true;
    anna.fails("cflk", &["lock", "two.txt"]);
    assert_eq!(fs::read_to_string(&list).unwrap(), before);
}

/// Nobody can join two versions of a film, and git's marks in the small note would leave nothing of either. This side's version stays, whole, and it is said how to
/// get the other one; the same when somebody joins with git's own means.
#[test]
fn of_two_versions_of_a_film_one_lies_there_whole() {
    if !lfs_is_here() {
        return;
    }
    for by_hand in [false, true] {
        let w = World::new();
        let (anna, ben) = (w.person("anna"), w.person("ben"));
        anna.begin();
        anna.write("law/film.mkv", film(1));
        anna.run("cflk", &["lock", "law"]);
        ben.run("cflk", &["open"]);
        anna.write("law/film.mkv", film(2));
        anna.run("cflk", &["save"]);
        ben.write("law/film.mkv", film(3));
        if by_hand {
            ben.run("git", &["-C", "law", "commit", "-qam", "ben's"]);
            ben.fails("git", &["-C", "law", "pull", "-q", "--no-rebase"]);
        }
        let said = ben.fails("cflk", &["save"]);
        let told = "Of the big file film.mkv yours lies there; `cflk git law checkout --theirs film.mkv` takes the other one";
        assert!(said.contains(told), "{said}");
        let there = || std::fs::read(ben.repo.join("law/film.mkv")).unwrap();
        assert!(there() == film(3), "{by_hand}: {} bytes", there().len());
        // also when all has gone from the disk meanwhile
        for n in ["film.mkv", ".gitattributes"] {
            std::fs::remove_file(ben.repo.join("law").join(n)).unwrap();
        }
        ben.run("cflk", &["open"]);
        assert!(there() == film(3), "{by_hand}: {} bytes", there().len());
        for args in [
            &["git", "law", "checkout", "--theirs", "film.mkv"][..],
            &["git", "law", "add", "film.mkv"],
            &["save"],
        ] {
            ben.run("cflk", args);
            assert!(there() == film(2), "{by_hand}: {} bytes", there().len());
        }
        anna.run("cflk", &["open"]);
        assert_eq!(
            std::fs::read(anna.repo.join("law/film.mkv")).unwrap(),
            film(2)
        );
    }
}

/// Both have changed a small file, and one of them has saved the first big one of its kind, so that the small ones become notes too. The other one's version lies
/// there whole all the same, as a file.
#[test]
fn a_new_rule_leaves_a_file_that_both_have_changed() {
    if !lfs_is_here() {
        return;
    }
    let w = World::new();
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    for n in ["both.pdf", "gone.pdf", "other.pdf"] {
        anna.write(&format!("law/{n}"), "small\n");
    }
    anna.run("cflk", &["lock", "law"]);
    ben.run("cflk", &["open"]);
    anna.write("law/both.pdf", "anna's\n");
    anna.write("law/gone.pdf", "anna's\n");
    anna.write("law/film.pdf", film(1));
    anna.run("cflk", &["save"]);
    ben.write("law/both.pdf", "ben's\n");
    std::fs::remove_file(ben.repo.join("law/gone.pdf")).unwrap();
    let said = ben.fails("cflk", &["save"]);
    assert!(
        said.contains("both sides changed both.pdf (and 1 more)"),
        "{said}"
    );
    let told = "Of the big file both.pdf yours lies there";
    assert!(said.contains(told), "{said}");
    let all = [
        ("both.pdf", "ben's\n"),
        ("gone.pdf", "anna's\n"),
        ("other.pdf", "small\n"),
    ];
    for again in [false, true] {
        for (n, text) in all {
            assert_eq!(ben.read(&format!("law/{n}")), text, "{n}, {again}");
        }
        // and when all has gone from the disk meanwhile
        for n in all
            .map(|a| a.0)
            .iter()
            .chain(&["film.pdf", ".gitattributes"])
        {
            std::fs::remove_file(ben.repo.join("law").join(n)).unwrap();
        }
        ben.run("cflk", &["open"]);
    }
    ben.run("cflk", &["git", "law", "add", "both.pdf", "gone.pdf"]);
    ben.run("cflk", &["save"]);
    anna.run("cflk", &["open"]);
    for p in [&anna, &ben] {
        for (n, text) in all {
            assert_eq!(p.read(&format!("law/{n}")), text, "{}: {n}", p.name);
        }
        assert_eq!(p.run("git", &["-C", "law", "status", "--short"]), "");
    }
}

/// Git-lfs can be told to send big files through a program first. Its note then names what came out of that, and nobody else could open it.
#[test]
fn a_film_that_went_through_an_extension_is_not_lost() {
    if !lfs_is_here() {
        return;
    }
    let w = World::new();
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    anna.write("law/a.txt", "a\n");
    anna.write("tax/a.txt", "a\n");
    anna.run("cflk", &["lock", "law"]);
    for (key, value) in [("clean", "rev"), ("smudge", "rev"), ("priority", "0")] {
        let key = format!("lfs.extension.turned.{key}");
        anna.run("git", &["config", "--global", &key, value]);
    }
    let film = "a line of a long text\n".repeat(60_000);
    anna.write("law/long film.mkv", &film);
    let told = "git-lfs is told to change big files";
    assert!(anna.fails("cflk", &["save"]).contains(told));
    anna.write("one.mkv", &film);
    for new in ["tax", "one.mkv"] {
        assert!(anna.fails("cflk", &["lock", new]).contains(told));
    }
    // with git's own means it goes into the history like that
    anna.write(
        "law/.gitattributes",
        "*.mkv filter=lfs diff=lfs merge=lfs -text\n",
    );
    for args in [&["add", "."][..], &["commit", "-qm", "by hand"]] {
        anna.run("git", &[&["-C", "law"], args].concat());
    }
    let section = "lfs.extension.turned";
    anna.run("git", &["config", "--global", "--remove-section", section]);
    let said = anna.fails("cflk", &["save"]);
    assert!(
        said.contains("long film.mkv went through an extension"),
        "{said}"
    );
    // what it says to do
    let way = said
        .split('`')
        .find(|s| s.starts_with("cflk git law reset"));
    let way: Vec<&str> = way.unwrap().split(' ').skip(1).collect();
    anna.run("cflk", &way);
    anna.run("cflk", &["save"]);
    anna.run("cflk", &["lock", "tax", "one.mkv"]);
    ben.run("cflk", &["open"]);
    for p in [&anna, &ben] {
        for n in ["law/long film.mkv", "one.mkv"] {
            assert!(p.read(n) == film, "{n}, {}", p.name);
        }
    }
}

/// Somebody has noted a file with git's own means before there was a rule for big files, or takes a version back from that time: it is saved in the form that all
/// others have, or everybody would find it changed without having done anything.
#[test]
fn what_was_noted_before_a_rule_gets_the_form_of_all_others() {
    if !lfs_is_here() {
        return;
    }
    let w = World::new();
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    let film = |n: u8, size| {
        let all = (0..size as u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8 ^ n);
        all.collect::<Vec<u8>>()
    };
    let saved = |p: &Person, at: &str| {
        // git looks at a file once more only when it is younger than its list
        std::thread::sleep(Duration::from_millis(1100));
        let now = std::time::SystemTime::now();
        let file = p.repo.join(at);
        let file = fs::File::options().write(true).open(file).unwrap();
        file.set_modified(now).unwrap();
        let said = p.run("cflk", &["status"]);
        let good = said.lines().all(|l| l.ends_with("saved"));
        assert!(good, "{} {at}: {said}", p.name);
    };
    anna.write("law/small.mkv", film(1, 5_000));
    anna.write("scan.pdf", "small\n");
    anna.run("cflk", &["lock", "law", "scan.pdf"]);
    let first = anna.run("git", &["-C", "law", "rev-parse", "HEAD"]);
    // one that is noted by hand as it is, and only then grows a rule: for the ending in a folder, and for a single file
    anna.write("law/one.mkv", film(2, 5_000));
    anna.run("git", &["-C", "law", "add", "one.mkv"]);
    anna.write("scan.pdf", film(3, 2_000_000));
    anna.run("cflk", &["git", "scan.pdf", "add", "-f", "scan.pdf"]);
    std::thread::sleep(Duration::from_millis(1100));
    anna.run("git", &["-C", "law", "status", "--short"]);
    anna.run("cflk", &["git", "scan.pdf", "status", "--short"]);
    anna.write("law/big.mkv", film(4, 2_000_000));
    anna.run("cflk", &["save"]);
    ben.run("cflk", &["open"]);
    // and one from the time before the rule
    anna.write("law/small.mkv", film(5, 6_000));
    anna.run("cflk", &["save"]);
    let back = ["-C", "law", "checkout", "-q", first.trim(), "--"];
    anna.run("git", &[&back[..], &["small.mkv"]].concat());
    std::thread::sleep(Duration::from_millis(1100));
    anna.run("git", &["-C", "law", "status", "--short"]);
    anna.run("cflk", &["save"]);
    ben.run("cflk", &["open"]);
    for p in [&anna, &ben] {
        for n in ["law/small.mkv", "law/one.mkv", "law/big.mkv", "scan.pdf"] {
            saved(p, n);
        }
        let bytes = |n: &str| fs::read(p.repo.join(n)).unwrap();
        assert!(bytes("law/small.mkv") == film(1, 5_000));
        assert!(bytes("scan.pdf") == film(3, 2_000_000));
        // the history has only notes of them
        for (place, name) in [
            ("law", "small.mkv"),
            ("law", "one.mkv"),
            ("scan.pdf", "scan.pdf"),
        ] {
            let ask = ["git", place, "cat-file", "blob", &format!("HEAD:{name}")];
            let has = p.command("cflk", &ask).output().unwrap().stdout;
            assert!(has.starts_with(b"version https://git-lfs"), "{name}");
        }
    }
}

/// Nobody knows what `.gitattributes` is, so one day somebody deletes it, or takes a line out. Without its rules a new clone would find every film changed that nobody
/// has touched, and it would not be brought up to date any more.
#[test]
fn the_rules_for_big_files_come_back() {
    if !lfs_is_here() {
        return;
    }
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    let film = |n: u8, size: u32| {
        let all = (0..size).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8 ^ n);
        all.collect::<Vec<u8>>()
    };
    anna.write("law/big.mkv", film(1, 2_000_000));
    anna.write("law/small.mkv", film(2, 5_000));
    anna.write("law/big.raw", film(3, 2_000_000));
    anna.run("cflk", &["lock", "law"]);
    let rules = anna.repo.join("law/.gitattributes");
    let nothing_looks_changed = |who: &str| {
        let new = w.person(who);
        new.run("cflk", &["open"]);
        for f in world::files(&new.repo.join("law")) {
            // git looks into a file once more only when it is younger than its list
            let file = fs::File::options().write(true).open(f).unwrap();
            let soon = std::time::SystemTime::now() + Duration::from_secs(2);
            file.set_modified(soon).unwrap();
        }
        let said = new.run("cflk", &["status"]);
        assert!(said.trim_end().ends_with("  saved"), "{who}: {said}");
        let same = |n: &str| fs::read(new.repo.join(n)).ok() == fs::read(anna.repo.join(n)).ok();
        for n in ["big.mkv", "small.mkv", "new.mkv", "big.raw", "new.raw"] {
            assert!(same(&format!("law/{n}")), "{who}: {n}");
        }
    };
    // with new ones and changed ones at the same time; of the photos the only one with that rule goes, and another one comes
    fs::remove_file(&rules).unwrap();
    fs::remove_file(anna.repo.join("law/big.raw")).unwrap();
    anna.write("law/new.raw", film(4, 2_000_000));
    anna.write("law/new.mkv", film(5, 2_000_000));
    anna.write("law/small.mkv", film(6, 5_000));
    let said = anna.run("cflk", &["save"]);
    assert!(said.contains("the rules are back"), "{said}");
    for n in ["big.mkv", "new.mkv", "new.raw"] {
        let ask = ["-C", "law", "cat-file", "-p", &format!("HEAD:{n}")];
        let has = anna.command("git", &ask).output().unwrap().stdout;
        assert!(has.starts_with(b"version https://git-lfs"), "{n}");
    }
    nothing_looks_changed("ben");
    // one of the two lines
    let all = fs::read_to_string(&rules).unwrap();
    let less = all.lines().filter(|l| !l.starts_with("*.mkv"));
    fs::write(&rules, less.collect::<Vec<_>>().join("\n") + "\n").unwrap();
    anna.run("cflk", &["save"]);
    assert!(fs::read_to_string(&rules).unwrap().contains("*.mkv"));
    nothing_looks_changed("carl");
    // and when there is no big one any more, the small one is an ordinary file again
    for n in ["big.mkv", "new.mkv", "new.raw", ".gitattributes"] {
        fs::remove_file(anna.repo.join("law").join(n)).unwrap();
    }
    anna.run("cflk", &["save"]);
    assert!(!rules.exists());
    nothing_looks_changed("dora");
    let size = ["-C", "law", "cat-file", "-s", "HEAD:small.mkv"];
    assert_eq!(anna.run("git", &size), "5000\n");
}

/// One has changed a file and the other deleted it. Before anybody has decided, all files are gone from the disk: then the one version that there is comes back.
#[test]
fn what_only_one_side_has_kept_comes_back_undecided() {
    let w = World::new();
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    for n in ["a.txt", "b.txt", "c.txt"] {
        anna.write(&format!("law/{n}"), "one\n");
    }
    anna.run("cflk", &["lock", "law"]);
    ben.run("cflk", &["open"]);
    for (p, changed, gone) in [(&anna, "a.txt", "b.txt"), (&ben, "b.txt", "a.txt")] {
        p.write(&format!("law/{changed}"), format!("{}'s\n", p.name));
        std::fs::remove_file(p.repo.join("law").join(gone)).unwrap();
    }
    anna.run("cflk", &["save"]);
    ben.fails("cflk", &["save"]);
    for n in ["a.txt", "b.txt", "c.txt"] {
        std::fs::remove_file(ben.repo.join("law").join(n)).unwrap();
    }
    ben.run("cflk", &["open"]);
    for (n, text) in [
        ("a.txt", "anna's\n"),
        ("b.txt", "ben's\n"),
        ("c.txt", "one\n"),
    ] {
        assert_eq!(ben.read(&format!("law/{n}")), text);
    }
    let still = ben.run(
        "git",
        &["-C", "law", "diff", "--name-only", "--diff-filter=U"],
    );
    assert_eq!(still, "a.txt\nb.txt\n");
}

/// Some names git does not allow, because on another system they would lead into its own folder. It leaves such a file out and only remarks it.
#[test]
fn a_name_that_git_does_not_allow_is_told() {
    let w = World::new();
    let [anna, ben] = both(&w, &["a.txt"]);
    anna.write("law/a.txt", "two\n");
    anna.write("law/git~1", "a note\n");
    let said = anna.fails("cflk", &["save"]);
    assert!(
        said.contains("law/git~1: git takes no file of that name"),
        "{said}"
    );
    fs::rename(anna.repo.join("law/git~1"), anna.repo.join("law/git-1")).unwrap();
    anna.run("cflk", &["save"]);
    ben.run("cflk", &["open"]);
    assert_eq!(ben.read("law/git-1"), "a note\n");
}

/// Taking in an archive takes minutes, and an editor makes and deletes small files of its own meanwhile.
#[test]
fn a_file_that_vanishes_while_the_others_are_taken_in() {
    let w = World::new();
    let [anna, ben] = both(&w, &["a.txt", "b.txt"]);
    for n in ["a.txt", "b.txt", "new.txt", ".~lock.new.odt#"] {
        anna.write(&format!("law/{n}"), format!("anna's {n}\n"));
    }
    let law = anna.repo.join("law");
    let law = law.display();
    let dir = bad_git(
        &anna,
        "update-index --add",
        &format!("rm '{law}/.~lock.new.odt#' '{law}/b.txt'"),
    );
    let (done, said) = with_bad_git(&anna, &dir, &["save"]);
    assert!(done, "{said}");
    ben.run("cflk", &["open"]);
    assert_eq!(ben.read("law/a.txt"), "anna's a.txt\n");
    assert_eq!(ben.read("law/new.txt"), "anna's new.txt\n");
    assert!(!ben.has("law/b.txt") && !ben.has("law/.~lock.new.odt#"));
    assert_eq!(anna.run("cflk", &["save"]), "law: nothing new\n");
}
