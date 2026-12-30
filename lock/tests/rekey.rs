//! A locked folder gets a new key.

mod world;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use world::{bad_git, dies_at, files, holds, lfs::Lfs, with_bad_git, Dice, Person, World};

/// A film that cannot be packed, and no two of them share anything.
fn film(which: usize) -> Vec<u8> {
    let mut d = Dice::new(which);
    (0..(1 << 20) + 4711 * which)
        .map(|_| d.next(256) as u8)
        .collect()
}

/// Anna has locked a folder with some history, two films of which one is in no newest version any more, one folder in it, and a single file. Ben has it all open.
fn people(w: &World) -> (Person<'_>, Person<'_>) {
    let anna = w.person("anna");
    anna.begin();
    anna.write("law/a.txt", "one\n");
    anna.write("law/film.mp4", film(1));
    anna.write("law/court/b.txt", "deep\n");
    anna.write("pass.txt", "a number\n");
    anna.run("cflk", &["lock", "law/court", "law", "pass.txt"]);
    anna.write("law/a.txt", "two\n");
    anna.write("law/film.mp4", film(2));
    anna.run("cflk", &["save"]);
    anna.write("law/other.mp4", film(3));
    anna.run("cflk", &["save"]);
    let ben = w.person("ben");
    ben.run("cflk", &["open"]);
    (anna, ben)
}

/// What the newest state of a folder names at the forge, with its content there; for a note that is the big file it leads to.
fn state(w: &World, id: &str, lfs: Option<&Lfs>) -> BTreeMap<String, Vec<u8>> {
    let at = format!("refs/heads/cflk/{id}");
    let list = w.git(&["-C", "forge.git", "ls-tree", "-r", &at]);
    let one = |l: &str| {
        let (what, name) = l.split_once('\t').unwrap();
        let text = w.all_of(what.rsplit(' ').next().unwrap());
        let Some((oid, _)) = cflk::lfs::read_note(&text) else {
            return (name.to_string(), text);
        };
        let (a, b) = (&oid[..2], &oid[2..4]);
        let file = w.forge().join("lfs/objects").join(a).join(b).join(&oid);
        let big = match lfs {
            Some(l) => l.kept.lock().unwrap().files[&oid].clone(),
            None => std::fs::read(file).unwrap(),
        };
        (name.to_string(), big)
    };
    list.lines().map(one).collect()
}

/// The versions of the key that all of it is locked with.
fn versions(w: &World, id: &str, lfs: Option<&Lfs>) -> BTreeSet<u64> {
    let all = state(w, id, lfs);
    let of = |text: &Vec<u8>| cflk::seal::version_in(id, &text[..]).unwrap();
    all.values().map(of).collect()
}

/// A command that this person runs in the middle of something that somebody else is doing.
fn meanwhile(p: &Person, what: &str) -> String {
    let c = p.command("true", &[]);
    let set = |name: &str| {
        let mut all = c.get_envs();
        let value = all.find(|(k, _)| *k == name).unwrap().1.unwrap();
        format!("{name}='{}'", value.to_str().unwrap())
    };
    let work = p.repo.display();
    format!(
        "(cd '{work}' && env {} {} {what}) >&2",
        set("HOME"),
        set("PATH")
    )
}

/// From now on the key server opens nothing that is older.
fn only_from(w: &World, id: &str, version: u32) {
    let mut k = w.keys.lock().unwrap();
    let v = k.versions.entry(format!("cflk-{id}")).or_insert((1, 1));
    assert!(version <= v.0, "there is no such version");
    v.1 = version;
}

/// Somebody new opens it and finds everything, also in the older versions.
fn all_is_there(w: &World, name: &str, a: &str, lfs: Option<&Lfs>) {
    let p = w.person(name);
    if let Some(l) = lfs {
        l.of(&p);
    }
    let said = p.run("cflk", &["open"]);
    assert!(said.contains("0 stay locked"), "{said}");
    assert_eq!(p.read("law/a.txt"), a);
    assert!(std::fs::read(p.repo.join("law/film.mp4")).unwrap() == film(2));
    assert!(std::fs::read(p.repo.join("law/other.mp4")).unwrap() == film(3));
    let first = p.run(
        "cflk",
        &["git", "law", "rev-list", "--max-parents=0", "HEAD"],
    );
    let film_then = [
        "git",
        "law",
        "checkout",
        "-q",
        first.trim(),
        "--",
        "film.mp4",
    ];
    p.run("cflk", &film_then);
    assert!(std::fs::read(p.repo.join("law/film.mp4")).unwrap() == film(1));
}

