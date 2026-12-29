//! Renaming: the folder goes along on every computer, with everything in it, and nothing of it is seen by the repository around it.

mod world;
use world::{Person, World};

/// The repository around it sees neither the old nor the new place.
fn quiet(p: &Person) {
    assert_eq!(p.run("git", &["status", "--porcelain"]), "", "{}", p.name);
}

fn two(w: &World) -> (Person<'_>, Person<'_>) {
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    anna.write("law/a.txt", "one\n");
    anna.write("law/sub/b.txt", "b\n");
    anna.run("cflk", &["lock", "law"]);
    ben.run("cflk", &["open"]);
    (anna, ben)
}

#[test]
fn a_renamed_folder_moves_for_everybody_with_unsaved_work() {
    let w = World::new();
    let (anna, ben) = two(&w);
    let id = anna.id("law");
    ben.write("law/a.txt", "not saved yet\n");
    ben.write("law/new.txt", "new\n");
    anna.write("law/sub/b.txt", "changed\n");
    let said = anna.run("cflk", &["move", "law", "clients/müller & co"]);
    assert!(said.contains("clients/müller & co"), "{said}");
    assert!(!anna.has("law") && anna.run("cflk", &["status"]).contains(&id));
    quiet(&anna);
    anna.run("cflk", &["save"]);
    ben.run("cflk", &["open"]);
    assert!(!ben.has("law"));
    assert_eq!(ben.read("clients/müller & co/a.txt"), "not saved yet\n");
    quiet(&ben);
    // an editor that still has the old name: nothing of it gets into the repository around it, and it is told
    ben.write("law/a.txt", "saved by an old window\n");
    quiet(&ben);
    let o = ben.command("cflk", &["save"]).output().unwrap();
    assert!(
        o.status.success() && String::from_utf8_lossy(&o.stderr).contains("something lies at law,")
    );
    std::fs::remove_dir_all(ben.repo.join("law")).unwrap();
    anna.run("cflk", &["open"]);
    assert_eq!(anna.read("clients/müller & co/a.txt"), "not saved yet\n");
    assert_eq!(anna.read("clients/müller & co/new.txt"), "new\n");
    assert_eq!(
        anna.run("git", &["-C", "clients/müller & co", "log", "--format=%s"])
            .lines()
            .count(),
        3
    );
    // who comes later finds it at its new place only
    let carl = w.person("carl");
    carl.run("cflk", &["open"]);
    assert_eq!(carl.read("clients/müller & co/sub/b.txt"), "changed\n");
    assert!(!carl.has("law"));
    assert!(!world::holds(&w.all_the_forge_sees(), "müller"));
}

#[test]
fn what_is_locked_inside_goes_along() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("law/a.txt", "one\n");
    anna.write("law/divorce/letter.txt", "letter\n");
    anna.write("law/list.txt", "list\n");
    for p in ["law/divorce", "law/list.txt", "law"] {
        anna.run("cflk", &["lock", p]);
    }
    let (outer, inner) = (anna.id("law"), anna.id("law/divorce"));
    let refuse = |p: &str, id: &str| {
        w.keys
            .lock()
            .unwrap()
            .refused
            .insert((p.into(), format!("cflk-{id}")))
    };
    refuse("ben", &inner); // sees only the outer one
    refuse("carl", &outer); // only the inner one
    let (ben, carl, dora) = (w.person("ben"), w.person("carl"), w.person("dora"));
    for p in [&ben, &carl, &dora] {
        p.run("cflk", &["open"]);
    }
    dora.write("law/divorce/letter.txt", "dora's\n");
    anna.run("cflk", &["move", "law", "court"]);
    assert!(anna.run("cflk", &["save"]).contains("nothing new"));
    for p in [&ben, &carl, &dora] {
        p.run("cflk", &["open"]);
        assert!(
            !p.has("law/a.txt") && !p.has("law/divorce") && !p.has("law/list.txt"),
            "{}",
            p.name
        );
        quiet(p);
    }
    assert!(ben.has("court/a.txt") && !ben.has("court/divorce"));
    assert!(carl.has("court/divorce/letter.txt") && !carl.has("court/a.txt"));
    assert_eq!(dora.read("court/divorce/letter.txt"), "dora's\n");
    assert_eq!(
        dora.run("git", &["-C", "court", "status", "--porcelain"]),
        ""
    );
    dora.run("cflk", &["save"]);
    anna.run("cflk", &["open"]);
    assert_eq!(anna.read("court/divorce/letter.txt"), "dora's\n");

    // ben renames it and cannot see what is locked in there: for anna it goes along, and her next save tells carl
    ben.run("cflk", &["move", "court", "trial"]);
    anna.run("cflk", &["open"]);
    assert_eq!(anna.read("trial/divorce/letter.txt"), "dora's\n");
    assert!(!anna.has("court"));
    anna.run("cflk", &["open"]);
    assert!(anna.has("trial/divorce/letter.txt") && !anna.has("court"));
    anna.write("trial/divorce/letter.txt", "newer\n");
    anna.run("cflk", &["save"]);
    carl.run("cflk", &["open"]);
    assert_eq!(carl.read("trial/divorce/letter.txt"), "newer\n");
}

