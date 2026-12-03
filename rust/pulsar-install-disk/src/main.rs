//! pulsar-install-disk: lay out a disk for Pulsar (src/lib.rs says how).
//! (Port of scripts/pulsar-install-disk; same arguments, commands, layouts
//! written, messages and exit codes.)

fn main() {
    std::process::exit(pulsar_install_disk::main());
}
