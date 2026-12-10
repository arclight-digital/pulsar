//! Help, Preferences and Archived.

use pulsar_gui::json::{D, J};
use super::win::{Agents, W};
use adw::prelude::*;
use gtk::glib;
use gtk4 as gtk;
use libadwaita as adw;
use crate::logic;
use crate::model;
use pulsar_gui::json::Value;
use pulsar_gui::{agent_name, deleted_in, forget_body, home, pulsar, text, run, session_project, session_title};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// How to work with agents here, each point tied to the part of Pulsar that
/// does it, and the keyboard shortcuts.
pub fn help() -> adw::Dialog {
    let d = adw::Dialog::builder().title("Help").content_width(600).content_height(720).build();
    let page = adw::PreferencesPage::new();
    let work = adw::PreferencesGroup::builder().title("Working with agents").build();
    for (title, body) in logic::PRACTICES {
        let row = adw::ActionRow::builder()
            .title(glib::markup_escape_text(title))
            .subtitle(logic::practice_markup(body))
            .activatable(false)
            .subtitle_selectable(true)
            .build();
        row.add_css_class("help-row");
        work.add(&row);
    }
    page.add(&work);
    let keys = adw::PreferencesGroup::builder().title("Keyboard shortcuts").build();
    for (title, accel) in logic::SHORTCUTS {
        let row = adw::ActionRow::builder().title(title).activatable(false).build();
        let sl = adw::ShortcutLabel::new(accel);
        sl.set_valign(gtk::Align::Center);
        row.add_suffix(&sl);
        keys.add(&row);
    }
    page.add(&keys);
    let tv = adw::ToolbarView::builder().content(&page).build();
    tv.add_top_bar(&adw::HeaderBar::new());
    d.set_child(Some(&tv));
    d
}

/// How new sessions start, whether sessions may message each other, and how
/// long archived ones are kept. All but the last are the CLI's own settings
/// (pulsar agent default, sandbox, messages), so a terminal and the app
/// agree; read from `pulsar --json agent settings`.
pub struct Preferences {
    pub dialog: adw::PreferencesDialog,
    pub win: W,
    pub busy: Cell<bool>,
    pub agents: RefCell<Vec<String>>,
    pub agent: adw::ComboRow,
    pub sandbox: adw::SwitchRow,
    pub push: adw::ComboRow,
    pub messages: adw::SwitchRow,
    pub cap: adw::SpinRow,
    pub delivery: adw::ComboRow,
    pub introduce: adw::SwitchRow,
    pub announce: adw::SwitchRow,
    pub found: adw::ActionRow,
    pub machines_group: adw::PreferencesGroup,
    pub found_rows: RefCell<Vec<adw::ActionRow>>,
    pub phones_group: adw::PreferencesGroup,
    pub phone_rows: RefCell<Vec<adw::ActionRow>>,
    pub tidy: adw::ComboRow,
    pub cap_timer: RefCell<Option<glib::SourceId>>,
}

fn strings(items: &[&str]) -> gtk::StringList {
    gtk::StringList::new(items)
}