#[test]
fn a_folder_can_leave_and_enter_a_locked_one() {
    let w = World::new();
    let (anna, ben) = two(&w);
    anna.write("tax/t.txt", "tax\n");
    anna.run("cflk", &["lock", "tax"]);
    anna.run("cflk", &["move", "tax", "law/tax"]);
    assert_eq!(anna.run("git", &["-C", "law", "status", "--porcelain"]), "");
    ben.run("cflk", &["open"]);
    assert_eq!(ben.read("law/tax/t.txt"), "tax\n");
    assert_eq!(ben.run("git", &["-C", "law", "status", "--porcelain"]), "");
    quiet(&ben);
    ben.run("cflk", &["move", "law/tax", "taxes"]);
    quiet(&ben);
    ben.run("cflk", &["save"]);
    anna.run("cflk", &["open"]);
    assert!(anna.has("taxes/t.txt") && !anna.has("law/tax"));
    quiet(&anna);
    assert_eq!(anna.run("git", &["-C", "law", "status", "--porcelain"]), "");
}

#[test]
fn it_never_goes_over_something() {
    let w = World::new();
    let (anna, ben) = two(&w);
    anna.write("here/x.txt", "x\n");
    anna.write("full/law/y.txt", "y\n");
    for bad in ["full", "law", "law/deeper", ".git/x", "README.md"] {
        anna.fails("cflk", &["move", "law", bad]);
        assert_eq!(anna.read("law/a.txt"), "one\n", "{bad}");
    }
    assert_eq!(anna.read("full/law/y.txt"), "y\n");
    // into a folder that is there, as `mv` does it
    anna.run("cflk", &["move", "law", "here"]);
    assert_eq!(anna.read("here/law/a.txt"), "one\n");
    assert_eq!(anna.read("here/x.txt"), "x\n");
    anna.run("cflk", &["move", "here/law", "law"]);
    anna.fails("cflk", &["move", "nothing", "somewhere"]);
    // at ben's something lies at the new place
    ben.write("court/mine.txt", "ben's\n");
    anna.run("cflk", &["move", "law", "court"]);
    anna.write("court/a.txt", "newer\n");
    anna.run("cflk", &["save"]);
    let said = ben.fails("cflk", &["open"]);
    assert!(said.contains("something lies at court already"), "{said}");
    // his own stays, and what is locked stays at its old place, brought up to date there
    assert_eq!(
        (ben.read("court/mine.txt"), ben.read("law/a.txt")),
        ("ben's\n".into(), "newer\n".into())
    );
    assert!(
        ben.run("git", &["status", "--porcelain"])
            .contains("court/"),
        "his own folder stays visible"
    );
    std::fs::rename(ben.repo.join("court"), ben.repo.join("mine")).unwrap();
    ben.run("cflk", &["open"]);
    assert_eq!(ben.read("court/a.txt"), "newer\n");
    // a .gitignore that would bring the open files back into the repository around it
    anna.write("loud/.gitignore", "!*\n");
    std::fs::write(anna.repo.join(".gitignore"), "!/seen\n").unwrap();
    assert!(anna
        .fails("cflk", &["move", "court", "seen"])
        .contains(".gitignore"));
    assert_eq!(anna.read("court/a.txt"), "newer\n");
}

#[test]
fn without_the_forge_the_name_is_sent_later() {
    let w = World::new();
    let (anna, ben) = two(&w);
    w.keys.lock().unwrap().off = true;
    assert!(anna
        .fails("cflk", &["move", "law", "court"])
        .contains("not at the forge yet"));
    assert!(anna.has("court/a.txt") && !anna.has("law"));
    assert!(anna
        .run("cflk", &["status"])
        .contains("not at the forge yet"));
    w.keys.lock().unwrap().off = false;
    anna.run("cflk", &["open"]); // must not bring it back to its old place
    assert!(anna.has("court/a.txt") && !anna.has("law"));
    ben.run("cflk", &["open"]);
    assert!(ben.has("law/a.txt"));
    anna.run("cflk", &["save"]);
    assert!(anna.run("cflk", &["save"]).contains("nothing new"));
    ben.run("cflk", &["open"]);
    assert!(ben.has("court/a.txt") && !ben.has("law"));
}

