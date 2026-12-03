/// Which signals this program was started with ignored, noted before Rust's
/// runtime start ignores SIGPIPE: bash keeps a signal ignored on entry
/// ignored, for itself and every command it runs (SIGPIPE under systemd's
/// IgnoreSIGPIPE=yes, a service's default, is the usual case).
#[used]
#[link_section = ".init_array"]
static RECORD_ENTRY_SIGNALS: extern "C" fn() = record_entry_signals;

extern "C" fn record_entry_signals() {
    pulsar_gate::sh::record_entry_dispositions();
}

fn main() -> std::process::ExitCode {
    pulsar_gate::main()
}
