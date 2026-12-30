//! The guard set for a whole computer. Whoever has just cloned a repository does not see that something in it is locked: there is no such folder. What he writes at its place
//! must not go out openly all the same.

mod world;
use std::path::PathBuf;
use world::{asks, everywhere, holds, Person, World};

/// One more clone of somebody's, made with these words.
fn clone<'a>(p: &Person<'a>, name: &str, how: &[&str]) -> Person<'a> {
    let repo = p.home.join(name);
    let from = p.run("git", &["remote", "get-url", "origin"]);
    let to = [from.trim(), repo.to_str().unwrap()];
    p.run("git", &[&["clone", "-q"], how, &to].concat());
    at(p, repo)
}

/// The same person in another folder.
fn at<'a>(p: &Person<'a>, repo: PathBuf) -> Person<'a> {
    Person {
        world: p.world,
        name: p.name.clone(),
        home: p.home.clone(),
        repo,
        more: p.more.clone(),
    }
}

fn commit(p: &Person, name: &str, text: &str) {
    p.write(name, text);
    p.run("git", &["add", name]);
    p.run("git", &["commit", "-qm", name]);
}

#[test]
fn what_is_locked_stays_free_in_every_clone() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    let ben = w.person("ben");
    everywhere(&ben);
    let before = clone(&ben, "before", &[]);
    anna.write("law/a.txt", "one\n");
    anna.write("own/pass.txt", "two\n");
    anna.run("cflk", &["lock", "law", "own/pass.txt"]);
    before.run("git", &["fetch", "-q"]);
    let fresh = clone(&ben, "fresh", &[]);
    // it gets one branch and hears nothing of the others
    let shallow = clone(&ben, "shallow", &["--depth", "1"]);
    // somebody who does not want to see these branches in his list
    let without = clone(&ben, "without", &[]);
    let list = [
        "for-each-ref",
        "--format=%(refname)",
        "refs/remotes/origin/cflk",
    ];
    for one in without.run("git", &list).lines() {
        without.run("git", &["update-ref", "-d", one]);
    }
    let not = [
        "config",
        "--add",
        "remote.origin.fetch",
        "^refs/heads/cflk/*",
    ];
    without.run("git", &not);
    for p in [&shallow, &without] {
        p.run("git", &["fetch", "-q"]);
        assert_eq!(p.run("git", &list), "");
    }
    for p in [&before, &fresh, &shallow, &without] {
        let name = p.repo.file_name().unwrap().to_str().unwrap();
        let to = ["origin", &format!("HEAD:refs/heads/{name}")];
        commit(p, "open.txt", &format!("open, {name}\n"));
        asks(p, &to, true);
        commit(p, "law/new.txt", &format!("words of mine, {name}\n"));
        commit(p, "own/pass.txt", &format!("number of mine, {name}\n"));
        let no = asks(p, &to, false).1;
        for at in [
            "law/new.txt lies in law,",
            "own/pass.txt lies in own/pass.txt,",
        ] {
            assert!(no.contains(at), "{name}: {no}");
        }
        assert!(!holds(&w.all_the_forge_sees(), "of mine"), "{name}");
        // back, out of the way, and in where it belongs
        p.run("git", &["reset", "-q", "--soft", "HEAD~2"]);
        p.run("git", &["restore", "--staged", "law", "own"]);
        std::fs::rename(p.repo.join("law"), p.repo.join("mine")).unwrap();
        std::fs::remove_dir_all(p.repo.join("own")).unwrap();
        p.run("cflk", &["open"]);
        std::fs::rename(p.repo.join("mine/new.txt"), p.repo.join("law/new.txt")).unwrap();
        p.run("cflk", &["save", "law"]);
        assert_eq!(p.read("own/pass.txt"), "two\n");
        p.run("cflk", &["git", "law", "rm", "-q", "new.txt"]);
        p.run("cflk", &["save", "law"]);
    }
    assert!(!holds(&w.all_the_forge_sees(), "of mine"));
}