#[test]
fn two_names_at_once_the_first_one_counts() {
    let w = World::new();
    let (anna, ben) = two(&w);
    ben.write("law/a.txt", "ben's\n");
    anna.run("cflk", &["move", "law", "court"]);
    let said = ben.fails("cflk", &["move", "law", "trial"]);
    assert!(said.contains("somebody else has renamed"), "{said}");
    ben.run("cflk", &["open"]);
    assert_eq!(ben.read("court/a.txt"), "ben's\n");
    assert!(!ben.has("law") && !ben.has("trial"));
    ben.run("cflk", &["save"]);
    anna.run("cflk", &["open"]);
    assert_eq!(anna.read("court/a.txt"), "ben's\n");
    // and back to the first name
    anna.run("cflk", &["move", "court", "law"]);
    ben.run("cflk", &["open"]);
    assert_eq!(ben.read("law/a.txt"), "ben's\n");
    quiet(&ben);
    let o = ben.command("cflk", &["status"]).output().unwrap();
    assert!(!String::from_utf8_lossy(&o.stderr).contains("WARNING"));
}

#[test]
fn killed_at_any_step_the_next_command_finishes_it() {
    // each of these does every sixth step, side by side
    std::thread::scope(|s| {
        for k in 1..=6 {
            s.spawn(move || killed_at_every_sixth(k));
        }
    });
}

fn killed_at_every_sixth(first: usize) {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("law/a.txt", "one\n");
    anna.write("law/in/i.txt", "inner\n");
    anna.run("cflk", &["lock", "law/in"]);
    anna.run("cflk", &["lock", "law"]);
    anna.write("law/a.txt", "unsaved\n");
    let (mut at, mut kills) = ("law".to_string(), 0);
    for n in (first..100).step_by(6) {
        // the n-th call of git dies and takes cflk with it
        let dir = anna.home.join("bad");
        std::fs::create_dir_all(&dir).unwrap();
        let git = std::env::split_paths(&std::env::var_os("PATH").unwrap())
            .map(|d| d.join("git"))
            .find(|g| g.exists())
            .unwrap();
        let count = dir.join("n");
        std::fs::write(&count, "").unwrap();
        let text = format!("#!/bin/sh\necho x >> '{0}'\n[ $(wc -l < '{0}') -eq {n} ] && {{ kill -9 $PPID; exit 9; }}\nexec {1} \"$@\"\n", count.display(), git.display());
        std::fs::write(dir.join("git"), text).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.join("git"), std::fs::Permissions::from_mode(0o755)).unwrap();
        let to = format!("place{n}");
        let mut c = anna.command("cflk", &["move", &at, &to]);
        let path = c
            .get_envs()
            .find(|(k, _)| *k == "PATH")
            .unwrap()
            .1
            .unwrap()
            .to_str()
            .unwrap()
            .to_string();
        let o = c
            .env("PATH", format!("{}:{path}", dir.display()))
            .output()
            .unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        if o.status.success() {
            at = to;
            break;
        }
        kills += 1;
        anna.run("cflk", &["open"]);
        let now = [&at, &to]
            .into_iter()
            .find(|p| anna.has(&format!("{p}/a.txt")))
            .unwrap_or_else(|| panic!("{n}: nowhere"))
            .clone();
        assert!(!(anna.has(&at) && anna.has(&to)), "{n}: at both places");
        assert_eq!(
            (
                anna.read(&format!("{now}/a.txt")),
                anna.read(&format!("{now}/in/i.txt"))
            ),
            ("unsaved\n".into(), "inner\n".into()),
            "{n}"
        );
        quiet(&anna);
        assert_eq!(
            anna.run("git", &["-C", &now, "status", "--porcelain"]),
            " M a.txt\n",
            "{n}"
        );
        at = now;
    }
    assert!(kills > 4, "only {kills} steps");
    anna.run("cflk", &["save"]);
    let ben = w.person("ben");
    ben.run("cflk", &["open"]);
    assert_eq!(
        (
            ben.read(&format!("{at}/a.txt")),
            ben.read(&format!("{at}/in/i.txt"))
        ),
        ("unsaved\n".into(), "inner\n".into())
    );
}

#[test]
fn moved_by_hand_first() {
    let w = World::new();
    let (anna, ben) = two(&w);
    anna.write("law/a.txt", "two\n");
    std::fs::rename(anna.repo.join("law"), anna.repo.join("court")).unwrap();
    anna.run("cflk", &["move", "law", "court"]);
    assert!(!anna.has("law"));
    quiet(&anna);
    anna.run("cflk", &["save"]);
    ben.run("cflk", &["open"]);
    assert_eq!(ben.read("court/a.txt"), "two\n");
}

