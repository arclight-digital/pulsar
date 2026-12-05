//! For the side-by-side runs only (cargo feature "drive", never in the
//! image): each --shots picture gets the window's widget tree beside it, and
//! PULSAR_INSTALLER_DRIVE names a script of steps that walks the pages as a
//! person would, dumping the tree and the picture where it says, so two
//! builds' trees can be compared line for line. (A string property is
//! written as JSON, characters past ASCII as they are.)
//!
//! The script, one step a line: `wait MS`, `dump NAME`, `click LABEL` (a
//! mapped button), `activate TITLE` (a mapped row), `type TITLE TEXT` (an
//! entry row), `enter TITLE` (Enter in an entry row), `toggle LABEL` (a check
//! button or switch row), `close` (the window's close), `signal NAME` (to
//! this process), `quit`.

use std::cell::RefCell;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use adw::prelude::*;
use gtk::glib;
use gtk::glib::translate::ToGlibPtr;

use crate::app::Installer;

/// Properties whose value follows the clock or the pointer, not the program.
const SKIP: &[&str] = &["has-focus", "is-focus", "cursor-position", "selection-bound", "scroll-offset"];

fn value_text(v: &glib::Value) -> Option<String> {
    let t = v.type_();
    Some(if t == glib::Type::BOOL {
        if v.get::<bool>().ok()? { "True".into() } else { "False".into() }
    } else if t == glib::Type::I32 {
        v.get::<i32>().ok()?.to_string()
    } else if t == glib::Type::U32 {
        v.get::<u32>().ok()?.to_string()
    } else if t == glib::Type::I64 {
        v.get::<i64>().ok()?.to_string()
    } else if t == glib::Type::U64 {
        v.get::<u64>().ok()?.to_string()
    } else if t == glib::Type::F64 {
        format!("{:.3}", v.get::<f64>().ok()?)
    } else if t == glib::Type::F32 {
        format!("{:.3}", v.get::<f32>().ok()? as f64)
    } else if t == glib::Type::STRING {
        match v.get::<Option<String>>().ok()? {
            Some(s) => serde_json::to_string(&s).unwrap_or_default(),
            None => "None".into(),
        }
    } else if t.is_a(glib::Type::ENUM) {
        let raw: *const glib::gobject_ffi::GValue = v.to_glib_none().0;
        unsafe { glib::gobject_ffi::g_value_get_enum(raw) }.to_string()
    } else if t.is_a(glib::Type::FLAGS) {
        let raw: *const glib::gobject_ffi::GValue = v.to_glib_none().0;
        unsafe { glib::gobject_ffi::g_value_get_flags(raw) }.to_string()
    } else {
        return None;
    })
}

fn walk(w: &gtk::Widget, depth: usize, out: &mut String) {
    let _ = write!(out, "{}{}", "  ".repeat(depth), w.type_().name());
    let mut cls: Vec<String> = w.css_classes().iter().map(|c| c.to_string()).collect();
    cls.sort();
    let _ = write!(out, " css=[{}]", cls.join(","));
    let mut props: Vec<(String, String)> = Vec::new();
    for ps in w.list_properties().iter() {
        if !ps.flags().contains(glib::ParamFlags::READABLE) || SKIP.contains(&ps.name()) {
            continue;
        }
        let v = w.property_value(ps.name());
        if let Some(t) = value_text(&v) {
            props.push((ps.name().to_string(), t));
        }
    }
    props.sort();
    for (k, v) in props {
        let _ = write!(out, " {k}={v}");
    }
    if let Some(nav) = w.downcast_ref::<adw::NavigationView>() {
        let stack = nav.navigation_stack();
        let tags: Vec<String> = (0..stack.n_items())
            .filter_map(|i| stack.item(i).and_then(|o| o.downcast::<adw::NavigationPage>().ok()))
            .map(|p| p.tag().map(|t| t.to_string()).unwrap_or_else(|| "None".into()))
            .collect();
        let _ = write!(out, " stack=[{}]", tags.join(","));
    }
    out.push('\n');
    let mut c = w.first_child();
    while let Some(ch) = c {
        walk(&ch, depth + 1, out);
        c = ch.next_sibling();
    }
}

/// The window's widget tree, every widget with its readable properties.
pub fn dump_tree(win: &impl IsA<gtk::Widget>, path: &Path) {
    let mut out = String::new();
    walk(win.upcast_ref(), 0, &mut out);
    let _ = std::fs::write(path, out);
}

