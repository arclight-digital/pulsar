//! steam-grants: let Flatpak Steam and Faugus run the image's gg, ggm and
//! gamescale, so `gg %command%` works in a launch option with nothing set up
//! first.
//!
//! Flatpak reserves /usr for the runtime, so the sandbox never sees the
//! host's /usr/bin. host-os:ro shows the host's /usr read-only at
//! /run/host/usr, and /usr/lib/pulsar/sandbox-bin holds links to just those
//! three commands, so putting that one directory on the sandbox PATH adds
//! nothing else from the host. It is read-only, and the image's /usr is
//! public anyway.
//!
//! NO org.freedesktop.Flatpak, SINCE GAMESCALE 2.1.0. Until then gamescale
//! reached mutter through flatpak-spawn --host, which needs that bus name,
//! and the name lets anything in the sandbox (every game, every mod, Steam's
//! web view) run any command on the host. gamescale now goes through its
//! broker, gamescale-broker.socket in the user session, at
//! ~/.local/state/gamescale/broker.sock, which these grants already reach.
//! The grant this program added from 2026-10 is taken back out of the system
//! override, by deleting that line: --no-talk-name would record a denial
//! (=none) rather than remove a grant. A user override can grant it as well
//! (the old gamescale installer did); `pulsar setup gamescale` takes that one
//! out, since this runs as root and leaves homes alone.
//!
//! THE IMAGE'S COPIES, NOT COPIES IN $HOME. `pulsar setup gamescale` used to
//! put gg, ggm and gamescale in ~/.local/bin, and those never update with
//! the image. When they were removed on 2026-10-02, every `gg %command%`
//! launch died at once: Steam's shell could not find the command.
//!
//! A SYSTEM OVERRIDE, MERGED, ON EVERY BOOT. Not a file shipped in the
//! image: other apps write the same file (Faugus grants Steam its config
//! directory), so owning it would erase their grants. `flatpak override
//! --system` adds to what is there and only replaces PATH. Every boot, so a
//! new image's grants land without a reinstall. It does not need Steam
//! installed, and on a fresh install Steam is not yet.
//!
//! FAUGUS TOO. Its games take a launch-arguments line (`gamescale`, `gg`) the
//! same way. Until 2026-10-27 only Steam was granted, so once the home copies
//! went, a Faugus game with `gamescale` in it died on "command not found"
//! behind a splash that never closed.
//!
//! DISCORD'S SOCKET TOO. Flatpak Discord listens in
//! $XDG_RUNTIME_DIR/app/com.discordapp.Discord, and Windows games reach it
//! through the Discord bridge GE-Proton puts in each prefix, which looks
//! there. Flathub's Steam already asks for that folder; Faugus does not, so
//! its games' Rich Presence went nowhere. Granted to both, so Steam keeps it
//! if its manifest drops it.
//!
//! A user override's PATH beats this one. A home that ran the old installer
//! keeps its ~/.local/bin PATH, and its copies, until
//! `pulsar setup gamescale --platform steam faugus` moves it over.
//!
//! DXVK'S DESCRIPTOR HEAP OFF, ON THE NVIDIA IMAGE. DXVK 3.1 binds resources
//! through VK_EXT_descriptor_heap where the driver has it, and NVIDIA's (615
//! and 620) does. With it, some DirectX 11 games hang the GPU: Xid 109, then
//! Xid 31 from GPCCLIENT_GCC reading near address 0. Boltgun did it every run
//! from 2026-11-17, Sins of a Solar Empire II on its first in-game frame
//! after its 2026-11-16 update, on GE-Proton11-11 and -12 and Proton
//! Experimental alike, while the kernel, driver and image stayed the same.
//! Sins II ran clean with dxvk.enableDescriptorHeap = False (DXVK falls back
//! to its descriptor buffers) on 2026-11-21. Set in DXVK_CONFIG, which
//! GE-Proton adds to rather than replaces; a game's launch option that sets
//! DXVK_CONFIG itself replaces it, so add this to yours. Not set over a
//! DXVK_CONFIG some other admin put here, and taken out again (only if it is
//! still this) on an image that doesn't want it: flatpak override's own
//! --unset-env would also clear the variable inside the sandbox. Drop it once
//! DXVK or the driver fixes the hang.
//!
//! ROOM FOR A GAME'S OWN THREAD-LOCAL STORAGE, IN STEAM. Flatpak Steam starts
//! everything under LD_AUDIT (its libshared-library-guard.so). With an
//! auditor, glibc sizes the static TLS block before it maps the program's
//! own libraries, and one of those that wants more than the room glibc
//! keeps spare fails the load. ZEPHON (a native game, its bundled
//! libjemalloc.so.2 wants 2632 bytes) would not start on 2026-12-04:
//! "cannot allocate memory in static TLS block"; it started with
//! GLIBC_TUNABLES=glibc.rtld.optional_static_tls=16384 in its launch
//! options. Set for Steam on every image, by the DXVK_CONFIG rule: not over
//! a GLIBC_TUNABLES someone else put there, and a launch option that sets
//! GLIBC_TUNABLES itself replaces it. Faugus has no auditor.
//!
//! Files are handled as bytes, line by line, the way grep reads text, with
//! one exception: grep treats a file with a NUL byte, or with bytes that
//! aren't valid in the locale, as binary, sees none of its lines and (in
//! drop_line) wrote nothing for them, emptying or cutting the override.
//! Here every line counts and the others are kept. The manifest is read by
//! serde_json, in this process: no jq command is run. The first failure ends the
//! run with the failing command's status, as `set -e` did.
//! (Port of scripts/steam-grants.sh; same flatpak calls, same file edits.)