/// Somebody gives the folder around it another name, as in any repository. What is locked in it goes along on the disk, and `cflk` says what is still to be done.
#[test]
fn moved_with_the_folder_around_it() {
    let w = World::new();
    let (anna, ben) = two(&w);
    for (n, text) in [
        ("open.txt", "open\n"),
        ("case/a.txt", "one\n"),
        ("case/in/b.txt", "in, one\n"),
        ("case/scan.pdf", "scan\n"),
        ("pass.pdf", "pass\n"),
    ] {
        anna.write(&format!("papers/{n}"), text);
    }
    anna.run("git", &["add", "papers/open.txt"]);
    anna.run("git", &["commit", "-qm", "open"]);
    for l in ["case", "case/in", "case/scan.pdf", "pass.pdf"] {
        anna.run("cflk", &["lock", &format!("papers/{l}")]);
    }
    anna.run("cflk", &["save"]);
    anna.run("git", &["push", "-q", "origin", "HEAD"]);
    ben.run("git", &["pull", "-q"]);
    ben.run("cflk", &["open"]);

    anna.run("git", &["mv", "papers", "files"]);
    anna.write("files/case/a.txt", "two, not saved\n");
    let case = "`cflk move papers/case files/case`";
    let pass = "`cflk move papers/pass.pdf files/pass.pdf`";
    let along = "papers/case/in: it went along with papers/case";
    // every one of them says it, and none lays a second one there or makes an empty folder in its place
    let said = anna.run("cflk", &["status"]);
    assert!(!anna.has("papers"), "{said}");
    for t in [case, pass, "it went along with papers/case"] {
        assert!(said.contains(t), "{t}: {said}");
    }
    for how in ["save", "open"] {
        let said = anna.fails("cflk", &[how]);
        for t in [case, pass, along] {
            assert!(said.contains(t), "{how}, {t}: {said}");
        }
        assert!(!anna.has("papers"), "{how}");
    }
    // and an unlucky `git add -A` is no way into the repository
    anna.run("git", &["add", "-A"]);
    let said = anna.fails("git", &["commit", "-qm", "files"]);
    for t in [case, pass] {
        assert!(said.contains(t), "{t}: {said}");
    }
    // git itself wants a folder to work in, and gets one there
    anna.run("cflk", &["git", "papers/case", "log", "-1"]);
    anna.run("cflk", &["move", "papers/case", "files/case"]);
    anna.run("cflk", &["move", "papers/pass.pdf", "files/pass.pdf"]);
    let status = anna.run("git", &["status", "--porcelain"]);
    assert_eq!(status, "R  papers/open.txt -> files/open.txt\n");
    anna.run("git", &["commit", "-qm", "files"]);
    anna.run("cflk", &["save"]);
    anna.run("git", &["push", "-q", "origin", "HEAD"]);
    ben.run("git", &["pull", "-q"]);
    ben.run("cflk", &["open"]);
    for (n, text) in [
        ("open.txt", "open\n"),
        ("case/a.txt", "two, not saved\n"),
        ("case/in/b.txt", "in, one\n"),
        ("case/scan.pdf", "scan\n"),
        ("pass.pdf", "pass\n"),
    ] {
        for p in [&anna, &ben] {
            assert_eq!(p.read(&format!("files/{n}")), text, "{}: {n}", p.name);
        }
    }
    assert!(!ben.has("papers/case") && !ben.has("papers/pass.pdf"));
    quiet(&anna);
    quiet(&ben);
}

/// A single file has no pointer, only a name. What has the same name is not always the same file.
#[test]
fn a_single_file_moved_by_hand_and_others_of_its_name() {
    let w = World::new();
    let (anna, ben) = two(&w);
    for n in ["a/scan.pdf", "b/big.pdf"] {
        anna.write(n, "x".repeat(1_100_000));
    }
    anna.write("a/scan.pdf", "one\n");
    anna.run("cflk", &["lock", "a/scan.pdf", "b/big.pdf"]);
    ben.run("cflk", &["open"]);
    let gone = |n: &str| std::fs::remove_file(anna.repo.join(n)).unwrap();
    // git took it away, and somewhere lies another one that is called so: this one comes back
    anna.write("c/scan.pdf", "another\n");
    gone("a/scan.pdf");
    let said = anna.fails("cflk", &["save"]);
    assert!(
        said.contains("otherwise `cflk open` brings this one back"),
        "{said}"
    );
    anna.run("cflk", &["open"]);
    assert_eq!(anna.read("a/scan.pdf"), "one\n");
    // the same one, as it was saved: a small one and a big one
    gone("c/scan.pdf");
    for (from, to) in [("a/scan.pdf", "c/scan.pdf"), ("b/big.pdf", "c/big.pdf")] {
        std::fs::rename(anna.repo.join(from), anna.repo.join(to)).unwrap();
        let said = anna.fails("cflk", &["open"]);
        let how = format!("`cflk move {from} {to}`");
        assert!(said.contains(&how) && !anna.has(from), "{said}");
        anna.run("cflk", &["move", from, to]);
    }
    // changed after it was moved: back by hand, and then with `cflk`
    std::fs::rename(anna.repo.join("c/scan.pdf"), anna.repo.join("a/scan.pdf")).unwrap();
    anna.write("a/scan.pdf", "two\n");
    let said = anna.fails("cflk", &["move", "c/scan.pdf", "a/scan.pdf"]);
    assert!(said.contains("move it back by hand"), "{said}");
    std::fs::rename(anna.repo.join("a/scan.pdf"), anna.repo.join("c/scan.pdf")).unwrap();
    anna.run("cflk", &["move", "c/scan.pdf", "a/scan.pdf"]);
    anna.run("cflk", &["move", "a/scan.pdf", "c/scan.pdf"]);
    anna.run("cflk", &["save"]);
    // two of that name: nobody can say which, and it comes back
    for n in ["d/scan.pdf", "e/scan.pdf"] {
        anna.write(n, "one\n");
    }
    gone("c/scan.pdf");
    let said = anna.fails("cflk", &["save"]);
    assert!(
        said.contains("nothing of c/scan.pdf lies here any more"),
        "{said}"
    );
    anna.run("cflk", &["open"]);
    ben.run("cflk", &["open"]);
    for p in [&anna, &ben] {
        assert_eq!(p.read("c/scan.pdf"), "two\n");
        assert_eq!(p.read("c/big.pdf").len(), 1_100_000);
        assert!(!p.has("a/scan.pdf") && !p.has("b/big.pdf"));
    }
}

