//! pulsar-release: `pulsar-release <script> [args]`, or run under a
//! script's own name (build.sh, nightly.sh, publish.sh, next-version.sh,
//! weekly.sh). See lib.rs.

use pulsar_release::{run, script_for, sh};

// The signal dispositions this was started with, read before Rust's runtime
// sets SIGPIPE to ignored: bash keeps what it was given (src/sh.rs).
#[used]
#[unsafe(link_section = ".init_array")]
static CAPTURE_ENTRY_SIGNALS: extern "C" fn() = sh::capture_entry_signals;

fn main() {
    // SIGPIPE back to what it was when this started, as bash has it (by
    // default a closed pipe ends the script; ignored, it stays ignored).
    sh::entry_sigpipe();
    // SAFETY: process-wide setup before anything else runs: the locale from
    // the environment, for the collation glob sorting uses.
    unsafe {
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
    // SHLVL one up, as bash's own start made it
    sh::shell_level_init();
    // The three with an EXIT trap: it runs on TERM, HUP and INT too.
    if matches!(script, "build" | "nightly" | "publish") {
        sh::install_exit_trap_signals();
    }
    std::process::exit(run(script, args));
}
