//! The window: the original's Settings class and SessionRow, widget for
//! widget, in the order it built and changed them. What a command's output
//! means comes from the library (settings.rs); this only applies it.

use adw::prelude::*;
use gtk::glib;
use libadwaita as adw;
use pulsar_settings::gui;
use pulsar_settings::py::Raised;
use pulsar_settings::settings::{self as st, DryRun, SessionInfo, SessionView, Sessions, UpdateAction, PAGES};
use std::cell::{Cell, RefCell};
use std::ffi::{OsStr, OsString};
use std::path::PathBuf;
use std::rc::Rc;

use gtk4 as gtk;

/// The engine's stack: a reading of untrusted JSON (which may nest tens of
/// thousands deep) is parsed and dropped on a thread with this much room,
/// never on the main loop's
const STACK: usize = 256 << 20;

/// f() on a thread with a big stack; None when that thread can't start
fn big<T: Send>(f: impl FnOnce() -> T + Send) -> Option<T> {
    std::thread::scope(|s| std::thread::Builder::new().stack_size(STACK).spawn_scoped(s, f).ok()?.join().ok())
}

/// Where the original's handler stopped with a traceback: its last line
fn raised(e: &Raised) {
    pulsar_theme::sys::eprint(&format!("{}", e.0));
}

/// `run(argv, done)`: argv in the background, stdout and stderr together;
/// done(ok, output) on the main loop. A command that can't start is
/// done(false, GLib's message).
fn run(argv: Vec<OsString>, done: impl FnOnce(bool, String) + 'static) {
    let refs: Vec<&OsStr> = argv.iter().map(|a| a.as_os_str()).collect();
    match gio::Subprocess::newv(&refs, gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_MERGE) {
        Err(e) => done(false, e.message().to_string()),
        Ok(p) => {
            let proc = p.clone();
            // bytes, decoded here: output that isn't UTF-8 is replaced, not refused
            p.communicate_async(None, gio::Cancellable::NONE, move |res| {
                let out = match res {
                    Ok((out, _)) => out.map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default(),
                    Err(e) => e.message().to_string(),
                };
                done(proc.is_successful(), out);
            });
        }
    }
}

/// Gio.Subprocess.new(argv, NONE): started and left to run
fn spawn(argv: &[OsString]) -> Result<(), glib::Error> {
    let refs: Vec<&OsStr> = argv.iter().map(|a| a.as_os_str()).collect();
    gio::Subprocess::newv(&refs, gio::SubprocessFlags::NONE).map(|_| ())
}

fn button(text: &str, classes: &[&str]) -> gtk::Button {
    gtk::Button::builder()
        .label(text)
        .valign(gtk::Align::Center)
        .css_classes(classes.iter().map(|c| c.to_string()).collect::<Vec<_>>())
        .build()
}

pub struct Win {
    pub window: adw::ApplicationWindow,
    split: adw::NavigationSplitView,
    pub sidebar: gtk::ListBox,
    content: adw::NavigationPage,
    /// each page's ToolbarView, by its place in PAGES (empty when building them raised)
    pages: RefCell<Vec<adw::ToolbarView>>,
    theme_row: adw::ActionRow,
    // Updates
    release_row: adw::ActionRow,
    image_row: adw::ActionRow,
    update_row: adw::ActionRow,
    update_slot: gtk::Box,
    auto_state: gtk::Label,
    prev_row: adw::ActionRow,
    rollback_button: gtk::Button,
    pin_row: adw::SwitchRow,
    pin_handler: RefCell<Option<glib::SignalHandlerId>>,
    prev_version: RefCell<String>,
    // Agents
    agents_timer: Cell<bool>,
    // by the session's name, None for a null one (the original's dict keys)
    session_rows: RefCell<Vec<(Option<String>, Rc<SessionRow>)>>,
    sessions: adw::PreferencesGroup,
    /// made with the Agents page (making it warns: its subtitle is parsed as
    /// markup before use-markup goes off, as the original's was)
    sessions_empty: std::cell::OnceCell<adw::ActionRow>,
    agents_app_row: adw::ActionRow,
    // where things are
    cli: OsString,
    picker: PathBuf,
    agents_app: PathBuf,
    home: String,
}