#[test]
fn a_single_file_goes_to_another_folder() {
    let w = World::new();
    let (anna, ben) = two(&w);
    anna.write("papers/pass.pdf", "pass\n");
    anna.write("papers/open.txt", "open\n");
    anna.run("git", &["add", "papers/open.txt"]);
    anna.run("git", &["commit", "-qm", "open"]);
    anna.run("cflk", &["lock", "papers/pass.pdf"]);
    ben.run("cflk", &["open"]);
    assert!(anna
        .fails("cflk", &["move", "papers/pass.pdf", "papers/p.pdf"])
        .contains("another name"));
    anna.run("cflk", &["move", "papers/pass.pdf", "own/pass.pdf"]);
    quiet(&anna);
    ben.run("cflk", &["open"]);
    assert_eq!(ben.read("own/pass.pdf"), "pass\n");
    assert!(!ben.has("papers/pass.pdf"));
    ben.write("own/pass.pdf", "newer\n");
    ben.run("cflk", &["save"]);
    anna.run("cflk", &["open"]);
    assert_eq!(anna.read("own/pass.pdf"), "newer\n");
    quiet(&anna);
}

#[test]
fn a_folder_renamed_again_and_again_keeps_what_is_locked_in_it() {
    let w = World::new();
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    anna.write("a/o.txt", "outer\n");
    anna.write("a/in/i.txt", "inner\n");
    anna.run("cflk", &["lock", "a/in"]);
    anna.run("cflk", &["lock", "a"]);
    let inner = format!("cflk-{}", anna.id("a/in"));
    w.keys.lock().unwrap().refused.insert(("ben".into(), inner));
    ben.run("cflk", &["open"]);
    let carl = w.person("carl"); // may open both, and looks in only now and then
    carl.run("cflk", &["open"]);
    // ben may not say anything about the inner one; it has to go along with every one of his names
    ben.run("cflk", &["move", "a", "b"]);
    anna.run("cflk", &["open"]);
    anna.write("b/in/i.txt", "anna's\n");
    anna.run("cflk", &["save"]);
    ben.run("cflk", &["move", "b", "c"]);
    ben.run("cflk", &["move", "c", "d/e"]);
    for p in [&anna, &carl] {
        p.run("cflk", &["open"]);
        assert_eq!(p.read("d/e/o.txt"), "outer\n", "{}", p.name);
        assert_eq!(p.read("d/e/in/i.txt"), "anna's\n", "{}", p.name);
        for old in ["a", "b", "c"] {
            assert!(!p.has(old), "{}: {old}", p.name);
        }
        quiet(p);
        assert_eq!(p.run("git", &["-C", "d/e", "status", "--porcelain"]), "");
        assert!(p.run("cflk", &["save"]).contains("d/e/in: nothing new"));
    }
    // at the place where one is blocked nothing of it moves, neither the outer nor the inner one
    anna.write("full/x.txt", "x\n");
    ben.run("cflk", &["move", "d/e", "full"]);
    anna.fails("cflk", &["open"]);
    assert_eq!(anna.read("d/e/in/i.txt"), "anna's\n");
    assert_eq!(files_in(&anna, "full"), ["x.txt"]);
}

fn files_in(p: &Person, folder: &str) -> Vec<String> {
    let all = std::fs::read_dir(p.repo.join(folder)).unwrap();
    let all = all.map(|e| e.unwrap().file_name().into_string().unwrap());
    all.collect()
}

