//! pulsar-theme-picker: pick a theme from cards; bound to a GNOME custom shortcut.
//!
//! A libadwaita window of theme cards, each dressed in its own theme (see
//! rust/pulsar-theme-cards); type to filter. Enter or a click applies
//! through `pulsar-theme set`; Escape closes. Meant to be bound to a GNOME
//! custom keybinding (see docs/theming.md).
//!
//! Where the original let a Python exception out of a GTK callback, PyGObject
//! printed its traceback and the main loop went on: here the traceback's last
//! line goes to stderr and the callback returns at the same point.
//! (Port of scripts/pulsar-theme-picker; same window, commands, files and
//! printed lines.)

mod logic;

use adw::prelude::*;
use glib::translate::ToGlibPtr;
use logic::After;
use pulsar_theme::{App, Error};
use pulsar_theme_cards::{self as cards, ThemeCard};
use std::cell::{Cell, RefCell};
use std::ffi::{OsStr, OsString};
use std::path::PathBuf;
use std::rc::Rc;

/// One card in the grid: its FlowBoxChild, the slug it applies, the card
struct Entry {
    child: gtk::FlowBoxChild,
    slug: String,
    card: ThemeCard,
}

struct Picker {
    win: adw::ApplicationWindow,
    search: gtk::SearchEntry,
    searchbar: gtk::SearchBar,
    flow: gtk::FlowBox,
    entries: RefCell<Vec<Entry>>,
    here: PathBuf,
    busy: Cell<bool>,
    closing: Cell<bool>,
    picked: Cell<Option<usize>>,
}

/// An exception PyGObject would have printed: its traceback's last line.
/// Written and let go: PyGObject's own print of it ignored a stderr that
/// can't take it, and a panic in a GTK callback would abort.
fn report(e: &Error) {
    pulsar_theme::sys::eprint(&e.line());
}

fn report_gerror(e: &glib::Error) {
    let p: *const glib::ffi::GError = e.to_glib_none().0;
    // SAFETY: p points at the live GError e holds
    let code = unsafe { (*p).code };
    pulsar_theme::sys::eprint(&logic::gerror_line(e.domain().as_str(), e.message(), code));
}

fn spawn(argv: &[OsString], flags: gio::SubprocessFlags) -> Result<gio::Subprocess, glib::Error> {
    let a: Vec<&OsStr> = argv.iter().map(OsString::as_os_str).collect();
    gio::Subprocess::newv(&a, flags)
}

