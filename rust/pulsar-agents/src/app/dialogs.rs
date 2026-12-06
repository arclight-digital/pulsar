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
    let work = adw::PreferencesGroup::builder().title("Working with Agents").build();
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
    let keys = adw::PreferencesGroup::builder().title("Keyboard Shortcuts").build();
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
        let new = adw::PreferencesGroup::builder().title("New Sessions").build();
        let agent = adw::ComboRow::builder().title("Agent").sensitive(false).build();
        new.add(&agent);
        let sandbox =
            adw::SwitchRow::builder().title("Sandbox").subtitle("The agent sees only its project folder").sensitive(false).build();
        new.add(&sandbox);
        let push_names: Vec<&str> = logic::PUSH_CHOICES.iter().map(|(_, t)| *t).collect();
        let push = adw::ComboRow::builder().title("Sandbox Pushes").model(&strings(&push_names)).sensitive(false).build();
        new.add(&push);
        page.add(&new);

        let talk = adw::PreferencesGroup::builder().title("Messages Between Sessions").build();
        let messages = adw::SwitchRow::builder().title("Allow Messages").sensitive(false).build();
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
            .title("Announce New Sessions")
            .subtitle("A new session tells the others in its project who it is")
            .sensitive(false)
            .build();
        messages.bind_property("active", &introduce, "visible").sync_create().build();
        talk.add(&introduce);
        page.add(&talk);

        // your other Pulsar machines: this one found by them (off unless
        // turned on), and the ones announcing here, each a click from being added
        let mach = adw::PreferencesGroup::builder().title("Your Machines").build();
        let announce = adw::SwitchRow::builder()
            .title("Announce This Machine")
            .subtitle("Your other Pulsar machines on this network can add it")
            .sensitive(false)
            .build();
        mach.add(&announce);
        let found = adw::ActionRow::builder().title("Looking for Pulsar machines…").activatable(false).build();
        mach.add(&found);
        page.add(&mach);

        let keep = adw::PreferencesGroup::builder().title("Archived Sessions").build();
        let tnames: Vec<&str> = logic::TIDY_CHOICES.iter().map(|(_, t)| *t).collect();
        let tidy = adw::ComboRow::builder()
            .title("Delete After")
            .subtitle("With their snapshots and scratch folders; branches stay")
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
        // the dialog holds the Rust side as long as it lives
        let keep = RefCell::new(Some(p.clone()));
        p.dialog.connect_closed(move |_| {
            keep.borrow_mut().take();
        });
        p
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
                p.dialog.add_toast(adw::Toast::new(&glib::markup_escape_text(&format!("Added {n2}: its sessions show in the list"))));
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
                    "Put your SSH key there first, from a terminal (it asks for your password on {n2} once):\n\nssh-copy-id {t2}\n\nThen Add again.\n\n{}",
                    text::first_chars(&last, 300)
                ))
                .build();
            d.set_body_use_markup(false);
            d.add_response("ok", "OK");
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