use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, ExitStatus};

const SANDBOX_BIN: &str = "/run/host/usr/lib/pulsar/sandbox-bin";
const DXVK_CONFIG: &str = "dxvk.enableDescriptorHeap = False";
const STEAM: &str = "com.valvesoftware.Steam";
const STATIC_TLS: &str = "glibc.rtld.optional_static_tls=16384";
/// the host-command grant this program gave before gamescale had its broker
const FLATPAK_TALK: &[u8] = b"org.freedesktop.Flatpak=talk";

/// A run that stops here, with the status the original would have exited
/// with.
struct Stop(u8);

/// `${VAR:-default}`: an empty value takes the default too.
fn env_or(var: &str, default: &str) -> OsString {
    match std::env::var_os(var) {
        Some(v) if !v.is_empty() => v,
        _ => OsString::from(default),
    }
}

/// A shell's exit status for a command that ended this way: its code, or
/// 128 plus the signal that killed it.
fn shell_status(status: ExitStatus) -> u8 {
    match (status.code(), status.signal()) {
        (Some(c), _) => c as u8,
        (None, Some(s)) => (128 + s) as u8,
        _ => 1,
    }
}

/// The file's lines, split on newline as grep splits them (a last line
/// without one is still a line); none for a file that can't be read, as
/// `grep -s` prints nothing for it.
fn lines(path: &Path) -> Vec<Vec<u8>> {
    let Ok(data) = std::fs::read(path) else { return Vec::new() };
    let mut v: Vec<Vec<u8>> = data.split(|&b| b == b'\n').map(<[u8]>::to_vec).collect();
    if data.is_empty() || data.ends_with(b"\n") {
        v.pop();
    }
    v
}