impl Picker {
    /// The window, attached to the app first (as the original's
    /// super().__init__ did, so a failure later still leaves it there).
    /// Err is what reading the state or a theme raised.
    fn new(win: adw::ApplicationWindow) -> Result<Rc<Picker>, Error> {
        cards::install_css();
        let tv = adw::ToolbarView::new();
        let hb = adw::HeaderBar::new();
        hb.set_title_widget(Some(&adw::WindowTitle::new(logic::TITLE, logic::SUBTITLE)));
        tv.add_top_bar(&hb);
        let gear = gtk::Button::builder().icon_name("emblem-system-symbolic").tooltip_text("Pulsar Settings").build();
        hb.pack_end(&gear);
        // Type anywhere to filter: the search bar captures keys from the window.
        let search = gtk::SearchEntry::builder().placeholder_text("Search themes").hexpand(true).build();
        let clamp = adw::Clamp::builder().child(&search).maximum_size(420).build();
        let sb = gtk::SearchBar::builder().child(&clamp).show_close_button(false).build();
        sb.connect_entry(&search);
        sb.set_key_capture_widget(Some(&win));
        tv.add_top_bar(&sb);
        let flow = gtk::FlowBox::builder()
            .selection_mode(gtk::SelectionMode::Single)
            .max_children_per_line(2)
            .min_children_per_line(2)
            .row_spacing(22)
            .column_spacing(22)
            .margin_top(22)
            .margin_bottom(28)
            .margin_start(28)
            .margin_end(28)
            .activate_on_single_click(true)
            .homogeneous(true)
            .valign(gtk::Align::Start)
            .build();
        let p = Rc::new(Picker {
            win: win.clone(),
            search: search.clone(),
            searchbar: sb,
            flow: flow.clone(),
            entries: RefCell::new(Vec::new()),
            here: logic::here(),
            busy: Cell::new(false),
            closing: Cell::new(false),
            picked: Cell::new(None),
        });
        {
            let p2 = p.clone();
            gear.connect_clicked(move |_| p2.settings());
        }
        {
            let p2 = p.clone();
            flow.connect_child_activated(move |_, ch| {
                if let Some(i) = p2.index(ch) {
                    p2.on_pick(i);
                }
            });
        }
        {
            let p2 = Rc::downgrade(&p);
            flow.set_filter_func(move |ch| p2.upgrade().is_none_or(|p| p.index(ch).is_none_or(|i| p.matches(i))));
        }
        {
            let p2 = p.clone();
            search.connect_search_changed(move |_| p2.searched());
        }
        {
            let p2 = p.clone();
            search.connect_activate(move |_| p2.pick_first());
        }
        let cur = pulsar_theme::current_theme()?;
        let mut first = None;
        for (slug, th) in pulsar_theme::ordered_themes()? {
            let Some(th) = th else { continue };
            let current = Some(&slug) == cur.as_ref();
            let card = ThemeCard::new(&th, current, 400, None)?;
            let child = gtk::FlowBoxChild::builder().child(&card.widget).css_classes(["pt-child"]).build();
            child.set_tooltip_text(Some(&logic::tooltip(&slug)));
            if current {
                first = Some(child.clone());
            }
            // known before it joins the grid: the filter asks about it then
            p.entries.borrow_mut().push(Entry { child: child.clone(), slug, card });
            flow.append(&child);
        }
        let sc = gtk::ScrolledWindow::builder()
            .child(&flow)
            .vexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .build();
        tv.set_content(Some(&sc));
        win.set_content(Some(&tv));
        if let Some(first) = first {
            flow.select_child(&first);
            // once: grabbing focus on every idle tick would pull focus back
            // to this card
            glib::idle_add_local_once(move || {
                first.grab_focus();
            });
        }
        // test hook for tests/theme-gate: act as if this card were clicked
        if let Some(auto) = std::env::var_os("PULSAR_PICKER_AUTOPICK").filter(|a| !a.is_empty()) {
            let p2 = p.clone();
            glib::timeout_add_local_once(std::time::Duration::from_millis(2500), move || {
                let n = p2.entries.borrow().len();
                for i in 0..n {
                    let (child, hit) = {
                        let es = p2.entries.borrow();
                        (es[i].child.clone(), OsStr::new(&es[i].slug) == auto)
                    };
                    if hit {
                        p2.flow.select_child(&child);
                        p2.on_pick(i);
                    }
                }
            });
        }
        let key = gtk::EventControllerKey::new();
        key.set_propagation_phase(gtk::PropagationPhase::Capture);
        {
            let p2 = p.clone();
            key.connect_key_pressed(move |_, kv, _, _| p2.key(kv));
        }
        win.add_controller(key);
        Ok(p)
    }

    fn index(&self, ch: &gtk::FlowBoxChild) -> Option<usize> {
        self.entries.borrow().iter().position(|e| &e.child == ch)
    }

    /// Pulsar Settings, on the page with the effects.
    fn settings(&self) {
        if let Err(e) = spawn(&logic::settings_argv(&self.here), gio::SubprocessFlags::NONE) {
            pulsar_theme::sys::eprint(&format!("pulsar-theme-picker: could not open Pulsar Settings: {}", e.message()));
        }
    }

    fn in_search(&self) -> bool {
        gtk::prelude::GtkWindowExt::focus(&self.win).is_some_and(|f| f.is_ancestor(&self.search))
    }

