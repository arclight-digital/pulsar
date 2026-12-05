//! gl-nvidia: install the Flatpak GL extensions that match the NVIDIA
//! driver, for the driver that is running AND the one the staged update
//! brings, before anything needs them. Run by pulsar-gl-nvidia.service, at
//! boot and whenever a deployment is staged (pulsar-gl-nvidia.path).
//!
//! WHY THIS EXISTS. A Flatpak app does not use the host's NVIDIA userspace.
//! It uses org.freedesktop.Platform.GL.nvidia-<version>, an extension whose
//! name carries the driver version, and it mounts that extension ONCE, when
//! it starts. Every image update moves the driver, and nothing installed the
//! matching extension until some later `flatpak update` noticed the new
//! version. On cherenkov on 2026-09-26 that update came from GNOME Software
//! 16 seconds after Steam autostarted at login, so that Steam had no NVIDIA
//! driver at all. Its games enumerated only the Intel iGPU and llvmpipe,
//! rendered on the iGPU of a laptop whose panel hangs off the NVIDIA GPU, and
//! showed a black window. Nothing reported an error.
//!
//! The staged deployment is the one that matters. The update was staged at
//! 11:07 and booted at 11:18, and the next image's driver version is readable
//! from its manifest the moment it is staged. That leaves the whole gap
//! between staging and reboot to fetch the extension, so it is already
//! installed when the new boot's first app starts. The booted driver is here
//! too, for the cases that path misses: a reboot straight after staging, an
//! update staged while offline, a host that predates this unit.
//!
//! GL32 goes with GL when any i386 compat runtime is installed. Steam's
//! 32-bit half looks for GL32.nvidia-<version> in the same way, and on a
//! Steam machine it is the half the client itself runs on.
//!
//! Deliberately NOT pinned to a branch. Every GL.nvidia-<version> on flathub
//! is published on exactly one branch (1.4 today), so the bare id is
//! unambiguous and a pin would be a line to forget to move. If flathub ever
//! publishes a second branch, the install fails loudly as ambiguous and the
//! journal says so.
//!
//! It also removes the extensions of drivers no deployment carries any more
//! (see prune below).
//!
//! NOTHING UPDATES THEM UNDER A RUNNING APP. Flathub rebuilds an extension
//! for the same driver now and then, and an app holds the build it mounted at
//! start: replace it and the app keeps the directory name and loses the
//! files, and its games are back on the iGPU. On cherenkov on 2026-10-07
//! GNOME Software deployed such a rebuild 34 seconds after Steam, Discord and
//! Faugus autostarted, with the driver and its extension both ready ten
//! seconds before login. So every installed GL.nvidia-<version> is masked
//! (`flatpak mask`): `flatpak update` and GNOME Software skip it, and an
//! extension for a NEW driver, which no app holds, still installs. Updating
//! is this program's job alone (see refresh below): it fetches the newer
//! build of the running driver's extensions and deploys it only when no app
//! on the machine holds them, which at boot is before anything has started.
//! Held, it waits for the next boot, already downloaded.
//!
//! Idempotent and quiet: with everything already present it installs
//! nothing. An extension flathub has not published yet (a driver newer than
//! its builders) is a normal state, not a failure, because retrying every two
//! minutes would not publish it. Anything else that fails -- most often no
//! network yet -- exits 1, and Restart=on-failure tries again.
//!
//! The standard library, two libc calls (kill, access) declared here, and
//! serde_json to read a manifest. flatpak is run as a command, by that
//! name, as the original runs it; tests put a stand-in for it on PATH.
//! (Port of scripts/gl-nvidia.sh; the same flatpak calls and jq queries, the same
//! lines, the same exit codes. Where the shell's quirks decide an outcome -- `set -e`
//! exits, `$(...)` dropping NUL bytes and trailing newlines -- they are kept.)

use std::ffi::{CString, OsString};
use std::io::{Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, ExitStatus, Stdio};

const REMOTE: &str = "flathub";

extern "C" {
    fn kill(pid: i32, sig: i32) -> i32;
    fn access(path: *const std::ffi::c_char, mode: std::ffi::c_int) -> std::ffi::c_int;
}

/// open(2)'s O_NONBLOCK, the same value on x86_64 and aarch64.
#[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
const O_NONBLOCK: i32 = 0o4000;

/// `${VAR:-default}`: empty counts as unset.
fn env_or(var: &str, default: &str) -> OsString {
    std::env::var_os(var).filter(|v| !v.is_empty()).unwrap_or_else(|| default.into())
}

