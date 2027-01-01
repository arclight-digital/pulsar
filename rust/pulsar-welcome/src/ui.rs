//! The welcome's windows: the six-page tour (Welcome) and the release's
//! notes (WhatsNew).

use crate::logic::{self, AgentRow};
use crate::whats_new::{here, Notes};
use adw::prelude::*;
use gtk::{gdk, gdk_pixbuf, gio, glib};
use pulsar_theme_cards::{self as cards, ThemeCard};
use std::cell::{Cell, RefCell};
use std::ffi::OsString;
use std::rc::{Rc, Weak};

const CSS: &str = "
.wl-display { font-weight: 800; font-size: 3.1em; letter-spacing: -0.02em; }
.wl-title { font-weight: 800; font-size: 2.3em; letter-spacing: -0.015em; }
.wl-tagline { font-size: 1.3em; }
.wl-lede { font-size: 1.12em; opacity: 0.78; }
.wl-kicker { font-weight: 800; font-size: 0.78em; letter-spacing: 0.16em; color: var(--accent-color); }
.wl-h { font-weight: 800; font-size: 1.12em; }
.wl-body { opacity: 0.78; }
.wl-fact { padding: 14px 18px; border-radius: 18px; background-color: alpha(currentColor, 0.05); }
.wl-fact-icon { color: var(--accent-color); }
.wl-cmd { font-family: monospace; font-size: 0.95em; padding: 4px 10px; border-radius: 8px;
          background-color: alpha(var(--accent-bg-color), 0.16); color: var(--accent-color); }
.wl-rule { min-height: 1px; background-color: alpha(currentColor, 0.10); }
.wl-pill { padding: 10px 26px; border-radius: 999px; font-weight: 800; }
.wl-start { padding: 14px 44px; border-radius: 999px; font-weight: 800; font-size: 1.15em; }
.wl-mark { opacity: 0; transform: translateY(14px) scale(0.96);
           transition: opacity 700ms ease-out, transform 900ms cubic-bezier(0.16, 1, 0.3, 1); }
.wl-mark.in { opacity: 1; transform: none; }
.wl-rise { opacity: 0; transition: opacity 900ms ease-out 250ms; }
.wl-rise.in { opacity: 1; }
.wl-switchrow { padding: 10px 16px; border-radius: 999px; background-color: alpha(currentColor, 0.05); }
.wl-bottom { padding: 14px 22px 18px; }
.wl-note { opacity: 0.62; font-size: 0.92em; }
@media (prefers-reduced-motion: reduce) {
    .wl-mark { transform: none; transition: none; }
    .wl-rise { transition: none; }
}
";

/// A label: centered (and center-justified) at xalign 0.5, else left-justified.
fn label_b(text: &str, cls: &[&str], xalign: f32, wrap: bool) -> gtk::builders::LabelBuilder {
    gtk::Label::builder()
        .label(text)
        .css_classes(cls.iter().map(|c| c.to_string()).collect::<Vec<_>>())
        .xalign(xalign)
        .wrap(wrap)
        .justify(if xalign == 0.5 { gtk::Justification::Center } else { gtk::Justification::Left })
}

fn label(text: &str, cls: &[&str], xalign: f32) -> gtk::Label {
    label_b(text, cls, xalign, true).build()
}

fn markup(text: &str, cls: &[&str], xalign: f32) -> gtk::Label {
    let lb = label("", cls, xalign);
    lb.set_markup(text);
    lb
}

fn page(children: &[&gtk::Widget], width: i32, top: i32) -> gtk::ScrolledWindow {
    let bx = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(14)
        .valign(gtk::Align::Center)
        .margin_top(top)
        .margin_bottom(24)
        .margin_start(32)
        .margin_end(32)
        .build();
    for c in children {
        bx.append(*c);
    }
    let clamp = adw::Clamp::builder().child(&bx).maximum_size(width).tightening_threshold(width - 80).build();
    gtk::ScrolledWindow::builder()
        .child(&clamp)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .hexpand(true)
        .propagate_natural_height(false)
        .build()
}

fn spacer(h: i32) -> gtk::Widget {
    gtk::Box::builder().height_request(h).build().upcast()
}

fn icon(name: &str) -> gtk::Image {
    gtk::Image::builder()
        .icon_name(name)
        .pixel_size(28)
        .valign(gtk::Align::Start)
        .css_classes(["wl-fact-icon"])
        .margin_top(2)
        .build()
}

/// One plain statement with an icon: not a list row, a small panel.
fn fact(icon_name: &str, head: &str, body: &str) -> gtk::Box {
    let b = gtk::Box::builder().spacing(16).css_classes(["wl-fact"]).build();
    b.append(&icon(icon_name));
    let txt = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(4).hexpand(true).build();
    txt.append(&label(head, &["wl-h"], 0.0));
    txt.append(&markup(body, &["wl-body"], 0.0));
    b.append(&txt);
    b
}

fn command(cmd: &str, what: &str) -> gtk::Box {
    let row = gtk::Box::builder().spacing(14).build();
    row.append(
        &gtk::Label::builder()
            .label(cmd)
            .css_classes(["wl-cmd"])
            .valign(gtk::Align::Center)
            .width_chars(16)
            .xalign(0.0)
            .build(),
    );
    row.append(&label_b(what, &["wl-body"], 0.0, true).hexpand(true).valign(gtk::Align::Center).build());
    row
}

/// What's new: each section of the notes under an icon of its own
const SECTION_ICONS: [(&str, &str); 11] = [
    ("agents", "digital.arclight.Pulsar.Agents-symbolic"),
    ("pulsar commands", "system-search-symbolic"),
    ("screen", "edit-copy-symbolic"),
    ("gaming", "input-gaming-symbolic"),
    ("desktop", "preferences-desktop-appearance-symbolic"),
    ("installer", "drive-harddisk-symbolic"),
    ("themes", "applications-graphics-symbolic"),
    ("glass and light", "weather-clear-symbolic"),
    ("crashes", "dialog-warning-symbolic"),
    ("under the hood", "emblem-system-symbolic"),
    ("pulsar settings", "preferences-system-symbolic"),
];

/// The icon a section of the notes is shown under: by its heading, lowercased.
pub fn section_icon(heading: &str) -> &'static str {
    let h = heading.to_lowercase();
    SECTION_ICONS.iter().find(|(k, _)| *k == h).map(|(_, i)| *i).unwrap_or("starred-symbolic")
}