impl Win {
    /// The window, and what building it raised (the original's __init__
    /// stopped there, the window already made and the app holding it)
    pub fn new(app: &adw::Application) -> (Rc<Win>, Option<String>) {
        let here = gui::here();
        let window = adw::ApplicationWindow::builder()
            .application(app)
            .title("Pulsar Settings")
            .default_width(900)
            .default_height(680)
            .width_request(360)
            .height_request(294)
            .build();
        let split = adw::NavigationSplitView::new();
        let sidebar = gtk::ListBox::builder().css_classes(["navigation-sidebar"]).build();
        let w = Rc::new(Win {
            window,
            split,
            sidebar,
            content: adw::NavigationPage::builder().title("").build(),
            pages: RefCell::new(Vec::new()),
            theme_row: adw::ActionRow::builder().title("Theme").activatable(true).tooltip_text("Opens Themes").build(),
            release_row: adw::ActionRow::builder().title("Pulsar").subtitle_selectable(true).build(),
            image_row: adw::ActionRow::builder().title("System image").subtitle_selectable(true).build(),
            update_row: adw::ActionRow::builder().title(st::CHECKING).build(),
            update_slot: gtk::Box::builder().valign(gtk::Align::Center).build(),
            auto_state: gtk::Label::builder().css_classes(["dim-label"]).valign(gtk::Align::Center).build(),
            prev_row: adw::ActionRow::builder().title("Previous image").build(),
            rollback_button: button("Roll Back…", &[]),
            pin_row: adw::SwitchRow::builder()
                .title("Keep this image")
                .subtitle("A kept image stays on this computer through later updates")
                .build(),
            pin_handler: RefCell::new(None),
            prev_version: RefCell::new("the previous image".into()),
            agents_timer: Cell::new(false),
            session_rows: RefCell::new(Vec::new()),
            sessions: adw::PreferencesGroup::builder().title("Sessions").build(),
            sessions_empty: std::cell::OnceCell::new(),
            agents_app_row: adw::ActionRow::builder().title("Agents app").activatable(true).visible(false).build(),
            cli: gui::pulsar_cli(&here),
            picker: here.join("pulsar-theme-picker"),
            agents_app: here.join("pulsar-agents"),
            home: gui::user_home(),
        });
        {
            let w2 = w.clone();
            w.sidebar.connect_row_selected(move |_, row| w2.selected(row));
        }
        for (_, title, icon) in PAGES {
            let row = adw::ActionRow::builder().title(title).build();
            row.add_prefix(&gtk::Image::builder().icon_name(icon).build());
            w.sidebar.append(&row);
        }
        let side = adw::ToolbarView::builder()
            .content(&gtk::ScrolledWindow::builder().child(&w.sidebar).hscrollbar_policy(gtk::PolicyType::Never).build())
            .build();
        side.add_top_bar(&adw::HeaderBar::new());
        w.split.set_sidebar(Some(&adw::NavigationPage::builder().title("Pulsar Settings").child(&side).build()));
        w.split.set_content(Some(&w.content));
        w.window.set_content(Some(&w.split));

        if let Ok(cond) = adw::BreakpointCondition::parse("max-width: 560sp") {
            let bp = adw::Breakpoint::new(cond);
            bp.add_setter(&w.split, "collapsed", Some(&true.to_value()));
            w.window.add_breakpoint(bp);
        }

        let appearance = match w.appearance() {
            Ok(p) => p,
            Err(e) => return (w, Some(e)),
        };
        let mut pages = Vec::new();
        for page in [appearance, w.updates(), w.agents()] {
            let tv = adw::ToolbarView::builder().content(&page).build();
            tv.add_top_bar(&adw::HeaderBar::new());
            pages.push(tv);
        }
        *w.pages.borrow_mut() = pages;
        (w, None)
    }

    pub fn show_page(&self, slug: &str) -> bool {
        match st::page_index(slug) {
            Some(i) => {
                self.sidebar.select_row(self.sidebar.row_at_index(i as i32).as_ref());
                true
            }
            None => false,
        }
    }

    fn selected(self: &Rc<Self>, row: Option<&gtk::ListBoxRow>) {
        let Some(row) = row else { return };
        let i = row.index().max(0) as usize;
        let Some(&(slug, title, _)) = PAGES.get(i) else { return };
        self.content.set_title(title);
        let page = self.pages.borrow().get(i).cloned();
        let Some(page) = page else {
            raised(&Raised::new("KeyError", &format!("'{slug}'")));
            return;
        };
        self.content.set_child(Some(&page));
        self.split.set_show_content(true);
        if slug == "updates" {
            self.refresh_updates();
        }
        if slug == "agents" {
            self.refresh_agents();
            if !self.agents_timer.get() {
                self.agents_timer.set(true);
                let w = self.clone();
                glib::timeout_add_seconds_local(5, move || w.agents_tick());
            }
        }
    }

    // ------------------------------------------------------- appearance ----

    fn appearance(self: &Rc<Self>) -> Result<adw::PreferencesPage, String> {
        let page = adw::PreferencesPage::new();
        let themes = adw::PreferencesGroup::new();
        self.theme_row.add_suffix(&gtk::Image::builder().icon_name("go-next-symbolic").build());
        {
            let w = self.clone();
            self.theme_row.connect_activated(move |_| w.open_picker());
        }
        self.theme_subtitle()?;
        // back from the picker with a new theme: show it
        {
            let w = self.clone();
            self.window.connect_is_active_notify(move |win| {
                if win.is_active() {
                    if let Err(e) = w.theme_subtitle() {
                        pulsar_theme::sys::eprint(&format!("{e}"));
                    }
                }
            });
        }
        themes.add(&self.theme_row);
        page.add(&themes);

        let Some(source) = gio::SettingsSchemaSource::default() else {
            return Err("AttributeError: 'NoneType' object has no attribute 'lookup'".into());
        };
        if source.lookup(st::FX_SCHEMA, true).is_none() {
            return Ok(page);
        }
        let fx = gio::Settings::new(st::FX_SCHEMA);
        let group = adw::PreferencesGroup::builder().title("Effects").build();
        group.set_header_suffix(Some(&reset_button(&fx)));
        for (key, title, subtitle, needs) in st::EFFECTS {
            let row = adw::SwitchRow::builder().title(title).subtitle(subtitle).build();
            fx.bind(key, &row, "active").build();
            if let Some(n) = needs {
                fx.bind(n, &row, "sensitive").get().build();
            }
            group.add(&row);
            if key == "glass" {
                group.add(&tint_row(&fx));
            }
        }
        page.add(&group);
        Ok(page)
    }

