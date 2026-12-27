//! tests/agents-app.bats' cases that drove the window's widgets, by name:
//! the diff view and its comments, the Changes rail's late answers, a
//! renamed session's icon, the terminal's menu, a row's classes, the shell
//! panel, moving in the sidebar, the Inbox's keys and the launcher's lookup.
//! GTK, so only under a display (a private headless mutter); without one it
//! prints "skip: no display" and passes, as in the image build. Its own
//! harness (Cargo.toml: harness = false): GTK keeps to the thread that
//! started it, so the cases run in turn on the main one, each catching its
//! own failure.
//!
//! The window's commands go to stand-ins in a folder that is the whole PATH:
//! the CLI (PULSAR_CLI, answering the session listing from $SESSIONS and
//! logging every call to $CALLS), tmux, git, timeout (the dconf read: the
//! "kate" scheme) and the shell (SHELL, which waits on its terminal).

use pulsar_gui::json::{D, J};
use adw::prelude::*;
use gtk::{gdk, glib};
use gtk4 as gtk;
use libadwaita as adw;
use pulsar_agents::app::rail::Rail;
use pulsar_agents::app::sourceview;
use pulsar_agents::app::term;
use pulsar_agents::app::widgets::{set_class, SessionIcon};
use pulsar_agents::app::win::{term_menu, Agents};
use pulsar_agents::logic::keys;
use pulsar_gui::json::{self, Value};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

struct Env {
    dir: PathBuf,
    app: adw::Application,
}

impl Env {
    fn calls(&self) -> String {
        std::fs::read_to_string(self.dir.join("calls")).unwrap_or_default()
    }
    fn clear_calls(&self) {
        let _ = std::fs::write(self.dir.join("calls"), "");
    }
    /// what the stand-in CLI lists as this machine's sessions
    fn sessions(&self, json: &str) {
        std::fs::write(self.dir.join("sessions.json"), json).unwrap();
    }
    fn home(&self) -> String {
        self.dir.join("home").display().to_string()
    }
    /// a window, its first listing in
    fn window(&self) -> Rc<Agents> {
        let a = Agents::new(&self.app);
        a.window.present();
        until(|| a.listed_once.get());
        a
    }
}

/// the main loop, until cond or 5 s
fn until(cond: impl Fn() -> bool) -> bool {
    let ctx = glib::MainContext::default();
    let t0 = Instant::now();
    while !cond() {
        if t0.elapsed() > Duration::from_secs(5) {
            return false;
        }
        ctx.iteration(false);
        std::thread::sleep(Duration::from_millis(2));
    }
    true
}

fn pump() {
    let ctx = glib::MainContext::default();
    for _ in 0..50 {
        ctx.iteration(false);
    }
}