    fn searched(&self) {
        self.flow.invalidate_filter();
        // The key capture only forwards the key that starts a search; focus
        // stays on the selected card, so the next keys went nowhere. Once a
        // search is under way, typing (and Enter) belongs to the entry.
        if !self.search.text().is_empty() && !self.in_search() {
            self.search.grab_focus();
            self.search.set_position(-1);
        }
    }

    fn matches(&self, i: usize) -> bool {
        let es = self.entries.borrow();
        let th = &es[i].card.theme;
        logic::matches(&self.search.text(), &th.name, &es[i].slug, &th.author)
    }

    fn first_visible(&self) -> Option<usize> {
        let mut w = self.flow.first_child();
        while let Some(c) = w {
            if let Some(ch) = c.downcast_ref::<gtk::FlowBoxChild>() {
                if let Some(i) = self.index(ch) {
                    if ch.is_child_visible() && self.matches(i) {
                        return Some(i);
                    }
                }
            }
            w = c.next_sibling();
        }
        None
    }

    fn child(&self, i: usize) -> gtk::FlowBoxChild {
        self.entries.borrow()[i].child.clone()
    }

    fn key(&self, kv: gtk::gdk::Key) -> glib::Propagation {
        // Down from the search steps into the filtered cards
        if kv == gtk::gdk::Key::Down && self.in_search() {
            if let Some(i) = self.first_visible() {
                let ch = self.child(i);
                self.flow.select_child(&ch);
                ch.grab_focus();
            }
            return glib::Propagation::Stop;
        }
        if kv != gtk::gdk::Key::Escape {
            return glib::Propagation::Proceed;
        }
        // Esc clears a search first, then closes
        if self.searchbar.is_search_mode() {
            self.search.set_text("");
            self.searchbar.set_search_mode(false);
            if let Some(sel) = self.flow.selected_children().first() {
                sel.grab_focus();
            }
            return glib::Propagation::Stop;
        }
        self.win.close();
        glib::Propagation::Stop
    }

    fn pick_first(self: &Rc<Self>) {
        if let Some(i) = self.first_visible() {
            self.flow.select_child(&self.child(i));
            self.on_pick(i);
        }
    }

    /// Everything slow runs off the main thread: `set` is a subprocess
    /// waited on asynchronously, and the scan for open apps (D-Bus calls,
    /// seconds on a busy session) runs on a thread of its own. The window
    /// stays responsive, and a failed switch is shown, not swallowed.
    /// One pick at a time, and none once the window is closing: a second
    /// pick in the close gap would start a `set` nobody waits for.
    fn on_pick(self: &Rc<Self>, i: usize) {
        if self.busy.get() || self.closing.get() {
            return;
        }
        self.busy.set(true);
        self.picked.set(Some(i));
        let slug = {
            let es = self.entries.borrow();
            es[i].card.set_busy(true);
            es[i].slug.clone()
        };
        self.win.set_sensitive(false);
        let proc = match spawn(
            &logic::set_argv(&self.here, &slug),
            gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_MERGE,
        ) {
            Ok(p) => p,
            Err(e) => return report_gerror(&e),
        };
        let p2 = self.clone();
        let proc2 = proc.clone();
        proc.communicate_utf8_async(None, gio::Cancellable::NONE, move |res| p2.set_done(&proc2, res, &slug));
    }

    fn set_done(self: &Rc<Self>, proc: &gio::Subprocess, res: Result<(Option<glib::GString>, Option<glib::GString>), glib::Error>, slug: &str) {
        let out = match res {
            Ok((out, _)) => out.map(String::from).unwrap_or_default(),
            Err(e) => e.message().to_string(),
        };
        if !proc.is_successful() {
            if let Some(i) = self.picked.get() {
                self.entries.borrow()[i].card.set_busy(false);
            }
            self.win.set_sensitive(true);
            self.busy.set(false);
            let d = adw::AlertDialog::new(Some("Could not apply the theme"), Some(&logic::failure_body(&out, slug)));
            d.add_response("close", "Close");
            d.present(Some(&self.win));
            return;
        }
        let (tx, rx) = futures_channel::oneshot::channel::<(Vec<App>, Vec<App>)>();
        std::thread::spawn(move || {
            let _ = tx.send(pulsar_theme::open_gtk_apps(None).unwrap_or_default());
        });
        let p2 = self.clone();
        glib::MainContext::default().spawn_local(async move {
            if let Ok((restart, manual)) = rx.await {
                p2.ask(restart, manual);
            }
        });
    }

