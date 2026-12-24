//! VTE terminal polish shared by agent sessions and the built-in shell panel:
//! OSC 8 hyperlinks, plain-text URL matching, Ctrl+Click opening (including
//! local `file://` links with `#L...` fragments), hover tooltips, right-click
//! link actions, file drag-and-drop, inline search, system monospace font sync,
//! and VTE 0.80 OSC 9;4 progress indicators.

use crate::logic;
use gtk::{gdk, gio, glib};
use gtk4 as gtk;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use vte4::prelude::*;

const PCRE2_CASELESS: u32 = 0x0000_0008;
const PCRE2_MULTILINE: u32 = 0x0000_0400;

/// Apply Pulsar's VTE defaults (OSC 8 hyperlinks, plain-text URL regexes,
/// word-selection characters, bold-is-bright, Sixel, system cursor blink,
/// and wrap-around search).
pub fn configure_vte(t: &vte4::Terminal) {
    t.set_allow_hyperlink(true);
    t.set_word_char_exceptions(logic::WORD_CHAR_EXCEPTIONS);
    t.set_bold_is_bright(true);
    t.set_enable_sixel(true);
    t.set_cursor_blink_mode(vte4::CursorBlinkMode::System);
    t.search_set_wrap_around(true);
    let flags = (vte4::ffi::VTE_REGEX_FLAGS_DEFAULT as u32) | PCRE2_MULTILINE;
    for pat in [logic::URL_REGEX, logic::WWW_REGEX] {
        if let Ok(re) = vte4::Regex::for_match(pat, flags) {
            let tag = t.match_add_regex(&re, 0);
            t.match_set_cursor_name(tag, "pointer");
        }
    }
}

/// Safe, normalized URI at `(x, y)` in `t` (OSC 8 hyperlink first, then plain URL match).
pub fn link_at(t: &vte4::Terminal, x: f64, y: f64) -> Option<String> {
    if let Some(raw) = t.check_hyperlink_at(x, y) {
        if let Some(uri) = logic::normalize_link(raw.as_str()) {
            return Some(uri);
        }
    }
    let (matched, _) = t.check_match_at(x, y);
    matched.and_then(|raw| logic::normalize_link(raw.as_str()))
}

/// Open a safe URI: local `file://` URIs strip `#L...` fragments and open via
/// `gtk::FileLauncher`; web and mailto URIs open via `gtk::UriLauncher`.
pub fn open_link(t: &vte4::Terminal, raw: &str) {
    let Some(uri) = logic::normalize_link(raw) else { return };
    let parent = t.root().and_downcast::<gtk::Window>();
    if let Some(path) = logic::file_uri_path(&uri) {
        let file = gio::File::for_path(path);
        gtk::FileLauncher::new(Some(&file)).launch(parent.as_ref(), None::<&gio::Cancellable>, |_| {});
    } else {
        gtk::UriLauncher::new(&uri).launch(parent.as_ref(), None::<&gio::Cancellable>, |_| {});
    }
}

fn set_hover_tooltip(t: &vte4::Terminal, last: &RefCell<Option<String>>, uri: Option<String>) {
    if *last.borrow() == uri {
        return;
    }
    match &uri {
        Some(u) => t.set_tooltip_text(Some(&format!("{u}\nCtrl+Click to open"))),
        None => t.set_tooltip_text(None),
    }
    *last.borrow_mut() = uri;
}

