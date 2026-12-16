//! The small widgets: a session's icon, the meters, the header's title,
//! the sidebar's rows and their drag.

use pulsar_gui::json::J;
use super::win::W;
use adw::prelude::*;
use gtk::{gdk, gio, pango};
use gtk4 as gtk;
use libadwaita as adw;
use crate::model;
use pulsar_gui::json::Value;
use pulsar_gui::{hsl_rgb, project_label, session_icon, session_status, session_title, split_project, Icon};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// A CSS class on or off, touched only when that changes.
pub fn set_class(widget: &impl IsA<gtk::Widget>, name: &str, on: bool) {
    if widget.has_css_class(name) != on {
        if on {
            widget.add_css_class(name)
        } else {
            widget.remove_css_class(name)
        }
    }
}

/// The children of a widget, in order
pub fn kids(w: &impl IsA<gtk::Widget>) -> Vec<gtk::Widget> {
    let mut out = Vec::new();
    let mut c = w.first_child();
    while let Some(x) = c {
        c = x.next_sibling();
        out.push(x);
    }
    out
}

pub fn clear_box(b: &gtk::Box) {
    while let Some(c) = b.first_child() {
        b.remove(&c);
    }
}

pub fn clear_list(l: &gtk::ListBox) {
    while let Some(c) = l.first_child() {
        l.remove(&c);
    }
}

/// A session's own icon (session_icon): an outline in one hue with a shape
/// inside it in another, from a short fixed list. The same name always
/// draws the same icon, so two sessions of one agent are told apart at a
/// glance.
pub struct SessionIcon {
    pub area: gtk::DrawingArea,
    pub icon: Rc<Cell<Option<Icon>>>,
}

impl SessionIcon {
    pub fn new(name: &str, size: i32) -> SessionIcon {
        let area = gtk::DrawingArea::builder().content_width(size).content_height(size).css_classes(["tile", "glyph"]).build();
        let icon: Rc<Cell<Option<Icon>>> = Rc::new(Cell::new(None));
        let i = icon.clone();
        area.set_draw_func(move |_a, cr, w, h| draw(cr, w as f64, h as f64, i.get()));
        // held weakly, and let go when the icon is: the style manager lives
        // as long as the app, and the launcher's cards come and go
        let sm = adw::StyleManager::default();
        let weak = area.downgrade();
        let hid = sm.connect_dark_notify(move |_| {
            if let Some(a) = weak.upgrade() {
                a.queue_draw()
            }
        });
        let hid = RefCell::new(Some(hid));
        area.connect_destroy(move |_| {
            if let Some(h) = hid.borrow_mut().take() {
                adw::StyleManager::default().disconnect(h);
            }
        });
        let me = SessionIcon { area, icon };
        me.set_glyph(name);
        me
    }

    pub fn set_glyph(&self, name: &str) {
        let icon = if name.is_empty() { None } else { Some(session_icon(name)) };
        if icon != self.icon.get() {
            self.icon.set(icon);
            self.area.queue_draw();
        }
    }
}

