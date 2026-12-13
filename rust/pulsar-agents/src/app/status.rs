//! Under the open session's terminal, in segments: the model, what it is
//! doing, how full its context is, the plan's limits where the agent
//! writes them down, the ports its folder's servers listen on; then the
//! account its agent signs in with, the machine it's on, its scratch
//! folder (and the disk, when it gets tight), the sandbox, the branch, and
//! what changed since the session started (which opens Changes).

use pulsar_gui::json::J;
use super::widgets::{clear_box, kids, meter_bar, set_meter};
use super::win::W;
use adw::prelude::*;
use gtk::glib;
use gtk4 as gtk;
use libadwaita as adw;
use crate::{logic, model};
use pulsar_gui::json::Value;
use pulsar_gui::{agent_or, disk_level, folder_ports, human_bytes, mode_label, resets_in, run};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};

pub struct StatusBar {
    pub win: W,
    pub me: RefCell<Weak<StatusBar>>,
    pub s: RefCell<Option<Value>>,
    pub changes_for: RefCell<Option<String>>,
    pub changes_at: Cell<i64>,
    pub widget: gtk::Box,
    pub model: gtk::Label,
    pub dot: gtk::Box,
    pub state: gtk::Label,
    pub msgs_btn: gtk::Button,
    pub ctx_bar: gtk::LevelBar,
    pub ctx_val: gtk::Label,
    pub ctx_pct: gtk::Label,
    pub ctx: gtk::Box,
    pub limits: gtk::Box,
    pub lock: gtk::Box,
    pub branch_label: gtk::Label,
    pub branch: gtk::Box,
    /// the segments a session may or may not have, as it has them; which of
    /// those the bar has room for is fit's
    pub want: RefCell<HashMap<&'static str, bool>>,
    pub changes_label: gtk::Label,
    pub changes_add: gtk::Label,
    pub changes_rm: gtk::Label,
    pub changes_known: Cell<bool>,
    pub changes: gtk::Button,
    pub port_btns: gtk::Box,
    pub ports: gtk::Box,
    pub ports_key: RefCell<Option<(String, Vec<(i64, i64, String)>)>>,
    pub ports_for: RefCell<Option<String>>,
    pub ports_at: Cell<i64>,
    pub account_label: gtk::Label,
    pub account: gtk::Box,
    pub machine_label: gtk::Label,
    pub machine: gtk::Box,
    pub scratch_label: gtk::Label,
    pub scratch: gtk::Button,
    pub mode_label: gtk::Label,
    pub mode: gtk::Box,
    pub outer: gtk::ScrolledWindow,
    pub fit_key: RefCell<Option<String>>,
    pub fit_queued: Cell<bool>,
    pub slack: Cell<Option<i32>>,
    pub was: RefCell<Option<String>>,
}

fn seg(kids: &[&gtk::Widget], cls: &[&str]) -> gtk::Box {
    let mut c = vec!["seg"];
    c.extend_from_slice(cls);
    let b = gtk::Box::builder().spacing(7).css_classes(c).valign(gtk::Align::Center).build();
    for k in kids {
        b.append(*k);
    }
    b
}