    /// The applied theme's name, from the engine; Err is the traceback line
    fn theme_subtitle(&self) -> Result<(), String> {
        let cur = pulsar_theme::current_theme().map_err(|e| e.to_string())?;
        let themes = pulsar_theme::ordered_themes().map_err(|e| e.to_string())?;
        let name = themes
            .iter()
            .find(|(slug, th)| th.is_some() && cur.as_deref() == Some(slug.as_str()))
            .and_then(|(_, th)| th.as_ref().map(|t| t.name.clone()))
            .filter(|n| !n.is_empty());
        self.theme_row.set_subtitle(name.as_deref().unwrap_or("Stock GNOME"));
        Ok(())
    }

    fn open_picker(&self) {
        if let Err(e) = spawn(&[self.picker.clone().into_os_string()]) {
            self.alert("Could not open Themes", e.message());
        }
    }

    // ---------------------------------------------------------- updates ----

    fn updates(self: &Rc<Self>) -> adw::PreferencesPage {
        let page = adw::PreferencesPage::new();
        let system = adw::PreferencesGroup::builder().title("This computer").build();
        system.add(&self.release_row);
        system.add(&self.image_row);
        page.add(&system);

        let upd = adw::PreferencesGroup::builder().title("Updates").build();
        self.update_row.add_suffix(&self.update_slot);
        upd.add(&self.update_row);
        let auto_row = adw::ActionRow::builder()
            .title("Automatic downloads")
            .subtitle("Updates download in the background on AC power and unmetered networks")
            .build();
        auto_row.add_suffix(&self.auto_state);
        upd.add(&auto_row);
        page.add(&upd);

        let back = adw::PreferencesGroup::builder().title("Going back").build();
        {
            let w = self.clone();
            self.rollback_button.connect_clicked(move |_| w.confirm_rollback());
        }
        self.rollback_button.set_visible(false);
        self.prev_row.add_suffix(&self.rollback_button);
        back.add(&self.prev_row);
        let w = self.clone();
        let id = self.pin_row.connect_active_notify(move |row| w.pin_toggled(row));
        *self.pin_handler.borrow_mut() = Some(id);
        back.add(&self.pin_row);
        page.add(&back);
        page
    }

    fn refresh_updates(self: &Rc<Self>) {
        let [manifest, status, auto] = st::refresh_updates_argvs(&self.cli);
        let w = self.clone();
        run(manifest, move |_ok, out| w.manifest(out));
        let w = self.clone();
        run(status, move |_ok, out| w.status(out));
        let w = self.clone();
        run(auto, move |_ok, out| w.auto_state.set_label(st::auto_label(&out)));
        self.check_updates();
    }

    fn manifest(&self, out: String) {
        let Some(m) = big(|| st::manifest(&out)) else { return };
        if let Some(r) = &m.release {
            self.release_row.set_subtitle(r);
        }
        if let Some(i) = &m.image {
            self.image_row.set_subtitle(i);
        }
        if let Some(e) = &m.error {
            raised(e);
        }
    }

    fn status(&self, out: String) {
        let s = match big(|| st::status(&out)) {
            Some(Ok(s)) => s,
            Some(Err(e)) => return raised(&e),
            None => return,
        };
        self.prev_row.set_subtitle(&s.prev_subtitle);
        self.rollback_button.set_visible(s.rollback_visible);
        *self.prev_version.borrow_mut() = s.prev_version;
        let id = self.pin_handler.borrow_mut().take();
        if let Some(id) = &id {
            self.pin_row.block_signal(id);
        }
        self.pin_row.set_active(s.pinned);
        if let Some(id) = id {
            self.pin_row.unblock_signal(&id);
            *self.pin_handler.borrow_mut() = Some(id);
        }
        self.pin_row.set_sensitive(s.pin_sensitive);
    }

    fn slot(&self, widget: Option<&gtk::Widget>) {
        while let Some(c) = self.update_slot.first_child() {
            self.update_slot.remove(&c);
        }
        if let Some(w) = widget {
            self.update_slot.append(w);
        }
    }

    fn check_updates(self: &Rc<Self>) {
        self.update_row.set_title(st::CHECKING);
        self.update_row.set_subtitle("");
        self.slot(Some(adw::Spinner::new().upcast_ref()));
        let w = self.clone();
        run(st::check_argv(&self.cli), move |_ok, out| w.checked(out));
    }

