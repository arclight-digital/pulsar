//! In the sidebar's footer: how much room is left where agents write,
//! amber when it's getting tight, red when suspend won't fit. Its popover
//! lists the big things in /var/tmp, ~/.cache and the sessions' scratch
//! folders (pulsar agent disk), each with Delete.

use pulsar_gui::json::J;
use super::widgets::clear_list;
use super::win::W;
use adw::prelude::*;
use gtk::glib;
use gtk4 as gtk;
use libadwaita as adw;
use crate::logic::markup_escape;
use pulsar_gui::json::{str_of, Value};
use pulsar_gui::{disk_level, home, human_bytes, pulsar, text, run, session_title, when};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

pub const REFRESH_S: u32 = 600;

pub struct DiskButton {
    pub win: W,
    pub me: RefCell<Weak<DiskButton>>,
    pub data: RefCell<Option<Value>>,
    pub compact: Cell<bool>,
    pub label: gtk::Label,
    pub bx: gtk::Box,
    pub list: gtk::ListBox,
    pub head: gtk::Label,
    pub why: gtk::Label,
    pub busy: gtk::Spinner,
    pub pop: gtk::Popover,
    pub widget: gtk::MenuButton,
    pub running: Cell<bool>,
}

impl DiskButton {
    pub fn new(win: W) -> Rc<DiskButton> {
        let label = gtk::Label::new(None);
        let icon = gtk::Image::from_icon_name("drive-harddisk-symbolic");
        let bx = gtk::Box::builder().spacing(6).build();
        bx.append(&icon);
        bx.append(&label);
        let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["boxed-list"]).build();
        let head = gtk::Label::builder().xalign(0.0).css_classes(["head"]).build();
        let why = gtk::Label::builder().xalign(0.0).wrap(true).max_width_chars(48).css_classes(["why", "dim-label"]).build();
        let busy = gtk::Spinner::builder().spinning(true).visible(false).halign(gtk::Align::Center).build();
        let pop_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .margin_top(10)
            .margin_bottom(10)
            .margin_start(10)
            .margin_end(10)
            .css_classes(["disk-pop"])
            .build();
        for w in [head.upcast_ref::<gtk::Widget>(), why.upcast_ref(), busy.upcast_ref()] {
            pop_box.append(w);
        }
        pop_box.append(
            &gtk::ScrolledWindow::builder()
                .child(&list)
                .propagate_natural_height(true)
                .max_content_height(420)
                .hscrollbar_policy(gtk::PolicyType::Never)
                .build(),
        );
        let pop = gtk::Popover::builder().child(&pop_box).build();
        let widget = gtk::MenuButton::builder()
            .child(&bx)
            .popover(&pop)
            .css_classes(["flat", "disk-button"])
            .margin_start(6)
            .margin_bottom(6)
            .margin_top(4)
            .build();
        let d = Rc::new(DiskButton {
            win,
            me: RefCell::new(Weak::new()),
            data: RefCell::new(None),
            compact: Cell::new(false),
            label,
            bx,
            list,
            head,
            why,
            busy,
            pop,
            widget,
            running: Cell::new(false),
        });
        *d.me.borrow_mut() = Rc::downgrade(&d);
        let me = Rc::downgrade(&d);
        d.pop.connect_show(move |_| {
            if let Some(me) = me.upgrade() {
                me.refresh()
            }
        });
        let me = Rc::downgrade(&d);
        glib::timeout_add_seconds_local(2, move || {
            if let Some(me) = me.upgrade() {
                me.refresh()
            }
            glib::ControlFlow::Break
        });
        let me = Rc::downgrade(&d);
        glib::timeout_add_seconds_local(REFRESH_S, move || {
            if let Some(me) = me.upgrade() {
                me.refresh()
            }
            glib::ControlFlow::Continue
        });
        d
    }

    pub fn set_compact(&self, on: bool) {
        self.compact.set(on);
        self.label.set_visible(!on);
        // narrowed: the icon alone, centered in the column
        let a = if on { gtk::Align::Center } else { gtk::Align::Fill };
        self.bx.set_halign(a);
        self.widget.set_halign(a);
        self.widget.set_margin_start(if on { 0 } else { 6 });
        self.widget.set_margin_bottom(if on { 0 } else { 6 });
    }

    pub fn refresh(&self) {
        if self.running.get() {
            return;
        }
        self.running.set(true);
        self.busy.set_visible(self.data.borrow().is_none());
        let me = self.me.borrow().clone();
        run(&[pulsar(), "agent".into(), "disk".into(), "--json".into()], move |ok, out| {
            if let Some(me) = me.upgrade() {
                me.got(ok, &out)
            }
        });
    }

    pub fn session_bytes(&self, name: &str) -> f64 {
        let d = self.data.borrow();
        for it in d.as_ref().and_then(|d| d.get("items")).and_then(Value::as_array).cloned().unwrap_or_default() {
            if it.get_str("kind") == Some("session") && it.get_str("session") == Some(name) {
                return it.get_t("bytes").and_then(Value::as_f64).unwrap_or(0.0);
            }
        }
        0.0
    }

    fn got(&self, ok: bool, out: &str) {
        self.running.set(false);
        self.busy.set_visible(false);
        let d = if ok { pulsar_gui::json::from_str::<Value>(out).ok() } else { None };
        let Some(d @ Value::Object(_)) = d else { return };
        *self.data.borrow_mut() = Some(d.clone());
        let free = d.get("free").and_then(Value::as_f64);
        let need = d.get("suspend_need").and_then(Value::as_f64);
        let level = disk_level(free, need);
        for c in ["low", "critical"] {
            self.widget.remove_css_class(c);
        }
        if level != "ok" {
            self.widget.add_css_class(level);
        }
        let free_text = free.map(|_| format!("{} free", human_bytes(d.get("free"))));
        self.label.set_label(free_text.as_deref().unwrap_or(""));
        self.widget.set_tooltip_text(free_text.as_deref());
        self.head.set_label(free_text.as_deref().unwrap_or(""));
        self.why.set_visible(false);
        clear_list(&self.list);
        let now = glib::real_time() / 1_000_000;
        let Some(win) = self.win.upgrade() else { return };
        for it in d.get_t("items").and_then(Value::as_array).cloned().unwrap_or_default() {
            if it.get_str("kind") == Some("session") && it.get_t("bytes").is_none() {
                continue;
            }
            let path = it.get("path").map(|p| str_of(Some(p))).unwrap_or_default();
            let title = match it.get_t("session") {
                Some(sess) => {
                    let sess = str_of(Some(sess));
                    let s = win.sessions.borrow().get(&sess).cloned().unwrap_or_else(|| pulsar_gui::dict! {"name" => sess.as_str()});
                    session_title(&s)
                }
                None => std::path::Path::new(&path).file_name().and_then(|n| n.to_str()).unwrap_or("").to_string(),
            };
            let where_ = match it.get_str("kind") {
                Some("session") => "session scratch",
                Some("tmp") => "/var/tmp",
                Some("cache") => "~/.cache",
                _ => "",
            };
            let sub: Vec<String> = [Some(human_bytes(it.get("bytes"))), Some(where_.to_string()), when(it.get("modified"), now)]
                .into_iter()
                .flatten()
                .filter(|x| !x.is_empty())
                .collect();
            // a session's title (the user's words) or a file's name: text, not markup
            let row = adw::ActionRow::builder().title(markup_escape(&title)).subtitle(sub.join(" · ")).build();
            row.set_tooltip_text(Some(&home(Some(&path))));
            let gone = gtk::Button::builder()
                .icon_name("user-trash-symbolic")
                .tooltip_text("Delete…")
                .valign(gtk::Align::Center)
                .css_classes(["flat"])
                .build();
            let me = self.me.borrow().clone();
            gone.connect_clicked(move |_| {
                if let Some(me) = me.upgrade() {
                    me.delete(&it)
                }
            });
            row.add_suffix(&gone);
            self.list.append(&row);
        }
        self.list.set_visible(self.list.first_child().is_some());
    }

    fn delete(&self, it: &Value) {
        let Some(win) = self.win.upgrade() else { return };
        let path = it.get("path").map(|p| str_of(Some(p))).unwrap_or_default();
        let d = adw::AlertDialog::builder()
            .heading(format!("Delete {}?", std::path::Path::new(&path).file_name().and_then(|n| n.to_str()).unwrap_or("")))
            .body(format!("{}, {}. This can't be undone.", home(Some(&path)), human_bytes(it.get("bytes"))))
            .build();
        d.add_response("cancel", "Cancel");
        d.add_response("delete", "Delete");
        d.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
        d.set_close_response("cancel");
        let me = self.me.borrow().clone();
        d.connect_response(None, move |_, r| {
            if r != "delete" {
                return;
            }
            let me2 = me.clone();
            run(&[pulsar(), "agent".into(), "disk".into(), "--delete".into(), path.clone()], move |ok, out| {
                let Some(me) = me2.upgrade() else { return };
                if let Some(win) = me.win.upgrade() {
                    if !ok {
                        win.alert("Could not delete it", text::last_chars((&out).trim(), 600));
                    } else {
                        let last = ((&out).trim()).lines().next_back().unwrap_or("").to_string();
                        win.toast(&last.replace(&text::home_dir(), "~").replacen("deleted", "Deleted", 1), None);
                    }
                }
                me.refresh();
            });
        });
        self.pop.popdown();
        d.present(Some(&win.window));
    }
}
