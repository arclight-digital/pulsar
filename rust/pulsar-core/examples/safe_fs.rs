//! safe_fs as a program, `safe_fs <op> ...` as `python3 -I safe_fs.py <op>
//! ...` runs: what tests/pulsar.bats's safe_fs cases run in the port's
//! parity check (a python3 on their PATH hands safe_fs.py's calls here).
//! Not installed: the CLI and the apps call pulsar_core::safe_fs in
//! process.

use std::io::Write;

fn main() {
    let argv: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    let (mut out, mut err) = (std::io::stdout().lock(), std::io::stderr().lock());
    let st = pulsar_core::safe_fs::main(&argv, &mut out, &mut err);
    let _ = out.flush();
    std::process::exit(st)
}
