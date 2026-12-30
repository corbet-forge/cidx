//! Running git in one certain repository, whatever repository the caller itself was started in.

use crate::{
    place::{beside, mark},
    unit::split,
};
use anyhow::{anyhow, bail, ensure, Context, Result};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    io::{
        BufRead, BufReader,
        ErrorKind::{InvalidInput, NotFound, Unsupported},
        Read, Seek, Write,
    },
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex, OnceLock, PoisonError},
};

/// What git sets for its children and what would send our own calls to the wrong repository (`git rev-parse --local-env-vars`, without the two that
/// carry `git -c` settings such as credentials: those are meant for us too).
const FOREIGN: [&str; 13] = [
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
    "GIT_CONFIG",
    "GIT_OBJECT_DIRECTORY",
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_IMPLICIT_WORK_TREE",
    "GIT_GRAFT_FILE",
    "GIT_INDEX_FILE",
    "GIT_NO_REPLACE_OBJECTS",
    "GIT_REPLACE_REF_BASE",
    "GIT_PREFIX",
    "GIT_SHALLOW_FILE",
    "GIT_COMMON_DIR",
];

/// What opens locked folders. Our own calls of git need none of it, so git, its hooks and its helpers do not get to see it.
pub const SECRET: [&str; 3] = ["BAO_TOKEN", "VAULT_TOKEN", "CFLK_EMERGENCY_FILE"];

pub fn plain() -> Command {
    let mut c = Command::new("git");
    for v in FOREIGN.iter().chain(&SECRET) {
        c.env_remove(v);
    }
    c
}

/// Makes a repository of our own, beside the settings of the one around it (`common`).
pub fn init(common: &Path, dir: &Path) -> Result<()> {
    // Git's names for contents (SHA-1, or SHA-256 one day) are of the same kind as there: every git that reads that one reads this one too, and the guard knows
    // the same content by the same name.
    let kind = Repo::bare(common).out(&["rev-parse", "--show-object-format"])?;
    let how = [
        "init",
        "-q",
        "--bare",
        "--template=",
        "--initial-branch=main",
    ];
    let made = plain()
        // Branches as files, whatever git takes by itself: a git that is killed leaves locks, and `clear_dead_locks` knows those of this kind.
        .env("GIT_DEFAULT_REF_FORMAT", "files")
        .args(how)
        .arg(format!("--object-format={kind}"))
        .arg(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .status()?;
    ensure!(made.success(), "git init failed");
    Ok(())
}

/// What `git ls-remote` has said, "<commit>\t<name>" in each line, by the names. A line of another form is an error: left out, it would count as a branch that the other
/// side does not have, and whoever asks wants to know just that.
pub fn listed(said: &str) -> Result<BTreeMap<String, String>> {
    let one = |l: &str| {
        let (id, name) = l.split_once('\t')?;
        let number = [40, 64].contains(&id.len()) && id.bytes().all(|b| b.is_ascii_hexdigit());
        (number && name.starts_with("refs/")).then(|| (name.to_string(), id.to_string()))
    };
    let one = |l| one(l).with_context(|| format!("git ls-remote says \"{l}\""));
    said.lines().map(one).collect()
}

/// The settings of the computer and of the person, never those of a repository; read once, because each question starts git.
fn user_settings() -> Result<&'static BTreeMap<String, Vec<String>>> {
    static ALL: OnceLock<Result<BTreeMap<String, Vec<String>>, String>> = OnceLock::new();
    let all = ALL.get_or_init(|| {
        // Not `git config --global`: a person may have two files, `~/.gitconfig` and `~/.config/git/config`. Git goes by both of them, but that command shows only
        // the first when there is one. So all settings, each with where it comes from; what a file includes counts as that file.
        let ask = ["config", "--show-scope", "--includes", "--list", "-z"];
        let o = plain().args(ask).stdin(Stdio::null()).output();
        let o = o.map_err(|e| format!("git cannot be started: {e}"))?;
        if !o.status.success() {
            let said = String::from_utf8_lossy(&o.stderr);
            return Err(format!("git config: {} {}", said.trim(), o.status));
        }
        // "<from where>", "<name>\n<value>", and so on
        let text = String::from_utf8_lossy(&o.stdout);
        let text: Vec<&str> = text.split_terminator('\0').collect();
        let mut all: BTreeMap<String, Vec<String>> = BTreeMap::new();
        for [from, one] in text.as_chunks().0 {
            if matches!(*from, "system" | "global") {
                let (k, v) = one.split_once('\n').unwrap_or((one, ""));
                all.entry(k.to_lowercase()).or_default().push(v.into());
            }
        }
        Ok(all)
    });
    all.as_ref().map_err(|e| anyhow!("{e}"))
}