fn stand_ins(dir: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let d = dir.display();
    let files = [
        (
            "pulsar",
            format!(
                "#!/bin/sh\necho \"pulsar $*\" >> {d}/calls\ncase \"$*\" in\n\"agent sessions --json\") read -r l < {d}/sessions.json; echo \"$l\" ;;\n\"agent list --json\"|\"machine list --json\") echo '[]' ;;\n\"--json machine pair --list\") if [ -f {d}/phones.json ]; then read -r l < {d}/phones.json; echo \"$l\"; else echo '[]'; fi ;;\n\"--json machine pair --start\") if [ -f {d}/start.json ]; then read -r l < {d}/start.json; echo \"$l\"; else echo 'pulsar: the SSH server is off, so a phone can'\\''t reach this machine; turn it on with: sudo systemctl enable --now sshd'; exit 1; fi ;;\n\"--json machine pair --status \"*) read -r l < {d}/status.json; echo \"$l\" ;;\nesac\n"
            ),
        ),
        ("tmux", format!("#!/bin/sh\necho \"tmux $*\" >> {d}/calls\n")),
        (
            "git",
            format!(
                "#!/bin/sh\necho \"git $*\" >> {d}/calls\ncase \"$*\" in\n*rev-parse*) echo \"$2/.git\" ;;\n*for-each-ref*) echo fix-the-flaky-login ;;\n*) exit 128 ;;\nesac\n"
            ),
        ),
        ("timeout", format!("#!/bin/sh\necho \"timeout $*\" >> {d}/calls\necho \"'kate'\"\n")),
        ("shell", "#!/bin/sh\nread -r line\n".to_string()),
    ];
    for (n, body) in files {
        let p = dir.join("bin").join(n);
        std::fs::write(&p, body).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

/// The labels a box shows, in order (a pairing window's body).
fn labels(b: &gtk::Box) -> Vec<String> {
    let mut out = Vec::new();
    let mut c = b.first_child();
    while let Some(w) = c {
        if let Some(l) = w.downcast_ref::<gtk::Label>() {
            out.push(l.label().to_string());
        } else if let Some(btn) = w.downcast_ref::<gtk::Button>() {
            out.push(format!("[{}]", btn.label().unwrap_or_default()));
        } else if w.is::<gtk::Picture>() {
            out.push("<picture>".into());
        }
        c = w.next_sibling();
    }
    out
}

fn names(v: &[Value]) -> Vec<String> {
    v.iter().map(|s| s.get_str("name").unwrap_or_default().to_string()).collect()
}

// ------------------------------------------------------------------ cases --

fn preferences_phones_are_listed_and_pair_a_phone_shows_the_code_until_the_phone_uses_it_closing_first_cancels_it(e: &Env) {
    let w = |n: &str, t: &str| std::fs::write(e.dir.join(n), t).unwrap();
    w("phones.json", r#"[{"name":"Phone A","fingerprint":"SHA256:aaa","paired":"2026-12-09"},{"name":"Phone B","fingerprint":"SHA256:bbb","paired":null}]"#);
    let code = "pulsar-pair://v1?i=abcdef012345&u=proto&p=22&h=192.168.1.50&n=magnetar&k=AAAA&s=BBBB";
    w("start.json", &format!(r#"{{"id":"abcdef012345","code":"{code}","expires":4102444800,"host":"magnetar","addresses":["192.168.1.50"],"png":null}}"#));
    w("status.json", r#"{"id":"abcdef012345","state":"pending","phone":null,"host":"magnetar"}"#);
    e.sessions("[]");
    let a = e.window();
    e.clear_calls();
    let p = pulsar_agents::app::dialogs::Preferences::new(&a);
    p.dialog.present(Some(&a.window));
    // the paired phones, each with its date, or its fingerprint without one
    assert!(until(|| p.phone_rows.borrow().len() == 2), "{}", e.calls());
    let rows: Vec<(String, String)> =
        p.phone_rows.borrow().iter().map(|r| (r.title().to_string(), r.subtitle().unwrap_or_default().to_string())).collect();
    assert_eq!(rows, [("Phone A".into(), "Paired 2026-12-09".into()), ("Phone B".into(), "SHA256:bbb".into())]);

    // Pair a Phone: the code (as text: no image here), how to scan it, until when
    let d = pulsar_agents::app::dialogs::PairDialog::open(&p);
    assert!(until(|| *d.state.borrow() == "pending"), "{}", e.calls());
    let shown = labels(&d.body);
    assert_eq!(shown[0], code);
    assert!(shown[1].contains("tap Add machine, then Scan Code"), "{shown:?}");
    assert!(shown[2].starts_with("It works once, until "), "{shown:?}");
    // the phone uses it: the window says so and the list is read again
    w("status.json", r#"{"id":"abcdef012345","state":"paired","phone":"Nick's iPhone","host":"magnetar"}"#);
    assert!(until(|| *d.state.borrow() == "paired"), "{}", e.calls());
    assert!(e.calls().contains("pulsar --json machine pair --status abcdef012345\n"));
    assert_eq!(labels(&d.body)[0], "Paired Nick's iPhone");
    assert!(until(|| e.calls().matches("pulsar --json machine pair --list\n").count() == 2), "{}", e.calls());
    assert!(!e.calls().contains("--cancel"), "a used code is not cancelled: {}", e.calls());
    d.dialog.force_close();
    pump();

    // closed while the code waits: the code is cancelled
    w("status.json", r#"{"id":"abcdef012345","state":"pending","phone":null,"host":"magnetar"}"#);
    e.clear_calls();
    let d = pulsar_agents::app::dialogs::PairDialog::open(&p);
    assert!(until(|| *d.state.borrow() == "pending"), "{}", e.calls());
    d.dialog.force_close();
    assert!(until(|| e.calls().contains("pulsar machine pair --cancel abcdef012345\n")), "{}", e.calls());

    // the SSH server off: the window says so and offers to turn it on
    std::fs::remove_file(e.dir.join("start.json")).unwrap();
    let d = pulsar_agents::app::dialogs::PairDialog::open(&p);
    assert!(until(|| labels(&d.body).first().map(String::as_str) == Some("Turn on SSH first")), "{:?}", labels(&d.body));
    assert_eq!(labels(&d.body).last().map(String::as_str), Some("[Turn On SSH]"));
    assert_eq!(*d.state.borrow(), "starting");
    d.dialog.force_close();
    p.dialog.force_close();
    a.window.destroy();
}

fn commenting_on_a_diff_line_the_footer_names_the_cursors_line_a_right_click_or_enter_on_a_changed_line_opens_the_comment_for_it_never_on_a_header(e: &Env) {
    e.clear_calls();
    let added: Rc<RefCell<Vec<(String, i64, String)>>> = Rc::default();
    let win = gtk::Window::new();
    let rail = Rail::new(Weak::new());
    let a = added.clone();
    *rail.comment_to.borrow_mut() = Some(Box::new(move |p, l, t| {
        a.borrow_mut().push((p.into(), l, t.into()));
        true
    }));
    win.set_child(Some(&rail.widget));
    win.present();
    // the scheme: the one the theme set for Text Editor, read as the original read it
    assert_eq!(e.calls(), "timeout 2 dconf read /org/gnome/TextEditor/style-scheme\n");
    if sourceview::buffer().type_().name() == "GtkSourceBuffer" {
        assert_eq!(rail.view.type_().name(), "GtkSourceView");
        assert_eq!(sourceview::language_id(&rail.buffer).as_deref(), Some("diff"));
        let dark = adw::StyleManager::default().is_dark();
        assert_eq!(sourceview::scheme_id(&rail.buffer).as_deref(), Some(if dark { "kate-dark" } else { "kate" }));
    } else {
        eprintln!("no libgtksourceview-5 here: the plain view");
    }
    assert!(rail.view.has_css_class("diff-view"));
    assert!(!rail.view.is_editable() && rail.view.is_monospace() && rail.view.is_cursor_visible());
    assert_eq!((rail.view.left_margin(), rail.view.top_margin(), rail.view.bottom_margin()), (8, 6, 6));

    let diff = "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -10,3 +10,4 @@\n ctx\n+new line\n ctx2\n";
    *rail.diff_text.borrow_mut() = diff.into();
    rail.buffer.set_text(diff);
    rail.buffer.place_cursor(&rail.buffer.iter_at_line(5).unwrap());
    assert_eq!(
        (rail.line_label.label().to_string(), rail.comment_button.tooltip_text().map(|t| t.to_string())),
        ("line 11".into(), Some("Comment on line 11 (Enter)".into()))
    );
    rail.buffer.place_cursor(&rail.buffer.iter_at_line(0).unwrap());
    assert_eq!(rail.line_label.label(), "");
    assert_eq!(rail.comment_button.tooltip_text().as_deref(), Some("Click a changed line to comment"));
    assert_eq!([rail.comment_on_line(0), rail.comment_on_line(2), rail.comment_on_line(3)], [false, false, true]);
    assert!(rail.comment_on_line(5));
    assert!(rail.comment_pop.is_visible());
    assert_eq!(rail.comment_entry.placeholder_text().as_deref(), Some("Comment on src/a.rs:11"));
    rail.comment_entry.set_text("why this?");
    rail.comment();
    assert_eq!(*added.borrow(), [("src/a.rs".to_string(), 11, "why this?".to_string())]);
    assert_eq!(rail.comment_entry.text(), "");
    // Enter on a changed line opens it; Ctrl+Enter and a header don't
    rail.buffer.place_cursor(&rail.buffer.iter_at_line(4).unwrap());
    assert!(rail.view_key(gdk::Key::Return, gdk::ModifierType::empty()));
    assert_eq!(rail.comment_entry.placeholder_text().as_deref(), Some("Comment on src/a.rs:10"));
    assert!(!rail.view_key(gdk::Key::KP_Enter, gdk::ModifierType::CONTROL_MASK));
    rail.buffer.place_cursor(&rail.buffer.start_iter());
    assert!(!rail.view_key(gdk::Key::Return, gdk::ModifierType::empty()));
    // no comment text: kept
    rail.comment_on_line(5);
    rail.comment_entry.set_text("   ");
    rail.comment();
    assert_eq!(added.borrow().len(), 1);

    // a file's diff as the CLI gives it: shown, tinted line by line, the cursor at its start
    *rail.s.borrow_mut() = json::from_str::<Value>(r#"{"name": "s1"}"#).ok();
    *rail.path.borrow_mut() = Some("src/a.rs".into());
    let gen = rail.diff_gen.get();
    let diff2 = "diff --git a/b.txt b/b.txt\n--- a/b.txt\n+++ b/b.txt\n@@ -1,2 +1,2 @@\n-old\n+new\n same\n";
    rail.diff(true, diff2, "s1", Some("src/a.rs"), gen);
    let (s, en) = rail.buffer.bounds();
    assert_eq!(rail.buffer.text(&s, &en, false), diff2);
    assert_eq!(rail.buffer.iter_at_mark(&rail.buffer.get_insert()).offset(), 0);
    let tags_at = |line: i32| -> Vec<String> {
        rail.buffer.iter_at_line(line).unwrap().tags().iter().filter_map(|t| t.name().map(|n| n.to_string())).collect()
    };
    let rows: Vec<Vec<String>> = (0..7).map(tags_at).collect();
    let want: Vec<Vec<String>> = [vec![], vec![], vec![], vec!["hunk"], vec!["del"], vec!["add"], vec![]]
        .into_iter()
        .map(|v| v.into_iter().map(String::from).collect())
        .collect();
    assert_eq!(rows, want);
    let bg = rail.buffer.tag_table().lookup("add").unwrap().paragraph_background_rgba().unwrap();
    assert_eq!(bg.to_string(), "rgba(46,194,126,0.13)");
    win.destroy();
}

fn the_changes_rail_shows_only_the_newest_answer_an_earlier_scopes_file_list_or_an_earlier_files_diff_that_answers_late_is_dropped(e: &Env) {
    e.sessions("[]");
    let a = e.window();
    let rail = a.rail.clone();
    *rail.s.borrow_mut() = json::from_str::<Value>(r#"{"name": "s1"}"#).ok();
    rail.visible.set(true);
    let g = rail.list_gen.get();
    rail.reload();
    rail.reload();
    assert_eq!(rail.list_gen.get(), g + 2);
    // the newer list answers first, the older after it: the older is dropped
    rail.listed_files(true, r#"[{"path": "new.rs", "status": "modified"}]"#, "s1", g + 2);
    rail.listed_files(true, r#"[{"path": "old.rs", "status": "modified"}]"#, "s1", g + 1);
    let paths: Vec<String> = rail.files.borrow().iter().map(|f| f.get_str("path").unwrap_or_default().to_string()).collect();
    assert_eq!(paths, ["new.rs"]);
    *rail.path.borrow_mut() = None;
    let d = rail.diff_gen.get();
    rail.pick_path("s1", Some("a.rs".into()));
    rail.pick_path("s1", Some("a.rs".into()));
    assert_eq!(rail.diff_gen.get(), d + 2);
    rail.diff(true, "NEW", "s1", Some("a.rs"), d + 2);
    rail.diff(true, "OLD", "s1", Some("a.rs"), d + 1);
    assert_eq!(*rail.diff_text.borrow(), "NEW");
    let (s, en) = rail.buffer.bounds();
    assert_eq!(rail.buffer.text(&s, &en, false), "NEW");
    // and both were asked for as the original asked: the list, then the file's diff
    assert!(e.calls().contains("pulsar agent diff s1 --files --json\n"), "{}", e.calls());
    assert!(e.calls().contains("pulsar agent diff s1 -- a.rs\n"), "{}", e.calls());
    a.window.destroy();
}

fn the_app_a_renamed_sessions_icon_comes_from_its_icon_seed_else_its_name(_e: &Env) {
    let i = SessionIcon::new("work", 34);
    let a = i.icon.get();
    i.set_glyph("work:1a2b3c4d");
    let b = i.icon.get();
    assert_eq!(a, Some(pulsar_gui::session_icon("work")));
    assert_eq!(b, Some(pulsar_gui::session_icon("work:1a2b3c4d")));
    assert_ne!(a, b);
}

fn menu_items(t: &vte4::Terminal) -> Vec<String> {
    use vte4::prelude::*;
    let Some(mm) = t.context_menu_model() else { return vec![] };
    (0..mm.n_items())
        .map(|i| mm.item_attribute_value(i, "action", None).and_then(|v| v.str().map(String::from)).unwrap_or_default())
        .collect()
}

fn a_terminals_right_click_menu_copy_once_something_is_selected_paste_select_all_only_in_a_shell_which_keeps_its_own_scrollback(e: &Env) {
    use vte4::prelude::*;
    let (agent, shell) = (vte4::Terminal::new(), vte4::Terminal::new());
    term_menu(&agent, false);
    let actions = term_menu(&shell, true);
    let win = gtk::Window::builder().child(&shell).build();
    win.present();
    assert!(until(|| shell.width() > 0 && shell.height() > 0), "shell never allocated");
    assert_eq!(menu_items(&agent), ["term.copy", "term.paste"]);
    assert_eq!(menu_items(&shell), ["term.copy", "term.paste", "term.select-all", "term.clear"]);
    let copy = actions.lookup_action("copy").unwrap();
    assert!(!copy.is_enabled());
    let drew = Rc::new(std::cell::Cell::new(false));
    let d_flag = drew.clone();
    shell.connect_contents_changed(move |_| d_flag.set(true));
    shell.feed(b"hello there\r\n");
    assert!(until(|| drew.get()), "shell never emitted contents-changed");
    shell.select_all();
    assert!(until(|| copy.is_enabled()), "copy action never enabled after select_all");
    shell.unselect_all();
    assert!(until(|| !copy.is_enabled()), "copy action stayed enabled after unselect_all");
    win.destroy();
    // the app's own terminals have it: an agent's, and a shell tab's (with Find, hyperlinks, scrollback, zoom)
    e.sessions("[]");
    let a = e.window();
    let t = a.terminal("a");
    let s = a.shell_start(&json::from_str::<Value>(&format!(r#"{{"name": "a", "dir": "{}"}}"#, e.home())).unwrap());
    assert_eq!(
        (menu_items(&t.t), menu_items(&s.t)),
        (
            vec!["term.copy".to_string(), "term.paste".into(), "term.find".into()],
            vec!["term.copy".to_string(), "term.paste".into(), "term.find".into(), "term.select-all".into(), "term.clear".into()]
        )
    );
    assert!(t.t.property::<bool>("allow-hyperlink"));
    assert!(s.t.property::<bool>("allow-hyperlink"));
    assert_eq!(s.t.scrollback_lines(), 100_000);
    // zoom applies across both agent and shell terminals, and resets cleanly
    a.zoom(1);
    assert!(t.t.font_scale() > 1.05 && s.t.font_scale() > 1.05);
    a.zoom(0);
    assert_eq!((t.t.font_scale(), s.t.font_scale()), (1.0, 1.0));
    // find bar opens and closes cleanly
    t.find.open();
    assert!(t.find.revealer.reveals_child());
    t.find.entry.set_text("hello");
    t.find.close();
    assert!(!t.find.revealer.reveals_child());
    a.window.destroy();
}

fn a_terminals_hyperlinks_regex_urls_search_and_osc_progress_work_in_vte(_e: &Env) {
    use vte4::prelude::*;
    let vt = vte4::Terminal::builder().hexpand(true).vexpand(true).build();
    term::configure_vte(&vt);
    let find = term::TermFind::new(&vt);
    let progress = gtk::ProgressBar::builder().css_classes(["term-progress"]).visible(false).build();
    let root = gtk::Box::builder().orientation(gtk::Orientation::Vertical).build();
    root.append(&progress);
    root.append(&find.revealer);
    root.append(&vt);
    let win = gtk::Window::builder().default_width(800).default_height(400).css_classes(["pulsar-agents"]).child(&root).build();
    win.present();
    assert!(until(|| vt.width() > 0 && vt.height() > 0), "vt never allocated");

    let drew = Rc::new(std::cell::Cell::new(false));
    let d_flag = drew.clone();
    vt.connect_contents_changed(move |_| d_flag.set(true));
    let pb = progress.clone();
    vt.connect_termprop_changed(None, move |term, prop| {
        if prop.starts_with("vte.progress.") {
            term::update_progress(&pb, term);
        }
    });
    vt.feed(
        concat!(
            "\x1b]8;;https://getpulsar.dev\x1b\\Pulsar site\x1b]8;;\x1b\\\r\n",
            "https://example.com/docs/path\r\n",
            "www.example.org/guide\r\n",
            "\x1b]8;;file:///tmp/demo.rs#L10-L20\x1b\\demo.rs\x1b]8;;\x1b\\\r\n",
        )
        .as_bytes(),
    );
    assert!(until(|| drew.get()), "vt never emitted contents-changed");
    let t0 = Instant::now();
    until(|| t0.elapsed() >= Duration::from_millis(60));

    // Widget coordinates include .pulsar-agents vte-terminal { padding: 8px 14px }.
    let (pad_x, pad_y) = (14.0, 8.0);
    let cw = vt.char_width().max(1) as f64;
    let ch = vt.char_height().max(1) as f64;
    assert_eq!(term::link_at(&vt, pad_x + cw * 3.5, pad_y + ch * 0.5).as_deref(), Some("https://getpulsar.dev"));
    assert_eq!(term::link_at(&vt, pad_x + cw * 10.5, pad_y + ch * 1.5).as_deref(), Some("https://example.com/docs/path"));
    assert_eq!(term::link_at(&vt, pad_x + cw * 8.5, pad_y + ch * 2.5).as_deref(), Some("https://www.example.org/guide"));
    assert_eq!(term::link_at(&vt, pad_x + cw * 2.5, pad_y + ch * 3.5).as_deref(), Some("file:///tmp/demo.rs#L10-L20"));

    // Inline search finds matching text, marks misses with .find-miss and status text,
    // and reports invalid regular expressions clearly.
    find.open();
    assert!(find.revealer.reveals_child());
    find.entry.set_text("example");
    find.apply(true);
    assert!(!find.entry.has_css_class("find-miss"));
    assert!(!find.status.is_visible());
    find.find_next();
    assert!(!find.entry.has_css_class("find-miss"));
    find.entry.set_text("definitely-not-present-xyz");
    find.apply(true);
    assert!(find.entry.has_css_class("find-miss"));
    assert!(find.status.is_visible() && find.status.label() == "No matches");
    find.regex_btn.set_active(true);
    find.entry.set_text("[unclosed");
    find.apply(true);
    assert!(find.entry.has_css_class("find-miss"));
    assert!(find.status.is_visible() && find.status.label() == "Invalid regex");
    find.regex_btn.set_active(false);
    find.close();
    assert!(!find.revealer.reveals_child());
    assert!(!find.entry.has_css_class("find-miss"));
    assert!(!find.status.is_visible());

    // OSC 9;4 progress reporting via VTE 0.80 termprop-changed signal
    vt.feed(b"\x1b]9;4;1;42\x1b\\");
    assert!(until(|| progress.is_visible() && (progress.fraction() - 0.42).abs() < 0.01), "active progress not applied");
    vt.feed(b"\x1b]9;4;2;75\x1b\\");
    assert!(until(|| progress.is_visible() && progress.has_css_class("error") && (progress.fraction() - 0.75).abs() < 0.01), "error progress not applied");
    vt.feed(b"\x1b]9;4;4;50\x1b\\");
    assert!(until(|| progress.is_visible() && progress.has_css_class("paused") && (progress.fraction() - 0.50).abs() < 0.01), "paused progress not applied");
    vt.feed(b"\x1b]9;4;0\x1b\\");
    assert!(until(|| !progress.is_visible()), "clear progress not applied");

    win.destroy();
}

fn a_rows_classes_are_touched_only_when_its_state_changes_so_a_poll_doesnt_restyle_every_row(_e: &Env) {
    let b = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    let changes = Rc::new(RefCell::new(0));
    let c = changes.clone();
    b.connect_css_classes_notify(move |_| *c.borrow_mut() += 1);
    for on in [true, true, true, false, false, true] {
        set_class(&b, "needs", on);
    }
    assert_eq!((*changes.borrow(), b.has_css_class("needs")), (3, true));
}

fn shell_window(e: &Env) -> Rc<Agents> {
    let h = e.home();
    e.sessions(&format!(
        r#"[{{"name": "a", "agent": "claude", "state": "running", "dir": "{h}", "started": 100}}, {{"name": "b", "agent": "claude", "state": "running", "dir": "{h}", "started": 90}}]"#
    ));
    let a = e.window();
    assert!(until(|| a.sessions.borrow().contains("a")), "never listed");
    a
}

fn the_shell_panel_a_hidden_shell_that_finishes_a_command_or_rings_marks_its_tab_and_the_button_looking_clears_it(e: &Env) {
    let a = shell_window(e);
    *a.current.borrow_mut() = Some("a".into());
    let s = a.sessions.borrow().get("a").cloned().unwrap();
    a.shell_box.set_visible(false);
    let one = a.shell_start(&s);
    let two = a.shell_start(&s);
    let page = |t: &Rc<pulsar_agents::app::win::Term>| t.page.borrow().clone().unwrap();
    // panel hidden: a command finished in the first
    a.shell_attention(&one);
    assert_eq!((page(&one).needs_attention(), a.shell_dot.is_visible()), (true, true));
    // the panel shown, on the second tab: the first still marked, no dot on the button
    a.shell_box.set_visible(true);
    a.shell_dot_update();
    assert_eq!((page(&one).needs_attention(), a.shell_dot.is_visible()), (true, false));
    // the tab you are looking at is never marked
    a.shell_attention(&two);
    assert!(!page(&two).needs_attention());
    // selecting the first clears it
    a.shells.borrow().get("a").unwrap().set_selected_page(&page(&one));
    assert!(!page(&one).needs_attention());
    a.window.destroy();
}

fn shell_open(a: &Agents) -> String {
    (a.state.borrow().get("shell_open").unwrap_or(&Value::Null)).to_string()
}

fn the_shell_panel_is_shown_or_hidden_per_session_as_you_left_it_there_the_sessions_own_focus_stands_on_switching(e: &Env) {
    let a = shell_window(e);
    let sa = a.sessions.borrow().get("a").cloned().unwrap();
    let sb = a.sessions.borrow().get("b").cloned().unwrap();
    // open in a
    *a.current.borrow_mut() = Some("a".into());
    a.shell_sync(Some(&sa));
    a.shell_toggle.set_active(true);
    assert_eq!((shell_open(&a), a.shell_box.is_visible()), (r#"["a"]"#.into(), true));
    // to b: hidden there
    *a.current.borrow_mut() = Some("b".into());
    a.shell_sync(Some(&sb));
    assert_eq!((a.shell_toggle.is_active(), a.shell_box.is_visible(), shell_open(&a)), (false, false, r#"["a"]"#.into()));
    // back to a: shown again, its shell as it was
    *a.current.borrow_mut() = Some("a".into());
    a.shell_sync(Some(&sa));
    let pages = a.shells.borrow().get("a").map(|v| v.n_pages()).unwrap_or(0);
    assert_eq!((a.shell_toggle.is_active(), a.shell_box.is_visible(), pages), (true, true, 1));
    // hidden in a: remembered
    a.shell_toggle.set_active(false);
    assert_eq!(shell_open(&a), "[]");
    // archiving forgets it
    a.shell_toggle.set_active(true);
    a.shell_close("a");
    assert_eq!(shell_open(&a), "[]");
    a.window.destroy();
}

fn shell_tabs_support_cycling_custom_titles_cwd_inheritance_expand_and_clean_close(e: &Env) {
    let a = shell_window(e);
    assert!(!a.shell_tabs.expands_tabs());
    let sa = a.sessions.borrow().get("a").cloned().unwrap();
    *a.current.borrow_mut() = Some("a".into());
    a.shell_toggle.set_sensitive(true);
    a.shell_sync(Some(&sa));
    a.shell_toggle.set_active(true);
    pump();

    let view = a.shells.borrow().get("a").cloned().unwrap();
    assert_eq!(view.n_pages(), 1);
    let t1 = a.shell_terms.borrow().iter().find(|t| t.name == "a").cloned().unwrap();

    // Custom tab title persists over CWD updates, while tooltip keeps showing the folder.
    let sub = e.dir.join("home/subproj");
    std::fs::create_dir_all(&sub).unwrap();
    let sub_s = sub.display().to_string();
    *t1.cwd.borrow_mut() = sub_s.clone();
    *t1.custom_title.borrow_mut() = Some("dev server".into());
    a.shell_update_page(&t1);
    let p1 = t1.page.borrow().clone().unwrap();
    assert_eq!(p1.title(), "dev server");
    let tip = p1.tooltip().unwrap_or_default();
    assert!(tip.contains("subproj"), "{tip}");

    // Opening a new tab inherits the active shell's live folder.
    a.new_shell();
    pump();
    assert_eq!(view.n_pages(), 2);
    let p2 = view.selected_page().unwrap();
    assert_ne!(p2, p1);
    let t2 = a.shell_terms.borrow().iter().find(|t| t.page.borrow().as_ref() == Some(&p2)).cloned().unwrap();
    assert_eq!(t2.cwd.borrow().as_str(), sub_s.as_str());
    assert_eq!(p2.title(), "subproj");

    // Cycling tabs wraps around in both directions.
    a.shell_cycle_tab(1);
    assert_eq!(view.selected_page(), Some(p1.clone()));
    a.shell_cycle_tab(-1);
    assert_eq!(view.selected_page(), Some(p2.clone()));

    // Tab context menu actions reflect each tab's position accurately.
    let enabled = |name: &str| a.tab_menu_actions.lookup_action(name).is_some_and(|act| act.is_enabled());
    a.tab_menu_setup(&view, Some(&p1));
    assert_eq!(
        (enabled("rename"), enabled("duplicate"), enabled("open-folder"), enabled("move-left"), enabled("move-right"), enabled("close-others")),
        (true, true, true, false, true, true)
    );
    a.tab_menu_setup(&view, Some(&p2));
    assert_eq!((enabled("move-left"), enabled("move-right"), enabled("close-others")), (true, false, true));

    // Background tab error icon clears once viewed and does not reappear on later title updates,
    // while the tooltip keeps reporting the last nonzero exit code.
    t1.last_exit.set(Some(2));
    t1.unread_error.set(true);
    a.shell_update_page(&t1);
    assert!(p1.icon().is_some(), "unseen nonzero exit should show an error icon");
    view.set_selected_page(&p1);
    pump();
    assert!(!t1.unread_error.get());
    assert!(p1.icon().is_none(), "viewing the tab should clear its unread error icon");
    view.set_selected_page(&p2);
    pump();
    a.shell_update_page(&t1);
    assert!(p1.icon().is_none(), "error icon must not reappear after already viewed");
    assert!(p1.tooltip().unwrap_or_default().contains("Last command exited 2"));

    // Expanding shell panel preserves the user's saved shell_height.
    a.state.borrow_mut().set("shell_height", Value::from(260));
    a.shell_expand.set_active(true);
    assert!(a.shell_expanded.get());
    a.shell_expand.set_active(false);
    assert!(!a.shell_expanded.get());
    assert_eq!(a.state.borrow().get("shell_height").and_then(Value::as_i64), Some(260));

    // Archiving a session with a busy shell ends all tabs cleanly without leaving orphans.
    t1.running.set(true);
    a.shell_close("a");
    assert!(a.shell_terms.borrow().iter().all(|t| t.name != "a"));
    assert!(!a.shells.borrow().contains_key("a"));
    assert!(a.shell_tabs.view().is_none());
    assert!(a.tab_menu_page.borrow().is_none());
    a.window.destroy();
}

fn moving_in_the_sidebar_up_and_down_within_its_group_a_group_among_groups_alt_arrows_in_the_list_move_it_the_order_is_kept(e: &Env) {
    e.sessions(
        r#"[{"name": "a1", "agent": "claude", "state": "running", "project": "/a", "started": 100}, {"name": "a2", "agent": "claude", "state": "running", "project": "/a", "started": 99}, {"name": "a3", "agent": "claude", "state": "running", "project": "/a", "started": 98}, {"name": "b1", "agent": "claude", "state": "running", "project": "/b", "started": 97}]"#,
    );
    let a = e.window();
    assert!(until(|| a.sessions.borrow().contains("b1")), "never listed");
    a.state.borrow_mut().set("order", Value::Object(Default::default()));
    a.move_session("a3", None, Some("a1"), None);
    a.move_group("/b", Some(-1), None, None);
    a.move_session("b1", Some(-1), None, None); // alone in its group: nothing to do
    assert_eq!((a.state.borrow().get("order").unwrap()).to_string(), r#"{"sessions":{"/a":["a3","a1","a2"]},"projects":["/b","/a"]}"#);
    let groups: Vec<(String, Vec<String>)> = a.groups().into_iter().map(|(p, g)| (p, names(&g))).collect();
    assert_eq!(groups, [("/b".to_string(), vec!["b1".to_string()]), ("/a".into(), vec!["a3".into(), "a1".into(), "a2".into()])]);
    // the keys, on the row the keyboard is on
    pump();
    let row = a.rows.borrow().get("a1").map(|r| r.row.clone()).unwrap();
    row.grab_focus();
    a.list.set_focus_child(Some(&row));
    let (up, down, left) = (keys::UP, keys::DOWN, 0xff51);
    assert_eq!([a.list_key(up, keys::ALT), a.list_key(up, 0), a.list_key(left, keys::ALT)], [true, false, false]);
    let in_a = |a: &Agents| a.groups().into_iter().find(|g| g.0 == "/a").map(|g| names(&g.1)).unwrap_or_default();
    assert_eq!(in_a(&a), ["a1", "a3", "a2"]);
    pump();
    let row = a.rows.borrow().get("a1").map(|r| r.row.clone()).unwrap();
    a.list.set_focus_child(Some(&row));
    a.list_key(up, keys::ALT | keys::SHIFT); // its group, up
    let projects = |a: &Agents| (a.state.borrow().get("order").and_then(|o| o.get("projects")).unwrap_or(&Value::Null)).to_string();
    assert_eq!((projects(&a), in_a(&a)), (r#"["/a","/b"]"#.to_string(), vec!["a1".to_string(), "a3".into(), "a2".into()]));
    // a heading: its group, down again
    pump();
    let head = a.project_rows.borrow().iter().find(|p| p.project == "/a").map(|p| p.row.clone()).unwrap();
    a.list.set_focus_child(Some(&head));
    a.list_key(down, keys::ALT);
    assert_eq!(projects(&a), r#"["/b","/a"]"#);
    a.window.destroy();
}

fn the_inboxs_keys_j_and_k_move_x_ticks_p_pastes_into_its_session_u_flips_read_delete_deletes_never_while_typing_in_search(e: &Env) {
    e.sessions(r#"[{"name": "r", "agent": "claude", "state": "running", "title": "R", "started": 100}]"#);
    let a = e.window();
    assert!(until(|| a.sessions.borrow().contains("r")), "never listed");
    let ib = a.inbox.clone();
    a.show_inbox(None, None);
    pump();
    e.clear_calls();
    let now = glib::real_time() / 1_000_000;
    let msgs = format!(
        r#"[{{"id": "m1-0001", "at": {now}, "from": "", "to": "r", "text": "a", "read": false, "deleted": null}}, {{"id": "m2-0002", "at": {}, "from": "", "to": "r", "text": "b", "read": false, "deleted": null}}]"#,
        now - 5
    );
    ib.m.borrow_mut().parts = (777, vec![(None, None)]);
    ib.focus_first.set(true); // as show() sets it: the first message has the focus, not search
    ib.got(true, &msgs, None, 777);
    pump();
    let focused = |ib: &pulsar_agents::app::inbox::Inbox| ib.focused().map(|f| f.0);
    assert_eq!(focused(&ib).as_deref(), Some("m1-0001"));
    let key = |k: u32| ib.key(k, 0);
    key(keys::J);
    assert_eq!(focused(&ib).as_deref(), Some("m2-0002"));
    key(keys::K);
    assert_eq!(focused(&ib).as_deref(), Some("m1-0001"));
    key(keys::X);
    assert_eq!(ib.m.borrow().ticked.iter().cloned().collect::<Vec<_>>(), ["m1-0001"]);
    // p: into its session's prompt, which it goes to first (the real window
    // here, where the original's test had a stand-in paste_messages)
    assert!(key(keys::P));
    assert!(until(|| a.current.borrow().as_deref() == Some("r")), "{:?}", a.current.borrow());
    // back in the Inbox: u and Delete, on the message the keyboard is on
    a.show_inbox(None, None);
    pump();
    ib.m.borrow_mut().parts = (778, vec![(None, None)]);
    ib.focus_first.set(true);
    ib.got(true, &msgs, None, 778);
    pump();
    assert_eq!(focused(&ib).as_deref(), Some("m1-0001"));
    assert!(key(keys::U) && key(keys::DELETE));
    assert!(until(|| e.calls().contains("--delete m1-0001")), "{}", e.calls());
    let calls: Vec<String> = e.calls().lines().filter(|l| l.contains("inbox")).map(String::from).collect();
    assert!(calls.iter().any(|l| l.ends_with("--set-read m1-0001")), "{calls:?}");
    assert!(calls.iter().any(|l| l.ends_with("--delete m1-0001")), "{calls:?}");
    // typing in search: the keys are the search's
    ib.search.grab_focus();
    pump();
    assert_eq!((key(keys::J), key(keys::X)), (false, false));
    a.window.destroy();
}

fn the_launcher_looks_up_the_repositorys_branch_names_when_the_folder_is_chosen_off_the_windows_thread_and_start_uses_them_without_asking_git_again(e: &Env) {
    e.sessions("[]");
    let a = e.window();
    let l = a.launcher.clone();
    // the launcher's own lookup of the agents answers first (the stand-in
    // lists none), then these stand in for an installed Claude Code
    assert!(until(|| e.calls().contains("pulsar agent default\n")), "{}", e.calls());
    for _ in 0..20 {
        pump();
    }
    *l.agents.borrow_mut() = vec!["claude".into()];
    *l.default_agent.borrow_mut() = Some("claude".into());
    l.agent.set_model(Some(&gtk::StringList::new(&["Claude Code"])));
    e.clear_calls();
    let folder = e.dir.join("repo");
    std::fs::create_dir_all(&folder).unwrap();
    let folder = folder.display().to_string();
    l.set(Some(folder.clone()));
    // asked off the window's thread: set() came back before git answered, and the names came in after
    assert!(l.names.borrow().is_none());
    assert!(until(|| l.names.borrow().is_some()), "the names never came");
    let gits = |e: &Env| e.calls().lines().filter(|c| c.starts_with("git ")).count();
    assert_eq!(gits(e), 2, "{}", e.calls());
    l.buffer.set_text("Fix the flaky login test");
    l.go();
    // the name: not the branch the repository has; and git wasn't asked again
    assert!(until(|| e.calls().contains("agent run")), "{}", e.calls());
    assert_eq!(gits(e), 2, "{}", e.calls());
    let run = e.calls().lines().find(|c| c.contains("agent run")).unwrap().to_string();
    assert!(run.contains(" --tmux fix-the-flaky-login-2 "), "{run}");
    a.window.destroy();
}

// ------------------------------------------------------------------ main --

type Case = (&'static str, fn(&Env));

fn the_narrowed_list_is_70_wide_a_banner_that_isnt_shown_takes_no_room_in_it(e: &Env) {
    e.sessions(
        r#"[{"name": "a1", "agent": "claude", "state": "running", "project": "/a", "started": 100, "meter": {"percent": 12.0}}, {"name": "a2", "agent": "claude", "state": "waiting", "staged": 3, "project": "/a", "started": 99}, {"name": "b1", "agent": "codex", "state": "running", "project": "/b", "started": 98}]"#,
    );
    let a = e.window();
    assert!(until(|| a.sessions.borrow().contains("b1")), "never listed");
    a.window.set_default_size(1400, 900);
    a.set_compact(true);
    a.window.present();
    let side = a.split.sidebar().unwrap();
    assert!(until(|| side.width() == 70), "the narrowed list is {} wide", side.width());
    // shown, the banner is in the layout again
    assert!(!a.list_error.is_visible());
    a.list_error.set_revealed(true);
    assert!(a.list_error.is_visible());
    a.list_error.set_revealed(false);
    // widening and opening the filter bar, then narrowing again with unread mail: still 70 wide
    a.set_compact(false);
    assert!(a.inbox_count.is_visible());
    assert!(!a.inbox_compact_count.is_visible());
    a.toggle_filter();
    assert!(a.filter_bar.is_visible());
    a.set_compact(true);
    assert!(!a.filter_bar.is_visible());
    assert!(!a.inbox_count.is_visible());
    assert!(a.inbox_compact_count.is_visible());
    assert_eq!(a.inbox_compact_count.label(), "3");
    assert!(until(|| side.width() == 70), "narrowed after filter is {} wide", side.width());
    a.set_compact(false);
    a.window.destroy();
}

fn bottom_bars_share_one_height_when_expanded_and_compact_footer_does_not_stretch_status_bar(e: &Env) {
    e.sessions(
        r#"[{"name": "a1", "agent": "claude", "state": "running", "project": "/a", "started": 100}, {"name": "arch1", "agent": "claude", "state": "ended", "archived": 90, "project": "/a", "started": 80}]"#,
    );
    let a = e.window();
    assert!(until(|| a.sessions.borrow().contains("arch1")), "never listed");
    a.window.set_default_size(1400, 900);
    a.window.present();
    a.show_session("a1", false);
    a.rail_toggle.set_active(true);
    let bounds = |w: &gtk::Widget| w.compute_bounds(&a.window);
    assert!(
        until(|| {
            let (Some(sf), Some(sb), Some(rf)) = (
                bounds(a.foot.upcast_ref()),
                bounds(a.status.outer.upcast_ref()),
                bounds(a.rail.foot.upcast_ref()),
            ) else {
                return false;
            };
            a.status.outer.is_visible()
                && sf.height() > 0.0
                && (sf.height() - sb.height()).abs() < 0.5
                && (rf.height() - sb.height()).abs() < 0.5
                && (sf.y() - sb.y()).abs() < 0.5
                && (rf.y() - sb.y()).abs() < 0.5
        }),
        "expanded bottom bars differ: side={:?} status={:?} rail={:?}",
        bounds(a.foot.upcast_ref()),
        bounds(a.status.outer.upcast_ref()),
        bounds(a.rail.foot.upcast_ref())
    );
    let expanded_h = bounds(a.status.outer.upcast_ref()).unwrap().height();
    // Narrowing stacks the sidebar footer vertically; removing it from the
    // SizeGroup keeps the status bar and rail footer at their single-row height.
    a.set_compact(true);
    assert!(!a.foot_group.widgets().iter().any(|w| w == a.foot.upcast_ref::<gtk::Widget>()));
    assert!(
        until(|| {
            let (Some(sb), Some(rf)) = (
                bounds(a.status.outer.upcast_ref()),
                bounds(a.rail.foot.upcast_ref()),
            ) else {
                return false;
            };
            (sb.height() - expanded_h).abs() < 0.5 && (rf.height() - expanded_h).abs() < 0.5
        }),
        "compact sidebar stretched status/rail: status={:?} rail={:?} (was {})",
        bounds(a.status.outer.upcast_ref()),
        bounds(a.rail.foot.upcast_ref()),
        expanded_h
    );
    // Widening re-links all three bottom bars on one horizontal seam.
    a.set_compact(false);
    assert!(a.foot_group.widgets().iter().any(|w| w == a.foot.upcast_ref::<gtk::Widget>()));
    assert!(
        until(|| {
            let (Some(sf), Some(sb), Some(rf)) = (
                bounds(a.foot.upcast_ref()),
                bounds(a.status.outer.upcast_ref()),
                bounds(a.rail.foot.upcast_ref()),
            ) else {
                return false;
            };
            (sf.height() - sb.height()).abs() < 0.5
                && (rf.height() - sb.height()).abs() < 0.5
                && (sf.y() - sb.y()).abs() < 0.5
                && (rf.y() - sb.y()).abs() < 0.5
        }),
        "widened bottom bars differ: side={:?} status={:?} rail={:?}",
        bounds(a.foot.upcast_ref()),
        bounds(a.status.outer.upcast_ref()),
        bounds(a.rail.foot.upcast_ref())
    );
    a.window.destroy();
}

fn sidebar_v2_shows_agent_tags_context_pct_project_counts_and_filters_sessions(e: &Env) {
    e.sessions(
        r#"[{"name": "a1", "title": "Fix login", "agent": "claude", "state": "waiting", "staged": 2, "project": "/a", "started": 100, "usage": {"context": 820000, "model": "claude-opus-5-5"}}, {"name": "a2", "title": "Docs pass", "agent": "agy", "state": "running", "project": "/a", "started": 99}, {"name": "b1", "title": "Site hero", "agent": "codex", "state": "waiting", "project": "/b", "started": 98}]"#,
    );
    let a = e.window();
    assert!(until(|| a.sessions.borrow().contains("b1")), "never listed");
    // project count badges & session row metadata
    let pa = a.project_rows.borrow().iter().find(|p| p.project == "/a").cloned().unwrap();
    assert_eq!(pa.count.label(), "2");
    assert!(!pa.wait_pill.is_visible());
    let ra1 = a.rows.borrow().get("a1").cloned().unwrap();
    assert_eq!(ra1.agent_tag.label(), "Claude");
    assert!(ra1.agent_tag.is_visible());
    assert!(ra1.msg_pill.is_visible());
    assert_eq!(ra1.msg_count.label(), "2");
    assert_eq!(ra1.pct_label.label(), "82%");
    assert!(ra1.pct_label.is_visible());
    assert!(ra1.pct_label.has_css_class("high"));
    assert_eq!(a.attn_label.label(), "2 waiting for you");
    assert_eq!(a.filter_waiting.label().as_deref(), Some("Waiting · 2"));
    // collapsed group with waiting session shows waiting count pill
    a.collapsed.borrow_mut().insert("/b".into());
    *a.shape.borrow_mut() = None;
    a.rebuild();
    assert!(!a.rows.borrow().contains_key("b1"));
    let pb = a.project_rows.borrow().iter().find(|p| p.project == "/b").cloned().unwrap();
    assert_eq!(pb.count.label(), "1");
    assert!(pb.wait_pill.is_visible());
    assert_eq!(pb.wait_label.label(), "1");
    // filter by query matches inside collapsed group and shows filtered count ratio
    a.toggle_filter();
    a.filter_entry.set_text("hero");
    pump();
    assert!(a.rows.borrow().contains_key("b1"));
    assert!(!a.rows.borrow().contains_key("a1"));
    a.filter_entry.set_text("login");
    pump();
    let pa_filt = a.project_rows.borrow().iter().find(|p| p.project == "/a").cloned().unwrap();
    assert_eq!(pa_filt.count.label(), "1/2");
    // unmatched query shows empty-filter message
    a.filter_entry.set_text("zzzz-none");
    pump();
    assert_eq!(a.empty.label(), "No matching sessions");
    assert_eq!(a.side_stack.visible_child_name().as_deref(), Some("empty"));
    // waiting-only filter
    a.filter_entry.set_text("");
    a.filter_waiting.set_active(true);
    pump();
    assert!(a.rows.borrow().contains_key("a1"));
    assert!(!a.rows.borrow().contains_key("a2"));
    assert!(a.rows.borrow().contains_key("b1"));
    // closing the filter restores the full list; collapse/expand all works
    a.toggle_filter();
    pump();
    assert!(!a.filter_bar.is_visible());
    assert!(a.rows.borrow().contains_key("a2"));
    a.set_all_collapsed(true);
    assert!(a.rows.borrow().is_empty());
    a.set_all_collapsed(false);
    assert!(a.rows.borrow().contains_key("a2"));
    a.window.destroy();
}

fn sidebar_scroll_shadows_only_appear_when_overflowing_in_that_direction(e: &Env) {
    // Walk the ScrolledWindow's GSK render tree and report whether an undershoot
    // linear-gradient shadow is drawn at the top edge and/or the bottom edge.
    fn collect_gradients(node: &gtk::gsk::RenderNode, dy: f32, out: &mut Vec<(f32, f32)>) {
        if let Some(g) = node.downcast_ref::<gtk::gsk::LinearGradientNode>() {
            let b = g.bounds();
            out.push((b.y() + dy, b.y() + b.height() + dy));
        } else if let Some(c) = node.downcast_ref::<gtk::gsk::ContainerNode>() {
            for i in 0..c.n_children() {
                collect_gradients(&c.child(i), dy, out);
            }
        } else if let Some(t) = node.downcast_ref::<gtk::gsk::TransformNode>() {
            let p = t.transform().transform_point(&gtk::graphene::Point::new(0.0, 0.0));
            collect_gradients(&t.child(), dy + p.y(), out);
        } else if let Some(c) = node.downcast_ref::<gtk::gsk::ClipNode>() {
            collect_gradients(&c.child(), dy, out);
        } else if let Some(c) = node.downcast_ref::<gtk::gsk::RoundedClipNode>() {
            collect_gradients(&c.child(), dy, out);
        } else if let Some(o) = node.downcast_ref::<gtk::gsk::OpacityNode>() {
            collect_gradients(&o.child(), dy, out);
        }
    }

    let shadows = |sw: &gtk::ScrolledWindow| -> (bool, bool) {
        let w = sw.width() as f64;
        let h = sw.height() as f64;
        let snap = gtk::Snapshot::new();
        gtk::WidgetPaintable::new(Some(sw)).snapshot(&snap, w, h);
        let mut grads = Vec::new();
        if let Some(node) = snap.to_node() {
            collect_gradients(&node, 0.0, &mut grads);
        }
        let h32 = h as f32;
        let top = grads.iter().any(|&(y0, y1)| y0 <= 2.0 && y1 < h32 * 0.5);
        let bottom = grads.iter().any(|&(y0, y1)| y1 >= h32 - 2.0 && y0 > h32 * 0.5);
        (top, bottom)
    };

    // Short list: fits inside the sidebar, so neither top nor bottom shadow shows.
    e.sessions(
        r#"[{"name": "s1", "agent": "claude", "state": "running", "project": "/p", "started": 100}, {"name": "s2", "agent": "claude", "state": "running", "project": "/p", "started": 99}]"#,
    );
    let a = e.window();
    a.window.set_default_size(1200, 720);
    assert!(until(|| a.sessions.borrow().contains("s2")), "never listed");
    let sw = a.list.ancestor(gtk::ScrolledWindow::static_type()).and_downcast::<gtk::ScrolledWindow>().expect("sidebar ScrolledWindow");
    assert!(sw.has_css_class("sessions-scroll"));
    assert!(sw.has_css_class("undershoot-top"));
    assert!(sw.has_css_class("undershoot-bottom"));
    assert!(until(|| sw.height() > 0), "sidebar ScrolledWindow never allocated");
    pump();
    assert_eq!(shadows(&sw), (false, false), "shadows shown with no overflow");
    a.window.destroy();

    // Long list: overflows vertically; shadows track scroll direction cleanly.
    let items: Vec<String> = (1..=28)
        .map(|i| format!(r#"{{"name": "s{i}", "agent": "claude", "state": "running", "project": "/p", "started": {}}}"#, 200 - i))
        .collect();
    e.sessions(&format!("[{}]", items.join(",")));
    let a = e.window();
    a.window.set_default_size(1200, 520);
    assert!(until(|| a.sessions.borrow().contains("s28")), "long list never listed");
    let sw = a.list.ancestor(gtk::ScrolledWindow::static_type()).and_downcast::<gtk::ScrolledWindow>().expect("sidebar ScrolledWindow");
    let vadj = sw.vadjustment();
    assert!(until(|| sw.height() > 0 && vadj.upper() > vadj.page_size() + 40.0), "long list never overflowed");

    // At top: only bottom shadow shows.
    vadj.set_value(0.0);
    assert!(until(|| shadows(&sw) == (false, true)), "at top: {:?}", shadows(&sw));

    // Mid-scroll: both top and bottom shadows show.
    vadj.set_value((vadj.upper() - vadj.page_size()) / 2.0);
    assert!(until(|| shadows(&sw) == (true, true)), "mid-scroll: {:?}", shadows(&sw));

    // At bottom: only top shadow shows.
    vadj.set_value(vadj.upper() - vadj.page_size());
    assert!(until(|| shadows(&sw) == (true, false)), "at bottom: {:?}", shadows(&sw));

    a.window.destroy();
}

fn expanding_or_collapsing_a_group_keeps_the_sidebars_scroll_position(e: &Env) {
    let mut items = Vec::new();
    for g in 1..=8 {
        for s in 1..=3 {
            let id = g * 10 + s;
            items.push(format!(
                r#"{{"name": "s{id}", "agent": "claude", "state": "running", "project": "/p{g}", "started": {}}}"#,
                400 - id
            ));
        }
    }
    e.sessions(&format!("[{}]", items.join(",")));
    let a = e.window();
    a.window.set_default_size(1200, 520);
    assert!(until(|| a.sessions.borrow().contains("s83")), "groups never listed");
    let sw = a.list.ancestor(gtk::ScrolledWindow::static_type()).and_downcast::<gtk::ScrolledWindow>().expect("sidebar ScrolledWindow");
    let vadj = sw.vadjustment();
    assert!(until(|| sw.height() > 0 && vadj.upper() > vadj.page_size() + 200.0), "sidebar never overflowed");

    // Open a session near the top of the sidebar (the typical real-world state),
    // then scroll well down the sidebar to inspect and fold a lower group.
    a.show_session("s11", false);
    pump();
    let target = ((vadj.upper() - vadj.page_size()) * 0.65).round();
    vadj.set_value(target);
    pump();
    assert!((vadj.value() - target).abs() < 2.0, "did not scroll to target {target}, got {}", vadj.value());

    // Collapse /p6 by activating its project row (as a click or Enter does).
    let row = a.project_rows.borrow().iter().find(|p| p.project == "/p6").expect("p6 row").row.clone();
    row.grab_focus();
    pump();
    vadj.set_value(target);
    pump();
    row.emit_by_name::<()>("activate", &[]);
    let t0 = Instant::now();
    until(|| t0.elapsed() > Duration::from_millis(200));
    assert!(a.collapsed.borrow().contains("/p6"), "/p6 should be collapsed");
    let after_collapse = vadj.value();
    assert!(
        (after_collapse - target).abs() < 5.0,
        "collapsing /p6 moved the sidebar scroll: was {target}, now {after_collapse}"
    );
    let p6_after = a.project_rows.borrow().iter().find(|p| p.project == "/p6").expect("p6 row after collapse").row.clone();
    assert_eq!(
        a.list.focus_child().as_ref(),
        Some(p6_after.upcast_ref::<gtk::Widget>()),
        "focus should stay on the toggled /p6 heading"
    );

    // Expand /p6 again: scroll position and focus must stay put, not jump to 0.
    p6_after.emit_by_name::<()>("activate", &[]);
    let t1 = Instant::now();
    until(|| t1.elapsed() > Duration::from_millis(200));
    assert!(!a.collapsed.borrow().contains("/p6"), "/p6 should be expanded");
    let after_expand = vadj.value();
    assert!(
        (after_expand - after_collapse).abs() < 5.0,
        "expanding /p6 moved the sidebar scroll: was {after_collapse}, now {after_expand}"
    );
    let p6_expanded = a.project_rows.borrow().iter().find(|p| p.project == "/p6").expect("p6 row after expand").row.clone();
    assert_eq!(
        a.list.focus_child().as_ref(),
        Some(p6_expanded.upcast_ref::<gtk::Widget>()),
        "focus should stay on /p6 after expanding"
    );
    a.window.destroy();
}

fn the_changes_rail_stays_closed_when_widening_from_a_collapsed_window(e: &Env) {
    e.sessions(r#"[{"name": "s1", "agent": "claude", "state": "running", "project": "/p", "started": 100}]"#);
    let a = e.window();
    assert!(until(|| a.sessions.borrow().contains("s1")), "never listed");
    assert!(!a.overlay.shows_sidebar(), "rail opened on startup");
    assert!(!a.rail_toggle.is_active(), "toggle active on startup");

    // Collapsing and uncollapsing while closed (narrow -> maximized) leaves the rail closed.
    a.overlay.set_collapsed(true);
    pump();
    assert!(!a.overlay.shows_sidebar());
    a.overlay.set_collapsed(false);
    pump();
    assert!(!a.overlay.shows_sidebar(), "rail auto-opened on uncollapse");
    assert!(!a.rail_toggle.is_active(), "toggle activated on uncollapse");

    // Shrinking while open tucks the rail away, and widening again keeps it closed.
    a.rail_toggle.set_active(true);
    pump();
    assert!(a.overlay.shows_sidebar());
    a.overlay.set_collapsed(true);
    pump();
    assert!(!a.overlay.shows_sidebar(), "open rail stayed over content on collapse");
    assert!(!a.rail_toggle.is_active());
    a.overlay.set_collapsed(false);
    pump();
    assert!(!a.overlay.shows_sidebar(), "tucked rail reopened on uncollapse");

    // Opening the rail while collapsed (overlay mode) keeps it open when docking wide.
    a.overlay.set_collapsed(true);
    pump();
    a.rail_toggle.set_active(true);
    pump();
    assert!(a.overlay.shows_sidebar());
    a.overlay.set_collapsed(false);
    pump();
    assert!(a.overlay.shows_sidebar(), "open overlay rail closed when widening");
    assert!(a.rail_toggle.is_active());

    a.window.destroy();
}

fn main() {
    if std::env::var_os("WAYLAND_DISPLAY").is_none() && std::env::var_os("DISPLAY").is_none() {
        println!("skip: no display");
        return;
    }
    let dir = std::env::temp_dir().join(format!("pulsar-agents-gtk.{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("bin")).unwrap();
    std::fs::create_dir_all(dir.join("home")).unwrap();
    stand_ins(&dir);
    std::fs::write(dir.join("sessions.json"), "[]").unwrap();
    std::env::set_var("PATH", dir.join("bin"));
    std::env::set_var("PULSAR_CLI", dir.join("bin/pulsar"));
    std::env::set_var("SHELL", dir.join("bin/shell"));
    std::env::set_var("HOME", dir.join("home"));
    std::env::set_var("XDG_STATE_HOME", dir.join("home/.local/state"));
    std::env::set_var("XDG_DATA_HOME", dir.join("home/.local/share"));
    std::env::set_var("XDG_CACHE_HOME", dir.join("home/.cache"));
    std::env::set_var("PULSAR_AGENT_TMUX_SOCKET", "pulsar-agents-test");
    std::env::set_var("PULSAR_SANDBOX_HOMES", dir.join("box"));
    if adw::init().is_err() {
        println!("skip: no GTK 4 and libadwaita here");
        return;
    }
    let css = gtk::CssProvider::new();
    let css_errors = Rc::new(RefCell::new(Vec::<String>::new()));
    let ce = css_errors.clone();
    css.connect_parsing_error(move |_, sec, err| {
        ce.borrow_mut().push(format!("{sec:?}: {err}"));
    });
    css.load_from_string(pulsar_agents::logic::CSS);
    assert!(css_errors.borrow().is_empty(), "CSS parse errors: {:?}", css_errors.borrow());
    gtk::style_context_add_provider_for_display(&gdk::Display::default().unwrap(), &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    let app = adw::Application::builder().application_id("digital.arclight.Pulsar.AgentsTest").flags(gtk::gio::ApplicationFlags::NON_UNIQUE).build();
    app.register(None::<&gtk::gio::Cancellable>).expect("register");
    let e = Env { dir: dir.clone(), app };
    let cases: Vec<Case> = vec![
        ("Preferences: phones are listed, and Pair a Phone shows the code until the phone uses it ...", preferences_phones_are_listed_and_pair_a_phone_shows_the_code_until_the_phone_uses_it_closing_first_cancels_it),
        ("the narrowed list is 70 wide ...", the_narrowed_list_is_70_wide_a_banner_that_isnt_shown_takes_no_room_in_it),
        ("bottom bars share one height when expanded ...", bottom_bars_share_one_height_when_expanded_and_compact_footer_does_not_stretch_status_bar),
        ("sidebar v2 shows agent tags, context %, counts, and filters ...", sidebar_v2_shows_agent_tags_context_pct_project_counts_and_filters_sessions),
        ("sidebar scroll shadows only appear when overflowing in that direction ...", sidebar_scroll_shadows_only_appear_when_overflowing_in_that_direction),
        ("expanding or collapsing a group keeps the sidebar's scroll position", expanding_or_collapsing_a_group_keeps_the_sidebars_scroll_position),
        ("commenting on a diff line ...", commenting_on_a_diff_line_the_footer_names_the_cursors_line_a_right_click_or_enter_on_a_changed_line_opens_the_comment_for_it_never_on_a_header),
        ("the Changes rail shows only the newest answer ...", the_changes_rail_shows_only_the_newest_answer_an_earlier_scopes_file_list_or_an_earlier_files_diff_that_answers_late_is_dropped),
        ("the Changes rail stays closed when widening from a collapsed window", the_changes_rail_stays_closed_when_widening_from_a_collapsed_window),
        ("the app: a renamed session's icon ...", the_app_a_renamed_sessions_icon_comes_from_its_icon_seed_else_its_name),
        ("a terminal's right-click menu ...", a_terminals_right_click_menu_copy_once_something_is_selected_paste_select_all_only_in_a_shell_which_keeps_its_own_scrollback),
        ("a terminal's hyperlinks, regex URLs, search, and OSC 9;4 progress work in VTE ...", a_terminals_hyperlinks_regex_urls_search_and_osc_progress_work_in_vte),
        ("a row's classes are touched only when its state changes ...", a_rows_classes_are_touched_only_when_its_state_changes_so_a_poll_doesnt_restyle_every_row),
        ("the shell panel: a hidden shell ... marks its tab ...", the_shell_panel_a_hidden_shell_that_finishes_a_command_or_rings_marks_its_tab_and_the_button_looking_clears_it),
        ("the shell panel is shown or hidden per session ...", the_shell_panel_is_shown_or_hidden_per_session_as_you_left_it_there_the_sessions_own_focus_stands_on_switching),
        ("shell tabs support cycling, custom titles, cwd inheritance, expand, and clean close", shell_tabs_support_cycling_custom_titles_cwd_inheritance_expand_and_clean_close),
        ("moving in the sidebar ...", moving_in_the_sidebar_up_and_down_within_its_group_a_group_among_groups_alt_arrows_in_the_list_move_it_the_order_is_kept),
        ("the Inbox's keys ...", the_inboxs_keys_j_and_k_move_x_ticks_p_pastes_into_its_session_u_flips_read_delete_deletes_never_while_typing_in_search),
        ("the launcher looks up the repository's branch names ...", the_launcher_looks_up_the_repositorys_branch_names_when_the_folder_is_chosen_off_the_windows_thread_and_start_uses_them_without_asking_git_again),
    ];
    let only = std::env::args().nth(1).filter(|a| !a.starts_with('-'));
    let mut failed = 0;
    for (name, f) in cases {
        if only.as_deref().is_some_and(|o| !name.contains(o)) {
            continue;
        }
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(&e)));
        pump();
        println!("test {name} ... {}", if r.is_ok() { "ok" } else { "FAILED" });
        failed += r.is_err() as i32;
    }
    let _ = std::fs::remove_dir_all(&dir);
    if failed > 0 {
        println!("{failed} failed");
        std::process::exit(1);
    }
    println!("test result: ok");
}