impl Preferences {
    pub fn new(win: &Rc<Agents>) -> Rc<Preferences> {
        let dialog = adw::PreferencesDialog::builder().title("Preferences").search_enabled(false).content_width(600).build();
        let page = adw::PreferencesPage::new();
        let new = adw::PreferencesGroup::builder().title("New sessions").build();
        let agent = adw::ComboRow::builder().title("Agent").sensitive(false).build();
        new.add(&agent);
        let sandbox =
            adw::SwitchRow::builder().title("Sandbox").subtitle("The agent sees only its project folder").sensitive(false).build();
        new.add(&sandbox);
        let push_names: Vec<&str> = logic::PUSH_CHOICES.iter().map(|(_, t)| *t).collect();
        let push = adw::ComboRow::builder().title("Sandbox pushes").model(&strings(&push_names)).sensitive(false).build();
        new.add(&push);
        page.add(&new);

        let talk = adw::PreferencesGroup::builder().title("Messages between sessions").build();
        let messages = adw::SwitchRow::builder().title("Allow messages").sensitive(false).build();
        talk.add(&messages);
        let cap = adw::SpinRow::with_range(1.0, 60.0, 1.0);
        cap.set_title("Limit");
        cap.set_subtitle("Messages one session can send another in 10 minutes");
        cap.set_sensitive(false);
        messages.bind_property("active", &cap, "visible").sync_create().build();
        talk.add(&cap);
        let dnames: Vec<&str> = logic::DELIVERY_CHOICES.iter().map(|(_, t, _)| *t).collect();
        let delivery = adw::ComboRow::builder()
            .title("Delivery")
            .subtitle(logic::DELIVERY_CHOICES[0].2)
            .model(&strings(&dnames))
            .sensitive(false)
            .build();
        messages.bind_property("active", &delivery, "visible").sync_create().build();
        talk.add(&delivery);
        let introduce = adw::SwitchRow::builder()
            .title("Announce new sessions")
            .subtitle("A new session tells the others in its project who it is")
            .sensitive(false)
            .build();
        messages.bind_property("active", &introduce, "visible").sync_create().build();
        talk.add(&introduce);
        page.add(&talk);

        // your other Pulsar machines: this one found by them (off unless
        // turned on), and the ones announcing here, each a click from being added
        let mach = adw::PreferencesGroup::builder().title("Your machines").build();
        let announce = adw::SwitchRow::builder()
            .title("Announce this machine")
            .subtitle("Your other Pulsar machines on this network can add it")
            .sensitive(false)
            .build();
        mach.add(&announce);
        let found = adw::ActionRow::builder().title("Looking for Pulsar machines…").activatable(false).build();
        mach.add(&found);
        page.add(&mach);

        // phones with the Pulsar Agents app: paired by a QR code (pulsar
        // machine pair), each removable here
        let phones = adw::PreferencesGroup::builder().title("Phones").build();
        let pair_row = adw::ActionRow::builder()
            .title("Pair a phone")
            .subtitle("Show a code for the Pulsar Agents mobile app to scan")
            .build();
        pair_row.add_prefix(&gtk::Image::from_icon_name("phone-symbolic"));
        let pair_button = gtk::Button::builder().label("Pair").valign(gtk::Align::Center).build();
        pair_row.add_suffix(&pair_button);
        phones.add(&pair_row);
        page.add(&phones);

        let keep = adw::PreferencesGroup::builder().title("Archived sessions").build();
        let tnames: Vec<&str> = logic::TIDY_CHOICES.iter().map(|(_, t)| *t).collect();
        let tidy = adw::ComboRow::builder()
            .title("Delete after")
            .subtitle("Deletes snapshots and scratch folders too. Git branches stay.")
            .model(&strings(&tnames))
            .build();
        let td = win.tidy_days();
        tidy.set_selected(logic::TIDY_CHOICES.iter().position(|(d, _)| *d == td).unwrap_or(1) as u32);
        keep.add(&tidy);
        page.add(&keep);
        dialog.add(&page);
        let p = Rc::new(Preferences {
            dialog,
            win: Rc::downgrade(win),
            busy: Cell::new(true),
            agents: RefCell::new(vec![]),
            agent,
            sandbox,
            push,
            messages,
            cap,
            delivery,
            introduce,
            announce,
            found,
            machines_group: mach,
            found_rows: RefCell::new(vec![]),
            phones_group: phones,
            phone_rows: RefCell::new(vec![]),
            tidy,
            cap_timer: RefCell::new(None),
        });
        let w = Rc::downgrade(&p);
        p.agent.connect_selected_notify(move |_| {
            if let Some(p) = w.upgrade() {
                p.set_agent()
            }
        });
        let w = Rc::downgrade(&p);
        p.sandbox.connect_active_notify(move |r| {
            if let Some(p) = w.upgrade() {
                p.set(&["agent", "sandbox", if r.is_active() { "on" } else { "off" }])
            }
        });
        let w = Rc::downgrade(&p);
        p.push.connect_selected_notify(move |r| {
            if let Some(p) = w.upgrade() {
                let k = logic::PUSH_CHOICES.get(r.selected() as usize).map(|c| c.0).unwrap_or("on");
                p.set(&["agent", "sandbox", "push", k])
            }
        });
        let w = Rc::downgrade(&p);
        p.messages.connect_active_notify(move |r| {
            if let Some(p) = w.upgrade() {
                p.set(&["agent", "messages", if r.is_active() { "on" } else { "off" }])
            }
        });
        let w = Rc::downgrade(&p);
        p.cap.connect_value_notify(move |_| {
            if let Some(p) = w.upgrade() {
                p.cap_changed()
            }
        });
        let w = Rc::downgrade(&p);
        p.delivery.connect_selected_notify(move |_| {
            if let Some(p) = w.upgrade() {
                p.set_delivery()
            }
        });
        let w = Rc::downgrade(&p);
        p.introduce.connect_active_notify(move |r| {
            if let Some(p) = w.upgrade() {
                p.set(&["agent", "messages", "announce", if r.is_active() { "on" } else { "off" }])
            }
        });
        let w = Rc::downgrade(&p);
        p.announce.connect_active_notify(move |r| {
            if let Some(p) = w.upgrade() {
                p.set(&["machine", "announce", if r.is_active() { "on" } else { "off" }])
            }
        });
        let w = Rc::downgrade(&p);
        p.tidy.connect_selected_notify(move |_| {
            if let Some(p) = w.upgrade() {
                p.set_tidy()
            }
        });
        let w = Rc::downgrade(&p);
        run(&[pulsar(), "--json".into(), "agent".into(), "settings".into()], move |ok, out| {
            if let Some(p) = w.upgrade() {
                p.loaded(ok, &out)
            }
        });
        let w = Rc::downgrade(&p);
        run(&[pulsar(), "--json".into(), "machine".into(), "announce".into()], move |ok, out| {
            if let Some(p) = w.upgrade() {
                p.announced(ok, &out)
            }
        });
        let w = Rc::downgrade(&p);
        run(&[pulsar(), "--json".into(), "machine".into(), "discover".into()], move |ok, out| {
            if let Some(p) = w.upgrade() {
                p.discovered(ok, &out)
            }
        });
        let w = Rc::downgrade(&p);
        pair_button.connect_clicked(move |_| {
            if let Some(p) = w.upgrade() {
                PairDialog::open(&p);
            }
        });
        p.load_phones();
        // the dialog holds the Rust side as long as it lives
        let keep = RefCell::new(Some(p.clone()));
        p.dialog.connect_closed(move |_| {
            keep.borrow_mut().take();
        });
        p
    }

