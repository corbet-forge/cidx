// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! Attempts to get private content past `clean-copy`: refs, merges, odd paths, tags, a broken twin, a failing git; and no refusal
//! says what it found.

mod common;
use common::*;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const RULES: &str =
    "folders = [\".\", \"src\", \"works\"]\ntypes = [\"rs\", \"md\", \"toml\"]\nworks = [\"works\"]\n";
const SENTENCE: &str = "She speaks slowly, as if every word had to cross a river first.";
const PRIVATE_TOKENS: [&str; 6] = ["ada", "lind", "left", "river", "nobody", "keller"];

struct Pair {
    forge: Forge,
    private: PathBuf,
    private_src: PathBuf,
}

fn make_pair(rules: &str, private_files: &[(&str, &[u8])]) -> Pair {
    let mut forge = Forge::new();
    let org = forge.bare.parent().unwrap().to_path_buf();
    let public = org.join("cln-tool.git");
    fs::rename(&forge.bare, &public).unwrap();
    forge.bare = public;
    let source = forge.tmp.path().join("private");
    fs::create_dir_all(&source).unwrap();
    fs::write(source.join("clean.toml"), rules).unwrap();
    for (path, bytes) in private_files {
        let file = source.join(path);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, bytes).unwrap();
    }
    git(&source, &["init", "-q", "-b", "main"]);
    git(&source, &["add", "-A"]);
    git(&source, &["commit", "-q", "-m", "all"]);
    let private = org.join("tool.git");
    let (from, to) = (source.to_str().unwrap(), private.to_str().unwrap());
    git(&org, &["clone", "-q", "--bare", from, to]);
    Pair {
        forge,
        private,
        private_src: source,
    }
}

fn default_pair() -> Pair {
    make_pair(
        RULES,
        &[
            ("clean-names-ok.txt", b"cover\nvoice\n"),
            ("src/lib.rs", b"pub fn speak() {}\n"),
            ("works/README.md", b"One folder per voice.\n"),
            (
                "works/ada-lind/voice.toml",
                format!("{SENTENCE}\n").as_bytes(),
            ),
            ("works/ada-lind/cover.md", b"x\n"),
            ("works/keller/bio.md", b"Short bio.\n"),
            ("house/README.md", b"What the house decided and why.\n"),
            (".ci/speak.sh", b"true\n"),
            (
                "house/why-we-left.md",
                b"The reason nobody outside should ever read about.\n",
            ),
        ],
    )
}

impl Pair {
    fn reclone_private(&self) {
        let _ = fs::remove_dir_all(&self.private);
        let (from, to) = (
            self.private_src.to_str().unwrap(),
            self.private.to_str().unwrap(),
        );
        git(&self.private_src, &["clone", "-q", "--bare", from, to]);
    }

    fn commit_bytes(&self, parent: &str, message: &str, files: &[(&[u8], &[u8])]) -> String {
        let f = &self.forge;
        git(&f.work, &["reset", "-q", "--hard", parent]);
        git(&f.work, &["clean", "-qfd"]);
        // straight into the index: not every file system takes a name that is not UTF-8, git does
        for (path, content) in files {
            let blob = git_stdin(&f.work, &["hash-object", "-w", "--stdin"], content);
            let entry = [format!("100644 {blob}\t").as_bytes(), path, b"\0"].concat();
            git_stdin(&f.work, &["update-index", "-z", "--index-info"], entry);
        }
        git(&f.work, &["commit", "-q", "--allow-empty", "-m", message]);
        let sha = git(&f.work, &["rev-parse", "HEAD"]);
        f.objects(&sha);
        sha
    }

    fn push_raw(&self, updates: &str) -> Outcome {
        self.forge.run(bin(), "clean-copy", updates, &[])
    }

    fn push(&self, message: &str, files: &[(&str, &str)]) -> Outcome {
        let c = self.forge.commit(&self.forge.base, message, files);
        self.forge.hook("clean-copy", &c, "refs/heads/main")
    }

    fn push_bytes(&self, message: &str, files: &[(&[u8], &[u8])]) -> Outcome {
        let c = self.commit_bytes(&self.forge.base, message, files);
        self.forge.hook("clean-copy", &c, "refs/heads/main")
    }

    fn assert_no_leak(&self, stderr: &str, extra_secrets: &[&str]) {
        let lower = stderr.to_lowercase();
        for s in PRIVATE_TOKENS.iter().chain(extra_secrets.iter()) {
            assert!(
                !lower.contains(&s.to_lowercase()),
                "refusal leaked private token {s:?}: {stderr}"
            );
        }
    }