    fn close_soon(self: &Rc<Self>, ms: u64) {
        // stays insensitive (and busy) until it is gone: nothing can be picked
        self.closing.set(true);
        self.win.set_sensitive(false);
        let win = self.win.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(ms), move || win.close());
    }

    fn ask(self: &Rc<Self>, restart: Vec<App>, manual: Vec<App>) {
        match logic::after(&restart, &manual, || pulsar_theme::conf_get("restart-prompt")) {
            Err(e) => return report(&e),
            Ok(After::Close { note }) => {
                // print() raising (a terminal gone) stopped the original
                // here, before the close
                if note {
                    if let Err(e) = self.toast(pulsar_theme::NOTE) {
                        return report(&e);
                    }
                }
                return self.close_soon(600);
            }
            Ok(After::Ask) => {}
        }
        // the switch is done and a question is about to be asked: the window
        // (and so the dialog on it) answers again, only while it is shown
        let d = adw::AlertDialog::new(Some(&logic::restart_heading(restart.len())), Some(&logic::restart_body(&restart, &manual)));
        d.add_response("never", "Don't Ask Again");
        d.add_response("later", "Later");
        d.add_response("restart", "Restart");
        d.set_response_appearance("restart", adw::ResponseAppearance::Suggested);
        d.set_default_response(Some("restart"));
        d.set_close_response("later");
        let p2 = self.clone();
        d.connect_response(None, move |_, resp| {
            if resp == "restart" {
                // A separate process, so it outlives the picker: restarting
                // waits for each app to exit, and the picker (a libadwaita
                // window holding the old palette itself) closes right away
                // rather than showing a half-switched self.
                // exactly the apps the user just confirmed: no second scan
                if let Err(e) = spawn(&logic::restart_argv(&p2.here, &logic::ids(&restart)), gio::SubprocessFlags::NONE) {
                    return report_gerror(&e);
                }
            } else if resp == "never" {
                if let Err(e) = pulsar_theme::conf_put("restart-prompt", "off") {
                    return report(&e);
                }
            }
            p2.close_soon(300);
        });
        self.win.set_sensitive(true);
        d.present(Some(&self.win));
    }

    fn toast(&self, text: &str) -> Result<(), Error> {
        let tty = pulsar_theme::sys::isatty(1);
        HELD.with_borrow_mut(|h| logic::print_line(&mut std::io::stdout(), h, tty, &logic::toast_line(text)))
    }
}

fn main() {
    let app = adw::Application::builder().application_id(logic::APP_ID).flags(gio::ApplicationFlags::NON_UNIQUE).build();
    app.connect_activate(|a| {
        let win = adw::ApplicationWindow::builder()
            .application(a)
            .title(logic::TITLE)
            .default_width(1080)
            .default_height(760)
            .build();
        // the window's callbacks hold the picker from here on
        match Picker::new(win.clone()) {
            Ok(_) => win.present(),
            Err(e) => report(&e),
        }
    });
    // no arguments to GTK, as the original passed none; its status is not the picker's
    app.run_with_args::<&str>(&[]);
    // what print() held goes out as Python's exit wrote it: 120 if it can't
    let code = HELD.with_borrow_mut(|h| logic::exit_flush(&mut std::io::stdout(), &mut std::io::stderr(), h, 0));
    std::process::exit(code);
}

thread_local! {
    // what print() has held back from a stdout that is not a terminal
    static HELD: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}