/// A setting of the person or the computer. The person's counts before the computer's, and the last one of several, as in git.
pub fn user_config(key: &str) -> Result<Option<String>> {
    let all = user_settings()?.get(&key.to_lowercase());
    Ok(all
        .and_then(|v| v.last())
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty()))
}

/// Git-lfs can be told to send every big file through a program first. Its note then names what came out of that, and no other computer could make the file of it
/// again; without a word the others would get only the note.
pub fn no_lfs_extension() -> Result<()> {
    let is_one = |k: &&String| k.starts_with("lfs.extension.");
    match user_settings()?.keys().find(is_one) {
        Some(k) => bail!("git-lfs is told to change big files on their way into git (`{k}` in your settings, `git lfs ext` shows it), and nobody else could open what is saved like that. Take it out, and once more"),
        None => Ok(()),
    }
}

/// The public emergency keys set on this computer.
pub fn emergency_keys() -> Result<Vec<String>> {
    let all = user_settings()?.get("cflk.emergency");
    Ok(all
        .into_iter()
        .flatten()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .collect())
}

#[derive(Clone, Debug)]
pub struct Repo {
    pub dir: PathBuf,
    pub tree: Option<PathBuf>,
    pub env: Vec<(String, PathBuf)>,
    /// Settings (`name=value`) that count for these calls only.
    pub set: Vec<&'static str>,
    /// See `hold`.
    held: Held,
}

type Held = Arc<Mutex<Vec<Arc<File>>>>;

/// The lock of whoever works in a repository alone.
#[derive(Debug)]
pub struct Hold {
    held: Held,
    lock: Arc<File>,
}

impl Drop for Hold {
    fn drop(&mut self) {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        held.retain(|f| !Arc::ptr_eq(f, &self.lock));
    }
}

/// A file only to be locked. To be read as well: git gets it as its input, which is empty.
pub fn lock_file(at: &Path) -> Result<File> {
    let mut how = File::options();
    how.read(true).write(true).create(true).truncate(true);
    how.open(at).with_context(|| at.display().to_string())
}

impl Repo {
    pub fn bare(dir: impl Into<PathBuf>) -> Repo {
        Repo {
            dir: dir.into(),
            tree: None,
            env: vec![],
            set: vec![],
            held: Held::default(),
        }
    }

    /// The same one with a working tree, and with the same lock (`hold`).
    pub fn on(&self, tree: impl Into<PathBuf>) -> Repo {
        Repo {
            tree: Some(tree.into()),
            ..self.clone()
        }
    }

    /// The same one, and what is started in it holds the lock that this other one holds (`hold`): for a second repository that takes part in the same work.
    pub fn held_with(mut self, other: &Repo) -> Repo {
        self.held = other.held.clone();
        self
    }

    /// From now on every git that is started in here holds this lock too, as long as it lives. When `cflk` is killed, a git that it has started goes on for a
    /// moment. Without this the next `cflk` would put everything right meanwhile, and what that git still does would come on top of it: a branch that moves on,
    /// while the files have gone back. The file is the input of git, or its output (`feed`); a program that stays in the background closes both by itself.
    /// Of several locks it is the last one, which was taken for just this work.
    pub fn hold(&self, lock: File) -> Result<Hold> {
        let (held, lock) = (self.held.clone(), Arc::new(lock));
        let mut all = held.lock().unwrap_or_else(PoisonError::into_inner);
        all.push(lock.clone());
        drop(all);
        Ok(Hold { held, lock })
    }

    /// Nothing: to read, or for what git says.
    fn nothing(&self) -> Stdio {
        let held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        let lock = held.last().and_then(|f| f.try_clone().ok());
        lock.map_or_else(Stdio::null, Stdio::from)
    }

    /// Git with nothing to read, unless the caller gives it something.
    pub fn cmd<S: AsRef<std::ffi::OsStr>>(&self, args: impl IntoIterator<Item = S>) -> Command {
        let mut c = plain();
        // the way of the paths is always "from the working folder"; literal, so that a `*` in a file's name is only a `*`
        c.env("GIT_DIR", &self.dir)
            .env("GIT_LITERAL_PATHSPECS", "1");
        if let Some(t) = &self.tree {
            c.env("GIT_WORK_TREE", t).current_dir(t);
        } else {
            c.current_dir(&self.dir);
        }
        for (k, v) in &self.env {
            c.env(k, v);
        }
        // so that a lock of a killed git can be told from one of a git at work, see `clear_dead_locks`
        for s in ["core.lockfilePid=true"].iter().chain(&self.set) {
            c.args(["-c", s]);
        }
        c.args(args).stdin(self.nothing());
        c
    }

    pub fn out(&self, args: &[&str]) -> Result<String> {
        Ok(String::from_utf8_lossy(&self.bytes(args, None)?)
            .trim_end_matches('\n')
            .to_string())
    }

    pub fn out_in(&self, args: &[&str], input: &[u8]) -> Result<String> {
        Ok(String::from_utf8_lossy(&self.bytes(args, Some(input))?)
            .trim_end_matches('\n')
            .to_string())
    }