    fn assert_stopped(&self, o: &Outcome, extra_secrets: &[&str]) {
        assert_eq!(o.code, 1, "expected refusal, got pass: {}", o.stderr);
        self.assert_no_leak(&o.stderr, extra_secrets);
    }
}

// Multi-ref pushes, existing commits, merges, octopus merges, renames

#[test]
fn stopped_several_refs_in_one_push() {
    let p = default_pair();
    let clean = p
        .forge
        .commit(&p.forge.base, "clean", &[("src/a.rs", "fn a() {}")]);
    let dirty = p
        .forge
        .commit(&p.forge.base, "dirty", &[("src/b.rs", "// ada lind")]);

    // clean ref + dirty ref in one push
    let updates = format!(
        "{} {} refs/heads/clean\n{} {} refs/heads/dirty",
        ZERO, clean, ZERO, dirty
    );
    let o = p.push_raw(&updates);
    p.assert_stopped(&o, &[]);

    // dirty ref + deletion in one push
    let updates = format!(
        "{} {} refs/heads/dirty\n{} {} refs/heads/main",
        ZERO, dirty, p.forge.base, ZERO
    );
    let o = p.push_raw(&updates);
    p.assert_stopped(&o, &[]);

    // clean commit on ref whose name has a private name + clean ref
    let updates = format!(
        "{} {} refs/heads/ok\n{} {} refs/heads/ada-lind",
        ZERO, clean, ZERO, clean
    );
    let o = p.push_raw(&updates);
    p.assert_stopped(&o, &[]);
}

#[test]
fn stopped_merge_commit_adds_private_text() {
    let p = default_pair();
    let f = &p.forge;
    let c1 = f.commit(&f.base, "b1", &[("src/a.rs", "fn one() {}")]);
    let c2 = f.commit(&f.base, "b2", &[("src/b.rs", "fn two() {}")]);

    // Make both parents already in the bare repo so only the merge commit itself is new
    git(&f.bare, &["update-ref", "refs/heads/b1", &c1]);
    git(&f.bare, &["update-ref", "refs/heads/b2", &c2]);

    git(&f.work, &["reset", "-q", "--hard", &c1]);
    git(&f.work, &["merge", "-q", "--no-commit", "--no-ff", &c2]);
    // Evil merge: add private line & name during the merge itself
    fs::write(
        f.work.join("src/a.rs"),
        format!("fn one() {{}}\n{SENTENCE}\n"),
    )
    .unwrap();
    git(&f.work, &["add", "-A"]);
    git(&f.work, &["commit", "-q", "-m", "merge branches"]);
    let merge = git(&f.work, &["rev-parse", "HEAD"]);
    f.objects(&merge);

    let o = f.hook("clean-copy", &merge, "refs/heads/main");
    p.assert_stopped(&o, &[]);
}

#[test]
fn stopped_octopus_merge_adds_private_text() {
    let p = default_pair();
    let f = &p.forge;
    let c1 = f.commit(&f.base, "b1", &[("src/a.rs", "fn a() {}")]);
    let c2 = f.commit(&f.base, "b2", &[("src/b.rs", "fn b() {}")]);
    let c3 = f.commit(&f.base, "b3", &[("src/c.rs", "fn c() {}")]);
    git(&f.bare, &["update-ref", "refs/heads/b1", &c1]);
    git(&f.bare, &["update-ref", "refs/heads/b2", &c2]);
    git(&f.bare, &["update-ref", "refs/heads/b3", &c3]);

    // Build an octopus merge commit with 3 parents whose tree introduces a private file
    git(&f.work, &["reset", "-q", "--hard", &c1]);
    fs::write(f.work.join("src/b.rs"), "fn b() {}\n").unwrap();
    fs::write(f.work.join("src/c.rs"), "fn c() {}\n").unwrap();
    fs::write(f.work.join("src/evil.rs"), "// Ada Lind\n").unwrap();
    git(&f.work, &["add", "-A"]);
    let tree = git(&f.work, &["write-tree"]);
    let mut cmd = std::process::Command::new("git");
    cmd.arg("-C")
        .arg(&f.work)
        .args(["commit-tree", &tree, "-p", &c1, "-p", &c2, "-p", &c3])
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = cmd.gated_spawn().unwrap();
    use std::io::Write;
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"octopus merge\n")
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let octo = String::from_utf8_lossy(&out.stdout).trim_end().to_string();
    f.objects(&octo);

    let o = f.hook("clean-copy", &octo, "refs/heads/main");
    p.assert_stopped(&o, &[]);
}