    fn checked(self: &Rc<Self>, out: String) {
        let r = match big(|| st::checked(&out)) {
            Some(Ok(r)) => r,
            Some(Err(e)) => return raised(&e),
            None => return,
        };
        self.update_row.set_title(&r.title);
        self.update_row.set_subtitle(&r.subtitle);
        let (label, class, action) = r.button;
        let classes: Vec<&str> = class.into_iter().collect();
        let b = button(label, &classes);
        let w = self.clone();
        b.connect_clicked(move |_| match action {
            UpdateAction::Check => w.check_updates(),
            UpdateAction::Download => w.download(),
            UpdateAction::Restart => w.restart(),
        });
        self.slot(Some(b.upcast_ref()));
    }

    fn download(self: &Rc<Self>) {
        self.update_row.set_title(st::DOWNLOADING.0);
        self.update_row.set_subtitle(st::DOWNLOADING.1);
        self.slot(Some(adw::Spinner::new().upcast_ref()));
        // The stage runs in a unit of its own, which posts how it ended
        // (ready, or failed) whether or not this window is still open. This
        // waits for it only to update the row; the notification is the one
        // report.
        let w = self.clone();
        run(st::download_argv(&self.cli), move |ok, _out| w.downloaded(ok));
    }

    fn downloaded(self: &Rc<Self>, ok: bool) {
        if ok {
            self.refresh_updates();
            return;
        }
        self.update_row.set_title(st::DOWNLOAD_FAILED.0);
        self.update_row.set_subtitle(st::DOWNLOAD_FAILED.1);
        let b = button("Try Again", &["flat"]);
        let w = self.clone();
        b.connect_clicked(move |_| w.download());
        self.slot(Some(b.upcast_ref()));
    }

    fn restart(&self) {
        // GNOME's own restart dialog; the user confirms there
        if let Err(e) = spawn(&st::restart_argv()) {
            self.alert("Could not restart", e.message());
        }
    }

    fn confirm_rollback(self: &Rc<Self>) {
        let version = self.prev_version.borrow().clone();
        let (heading, body) = st::rollback_dialog(&version);
        let d = adw::AlertDialog::builder().heading(heading).body(body).build();
        d.add_response("cancel", "Cancel");
        d.add_response("rollback", "Roll Back");
        d.set_response_appearance("rollback", adw::ResponseAppearance::Destructive);
        d.set_close_response("cancel");
        let w = self.clone();
        d.connect_response(None, move |_, r| {
            if r == "rollback" {
                w.rollback();
            }
        });
        d.present(Some(&self.window));
    }

    fn rollback(self: &Rc<Self>) {
        self.rollback_button.set_sensitive(false);
        let w = self.clone();
        run(st::rollback_argv(&self.cli), move |ok, out| w.rolled_back(ok, out));
    }

    fn rolled_back(self: &Rc<Self>, ok: bool, out: String) {
        self.rollback_button.set_sensitive(true);
        // the password prompt was dismissed: an answer, not an error
        if !ok && !st::refused(&out) {
            self.alert("Could not roll back", &st::tail(&out, 600));
        }
        let w = self.clone();
        run(st::status_argv(&self.cli), move |_ok, out| w.status(out));
    }

    fn pin_toggled(self: &Rc<Self>, row: &adw::SwitchRow) {
        row.set_sensitive(false);
        let w = self.clone();
        run(st::pin_argv(&self.cli, row.is_active()), move |ok, out| w.pinned(ok, out));
    }

    fn pinned(self: &Rc<Self>, ok: bool, out: String) {
        self.pin_row.set_sensitive(true);
        if !ok && !st::refused(&out) {
            self.alert("Could not change whether this image is kept", &st::tail(&out, 600));
        }
        // read it back either way: a dismissed prompt puts the switch back
        let w = self.clone();
        run(st::status_argv(&self.cli), move |_ok, out| w.status(out));
    }

    // ----------------------------------------------------------- agents ----
    // Every session `pulsar agent run <name> --tmux <session>` started, read
    // from `pulsar agent sessions --json` and refreshed while the page shows.
    // Rows are updated in place, so an open row stays open.

    fn agents(self: &Rc<Self>) -> adw::PreferencesPage {
        let page = adw::PreferencesPage::new();
        let empty = adw::ActionRow::builder()
            .title(st::SESSIONS_EMPTY.0)
            .subtitle(st::SESSIONS_EMPTY.1)
            .subtitle_selectable(true)
            .use_markup(false)
            .build();
        self.sessions.add(&empty);
        let _ = self.sessions_empty.set(empty);
        // with the Agents app here, sessions are its business: one row that
        // says how many and opens it, no End or Forget to second-guess it
        self.agents_app_row.add_suffix(&gtk::Image::builder().icon_name("go-next-symbolic").build());
        let w = self.clone();
        self.agents_app_row.connect_activated(move |_| w.open_agents_app());
        self.sessions.add(&self.agents_app_row);
        page.add(&self.sessions);
        page
    }

