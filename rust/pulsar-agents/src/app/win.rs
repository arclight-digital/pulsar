//! The window: the sidebar of sessions by project, the session's terminal
//! (the agent's own, attached through tmux), the shell panel under it, the
//! status bar, and the rail beside it.

use pulsar_gui::json::{D, J};
use super::dialogs;
use super::disk::DiskButton;
use super::inbox::Inbox;
use super::launcher::Launcher;
use super::rail::Rail;
use super::status::StatusBar;
use super::term::{self, TermFind};
use super::widgets::{drop_gap, kids, session_menu, set_class, HeaderTitle, ListRow, ProjectRow, SessionRow};
use adw::prelude::*;
use glib::translate::IntoGlib;
use gtk::{gdk, gio, glib};
use gtk4 as gtk;
use libadwaita as adw;
use crate::logic::{self, keys, stage_css, terminal_palette, PaneFocus, ShellKey, TermKey};
use crate::model::{self, Eff, Poll, Wheel, WheelEff};
use pulsar_gui::json::{Dict, Value};
use pulsar_gui::{
    agent_or, comment_line, forget_left, human_bytes, merge_machine_sessions, newly_unseen, project_groups, project_label,
    pulsar, text, resume_note, run, session_meter, session_project, session_status, session_title, stopped_text, stopped_title, when,
    RowDesc,
};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::rc::{Rc, Weak};
use vte4::prelude::*;

pub type W = Weak<Agents>;

/// A terminal of the app's: a session's (the agent's view) or a shell tab's
pub struct Term {
    pub t: vte4::Terminal,
    pub container: gtk::Widget,
    pub find: Rc<TermFind>,
    pub progress: gtk::ProgressBar,
    pub jump_btn: gtk::Button,
    pub is_shell: bool,
    pub name: String,
    pub dead: Cell<bool>,
    pub started: i64,
    pub made: f64,
    pub sized: Cell<bool>,
    pub sizing: Cell<bool>,
    pub resuming: Cell<bool>,
    pub hide_pending: Cell<bool>,
    pub view_tag: RefCell<Option<String>>,
    pub view_sent: RefCell<String>,
    pub wheel: RefCell<Wheel>,
    /// another machine's view that takes the wheel keys (logic::remote_wheel)
    pub wheel_keys: Cell<bool>,
    pub pointer: Cell<(f64, f64)>,
    pub menu_actions: gio::SimpleActionGroup,
    // a shell's
    pub cwd: RefCell<String>,
    pub custom_title: RefCell<Option<String>>,
    pub last_exit: Cell<Option<i64>>,
    pub unread_error: Cell<bool>,
    pub integrated: Cell<bool>,
    pub running: Cell<bool>,
    pub child_pid: Cell<i32>,
    pub page: RefCell<Option<adw::TabPage>>,
}

pub fn monotonic() -> f64 {
    glib::monotonic_time() as f64 / 1e6
}

/// The right-click menu of a terminal: dynamic Open Link / Copy Link when
/// clicking a hyperlink or URL, Copy (with a selection), Paste, and (in a
/// shell) Select All and Clear. An agent's terminal shows only the screen of
/// tmux's view, so selecting all of it would look like the whole conversation
/// and isn't.
pub fn term_menu(t: &vte4::Terminal, select_all: bool) -> gio::SimpleActionGroup {
    term::build_menu(t, select_all, None)
}

pub struct Agents {
    pub window: adw::ApplicationWindow,
    pub app: adw::Application,
    pub me: W,
    pub state: RefCell<Dict>,
    pub unseen: RefCell<BTreeSet<String>>,
    /// name -> session JSON, archived ones too
    pub sessions: RefCell<Dict>,
    pub rows: RefCell<HashMap<String, Rc<SessionRow>>>,
    pub project_rows: RefCell<Vec<Rc<ProjectRow>>>,
    pub terms: RefCell<HashMap<String, Rc<Term>>>,
    /// projects folded shut
    pub collapsed: RefCell<HashSet<String>>,
    pub poll: RefCell<Poll>,
    /// a session just started, not listed yet
    pub pending: RefCell<Option<String>>,
    /// --new: the launcher, not the last session
    pub asked_home: Cell<bool>,
    pub local: RefCell<Vec<Value>>,
    pub current: RefCell<Option<String>>,
    /// a session asked for before it was listed
    pub want: RefCell<Option<String>>,
    pub listed_once: Cell<bool>,
    pub shape: RefCell<Option<Vec<(String, bool, Vec<String>)>>>,
    pub poll_id: RefCell<Option<glib::SourceId>>,
    pub after_next: RefCell<Vec<Box<dyn FnOnce()>>>,
    pub after_list: RefCell<Vec<Box<dyn FnOnce()>>>,
    pub gap: RefCell<Option<gtk::ListBoxRow>>,
    pub drag: RefCell<Option<(&'static str, String)>>,
    pub hidden: RefCell<Vec<gtk::ListBoxRow>>,
    pub new_button: gtk::Button,
    pub fold: gtk::Button,
    pub filter_toggle: gtk::ToggleButton,
    pub filter_entry: gtk::SearchEntry,
    pub filter_waiting: gtk::ToggleButton,
    pub filter_bar: gtk::Box,
    pub filter_query: RefCell<String>,
    pub side_head: adw::HeaderBar,
    pub primary_menu: gtk::MenuButton,
    pub list: gtk::ListBox,
    pub list_scroll: gtk::ScrolledWindow,
    pending_scroll: Cell<Option<f64>>,
    scroll_restore_gen: Cell<u64>,
    pub empty: gtk::Label,
    pub side_stack: gtk::Stack,
    pub archived_button: gtk::Button,
    pub compact_new: gtk::Button,
    pub list_error: adw::Banner,
    pub attn_label: gtk::Label,
    pub attn_wait: gtk::Button,
    pub attn: gtk::Box,
    pub inbox_icon: gtk::Image,
    pub inbox_label: gtk::Label,
    pub inbox_count: gtk::Label,
    pub inbox_compact_count: gtk::Label,
    pub inbox_button: gtk::Button,
    pub inbox_over: gtk::Overlay,
    pub disk: Rc<DiskButton>,
    pub foot: gtk::Box,
    pub foot_group: gtk::SizeGroup,
    pub title: HeaderTitle,
    pub head_line: gtk::Box,
    pub rail_toggle: gtk::ToggleButton,
    pub shell_toggle: gtk::ToggleButton,
    pub menu_button: gtk::MenuButton,
    pub shell_dot: gtk::Box,
    pub banner: adw::Banner,
    pub term_stack: gtk::Stack,
    pub stopped: adw::StatusPage,
    pub offline_page: adw::StatusPage,
    pub inbox: Rc<Inbox>,
    pub pasting: RefCell<HashSet<String>>,
    pub launcher: Rc<Launcher>,
    /// a tab view of shells per session
    pub shells: RefCell<HashMap<String, adw::TabView>>,
    pub shell_terms: RefCell<Vec<Rc<Term>>>,
    pub shell_stack: gtk::Stack,
    pub shell_tabs: adw::TabBar,
    pub shell_expand: gtk::ToggleButton,
    pub shell_box: gtk::Box,
    pub paned: gtk::Paned,
    pub status: Rc<StatusBar>,
    pub rail: Rc<Rail>,
    pub overlay: adw::OverlaySplitView,
    pub split: adw::NavigationSplitView,
    pub compact: Cell<bool>,
    pub toasts: adw::ToastOverlay,
    pub key_toasts: RefCell<HashMap<String, adw::Toast>>,
    pub zoom_toast: RefCell<Option<adw::Toast>>,
    pub palette_file: Option<PathBuf>,
    pub stage_provider: gtk::CssProvider,
    pub inbox_k: Cell<Option<i64>>,
    pub view_count: Cell<u64>,
    pub shell_syncing: Cell<bool>,
    pub shell_placed: Cell<bool>,
    pub shell_placing: Cell<bool>,
    pub shell_paned_h: Cell<i32>,
    pub shell_expanded: Cell<bool>,
    pub shell_height_save: RefCell<Option<glib::SourceId>>,
    pub tab_menu_model: gio::Menu,
    pub tab_menu_actions: gio::SimpleActionGroup,
    pub tab_menu_page: RefCell<Option<(adw::TabView, adw::TabPage)>>,
    pub lock_bus: RefCell<Option<gio::DBusConnection>>,
    pub fade_in: adw::TimedAnimation,
    pub font_scale: Cell<f64>,
    pub iface_settings: Option<gio::Settings>,
}

macro_rules! weak {
    ($w:expr, $a:ident => $body:expr) => {{
        let w = $w.clone();
        move || {
            if let Some($a) = w.upgrade() {
                $body;
            }
        }
    }};
}

impl Agents {
    pub fn new(app: &adw::Application) -> Rc<Agents> {
        let win = Rc::new_cyclic(|me: &W| Agents::build(app, me.clone()));
        win.init();
        win
    }

