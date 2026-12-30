//! A new key for a locked folder (`cflk rekey`): all of it is locked anew and sent again, and nothing that was at the forge before is named there any more.
//!
//! Whoever loses the right to a folder gets nothing more from the key server. But they may have kept the small keys of the blocks they have opened, and an emergency
//! key in the wrong hands needs no key server at all. Against both only one thing helps: other keys, and everything locked with them.
//!
//! The key server makes a new version of the folder's key under the old name, so nobody's rights change. What the older versions have locked still opens, until an
//! operator raises `min_decryption_version`. So whatever lies at the forge can be opened at every moment, and this may be broken off anywhere.
//!
//! That last step is no matter of old copies alone. A small key stands in front of what it has locked, wrapped by the key server, and that says nothing about the
//! content. Whoever knows an old one and may push to the repository can put it in front of a head of their own, and it opens for everybody, as long as the server
//! still unwraps it.
//!
//! The big files go first. That takes days for an archive over a home line, so it is done beside everything else: here one can go on saving, and nobody elsewhere
//! notices anything. Which ones have arrived is noted down in `<number>/rekey/`, and the same command goes on from there. The end is one push like every other
//! (`sync::send`): before it everybody sees the whole old state, after it the whole new one. What others have saved meanwhile is taken in first, and gets the new key too.

use crate::{
    ending,
    git::{self, emergency_keys},
    keys::{key_name, mount, namespace, KeyError, KeyServer},
    lfs::{self, Way},
    memo::Memo,
    place::between,
    seal::{self, version_in, version_now},
    store::{random_hex, Head},
    sync::Again,
    unit::{shown, Unit},
};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, fs::File, path::Path, time::Duration};

/// A new key on its way: `rekey/begun.json`.
#[derive(Serialize, Deserialize)]
struct Begun {
    /// For the names below `l/` in the new state. That one is new too: with the old one somebody could try out which files lie in the folder.
    name_key: String,
    /// The one of the state that is to be replaced. If that is another one by now, somebody else has given the folder a new key since. What was sent from here may be
    /// locked with a version of the key that opens nothing any more, and must not get into a state again.
    instead: String,
    /// What was sent is locked for these emergency keys.
    emergency: BTreeSet<String>,
    /// And with this version of the folder's key, or a newer one.
    version: u64,
}