#[test]
fn what_lies_at_the_forge_opens_with_the_new_key_alone() {
    let w = World::new();
    let (anna, ben) = people(&w);
    let (law, court) = (anna.id("law"), anna.id("law/court"));
    let (before, court_before) = (state(&w, &law, None), state(&w, &court, None));
    assert_eq!(versions(&w, &law, None), BTreeSet::from([1]));
    anna.write("law/c.txt", "committed\n");
    anna.run("cflk", &["git", "law", "add", "c.txt"]);
    anna.run("cflk", &["git", "law", "commit", "-qm", "not sent yet"]);
    anna.write("law/a.txt", "not saved yet\n");
    let said = anna.run("cflk", &["rekey", "law"]);
    // it says how much there is to send, and what is left to do
    assert!(said.contains("law: 3 big file(s), 4 MB"), "{said}");
    assert!(said.contains(&format!("version 2 of cflk-{law}")), "{said}");
    assert!(
        said.contains("law/court is locked by itself and keeps its key"),
        "{said}"
    );
    let end = format!("transit/keys/cflk-{law}/config min_decryption_version=2");
    assert!(said.contains(&end), "{said}");
    // what was here stays as it was
    assert_eq!(anna.read("law/a.txt"), "not saved yet\n");
    let status = anna.run("cflk", &["status"]);
    let both = "law  1 change(s) not saved yet; 1 commit(s) not at the forge yet\n";
    assert!(status.contains(both), "{status}");

    // nothing that was there is there any more, under whatever name
    let after = state(&w, &law, None);
    assert_eq!(versions(&w, &law, None), BTreeSet::from([2]));
    assert!(after.keys().all(|n| n == "h" || !before.contains_key(n)));
    assert!(after.values().all(|t| !before.values().any(|b| b == t)));
    // and the others were left alone
    assert!(state(&w, &court, None) == court_before);
    assert_eq!(versions(&w, &court, None), BTreeSet::from([1]));

    only_from(&w, &law, 2);
    all_is_there(&w, "carl", "two\n", None);
    // it goes on as always, on both sides
    anna.run("cflk", &["save"]);
    ben.write("law/ben.txt", "from Ben\n");
    ben.run("cflk", &["save"]);
    anna.run("cflk", &["open"]);
    assert_eq!(anna.read("law/ben.txt"), "from Ben\n");
    assert_eq!(ben.read("law/a.txt"), "not saved yet\n");
    // the older one really opens nothing any more: with it the state from before would
    only_from(&w, &law, 1);
    assert!(anna.run("cflk", &["rekey", "law"]).contains("version 3 of"));
    only_from(&w, &law, 3);
    all_is_there(&w, "dora", "not saved yet\n", None);
}

#[test]
fn the_others_fetch_nothing_and_lose_nothing() {
    let w = World::new();
    let lfs = Lfs::new();
    let (anna, ben) = {
        let anna = w.person("anna");
        lfs.of(&anna);
        anna.begin();
        anna.write("law/a.txt", "one\n");
        anna.write("law/film.mp4", film(1));
        anna.run("cflk", &["lock", "law"]);
        let ben = w.person("ben");
        lfs.of(&ben);
        ben.run("cflk", &["open"]);
        (anna, ben)
    };
    // Ben is at it: one file only changed, one committed and not sent, a film of his own
    ben.write("law/b.txt", "committed\n");
    ben.run("cflk", &["git", "law", "add", "."]);
    ben.run("cflk", &["git", "law", "commit", "-qm", "his"]);
    ben.write("law/a.txt", "changed\n");
    anna.run("cflk", &["rekey", "law"]);
    let given = lfs.kept.lock().unwrap().given.len();
    ben.run("cflk", &["open"]);
    assert_eq!(lfs.kept.lock().unwrap().given.len(), given);
    assert_eq!(ben.read("law/a.txt"), "changed\n");
    assert_eq!(ben.read("law/b.txt"), "committed\n");
    assert!(std::fs::read(ben.repo.join("law/film.mp4")).unwrap() == film(1));
    ben.write("law/his.mp4", film(2));
    ben.run("cflk", &["save"]);
    anna.run("cflk", &["open"]);
    assert_eq!(anna.read("law/a.txt"), "changed\n");
    assert!(std::fs::read(anna.repo.join("law/his.mp4")).unwrap() == film(2));
    // what he sends is locked with the new key too
    let id = anna.id("law");
    assert_eq!(versions(&w, &id, Some(&lfs)), BTreeSet::from([2]));
}

#[test]
fn it_goes_on_where_it_broke_off() {
    let w = World::new();
    let lfs = Lfs::new();
    let anna = w.person("anna");
    lfs.of(&anna);
    anna.begin();
    // one big enough to make the rule for the ending, and more of them than are sent at once
    anna.write("law/0.bin", film(1));
    anna.run("cflk", &["lock", "law"]);
    for n in 1..=120 {
        anna.write(&format!("law/{n}.bin"), format!("piece {n}"));
    }
    anna.run("cflk", &["save"]);
    let (id, sent) = (anna.id("law"), || lfs.kept.lock().unwrap().files.len());
    assert_eq!(sent(), 121);
    let before = state(&w, &id, Some(&lfs));

    // it breaks off after the first hundred, in the middle of the rest
    let room = |n| lfs.kept.lock().unwrap().room = n;
    room(Some(110));
    let said = anna.fails("cflk", &["rekey", "law"]);
    assert!(said.contains("121 big file(s)"), "{said}");
    let so_far = sent() - 121;
    assert!((101..=110).contains(&so_far), "{so_far}");
    room(None);
    // everybody still has the whole old state
    assert!(state(&w, &id, Some(&lfs)) == before);
    let ben = w.person("ben");
    lfs.of(&ben);
    ben.run("cflk", &["open"]);
    assert_eq!(ben.read("law/77.bin"), "piece 77");
    let status = anna.run("cflk", &["status"]);
    assert!(status.contains("`cflk rekey` goes on"), "{status}");

    // meanwhile it is worked in, here and elsewhere
    anna.write("law/a.txt", "from Anna\n");
    anna.run("cflk", &["save"]);
    ben.write("law/new.bin", film(2));
    ben.run("cflk", &["save"]);
    assert_eq!(sent(), 121 + so_far + 1);

    // then the big files arrive, but the forge has no room for the rest
    w.refuse(true);
    let said = anna.fails("cflk", &["rekey", "law"]);
    let left = format!("cflk: law: {} big file(s)", 122 - so_far);
    assert!(said.contains(&left), "{said}");
    assert_eq!(sent(), 2 * 122);
    w.refuse(false);
    let said = anna.run("cflk", &["rekey", "law"]);
    assert!(!said.contains("big file(s)"), "{said}");
    assert_eq!(sent(), 2 * 122);

    // one new version of the key for all of it, and everything has it
    assert_eq!(versions(&w, &id, Some(&lfs)), BTreeSet::from([2]));
    only_from(&w, &id, 2);
    let carl = w.person("carl");
    lfs.of(&carl);
    carl.run("cflk", &["open"]);
    assert_eq!(carl.read("law/a.txt"), "from Anna\n");
    assert_eq!(carl.read("law/120.bin"), "piece 120");
    assert!(std::fs::read(carl.repo.join("law/new.bin")).unwrap() == film(2));
    anna.run("cflk", &["open"]);
    let status = anna.run("cflk", &["status"]);
    assert!(status.trim_end().ends_with("law  saved"), "{status}");
    // nothing locked is left lying around here
    let left = files(&anna.repo.join(".git/cflk").join(&id).join("rekey"));
    assert!(left.is_empty(), "{left:?}");
}

