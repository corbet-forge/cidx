//! Keeps the open content of locked folders out of the repository around them.
//!
//! At its place a folder is on the ignore list. This is for everything else: a locked file that was copied, renamed or moved away by hand, a file that
//! git brought back from an old version and somebody changed, `git add -f`. Git asks here before each commit and each push. That are its "hooks from
//! settings" (since 2.54): they stand in the settings of this one repository on this computer, and leave its other hooks alone.
//!
//! Four rules, and a way past them for whoever means it (`ALL_THE_SAME`):
//! 1. Nothing new goes in at the place of something locked.
//! 2. The same for a locked folder that was moved or copied by hand: the pointer in it (`.git`) still says what it is, whatever was changed in it since.
//! 3. Nothing goes in that has the same content as a file in a locked folder, unless the repository holds it openly already: neither as any version that was
//!    saved, nor as what lies there now, in whatever state that is. A text is the same whatever line ends it has, because git may turn them on the way in; and
//!    a big file is the same as its note, which it becomes by a new rule or another name.
//! 4. While a single locked file is missing from its place, no new file with the same ending goes in: it may be that one, renamed and changed.
//!
//! It only looks, and leaves everything as it lies. What it cannot look at stops the commit.

use crate::{
    copies::spot,
    git::{self, what_lies, Repo},
    keys::{self, KeyError},
    lfs,
    memo::Memo,
    older::{word, Old},
    outer::Outer,
    side_by_side,
    store::{is_number, reference, Older},
    unit::{beneath, names, shown, split, Unit, HUGE},
};
use anyhow::{bail, ensure, Context, Result};
use std::{
    collections::{BTreeMap, BTreeSet},
    io::{BufRead, ErrorKind::NotFound, Read},
    path::{Path, PathBuf},
    process::Stdio,
};

const EVENTS: [(&str, &str); 2] = [("cflk-commit", "pre-commit"), ("cflk-push", "pre-push")];

/// Whether git asks us at this event already, as we write it ourselves. In our own section: somebody may have hooks of his own.
fn asks(text: &str, name: &str, event: &str) -> bool {
    text.split("\n[").any(|s| {
        let ours = format!("hook \"{name}\"]");
        s.trim_start_matches('[').starts_with(&ours) && s.contains(&format!("event = {event}"))
    })
}

/// What has to be added to these settings, so that git asks us at these events.
fn lacking(text: &str, events: &[(&str, &str)]) -> String {
    let new = events
        .iter()
        .filter(|(name, event)| !asks(text, name, event));
    new.map(|(name, event)| {
        format!("[hook \"{name}\"]\n\tcommand = cflk hook {event}\n\tevent = {event}\n")
    })
    .collect()
}

/// Writes the two into the settings of a repository, in one step: with an event that has no command every git in there gives up, also one that runs in this very
/// moment. `dir`: where its settings lie.
pub fn set_up(dir: &Path) -> Result<()> {
    let text = git::read_or_empty(&dir.join("config"))?;
    if lacking(&String::from_utf8_lossy(&text), &EVENTS).is_empty() {
        return Ok(()); // every `cflk open` comes by here
    }
    // Somebody may have written it in another way, with a command of his own around ours: a second section of the same name would take the place of his.
    let (g, mut events) = (Repo::bare(dir), Vec::new());
    for (name, event) in EVENTS {
        let there = g.get_all(&format!("hook.{name}.event"))?;
        if !there.iter().any(|e| e == event) {
            events.push((name, event));
        }
    }
    if !git::add_settings(dir, |text| lacking(text, &events))? {
        return Ok(());
    }
    let version = Repo::bare(dir).out(&["version"])?; // "git version 2.56.1"
    let mut n = version
        .split([' ', '.'])
        .filter_map(|w| w.parse::<u32>().ok());
    if (n.next(), n.next()) < (Some(2), Some(54)) {
        eprintln!("cflk: {version} is too old to ask the guard before a commit (that needs 2.54): a locked file that is copied or moved away by hand can be committed openly by accident");
    }
    Ok(())
}

/// A place where something locked lies at the forge, and this computer has not heard of that: somebody else has locked it since, or has given it this place.
struct Far {
    place: String,
    file: bool,
    older: Older,
    /// It is an ordinary folder again, so its place is free. But what was taken out of the history before that stays out.
    ended: bool,
}

impl Far {
    /// Why something with this place may not go out openly.
    fn why(&self, at: &str) -> Option<String> {
        if self.ended {
            return None;
        }
        let over = |p: &str| p == at || (!self.file && beneath(at, p));
        let place = &self.place;
        let end = "which somebody else has locked; `cflk open` opens that here";
        if over(place) {
            return Some(format!("lies in {place}, {end}"));
        }
        // an old commit that a `git rebase` has made anew: only by its place it is known again
        let was = self.older.places.iter().find(|p| over(p))?;
        Some(format!(
            "lies in {}: what stood openly there is {place} now, {end}",
            shown(was)
        ))
    }
}

/// The repository somebody commits in or pushes from: the ordinary one, or a locked folder that holds others.
struct Here {
    git: Repo,
    /// The top of the ordinary one.
    top: PathBuf,
    /// In front of its names, to get the place.
    over: String,
    /// What is locked in it.
    units: Vec<Unit>,
    /// The same in the other working copies of the repository (`git worktree`): what is open there lies on this computer too, and is as soon copied over by hand.
    others: Vec<Unit>,
    /// Only a push asks the forge, so only that one finds them.
    since: Vec<Far>,
}

impl Here {
    /// Each of them once. Of one that is open here only its place here counts: when it has got another one, the old place is free, also when another working copy
    /// has not heard of that yet.
    fn places(&self) -> impl Iterator<Item = &Unit> {
        let here = |u: &&Unit| !self.units.iter().any(|o| o.id == u.id);
        self.units.iter().chain(self.others.iter().filter(here))
    }

    fn nothing(&self) -> bool {
        self.units.is_empty() && self.others.is_empty()
    }
}

/// Something that would go in.
struct New {
    object: String,
    name: String,
    /// The repository holds this content openly already, under another name.
    known: bool,
    added: bool,
}