impl StatusBar {
    pub fn new(win: W) -> Rc<StatusBar> {
        let widget = gtk::Box::builder().spacing(0).css_classes(["statusbar"]).visible(false).build();
        let model = gtk::Label::builder().css_classes(["strong"]).build();
        let who = seg(&[model.upcast_ref()], &[]);
        let dot = gtk::Box::builder().css_classes(["title-dot"]).valign(gtk::Align::Center).build();
        let state = gtk::Label::new(None);
        let doing = seg(&[dot.upcast_ref(), state.upcast_ref()], &[]);
        // its messages waiting: the inbox, showing this session's
        let msgs_btn = gtk::Button::builder()
            .css_classes(["flat", "changes-btn", "msgs-pill"])
            .valign(gtk::Align::Center)
            .visible(false)
            .tooltip_text("This session's messages in the Inbox")
            .build();
        doing.append(&msgs_btn);
        let ctx_bar = meter_bar(70);
        let ctx_val = gtk::Label::builder().css_classes(["val"]).build();
        let ctx_pct = gtk::Label::builder().css_classes(["val", "pct"]).build();
        let key = gtk::Label::builder().label("Context").css_classes(["key"]).build();
        let ctx = seg(&[key.upcast_ref(), ctx_bar.upcast_ref(), ctx_val.upcast_ref(), ctx_pct.upcast_ref()], &[]);
        let limits = gtk::Box::builder().spacing(0).build();
        // the lock alone, as in the sidebar; the word is its tooltip
        let lock = seg(&[gtk::Image::from_icon_name("security-high-symbolic").upcast_ref()], &["dim"]);
        lock.set_tooltip_text(Some("Sandboxed"));
        let branch_label = gtk::Label::new(None);
        let branch = seg(&[branch_label.upcast_ref()], &["dim"]);
        branch.set_visible(false);
        branch.set_tooltip_text(Some("Branch"));
        let changes_label = gtk::Label::builder().css_classes(["val"]).build();
        // the theme's own success and error colours (.added, .removed), as
        // the rail's diff has them, not fixed ones that fade in light mode
        let changes_add = gtk::Label::builder().css_classes(["val", "added"]).visible(false).build();
        let changes_rm = gtk::Label::builder().css_classes(["val", "removed"]).visible(false).build();
        let cbox = gtk::Box::builder().spacing(6).build();
        for w in [&changes_label, &changes_add, &changes_rm] {
            cbox.append(w);
        }
        let changes = gtk::Button::builder()
            .child(&cbox)
            .css_classes(["flat", "changes-btn"])
            .tooltip_text("Changes (Ctrl+Shift+D)")
            .valign(gtk::Align::Center)
            .build();
        // the servers working in the session's folder: a click opens one
        let port_btns = gtk::Box::builder().spacing(2).build();
        let ports = seg(&[gtk::Image::builder().icon_name("web-browser-symbolic").css_classes(["key"]).build().upcast_ref(), port_btns.upcast_ref()], &[]);
        ports.set_visible(false);
        for w in [&who, &doing, &ctx, &limits, &ports] {
            widget.append(w);
        }
        widget.append(&gtk::Box::builder().hexpand(true).build());
        let account_label = gtk::Label::new(None);
        let account = seg(&[gtk::Image::from_icon_name("avatar-default-symbolic").upcast_ref(), account_label.upcast_ref()], &["dim"]);
        account.set_visible(false);
        let machine_label = gtk::Label::new(None);
        let machine = seg(&[gtk::Image::from_icon_name("network-server-symbolic").upcast_ref(), machine_label.upcast_ref()], &["dim"]);
        // its scratch folder, once there's something in it; with the disk's
        // free space too, in its warning color, once that gets tight
        let scratch_label = gtk::Label::builder().css_classes(["val"]).build();
        let sbox = gtk::Box::builder().spacing(7).build();
        sbox.append(&gtk::Image::from_icon_name("drive-harddisk-symbolic"));
        sbox.append(&scratch_label);
        let scratch =
            gtk::Button::builder().child(&sbox).css_classes(["flat", "changes-btn", "scratch-btn"]).valign(gtk::Align::Center).build();
        scratch.set_visible(false);
        // what the agent may do without asking you: its own words for it in
        // the tooltip, the warning color when it never asks
        let mode_label = gtk::Label::new(None);
        let mode = seg(&[gtk::Image::from_icon_name("security-medium-symbolic").upcast_ref(), mode_label.upcast_ref()], &["dim"]);
        mode.set_visible(false);
        for w in [account.upcast_ref::<gtk::Widget>(), machine.upcast_ref(), scratch.upcast_ref(), mode.upcast_ref(), lock.upcast_ref(), branch.upcast_ref(), changes.upcast_ref()] {
            widget.append(w);
        }
        // clipped at the window's width rather than widening it
        let outer = gtk::ScrolledWindow::builder()
            .child(&widget)
            .hscrollbar_policy(gtk::PolicyType::External)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .css_classes(["statusbar-outer"])
            .visible(false)
            .build();
        let sb = Rc::new(StatusBar {
            win: win.clone(),
            me: RefCell::new(Weak::new()),
            s: RefCell::new(None),
            changes_for: RefCell::new(None),
            changes_at: Cell::new(0),
            widget,
            model,
            dot,
            state,
            msgs_btn,
            ctx_bar,
            ctx_val,
            ctx_pct,
            ctx,
            limits,
            lock,
            branch_label,
            branch,
            want: RefCell::new(HashMap::new()),
            changes_label,
            changes_add,
            changes_rm,
            changes_known: Cell::new(false),
            changes,
            port_btns,
            ports,
            ports_key: RefCell::new(None),
            ports_for: RefCell::new(None),
            ports_at: Cell::new(0),
            account_label,
            account,
            machine_label,
            machine,
            scratch_label,
            scratch,
            mode_label,
            mode,
            outer,
            fit_key: RefCell::new(None),
            fit_queued: Cell::new(false),
            slack: Cell::new(None),
            was: RefCell::new(None),
        });
        *sb.me.borrow_mut() = Rc::downgrade(&sb);
        let w = win.clone();
        let me = Rc::downgrade(&sb);
        sb.msgs_btn.connect_clicked(move |_| {
            let (Some(win), Some(me)) = (w.upgrade(), me.upgrade()) else { return };
            let name = me.s.borrow().as_ref().map(|s| s.get_str("name").unwrap_or_default().to_string());
            if let Some(n) = name {
                win.show_inbox(Some(n), Some("waiting"));
            }
        });
        let w = win.clone();
        sb.changes.connect_clicked(move |_| {
            if let Some(win) = w.upgrade() {
                win.rail_toggle.set_active(!win.rail_toggle.is_active());
            }
        });
        let w = win.clone();
        sb.scratch.connect_clicked(move |_| {
            if let Some(win) = w.upgrade() {
                win.disk.widget.popup();
            }
        });
        // the branch shows whole or not at all: checked when the bar's width
        // or what it holds changes. Not on every frame: a tick callback
        // keeps the window's frame clock running at the display's rate
        let me = Rc::downgrade(&sb);
        sb.outer.hadjustment().connect_page_size_notify(move |_| {
            if let Some(me) = me.upgrade() {
                me.fit_soon();
            }
        });
        sb
    }