#[test]
fn it_may_die_at_any_moment() {
    for n in 1.. {
        let w = World::new();
        let (anna, _) = people(&w);
        let id = anna.id("law");
        let died = dies_at(&anna, n, &["rekey", "law"]);
        all_is_there(&w, "carl", "two\n", None);
        let said = anna.run("cflk", &["rekey", "law"]);
        assert_eq!(
            said.contains("it had arrived already"),
            died && n == 4,
            "{n}"
        );
        let version = *versions(&w, &id, None).first().unwrap() as u32;
        assert!(
            said.contains(&format!("version {version} of")),
            "{n}: {said}"
        );
        only_from(&w, &id, version);
        all_is_there(&w, "dora", "two\n", None);
        if !died {
            // after the last moment there was nothing left to do, and this was one more
            assert!(n > 4, "{n}");
            assert_eq!(version, 3);
            break;
        }
    }
}

#[test]
fn without_the_right_to_it_nothing_changes_until_somebody_else_has_done_that_step() {
    let w = World::new();
    let (anna, ben) = people(&w);
    let law = format!("cflk-{}", anna.id("law"));
    let no = ("anna".to_string(), format!("{law}/rotate"));
    w.keys.lock().unwrap().refused.insert(no);
    let rotate = || {
        let mut k = w.keys.lock().unwrap();
        k.versions.entry(law.clone()).or_insert((1, 1)).0 += 1;
    };
    let before = w.git(&["-C", "forge.git", "for-each-ref"]);
    for _ in 0..2 {
        let said = anna.fails("cflk", &["rekey", "law"]);
        let step = format!("bao write -f transit/keys/{law}/rotate");
        let rule = format!("path \"transit/keys/{law}/rotate\" {{ capabilities = [\"update\"] }}");
        assert!(said.contains(&step) && said.contains(&rule), "{said}");
        assert!(!anna.run("cflk", &["status"]).contains("rekey"));
    }
    assert_eq!(w.git(&["-C", "forge.git", "for-each-ref"]), before);
    // with a namespace the command has it too
    let mut c = anna.command("cflk", &["rekey", "law"]);
    let o = c.env("BAO_NAMESPACE", "team").output().unwrap();
    let said = String::from_utf8_lossy(&o.stderr).into_owned();
    assert!(
        said.contains("bao write -namespace=team -f transit/"),
        "{said}"
    );

    // somebody has done it, and somebody has saved since: the newest state has that key already, and still the rest has not
    rotate();
    ben.write("law/ben.txt", "later\n");
    ben.run("cflk", &["save"]);
    assert_eq!(versions(&w, &law[5..], None), BTreeSet::from([1, 2]));
    anna.run("cflk", &["rekey", "law"]);
    assert_eq!(versions(&w, &law[5..], None), BTreeSet::from([2]));

    // Done again, begun and broken off; and before it goes on, Ben gives it a new key, which he may. So the one that was made for her is an old one by now.
    let said = |p: &Person| {
        let o = p.command("cflk", &["rekey", "law"]).output().unwrap();
        String::from_utf8_lossy(&[o.stdout, o.stderr].concat()).into_owned()
    };
    assert!(said(&anna).contains("Nothing has changed"));
    rotate();
    w.refuse(true);
    assert!(said(&anna).contains("the forge did not take"));
    w.refuse(false);
    assert!(said(&ben).contains("version 4 of"));
    assert!(said(&anna).contains("Nothing has changed"));
    rotate();
    assert!(said(&anna).contains("version 5 of"));

    // done before anybody asked
    anna.fails("cflk", &["rekey", "law"]);
    let asked = anna.repo.join(".git/cflk").join(&law[5..]).join("rekey");
    std::fs::remove_dir_all(asked).unwrap();
    rotate();
    anna.run("cflk", &["rekey", "law"]);
    assert_eq!(versions(&w, &law[5..], None), BTreeSet::from([6]));
}

