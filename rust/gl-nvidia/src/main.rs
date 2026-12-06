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
//! flatpak is run as a command, by that name; tests put a stand-in for it on
//! PATH. The manifests are read by serde_json, ids and versions are matched
//! by the regex crate, and the deployments and running instances are found
//! by the glob crate.

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, ExitStatus, Stdio};
use std::sync::LazyLock;

use regex::Regex;

const REMOTE: &str = "flathub";

extern "C" {
    fn kill(pid: i32, sig: i32) -> i32;
}

/// open(2)'s O_NONBLOCK, the same value on x86_64 and aarch64.
#[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
const O_NONBLOCK: i32 = 0o4000;

/// A setting from the environment: empty counts as unset.
fn env_or(var: &str, default: &str) -> OsString {
    std::env::var_os(var).filter(|v| !v.is_empty()).unwrap_or_else(|| default.into())
}

fn emit(mut w: impl Write, msg: &str) {
    let mut line = b"gl-nvidia: ".to_vec();
    line.extend_from_slice(msg.as_bytes());
    line.push(b'\n');
    let _ = w.write_all(&line);
    let _ = w.flush();
}

/// A line for the journal, on stdout.
fn log(msg: impl AsRef<str>) {
    emit(std::io::stdout().lock(), msg.as_ref());
}

/// A line for the journal, on stderr.
fn elog(msg: impl AsRef<str>) {
    emit(std::io::stderr().lock(), msg.as_ref());
}

/// Only something version-shaped. The manifest has carried rpm's error text
/// as a value before (see check_nvidia in /usr/bin/pulsar), and installing
/// "GL.nvidia-package-kmod-..." would retry forever.
static VERSION: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[0-9]+(\.[0-9]+)+$").expect("a pattern"));

/// An installed GL extension for an NVIDIA driver.
static NVIDIA_GL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^org\.freedesktop\.Platform\.GL(32)?\.nvidia-[0-9]+(-[0-9]+)+$").expect("a pattern")
});

/// A flatpak command, with stdin inherited, and LC_ALL=C for the calls
/// whose output is read for its English words.
fn flatpak(args: &[&str], c_locale: bool) -> Command {
    let mut cmd = Command::new("flatpak");
    cmd.args(args).stdin(Stdio::inherit());
    if c_locale {
        cmd.env("LC_ALL", "C");
    }
    cmd
}

/// A command's stdout less its trailing newlines, its stderr dropped, and
/// its status (None when it could not be started).
fn capture(mut cmd: Command) -> (Option<ExitStatus>, String) {
    match cmd.stdout(Stdio::piped()).stderr(Stdio::null()).output() {
        Ok(o) => (Some(o.status), String::from_utf8_lossy(&o.stdout).trim_end_matches('\n').to_string()),
        Err(_) => (None, String::new()),
    }
}

/// Runs a command with its output dropped: true when it succeeded.
fn quiet(mut cmd: Command) -> bool {
    cmd.stdout(Stdio::null()).stderr(Stdio::null()).status().map_or(false, |s| s.success())
}

/// A command's stdout and stderr through one pipe, so they interleave as
/// they were written, and whether it succeeded.
fn combined(mut cmd: Command) -> (bool, String) {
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
        Ok((ok, out)) => (ok, String::from_utf8_lossy(&out).trim_end_matches('\n').to_string()),
        Err(_) => (false, "flatpak: command not found".to_string()),
    }
}

/// A command's status as this program's exit status: its exit code, or 128
/// plus the signal that killed it.
fn exit_status(s: &ExitStatus) -> i32 {
    s.code().unwrap_or_else(|| 128 + s.signal().unwrap_or(0))
}

/// The paths under `root` that match `pattern`, in name order; a `*`
/// matches no name that starts with a dot.
fn glob_under(root: &Path, pattern: &str) -> Vec<PathBuf> {
    let pattern = format!("{}/{pattern}", glob::Pattern::escape(&root.to_string_lossy()));
    let options = glob::MatchOptions { require_literal_leading_dot: true, ..Default::default() };
    glob::glob_with(&pattern, options).map(|paths| paths.filter_map(Result::ok).collect()).unwrap_or_default()
}

