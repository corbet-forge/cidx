//! The key server. Every locked folder has one key there, named `cflk-<number>`; it never leaves the server. What travels is the small random key
//! of a single locked thing: wrapped by the folder's key when it is written, unwrapped again for whoever has the right to it.

use anyhow::{anyhow, bail, Context, Result};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use serde_json::{json, Value};
use std::{
    fmt,
    path::PathBuf,
    sync::{Mutex, MutexGuard, PoisonError},
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

pub type SmallKey = Zeroizing<[u8; 16]>;

/// Why a key could not be had. These cases call for different acts of the person, so they stay apart.
#[derive(Debug)]
pub enum KeyError {
    NoRight(String),
    Unreachable(String),
    /// The server has looked at what it was given, and it does not fit. So this person may ask it for that.
    Wrong(String),
    Other(String),
}

impl fmt::Display for KeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            KeyError::NoRight(what) => write!(f, "no right to {what}"),
            KeyError::Unreachable(why) => write!(f, "the key server does not answer: {why}"),
            KeyError::Wrong(why) | KeyError::Other(why) => {
                write!(f, "the key server refused: {why}")
            }
        }
    }
}
impl std::error::Error for KeyError {}

/// Used by several threads at once.
pub trait KeyServer: Sync {
    fn create(&self, unit: &str) -> Result<()>;
    /// Wraps a small key with the folder's key. `place` says what the small key is for; the same `place` is needed to unwrap it, so the forge
    /// cannot pass one locked thing off as another.
    fn wrap(&self, unit: &str, place: &str, key: &[u8; 16]) -> Result<String>;
    fn unwrap(&self, unit: &str, place: &str, wrapped: &str) -> Result<SmallKey>;
    /// Gives the folder's key a new version. From then on that one wraps; the older ones only unwrap what they have wrapped.
    fn rotate(&self, unit: &str) -> Result<()>;
    /// The secret halves of the emergency keys, when the key server is lost: they open everything and lock nothing.
    fn emergency(&self) -> Option<&[age::pq::Identity]> {
        None
    }
}

/// Whether the key server lets this person open something with the key of this folder. It is given something that no key opens, and what it says to that is another thing than what it says
/// to somebody who may not ask. So it can also be asked about a folder that is still on its way, of which the forge has nothing that could be opened. Every other answer is an error: with
/// it the guard would let a push go that nobody has looked at.
pub fn lets_open(keys: &dyn KeyServer, unit: &str) -> Result<bool> {
    let nothing = format!("vault:v1:{}", B64.encode([0; 44]));
    let Err(e) = keys.unwrap(unit, "", &nothing) else {
        return Ok(true);
    };
    match e.downcast_ref() {
        Some(KeyError::NoRight(_)) => Ok(false),
        Some(KeyError::Wrong(_)) => Ok(true),
        _ => Err(e),
    }
}

pub fn key_name(unit: &str) -> String {
    format!("cflk-{unit}")
}

/// OpenBao (or Vault): the `transit` engine.
pub struct Bao {
    addr: String,
    /// A part of the key server with rights and people of its own.
    namespace: Option<String>,
    mount: String,
    token: Mutex<Token>,
    agent: ureq::Agent,
}

struct Token {
    text: Zeroizing<String>,
    /// When it was asked for.
    since: Instant,
}

impl Token {
    /// From the environment, a command or a file of this computer, never from the repository.
    fn ask() -> Result<Token> {
        let since = Instant::now();
        let text = match setting(&["BAO_TOKEN", "VAULT_TOKEN"], "")? {
            Some(t) => t,
            None => match crate::git::user_config("cflk.tokenCommand")? {
                Some(c) => {
                    let o = std::process::Command::new("sh")
                        .args(["-c", &c])
                        .stderr(std::process::Stdio::inherit())
                        .output()
                        .context("cflk.tokenCommand")?;
                    if !o.status.success() {
                        bail!("cflk.tokenCommand failed: {}", o.status);
                    }
                    String::from_utf8(o.stdout)?
                }
                None => {
                    let home = std::env::var_os("HOME")
                        .map(PathBuf::from)
                        .context("HOME is not set")?;
                    std::fs::read_to_string(home.join(".vault-token")).context("no token for the key server: BAO_TOKEN, `cflk.tokenCommand` or ~/.vault-token")?
                }
            },
        };
        let text = Zeroizing::new(text.trim().to_string());
        Ok(Token { text, since })
    }
}

