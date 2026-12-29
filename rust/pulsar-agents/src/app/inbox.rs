//! Every session's messages in one place, a small mail inbox: Waiting
//! (staged, grouped by the session each is for, with Paste into Agent
//! Prompt), All (by day), Trash (deleted, kept 30 days). Nothing reaches an
//! agent but by your hand: pasting puts the text in its prompt unsent.
//! Messages live on the machine their session runs on; another machine's
//! come through pulsar machine exec there.

use pulsar_gui::json::{D, J};
use super::widgets::{clear_box, SessionIcon};
use super::win::{Agents, W};
use adw::prelude::*;
use glib::translate::IntoGlib;
use gtk::{gio, glib, pango};
use gtk4 as gtk;
use libadwaita as adw;
use crate::logic::keys;
use crate::model::{self, job_parts, InboxModel, PAGE, VIEWS};
use pulsar_gui::json::Value;
use pulsar_gui::{pulsar, run, session_title};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

pub struct Inbox {
    pub win: W,
    pub me: RefCell<Weak<Inbox>>,
    pub m: RefCell<InboxModel>,
    /// Waiting's groups by session, for their menus
    pub groups: RefCell<Vec<(Option<String>, Vec<Value>)>>,
    pub view_buttons: Vec<(&'static str, gtk::ToggleButton)>,
    pub only_model: gtk::StringList,
    pub only_keys: RefCell<Vec<Option<String>>>,
    pub only_drop: gtk::DropDown,
    pub search: gtk::SearchEntry,
    pub summary: gtk::Label,
    pub sel_all: gtk::CheckButton,
    pub sel_label: gtk::Label,
    pub sel_read: gtk::Button,
    pub sel_unread: gtk::Button,
    pub sel_restore: gtk::Button,
    pub sel_delete: gtk::Button,
    pub selbar: gtk::Box,
    pub note: gtk::Label,
    pub content: gtk::Box,
    pub widget: gtk::Box,
    /// each message on screen: (id, its row, its tick, the message)
    pub row_of: RefCell<Vec<(String, gtk::ListBoxRow, gtk::CheckButton, Value)>>,
    pub focus_first: Cell<bool>,
    pub filling_only: Cell<bool>,
    pub barring: Cell<bool>,
}

impl Inbox {
    pub fn new(win: W) -> Rc<Inbox> {
        let seg = gtk::Box::builder().spacing(2).css_classes(["inbox-tabs"]).build();
        let mut view_buttons = Vec::new();
        let mut group: Option<gtk::ToggleButton> = None;
        for (key, title) in VIEWS {
            let b = gtk::ToggleButton::builder().label(title).css_classes(["inbox-tab"]).build();
            if let Some(g) = &group {
                b.set_group(Some(g));
            }
            group.get_or_insert(b.clone());
            seg.append(&b);
            view_buttons.push((key, b));
        }
        view_buttons[0].1.set_active(true);
        let only_model = gtk::StringList::new(&["Every session"]);
        let only_drop = gtk::DropDown::builder().model(&only_model).build();
        let search = gtk::SearchEntry::builder().placeholder_text("Search messages").width_chars(20).build();
        // the page's own heading: what waits, in a line
        let heading = gtk::Label::builder().label("Inbox").xalign(0.0).css_classes(["inbox-title"]).build();
        let summary = gtk::Label::builder().xalign(0.0).css_classes(["inbox-summary"]).ellipsize(pango::EllipsizeMode::End).build();
        let words = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(2).hexpand(true).build();
        words.append(&heading);
        words.append(&summary);
        search.set_valign(gtk::Align::Center);
        let head = gtk::Box::builder().spacing(12).build();
        head.append(&words);
        head.append(&search);
        let tabs = gtk::Box::builder().spacing(8).build();
        tabs.append(&seg);
        tabs.append(&gtk::Box::builder().hexpand(true).build());
        tabs.append(&only_drop);
        let top = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).build();
        top.append(&head);
        top.append(&tabs);
        top.append(&gtk::Box::builder().css_classes(["hairline"]).build());

