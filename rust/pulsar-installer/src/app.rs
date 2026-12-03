//! The window: the original's main(), its pages, the backend's runs, and
//! `--shots`. Widgets, labels, CSS classes and the order things happen in
//! are the original's. Where the original's Python would have raised inside
//! a GTK callback (a value of a type it didn't expect, a file it couldn't
//! make), the callback stops at the same point and the exception's line goes
//! to stderr, as PyGObject printed it, and the app carries on.

use std::cell::RefCell;
use std::ffi::OsStr;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use adw::prelude::*;
use gtk::{gdk, gio, glib, graphene};

use crate::pyjson::{self, py_str, truthy, type_name, JsonError, Py};
use crate::*;

// The welcome app's type and buttons (pulsar-welcome's wl-* classes), so
// the installer reads as the same product. The one piece of motion is
// the mark's entrance, on the first page and the last.
pub const CSS: &str = r#"
    .in-display { font-weight: 800; font-size: 2.6em; letter-spacing: -0.02em; }
    .in-title { font-weight: 800; font-size: 1.9em; letter-spacing: -0.015em; }
    .in-lede { font-size: 1.1em; opacity: 0.78; }
    .in-note { opacity: 0.62; font-size: 0.92em; }
    .in-pill { padding: 10px 26px; border-radius: 999px; font-weight: 800; }
    .in-big { padding: 14px 44px; border-radius: 999px; font-weight: 800; font-size: 1.1em; }
    .in-percent { font-weight: 800; font-size: 4.2em; letter-spacing: -0.03em; }
    .in-bar > trough, .in-bar > trough > progress { min-height: 10px; border-radius: 999px; }
    .in-log { font-family: monospace; font-size: 0.85em; opacity: 0.55; }
    .in-warn { color: var(--warning-color); }
    .in-erase .title { color: var(--destructive-color); }
    .in-danger { color: var(--destructive-color); }
    /* What an erase deletes, said once, above the rest of the page: a
       red-edged panel, not a red page */
    .in-callout { border: 1px solid var(--destructive-color); border-radius: 12px; padding: 14px 18px;
                  background: var(--card-bg-color); }
    .in-callout-title { font-weight: 800; font-size: 1.05em; color: var(--destructive-color); }
    /* The button that erases is filled red: the theme's tinted red read as
       switched off. A theme makes its red readable on its view background,
       so the view background is readable on its red: dark text on a dark
       theme's light red, light text on a light theme's deep one */
    .in-pill.destructive-action:not(:disabled) { background: var(--destructive-bg-color);
                                                 color: var(--view-bg-color); }
    .in-mark { opacity: 0; transform: translateY(14px) scale(0.96);
               transition: opacity 700ms ease-out, transform 900ms cubic-bezier(0.16, 1, 0.3, 1); }
    .in-mark.in { opacity: 1; transform: none; }
    /* Host Grotesk's contextual alternates make the X in a model number
       (HFS001TEJ9X115N) a multiplication sign */
    window { font-feature-settings: "calt" 0; }
    "#;

/// An exception raised in a GTK callback: PyGObject prints it, and the app
/// goes on. (The traceback's last line.)
pub fn report(e: &PyErr) {
    let _ = writeln!(std::io::stderr(), "{}", e.line());
}

/// A GLib.Error, as Python raised it: "domain: message (code)".
pub fn gerr(e: &glib::Error) -> PyErr {
    use glib::translate::ToGlibPtr;
    let raw: *const glib::ffi::GError = e.to_glib_none().0;
    let (domain, code) = unsafe {
        let q = glib::ffi::g_quark_to_string((*raw).domain);
        let d = if q.is_null() { String::new() } else { std::ffi::CStr::from_ptr(q).to_string_lossy().into_owned() };
        (d, (*raw).code)
    };
    PyErr::new("gi.repository.GLib.GError", format!("{domain}: {} ({code})", e.message()))
}

/// A str for a GTK string property, or the TypeError PyGObject raised.
fn gstr(v: &Py, prop: &str) -> Result<String, PyErr> {
    match v {
        Py::Str(s) => Ok(s.clone()),
        v => Err(PyErr::new(
            "TypeError",
            format!("could not convert value for property `{prop}' from {} to gchararray", type_name(v)),
        )),
    }
}

/// A str for a method's text argument (Gtk.Label.set_label), or the
/// TypeError PyGObject raised converting anything else.
pub fn method_str(v: &Py) -> Result<String, PyErr> {
    match v {
        Py::Str(s) => Ok(s.clone()),
        Py::None => Err(PyErr::new("TypeError", "Argument 1 does not allow None as a value".into())),
        v => Err(PyErr::new("TypeError", format!("Must be string, not {}", type_name(v)))),
    }
}

fn label_with(text: &str, cls: &[&str], xalign: f32) -> gtk::builders::LabelBuilder {
    gtk::Label::builder()
        .label(text)
        .css_classes(cls.iter().map(|c| c.to_string()).collect::<Vec<_>>())
        .xalign(xalign)
        .wrap(true)
        .justify(if xalign == 0.5 { gtk::Justification::Center } else { gtk::Justification::Left })
}

fn label(text: &str, cls: &[&str]) -> gtk::Label {
    label_with(text, cls, 0.5).build()
}

fn classes(cls: &[&str]) -> Vec<String> {
    cls.iter().map(|c| c.to_string()).collect()
}

/// An Adw row whose title and subtitle are plain text. Adw parses them as
/// Pango markup by default, and a disk's or partition's name with & or < in
/// it (Backup & Photos) showed as a blank row. Every row the app makes is
/// made here. use_markup goes first: set after a title, it comes too late for
/// that title's first parse.
pub fn row(title: &str, subtitle: Option<&str>) -> adw::builders::ActionRowBuilder {
    let b = adw::ActionRow::builder().use_markup(false).title(title);
    match subtitle {
        Some(s) => b.subtitle(s),
        None => b,
    }
}

/// A red-edged panel: what is about to be deleted, in a sentence.
fn callout(title: &str, body: &str) -> gtk::Box {
    let bx = gtk::Box::builder().spacing(14).css_classes(classes(&["in-callout"])).build();
    bx.append(
        &gtk::Image::builder()
            .icon_name("dialog-warning-symbolic")
            .pixel_size(24)
            .valign(gtk::Align::Start)
            .css_classes(classes(&["in-danger"]))
            .build(),
    );
    let text = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(4).hexpand(true).build();
    text.append(&label_with(title, &["in-callout-title"], 0.0).build());
    text.append(&label_with(body, &[], 0.0).build());
    bx.append(&text);
    bx
}

fn column(children: &[gtk::Widget]) -> gtk::ScrolledWindow {
    column_sized(children, 620, 14)
}

fn column_sized(children: &[gtk::Widget], width: i32, spacing: i32) -> gtk::ScrolledWindow {
    let bx = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(spacing)
        .valign(gtk::Align::Center)
        .margin_top(24)
        .margin_bottom(24)
        .margin_start(32)
        .margin_end(32)
        .build();
    for c in children {
        bx.append(c);
    }
    gtk::ScrolledWindow::builder()
        .child(&adw::Clamp::builder().child(&bx).maximum_size(width).build())
        .vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build()
}

fn spacer(h: i32) -> gtk::Widget {
    gtk::Box::builder().height_request(h).build().upcast()
}