fn draw(cr: &cairo::Context, w: f64, h: f64, icon: Option<Icon>) {
    use std::f64::consts::PI;
    let Some((outline, inside, turn, hue, _hue2)) = icon else { return };
    let rad = |d: f64| d * PI / 180.0;
    let dark = adw::StyleManager::default().is_dark();
    // an avatar, not a light: every icon is the same muted tile in its hue,
    // the glyph inside in one lighter tone of it, with a subtle inset rim
    let (tr, tg, tb) = hsl_rgb(hue as f64, 0.36, if dark { 0.23 } else { 0.87 });
    let (gr, gg, gb) = hsl_rgb(hue as f64, 0.60, if dark { 0.77 } else { 0.34 });
    let r0 = w * 0.27;
    cr.new_sub_path();
    for (x, y, a) in [(w - r0, r0, -90.0), (w - r0, h - r0, 0.0), (r0, h - r0, 90.0), (r0, r0, 180.0)] {
        cr.arc(x, y, r0, rad(a), rad(a + 90.0));
    }
    cr.close_path();
    cr.set_source_rgb(tr, tg, tb);
    let _ = cr.fill();

    // delicate 1 px inner rim for sculpted depth in both themes
    let pad = 0.75;
    let r1 = (r0 - pad).max(1.0);
    cr.new_sub_path();
    for (x, y, a) in [
        (w - pad - r1, pad + r1, -90.0),
        (w - pad - r1, h - pad - r1, 0.0),
        (pad + r1, h - pad - r1, 90.0),
        (pad + r1, pad + r1, 180.0),
    ] {
        cr.arc(x, y, r1, rad(a), rad(a + 90.0));
    }
    cr.close_path();
    if dark {
        cr.set_source_rgba(1.0, 1.0, 1.0, 0.09);
    } else {
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.07);
    }
    cr.set_line_width(1.0);
    let _ = cr.stroke();

    let (cx, cy) = (w / 2.0, h / 2.0);
    let big_r = w.min(h) * 0.27;
    cr.set_source_rgb(gr, gg, gb);
    cr.set_line_width((w * 0.045).max(1.2));
    cr.set_line_join(cairo::LineJoin::Round);
    match outline {
        "circle" => cr.arc(cx, cy, big_r, 0.0, 2.0 * PI),
        "squircle" => {
            let (q, rr) = (big_r * 0.92, big_r * 0.45);
            cr.new_sub_path();
            for (x, y, a) in [
                (cx + q - rr, cy - q + rr, -90.0),
                (cx + q - rr, cy + q - rr, 0.0),
                (cx - q + rr, cy + q - rr, 90.0),
                (cx - q + rr, cy - q + rr, 180.0),
            ] {
                cr.arc(x, y, rr, rad(a), rad(a + 90.0));
            }
            cr.close_path();
        }
        "hexagon" => {
            for k in 0..6 {
                let a = rad(60.0 * k as f64 - 90.0);
                cr.line_to(cx + big_r * a.cos(), cy + big_r * a.sin());
            }
            cr.close_path();
        }
        _ => {
            for (dx, dy) in [(0.0, -big_r), (big_r, 0.0), (0.0, big_r), (-big_r, 0.0)] {
                cr.line_to(cx + dx * 1.1, cy + dy * 1.1);
            }
            cr.close_path();
        }
    }
    let _ = cr.stroke();

    let r = big_r * 0.5;
    match inside {
        "dot" => {
            cr.arc(cx, cy, big_r * 0.3, 0.0, 2.0 * PI);
            let _ = cr.fill();
        }
        "ring" => {
            cr.set_line_width((big_r * 0.14).max(1.0));
            cr.arc(cx, cy, big_r * 0.38, 0.0, 2.0 * PI);
            let _ = cr.stroke();
        }
        "half" => {
            let a = rad(90.0 * turn as f64);
            cr.arc(cx, cy, r, a, a + PI);
            cr.close_path();
            let _ = cr.fill();
        }
        "quarter" => {
            let a = rad(90.0 * turn as f64);
            cr.move_to(cx, cy);
            cr.arc(cx, cy, r * 1.1, a, a + PI / 2.0);
            cr.close_path();
            let _ = cr.fill();
        }
        "orbit" => {
            let a = rad(45.0 * turn as f64 - 90.0);
            cr.arc(cx + r * a.cos(), cy + r * a.sin(), big_r * 0.2, 0.0, 2.0 * PI);
            let _ = cr.fill();
        }
        _ => {
            let (q, gap) = (big_r * 0.3, big_r * 0.16);
            for x in [cx - gap / 2.0 - q, cx + gap / 2.0] {
                for y in [cy - gap / 2.0 - q, cy + gap / 2.0] {
                    cr.rectangle(x, y, q, q);
                }
            }
            let _ = cr.fill();
        }
    }
}

