//! pulsar-release: `pulsar-release <program> [args]`, or run under a
//! script's own name (build.sh, nightly.sh, publish.sh, next-version.sh,
//! weekly.sh, repo-key.sh, sbom-changelog.sh, diff-chunk-metadata.sh,
//! rechunk-selftest.sh, sync-branding.sh). See lib.rs.

use pulsar_release::{run, script_for};

/// Which signals this program was started with ignored, noted before
/// Rust's start-up ignores SIGPIPE: a signal ignored when the program
/// started stays ignored, for it and for the commands it runs (src/run.rs).
#[used]
#[unsafe(link_section = ".init_array")]
static RECORD_IGNORED_AT_START: extern "C" fn() = record_ignored_at_start;

extern "C" fn record_ignored_at_start() {
    run::record_ignored_at_start();
}

fn main() {
    let argv: Vec<String> = std::env::args_os().map(|a| a.to_string_lossy().into_owned()).collect();
    let a0 = argv.first().cloned().unwrap_or_else(|| "pulsar-release".into());
    let base = a0.rsplit('/').next().unwrap_or(&a0).to_string();
    let (program, args) = match script_for(&base) {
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
    run::set_program(program, &a0);
    // The ones that leave something to undo: a signal runs their cleanup
    // first. nightly and publish start watching themselves, once they have
    // set the environment their commands get.
    if matches!(program, "sync-branding" | "repo-key" | "diff-chunk-metadata" | "build") {
        run::watch_signals();
    }
    std::process::exit(pulsar_release::run(program, args));
}
