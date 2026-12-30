//! What is locked must not lie open anywhere else: not in the repository around it, not at the forge, not in a place that others can read.

mod world;
use serde_json::json;
use std::{fs, path::Path};
use world::{files, holds, lfs_is_here, Person, World};

const SECRET: &str = "salary of Anna is 4711 per month";

/// As somebody does it every day who does not think of cflk: everything in, commit, push. Gives whether the commit was refused, and what was said.
fn add_all_and_push(p: &Person, w: &World) -> (bool, String) {
    let add = p.command("git", &["add", "-A"]).output().unwrap();
    assert!(add.status.success());
    let o = p
        .command("git", &["commit", "-qm", "all"])
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&o.stderr).into_owned();
    let _ = p
        .command("git", &["push", "-q", "origin", "HEAD:main"])
        .output();
    assert!(!holds(&w.all_the_forge_sees(), SECRET), "{said}");
    (o.status.success(), said)
}

fn two(w: &World) -> Person<'_> {
    let anna = w.person("anna");
    anna.begin();
    anna.write("law/pay.txt", SECRET);
    anna.write("own/pay.txt", SECRET);
    anna.run("cflk", &["lock", "law", "own/pay.txt"]);
    anna
}

#[test]
fn a_copy_or_another_name_does_not_get_into_the_repository_around_it() {
    for (n, to) in ["own/pay-2026.txt", "pay copy.txt", "deep/er/x.txt"]
        .iter()
        .enumerate()
    {
        let w = World::new();
        let anna = two(&w);
        let to = anna.repo.join(to);
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        match n {
            0 => fs::rename(anna.repo.join("own/pay.txt"), &to).unwrap(),
            _ => drop(fs::copy(anna.repo.join("law/pay.txt"), &to).unwrap()),
        }
        let (done, said) = add_all_and_push(&anna, &w);
        assert!(
            !done && said.contains("has the same content as a file in"),
            "{said}"
        );
        // whoever means it can
        anna.run("git", &["commit", "-q", "--no-verify", "-m", "meant"]);
        assert!(!anna
            .command("git", &["push", "-q", "origin", "HEAD:main"])
            .output()
            .unwrap()
            .status
            .success());
        anna.run("git", &["push", "-q", "--no-verify", "origin", "HEAD:main"]);
        assert!(holds(&w.all_the_forge_sees(), SECRET));
    }
}

#[test]
fn a_single_file_renamed_and_changed_is_asked_about() {
    let w = World::new();
    let anna = two(&w);
    fs::rename(
        anna.repo.join("own/pay.txt"),
        anna.repo.join("own/pay-2026.txt"),
    )
    .unwrap();
    anna.write(
        "own/pay-2026.txt",
        format!("{SECRET}, and 4900 from May on"),
    );
    let (done, said) = add_all_and_push(&anna, &w);
    assert!(!done && said.contains("may be own/pay.txt"), "{said}");
    // the file is back in its place, and the other one is an ordinary one
    anna.write("own/pay-2026.txt", "open to everybody");
    anna.run("cflk", &["open"]);
    assert_eq!(anna.read("own/pay.txt"), SECRET);
    assert!(add_all_and_push(&anna, &w).0);
}

#[test]
fn the_copies_of_an_editor_are_hidden_too() {
    let w = World::new();
    let anna = two(&w);
    for n in [
        "pay.txt~",
        ".pay.txt.swp",
        "#pay.txt#",
        ".#pay.txt",
        ".~lock.pay.txt#",
        "pay.txt.bak",
    ] {
        anna.write(&format!("own/{n}"), format!("{SECRET} and more"));
    }
    anna.write("own/other.txt", "open\n");
    add_all_and_push(&anna, &w);
    assert_eq!(
        anna.run("git", &["ls-files", "own"]),
        "own/other.txt\n",
        "only the ordinary file"
    );
}

#[test]
fn a_folder_moved_by_hand_is_refused_whatever_the_depth() {
    for to in ["law2", "archive/law", "archive/2026/law"] {
        let w = World::new();
        let anna = two(&w);
        // for git the folder is a submodule there, and she does not want to hear about those
        anna.run("git", &["config", "diff.ignoreSubmodules", "all"]);
        anna.write("law/new.txt", format!("{SECRET}, not saved yet"));
        let new = anna.repo.join(to);
        fs::create_dir_all(new.parent().unwrap()).unwrap();
        fs::rename(anna.repo.join("law"), &new).unwrap();
        // git may take it in as a repository of its own, by its number, or file by file
        let _ = anna.command("git", &["add", "-A"]).output().unwrap();
        let o = anna
            .command("git", &["commit", "-qm", "all"])
            .output()
            .unwrap();
        let _ = anna
            .command("git", &["push", "-q", "origin", "HEAD:main"])
            .output();
        assert!(!holds(&w.all_the_forge_sees(), SECRET), "{to}");
        let said = String::from_utf8_lossy(&o.stderr);
        assert!(!o.status.success(), "{to}: {said}");
        // and the way out of it
        anna.run("git", &["reset", "-q"]);
        anna.run("cflk", &["move", "law", to]);
        assert_eq!(anna.run("git", &["status", "--porcelain"]), "", "{to}");
        anna.run("cflk", &["save"]);
        let ben = w.person("ben");
        ben.run("cflk", &["open"]);
        assert!(ben.read(&format!("{to}/new.txt")).contains("not saved yet"));
    }
}

#[test]
fn an_open_version_that_comes_back_is_not_committed_again() {
    let w = World::new();
    let anna = w.person("anna");
    anna.write("law/pay.txt", "old, open");
    anna.begin();
    anna.run("cflk", &["lock", "law"]);
    // before the taking out was committed: git's list has the open one again
    anna.run("git", &["reset", "-q", "--hard"]);
    anna.write("law/pay.txt", SECRET);
    let (done, said) = add_all_and_push(&anna, &w);
    assert!(
        !done && said.contains("lies in law, which is locked"),
        "{said}"
    );
    // taking it out is always allowed
    anna.run("git", &["reset", "-q"]);
    anna.run("git", &["rm", "-r", "-q", "--cached", "law"]);
    anna.run("git", &["commit", "-qm", "law is locked"]);
    // by a way git does not ask at: the push still does
    let id = anna.run("git", &["hash-object", "-w", "law/pay.txt"]);
    let entry = format!("100644,{},law/pay.txt", id.trim());
    anna.run("git", &["update-index", "--add", "--cacheinfo", &entry]);
    anna.run("git", &["commit", "-q", "--no-verify", "-m", "x"]);
    let said = anna.fails("git", &["push", "-q", "origin", "HEAD:main"]);
    assert!(
        said.contains("law/pay.txt lies in law, which is locked"),
        "{said}"
    );
    assert!(!holds(&w.all_the_forge_sees(), SECRET));
}

