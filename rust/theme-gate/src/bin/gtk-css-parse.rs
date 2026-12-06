//! gtk-css-parse: GTK's own parser on a gtk.css (tests/theme.bats): its parse
//! errors, and whether the backdrop-filter glass survived, beside whether
//! this GTK (4.22 and later) has backdrop-filter at all.
//!
//!     gtk-css-parse <gtk.css>
//!
//! prints
//!
//!     errors: ["<message>", ...]
//!     gated: <kept> <GTK has it>          (true or false each)
//!
//! GTK's CSS parser needs a display: without one this says so and exits 1
//! rather than crash.
use std::cell::RefCell;
use std::process::exit;
use std::rc::Rc;

fn main() {
    let Some(path) = std::env::args().nth(1) else {
        eprintln!("usage: gtk-css-parse <gtk.css>");
        exit(2);
    };
    if gtk::init().is_err() {
        eprintln!("gtk-css-parse: GTK could not open a display");
        exit(1);
    }
    let p = gtk::CssProvider::new();
    let errs = Rc::new(RefCell::new(Vec::<String>::new()));
    let e = errs.clone();
    p.connect_parsing_error(move |_p, _section, err| e.borrow_mut().push(err.message().to_string()));
    p.load_from_path(&path);
    println!("errors: {:?}", errs.borrow());
    let kept = p.to_str().contains("backdrop-filter");
    let has = (gtk::major_version(), gtk::minor_version()) >= (4, 22);
    println!("gated: {kept} {has}");
}
