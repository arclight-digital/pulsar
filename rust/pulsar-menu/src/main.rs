//! pulsar-menu: the command menu (see the library's top comment).
//! (Port of scripts/pulsar-menu; the logic is the library, the window is
//! window.rs.)

#[cfg(feature = "probe")]
mod probe;
mod run;
mod sys;
mod window;

use adw::prelude::*;
use gtk::glib;
use pulsar_menu::Env;

fn main() -> glib::ExitCode {
    run::remember_signal_mask();
    let env = Env::from_process();
    let app = adw::Application::builder().application_id("digital.arclight.Pulsar.Menu").build();
    app.connect_activate(move |a| window::activate(a, &env));
    // app.run(argv[:1]): the arguments are not GApplication's to read
    let argv0 = std::env::args_os().next().map(|a| a.to_string_lossy().into_owned()).unwrap_or_default();
    app.run_with_args(&[argv0])
}