pub fn meter_bar(width: i32) -> gtk::LevelBar {
    let bar = gtk::LevelBar::builder()
        .min_value(0.0)
        .max_value(100.0)
        .css_classes(["meter", "flat"])
        .valign(gtk::Align::Center)
        .width_request(width)
        .visible(false)
        .build();
    for o in ["low", "high", "full"] {
        bar.remove_offset_value(Some(o));
    }
    bar
}

pub fn set_meter(bar: &gtk::LevelBar, percent: Option<f64>) {
    bar.set_visible(percent.is_some());
    let Some(p) = percent else { return };
    bar.set_value(p.clamp(0.0, 100.0));
    for c in ["high", "full"] {
        bar.remove_css_class(c);
    }
    if p >= 90.0 {
        bar.add_css_class("full");
    } else if p >= 75.0 {
        bar.add_css_class("high");
    }
}

/// A session's menu as a GMenu (logic::session_menu)
pub fn session_menu(name: Option<&str>) -> gio::Menu {
    let m = gio::Menu::new();
    for sec in crate::logic::session_menu(name) {
        let s = gio::Menu::new();
        for (label, action, target) in sec {
            let i = gio::MenuItem::new(Some(&label), None);
            match target {
                None => i.set_detailed_action(&action),
                Some(t) => i.set_action_and_target_value(Some(&action), Some(&t.to_variant())),
            }
            s.append_item(&i);
        }
        m.append_section(None, &s);
    }
    m
}

pub fn point(x: f64, y: f64) -> gdk::Rectangle {
    gdk::Rectangle::new(x as i32, y as i32, 1, 1)
}

/// Drag a sidebar row (a session, or a group by its heading): what moves
/// with the pointer is a small card of it, the row itself fades where it
/// was, and the list opens a gap where it would land.
pub fn reorder_dnd(row: &gtk::ListBoxRow, win: &W, kind: &'static str, key: &str) {
    let src = gtk::DragSource::builder().actions(gdk::DragAction::MOVE).build();
    let payload = format!("{kind}\t{key}");
    src.connect_prepare(move |_, _, _| Some(gdk::ContentProvider::for_value(&payload.to_value())));
    let (w1, k1) = (win.clone(), key.to_string());
    src.connect_drag_begin(move |_, drag| {
        let Some(win) = w1.upgrade() else { return };
        let card = gtk::Box::builder().spacing(8).css_classes(["drag-card"]).build();
        if kind == "session" {
            let s = win.sessions.borrow().get(&k1).cloned().unwrap_or_else(|| pulsar_gui::json::json!({"name": k1.as_str()}));
            let icon = SessionIcon::new(&k1, 20);
            icon.set_glyph(&s.get_str_t("icon").map(String::from).unwrap_or(k1.clone()));
            card.append(&icon.area);
            card.append(&gtk::Label::builder().label(session_title(&s)).ellipsize(pango::EllipsizeMode::End).max_width_chars(28).build());
        } else {
            let projects: Vec<String> = win.groups().into_iter().map(|(p, _)| p).collect();
            card.append(
                &gtk::Label::builder()
                    .label(project_label(&k1, &projects))
                    .css_classes(["project-label"])
                    .ellipsize(pango::EllipsizeMode::End)
                    .max_width_chars(28)
                    .build(),
            );
        }
        let icon = gtk::DragIcon::for_drag(drag);
        icon.downcast_ref::<gtk::DragIcon>().unwrap().set_child(Some(&card));
        drag.set_hotspot(14, 14);
        win.drag_begin(kind, &k1);
    });
    let w2 = win.clone();
    src.connect_drag_end(move |_, _, _| {
        if let Some(win) = w2.upgrade() {
            if win.drag.borrow().is_some() {
                win.drag_end();
            }
        }
    });
    let w3 = win.clone();
    src.connect_drag_cancel(move |_, _, _| {
        if let Some(win) = w3.upgrade() {
            if win.drag.borrow().is_some() {
                win.drag_end();
            }
        }
        false
    });
    row.add_controller(src);
}

