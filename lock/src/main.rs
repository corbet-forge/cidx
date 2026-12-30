use anyhow::{bail, ensure, Context, Result};
use cflk::{
    copies, ending, git, guard, helper,
    keys::{self, key_name},
    lfs,
    memo::Laying,
    older::How,
    outer::Outer,
    side_by_side,
    store::is_number,
    sync::Again,
    unit::{about, Unit},
};
use std::path::{Path, PathBuf};

const HELP: &str = "\
cflk - locks folders and files in a Git repository; the forge only ever holds locked blocks

  cflk lock <path>...            lock a folder or a file, with a key of its own (also inside a locked folder)
  cflk lock --older <path>       lock its older versions too, which still stand openly in the history: shows what that means here;
                                 --yes does it, --back goes back, --clear lets go of the old history here;
                                 --was <old path>: the versions from when it had another name
  cflk open                      open everything you have the right to, and bring open folders up to date
  cflk open <path>...            fetch the big files there, on a computer where git-lfs is set to leave them out
  cflk save [-m <text>] [<path>] commit what changed and push it, joined with what others did (without a path: all)
  cflk status                    what is locked here, and what is not saved yet
  cflk play <file>               play a film that is not on this computer, without fetching it as a whole
  cflk move <path> <new path>    give a locked folder another name or place, here and for everybody
  cflk unlock <path>...          make an ordinary folder or file of it again, for everybody
  cflk git <path> <args>...      git in a locked file's own history, e.g. `cflk git passport.pdf log`
  cflk tidy <path>               pack a folder's blocks anew into one; versions that no branch holds any more go,
                                 and here the second copies of big files that git-lfs keeps
  cflk rekey <path>...           a new key: lock all of it anew and send it again; also for other emergency keys
  cflk rule <path>...            the exact lines for the key server that give somebody the right to a folder

Inside a locked folder all of git works: add, commit, log, merge, pull, push.
`cflk lock` for something that is locked already puts it back when the forge has lost it.

On this computer (environment, or `git config --global`), never from a repository:
  BAO_ADDR,  cflk.server         the key server, https://...
  BAO_TOKEN, cflk.tokenCommand   how to get a token for it (else ~/.vault-token); the command is asked again when one has run out
  BAO_NAMESPACE, cflk.namespace  the namespace in it, if there is one
  BAO_CACERT, cflk.ca            its certificate, when the system does not know it
  cflk.classicTls true           also talk to a server that cannot do the key exchange that withstands quantum computers
  cflk.emergency                 the public emergency keys (age1pq...); needed to lock and to save
  cflk.player                    what `cflk play` starts (else mpv, vlc or the browser)
  CFLK_EMERGENCY_FILE            the secret ones: opens everything without the key server
";

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let as_helper = Path::new(&args[0])
        .file_name()
        .is_some_and(|n| n == "git-remote-cflk");
    let word = args.get(1).map_or("", String::as_str);
    let r = if as_helper || word == "lfs-agent" {
        called_by_git(as_helper)
    } else if let ("merge-notes", [_, _, began, ours, theirs]) = (word, &args[..]) {
        match lfs::merge(began.as_ref(), ours.as_ref(), theirs.as_ref()) {
            Ok(false) => std::process::exit(1), // for git: somebody has to decide
            done => done.map(drop),
        }
    } else if word == "filter" {
        lfs::filter(std::io::stdin().lock(), std::io::stdout().lock()) // called by git too, see lfs::bring
    } else {
        run(&args[1..])
    };
    if let Err(e) = r {
        eprintln!("cflk: {e:#}");
        std::process::exit(1);
    }
}

fn called_by_git(as_helper: bool) -> Result<()> {
    let spot = copies::spot(&git_dir()?).context("not in a locked folder")?;
    let id = spot.id.clone();
    let outer = Outer::around_this(spot)?;
    let unit = outer.all()?.into_iter().chain(outer.ended()?);
    let unit = unit.into_iter().find(|u| u.id == id);
    let unit = unit.context("this locked folder is not known here")?;
    if as_helper {
        helper::run(&unit)
    } else {
        lfs::agent(&unit)
    }
}

