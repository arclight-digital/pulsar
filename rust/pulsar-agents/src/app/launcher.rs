//! The window's home when no session is open, and where + goes: what the
//! agent should do, in which project, with which agent. The project's
//! agent, worktree and sandbox are remembered.

use pulsar_gui::json::{D, J};
use super::widgets::{clear_box, clear_list, SessionIcon};
use super::win::{Agents, W};
use adw::prelude::*;
use glib::translate::IntoGlib;
use gtk::{gdk, gio, glib, pango};
use gtk4 as gtk;
use libadwaita as adw;
use crate::logic::{self, is_repo, keys, SANDBOX};
use crate::model;
use pulsar_gui::json::Value;
use pulsar_gui::{agent_name, home, project_label, pulsar, text, repo_names, run, run_argv, session_project, session_status, session_title};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::{Rc, Weak};

thread_local! {
    /// the launcher, for the repository names' lookup to come back to
    static LAUNCHER: RefCell<Weak<Launcher>> = RefCell::new(Weak::new());
}

pub struct Launcher {
    pub win: W,
    pub me: RefCell<Weak<Launcher>>,
    pub agents: RefCell<Vec<String>>,
    pub default_agent: RefCell<Option<String>>,
    pub folder: RefCell<Option<String>>,
    pub recent_paths: RefCell<Vec<String>>,
    pub view: gtk::TextView,
    pub buffer: gtk::TextBuffer,
    pub placeholder: gtk::Label,
    pub project_label: gtk::Label,
    pub project_list: gtk::ListBox,
    pub project_rows: RefCell<Vec<(gtk::ListBoxRow, Option<String>)>>,
    pub project_pop: gtk::Popover,
    pub project: gtk::MenuButton,
    pub agent: gtk::DropDown,
    pub worktree: gtk::ToggleButton,
    pub sandbox: gtk::DropDown,
    pub name: gtk::Entry,
    pub start: gtk::Button,
    pub hint: gtk::Label,
    pub setup_btn: gtk::Button,
    pub mark: gtk::Image,
    pub resume_heading: gtk::Label,
    pub cards: gtk::Box,
    pub widget: adw::Clamp,
    pub loading: Cell<bool>,
    pub applying: Cell<bool>,
    pub cards_key: RefCell<Option<Vec<(String, String, String, String)>>>,
    /// the repository's branch and worktree names, for the folder they're for
    pub names_for: RefCell<Option<String>>,
    pub names: RefCell<Option<HashSet<String>>>,
}

