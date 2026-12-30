//! Something is missing in a locked folder: did somebody delete it, or did git take it away? See `src/taken.rs`.

mod world;

use std::fs;
use world::{Person, World, ALL_THE_SAME};

const ALL: [&str; 4] = ["a.txt", "b.txt", "c/d.txt", "later.txt"];

/// A folder that was an ordinary one before: three files of it stand openly in the history, `later.txt` came after the locking.
fn once_ordinary(w: &World) -> Person<'_> {
    let anna = w.person("anna");
    anna.begin();
    for n in &ALL[..3] {
        anna.write(&format!("law/{n}"), format!("{n}\n"));
    }
    anna.run("git", &["add", "-A"]);
    anna.run("git", &["commit", "-qm", "law, open"]);
    anna.run("git", &["push", "-q", "origin", "HEAD:main"]);
    anna.run("cflk", &["lock", "law"]);
    anna
}

fn commit(p: &Person) {
    p.run("git", &["commit", "-qm", "law is locked"]);
    p.write("law/later.txt", "later.txt\n");
    p.run("cflk", &["save"]);
}

fn there(p: &Person) -> Vec<&'static str> {
    let lies = |n: &&&str| p.has(&format!("law/{n}"));
    ALL.iter().filter(lies).copied().collect()
}

/// Git has taken some away: that is asked about, and `cflk open` brings all of it back.
#[track_caller]
fn asked(p: &Person) {
    assert_eq!(there(p), ["later.txt"]);
    let said = p.fails("cflk", &["save"]);
    assert!(said.contains("a.txt is missing here"), "{said}");
    p.run("cflk", &["open"]);
    assert_eq!(there(p), ALL);
    for n in ALL {
        assert_eq!(p.read(&format!("law/{n}")), format!("{n}\n"));
    }
    assert!(p.run("cflk", &["save"]).contains("nothing new"));
}

/// Somebody deletes and renames: that is saved without a question.
#[track_caller]
fn not_asked(p: &Person) {
    fs::remove_file(p.repo.join("law/a.txt")).unwrap();
    fs::rename(p.repo.join("law/b.txt"), p.repo.join("law/b2.txt")).unwrap();
    // nobody lays them out again either
    p.run("cflk", &["open"]);
    assert!(!p.has("law/a.txt") && !p.has("law/b.txt"));
    let said = p.run("cflk", &["save"]);
    assert!(said.contains("2 file(s) deleted or renamed"), "{said}");
}

#[test]
fn what_was_open_once_is_deleted_and_renamed_like_everything_else() {
    let w = World::new();
    let anna = once_ordinary(&w);
    commit(&anna);
    not_asked(&anna);
    // somebody who has only opened it, and an ordinary day in between
    anna.run("git", &["push", "-q", "origin", "HEAD:main"]);
    let ben = w.person("ben");
    ben.run("cflk", &["open"]);
    assert!(ben.has("law/b2.txt") && !ben.has("law/a.txt"));
    ben.write("own.txt", "his\n");
    ben.run("git", &["add", "own.txt"]);
    ben.run("git", &["commit", "-qm", "his"]);
    ben.run("git", &["switch", "-qc", "draft"]);
    ben.run("git", &["commit", "-q", "--amend", "-m", "his own"]);
    ben.run("git", &["switch", "-q", "-"]);
    ben.run("git", &["merge", "-q", "--no-edit", "draft"]);
    fs::remove_dir_all(ben.repo.join("law/c")).unwrap();
    ben.run("cflk", &["save"]);
    anna.run("cflk", &["open"]);
    assert!(!anna.has("law/c/d.txt") && anna.has("law/b2.txt"));
}

/// The first thing after the locking, before the repository around it was committed without the folder; or right after that.
#[test]
fn also_right_after_the_locking() {
    for committed in [false, true] {
        let w = World::new();
        let anna = once_ordinary(&w);
        if committed {
            anna.run("git", &["commit", "-qm", "law is locked"]);
        }
        not_asked(&anna);
    }
}

#[test]
fn what_git_has_taken_away_comes_back() {
    let w = World::new();
    let anna = once_ordinary(&w);
    commit(&anna);
    let git = |how: &[&str]| anna.run("git", how);
    // twice in the same second the diary has the same lines
    for _ in 0..2 {
        git(&["checkout", "-qf", "HEAD~1"]);
        git(&["checkout", "-qf", "main"]);
        asked(&anna);
    }
    // and then work goes on there before anybody looks
    git(&["checkout", "-qf", "HEAD~1"]);
    git(&["checkout", "-qf", "main"]);
    git(&["commit", "-q", "--allow-empty", "-m", "goes on"]);
    git(&["switch", "-qc", "draft"]);
    asked(&anna);
    // only the folder as it was then; that stands in no diary
    git(&["checkout", "HEAD~2", "--", "law"]);
    git(&["reset", "-q", "--hard"]);
    asked(&anna);
    // deleted after that, by somebody
    not_asked(&anna);
}

/// Somebody else has pushed something, so git lays her commits anew onto that: among them the one that takes the folder out.
#[test]
fn a_rebase_over_the_locking_takes_them_away_too() {
    let w = World::new();
    let anna = once_ordinary(&w);
    let ben = w.person("ben");
    ben.write("own.txt", "his\n");
    ben.run("git", &["add", "own.txt"]);
    ben.run("git", &["commit", "-qm", "his"]);
    ben.run("git", &["push", "-q", "origin", "HEAD:main"]);
    commit(&anna);
    anna.run("git", &["pull", "-q", "--rebase", "origin", "main"]);
    asked(&anna);
}

