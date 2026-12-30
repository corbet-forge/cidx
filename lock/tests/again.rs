//! What went wrong once with 0.1.0, and may not come back: things that were lost, counted as saved, or could not be repaired.

mod world;
use serde_json::json;
use std::{fs, os::unix::fs::PermissionsExt, path::PathBuf};
use world::{bad_git, files, lfs_is_here, with_bad_git, Person, World};

fn film(seed: u32) -> Vec<u8> {
    let mut x = seed;
    (0..3 << 20)
        .map(|_| {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (x >> 24) as u8
        })
        .collect()
}

fn same(p: &Person, name: &str, content: &[u8]) -> bool {
    fs::read(p.repo.join(name)).is_ok_and(|f| f == content)
}

/// The copy that git-lfs keeps of the one big file a folder has here.
fn second_copy(p: &Person) -> PathBuf {
    let all = files(&p.repo.join(".git/cflk")).into_iter();
    let mut all = all.filter(|f| f.to_string_lossy().contains("/git/lfs/objects/"));
    all.next().unwrap()
}

fn spoil(f: &PathBuf) {
    fs::set_permissions(f, fs::Permissions::from_mode(0o644)).unwrap();
    let mut all = fs::read(f).unwrap();
    all.truncate(1 << 20); // cut short, as after a power cut
    fs::write(f, all).unwrap();
}

/// Committed in the folder, and never sent.
fn committed(p: &Person) {
    p.write("films/a.txt", "x");
    p.run("cflk", &["lock", "films"]);
    p.write(
        "films/.gitattributes",
        "*.mkv filter=lfs diff=lfs merge=lfs -text\n",
    );
    p.write("films/a.mkv", film(1));
    p.run("git", &["-C", "films", "add", "-A"]);
    p.run("git", &["-C", "films", "commit", "-qm", "on the train"]);
}

#[test]
fn a_damaged_copy_is_not_sent_in_place_of_the_file() {
    if !lfs_is_here() {
        return;
    }
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    committed(&anna);
    spoil(&second_copy(&anna));
    // the file itself still lies in the folder: that is taken
    anna.run("cflk", &["save"]);
    let ben = w.person("ben");
    ben.run("cflk", &["open"]);
    assert!(same(&ben, "films/a.mkv", &film(1)));
}

#[test]
fn when_every_copy_is_damaged_nothing_is_sent_and_nothing_deleted() {
    if !lfs_is_here() {
        return;
    }
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    committed(&anna);
    let copy = second_copy(&anna);
    spoil(&copy);
    anna.write("films/a.mkv", film(2)); // changed since
    let said = anna.fails("cflk", &["save"]);
    assert!(said.contains("is damaged on this computer"), "{said}");
    assert!(copy.exists() && same(&anna, "films/a.mkv", &film(2)));
    assert!(!anna.run("cflk", &["status"]).contains("saved\n"));
}

#[test]
fn a_big_file_that_did_not_arrive_is_told_and_fetched_later() {
    if !lfs_is_here() {
        return;
    }
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("films/a.mkv", film(3));
    anna.write("films/run.bin", film(4));
    let runs = fs::Permissions::from_mode(0o755);
    fs::set_permissions(anna.repo.join("films/run.bin"), runs).unwrap();
    anna.run("cflk", &["lock", "films"]);
    let (lfs, away) = (w.forge().join("lfs"), w.dir.path().join("away"));
    fs::rename(&lfs, &away).unwrap(); // the line breaks
    let ben = w.person("ben");
    assert!(ben
        .run("cflk", &["open"])
        .contains("2 big file(s) of films could not be fetched"));
    let said = ben.run("cflk", &["status"]);
    assert!(said.contains("big files are missing here"), "{said}");
    // it does not count as changed, and other work goes on
    ben.write("films/note.txt", "ben's");
    ben.run("cflk", &["save"]);
    let _ = fs::remove_dir_all(&lfs);
    fs::rename(&away, &lfs).unwrap(); // the line is back
    ben.run("cflk", &["open"]);
    assert!(same(&ben, "films/a.mkv", &film(3)) && same(&ben, "films/run.bin", &film(4)));
    let mode = |p: &Person, f: &str| {
        let m = fs::metadata(p.repo.join(f)).unwrap();
        m.permissions().mode() & 0o777
    };
    assert_eq!(mode(&ben, "films/run.bin") & 0o111, 0o111 & !0o022);
    assert_eq!(mode(&ben, "films/a.mkv") & 0o111, 0);
    let git = |args: &[&str]| ben.run("git", &[&["-C", "films"], args].concat());
    assert_eq!(git(&["status", "--porcelain"]), "");
    assert_eq!(git(&["diff", "--name-only"]), "");
    assert!(ben.run("cflk", &["status"]).contains("saved"));
    // and it does not lie here twice
    let twice = files(&ben.repo.join(".git/cflk")).into_iter();
    assert_eq!(
        twice
            .filter(|f| f.metadata().unwrap().len() > 1 << 20)
            .count(),
        0
    );
}