/// One section of the notes: its heading over its points, in a panel.
fn section(heading: &str, items: &[String]) -> gtk::Box {
    let b = gtk::Box::builder().spacing(16).css_classes(["wl-fact"]).build();
    b.append(&icon(section_icon(heading)));
    let txt = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(8).hexpand(true).build();
    txt.append(&label(heading, &["wl-h"], 0.0));
    for item in items {
        txt.append(&markup(item, &["wl-body"], 0.0));
    }
    b.append(&txt);
    b
}

fn add_css(text: &str, priority: u32) -> Option<gtk::CssProvider> {
    let prov = gtk::CssProvider::new();
    prov.load_from_string(text);
    let d = gdk::Display::default()?;
    gtk::style_context_add_provider_for_display(&d, &prov, priority);
    Some(prov)
}

fn grab_focus_idle(w: &impl IsA<gtk::Widget>) {
    let w = w.clone().upcast::<gtk::Widget>();
    glib::idle_add_local_once(move || {
        w.grab_focus();
    });
}

/// An error dialog with one Close button.
fn alert(parent: &impl IsA<gtk::Widget>, heading: &str, body: &str) {
    let d = adw::AlertDialog::new(Some(heading), Some(body));
    d.add_response("close", "Close");
    d.present(Some(parent));
}

/// The last 600 characters of a command's output for a dialog, or
/// `fallback` when it printed nothing
fn said(out: &str, fallback: String) -> String {
    let s = out.trim();
    let n = s.chars().count();
    let t: String = s.chars().skip(n.saturating_sub(600)).collect();
    if t.is_empty() {
        fallback
    } else {
        t
    }
}

/// Run argv with its output (stderr merged) collected, then done(whether it
/// succeeded, the output); a command that can't start is done(false, why).
fn run_cmd(argv: &[OsString], done: impl FnOnce(bool, String) + 'static) {
    let args: Vec<&std::ffi::OsStr> = argv.iter().map(|a| a.as_os_str()).collect();
    let proc = match gio::Subprocess::newv(&args, gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_MERGE) {
        Ok(p) => p,
        Err(e) => {
            done(false, e.message().to_string());
            return;
        }
    };
    let p = proc.clone();
    proc.communicate_utf8_async(None, None::<&gio::Cancellable>, move |r| {
        let out = match r {
            Ok((o, _)) => o.map(|s| s.to_string()).unwrap_or_default(),
            Err(e) => e.message().to_string(),
        };
        done(p.is_successful(), out);
    });
}

/// Run argv, streaming each stdout/stderr line to `on_line`, then `done(ok, full_output)`.
fn run_cmd_stream(
    argv: &[OsString],
    on_line: impl Fn(&str) + 'static,
    done: impl FnOnce(bool, String) + 'static,
) {
    let args: Vec<&std::ffi::OsStr> = argv.iter().map(|a| a.as_os_str()).collect();
    let proc = match gio::Subprocess::newv(&args, gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_MERGE) {
        Ok(p) => p,
        Err(e) => {
            done(false, e.message().to_string());
            return;
        }
    };
    let Some(pipe) = proc.stdout_pipe() else {
        done(false, "could not read command output".into());
        return;
    };
    let stream = gio::DataInputStream::new(&pipe);
    let buf = Rc::new(RefCell::new(String::new()));
    let on_line = Rc::new(on_line);
    let done = Rc::new(RefCell::new(Some(done)));
    fn read_next(
        proc: gio::Subprocess,
        stream: gio::DataInputStream,
        buf: Rc<RefCell<String>>,
        on_line: Rc<dyn Fn(&str)>,
        done: Rc<RefCell<Option<Box<dyn FnOnce(bool, String)>>>>,
    ) {
        let s2 = stream.clone();
        stream.read_line_utf8_async(glib::Priority::DEFAULT, None::<&gio::Cancellable>, move |res| {
            match res {
                Ok(Some(line)) => {
                    let text = line.to_string();
                    buf.borrow_mut().push_str(&text);
                    buf.borrow_mut().push('\n');
                    on_line(&text);
                    read_next(proc, s2, buf, on_line, done);
                }
                _ => {
                    let p2 = proc.clone();
                    proc.wait_async(None::<&gio::Cancellable>, move |_| {
                        if let Some(cb) = done.borrow_mut().take() {
                            let out = std::mem::take(&mut *buf.borrow_mut());
                            cb(p2.is_successful(), out);
                        }
                    });
                }
            }
        });
    }
    let done_box: Rc<RefCell<Option<Box<dyn FnOnce(bool, String)>>>> =
        Rc::new(RefCell::new(done.borrow_mut().take().map(|f| Box::new(f) as Box<dyn FnOnce(bool, String)>)));
    read_next(proc, stream, buf, on_line, done_box);
}

/// A terminal on the agent's own command, in $HOME.
fn open_terminal(cmd: &str) {
    // no home folder: no terminal
    let home = match logic::home() {
        Ok(h) => h.into_os_string(),
        Err(e) => return pulsar_theme::sys::eprint(&format!("pulsar-welcome: {e}")),
    };
    let argv: [&std::ffi::OsStr; 7] =
        ["ptyxis".as_ref(), "-s".as_ref(), "--new-window".as_ref(), "-d".as_ref(), &home, "-x".as_ref(), cmd.as_ref()];
    if let Err(e) = gio::Subprocess::newv(&argv, gio::SubprocessFlags::NONE) {
        pulsar_theme::sys::eprint(&format!("pulsar-welcome: could not open a terminal: {}", e.message()));
    }
}

// ------------------------------------------------------------ what's new ----

