//! Ways to lose something, as a second reader described them on 2026-12-29. Each test is one course of events that lost or could have lost a file.

mod world;
use std::{io::Write, path::Path, process::Stdio};
use world::{files, World};

fn film(seed: u32) -> Vec<u8> {
    (seed..seed + 300_000)
        .flat_map(|n| n.wrapping_mul(2_654_435_761).to_le_bytes())
        .collect()
}

fn locked_films(w: &World) -> Vec<std::path::PathBuf> {
    files(&w.forge().join("lfs/objects"))
}

/// A second computer that opens everything has exactly what lies in `folder` here.
fn the_next_one_has_it(w: &World, name: &str, from: &Path, folder: &str) {
    let p = w.person(name);
    p.run("cflk", &["open"]);
    let list = |r: &Path| {
        let mut f: Vec<_> = files(&r.join(folder))
            .into_iter()
            .filter(|f| !f.ends_with(".git"))
            .map(|f| {
                (
                    f.strip_prefix(r).unwrap().to_path_buf(),
                    std::fs::read(&f).unwrap(),
                )
            })
            .collect();
        f.sort();
        f
    };
    let (here, there) = (list(from), list(&p.repo));
    assert!(!here.is_empty());
    assert!(
        here == there,
        "{:?} / {:?}",
        here.iter().map(|f| &f.0).collect::<Vec<_>>(),
        there.iter().map(|f| &f.0).collect::<Vec<_>>()
    );
}

#[test]
fn a_committed_file_that_an_ignore_list_names_goes_along() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("law/.gitignore", "*.pdf\n");
    anna.write("law/contract.pdf", "signed\n");
    anna.write("law/draft.pdf", "never committed, stays out\n");
    anna.write("law/note.txt", "x\n");
    anna.run(
        "git",
        &[
            "add",
            "-f",
            "law/contract.pdf",
            "law/note.txt",
            "law/.gitignore",
        ],
    );
    anna.run("git", &["commit", "-qm", "open"]);
    anna.run("cflk", &["lock", "law"]);
    assert_eq!(anna.run("git", &["ls-files", "law"]), "");
    let inside = anna.run("git", &["-C", "law", "ls-files"]);
    assert_eq!(inside, ".gitignore\ncontract.pdf\nnote.txt\n");
    let ben = w.person("ben");
    ben.run("cflk", &["open"]);
    assert_eq!(ben.read("law/contract.pdf"), "signed\n");
}

#[test]
fn nothing_is_saved_from_an_older_version_that_lies_open() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("law/a.txt", "one\n");
    anna.run("cflk", &["lock", "law"]);
    anna.write("law/a.txt", "two\n");
    anna.run("cflk", &["save"]);
    anna.run("git", &["-C", "law", "checkout", "-q", "HEAD~1"]);
    anna.write("law/a.txt", "from the old one\n");
    let before = anna.run("git", &["-C", "law", "rev-parse", "HEAD"]);
    assert!(anna
        .fails("cflk", &["save"])
        .contains("no branch lies open"));
    assert_eq!(anna.run("git", &["-C", "law", "rev-parse", "HEAD"]), before);
    assert_eq!(anna.read("law/a.txt"), "from the old one\n");
    // on a branch of its own it is saved, and arrives
    anna.run("git", &["-C", "law", "switch", "-q", "-c", "older"]);
    anna.run("cflk", &["save"]);
    let ben = w.person("ben");
    ben.run("cflk", &["open"]);
    assert_eq!(
        ben.run("git", &["-C", "law", "show", "origin/older:a.txt"]),
        "from the old one\n"
    );
}

#[test]
fn a_new_branch_without_a_commit_of_its_own_is_saved_too() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("law/a.txt", "one\n");
    anna.run("cflk", &["lock", "law"]);
    assert!(anna.run("cflk", &["save"]).contains("nothing new"));
    anna.run("git", &["-C", "law", "switch", "-q", "-c", "keep-this"]);
    anna.run("cflk", &["save"]);
    let ben = w.person("ben");
    ben.run("cflk", &["open"]);
    assert!(ben
        .run("git", &["-C", "law", "branch", "-r"])
        .contains("origin/keep-this"));
}

#[test]
fn many_folders_locked_in_the_same_moment_are_all_hidden() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    let names: Vec<String> = (0..8).map(|n| format!("f{n}")).collect();
    for n in &names {
        anna.write(&format!("{n}/secret.txt"), "x\n");
    }
    std::fs::write(anna.repo.join(".git/info/exclude"), b"# K\xe4se\n*.tmp\n").unwrap(); // not UTF-8, and not ours to change
    anna.run("git", &["add", "."]);
    anna.run("git", &["commit", "-qm", "open"]);
    std::thread::scope(|s| {
        for n in &names {
            let anna = &anna;
            s.spawn(move || anna.run("cflk", &["lock", n]));
        }
    });
    assert_eq!(
        anna.run("git", &["ls-files"])
            .lines()
            .filter(|l| l.contains("secret"))
            .count(),
        0
    );
    anna.run("git", &["add", "-A"]);
    assert_eq!(
        anna.run("git", &["ls-files"])
            .lines()
            .filter(|l| l.starts_with('f'))
            .count(),
        0
    );
    let list = std::fs::read(anna.repo.join(".git/info/exclude")).unwrap();
    assert!(list.starts_with(b"# K\xe4se\n*.tmp\n"));
}