#[test]
fn a_single_file_taken_out_and_made_again_is_saved() {
    let w = World::new();
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    anna.write("own/pay.txt", "old");
    anna.run("cflk", &["lock", "own/pay.txt"]);
    ben.run("cflk", &["open"]);
    fs::remove_file(anna.repo.join("own/pay.txt")).unwrap();
    anna.run(
        "cflk",
        &["git", "own/pay.txt", "rm", "-q", "--cached", "pay.txt"],
    );
    anna.run("cflk", &["save"]);
    ben.run("cflk", &["open"]);
    assert!(!ben.has("own/pay.txt"));
    anna.write("own/pay.txt", "a new one");
    assert!(anna
        .run("cflk", &["status"])
        .contains("1 change(s) not saved yet"));
    assert!(anna.run("cflk", &["save"]).contains("own/pay.txt: saved"));
    ben.run("cflk", &["open"]);
    assert_eq!(ben.read("own/pay.txt"), "a new one");
}

fn locked_there(w: &World) -> usize {
    let all = w.git(&["-C", "forge.git", "for-each-ref", "refs/heads/cflk"]);
    all.lines().count()
}

#[test]
fn what_the_forge_has_lost_is_put_back() {
    let w = World::new();
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    anna.write("law/a.txt", "one\n");
    anna.write("own/pay.txt", "4711\n");
    if lfs_is_here() {
        anna.write("law/a.mkv", film(5));
    }
    anna.run("cflk", &["lock", "law", "own/pay.txt"]);
    anna.write("law/a.txt", "two\n");
    anna.run("cflk", &["save"]);
    ben.run("cflk", &["open"]);
    // a clone knows them as branches of the forge, like every other one
    let carl = w.person("carl");
    let ids = [anna.id("law"), anna.id("own/pay.txt")];
    // somebody deletes them, with everything that belongs to them
    let gone = |all: bool| {
        for id in &ids {
            let r = format!("refs/heads/cflk/{id}");
            w.git(&["-C", "forge.git", "update-ref", "-d", &r]);
        }
        if all {
            let _ = fs::remove_dir_all(w.forge().join("lfs"));
        }
        assert_eq!(locked_there(&w), 0);
    };
    gone(false);
    // from any clone, with git alone, and without any right
    for id in &ids {
        let r = format!("refs/remotes/origin/cflk/{id}:refs/heads/cflk/{id}");
        carl.run("git", &["push", "-q", "origin", &r]);
    }
    carl.run("cflk", &["open"]);
    assert_eq!(
        (carl.read("law/a.txt"), carl.read("own/pay.txt")),
        ("two\n".into(), "4711\n".into())
    );

    // from a computer where they lie open; what was not saved yet stays that
    ben.write("law/new.txt", "ben's\n");
    gone(true);
    for p in [&ben, &anna] {
        let said = p.fails("cflk", &["open"]);
        assert!(
            said.contains("no longer has the locked blocks of law. `cflk lock law`"),
            "{said}"
        );
    }
    ben.run("cflk", &["lock", "law", "own/pay.txt"]);
    assert_eq!(locked_there(&w), 2);
    assert!(ben
        .run("cflk", &["status"])
        .contains("1 change(s) not saved yet"));
    ben.run("cflk", &["save"]);
    assert!(ben
        .fails("cflk", &["lock", "law"])
        .contains("law is locked already"));
    let dora = w.person("dora");
    for p in [&anna, &dora] {
        p.run("cflk", &["open"]);
        assert_eq!(p.read("law/new.txt"), "ben's\n", "{}", p.name);
        assert_eq!(p.read("own/pay.txt"), "4711\n", "{}", p.name);
        assert!(
            !lfs_is_here() || same(p, "law/a.mkv", &film(5)),
            "{}",
            p.name
        );
    }
    anna.write("law/a.txt", "three\n");
    anna.run("cflk", &["save"]);
    dora.run("cflk", &["open"]);
    assert_eq!(dora.read("law/a.txt"), "three\n");
}