fn setting(names: &[&str], git_key: &str) -> Result<Option<String>> {
    let of = |n: &&str| std::env::var(n).ok().filter(|v| !v.is_empty());
    match names.iter().find_map(of) {
        Some(v) => Ok(Some(v)),
        None => crate::git::user_config(git_key),
    }
}

/// The name of the `transit` engine; also in the rules `cflk rule` prints, which would otherwise give a right to nothing.
pub fn mount() -> Result<String> {
    Ok(setting(&["CFLK_MOUNT"], "cflk.mount")?.unwrap_or_else(|| "transit".into()))
}

/// The part of the key server where the keys lie, if it has parts.
pub fn namespace() -> Result<Option<String>> {
    setting(&["BAO_NAMESPACE", "VAULT_NAMESPACE"], "cflk.namespace")
}

/// Token and small keys travel to this address: so only over an encrypted connection, except within this computer.
fn safe_address(addr: &str) -> bool {
    match addr.split_once("://") {
        Some(("https", _)) => true,
        Some(("http", rest)) => {
            let host = rest.split('/').next().unwrap_or("");
            let host = match host.rsplit_once(':') {
                Some((h, port)) if port.bytes().all(|b| b.is_ascii_digit()) => h,
                _ => host,
            };
            matches!(host, "localhost" | "127.0.0.1" | "[::1]")
        }
        _ => false,
    }
}

/// How the connection is encrypted. Whoever records it today and has a quantum computer one day would read the token and the small keys in it, and
/// with these every block they have copied. So only the key exchange that withstands that is offered; without this list the program would silently
/// go along with an older server.
fn connection() -> Result<rustls::crypto::CryptoProvider> {
    let mut how = rustls_graviola::default_provider();
    if crate::git::user_config("cflk.classicTls")?.as_deref() != Some("true") {
        how.kx_groups
            .retain(|g| g.name() == rustls::NamedGroup::X25519MLKEM768);
        how.cipher_suites
            .retain(|s| s.version() == &rustls::version::TLS13);
    }
    Ok(how)
}

/// The two sides found no common way to encrypt. Without a word about the reason nobody would come to think of it.
fn too_old(e: &ureq::Error) -> bool {
    use rustls::{AlertDescription::*, Error::*};
    let ureq::Error::Io(e) = e else { return false };
    let why = e.get_ref().and_then(|e| e.downcast_ref());
    matches!(
        why,
        Some(AlertReceived(HandshakeFailure | ProtocolVersion) | PeerIncompatible(_))
    )
}

impl Bao {
    /// Address and token come from this computer only (environment, git's user or system settings, `~/.vault-token`), never from the repository:
    /// whoever could change a repository could otherwise send the keys elsewhere.
    pub fn from_environment() -> Result<Bao> {
        let addr = setting(&["BAO_ADDR", "VAULT_ADDR"], "cflk.server")?.context(
            "no key server is named: set BAO_ADDR, or `git config --global cflk.server https://…`",
        )?;
        if !safe_address(&addr) {
            bail!("the key server has to be named with https://, or token and keys would travel openly: {addr}");
        }
        let token = Mutex::new(Token::ask()?);
        let mut tls =
            ureq::tls::TlsConfig::builder().root_certs(ureq::tls::RootCerts::PlatformVerifier);
        if let Some(ca) = setting(&["BAO_CACERT", "VAULT_CACERT"], "cflk.ca")? {
            let pem = std::fs::read(&ca).with_context(|| format!("the certificate {ca}"))?;
            let certs: Vec<_> = ureq::tls::parse_pem(&pem)
                .filter_map(|i| match i {
                    Ok(ureq::tls::PemItem::Certificate(c)) => Some(Ok(c)),
                    Ok(_) => None,
                    Err(e) => Some(Err(e)),
                })
                .collect::<Result<_, _>>()?;
            tls = tls.root_certs(ureq::tls::RootCerts::new_with_certs(&certs));
        }
        let tls = tls.unversioned_rustls_crypto_provider(std::sync::Arc::new(connection()?));
        let mut how = ureq::Agent::config_builder();
        if addr.starts_with("http://") {
            // it stays within this computer; a proxy named in the environment would carry token and keys openly to another one
            how = how.proxy(None);
        }
        let agent = how
            .tls_config(tls.build())
            .timeout_connect(Some(Duration::from_secs(5)))
            .timeout_global(Some(Duration::from_secs(30)))
            .http_status_as_error(false)
            .max_redirects(0) // a token is never carried to another address
            .build()
            .into();
        Ok(Bao {
            addr: addr.trim_end_matches('/').to_string(),
            namespace: namespace()?,
            mount: mount()?,
            token,
            agent,
        })
    }