    fn open_agents_app(&self) {
        if let Err(e) = spawn(&[self.agents_app.clone().into_os_string()]) {
            self.alert("Could not open the Agents app", e.message());
        }
    }

    fn agents_tick(self: &Rc<Self>) -> glib::ControlFlow {
        let on_agents = self.sidebar.selected_row().is_some_and(|r| PAGES.get(r.index().max(0) as usize).is_some_and(|p| p.0 == "agents"));
        if !on_agents || !self.window.is_visible() {
            self.agents_timer.set(false);
            return glib::ControlFlow::Break;
        }
        // minimized, or behind another window: no listing nobody sees (the
        // tick after it is back in front lists again)
        if self.window.is_active() {
            self.refresh_agents();
        }
        glib::ControlFlow::Continue
    }

    fn refresh_agents(self: &Rc<Self>) {
        let w = self.clone();
        run(st::sessions_argv(&self.cli), move |ok, out| w.sessions(ok, out));
    }

    fn sessions(self: &Rc<Self>, ok: bool, out: String) {
        let app_here = self.agents_app.exists();
        let now = (glib::real_time() / 1_000_000) as i128;
        let home = self.home.clone();
        let r = match big(|| st::sessions(ok, &out, app_here, now, &home)) {
            Some(r) => r,
            None => return,
        };
        let (names, views) = match r {
            Err(e) => return raised(&e),
            Ok(Sessions::Nothing) => return,
            Ok(Sessions::AppRow(sub)) => {
                self.agents_app_row.set_subtitle(&sub);
                self.agents_app_row.set_visible(true);
                if let Some(e) = self.sessions_empty.get() {
                    e.set_visible(false);
                }
                return;
            }
            Ok(Sessions::Rows { names, views }) => (names, views),
        };
        let is_name = |n: &Option<String>| names.iter().any(|k| k.key().ok().as_ref() == Some(n));
        // gone since the last listing
        let old: Vec<(Option<String>, Rc<SessionRow>)> = self.session_rows.borrow().clone();
        let mut kept = Vec::new();
        for (name, row) in old {
            if is_name(&name) {
                kept.push((name, row));
            } else {
                self.sessions.remove(&row.row);
            }
        }
        *self.session_rows.borrow_mut() = kept.clone();
        let same = kept.len() == names.len() && kept.iter().zip(&names).all(|((n, _), k)| k.key().ok().as_ref() == Some(n));
        if !same {
            // new sessions, or a new order: re-add in order, keeping each row
            for (_, r) in &kept {
                self.sessions.remove(&r.row);
            }
            let mut rows: Vec<(Option<String>, Rc<SessionRow>)> = Vec::new();
            for k in &names {
                let n = match k.key() {
                    Ok(n) => n,
                    Err(e) => return raised(e),
                };
                let row = match kept.iter().find(|(x, _)| *x == n) {
                    Some((_, r)) => r.clone(),
                    None => SessionRow::new(self, n.as_deref()),
                };
                match rows.iter_mut().find(|(x, _)| *x == n) {
                    Some(slot) => slot.1 = row,
                    None => rows.push((n, row)),
                }
            }
            for k in &names {
                if let Ok(n) = k.key() {
                    if let Some((_, r)) = rows.iter().find(|(x, _)| *x == n) {
                        self.sessions.add(&r.row);
                    }
                }
            }
            *self.session_rows.borrow_mut() = rows;
        }
        for (name, view) in views {
            let row = self.session_rows.borrow().iter().find(|(x, _)| *x == name).map(|(_, r)| r.clone());
            if let Some(row) = row {
                if let Err(e) = row.update(view) {
                    return raised(&e);
                }
            }
        }
        if let Some(e) = self.sessions_empty.get() {
            e.set_visible(names.is_empty());
        }
    }

    fn open_session(self: &Rc<Self>, s: &SessionInfo) {
        let app = self.agents_app.exists().then(|| self.agents_app.as_os_str());
        let argv = match st::open_session_argv(&self.cli, app, s) {
            Ok(a) => a,
            Err(e) => return raised(&e),
        };
        if let Err(e) = spawn(&argv) {
            self.alert("Could not open a terminal", e.message());
            return;
        }
        let w = self.clone();
        glib::timeout_add_seconds_local(2, move || {
            w.refresh_agents();
            glib::ControlFlow::Break
        });
    }

    fn confirm(self: &Rc<Self>, heading: &str, body: &str, action: &'static str, label: &str, then: impl Fn() + 'static) {
        let d = adw::AlertDialog::builder().heading(heading).body(body).build();
        d.add_response("cancel", "Cancel");
        d.add_response(action, label);
        d.set_response_appearance(action, adw::ResponseAppearance::Destructive);
        d.set_close_response("cancel");
        d.connect_response(None, move |_, r| {
            if r == action {
                then();
            }
        });
        d.present(Some(&self.window));
    }