/// `from`: the locked folder it is about; none for the repository around all of them.
fn here(outer: &Outer, from: Option<&String>) -> Result<Here> {
    // also those that are still on their way to the forge for the first time, which takes hours for an archive
    let mut units = outer.all()?;
    let mut others: Vec<Unit> = outer.elsewhere()?.into_iter().map(|(u, _)| u).collect();
    if let Some(id) = from {
        let me = units.iter().position(|u| u.id == *id);
        let me = units.swap_remove(me.context("this locked folder is not known here")?);
        for all in [&mut units, &mut others] {
            all.retain(|u| beneath(&u.place, &me.place) && !outer.is_over(&u.id));
        }
        return Ok(Here {
            git: me.open()?,
            top: outer.top.clone(),
            over: format!("{}/", me.place),
            units,
            others,
            since: vec![],
        });
    }
    Ok(Here {
        git: outer.git.clone(),
        top: outer.top.clone(),
        over: String::new(),
        units,
        others,
        since: vec![],
    })
}

/// Before a commit.
pub fn commit(outer: &Outer) -> Result<()> {
    let mut here = here(outer, outer.from.as_ref())?;
    if here.nothing() {
        return Ok(());
    }
    // `git commit <file>` works with a list of its own, and names it to us
    if let Some(list) = std::env::var_os("GIT_INDEX_FILE") {
        here.git.env.push(("GIT_INDEX_FILE".into(), list.into()));
    }
    let said = here.git.bytes(
        &[
            "diff",
            "--cached",
            "--raw",
            "-z",
            "--no-abbrev",
            "--no-ext-diff",
            // a folder that was moved by hand looks like a submodule, and a person may have told git to say nothing about those
            "--ignore-submodules=none",
            "--diff-filter=ACMRT",
            // only the same content under another name; that costs git nothing but a comparison of numbers
            "--find-renames=100%",
            "--find-copies=100%",
            "--find-copies-harder",
        ],
        None,
    )?;
    // ":<mode> <mode> <object> <object> <what>", the name, and for a copy the new name
    let (said, mut new) = (split(&said), Vec::new());
    let mut all = said.iter();
    while let Some(line) = all.next() {
        let mut w = line.split(' ').skip(3);
        let object = w.next().context("git diff")?.to_string();
        let what = w.next().context("git diff")?;
        let known = what.starts_with(['R', 'C']);
        let mut name = all.next().context("git diff")?;
        if known {
            name = all.next().context("git diff")?;
        }
        new.push(New {
            object,
            name: name.clone(),
            known,
            added: known || what.starts_with('A'),
        });
    }
    // Also what is being joined with it: somebody else has that open already, and after a conflict git asks here too.
    let before = || {
        let mut all = Vec::new();
        for at in ["HEAD", "MERGE_HEAD", "CHERRY_PICK_HEAD"] {
            if here.git.there(at)? {
                all.push(at.to_string());
            }
        }
        Ok(all)
    };
    judge(
        &here,
        &new,
        &[], // the names above are all of them
        before,
        "committed",
        "git restore --staged <file>",
        "git -c hook.cflk-commit.enabled=false commit",
    )
}

/// Before a push: the last moment, and the only one for what came in by a way git does not ask at (a rebase, another program). `address`: where it goes; that need not be
/// the one that `remote` fetches from.
pub fn push(outer: &Outer, remote: &str, address: &str) -> Result<()> {
    let mut to = To {
        outer,
        here: here(outer, outer.from.as_ref())?,
        remote,
        address,
    };
    if to.here.nothing() && !to.heard()? {
        return Ok(());
    }
    let mut sent = Vec::new();
    for l in std::io::stdin().lock().lines() {
        // "<name here> <commit> <name there> <commit there>"; only zeros: nothing
        let l = l?;
        let w: Vec<&str> = l.split(' ').collect();
        let one = |k: usize| w.get(k).filter(|id| id.bytes().any(|b| b != b'0'));
        let there = match one(3) {
            Some(id) if to.here.git.has(id)? => Some(id.to_string()),
            _ => None,
        };
        if let Some(id) = one(1) {
            sent.push(Sent {
                id: id.to_string(),
                to: w.get(2).unwrap_or(&"").to_string(),
                there,
            });
        }
    }
    if !sent.is_empty() {
        to.look(&sent)?;
    }
    if to.here.over.is_empty() {
        for (said, _) in outer.begun()? {
            eprintln!("cflk: {said}");
        }
        let open = outer.units()?;
        for (u, look) in open.iter().zip(side_by_side(&open, Unit::look)) {
            if look.is_ok_and(|l| l.news()) {
                eprintln!(
                    "cflk: {} has changes that `git push` does not send; `cflk save` does",
                    u.place
                );
            }
        }
    }
    Ok(())
}

/// Whether `git fetch` with these rules (`remote.<forge>.fetch`) brings the branches of locked folders too: all branches, and none of these taken out again (`^refs/heads/…`).
fn gets_the_locked(rules: &[String], forge: &str) -> bool {
    let one = reference(&"0".repeat(16));
    let fits = |rule: &str| match rule.split_once('*') {
        Some((begin, end)) => one.starts_with(begin) && one.ends_with(end),
        None => one == rule,
    };
    let all = format!("refs/heads/*:refs/remotes/{forge}/*");
    rules.iter().any(|r| r.trim_start_matches('+') == all)
        && !rules.iter().filter_map(|r| r.strip_prefix('^')).any(fits)
}

/// A branch or tag that is pushed.
struct Sent {
    id: String,
    /// Its name at the forge, and what that has under it now, if that is known here.
    to: String,
    there: Option<String>,
}

const OTHER_SIDE: &str = "the other side of this push";
const THE_FORGE: &str = "the forge";

/// The end of a refusal. Not `--no-verify`: then git asks nobody before the push, git-lfs neither, and that one sends the big files at this moment. The forge would get only their notes.
const ALL_THE_SAME: &str = ". To push it all the same: `git -c hook.cflk-push.enabled=false push` (not with `--no-verify`, that leaves the big files here)";

/// The other side of a push.
struct To<'a> {
    outer: &'a Outer,
    here: Here,
    remote: &'a str,
    address: &'a str,
}