#[test]
fn everyday_work_around_it_is_never_refused() {
    let w = World::new();
    let anna = two(&w);
    anna.write("law/empty.txt", "");
    anna.write("law/.gitkeep", "");
    anna.write("a/LICENSE", "the same licence everywhere\n");
    anna.run("git", &["add", "-A"]);
    anna.run("git", &["commit", "-qm", "open before"]);
    anna.run("git", &["push", "-q", "origin", "HEAD:main"]);
    anna.write("law/LICENSE", "the same licence everywhere\n");
    anna.run("cflk", &["save"]);
    // empty files, git's own ones, a copy and another name of what the repository holds openly already
    anna.write("b/empty.txt", "");
    anna.write("b/.gitkeep", "");
    anna.write("b/new.txt", "new\n");
    fs::copy(anna.repo.join("a/LICENSE"), anna.repo.join("b/LICENSE")).unwrap();
    assert!(add_all_and_push(&anna, &w).0);
    anna.run("git", &["mv", "a", "c"]);
    anna.run("git", &["commit", "-qm", "renamed"]);
    anna.run("git", &["push", "-q", "origin", "HEAD:main"]);
    // a commit of one file, an amended one, a merge, a branch, a tag, one that goes
    anna.write("b/new.txt", "newer\n");
    anna.run("git", &["commit", "-qm", "one", "b/new.txt"]);
    anna.run("git", &["commit", "-q", "--amend", "-m", "one, better"]);
    anna.run("git", &["switch", "-qc", "side", "HEAD~1"]);
    anna.write("side.txt", "side\n");
    anna.run("git", &["add", "side.txt"]);
    anna.run("git", &["commit", "-qm", "side"]);
    anna.run("git", &["switch", "-q", "-"]);
    anna.run("git", &["merge", "-q", "--no-edit", "side"]);
    anna.run("git", &["tag", "v1"]);
    anna.run("git", &["push", "-q", "origin", "HEAD:main", "side", "v1"]);
    anna.run("git", &["push", "-q", "origin", ":side"]);
    assert!(!holds(&w.all_the_forge_sees(), SECRET));
}

#[test]
fn a_big_file_is_recognised_too() {
    if !lfs_is_here() {
        return;
    }
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    let mut scan = SECRET.as_bytes().to_vec();
    scan.extend([0; 5]);
    scan.resize(3 << 20, 7);
    anna.write("law/scan.pdf", &scan);
    anna.run("cflk", &["lock", "law"]);
    anna.write("law/scan-2.pdf", [&scan[..], b"2"].concat());
    anna.run("cflk", &["save"]);
    for (from, to) in [("law/scan.pdf", "a.pdf"), ("law/scan-2.pdf", "b.pdf")] {
        fs::copy(anna.repo.join(from), anna.repo.join(to)).unwrap();
    }
    anna.write("other.pdf", vec![1; 3 << 20]); // of the same size
    let (done, said) = add_all_and_push(&anna, &w);
    assert!(!done, "{said}");
    assert!(
        said.contains("a.pdf has the same") && said.contains("b.pdf has the same"),
        "{said}"
    );
    assert!(!said.contains("other.pdf"), "{said}");
}

#[test]
fn a_shared_place_for_big_files_gets_nothing_readable() {
    if !lfs_is_here() {
        return;
    }
    let w = World::new();
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    let shared = w.dir.path().join("shared-lfs");
    for p in [&anna, &ben] {
        p.run(
            "git",
            &[
                "config",
                "--global",
                "lfs.storage",
                shared.to_str().unwrap(),
            ],
        );
    }
    anna.begin();
    let mut scan = SECRET.as_bytes().to_vec();
    scan.resize(3 << 20, 0);
    anna.write("law/scan.pdf", &scan);
    anna.write("own.pdf", &scan);
    anna.run("cflk", &["lock", "law", "own.pdf"]);
    ben.run("cflk", &["open"]);
    assert!(fs::read(ben.repo.join("law/scan.pdf")).unwrap() == scan);
    assert!(fs::read(ben.repo.join("own.pdf")).unwrap() == scan);
    // also by git's own ways
    scan[100] = 1;
    ben.write("law/scan.pdf", &scan);
    ben.run("git", &["-C", "law", "commit", "-qam", "by hand"]);
    ben.run("git", &["-C", "law", "push", "-q"]);
    anna.run("git", &["-C", "law", "pull", "-q"]);
    assert!(fs::read(anna.repo.join("law/scan.pdf")).unwrap() == scan);
    for f in files(&shared) {
        assert!(!holds(&fs::read(&f).unwrap(), SECRET), "{}", f.display());
    }
    assert!(!holds(&w.all_the_forge_sees(), SECRET));
}

#[test]
fn a_fresh_clone_is_told_that_something_is_locked_there() {
    let w = World::new();
    let anna = two(&w);
    let ben = w.person("ben");
    assert!(ben
        .run("cflk", &["status"])
        .contains("2 locked at the forge and not open here; `cflk open`"));
    // for somebody without any right, the same: they cannot be told more
    for place in ["law", "own/pay.txt"] {
        let id = format!("cflk-{}", anna.id(place));
        w.keys.lock().unwrap().refused.insert(("ben".into(), id));
    }
    assert!(ben.run("cflk", &["open"]).contains("2 stay locked"));
    assert!(ben
        .run("cflk", &["status"])
        .contains("2 locked at the forge"));
}

#[test]
fn nobody_else_on_this_computer_can_look_into_it() {
    use std::os::unix::fs::PermissionsExt;
    let w = World::new();
    let anna = two(&w);
    let all = anna.repo.join(".git/cflk");
    let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&all), 0o700);
    // also when it was made in another way before
    fs::set_permissions(&all, fs::Permissions::from_mode(0o755)).unwrap();
    anna.write("tax/a.txt", "a");
    anna.run("cflk", &["lock", "tax"]);
    assert_eq!(mode(&all), 0o700);
}