    pub fn update(&self, s: Option<&Value>, now: i64) {
        *self.s.borrow_mut() = s.cloned();
        let live = s.is_some_and(|s| s.get_str("state") != Some("ended"));
        self.widget.set_visible(live);
        self.outer.set_visible(live);
        if !live {
            return;
        }
        let s = s.unwrap();
        let m = s.get("meter").filter(|m| m.is_object()).cloned().unwrap_or(Value::Object(Default::default()));
        let metered = m.as_object().is_some_and(|o| !o.is_empty());
        let agent = agent_or(s.get("agent"), "Started by hand");
        let mn = logic::model_name(m.get_str("model"));
        self.model.set_label(if mn.is_empty() { &agent } else { &mn });
        self.model.set_tooltip_text(Some(&agent));
        let st = s.get_str("state");
        for c in ["working", "needs", "idle"] {
            self.dot.remove_css_class(c);
            self.state.remove_css_class(c);
        }
        // lit while it works or waits for you; grey when stopped or out of reach
        self.dot.add_css_class(match st {
            Some("waiting") => "needs",
            Some("running") => "working",
            _ => "idle",
        });
        if st == Some("waiting") {
            self.state.add_css_class("needs");
        }
        self.state.set_label(&model::status_state(s, now));
        let k = s.get("staged").and_then(Value::as_i64).unwrap_or(0);
        self.msgs_btn.set_label(&model::msgs_label(k));
        self.msgs_btn.set_visible(k != 0);
        self.ctx.set_visible(metered);
        if metered {
            let pct = m.get("percent").and_then(Value::as_f64);
            set_meter(&self.ctx_bar, pct);
            self.ctx_val.set_label(&if m.get("window").and_then(Value::as_f64).is_some_and(|w| w != 0.0) {
                format!("{} / {}", logic::short_tokens(m.get("context")), logic::short_tokens(m.get("window")))
            } else {
                logic::short_tokens(m.get("context"))
            });
            self.ctx_pct.set_label(&pct.map(|p| format!("{}%", ((p).round_ties_even() as i64))).unwrap_or_default());
            self.ctx_pct.set_visible(pct.is_some());
            for c in ["high", "full"] {
                self.ctx_pct.remove_css_class(c);
            }
            if let Some(p) = pct.filter(|p| *p >= 75.0) {
                self.ctx_pct.add_css_class(if p >= 90.0 { "full" } else { "high" });
            }
        }
        clear_box(&self.limits);
        for lim in m.get("limits").and_then(Value::as_array).cloned().unwrap_or_default() {
            let bar = meter_bar(48);
            let pct = lim.get("percent").and_then(Value::as_f64).unwrap_or(0.0);
            set_meter(&bar, Some(pct));
            let label = lim.get_str("label").unwrap_or_default().to_string();
            let short = logic::SHORT_LIMITS.iter().find(|(k, _)| *k == label).map(|(_, v)| v.to_string()).unwrap_or(label.clone());
            let r = resets_in(lim.get("resets_at"), now);
            let b = gtk::Box::builder()
                .spacing(7)
                .css_classes(["seg"])
                .valign(gtk::Align::Center)
                .tooltip_text(match &r {
                    Some(r) => format!("{label} limit, {r}"),
                    None => format!("{label} limit"),
                })
                .build();
            b.append(&gtk::Label::builder().label(short).css_classes(["key"]).build());
            b.append(&bar);
            b.append(&gtk::Label::builder().label(format!("{}%", ((pct).round_ties_even() as i64))).css_classes(["val"]).build());
            self.limits.append(&b);
        }
        self.lock.set_visible(s.get_str("sandbox") == Some("on"));
        self.machine.set_visible(s.get_str_t("machine").is_some());
        self.machine_label.set_label(&s.get_str("machine").unwrap_or_default().to_string());
        let acct = s.get_str("account").unwrap_or_default().to_string();
        self.want("account", !acct.is_empty());
        self.account_label.set_label(&acct);
        self.account.set_tooltip_text(if acct.is_empty() {
            None
        } else {
            Some(format!(
                "{} is signed in as {acct}{}",
                agent_or(s.get("agent"), "The agent"),
                s.get_str_t("machine").map(|m| format!(" on {m}")).unwrap_or_default()
            ))
        }
        .as_deref());
        let ml = mode_label(s.get_str("agent"), m.get("mode"));
        self.want("mode", ml.is_some());
        if let Some((label, warn, tip)) = ml {
            self.mode_label.set_label(&label);
            self.mode.set_tooltip_text(Some(&tip));
            if warn {
                self.mode.add_css_class("warn")
            } else {
                self.mode.remove_css_class("warn")
            }
        }
        self.ports_update(s, now);
        self.scratch_update(s);
        self.git(s, now);
        self.fit_soon();
    }