impl To<'_> {
    /// Whether something is locked for this repository, as far as anybody here knows, although nothing of it is open. Whoever has just cloned it does not see that: there is no such
    /// folder, and what he writes at its place would go out openly.
    ///
    /// When the guard is set for the whole computer, every push of every repository comes by here. So nobody is asked where git says it already: it keeps each branch of another
    /// repository as `refs/remotes/<its name here>/…`. Only a clone that does not get those of the locked folders (`git clone --depth 1`) has to ask the forge, and when there is
    /// no answer, the push goes on: nothing says that something is locked there.
    fn heard(&self) -> Result<bool> {
        let (g, store) = (&self.here.git, &self.outer.store);
        if self.outer.from.is_some() {
            return Ok(false); // in a locked folder all of it is known
        }
        let remotes = store.remotes()?;
        // Whoever works with a fork has the forge under another name, and `origin` may know of nothing. So the one that has something locked is the forge, and first of all the one
        // that this goes to. Unless somebody has said which one it is (`git config cflk.remote`): then no other counts.
        let first: Vec<&str> = match (&remotes.set, remotes.usual().ok()) {
            (Some(set), _) => vec![set],
            (None, usual) => {
                let two = [Some(self.remote), usual].into_iter().flatten();
                let mut two = Vec::from_iter(two.filter(|r| remotes.all.contains(*r)));
                two.dedup();
                two
            }
        };
        let have = store.heard_of(&remotes)?;
        let others = have
            .iter()
            .filter(|_| remotes.set.is_none())
            .map(String::as_str);
        if let Some(forge) = first
            .iter()
            .copied()
            .chain(others)
            .find(|r| have.contains(*r))
        {
            store.take(forge)?;
            return Ok(true);
        }
        for forge in first {
            if gets_the_locked(&g.get_all(&format!("remote.{forge}.fetch"))?, forge) {
                continue;
            }
            let ask = ["ls-remote", "--heads", "--refs", forge, "refs/heads/cflk/*"];
            let said = self.say(THE_FORGE, &ask).and_then(|all| git::listed(&all));
            let id = |name: &String| name.strip_prefix("refs/heads/cflk/").is_some_and(is_number);
            if said.is_ok_and(|all| all.keys().any(id)) {
                store.take(forge)?;
                return Ok(true);
            }
        }
        // What was open here and is an ordinary folder again. Its versions from before that were taken out of the history stay out, and `git` need not have heard anything of all that. The
        // last question, because it does not tell which of several remotes is the forge.
        for u in self.outer.ended()? {
            if !u.memo()?.head.older.is_none() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Whether all of this may go there.
    ///
    /// Before each push the other side is asked what it has, and the forge for the newest state of what is locked. What this computer remembers of both may be long gone: somebody else
    /// has taken older versions out of the history (`cflk lock --older`), and whoever goes by that memory sends all of them again, and nobody hears of it. Nothing here tells whether
    /// the memory still holds: `git pull origin main` brings the new history and not a word about what is locked. So each push costs one question, about half a second.
    fn look(&mut self, sent: &[Sent]) -> Result<()> {
        // git has just asked it for each branch that is pushed
        let known = sent.iter().filter_map(|s| s.there.as_ref());
        let has: String = known.map(|t| format!("^{t}\n")).collect();
        if !self.here.over.is_empty() {
            // a locked folder that holds others: only `cflk` sends its history and fetches it, and nobody takes anything out of that
            return self.may_go(sent, &(has + &remembered(&self.here.git, self.remote)?));
        }
        let (there, far, since) = self.asked()?;
        self.here.since = since;
        let has = has + &there;
        match self.may_go(sent, &has) {
            Err(_) if !far.is_empty() => self.may_go(sent, &(has + &self.fetched(&far)?)),
            done => done,
        }
    }

    /// The same, with what the other side has ("^<commit>").
    fn may_go(&self, sent: &[Sent], has: &str) -> Result<()> {
        let ids: String = sent.iter().map(|s| format!("{}\n", s.id)).collect();
        let clean = self.not_again(sent, has)?;
        going_out(&self.here, &[&ids, has, &clean].concat())
    }

    /// Asks somebody else. `who`: for the message.
    fn say(&self, who: &str, args: &[&str]) -> Result<String> {
        // `git push` says nothing while it waits for this. So not for ever: who has not sent a byte for a minute does not answer.
        let mut g = self.here.git.clone();
        g.set
            .extend(["http.lowSpeedLimit=1", "http.lowSpeedTime=60"]);
        if let Some(ssh) = ssh_that_gives_up(&g)? {
            g.env.push(("GIT_SSH_COMMAND".into(), ssh.into()));
        }
        // not `Repo::out`: that names the address when it fails, and there may be a password in it
        let o = g.cmd(args).stdin(Stdio::null()).output()?;
        ensure!(
            o.status.success(),
            "{who} does not say what it has, so nobody can tell whether older versions of something locked would go out openly: {}{ALL_THE_SAME}",
            String::from_utf8_lossy(&o.stderr).trim()
        );
        Ok(String::from_utf8_lossy(&o.stdout).into_owned())
    }

    /// The other side of this push: by its name where that leads to the same place, then the person's settings for it count too.
    fn from(&self) -> Result<&str> {
        let leads = |remote: &str| {
            let to = ["remote", "get-url", "--", remote];
            self.here.git.out(&to).is_ok_and(|a| a == self.address)
        };
        let named = [self.remote, self.outer.store.remote()?];
        let named = named.into_iter().find(|r| !r.is_empty() && leads(r));
        Ok(named.unwrap_or(self.address))
    }

    /// What the other side has at this moment. First what of it is here too, as "^<commit>": to be left out. Then what is not here yet of the branches that this computer has
    /// fetched before; of the others there may be hundreds. Brings the newest state of what is locked, and last names what this computer has not heard of yet (`Here::since`).
    fn asked(&self) -> Result<(String, BTreeSet<String>, Vec<Far>)> {
        let (g, forge, from) = (&self.here.git, self.outer.store.remote()?, self.from()?);
        // What is known here is read before anybody is asked. Somebody may save something in this repository in between: then the forge says what was before that, and this here
        // would look as if it had never got there.
        let open = self.here.units.iter().chain(&self.here.others);
        let open: Vec<(&Unit, Memo)> = open.map(|u| Ok((u, u.memo()?))).collect::<Result<_>>()?;
        let ask = ["ls-remote", "--heads", "--tags", "--refs", from];
        let all = git::listed(&self.say(OTHER_SIDE, &ask)?)?;
        // The newest word on each locked folder: by that its old history is known again, see `Old`. Only the forge has that, also when this push goes somewhere else.
        let apart;
        let words = if from == forge {
            &all
        } else {
            let ask = ["ls-remote", "--heads", "--refs", forge, "refs/heads/cflk/*"];
            apart = git::listed(&self.say(THE_FORGE, &ask)?)?;
            &apart
        };
        for (u, memo) in open {
            let place = &u.place;
            match words.get(&reference(&u.id)) {
                Some(c) if *c == memo.commit => {}
                // Never without it: this computer may not even know the name that the folder had when it was open.
                Some(named) => {
                    let unread = || format!("{place} has got something new at the forge that cannot be read here at this moment, and without that nobody can tell whether older versions of it would go out openly{ALL_THE_SAME}");
                    let missing = || format!("{place} has got something new at the forge, and it did not come here; the same push again{ALL_THE_SAME}");
                    let keys = keys::from_environment().with_context(unread)?;
                    u.bring(keys.as_ref(), None).with_context(unread)?;
                    let now = u.memo()?;
                    // The forge has named this one a moment ago. When another one came it has to be a later one, because somebody has saved again since. An older one comes from
                    // somebody who answers in its name (a copy that lags behind), and does not know of what was taken out of the history last.
                    if now.commit != *named {
                        let named = u.store.heads(keys.as_ref(), &[(&u.id, named)]);
                        let named = named.with_context(missing)?.into_iter().next();
                        let named = named.context("no head")?.with_context(missing)?;
                        ensure!(named.turn < now.head.turn, missing());
                    }
                }
                None if memo.head.turn == 0 => {} // it was never sent, so nobody else can have done anything with it
                None => bail!("the forge has nothing of {place} any more, which is locked, so nobody can tell whether older versions of it would go out openly. `cflk lock {}` puts it back there{ALL_THE_SAME}", word(place)),
            }
        }
        let since = self.since(words)?;
        let all = all
            .iter()
            .filter(|(name, _)| !name.starts_with("refs/heads/cflk/"));
        let all: Vec<(&str, &str)> = all.map(|(n, id)| (n.as_str(), id.as_str())).collect();
        let ids: BTreeSet<&str> = all.iter().map(|(_, id)| *id).collect();
        let have = g.objects(&ids)?;
        let mine = g.out(&[
            "for-each-ref",
            "--format=%(refname:lstrip=3)",
            "refs/remotes",
        ])?;
        let mine: BTreeSet<&str> = mine.lines().collect();
        let follows = |name: &str| {
            name.strip_prefix("refs/heads/")
                .is_some_and(|n| mine.contains(n))
        };
        let far = all
            .iter()
            .filter(|(name, id)| !have.contains_key(*id) && follows(name));
        let far = far.map(|(_, id)| id.to_string()).collect();
        let have = have.keys().map(|id| format!("^{id}\n")).collect();
        Ok((have, far, since))
    }

    /// See `Here::since`. `words`: what the forge has. For whoever has locked it nothing of it lies open any more. Here it still does: in the old history, and in what somebody was
    /// just working at.
    fn since(&self, words: &BTreeMap<String, String>) -> Result<Vec<Far>> {
        let (outer, mut since) = (self.outer, Vec::new());
        for u in self.here.places() {
            // Somebody else has given it another place. Until `cflk open` it lies where it was here, and both have to stay free. In another working copy that `cflk open` may have
            // come just now, after its place was read here. Of its old history the folder itself knows.
            let memo = u.memo()?;
            for at in memo.wanted.iter().chain([&memo.at]) {
                let place = outer.place_at(at)?;
                if place != u.place && !memo.head.ended {
                    since.push(Far {
                        place,
                        file: u.file,
                        older: Older::default(),
                        ended: false,
                    });
                }
            }
        }
        let all = words
            .iter()
            .filter_map(|(name, commit)| Some((name.strip_prefix("refs/heads/cflk/")?, &**commit)))
            .filter(|(id, _)| is_number(id) && !outer.is_over(id));
        let new: Vec<_> = all
            .filter(|(id, _)| !self.here.places().any(|u| u.id == *id))
            .collect();
        if new.is_empty() {
            return Ok(since);
        }
        let why = || {
            format!("somebody else has locked something in this repository; it cannot be read here at this moment, so nobody can tell whether some of it would go out openly{ALL_THE_SAME}")
        };
        let new = outer.store.locked(new).with_context(why)?;
        if new.is_empty() {
            return Ok(since);
        }
        let keys = keys::from_environment().with_context(why)?;
        let heads = |of: &[(&str, &str)]| outer.store.heads(keys.as_ref(), of).with_context(why);
        // Whoever has no right to one is not told where it lies, and is not kept from working either. But the key server says the same to somebody whose login has run out. That one
        // it does not open anything for, not even what is locked here already or on its way to the forge, and nothing else tells the two apart. When it does open that, the login may
        // have been renewed just then: so the refused ones are asked for once more, and only the second time it counts. Where nothing is locked here nobody can tell.
        let (mut ask, mut may) = (new, false);
        while !ask.is_empty() {
            let mut refused = Vec::new();
            for (one, h) in ask.iter().zip(heads(&ask)?) {
                match h {
                    Ok(h) => since.push(Far {
                        place: outer.place_at(&h.at)?,
                        file: h.file,
                        older: h.older,
                        ended: h.ended,
                    }),
                    Err(e) if matches!(e.downcast_ref(), Some(KeyError::NoRight(_))) => {
                        refused.push(*one);
                    }
                    Err(e) => return Err(e.context(why())),
                }
            }
            if may || refused.is_empty() || self.here.nothing() {
                break;
            }
            for u in self.here.places() {
                may = may || keys::lets_open(keys.as_ref(), &u.id).with_context(why)?;
            }
            ensure!(may, "somebody else has locked something in this repository, and the key server opens nothing for you at this moment, not even what is open here already: has your login there run out? Until it does, nobody can tell whether some of that would go out openly{ALL_THE_SAME}");
            ask = refused;
        }
        Ok(since)
    }

    /// Fetches these from there, and gives them as "^<commit>". Nobody can say what a commit stands on before it is here. The next `git fetch` has them already then.
    fn fetched(&self, far: &BTreeSet<String>) -> Result<String> {
        let mut args = vec![
            "fetch",
            "-q",
            "--no-tags",
            "--no-write-fetch-head",
            "--no-recurse-submodules",
            "--no-auto-maintenance",
            "--refmap=",
            self.from()?,
        ];
        args.extend(far.iter().map(String::as_str));
        self.say(OTHER_SIDE, &args)?;
        Ok(far.iter().map(|id| format!("^{id}\n")).collect())
    }

    /// Older versions that were taken out of the history (`cflk lock --older`) must not come back into it. One `git pull` is enough for that, as long as anybody still has
    /// the old history: it joins both. What `judge` looks at does not show it: those files are at the forge already as far as anybody here knows, or were not there in the
    /// newest state. As long as the forge has the old history itself, everybody can go on with it.
    ///
    /// Gives what came in the place of commits that the forge has, as "^<commit>": all of that was open there already under the same names, so nothing in it is new. Without
    /// this the push of the new history would be refused for every file that is in the locked folder too, and always was in both. Only as far as it is clean, see `Old::all_clean`.
    fn not_again(&self, sent: &[Sent], has: &str) -> Result<String> {
        let (outer, here, remote) = (self.outer, &self.here, self.remote);
        if !here.over.is_empty() {
            return Ok(String::new()); // in the history of a locked folder they are right
        }
        let (g, mut all) = (&here.git, Vec::new());
        // also of what is an ordinary folder again: its versions from then on are open to everybody, those from before are not
        let ended = outer.ended()?;
        for u in here.units.iter().chain(&here.others).chain(&ended) {
            all.push((&u.place, Some(u), Old::of(g, u)?));
        }
        for far in &here.since {
            let old = Old::here(g, far.older.clone(), far.ended)?;
            all.push((&far.place, None, old));
        }
        let clean = Old::all_clean(g, &all.iter().map(|(.., old)| old).collect::<Vec<_>>(), has)?;
        for (.., old) in &mut all {
            old.only(&clean);
        }
        for (place, u, old) in &all {
            if old.is_in(g, sent.iter().map(|s| &s.id))? {
                for s in sent {
                    // As long as the forge has it itself, this may go on from there; or it is another one of them. For a branch that is there already only that one counts.
                    let there = s.there.as_ref().map(|t| format!("^{t}\n"));
                    let goes = old.goes_to(g, &s.id, there.as_deref().unwrap_or(has))?;
                    if !goes || !old.is_in(g, [&s.id])? {
                        continue;
                    }
                    if let Some(own) = u.map_or(Ok(None), |u| outer.older_waits(u, &s.to))? {
                        bail!("nothing was pushed: the forge still has the history in which {place} stands openly, and a `git pull` has joined that with the new one here. Take that back (`git reset --keep {own}`, and `git cherry-pick` for what is new since then), and then the push that `cflk lock --older {place}` shows");
                    }
                    bail!("nothing was pushed: this has the old history in it, in which {place} stands openly, and `cflk lock --older` has taken that out of here. Each branch has to go over to the new one: `git fetch`, then `git reset --keep {remote}/<branch>`, and what was new here once more on top of that (`git cherry-pick <commit>`){ALL_THE_SAME}");
                }
            }
        }
        // by its name, whatever address that has for a push, or by the address alone
        let forge = outer.store.remote()?;
        if remote != forge && self.from()? != forge {
            return Ok(String::new());
        }
        Ok(clean.iter().map(|id| format!("^{id}\n")).collect())
    }
}

/// How git shall call `ssh` so that this does not wait for ever for somebody who says nothing: as this person has it, and with an end to the waiting. What they have set themselves in that
/// command counts before ours. None: another program, which would not understand these words.
fn ssh_that_gives_up(g: &Repo) -> Result<Option<String>> {
    // in the order in which git asks for it
    let set = match std::env::var("GIT_SSH_COMMAND") {
        Ok(c) => Some(c),
        Err(_) => g.get("core.sshCommand")?,
    };
    let ssh = match set {
        Some(c) => c,
        None if std::env::var_os("GIT_SSH").is_some() => return Ok(None),
        None => "ssh".into(),
    };
    let program = ssh.split_whitespace().next().unwrap_or_default();
    let known = program.rsplit('/').next() == Some("ssh");
    // until it is connected, and then for as long as nothing comes back
    let ends = "-o ConnectTimeout=60 -o ServerAliveInterval=15 -o ServerAliveCountMax=4";
    Ok(known.then(|| format!("{ssh} {ends}")))
}

/// What this computer remembers of a remote (`*`: of all of them), as "^<commit>". It is as old as the last `git fetch`.
fn remembered(g: &Repo, remote: &str) -> Result<String> {
    let of = match remote {
        "*" => "refs/remotes".into(),
        r => format!("refs/remotes/{r}"),
    };
    let all = g.out(&["for-each-ref", "--format=^%(objectname)", &of])?;
    Ok(all + "\n")
}

/// `cflk save` sends a folder without `git push`; if others are locked in it, it asks here.
pub fn save(outer: &Outer, u: &Unit) -> Result<()> {
    let here = here(outer, Some(&u.id))?;
    if here.nothing() || !here.git.there("HEAD")? {
        return Ok(());
    }
    going_out(
        &here,
        &("HEAD\n".to_string() + &remembered(&here.git, "origin")?),
    )
}

/// The names at the places of what is locked that these commits bring or change, whatever is in the files. The list of what is sent does not have all of them: it has each content
/// once, and none that the other side has already under another name, as that of an empty file or of a template that was copied.
fn at_the_places(here: &Here, revs: &str) -> Result<Vec<String>> {
    let known = here.places().map(|u| &u.place);
    let far = here
        .since
        .iter()
        .flat_map(|f| f.older.places.iter().chain([&f.place]));
    let places: Vec<&str> = known
        .chain(far)
        .filter_map(|p| p.strip_prefix(&here.over))
        .collect();
    if places.is_empty() {
        return Ok(vec![]);
    }
    // All of the history: what somebody has brought there on a branch of his own and taken out again goes to the forge too, and git would follow only the other side of that.
    let ask = [
        &["rev-list", "--full-history", "--stdin", "--"],
        &places[..],
    ]
    .concat();
    let commits = here.git.out_in(&ask, revs.as_bytes())?;
    // of a commit that joins others only what none of those has (`-c`)
    let how = ["-c", "--diff-filter=ACMRT"];
    let new = here.git.brought(&commits, &how, &places)?;
    Ok(new.into_iter().map(|(_, name)| name).collect())
}

/// Exactly what would be sent: everything these commits hold and the other side does not ("^<commit>").
fn going_out(here: &Here, revs: &str) -> Result<()> {
    let new: Vec<New> = here
        .git
        .out_in(&["rev-list", "--objects", "--stdin"], revs.as_bytes())?
        .lines()
        .filter_map(|l| l.split_once(' '))
        .filter(|(_, name)| !name.is_empty())
        .map(|(object, name)| New {
            object: object.into(),
            name: name.into(),
            known: false,
            added: false,
        })
        .collect();
    // the commits there that these ones stand on
    let before = || {
        let ask = ["rev-list", "--boundary", "--stdin"];
        let all = here.git.out_in(&ask, revs.as_bytes())?;
        let all = all.lines().filter_map(|l| l.strip_prefix('-'));
        Ok(all.map(String::from).collect())
    };
    judge(
        here,
        &new,
        &at_the_places(here, revs)?,
        before,
        "pushed",
        "git reset --soft <the commit before it>`, `git restore --staged <file>`, `git commit",
        "git -c hook.cflk-push.enabled=false push",
    )
}

/// `also`: names of which only the place counts. `before`: the commits with what is open already. Only asked when something would be refused. `back`: how it is taken out again;
/// `anyway`: how it goes in all the same.
fn judge(
    here: &Here,
    new: &[New],
    also: &[String],
    before: impl Fn() -> Result<Vec<String>>,
    done: &str,
    back: &str,
    anyway: &str,
) -> Result<()> {
    if new.is_empty() && also.is_empty() {
        return Ok(());
    }
    let mut bad = BTreeMap::new();
    let ids: BTreeSet<&str> = new.iter().map(|n| n.object.as_str()).collect();
    let sizes = here.git.objects(&ids)?;
    // folders have names too, and an empty file is like every other one
    let files: Vec<&New> = new
        .iter()
        .filter(|n| {
            sizes
                .get(n.object.as_str())
                .is_none_or(|(kind, _)| kind != "tree")
        })
        .collect();
    for name in files.iter().map(|n| &n.name).chain(also) {
        let place = format!("{}{name}", here.over);
        let over = |p: &str, file: bool| p == place || (!file && beneath(&place, p));
        if let Some(u) = here.places().find(|u| over(&u.place, u.file)) {
            bad.insert(name, format!("lies in {}, which is locked", u.place));
        } else if let Some(why) = here.since.iter().find_map(|far| far.why(&place)) {
            bad.insert(name, why);
        }
    }
    let mut seen = BTreeMap::new();
    for n in &files {
        if bad.contains_key(&n.name) {
            continue;
        }
        let place = format!("{}{}", here.over, n.name);
        let ends = place.match_indices('/').map(|(i, _)| i);
        for dir in ends.chain([place.len()]).map(|i| &place[..i]) {
            // a pointer to the folder that this commit is made in is no other one
            if here.over.starts_with(&format!("{dir}/")) {
                continue;
            }
            if !seen.contains_key(dir) {
                seen.insert(dir.to_string(), pointed_at(&here.top.join(dir))?);
            }
            let Some(id) = &seen[dir] else {
                continue;
            };
            let u = here.places().find(|u| u.id == *id);
            let was = u.map_or("a locked folder".into(), |u| {
                format!("the locked folder {}", u.place)
            });
            let old = u.map_or("<its place>", |u| &u.place);
            bad.insert(&n.name, format!("lies in {dir}: that is {was}, moved or copied by hand (to rename it: `cflk move {old} {dir}`)"));
            break;
        }
    }
    let by_place: BTreeSet<&String> = bad.keys().copied().collect();
    let same: Vec<&New> = files
        .iter()
        .filter(|n| {
            // git's own small files are the same everywhere (`.gitkeep`, a rule for big files)
            let own = n.name.rsplit('/').next().unwrap_or("").starts_with(".git");
            let empty = sizes
                .get(n.object.as_str())
                .is_some_and(|(_, size)| *size == 0);
            !n.known && !own && !empty && !bad.contains_key(&n.name)
        })
        .copied()
        .collect();
    let ids: BTreeSet<&str> = same.iter().map(|n| n.object.as_str()).collect();
    let mut open = BTreeMap::new(); // object -> where the same content is locked
    if !ids.is_empty() {
        let new = Wanted::new(&here.git, ids, &sizes)?;
        let all: Vec<&Unit> = here.units.iter().chain(&here.others).collect();
        let found = side_by_side(&all, |u| same_content(here, u, &new));
        for (u, found) in all.iter().zip(found) {
            for id in found.with_context(|| u.place.clone())? {
                open.entry(id).or_insert(&u.place);
            }
        }
    }
    if !open.is_empty() {
        let known = open_already(here, open.keys().map(String::as_str).collect(), &before()?)?;
        open.retain(|id, _| !known.contains(id));
    }
    for n in same {
        if let Some(place) = open.get(n.object.as_str()) {
            let what = format!("has the same content as a file in {place}, which is locked");
            bad.insert(&n.name, what);
        }
    }
    let ending = |n: &str| {
        let n = n.rsplit('/').next().unwrap_or(n);
        n.rsplit_once('.').map(|(_, e)| e.to_lowercase())
    };
    for u in here.units.iter().filter(|u| u.file) {
        if git::lies(&u.way())? {
            continue;
        }
        for n in files.iter().filter(|n| n.added && !n.known) {
            let (was, place) = (&u.place, format!("{}{}", here.over, n.name));
            if place.rsplit('/').next() == Some(u.name()) && !by_place.contains(&n.name) {
                bad.insert(&n.name, format!("may be {was}: that is locked, and no longer lies in its place. When it was moved by hand, `cflk move {was} {place}` tells everybody; otherwise `cflk open` lays it out again"));
            } else if ending(&n.name) == ending(was) && !bad.contains_key(&n.name) {
                bad.insert(&n.name, format!("may be {was}: that is locked, and no longer lies in its place. `cflk open` lays it out again"));
            }
        }
    }
    if bad.is_empty() {
        return Ok(());
    }
    let mut said = String::new();
    for (name, why) in bad.iter().take(20) {
        said += &format!("\n  {} {why}", shown(name));
    }
    if bad.len() > 20 {
        said += &format!("\n  and {} more", bad.len() - 20);
    }
    bail!("nothing was {done}, because something locked would lie open in here:{said}\nTake it out (`{back}`), or, if it is meant to be open: `{anyway}`");
}

/// The number of the locked folder that this folder's pointer names. Not of one that a link leads to: with a link nothing goes along but its name.
pub fn pointed_at(folder: &Path) -> Result<Option<String>> {
    let at = folder.join(".git");
    let text = match (what_lies(folder)?, what_lies(&at)?) {
        (Some(d), Some(m)) if d.is_dir() && m.is_file() => std::fs::read(&at),
        _ => return Ok(None),
    };
    let text = text.with_context(|| at.display().to_string())?;
    let text = String::from_utf8_lossy(&text);
    let git = text.strip_prefix("gitdir: ").map(str::trim_end);
    Ok(git.and_then(|g| spot(Path::new(g))).map(|s| s.id))
}

/// What would go in, for a comparison by content.
#[derive(Default)]
struct Wanted<'a> {
    ids: BTreeSet<&'a str>,
    /// By SHA-256, and what has it: big files of which this repository holds only a note, and texts, each as it is, with short line ends and with long ones.
    sums: BTreeMap<String, Vec<&'a str>>,
    /// How many bytes a file may have that is one of these. A text with both kinds of line ends lies between its two forms. In order, and none touches another.
    sizes: Vec<(u64, u64)>,
    /// Everything else, by its size. Git calls exactly this content by that name, so git can compare it; that costs less.
    plain: BTreeMap<u64, Vec<&'a str>>,
}

