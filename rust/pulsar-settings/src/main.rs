//! pulsar-settings: Pulsar's own settings, what GNOME Settings has no room
//! for (src/lib.rs says how; src/app.rs is the window).
//! (Port of scripts/pulsar-settings; same window, words, commands and settings.)

mod app;

fn main() {
    std::process::exit(app::main());
}