    pub fn load_phones(self: &Rc<Self>) {
        let w = Rc::downgrade(self);
        run(&[pulsar(), "--json".into(), "machine".into(), "pair".into(), "--list".into()], move |ok, out| {
            if let Some(p) = w.upgrade() {
                p.phones(ok, &out)
            }
        });
    }

    fn phones(self: &Rc<Self>, ok: bool, out: &str) {
        for r in self.phone_rows.borrow_mut().drain(..) {
            self.phones_group.remove(&r);
        }
        let list = if ok { pulsar_gui::json::from_str::<Value>(out).ok() } else { None };
        let Some(Value::Array(list)) = list else { return };
        for ph in list.into_iter().filter(|v| v.as_object().is_some()) {
            let name = ph.get_str_t("name").unwrap_or("phone").to_string();
            let sub = match ph.get_str_t("paired") {
                Some(d) => format!("Paired {d}"),
                None => ph.get_str("fingerprint").unwrap_or("").to_string(),
            };
            let row = adw::ActionRow::builder().title(glib::markup_escape_text(&name)).subtitle(glib::markup_escape_text(&sub)).build();
            let rm = gtk::Button::builder().label("Remove").valign(gtk::Align::Center).css_classes(["destructive-action"]).build();
            let w = Rc::downgrade(self);
            rm.connect_clicked(move |_| {
                if let Some(p) = w.upgrade() {
                    p.remove_phone(&ph)
                }
            });
            row.add_suffix(&rm);
            self.phones_group.add(&row);
            self.phone_rows.borrow_mut().push(row);
        }
    }