#[test]
fn a_forge_set_back_to_a_backup_is_joined_with_what_is_here() {
    let w = World::new();
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    anna.write("law/a.txt", "one\n");
    anna.run("cflk", &["lock", "law"]);
    let r = format!("refs/heads/cflk/{}", anna.id("law"));
    let old = w.git(&["-C", "forge.git", "rev-parse", &r]);
    ben.run("cflk", &["open"]);
    anna.write("law/b.txt", "after the backup\n");
    anna.run("cflk", &["save"]);
    w.git(&["-C", "forge.git", "update-ref", &r, old.trim()]);
    // ben saw only the old state, and goes on from there
    ben.write("law/c.txt", "ben's\n");
    ben.run("cflk", &["save"]);
    for what in [&["open"][..], &["save"]] {
        anna.write("law/d.txt", "anna's\n");
        let said = anna.fails("cflk", what);
        assert!(
            said.contains("another state of law") && said.contains("`cflk lock law` joins both"),
            "{said}"
        );
    }
    anna.run("cflk", &["lock", "law"]);
    anna.run("cflk", &["save"]);
    let carl = w.person("carl");
    for p in [&anna, &ben, &carl] {
        p.run("cflk", &["open"]);
        for (f, t) in [
            ("a", "one"),
            ("b", "after the backup"),
            ("c", "ben's"),
            ("d", "anna's"),
        ] {
            assert_eq!(
                p.read(&format!("law/{f}.txt")),
                format!("{t}\n"),
                "{}",
                p.name
            );
        }
    }
}

#[test]
fn a_state_with_the_same_number_and_other_content_is_refused() {
    let w = World::new();
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    anna.write("law/a.txt", "one\n");
    anna.run("cflk", &["lock", "law"]);
    ben.run("cflk", &["open"]);
    let r = format!("refs/heads/cflk/{}", anna.id("law"));
    let before = w.git(&["-C", "forge.git", "rev-parse", &r]);
    anna.write("law/a.txt", "for the one\n");
    anna.run("cflk", &["save"]);
    let first = w.git(&["-C", "forge.git", "rev-parse", &r]);
    // the forge shows different people different things
    w.git(&["-C", "forge.git", "update-ref", &r, before.trim()]);
    ben.write("law/a.txt", "for the other\n");
    ben.run("cflk", &["save"]);
    w.git(&["-C", "forge.git", "update-ref", &r, first.trim()]);
    let said = ben.fails("cflk", &["open"]);
    assert!(said.contains("another state of law"), "{said}");
    assert_eq!(ben.read("law/a.txt"), "for the other\n");
}

#[test]
fn an_interrupted_locking_and_an_old_version_around_it_delete_nothing() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("law/a.txt", "one\n");
    anna.run("git", &["add", "-A"]);
    anna.run("git", &["commit", "-qm", "law, open"]);
    anna.write("law/b.txt", "two\n");
    anna.run("cflk", &["lock", "law"]);
    // killed after the push, before the repository around it left the folder alone
    anna.remembers("law", "locking", json!(true));
    fs::remove_file(anna.repo.join("law/.git")).unwrap();
    anna.run("git", &["reset", "-q"]); // its list has them again
    let main = anna.run("git", &["branch", "--show-current"]);
    anna.run("git", &["checkout", "-qf", "HEAD~1"]);
    assert!(!anna.has("law/a.txt"), "git took it away");
    anna.fails("cflk", &["save"]);
    anna.run("cflk", &["lock", "law"]);
    assert_eq!(
        (anna.read("law/a.txt"), anna.read("law/b.txt")),
        ("one\n".into(), "two\n".into())
    );
    // the version from before the locking has it open again: that is looked at first, and not taken for a change
    anna.run("git", &["checkout", "-qf", main.trim()]);
    let said = anna.fails("cflk", &["save"]);
    assert!(said.contains("holds law open again"), "{said}");
    anna.run("git", &["rm", "-r", "-q", "--cached", "law"]);
    anna.run("cflk", &["save"]);
    let ben = w.person("ben");
    ben.run("cflk", &["open"]);
    assert_eq!(
        (ben.read("law/a.txt"), ben.read("law/b.txt")),
        ("one\n".into(), "two\n".into())
    );
}