    pub fn bytes(&self, args: &[&str], input: Option<&[u8]>) -> Result<Vec<u8>> {
        answer(self.cmd(args), args, input)
    }

    /// For what changes something here, and reads what. All of that lies ready before git starts: from a pipe it would take the end of a killed `cflk` for the
    /// end of the list, and do half of it.
    pub fn feed(&self, args: &[&str], input: &[u8]) -> Result<()> {
        let mut lines = nameless(&self.dir)?;
        lines.write_all(input)?;
        lines.rewind()?;
        let o = self
            .cmd(args)
            .stdin(lines)
            .stdout(self.nothing())
            .output()
            .context("git cannot be started")?;
        ensure!(
            o.status.success(),
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&o.stderr).trim()
        );
        Ok(())
    }

    /// Runs with git's messages shown to the person.
    pub fn run(&self, args: &[&str]) -> Result<()> {
        let s = self
            .cmd(args)
            .stdout(std::io::stderr())
            .status()
            .context("git cannot be started")?;
        if !s.success() {
            bail!("git {} failed", args.join(" "));
        }
        Ok(())
    }

    pub fn ok(&self, args: &[&str]) -> bool {
        self.cmd(args)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }

    /// A question git answers with yes (0) or no (1). Anything else, also a git that was killed, is no answer; where a "no" leads to something
    /// being left out, deleted or written over, that has to stop everything.
    pub fn yes(&self, args: &[&str]) -> Result<bool> {
        let o = self.cmd(args).output().context("git cannot be started")?;
        match o.status.code() {
            Some(0) => Ok(true),
            Some(1) => Ok(false),
            _ => bail!(
                "git {}: {} {}",
                args.join(" "),
                o.status,
                String::from_utf8_lossy(&o.stderr).trim()
            ),
        }
    }

    /// Whether there is a reference, or a file in a version (`HEAD:name`), by its full name.
    pub fn there(&self, name: &str) -> Result<bool> {
        self.yes(&["rev-parse", "-q", "--verify", name])
    }

    /// A setting; None when it is not set. The last one of several counts, as in git.
    pub fn get(&self, key: &str) -> Result<Option<String>> {
        Ok(self.get_all(key)?.pop().filter(|v| !v.is_empty()))
    }

    pub fn get_all(&self, key: &str) -> Result<Vec<String>> {
        self.settings("--get-all", key)
    }

    /// All settings whose names this expression fits, each as "<name>\n<value>".
    pub fn get_like(&self, names: &str) -> Result<Vec<String>> {
        self.settings("--get-regexp", names)
    }

    fn settings(&self, how: &str, key: &str) -> Result<Vec<String>> {
        let o = self
            .cmd(["config", "-z", how, key])
            .output()
            .context("git cannot be started")?;
        match o.status.code() {
            Some(0) => {
                let all = String::from_utf8_lossy(&o.stdout);
                Ok(all.split_terminator('\0').map(String::from).collect())
            }
            Some(1) => Ok(Vec::new()),
            _ => bail!(
                "the setting {key} cannot be read: {} {}",
                o.status,
                String::from_utf8_lossy(&o.stderr).trim()
            ),
        }
    }

    /// What these commits (one in each line) have changed at these places, each compared with the one before it: the commit and the name. The first one of all has nothing before it, so
    /// all of it is new. `how`: which changes count, and what is done with a commit that joins others.
    pub fn brought(
        &self,
        commits: &str,
        how: &[&str],
        places: &[&str],
    ) -> Result<Vec<(String, String)>> {
        if commits.is_empty() {
            return Ok(vec![]);
        }
        let ask = [
            "diff-tree",
            "--stdin",
            "--root",
            "-r",
            "-z",
            "--name-only",
            "--no-renames",
        ];
        // without an end of line the last commit is left out
        let said = self.bytes(
            &[&ask[..], how, &["--"], places].concat(),
            Some(format!("{commits}\n").as_bytes()),
        )?;
        // the commit, and after it the names
        let (all, mut commit) = (BTreeSet::from_iter(commits.lines()), String::new());
        let mut out = Vec::new();
        for w in split(&said) {
            match all.contains(w.as_str()) {
                true => commit = w,
                false => out.push((commit.clone(), w)),
            }
        }
        Ok(out)
    }

    /// Which of these objects it has: kind and size.
    pub fn objects(&self, ids: &BTreeSet<&str>) -> Result<BTreeMap<String, (String, u64)>> {
        let ask: String = ids.iter().map(|i| format!("{i}\n")).collect();
        // git would otherwise look for a missing one at a forge that gives objects one by one
        let mut g = self.clone();
        g.env.push(("GIT_NO_LAZY_FETCH".into(), "1".into()));
        let said = g.out_in(&["cat-file", "--batch-check"], ask.as_bytes())?;
        Ok(said
            .lines()
            .filter_map(|l| {
                let mut w = l.split(' ');
                let (id, kind, size) = (w.next()?, w.next()?, w.next()?);
                Some((id.into(), (kind.into(), size.parse().ok()?)))
            })
            .collect())
    }

    /// Gives the content of these objects, one after the other, and holds none of them longer than it is looked at. Each has to be there.
    pub fn each<'a>(
        &self,
        ids: &[&'a str],
        mut look: impl FnMut(&'a str, &mut dyn Read) -> Result<()>,
    ) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let ask: String = ids.iter().map(|i| format!("{i}\n")).collect();
        let mut c = self.cmd(["cat-file", "--batch"]);
        let c = c.stdin(Stdio::piped()).stdout(Stdio::piped());
        let mut child = c.spawn().context("git cannot be started")?;
        let (to, from) = (child.stdin.take(), child.stdout.take());
        let (mut to, from) = (to.context("no input")?, from.context("no output")?);
        // in here, so that it is closed when this ends early: git then stops, and so does whoever feeds it
        let mut from = BufReader::with_capacity(1 << 16, from);
        let done = std::thread::scope(|s| {
            s.spawn(move || to.write_all(ask.as_bytes()).ok());
            let mut all = move || {
                for id in ids {
                    let mut line = String::new();
                    from.read_line(&mut line)?;
                    // "<object> blob <size>", or "<object> missing"
                    let size = line.trim_end().rsplit(' ').next();
                    let size = size.and_then(|n| n.parse().ok());
                    let size: u64 = size.with_context(|| format!("git does not have {id}"))?;
                    let mut one = (&mut from).take(size);
                    look(id, &mut one)?;
                    std::io::copy(&mut one, &mut std::io::sink())?;
                    from.read_exact(&mut [0])?;
                }
                Ok(())
            };
            all()
        });
        child.wait()?;
        done
    }

    pub fn has(&self, object: &str) -> Result<bool> {
        self.yes(&["cat-file", "-e", object])
    }
}