impl<'a> Wanted<'a> {
    fn new(
        g: &Repo,
        ids: BTreeSet<&'a str>,
        sizes: &BTreeMap<String, (String, u64)>,
    ) -> Result<Wanted<'a>> {
        let notes = lfs::among(g, &ids.iter().copied().collect::<Vec<_>>())?;
        let (mut out, mut may, mut read) = (Wanted::default(), Vec::new(), Vec::new());
        for id in &ids {
            if let Some((oid, size)) = notes.get(*id) {
                out.sums.entry(oid.clone()).or_default().push(id);
                may.push((*size, *size));
            } else if let Some((_, size)) = sizes.get(*id) {
                // bigger ones are kept apart like films, and nobody turns their line ends
                if *size <= HUGE {
                    read.push(*id);
                } else {
                    out.plain.entry(*size).or_default().push(id);
                }
            }
        }
        g.each(&read, |id, from| {
            let Some(text) = text(from)? else {
                out.plain.entry(sizes[id].1).or_default().push(id);
                return Ok(());
            };
            let short = short_ends(&text);
            let long = long_ends(&short);
            may.push((short.len() as u64, long.len() as u64));
            for form in BTreeSet::from([text, short, long]) {
                out.sums.entry(lfs::hash(&form[..])?).or_default().push(id);
            }
            Ok(())
        })?;
        may.sort_unstable();
        for (from, to) in may {
            match out.sizes.last_mut() {
                Some((_, end)) if from <= *end => *end = to.max(*end),
                _ => out.sizes.push((from, to)),
            }
        }
        out.ids = ids;
        Ok(out)
    }

    /// Whether something of this size may be one of `sums`.
    fn may(&self, size: u64) -> bool {
        let k = self.sizes.partition_point(|(from, _)| *from <= size);
        k > 0 && size <= self.sizes[k - 1].1
    }

    /// Which of `sums` the content of a locked file is.
    fn find(&self, size: u64, from: &mut dyn Read) -> Result<Vec<String>> {
        let sums = if size > HUGE {
            vec![lfs::hash(from)?]
        } else {
            let mut all = Vec::new();
            from.read_to_end(&mut all)?;
            let mut sums = vec![lfs::hash(&all[..])?];
            if let Some(text) = text(&mut &all[..])? {
                sums.push(lfs::hash(&short_ends(&text)[..])?);
            }
            sums
        };
        let ids = sums.iter().filter_map(|s| self.sums.get(s)).flatten();
        Ok(ids.map(|id| id.to_string()).collect())
    }
}