fn emit(mut w: impl Write, msg: &[u8]) {
    let mut line = b"gl-nvidia: ".to_vec();
    line.extend_from_slice(msg);
    line.push(b'\n');
    let _ = w.write_all(&line);
    let _ = w.flush();
}

/// A line for the journal, on stdout.
fn log(msg: impl AsRef<[u8]>) {
    emit(std::io::stdout().lock(), msg.as_ref());
}

/// A line for the journal, on stderr.
fn elog(msg: impl AsRef<[u8]>) {
    emit(std::io::stderr().lock(), msg.as_ref());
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

/// What `$(...)` makes of a command's output: NUL bytes dropped, trailing
/// newlines stripped.
fn subst(out: &[u8]) -> Vec<u8> {
    let mut v: Vec<u8> = out.iter().copied().filter(|&b| b != 0).collect();
    while v.last() == Some(&b'\n') {
        v.pop();
    }
    v
}

/// The lines of a here-string (`<<<"$x"`).
fn lines(text: &[u8]) -> impl Iterator<Item = &[u8]> {
    text.split(|&b| b == b'\n')
}

/// `grep -Fxq -- "$1" <<<"$text"`: a line that is exactly `want`.
fn has_line(text: &[u8], want: &str) -> bool {
    lines(text).any(|l| l == want.as_bytes())
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    needle.is_empty() || hay.windows(needle.len()).any(|w| w == needle)
}

/// `[[:space:]]`: space, tab, newline, vertical tab, form feed, return.
fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
}

/// One or more ASCII digits.
fn digits(s: &[u8]) -> bool {
    !s.is_empty() && s.iter().all(u8::is_ascii_digit)
}

/// Only something version-shaped (`^[0-9]+(\.[0-9]+)+$`). The manifest has
/// carried rpm's error text as a value before (see check_nvidia in
/// /usr/bin/pulsar), and installing "GL.nvidia-package-kmod-..." would retry
/// forever.
fn version_ok(v: &[u8]) -> bool {
    let parts: Vec<&[u8]> = v.split(|&b| b == b'.').collect();
    parts.len() >= 2 && parts.iter().all(|p| digits(p))
}

/// An installed GL extension for an NVIDIA driver:
/// `^org\.freedesktop\.Platform\.GL(32)?\.nvidia-[0-9]+(-[0-9]+)+$`.
fn is_nvidia_gl(line: &[u8]) -> bool {
    let Some(rest) = line.strip_prefix(b"org.freedesktop.Platform.GL") else { return false };
    let rest = rest.strip_prefix(b"32").unwrap_or(rest);
    let Some(ver) = rest.strip_prefix(b".nvidia-") else { return false };
    let parts: Vec<&[u8]> = ver.split(|&b| b == b'-').collect();
    parts.len() >= 2 && parts.iter().all(|p| digits(p))
}

/// What follows the last dot (`${x##*.}`), or all of it.
fn after_last_dot(s: &[u8]) -> &[u8] {
    s.iter().rposition(|&b| b == b'.').map_or(s, |i| &s[i + 1..])
}

/// `[ -r path ]`.
fn readable(path: &Path) -> bool {
    let Ok(c) = CString::new(path.as_os_str().as_bytes()) else { return false };
    // SAFETY: a valid NUL-terminated path; access only reads it.
    unsafe { access(c.as_ptr(), 4) == 0 }
}

/// `kill -0 <pid>` as bash's builtin does it: a pid that fits a pid_t, and
/// a process that exists and may be signalled.
fn alive(pid: &[u8]) -> bool {
    let Some(n) = std::str::from_utf8(pid).ok().and_then(|s| s.parse::<i64>().ok()) else { return false };
    let Ok(n) = i32::try_from(n) else { return false };
    // SAFETY: signal 0 checks for the process and sends nothing.
    unsafe { kill(n, 0) == 0 }
}

/// A command, with stdin inherited as the shell's would be, and LC_ALL=C
/// when the original sets it for that call.
fn flatpak(args: &[&str], c_locale: bool) -> Command {
    let mut cmd = Command::new("flatpak");
    cmd.args(args).stdin(Stdio::inherit());
    if c_locale {
        cmd.env("LC_ALL", "C");
    }
    cmd
}

/// `$(cmd 2>/dev/null)`: its stdout as `$(...)` keeps it, and its status
/// (None when it could not be started, which the shell reports as 127).
fn capture(mut cmd: Command) -> (Option<ExitStatus>, Vec<u8>) {
    match cmd.stdout(Stdio::piped()).stderr(Stdio::null()).output() {
        Ok(o) => (Some(o.status), subst(&o.stdout)),
        Err(_) => (None, Vec::new()),
    }
}