#[test]
fn an_inner_one_does_not_go_out_with_the_outer_one() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("law/a.txt", "for several\n");
    anna.write("law/court/secret.txt", SECRET);
    anna.run("cflk", &["lock", "law/court", "law"]);
    let inner = anna.id("law/court");
    let refused = ("ben".to_string(), format!("cflk-{inner}"));
    w.keys.lock().unwrap().refused.insert(refused);
    // by hand, with git's own commands inside the outer one
    let git = |args: &[&str]| {
        let all = [&["-C", "law"], args].concat();
        let o = anna.command("git", &all).output().unwrap();
        (
            o.status.success(),
            String::from_utf8_lossy(&o.stderr).into_owned(),
        )
    };
    git(&["add", "-f", "court"]); // as a repository of its own: a number, and a name
    let (done, said) = git(&["commit", "-qm", "x"]);
    assert!(
        !done && said.contains("lies in law/court, which is locked"),
        "{said}"
    );
    git(&["reset", "-q"]);
    fs::copy(
        anna.repo.join("law/court/secret.txt"),
        anna.repo.join("law/copy.txt"),
    )
    .unwrap();
    git(&["add", "-A"]);
    let (done, said) = git(&["commit", "-qm", "x"]);
    assert!(
        !done && said.contains("copy.txt has the same content as a file in law/court"),
        "{said}"
    );
    git(&["commit", "-q", "--no-verify", "-m", "x"]);
    let (done, said) = git(&["push", "-q"]);
    assert!(
        !done && said.contains("copy.txt has the same content"),
        "{said}"
    );
    // `cflk save` goes the same way
    let said = anna.fails("cflk", &["save"]);
    assert!(said.contains("copy.txt"), "{said}");
    let ben = w.person("ben");
    ben.run("cflk", &["open"]);
    assert!(!ben.has("law/copy.txt") && ben.has("law/a.txt"));
}

#[test]
fn what_opens_the_folders_is_not_handed_on() {
    let w = World::new();
    let mut anna = two(&w);
    let seen = w.dir.path().join("seen");
    // a hook of the folder's own, as any program that git starts
    let hooks = w.dir.path().join("hooks");
    fs::create_dir(&hooks).unwrap();
    let hook = hooks.join("reference-transaction");
    fs::write(&hook, format!("#!/bin/sh\nenv >> '{}'\n", seen.display())).unwrap();
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    anna.run(
        "git",
        &[
            "config",
            "--global",
            "core.hooksPath",
            hooks.to_str().unwrap(),
        ],
    );
    anna.more = vec![
        ("BAO_TOKEN".into(), "anna".into()),
        ("VAULT_TOKEN".into(), "anna".into()),
    ];
    anna.write("law/pay.txt", "4712");
    anna.run("cflk", &["save"]);
    let secret = w.dir.path().join("emergency");
    let mut ben = w.person("ben");
    ben.run(
        "git",
        &[
            "config",
            "--global",
            "core.hooksPath",
            hooks.to_str().unwrap(),
        ],
    );
    ben.more = vec![("CFLK_EMERGENCY_FILE".into(), secret.display().to_string())];
    ben.run("cflk", &["open"]);
    assert_eq!(ben.read("law/pay.txt"), "4712");
    let env = fs::read_to_string(&seen).unwrap();
    for name in ["BAO_TOKEN", "VAULT_TOKEN", "CFLK_EMERGENCY_FILE"] {
        assert!(!env.contains(name), "{name}");
    }
}

#[test]
fn a_killed_opening_leaves_nothing_the_repository_around_it_sees() {
    let w = World::new();
    let anna = two(&w);
    let ben = w.person("ben");
    ben.run("cflk", &["open"]);
    // as a kill leaves it: files beside their place
    for place in ["law", "own/pay.txt"] {
        let id = ben.id(place);
        let folder = if place == "law" { "law" } else { "own" };
        ben.write(&format!("{folder}/.cflk-new-{id}/pay.txt"), SECRET);
        ben.remembers(place, "laying", json!("Files"));
    }
    assert_eq!(ben.run("git", &["status", "--porcelain", "-uall"]), "");
    ben.run("cflk", &["open"]);
    let left = files(&ben.repo)
        .into_iter()
        .filter(|f| f.to_string_lossy().contains(".cflk-new"));
    assert_eq!(left.count(), 0);
    let _ = anna;
}

/// Beside one big scan the small ones are only notes in the folder's repository too, and what is not saved yet is not in it at all.
#[test]
fn small_files_unsaved_ones_and_notes_are_recognised() {
    if !lfs_is_here() {
        return;
    }
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    let scan = |n: u8| [SECRET.as_bytes(), &[0, n]].concat();
    anna.write("law/big.pdf", vec![0; 3 << 20]);
    anna.write("law/small.pdf", scan(1));
    anna.write("law/pay.txt", SECRET);
    anna.run("cflk", &["lock", "law"]);
    anna.write("law/unsaved.txt", format!("{SECRET}, unsaved"));
    anna.write("law/unsaved.pdf", scan(2));
    let copy = |from: &str, to: &str| {
        let from = anna.repo.join("law").join(from);
        fs::copy(from, anna.repo.join(to)).unwrap();
    };
    copy("small.pdf", "a.pdf");
    copy("unsaved.txt", "b.txt");
    copy("unsaved.pdf", "c.pdf");
    anna.write("other.pdf", scan(3)); // of the same size
    let (done, said) = add_all_and_push(&anna, &w);
    assert!(!done && !said.contains("other.pdf"), "{said}");
    for n in ["a.pdf", "b.txt", "c.pdf"] {
        assert!(said.contains(&format!("{n} has the same")), "{said}");
    }
    // the other way round: the repository around it keeps only notes
    for n in ["a.pdf", "b.txt", "c.pdf", "other.pdf"] {
        fs::remove_file(anna.repo.join(n)).unwrap();
    }
    anna.run("git", &["lfs", "install", "--local"]);
    anna.write(
        ".gitattributes",
        "*.txt filter=lfs diff=lfs merge=lfs -text\n",
    );
    copy("pay.txt", "d.txt");
    copy("unsaved.txt", "e.txt");
    let (done, said) = add_all_and_push(&anna, &w);
    assert!(!done, "{said}");
    for n in ["d.txt", "e.txt"] {
        assert!(said.contains(&format!("{n} has the same")), "{said}");
    }
}

/// Git names contents by SHA-1 so far, and by SHA-256 in repositories that are made for it. A locked folder does as the repository around it; with other names
/// the same content would not be recognised. (`GIT_DEFAULT_HASH=sha256 cargo test` runs everything that way.)
#[test]
fn a_copy_is_recognised_with_the_new_names_of_git_too() {
    let w = World::named_by(&["--object-format=sha256"]);
    let (anna, ben) = (two(&w), w.person("ben"));
    anna.write("copy.txt", SECRET);
    let (done, said) = add_all_and_push(&anna, &w);
    assert!(!done && said.contains("copy.txt has the same"), "{said}");
    fs::remove_file(anna.repo.join("copy.txt")).unwrap();
    anna.write("law/pay.txt", "4712\n");
    anna.run("cflk", &["save"]);
    ben.run("cflk", &["open"]);
    assert_eq!(ben.read("law/pay.txt"), "4712\n");
}

