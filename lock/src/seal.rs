//! Locking and opening one thing. The format is `age` (https://age-encryption.org/v1): a random key for the content, and in the header that small
//! key wrapped twice, once by the folder's key at the key server and once for the emergency key. So the plain `age` program with the emergency
//! key opens everything, without this program and without the key server.

use crate::keys::KeyServer;
use age_core::{
    format::{FileKey, Stanza},
    secrecy::ExposeSecret,
};
use anyhow::{anyhow, bail, Context, Result};
use std::{
    cell::RefCell,
    collections::HashSet,
    io::{Read, Write},
    str::FromStr,
};

const TAG: &str = "cflk";

/// What a small key is good for: this folder, this one thing.
fn place(unit: &str, name: &str) -> String {
    format!("cflk/1/{unit}/{name}")
}

struct ForFolder<'a> {
    keys: &'a dyn KeyServer,
    unit: &'a str,
    name: &'a str,
    /// `age` lets an own lock say only "failed"; the real reason is kept here.
    why: RefCell<Option<anyhow::Error>>,
}

impl age::Recipient for ForFolder<'_> {
    fn wrap_file_key(
        &self,
        key: &FileKey,
    ) -> Result<(Vec<Stanza>, HashSet<String>), age::EncryptError> {
        match self
            .keys
            .wrap(self.unit, &place(self.unit, self.name), key.expose_secret())
        {
            Ok(w) => Ok((
                vec![Stanza {
                    tag: TAG.into(),
                    args: vec!["1".into(), self.unit.into()],
                    body: w.into_bytes(),
                }],
                // The emergency keys are of the kind that a quantum computer does not open, and `age` refuses to mix them with a lock that does
                // not claim the same. The folder's key may claim it: it is AES-256, which holds.
                HashSet::from(["postquantum".to_string()]),
            )),
            Err(e) => {
                *self.why.borrow_mut() = Some(e);
                Err(age::EncryptError::Io(std::io::Error::other(
                    "the key server",
                )))
            }
        }
    }
}

pub fn emergency(line: &str) -> Result<age::pq::Recipient> {
    age::pq::Recipient::from_str(line).map_err(|e| {
        // never the whole line: it may be the secret half, put there by mistake
        let start: String = line.chars().take(8).collect();
        let start = crate::unit::shown(start);
        anyhow!("{start}… is not the public half of an emergency key (`age-keygen -pq` makes one, and the public half begins with age1pq): {e}")
    })
}

/// Locks what `input` gives into `output`; returns the number of open bytes.
pub fn seal(
    keys: &dyn KeyServer,
    unit: &str,
    name: &str,
    emergencies: &[String],
    input: &mut dyn Read,
    output: impl Write,
) -> Result<u64> {
    if emergencies.is_empty() {
        bail!("no emergency key is named: without one a lost key server would mean lost files");
    }
    let locks = emergencies
        .iter()
        .map(|e| emergency(e))
        .collect::<Result<Vec<_>>>()?;
    let folder = ForFolder {
        keys,
        unit,
        name,
        why: RefCell::new(None),
    };
    let all = std::iter::once(&folder as &dyn age::Recipient)
        .chain(locks.iter().map(|r| r as &dyn age::Recipient));
    let encryptor = match age::Encryptor::with_recipients(all) {
        Ok(e) => e,
        Err(e) => return Err(folder.why.take().unwrap_or_else(|| anyhow!(e))),
    };
    let mut w = encryptor.wrap_output(output)?;
    let n = std::io::copy(input, &mut w)?;
    w.finish()?.flush()?;
    Ok(n)
}

fn wrapped<'a>(unit: &str, stanzas: &'a [Stanza]) -> Option<&'a str> {
    let s = stanzas
        .iter()
        .find(|s| s.tag == TAG && s.args == ["1", unit])?;
    std::str::from_utf8(&s.body).ok()
}

/// The key server writes in front of what it has wrapped which version of the key that was: `vault:v2:…`.
fn version(wrapped: &str) -> Result<u64> {
    let of = |w: &str| w.split(':').nth(1)?.strip_prefix('v')?.parse().ok();
    of(wrapped).context("the key server does not say with which version of the key it has wrapped")
}

/// The version of the folder's key that the server wraps with at this moment.
pub fn version_now(keys: &dyn KeyServer, unit: &str) -> Result<u64> {
    let any = zeroize::Zeroizing::new(rand::random());
    version(&keys.wrap(unit, &place(unit, "version"), &any)?)
}

/// The version of the folder's key that this was locked with.
pub fn version_in(unit: &str, locked: impl Read) -> Result<u64> {
    /// Opens nothing, and only looks at what stands there for the folder's key.
    struct Look<'a>(&'a str, RefCell<Option<Result<u64>>>);
    impl age::Identity for Look<'_> {
        fn unwrap_stanza(&self, stanza: &Stanza) -> Option<Result<FileKey, age::DecryptError>> {
            let w = wrapped(self.0, std::slice::from_ref(stanza))?;
            *self.1.borrow_mut() = Some(version(w));
            None
        }
    }
    let look = Look(unit, RefCell::new(None));
    // it ends with "no key fits", which is right
    let _ = age::Decryptor::new(locked)?.decrypt(std::iter::once(&look as &dyn age::Identity));
    look.1
        .take()
        .context("it is not locked with the folder's key")?
}

struct Opener<'a> {
    keys: &'a dyn KeyServer,
    unit: &'a str,
    name: &'a str,
    why: RefCell<Option<anyhow::Error>>,
}

impl age::Identity for Opener<'_> {
    fn unwrap_stanza(&self, stanza: &Stanza) -> Option<Result<FileKey, age::DecryptError>> {
        let w = wrapped(self.unit, std::slice::from_ref(stanza))?;
        let got = self.keys.unwrap(self.unit, &place(self.unit, self.name), w);
        Some(match got {
            Ok(k) => Ok(FileKey::new(Box::new(*k))),
            Err(e) => {
                *self.why.borrow_mut() = Some(e);
                Err(age::DecryptError::DecryptionFailed)
            }
        })
    }
}

/// Opens one thing with the folder's key (or the emergency key); the reader fails at the first piece that was changed. Where the input can be read from any
/// place, so can this.
pub fn open<R: Read>(
    keys: &dyn KeyServer,
    unit: &str,
    name: &str,
    input: R,
) -> Result<age::stream::StreamReader<R>> {
    let id = Opener {
        keys,
        unit,
        name,
        why: RefCell::new(None),
    };
    let d = age::Decryptor::new(input).with_context(|| format!("{name} is not a locked block"))?;
    let r = match keys.emergency() {
        Some(ids) => d.decrypt(ids.iter().map(|i| i as &dyn age::Identity)),
        None => d.decrypt(std::iter::once(&id as &dyn age::Identity)),
    };
    r.map_err(|e| {
        id.why
            .take()
            .unwrap_or_else(|| anyhow!("{name} does not open: {e}"))
    })
}

/// The emergency keys of a file: lines `AGE-SECRET-KEY-PQ-1…`, `#` starts a comment.
pub fn emergency_identities(text: &str) -> Result<Vec<age::pq::Identity>> {
    let mut out = Vec::new();
    for l in text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
    {
        let key = age::pq::Identity::from_str(l);
        out.push(key.map_err(|e| anyhow!("a line of the emergency key file is no key: {e}"))?);
    }
    if out.is_empty() {
        bail!("the emergency key file holds no key");
    }
    Ok(out)
}