/// `cmd >/dev/null 2>&1`, true when it succeeded.
fn quiet(mut cmd: Command) -> bool {
    cmd.stdout(Stdio::null()).stderr(Stdio::null()).status().map_or(false, |s| s.success())
}

/// `$(cmd 2>&1)`: stdout and stderr through one pipe, so they interleave as
/// they did, and whether it succeeded.
fn combined(mut cmd: Command) -> (bool, Vec<u8>) {
    let run = || -> std::io::Result<(bool, Vec<u8>)> {
        let (mut r, w) = std::io::pipe()?;
        cmd.stdout(w.try_clone()?).stderr(w);
        let mut child = cmd.spawn()?;
        // The Command holds the pipe's write ends until it is dropped, and
        // the read below ends only when every write end is closed.
        drop(cmd);
        let mut out = Vec::new();
        let _ = r.read_to_end(&mut out);
        Ok((child.wait()?.success(), out))
    };
    match run() {
        Ok((ok, out)) => (ok, subst(&out)),
        // what the shell would have captured from a missing flatpak
        Err(_) => (false, b"flatpak: command not found".to_vec()),
    }
}

/// The status a shell reports for a command: its exit code, or 128 plus the
/// signal that killed it.
fn shell_status(s: &ExitStatus) -> i32 {
    s.code().unwrap_or_else(|| 128 + s.signal().unwrap_or(0))
}

/// The names in `dir` that `*` matches: everything but dot-entries.
fn star(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    rd.filter_map(|e| e.ok())
        .filter(|e| !e.file_name().as_bytes().starts_with(b"."))
        .map(|e| e.path())
        .collect()
}

/// `<root>/*/<mid>/*/<leaf>`, sorted by bytes as a C-locale glob sorts it.
fn glob2(root: &Path, mid: &str, leaf: &str) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = star(root)
        .into_iter()
        .flat_map(|a| star(&a.join(mid)))
        .map(|b| b.join(leaf))
        .collect();
    v.sort_by(|a, b| a.as_os_str().as_bytes().cmp(b.as_os_str().as_bytes()));
    v
}

/// A plain file, not a link (`[ -f p ] && [ ! -L p ]`).
fn plain_file(p: &Path) -> bool {
    std::fs::symlink_metadata(p).map_or(false, |m| m.file_type().is_file())
}

/// At most `cap` bytes of a file that is still a plain file once open.
/// Users own these folders and this runs as root: a FIFO here hung the
/// original for good, a link to /dev/zero made it read without end, so it
/// read them through `timeout 2 head -c`. Here the open never waits
/// (O_NONBLOCK) and anything but a regular file is refused after it.
fn read_capped(p: &Path, cap: u64) -> Option<Vec<u8>> {
    let f = std::fs::OpenOptions::new().read(true).custom_flags(O_NONBLOCK).open(p).ok()?;
    if !f.metadata().ok()?.file_type().is_file() {
        return None;
    }
    let mut buf = Vec::new();
    f.take(cap).read_to_end(&mut buf).ok()?;
    Some(buf)
}

/// Whether an instance's info has extension `r` mounted:
/// `^(runtime|app)-extensions=(.*;)?<r>=`.
fn mounts(info: &[u8], r: &str) -> bool {
    let first = [r.as_bytes(), b"="].concat();
    let later = [b";", r.as_bytes(), b"="].concat();
    lines(info).any(|l| {
        let rest = l.strip_prefix(b"runtime-extensions=").or_else(|| l.strip_prefix(b"app-extensions="));
        rest.map_or(false, |rest| rest.starts_with(&first) || contains(rest, &later))
    })
}

