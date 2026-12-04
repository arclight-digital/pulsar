//! gate-game: HARNESS FIXTURE: a stand-in game. A plain GTK4 window titled
//! GateGame, with no application id (so it gets no window glass of its own,
//! as a game would not), redrawing its whole surface every frame.
//!
//!   gate-game fullscreen MONITOR    fullscreen on that monitor (GDK's index)
//!   gate-game borderless W H        undecorated, W x H; the scenario places it
//!
//! It starts the way a GTK app does, through GtkApplication (with no id, so
//! the window still carries none), not by building a GtkWindow off a bare
//! GLib main loop. On GNOME 51 / GTK 4.24, in the glass scenario's session
//! (two monitors, fractional scale), that bare start got
//! "g_object_ref: assertion 'G_IS_OBJECT (object)' failed" on the first two
//! widgets and the window never reached the Shell, so every game check failed
//! on "game() is undefined". Anything that brought up GtkSettings before the
//! first widget cured it, and GtkApplication's startup does that as a matter
//! of course.
//!
//! (Port of tests/theme-gate/fixtures/game.py.)
use gtk::prelude::*;
use std::cell::Cell;
use std::rc::Rc;

fn main() -> gtk::glib::ExitCode {
    let argv: Vec<String> = std::env::args().collect();
    // no application id: no D-Bus name, no uniqueness, and no app id on the
    // window; the app quits when its window closes
    let app = gtk::Application::new(None::<&str>, gtk::gio::ApplicationFlags::NON_UNIQUE);
    let args = argv.clone();
    app.connect_activate(move |app| {
        let win = gtk::Window::builder().application(app).title("GateGame").build();
        let area = gtk::DrawingArea::builder().hexpand(true).vexpand(true).build();
        let frame = Rc::new(Cell::new(0u64));
        area.set_draw_func(move |_area, cr, _w, _h| {
            frame.set(frame.get() + 1);
            cr.set_source_rgb((frame.get() % 60) as f64 / 60.0, 0.3, 0.5);
            let _ = cr.paint();
        });
        area.add_tick_callback(|a, _clock| {
            a.queue_draw();
            gtk::glib::ControlFlow::Continue
        });
        win.set_child(Some(&area));
        let num = |i: usize| -> i32 { args.get(i).and_then(|v| v.trim().parse().ok()).expect("a number argument") };
        if args.get(1).map(String::as_str) == Some("fullscreen") {
            let display = gtk::gdk::Display::default().expect("a display");
            let monitor = display
                .monitors()
                .item(num(2) as u32)
                .and_then(|m| m.downcast::<gtk::gdk::Monitor>().ok())
                .expect("that monitor");
            win.fullscreen_on_monitor(&monitor);
        } else {
            win.set_decorated(false);
            win.set_default_size(num(2), num(3));
        }
        win.present();
    });
    app.run_with_args(&argv[..1])
}