#[test]
fn without_an_emergency_key_of_its_own_a_computer_only_reads() {
    let w = World::new();
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    anna.write("law/a.txt", "one\n");
    anna.run("cflk", &["lock", "law"]);
    ben.run("git", &["config", "--global", "--unset", "cflk.emergency"]);
    ben.run("cflk", &["open"]);
    assert_eq!(ben.read("law/a.txt"), "one\n");
    ben.write("law/a.txt", "ben's\n");
    let r = format!("refs/heads/cflk/{}", ben.id("law"));
    let before = w.git(&["-C", "forge.git", "rev-parse", &r]);
    let said = ben.fails("cflk", &["save"]);
    assert!(
        said.contains("no emergency key is set on this computer")
            && said.contains("--add cflk.emergency age1pq"),
        "{said}"
    );
    assert_eq!(w.git(&["-C", "forge.git", "rev-parse", &r]), before);
    // as it says there
    let line = said
        .lines()
        .find(|l| l.contains("git config --global"))
        .unwrap();
    let key = line.split_whitespace().last().unwrap();
    ben.run(
        "git",
        &["config", "--global", "--add", "cflk.emergency", key],
    );
    ben.run("cflk", &["save"]);
    anna.run("cflk", &["open"]);
    assert_eq!(anna.read("law/a.txt"), "ben's\n");
}

#[test]
fn a_mirror_and_an_ordinary_clone_carry_the_locked_folders() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("law/a.txt", "one\n");
    anna.run("cflk", &["lock", "law"]);
    // a copy by `git clone --mirror`, and a push with everything into an empty forge
    w.git(&["clone", "-q", "--mirror", "forge.git", "copy.git"]);
    w.git(&["init", "-q", "--bare", "--initial-branch=main", "other.git"]);
    w.git(&["-C", "copy.git", "push", "-q", "--mirror", "../other.git"]);
    fs::remove_dir_all(w.forge()).unwrap();
    fs::rename(w.dir.path().join("other.git"), w.forge()).unwrap();
    let ben = w.person("ben");
    ben.run("cflk", &["open"]);
    assert_eq!(ben.read("law/a.txt"), "one\n");
}

#[test]
fn an_address_without_tls_is_refused() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("law/a.txt", "one\n");
    for bad in [
        "http://keys.example.invalid",
        "http://127.0.0.1.example.invalid:8200",
        "ftp://localhost",
        "keys",
    ] {
        anna.run("git", &["config", "--global", "cflk.server", bad]);
        let said = anna.fails("cflk", &["lock", "law"]);
        assert!(said.contains("https://"), "{bad}: {said}");
    }
    assert!(anna.run("cflk", &["status"]).is_empty());
}

/// An archive is on its way for hours, and a token does not hold that long.
#[test]
fn a_token_that_runs_out_on_the_way_is_replaced() {
    if !lfs_is_here() {
        return;
    }
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    let how = "echo >> ~/asked; echo anna@$(date +%s%3N)";
    anna.run("git", &["config", "--global", "cflk.tokenCommand", how]);
    w.keys.lock().unwrap().holds = Some(2000);
    anna.write("films/a.mkv", film(1));
    // once the film is there its note is locked and the head, and both need the key server
    let dir = bad_git(&anna, "lfs push", "REAL \"$@\"; sleep 3; exit 0");
    let (done, said) = with_bad_git(&anna, &dir, &["lock", "films"]);
    assert!(done, "{said}");
    let asked = fs::read(anna.home.join("asked")).unwrap().len();
    assert!(asked > 1, "a token was asked for only once");
    let ben = w.person("ben");
    ben.run("cflk", &["open"]);
    assert!(same(&ben, "films/a.mkv", &film(1)));
}

/// Git can hold branches in another way (`reftable`), and will do so by itself one day. A git that dies leaves other locks then, and nobody clears those away.
#[test]
fn our_own_repositories_hold_branches_as_files() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    let other = ["config", "--global", "init.defaultRefFormat", "reftable"];
    anna.run("git", &other);
    anna.write("law/a.txt", "one\n");
    anna.run("cflk", &["lock", "law"]);
    for at in ["law/.git", ".git/cflk/store"] {
        let kind = ["--git-dir", at, "rev-parse", "--show-ref-format"];
        assert_eq!(anna.run("git", &kind), "files\n", "{at}");
    }
}

/// Git goes by both files, `~/.gitconfig` and `~/.config/git/config`. Some have both: programs write into the first one, and whoever keeps his settings elsewhere
/// (home-manager) puts them into the second.
#[test]
fn settings_count_in_both_files_of_a_person() {
    let w = World::new();
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    for p in [&anna, &ben] {
        fs::create_dir_all(p.home.join(".config/git")).unwrap();
        let [one, two] = [".gitconfig", ".config/git/config"].map(|n| p.home.join(n));
        fs::rename(&one, two).unwrap();
        fs::write(one, "[credential]\n\thelper = store\n").unwrap();
    }
    anna.begin();
    anna.write("law/a.txt", "one\n");
    anna.run("cflk", &["lock", "law"]);
    ben.run("cflk", &["open"]);
    ben.write("law/a.txt", "two\n");
    ben.run("cflk", &["save"]);
    anna.run("cflk", &["open"]);
    assert_eq!(anna.read("law/a.txt"), "two\n");
}