    fn build(app: &adw::Application, me: W) -> Agents {
        let window = adw::ApplicationWindow::builder()
            .application(app)
            .title("Agents")
            .default_width(1200)
            .default_height(780)
            .width_request(360)
            .height_request(294)
            .build();
        window.add_css_class("pulsar-agents");
        let state = logic::load_state();
        let unseen: BTreeSet<String> =
            state.get("unseen").and_then(Value::as_array).map(|l| l.iter().filter_map(Value::as_str).map(String::from).collect()).unwrap_or_default();

        // sidebar: sessions by project
        let new_button = gtk::Button::builder().icon_name("list-add-symbolic").tooltip_text("New session (Ctrl+Shift+N)").build();
        let fold = gtk::Button::builder().icon_name("sidebar-show-symbolic").tooltip_text("Narrow the list (Ctrl+Shift+B)").build();
        let side_head = adw::HeaderBar::builder().show_end_title_buttons(false).build();
        // the list's own toggle at its outer edge, as GNOME puts a sidebar's;
        // the right panel's mirrors it at the window's other edge
        side_head.pack_start(&fold);
        side_head.pack_start(&new_button);
        let primary = gio::Menu::new();
        let groups_sec = gio::Menu::new();
        groups_sec.append(Some("Collapse All Groups"), Some("win.collapse-all"));
        groups_sec.append(Some("Expand All Groups"), Some("win.expand-all"));
        primary.append_section(None, &groups_sec);
        let app_sec = gio::Menu::new();
        app_sec.append(Some("Preferences"), Some("win.preferences"));
        app_sec.append(Some("Help"), Some("win.help"));
        primary.append_section(None, &app_sec);
        let primary_menu = gtk::MenuButton::builder().icon_name("open-menu-symbolic").tooltip_text("Main Menu").menu_model(&primary).primary(true).build();
        let filter_toggle = gtk::ToggleButton::builder()
            .icon_name("system-search-symbolic")
            .tooltip_text("Filter Sessions (Ctrl+Shift+F)")
            .build();
        side_head.pack_end(&primary_menu);
        side_head.pack_end(&filter_toggle);
        let filter_entry = gtk::SearchEntry::builder()
            .placeholder_text("Filter sessions…")
            .hexpand(true)
            .width_chars(1)
            .css_classes(["sidebar-search"])
            .build();
        let filter_waiting = gtk::ToggleButton::builder()
            .label("Waiting")
            .tooltip_text("Show only sessions waiting for you")
            .css_classes(["flat", "filter-pill"])
            .valign(gtk::Align::Center)
            .build();
        let filter_bar = gtk::Box::builder()
            .spacing(6)
            .margin_start(8)
            .margin_end(8)
            .margin_top(6)
            .margin_bottom(2)
            .css_classes(["filter-bar"])
            .visible(false)
            .build();
        filter_bar.append(&filter_entry);
        filter_bar.append(&filter_waiting);
        let list = gtk::ListBox::builder().css_classes(["navigation-sidebar", "sessions"]).build();
        let empty = gtk::Label::builder().label("No sessions").valign(gtk::Align::Start).margin_top(24).css_classes(["dim-label"]).build();
        let list_scroll = gtk::ScrolledWindow::builder()
            .child(&list)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .css_classes(["sessions-scroll", "undershoot-top", "undershoot-bottom"])
            .build();
        let side_stack = gtk::Stack::new();
        side_stack.add_named(&empty, Some("empty"));
        side_stack.add_named(&list_scroll, Some("list"));
        let archived_button = gtk::Button::builder()
            .css_classes(["flat", "footer-button"])
            .valign(gtk::Align::Center)
            .visible(false)
            .build();
        let compact_new = gtk::Button::builder()
            .icon_name("list-add-symbolic")
            .tooltip_text("New session (Ctrl+Shift+N)")
            .css_classes(["tile-new"])
            .halign(gtk::Align::Center)
            .margin_top(6)
            .margin_bottom(4)
            .visible(false)
            .build();
        // the CLI couldn't list them: said, with the last list kept as it was
        let list_error = adw::Banner::builder().title("Couldn't list sessions").button_label("Try Again").build();
        // what waits on you across every session, folded groups too
        let attn_dot = gtk::Box::builder().css_classes(["dot", "waiting"]).valign(gtk::Align::Center).build();
        let attn_label = gtk::Label::builder().xalign(0.0).hexpand(true).ellipsize(gtk::pango::EllipsizeMode::End).build();
        let attn_arrow = gtk::Image::builder().icon_name("go-next-symbolic").pixel_size(12).css_classes(["attn-arrow"]).build();
        let attn_inner = gtk::Box::builder().spacing(8).build();
        attn_inner.append(&attn_dot);
        attn_inner.append(&attn_label);
        attn_inner.append(&attn_arrow);
        let attn_wait = gtk::Button::builder()
            .child(&attn_inner)
            .hexpand(true)
            .css_classes(["flat", "attn"])
            .tooltip_text("Next session waiting for you (Ctrl+Shift+J)")
            .build();
        let attn = gtk::Box::builder().spacing(4).margin_start(8).margin_end(8).margin_top(6).margin_bottom(2).visible(false).build();
        attn.append(&attn_wait);
        // every session's messages, in one place (Ctrl+Shift+I)
        let inbox_icon = gtk::Image::from_icon_name("mail-unread-symbolic");
        let inbox_label = gtk::Label::builder().label("Inbox").xalign(0.0).hexpand(true).build();
        let inbox_count = gtk::Label::builder().css_classes(["inbox-badge", "numeric"]).valign(gtk::Align::Center).build();
        let inbox_compact_count = gtk::Label::builder()
            .css_classes(["inbox-compact-badge", "numeric"])
            .halign(gtk::Align::End)
            .valign(gtk::Align::Start)
            .can_target(false)
            .visible(false)
            .build();
        let ibox = gtk::Box::builder().spacing(8).build();
        for w in [inbox_icon.upcast_ref::<gtk::Widget>(), inbox_label.upcast_ref(), inbox_count.upcast_ref()] {
            ibox.append(w);
        }
        let inbox_button = gtk::Button::builder()
            .child(&ibox)
            .css_classes(["flat", "inbox-row"])
            .tooltip_text("Inbox (Ctrl+Shift+I)")
            .build();
        let inbox_over = gtk::Overlay::builder()
            .child(&inbox_button)
            .margin_start(8)
            .margin_end(8)
            .margin_top(6)
            .build();
        inbox_over.add_overlay(&inbox_compact_count);
        let side_body = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
        // a banner that isn't shown still asks for its full width (184 px with
        // "Try Again" on libadwaita 1.9), which held the narrowed list open:
        // it is in the layout only while it is shown
        list_error.bind_property("revealed", &list_error, "visible").sync_create().build();
        side_body.append(&list_error);
        side_body.append(&filter_bar);
        side_body.append(&inbox_over);
        side_body.append(&attn);
        side_body.append(&compact_new);
        side_body.append(&side_stack);
        side_stack.set_vexpand(true);
        let disk = DiskButton::new(me.clone());
        let foot = gtk::Box::builder().spacing(0).css_classes(["side-foot"]).build();
        foot.append(&disk.widget);
        foot.append(&gtk::Box::builder().hexpand(true).build());
        foot.append(&archived_button);
        let side = adw::ToolbarView::builder().content(&side_body).build();
        side.add_top_bar(&side_head);
        side.add_bottom_bar(&foot);

        // content: the session's terminal, the status bar under it, the rail beside it
        let title = HeaderTitle::new();
        let head = adw::HeaderBar::builder().title_widget(&title.widget).build();
        let head_line = gtk::Box::builder().css_classes(["head-line"]).build();
        let rail_toggle =
            gtk::ToggleButton::builder().icon_name("sidebar-show-right-symbolic").tooltip_text("Changes and History (Ctrl+Shift+D)").build();
        let shell_toggle =
            gtk::ToggleButton::builder().icon_name("utilities-terminal-symbolic").tooltip_text("Shell in the session's folder (Ctrl+`)").build();
        let menu_button = gtk::MenuButton::builder().icon_name("view-more-symbolic").tooltip_text("Session menu").menu_model(&session_menu(None)).build();
        // the session's menu set apart from the two panel toggles
        head.pack_end(&menu_button);
        head.pack_end(&gtk::Separator::builder().css_classes(["spacer"]).build());
        head.pack_end(&rail_toggle);
        // a dot on it: a hidden shell finished a command or rang its bell
        let shell_dot =
            gtk::Box::builder().css_classes(["shell-dot"]).halign(gtk::Align::End).valign(gtk::Align::Start).can_target(false).visible(false).build();
        let shell_over = gtk::Overlay::builder().child(&shell_toggle).build();
        shell_over.add_overlay(&shell_dot);
        head.pack_end(&shell_over);
        let banner = adw::Banner::builder().use_markup(false).build();
        // sized by the page showing: the home's minimum must not widen a session
        let term_stack = gtk::Stack::builder()
            .vexpand(true)
            .transition_type(gtk::StackTransitionType::Crossfade)
            .transition_duration(150)
            .hhomogeneous(false)
            .vhomogeneous(false)
            .build();
        // a stopped session: when it stopped, what Continue picks up, and
        // what waits for you there, not a lone button
        let again = gtk::Button::builder().label("Continue").css_classes(["pill", "suggested-action"]).build();
        let shelve = gtk::Button::builder()
            .label("Archive")
            .css_classes(["pill"])
            .tooltip_text("Moves this session to Archived (Ctrl+Shift+Delete). Files, worktree, and snapshots stay until Archived deletes it.")
            .build();
        let acts = gtk::Box::builder().spacing(12).halign(gtk::Align::Center).build();
        acts.append(&again);
        acts.append(&shelve);
        let stopped = adw::StatusPage::builder().child(&acts).css_classes(["compact"]).build();
        term_stack.add_named(&stopped, Some("stopped"));
        let retry = gtk::Button::builder().label("Try Again").halign(gtk::Align::Center).css_classes(["pill"]).build();
        let offline_page = adw::StatusPage::builder().icon_name("network-server-symbolic").child(&retry).build();
        term_stack.add_named(&offline_page, Some("offline"));
        let inbox = Inbox::new(me.clone());
        term_stack.add_named(&inbox.widget, Some("inbox"));
        let launcher = Launcher::new(me.clone());
        term_stack.add_named(&launcher.widget, Some("none"));
        term_stack.set_visible_child_name("none");
        // A shell of your own under the agent, in the session's folder (one
        // per session, kept while the app runs), as an editor's terminal
        // panel (a tab view of shells per session: tabs, as an editor's has)
        let shell_stack = gtk::Stack::builder().vexpand(true).hhomogeneous(false).vhomogeneous(false).build();
        let find_shell = gtk::Button::builder().icon_name("edit-find-symbolic").tooltip_text("Find in shell (Ctrl+Alt+F)").css_classes(["flat"]).build();
        let new_tab = gtk::Button::builder().icon_name("list-add-symbolic").tooltip_text("New shell tab (Ctrl+Shift+T)").css_classes(["flat"]).build();
        let shell_expand = gtk::ToggleButton::builder().icon_name("go-up-symbolic").tooltip_text("Expand shell panel").css_classes(["flat"]).build();
        let hide_shell = gtk::Button::builder().icon_name("window-close-symbolic").tooltip_text("Hide shell panel (Ctrl+`)").css_classes(["flat"]).build();
        let shell_actions = gtk::Box::builder().spacing(2).build();
        shell_actions.append(&find_shell);
        shell_actions.append(&new_tab);
        shell_actions.append(&shell_expand);
        shell_actions.append(&hide_shell);
        let shell_tabs = adw::TabBar::builder()
            .autohide(false)
            .expand_tabs(false)
            .end_action_widget(&shell_actions)
            .css_classes(["shell-tabs"])
            .build();
        let tab_menu_model = gio::Menu::new();
        let tab_sec_edit = gio::Menu::new();
        tab_sec_edit.append(Some("Rename Tab…"), Some("shelltab.rename"));
        tab_sec_edit.append(Some("Duplicate Tab"), Some("shelltab.duplicate"));
        tab_sec_edit.append(Some("Open Folder"), Some("shelltab.open-folder"));
        tab_menu_model.append_section(None, &tab_sec_edit);
        let tab_sec_order = gio::Menu::new();
        tab_sec_order.append(Some("Move Left"), Some("shelltab.move-left"));
        tab_sec_order.append(Some("Move Right"), Some("shelltab.move-right"));
        tab_menu_model.append_section(None, &tab_sec_order);
        let tab_sec_close = gio::Menu::new();
        tab_sec_close.append(Some("Close Other Tabs"), Some("shelltab.close-others"));
        tab_sec_close.append(Some("Close Tab"), Some("shelltab.close"));
        tab_menu_model.append_section(None, &tab_sec_close);
        let tab_menu_actions = gio::SimpleActionGroup::new();
        window.insert_action_group("shelltab", Some(&tab_menu_actions));
        let shell_box = gtk::Box::builder().orientation(gtk::Orientation::Vertical).css_classes(["shell-panel"]).visible(false).build();
        shell_box.append(&shell_tabs);
        shell_box.append(&shell_stack);
        let paned = gtk::Paned::builder()
            .orientation(gtk::Orientation::Vertical)
            .start_child(&term_stack)
            .end_child(&shell_box)
            .resize_start_child(true)
            .shrink_start_child(false)
            .resize_end_child(false)
            .shrink_end_child(false)
            .vexpand(true)
            .css_classes(["shell-split"])
            .build();
        let center = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
        center.append(&paned);
        let status = StatusBar::new(me.clone());
        center.append(&status.outer);
        let rail = Rail::new(me.clone());
        // Keep the sidebar footer, status bar, and Changes rail footer on one
        // continuous bottom seam across font sizes, scaling, and themes.
        let foot_group = gtk::SizeGroup::new(gtk::SizeGroupMode::Vertical);
        foot_group.add_widget(&foot);
        foot_group.add_widget(&status.outer);
        foot_group.add_widget(&rail.foot);
        // pin_sidebar keeps libadwaita from auto-opening the Changes rail when
        // widening past the 1000sp breakpoint; shrinking below it still tucks
        // an open rail away via connect_collapsed_notify below.
        let overlay = adw::OverlaySplitView::builder()
            .content(&center)
            .sidebar(&rail.widget)
            .sidebar_position(gtk::PackType::End)
            .show_sidebar(false)
            .pin_sidebar(true)
            .min_sidebar_width(340.0)
            .max_sidebar_width(560.0)
            .sidebar_width_fraction(0.4)
            .build();
        rail_toggle.bind_property("active", &overlay, "show-sidebar").bidirectional().sync_create().build();
        let body = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
        body.append(&banner);
        body.append(&overlay);
        overlay.set_vexpand(true);
        let content = adw::ToolbarView::builder().content(&body).css_classes(["stage"]).build();
        content.add_top_bar(&head);
        content.add_top_bar(&head_line);

        let split = adw::NavigationSplitView::builder()
            .sidebar(&adw::NavigationPage::builder().child(&side).title("Agents").build())
            .content(&adw::NavigationPage::builder().child(&content).title("Session").build())
            .min_sidebar_width(268.0)
            .max_sidebar_width(360.0)
            .build();
        let toasts = adw::ToastOverlay::new();
        toasts.set_child(Some(&split));
        window.set_content(Some(&toasts));
        // it arrives rather than appears, as Pulsar Commands does
        split.set_opacity(0.0);
        let fade_in = adw::TimedAnimation::new(&split, 0.0, 1.0, 180, adw::PropertyAnimationTarget::new(&split, "opacity"));
        // libadwaita uses the last breakpoint added that matches: the
        // narrower one goes last, and carries the wider one's setter too
        let mid = adw::Breakpoint::new(adw::BreakpointCondition::parse("max-width: 1000sp").unwrap());
        mid.add_setter(&overlay, "collapsed", Some(&true.to_value()));
        window.add_breakpoint(mid);
        let narrow = adw::Breakpoint::new(adw::BreakpointCondition::parse("max-width: 640sp").unwrap());
        narrow.add_setter(&split, "collapsed", Some(&true.to_value()));
        narrow.add_setter(&overlay, "collapsed", Some(&true.to_value()));
        window.add_breakpoint(narrow);

        let palette_file = logic::ptyxis_palette_file();
        let stage_provider = gtk::CssProvider::new();
        gtk::style_context_add_provider_for_display(&gdk::Display::default().unwrap(), &stage_provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1);

        // the handlers of the widgets made here
        new_button.connect_clicked({
            let me = me.clone();
            move |_| {
                if let Some(a) = me.upgrade() {
                    a.new_session()
                }
            }
        });
        fold.connect_clicked({
            let me = me.clone();
            move |_| {
                if let Some(a) = me.upgrade() {
                    a.set_compact(!a.compact.get())
                }
            }
        });
        filter_toggle.connect_toggled({
            let me = me.clone();
            move |b| {
                if let Some(a) = me.upgrade() {
                    a.filter_toggled(b.is_active());
                }
            }
        });
        filter_entry.connect_changed({
            let me = me.clone();
            move |e| {
                if let Some(a) = me.upgrade() {
                    *a.filter_query.borrow_mut() = e.text().to_string();
                    a.rebuild();
                }
            }
        });
        filter_entry.connect_stop_search({
            let me = me.clone();
            move |_| {
                if let Some(a) = me.upgrade() {
                    a.filter_toggle.set_active(false);
                }
            }
        });
        filter_entry.connect_activate({
            let me = me.clone();
            move |_| {
                if let Some(a) = me.upgrade() {
                    a.open_first_filtered();
                }
            }
        });
        filter_waiting.connect_toggled({
            let me = me.clone();
            move |_| {
                if let Some(a) = me.upgrade() {
                    a.rebuild();
                }
            }
        });
        list.connect_row_activated({
            let me = me.clone();
            move |_, row| {
                if let Some(a) = me.upgrade() {
                    a.activated(row)
                }
            }
        });
        let lkeys = gtk::EventControllerKey::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
        lkeys.connect_key_pressed({
            let me = me.clone();
            move |_, k, _, st| match me.upgrade() {
                Some(a) if a.list_key(k.into_glib(), st.bits()) => glib::Propagation::Stop,
                _ => glib::Propagation::Proceed,
            }
        });
        list.add_controller(lkeys);
        // a row dragged in the list: it leaves the list, a placeholder of its
        // size takes its place, and the placeholder moves as it's dragged
        let dst = gtk::DropTarget::new(glib::Type::STRING, gdk::DragAction::MOVE);
        dst.connect_motion({
            let me = me.clone();
            move |_, _x, y| me.upgrade().map(|a| a.drag_motion(y)).unwrap_or(gdk::DragAction::empty())
        });
        dst.connect_drop({
            let me = me.clone();
            move |_, _, _, _| me.upgrade().is_some_and(|a| a.drag_drop())
        });
        list.add_controller(dst);
        archived_button.connect_clicked({
            let me = me.clone();
            move |_| {
                if let Some(a) = me.upgrade() {
                    dialogs::archived(&a).present(Some(&a.window))
                }
            }
        });
        compact_new.connect_clicked({
            let me = me.clone();
            move |_| {
                if let Some(a) = me.upgrade() {
                    a.new_session()
                }
            }
        });
        list_error.connect_button_clicked({
            let me = me.clone();
            move |_| {
                if let Some(a) = me.upgrade() {
                    a.refresh()
                }
            }
        });
        attn_wait.connect_clicked({
            let me = me.clone();
            move |_| {
                if let Some(a) = me.upgrade() {
                    a.next_needing("waiting");
                }
            }
        });
        inbox_button.connect_clicked({
            let me = me.clone();
            move |_| {
                if let Some(a) = me.upgrade() {
                    a.show_inbox(None, None)
                }
            }
        });
        shell_toggle.connect_toggled({
            let me = me.clone();
            move |b| {
                if let Some(a) = me.upgrade() {
                    a.show_shell(b.is_active())
                }
            }
        });
        banner.connect_button_clicked({
            let me = me.clone();
            move |_| {
                if let Some(a) = me.upgrade() {
                    a.banner_clicked()
                }
            }
        });
        again.connect_clicked({
            let me = me.clone();
            move |_| {
                if let Some(a) = me.upgrade() {
                    a.resume()
                }
            }
        });
        shelve.connect_clicked({
            let me = me.clone();
            move |_| {
                if let Some(a) = me.upgrade() {
                    let c = a.current.borrow().clone();
                    if let Some(c) = c {
                        a.archive(&c)
                    }
                }
            }
        });
        retry.connect_clicked({
            let me = me.clone();
            move |_| {
                if let Some(a) = me.upgrade() {
                    a.retry_machines(None)
                }
            }
        });
        term_stack.connect_visible_child_notify({
            let me = me.clone();
            move |_| {
                if let Some(a) = me.upgrade() {
                    a.sizes()
                }
            }
        });
        term_stack.connect_visible_child_name_notify({
            let me = me.clone();
            move |st| {
                if let Some(a) = me.upgrade() {
                    set_class(&a.inbox_button, "selected", st.visible_child_name().as_deref() == Some("inbox"))
                }
            }
        });
        find_shell.connect_clicked({
            let me = me.clone();
            move |_| {
                if let Some(a) = me.upgrade() {
                    a.open_shell_find()
                }
            }
        });
        new_tab.connect_clicked({
            let me = me.clone();
            move |_| {
                if let Some(a) = me.upgrade() {
                    a.new_shell()
                }
            }
        });
        shell_expand.connect_toggled({
            let me = me.clone();
            move |b| {
                if let Some(a) = me.upgrade() {
                    a.set_shell_expanded(b.is_active())
                }
            }
        });
        hide_shell.connect_clicked({
            let me = me.clone();
            move |_| {
                if let Some(a) = me.upgrade() {
                    a.shell_toggle.set_active(false)
                }
            }
        });
        paned.connect_position_notify({
            let me = me.clone();
            move |_| {
                if let Some(a) = me.upgrade() {
                    a.shell_moved()
                }
            }
        });
        overlay.connect_collapsed_notify(|o| {
            if o.is_collapsed() {
                o.set_show_sidebar(false);
            }
        });
        overlay.connect_show_sidebar_notify({
            let me = me.clone();
            move |o| {
                if let Some(a) = me.upgrade() {
                    a.rail.shown(o.shows_sidebar());
                    a.status.rail_shown(o.shows_sidebar());
                }
            }
        });
        window.connect_map({
            let f = fade_in.clone();
            move |_| f.play()
        });

        let font_scale = logic::clamp_font_scale(
            state.get("font_scale").and_then(Value::as_f64).unwrap_or(1.0),
        );
        let iface_settings = term::system_monospace_settings();

        Agents {
            window,
            app: app.clone(),
            me,
            state: RefCell::new(state),
            unseen: RefCell::new(unseen),
            sessions: RefCell::new(Dict::new()),
            rows: RefCell::new(HashMap::new()),
            project_rows: RefCell::new(vec![]),
            terms: RefCell::new(HashMap::new()),
            collapsed: RefCell::new(HashSet::new()),
            poll: RefCell::new(Poll::default()),
            pending: RefCell::new(None),
            asked_home: Cell::new(false),
            local: RefCell::new(vec![]),
            current: RefCell::new(None),
            want: RefCell::new(None),
            listed_once: Cell::new(false),
            shape: RefCell::new(None),
            poll_id: RefCell::new(None),
            after_next: RefCell::new(vec![]),
            after_list: RefCell::new(vec![]),
            gap: RefCell::new(None),
            drag: RefCell::new(None),
            hidden: RefCell::new(vec![]),
            new_button,
            fold,
            filter_toggle,
            filter_entry,
            filter_waiting,
            filter_bar,
            filter_query: RefCell::new(String::new()),
            side_head,
            primary_menu,
            list,
            list_scroll,
            pending_scroll: Cell::new(None),
            scroll_restore_gen: Cell::new(0),
            empty,
            side_stack,
            archived_button,
            compact_new,
            list_error,
            attn_label,
            attn_wait,
            attn,
            inbox_icon,
            inbox_label,
            inbox_count,
            inbox_compact_count,
            inbox_button,
            inbox_over,
            disk,
            foot,
            foot_group,
            title,
            head_line,
            rail_toggle,
            shell_toggle,
            menu_button,
            shell_dot,
            banner,
            term_stack,
            stopped,
            offline_page,
            inbox,
            pasting: RefCell::new(HashSet::new()),
            launcher,
            shells: RefCell::new(HashMap::new()),
            shell_terms: RefCell::new(vec![]),
            shell_stack,
            shell_tabs,
            shell_expand,
            shell_box,
            paned,
            status,
            rail,
            overlay,
            split,
            compact: Cell::new(false),
            toasts,
            key_toasts: RefCell::new(HashMap::new()),
            zoom_toast: RefCell::new(None),
            palette_file,
            stage_provider,
            inbox_k: Cell::new(None),
            view_count: Cell::new(0),
            shell_syncing: Cell::new(false),
            shell_placed: Cell::new(false),
            shell_placing: Cell::new(false),
            shell_paned_h: Cell::new(0),
            shell_expanded: Cell::new(false),
            shell_height_save: RefCell::new(None),
            tab_menu_model,
            tab_menu_actions,
            tab_menu_page: RefCell::new(None),
            lock_bus: RefCell::new(None),
            fade_in,
            font_scale: Cell::new(font_scale),
            iface_settings,
        }
    }

    fn init(self: &Rc<Self>) {
        let me = self.me.clone();
        if let Some(ref iface) = self.iface_settings {
            iface.connect_changed(Some("monospace-font-name"), move |_, _| {
                if let Some(a) = me.upgrade() {
                    a.apply_fonts();
                }
            });
        }
        let simple: Vec<(&str, Box<dyn Fn(&Rc<Agents>)>)> = vec![
            ("stop", Box::new(|a| a.stop_session(None))),
            ("rename", Box::new(|a| a.rename(None))),
            ("terminal", Box::new(|a| a.open_in_terminal(None))),
            ("new", Box::new(|a| a.new_session())),
            (
                "archive-current",
                Box::new(|a| {
                    let c = a.current.borrow().clone();
                    if let Some(c) = c {
                        a.archive(&c)
                    }
                }),
            ),
            ("rail", Box::new(|a| a.rail_toggle.set_active(!a.rail_toggle.is_active()))),
            (
                "shell",
                Box::new(|a| {
                    if a.shell_toggle.is_sensitive() {
                        a.shell_toggle.set_active(!a.shell_toggle.is_active())
                    }
                }),
            ),
            ("shell-new", Box::new(|a| a.new_shell())),
            ("next", Box::new(|a| a.cycle(1))),
            ("previous", Box::new(|a| a.cycle(-1))),
            (
                "needs-you",
                Box::new(|a| {
                    if !a.next_needing("waiting") {
                        a.show_inbox(None, None)
                    }
                }),
            ),
            ("inbox", Box::new(|a| a.show_inbox(None, None))),
            ("filter", Box::new(|a| a.toggle_filter())),
            ("collapse-all", Box::new(|a| a.set_all_collapsed(true))),
            ("expand-all", Box::new(|a| a.set_all_collapsed(false))),
            ("fold", Box::new(|a| a.set_compact(!a.compact.get()))),
            ("preferences", Box::new(|a| dialogs::Preferences::new(a).dialog.present(Some(&a.window)))),
            ("help", Box::new(|a| dialogs::help().present(Some(&a.window)))),
        ];
        for (name, cb) in simple {
            let a = gio::SimpleAction::new(name, None);
            let me = self.me.clone();
            a.connect_activate(move |_, _| {
                if let Some(w) = me.upgrade() {
                    cb(&w)
                }
            });
            self.window.add_action(&a);
        }
        let named: Vec<(&str, Box<dyn Fn(&Rc<Agents>, &str)>)> = vec![
            ("archive", Box::new(|a, n| a.archive(n))),
            ("rename-session", Box::new(|a, n| a.rename(Some(n)))),
            ("goto", Box::new(|a, n| a.show_session(n, true))),
            ("terminal-session", Box::new(|a, n| a.open_in_terminal(Some(n)))),
            ("stop-session", Box::new(|a, n| a.stop_session(Some(n)))),
            ("session-up", Box::new(|a, n| a.move_session(n, Some(-1), None, None))),
            ("session-down", Box::new(|a, n| a.move_session(n, Some(1), None, None))),
            ("group-up", Box::new(|a, p| a.move_group(p, Some(-1), None, None))),
            ("group-down", Box::new(|a, p| a.move_group(p, Some(1), None, None))),
        ];
        for (name, cb) in named {
            let a = gio::SimpleAction::new(name, Some(glib::VariantTy::STRING));
            let me = self.me.clone();
            a.connect_activate(move |_, p| {
                if let (Some(w), Some(s)) = (me.upgrade(), p.and_then(|p| p.str().map(String::from))) {
                    cb(&w, &s)
                }
            });
            self.window.add_action(&a);
        }
        let tab_actions: Vec<(&str, Box<dyn Fn(&Rc<Agents>)>)> = vec![
            ("rename", Box::new(|a| a.tab_menu_rename())),
            ("duplicate", Box::new(|a| a.tab_menu_duplicate())),
            ("open-folder", Box::new(|a| a.tab_menu_open_folder())),
            ("move-left", Box::new(|a| a.tab_menu_move(-1))),
            ("move-right", Box::new(|a| a.tab_menu_move(1))),
            ("close-others", Box::new(|a| a.tab_menu_close_others())),
            ("close", Box::new(|a| a.tab_menu_close())),
        ];
        for (name, cb) in tab_actions {
            let a = gio::SimpleAction::new(name, None);
            let me = self.me.clone();
            a.connect_activate(move |_, _| {
                if let Some(w) = me.upgrade() {
                    cb(&w)
                }
            });
            self.tab_menu_actions.add_action(&a);
        }
        for (action, keys) in [
            ("win.help", vec!["F1"]),
            ("win.preferences", vec!["<Ctrl>comma"]),
            ("win.new", vec!["<Ctrl><Shift>n"]),
            ("win.archive-current", vec!["<Ctrl><Shift>Delete"]),
            ("win.rail", vec!["<Ctrl><Shift>d"]),
            ("win.fold", vec!["<Ctrl><Shift>b"]),
            ("win.shell", vec!["<Ctrl>grave"]),
            ("win.shell-new", vec!["<Ctrl><Shift>asciitilde"]),
            ("win.next", vec!["<Ctrl>Page_Down"]),
            ("win.previous", vec!["<Ctrl>Page_Up"]),
            ("win.needs-you", vec!["<Ctrl><Shift>j"]),
            ("win.inbox", vec!["<Ctrl><Shift>i"]),
            ("win.filter", vec!["<Ctrl><Shift>f"]),
        ] {
            self.app.set_accels_for_action(action, &keys);
        }
        for i in 1..10 {
            let a = gio::SimpleAction::new(&format!("nth-{i}"), None);
            let me = self.me.clone();
            a.connect_activate(move |_, _| {
                if let Some(w) = me.upgrade() {
                    w.nth(i)
                }
            });
            self.window.add_action(&a);
            self.app.set_accels_for_action(&format!("win.nth-{i}"), &[&format!("<Alt>{i}")]);
        }
        self.actions_for(None);
        self.stage();
        let me = self.me.clone();
        adw::StyleManager::default().connect_dark_notify(move |_| {
            if let Some(a) = me.upgrade() {
                a.recolor()
            }
        });
        let me = self.me.clone();
        self.window.connect_visible_notify(move |_| {
            if let Some(a) = me.upgrade() {
                a.start_poll()
            }
        });
        let me = self.me.clone();
        self.window.connect_is_active_notify(move |_| {
            if let Some(a) = me.upgrade() {
                a.fronted()
            }
        });
        self.watch_lock();
        if self.state.borrow().get("compact").and_then(Value::as_bool) == Some(true) {
            self.set_compact(true);
        }
        let me = self.me.clone();
        run(&[pulsar(), "machine".into(), "list".into(), "--json".into()], move |ok, out| {
            if let Some(a) = me.upgrade() {
                a.machines_answer(ok, &out)
            }
        });
        // archived sessions older than a week go (never a worktree with uncommitted changes)
        if self.tidy_days() != 0 {
            let me = self.me.clone();
            run(&[pulsar(), "agent".into(), "sessions".into(), "--tidy".into(), "--days".into(), self.tidy_days().to_string()], move |_, _| {
                if let Some(a) = me.upgrade() {
                    a.refresh()
                }
            });
        } else {
            self.refresh();
        }
        self.start_poll();
    }