fn nav_page(
    title: &str,
    tag: &str,
    content: &impl IsA<gtk::Widget>,
    back: Option<&gtk::Button>,
    nxt: Option<&gtk::Button>,
    closable: bool,
) -> adw::NavigationPage {
    let tv = adw::ToolbarView::builder()
        .top_bar_style(adw::ToolbarStyle::Flat)
        .bottom_bar_style(adw::ToolbarStyle::Flat)
        .build();
    tv.add_top_bar(
        &adw::HeaderBar::builder()
            .show_title(false)
            .show_back_button(false)
            .show_end_title_buttons(closable)
            .build(),
    );
    tv.set_content(Some(content));
    if back.is_some() || nxt.is_some() {
        let bar = gtk::CenterBox::builder().margin_start(22).margin_end(22).margin_top(10).margin_bottom(18).build();
        if let Some(b) = back {
            bar.set_start_widget(Some(b));
        }
        if let Some(n) = nxt {
            bar.set_end_widget(Some(n));
        }
        tv.add_bottom_bar(&bar);
    }
    adw::NavigationPage::builder().title(title).tag(tag).child(&tv).build()
}

fn mark(px: i32) -> Result<gtk::Image, PyErr> {
    // an Image, not a Picture: a Picture grows to fill its column
    let pic = gtk::Image::builder()
        .pixel_size(px)
        .halign(gtk::Align::Center)
        .css_classes(classes(&["in-mark"]))
        .build();
    // it rises into place each time its page is shown
    pic.connect_map(|w| {
        let w = w.clone();
        glib::timeout_add_local_once(Duration::from_millis(60), move || w.add_css_class("in"));
    });
    pic.connect_unmap(|w| w.remove_css_class("in"));
    let src = match config().brand.iter().find(|d| d.join("pulsar-mark.svg").exists()) {
        Some(s) => s.clone(),
        None => return Ok(pic),
    };
    let sm = adw::StyleManager::default();
    let draw: Rc<dyn Fn() -> Result<(), PyErr>> = {
        let (pic, sm) = (pic.clone(), sm.clone());
        Rc::new(move || {
            // at the size shown, in device pixels (an SVG given by path is
            // rasterized at its own size and stretched: soft on HiDPI)
            let n = px * pic.scale_factor().max(1);
            let name = if sm.is_dark() { "pulsar-mark.svg" } else { "pulsar-mark-light.svg" };
            let pb = gtk::gdk_pixbuf::Pixbuf::from_file_at_size(src.join(name), n, n).map_err(|e| gerr(&e))?;
            let png = pb.save_to_bufferv("png", &[]).map_err(|e| gerr(&e))?;
            let tex = gdk::Texture::from_bytes(&glib::Bytes::from_owned(png)).map_err(|e| gerr(&e))?;
            pic.set_paintable(Some(&tex));
            Ok(())
        })
    };
    {
        let draw = draw.clone();
        sm.connect_dark_notify(move |_| {
            if let Err(e) = draw() {
                report(&e)
            }
        });
    }
    {
        let draw = draw.clone();
        pic.connect_scale_factor_notify(move |_| {
            if let Err(e) = draw() {
                report(&e)
            }
        });
    }
    draw()?;
    Ok(pic)
}

fn back_button(nav: &adw::NavigationView) -> gtk::Button {
    let back = gtk::Button::builder().label("Back").css_classes(classes(&["flat", "in-pill"])).build();
    let nav = nav.clone();
    back.connect_clicked(move |_| {
        nav.pop();
    });
    back
}

/// A file read as pathlib's read_text() reads one: UTF-8, strict, with
/// \r\n and \r read as \n.
fn read_text(path: &Path) -> Result<String, PyErr> {
    let b = std::fs::read(path).map_err(|e| os_err(&e, Some(path)))?;
    let (s, _) = py::decode_strict(&b, true).map_err(|e| PyErr::new("UnicodeDecodeError", e))?;
    Ok(s.replace("\r\n", "\n").replace('\r', "\n"))
}

fn json_loads(s: &str) -> Result<Py, PyErr> {
    pyjson::loads_str(s).map_err(|e| match e {
        JsonError::Value(t) => PyErr::new("json.decoder.JSONDecodeError", t),
        JsonError::Recursion(t) => PyErr::new("RecursionError", t),
    })
}

pub fn read_lsblk() -> Result<Py, PyErr> {
    match std::env::var_os("PULSAR_INSTALLER_LSBLK").filter(|s| !s.is_empty()) {
        Some(src) => json_loads(&read_text(Path::new(&path_str(&src.to_string_lossy())))?),
        None => json_loads(&sys::run_text(&["lsblk", "-J", "-b", "-o", LSBLK_COLS])?),
    }
}

/// shlex.join of argv, after the check Python made of each (shlex.quote
/// takes only a str).
fn argv_strs(argv: &[Py]) -> Result<Vec<String>, PyErr> {
    argv.iter()
        .map(|a| match a {
            Py::Str(s) => Ok(s.clone()),
            v => Err(PyErr::new("TypeError", format!("expected string or bytes-like object, got '{}'", type_name(v)))),
        })
        .collect()
}

type Shared<T> = Rc<RefCell<T>>;

/// The original's Installer's attributes.
pub struct State {
    pub payload: Py,
    pub disk: Option<Shared<Disk>>,
    pub mode: Option<String>,
    pub encrypt: bool,
    pub started: Option<Instant>,
    pub installing: bool,
    pub logf: Option<std::fs::File>,
    pub log_t0: Instant,
    pub guard: QuitGuard,
    pub encrypt_row: Option<adw::SwitchRow>,
    pub layout: Option<String>,
    pub variant: Option<String>,
    pub keymap: Option<String>,
    pub passphrase: Option<String>,
    pub key_path: Option<String>,
    pub in_install: bool,
    pub anim: Option<adw::TimedAnimation>,
    pub percent: Option<gtk::Label>,
    pub bar: Option<gtk::ProgressBar>,
    pub stage: Option<gtk::Label>,
    pub logline: Option<gtk::Label>,
    pub clock: Option<gtk::Label>,
    pub tick: Option<glib::SourceId>,
}

pub struct Installer {
    pub app: adw::Application,
    pub win: adw::ApplicationWindow,
    pub nav: adw::NavigationView,
    pub welcome: RefCell<Option<adw::NavigationPage>>,
    pub st: RefCell<State>,
}

fn no_attr(name: &str) -> PyErr {
    PyErr::new("AttributeError", format!("'Installer' object has no attribute '{name}'"))
}

type Done = Box<dyn Fn(&Rc<Installer>, Vec<Py>, i32)>;
type OnEvent = Box<dyn Fn(&Rc<Installer>, &Py) -> Result<(), PyErr>>;

