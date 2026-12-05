//! pulsar-theme: apply a theme's colors to apps, the terminal, the editor,
//! the top bar and the wallpaper.
//!
//! Installed as /usr/libexec/pulsar/pulsar-theme; `pulsar theme ...` execs it.
//!
//!   pulsar-theme list                     themes on the search path
//!   pulsar-theme set <name> [--variant dark|light|both] [--only t1,t2] [--dry-run]
//!   pulsar-theme next | prev              cycle through themes
//!   pulsar-theme bg-next                  cycle the current theme's wallpapers
//!   pulsar-theme current                  what is applied, and what it touched
//!   pulsar-theme revert [--to stock|image] put back everything; default is upstream GNOME
//!   pulsar-theme init                     first login (run once by pulsar-theme-init.service)
//!   pulsar-theme audit [theme...]         WCAG contrast checks
//!   pulsar-theme restart-apps [--yes]     GTK apps still holding the old palette
//!   pulsar-theme config [key [value]]     e.g. restart-prompt on|off
//!   pulsar-theme render <name> <dir>      render every target into <dir>, touch nothing
//!   pulsar-theme import base16 <file|url> [--name slug]
//!   pulsar-theme targets                  list targets and whether each is available here
//!
//! Every path comes from HOME / XDG_* and every setting goes through the
//! `dconf` CLI on the session bus (or the JSON file PULSAR_THEME_FAKE_DCONF
//! names, for the tests), so pointing those at a scratch tree and a private
//! D-Bus sandboxes it completely -- tests/theme-gate/ does exactly that.
//! What it writes, and why each piece exists, is in docs/theming.md.
//!
//! The original was Python, and the port keeps Python's behaviour where the
//! output depends on it: its float formatting and rounding (pyfmt), its
//! string methods and whitespace (text, unicode), json's reading and
//! writing (json), exceptions and their
//! last traceback line (exc), and a stdout that is block-buffered when it
//! is not a terminal (sys). Generated files are the same byte for byte for
//! every shipped theme. Known differences are listed in the port's commit.
//! (Port of scripts/pulsar-theme; same files, keys and output.)
//!
//! It is a library as well, for the GTK apps and the build's theme scripts
//! that loaded the Python engine as a module: the items in `api` (each
//! names the Python one it stands for) are re-exported here.
//! `pulsar-theme-data` (src/bin) answers the same calls as JSON lines, for
//! the Python scripts and for the tests that hold the library to the
//! Python engine's answers.

pub mod api;
pub mod args;
pub mod art;
pub mod color;
pub mod engine;
pub mod exc;
pub mod import;
pub mod json;
pub mod pyfmt;
pub mod pystr;
pub mod sys;
pub mod text;
pub mod theme;
pub mod unicode;
pub mod xml;

pub use api::*;

use args::{Cli, Cmd};
use pystr::PyStr;
use std::ffi::OsStr;

/// An argument that may name a file: its bytes as the engine holds a path
fn os(s: &OsStr) -> PyStr {
    PyStr::decode_escape(s.as_encoded_bytes())
}

/// A comma-separated list, when one was given
fn split(s: Option<String>) -> Option<Vec<PyStr>> {
    s.filter(|s| !s.is_empty()).map(|s| s.split(',').map(PyStr::from).collect())
}