#[test]
fn the_same_folder_locked_twice_in_the_same_moment_is_one() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    for n in 0..200 {
        anna.write(&format!("law/{n}.txt"), format!("{n}\n"));
    }
    let good = std::thread::scope(|s| {
        let all: Vec<_> = (0..4)
            .map(|_| {
                s.spawn(|| {
                    anna.command("cflk", &["lock", "law"])
                        .output()
                        .unwrap()
                        .status
                        .success()
                })
            })
            .collect();
        all.into_iter()
            .map(|t| t.join().unwrap())
            .filter(|g| *g)
            .count()
    });
    assert_eq!(good, 1);
    let there = w.git(&["-C", "forge.git", "for-each-ref", "refs/cflk"]);
    assert_eq!(there.lines().count(), 1, "{there}");
    the_next_one_has_it(&w, "ben", &anna.repo, "law");
}

#[test]
fn a_reference_the_next_reader_would_refuse_is_not_taken() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("law/a.txt", "one\n");
    anna.run("cflk", &["lock", "law"]);
    anna.run("git", &["-C", "law", "notes", "add", "-m", "a note"]);
    assert!(anna
        .fails(
            "git",
            &["-C", "law", "push", "origin", "refs/notes/commits"]
        )
        .contains("only branches and tags are kept"));
    the_next_one_has_it(&w, "ben", &anna.repo, "law");
}

/// Talks to the helper as git does, but without letting it look at the forge first: the moment between looking and pushing, held open.
fn push_as_seen_before(p: &world::Person, folder: &str, what: &str) -> String {
    let dir = p.repo.join(folder);
    let mut c = p.command("git-remote-cflk", &[]);
    c.current_dir(&dir)
        .args(["origin", &format!("cflk::{}", p.id(folder))]);
    let git = p.run("git", &["-C", folder, "rev-parse", "--absolute-git-dir"]);
    let mut c = c
        .env("GIT_DIR", git.trim())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    write!(c.stdin.take().unwrap(), "push {what}\n\n").unwrap();
    String::from_utf8(c.wait_with_output().unwrap().stdout).unwrap()
}

#[test]
fn a_branch_that_somebody_moved_on_is_neither_deleted_nor_overwritten() {
    let w = World::new();
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    anna.write("law/a.txt", "one\n");
    anna.run("cflk", &["lock", "law"]);
    anna.run("git", &["-C", "law", "switch", "-q", "-c", "draft"]);
    anna.run("cflk", &["save"]);
    ben.run("cflk", &["open"]);
    ben.run("git", &["-C", "law", "switch", "-q", "draft"]);
    for what in [":refs/heads/draft", "+refs/heads/main:refs/heads/draft"] {
        ben.write("law/a.txt", format!("ben, while anna does {what}\n"));
        ben.run("cflk", &["save"]);
        let said = push_as_seen_before(&anna, "law", what);
        assert!(
            said.contains("error refs/heads/draft changed by somebody else"),
            "{said}"
        );
        // she has seen it now, but the branch stands where ben left it
        assert_eq!(
            anna.run("git", &["-C", "law", "rev-parse", "origin/draft"]),
            ben.run("git", &["-C", "law", "rev-parse", "draft"])
        );
    }
    // meant for this state it is done
    assert!(push_as_seen_before(&anna, "law", ":refs/heads/draft").contains("ok refs/heads/draft"));
}

#[test]
fn opening_that_was_killed_goes_on_and_does_not_count_as_deleting() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    for n in 0..30 {
        anna.write(&format!("law/{n}/a.txt"), format!("{n}\n"));
    }
    anna.run("cflk", &["lock", "law"]);
    let ben = w.person("ben");
    ben.run("cflk", &["open"]);
    // as a kill leaves it: some files are there, some not, one lies beside its place, no pointer
    let git = ben.repo.join(".git/cflk").join(ben.id("law")).join("git");
    std::fs::remove_file(ben.repo.join("law/.git")).unwrap();
    for n in 10..30 {
        std::fs::remove_dir_all(ben.repo.join(format!("law/{n}"))).unwrap();
    }
    ben.write(
        &format!(
            "law/.cflk-new-{}/10/a.txt",
            git.parent().unwrap().file_name().unwrap().to_str().unwrap()
        ),
        "1",
    );
    ben.run(
        "git",
        &[
            "--git-dir",
            git.to_str().unwrap(),
            "config",
            "cflk.unfinished",
            "files",
        ],
    );

    assert!(ben
        .run("cflk", &["status"])
        .contains("not opened completely"));
    assert!(ben
        .fails("cflk", &["save"])
        .contains("`cflk open` goes on with it"));
    ben.run("cflk", &["open"]);
    assert_eq!(ben.run("git", &["-C", "law", "status", "--porcelain"]), "");
    assert!(
        files(&ben.repo.join("law")).len() == 31
            && !ben.run("cflk", &["status"]).contains("not opened")
    );
    assert_eq!(ben.run("git", &["status", "--porcelain"]), "");
}