/// With this setting every push on the computer comes by here. Where nothing is locked it asks nobody and leaves nothing behind, and it stands in nobody's way.
#[test]
fn an_ordinary_repository_does_not_notice_it() {
    let w = World::new();
    let anna = w.person("anna");
    everywhere(&anna);
    anna.begin();
    let nobody = |p: &Person, to: &[&str]| {
        let before = p.run("git", &["rev-parse", "HEAD"]);
        commit(p, "a.txt", &format!("{to:?} on {before}"));
        let asked = w.keys.lock().unwrap().asked;
        assert_eq!(asks(p, to, true).0, Vec::<String>::new(), "{to:?}");
        assert_eq!(w.keys.lock().unwrap().asked, asked, "{to:?}");
        assert!(!p.repo.join(".git/cflk").exists(), "{to:?}");
    };
    nobody(&anna, &["origin", "HEAD:main"]);
    // two, and nobody has said which one is the forge
    let address = anna.run("git", &["remote", "get-url", "origin"]);
    let address = address.trim();
    anna.run("git", &["remote", "rename", "origin", "one"]);
    anna.run("git", &["remote", "add", "two", address]);
    nobody(&anna, &["two", "HEAD:refs/heads/two"]);
    // none at all
    for name in ["one", "two"] {
        anna.run("git", &["remote", "remove", name]);
    }
    nobody(&anna, &[address, "HEAD:refs/heads/three"]);
    // a branch that is only called alike; rules for `git fetch` that leave out something else or say the same in another way
    let alike = clone(&w.person("cleo"), "alike", &[]);
    everywhere(&alike);
    for name in ["cflk/notes", "my/cflk/0123456789abcdef"] {
        let to = format!("HEAD:refs/heads/{name}");
        alike.run("git", &["push", "-q", "origin", &to]);
    }
    nobody(&alike, &["origin", "HEAD:main"]);
    let rule = "remote.origin.fetch";
    alike.run("git", &["config", "--add", rule, "^refs/heads/ci/*"]);
    nobody(&alike, &["origin", "HEAD:main"]);
    let same = "refs/heads/*:refs/remotes/origin/*";
    alike.run("git", &["config", "--replace-all", rule, same]);
    nobody(&alike, &["origin", "HEAD:main"]);
    // One that gets a single branch and hears of no other: there the forge is asked, once. And when that is gone, a push to another place goes on.
    let shallow = clone(&w.person("ben"), "shallow", &["--depth", "1"]);
    everywhere(&shallow);
    commit(&shallow, "b.txt", "two\n");
    let to = [address, "HEAD:refs/heads/shallow"];
    assert_eq!(asks(&shallow, &to, true).0, ["ls-remote"]);
    shallow.run("git", &["remote", "set-url", "origin", "file:///nowhere"]);
    commit(&shallow, "b.txt", "three\n");
    asks(&shallow, &to, true);
    assert!(!shallow.repo.join(".git/cflk").exists());
    // without a working copy, as a mirror
    anna.run("git", &["remote", "add", "origin", address]);
    let mirror = clone(&anna, "mirror.git", &["--mirror"]);
    mirror.run("git", &["push", "-q"]);
    let bare = clone(&anna, "bare.git", &["--bare"]);
    bare.run("git", &["push", "-q", "origin", "main:refs/heads/four"]);
    // and one with a folder of its own kind, as some people have it for what lies in their home folder
    let own = anna.home.join("own.git");
    let own = ["--git-dir", own.to_str().unwrap()];
    let home = ["--work-tree", anna.home.to_str().unwrap()];
    anna.run("git", &["init", "-q", "--bare", own[1]]);
    let all = |more: &[&str]| anna.run("git", &[&own, &home, more].concat());
    all(&["commit", "-q", "--allow-empty", "-m", "mine"]);
    all(&["push", "-q", address, "HEAD:refs/heads/five"]);
}

