//! pulsar-settings -- Pulsar's own settings: what GNOME Settings has no room for.
//!
//! GNOME Settings takes no panels from outside its own build, so Pulsar's
//! are here. Stock libadwaita: a sidebar of pages, rows of switches and
//! buttons. Everything it shows or does goes through the same `pulsar` CLI
//! and GSettings keys a terminal would; it holds no state of its own. What
//! needs root goes through pkexec, which asks for the password like any
//! other system change.
//!
//! `pulsar-settings [appearance | updates | agents]` opens on that page; a
//! second launch raises the open window and turns to the page asked for.
//!
//! This library is the part without GTK: the pages' tables, every command
//! the window runs, and what each command's output becomes on screen. The
//! window itself is src/app.rs, in the binary, so the tests never load GTK.

pub mod settings;