#[test]
fn a_big_file_the_forge_lost_is_kept_here_and_sent_again() {
    if !world::lfs_is_here() {
        return;
    }
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("films/a.mkv", film(1));
    anna.write("films/b.mkv", film(2));
    anna.run("cflk", &["lock", "films"]);
    assert_eq!(locked_films(&w).len(), 2);
    std::fs::remove_file(&locked_films(&w)[0]).unwrap();
    // somebody new still gets everything else, and a note where the lost film was
    let ben = w.person("ben");
    let said = ben.run("cflk", &["open"]);
    assert!(
        said.contains("1 big file(s) of films could not be fetched"),
        "{said}"
    );
    let good = ["a", "b"]
        .iter()
        .filter(|n| {
            std::fs::read(ben.repo.join(format!("films/{n}.mkv")))
                .unwrap()
                .len()
                == 1_200_000
        })
        .count();
    assert_eq!(good, 1);
    assert_eq!(
        ben.run("git", &["-C", "films", "status", "--porcelain"]),
        ""
    );

    anna.run("cflk", &["tidy", "films"]);
    assert_eq!(locked_films(&w).len(), 2);
    the_next_one_has_it(&w, "carl", &anna.repo, "films");
    ben.run("cflk", &["open"]);
    ben.run("git", &["-C", "films", "lfs", "pull"]);
    assert!(std::fs::read(ben.repo.join("films/a.mkv")).unwrap() == film(1));
    assert!(std::fs::read(ben.repo.join("films/b.mkv")).unwrap() == film(2));
}

#[test]
fn an_upload_the_forge_cleared_away_before_it_was_named_is_sent_again() {
    if !world::lfs_is_here() {
        return;
    }
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("films/a.mkv", film(1));
    anna.write("films/b.mkv", film(2));
    w.refuse(true);
    anna.fails("cflk", &["lock", "films"]);
    w.refuse(false);
    assert_eq!(locked_films(&w).len(), 2);
    let stays = locked_films(&w)[1].clone();
    std::fs::remove_file(&locked_films(&w)[0]).unwrap();
    anna.run("cflk", &["lock", "films"]);
    assert_eq!(locked_films(&w).len(), 2);
    assert!(stays.exists());
    anna.run("cflk", &["tidy", "films"]);
    the_next_one_has_it(&w, "ben", &anna.repo, "films");
}

#[test]
fn both_changed_it_and_nobody_decided() {
    let w = World::new();
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    anna.write("a/pass.txt", "one\n");
    anna.write("law/scan.pdf", b"\0one");
    anna.run("cflk", &["lock", "a/pass.txt", "law"]);
    ben.run("cflk", &["open"]);
    for (p, text) in [(&anna, "anna"), (&ben, "ben")] {
        p.write("a/pass.txt", format!("{text}\n"));
        p.write("law/scan.pdf", format!("\0{text}"));
    }
    anna.run("cflk", &["save"]);
    // a single file, with the marks of both sides in it
    ben.fails("cflk", &["save", "a/pass.txt"]);
    assert!(ben.read("a/pass.txt").contains("<<<<<<<"));
    assert!(ben
        .fails("cflk", &["save", "a/pass.txt"])
        .contains("both sides changed pass.txt"));
    ben.write("a/pass.txt", "both\n");
    ben.run("cflk", &["git", "a/pass.txt", "add", "pass.txt"]);
    ben.run("cflk", &["save", "a/pass.txt"]);
    // a file git cannot write both into: it leaves ben's, which is nobody's decision
    ben.fails("cflk", &["save", "law"]);
    assert_eq!(ben.read("law/scan.pdf"), "\0ben");
    assert!(ben
        .fails("cflk", &["save", "law"])
        .contains("both sides changed scan.pdf"));
    ben.run(
        "git",
        &["-C", "law", "checkout", "-q", "--theirs", "scan.pdf"],
    );
    ben.run("cflk", &["git", "law", "add", "scan.pdf"]);
    ben.run("cflk", &["save", "law"]);
    anna.run("cflk", &["open"]);
    assert_eq!(
        (anna.read("a/pass.txt"), anna.read("law/scan.pdf")),
        ("both\n".into(), "\0anna".into())
    );
}

#[test]
fn marks_of_another_length_are_no_decision_either() {
    let w = World::new();
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    anna.write("law/.gitattributes", "*.txt conflict-marker-size=20\n");
    anna.write("law/a.txt", "one\n");
    anna.run("cflk", &["lock", "law"]);
    ben.run("cflk", &["open"]);
    for (p, text) in [(&anna, "anna\n"), (&ben, "ben\n")] {
        p.write("law/a.txt", text);
    }
    anna.run("cflk", &["save"]);
    ben.fails("cflk", &["save"]);
    assert!(ben
        .fails("cflk", &["save"])
        .contains("both sides changed a.txt"));
}

#[test]
fn a_big_file_cut_short_at_the_forge_counts_as_lost() {
    if !world::lfs_is_here() {
        return;
    }
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("films/a.mkv", film(1));
    anna.run("cflk", &["lock", "films"]);
    let at = &locked_films(&w)[0];
    let whole = std::fs::read(at).unwrap();
    std::fs::remove_file(at).unwrap();
    std::fs::write(at, &whole[..5000]).unwrap();
    anna.run("cflk", &["tidy", "films"]);
    the_next_one_has_it(&w, "ben", &anna.repo, "films");
}

