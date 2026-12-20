//! Local transcoding proxy for Flatpak Discord (`com.discordapp.Discord`).
//!
//! Discord's Linux Electron build omits HEVC (H.265) decoding and ships only
//! Cisco's OpenH264 (8-bit 4:2:0) for H.264, so HEVC gaming captures (ShadowPlay,
//! OBS, Steam Recording, iPhone `.mov`) and 10-bit/4:4:4 H.264 clips play audio
//! into a black frame.
//!
//! `pulsar-discord-media` runs in the user's session on `127.0.0.1` and writes
//! two flags into Discord's `discord-flags.conf`:
//! - `--proxy-pac-url=http://127.0.0.1:<port>/proxy.pac` (routes only
//!   `cdn.discordapp.com` and `media.discordapp.net`, failing open to `DIRECT`
//!   if this service is stopped)
//! - `--ignore-certificate-errors-spki-list=<pin>` (pins this user's own ECDSA
//!   leaf cert in Discord without touching the host CA trust store)
//!
//! Non-video requests and natively playable videos pass straight through over
//! verified upstream HTTPS. Unsupported videos are transcoded once via `ffmpeg`
//! into an LRU-bounded cache and served with full HTTP `Range` (`206`) support.

pub mod flags;
pub mod media;
pub mod proxy;
pub mod tls;

use media::{MediaCache, MediaConfig};
use proxy::ProxyState;
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tls::LocalIdentity;

pub const DEFAULT_PORT: u16 = 47291;

#[derive(Debug, Clone)]
pub struct ServiceConfig {
    pub home: PathBuf,
    pub state_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub flags_path: PathBuf,
    pub preferred_port: u16,
    pub sync_flags: bool,
    pub media: MediaConfig,
    pub upstream_base_override: Option<String>,
}

impl ServiceConfig {
    pub fn from_env() -> Result<Self, String> {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .ok_or_else(|| "HOME is not set".to_string())?;
        let state_home = std::env::var_os("XDG_STATE_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".local/state"));
        let cache_home = std::env::var_os("XDG_CACHE_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".cache"));

        let state_dir = state_home.join("pulsar/discord-media");
        let cache_dir = cache_home.join("pulsar/discord-media");
        let flags_path = std::env::var_os("PULSAR_DISCORD_FLAGS_PATH")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| flags::default_flags_path(&home));

        let preferred_port = std::env::var("PULSAR_DISCORD_MEDIA_PORT")
            .ok()
            .and_then(|s| s.parse::<u16>().ok())
            .unwrap_or(DEFAULT_PORT);

        Ok(Self {
            home,
            state_dir,
            cache_dir: cache_dir.clone(),
            flags_path,
            preferred_port,
            sync_flags: true,
            media: MediaConfig::new(cache_dir),
            upstream_base_override: None,
        })
    }
}

pub struct RunningServer {
    pub port: u16,
    pub spki_pin: String,
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl RunningServer {
    pub fn stop(mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

impl Drop for RunningServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

fn bind_loopback(preferred: u16) -> Result<(TcpListener, u16), String> {
    if preferred != 0 {
        if let Ok(l) = TcpListener::bind(("127.0.0.1", preferred)) {
            let port = l.local_addr().map_err(|e| format!("local_addr: {e}"))?.port();
            return Ok((l, port));
        }
    }
    let l = TcpListener::bind(("127.0.0.1", 0)).map_err(|e| format!("bind loopback: {e}"))?;
    let port = l.local_addr().map_err(|e| format!("local_addr: {e}"))?.port();
    Ok((l, port))
}

/// Start the proxy on a background thread (used by tests and `run`).
pub fn start(cfg: ServiceConfig) -> Result<RunningServer, String> {
    let identity = LocalIdentity::load_or_create(&cfg.state_dir)?;
    let acceptor = identity.build_acceptor()?;
    let cache = MediaCache::new(cfg.media.clone())?;
    let (listener, port) = bind_loopback(cfg.preferred_port)?;

    if cfg.sync_flags && flags::discord_present(&cfg.home) {
        if let Err(e) = flags::sync_flags_file(&cfg.flags_path, port, &identity.spki_sha256_b64) {
            eprintln!("pulsar-discord-media: failed to update discord-flags.conf: {e}");
        }
    }

    let state = Arc::new(ProxyState {
        port,
        acceptor,
        cache,
        agent: proxy::build_upstream_agent(),
        upstream_base_override: cfg.upstream_base_override,
    });

    let stop = Arc::new(AtomicBool::new(false));
    let stop_bg = Arc::clone(&stop);
    let spki_pin = identity.spki_sha256_b64.clone();

    // If Discord isn't installed yet (e.g. first boot while pulsar-flatpaks is
    // still running), check once a minute until it appears, then stop polling.
    if cfg.sync_flags && !flags::discord_present(&cfg.home) {
        let stop_watch = Arc::clone(&stop);
        let home = cfg.home.clone();
        let flags_path = cfg.flags_path.clone();
        let pin = spki_pin.clone();
        std::thread::spawn(move || {
            while !stop_watch.load(Ordering::Relaxed) {
                for _ in 0..60 {
                    if stop_watch.load(Ordering::Relaxed) {
                        return;
                    }
                    std::thread::sleep(Duration::from_secs(1));
                }
                if flags::discord_present(&home) {
                    let _ = flags::sync_flags_file(&flags_path, port, &pin);
                    return;
                }
            }
        });
    }

    let handle = std::thread::spawn(move || {
        proxy::serve_loop(listener, state, stop_bg);
    });

    Ok(RunningServer {
        port,
        spki_pin,
        stop,
        handle: Some(handle),
    })
}

pub fn run(cfg: ServiceConfig, stop: Arc<AtomicBool>) -> Result<(), String> {
    let server = start(cfg)?;
    eprintln!(
        "pulsar-discord-media: listening on 127.0.0.1:{}",
        server.port
    );
    while !stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(200));
    }
    server.stop();
    Ok(())
}