/// `jq -r '.<key> // empty' <manifest>`: the value of that key in each JSON
/// value the file holds, a line each (a text as it is), up to the first
/// thing that is no JSON or has no keys; nothing of a file that can't be
/// read.
fn manifest_field(manifest: &std::path::Path, key: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let Ok(data) = std::fs::read(manifest) else { return out };
    let text = String::from_utf8_lossy(&data);
    for v in serde_json::Deserializer::from_str(&text).into_iter::<serde_json::Value>() {
        match v {
            Ok(serde_json::Value::Object(o)) => match o.get(key) {
                None | Some(serde_json::Value::Null) | Some(serde_json::Value::Bool(false)) => {}
                Some(serde_json::Value::String(s)) => out.extend_from_slice(format!("{s}\n").as_bytes()),
                Some(x) => out.extend_from_slice(format!("{x}\n").as_bytes()),
            },
            Ok(serde_json::Value::Null) => {}
            _ => break,
        }
    }
    out
}

/// The variant the manifest names (`jq -r '.variant // empty'`), trailing
/// newlines stripped as `$(...)` strips them. Never fails: a manifest that
/// can't be read is an empty answer, so the PATH grant goes ahead.
fn variant(manifest: &OsStr) -> Vec<u8> {
    let mut v = manifest_field(Path::new(manifest), "variant");
    while v.last() == Some(&b'\n') {
        v.pop();
    }
    v
}

/// The DXVK_CONFIG= lines in an app's system override, joined as `$(grep)`
/// joins them, so two of them are neither empty nor ours.
fn dxvk_line(file: &Path) -> Vec<u8> {
    env_line(file, b"DXVK_CONFIG=")
}

/// The lines of an app's system override that set one variable (`KEY=`),
/// joined the same way.
fn env_line(file: &Path, key: &[u8]) -> Vec<u8> {
    let found: Vec<Vec<u8>> = lines(file).into_iter().filter(|l| l.starts_with(key)).collect();
    found.join(&b'\n')
}

/// A name for the temporary copy beside FILE, `FILE.XXXXXX` as mktemp makes
/// it.
fn temp_name(file: &Path, n: u32) -> PathBuf {
    const CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let mut seed = nanos ^ ((std::process::id() as u128) << 32) ^ ((n as u128) << 64);
    let mut suffix = String::new();
    for _ in 0..6 {
        suffix.push(CHARS[(seed % CHARS.len() as u128) as usize] as char);
        seed /= CHARS.len() as u128;
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
    }
    let mut name = file.as_os_str().to_os_string();
    name.push(".");
    name.push(suffix);
    PathBuf::from(name)
}

/// drop_line FILE LINE: FILE without that exact line, its mode kept. Written
/// to a new file beside it (mode 0600 until the old mode is copied over) and
/// moved into place; any step that fails ends the run with status 1.
fn drop_line(file: &Path, line: &[u8]) -> Result<(), Stop> {
    let mut created = None;
    for n in 0..100 {
        let tmp = temp_name(file, n);
        match std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp) {
            Ok(f) => {
                created = Some((tmp, f));
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                eprintln!("mktemp: failed to create file via template '{}.XXXXXX': {e}", file.display());
                return Err(Stop(1));
            }
        }
    }
    let Some((tmp, mut f)) = created else {
        eprintln!("mktemp: failed to create file via template '{}.XXXXXX': File exists", file.display());
        return Err(Stop(1));
    };
    // what grep -v writes: every other line, each ending in a newline
    let mut kept = Vec::new();
    for l in lines(file).into_iter().filter(|l| l.as_slice() != line) {
        kept.extend_from_slice(&l);
        kept.push(b'\n');
    }
    if let Err(e) = f.write_all(&kept) {
        eprintln!("grep: write error: {e}");
    }
    drop(f);
    let mode = match std::fs::metadata(file) {
        Ok(m) => m.permissions(),
        Err(e) => {
            eprintln!("chmod: failed to get attributes of '{}': {e}", file.display());
            return Err(Stop(1));
        }
    };
    if let Err(e) = std::fs::set_permissions(&tmp, mode) {
        eprintln!("chmod: changing permissions of '{}': {e}", tmp.display());
        return Err(Stop(1));
    }
    if let Err(e) = std::fs::rename(&tmp, file) {
        eprintln!("mv: cannot move '{}' to '{}': {e}", tmp.display(), file.display());
        return Err(Stop(1));
    }
    Ok(())
}