/// Git can be told a repository in any folder whatever. The guard has to look at that one, and not at what lies around the folder.
#[test]
fn a_repository_that_git_was_told() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    everywhere(&anna);
    anna.write("law/a.txt", "one\n");
    anna.write("own/pass.txt", "two\n");
    anna.run("cflk", &["lock", "law", "own/pass.txt"]);
    let fresh = clone(&anna, "fresh", &[]);
    let (other, none) = (anna.home.join("other"), anna.home.join("none"));
    std::fs::create_dir(&none).unwrap();
    anna.run("git", &["init", "-q", other.to_str().unwrap()]);
    for (n, p) in [&anna, &fresh].into_iter().enumerate() {
        let repo = p.repo.to_str().unwrap();
        let git = format!("{repo}/.git");
        std::fs::create_dir_all(p.repo.join("sub")).unwrap();
        let to = format!("HEAD:refs/heads/told{n}");
        let every = |well: bool| {
            for (at, told) in [
                (&none, vec!["--git-dir", &git]),
                (&other, vec!["--git-dir", &git]),
                (&none, vec!["--git-dir", &git, "--work-tree", repo]),
                (&none, vec!["-C", repo]),
                (&p.repo.join(".git"), vec![]),
                (&p.repo.join("sub"), vec![]),
            ] {
                let mut c = p.command("git", &told);
                c.args(["push", "-q", "origin", &to]).current_dir(at);
                let o = c.output().unwrap();
                let said = String::from_utf8_lossy(&o.stderr);
                assert_eq!(o.status.success(), well, "{at:?} {told:?}: {said}");
                let open = said.contains("something locked would lie open in here");
                assert_eq!(open, !well, "{at:?} {told:?}: {said}");
            }
        };
        commit(p, "plan.txt", &format!("a plan, {n}\n"));
        every(true);
        // in the one it is known by what it says, in the other by its place
        let bad = ["copy.txt", "law/new.txt"][n];
        p.write(bad, "one\n");
        p.run("git", &["add", bad]);
        let past = "hook.cflk-commit.enabled=false"; // the one before a commit would say it already
        p.run("git", &["-c", past, "commit", "-qm", bad]);
        every(false);
        p.run("git", &["reset", "-q", "--soft", "HEAD~1"]);
        p.run("git", &["rm", "-q", "--cached", bad]);
        std::fs::remove_file(p.repo.join(bad)).unwrap();
        commit(p, "plan.txt", &format!("another plan, {n}\n"));
        every(true);
    }
    // in the own one of a single file, beside which lies the repository around it
    anna.write("own/pass.txt", "three\n");
    anna.run("cflk", &["git", "own/pass.txt", "commit", "-qam", "more"]);
    anna.run(
        "cflk",
        &["git", "own/pass.txt", "push", "-q", "origin", "main"],
    );
    // in the own one of a locked folder, in which another one is locked: that has something to say there too
    anna.write("law/deep/b.txt", "four\n");
    anna.run("cflk", &["lock", "law/deep"]);
    anna.write("law/copy.txt", "four\n");
    let git = format!("{}/.git/cflk/{}/git", anna.repo.display(), anna.id("law"));
    let law = anna.repo.join("law");
    let told = ["--git-dir", &git, "--work-tree", law.to_str().unwrap()];
    anna.run("git", &[&told[..], &["add", "copy.txt"]].concat());
    let past = ["-c", "hook.cflk-commit.enabled=false"];
    anna.run(
        "git",
        &[&told[..], &past, &["commit", "-qm", "copy"]].concat(),
    );
    let mut c = anna.command("git", &told[..2]);
    c.args(["push", "-q", "origin", "main"]).current_dir(&none);
    let o = c.output().unwrap();
    let said = String::from_utf8_lossy(&o.stderr);
    let no = "copy.txt has the same content as a file in law/deep";
    assert!(!o.status.success() && said.contains(no), "{said}");
}