/// What such a git says. `args`: to name it when it fails.
pub fn answer(mut c: Command, args: &[&str], input: Option<&[u8]>) -> Result<Vec<u8>> {
    c.stdout(Stdio::piped()).stderr(Stdio::piped());
    if input.is_some() {
        c.stdin(Stdio::piped());
    }
    let mut child = c.spawn().context("git cannot be started")?;
    // fed from a thread of its own: git may answer before it has read everything
    let o = std::thread::scope(|s| {
        if let (Some(mut i), Some(data)) = (child.stdin.take(), input) {
            s.spawn(move || i.write_all(data).ok());
        }
        child.wait_with_output()
    })?;
    if !o.status.success() {
        bail!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&o.stderr).trim()
        );
    }
    Ok(o.stdout)
}

/// A file for a list, gone when nobody has it open any more: its name goes before anything is written into it.
fn nameless(dir: &Path) -> Result<File> {
    let at = dir.join(format!("cflk-list-{}", crate::store::random_hex(8)));
    let mut how = File::options();
    let f = how.read(true).write(true).create_new(true).open(&at);
    let f = f.with_context(|| at.display().to_string())?;
    std::fs::remove_file(&at)?;
    Ok(f)
}

/// A git that was killed leaves its locks behind (`index.lock`), and every later one refuses to work until somebody takes them away by hand. But beside each
/// lies the number of the process that holds it (`index~pid.lock`, since git 2.54): when that one is dead, both go. `alone`: nobody else can be at work in
/// this git folder, so a lock without a number is a dead one too; its git was killed in the moment between the two.
pub fn clear_dead_locks(dir: &Path, alone: bool) -> Result<()> {
    clear_own_locks(dir)?;
    let mut folders = vec![dir.to_path_buf()];
    while let Some(d) = folders.pop() {
        let all = match std::fs::read_dir(&d) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            r => r.with_context(|| d.display().to_string())?,
        };
        let mut locks = BTreeSet::new();
        for e in all.flatten() {
            let name = e.file_name();
            // the branches have theirs beside them; what else lies in there is large, and has none that stops anybody
            if (d != dir || name == "refs") && e.file_type().is_ok_and(|t| t.is_dir()) {
                folders.push(e.path());
            } else if let Some(n) = name.to_str().and_then(|n| n.strip_suffix(".lock")) {
                locks.insert(n.strip_suffix("~pid").unwrap_or(n).to_string());
            }
        }
        for n in locks {
            let [lock, number] = ["", "~pid"].map(|s| d.join(format!("{n}{s}.lock")));
            // "pid 4711"
            let text = std::fs::read_to_string(&number).unwrap_or_default();
            let pid = text
                .trim()
                .strip_prefix("pid ")
                .and_then(|n| n.parse().ok());
            if pid.map_or(alone, is_dead) {
                // the lock first: without its number nobody could tell any more whose it is
                away(&lock)?;
                away(&number)?;
            }
        }
    }
    Ok(())
}