/// What `cflk rekey` has to tell.
pub struct Done {
    pub version: u64,
    /// It had arrived the last time already, and that died before it could say so.
    pub before: bool,
    /// What is different now about which emergency key.
    pub changed: Vec<(&'static str, String)>,
}

const BEGUN: &str = "begun.json";
/// The version of the key when the key server refused to make a new one.
const ASKED: &str = "asked";

impl Unit {
    pub fn rekey(&self, keys: &dyn KeyServer) -> Result<Done> {
        let place = &self.place;
        let _one = self.rekeying()?;
        let _store = self.store.hold()?;
        let emergency: BTreeSet<String> = emergency_keys()?.into_iter().collect();
        ensure!(!emergency.is_empty(), "no emergency key is set on this computer, so nothing is locked here: `git config --global --add cflk.emergency age1pq…`");
        for e in &emergency {
            seal::emergency(e)?; // a mistake in it is found before the folder has its new key, not after
        }
        let at = self.at.join("rekey");
        std::fs::create_dir_all(&at)?;
        clear(&at)?;
        let mut begun = read(&at)?;
        let (mut notes, mut lost, mut again) = (None, 0, false);
        let mut told = false;
        loop {
            let lock = self.alone()?;
            let known = self.bring_in(keys, None)?;
            let (commit, old) = known.with_context(|| {
                format!("{place} is not at the forge yet; `cflk lock {place}` finishes that")
            })?;
            // also somebody who has unlocked it while the big files were on their way: then nothing will ever come of this
            if let Err(e) = ending::still_locked(self) {
                std::fs::remove_dir_all(&at)?;
                return Err(e);
            }
            if !std::mem::replace(&mut told, true) {
                // Before it begins: a computer may still have the old one set that was to be got rid of, and until the end nothing has changed yet.
                for (what, e) in changes(&old, &emergency) {
                    eprintln!("cflk: {place}: the emergency key {} {what}", short(e));
                }
            }
            if let Some(b) = &begun {
                let same = b.emergency == emergency;
                let arrived = b.name_key == old.name_key;
                if arrived && same {
                    // this program did not live to see it
                    return self.over(&at, b, &old, true);
                }
                let others = !arrived && b.instead != old.name_key;
                if others && again {
                    std::fs::remove_dir_all(&at)?;
                    bail!("somebody else has given {place} a new key in this moment. If it is to have yet another one: the same command again");
                }
                if arrived || others || !same {
                    begun = None;
                    git::away(&at.join(BEGUN))?;
                    drop_notes(&at)?;
                    if arrived || others {
                        git::away(&at.join(ASKED))?; // the version that somebody has made for this one is no new one any more
                    }
                }
            }
            let b = match begun.take() {
                Some(b) => b,
                None => self.new_key(keys, &at, &commit, &old, &emergency)?,
            };
            let head = Head {
                name_key: b.name_key.clone(),
                emergency: b.emergency.iter().cloned().collect(),
                ..old.clone()
            };
            let tips: Vec<String> = old.refs.values().cloned().collect();
            let files = lfs::big_files(self, &tips, &[])?;
            let kept = at.join("notes");
            let there = match &mut notes {
                Some(n) => n,
                None => notes.insert(lfs::arrived(self, &head, &files, &kept)?),
            };
            let left = lfs::lacking_in(&head, &files, there)?;
            if !left.is_empty() {
                drop(lock); // whoever wants to save something here need not wait for days
                let size = left.iter().fold(0u64, |n, (_, s, _)| n.saturating_add(*s));
                eprintln!("cflk: {place}: {} big file(s), {} MB, are locked anew and sent; when that breaks off, the same command goes on from there", left.len(), size.div_ceil(1_000_000));
                let way = Way {
                    kept,
                    store: &self.store.another(at.join("store"))?,
                    aside: at.clone(),
                    old: Some((&commit, &old)),
                    same: &|| {
                        let _one = self.alone()?; // two that fetch the same branch at once are in each other's way
                        self.same_keys(keys, Some(&commit), &old)
                    },
                };
                // none: somebody else was faster, and what that means is said above
                let sent = lfs::hand_over(self, keys, &head, left, &way)?;
                there.extend(sent.unwrap_or_default());
                (begun, again) = (Some(b), true);
                continue; // and look once more what the forge has by now
            }
            // For `send` they are big files of a push that did not come to its end, and it asks the forge for each of them.
            let ready = self.at.join("notes");
            for (name, note) in there {
                lfs::note_down(&ready, name, note)?;
            }
            between();
            if self.send(keys, head, Some(&commit), &[], Again::All)? {
                between();
                return self.over(&at, &b, &old, false);
            }
            drop(lock);
            lost += 1;
            ensure!(
                lost < 20,
                "others push to {place} all the time; the same command goes on later"
            );
            (begun, again) = (Some(b), true);
            // not in step with them
            std::thread::sleep(Duration::from_millis(50 + u64::from(rand::random::<u8>())));
        }
    }

    /// Never waited for: it may be held for days.
    fn rekeying(&self) -> Result<File> {
        let f = File::create(self.at.join("rekeying"))?;
        let mine = f.try_lock().is_ok();
        ensure!(
            mine,
            "another cflk is giving {} a new key at this moment",
            self.place
        );
        Ok(f)
    }

    /// Has the key server make a new version of the folder's key. Whoever has no right to that may have asked somebody who has it: then there is a newer one by now than
    /// at the time of the refusal; or than the one that the newest state at the forge is locked with, when it was made before anybody asked.
    fn new_key(
        &self,
        keys: &dyn KeyServer,
        at: &Path,
        commit: &str,
        old: &Head,
        emergency: &BTreeSet<String>,
    ) -> Result<Begun> {
        let asked = at.join(ASKED);
        let before = match std::str::from_utf8(&git::read_or_empty(&asked)?)?.parse() {
            Ok(n) => n,
            Err(_) => {
                let h = ["cat-file", "blob", &format!("{commit}:h")];
                version_in(&self.id, &self.store.repo.bytes(&h, None)?[..])?
            }
        };
        let made = match keys.rotate(&self.id) {
            Err(e) if matches!(e.downcast_ref(), Some(KeyError::NoRight(_))) => false,
            r => r.map(|()| true)?,
        };
        between();
        let version = version_now(keys, &self.id)?;
        if version <= before {
            // otherwise everything would be sent for nothing, and called new
            ensure!(!made, "the key server says that it has made a new version of the key of {}, and still locks with the old one", self.place);
            git::write_whole(&asked, version.to_string().as_bytes())?;
            return self.refused();
        }
        let new = Begun {
            name_key: random_hex(32),
            instead: old.name_key.clone(),
            emergency: emergency.clone(),
            version,
        };
        // Before anything is sent for it, or nobody would find that again. After a death before this the key gets one more version, which does no harm.
        git::write_whole(&at.join(BEGUN), &serde_json::to_vec_pretty(&new)?)?;
        between();
        Ok(new)
    }