    fn token(&self) -> MutexGuard<'_, Token> {
        self.token.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn post(&self, unit: &str, what: &str, body: Value) -> Result<Value> {
        // in one line: nobody else, and not `newer` either, may wait for this lock while the server is asked
        let token = self.token().text.clone();
        match self.post_with(&token, unit, what, &body) {
            Err(e) if matches!(e.downcast_ref(), Some(KeyError::NoRight(_))) => {
                match self.newer(&token)? {
                    Some(new) => self.post_with(&new, unit, what, &body),
                    None => Err(e),
                }
            }
            r => r,
        }
    }

    /// Another token than this one, which was refused. An archive is on its way for hours, and a token does not hold that long; but the server says the same then
    /// as to somebody who has no right. One that was asked for just now has not run out: so who has no right to twenty folders does not log in twenty times.
    fn newer(&self, refused: &str) -> Result<Option<Zeroizing<String>>> {
        let mut token = self.token();
        if token.text.as_str() == refused && token.since.elapsed() > Duration::from_secs(2) {
            *token = Token::ask()?;
        }
        Ok((token.text.as_str() != refused).then(|| token.text.clone()))
    }

    fn post_with(&self, token: &str, unit: &str, what: &str, body: &Value) -> Result<Value> {
        let (mount, key) = (&self.mount, key_name(unit));
        let way = match what {
            "rotate" => format!("{mount}/keys/{key}/rotate"),
            _ => format!("{mount}/{what}/{key}"),
        };
        let url = format!("{}/v1/{way}", self.addr);
        let mut ask = self.agent.post(&url).header("X-Vault-Token", token);
        if let Some(n) = &self.namespace {
            ask = ask.header("X-Vault-Namespace", n);
        }
        let mut r = ask
            .send_json(body)
            .map_err(|e| {
                let more = if too_old(&e) { "; it seems too old for the key exchange that withstands quantum computers (see cflk.classicTls in `cflk help`)" } else { "" };
                anyhow!(KeyError::Unreachable(format!("{e}{more}")))
            })?;
        let status = r.status().as_u16();
        let text = r
            .body_mut()
            .with_config()
            .limit(64 << 20)
            .read_to_string()
            .unwrap_or_default();
        match status {
            200..=299 => Ok(serde_json::from_str(&text).unwrap_or(Value::Null)),
            403 => Err(anyhow!(KeyError::NoRight(format!(
                "{what} with {}",
                key_name(unit)
            )))),
            500..=599 => Err(anyhow!(KeyError::Unreachable(format!("{status}")))), // sealed, starting, or a proxy without a server behind it
            // `min_decryption_version`, see rekey.rs
            _ if text.contains("disallowed by policy (too old)") => Err(anyhow!(KeyError::Wrong(
                "this was locked before the folder got its new key, and the server accepts nothing so old any more (`min_decryption_version`). `cflk open` brings the newest state; an old copy opens with the emergency key alone; and when the forge itself has nothing newer, an operator has to lower that number again".into()
            ))),
            _ => {
                let why = serde_json::from_str::<Value>(&text)
                    .ok()
                    .map(|v| v["errors"].to_string())
                    .unwrap_or_default();
                let why = format!("{status} {why}");
                Err(anyhow!(match status {
                    400 => KeyError::Wrong(why),
                    _ => KeyError::Other(why),
                }))
            }
        }
    }
}

impl KeyServer for Bao {
    fn create(&self, unit: &str) -> Result<()> {
        self.post(unit, "keys", json!({"type": "aes256-gcm96"}))
            .map(drop)
    }

    fn rotate(&self, unit: &str) -> Result<()> {
        self.post(unit, "rotate", json!({})).map(drop)
    }

    fn wrap(&self, unit: &str, place: &str, key: &[u8; 16]) -> Result<String> {
        let plain = Zeroizing::new(B64.encode(key));
        let v = self.post(
            unit,
            "encrypt",
            json!({"plaintext": plain.as_str(), "associated_data": B64.encode(place)}),
        )?;
        v["data"]["ciphertext"]
            .as_str()
            .map(String::from)
            .ok_or_else(|| anyhow!(KeyError::Other("no wrapped key in the answer".into())))
    }

