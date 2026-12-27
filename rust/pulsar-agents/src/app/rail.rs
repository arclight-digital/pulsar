//! Beside the terminal: Changes, file by file (`agent diff`), since the
//! session started or since the last commit; and History, its snapshots
//! (`agent undo --list --json`). Read when shown, on Refresh, and when the
//! agent stops to wait for you; never on a timer (a diff reads the tree).
//! A file's diff shows in a GtkSourceView (src/app/sourceview.rs) with the
//! diff language and the Text Editor's style scheme, and a comment on one
//! of its lines goes into the agent's prompt.

use pulsar_gui::json::J;
use super::sourceview;
use super::widgets::clear_list;
use super::win::W;
use adw::prelude::*;
use gtk::{gdk, glib, pango};
use gtk4 as gtk;
use libadwaita as adw;
use crate::logic::{dconf_string, files_summary, snapshot_title, DIFF_MAX_LINES, SCOPES};
use pulsar_gui::json::Value;
use pulsar_gui::{diff_line_ref, run};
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
    pub buffer: gtk::TextBuffer,
    pub view: gtk::TextView,
    pub comment_entry: gtk::Entry,
    pub comment_pop: gtk::Popover,
    pub comment_button: gtk::MenuButton,
    pub line_label: gtk::Label,
    /// the line a comment goes on, (path, line), set when the box opens
    pub cref: RefCell<Option<(String, i64)>>,
    /// where a comment goes; None: the window's add_comment (a test's own)
    pub comment_to: RefCell<Option<Box<dyn Fn(&str, i64, &str) -> bool>>>,
    pub stack: adw::ViewStack,
    pub scope: gtk::DropDown,
    pub summary: gtk::Label,
    pub file_list: gtk::ListBox,
    pub file_rows: RefCell<Vec<(gtk::ListBoxRow, Option<String>)>>,
    pub revert: gtk::Button,
    pub target: gtk::Label,
    pub foot: gtk::Box,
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
        let buffer = sourceview::buffer();
        sourceview::set_language(&buffer, "diff");
        Rail::scheme_of(&buffer);
        let view = sourceview::view(
            &buffer,
            &[
                ("editable", false.to_value()),
                ("monospace", true.to_value()),
                ("cursor-visible", true.to_value()),
                ("wrap-mode", gtk::WrapMode::None.to_value()),
                ("left-margin", 8i32.to_value()),
                ("top-margin", 6i32.to_value()),
                ("bottom-margin", 6i32.to_value()),
            ],
        );
        // a review shows the file's own characters: no ligature draws != as one sign
        view.add_css_class("diff-view");
        let comment_entry = gtk::Entry::builder().placeholder_text("Comment on this line").hexpand(true).build();
        let comment_pop = gtk::Popover::builder().child(&comment_entry).build();
        let comment_button = gtk::MenuButton::builder()
            .icon_name("chat-message-new-symbolic")
            .popover(&comment_pop)
            .tooltip_text("Click a changed line to comment")
            .valign(gtk::Align::Center)
            .build();
        // the line a comment would go on, as the cursor moves; a right-click
        // or Enter on a changed line opens the comment for it
        let line_label = gtk::Label::builder().css_classes(["caption", "dim-label", "numeric"]).build();
        let rclick = gtk::GestureClick::builder().button(3).propagation_phase(gtk::PropagationPhase::Capture).build();
        view.add_controller(rclick.clone());
        let vkeys = gtk::EventControllerKey::new();
        view.add_controller(vkeys.clone());
        let revert = gtk::Button::builder().label("Revert File").css_classes(["flat"]).valign(gtk::Align::Center).sensitive(false).build();
        let target = gtk::Label::builder().xalign(0.0).hexpand(true).css_classes(["caption", "dim-label"]).ellipsize(pango::EllipsizeMode::Start).build();
        let foot = gtk::Box::builder().spacing(6).css_classes(["rail-foot"]).build();
        foot.append(&target);
        foot.append(&line_label);
        foot.append(&revert);
        foot.append(&comment_button);
        let changes = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
        changes.append(&head);
        changes.append(&summary);
        changes.append(&files_scroll);
        changes.append(&gtk::Box::builder().css_classes(["hairline"]).build());
        changes.append(&gtk::ScrolledWindow::builder().child(&view).vexpand(true).build());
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
            buffer,
            view,
            comment_entry,
            comment_pop,
            comment_button,
            line_label,
            cref: RefCell::new(None),
            comment_to: RefCell::new(None),
            stack,
            scope,
            summary,
            file_list,
            file_rows: RefCell::new(vec![]),
            revert,
            target,
            foot,
            snaps,
            snap_note,
            widget,
            list_gen: Cell::new(0),
            diff_gen: Cell::new(0),
        });
        *rail.me.borrow_mut() = Rc::downgrade(&rail);
        let w = Rc::downgrade(&rail);
        adw::StyleManager::default().connect_dark_notify(move |_| {
            if let Some(r) = w.upgrade() {
                Rail::scheme_of(&r.buffer)
            }
        });
        let w = Rc::downgrade(&rail);
        rail.comment_entry.connect_activate(move |_| {
            if let Some(r) = w.upgrade() {
                r.comment()
            }
        });
        let w = Rc::downgrade(&rail);
        rail.comment_pop.connect_show(move |_| {
            if let Some(r) = w.upgrade() {
                r.comment_target()
            }
        });
        let w = Rc::downgrade(&rail);
        rail.buffer.connect_cursor_position_notify(move |_| {
            if let Some(r) = w.upgrade() {
                r.cursor_moved()
            }
        });
        let w = Rc::downgrade(&rail);
        rclick.connect_pressed(move |g, _n, x, y| {
            if let Some(r) = w.upgrade() {
                r.right_click(g, x, y)
            }
        });
        let w = Rc::downgrade(&rail);
        vkeys.connect_key_pressed(move |_, k, _, st| match w.upgrade() {
            Some(r) if r.view_key(k, st) => glib::Propagation::Stop,
            _ => glib::Propagation::Proceed,
        });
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

    /// The theme's scheme, the one it sets for Text Editor (its dark one in
    /// a dark style), else Adwaita's
    fn scheme_of(buffer: &gtk::TextBuffer) {
        let want = dconf_string("/org/gnome/TextEditor/style-scheme").filter(|w| !w.is_empty()).unwrap_or("Adwaita".into());
        let dark = adw::StyleManager::default().is_dark();
        let first = if dark { format!("{want}-dark") } else { want.clone() };
        for sid in [first, want, if dark { "Adwaita-dark" } else { "Adwaita" }.to_string()] {
            if sourceview::set_scheme(buffer, &sid) {
                return;
            }
        }
    }

    pub fn set_session(&self, s: &Value) {
        let changed = self.s.borrow().as_ref().map(|x| x.get("name").cloned()) != Some(s.get("name").cloned());
        *self.s.borrow_mut() = Some(s.clone());
        if changed {
            *self.path.borrow_mut() = None;
            self.buffer.set_text("");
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
        let Some(name) = self.s.borrow().as_ref().map(|s| s.get_str("name").unwrap_or_default().to_string()) else { return };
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
        if self.s.borrow().as_ref().map(|s| s.get_str("name").unwrap_or_default().to_string()).as_deref() != Some(name) || gen != self.list_gen.get() {
            return;
        }
        let files = if ok { pulsar_gui::json::from_str::<Value>(out).ok() } else { None };
        let Some(Value::Array(files)) = files else {
            let t = (out).trim();
            self.summary.set_label(if t.is_empty() { "Could not compare" } else { (t).lines().next_back().unwrap_or("") });
            self.fill_files(vec![]);
            self.buffer.set_text("");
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
            let path = f.get_str("path").map(str::to_string);
            let bx = gtk::Box::builder().spacing(8).build();
            let st = f.get_str_t("status").map(str::to_string).unwrap_or("modified".into());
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
            // a binary file's counts are null: none shown
            if let Some(added) = f.get("added").and_then(Value::as_i64) {
                bx.append(&gtk::Label::builder().label(format!("+{added}")).css_classes(["count", "added"]).build());
                let rm = f.get("removed").and_then(Value::as_i64).unwrap_or(0);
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
                self.buffer.set_text("");
                self.revert.set_sensitive(false);
                self.target.set_label("");
            }
        }
    }

    fn file_picked(&self, row: Option<&gtk::ListBoxRow>) {
        let Some(row) = row else { return };
        let Some(name) = self.s.borrow().as_ref().map(|s| s.get_str("name").unwrap_or_default().to_string()) else { return };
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
        if self.s.borrow().as_ref().map(|s| s.get_str("name").unwrap_or_default().to_string()).as_deref() != Some(name)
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
        *self.diff_text.borrow_mut() = text.clone();
        self.buffer.set_text(&text);
        self.tint();
        self.buffer.place_cursor(&self.buffer.start_iter());
    }

    /// Added and removed lines on a faint green or red, hunks on the
    /// accent, so the diff reads at a glance as a review does.
    fn tint(&self) {
        let tags = self.buffer.tag_table();
        if tags.lookup("add").is_none() {
            for (name, rgba) in [("add", "rgba(46,194,126,.13)"), ("del", "rgba(237,51,59,.13)"), ("hunk", "rgba(120,130,255,.12)")] {
                let c = gdk::RGBA::parse(rgba).unwrap_or(gdk::RGBA::BLACK);
                let tag = gtk::TextTag::builder().name(name).paragraph_background_rgba(&c).build();
                tags.add(&tag);
            }
        }
        let text = self.diff_text.borrow().clone();
        for (i, ln) in text.split('\n').enumerate() {
            let tag = if ln.starts_with("@@") {
                Some("hunk")
            } else if ln.starts_with('+') && !ln.starts_with("+++") {
                Some("add")
            } else if ln.starts_with('-') && !ln.starts_with("---") {
                Some("del")
            } else {
                None
            };
            if let Some(tag) = tag {
                // past the buffer's last line, GTK gives its end
                let start = self.iter_at_line(i as i64).unwrap_or_else(|| self.buffer.end_iter());
                let mut end = start;
                end.forward_to_line_end();
                self.buffer.apply_tag_by_name(tag, &start, &end);
            }
        }
    }

    fn iter_at_line(&self, line: i64) -> Option<gtk::TextIter> {
        self.buffer.iter_at_line(line.clamp(i32::MIN as i64, i32::MAX as i64) as i32)
    }

    fn cursor_line(&self) -> i64 {
        self.buffer.iter_at_mark(&self.buffer.get_insert()).line() as i64
    }

    fn cursor_ref(&self) -> Option<(String, i64)> {
        diff_line_ref(&self.diff_text.borrow(), self.cursor_line())
    }

    fn cursor_moved(&self) {
        let r = self.cursor_ref();
        self.line_label.set_label(&r.as_ref().map(|r| format!("line {}", r.1)).unwrap_or_default());
        self.comment_button.set_tooltip_text(Some(&match &r {
            Some(r) => format!("Comment on line {} (Enter)", r.1),
            None => "Click a changed line to comment".into(),
        }));
    }

    /// A comment on that line of the diff, if it is one of a file's: the
    /// cursor goes there and the comment box opens. False for a header.
    pub fn comment_on_line(&self, line: i64) -> bool {
        if diff_line_ref(&self.diff_text.borrow(), line).is_none() {
            return false;
        }
        let Some(it) = self.iter_at_line(line) else { return false };
        self.buffer.place_cursor(&it);
        self.comment_button.popup();
        // already open (its "show" came for another line): this line now
        self.comment_target();
        true
    }

    fn right_click(&self, gesture: &gtk::GestureClick, x: f64, y: f64) {
        let (bx, by) = self.view.window_to_buffer_coords(gtk::TextWindowType::Widget, x as i32, y as i32);
        // on a changed line: the comment, not the text's own menu
        if let Some(it) = self.view.iter_at_location(bx, by) {
            if self.comment_on_line(it.line() as i64) {
                gesture.set_state(gtk::EventSequenceState::Claimed);
            }
        }
    }

    pub fn view_key(&self, k: gdk::Key, state: gdk::ModifierType) -> bool {
        if (k == gdk::Key::Return || k == gdk::Key::KP_Enter) && !state.contains(gdk::ModifierType::CONTROL_MASK) {
            return self.comment_on_line(self.cursor_line());
        }
        false
    }

    pub fn comment_target(&self) {
        let r = self.cursor_ref();
        self.comment_entry.set_placeholder_text(Some(&match &r {
            Some((p, l)) => format!("Comment on {p}:{l}"),
            None => "Click a changed line first".into(),
        }));
        self.comment_entry.set_sensitive(r.is_some());
        *self.cref.borrow_mut() = r;
        self.comment_entry.grab_focus();
    }

    pub fn comment(&self) {
        let Some((path, line)) = self.cref.borrow().clone() else { return };
        let text = self.comment_entry.text().to_string();
        if (&text).trim().is_empty() {
            return;
        }
        let added = match &*self.comment_to.borrow() {
            Some(f) => f(&path, line, &text),
            None => self.win.upgrade().is_some_and(|w| w.add_comment(&path, line, &text)),
        };
        if !added {
            // no agent's prompt to put it in (stopped, or not attached): keep it
            if let Some(w) = self.win.upgrade() {
                w.toast("Continue the session to comment. Comments are pasted into the agent's prompt.", None);
            }
            return;
        }
        self.comment_entry.set_text("");
        self.comment_pop.popdown();
    }

    fn snapshots(&self) {
        let Some(name) = self.s.borrow().as_ref().map(|s| s.get_str("name").unwrap_or_default().to_string()) else { return };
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
        if self.s.borrow().as_ref().map(|s| s.get_str("name").unwrap_or_default().to_string()).as_deref() != Some(name) {
            return;
        }
        clear_list(&self.snaps);
        let snaps = if ok { pulsar_gui::json::from_str::<Value>(out).ok() } else { None };
        match &snaps {
            Some(Value::Array(l)) if !l.is_empty() => {}
            _ => {
                self.snap_note.set_label(if matches!(snaps, Some(Value::Array(_))) { "No snapshots" } else { "Couldn't read the snapshots" });
                self.snap_note.set_visible(true);
                self.snaps.set_visible(false);
                return;
            }
        }
        self.snaps.set_visible(true);
        // what Go Back loses: everything since, the agent's and yours
        self.snap_note.set_label("A snapshot is taken each time the session starts. Go Back restores every file to that point and discards later edits. Reverse it with Undo on the toast that appears.");
        self.snap_note.set_visible(true);
        for snap in snaps.unwrap().as_array().unwrap() {
            let t = snap.get("time").and_then(Value::as_f64).unwrap_or(0.0) as i64;
            let when = glib::DateTime::from_unix_local(t).ok().and_then(|d| d.format("%b %-d, %H:%M").ok()).map(|s| s.to_string()).unwrap_or_default();
            let row = adw::ActionRow::builder().title(glib::markup_escape_text(snapshot_title(snap))).subtitle(when).build();
            let b = gtk::Button::builder().label("Go Back…").valign(gtk::Align::Center).build();
            // a snapshot is gone back to by its number: one without a number gets no row
            let Some(n) = snap.get("n").and_then(Value::as_i64) else { continue };
            let w = self.win.clone();
            b.connect_clicked(move |_| {
                if let Some(win) = w.upgrade() {
                    win.undo(Some(n), false, None)
                }
            });
            row.add_suffix(&b);
            self.snaps.append(&row);
        }
    }
}

