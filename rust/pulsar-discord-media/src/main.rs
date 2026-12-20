use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

static STOP: AtomicBool = AtomicBool::new(false);

extern "C" fn handle_signal(_sig: libc::c_int) {
    STOP.store(true, Ordering::Relaxed);
}

fn main() {
    unsafe {
        libc::signal(libc::SIGTERM, handle_signal as *const () as libc::sighandler_t);
        libc::signal(libc::SIGINT, handle_signal as *const () as libc::sighandler_t);
        libc::signal(libc::SIGPIPE, libc::SIG_IGN);
    }

    let cfg = match pulsar_discord_media::ServiceConfig::from_env() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("pulsar-discord-media: {e}");
            std::process::exit(1);
        }
    };

    let stop = Arc::new(AtomicBool::new(false));
    let stop_bridge = Arc::clone(&stop);
    std::thread::spawn(move || {
        while !STOP.load(Ordering::Relaxed) {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        stop_bridge.store(true, Ordering::Relaxed);
    });

    if let Err(e) = pulsar_discord_media::run(cfg, stop) {
        eprintln!("pulsar-discord-media: {e}");
        std::process::exit(1);
    }
}
