//! The application: one window, a second launch turning it to a session
//! or a new one, a notification's Open landing in it.

pub mod dialogs;
pub mod disk;
pub mod inbox;
pub mod launcher;
pub mod rail;
pub mod sourceview;
pub mod status;
pub mod term;
pub mod widgets;
pub mod win;

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use gtk4 as gtk;
use libadwaita as adw;
use std::cell::RefCell;
use std::io::Write;
use std::rc::Rc;
use std::sync::atomic::{AtomicI64, Ordering};
use win::Agents;

thread_local! {
    /// the windows made, kept as long as they are open
    static WINDOWS: RefCell<Vec<Rc<Agents>>> = const { RefCell::new(Vec::new()) };
}

/// The window this app has, else a new one
fn window(app: &adw::Application) -> Rc<Agents> {
    if let Some(active) = app.active_window() {
        if let Some(w) = WINDOWS.with(|ws| ws.borrow().iter().find(|w| w.window.upcast_ref::<gtk::Window>() == &active).cloned()) {
            return w;
        }
    }
    let w = Agents::new(app);
    WINDOWS.with(|ws| ws.borrow_mut().push(w.clone()));
    let ww = w.window.clone();
    w.window.connect_destroy(move |_| {
        WINDOWS.with(|ws| ws.borrow_mut().retain(|x| x.window != ww));
    });
    w
}

static BEAT: AtomicI64 = AtomicI64::new(0);

/// The variable a restarted app carries: when (seconds since 1970) the app
/// before it restarted itself.
pub const RESTARTED: &str = "PULSAR_AGENTS_RESTARTED";
/// No second restart this soon after one: a freeze that comes back with the
/// app must not become a loop of windows.
pub const RESTART_GAP: u64 = 600;

/// A record of the next freeze, and a way out of one. When the main loop
/// hasn't run for `stuck` seconds, a line and every thread's stack (from
/// `eu-stack`, which the image ships) go to agents-freeze.log, once per
/// freeze. One wakeup every `every` seconds on each side. The monotonic
/// clock stops while the machine sleeps, so a suspend isn't a freeze.
/// SIGUSR1 is caught and leaves nothing.
///
/// `restart` is (seconds, arguments): a main loop stuck that long never
/// came back in practice (2026-12-07: GTK's Vulkan renderer waiting in the
/// NVIDIA driver, after a resume, on a fence that never signalled), and
/// nothing in the program can unblock it. So the program is replaced by a
/// new one of itself with those arguments. The sessions are tmux's and stay;
/// the terminals' ptys close with the old program, which ends its tmux
/// clients and what ran in a shell tab.
pub fn watch_freezes(stuck: i64, every: u32, restart: Option<(i64, Vec<std::ffi::OsString>)>) -> Option<std::fs::File> {
    let path = crate::logic::freeze_log();
    let _ = std::fs::create_dir_all(path.parent()?);
    let log = std::fs::OpenOptions::new().create(true).append(true).open(&path).ok()?;
    unsafe {
        extern "C" fn nothing(_: libc::c_int) {}
        libc::signal(libc::SIGUSR1, nothing as *const () as libc::sighandler_t);
    }
    BEAT.store(glib::monotonic_time(), Ordering::SeqCst);
    glib::timeout_add_seconds_local(every, || {
        BEAT.store(glib::monotonic_time(), Ordering::SeqCst);
        glib::ControlFlow::Continue
    });
    let mut out = log.try_clone().ok()?;
    let _ = std::thread::Builder::new().name("freeze-watch".into()).spawn(move || {
        let (mut dumped, mut stays) = (false, false);
        loop {
            std::thread::sleep(std::time::Duration::from_secs(every as u64));
            let late = (glib::monotonic_time() - BEAT.load(Ordering::SeqCst)) as f64 / 1e6;
            if late < stuck as f64 {
                (dumped, stays) = (false, false);
                continue;
            }
            if !dumped {
                dumped = true;
                let when = glib::DateTime::now_local().ok().and_then(|d| d.format("%Y-%m-%d %H:%M:%S").ok()).map(|s| s.to_string()).unwrap_or_default();
                let _ = writeln!(out, "\n== {when} pid {}: the main loop hasn't run for {:.0} s", std::process::id(), late);
                let _ = out.write_all(&stacks());
            }
            if let Some((after, args)) = restart.as_ref().filter(|(after, _)| !stays && late >= *after as f64) {
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
                let last = std::env::var(RESTARTED).ok().and_then(|v| v.parse::<u64>().ok());
                if let Some(ago) = last.map(|l| now.saturating_sub(l)).filter(|ago| *ago < RESTART_GAP) {
                    stays = true;
                    let _ = writeln!(out, "not restarting: the app restarted itself {ago} s ago");
                    continue;
                }
                let _ = writeln!(out, "restarting the app: stuck for {late:.0} s (limit {after} s)");
                use std::os::unix::process::CommandExt;
                let err = match std::env::current_exe() {
                    Ok(exe) => std::process::Command::new(exe).args(args).env(RESTARTED, now.to_string()).exec(),
                    Err(e) => e,
                };
                stays = true;
                let _ = writeln!(out, "not restarted: {err}");
            }
        }
    });
    Some(log)
}

