//! gtk-css-parse: GTK's own parser on a gtk.css (tests/theme.bats): its parse
//! errors, and whether the backdrop-filter glass survived, beside whether
//! this GTK (4.22 and later) has backdrop-filter at all.
//!
//!     gtk-css-parse <gtk.css>
//!
//! prints
//!
//!     errors: ['<message>', ...]
//!     gated: <kept> <GTK has it>          (True or False each, as Python's)
//!
//! GTK's CSS parser needs a display: without one this says so and exits 1
//! rather than crash (the original segfaulted there).
//!
//! (Port of tests/fixtures/gtk-css-parse.py; the same two lines.)
use std::cell::RefCell;
use std::process::exit;
use std::rc::Rc;

/// A string as Python's repr writes it.
fn py_str(s: &str) -> String {
    let q = if s.contains('\'') && !s.contains('"') { '"' } else { '\'' };
    let mut o = String::from(q);
    for c in s.chars() {
        match c {
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if c == q => {
                o.push('\\');
                o.push(c)
            }
            c if (c as u32) < 0x20 || c as u32 == 0x7f => o.push_str(&format!("\\x{:02x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push(q);
    o
}

fn py_bool(b: bool) -> &'static str {
    if b {
        "True"
    } else {
        "False"
    }
}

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
    let list = errs.borrow().iter().map(|m| py_str(m)).collect::<Vec<_>>().join(", ");
    println!("errors: [{list}]");
    let kept = p.to_str().contains("backdrop-filter");
    let has = (gtk::major_version(), gtk::minor_version()) >= (4, 22);
    println!("gated: {} {}", py_bool(kept), py_bool(has));
}
