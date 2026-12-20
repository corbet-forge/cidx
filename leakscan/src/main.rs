// SPDX-License-Identifier: MIT OR Apache-2.0
use std::io::Write;
use std::process::ExitCode;

fn main() -> ExitCode {
    let stdout = std::io::stdout();
    let stderr = std::io::stderr();
    let mut out = std::io::BufWriter::new(stdout.lock());
    let mut err = stderr.lock();
    let status = leakscan::cli::run(std::env::args().skip(1), &mut out, &mut err);
    let _ = out.flush();
    ExitCode::from(status as u8)
}