/// Where git stands when it calls us (here its own variables count).
fn git_dir() -> Result<PathBuf> {
    let mut c = std::process::Command::new("git");
    for name in git::SECRET {
        c.env_remove(name);
    }
    let o = c
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .output()?;
    ensure!(o.status.success(), "not in a Git repository");
    Ok(PathBuf::from(
        String::from_utf8(o.stdout)?.trim_end_matches('\n'),
    ))
}

/// The repository around `from`; what was killed in the middle is finished first.
fn ready(from: &Path) -> Result<Outer> {
    let outer = Outer::here(from)?;
    outer.settle()?;
    Ok(outer)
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
        "lock" if rest.iter().any(|a| a == "--older") => lock_older(rest)?,
        "lock" => {
            ensure!(!rest.is_empty(), "which folder or file?");
            let keys = keys::from_environment()?;
            for p in rest {
                let p = std::path::absolute(p)?;
                ensure!(
                    !p.join(".git").is_dir(),
                    "{} is a whole repository; `cflk` locks folders and files in one",
                    p.display()
                );
                let outer = ready(p.parent().context("the root cannot be locked")?)?;
                let id = outer.lock(keys.as_ref(), &p, "Lock")?;
                println!(
                    "{} is locked with the key {}",
                    outer.place_of(&p)?,
                    key_name(&id)
                );
            }
        }
        "open" if !rest.is_empty() => {
            let keys = keys::from_environment()?;
            for p in rest {
                let p = std::path::absolute(p)?;
                let from = if p.is_dir() { Some(&*p) } else { p.parent() };
                let outer = ready(from.context("no folder")?)?;
                outer.fetch(keys.as_ref(), &p)?;
            }
        }
        "open" => {
            let outer = ready(&here)?;
            let keys = keys::from_environment()?;
            let (opened, closed) = outer.open(keys.as_ref())?;
            let here = outer.units()?.len();
            // the key server says the same to both
            let why = match closed {
                0 => "",
                _ => " (no right to them, or your login at the key server has run out)",
            };
            println!("{opened} newly opened, {here} open here, {closed} stay locked{why}");
            // whoever works with a fork was sent here by the guard, and `origin` has nothing for him
            if opened + here + closed == 0 {
                let remotes = outer.store.remotes()?;
                for other in outer.store.heard_of(&remotes)? {
                    if other != outer.store.remote()? {
                        println!("{other} has something locked. When that is the forge here: `git config cflk.remote {}`, and once more", cflk::older::word(&other));
                    }
                }
            }
        }
        "save" => save(&here, rest)?,
        "status" => {
            let outer = ready(&here)?;
            let units = outer.units()?;
            let open = outer.also_open(&units)?;
            let mut failed = Vec::new();
            let said = side_by_side(&units, |u| state(&outer, u, open.contains(&u.id)));
            for (u, line) in units.iter().zip(said) {
                match line {
                    Ok(line) => println!("{line}"),
                    // one whose repository is damaged does not hide the others
                    Err(e) => failed.push(about(&u.place, &e)),
                }
            }
            for (said, _) in outer.begun()? {
                println!("{said}");
            }
            outer.strays()?;
            // every clone has the locked branches, so this needs no journey
            let all = outer.git.out(&[
                "for-each-ref",
                "--format=%(refname:lstrip=-1)",
                "refs/remotes/*/cflk/*",
            ])?;
            let mut more: Vec<&str> = all.lines().collect();
            more.sort();
            more.dedup();
            more.retain(|id| !units.iter().any(|u| u.id == *id) && !outer.is_over(id));
            if !more.is_empty() {
                println!("{} locked at the forge and not open here; `cflk open` opens what you have the right to", more.len());
            }
            ensure!(failed.is_empty(), "{}", failed.join("\n"));
        }
        "move" => {
            let [from, to] = rest else {
                bail!("`cflk move <path> <new path>`");
            };
            let (from, to) = (std::path::absolute(from)?, std::path::absolute(to)?);
            let outer = ready(from.parent().context("no folder")?)?;
            let keys = keys::from_environment()?;
            let (from, to) = outer.rename(keys.as_ref(), &from, &to)?;
            println!("{from} is {to} now");
        }
        "unlock" => {
            ensure!(!rest.is_empty(), "which locked folder or file?");
            let keys = keys::from_environment()?;
            for p in rest {
                let p = std::path::absolute(p)?;
                let outer = ready(p.parent().context("no folder")?)?;
                let (place, next) = outer.unlock(keys.as_ref(), &p)?;
                println!("{place} is an ordinary one again. {next}");
            }
        }
        "git" => {
            let (p, rest) = rest.split_first().context("which locked folder or file?")?;
            let mut c = if let Some(id) = p.strip_prefix("cflk/").filter(|n| is_number(n)) {
                ready(&here)?.older(keys::from_environment, id)?.cmd(rest)
            } else {
                let p = std::path::absolute(p)?;
                let outer = ready(p.parent().context("no folder")?)?;
                let u = of(&outer, &p)?;
                if u.broke_off()? {
                    drop(u.work(true)?); // that puts it right first
                }
                u.complete()?;
                u.for_people()?.cmd(rest)
            };
            c.stdin(std::process::Stdio::inherit());
            // for a pull or push in there, which asks this program for the content
            for name in git::SECRET {
                if let Some(v) = std::env::var_os(name) {
                    c.env(name, v);
                }
            }
            std::process::exit(c.status()?.code().unwrap_or(1));
        }
        "play" => {
            let [p] = rest else { bail!("which file?") };
            let p = std::path::absolute(p)?;
            ready(p.parent().context("no folder")?)?.play(keys::from_environment, &p)?;
        }
        "tidy" => {
            let p = std::path::absolute(rest.first().context("which locked folder?")?)?;
            let outer = ready(p.parent().context("no folder")?)?;
            let (unit, keys) = (of(&outer, &p)?, keys::from_environment()?);
            unit.push(keys.as_ref(), &[], Again::All, None)?;
            match unit.make_room()? >> 20 {
                0 => {}
                mb => println!("{}: {mb} MB of second copies cleared here", unit.place),
            }
        }
        "rekey" => {
            ensure!(!rest.is_empty(), "which locked folder or file?");
            let keys = keys::from_environment()?;
            for p in rest {
                let p = std::path::absolute(p)?;
                let outer = ready(p.parent().context("no folder")?)?;
                rekey(&outer, &of(&outer, &p)?, keys.as_ref())?;
            }
        }
        "rule" => {
            ensure!(!rest.is_empty(), "which locked folder or file?");
            for p in rest {
                let p = std::path::absolute(p)?;
                let outer = ready(p.parent().context("no folder")?)?;
                let u = of(&outer, &p)?;
                let mount = keys::mount()?;
                println!(
                    "# {} (leave out the second line for somebody who only reads)",
                    u.place
                );
                for what in ["decrypt", "encrypt"] {
                    println!(
                        "path \"{mount}/{what}/{}\" {{ capabilities = [\"update\"] }}",
                        key_name(&u.id)
                    );
                }
            }
        }
        // git calls this, see guard.rs
        "hook" => {
            let event = rest.first().map(String::as_str);
            let done = Outer::of_hook(&here).and_then(|outer| {
                let Some(outer) = outer else { return Ok(()) };
                outer.settle()?;
                match (event, rest.get(1)) {
                    (Some("pre-commit"), _) => guard::commit(&outer),
                    (Some("pre-push"), Some(remote)) => {
                        guard::push(&outer, remote, rest.get(2).unwrap_or(remote))
                    }
                    _ => bail!("only git calls this"),
                }
            });
            if let (Err(e), Some("pre-push")) = (&done, event) {
                eprintln!("cflk: {e:#}");
                guard::end_push();
                std::process::exit(1);
            }
            done?;
        }
        other => bail!("unknown: {other} (see `cflk help`)"),
    }
    Ok(())
}

