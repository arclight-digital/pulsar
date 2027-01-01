//! pulsar-welcome: the first-login welcome: six pages, then out of the way.
//!
//! With --whats-new it is one page instead: what changed in the release this
//! machine runs, from the release notes (whats_new). The notification after
//! an update opens it, and so does "What's New" on the app grid entry.
//!
//! Started once per account by pulsar-welcome.service with --first-login,
//! which only fires on a new account's first desktop session (see that unit,
//! and fresh_account() in the theme engine). With --first-login the window
//! stamps $XDG_STATE_HOME/pulsar-welcome/shown.json as soon as it is up, so
//! it never comes back. Without it (the "Welcome to Pulsar" entry in the app
//! grid) it simply opens, stamp or no stamp.
//!
//! The theme page is the picker's card grid (pulsar-theme-cards), applying
//! through `pulsar-theme set` exactly as the picker does. This window is
//! libadwaita, so it re-reads the account's gtk.css after a switch and
//! recolors itself: the welcome is its own demo.

pub mod logic;
mod ui;
pub mod whats_new;

use std::ffi::OsString;
use std::time::{Duration, Instant};

pub fn main() -> i32 {
    let argv: Vec<OsString> = std::env::args_os().collect();
    let has = |f: &str| argv.iter().skip(1).any(|a| a == f);
    let first = has("--first-login");
    // the notes for this release; none (a release without notes, a checkout
    // without a release file) opens the tour instead
    let news = if has("--whats-new") { whats_new::notes(None) } else { None };
    let stamp = match logic::stamp() {
        Ok(s) => s,
        Err(e) => {
            eprintln!("pulsar-welcome: {e}");
            return 1;
        }
    };
    if first && stamp.exists() {
        // the unit's condition already says this; a second guard costs nothing
        let pending = match logic::pending() {
            Ok(p) => p,
            Err(e) => {
                eprintln!("pulsar-welcome: {e}");
                return 1;
            }
        };
        if let Err(e) = std::fs::remove_file(&pending) {
            if e.kind() != std::io::ErrorKind::NotFound {
                eprintln!("pulsar-welcome: {}", pulsar_theme::Error::io(&e, &pending));
                return 1;
            }
        }
        return 0;
    }
    // tests: the stamp logic without a display
    if std::env::var_os("PULSAR_WELCOME_STAMP_ONLY").is_some_and(|v| !v.is_empty()) {
        if first {
            logic::mark_shown();
        }
        return 0;
    }
    if first {
        // On a fresh ISO install, gnome-initial-setup already finished before
        // login and wrote ~/.config/gnome-initial-setup-done: open right away.
        // On an admin-created account (in-session GIS), pulsar-welcome.service
        // orders After=gnome-initial-setup-first-login.service; keep the /proc
        // guard only when the done marker is absent or GIS is still running.
        if !logic::initial_setup_done() || logic::initial_setup_running() {
            let deadline = Instant::now() + Duration::from_secs(3600);
            if !logic::initial_setup_running() {
                std::thread::sleep(Duration::from_secs(3));
            }
            while logic::initial_setup_running() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_secs(2));
            }
        }
    }
    let argv_s: Vec<String> = argv.iter().map(|a| a.to_string_lossy().into_owned()).collect();
    ui::run(argv_s, first, news)
}