#[test]
fn a_leaked_emergency_key_opens_nothing_new() {
    use age::secrecy::ExposeSecret;
    let w = World::new();
    let (anna, ben) = people(&w);
    let id = anna.id("law");
    let text = std::fs::read_to_string(w.dir.path().join("emergency")).unwrap();
    let old = cflk::seal::emergency_identities(&text)
        .unwrap()
        .pop()
        .unwrap();
    let new = age::pq::Identity::generate();
    let set = |p: &Person| {
        let new = new.to_public().to_string();
        let set = [
            "config",
            "--global",
            "--replace-all",
            "cflk.emergency",
            &new,
        ];
        p.run("git", &set);
    };
    // It broke off when the big files had been sent, and only then somebody has thought of the emergency key: what was sent is locked for the old one.
    w.refuse(true);
    anna.fails("cflk", &["rekey", "law"]);
    set(&anna);
    // it says what will be different before that is so for anybody
    let both = |said: &str| {
        said.contains("does not open it any more") && said.contains("opens it from now on")
    };
    let said = anna.fails("cflk", &["rekey", "law"]);
    assert!(said.contains("law: 3 big file(s)") && both(&said), "{said}");
    w.refuse(false);
    let said = anna.run("cflk", &["rekey", "law"]);
    assert!(!said.contains("big file(s)") && both(&said), "{said}");
    let opens = |text: &[u8], key: &age::pq::Identity| {
        let d = age::Decryptor::new(text).unwrap();
        d.decrypt(std::iter::once(key as &dyn age::Identity))
            .is_ok()
    };
    let all = state(&w, &id, None);
    assert_eq!(all.len(), 1 + 1 + 3); // the head, one block, three films
    for (name, text) in &all {
        assert!(opens(text, &new) && !opens(text, &old), "{name}");
    }
    // whoever has not got the new one yet reads on, is told, and locks nothing for a key that he does not know
    let said = ben.run("cflk", &["open"]);
    assert!(
        said.contains("emergency key set on this computer does not open law"),
        "{said}"
    );
    ben.write("law/a.txt", "from Ben\n");
    assert!(ben
        .fails("cflk", &["save"])
        .contains("nothing was sent. If that key is right"));
    set(&ben);
    ben.run("cflk", &["save"]);
    // without the key server, with the new one
    let secret = w.dir.path().join("new");
    std::fs::write(&secret, new.to_string().expose_secret()).unwrap();
    w.keys.lock().unwrap().off = true;
    let mut carl = w.person("carl");
    carl.more.push((
        "CFLK_EMERGENCY_FILE".into(),
        secret.to_str().unwrap().into(),
    ));
    let mut c = carl.command("cflk", &["open"]);
    c.output().unwrap(); // the two others still have the old one
    assert_eq!(carl.read("law/a.txt"), "from Ben\n");
    assert!(std::fs::read(carl.repo.join("law/film.mp4")).unwrap() == film(2));
    // and with that one nobody makes a new key
    assert!(carl
        .fails("cflk", &["rekey", "law"])
        .contains("only opened, not locked"));
}

/// The emergency key was replaced because it is in the wrong hands, and other computers still have it set and have not heard of the new one. What they save is refused in the
/// end. But big files go to the forge before that: if they had gone already, the old key would open them there.
#[test]
fn no_big_file_goes_out_for_an_emergency_key_that_was_replaced() {
    let w = World::new();
    let (anna, ben) = people(&w);
    let more = ["ben2", "ben3", "ben4"].map(|n| w.person(n));
    more.iter().for_each(|p| drop(p.run("cflk", &["open"])));
    let [by_git, tidies, rekeys] = &more;
    let text = std::fs::read_to_string(w.dir.path().join("emergency")).unwrap();
    let old = cflk::seal::emergency_identities(&text).unwrap().remove(0);
    let new = age::pq::Identity::generate();
    let set = |p: &Person| {
        let key = new.to_public().to_string();
        let set = ["config", "--global", "--replace-all", "cflk.emergency"];
        p.run("git", &[&set[..], &[&key]].concat());
    };
    let there = || -> BTreeSet<_> { files(&w.forge().join("lfs/objects")).into_iter().collect() };
    let before = there();
    assert_eq!(before.len(), 3);
    let opens = |f: &std::path::PathBuf, key: &age::pq::Identity| {
        let text = std::fs::read(f).unwrap();
        let locked = age::Decryptor::new(&text[..]).unwrap();
        let key = std::iter::once(key as &dyn age::Identity);
        locked.decrypt(key).is_ok()
    };
    let well = |way: &str, how_many: usize| {
        let since: Vec<_> = there().difference(&before).cloned().collect();
        let bad = since.iter().filter(|f| opens(f, &old)).count();
        assert_eq!((bad, since.len()), (0, how_many), "{way}");
    };

    // somebody is giving it a new key with the old emergency key at the moment in which it is replaced
    set(&anna);
    let bad = bad_git(
        rekeys,
        "--objects --stdin",
        &meanwhile(&anna, "cflk rekey law"),
    );
    let (good, said) = with_bad_git(rekeys, &bad, &["rekey", "law"]);
    assert!(
        !good && said.contains("somebody else has given law"),
        "{said}"
    );
    well("rekey", 3);

    let not_set = "is not set on this computer; nothing was sent";
    ben.write("law/his.mp4", film(4));
    let said = ben.fails("cflk", &["save"]);
    assert!(said.contains(not_set), "{said}");
    well("save", 3);
    by_git.write("law/his.mp4", film(4));
    by_git.run("git", &["-C", "law", "add", "-A"]);
    by_git.run("git", &["-C", "law", "commit", "-qm", "his"]);
    let said = by_git.fails("git", &["-C", "law", "push", "-q"]);
    assert!(said.contains(not_set), "{said}");
    well("git push", 3);
    // one that the forge has lost is sent again
    std::fs::remove_file(before.first().unwrap()).unwrap();
    let said = tidies.fails("cflk", &["tidy", "law"]);
    assert!(said.contains(not_set), "{said}");
    well("tidy", 3);

    // with the new one all of it goes
    set(&ben);
    ben.run("cflk", &["save"]);
    well("the new one is set", 4);
    assert!(there().difference(&before).all(|f| opens(f, &new)));
}