/// `cflk lock --older <path>`, see older.rs.
fn lock_older(args: &[String]) -> Result<()> {
    let (mut how, mut yes, mut was, mut paths) = (Vec::new(), false, None, Vec::new());
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--older" => {}
            "--yes" => yes = true,
            "--back" => how.push(How::Back),
            "--clear" => how.push(How::Clear),
            "--was" => was = Some(std::path::absolute(it.next().context("--was <old path>")?)?),
            a if a.starts_with('-') => bail!("unknown: {a} (see `cflk help`)"),
            _ => paths.push(std::path::absolute(a)?),
        }
    }
    let how = match how[..] {
        [] if yes => How::Do,
        [] => How::Show,
        [one] => one,
        _ => bail!("either `--back` or `--clear`"),
    };
    let [p] = &paths[..] else {
        bail!("`cflk lock --older <folder or file>`, one at a time");
    };
    let outer = ready(p.parent().context("the root cannot be locked")?)?;
    outer.lock_older(keys::from_environment, p, was.as_deref(), how)
}

fn save(here: &Path, args: &[String]) -> Result<()> {
    let (mut message, mut paths, mut it) = ("Save".to_string(), Vec::new(), args.iter());
    while let Some(a) = it.next() {
        match a.as_str() {
            "-m" => message = it.next().context("-m needs a text")?.clone(),
            _ => paths.push(std::path::absolute(a)?),
        }
    }
    let outer = ready(
        paths
            .first()
            .map_or(here, |p| p.parent().unwrap_or(p.as_path())),
    )?;
    let mut units = if paths.is_empty() {
        outer.units()?
    } else {
        paths.iter().map(|p| of(&outer, p)).collect::<Result<_>>()?
    };
    // whoever saves everything and then closes the lid has to hear that one of them is nowhere else yet
    let begun = if paths.is_empty() {
        outer.begun()?
    } else {
        Vec::new()
    };
    ensure!(
        !units.is_empty() || !begun.is_empty(),
        "nothing is locked here"
    );
    let mut failed = Vec::new();
    for (said, at_work) in begun {
        if at_work {
            eprintln!("cflk: {said}");
        } else {
            failed.push(said);
        }
    }
    outer.keep()?;
    outer.strays()?;
    let open = outer.also_open(&units)?;
    if !open.is_empty() {
        let these = units.iter().filter(|u| open.contains(&u.id));
        outer.brought(keys::from_environment()?.as_ref(), these)?;
        units.retain(|u| !outer.is_over(&u.id));
    }
    if paths.is_empty() {
        // only folders with something to save: the others need no journey to the forge, and no key
        let news = side_by_side(&units, |u| -> Result<bool> {
            let m = u.memo()?;
            if open.contains(&u.id) {
                return Ok(true); // `Unit::save` says what to do
            }
            // what a death has left aside may be somebody's work too
            let half = m.locking || m.laying != Laying::Over || u.broke_off()?;
            // what the forge has not heard of yet, though no file has changed
            let word = m.renamed || m.older.is_some();
            let news = half || word || u.look()?.news();
            if !news {
                u.point()?; // somebody may have deleted it, see `Unit::save`
            }
            Ok(news)
        });
        let mut news = news.into_iter();
        units.retain(|u| match news.next() {
            Some(Ok(false)) => {
                println!("{}: nothing new", u.place);
                false
            }
            Some(Err(e)) => {
                failed.push(about(&u.place, &e));
                false
            }
            _ => true,
        });
    }
    if !units.is_empty() {
        let keys = keys::from_environment()?;
        for u in units {
            // one that cannot be saved does not keep the others from it
            match u.save(keys.as_ref(), &outer, &message) {
                Ok(new) => println!("{}: {}", u.place, if new { "saved" } else { "nothing new" }),
                Err(e) => failed.push(format!("{e:#}")),
            }
        }
    }
    ensure!(failed.is_empty(), "{}", failed.join("\n"));
    Ok(())
}