/// Somebody works behind a proxy. For a key server on this very computer (an agent that holds the token) it is none of its business: it would get to see the
/// token, and could not reach that address anyway.
#[test]
fn a_key_server_on_this_computer_is_asked_without_a_proxy() {
    let w = World::new();
    let mut anna = w.person("anna");
    anna.begin();
    anna.write("law/a.txt", "one\n");
    for v in ["http_proxy", "HTTP_PROXY", "all_proxy", "ALL_PROXY"] {
        anna.more.push((v.into(), "http://127.0.0.1:9".into()));
    }
    anna.run("cflk", &["lock", "law"]);
    assert!(anna.run("cflk", &["status"]).contains("law  saved"));
}

/// What the README says about the way back, step by step.
#[test]
fn an_ordinary_folder_again() {
    if !lfs_is_here() {
        return;
    }
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("law/a.txt", "one\n");
    anna.write("law/film.mkv", vec![0u8; 1_200_000]);
    anna.run("cflk", &["lock", "law"]);
    let id = anna.id("law");
    let ben = w.person("ben");
    ben.run("cflk", &["open"]);
    ben.write("law/b.txt", "two\n");
    ben.run("cflk", &["save"]);
    anna.run("cflk", &["open"]);

    let back = |p: &Person| {
        fs::remove_file(p.repo.join("law/.git")).unwrap();
        fs::remove_dir_all(p.repo.join(".git/cflk").join(&id)).unwrap();
        let list = p.read(".git/info/exclude");
        let rest: Vec<&str> = list.lines().filter(|l| !l.contains("law")).collect();
        p.write(".git/info/exclude", rest.join("\n") + "\n");
    };
    back(&anna);
    let gone = format!(":refs/heads/cflk/{id}");
    anna.run("git", &["push", "-q", "origin", &gone]);
    anna.run("git", &["add", "law"]);
    anna.run("git", &["commit", "-qm", "open again"]);
    anna.run("git", &["push", "-q", "origin", "HEAD:main"]);
    back(&ben);
    ben.run("git", &["add", "law"]);
    ben.run("git", &["commit", "-qm", "the same here"]);
    ben.run(
        "git",
        &["pull", "-q", "--no-rebase", "--no-edit", "origin", "main"],
    );
    for p in [&anna, &ben] {
        assert_eq!(p.read("law/a.txt") + &p.read("law/b.txt"), "one\ntwo\n");
        assert_eq!(p.run("git", &["status", "--porcelain"]), "");
        let said = p.run("cflk", &["open"]);
        assert!(said.contains("0 newly opened, 0 open here"), "{said}");
    }
    // without the program: first git refuses, and without the guard it does not
    anna.write("c.txt", "three\n");
    anna.run("git", &["add", "c.txt"]);
    // A computer without cflk. Not simply the PATH this test was started with: cflk may be installed there. And git lies in /usr/bin on some systems only,
    // so it gets a folder of its own; the others hold `sh` everywhere.
    let mut bare = w.person("bare");
    bare.repo = anna.repo.clone();
    let only = bare.home.join("only-git");
    fs::create_dir(&only).unwrap();
    std::os::unix::fs::symlink(world::program("git").unwrap(), only.join("git")).unwrap();
    bare.more = vec![("PATH".into(), format!("{}:/usr/bin:/bin", only.display()))];
    bare.fails("git", &["commit", "-qm", "x"]);
    let own = fs::read_to_string(anna.repo.join(".git/config")).unwrap();
    for h in ["cflk-commit", "cflk-push"] {
        // the second one does not stand here when it is set for the whole computer
        if own.contains(&format!("[hook \"{h}\"]")) {
            bare.run("git", &["config", "--remove-section", &format!("hook.{h}")]);
        }
    }
    bare.run("git", &["commit", "-qm", "x"]);
}