/// What changed in this release, from its notes: one scrolling page.
fn whats_new(
    app: &adw::Application,
    n: &Notes,
    welcome_ref: Rc<RefCell<Option<Weak<Welcome>>>>,
) -> adw::ApplicationWindow {
    let win = adw::ApplicationWindow::builder()
        .application(app)
        .title(format!("What's New in Pulsar {}", n.release))
        .default_width(860)
        .default_height(780)
        .build();
    cards::install_css();
    add_css(CSS, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    let tv = adw::ToolbarView::builder()
        .top_bar_style(adw::ToolbarStyle::Flat)
        .bottom_bar_style(adw::ToolbarStyle::Flat)
        .build();
    tv.add_top_bar(&adw::HeaderBar::builder().show_title(false).build());
    let head = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).build();
    head.append(&label(&format!("Pulsar {}", n.release), &["wl-title"], 0.5));
    if !n.lede.is_empty() {
        head.append(&markup(&n.lede, &["wl-lede"], 0.5));
    }
    let body = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).build();
    for (h, items) in &n.sections {
        body.append(&section(h, items));
    }
    tv.set_content(Some(&page(&[head.upcast_ref(), &spacer(8), body.upcast_ref()], 720, 8)));
    let bottom = gtk::CenterBox::builder().css_classes(["wl-bottom"]).build();
    let tour = gtk::Button::builder().label("Take the tour").css_classes(["flat", "wl-pill"]).build();
    let (a, w) = (app.clone(), win.downgrade());
    tour.connect_clicked(move |_| {
        let target = match welcome_ref.borrow().as_ref().and_then(|r| r.upgrade()) {
            Some(existing) => existing,
            None => {
                let created = Welcome::create(&a, false, None);
                *welcome_ref.borrow_mut() = Some(Rc::downgrade(&created));
                created
            }
        };
        target.win.present();
        if let Some(w) = w.upgrade() {
            w.close();
        }
    });
    let done = gtk::Button::builder().label("Done").css_classes(["suggested-action", "wl-pill"]).build();
    let w = win.downgrade();
    done.connect_clicked(move |_| {
        if let Some(w) = w.upgrade() {
            w.close();
        }
    });
    bottom.set_start_widget(Some(&tour));
    bottom.set_end_widget(Some(&done));
    tv.add_bottom_bar(&bottom);
    win.set_content(Some(&tv));
    let key = gtk::EventControllerKey::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
    let w = win.downgrade();
    key.connect_key_pressed(move |_, kv, _, _| {
        if kv == gdk::Key::Escape {
            if let Some(w) = w.upgrade() {
                w.close();
            }
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    win.add_controller(key);
    grab_focus_idle(&done);
    win
}

// --------------------------------------------------------------- welcome ----

struct Card {
    child: gtk::FlowBoxChild,
    slug: String,
    card: Rc<ThemeCard>,
}

struct Welcome {
    win: adw::ApplicationWindow,
    first_login: bool,
    pending_page: Cell<Option<usize>>,
    busy: Cell<bool>,
    installing_agent: Cell<bool>,
    has_installed_agent: Cell<bool>,
    // the re-read gtk.css, once a theme has been picked here
    live: RefCell<Option<gtk::CssProvider>>,
    skip: gtk::Button,
    carousel: adw::Carousel,
    pages: Vec<gtk::Widget>,
    back: gtk::Button,
    next: gtk::Button,
    start: gtk::Button,
    mark: gtk::Picture,
    rise: gtk::Box,
    dark: gtk::Switch,
    iface: Option<gio::Settings>,
    theme_search: gtk::SearchEntry,
    flow: gtk::FlowBox,
    cards: RefCell<Vec<Card>>,
    picked: RefCell<Option<Rc<ThemeCard>>>,
    apps_banner: gtk::Box,
    apps_head: gtk::Label,
    apps_body: gtk::Label,
    agent_list: gtk::ListBox,
    agent_status: gtk::Label,
    open_agents_btn: gtk::Button,
    just_added: RefCell<Option<String>>,
}

/// gio.Settings for the desktop's interface, when its schema is installed
fn interface_settings() -> Option<gio::Settings> {
    let src = gio::SettingsSchemaSource::default()?;
    src.lookup("org.gnome.desktop.interface", true)?;
    Some(gio::Settings::new("org.gnome.desktop.interface"))
}

/// What this window is showing, which is what the cards preview.
fn scheme() -> &'static str {
    if adw::StyleManager::default().is_dark() {
        "dark"
    } else {
        "light"
    }
}

impl Welcome {
    fn create(app: &adw::Application, first_login: bool, start_page: Option<usize>) -> Rc<Welcome> {
        let w = Rc::new_cyclic(|me: &Weak<Welcome>| Welcome::build(app, first_login, start_page, me.clone()));
        // the state lives as long as the window: its destroy drops it
        let keep = RefCell::new(Some(w.clone()));
        w.win.connect_destroy(move |_| {
            keep.borrow_mut().take();
        });
        w.fill_agents();
        w.refresh_apps();
        w.sync();
        w
    }

    fn build(app: &adw::Application, first_login: bool, start_page: Option<usize>, me: Weak<Welcome>) -> Welcome {
        let win = adw::ApplicationWindow::builder()
            .application(app)
            .title("Welcome to Pulsar")
            .default_width(920)
            .default_height(780)
            .build();
        // Not css_classes: that replaces the window's own classes, and with
        // them libadwaita's text color, which is the whole palette.
        cards::install_css();
        add_css(CSS, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);

        let tv = adw::ToolbarView::builder()
            .top_bar_style(adw::ToolbarStyle::Flat)
            .bottom_bar_style(adw::ToolbarStyle::Flat)
            .build();
        let hb = adw::HeaderBar::builder().show_title(false).build();
        let skip = gtk::Button::builder().label("Skip").css_classes(["flat"]).tooltip_text("Close (Esc)").build();
        let m = me.clone();
        skip.connect_clicked(move |_| {
            if let Some(s) = m.upgrade() {
                s.win.close();
            }
        });
        hb.pack_start(&skip);
        tv.add_top_bar(&hb);

        let carousel = adw::Carousel::builder().allow_scroll_wheel(false).spacing(24).vexpand(true).build();

        // ---- hello
        let (hello, mark, rise) = Self::hello();
        // ---- themes
        let bound = logic::shortcut_bound();
        let row = gtk::Box::builder().spacing(12).css_classes(["wl-switchrow"]).halign(gtk::Align::Center).build();
        row.append(&gtk::Image::builder().icon_name("weather-clear-night-symbolic").build());
        row.append(&gtk::Label::builder().label("Dark Style").css_classes(["wl-h"]).build());
        let dark = gtk::Switch::builder().valign(gtk::Align::Center).build();
        let iface = interface_settings();
        if let Some(iface) = &iface {
            dark.set_active(iface.string("color-scheme") == "prefer-dark");
            let m = me.clone();
            dark.connect_active_notify(move |sw| {
                if let Some(s) = m.upgrade() {
                    s.dark_toggled(sw);
                }
            });
            let m = me.clone();
            iface.connect_changed(Some("color-scheme"), move |_, _| {
                if let Some(s) = m.upgrade() {
                    s.scheme_changed();
                }
            });
        } else {
            row.set_sensitive(false);
        }
        row.append(&dark);

        let theme_search = gtk::SearchEntry::builder()
            .placeholder_text("Filter themes")
            .width_request(240)
            .valign(gtk::Align::Center)
            .build();
        let controls = gtk::Box::builder().spacing(12).halign(gtk::Align::Center).build();
        controls.append(&row);
        controls.append(&theme_search);

        let flow = gtk::FlowBox::builder()
            .selection_mode(gtk::SelectionMode::Single)
            .max_children_per_line(2)
            .min_children_per_line(2)
            .row_spacing(20)
            .column_spacing(20)
            .activate_on_single_click(true)
            .homogeneous(true)
            .valign(gtk::Align::Start)
            .build();
        let m = me.clone();
        flow.connect_child_activated(move |_, child| {
            if let Some(s) = m.upgrade() {
                s.on_pick(child);
            }
        });
        let m = me.clone();
        flow.set_filter_func(move |child| m.upgrade().is_none_or(|s| s.matches_card(child)));
        let m = me.clone();
        theme_search.connect_search_changed(move |_| {
            if let Some(s) = m.upgrade() {
                s.flow.invalidate_filter();
            }
        });
        let cards_v = RefCell::new(Vec::new());
        fill_cards(&flow, &cards_v);
        let head = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).build();
        head.append(&label("Pick a look", &["wl-title"], 0.5));
        head.append(&label(&logic::themes_lede(cards_v.borrow().len()), &["wl-lede"], 0.5));
        // One source for "dark": libadwaita's. The cards and the re-read
        // gtk.css follow it, so they always match the window's own text.
        let m = me.clone();
        adw::StyleManager::default().connect_dark_notify(move |_| {
            if let Some(s) = m.upgrade() {
                s.dark_changed();
            }
        });
        let hint = markup(
            &format!(
                "{} <tt>pulsar theme revert</tt> puts stock GNOME back.",
                if bound { "Change it later with <b>Super+T</b>." } else { "Change it later in the <b>Themes</b> app." }
            ),
            &["wl-body"],
            0.5,
        );
        let themes = page(
            &[head.upcast_ref(), &spacer(6), controls.upcast_ref(), &spacer(10), flow.upcast_ref(), &spacer(6), hint.upcast_ref()],
            820,
            8,
        );

        // ---- updates and rollback, games
        let cant_rot = Self::cant_rot();
        let (games, apps_banner, apps_head, apps_body) = Self::games();

        // ---- agents
        let head = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).build();
        head.append(&label("Bring a coding agent", &["wl-title"], 0.5));
        head.append(&label(
            "Pulsar installs no agent by default. Install adds the agent to the agents toolbox and links Pulsar's guide and MCP tools.",
            &["wl-lede"],
            0.5,
        ));
        let agent_list = gtk::ListBox::builder()
            .css_classes(["boxed-list"])
            .selection_mode(gtk::SelectionMode::None)
            .margin_top(6)
            .build();
        // selectable: it can hold a line to copy into an agent's file
        let agent_status = label_b("", &["wl-note"], 0.5, true).visible(false).selectable(true).build();
        let open_agents_btn = gtk::Button::builder()
            .label("Open Agents")
            .css_classes(["wl-pill"])
            .halign(gtk::Align::Center)
            .visible(false)
            .build();
        let m = me.clone();
        open_agents_btn.connect_clicked(move |_| {
            if let Some(s) = m.upgrade() {
                s.open_agents();
            }
        });
        let facts = gtk::Box::builder().spacing(12).homogeneous(true).margin_top(6).build();
        facts.append(&fact(
            "digital.arclight.Pulsar.Agents-symbolic",
            "Agents app",
            "Run named sessions side by side with diffs, undo, sandboxes, and mobile pairing from the Agents app.",
        ));
        facts.append(&fact(
            "dialog-warning-symbolic",
            "Crashes",
            "A crash notification has a button that opens your agent in a terminal with the crash's stack trace and logs.",
        ));
        facts.append(&fact(
            "security-high-symbolic",
            "System changes",
            "AGENTS.md tells agents to ask first. <tt>sudo pulsar agent guard on</tt> makes system installs ask for your password.",
        ));
        let agents = page(
            &[
                head.upcast_ref(),
                agent_list.upcast_ref(),
                agent_status.upcast_ref(),
                open_agents_btn.upcast_ref(),
                facts.upcast_ref(),
            ],
            820,
            8,
        );

        // ---- done
        let check = gtk::Image::builder().icon_name("object-select-symbolic").pixel_size(56).css_classes(["wl-fact-icon"]).build();
        let start = gtk::Button::builder()
            .label("Done")
            .css_classes(["suggested-action", "wl-start"])
            .halign(gtk::Align::Center)
            .build();
        let m = me.clone();
        start.connect_clicked(move |_| {
            if let Some(s) = m.upgrade() {
                s.win.close();
            }
        });
        let settings = gtk::Button::builder()
            .label("Open Pulsar Settings")
            .css_classes(["flat", "wl-pill"])
            .halign(gtk::Align::Center)
            .build();
        let m = me.clone();
        settings.connect_clicked(move |_| {
            if let Some(s) = m.upgrade() {
                s.settings();
            }
        });
        let shortcuts_box = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(8).margin_top(6).build();
        for (chord, desc) in logic::shortcuts_summary() {
            shortcuts_box.append(&command(&chord, desc));
        }
        let done_rule = gtk::Box::builder().css_classes(["wl-rule"]).margin_top(4).margin_bottom(4).build();
        let done = page(
            &[
                check.upcast_ref(),
                label("You're set", &["wl-display"], 0.5).upcast_ref(),
                label("To see this tour again, open Welcome to Pulsar from the app grid.", &["wl-lede"], 0.5).upcast_ref(),
                done_rule.upcast_ref(),
                shortcuts_box.upcast_ref(),
                &spacer(12),
                start.upcast_ref(),
                settings.upcast_ref(),
            ],
            620,
            16,
        );

        let pages: Vec<gtk::Widget> =
            [hello, themes, cant_rot, games, agents, done].into_iter().map(|p| p.upcast()).collect();
        for p in &pages {
            carousel.append(p);
        }
        let m = me.clone();
        carousel.connect_page_changed(move |_, _| {
            if let Some(s) = m.upgrade() {
                s.sync();
            }
        });
        tv.set_content(Some(&carousel));

        let bottom = gtk::CenterBox::builder().css_classes(["wl-bottom"]).build();
        let back = gtk::Button::builder().label("Back").css_classes(["flat", "wl-pill"]).build();
        let m = me.clone();
        back.connect_clicked(move |_| {
            if let Some(s) = m.upgrade() {
                s.go(-1);
            }
        });
        let next = gtk::Button::builder().label("Start tour").css_classes(["suggested-action", "wl-pill"]).build();
        let m = me.clone();
        next.connect_clicked(move |_| {
            if let Some(s) = m.upgrade() {
                s.go(1);
            }
        });
        bottom.set_start_widget(Some(&back));
        bottom.set_center_widget(Some(&adw::CarouselIndicatorDots::builder().carousel(&carousel).build()));
        bottom.set_end_widget(Some(&next));
        tv.add_bottom_bar(&bottom);
        win.set_content(Some(&tv));

        let key = gtk::EventControllerKey::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
        let m = me.clone();
        key.connect_key_pressed(move |_, kv, _, _| {
            if kv == gdk::Key::Escape {
                if let Some(s) = m.upgrade() {
                    if s.index() == 1 && !s.theme_search.text().is_empty() {
                        s.theme_search.set_text("");
                        return glib::Propagation::Stop;
                    }
                    s.win.close();
                }
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        win.add_controller(key);
        // Bubble phase: the theme grid and search entry keep their own arrow keys while focused.
        let arrows = gtk::EventControllerKey::new();
        let m = me.clone();
        arrows.connect_key_pressed(move |_, kv, _, _| {
            let Some(s) = m.upgrade() else { return glib::Propagation::Proceed };
            if s.in_theme_search() {
                return glib::Propagation::Proceed;
            }
            if kv == gdk::Key::Right || kv == gdk::Key::Page_Down {
                s.go(1);
                return glib::Propagation::Stop;
            }
            if kv == gdk::Key::Left || kv == gdk::Key::Page_Up {
                s.go(-1);
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        win.add_controller(arrows);
        let m = me.clone();
        win.connect_close_request(move |_| {
            if let Some(s) = m.upgrade() {
                if s.installing_agent.get() {
                    alert(&s.win, "Agent install in progress", "Wait for the install to finish before closing Welcome.");
                    return glib::Propagation::Stop;
                }
            }
            glib::Propagation::Proceed
        });
        let m = me.clone();
        win.connect_map(move |_| {
            if let Some(s) = m.upgrade() {
                s.mapped();
            }
        });

        Welcome {
            win,
            first_login,
            pending_page: Cell::new(start_page),
            busy: Cell::new(false),
            installing_agent: Cell::new(false),
            has_installed_agent: Cell::new(false),
            live: RefCell::new(None),
            skip,
            carousel,
            pages,
            back,
            next,
            start,
            mark,
            rise,
            dark,
            iface,
            theme_search,
            flow,
            cards: cards_v,
            picked: RefCell::new(None),
            apps_banner,
            apps_head,
            apps_body,
            agent_list,
            agent_status,
            open_agents_btn,
            just_added: RefCell::new(None),
        }
    }

    // ------------------------------------------------------------ pages ----

    fn hello() -> (gtk::ScrolledWindow, gtk::Picture, gtk::Box) {
        let mark_path = logic::brand_dirs().into_iter().find(|d| d.join("pulsar-mark.svg").exists());
        let mark = gtk::Picture::builder()
            .content_fit(gtk::ContentFit::Contain)
            .can_shrink(true)
            .css_classes(["wl-mark"])
            .halign(gtk::Align::Center)
            .width_request(200)
            .height_request(200)
            .build();
        if let Some(dir) = mark_path {
            let sm = adw::StyleManager::default();
            // Rendered at the size it is shown, in device pixels. A Picture
            // given the file rasterizes the SVG once at its own 208px and
            // stretches that: soft at 200px on a 1.33 or 2x display.
            let pick = {
                let mark = mark.downgrade();
                move || {
                    let Some(mark) = mark.upgrade() else { return };
                    let name = if adw::StyleManager::default().is_dark() { "pulsar-mark.svg" } else { "pulsar-mark-light.svg" };
                    // the fractional part: a 1.33 display draws at scale 2,
                    // then scales down, so 2x is what it needs, and what this gives
                    let px = 200 * mark.scale_factor().max(1);
                    let Ok(pb) = gdk_pixbuf::Pixbuf::from_file_at_size(dir.join(name), px, px) else { return };
                    let Ok(png) = pb.save_to_bufferv("png", &[]) else { return };
                    if let Ok(t) = gdk::Texture::from_bytes(&glib::Bytes::from_owned(png)) {
                        mark.set_paintable(Some(&t));
                    }
                }
            };
            let p = pick.clone();
            sm.connect_dark_notify(move |_| p());
            let p = pick.clone();
            mark.connect_scale_factor_notify(move |_| p());
            pick();
        }
        let rise = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).css_classes(["wl-rise"]).build();
        rise.append(&label("Welcome to Pulsar", &["wl-display"], 0.5));
        rise.append(&label("Your lighthouse in the sky.", &["wl-tagline", "dim-label"], 0.5));
        // the site's subline, under the same tagline (getpulsar.dev, site.ts SUBLINE)
        rise.append(&label(
            "Linux that's beautiful out of the box and rolls back when something breaks.",
            &["wl-lede"],
            0.5,
        ));
        let p = page(&[mark.upcast_ref(), &spacer(8), rise.upcast_ref()], 640, 24);
        (p, mark, rise)
    }

    fn cant_rot() -> gtk::ScrolledWindow {
        let head = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).build();
        head.append(&label("Updates and rollback", &["wl-title"], 0.5));
        head.append(&label(
            "The system is one image, and an update swaps it for a new one. Your home folder is not part of the image.",
            &["wl-lede"],
            0.5,
        ));
        let facts = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).build();
        facts.append(&fact(
            "weather-clear-night-symbolic",
            "Nightly images",
            "A new image is built each night that Fedora's packages, Pulsar's code or the packages Pulsar adds have changed, and booted in a test VM before it is published.",
        ));
        facts.append(&fact(
            "system-reboot-symbolic",
            "Updates start at the next restart",
            "New images download automatically on AC power and unmetered networks, and start on your next restart. Nothing reboots on its own.",
        ));
        facts.append(&fact(
            "edit-undo-symbolic",
            "Going back",
            "Pick the previous entry at boot, or roll back and restart. A boot that fails its health checks goes back by itself.",
        ));
        let cmds = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).margin_top(6).build();
        cmds.append(&command("sudo pulsar update", "download the newest image for the next restart"));
        cmds.append(&command("pulsar doctor", "run the health checks"));
        cmds.append(&command("sudo pulsar rollback", "start the previous image at the next restart"));
        let rule = gtk::Box::builder().css_classes(["wl-rule"]).margin_top(8).margin_bottom(4).build();
        page(&[head.upcast_ref(), &spacer(8), facts.upcast_ref(), rule.upcast_ref(), cmds.upcast_ref()], 680, 8)
    }

    fn games() -> (gtk::ScrolledWindow, gtk::Box, gtk::Label, gtk::Label) {
        let head = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).build();
        head.append(&label("Games", &["wl-title"], 0.5));
        head.append(&label(
            "Steam, Faugus, Heroic, and Bottles are default apps. GameMode, MangoHud, and gamescope are built into the image.",
            &["wl-lede"],
            0.5,
        ));
        let apps_banner = gtk::Box::builder().spacing(16).css_classes(["wl-fact"]).visible(false).build();
        apps_banner.append(&icon("folder-download-symbolic"));
        let txt = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(4).hexpand(true).build();
        let apps_head = label("", &["wl-h"], 0.0);
        let apps_body = markup("", &["wl-body"], 0.0);
        txt.append(&apps_head);
        txt.append(&apps_body);
        apps_banner.append(&txt);
        let facts = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(12).build();
        facts.append(&fact(
            "input-gaming-symbolic",
            "Steam and Faugus launch options",
            "<tt>gg %command%</tt> runs a game with GameMode and gamescale. <tt>ggm %command%</tt> adds the MangoHud overlay.",
        ));
        facts.append(&fact(
            "video-display-symbolic",
            "gamescale and fullscreen",
            "<tt>gamescale %command%</tt> runs a game at the panel's native resolution, then restores desktop scale on exit. Press <b>Super+F</b> to toggle fullscreen.",
        ));
        let p = page(&[head.upcast_ref(), &spacer(8), apps_banner.upcast_ref(), facts.upcast_ref()], 680, 8);
        (p, apps_banner, apps_head, apps_body)
    }

    fn refresh_apps(self: &Rc<Self>) {
        let st = logic::apps_status();
        match logic::apps_banner_text(&st) {
            Some((h, b)) => {
                self.apps_head.set_label(&h);
                self.apps_body.set_markup(&b);
                self.apps_banner.set_visible(true);
                let w = Rc::downgrade(self);
                glib::timeout_add_local_once(std::time::Duration::from_secs(2), move || {
                    if let Some(s) = w.upgrade() {
                        if s.win.is_visible() {
                            s.refresh_apps();
                        }
                    }
                });
            }
            None => {
                self.apps_banner.set_visible(false);
            }
        }
    }

    fn settings(&self) {
        let p = here().join("pulsar-settings");
        if let Err(e) = gio::Subprocess::newv(&[p.as_os_str()], gio::SubprocessFlags::NONE) {
            pulsar_theme::sys::eprint(&format!("pulsar-welcome: could not open Pulsar Settings: {}", e.message()));
            return;
        }
        self.win.close();
    }

    fn open_agents(&self) {
        let p = here().join("pulsar-agents");
        if let Err(e) = gio::Subprocess::newv(&[p.as_os_str()], gio::SubprocessFlags::NONE) {
            pulsar_theme::sys::eprint(&format!("pulsar-welcome: could not open Agents: {}", e.message()));
        }
    }

    fn in_theme_search(&self) -> bool {
        gtk::prelude::GtkWindowExt::focus(&self.win).is_some_and(|f| f.is_ancestor(&self.theme_search))
    }

    fn matches_card(&self, child: &gtk::FlowBoxChild) -> bool {
        let cards = self.cards.borrow();
        let Some(card) = cards.iter().find(|c| &c.child == child) else { return true };
        let th = &card.card.theme;
        logic::matches_theme(&self.theme_search.text(), &th.name, &card.slug, &th.author)
    }

    // ------------------------------------------------------- navigation ----

    fn index(&self) -> i64 {
        self.carousel.position().round_ties_even() as i64
    }

    fn go(&self, d: i64) {
        let i = self.index() + d;
        if 0 <= i && (i as usize) < self.pages.len() {
            self.carousel.scroll_to(&self.pages[i as usize], true);
        }
    }

    fn jump_to(&self, idx: usize, animate: bool) {
        if idx >= self.pages.len() {
            return;
        }
        if self.win.is_mapped() {
            self.carousel.scroll_to(&self.pages[idx], animate);
            self.sync();
        } else {
            self.pending_page.set(Some(idx));
        }
    }

    fn sync(&self) {
        let i = self.index();
        let last = self.pages.len() as i64 - 1;
        self.back.set_opacity(if i == 0 { 0.0 } else { 1.0 });
        self.back.set_sensitive(i > 0);
        self.next.set_visible(i < last);
        self.next.set_label(if i == 0 { "Start tour" } else { "Next" });
        self.skip.set_visible(i < last);
        if i == last {
            grab_focus_idle(&self.start);
        }
    }

    fn mapped(self: &Rc<Self>) {
        if let Some(idx) = self.pending_page.take() {
            if idx < self.pages.len() {
                let m = Rc::downgrade(self);
                glib::idle_add_local_once(move || {
                    if let Some(s) = m.upgrade() {
                        s.carousel.scroll_to(&s.pages[idx], false);
                        s.sync();
                    }
                });
            }
        }
        let m = Rc::downgrade(self);
        glib::timeout_add_local_once(std::time::Duration::from_millis(60), move || {
            if let Some(s) = m.upgrade() {
                s.mark.add_css_class("in");
                s.rise.add_css_class("in");
            }
        });
        if self.first_login {
            // Shown is shown: stamp now, not on close, so a crash or a logout
            // mid-tour can never bring it back on the next login.
            logic::mark_shown();
        }
    }

    // ----------------------------------------------------------- agents ----

    fn status(&self, text: &str) {
        self.agent_status.set_label(text);
        self.agent_status.set_visible(!text.is_empty());
    }

    fn status_markup(&self, text: &str) {
        self.agent_status.set_markup(text);
        self.agent_status.set_visible(!text.is_empty());
    }

    fn fill_agents(self: &Rc<Self>) {
        let m = Rc::downgrade(self);
        run_cmd(&[logic::pulsar_cli(), "agent".into(), "list".into(), "--json".into()], move |ok, out| {
            if let Some(s) = m.upgrade() {
                s.listed(ok, &out);
            }
        });
    }

    fn listed(self: &Rc<Self>, ok: bool, out: &str) {
        let rows = if ok { logic::agent_rows(out) } else { Vec::new() };
        if rows.is_empty() {
            while let Some(row) = self.agent_list.row_at_index(0) {
                self.agent_list.remove(&row);
            }
            *self.just_added.borrow_mut() = None;
            self.has_installed_agent.set(false);
            self.open_agents_btn.set_visible(false);
            self.agent_list.set_visible(false);
            self.status_markup(
                "Run <tt>pulsar agent add &lt;name&gt;</tt> in a terminal, or <tt>pulsar agent list</tt> to see the choices.",
            );
            return;
        }
        let m = Rc::downgrade(self);
        run_cmd(&[logic::pulsar_cli(), "agent".into(), "default".into()], move |ok, def_out| {
            let default = ok.then(|| def_out.trim().to_string()).filter(|s| !s.is_empty());
            if let Some(s) = m.upgrade() {
                s.render_agents(&rows, default.as_deref());
            }
        });
    }

    fn render_agents(self: &Rc<Self>, rows: &[AgentRow], default: Option<&str>) {
        while let Some(row) = self.agent_list.row_at_index(0) {
            self.agent_list.remove(&row);
        }
        self.agent_list.set_visible(true);
        self.has_installed_agent.set(rows.iter().any(|a| a.state == "installed"));
        let any_ready = rows.iter().any(|a| a.state != "available");
        self.open_agents_btn.set_visible(any_ready && here().join("pulsar-agents").is_file());
        for a in rows {
            let sub = logic::agent_subtitle(&a.vendor, default == Some(a.name.as_str()));
            let row = adw::ActionRow::builder().title(a.title.as_str()).subtitle(sub.as_str()).build();
            let b;
            if a.state == "available" {
                b = gtk::Button::builder().label("Install").valign(gtk::Align::Center).build();
                let (m, a) = (Rc::downgrade(self), a.clone());
                b.connect_clicked(move |btn| {
                    if let Some(s) = m.upgrade() {
                        s.add(btn, &a);
                    }
                });
            } else {
                // First run is where each vendor signs you in.
                b = gtk::Button::builder()
                    .label(if a.state == "installed" { "Sign in" } else { "Open" })
                    .valign(gtk::Align::Center)
                    .css_classes(["flat"])
                    .tooltip_text(format!("Opens a terminal running {}", a.command))
                    .build();
                let c = a.command.clone();
                b.connect_clicked(move |_| open_terminal(&c));
            }
            row.add_suffix(&b);
            self.agent_list.append(&row);
        }
        let just = self.just_added.borrow().clone();
        if let Some(added) = rows.iter().find(|a| Some(&a.name) == just.as_ref()) {
            // no home folder ends this here, the just-added name kept
            match logic::added_status(added) {
                Ok(t) => self.status_markup(&t),
                Err(e) => return pulsar_theme::sys::eprint(&format!("pulsar-welcome: {e}")),
            }
        }
        *self.just_added.borrow_mut() = None;
    }

    fn add(self: &Rc<Self>, btn: &gtk::Button, a: &AgentRow) {
        let spin = adw::Spinner::new();
        btn.set_child(Some(&spin));
        self.installing_agent.set(true);
        self.agent_list.set_sensitive(false);
        self.status(&logic::installing_status(&a.title, self.has_installed_agent.get()));
        let (m, m2, a2, title) = (Rc::downgrade(self), Rc::downgrade(self), a.clone(), a.title.clone());
        run_cmd_stream(
            &[logic::pulsar_cli(), "agent".into(), "add".into(), a.name.clone().into()],
            move |line| {
                if let Some(msg) = logic::agent_install_line(line, &title) {
                    if let Some(s) = m2.upgrade() {
                        s.status(&msg);
                    }
                }
            },
            move |ok, out| {
                if let Some(s) = m.upgrade() {
                    s.added(ok, &out, &a2);
                }
            },
        );
    }

    fn added(self: &Rc<Self>, ok: bool, out: &str, a: &AgentRow) {
        self.installing_agent.set(false);
        self.agent_list.set_sensitive(true);
        if !ok {
            self.status("");
            let body = logic::offline_install_hint(out)
                .map(String::from)
                .unwrap_or_else(|| said(out, format!("pulsar agent add {} failed", a.name)));
            alert(&self.win, &format!("Could not install {}", a.title), &body);
            self.fill_agents();
            return;
        }
        // The one just picked is the one `agent ask` and crash notices use.
        // The list that follows says whether it got the guide (added_status).
        *self.just_added.borrow_mut() = Some(a.name.clone());
        let mut bare = a.clone();
        bare.guide = pulsar_theme::json::Value::Object(pulsar_theme::json::Obj::new());
        // no home folder ends this here, before `agent default`
        match logic::added_status(&bare) {
            Ok(t) => self.status_markup(&t),
            Err(e) => return pulsar_theme::sys::eprint(&format!("pulsar-welcome: {e}")),
        }
        let m = Rc::downgrade(self);
        run_cmd(&[logic::pulsar_cli(), "agent".into(), "default".into(), a.name.clone().into()], move |_, _| {
            if let Some(s) = m.upgrade() {
                s.fill_agents();
            }
        });
    }

    // ------------------------------------------------------------ theme ----

    fn dark_toggled(&self, sw: &gtk::Switch) {
        let Some(iface) = &self.iface else { return };
        let want = if sw.is_active() { "prefer-dark" } else { "default" };
        if iface.string("color-scheme") != want {
            let _ = iface.set_string("color-scheme", want);
        }
    }

    fn scheme_changed(&self) {
        let Some(iface) = &self.iface else { return };
        let on = iface.string("color-scheme") == "prefer-dark";
        if self.dark.is_active() != on {
            self.dark.set_active(on);
        }
    }

    fn dark_changed(&self) {
        // Avoid double-rebuilding all 24 cards when a single-mode theme pick
        // flips color-scheme mid-apply; set_done() will recolor and refill once.
        if self.busy.get() {
            return;
        }
        if self.live.borrow().is_some() {
            self.recolor();
        }
        fill_cards(&self.flow, &self.cards);
    }

    fn on_pick(self: &Rc<Self>, child: &gtk::FlowBoxChild) {
        if self.busy.get() {
            return;
        }
        let Some((slug, card)) =
            self.cards.borrow().iter().find(|c| &c.child == child).map(|c| (c.slug.clone(), c.card.clone()))
        else {
            return;
        };
        self.busy.set(true);
        card.set_busy(true);
        *self.picked.borrow_mut() = Some(card);
        self.flow.set_sensitive(false);
        let engine = here().join("pulsar-theme");
        let argv = [engine.as_os_str(), "set".as_ref(), slug.as_ref(), "--no-restart".as_ref()];
        let proc = match gio::Subprocess::newv(&argv, gio::SubprocessFlags::STDOUT_PIPE | gio::SubprocessFlags::STDERR_MERGE) {
            Ok(p) => p,
            Err(e) => {
                if let Some(c) = self.picked.borrow().as_ref() {
                    c.set_busy(false);
                }
                self.flow.set_sensitive(true);
                self.busy.set(false);
                pulsar_theme::sys::eprint(&format!("pulsar-welcome: could not run pulsar-theme: {}", e.message()));
                alert(&self.win, "Could not apply the theme", e.message());
                return;
            }
        };
        let (m, p) = (Rc::downgrade(self), proc.clone());
        proc.communicate_utf8_async(None, None::<&gio::Cancellable>, move |r| {
            let out = match r {
                Ok((o, _)) => o.map(|s| s.to_string()).unwrap_or_default(),
                Err(e) => e.message().to_string(),
            };
            if let Some(s) = m.upgrade() {
                s.set_done(p.is_successful(), &out, &slug);
            }
        });
    }

    fn set_done(&self, ok: bool, out: &str, slug: &str) {
        if let Some(c) = self.picked.borrow().as_ref() {
            c.set_busy(false);
        }
        self.flow.set_sensitive(true);
        self.busy.set(false);
        if !ok {
            alert(&self.win, "Could not apply the theme", &said(out, format!("pulsar-theme set {slug} failed")));
            return;
        }
        self.recolor();
        fill_cards(&self.flow, &self.cards);
    }

    /// GTK read gtk.css once, at startup; read it again so this window wears
    /// the theme just picked. The file's two prefers-color-scheme blocks are
    /// resolved here against libadwaita's own idea of dark, so the palette
    /// and Adwaita's text colors can never disagree.
    fn recolor(&self) {
        let Some(disp) = gdk::Display::default() else { return };
        if let Some(old) = self.live.borrow_mut().take() {
            gtk::style_context_remove_provider_for_display(&disp, &old);
        }
        let Ok(conf) = pulsar_theme::config_dir() else { return };
        let Ok(b) = std::fs::read(conf.join("gtk-4.0").join("gtk.css")) else { return };
        let text = String::from_utf8_lossy(&b);
        let css = logic::resolve_scheme(&text, adw::StyleManager::default().is_dark());
        *self.live.borrow_mut() = add_css(&css, gtk::STYLE_PROVIDER_PRIORITY_USER + 1);
    }
}

