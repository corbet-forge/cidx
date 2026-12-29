use anyhow::{bail, ensure, Context, Result};
use cflk::{
    git, helper,
    keys::{self, key_name},
    lfs,
    unit::{Outer, Unit},
};
use std::path::{Path, PathBuf};

const HELP: &str = "\
cflk - locks folders and files in a Git repository; the forge only ever holds locked blocks

  cflk lock <path>...            lock a folder or a file, with a key of its own (also inside a locked folder)
  cflk open                      open everything you have the right to, and bring open folders up to date
  cflk save [-m <text>] [<path>] commit what changed and push it, joined with what others did (without a path: all)
  cflk status                    what is locked here, and what is not saved yet
  cflk git <path> <args>...      git in a locked file's own history, e.g. `cflk git passport.pdf log`
  cflk tidy <path>               pack a folder's blocks anew into one; versions that no branch holds any more go,
                                 and here the second copies of big files that git-lfs keeps
  cflk rule <path>...            the exact lines for the key server that give somebody the right to a folder

Inside a locked folder all of git works: add, commit, log, merge, pull, push.

On this computer (environment, or `git config --global`), never from a repository:
  BAO_ADDR,  cflk.server         the key server
  BAO_TOKEN, cflk.tokenCommand   how to get a token for it (else ~/.vault-token)
  BAO_NAMESPACE, cflk.namespace  the namespace in it, if there is one
  BAO_CACERT, cflk.ca            its certificate, when the system does not know it
  cflk.emergency                 the public emergency keys (age1pq...); needed to lock
  CFLK_EMERGENCY_FILE            the secret ones: opens everything without the key server
";

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let as_helper = Path::new(&args[0])
        .file_name()
        .is_some_and(|n| n == "git-remote-cflk");
    let r = if as_helper || args.get(1).is_some_and(|a| a == "lfs-agent") {
        called_by_git(as_helper)
    } else {
        run(&args[1..])
    };
    if let Err(e) = r {
        eprintln!("cflk: {e:#}");
        std::process::exit(1);
    }
}

fn called_by_git(as_helper: bool) -> Result<()> {
    let o = git_dir()?;
    let unit = Unit::load(o.parent().context("not in a locked folder")?)?;
    if as_helper {
        helper::run(&unit)
    } else {
        lfs::agent(&unit)
    }
}

/// Where git stands when it calls us (here its own variables count).
fn git_dir() -> Result<PathBuf> {
    let o = std::process::Command::new("git")
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .output()?;
    ensure!(o.status.success(), "not in a Git repository");
    Ok(PathBuf::from(
        String::from_utf8(o.stdout)?.trim_end_matches('\n'),
    ))
}