impl Installer {
    pub fn new(app: &adw::Application) -> Result<Rc<Installer>, PyErr> {
        let win = adw::ApplicationWindow::builder()
            .application(app)
            .title("Install Pulsar")
            .default_width(980)
            .default_height(760)
            .build();
        let prov = gtk::CssProvider::new();
        prov.load_from_string(CSS);
        if let Some(display) = gdk::Display::default() {
            gtk::style_context_add_provider_for_display(&display, &prov, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
        }
        let payload = match read_text(&config().payload).and_then(|t| json_loads(&t)) {
            Ok(p) => p,
            // OSError and ValueError (a file that isn't UTF-8 or JSON)
            Err(e) if e.kind != "RecursionError" => Py::None,
            Err(e) => return Err(e),
        };
        let nav = adw::NavigationView::new();
        let me = Rc::new(Installer {
            app: app.clone(),
            win: win.clone(),
            nav: nav.clone(),
            welcome: RefCell::new(None),
            st: RefCell::new(State {
                payload,
                disk: None,
                mode: None,
                encrypt: true,
                started: None,
                // while the backend is writing, closing the window would stop the
                // install partway: the close button is hidden and a close asked
                // for another way (Alt+F4) is refused, with the reason
                installing: false,
                logf: None,
                log_t0: Instant::now(),
                guard: QuitGuard::new(),
                encrypt_row: None,
                layout: None,
                variant: None,
                keymap: None,
                passphrase: None,
                key_path: None,
                in_install: false,
                anim: None,
                percent: None,
                bar: None,
                stage: None,
                logline: None,
                clock: None,
                tick: None,
            }),
        });
        {
            let me2 = me.clone();
            win.connect_close_request(move |_| me2.close_request());
        }
        for sig in [libc::SIGTERM, libc::SIGHUP, libc::SIGINT] {
            let me2 = me.clone();
            sys::unix_signal_add(sig, glib::Priority::HIGH, Box::new(move || me2.stop_signal(sig)));
        }
        win.set_content(Some(&nav));
        let welcome = me.welcome_page()?;
        *me.welcome.borrow_mut() = Some(welcome.clone());
        nav.add(&welcome);
        Ok(me)
    }

    fn stop_signal(self: &Rc<Self>, sig: i32) {
        let quit = {
            let mut st = self.st.borrow_mut();
            let installing = st.installing;
            st.guard.stop(installing)
        };
        if quit {
            self.app.quit();
        } else {
            self.note(&format!("{}: quitting once the install has finished", sys::signal_name(sig).unwrap_or("")));
        }
    }

    fn close_request(self: &Rc<Self>) -> glib::Propagation {
        if !self.st.borrow().installing {
            return glib::Propagation::Proceed;
        }
        let d = adw::AlertDialog::builder().heading("Pulsar is still installing").body("Wait for it to finish.").build();
        d.add_response("ok", "Keep Installing");
        d.present(Some(&self.win));
        glib::Propagation::Stop
    }

    fn welcome(&self) -> adw::NavigationPage {
        self.welcome.borrow().clone().expect("the welcome page is made first")
    }

    /// nav.replace([welcome, disk_page()]): the disk list read again.
    fn start_over(self: &Rc<Self>) {
        let page = self.disk_page();
        self.nav.replace(&[self.welcome(), page]);
    }

    // -------------------------------------------------------- pages

    fn welcome_page(self: &Rc<Self>) -> Result<adw::NavigationPage, PyErr> {
        let start = gtk::Button::builder()
            .label("Choose a Disk")
            .css_classes(classes(&["suggested-action", "in-big"]))
            .halign(gtk::Align::Center)
            .build();
        {
            let me = self.clone();
            start.connect_clicked(move |_| {
                let page = me.disk_page();
                me.nav.push(&page);
            });
        }
        let mut body: Vec<gtk::Widget> = vec![
            mark(160)?.upcast(),
            label("Install Pulsar", &["in-display"]).upcast(),
            label("Nothing is written to a disk until you confirm on the last step.", &["in-lede"]).upcast(),
            spacer(12),
            start.clone().upcast(),
        ];
        if !truthy(&self.st.borrow().payload) {
            start.set_sensitive(false);
            body.push(
                label(
                    "The installer can't read payload.json, which says what to install. Download the installer again.",
                    &["in-note", "in-warn"],
                )
                .upcast(),
            );
        }
        Ok(nav_page("Install Pulsar", "welcome", &column(&body), None, None, true))
    }

    pub fn disk_page(self: &Rc<Self>) -> adw::NavigationPage {
        let listbox = gtk::ListBox::builder()
            .css_classes(classes(&["boxed-list"]))
            .selection_mode(gtk::SelectionMode::None)
            .build();
        let mut extra: Vec<gtk::Widget> = Vec::new();
        let found = match read_lsblk().and_then(|t| disks(&t)) {
            Ok(f) => Some(f),
            Err(e) => {
                listbox.append(&row("The installer couldn't read the disks", Some(&e.text)).build());
                None
            }
        };
        let mut sorted: Vec<Disk> = found.clone().unwrap_or_default();
        sorted.sort_by(|a, b| (a.usb, -a.size).cmp(&(b.usb, -b.size)));
        for d in sorted {
            let opts = options(&d);
            let usable = opts.any();
            let mut sub = identity(&d);
            if !d.empty && d.free >= GIB {
                sub += &format!(" · {} free in one place", human(d.free));
            }
            if !usable {
                sub += &format!("\n{}", opts.erase.1);
            }
            let r = row(&d.name, Some(&sub)).activatable(usable).sensitive(usable).build();
            r.add_prefix(
                &gtk::Image::builder()
                    .icon_name(if d.usb { "drive-removable-media-symbolic" } else { "drive-harddisk-symbolic" })
                    .pixel_size(32)
                    .build(),
            );
            if usable {
                r.add_suffix(&gtk::Image::builder().icon_name("go-next-symbolic").build());
            }
            let d = Rc::new(RefCell::new(d));
            let me = self.clone();
            r.connect_activated(move |_| me.pick_disk(d.clone()));
            listbox.append(&r);
        }
        let none_usable = matches!(&found, Some(f) if !f.is_empty() && !f.iter().any(|d| options(d).any()));
        if matches!(&found, Some(f) if f.is_empty()) || none_usable {
            if matches!(&found, Some(f) if f.is_empty()) {
                listbox.append(&row("No disk found", None).build());
            }
            extra.push(
                label(&format!("Connect a disk of at least {}, then press Refresh.", human(NEEDS_ERASE)), &["in-note"])
                    .upcast(),
            );
            let again = gtk::Button::builder()
                .label("Refresh")
                .css_classes(classes(&["in-pill"]))
                .halign(gtk::Align::Center)
                .build();
            let me = self.clone();
            again.connect_clicked(move |_| me.start_over());
            extra.push(again.upcast());
        }
        let mut body: Vec<gtk::Widget> = vec![label("Choose a disk for Pulsar", &["in-title"]).upcast(), listbox.upcast()];
        body.extend(extra);
        nav_page("Disk", "disk", &column(&body), Some(&back_button(&self.nav)), None, true)
    }

    pub fn pick_disk(self: &Rc<Self>, d: Shared<Disk>) {
        self.st.borrow_mut().disk = Some(d.clone());
        let (skips, along, asked) = {
            let dd = d.borrow();
            (skips_method(&dd), options(&dd).alongside.0, dd.alongside_refused.is_some())
        };
        if skips {
            self.st.borrow_mut().mode = Some("erase".into());
            match self.passphrase_page() {
                Ok(p) => self.nav.push(&p),
                Err(e) => report(&e),
            }
        } else if along && !asked {
            // whether installing beside what is there would leave it unable
            // to start is on the shared ESP, which only the backend can read
            self.nav.push(&self.checking_page());
            let argv = backend_argv("alongside", &d.borrow(), &["--plan-only".into()]);
            let d2 = d.clone();
            let r = self.run(argv, Box::new(move |me, events, _code| me.checked(&d2, &events)), None);
            if let Err(e) = r {
                report(&e)
            }
        } else {
            let page = self.method_page(&d);
            self.nav.push(&page);
        }
    }

    fn checked(self: &Rc<Self>, d: &Shared<Disk>, events: &[Py]) {
        self.nav.pop();
        match alongside_refusal(events) {
            Ok(r) => d.borrow_mut().alongside_refused = Some(r),
            Err(e) => return report(&e),
        }
        let page = self.method_page(d);
        self.nav.push(&page);
    }

    fn checking_page(&self) -> adw::NavigationPage {
        let spin = adw::Spinner::builder().width_request(48).height_request(48).halign(gtk::Align::Center).build();
        let page = nav_page(
            "Checking",
            "checking",
            &column(&[spin.upcast(), label("Checking the disk…", &["in-lede"]).upcast()]),
            None,
            None,
            true,
        );
        // its caller pops this page itself: a Back here would pop the one under it
        page.set_can_pop(false);
        page
    }

    fn method_page(self: &Rc<Self>, d: &Shared<Disk>) -> adw::NavigationPage {
        let dd = d.borrow().clone();
        let opts = options(&dd);
        let listbox = gtk::ListBox::builder()
            .css_classes(classes(&["boxed-list"]))
            .selection_mode(gtk::SelectionMode::None)
            .build();
        for mode in ["alongside", "erase"] {
            let (ok, why) = opts.get(mode).clone();
            let r = row(&method_title(&dd, mode), Some(&why)).activatable(ok).sensitive(ok).build();
            if ok {
                r.add_suffix(&gtk::Image::builder().icon_name("go-next-symbolic").build());
            }
            if mode == "erase" {
                r.add_css_class("in-erase");
            }
            let me = self.clone();
            r.connect_activated(move |_| me.pick_mode(mode));
            listbox.append(&r);
        }
        let head = if opts.alongside.0 {
            let keep = if dd.holds == "Windows" || dd.holds == "Linux" { dd.holds } else { "your files" };
            format!("Keep {keep}, or erase the disk?")
        } else {
            "How should Pulsar use this disk?".into()
        };
        nav_page(
            "How",
            "method",
            &column(&[
                label(&head, &["in-title"]).upcast(),
                label(&format!("{} · {}", dd.name, identity(&dd)), &["in-note"]).upcast(),
                spacer(6),
                listbox.upcast(),
            ]),
            Some(&back_button(&self.nav)),
            None,
            true,
        )
    }

    fn pick_mode(self: &Rc<Self>, mode: &str) {
        self.st.borrow_mut().mode = Some(mode.into());
        let confirm = {
            let st = self.st.borrow();
            st.disk.as_ref().is_some_and(|d| needs_erase_confirm(&d.borrow()))
        };
        if mode == "erase" && confirm {
            match self.erase_page() {
                Ok(p) => self.nav.push(&p),
                Err(e) => report(&e),
            }
        } else {
            match self.passphrase_page() {
                Ok(p) => self.nav.push(&p),
                Err(e) => report(&e),
            }
        }
    }

    fn disk(&self) -> Result<Disk, PyErr> {
        match &self.st.borrow().disk {
            Some(d) => Ok(d.borrow().clone()),
            None => Err(PyErr::new("TypeError", "'NoneType' object is not subscriptable".into())),
        }
    }

    pub fn erase_page(self: &Rc<Self>) -> Result<adw::NavigationPage, PyErr> {
        let d = self.disk()?;
        let parts = gtk::ListBox::builder()
            .css_classes(classes(&["boxed-list"]))
            .selection_mode(gtk::SelectionMode::None)
            .build();
        for p in &d.partitions {
            parts.append(&row(&p.what, Some(&human(p.size))).build());
        }
        let sure = gtk::CheckButton::builder()
            .label(format!("Yes, delete everything on {}", d.name))
            .halign(gtk::Align::Center)
            .build();
        let go = gtk::Button::builder()
            .label("Next")
            .css_classes(classes(&["suggested-action", "in-pill"]))
            .sensitive(false)
            .build();
        {
            let go = go.clone();
            sure.connect_toggled(move |b| go.set_sensitive(b.is_active()));
        }
        {
            let me = self.clone();
            go.connect_clicked(move |_| match me.passphrase_page() {
                Ok(p) => me.nav.push(&p),
                Err(e) => report(&e),
            });
        }
        Ok(nav_page(
            "Erase",
            "erase",
            &column(&[
                gtk::Image::builder()
                    .icon_name("dialog-warning-symbolic")
                    .pixel_size(48)
                    .css_classes(classes(&["in-danger"]))
                    .build()
                    .upcast(),
                label(&format!("Erase {}?", d.name), &["in-title"]).upcast(),
                label(&format!("{} · {}", identity(&d), d.path_text()), &["in-note"]).upcast(),
                spacer(4),
                label(
                    "The whole disk will be formatted for Pulsar, and that can't be undone. These partitions and everything in them will be deleted:",
                    &["in-lede"],
                )
                .upcast(),
                parts.upcast(),
                sure.upcast(),
                label("Nothing is deleted until you press Erase and Install on the last step.", &["in-note"]).upcast(),
            ]),
            Some(&back_button(&self.nav)),
            Some(&go),
            true,
        ))
    }

    pub fn passphrase_page(self: &Rc<Self>) -> Result<adw::NavigationPage, PyErr> {
        self.st.borrow_mut().encrypt = true;
        let switch = adw::SwitchRow::builder()
            .use_markup(false)
            .title("Encrypt the disk")
            .active(true)
            .subtitle("Recommended: protects your files if the computer is lost or stolen")
            .build();
        self.st.borrow_mut().encrypt_row = Some(switch.clone());
        let choice = gtk::ListBox::builder()
            .css_classes(classes(&["boxed-list"]))
            .selection_mode(gtk::SelectionMode::None)
            .build();
        choice.append(&switch);
        let a = adw::PasswordEntryRow::builder().use_markup(false).title("Passphrase").build();
        let b = adw::PasswordEntryRow::builder().use_markup(false).title("Confirm passphrase").build();
        let group = gtk::ListBox::builder()
            .css_classes(classes(&["boxed-list"]))
            .selection_mode(gtk::SelectionMode::None)
            .build();
        group.append(&a);
        group.append(&b);
        let hint = label(passphrase_hint("", ""), &["in-note"]);
        // the startup screen unlocks with the keys typed here: it must
        // use the same layout (rd.vconsole.keymap), and the page says which
        let srcs = input_sources();
        let (layout, variant) = current_layout(&srcs);
        {
            let mut st = self.st.borrow_mut();
            st.layout = Some(layout.clone());
            st.variant = Some(variant.clone());
        }
        let keymap = console_keymap(&layout, &variant, Path::new(KBD_MAP))?;
        self.st.borrow_mut().keymap = Some(keymap);
        let kbd = label(
            &format!("Keyboard layout: {}.", layout_name(&layout, &variant, Path::new(XKB_RULES))),
            &["in-note"],
        );
        let nxt = gtk::Button::builder()
            .label("Next")
            .css_classes(classes(&["suggested-action", "in-pill"]))
            .sensitive(false)
            .build();

        let (t, l) = passphrase_heading(true);
        let title = label(t, &["in-title"]);
        let lede = label(l, &["in-lede"]);

        let check: Rc<dyn Fn()> = {
            let me = self.clone();
            let (switch, a, b, title, lede, group, hint, kbd, nxt) =
                (switch.clone(), a.clone(), b.clone(), title.clone(), lede.clone(), group.clone(), hint.clone(), kbd.clone(), nxt.clone());
            Rc::new(move || {
                let encrypt = switch.is_active();
                me.st.borrow_mut().encrypt = encrypt;
                title.set_label(passphrase_heading(encrypt).0);
                lede.set_label(passphrase_heading(encrypt).1);
                group.set_visible(encrypt);
                hint.set_visible(encrypt);
                kbd.set_visible(encrypt);
                let (ta, tb) = (a.text().to_string(), b.text().to_string());
                nxt.set_sensitive(!encrypt || passphrase_problem(&ta, &tb).is_none());
                hint.set_label(passphrase_hint(&ta, &tb));
                if !tb.is_empty() && ta != tb && ta.chars().count() >= 8 {
                    b.add_css_class("error");
                } else {
                    b.remove_css_class("error");
                }
            })
        };
        {
            let check = check.clone();
            a.connect_changed(move |_| check());
        }
        {
            let check = check.clone();
            b.connect_changed(move |_| check());
        }
        {
            let check = check.clone();
            switch.connect_active_notify(move |_| check());
        }
        {
            let b = b.clone();
            a.connect_entry_activated(move |_| {
                b.grab_focus();
            });
        }
        {
            let nxt = nxt.clone();
            b.connect_entry_activated(move |_| {
                if nxt.is_sensitive() {
                    nxt.emit_clicked();
                }
            });
        }
        {
            let me = self.clone();
            let a = a.clone();
            nxt.connect_clicked(move |_| {
                let encrypt = me.st.borrow().encrypt;
                me.plan(if encrypt { Some(a.text().to_string()) } else { None });
            });
        }
        let page = nav_page(
            "Passphrase",
            "passphrase",
            &column(&[
                title.upcast(),
                lede.upcast(),
                choice.upcast(),
                group.upcast(),
                hint.upcast(),
                kbd.upcast(),
            ]),
            Some(&back_button(&self.nav)),
            Some(&nxt),
            true,
        );
        page.connect_shown(move |_| {
            a.grab_focus();
        });
        Ok(page)
    }

    // ------------------------------------------- plan, then install

    fn backend(&self, args: &[Py]) -> Result<Vec<Py>, PyErr> {
        let d = self.disk()?;
        // a mode not chosen is None, which shlex.join refuses
        let mode = self.st.borrow().mode.clone().map_or(Py::None, Py::Str);
        Ok(backend_argv_py(&mode, &d, args))
    }

    pub fn plan(self: &Rc<Self>, passphrase: Option<String>) {
        self.st.borrow_mut().passphrase = passphrase;
        self.nav.push(&self.checking_page());
        let encrypt = self.st.borrow().encrypt;
        let mut args = vec![Py::Str("--plan-only".into())];
        if !encrypt {
            args.push(Py::Str("--no-encrypt".into()));
        }
        let r = self
            .backend(&args)
            .and_then(|argv| self.run(argv, Box::new(|me, events, code| me.planned(&events, code)), None));
        if let Err(e) = r {
            report(&e)
        }
    }

    fn planned(self: &Rc<Self>, events: &[Py], code: i32) {
        self.nav.pop();
        let r = (|| -> Result<(), PyErr> {
            let ev = first_stage(events, "plan")?;
            match ev {
                Some(ev) if code == 0 => {
                    let page = self.summary_page(index(ev, "plan")?, Some(ev))?;
                    self.nav.push(&page);
                }
                _ => {
                    let page = self.failed_page(&error_of(events)?, &Known::of("unchanged", None), true)?;
                    self.nav.push(&page);
                }
            }
            Ok(())
        })();
        if let Err(e) = r {
            report(&e)
        }
    }

    pub fn summary_page(self: &Rc<Self>, plan: &Py, boot: Option<&Py>) -> Result<adw::NavigationPage, PyErr> {
        let d = self.disk()?;
        let mut root = None;
        for p in py_iter(plan)? {
            let starts = match index(&p, "type")? {
                Py::Str(s) => s.starts_with("root"),
                v => return Err(PyErr::new("AttributeError", format!("'{}' object has no attribute 'startswith'", type_name(v)))),
            };
            if starts {
                root = Some(p);
                break;
            }
        }
        let (mode, encrypt) = {
            let st = self.st.borrow();
            (st.mode.clone().unwrap_or_default(), st.encrypt)
        };
        let destroys = install_destroys(&mode, &d);
        let space = match &root {
            Some(r) if truthy(r) => human_py(index(r, "raw_size")?)?,
            _ => "Unknown".into(),
        };
        let mut rows: Vec<(&str, String)> = vec![
            ("Disk", format!("{}\n{} · {}", d.name, identity(&d), d.path_text())),
            ("Space for Pulsar", space),
            ("Encryption", encryption_summary(encrypt)),
        ];
        // an erase says so first, in red, above everything else; an
        // install that deletes nothing says what it does in the list
        let empty = Py::Dict(Default::default());
        let boot = boot.filter(|b| truthy(b)).unwrap_or(&empty);
        if let Some(happens) = what_happens(&mode, &d, boot)? {
            rows.insert(1, ("What happens", happens));
        }
        let listbox = gtk::ListBox::builder()
            .css_classes(classes(&["boxed-list"]))
            .selection_mode(gtk::SelectionMode::None)
            .build();
        for (k, v) in &rows {
            listbox.append(&row(k, Some(v)).subtitle_selectable(true).css_classes(classes(&["property"])).build());
        }
        // red only when Install deletes something: never for an empty disk
        let go = gtk::Button::builder()
            .label(install_button(&mode, &d))
            .css_classes(classes(&[if destroys { "destructive-action" } else { "suggested-action" }, "in-pill"]))
            .build();
        {
            let me = self.clone();
            go.connect_clicked(move |_| {
                if let Err(e) = me.install() {
                    report(&e)
                }
            });
        }
        let mut head: Vec<gtk::Widget> =
            vec![label(if destroys { "Ready to erase and install" } else { "Ready to install" }, &["in-title"]).upcast()];
        if destroys {
            head.push(callout(&format!("{} will be erased", d.name), &erase_warning(&d)).upcast());
        }
        head.push(listbox.upcast());
        Ok(nav_page("Ready", "summary", &column(&head), Some(&back_button(&self.nav)), Some(&go), true))
    }

    pub fn install(self: &Rc<Self>) -> Result<(), PyErr> {
        self.st.borrow_mut().key_path = None;
        if self.st.borrow().encrypt {
            let dir = std::env::var_os("XDG_RUNTIME_DIR").map(|d| String::from_utf8_lossy(std::os::unix::ffi::OsStrExt::as_bytes(d.as_os_str())).into_owned());
            let (mut f, path) = sys::mkstemp("pulsar-key-", dir.as_deref())?;
            self.st.borrow_mut().key_path = Some(path.clone());
            let pass = self.st.borrow().passphrase.clone();
            let pass = pass.ok_or_else(|| PyErr::new("AttributeError", "'NoneType' object has no attribute 'encode'".into()))?;
            // os.write: one write
            f.write(pass.as_bytes()).map_err(|e| os_err(&e, None))?;
            drop(f);
        }
        let percent = label("0%", &["in-percent"]);
        let bar = gtk::ProgressBar::builder().fraction(0.0).css_classes(classes(&["in-bar"])).build();
        let stage = label("Getting ready", &["in-lede"]);
        let logline = label_with("", &["in-log"], 0.5).ellipsize(gtk::pango::EllipsizeMode::End).lines(1).build();
        let clock = label(&elapsed(0), &["in-note"]);
        {
            let mut st = self.st.borrow_mut();
            st.passphrase = None;
            st.started = Some(Instant::now());
            st.installing = true;
            st.in_install = false;
            st.anim = None;
            st.percent = Some(percent.clone());
            st.bar = Some(bar.clone());
            st.stage = Some(stage.clone());
            st.logline = Some(logline.clone());
            st.clock = Some(clock.clone());
        }
        let page = nav_page(
            "Installing",
            "installing",
            &column(&[
                percent.upcast(),
                bar.upcast(),
                stage.upcast(),
                logline.upcast(),
                spacer(18),
                label("Keep the computer on and the USB stick in until this finishes.", &["in-note"]).upcast(),
                clock.upcast(),
            ]),
            None,
            None,
            false,
        );
        page.set_can_pop(false);
        self.nav.push(&page);
        let tick = {
            let me = self.clone();
            glib::timeout_add_local(Duration::from_millis(500), move || {
                me.tick();
                glib::ControlFlow::Continue
            })
        };
        self.st.borrow_mut().tick = Some(tick);
        let payload = self.st.borrow().payload.clone();
        let mut extra: Vec<Py> = Vec::new();
        let size = get(&payload, "size")?;
        if let Some(s) = size.filter(|s| truthy(s)) {
            extra.push(Py::Str("--expected-bytes".into()));
            extra.push(Py::Str(py_str(s)));
        }
        let (keymap, layout, variant) = {
            let st = self.st.borrow();
            (st.keymap.clone(), st.layout.clone(), st.variant.clone())
        };
        extra.push(Py::Str("--keymap".into()));
        extra.push(Py::Str(keymap.ok_or_else(|| no_attr("keymap"))?));
        extra.push(Py::Str("--xkb-layout".into()));
        extra.push(Py::Str(layout.ok_or_else(|| no_attr("layout"))?));
        let variant = variant.ok_or_else(|| no_attr("variant"))?;
        if !variant.is_empty() {
            extra.push(Py::Str("--xkb-variant".into()));
            extra.push(Py::Str(variant));
        }
        let key_path = self.st.borrow().key_path.clone();
        let mut args: Vec<Py> = secret_args(key_path.as_deref()).into_iter().map(Py::Str).collect();
        args.push(Py::Str("--source-imgref".into()));
        args.push(index(&payload, "source")?.clone());
        args.push(Py::Str("--target-imgref".into()));
        args.push(index(&payload, "target")?.clone());
        args.extend(extra);
        let argv = self.backend(&args)?;
        self.run(
            argv,
            Box::new(|me, events, code| me.installed(&events, code)),
            Some(Box::new(|me, ev| me.progress(ev))),
        )
    }

    /// The bar moves to `to` over a moment, never back: each step
    /// of the backend is a slide, not a jump.
    fn glide(&self, to: f64) {
        let (bar, percent, anim) = {
            let st = self.st.borrow();
            (st.bar.clone(), st.percent.clone(), st.anim.clone())
        };
        let (bar, percent) = match (bar, percent) {
            (Some(b), Some(p)) => (b, p),
            _ => return,
        };
        let frm = bar.fraction();
        if to <= frm {
            return;
        }
        if let Some(anim) = anim {
            anim.skip();
        }
        let step = {
            let (bar, percent) = (bar.clone(), percent.clone());
            move |v: f64| {
                bar.set_fraction(v);
                percent.set_label(&format!("{}%", (v * 100.0) as i64));
            }
        };
        let anim = adw::TimedAnimation::builder()
            .widget(&bar)
            .value_from(frm)
            .value_to(to)
            .duration(600)
            .target(&adw::CallbackAnimationTarget::new(step))
            .build();
        self.st.borrow_mut().anim = Some(anim.clone());
        anim.play();
    }

    fn progress(&self, ev: &Py) -> Result<(), PyErr> {
        let st_v = get_or_none(ev, "stage")?;
        let encrypt = self.st.borrow().encrypt;
        let stages = stages(encrypt);
        hashable(st_v)?;
        if let Some((key, text, frac)) = stages.iter().find(|(k, _, _)| is(st_v, k)) {
            if let Some(stage) = self.st.borrow().stage.clone() {
                stage.set_label(text);
            }
            self.glide(*frac);
            self.st.borrow_mut().in_install = *key == "install";
        } else if contains(ev, "progress")? && self.st.borrow().in_install {
            let f = install_fraction_py(index(ev, "progress")?)?;
            self.glide(f);
        } else if contains(ev, "log")? {
            // the original called set_label: a method's TypeError, not a property's
            let text = method_str(index(ev, "log")?)?;
            if let Some(l) = self.st.borrow().logline.clone() {
                l.set_label(&text);
            }
        }
        Ok(())
    }

    fn tick(&self) {
        let (clock, started) = {
            let st = self.st.borrow();
            (st.clock.clone(), st.started)
        };
        if let (Some(clock), Some(started)) = (clock, started) {
            clock.set_label(&elapsed(started.elapsed().as_secs() as i64));
        }
    }

    fn installed(self: &Rc<Self>, events: &[Py], code: i32) {
        let (tick, key_path, pending) = {
            let mut st = self.st.borrow_mut();
            st.installing = false;
            (st.tick.take(), st.key_path.clone(), st.guard.pending)
        };
        if let Some(t) = tick {
            t.remove();
        }
        if let Some(k) = key_path.filter(|k| !k.is_empty()) {
            let _ = std::fs::remove_file(k);
        }
        if pending {
            // told to stop while it installed: it has finished, so go now
            self.app.quit();
            return;
        }
        let r = (|| -> Result<(), PyErr> {
            let done = first_stage(events, "done")?;
            match done {
                Some(done) if code == 0 && truthy(done) => {
                    let secs = self.st.borrow().started.map_or(0, |s| s.elapsed().as_secs() as i64);
                    let page = self.done_page(secs, done)?;
                    self.nav.push(&page);
                }
                _ => {
                    let error = error_of(events)?;
                    let page = self.failed_page(&error, &disk_state(events)?, false)?;
                    self.nav.push(&page);
                }
            }
            Ok(())
        })();
        if let Err(e) = r {
            report(&e)
        }
    }

    pub fn done_page(self: &Rc<Self>, _secs: i64, done: &Py) -> Result<adw::NavigationPage, PyErr> {
        let restart = gtk::Button::builder()
            .label("Restart Now")
            .css_classes(classes(&["suggested-action", "in-big"]))
            .halign(gtk::Align::Center)
            .build();
        restart.connect_clicked(|_| {
            if let Err(e) = sys::popen(&["systemctl", "reboot"]) {
                report(&e)
            }
        });
        let extra: Vec<gtk::Widget> = startup_notes(done)?.iter().map(|n| label(n, &["in-note"]).upcast()).collect();
        let encrypt = self.st.borrow().encrypt;
        let mut body: Vec<gtk::Widget> = vec![
            mark(120)?.upcast(),
            label("Pulsar is installed", &["in-display"]).upcast(),
            label("Restart the computer and remove the USB stick.", &["in-lede"]).upcast(),
            label(first_start(encrypt), &["in-note"]).upcast(),
        ];
        body.extend(extra);
        body.push(spacer(8));
        body.push(restart.clone().upcast());
        let page = nav_page("Done", "done", &column(&body), None, None, true);
        page.set_can_pop(false);
        page.connect_shown(move |_| {
            restart.grab_focus();
        });
        Ok(page)
    }

    pub fn failed_page(self: &Rc<Self>, error: &Py, known: &Known, planning: bool) -> Result<adw::NavigationPage, PyErr> {
        let head = if planning { "The install can't start" } else { "The install didn't finish" };
        let more = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).build();
        more.append(&label_with(&gstr(error, "label")?, &["in-log"], 0.0).selectable(true).max_width_chars(70).build());
        more.append(
            &label_with(
                &format!("The full log is in {} until the computer restarts.", config().log.display()),
                &["in-note"],
                0.0,
            )
            .selectable(true)
            .max_width_chars(70)
            .build(),
        );
        let details = gtk::Expander::builder().label("Details").halign(gtk::Align::Center).child(&more).build();
        let again = gtk::Button::builder()
            .label("Start Over")
            .css_classes(classes(&["suggested-action", "in-pill"]))
            .halign(gtk::Align::Center)
            .build();
        // the disk list is read again: a failed install may have changed what is on a disk
        {
            let me = self.clone();
            again.connect_clicked(move |_| me.start_over());
        }
        let mode = self.st.borrow().mode.clone().unwrap_or_default();
        let page = nav_page(
            "Problem",
            "failed",
            &column(&[
                label(head, &["in-title"]).upcast(),
                label(&failure_state(&mode, known, planning), &["in-lede"]).upcast(),
                details.upcast(),
                spacer(8),
                again.upcast(),
            ]),
            None,
            None,
            true,
        );
        page.set_can_pop(false);
        Ok(page)
    }