/// The theme grid, made again: a card per theme, the applied one selected.
fn fill_cards(flow: &gtk::FlowBox, cards: &RefCell<Vec<Card>>) {
    let cur = pulsar_theme::current_theme().unwrap_or_else(|e| {
        pulsar_theme::sys::eprint(&format!("pulsar-welcome: {e}"));
        None
    });
    while let Some(c) = flow.first_child() {
        flow.remove(&c);
    }
    let mut v = cards.borrow_mut();
    v.clear();
    let themes = pulsar_theme::ordered_themes().unwrap_or_else(|e| {
        pulsar_theme::sys::eprint(&format!("pulsar-welcome: {e}"));
        Vec::new()
    });
    let mode = scheme();
    for (slug, th) in themes {
        let Some(th) = th else { continue };
        let current = Some(&slug) == cur.as_ref();
        // a card that can't be made (a palette without a color it needs)
        // ends the filling here, the cards so far left in the grid
        let card = match ThemeCard::new(&th, current, 340, Some(mode)) {
            Ok(c) => Rc::new(c),
            Err(e) => {
                pulsar_theme::sys::eprint(&format!("pulsar-welcome: {e}"));
                return;
            }
        };
        let child = gtk::FlowBoxChild::builder().child(&card.widget).css_classes(["pt-child"]).build();
        child.set_tooltip_text(Some(&format!("pulsar theme set {slug}")));
        flow.append(&child);
        if current {
            flow.select_child(&child);
        }
        v.push(Card { child, slug, card });
    }
}

