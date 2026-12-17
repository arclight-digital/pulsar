//! What the picker decides, apart from the widgets: the commands it runs,
//! which cards a search keeps, and what it says after a switch. The window
//! (main.rs) does only these; the tests check them without a display.

use pulsar_theme::{App, Error};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

pub const APP_ID: &str = "digital.arclight.Pulsar.ThemePicker";
pub const TITLE: &str = "Themes";
pub const SUBTITLE: &str = "Enter to apply · Esc to close · type to search";

/// HERE: the folder the picker runs from, links resolved (/usr/libexec/pulsar),
/// where the engine command and Pulsar Settings sit beside it
pub fn here() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}

fn argv(prog: PathBuf, args: &[&str]) -> Vec<OsString> {
    std::iter::once(prog.into_os_string()).chain(args.iter().map(OsString::from)).collect()
}

/// Pulsar Settings, on the page with the effects (the Shell extension's)
pub fn settings_argv(here: &Path) -> Vec<OsString> {
    argv(here.join("pulsar-settings"), &["appearance"])
}

/// The switch: the engine sets the theme and leaves open apps alone; the
/// picker asks about them itself.
pub fn set_argv(here: &Path, slug: &str) -> Vec<OsString> {
    argv(here.join("pulsar-theme"), &["set", slug, "--no-restart"])
}

/// Restart exactly the apps the user just confirmed: no second scan.
pub fn restart_argv(here: &Path, ids: &[&str]) -> Vec<OsString> {
    argv(here.join("pulsar-theme"), &["restart-apps", "--yes", "--ids", &ids.join(",")])
}

/// A card's tooltip: the command that applies it by hand
pub fn tooltip(slug: &str) -> String {
    format!("pulsar theme set {slug}")
}

/// Whether a search keeps a card: the query (trimmed, lowercased) in the
/// theme's name or author, lowercased, or in its slug. An empty query keeps all.
pub fn matches(query: &str, name: &str, slug: &str, author: &str) -> bool {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return true;
    }
    name.to_lowercase().contains(&q) || slug.contains(&q) || author.to_lowercase().contains(&q)
}

/// Like matches, for a card that may be hidden (out of season or an easter egg
/// and not currently applied): hidden cards stay out of the default grid and
/// appear only on an exact case-insensitive match for their slug or name.
pub fn matches_entry(query: &str, name: &str, slug: &str, author: &str, hidden: bool) -> bool {
    if !hidden {
        return matches(query, name, slug, author);
    }
    let q = query.trim().to_lowercase();
    !q.is_empty() && (q == slug || q == name.to_lowercase())
}

/// The failed switch's dialog text: the end of what `set` printed, or a
/// line naming the command when it printed nothing
pub fn failure_body(out: &str, slug: &str) -> String {
    let s = out.trim();
    let n = s.chars().count();
    let tail: String = s.chars().skip(n.saturating_sub(600)).collect();
    if tail.is_empty() {
        format!("pulsar-theme set {slug} failed")
    } else {
        tail
    }
}

/// After a switch: close (saying NOTE first when open apps keep the old
/// colors), or ask to restart the apps that can be.
#[derive(Debug, PartialEq)]
pub enum After {
    Close { note: bool },
    Ask,
}

/// What follows a pick: the restart-prompt setting is read only when
/// there is something to restart; Err is why it could not be read.
pub fn after(restart: &[App], manual: &[App], prompt: impl FnOnce() -> Result<String, Error>) -> Result<After, Error> {
    if restart.is_empty() || prompt()? != "on" {
        return Ok(After::Close { note: !restart.is_empty() || !manual.is_empty() });
    }
    Ok(After::Ask)
}

pub fn restart_heading(n: usize) -> String {
    format!("Restart {n} open app{} to apply the theme?", if n != 1 { "s" } else { "" })
}

pub fn restart_body(restart: &[App], manual: &[App]) -> String {
    let names = restart.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(", ");
    let mut body = if restart.len() == 1 {
        format!("{names} will quit and reopen. If it has unsaved work, it will ask first.")
    } else {
        format!("These apps will quit and reopen: {names}. Apps with unsaved work will ask first.")
    };
    if !manual.is_empty() {
        let m = manual.iter().map(|a| a.name.as_str()).collect::<Vec<_>>().join(", ");
        body.push_str(&format!("\n\nReopen these yourself: {m}."));
    }
    body
}