/// The same where the working copy lies somewhere else than the repository: a further one, one whose `.git` was put apart, and those of a repository that has none of its own.
#[test]
fn wherever_the_working_copy_of_it_lies() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    everywhere(&anna);
    anna.write("law/a.txt", "one\n");
    anna.run("cflk", &["lock", "law"]);
    let none = anna.home.join("none");
    std::fs::create_dir(&none).unwrap();
    let further = |of: &Person<'_>, name: &str| {
        let to = anna.home.join(name);
        of.run(
            "git",
            &["worktree", "add", "-q", "-b", name, to.to_str().unwrap()],
        );
        at(&anna, to)
    };
    let (fresh, apart) = (clone(&anna, "fresh", &[]), anna.home.join("apart.git"));
    let one = clone(
        &anna,
        "one",
        &["--separate-git-dir", apart.to_str().unwrap()],
    );
    let bare = clone(&anna, "bare.git", &["--bare"]);
    let (second, third) = (further(&fresh, "second"), further(&bare, "third"));
    let push = |git: &PathBuf, more: &[&str], branch: &str| {
        let to = format!("{branch}:refs/heads/new");
        let told = [
            &["--git-dir", git.to_str().unwrap()],
            more,
            &["push", "-qf", "origin", &to],
        ];
        let mut c = anna.command("git", &told.concat());
        let o = c.current_dir(&none).output().unwrap();
        let said = String::from_utf8_lossy(&o.stderr).into_owned();
        (o.status.success(), said)
    };
    for (p, git, branch) in [
        (&second, fresh.repo.join(".git/worktrees/second"), "second"),
        (&one, apart.clone(), "main"),
        (&third, bare.repo.join("worktrees/third"), "third"),
        (&third, bare.repo.clone(), "third"),
    ] {
        commit(p, "plan.txt", &format!("a plan, {git:?}\n"));
        let (well, said) = push(&git, &[], branch);
        assert!(well, "{git:?}: {said}");
        commit(p, "law/new.txt", &format!("words of mine, {git:?}\n"));
        let (well, said) = push(&git, &[], branch);
        let no = said.contains("law/new.txt lies in law,");
        assert!(!well && no, "{git:?}: {said}");
        p.run("git", &["reset", "-q", "--hard", "HEAD~1"]);
    }
    assert!(!holds(&w.all_the_forge_sees(), "of mine"));
    // what is open there nobody finds without being told
    one.run("cflk", &["open"]);
    commit(&one, "plan.txt", "another plan\n");
    let (well, said) = push(&apart, &[], "main");
    let no = said.contains("its working copy is not to be found from here");
    assert!(!well && no, "{said}");
    let (well, said) = push(&apart, &["--work-tree", one.repo.to_str().unwrap()], "main");
    assert!(well, "{said}");
}