#[test]
fn something_else_at_the_new_place_is_not_taken_for_the_moved_one() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("a/pass.pdf", "locked\n");
    anna.write("law/a.txt", "locked\n");
    anna.run("cflk", &["lock", "a/pass.pdf", "law"]);
    // both are gone from here, and at the new place lies something of the same name
    for (from, to, other) in [
        ("a/pass.pdf", "own/pass.pdf", "own/pass.pdf"),
        ("law", "court", "court/a.txt"),
    ] {
        let kept = anna.repo.join("../kept");
        std::fs::rename(anna.repo.join(from), &kept).unwrap();
        anna.write(other, "another one\n");
        let said = anna.fails("cflk", &["move", from, to]);
        assert!(said.contains("lies here any more"), "{said}");
        let back = "When that is the one, move it back by hand";
        assert_eq!(said.contains(back), other == to, "{said}");
        assert_eq!(anna.read(other), "another one\n");
        let all = anna.run("git", &["status", "--porcelain", "-uall"]);
        assert!(all.contains(other), "it stays visible: {all}");
        std::fs::rename(&kept, anna.repo.join(from)).unwrap();
        assert!(anna.run("cflk", &["status"]).contains("saved"));
    }
}

#[test]
fn a_renaming_does_not_reach_into_another_working_copy() {
    let w = World::new();
    let (anna, ben) = two(&w);
    ben.run("git", &["worktree", "add", "-q", "../second"]);
    let second = ben.home.join("second");
    std::fs::create_dir_all(second.join("law")).unwrap();
    std::fs::write(second.join("law/other.txt"), "an ordinary one\n").unwrap();
    anna.run("cflk", &["move", "law", "court"]);
    let there = |args: &[&str]| {
        let o = ben.command("cflk", args).current_dir(&second).output();
        let o = o.unwrap();
        let said = String::from_utf8_lossy(&o.stderr).into_owned();
        (o.status.success(), said)
    };
    for args in [&["open"][..], &["save"]] {
        let (_, said) = there(args);
        assert!(
            said.contains("is open in another working copy of this repository"),
            "{said}"
        );
    }
    let (good, _) = there(&["move", "law", "trial"]);
    assert!(!good);
    assert_eq!(
        std::fs::read_to_string(second.join("law/other.txt")).unwrap(),
        "an ordinary one\n"
    );
    ben.run("cflk", &["open"]);
    assert_eq!(ben.read("court/a.txt"), "one\n");
    assert!(second.join("law/other.txt").exists());
}

#[test]
fn files_git_took_away_before_the_renaming_are_not_deleted_by_it() {
    let w = World::new();
    let anna = w.person("anna");
    anna.write("law/a.txt", "one\n");
    anna.begin(); // the repository around it holds it open in its first version
    anna.write("law/b.txt", "two\n");
    anna.run("cflk", &["lock", "law"]);
    anna.run("git", &["commit", "-qm", "law is locked"]);
    let main = anna.run("git", &["branch", "--show-current"]);
    anna.run("git", &["checkout", "-qf", "HEAD~1"]);
    anna.run("git", &["checkout", "-qf", main.trim()]);
    assert!(!anna.has("law/a.txt") && anna.has("law/b.txt"));
    anna.run("cflk", &["move", "law", "court"]);
    let said = anna.fails("cflk", &["save"]);
    assert!(said.contains("a.txt is missing here"), "{said}");
    anna.run("cflk", &["open"]);
    assert_eq!(anna.read("court/a.txt"), "one\n");
    assert!(anna.run("cflk", &["save"]).contains("nothing new"));
}

#[test]
fn what_another_program_left_behind_does_not_stop_everything() {
    let w = World::new();
    let (anna, ben) = two(&w);
    // a git that was killed while it changed the settings
    let left = ben.repo.join(".git/config.lock");
    std::fs::write(&left, "").unwrap();
    anna.run("cflk", &["move", "law", "court"]);
    ben.run("cflk", &["status"]);
    ben.run("cflk", &["open"]);
    ben.write("court/a.txt", "ben's\n");
    ben.run("cflk", &["save"]);
    ben.run("cflk", &["move", "court", "trial"]);
    anna.run("cflk", &["open"]);
    assert_eq!(anna.read("trial/a.txt"), "ben's\n");
    // what a program saves at a former place is told, but what an older version of the repository has there is not
    ben.write("law/a.txt", "from an old window\n");
    assert!(ben
        .run("cflk", &["status"])
        .contains("something lies at law, where trial lay"));
}

#[test]
fn the_place_of_another_locked_file_is_taken_also_when_it_is_missing() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("a/pass.txt", "of a\n");
    anna.write("b/pass.txt", "of b\n");
    anna.run("cflk", &["lock", "a/pass.txt", "b/pass.txt"]);
    std::fs::remove_file(anna.repo.join("b/pass.txt")).unwrap();
    let said = anna.fails("cflk", &["move", "a/pass.txt", "b"]);
    assert!(said.contains("the place of another locked"), "{said}");
    anna.run("cflk", &["open"]);
    assert_eq!(
        anna.read("a/pass.txt") + &anna.read("b/pass.txt"),
        "of a\nof b\n"
    );
}