    fn end_session(self: &Rc<Self>, s: &SessionInfo) {
        let (heading, body) = s.end_dialog();
        let w = self.clone();
        let name = s.name.clone();
        self.confirm(&heading, &body, "end", "End Session", move || {
            w.agent_cmd("Could not end the session", &["sessions", "--kill", &name])
        });
    }

    fn forget_session(self: &Rc<Self>, s: &SessionInfo) {
        let (heading, body) = s.forget_dialog();
        let w = self.clone();
        let name = s.name.clone();
        self.confirm(&heading, &body, "forget", "Forget", move || w.forget(&name));
    }

    fn forget(self: &Rc<Self>, name: &str) {
        let w = self.clone();
        run(st::forget_argv(&self.cli, name), move |ok, out| {
            if !ok {
                w.alert("Could not forget the session", &st::tail(&out, 600));
            } else {
                let home = w.home.clone();
                match big(|| st::forget_done(&out, &home)) {
                    Some(Ok(Some((h, b)))) => w.alert(&h, &b),
                    Some(Err(e)) => return raised(&e),
                    _ => {}
                }
            }
            w.refresh_agents();
        });
    }

    fn agent_cmd(self: &Rc<Self>, failure: &'static str, args: &[&str]) {
        let w = self.clone();
        run(st::agent_argv(&self.cli, args), move |ok, out| {
            if !ok {
                w.alert(failure, &st::tail(&out, 600));
            }
            w.refresh_agents();
        });
    }

    /// What would change first, from the CLI itself; then do it, with a way back.
    fn undo_session(self: &Rc<Self>, s: &SessionInfo) {
        let name = s.name.clone();
        let w = self.clone();
        run(st::agent_argv(&self.cli, &["undo", &name, "--dry-run"]), move |ok, out| match st::dry_run(ok, &out, false) {
            DryRun::Alert(h, t) => w.alert(h, &t),
            DryRun::Confirm(t) => {
                let w2 = w.clone();
                let n = name.clone();
                w.confirm(&format!("Undo what changed in {name}?"), &t, "undo", "Put Files Back", move || {
                    let w3 = w2.clone();
                    let n2 = n.clone();
                    run(st::agent_argv(&w2.cli, &["undo", &n, "--yes"]), move |ok, out| w3.undone(&n2, ok, out));
                });
            }
        });
    }

    fn undone(self: &Rc<Self>, name: &str, ok: bool, out: String) {
        if !ok {
            self.alert("Could not undo", &st::tail(&out, 600));
            return;
        }
        let d = adw::AlertDialog::builder()
            .heading("Files put back")
            .body("The listed files are back to how they were when the session started. Redo takes the undo back.")
            .build();
        d.add_response("close", "Close");
        d.add_response("redo", "Redo…");
        let w = self.clone();
        let name = name.to_string();
        d.connect_response(None, move |_, r| {
            if r == "redo" {
                w.redo_session(&name);
            }
        });
        d.present(Some(&self.window));
    }

    /// Like undo: the CLI's list first (what it puts back and any file it
    /// leaves as it is), then do it.
    fn redo_session(self: &Rc<Self>, name: &str) {
        let name = name.to_string();
        let w = self.clone();
        run(st::agent_argv(&self.cli, &["undo", &name, "--redo", "--dry-run"]), move |ok, out| match st::dry_run(ok, &out, true) {
            DryRun::Alert(h, t) => w.alert(h, &t),
            DryRun::Confirm(t) => {
                let w2 = w.clone();
                let n = name.clone();
                w.confirm(&format!("Take back the undo in {name}?"), &t, "redo", "Redo", move || {
                    w2.agent_cmd("Could not redo", &["undo", &n, "--redo", "--yes"])
                });
            }
        });
    }

    fn alert(&self, heading: &str, body: &str) {
        let d = adw::AlertDialog::builder().heading(heading).body(body).build();
        d.add_response("close", "Close");
        d.present(Some(&self.window));
    }
}

/// Every effect and the tint back to the defaults; only live while
/// something differs from them.
fn reset_button(s: &gio::Settings) -> gtk::Button {
    let keys: Vec<String> = s.settings_schema().map(|sc| sc.list_keys().iter().map(|k| k.to_string()).collect()).unwrap_or_default();
    let b = gtk::Button::builder()
        .label("Reset")
        .tooltip_text("Put every effect and the tint back to the defaults")
        .css_classes(["flat"])
        .valign(gtk::Align::Center)
        .build();
    {
        let (s, keys) = (s.clone(), keys.clone());
        b.connect_clicked(move |_| {
            for k in &keys {
                s.reset(k);
            }
        });
    }
    let changed = {
        let (b, keys) = (b.clone(), keys.clone());
        move |s: &gio::Settings| b.set_sensitive(keys.iter().any(|k| s.user_value(k).is_some()))
    };
    let c2 = changed.clone();
    s.connect_changed(None, move |s, _| c2(s));
    changed(s);
    b
}