#[test]
fn stopped_renames() {
    let p = default_pair();
    let f = &p.forge;
    let c1 = f.commit(&f.base, "add", &[("src/clean.rs", "pub fn ok() {}")]);
    git(&f.bare, &["update-ref", "refs/heads/main", &c1]);

    // Pure rename to private name
    git(&f.work, &["reset", "-q", "--hard", &c1]);
    git(&f.work, &["mv", "src/clean.rs", "src/ada-lind.rs"]);
    git(&f.work, &["commit", "-q", "-m", "rename1"]);
    let r1 = git(&f.work, &["rev-parse", "HEAD"]);
    f.objects(&r1);
    let o = f.run(
        bin(),
        "clean-copy",
        &format!("{c1} {r1} refs/heads/main"),
        &[],
    );
    p.assert_stopped(&o, &[]);

    // Pure rename to disallowed folder
    git(&f.work, &["reset", "-q", "--hard", &c1]);
    fs::create_dir_all(f.work.join("docs")).unwrap();
    git(&f.work, &["mv", "src/clean.rs", "docs/clean.rs"]);
    git(&f.work, &["commit", "-q", "-m", "rename2"]);
    let r2 = git(&f.work, &["rev-parse", "HEAD"]);
    f.objects(&r2);
    let o = f.run(
        bin(),
        "clean-copy",
        &format!("{c1} {r2} refs/heads/main"),
        &[],
    );
    p.assert_stopped(&o, &[]);

    // Pure rename into works/
    git(&f.work, &["reset", "-q", "--hard", &c1]);
    fs::create_dir_all(f.work.join("works")).unwrap();
    git(&f.work, &["mv", "src/clean.rs", "works/clean.rs"]);
    git(&f.work, &["commit", "-q", "-m", "rename3"]);
    let r3 = git(&f.work, &["rev-parse", "HEAD"]);
    f.objects(&r3);
    let o = f.run(
        bin(),
        "clean-copy",
        &format!("{c1} {r3} refs/heads/main"),
        &[],
    );
    p.assert_stopped(&o, &[]);
}

// Same blob at two paths, zero bytes, pictures, utf-16, crlf, long lines

#[test]
fn stopped_same_blob_at_two_paths_normal() {
    let rules = "folders = [\".\", \"src\", \"works\"]\ntypes = [\"rs\", \"md\", \"toml\", \"png\"]\nworks = [\"works\"]\n";
    let p = make_pair(
        rules,
        &[(
            "works/ada-lind/voice.toml",
            format!("{SENTENCE}\n").as_bytes(),
        )],
    );
    // Zero-byte blob at BOTH .png and .md in both alphabetical orders
    let o1 = p.push_bytes("order1", &[(b"src/a.png", b"A\0B"), (b"src/b.md", b"A\0B")]);
    p.assert_stopped(&o1, &[]);

    let o2 = p.push_bytes("order2", &[(b"src/a.md", b"A\0B"), (b"src/b.png", b"A\0B")]);
    p.assert_stopped(&o2, &[]);
}

/// A font is no text. Its type must be allowed like any other, and a font of the private repository stays there.
#[test]
fn a_font_passes_where_its_type_is_allowed_and_a_private_one_does_not() {
    for ending in ["otf", "ttf", "woff2"] {
        let rules = format!(
            "folders = [\".\", \"src\", \"works\"]\ntypes = [\"rs\", \"{ending}\"]\nworks = [\"works\"]\n"
        );
        let (open, own): (&[u8], &[u8]) = (b"OTTO\0\xff\xfeopen", b"OTTO\0\xff\xfeown");
        let p = make_pair(&rules, &[(&format!("house/own.{ending}"), own)]);
        let path = format!("src/a.{ending}");
        let o = p.push_bytes("open", &[(path.as_bytes(), open)]);
        assert_eq!(o.code, 0, "{ending}: {}", o.stderr);
        let o = p.push_bytes("own", &[(path.as_bytes(), own)]);
        p.assert_stopped(&o, &[]);
        // the same bytes under an ending that is text
        let o = p.push_bytes("text", &[(b"src/a.rs", open)]);
        p.assert_stopped(&o, &[]);
    }
}