/// Attach hover URI tooltips, Ctrl+Click link opening, and file drag-and-drop
/// path pasting to a VTE terminal.
pub fn setup_interaction(t: &vte4::Terminal) {
    let last_tip: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));

    // OSC 8 hyperlink hover notification.
    let tip = last_tip.clone();
    t.connect_hyperlink_hover_uri_notify(move |term| {
        let uri = term.hyperlink_hover_uri().and_then(|s| logic::normalize_link(s.as_str()));
        set_hover_tooltip(term, &tip, uri);
    });

    // Motion hover covers both OSC 8 and plain-text regex matches.
    let motion = gtk::EventControllerMotion::new();
    let (tt, tip) = (t.downgrade(), last_tip.clone());
    motion.connect_motion(move |_, x, y| {
        if let Some(term) = tt.upgrade() {
            set_hover_tooltip(&term, &tip, link_at(&term, x, y));
        }
    });
    let (tt, tip) = (t.downgrade(), last_tip);
    motion.connect_leave(move |_| {
        if let Some(term) = tt.upgrade() {
            set_hover_tooltip(&term, &tip, None);
        }
    });
    t.add_controller(motion);

    // Ctrl+Click opens the link under the pointer without disrupting plain selection clicks.
    let click = gtk::GestureClick::builder().button(1).propagation_phase(gtk::PropagationPhase::Capture).build();
    let tt = t.downgrade();
    click.connect_pressed(move |g, _n, x, y| {
        let state = g.current_event_state();
        if !state.contains(gdk::ModifierType::CONTROL_MASK) || state.contains(gdk::ModifierType::ALT_MASK) {
            return;
        }
        let Some(term) = tt.upgrade() else { return };
        if let Some(uri) = link_at(&term, x, y) {
            g.set_state(gtk::EventSequenceState::Claimed);
            open_link(&term, &uri);
        }
    });
    t.add_controller(click);

    // Drag-and-drop files onto the terminal pastes shell-quoted local paths.
    let drop = gtk::DropTarget::builder().actions(gdk::DragAction::COPY).build();
    drop.set_types(&[gdk::FileList::static_type(), gio::File::static_type()]);
    let tt = t.downgrade();
    drop.connect_drop(move |_, value, _, _| {
        let Some(term) = tt.upgrade() else { return false };
        let paths: Vec<PathBuf> = if let Ok(list) = value.get::<gdk::FileList>() {
            list.files().into_iter().filter_map(|f| f.path()).collect()
        } else if let Ok(file) = value.get::<gio::File>() {
            file.path().into_iter().collect()
        } else {
            vec![]
        };
        let quoted = logic::shell_quote_paths(&paths);
        if quoted.is_empty() {
            return false;
        }
        term.paste_text(&quoted);
        term.grab_focus();
        true
    });
    t.add_controller(drop);
}

fn populate_menu(menu: &gio::Menu, has_link: bool, has_find: bool, select_all: bool) {
    menu.remove_all();
    if has_link {
        menu.append(Some("Open Link"), Some("term.open-link"));
        menu.append(Some("Copy Link"), Some("term.copy-link"));
    }
    menu.append(Some("Copy"), Some("term.copy"));
    menu.append(Some("Paste"), Some("term.paste"));
    if has_find {
        menu.append(Some("Find"), Some("term.find"));
    }
    if select_all {
        menu.append(Some("Select All"), Some("term.select-all"));
        menu.append(Some("Clear"), Some("term.clear"));
    }
}