/// The open session's name over what it is doing, as a window title shows
/// them, with its state's dot beside the name (not beside both lines); a
/// spacer as wide on the other side keeps the name centered.
pub struct HeaderTitle {
    pub widget: gtk::Box,
    pub dot: gtk::Box,
    pub label: gtk::Label,
    pub sub: gtk::Label,
}

impl HeaderTitle {
    pub fn new() -> HeaderTitle {
        let widget =
            gtk::Box::builder().orientation(gtk::Orientation::Vertical).valign(gtk::Align::Center).halign(gtk::Align::Center).build();
        let line = gtk::Box::builder().spacing(8).halign(gtk::Align::Center).build();
        let dot = gtk::Box::builder().css_classes(["title-dot"]).valign(gtk::Align::Center).visible(false).build();
        let label = gtk::Label::builder().css_classes(["title"]).ellipsize(pango::EllipsizeMode::End).single_line_mode(true).build();
        let balance = gtk::Box::builder().width_request(8).visible(false).build();
        dot.bind_property("visible", &balance, "visible").sync_create().build();
        line.append(&dot);
        line.append(&label);
        line.append(&balance);
        let sub = gtk::Label::builder()
            .css_classes(["subtitle"])
            .ellipsize(pango::EllipsizeMode::End)
            .single_line_mode(true)
            .visible(false)
            .build();
        widget.append(&line);
        widget.append(&sub);
        HeaderTitle { widget, dot, label, sub }
    }
    pub fn set_title(&self, text: &str) {
        self.label.set_label(text);
    }
    pub fn set_subtitle(&self, text: &str) {
        self.sub.set_label(text);
        self.sub.set_visible(!text.is_empty());
    }
}

/// Where a dragged row would land: a soft outline the size of what is
/// dragged, so the list around it keeps its shape.
pub fn drop_gap(height: i32) -> gtk::ListBoxRow {
    let r = gtk::ListBoxRow::builder()
        .selectable(false)
        .activatable(false)
        .focusable(false)
        .css_classes(["drop-gap"])
        .height_request(height.max(8))
        .build();
    r.set_child(Some(&gtk::Box::builder().css_classes(["drop-gap-slot"]).vexpand(true).build()));
    r
}

/// A project's heading in the sidebar; activating it folds it.
pub struct ProjectRow {
    pub row: gtk::ListBoxRow,
    pub project: String,
    pub dot: gtk::Box,
    pub wait_pill: gtk::Box,
    pub wait_label: gtk::Label,
    pub count: gtk::Label,
    pub compact: bool,
    pub collapsed: bool,
}