/// A plain file, not a link.
fn plain_file(p: &Path) -> bool {
    std::fs::symlink_metadata(p).map_or(false, |m| m.file_type().is_file())
}

/// At most `cap` bytes of a file that is still a plain file once open.
/// Users own these folders and this runs as root: opening a FIFO here would
/// wait for good, and a link to /dev/zero would be read without end. So the
/// open never waits (O_NONBLOCK) and anything but a regular file is refused
/// after it.
fn read_capped(p: &Path, cap: u64) -> Option<Vec<u8>> {
    let f = std::fs::OpenOptions::new().read(true).custom_flags(O_NONBLOCK).open(p).ok()?;
    if !f.metadata().ok()?.file_type().is_file() {
        return None;
    }
    let mut buf = Vec::new();
    f.take(cap).read_to_end(&mut buf).ok()?;
    Some(buf)
}

/// The apps running now, any user's, with extension `r` mounted: their short
/// names in a fixed order (instance ids are random, so the folders come in a
/// random one), or None for none. Flatpak's own record of each instance
/// names every extension it mounted. An instance directory can outlive its
/// app, so only a live pid counts.
fn holders(run_root: &Path, r: &str) -> Option<String> {
    let mounted =
        Regex::new(&format!("(?m)^(runtime|app)-extensions=(.*;)?{}=", regex::escape(r))).expect("a pattern");
    let mut apps = BTreeSet::new();
    for info in glob_under(run_root, "*/.flatpak/*/info") {
        let pidfile = info.with_file_name("pid");
        // Only plain files, and only so much of them.
        if !(plain_file(&info) && plain_file(&pidfile)) {
            continue;
        }
        let Some(pid) = read_capped(&pidfile, 16) else { continue };
        let pid = String::from_utf8_lossy(&pid).trim().parse::<u32>().ok().and_then(|pid| i32::try_from(pid).ok());
        // SAFETY: signal 0 checks for the process and sends nothing.
        if !pid.is_some_and(|pid| unsafe { kill(pid, 0) == 0 }) {
            continue;
        }
        let Some(text) = read_capped(&info, 65536) else { continue };
        let text = String::from_utf8_lossy(&text);
        if !mounted.is_match(&text) {
            continue;
        }
        // an app's short name: what follows the last dot of its id
        let name = text.lines().find_map(|l| l.strip_prefix("name=")).unwrap_or("");
        let short = name.rsplit('.').next().unwrap_or(name).trim();
        if !short.is_empty() {
            apps.insert(short.to_string());
        }
    }
    (!apps.is_empty()).then(|| apps.into_iter().collect::<Vec<_>>().join(", "))
}

struct Run {
    run_root: PathBuf,
    running: String,
    versions: Vec<String>,
    /// `flatpak list`'s ids as they were at the start; never read again.
    installed: Vec<String>,
    /// The masked patterns; grows as this run masks.
    masks: Vec<String>,
}

impl Run {
    /// Every installed GL extension for an NVIDIA driver.
    fn nvidia_gl(&self) -> Vec<String> {
        self.installed.iter().filter(|id| NVIDIA_GL.is_match(id)).cloned().collect()
    }

    fn has(&self, r: &str) -> bool {
        self.installed.iter().any(|id| id == r)
    }

    /// Masked: `flatpak update` and GNOME Software leave it alone (see the
    /// header). Exact ids, not a pattern: a pattern would also stop an
    /// update from bringing in a new driver's extension, the one thing it
    /// should still do.
    fn mask(&mut self, r: &str) {
        if self.masks.iter().any(|m| m == r) {
            return;
        }
        if quiet(flatpak(&["mask", "--system", r], false)) {
            self.masks.push(r.to_string());
        } else {
            elog(format!("could not mask {r}; an update could replace it under a running app"));
        }
    }

    fn unmask(&self, r: &str) {
        if self.masks.iter().any(|m| m == r) {
            quiet(flatpak(&["mask", "--system", "--remove", r], false));
        }
    }