    // ------------------------------------------- the backend, async

    /// One line of LOG, stamped with the seconds since the app
    /// started. A log that can't be written never stops an install.
    pub fn note(&self, text: &str) {
        let mut st = self.st.borrow_mut();
        if st.logf.is_none() {
            match std::fs::OpenOptions::new().append(true).create(true).open(&config().log) {
                Ok(f) => st.logf = Some(f),
                Err(_) => return,
            }
            let header = format!("--- pulsar-installer, {}\n", sys::now_stamp());
            if let Some(f) = st.logf.as_mut() {
                if f.write_all(header.as_bytes()).is_err() {
                    return;
                }
            }
        }
        let line = format!("[{:7.1}s] {text}\n", st.log_t0.elapsed().as_secs_f64());
        if let Some(f) = st.logf.as_mut() {
            let _ = f.write_all(line.as_bytes());
        }
    }

    /// Run argv, read its JSON lines as they come, call done(events,
    /// exit code). The window stays responsive throughout. Everything
    /// it prints, stdout and stderr, goes to the log.
    fn run(self: &Rc<Self>, argv: Vec<Py>, done: Done, on_event: Option<OnEvent>) -> Result<(), PyErr> {
        let argv = argv_strs(&argv)?;
        self.note(&format!("$ {}", py::join(&argv)));
        let args: Vec<&OsStr> = argv.iter().map(OsStr::new).collect();
        let proc = gio::Subprocess::newv(&args, gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_PIPE)
            .map_err(|e| gerr(&e))?;
        let stream = gio::DataInputStream::new(&proc.stdout_pipe().expect("asked for stdout"));
        let errs = gio::DataInputStream::new(&proc.stderr_pipe().expect("asked for stderr"));
        let events: Shared<Vec<Py>> = Rc::new(RefCell::new(Vec::new()));
        let job = Rc::new(Job { proc, events, done, on_event });
        read_out(self.clone(), stream, job);
        read_err(self.clone(), errs);
        Ok(())
    }
}