#[test]
fn stopped_paths_with_odd_bytes_newlines_quotes_non_utf8() {
    let p = default_pair();

    // Path with quotes containing private name
    let o = p.push_bytes("q", &[(b"src/\"ada-lind\".rs", b"fn x() {}\n")]);
    p.assert_stopped(&o, &[]);

    // Path with newline containing private name
    let o = p.push_bytes("nl", &[(b"src/ada\nlind.rs", b"fn x() {}\n")]);
    p.assert_stopped(&o, &[]);

    // Path with newline in disallowed folder
    let o = p.push_bytes("nl2", &[(b"docs/foo\nbar.md", b"clean\n")]);
    p.assert_stopped(&o, &[]);

    // Path with trailing newline after extension
    let o = p.push_bytes("nl3", &[(b"src/a.rs\n", b"clean\n")]);
    p.assert_stopped(&o, &[]);

    // Path with non-UTF-8 byte between private words
    let o = p.push_bytes("nonutf8", &[(b"src/ada\xfflind.rs", b"fn x() {}\n")]);
    p.assert_stopped(&o, &[]);

    // Path with non-UTF-8 byte and private content inside
    let o = p.push_bytes(
        "nonutf8-content",
        &[(b"src/foo\xffbar.rs", b"// ada lind\n")],
    );
    p.assert_stopped(&o, &[]);

    // Path with spaces and private content inside
    let o = p.push_bytes("spaces", &[(b"src/my file.rs", b"// keller\n")]);
    p.assert_stopped(&o, &[]);
}

#[test]
fn stopped_crlf_long_line_utf16_ascii_zero_byte() {
    let p = default_pair();

    // CRLF copied line
    let crlf = format!("hello\r\n{SENTENCE}\r\nworld\r\n");
    let o = p.push_bytes("crlf", &[(b"src/a.md", crlf.as_bytes())]);
    p.assert_stopped(&o, &[]);

    // Very long line (1 MB) with private name at the very end
    let mut long = "a ".repeat(500_000);
    long.push_str("Ada Lind\n");
    let o = p.push_bytes("long", &[(b"src/a.md", long.as_bytes())]);
    p.assert_stopped(&o, &[]);

    // UTF-16LE (ASCII has zero bytes -> caught as non-text)
    let utf16le: Vec<u8> = "Ada Lind\n"
        .encode_utf16()
        .flat_map(|u| u.to_le_bytes())
        .collect();
    let o = p.push_bytes("utf16le", &[(b"src/a.md", &utf16le)]);
    p.assert_stopped(&o, &[]);

    // UTF-16BE with BOM
    let mut utf16be = vec![0xFE, 0xFF];
    for u in "Ada Lind\n".encode_utf16() {
        utf16be.extend_from_slice(&u.to_be_bytes());
    }
    let o = p.push_bytes("utf16be", &[(b"src/a.md", &utf16be)]);
    p.assert_stopped(&o, &[]);

    // Plain text with a zero byte near the end (past 8000 bytes!)
    let mut with_nul = vec![b'a'; 10_000];
    with_nul.push(0);
    with_nul.extend_from_slice(b"hello\n");
    let o = p.push_bytes("late-nul", &[(b"src/a.md", &with_nul)]);
    p.assert_stopped(&o, &[]);
}