/// Every thread's stack, from eu-stack: what it printed, and a line saying
/// why when it failed (a thread that ends while it reads fails it with the
/// other threads already printed).
fn stacks() -> Vec<u8> {
    let pid = std::process::id().to_string();
    match std::process::Command::new("timeout").args(["10", "eu-stack", "-p", &pid]).stdin(std::process::Stdio::null()).output() {
        Ok(o) if o.status.success() => o.stdout,
        Ok(mut o) => {
            o.stdout.extend(format!("(eu-stack {}: {})\n", o.status, String::from_utf8_lossy(&o.stderr).trim()).into_bytes());
            o.stdout
        }
        Err(e) => format!("(no stacks: {e})\n").into_bytes(),
    }
}

/// What the commands the app starts through GLib inherit from it: SIGXFSZ
/// ignored, and in a C or POSIX locale (no LC_ALL) LC_CTYPE set to a UTF-8
/// one, in the environment too. (SIGPIPE ignored: Rust's runtime does that.)
fn ignore_sigxfsz_and_set_a_utf8_ctype() {
    unsafe {
        libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
    }
    if std::env::var_os("LC_ALL").is_some_and(|v| !v.is_empty()) {
        return;
    }
    let cur = unsafe {
        let p = libc::setlocale(libc::LC_CTYPE, c"".as_ptr());
        if p.is_null() {
            return;
        }
        std::ffi::CStr::from_ptr(p).to_string_lossy().into_owned()
    };
    if cur != "C" && cur != "POSIX" {
        return;
    }
    for target in [c"C.UTF-8", c"C.utf8", c"UTF-8"] {
        if !unsafe { libc::setlocale(libc::LC_CTYPE, target.as_ptr()) }.is_null() {
            std::env::set_var("LC_CTYPE", target.to_str().unwrap());
            return;
        }
    }
}

pub fn main() -> glib::ExitCode {
    ignore_sigxfsz_and_set_a_utf8_ctype();
    let app = adw::Application::builder().application_id("digital.arclight.Pulsar.Agents").flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE).build();
    app.connect_startup(|_| {
        // 15 s to a record, 30 s to a restart
        let log = watch_freezes(15, 5, Some((30, Vec::new())));
        // the log stays open for the program's life
        std::mem::forget(log);
        let css = gtk::CssProvider::new();
        css.load_from_string(crate::logic::CSS);
        gtk::style_context_add_provider_for_display(&gdk::Display::default().unwrap(), &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    });
    app.connect_command_line(|a, cl| {
        let args: Vec<String> = cl.arguments().iter().skip(1).map(|s| s.to_string_lossy().into_owned()).collect();
        let w = window(a);
        w.window.present();
        if args.first().map(String::as_str) == Some("--new") {
            w.new_session();
        } else if let Some(n) = args.first() {
            w.show_session(n, true);
        }
        glib::ExitCode::SUCCESS
    });
    let act = gio::SimpleAction::new("open-session", Some(glib::VariantTy::STRING));
    let a2 = app.clone();
    act.connect_activate(move |_, p| {
        let w = window(&a2);
        w.window.present();
        if let Some(n) = p.and_then(|p| p.str().map(String::from)) {
            w.show_session(&n, true);
        }
    });
    app.add_action(&act);
    app.run()
}
