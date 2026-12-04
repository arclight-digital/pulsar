//! gate-popover: HARNESS FIXTURE: a libadwaita window whose menu button's
//! popover opens on request, so the glass scenario has a GTK popover without
//! a pointer. The request is the app's own `popup` action over D-Bus
//! (`popdown` closes it):
//!
//!   gdbus call --session --dest digital.arclight.GatePopover \
//!     --object-path /digital/arclight/GatePopover \
//!     --method org.gtk.Actions.Activate popup [] {}
//!
//! (Port of tests/theme-gate/fixtures/popover.py.)
use adw::prelude::*;
use std::cell::RefCell;
use std::rc::Rc;

const APP_ID: &str = "digital.arclight.GatePopover";

fn main() -> gtk::glib::ExitCode {
    let argv: Vec<String> = std::env::args().collect();
    let app = adw::Application::builder().application_id(APP_ID).build();
    let button: Rc<RefCell<Option<gtk::MenuButton>>> = Rc::new(RefCell::new(None));
    for (name, up) in [("popup", true), ("popdown", false)] {
        let act = gtk::gio::SimpleAction::new(name, None);
        let b = button.clone();
        act.connect_activate(move |_, _| {
            if let Some(b) = b.borrow().as_ref() {
                if up {
                    b.popup()
                } else {
                    b.popdown()
                }
            }
        });
        app.add_action(&act);
    }
    let b = button.clone();
    app.connect_activate(move |app| {
        let win = match app.active_window() {
            Some(w) => w,
            None => {
                let win = adw::ApplicationWindow::builder()
                    .application(app)
                    .title("Popover")
                    .default_width(700)
                    .default_height(500)
                    .build();
                let tv = adw::ToolbarView::new();
                let head = adw::HeaderBar::new();
                let menu = gtk::gio::Menu::new();
                for label in ["New Window", "Preferences", "Keyboard Shortcuts", "About"] {
                    menu.append(Some(label), Some("app.none"));
                }
                let button = gtk::MenuButton::builder().icon_name("open-menu-symbolic").menu_model(&menu).build();
                head.pack_end(&button);
                tv.add_top_bar(&head);
                tv.set_content(Some(&adw::StatusPage::builder().title("Popover fixture").build()));
                win.set_content(Some(&tv));
                *b.borrow_mut() = Some(button);
                win.upcast()
            }
        };
        win.present();
    });
    app.run_with_args(&argv[..1])
}
