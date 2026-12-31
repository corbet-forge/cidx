// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! `holds`: does a private repository say what it holds, and is it true?
//!
//! As a hook of the forge it judges every push to the default branch of a private repository: without a true answer
//! the push is refused, so no answer can be forgotten or grow old, and nothing has to run at night to find out.
//! `cidx-guard holds --root DIR < list` asks many repositories by hand.
//!
//! A private repository answers two questions in `.holds`: is there a clean public version of it, and is
//! something in it locked (encrypted, `cflk`)? A no needs its reason, so that a "no" is a decision and not something
//! forgotten; a missing file is an error for the same reason.
//!
//! ```toml
//! clean = false
//! clean_why = "it holds nothing but letters"
//! locked = 1
//! ```
//!
//! A yes is checked: the clean version exists beside the private one (`<owner>/cln-<name>`), and there are as many
//! locked places as declared, with every file in every version of them encrypted. A no is only checked for being true:
//! no clean version and no locked place may exist.
//!
//! The file never names a locked place, and no message here does: that a place is locked is known, which one is not.

use crate::git::{self, read_updates, RefUpdate, ZERO};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::time::Duration;

/// Where the answers stand (TOML). In the top folder, because ccid owns `.ci/` and refuses a file it does not know there.
/// Without an ending, because a clean version lets files out by their ending: no `clean.toml` names this one, so the
/// answers stay private.
pub const FILE: &str = ".holds";

/// What a file in a locked place begins with: the encrypted file itself, or git-lfs' note of where it lies.
const ENCRYPTED: [&[u8]; 2] = [b"age-encryption.org/v1", b"version https://git-lfs"];

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Answers {
    clean: bool,
    clean_why: Option<String>,
    locked: usize,
    locked_why: Option<String>,
}

/// What is wrong with the answers themselves, without a look at the repository.
fn read_answers(text: &str) -> Result<Answers, String> {
    let a: Answers = toml::from_str(text).map_err(|e| format!("{FILE}: {}", e.message()))?;
    let given = |why: &Option<String>| why.as_deref().is_some_and(|w| !w.trim().is_empty());
    if !a.clean && !given(&a.clean_why) {
        return Err(format!(
            "{FILE}: clean = false needs its reason in clean_why"
        ));
    }
    if a.locked == 0 && !given(&a.locked_why) {
        return Err(format!("{FILE}: locked = 0 needs its reason in locked_why"));
    }
    Ok(a)
}

/// `None`: the repository is empty and has nothing to answer for yet.
fn judge(root: &Path, name: &str) -> Option<Vec<String>> {
    let Some((owner, repo)) = name
        .split_once('/')
        .filter(|(o, r)| !o.starts_with('.') && !matches!(*r, "" | "." | "..") && !r.contains('/'))
    else {
        return Some(vec!["is not <owner>/<repository>".into()]);
    };
    let dir = root.join(owner).join(format!("{repo}.git"));
    let Some(dir_text) = dir.to_str().filter(|_| dir.is_dir()) else {
        return Some(vec!["there is no copy of it to look into".into()]);
    };
    // A branch that cannot be read must not count as "no branch": then a locked place would vanish without a word.
    let Some(refs) = git::stdout(&["-C", dir_text, "for-each-ref", "--format=%(refname)"]) else {
        return Some(vec!["its copy cannot be read".into()]);
    };
    if refs.is_empty() {
        return None;
    }
    let locks: Vec<String> = refs
        .lines()
        .filter(|r| is_lock(r))
        .map(Into::into)
        .collect();
    let text = git::stdout(&["-C", dir_text, "cat-file", "blob", &format!("HEAD:{FILE}")]);
    let clean = has_clean(&root.join(owner), repo);
    Some(compare(dir_text, text.as_deref(), clean, &locks))
}

/// Is there a clean version `cln-<repo>` in the same folder of the forge?
fn has_clean(owner: &Path, repo: &str) -> bool {
    let clean = owner.join(format!("cln-{repo}.git"));
    // An empty clean version is one that is just being made: it is not there yet.
    clean.to_str().is_some_and(|c| {
        // Its own git and not `git::stdout`: a hook runs with the pushed repository in its environment, which would
        // win over `-C`, and the question would be answered from the wrong repository.
        let mut git = git::command(&["-C", c, "for-each-ref", "--count=1"]);
        for name in REPOSITORY {
            git.env_remove(name);
        }
        clean.is_dir()
            && git
                .output()
                .is_ok_and(|o| o.status.success() && !o.stdout.is_empty())
    })
}

