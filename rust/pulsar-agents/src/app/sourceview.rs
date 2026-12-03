//! GtkSourceView 5, the part the Changes rail's diff view uses: the View
//! and the Buffer (as the GtkTextView and GtkTextBuffer they are), the
//! LanguageManager's "diff" language and the StyleSchemeManager's schemes.
//! Fedora packages no sourceview5 crate, so these are the system
//! library's own functions, opened at run time (the toolchain the app is
//! built in has no libgtksourceview-5; the image has it, and the original
//! imported GtkSource from it through PyGObject). Everything else on the
//! two objects is GtkTextView's and GtkTextBuffer's, through gtk4-rs.
//!
//! Without the library the view is a plain GtkTextView on a plain buffer:
//! the same text, line numbers and comments, without the diff language's
//! colors. (The original could not start without it.)

use gtk::glib::{self, translate::*};
use gtk::prelude::*;
use gtk4 as gtk;
use std::ffi::{c_char, c_void, CString};
use std::sync::OnceLock;

type GType = glib::ffi::GType;

struct Lib {
    buffer_get_type: unsafe extern "C" fn() -> GType,
    view_get_type: unsafe extern "C" fn() -> GType,
    language_manager_get_default: unsafe extern "C" fn() -> *mut c_void,
    language_manager_get_language: unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void,
    buffer_set_language: unsafe extern "C" fn(*mut c_void, *mut c_void),
    style_scheme_manager_get_default: unsafe extern "C" fn() -> *mut c_void,
    style_scheme_manager_get_scheme: unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_void,
    buffer_set_style_scheme: unsafe extern "C" fn(*mut c_void, *mut c_void),
}

static LIB: OnceLock<Option<Lib>> = OnceLock::new();

/// The library, opened and initialised (gtk_source_init, as PyGObject's
/// GtkSource override does on import) the first time it is asked for; GTK
/// must be initialised by then. None if the system has none.
fn lib() -> Option<&'static Lib> {
    LIB.get_or_init(|| unsafe {
        let h = libc::dlopen(c"libgtksourceview-5.so.0".as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL);
        if h.is_null() {
            return None;
        }
        macro_rules! sym {
            ($name:literal) => {{
                let p = libc::dlsym(h, concat!($name, "\0").as_ptr() as *const c_char);
                if p.is_null() {
                    return None;
                }
                std::mem::transmute::<*mut c_void, _>(p)
            }};
        }
        let init: unsafe extern "C" fn() = sym!("gtk_source_init");
        let lib = Lib {
            buffer_get_type: sym!("gtk_source_buffer_get_type"),
            view_get_type: sym!("gtk_source_view_get_type"),
            language_manager_get_default: sym!("gtk_source_language_manager_get_default"),
            language_manager_get_language: sym!("gtk_source_language_manager_get_language"),
            buffer_set_language: sym!("gtk_source_buffer_set_language"),
            style_scheme_manager_get_default: sym!("gtk_source_style_scheme_manager_get_default"),
            style_scheme_manager_get_scheme: sym!("gtk_source_style_scheme_manager_get_scheme"),
            buffer_set_style_scheme: sym!("gtk_source_buffer_set_style_scheme"),
        };
        init();
        Some(lib)
    })
    .as_ref()
}

/// GtkSource.Buffer(): a GtkSourceBuffer, as the GtkTextBuffer it is
pub fn buffer() -> gtk::TextBuffer {
    match lib() {
        Some(l) => {
            let t: glib::Type = unsafe { from_glib((l.buffer_get_type)()) };
            glib::Object::with_type(t).downcast::<gtk::TextBuffer>().expect("GtkSourceBuffer is a GtkTextBuffer")
        }
        None => gtk::TextBuffer::new(None),
    }
}

/// GtkSource.View(buffer=buffer, <props>): a GtkSourceView, as the
/// GtkTextView it is, made with those properties as the original's
/// keywords made it.
pub fn view(buffer: &gtk::TextBuffer, props: &[(&str, glib::Value)]) -> gtk::TextView {
    let t: glib::Type = match lib() {
        Some(l) => unsafe { from_glib((l.view_get_type)()) },
        None => gtk::TextView::static_type(),
    };
    let mut b = glib::Object::builder_with_type(t).property("buffer", buffer.to_value());
    for (k, v) in props {
        b = b.property(k, v.clone());
    }
    b.build().downcast::<gtk::TextView>().expect("GtkSourceView is a GtkTextView")
}

/// LanguageManager.get_default().get_language(id), set on the buffer if
/// there is one. Whether it was.
pub fn set_language(buffer: &gtk::TextBuffer, id: &str) -> bool {
    let (Some(l), Ok(id)) = (lib(), CString::new(id)) else { return false };
    unsafe {
        let lang = (l.language_manager_get_language)((l.language_manager_get_default)(), id.as_ptr());
        if lang.is_null() {
            return false;
        }
        (l.buffer_set_language)(buffer.as_ptr() as *mut c_void, lang);
    }
    true
}

/// StyleSchemeManager.get_default().get_scheme(id), set on the buffer if
/// there is one. Whether it was.
pub fn set_scheme(buffer: &gtk::TextBuffer, id: &str) -> bool {
    let (Some(l), Ok(id)) = (lib(), CString::new(id)) else { return false };
    unsafe {
        let sch = (l.style_scheme_manager_get_scheme)((l.style_scheme_manager_get_default)(), id.as_ptr());
        if sch.is_null() {
            return false;
        }
        (l.buffer_set_style_scheme)(buffer.as_ptr() as *mut c_void, sch);
    }
    true
}

/// The buffer's scheme's id, for the tests ("style-scheme", a
/// GtkSourceStyleScheme, whose "id" is a string); None without one.
pub fn scheme_id(buffer: &gtk::TextBuffer) -> Option<String> {
    buffer.find_property("style-scheme")?;
    let sch = buffer.property::<Option<glib::Object>>("style-scheme")?;
    sch.property::<Option<String>>("id")
}

/// The buffer's language's id ("language"'s "id"); None without one.
pub fn language_id(buffer: &gtk::TextBuffer) -> Option<String> {
    buffer.find_property("language")?;
    let lang = buffer.property::<Option<glib::Object>>("language")?;
    lang.property::<Option<String>>("id")
}
