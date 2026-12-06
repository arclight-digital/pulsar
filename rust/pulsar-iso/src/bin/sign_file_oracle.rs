//! sign-file-oracle: see src/sign_file_oracle.rs.

/// Which signals this program was started with ignored, noted before
/// Rust's runtime start ignores SIGPIPE.
#[used]
#[unsafe(link_section = ".init_array")]
static RECORD_IGNORED_AT_START: extern "C" fn() = record_ignored_at_start;

extern "C" fn record_ignored_at_start() {
    pulsar_iso::sign_file_oracle::record_ignored_at_start();
}

fn main() {
    pulsar_iso::sign_file_oracle::main()
}