impl ProjectRow {
    pub fn new(project: &str, label: &str, collapsed: bool, compact: bool, win: Option<&W>) -> Rc<ProjectRow> {
        let mut classes = vec!["project"];
        if collapsed {
            classes.push("collapsed");
        }
        let home = pulsar_gui::home(Some(project));
        let row = gtk::ListBoxRow::builder()
            .selectable(false)
            .css_classes(classes)
            .tooltip_text(if home.is_empty() { None } else { Some(home) }.unwrap_or_default())
            .activatable(true)
            .build();
        if pulsar_gui::home(Some(project)).is_empty() {
            row.set_tooltip_text(None);
        }
        if let Some(win) = win {
            // drag the heading, or right-click it, to move the group
            reorder_dnd(&row, win, "project", project);
            let menu = gio::Menu::new();
            for (text, action) in [("Move Group Up", "win.group-up"), ("Move Group Down", "win.group-down")] {
                let item = gio::MenuItem::new(Some(text), None);
                item.set_action_and_target_value(Some(action), Some(&project.to_variant()));
                menu.append_item(&item);
            }
            let pop = gtk::PopoverMenu::from_model(Some(&menu));
            pop.set_parent(&row);
            pop.set_has_arrow(false);
            let click = gtk::GestureClick::builder().button(3).build();
            let p = pop.clone();
            click.connect_pressed(move |_, _, x, y| {
                p.set_pointing_to(Some(&point(x, y)));
                p.popup();
            });
            row.add_controller(click);
            let p2 = pop.clone();
            row.connect_destroy(move |_| p2.unparent());
        }
        // local folder or remote machine icon before the project's name
        let machine = split_project(project).0.map(String::from);
        let bx = gtk::Box::builder().spacing(6).margin_start(8).margin_end(6).build();
        let lead_icon = if machine.is_some() { "network-server-symbolic" } else { "folder-symbolic" };
        bx.append(&gtk::Image::builder().icon_name(lead_icon).pixel_size(12).css_classes(["project-machine"]).build());
        bx.append(
            &gtk::Label::builder()
                .label(label)
                .xalign(0.0)
                .hexpand(true)
                .css_classes(["project-label"])
                .ellipsize(pango::EllipsizeMode::End)
                .build(),
        );
        let wait_dot = gtk::Box::builder().css_classes(["dot", "waiting", "mini"]).valign(gtk::Align::Center).build();
        let wait_label = gtk::Label::builder().css_classes(["numeric"]).valign(gtk::Align::Center).build();
        let wait_pill = gtk::Box::builder().spacing(4).css_classes(["project-wait"]).valign(gtk::Align::Center).visible(false).build();
        wait_pill.append(&wait_dot);
        wait_pill.append(&wait_label);
        let count = gtk::Label::builder().css_classes(["project-count", "numeric"]).valign(gtk::Align::Center).build();
        let dot = gtk::Box::builder().css_classes(["dot"]).valign(gtk::Align::Center).visible(false).build();
        bx.append(&wait_pill);
        bx.append(&dot);
        bx.append(&count);
        // quick new-session button for local project folders, shown on hover
        if machine.is_none() && !project.is_empty() && std::path::Path::new(project).is_dir() {
            if let Some(win) = win {
                let add = gtk::Button::builder()
                    .icon_name("list-add-symbolic")
                    .css_classes(["flat", "project-add"])
                    .tooltip_text(format!("New session in {label}"))
                    .valign(gtk::Align::Center)
                    .focusable(false)
                    .build();
                let w = win.clone();
                let proj = project.to_string();
                add.connect_clicked(move |_| {
                    if let Some(a) = w.upgrade() {
                        a.new_session_in(Some(proj.clone()));
                    }
                });
                bx.append(&add);
            }
        }
        bx.append(
            &gtk::Image::builder()
                .icon_name(if collapsed { "pan-end-symbolic" } else { "pan-down-symbolic" })
                .css_classes(["fold"])
                .pixel_size(12)
                .build(),
        );
        if compact {
            // narrowed: one fixed-size target per group, so nothing in it can
            // widen the column. Another machine's icon, or ⋯ for a folded
            // group; the dot rides its corner.
            row.set_tooltip_text(Some(label));
            let icon = if machine.is_some() {
                Some("network-server-symbolic")
            } else if collapsed {
                Some("view-more-horizontal-symbolic")
            } else {
                None
            };
            match icon {
                None => row.set_child(Some(&gtk::Box::builder().css_classes(["fold-rule"]).build())),
                Some(icon) => {
                    let mut mc = vec!["fold-mark"];
                    if collapsed {
                        mc.push("folded");
                    }
                    let mark = gtk::Overlay::builder().halign(gtk::Align::Center).width_request(32).height_request(24).css_classes(mc).build();
                    mark.set_child(Some(
                        &gtk::Image::builder()
                            .icon_name(icon)
                            .pixel_size(14)
                            .halign(gtk::Align::Center)
                            .valign(gtk::Align::Center)
                            .css_classes(["project-machine"])
                            .build(),
                    ));
                    bx.remove(&dot);
                    dot.set_halign(gtk::Align::End);
                    dot.set_valign(gtk::Align::Start);
                    mark.add_overlay(&dot);
                    row.set_child(Some(&mark));
                }
            }
        } else {
            row.set_child(Some(&bx));
        }
        Rc::new(ProjectRow { row, project: project.to_string(), dot, wait_pill, wait_label, count, compact, collapsed })
    }