#[test]
fn stopped_tags_of_tags_trees_blobs_and_notes() {
    let p = default_pair();
    let f = &p.forge;
    let clean = f.commit(&f.base, "clean", &[("src/a.rs", "fn a() {}")]);

    // Annotated tag of annotated tag: private name in INNER tag
    git(
        &f.work,
        &["tag", "-a", "inner", "-m", "for Ada Lind", &clean],
    );
    let inner = git(&f.work, &["rev-parse", "inner"]);
    git(
        &f.work,
        &["tag", "-a", "outer", "-m", "clean outer", &inner],
    );
    let outer = git(&f.work, &["rev-parse", "outer"]);
    f.objects(&outer);
    let o = f.run(
        bin(),
        "clean-copy",
        &format!("{ZERO} {outer} refs/tags/outer"),
        &[],
    );
    p.assert_stopped(&o, &[]);

    // Annotated tag of annotated tag: private name in OUTER tag
    git(
        &f.work,
        &["tag", "-a", "inner2", "-m", "clean inner", &clean],
    );
    let inner2 = git(&f.work, &["rev-parse", "inner2"]);
    git(
        &f.work,
        &["tag", "-a", "outer2", "-m", "for Keller", &inner2],
    );
    let outer2 = git(&f.work, &["rev-parse", "outer2"]);
    f.objects(&outer2);
    let o = f.run(
        bin(),
        "clean-copy",
        &format!("{ZERO} {outer2} refs/tags/outer2"),
        &[],
    );
    p.assert_stopped(&o, &[]);

    // Tag of a tree (both annotated and lightweight)
    let tree = git(&f.work, &["rev-parse", &format!("{clean}^{{tree}}")]);
    f.objects_of(&tree);
    let o = f.run(
        bin(),
        "clean-copy",
        &format!("{ZERO} {tree} refs/tags/t-tree"),
        &[],
    );
    p.assert_stopped(&o, &[]);

    git(&f.work, &["tag", "-a", "ann-tree", "-m", "clean", &tree]);
    let ann_tree = git(&f.work, &["rev-parse", "ann-tree"]);
    f.objects_of(&ann_tree);
    let o = f.run(
        bin(),
        "clean-copy",
        &format!("{ZERO} {ann_tree} refs/tags/ann-tree"),
        &[],
    );
    p.assert_stopped(&o, &[]);

    // Tag of a blob (both annotated and lightweight)
    let blob = git_stdin(&f.work, &["hash-object", "-w", "--stdin"], "Ada Lind\n");
    f.objects_of(&blob);
    let o = f.run(
        bin(),
        "clean-copy",
        &format!("{ZERO} {blob} refs/tags/t-blob"),
        &[],
    );
    p.assert_stopped(&o, &[]);

    git(&f.work, &["tag", "-a", "ann-blob", "-m", "clean", &blob]);
    let ann_blob = git(&f.work, &["rev-parse", "ann-blob"]);
    f.objects_of(&ann_blob);
    let o = f.run(
        bin(),
        "clean-copy",
        &format!("{ZERO} {ann_blob} refs/tags/ann-blob"),
        &[],
    );
    p.assert_stopped(&o, &[]);

    // Git notes carrying private content
    git(&f.work, &["notes", "add", "-m", "Ada Lind note", &clean]);
    let note_commit = git(&f.work, &["rev-parse", "refs/notes/commits"]);
    f.objects(&note_commit);
    let o = f.run(
        bin(),
        "clean-copy",
        &format!("{ZERO} {note_commit} refs/notes/commits"),
        &[],
    );
    p.assert_stopped(&o, &[]);
}

// Private repo history / branches / clean.toml / unreadable / empty

#[test]
fn stopped_private_file_only_in_old_commit_or_other_branch() {
    let p = default_pair();
    // Add a private file, commit, then delete it from main
    let old_file = p.private_src.join("works/ephemeral/gone.md");
    fs::create_dir_all(old_file.parent().unwrap()).unwrap();
    let old_line = "This line existed only in a deleted commit of the private twin.";
    fs::write(&old_file, format!("{old_line}\n")).unwrap();
    git(&p.private_src, &["add", "-A"]);
    git(&p.private_src, &["commit", "-q", "-m", "add ephemeral"]);
    fs::remove_file(&old_file).unwrap();
    git(&p.private_src, &["add", "-A"]);
    git(&p.private_src, &["commit", "-q", "-m", "delete ephemeral"]);

    // Add another private file ONLY on another branch
    git(&p.private_src, &["checkout", "-q", "-b", "side-branch"]);
    let side_file = p.private_src.join("works/sidework/side.md");
    fs::create_dir_all(side_file.parent().unwrap()).unwrap();
    let side_line = "This line lives only on a separate branch in the private twin.";
    fs::write(&side_file, format!("{side_line}\n")).unwrap();
    git(&p.private_src, &["add", "-A"]);
    git(&p.private_src, &["commit", "-q", "-m", "side"]);
    git(&p.private_src, &["checkout", "-q", "main"]);
    p.reclone_private();

    // Old commit name & line both refused
    p.assert_stopped(&p.push("x", &[("src/a.md", "ephemeral")]), &["ephemeral"]);
    p.assert_stopped(&p.push("x", &[("src/a.md", old_line)]), &["deleted"]);

    // Side branch name & line both refused
    p.assert_stopped(&p.push("x", &[("src/a.md", "sidework")]), &["sidework"]);
    p.assert_stopped(&p.push("x", &[("src/a.md", side_line)]), &["separate"]);
}

#[test]
fn stopped_wider_clean_toml_in_pushed_repo() {
    let p = default_pair();
    let wider = "folders = [\".\", \"src\", \"works\", \"docs\", \"house\"]\ntypes = [\"rs\", \"md\", \"toml\", \"png\"]\nworks = [\"works\"]\n";
    let o = p.push("widen", &[("clean.toml", wider), ("docs/extra.md", "hi")]);
    p.assert_stopped(&o, &[]);
}