struct Job {
    proc: gio::Subprocess,
    events: Shared<Vec<Py>>,
    done: Done,
    on_event: Option<OnEvent>,
}

/// A line from the backend, or None at its end. A line that isn't UTF-8
/// is said to be one, not an error: read_line_finish_utf8 raised on it, and
/// the install page stopped reading and never heard the end.
pub fn read_line(res: Result<Option<glib::GString>, glib::Error>) -> Option<String> {
    match res {
        Ok(t) => t.map(|t| t.to_string()),
        Err(_) => Some("(a line that is not UTF-8)".into()),
    }
}

/// read_line as the running original met it: its `except GLib.Error` names
/// GLib, which the original imports only inside main(), so a line that
/// isn't UTF-8 raised NameError there instead, and that reader stopped (on
/// stdout, the install page never heard the end). Kept as the original has
/// it; read_line above is what tests/installer-app.bats checks, with GLib
/// handed to it. Err is the exception.
pub(crate) fn read_line_running(res: Result<Option<glib::GString>, glib::Error>) -> Result<Option<String>, PyErr> {
    match res {
        Ok(t) => Ok(t.map(|t| t.to_string())),
        Err(_) => Err(PyErr::new("NameError", "name 'GLib' is not defined. Did you mean: 'GiB'?".into())),
    }
}