    pub fn tidy_days(&self) -> i64 {
        logic::tidy_days(&self.state.borrow())
    }

    // ---- the list, narrowed to its tiles for focus ----
    pub fn set_compact(&self, on: bool) {
        self.compact.set(on);
        self.split.set_min_sidebar_width(if on { 70.0 } else { 268.0 });
        self.split.set_max_sidebar_width(if on { 70.0 } else { 360.0 });
        self.split.set_sidebar_width_fraction(if on { 0.0 } else { 0.25 });
        self.side_head.set_show_title(!on);
        self.attention();
        self.new_button.set_visible(!on);
        self.primary_menu.set_visible(!on);
        self.filter_toggle.set_visible(!on);
        self.filter_bar.set_visible(!on && self.filter_toggle.is_active());
        // the + tile says it, in a column too narrow for words
        self.empty.set_visible(!on);
        self.compact_new.set_visible(on);
        self.fold.set_tooltip_text(Some(if on { "Widen the List (Ctrl+Shift+B)" } else { "Narrow the List (Ctrl+Shift+B)" }));
        self.archived_label();
        self.foot.set_orientation(if on { gtk::Orientation::Vertical } else { gtk::Orientation::Horizontal });
        self.foot.set_spacing(if on { 2 } else { 0 });
        let in_group = self.foot_group.widgets().iter().any(|w| w == self.foot.upcast_ref::<gtk::Widget>());
        if on && in_group {
            self.foot_group.remove_widget(&self.foot);
        } else if !on && !in_group {
            self.foot_group.add_widget(&self.foot);
        }
        self.disk.set_compact(on);
        // one tight, centered column of icons
        self.archived_button.set_halign(if on { gtk::Align::Center } else { gtk::Align::Fill });
        if on {
            self.window.add_css_class("compact")
        } else {
            self.window.remove_css_class("compact")
        }
        *self.shape.borrow_mut() = None;
        self.rebuild();
        self.remember(&[("compact", Value::Bool(on))]);
    }

    pub fn is_filtering(&self) -> bool {
        !self.compact.get()
            && self.filter_toggle.is_active()
            && (!self.filter_query.borrow().trim().is_empty() || self.filter_waiting.is_active())
    }

    pub fn set_all_collapsed(&self, collapse: bool) {
        {
            let mut c = self.collapsed.borrow_mut();
            c.clear();
            if collapse {
                for (p, _) in self.groups() {
                    c.insert(p);
                }
            }
        }
        *self.shape.borrow_mut() = None;
        self.rebuild();
    }

    pub fn toggle_filter(&self) {
        if self.compact.get() {
            self.set_compact(false);
            self.filter_toggle.set_active(true);
            return;
        }
        self.filter_toggle.set_active(!self.filter_toggle.is_active());
    }

    fn filter_toggled(&self, active: bool) {
        self.filter_bar.set_visible(active && !self.compact.get());
        if active {
            self.filter_entry.grab_focus();
        } else {
            if !self.filter_entry.text().is_empty() {
                self.filter_entry.set_text("");
            }
            *self.filter_query.borrow_mut() = String::new();
            if self.filter_waiting.is_active() {
                self.filter_waiting.set_active(false);
            }
            self.rebuild();
        }
    }

    fn open_first_filtered(&self) {
        for r in kids(&self.list) {
            if let Some(ListRow::Session(s)) = self.classify(&r) {
                self.show_session(&s.name, true);
                return;
            }
        }
    }

    fn archived_label(&self) {
        let n = self.sessions.borrow().iter().filter(|(_, x)| x.get("archived").is_some_and(Value::is_number)).count();
        if self.compact.get() {
            self.archived_button.set_child(Some(&gtk::Image::from_icon_name("document-open-recent-symbolic")));
            self.archived_button.set_tooltip_text(Some(&model::archived_label(n)));
        } else {
            self.archived_button
                .set_child(Some(&adw::ButtonContent::builder().icon_name("document-open-recent-symbolic").label(model::archived_label(n)).build()));
            self.archived_button.set_tooltip_text(None);
        }
        self.archived_button.set_visible(n != 0);
    }

    // ---- remembered state ----
    pub fn remember(&self, kw: &[(&str, Value)]) {
        {
            let mut st = self.state.borrow_mut();
            for (k, v) in kw {
                st.set(k, v.clone());
            }
            let u: Vec<Value> = self.unseen.borrow().iter().map(|s| Value::from(s.as_str())).collect();
            st.set("unseen", Value::Array(u));
        }
        logic::save_state(&self.state.borrow());
    }

    fn seen(&self, name: Option<&str>) {
        let Some(name) = name else { return };
        if self.unseen.borrow().contains(name) {
            self.unseen.borrow_mut().remove(name);
            let row = self.rows.borrow().get(name).cloned();
            let s = self.sessions.borrow().get(name).cloned();
            if let (Some(r), Some(s)) = (row, s) {
                r.update(&s, Agents::now(), false);
            }
            self.remember(&[]);
        }
    }

    pub fn now() -> i64 {
        glib::real_time() / 1_000_000
    }

    // ---- polling ----
    fn start_poll(&self) {
        if self.poll_id.borrow().is_none() && self.window.is_visible() {
            let me = self.me.clone();
            let id = glib::timeout_add_seconds_local(logic::POLL_S, move || {
                let Some(a) = me.upgrade() else { return glib::ControlFlow::Break };
                if !a.window.is_visible() {
                    a.poll_id.borrow_mut().take();
                    return glib::ControlFlow::Break;
                }
                a.refresh();
                glib::ControlFlow::Continue
            });
            *self.poll_id.borrow_mut() = Some(id);
        }
    }

    pub fn refresh(&self) {
        let front = self.window.is_active();
        let effs = self.poll.borrow_mut().refresh(front);
        self.do_effs(effs);
    }

    fn do_effs(&self, effs: Vec<Eff>) {
        for e in effs {
            match e {
                Eff::ListSessions => {
                    // what waited for a listing that starts now (not one under way)
                    let next = std::mem::take(&mut *self.after_next.borrow_mut());
                    *self.after_list.borrow_mut() = next;
                    let me = self.me.clone();
                    run(&[pulsar(), "agent".into(), "sessions".into(), "--json".into()], move |ok, out| {
                        if let Some(a) = me.upgrade() {
                            a.listed(ok, &out)
                        }
                    });
                }
                Eff::Machines(argv) => {
                    let me = self.me.clone();
                    run(&argv, move |ok, out| {
                        if let Some(a) = me.upgrade() {
                            a.remote_listed(ok, &out)
                        }
                    });
                }
                Eff::KeyToast(m) => self.key_toast(&m),
                Eff::Dismiss(m) => {
                    let t = self.key_toasts.borrow().get(&m).cloned();
                    if let Some(t) = t {
                        t.dismiss();
                    }
                }
                Eff::IdleRefresh => {
                    glib::idle_add_local_once(weak!(self.me, a => a.refresh()));
                }
                Eff::Remember(seen) => self.remember(&[("machines_seen", Value::Object(seen))]),
                Eff::Apply => {
                    let local = self.local.borrow().clone();
                    self.apply(&local);
                }
            }
        }
    }

    // ---- connecting to other machines ----
    fn reconnect(&self) {
        let effs = self.poll.borrow_mut().reconnect(self.window.is_active());
        self.do_effs(effs);
    }

    fn fronted(&self) {
        if self.window.is_active() {
            let c = self.current.borrow().clone();
            self.seen(c.as_deref());
            self.reconnect();
        }
    }

    fn set_locked(&self, locked: bool) {
        let effs = self.poll.borrow_mut().set_locked(locked, self.window.is_active());
        self.do_effs(effs);
    }

    /// A window keeps its focus behind the lock screen, where no prompt can be answered.
    fn watch_lock(&self) {
        let (name, path) = ("org.gnome.ScreenSaver", "/org/gnome/ScreenSaver");
        let Ok(bus) = gio::bus_get_sync(gio::BusType::Session, None::<&gio::Cancellable>) else { return };
        // the subscription goes with it
        *self.lock_bus.borrow_mut() = Some(bus.clone());
        let me = self.me.clone();
        #[allow(deprecated)]
        let _ = bus.signal_subscribe(Some(name), Some(name), Some("ActiveChanged"), Some(path), None, gio::DBusSignalFlags::NONE, move |_, _, _, _, _, params| {
            if let (Some(a), Some((b,))) = (me.upgrade(), params.get::<(bool,)>()) {
                a.set_locked(b)
            }
        });
        let me = self.me.clone();
        bus.call(
            Some(name),
            path,
            name,
            "GetActive",
            None,
            Some(glib::VariantTy::new("(b)").unwrap()),
            gio::DBusCallFlags::NO_AUTO_START,
            2000,
            None::<&gio::Cancellable>,
            move |res| {
                // no GNOME lock screen here: never locked
                if let (Ok(v), Some(a)) = (res, me.upgrade()) {
                    if let Some((b,)) = v.get::<(bool,)>() {
                        a.set_locked(b)
                    }
                }
            },
        );
    }

    fn key_toast(&self, m: &str) {
        let t = adw::Toast::builder().title(model::key_toast_title(m)).timeout(0).button_label("Try Again").build();
        let (me, mm) = (self.me.clone(), m.to_string());
        t.connect_button_clicked(move |_| {
            if let Some(a) = me.upgrade() {
                a.retry_machines(Some(&mm))
            }
        });
        let (me, mm) = (self.me.clone(), m.to_string());
        t.connect_dismissed(move |_| {
            if let Some(a) = me.upgrade() {
                a.key_toasts.borrow_mut().remove(&mm);
                a.poll.borrow_mut().key_toasts.remove(&mm);
            }
        });
        self.key_toasts.borrow_mut().insert(m.to_string(), t.clone());
        self.toasts.add_toast(t);
    }

    fn remote_listed(&self, ok: bool, out: &str) {
        let front = self.window.is_active();
        let st = self.state.borrow().clone();
        let effs = self.poll.borrow_mut().remote_listed(ok, out, front, &st, Agents::now());
        self.do_effs(effs);
    }

    pub fn machines_answer(&self, ok: bool, out: &str) {
        if self.poll.borrow_mut().machines_listed(ok, out) {
            self.refresh();
        }
    }

    fn notify(&self, s: &Value) {
        let n = gio::Notification::new(&format!("{} on {} needs you", session_title(s), s.get_str("machine").unwrap_or_default()));
        n.set_body(Some(&format!("{} is waiting for you.", agent_or(s.get("agent"), "The agent"))));
        n.set_default_action_and_target_value("app.open-session", Some(&s.get_str("name").unwrap_or_default().to_variant()));
        self.app.send_notification(Some(&format!("session-{}", s.get_str("name").unwrap_or_default())), &n);
    }

    /// pulsar agent <args>, on whichever machine the session named is on
    pub fn agent_argv(&self, args: &[String]) -> Vec<String> {
        pulsar_gui::agent_argv(&self.sessions.borrow(), args)
    }

    fn listed(&self, ok: bool, out: &str) {
        let again = self.poll.borrow_mut().listed();
        let after = std::mem::take(&mut *self.after_list.borrow_mut());
        self.listed_apply(ok, out, again);
        for f in after {
            f();
        }
    }

    pub fn listed_apply(&self, ok: bool, out: &str, again: bool) {
        if again {
            glib::idle_add_local_once(weak!(self.me, a => a.refresh()));
        }
        let found = if ok { pulsar_gui::json::from_str::<Value>(out).ok() } else { None };
        let Some(Value::Array(found)) = found else {
            let t = (out).trim();
            let last = (t).lines().next_back().unwrap_or("no answer");
            let last = if t.is_empty() { "no answer" } else { last };
            self.list_error.set_tooltip_text(Some(text::last_chars(last, 300)));
            self.list_error.set_revealed(true);
            if !self.listed_once.get() {
                self.empty.set_label("Couldn't list sessions");
            }
            return;
        };
        self.list_error.set_revealed(false);
        self.empty.set_label("No sessions");
        *self.local.borrow_mut() = found.clone();
        self.apply(&found);
    }

    fn apply(&self, local: &[Value]) {
        let machines = self.poll.borrow().machines.clone();
        let remote = self.poll.borrow().remote.clone();
        let seen = self.state.borrow().get("machines_seen").cloned();
        let mut found = merge_machine_sessions(local, remote.as_ref(), seen.as_ref(), Some(&machines));
        let before = self.sessions.borrow().clone();
        for s in found.iter_mut() {
            // another machine's agent files aren't here: Claude's usage comes in its JSON
            let meter = if !s.get("archived").is_some_and(Value::is_number) && (s.get_str_t("machine").is_none() || s.get_str("agent") == Some("claude")) {
                session_meter(s)
            } else {
                None
            };
            s.set("meter", meter.unwrap_or(Value::Null));
            // the agent quit and its pane sits at a shell: here that is a
            // stopped session (Continue), not a shell to use; a terminal
            // attached elsewhere still has the shell
            if s.get("exited").is_some_and(|e| !e.is_null()) && s.get_str("state") != Some("ended") {
                s.set("state", Value::from("ended"));
                s.set("lingering", Value::Bool(true));
            }
        }
        let mut d = Dict::new();
        for s in found {
            let name = s.get_str("name").unwrap_or_default().to_string();
            d.set(&name, s);
        }
        *self.sessions.borrow_mut() = d;
        // a session archived or forgotten elsewhere lets go of its terminal
        // and shell here too: a hidden terminal still parses everything its
        // agent draws, and holds a tmux client (on another machine, one of
        // its SSH connection's few sessions). Another machine's session
        // missing from one answer may be back in the next: only an archived one goes.
        let current = self.current.borrow().clone();
        let gone = |n: &str| -> bool {
            let ss = self.sessions.borrow();
            Some(n) != current.as_deref() && ((!ss.contains(n) && !n.contains('@')) || ss.get(n).is_some_and(|s| s.get("archived").is_some_and(Value::is_number)))
        };
        let dead_terms: Vec<String> = self.terms.borrow().keys().filter(|n| gone(n)).cloned().collect();
        for n in dead_terms {
            let t = self.terms.borrow_mut().remove(&n);
            if let Some(t) = t {
                self.term_stack.remove(&t.container);
            }
        }
        let dead_shells: Vec<String> = self.shells.borrow().keys().filter(|n| gone(n)).cloned().collect();
        for n in dead_shells {
            self.shell_close(&n);
        }
        let now = Agents::now();
        if self.listed_once.get() {
            let looking = if self.window.is_active() { current.clone() } else { None };
            let new = newly_unseen(&before, &self.sessions.borrow(), looking.as_deref());
            self.unseen.borrow_mut().extend(new);
            // here, the CLI's bell hook notifies; another machine's can't
            // reach this desktop, so the app does, while it runs
            let ss = self.sessions.borrow().clone();
            for (k, s) in ss.iter() {
                let old_state = before.get(k).and_then(|o| o.get_str("state").map(String::from));
                let was = before.get(k).map(|o| o.get("state").cloned().unwrap_or(Value::Null));
                let notable = match &was {
                    None => false,
                    Some(Value::Null) => false,
                    Some(_) => !matches!(old_state.as_deref(), Some("waiting" | "offline")),
                };
                if s.get_str_t("machine").is_some() && s.get_str("state") == Some("waiting") && Some(k.as_str()) != looking.as_deref() && notable {
                    self.notify(s);
                }
            }
        }
        {
            let names: HashSet<String> = self.sessions.borrow().keys().map(String::from).collect();
            self.unseen.borrow_mut().retain(|n| names.contains(n));
        }
        let saved: BTreeSet<String> =
            self.state.borrow().get("unseen").and_then(Value::as_array).map(|l| l.iter().filter_map(Value::as_str).map(String::from).collect()).unwrap_or_default();
        if *self.unseen.borrow() != saved {
            self.remember(&[]);
        }
        self.rebuild();
        self.archived_label();
        let cur_s = current.as_ref().and_then(|c| self.sessions.borrow().get(c).cloned());
        let visible = self.term_stack.visible_child_name().map(|s| s.to_string());
        if let (Some(c), Some(s)) = (&current, &cur_s) {
            if s.get_str_t("offline").is_some() {
                // its machine isn't answering (or not yet): the page says so, kept current
                self.show_offline(c, s);
            } else if !s.get("archived").is_some_and(Value::is_number) && visible.as_deref() == Some("offline") {
                // its machine answers again: open it as any session
                self.show_session(c, false);
            } else if !s.get("archived").is_some_and(Value::is_number) {
                *self.pending.borrow_mut() = None;
                self.title.set_title(&session_title(s));
                self.title.set_subtitle(&logic::header_subtitle(s, now));
                self.actions_for(Some(s));
                let old = before.get(c).cloned().unwrap_or(Value::Object(Dict::new()));
                if s.get("lingering").and_then(Value::as_bool) == Some(true) && old.get("lingering").and_then(Value::as_bool) != Some(true) {
                    self.show_stopped(s);
                }
                // the agent finished a turn or wants something: its changes are worth a look
                if s.get_str("state") == Some("waiting") && old.get_str("state") != Some("waiting") {
                    self.rail.reload();
                }
                self.rail.session_changed(s, &old);
                self.status.update(Some(s), now);
            } else if current != *self.pending.borrow() {
                self.clear_current();
            }
        } else if current.is_some() && current != *self.pending.borrow() {
            // gone (archived elsewhere, forgotten); one just started isn't
            // listed until the CLI has made its worktree and tmux, so it is waited for
            self.clear_current();
        }
        if self.term_stack.visible_child_name().as_deref() == Some("none") && self.listed_once.get() {
            self.launcher.cards_update();
        }
        let want = self.want.borrow().clone();
        if let Some(w) = want.clone().filter(|w| self.sessions.borrow().contains(w)) {
            *self.want.borrow_mut() = None;
            self.show_session(&w, true);
        } else if want.as_ref().is_some_and(|w| !w.contains('@')) && !self.listed_once.get() {
            // asked for one this machine doesn't have: the launcher, not nothing
            *self.want.borrow_mut() = None;
            self.launcher.show(None);
        } else if !self.listed_once.get() && self.current.borrow().is_none() && want.is_none() && !self.asked_home.get() {
            let last = self.state.borrow().get("last").and_then(Value::as_str).map(String::from);
            let ok = last.as_ref().and_then(|l| self.sessions.borrow().get(l).cloned()).is_some_and(|s| !s.get("archived").is_some_and(Value::is_number));
            if ok {
                self.show_session(&last.unwrap(), false);
            } else {
                self.launcher.show(None);
            }
        }
        self.listed_once.set(true);
    }

    pub fn groups(&self) -> Vec<(String, Vec<Value>)> {
        let ss = self.sessions.borrow();
        let order = self.state.borrow().get("order").cloned();
        project_groups(ss.iter().map(|(_, s)| s), order.as_ref()).into_iter().map(|(p, v)| (p, v.into_iter().cloned().collect())).collect()
    }

    fn groups_ref(groups: &[(String, Vec<Value>)]) -> Vec<(String, Vec<&Value>)> {
        groups.iter().map(|(p, v)| (p.clone(), v.iter().collect())).collect()
    }

