//! `git-remote-cflk`: git calls it for the address `cflk::<number>`, so that `git push`, `git pull` and `git fetch` work in a locked folder as
//! everywhere else. The conversation is described in gitremote-helpers(7).

use crate::{
    sync::{Again, Want},
    unit::Unit,
};
use anyhow::{Context, Result};
use std::io::{BufRead, Write};

pub fn run(unit: &Unit) -> Result<()> {
    let keys = crate::keys::from_environment()?;
    let mut out = std::io::stdout().lock();
    let (mut fetch, mut push, mut seen) = (false, Vec::new(), None);
    for line in std::io::stdin().lock().lines() {
        let line = line?;
        let (word, rest) = line.split_once(' ').unwrap_or((&line, ""));
        match word {
            "capabilities" => writeln!(out, "fetch\npush\noption\nobject-format\n")?,
            "option" => writeln!(
                out,
                "{}",
                if rest.starts_with("object-format") {
                    "ok"
                } else {
                    "unsupported"
                }
            )?,
            "list" => {
                // everything is brought in already here: the names lie in the same locked head as the list of the blocks
                let head = unit.bring(keys.as_ref(), None)?;
                writeln!(
                    out,
                    ":object-format {}",
                    unit.git.out(&["rev-parse", "--show-object-format"])?
                )?;
                if let Some(h) = head {
                    for (name, tip) in &h.refs {
                        writeln!(out, "{tip} {name}")?;
                    }
                    writeln!(out, "@refs/heads/{} HEAD", h.branch)?;
                    seen = Some(h.refs);
                }
                writeln!(out)?;
            }
            "fetch" => fetch = true,
            "push" => {
                let (from, to) = rest.rsplit_once(':').context("git push")?;
                let force = from.starts_with('+');
                let from = from.trim_start_matches('+');
                push.push(Want {
                    from: (!from.is_empty()).then(|| from.to_string()),
                    to: to.to_string(),
                    force,
                });
            }
            "" => {
                if !push.is_empty() {
                    unit.complete()?;
                    let wants = std::mem::take(&mut push);
                    for (name, no) in
                        unit.push(keys.as_ref(), &wants, Again::Nothing, seen.clone())?
                    {
                        match no {
                            None => writeln!(out, "ok {name}")?,
                            Some(why) => writeln!(out, "error {name} {why}")?,
                        }
                    }
                } else if !fetch {
                    break;
                }
                fetch = false;
                writeln!(out)?;
            }
            _ => anyhow::bail!("git asks for something unknown: {line}"),
        }
        out.flush()?;
    }
    Ok(())
}