#[test]
fn the_end_of_locking_that_was_killed_is_made_up_for() {
    for again in [&["open"][..], &["lock", "law"]] {
        let w = World::new();
        let anna = w.person("anna");
        anna.begin();
        anna.write("law/a.txt", "one\n");
        anna.run("cflk", &["lock", "law"]);
        // as a kill leaves it: at the forge, and nothing done around it
        let git = anna.repo.join(".git/cflk").join(anna.id("law")).join("git");
        std::fs::remove_file(anna.repo.join("law/.git")).unwrap();
        std::fs::write(anna.repo.join(".git/info/exclude"), "").unwrap();
        anna.run(
            "git",
            &[
                "--git-dir",
                git.to_str().unwrap(),
                "config",
                "cflk.locking",
                "true",
            ],
        );
        anna.write("law/b.txt", "written since\n");
        anna.run("git", &["add", "law"]);
        assert!(!anna.run("git", &["ls-files", "law"]).is_empty());

        anna.run("cflk", again);
        assert_eq!(anna.run("git", &["ls-files", "law"]), "");
        assert_eq!(
            anna.run("git", &["ls-files", "-o", "--exclude-standard"]),
            ""
        );
        anna.run("cflk", &["save"]);
        the_next_one_has_it(&w, "ben", &anna.repo, "law");
        assert!(anna
            .fails("cflk", &["lock", "law"])
            .contains("is locked already"));
    }
}

#[test]
fn an_opening_that_goes_on_later_takes_no_older_files_for_changes() {
    let w = World::new();
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    anna.write("law/a.txt", "one\n");
    anna.write("law/b.txt", "one\n");
    anna.run("cflk", &["lock", "law"]);
    ben.run("cflk", &["open"]);
    let git = ben.repo.join(".git/cflk").join(ben.id("law")).join("git");
    std::fs::remove_file(ben.repo.join("law/.git")).unwrap();
    std::fs::remove_file(ben.repo.join("law/b.txt")).unwrap();
    ben.run(
        "git",
        &[
            "--git-dir",
            git.to_str().unwrap(),
            "config",
            "cflk.unfinished",
            "files",
        ],
    );
    // meanwhile anna goes on, in the file ben already has and in the one he lacks
    anna.write("law/a.txt", "two\n");
    anna.write("law/b.txt", "two\n");
    anna.run("cflk", &["save"]);
    ben.run("cflk", &["open"]);
    assert_eq!(
        (ben.read("law/a.txt"), ben.read("law/b.txt")),
        ("two\n".into(), "two\n".into())
    );
    assert!(ben.run("cflk", &["save"]).contains("nothing new"));
}

/// A `git` that does something wrong once, at the first call that contains `at`.
fn bad_git(p: &world::Person, at: &str, wrong: &str) -> String {
    use std::os::unix::fs::PermissionsExt;
    let dir = p.home.join("bad");
    std::fs::create_dir_all(&dir).unwrap();
    let real = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|d| d.join("git"))
        .find(|g| g.exists())
        .unwrap();
    let (real, done) = (real.display(), dir.join("done"));
    let text = format!("#!/bin/sh\ncase \"$*\" in *'{at}'*) if [ ! -e '{0}' ]; then : > '{0}'; {wrong}; fi;; esac\nexec {real} \"$@\"\n", done.display());
    std::fs::write(dir.join("git"), text.replace("REAL", &real.to_string())).unwrap();
    std::fs::set_permissions(dir.join("git"), std::fs::Permissions::from_mode(0o755)).unwrap();
    dir.display().to_string()
}

fn with_bad_git(p: &world::Person, dir: &str, args: &[&str]) -> (bool, String) {
    let mut c = p.command("cflk", args);
    let path = c
        .get_envs()
        .find(|(k, _)| *k == "PATH")
        .and_then(|(_, v)| v)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    let o = c.env("PATH", format!("{dir}:{path}")).output().unwrap();
    assert!(
        Path::new(dir).join("done").exists(),
        "the bad moment never came"
    );
    (
        o.status.success(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}

#[test]
fn a_file_git_was_killed_over_is_not_taken_for_whole() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    for n in 0..20 {
        anna.write(&format!("law/{n}.txt"), format!("the whole text of {n}\n"));
    }
    anna.run("cflk", &["lock", "law"]);
    let ben = w.person("ben");
    let law = ben.repo.join("law");
    let bad = bad_git(&ben, "checkout-index", &format!("REAL \"$@\"; for f in '{}'/.cflk-new-*/1*.txt; do printf half > \"$f\"; done; exit 137", law.display()));
    let (good, said) = with_bad_git(&ben, &bad, &["open"]);
    assert!(good, "{said}");
    for n in 0..20 {
        assert_eq!(
            ben.read(&format!("law/{n}.txt")),
            format!("the whole text of {n}\n")
        );
    }
    assert!(ben.run("cflk", &["save"]).contains("nothing new"));
}

#[test]
fn a_file_somebody_puts_there_during_opening_stays() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("law/a.txt", "anna\n");
    anna.write("law/b.txt", "anna\n");
    anna.run("cflk", &["lock", "law"]);
    let ben = w.person("ben");
    let bad = bad_git(
        &ben,
        "checkout-index",
        &format!("echo ben > '{}/law/a.txt'", ben.repo.display()),
    );
    let (good, said) = with_bad_git(&ben, &bad, &["open"]);
    assert!(
        good && said.contains("1 file(s) that already lay in law differ"),
        "{said}"
    );
    assert_eq!(
        (ben.read("law/a.txt"), ben.read("law/b.txt")),
        ("ben\n".into(), "anna\n".into())
    );
}