/// Its place stays free whatever is in the file: nothing at all, what lies open somewhere else too, or what lay open there before it was locked. The other side has all of that
/// already, so git does not name it among what is sent.
#[test]
fn whatever_is_in_the_file_its_place_stays_free() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    commit(&anna, "empty.txt", "");
    commit(&anna, "form.txt", "to be filled in\n");
    commit(&anna, "law/a.txt", "one\n");
    commit(&anna, "law/a.txt", "one and more\n");
    anna.run("git", &["push", "-q", "origin", "HEAD:main"]);
    anna.write("own/pass.txt", "two\n");
    anna.run("cflk", &["lock", "law", "own/pass.txt"]);
    anna.run("git", &["commit", "-qam", "locked"]);
    anna.run("git", &["push", "-q", "origin", "HEAD:main"]);
    let ben = w.person("ben");
    everywhere(&ben);
    let refused = |name: &str| {
        let no = asks(&ben, &["origin", "HEAD:refs/heads/ben"], false).1;
        assert!(no.contains(&format!("{name} lies in ")), "{name}: {no}");
        ben.run("git", &["reset", "-q", "--hard", "origin/main"]);
    };
    for (name, text) in [
        ("law/empty.txt", ""),
        ("law/form.txt", "to be filled in\n"),
        ("own/pass.txt", ""),
    ] {
        commit(&ben, name, text);
        refused(name);
    }
    ben.run("git", &["revert", "--no-edit", "HEAD"]);
    assert_eq!(ben.read("law/a.txt"), "one and more\n");
    refused("law/a.txt");
    // one that stands on nothing: git names each content once, and here by the other name
    ben.run("git", &["switch", "-q", "--orphan", "new"]);
    ben.write("empty.txt", "");
    ben.run("git", &["add", "empty.txt"]);
    commit(&ben, "law/empty.txt", "");
    refused("law/empty.txt");
    // what somebody has taken out again in a branch of his own is not there any more
    ben.run("git", &["switch", "-qc", "side"]);
    commit(&ben, "law/empty.txt", "");
    ben.run("git", &["rm", "-q", "law/empty.txt"]);
    commit(&ben, "b.txt", "words\n");
    ben.run("git", &["switch", "-qC", "new", "origin/main"]);
    commit(&ben, "c.txt", "more words\n");
    ben.run("git", &["merge", "-q", "--no-edit", "side"]);
    asks(&ben, &["origin", "new"], true);
    // of a merge only what none of the two sides had: here somebody joins what everybody could see before
    ben.run("git", &["switch", "-qc", "old", "origin/main~2"]);
    commit(&ben, "d.txt", "old words\n");
    ben.run("git", &["merge", "-q", "--no-edit", "origin/main~1"]);
    assert_eq!(ben.read("law/a.txt"), "one and more\n");
    asks(&ben, &["origin", "old"], true);
    // what is no commit goes along as ever
    ben.run("git", &["tag", "text", "HEAD:form.txt"]);
    ben.run("git", &["tag", "tree", "origin/main^{tree}"]);
    asks(&ben, &["origin", "text", "tree"], true);
}

/// Whoever works with a fork has the forge under another name, and what is called `origin` knows of nothing that is locked.
#[test]
fn the_forge_by_another_name() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    w.git(&["clone", "-q", "--bare", "forge.git", "fork.git"]);
    anna.write("law/a.txt", "one\n");
    anna.run("cflk", &["lock", "law"]);
    let ben = w.person("ben");
    everywhere(&ben);
    let fork = format!("file://{}/fork.git", w.dir.path().display());
    let two = clone(&ben, "two", &["-o", "upstream"]);
    two.run("git", &["remote", "add", "fork", &fork]);
    let own = clone(&ben, "own", &[]);
    own.run("git", &["remote", "rename", "origin", "upstream"]);
    own.run("git", &["remote", "add", "origin", &fork]);
    own.run("git", &["fetch", "-q", "--all"]);
    // it gets only one branch of the forge, so it has to be asked
    let one = clone(&own, "one", &[]);
    let forge = ben.run("git", &["remote", "get-url", "origin"]);
    one.run(
        "git",
        &["remote", "add", "-t", "main", "upstream", forge.trim()],
    );
    one.run("git", &["fetch", "-q", "upstream"]);
    for (p, ways) in [
        (&two, vec!["upstream", "fork", &fork]),
        (&own, vec!["upstream", "origin", forge.trim()]),
        (&one, vec!["upstream"]),
    ] {
        commit(p, "plan.txt", &format!("a plan, {ways:?}\n"));
        for to in &ways {
            asks(p, &[to, "HEAD:refs/heads/new", "-f"], true);
        }
        commit(p, "law/new.txt", "words of mine\n");
        for to in ways {
            let no = asks(p, &[to, "HEAD:refs/heads/new"], false).1;
            assert!(no.contains("law/new.txt lies in law,"), "{to}: {no}");
        }
    }
    assert!(!holds(&w.all_the_forge_sees(), "of mine"));
    let said = own.run("cflk", &["open"]);
    assert!(said.contains("`git config cflk.remote upstream`"), "{said}");
    // when somebody has said which one it is, no other counts: what a colleague has locked for himself is none of his business
    own.run("git", &["config", "cflk.remote", "origin"]);
    asks(&own, &["origin", "HEAD:refs/heads/new"], true);
}