/// Build the terminal right-click menu with dynamic `Open Link` / `Copy Link`
/// items when clicking over a link, plus Copy, Paste, optional Find, and (in
/// shells) Select All and Clear.
pub fn build_menu(t: &vte4::Terminal, select_all: bool, on_find: Option<Rc<dyn Fn()>>) -> gio::SimpleActionGroup {
    let group = gio::SimpleActionGroup::new();
    let clicked_link: Rc<RefCell<Option<String>>> = Rc::new(RefCell::new(None));

    let open_act = gio::SimpleAction::new("open-link", None);
    open_act.set_enabled(false);
    let (tt, cl) = (t.downgrade(), clicked_link.clone());
    open_act.connect_activate(move |_, _| {
        if let (Some(term), Some(uri)) = (tt.upgrade(), cl.borrow().clone()) {
            open_link(&term, &uri);
        }
    });
    group.add_action(&open_act);

    let copy_link = gio::SimpleAction::new("copy-link", None);
    copy_link.set_enabled(false);
    let (tt, cl) = (t.downgrade(), clicked_link.clone());
    copy_link.connect_activate(move |_, _| {
        if let (Some(term), Some(uri)) = (tt.upgrade(), cl.borrow().clone()) {
            term.clipboard().set_text(&uri);
        }
    });
    group.add_action(&copy_link);

    let copy = gio::SimpleAction::new("copy", None);
    copy.set_enabled(false);
    let tt = t.downgrade();
    copy.connect_activate(move |_, _| {
        if let Some(t) = tt.upgrade() {
            t.copy_clipboard_format(vte4::Format::Text)
        }
    });
    let c = copy.clone();
    t.connect_selection_changed(move |term| c.set_enabled(term.has_selection()));
    group.add_action(&copy);

    let paste = gio::SimpleAction::new("paste", None);
    let tt = t.downgrade();
    paste.connect_activate(move |_, _| {
        if let Some(t) = tt.upgrade() {
            t.paste_clipboard()
        }
    });
    group.add_action(&paste);

    let has_find = on_find.is_some();
    if let Some(cb) = on_find {
        let find = gio::SimpleAction::new("find", None);
        find.connect_activate(move |_, _| cb());
        group.add_action(&find);
    }

    if select_all {
        let every = gio::SimpleAction::new("select-all", None);
        let tt = t.downgrade();
        every.connect_activate(move |_, _| {
            if let Some(t) = tt.upgrade() {
                t.select_all()
            }
        });
        group.add_action(&every);

        let clear = gio::SimpleAction::new("clear", None);
        let tt = t.downgrade();
        clear.connect_activate(move |_, _| {
            if let Some(t) = tt.upgrade() {
                t.reset(true, true)
            }
        });
        group.add_action(&clear);
    }

    let menu = gio::Menu::new();
    populate_menu(&menu, false, has_find, select_all);
    t.insert_action_group("term", Some(&group));
    t.set_context_menu_model(Some(&menu));

    // Update Open Link / Copy Link right before VTE opens its context popover.
    let rclick = gtk::GestureClick::builder().button(3).propagation_phase(gtk::PropagationPhase::Capture).build();
    let (tt, m, cl, oa, ca) = (t.downgrade(), menu, clicked_link, open_act, copy_link);
    rclick.connect_pressed(move |_, _n, x, y| {
        let Some(term) = tt.upgrade() else { return };
        let uri = link_at(&term, x, y);
        let has = uri.is_some();
        *cl.borrow_mut() = uri;
        oa.set_enabled(has);
        ca.set_enabled(has);
        populate_menu(&m, has, has_find, select_all);
    });
    t.add_controller(rclick);
    group
}

/// Inline search bar wired to a VTE terminal's regex search API.
pub struct TermFind {
    pub revealer: gtk::Revealer,
    pub entry: gtk::SearchEntry,
    pub status: gtk::Label,
    pub case_btn: gtk::ToggleButton,
    pub regex_btn: gtk::ToggleButton,
    term: glib::WeakRef<vte4::Terminal>,
}

impl TermFind {
    pub fn new(t: &vte4::Terminal) -> Rc<Self> {
        let entry = gtk::SearchEntry::builder().placeholder_text("Find in terminal").hexpand(true).build();
        let status = gtk::Label::builder().css_classes(["find-status"]).visible(false).valign(gtk::Align::Center).build();
        let case_btn = gtk::ToggleButton::builder().label("Aa").tooltip_text("Match case").css_classes(["flat"]).build();
        let regex_btn = gtk::ToggleButton::builder().label(".*").tooltip_text("Regular expression").css_classes(["flat"]).build();
        let prev_btn = gtk::Button::builder().icon_name("go-up-symbolic").tooltip_text("Previous match (Shift+Enter)").css_classes(["flat"]).build();
        let next_btn = gtk::Button::builder().icon_name("go-down-symbolic").tooltip_text("Next match (Enter)").css_classes(["flat"]).build();
        let close_btn = gtk::Button::builder().icon_name("window-close-symbolic").tooltip_text("Close (Escape)").css_classes(["flat"]).build();

        let bar = gtk::Box::builder().spacing(4).css_classes(["term-find"]).build();
        bar.append(&entry);
        bar.append(&status);
        bar.append(&case_btn);
        bar.append(&regex_btn);
        bar.append(&prev_btn);
        bar.append(&next_btn);
        bar.append(&close_btn);

        let revealer = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::SlideDown)
            .transition_duration(120)
            .reveal_child(false)
            .child(&bar)
            .build();

        let f = Rc::new(Self { revealer, entry, status, case_btn, regex_btn, term: t.downgrade() });