fn read_err(me: Rc<Installer>, src: gio::DataInputStream) {
    let src2 = src.clone();
    src.read_line_utf8_async(glib::Priority::DEFAULT, None::<&gio::Cancellable>, move |res| {
        match read_line_running(res) {
            Ok(Some(text)) => {
                me.note(&format!("stderr: {text}"));
                read_err(me, src2);
            }
            Ok(None) => {}
            Err(e) => report(&e),
        }
    });
}

fn read_out(me: Rc<Installer>, src: gio::DataInputStream, job: Rc<Job>) {
    let src2 = src.clone();
    src.read_line_utf8_async(glib::Priority::DEFAULT, None::<&gio::Cancellable>, move |res| {
        let text = match read_line_running(res) {
            Err(e) => return report(&e),
            Ok(Some(t)) => t,
            Ok(None) => {
                let job2 = job.clone();
                job.proc.wait_async(None::<&gio::Cancellable>, move |_| {
                    me.note(&format!("exit {}", job2.proc.exit_status()));
                    let events = job2.events.borrow().clone();
                    (job2.done)(&me, events, job2.proc.exit_status());
                });
                return;
            }
        };
        me.note(&text);
        let ev = match pyjson::loads_str(&text) {
            Ok(v) => v,
            Err(JsonError::Value(_)) => {
                let mut d = indexmap::IndexMap::new();
                d.insert("log".to_string(), Py::Str(text.clone()));
                Py::Dict(d)
            }
            Err(JsonError::Recursion(t)) => return report(&PyErr::new("RecursionError", t)),
        };
        job.events.borrow_mut().push(ev.clone());
        if let Some(on_event) = &job.on_event {
            if let Err(e) = on_event(&me, &ev) {
                return report(&e);
            }
        }
        read_out(me, src2, job);
    });
}