    /// The build of extension `r` already downloaded into the local repo,
    /// when it is not the one deployed: what `install --no-pull` would put
    /// in. flatpak info prints it as "Latest commit:" only when it differs
    /// from the active one (the same commit is a single "Commit:" line). C
    /// locale: the label is translated otherwise.
    ///
    /// A `flatpak info` that fails here ends the whole run with its status.
    fn pulled(&self, r: &str) -> String {
        let (status, out) = capture(flatpak(&["info", "--system", r], true));
        match status {
            Some(s) if !s.success() => std::process::exit(exit_status(&s)),
            None => std::process::exit(127),
            _ => {}
        }
        out.lines()
            .find_map(|l| l.trim_start_matches(' ').strip_prefix("Latest commit:"))
            .map(|commit| commit.trim_start_matches(' ').to_string())
            .unwrap_or_default()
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
            log(format!("newer {r} downloaded; {apps} use the current one, so it goes in at the next boot"));
            return;
        }
        if quiet(flatpak(&["install", "--system", "--noninteractive", "--reinstall", "--no-pull", REMOTE, r], true)) {
            log(format!("updated {r} to flathub's newer build"));
            // An app that started during the swap may have mounted a
            // half-replaced directory. Nothing can undo that, but the
            // journal can name it.
            if let Some(apps) = holders(&self.run_root, r) {
                elog(format!("{apps} started while {r} was replaced; restart it if its games fall back to the iGPU"));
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
            if keep.iter().any(|k| r.rsplit('.').next() == Some(k)) {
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

/// The running driver's version: the file's text with its whitespace taken
/// out, or "" when the file can't be opened or isn't version-shaped. A file
/// that opens and then can't be read ends the run with status 1.
fn running_version(file: &Path) -> String {
    let Ok(mut f) = std::fs::File::open(file) else { return String::new() };
    let mut text = Vec::new();
    if let Err(e) = f.read_to_end(&mut text) {
        eprintln!("gl-nvidia: {}: {e}", file.display());
        std::process::exit(1);
    }
    let v: String = String::from_utf8_lossy(&text).split_whitespace().collect();
    if VERSION.is_match(&v) {
        v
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
    let mut add_version = |v: &str| {
        if VERSION.is_match(v) && !versions.iter().any(|have| have == v) {
            versions.push(v.to_string());
        }
    };

    let running = running_version(&version_file);
    add_version(&running);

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
    for manifest in glob_under(Path::new(&deploy), "*/deploy/*/usr/share/pulsar/manifest.json") {
        // A manifest that can't be read, or is not JSON, names no driver.
        let driver = std::fs::read(&manifest)
            .ok()
            .and_then(|data| serde_json::from_slice::<serde_json::Value>(&data).ok())
            .and_then(|m| Some(m.get("nvidia_driver")?.as_str()?.to_string()));
        if let Some(driver) = driver {
            add_version(&driver);
        }
    }

    if versions.is_empty() {
        log("no NVIDIA driver version to match, running or staged; nothing to do");
        return ExitCode::SUCCESS;
    }

    let installed = capture(flatpak(&["list", "--system", "--runtime", "--columns=application"], false)).1;
    let installed: Vec<String> = installed.lines().map(str::to_string).collect();
    // `flatpak mask` lists one pattern a line, indented: the first field of
    // each.
    let listed = capture(flatpak(&["mask", "--system"], false)).1;
    let masks: Vec<String> = listed.lines().filter_map(|l| l.split_whitespace().next()).map(str::to_string).collect();

    let mut run = Run { run_root, running, versions, installed, masks };

    // Before anything else, so the window an update could slip into is as
    // short as it can be.
    for r in run.nvidia_gl() {
        run.mask(&r);
    }

    let mut kinds = vec!["GL"];
    // Compat.i386 is how a 32-bit-capable app (Steam) pulls in the i386
    // runtime. Without one, GL32 is ~100MB nothing can load.
    if run.installed.iter().any(|id| id.ends_with(".Compat.i386")) {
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
    if !(status.is_some_and(|s| s.success()) && remotes.lines().any(|name| name == REMOTE)) {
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
        } else if lower.contains("nothing matches") || lower.contains("no remote refs found") {
            log(format!("{r} is not on {REMOTE} yet; a later flatpak update will bring it"));
        } else {
            let _ = std::io::stderr().lock().write_all(format!("{out}\n").as_bytes());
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
