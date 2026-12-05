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
//! What the modules lean on: JSON is serde_json's, keys in the order they
//! came (json: a few accessors over its Value); numbers are formatted and
//! rounded by std (num); schema XML is read with roxmltree and theme files
//! with the toml crate; GVariant text and keyfiles are GLib's own (text).
//!
//! A run that fails says why in one line on stderr, "pulsar-theme: ...",
//! and exits 1 (error). Still carried from the Python original: stdout is
//! block-buffered when it is not a terminal, so stderr lines come out ahead
//! of it (sys).
//!
//! It is a library as well, for the GTK apps and the build's theme
//! programs: the items in `api` are re-exported here. `pulsar-theme-data`
//! (src/bin) answers the same calls as JSON lines.

// a failure nobody looked at is a bug here: every Result is used or let go by name
#![deny(unused_must_use)]

pub mod api;
pub mod args;
pub mod art;
pub mod color;
pub mod engine;
pub mod error;
pub mod import;
pub mod json;
pub mod num;
pub mod sys;
pub mod text;
pub mod theme;

pub use api::*;

use args::{Cli, Cmd};


/// A comma-separated list, when one was given
fn split(s: Option<String>) -> Option<Vec<String>> {
    s.filter(|s| !s.is_empty()).map(|s| s.split(',').map(String::from).collect())
}

/// The command. Some(status) from the two whose answer is their exit
/// status (audit, login-account).
fn run(cli: Cli) -> error::Result<Option<i32>> {
    let dry_run = matches!(cli.cmd, Cmd::Set { dry_run: true, .. });
    let locks = matches!(
        cli.cmd,
        Cmd::Set { .. } | Cmd::Next | Cmd::Prev | Cmd::BgNext | Cmd::FollowScheme | Cmd::WindowGlass { .. } | Cmd::Revert { .. } | Cmd::Init { .. }
    );
    if let Cmd::WindowGlass { login: true, .. } = cli.cmd {
        engine::await_shell()?;
    }
    if locks && !dry_run {
        let st = sys::state();
        sys::mkdirs(&st)?;
        let f = sys::lock(&sys::join(&st, ".lock"))?;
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
            let mut th = engine::load_theme_os(&theme)?;
            let policy = if restart {
                "restart"
            } else if no_restart {
                "note"
            } else {
                "ask"
            };
            engine::cmd_set_args(&mut th, &variant, only, dry_run, policy, extra, split(without))?;
        }
        Cmd::RestartApps { yes, json, ids } => engine::cmd_restart_apps(ids.filter(|s| !s.is_empty()), yes, json)?,
        Cmd::Config { key, value } => engine::cmd_config(key, value)?,
        Cmd::Audit { themes } => {
            let names: Vec<String> = if themes.is_empty() {
                let mut n: Vec<String> = engine::find_themes().into_iter().map(|(s, _)| s).collect();
                n.sort();
                n
            } else {
                themes
            };
            return Ok(Some(if engine::cmd_audit(&names)? > 0 { 1 } else { 0 }));
        }
        Cmd::Init { theme, force } => engine::cmd_init(&theme, force)?,
        Cmd::Notice => engine::cmd_notice()?,
        Cmd::List => engine::cmd_list()?,
        Cmd::Next => engine::cmd_cycle(1)?,
        Cmd::Prev => engine::cmd_cycle(-1)?,
        Cmd::BgNext => engine::cmd_bg_next()?,
        Cmd::LoginAccount => return Ok(Some(if engine::login_account() { 0 } else { 1 })),
        Cmd::FollowScheme => engine::cmd_follow_scheme()?,
        Cmd::WindowGlass { if_stale, login } => engine::cmd_window_glass(if_stale || login)?,
        Cmd::Current => engine::cmd_current()?,
        Cmd::Revert { to } => engine::revert(&to)?,
        Cmd::Targets => engine::cmd_targets()?,
        Cmd::Render { theme, out } => {
            let mut th = engine::load_theme_os(&theme)?;
            engine::cmd_render(&mut th, &out)?;
        }
        Cmd::Import { kind: _, src, name, accent, into, set } => engine::cmd_import_base16(
            &src, name, accent, into, set,
        )?,
    }
    Ok(None)
}

/// The whole run: its exit status. It is on a thread of its own so this
/// one can wait for it with Ctrl-C blocked.
pub fn main() -> i32 {
    sys::install_sigint();
    let t = std::thread::Builder::new().spawn(run_all).expect("thread");
    sys::block_sigint();
    t.join().unwrap_or(1)
}

fn run_all() -> i32 {
    let r = (|| -> error::Result<i32> {
        // the module's paths, read on import: HOME="~/x" fails here
        sys::init_env()?;
        if let Some(status) = run(args::parse())? {
            return Ok(status);
        }
        // a Ctrl-C no wait or write has seen yet
        sys::check_interrupt()?;
        Ok(0)
    })();
    // what print() held goes out first, then why the run failed; a stdout
    // that can't take it is reported after that, with status 120
    let flushed = sys::flush_out();
    let code = match r {
        Ok(code) => code,
        Err(e) => {
            if !e.msg.is_empty() {
                sys::eprint(&format!("pulsar-theme: {e}"));
            }
            if e.kind == error::Kind::Interrupted {
                // whoever started it sees it die of SIGINT
                sys::die_by_sigint()
            }
            e.exit_status()
        }
    };
    match flushed {
        Ok(()) => code,
        Err(e) => {
            sys::eprint(&format!("pulsar-theme: {}", sys::write_error(&e)));
            120
        }
    }
}