/// One app's grants: the flatpak override call, then the lines it takes back
/// out of the override flatpak just wrote.
fn grant(flatpak: &OsStr, overrides: &Path, nvidia: bool, app: &str, path: &str) -> Result<(), Stop> {
    let file = overrides.join(app);
    let ours = format!("DXVK_CONFIG={DXVK_CONFIG}");
    let mut args: Vec<String> = vec![
        "override".into(),
        "--system".into(),
        "--filesystem=host-os:ro".into(),
        // flatpak expands ~ per user, at launch
        "--filesystem=~/.local/state/gamescale:create".into(),
        "--filesystem=xdg-run/app/com.discordapp.Discord:create".into(),
        format!("--env=PATH={path}"),
    ];
    if nvidia {
        // set when there is none, or when the one there is ours
        let have = dxvk_line(&file);
        if have.is_empty() || have == ours.as_bytes() {
            args.push(format!("--env=DXVK_CONFIG={DXVK_CONFIG}"));
        }
    }
    if app == STEAM {
        // by the same rule: when there is none, or the one there is ours
        let ours = format!("GLIBC_TUNABLES={STATIC_TLS}");
        let have = env_line(&file, b"GLIBC_TUNABLES=");
        if have.is_empty() || have == ours.as_bytes() {
            args.push(format!("--env={ours}"));
        }
    }
    args.push(app.into());
    let status = match Command::new(flatpak).args(&args).status() {
        Ok(s) => s,
        Err(e) => {
            let name = flatpak.to_string_lossy();
            return Err(match e.kind() {
                std::io::ErrorKind::NotFound if !name.contains('/') => {
                    eprintln!("steam-grants: {name}: command not found");
                    Stop(127)
                }
                std::io::ErrorKind::NotFound => {
                    eprintln!("steam-grants: {name}: No such file or directory");
                    Stop(127)
                }
                _ => {
                    eprintln!("steam-grants: {name}: {e}");
                    Stop(126)
                }
            });
        }
    };
    if !status.success() {
        return Err(Stop(shell_status(status)));
    }
    if !nvidia && dxvk_line(&file) == ours.as_bytes() {
        drop_line(&file, ours.as_bytes())?;
    }
    if lines(&file).iter().any(|l| l.as_slice() == FLATPAK_TALK) {
        drop_line(&file, FLATPAK_TALK)?;
    }
    Ok(())
}

fn run() -> Result<(), Stop> {
    let flatpak = env_or("PULSAR_FLATPAK", "flatpak");
    let overrides = PathBuf::from(env_or("PULSAR_FLATPAK_OVERRIDES", "/var/lib/flatpak/overrides"));
    let manifest = env_or("PULSAR_MANIFEST", "/usr/share/pulsar/manifest.json");

    let nvidia = variant(&manifest).as_slice() == b"nvidia-open";

    // Each app's own PATH as shipped, plus the one directory; gamescale
    // --doctor reports if one goes missing. Faugus's carries the MangoHud,
    // gamescope and OBS capture extensions, which its mangohud and gamescope
    // options run from.
    let steam_path = format!("/app/bin:/app/utils/bin:/usr/bin:{SANDBOX_BIN}");
    let faugus_path = format!(
        "/app/bin:/app/utils/bin:/usr/bin:/usr/lib/extensions/vulkan/MangoHud/bin:\
         /usr/lib/extensions/vulkan/gamescope/bin:/usr/lib/extensions/vulkan/OBSVkCapture/bin:{SANDBOX_BIN}"
    );

    grant(&flatpak, &overrides, nvidia, STEAM, &steam_path)?;
    grant(&flatpak, &overrides, nvidia, "io.github.Faugus.faugus-launcher", &faugus_path)?;
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(Stop(code)) => ExitCode::from(code),
    }
}