/// The bus names of the apps to restart, for --ids
pub fn ids(restart: &[App]) -> Vec<&str> {
    restart.iter().map(|a| a.id.as_str()).collect()
}

/// The line the picker prints for the note
pub fn toast_line(text: &str) -> String {
    format!("pulsar-theme: {text}")
}

/// One line to stdout, written at once. A write that fails is the Err,
/// never a panic: this runs in GTK callbacks.
pub fn print_line(out: &mut dyn std::io::Write, line: &str) -> Result<(), Error> {
    writeln!(out, "{line}").and_then(|()| out.flush()).map_err(|e| pulsar_theme::sys::write_error(&e))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(id: &str, name: &str) -> App {
        App { id: id.into(), path: format!("/{}", id.replace('.', "/")), name: name.into(), flatpak: false, desktop: String::new(), pid: None }
    }

    fn strs(v: &[OsString]) -> Vec<String> {
        v.iter().map(|s| s.to_string_lossy().into_owned()).collect()
    }

    fn unasked() -> Result<String, Error> {
        panic!("read restart-prompt with nothing to restart")
    }

    #[test]
    fn the_commands_are_the_engine_and_settings_beside_the_picker() {
        let h = Path::new("/usr/libexec/pulsar");
        assert_eq!(strs(&set_argv(h, "nord")), ["/usr/libexec/pulsar/pulsar-theme", "set", "nord", "--no-restart"]);
        assert_eq!(
            strs(&restart_argv(h, &["org.gnome.TextEditor", "org.gnome.Nautilus"])),
            ["/usr/libexec/pulsar/pulsar-theme", "restart-apps", "--yes", "--ids", "org.gnome.TextEditor,org.gnome.Nautilus"]
        );
        assert_eq!(strs(&settings_argv(h)), ["/usr/libexec/pulsar/pulsar-settings", "appearance"]);
        assert_eq!(tooltip("tokyo-night"), "pulsar theme set tokyo-night");
    }

    #[test]
    fn here_is_the_folder_of_the_running_program() {
        let exe = std::fs::canonicalize(std::env::current_exe().unwrap()).unwrap();
        assert_eq!(here(), exe.parent().unwrap());
    }

    #[test]
    fn a_search_matches_name_author_and_slug() {
        assert!(matches("", "Nord", "nord", ""));
        assert!(matches("   ", "Nord", "nord", ""));
        // name and author ignore case; the query is trimmed and lowercased
        assert!(matches("  NOR ", "Nord", "nord", ""));
        assert!(matches("arctic", "Nord", "nord", "Arctic Ice Studio"));
        assert!(matches("night", "Tokyo Night", "tokyo-night", ""));
        // the slug is matched as it is (slugs are lowercase already)
        assert!(matches("o-n", "Tokyo Night", "tokyo-night", ""));
        assert!(!matches("o-n", "Tokyo Night", "tokyonight", ""));
        assert!(!matches("gruv", "Nord", "nord", "Arctic Ice Studio"));
        // lowercase as Unicode has it: a final sigma, and the dotted capital I
        assert!(matches("ς", "ΟΔΟΣ", "x", ""));
        assert!(matches("i\u{307}", "İzmir", "x", ""));
    }

    #[test]
    fn hidden_entries_stay_out_of_default_browse_and_unlock_on_exact_match() {
        // visible card behaves like matches()
        assert!(matches_entry("", "Christmas", "christmas", "Arclight", false));
        assert!(matches_entry("chris", "Christmas", "christmas", "Arclight", false));
        // hidden/out-of-season card stays hidden on empty query and partial substring
        assert!(!matches_entry("", "Christmas", "christmas", "Arclight", true));
        assert!(!matches_entry("   ", "Christmas", "christmas", "Arclight", true));
        assert!(!matches_entry("chris", "Christmas", "christmas", "Arclight", true));
        assert!(!matches_entry("arclight", "Christmas", "christmas", "Arclight", true));
        // exact slug or name unlocks it (case-insensitive)
        assert!(matches_entry("christmas", "Christmas", "christmas", "Arclight", true));
        assert!(matches_entry("  CHRISTMAS ", "Christmas", "christmas", "Arclight", true));
    }

    #[test]
    fn a_failed_switch_shows_the_last_600_characters_or_names_the_command() {
        assert_eq!(failure_body("", "nord"), "pulsar-theme set nord failed");
        assert_eq!(failure_body(" \n\t", "nord"), "pulsar-theme set nord failed");
        assert_eq!(failure_body("\nboom\n", "nord"), "boom");
        let long = format!("{}{}", "a".repeat(10), "é".repeat(600));
        assert_eq!(failure_body(&long, "x"), "é".repeat(600));
        assert_eq!(failure_body(&format!("x{}", "b".repeat(599)), "x"), format!("x{}", "b".repeat(599)));
    }

    #[test]
    fn after_a_switch_it_asks_only_with_apps_to_restart_and_the_prompt_on() {
        let (te, notes) = (app("org.gnome.TextEditor", "Text Editor"), app("org.example.Notes", "Notes"));
        // nothing open: close, nothing said, the setting never read
        assert_eq!(after(&[], &[], unasked).unwrap(), After::Close { note: false });
        // only apps to reopen by hand: the note
        assert_eq!(after(&[], std::slice::from_ref(&notes), unasked).unwrap(), After::Close { note: true });
        // the prompt off: the note
        assert_eq!(after(std::slice::from_ref(&te), &[], || Ok("off".into())).unwrap(), After::Close { note: true });
        assert_eq!(after(std::slice::from_ref(&te), &[], || Ok("on".into())).unwrap(), After::Ask);
        // anything but "on" (a hand-edited theme.conf) is not on: the note,
        // no question
        for v in ["ON", "On", "yes", "true", "", " on"] {
            assert_eq!(after(std::slice::from_ref(&te), &[], || Ok(v.into())).unwrap(), After::Close { note: true }, "{v:?}");
        }
        let e = after(&[te], &[], || Err(Error::failed("x"))).unwrap_err();
        assert_eq!(e.msg, "x");
    }

    #[test]
    fn the_restart_question_names_the_apps() {
        let (te, na, notes) = (app("org.gnome.TextEditor", "Text Editor"), app("org.gnome.Nautilus", "Files"), app("org.example.Notes", "Notes"));
        assert_eq!(restart_heading(1), "Restart 1 open app to apply the theme?");
        assert_eq!(restart_heading(2), "Restart 2 open apps to apply the theme?");
        assert_eq!(
            restart_body(&[te.clone(), na.clone()], &[]),
            "These apps will quit and reopen: Text Editor, Files. Apps with unsaved work will ask first."
        );
        assert_eq!(
            restart_body(std::slice::from_ref(&te), &[notes.clone(), na.clone()]),
            "Text Editor will quit and reopen. If it has unsaved work, it will ask first.\n\nReopen these yourself: Notes, Files."
        );
        assert_eq!(ids(&[te, na]), ["org.gnome.TextEditor", "org.gnome.Nautilus"]);
    }

    /// a stdout or stderr that takes nothing (a closed pipe)
    struct Broken;
    impl std::io::Write for Broken {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::from_raw_os_error(32)) // EPIPE
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Err(std::io::Error::from_raw_os_error(32)) // EPIPE
        }
    }

    #[test]
    fn a_line_printed_to_a_stdout_that_cant_take_it_is_an_error_never_a_panic() {
        let mut out = Vec::new();
        print_line(&mut out, "b").unwrap();
        assert_eq!(out, b"b\n");
        let e = print_line(&mut Broken, "c").unwrap_err();
        assert_eq!(e.to_string(), "can't write to stdout: Broken pipe");
    }

    #[test]
    fn the_window_never_prints_through_a_macro_that_panics_on_a_failed_write() {
        // println!/eprintln! panic when the write fails, and a panic in a GTK
        // callback aborts the process: the window writes through print_line
        // and pulsar_theme::sys::eprint, which don't
        let main = include_str!("main.rs");
        for m in ["println!", "eprintln!", "print!(", "eprint!(", "dbg!"] {
            assert!(!main.contains(m), "main.rs uses {m}");
        }
    }

    #[test]
    fn the_lines_it_prints() {
        assert_eq!(toast_line(pulsar_theme::NOTE), "pulsar-theme: open apps pick up the new colors when they are relaunched");
        assert_eq!(SUBTITLE, "Enter to apply \u{b7} Esc to close \u{b7} type to search");
        assert_eq!((APP_ID, TITLE), ("digital.arclight.Pulsar.ThemePicker", "Themes"));
    }
}