    /// The sidebar: a heading per project, its sessions under it. Rows are
    /// kept and updated; the list is rebuilt only when what is in it moves.
    pub fn rebuild(&self) {
        let all_groups = self.groups();
        let all_projects: Vec<String> = all_groups.iter().map(|(p, _)| p.clone()).collect();
        let filtering = self.is_filtering();
        let groups = if filtering {
            let q = self.filter_query.borrow().clone();
            model::filter_groups(all_groups.clone(), &q, self.filter_waiting.is_active())
        } else {
            all_groups.clone()
        };
        let collapsed = self.collapsed.borrow().clone();
        let shape: Vec<(String, bool, Vec<String>)> = groups
            .iter()
            .map(|(p, ss)| (p.clone(), !filtering && collapsed.contains(p), ss.iter().map(|s| s.get_str("name").unwrap_or_default().to_string()).collect()))
            .collect();
        let now = Agents::now();
        let rebuilt = Some(&shape) != self.shape.borrow().as_ref() && self.drag.borrow().is_none();
        let mut saved_scroll = None;
        if rebuilt {
            // (not under a drag: the list is put back together when it ends)
            // Keep the sidebar's scroll position and focus across the rebuild:
            // removing the focused row otherwise lets GtkViewport's scroll-to-focus
            // jump back to the top row.
            let had_rows = self.list.first_child().is_some();
            if had_rows {
                let vadj = self.list_scroll.vadjustment();
                let y = self.pending_scroll.get().unwrap_or_else(|| vadj.value());
                if y > vadj.lower() {
                    saved_scroll = Some(y);
                }
            }
            let focused = self.list.focus_child().and_then(|w| match self.classify(&w) {
                Some(ListRow::Project(p)) => Some((true, p.project.clone())),
                Some(ListRow::Session(s)) => Some((false, s.name.clone())),
                _ => None,
            });
            if let Some(vp) = self.list_scroll.child().and_downcast::<gtk::Viewport>() {
                vp.set_scroll_to_focus(false);
            }
            *self.shape.borrow_mut() = Some(shape);
            while let Some(r) = self.list.first_child() {
                self.list.remove(&r);
            }
            *self.gap.borrow_mut() = None;
            let mut rows = HashMap::new();
            let mut prows = Vec::new();
            let compact = self.compact.get();
            for (p, ss) in &groups {
                // folded stays folded, narrowed or not (expanded while filtering)
                let is_collapsed = !filtering && collapsed.contains(p);
                let pr = ProjectRow::new(p, &project_label(p, &all_projects), is_collapsed, compact, Some(&self.me));
                self.list.append(&pr.row);
                prows.push(pr);
                if is_collapsed {
                    continue;
                }
                for s in ss {
                    let n = s.get_str("name").unwrap_or_default().to_string();
                    let r = self.rows.borrow().get(&n).cloned().unwrap_or_else(|| SessionRow::new(&self.me, &n));
                    r.set_compact(compact);
                    self.list.append(&r.row);
                    rows.insert(n, r);
                }
            }
            *self.rows.borrow_mut() = rows;
            *self.project_rows.borrow_mut() = prows;
            match focused {
                Some((true, p)) => {
                    if let Some(pr) = self.project_rows.borrow().iter().find(|pr| pr.project == p) {
                        pr.row.grab_focus();
                    }
                }
                Some((false, n)) => {
                    if let Some(r) = self.rows.borrow().get(&n) {
                        r.row.grab_focus();
                    }
                }
                None => {}
            }
        }
        let unseen = self.unseen.borrow().clone();
        for (_, ss) in &groups {
            for s in ss {
                let n = s.get_str("name").unwrap_or_default().to_string();
                let r = self.rows.borrow().get(&n).cloned();
                if let Some(r) = r {
                    r.update(s, now, unseen.contains(&n));
                }
            }
        }
        for pr in self.project_rows.borrow().iter() {
            let shown_ss = groups.iter().find(|(p, _)| *p == pr.project).map(|g| g.1.as_slice()).unwrap_or(&[]);
            let total_ss = all_groups.iter().find(|(p, _)| *p == pr.project).map(|g| g.1.as_slice()).unwrap_or(shown_ss);
            let waiting = total_ss.iter().filter(|s| s.get_str("state") == Some("waiting")).count();
            let working = total_ss.iter().filter(|s| s.get_str("state") == Some("running")).count();
            let other = total_ss
                .iter()
                .any(|s| unseen.contains(s.get_str("name").unwrap_or_default()) || s.get("staged").and_then(Value::as_f64).unwrap_or(0.0) > 0.0);
            pr.set_stats(shown_ss.len(), total_ss.len(), waiting, working, other, &project_label(&pr.project, &all_projects));
        }
        self.empty.set_label(if filtering { "No matching sessions" } else { "No sessions" });
        self.side_stack.set_visible_child_name(if groups.is_empty() { "empty" } else { "list" });
        self.attention();
        let cur = self.current.borrow().clone();
        if let Some(r) = cur.and_then(|c| self.rows.borrow().get(&c).cloned()) {
            self.list.select_row(Some(&r.row));
        }
        if rebuilt {
            let gen = self.scroll_restore_gen.get().wrapping_add(1);
            self.scroll_restore_gen.set(gen);
            self.pending_scroll.set(saved_scroll);
            if let Some(scroll_y) = saved_scroll {
                self.list_scroll.vadjustment().set_value(scroll_y);
            }
            let me = self.me.clone();
            glib::idle_add_local_once(move || {
                let Some(a) = me.upgrade() else { return };
                if a.scroll_restore_gen.get() != gen {
                    return;
                }
                a.pending_scroll.set(None);
                if let Some(scroll_y) = saved_scroll {
                    let vadj = a.list_scroll.vadjustment();
                    let max = (vadj.upper() - vadj.page_size()).max(vadj.lower());
                    vadj.set_value(scroll_y.clamp(vadj.lower(), max));
                }
                if let Some(vp) = a.list_scroll.child().and_downcast::<gtk::Viewport>() {
                    vp.set_scroll_to_focus(true);
                }
            });
        }
    }

    pub fn classify(&self, w: &gtk::Widget) -> Option<ListRow> {
        if let Some(p) = self.project_rows.borrow().iter().find(|p| p.row.upcast_ref::<gtk::Widget>() == w) {
            return Some(ListRow::Project(p.clone()));
        }
        if let Some(s) = self.rows.borrow().values().find(|s| s.row.upcast_ref::<gtk::Widget>() == w) {
            return Some(ListRow::Session(s.clone()));
        }
        let r = w.downcast_ref::<gtk::ListBoxRow>()?;
        if self.gap.borrow().as_ref() == Some(r) {
            return Some(ListRow::Gap(r.clone()));
        }
        None
    }

    fn activated(&self, row: &gtk::ListBoxRow) {
        match self.classify(row.upcast_ref()) {
            Some(ListRow::Project(p)) => {
                {
                    let mut c = self.collapsed.borrow_mut();
                    if !c.remove(&p.project) {
                        c.insert(p.project.clone());
                    }
                }
                *self.shape.borrow_mut() = None;
                self.rebuild();
            }
            Some(ListRow::Session(s)) => self.show_session(&s.name, true),
            _ => {}
        }
    }

    fn needing(&self, kind: &str) -> Vec<String> {
        let g = self.groups();
        model::needing(&Agents::groups_ref(&g), kind)
    }

    fn attention(&self) {
        let w = self.needing("waiting");
        let k: i64 = {
            let ss = self.sessions.borrow();
            self.needing("messages").iter().map(|n| ss.get(n).and_then(|s| s.get("staged")).and_then(Value::as_i64).unwrap_or(0)).sum()
        };
        let label = if w.len() == 1 { "1 waiting for you".into() } else { format!("{} waiting for you", w.len()) };
        if self.attn_label.label() != label {
            self.attn_label.set_label(&label);
        }
        let f_label = if w.is_empty() { "Waiting".into() } else { format!("Waiting · {}", w.len()) };
        if self.filter_waiting.label().as_deref() != Some(f_label.as_str()) {
            self.filter_waiting.set_label(&f_label);
        }
        self.attn_wait.set_visible(!w.is_empty());
        self.attn.set_visible(!w.is_empty() && !self.compact.get());
        self.inbox_counts(k);
        // the inbox open: what came in, or went, since
        if Some(k) != self.inbox_k.get() {
            self.inbox_k.set(Some(k));
            if self.term_stack.visible_child_name().as_deref() == Some("inbox") {
                self.inbox.reload();
            }
        }
    }

    pub fn inbox_counts(&self, k: i64) {
        let compact = self.compact.get();
        let text = if k != 0 { k.to_string() } else { String::new() };
        if self.inbox_count.label() != text {
            self.inbox_count.set_label(&text);
        }
        let ctext = if k > 99 { "99+".into() } else { text };
        if self.inbox_compact_count.label() != ctext {
            self.inbox_compact_count.set_label(&ctext);
        }
        self.inbox_label.set_visible(!compact);
        self.inbox_count.set_visible(k != 0 && !compact);
        self.inbox_compact_count.set_visible(k != 0 && compact);
        self.inbox_icon.set_halign(gtk::Align::Center);
        self.inbox_icon.set_hexpand(compact);
        self.inbox_over.set_halign(if compact { gtk::Align::Center } else { gtk::Align::Fill });
        self.inbox_over.set_margin_start(if compact { 0 } else { 8 });
        self.inbox_over.set_margin_end(if compact { 0 } else { 8 });
        self.inbox_over.set_margin_top(if compact { 8 } else { 6 });
        self.inbox_button.set_tooltip_text(Some(&model::inbox_tooltip(k)));
        set_class(&self.inbox_icon, "inbox-waiting", k != 0);
        set_class(&self.inbox_button, "has-unread", k != 0);
    }

    /// Every session's messages, in the main area: Waiting, All, Trash.
    pub fn show_inbox(&self, only: Option<String>, view: Option<&str>) {
        self.clear_current();
        self.list.unselect_all();
        self.title.set_title("Inbox");
        self.title.set_subtitle("Messages between sessions wait here for you");
        self.term_stack.set_visible_child_name("inbox");
        self.split.set_show_content(true);
        self.inbox.show(only, view);
    }

    /// The next session after this one that waits for you; false when there is none.
    pub fn next_needing(&self, kind: &str) -> bool {
        let names = self.needing(kind);
        if names.is_empty() {
            return false;
        }
        let order: Vec<String> = self.groups().iter().flat_map(|(_, ss)| ss.iter().map(|s| s.get_str("name").unwrap_or_default().to_string())).collect();
        let cur = self.current.borrow().clone();
        let here = cur.and_then(|c| order.iter().position(|x| *x == c)).map(|i| i as i64).unwrap_or(-1);
        let later: Vec<&String> = names.iter().filter(|n| order.iter().position(|x| x == *n).unwrap_or(0) as i64 > here).collect();
        let name = later.first().map(|s| (*s).clone()).unwrap_or(names[0].clone());
        let p = self.sessions.borrow().get(&name).map(session_project).unwrap_or_default();
        if self.collapsed.borrow().contains(&p) {
            self.collapsed.borrow_mut().remove(&p);
            *self.shape.borrow_mut() = None;
            self.rebuild();
        }
        self.show_session(&name, false);
        true
    }

    pub fn visible_names(&self) -> Vec<String> {
        let c = self.collapsed.borrow().clone();
        self.groups().into_iter().filter(|(p, _)| !c.contains(p)).flat_map(|(_, ss)| ss.into_iter().map(|s| s.get_str("name").unwrap_or_default().to_string())).collect()
    }

    /// A session up or down its project's group (step), or next to another
    /// of its sessions (a drop): that group's order is kept.
    pub fn move_session(&self, name: &str, step: Option<i64>, before: Option<&str>, after: Option<&str>) {
        let Some(s) = self.sessions.borrow().get(name).cloned() else { return };
        let p = session_project(&s);
        let names: Vec<String> =
            self.groups().into_iter().find(|(q, _)| *q == p).map(|(_, ss)| ss.iter().map(|s| s.get_str("name").unwrap_or_default().to_string()).collect()).unwrap_or_default();
        let new = pulsar_gui::moved(&names, name, step, before, after);
        if new != names {
            {
                let mut st = self.state.borrow_mut();
                let order = st.entry("order").or_insert(Value::Object(Dict::new()));
                if let Value::Object(o) = order {
                    let sess = o.entry("sessions").or_insert(Value::Object(Dict::new()));
                    if let Value::Object(sd) = sess {
                        sd.set(&p, Value::Array(new.into_iter().map(Value::String).collect()));
                    }
                }
            }
            self.order_changed(Some(name), None);
        }
    }

    /// A project's group up or down the sidebar, or next to another.
    pub fn move_group(&self, project: &str, step: Option<i64>, before: Option<&str>, after: Option<&str>) {
        let projects: Vec<String> = self.groups().into_iter().map(|(p, _)| p).collect();
        let new = pulsar_gui::moved(&projects, project, step, before, after);
        if new != projects {
            {
                let mut st = self.state.borrow_mut();
                if let Value::Object(o) = st.entry("order").or_insert(Value::Object(Dict::new())) {
                    o.set("projects", Value::Array(new.into_iter().map(Value::String).collect()));
                }
            }
            self.order_changed(None, Some(project));
        }
    }

    fn order_changed(&self, name: Option<&str>, project: Option<&str>) {
        logic::save_state(&self.state.borrow());
        *self.shape.borrow_mut() = None;
        self.rebuild();
        // the keyboard stays on what moved, and it glows a moment where it
        // landed, for the eye to follow
        for r in kids(&self.list) {
            let hit = match self.classify(&r) {
                Some(ListRow::Session(s)) => name == Some(s.name.as_str()),
                Some(ListRow::Project(p)) => project == Some(p.project.as_str()),
                _ => false,
            };
            if hit {
                r.grab_focus();
                r.add_css_class("just-moved");
                let rr = r.clone();
                glib::timeout_add_local_once(std::time::Duration::from_millis(900), move || rr.remove_css_class("just-moved"));
                break;
            }
        }
    }

    fn project_of(&self, name: &str) -> Option<String> {
        self.sessions.borrow().get(name).map(session_project)
    }

    /// A row picked up: it (a group: its heading and sessions) leaves the
    /// list, and a placeholder of the same height takes its place, so
    /// nothing else moves.
    pub fn drag_begin(&self, kind: &'static str, key: &str) {
        if self.is_filtering() {
            return;
        }
        let rows: Vec<(gtk::Widget, Option<ListRow>)> = kids(&self.list).into_iter().map(|w| { let c = self.classify(&w); (w, c) }).collect();
        let mut hide: Vec<gtk::ListBoxRow> = Vec::new();
        if kind == "session" {
            for (w, c) in &rows {
                if matches!(c, Some(ListRow::Session(s)) if s.name == key) {
                    hide.push(w.clone().downcast().unwrap());
                }
            }
        } else if let Some(i) = rows.iter().position(|(_, c)| matches!(c, Some(ListRow::Project(p)) if p.project == key)) {
            hide.push(rows[i].0.clone().downcast().unwrap());
            for (w, c) in &rows[i + 1..] {
                if !matches!(c, Some(ListRow::Session(_))) {
                    break;
                }
                hide.push(w.clone().downcast().unwrap());
            }
        }
        if hide.is_empty() {
            return;
        }
        *self.drag.borrow_mut() = Some((kind, key.to_string()));
        let h: i32 = hide.iter().map(|r| r.height()).sum();
        let gap = drop_gap(if h != 0 { h } else { 40 });
        self.list.insert(&gap, hide[0].index());
        *self.gap.borrow_mut() = Some(gap);
        for r in &hide {
            r.set_visible(false);
        }
        *self.hidden.borrow_mut() = hide;
    }

    /// The drag over, dropped or not: the rows come back, and the list
    /// catches up with anything that changed meanwhile.
    pub fn drag_end(&self) {
        let g = self.gap.borrow_mut().take();
        if let Some(g) = g {
            if g.parent().is_some() {
                self.list.remove(&g);
            }
        }
        for r in self.hidden.borrow_mut().drain(..) {
            r.set_visible(true);
        }
        *self.drag.borrow_mut() = None;
        *self.shape.borrow_mut() = None;
        self.rebuild();
    }

    fn next_shown(row: &gtk::Widget, step: i32) -> Option<gtk::Widget> {
        let mut r = if step > 0 { row.next_sibling() } else { row.prev_sibling() };
        while let Some(x) = r.clone() {
            if x.is_visible() {
                break;
            }
            r = if step > 0 { x.next_sibling() } else { x.prev_sibling() };
        }
        r
    }

    /// The placeholder just before ref (after: just after it; ref None: at
    /// the end), unless it is there already.
    pub fn gap_to(&self, r: Option<&gtk::Widget>, after: bool) {
        let Some(g) = self.gap.borrow().clone() else { return };
        let gw: gtk::Widget = g.clone().upcast();
        match r {
            None => {
                if Agents::next_shown(&gw, 1).is_none() {
                    return;
                }
            }
            Some(r) => {
                let adj = if after { Agents::next_shown(&gw, -1) } else { Agents::next_shown(&gw, 1) };
                if adj.as_ref() == Some(r) {
                    return;
                }
            }
        }
        self.list.remove(&g);
        match r {
            None => self.list.append(&g),
            Some(r) => {
                let idx = r.downcast_ref::<gtk::ListBoxRow>().map(|x| x.index()).unwrap_or(-1);
                self.list.insert(&g, idx + if after { 1 } else { 0 });
            }
        }
    }

    /// Where the placeholder goes for the pointer at y: next to another
    /// session of its group (above or below its middle), or at the top of
    /// the group over its heading; a group before or after another, by that
    /// group's middle. Anywhere else it stays put.
    pub fn drag_motion(&self, y: f64) -> gdk::DragAction {
        let Some((kind, key)) = self.drag.borrow().clone() else { return gdk::DragAction::empty() };
        if self.gap.borrow().is_none() {
            return gdk::DragAction::empty();
        }
        let Some(row) = self.list.row_at_y(y as i32) else {
            if kind == "project" {
                self.gap_to(None, false);
            }
            return gdk::DragAction::MOVE;
        };
        if self.gap.borrow().as_ref() == Some(&row) {
            return gdk::DragAction::MOVE;
        }
        let b = row.compute_bounds(&self.list);
        let upper = b.is_none_or(|b| (y as f32) < b.y() + b.height() / 2.0);
        let rw: gtk::Widget = row.clone().upcast();
        let c = self.classify(&rw);
        if kind == "session" {
            let p = self.project_of(&key);
            match c {
                Some(ListRow::Project(pr)) => {
                    if Some(&pr.project) == p.as_ref() {
                        self.gap_to(Some(&rw), true);
                    }
                }
                Some(ListRow::Session(s)) if self.project_of(&s.name) == p => self.gap_to(Some(&rw), !upper),
                _ => {}
            }
            return gdk::DragAction::MOVE;
        }
        let gp = match &c {
            Some(ListRow::Project(pr)) => Some(pr.project.clone()),
            Some(ListRow::Session(s)) => self.project_of(&s.name),
            _ => None,
        };
        let Some(gp) = gp.filter(|g| *g != key) else { return gdk::DragAction::MOVE };
        let head = self.project_rows.borrow().iter().find(|p| p.project == gp && p.row.parent().is_some()).map(|p| p.row.clone().upcast::<gtk::Widget>());
        let Some(head) = head else { return gdk::DragAction::MOVE };
        let mut last = head.clone();
        let mut r = Agents::next_shown(&head, 1);
        while let Some(x) = r.clone() {
            if !matches!(self.classify(&x), Some(ListRow::Session(_))) {
                break;
            }
            last = x.clone();
            r = Agents::next_shown(&x, 1);
        }
        let mid = match (head.compute_bounds(&self.list), last.compute_bounds(&self.list)) {
            (Some(b1), Some(b2)) => (b1.y() + b2.y() + b2.height()) / 2.0,
            _ => 0.0,
        };
        if (y as f32) < mid {
            self.gap_to(Some(&head), false);
        } else {
            self.gap_to(Some(&last), true);
        }
        gdk::DragAction::MOVE
    }

    /// Dropped: what was dragged goes where the placeholder is.
    pub fn drag_drop(&self) -> bool {
        let Some((kind, key)) = self.drag.borrow().clone() else { return false };
        if self.gap.borrow().is_none() {
            return false;
        }
        let mut desc = Vec::new();
        for r in kids(&self.list) {
            match self.classify(&r) {
                Some(ListRow::Gap(_)) => desc.push(RowDesc::Gap),
                Some(ListRow::Project(p)) => desc.push(RowDesc::Project(p.project.clone())),
                Some(ListRow::Session(s)) => desc.push(RowDesc::Session(s.name.clone(), self.project_of(&s.name).unwrap_or_default())),
                None => {}
            }
        }
        let new: Vec<Value> = pulsar_gui::order_from_rows(&desc, kind, &key).into_iter().map(Value::String).collect();
        {
            let mut st = self.state.borrow_mut();
            if let Value::Object(o) = st.entry("order").or_insert(Value::Object(Dict::new())) {
                if kind == "session" {
                    let p = self.project_of(&key).unwrap_or_default();
                    if let Value::Object(sd) = o.entry("sessions").or_insert(Value::Object(Dict::new())) {
                        sd.set(&p, Value::Array(new));
                    }
                } else {
                    o.set("projects", Value::Array(new));
                }
            }
        }
        self.drag_end();
        if kind == "session" {
            self.order_changed(Some(&key), None);
        } else {
            self.order_changed(None, Some(&key));
        }
        true
    }