    fn remove_phone(self: &Rc<Self>, ph: &Value) {
        let name = ph.get_str_t("name").unwrap_or("this phone").to_string();
        let who = ph.get_str_t("fingerprint").unwrap_or(&name).to_string();
        let d = adw::AlertDialog::builder()
            .heading(format!("Remove {name}?"))
            .body("Its key comes out of this machine's authorized_keys, so it can't log in here until you pair it again.")
            .build();
        d.add_response("cancel", "Cancel");
        d.add_response("remove", "Remove");
        d.set_response_appearance("remove", adw::ResponseAppearance::Destructive);
        let w = Rc::downgrade(self);
        d.connect_response(None, move |_, response| {
            if response != "remove" {
                return;
            }
            let w = w.clone();
            let name = name.clone();
            run(&[pulsar(), "machine".into(), "pair".into(), "--revoke".into(), who.clone()], move |ok, out| {
                let Some(p) = w.upgrade() else { return };
                let msg = if ok {
                    format!("Removed {name}")
                } else {
                    text::first_chars(out.trim().lines().next_back().unwrap_or("Could not remove it"), 120).to_string()
                };
                p.dialog.add_toast(adw::Toast::new(&glib::markup_escape_text(&msg)));
                p.load_phones();
            });
        });
        d.present(Some(&self.dialog));
    }

    fn announced(&self, ok: bool, out: &str) {
        let d = if ok { pulsar_gui::json::from_str::<Value>(out).ok() } else { None };
        let busy = self.busy.replace(true);
        self.announce.set_active(d.as_ref().is_some_and(|d| d.as_object().is_some() && d.get_str("announce") == Some("on")));
        self.busy.set(busy);
        self.announce.set_sensitive(true);
    }

    fn discovered(self: &Rc<Self>, ok: bool, out: &str) {
        let found = if ok { pulsar_gui::json::from_str::<Value>(out).ok() } else { None };
        for r in self.found_rows.borrow_mut().drain(..) {
            self.machines_group.remove(&r);
        }
        let others: Vec<Value> = match &found {
            Some(Value::Array(l)) => l.iter().filter(|m| m.as_object().is_some() && m.get("self").and_then(Value::as_bool) != Some(true)).cloned().collect(),
            _ => vec![],
        };
        self.found.set_visible(others.is_empty());
        self.found.set_title(if found.is_some() {
            "No other Pulsar machines are announcing on this network"
        } else {
            "Could not look for Pulsar machines"
        });
        self.found.set_subtitle(if found.is_some() { "Turn this on in their Preferences too" } else { "" });
        for m in others {
            let sub: Vec<String> = [
                m.get_str_t("target").map(str::to_string),
                m.get_str_t("release").map(|r| format!("Pulsar {r}")),
                if m.get("ssh").and_then(Value::as_bool) == Some(true) { None } else { Some("SSH is off there".into()) },
            ]
            .into_iter()
            .flatten()
            .collect();
            let name = m.get_str_t("name").map(str::to_string).unwrap_or("?".into());
            let row = adw::ActionRow::builder().title(glib::markup_escape_text(&name)).subtitle(glib::markup_escape_text(&sub.join(" · "))).build();
            row.add_prefix(&gtk::Image::from_icon_name("network-server-symbolic"));
            if m.get("added").and_then(Value::as_bool) == Some(true) {
                row.add_suffix(&gtk::Label::builder().label("Added").css_classes(["dim-label"]).build());
            } else {
                let add = gtk::Button::builder().label("Add").valign(gtk::Align::Center).build();
                let w = Rc::downgrade(self);
                add.connect_clicked(move |b| {
                    if let Some(p) = w.upgrade() {
                        p.add_machine(b, &m)
                    }
                });
                row.add_suffix(&add);
            }
            self.machines_group.add(&row);
            self.found_rows.borrow_mut().push(row);
        }
    }