/// What lies in a locked folder is locked in whatever state git has it: undecided after both sides changed it, or on an ignore list. And so is every version
/// from before, also of a big file.
#[test]
fn undecided_and_ignored_files_and_older_films_are_recognised() {
    if !lfs_is_here() {
        return;
    }
    let w = World::new();
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    let film = |n: u8| [vec![0], vec![n; 2 << 20]].concat();
    anna.write("law/film.mkv", film(1));
    anna.write("law/pay.txt", "4711\n");
    anna.write("pass.txt", "one\n");
    anna.run("cflk", &["lock", "law", "pass.txt"]);
    anna.write("law/film.mkv", film(2));
    anna.run("cflk", &["save"]);
    ben.run("cflk", &["open"]);
    for (p, text) in [(&ben, "ben's"), (&anna, "anna's")] {
        p.write("law/pay.txt", format!("{SECRET}, {text}\n"));
        p.write("pass.txt", format!("{SECRET}, {text}, too\n"));
    }
    ben.run("cflk", &["save"]);
    let said = anna.fails("cflk", &["save"]);
    assert!(said.contains("both sides changed"), "{said}");
    anna.write("law/.gitignore", "*.tmp\n");
    anna.write("law/draft.tmp", format!("{SECRET}, only a draft\n"));
    // half decided: no longer what git itself has written there and kept
    for f in ["law/pay.txt", "pass.txt"] {
        let text = anna.read(f).replace("=======\n", "");
        assert!(text.contains(SECRET) && text.contains("<<<"), "{f}: {text}");
        anna.write(f, text);
    }
    for (from, to) in [
        ("law/pay.txt", "a.txt"),
        ("pass.txt", "b.txt"),
        ("law/draft.tmp", "c.txt"),
    ] {
        fs::copy(anna.repo.join(from), anna.repo.join(to)).unwrap();
    }
    anna.write("d.mkv", film(1));
    anna.write("other.mkv", film(3));
    let (done, said) = add_all_and_push(&anna, &w);
    assert!(!done && !said.contains("other.mkv"), "{said}");
    for n in ["a.txt", "b.txt", "c.txt", "d.mkv"] {
        assert!(said.contains(&format!("{n} has the same")), "{n}: {said}");
    }
}

/// Moved or copied without `cflk move`, and everything in it changed since: then no content is the same, and only its pointer tells what it is.
#[test]
fn a_changed_folder_moved_or_copied_by_hand_is_known_by_its_pointer() {
    for (how, to) in [
        ("-r", "law2"),
        ("-r", "archive/2026/law"),
        ("mv", "archive/law"),
    ] {
        let w = World::new();
        let anna = two(&w);
        anna.write("law/pay.txt", format!("{SECRET}, changed"));
        fs::create_dir_all(anna.repo.join(to).parent().unwrap()).unwrap();
        if how == "mv" {
            anna.run("mv", &["law", to]);
        } else {
            anna.run("cp", &["-r", "law", to]);
        }
        anna.write(&format!("{to}/pay.txt"), format!("{SECRET}, changed again"));
        let (done, said) = add_all_and_push(&anna, &w);
        assert!(!done, "{how} {to}: {said}");
        assert!(said.contains("cflk move"), "{how} {to}: {said}");
    }
}

/// By a rule for line ends a file lies there with other bytes than it was saved with, and for git it is unchanged all the same.
#[test]
fn a_copy_is_recognised_as_it_lies_there_and_as_it_was_saved() {
    for (n, copy) in [
        &b"4711;secret\r\nand more\r\n"[..],
        b"4711;secret\nand more\n",
    ]
    .iter()
    .enumerate()
    {
        let w = World::new();
        let anna = w.person("anna");
        anna.begin();
        anna.write("law/.gitattributes", "*.csv text eol=crlf\n");
        anna.write("law/pay.csv", "4711;secret\r\nand more\r\n");
        anna.run("cflk", &["lock", "law"]);
        let left = anna.run("git", &["-C", "law", "status", "--short"]);
        assert_eq!(left, "");
        assert!(anna.read("law/pay.csv").contains('\r'));
        anna.write("copy.csv", copy);
        anna.run("git", &["add", "copy.csv"]);
        let said = anna.fails("git", &["commit", "-qm", "copy"]);
        assert!(
            said.contains("has the same content as a file in law"),
            "{n}: {said}"
        );
        // another text of the same length is none of its business
        anna.write("copy.csv", "4".repeat(copy.len()));
        anna.run("git", &["add", "copy.csv"]);
        anna.run("git", &["commit", "-qm", "something else"]);
    }
}

/// The repository around it may turn line ends (`text=auto`), and then what git puts in is not what lies in the folder, byte for byte. Asked before the commit,
/// and before the push once more.
#[test]
fn a_copy_is_recognised_whatever_line_ends_it_has() {
    let [short, long, both] = [
        "4711;secret\nand more\n",
        "4711;secret\r\nand more\r\n",
        "4711;secret\r\nand more\n",
    ];
    // what is locked, whether it was saved, what is copied, and whether git turns that
    for (there, saved, copy, turns) in [
        (long, false, long, true),
        (long, true, long, true),
        (both, true, both, true),
        (both, false, short, false),
        (both, true, long, false),
        (short, true, both, false),
        (short, false, long, false),
    ] {
        let w = World::new();
        let anna = w.person("anna");
        anna.begin();
        anna.write("law/a.txt", "one\n");
        if saved {
            anna.write("law/pay.csv", there);
        }
        anna.run("cflk", &["lock", "law"]);
        if saved {
            // an older version by now, and nothing like it lies there any more
            anna.write("law/pay.csv", "0815;another one\n");
            anna.run("cflk", &["save"]);
        } else {
            anna.write("law/pay.csv", there);
        }
        if turns {
            anna.write(".gitattributes", "* text=auto\n");
        }
        anna.write("copy.csv", copy);
        anna.run("git", &["add", "."]);
        let has = anna.run("git", &["cat-file", "blob", ":copy.csv"]);
        assert_eq!(has.contains('\r'), copy != short && !turns, "{has:?}");
        for (done, args) in [
            ("committed", &["commit", "-qm", "copy"][..]),
            ("pushed", &["push", "-q", "origin", "HEAD:main"]),
        ] {
            let said = anna.fails("git", args);
            let why = "copy.csv has the same content as a file in law";
            let nothing = format!("nothing was {done}");
            let what = format!("{there:?} {saved} {copy:?} {turns}: {said}");
            assert!(said.contains(why) && said.contains(&nothing), "{what}");
            if done == "committed" {
                anna.run("git", &["commit", "-q", "--no-verify", "-m", "copy"]);
            }
        }
    }
}