/// All of it, if it is a text. As git decides that: no zero byte near the beginning.
fn text(from: &mut dyn Read) -> Result<Option<Vec<u8>>> {
    let mut all = Vec::new();
    (&mut *from).take(8000).read_to_end(&mut all)?;
    if all.contains(&0) {
        return Ok(None);
    }
    from.read_to_end(&mut all)?;
    Ok(Some(all))
}

/// The same text with short line ends only, as git makes it.
fn short_ends(text: &[u8]) -> Vec<u8> {
    let next = text.iter().skip(1).map(Some).chain([None]);
    let all = text.iter().zip(next);
    all.filter(|(b, next)| (**b, *next) != (b'\r', Some(&b'\n')))
        .map(|(b, _)| *b)
        .collect()
}

/// And with long ones, made of that.
fn long_ends(short: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(short.len() + short.len() / 16);
    for b in short {
        if *b == b'\n' {
            out.push(b'\r');
        }
        out.push(*b);
    }
    out
}

/// Git asks every hook, also after one has said no; and the one of git-lfs then sends the big files all the same, openly, before git gives up. So a refusal ends
/// this `git push` itself. Only where the system tells who has called us (`/proc`); elsewhere they are sent, and only the commits are not.
pub fn end_push() {
    use rustix::process::{getppid, kill_process, Pid, Signal};
    let mut who = getppid();
    // git starts the command of a hook with a shell, which may still stand in between
    for _ in 0..2 {
        let Some(pid) = who else { return };
        let file = format!("/proc/{}/stat", pid.as_raw_nonzero());
        let text = std::fs::read_to_string(file).unwrap_or_default();
        // "<number> (<name>) <state> <number of its parent> …"
        let Some((name, rest)) = text.rsplit_once(") ") else {
            return;
        };
        if name.split_once('(').is_some_and(|(_, n)| n == "git") {
            let _ = kill_process(pid, Signal::TERM);
            return;
        }
        let up = rest.split(' ').nth(1).and_then(|n| n.parse().ok());
        who = up.and_then(Pid::from_raw);
    }
}