/// Glass tint: clear to fully tinted.
fn tint_row(fx: &gio::Settings) -> adw::ActionRow {
    let row = adw::ActionRow::builder().title("Glass tint").subtitle("From clear to fully tinted").build();
    let scale = gtk::Scale::builder()
        .adjustment(&gtk::Adjustment::builder().lower(0.0).upper(1.0).step_increment(0.05).page_increment(0.1).build())
        .draw_value(false)
        .hexpand(true)
        .width_request(160)
        .valign(gtk::Align::Center)
        .build();
    fx.bind(st::TINT_KEY, &scale.adjustment(), "value").build();
    fx.bind("glass", &row, "sensitive").get().build();
    row.add_suffix(&scale);
    row
}

/// One session: its name and state, Open or Start, and when opened, where
/// it works, what it has used, and Undo, End or Forget.
pub struct SessionRow {
    row: adw::ExpanderRow,
    go: gtk::Button,
    info: RefCell<Vec<adw::ActionRow>>,
    undo_row: adw::ActionRow,
    undo_button: gtk::Button,
    end_row: adw::ActionRow,
    end_button: gtk::Button,
    s: RefCell<SessionInfo>,
}

impl SessionRow {
    /// `name` None is a null name: title=None, as PyGObject set it
    fn new(win: &Rc<Win>, name: Option<&str>) -> Rc<SessionRow> {
        let r = Rc::new(SessionRow {
            row: glib::Object::builder::<adw::ExpanderRow>().property("title", name).build(),
            go: button("Open", &[]),
            info: RefCell::new(Vec::new()),
            undo_row: adw::ActionRow::builder().title("Undo the agent's changes").build(),
            undo_button: button("Undo…", &[]),
            end_row: adw::ActionRow::new(),
            end_button: button("End…", &["destructive-action"]),
            s: RefCell::new(SessionInfo::named(name.unwrap_or("None"))),
        });
        let weak = Rc::downgrade(&r);
        let w = win.clone();
        r.go.connect_clicked(move |_| {
            if let Some(r) = weak.upgrade() {
                let s = r.s.borrow().clone();
                w.open_session(&s);
            }
        });
        r.row.add_suffix(&r.go);
        let weak = Rc::downgrade(&r);
        let w = win.clone();
        r.undo_button.connect_clicked(move |_| {
            if let Some(r) = weak.upgrade() {
                let s = r.s.borrow().clone();
                w.undo_session(&s);
            }
        });
        r.undo_row.add_suffix(&r.undo_button);
        let weak = Rc::downgrade(&r);
        let w = win.clone();
        r.end_button.connect_clicked(move |_| {
            if let Some(r) = weak.upgrade() {
                let s = r.s.borrow().clone();
                if !s.ended {
                    w.end_session(&s);
                } else {
                    w.forget_session(&s);
                }
            }
        });
        r.end_row.add_suffix(&r.end_button);
        r.row.add_row(&r.undo_row);
        r.row.add_row(&r.end_row);
        r
    }

    /// The row as the listing has it now; Err where the original's update raised
    fn update(&self, v: SessionView) -> Result<(), Raised> {
        let fail = |v: &SessionView| v.error.clone().unwrap_or_else(|| Raised("".into()));
        if let Some(info) = &v.info {
            *self.s.borrow_mut() = info.clone();
        }
        let Some(sub) = &v.subtitle else { return Err(fail(&v)) };
        self.row.set_subtitle(sub);
        let live = v.live;
        self.go.set_label(if live { "Open" } else { "Start" });
        self.go.set_visible(v.go_visible);
        let Some(rows) = &v.rows else { return Err(fail(&v)) };
        while self.info.borrow().len() < rows.len() {
            let r = adw::ActionRow::builder().subtitle_selectable(true).css_classes(["property"]).build();
            self.info.borrow_mut().push(r.clone());
            self.row.remove(&self.undo_row);
            self.row.remove(&self.end_row);
            self.row.add_row(&r);
            self.row.add_row(&self.undo_row);
            self.row.add_row(&self.end_row);
        }
        let info = self.info.borrow().clone();
        for (i, r) in info.iter().enumerate() {
            let (title, sub) = rows.get(i).map(|(t, s)| (t.as_str(), s.as_str())).unwrap_or(("", ""));
            r.set_title(title);
            r.set_subtitle(sub);
            r.set_visible(!title.is_empty());
        }
        let Some(snaps) = v.snapshots else { return Err(fail(&v)) };
        self.undo_row.set_visible(snaps);
        self.undo_button.set_sensitive(!live);
        self.undo_row.set_subtitle(if live { st::UNDO_LIVE } else { st::UNDO_ENDED });
        self.end_row.set_title(if live { "End this session" } else { "Forget this session" });
        self.end_row.set_subtitle(if live { "" } else { "Stops tracking it, and drops its undo snapshots" });
        self.end_button.set_label(if live { "End…" } else { "Forget…" });
        Ok(())
    }
}