/// What the guard cannot look at may be what it looks for.
#[test]
fn a_locked_file_that_cannot_be_read_stops_the_commit() {
    use std::os::unix::fs::PermissionsExt;
    if !lfs_is_here() {
        return;
    }
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("law/a.txt", "one\n");
    anna.run("cflk", &["lock", "law"]);
    anna.run("git", &["lfs", "install", "--local"]);
    anna.write(
        ".gitattributes",
        "*.pdf filter=lfs diff=lfs merge=lfs -text\n",
    );
    // never saved, and outside only as a note
    let scan = vec![7; 2 << 20];
    anna.write("law/scan.pdf", &scan);
    anna.write("copy.pdf", &scan);
    anna.run("git", &["add", ".gitattributes", "copy.pdf"]);
    let there = anna.repo.join("law/scan.pdf");
    let may = |mode| fs::set_permissions(&there, fs::Permissions::from_mode(mode)).unwrap();
    may(0o000);
    if fs::read(&there).is_ok() {
        return eprintln!("this one may read everything: not tested");
    }
    let said = anna.fails("git", &["commit", "-qm", "copy"]);
    assert!(said.contains("scan.pdf"), "{said}");
    may(0o644);
    let said = anna.fails("git", &["commit", "-qm", "copy"]);
    assert!(said.contains("copy.pdf has the same content"), "{said}");
}

/// Git asks every hook, also after one has said no. That of git-lfs would send the big files while the guard refuses the push.
#[test]
fn a_refused_push_sends_no_big_file_either() {
    if !lfs_is_here() {
        return;
    }
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    let mut scan = SECRET.as_bytes().to_vec();
    scan.resize(2 << 20, 7);
    anna.write("law/scan.pdf", &scan);
    anna.run("cflk", &["lock", "law"]);
    anna.run("git", &["lfs", "install", "--local"]);
    anna.write(
        ".gitattributes",
        "*.pdf filter=lfs diff=lfs merge=lfs -text\n",
    );
    anna.write("copy.pdf", &scan);
    anna.write("free.pdf", vec![1; 2 << 20]);
    anna.run("git", &["add", ".gitattributes", "copy.pdf", "free.pdf"]);
    anna.run("git", &["commit", "-q", "--no-verify", "-m", "copy"]);
    let all = w.forge().join("lfs/objects");
    let before = files(&all).len();
    let said = anna.fails("git", &["push", "-q", "origin", "HEAD:main"]);
    assert!(said.contains("copy.pdf has the same content"), "{said}");
    assert_eq!(files(&all).len(), before, "{said}");
    assert!(!holds(&w.all_the_forge_sees(), SECRET));
    // and without it both hooks do their work
    anna.run("git", &["rm", "-q", "--cached", "copy.pdf"]);
    anna.run("git", &["commit", "-q", "--amend", "-m", "no copy"]);
    anna.run("git", &["push", "-q", "origin", "HEAD:main"]);
    assert_eq!(files(&all).len(), before + 1);
}

/// Nothing was locked in `law` until now, so nobody asked there before a commit.
#[test]
fn a_folder_that_moves_into_a_locked_one_is_guarded_there() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("law/a.txt", "for several\n");
    anna.write("medical/x.txt", SECRET);
    anna.run("cflk", &["lock", "law", "medical"]);
    anna.run("cflk", &["move", "medical", "law/medical"]);
    fs::copy(
        anna.repo.join("law/medical/x.txt"),
        anna.repo.join("law/copy.txt"),
    )
    .unwrap();
    anna.run("git", &["-C", "law", "add", "-A"]);
    let said = anna.fails("git", &["-C", "law", "commit", "-qm", "all"]);
    let why = "copy.txt has the same content as a file in law/medical";
    assert!(said.contains(why), "{said}");
}

/// The upload of an archive takes hours, and meanwhile others work in the repository around it. And when it comes to nothing, everything is as before.
#[test]
fn while_it_is_being_locked_nobody_commits_it_by_accident() {
    if !lfs_is_here() {
        return;
    }
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    let mut scan = SECRET.as_bytes().to_vec();
    scan.resize(2 << 20, 0); // with a zero byte near its beginning it is no text, and so a big file
    anna.write("law/scan.pdf", &scan);
    anna.write("law/pay.txt", SECRET);
    let seen = || anna.run("git", &["status", "--porcelain"]);
    let list = anna.repo.join(".git/info/exclude");
    // nothing has arrived: no key, so nothing was sent
    w.keys.lock().unwrap().off = true;
    anna.fails("cflk", &["lock", "law"]);
    assert_eq!(seen(), "?? law/\n");
    // the number is not lost, and with it the key that may be at the server by now
    let unused = anna.repo.join(".git/cflk/unused");
    let noted = fs::read_to_string(&unused).unwrap();
    let number = noted.split(' ').next().unwrap();
    // a person had hidden it before: that line stays
    let own = fs::read_to_string(&list).unwrap_or_default() + "/law\n";
    fs::write(&list, &own).unwrap();
    anna.fails("cflk", &["lock", "law"]);
    assert_eq!(fs::read_to_string(&list).unwrap(), own);
    fs::write(&list, own.replace("/law\n", "")).unwrap();
    // the big file has arrived, and then the line breaks
    w.keys.lock().unwrap().off = false;
    w.refuse(true);
    let said = anna.fails("cflk", &["lock", "law"]);
    assert!(
        said.contains("the same command once more sends other bytes"),
        "{said}"
    );
    assert_eq!(seen(), "");
    let said = anna.run("cflk", &["status"]);
    assert!(said.contains("law is not locked completely"), "{said}");
    assert!(said.contains(number) && !unused.exists(), "{said}");
    w.refuse(false);
    let _ = add_all_and_push(&anna, &w);
    // and the guard counts it already, for its own place and for copies
    anna.run("git", &["add", "-f", "law/pay.txt"]);
    let (done, said) = add_all_and_push(&anna, &w);
    assert!(!done && said.contains("law/pay.txt lies in law"), "{said}");
    anna.run("git", &["rm", "-q", "--cached", "law/pay.txt"]);
    fs::copy(anna.repo.join("law/pay.txt"), anna.repo.join("copy.txt")).unwrap();
    let (done, said) = add_all_and_push(&anna, &w);
    let why = "copy.txt has the same content as a file in law";
    assert!(!done && said.contains(why), "{said}");
    anna.run("git", &["rm", "-qf", "--cached", "copy.txt"]);
    fs::remove_file(anna.repo.join("copy.txt")).unwrap();
    // while another one is at it, that is no fault
    let at = fs::read_dir(anna.repo.join(".git/cflk")).unwrap().flatten();
    let at = at.map(|e| e.path()).find(|p| p.join("memo.json").exists());
    let busy = fs::File::create(at.unwrap().join("making")).unwrap();
    busy.lock().unwrap();
    for command in ["status", "save"] {
        let said = anna.run("cflk", &[command]);
        assert!(
            said.contains("law is being locked at this moment"),
            "{said}"
        );
    }
    drop(busy);
    anna.run("cflk", &["lock", "law"]);
    assert_eq!(seen(), "");
    let said = anna.run("cflk", &["status"]);
    assert!(said.trim_end().ends_with("law  saved"), "{said}");
}

