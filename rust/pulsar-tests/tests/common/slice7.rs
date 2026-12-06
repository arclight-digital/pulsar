//! Helpers for the ports of the image and desktop bats files (tests-rust-7):
//! the checkout, a temp folder per test, stand-in commands, a PATH of
//! stand-ins and links to exactly the harmless tools a case needs, a run
//! that captures what bats' `run` does, and tests/image-steps.bash's reads
//! of the image build's steps.
#![allow(dead_code)]

use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

/// The checkout (pulsar_tests::repo: PULSAR_TESTS_REPO, else the one this
/// crate was built in)
pub fn repo() -> PathBuf {
    pulsar_tests::repo()
}

/// A file of the checkout, by its path from the top
pub fn path(rel: &str) -> PathBuf {
    repo().join(rel)
}

/// A file of the checkout's text (a missing file fails the case, as grep's
/// exit 2 does)
pub fn read(rel: &str) -> String {
    let p = path(rel);
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

/// Whether the text has a line that is exactly `line`
pub fn has_line(text: &str, line: &str) -> bool {
    text.lines().any(|l| l == line)
}

/// Whether a file of the checkout has a line that is exactly this
pub fn file_has_line(rel: &str, line: &str) -> bool {
    has_line(&read(rel), line)
}

/// Whether any line of the text matches the pattern
pub fn any_line_matches(text: &str, re: &str) -> bool {
    let re = regex::Regex::new(re).expect("a fixed pattern");
    text.lines().any(|l| re.is_match(l))
}

/// A const's list in a Rust source: the lines of each range from one that starts
/// with `start` through the next that starts with `];`
pub fn const_list_lines<'a>(text: &'a str, start: &regex::Regex) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut inside = false;
    for l in text.lines() {
        if !inside && start.is_match(l) {
            inside = true;
            out.push(l);
            if l.starts_with("];") {
                inside = false;
            }
            continue;
        }
        if inside {
            out.push(l);
            if l.starts_with("];") {
                inside = false;
            }
        }
    }
    out
}

// ---- tests/image-steps.bash ------------------------------------------------

const PB_STEPS: &str = "build/pulsar-build/src/steps";

