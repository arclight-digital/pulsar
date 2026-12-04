//! gate-notes: HARNESS FIXTURE: a minimal libadwaita app that behaves like a
//! GNOME editor on quit -- app.quit with unsaved text raises "Save changes?"
//! and does NOT exit. `--dirty` starts it with unsaved text (no keyboard
//! needed).
//!
//! (Port of tests/theme-gate/fixtures/notes.py.)
use adw::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;

const APP_ID: &str = "digital.arclight.GateNotes";

fn main() -> gtk::glib::ExitCode {
    let argv: Vec<String> = std::env::args().collect();
    let dirty = argv.iter().any(|a| a == "--dirty");
    let app = adw::Application::builder().application_id(APP_ID).build();
    let buf: Rc<RefCell<Option<gtk::TextBuffer>>> = Rc::new(RefCell::new(None));

    let quit = gtk::gio::SimpleAction::new("quit", None);
    let (a, b) = (app.clone(), buf.clone());
    quit.connect_activate(move |_, _| {
        let modified = b.borrow().as_ref().map(|b| b.is_modified()).unwrap_or(false);
        if !modified {
            a.quit();
            return;
        }
        let d = adw::AlertDialog::new(Some("Save Changes?"), Some("Open documents contain unsaved changes."));
        d.add_response("cancel", "Cancel");
        d.add_response("discard", "Discard");
        d.add_response("save", "Save");
        d.set_response_appearance("discard", adw::ResponseAppearance::Destructive);
        d.set_response_appearance("save", adw::ResponseAppearance::Suggested);
        d.present(a.active_window().as_ref());
    });
    app.add_action(&quit);

    let b = buf.clone();
    app.connect_activate(move |app| {
        let win = match app.active_window() {
            Some(w) => w,
            None => {
                let win = adw::ApplicationWindow::builder()
                    .application(app)
                    .title("Notes")
                    .default_width(900)
                    .default_height(600)
                    .build();
                let tv = adw::ToolbarView::new();
                tv.add_top_bar(&adw::HeaderBar::new());
                let text = gtk::TextBuffer::new(None);
                text.set_text(if dirty { "Draft: the theme switch must never eat this paragraph.\n" } else { "" });
                text.set_modified(dirty);
                let view = gtk::TextView::builder().buffer(&text).top_margin(18).left_margin(18).build();
                tv.set_content(Some(&view));
                win.set_content(Some(&tv));
                *b.borrow_mut() = Some(text);
                win.upcast()
            }
        };
        win.present();
    });
    app.run_with_args(&argv[..1])
}