/// Killed while the big files come, after the small ones lie there already.
#[test]
fn the_guard_is_there_before_the_first_open_file() {
    if !lfs_is_here() {
        return;
    }
    let w = World::new();
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    anna.write("law/pay.txt", SECRET);
    anna.write("law/scan.pdf", vec![0; 2 << 20]);
    anna.run("cflk", &["lock", "law"]);
    ben.run("git", &["pull", "-q", "origin", "main"]);
    assert!(world::dies_at(&ben, 1, &["open"]));
    fs::copy(ben.repo.join("law/pay.txt"), ben.repo.join("copy.txt")).unwrap();
    let (done, said) = add_all_and_push(&ben, &w);
    assert!(!done && said.contains("has the same content"), "{said}");
}

/// Somebody has put the wrong half of the emergency key into the settings. It must not get into a log on top of that.
#[test]
fn the_secret_half_in_the_wrong_place_is_not_shown() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("law/pay.txt", SECRET);
    let text = fs::read_to_string(w.dir.path().join("emergency")).unwrap();
    let secret = text.lines().find(|l| !l.starts_with('#')).unwrap();
    anna.run("git", &["config", "--global", "cflk.emergency", secret]);
    let said = anna.fails("cflk", &["lock", "law"]);
    assert!(said.contains("is not the public half"), "{said}");
    assert!(!said.contains(&secret[..20]), "{said}");
}

/// A pointer to any other repository says nothing about locked folders, whatever its name ends with.
#[test]
fn only_a_pointer_to_a_locked_folder_counts() {
    let w = World::new();
    let anna = two(&w);
    let id = anna.id("law");
    for (n, (way, locked)) in [
        ("/work/notcflk/archive/git".to_string(), false),
        (format!("/work/notcflk/{id}/git"), false),
        ("/work/.git/cflk/archive/git".into(), false),
        ("/work/cflk/git".into(), false),
        (format!("../.git/cflk/{id}/git"), true),
        ("/away/.git/cflk/0123456789abcdef/git".into(), true),
    ]
    .iter()
    .enumerate()
    {
        let f = format!("reports{n}/public.txt");
        anna.write(&f, format!("public {n}\n"));
        anna.run("git", &["add", &f]);
        anna.write(&format!("reports{n}/.git"), format!("gitdir: {way}\n"));
        if *locked {
            let said = anna.fails("git", &["commit", "-qm", "report"]);
            assert!(said.contains("moved or copied by hand"), "{way}: {said}");
            anna.run("git", &["rm", "-q", "--cached", &f]);
        } else {
            anna.run("git", &["commit", "-qm", "report"]);
        }
    }
}

/// Somebody has put a command of his own around the guard, and written that in his own way. It stays, and the other half is added.
#[test]
fn a_guard_that_somebody_has_set_up_himself_stays() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    let own = "[hook \"cflk-commit\"]\n\tevent=pre-commit\n\tevent = pre-merge-commit\n\tcommand=MINE=1 cflk hook pre-commit\n";
    let at = anna.repo.join(".git/config");
    let text = fs::read_to_string(&at).unwrap() + own;
    fs::write(&at, &text).unwrap();
    anna.write("law/pay.txt", SECRET);
    anna.run("cflk", &["lock", "law"]);
    let now = fs::read_to_string(&at).unwrap();
    assert!(now.starts_with(&text), "{now}");
    assert_eq!(now.matches("[hook \"cflk-commit\"]").count(), 1, "{now}");
    assert_eq!(now.matches("[hook \"cflk-push\"]").count(), 1, "{now}");
    let command = anna.run("git", &["config", "hook.cflk-commit.command"]);
    assert_eq!(command, "MINE=1 cflk hook pre-commit\n");
    fs::copy(anna.repo.join("law/pay.txt"), anna.repo.join("copy.txt")).unwrap();
    let (done, said) = add_all_and_push(&anna, &w);
    assert!(!done && said.contains("has the same content"), "{said}");
}

/// With a link nothing goes along but the name of what it leads to. One that leads to itself is only a strange link, also where a folder was before.
#[test]
fn a_link_is_only_a_link() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("law/a.txt", "a\n");
    anna.write("law/round/b.mkv", "b\n");
    anna.run("cflk", &["lock", "law"]);
    let link = |to: &str, at: &str| std::os::unix::fs::symlink(to, anna.repo.join(at)).unwrap();
    link("law", "the law");
    link("law/a.txt", "a.txt");
    link("round", "round");
    anna.run("git", &["add", "-A"]);
    anna.run("git", &["commit", "-qm", "links"]);
    anna.run("git", &["push", "-q", "origin", "HEAD:main"]);
    std::fs::remove_dir_all(anna.repo.join("law/round")).unwrap();
    link("round", "law/round");
    if lfs_is_here() {
        // the first film, and with it a rule for all of them, also for the one that was behind the link
        anna.write("law/film.mkv", vec![0; 1 << 20]);
    }
    anna.run("cflk", &["save"]);
    let ben = w.person("ben");
    ben.run("cflk", &["open"]);
    for (at, to) in [
        ("the law", "law"),
        ("round", "round"),
        ("law/round", "round"),
    ] {
        let there = std::fs::read_link(ben.repo.join(at)).unwrap();
        assert_eq!(there, std::path::Path::new(to), "{at}");
    }
    assert_eq!(ben.read("the law/a.txt"), "a\n");
}

