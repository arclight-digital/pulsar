//! gate-sheets: HARNESS FIXTURE: a libadwaita window over a busy page, with
//! a dialog inside it (an in-window sheet, which only GTK's own
//! backdrop-filter can blur) and, with --float, a floating alert: libadwaita
//! floats a dialog in a window of its own when its parent is a plain
//! GtkWindow (the "Tool" window here), so Mutter makes it a dialog and the
//! Shell's glass is behind it. The sheets scenario shoots it.
//!
//!   gate-sheets [--float]
//!
//! (Port of tests/theme-gate/fixtures/sheets.py.)
use adw::prelude::*;

const APP_ID: &str = "digital.arclight.GateSheets";
// a page busy enough that the sheet's glass has something to show: bright
// and dark blocks, colors, and text
const BLOCKS: [&str; 8] = ["#f5f5f5", "#1e1e1e", "#e01b24", "#2ec27e", "#3584e4", "#f6d32d", "#9141ac", "#ff7800"];

fn activate(app: &adw::Application, floating: bool) {
    let win = adw::ApplicationWindow::builder()
        .application(app)
        .title("Sheets")
        .default_width(900)
        .default_height(640)
        .build();
    let tv = adw::ToolbarView::new();
    tv.add_top_bar(&adw::HeaderBar::new());
    let bx = gtk::Box::builder()
        .orientation(gtk::Orientation::Vertical)
        .spacing(12)
        .margin_top(18)
        .margin_bottom(18)
        .margin_start(18)
        .margin_end(18)
        .build();
    let grid = gtk::Grid::builder().column_spacing(8).row_spacing(8).column_homogeneous(true).build();
    let css = gtk::CssProvider::new();
    let sheet: String =
        BLOCKS.iter().enumerate().map(|(i, c)| format!(".blk{i} {{ background: {c}; min-height: 150px; }}")).collect();
    css.load_from_string(&sheet);
    gtk::style_context_add_provider_for_display(&WidgetExt::display(&win), &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    for i in 0..BLOCKS.len() {
        let b = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        b.add_css_class(&format!("blk{i}"));
        grid.attach(&b, (i % 4) as i32, (i / 4) as i32, 1, 1);
    }
    let lst = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::None).build();
    lst.add_css_class("boxed-list");
    for t in ["Wi-Fi", "Bluetooth", "Displays", "Sound", "Power"] {
        lst.append(&adw::ActionRow::builder().title(t).subtitle("The quick brown fox jumps over the lazy dog").build());
    }
    bx.append(&lst);
    bx.append(&grid);
    let view = gtk::TextView::builder().editable(false).vexpand(true).build();
    let line = format!("{}\n", "A view: the content pane of an editor or a list. ".repeat(4));
    view.buffer().set_text(&line.repeat(14));
    bx.append(&view);
    tv.set_content(Some(&bx));
    win.set_content(Some(&tv));
    win.present();

    let sheet = adw::Dialog::builder().title("Preferences").content_width(420).content_height(360).build();
    let st = adw::ToolbarView::new();
    st.add_top_bar(&adw::HeaderBar::new());
    let page = adw::PreferencesPage::new();
    let grp = adw::PreferencesGroup::builder().title("Appearance").build();
    for t in ["Dark Style", "Glass", "Lighting"] {
        grp.add(&adw::SwitchRow::builder().title(t).active(true).build());
    }
    page.add(&grp);
    st.set_content(Some(&page));
    sheet.set_child(Some(&st));
    sheet.present(Some(&win));
    if floating {
        let alert = adw::AlertDialog::new(
            Some("Discard changes?"),
            Some("A floating dialog: a window of its own over its parent."),
        );
        alert.add_response("cancel", "Cancel");
        alert.add_response("discard", "Discard");
        alert.set_response_appearance("discard", adw::ResponseAppearance::Destructive);
        let tool = gtk::Window::builder().application(app).title("Tool").default_width(640).default_height(420).build();
        tool.set_child(Some(&gtk::Label::new(Some("A plain window, the alert's parent"))));
        tool.present();
        alert.present(Some(&tool));
    }
}

fn main() -> gtk::glib::ExitCode {
    let argv: Vec<String> = std::env::args().collect();
    let floating = argv.iter().any(|a| a == "--float");
    let app = adw::Application::builder().application_id(APP_ID).build();
    app.connect_activate(move |app| activate(app, floating));
    app.run_with_args(&argv[..1])
}