impl Launcher {
    pub fn new(win: W) -> Rc<Launcher> {
        // the box: what to do, and under it the project, agent, worktree,
        // sandbox and Start, the way the session's message box is built
        let view = gtk::TextView::builder()
            .wrap_mode(gtk::WrapMode::WordChar)
            .top_margin(10)
            .bottom_margin(10)
            .accepts_tab(false)
            .hexpand(true)
            .css_classes(["home-text"])
            .build();
        let buffer = view.buffer();
        let placeholder = gtk::Label::builder()
            .label("What should the agent do?")
            .xalign(0.0)
            .can_target(false)
            .valign(gtk::Align::Start)
            .margin_top(10)
            .css_classes(["placeholder", "home-text"])
            .build();
        let over = gtk::Overlay::builder()
            .child(
                &gtk::ScrolledWindow::builder()
                    .child(&view)
                    .propagate_natural_height(true)
                    .min_content_height(64)
                    .max_content_height(220)
                    .hscrollbar_policy(gtk::PolicyType::Never)
                    .build(),
            )
            .build();
        over.add_overlay(&placeholder);

        let project_label = gtk::Label::new(None);
        let pbox = gtk::Box::builder().spacing(6).build();
        pbox.append(&gtk::Image::from_icon_name("folder-symbolic"));
        pbox.append(&project_label);
        let project_list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).css_classes(["navigation-sidebar"]).build();
        let project_pop = gtk::Popover::builder().child(&project_list).build();
        let project =
            gtk::MenuButton::builder().child(&pbox).popover(&project_pop).css_classes(["chip", "flat"]).always_show_arrow(true).build();
        let agent = gtk::DropDown::builder().css_classes(["chip", "flat"]).build();
        let worktree = gtk::ToggleButton::builder()
            .label("Worktree")
            .css_classes(["chip", "flat"])
            .tooltip_text("Gives the session its own branch and folder (<repository>/.worktrees/<session>) so it won't edit another session's checkout")
            .build();
        let snames: Vec<&str> = SANDBOX.iter().map(|c| c.0).collect();
        let sandbox = gtk::DropDown::from_strings(&snames);
        sandbox.set_tooltip_text(Some(
            "Default uses this project's setting, or the Sandbox setting in Preferences. A sandboxed agent sees only its project folder.",
        ));
        for c in ["chip", "flat"] {
            sandbox.add_css_class(c);
        }
        // optional: what the sidebar calls it (and the session's name, made
        // from it); left empty, both come from the prompt
        let name = gtk::Entry::builder()
            .placeholder_text("Name")
            .width_chars(10)
            .max_width_chars(24)
            .max_length(48)
            .primary_icon_name("document-edit-symbolic")
            .tooltip_text("Optional display name in the sidebar. Leave blank to name it from your prompt.")
            .css_classes(["chip", "name-chip", "flat"])
            .valign(gtk::Align::Center)
            .build();
        let start = gtk::Button::builder()
            .icon_name("go-up-symbolic")
            .tooltip_text("Start (Enter)")
            .sensitive(false)
            .css_classes(["circular", "suggested-action"])
            .valign(gtk::Align::Center)
            .build();
        // the chips flow onto a second line in a narrow window, rather than
        // widening the box past it; Start stays at the end of the last line
        let chips = adw::WrapBox::builder().child_spacing(4).line_spacing(4).hexpand(true).build();
        for w in [project.upcast_ref::<gtk::Widget>(), name.upcast_ref(), agent.upcast_ref(), worktree.upcast_ref(), sandbox.upcast_ref()] {
            chips.append(w);
        }
        let bar = gtk::Box::builder().spacing(4).build();
        bar.append(&chips);
        start.set_valign(gtk::Align::End);
        bar.append(&start);
        let bx = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(4).css_classes(["composer-box", "home-box"]).build();
        bx.append(&over);
        bx.append(&bar);