    fn add_machine(self: &Rc<Self>, button: &gtk::Button, m: &Value) {
        button.set_sensitive(false);
        let name = m.get_str("name").unwrap_or_default().to_string();
        let target = m.get_str("target").unwrap_or_default().to_string();
        let w = Rc::downgrade(self);
        let b = button.clone();
        let (n2, t2) = (name.clone(), target.clone());
        run(&[pulsar(), "machine".into(), "add".into(), name, target], move |ok, out| {
            let Some(p) = w.upgrade() else { return };
            if ok {
                p.dialog.add_toast(adw::Toast::new(&glib::markup_escape_text(&format!("Added {n2}. Its sessions show in the list."))));
                if let Some(win) = p.win.upgrade() {
                    win.refresh();
                    let w2 = Rc::downgrade(&win);
                    run(&[pulsar(), "machine".into(), "list".into(), "--json".into()], move |ok, out| {
                        if let Some(win) = w2.upgrade() {
                            win.machines_answer(ok, &out)
                        }
                    });
                }
                let w3 = Rc::downgrade(&p);
                run(&[pulsar(), "--json".into(), "machine".into(), "discover".into()], move |ok, out| {
                    if let Some(p) = w3.upgrade() {
                        p.discovered(ok, &out)
                    }
                });
                return;
            }
            b.set_sensitive(true);
            // almost always: this machine's key isn't on that one yet
            let last = ((&out).trim()).lines().next_back().unwrap_or("").to_string();
            let d = adw::AlertDialog::builder()
                .heading(format!("Could not reach {n2}"))
                .body(format!(
                    "Copy your SSH key to {n2} from a terminal (it asks for your password there once):\n\nssh-copy-id {t2}\n\nThen click Add again.\n\n{}",
                    text::first_chars(&last, 300)
                ))
                .build();
            d.set_body_use_markup(false);
            d.add_response("ok", "Close");
            d.present(Some(&p.dialog));
        });
    }

    fn loaded(&self, ok: bool, out: &str) {
        let Some(s) = model::settings_loaded(ok, out) else {
            self.dialog.add_toast(adw::Toast::new("Could not read the agent settings"));
            return;
        };
        let names: Vec<String> = s.agents.iter().map(|a| agent_name(a).map(String::from).unwrap_or(a.clone())).collect();
        *self.agents.borrow_mut() = s.agents.clone();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        self.agent.set_model(Some(&strings(&refs)));
        if let Some(i) = s.agent {
            self.agent.set_selected(i as u32);
        }
        self.agent.set_sensitive(s.agents.len() > 1);
        self.sandbox.set_active(s.sandbox);
        self.push.set_selected(s.push as u32);
        self.messages.set_active(s.messages);
        self.cap.set_value(s.cap as f64);
        self.delivery.set_selected(s.delivery as u32);
        self.delivery.set_subtitle(logic::DELIVERY_CHOICES[s.delivery].2);
        self.introduce.set_active(s.announce);
        for w in [
            self.sandbox.upcast_ref::<gtk::Widget>(),
            self.push.upcast_ref(),
            self.messages.upcast_ref(),
            self.cap.upcast_ref(),
            self.delivery.upcast_ref(),
            self.introduce.upcast_ref(),
        ] {
            w.set_sensitive(true);
        }
        self.busy.set(false);
    }

    pub fn set(&self, args: &[&str]) {
        if self.busy.get() {
            return;
        }
        let mut argv = vec![pulsar()];
        argv.extend(args.iter().map(|s| s.to_string()));
        let d = self.dialog.downgrade();
        run(&argv, move |ok, out| {
            if ok {
                return;
            }
            let Some(d) = d.upgrade() else { return };
            let last = ((&out).trim()).lines().next_back().map(|s| s.to_string()).unwrap_or("Could not save that".into());
            d.add_toast(adw::Toast::new(&glib::markup_escape_text(text::first_chars(&last, 120))));
        });
    }

    fn set_agent(&self) {
        let i = self.agent.selected() as usize;
        let a = self.agents.borrow().get(i).cloned();
        if !self.busy.get() {
            if let Some(a) = a {
                self.set(&["agent", "default", &a]);
                if let Some(win) = self.win.upgrade() {
                    win.launcher.load_agents();
                }
            }
        }
    }