    fn unwrap(&self, unit: &str, place: &str, wrapped: &str) -> Result<SmallKey> {
        let v = self.post(
            unit,
            "decrypt",
            json!({"ciphertext": wrapped, "associated_data": B64.encode(place)}),
        )?;
        let text = v["data"]["plaintext"]
            .as_str()
            .ok_or_else(|| anyhow!(KeyError::Other("no key in the answer".into())))?;
        let key = Zeroizing::new(B64.decode(text)?);
        Ok(Zeroizing::new(
            <[u8; 16]>::try_from(key.as_slice())
                .context("the key server gave a key of the wrong length")?,
        ))
    }
}

/// Without a key server: `CFLK_EMERGENCY_FILE` names the file with the secret halves.
struct Emergency(Vec<age::pq::Identity>);

impl KeyServer for Emergency {
    fn create(&self, _: &str) -> Result<()> {
        bail!("with the emergency key folders are only opened, not locked")
    }
    fn rotate(&self, _: &str) -> Result<()> {
        bail!("with the emergency key folders are only opened, not locked")
    }
    fn wrap(&self, _: &str, _: &str, _: &[u8; 16]) -> Result<String> {
        bail!("with the emergency key folders are only opened, not locked")
    }
    fn unwrap(&self, _: &str, _: &str, _: &str) -> Result<SmallKey> {
        bail!("the emergency key does not ask the key server")
    }
    fn emergency(&self) -> Option<&[age::pq::Identity]> {
        Some(&self.0)
    }
}

pub fn from_environment() -> Result<Box<dyn KeyServer>> {
    match std::env::var_os("CFLK_EMERGENCY_FILE") {
        Some(f) => {
            let text = Zeroizing::new(
                std::fs::read_to_string(&f)
                    .with_context(|| format!("the emergency key file {}", f.display()))?,
            );
            Ok(Box::new(Emergency(crate::seal::emergency_identities(
                &text,
            )?)))
        }
        None => Ok(Box::new(Bao::from_environment()?)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_token_only_travels_encrypted() {
        for good in [
            "https://bao.example",
            "https://bao.example:8200/x",
            "http://127.0.0.1:8200",
            "http://localhost",
            "http://[::1]:8200",
        ] {
            assert!(safe_address(good), "{good}");
        }
        for bad in [
            "http://bao.example",
            "http://127.0.0.1.example",
            "http://localhost.example:80",
            "http://127.0.0.1@evil.example",
            "bao.example",
            "ftp://localhost",
        ] {
            assert!(!safe_address(bad), "{bad}");
        }
    }

    /// A key server that gives one answer to everything.
    struct Says(fn() -> Result<SmallKey>);
    impl KeyServer for Says {
        fn create(&self, _: &str) -> Result<()> {
            unreachable!()
        }
        fn rotate(&self, _: &str) -> Result<()> {
            unreachable!()
        }
        fn wrap(&self, _: &str, _: &str, _: &[u8; 16]) -> Result<String> {
            unreachable!()
        }
        fn unwrap(&self, _: &str, _: &str, _: &str) -> Result<SmallKey> {
            self.0()
        }
    }

    #[test]
    fn what_no_key_opens_tells_whether_somebody_may_open() {
        let says = |answer| lets_open(&Says(answer), "u").ok();
        assert_eq!(
            says(|| Err(KeyError::NoRight("".into()).into())),
            Some(false)
        );
        // it does not fit, so it was looked at
        assert_eq!(says(|| Err(KeyError::Wrong("".into()).into())), Some(true));
        // everything else says nothing: a server that is closed, one that has too much to do, a program that was to give a new token and cannot
        assert_eq!(
            says(|| Err(KeyError::Unreachable("503".into()).into())),
            None
        );
        assert_eq!(says(|| Err(KeyError::Other("429".into()).into())), None);
        assert_eq!(says(|| bail!("cflk.tokenCommand: exit status: 1")), None);
    }

    /// There is no server here and no way to get a token: whoever asks for one gets an error.
    #[test]
    fn a_new_token_is_only_asked_for_when_the_refused_one_may_have_run_out() {
        let bao = |text: &str, since| Bao {
            addr: String::new(),
            namespace: None,
            mount: String::new(),
            token: Mutex::new(Token {
                text: Zeroizing::new(text.into()),
                since,
            }),
            agent: ureq::agent(),
        };
        let now = Instant::now();
        assert!(bao("a", now).newer("a").unwrap().is_none());
        // somebody beside us has just got another one
        let new = bao("b", now).newer("a").unwrap();
        assert_eq!(new.unwrap().as_str(), "b");
    }

    #[test]
    fn only_the_key_exchange_that_withstands_a_quantum_computer_is_offered() {
        let how = connection().unwrap();
        assert_eq!(how.kx_groups.len(), 1);
        assert!(!how.cipher_suites.is_empty());
    }
}