fn is_dead(pid: i32) -> bool {
    use rustix::{io::Errno, process};
    // a number that no process can have is nobody's either
    process::Pid::from_raw(pid).is_none_or(|p| process::test_kill_process(p) == Err(Errno::SRCH))
}

/// Takes a file away; that there is none is no error.
pub fn away(f: &Path) -> Result<()> {
    match std::fs::remove_file(f) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(e).with_context(|| f.display().to_string())
        }
        _ => Ok(()),
    }
}

const OWN: &str = "cflk-pid-";

/// The locks of `add_settings`, after a death: a lock of ours has a second name with the number of its process in it. By that it is known; a lock that somebody
/// else holds at this moment is another file.
fn clear_own_locks(dir: &Path) -> Result<()> {
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = e.file_name();
        let of = name.to_str().and_then(|n| n.rsplit_once(OWN));
        let of = of.and_then(|(n, pid)| Some((n.strip_suffix('.')?, pid.parse().ok()?)));
        let Some((file, pid)) = of else {
            continue;
        };
        if is_dead(pid) {
            let ours = match File::options().read(true).write(true).open(e.path()) {
                Err(e) if e.kind() == NotFound => continue, // somebody else has just done it
                r => r.with_context(|| e.path().display().to_string())?,
            };
            // Several may come by in the same moment. While one of them holds this, no other one takes anything away; and only what is still the same file goes,
            // so never a lock that a living git has made since.
            ours.lock()?;
            let me = Some(ours.metadata()?.ino());
            let number = |p: &Path| anyhow::Ok(mark(p)?.map(|m| m.number));
            if number(&e.path())? == me {
                let lock = dir.join(format!("{file}.lock"));
                if number(&lock)? == me {
                    away(&lock)?;
                }
                away(&e.path())?;
            }
        }
    }
    Ok(())
}

/// What lies there, a link counts as itself; none when nothing does. What cannot be looked at is not missing.
pub fn what_lies(p: &Path) -> Result<Option<std::fs::Metadata>> {
    use std::io::ErrorKind::{NotADirectory, NotFound};
    // a link on the way that leads to itself: nothing can lie behind that
    let nowhere = Some(rustix::io::Errno::LOOP.raw_os_error());
    match std::fs::symlink_metadata(p) {
        Ok(m) => Ok(Some(m)),
        Err(e) if matches!(e.kind(), NotFound | NotADirectory) => Ok(None),
        Err(e) if e.raw_os_error() == nowhere => Ok(None),
        Err(e) => Err(e).with_context(|| p.display().to_string()),
    }
}

pub fn lies(p: &Path) -> Result<bool> {
    Ok(what_lies(p)?.is_some())
}

/// `to`, written as a way from the folder `from` (both absolute): a repository that is moved as a whole keeps working.
pub fn relative(from: &Path, to: &Path) -> PathBuf {
    let (a, b): (Vec<_>, Vec<_>) = (from.components().collect(), to.components().collect());
    let same = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    let mut out: PathBuf = a[same..].iter().map(|_| "..").collect();
    out.extend(&b[same..]);
    if out.as_os_str().is_empty() {
        out.push(".");
    }
    out
}

/// A line for `info/exclude` that means exactly this path from the top.
pub fn exclude_line(path: &str) -> String {
    format!("/{}", only_a_name(path))
}