/// GNOME's input sources, most recent first, else as listed: [] without
/// the schema (or with it but without a key it should have).
fn input_sources() -> Vec<(String, String)> {
    let id = "org.gnome.desktop.input-sources";
    let schema = gio::SettingsSchemaSource::default().and_then(|s| s.lookup(id, true));
    let schema = match schema {
        Some(s) if s.has_key("mru-sources") && s.has_key("sources") => s,
        _ => return vec![],
    };
    let _ = schema;
    let src = gio::Settings::new(id);
    let read = |k: &str| src.value(k).get::<Vec<(String, String)>>().unwrap_or_default();
    let mru = read("mru-sources");
    if mru.is_empty() {
        read("sources")
    } else {
        mru
    }
}

thread_local! {
    static INSTALLER: RefCell<Option<Rc<Installer>>> = const { RefCell::new(None) };
}

/// Each page in turn, saved as it renders. The fake backend's events
/// drive the installing page; disks come from PULSAR_INSTALLER_LSBLK.
fn shoot(win: &Rc<Installer>, shots: &Path) -> Result<(), PyErr> {
    std::fs::create_dir_all(shots).map_err(|e| os_err(&e, Some(shots)))?;
    win.nav.set_animate_transitions(false);
    let found = disks(&read_lsblk()?)?;
    let d = found
        .iter()
        .find(|x| x.holds == "Windows" && options(x).alongside.0)
        .or_else(|| found.first())
        .cloned()
        .ok_or_else(|| PyErr::new("IndexError", "list index out of range".into()))?;
    let d = Rc::new(RefCell::new(d));
    let mut root = indexmap::IndexMap::new();
    root.insert("type".to_string(), Py::Str("root-x86-64".into()));
    root.insert("raw_size".to_string(), Py::Int((d.borrow().free - 2 * GIB).to_string()));
    let plan = Rc::new(Py::List(vec![Py::Dict(root)]));
    let dict = |k: &str, v: Py| {
        let mut m = indexmap::IndexMap::new();
        m.insert(k.to_string(), v);
        Py::Dict(m)
    };

    let summary = {
        let (w, plan) = (win.clone(), plan.clone());
        move |mode: &str, encrypt: bool| -> Result<(), PyErr> {
            {
                let mut st = w.st.borrow_mut();
                st.mode = Some(mode.into());
                st.encrypt = encrypt;
                st.passphrase = if encrypt { Some("x".repeat(8)) } else { None };
            }
            let mut boot = indexmap::IndexMap::new();
            boot.insert("windows".to_string(), Py::Bool(true));
            let page = w.summary_page(&plan, Some(&Py::Dict(boot)))?;
            w.nav.push(&page);
            Ok(())
        }
    };
    type Step = (&'static str, Box<dyn Fn() -> Result<(), PyErr>>);
    let w = win.clone();
    let steps: Vec<Step> = vec![
        ("welcome", Box::new(|| Ok(()))),
        ("disks", {
            let w = w.clone();
            Box::new(move || {
                let p = w.disk_page();
                w.nav.push(&p);
                Ok(())
            })
        }),
        ("method", {
            let (w, d) = (w.clone(), d.clone());
            Box::new(move || {
                w.pick_disk(d.clone());
                Ok(())
            })
        }),
        ("erase", {
            let w = w.clone();
            Box::new(move || {
                w.st.borrow_mut().mode = Some("erase".into());
                let p = w.erase_page()?;
                w.nav.push(&p);
                Ok(())
            })
        }),
        ("passphrase", {
            let w = w.clone();
            Box::new(move || {
                let p = w.passphrase_page()?;
                w.nav.push(&p);
                Ok(())
            })
        }),
        ("passphrase-off", {
            let w = w.clone();
            Box::new(move || {
                let row = w.st.borrow().encrypt_row.clone();
                if let Some(r) = row {
                    r.set_active(false);
                }
                Ok(())
            })
        }),
        ("summary-erase-off", {
            let s = summary.clone();
            Box::new(move || s("erase", false))
        }),
        ("done-off", {
            let w = w.clone();
            let ev = dict("windows_entry", Py::Bool(false));
            Box::new(move || {
                let p = w.done_page(187, &ev)?;
                w.nav.push(&p);
                Ok(())
            })
        }),
        ("summary-erase", {
            let (w, s) = (w.clone(), summary.clone());
            Box::new(move || {
                w.nav.replace(&[w.welcome()]);
                s("erase", true)
            })
        }),
        ("summary", {
            let (w, s) = (w.clone(), summary.clone());
            Box::new(move || {
                w.nav.pop();
                s("alongside", true)
            })
        }),
        ("installing", {
            let w = w.clone();
            Box::new(move || w.install())
        }),
        ("done", {
            let w = w.clone();
            let ev = dict("windows_entry", Py::Bool(true));
            Box::new(move || {
                let p = w.done_page(187, &ev)?;
                w.nav.push(&p);
                Ok(())
            })
        }),
        ("failed", {
            let w = w.clone();
            Box::new(move || {
                let p = w.failed_page(
                    &Py::Str("unshare exited 1: error: Installing to filesystem: no space left on device".into()),
                    &Known::of("removed", Some("boot_files")),
                    false,
                )?;
                w.nav.push(&p);
                Ok(())
            })
        }),
    ];
    // the pages whose mark rises in: shot once it has
    let slow = |name: &str| match name {
        "welcome" | "done" | "done-off" => 1400,
        "installing" => 4000,
        _ => 700,
    };
    let steps = Rc::new(steps);
    let shots = shots.to_path_buf();

    fn save(win: &Installer, shots: &Path, name: &str, n: usize) {
        let (w, h) = (win.win.width(), win.win.height());
        let snap = gtk::Snapshot::new();
        gtk::WidgetPaintable::new(Some(&win.win)).snapshot(&snap, w as f64, h as f64);
        let path = shots.join(format!("{n:02}-{name}.png"));
        #[cfg(feature = "drive")]
        crate::drive::dump_tree(&win.win, &path.with_extension("txt"));
        if let Some(node) = snap.to_node() {
            if let Some(r) = win.win.renderer() {
                let tex = r.render_texture(&node, Some(&graphene::Rect::new(0.0, 0.0, w as f32, h as f32)));
                let _ = tex.save_to_png(&path);
            }
        }
    }

    fn step(win: Rc<Installer>, steps: Rc<Vec<Step>>, shots: PathBuf, slow: fn(&str) -> u64, i: usize) {
        if i > 0 {
            save(&win, &shots, steps[i - 1].0, i);
        }
        if i == steps.len() {
            win.st.borrow_mut().installing = false;
            win.app.quit();
            return;
        }
        if let Err(e) = (steps[i].1)() {
            return report(&e);
        }
        // installing: let the fake backend's stages arrive first
        let ms = slow(steps[i].0);
        glib::timeout_add_local_once(Duration::from_millis(ms), move || step(win, steps, shots, slow, i + 1));
    }
    let win2 = win.clone();
    glib::timeout_add_local_once(Duration::from_millis(100), move || step(win2, steps, shots, slow, 0));
    Ok(())
}

/// The original's main(): argv's --shots, the app, its window.
pub fn main() -> i32 {
    sys::start();
    if let Err(e) = config_result() {
        report(e);
        return 1;
    }
    let argv: Vec<String> = std::env::args_os().map(|a| a.to_string_lossy().into_owned()).collect();
    let shots = match argv.iter().position(|a| a == "--shots") {
        Some(i) => match argv.get(i + 1) {
            Some(p) => Some(PathBuf::from(path_str(p))),
            None => {
                report(&PyErr::new("IndexError", "list index out of range".into()));
                return 1;
            }
        },
        None => None,
    };
    let app = adw::Application::builder().application_id("digital.arclight.Pulsar.Installer").build();
    app.connect_activate(move |a| {
        let existing = if a.active_window().is_some() { INSTALLER.with(|i| i.borrow().clone()) } else { None };
        let win = match existing {
            Some(w) => w,
            None => match Installer::new(a) {
                Ok(w) => {
                    INSTALLER.with(|i| *i.borrow_mut() = Some(w.clone()));
                    w
                }
                Err(e) => return report(&e),
            },
        };
        win.win.present();
        #[cfg(feature = "drive")]
        if crate::drive::start(&win) {
            return;
        }
        if let Some(shots) = &shots {
            if let Err(e) = shoot(&win, shots) {
                report(&e)
            }
        }
    });
    let argv0 = argv.first().cloned().unwrap_or_default();
    i32::from(app.run_with_args(&[argv0]))
}
