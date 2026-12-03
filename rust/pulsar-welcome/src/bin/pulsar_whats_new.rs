//! pulsar_whats_new --notify | --print: see pulsar_welcome::whats_new.
//! (Port of scripts/pulsar_whats_new.py; same arguments, output and files.)

fn main() {
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    std::process::exit(pulsar_welcome::whats_new::main(&args));
}