/// The unit names (u("<name>", ...)) in a const's list of finish.rs
fn finish_units(konst: &str) -> Vec<String> {
    let text = read(&format!("{PB_STEPS}/finish.rs"));
    let start = regex::Regex::new(&format!("^const {konst}: ")).expect("fixed");
    let u = regex::Regex::new(r#"u\("([^"]+)""#).expect("fixed");
    let mut out = Vec::new();
    for l in const_list_lines(&text, &start) {
        for c in u.captures_iter(l) {
            out.push(c[1].to_string());
        }
    }
    out
}

/// the units the finish step enables system-wide
pub fn image_system_units() -> Vec<String> {
    finish_units("SYSTEM")
}

/// the units the finish step enables --global, for every user
pub fn image_global_units() -> Vec<String> {
    finish_units("USER")
}

pub fn image_enables_system(unit: &str) -> bool {
    image_system_units().iter().any(|u| u == unit)
}

pub fn image_enables_global(unit: &str) -> bool {
    image_global_units().iter().any(|u| u == unit)
}

/// a file the cli step chmods 0755 (its EXECUTABLES list)
pub fn image_makes_executable(file: &str) -> bool {
    let text = read(&format!("{PB_STEPS}/cli.rs"));
    let start = regex::Regex::new("^const EXECUTABLES: ").expect("fixed");
    let want = format!("\"{file}\",");
    const_list_lines(&text, &start).iter().any(|l| l.contains(&want))
}

/// a program of rust/ the image ships: the rust stage's loop installs it at
/// /usr/libexec/pulsar/<name> (0755), and userland takes the rust stage's /out
pub fn image_installs_rust(name: &str) -> bool {
    let cf = read("Containerfile");
    let looped = regex::Regex::new(&format!("^    for p in (.* )?{name}( .*)?; do")).expect("a program name");
    cf.lines().any(|l| looped.is_match(l))
        && cf.contains(r#"install -D -m 0755 "target/release/${p}" "/out/usr/libexec/pulsar/${p}""#)
        && has_line(&cf, "COPY --from=rust /out/ /")
}

/// a unit the finish step requires to be in its preset (`true` beside it)
pub fn image_preset_checked(unit: &str) -> bool {
    let text = read(&format!("{PB_STEPS}/finish.rs"));
    let start = regex::Regex::new("^const (SYSTEM|USER): ").expect("fixed");
    let want = format!("u(\"{unit}\", true)");
    const_list_lines(&text, &start).iter().any(|l| l.contains(&want))
}

// ---- temp folders, stand-ins and runs --------------------------------------

/// A folder of the test's own under TMPDIR, removed when dropped
pub struct Tmp(pub PathBuf);

impl Tmp {
    pub fn new() -> Tmp {
        static N: AtomicUsize = AtomicUsize::new(0);
        let base = std::env::var_os("TMPDIR").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/tmp"));
        let d = base.join(format!(
            "pulsar-tests-{}-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)
        ));
        std::fs::create_dir_all(&d).expect("a temp folder");
        Tmp(d)
    }
    pub fn join(&self, p: &str) -> PathBuf {
        self.0.join(p)
    }
    pub fn s(&self, p: &str) -> String {
        self.0.join(p).to_string_lossy().into_owned()
    }
}

impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// write an executable stand-in
pub fn stub(dir: &Path, name: &str, body: &str) {
    std::fs::create_dir_all(dir).expect("the stand-ins' folder");
    let p = dir.join(name);
    std::fs::write(&p, body).expect("a stand-in");
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).expect("chmod");
}

/// A folder of links to exactly these tools, found where the system keeps
/// them: what the bats files' only_path gives a PATH, never /usr/bin itself
pub fn tool_links(dir: &Path, tools: &[&str]) {
    std::fs::create_dir_all(dir).expect("the links' folder");
    for t in tools {
        let found = ["/usr/bin", "/bin", "/usr/sbin", "/sbin"]
            .iter()
            .map(|d| Path::new(d).join(t))
            .find(|p| p.exists())
            .unwrap_or_else(|| panic!("no {t} on this system"));
        let link = dir.join(t);
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(&found, &link).expect("a link");
    }
}

/// What bats' `run` keeps: the exit status and stdout and stderr together,
/// less the trailing newline
pub struct Ran {
    pub status: i32,
    pub output: String,
}

/// Run a program with this PATH and these variables (the rest of the test's
/// environment as it is), stdin empty, cores off
pub fn run(prog: &str, args: &[&str], path_var: &str, env: &[(&str, &str)]) -> Ran {
    run_in(None, prog, args, path_var, env)
}

/// What bats' `run --separate-stderr` keeps
pub struct RanSep {
    pub status: i32,
    pub output: String,
    pub stderr: String,
}

/// Run with stdout and stderr apart, stdin empty, cores off
pub fn run_sep(prog: &str, args: &[&str], path_var: &str, env: &[(&str, &str)]) -> RanSep {
    let mut c = Command::new(prog);
    c.args(args).env("PATH", path_var).stdin(Stdio::null());
    for (k, v) in env {
        c.env(k, v);
    }
    unsafe {
        c.pre_exec(|| {
            let lim = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
            libc::setrlimit(libc::RLIMIT_CORE, &lim);
            Ok(())
        });
    }
    let o = c.output().unwrap_or_else(|e| panic!("{prog}: {e}"));
    let chomp = |b: &[u8]| {
        let mut s = String::from_utf8_lossy(b).into_owned();
        while s.ends_with('\n') {
            s.pop();
        }
        s
    };
    let status = o.status.code().unwrap_or_else(|| 128 + std::os::unix::process::ExitStatusExt::signal(&o.status).unwrap_or(0));
    RanSep { status, output: chomp(&o.stdout), stderr: chomp(&o.stderr) }
}

/// as run, with stdin read from this file
pub fn run_stdin(prog: &str, args: &[&str], path_var: &str, env: &[(&str, &str)], stdin: &Path) -> Ran {
    run_full(None, prog, args, path_var, env, Some(stdin))
}

pub fn run_in(dir: Option<&Path>, prog: &str, args: &[&str], path_var: &str, env: &[(&str, &str)]) -> Ran {
    run_full(dir, prog, args, path_var, env, None)
}

pub fn run_full(
    dir: Option<&Path>,
    prog: &str,
    args: &[&str],
    path_var: &str,
    env: &[(&str, &str)],
    stdin: Option<&Path>,
) -> Ran {
    let mut c = Command::new(prog);
    c.args(args).env("PATH", path_var);
    match stdin {
        Some(f) => c.stdin(Stdio::from(std::fs::File::open(f).expect("stdin"))),
        None => c.stdin(Stdio::null()),
    };
    for (k, v) in env {
        c.env(k, v);
    }
    if let Some(d) = dir {
        c.current_dir(d);
    }
    // stdout and stderr into one pipe, in the order written, as bats' run
    let (r, w) = pipe();
    let w2 = w.try_clone().expect("dup");
    c.stdout(Stdio::from(w)).stderr(Stdio::from(w2));
    unsafe {
        c.pre_exec(|| {
            let lim = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
            libc::setrlimit(libc::RLIMIT_CORE, &lim);
            Ok(())
        });
    }
    let mut child = c.spawn().unwrap_or_else(|e| panic!("{prog}: {e}"));
    drop(c);
    let mut out = Vec::new();
    {
        use std::io::Read;
        let mut r = r;
        r.read_to_end(&mut out).expect("read");
    }
    let st = child.wait().expect("wait");
    let status = st.code().unwrap_or_else(|| 128 + std::os::unix::process::ExitStatusExt::signal(&st).unwrap_or(0));
    let mut output = String::from_utf8_lossy(&out).into_owned();
    while output.ends_with('\n') {
        output.pop();
    }
    Ran { status, output }
}

fn pipe() -> (std::fs::File, std::fs::File) {
    use std::os::fd::FromRawFd;
    let mut fds = [0i32; 2];
    let rc = unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) };
    assert_eq!(rc, 0, "pipe");
    unsafe { (std::fs::File::from_raw_fd(fds[0]), std::fs::File::from_raw_fd(fds[1])) }
}