fn save(win: &adw::ApplicationWindow, path: &Path) {
    let (w, h) = (win.width(), win.height());
    let snap = gtk::Snapshot::new();
    gtk::WidgetPaintable::new(Some(win)).snapshot(&snap, w as f64, h as f64);
    dump_tree(win, &path.with_extension("txt"));
    if let Some(node) = snap.to_node() {
        if let Some(r) = win.renderer() {
            let tex = r.render_texture(&node, Some(&gtk::graphene::Rect::new(0.0, 0.0, w as f32, h as f32)));
            let _ = tex.save_to_png(path);
        }
    }
}

/// The first mapped widget under w that `pick` takes, depth first.
fn find(w: &gtk::Widget, pick: &dyn Fn(&gtk::Widget) -> bool) -> Option<gtk::Widget> {
    if w.is_mapped() && pick(w) {
        return Some(w.clone());
    }
    let mut c = w.first_child();
    while let Some(ch) = c {
        if let Some(f) = find(&ch, pick) {
            return Some(f);
        }
        c = ch.next_sibling();
    }
    None
}

fn row_titled<T: IsA<gtk::Widget> + IsA<adw::PreferencesRow>>(root: &gtk::Widget, title: &str) -> Option<T> {
    find(root, &|w| w.downcast_ref::<T>().is_some_and(|r| r.title() == title)).and_then(|w| w.downcast::<T>().ok())
}

fn step(win: &Rc<Installer>, line: &str, out: &Path, n: &RefCell<usize>) -> u64 {
    let root: gtk::Widget = win.win.clone().upcast();
    let (cmd, rest) = line.split_once(' ').unwrap_or((line, ""));
    let say = |what: &str| eprintln!("drive: {line}: {what}");
    match cmd {
        "wait" => return rest.parse().unwrap_or(0),
        "dump" => {
            *n.borrow_mut() += 1;
            save(&win.win, &out.join(format!("{:02}-{rest}.png", n.borrow())));
        }
        "click" => match find(&root, &|w| w.downcast_ref::<gtk::Button>().is_some_and(|b| b.label().as_deref() == Some(rest))) {
            Some(b) => b.downcast::<gtk::Button>().expect("a button").emit_clicked(),
            None => say("no such button"),
        },
        "activate" => match row_titled::<adw::ActionRow>(&root, rest) {
            Some(r) => r.emit_by_name::<()>("activated", &[]),
            None => say("no such row"),
        },
        "type" => {
            let (title, text) = rest.split_once('|').unwrap_or((rest, ""));
            match row_titled::<adw::EntryRow>(&root, title) {
                Some(r) => r.set_text(text),
                None => say("no such entry"),
            }
        }
        "enter" => match row_titled::<adw::EntryRow>(&root, rest) {
            Some(r) => r.emit_by_name::<()>("entry-activated", &[]),
            None => say("no such entry"),
        },
        "toggle" => {
            if let Some(r) = row_titled::<adw::SwitchRow>(&root, rest) {
                r.set_active(!r.is_active());
            } else if let Some(c) = find(&root, &|w| {
                w.downcast_ref::<gtk::CheckButton>().is_some_and(|c| c.label().as_deref() == Some(rest))
            }) {
                let c = c.downcast::<gtk::CheckButton>().expect("a check button");
                c.set_active(!c.is_active());
            } else {
                say("no such toggle");
            }
        }
        "close" => win.win.close(),
        "signal" => {
            let sig = match rest {
                "TERM" => libc::SIGTERM,
                "HUP" => libc::SIGHUP,
                "INT" => libc::SIGINT,
                _ => 0,
            };
            unsafe {
                libc::kill(libc::getpid(), sig);
            }
        }
        "quit" => win.app.quit(),
        _ => say("unknown step"),
    }
    0
}

fn next(win: Rc<Installer>, lines: Rc<Vec<String>>, i: usize, out: Rc<PathBuf>, n: Rc<RefCell<usize>>) {
    if i >= lines.len() {
        return;
    }
    let wait = step(&win, &lines[i], &out, &n);
    glib::timeout_add_local_once(Duration::from_millis(wait.max(50)), move || next(win, lines, i + 1, out, n));
}

/// Walk the pages by PULSAR_INSTALLER_DRIVE's script, saving into
/// PULSAR_INSTALLER_DRIVE_OUT. False without one.
pub fn start(win: &Rc<Installer>) -> bool {
    let script = match std::env::var_os("PULSAR_INSTALLER_DRIVE") {
        Some(s) => s,
        None => return false,
    };
    let out = PathBuf::from(std::env::var_os("PULSAR_INSTALLER_DRIVE_OUT").unwrap_or_default());
    let lines: Vec<String> = std::fs::read_to_string(script)
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(String::from)
        .collect();
    let (win, lines, out, n) = (win.clone(), Rc::new(lines), Rc::new(out), Rc::new(RefCell::new(0)));
    glib::timeout_add_local_once(Duration::from_millis(300), move || next(win, lines, 0, out, n));
    true
}