#[test]
fn a_list_that_cannot_be_read_is_not_an_empty_one() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("law/a.txt", "one\n");
    anna.run("cflk", &["lock", "law"]);
    anna.write("law/a.txt", "two\n");
    let bad = bad_git(
        &anna,
        "ls-tree",
        "echo fatal: not a tree object >&2; exit 128",
    );
    let (good, _) = with_bad_git(&anna, &bad, &["save"]);
    if good {
        eprintln!("it got around it");
    } else {
        anna.run("cflk", &["save"]);
    }
    the_next_one_has_it(&w, "ben", &anna.repo, "law");
}

#[test]
fn what_was_seen_is_what_is_deleted_also_when_this_computer_learns_more_meanwhile() {
    use std::io::{BufRead, BufReader};
    let w = World::new();
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    anna.write("law/a.txt", "one\n");
    anna.run("cflk", &["lock", "law"]);
    anna.run("git", &["-C", "law", "switch", "-q", "-c", "draft"]);
    anna.run("cflk", &["save"]);
    ben.run("cflk", &["open"]);
    ben.run("git", &["-C", "law", "switch", "-q", "draft"]);

    let git = anna.run("git", &["-C", "law", "rev-parse", "--absolute-git-dir"]);
    let mut c = anna.command(
        "git-remote-cflk",
        &["origin", &format!("cflk::{}", anna.id("law"))],
    );
    let mut c = c
        .current_dir(anna.repo.join("law"))
        .env("GIT_DIR", git.trim())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let (mut ask, mut answers) = (
        c.stdin.take().unwrap(),
        BufReader::new(c.stdout.take().unwrap()).lines(),
    );
    writeln!(ask, "list for-push").unwrap();
    assert!(answers
        .by_ref()
        .map_while(|l| l.ok())
        .take_while(|l| !l.is_empty())
        .any(|l| l.ends_with("refs/heads/draft")));
    // now ben goes on, and another window of anna's fetches it
    ben.write("law/a.txt", "ben goes on\n");
    ben.run("cflk", &["save"]);
    anna.run("git", &["-C", "law", "fetch", "-q"]);
    write!(ask, "push :refs/heads/draft\n\n").unwrap();
    drop(ask);
    let said: Vec<String> = answers.map_while(|l| l.ok()).collect();
    c.wait().unwrap();
    assert!(
        said.iter()
            .any(|l| l.contains("error refs/heads/draft changed by somebody else")),
        "{said:?}"
    );
    assert_eq!(
        ben.run("git", &["-C", "law", "ls-remote", "origin", "draft"])
            .lines()
            .count(),
        1
    );
}

#[test]
fn branches_git_cannot_hold_side_by_side_are_refused_before_they_block_everybody() {
    let w = World::new();
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    anna.write("law/a.txt", "one\n");
    anna.run("cflk", &["lock", "law"]);
    ben.run("cflk", &["open"]);
    anna.run("git", &["-C", "law", "switch", "-q", "-c", "draft"]);
    anna.run("cflk", &["save"]);
    ben.run("git", &["-C", "law", "switch", "-q", "-c", "draft/a"]);
    ben.write("law/a.txt", "ben\n");
    assert!(ben
        .fails("cflk", &["save"])
        .contains("stands above or below it"));
    ben.run("cflk", &["open"]);
    anna.run("git", &["-C", "law", "switch", "-q", "main"]);
    anna.run("git", &["-C", "law", "push", "-q", "origin", ":draft"]);
    ben.run("cflk", &["save"]);
    anna.run("cflk", &["open"]);
    assert!(anna
        .run("git", &["-C", "law", "branch", "-r"])
        .contains("origin/draft/a"));
}

#[test]
fn a_single_file_that_grows_big_arrives_as_itself() {
    if !world::lfs_is_here() {
        return;
    }
    let w = World::new();
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    anna.write("a/box.bin", b"\0small");
    anna.run("cflk", &["lock", "a/box.bin"]);
    ben.run("cflk", &["open"]);
    anna.write("a/box.bin", film(3));
    anna.run("cflk", &["save"]);
    ben.run("cflk", &["open"]);
    assert!(std::fs::read(ben.repo.join("a/box.bin")).unwrap() == film(3));
    assert!(ben.run("cflk", &["save"]).contains("nothing new"));
}