    fn set_delivery(&self) {
        let i = self.delivery.selected() as usize;
        if let Some(c) = logic::DELIVERY_CHOICES.get(i) {
            self.delivery.set_subtitle(c.2);
            self.set(&["agent", "messages", "delivery", c.0]);
        }
    }

    /// one write when the spinning stops, not one per step
    fn cap_changed(self: &Rc<Self>) {
        if self.busy.get() {
            return;
        }
        if let Some(t) = self.cap_timer.borrow_mut().take() {
            t.remove();
        }
        let w = Rc::downgrade(self);
        let id = glib::timeout_add_local(std::time::Duration::from_millis(600), move || {
            if let Some(p) = w.upgrade() {
                p.cap_timer.borrow_mut().take();
                let cap = (p.cap.value() as i64).to_string();
                p.set(&["agent", "messages", "--cap", &cap]);
            }
            glib::ControlFlow::Break
        });
        *self.cap_timer.borrow_mut() = Some(id);
    }

    fn set_tidy(&self) {
        let i = self.tidy.selected() as usize;
        if let (Some(c), Some(win)) = (logic::TIDY_CHOICES.get(i), self.win.upgrade()) {
            win.state.borrow_mut().set("tidy_days", Value::from(c.0));
            win.remember(&[]);
        }
    }
}

/// Archived sessions: back to the list, or deleted now. Pulsar deletes them
/// after a week anyway, or as long as Preferences says.
pub fn archived(win: &Rc<Agents>) -> adw::Dialog {
    let d = adw::Dialog::builder().title("Archived").content_width(480).build();
    let page = adw::PreferencesPage::new();
    let group = adw::PreferencesGroup::new();
    let now = Agents::now();
    let mut arch: Vec<Value> = win.sessions.borrow().iter().map(|(_, s)| s.clone()).filter(|s| s.get("archived").is_some_and(Value::is_number)).collect();
    let at = |s: &Value| s.get("archived").and_then(Value::as_f64).unwrap_or(0.0);
    arch.sort_by(|a, b| at(b).partial_cmp(&at(a)).unwrap_or(std::cmp::Ordering::Equal));
    for s in arch {
        let sub: Vec<String> = [home(Some(&session_project(&s))), deleted_in(s.get("archived").unwrap(), now, win.tidy_days())]
            .into_iter()
            .filter(|x| !x.is_empty())
            .collect();
        let row = adw::ActionRow::builder().title(glib::markup_escape_text(&session_title(&s))).subtitle(glib::markup_escape_text(&sub.join(" · "))).build();
        let back = gtk::Button::builder().label("Restore").valign(gtk::Align::Center).build();
        let gone = gtk::Button::builder()
            .icon_name("user-trash-symbolic")
            .tooltip_text("Delete Now")
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        let (w, n, r, g) = (Rc::downgrade(win), s.get_str("name").unwrap_or_default().to_string(), row.clone(), group.clone());
        back.connect_clicked(move |_| {
            if let Some(win) = w.upgrade() {
                win.unarchive(&n);
            }
            g.remove(&r);
        });
        let (w, r, g, dd) = (Rc::downgrade(win), row.clone(), group.clone(), d.clone());
        let s2 = s.clone();
        gone.connect_clicked(move |_| {
            let a = adw::AlertDialog::builder().heading(format!("Delete {}?", session_title(&s2))).body(forget_body(&s2)).build();
            a.add_response("cancel", "Cancel");
            a.add_response("delete", "Delete");
            a.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
            a.set_close_response("cancel");
            let (w, r, g, name) = (w.clone(), r.clone(), g.clone(), s2.get_str("name").unwrap_or_default().to_string());
            a.connect_response(None, move |_, resp| {
                if resp == "delete" {
                    if let Some(win) = w.upgrade() {
                        win.delete(&name);
                    }
                    g.remove(&r);
                }
            });
            a.present(Some(&dd));
        });
        row.add_suffix(&back);
        row.add_suffix(&gone);
        group.add(&row);
    }
    page.add(&group);
    let tv = adw::ToolbarView::builder().content(&page).build();
    tv.add_top_bar(&adw::HeaderBar::new());
    d.set_child(Some(&tv));
    d
}