fn run(cli: Cli) {
    let dry_run = matches!(cli.cmd, Cmd::Set { dry_run: true, .. });
    let locks = matches!(
        cli.cmd,
        Cmd::Set { .. } | Cmd::Next | Cmd::Prev | Cmd::BgNext | Cmd::FollowScheme | Cmd::WindowGlass { .. } | Cmd::Revert { .. } | Cmd::Init { .. }
    );
    if let Cmd::WindowGlass { login: true, .. } = cli.cmd {
        engine::await_shell();
    }
    if locks && !dry_run {
        let st = sys::state();
        sys::mkdirs(&st);
        let f = sys::lock(&sys::join(&st, ".lock"));
        engine::LOCK.with(|l| *l.borrow_mut() = Some(f));
    }
    match cli.cmd {
        Cmd::Set { theme, variant, only, extra, without, dry_run, restart, no_restart } => {
            let mut only = split(only);
            let mut extra = split(extra);
            if let (Some(o), Some(e)) = (&only, &extra) {
                let mut both = o.clone();
                both.extend(e.iter().cloned());
                only = Some(both);
                extra = None;
            }
            let mut th = engine::load_theme_py(&os(&theme));
            let policy = if restart {
                "restart"
            } else if no_restart {
                "note"
            } else {
                "ask"
            };
            engine::cmd_set_args(&mut th, &variant, only, dry_run, policy, extra, split(without));
        }
        Cmd::RestartApps { yes, json, ids } => engine::cmd_restart_apps(ids.filter(|s| !s.is_empty()), yes, json),
        Cmd::Config { key, value } => engine::cmd_config(key.map(PyStr::from), value.map(PyStr::from)),
        Cmd::Audit { themes } => {
            let names: Vec<PyStr> = if themes.is_empty() {
                let mut n: Vec<PyStr> = engine::find_themes().into_iter().map(|(s, _)| PyStr::from(s)).collect();
                n.sort();
                n
            } else {
                themes.into_iter().map(PyStr::from).collect()
            };
            exc::exit_code(if engine::cmd_audit(&names) > 0 { 1 } else { 0 });
        }
        Cmd::Init { theme, force } => engine::cmd_init(&os(&theme), force),
        Cmd::Notice => engine::cmd_notice(),
        Cmd::List => engine::cmd_list(),
        Cmd::Next => engine::cmd_cycle(1),
        Cmd::Prev => engine::cmd_cycle(-1),
        Cmd::BgNext => engine::cmd_bg_next(),
        Cmd::LoginAccount => exc::exit_code(if engine::login_account() { 0 } else { 1 }),
        Cmd::FollowScheme => engine::cmd_follow_scheme(),
        Cmd::WindowGlass { if_stale, login } => engine::cmd_window_glass(if_stale || login),
        Cmd::Current => engine::cmd_current(),
        Cmd::Revert { to } => engine::revert(&to),
        Cmd::Targets => engine::cmd_targets(),
        Cmd::Render { theme, out } => {
            let mut th = engine::load_theme_py(&os(&theme));
            engine::cmd_render(&mut th, &out);
        }
        Cmd::Import { kind: _, src, name, accent, into, set } => engine::cmd_import_base16(
            &os(&src),
            name.as_deref().map(os),
            accent.map(PyStr::from),
            into.as_deref().map(|p| os(p.as_os_str())),
            (!set.is_empty()).then(|| set.iter().map(|s| os(s)).collect()),
        ),
    }
}

/// The whole run: its exit status. It is on a thread of its own so this
/// one can wait for it with Ctrl-C blocked.
pub fn main() -> i32 {
    exc::install_hook();
    sys::install_sigint();
    let t = std::thread::Builder::new().spawn(run_all).expect("thread");
    sys::block_sigint();
    t.join().unwrap_or(1)
}

fn run_all() -> i32 {
    let r = exc::catch(|| {
        // the module's paths, read on import: HOME="~/x" fails here
        sys::init_env();
        run(args::parse());
        // a Ctrl-C no wait or write has seen yet
        sys::check_interrupt();
    });
    // what print() held goes out first, then sys.exit's message or the
    // traceback, as a Python script ends; a stdout that can't take it is
    // reported after them, with status 120
    let flushed = sys::flush_out();
    let code = match r {
        Ok(()) => 0,
        Err(e) if e.exit.is_some() => {
            if !e.msg.is_empty() {
                sys::eprint(&e.msg);
            }
            e.exit.unwrap()
        }
        Err(e) if e.name == "KeyboardInterrupt" => {
            sys::eprint(&e.line());
            sys::die_by_sigint()
        }
        Err(e) => {
            // the traceback's last line; its frames are the original's own
            sys::eprint(&e.line());
            1
        }
    };
    match flushed {
        Ok(()) => code,
        Err(e) => {
            sys::eprint(&format!("Exception ignored while flushing sys.stdout:\n{}", sys::write_error(&e).line()));
            120
        }
    }
}
