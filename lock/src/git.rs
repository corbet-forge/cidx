//! Running git in one certain repository, whatever repository the caller itself was started in.

use anyhow::{bail, Context, Result};
use std::{
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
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

pub fn plain() -> Command {
    let mut c = Command::new("git");
    for v in FOREIGN {
        c.env_remove(v);
    }
    c
}

/// A setting of the person or the computer, never of a repository.
pub fn user_config(key: &str) -> Option<String> {
    if key.is_empty() {
        return None;
    }
    ["--global", "--system"].iter().find_map(|scope| {
        let o = plain()
            .args(["config", scope, "--includes", "--get", key])
            .stderr(Stdio::null())
            .output()
            .ok()?;
        o.status
            .success()
            .then(|| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .filter(|v| !v.is_empty())
    })
}

/// A setting read straight from a file, also when git finds something wrong with the repository it belongs to. None: it is not set. A file that
/// is damaged is an error: what it belongs to must not be taken for new and empty.
pub fn of_file(file: &Path, key: &str) -> Result<Option<String>> {
    let mut c = plain();
    let o = c
        .args(["config", "--file"])
        .arg(file)
        .args(["--get", key])
        .output()
        .context("git cannot be started")?;
    match o.status.code() {
        Some(0) => Ok(Some(
            String::from_utf8_lossy(&o.stdout)
                .trim_end_matches('\n')
                .to_string(),
        )),
        Some(1) => Ok(None),
        _ => bail!(
            "{} cannot be read: {}",
            file.display(),
            String::from_utf8_lossy(&o.stderr).trim()
        ),
    }
}

/// The public emergency keys set on this computer.
pub fn emergency_keys() -> Vec<String> {
    let all = plain()
        .args([
            "config",
            "--global",
            "--includes",
            "--get-all",
            "cflk.emergency",
        ])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();
    all.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(String::from)
        .collect()
}

#[derive(Clone, Debug)]
pub struct Repo {
    pub dir: PathBuf,
    pub tree: Option<PathBuf>,
    pub env: Vec<(String, PathBuf)>,
}

impl Repo {
    pub fn bare(dir: impl Into<PathBuf>) -> Repo {
        Repo {
            dir: dir.into(),
            tree: None,
            env: vec![],
        }
    }

    pub fn with_tree(dir: impl Into<PathBuf>, tree: impl Into<PathBuf>) -> Repo {
        Repo {
            dir: dir.into(),
            tree: Some(tree.into()),
            env: vec![],
        }
    }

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
        c.args(args);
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
        let mut c = self.cmd(args);
        c.stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            });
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

    /// Runs with git's messages shown to the person.
    pub fn run(&self, args: &[&str]) -> Result<()> {
        let s = self
            .cmd(args)
            .stdin(Stdio::null())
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
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }

    /// A question git answers with yes (0) or no (1). Anything else, also a git that was killed, is no answer; where a "no" leads to something
    /// being left out, deleted or written over, that has to stop everything.
    pub fn yes(&self, args: &[&str]) -> Result<bool> {
        let o = self
            .cmd(args)
            .stdin(Stdio::null())
            .output()
            .context("git cannot be started")?;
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

    /// A setting; None when it is not set.
    pub fn get(&self, key: &str) -> Result<Option<String>> {
        let o = self
            .cmd(["config", "--get", key])
            .stdin(Stdio::null())
            .output()
            .context("git cannot be started")?;
        match o.status.code() {
            Some(0) => {
                let v = String::from_utf8_lossy(&o.stdout)
                    .trim_end_matches('\n')
                    .to_string();
                Ok((!v.is_empty()).then_some(v))
            }
            Some(1) => Ok(None),
            _ => bail!(
                "the setting {key} cannot be read: {} {}",
                o.status,
                String::from_utf8_lossy(&o.stderr).trim()
            ),
        }
    }

    pub fn has(&self, object: &str) -> Result<bool> {
        self.yes(&["cat-file", "-e", object])
    }
}

/// Whether something lies there, a link counts as itself. What cannot be looked at is not missing.
pub fn lies(p: &Path) -> Result<bool> {
    use std::io::ErrorKind::{NotADirectory, NotFound};
    match std::fs::symlink_metadata(p) {
        Ok(_) => Ok(true),
        Err(e) if matches!(e.kind(), NotFound | NotADirectory) => Ok(false),
        Err(e) => Err(e).with_context(|| p.display().to_string()),
    }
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
    let mut out = String::from("/");
    for c in path.chars() {
        if matches!(c, '*' | '?' | '[' | ']' | '\\' | '!' | '#' | ' ') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Adds or takes away lines of `info/exclude`.
pub fn set_excluded(repo: &Repo, path: &str, on: bool) -> Result<()> {
    let dir = PathBuf::from(repo.out(&[
        "rev-parse",
        "--path-format=absolute",
        "--git-path",
        "info/exclude",
    ])?);
    std::fs::create_dir_all(dir.parent().context("no folder")?)?;
    // two programs may add a line in the same moment; a lost line would leave a locked folder open to `git add`
    let alone = std::fs::File::create(dir.with_extension("cflk-lock"))?;
    alone.lock()?;
    let old = read_or_empty(&dir)?;
    let line = exclude_line(path).into_bytes();
    let mut lines: Vec<&[u8]> = old.split(|b| *b == b'\n').filter(|l| *l != line).collect();
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    if on {
        lines.push(&line);
    }
    let mut new = lines.join(&b'\n');
    new.push(b'\n');
    if new != old {
        let beside = dir.with_extension("cflk-new");
        std::fs::write(&beside, new)?;
        std::fs::rename(&beside, &dir)?;
    }
    Ok(())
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

    #[test]
    fn a_name_with_signs_is_only_a_name() {
        assert_eq!(exclude_line("a b/[x]*"), "/a\\ b/\\[x\\]\\*");
    }
}