        // what the ticked messages can have done to them, together
        let sel_all = gtk::CheckButton::builder().valign(gtk::Align::Center).tooltip_text("Select all shown").build();
        let sel_label = gtk::Label::builder().xalign(0.0).hexpand(true).build();
        let sel_read = gtk::Button::builder().label("Mark Read").css_classes(["flat"]).build();
        let sel_unread = gtk::Button::builder().label("Mark Unread").css_classes(["flat"]).build();
        let sel_restore = gtk::Button::builder().label("Restore").css_classes(["flat"]).build();
        let sel_delete = gtk::Button::builder().icon_name("user-trash-symbolic").css_classes(["flat"]).tooltip_text("Delete (Delete)").build();
        let selbar = gtk::Box::builder().spacing(8).css_classes(["inbox-selbar"]).visible(false).build();
        for w in [sel_all.upcast_ref::<gtk::Widget>(), sel_label.upcast_ref(), sel_read.upcast_ref(), sel_unread.upcast_ref(), sel_restore.upcast_ref(), sel_delete.upcast_ref()] {
            selbar.append(w);
        }
        let note = gtk::Label::builder().xalign(0.0).wrap(true).css_classes(["dim-label"]).build();
        let content = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).build();
        let col = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).margin_top(22).margin_bottom(16).build();
        col.append(&top);
        col.append(&selbar);
        col.append(&note);
        col.append(&content);
        let scroll = gtk::ScrolledWindow::builder()
            .child(&adw::Clamp::builder().child(&col).maximum_size(900).margin_start(24).margin_end(24).build())
            .vexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .build();
        let hint = gtk::Label::builder()
            .label("j k  move   ·   x  select   ·   Enter  open   ·   p  paste   ·   u  read/unread   ·   Del  delete   ·   /  search")
            .css_classes(["caption", "dim-label"])
            .margin_top(4)
            .margin_bottom(8)
            .build();
        let widget = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
        widget.append(&scroll);
        widget.append(&hint);
        let ib = Rc::new(Inbox {
            win,
            me: RefCell::new(Weak::new()),
            m: RefCell::new(InboxModel::default()),
            groups: RefCell::new(vec![]),
            view_buttons,
            only_model,
            only_keys: RefCell::new(vec![None]),
            only_drop,
            search,
            summary,
            sel_all,
            sel_label,
            sel_read,
            sel_unread,
            sel_restore,
            sel_delete,
            selbar,
            note,
            content,
            widget,
            row_of: RefCell::new(vec![]),
            focus_first: Cell::new(false),
            filling_only: Cell::new(false),
            barring: Cell::new(false),
        });
        *ib.me.borrow_mut() = Rc::downgrade(&ib);
        for (key, b) in &ib.view_buttons {
            let (w, key) = (Rc::downgrade(&ib), *key);
            b.connect_toggled(move |btn| {
                if btn.is_active() {
                    if let Some(ib) = w.upgrade() {
                        ib.set_view(key)
                    }
                }
            });
        }
        let w = Rc::downgrade(&ib);
        ib.only_drop.connect_selected_notify(move |_| {
            if let Some(ib) = w.upgrade() {
                ib.only_picked()
            }
        });
        let w = Rc::downgrade(&ib);
        ib.search.connect_search_changed(move |e| {
            if let Some(ib) = w.upgrade() {
                ib.searched(&e.text())
            }
        });
        let w = Rc::downgrade(&ib);
        ib.sel_all.connect_toggled(move |b| {
            if let Some(ib) = w.upgrade() {
                ib.tick_all(b.is_active())
            }
        });
        for (btn, op) in [(&ib.sel_read, "--set-read"), (&ib.sel_unread, "--set-unread"), (&ib.sel_restore, "--restore"), (&ib.sel_delete, "--delete")] {
            let w = Rc::downgrade(&ib);
            btn.connect_clicked(move |_| {
                if let Some(ib) = w.upgrade() {
                    let rows = ib.ticked();
                    ib.change(op, &rows)
                }
            });
        }
        let keys = gtk::EventControllerKey::new();
        let w = Rc::downgrade(&ib);
        keys.connect_key_pressed(move |_, keyval, _code, state| {
            let handled = w.upgrade().is_some_and(|ib| ib.key(keyval.into_glib(), state.bits()));
            if handled {
                glib::Propagation::Stop
            } else {
                glib::Propagation::Proceed
            }
        });
        ib.widget.add_controller(keys);
        let acts = gio::SimpleActionGroup::new();
        let a = gio::SimpleAction::new("read-group", Some(glib::VariantTy::STRING));
        let w = Rc::downgrade(&ib);
        a.connect_activate(move |_, p| {
            let Some(ib) = w.upgrade() else { return };
            let key = p.and_then(|p| p.str().map(String::from));
            let group = ib.groups.borrow().iter().find(|(k, _)| k.as_deref() == key.as_deref()).map(|g| g.1.clone()).unwrap_or_default();
            let ids = ib.m.borrow().group_ids(&group);
            let rows: Vec<Value> = group.into_iter().filter(|r| ids.contains(&r.get_str("id").unwrap_or_default().to_string())).collect();
            ib.change("--set-read", &rows);
        });
        acts.add_action(&a);
        ib.widget.insert_action_group("inbox", Some(&acts));
        ib
    }

    fn me(&self) -> Weak<Inbox> {
        self.me.borrow().clone()
    }

    fn button(&self, view: &str) -> &gtk::ToggleButton {
        &self.view_buttons.iter().find(|(k, _)| *k == view).unwrap().1
    }

    // ---- the messages ----
    /// This machine's messages, and each answering machine's.
    pub fn reload(&self) {
        let Some(win) = self.win.upgrade() else { return };
        let mut machines: Vec<String> = win
            .sessions
            .borrow()
            .iter()
            .filter(|(_, s)| s.get_str_t("machine").is_some() && s.get_str_t("offline").is_none())
            .map(|(_, s)| s.get_str("machine").unwrap_or_default().to_string())
            .collect();
        machines.sort();
        machines.dedup();
        let gen = self.m.borrow_mut().begin(&machines);
        let me = self.me();
        run(&[pulsar(), "--json".into(), "agent".into(), "inbox".into(), "--everyone".into()], move |ok, out| {
            if let Some(ib) = me.upgrade() {
                ib.got(ok, &out, None, gen)
            }
        });
        for m in machines {
            let me = self.me();
            let argv = vec![
                pulsar(),
                "--json".into(),
                "machine".into(),
                "--no-connect".into(),
                "exec".into(),
                m.clone(),
                "--".into(),
                "agent".into(),
                "inbox".into(),
                "--everyone".into(),
            ];
            run(&argv, move |ok, out| {
                if let Some(ib) = me.upgrade() {
                    ib.got(ok, &out, Some(&m), gen)
                }
            });
        }
    }

    pub fn got(&self, ok: bool, out: &str, machine: Option<&str>, gen: u64) {
        if self.m.borrow_mut().got(ok, out, machine, gen) {
            self.fill();
        }
    }

    fn title_of(&self, key: Option<&str>) -> String {
        let win = self.win.upgrade();
        match win {
            Some(w) => InboxModel::title_of(&w.sessions.borrow(), key),
            None => key.unwrap_or("outside a session").to_string(),
        }
    }

    fn known(&self, key: Option<&str>) -> bool {
        key.is_some_and(|k| self.win.upgrade().is_some_and(|w| w.sessions.borrow().contains(k)))
    }

    // ---- views ----
    pub fn show(&self, only: Option<String>, view: Option<&str>) {
        // its keys work at once: the first message has the focus, not search
        self.focus_first.set(true);
        self.m.borrow_mut().only = only;
        if let Some(v) = view {
            self.button(v).set_active(true);
        }
        self.reload();
    }

    pub fn set_view(&self, view: &'static str) {
        let changed = {
            let mut m = self.m.borrow_mut();
            if m.view != view {
                m.view = view;
                m.ticked.clear();
                m.opened = None;
                m.earlier = PAGE;
                true
            } else {
                false
            }
        };
        if changed {
            self.fill();
        }
    }

    fn only_picked(&self) {
        // the choices being refilled move the selection: not yours
        if self.filling_only.get() {
            return;
        }
        let i = self.only_drop.selected() as usize;
        let key = self.only_keys.borrow().get(i).cloned().flatten();
        if key != self.m.borrow().only {
            self.m.borrow_mut().only = key;
            self.fill();
        }
    }

    pub fn searched(&self, text: &str) {
        self.m.borrow_mut().query = text.trim().to_string();
        self.fill();
    }

    pub fn fill(&self) {
        let Some(win) = self.win.upgrade() else { return };
        let sessions = win.sessions.borrow().clone();
        // the session filter's choices: the sessions in the messages
        let keys = self.m.borrow().only_keys(&sessions);
        self.filling_only.set(true);
        let mut want_keys: Vec<Option<String>> = vec![None];
        want_keys.extend(keys.iter().cloned().map(Some));
        if want_keys != *self.only_keys.borrow() {
            *self.only_keys.borrow_mut() = want_keys.clone();
            let mut labels = vec!["Every session".to_string()];
            labels.extend(keys.iter().map(|k| InboxModel::title_of(&sessions, Some(k))));
            let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
            self.only_model.splice(0, self.only_model.n_items(), &refs);
        }
        let only = self.m.borrow().only.clone();
        let want = want_keys.iter().position(|k| *k == only).unwrap_or(0) as u32;
        if self.only_drop.selected() != want {
            self.only_drop.set_selected(want);
        }
        self.filling_only.set(false);
        let (w, t, summary, n_wait) = self.m.borrow().counts();
        self.button("waiting").set_label(&w);
        self.button("trash").set_label(&t);
        self.summary.set_label(&summary);
        clear_box(&self.content);
        self.row_of.borrow_mut().clear();
        let rows = self.m.borrow().shown(&sessions);
        let view = self.m.borrow().view;
        match view {
            "waiting" => self.fill_waiting(&rows),
            "all" => self.fill_all(&rows),
            _ => self.fill_trash(&rows),
        }
        // a tick holds only while its message is on screen: none hidden by a
        // filter, a search or another view is acted on
        let on: Vec<String> = self.row_of.borrow().iter().map(|r| r.0.clone()).collect();
        self.m.borrow_mut().ticked.retain(|i| on.contains(i));
        self.bar();
        win.inbox_counts(n_wait as i64);
        if self.focus_first.get() && !on.is_empty() {
            self.focus_first.set(false);
            let first = self.row_of.borrow()[0].1.clone();
            glib::idle_add_local_once(move || {
                first.grab_focus();
            });
        }
    }

    /// The session's state, as the sidebar says it, in a few words.
    fn state_chip(&self, key: Option<&str>) -> Option<gtk::Label> {
        let win = self.win.upgrade()?;
        let s = key.and_then(|k| win.sessions.borrow().get(k).cloned()).unwrap_or(Value::Object(Default::default()));
        let st = s.get_str("state");
        if st == Some("waiting") {
            let word = if s.get_str("waiting_for") == Some("Notification") { "Needs you" } else { "Your turn" };
            return Some(gtk::Label::builder().label(word).css_classes(["inbox-chip", "turn"]).valign(gtk::Align::Center).build());
        }
        let word = match st {
            Some("running") => "Working",
            Some("ended") => "Stopped",
            Some("offline") => "Not answering",
            _ => return None,
        };
        Some(gtk::Label::builder().label(word).css_classes(["inbox-chip"]).valign(gtk::Align::Center).build())
    }

    fn fill_waiting(&self, rows: &[Value]) {
        let groups = InboxModel::waiting_groups(rows);
        if groups.is_empty() {
            self.note.set_label("Nothing waiting. A message from another session, or a job's end, waits here until you paste it into an agent's prompt or tell the agent to read its inbox. With Automatic delivery, it goes in once the agent is at its prompt.");
            self.note.set_visible(true);
            return;
        }
        self.note.set_visible(false);
        let Some(win) = self.win.upgrade() else { return };
        for (key, rs) in &groups {
            let k = key.as_deref();
            let head = gtk::Box::builder().spacing(10).css_classes(["inbox-head"]).build();
            if let Some(s) = k.and_then(|k| win.sessions.borrow().get(k).cloned()) {
                let icon = SessionIcon::new(s.get_str_t("icon").unwrap_or(k.unwrap()), 28);
                icon.area.set_valign(gtk::Align::Center);
                head.append(&icon.area);
            }
            head.append(&self.name_button(&self.title_of(k), k, &["inbox-session"]));
            if let Some(chip) = self.state_chip(k) {
                head.append(&chip);
            }
            head.append(&gtk::Box::builder().hexpand(true).build());
            let copy = gtk::Button::builder().label("Copy").css_classes(["flat"]).valign(gtk::Align::Center).build();
            let (me, kk, g) = (self.me(), key.clone(), rs.clone());
            copy.connect_clicked(move |_| {
                if let (Some(ib), Some(win)) = (me.upgrade(), me.upgrade().and_then(|i| i.win.upgrade())) {
                    let ids = ib.m.borrow().group_ids(&g);
                    win.copy_messages(&kk.clone().unwrap_or_else(|| "None".into()), &ids);
                }
            });
            let paste = gtk::Button::builder()
                .label("Paste into Agent Prompt")
                .css_classes(["suggested-action", "pill"])
                .valign(gtk::Align::Center)
                .tooltip_text("Pastes selected messages (or all of them) into this session's prompt, labeled with each sender. Press Enter there to send them.")
                .build();
            let (me, kk, g) = (self.me(), key.clone(), rs.clone());
            paste.connect_clicked(move |_| {
                if let (Some(ib), Some(win)) = (me.upgrade(), me.upgrade().and_then(|i| i.win.upgrade())) {
                    let ids = ib.m.borrow().group_ids(&g);
                    win.paste_messages(&kk.clone().unwrap_or_else(|| "None".into()), ids, None);
                }
            });
            let menu = gio::Menu::new();
            let kname = key.clone().unwrap_or_else(|| "None".into());
            menu.append(Some("Mark Read"), Some(&format!("inbox.read-group::{kname}")));
            if self.known(k) {
                menu.append(Some("Open Session"), Some(&format!("win.goto::{kname}")));
            }
            let more = gtk::MenuButton::builder()
                .icon_name("view-more-symbolic")
                .menu_model(&menu)
                .css_classes(["flat", "circular"])
                .valign(gtk::Align::Center)
                .tooltip_text("More")
                .build();
            for w in [copy.upcast_ref::<gtk::Widget>(), paste.upcast_ref(), more.upcast_ref()] {
                head.append(w);
            }
            self.content.append(&head);
            self.content.append(&self.list(rs, false, false));
        }
        *self.groups.borrow_mut() = groups;
    }

    fn fill_all(&self, rows: &[Value]) {
        let q = self.m.borrow().query.clone();
        self.note.set_visible(rows.is_empty());
        self.note.set_label(if q.is_empty() { "No messages yet." } else { "No messages match." });
        let day0 = model::local_midnight(Agents::now());
        let earlier = self.m.borrow().earlier;
        for (title, rs) in InboxModel::bands(rows, day0) {
            if rs.is_empty() {
                continue;
            }
            self.content.append(&gtk::Label::builder().label(title).xalign(0.0).css_classes(["inbox-band"]).build());
            let more = title == "Earlier" && rs.len() > earlier;
            let shown: Vec<Value> = if title == "Earlier" { rs.iter().take(earlier).cloned().collect() } else { rs.clone() };
            self.content.append(&self.list(&shown, true, false));
            if more {
                let b = gtk::Button::builder()
                    .label(format!("Show {} More", PAGE.min(rs.len() - earlier)))
                    .halign(gtk::Align::Center)
                    .css_classes(["pill"])
                    .build();
                let me = self.me();
                b.connect_clicked(move |_| {
                    if let Some(ib) = me.upgrade() {
                        ib.m.borrow_mut().earlier += PAGE;
                        ib.fill();
                    }
                });
                self.content.append(&b);
            }
        }
    }

    fn fill_trash(&self, rows: &[Value]) {
        let bar = gtk::Box::builder().spacing(8).css_classes(["inbox-selbar"]).build();
        bar.append(
            &gtk::Label::builder()
                .label("Deleted messages are kept for 30 days, then removed for good.")
                .xalign(0.0)
                .hexpand(true)
                .wrap(true)
                .build(),
        );
        let empty = gtk::Button::builder().label("Empty Trash").css_classes(["destructive-action"]).sensitive(!rows.is_empty()).build();
        let gone: Vec<Value> = self.m.borrow().rows.iter().filter(|r| r.get("deleted").and_then(Value::as_f64).is_some_and(|at| at > 0.0)).cloned().collect();
        let me = self.me();
        empty.connect_clicked(move |_| {
            let Some(win) = me.upgrade().and_then(|i| i.win.upgrade()) else { return };
            let mut machines: Vec<Option<String>> = gone.iter().map(|r| r.get("machine").and_then(Value::as_str).map(String::from)).collect();
            machines.sort_by(|a, b| a.as_deref().unwrap_or("").cmp(b.as_deref().unwrap_or("")));
            machines.dedup();
            win.empty_trash(machines, gone.len());
        });
        bar.append(&empty);
        self.content.append(&bar);
        self.note.set_visible(rows.is_empty());
        self.note.set_label("Trash is empty.");
        if !rows.is_empty() {
            self.content.append(&self.list(rows, true, true));
        }
    }

    // ---- one message ----
    /// A session's name that opens it (one this app knows).
    fn name_button(&self, text: &str, key: Option<&str>, classes: &[&str]) -> gtk::Widget {
        if !self.known(key) {
            return gtk::Label::builder().label(text).xalign(0.0).css_classes(classes.to_vec()).ellipsize(pango::EllipsizeMode::End).build().upcast();
        }
        let mut c = vec!["flat", "name-link"];
        c.extend_from_slice(classes);
        let b = gtk::Button::builder()
            .child(&gtk::Label::builder().label(text).xalign(0.0).ellipsize(pango::EllipsizeMode::End).build())
            .css_classes(c)
            .tooltip_text("Open this session")
            .build();
        let (w, k) = (self.win.clone(), key.unwrap().to_string());
        b.connect_clicked(move |_| {
            if let Some(win) = w.upgrade() {
                win.show_session(&k, false)
            }
        });
        b.upcast()
    }

    fn list(&self, rows: &[Value], show_to: bool, trash: bool) -> gtk::ListBox {
        let lst = gtk::ListBox::builder().css_classes(["inbox-timeline"]).selection_mode(gtk::SelectionMode::None).build();
        let me = self.me();
        lst.connect_row_activated(move |_, row| {
            let Some(ib) = me.upgrade() else { return };
            let id = ib.row_of.borrow().iter().find(|r| &r.1 == row).map(|r| r.0.clone());
            if let Some(id) = id {
                ib.open(&id)
            }
        });
        for r in rows {
            lst.append(&self.row(r, show_to, trash));
        }
        lst
    }

    pub fn row(&self, r: &Value, show_to: bool, trash: bool) -> gtk::ListBoxRow {
        let id = r.get_str("id").unwrap_or_default().to_string();
        let unread = r.get("read").and_then(Value::as_bool) != Some(true) && !trash;
        let mut classes = vec!["inbox-msg"];
        if unread {
            classes.push("unread");
        }
        let row = gtk::ListBoxRow::builder().css_classes(classes).build();
        let line = gtk::Box::builder().spacing(16).margin_top(12).margin_bottom(12).margin_end(4).build();
        // the time down the left, a dot where it waits for you
        let (t1, t2) = model::when_pair(if trash { r.get("deleted") } else { r.get("at") }, Agents::now());
        let tcol = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["inbox-time"]).build();
        tcol.set_size_request(76, -1);
        tcol.append(&gtk::Label::builder().label(&t1).xalign(1.0).css_classes(["inbox-time-top"]).ellipsize(pango::EllipsizeMode::End).build());
        if !t2.is_empty() {
            tcol.append(&gtk::Label::builder().label(&t2).xalign(1.0).css_classes(["dim-label", "caption"]).build());
        }
        line.append(&tcol);
        let mut nc = vec!["inbox-node"];
        if unread {
            nc.push("waiting");
        }
        let node = gtk::Box::builder().css_classes(nc).valign(gtk::Align::Start).margin_top(6).build();
        if unread {
            node.set_tooltip_text(Some("Waiting for you"));
        }
        line.append(&node);
        let words = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(6).hexpand(true).build();
        let top = gtk::Box::builder().spacing(6).build();
        let sessions = self.win.upgrade().map(|w| w.sessions.borrow().clone()).unwrap_or_default();
        top.append(&self.name_button(&InboxModel::from_title(&sessions, r), r.get("from_key").and_then(Value::as_str), &["sender"]));
        if show_to {
            top.append(&gtk::Label::builder().label("→").css_classes(["dim-label"]).build());
            top.append(&self.name_button(&self.title_of(r.get("key").and_then(Value::as_str)), r.get("key").and_then(Value::as_str), &[]));
        }
        if trash {
            top.append(&gtk::Label::builder().label("deleted").css_classes(["dim-label", "caption"]).build());
        }
        top.append(&gtk::Box::builder().hexpand(true).build());
        let tick = gtk::CheckButton::builder().active(self.m.borrow().ticked.contains(&id)).valign(gtk::Align::Center).build();
        let (me, i) = (self.me(), id.clone());
        tick.connect_toggled(move |b| {
            if let Some(ib) = me.upgrade() {
                ib.tick(&i, b.is_active())
            }
        });
        if trash {
            let rb = gtk::Button::builder().label("Restore").css_classes(["flat"]).valign(gtk::Align::Center).build();
            let (me, rr) = (self.me(), r.clone());
            rb.connect_clicked(move |_| {
                if let Some(ib) = me.upgrade() {
                    ib.change("--restore", &[rr.clone()])
                }
            });
            top.append(&rb);
        }
        top.append(&tick);
        words.append(&top);
        if let Some(re) = r.get_str_t("re") {
            let q = self.m.borrow().rows.iter().find(|x| x.get_str("id") == Some(re) && x.get("machine") == r.get("machine")).cloned();
            let label = match q {
                Some(q) => {
                    let text = q.get_str("text").unwrap_or_default().to_string();
                    let first = text.split('\n').next().unwrap_or("");
                    format!("answering \u{201c}{}\u{201d}", pulsar_gui::text::first_chars(first, 160))
                }
                None => "answering an earlier message".into(),
            };
            words.append(&gtk::Label::builder().label(label).xalign(0.0).wrap(true).css_classes(["inbox-re"]).build());
        }
        let opened = self.m.borrow().opened.as_deref() == Some(&id);
        // a job's notice: its last lines as the terminal printed them, and
        // where the rest of its log is
        let (out, more) = if r.get_str_t("job").is_some() {
            let (_, o, m) = job_parts(r);
            (Some(o), m)
        } else {
            (None, String::new())
        };
        let body = gtk::Label::builder()
            .label(out.clone().unwrap_or_else(|| r.get_str("text").unwrap_or_default().to_string()))
            .xalign(0.0)
            .wrap(true)
            .selectable(opened)
            .wrap_mode(pango::WrapMode::WordChar)
            .css_classes(if out.is_some() { ["inbox-term"] } else { ["inbox-body"] })
            .build();
        if !opened {
            body.set_lines(4);
            body.set_ellipsize(pango::EllipsizeMode::End);
        }
        if out.is_some() {
            words.append(&gtk::Label::builder().label("Its last lines:").xalign(0.0).css_classes(["inbox-re"]).build());
        }
        words.append(&body);
        if !more.is_empty() {
            words.append(&gtk::Label::builder().label(format!("{more} shows all of it")).xalign(0.0).selectable(true).css_classes(["inbox-re"]).build());
        }
        if opened {
            row.add_css_class("opened");
            words.append(&self.opened(r, trash));
        }
        line.append(&words);
        row.set_child(Some(&line));
        self.row_of.borrow_mut().push((id, row.clone(), tick, r.clone()));
        row
    }

    fn opened(&self, r: &Value, trash: bool) -> gtk::Box {
        let acts = gtk::Box::builder().spacing(8).margin_top(4).build();
        let key = r.get_str("key").unwrap_or_default().to_string();
        let id = r.get_str("id").unwrap_or_default().to_string();
        if !trash {
            let paste = gtk::Button::builder().label("Paste into Agent Prompt").css_classes(["suggested-action", "pill"]).build();
            let (w, k, i) = (self.win.clone(), key.clone(), id.clone());
            paste.connect_clicked(move |_| {
                if let Some(win) = w.upgrade() {
                    win.paste_messages(&k, vec![i.clone()], None)
                }
            });
            let copy = gtk::Button::builder().label("Copy").css_classes(["pill"]).build();
            let (w, k, i) = (self.win.clone(), key.clone(), id.clone());
            copy.connect_clicked(move |_| {
                if let Some(win) = w.upgrade() {
                    win.copy_messages(&k, &[i.clone()])
                }
            });
            acts.append(&paste);
            acts.append(&copy);
            acts.append(&self.forward(r));
        }
        acts.append(&gtk::Box::builder().hexpand(true).build());
        if trash {
            let rb = gtk::Button::builder().label("Restore").css_classes(["pill"]).build();
            let (me, rr) = (self.me(), r.clone());
            rb.connect_clicked(move |_| {
                if let Some(ib) = me.upgrade() {
                    ib.change("--restore", &[rr.clone()])
                }
            });
            acts.append(&rb);
        } else {
            let read = r.get("read").and_then(Value::as_bool) == Some(true);
            let ur = gtk::Button::builder()
                .icon_name(if read { "mail-unread-symbolic" } else { "mail-read-symbolic" })
                .css_classes(["flat", "circular"])
                .tooltip_text(if read { "Mark Unread (u)" } else { "Mark Read (u)" })
                .build();
            let (me, rr) = (self.me(), r.clone());
            ur.connect_clicked(move |_| {
                if let Some(ib) = me.upgrade() {
                    ib.change(if read { "--set-unread" } else { "--set-read" }, &[rr.clone()])
                }
            });
            let dl = gtk::Button::builder().icon_name("user-trash-symbolic").css_classes(["flat", "circular"]).tooltip_text("Delete (Delete)").build();
            let (me, rr) = (self.me(), r.clone());
            dl.connect_clicked(move |_| {
                if let Some(ib) = me.upgrade() {
                    ib.change("--delete", &[rr.clone()])
                }
            });
            acts.append(&ur);
            acts.append(&dl);
        }
        acts
    }

    /// Into another running session's prompt instead (on the same machine).
    pub fn forward(&self, r: &Value) -> gtk::MenuButton {
        let lst = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["navigation-sidebar"]).build();
        let pop = gtk::Popover::builder().child(&lst).build();
        let sessions = self.win.upgrade().map(|w| w.sessions.borrow().clone()).unwrap_or_default();
        let mut ss: Vec<(&str, &Value)> = sessions.iter().map(|(k, v)| (k.as_str(), v)).collect();
        ss.sort_by_key(|(_, s)| session_title(s).to_lowercase());
        let mut targets: Vec<(gtk::ListBoxRow, String)> = Vec::new();
        for (key, s) in ss {
            if Some(key) == r.get_str("key") || s.get("archived").is_some_and(Value::is_number) || s.get_str("state") == Some("ended") || s.get_str_t("offline").is_some() {
                continue;
            }
            let sm = s.get_str_t("machine").map(Value::from).unwrap_or(Value::Null);
            if &sm != r.get("machine").unwrap_or(&Value::Null) {
                continue;
            }
            let row = gtk::ListBoxRow::builder()
                .child(&gtk::Label::builder().label(session_title(s)).xalign(0.0).margin_start(6).margin_end(6).build())
                .build();
            lst.append(&row);
            targets.push((row, key.to_string()));
        }
        let (w, p, k, i) = (self.win.clone(), pop.clone(), r.get_str("key").unwrap_or_default().to_string(), r.get_str("id").unwrap_or_default().to_string());
        lst.connect_row_activated(move |_, row| {
            p.popdown();
            if let (Some(win), Some((_, into))) = (w.upgrade(), targets.iter().find(|(x, _)| x == row)) {
                win.paste_messages(&k, vec![i.clone()], Some(into.clone()));
            }
        });
        let any_to = lst.first_child().is_some();
        gtk::MenuButton::builder()
            .label("Forward…")
            .popover(&pop)
            .css_classes(["pill"])
            .sensitive(any_to)
            .tooltip_text(if any_to { "Paste it into another session's prompt" } else { "No other session is running on its machine" })
            .build()
    }

    // ---- ticks and actions ----
    pub fn tick(&self, id: &str, on: bool) {
        if on {
            self.m.borrow_mut().ticked.insert(id.to_string());
        } else {
            self.m.borrow_mut().ticked.remove(id);
        }
        self.bar();
    }

    pub fn tick_all(&self, on: bool) {
        if self.barring.get() {
            return;
        }
        let rows = self.row_of.borrow().clone();
        {
            let mut m = self.m.borrow_mut();
            m.ticked = if on { rows.iter().map(|r| r.0.clone()).collect() } else { Default::default() };
        }
        for (i, _, tick, _) in &rows {
            let t = self.m.borrow().ticked.contains(i);
            tick.set_active(t);
        }
        self.bar();
    }

    pub fn ticked(&self) -> Vec<Value> {
        let on: Vec<String> = self.row_of.borrow().iter().map(|r| r.0.clone()).collect();
        self.m.borrow().ticked_rows(&on)
    }

    fn bar(&self) {
        let n = self.m.borrow().ticked.len();
        self.selbar.set_visible(n > 0);
        self.sel_label.set_label(&format!("{n} selected"));
        self.barring.set(true);
        self.sel_all.set_active(n > 0 && n >= self.row_of.borrow().len());
        self.barring.set(false);
        let trash = self.m.borrow().view == "trash";
        self.sel_read.set_visible(!trash);
        self.sel_unread.set_visible(!trash);
        self.sel_restore.set_visible(trash);
        self.sel_delete.set_visible(!trash);
    }

    pub fn change(&self, op: &str, rows: &[Value]) {
        let by = InboxModel::by_machine(rows);
        if op == "--delete" {
            let mut m = self.m.borrow_mut();
            for r in rows {
                m.ticked.remove(r.get_str("id").unwrap_or_default());
            }
        }
        if let Some(win) = self.win.upgrade() {
            win.inbox_change(op, by);
        }
    }

    fn open(&self, id: &str) {
        {
            let mut m = self.m.borrow_mut();
            m.opened = if m.opened.as_deref() == Some(id) { None } else { Some(id.to_string()) };
        }
        self.fill();
        let row = self.row_of.borrow().iter().find(|r| r.0 == id).map(|r| r.1.clone());
        if let Some(row) = row {
            row.grab_focus();
        }
    }

    // ---- keys ----
    pub fn focused(&self) -> Option<(String, gtk::ListBoxRow, gtk::CheckButton, Value)> {
        let win = self.win.upgrade()?;
        let mut w = gtk::prelude::GtkWindowExt::focus(&win.window);
        while let Some(x) = w.clone() {
            if let Some(r) = x.downcast_ref::<gtk::ListBoxRow>() {
                return self.row_of.borrow().iter().find(|e| &e.1 == r).cloned();
            }
            w = x.parent();
        }
        None
    }

    pub fn key(&self, keyval: u32, state: u32) -> bool {
        let Some(win) = self.win.upgrade() else { return false };
        let focus = gtk::prelude::GtkWindowExt::focus(&win.window);
        if focus.as_ref().is_some_and(|f| f.is::<gtk::Text>() || f.is::<gtk::Entry>())
            || state & (keys::CONTROL | keys::ALT) != 0
        {
            return false;
        }
        if keyval == keys::SLASH {
            self.search.grab_focus();
            return true;
        }
        let rows: Vec<gtk::ListBoxRow> = self.row_of.borrow().iter().map(|r| r.1.clone()).collect();
        if rows.is_empty() {
            return false;
        }
        let row = self.focused();
        if keyval == keys::J || keyval == keys::K {
            let i = row.as_ref().and_then(|r| rows.iter().position(|x| *x == r.1)).map(|i| i as i64).unwrap_or(-1);
            let i = if keyval == keys::J { (rows.len() as i64 - 1).min(i + 1) } else { 0.max(i - 1) };
            rows[i as usize].grab_focus();
            return true;
        }
        let Some((id, _row, tick, r)) = row else { return false };
        let view = self.m.borrow().view;
        if keyval == keys::X {
            tick.set_active(!tick.is_active());
        } else if keyval == keys::P && view != "trash" {
            win.paste_messages(r.get_str("key").unwrap_or_default(), vec![id], None);
        } else if keyval == keys::U && view != "trash" {
            self.change(if r.get("read").and_then(Value::as_bool) == Some(true) { "--set-unread" } else { "--set-read" }, &[r]);
        } else if (keyval == keys::DELETE || keyval == keys::KP_DELETE) && view != "trash" {
            self.change("--delete", &[r]);
        } else {
            return false;
        }
        true
    }


    pub fn unread_ids(&self, ids: &[String]) -> Vec<String> {
        self.m.borrow().rows.iter().filter(|r| ids.contains(&r.get_str("id").unwrap_or_default().to_string()) && r.get("read").and_then(Value::as_bool) != Some(true)).map(|r| r.get_str("id").unwrap_or_default().to_string()).collect()
    }
}