#[test]
fn a_damaged_settings_file_is_not_an_empty_folder() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("a/list.txt", "one\n");
    anna.run("cflk", &["lock", "a/list.txt"]);
    let git = anna
        .repo
        .join(".git/cflk")
        .join(anna.id("a/list.txt"))
        .join("git");
    anna.write("a/list.txt", "never sent\n");
    anna.run("cflk", &["git", "a/list.txt", "commit", "-qam", "not sent"]);
    let mine = anna.run("cflk", &["git", "a/list.txt", "rev-parse", "HEAD"]);
    let good = std::fs::read(git.join("config")).unwrap();
    for bad in [&b"[core\n\tbare"[..], b"", b"[core]\n\tbare = false\n"] {
        std::fs::write(git.join("config"), bad).unwrap();
        anna.fails("cflk", &["open"]);
        assert_eq!(anna.read("a/list.txt"), "never sent\n");
        assert!(git.join("objects").exists());
    }
    std::fs::remove_file(git.join("config")).unwrap();
    anna.fails("cflk", &["open"]);
    std::fs::write(git.join("config"), good).unwrap();
    assert_eq!(
        anna.run("cflk", &["git", "a/list.txt", "rev-parse", "HEAD"]),
        mine
    );
    anna.run("cflk", &["save"]);
    let ben = w.person("ben");
    ben.run("cflk", &["open"]);
    assert_eq!(ben.read("a/list.txt"), "never sent\n");
}

#[test]
fn the_neighbours_of_a_single_file_stay_whatever_was_noted_for_them() {
    let w = World::new();
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    anna.write("a/list.txt", "one\n");
    anna.run("cflk", &["lock", "a/list.txt"]);
    ben.run("cflk", &["open"]);
    ben.write("a/own.txt", "ben's\n");
    ben.run("cflk", &["git", "a/list.txt", "add", "-f", "own.txt"]);
    anna.write("a/list.txt", "two\n");
    anna.run("cflk", &["save"]);
    let _ = ben.command("cflk", &["open"]).output().unwrap();
    assert_eq!(ben.read("a/own.txt"), "ben's\n");
    assert!(["one\n", "two\n"].contains(&ben.read("a/list.txt").as_str()));
}

#[test]
fn what_was_noted_for_the_next_commit_comes_back_with_the_folder() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("law/a.txt", "one\n");
    anna.run("cflk", &["lock", "law"]);
    anna.write("law/a.txt", "noted, in no commit yet\n");
    anna.write("law/new.txt", "new\n");
    anna.run("git", &["-C", "law", "add", "."]);
    std::fs::remove_dir_all(anna.repo.join("law")).unwrap();
    anna.run("cflk", &["open"]);
    assert_eq!(
        (anna.read("law/a.txt"), anna.read("law/new.txt")),
        ("noted, in no commit yet\n".into(), "new\n".into())
    );
    anna.run("cflk", &["save"]);
    the_next_one_has_it(&w, "ben", &anna.repo, "law");
}

#[test]
fn a_folder_that_vanished_in_the_middle_of_joining_comes_back() {
    let w = World::new();
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    anna.write("law/a.txt", "one\n");
    anna.write("law/b.txt", "b\n");
    anna.run("cflk", &["lock", "law"]);
    ben.run("cflk", &["open"]);
    anna.write("law/a.txt", "anna\n");
    anna.run("cflk", &["save"]);
    ben.write("law/a.txt", "ben\n");
    ben.fails("cflk", &["save"]);
    std::fs::remove_dir_all(ben.repo.join("law")).unwrap();
    ben.run("cflk", &["open"]);
    let both = ben.read("law/a.txt");
    assert!(
        both.contains("anna") && both.contains("ben") && ben.has("law/b.txt"),
        "{both}"
    );
    assert!(ben
        .fails("cflk", &["save"])
        .contains("both sides changed a.txt"));
    // decided for what was here before: that is a decision, and it is over
    ben.write("law/a.txt", "ben\n");
    ben.run("cflk", &["git", "law", "add", "a.txt"]);
    ben.run("cflk", &["save"]);
    anna.run("cflk", &["open"]);
    assert_eq!(anna.read("law/a.txt"), "ben\n");
}

#[test]
fn a_big_file_damaged_at_the_forge_counts_as_lost() {
    if !world::lfs_is_here() {
        return;
    }
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("films/a.mkv", film(1));
    anna.run("cflk", &["lock", "films"]);
    let at = &locked_films(&w)[0];
    let mut bytes = std::fs::read(at).unwrap();
    bytes[700_000] ^= 1;
    std::fs::remove_file(at).unwrap();
    std::fs::write(at, bytes).unwrap();
    anna.run("cflk", &["tidy", "films"]);
    the_next_one_has_it(&w, "ben", &anna.repo, "films");
}

#[test]
fn a_part_that_git_took_away_is_not_taken_for_deleted() {
    let w = World::new();
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    anna.write("law/a.txt", "one\n");
    anna.run("git", &["add", "law"]);
    anna.run("git", &["commit", "-qm", "open"]);
    anna.run("cflk", &["lock", "law"]);
    anna.run("git", &["commit", "-qm", "law is locked"]);
    anna.write("law/b.txt", "came later\n");
    anna.run("cflk", &["save"]);
    anna.run("git", &["checkout", "-q", "HEAD~1"]);
    anna.run("git", &["checkout", "-q", "-"]);
    assert!(!anna.has("law/a.txt") && anna.has("law/b.txt"));
    let said = anna.fails("cflk", &["save"]);
    assert!(said.contains("a.txt is missing here"), "{said}");
    anna.run("cflk", &["open"]);
    assert_eq!(anna.read("law/a.txt"), "one\n");
    // one that never lay open there goes without a question, the other one with a word
    std::fs::remove_file(anna.repo.join("law/b.txt")).unwrap();
    anna.run("cflk", &["save"]);
    std::fs::remove_file(anna.repo.join("law/a.txt")).unwrap();
    anna.run("cflk", &["git", "law", "rm", "-q", "--cached", "a.txt"]);
    anna.write("law/c.txt", "c\n");
    anna.run("cflk", &["save"]);
    ben.run("cflk", &["open"]);
    assert!(!ben.has("law/a.txt") && !ben.has("law/b.txt") && ben.has("law/c.txt"));
}

