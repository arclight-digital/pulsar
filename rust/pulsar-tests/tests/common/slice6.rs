// Shared helpers for the tests ported from gg.bats, gate-steps.bats,
// install-disk.bats, iso-installer.bats, iso-kickstart.bats,
// driver-check.bats, lint-containerfile.bats, pre-push.bats,
// installer-app.bats and esp-fallback.bats: what bats gave them (a temp
// folder per test, `run` with stdout and stderr in one output, skip) and
// what tests/image-steps.bash read from the image build's steps.
//
// A test's PATH is its stand-ins and a folder of links to exactly the
// harmless tools it needs (links()), never /usr/bin or /bin, and every
// child runs with RLIMIT_CORE at 0 (rust/PORTING.md).
#![allow(dead_code)]

use std::fs;
use std::io::Read;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// The checkout: PULSAR_TESTS_REPO (a build run against another copy, as
/// scripts/rust-tests' programs are), or rust/pulsar-tests/../..
pub fn repo() -> PathBuf {
    pulsar_tests::repo()
}

/// The checkout's tests/ folder (bats' BATS_TEST_DIRNAME).
pub fn tests_dir() -> PathBuf {
    repo().join("tests")
}

/// A folder of the test's own, removed when it goes (bats' BATS_TEST_TMPDIR).
pub struct TmpDir(pub PathBuf);

static SEQ: AtomicUsize = AtomicUsize::new(0);

impl TmpDir {
    pub fn new() -> TmpDir {
        let base = std::env::temp_dir();
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let p = base.join(format!(
            "pulsar-tests-{}-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::SeqCst),
            nanos
        ));
        fs::create_dir_all(&p).expect("a temp folder");
        TmpDir(p.canonicalize().expect("the temp folder"))
    }
    pub fn path(&self) -> &Path {
        &self.0
    }
    pub fn join<P: AsRef<Path>>(&self, p: P) -> PathBuf {
        self.0.join(p)
    }
}

