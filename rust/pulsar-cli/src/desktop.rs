//! pulsar theme, pulsar screen and the commands that open Pulsar's apps:
//! doorways to the programs that do the work.

use crate::common::{self, die, exit};
use std::ffi::{OsStr, OsString};

const THEME_USAGE: &str = "usage: pulsar theme <command>

  list                      the themes, with swatches; * marks the current one
  set <theme>               recolor the desktop: accent, light/dark, GTK4 and
                            GTK3 apps, Ptyxis, btop, Text Editor, the top bar
                            and quick settings, the wallpaper, and coding
                            agents (Claude Code, Gemini CLI, opencode)
    --variant dark|light    pin one variant (default: follow Dark Style)
    --restart | --no-restart
                            open GTK apps keep the old colors until they
                            restart; by default you are asked, once per switch
  next | prev               cycle themes
  bg-next                   cycle the current theme's wallpapers
  current                   what is applied, and what it wrote
  revert [--to image]       back to stock GNOME, or with --to image to
                            the Pulsar image defaults
  audit [theme...]          WCAG contrast checks
  restart-apps [--yes]      list the open GTK apps still showing the
                            previous palette; --yes restarts them
  config [key [value]]      restart-prompt on|off
  import base16 <file|url>  add a base16/base24 scheme as your own theme

The Themes app does this too (Super+T, if the shortcut was free).
The image's themes are in /usr/share/pulsar/themes; yours in
~/.local/share/pulsar/themes.
";

const SCREEN_USAGE: &str = "usage: pulsar screen text    pick an area of the screen; its text goes on
                             the clipboard (English). Super+Print does this,
                             if the shortcut was free
       pulsar screen qr      pick an area; the QR code's contents go on the
                             clipboard. A code that is one http(s) link gets
                             an Open link button
";

/// pulsar theme: the theme engine is its own program, so this verb is a
/// doorway. Arguments go through untouched, --json and --help included.
pub fn cmd_theme(args: Vec<OsString>) -> ! {
    let first = args.first().map(|a| a.to_string_lossy().into_owned()).unwrap_or_default();
    if matches!(first.as_str(), "" | "-h" | "--help" | "help") {
        common::out(THEME_USAGE);
        exit(0);
    }
    let engine = common::env_or("PULSAR_THEME_ENGINE", "/usr/libexec/pulsar/pulsar-theme");
    if !common::executable(&engine) {
        die(&format!("theme engine not found at {engine}"));
    }
    common::exec(OsStr::new(&engine), &args)
}

/// pulsar screen text|qr: the text or QR code in a part of the screen,
/// onto the clipboard (rust/pulsar-screen does it).
pub fn cmd_screen(args: &[String]) -> ! {
    let first = args.first().map(String::as_str).unwrap_or("");
    match first {
        "text" | "qr" => {
            if args.len() != 1 {
                die("usage: pulsar screen text | qr");
            }
        }
        "-h" | "--help" | "help" | "" => {
            common::out(SCREEN_USAGE);
            exit(0)
        }
        _ => die("usage: pulsar screen text | qr"),
    }
    let tool = common::env_or("PULSAR_SCREEN_TOOL", "/usr/libexec/pulsar/pulsar-screen");
    if !common::executable(&tool) {
        die(&format!("not found: {tool}"));
    }
    common::exec(OsStr::new(&tool), &[OsString::from(first)])
}

/// Pulsar Settings' pages, as `pulsar-settings <page>` takes them
/// (rust/pulsar-settings/src/settings.rs, PAGES).
const SETTINGS_PAGES: [&str; 3] = ["appearance", "updates", "agents"];

const OPEN_USAGE: &str = "usage: pulsar open <app>

  settings [page]           Pulsar Settings: appearance | updates | agents
  agents [<session>]        the Agents app, on a session; --new starts one
  themes                    Themes
  commands                  Pulsar Commands
  welcome                   Welcome to Pulsar
  whats-new                 What's New
";

/// `pulsar open <app>`: opens one of Pulsar's apps, as the app grid does.
/// The user's systemd starts it as a unit of its own, so the terminal gets
/// its prompt back and closing it leaves the app open.
pub fn cmd_open(args: &[String]) -> ! {
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    let (program, rest): (&str, Vec<&str>) = match a.as_slice() {
        [] | ["-h" | "--help" | "help"] => {
            common::out(OPEN_USAGE);
            exit(0)
        }
        ["settings"] => ("pulsar-settings", vec![]),
        ["settings", page] if SETTINGS_PAGES.contains(page) => ("pulsar-settings", vec![page]),
        ["settings", ..] => die("usage: pulsar open settings [appearance | updates | agents]"),
        ["agents"] => ("pulsar-agents", vec![]),
        ["agents", "--new"] => ("pulsar-agents", vec!["--new"]),
        ["agents", session] if !session.starts_with('-') => ("pulsar-agents", vec![session]),
        ["agents", ..] => die("usage: pulsar open agents [<session> | --new]"),
        ["themes"] => ("pulsar-theme-picker", vec![]),
        ["commands"] => ("pulsar-menu", vec![]),
        ["welcome"] => ("pulsar-welcome", vec![]),
        ["whats-new"] => ("pulsar-welcome", vec!["--whats-new"]),
        [app @ ("themes" | "commands" | "welcome" | "whats-new"), ..] => die(&format!("usage: pulsar open {app}")),
        _ => die("usage: pulsar open settings | agents | themes | commands | welcome | whats-new"),
    };
    common::need_user("open");
    let app = format!("{}/{program}", common::env_or("PULSAR_APPS", "/usr/libexec/pulsar"));
    if !common::executable(&app) {
        die(&format!("not found: {app}"));
    }
    // the app starts in the user's systemd, with its environment, so what
    // this terminal has for a display says nothing
    let session = std::process::Command::new("systemctl")
        .args(["--user", "is-active", "--quiet", "graphical-session.target"])
        .status();
    if !session.is_ok_and(|s| s.success()) {
        die("there is no desktop session to open it in");
    }
    let mut argv: Vec<OsString> = ["--user", "--collect", "--quiet", "--", &app].iter().map(OsString::from).collect();
    argv.extend(rest.iter().map(OsString::from));
    common::exec(OsStr::new("systemd-run"), &argv)
}