/// A QR code for the Pulsar Agents iPhone app (`pulsar machine pair
/// --start`), watched until the phone uses it; closing the window first
/// makes the code useless.
pub struct PairDialog {
    pub dialog: adw::Dialog,
    prefs: std::rc::Weak<Preferences>,
    /// what the window shows: the code, a message, a button
    pub body: gtk::Box,
    id: RefCell<Option<String>>,
    /// starting, pending, paired, expired or cancelled
    pub state: RefCell<String>,
    timer: RefCell<Option<glib::SourceId>>,
}

impl PairDialog {
    pub fn open(prefs: &Rc<Preferences>) -> Rc<PairDialog> {
        let dialog = adw::Dialog::builder().title("Pair a Phone").content_width(420).build();
        let body = gtk::Box::builder()
            .orientation(gtk::Orientation::Vertical)
            .spacing(12)
            .margin_top(12)
            .margin_bottom(24)
            .margin_start(24)
            .margin_end(24)
            .build();
        let tv = adw::ToolbarView::builder().content(&body).build();
        tv.add_top_bar(&adw::HeaderBar::new());
        dialog.set_child(Some(&tv));
        let d = Rc::new(PairDialog {
            dialog,
            prefs: Rc::downgrade(prefs),
            body,
            id: RefCell::new(None),
            state: RefCell::new("starting".into()),
            timer: RefCell::new(None),
        });
        // the dialog holds the Rust side as long as it lives
        let keep = RefCell::new(Some(d.clone()));
        d.dialog.connect_closed(move |_| {
            if let Some(d) = keep.borrow_mut().take() {
                d.closed();
            }
        });
        d.start();
        d.dialog.present(Some(&prefs.dialog));
        d
    }

    fn clear(&self) {
        while let Some(c) = self.body.first_child() {
            self.body.remove(&c);
        }
    }

    fn message(self: &Rc<Self>, heading: &str, body: &str, button: Option<(&str, fn(&Rc<PairDialog>))>) {
        self.clear();
        self.body.append(&gtk::Label::builder().label(heading).css_classes(["title-2"]).wrap(true).build());
        if !body.is_empty() {
            self.body.append(&gtk::Label::builder().label(body).wrap(true).justify(gtk::Justification::Center).build());
        }
        if let Some((label, action)) = button {
            let b = gtk::Button::builder().label(label).halign(gtk::Align::Center).css_classes(["pill", "suggested-action"]).build();
            let w = Rc::downgrade(self);
            b.connect_clicked(move |_| {
                if let Some(d) = w.upgrade() {
                    action(&d)
                }
            });
            self.body.append(&b);
        }
    }

    fn start(self: &Rc<Self>) {
        *self.state.borrow_mut() = "starting".into();
        self.message("Making a code…", "", None);
        let w = Rc::downgrade(self);
        run(&[pulsar(), "--json".into(), "machine".into(), "pair".into(), "--start".into()], move |ok, out| {
            if let Some(d) = w.upgrade() {
                d.started(ok, &out)
            }
        });
    }