#[test]
fn who_has_no_right_goes_on_working_and_who_cannot_ask_waits() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("law/a.txt", "one\n");
    anna.run("cflk", &["lock", "law"]);
    let key = format!("cflk-{}", anna.id("law"));
    w.keys.lock().unwrap().refused.insert(("dora".into(), key));
    let (ben, dora) = (w.person("ben"), w.person("dora"));
    let to = ["push", "-q", "origin", "HEAD:refs/heads/new"];
    for p in [&ben, &dora] {
        everywhere(p);
        commit(p, "plan.txt", "a plan\n");
        w.keys.lock().unwrap().off = true;
        let no = p.fails("git", &to);
        assert!(no.contains("cannot be read here at this moment"), "{no}");
        w.keys.lock().unwrap().off = false;
        p.run("git", &to);
        w.git(&["-C", "forge.git", "update-ref", "-d", "refs/heads/new"]);
    }
    // nobody tells her that there is something, and so nothing holds her back
    commit(&dora, "law/hers.txt", "hers\n");
    dora.run("git", &to);
}

/// The only locked folder that was open here is an ordinary one again. Then somebody locks another one.
#[test]
fn after_the_last_one_was_unlocked_new_ones_are_heard_of() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("law/a.txt", "one\n");
    anna.run("cflk", &["lock", "law"]);
    let ben = w.person("ben");
    ben.run("cflk", &["open"]);
    anna.run("cflk", &["unlock", "law"]);
    anna.run("git", &["add", "law"]);
    anna.run("git", &["commit", "-qm", "open again"]);
    anna.run("git", &["push", "-q", "origin", "HEAD:main"]);
    ben.run("cflk", &["open"]);
    ben.run("git", &["pull", "-q"]);
    ben.run("cflk", &["open"]);
    assert_eq!(ben.run("cflk", &["status"]), "");
    anna.write("med/b.txt", "two\n");
    anna.run("cflk", &["lock", "med"]);
    commit(&ben, "med/mine.txt", "words of mine\n");
    let no = ben.fails("git", &["push", "-q", "origin", "HEAD:main"]);
    assert!(no.contains("med/mine.txt lies in med"), "{no}");
}

/// Somebody saves in the same repository while the forge is being asked for a push: it has said what was before that. And something that was locked while the forge was not
/// there gets there in that moment.
#[test]
fn a_save_in_the_middle_of_a_push() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("law/a.txt", "one\n");
    anna.run("cflk", &["lock", "law"]);
    w.refuse(true);
    anna.write("med/b.txt", "two\n");
    anna.fails("cflk", &["lock", "med"]);
    w.refuse(false);
    let dir = w.dir.path().to_str().unwrap();
    let copy = [&format!("{dir}/forge.git"), &format!("{dir}/before.git")];
    anna.run("cp", &["-a", copy[0], copy[1]]);
    anna.write("law/a.txt", "one and more\n");
    commit(&anna, "plan.txt", "a plan\n");
    let answers = format!(
        "f() {{ if [ -e {dir}/asked ]; then git-upload-pack \"$1\"; else touch {dir}/asked; (cd {} && cflk save && cflk lock med) >{dir}/said 2>&1; git-upload-pack {dir}/before.git; fi; }}; f",
        anna.repo.display()
    );
    anna.run("git", &["config", "remote.origin.uploadpack", &answers]);
    anna.run("git", &["push", "-q", "origin", "HEAD:main"]);
    let said = std::fs::read_to_string(format!("{dir}/said")).unwrap();
    anna.run("git", &["config", "--unset", "remote.origin.uploadpack"]);
    let ben = w.person("ben");
    ben.run("cflk", &["open"]);
    assert_eq!(ben.read("law/a.txt"), "one and more\n", "{said}");
    assert_eq!(ben.read("med/b.txt"), "two\n", "{said}");
}