/// The apps running now, any user's, with extension `r` mounted: their short
/// names on one line, or None for none. Flatpak's own record of each
/// instance names every extension it mounted. An instance directory can
/// outlive its app, so only a live pid counts.
fn holders(run_root: &Path, r: &str) -> Option<Vec<u8>> {
    // " name name ", built and split as the original builds it
    let mut names = b" ".to_vec();
    for info in glob2(run_root, ".flatpak", "info") {
        let dir = info.parent().unwrap_or(Path::new("/"));
        let pidfile = dir.join("pid");
        // Only plain files, and only so much of them.
        if !(plain_file(&info) && plain_file(&pidfile)) {
            continue;
        }
        let Some(pid) = read_capped(&pidfile, 16) else { continue };
        let pid: Vec<u8> = pid.into_iter().filter(|&b| b != 0 && !is_space(b)).collect();
        if !digits(&pid) || !alive(&pid) {
            continue;
        }
        let Some(text) = read_capped(&info, 65536) else { continue };
        let text = subst(&text);
        if !mounts(&text, r) {
            continue;
        }
        let name = lines(&text).find_map(|l| l.strip_prefix(b"name=")).unwrap_or(b"");
        let short = after_last_dot(name);
        let key = [b" ", short, b" "].concat();
        if !contains(&names, &key) {
            names.extend_from_slice(short);
            names.push(b' ');
        }
    }
    let mut apps: Vec<&[u8]> = names.split(|&b| b == b' ' || b == b'\t').filter(|s| !s.is_empty()).collect();
    if apps.is_empty() {
        return None;
    }
    // Instance ids are random, so the folders come in a random order: name
    // them in a fixed one.
    apps.sort();
    Some(apps.join(&b' '))
}

/// `${apps// /, }`
fn comma_list(apps: &[u8]) -> Vec<u8> {
    let mut v = Vec::new();
    for &b in apps {
        if b == b' ' {
            v.extend_from_slice(b", ");
        } else {
            v.push(b);
        }
    }
    v
}

struct Run {
    run_root: PathBuf,
    running: String,
    versions: Vec<String>,
    /// `flatpak list` as it was at the start; never read again.
    installed: Vec<u8>,
    /// The masked patterns, one a line; grows as this run masks.
    masks: Vec<u8>,
}

impl Run {
    /// Every installed GL extension for an NVIDIA driver, one id a line.
    fn nvidia_gl(&self) -> Vec<String> {
        lines(&self.installed)
            .filter(|l| is_nvidia_gl(l))
            .map(|l| String::from_utf8_lossy(l).into_owned())
            .collect()
    }

    fn has(&self, r: &str) -> bool {
        has_line(&self.installed, r)
    }

    /// Masked: `flatpak update` and GNOME Software leave it alone (see the
    /// header). Exact ids, not a pattern: a pattern would also stop an
    /// update from bringing in a new driver's extension, the one thing it
    /// should still do.
    fn mask(&mut self, r: &str) {
        if has_line(&self.masks, r) {
            return;
        }
        if quiet(flatpak(&["mask", "--system", r], false)) {
            self.masks.push(b'\n');
            self.masks.extend_from_slice(r.as_bytes());
        } else {
            elog(format!("could not mask {r}; an update could replace it under a running app"));
        }
    }

    fn unmask(&self, r: &str) {
        if has_line(&self.masks, r) {
            quiet(flatpak(&["mask", "--system", "--remove", r], false));
        }
    }

    /// The build of extension `r` already downloaded into the local repo,
    /// when it is not the one deployed: what `install --no-pull` would put
    /// in. flatpak info prints it as "Latest commit:" only when it differs
    /// from the active one (the same commit is a single "Commit:" line). C
    /// locale: the label is translated otherwise.
    ///
    /// The original runs this under `set -e -o pipefail`, so a `flatpak
    /// info` that fails here ends the whole run with its status; so does
    /// this.
    fn pulled(&self, r: &str) -> Vec<u8> {
        let (status, out) = capture(flatpak(&["info", "--system", r], true));
        match status {
            Some(s) if !s.success() => std::process::exit(shell_status(&s)),
            None => std::process::exit(127),
            _ => {}
        }
        let latest = lines(&out).find_map(|l| {
            let start = l.iter().position(|&b| b != b' ').unwrap_or(l.len());
            let rest = l[start..].strip_prefix(b"Latest commit:")?;
            let start = rest.iter().position(|&b| b != b' ').unwrap_or(rest.len());
            Some(rest[start..].to_vec())
        });
        latest.unwrap_or_default()
    }

