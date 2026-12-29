//! A small world for the tests: a forge (a bare repository), people with a home folder and a clone each, and a stand-in for the key server that
//! speaks the same requests as OpenBao's `transit` engine. Everything runs as the real program, called as a person or git calls it.

#![allow(dead_code)] // each test program uses its own part

use base64::{engine::general_purpose::STANDARD as B64, Engine};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::{Arc, Mutex},
};

#[derive(Default)]
pub struct Keys {
    /// wrapped text -> (key name, associated data, plain text)
    wrapped: HashMap<String, (String, String, String)>,
    names: HashSet<String>,
    /// (person, key name) that may not be used
    pub refused: HashSet<(String, String)>,
    pub off: bool,
    pub asked: usize,
}

pub struct World {
    pub dir: tempfile::TempDir,
    pub keys: Arc<Mutex<Keys>>,
    addr: String,
    emergency: String,
}

pub struct Person<'a> {
    pub world: &'a World,
    pub name: String,
    pub home: PathBuf,
    pub repo: PathBuf,
    pub more: Vec<(String, String)>,
}

fn answer(keys: &Mutex<Keys>, person: &str, path: &str, body: &Value) -> (u16, Value) {
    let mut k = keys.lock().unwrap();
    k.asked += 1;
    if k.off {
        return (503, json!({"errors": ["Vault is sealed"]}));
    }
    let mut w = path.trim_start_matches("/v1/transit/").split('/');
    let (what, name) = (w.next().unwrap().to_string(), w.next().unwrap().to_string());
    if k.refused.contains(&(person.into(), name.clone())) {
        return (
            403,
            json!({"errors": ["1 error occurred:\n\t* permission denied\n\n"]}),
        );
    }
    let text = |f: &str| body[f].as_str().unwrap_or("").to_string();
    match what.as_str() {
        "keys" => {
            k.names.insert(name);
            (200, json!({}))
        }
        "encrypt" if k.names.contains(&name) => {
            let c = format!(
                "vault:v1:{}",
                B64.encode(format!("{:040}", k.wrapped.len()))
            );
            k.wrapped.insert(
                c.clone(),
                (name, text("associated_data"), text("plaintext")),
            );
            (200, json!({"data": {"ciphertext": c}}))
        }
        "decrypt" => match k.wrapped.get(&text("ciphertext")) {
            Some((n, a, p)) if *n == name && *a == text("associated_data") => {
                (200, json!({"data": {"plaintext": p}}))
            }
            _ => (
                400,
                json!({"errors": ["cipher: message authentication failed"]}),
            ),
        },
        _ => (400, json!({"errors": ["encryption key not found"]})),
    }
}

fn serve(l: TcpListener, keys: Arc<Mutex<Keys>>) {
    for c in l.incoming() {
        let (Ok(c), keys) = (c, keys.clone()) else {
            continue;
        };
        std::thread::spawn(move || {
            let mut r = BufReader::new(c.try_clone().unwrap());
            let mut to = c;
            loop {
                let mut first = String::new();
                if r.read_line(&mut first).unwrap_or(0) == 0 {
                    return;
                }
                let (mut size, mut person) = (0, String::new());
                loop {
                    let mut h = String::new();
                    r.read_line(&mut h).unwrap();
                    let Some((k, v)) = h.trim().split_once(':') else {
                        break;
                    };
                    match k.to_ascii_lowercase().as_str() {
                        "content-length" => size = v.trim().parse().unwrap(),
                        "x-vault-token" => person = v.trim().into(),
                        _ => {}
                    }
                }
                let mut body = vec![0; size];
                r.read_exact(&mut body).unwrap();
                let (status, v) = answer(
                    &keys,
                    &person,
                    first.split(' ').nth(1).unwrap(),
                    &serde_json::from_slice(&body).unwrap(),
                );
                let v = v.to_string();
                if write!(to, "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{v}", v.len()).is_err() {
                    return;
                }
            }
        });
    }
}

impl World {
    pub fn new() -> World {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        for n in ["cflk", "git-remote-cflk"] {
            std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_cflk"), bin.join(n)).unwrap();
        }
        let keys = Arc::new(Mutex::new(Keys::default()));
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = format!("http://{}", l.local_addr().unwrap());
        let k = keys.clone();
        std::thread::spawn(move || serve(l, k));
        let id = age::pq::Identity::generate();
        use age::secrecy::ExposeSecret;
        std::fs::write(
            dir.path().join("emergency"),
            format!("# for the test\n{}\n", id.to_string().expose_secret()),
        )
        .unwrap();
        let w = World {
            emergency: id.to_public().to_string(),
            dir,
            keys,
            addr,
        };
        // the forge, set up as Forgejo sets up its repositories
        w.git(&["init", "-q", "--bare", "--initial-branch=main", "forge.git"]);
        for (k, v) in [
            ("uploadpack.allowFilter", "true"),
            ("uploadpack.allowAnySHA1InWant", "true"),
            ("transfer.unpackLimit", "1"),
        ] {
            w.git(&["-C", "forge.git", "config", k, v]);
        }
        w
    }

    fn command(&self, program: &str, home: &Path) -> Command {
        let mut c = Command::new(program);
        c.env_clear()
            .env("HOME", home)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_TERMINAL_PROMPT", "0");
        c.env(
            "PATH",
            format!(
                "{}:{}",
                self.dir.path().join("bin").display(),
                std::env::var("PATH").unwrap()
            ),
        );
        c
    }