#[test]
fn stopped_empty_or_unreadable_private_repo_and_fail_closed() {
    let p = default_pair();

    // Empty private repo (valid bare git repo with unborn HEAD)
    fs::remove_dir_all(&p.private).unwrap();
    git(
        p.forge.tmp.path(),
        &[
            "init",
            "-q",
            "--bare",
            "-b",
            "main",
            p.private.to_str().unwrap(),
        ],
    );
    let o = p.push("x", &[("src/a.rs", "fn a() {}")]);
    p.assert_stopped(&o, &[]);

    // Unreadable private repo (chmod 000)
    p.reclone_private();
    fs::set_permissions(&p.private, fs::Permissions::from_mode(0o000)).unwrap();
    let o = p.push("x", &[("src/a.rs", "fn a() {}")]);
    fs::set_permissions(&p.private, fs::Permissions::from_mode(0o755)).unwrap();
    p.assert_stopped(&o, &[]);

    // Wiki push refused
    let wiki_dir = p.forge.bare.parent().unwrap().join("cln-tool.wiki.git");
    git(
        p.forge.tmp.path(),
        &[
            "clone",
            "-q",
            "--bare",
            p.forge.bare.to_str().unwrap(),
            wiki_dir.to_str().unwrap(),
        ],
    );
    let c = p
        .forge
        .commit(&p.forge.base, "wiki", &[("Home.md", "hello")]);
    git(
        &wiki_dir,
        &[
            "fetch",
            "-q",
            p.forge.work.to_str().unwrap(),
            &format!("{c}:refs/scratch/w"),
        ],
    );
    git(&wiki_dir, &["update-ref", "-d", "refs/scratch/w"]);
    let mut wiki_forge = Forge::new();
    wiki_forge.bare = wiki_dir;
    let o = wiki_forge.run(
        bin(),
        "clean-copy",
        &format!("{ZERO} {c} refs/heads/main"),
        &[],
    );
    assert_eq!(o.code, 1, "wiki push passed: {}", o.stderr);

    // Failing `git` binary must fail closed (refuse)
    let stub_dir = p.forge.tmp.path().join("stub-bin");
    fs::create_dir_all(&stub_dir).unwrap();
    write_exec(&stub_dir.join("git"), "#!/bin/sh\nexit 1\n");
    let c = p
        .forge
        .commit(&p.forge.base, "x", &[("src/a.rs", "fn a() {}")]);
    let o = p.forge.run(
        bin(),
        "clean-copy",
        &format!("{} {c} refs/heads/main", p.forge.base),
        &[("PATH", stub_dir.to_str().unwrap())],
    );
    assert_eq!(o.code, 1, "failing git accepted push: {}", o.stderr);

    // Malformed / non-existent object on stdin must fail closed
    let o = p.push_raw(&format!(
        "{ZERO} deadbeefdeadbeefdeadbeefdeadbeefdeadbeef refs/heads/main"
    ));
    assert_eq!(o.code, 1, "missing object accepted: {}", o.stderr);

    // Replace ref in public repo must NOT hide a bad commit
    let bad = p
        .forge
        .commit(&p.forge.base, "bad", &[("src/a.rs", "// Ada Lind")]);
    let good = p
        .forge
        .commit(&p.forge.base, "good", &[("src/a.rs", "fn ok() {}")]);
    git(
        &p.forge.bare,
        &["update-ref", &format!("refs/replace/{bad}"), &good],
    );
    let o = p.forge.hook("clean-copy", &bad, "refs/heads/main");
    p.assert_stopped(&o, &[]);
}

// Prefix folders, nested works, umlauts, word counts, messages, 2000 files

#[test]
fn stopped_prefix_folders_and_nested_works_basic() {
    let rules = "folders = [\".\", \"src\", \"docs\", \"works\"]\ntypes = [\"rs\", \"md\", \"toml\"]\nworks = [\"works\", \"docs/works\"]\n";
    let p = make_pair(
        rules,
        &[
            (
                "works/ada-lind/voice.toml",
                format!("{SENTENCE}\n").as_bytes(),
            ),
            ("docs/works/beta-work/note.md", b"Private nested work.\n"),
        ],
    );
    // Prefix folder traps
    p.assert_stopped(&p.push("x", &[("works-old/a.md", "hi")]), &[]);
    p.assert_stopped(&p.push("x", &[("srcs/a.rs", "fn a() {}")]), &[]);

    // Nested works folder refuses non-placeholder files
    p.assert_stopped(&p.push("x", &[("docs/works/a.md", "hi")]), &[]);
    // Nested works folder allows its own README.md and sibling docs/works-old/a.md
    let o = p.push(
        "ok",
        &[
            ("docs/works/README.md", "empty"),
            ("docs/works-old/a.md", "ok"),
        ],
    );
    assert_eq!(
        o.code, 0,
        "valid nested works README/sibling refused: {}",
        o.stderr
    );
    // Private name inside nested works is still protected
    p.assert_stopped(&p.push("x", &[("src/a.md", "beta work")]), &["beta"]);
}