fn run(args: &[String]) -> Result<()> {
    let here = std::env::current_dir()?;
    let (word, rest) = match args.split_first() {
        Some((w, r)) => (w.as_str(), r),
        None => ("help", args),
    };
    match word {
        "help" | "--help" | "-h" => print!("{HELP}"),
        "version" | "--version" => println!("cflk {}", env!("CARGO_PKG_VERSION")),
        "lock" => {
            ensure!(!rest.is_empty(), "which folder or file?");
            let keys = keys::from_environment()?;
            for p in rest {
                let p = std::path::absolute(p)?;
                let outer = Outer::here(p.parent().context("the root cannot be locked")?)?;
                let id = outer.lock(
                    keys.as_ref(),
                    &p,
                    &remote(&outer)?,
                    &git::emergency_keys(),
                    "Lock",
                )?;
                println!(
                    "{} is locked with the key {}",
                    outer.place_of(&p)?,
                    key_name(&id)
                );
            }
        }
        "open" => {
            ensure!(
                rest.is_empty(),
                "`cflk open` opens everything you have the right to; it takes no path"
            );
            let outer = Outer::here(&here)?;
            let keys = keys::from_environment()?;
            let (opened, closed) = outer.open(keys.as_ref(), &remote(&outer)?)?;
            println!(
                "{opened} newly opened, {} open here, {closed} stay locked (no right to them)",
                outer.units()?.len()
            );
        }
        "save" => {
            let (mut message, mut paths, mut it) = ("Save".to_string(), Vec::new(), rest.iter());
            while let Some(a) = it.next() {
                match a.as_str() {
                    "-m" => message = it.next().context("-m needs a text")?.clone(),
                    _ => paths.push(std::path::absolute(a)?),
                }
            }
            let outer = Outer::here(
                paths
                    .first()
                    .map_or(here.as_path(), |p| p.parent().unwrap_or(p)),
            )?;
            let units = if paths.is_empty() {
                outer.units()?
            } else {
                paths.iter().map(|p| of(&outer, p)).collect::<Result<_>>()?
            };
            ensure!(!units.is_empty(), "nothing is locked here");
            let keys = keys::from_environment()?;
            for u in units {
                // without a path: only folders with something to save, the others need no journey to the forge
                if paths.is_empty() && !u.has_news(&outer.top)? {
                    println!("{}: nothing new", u.place()?);
                    continue;
                }
                let new = u.save(keys.as_ref(), &outer.top, &message)?;
                println!(
                    "{}: {}",
                    u.place()?,
                    if new { "saved" } else { "nothing new" }
                );
            }
        }
        "status" => {
            for u in Outer::here(&here)
                .and_then(|o| Ok((o.units()?, o)))
                .map(|(u, o)| u.into_iter().map(move |u| (u, o.top.clone())))?
            {
                let (u, top) = u;
                let g = match u.open(&top) {
                    Ok(g) => g,
                    Err(e) => {
                        println!("{}  {}  {e:#}", key_name(&u.id), u.place()?);
                        continue;
                    }
                };
                if u.unfinished()? {
                    println!(
                        "{}  {}  not opened completely, `cflk open` goes on",
                        key_name(&u.id),
                        u.place()?
                    );
                    continue;
                }
                if u.gone(&top)? {
                    println!(
                        "{}  {}  nothing of it lies here any more, `cflk open` brings it back",
                        key_name(&u.id),
                        u.place()?
                    );
                    continue;
                }
                let changed = g.out(&["status", "--porcelain"])?.lines().count();
                let mut args = vec!["rev-list".to_string(), "--count".into()];
                args.extend(u.ahead());
                let args: Vec<&str> = args.iter().map(String::as_str).collect();
                let ahead = g.out(&args).unwrap_or_default();
                let kind = if u.is_file() { "file" } else { "folder" };
                let state = match (changed, ahead.as_str()) {
                    (0, "0") => "saved".to_string(),
                    (0, n) => format!("{n} commit(s) not at the forge yet"),
                    (c, _) => format!("{c} change(s) not saved yet"),
                };
                println!("{:<8}{}  {}  {state}", kind, key_name(&u.id), u.place()?);
            }
        }
        "git" => {
            let (p, rest) = rest.split_first().context("which locked folder or file?")?;
            let p = std::path::absolute(p)?;
            let outer = Outer::here(p.parent().context("no folder")?)?;
            let s = of(&outer, &p)?.open(&outer.top)?.cmd(rest).status()?;
            std::process::exit(s.code().unwrap_or(1));
        }
        "tidy" => {
            let p = std::path::absolute(rest.first().context("which locked folder?")?)?;
            let outer = Outer::here(p.parent().context("no folder")?)?;
            let (unit, keys) = (of(&outer, &p)?, keys::from_environment()?);
            unit.push(keys.as_ref(), &[], true, None)?;
            match unit.make_room(keys.as_ref())? >> 20 {
                0 => {}
                mb => println!("{}: {mb} MB of second copies cleared here", unit.place()?),
            }
        }
        "rule" => {
            ensure!(!rest.is_empty(), "which locked folder or file?");
            for p in rest {
                let p = std::path::absolute(p)?;
                let outer = Outer::here(p.parent().context("no folder")?)?;
                let u = of(&outer, &p)?;
                let mount = keys::mount();
                println!(
                    "# {} (leave out the second line for somebody who only reads)",
                    u.place()?
                );
                for what in ["decrypt", "encrypt"] {
                    println!(
                        "path \"{mount}/{what}/{}\" {{ capabilities = [\"update\"] }}",
                        key_name(&u.id)
                    );
                }
            }
        }
        other => bail!("unknown: {other} (see `cflk help`)"),
    }
    Ok(())
}

/// The locked thing at exactly this path, or the one it lies in.
fn of(outer: &Outer, p: &Path) -> Result<Unit> {
    let place = outer.place_of(p)?;
    outer
        .holder(&place)?
        .with_context(|| format!("{place} is not in a locked folder that is open here"))
}

fn remote(outer: &Outer) -> Result<String> {
    let set = git::Repo::bare(&outer.common).get("cflk.remote")?;
    Ok(set.unwrap_or_else(|| "origin".into()))
}