    /// The forge takes big files, but no push.
    pub fn refuse(&self, on: bool) {
        use std::os::unix::fs::PermissionsExt;
        let hook = self.forge().join("hooks/pre-receive");
        if !on {
            return std::fs::remove_file(hook).unwrap();
        }
        std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
        std::fs::write(&hook, "#!/bin/sh\necho no room; exit 1\n").unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    pub fn forge(&self) -> PathBuf {
        self.dir.path().join("forge.git")
    }

    pub fn git(&self, args: &[&str]) -> String {
        good(
            self.command("git", self.dir.path())
                .current_dir(self.dir.path())
                .args(args)
                .output()
                .unwrap(),
            args,
        )
    }

    /// Somebody with a home folder and a clone of the repository.
    pub fn person(&self, name: &str) -> Person<'_> {
        let home = self.dir.path().join("home").join(name);
        std::fs::create_dir_all(&home).unwrap();
        let p = Person {
            world: self,
            name: name.into(),
            repo: home.join("work"),
            home,
            more: vec![],
        };
        let who = name.trim_end_matches(|c: char| c.is_ascii_digit()); // anna and anna2: one person, two computers
        for (k, v) in [
            ("user.name", name),
            ("user.email", "x@example.invalid"),
            ("cflk.server", &self.addr),
            ("cflk.tokenCommand", &format!("echo {who}")),
            ("cflk.emergency", &self.emergency),
            ("init.defaultBranch", "main"),
            ("lfs.locksverify", "false"),
        ] {
            good(
                self.command("git", &p.home)
                    .args(["config", "--global", k, v])
                    .output()
                    .unwrap(),
                &[k],
            );
        }
        let url = format!("file://{}", self.forge().display());
        good(
            self.command("git", &p.home)
                .args(["clone", "-q", &url])
                .arg(&p.repo)
                .output()
                .unwrap(),
            &["clone"],
        );
        p
    }

    /// The bytes of one object at the forge.
    pub fn all_of(&self, what: &str) -> Vec<u8> {
        let o = self
            .command("git", self.dir.path())
            .current_dir(self.dir.path())
            .args(["-C", "forge.git", "cat-file", "blob", what])
            .output()
            .unwrap();
        assert!(o.status.success(), "{what}");
        o.stdout
    }

    /// Everything the forge holds, unpacked, as one long text: what somebody who runs the forge can read.
    pub fn all_the_forge_sees(&self) -> Vec<u8> {
        let ids = self.git(&[
            "-C",
            "forge.git",
            "cat-file",
            "--batch-all-objects",
            "--batch-check=%(objectname)",
        ]);
        let mut out = Vec::new();
        for id in ids.lines() {
            let kind = self.git(&["-C", "forge.git", "cat-file", "-t", id]);
            out.extend(
                self.command("git", self.dir.path())
                    .current_dir(self.dir.path())
                    .args(["-C", "forge.git", "cat-file", kind.trim(), id])
                    .output()
                    .unwrap()
                    .stdout,
            );
        }
        out.extend(self.git(&["-C", "forge.git", "for-each-ref"]).bytes());
        for f in files(&self.forge().join("lfs")) {
            out.extend(std::fs::read(f).unwrap());
        }
        out
    }
}

pub fn files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).into_iter().flatten() {
        let p = e.unwrap().path();
        if p.is_dir() {
            out.extend(files(&p));
        } else {
            out.push(p);
        }
    }
    out
}

pub fn good(o: Output, what: &[&str]) -> String {
    assert!(
        o.status.success(),
        "{what:?}: {}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8_lossy(&o.stdout).into_owned()
}

pub fn holds(all: &[u8], text: &str) -> bool {
    all.windows(text.len()).any(|w| w == text.as_bytes())
}

impl Person<'_> {
    pub fn command(&self, program: &str, args: &[&str]) -> Command {
        let mut c = self.world.command(program, &self.home);
        c.current_dir(&self.repo)
            .args(args)
            .envs(self.more.iter().cloned());
        c
    }

    /// Runs, and gives what was said on both channels; it has to go well.
    pub fn run(&self, program: &str, args: &[&str]) -> String {
        let o = self.command(program, args).output().unwrap();
        let told = String::from_utf8_lossy(&o.stderr).into_owned();
        good(o, args) + &told
    }

    /// Runs, and gives what was said; it has to fail.
    pub fn fails(&self, program: &str, args: &[&str]) -> String {
        let o = self.command(program, args).output().unwrap();
        assert!(!o.status.success(), "{args:?} should have failed");
        String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr)
    }

    pub fn write(&self, name: &str, text: impl AsRef<[u8]>) {
        let p = self.repo.join(name);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    pub fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.repo.join(name)).unwrap_or_else(|e| panic!("{name}: {e}"))
    }

    pub fn has(&self, name: &str) -> bool {
        self.repo.join(name).exists()
    }

    /// The number of a locked folder, from `cflk status`.
    pub fn id(&self, place: &str) -> String {
        let s = self.run("cflk", &["status"]);
        let l = s
            .lines()
            .find(|l| l.split_whitespace().nth(2) == Some(place))
            .unwrap_or_else(|| panic!("{place} not in {s}"));
        l.split_whitespace()
            .nth(1)
            .unwrap()
            .trim_start_matches("cflk-")
            .to_string()
    }

    /// An ordinary repository with one file, pushed.
    pub fn begin(&self) {
        self.write("README.md", "open to everybody\n");
        self.run("git", &["add", "."]);
        self.run("git", &["commit", "-qm", "first"]);
        self.run("git", &["push", "-q", "origin", "HEAD:main"]);
    }
}

pub fn lfs_is_here() -> bool {
    let here = Command::new("git").args(["lfs", "version"]).output();
    let here = here.is_ok_and(|o| o.status.success());
    if !here {
        eprintln!("git-lfs is not installed: not tested");
    }
    here
}
