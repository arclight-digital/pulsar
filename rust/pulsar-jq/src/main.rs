//! `pulsar-jq ARGS...`: the library as a command, for comparing it with
//! the jq program (tests/). Nothing ships it.

use std::io::{IsTerminal, Read, Write};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    let mut stdin = Vec::new();
    if !std::io::stdin().is_terminal() {
        let _ = std::io::stdin().read_to_end(&mut stdin);
    }
    let r = pulsar_jq::run(&args, &stdin);
    let _ = std::io::stderr().write_all(&r.err);
    let _ = std::io::stdout().write_all(&r.out);
    std::process::exit(r.status);
}