    fn seg_of(&self, k: &str) -> gtk::Widget {
        match k {
            "account" => self.account.clone().upcast(),
            "mode" => self.mode.clone().upcast(),
            "ports" => self.ports.clone().upcast(),
            "scratch" => self.scratch.clone().upcast(),
            _ => self.branch.clone().upcast(),
        }
    }

    /// The ports this session's folder listens on, looked up every few
    /// seconds: here only (another machine's aren't), and not a sandbox's,
    /// which has a network of its own.
    fn ports_update(&self, s: &Value, now: i64) {
        let name = s.get_str("name").unwrap_or_default().to_string();
        if Some(&name) == self.ports_for.borrow().as_ref() && now - self.ports_at.get() < 3 {
            return;
        }
        *self.ports_for.borrow_mut() = Some(name.clone());
        self.ports_at.set(now);
        let mut found = Vec::new();
        if let Some(d) = s.get_str_t("dir") {
            if s.get_str_t("machine").is_none() && s.get_str("sandbox") != Some("on") {
                // a project's own session leaves its worktrees' to theirs
                let skip = if s.get_str_t("worktree_of").is_some() { vec![] } else { vec![format!("{}/.worktrees", d.trim_end_matches('/'))] };
                found = folder_ports(d, &skip, "/proc");
            }
        }
        let key = (name, found.clone());
        if self.ports_key.borrow().as_ref() == Some(&key) {
            return;
        }
        *self.ports_key.borrow_mut() = Some(key);
        clear_box(&self.port_btns);
        for (port, pid, proc_) in found.iter().take(3) {
            let b = gtk::Button::builder()
                .label(format!(":{port}"))
                .css_classes(["flat", "changes-btn", "port-btn"])
                .valign(gtk::Align::Center)
                .tooltip_text(format!("{proc_} (process {pid}) listens on port {port}. Open http://localhost:{port}"))
                .build();
            let u = format!("http://localhost:{port}");
            let w = self.win.clone();
            b.connect_clicked(move |_| {
                if let Some(win) = w.upgrade() {
                    gtk::UriLauncher::new(&u).launch(Some(&win.window), None::<&gtk::gio::Cancellable>, |_| {});
                }
            });
            self.port_btns.append(&b);
        }
        if found.len() > 3 {
            self.port_btns.append(
                &gtk::Label::builder()
                    .label(format!("+{}", found.len() - 3))
                    .css_classes(["key"])
                    .tooltip_text(found[3..].iter().map(|f| f.0.to_string()).collect::<Vec<_>>().join(", "))
                    .build(),
            );
        }
        self.want("ports", !found.is_empty());
    }

