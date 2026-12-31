// SPDX-License-Identifier: LGPL-3.0-only WITH LGPL-3.0-linking-exception
//! `cidx-guard <hook>` or, through a link named after the hook (`secret-scan`, ...), the hook
//! itself: the forge links the one binary into every repository's `hooks/pre-receive.d/`.

use std::path::Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    let invoked = args
        .first()
        .and_then(|a| Path::new(a).file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let (hook, rest) = if guard::HOOKS.contains(&invoked.as_str()) {
        (invoked, &args[1..])
    } else {
        match args.get(1) {
            Some(first) => (first.clone(), &args[2..]),
            None => {
                eprintln!("usage: cidx-guard secret-scan|ai-attribution|forbidden-commits|credential-paths|clean-copy|holds|patterns");
                return ExitCode::from(2);
            }
        }
    };
    if hook == "patterns" {
        return ExitCode::from(guard::patterns_command(rest) as u8);
    }
    // with arguments these two judge by hand; the hook has none
    if hook == "holds" && !rest.is_empty() {
        return ExitCode::from(guard::holds::by_hand(rest) as u8);
    }
    if hook == "clean-copy" && !rest.is_empty() {
        return ExitCode::from(guard::cleancopy::by_hand(rest) as u8);
    }
    let stdin = guard::read_stdin();
    ExitCode::from(guard::run_hook(&hook, &stdin) as u8)
}