/// An archive goes out in groups, for hours. When the key changes in the middle of it, the next group stays here.
#[test]
fn an_upload_ends_with_the_group_in_which_the_key_changes() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("law/0.bin", film(1));
    anna.run("cflk", &["lock", "law"]);
    let ben = w.person("ben");
    ben.run("cflk", &["open"]);
    for n in 1..=130 {
        ben.write(&format!("law/{n}.bin"), format!("piece {n}"));
    }
    let new = age::pq::Identity::generate().to_public().to_string();
    let set = |p: &Person| {
        let set = ["config", "--global", "--replace-all", "cflk.emergency"];
        p.run("git", &[&set[..], &[&new]].concat());
    };
    let there = || files(&w.forge().join("lfs/objects")).len();
    // what Anna only saves meanwhile ends nothing
    anna.write("law/a.txt", "from Anna\n");
    let bad = bad_git(&ben, "lfs push --object-id", &meanwhile(&anna, "cflk save"));
    let (good, said) = with_bad_git(&ben, &bad, &["save"]);
    assert!(good, "{said}");
    assert_eq!(there(), 131);

    for n in 1..=130 {
        ben.write(&format!("law/{n}.bin"), format!("another piece {n}"));
    }
    set(&anna);
    std::fs::remove_dir_all(ben.home.join("bad")).unwrap();
    let bad = bad_git(
        &ben,
        "lfs push --object-id",
        &meanwhile(&anna, "cflk rekey law"),
    );
    let (good, said) = with_bad_git(&ben, &bad, &["save"]);
    assert!(
        !good && said.contains("is not set on this computer"),
        "{said}"
    );
    // what Anna has sent, and his first hundred that were on their way already
    assert_eq!(there(), 2 * 131 + 100);
    set(&ben);
    ben.run("cflk", &["save"]);
    assert_eq!(there(), 2 * 131 + 100 + 130);
}

/// The same while the folder gets a new key: somebody else is faster, and in this clone another `cflk` has heard of it already. What is on its way here goes by the keys from before that.
#[test]
fn an_upload_for_a_new_key_ends_too_when_somebody_else_is_faster() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("law/0.bin", film(1)); // from now on every `.bin` is a big file
    anna.run("cflk", &["lock", "law"]);
    for n in 1..=130 {
        anna.write(&format!("law/{n}.bin"), format!("piece {n}"));
    }
    anna.run("cflk", &["save"]);
    let ben = w.person("ben");
    ben.run("cflk", &["open"]);
    let all = [
        meanwhile(&ben, "cflk rekey law"),
        meanwhile(&anna, "cflk open"),
    ];
    let bad = bad_git(&anna, "lfs push --object-id", &all.join("; "));
    let (good, said) = with_bad_git(&anna, &bad, &["rekey", "law"]);
    assert!(
        !good && said.contains("somebody else has given law a new key"),
        "{said}"
    );
    // twice all of it, and her first hundred, which were on their way already
    assert_eq!(files(&w.forge().join("lfs/objects")).len(), 2 * 131 + 100);
}

/// Without big files a save is one push and nothing else: each question to the forge takes as long as the push of a small file.
#[test]
fn only_big_files_cost_a_question() {
    let w = World::new();
    let (anna, _) = people(&w);
    let trace = anna.home.join("trace");
    // with this one git asks the forge once more for each push, if nobody says otherwise
    anna.run("git", &["config", "--global", "push.followTags", "true"]);
    let asks = |what: &str| -> Vec<String> {
        let mut c = anna.command("cflk", &["save"]);
        let o = c.env("GIT_TRACE", &trace).output().unwrap();
        assert!(o.status.success(), "{what}");
        let all = std::fs::read_to_string(&trace).unwrap();
        std::fs::remove_file(&trace).unwrap();
        let of = |l: &str| l.split_once("built-in: git ").map(|(_, c)| c.to_string());
        let all = all.lines().filter_map(of);
        let all = all.map(|c| c.split(' ').next().unwrap().to_string());
        all.filter(|c| ["fetch", "ls-remote", "push"].contains(&&**c))
            .collect()
    };
    anna.write("law/a.txt", "three\n");
    assert_eq!(asks("a small file"), ["push"]);
    anna.write("law/new.mp4", film(4));
    assert_eq!(asks("a big one"), ["fetch", "push"]);
}

