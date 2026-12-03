//! pulsar-settings -- Pulsar's own settings: what GNOME Settings has no room for.
//!
//! GNOME Settings takes no panels from outside its own build, so Pulsar's
//! live here. Stock libadwaita: a sidebar of pages, rows of switches and
//! buttons. Everything it shows or does goes through the same `pulsar` CLI
//! and GSettings keys a terminal would; it holds no state of its own. What
//! needs root goes through pkexec, which asks for the password like any
//! other system change.
//!
//! `pulsar-settings [appearance | updates | agents]` opens on that page; a
//! second launch raises the open window and turns to the page asked for.
//!
//! This library is the part without GTK: the pages' tables, every command
//! the window runs, and what each command's output becomes on screen
//! (settings), the session wording it shared with the Agents app through
//! pulsar_gui.py (gui), datetime.fromisoformat (isodate) and the Python
//! value semantics the original's text depends on (py). The window itself
//! is src/app.rs, in the binary, so the tests never load GTK.
//!
//! Where the original's handler raised on output it didn't expect (a
//! .get on a list, int() of a word), it stopped there with a traceback on
//! stderr and the window went on: here the handler stops at the same
//! point, and the traceback's last line goes to stderr.
//! (Port of scripts/pulsar-settings and the parts of scripts/pulsar_gui.py
//! it imports; same window, words, commands and settings.)

pub mod gui;
pub mod isodate;
pub mod py;
pub mod settings;