/// Killed while git-lfs waited for a big file from us: that one would lie here for ever, readable and large.
#[test]
fn old_leftovers_of_the_other_way_to_big_files_go() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("law/a.txt", "one\n");
    anna.run("cflk", &["lock", "law"]);
    let id = anna.id("law");
    let at = anna.repo.join(".git/cflk").join(&id).join("git/lfs/tmp");
    fs::create_dir_all(&at).unwrap();
    for (name, days) in [("cflk-old", 2), ("cflk-young", 0), ("other", 2)] {
        let f = fs::File::create(at.join(name)).unwrap();
        let then = std::time::SystemTime::now() - std::time::Duration::from_secs(days * 86_400);
        f.set_modified(then).unwrap();
    }
    anna.write("law/a.txt", "two\n");
    anna.run("cflk", &["save"]);
    let there = |n: &str| at.join(n).exists();
    assert!(!there("cflk-old") && there("cflk-young") && there("other"));
}

/// The same before anything has arrived at the forge: the first commit is in the folder's own repository already, and the next try goes on from there.
#[test]
fn a_locking_that_never_arrived_and_an_old_version_around_it_delete_nothing() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("law/a.txt", "one\n");
    anna.run("git", &["add", "-A"]);
    anna.run("git", &["commit", "-qm", "law, open"]);
    anna.write("law/b.txt", "two\n");
    let away = w.dir.path().join("away");
    fs::rename(w.forge(), &away).unwrap(); // no line
    anna.fails("cflk", &["lock", "law"]);
    fs::rename(&away, w.forge()).unwrap();
    anna.run("git", &["checkout", "-qf", "HEAD~1"]);
    assert!(!anna.has("law/a.txt"), "git took it away");
    anna.run("cflk", &["lock", "law"]);
    let ben = w.person("ben");
    ben.run("cflk", &["open"]);
    for p in [&anna, &ben] {
        assert_eq!(p.read("law/a.txt") + &p.read("law/b.txt"), "one\ntwo\n");
    }
}

/// Leaves only the note where a film lay, as git does it for somebody who has told it not to fetch big files.
fn only_the_note(p: &Person, folder: &str, name: &str) {
    let what = format!("HEAD:{name}");
    let note = p.run("git", &["-C", folder, "cat-file", "blob", &what]);
    assert!(note.starts_with("version https://git-lfs"), "{note}");
    p.write(&format!("{folder}/{name}"), note);
}

#[test]
fn a_note_in_place_of_a_film_is_noticed_and_a_damaged_copy_does_not_help() {
    if !lfs_is_here() {
        return;
    }
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("films/a.mkv", film(1));
    anna.run("cflk", &["lock", "films"]);
    for damaged in [false, true] {
        only_the_note(&anna, "films", "a.mkv");
        if damaged {
            spoil(&second_copy(&anna));
        }
        let said = anna.run("cflk", &["status"]);
        assert!(said.contains("big files are missing here"), "{said}");
        anna.run("cflk", &["open"]);
        assert!(same(&anna, "films/a.mkv", &film(1)), "damaged: {damaged}");
        let said = anna.run("cflk", &["status"]);
        assert!(said.trim_end().ends_with("  saved"), "{said}");
    }
}

/// While the films come, somebody writes something else in the place of one, or copies another one there, which is only a note at this moment.
#[test]
fn a_film_only_takes_the_place_of_its_own_note() {
    if !lfs_is_here() {
        return;
    }
    let w = World::new();
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    let films = [film(1), film(2), film(3), film(4)];
    for (n, f) in films.iter().enumerate() {
        anna.write(&format!("films/{n}.mkv"), f);
    }
    anna.run("cflk", &["lock", "films"]);
    let at = |n: usize| {
        ben.repo
            .join(format!("films/{n}.mkv"))
            .display()
            .to_string()
    };
    let wrong = format!(
        "echo mine > '{}'; cp '{}' '{}'; rm '{}'",
        at(0),
        at(1),
        at(2),
        at(3)
    );
    let dir = world::bad_git(&ben, "lfs fetch", &wrong);
    world::with_bad_git(&ben, &dir, &["open"]);
    assert_eq!(ben.read("films/0.mkv"), "mine\n");
    assert!(same(&ben, "films/1.mkv", &films[1]));
    let note = ben.read("films/2.mkv");
    let of = ben.run("git", &["-C", "films", "cat-file", "blob", ":1.mkv"]);
    assert_eq!(note, of, "the note of the film that was copied there");
    let left = world::files(&ben.repo.join("films"));
    assert!(left.len() <= 5, "{left:?}"); // the pointer and the films
}

