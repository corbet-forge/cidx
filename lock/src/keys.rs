//! The key server. Every locked folder has one key there, named `cflk-<number>`; it never leaves the server. What travels is the small random key
//! of a single locked thing: wrapped by the folder's key when it is written, unwrapped again for whoever has the right to it.

use anyhow::{anyhow, bail, Context, Result};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use serde_json::{json, Value};
use std::{fmt, path::PathBuf, time::Duration};
use zeroize::Zeroizing;

pub type SmallKey = Zeroizing<[u8; 16]>;

/// Why a key could not be had. The three cases call for different acts of the person, so they stay apart.
#[derive(Debug)]
pub enum KeyError {
    NoRight(String),
    Unreachable(String),
    Other(String),
}

impl fmt::Display for KeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            KeyError::NoRight(what) => write!(f, "no right to {what}"),
            KeyError::Unreachable(why) => write!(f, "the key server does not answer: {why}"),
            KeyError::Other(why) => write!(f, "the key server refused: {why}"),
        }
    }
}
impl std::error::Error for KeyError {}

pub trait KeyServer {
    fn create(&self, unit: &str) -> Result<()>;
    /// Wraps a small key with the folder's key. `place` says what the small key is for; the same `place` is needed to unwrap it, so the forge
    /// cannot pass one locked thing off as another.
    fn wrap(&self, unit: &str, place: &str, key: &[u8; 16]) -> Result<String>;
    fn unwrap(&self, unit: &str, place: &str, wrapped: &str) -> Result<SmallKey>;
    /// The secret halves of the emergency keys, when the key server is lost: they open everything and lock nothing.
    fn emergency(&self) -> Option<&[Box<dyn age::Identity>]> {
        None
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
    token: Zeroizing<String>,
    agent: ureq::Agent,
}

fn setting(names: &[&str], git_key: &str) -> Option<String> {
    names
        .iter()
        .find_map(|n| std::env::var(n).ok().filter(|v| !v.is_empty()))
        .or_else(|| crate::git::user_config(git_key))
}

/// The name of the `transit` engine; also in the rules `cflk rule` prints, which would otherwise give a right to nothing.
pub fn mount() -> String {
    setting(&["CFLK_MOUNT"], "cflk.mount").unwrap_or_else(|| "transit".into())
}

impl Bao {
    /// Address and token come from this computer only (environment, git's user or system settings, `~/.vault-token`), never from the repository:
    /// whoever could change a repository could otherwise send the keys elsewhere.
    pub fn from_environment() -> Result<Bao> {
        let addr = setting(&["BAO_ADDR", "VAULT_ADDR"], "cflk.server").context(
            "no key server is named: set BAO_ADDR, or `git config --global cflk.server https://…`",
        )?;
        let token = match setting(&["BAO_TOKEN", "VAULT_TOKEN"], "") {
            Some(t) => t,
            None => match crate::git::user_config("cflk.tokenCommand") {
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
        let mut tls =
            ureq::tls::TlsConfig::builder().root_certs(ureq::tls::RootCerts::PlatformVerifier);
        if let Some(ca) = setting(&["BAO_CACERT", "VAULT_CACERT"], "cflk.ca") {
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
        let tls = tls.unversioned_rustls_crypto_provider(std::sync::Arc::new(
            rustls_graviola::default_provider(),
        ));
        let agent = ureq::Agent::config_builder()
            .tls_config(tls.build())
            .timeout_connect(Some(Duration::from_secs(5)))
            .timeout_global(Some(Duration::from_secs(30)))
            .http_status_as_error(false)
            .max_redirects(0) // a token is never carried to another address
            .build()
            .into();
        Ok(Bao {
            addr: addr.trim_end_matches('/').to_string(),
            namespace: setting(&["BAO_NAMESPACE", "VAULT_NAMESPACE"], "cflk.namespace"),
            mount: mount(),
            token: Zeroizing::new(token.trim().to_string()),
            agent,
        })
    }

    fn post(&self, unit: &str, what: &str, body: Value) -> Result<Value> {
        let url = format!("{}/v1/{}/{what}/{}", self.addr, self.mount, key_name(unit));
        let mut ask = self
            .agent
            .post(&url)
            .header("X-Vault-Token", self.token.as_str());
        if let Some(n) = &self.namespace {
            ask = ask.header("X-Vault-Namespace", n);
        }
        let mut r = ask
            .send_json(&body)
            .map_err(|e| anyhow!(KeyError::Unreachable(e.to_string())))?;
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
            _ => {
                let why = serde_json::from_str::<Value>(&text)
                    .ok()
                    .map(|v| v["errors"].to_string())
                    .unwrap_or_default();
                Err(anyhow!(KeyError::Other(format!("{status} {why}"))))
            }
        }
    }
}

impl KeyServer for Bao {
    fn create(&self, unit: &str) -> Result<()> {
        self.post(unit, "keys", json!({"type": "aes256-gcm96"}))
            .map(drop)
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
struct Emergency(Vec<Box<dyn age::Identity>>);

impl KeyServer for Emergency {
    fn create(&self, _: &str) -> Result<()> {
        bail!("with the emergency key folders are only opened, not locked")
    }
    fn wrap(&self, _: &str, _: &str, _: &[u8; 16]) -> Result<String> {
        bail!("with the emergency key folders are only opened, not locked")
    }
    fn unwrap(&self, _: &str, _: &str, _: &str) -> Result<SmallKey> {
        bail!("the emergency key does not ask the key server")
    }
    fn emergency(&self) -> Option<&[Box<dyn age::Identity>]> {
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