/// A new rule, or a name that a rule does not meet, writes what lay open before in another form: a big file as its note, a text with other line ends. That is
/// nothing new, also when a copy of it is locked. What was never open before is, in the same commit, also in the place of something open.
#[test]
fn another_form_of_what_was_open_before_is_nothing_new() {
    if !lfs_is_here() {
        return;
    }
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    let scan = [&b"%PDF\0"[..], &[7; 3000]].concat();
    for (n, content) in [
        ("scan.pdf", &scan[..]),
        ("list.txt", b"one\r\ntwo\r\n"),
        ("copy.pdf", b"%PDF\0 and never open"),
        ("over.pdf", b"%PDF\0 and never open either"),
    ] {
        anna.write(&format!("law/{n}"), content);
        if ["scan.pdf", "list.txt"].contains(&n) {
            anna.write(&format!("open/{n}"), content);
        }
    }
    let over = "%PDF\0 our own";
    anna.write("open/over.pdf", over);
    anna.run("git", &["add", "open"]);
    anna.run("git", &["commit", "-qm", "open"]);
    anna.run("git", &["push", "-q", "origin", "HEAD:main"]);
    anna.run("cflk", &["lock", "law"]);
    let form = |name: &str| anna.run("git", &["rev-parse", &format!("HEAD:{name}")]);
    let rules = "*.pdf filter=lfs diff=lfs merge=lfs -text\n*.txt text\n";
    let [scan, other] = ["open/scan.pdf", "open/scan"];
    for (rules, from, to) in [
        (rules, scan, scan),
        (rules, scan, other),
        (rules, other, scan),
        ("", scan, scan),
    ] {
        let was = form(from);
        if to != from {
            anna.run("git", &["mv", from, to]);
        }
        anna.write(".gitattributes", rules);
        for n in ["copy.pdf", "over.pdf"] {
            let [from, to] = ["law", "open"].map(|d| anna.repo.join(d).join(n));
            std::fs::copy(from, to).unwrap();
        }
        anna.run("git", &["add", "--renormalize", "."]);
        anna.run("git", &["add", "."]);
        let refused = |said: &str| {
            let bad: Vec<&str> = said.lines().filter(|l| l.starts_with("  ")).collect();
            let why = "has the same content as a file in law, which is locked";
            let right = ["copy", "over"].map(|n| format!("  open/{n}.pdf {why}"));
            assert_eq!(bad, right, "{to}: {said}");
        };
        refused(&anna.fails("git", &["commit", "-qm", "all"]));
        anna.run("git", &["commit", "-qm", "all", "--no-verify"]);
        refused(&anna.fails("git", &["push", "-q", "origin", "HEAD:main"]));
        anna.run("git", &["reset", "-q", "--soft", "HEAD~1"]);
        anna.run("git", &["rm", "-qf", "open/copy.pdf"]);
        anna.write("open/over.pdf", over);
        anna.run("git", &["add", "."]);
        anna.run("git", &["commit", "-qm", "another form"]);
        anna.run("git", &["push", "-q", "origin", "HEAD:main"]);
        assert_eq!(anna.run("git", &["status", "--short"]), "", "{to}");
        assert_ne!(form(to), was, "{to}");
    }
}

/// The same when `cflk` itself makes such a rule, with the first big file of its kind, and a copy lies in a folder that is locked in this one.
#[test]
fn the_first_big_file_makes_nothing_new_of_the_others() {
    if !lfs_is_here() {
        return;
    }
    let w = World::new();
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    let scan = [&b"%PDF\0"[..], &[7; 3000]].concat();
    anna.write("law/scan.pdf", &scan);
    anna.write("law/inner/scan.pdf", &scan);
    anna.run("cflk", &["lock", "law"]);
    anna.run("cflk", &["lock", "law/inner"]);
    anna.run("cflk", &["save"]);
    ben.run("cflk", &["open"]);
    anna.write("law/big.pdf", vec![0; 1 << 20]);
    anna.run("cflk", &["save"]);
    // while Ben saves a new version of the one, and `cflk` joins the two
    let new = [&scan[..], b"more"].concat();
    ben.write("law/scan.pdf", &new);
    ben.run("cflk", &["save"]);
    anna.run("cflk", &["open"]);
    for p in [&anna, &ben] {
        for (n, content) in [("law/scan.pdf", &new), ("law/inner/scan.pdf", &scan)] {
            assert_eq!(
                &std::fs::read(p.repo.join(n)).unwrap(),
                content,
                "{}",
                p.name
            );
        }
    }
}

/// Somebody else has committed openly what Anna has locked too. When she joins that by hand after a conflict, it is new here, but it lies open already.
#[test]
fn what_others_have_open_already_can_be_joined() {
    let w = World::new();
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    anna.write("list.txt", "one\n");
    anna.write("law/form.txt", "a form that everybody has\n");
    anna.write("law/secret.txt", SECRET);
    anna.run("git", &["add", "list.txt"]);
    anna.run("git", &["commit", "-qm", "list"]);
    anna.run("git", &["push", "-q", "origin", "HEAD:main"]);
    ben.run("git", &["pull", "-q", "--ff-only"]);
    anna.run("cflk", &["lock", "law"]);
    for (p, line) in [(&ben, "ben's\n"), (&anna, "anna's\n")] {
        p.write("list.txt", line);
        if p.name == "ben" {
            p.write("form.txt", "a form that everybody has\n");
        }
        p.run("git", &["add", "."]);
        p.run("git", &["commit", "-qm", &p.name]);
    }
    ben.run("git", &["push", "-q", "origin", "HEAD:main"]);
    for how in ["pull", "cherry-pick"] {
        let args: &[&str] = match how {
            "pull" => &["pull", "-q", "--no-rebase"],
            _ => &["cherry-pick", "origin/main"],
        };
        anna.fails("git", args);
        anna.write("list.txt", "both\n");
        anna.write("copy.txt", SECRET);
        anna.run("git", &["add", "."]);
        let said = anna.fails("git", &["commit", "-qm", "both"]);
        assert!(said.contains("copy.txt has the same content"), "{said}");
        assert!(!said.contains("form.txt"), "{how}: {said}");
        anna.run("git", &["rm", "-qf", "copy.txt"]);
        anna.run("git", &["commit", "-qm", "both"]);
        if how == "pull" {
            anna.run("git", &["reset", "-q", "--hard", "HEAD~1"]);
        }
    }
}

#[test]
fn what_a_power_cut_left_does_not_stop_the_work_around_it() {
    let w = World::new();
    let anna = two(&w);
    anna.write("law/draft.txt", "a draft that was never saved\n");
    anna.run("git", &["-C", "law", "add", "draft.txt"]);
    let id = anna.run("git", &["-C", "law", "rev-parse", ":draft.txt"]);
    let (at, id) = (anna.repo.join(".git/cflk"), id.trim());
    let file = at.join(anna.id("law")).join("git/objects");
    let file = file.join(&id[..2]).join(&id[2..]);
    fs::remove_file(&file).unwrap();
    fs::write(&file, "").unwrap();
    fs::remove_file(anna.repo.join("law/draft.txt")).unwrap();
    anna.write("other.txt", "something else\n");
    anna.run("git", &["add", "other.txt"]);
    anna.run("git", &["commit", "-qm", "other"]);
    // it cannot be read any more, but its name is known
    anna.write("copy.txt", "a draft that was never saved\n");
    anna.run("git", &["add", "copy.txt"]);
    let said = anna.fails("git", &["commit", "-qm", "copy"]);
    assert!(said.contains("copy.txt has the same content"), "{said}");
}