#[test]
fn big_files_that_are_not_here_are_never_open_on_the_disk() {
    without_the_big_files(&World::new());
    // and where git names contents in the newer way
    without_the_big_files(&World::named_by(&["--object-format=sha256"]));
}

fn without_the_big_files(w: &World) {
    let (anna, _) = people(w);
    let mut dora = w.person("dora");
    dora.more
        .push(("GIT_LFS_SKIP_SMUDGE".into(), "1".to_string()));
    dora.run("cflk", &["open"]);
    let is_note = || dora.read("law/film.mp4").starts_with("version https://");
    assert!(is_note());
    // the one that lies here is damaged, and the forge still has it
    dora.write("law/other.mp4", &film(3)[..1 << 20]);
    let snap = dora.home.join("snap");
    let here = dora.repo.join(".git/cflk");
    let look = format!("cp -a '{}' '{}'", here.display(), snap.display());
    let bad = bad_git(&dora, "lfs push --object-id", &look);
    let (good, said) = with_bad_git(&dora, &bad, &["rekey", "law"]);
    assert!(good, "{said}");
    let locked: Vec<_> = files(&snap);
    assert!(locked.iter().any(|f| f.metadata().unwrap().len() > 1 << 20));
    let part = film(1)[4096..4128].to_vec();
    let open = |f: &std::path::PathBuf| {
        let all = std::fs::read(f).unwrap();
        all.windows(32).any(|x| x == part)
    };
    assert!(!locked.iter().any(open));
    assert!(!files(&dora.repo.join(".git/cflk")).iter().any(open));
    assert!(is_note());
    let id = anna.id("law");
    only_from(w, &id, 2);
    all_is_there(w, "carl", "two\n", None);
    // what was changed here is still a change
    assert!(dora.run("cflk", &["status"]).contains("1 change(s)"));
}

#[test]
fn what_others_save_meanwhile_gets_the_new_key_too() {
    let w = World::new();
    let lfs = Lfs::new();
    let anna = w.person("anna");
    lfs.of(&anna);
    anna.begin();
    anna.write("law/a.txt", "one\n");
    anna.write("law/film.mp4", film(1));
    anna.run("cflk", &["lock", "law"]);
    let ben = w.person("ben");
    lfs.of(&ben);
    ben.run("cflk", &["open"]);
    ben.write("law/a.txt", "from Ben\n");
    ben.write("law/his.mp4", film(2));
    anna.write("law/hers.txt", "from Anna\n");
    // While Anna's films are on their way he saves, she saves too, and somebody at her computer begins the same thing once more.
    let all = [
        meanwhile(&ben, "cflk save"),
        meanwhile(&anna, "cflk save"),
        meanwhile(&anna, "cflk rekey law"),
    ];
    let bad = bad_git(&anna, "lfs push --object-id", &all.join("; "));
    let (good, said) = with_bad_git(&anna, &bad, &["rekey", "law"]);
    assert!(good, "{said}");
    assert!(
        said.contains("another cflk is giving law a new key"),
        "{said}"
    );
    // his one was sent once by him and once more with the new key, the first one not again
    assert_eq!(lfs.kept.lock().unwrap().files.len(), 4, "{said}");
    let id = anna.id("law");
    assert_eq!(versions(&w, &id, Some(&lfs)), BTreeSet::from([2]));
    only_from(&w, &id, 2);
    let carl = w.person("carl");
    lfs.of(&carl);
    carl.run("cflk", &["open"]);
    assert_eq!(carl.read("law/a.txt"), "from Ben\n");
    assert_eq!(carl.read("law/hers.txt"), "from Anna\n");
    assert!(std::fs::read(carl.repo.join("law/his.mp4")).unwrap() == film(2));

    // and when he gives it a new key in that very moment, nothing is sent over that
    std::fs::remove_dir_all(anna.home.join("bad")).unwrap();
    let his = meanwhile(&ben, "cflk rekey law");
    let bad = bad_git(&anna, "lfs push --object-id", &his);
    let (good, said) = with_bad_git(&anna, &bad, &["rekey", "law"]);
    assert!(
        !good && said.contains("somebody else has given law a new key"),
        "{said}"
    );
    assert_eq!(versions(&w, &id, Some(&lfs)), BTreeSet::from([4]));
    assert!(anna.run("cflk", &["rekey", "law"]).contains("version 5 of"));
}

#[test]
fn what_was_sent_before_somebody_elses_new_key_is_not_used() {
    let w = World::new();
    let (anna, ben) = people(&w);
    let id = anna.id("law");
    // Anna's films are locked with version 2 and wait for her
    w.refuse(true);
    anna.fails("cflk", &["rekey", "law"]);
    w.refuse(false);
    assert!(anna
        .run("cflk", &["status"])
        .contains("a new key was begun"));
    assert!(ben.run("cflk", &["rekey", "law"]).contains("version 3 of"));
    // that is no longer asked for here
    anna.run("cflk", &["open"]);
    assert!(!anna.run("cflk", &["status"]).contains("a new key"));
    // and by now version 2 opens nothing any more
    only_from(&w, &id, 3);
    let said = anna.run("cflk", &["rekey", "law"]);
    assert!(said.contains("version 4 of"), "{said}");
    assert_eq!(versions(&w, &id, None), BTreeSet::from([4]));
    all_is_there(&w, "carl", "two\n", None);
}

