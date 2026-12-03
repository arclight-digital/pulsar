//! The window: an Adw.ApplicationWindow with a search field, the list and
//! the footer, as the original built it (window_class() in
//! scripts/pulsar-menu): the same widgets in the same order, with the same
//! properties, CSS classes, signals and calls, and the same Scrub widget for
//! a chosen row's long name.

use crate::sys::{self, Sparql, Statement};
use adw::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, gio, glib, graphene, gsk, pango};
use pulsar_menu::currency::{self, load_rates};
use pulsar_menu::pyjson::{self, Py};
use pulsar_menu::{self as pm, Env, InfoValue, Item};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

// ---------------------------------------------------------------------------
// Scrub: a title that, while its row is chosen, slides along to show the
// rest of a name too long to fit, holds there, and slides back. Asks for no
// width of its own, so a long name never widens the menu.
// ---------------------------------------------------------------------------

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Scrub {
        pub label: RefCell<Option<gtk::Label>>,
        pub offset: Cell<f64>,
        pub anim: RefCell<Option<adw::TimedAnimation>>,
        pub timer: RefCell<Option<glib::SourceId>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Scrub {
        const NAME: &'static str = "PulsarMenuScrub";
        type Type = super::Scrub;
        type ParentType = gtk::Widget;
    }

    impl ObjectImpl for Scrub {
        fn dispose(&self) {
            self.obj().stop();
            if let Some(l) = self.label.take() {
                l.unparent();
            }
        }
    }

    impl WidgetImpl for Scrub {
        fn measure(&self, orientation: gtk::Orientation, _for_size: i32) -> (i32, i32, i32, i32) {
            let Some(label) = self.label.borrow().clone() else { return (0, 0, -1, -1) };
            let m = label.measure(orientation, -1);
            if orientation == gtk::Orientation::Horizontal {
                return (0, 0, -1, -1);
            }
            m
        }

        fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
            let Some(label) = self.label.borrow().clone() else { return };
            let mut w = width;
            if label.ellipsize() == pango::EllipsizeMode::None {
                w = width.max(label.measure(gtk::Orientation::Horizontal, -1).1);
            }
            let t = gsk::Transform::new().translate(&graphene::Point::new(-self.offset.get() as f32, 0.0));
            label.allocate(w, height, baseline, Some(t));
        }
    }
}

