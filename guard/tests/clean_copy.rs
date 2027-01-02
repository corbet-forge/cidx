// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! `clean-copy`: a public `cln-<name>` beside its private `<name>`, each case one thing that may not get out.

mod common;
use common::*;
use std::fs;
use std::path::PathBuf;

const RULES: &str =
    "folders = [\".\", \"src\", \"works\"]\ntypes = [\"rs\", \"md\", \"toml\"]\nworks = [\"works\"]\n";
const SENTENCE: &str = "She speaks slowly, as if every word had to cross a river first.";

const HOUSE_LICENCE: &str = "| tool | `LGPL-3.0-only WITH LGPL-3.0-linking-exception` | agreed with nobody but the two of us at the river |\n";

struct Pair {
    forge: Forge,
    private: PathBuf,
}

/// The private repository `tool` with one work and one house note; `repo` of the kit takes the place of the public one.
fn pair() -> Pair {
    let mut forge = Forge::new();
    let org = forge.bare.parent().unwrap().to_path_buf();
    let public = org.join("cln-tool.git");
    fs::rename(&forge.bare, &public).unwrap();
    forge.bare = public;
    let source = forge.tmp.path().join("private");
    for (path, text) in [
        ("clean.toml", RULES),
        ("clean-names-ok.txt", "cover\nvoice\n"),
        ("src/lib.rs", "pub fn speak() {}\n"),
        ("works/README.md", "One folder per voice.\n"),
        ("works/ada-lind/voice.toml", SENTENCE),
        ("works/ada-lind/cover.md", "x\n"),
        ("house/README.md", "What the house decided and why.\n"),
        (".ci/speak.sh", "true\n"),
        (
            "house/why-we-left.md",
            "The reason nobody outside should ever read about.\n",
        ),
    ] {
        let file = source.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }
    git(&source, &["init", "-q", "-b", "main"]);
    git(&source, &["add", "-A"]);
    git(&source, &["commit", "-q", "-m", "all"]);
    let private = org.join("tool.git");
    let (from, to) = (source.to_str().unwrap(), private.to_str().unwrap());
    git(&org, &["clone", "-q", "--bare", from, to]);
    Pair { forge, private }
}

impl Pair {
    fn push(&self, message: &str, files: &[(&str, &str)]) -> Outcome {
        let c = self.forge.commit(&self.forge.base, message, files);
        self.forge.hook("clean-copy", &c, "refs/heads/main")
    }

    fn refused(&self, files: &[(&str, &str)], says: &str) {
        let o = self.push("change", files);
        assert_eq!(o.code, 1, "{files:?} passed");
        assert!(o.stderr.contains(says), "{files:?}: {}", o.stderr);
        for private in ["ada", "lind", "left", "river", "nobody"] {
            let said = o.stderr.to_lowercase();
            assert!(
                !said.contains(private),
                "the refusal says {private}: {said}"
            );
        }
    }
}

#[test]
fn the_tools_pass_and_any_other_repository_is_not_judged() {
    let p = pair();
    let tools = [
        ("src/lib.rs", "pub fn speak() {}"),
        ("clean.toml", RULES),
        ("works/README.md", "One folder per voice."),
        (
            "README.md",
            "The readme: speak.sh reads it, lib.rs draws the cover.",
        ),
    ];
    let o = p.push("the tools", &tools);
    assert_eq!(o.code, 0, "{}", o.stderr);
    let plain = Forge::new();
    let c = plain.commit(&plain.base, "x", &[("anything.png", "x")]);
    assert_eq!(plain.hook("clean-copy", &c, "refs/heads/main").code, 0);
}

#[test]
fn a_path_the_rules_do_not_name_is_refused() {
    let p = pair();
    p.refused(&[("docs/a.md", "x")], "docs/a.md: its folder is not one of");
    p.refused(&[("src/a.png", "x")], "src/a.png: its type is not one of");
    p.refused(&[("works/bo.toml", "x")], "a works folder stays empty here");
    p.refused(&[("clean-names-ok.txt", "x")], "private repository only");
}

#[test]
fn private_content_in_an_allowed_file_is_refused() {
    let p = pair();
    let copied = format!("// {}\n    {SENTENCE}  ", "a test");
    p.refused(
        &[("src/a.rs", &copied)],
        "src/a.rs:2: a text of the private",
    );
    p.refused(
        &[("src/a.rs", "\nlet x = \"Ada_Lind\";")],
        "src/a.rs:2: a name of the private",
    );
    p.refused(&[("src/ada-lind.rs", "x")], "a name of the private");
    p.refused(
        &[("src/a.md", "See: Why we left")],
        "src/a.md:1: a name of the private",
    );
    p.refused(&[("src/a.md", "A\0d\0a\0")], "src/a.md: not a UTF-8 text");
    // `commit` ends each file with one line end, as the work itself has it here
    p.refused(&[("src/b.md", "x")], "the same file is or was private");
}

