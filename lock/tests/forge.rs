//! A forge that means harm, and the way back without the key server.

mod world;
use std::io::Read;
use world::{World, *};

/// Puts another content at one place of the locked state, as somebody who runs the forge could.
fn put(w: &World, id: &str, place: &str, blob: &str) {
    let g = |a: &[&str]| {
        w.git(&[&["-C", "forge.git"], a].concat())
            .trim()
            .to_string()
    };
    let r = format!("refs/heads/cflk/{id}");
    let (dir, name) = place.rsplit_once('/').unwrap_or(("", place));
    let tree = |t: &str, name: &str, line: &str| {
        let lines: String = g(&["ls-tree", t])
            .lines()
            .filter(|l| !l.ends_with(&format!("\t{name}")))
            .map(|l| format!("{l}\n"))
            .collect();
        std::fs::write(w.dir.path().join("tree"), lines + line + "\n").unwrap();
        let o = std::process::Command::new("git")
            .args(["-C", "forge.git", "mktree"])
            .current_dir(w.dir.path())
            .stdin(std::fs::File::open(w.dir.path().join("tree")).unwrap())
            .output()
            .unwrap();
        String::from_utf8(o.stdout).unwrap().trim().to_string()
    };
    let mut line = format!("100644 blob {blob}\t{name}");
    if !dir.is_empty() {
        line = format!(
            "040000 tree {}\t{dir}",
            tree(&format!("{r}:{dir}"), name, &line)
        );
    }
    let top = tree(
        &format!("{r}^{{tree}}"),
        if dir.is_empty() { name } else { dir },
        &line,
    );
    let c = g(&[
        "-c",
        "user.name=x",
        "-c",
        "user.email=x",
        "commit-tree",
        &top,
        "-m",
        "x",
    ]);
    g(&["update-ref", &r, &c]);
}

#[test]
fn a_forge_that_changes_swaps_or_turns_back_is_noticed() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    for n in ["one", "two"] {
        anna.write(&format!("{n}/a.txt"), format!("{n}\n"));
        anna.run("cflk", &["lock", n]);
    }
    let (one, two) = (anna.id("one"), anna.id("two"));
    let g = |a: &[&str]| {
        w.git(&[&["-C", "forge.git"], a].concat())
            .trim()
            .to_string()
    };
    let first = g(&["rev-parse", &format!("refs/heads/cflk/{one}")]);
    let refused = |name: &str, why: &str| {
        let p = w.person(name);
        let said = p.fails("cflk", &["open"]);
        assert!(said.contains(why), "{name}: {said}");
        assert!(!p.has("one/a.txt"), "{name}");
        g(&["update-ref", &format!("refs/heads/cflk/{one}"), &first]);
    };
    // the head of the other folder
    put(
        &w,
        &one,
        "h",
        &g(&["rev-parse", &format!("refs/heads/cflk/{two}:h")]),
    );
    refused("ben", "does not open");
    // one byte changed in the block
    let block = format!(
        "b/{}",
        g(&[
            "ls-tree",
            "--name-only",
            &format!("refs/heads/cflk/{one}:b")
        ])
    );
    let mut bytes = w.all_of(&format!("refs/heads/cflk/{one}:{block}"));
    let last = bytes.len() - 1;
    bytes[last] ^= 1;
    std::fs::write(w.dir.path().join("changed"), &bytes).unwrap();
    put(&w, &one, &block, &g(&["hash-object", "-w", "../changed"]));
    refused("carl", "block");
    // Something beside what the head knows: nobody asks for it, but the next save would pass it on to everybody. A second list of big files likewise.
    let junk = g(&["rev-parse", &format!("refs/heads/cflk/{two}:h")]);
    put(&w, &one, "b/more.0", &junk);
    refused("emil", "the blocks of another state");
    put(&w, &one, "l", &junk);
    refused("fritz", "the notes of another state");
    // cut short
    std::fs::write(w.dir.path().join("changed"), &bytes[..bytes.len() - 40]).unwrap();
    put(&w, &one, &block, &g(&["hash-object", "-w", "../changed"]));
    refused("dora", "block");

    // an older state, offered to somebody who has seen a newer one
    anna.write("one/a.txt", "newer\n");
    anna.run("cflk", &["save"]);
    g(&["update-ref", &format!("refs/heads/cflk/{one}"), &first]);
    let said = anna.fails("git", &["-C", "one", "pull"]);
    assert!(said.contains("an older state"), "{said}");
    // or none at all: it is not silently created anew
    g(&["update-ref", "-d", &format!("refs/heads/cflk/{one}")]);
    anna.write("one/a.txt", "newest\n");
    assert!(anna
        .fails("cflk", &["save"])
        .contains("no longer has the locked blocks"));
    assert_eq!(anna.read("one/a.txt"), "newest\n");
}

#[test]
fn a_link_in_the_repository_does_not_lead_the_open_files_away() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("law/court/a.txt", "one\n");
    anna.run("cflk", &["lock", "law/court"]);
    let evil = w.person("evil");
    std::os::unix::fs::symlink(w.dir.path(), evil.repo.join("law")).unwrap();
    evil.run("git", &["add", "law"]);
    evil.run("git", &["commit", "-qm", "link"]);
    evil.run("git", &["push", "-q", "origin", "HEAD:main"]);
    let ben = w.person("ben");
    assert!(ben
        .fails("cflk", &["open"])
        .contains("a link lies on the way"));
    assert!(!w.dir.path().join("court").exists());
}