/// Cores off for a child started by hand
pub fn no_core(c: &mut Command) {
    unsafe {
        c.pre_exec(|| {
            let lim = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
            libc::setrlimit(libc::RLIMIT_CORE, &lim);
            Ok(())
        });
    }
}

// ---- tests/app-session.bash ------------------------------------------------
// What a test needs to run one of Pulsar's GTK apps as a program: a session
// bus of its own, with nothing on it started on demand (no portal, no
// service of the image's), and the environment the app gets, which holds the
// display the test has and nothing else of the caller's.
//
// root-check's gtk lines give the tests a headless display but no session
// bus (the compositor has its own), and an app with none can't find the copy
// of itself already running.

/// A private session bus, stopped when dropped
pub struct AppBus {
    pub address: String,
    pub pid: i32,
}

impl AppBus {
    /// app_bus: the bus, listening in the test's folder
    pub fn start(t: &Tmp) -> Option<AppBus> {
        let conf = t.join("bus.conf");
        std::fs::write(
            &conf,
            format!(
                r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:dir={}</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
"#,
                t.0.to_string_lossy()
            ),
        )
        .ok()?;
        let daemon = ["/usr/bin/dbus-daemon", "/bin/dbus-daemon"].into_iter().find(|p| Path::new(p).exists())?;
        let mut c = Command::new(daemon);
        c.arg(format!("--config-file={}", conf.to_string_lossy()))
            .args(["--fork", "--print-address=1", "--print-pid=1"])
            .stdin(Stdio::null())
            .stderr(Stdio::inherit());
        no_core(&mut c);
        let o = c.output().ok()?;
        if !o.status.success() {
            return None;
        }
        let out = String::from_utf8_lossy(&o.stdout).into_owned();
        let mut lines = out.lines();
        let address = lines.next()?.to_string();
        let pid = lines.next()?.trim().parse().ok()?;
        Some(AppBus { address, pid })
    }
}

impl Drop for AppBus {
    fn drop(&mut self) {
        unsafe { libc::kill(self.pid, libc::SIGTERM) };
    }
}

/// app_env_vars: the display, the bus and the renderer, as the app's
/// whole environment beside what the caller adds
pub fn app_env_vars(bus: &str) -> Vec<(String, String)> {
    let get = |k: &str| std::env::var(k).unwrap_or_default();
    let gsk = std::env::var("GSK_RENDERER").ok().filter(|v| !v.is_empty()).unwrap_or_else(|| "cairo".into());
    vec![
        ("WAYLAND_DISPLAY".into(), get("WAYLAND_DISPLAY")),
        ("DISPLAY".into(), get("DISPLAY")),
        ("XDG_RUNTIME_DIR".into(), get("XDG_RUNTIME_DIR")),
        ("DBUS_SESSION_BUS_ADDRESS".into(), bus.into()),
        ("GDK_BACKEND".into(), get("GDK_BACKEND")),
        ("GSK_RENDERER".into(), gsk),
        ("LD_PRELOAD".into(), get("LD_PRELOAD")),
        ("NO_AT_BRIDGE".into(), "1".into()),
        ("GTK_A11Y".into(), "none".into()),
        ("LANG".into(), "C.UTF-8".into()),
    ]
}
