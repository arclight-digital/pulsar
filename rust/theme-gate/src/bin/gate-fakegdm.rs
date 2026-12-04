//! gate-fakegdm: HARNESS FIXTURE: a stand-in GDM on the gate's own stand-in
//! system bus (never the host's), answering only its Manager's Version. The
//! Shell builds its lock screen only where GDM answers that
//! (LoginManager.canLock(), with /run/systemd/seats present: run.sh mounts
//! one for the lockscreen scenario); nothing else of GDM's is there, so
//! unlocking is the scenario's own call, never a password.
//!
//! (Port of tests/theme-gate/fixtures/fakegdm.py.)
use gio::prelude::*;

const NAME: &str = "org.gnome.DisplayManager";
const PATH: &str = "/org/gnome/DisplayManager/Manager";

fn main() {
    let xml = format!(
        "<node><interface name=\"{NAME}.Manager\">\n  <property name=\"Version\" type=\"s\" access=\"read\"/>\n</interface></node>"
    );
    let info = gio::DBusNodeInfo::for_xml(&xml).expect("fixed XML");
    let iface = info.interfaces()[0].clone();
    let _owner = gio::bus_own_name(
        gio::BusType::System,
        NAME,
        gio::BusNameOwnerFlags::NONE,
        move |conn, _name| {
            let _ = conn
                .register_object(PATH, &iface)
                .property(|_conn, _sender, _path, _iface, _prop| "51.0".to_variant())
                .build();
        },
        |_, _| {},
        |_, _| {},
    );
    glib::MainLoop::new(None, false).run();
}