#[test]
fn a_single_file_and_one_in_a_locked_folder() {
    let w = World::new();
    let (anna, ben) = people(&w);
    let (pass, court) = (anna.id("pass.txt"), anna.id("law/court"));
    let said = anna.run("cflk", &["rekey", "pass.txt", "law/court/b.txt"]);
    assert!(
        said.contains("pass.txt has a new key") && said.contains("law/court has a new key"),
        "{said}"
    );
    for id in [&pass, &court] {
        assert_eq!(versions(&w, id, None), BTreeSet::from([2]));
        only_from(&w, id, 2);
    }
    assert_eq!(versions(&w, &anna.id("law"), None), BTreeSet::from([1]));
    ben.run("cflk", &["open"]);
    ben.write("pass.txt", "a new number\n");
    ben.run("cflk", &["save"]);
    let carl = w.person("carl");
    carl.run("cflk", &["open"]);
    assert_eq!(carl.read("pass.txt"), "a new number\n");
    assert_eq!(carl.read("law/court/b.txt"), "deep\n");
    let seen = w.all_the_forge_sees();
    assert!(!holds(&seen, "a new number") && !holds(&seen, "law/court"));
}

#[test]
fn a_mistake_in_the_settings_is_found_before_there_is_a_new_key() {
    let w = World::new();
    let (anna, _) = people(&w);
    let rotated = || w.keys.lock().unwrap().versions.len();
    let set = |args: &[&str]| {
        anna.run(
            "git",
            &[&["config", "--global"], args, &["cflk.emergency"]].concat(),
        )
    };
    let good = set(&["--get"]);
    let bad = &good.trim()[..good.trim().len() - 3];
    anna.run(
        "git",
        &["config", "--global", "--add", "cflk.emergency", bad],
    );
    let said = anna.fails("cflk", &["rekey", "law"]);
    assert!(
        said.contains("age1pq1") && said.contains("is not the public half"),
        "{said}"
    );
    set(&["--unset-all"]);
    let said = anna.fails("cflk", &["rekey", "law"]);
    assert!(said.contains("no emergency key is set"), "{said}");
    assert_eq!(rotated(), 0);
    // nor is anything sent when the key server cannot make a new one, or only says that it has
    let add = ["config", "--global", "--add", "cflk.emergency"];
    anna.run("git", &[&add[..], &[good.trim()]].concat());
    let before = w.git(&["-C", "forge.git", "for-each-ref"]);
    for (status, why, told) in [
        (400, "the storage is full", "the storage is full"),
        (200, "", "still locks with the old one"),
    ] {
        w.keys.lock().unwrap().instead = Some((status, why));
        let said = anna.fails("cflk", &["rekey", "law"]);
        assert!(said.contains(told) && !said.contains("bao write"), "{said}");
        assert_eq!(w.git(&["-C", "forge.git", "for-each-ref"]), before);
    }
}

#[test]
fn a_run_that_ended_badly_leaves_nothing_in_the_way() {
    let w = World::new();
    let (anna, ben) = people(&w);
    let id = anna.id("law");
    // Killed while the locked films were on their way, and perhaps never begun again: `cflk tidy` clears them away. And it still goes on afterwards.
    let bad = bad_git(&ben, "lfs push --object-id", "kill -9 $PPID; exit 1");
    let (good, _) = with_bad_git(&ben, &bad, &["rekey", "law"]);
    assert!(!good);
    let rekey = |p: &Person| p.repo.join(".git/cflk").join(&id).join("rekey");
    let size = || -> u64 {
        let all = files(&rekey(&ben));
        all.iter().map(|f| f.metadata().unwrap().len()).sum()
    };
    assert!(size() > 3 << 20);
    ben.run("cflk", &["tidy", "law"]);
    assert!(size() < 1 << 20, "{}", size());
    assert!(ben.run("cflk", &["rekey", "law"]).contains("version 2 of"));

    // An operator who was too quick: the state at the forge opens for nobody. Whoever has it all still brings it to an end.
    w.refuse(true);
    anna.fails("cflk", &["rekey", "law"]);
    w.refuse(false);
    only_from(&w, &id, 3);
    let carl = w.person("carl");
    let said = carl.fails("cflk", &["open"]);
    assert!(said.contains("accepts nothing so old any more"), "{said}");
    let begun = rekey(&anna).join("begun.json");
    let kept = std::fs::read(&begun).unwrap();
    assert!(anna.run("cflk", &["rekey", "law"]).contains("version 3 of"));
    all_is_there(&w, "dora", "two\n", None);

    // Who still has an old state is told what to do.
    let mut emil = w.person("emil");
    let skip = ("GIT_LFS_SKIP_SMUDGE".into(), "1".to_string());
    emil.more.push(skip);
    emil.run("cflk", &["open"]);
    assert!(anna.run("cflk", &["rekey", "law"]).contains("version 4 of"));
    only_from(&w, &id, 4);
    for what in ["play", "open"] {
        let said = emil.fails("cflk", &[what, "law/film.mp4"]);
        assert!(
            said.contains("`cflk open` brings the newest state"),
            "{said}"
        );
    }
    emil.run("cflk", &["open"]);
    emil.run("cflk", &["open", "law/film.mp4"]);
    assert!(std::fs::read(emil.repo.join("law/film.mp4")).unwrap() == film(2));

    // Killed when it had arrived already, and by now there is another emergency key: that is a new wish.
    let head = |name: &str| {
        let memo = anna.repo.join(".git/cflk").join(&id).join("memo.json");
        let memo: Value = serde_json::from_slice(&std::fs::read(memo).unwrap()).unwrap();
        memo["head"][name].clone()
    };
    let write = |text: &[u8]| {
        std::fs::create_dir_all(rekey(&anna)).unwrap();
        std::fs::write(&begun, text).unwrap();
    };
    let mut again: Value = serde_json::from_slice(&kept).unwrap();
    again["name_key"] = head("name_key");
    write(&serde_json::to_vec(&again).unwrap());
    let new = age::pq::Identity::generate().to_public().to_string();
    let set = |p: &Person| {
        let set = ["config", "--global", "--replace-all", "cflk.emergency"];
        p.run("git", &[&set[..], &[&new]].concat());
    };
    set(&anna);
    let said = anna.run("cflk", &["rekey", "law"]);
    assert!(
        said.contains("version 5 of") && said.contains("opens it from now on"),
        "{said}"
    );
    assert_eq!(head("emergency"), json!([new]));

    // One that cannot be read is no reason to give up.
    write(b"{");
    assert!(anna.run("cflk", &["rekey", "law"]).contains("version 6 of"));

    // And where the forge has lost the folder, that comes first.
    let gone = format!("cflk/{id}");
    w.git(&["-C", "forge.git", "branch", "-D", &gone]);
    let said = anna.fails("cflk", &["rekey", "law"]);
    assert!(said.contains("`cflk lock"), "{said}");
    anna.run("cflk", &["lock", "law"]);
    set(&ben);
    ben.run("cflk", &["open"]);
    assert!(anna.run("cflk", &["rekey", "law"]).contains("version 7 of"));
}

