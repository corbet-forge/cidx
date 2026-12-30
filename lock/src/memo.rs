//! What this computer remembers about a locked folder: one small file, `.git/cflk/<number>/memo.json`.
//!
//! Not in git's settings, for two reasons. Every question to git starts a program, and ten folders cost two seconds that way on a busy machine. And
//! a file that is replaced as a whole changes several things in one step: a kill leaves the old or the new, never a half of it.

use crate::{
    git,
    store::{Head, Older},
};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs::File, path::Path};

/// Where a locked folder or file belongs. The same in its head at the forge.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Where {
    /// The whole way from the top of the repository. For one that lies in another locked folder this is what it was when somebody last gave it a
    /// place: it counts only for whoever may not open the outer one and so cannot know where that lies now.
    pub place: String,
    /// The number of the locked folder around it, and the way from there. So it hangs on that folder and not on its name: whoever renames the
    /// outer one changes nothing in here and needs no right to it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inside: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub way: String,
}

impl Where {
    pub fn top(place: &str) -> Where {
        Where {
            place: place.into(),
            ..Where::default()
        }
    }

    /// Whether somebody gave it another place. `seen`: the folder around it is open here, so its way in there counts and not the whole one.
    pub fn differs(&self, other: &Where, seen: bool) -> bool {
        self.inside != other.inside
            || self.way != other.way
            || (!(seen && self.inside.is_some()) && self.place != other.place)
    }
}

/// The place of each on this computer: along the folders that are open here, from the first one that is not.
pub fn places(all: &BTreeMap<String, Where>) -> BTreeMap<String, String> {
    let of = |id: &str| {
        let (mut at, mut ways) = (&all[id], Vec::new());
        // a ring (each says it lies in the other) can only be made by hand; it ends here instead of running on
        while let Some(outer) = at.inside.as_ref().and_then(|p| all.get(p)) {
            if ways.len() == 100 {
                return all[id].place.clone();
            }
            ways.push(at.way.as_str());
            at = outer;
        }
        ways.push(&at.place);
        ways.reverse();
        ways.join("/")
    };
    all.keys().map(|id| (id.clone(), of(id))).collect()
}

/// How far the laying out of the files has come. Until it is over, a missing file does not mean that somebody deleted it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Laying {
    /// All of it lies there.
    #[default]
    Over,
    /// Nothing lies there yet, so everything can still be taken back.
    Begun,
    /// Files are being written.
    Files,
}

/// A folder on its way to another place, written down before it goes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Moving {
    pub to: Where,
    /// Renamed by hand on this computer, not taken over from the forge.
    pub own: bool,
    /// Device and number of the file or folder, which stay when it is renamed: so it is recognised afterwards, and nothing else is taken for it.
    pub is: Option<(u64, u64)>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Memo {
    /// A single file instead of a folder.
    pub file: bool,
    /// The way from the repository around it (its `.git`) to the working copy it is open in.
    pub top: String,
    pub at: Where,
    /// The place it was given here is not at the forge yet; the next push says it.
    #[serde(default)]
    pub renamed: bool,
    /// Somebody else gave it another place, and here it has not gone there yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wanted: Option<Where>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moving: Option<Moving>,
    /// The place that the pointer in the folder and the ignore lists were made for.
    #[serde(default)]
    pub fitted: String,
    /// Where it lay before. These places stay on the ignore list, see `Outer::strays`.
    #[serde(default)]
    pub former: Vec<String>,
    /// At the forge, but the repository around it does not leave it alone yet: the end of `lock` was interrupted.
    #[serde(default)]
    pub locking: bool,
    /// The lines that hide it from the repository around it and were not there before the locking began. When that comes to nothing, exactly these go again.
    #[serde(default)]
    pub hidden: Vec<String>,
    #[serde(default)]
    pub laying: Laying,
    /// Big files may lie here only as their notes: they could not be fetched yet, or that was interrupted.
    #[serde(default)]
    pub notes: bool,
    /// The newest state this computer has taken in or made: its commit at the forge, and its head. Turn 0: it never was there. The head is written down
    /// before the first push, because uploads that were interrupted are found again by its `name_key`.
    #[serde(default)]
    pub commit: String,
    pub head: Head,
    /// This computer makes an ordinary folder of it at this moment, see ending.rs.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ending: bool,
    /// It is one again here. Only its history still lies in its repository, and its number is known.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub over: bool,
    /// The same as in its head, and not at the forge yet; the next push says it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub older: Option<Older>,
}

