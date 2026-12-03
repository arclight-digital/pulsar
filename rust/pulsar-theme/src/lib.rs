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
//! writing (json), argparse's command line (args), exceptions and their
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

use args::Args;
use pystr::PyStr;

/// `a.x.split(",") if a.x else None`
fn split(s: Option<PyStr>) -> Option<Vec<PyStr>> {
    s.filter(|s| !s.is_empty()).map(|s| s.split(','))
}

fn run(a: Args) {
    let cmd = a.cmd.as_str();
    let mut if_stale = a.flag("if_stale");
    if cmd == "window-glass" && a.flag("login") {
        engine::await_shell();
        if_stale = true;
    }
    if ["set", "next", "prev", "bg-next", "follow-scheme", "window-glass", "revert", "init"].contains(&cmd) && !a.flag("dry_run") {
        let st = sys::state();
        sys::mkdirs(&st);
        let f = sys::lock(&sys::join(&st, ".lock"));
        engine::LOCK.with(|l| *l.borrow_mut() = Some(f));
    }
    match cmd {
        "set" => {
            let mut only = split(a.py("only"));
            let mut extra = split(a.py("extra"));
            if let (Some(o), Some(e)) = (&only, &extra) {
                let mut both = o.clone();
                both.extend(e.iter().cloned());
                only = Some(both);
                extra = None;
            }
            let mut th = engine::load_theme_py(&a.py("theme").unwrap_or_default());
            let variant = a.str("variant").unwrap_or_else(|| "both".into());
            let policy = a.str("restart").unwrap_or_else(|| "ask".into());
            engine::cmd_set_args(&mut th, &variant, only, a.flag("dry_run"), &policy, extra, split(a.py("without")));
        }
        // an app id is a D-Bus name, ASCII: one with a byte that isn't
        // UTF-8 matches no app either way
        "restart-apps" => engine::cmd_restart_apps(a.str("ids").filter(|s| !s.is_empty()), a.flag("yes"), a.flag("json")),
        "config" => engine::cmd_config(a.py("key"), a.py("value")),
        "audit" => {
            let names = match a.list("themes") {
                Some(l) if !l.is_empty() => l,
                _ => {
                    let mut n: Vec<PyStr> = engine::find_themes().into_iter().map(|(s, _)| PyStr::from(s)).collect();
                    n.sort();
                    n
                }
            };
            exc::exit_code(if engine::cmd_audit(&names) > 0 { 1 } else { 0 });
        }
        "init" => engine::cmd_init(&a.py("theme").unwrap_or_else(|| PyStr::from("pulsar")), a.flag("force")),
        "notice" => engine::cmd_notice(),
        "list" => engine::cmd_list(),
        "next" => engine::cmd_cycle(1),
        "prev" => engine::cmd_cycle(-1),
        "bg-next" => engine::cmd_bg_next(),
        "login-account" => exc::exit_code(if engine::login_account() { 0 } else { 1 }),
        "follow-scheme" => engine::cmd_follow_scheme(),
        "window-glass" => engine::cmd_window_glass(if_stale),
        "current" => engine::cmd_current(),
        "revert" => engine::revert(&a.str("to").unwrap_or_else(|| "stock".into())),
        "targets" => engine::cmd_targets(),
        "render" => {
            let mut th = engine::load_theme_py(&a.py("theme").unwrap_or_default());
            engine::cmd_render(&mut th, &a.py("out").unwrap_or_default().path());
        }
        "import" => engine::cmd_import_base16(&a.py("src").unwrap_or_default(), a.py("name"), a.py("accent"), a.py("into"), a.list("set")),
        _ => {}
    }
}

/// The whole run: its exit status. JSON nests as deep as Python's stack
/// allowed (json.rs's MAX_DEPTH), and reading, writing and dropping it
/// recurse, so the run is on a thread with a stack that has room for it.
pub fn main() -> i32 {
    exc::install_hook();
    sys::install_sigint();
    let t = std::thread::Builder::new().stack_size(256 << 20).spawn(run_all).expect("thread");
    sys::block_sigint();
    t.join().unwrap_or(1)
}

fn run_all() -> i32 {
    // sys.argv: bytes that aren't UTF-8 are surrogates (surrogateescape)
    let argv: Vec<PyStr> = std::env::args_os().skip(1).map(|a| PyStr::decode_escape(a.as_encoded_bytes())).collect();
    let r = exc::catch(|| {
        // the module's paths, read on import: HOME="~/x" fails here
        sys::init_env();
        let a = args::parse(&argv);
        run(a);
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
