//! pulsar theme and pulsar screen: doorways to the programs that do the
//! work. (Port of cli/lib/desktop.sh.)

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

fn exec(prog: &str, args: &[OsString]) -> ! {
    common::exec(OsStr::new(prog), args)
}

/// pulsar theme: the theme engine is its own program, so this verb is a
/// doorway. Arguments go through untouched, --json and --help included.
pub fn cmd_theme(args: Vec<OsString>) -> ! {
    let first = args.first().map(|a| a.to_string_lossy().into_owned()).unwrap_or_default();
    if matches!(first.as_str(), "" | "-h" | "--help" | "help") {
        common::out_cat(THEME_USAGE);
        exit(0);
    }
    let engine = common::env_or("PULSAR_THEME_ENGINE", "/usr/libexec/pulsar/pulsar-theme");
    if !common::executable(&engine) {
        die(&format!("theme engine not found at {engine}"));
    }
    exec(&engine, &args)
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
            common::out_cat(SCREEN_USAGE);
            exit(0)
        }
        _ => die("usage: pulsar screen text | qr"),
    }
    let tool = common::env_or("PULSAR_SCREEN_TOOL", "/usr/libexec/pulsar/pulsar-screen");
    if !common::executable(&tool) {
        die(&format!("not found: {tool}"));
    }
    exec(&tool, &[OsString::from(first)])
}
