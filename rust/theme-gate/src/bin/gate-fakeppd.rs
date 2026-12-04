//! gate-fakeppd: HARNESS FIXTURE: a stand-in power-profiles-daemon on the
//! gate's own stand-in system bus (never the host's):
//! org.freedesktop.UPower.PowerProfiles with an ActiveProfile the scenario
//! sets through Properties.Set, as powerprofilesctl does, and a
//! PropertiesChanged for each change.
//!
//! (Port of tests/theme-gate/fixtures/fakeppd.py.)
use gio::prelude::*;
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

const NAME: &str = "org.freedesktop.UPower.PowerProfiles";
const PATH: &str = "/org/freedesktop/UPower/PowerProfiles";

fn main() {
    let xml = format!(
        "<node><interface name=\"{NAME}\">\n  <property name=\"ActiveProfile\" type=\"s\" access=\"readwrite\"/>\n</interface></node>"
    );
    let info = gio::DBusNodeInfo::for_xml(&xml).expect("fixed XML");
    let iface = info.interfaces()[0].clone();
    let state: Rc<RefCell<HashMap<String, glib::Variant>>> =
        Rc::new(RefCell::new(HashMap::from([("ActiveProfile".to_string(), "balanced".to_variant())])));
    let _owner = gio::bus_own_name(
        gio::BusType::System,
        NAME,
        gio::BusNameOwnerFlags::NONE,
        move |conn, _name| {
            let (get, set) = (state.clone(), state.clone());
            let _ = conn
                .register_object(PATH, &iface)
                .property(move |_conn, _sender, _path, _iface, prop| {
                    get.borrow().get(prop).cloned().unwrap_or_else(|| "".to_variant())
                })
                .set_property(move |conn, _sender, path, iface, prop, value| {
                    set.borrow_mut().insert(prop.to_string(), value.clone());
                    let changed: HashMap<String, glib::Variant> = HashMap::from([(prop.to_string(), value)]);
                    let args = (iface.to_string(), changed, Vec::<String>::new()).to_variant();
                    let _ = conn.emit_signal(
                        None,
                        path,
                        "org.freedesktop.DBus.Properties",
                        "PropertiesChanged",
                        Some(&args),
                    );
                    true
                })
                .build();
        },
        |_, _| {},
        |_, _| {},
    );
    glib::MainLoop::new(None, false).run();
}