    /// Update the project header's session count (or `shown/total` while
    /// filtered), collapsed waiting badge, and live breakdown tooltip.
    pub fn set_stats(&self, shown: usize, total: usize, waiting: usize, working: usize, other: bool, label: &str) {
        let cnt = if shown != total { format!("{shown}/{total}") } else { total.to_string() };
        if self.count.label() != cnt {
            self.count.set_label(&cnt);
        }
        let show_pill = self.collapsed && waiting > 0 && !self.compact;
        if show_pill {
            let ws = waiting.to_string();
            if self.wait_label.label() != ws {
                self.wait_label.set_label(&ws);
            }
        }
        self.wait_pill.set_visible(show_pill);
        let (dot_shown, w, u) = model::group_dot(waiting > 0, other, self.collapsed);
        // expanded: no dot; collapsed wide with waiting: pill replaces bare dot
        self.dot.set_visible(dot_shown && !show_pill);
        set_class(&self.dot, "waiting", w);
        set_class(&self.dot, "unseen", u);
        let base = if self.compact {
            label.to_string()
        } else {
            let h = pulsar_gui::home(Some(&self.project));
            if h.is_empty() { label.to_string() } else { h }
        };
        let mut parts = vec![format!("{total} session{}", if total != 1 { "s" } else { "" })];
        if waiting > 0 {
            parts.push(format!("{waiting} waiting"));
        }
        if working > 0 {
            parts.push(format!("{working} working"));
        }
        self.row.set_tooltip_text(Some(&format!("{base}\n{}", parts.join(" · "))));
    }
}

/// A session: its icon, its title, its agent tag, what it is doing, its
/// context meter, and a dot when it needs you or changed while you weren't
/// looking; a right-click gives its menu (session_menu).
pub struct SessionRow {
    pub row: gtk::ListBoxRow,
    pub name: String,
    pub tile: SessionIcon,
    pub label: gtk::Label,
    pub agent_tag: gtk::Label,
    pub sub: gtk::Label,
    pub msg_pill: gtk::Box,
    pub msg_count: gtk::Label,
    pub pct_label: gtk::Label,
    pub text: gtk::Box,
    pub meter: gtk::LevelBar,
    pub dot: gtk::Box,
    pub lock: gtk::Image,
    pub cdot: gtk::Box,
    pub cmeter: gtk::LevelBar,
    pub popover: gtk::PopoverMenu,
    pub compact: Cell<bool>,
    pub sandboxed: Cell<bool>,
}