#[test]
fn a_message_or_an_earlier_commit_does_not_carry_it_out() {
    let p = pair();
    let o = p.push("Adds Ada Lind", &[("src/a.rs", "x")]);
    assert!(
        o.code == 1 && o.stderr.contains("line 1 of its message"),
        "{}",
        o.stderr
    );
    let f = &p.forge;
    let first = f.commit(&f.base, "one", &[("src/a.rs", "// for ada lind")]);
    let second = f.commit(&first, "two", &[("src/a.rs", "// for nobody")]);
    let o = f.hook("clean-copy", &second, "refs/heads/main");
    assert!(
        o.code == 1 && o.stderr.contains("src/a.rs:1"),
        "{}",
        o.stderr
    );
}

#[test]
fn links_large_files_wikis_and_tags_are_judged_too() {
    let p = pair();
    let pointer = "version https://git-lfs.github.com/spec/v1\noid sha256:00\nsize 1";
    p.refused(&[("src/a.md", pointer)], "src/a.md: a file in Git LFS");
    let f = &p.forge;
    git(&f.work, &["reset", "-q", "--hard", &f.base]);
    std::os::unix::fs::symlink("/etc", f.work.join("link.md")).unwrap();
    git(&f.work, &["add", "-A"]);
    git(&f.work, &["commit", "-q", "-m", "link"]);
    let c = git(&f.work, &["rev-parse", "HEAD"]);
    f.objects(&c);
    let o = f.hook("clean-copy", &c, "refs/heads/main");
    assert!(
        o.stderr.contains("link.md: a symbolic link"),
        "{}",
        o.stderr
    );
    let c = f.commit(&f.base, "x", &[("src/a.rs", "x")]);
    git(&f.work, &["tag", "-a", "v1", "-m", "for Ada Lind", &c]);
    let tag = git(&f.work, &["rev-parse", "v1"]);
    f.objects(&tag);
    let o = f.hook("clean-copy", &tag, "refs/tags/v1");
    assert!(
        o.code == 1 && o.stderr.contains("the tag's text"),
        "{}",
        o.stderr
    );
}

#[test]
fn without_a_readable_twin_nothing_is_public() {
    let p = pair();
    let hidden = p.private.with_extension("gone");
    fs::rename(&p.private, &hidden).unwrap();
    let o = p.push("x", &[("src/a.rs", "x")]);
    assert!(
        o.code == 1 && o.stderr.contains("no private repository"),
        "{}",
        o.stderr
    );
    for rules in ["folders = [\".\"]\n", "folders = 1\n", "not toml"] {
        let source = p.forge.tmp.path().join("private");
        fs::write(source.join("clean.toml"), rules).unwrap();
        git(&source, &["commit", "-qam", "rules"]);
        let _ = fs::remove_dir_all(&p.private);
        let (from, to) = (source.to_str().unwrap(), p.private.to_str().unwrap());
        git(&source, &["clone", "-q", "--bare", from, to]);
        let o = p.push("x", &[("src/a.rs", "x")]);
        assert!(
            o.code == 1 && o.stderr.contains("clean.toml"),
            "{rules}: {}",
            o.stderr
        );
    }
}

#[test]
fn a_whole_repository_is_judged_by_hand() {
    let p = pair();
    let f = &p.forge;
    let judge = |rev: &str| {
        let twin = p.private.to_str().unwrap();
        let args = [
            "clean-copy",
            "--twin",
            twin,
            "--repo",
            f.work.to_str().unwrap(),
            rev,
        ];
        std::process::Command::new(bin())
            .args(args)
            .gated_output()
            .unwrap()
    };
    let clean = f.commit(&f.base, "x", &[("src/a.rs", "fn a() {}")]);
    // the kit's first commit holds a file `README` without an ending
    assert_eq!(judge(&clean).status.code(), Some(1));
    git(&f.work, &["checkout", "-q", "--orphan", "fresh"]);
    git(&f.work, &["rm", "-q", "--cached", "README"]);
    git(&f.work, &["commit", "-q", "-m", "fresh"]);
    let o = judge("fresh");
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(String::from_utf8_lossy(&o.stdout).contains("1 commits judged"));
    let named = f.commit(&f.base, "x", &[("src/a.rs", "// ada lind")]);
    let args = [
        "clean-copy",
        "--show",
        "--twin",
        p.private.to_str().unwrap(),
        &named,
    ];
    let mut shown = std::process::Command::new(bin());
    let o = shown
        .args(args)
        .current_dir(&f.work)
        .gated_output()
        .unwrap();
    let said = String::from_utf8_lossy(&o.stderr);
    assert!(
        said.contains("src/a.rs:1: a name of the private repository (ada lind)"),
        "{said}"
    );
}

