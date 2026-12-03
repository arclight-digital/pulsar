//! pulsar-shortcuts: offer Pulsar's keyboard shortcuts to an account, once
//! each (src/lib.rs says how).
//! (Port of scripts/pulsar-shortcuts; same arguments, gsettings calls,
//! notification, state file and exit codes.)

fn main() {
    std::process::exit(pulsar_shortcuts::main());
}