glib::wrapper! {
    pub struct Scrub(ObjectSubclass<imp::Scrub>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Scrub {
    pub fn new(label: &gtk::Label) -> Scrub {
        let s: Scrub = glib::Object::builder().property("hexpand", true).property("overflow", gtk::Overflow::Hidden).build();
        label.set_parent(&s);
        s.imp().label.replace(Some(label.clone()));
        s.imp().offset.set(0.0);
        s
    }

    fn label(&self) -> Option<gtk::Label> {
        self.imp().label.borrow().clone()
    }

    fn move_to(&self, value: f64) {
        self.imp().offset.set(value);
        self.queue_allocate();
    }

    fn later(&self, ms: u32, then: impl FnOnce(&Scrub) + 'static) {
        let weak = self.downgrade();
        let id = glib::timeout_add_local_once(std::time::Duration::from_millis(ms as u64), move || {
            if let Some(s) = weak.upgrade() {
                // fired: nothing to remove any more
                s.imp().timer.replace(None);
                then(&s);
            }
        });
        self.imp().timer.replace(Some(id));
    }

    fn slide(&self, to: f64, ms: u32, then: impl Fn(&Scrub) + 'static, easing: adw::Easing) {
        let weak = self.downgrade();
        let target = adw::CallbackAnimationTarget::new(move |v| {
            if let Some(s) = weak.upgrade() {
                s.move_to(v);
            }
        });
        let anim = adw::TimedAnimation::new(self, self.imp().offset.get(), to, ms, target);
        anim.set_easing(easing);
        let weak = self.downgrade();
        anim.connect_done(move |_| {
            if let Some(s) = weak.upgrade() {
                then(&s);
            }
        });
        self.imp().anim.replace(Some(anim.clone()));
        anim.play();
    }

    /// After a moment on the row: slide to the end, hold, slide back.
    pub fn start(&self, delay: u32) {
        self.stop();
        self.later(delay, |s| s.go());
    }

    fn go(&self) {
        let Some(label) = self.label() else { return };
        label.set_ellipsize(pango::EllipsizeMode::None);
        let full = label.measure(gtk::Orientation::Horizontal, -1).1;
        let over = full - self.width();
        if over <= 1 {
            label.set_ellipsize(pango::EllipsizeMode::End);
            return;
        }
        // along at an even pace (an eased end crawls for the last stretch),
        // back with a quick ease
        self.slide(
            over as f64,
            pm::scrub_ms(over).clamp(1, u32::MAX as i64) as u32,
            |s| {
                s.later(pm::SCRUB_HOLD_MS, |s| s.slide(0.0, pm::SCRUB_BACK_MS, |s| s.stop(), adw::Easing::EaseOutCubic))
            },
            adw::Easing::Linear,
        );
    }

    pub fn stop(&self) {
        let imp = self.imp();
        if let Some(id) = imp.timer.take() {
            id.remove();
        }
        if let Some(a) = imp.anim.take() {
            a.reset();
        }
        imp.offset.set(0.0);
        if let Some(l) = self.label() {
            l.set_ellipsize(pango::EllipsizeMode::End);
        }
        self.queue_allocate();
    }
}

// ---------------------------------------------------------------------------
// The menu
// ---------------------------------------------------------------------------

/// What a row runs in place of argv: an app, or a file's default app.
#[derive(Clone)]
pub enum Launch {
    App(gio::AppInfo),
    Uri(String),
}

/// What an item has that the library's does not: GIO's own objects.
#[derive(Clone, Default)]
pub struct Gui {
    pub gicon: Option<gio::Icon>,
    pub launch: Option<Launch>,
}

pub struct Row {
    pub row: gtk::ListBoxRow,
    pub item: RefCell<Item>,
    pub gui: Gui,
    pub icon: gtk::Image,
    pub title: gtk::Label,
    pub sub: gtk::Label,
    pub accel: gtk::Label,
    pub scrub: Scrub,
}

pub struct Menu {
    pub env: Env,
    pub win: adw::ApplicationWindow,
    pub entry: gtk::SearchEntry,
    pub list: gtk::ListBox,
    pub scroll: gtk::ScrolledWindow,
    pub folder_hint: gtk::Box,
    pub empty_title: gtk::Label,
    pub empty_hint: gtk::Label,
    pub fade_in: adw::TimedAnimation,
    rows: RefCell<Vec<Rc<Row>>>,
    pub query: RefCell<String>,
    fetching: Cell<bool>,
    rates_failed: Cell<bool>,
    home: String,
    own: Vec<String>,
    files: RefCell<Option<Statement>>,
    files_off: RefCell<Option<String>>,
    file_cancel: RefCell<Option<gio::Cancellable>>,
    was_active: Cell<bool>,
    leaving: Cell<bool>,
    scrubbing: RefCell<Option<Rc<Row>>>,
}

thread_local! {
    /// The open menu, for what comes back from other threads (the rates).
    static MENU: RefCell<Option<Rc<Menu>>> = const { RefCell::new(None) };
}

static SPARQL: std::sync::OnceLock<Result<Sparql, String>> = std::sync::OnceLock::new();

fn hint(b: &gtk::Box, keys: &[&str], what: &str) {
    for k in keys {
        let lab = gtk::Label::new(Some(k));
        lab.add_css_class("key");
        b.append(&lab);
    }
    b.append(&gtk::Label::builder().label(what).margin_end(14).build());
}

/// os.path.realpath, not strict: links resolved as far as the path exists.
pub fn realpath(p: &str) -> String {
    let abs = if p.starts_with('/') {
        p.to_string()
    } else {
        let cwd = std::env::current_dir().map(|c| c.to_string_lossy().into_owned()).unwrap_or_default();
        format!("{cwd}/{p}")
    };
    let mut todo: Vec<String> = abs.split('/').rev().filter(|c| !c.is_empty()).map(str::to_string).collect();
    let mut out = String::new();
    let mut links = 0;
    while let Some(c) = todo.pop() {
        match c.as_str() {
            "." => continue,
            ".." => {
                if let Some(i) = out.rfind('/') {
                    out.truncate(i);
                }
                continue;
            }
            _ => {}
        }
        let cand = format!("{out}/{c}");
        match std::fs::read_link(&cand) {
            Ok(target) if links < 40 => {
                links += 1;
                let t = target.to_string_lossy().into_owned();
                if t.starts_with('/') {
                    out.clear();
                }
                for part in t.split('/').rev().filter(|x| !x.is_empty()) {
                    todo.push(part.to_string());
                }
            }
            _ => out = cand,
        }
    }
    if out.is_empty() {
        "/".into()
    } else {
        out
    }
}

/// os.path.expanduser("~")
fn home_dir() -> String {
    match std::env::var_os("HOME") {
        Some(h) => {
            let h = h.to_string_lossy().trim_end_matches('/').to_string();
            if h.is_empty() {
                "/".into()
            } else {
                h
            }
        }
        None => glib::home_dir().to_string_lossy().into_owned(),
    }
}

fn settings(schema: &str, path: Option<&str>) -> Option<gio::Settings> {
    // a schema that isn't installed: nothing to honor (GLib would abort)
    let source = gio::SettingsSchemaSource::default()?;
    source.lookup(schema, true)?;
    Some(match path {
        Some(p) => gio::Settings::with_path(schema, p),
        None => gio::Settings::new(schema),
    })
}

impl Menu {
    pub fn new(app: &adw::Application, env: Env) -> Rc<Menu> {
        let win = adw::ApplicationWindow::builder()
            .application(app)
            .title("Pulsar Commands")
            .resizable(false)
            .default_width(620)
            .default_height(520)
            .build();
        win.add_css_class("pulsar-menu");
        // no ground of its own: the Shell gives this window the glass and
        // light of its menus, or with glass off the theme's popover
        // (glass.js, Glass._trackCommandMenu), and the window's .background
        // would lie over them. Unless pulsar-theme is not running (switched
        // off, failed): then nothing else would, and it keeps its own. Asked
        // once, without waiting; until the answer the menu is fading in from
        // nothing either way.
        win.remove_css_class("background");
        match app.dbus_connection() {
            None => win.add_css_class("background"),
            Some(bus) => {
                let w = win.downgrade();
                // the Shell's own, not org.gnome.Shell.Extensions (a service of
                // its own, started to answer)
                bus.call(
                    Some("org.gnome.Shell"),
                    "/org/gnome/Shell",
                    "org.gnome.Shell.Extensions",
                    "GetExtensionInfo",
                    Some(&(pm::THEME_EXTENSION,).to_variant()),
                    Some(glib::VariantTy::new("(a{sv})").expect("type")),
                    gio::DBusCallFlags::NO_AUTO_START,
                    2000,
                    None::<&gio::Cancellable>,
                    move |res| {
                        let info = res.ok().map(|v| unpack_info(&v.child_value(0)));
                        if !pm::shell_grounds(info.as_deref()) {
                            if let Some(w) = w.upgrade() {
                                w.add_css_class("background");
                            }
                        }
                    },
                );
            }
        }
        let css = gtk::CssProvider::new();
        css.load_from_string(pm::CSS);
        gtk::style_context_add_provider_for_display(&WidgetExt::display(&win), &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
        let b = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let entry = gtk::SearchEntry::builder()
            .placeholder_text("Search apps, files and Pulsar actions")
            .hexpand(true)
            .margin_top(10)
            .margin_bottom(8)
            .margin_start(14)
            .margin_end(14)
            .build();
        entry.add_css_class("search");
        b.append(&entry);
        b.append(&gtk::Box::builder().css_classes(["spectrum"]).build());
        let list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::Browse).margin_top(2).margin_bottom(8).build();
        // what an empty list says, rather than nothing at all
        let empty = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(8)
            .css_classes(["empty"])
            .valign(gtk::Align::Center)
            .build();
        empty.append(&gtk::Image::builder().icon_name("system-search-symbolic").pixel_size(32).build());
        let empty_title =
            gtk::Label::builder().css_classes(["empty-title"]).wrap(true).justify(gtk::Justification::Center).build();
        let empty_hint =
            gtk::Label::builder().css_classes(["dim-label", "caption"]).wrap(true).justify(gtk::Justification::Center).build();
        empty.append(&empty_title);
        empty.append(&empty_hint);
        list.set_placeholder(Some(&empty));
        let scroll = gtk::ScrolledWindow::builder().vexpand(true).hscrollbar_policy(gtk::PolicyType::Never).build();
        scroll.set_child(Some(&list));
        b.append(&scroll);
        let foot = gtk::Box::builder().css_classes(["footer"]).spacing(5).build();
        hint(&foot, &["\u{2191}", "\u{2193}"], "choose");
        hint(&foot, &["\u{21b5}"], "run");
        // only while a file is chosen
        let folder_hint = gtk::Box::builder().spacing(5).visible(false).build();
        hint(&folder_hint, &["Ctrl", "\u{21b5}"], "show in folder");
        foot.append(&folder_hint);
        hint(&foot, &["Esc"], "close");
        b.append(&foot);
        // a quick fade in, so it arrives rather than appears. Opacity, not a
        // Gtk.Revealer: a revealer hides its child until the fade starts, so
        // the search field could not take the focus and the first keys were lost
        b.set_opacity(0.0);
        win.set_content(Some(&b));
        let fade_in = adw::TimedAnimation::new(&b, 0.0, 1.0, 160, adw::PropertyAnimationTarget::new(&b, "opacity"));
        let home = realpath(&home_dir());
        let own: Vec<String> = [
            glib::UserDirectory::Desktop,
            glib::UserDirectory::Documents,
            glib::UserDirectory::Downloads,
            glib::UserDirectory::Music,
            glib::UserDirectory::Pictures,
            glib::UserDirectory::Videos,
            glib::UserDirectory::PublicShare,
            glib::UserDirectory::Templates,
        ]
        .into_iter()
        .filter_map(glib::user_special_dir)
        .map(|d| d.to_string_lossy().into_owned())
        .filter(|d| !d.is_empty() && realpath(d) != home)
        .collect();
        let menu = Rc::new(Menu {
            env,
            win: win.clone(),
            entry: entry.clone(),
            list: list.clone(),
            scroll,
            folder_hint,
            empty_title,
            empty_hint,
            fade_in,
            rows: RefCell::new(Vec::new()),
            query: RefCell::new(String::new()),
            fetching: Cell::new(false),
            rates_failed: Cell::new(false),
            home,
            own,
            files: RefCell::new(None),
            files_off: RefCell::new(None),
            file_cancel: RefCell::new(None),
            was_active: Cell::new(false),
            leaving: Cell::new(false),
            scrubbing: RefCell::new(None),
        });
        MENU.with(|m| m.replace(Some(menu.clone())));
        let weak = Rc::downgrade(&menu);
        let w = weak.clone();
        list.set_filter_func(move |row| w.upgrade().is_some_and(|m| m.filter(row)));
        let w = weak.clone();
        list.set_header_func(move |row, before| {
            if let Some(m) = w.upgrade() {
                m.header(row, before);
            }
        });
        let w = weak.clone();
        list.connect_row_selected(move |_, _| {
            if let Some(m) = w.upgrade() {
                m.footer();
            }
        });
        let w = weak.clone();
        list.connect_row_activated(move |_, row| {
            if let Some(m) = w.upgrade() {
                if let Some(r) = m.data(row) {
                    m.run(&r);
                }
            }
        });
        let fade = menu.fade_in.clone();
        win.connect_map(move |_| fade.play());
        // type as soon as it opens
        GtkWindowExt::set_focus(&win, Some(&entry));
        let mut calc = Item::calc_item();
        let w = weak.clone();
        if let Some(c) = calc.calc_state() {
            c.want_rates = Some(Rc::new(move || {
                if let Some(m) = w.upgrade() {
                    m.fetch_rates();
                }
            }));
        }
        menu.add(calc, Gui::default(), -1);
        for it in pm::base_items(&menu.env) {
            menu.add(it, Gui::default(), -1);
        }
        let w = weak.clone();
        entry.connect_search_changed(move |_| {
            if let Some(m) = w.upgrade() {
                m.changed();
            }
        });
        let w = weak.clone();
        entry.connect_activate(move |_| {
            if let Some(m) = w.upgrade() {
                m.activate_selected();
            }
        });
        let w = weak.clone();
        entry.connect_stop_search(move |_| {
            if let Some(m) = w.upgrade() {
                m.win.close();
            }
        });
        let keys = gtk::EventControllerKey::new();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let w = weak.clone();
        keys.connect_key_pressed(move |_, keyval, _code, state| match w.upgrade() {
            Some(m) => m.key(keyval, state),
            None => glib::Propagation::Proceed,
        });
        win.add_controller(keys);
        let w = weak.clone();
        win.connect_is_active_notify(move |_| {
            if let Some(m) = w.upgrade() {
                m.active();
            }
        });
        menu.select_first();
        menu.load_accels();
        // the slow ones after the window is up
        let w = weak.clone();
        menu.run_async(&[menu.env.cli.clone(), "agent".into(), "sessions".into(), "--json".into()], move |out| {
            if let Some(m) = w.upgrade() {
                m.got_sessions(&out);
            }
        });
        let w = weak;
        menu.run_async(&[menu.env.cli.clone(), "agent".into(), "default".into()], move |out| {
            if let Some(m) = w.upgrade() {
                m.got_agent(&out);
            }
        });
        menu
    }

    fn data(&self, row: &gtk::ListBoxRow) -> Option<Rc<Row>> {
        self.rows.borrow().iter().find(|r| &r.row == row).cloned()
    }

    fn matches(&self, r: &Row) -> bool {
        let q = self.query.borrow().clone();
        r.item.borrow_mut().matches(&q)
    }

    pub fn add(&self, it: Item, gui: Gui, position: i32) {
        let row = gtk::ListBoxRow::new();
        let h = gtk::Box::builder().spacing(12).margin_top(7).margin_bottom(7).margin_start(8).margin_end(10).build();
        let icon = if it.full_color {
            let mut b = gtk::Image::builder();
            if let Some(g) = &gui.gicon {
                b = b.gicon(g);
            }
            b.pixel_size(32).css_classes(["app-icon"]).build()
        } else if let Some(g) = &gui.gicon {
            gtk::Image::builder().gicon(g).pixel_size(16).css_classes(["tile"]).build()
        } else {
            gtk::Image::builder().icon_name(it.icon.as_str()).pixel_size(16).css_classes(["tile"]).build()
        };
        icon.set_valign(gtk::Align::Center);
        h.append(&icon);
        let v = gtk::Box::builder().orientation(gtk::Orientation::Vertical).hexpand(true).valign(gtk::Align::Center).build();
        // the window keeps its width: a long name is cut short, never the
        // reason the menu grows (a non-resizable window takes its rows'
        // natural width, so they are given none of their own)
        let mut classes = vec!["item-title"];
        if it.key == "calc" {
            classes.push("answer");
        }
        let title = gtk::Label::builder()
            .label(it.title.as_str())
            .xalign(0.0)
            .selectable(false)
            .max_width_chars(1)
            .ellipsize(pango::EllipsizeMode::End)
            .css_classes(classes)
            .build();
        let scrub = Scrub::new(&title);
        v.append(&scrub);
        // a file's folder loses its middle: its first and last folders say where
        let sub = gtk::Label::builder()
            .label(it.subtitle.as_str())
            .xalign(0.0)
            .max_width_chars(1)
            .ellipsize(if it.reveal.is_some() { pango::EllipsizeMode::Middle } else { pango::EllipsizeMode::End })
            .build();
        sub.add_css_class("dim-label");
        sub.add_css_class("caption");
        v.append(&sub);
        h.append(&v);
        let accel = gtk::Label::builder().label(it.accel.as_str()).css_classes(["accel", "dim-label"]).build();
        h.append(&accel);
        row.set_child(Some(&h));
        let r = Rc::new(Row { row: row.clone(), item: RefCell::new(it), gui, icon, title, sub, accel, scrub });
        self.rows.borrow_mut().push(r);
        self.list.insert(&row, position);
    }

    fn filter(&self, row: &gtk::ListBoxRow) -> bool {
        self.data(row).is_some_and(|r| self.matches(&r))
    }

    fn header(&self, row: &gtk::ListBoxRow, before: Option<&gtk::ListBoxRow>) {
        let Some(r) = self.data(row) else { return };
        let group = r.item.borrow().group.clone();
        // a group's name over its first row that is showing
        if group.is_empty() {
            row.set_header(None::<&gtk::Widget>);
        } else if before.and_then(|b| self.data(b)).is_some_and(|b| b.item.borrow().group == group) {
            row.set_header(None::<&gtk::Widget>);
        } else if row.header().and_then(|h| h.downcast::<gtk::Label>().ok()).is_none_or(|l| l.label() != group) {
            row.set_header(Some(&gtk::Label::builder().label(group.as_str()).xalign(0.0).css_classes(["group"]).build()));
        }
    }

    fn fetch_rates(&self) {
        if self.fetching.get() || self.rates_failed.get() {
            return;
        }
        self.fetching.set(true);
        let env = self.env.rates.clone();
        std::thread::spawn(move || {
            currency::fetch_then(
                || load_rates(&env, None, true),
                |got| {
                    glib::idle_add_once(move || {
                        if let Some(m) = MENU.with(|m| m.borrow().clone()) {
                            m.got_rates(got);
                        }
                    });
                },
                &mut std::io::stderr(),
            );
        });
    }

    fn calc_row(&self) -> Option<Rc<Row>> {
        let row = self.list.row_at_index(0)?;
        self.data(&row)
    }

    fn got_rates(&self, rates: Option<Py>) {
        // the answer row only: the apps and files found are still the ones
        self.fetching.set(false);
        self.rates_failed.set(rates.is_none());
        if let Some(r) = self.rows.borrow().iter().find(|r| r.item.borrow().key == "calc") {
            if let Some(c) = r.item.borrow_mut().calc_state() {
                c.rates_failed = rates.is_none();
                c.rates = rates;
            }
        }
        self.answer_row();
        self.list.invalidate_filter();
        self.list.invalidate_headers();
        let sel = self.list.selected_row().and_then(|r| self.data(&r));
        if sel.is_none_or(|r| !self.matches(&r)) {
            self.select_first();
        }
    }

    fn answer_row(&self) {
        let Some(r) = self.calc_row() else { return };
        if self.matches(&r) {
            let (t, s, i) = {
                let it = r.item.borrow();
                (it.title.clone(), it.subtitle.clone(), it.icon.clone())
            };
            r.title.set_label(&t);
            r.sub.set_label(&s);
            r.icon.set_icon_name(Some(&i));
        }
    }

    pub fn changed(&self) {
        let q = self.entry.text().to_string();
        self.query.replace(q.clone());
        self.answer_row();
        // rows from the last search go; apps come straight after the answer
        let rows = self.all_rows();
        let found = self.apps(&q);
        let mut guis: HashMap<String, Gui> = found.iter().map(|(it, g)| (it.key.clone(), g.clone())).collect();
        let (gone, new) = {
            let items: Vec<std::cell::Ref<Item>> = rows.iter().map(|r| r.item.borrow()).collect();
            let refs: Vec<&Item> = items.iter().map(|r| &**r).collect();
            pm::found_changes(&refs, &q, found.into_iter().map(|(it, _)| it).collect())
        };
        for i in gone {
            self.remove(&rows[i]);
        }
        for (n, it) in new.into_iter().enumerate() {
            let gui = guis.remove(&it.key).unwrap_or_default();
            self.add(it, gui, 1 + n as i32);
        }
        self.search_files(&q);
        let (t, h) = pm::nothing_found(&q);
        self.empty_title.set_label(&t);
        self.empty_hint.set_label(&h);
        self.list.invalidate_filter();
        self.list.invalidate_headers();
        self.select_first();
    }

    fn remove(&self, r: &Rc<Row>) {
        self.list.remove(&r.row);
        self.rows.borrow_mut().retain(|x| !Rc::ptr_eq(x, r));
    }

    fn visible_rows(&self) -> Vec<Rc<Row>> {
        self.all_rows().into_iter().filter(|r| self.matches(r)).collect()
    }

    pub fn select_first(&self) {
        let rows = self.visible_rows();
        self.list.select_row(rows.first().map(|r| &r.row));
    }

    pub fn move_by(&self, step: i32) {
        let rows = self.visible_rows();
        if rows.is_empty() {
            return;
        }
        let cur = self.list.selected_row();
        let i = rows.iter().position(|r| Some(&r.row) == cur.as_ref()).map_or(-1, |i| i as i64);
        let at = (i + step as i64).clamp(0, rows.len() as i64 - 1) as usize;
        let row = &rows[at].row;
        self.list.select_row(Some(row));
        // keep it in view; focus stays in the search field
        let adj = self.scroll.vadjustment();
        if let Some(b) = row.compute_bounds(&self.list) {
            let (top, bottom) = (b.y() as f64, (b.y() + b.height()) as f64);
            if top < adj.value() {
                adj.set_value(top);
            } else if bottom > adj.value() + adj.page_size() {
                adj.set_value(bottom - adj.page_size());
            }
        }
    }

    pub fn key(&self, keyval: gdk::Key, state: gdk::ModifierType) -> glib::Propagation {
        if keyval == gdk::Key::Escape {
            self.win.close();
            return glib::Propagation::Stop;
        }
        if keyval == gdk::Key::Down || keyval == gdk::Key::Tab {
            self.move_by(1);
            return glib::Propagation::Stop;
        }
        if keyval == gdk::Key::Up || keyval == gdk::Key::ISO_Left_Tab {
            self.move_by(-1);
            return glib::Propagation::Stop;
        }
        if keyval == gdk::Key::Return || keyval == gdk::Key::KP_Enter {
            let row = self.list.selected_row().and_then(|r| self.data(&r));
            if state.contains(gdk::ModifierType::CONTROL_MASK) {
                if let Some(r) = &row {
                    let reveal = r.item.borrow().reveal.clone();
                    if let Some(uri) = reveal {
                        if self.matches(r) {
                            self.show_in_folder(&uri);
                            return glib::Propagation::Stop;
                        }
                    }
                }
            }
            self.activate_selected();
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    }

    pub fn activate_selected(&self) {
        let Some(r) = self.list.selected_row().and_then(|r| self.data(&r)) else { return };
        if self.matches(&r) {
            self.run(&r);
        }
    }

    fn active(&self) {
        // clicked away: close, as a menu does (not while it is hiding to
        // start a screen reader: closing would end the app first)
        if self.leaving.get() {
            return;
        }
        if self.win.is_active() {
            self.was_active.set(true);
        } else if self.was_active.get() {
            self.win.close();
        }
    }

    fn run(&self, r: &Rc<Row>) {
        let key = r.item.borrow().key.clone();
        if let Some(launch) = &r.gui.launch {
            let ctx = WidgetExt::display(&self.win).app_launch_context();
            let res = match launch {
                Launch::App(a) => a.launch(&[], Some(&ctx)),
                Launch::Uri(u) => gio::AppInfo::launch_default_for_uri(u, Some(&ctx)),
            };
            if let Err(e) = res {
                eprintln!("pulsar-menu: {key}: {}", e.message());
            }
            self.win.close();
            return;
        }
        let (argv, settle, bad) = {
            let it = r.item.borrow();
            (it.argv.clone(), it.settle, it.argv_type_error)
        };
        if argv.is_empty() {
            return; // the answer row while there is no answer yet
        }
        if let Some(t) = bad {
            // what Popen raised, out of the handler: the window stays
            eprintln!("TypeError: expected str, bytes or os.PathLike object, not {t}");
            return;
        }
        if settle {
            // hidden, not closed: the app lives until the reader has started
            self.leaving.set(true);
            self.win.set_visible(false);
            let me = MENU.with(|m| m.borrow().clone());
            glib::timeout_add_local_once(std::time::Duration::from_millis(pm::SETTLE_MS as u64), move || {
                if let Some(m) = me {
                    m.start(&key, &argv);
                }
            });
            return;
        }
        self.start(&key, &argv);
    }

    fn start(&self, key: &str, argv: &[String]) {
        match crate::run::run_detached(argv) {
            Ok(()) => {}
            Err(e) if e == "embedded null byte" => {
                // a ValueError, which the original did not catch
                eprintln!("ValueError: embedded null byte");
                return;
            }
            Err(e) => eprintln!("pulsar-menu: {key}: {e}"),
        }
        self.win.close();
    }

    fn run_async(&self, argv: &[String], done: impl FnOnce(String) + 'static) {
        let args: Vec<&std::ffi::OsStr> = argv.iter().map(std::ffi::OsStr::new).collect();
        let Ok(p) = gio::Subprocess::newv(&args, gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_SILENCE)
        else {
            return;
        };
        let proc = p.clone();
        p.communicate_utf8_async(None, None::<&gio::Cancellable>, move |res| {
            let Ok((out, _)) = res else { return };
            if proc.is_successful() {
                done(out.map(|s| s.to_string()).unwrap_or_default());
            }
        });
    }

    fn got_sessions(&self, out: &str) {
        let items = match pyjson::loads_str(out) {
            Err(pyjson::JsonError::Value(_)) => return,
            Err(pyjson::JsonError::Recursion(m)) => {
                eprintln!("RecursionError: {m}");
                return;
            }
            Ok(v) => match pm::session_items(&v, &self.env) {
                Ok(items) => items,
                Err(e) if matches!(e.kind, "ValueError" | "TypeError" | "KeyError") => return,
                Err(e) => {
                    // not caught there: the line its traceback ended with
                    eprintln!("{}: {}", e.kind, e.msg);
                    return;
                }
            },
        };
        // after "Agent sessions", wherever the rows are now
        let rows = self.all_rows();
        let Some(at) = rows.iter().position(|r| r.item.borrow().key == "sessions") else { return };
        for (n, it) in items.into_iter().enumerate() {
            self.add(it, Gui::default(), (at + 1 + n) as i32);
        }
        self.select_first();
    }

    fn got_agent(&self, out: &str) {
        let s = pm::py::strip(out);
        let name = pm::py::split(s).first().map(|x| x.to_string()).unwrap_or_default();
        if !name.is_empty() {
            let rows = self.all_rows();
            let Some(at) = rows.iter().rposition(|r| r.item.borrow().group == "Agents") else { return };
            self.add(pm::agent_item(&name, &self.env), Gui::default(), at as i32 + 1);
        }
    }

    fn footer(&self) {
        let row = self.list.selected_row().and_then(|r| self.data(&r));
        self.folder_hint.set_visible(row.as_ref().is_some_and(|r| r.item.borrow().reveal.is_some()));
        // the chosen row's name, in full, a moment after it is chosen
        let prev = self.scrubbing.borrow().clone();
        if let Some(p) = prev {
            if !row.as_ref().is_some_and(|r| Rc::ptr_eq(r, &p)) {
                p.scrub.stop();
            }
        }
        self.scrubbing.replace(row.clone());
        if let Some(r) = row {
            r.scrub.start(pm::SCRUB_DELAY_MS);
        }
    }

    fn apps(&self, query: &str) -> Vec<(Item, Gui)> {
        if pm::py::strip(query).is_empty() {
            return Vec::new();
        }
        let mut infos: HashMap<String, gio::AppInfo> = HashMap::new();
        let ids = pm::pick_apps(
            &sys::app_search(query),
            |i| {
                let Some(a) = sys::app_info(i) else { return false };
                if !a.should_show() {
                    return false;
                }
                infos.insert(i.to_string(), a);
                true
            },
            pm::APP_LIMIT,
        );
        let mut out = Vec::new();
        for i in ids {
            let Some(a) = infos.get(&i).cloned() else { continue };
            let name = a.display_name().to_string();
            let title = if name.is_empty() { a.name().to_string() } else { name };
            let sub = a
                .description()
                .map(|d| d.to_string())
                .filter(|d| !d.is_empty())
                .or_else(|| sys::generic_name(&a).filter(|g| !g.is_empty()))
                .unwrap_or_default();
            let mut it = Item::found(query, &format!("app:{i}"), &title, &sub, "Apps");
            it.full_color = true;
            let gicon = a.icon().unwrap_or_else(|| gio::ThemedIcon::new("application-x-executable").upcast());
            out.push((it, Gui { gicon: Some(gicon), launch: Some(Launch::App(a)) }));
        }
        out
    }

    /// The index's prepared search, or None (and why) when there is none.
    fn file_search(&self) -> bool {
        if self.files.borrow().is_some() || self.files_off.borrow().is_some() {
            return self.files.borrow().is_some();
        }
        if let Some(s) = settings("org.gnome.desktop.search-providers", None) {
            let disabled: Vec<String> = s.strv("disabled").iter().map(|x| x.to_string()).collect();
            if !pm::files_allowed(s.boolean("disable-external"), &disabled) {
                self.files_off.replace(Some("off in Settings".into()));
                return false;
            }
        }
        let lib = SPARQL.get_or_init(Sparql::open);
        match lib {
            Err(why) => {
                self.files_off.replace(Some(why.clone()));
                eprintln!("pulsar-menu: no file search: {why}");
            }
            Ok(lib) => match lib.statement("org.freedesktop.LocalSearch3", pm::FILES_QUERY) {
                Ok(st) => {
                    self.files.replace(Some(st));
                }
                Err(e) => {
                    let why = sys::gerror_text(&e);
                    eprintln!("pulsar-menu: no file search: {why}");
                    self.files_off.replace(Some(why));
                }
            },
        }
        self.files.borrow().is_some()
    }

    fn search_files(&self, query: &str) {
        if let Some(c) = self.file_cancel.take() {
            c.cancel();
        }
        let terms = pm::file_terms(query);
        if terms.is_empty() || !self.file_search() {
            return;
        }
        let cancel = gio::Cancellable::new();
        self.file_cancel.replace(Some(cancel.clone()));
        let files = self.files.borrow();
        let Some(stmt) = files.as_ref() else { return };
        stmt.bind_string("terms", &terms);
        let q = query.to_string();
        let c2 = cancel.clone();
        stmt.execute_async(
            &cancel,
            Box::new(move |got| {
                let Ok(found) = got else { return }; // cancelled: a newer search is on its way
                let Some(m) = MENU.with(|m| m.borrow().clone()) else { return };
                let rows: Vec<pm::FileRow> = found
                    .into_iter()
                    .filter_map(|(url, rank, modified)| {
                        let path = gio::File::for_uri(&url?).path()?;
                        Some((path.to_string_lossy().into_owned(), rank, modified))
                    })
                    .collect();
                if c2.is_cancelled() || q != *m.query.borrow() {
                    return;
                }
                m.file_cancel.replace(None);
                let paths = pm::rank_files(&rows, &q, &m.home, &m.own, pm::FILE_LIMIT);
                m.got_files(&q, &paths);
            }),
        );
    }

    fn got_files(&self, query: &str, paths: &[String]) {
        let mut found = Vec::new();
        let mut guis: HashMap<String, Gui> = HashMap::new();
        for path in paths {
            let f = gio::File::for_path(path);
            let Ok(info) = f.query_info(
                "standard::display-name,standard::symbolic-icon",
                gio::FileQueryInfoFlags::NONE,
                None::<&gio::Cancellable>,
            ) else {
                continue; // gone since it was indexed
            };
            let mut it =
                Item::found(query, &format!("file:{path}"), &info.display_name(), &pm::where_(path, &self.home), "Files");
            let uri = f.uri().to_string();
            it.reveal = Some(uri.clone());
            guis.insert(it.key.clone(), Gui { gicon: info.symbolic_icon(), launch: Some(Launch::Uri(uri)) });
            found.push(it);
        }
        // the same search again (the same words typed back) adds none twice
        let rows = self.all_rows();
        let new = {
            let items: Vec<std::cell::Ref<Item>> = rows.iter().map(|r| r.item.borrow()).collect();
            let refs: Vec<&Item> = items.iter().map(|r| &**r).collect();
            pm::found_changes(&refs, query, found).1
        };
        for it in new {
            let gui = guis.remove(&it.key).unwrap_or_default();
            self.add(it, gui, -1);
        }
        self.list.invalidate_headers();
        // the first row only if nothing was chosen: files arrive while you type
        let sel = self.list.selected_row().and_then(|r| self.data(&r));
        if sel.is_none_or(|r| !self.matches(&r)) {
            self.select_first();
        }
    }

    fn show_in_folder(&self, uri: &str) {
        let res = gio::bus_get_sync(gio::BusType::Session, None::<&gio::Cancellable>).and_then(|bus| {
            bus.call_sync(
                Some("org.freedesktop.FileManager1"),
                "/org/freedesktop/FileManager1",
                "org.freedesktop.FileManager1",
                "ShowItems",
                Some(&(vec![uri.to_string()], "").to_variant()),
                None,
                gio::DBusCallFlags::NONE,
                3000,
                None::<&gio::Cancellable>,
            )
        });
        if let Err(e) = res {
            eprintln!("pulsar-menu: show in folder: {}", e.message());
        }
        self.win.close();
    }

    pub fn all_rows(&self) -> Vec<Rc<Row>> {
        let mut out = Vec::new();
        let mut i = 0;
        while let Some(row) = self.list.row_at_index(i) {
            if let Some(r) = self.data(&row) {
                out.push(r);
            }
            i += 1;
        }
        out
    }

    fn load_accels(&self) {
        for r in self.all_rows() {
            let (sid, argv0) = {
                let it = r.item.borrow();
                (pm::shortcut_id(&it.key), it.argv.first().cloned().unwrap_or_default())
            };
            let Some(sid) = sid else { continue };
            let path = format!("/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/{sid}/");
            let Some(s) = settings("org.gnome.settings-daemon.plugins.media-keys.custom-keybinding", Some(&path)) else {
                continue;
            };
            let binding = s.string("binding").to_string();
            if s.string("command").starts_with(&argv0) && !binding.is_empty() {
                r.accel.set_label(&pm::accel_label(&binding));
            }
        }
    }
}

/// The Shell's a{sv}, unpacked as far as shell_grounds looks.
fn unpack_info(v: &glib::Variant) -> Vec<(String, InfoValue)> {
    let mut out = Vec::new();
    for i in 0..v.n_children() {
        let e = v.child_value(i);
        let k = e.child_value(0).str().unwrap_or_default().to_string();
        let mut val = e.child_value(1);
        while val.type_() == glib::VariantTy::VARIANT {
            let Some(inner) = val.as_variant() else { break };
            val = inner;
        }
        let iv = if let Some(d) = val.get::<f64>() {
            InfoValue::Number(d)
        } else if let Some(b) = val.get::<bool>() {
            InfoValue::Bool(b)
        } else if let Some(n) = val.get::<i32>() {
            InfoValue::Number(n as f64)
        } else if let Some(n) = val.get::<u32>() {
            InfoValue::Number(n as f64)
        } else if let Some(n) = val.get::<i64>() {
            InfoValue::Number(n as f64)
        } else if let Some(n) = val.get::<u64>() {
            InfoValue::Number(n as f64)
        } else if let Some(n) = val.get::<i16>() {
            InfoValue::Number(n as f64)
        } else if let Some(n) = val.get::<u16>() {
            InfoValue::Number(n as f64)
        } else if let Some(n) = val.get::<u8>() {
            InfoValue::Number(n as f64)
        } else {
            InfoValue::Other
        };
        out.push((k, iv));
    }
    out
}

/// Builds the window on the shortcut, or closes it on the shortcut again.
pub fn activate(app: &adw::Application, env: &Env) {
    if let Some(w) = app.active_window() {
        // the shortcut again: close, like a toggle
        w.close();
        return;
    }
    let menu = Menu::new(app, env.clone());
    #[cfg(feature = "probe")]
    crate::probe::attach(&menu);
    menu.win.present();
}
