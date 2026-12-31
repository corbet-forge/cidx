// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! `cidx-guard holds --root DIR < list`: does every private repository say what it holds, and is it true?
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

use crate::git;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;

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
    let locks: Vec<&str> = refs.lines().filter(|r| is_lock(r)).collect();
    let spec = format!("HEAD:{FILE}");
    let Some(text) = git::stdout(&["-C", dir_text, "cat-file", "blob", &spec]) else {
        return Some(vec![format!("has no {FILE}")]);
    };
    let answers = match read_answers(&text) {
        Ok(a) => a,
        Err(why) => return Some(vec![why]),
    };
    let mut wrong = Vec::new();
    let clean = root.join(owner).join(format!("cln-{repo}.git"));
    // An empty clean version is one that is just being made: it is not there yet.
    let there = clean.to_str().is_some_and(|c| {
        clean.is_dir()
            && git::stdout(&["-C", c, "for-each-ref", "--count=1"]).is_some_and(|r| !r.is_empty())
    });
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
        match open_files(dir_text, &locks) {
            Some(0) => {}
            Some(n) => wrong.push(format!(
                "{n} files in its locked branches are not encrypted"
            )),
            None => wrong.push("its locked branches cannot be read".into()),
        }
    }
    Some(wrong)
}

/// `cflk` keeps each locked place on a branch of its own, named by sixteen digits that say nothing.
fn is_lock(name: &str) -> bool {
    name.strip_prefix("refs/heads/cflk/").is_some_and(|id| {
        id.len() == 16 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    })
}

/// How many files, over every version the branches ever had, begin like neither of `ENCRYPTED`.
fn open_files(dir: &str, locks: &[&str]) -> Option<usize> {
    let mut list = vec!["-C", dir, "rev-list", "--objects", "--no-object-names"];
    list.extend(locks);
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