#[test]
fn a_backup_is_joined_also_when_somebody_has_added_a_film_since() {
    if !lfs_is_here() {
        return;
    }
    let w = World::new();
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    anna.write("films/a.txt", "one\n");
    anna.run("cflk", &["lock", "films"]);
    let r = format!("refs/heads/cflk/{}", anna.id("films"));
    let old = w.git(&["-C", "forge.git", "rev-parse", &r]);
    ben.run("cflk", &["open"]);
    anna.write("films/anna.mkv", film(1));
    anna.run("cflk", &["save"]);
    w.git(&["-C", "forge.git", "update-ref", &r, old.trim()]);
    ben.write("films/ben.mkv", film(2));
    ben.run("cflk", &["save"]);
    anna.run("cflk", &["lock", "films"]);
    anna.run("cflk", &["save"]);
    let carl = w.person("carl");
    for p in [&anna, &ben, &carl] {
        p.run("cflk", &["open"]);
        assert!(same(p, "films/anna.mkv", &film(1)), "{}", p.name);
        assert!(same(p, "films/ben.mkv", &film(2)), "{}", p.name);
    }
}

/// Names from old computers, in a writing that is no valid text today.
#[test]
fn files_with_odd_names_are_kept_like_all_others() {
    use std::os::unix::ffi::OsStrExt;
    if !lfs_is_here() {
        return;
    }
    let w = World::new();
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    let at = |p: &Person, name: &[u8]| p.repo.join("old").join(std::ffi::OsStr::from_bytes(name));
    let names: [&[u8]; 5] = [
        b"F\xfcr Anna.txt",
        b"F\xfclm.mkv",
        b"Stra\xdfe",
        b" two  spaces \xe4 ",
        b"line\nend\xff.txt",
    ];
    anna.write("old/a.txt", "x");
    let text = |n: usize, more: &str| format!("{n}{more}\n").into_bytes();
    let put = |p: &Person, more: &str| {
        for (n, name) in names.iter().enumerate() {
            let big = n == 1 || n == 2;
            let what = if big {
                film(n as u32 + more.len() as u32)
            } else {
                text(n, more)
            };
            if let Err(e) = fs::write(at(p, name), what) {
                eprintln!("this disk takes no such names ({e}): not tested");
                return false;
            }
        }
        true
    };
    if !put(&anna, "") {
        return;
    }
    let equal = |more: &str| {
        for (n, name) in names.iter().enumerate() {
            let what = [&anna, &ben].map(|p| fs::read(at(p, name)).unwrap());
            assert!(what[0] == what[1], "{name:?}");
            let big = n == 1 || n == 2;
            assert!(big || what[0] == text(n, more), "{name:?}");
        }
    };
    anna.run("cflk", &["lock", "old"]);
    ben.run("cflk", &["open"]);
    equal("");
    put(&ben, "+");
    assert!(ben.run("cflk", &["save"]).contains("old: saved"));
    anna.run("cflk", &["open"]);
    equal("+");
    // both change the same one
    for p in [&anna, &ben] {
        fs::write(at(p, names[0]), &p.name).unwrap();
    }
    anna.run("cflk", &["save"]);
    ben.fails("cflk", &["save"]);
    fs::write(at(&ben, names[0]), "both").unwrap();
    ben.run("cflk", &["git", "old", "add", "-A"]);
    ben.run("cflk", &["save"]);
    // and one goes, a new one comes
    fs::remove_file(at(&ben, names[1])).unwrap();
    fs::write(at(&ben, b"n\xf6u"), "new").unwrap();
    ben.run("cflk", &["save"]);
    anna.run("cflk", &["open"]);
    assert_eq!(fs::read(at(&anna, names[0])).unwrap(), b"both");
    assert_eq!(fs::read(at(&anna, b"n\xf6u")).unwrap(), b"new");
    assert!(!at(&anna, names[1]).exists());
    assert!(anna
        .run("cflk", &["status"])
        .trim_end()
        .ends_with("  saved"));
}