/// The outer one was renamed by somebody who may not see the inner one, so what that one says about its whole way is old.
#[test]
fn who_opens_the_outer_one_later_finds_the_inner_one_in_it() {
    let w = World::new();
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    anna.write("a/x.txt", "outer\n");
    anna.write("a/child/letter.txt", "letter\n");
    anna.run("cflk", &["lock", "a/child", "a"]);
    let refuse = |p: &str, id: &str, on: bool| {
        let one = (p.to_string(), format!("cflk-{id}"));
        let all = &mut w.keys.lock().unwrap().refused;
        assert!(if on {
            all.insert(one)
        } else {
            all.remove(&one)
        });
    };
    let (outer, inner) = (anna.id("a"), anna.id("a/child"));
    refuse("ben", &inner, true);
    refuse("dora", &outer, true);
    let (carl, dora) = (w.person("carl"), w.person("dora"));
    for p in [&ben, &dora] {
        p.run("cflk", &["open"]);
    }
    ben.run("cflk", &["move", "a", "z"]);
    carl.run("cflk", &["open"]);
    // dora had only the inner one until now, and has not saved yet
    dora.write("a/child/letter.txt", "dora's\n");
    refuse("dora", &outer, false);
    dora.run("cflk", &["open"]);
    for (p, letter) in [(&carl, "letter\n"), (&dora, "dora's\n")] {
        assert_eq!(p.read("z/x.txt"), "outer\n", "{}", p.name);
        assert_eq!(p.read("z/child/letter.txt"), letter, "{}", p.name);
        assert!(!p.has("a/child"), "{}", p.name);
        quiet(p);
        let said = p.run("cflk", &["open"]);
        assert!(said.contains("0 newly opened, 2 open here"), "{said}");
    }
    dora.run("cflk", &["save"]);
    anna.run("cflk", &["open"]);
    assert_eq!(anna.read("z/child/letter.txt"), "dora's\n");
}

/// Whoever renames the outer one may not open the inner one, whose whole way still names the old place then. Something else that is locked at that place by now
/// does not clash with it: where the inner one lies is only known when the outer one is open.
#[test]
fn an_old_whole_way_does_not_clash_with_something_new_at_that_place() {
    let w = World::new();
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    anna.write("a/x.txt", "outer\n");
    anna.write("a/papers/letter.txt", "letter\n");
    anna.run("cflk", &["lock", "a/papers", "a"]);
    let one = ("ben".to_string(), format!("cflk-{}", anna.id("a/papers")));
    w.keys.lock().unwrap().refused.insert(one);
    ben.run("cflk", &["open"]);
    ben.run("cflk", &["move", "a", "b"]);
    ben.write("a/papers/new.txt", "something else\n");
    ben.run("cflk", &["lock", "a/papers"]);
    let carl = w.person("carl");
    for p in [&carl, &anna] {
        p.run("cflk", &["open"]);
        assert_eq!(p.read("b/x.txt"), "outer\n", "{}", p.name);
        assert_eq!(p.read("b/papers/letter.txt"), "letter\n", "{}", p.name);
        assert_eq!(p.read("a/papers/new.txt"), "something else\n", "{}", p.name);
        assert!(!p.has("a/papers/letter.txt"), "{}", p.name);
        quiet(p);
    }
}

/// Killed after the note and before the first step; then an editor saves, which puts a new file in the place of the old one.
#[test]
fn a_renaming_that_goes_on_later_takes_the_newest_file_along() {
    use std::os::unix::fs::MetadataExt;
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("pass.txt", "old\n");
    anna.run("cflk", &["lock", "pass.txt"]);
    let at = anna.repo.join(".git/cflk").join(anna.id("pass.txt"));
    let at = at.join("memo.json");
    let mut memo: serde_json::Value = serde_json::from_slice(&std::fs::read(&at).unwrap()).unwrap();
    let is = std::fs::metadata(anna.repo.join("pass.txt")).unwrap();
    memo["moving"] = serde_json::json!({
        "to": {"place": "safe/pass.txt"}, "own": true, "is": [is.dev(), is.ino()]
    });
    std::fs::write(&at, memo.to_string()).unwrap();
    anna.write("beside", "new\n");
    std::fs::rename(anna.repo.join("beside"), anna.repo.join("pass.txt")).unwrap();
    let said = anna.run("cflk", &["status"]);
    assert!(said.contains("safe/pass.txt"), "{said}");
    assert_eq!(anna.read("safe/pass.txt"), "new\n");
    assert!(!anna.has("pass.txt"));
    anna.run("cflk", &["save"]);
    let ben = w.person("ben");
    ben.run("cflk", &["open"]);
    assert_eq!(ben.read("safe/pass.txt"), "new\n");
}