/// Which of these are in a locked folder too: any version it has saved, and everything that lies in it now.
fn same_content(here: &Here, u: &Unit, new: &Wanted) -> Result<BTreeSet<String>> {
    let (g, tree) = (&u.git, u.tree());
    // Every version that was saved, not only the last one: the same content has the same name there. All of them are listed and none is asked for, because git looks
    // for each one that it does not have in all of its folder once more, and nearly none of the new ones is there.
    let ask = [
        "cat-file",
        "--batch-all-objects",
        "--unordered",
        "--batch-check=%(objecttype) %(objectsize) %(objectname)",
    ];
    let said = g.out(&ask)?;
    let (mut out, mut there) = (BTreeSet::new(), BTreeMap::new());
    for l in said.lines() {
        let (kind, size, id) = match l.split(' ').collect::<Vec<_>>()[..] {
            [kind, size, id] => (kind, size, id),
            // A power cut can leave an empty file. Its content is lost, but its name still says which one it was; and it must not stop all that is done around it.
            [id, "missing"] => ("", "", id),
            _ => bail!("git cat-file says something unknown: {l}"),
        };
        if new.ids.contains(id) {
            out.insert(id.to_string());
        }
        if kind == "blob" {
            there.insert(id, size.parse::<u64>()?);
        }
    }
    if out.len() == new.ids.len() {
        return Ok(out);
    }
    // Everything that lies in it now, byte for byte, in whatever state it is: never saved, changed, undecided, on an ignore list. Also what git calls unchanged:
    // by a rule for line ends it may lie there with other bytes than it was saved with. Only what has the size of something new is read.
    let (mut plain, mut others) = (Vec::new(), Vec::new());
    if tree.is_dir() {
        let mut ask = vec!["ls-files", "--cached", "--others", "--deduplicate", "-z"];
        if u.file {
            ask.extend(["--", u.name()]);
        }
        for n in names(&u.ask()?.bytes(&ask, None)?) {
            let f = tree.join(n);
            let Some(size) = what_lies(&f)?.filter(|m| m.is_file()).map(|m| m.len()) else {
                continue;
            };
            if new.plain.contains_key(&size) {
                plain.push(f.clone());
            }
            if new.may(size) {
                others.push((size, f));
            }
        }
    }
    for some in plain.chunks(200) {
        out.extend(called(&here.git, some)?);
    }
    out.retain(|id| new.ids.contains(id.as_str()));
    for (size, f) in others {
        match std::fs::File::open(&f) {
            Err(e) if e.kind() == NotFound => {} // an editor needed it only for a moment
            r => {
                let mut f = r.with_context(|| f.display().to_string())?;
                out.extend(new.find(size, &mut f)?);
            }
        }
    }
    out.extend(held(here, new, g, &there)?);
    Ok(out)
}

