//! pulsar-release: `pulsar-release <script> [args]`, or run under a
//! script's own name (build.sh, nightly.sh, publish.sh, next-version.sh,
//! weekly.sh, repo-key.sh, sbom-changelog.sh, diff-chunk-metadata.sh,
//! rechunk-selftest.sh, sync-branding.sh). See lib.rs.

use pulsar_release::{run, script_for, sh};

/// Which signals this program was started with ignored, noted before
/// Rust's runtime start ignores SIGPIPE: bash keeps a signal ignored on entry
/// ignored, for itself and every command it runs (src/sh.rs).
#[used]
#[unsafe(link_section = ".init_array")]
static RECORD_ENTRY_SIGNALS: extern "C" fn() = record_entry_signals;

extern "C" fn record_entry_signals() {
    sh::record_entry_dispositions();
    pulsar_release::run::record_ignored_at_start();
}

fn main() {
    // SAFETY: process-wide setup before anything else runs. SIGPIPE back to
    // its default, as bash has it (a closed pipe ends the script), unless it
    // came ignored; and the locale from the environment, for the collation
    // glob sorting uses.
    unsafe {
        let pipe = if sh::ignored_at_entry(libc::SIGPIPE) { libc::SIG_IGN } else { libc::SIG_DFL };
        libc::signal(libc::SIGPIPE, pipe);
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
                eprintln!(
                    "usage: {base} build|nightly|publish|next-version|weekly|repo-key|sbom-changelog|diff-chunk-metadata|rechunk-selftest|sync-branding [arguments]"
                );
                std::process::exit(2);
            }
        },
    };
    sh::set_argv0(&a0);
    pulsar_release::run::set_program(script, &a0);
    const PORTED: &[&str] = &["next-version", "weekly", "sync-branding", "sbom-changelog", "repo-key", "diff-chunk-metadata", "rechunk-selftest", "publish", "build", "nightly"];
    if PORTED.contains(&script) {
        // SAFETY: back to the default the program was started with, unless
        // it came ignored (set up above).
        if matches!(script, "sync-branding" | "repo-key" | "diff-chunk-metadata" | "build") {
            pulsar_release::run::watch_signals();
        }
        std::process::exit(run(script, args));
    }
    // SHLVL one up, as bash's own start made it
    sh::shell_level_init();
    // The ones with an EXIT trap: it runs on bash's terminating signals too.
    if matches!(
        script,
        "build" | "nightly" | "publish" | "repo-key" | "sbom-changelog" | "diff-chunk-metadata" | "sync-branding"
    ) {
        sh::install_exit_trap_signals();
    }
    std::process::exit(run(script, args));
}