/// On an old branch somebody has changed a file that is locked here by now. Git lays theirs out here, and whoever answers that it is gone takes it away.
#[test]
fn what_a_merge_has_laid_out_and_taken_away_comes_back() {
    let w = World::new();
    let anna = once_ordinary(&w);
    commit(&anna);
    let ben = w.person("ben");
    ben.write("law/a.txt", "changed on the old branch\n");
    ben.run("git", &["commit", "-qam", "changed"]);
    ben.run(
        "git",
        &[&ALL_THE_SAME[..], &["origin", "HEAD:old"]].concat(),
    );
    anna.run("git", &["fetch", "-q", "origin", "old"]);
    anna.fails("git", &["merge", "FETCH_HEAD"]);
    let both = anna.run("git", &["ls-files", "-u"]);
    assert!(both.contains("law/a.txt"), "{both}");
    anna.run("git", &["rm", "-q", "law/a.txt"]);
    anna.run("git", &["commit", "-qm", "joined"]);
    assert!(!anna.has("law/a.txt"));
    let said = anna.fails("cflk", &["save"]);
    assert!(said.contains("a.txt is missing here"), "{said}");
    anna.run("cflk", &["open"]);
    assert_eq!(anna.read("law/a.txt"), "a.txt\n");
    assert!(anna.run("cflk", &["save"]).contains("nothing new"));
}

/// Git also lays out single files, and takes them away again, when a person names them. Its diary says nothing about that, and to ask each time would be to ask for nothing
/// nearly always. So it is said by name what is deleted, and it can be had back.
#[test]
fn what_git_takes_away_by_name_is_said() {
    let w = World::new();
    let anna = once_ordinary(&w);
    commit(&anna);
    for from in ["HEAD^", "HEAD"] {
        let from = format!("--source={from}");
        let how = ["restore", "--staged", "--worktree", &from, "law/a.txt"];
        anna.run("git", &how);
    }
    assert!(!anna.has("law/a.txt"));
    let said = anna.run("cflk", &["save"]);
    assert!(said.contains("deleted or renamed:\n  a.txt\n"), "{said}");
    let back = ["git", "law", "restore", "--source=HEAD^", "a.txt"];
    anna.run("cflk", &back);
    assert_eq!(anna.read("law/a.txt"), "a.txt\n");
}

/// Up to fifty are named, and then it says how many more there are.
#[test]
fn of_many_deleted_files_fifty_are_named() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    let name = |n: usize| format!("law/{n:02}.txt");
    // one of them stays: that all of them were deleted is not believed without a question
    (0..102).for_each(|n| anna.write(&name(n), format!("{n}\n")));
    anna.run("cflk", &["lock", "law"]);
    for (from, to, more) in [(0, 50, None), (50, 101, Some("and 1 more"))] {
        (from..to).for_each(|n| std::fs::remove_file(anna.repo.join(name(n))).unwrap());
        let said = anna.run("cflk", &["save"]);
        let named = said.lines().filter(|l| l.ends_with(".txt")).count();
        assert_eq!(named, 50, "{said}");
        assert_eq!(said.contains(" more; "), more.is_some(), "{said}");
        assert!(more.is_none_or(|m| said.contains(m)), "{said}");
    }
}

/// `cflk lock --older` gives the branches a history without the folder. In the old one it stood openly to the last, but nothing that lies here is touched by that.
#[test]
fn another_history_takes_nothing_away() {
    let w = World::new();
    let anna = once_ordinary(&w);
    anna.run("cflk", &["lock", "--older", "law", "--yes"]);
    not_asked(&anna);
}

/// Somebody has switched the diary off: then everything counts that ever stood openly there.
#[test]
fn without_the_diary_somebody_is_asked_once_too_often() {
    let w = World::new();
    let anna = once_ordinary(&w);
    anna.run("git", &["config", "core.logAllRefUpdates", "false"]);
    fs::remove_dir_all(anna.repo.join(".git/logs")).unwrap();
    commit(&anna);
    fs::remove_file(anna.repo.join("law/later.txt")).unwrap();
    anna.run("cflk", &["save"]);
    fs::remove_file(anna.repo.join("law/a.txt")).unwrap();
    let said = anna.fails("cflk", &["save"]);
    assert!(said.contains("a.txt is missing here"), "{said}");
    anna.run("cflk", &["git", "law", "rm", "-q", "--cached", "a.txt"]);
    anna.run("cflk", &["save"]);
}

/// Each working copy has a diary of its own.
#[test]
fn a_further_working_copy_is_not_taken_for_this_one() {
    let w = World::new();
    let anna = once_ordinary(&w);
    commit(&anna);
    anna.run("git", &["worktree", "add", "-q", "../second", "-b", "side"]);
    let second = anna.repo.with_file_name("second");
    let there = |how: &[&str]| anna.run("git", &[&["-C", "../second"], how].concat());
    let open = anna
        .command("cflk", &["open"])
        .current_dir(&second)
        .output();
    assert!(open.unwrap().status.success());
    there(&["checkout", "-qf", "HEAD~1"]);
    there(&["checkout", "-qf", "side"]);
    assert!(!second.join("law/a.txt").exists() && second.join("law/later.txt").exists());
    let save = anna
        .command("cflk", &["save"])
        .current_dir(&second)
        .output();
    let said = String::from_utf8(save.unwrap().stderr).unwrap();
    assert!(said.contains("a.txt is missing here"), "{said}");
    not_asked(&anna);
}