/// Which of these objects have the same content as a file in one of these commits. In the same form git has told us so already; but a new rule, or another name,
/// makes the note of a big file of a small one, or a file of a note, or turns the line ends of a text.
fn open_already(here: &Here, ids: BTreeSet<&str>, commits: &[String]) -> Result<BTreeSet<String>> {
    let mut there = BTreeMap::new();
    for c in commits {
        // "<mode> blob <object> <size>\t<name>", the size with spaces in front
        for l in split(&here.git.bytes(&["ls-tree", "-r", "-l", "-z", c], None)?) {
            let mut w = l
                .split('\t')
                .next()
                .unwrap_or("")
                .split_whitespace()
                .skip(2);
            let (id, size) = (
                w.next().context("git ls-tree")?,
                w.next().context("git ls-tree")?,
            );
            if let Ok(size) = size.parse::<u64>() {
                there.insert(id.to_string(), size);
            }
        }
    }
    let there = there
        .iter()
        .map(|(id, size)| (id.as_str(), *size))
        .collect();
    let new = Wanted::new(&here.git, ids.clone(), &here.git.objects(&ids)?)?;
    held(here, &new, &here.git, &there)
}

/// Which of the new ones have the same content as one of these objects (name and size) of a repository, in whatever form.
fn held(
    here: &Here,
    new: &Wanted,
    g: &Repo,
    there: &BTreeMap<&str, u64>,
) -> Result<BTreeSet<String>> {
    let mut out = BTreeSet::new();
    // Of a big file there is only a note in there, which names its SHA-256. A note has some 130 bytes.
    let notes = there.iter().filter(|(_, size)| (120..200).contains(*size));
    let notes: Vec<&str> = notes.map(|(id, _)| *id).collect();
    let mut sums = BTreeMap::new();
    for (oid, size) in lfs::among(g, &notes)?.into_values() {
        let same = new.sums.get(&oid).into_iter().flatten();
        out.extend(same.map(|id| id.to_string()));
        for id in new.plain.get(&size).into_iter().flatten() {
            if !sums.contains_key(id) {
                sums.insert(*id, lfs::content(&here.git, id)?);
            }
            if sums[id] == oid {
                out.insert(id.to_string());
            }
        }
    }
    let read = there.iter().filter(|(_, size)| new.may(**size));
    g.each(&read.map(|(id, _)| *id).collect::<Vec<_>>(), |id, from| {
        out.extend(new.find(there[id], from)?);
        Ok(())
    })?;
    Ok(out)
}