    /// Alt+Up and Alt+Down move the row the keyboard is on (a session in its
    /// group, or a group); with Shift, a session's whole group. Only in the
    /// list: in the terminal those keys are the agent's.
    pub fn list_key(&self, keyval: u32, state: u32) -> bool {
        if self.is_filtering() || state & keys::ALT == 0 || (keyval != keys::UP && keyval != keys::DOWN) {
            return false;
        }
        let step = if keyval == keys::UP { -1 } else { 1 };
        let row = self.list.focus_child();
        match row.and_then(|r| self.classify(&r)) {
            Some(ListRow::Project(p)) => self.move_group(&p.project, Some(step), None, None),
            Some(ListRow::Session(s)) => {
                if state & keys::SHIFT != 0 {
                    if let Some(p) = self.project_of(&s.name) {
                        self.move_group(&p, Some(step), None, None);
                    }
                } else {
                    self.move_session(&s.name, Some(step), None, None);
                }
            }
            _ => return false,
        }
        true
    }

    fn cycle(&self, step: i64) {
        let names = self.visible_names();
        if names.is_empty() {
            return;
        }
        let cur = self.current.borrow().clone();
        let i = match cur.and_then(|c| names.iter().position(|x| *x == c)) {
            Some(i) => i as i64 + step,
            None => 0,
        };
        let n = names[i.rem_euclid(names.len() as i64) as usize].clone();
        self.show_session(&n, false);
    }

    fn nth(&self, i: usize) {
        let names = self.visible_names();
        if i <= names.len() {
            self.show_session(&names[i - 1], false);
        }
    }

    pub fn clear_current(&self) {
        *self.current.borrow_mut() = None;
        self.status.update(None, 0);
        self.title.set_title("");
        self.title.set_subtitle("");
        self.term_stack.set_visible_child_name("none");
        self.banner.set_revealed(false);
        self.actions_for(None);
        self.overlay.set_show_sidebar(false);
    }

    // ---- one session ----
    pub fn show_session(&self, name: &str, resume: bool) {
        let Some(s) = self.sessions.borrow().get(name).cloned() else {
            *self.want.borrow_mut() = Some(name.to_string());
            self.refresh();
            return;
        };
        // a start (attach, resume) brings an archived session back itself: an
        // --unarchive beside it could land last and put the old record back
        if s.get("archived").is_some_and(Value::is_number) && s.get_str("state") == Some("ended") && !resume {
            self.unarchive(name);
        }
        if s.get_str_t("offline").is_some() {
            self.show_offline(name, &s);
            return;
        }
        *self.current.borrow_mut() = Some(name.to_string());
        self.seen(Some(name));
        self.remember(&[("last", Value::from(name))]);
        self.title.set_title(&session_title(&s));
        self.title.set_subtitle(&logic::header_subtitle(&s, Agents::now()));
        let r = self.rows.borrow().get(name).cloned();
        if let Some(r) = r {
            self.list.select_row(Some(&r.row));
        }
        self.actions_for(Some(&s));
        self.status.update(Some(&s), Agents::now());
        self.banner.set_revealed(false);
        let t = self.terms.borrow().get(name).cloned();
        match t {
            Some(t) if !t.dead.get() && s.get("lingering").and_then(Value::as_bool) != Some(true) => {
                self.term_stack.set_visible_child(&t.container);
                t.t.grab_focus();
            }
            _ if s.get_str("state") != Some("ended") => {
                self.attach(name);
            }
            _ if resume => self.resume(),
            _ => self.show_stopped(&s),
        }
        self.split.set_show_content(true);
        self.rail.set_session(&s);
    }

    fn show_stopped(&self, s: &Value) {
        self.stopped.set_title(&stopped_title(s, Agents::now()));
        self.stopped.set_description(Some(&glib::markup_escape_text(&stopped_text(s))));
        self.term_stack.set_visible_child_name("stopped");
    }

    /// A session on a machine that isn't answering: what's known, and Retry.
    pub fn show_offline(&self, name: &str, s: &Value) {
        *self.current.borrow_mut() = Some(name.to_string());
        let r = self.rows.borrow().get(name).cloned();
        if let Some(r) = r {
            self.list.select_row(Some(&r.row));
        }
        self.title.set_title(&session_title(s));
        self.title.set_subtitle(&logic::header_subtitle(s, Agents::now()));
        self.actions_for(None);
        self.banner.set_revealed(false);
        self.overlay.set_show_sidebar(false);
        self.rail.set_session(s);
        self.status.update(Some(s), Agents::now());
        let (title, desc) = model::offline_page(s, Agents::now());
        self.offline_page.set_title(&title);
        self.offline_page.set_description(desc.as_deref());
        self.term_stack.set_visible_child_name("offline");
        self.split.set_show_content(true);
    }

    pub fn retry_machines(&self, machine: Option<&str>) {
        let m = machine.map(String::from).or_else(|| {
            let c = self.current.borrow().clone()?;
            self.sessions.borrow().get(&c).and_then(|s| s.get_str_t("machine")).map(str::to_string)
        });
        self.poll.borrow_mut().retry(m.as_deref());
        self.offline_page.set_title("Checking…");
        self.offline_page.set_description(None);
        self.refresh();
    }

    /// A stopped session comes back in place: `agent attach` starts it
    /// again, on its conversation where the agent can.
    pub fn resume(&self) {
        let Some(cur) = self.current.borrow().clone() else { return };
        let Some(s) = self.sessions.borrow().get(&cur).cloned() else { return };
        self.banner.set_title(&format!("{}…", resume_note(&s)));
        self.banner.set_button_label(None);
        self.banner.set_revealed(true);
        if s.get("lingering").and_then(Value::as_bool) == Some(true) {
            // its pane is a shell now: end it, then attach starts the agent again
            if let Some(Value::Object(d)) = self.sessions.borrow_mut().get_mut(&cur) {
                d.set("lingering", Value::Bool(false));
            }
            let me = self.me.clone();
            let name = cur.clone();
            run(&self.agent_argv(&["sessions".into(), "--kill".into(), cur]), move |ok, out| {
                let Some(a) = me.upgrade() else { return };
                if a.current.borrow().as_deref() == Some(&name) {
                    if ok {
                        a.resume()
                    } else {
                        a.alert("Could not stop the session", text::last_chars((&out).trim(), 600))
                    }
                }
            });
            return;
        }
        let t = self.attach(&cur);
        t.resuming.set(true);
        glib::timeout_add_seconds_local_once(2, weak!(self.me, a => a.refresh()));
        let (me, tt) = (self.me.clone(), Rc::downgrade(&t));
        glib::timeout_add_seconds_local_once(10, move || {
            if let (Some(a), Some(t)) = (me.upgrade(), tt.upgrade()) {
                a.resumed(&t)
            }
        });
    }

    fn resumed(&self, t: &Term) {
        if t.resuming.get() {
            t.resuming.set(false);
            if Some(&t.name) == self.current.borrow().as_ref() && !t.dead.get() {
                self.banner.set_revealed(false);
            }
        }
    }

    fn drew(&self, t: &Rc<Term>) {
        // its tmux client is there once something is drawn: if it attached
        // after its terminal was hidden, it still mustn't size the window.
        // Local views can emit contents-changed before `pulsar agent attach`
        // finishes exec'ing tmux; retry until refresh-client sees the client.
        if !t.sized.get() {
            let remote = self.sessions.borrow().get(&t.name).and_then(|s| s.get_str_t("machine")).is_some();
            if remote {
                t.sized.set(true);
                self.sizes();
            } else if !t.sizing.get() {
                if let Some(tty) = Agents::client_tty(&t.t) {
                    let shown = self.term_stack.visible_child().as_ref() == Some(&t.container);
                    let flag = if shown { "!ignore-size" } else { "ignore-size" };
                    let argv = vec![
                        "tmux".to_string(),
                        "-L".into(),
                        pulsar_gui::TMUX_SOCKET.clone(),
                        "refresh-client".into(),
                        "-t".into(),
                        tty,
                        "-f".into(),
                        flag.into(),
                    ];
                    t.sizing.set(true);
                    let (me, tt) = (self.me.clone(), Rc::downgrade(t));
                    run(&argv, move |ok, _| {
                        let Some(t) = tt.upgrade() else { return };
                        t.sizing.set(false);
                        if ok {
                            t.sized.set(true);
                            if let Some(a) = me.upgrade() {
                                let now_shown = a.term_stack.visible_child().as_ref() == Some(&t.container);
                                if now_shown != shown {
                                    a.sizes();
                                }
                            }
                        }
                    });
                }
            }
        }
        if t.resuming.get() && !t.hide_pending.get() {
            t.hide_pending.set(true);
            let (me, tt) = (self.me.clone(), Rc::downgrade(t));
            glib::timeout_add_local_once(std::time::Duration::from_millis(1200), move || {
                if let (Some(a), Some(t)) = (me.upgrade(), tt.upgrade()) {
                    t.hide_pending.set(false);
                    a.resumed(&t);
                }
            });
        }
    }

    fn new_term(&self, name: &str, t: vte4::Terminal, select_all: bool) -> Rc<Term> {
        term::configure_vte(&t);
        term::setup_interaction(&t);
        term::apply_system_font(self.iface_settings.as_ref(), &t);
        t.set_font_scale(self.font_scale.get());

        let progress = gtk::ProgressBar::builder().css_classes(["term-progress"]).visible(false).can_target(false).build();
        let find = TermFind::new(&t);
        let f_cb = Rc::downgrade(&find);
        let menu_actions = term::build_menu(
            &t,
            select_all,
            Some(Rc::new(move || {
                if let Some(f) = f_cb.upgrade() {
                    f.open();
                }
            })),
        );

        let outer = gtk::Box::builder().orientation(gtk::Orientation::Vertical).hexpand(true).vexpand(true).build();
        outer.append(&progress);
        outer.append(&find.revealer);
        let jump_btn = term::jump_pill(select_all);
        let term_overlay = gtk::Overlay::builder().hexpand(true).vexpand(true).build();
        if select_all {
            // Shell tabs keep their own 100k scrollback, so attach a vertical scrollbar beside VTE.
            let row = gtk::Box::builder().orientation(gtk::Orientation::Horizontal).hexpand(true).vexpand(true).build();
            let sb = gtk::Scrollbar::new(gtk::Orientation::Vertical, t.vadjustment().as_ref());
            row.append(&t);
            row.append(&sb);
            term_overlay.set_child(Some(&row));
            term::wire_shell_jump(&t, &jump_btn);
        } else {
            term_overlay.set_child(Some(&t));
        }
        term_overlay.add_overlay(&jump_btn);
        outer.append(&term_overlay);

        let term = Rc::new(Term {
            t,
            container: outer.upcast(),
            find,
            progress,
            jump_btn: jump_btn.clone(),
            is_shell: select_all,
            name: name.to_string(),
            dead: Cell::new(false),
            started: Agents::now(),
            made: monotonic(),
            sized: Cell::new(false),
            sizing: Cell::new(false),
            resuming: Cell::new(false),
            hide_pending: Cell::new(false),
            view_tag: RefCell::new(None),
            view_sent: RefCell::new("shown".into()),
            wheel: RefCell::new(Wheel::default()),
            wheel_keys: Cell::new(false),
            pointer: Cell::new((0.0, 0.0)),
            menu_actions,
            cwd: RefCell::new(String::new()),
            custom_title: RefCell::new(None),
            last_exit: Cell::new(None),
            unread_error: Cell::new(false),
            integrated: Cell::new(false),
            running: Cell::new(false),
            child_pid: Cell::new(0),
            page: RefCell::new(None),
        });
        if !select_all {
            let tt = Rc::downgrade(&term);
            jump_btn.connect_clicked(move |_| {
                let Some(t) = tt.upgrade() else { return };
                t.t.feed_child(logic::WHEEL_KEY_CANCEL);
                t.wheel.borrow_mut().scrolled = false;
                t.jump_btn.set_visible(false);
                t.t.grab_focus();
            });
        }
        term
    }

    pub fn terminal(&self, name: &str) -> Rc<Term> {
        let old = self.terms.borrow_mut().remove(name);
        if let Some(old) = old {
            self.term_stack.remove(&old.container);
        }
        let vt = vte4::Terminal::builder().hexpand(true).vexpand(true).scroll_on_output(false).scroll_on_keystroke(true).audible_bell(false).enable_fallback_scrolling(true).build();
        let t = self.new_term(name, vt, false);
        let (me, tt) = (self.me.clone(), Rc::downgrade(&t));
        t.t.connect_child_exited(move |_, _| {
            if let (Some(a), Some(t)) = (me.upgrade(), tt.upgrade()) {
                a.exited(&t)
            }
        });
        t.t.connect_bell(|_| {});
        let (me, tt) = (self.me.clone(), Rc::downgrade(&t));
        t.t.connect_contents_changed(move |_| {
            if let (Some(a), Some(t)) = (me.upgrade(), tt.upgrade()) {
                a.drew(&t)
            }
        });
        let tt = Rc::downgrade(&t);
        t.t.connect_termprop_changed(None, move |term, prop| {
            if prop.starts_with("vte.progress.") {
                if let Some(t) = tt.upgrade() {
                    term::update_progress(&t.progress, term);
                }
            }
        });
        // a terminal's own copy, paste, zoom, and find keys; every other key is the agent's
        self.term_keys(&t);
        // the wheel scrolls tmux's history (or zooms with Ctrl held): tmux's
        // mouse is off in the view, so a drag stays the terminal's own selection
        let wheel = gtk::EventControllerScroll::builder().flags(gtk::EventControllerScrollFlags::VERTICAL).propagation_phase(gtk::PropagationPhase::Capture).build();
        let (me, tt) = (self.me.clone(), Rc::downgrade(&t));
        wheel.connect_scroll(move |ctrl, _dx, dy| match (me.upgrade(), tt.upgrade()) {
            (Some(a), _) if ctrl.current_event_state().contains(gdk::ModifierType::CONTROL_MASK) => {
                if dy != 0.0 {
                    a.zoom(if dy < 0.0 { 1 } else { -1 });
                }
                glib::Propagation::Stop
            }
            (Some(a), Some(t)) if a.term_scroll(dy, &t) => glib::Propagation::Stop,
            _ => glib::Propagation::Proceed,
        });
        t.t.add_controller(wheel);
        // where the pointer is, for the wheel sent to an agent that tracks it
        let motion = gtk::EventControllerMotion::new();
        let tt = Rc::downgrade(&t);
        motion.connect_motion(move |_, x, y| {
            if let Some(t) = tt.upgrade() {
                t.pointer.set((x, y))
            }
        });
        t.t.add_controller(motion);
        self.color(&t.t);
        self.terms.borrow_mut().insert(name.to_string(), t.clone());
        self.term_stack.add_child(&t.container);
        self.term_stack.set_visible_child(&t.container);
        t
    }

    fn term_keys(&self, t: &Rc<Term>) {
        let keys_c = gtk::EventControllerKey::builder().propagation_phase(gtk::PropagationPhase::Capture).build();
        let (me, tt) = (self.me.clone(), Rc::downgrade(t));
        keys_c.connect_key_pressed(move |_, k, _, st| match (me.upgrade(), tt.upgrade()) {
            (Some(a), Some(t)) if a.term_key(k, st.bits(), &t) => glib::Propagation::Stop,
            _ => glib::Propagation::Proceed,
        });
        t.t.add_controller(keys_c);
    }

    /// The pointer's cell, 1-based (column, row), as a mouse report gives it.
    fn cell(t: &Term) -> (i64, i64) {
        let (x, y) = t.pointer.get();
        let cw = t.t.char_width().max(1) as f64;
        let ch = t.t.char_height().max(1) as f64;
        (t.t.column_count().min((x / cw) as i64 + 1), t.t.row_count().min((y / ch) as i64 + 1))
    }

    fn term_key(&self, k: gdk::Key, state: u32, t: &Rc<Term>) -> bool {
        let keyval = k.into_glib();
        if let Some(target) = logic::focus_pane_key(keyval, state) {
            match target {
                PaneFocus::Agent => self.focus_agent(),
                PaneFocus::Shell => self.focus_shell(),
            }
            return true;
        }
        if t.is_shell {
            if let Some(sk) = logic::shell_term_key(keyval, state) {
                match sk {
                    ShellKey::NewTab => self.new_shell(),
                    ShellKey::CloseTab => self.shell_close_current(),
                    ShellKey::NextTab => self.shell_cycle_tab(1),
                    ShellKey::PrevTab => self.shell_cycle_tab(-1),
                }
                return true;
            }
        }
        let ch = k.to_unicode().map(|c| c as u32).unwrap_or(0);
        let mut scrolled = t.wheel.borrow().scrolled;
        if !t.is_shell && scrolled && logic::scroll_exit_key(keyval, state) {
            t.wheel.borrow_mut().scrolled = false;
            t.jump_btn.set_visible(false);
            return false;
        }
        let r = logic::term_key(keyval, ch, state, &mut scrolled);
        t.wheel.borrow_mut().scrolled = scrolled;
        match r {
            TermKey::Shell => {
                let _ = WidgetExt::activate_action(&self.window, "win.shell", None);
                true
            }
            TermKey::ShellNew => {
                let _ = WidgetExt::activate_action(&self.window, "win.shell-new", None);
                true
            }
            TermKey::LeaveScroll => {
                // Send User92 in-band before VTE writes the keystroke so tmux
                // always exits copy-mode before reading the key (avoids racing
                // an async `tmux send -X cancel` against keys like `g` that
                // open copy-mode's bottom prompt). Local views bind User92 in
                // atmux_view and drop it when not in copy-mode, just like
                // remote views with wheel_keys.
                t.t.feed_child(logic::WHEEL_KEY_CANCEL);
                t.jump_btn.set_visible(false);
                false
            }
            TermKey::Copy => {
                if t.t.has_selection() {
                    t.t.copy_clipboard_format(vte4::Format::Text);
                }
                true
            }
            TermKey::Paste => {
                t.t.paste_clipboard();
                true
            }
            TermKey::ZoomIn => {
                self.zoom(1);
                true
            }
            TermKey::ZoomOut => {
                self.zoom(-1);
                true
            }
            TermKey::ZoomReset => {
                self.zoom(0);
                true
            }
            TermKey::Find => {
                t.find.open();
                true
            }
            TermKey::Pass => false,
        }
    }

    /// /dev/pts/N: the tty of this terminal's tmux client.
    pub fn client_tty(t: &vte4::Terminal) -> Option<String> {
        use std::os::fd::AsRawFd;
        let pty = t.pty()?;
        let fd = pty.fd().as_raw_fd();
        let mut n: libc::c_uint = 0;
        let r = unsafe { libc::ioctl(fd, libc::TIOCGPTN, &mut n) };
        (r == 0).then(|| format!("/dev/pts/{n}"))
    }

    /// Only the terminal on screen counts toward its window's size.
    fn sizes(&self) {
        let shown = self.term_stack.visible_child();
        let terms: Vec<Rc<Term>> = self.terms.borrow().values().cloned().collect();
        let mut view: Vec<model::TermSize> = terms
            .iter()
            .map(|t| model::TermSize {
                machine: self.sessions.borrow().get(&t.name).and_then(|s| s.get_str_t("machine")).map(str::to_string),
                shown: shown.as_ref() == Some(&t.container),
                dead: t.dead.get(),
                tag: t.view_tag.borrow().clone(),
                sized: t.sized.get(),
                view_sent: t.view_sent.borrow().clone(),
                tty: if self.sessions.borrow().get(&t.name).and_then(|s| s.get_str_t("machine")).is_some() { None } else { Agents::client_tty(&t.t) },
            })
            .collect();
        let cmds = model::sizes(&mut view);
        for (t, v) in terms.iter().zip(view.iter()) {
            *t.view_sent.borrow_mut() = v.view_sent.clone();
        }
        for c in cmds {
            spawn_async_quiet(&c);
        }
    }