/// Ben cannot see where the inner one lies now, and gives the outer one the same name.
#[test]
fn two_that_got_the_same_place_are_told_and_can_be_parted() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("law/a.txt", "outer\n");
    anna.write("law/divorce/letter.txt", "letter\n");
    anna.run("cflk", &["lock", "law/divorce", "law"]);
    let inner = format!("cflk-{}", anna.id("law/divorce"));
    w.keys.lock().unwrap().refused.insert(("ben".into(), inner));
    let (ben, carl) = (w.person("ben"), w.person("carl"));
    for p in [&ben, &carl] {
        p.run("cflk", &["open"]);
    }
    anna.run("cflk", &["move", "law/divorce", "court"]);
    ben.run("cflk", &["move", "law", "court"]);
    ben.write("court/a.txt", "outer, ben\n");
    ben.run("cflk", &["save"]);
    carl.write("law/a.txt", "outer, carl\n"); // not saved yet
    for p in [&anna, &carl] {
        let _ = p.command("cflk", &["open"]).output();
        let said = p.fails("cflk", &["open"]);
        assert!(
            said.contains("`cflk move` can give one of the two"),
            "{said}"
        );
    }
    // one of them lies there, whichever came first, and the other one stays where it was, with everything in it
    assert_eq!(anna.read("court/letter.txt"), "letter\n");
    assert_eq!(anna.read("law/a.txt"), "outer, ben\n");
    assert_eq!(carl.read("court/divorce/letter.txt"), "letter\n");
    assert_eq!(carl.read("court/a.txt"), "outer, carl\n");
    // who comes now cannot know which one is meant, and gets neither
    let dora = w.person("dora");
    let said = dora.fails("cflk", &["open"]);
    assert!(
        said.contains("two locked folders claim this place"),
        "{said}"
    );
    assert!(!dora.has("court"));

    anna.run("cflk", &["move", "law", "trial"]);
    carl.command("cflk", &["open"]).output().unwrap();
    carl.fails("cflk", &["save"]); // both have changed the same line
    carl.write("trial/a.txt", "outer, both\n");
    carl.run("cflk", &["git", "trial", "add", "-A"]);
    carl.run("cflk", &["save"]);
    for p in [&anna, &ben, &carl, &dora] {
        p.run("cflk", &["open"]);
        assert_eq!(p.read("trial/a.txt"), "outer, both\n", "{}", p.name);
        assert_eq!(p.has("court/letter.txt"), p.name != "ben", "{}", p.name);
        assert!(!p.has("law") && !p.has("court/a.txt"), "{}", p.name);
        quiet(p);
    }
}

/// Anna and Ben put two folders into each other at the same moment. Nobody can say how that is meant, but everybody is told how it ends.
#[test]
fn two_folders_put_into_each_other_can_be_parted() {
    let w = World::new();
    let (anna, ben) = two(&w);
    anna.write("papers/b.txt", "b\n");
    anna.run("cflk", &["lock", "papers"]);
    ben.run("cflk", &["open"]);
    anna.run("cflk", &["move", "papers", "law/papers"]);
    ben.run("cflk", &["move", "law", "papers/law"]);
    let said = anna.fails("cflk", &["open"]);
    let told = "law: somebody has put it into law/papers, which lies in it here. `cflk move law/papers <another place>` parts the two";
    assert!(said.contains(told), "{said}");
    let said = ben.fails("cflk", &["open"]);
    assert!(said.contains("`cflk move papers/law <another"), "{said}");
    // who comes now is told the same, and has both
    let dora = w.person("dora");
    let said = dora.fails("cflk", &["open"]);
    assert!(said.contains("which lies in it here"), "{said}");
    assert!(dora.has("law/papers/b.txt") && dora.has("law/papers/law/a.txt"));
    for p in [&anna, &ben] {
        p.run("cflk", &["save"]);
    }
    anna.run("cflk", &["move", "law/papers", "papers"]);
    for p in [&anna, &ben, &dora] {
        p.run("cflk", &["open"]);
        assert_eq!(p.read("papers/b.txt"), "b\n", "{}", p.name);
        assert!(p.has("papers/law/a.txt") && !p.has("law"), "{}", p.name);
        quiet(p);
    }
}

/// Ben has given the inner one another name, and Anna, who does not know that yet, takes it out of the outer one. His name counts; but before she takes it over, she
/// puts the outer one into the inner one.
#[test]
fn what_others_have_renamed_comes_first() {
    let w = World::new();
    let (anna, ben) = two(&w);
    anna.write("law/divorce/letter.txt", "letter\n");
    anna.run("cflk", &["lock", "law/divorce"]);
    anna.run("cflk", &["save"]);
    ben.run("cflk", &["open"]);
    ben.run("cflk", &["move", "law/divorce", "law/letters"]);
    let said = anna.fails("cflk", &["move", "law/divorce", "court"]);
    assert!(said.contains("somebody else has renamed"), "{said}");
    let said = anna.fails("cflk", &["move", "law", "court"]);
    assert!(said.contains("somebody has renamed court; first"), "{said}");
    anna.run("cflk", &["open"]);
    anna.run("cflk", &["move", "law", "court"]);
    for p in [&anna, &ben] {
        p.run("cflk", &["open"]);
        assert_eq!(p.read("court/letters/letter.txt"), "letter\n");
        assert!(!p.has("law"), "{}", p.name);
        quiet(p);
    }
}
