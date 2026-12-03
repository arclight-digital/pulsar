//! Beside the terminal: Changes, file by file (`agent diff`), since the
//! session started or since the last commit; and History, its snapshots
//! (`agent undo --list --json`). Read when shown, on Refresh, and when the
//! agent stops to wait for you; never on a timer (a diff reads the tree).
//!
//! NOT PORTED: the diff itself. The original shows a file's diff in a
//! GtkSource.View (the diff language's colors, the Text Editor's style
//! scheme from dconf) with comments on its lines (the footer's line
//! number, a right-click or Enter on a changed line, the comment box).
//! The toolchain has no sourceview5 crate, and a plain TextView would show
//! it differently, so that pane is left empty here and the comment parts
//! aren't built. The diff is still asked for, as the original asks, and
//! kept (diff_text) for when the view comes.

use super::widgets::clear_list;
use super::win::W;
use adw::prelude::*;
use gtk::{glib, pango};
use gtk4 as gtk;
use libadwaita as adw;
use crate::logic::{files_summary, markup_escape, snapshot_title, DIFF_MAX_LINES, SCOPES};
use pulsar_gui::json::{str_of, Value};
use pulsar_gui::{parse, py, run};
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

pub struct Rail {
    pub win: W,
    pub me: RefCell<Weak<Rail>>,
    pub s: RefCell<Option<Value>>,
    pub visible: Cell<bool>,
    pub files: RefCell<Vec<Value>>,
    pub path: RefCell<Option<String>>,
    pub diff_text: RefCell<String>,
    pub stack: adw::ViewStack,
    pub scope: gtk::DropDown,
    pub summary: gtk::Label,
    pub file_list: gtk::ListBox,
    pub file_rows: RefCell<Vec<(gtk::ListBoxRow, Option<String>)>>,
    pub revert: gtk::Button,
    pub target: gtk::Label,
    pub snaps: gtk::ListBox,
    pub snap_note: gtk::Label,
    pub widget: gtk::Box,
    pub list_gen: Cell<u64>,
    pub diff_gen: Cell<u64>,
}

