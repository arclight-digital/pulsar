//! pulsar-release: `pulsar-release <script> [args]`, or run under a
//! script's own name (build.sh, nightly.sh, publish.sh, next-version.sh,
//! weekly.sh). See lib.rs.

use pulsar_release::{run, script_for, sh};

fn main() {
    // SAFETY: process-wide setup before anything else runs. SIGPIPE back to
    // its default, as bash has it (a closed pipe ends the script), and the
    // locale from the environment, for the collation glob sorting uses.
    unsafe {
        libc::signal(libc::SIGPIPE, libc::SIG_DFL);
        libc::setlocale(libc::LC_ALL, c"".as_ptr());
    }
    let argv: Vec<String> = std::env::args_os().map(|a| a.to_string_lossy().into_owned()).collect();
    let a0 = argv.first().cloned().unwrap_or_else(|| "pulsar-release".into());
    let base = a0.rsplit('/').next().unwrap_or(&a0).to_string();
    let (script, args) = match script_for(&base) {
        Some(s) => (s, &argv[1.min(argv.len())..]),
        None => match argv.get(1).and_then(|a| script_for(a)) {
            Some(s) => (s, &argv[2..]),
            None => {
                eprintln!("usage: {base} build|nightly|publish|next-version|weekly [arguments]");
                std::process::exit(2);
            }
        },
    };
    sh::set_argv0(&a0);
    // The three with an EXIT trap: it runs on TERM, HUP and INT too.
    if matches!(script, "build" | "nightly" | "publish") {
        sh::install_exit_trap_signals();
    }
    std::process::exit(run(script, args));
}