/// So that a sign in a name is only that sign, and the name no pattern.
fn only_a_name(path: &str) -> String {
    let mut out = String::new();
    for c in path.chars() {
        if matches!(c, '*' | '?' | '[' | ']' | '\\' | '!' | '#' | ' ') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// The lines that hide a locked place from the repository around it. For a single file also what lies beside it for a moment or after a crash: the
/// copies editors make while they save, and those of cflk itself. All of that is content of the locked file.
pub fn hiding(path: &str, file: bool) -> Vec<String> {
    let mut out = vec![exclude_line(path)];
    if file {
        let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
        let dir = if dir.is_empty() {
            "/".into()
        } else {
            exclude_line(dir) + "/"
        };
        let n = only_a_name(name);
        let hex = "[0-9a-f]".repeat(8);
        out.extend(
            [
                format!("{n}~"),
                format!("{n}.bak"),
                format!("{n}.orig"),
                format!("{n}.tmp"),
                format!("{n}.{hex}"), // cflk: two versions at once, see `place::keep`
                format!("{n}___jb_*"),
                format!(".{n}.*"),
                format!(".\\#{n}"),
                format!("\\#{n}\\#"),
                format!(".~lock.{n}\\#"),
                ".goutputstream-*".into(),
                ".cflk-new-*".into(),
            ]
            .map(|l| dir.clone() + &l),
        );
    }
    out
}

/// Which of these lines do not stand in an ignore list.
pub fn lacking(list: &Path, lines: &[String]) -> Result<Vec<String>> {
    let all = read_or_empty(list)?;
    let all: BTreeSet<&[u8]> = all.split(|b| *b == b'\n').collect();
    let new = lines.iter().filter(|l| !all.contains(l.as_bytes()));
    Ok(new.cloned().collect())
}

/// Adds lines to an ignore list (`info/exclude`) or takes them away.
pub fn set_excluded(list: &Path, change: &[String], on: bool) -> Result<()> {
    std::fs::create_dir_all(list.parent().context("no folder")?)?;
    // two programs may add a line in the same moment; a lost line would leave a locked folder open to `git add`
    let alone = File::create(list.with_extension("cflk-lock"))?;
    alone.lock()?;
    let old = read_or_empty(list)?;
    let ours = |l: &[u8]| change.iter().any(|c| c.as_bytes() == l);
    let mut lines: Vec<&[u8]> = old.split(|b| *b == b'\n').collect();
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    if on {
        let new = change.iter().map(|c| c.as_bytes());
        let new: Vec<&[u8]> = new.filter(|c| !lines.contains(c)).collect();
        if new.is_empty() {
            return Ok(());
        }
        lines.extend(new);
    } else {
        lines.retain(|l| !ours(l));
    }
    let mut new = lines.join(&b'\n');
    new.push(b'\n');
    if new != old {
        write_whole(list, &new)?;
    }
    Ok(())
}

/// Writes a file as a whole, beside its place and then over it: a kill or a full disk leaves the old one, never a half of the new one. After this it is on the
/// disk, its name too: whatever is done next may count on it, also after a power cut.
pub fn write_whole(file: &Path, text: &[u8]) -> Result<()> {
    let folder = file.parent().context("no folder")?;
    std::fs::create_dir_all(folder)?;
    let mut beside = file.as_os_str().to_os_string();
    beside.push(format!(".cflk-{}", crate::store::random_hex(4)));
    let done = (|| {
        let mut f = File::create(&beside)?;
        f.write_all(text)?;
        if let Ok(m) = std::fs::metadata(file) {
            f.set_permissions(m.permissions())?;
        }
        f.sync_all()?;
        std::fs::rename(&beside, file)
    })();
    if done.is_err() {
        let _ = std::fs::remove_file(&beside);
    }
    done.with_context(|| file.display().to_string())?;
    names_on_disk(folder)
}

/// Waits until it is on the disk what lies in a folder under which name.
pub fn names_on_disk(folder: &Path) -> Result<()> {
    match File::open(folder)?.sync_all() {
        // some disks (network drives) know no such thing for a folder
        Err(e) if matches!(e.kind(), InvalidInput | Unsupported) => Ok(()),
        r => r.with_context(|| folder.display().to_string()),
    }
}

/// Adds to the settings of a repository: whole or not at all, and under git's own lock, so that no git writes there meanwhile. Not with `git config`: that is the
/// one command that leaves no number beside its lock, and after a death in this moment somebody would have to take it away by hand (`clear_dead_locks`).
/// `lacking`: what is to be added to the text that stands there. Whoever calls this holds the lock of cflk for this repository. True: something was added.
pub fn add_settings(dir: &Path, lacking: impl Fn(&str) -> String) -> Result<bool> {
    let file = dir.join("config");
    let more = |text: &[u8]| lacking(&String::from_utf8_lossy(text));
    if more(&read_or_empty(&file)?).is_empty() {
        return Ok(false);
    }
    // it may be a link, and then git writes where that leads to
    let file = file
        .canonicalize()
        .with_context(|| file.display().to_string())?;
    clear_own_locks(file.parent().context("no folder")?)?;
    let lock = beside(&file, "lock");
    let named = beside(&file, &format!("{OWN}{}", std::process::id()));
    let done = (|| {
        File::create(&named)?;
        // Its second name makes it a lock, in one step: so there is never a lock of ours without a number, nor our number beside the lock of somebody else.
        match std::fs::hard_link(&named, &lock) {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => return Err(e),
            Ok(()) => {}
            // a disk that knows no second names
            Err(_) => drop(File::options().write(true).create_new(true).open(&lock)?),
        }
        let done = (|| {
            let mut text = std::fs::read(&file)?;
            if !text.is_empty() && !text.ends_with(b"\n") {
                text.push(b'\n');
            }
            let more = more(&text);
            text.extend(more.bytes());
            let mut f = File::options().write(true).open(&lock)?;
            f.write_all(&text)?;
            f.set_permissions(std::fs::metadata(&file)?.permissions())?;
            f.sync_all()?;
            std::fs::rename(&lock, &file)
        })();
        if done.is_err() {
            let _ = std::fs::remove_file(&lock);
        }
        done
    })();
    let _ = std::fs::remove_file(&named);
    done.with_context(|| lock.display().to_string())?;
    Ok(true)
}

/// A value for a settings file of git, in the quotes that keep every sign.
pub fn quoted(value: &str) -> String {
    let safe = value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n");
    format!("\"{safe}\"")
}

/// The same for a name of any bytes; git reads those that are no plain signs as octal numbers.
pub fn quoted_name(name: &[u8]) -> String {
    let mut out = String::from("\"");
    for b in name {
        match b {
            b'"' | b'\\' => out.extend(['\\', *b as char]),
            b' '..=b'~' => out.push(*b as char),
            _ => out += &format!("\\{b:03o}"),
        }
    }
    out + "\""
}

/// A file that is not there is empty; one that cannot be read is an error, or it would be written anew without its content.
pub fn read_or_empty(p: &Path) -> Result<Vec<u8>> {
    match std::fs::read(p) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        r => r.with_context(|| format!("{}", p.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ways_between_folders() {
        for (a, b, w) in [
            ("/r/.git/cflk/1/git", "/r/a/b", "../../../../a/b"),
            ("/r/a", "/r/a", "."),
            ("/r/a", "/r/.git/x", "../.git/x"),
        ] {
            assert_eq!(relative(Path::new(a), Path::new(b)), PathBuf::from(w));
        }
    }

    /// Whatever cannot be read there may be the very branch that somebody asks for.
    #[test]
    fn a_line_of_another_form_is_no_missing_branch() {
        let id = "0123456789abcdef0123456789abcdef01234567";
        let good = format!("{id}\trefs/heads/main\n{id}{0}\trefs/tags/v1\n", &id[..24]);
        let names: Vec<String> = listed(&good).unwrap().into_keys().collect();
        assert_eq!(names, ["refs/heads/main", "refs/tags/v1"]);
        assert!(listed("").unwrap().is_empty());
        for bad in [
            format!("{id} refs/heads/main"),
            format!("{}\trefs/heads/main", &id[1..]),
            format!("{}g\trefs/heads/main", &id[1..]),
            format!("{id}\tmain"),
            "warning: something else".into(),
            "\n".into(),
        ] {
            assert!(listed(&bad).is_err(), "{bad}");
            assert!(listed(&(good.clone() + &bad)).is_err(), "{bad}");
        }
    }

    fn dead() -> u32 {
        let mut dead = Command::new("true").spawn().unwrap();
        dead.wait().unwrap();
        dead.id()
    }

    #[test]
    fn only_locks_of_dead_processes_are_cleared_away() {
        let d = tempfile::tempdir().unwrap();
        let refs = d.path().join("refs/heads");
        std::fs::create_dir_all(&refs).unwrap();
        let (dead, me) = (dead(), std::process::id());
        for (f, pid) in [
            (d.path().join("index"), dead),
            (refs.join("main"), dead),
            (d.path().join("HEAD"), me),
        ] {
            std::fs::write(f.with_extension("lock"), "").unwrap();
            let name = format!("{}~pid.lock", f.file_name().unwrap().to_str().unwrap());
            std::fs::write(f.with_file_name(name), format!("pid {pid}\n")).unwrap();
        }
        std::fs::write(d.path().join("config.lock"), "").unwrap(); // nobody knows whose
        let left = |alone: bool| {
            clear_dead_locks(d.path(), alone).unwrap();
            [d.path(), &refs].map(|p| {
                let all = std::fs::read_dir(p).unwrap().flatten();
                let mut all: Vec<_> = all.map(|e| e.file_name().into_string().unwrap()).collect();
                all.sort();
                all.join(" ")
            })
        };
        assert_eq!(
            left(false),
            ["HEAD.lock HEAD~pid.lock config.lock refs", ""]
        );
        assert_eq!(left(true), ["HEAD.lock HEAD~pid.lock refs", ""]);
    }

    #[test]
    fn settings_are_added_once_and_the_rest_stays() {
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("config");
        std::fs::write(&file, b"[a]\n\tb = \xe4").unwrap();
        let add = || {
            add_settings(d.path(), |t| {
                if t.contains("[c]") {
                    String::new()
                } else {
                    "[c]\n\td = e\n".into()
                }
            })
        };
        // another git writes there: nothing happens, and its lock stays
        std::fs::write(d.path().join("config.lock"), "theirs").unwrap();
        assert!(format!("{:#}", add().unwrap_err()).contains("config.lock"));
        assert_eq!(std::fs::read(&file).unwrap(), b"[a]\n\tb = \xe4");
        std::fs::remove_file(d.path().join("config.lock")).unwrap();
        assert!(add().unwrap());
        assert!(!add().unwrap());
        let text = b"[a]\n\tb = \xe4\n[c]\n\td = e\n";
        assert_eq!(std::fs::read(&file).unwrap(), text);
        assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 1);
    }

    /// Killed while it held the lock, or before it had it: only our own lock goes. The settings may be a link to somewhere else, and then the lock lies there.
    #[test]
    fn a_dead_lock_of_ours_goes_and_the_one_of_somebody_else_stays() {
        for linked in [false, true] {
            let (d, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
            let at = if linked { other.path() } else { d.path() };
            std::fs::write(at.join("config"), "[a]\n").unwrap();
            if linked {
                std::os::unix::fs::symlink(at.join("config"), d.path().join("config")).unwrap();
            }
            let named = at.join(format!("config.{OWN}{}", dead()));
            let lock = at.join("config.lock");
            let add = |more: &str| {
                add_settings(d.path(), |t| {
                    let new = !t.contains(more);
                    if new {
                        more.into()
                    } else {
                        String::new()
                    }
                })
            };
            // before it had it, and at this moment somebody else has it
            std::fs::write(&named, "").unwrap();
            std::fs::write(&lock, "theirs").unwrap();
            assert!(add("[b]\n").is_err());
            assert_eq!(std::fs::read(&lock).unwrap(), b"theirs", "{linked}");
            assert!(!named.exists());
            std::fs::remove_file(&lock).unwrap();
            // while it held it
            std::fs::write(&named, "[a]\n[b").unwrap();
            std::fs::hard_link(&named, &lock).unwrap();
            assert!(add("[b]\n").unwrap(), "{linked}");
            assert_eq!(std::fs::read(at.join("config")).unwrap(), b"[a]\n[b]\n");
            assert_eq!(std::fs::read_dir(at).unwrap().count(), 1, "{linked}");
            // every command comes by here
            std::fs::write(&named, "").unwrap();
            std::fs::hard_link(&named, &lock).unwrap();
            clear_dead_locks(at, false).unwrap();
            assert_eq!(std::fs::read_dir(at).unwrap().count(), 1, "{linked}");
        }
    }

    /// Several commands come by a dead lock in the same moment, and a living git gets one of its own right after it has gone.
    #[test]
    fn who_clears_away_takes_no_living_lock() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let d = tempfile::tempdir().unwrap();
        let (dir, dead) = (d.path(), dead());
        let lock = dir.join("config.lock");
        let named = dir.join(format!("config.{OWN}{dead}"));
        let over = AtomicBool::new(false);
        let taken = std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| {
                    while !over.load(Ordering::Relaxed) {
                        clear_own_locks(dir).unwrap();
                    }
                });
            }
            let mut rounds = 0..300;
            let taken = rounds.find(|_| {
                // as a death leaves it: one file with both names
                std::fs::write(dir.join("new"), "").unwrap();
                std::fs::hard_link(dir.join("new"), &lock).unwrap();
                std::fs::rename(dir.join("new"), &named).unwrap();
                let mine = loop {
                    // the living one tries until it is free
                    let f = File::options().write(true).create_new(true).open(&lock);
                    if let Ok(f) = f {
                        break f.metadata().unwrap().ino();
                    }
                };
                let stays = (0..50).all(|_| {
                    std::thread::yield_now();
                    mark(&lock).unwrap().map(|m| m.number) == Some(mine)
                });
                let _ = std::fs::remove_file(&lock);
                while lies(&named).unwrap() {
                    std::thread::yield_now(); // no process dies twice
                }
                !stays
            });
            over.store(true, Ordering::Relaxed);
            taken
        });
        assert_eq!(taken, None, "a living lock was taken away");
    }

    #[test]
    fn a_name_with_signs_is_only_a_name() {
        assert_eq!(exclude_line("a b/[x]*"), "/a\\ b/\\[x\\]\\*");
        let all = hiding("a b/#1.txt", true);
        for l in ["/a\\ b/\\#1.txt", "/a\\ b/\\#1.txt~", "/a\\ b/.\\#1.txt.*"] {
            assert!(all.iter().any(|a| a == l), "{l}: {all:?}");
        }
        assert_eq!(hiding("law", false), ["/law"]);
    }

    #[test]
    fn a_list_keeps_what_others_wrote_in_it() {
        let d = tempfile::tempdir().unwrap();
        let list = d.path().join("info/exclude");
        std::fs::create_dir_all(list.parent().unwrap()).unwrap();
        std::fs::write(&list, b"# K\xe4se\n*.tmp\n\n").unwrap();
        let two = ["/a".to_string(), "/b".to_string()];
        set_excluded(&list, &two, true).unwrap();
        set_excluded(&list, &two, true).unwrap();
        assert_eq!(std::fs::read(&list).unwrap(), b"# K\xe4se\n*.tmp\n/a\n/b\n");
        set_excluded(&list, &two[..1], false).unwrap();
        assert_eq!(std::fs::read(&list).unwrap(), b"# K\xe4se\n*.tmp\n/b\n");
        assert_eq!(
            std::fs::read_dir(list.parent().unwrap()).unwrap().count(),
            2
        );
    }
}