    /// A newer flathub build of extension `r` (same driver): downloaded now,
    /// and deployed now only if no running app holds it. --reinstall is how
    /// a masked ref is updated on purpose; --no-deploy and --no-pull split
    /// the slow half (the download) from the quick one, so the check for
    /// holders sits right before the swap. Never a failure: the extension
    /// that is there works, and the next run tries again.
    ///
    /// The boot run is the one that deploys what a run under a running app
    /// only downloaded, and at boot it starts before the network is up
    /// (cherenkov, 2026-11-09: ~8 s before NetworkManager). So without
    /// flathub the decision comes from the local repo: a build downloaded
    /// and not deployed goes in.
    fn refresh(&self, r: &str) {
        let (status, active) = capture(flatpak(&["info", "--system", "-c", r], false));
        if !status.map_or(false, |s| s.success()) {
            return;
        }
        let have = self.pulled(r);
        let (status, latest) = capture(flatpak(&["remote-info", "--system", "-c", REMOTE, r], true));
        if status.map_or(false, |s| s.success()) && !latest.is_empty() {
            if latest == active {
                return;
            }
            if latest != have
                && !quiet(flatpak(
                    &["install", "--system", "--noninteractive", "--reinstall", "--no-deploy", REMOTE, r],
                    true,
                ))
            {
                log(format!("could not download the newer {r}; the next run tries again"));
                return;
            }
        } else if have.is_empty() {
            return;
        }
        // Nothing slow between this check and the swap: every lookup is above.
        if let Some(apps) = holders(&self.run_root, r) {
            let msg = [
                format!("newer {r} downloaded; ").as_bytes(),
                &comma_list(&apps),
                b" use the current one, so it goes in at the next boot",
            ]
            .concat();
            log(msg);
            return;
        }
        if quiet(flatpak(&["install", "--system", "--noninteractive", "--reinstall", "--no-pull", REMOTE, r], true)) {
            log(format!("updated {r} to flathub's newer build"));
            // An app that started during the swap may have mounted a
            // half-replaced directory. Nothing can undo that, but the
            // journal can name it.
            if let Some(apps) = holders(&self.run_root, r) {
                let msg = [
                    &comma_list(&apps)[..],
                    format!(" started while {r} was replaced; restart it if its games fall back to the iGPU").as_bytes(),
                ]
                .concat();
                elog(msg);
            }
        } else {
            elog(format!("could not put in the newer {r}; the next run tries again"));
        }
    }

    /// Only the running driver's: the staged one's are fetched fresh when
    /// staged, and a rebuild of the rollback's would be a download nothing
    /// loads.
    fn refresh_running(&self) {
        if self.running.is_empty() {
            return;
        }
        let suffix = format!(".nvidia-{}", self.running.replace('.', "-"));
        for r in self.nvidia_gl() {
            if r.ends_with(&suffix) {
                self.refresh(&r);
            }
        }
    }

    /// Extensions for drivers no deployment carries any more. Nothing else
    /// ever removes them -- `flatpak uninstall --unused` counts them as used,
    /// since every GL app has the extension point -- and each is ~900MB, so a
    /// machine that updates nightly piles up one per driver bump. Only once
    /// every version above is known, and never the running driver, which is
    /// in that set. An app cannot be holding one of these: after a reboot
    /// every app mounts the booted driver's.
    fn prune(&self) {
        let keep: Vec<String> = self.versions.iter().map(|v| format!("nvidia-{}", v.replace('.', "-"))).collect();
        for r in self.nvidia_gl() {
            if keep.iter().any(|k| k.as_bytes() == after_last_dot(r.as_bytes())) {
                continue;
            }
            if quiet(flatpak(&["uninstall", "--system", "--noninteractive", &r], false)) {
                self.unmask(&r);
                log(format!("removed {r}: no deployment runs that driver"));
            } else {
                elog(format!("could not remove {r}; leaving it"));
            }
        }
    }
}

/// The running driver's version, as `tr -d '[:space:]' < file` gives it, or
/// "" when the file is not readable. A file that `[ -r ]` passes and that
/// then cannot be read ended the original under `set -e`, with status 1.
fn running_version(file: &Path) -> String {
    if !readable(file) {
        return String::new();
    }
    let mut buf = Vec::new();
    let read = std::fs::File::open(file).and_then(|mut f| f.read_to_end(&mut buf));
    if let Err(e) = read {
        eprintln!("tr: read error: {e}");
        std::process::exit(1);
    }
    let v = subst(&buf.into_iter().filter(|&b| !is_space(b)).collect::<Vec<u8>>());
    if version_ok(&v) {
        String::from_utf8_lossy(&v).into_owned()
    } else {
        String::new()
    }
}

