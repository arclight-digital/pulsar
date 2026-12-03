//! The screenshot, asked of the desktop portal over the session bus, as the
//! original asked it through Gio: an interactive Screenshot call, and its
//! Response signal on the request path the portal derives from our unique
//! name and handle token, subscribed to before the call (the portal may
//! answer before the call returns).

use glib::translate::ToGlibPtr;
use glib::variant::DictEntry;
use glib::prelude::ToVariant;
use glib::{Variant, VariantTy};
use std::cell::RefCell;
use std::rc::Rc;

/// The portal's "uri" result, as PyGObject unpacked it: a string, a
/// boolean or a number (each of which urlparse refuses, unless it is false
/// or zero), something else, or nothing.
#[derive(Debug, Clone, PartialEq)]
pub enum Uri {
    None,
    Str(String),
    Scalar { type_name: &'static str, truthy: bool },
    Other { truthy: bool },
}

impl Uri {
    /// Python's type name for a value urlparse can't take.
    pub fn type_name(&self) -> &'static str {
        match self {
            Uri::Scalar { type_name, .. } => type_name,
            _ => "object",
        }
    }
}

/// str() of a GLib.Error as PyGObject gives it: "domain: message (code)".
pub fn gerror_text(e: &glib::Error) -> String {
    let p: *const glib::ffi::GError = e.to_glib_none().0;
    let code = unsafe { (*p).code };
    format!("{}: {} ({code})", e.domain().as_str(), e.message())
}

fn unpack_uri(v: &Variant) -> Uri {
    let t = v.type_().as_str().to_string();
    match t.as_str() {
        "s" | "o" | "g" => Uri::Str(v.str().unwrap_or_default().to_string()),
        "b" => Uri::Scalar { type_name: "bool", truthy: v.get::<bool>().unwrap_or(false) },
        // an integer is zero when all its bytes are
        "y" | "n" | "q" | "i" | "u" | "x" | "t" | "h" => Uri::Scalar { type_name: "int", truthy: v.data().iter().any(|&b| b != 0) },
        "d" => Uri::Scalar { type_name: "float", truthy: v.get::<f64>().unwrap_or(0.0) != 0.0 },
        "v" => v.as_variant().map_or(Uri::None, |inner| unpack_uri(&inner)),
        _ => Uri::Other { truthy: v.is_container() && v.n_children() > 0 },
    }
}

/// The Response's (code, results["uri"]), or None for a signal of another
/// shape (in the original its handler raised, PyGObject printed that, and
/// the loop kept waiting).
fn response(params: &Variant) -> Option<(u32, Uri)> {
    if params.type_().as_str() != "(ua{sv})" {
        return None;
    }
    let code = params.child_value(0).get::<u32>()?;
    let results = params.child_value(1);
    // a dict keeps the last of a repeated key
    let mut uri = Uri::None;
    for i in 0..results.n_children() {
        let entry = results.child_value(i);
        if entry.child_value(0).str() == Some("uri") {
            uri = entry.child_value(1).as_variant().map_or(Uri::None, |v| unpack_uri(&v));
        }
    }
    Some((code, uri))
}

/// Ask for an interactive screenshot and wait for the answer: Ok((code,
/// uri)), or Err with the text of what Python raised on the way.
pub fn ask() -> Result<(u32, Uri), String> {
    let bus = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).map_err(|e| gerror_text(&e))?;
    let token = format!("pulsar_screen_{}", std::process::id());
    let unique = bus.unique_name().ok_or_else(|| "'NoneType' object is not subscriptable".to_string())?;
    let sender: String = unique.chars().skip(1).collect::<String>().replace('.', "_");
    let handle = format!("/org/freedesktop/portal/desktop/request/{sender}/{token}");
    let main_loop = glib::MainLoop::new(None, false);
    let got: Rc<RefCell<Option<(u32, Uri)>>> = Rc::new(RefCell::new(None));
    let (l, g) = (main_loop.clone(), got.clone());
    // subscribed before the call: the portal may answer before call_sync returns
    #[allow(deprecated)]
    let sub = bus.signal_subscribe(
        Some("org.freedesktop.portal.Desktop"),
        Some("org.freedesktop.portal.Request"),
        Some("Response"),
        Some(&handle),
        None,
        gio::DBusSignalFlags::NONE,
        move |_, _, _, _, _, params| {
            if let Some(r) = response(params) {
                *g.borrow_mut() = Some(r);
                l.quit();
            }
        },
    );
    // a{sv} in the order the original's dict had it
    let sv = VariantTy::new("{sv}").unwrap();
    let options = Variant::array_from_iter_with_type(
        sv,
        [
            DictEntry::new("handle_token", token.to_variant()).to_variant(),
            DictEntry::new("interactive", true.to_variant()).to_variant(),
        ],
    );
    let args = Variant::tuple_from_iter(["".to_variant(), options]);
    let call = bus.call_sync(
        Some("org.freedesktop.portal.Desktop"),
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.Screenshot",
        "Screenshot",
        Some(&args),
        Some(VariantTy::new("(o)").unwrap()),
        gio::DBusCallFlags::NONE,
        -1,
        gio::Cancellable::NONE,
    );
    if let Err(e) = call {
        #[allow(deprecated)]
        bus.signal_unsubscribe(sub);
        return Err(gerror_text(&e));
    }
    main_loop.run();
    #[allow(deprecated)]
    bus.signal_unsubscribe(sub);
    let r = got.borrow_mut().take();
    Ok(r.unwrap_or((u32::MAX, Uri::None)))
}