impl Rail {
    pub fn new(win: W) -> Rc<Rail> {
        let stack = adw::ViewStack::new();
        // changes
        let names: Vec<&str> = SCOPES.iter().map(|s| s.0).collect();
        let scope = gtk::DropDown::from_strings(&names);
        let refresh = gtk::Button::builder().icon_name("view-refresh-symbolic").tooltip_text("Refresh").css_classes(["flat"]).build();
        let head = gtk::Box::builder().spacing(6).css_classes(["rail-head"]).build();
        head.append(&scope);
        head.append(&gtk::Box::builder().hexpand(true).build());
        head.append(&refresh);
        let summary = gtk::Label::builder()
            .xalign(0.0)
            .wrap(true)
            .css_classes(["caption", "dim-label"])
            .margin_start(12)
            .margin_end(12)
            .margin_bottom(4)
            .build();
        let file_list = gtk::ListBox::builder().css_classes(["navigation-sidebar", "files"]).build();
        let files_scroll = gtk::ScrolledWindow::builder()
            .child(&file_list)
            .propagate_natural_height(true)
            .max_content_height(200)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .build();
        let revert = gtk::Button::builder().label("Revert File").css_classes(["flat"]).sensitive(false).build();
        let target = gtk::Label::builder().xalign(0.0).hexpand(true).css_classes(["caption", "dim-label"]).ellipsize(pango::EllipsizeMode::Start).build();
        let foot = gtk::Box::builder().spacing(6).margin_start(10).margin_end(8).margin_top(4).margin_bottom(6).build();
        foot.append(&target);
        foot.append(&revert);
        let changes = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
        changes.append(&head);
        changes.append(&summary);
        changes.append(&files_scroll);
        changes.append(&gtk::Box::builder().css_classes(["hairline"]).build());
        // where the diff view goes (sourceview5: not ported, see above)
        changes.append(&gtk::ScrolledWindow::builder().vexpand(true).build());
        changes.append(&foot);
        stack.add_titled_with_icon(&changes, Some("changes"), "Changes", "document-edit-symbolic");

        // history
        let snaps = gtk::ListBox::builder().css_classes(["boxed-list"]).selection_mode(gtk::SelectionMode::None).build();
        let snap_note = gtk::Label::builder().xalign(0.0).wrap(true).css_classes(["caption", "dim-label"]).build();
        let snap_box = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(10)
            .margin_top(12)
            .margin_bottom(12)
            .margin_start(12)
            .margin_end(12)
            .build();
        snap_box.append(&snap_note);
        snap_box.append(&snaps);
        stack.add_titled_with_icon(
            &gtk::ScrolledWindow::builder().child(&snap_box).vexpand(true).build(),
            Some("history"),
            "History",
            "document-open-recent-symbolic",
        );
        let bar = adw::InlineViewSwitcher::builder()
            .stack(&stack)
            .css_classes(["flat"])
            .margin_top(8)
            .margin_bottom(2)
            .margin_start(10)
            .margin_end(10)
            .homogeneous(true)
            .build();
        let widget = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["rail"]).build();
        widget.append(&bar);
        widget.append(&stack);
        stack.set_vexpand(true);
        let rail = Rc::new(Rail {
            win,
            me: RefCell::new(Weak::new()),
            s: RefCell::new(None),
            visible: Cell::new(false),
            files: RefCell::new(vec![]),
            path: RefCell::new(None),
            diff_text: RefCell::new(String::new()),
            stack,
            scope,
            summary,
            file_list,
            file_rows: RefCell::new(vec![]),
            revert,
            target,
            snaps,
            snap_note,
            widget,
            list_gen: Cell::new(0),
            diff_gen: Cell::new(0),
        });
        *rail.me.borrow_mut() = Rc::downgrade(&rail);
        let w = Rc::downgrade(&rail);
        rail.scope.connect_selected_notify(move |_| {
            if let Some(r) = w.upgrade() {
                r.reload()
            }
        });
        let w = Rc::downgrade(&rail);
        refresh.connect_clicked(move |_| {
            if let Some(r) = w.upgrade() {
                r.reload()
            }
        });
        let w = Rc::downgrade(&rail);
        rail.file_list.connect_row_selected(move |_, row| {
            if let Some(r) = w.upgrade() {
                r.file_picked(row)
            }
        });
        let w = Rc::downgrade(&rail);
        rail.revert.connect_clicked(move |_| {
            let Some(r) = w.upgrade() else { return };
            let path = r.path.borrow().clone();
            if let (Some(p), Some(win)) = (path.filter(|p| !p.is_empty()), r.win.upgrade()) {
                win.revert_file(&p, r.scope_args());
            }
        });
        rail
    }

    fn me(&self) -> Weak<Rail> {
        self.me.borrow().clone()
    }

    pub fn set_session(&self, s: &Value) {
        let changed = self.s.borrow().as_ref().map(|x| x.get("name").cloned()) != Some(s.get("name").cloned());
        *self.s.borrow_mut() = Some(s.clone());
        if changed {
            *self.path.borrow_mut() = None;
            self.diff_text.borrow_mut().clear();
            self.summary.set_label("");
            self.fill_files(vec![]);
            if self.visible.get() {
                self.reload();
            }
        }
    }

    pub fn session_changed(&self, s: &Value, old: &Value) {
        *self.s.borrow_mut() = Some(s.clone());
        if (old.get_str("state") == Some("ended")) != (s.get_str("state") == Some("ended")) {
            self.snapshots();
        }
    }

    pub fn shown(&self, visible: bool) {
        self.visible.set(visible);
        if visible {
            self.reload();
        }
    }

    pub fn scope_args(&self) -> Vec<String> {
        SCOPES[(self.scope.selected() as usize).min(SCOPES.len() - 1)].1.iter().map(|s| s.to_string()).collect()
    }

    pub fn reload(&self) {
        if !self.visible.get() {
            return;
        }
        let Some(name) = self.s.borrow().as_ref().map(|s| str_of(s.get("name"))) else { return };
        let Some(win) = self.win.upgrade() else { return };
        // only the newest list is shown: an earlier scope's, or an earlier
        // refresh's, can answer after it
        self.list_gen.set(self.list_gen.get() + 1);
        let gen = self.list_gen.get();
        let mut args = vec!["diff".to_string(), name.clone()];
        args.extend(self.scope_args());
        args.extend(["--files".into(), "--json".into()]);
        let me = self.me();
        run(&win.agent_argv(&args), move |ok, out| {
            if let Some(r) = me.upgrade() {
                r.listed_files(ok, &out, &name, gen)
            }
        });
        self.snapshots();
    }

    pub fn listed_files(&self, ok: bool, out: &str, name: &str, gen: u64) {
        if self.s.borrow().as_ref().map(|s| str_of(s.get("name"))).as_deref() != Some(name) || gen != self.list_gen.get() {
            return;
        }
        let files = if ok { parse(out) } else { None };
        let Some(Value::List(files)) = files else {
            let t = py::strip(out);
            self.summary.set_label(if t.is_empty() { "Could not compare" } else { py::splitlines(t).last().copied().unwrap_or("") });
            self.fill_files(vec![]);
            self.diff_text.borrow_mut().clear();
            return;
        };
        let scope = self.scope_args();
        let refs: Vec<&str> = scope.iter().map(String::as_str).collect();
        self.summary.set_label(&files_summary(&files, &refs));
        self.fill_files(files);
    }

    fn fill_files(&self, files: Vec<Value>) {
        *self.files.borrow_mut() = files.clone();
        let keep = self.path.borrow().clone();
        clear_list(&self.file_list);
        self.file_rows.borrow_mut().clear();
        let mut pick: Option<gtk::ListBoxRow> = None;
        for f in &files {
            let row = gtk::ListBoxRow::new();
            let path = f.get("path").map(|p| str_of(Some(p)));
            let bx = gtk::Box::builder().spacing(8).build();
            let st = f.get_t("status").map(|s| str_of(Some(s))).unwrap_or("modified".into());
            let first: String = st.chars().take(1).collect::<String>().to_uppercase();
            let cap = {
                let mut c = st.chars();
                match c.next() {
                    Some(x) => x.to_uppercase().collect::<String>() + &c.as_str().to_lowercase(),
                    None => String::new(),
                }
            };
            bx.append(&gtk::Label::builder().label(first).tooltip_text(cap).css_classes(["badge", st.as_str()]).build());
            bx.append(
                &gtk::Label::builder()
                    .label(path.clone().unwrap_or_default())
                    .xalign(0.0)
                    .hexpand(true)
                    .ellipsize(pango::EllipsizeMode::Start)
                    .build(),
            );
            if f.get("added").is_some_and(|a| !a.is_null()) {
                bx.append(&gtk::Label::builder().label(format!("+{}", str_of(f.get("added")))).css_classes(["count", "added"]).build());
                let rm = f.get_t("removed").map(|r| str_of(Some(r))).unwrap_or("0".into());
                bx.append(&gtk::Label::builder().label(format!("−{rm}")).css_classes(["count", "removed"]).build());
            }
            row.set_child(Some(&bx));
            self.file_list.append(&row);
            self.file_rows.borrow_mut().push((row.clone(), path.clone()));
            if pick.is_none() || path == keep {
                pick = Some(row);
            }
        }
        self.file_list.set_visible(!files.is_empty());
        match pick {
            Some(p) => self.file_list.select_row(Some(&p)),
            None => {
                *self.path.borrow_mut() = None;
                self.diff_text.borrow_mut().clear();
                self.revert.set_sensitive(false);
                self.target.set_label("");
            }
        }
    }

    fn file_picked(&self, row: Option<&gtk::ListBoxRow>) {
        let Some(row) = row else { return };
        let Some(name) = self.s.borrow().as_ref().map(|s| str_of(s.get("name"))) else { return };
        let path = self.file_rows.borrow().iter().find(|(r, _)| r == row).and_then(|(_, p)| p.clone());
        self.pick_path(&name, path);
    }

    /// A file of the list picked: its diff asked for
    pub fn pick_path(&self, name: &str, path: Option<String>) {
        *self.path.borrow_mut() = path.clone();
        self.revert.set_sensitive(true);
        self.target.set_label(path.as_deref().unwrap_or(""));
        let Some(win) = self.win.upgrade() else { return };
        self.diff_gen.set(self.diff_gen.get() + 1);
        let gen = self.diff_gen.get();
        let mut args = vec!["diff".to_string(), name.to_string()];
        args.extend(self.scope_args());
        args.push("--".into());
        args.push(path.clone().unwrap_or("None".into()));
        let me = self.me();
        let name = name.to_string();
        run(&win.agent_argv(&args), move |ok, out| {
            if let Some(r) = me.upgrade() {
                r.diff(ok, &out, &name, path.as_deref(), gen)
            }
        });
    }

    pub fn diff(&self, ok: bool, out: &str, name: &str, path: Option<&str>, gen: u64) {
        if self.s.borrow().as_ref().map(|s| str_of(s.get("name"))).as_deref() != Some(name)
            || path != self.path.borrow().as_deref()
            || gen != self.diff_gen.get()
        {
            return;
        }
        let text = if ok { out.to_string() } else { String::new() };
        // a regenerated lockfile or a minified bundle is a diff of hundreds
        // of thousands of lines, and setting and tinting it holds the window
        let lines: Vec<&str> = text.split('\n').collect();
        let text = if lines.len() > DIFF_MAX_LINES {
            format!(
                "{}\n\n[{} more lines not shown. Open the file to see all of it.]",
                lines[..DIFF_MAX_LINES].join("\n"),
                lines.len() - DIFF_MAX_LINES
            )
        } else {
            text
        };
        *self.diff_text.borrow_mut() = text;
    }

    fn snapshots(&self) {
        let Some(name) = self.s.borrow().as_ref().map(|s| str_of(s.get("name"))) else { return };
        let Some(win) = self.win.upgrade() else { return };
        let me = self.me();
        let n = name.clone();
        run(&win.agent_argv(&["undo".into(), name, "--list".into(), "--json".into()]), move |ok, out| {
            if let Some(r) = me.upgrade() {
                r.listed(ok, &out, &n)
            }
        });
    }

    fn listed(&self, ok: bool, out: &str, name: &str) {
        if self.s.borrow().as_ref().map(|s| str_of(s.get("name"))).as_deref() != Some(name) {
            return;
        }
        clear_list(&self.snaps);
        let snaps = if ok { parse(out) } else { None };
        match &snaps {
            Some(Value::List(l)) if !l.is_empty() => {}
            _ => {
                self.snap_note.set_label(if matches!(snaps, Some(Value::List(_))) { "No snapshots" } else { "Couldn't read the snapshots" });
                self.snap_note.set_visible(true);
                self.snaps.set_visible(false);
                return;
            }
        }
        self.snaps.set_visible(true);
        // what Go Back loses: everything since, the agent's and yours
        self.snap_note.set_label("A snapshot is taken each time the session starts. Go Back puts every file back as it was then, so everything since is undone; Undo on the notice takes that back.");
        self.snap_note.set_visible(true);
        for snap in snaps.unwrap().as_list().unwrap() {
            let t = snap.get("time").and_then(pulsar_gui::json::int_of).unwrap_or(0);
            let when = glib::DateTime::from_unix_local(t).ok().and_then(|d| d.format("%b %-d, %H:%M").ok()).map(|s| s.to_string()).unwrap_or_default();
            let row = adw::ActionRow::builder().title(markup_escape(snapshot_title(snap))).subtitle(when).build();
            let b = gtk::Button::builder().label("Go Back…").valign(gtk::Align::Center).build();
            let n = snap.get("n").cloned();
            let w = self.win.clone();
            b.connect_clicked(move |_| {
                if let Some(win) = w.upgrade() {
                    win.undo(n.clone(), false, None)
                }
            });
            row.add_suffix(&b);
            self.snaps.append(&row);
        }
    }
}