    fn term_scroll(&self, dy: f64, t: &Rc<Term>) -> bool {
        // another machine's session: no pane here to drive. Its view takes
        // the wheel keys (remote_wheel); an older machine's has tmux's mouse
        // on, so the wheel goes through the terminal to it.
        if self.sessions.borrow().get(&t.name).and_then(|s| s.get_str_t("machine")).is_some() {
            let Some(keys) = logic::remote_scroll(t.wheel_keys.get(), dy, Agents::cell(t)) else { return false };
            t.t.feed_child(&keys);
            if dy < 0.0 {
                t.wheel.borrow_mut().scrolled = true;
                t.jump_btn.set_visible(true);
            }
            return true;
        }
        let vt = t.t.clone();
        let (handled, effs) = t.wheel.borrow_mut().scroll(dy, monotonic(), || Agents::client_tty(&vt));
        self.wheel_effs(t, effs);
        handled
    }

    fn wheel_effs(&self, t: &Rc<Term>, effs: Vec<WheelEff>) {
        for e in effs {
            match e {
                WheelEff::AskPane(argv) => {
                    let (me, tt) = (self.me.clone(), Rc::downgrade(t));
                    run(&argv, move |ok, out| {
                        if let (Some(a), Some(t)) = (me.upgrade(), tt.upgrade()) {
                            let effs = t.wheel.borrow_mut().pane_found(ok, &out);
                            a.wheel_effs(&t, effs);
                        }
                    });
                }
                WheelEff::AskWheel { pane, argv } => {
                    let (me, tt) = (self.me.clone(), Rc::downgrade(t));
                    run(&argv, move |ok, out| {
                        if let (Some(a), Some(t)) = (me.upgrade(), tt.upgrade()) {
                            let cell = Agents::cell(&t);
                            let effs = t.wheel.borrow_mut().go(ok, &out, &pane, cell);
                            t.jump_btn.set_visible(t.wheel.borrow().scrolled);
                            a.wheel_effs(&t, effs);
                        }
                    });
                }
                WheelEff::Spawn(argv) => spawn_async(&argv),
            }
        }
    }

    pub fn spawn(&self, name: &str, argv: Vec<String>) -> Rc<Term> {
        let t = self.terminal(name);
        let remote = self.sessions.borrow().get(name).and_then(|s| s.get_str_t("machine")).is_some();
        // the wheel as keys typed into the view, when that machine's CLI
        // takes them (its sessions say so): then its mouse is off there, as
        // here. Never to an older one, where they would be typed to the agent.
        let keys = logic::view_wheel_keys(self.sessions.borrow().get(name));
        t.wheel_keys.set(keys);
        t.wheel.borrow_mut().scrolled = false;
        t.jump_btn.set_visible(false);
        let tag = if remote {
            // the view there is tagged, so this app can mark it hidden there
            // (another app there may share this one's pid: a random part too)
            self.view_count.set(self.view_count.get() + 1);
            let tag = format!("{}v{}", *logic::VIEW_TAG, self.view_count.get());
            *t.view_tag.borrow_mut() = Some(tag.clone());
            Some(tag)
        } else {
            None
        };
        let env = model::spawn_env(tag.as_deref(), keys);
        let argv_r: Vec<&str> = argv.iter().map(String::as_str).collect();
        let env_r: Vec<&str> = env.iter().map(String::as_str).collect();
        let (me, tt) = (self.me.clone(), Rc::downgrade(&t));
        let home = text::home_dir();
        t.t.spawn_async(vte4::PtyFlags::DEFAULT, Some(&home), &argv_r, &env_r, glib::SpawnFlags::DEFAULT, || {}, -1, None::<&gio::Cancellable>, move |res| {
            if let Err(e) = res {
                if let Some(t) = tt.upgrade() {
                    t.dead.set(true);
                }
                if let Some(a) = me.upgrade() {
                    a.alert("Could not open the session", e.message());
                }
            }
        });
        t.t.grab_focus();
        t
    }

    fn attach(&self, name: &str) -> Rc<Term> {
        self.spawn(name, self.agent_argv(&["attach".into(), name.into()]))
    }

    fn exited(&self, term: &Rc<Term>) {
        term.dead.set(true);
        term.resuming.set(false);
        term.wheel.borrow_mut().scrolled = false;
        term.jump_btn.set_visible(false);
        if self.sessions.borrow().get(&term.name).and_then(|s| s.get_str_t("machine")).is_some() {
            self.poll.borrow_mut().remote_exited(); // perhaps its connection ended: find out now
        }
        let (me, tt) = (self.me.clone(), Rc::downgrade(term));
        let then = move || {
            let (Some(a), Some(term)) = (me.upgrade(), tt.upgrade()) else { return };
            let is_current = a.current.borrow().as_deref() == Some(&term.name);
            let same = a.terms.borrow().get(&term.name).is_some_and(|x| Rc::ptr_eq(x, &term));
            if !is_current || !same {
                return;
            }
            let s = a.sessions.borrow().get(&term.name).cloned();
            let Some(s) = s else {
                // it never started: what the CLI said stays on screen
                *a.pending.borrow_mut() = None;
                a.banner.set_title("The session didn't start");
                a.banner.set_button_label(None);
                a.banner.set_revealed(true);
                return;
            };
            if s.get_str_t("offline").is_some() {
                a.show_offline(&term.name, &s);
                return;
            }
            if matches!(s.get_str("state"), Some("running" | "waiting")) {
                a.banner.set_title("Detached");
                a.banner.set_button_label(Some("Attach"));
                a.banner.set_revealed(true);
            } else {
                a.banner.set_revealed(false);
                a.show_stopped(&s);
            }
        };
        // through the one listing at a time (refresh), its answer applied first
        self.after_next.borrow_mut().push(Box::new(then));
        self.refresh();
    }

    fn banner_clicked(&self) {
        let cur = self.current.borrow().clone();
        if let Some(c) = cur {
            if self.sessions.borrow().get(&c).and_then(|s| s.get_str_t("offline")).is_none() {
                self.banner.set_revealed(false);
                self.attach(&c);
            }
        }
    }

    // ---- colors: the terminal follows the theme Ptyxis has ----
    fn palette(&self) -> Option<(String, String, Option<String>, Vec<String>)> {
        let f = self.palette_file.as_ref()?;
        terminal_palette(f, adw::StyleManager::default().is_dark())
    }

    fn color(&self, t: &vte4::Terminal) {
        let Some((fg, bg, cursor, colors)) = self.palette() else { return };
        let rgba = |h: &str| gdk::RGBA::parse(h).unwrap_or(gdk::RGBA::BLACK);
        let pal: Vec<gdk::RGBA> = colors.iter().map(|c| rgba(c)).collect();
        let refs: Vec<&gdk::RGBA> = pal.iter().collect();
        t.set_colors(Some(&rgba(&fg)), Some(&rgba(&bg)), &refs);
        if let Some(c) = cursor {
            t.set_color_cursor(Some(&rgba(&c)));
            if let Some(hl) = logic::blend_hex(&bg, &c, 0.28) {
                t.set_color_highlight(Some(&rgba(&hl)));
                t.set_color_highlight_foreground(None);
            }
        } else if let Some(hl) = logic::blend_hex(&bg, &fg, 0.22) {
            t.set_color_highlight(Some(&rgba(&hl)));
            t.set_color_highlight_foreground(None);
        }
    }

    fn all_terminals(&self) -> Vec<vte4::Terminal> {
        self.terms.borrow().values().map(|t| t.t.clone()).chain(self.shell_terms.borrow().iter().map(|t| t.t.clone())).collect()
    }

    pub fn zoom(&self, delta: i32) {
        let prev = self.font_scale.get();
        let next = logic::zoom_scale(prev, delta);
        self.font_scale.set(next);
        for t in self.all_terminals() {
            t.set_font_scale(next);
        }
        self.remember(&[("font_scale", Value::from(next))]);
        if (next - prev).abs() > f64::EPSILON || delta == 0 {
            if let Some(old) = self.zoom_toast.borrow_mut().take() {
                old.dismiss();
            }
            let pct = (next * 100.0).round() as i64;
            let toast = adw::Toast::builder().title(format!("Zoom {pct}%")).timeout(1).build();
            self.toasts.add_toast(toast.clone());
            *self.zoom_toast.borrow_mut() = Some(toast);
        }
    }

    fn apply_fonts(&self) {
        for t in self.all_terminals() {
            term::apply_system_font(self.iface_settings.as_ref(), &t);
        }
    }

    pub fn open_shell_find(&self) {
        let cur = self.current.borrow().clone();
        let view = cur.as_ref().and_then(|c| self.shells.borrow().get(c).cloned());
        if let Some(page) = view.and_then(|v| v.selected_page()) {
            if let Some(t) = self.shell_of(&page.child()) {
                t.find.open();
            }
        }
    }

    fn recolor(&self) {
        for t in self.all_terminals() {
            self.color(&t);
        }
        self.stage();
    }

    /// The terminal's own background under the whole session area, so the
    /// terminal, the header over it and the status bar are one surface.
    fn stage(&self) {
        let (fg, bg) = match self.palette() {
            Some(p) => (p.0, p.1),
            None => ("@view_fg_color".into(), "@view_bg_color".into()),
        };
        self.stage_provider.load_from_string(&stage_css(&fg, &bg));
    }

    // ---- actions ----
    fn title_state(&self, s: Option<&Value>) {
        let st = s.and_then(|s| s.get_str("state"));
        for c in ["working", "needs"] {
            self.title.dot.remove_css_class(c);
        }
        match st {
            Some("running") => self.title.dot.add_css_class("working"),
            Some("waiting") => self.title.dot.add_css_class("needs"),
            _ => {}
        }
        self.title.dot.set_visible(matches!(st, Some("running" | "waiting")));
    }

    fn action(&self, name: &str) -> Option<gio::SimpleAction> {
        self.window.lookup_action(name).and_downcast::<gio::SimpleAction>()
    }

    pub fn actions_for(&self, s: Option<&Value>) {
        self.title_state(s);
        let live = s.is_some_and(|s| s.get_str("state") != Some("ended"));
        let has = s.is_some();
        let agent = s.is_some_and(|s| s.get_str_t("agent").is_some());
        for (name, on) in [("stop", live), ("rename", has), ("archive-current", has), ("terminal", has && agent)] {
            if let Some(a) = self.action(name) {
                a.set_enabled(on);
            }
        }
        self.menu_button.set_sensitive(has);
        self.rail_toggle.set_sensitive(has);
        self.shell_toggle.set_sensitive(s.is_some_and(|s| s.get_str_t("dir").is_some() || s.get_str_t("machine").is_some()));
        self.shell_sync(s);
    }

    // ---- the shell panel ----
    /// The panel as you left it in this session: shown or hidden.
    pub fn shell_sync(&self, s: Option<&Value>) {
        let want = s.is_some_and(|s| {
            let n = s.get_str("name").unwrap_or_default().to_string();
            self.state.borrow().get("shell_open").and_then(Value::as_array).is_some_and(|l| l.iter().any(|x| x.as_str() == Some(&n)))
        });
        if self.shell_toggle.is_active() != want {
            self.shell_syncing.set(true);
            self.shell_toggle.set_active(want);
            self.shell_syncing.set(false);
        }
        self.shell_follow(s);
    }

    fn current_session(&self) -> Option<Value> {
        let c = self.current.borrow().clone()?;
        self.sessions.borrow().get(&c).cloned()
    }

    fn show_shell(&self, on: bool) {
        let s = self.current_session();
        if on && s.is_none() {
            self.shell_toggle.set_active(false);
            return;
        }
        if self.shell_syncing.get() {
            // a session shown with its panel as it was: the session's own
            // focus stands, and the session follows in actions_for
            return;
        }
        // shown or hidden per session, kept across restarts
        if let Some(s) = &s {
            let n = s.get_str("name").unwrap_or_default().to_string();
            {
                let mut st = self.state.borrow_mut();
                if let Value::Array(opened) = st.entry("shell_open").or_insert(Value::Array(vec![])) {
                    let has = opened.iter().any(|x| x.as_str() == Some(&n));
                    if on && !has {
                        opened.push(Value::String(n));
                    } else if !on && has {
                        let i = opened.iter().position(|x| x.as_str() == Some(&n)).unwrap();
                        opened.remove(i);
                    }
                }
            }
            logic::save_state(&self.state.borrow());
        }
        self.shell_follow(s.as_ref());
        let cur = self.current.borrow().clone();
        if on {
            let view = cur.as_ref().and_then(|c| self.shells.borrow().get(c).cloned());
            if let Some(page) = view.and_then(|v| v.selected_page()) {
                if let Some(t) = self.shell_of(&page.child()) {
                    t.t.grab_focus();
                } else {
                    page.child().grab_focus();
                }
            }
        } else if let Some(t) = cur.and_then(|c| self.terms.borrow().get(&c).cloned()) {
            t.t.grab_focus();
        }
    }

    /// The panel shows the current session's shells (the first started the
    /// first time it's asked for), or nothing without a session.
    fn shell_follow(&self, s: Option<&Value>) {
        let on = self.shell_toggle.is_active() && s.is_some();
        self.shell_box.set_visible(on);
        if !on {
            self.shell_dot_update();
            return;
        }
        let s = s.unwrap();
        let view = self.shell_view(s);
        if view.n_pages() == 0 {
            self.shell_start(s);
        }
        self.shell_stack.set_visible_child(&view);
        self.set_shell_tab_view(Some(&view));
        if let Some(page) = view.selected_page() {
            page.set_needs_attention(false);
            if let Some(t) = self.shell_of(&page.child()) {
                if t.unread_error.replace(false) && !t.running.get() {
                    page.set_icon(None::<&gio::Icon>);
                }
            }
        }
        self.shell_dot_update();
        // its height, as you last dragged it; until it's placed, a position
        // GTK picks on showing it isn't one you chose
        self.shell_placed.set(false);
        glib::idle_add_local_once(weak!(self.me, a => a.shell_place()));
    }

    /// Switch the shared TabBar's TabView safely.
    ///
    /// Works around a libadwaita 1.10.0 use-after-free in `adw-tab-box.c`:
    /// `adw_tab_box_set_view` frees `TabInfo` structs without skipping/unreffing
    /// active appear animations, leaving a dangling `TabInfo*` attached to
    /// `AdwTabBox::unmap`. Unmapping the TabBar first skips and unrefs every
    /// animation while `TabInfo` is still alive.
    fn set_shell_tab_view(&self, view: Option<&adw::TabView>) {
        if self.shell_tabs.view().as_ref() == view {
            return;
        }
        let unmap = self.shell_tabs.is_mapped();
        if unmap {
            self.shell_tabs.set_visible(false);
        }
        self.shell_tabs.set_view(view);
        if unmap {
            self.shell_tabs.set_visible(true);
        }
    }

    fn shell_view(&self, s: &Value) -> adw::TabView {
        let n = s.get_str("name").unwrap_or_default().to_string();
        if let Some(v) = self.shells.borrow().get(&n) {
            return v.clone();
        }
        let view = adw::TabView::builder().vexpand(true).menu_model(&self.tab_menu_model).build();
        let me = self.me.clone();
        view.connect_setup_menu(move |v, page| {
            if let Some(a) = me.upgrade() {
                a.tab_menu_setup(v, page);
            }
        });
        let me = self.me.clone();
        view.connect_close_page(move |v, page| {
            if let Some(a) = me.upgrade() {
                a.shell_closing(v, page);
            }
            glib::Propagation::Stop
        });
        let me = self.me.clone();
        view.connect_selected_page_notify(move |v| {
            if let Some(a) = me.upgrade() {
                a.shell_selected(v)
            }
        });
        let (me, nn) = (self.me.clone(), n.clone());
        view.connect_page_detached(move |v, _, _| {
            if let Some(a) = me.upgrade() {
                a.shell_emptied(v, &nn)
            }
        });
        self.shells.borrow_mut().insert(n, view.clone());
        self.shell_stack.add_child(&view);
        view
    }

    /// Another shell for the session, in its own tab; the panel opens.
    /// When a shell tab is already open in this session, inherits its current folder.
    pub fn new_shell(&self) {
        let Some(s) = self.current_session() else { return };
        if !self.shell_toggle.is_sensitive() {
            return;
        }
        if !self.shell_toggle.is_active() {
            // opening the panel starts one when there's none: that's the new shell
            let before = self.shell_view(&s).n_pages();
            self.shell_toggle.set_active(true);
            if self.shell_view(&s).n_pages() > before {
                return;
            }
        }
        let inherit = self
            .current_shell_term()
            .map(|t| t.cwd.borrow().clone())
            .filter(|d| !d.is_empty());
        let t = self.shell_start_in(&s, inherit.as_deref());
        t.t.grab_focus();
    }

    fn current_shell_view(&self) -> Option<adw::TabView> {
        let cur = self.current.borrow().clone()?;
        self.shells.borrow().get(&cur).cloned()
    }

    fn current_shell_term(&self) -> Option<Rc<Term>> {
        let page = self.current_shell_view()?.selected_page()?;
        self.shell_of(&page.child())
    }

    /// Focus the active session's agent terminal without closing the shell panel.
    pub fn focus_agent(&self) {
        let cur = self.current.borrow().clone();
        if let Some(t) = cur.and_then(|c| self.terms.borrow().get(&c).cloned()) {
            if !t.dead.get() {
                t.t.grab_focus();
            }
        }
    }

    /// Focus the active shell tab, opening the shell panel first if hidden.
    pub fn focus_shell(&self) {
        if !self.shell_toggle.is_sensitive() {
            return;
        }
        if !self.shell_toggle.is_active() {
            self.shell_toggle.set_active(true);
            return;
        }
        if let Some(t) = self.current_shell_term() {
            t.t.grab_focus();
        }
    }

    /// Switch to the next (`delta > 0`) or previous (`delta < 0`) shell tab, wrapping around.
    pub fn shell_cycle_tab(&self, delta: i32) {
        let Some(view) = self.current_shell_view() else { return };
        let n = view.n_pages();
        if n <= 1 {
            return;
        }
        let cur = view.selected_page().map(|p| view.page_position(&p)).unwrap_or(0);
        let next = (cur + delta).rem_euclid(n);
        view.set_selected_page(&view.nth_page(next));
    }

    /// Close the currently selected shell tab (asking first if a command is running).
    pub fn shell_close_current(&self) {
        let Some(view) = self.current_shell_view() else { return };
        if let Some(page) = view.selected_page() {
            view.close_page(&page);
        }
    }

    fn set_shell_expanded(&self, on: bool) {
        if self.shell_expanded.get() == on {
            return;
        }
        self.shell_expanded.set(on);
        self.shell_expand.set_icon_name(if on { "go-down-symbolic" } else { "go-up-symbolic" });
        self.shell_expand.set_tooltip_text(Some(if on { "Restore shell height" } else { "Expand shell panel" }));
        if self.shell_box.is_visible() {
            self.shell_placed.set(false);
            self.shell_place();
        }
    }

    fn shell_place(&self) {
        let h = self.paned.height();
        if h > 0 {
            self.shell_paned_h.set(h);
            self.shell_placing.set(true);
            if self.shell_expanded.get() {
                let top = 120.max(h / 4);
                self.paned.set_position(top.min((h - 120).max(120)));
            } else {
                let want = self.state.borrow().get("shell_height").and_then(Value::as_i64).filter(|h| *h != 0).unwrap_or(220) as i32;
                self.paned.set_position(120.max(h - want.min(h - 120)));
            }
            self.shell_placing.set(false);
        }
        self.shell_placed.set(true);
    }

    fn shell_moved(&self) {
        if self.shell_placing.get() {
            return;
        }
        let h = self.paned.height();
        let prev_h = self.shell_paned_h.replace(h);
        if self.shell_placed.get() && self.shell_box.is_visible() && h > 0 && self.paned.position() > 0 {
            if self.shell_expanded.get() {
                // Window resize shifts position while expanded; only a manual drag
                // at constant paned height leaves expanded mode.
                if prev_h != h {
                    return;
                }
                self.shell_expanded.set(false);
                self.shell_expand.set_active(false);
                self.shell_expand.set_icon_name("go-up-symbolic");
                self.shell_expand.set_tooltip_text(Some("Expand shell panel"));
            }
            let v = 80.max(h - self.paned.position());
            self.state.borrow_mut().set("shell_height", Value::from(v as i64));
            if let Some(id) = self.shell_height_save.borrow_mut().take() {
                id.remove();
            }
            let me = self.me.clone();
            let id = glib::timeout_add_local_once(std::time::Duration::from_millis(300), move || {
                if let Some(a) = me.upgrade() {
                    *a.shell_height_save.borrow_mut() = None;
                    logic::save_state(&a.state.borrow());
                }
            });
            *self.shell_height_save.borrow_mut() = Some(id);
        }
    }