    /// This session's scratch folder, from the disk panel's last look:
    /// shown from 100 MB, and whatever it holds when the disk is low
    /// (disk_level), in the warning color then.
    fn scratch_update(&self, s: &Value) {
        let Some(win) = self.win.upgrade() else { return };
        let d = win.disk.data.borrow().clone();
        let used = if s.get_str_t("machine").is_none() { win.disk.session_bytes(s.get_str("name").unwrap_or_default()) } else { 0.0 };
        let free = d.as_ref().and_then(|d| d.get("free")).and_then(Value::as_f64);
        let need = d.as_ref().and_then(|d| d.get("suspend_need")).and_then(Value::as_f64);
        let level = if d.as_ref().and_then(Value::as_object).is_some_and(|o| !o.is_empty()) { disk_level(free, need) } else { "ok" };
        for c in ["low", "critical"] {
            self.scratch.remove_css_class(c);
        }
        if level != "ok" {
            self.scratch.add_css_class(level);
        }
        self.scratch_label.set_label(&format!("Scratch {}", human_bytes(Some(&Value::from(used)))));
        self.want("scratch", used >= logic::SCRATCH_SHOWN || (level != "ok" && used > 0.0));
        self.scratch.set_tooltip_text(model::scratch_tip(used, free, need).as_deref());
    }

    /// The branch, and what changed since the session started: read again
    /// when the session changes, when its agent stops to wait, and every 20
    /// seconds while it works.
    fn git(&self, s: &Value, now: i64) {
        let name = s.get_str("name").unwrap_or_default().to_string();
        let st = s.get_str("state").map(String::from);
        let due = Some(&name) != self.changes_for.borrow().as_ref()
            || now - self.changes_at.get() >= 20
            || (st.as_deref() == Some("waiting") && self.was.borrow().as_deref() != Some("waiting"));
        *self.was.borrow_mut() = st;
        if !due {
            return;
        }
        if Some(&name) != self.changes_for.borrow().as_ref() {
            self.want("branch", false);
            self.changes_known.set(false);
            self.changes.set_visible(false);
        }
        *self.changes_for.borrow_mut() = Some(name.clone());
        self.changes_at.set(now);
        if s.get_str_t("offline").is_some() {
            // its machine isn't answering: nothing to ask, nothing to show
            self.want("branch", false);
            self.changes_known.set(false);
            self.changes.set_visible(false);
            return;
        }
        // a folder on another machine isn't here to ask git about
        if let Some(d) = s.get_str_t("dir") {
            if s.get_str_t("machine").is_none() {
                let me = self.me.borrow().clone();
                let n = name.clone();
                // host-git: reads HEAD, runs nothing (the diff is the CLI's ugit)
                run(&["git".into(), "-C".into(), d.into(), "branch".into(), "--show-current".into()], move |ok, out| {
                    if let Some(me) = me.upgrade() {
                        me.branch_answer(ok, &out, &n)
                    }
                });
            }
        }
        let Some(win) = self.win.upgrade() else { return };
        let argv = win.agent_argv(&[ "diff".into(), name.clone(), "--files".into(), "--json".into()]);
        let me = self.me.borrow().clone();
        run(&argv, move |ok, out| {
            if let Some(me) = me.upgrade() {
                me.changes_answer(ok, &out, &name)
            }
        });
    }

    pub fn branch_answer(&self, ok: bool, out: &str, name: &str) {
        if self.s.borrow().as_ref().map(|s| s.get_str("name").unwrap_or_default().to_string()).as_deref() != Some(name) {
            return;
        }
        let b = if ok { out.trim() } else { "" };
        self.branch_label.set_label(b);
        self.want("branch", !b.is_empty());
    }

    /// Whether the session has this segment; fit shows it if it fits.
    pub fn want(&self, k: &'static str, on: bool) {
        self.want.borrow_mut().insert(k, on);
        if !on {
            self.seg_of(k).set_visible(false);
        }
        self.fit_soon();
    }

    /// fit once, after what changed now has been laid out.
    pub fn fit_soon(&self) {
        if !self.fit_queued.get() {
            self.fit_queued.set(true);
            let me = self.me.borrow().clone();
            glib::idle_add_local_full(glib::Priority::LOW, move || {
                if let Some(me) = me.upgrade() {
                    me.fit_queued.set(false);
                    me.fit();
                }
                glib::ControlFlow::Break
            });
        }
    }