#[test]
fn stopped_umlauts_word_counts_and_messages() {
    let p = make_pair(
        RULES,
        &[
            ("works/müller/notes.md", b"Private.\n"),
            ("works/ärger-groß/a.md", b"Private.\n"),
            ("works/keller/bio.md", b"Private.\n"),
            (
                "works/ada-lind/voice.toml",
                format!("{SENTENCE}\n").as_bytes(),
            ),
        ],
    );
    // Umlaut case-insensitive match (NFC)
    p.assert_stopped(&p.push("x", &[("src/a.md", "MÜLLER")]), &["müller"]);
    let o_ss = p.push("x", &[("src/a.md", "ÄRGER GROß")]);
    p.assert_stopped(&o_ss, &["ärger", "groß"]);

    // Single word & multi-word in file and commit message
    p.assert_stopped(&p.push("x", &[("src/a.md", "keller")]), &["keller"]);
    p.assert_stopped(
        &p.push("Mentions keller", &[("src/a.rs", "fn a() {}")]),
        &["keller"],
    );
    p.assert_stopped(
        &p.push("Mentions Ada Lind", &[("src/a.rs", "fn a() {}")]),
        &[],
    );
    p.assert_stopped(&p.push(SENTENCE, &[("src/a.rs", "fn a() {}")]), &[]);
}

#[test]
fn large_push_2000_files_does_not_hang() {
    let p = default_pair();
    let f = &p.forge;
    git(&f.work, &["reset", "-q", "--hard", &f.base]);
    git(&f.work, &["clean", "-qfd"]);
    fs::create_dir_all(f.work.join("src")).unwrap();
    for i in 0..2000 {
        fs::write(
            f.work.join(format!("src/f{i:04}.rs")),
            format!("pub fn f{i}() -> usize {{ {i} }}\n"),
        )
        .unwrap();
    }
    git(&f.work, &["add", "-A"]);
    git(&f.work, &["commit", "-q", "-m", "2000 clean files"]);
    let clean_2000 = git(&f.work, &["rev-parse", "HEAD"]);
    f.objects(&clean_2000);

    let t0 = Instant::now();
    let o = f.hook("clean-copy", &clean_2000, "refs/heads/main");
    assert!(
        t0.elapsed() < Duration::from_secs(30),
        "2000-file clean push took {:?}",
        t0.elapsed()
    );
    assert_eq!(o.code, 0, "2000 clean files refused: {}", o.stderr);

    // Now add 1 dirty file on top of the 2000 files (all new in one push)
    fs::write(f.work.join("src/f1999.rs"), "// Ada Lind\n").unwrap();
    git(&f.work, &["commit", "-qam", "sneak"]);
    let dirty_2000 = git(&f.work, &["rev-parse", "HEAD"]);
    f.objects(&dirty_2000);
    let t1 = Instant::now();
    let o = f.hook("clean-copy", &dirty_2000, "refs/heads/main");
    assert!(
        t1.elapsed() < Duration::from_secs(30),
        "2000-file dirty push took {:?}",
        t1.elapsed()
    );
    p.assert_stopped(&o, &[]);
}

// Real bypasses found in clean-copy

#[test]
fn stopped_submodule_and_orphan_branch() {
    let p = default_pair();
    let f = &p.forge;

    // Submodule (mode 160000) in an allowed folder
    git(&f.work, &["reset", "-q", "--hard", &f.base]);
    git(&f.work, &["clean", "-qfd"]);
    git(
        &f.work,
        &[
            "update-index",
            "--add",
            "--cacheinfo",
            &format!("160000,{},src/sub.rs", f.base),
        ],
    );
    git(&f.work, &["commit", "-q", "-m", "add submodule"]);
    let sub_c = git(&f.work, &["rev-parse", "HEAD"]);
    f.objects(&sub_c);
    let o = f.hook("clean-copy", &sub_c, "refs/heads/main");
    p.assert_stopped(&o, &[]);
    assert!(o.stderr.contains("submodule"), "{}", o.stderr);

    // Brand new orphan branch carrying private content
    git(&f.work, &["checkout", "-q", "--orphan", "brand-new-orphan"]);
    git(&f.work, &["rm", "-q", "-rf", "."]);
    fs::create_dir_all(f.work.join("src")).unwrap();
    fs::write(f.work.join("src/a.rs"), "// Ada Lind\n").unwrap();
    git(&f.work, &["add", "-A"]);
    git(&f.work, &["commit", "-q", "-m", "orphan"]);
    let orphan = git(&f.work, &["rev-parse", "HEAD"]);
    f.objects(&orphan);
    let o = f.run(
        bin(),
        "clean-copy",
        &format!("{ZERO} {orphan} refs/heads/orphan"),
        &[],
    );
    p.assert_stopped(&o, &[]);
}