const NAME: &str = "memo.json";

impl Memo {
    /// Of one that has just begun here, and of which nothing lies here yet. `top`: see there.
    pub fn new(top: String, at: Where, head: Head) -> Memo {
        Memo {
            file: head.file,
            top,
            at,
            renamed: false,
            wanted: None,
            moving: None,
            fitted: String::new(),
            former: vec![],
            locking: false,
            hidden: vec![],
            laying: Laying::Over,
            notes: false,
            commit: String::new(),
            head,
            ending: false,
            over: false,
            older: None,
        }
    }

    /// None: there is none, so the folder was never made to its end. One that cannot be read is an error and never an empty one: everything that is
    /// not sent yet hangs on it.
    pub fn read(at: &Path) -> Result<Option<Memo>> {
        let file = at.join(NAME);
        match std::fs::read(&file) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            r => {
                let text = r.with_context(|| file.display().to_string())?;
                let memo = serde_json::from_slice(&text)
                    .with_context(|| format!("{} is damaged", file.display()))?;
                Ok(Some(memo))
            }
        }
    }

    pub fn write(&self, at: &Path) -> Result<()> {
        git::write_whole(&at.join(NAME), &serde_json::to_vec_pretty(self)?)
    }

    /// Changes something, one program after the other.
    pub fn change(at: &Path, how: impl FnOnce(&mut Memo)) -> Result<()> {
        let one = File::create(at.join("memo.lock"))?;
        one.lock()?;
        let mut memo =
            Memo::read(at)?.with_context(|| format!("{} is missing", at.join(NAME).display()))?;
        let before = memo.clone();
        how(&mut memo);
        if memo != before {
            memo.write(at)?; // that waits for the disk
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inside(p: &str, way: &str, place: &str) -> Where {
        Where {
            place: place.into(),
            inside: Some(p.into()),
            way: way.into(),
        }
    }

    #[test]
    fn a_folder_hangs_on_the_one_around_it() {
        let mut all = BTreeMap::from([
            ("a".to_string(), Where::top("office/law")),
            ("b".to_string(), inside("a", "court", "law/court")),
            ("c".to_string(), inside("b", "x/y", "law/court/x/y")),
            // the one around it is not open here: then the whole way counts
            ("d".to_string(), inside("zz", "court", "tax/court")),
            // two that say they lie in each other
            ("e".to_string(), inside("f", "1", "e")),
            ("f".to_string(), inside("e", "2", "f")),
        ]);
        let p = places(&all);
        assert_eq!(
            [&p["a"], &p["b"], &p["c"], &p["d"], &p["e"]],
            [
                "office/law",
                "office/law/court",
                "office/law/court/x/y",
                "tax/court",
                "e"
            ]
        );
        all.get_mut("a").unwrap().place = "legal".into();
        assert_eq!(places(&all)["c"], "legal/court/x/y");
    }

    #[test]
    fn another_place_is_told_from_the_same_one_written_anew() {
        let (a, b) = (
            inside("a", "court", "law/court"),
            inside("a", "court", "legal/court"),
        );
        assert!(!a.differs(&b, true) && a.differs(&b, false));
        assert!(a.differs(&inside("a", "trial", "law/trial"), true));
        assert!(Where::top("law").differs(&Where::top("legal"), true));
    }

    #[test]
    fn a_memo_is_read_back_and_a_damaged_one_is_an_error() {
        let d = tempfile::tempdir().unwrap();
        assert!(Memo::read(d.path()).unwrap().is_none());
        let head = Head::first("0123456789abcdef", Where::top("law"), false, vec![]);
        let memo = Memo::new("..".into(), Where::top("law"), head);
        memo.write(d.path()).unwrap();
        Memo::change(d.path(), |m| m.head.turn = 7).unwrap();
        let back = Memo::read(d.path()).unwrap().unwrap();
        assert_eq!((back.head.turn, back.head.at), (7, Where::top("law")));
        std::fs::write(d.path().join(NAME), "{\"turn\": 7").unwrap();
        assert!(Memo::read(d.path()).is_err());
        assert!(Memo::change(d.path(), |m| m.head.turn = 8).is_err());
    }
}
