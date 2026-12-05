//! Built only with the "probe" feature, never shipped: drives the window
//! from a script for the side-by-side run with the original (its harness,
//! tests/side-by-side/menu-window.py, read the same script and wrote the
//! same dump; it ran scripts/pulsar-menu and went with it at the
//! switch-over), under a private headless compositor. PULSAR_MENU_PROBE names
//! the script; each line is one step: "wait MS", "type TEXT", "key NAME
//! [ctrl]", "dump FILE", "shot FILE", "quit". Files go in
//! PULSAR_MENU_PROBE_OUT.

use crate::window::Menu;
use adw::prelude::*;
use gtk::glib::translate::IntoGlib;
use gtk::{gdk, glib};
use serde_json::Value;
use std::rc::Rc;

pub fn attach(menu: &Rc<Menu>) {
    let Some(path) = std::env::var_os("PULSAR_MENU_PROBE") else { return };
    let steps: Vec<String> = std::fs::read_to_string(path).unwrap_or_default().lines().map(str::to_string).collect();
    let m = menu.clone();
    glib::timeout_add_local_once(std::time::Duration::from_millis(300), move || step(m, steps, 0));
}

fn out(name: &str) -> String {
    format!("{}/{name}", std::env::var("PULSAR_MENU_PROBE_OUT").unwrap_or_else(|_| ".".into()))
}

fn step(m: Rc<Menu>, steps: Vec<String>, i: usize) {
    let Some(line) = steps.get(i).cloned() else { return };
    let (cmd, arg) = line.split_once(' ').unwrap_or((line.as_str(), ""));
    let mut delay = 0u64;
    match cmd {
        "wait" => delay = arg.parse().unwrap_or(0),
        "type" => m.entry.set_text(arg),
        "key" => {
            let (name, ctrl) = match arg.strip_suffix(" ctrl") {
                Some(n) => (n, true),
                None => (arg, false),
            };
            let key = gdk::Key::from_name(name).unwrap_or(gdk::Key::VoidSymbol);
            let state = if ctrl { gdk::ModifierType::CONTROL_MASK } else { gdk::ModifierType::empty() };
            let _ = m.key(key, state);
        }
        "dump" => {
            let w = &m.win;
            let head = Value::Array(vec![
                s(&w.title().map(|t| t.to_string()).unwrap_or_default()),
                int(w.default_size().0 as i64),
                int(w.default_size().1 as i64),
                Value::Bool(w.is_resizable()),
                strs(w.css_classes().iter().map(|c| c.to_string()).collect()),
                Value::Bool(w.property::<bool>("visible")),
            ]);
            let mut lines = vec![head.to_string()];
            if let Some(content) = w.content() {
                dump(&content, w.upcast_ref(), 0, &mut lines);
            }
            let _ = std::fs::write(out(arg), lines.join("\n") + "\n");
        }
        "shot" => shot(&m, &out(arg)),
        "quit" => {
            if let Some(app) = m.win.application() {
                app.quit();
            }
            return;
        }
        _ => {}
    }
    glib::timeout_add_local_once(std::time::Duration::from_millis(delay), move || step(m, steps, i + 1));
}

fn s(v: &str) -> Value {
    Value::from(v)
}

fn int(v: i64) -> Value {
    Value::from(v)
}

fn strs(v: Vec<String>) -> Value {
    Value::Array(v.iter().map(|x| s(x)).collect())
}

fn opt(v: Option<String>) -> Value {
    v.map_or(Value::Null, |x| s(&x))
}

fn type_name(w: &gtk::Widget) -> String {
    let t = w.type_().name().to_string();
    if t.ends_with("Scrub") {
        "Scrub".into()
    } else {
        t
    }
}

/// One JSON list a widget: depth, type, classes, visible, mapped, opacity,
/// bounds, then what its kind has (label and ellipsizing, text and
/// placeholder, icon name, icon and size, selected).
fn dump(w: &gtk::Widget, root: &gtk::Widget, depth: usize, lines: &mut Vec<String>) {
    let bounds = match w.compute_bounds(root) {
        Some(r) => Value::Array(vec![int(r.x().round() as i64), int(r.y().round() as i64), int(r.width().round() as i64), int(r.height().round() as i64)]),
        None => Value::Null,
    };
    let mut v = vec![
        int(depth as i64),
        s(&type_name(w)),
        strs(w.css_classes().iter().map(|c| c.to_string()).collect()),
        Value::Bool(w.property::<bool>("visible")),
        Value::Bool(w.is_mapped()),
        s(&format!("{:.2}", w.opacity())),
        bounds,
    ];
    if let Some(l) = w.downcast_ref::<gtk::Label>() {
        v.push(s(&l.label()));
        v.push(int(l.ellipsize().into_glib() as i64));
    }
    if let Some(e) = w.downcast_ref::<gtk::Text>() {
        v.push(s(&e.text()));
        v.push(opt(e.placeholder_text().map(|p| p.to_string())));
    }
    if let Some(img) = w.downcast_ref::<gtk::Image>() {
        v.push(opt(img.icon_name().map(|n| n.to_string())));
        v.push(opt(img.gicon().and_then(|g| gtk::gio::prelude::IconExt::to_string(&g)).map(|x| x.to_string())));
        v.push(int(img.pixel_size() as i64));
    }
    if let Some(r) = w.downcast_ref::<gtk::ListBoxRow>() {
        v.push(Value::Bool(r.is_selected()));
    }
    lines.push(Value::Array(v).to_string());
    let mut c = w.first_child();
    while let Some(x) = c {
        dump(&x, root, depth + 1, lines);
        c = x.next_sibling();
    }
}

fn shot(m: &Menu, path: &str) {
    let w = &m.win;
    let p = gtk::WidgetPaintable::new(Some(w));
    let snap = gtk::Snapshot::new();
    p.snapshot(&snap, w.width() as f64, w.height() as f64);
    let Some(node) = snap.to_node() else { return };
    let Some(r) = w.native().and_then(|n| n.renderer()) else { return };
    let _ = r.render_texture(&node, None).save_to_png(path);
}