/// What git sets for a hook to name the pushed repository and the place where its new objects wait.
const REPOSITORY: [&str; 6] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_QUARANTINE_PATH",
];

/// Everything that is not true in the answers `text`. `locks` are the locked branches, by name or by commit.
fn compare(dir_text: &str, text: Option<&str>, there: bool, locks: &[String]) -> Vec<String> {
    let Some(text) = text else {
        return vec![format!("has no {FILE}")];
    };
    let answers = match read_answers(text) {
        Ok(a) => a,
        Err(why) => return vec![why],
    };
    let mut wrong = Vec::new();
    match (answers.clean, there) {
        (true, false) => wrong.push("says it has a clean version, and there is none".into()),
        (false, true) => wrong.push("says it has no clean version, and there is one".into()),
        _ => {}
    }
    if answers.locked != locks.len() {
        wrong.push(format!(
            "says {} locked, and there are {}",
            answers.locked,
            locks.len()
        ));
    }
    if !locks.is_empty() {
        match open_files(dir_text, locks) {
            Some(0) => {}
            Some(n) => wrong.push(format!("has {n} open files in its locked branches")),
            None => wrong.push("has locked branches that cannot be read".into()),
        }
    }
    wrong
}

/// The hook: a push to the default branch of a private repository has to bring a true `.holds`. Side branches may lack
/// it (they get it from the default branch), a clean version has nothing to declare, and a wiki neither.
pub fn run(stdin: &str) -> i32 {
    let updates = read_updates(stdin);
    let Some(main) = git::stdout(&["symbolic-ref", "-q", "HEAD"]) else {
        return refused("git does not know this repository");
    };
    let Some(tip) = updates
        .iter()
        .find(|u| u.name == main.trim_end() && u.new != ZERO)
        .map(|u| u.new.as_str())
    else {
        return 0;
    };
    let Some(dir) = git::stdout(&["rev-parse", "--absolute-git-dir"]) else {
        return refused("git does not know this repository");
    };
    let dir = Path::new(dir.trim_end_matches('\n'));
    let folder = |p: Option<&Path>| {
        p.and_then(Path::file_name)
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    let (owner, repo) = (folder(dir.parent()), folder(Some(dir)));
    let repo = repo.strip_suffix(".git").unwrap_or(&repo);
    if repo.starts_with("cln-") || repo.ends_with(".wiki") {
        return 0;
    }
    let Some(locks) = locks_after(&updates) else {
        return refused("git could not list the branches");
    };
    let text = git::stdout(&["cat-file", "blob", &format!("{tip}:{FILE}")]);
    let clean = dir.parent().is_some_and(|o| has_clean(o, repo));
    let wrong = compare(".", text.as_deref(), clean, &locks);
    // Only now, and so only when something is wrong: a true answer needs no second question.
    if wrong.is_empty() {
        return 0;
    }
    match is_public(&owner, repo) {
        Some(true) => return 0,
        Some(false) => {}
        None => return refused("the forge did not say whether this repository is public"),
    }
    for w in &wrong {
        eprintln!("REJECTED by holds: this repository {}", said(w));
    }
    eprint!("{HELP}");
    1
}

/// The locked branches as they are after this push, each by the commit it will point at: a push may bring the locked
/// place and the new number together.
fn locks_after(updates: &[RefUpdate]) -> Option<Vec<String>> {
    let now = git::stdout(&["for-each-ref", "--format=%(objectname) %(refname)"])?;
    let mut locks: std::collections::BTreeMap<&str, &str> = now
        .lines()
        .filter_map(|l| l.split_once(' '))
        .filter(|(_, name)| is_lock(name))
        .map(|(id, name)| (name, id))
        .collect();
    for u in updates.iter().filter(|u| is_lock(&u.name)) {
        if u.new == ZERO {
            locks.remove(u.name.as_str());
        } else {
            locks.insert(&u.name, &u.new);
        }
    }
    Some(locks.into_values().map(Into::into).collect())
}

/// Asks the forge the way a stranger would, without a login: what it shows is public. Not the mark git-daemon uses
/// (`git-daemon-export-ok`): a third of the public repositories lack it. `None`: no clear answer.
fn is_public(owner: &str, repo: &str) -> Option<bool> {
    // GUARD_FORGE exists for the tests only; the hook runs in the forge's own container.
    let forge = std::env::var("GUARD_FORGE").unwrap_or_else(|_| "127.0.0.1:3000".into());
    let mut to = TcpStream::connect(forge).ok()?;
    let wait = Some(Duration::from_secs(20));
    to.set_read_timeout(wait).ok()?;
    to.set_write_timeout(wait).ok()?;
    let ask = format!("GET /api/v1/repos/{owner}/{repo} HTTP/1.0\r\nHost: localhost\r\n\r\n");
    to.write_all(ask.as_bytes()).ok()?;
    let mut line = String::new();
    BufReader::new(to.take(200)).read_line(&mut line).ok()?;
    match line.split(' ').nth(1)? {
        "200" => Some(true),
        // what is private does not exist for a stranger; with sign-in required the forge says so
        "404" | "401" | "403" => Some(false),
        _ => None,
    }
}

/// `.holds: …` is a sentence about the file, everything else one about the repository.
fn said(wrong: &str) -> String {
    match wrong.strip_prefix(FILE).and_then(|w| w.strip_prefix(": ")) {
        Some(w) => format!("has a {FILE} that does not hold: {w}"),
        None => wrong.to_string(),
    }
}

/// A hook that cannot decide refuses.
fn refused(why: &str) -> i32 {
    eprintln!("REJECTED: holds could not judge this push: {why}.");
    1
}

const HELP: &str = "\
A private repository says in the file .holds, in its top folder, what it holds (corbet-forge/cidx, README, \"What a private repository holds\"):
  clean = false                    # is there a clean public version, cln-<name>?
  clean_why = \"your reason\"       # a no needs its reason
  locked = 0                       # how many places in it are encrypted with cflk
  locked_why = \"your reason\"
Correct the file, commit, push again.
";

/// `cflk` keeps each locked place on a branch of its own, named by sixteen digits that say nothing.
fn is_lock(name: &str) -> bool {
    name.strip_prefix("refs/heads/cflk/").is_some_and(|id| {
        id.len() == 16 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    })
}

/// How many files, over every version the branches ever had, begin like neither of `ENCRYPTED`.
fn open_files(dir: &str, locks: &[String]) -> Option<usize> {
    let mut list = vec!["-C", dir, "rev-list", "--objects", "--no-object-names"];
    list.extend(locks.iter().map(String::as_str));
    let objects = git::stdout(&list)?;
    let mut child = git::spawn_with_input(&["-C", dir, "cat-file", "--batch"], objects.clone())?;
    let mut out = BufReader::new(child.stdout.take()?);
    let (mut open, mut seen) = (0, 0);
    let mut head = String::new();
    while {
        head.clear();
        out.read_line(&mut head).ok()? > 0
    } {
        let mut fields = head.split_whitespace().skip(1);
        let kind = fields.next()?.to_string();
        let size: u64 = fields.next()?.parse().ok()?;
        let mut start = Vec::new();
        out.by_ref()
            .take(size.min(32))
            .read_to_end(&mut start)
            .ok()?;
        // the rest of the object and the line end git puts behind it
        std::io::copy(
            &mut out.by_ref().take(size - start.len() as u64 + 1),
            &mut std::io::sink(),
        )
        .ok()?;
        seen += 1;
        if kind == "blob" && !ENCRYPTED.iter().any(|e| start.starts_with(e)) {
            open += 1;
        }
    }
    // git ended early: what was not read was not judged
    (child.wait().ok()?.success() && seen == objects.lines().count()).then_some(open)
}

pub fn by_hand(args: &[String]) -> i32 {
    let [flag, root] = args else { return usage() };
    if flag != "--root" || !Path::new(root).is_dir() {
        return usage();
    }
    let list = crate::read_stdin();
    let (mut asked, mut empty, mut bad) = (0, 0, 0);
    for name in list.lines().map(str::trim).filter(|l| !l.is_empty()) {
        asked += 1;
        match judge(Path::new(root), name) {
            None => empty += 1,
            Some(wrong) => {
                bad += usize::from(!wrong.is_empty());
                for w in wrong {
                    println!("{}: {w}", git::printable(name));
                }
            }
        }
    }
    println!(
        "holds: {asked} repositories asked, {empty} of them empty, {bad} without a true answer"
    );
    // An empty list means the caller could not make one, not that all is well.
    i32::from(bad > 0 || asked == 0)
}

fn usage() -> i32 {
    eprintln!("usage: cidx-guard holds --root DIRECTORY < LIST   (DIRECTORY/<owner>/<repository>.git, one <owner>/<repository> a line)");
    2
}