/// Its key is at the server already, and who may lock cannot delete it. But somebody may have got the right to that key by now, and it was for this folder.
#[test]
fn the_number_of_a_refused_locking_is_used_again_for_the_same_place() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    let unused = anna.repo.join(".git/cflk/unused");
    anna.write("law/a.txt", "one\n");
    anna.write("tax/b.txt", "two\n");
    w.refuse(true);
    anna.fails("cflk", &["lock", "law"]);
    w.refuse(false);
    let noted = fs::read_to_string(&unused).unwrap();
    let number = noted.split(' ').next().unwrap();
    anna.run("cflk", &["lock", "tax"]);
    assert_ne!(anna.id("tax"), number);
    anna.run("cflk", &["lock", "law"]);
    assert_eq!(anna.id("law"), number);
    assert!(!unused.exists());
    // one that has arrived after all, while nobody looked, belongs to something
    anna.write("more.txt", "three\n");
    fs::write(&unused, format!("{number} more.txt")).unwrap();
    anna.run("cflk", &["lock", "more.txt"]);
    assert_ne!(anna.id("more.txt"), number);
    assert!(!unused.exists());
}

/// Without the word of the forge nobody can tell whether something old would go out. So nothing goes: neither when it cannot be told which remote it is, nor when it has nothing of a
/// locked folder any more.
#[test]
fn a_forge_that_nobody_knows_or_that_has_lost_the_folder_stops_a_push() {
    let w = World::new();
    let anna = two(&w);
    let git = |args: &[&str]| anna.run("git", args);
    anna.write("open.txt", "open\n");
    git(&["add", "open.txt"]);
    git(&["commit", "-qm", "open"]);
    let address = git(&["remote", "get-url", "origin"]);
    git(&["remote", "rename", "origin", "one"]);
    git(&["remote", "add", "two", address.trim()]);
    let push = ["push", "-q", "two", "HEAD:refs/heads/new"];
    let no = anna.fails("git", &push);
    assert!(no.contains("which of the remotes"), "{no}");
    git(&["config", "cflk.remote", "one"]);
    git(&push);

    let gone = format!("refs/heads/cflk/{}", anna.id("law"));
    w.git(&["-C", "forge.git", "update-ref", "-d", &gone]);
    let push = ["push", "-q", "two", "HEAD:refs/heads/other"];
    let no = anna.fails("git", &push);
    assert!(no.contains("has nothing of law any more"), "{no}");
    // as it says
    anna.run("cflk", &["lock", "law"]);
    git(&push);
}

/// Somebody else has given a folder another place. He has not heard of that, and begins something of his own just there.
#[test]
fn the_place_that_somebody_else_has_given_it_is_guarded_too() {
    let w = World::new();
    let anna = two(&w);
    let ben = w.person("ben");
    ben.run("cflk", &["open"]);
    anna.run("cflk", &["move", "law", "contracts"]);
    ben.write("contracts/new.txt", "words of a new contract\n");
    ben.run("git", &["add", "contracts"]);
    ben.run("git", &["commit", "-qm", "a commit asks nobody else"]);
    // the second time there is nothing new at the forge any more, and nothing has moved here either
    for _ in 0..2 {
        let no = ben.fails("git", &["push", "-q", "origin", "HEAD:main"]);
        assert!(no.contains("contracts/new.txt lies in contracts"), "{no}");
    }
    assert!(!holds(&w.all_the_forge_sees(), "new contract"));
    ben.run("git", &["mv", "contracts", "mine"]);
    ben.run("git", &["commit", "-q", "--amend", "-m", "elsewhere"]);
    ben.run("git", &["push", "-q", "origin", "HEAD:main"]);
    ben.run("cflk", &["open"]);
    assert_eq!(ben.read("contracts/pay.txt"), SECRET);
}

/// What a refusal says for whoever means it is done here word by word. With `--no-verify` git would not ask git-lfs either, and that one sends the big files at this moment: the
/// forge would have the note of the film, and nobody the film.
#[test]
fn what_is_meant_to_be_open_goes_out_whole() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    let film = "a long film ".repeat(200_000);
    anna.write("law/film.mp4", &film);
    anna.run("cflk", &["lock", "law"]);
    anna.run("git", &["lfs", "install", "--local"]);
    anna.run("git", &["lfs", "track", "*.mp4"]);
    anna.write("open.mp4", &film);
    anna.run("git", &["add", "-A"]);
    for words in [
        &["commit", "-qm", "meant"][..],
        &["push", "-q", "origin", "HEAD:main"],
    ] {
        let no = anna.fails("git", words);
        assert!(no.contains("open.mp4 has the same content"), "{no}");
        let (_, way) = no.split_once("meant to be open: `git ").expect(&no);
        let way = way.split('`').next().unwrap().split(' ');
        let all: Vec<&str> = way.chain(words[1..].iter().copied()).collect();
        anna.run("git", &all);
    }
    let note = anna.run("git", &["show", "HEAD:open.mp4"]);
    let (_, number) = note.split_once("sha256:").unwrap();
    let number = number.lines().next().unwrap();
    let there = files(&w.forge().join("lfs/objects"));
    assert!(there.iter().any(|f| f.ends_with(number)), "{there:?}");
}

/// A bad disk, or somebody who tidies up, has taken away the memo of a folder, and with it where that lies. The guard would let its files out, so nothing goes on until it is
/// there again.
#[test]
fn a_folder_that_has_lost_its_memo_stops_everything() {
    // the lock of the memo is only the first thing that tells it; without that one the branches do, also where git calls it no repository any more
    let all = ["memo.json", "memo.lock", "git/HEAD"];
    for lost in [&all[..1], &all[..2], &all] {
        without_a_memo(lost);
    }
}

fn without_a_memo(lost: &[&str]) {
    let w = World::new();
    let anna = two(&w);
    let at = anna.repo.join(".git/cflk").join(anna.id("law"));
    anna.run("git", &["-C", "law", "branch", "never-sent"]);
    for name in lost {
        fs::remove_file(at.join(name)).unwrap();
    }
    for what in ["status", "save", "open"] {
        let said = anna.fails("cflk", &[what]);
        assert!(said.contains("memo.json is missing"), "{said}");
    }
    fs::copy(anna.repo.join("law/pay.txt"), anna.repo.join("copy.txt")).unwrap();
    let (done, said) = add_all_and_push(&anna, &w);
    assert!(!done && said.contains("memo.json is missing"), "{said}");
    fs::remove_file(anna.repo.join("copy.txt")).unwrap();
    // as the manual says
    anna.write("law/more.txt", "not saved yet\n");
    fs::rename(anna.repo.join("law"), anna.home.join("mine")).unwrap();
    let aside = anna.home.join("mine.git");
    fs::rename(&at, &aside).unwrap();
    anna.run("cflk", &["open"]);
    let old = aside.join("git");
    fs::write(old.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    let old = ["--git-dir", old.to_str().unwrap(), "log", "never-sent"];
    assert!(!anna.run("git", &old).is_empty());
    assert_eq!(anna.read("law/pay.txt"), SECRET);
    fs::copy(
        anna.home.join("mine/more.txt"),
        anna.repo.join("law/more.txt"),
    )
    .unwrap();
    anna.run("cflk", &["save"]);
}