/// The app: the notes' page when there are notes for --whats-new, else the
/// tour (optionally opened to `--page <slug>`); a second start raises the
/// open window and turns to the page asked for.
pub fn run(argv: Vec<String>, first: bool, initial_news: Option<Notes>) -> i32 {
    let app = adw::Application::builder()
        .application_id("digital.arclight.Pulsar.Welcome")
        .flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();
    let welcome_ref: Rc<RefCell<Option<Weak<Welcome>>>> = Rc::new(RefCell::new(None));
    let news_ref: Rc<RefCell<Option<glib::WeakRef<adw::ApplicationWindow>>>> = Rc::new(RefCell::new(None));
    app.connect_command_line(move |a, cl| {
        let cl_args = cl.arguments();
        let wants_news = cl_args.iter().skip(1).any(|x| x == "--whats-new");
        let page = logic::parse_start_page(&cl_args);
        if wants_news {
            if let Some(w) = news_ref.borrow().as_ref().and_then(|r| r.upgrade()) {
                w.present();
                return glib::ExitCode::SUCCESS;
            }
            let notes = if !cl.is_remote() { initial_news.clone() } else { crate::whats_new::notes(None) };
            if let Some(n) = notes {
                let w = whats_new(a, &n, welcome_ref.clone());
                *news_ref.borrow_mut() = Some(w.downgrade());
                w.present();
                return glib::ExitCode::SUCCESS;
            }
        }
        if let Some(w) = welcome_ref.borrow().as_ref().and_then(|r| r.upgrade()) {
            if let Some(idx) = page {
                w.jump_to(idx, true);
            }
            w.win.present();
            return glib::ExitCode::SUCCESS;
        }
        let is_first = !cl.is_remote() && first;
        let w = Welcome::create(a, is_first, page);
        *welcome_ref.borrow_mut() = Some(Rc::downgrade(&w));
        w.win.present();
        glib::ExitCode::SUCCESS
    });
    i32::from(app.run_with_args(&argv))
}
