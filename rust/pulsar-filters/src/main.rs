//! `pulsar-filters TOOL ARGS`: one of the crate's tools on this process's
//! stdin, stdout and stderr, for comparing it with the real one.

use std::os::unix::ffi::OsStringExt;

fn main() {
    let mut args: Vec<Vec<u8>> = std::env::args_os().skip(1).map(OsStringExt::into_vec).collect();
    if args.is_empty() {
        eprintln!("usage: pulsar-filters TOOL [ARGS]\ntools: {}", pulsar_filters::TOOLS.join(" "));
        std::process::exit(2);
    }
    let tool = String::from_utf8_lossy(&args.remove(0)).into_owned();
    std::process::exit(pulsar_filters::run_std(&tool, &args));
}