#[test]
fn a_folder_that_is_an_ordinary_one_again_gets_no_new_key() {
    let w = World::new();
    let (anna, ben) = people(&w);
    let id = anna.id("law");
    let left = |p: &Person| files(&p.repo.join(".git/cflk").join(&id).join("rekey")).len();
    // one that broke off, and then it is unlocked here
    w.refuse(true);
    ben.fails("cflk", &["rekey", "law"]);
    w.refuse(false);
    assert!(left(&ben) > 3);
    // and somebody unlocks it while the big files for a new key are on their way
    let bad = bad_git(
        &anna,
        "lfs push --object-id",
        &meanwhile(&ben, "cflk unlock law"),
    );
    let (good, said) = with_bad_git(&anna, &bad, &["rekey", "law"]);
    assert!(
        !good && said.contains("an ordinary one of it again"),
        "{said}"
    );
    assert_eq!((left(&anna), left(&ben)), (0, 0));
    let before = w.git(&["-C", "forge.git", "for-each-ref"]);
    let said = anna.fails("cflk", &["rekey", "law"]);
    assert!(said.contains("an ordinary one of it again"), "{said}");
    assert!(!anna.run("cflk", &["status"]).contains("a new key"));
    assert_eq!(w.git(&["-C", "forge.git", "for-each-ref"]), before);
    // what is locked in it still can have one
    anna.run("cflk", &["rekey", "law/court"]);
    assert_eq!(anna.read("law/a.txt"), "two\n");
}

#[test]
fn a_forge_that_was_set_back_to_before_the_new_key_gets_the_new_state_again() {
    let w = World::new();
    let (anna, ben) = people(&w);
    let id = anna.id("law");
    let at = format!("refs/heads/cflk/{id}");
    let git = |args: &[&str]| w.git(&[&["-C", "forge.git"], args].concat());
    let backup = git(&["rev-parse", &at]);
    let films = || files(&w.forge().join("lfs/objects"));
    let then = films();
    anna.run("cflk", &["rekey", "law"]);
    only_from(&w, &id, 2);
    git(&["update-ref", &at, backup.trim()]);
    // the big files came back from another day than the branches, and one of the new ones is not among them
    let new = films().into_iter().find(|f| !then.contains(f));
    std::fs::remove_file(new.unwrap()).unwrap();
    // nobody can open what the forge has now, and nothing is written over what nobody can look at
    for what in [&["open"][..], &["lock", "law"]] {
        let said = anna.fails("cflk", what);
        let lower = "an operator has to lower that number again";
        assert!(said.contains(lower), "{what:?}: {said}");
        assert_eq!(git(&["rev-parse", &at]), backup);
    }
    only_from(&w, &id, 1);
    anna.run("cflk", &["lock", "law"]);
    only_from(&w, &id, 2);
    assert_eq!(versions(&w, &id, None), BTreeSet::from([2]));
    all_is_there(&w, "carl", "two\n", None);

    // Set back once more, and this time somebody goes on from there who has never seen the new state: for Ben all is as it was. Both are joined.
    git(&["update-ref", &at, backup.trim()]);
    ben.write("law/a.txt", "from Ben\n");
    ben.run("cflk", &["save"]);
    assert_eq!(versions(&w, &id, None), BTreeSet::from([1, 2]));
    anna.run("cflk", &["lock", "law"]);
    assert_eq!(versions(&w, &id, None), BTreeSet::from([2]));
    all_is_there(&w, "dora", "from Ben\n", None);
    ben.run("cflk", &["open"]);
    ben.write("law/a.txt", "once more\n");
    ben.run("cflk", &["save"]);
    anna.run("cflk", &["open"]);
    assert_eq!(anna.read("law/a.txt"), "once more\n");
}