/// Somebody has deleted the `.git` file in a locked folder, because he does not know what it is, and in there is another one. The guard, which git asks before each
/// commit in the outer one, must know all the same where it is asked.
#[test]
fn a_deleted_pointer_comes_back() {
    let w = World::new();
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    anna.write("law/a.txt", "one\n");
    anna.write("law/in/b.txt", "in, one\n");
    anna.run("cflk", &["lock", "law"]);
    anna.run("cflk", &["lock", "law/in"]);
    anna.run("cflk", &["save"]);
    ben.run("cflk", &["open"]);
    let gone = |p: &Person| {
        for at in ["law/.git", "law/in/.git"] {
            fs::remove_file(p.repo.join(at)).unwrap();
        }
    };
    let there = |p: &Person| assert!(p.has("law/.git") && p.has("law/in/.git"), "{}", p.name);
    gone(&anna);
    anna.write("law/a.txt", "two\n");
    anna.write("law/in/b.txt", "in, two\n");
    anna.run("cflk", &["save"]);
    there(&anna);
    gone(&ben);
    ben.run("cflk", &["open"]);
    there(&ben);
    assert_eq!(ben.read("law/a.txt"), "two\n");
    assert_eq!(ben.read("law/in/b.txt"), "in, two\n");
    // and with nothing new
    for (args, p) in [(["save"], &anna), (["open"], &ben)] {
        gone(p);
        p.run("cflk", &args);
        there(p);
    }
}

/// Slips of the hand are told in words that help, and change nothing.
#[test]
fn what_cannot_be_locked_says_why() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    for (what, why) in [
        (
            ".",
            "is a whole repository; `cflk` locks folders and files in one",
        ),
        ("..", "say it by its name"),
        (".git", "cannot be the place of something locked"),
        ("nothing", "No such file or directory"),
    ] {
        let said = anna.fails("cflk", &["lock", what]);
        assert!(said.contains(why), "{what}: {said}");
    }
    assert_eq!(anna.run("cflk", &["status"]), "");
    assert_eq!(anna.run("git", &["status", "--porcelain"]), "");
}

/// The way out that the README names, whatever has broken the repository of a locked folder.
#[test]
fn a_damaged_repository_is_fetched_anew() {
    for inner in [false, true] {
        let w = World::new();
        let (anna, ben) = (w.person("anna"), w.person("ben"));
        anna.begin();
        anna.write("law/a.txt", "one\n");
        anna.write("law/deep/b.txt", "two\n");
        anna.write("law/notary/c.txt", "three\n");
        anna.write("law/.gitignore", "*.tmp\n");
        anna.write("other/d.txt", "four\n");
        anna.run("cflk", &["lock", "law", "other"]);
        if inner {
            anna.run("cflk", &["lock", "law/notary"]);
            anna.run("cflk", &["save"]);
        }
        // a commit that was never sent, a changed file, a new one, one that the folder leaves out
        anna.write("law/sent.txt", "never sent\n");
        anna.run("git", &["-C", "law", "add", "-A"]);
        anna.run("git", &["-C", "law", "commit", "-qm", "own"]);
        anna.write("law/a.txt", "one, changed\n");
        anna.write("law/new.txt", "new\n");
        anna.write("law/left.tmp", "left out\n");
        anna.write("law/notary/c.txt", "three, changed\n");
        let number = anna.id("law");
        let git = anna.repo.join(".git/cflk").join(&number).join("git");
        for (f, text) in [("index", ""), ("HEAD", ""), ("config", "[")] {
            fs::write(git.join(f), text).unwrap();
        }
        // Git's message names it. The others are not in the way, unless they lie in it.
        anna.write("other/d.txt", "four, changed\n");
        for (what, other) in [("status", "  other  1 change"), ("save", "other: saved")] {
            let o = anna.command("cflk", &[what]).output().unwrap();
            let [out, err] = [o.stdout, o.stderr].map(|s| String::from_utf8(s).unwrap());
            assert!(!o.status.success() && err.contains(&number), "{err}");
            assert!(
                inner || err.contains("law: ") && out.contains(other),
                "{out}"
            );
        }

        let steps = "mv law ../law.mine; rm -rf .git/cflk/NUMBER; cflk open; rm ../law.mine/.git; cp -a ../law.mine/. law/; cflk save";
        let steps = steps.replace("NUMBER", &number);
        anna.run("sh", &["-ec", &steps]);
        ben.run("cflk", &["open"]);
        for (name, text) in [
            ("law/a.txt", "one, changed\n"),
            ("law/deep/b.txt", "two\n"),
            ("law/new.txt", "new\n"),
            ("law/sent.txt", "never sent\n"),
            ("law/notary/c.txt", "three, changed\n"),
            ("other/d.txt", "four, changed\n"),
        ] {
            assert_eq!(ben.read(name), text, "{name}");
            assert_eq!(anna.read(name), text, "{name}");
        }
        assert_eq!(anna.read("law/left.tmp"), "left out\n");
        assert!(!ben.has("law/left.tmp"));
        let said = anna.run("cflk", &["status"]);
        let saved = said.matches("  saved").count();
        assert_eq!(saved, if inner { 3 } else { 2 }, "{said}");
    }
}