#[test]
fn a_git_that_dies_while_the_files_are_laid_out_leaves_the_folder_unfinished() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("law/a.txt", "one\n");
    anna.write("law/b.txt", "two\n");
    anna.run("cflk", &["lock", "law"]);
    let ben = w.person("ben");
    ben.run("cflk", &["open"]);
    let git = ben.repo.join(".git/cflk").join(ben.id("law")).join("git");
    std::fs::remove_file(ben.repo.join("law/.git")).unwrap();
    std::fs::remove_file(ben.repo.join("law/b.txt")).unwrap();
    ben.run(
        "git",
        &[
            "--git-dir",
            git.to_str().unwrap(),
            "config",
            "cflk.unfinished",
            "files",
        ],
    );
    for (n, at) in [
        "--verify HEAD",
        "ls-files -z",
        "ls-files -s",
        "--batch-check",
    ]
    .iter()
    .enumerate()
    {
        let bad = bad_git(&ben, at, "kill -9 $$");
        let (good, _) = with_bad_git(&ben, &bad, &["open"]);
        std::fs::remove_dir_all(&bad).unwrap();
        if good {
            assert_eq!(ben.read("law/b.txt"), "two\n", "{n}");
        } else {
            assert!(
                ben.fails("cflk", &["save"])
                    .contains("not opened completely"),
                "{at}"
            );
        }
    }
    ben.run("cflk", &["open"]);
    assert_eq!(ben.read("law/b.txt"), "two\n");
    assert!(ben.run("cflk", &["save"]).contains("nothing new"));
}

#[test]
fn a_single_file_can_go_when_that_is_said() {
    let w = World::new();
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    anna.write("a/list.txt", "one\n");
    anna.run("cflk", &["lock", "a/list.txt"]);
    ben.run("cflk", &["open"]);
    std::fs::remove_file(anna.repo.join("a/list.txt")).unwrap();
    assert!(anna
        .fails("cflk", &["save"])
        .contains("`cflk git a/list.txt rm -r -q --cached .`"));
    anna.run(
        "cflk",
        &["git", "a/list.txt", "rm", "-r", "-q", "--cached", "."],
    );
    anna.run("cflk", &["save"]);
    ben.run("cflk", &["open"]);
    assert!(!ben.has("a/list.txt"));
}

#[test]
fn a_git_that_dies_over_a_question_is_no_answer() {
    let w = World::new();
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    anna.write("law/a.txt", "one\n");
    anna.write("law/b.txt", "two\n");
    anna.run("cflk", &["lock", "law"]);
    ben.run("cflk", &["open"]);
    let git = ben.repo.join(".git/cflk").join(ben.id("law")).join("git");
    ben.write("law/a.txt", "noted\n");
    ben.run("git", &["-C", "law", "add", "a.txt"]);
    anna.write("law/c.txt", "newer\n");
    anna.run("cflk", &["save"]);
    ben.run(
        "git",
        &[
            "--git-dir",
            git.to_str().unwrap(),
            "config",
            "cflk.unfinished",
            "files",
        ],
    );
    for at in [
        "--get cflk.unfinished",
        "--get cflk.turn",
        "--get cflk.file",
        "--get cflk.locking",
        "--get cflk.place",
        "cat-file -e",
    ] {
        let bad = bad_git(&ben, at, "kill -9 $$");
        let o = {
            let mut c = ben.command("cflk", &["open"]);
            let path = c
                .get_envs()
                .find(|(k, _)| *k == "PATH")
                .and_then(|(_, v)| v)
                .unwrap()
                .to_str()
                .unwrap()
                .to_string();
            c.env("PATH", format!("{bad}:{path}")).output().unwrap()
        };
        let met = Path::new(&bad).join("done").exists();
        std::fs::remove_dir_all(&bad).unwrap();
        assert!(
            !met || !o.status.success(),
            "{at}: went on without an answer"
        );
        assert_eq!(ben.read("law/a.txt"), "noted\n", "{at}");
        assert!(
            ben.run("git", &["-C", "law", "diff", "--cached", "--name-only"])
                .contains("a.txt"),
            "{at}"
        );
    }
    ben.run("cflk", &["open"]);
    ben.run("cflk", &["save"]);
    the_next_one_has_it(&w, "carl", &ben.repo, "law");
}