    fn started(self: &Rc<Self>, ok: bool, out: &str) {
        let v = if ok { pulsar_gui::json::from_str::<Value>(out).ok() } else { None };
        let Some(v) = v.filter(|v| v.get_str_t("id").is_some()) else {
            let err = out.trim().lines().next_back().unwrap_or("Could not make a code").trim_start_matches("pulsar: ").to_string();
            if err.contains("SSH server is off") {
                self.message(
                    "Turn on SSH first",
                    "Your phone reaches this machine over SSH, which Pulsar leaves off. Turning it on asks for your password.",
                    Some(("Turn On SSH", PairDialog::sshd)),
                );
            } else {
                self.message("Could not make a code", &err, Some(("Try Again", PairDialog::start)));
            }
            return;
        };
        *self.id.borrow_mut() = v.get_str("id").map(str::to_string);
        *self.state.borrow_mut() = "pending".into();
        self.clear();
        match v.get_str_t("png") {
            Some(png) => {
                let pic = gtk::Picture::for_filename(png);
                pic.set_size_request(300, 300);
                pic.set_can_shrink(true);
                self.body.append(&pic);
            }
            None => {
                let code = gtk::Label::builder()
                    .label(v.get_str("code").unwrap_or(""))
                    .selectable(true)
                    .wrap(true)
                    .wrap_mode(pango::WrapMode::Char)
                    .css_classes(["monospace"])
                    .build();
                self.body.append(&code);
            }
        }
        let until = v
            .get("expires")
            .and_then(Value::as_i64)
            .and_then(|e| glib::DateTime::from_unix_local(e).ok())
            .and_then(|t| t.format("%H:%M").ok())
            .map(|s| s.to_string())
            .unwrap_or_default();
        self.body.append(
            &gtk::Label::builder()
                .label("In the Pulsar Agents app, tap Add machine, then Scan Code. Your iPhone's Camera works too.")
                .wrap(true)
                .justify(gtk::Justification::Center)
                .build(),
        );
        self.body.append(&gtk::Label::builder().label(format!("It works once, until {until}.")).css_classes(["dim-label"]).build());
        let w = Rc::downgrade(self);
        let id = glib::timeout_add_local(std::time::Duration::from_millis(1500), move || {
            let Some(d) = w.upgrade() else { return glib::ControlFlow::Break };
            d.poll()
        });
        *self.timer.borrow_mut() = Some(id);
    }

    fn poll(self: &Rc<Self>) -> glib::ControlFlow {
        let id = self.id.borrow().clone();
        let Some(id) = id.filter(|_| *self.state.borrow() == "pending") else {
            self.timer.borrow_mut().take();
            return glib::ControlFlow::Break;
        };
        let w = Rc::downgrade(self);
        run(&[pulsar(), "--json".into(), "machine".into(), "pair".into(), "--status".into(), id], move |ok, out| {
            if let Some(d) = w.upgrade() {
                d.polled(ok, &out)
            }
        });
        glib::ControlFlow::Continue
    }

    fn polled(self: &Rc<Self>, ok: bool, out: &str) {
        let v = if ok { pulsar_gui::json::from_str::<Value>(out).ok() } else { None };
        let Some(v) = v.filter(|_| *self.state.borrow() == "pending") else { return };
        match v.get_str("state") {
            Some("paired") => {
                *self.state.borrow_mut() = "paired".into();
                let phone = v.get_str_t("phone").unwrap_or("your phone").to_string();
                self.message(
                    &format!("Paired {phone}"),
                    "It lists this machine's sessions now. Remove it under Phones in Preferences.",
                    None,
                );
                if let Some(p) = self.prefs.upgrade() {
                    p.load_phones();
                }
                let w = Rc::downgrade(self);
                glib::timeout_add_local_once(std::time::Duration::from_millis(2500), move || {
                    if let Some(d) = w.upgrade() {
                        d.dialog.close();
                    }
                });
            }
            Some(st @ ("expired" | "cancelled")) => {
                *self.state.borrow_mut() = st.to_string();
                self.message("The code expired", "Make a new one when your phone is ready.", Some(("New Code", PairDialog::start)));
            }
            _ => {}
        }
    }

    fn sshd(self: &Rc<Self>) {
        self.message("Turning on SSH…", "", None);
        let w = Rc::downgrade(self);
        run(&["pkexec".into(), "systemctl".into(), "enable".into(), "--now".into(), "sshd.service".into()], move |ok, out| {
            let Some(d) = w.upgrade() else { return };
            if ok {
                d.start();
            } else {
                let last = out.trim().lines().next_back().unwrap_or("").to_string();
                d.message("SSH is still off", &last, Some(("Try Again", PairDialog::sshd)));
            }
        });
    }

    fn closed(&self) {
        if let Some(t) = self.timer.borrow_mut().take() {
            t.remove();
        }
        let id = self.id.borrow().clone();
        if *self.state.borrow() == "pending" {
            if let Some(id) = id {
                *self.state.borrow_mut() = "cancelled".into();
                run(&[pulsar(), "machine".into(), "pair".into(), "--cancel".into(), id], |_, _| {});
            }
        }
    }
}