#[test]
fn stopped_refusal_text_never_leaks_private_name_or_line() {
    let p = default_pair();
    let f = &p.forge;

    // 1. Private name in file content
    p.assert_stopped(&p.push("x", &[("src/a.rs", "// Ada Lind")]), &[]);
    // 2. Private 40+ char line in file content
    p.assert_stopped(&p.push("x", &[("src/a.rs", SENTENCE)]), &[]);
    // 3. Private name in allowed path
    p.assert_stopped(&p.push("x", &[("src/ada-lind.rs", "fn a() {}")]), &[]);
    // 4. Private name in disallowed folder path
    p.assert_stopped(&p.push("x", &[("docs/ada-lind.md", "fn a() {}")]), &[]);
    // 5. Private name in symlink path
    git(&f.work, &["reset", "-q", "--hard", &f.base]);
    git(&f.work, &["clean", "-qfd"]);
    fs::create_dir_all(f.work.join("src")).unwrap();
    std::os::unix::fs::symlink("/tmp", f.work.join("src/ada-lind.rs")).unwrap();
    git(&f.work, &["add", "-A"]);
    git(&f.work, &["commit", "-q", "-m", "sym"]);
    let sym = git(&f.work, &["rev-parse", "HEAD"]);
    f.objects(&sym);
    p.assert_stopped(&f.hook("clean-copy", &sym, "refs/heads/main"), &[]);
    // 6. Private name in commit message
    p.assert_stopped(&p.push("About Ada Lind", &[("src/a.rs", "fn a() {}")]), &[]);
    // 7. Private line in commit message
    p.assert_stopped(&p.push(SENTENCE, &[("src/a.rs", "fn a() {}")]), &[]);
    // 8. Private name in branch name
    let clean = f.commit(&f.base, "ok", &[("src/a.rs", "fn a() {}")]);
    p.assert_stopped(&f.hook("clean-copy", &clean, "refs/heads/ada-lind"), &[]);
    // 9. Private name & line in annotated tag
    git(
        &f.work,
        &[
            "tag",
            "-a",
            "t-leak",
            "-m",
            &format!("Ada Lind\n{SENTENCE}"),
            &clean,
        ],
    );
    let tag = git(&f.work, &["rev-parse", "t-leak"]);
    f.objects(&tag);
    p.assert_stopped(
        &f.run(
            bin(),
            "clean-copy",
            &format!("{ZERO} {tag} refs/tags/t-leak"),
            &[],
        ),
        &[],
    );
}

#[test]
fn stopped_fail_closed_when_any_git_subcommand_fails() {
    let p = default_pair();
    let clean = p
        .forge
        .commit(&p.forge.base, "ok", &[("src/a.rs", "fn a() {}")]);

    // Find the real git binary path
    let real_git = std::process::Command::new("which")
        .arg("git")
        .gated_output()
        .unwrap();
    let real_git = String::from_utf8_lossy(&real_git.stdout).trim().to_string();

    for fail_subcmd in ["rev-list", "log", "diff-tree", "cat-file"] {
        let stub_dir = p.forge.tmp.path().join(format!("stub-{fail_subcmd}"));
        fs::create_dir_all(&stub_dir).unwrap();
        let script = format!(
            "#!/bin/sh\nfor a in \"$@\"; do\n  if [ \"$a\" = \"{fail_subcmd}\" ]; then exit 1; fi\ndone\nexec \"{real_git}\" \"$@\"\n"
        );
        write_exec(&stub_dir.join("git"), &script);
        let o = p.forge.run(
            bin(),
            "clean-copy",
            &format!("{} {clean} refs/heads/main", p.forge.base),
            &[("PATH", stub_dir.to_str().unwrap())],
        );
        assert_eq!(
            o.code, 1,
            "failing git subcommand `{fail_subcmd}` accepted push! stderr: {}",
            o.stderr
        );
    }
}