#[test]
fn a_single_file_that_grew_is_exchanged_and_nothing_lies_about() {
    if !world::lfs_is_here() {
        return;
    }
    let w = World::new();
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    anna.write("a/film.mkv", "small\n");
    anna.run("cflk", &["lock", "a/film.mkv"]);
    ben.run("cflk", &["open"]);
    ben.write("a/own.txt", "ben's\n");
    anna.write("a/film.mkv", film(3));
    anna.run("cflk", &["save"]);
    ben.run("cflk", &["open"]);
    assert!(std::fs::read(ben.repo.join("a/film.mkv")).unwrap() == film(3));
    assert_eq!(ben.read("a/own.txt"), "ben's\n");
    let left: Vec<_> = std::fs::read_dir(ben.repo.join("a"))
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .filter(|n| n.to_string_lossy().contains("cflk-new"))
        .collect();
    assert!(left.is_empty(), "{left:?}");
    assert!(ben.run("cflk", &["save"]).contains("nothing new"));
}

#[test]
fn an_opening_that_was_killed_at_its_very_start_is_begun_again() {
    let w = World::new();
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    anna.write("law/a.txt", "one\n");
    anna.run("cflk", &["lock", "law"]);
    let at = ben.repo.join(".git/cflk").join(anna.id("law"));
    for half in [&["git"][..], &["git/objects"], &["git/objects", "git/refs"]] {
        for d in half {
            std::fs::create_dir_all(at.join(d)).unwrap();
        }
        ben.run("cflk", &["open"]);
        assert_eq!(ben.read("law/a.txt"), "one\n");
        ben.run("cflk", &["open"]);
        std::fs::remove_dir_all(ben.repo.join("law")).unwrap();
        std::fs::remove_dir_all(&at).unwrap();
    }
}

#[test]
fn a_part_taken_away_with_a_history_that_was_rewritten_is_not_taken_for_deleted() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("law/a.txt", "one\n");
    anna.run("git", &["add", "law"]);
    anna.run("git", &["commit", "-qm", "open"]);
    let old = anna.run("git", &["rev-parse", "HEAD"]);
    anna.run("cflk", &["lock", "law"]);
    anna.run("git", &["reset", "-q", "--soft", "HEAD~1"]);
    anna.run(
        "git",
        &["commit", "--allow-empty", "-qm", "law was never open"],
    );
    anna.write("law/b.txt", "came later\n");
    anna.run("cflk", &["save"]);
    anna.run("git", &["checkout", "-q", old.trim()]);
    anna.run("git", &["checkout", "-q", "-"]);
    if !anna.has("law/a.txt") {
        assert!(anna
            .fails("cflk", &["save"])
            .contains("a.txt is missing here"));
        anna.run("cflk", &["open"]);
    }
    assert_eq!(anna.read("law/a.txt"), "one\n");
}

#[test]
fn a_single_file_that_is_not_there_is_not_locked() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    assert!(anna.fails("cflk", &["lock", "a/list.txt"]).contains("/a"));
    anna.write("a/other.txt", "x\n");
    let said = anna.fails("cflk", &["lock", "a/list.txt"]);
    assert!(said.contains("a/list.txt"), "{said}");
    assert!(w
        .git(&["-C", "forge.git", "for-each-ref", "refs/cflk"])
        .is_empty());
}

#[test]
fn a_leftover_lock_of_git_does_not_bring_the_old_single_file_back() {
    if !world::lfs_is_here() {
        return;
    }
    let w = World::new();
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    anna.write("a/film.mkv", "small\n");
    anna.run("cflk", &["lock", "a/film.mkv"]);
    ben.run("cflk", &["open"]);
    anna.write("a/film.mkv", film(5));
    anna.run("cflk", &["save"]);
    let at = ben
        .repo
        .join(".git/cflk")
        .join(ben.id("a/film.mkv"))
        .join("git/index.lock");
    std::fs::write(&at, "").unwrap();
    ben.fails("cflk", &["open"]);
    std::fs::remove_file(&at).unwrap();
    ben.run("cflk", &["open"]);
    ben.run("cflk", &["save"]);
    assert!(std::fs::read(ben.repo.join("a/film.mkv")).unwrap() == film(5));
    anna.run("cflk", &["open"]);
    assert!(std::fs::read(anna.repo.join("a/film.mkv")).unwrap() == film(5));
}

#[test]
fn a_single_file_saved_while_it_is_exchanged_stays() {
    if !world::lfs_is_here() {
        return;
    }
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("a/film.mkv", "small\n");
    anna.run("cflk", &["lock", "a/film.mkv"]);
    // an editor saves after the comparison and before the file is moved aside; or while the old one is looked at there
    let moments = [
        ("ben", "rev-parse --verify HEAD:film.mkv"),
        ("carl", "film.mkv.old"),
    ];
    let people = moments.map(|(n, at)| (w.person(n), at));
    for (p, _) in &people {
        p.run("cflk", &["open"]);
    }
    anna.write("a/film.mkv", film(6));
    anna.run("cflk", &["save"]);
    for (p, at) in &people {
        let mine = p.repo.join("a/film.mkv");
        let bad = bad_git(p, at, &format!("echo mine > '{}'", mine.display()));
        with_bad_git(p, &bad, &["open"]);
        assert_eq!(p.read("a/film.mkv"), "mine\n", "{at}");
        let said = p.fails("cflk", &["save"]);
        assert!(
            said.contains("changed the same lines in a/film.mkv"),
            "{at}: {said}"
        );
    }
}
