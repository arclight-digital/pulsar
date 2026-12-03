//! The Changes rail's diff view, which needs GTK: only with a display (a
//! private headless mutter), never bare; without one it skips, as in the
//! image build. Its own binary, as GTK keeps to the thread that started it.
//! The Text Editor scheme is read through a stand-in `timeout` (the app
//! runs `timeout 2 dconf read ...`): the PATH holds only that.

use gtk::prelude::*;
use gtk4 as gtk;
use pulsar_agents::app::rail::Rail;
use pulsar_agents::app::sourceview;
use pulsar_gui::json::loads;
use std::cell::RefCell;
use std::rc::{Rc, Weak};

#[test]
fn commenting_on_a_diff_line_the_footer_names_the_cursors_line_a_right_click_or_enter_on_a_changed_line_opens_the_comment_for_it_never_on_a_header() {
    if std::env::var_os("WAYLAND_DISPLAY").is_none() && std::env::var_os("DISPLAY").is_none() {
        eprintln!("skip: no display");
        return;
    }
    let bin = std::env::temp_dir().join(format!("pulsar-agents-diffview.{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&bin);
    std::fs::create_dir_all(&bin).unwrap();
    let stand_in = bin.join("timeout");
    std::fs::write(&stand_in, "#!/bin/sh\necho \"$*\" >> \"${0%/*}/calls\"\necho \"'kate'\"\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&stand_in, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::env::set_var("PATH", &bin);
    if libadwaita::init().is_err() {
        eprintln!("skip: no GTK 4 and libadwaita here");
        return;
    }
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
    assert_eq!(std::fs::read_to_string(bin.join("calls")).unwrap(), "2 dconf read /org/gnome/TextEditor/style-scheme\n");
    if sourceview::buffer().type_().name() == "GtkSourceBuffer" {
        assert_eq!(rail.view.type_().name(), "GtkSourceView");
        assert_eq!(sourceview::language_id(&rail.buffer).as_deref(), Some("diff"));
        let dark = libadwaita::StyleManager::default().is_dark();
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
    assert_eq!(rail.comment_button.tooltip_text().as_deref(), Some("Comment: click a changed line first"));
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
    assert!(rail.view_key(gtk::gdk::Key::Return, gtk::gdk::ModifierType::empty()));
    assert_eq!(rail.comment_entry.placeholder_text().as_deref(), Some("Comment on src/a.rs:10"));
    assert!(!rail.view_key(gtk::gdk::Key::KP_Enter, gtk::gdk::ModifierType::CONTROL_MASK));
    rail.buffer.place_cursor(&rail.buffer.start_iter());
    assert!(!rail.view_key(gtk::gdk::Key::Return, gtk::gdk::ModifierType::empty()));
    // no comment text, or nothing to put it in: kept
    rail.comment_on_line(5);
    rail.comment_entry.set_text("   ");
    rail.comment();
    assert_eq!(added.borrow().len(), 1);

    // a file's diff as the CLI gives it: shown, tinted line by line, the cursor at its start
    *rail.s.borrow_mut() = loads(r#"{"name": "s1"}"#);
    *rail.path.borrow_mut() = Some("src/a.rs".into());
    let gen = rail.diff_gen.get();
    let diff2 = "diff --git a/b.txt b/b.txt\n--- a/b.txt\n+++ b/b.txt\n@@ -1,2 +1,2 @@\n-old\n+new\n same\n";
    rail.diff(true, diff2, "s1", Some("src/a.rs"), gen);
    let (s, e) = rail.buffer.bounds();
    assert_eq!(rail.buffer.text(&s, &e, false), diff2);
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
    // a stale answer (another file, or an older ask) is dropped
    rail.diff(true, "stale", "s1", Some("other"), gen);
    rail.diff(true, "stale", "s1", Some("src/a.rs"), gen + 7);
    let (s, e) = rail.buffer.bounds();
    assert_eq!(rail.buffer.text(&s, &e, false), diff2);
    win.destroy();
    let _ = std::fs::remove_dir_all(&bin);
}