impl Drop for TmpDir {
    fn drop(&mut self) {
        // a test may leave read-only folders behind: make them writable first
        let _ = Command::new("/usr/bin/chmod").args(["-R", "u+rwX"]).arg(&self.0).stderr(Stdio::null()).status();
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// What `run` leaves: the exit status (128+signal for a signal, 124 for a
/// timeout) and stdout and stderr in one, its last newlines dropped.
#[derive(Debug)]
pub struct Out {
    pub status: i32,
    pub output: String,
}

impl Out {
    pub fn has(&self, s: &str) -> bool {
        self.output.contains(s)
    }
}

/// Run `cmd` to its end, as bats' `run`: stdin empty, stdout and stderr to
/// one output, no core dump.
pub fn run(cmd: &mut Command) -> Out {
    run_for(cmd, None)
}

/// As run, ended (status 124) after `secs` seconds, as timeout(1).
pub fn run_timeout(cmd: &mut Command, secs: u64) -> Out {
    run_for(cmd, Some(Duration::from_secs(secs)))
}

fn run_for(cmd: &mut Command, limit: Option<Duration>) -> Out {
    let dir = TmpDir::new();
    let file = dir.join("out");
    let f = fs::File::create(&file).expect("the output file");
    let g = f.try_clone().expect("the output file");
    cmd.stdin(Stdio::null()).stdout(Stdio::from(f)).stderr(Stdio::from(g));
    unsafe {
        cmd.pre_exec(|| {
            let lim = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
            libc::setrlimit(libc::RLIMIT_CORE, &lim);
            // its own process group, so a timeout ends all of it
            libc::setpgid(0, 0);
            Ok(())
        });
    }
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            // as a shell would: 127 for a program not there, 126 otherwise
            let status = if e.kind() == std::io::ErrorKind::NotFound { 127 } else { 126 };
            return Out { status, output: format!("{:?}: {e}", cmd.get_program()) };
        }
    };
    let start = Instant::now();
    let status = loop {
        if let Some(s) = child.try_wait().expect("wait") {
            break s.code().unwrap_or_else(|| 128 + s.signal().unwrap_or(0));
        }
        if let Some(l) = limit {
            if start.elapsed() > l {
                unsafe {
                    libc::kill(-(child.id() as i32), libc::SIGTERM);
                }
                let _ = child.wait();
                break 124;
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let mut s = String::new();
    let _ = fs::File::open(&file).and_then(|mut f| f.read_to_string(&mut s));
    let output = s.trim_end_matches('\n').to_string();
    Out { status, output }
}

/// bats' `run --separate-stderr`: the status, stdout and stderr apart,
/// each with its last newlines dropped.
pub fn run_separate(cmd: &mut Command) -> (i32, String, String) {
    let dir = TmpDir::new();
    let (o, e) = (dir.join("out"), dir.join("err"));
    cmd.stdin(Stdio::null())
        .stdout(Stdio::from(fs::File::create(&o).expect("out")))
        .stderr(Stdio::from(fs::File::create(&e).expect("err")));
    unsafe {
        cmd.pre_exec(|| {
            let lim = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
            libc::setrlimit(libc::RLIMIT_CORE, &lim);
            Ok(())
        });
    }
    let status = match cmd.status() {
        Ok(s) => s.code().unwrap_or_else(|| 128 + s.signal().unwrap_or(0)),
        Err(_) => 127,
    };
    let r = |p: &Path| read(p).trim_end_matches('\n').to_string();
    (status, r(&o), r(&e))
}

/// A command with nothing of the caller's environment but what is given:
/// PATH, HOME and a UTF-8 locale.
pub fn clean(prog: impl AsRef<std::ffi::OsStr>, path: &str, home: &Path) -> Command {
    let mut c = Command::new(prog);
    c.env_clear().env("PATH", path).env("HOME", home).env("LANG", "C.UTF-8");
    if let Ok(t) = std::env::var("TMPDIR") {
        c.env("TMPDIR", t);
    }
    c
}

/// Write an executable file (mode 0755).
pub fn write_exec(path: &Path, content: &str) {
    if let Some(d) = path.parent() {
        fs::create_dir_all(d).expect("its folder");
    }
    fs::write(path, content).expect("write");
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).expect("chmod");
}

pub fn write(path: &Path, content: &str) {
    if let Some(d) = path.parent() {
        fs::create_dir_all(d).expect("its folder");
    }
    fs::write(path, content).expect("write");
}

pub fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_default()
}

/// Where a system tool is, or None.
pub fn which_system(tool: &str) -> Option<PathBuf> {
    ["/usr/bin", "/bin", "/usr/sbin", "/sbin"].iter().map(|d| Path::new(d).join(tool)).find(|p| p.is_file())
}

/// A folder of links to exactly these tools (those the system has), for a
/// PATH that reaches nothing else (bats' only_path).
pub fn links(dir: &Path, tools: &[&str]) {
    fs::create_dir_all(dir).expect("links folder");
    for t in tools {
        if let Some(p) = which_system(t) {
            let _ = std::os::unix::fs::symlink(p, dir.join(t));
        }
    }
}

/// The shell and text tools a script under test may run, none of which
/// reaches beyond its arguments' files.
pub const HARMLESS: &[&str] = &[
    "bash", "sh", "env", "cat", "cp", "mv", "mkdir", "rm", "rmdir", "ln", "sed", "grep", "awk", "gawk", "tr", "cut",
    "head", "tail", "sort", "uniq", "date", "jq", "sha256sum", "basename", "dirname", "find", "stat", "mktemp",
    "touch", "printf", "chmod", "xargs", "wc", "realpath", "readlink", "tee", "cmp", "diff", "sleep", "tar", "gzip",
    "true", "false", "echo", "test", "ls", "nproc", "timeout", "comm", "od", "seq", "base64", "basenc", "install",
];

/// What an entry of scripts/ (a link to scripts/launch) is handed of the
/// suite's environment, as bats' cases inherited it: where pulsar-launch is
/// (PULSAR_RUST_BIN, the release programs' folder, or PULSAR_LAUNCH_BIN)
/// and the gate's build (PULSAR_GATE_BIN), each when set.
pub fn launch_env(c: &mut Command) {
    for v in ["PULSAR_GATE_BIN", "PULSAR_RUST_BIN", "PULSAR_LAUNCH_BIN"] {
        if let Some(b) = var(v) {
            c.env(v, b);
        }
    }
}

/// The tools scripts/launch runs to find or build pulsar-launch.
pub const LAUNCH_TOOLS: &[&str] = &["readlink", "dirname", "sed", "head", "find", "sort", "xargs", "sha256sum", "cut", "mkdir", "cp", "mv"];

/// A skip, as bats prints it: the test passes and says why.
pub fn skip(why: &str) {
    pulsar_tests::skip(why);
}

/// A variable that is set and not empty.
pub fn var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

/// grep -qx: a line that is exactly `want`.
pub fn has_line(text: &str, want: &str) -> bool {
    text.lines().any(|l| l == want)
}

pub fn file_has_line(path: &Path, want: &str) -> bool {
    has_line(&read(path), want)
}

/// cmp: the two files hold the same bytes.
pub fn same_bytes(a: &Path, b: &Path) -> bool {
    match (fs::read(a), fs::read(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
    }
}

// --- tests/image-steps.bash: what the image build does, read from where it
// is done: build/pulsar-build's steps.

fn pb_steps() -> PathBuf {
    repo().join("build/pulsar-build/src/steps")
}

/// The lines of `file` from one starting `start` to the next starting `];`
/// (awk '/^start/,/^\];/').
fn block(text: &str, starts: &[&str]) -> String {
    let mut out = String::new();
    let mut on = false;
    for l in text.lines() {
        if !on && starts.iter().any(|s| l.starts_with(s)) {
            on = true;
        }
        if on {
            out.push_str(l);
            out.push('\n');
            if l.starts_with("];") {
                on = false;
            }
        }
    }
    out
}

/// Every `u("<name>"` in the text: the units a block lists.
fn u_names(text: &str) -> Vec<String> {
    let mut v = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find("u(\"") {
        let after = &rest[i + 3..];
        match after.find('"') {
            Some(j) if j > 0 => {
                v.push(after[..j].to_string());
                rest = &after[j..];
            }
            Some(j) => rest = &after[j + 1..],
            None => break,
        }
    }
    v
}

pub fn image_system_units() -> Vec<String> {
    u_names(&block(&read(&pb_steps().join("finish.rs")), &["const SYSTEM: "]))
}

pub fn image_global_units() -> Vec<String> {
    u_names(&block(&read(&pb_steps().join("finish.rs")), &["const USER: "]))
}

pub fn image_enables_system(unit: &str) -> bool {
    image_system_units().iter().any(|u| u == unit)
}

pub fn image_enables_global(unit: &str) -> bool {
    image_global_units().iter().any(|u| u == unit)
}

/// A file the cli step chmods 0755.
pub fn image_makes_executable(path: &str) -> bool {
    block(&read(&pb_steps().join("cli.rs")), &["const EXECUTABLES: "]).contains(&format!("\"{path}\","))
}

/// A unit the finish step requires to be in its preset.
pub fn image_preset_checked(unit: &str) -> bool {
    block(&read(&pb_steps().join("finish.rs")), &["const SYSTEM: ", "const USER: "]).contains(&format!("u(\"{unit}\", true)"))
}

/// A program of rust/ the image ships: the rust stage's loop installs it
/// at /usr/libexec/pulsar/<name> (0755), and userland takes its /out.
pub fn image_installs_rust(name: &str) -> bool {
    let cf = read(&repo().join("Containerfile"));
    let in_loop = cf.lines().any(|l| {
        // grep -E "^    for p in (.* )?NAME( .*)?; do": a word of the list
        l.strip_prefix("    for p in ")
            .and_then(|r| r.rfind("; do").map(|i| &r[..i]))
            .map(|words| words.split(' ').any(|w| w == name))
            .unwrap_or(false)
    });
    in_loop
        && cf.contains(r#"install -D -m 0755 "target/release/${p}" "/out/usr/libexec/pulsar/${p}""#)
        && has_line(&cf, "COPY --from=rust /out/ /")
}