    pub fn optional(&self) -> Vec<&'static str> {
        let low = self.scratch.has_css_class("low") || self.scratch.has_css_class("critical");
        model::optional_order(low)
    }

    /// Each optional segment whole or not at all, never "…": as many as the
    /// bar holds, the most needed first; they come back with room.
    pub fn fit(&self) {
        self.fit_at(self.outer.width(), self.widget.width());
    }

    pub fn fit_at(&self, w: i32, box_w: i32) {
        let segs = self.optional();
        let want = self.want.borrow().clone();
        let key = format!(
            "{w}|{:?}|{:?}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}",
            segs.iter().map(|g| want.get(g).copied().unwrap_or(false)).collect::<Vec<_>>(),
            segs,
            self.branch_label.label(),
            self.account_label.label(),
            self.mode_label.label(),
            self.scratch_label.label(),
            kids(&self.port_btns).len(),
            self.state.label(),
            self.ctx_val.label(),
            self.changes_label.label(),
            self.lock.is_visible(),
            self.machine.is_visible(),
            self.changes.is_visible(),
            self.ctx.is_visible(),
            self.limits.first_child().is_some()
        );
        if w == 0 || self.fit_key.borrow().as_ref() == Some(&key) {
            return;
        }
        *self.fit_key.borrow_mut() = Some(key);
        // the room inside the bar: its width less its own padding and the
        // segments' margins (learned while the segments fit; 16 px at first)
        if box_w != 0 && box_w <= w {
            self.slack.set(Some(w - box_w));
        }
        let room = w - self.slack.get().unwrap_or(16);
        let h = gtk::Orientation::Horizontal;
        let nat = |g: &gtk::Widget| -> i32 {
            // a hidden widget measures 0: shown for the measuring
            if g.is_visible() {
                return g.measure(h, -1).1;
            }
            g.set_visible(true);
            let n = g.measure(h, -1).1;
            g.set_visible(false);
            n
        };
        let widgets: Vec<gtk::Widget> = segs.iter().map(|k| self.seg_of(k)).collect();
        let used = self.widget.measure(h, -1).1 - widgets.iter().filter(|g| g.is_visible()).map(|g| nat(g)).sum::<i32>();
        let plan: Vec<(bool, i32)> = segs
            .iter()
            .zip(widgets.iter())
            .map(|(k, g)| {
                let wanted = want.get(k).copied().unwrap_or(false);
                (wanted, if wanted { nat(g) } else { 0 })
            })
            .collect();
        let show = model::fit(room, used, &plan);
        for (g, on) in widgets.iter().zip(show) {
            g.set_visible(on);
        }
    }

    pub fn changes_answer(&self, ok: bool, out: &str, name: &str) {
        if self.s.borrow().as_ref().map(|s| s.get_str("name").unwrap_or_default().to_string()).as_deref() != Some(name) {
            return;
        }
        let files = if ok { pulsar_gui::json::from_str::<Value>(out).ok() } else { None };
        let Some(Value::Array(files)) = files else {
            self.changes_known.set(false);
            self.changes.set_visible(false);
            return;
        };
        if files.is_empty() {
            self.changes_label.set_markup("<span alpha=\"55%\">No changes</span>");
            self.changes_add.set_visible(false);
            self.changes_rm.set_visible(false);
        } else {
            let sum = |k: &str| files.iter().map(|f| f.get(k).and_then(Value::as_i64).unwrap_or(0)).sum::<i64>();
            let n = files.len();
            self.changes_label.set_label(&format!("{n} file{}", if n != 1 { "s" } else { "" }));
            self.changes_add.set_label(&format!("+{}", sum("added")));
            self.changes_rm.set_label(&format!("−{}", sum("removed")));
            self.changes_add.set_visible(true);
            self.changes_rm.set_visible(true);
        }
        self.changes_known.set(true);
        if let Some(win) = self.win.upgrade() {
            self.rail_shown(win.overlay.shows_sidebar());
        }
    }

    /// The rail open shows the changes itself: the button, which opens it,
    /// steps aside rather than be cut off at the bar's end.
    pub fn rail_shown(&self, shown: bool) {
        self.changes.set_visible(self.changes_known.get() && !shown);
        self.fit_soon();
    }
}