    fn refused<T>(&self) -> Result<T> {
        let (mount, key) = (mount()?, key_name(&self.id));
        let space = namespace()?.map(|n| format!("-namespace={n} "));
        let space = space.unwrap_or_default();
        bail!("the key server lets you use the key of {}, but not make a new one. Nothing has changed. Somebody with more rights can do this one step, and after that the same command here goes on:\n  bao write {space}-f {mount}/keys/{key}/rotate\nOr you get the right to it, with one more line in your rule:\n  path \"{mount}/keys/{key}/rotate\" {{ capabilities = [\"update\"] }}", self.place)
    }

    /// The new state is at the forge.
    fn over(&self, at: &Path, b: &Begun, old: &Head, before: bool) -> Result<Done> {
        // last of all: killed before it, the next run sees by the state at the forge that nothing is left to do
        std::fs::remove_dir_all(at)?;
        let changed = changes(old, &b.emergency);
        Ok(Done {
            version: b.version,
            before,
            changed: changed.map(|(what, e)| (what, short(e))).collect(),
        })
    }

    /// Whether a new key was begun here that has not arrived yet. When somebody else has given the folder one since, nothing is left to do.
    pub fn rekey_begun(&self, memo: &Memo) -> Result<bool> {
        let begun = read(&self.at.join("rekey"))?;
        Ok(begun.is_some_and(|b| b.instead == memo.head.name_key))
    }

    /// Locked files of a run that was killed, up to a gigabyte or a whole film. `cflk rekey` clears them away when it goes on, but perhaps it never does.
    /// `for_good`: nothing will come of it any more. One that is at work at this moment clears up by itself.
    pub fn clear_after_rekey(&self, for_good: bool) -> Result<()> {
        let at = self.at.join("rekey");
        if at.exists() {
            if let Ok(_one) = self.rekeying() {
                match for_good {
                    true => std::fs::remove_dir_all(&at)?,
                    false => clear(&at)?,
                }
            }
        }
        Ok(())
    }
}

/// The emergency keys that open a folder from now on, and those that do not any more.
fn changes<'a>(
    old: &'a Head,
    new: &'a BTreeSet<String>,
) -> impl Iterator<Item = (&'static str, &'a String)> {
    let more = new.iter().filter(|e| !old.emergency.contains(e));
    let gone = old.emergency.iter().filter(|e| !new.contains(*e));
    more.map(|e| ("opens it from now on", e))
        .chain(gone.map(|e| {
            (
                "does not open it any more; copies from before it still does",
                e,
            )
        }))
}

/// A public emergency key has some two thousand letters.
fn short(key: &str) -> String {
    let end = key.chars().count().saturating_sub(6);
    let start: String = key.chars().take(14).collect();
    let end: String = key.chars().skip(end).collect();
    shown(format!("{start}…{end}"))
}

/// One that cannot be read counts as none: then the folder gets one more new key, and the big files are sent again.
fn read(at: &Path) -> Result<Option<Begun>> {
    let text = git::read_or_empty(&at.join(BEGUN))?;
    Ok(serde_json::from_slice(&text).ok())
}

/// Locked files that were on their way when an earlier run was killed.
fn clear(at: &Path) -> Result<()> {
    for e in std::fs::read_dir(at)? {
        let e = e?;
        let name = e.file_name();
        if name == "store" || name.to_string_lossy().starts_with("tmp-") {
            std::fs::remove_dir_all(e.path())?;
        }
    }
    Ok(())
}

fn drop_notes(at: &Path) -> Result<()> {
    match std::fs::remove_dir_all(at.join("notes")) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}