/// Ways around an earlier version of the check, found by an attack on it (2026-12-28).
#[test]
fn disguised_private_content_is_refused() {
    let p = pair();
    let quoted = format!("let x = \"{SENTENCE}\";");
    let wrapped = SENTENCE.replace(" word", "\n    word");
    p.refused(
        &[("src/a.rs", &quoted)],
        "src/a.rs:1: a text of the private",
    );
    p.refused(
        &[("src/a.md", &wrapped)],
        "src/a.md:1: a text of the private",
    );
    p.refused(
        &[("src/a.md", "one\rAda\nLind")],
        "src/a.md:1: a name of the private",
    );
    p.refused(&[("src/a.md", "A\u{301}da Lind")], "a name of the private");
    p.refused(&[("src/a.md", "\u{4}0\u{4}")], "not a UTF-8 text");
    p.refused(
        &[("works/bo/README.md", "x")],
        "a works folder stays empty here",
    );
    let o = p.push("Ada\nLind", &[("src/a.rs", "fn a() {}")]);
    assert_eq!(o.code, 1);
}

/// Gives the private repository these rules, and `files` with them.
fn with_rules(p: &Pair, rules: &str, files: &[(&str, &[u8])]) {
    let source = p.forge.tmp.path().join("private");
    for (path, bytes) in [&[("clean.toml", rules.as_bytes())], files].concat() {
        fs::create_dir_all(source.join(path).parent().unwrap()).unwrap();
        fs::write(source.join(path), bytes).unwrap();
    }
    git(&source, &["add", "-A"]);
    git(&source, &["commit", "-qm", "rules"]);
    let to = p.private.to_str().unwrap();
    git(&source, &["push", "-q", to, "main"]);
}

/// A repository may hold no works at all. It says so; leaving the list out says nothing and is refused.
#[test]
fn an_empty_list_of_works_is_an_answer_and_a_missing_one_is_not() {
    let rules = "folders = [\".\", \"src\"]\ntypes = [\"rs\", \"md\", \"toml\"]\n";
    let p = pair();
    with_rules(&p, &format!("{rules}works = []\n"), &[]);
    let o = p.push("x", &[("src/a.rs", "pub fn ask() {}\n")]);
    assert_eq!(o.code, 0, "{}", o.stderr);
    // the folder that held works is now one the rules do not name, and its name is private too
    p.refused(
        &[("works/README.md", "x")],
        "a name of the private repository",
    );
    p.refused(
        &[("src/a.rs", SENTENCE)],
        "src/a.rs:1: a text of the private",
    );
    p.refused(
        &[(
            "src/a.rs",
            "pub fn ask() {}\nThe reason nobody outside should ever read about.",
        )],
        "src/a.rs:2: a text of the private",
    );
    for list in ["", "works = [\"\"]\n", "works = [1]\n", "works = \"\"\n"] {
        let p = pair();
        with_rules(&p, &format!("{rules}{list}"), &[]);
        p.refused(&[("src/a.rs", "x")], "needs `works`");
    }
    for key in ["folders", "types"] {
        let p = pair();
        let none = RULES.lines().map(|l| match l.starts_with(key) {
            true => format!("{key} = []\n"),
            false => format!("{l}\n"),
        });
        with_rules(&p, &none.collect::<String>(), &[]);
        p.refused(&[("src/a.rs", "x")], &format!("needs `{key}`"));
    }
}

/// What the private repository has in public places as well, or in every repository, is no secret.
#[test]
fn common_ground_is_not_private() {
    let p = pair();
    let licence = "// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception";
    let source = p.forge.tmp.path().join("private");
    for (path, text) in [
        ("house/speak.sh", licence),
        ("house/styles/speak.md", "x"),
        ("src/styles.rs", licence),
        (".gitkeep", ""),
        ("works/dr.moon/a.md", "The moon.\n"),
        ("works/register.md", HOUSE_LICENCE),
    ] {
        fs::create_dir_all(source.join(path).parent().unwrap()).unwrap();
        fs::write(source.join(path), text).unwrap();
    }
    git(&source, &["add", "-A"]);
    git(&source, &["commit", "-qm", "more"]);
    git(
        &source,
        &["push", "-q", p.private.to_str().unwrap(), "main"],
    );
    let text = format!("{licence}\n// styles by dr who");
    let house = [
        ("LICENSE.md", include_str!("../house/LICENSE.md")),
        ("REUSE.toml", include_str!("../house/REUSE.toml")),
    ];
    let files = [&house[..], &[("src/a.rs", &text), ("works/.gitkeep", "")]].concat();
    let o = p.push("x", &files);
    assert_eq!(o.code, 0, "{}", o.stderr);
    // the rest of the private line that names the licence stays private
    p.refused(
        &[(
            "src/a.rs",
            "agreed with nobody but the two of us at the river",
        )],
        "src/a.rs:1: a text of the private",
    );
    p.refused(
        &[("src/a.rs", "// Dr. Moon")],
        "src/a.rs:1: a name of the private",
    );
}
