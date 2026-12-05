//! The screenshot, asked of the desktop portal over the session bus through
//! Gio: an interactive Screenshot call, and its
//! Response signal on the request path the portal derives from our unique
//! name and handle token, subscribed to before the call (the portal may
//! answer before the call returns).

use glib::variant::DictEntry;
use glib::prelude::ToVariant;
use glib::{Variant, VariantTy};
use std::cell::RefCell;
use std::rc::Rc;

/// The Response's (code, results["uri"]); None for a signal of another shape
fn response(params: &Variant) -> Option<(u32, Option<String>)> {
    let (code, results) = params.get::<(u32, glib::VariantDict)>()?;
    Some((code, results.lookup::<String>("uri").ok().flatten()))
}

/// Ask for an interactive screenshot and wait for the answer: Ok((code,
/// uri)), or Err with GLib's message for what went wrong.
pub fn ask() -> Result<(u32, Option<String>), String> {
    let bus = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).map_err(|e| e.message().to_string())?;
    let token = format!("pulsar_screen_{}", std::process::id());
    let unique = bus.unique_name().ok_or_else(|| "the session bus gave this program no name".to_string())?;
    let sender: String = unique.chars().skip(1).collect::<String>().replace('.', "_");
    let handle = format!("/org/freedesktop/portal/desktop/request/{sender}/{token}");
    let main_loop = glib::MainLoop::new(None, false);
    let got: Rc<RefCell<Option<(u32, Option<String>)>>> = Rc::new(RefCell::new(None));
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
        return Err(e.message().to_string());
    }
    main_loop.run();
    #[allow(deprecated)]
    bus.signal_unsubscribe(sub);
    let r = got.borrow_mut().take();
    Ok(r.unwrap_or((u32::MAX, None)))
}