impl SessionRow {
    pub fn new(win: &W, name: &str) -> Rc<SessionRow> {
        let row = gtk::ListBoxRow::builder().css_classes(["session"]).build();
        let bx = gtk::Box::builder().spacing(10).margin_top(6).margin_bottom(6).margin_start(4).margin_end(4).build();
        let tile = SessionIcon::new(name, 34);
        tile.area.set_valign(gtk::Align::Center);
        let text = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(2).hexpand(true).valign(gtk::Align::Center).build();
        let title_row = gtk::Box::builder().spacing(6).build();
        let label = gtk::Label::builder().label(name).xalign(0.0).hexpand(true).css_classes(["session-title"]).ellipsize(pango::EllipsizeMode::End).build();
        let agent_tag = gtk::Label::builder().css_classes(["agent-tag"]).valign(gtk::Align::Center).visible(false).build();
        let lock = gtk::Image::builder()
            .icon_name("security-high-symbolic")
            .pixel_size(12)
            .tooltip_text("Sandboxed")
            .visible(false)
            .css_classes(["dim-label"])
            .valign(gtk::Align::Center)
            .build();
        let dot = gtk::Box::builder().css_classes(["dot"]).valign(gtk::Align::Center).visible(false).build();
        title_row.append(&label);
        title_row.append(&lock);
        title_row.append(&dot);
        let meta_row = gtk::Box::builder().spacing(5).build();
        let sub = gtk::Label::builder().xalign(0.0).hexpand(true).css_classes(["caption", "session-sub"]).ellipsize(pango::EllipsizeMode::End).build();
        let msg_count = gtk::Label::builder().css_classes(["numeric"]).valign(gtk::Align::Center).build();
        let msg_pill = gtk::Box::builder().spacing(3).css_classes(["session-msg"]).valign(gtk::Align::Center).visible(false).build();
        msg_pill.append(&gtk::Image::builder().icon_name("mail-unread-symbolic").pixel_size(10).build());
        msg_pill.append(&msg_count);
        let pct_label = gtk::Label::builder().css_classes(["session-pct", "numeric"]).valign(gtk::Align::Center).visible(false).build();
        meta_row.append(&sub);
        meta_row.append(&agent_tag);
        meta_row.append(&msg_pill);
        meta_row.append(&pct_label);
        text.append(&title_row);
        text.append(&meta_row);
        let meter = meter_bar(-1);
        meter.set_margin_top(3);
        text.append(&meter);
        let cdot =
            gtk::Box::builder().css_classes(["dot", "corner"]).halign(gtk::Align::End).valign(gtk::Align::Start).visible(false).build();
        let tile_over = gtk::Overlay::builder().child(&tile.area).build();
        tile_over.add_overlay(&cdot);
        let cmeter = meter_bar(30);
        cmeter.set_halign(gtk::Align::Center);
        let col = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(4).valign(gtk::Align::Center).build();
        col.append(&tile_over);
        col.append(&cmeter);
        bx.append(&col);
        bx.append(&text);
        row.set_child(Some(&bx));
        let popover = gtk::PopoverMenu::from_model(Some(&session_menu(Some(name))));
        popover.set_parent(&row);
        popover.set_has_arrow(false);
        let click = gtk::GestureClick::builder().button(3).build();
        let p = popover.clone();
        click.connect_pressed(move |_, _, x, y| {
            p.set_pointing_to(Some(&point(x, y)));
            p.popup();
        });
        row.add_controller(click);
        let p2 = popover.clone();
        row.connect_destroy(move |_| p2.unparent());
        reorder_dnd(&row, win, "session", name);
        Rc::new(SessionRow {
            row,
            name: name.to_string(),
            tile,
            label,
            agent_tag,
            sub,
            msg_pill,
            msg_count,
            pct_label,
            text,
            meter,
            dot,
            lock,
            cdot,
            cmeter,
            popover,
            compact: Cell::new(false),
            sandboxed: Cell::new(false),
        })
    }

    /// Narrowed list: the tile alone, a dot on its corner when it changed
    /// unseen, its context under it, its title on hover.
    pub fn set_compact(&self, on: bool) {
        self.compact.set(on);
        let marked = self.dot.has_css_class("unseen") || self.dot.has_css_class("waiting");
        self.text.set_visible(!on);
        self.dot.set_visible(!on && marked);
        self.cdot.set_visible(on && marked);
        self.lock.set_visible(!on && self.sandboxed.get());
        if on {
            self.row.set_tooltip_text(Some(&self.label.label()));
        } else {
            self.row.set_tooltip_text(None);
        }
        if let Some(c) = self.row.child() {
            c.set_halign(if on { gtk::Align::Center } else { gtk::Align::Fill });
        }
        set_class(&self.row, "compact", on);
    }