        let hint = gtk::Label::builder().xalign(0.0).wrap(true).css_classes(["caption", "error"]).visible(false).build();
        let setup_btn = gtk::Button::builder()
            .label("Set Up an Agent…")
            .css_classes(["pill", "suggested-action"])
            .halign(gtk::Align::Start)
            .visible(false)
            .build();
        setup_btn.connect_clicked(|_| {
            let welcome = std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(|d| d.join("pulsar-welcome")))
                .filter(|p| p.exists())
                .unwrap_or_else(|| std::path::PathBuf::from("/usr/libexec/pulsar/pulsar-welcome"));
            let _ = gio::Subprocess::newv(&[welcome.as_os_str()], gio::SubprocessFlags::NONE);
        });
        let col = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(16)
            .valign(gtk::Align::Center)
            .margin_start(24)
            .margin_end(24)
            .margin_bottom(56)
            .build();
        let mark = gtk::Image::builder().pixel_size(56).css_classes(["mark"]).halign(gtk::Align::Center).margin_bottom(6).build();
        col.append(&mark);
        col.append(&bx);
        col.append(&hint);
        col.append(&setup_btn);
        let resume_heading = gtk::Label::builder().label("Sessions").xalign(0.0).css_classes(["launch-heading"]).visible(false).build();
        let cards = gtk::Box::builder().spacing(8).homogeneous(true).build();
        col.append(&resume_heading);
        col.append(&cards);
        let widget = adw::Clamp::builder().child(&col).maximum_size(720).css_classes(["launcher"]).build();
        let l = Rc::new(Launcher {
            win,
            me: RefCell::new(Weak::new()),
            agents: RefCell::new(vec![]),
            default_agent: RefCell::new(None),
            folder: RefCell::new(None),
            recent_paths: RefCell::new(vec![]),
            view,
            buffer,
            placeholder,
            project_label,
            project_list,
            project_rows: RefCell::new(vec![]),
            project_pop,
            project,
            agent,
            worktree,
            sandbox,
            name,
            start,
            hint,
            setup_btn,
            mark,
            resume_heading,
            cards,
            widget,
            loading: Cell::new(false),
            applying: Cell::new(false),
            cards_key: RefCell::new(None),
            names_for: RefCell::new(None),
            names: RefCell::new(None),
        });
        *l.me.borrow_mut() = Rc::downgrade(&l);
        let w = Rc::downgrade(&l);
        l.buffer.connect_changed(move |_| {
            if let Some(l) = w.upgrade() {
                l.typed()
            }
        });
        let keys_c = gtk::EventControllerKey::new();
        let w = Rc::downgrade(&l);
        keys_c.connect_key_pressed(move |_, k, _, st| {
            let Some(l) = w.upgrade() else { return glib::Propagation::Proceed };
            let kv: u32 = k.into_glib();
            if (kv == keys::RETURN || kv == keys::KP_ENTER) && !st.contains(gdk::ModifierType::SHIFT_MASK) {
                l.go();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        l.view.add_controller(keys_c);
        let w = Rc::downgrade(&l);
        l.project_list.connect_row_activated(move |_, row| {
            if let Some(l) = w.upgrade() {
                l.project_row(row)
            }
        });
        for dd in [&l.agent, &l.sandbox] {
            let w = Rc::downgrade(&l);
            dd.connect_selected_notify(move |_| {
                if let Some(l) = w.upgrade() {
                    l.remember()
                }
            });
        }
        let w = Rc::downgrade(&l);
        l.worktree.connect_toggled(move |_| {
            if let Some(l) = w.upgrade() {
                l.remember()
            }
        });
        let w = Rc::downgrade(&l);
        l.name.connect_activate(move |_| {
            if let Some(l) = w.upgrade() {
                l.go()
            }
        });
        let w = Rc::downgrade(&l);
        l.start.connect_clicked(move |_| {
            if let Some(l) = w.upgrade() {
                l.go()
            }
        });
        l.mark_update();
        let w = Rc::downgrade(&l);
        adw::StyleManager::default().connect_dark_notify(move |_| {
            if let Some(l) = w.upgrade() {
                l.mark_update()
            }
        });
        l.load_agents();
        l
    }

    fn me(&self) -> Weak<Launcher> {
        self.me.borrow().clone()
    }

    pub fn load_agents(&self) {
        if self.loading.get() {
            return;
        }
        self.loading.set(true);
        let me = self.me();
        run(&[pulsar(), "agent".into(), "list".into(), "--json".into()], move |ok, out| {
            if let Some(l) = me.upgrade() {
                l.listed(ok, &out)
            }
        });
    }

    fn listed(&self, ok: bool, out: &str) {
        let found = if ok { pulsar_gui::json::from_str::<Value>(out).ok() } else { None };
        let agents: Vec<String> = match &found {
            Some(Value::Array(l)) => {
                l.iter().filter(|a| matches!(a.get_str("state"), Some("installed" | "native"))).map(|a| a.get_str("name").unwrap_or_default().to_string()).collect()
            }
            _ => vec![],
        };
        *self.agents.borrow_mut() = agents.clone();
        // a new model moves the selection, which isn't the user choosing an agent
        self.applying.set(true);
        let names: Vec<String> = agents.iter().map(|a| agent_name(a).map(String::from).unwrap_or(a.clone())).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        self.agent.set_model(Some(&gtk::StringList::new(&refs)));
        self.applying.set(false);
        let me = self.me();
        run(&[pulsar(), "agent".into(), "default".into()], move |ok, out| {
            if let Some(l) = me.upgrade() {
                l.default(ok, &out)
            }
        });
    }

    fn default(&self, ok: bool, out: &str) {
        self.loading.set(false);
        let agents = self.agents.borrow().clone();
        let d = (out).trim().to_string();
        if ok && agents.contains(&d) {
            *self.default_agent.borrow_mut() = Some(d);
        } else if !agents.is_empty() {
            *self.default_agent.borrow_mut() = Some(agents[0].clone());
        }
        if agents.is_empty() {
            self.hint.set_label("No agent is installed. Use Welcome to Pulsar or run pulsar agent add claude (or codex, agy, opencode).");
            self.hint.set_visible(true);
            self.setup_btn.set_visible(true);
        } else {
            self.setup_btn.set_visible(false);
        }
        self.apply();
    }

    fn mark_update(&self) {
        let d = logic::brand_dirs().into_iter().find(|d| d.join("pulsar-mark.svg").exists());
        let Some(d) = d else {
            self.mark.set_visible(false);
            return;
        };
        let name = if adw::StyleManager::default().is_dark() { "pulsar-mark.svg" } else { "pulsar-mark-light.svg" };
        let px = 52 * 2;
        match gdk_pixbuf::Pixbuf::from_file_at_size(d.join(name), px, px) {
            Ok(pb) => {
                #[allow(deprecated)]
                self.mark.set_paintable(Some(&gdk::Texture::for_pixbuf(&pb)));
            }
            Err(_) => self.mark.set_visible(false),
        }
    }

    /// The three sessions most recently at work, one click from here.
    /// Rebuilt only when what they say changes, not on every poll.
    pub fn cards_update(&self) {
        let Some(win) = self.win.upgrade() else { return };
        let now = Agents::now();
        let sessions = win.sessions.borrow().clone();
        let ss = model::card_sessions(&sessions);
        let key: Vec<(String, String, String, String)> = ss
            .iter()
            .map(|s| (s.get_str("name").unwrap_or_default().to_string(), s.get_str("state").unwrap_or_default().to_string(), session_title(s), session_status(s, now, false)))
            .collect();
        if self.cards_key.borrow().as_ref() == Some(&key) {
            return;
        }
        *self.cards_key.borrow_mut() = Some(key);
        clear_box(&self.cards);
        for s in &ss {
            let agent = s.get("agent").and_then(Value::as_str).map(|a| agent_name(a).map(String::from).unwrap_or(a.to_string())).unwrap_or_default();
            let bx = gtk::Box::builder().spacing(10).build();
            let name = s.get_str("name").unwrap_or_default().to_string();
            let tile = SessionIcon::new(s.get_str_t("icon").unwrap_or(&name), 34);
            tile.area.set_valign(gtk::Align::Center);
            tile.area.set_tooltip_text(Some(&agent));
            match s.get_str("state") {
                Some("waiting") => tile.area.add_css_class("needs"),
                Some("running") => tile.area.add_css_class("working"),
                _ => {}
            }
            let text = gtk::Box::builder().orientation(gtk::Orientation::Vertical).valign(gtk::Align::Center).hexpand(true).build();
            text.append(&gtk::Label::builder().label(session_title(s)).xalign(0.0).css_classes(["session-title"]).ellipsize(pango::EllipsizeMode::End).build());
            let sub = gtk::Label::builder()
                .label(session_status(s, now, false))
                .xalign(0.0)
                .css_classes(["caption", "dim-label"])
                .ellipsize(pango::EllipsizeMode::End)
                .build();
            if s.get_str("state") == Some("waiting") {
                sub.add_css_class("needs");
            }
            text.append(&sub);
            let proj = session_project(s);
            let proj_name = std::path::Path::new(proj.trim_end_matches('/')).file_name().and_then(|n| n.to_str()).unwrap_or("");
            let foot = gtk::Box::builder().spacing(6).margin_top(2).build();
            foot.append(
                &gtk::Label::builder()
                    .label(proj_name)
                    .xalign(0.0)
                    .hexpand(true)
                    .css_classes(["caption", "dim-label"])
                    .ellipsize(pango::EllipsizeMode::End)
                    .build(),
            );
            let short = logic::short_agent(s.get_str("agent"));
            if !short.is_empty() {
                foot.append(&gtk::Label::builder().label(short).css_classes(["agent-tag"]).valign(gtk::Align::Center).build());
            }
            text.append(&foot);
            bx.append(&tile.area);
            bx.append(&text);
            let card = gtk::Button::builder().child(&bx).css_classes(["flat", "resume-card"]).build();
            let w = self.win.clone();
            card.connect_clicked(move |_| {
                if let Some(win) = w.upgrade() {
                    win.show_session(&name, true)
                }
            });
            self.cards.append(&card);
        }
        self.resume_heading.set_visible(!ss.is_empty());
    }

    /// The projects in the picker; the one asked for, else the latest, chosen.
    pub fn show(&self, project: Option<String>) {
        self.cards_update();
        let Some(win) = self.win.upgrade() else { return };
        let mut recent: Vec<String> = model::recent(&win.state.borrow(), &win.sessions.borrow()).into_iter().take(8).collect();
        for p in [self.folder.borrow().clone(), project.clone()].into_iter().flatten() {
            if !p.is_empty() && !recent.contains(&p) && std::path::Path::new(&p).is_dir() {
                recent.insert(0, p);
            }
        }
        *self.recent_paths.borrow_mut() = recent.clone();
        clear_list(&self.project_list);
        self.project_rows.borrow_mut().clear();
        for p in &recent {
            let row = gtk::ListBoxRow::new();
            let v = gtk::Box::builder().orientation(gtk::Orientation::Vertical).margin_top(4).margin_bottom(4).margin_start(4).margin_end(8).build();
            v.append(&gtk::Label::builder().label(project_label(p, &recent)).xalign(0.0).build());
            v.append(&gtk::Label::builder().label(home(Some(p))).xalign(0.0).css_classes(["caption", "dim-label"]).build());
            row.set_child(Some(&v));
            self.project_list.append(&row);
            self.project_rows.borrow_mut().push((row, Some(p.clone())));
        }
        let other = gtk::ListBoxRow::new();
        other.set_child(Some(&gtk::Label::builder().label("Other Folder…").xalign(0.0).margin_top(6).margin_bottom(6).margin_start(4).build()));
        self.project_list.append(&other);
        self.project_rows.borrow_mut().push((other, None));
        let project = project.filter(|p| !p.is_empty() && std::path::Path::new(p).is_dir());
        let folder = self.folder.borrow().clone();
        let pick = project.or(folder.filter(|f| recent.contains(f))).or(recent.first().cloned());
        self.set(pick);
        if self.agents.borrow().is_empty() {
            self.load_agents();
        }
        self.view.grab_focus();
    }

    /// Start only once there's something for the agent to do.
    fn typed(&self) {
        let text = self.text();
        self.placeholder.set_visible(text.is_empty());
        self.start.set_sensitive(!self.agents.borrow().is_empty() && self.folder.borrow().is_some() && !(&text).trim().is_empty());
    }

    fn project_row(&self, row: &gtk::ListBoxRow) {
        self.project_pop.popdown();
        let path = self.project_rows.borrow().iter().find(|(r, _)| r == row).map(|(_, p)| p.clone());
        match path {
            Some(None) => self.pick(),
            Some(Some(p)) => self.set(Some(p)),
            None => {}
        }
    }

    pub fn text(&self) -> String {
        self.buffer.text(&self.buffer.start_iter(), &self.buffer.end_iter(), false).to_string()
    }

    pub fn set(&self, path: Option<String>) {
        *self.folder.borrow_mut() = path.clone();
        // the repository's branch and worktree names, looked up now and off
        // the window's thread: two git calls on a slow or network folder held
        // the window when Start was pressed
        if let Some(p) = path.clone().filter(|p| !p.is_empty()) {
            if self.names_for.borrow().as_deref() != Some(&p) {
                *self.names_for.borrow_mut() = Some(p.clone());
                *self.names.borrow_mut() = None;
                LAUNCHER.with(|l| *l.borrow_mut() = self.me());
                let _ = std::thread::Builder::new().name("repo-names".into()).spawn(move || {
                    let names = repo_names(&p);
                    // back on the main loop, where the launcher is
                    glib::idle_add_once(move || {
                        if let Some(l) = LAUNCHER.with(|l| l.borrow().upgrade()) {
                            if l.names_for.borrow().as_deref() == Some(&p) {
                                *l.names.borrow_mut() = Some(names);
                            }
                        }
                    });
                });
            }
        }
        let label = match &path {
            Some(p) if !p.is_empty() => project_label(p, &self.recent_paths.borrow()),
            _ => "Choose a project".into(),
        };
        self.project_label.set_label(&label);
        self.project.set_tooltip_text(path.as_deref().filter(|p| !p.is_empty()).map(|p| home(Some(p))).as_deref());
        self.apply();
    }

    /// The project's remembered choices into the chips.
    fn apply(&self) {
        let Some(win) = self.win.upgrade() else { return };
        self.applying.set(true);
        let folder = self.folder.borrow().clone().unwrap_or_default();
        let prefs = win.state.borrow().get("projects").and_then(|p| p.get(&folder)).cloned().unwrap_or(Value::Object(Default::default()));
        let repo = is_repo(Some(&folder));
        self.worktree.set_sensitive(repo);
        self.worktree.set_active(prefs.get("worktree").and_then(Value::as_bool) == Some(true) && repo);
        let sb = prefs.get("sandbox").and_then(|v| match v {
            Value::Bool(b) => Some(*b),
            _ => None,
        });
        let sb_known = matches!(prefs.get("sandbox"), None | Some(Value::Null) | Some(Value::Bool(_)));
        let i = if sb_known { SANDBOX.iter().position(|c| c.1 == sb).unwrap_or(0) } else { 0 };
        self.sandbox.set_selected(i as u32);
        let agents = self.agents.borrow().clone();
        if !agents.is_empty() {
            let pa = prefs.get_str("agent").map(String::from).filter(|a| agents.contains(a));
            let a = pa.or(self.default_agent.borrow().clone());
            if let Some(i) = a.and_then(|a| agents.iter().position(|x| *x == a)) {
                self.agent.set_selected(i as u32);
            }
        }
        self.applying.set(false);
        self.typed();
    }

    fn remember(&self) {
        if self.applying.get() || self.folder.borrow().is_none() || self.agents.borrow().is_empty() {
            return;
        }
        let Some(win) = self.win.upgrade() else { return };
        let folder = self.folder.borrow().clone().unwrap();
        let c = self.choices();
        let mut st = win.state.borrow_mut();
        if let Some(Value::Object(p)) = st.get_mut("projects") {
            p.set(&folder, c);
        }
    }

    pub fn choices(&self) -> Value {
        let i = self.agent.selected() as usize;
        let agents = self.agents.borrow();
        let agent = agents.get(i).map(String::as_str);
        model::choices(agent, self.worktree.is_active() && self.worktree.is_sensitive(), SANDBOX[(self.sandbox.selected() as usize).min(2)].1)
    }

    fn pick(&self) {
        let Some(win) = self.win.upgrade() else { return };
        let start = self.folder.borrow().clone().unwrap_or_else(text::home_dir);
        let d = gtk::FileDialog::builder().title("Project Folder").initial_folder(&gio::File::for_path(start)).build();
        let me = self.me();
        d.select_folder(Some(&win.window), None::<&gio::Cancellable>, move |res| {
            let Ok(f) = res else { return };
            if let (Some(p), Some(l)) = (f.path(), me.upgrade()) {
                l.show(Some(p.to_string_lossy().into_owned()));
            }
        });
    }

    pub fn go(&self) {
        let text = self.text();
        let folder = self.folder.borrow().clone();
        let Some(folder) = folder.filter(|_| !self.agents.borrow().is_empty() && !(&text).trim().is_empty()) else { return };
        let Some(win) = self.win.upgrade() else { return };
        let c = self.choices();
        let prompt = (&text).trim().to_string();
        let given = self.name.text().to_string();
        // not a session's name, nor a branch or worktree the repository has
        let names = if self.names_for.borrow().as_deref() == Some(&folder) && self.names.borrow().is_some() {
            self.names.borrow().clone().unwrap()
        } else {
            repo_names(&folder)
        };
        let mut taken: HashSet<String> = win.sessions.borrow().keys().map(String::from).collect();
        taken.extend(names);
        let (name, title) = model::launch_name(&given, &prompt, &taken, &folder);
        {
            let mut st = win.state.borrow_mut();
            if let Some(Value::Object(p)) = st.get_mut("projects") {
                p.set(&folder, c.clone());
            }
            let mut rec = vec![Value::from(folder.as_str())];
            let old: Vec<Value> = st.get("recent").and_then(Value::as_array).cloned().unwrap_or_default();
            rec.extend(old.into_iter().filter(|p| p.as_str() != Some(&folder)).take(9));
            st.set("recent", Value::Array(rec));
        }
        let agent = c.get_str("agent").unwrap_or("").to_string();
        let sandbox = match c.get("sandbox") {
            Some(Value::Bool(b)) => Some(*b),
            _ => None,
        };
        let argv = run_argv(&agent, &name, &folder, c.get("worktree").and_then(Value::as_bool) == Some(true), sandbox, title.as_deref(), Some(&prompt).filter(|p| !p.is_empty()).map(|x| x.as_str()));
        self.buffer.set_text("");
        self.name.set_text("");
        win.started(&name, &agent, title.as_deref(), argv);
    }
}