fn main() -> ExitCode {
    let version_file = PathBuf::from(env_or("PULSAR_NVIDIA_VERSION_FILE", "/sys/module/nvidia/version"));
    let sysroot = env_or("PULSAR_SYSROOT", "");
    // where every user's running Flatpak instances are recorded
    let run_root = PathBuf::from(env_or("PULSAR_RUN_ROOT", "/run/user"));

    let mut versions: Vec<String> = Vec::new();
    let mut add_version = |v: &[u8]| {
        if version_ok(v) {
            let v = String::from_utf8_lossy(v).into_owned();
            if !versions.contains(&v) {
                versions.push(v);
            }
        }
    };

    let running = running_version(&version_file);
    add_version(running.as_bytes());

    // Every deployment's manifest, read straight off disk: staged, booted
    // and rollback alike. Not `rpm-ostree status`. The path unit fires the
    // moment ostree writes /run/ostree/staged-deployment, and the daemon
    // that answers status can still be mid-transaction and not list the new
    // deployment yet. That run found only the booted driver, reported
    // everything present and exited 0, with nothing left to trigger a retry.
    // The deployment directory is written before that marker, so the disk
    // already has the answer. Rollback's driver comes along because rolling
    // back is exactly when its extension is needed, and it is almost always
    // still installed anyway.
    let mut deploy = sysroot.clone();
    deploy.push("/ostree/deploy");
    for manifest in glob2(Path::new(&deploy), "deploy", "usr/share/pulsar/manifest.json") {
        if !readable(&manifest) {
            continue;
        }
        add_version(&subst(&manifest_field(Path::new(&manifest), "nvidia_driver")));
    }

    if versions.is_empty() {
        log("no NVIDIA driver version to match, running or staged; nothing to do");
        return ExitCode::SUCCESS;
    }

    let installed = capture(flatpak(&["list", "--system", "--runtime", "--columns=application"], false)).1;
    // `flatpak mask` lists one pattern a line, indented: the first field of
    // each.
    let listed = capture(flatpak(&["mask", "--system"], false)).1;
    let masks: Vec<u8> = lines(&listed)
        .map(|l| l.split(|&b| b == b' ' || b == b'\t').find(|f| !f.is_empty()).unwrap_or(b""))
        .collect::<Vec<&[u8]>>()
        .join(&b'\n');
    let mut run = Run { run_root, running, versions, installed, masks };

    // Before anything else, so the window an update could slip into is as
    // short as it can be.
    for r in run.nvidia_gl() {
        run.mask(&r);
    }

    let mut kinds = vec!["GL"];
    // Compat.i386 is how a 32-bit-capable app (Steam) pulls in the i386
    // runtime. Without one, GL32 is ~100MB nothing can load.
    if lines(&run.installed).any(|l| l.ends_with(b".Compat.i386")) {
        kinds.push("GL32");
    }

    let mut wanted: Vec<String> = Vec::new();
    for v in &run.versions {
        for k in &kinds {
            let r = format!("org.freedesktop.Platform.{k}.nvidia-{}", v.replace('.', "-"));
            if !run.has(&r) {
                wanted.push(r);
            }
        }
    }

    if wanted.is_empty() {
        log(format!("GL extensions present for driver(s): {}", run.versions.join(" ")));
        run.refresh_running();
        run.prune();
        return ExitCode::SUCCESS;
    }

    let (status, remotes) = capture(flatpak(&["remotes", "--system", "--columns=name"], false));
    let remotes = if status.map_or(false, |s| s.success()) { remotes } else { Vec::new() };
    if !has_line(&remotes, REMOTE) {
        // Not ours to add; `pulsar doctor` reports a missing flathub.
        // Retrying would not make one appear.
        log(format!("no {REMOTE} remote configured; cannot fetch {}", wanted.join(" ")));
        return ExitCode::SUCCESS;
    }

    let mut rc = 0u8;
    for r in &wanted {
        // C locale: the "not published" case is recognised by its message,
        // and flatpak translates its messages.
        let (ok, out) = combined(flatpak(&["install", "--system", "--noninteractive", REMOTE, r], true));
        let lower = out.to_ascii_lowercase();
        if ok {
            run.mask(r);
            log(format!("installed {r}"));
        } else if contains(&lower, b"nothing matches") || contains(&lower, b"no remote refs found") {
            log(format!("{r} is not on {REMOTE} yet; a later flatpak update will bring it"));
        } else {
            let mut err = std::io::stderr().lock();
            let _ = err.write_all(&[&out[..], b"\n"].concat());
            drop(err);
            elog(format!("could not install {r}; will retry"));
            rc = 1;
        }
    }
    run.refresh_running();
    // Only after a clean pass: a run that could not install the new driver's
    // extension keeps the old ones, which may be all a rollback has.
    if rc == 0 {
        run.prune();
    }
    ExitCode::from(rc)
}