fn rekey(outer: &Outer, u: &Unit, keys: &dyn keys::KeyServer) -> Result<()> {
    let (place, key, mount) = (&u.place, key_name(&u.id), keys::mount()?);
    let done = u.rekey(keys)?;
    let version = done.version;
    println!("{place} has a new key: everything of it at the forge is locked with version {version} of {key} now, or a newer one");
    if done.before {
        println!("  that is the one that was begun here before, and it had arrived already. For yet another one: the same command again");
    }
    for (what, e) in &done.changed {
        println!("  the emergency key {e} {what}");
    }
    for i in outer.within(u)? {
        println!("  {} is locked by itself and keeps its key", i.place);
    }
    let space = keys::namespace()?.map(|n| format!("-namespace={n} "));
    let space = space.unwrap_or_default();
    // see `rekey.rs`: it is not only about reading
    println!("  the key server still opens what was locked before: old copies, for whoever has the right, and what somebody writes who has kept the keys of old blocks. An operator ends both:");
    println!("  bao write {space}{mount}/keys/{key}/config min_decryption_version={version}");
    Ok(())
}

/// The line of `cflk status` for one of them.
fn state(outer: &Outer, u: &Unit, also_open: bool) -> Result<String> {
    let kind = if u.file { "file" } else { "folder" };
    let line = |state: &str| format!("{kind:<8}{}  {}  {state}", key_name(&u.id), u.place);
    let memo = u.memo()?;
    if memo.locking {
        return Ok(line(
            "not locked completely, `cflk lock` once more finishes it",
        ));
    }
    if memo.laying != Laying::Over {
        return Ok(line("not opened completely, `cflk open` goes on"));
    }
    let look = u.look()?;
    if look.gone {
        let what = outer.moved_by_hand(u)?.map(|(what, _)| what);
        return Ok(line(what.as_deref().unwrap_or("nothing of it lies here any more, at least not under the old names; `cflk save` says more")));
    }
    let mut state: Vec<String> = Vec::new();
    state.extend(ending::waits(outer, u, &look)?.map(String::from));
    if also_open {
        state.push("lies open in the repository around it too, `cflk save` says more".into());
    }
    let undecided = look.undecided.len();
    if undecided > 0 {
        state.push(format!(
            "both sides changed {undecided} file(s), `cflk save` says what to do"
        ));
    }
    if look.changed > undecided {
        state.push(format!(
            "{} change(s) not saved yet",
            look.changed - undecided
        ));
    }
    match look.apart {
        None => state.push("a branch that is not at the forge yet".into()),
        Some((0, 0)) => {}
        Some((own, theirs)) => {
            if own > 0 {
                state.push(format!("{own} commit(s) not at the forge yet"));
            }
            if theirs > 0 {
                let how = if own > 0 {
                    "`cflk save` joins them"
                } else {
                    "`cflk open` takes them in"
                };
                state.push(format!("{theirs} commit(s) of others, {how}"));
            }
        }
    }
    if memo.renamed {
        state.push("its new place is not at the forge yet".into());
    }
    if u.rekey_begun(&memo)? {
        state.push("a new key was begun here and has not arrived yet, `cflk rekey` goes on".into());
    }
    if u.broke_off()? {
        state.push("it broke off while it was brought up to date, `cflk open` goes on".into());
    }
    let left_out = look.notes && !memo.notes && lfs::on_demand(u)?;
    if (memo.notes || look.notes) && !left_out {
        state.push("big files are missing here, `cflk open` fetches them".into());
    }
    if state.is_empty() {
        state.push("saved".into());
    }
    if left_out {
        state
            .push("big files were left out here, `cflk open <file or folder>` fetches them".into());
    }
    Ok(line(&state.join("; ")))
}

/// The locked thing at exactly this path, or the one it lies in.
fn of(outer: &Outer, p: &Path) -> Result<Unit> {
    let place = outer.place_of(p)?;
    outer
        .holder(&place)?
        .with_context(|| format!("{place} is not in a locked folder that is open here"))
}