    /// A new shell in the session's tab view, selected: a login shell in the
    /// session's folder, or on its machine, there.
    pub fn shell_start(&self, s: &Value) -> Rc<Term> {
        self.shell_start_in(s, None)
    }

    pub fn shell_start_in(&self, s: &Value, cwd_override: Option<&str>) -> Rc<Term> {
        let view = self.shell_view(s);
        let (mut argv, mut cwd) = model::shell_argv(s);
        let initial_dir = if let Some(d) = cwd_override.filter(|d| !d.is_empty()) {
            if s.get_str_t("machine").is_some() {
                if let Some(i) = argv.iter().position(|a| a == "--dir") {
                    if i + 1 < argv.len() {
                        argv[i + 1] = d.to_string();
                    }
                } else {
                    argv.push("--dir".into());
                    argv.push(d.to_string());
                }
                d.to_string()
            } else if std::path::Path::new(d).is_dir() {
                cwd = d.to_string();
                d.to_string()
            } else {
                s.get_str("dir").unwrap_or_default().to_string()
            }
        } else {
            s.get_str("dir").unwrap_or_default().to_string()
        };
        let vt = vte4::Terminal::builder()
            .hexpand(true)
            .vexpand(true)
            .scroll_on_output(false)
            .scroll_on_keystroke(true)
            .audible_bell(false)
            .scrollback_lines(100_000)
            .build();
        let t = self.new_term(s.get_str("name").unwrap_or_default(), vt, true);
        *t.cwd.borrow_mut() = initial_dir;
        t.t.add_css_class("shell");
        self.term_keys(&t);
        // Ctrl+Scroll zooms shell terminals just like agent terminals.
        let zoom_scroll = gtk::EventControllerScroll::builder()
            .flags(gtk::EventControllerScrollFlags::VERTICAL)
            .propagation_phase(gtk::PropagationPhase::Capture)
            .build();
        let me = self.me.clone();
        zoom_scroll.connect_scroll(move |ctrl, _dx, dy| {
            if ctrl.current_event_state().contains(gdk::ModifierType::CONTROL_MASK) {
                if let Some(a) = me.upgrade() {
                    if dy != 0.0 {
                        a.zoom(if dy < 0.0 { 1 } else { -1 });
                    }
                }
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        t.t.add_controller(zoom_scroll);
        let (me, tt) = (self.me.clone(), Rc::downgrade(&t));
        t.t.connect_child_exited(move |_, status| {
            if let (Some(a), Some(t)) = (me.upgrade(), tt.upgrade()) {
                a.shell_exited(&t, status)
            }
        });
        let (me, tt) = (self.me.clone(), Rc::downgrade(&t));
        t.t.connect_termprop_changed(None, move |_, prop| {
            if let (Some(a), Some(t)) = (me.upgrade(), tt.upgrade()) {
                a.shell_prop(&t, prop)
            }
        });
        let (me, tt) = (self.me.clone(), Rc::downgrade(&t));
        t.t.connect_bell(move |_| {
            if let (Some(a), Some(t)) = (me.upgrade(), tt.upgrade()) {
                a.shell_attention(&t)
            }
        });
        let (me, tt) = (self.me.clone(), Rc::downgrade(&t));
        t.t.connect_contents_changed(move |_| {
            if let (Some(a), Some(t)) = (me.upgrade(), tt.upgrade()) {
                if !t.integrated.get() {
                    a.shell_attention(&t)
                }
            }
        });
        self.color(&t.t);
        let page = view.append(&t.container);
        *t.page.borrow_mut() = Some(page.clone());
        self.shell_update_page(&t);
        self.shell_terms.borrow_mut().push(t.clone());
        view.set_selected_page(&page);
        // not inside the agents' tmux, and not taken for an agent's pane
        let argv_r: Vec<&str> = argv.iter().map(String::as_str).collect();
        let tt = Rc::downgrade(&t);
        t.t.spawn_async(vte4::PtyFlags::DEFAULT, Some(&cwd), &argv_r, &model::SHELL_ENV, glib::SpawnFlags::SEARCH_PATH, || {}, -1, None::<&gio::Cancellable>, move |res| {
            match res {
                Ok(pid) => {
                    if let Some(t) = tt.upgrade() {
                        if pid.0 > 0 {
                            t.child_pid.set(pid.0);
                        }
                    }
                }
                Err(e) => {
                    if let Some(t) = tt.upgrade() {
                        t.dead.set(true);
                        let msg = format!("\r\nCould not start shell: {}\r\n", e.message());
                        t.t.feed(msg.as_bytes());
                    }
                }
            }
        });
        t
    }

    fn shell_of(&self, w: &gtk::Widget) -> Option<Rc<Term>> {
        self.shell_terms.borrow().iter().find(|t| &t.container == w || t.t.upcast_ref::<gtk::Widget>() == w).cloned()
    }

    fn shell_is_shown(&self, t: &Rc<Term>) -> bool {
        let view = self.shells.borrow().get(&t.name).cloned();
        let page = t.page.borrow().clone();
        self.shell_box.is_visible()
            && self.current.borrow().as_deref() == Some(&t.name)
            && view.as_ref().is_some_and(|v| v.selected_page() == page)
    }

    pub fn shell_update_page(&self, t: &Rc<Term>) {
        let Some(page) = t.page.borrow().clone() else { return };
        let title = t.t.termprop_string("xterm.title").0.map(|s| s.to_string()).unwrap_or_default();
        let cwd = t.cwd.borrow().clone();
        let custom = t.custom_title.borrow().clone();
        let running = t.running.get();
        let last_exit = t.last_exit.get();
        page.set_title(&logic::shell_tab_label(custom.as_deref(), &title, &cwd));
        page.set_tooltip(&logic::shell_tab_tooltip(custom.as_deref(), &title, &cwd, running, last_exit));
        if running {
            page.set_icon(Some(&gio::ThemedIcon::new("media-playback-start-symbolic")));
        } else if t.unread_error.get() {
            page.set_icon(Some(&gio::ThemedIcon::new("dialog-error-symbolic")));
        } else {
            page.set_icon(None::<&gio::Icon>);
        }
    }

    /// The tab says where the shell is (or the title it sets); a command
    /// that finishes while you can't see it marks the tab and the button.
    fn shell_prop(&self, t: &Rc<Term>, prop: &str) {
        if prop.starts_with("vte.progress.") {
            term::update_progress(&t.progress, &t.t);
            return;
        }
        match prop {
            "vte.cwd" => {
                let path = termprop_uri_path(&t.t, prop);
                if !path.is_empty() {
                    *t.cwd.borrow_mut() = path;
                }
            }
            // the shell says when commands start and end: only an end counts
            // for the dot; a start without a prompt since is a command running
            "vte.shell.preexec" => {
                t.integrated.set(true);
                t.running.set(true);
                t.last_exit.set(None);
                t.unread_error.set(false);
                self.shell_update_page(t);
                return;
            }
            "vte.shell.precmd" => {
                t.integrated.set(true);
                t.running.set(false);
                self.shell_update_page(t);
                return;
            }
            "vte.shell.postexec" => {
                t.integrated.set(true);
                t.running.set(false);
                let code = t.t.termprop_int("vte.shell.postexec");
                t.last_exit.set(code);
                t.unread_error.set(code.is_some_and(|c| c != 0) && !self.shell_is_shown(t));
                self.shell_attention(t);
                self.shell_update_page(t);
                return;
            }
            _ => {}
        }
        self.shell_update_page(t);
    }

    /// A shell you can't see did something worth a look: its tab, and the
    /// header's button while the panel is hidden.
    pub fn shell_attention(&self, t: &Rc<Term>) {
        if self.shell_is_shown(t) || t.dead.get() {
            return;
        }
        if let Some(p) = t.page.borrow().clone() {
            p.set_needs_attention(true);
        }
        self.shell_dot_update();
    }

    pub fn shell_dot_update(&self) {
        let cur = self.current.borrow().clone();
        let view = cur.and_then(|c| self.shells.borrow().get(&c).cloned());
        let hidden = view.is_some() && !self.shell_box.is_visible();
        let any = view.is_some_and(|v| (0..v.n_pages()).any(|k| v.nth_page(k).needs_attention()));
        self.shell_dot.set_visible(hidden && any);
    }

    fn shell_selected(&self, view: &adw::TabView) {
        let mut focus_term: Option<Rc<Term>> = None;
        let visible_here = self.shell_box.is_visible() && self.current_shell_view().as_ref() == Some(view);
        if let Some(page) = view.selected_page() {
            page.set_needs_attention(false);
            if let Some(t) = self.shell_of(&page.child()) {
                if visible_here && t.unread_error.replace(false) && !t.running.get() {
                    page.set_icon(None::<&gio::Icon>);
                }
                if visible_here && !self.shell_syncing.get() && !t.find.revealer.reveals_child() {
                    focus_term = Some(t);
                }
            }
        }
        self.shell_dot_update();
        if let Some(t) = focus_term {
            let tt = Rc::downgrade(&t);
            glib::idle_add_local_once(move || {
                if let Some(t) = tt.upgrade() {
                    if t.t.is_mapped() && !t.find.revealer.reveals_child() {
                        t.t.grab_focus();
                    }
                }
            });
        }
    }

    pub fn tab_menu_setup(&self, view: &adw::TabView, page: Option<&adw::TabPage>) {
        *self.tab_menu_page.borrow_mut() = page.map(|p| (view.clone(), p.clone()));
        let set = |name: &str, on: bool| {
            if let Some(a) = self.tab_menu_actions.lookup_action(name).and_downcast::<gio::SimpleAction>() {
                a.set_enabled(on);
            }
        };
        let Some(page) = page else {
            for a in ["rename", "duplicate", "open-folder", "move-left", "move-right", "close-others", "close"] {
                set(a, false);
            }
            return;
        };
        let pos = view.page_position(page);
        let n = view.n_pages();
        let local_dir = self.shell_of(&page.child()).is_some_and(|t| {
            let remote = self.sessions.borrow().get(&t.name).and_then(|s| s.get_str_t("machine")).is_some();
            !remote && std::path::Path::new(t.cwd.borrow().as_str()).is_dir()
        });
        set("rename", true);
        set("duplicate", true);
        set("open-folder", local_dir);
        set("move-left", pos > 0);
        set("move-right", pos + 1 < n);
        set("close-others", n > 1);
        set("close", true);
    }

    fn tab_menu_rename(&self) {
        let Some((_, page)) = self.tab_menu_page.borrow().clone() else { return };
        let Some(t) = self.shell_of(&page.child()) else { return };
        let entry = gtk::Entry::builder()
            .text(page.title())
            .placeholder_text("Leave blank for automatic name")
            .activates_default(true)
            .build();
        let d = adw::AlertDialog::builder()
            .heading("Rename tab")
            .body("Enter a label for this shell tab, or clear it to follow the folder again.")
            .extra_child(&entry)
            .build();
        d.add_response("cancel", "Cancel");
        d.add_response("rename", "Rename");
        d.set_response_appearance("rename", adw::ResponseAppearance::Suggested);
        d.set_default_response(Some("rename"));
        d.set_close_response("cancel");
        let (me, tt, ent) = (self.me.clone(), Rc::downgrade(&t), entry.clone());
        d.connect_response(None, move |_, r| {
            if r != "rename" {
                return;
            }
            if let (Some(a), Some(t)) = (me.upgrade(), tt.upgrade()) {
                let raw = ent.text().trim().to_string();
                *t.custom_title.borrow_mut() = (!raw.is_empty()).then_some(raw);
                a.shell_update_page(&t);
                t.t.grab_focus();
            }
        });
        d.present(Some(&self.window));
        let ent_f = entry.clone();
        glib::idle_add_local_once(move || {
            ent_f.grab_focus();
            ent_f.select_region(0, -1);
        });
    }

    fn tab_menu_duplicate(&self) {
        let Some((_, page)) = self.tab_menu_page.borrow().clone() else { return };
        let Some(t) = self.shell_of(&page.child()) else { return };
        let Some(s) = self.sessions.borrow().get(&t.name).cloned() else { return };
        let cwd = t.cwd.borrow().clone();
        let created = self.shell_start_in(&s, (!cwd.is_empty()).then_some(cwd.as_str()));
        created.t.grab_focus();
    }

    fn tab_menu_open_folder(&self) {
        let Some((_, page)) = self.tab_menu_page.borrow().clone() else { return };
        let Some(t) = self.shell_of(&page.child()) else { return };
        let cwd = t.cwd.borrow().clone();
        if std::path::Path::new(&cwd).is_dir() {
            let file = gio::File::for_path(&cwd);
            gtk::FileLauncher::new(Some(&file)).launch(Some(&self.window), None::<&gio::Cancellable>, |_| {});
        }
    }

    fn tab_menu_move(&self, delta: i32) {
        let Some((view, page)) = self.tab_menu_page.borrow().clone() else { return };
        if delta < 0 {
            view.reorder_backward(&page);
        } else {
            view.reorder_forward(&page);
        }
    }

    fn tab_menu_close_others(&self) {
        let Some((view, keep)) = self.tab_menu_page.borrow().clone() else { return };
        let others: Vec<adw::TabPage> = (0..view.n_pages())
            .rev()
            .map(|k| view.nth_page(k))
            .filter(|p| p != &keep)
            .collect();
        let mut busy: Vec<(adw::TabPage, Option<Rc<Term>>)> = Vec::new();
        for p in others {
            let (t, what) = self.shell_busy_what(&p);
            if what.is_empty() {
                view.close_page(&p);
            } else {
                busy.push((p, t));
            }
        }
        if busy.len() == 1 {
            view.close_page(&busy[0].0);
        } else if busy.len() > 1 {
            let n = busy.len();
            let d = adw::AlertDialog::builder()
                .heading(format!("Close {n} running shells?"))
                .body("Commands are still running in those tabs. Closing them ends those commands.")
                .build();
            d.add_response("cancel", "Cancel");
            d.add_response("close", "Close Shells");
            d.set_response_appearance("close", adw::ResponseAppearance::Destructive);
            d.set_default_response(Some("cancel"));
            d.set_close_response("cancel");
            let v = view.clone();
            d.connect_response(None, move |_, r| {
                if r != "close" {
                    return;
                }
                for (p, t) in &busy {
                    if let Some(t) = t {
                        t.dead.set(true);
                        model::shell_end(t.child_pid.get());
                    }
                    v.close_page(p);
                }
            });
            d.present(Some(&self.window));
        }
    }

    fn tab_menu_close(&self) {
        let Some((view, page)) = self.tab_menu_page.borrow().clone() else { return };
        view.close_page(&page);
    }

    fn shell_busy_what(&self, page: &adw::TabPage) -> (Option<Rc<Term>>, String) {
        let t = self.shell_of(&page.child());
        let what = t
            .as_ref()
            .map(|t| {
                use std::os::fd::AsRawFd;
                let fd = t.t.pty().map(|p| p.fd().as_raw_fd());
                model::shell_busy(t.dead.get(), t.child_pid.get(), fd, t.running.get())
            })
            .unwrap_or_default();
        (t, what)
    }

    fn shell_ask_close(&self, what: &str, done: Box<dyn Fn(bool)>) {
        let d = adw::AlertDialog::builder().heading("Close this shell?").body(model::shell_close_body(what)).build();
        d.add_response("cancel", "Cancel");
        d.add_response("close", "Close Shell");
        d.set_response_appearance("close", adw::ResponseAppearance::Destructive);
        d.set_default_response(Some("cancel"));
        d.set_close_response("cancel");
        d.connect_response(None, move |_, r| done(r == "close"));
        d.present(Some(&self.window));
    }

    /// A tab closed: its shell ends with it. If it's running something,
    /// you're asked first, and Cancel keeps the tab and what runs in it.
    fn shell_closing(&self, view: &adw::TabView, page: &adw::TabPage) {
        let (t, what) = self.shell_busy_what(page);
        if !what.is_empty() {
            let (v, p, tt) = (view.clone(), page.clone(), t.clone());
            self.shell_ask_close(
                &what,
                Box::new(move |close| {
                    if close {
                        if let Some(t) = &tt {
                            t.dead.set(true);
                            model::shell_end(t.child_pid.get());
                        }
                    }
                    v.close_page_finish(&p, close);
                }),
            );
            return;
        }
        if let Some(t) = &t {
            t.dead.set(true);
            model::shell_end(t.child_pid.get());
        }
        view.close_page_finish(page, true);
    }

    /// The last tab gone: the panel hides; the next open starts a shell.
    fn shell_emptied(&self, view: &adw::TabView, name: &str) {
        let page_children: Vec<gtk::Widget> = (0..view.n_pages()).map(|k| view.nth_page(k).child()).collect();
        self.shell_terms.borrow_mut().retain(|t| t.name != name || page_children.contains(&t.container));
        if view.n_pages() == 0 && self.current.borrow().as_deref() == Some(name) && self.shell_toggle.is_active() {
            self.shell_toggle.set_active(false);
        }
    }

    /// exit in a shell closes its tab.
    fn shell_exited(&self, term: &Rc<Term>, status: i32) {
        let unexpected = !term.dead.get() && status != 0 && monotonic() - term.made < 2.0;
        term.dead.set(true);
        if unexpected {
            self.toast("Shell exited before starting", None);
        }
        let view = self.shells.borrow().get(&term.name).cloned();
        let page = term.page.borrow().clone();
        if let (Some(v), Some(p)) = (view, page) {
            if v.page(&term.container) == p {
                v.close_page(&p);
            }
        }
    }

    /// Archiving a session ends its shells cleanly without orphaned close dialogs.
    pub fn shell_close(&self, name: &str) {
        {
            let mut st = self.state.borrow_mut();
            if let Some(Value::Array(l)) = st.get_mut("shell_open") {
                if let Some(i) = l.iter().position(|x| x.as_str() == Some(name)) {
                    l.remove(i);
                }
            }
        }
        logic::save_state(&self.state.borrow());
        let to_end: Vec<Rc<Term>> = self.shell_terms.borrow().iter().filter(|t| t.name == name).cloned().collect();
        for t in to_end {
            t.dead.set(true);
            model::shell_end(t.child_pid.get());
        }
        self.shell_terms.borrow_mut().retain(|t| t.name != name);
        if let Some(view) = self.shells.borrow_mut().remove(name) {
            if self.shell_tabs.view().as_ref() == Some(&view) {
                self.set_shell_tab_view(None);
            }
            if self.tab_menu_page.borrow().as_ref().is_some_and(|(v, _)| v == &view) {
                *self.tab_menu_page.borrow_mut() = None;
            }
            self.shell_stack.remove(&view);
        }
        self.shell_dot_update();
    }

    pub fn open_in_terminal(&self, name: Option<&str>) {
        let n = name.map(String::from).or_else(|| self.current.borrow().clone());
        let Some(s) = n.and_then(|n| self.sessions.borrow().get(&n).cloned()) else { return };
        let mut argv = vec!["ptyxis".to_string(), "-s".into(), "--new-window".into(), "--".into()];
        argv.extend(self.agent_argv(&["attach".into(), s.get_str("name").unwrap_or_default().to_string()]));
        let os: Vec<&std::ffi::OsStr> = argv.iter().map(std::ffi::OsStr::new).collect();
        if let Err(e) = gio::Subprocess::newv(&os, gio::SubprocessFlags::NONE) {
            self.alert("Could not open a terminal", e.message());
        }
    }

    pub fn toast(&self, title: &str, undo: Option<Box<dyn Fn()>>) {
        // titles and errors come from agents and other machines: text, not markup
        let t = adw::Toast::builder().title(glib::markup_escape_text(title)).timeout(5).build();
        if let Some(u) = undo {
            t.set_button_label(Some("Undo"));
            t.connect_button_clicked(move |_| u());
        }
        self.toasts.add_toast(t);
    }

    pub fn confirm(&self, heading: &str, body: &str, action: &str, label: &str, then: Box<dyn Fn()>, destructive: bool) {
        let d = adw::AlertDialog::builder().heading(heading).body(body).build();
        d.add_response("cancel", "Cancel");
        d.add_response(action, label);
        d.set_response_appearance(action, if destructive { adw::ResponseAppearance::Destructive } else { adw::ResponseAppearance::Suggested });
        d.set_default_response(Some(action));
        d.set_close_response("cancel");
        let a = action.to_string();
        d.connect_response(None, move |_, r| {
            if r == a {
                then()
            }
        });
        d.present(Some(&self.window));
    }

    pub fn alert(&self, heading: &str, body: &str) {
        let d = adw::AlertDialog::builder().heading(heading).body(body).build();
        d.add_response("close", "Close");
        d.present(Some(&self.window));
    }

    fn cmd(&self, failure: &'static str, args: Vec<String>, then: Option<Box<dyn Fn(bool, &str)>>) {
        let me = self.me.clone();
        run(&self.agent_argv(&args), move |ok, out| {
            let Some(a) = me.upgrade() else { return };
            if !ok {
                a.alert(failure, text::last_chars((&out).trim(), 600));
            }
            if let Some(t) = then {
                t(ok, &out);
            }
            a.refresh();
        });
    }

    /// Its machine isn't answering: say so, rather than wait out ssh.
    fn unreachable(&self, s: &Value) -> bool {
        if s.get_str_t("offline").is_some() {
            self.toast(&session_status(s, Agents::now(), false), None);
            return true;
        }
        false
    }

    pub fn stop_session(&self, name: Option<&str>) {
        let n = name.map(String::from).or_else(|| self.current.borrow().clone());
        let Some(s) = n.and_then(|n| self.sessions.borrow().get(&n).cloned()) else { return };
        if s.get_str("state") == Some("ended") || self.unreachable(&s) {
            return;
        }
        let me = self.me.clone();
        let title = session_title(&s);
        self.cmd(
            "Could not stop the session",
            vec!["sessions".into(), "--kill".into(), s.get_str("name").unwrap_or_default().to_string()],
            Some(Box::new(move |ok, _| {
                if ok {
                    if let Some(a) = me.upgrade() {
                        a.toast(&format!("Stopped {title}"), None)
                    }
                }
            })),
        );
    }

    pub fn archive(&self, name: &str) {
        let Some(s) = self.sessions.borrow().get(name).cloned() else { return };
        if self.unreachable(&s) {
            return;
        }
        let title = session_title(&s);
        let (me, n) = (self.me.clone(), name.to_string());
        self.cmd(
            "Could not archive the session",
            vec!["sessions".into(), "--archive".into(), name.into()],
            Some(Box::new(move |ok, _| {
                let Some(a) = me.upgrade() else { return };
                if !ok {
                    return;
                }
                let t = a.terms.borrow_mut().remove(&n);
                if let Some(t) = t {
                    a.term_stack.remove(&t.container);
                }
                a.shell_close(&n);
                if a.current.borrow().as_deref() == Some(&n) {
                    a.clear_current();
                }
                a.unseen.borrow_mut().remove(&n);
                a.remember(&[]);
                let left = a.disk.session_bytes(&n);
                let days = a.tidy_days();
                let extra = if left >= 100_000_000.0 && days != 0 {
                    format!(" · its {} of scratch goes in {days} days", human_bytes(Some(&Value::from(left))))
                } else {
                    String::new()
                };
                let (me2, n2) = (a.me.clone(), n.clone());
                a.toast(
                    &format!("Archived {title}{extra}"),
                    Some(Box::new(move || {
                        if let Some(a) = me2.upgrade() {
                            a.unarchive(&n2)
                        }
                    })),
                );
            })),
        );
    }

    pub fn unarchive(&self, name: &str) {
        self.cmd("Could not bring the session back", vec!["sessions".into(), "--unarchive".into(), name.into()], None);
    }

    pub fn delete(&self, name: &str) {
        glib::timeout_add_seconds_local_once(2, {
            let me = self.me.clone();
            move || {
                if let Some(a) = me.upgrade() {
                    a.disk.refresh()
                }
            }
        });
        let me = self.me.clone();
        self.cmd(
            "Could not delete the session",
            vec!["sessions".into(), "--forget".into(), name.into(), "--json".into()],
            Some(Box::new(move |ok, out| {
                if !ok {
                    return;
                }
                let last = ((out).trim()).lines().next_back().unwrap_or("").to_string();
                if let (Some((h, b)), Some(a)) = (forget_left(pulsar_gui::json::from_str::<Value>(&last).ok().as_ref()), me.upgrade()) {
                    a.alert(&h, &b);
                }
            })),
        );
    }

    pub fn rename(&self, name: Option<&str>) {
        let n = name.map(String::from).or_else(|| self.current.borrow().clone());
        let Some(n) = n else { return };
        let Some(s) = self.sessions.borrow().get(&n).cloned() else { return };
        if self.unreachable(&s) {
            return;
        }
        let d = adw::AlertDialog::builder().heading("Rename session").build();
        let entry = gtk::Entry::builder().text(session_title(&s)).activates_default(true).build();
        d.set_extra_child(Some(&entry));
        d.add_response("cancel", "Cancel");
        d.add_response("rename", "Rename");
        d.set_response_appearance("rename", adw::ResponseAppearance::Suggested);
        d.set_default_response(Some("rename"));
        d.set_close_response("cancel");
        let me = self.me.clone();
        d.connect_response(None, move |_, r| {
            if r != "rename" {
                return;
            }
            if let Some(a) = me.upgrade() {
                let text = entry.text().to_string();
                let t = ((&text).trim().trim_start_matches('-')).trim().to_string();
                a.cmd("Could not rename the session", vec!["sessions".into(), "--title".into(), n.clone(), t], None);
            }
        });
        d.present(Some(&self.window));
    }

    /// What would change first, from the CLI itself; then do it, with a way
    /// back. A working session stops first, so its agent can't write
    /// mid-undo. The session is the one on screen when asked.
    pub fn undo(&self, to: Option<i64>, stopped: bool, name: Option<String>) {
        let Some(name) = name.or_else(|| self.current.borrow().clone()) else { return };
        let Some(s) = self.sessions.borrow().get(&name).cloned() else { return };
        if s.get_str("state") != Some("ended") && !stopped {
            let (me, n, to2) = (self.me.clone(), name.clone(), to.clone());
            self.confirm(
                &format!("Stop {} and go back?", session_title(&s)),
                "Its agent stops first, so it can't write while the files go back. Continue starts it again afterwards.",
                "stop",
                "Stop and Go Back",
                Box::new(move || {
                    let Some(a) = me.upgrade() else { return };
                    let (me2, n2, to3) = (me.clone(), n.clone(), to2.clone());
                    a.cmd(
                        "Could not stop the session",
                        vec!["sessions".into(), "--kill".into(), n.clone()],
                        Some(Box::new(move |ok, _| {
                            if ok {
                                if let Some(a) = me2.upgrade() {
                                    a.undo(to3.clone(), true, Some(n2.clone()))
                                }
                            }
                        })),
                    );
                }),
                false,
            );
            return;
        }
        let extra: Vec<String> = match to.filter(|n| *n != 0) {
            Some(n) => vec!["--to".into(), n.to_string()],
            None => vec![],
        };
        let mut dry = vec!["undo".to_string(), name.clone()];
        dry.extend(extra.clone());
        dry.push("--dry-run".into());
        let (me, title) = (self.me.clone(), session_title(&s));
        run(&self.agent_argv(&dry), move |ok, out| {
            let Some(a) = me.upgrade() else { return };
            let text = (&out).trim().to_string();
            if !ok || text.starts_with("nothing to do") {
                a.alert(if ok { "Nothing to undo" } else { "Could not go back" }, text::last_chars(&text, 600));
                return;
            }
            let (me2, n2, ex2) = (a.me.clone(), name.clone(), extra.clone());
            a.confirm(
                &format!("Go back in {title}?"),
                text::last_chars(&text, 1200),
                "undo",
                "Go Back",
                Box::new(move || {
                    let Some(a) = me2.upgrade() else { return };
                    let mut argv = vec!["undo".to_string(), n2.clone()];
                    argv.extend(ex2.clone());
                    argv.push("--yes".into());
                    let (me3, n3) = (me2.clone(), n2.clone());
                    run(&a.agent_argv(&argv), move |ok, out| {
                        let Some(a) = me3.upgrade() else { return };
                        a.refresh();
                        a.rail.reload();
                        if !ok {
                            a.alert("Could not go back", text::last_chars((&out).trim(), 600));
                            return;
                        }
                        let (me4, n4) = (me3.clone(), n3.clone());
                        a.toast(
                            "Reverted session files",
                            Some(Box::new(move || {
                                let Some(a) = me4.upgrade() else { return };
                                let me5 = me4.clone();
                                a.cmd(
                                    "Could not redo",
                                    vec!["undo".into(), n4.clone(), "--redo".into(), "--yes".into()],
                                    Some(Box::new(move |_, _| {
                                        if let Some(a) = me5.upgrade() {
                                            a.rail.reload()
                                        }
                                    })),
                                );
                            })),
                        );
                    });
                }),
                true,
            );
        });
    }

    /// One file back as it was where the Changes tab compares from: the
    /// session's start, before the agent's last turn, or the last commit.
    pub fn revert_file(&self, path: &str, scope: Vec<String>) {
        let Some(name) = self.current.borrow().clone() else { return };
        let argv = model::revert_args(&name, path, &scope);
        let (me, p) = (self.me.clone(), path.to_string());
        run(&self.agent_argv(&argv), move |ok, out| {
            let Some(a) = me.upgrade() else { return };
            a.rail.reload();
            if !ok {
                a.alert("Could not revert the file", text::last_chars((&out).trim(), 600));
                return;
            }
            let (me2, n2) = (a.me.clone(), name.clone());
            a.toast(
                &format!("Reverted {}", std::path::Path::new(&p).file_name().and_then(|n| n.to_str()).unwrap_or("")),
                Some(Box::new(move || {
                    let Some(a) = me2.upgrade() else { return };
                    let me3 = me2.clone();
                    a.cmd(
                        "Could not redo",
                        vec!["undo".into(), n2.clone(), "--redo".into(), "--yes".into()],
                        Some(Box::new(move |_, _| {
                            if let Some(a) = me3.upgrade() {
                                a.rail.reload()
                            }
                        })),
                    );
                })),
            );
        });
    }

    /// A comment on a diff line, typed into the agent's own prompt as
    /// path:line: text, not sent: the agent's prompt is the one place to
    /// type, and Enter there sends it with whatever else is said.
    pub fn add_comment(&self, path: &str, line: i64, text: &str) -> bool {
        let cur = self.current.borrow().clone();
        let Some(t) = cur.and_then(|c| self.terms.borrow().get(&c).cloned()) else { return false };
        if t.dead.get() || (text).trim().is_empty() {
            return false;
        }
        t.t.paste_text(&comment_line(path, line, text));
        t.t.grab_focus();
        true
    }

    // ---- the inbox's actions: a message is passed on only by your hand ----
    /// Messages to session `key`, labelled as the agent reads them, into the
    /// prompt of `into` (default: that session), unsent: your Enter there
    /// sends them. It goes to that session first; taking them marks them
    /// read. Only into a prompt that takes a paste as one (the CLI's --paste
    /// checks the pane), and once its terminal is attached: before that a
    /// paste reaches it as keys, each line end an Enter.
    pub fn paste_messages(&self, key: &str, ids: Vec<String>, into: Option<String>) {
        let into = into.unwrap_or_else(|| key.to_string());
        let Some(s) = self.sessions.borrow().get(&into).cloned() else { return };
        if ids.is_empty() {
            return;
        }
        if s.get_str("state") == Some("ended") || s.get_str_t("offline").is_some() {
            self.toast(&format!("Start {} first (Continue), then paste", session_title(&s)), None);
            return;
        }
        // one paste at a time into a session: a second click waits for none
        if self.pasting.borrow().contains(&into) {
            return;
        }
        self.pasting.borrow_mut().insert(into.clone());
        let was_unread = self.inbox.unread_ids(&ids);
        if self.current.borrow().as_deref() != Some(&into) {
            self.show_session(&into, false);
        }
        let deadline = monotonic() + 6.0;
        let (me, key, real) = (self.me.clone(), key.to_string(), s.get_str_t("real_name").map(str::to_string).unwrap_or(into.clone()));
        glib::timeout_add_local(std::time::Duration::from_millis(150), move || {
            let Some(a) = me.upgrade() else { return glib::ControlFlow::Break };
            let t = a.terms.borrow().get(&into).cloned();
            if a.current.borrow().as_deref() != Some(&into) {
                a.pasting.borrow_mut().remove(&into);
                return glib::ControlFlow::Break;
            }
            let ready = t.as_ref().is_some_and(|t| !t.dead.get() && t.sized.get() && monotonic() - t.made >= 1.2);
            if !ready {
                if monotonic() < deadline {
                    return glib::ControlFlow::Continue;
                }
                a.pasting.borrow_mut().remove(&into);
                a.toast("The session terminal didn't open. Nothing was pasted.", None);
                return glib::ControlFlow::Break;
            }
            let argv = model::take_argv(&key, &ids, &["--paste".into(), real.clone()]);
            let (me2, into2, key2, was) = (me.clone(), into.clone(), key.clone(), was_unread.clone());
            run(&argv, move |ok, out| {
                let Some(a) = me2.upgrade() else { return };
                a.pasting.borrow_mut().remove(&into2);
                let t = a.terms.borrow().get(&into2).cloned();
                if !ok || (&out).trim().is_empty() {
                    a.alert("Nothing was pasted", text::last_chars((&out).trim(), 600));
                    return;
                }
                let gone = a.current.borrow().as_deref() != Some(&into2) || t.as_ref().is_none_or(|t| t.dead.get());
                if gone {
                    // taken but not pasted: the ones that waited wait again
                    if !was.is_empty() {
                        let (_, machine) = model::message_home(&key2);
                        let mut args = Vec::new();
                        for i in &was {
                            args.push("--set-unread".to_string());
                            args.push(i.clone());
                        }
                        let me3 = a.me.clone();
                        run(&model::inbox_cmd(machine.as_deref(), &args), move |_, _| {
                            if let Some(a) = me3.upgrade() {
                                a.passed()
                            }
                        });
                    }
                    a.alert("The session terminal closed", "The messages were not pasted.");
                    return;
                }
                let t = t.unwrap();
                t.t.paste_text(&logic::paste_safe(&out));
                t.t.grab_focus();
                a.passed();
            });
            glib::ControlFlow::Break
        });
    }

    /// Messages to session `key` on the clipboard, labelled as the agent
    /// reads them; marked read.
    pub fn copy_messages(&self, key: &str, ids: &[String]) {
        if ids.is_empty() {
            return;
        }
        let (me, n) = (self.me.clone(), ids.len());
        run(&model::take_argv(key, ids, &[]), move |ok, out| {
            let Some(a) = me.upgrade() else { return };
            if !ok || (&out).trim().is_empty() {
                a.alert("Could not copy the messages", text::last_chars((&out).trim(), 600));
                return;
            }
            a.window.clipboard().set_text(&logic::paste_safe(&out));
            a.toast(&format!("Copied {n} message{}", if n != 1 { "s" } else { "" }), None);
            a.passed();
        });
    }

    /// Run each command; once every one has answered, the inbox and the list
    /// again, and one alert for those that failed.
    fn all_then(&self, cmds: Vec<Vec<String>>, what: &'static str) {
        let left = Rc::new(Cell::new(cmds.len()));
        let failed: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(vec![]));
        if cmds.is_empty() {
            self.passed();
        }
        for c in cmds {
            let (me, left, failed) = (self.me.clone(), left.clone(), failed.clone());
            run(&c, move |ok, out| {
                if !ok {
                    let t = text::last_chars((&out).trim(), 300);
                    failed.borrow_mut().push(if t.is_empty() { "no answer".into() } else { t.to_string() });
                }
                left.set(left.get() - 1);
                if left.get() == 0 {
                    if let Some(a) = me.upgrade() {
                        a.passed();
                        if !failed.borrow().is_empty() {
                            a.alert(what, text::last_chars(&failed.borrow().join("\n"), 600));
                        }
                    }
                }
            });
        }
    }

    /// --set-read, --set-unread, --delete or --restore for ids, grouped by
    /// the machine they live on.
    pub fn inbox_change(&self, op: &str, by_machine: Vec<(Option<String>, Vec<String>)>) {
        let cmds = by_machine
            .into_iter()
            .filter(|(_, ids)| !ids.is_empty())
            .map(|(m, ids)| {
                let args: Vec<String> = ids.iter().flat_map(|i| [op.to_string(), i.clone()]).collect();
                model::inbox_cmd(m.as_deref(), &args)
            })
            .collect();
        self.all_then(cmds, "Could not update the messages");
    }

    /// Trash emptied for good, on each machine with messages in it, once you
    /// say so.
    pub fn empty_trash(&self, machines: Vec<Option<String>>, count: usize) {
        let d = adw::AlertDialog::builder()
            .heading(format!("Delete {count} message{} for good?", if count != 1 { "s" } else { "" }))
            .body("Messages in the Trash can't be restored after this.")
            .build();
        d.add_response("cancel", "Cancel");
        d.add_response("empty", "Empty Trash");
        d.set_response_appearance("empty", adw::ResponseAppearance::Destructive);
        d.set_default_response(Some("cancel"));
        d.set_close_response("cancel");
        let me = self.me.clone();
        d.connect_response(None, move |_, r| {
            if r == "empty" {
                if let Some(a) = me.upgrade() {
                    let cmds = machines.iter().map(|m| model::inbox_cmd(m.as_deref(), &["--empty-trash".into()])).collect();
                    a.all_then(cmds, "Could not empty the Trash");
                }
            }
        });
        d.present(Some(&self.window));
    }

    fn passed(&self) {
        self.inbox.reload();
        self.refresh();
    }

    pub fn new_session(&self) {
        // a project here: another machine's folder isn't one to start in
        let cur = self.current_session().unwrap_or(Value::Object(Dict::new()));
        let project = if cur.get_str_t("machine").is_none() { Some(session_project(&cur)).filter(|p| !p.is_empty()) } else { None };
        self.new_session_in(project);
    }

    pub fn new_session_in(&self, project: Option<String>) {
        self.asked_home.set(true);
        self.clear_current();
        self.list.unselect_all();
        self.launcher.show(project);
        self.split.set_show_content(true);
    }

    pub fn started(&self, name: &str, agent: &str, title: Option<&str>, argv: Vec<String>) {
        *self.current.borrow_mut() = Some(name.to_string());
        *self.pending.borrow_mut() = Some(name.to_string());
        self.title.set_title(title.unwrap_or(name));
        self.title.set_subtitle(&pulsar_gui::agent_or(Some(&Value::from(agent)), agent));
        let stub = pulsar_gui::json::json!({"name": name, "agent": agent, "state": "running", "title": title.map(Value::from).unwrap_or(Value::Null)});
        self.actions_for(Some(&stub));
        self.banner.set_revealed(false);
        self.rail.set_session(&stub);
        self.spawn(name, argv);
        self.remember(&[("last", Value::from(name))]);
        self.split.set_show_content(true);
        glib::timeout_add_seconds_local_once(2, weak!(self.me, a => a.refresh()));
    }

    pub fn _when(ts: Option<&Value>) -> Option<String> {
        when(ts, Agents::now())
    }
}

/// A command started and not waited for, found on PATH
pub fn spawn_async(argv: &[String]) {
    let a: Vec<&std::path::Path> = argv.iter().map(std::path::Path::new).collect();
    // the app's own environment, as a NULL envp gives the child
    let env = glib::environ();
    let env: Vec<&std::path::Path> = env.iter().map(std::path::Path::new).collect();
    let _ = glib::spawn_async(None::<&std::path::Path>, &a, &env, glib::SpawnFlags::SEARCH_PATH, None);
}

/// The same, its output to /dev/null
pub fn spawn_async_quiet(argv: &[String]) {
    let a: Vec<&std::path::Path> = argv.iter().map(std::path::Path::new).collect();
    let env = glib::environ();
    let env: Vec<&std::path::Path> = env.iter().map(std::path::Path::new).collect();
    let _ = glib::spawn_async(
        None::<&std::path::Path>,
        &a,
        &env,
        glib::SpawnFlags::SEARCH_PATH | glib::SpawnFlags::STDOUT_TO_DEV_NULL | glib::SpawnFlags::STDERR_TO_DEV_NULL,
        None,
    );
}

/// A URI termprop as a local path, "" without one
fn termprop_uri_path(t: &vte4::Terminal, prop: &str) -> String {
    use glib::translate::*;
    let c = std::ffi::CString::new(prop).unwrap();
    let uri: Option<glib::Uri> = unsafe { from_glib_full(vte4::ffi::vte_terminal_ref_termprop_uri(t.to_glib_none().0, c.as_ptr())) };
    let Some(uri) = uri else { return String::new() };
    glib::filename_from_uri(&uri.to_str()).map(|(p, _)| p.to_string_lossy().into_owned()).unwrap_or_default()
}
