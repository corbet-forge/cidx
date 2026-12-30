//! A small world for the tests: a forge (a bare repository), people with a home folder and a clone each, and a stand-in for the key server that
//! speaks the same requests as OpenBao's `transit` engine. Everything runs as the real program, called as a person or git calls it.

#![allow(dead_code)] // each test program uses its own part

pub mod lfs;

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
    /// (person, key name) that may not be used; or (person, key name + "/rotate")
    pub refused: HashSet<(String, String)>,
    /// The newest version of a key, and the oldest one that still opens; both are 1 when nobody has changed them.
    pub versions: HashMap<String, (u32, u32)>,
    /// What it answers when somebody wants a new version, and does nothing.
    pub instead: Option<(u16, &'static str)>,
    pub off: bool,
    pub asked: usize,
    /// How long (in milliseconds) a token holds that says when it was made: `anna@<since 1970>`.
    pub holds: Option<u128>,
    /// What it says to the next questions, whatever they are: 403 for a login that has run out and is renewed right after that, 429 when it has too much to do.
    pub next: Vec<u16>,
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
    let (person, made) = person.split_once('@').unwrap_or((person, ""));
    let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_millis();
    let old = |holds| made.parse().is_ok_and(|made: u128| made + holds < now);
    if k.holds.is_some_and(old) {
        return (403, json!({"errors": ["permission denied"]}));
    }
    if !k.next.is_empty() {
        return (k.next.remove(0), json!({"errors": ["not now"]}));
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
    let (newest, oldest) = *k.versions.get(&name).unwrap_or(&(1, 1));
    match (what.as_str(), w.next()) {
        ("keys", None) => {
            k.names.insert(name);
            (200, json!({}))
        }
        ("keys", Some("rotate")) if k.names.contains(&name) => {
            if k.refused
                .contains(&(person.into(), format!("{name}/rotate")))
            {
                let no = "1 error occurred:\n\t* permission denied\n\n";
                return (403, json!({"errors": [no]}));
            }
            if let Some((status, why)) = k.instead {
                return (status, json!({"errors": [why]}));
            }
            k.versions.insert(name, (newest + 1, oldest));
            (200, json!({"data": {"latest_version": newest + 1}}))
        }
        ("encrypt", None) if k.names.contains(&name) => {
            let c = format!(
                "vault:v{newest}:{}",
                B64.encode(format!("{:040}", k.wrapped.len()))
            );
            k.wrapped.insert(
                c.clone(),
                (name, text("associated_data"), text("plaintext")),
            );
            (200, json!({"data": {"ciphertext": c}}))
        }
        ("decrypt", None) if version(&text("ciphertext")) < oldest => (
            400,
            json!({"errors": ["ciphertext or signature version is disallowed by policy (too old)"]}),
        ),
        ("decrypt", None) => match k.wrapped.get(&text("ciphertext")) {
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

/// `vault:v2:…` is 2.
pub fn version(wrapped: &str) -> u32 {
    let mut parts = wrapped.split(':').skip(1);
    parts.next().unwrap()[1..].parse().unwrap()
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

/// Git answers in this language, where it is installed. The last two say where a git from nix finds the languages.
pub fn speaks(c: &mut Command, language: &std::ffi::OsStr) {
    c.env("LANGUAGE", language).env("LANG", "en_US.UTF-8");
    for n in ["LOCALE_ARCHIVE", "LOCALE_ARCHIVE_2_27"] {
        c.envs(std::env::var_os(n).map(|at| (n, at)));
    }
}

/// A folder for a world. In memory where there is some: they are small, many at a time, and each of them flushes all day, which writes terabytes to the disk in a
/// week and makes every test wait. `CFLK_DISK=1` puts them on the disk all the same; that is due before a release.
fn somewhere() -> tempfile::TempDir {
    let memory = Path::new("/dev/shm");
    if std::env::var_os("CFLK_DISK").is_some() || !memory.is_dir() {
        return tempfile::tempdir().unwrap();
    }
    // a test that was killed leaves its worlds behind, and memory is not cleared by anybody
    static CLEARED: std::sync::Once = std::sync::Once::new();
    CLEARED.call_once(|| {
        for e in std::fs::read_dir(memory).unwrap().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let of = name
                .strip_prefix("cflk-test-")
                .and_then(|n| n.split_once('-'));
            if of.is_some_and(|(pid, _)| !Path::new("/proc").join(pid).exists()) {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    });
    let name = format!("cflk-test-{}-", std::process::id());
    let how = tempfile::Builder::new().prefix(&name).tempdir_in(memory);
    how.unwrap()
}

impl World {
    pub fn new() -> World {
        World::named_by(&[])
    }

    /// `names`: how git shall name contents in this repository, `--object-format=sha256`.
    pub fn named_by(names: &[&str]) -> World {
        let dir = somewhere();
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
        let init = ["init", "-q", "--bare", "--initial-branch=main"];
        w.git(&[&init, names, &["forge.git"]].concat());
        for (k, v) in [
            ("uploadpack.allowFilter", "true"),
            ("uploadpack.allowAnySHA1InWant", "true"),
            ("transfer.unpackLimit", "1"),
            ("maintenance.auto", "false"), // or it goes on in the background, while a test copies all of it
            ("lfs.storage", "lfs"),        // whatever is set on this computer
        ] {
            w.git(&["-C", "forge.git", "config", k, v]);
        }
        w
    }

    fn command(&self, program: &str, home: &Path) -> Command {
        let mut c = Command::new(program);
        c.env_clear()
            .env("HOME", home)
            .env("GIT_TERMINAL_PROMPT", "0");
        // `CFLK_SETTINGS=<file> cargo test`: all of it with other git settings (settings/odd), or with those of a certain computer
        match std::env::var_os("CFLK_SETTINGS") {
            Some(file) => c.env("GIT_CONFIG_SYSTEM", std::path::absolute(file).unwrap()),
            None => c.env("GIT_CONFIG_NOSYSTEM", "1"),
        };
        // `CFLK_LANGUAGE=de cargo test`: all of it with a git that speaks another language
        if let Some(l) = std::env::var_os("CFLK_LANGUAGE") {
            speaks(&mut c, &l);
        }
        // `GIT_DEFAULT_HASH=sha256 cargo test`: all of it in repositories with the new kind of names
        if let Some(kind) = std::env::var_os("GIT_DEFAULT_HASH") {
            c.env("GIT_DEFAULT_HASH", kind);
        }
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
        let hook = self.forge().join("hooks/pre-receive");
        if !on {
            return std::fs::remove_file(hook).unwrap();
        }
        std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
        script(&hook, "#!/bin/sh\necho no room; exit 1\n");
    }

    pub fn forge(&self) -> PathBuf {
        self.dir.path().join("forge.git")
    }

    pub fn git(&self, args: &[&str]) -> String {
        good(self.ask(args), args)
    }

    fn ask(&self, args: &[&str]) -> Output {
        let mut c = self.command("git", self.dir.path());
        // a bare repository is named, not found: git can be told to refuse the others (`safe.bareRepository = explicit`)
        if let ["-C", bare, ..] = args {
            c.env("GIT_DIR", self.dir.path().join(bare));
        }
        c.current_dir(self.dir.path()).args(args).output().unwrap()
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
        let mut all = String::new();
        for (section, name, value) in [
            ("user", "name", name),
            ("user", "email", "x@example.invalid"),
            ("cflk", "server", &self.addr),
            ("cflk", "tokenCommand", &format!("echo {who}")),
            ("cflk", "emergency", &self.emergency),
            ("init", "defaultBranch", "main"),
            ("lfs", "locksverify", "false"),
            // as `git lfs install` does it, once on every computer: so it counts in all repositories
            ("filter \"lfs\"", "clean", "git-lfs clean -- %f"),
            ("filter \"lfs\"", "smudge", "git-lfs smudge -- %f"),
            ("filter \"lfs\"", "process", "git-lfs filter-process"),
            ("filter \"lfs\"", "required", "true"),
        ] {
            all.push_str(&format!("[{section}]\n\t{name} = \"{value}\"\n"));
        }
        std::fs::write(p.home.join(".gitconfig"), all).unwrap();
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
        let o = self.ask(&["-C", "forge.git", "cat-file", "blob", what]);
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
            let one = self.ask(&["-C", "forge.git", "cat-file", kind.trim(), id]);
            out.extend(one.stdout);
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

/// A script that is started right away. `cp` writes it and not this process: another test may start something in that very moment, which takes every open file along for an instant,
/// and what is still open for writing cannot be run ("Text file busy").
pub fn script(at: &Path, text: &str) {
    use std::os::unix::fs::PermissionsExt;
    let draft = at.with_extension("draft");
    std::fs::write(&draft, text).unwrap();
    std::fs::set_permissions(&draft, std::fs::Permissions::from_mode(0o755)).unwrap();
    let _ = std::fs::remove_file(at); // there may be none yet
    let mut cp = Command::new("cp");
    good(cp.arg("-p").args([&draft, at]).output().unwrap(), &["cp"]);
    std::fs::remove_file(draft).unwrap();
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

    /// From now on this one works in a further working copy (`git worktree`) on the other one's computer.
    pub fn sits_beside(&mut self, other: &Person) {
        let repo = other.home.join("beside");
        other.run("git", &["worktree", "add", "-q", repo.to_str().unwrap()]);
        (self.home, self.repo) = (other.home.clone(), repo);
    }

    /// Where the repositories of the locked folders lie that are open in this working copy.
    pub fn inside(&self) -> PathBuf {
        let git = self.repo.join(".git");
        let Ok(text) = std::fs::read_to_string(&git) else {
            return git.join("cflk");
        };
        // "gitdir: <the first one>/.git/worktrees/<name>"
        let at = Path::new(text.trim().strip_prefix("gitdir: ").unwrap());
        let common = at.ancestors().nth(2).unwrap();
        common.join("cflk/worktrees").join(at.file_name().unwrap())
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

    /// Changes what this computer remembers about a locked folder: as a kill at the wrong moment would have left it.
    pub fn remembers(&self, place: &str, key: &str, value: Value) {
        let at = self.repo.join(".git/cflk").join(self.id(place));
        let at = at.join("memo.json");
        let mut memo: Value = serde_json::from_slice(&std::fs::read(&at).unwrap()).unwrap();
        // a mark that is not set does not stand in it
        let known = !memo[key].is_null() || value == true;
        assert!(known, "{key} is not in {memo}");
        memo[key] = value;
        std::fs::write(at, memo.to_string()).unwrap();
    }

    /// An ordinary repository with one file, pushed.
    pub fn begin(&self) {
        self.write("README.md", "open to everybody\n");
        self.run("git", &["add", "."]);
        self.run("git", &["commit", "-qm", "first"]);
        self.run("git", &["push", "-q", "origin", "HEAD:main"]);
    }
}

/// How often git asks the forge something when it pushes this, apart from the push itself.
pub fn asks(p: &Person, args: &[&str], well: bool) -> (Vec<String>, String) {
    let trace = p.home.join("trace");
    let mut c = p.command("git", &[&["push", "-q"], args].concat());
    let o = c.env("GIT_TRACE", &trace).output().unwrap();
    let said = String::from_utf8_lossy(&o.stderr).into_owned();
    assert_eq!(o.status.success(), well, "{args:?}: {said}");
    let all = std::fs::read_to_string(&trace).unwrap();
    std::fs::remove_file(&trace).unwrap();
    let of = |l: &str| {
        Some(
            l.split_once("built-in: git ")?
                .1
                .split(' ')
                .next()?
                .to_string(),
        )
    };
    let all = all.lines().filter_map(of);
    let all = all.filter(|c| ["fetch", "ls-remote"].contains(&&**c));
    (all.collect(), said)
}

/// A push of somebody who does not have the guard. On a computer where it is set for everything it would hold this back, and rightly so.
pub const ALL_THE_SAME: [&str; 4] = ["-c", "hook.cflk-push.enabled=false", "push", "-q"];

/// The guard for the whole computer of this person, as the README has it.
pub fn everywhere(p: &Person) {
    for (what, value) in [("event", "pre-push"), ("command", "cflk hook pre-push")] {
        let name = format!("hook.cflk-push.{what}");
        p.run("git", &["config", "--global", &name, value]);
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

/// A number that was not there before.
pub fn next() -> usize {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static N: AtomicUsize = AtomicUsize::new(0);
    N.fetch_add(1, Ordering::Relaxed)
}

/// Everything once more, as it is at this moment: the forge, and these people with their computers.
pub fn twins<'a, const N: usize>(w: &'a World, people: [&Person; N]) -> [Person<'a>; N] {
    let dir = w.dir.path().join(format!("twin-{}", next()));
    std::fs::create_dir(&dir).unwrap();
    let mut c = Command::new("cp");
    c.arg("-a").arg(w.forge()).args(people.map(|p| &p.home));
    good(c.arg(&dir).output().unwrap(), &["cp"]);
    people.map(|p| {
        let home = dir.join(p.home.file_name().unwrap());
        let repo = home.join("work");
        let set = repo.join(".git/config");
        let text = std::fs::read_to_string(&set).unwrap();
        let [old, new] = [w.forge(), dir.join("forge.git")].map(|f| f.display().to_string());
        assert_eq!(text.matches(&old).count(), 1);
        std::fs::write(set, text.replace(&old, &new)).unwrap();
        Person {
            world: w,
            name: p.name.clone(),
            home,
            repo,
            more: p.more.clone(),
        }
    })
}

/// It dies at the n-th moment in which files change their place (`place::between`). False: it came to its end before.
pub fn dies_at(p: &Person, n: usize, args: &[&str]) -> bool {
    use std::os::unix::process::ExitStatusExt;
    let mut c = p.command("cflk", args);
    let o = c.env("CFLK_DIES_AT", n.to_string()).output().unwrap();
    o.status.signal() == Some(9)
}

/// What happens by chance happens again with the same number.
pub struct Dice(u64);

impl Dice {
    pub fn new(number: usize) -> Dice {
        // numbers that lie close together shall not begin alike, and zero would stay zero
        Dice((number as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1)
    }
    pub fn next(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 20) as usize % n
    }
    pub fn of<'a, T>(&mut self, all: &'a [T]) -> &'a T {
        &all[self.next(all.len())]
    }
}

/// A name that git writes in quotes, and with other signs, wherever it is not told to leave that.
pub const ODD: &str = "\u{e4} \"b\"\t.txt";

pub fn program(name: &str) -> Option<PathBuf> {
    let all = std::env::var_os("PATH").unwrap();
    std::env::split_paths(&all)
        .map(|d| d.join(name))
        .find(|p| p.exists())
}

/// A `git` that does something wrong once, at the first call that contains `at`; or at a later one, when `wrong` says `LATER` first (and goes on from there
/// with the next such call).
pub fn bad_git(p: &Person, at: &str, wrong: &str) -> String {
    let dir = p.home.join("bad");
    std::fs::create_dir_all(&dir).unwrap();
    let real = std::env::split_paths(&std::env::var_os("PATH").unwrap())
        .map(|d| d.join("git"))
        .find(|g| g.exists())
        .unwrap();
    let (real, done) = (real.display(), dir.join("done"));
    let text = format!("#!/bin/sh\ncase \"$*\" in *'{at}'*) if [ ! -e '{0}' ]; then : > '{0}'; {wrong}; fi;; esac\nexec {real} \"$@\"\n", done.display());
    let later = format!("{{ rm '{0}'; exec {real} \"$@\"; }}", done.display());
    let text = text.replace("LATER", &later);
    script(&dir.join("git"), &text.replace("REAL", &real.to_string()));
    dir.display().to_string()
}

pub fn with_bad_git(p: &Person, dir: &str, args: &[&str]) -> (bool, String) {
    let mut c = p.command("cflk", args);
    let path = c
        .get_envs()
        .find(|(k, _)| *k == "PATH")
        .and_then(|(_, v)| v)
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    let o = c.env("PATH", format!("{dir}:{path}")).output().unwrap();
    assert!(
        Path::new(dir).join("done").exists(),
        "the bad moment never came"
    );
    (
        o.status.success(),
        String::from_utf8_lossy(&o.stderr).into_owned(),
    )
}