    pub fn update(&self, s: &Value, now: i64, unseen: bool) {
        let agent = pulsar_gui::agent_or(s.get("agent"), "Started by hand");
        self.tile.area.set_tooltip_text(Some(&agent));
        let title = session_title(s);
        if self.label.label() != title {
            self.label.set_label(&title);
        }
        let tag = crate::logic::short_agent(s.get_str("agent"));
        if self.agent_tag.label() != tag {
            self.agent_tag.set_label(&tag);
        }
        self.agent_tag.set_visible(!tag.is_empty());
        self.tile.set_glyph(s.get_str_t("icon").unwrap_or(&self.name));
        let staged = if s.get_str("state") == Some("offline") { 0 } else { s.get("staged").and_then(Value::as_i64).unwrap_or(0) };
        // staged messages get their own badge pill so they never ellipsize off the subtitle
        let raw_status = session_status(s, now, true);
        let status = if staged > 0 {
            let suffix = format!(" · {staged} message{}", if staged != 1 { "s" } else { "" });
            raw_status.strip_suffix(&suffix).unwrap_or(&raw_status).to_string()
        } else {
            raw_status
        };
        if self.sub.label() != status {
            self.sub.set_label(&status);
        }
        if staged > 0 {
            let ms = staged.to_string();
            if self.msg_count.label() != ms {
                self.msg_count.set_label(&ms);
            }
            self.msg_pill.set_tooltip_text(Some(&format!("{staged} message{} waiting in Inbox", if staged != 1 { "s" } else { "" })));
            self.msg_pill.set_visible(true);
        } else {
            self.msg_pill.set_visible(false);
        }
        // classes change only when the state does: a class taken off and
        // put back on every poll restyles the row every poll
        let compact = self.compact.get();
        let mk = model::row_marks(s, unseen, compact);
        set_class(&self.row, "your-turn", mk.your_turn);
        set_class(&self.row, "working", mk.working);
        set_class(&self.tile.area, "needs", mk.needs);
        set_class(&self.sub, "needs", mk.needs);
        set_class(&self.tile.area, "working", mk.working);
        set_class(&self.sub, "working", mk.working);
        set_class(&self.sub, "stopped", mk.stopped || mk.offline);
        set_class(&self.row, "offline", mk.offline);
        for d in [&self.dot, &self.cdot] {
            set_class(d, "unseen", mk.unseen);
            set_class(d, "waiting", mk.waiting);
        }
        self.dot.set_visible(mk.dot);
        self.cdot.set_visible(mk.cdot);
        self.sandboxed.set(s.get_str("sandbox") == Some("on"));
        self.lock.set_visible(self.sandboxed.get() && !compact);
        if compact {
            self.row.set_tooltip_text(Some(&format!("{title}\n{}", session_status(s, now, false))));
        }
        let m = s.get("meter").filter(|m| m.is_object());
        let pct = m.and_then(|m| m.get("percent")).and_then(Value::as_f64);
        set_meter(&self.meter, pct);
        set_meter(&self.cmeter, if compact { pct } else { None });
        if let Some(p) = pct {
            let txt = format!("{}%", p.round_ties_even() as i64);
            if self.pct_label.label() != txt {
                self.pct_label.set_label(&txt);
            }
            self.pct_label.set_visible(true);
            set_class(&self.pct_label, "high", (75.0..90.0).contains(&p));
            set_class(&self.pct_label, "full", p >= 90.0);
        } else {
            self.pct_label.set_visible(false);
        }
        let tip = m.map(crate::logic::context_text);
        self.meter.set_tooltip_text(tip.as_deref());
        self.pct_label.set_tooltip_text(tip.as_deref());
        // stopped: the icon and title step back; the status line stays
        // readable (a row's opacity stacked on dim-label fell to about 2:1)
        set_class(&self.row, "stopped", mk.stopped);
    }
}

/// What a sidebar row is
#[derive(Clone)]
pub enum ListRow {
    Project(Rc<ProjectRow>),
    Session(Rc<SessionRow>),
    Gap(gtk::ListBoxRow),
}

impl ListRow {
    pub fn widget(&self) -> &gtk::ListBoxRow {
        match self {
            ListRow::Project(p) => &p.row,
            ListRow::Session(s) => &s.row,
            ListRow::Gap(g) => g,
        }
    }
}