#[test]
fn an_ignore_file_that_brings_the_folder_back_is_reported() {
    let w = World::new();
    let anna = w.person("anna");
    anna.write(".gitignore", "!pass.txt\n");
    anna.begin();
    anna.write("pass.txt", "x\n");
    assert!(anna.run("cflk", &["lock", "pass.txt"]).contains("WARNING"));
}

#[test]
fn the_emergency_key_opens_everything_without_the_key_server() {
    let w = World::new();
    let anna = w.person("anna");
    anna.begin();
    anna.write("law/a.txt", "one\n");
    anna.write("law/inner/b.txt", "two\n");
    anna.run("cflk", &["lock", "law/inner"]);
    anna.run("cflk", &["lock", "law"]);
    anna.write("law/a.txt", "one, changed\n");
    anna.run("cflk", &["save"]);
    let id = anna.id("law");
    w.keys.lock().unwrap().off = true;
    let asked = w.keys.lock().unwrap().asked;

    // with the program
    let key = w.dir.path().join("emergency");
    let mut ben = w.person("ben");
    ben.more = vec![("CFLK_EMERGENCY_FILE".into(), key.display().to_string())];
    ben.run("cflk", &["open"]);
    assert_eq!(
        (ben.read("law/a.txt"), ben.read("law/inner/b.txt")),
        ("one, changed\n".into(), "two\n".into())
    );
    assert_eq!(w.keys.lock().unwrap().asked, asked);

    // without the program: `age -d` on the head and on the blocks in the order of its list, each into `git index-pack`
    let ids = cflk::seal::emergency_identities(&std::fs::read_to_string(&key).unwrap()).unwrap();
    let open = |what: &str| {
        let mut out = Vec::new();
        let locked = w.all_of(&format!("refs/heads/cflk/{id}:{what}"));
        age::Decryptor::new(&locked[..])
            .unwrap()
            .decrypt(ids.iter().map(|i| i as &dyn age::Identity))
            .unwrap()
            .read_to_end(&mut out)
            .unwrap();
        out
    };
    let head: serde_json::Value = serde_json::from_slice(&open("h")).unwrap();
    assert_eq!(head["place"], "law");
    w.git(&["init", "-q", "--bare", "back.git"]);
    for b in head["blocks"].as_array().unwrap() {
        std::fs::write(
            w.dir.path().join("pack"),
            open(&format!("b/{}.0", b["name"].as_str().unwrap())),
        )
        .unwrap();
        let s = std::process::Command::new("git")
            .args(["-C", "back.git", "index-pack", "--stdin", "--fix-thin"])
            .current_dir(w.dir.path())
            .stdin(std::fs::File::open(w.dir.path().join("pack")).unwrap())
            .output()
            .unwrap();
        good(s, &["index-pack"]);
    }
    assert_eq!(
        w.git(&[
            "-C",
            "back.git",
            "show",
            &format!(
                "{}:a.txt",
                head["refs"]["refs/heads/main"].as_str().unwrap()
            )
        ]),
        "one, changed\n"
    );
}

/// It need not be called `origin`: somebody has renamed it, and later the old home of the repository stays beside the new one.
#[test]
fn the_forge_may_have_any_name() {
    let w = World::new();
    let (anna, ben) = (w.person("anna"), w.person("ben"));
    anna.begin();
    anna.write("law/a.txt", "one\n");
    anna.run("cflk", &["lock", "law"]);
    ben.run("cflk", &["open"]);
    let arrives = |text: &str| {
        anna.write("law/a.txt", text);
        anna.run("cflk", &["save"]);
        ben.run("cflk", &["open"]);
        assert_eq!(ben.read("law/a.txt"), text);
    };
    anna.run("git", &["remote", "rename", "origin", "forge"]);
    arrives("two\n");
    let old = "https://example.invalid/old.git";
    anna.run("git", &["remote", "add", "old", old]);
    anna.write("law/a.txt", "not sent\n");
    let said = anna.fails("cflk", &["save"]);
    assert!(said.contains("`git config cflk.remote <name>`"), "{said}");
    anna.run("git", &["config", "cflk.remote", "forge"]);
    arrives("three\n");
    // the other way round: the new one is called as the old one was
    anna.run("git", &["config", "--unset", "cflk.remote"]);
    anna.run("git", &["remote", "rename", "forge", "origin"]);
    arrives("four\n");
    // and a repository that has none yet
    for r in ["origin", "old"] {
        anna.run("git", &["remote", "remove", r]);
    }
    anna.write("tax/a.txt", "one\n");
    let said = anna.fails("cflk", &["lock", "tax"]);
    assert!(said.contains("no forge yet"), "{said}");
    let forge = w.forge().display().to_string();
    anna.run("git", &["remote", "add", "origin", &forge]);
    anna.run("cflk", &["lock", "tax"]);
    ben.run("cflk", &["open"]);
    assert_eq!(ben.read("tax/a.txt"), "one\n");
}