/// What git would call these files if they were put into this repository as they are.
fn called(g: &Repo, files: &[PathBuf]) -> Result<Vec<String>> {
    let mut c = g.cmd(["hash-object", "--no-filters", "--"]);
    let o = c.args(files).output()?;
    if o.status.success() {
        return Ok(split_lines(&o.stdout));
    }
    // one of them may be gone again: editors have files for a moment
    let mut there = Vec::new();
    for f in files {
        if git::lies(f)? {
            there.push(f.clone());
        }
    }
    let said = String::from_utf8_lossy(&o.stderr);
    ensure!(
        there.len() < files.len(),
        "git hash-object: {}",
        said.trim()
    );
    if there.is_empty() {
        return Ok(Vec::new());
    }
    called(g, &there)
}

fn split_lines(said: &[u8]) -> Vec<String> {
    let said = String::from_utf8_lossy(said);
    said.lines().map(String::from).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_is_the_same_whatever_line_ends_it_has() {
        let [short, long] = ["a\nb\n\n\rc", "a\r\nb\r\n\r\n\rc"].map(|t| t.as_bytes());
        for t in [short, long, b"a\r\nb\n\r\n\rc"] {
            assert_eq!(short_ends(t), short);
        }
        assert_eq!(long_ends(short), long);
        assert_eq!(text(&mut &b"a\r\n"[..]).unwrap().unwrap(), b"a\r\n");
        assert!(text(&mut &b"a\n\0"[..]).unwrap().is_none());
    }

    #[test]
    fn only_what_may_be_the_same_is_read() {
        let sizes = vec![(3, 5), (8, 8), (10, 12)];
        let some = Wanted {
            sizes,
            ..Wanted::default()
        };
        let may: Vec<u64> = (0..15).filter(|n| some.may(*n)).collect();
        assert_eq!(may, [3, 4, 5, 8, 10, 11, 12]);
        assert!(!Wanted::default().may(0));
    }

    #[test]
    fn only_our_own_section_counts() {
        let theirs = "[hook \"mine\"]\n\tcommand = x\n\tevent = pre-push\n";
        let all = lacking(theirs, &EVENTS);
        assert_eq!(all.matches("[hook \"cflk-").count(), 2);
        assert_eq!(lacking(&all, &EVENTS), "");
        assert_eq!(
            lacking(&format!("[core]\n\tbare = false\n{all}{theirs}"), &EVENTS),
            ""
        );
        // somebody has written the whole way of the program into it: that stays
        let way = all.replace("cflk hook", "/usr/bin/cflk hook");
        assert_eq!(lacking(&way, &EVENTS), "");
        let one = &all[..all.find("[hook \"cflk-push\"]").unwrap()];
        assert_eq!(format!("{one}{}", lacking(one, &EVENTS)), all);
    }
}
