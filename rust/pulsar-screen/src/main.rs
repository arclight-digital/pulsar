//! pulsar-screen: copy the text, or the QR code, in a part of the screen
//! (src/lib.rs says how).
//! (Port of scripts/pulsar-screen; same arguments, commands, notifications
//! and exit codes.)

fn main() {
    std::process::exit(pulsar_screen::main());
}