/// Python 3.7+ started in the C locale sets LC_CTYPE=C.UTF-8 for itself
/// and every command it runs (PEP 538): so does this.
fn coerce_c_locale() {
    if std::env::var_os("LC_ALL").is_some_and(|v| !v.is_empty()) {
        return;
    }
    unsafe {
        let ctype = libc::setlocale(libc::LC_CTYPE, c"".as_ptr());
        if ctype.is_null() || std::ffi::CStr::from_ptr(ctype).to_bytes() == b"C" {
            for target in [c"C.UTF-8", c"C.utf8", c"UTF-8"] {
                if libc::setlocale(libc::LC_CTYPE, target.as_ptr()).is_null() {
                    continue;
                }
                let codeset = libc::nl_langinfo(libc::CODESET);
                if codeset.is_null() || *codeset == 0 {
                    continue;
                }
                std::env::set_var("LC_CTYPE", target.to_str().unwrap_or("C.UTF-8"));
                break;
            }
        }
        libc::setlocale(libc::LC_CTYPE, c"C".as_ptr());
    }
}

pub fn main() -> i32 {
    coerce_c_locale();
    // the engine, loaded on import: a home it can't make out ends the run there
    if let Err(e) = pulsar_theme::home() {
        pulsar_theme::sys::eprint(&format!("{e}"));
        return 1;
    }
    let app = adw::Application::builder()
        .application_id(st::APP_ID)
        .flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();
    let windows: Rc<RefCell<Vec<Rc<Win>>>> = Rc::new(RefCell::new(Vec::new()));
    app.connect_command_line(move |a, cl| {
        let args: Vec<String> = cl.arguments().iter().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
        let active = a.active_window();
        let found = active.and_then(|aw| windows.borrow().iter().find(|w| w.window.upcast_ref::<gtk::Window>() == &aw).cloned());
        let w = match found {
            Some(w) => w,
            None => {
                let (w, err) = Win::new(a);
                windows.borrow_mut().push(w.clone());
                if let Some(e) = err {
                    pulsar_theme::sys::eprint(&format!("{e}"));
                    return glib::ExitCode::SUCCESS;
                }
                w
            }
        };
        let shown = args.first().is_some_and(|a| w.show_page(a));
        if !shown && w.sidebar.selected_row().is_none() {
            w.show_page(PAGES[0].0);
        }
        w.window.present();
        glib::ExitCode::SUCCESS
    });
    // Ctrl-C quits the app, as PyGObject's Application.run made it
    app.set_default();
    if sigint_is_default() {
        quit_on_sigint();
    }
    let argv: Vec<String> = std::env::args_os().map(|a| a.to_string_lossy().into_owned()).collect();
    let code = i32::from(app.run_with_args(&argv));
    // PyGObject re-raised the Ctrl-C once the app had quit: the
    // KeyboardInterrupt traceback, and Python died of SIGINT
    if GOT_SIGINT.load(std::sync::atomic::Ordering::Relaxed) {
        pulsar_theme::sys::eprint("KeyboardInterrupt");
        unsafe {
            libc::signal(libc::SIGINT, libc::SIG_DFL);
            libc::raise(libc::SIGINT);
        }
        return 130;
    }
    code
}

/// Whether a SIGINT came
static GOT_SIGINT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The write end of the pipe SIGINT's handler writes to
static SIGINT_PIPE: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(-1);

extern "C" fn on_sigint(_: libc::c_int) {
    GOT_SIGINT.store(true, std::sync::atomic::Ordering::Relaxed);
    let fd = SIGINT_PIPE.load(std::sync::atomic::Ordering::Relaxed);
    if fd >= 0 {
        unsafe { libc::write(fd, b"i".as_ptr() as *const libc::c_void, 1) };
    }
}

/// SIGINT quits the default application on the main loop: the handler only
/// writes a byte, a thread reads it and hands the quit to the main context.
/// A command started after this gets SIGINT's default back at exec.
fn quit_on_sigint() {
    let mut fds = [0i32; 2];
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        return;
    }
    SIGINT_PIPE.store(fds[1], std::sync::atomic::Ordering::Relaxed);
    let read_fd = fds[0];
    let started = std::thread::Builder::new().name("sigint".into()).spawn(move || loop {
        let mut b = [0u8; 1];
        let n = unsafe { libc::read(read_fd, b.as_mut_ptr() as *mut libc::c_void, 1) };
        if n == 1 {
            glib::MainContext::default().invoke(|| {
                if let Some(app) = gio::Application::default() {
                    app.quit();
                }
            });
        } else if n == 0 || (n < 0 && std::io::Error::last_os_error().raw_os_error() != Some(libc::EINTR)) {
            return;
        }
    });
    if started.is_ok() {
        unsafe { libc::signal(libc::SIGINT, on_sigint as *const () as libc::sighandler_t) };
    }
}

/// Whether SIGINT has its default action: Python sets up its own handler
/// (and PyGObject its quit) only then; started with SIGINT ignored (in the
/// background of a script), the original ignored it too
fn sigint_is_default() -> bool {
    let mut old: libc::sigaction = unsafe { std::mem::zeroed() };
    let r = unsafe { libc::sigaction(libc::SIGINT, std::ptr::null(), &mut old) };
    r == 0 && old.sa_sigaction == libc::SIG_DFL
}