        let ff = Rc::downgrade(&f);
        f.entry.connect_search_changed(move |_| {
            if let Some(f) = ff.upgrade() {
                f.apply(true);
            }
        });
        let ff = Rc::downgrade(&f);
        f.case_btn.connect_toggled(move |_| {
            if let Some(f) = ff.upgrade() {
                f.apply(true);
            }
        });
        let ff = Rc::downgrade(&f);
        f.regex_btn.connect_toggled(move |_| {
            if let Some(f) = ff.upgrade() {
                f.apply(true);
            }
        });
        let ff = Rc::downgrade(&f);
        prev_btn.connect_clicked(move |_| {
            if let Some(f) = ff.upgrade() {
                f.find_prev();
            }
        });
        let ff = Rc::downgrade(&f);
        next_btn.connect_clicked(move |_| {
            if let Some(f) = ff.upgrade() {
                f.find_next();
            }
        });
        let ff = Rc::downgrade(&f);
        close_btn.connect_clicked(move |_| {
            if let Some(f) = ff.upgrade() {
                f.close();
            }
        });
        let ff = Rc::downgrade(&f);
        f.entry.connect_stop_search(move |_| {
            if let Some(f) = ff.upgrade() {
                f.close();
            }
        });

        let keys = gtk::EventControllerKey::new();
        let ff = Rc::downgrade(&f);
        keys.connect_key_pressed(move |_, k, _, st| {
            let Some(f) = ff.upgrade() else { return glib::Propagation::Proceed };
            let shift = st.contains(gdk::ModifierType::SHIFT_MASK);
            let ctrl = st.contains(gdk::ModifierType::CONTROL_MASK);
            let alt = st.contains(gdk::ModifierType::ALT_MASK);
            if k == gdk::Key::Return || k == gdk::Key::KP_Enter || k == gdk::Key::F3 || (ctrl && !alt && (k == gdk::Key::g || k == gdk::Key::G)) {
                if shift {
                    f.find_prev();
                } else {
                    f.find_next();
                }
                return glib::Propagation::Stop;
            }
            if ctrl && alt && (k == gdk::Key::f || k == gdk::Key::F) {
                f.entry.select_region(0, -1);
                return glib::Propagation::Stop;
            }
            if k == gdk::Key::Escape {
                f.close();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        f.entry.add_controller(keys);
        f
    }

    fn set_miss(&self, msg: Option<&str>) {
        match msg {
            Some(m) => {
                self.entry.add_css_class("find-miss");
                self.status.set_label(m);
                self.status.set_visible(true);
            }
            None => {
                self.entry.remove_css_class("find-miss");
                self.status.set_label("");
                self.status.set_visible(false);
            }
        }
    }

    pub fn open(&self) {
        self.revealer.set_reveal_child(true);
        self.entry.grab_focus();
        self.entry.select_region(0, -1);
        if !self.entry.text().is_empty() {
            self.apply(false);
        }
    }

    pub fn close(&self) {
        self.revealer.set_reveal_child(false);
        if let Some(t) = self.term.upgrade() {
            t.search_set_regex(None, 0);
            t.grab_focus();
        }
        self.set_miss(None);
    }

    pub fn apply(&self, jump_prev: bool) {
        let Some(t) = self.term.upgrade() else { return };
        let q = self.entry.text();
        if q.is_empty() {
            t.search_set_regex(None, 0);
            self.set_miss(None);
            return;
        }
        let pat = logic::build_search_pattern(q.as_str(), self.regex_btn.is_active());
        let mut flags = (vte4::ffi::VTE_REGEX_FLAGS_DEFAULT as u32) | PCRE2_MULTILINE;
        if !self.case_btn.is_active() {
            flags |= PCRE2_CASELESS;
        }
        match vte4::Regex::for_search(&pat, flags) {
            Ok(re) => {
                t.search_set_regex(Some(&re), 0);
                if jump_prev {
                    // Clear prior selection before incremental lookup so typing
                    // successive characters stays anchored on the nearest match
                    // instead of stepping backward one match per keystroke.
                    t.unselect_all();
                    let hit = t.search_find_previous();
                    self.set_miss((!hit).then_some("No matches"));
                } else {
                    self.set_miss(None);
                }
            }
            Err(_) => {
                t.search_set_regex(None, 0);
                self.set_miss(Some("Invalid regex"));
            }
        }
    }

    pub fn find_prev(&self) {
        let Some(t) = self.term.upgrade() else { return };
        if self.entry.text().is_empty() {
            return;
        }
        self.set_miss((!t.search_find_previous()).then_some("No matches"));
    }

    pub fn find_next(&self) {
        let Some(t) = self.term.upgrade() else { return };
        if self.entry.text().is_empty() {
            return;
        }
        self.set_miss((!t.search_find_next()).then_some("No matches"));
    }
}

/// Build the floating bottom-right jump pill (`Bottom` for shells, `Live` for agent sessions).
pub fn jump_pill(shell: bool) -> gtk::Button {
    let icon = gtk::Image::builder().icon_name("go-bottom-symbolic").pixel_size(14).build();
    let label = gtk::Label::new(Some(if shell { "Bottom" } else { "Live" }));
    let inner = gtk::Box::builder().spacing(5).build();
    inner.append(&icon);
    inner.append(&label);
    gtk::Button::builder()
        .child(&inner)
        .tooltip_text(if shell { "Jump to bottom" } else { "Return to live output" })
        .css_classes(["flat", "term-jump"])
        .halign(gtk::Align::End)
        .valign(gtk::Align::End)
        .margin_end(14)
        .margin_bottom(12)
        .visible(false)
        .build()
}

/// Wire a shell terminal's jump-to-bottom pill to its vertical adjustment so it
/// appears whenever scrolled above the bottom of scrollback.
pub fn wire_shell_jump(t: &vte4::Terminal, btn: &gtk::Button) {
    let sync = |adj: &gtk::Adjustment, btn: &gtk::Button| {
        let gap = adj.upper() - (adj.value() + adj.page_size());
        btn.set_visible(gap > 1.5);
    };
    if let Some(adj) = t.vadjustment() {
        sync(&adj, btn);
        let b = btn.downgrade();
        adj.connect_value_changed(move |a| {
            if let Some(btn) = b.upgrade() {
                sync(a, &btn);
            }
        });
        let b = btn.downgrade();
        adj.connect_changed(move |a| {
            if let Some(btn) = b.upgrade() {
                sync(a, &btn);
            }
        });
    }
    let tt = t.downgrade();
    btn.connect_clicked(move |_| {
        let Some(term) = tt.upgrade() else { return };
        if let Some(adj) = term.vadjustment() {
            let bottom = (adj.upper() - adj.page_size()).max(adj.lower());
            adj.set_value(bottom);
        }
        term.grab_focus();
    });
}

/// Update a terminal's thin OSC 9;4 progress bar from VTE 0.80's progress termprops.
pub fn update_progress(bar: &gtk::ProgressBar, t: &vte4::Terminal) {
    let hint = t.termprop_int("vte.progress.hint");
    let value = t.termprop_uint("vte.progress.value");
    bar.remove_css_class("error");
    bar.remove_css_class("paused");
    match (hint, value) {
        (Some(3), _) => {
            bar.set_visible(true);
            bar.pulse();
        }
        (h, Some(val)) => {
            let h = h.unwrap_or(1);
            if h == 2 {
                bar.add_css_class("error");
            } else if h == 4 {
                bar.add_css_class("paused");
            }
            bar.set_fraction(val.min(100) as f64 / 100.0);
            bar.set_visible(true);
        }
        (Some(2), None) => {
            bar.add_css_class("error");
            bar.set_fraction(1.0);
            bar.set_visible(true);
        }
        (Some(4), None) => {
            bar.add_css_class("paused");
            bar.set_visible(true);
        }
        _ => {
            bar.set_visible(false);
        }
    }
}

/// `org.gnome.desktop.interface` settings when the schema exists on this host.
pub fn system_monospace_settings() -> Option<gio::Settings> {
    let source = gio::SettingsSchemaSource::default()?;
    source.lookup("org.gnome.desktop.interface", true)?;
    Some(gio::Settings::new("org.gnome.desktop.interface"))
}

/// Apply the desktop's monospace font (`monospace-font-name`) to `t`.
pub fn apply_system_font(settings: Option<&gio::Settings>, t: &vte4::Terminal) {
    let Some(s) = settings else { return };
    let name = s.string("monospace-font-name");
    let name = name.trim();
    if name.is_empty() {
        return;
    }
    let desc = pango::FontDescription::from_string(name);
    t.set_font(Some(&desc));
}
