//! pulsar agent sandbox and pulsar agent run: the sandbox an agent runs in.
//! The agent sees the project, not the rest of $HOME, and pushes through a
//! gate that never hands it a credential.
//!
//! Off, an agent runs in the agents toolbox: it shares $HOME, the session
//! bus and the user's keys. On, `pulsar agent run` starts it in a rootless
//! podman container that holds the project (read-write, except what git
//! runs things from: sandbox_git_mounts), its own state (~/.claude, ...:
//! one login, both modes), the git identity and the guide read-only, and
//! one socket to the gate (pulsar-agent-gate: push and pull through the
//! user's credentials, on the host, under a policy); nothing else of $HOME.
//!
//! Settings, most specific first; whatever the agent can write can only
//! tighten, so a sandboxed agent cannot loosen its own next session:
//!
//!   repo      <root>/.pulsar/agent.toml   sandbox = "on"; push = "off"|"branches"
//!   yours     ~/.config/pulsar/agent-projects (per git root; outside the project)
//!   global    ~/.config/pulsar/agent.conf
//!   default   sandbox off, push on
//!
//! The commands that act are run by name: git, podman, the gate, find,
//! systemctl and id; and realpath, cp and mv where what is wanted is
//! theirs alone (a path that is partly missing resolved, a copy that keeps
//! a link a link and removes what is in its place first, a numbered
//! backup). The settings files, the edits to the copies, the hashes and
//! the folders are done here (std, regex, sha2, tempfile). A file the
//! agent can write is read through pulsar_core::safe_fs. A run --tmux is
//! tmux.rs's (agent_tmux); `agent sandbox --help` is agents.rs's
//! agent_help.

use crate::agents::{agent_command, agent_names, agent_row, agent_rows, is_our_shim, native_launcher};
use crate::common::{self, die, exit, out};
use crate::run;
use std::ffi::OsString;
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicI32, Ordering};

// ---------------------------------------------------------------------------
// Where things are.
// ---------------------------------------------------------------------------

const AGENT_RUN_USAGE: &str = "usage: pulsar agent run <name> [--sandbox|--no-sandbox] [--tmux <session> [--new] [--dir <path> | <path>] [--worktree] [--title <text>] [--prompt <text>]] [-- args]";

/// Agent config in the project that an agent loads by itself.
const PROJECT_AGENT_CONFIG: &[&str] = &[
    ".claude", ".mcp.json", ".codex", ".gemini", ".agents", ".agent", "_agents", "_agent", ".opencode", "opencode.json",
    "opencode.jsonc", ".aider.conf.yml",
];

/// The places, each with its override.
struct Cfg {
    home: String,
    config: String,
    agent_conf: String,
    agent_projects: String,
    gate_dir: String,
    gate_tool: String,
    sandbox_base: String,
    sandbox_homes: String,
    agent_box: String,
    agent_prefix: String,
    agent_shims: String,
    agents_md: String,
    skills_dir: String,
    model_unit_dir: String,
    model_port: String,
    model_key: String,
}

/// AGENT_CONF: the settings file, `key = value` a line.
pub fn agent_conf() -> String {
    common::env_or("PULSAR_AGENT_CONF", &format!("{}/pulsar/agent.conf", common::config_home()))
}

/// AGENT_PROJECTS: each project's own settings, `key<TAB>root<TAB>value`.
pub fn agent_projects() -> String {
    common::env_or("PULSAR_AGENT_PROJECTS", &format!("{}/pulsar/agent-projects", common::config_home()))
}

fn cfg() -> Cfg {
    let home = common::home();
    let config = common::config_home();
    let data = common::xdg_home("DATA", ".local/share");
    Cfg {
        agent_conf: agent_conf(),
        agent_projects: agent_projects(),
        gate_dir: common::env_or("PULSAR_GATE_DIR", &format!("{data}/pulsar/gate")),
        gate_tool: common::env_or("PULSAR_GATE", "/usr/libexec/pulsar/pulsar-agent-gate"),
        sandbox_base: common::env_or("PULSAR_SANDBOX_BASE", "registry.fedoraproject.org/fedora-toolbox"),
        sandbox_homes: common::env_or("PULSAR_SANDBOX_HOMES", &format!("{data}/pulsar/sandbox")),
        agent_box: common::env_or("PULSAR_AGENT_BOX", "agents"),
        agent_prefix: common::env_or("PULSAR_AGENT_PREFIX", &format!("{data}/pulsar/agents")),
        agent_shims: common::env_or("PULSAR_AGENT_SHIMS", &format!("{home}/.local/bin")),
        agents_md: common::env_or("PULSAR_AGENTS_MD", "/usr/share/pulsar/AGENTS.md"),
        skills_dir: common::env_or("PULSAR_SKILLS", "/usr/share/pulsar/skills"),
        model_unit_dir: common::env_or("PULSAR_QUADLET_DIR", &format!("{config}/containers/systemd")),
        model_port: common::env_or("PULSAR_MODEL_PORT", "8080"),
        model_key: common::env_or("PULSAR_MODEL_KEY", &format!("{config}/pulsar/model-key")),
        home,
        config,
    }
}

fn runtime() -> String {
    common::env_or("XDG_RUNTIME_DIR", "/tmp")
}

// ---------------------------------------------------------------------------
// Small things used throughout.
// ---------------------------------------------------------------------------

fn cmd(prog: &str, args: &[&str]) -> Command {
    let mut c = std::process::Command::new(prog);
    c.args(args);
    c
}

/// A line to stderr. One that can't be written (stderr closed) is let go.
fn err(s: &str) {
    common::flush();
    let _ = std::io::stderr().write_all(s.as_bytes());
    check_sig();
}

/// The lines of a text that end in a newline; a last one that doesn't is
/// left out.
fn lines(text: &str) -> Vec<&str> {
    let mut v: Vec<&str> = text.split('\n').collect();
    v.pop();
    v
}

/// Records that end in a NUL byte.
fn records(b: &[u8]) -> Vec<String> {
    let mut v: Vec<String> = b.split(|&c| c == 0).map(|r| String::from_utf8_lossy(r).into_owned()).collect();
    v.pop();
    v
}

/// A line's first n fields, split at runs of the given blanks: those at
/// its start and its end are dropped, and the last field takes the rest.
fn fields(line: &str, blanks: &[char], n: usize) -> Vec<String> {
    let mut v = Vec::with_capacity(n);
    let mut s = line.trim_start_matches(|c| blanks.contains(&c));
    for i in 0..n {
        if i + 1 == n {
            v.push(s.trim_end_matches(|c| blanks.contains(&c)).to_string());
            break;
        }
        match s.find(|c| blanks.contains(&c)) {
            Some(j) => {
                v.push(s[..j].to_string());
                s = s[j..].trim_start_matches(|c| blanks.contains(&c));
            }
            None => {
                v.push(s.to_string());
                s = "";
            }
        }
    }
    v
}

const WS: &[char] = &[' ', '\t', '\n'];
const TAB: &[char] = &['\t'];

/// The folder this runs in: $PWD when it names this folder (a path through
/// a link stays as the user wrote it), else the folder's own path.
fn pwd() -> String {
    use std::os::unix::fs::MetadataExt;
    let cwd = std::env::current_dir().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    let env = common::env_str("PWD");
    if env.starts_with('/') {
        if let (Ok(a), Ok(b)) = (std::fs::metadata(&env), std::fs::metadata(".")) {
            if a.dev() == b.dev() && a.ino() == b.ino() {
                return env;
            }
        }
    }
    cwd
}

/// An empty file made at path (one there is emptied). False, with the
/// reason on stderr, when it can't be.
fn made_empty(path: &str) -> bool {
    create(path, None).is_some()
}

/// A file opened to be written from its start, or None with the reason on
/// stderr.
fn create(path: &str, mode: Option<u32>) -> Option<std::fs::File> {
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    if let Some(m) = mode {
        o.mode(m);
    }
    match o.open(path) {
        Ok(f) => Some(f),
        Err(e) => {
            err(&format!("pulsar: {path}: {}\n", e));
            None
        }
    }
}

/// The folder a path is in; nothing for a name with no folder before it.
fn above(p: &str) -> String {
    std::path::Path::new(p).parent().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default()
}

/// A path's last name.
fn last_name(p: &str) -> String {
    std::path::Path::new(p).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// A path with its links followed and its dots worked out, the part of it
/// that isn't there taken as written: realpath -m, the command, since std
/// resolves only a path that exists. Its status and the path.
fn resolved(p: &str) -> (i32, String) {
    run::text(&mut cmd("realpath", &["-m", p]), None, false)
}

/// A folder made, with those above it. False, with the reason on stderr,
/// when it can't be.
fn made_folder(d: &str) -> bool {
    match std::fs::create_dir_all(d) {
        Ok(()) => true,
        Err(e) => {
            err(&format!("pulsar: {d}: {e}\n"));
            false
        }
    }
}

/// A file removed; one that isn't there is fine. False, with the reason on
/// stderr, when it can't be.
fn cleared(p: &str) -> bool {
    match common::gone(p) {
        Ok(()) => true,
        Err(e) => {
            err(&format!("pulsar: {p}: {e}\n"));
            false
        }
    }
}

/// A file put in place whole and private to the user (0600): written
/// beside it, then moved over whatever is there (a link is replaced, not
/// written through).
fn put_private(file: &str, bytes: &[u8]) -> std::io::Result<()> {
    let path = std::path::Path::new(file);
    let dir = path.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(std::path::Path::new("."));
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(bytes)?;
    tmp.persist(path).map_err(|e| e.error)?;
    Ok(())
}

/// The sha256 of some bytes, in hex.
fn sha256_hex(b: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect()
}

fn is_file_or_link(p: &str) -> bool {
    common::exists(p) || common::is_link(p)
}

// ---------------------------------------------------------------------------
// Signals, once a session has its end to run (run_cleanup): HUP, TERM and
// the others run it and then end this program by that signal; INT is the
// foreground command's, and ends this program only when that command died
// of it too.
// ---------------------------------------------------------------------------

static SIG: AtomicI32 = AtomicI32::new(0);
static CAUGHT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static CLEANUP: std::sync::Mutex<Option<Session>> = std::sync::Mutex::new(None);

const TRAP_SIGNALS: &[libc::c_int] =
    &[libc::SIGHUP, libc::SIGINT, libc::SIGUSR1, libc::SIGUSR2, libc::SIGALRM, libc::SIGPIPE, libc::SIGVTALRM, libc::SIGTERM];

extern "C" fn on_signal(s: libc::c_int) {
    if s != libc::SIGINT {
        SIG.store(s, Ordering::SeqCst);
    } else {
        let _ = SIG.compare_exchange(0, s, Ordering::SeqCst, Ordering::SeqCst);
    }
}

fn catch_signals() {
    for &s in TRAP_SIGNALS {
        unsafe {
            let mut sa: libc::sigaction = std::mem::zeroed();
            sa.sa_sigaction = on_signal as extern "C" fn(libc::c_int) as usize;
            sa.sa_flags = 0;
            libc::sigemptyset(&mut sa.sa_mask);
            libc::sigaction(s, &sa, std::ptr::null_mut());
        }
    }
    CAUGHT.store(true, Ordering::SeqCst);
}

/// The session's end, then death by the signal.
fn die_by(s: libc::c_int) -> ! {
    run_cleanup();
    common::flush();
    unsafe {
        libc::signal(s, libc::SIG_DFL);
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, s);
        libc::sigprocmask(libc::SIG_UNBLOCK, &set, std::ptr::null_mut());
        libc::raise(s);
    }
    std::process::exit(128 + s)
}

/// A fatal signal that came in meanwhile is acted on now.
fn check_sig() {
    if !CAUGHT.load(Ordering::SeqCst) {
        return;
    }
    let s = SIG.load(Ordering::SeqCst);
    if s != 0 && s != libc::SIGINT {
        die_by(s);
    }
}

/// A foreground command once the signals are caught: its status. A signal
/// that came in while it ran is acted on when it ends.
fn wait_fg(c: &mut Command) -> i32 {
    common::flush();
    let child = match c.spawn() {
        Ok(ch) => ch,
        Err(e) => return run::not_started(c.get_program(), &e, false),
    };
    let pid = child.id() as libc::pid_t;
    let mut st: libc::c_int = 0;
    loop {
        let r = unsafe { libc::waitpid(pid, &mut st, 0) };
        if r == pid {
            break;
        }
        if std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
            check_sig();
            continue;
        }
        return 1;
    }
    let sigd = libc::WIFSIGNALED(st);
    let code = if sigd { 128 + libc::WTERMSIG(st) } else { libc::WEXITSTATUS(st) };
    if SIG.load(Ordering::SeqCst) == libc::SIGINT {
        if sigd && libc::WTERMSIG(st) == libc::SIGINT {
            die_by(libc::SIGINT);
        }
        SIG.store(0, Ordering::SeqCst);
    }
    check_sig();
    code
}

/// exit, the session's end run first once there is one
fn finish(code: i32) -> ! {
    run_cleanup();
    exit(code)
}

fn sdie(msg: &str) -> ! {
    common::flush();
    let c = common::colors();
    err(&format!("{}pulsar:{} {}\n", c.fail, c.reset, msg));
    finish(1)
}

// ---------------------------------------------------------------------------
// Settings.
// ---------------------------------------------------------------------------

/// The image's recipe: the host's own Fedora toolbox, plus what the agents
/// run on. The release is /etc/os-release's VERSION_ID; 45 where that
/// can't be read.
fn sandbox_recipe(c: &Cfg) -> String {
    let os = common::read_text("/etc/os-release").unwrap_or_default();
    let mut ver = os.lines().filter_map(|l| l.strip_prefix("VERSION_ID=")).map(|v| v.replace('"', "")).collect::<Vec<_>>().join("\n");
    if ver.is_empty() {
        ver = "45".into();
    }
    format!(
        "FROM {}:{ver}\nRUN dnf -y install nodejs npm uv git python3 ripgrep fd-find jq && dnf clean all\nLABEL digital.arclight.pulsar.sandbox=1\n",
        c.sandbox_base
    )
}

/// Tagged by the recipe's hash, so a changed recipe is a new image.
fn sandbox_image(c: &Cfg) -> String {
    format!("localhost/pulsar-agent-sandbox:{}", &sha256_hex(sandbox_recipe(c).as_bytes())[..12])
}

fn sandbox_build(c: &Cfg) {
    let img = sandbox_image(c);
    if run::status_quiet(&mut cmd("podman", &["image", "exists", &img])) == 0 {
        return;
    }
    err(&format!("building the sandbox image {img} (once)\n"));
    // the recipe on podman's stdin; what podman prints goes to stderr
    let (st, said) =
        run::capture(&mut cmd("podman", &["build", "--quiet", "-t", &img, "-f", "-"]), Some(sandbox_recipe(c).as_bytes()), false);
    let _ = std::io::stderr().write_all(&said);
    if st != 0 {
        die("could not build the sandbox image");
    }
}

/// The project an agent started here is working in: the git root, else here.
pub fn project_root(dir: &str) -> (i32, String) {
    let (st, o) = run::text(&mut cmd("git", &["-C", dir, "rev-parse", "--show-toplevel"]), None, true);
    if st == 0 {
        return (0, o);
    }
    // no repository: the folder's own path, when it can be entered
    match std::fs::metadata(dir) {
        Err(e) => {
            err(&format!("pulsar: {dir}: {}\n", e));
            (1, String::new())
        }
        Ok(m) if !m.is_dir() => {
            err(&format!("pulsar: {dir}: Not a directory\n"));
            (1, String::new())
        }
        Ok(_) if !common::executable(dir) => {
            err(&format!("pulsar: {dir}: Permission denied\n"));
            (1, String::new())
        }
        Ok(_) => match std::fs::canonicalize(dir) {
            Ok(p) => (0, p.to_string_lossy().into_owned()),
            Err(_) => (1, String::new()),
        },
    }
}

/// A settings file's lines, each as it is written less its newline.
fn setting_lines(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    bytes.split_inclusive(|b| *b == b'\n').map(|l| l.strip_suffix(b"\n").unwrap_or(l))
}

/// A line of agent.conf, `key = value`: the key and the value. The spaces
/// around the = are no part of either, and a second = ends the value.
fn conf_fields(line: &[u8]) -> (&[u8], &[u8]) {
    static SEP: std::sync::OnceLock<regex::bytes::Regex> = std::sync::OnceLock::new();
    let mut f = SEP.get_or_init(|| regex::bytes::Regex::new(" *= *").unwrap()).splitn(line, 3);
    (f.next().unwrap_or(b""), f.next().unwrap_or(b""))
}

/// A line of agent-projects, `key<TAB>root<TAB>value`: the three.
fn project_fields(line: &[u8]) -> [&[u8]; 3] {
    let mut f = line.split(|b| *b == b'\t');
    [f.next().unwrap_or(b""), f.next().unwrap_or(b""), f.next().unwrap_or(b"")]
}

/// A settings file's bytes when it is there to read; nothing otherwise.
fn setting_file(path: &str) -> Vec<u8> {
    if common::readable(path) { std::fs::read(path).unwrap_or_default() } else { Vec::new() }
}

/// What the project's own file (.pulsar/agent.toml) says for a key: the
/// last `key = value` line before its first table, the value without its
/// quotes, its blanks and a comment after it. An agent can write this
/// file, so it is opened without waiting and read only when it is a plain
/// file (a FIFO there would hold every run), its first megabyte.
fn repo_setting(toml: &str, key: &str) -> String {
    use std::io::Read;
    const BLANK: &[u8] = b" \t\n\x0b\x0c\r";
    let Ok(f) = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(toml) else { return String::new() };
    if !f.metadata().is_ok_and(|m| m.is_file()) {
        return String::new();
    }
    let mut text = Vec::new();
    if f.take(1 << 20).read_to_end(&mut text).is_err() {
        return String::new();
    }
    let mut value: &[u8] = b"";
    for l in setting_lines(&text) {
        if l.iter().find(|b| !BLANK.contains(b)) == Some(&b'[') {
            break;
        }
        let (k, v) = conf_fields(l);
        if k == key.as_bytes() {
            value = v;
        }
    }
    let value = value.split(|b| *b == b'#').next().unwrap_or(b"");
    let value: Vec<u8> = value.iter().copied().filter(|b| !BLANK.contains(b) && *b != b'"' && *b != b'\'').collect();
    String::from_utf8_lossy(&value).into_owned()
}

/// key (sandbox|push|wrap) -> (value, where it came from), for project root.
/// In each file the last line for the key is the one that counts.
pub fn setting_resolve(key: &str, root: &str) -> (String, String) {
    let (mut base, mut src) = (String::new(), String::new());
    let (conf, projects) = (agent_conf(), agent_projects());
    for l in setting_lines(&setting_file(&projects)) {
        let [k, p, v] = project_fields(l);
        if k == key.as_bytes() && p == root.as_bytes() {
            base = String::from_utf8_lossy(v).into_owned();
        }
    }
    if !base.is_empty() {
        src = "this project, yours".into();
    }
    if base.is_empty() {
        for l in setting_lines(&setting_file(&conf)) {
            let (k, v) = conf_fields(l);
            if k == key.as_bytes() {
                base = String::from_utf8_lossy(v).into_owned();
            }
        }
        if !base.is_empty() {
            src = "global".into();
        }
    }
    if base.is_empty() {
        match key {
            "sandbox" => base = "off".into(),
            "push" | "wrap" => base = "on".into(),
            _ => {}
        }
        src = "default".into();
    }
    // The repo file can only tighten: sandbox on; push off or branches.
    let toml = format!("{root}/.pulsar/agent.toml");
    let repo = if common::readable(&toml) { repo_setting(&toml, key) } else { String::new() };
    let from_repo = "this project: .pulsar/agent.toml";
    match (key, repo.as_str()) {
        // named as the source even when it changes nothing: --no-sandbox
        // (agent_mode) can't overrule the project
        ("sandbox", "on") => {
            base = "on".into();
            src = from_repo.into();
        }
        ("push", "off") => {
            if base != "off" {
                base = "off".into();
                src = from_repo.into();
            }
        }
        ("push", "branches") => {
            if base == "on" {
                base = "branches".into();
                src = from_repo.into();
            }
        }
        _ => {}
    }
    // the value ends at its first tab: a tab in a hand-written value moves
    // the rest of it into the source, and the value is what is before it
    // ("on<TAB># keep it on" is on)
    let line = format!("{base}\t{src}");
    let (b, s) = line.split_once('\t').unwrap_or((&line, ""));
    (b.to_string(), s.to_string())
}

/// A project's path or an allowed one goes in a tab-separated file, a row a line.
fn path_ok(p: &str) {
    if p.contains('\t') || p.contains('\n') {
        // a tab or a line break always gets shlex's quotes around the path
        let q = shlex::try_quote(p).map_or_else(|_| format!("{p:?}"), |q| q.into_owned());
        die(&format!("a path with a tab or a line break in it can't be a project's: {q}"));
    }
}

/// A settings file written anew: the lines of the old one that `keep`
/// lets through, as they are written, then `line`. Whole or not at all
/// (put_private), its folder made first.
fn rewrite(file: &str, keep: impl Fn(&[u8]) -> bool, line: &str) -> std::io::Result<()> {
    let old = if common::readable(file) { std::fs::read(file)? } else { Vec::new() };
    let mut new: Vec<u8> = Vec::new();
    for l in setting_lines(&old).filter(|l| keep(l)) {
        new.extend_from_slice(l);
        new.push(b'\n');
    }
    new.extend_from_slice(line.as_bytes());
    std::fs::create_dir_all(above(file))?;
    put_private(file, &new)
}

/// Whether a value allows that path, read-only or read-write.
fn allows(value: &[u8], path: &str) -> bool {
    value == path.as_bytes() || value.strip_suffix(b":rw") == Some(path.as_bytes())
}

fn setting_write(c: &Cfg, key: &str, value: &str, here: bool, root: &str) {
    path_ok(root);
    if here {
        let keep = |l: &[u8]| {
            let [k, p, _] = project_fields(l);
            !(k == key.as_bytes() && p == root.as_bytes())
        };
        common::or_die(rewrite(&c.agent_projects, keep, &format!("{key}\t{root}\t{value}\n")), &c.agent_projects);
    } else {
        let keep = |l: &[u8]| conf_fields(l).0 != key.as_bytes();
        common::or_die(rewrite(&c.agent_conf, keep, &format!("{key} = {value}\n")), &c.agent_conf);
    }
}

/// What names a project's gate: the start of its path's hash.
fn gate_id(s: &str) -> String {
    sha256_hex(s.as_bytes())[..16].to_string()
}

/// Extra paths the user lets into the sandbox, global and this project's:
/// "path" or "path:rw", each once, in the order written. Never from the
/// repo file.
fn sandbox_allows(c: &Cfg, root: &str) -> Vec<String> {
    let mut all: Vec<String> = Vec::new();
    let mut add = |v: &[u8]| {
        let v = String::from_utf8_lossy(v).into_owned();
        if !all.contains(&v) {
            all.push(v);
        }
    };
    for l in setting_lines(&setting_file(&c.agent_conf)) {
        let (k, v) = conf_fields(l);
        if k == b"allow" {
            add(v);
        }
    }
    for l in setting_lines(&setting_file(&c.agent_projects)) {
        let [k, p, v] = project_fields(l);
        if k == b"allow" && p == root.as_bytes() {
            add(v);
        }
    }
    all
}

fn sandbox_allow(c: &Cfg, want: &str, here: bool, root: &str, rw: bool) {
    if want.is_empty() {
        die("usage: pulsar agent sandbox allow <path> [--rw] [--here]");
    }
    let (st, path) = resolved(want);
    common::exit_unless_ok(st);
    if !common::exists(&path) {
        die(&format!("no such path: {path}"));
    }
    path_ok(&path);
    path_ok(root);
    let home = &c.home;
    if format!("{home}/").starts_with(&format!("{}/", path.strip_suffix('/').unwrap_or(&path))) {
        die(&format!("that would let the whole of {path} in; allow the one file or folder you need"));
    }
    for k in [".ssh", ".gnupg", ".local/share/keyrings", ".config/gh", ".password-store"] {
        if path.starts_with(&format!("{home}/{k}")) {
            err(&format!("warning: {path} holds keys or tokens; the agent in the sandbox can read them\n"));
            break;
        }
    }
    let entry = if rw { format!("{path}:rw") } else { path.clone() };
    // the path's line, read-only or read-write, is replaced by the new one
    if here {
        let keep = |l: &[u8]| {
            let [k, p, v] = project_fields(l);
            !(k == b"allow" && p == root.as_bytes() && allows(v, &path))
        };
        common::or_die(rewrite(&c.agent_projects, keep, &format!("allow\t{root}\t{entry}\n")), &c.agent_projects);
    } else {
        let keep = |l: &[u8]| {
            let (k, v) = conf_fields(l);
            !(k == b"allow" && allows(v, &path))
        };
        common::or_die(rewrite(&c.agent_conf, keep, &format!("allow = {entry}\n")), &c.agent_conf);
    }
    out(&format!(
        "allowed into the sandbox{}: {path} ({})\n",
        if here { format!(" for {root}") } else { String::new() },
        if rw { "read-write" } else { "read-only" }
    ));
}

/// The path's lines taken out of both files, every project's included.
fn sandbox_disallow(c: &Cfg, want: &str) {
    let (st, path) = resolved(want);
    common::exit_unless_ok(st);
    if common::readable(&c.agent_conf) {
        let keep = |l: &[u8]| {
            let (k, v) = conf_fields(l);
            !(k == b"allow" && allows(v, &path))
        };
        common::or_die(rewrite(&c.agent_conf, keep, ""), &c.agent_conf);
    }
    if common::readable(&c.agent_projects) {
        let keep = |l: &[u8]| {
            let [k, _, v] = project_fields(l);
            !(k == b"allow" && allows(v, &path))
        };
        common::or_die(rewrite(&c.agent_projects, keep, ""), &c.agent_projects);
    }
    out(&format!("no longer allowed: {path}\n"));
}

/// Programs the agent's own hooks run that live in $HOME and are not let
/// in: the sandbox cannot see them. Claude Code only, for now. Settings
/// that aren't JSON end the run (status 2).
fn sandbox_hook_hints(c: &Cfg, name: &str, root: &str) {
    let settings = format!("{}/.claude/settings.json", c.home);
    if !(name == "claude" && common::readable(&settings)) {
        return;
    }
    let allowed = sandbox_allows(c, root);
    // every command the settings name, however deep
    fn commands(v: &crate::jv::Value, out: &mut String) {
        match v {
            crate::jv::Value::Object(o) => {
                if let Some(crate::jv::Value::String(c)) = o.get("command") {
                    out.push_str(c);
                    out.push('\n');
                }
                o.values().for_each(|x| commands(x, out));
            }
            crate::jv::Value::Array(a) => a.iter().for_each(|x| commands(x, out)),
            _ => {}
        }
    }
    let Some(vals) = crate::jv::file_values(&settings) else {
        err(&format!("pulsar: {settings} is not JSON\n"));
        exit(2)
    };
    let mut named = String::new();
    vals.iter().for_each(|v| commands(v, &mut named));
    // the program each command line starts with, once each
    let programs: std::collections::BTreeSet<&str> =
        named.split('\n').filter_map(|l| l.split([' ', '\t']).find(|w| !w.is_empty())).collect();
    for cm in programs {
        let Ok(bin) = which::which(cm) else { continue };
        let bin = bin.to_string_lossy();
        if !bin.starts_with(&format!("{}/", c.home)) {
            continue;
        }
        if allowed.iter().any(|a| a.strip_suffix(":rw").unwrap_or(a) == bin) {
            continue;
        }
        err(&format!(
            "note: your claude hooks run {cm} ({bin}), which the sandbox cannot see: pulsar agent sandbox allow {bin}\n"
        ));
    }
}

/// The project whose settings apply here: the git root, or for one of its
/// worktrees inside it, the main checkout.
fn settings_root() -> String {
    settings_root_of(&pwd())
}

/// The same, for a folder.
pub fn settings_root_of(dir: &str) -> String {
    let r = project_root(dir).1;
    match worktree_main(&r) {
        Some((m, _)) => m,
        None => r,
    }
}

pub fn agent_sandbox(args: &[String]) -> ! {
    let c = cfg();
    let sub = args.first().cloned().unwrap_or_default();
    let (mut here, mut rw) = (false, false);
    let mut rest: Vec<String> = Vec::new();
    for a in args.iter().skip(1) {
        match a.as_str() {
            "--here" => here = true,
            "--rw" => rw = true,
            _ => rest.push(a.clone()),
        }
    }
    let root = settings_root();
    let r0 = rest.first().map(|s| s.as_str()).unwrap_or("");
    match sub.as_str() {
        "" => {
            let sb = setting_resolve("sandbox", &root);
            let push = setting_resolve("push", &root);
            let mirror = format!("{}/{}.git", c.gate_dir, gate_id(&root));
            out(&format!("project  {root}\n"));
            out(&format!("sandbox  {}  ({})\n", sb.0, sb.1));
            out(&format!("push     {}  ({})\n", push.0, push.1));
            for al in sandbox_allows(&c, &root) {
                if !al.is_empty() {
                    out(&format!("allow    {al}\n"));
                }
            }
            if common::is_dir(&mirror) {
                // host-git: the gate's own mirror, which no agent writes
                let (st, urls) = run::capture(&mut cmd("git", &["-C", &mirror, "config", "--get-regexp", "^remote\\..*\\.url$"]), None, true);
                for l in lines(&String::from_utf8_lossy(&urls)) {
                    out(&format!("{}  (pinned)\n", remote_line().replace(l, "remote   ${1} -> ")));
                }
                common::exit_unless_ok(st);
            }
            let wrap = setting_resolve("wrap", &root).0;
            out(&format!(
                "wrap     {}  (typing an agent's name in bash goes through pulsar agent run)\n",
                if wrap == "off" { "off" } else { "on" }
            ));
            for row in agent_rows() {
                let n = row.name;
                let Some(native) = native_launcher(&n) else { continue };
                if is_our_shim(&format!("{}/{n}", c.agent_shims)) {
                    continue;
                }
                if wrap == "off" {
                    out(&format!(
                        "note     {n} runs from {native} as installed: pulsar agent run {n} sandboxes it (wrap is off)\n"
                    ));
                }
            }
        }
        "on" | "off" => {
            if !rest.is_empty() {
                die("usage: pulsar agent sandbox on|off [--here]");
            }
            setting_write(&c, "sandbox", &sub, here, &root);
            if here {
                out(&format!("sandbox {sub} for {root}\n"));
            } else {
                out(&format!("sandbox {sub} (global)\n"));
            }
            let eff = setting_resolve("sandbox", &root);
            if eff.0 != sub {
                out(&format!("here it stays {}: {}\n", eff.0, eff.1));
            }
        }
        "push" => {
            if !matches!(r0, "on" | "off" | "branches") {
                die("usage: pulsar agent sandbox push on|off|branches [--here]");
            }
            setting_write(&c, "push", r0, here, &root);
            if here {
                out(&format!("push {r0} for {root}\n"));
            } else {
                out(&format!("push {r0} (global)\n"));
            }
        }
        "wrap" => {
            // whether typing an agent's name goes through `agent run`
            // (/etc/profile.d/pulsar-agents.sh); global, read by every shell
            if !matches!(r0, "on" | "off") {
                die("usage: pulsar agent sandbox wrap on|off");
            }
            if here {
                die("wrap is global: every shell reads it");
            }
            setting_write(&c, "wrap", r0, false, &root);
            out(&format!(
                "typing an agent's name {} through pulsar agent run, in new shells\n",
                if r0 == "on" { "goes" } else { "no longer goes" }
            ));
        }
        "allow" => {
            if rest.len() != 1 {
                die("usage: pulsar agent sandbox allow <path> [--rw] [--here]");
            }
            sandbox_allow(&c, r0, here, &root, rw);
        }
        "disallow" => {
            if rest.len() != 1 {
                die("usage: pulsar agent sandbox disallow <path>");
            }
            sandbox_disallow(&c, r0);
        }
        "list" => {
            if !(common::readable(&c.agent_projects) && common::nonempty(&c.agent_projects)) {
                out("no per-project settings\n");
                exit(0);
            }
            let Some(text) = read_input(&c.agent_projects) else { exit(1) };
            for l in lines(&text) {
                let f = fields(l, TAB, 3);
                let gone = if common::is_dir(&f[1]) { "" } else { "  (gone)" };
                out(&format!("{} {} {}{gone}\n", pad(&f[0], 8), pad(&f[2], 9), f[1]));
            }
        }
        "repin" => {
            // The remotes are pinned when a project first runs sandboxed.
            // After a real change of remote, the user says so, here.
            common::remove_inside(&format!("{}/{}.git", c.gate_dir, gate_id(&root)), &c.gate_dir);
            out(&format!("unpinned {root}: its remotes are pinned again on the next sandboxed run\n"));
        }
        "-h" | "--help" => crate::agents::agent_help(),
        _ => die(&format!("unknown sandbox command: {sub} (see: pulsar agent --help)")),
    }
    exit(0)
}

/// A line git prints for a remote's URL, `remote.<name>.url <url>`: the
/// name is what the pattern keeps (a name may hold dots, so up to the last
/// `.url `).
fn remote_line() -> regex::Regex {
    regex::Regex::new(r"^remote\.(.*)\.url ").unwrap()
}

/// A file's text, or None with the reason on stderr.
fn read_input(p: &str) -> Option<String> {
    match std::fs::read(p) {
        Ok(b) => Some(String::from_utf8_lossy(&b).into_owned()),
        Err(e) => {
            err(&format!("pulsar: {p}: {}\n", e));
            None
        }
    }
}

/// Padded with spaces to n bytes.
fn pad(s: &str, n: usize) -> String {
    let mut r = s.to_string();
    while r.len() < n {
        r.push(' ');
    }
    r
}

// ---------------------------------------------------------------------------
// The sandbox's own home, per agent, persistent. The user's settings flow IN
// at every start; nothing flows out but the login.
// ---------------------------------------------------------------------------

/// What of the user's agent setup goes in, relative to $HOME, as "copy
/// <rel>" and "ro <rel>" lines.
fn agent_sync_paths(c: &Cfg, name: &str) -> String {
    fn each(how: &str, v: &[&str]) -> String {
        v.iter().map(|r| format!("{how} {r}\n")).collect()
    }
    match name {
        "claude" => {
            let mut s = each(
                "copy",
                &[".claude.json", ".claude/settings.json", ".claude/settings.local.json", ".claude/keybindings.json", ".claude/.credentials.json"],
            );
            // CLAUDE.md and whatever it @-imports beside it
            for f in common::matches(&format!("{}/.claude", c.home), "*.md") {
                if common::exists(&f) {
                    s.push_str(&format!("copy .claude/{}\n", last_name(&f)));
                }
            }
            s + &each("ro", &[".claude/commands", ".claude/agents", ".claude/skills", ".claude/rules", ".claude/hooks", ".claude/plugins", ".claude/themes"])
        }
        "codex" => {
            each("copy", &[".codex/config.toml", ".codex/AGENTS.md", ".codex/AGENTS.override.md", ".codex/auth.json"])
                + &each("ro", &[".codex/prompts", ".codex/skills", ".agents/skills"])
        }
        // agy keeps its login in the keyring, which the sandbox cannot
        // reach: a sandbox signs in once by itself and keeps it.
        "agy" => {
            each(
                "copy",
                &[
                    ".gemini/antigravity-cli/settings.json",
                    ".gemini/antigravity-cli/keybindings.json",
                    ".gemini/config/mcp_config.json",
                    ".gemini/config/hooks.json",
                    ".gemini/GEMINI.md",
                    ".gemini/AGENTS.md",
                    ".gemini/config/GEMINI.md",
                    ".gemini/config/AGENTS.md",
                ],
            ) + &each(
                "ro",
                &[".gemini/config/rules", ".gemini/config/skills", ".gemini/config/plugins", ".gemini/skills", ".gemini/antigravity-cli/skills"],
            )
        }
        "gemini" => {
            each("copy", &[".gemini/settings.json", ".gemini/GEMINI.md", ".gemini/oauth_creds.json", ".gemini/google_accounts.json"])
                + &each("ro", &[".gemini/commands", ".gemini/skills"])
        }
        // a login made under opencode 1.x is auth.json; one made under 2
        // lives only in its database, which goes neither in nor out
        "opencode" => each("copy", &[".local/share/opencode/auth.json"]) + &each("ro", &[".config/opencode", ".agents/skills"]),
        "aider" => each("copy", &[".aider.conf.yml"]),
        _ => String::new(),
    }
}

/// The login: the one thing copied back out, so both modes stay signed in.
fn agent_cred_path(name: &str) -> Option<&'static str> {
    match name {
        "claude" => Some(".claude/.credentials.json"),
        "codex" => Some(".codex/auth.json"),
        "gemini" => Some(".gemini/oauth_creds.json"),
        "opencode" => Some(".local/share/opencode/auth.json"),
        _ => None,
    }
}

/// That folder of the home, and each above it up to the home, a real one:
/// a link or a file the agent left in a folder's place is removed first.
fn sandbox_home_dirs(home: &str, rel: &str) -> bool {
    let mut d = home.to_string();
    for part in rel.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            return false;
        }
        d = format!("{d}/{part}");
        if (common::is_link(&d) || (common::exists(&d) && !common::is_dir(&d))) && !cleared(&d) {
            return false;
        }
        if !common::is_dir(&d) {
            use std::os::unix::fs::DirBuilderExt;
            if let Err(e) = std::fs::DirBuilder::new().mode(0o700).create(&d) {
                err(&format!("pulsar: {d}: {e}\n"));
                return false;
            }
        }
    }
    true
}

fn sandbox_sync_in(c: &Cfg, name: &str, home: &str) {
    common::or_die(std::fs::create_dir_all(home), home);
    common::or_die(std::fs::set_permissions(home, std::fs::Permissions::from_mode(0o700)), home);
    for l in lines(&agent_sync_paths(c, name)) {
        let f = fields(l, WS, 2);
        let (how, rel) = (&f[0], &f[1]);
        if !(how == "copy" && !rel.is_empty()) {
            continue;
        }
        let host = format!("{}/{rel}", c.home);
        let inside = format!("{home}/{rel}");
        if !sandbox_home_dirs(home, &above(rel)) {
            die(&format!("could not ready {} for the sandbox", above(&inside)));
        }
        if common::exists(&host) {
            // cp, the command: a link stays a link, the mode and the times
            // come along, and what is in its place is removed first, never
            // written through
            common::exit_unless_ok(run::status(&mut cmd("cp", &["-a", "--remove-destination", &host, &inside])));
            // the host's pulsar MCP server is not reachable from in here
            if rel == ".claude.json" || rel == ".gemini/config/mcp_config.json" {
                if let Some(text) = crate::jv::edited(&inside, |v| crate::jv::del_path(v, &["mcpServers", "pulsar"])) {
                    common::or_die(put_private(&inside, text.as_bytes()), &inside);
                }
            }
            // Codex: the block pulsar agent add wrote (marked), nothing of
            // the user's: our comment line, the table header and its keys,
            // up to the next table. The file's own bytes, each line kept as
            // it is written.
            if rel == ".codex/config.toml" {
                let marked = |l: &[u8]| l.starts_with(b"# pulsar-mcp: written by");
                let text = std::fs::read(&inside).unwrap_or_default();
                if setting_lines(&text).any(marked) {
                    let mut skip = false;
                    let mut kept: Vec<u8> = Vec::new();
                    for l in setting_lines(&text) {
                        if marked(l) {
                            skip = true;
                            continue;
                        }
                        if skip && l.starts_with(b"[") && !l.starts_with(b"[mcp_servers.pulsar]") {
                            skip = false;
                        }
                        if !skip {
                            kept.extend_from_slice(l);
                            kept.push(b'\n');
                        }
                    }
                    common::or_die(put_private(&inside, &kept), &inside);
                }
            }
        } else {
            // gone on the host: gone in here too, not left over from before
            common::or_die(common::gone(&inside), &inside);
        }
    }
}

/// The read-only half, as podman -v arguments.
fn sandbox_ro_mounts(c: &Cfg, name: &str) -> Vec<String> {
    let mut v = Vec::new();
    for l in lines(&agent_sync_paths(c, name)) {
        let f = fields(l, WS, 2);
        let p = format!("{}/{}", c.home, f[1]);
        if f[0] == "ro" && common::is_dir(&p) {
            v.push(format!("{p}:{p}:ro"));
        }
    }
    v
}

/// At the end of a session: the refreshed login goes back, if it is still
/// JSON, if it changed in here, and if the host's copy did NOT change
/// meanwhile. Read once, folder by folder and never through a link
/// (safe_fs), a megabyte at most.
fn sandbox_creds_out(c: &Cfg, name: &str, home: &str, before: &str) {
    let Some(rel) = agent_cred_path(name) else { return };
    let host = format!("{}/{rel}", c.home);
    if before.is_empty() {
        return;
    }
    let ours = match std::fs::read(&host) {
        Ok(b) => b,
        Err(e) => {
            err(&format!("pulsar: {host}: {e}\n"));
            return;
        }
    };
    if sha256_hex(&ours) != before {
        return;
    }
    let Ok(theirs) = pulsar_core::safe_fs::read_under(home, rel, 1048576) else { return };
    if !crate::jv::holds(&theirs) || theirs == ours {
        return;
    }
    if let Err(e) = put_private(&host, &theirs) {
        err(&format!("pulsar: {host}: {e}\n"));
    }
}

/// Upstream tracking for what the agent pushed: only branch.<b>.remote and
/// .merge, only for a local branch of that name with no upstream yet, and
/// only for a remote the gate had pinned.
fn sandbox_tracking(root: &str, log: &str, mirror: &str) {
    if !common::nonempty(log) {
        cleared(log);
        return;
    }
    // each remote and ref the gate wrote down, once, in byte order
    let text = read_input(log).unwrap_or_default();
    let pushed: std::collections::BTreeSet<&str> = text.split('\n').collect();
    for l in pushed {
        let f = fields(l, TAB, 2);
        let (remote, rf) = (&f[0], &f[1]);
        let Some(b) = rf.strip_prefix("refs/heads/") else { continue };
        // host-git: no repository
        if run::status_quiet(cmd("git", &["check-ref-format", "--branch", b]).stdout(Stdio::null())) != 0 {
            continue;
        }
        // host-git: the gate's own mirror, which no agent writes
        if run::status_quiet(cmd("git", &["-C", mirror, "config", &format!("remote.{remote}.url")]).stdout(Stdio::null())) != 0 {
            continue;
        }
        // host-git: reads and writes config before the agent starts; runs nothing
        if run::status(&mut cmd("git", &["-C", root, "show-ref", "--verify", "--quiet", &format!("refs/heads/{b}")])) != 0 {
            continue;
        }
        if run::status_quiet(cmd("git", &["-C", root, "config", &format!("branch.{b}.remote")]).stdout(Stdio::null())) == 0 {
            continue;
        }
        run::status(&mut cmd("git", &["-C", root, "config", &format!("branch.{b}.remote"), remote]));
        run::status(&mut cmd("git", &["-C", root, "config", &format!("branch.{b}.merge"), rf]));
        err(&format!("note: {b} now tracks {remote}/{b}\n"));
    }
    cleared(log);
}

// ---------------------------------------------------------------------------
// Git runs things out of its own files: a hook, core.fsmonitor, any config
// it is pointed at. What a mount can close is closed before the agent
// starts; what it cannot is checked when the session ends, before Pulsar
// runs git itself.
// ---------------------------------------------------------------------------

/// Refuse a project whose git directory the sandbox cannot protect.
fn sandbox_git_check(root: &str) {
    let g = format!("{root}/.git");
    if !is_file_or_link(&g) {
        return;
    }
    if !(common::is_dir(&g) && !common::is_link(&g)) {
        die(&format!("{root}/.git is not a folder: this is a linked worktree or a submodule, and its git directory is outside the project, where the sandbox cannot protect it; start the agent from the main checkout"));
    }
    if common::exists(&format!("{g}/commondir")) {
        die(&format!("{root}/.git/commondir exists, which a plain repository never has: git would read its config and hooks from wherever it points. Read it before starting an agent here"));
    }
}

/// Each folder between root and path bound onto itself, as a mount point.
fn sandbox_git_pin(root: &str, path: &str, out: &mut Vec<String>) {
    let pre = format!("{root}/");
    for d in std::path::Path::new(path).ancestors().skip(1) {
        let d = d.to_string_lossy();
        if d == root || !d.starts_with(&pre) {
            break;
        }
        out.push(format!("{d}:{d}"));
    }
}

/// A tree walked from `top` down, no link followed, `top` itself not
/// followed either when it is one (walkdir).
fn walk(top: &str) -> walkdir::WalkDir {
    walkdir::WalkDir::new(top).follow_links(false).follow_root_links(false)
}

/// The git mounts, one podman -v per line: each git directory bound onto
/// itself and its config and hooks read-only, then what the project's
/// config points at. A step that fails ends the list there.
fn sandbox_git_mounts(c: &Cfg, root: &str, wtgit: &str) -> Vec<String> {
    let mut o = Vec::new();
    let g = format!("{root}/.git");
    if !common::is_dir(&g) {
        return o;
    }
    o.push(format!("{g}:{g}"));
    if common::exists(&format!("{g}/config")) {
        o.push(format!("{g}/config:{g}/config:ro"));
    }
    if !made_folder(&format!("{g}/hooks")) {
        return o;
    }
    o.push(format!("{g}/hooks:{g}/hooks:ro"));
    // per-worktree config, which git reads once the repository turns it on
    let cw = format!("{g}/config.worktree");
    if !is_file_or_link(&cw) && !made_empty(&cw) {
        return o;
    }
    o.push(format!("{cw}:{cw}:ro"));
    // Pulsar's snapshots (agent undo, diff): not the agent's to delete or forge
    if !made_folder(&format!("{g}/refs/pulsar")) {
        return o;
    }
    o.push(format!("{g}/refs:{g}/refs"));
    o.push(format!("{g}/refs/pulsar:{g}/refs/pulsar:ro"));
    // linked worktrees: their git side is not the agent's to change, nor is
    // the .git file in one that lives in the project
    if !made_folder(&format!("{g}/worktrees")) {
        return o;
    }
    o.push(format!("{g}/worktrees:{g}/worktrees:ro"));
    for w in common::matches(&g, "worktrees/*/gitdir") {
        if !common::is_file(&w) {
            continue;
        }
        let (st, w) = resolved(&first_line(&w));
        if st != 0 {
            return o;
        }
        if let Some(rest) = w.strip_prefix(&format!("{root}/")) {
            if rest.ends_with("/.git") && common::is_file(&w) && !common::is_link(&w) {
                o.push(format!("{w}:{w}:ro"));
            }
        }
    }
    // The worktree the agent works in: its index, HEAD and logs are its to
    // write; the files that say where its repository is are not.
    if !wtgit.is_empty() {
        o.push(format!("{wtgit}:{wtgit}"));
        let wcw = format!("{wtgit}/config.worktree");
        if !common::exists(&wcw) && !made_empty(&wcw) {
            return o;
        }
        for f in ["commondir", "gitdir", "config.worktree"] {
            o.push(format!("{wtgit}/{f}:{wtgit}/{f}:ro"));
        }
    }
    if common::is_dir(&format!("{g}/modules")) {
        // each submodule's config: every plain file of that name under
        // modules, in byte order; a folder that can't be read is said
        let mut configs: Vec<String> = walk(&format!("{g}/modules"))
            .into_iter()
            .filter_map(|e| e.map_err(|e| err(&format!("pulsar: {e}\n"))).ok())
            .filter(|e| e.file_name() == "config" && e.file_type().is_file())
            .map(|e| e.path().to_string_lossy().into_owned())
            .collect();
        configs.sort();
        for p in configs {
            let d = above(&p);
            if !made_folder(&format!("{d}/hooks")) {
                return o;
            }
            sandbox_git_pin(&g, &d, &mut o);
            o.push(format!("{d}:{d}"));
            o.push(format!("{p}:{p}:ro"));
            o.push(format!("{d}/hooks:{d}/hooks:ro"));
        }
    }
    // A repository of its own in the project (a vendored checkout with its
    // .git folder): its hooks and config read-only, pinned in place
    let wts = format!("{root}/.worktrees");
    // every folder named .git in the project, in byte order; the
    // project's own and what is under .worktrees are not walked
    let mut inner: Vec<String> = walk(root)
        .into_iter()
        .filter_entry(|e| e.path() != std::path::Path::new(&g) && e.path() != std::path::Path::new(&wts))
        .flatten()
        .filter(|e| e.file_name() == ".git" && e.file_type().is_dir())
        .map(|e| e.path().to_string_lossy().into_owned())
        .collect();
    inner.sort();
    for d in inner {
        if !common::is_file(&format!("{d}/HEAD")) {
            continue;
        }
        if !made_folder(&format!("{d}/hooks")) {
            return o;
        }
        sandbox_git_pin(root, &d, &mut o);
        o.push(format!("{d}:{d}"));
        o.push(format!("{d}/hooks:{d}/hooks:ro"));
        let dc = format!("{d}/config");
        if common::is_file(&dc) && !common::is_link(&dc) {
            o.push(format!("{dc}:{dc}:ro"));
        }
        let dcw = format!("{d}/config.worktree");
        if !is_file_or_link(&dcw) && !made_empty(&dcw) {
            return o;
        }
        if !common::is_link(&dcw) {
            o.push(format!("{dcw}:{dcw}:ro"));
        }
    }
    // As the user's git reads it: every scope, includes followed. An include
    // is relative to the file that names it; hooksPath to the checkout.
    // host-git: reads config, runs nothing: what the defuse checks
    let (_, listing) = run::capture(
        &mut cmd(
            "git",
            &["-C", root, "config", "--show-origin", "--get-regexp", "^(core\\.hookspath|include\\.path|includeif\\..*\\.path)$"],
        ),
        None,
        true,
    );
    let listing = String::from_utf8_lossy(&listing).into_owned();
    for line in lines(&listing) {
        let src = line.split('\t').next().unwrap_or(line);
        let src = src.strip_prefix("file:").unwrap_or(src);
        let line = match line.find('\t') {
            Some(i) => &line[i + 1..],
            None => line,
        };
        let key = line.split(' ').next().unwrap_or(line);
        let mut val = match line.find(' ') {
            Some(i) => line[i + 1..].to_string(),
            None => line.to_string(),
        };
        if let Some(r) = val.strip_prefix("~/") {
            val = format!("{}/{r}", c.home);
        }
        if key == "core.hookspath" {
            if !val.starts_with('/') {
                val = format!("{root}/{val}");
            }
            let (st, v) = resolved(&val);
            if st != 0 {
                return o;
            }
            val = v;
            if format!("{val}/").starts_with(&format!("{root}/")) && !made_folder(&val) {
                return o;
            }
        } else {
            if !val.starts_with('/') {
                val = format!("{}/{val}", beside(src));
            }
            let (st, v) = resolved(&val);
            if st != 0 {
                return o;
            }
            val = v;
        }
        if val.starts_with(&format!("{root}/")) {
            if !common::exists(&val) {
                continue;
            }
            sandbox_git_pin(root, &val, &mut o);
            o.push(format!("{val}:{val}:ro"));
        }
    }
    o
}

/// (the main checkout, the git directory), when wt is a linked worktree
/// inside its main checkout (pulsar_core::git).
fn worktree_main(wt: &str) -> Option<(String, String)> {
    let (m, g) = pulsar_core::git::worktree_main(wt)?;
    Some((m.to_string_lossy().into_owned(), g.to_string_lossy().into_owned()))
}

/// A file's first line, without its newline; nothing when it can't be read.
fn first_line(p: &str) -> String {
    use std::io::BufRead;
    let mut line = Vec::new();
    if let Ok(f) = std::fs::File::open(p) {
        if std::io::BufReader::new(f).read_until(b'\n', &mut line).is_err() {
            line.clear();
        }
    }
    run::trimmed(&line)
}

/// The folder a config file is in, for a path it names relative to
/// itself: "." for an origin that is no path (git's "command line:").
fn beside(origin: &str) -> String {
    let d = above(origin);
    if d.is_empty() { ".".into() } else { d }
}

/// What a path is now, to compare later (safe_fs::ident: a plain file's
/// hash, anything else's device and inode), never following a link or
/// opening a FIFO; nothing where it can't be told.
fn ident(p: &str) -> String {
    pulsar_core::safe_fs::ident(p).unwrap_or_default()
}

/// What in the tree could make the user's git run something, as
/// NUL-separated records, each with its content or its identity. `strict`:
/// a path that can't be resolved stops it, with that status.
fn sandbox_git_state(root: &str, strict: bool) -> (Vec<u8>, Option<i32>) {
    let mut o: Vec<u8> = Vec::new();
    let g = format!("{root}/.git");
    // everything named .git in the project but its own, which is not walked
    let nested = walk(root)
        .into_iter()
        .filter_entry(|e| e.path() != std::path::Path::new(&g))
        .flatten()
        .filter(|e| e.file_name() == ".git")
        .map(|e| e.path().to_string_lossy().into_owned());
    for p in nested {
        let id = ident(&p);
        match id.strip_prefix("id ") {
            Some(x) => o.extend(format!("x\t{x}\t{p}\0").into_bytes()),
            None => o.extend(format!("f\t{id}\t{p}\0").into_bytes()),
        }
    }
    if !common::is_dir(&g) {
        return (o, None);
    }
    // everything named commondir in the git directory; worktrees is not walked
    let worktrees = format!("{g}/worktrees");
    let commondirs = walk(&g)
        .into_iter()
        .filter_entry(|e| e.path() != std::path::Path::new(&worktrees))
        .flatten()
        .filter(|e| e.file_name() == "commondir")
        .map(|e| e.path().to_string_lossy().into_owned());
    for p in commondirs {
        let id = ident(&p);
        o.extend(format!("c\t{}\t{p}\0", id.strip_prefix("id ").unwrap_or(&id)).into_bytes());
    }
    // config the project's config names in the project that isn't there yet
    // host-git: its own repository named, fsmonitor off; lists files, runs nothing
    let (_, listing) = run::capture(
        cmd("git", &["-C", root, "-c", "core.fsmonitor=false", "config", "--show-origin", "--get-regexp", "^(include\\.path|includeif\\..*\\.path)$"])
            .env("GIT_DIR", &g)
            .env("GIT_COMMON_DIR", &g),
        None,
        true,
    );
    let listing = String::from_utf8_lossy(&listing).into_owned();
    for line in lines(&listing) {
        let src = line.split('\t').next().unwrap_or(line);
        let src = src.strip_prefix("file:").unwrap_or(src);
        let v = match line.find('\t') {
            Some(i) => &line[i + 1..],
            None => line,
        };
        let mut val = match v.find(' ') {
            Some(i) => v[i + 1..].to_string(),
            None => v.to_string(),
        };
        if val.starts_with("~/") {
            continue;
        }
        if !val.starts_with('/') {
            val = format!("{}/{val}", beside(src));
        }
        let (st, v) = resolved(&val);
        if st != 0 && strict {
            return (o, Some(st));
        }
        val = v;
        if !val.starts_with(&format!("{root}/")) {
            continue;
        }
        if is_file_or_link(&val) {
            let id = ident(&val);
            o.extend(format!("i\t{}\t{val}\0", id.strip_prefix("id ").unwrap_or(&id)).into_bytes());
        }
    }
    (o, None)
}

/// Anything new or changed since `before` is renamed out of git's way.
fn sandbox_git_defuse(root: &str, before: &str) {
    let mut seen = std::collections::HashSet::new();
    if common::is_file(before) {
        if let Some(b) = read_input_bytes(before) {
            for r in records(&b) {
                seen.insert(r);
            }
        }
    }
    let (now, _) = sandbox_git_state(root, false);
    for rec in records(&now) {
        if seen.contains(&rec) {
            continue;
        }
        let p = match rec.splitn(3, '\t').nth(2) {
            Some(p) => p.to_string(),
            None => rec.clone(),
        };
        if !is_file_or_link(&p) {
            continue;
        }
        // a worktree made meanwhile, on the host: its .git file can't be the agent's
        if last_name(&p) == ".git" && worktree_main(&above(&p)).is_some() {
            continue;
        }
        if !sandbox_aside(&p) {
            continue;
        }
        err(&format!(
            "note: the sandboxed agent left {}, which your git would follow; renamed to {}.from-sandbox. Read it, and any git directory it points at, before renaming it back.\n",
            p.strip_prefix(&format!("{root}/")).unwrap_or(&p),
            last_name(&p)
        ));
    }
    cleared(before);
}

/// Each agent config in the tree, a NUL after each path, and a status: 1
/// when part of the tree could not be read, so the list may lack one. The
/// project's .git and any node_modules are not walked, and neither is a
/// folder that is itself an agent's config.
fn sandbox_agent_config(tree: &str) -> (i32, Vec<u8>) {
    use std::os::unix::ffi::OsStrExt;
    let gitp = format!("{tree}/.git");
    let (mut st, mut o) = (0, Vec::new());
    let mut entries = walk(tree).into_iter();
    while let Some(e) = entries.next() {
        let Ok(e) = e else {
            st = 1;
            continue;
        };
        let ours = PROJECT_AGENT_CONFIG.iter().any(|n| e.file_name() == *n);
        let skipped = e.path() == std::path::Path::new(&gitp) || e.file_name() == "node_modules";
        if ours && !skipped {
            o.extend_from_slice(e.path().as_os_str().as_bytes());
            o.push(0);
        }
        if (ours || skipped) && e.file_type().is_dir() {
            entries.skip_current_dir();
        }
    }
    (st, o)
}

/// Renamed to <path>.from-sandbox, out of the way of whatever would load
/// it; an older one there is kept as .from-sandbox.~N~. mv, the command:
/// the numbered backup is its own, and -T never moves into a folder.
fn sandbox_aside(p: &str) -> bool {
    let to = format!("{p}.from-sandbox");
    if run::status_quiet(&mut cmd("mv", &["-T", "--backup=numbered", "--", p, &to])) == 0 {
        return true;
    }
    // a folder the agent took its own rights off: given back, then once more
    let open_up = |x: &str| {
        if let Ok(m) = std::fs::metadata(x) {
            let _ = std::fs::set_permissions(x, std::fs::Permissions::from_mode(m.permissions().mode() & 0o7777 | 0o700));
        }
    };
    open_up(&above(p));
    if !(common::is_link(p) || !common::is_dir(p)) {
        open_up(p);
    }
    if run::status(&mut cmd("mv", &["-T", "--backup=numbered", "--", p, &to])) == 0 {
        return true;
    }
    err(&format!(
        "WARNING: could not move {p} out of the way; an agent or git could load it. Read it, then delete or rename it.\n"
    ));
    false
}

/// Each one not there at the start goes aside.
fn sandbox_defuse(root: &str, existed: &str) {
    let mut had = std::collections::HashSet::new();
    if common::is_file(existed) {
        if let Some(b) = read_input_bytes(existed) {
            for r in records(&b) {
                had.insert(r);
            }
        }
    }
    let (_, now) = sandbox_agent_config(root);
    for p in records(&now) {
        if had.contains(&p) {
            continue;
        }
        if !sandbox_aside(&p) {
            continue;
        }
        err(&format!(
            "note: the sandboxed agent created {}; renamed to {}.from-sandbox so no agent loads it. Read it, then rename it back if you want it.\n",
            p.strip_prefix(&format!("{root}/")).unwrap_or(&p),
            last_name(&p)
        ));
    }
    cleared(existed);
}

// ---------------------------------------------------------------------------
// The session.
// ---------------------------------------------------------------------------

/// What the session's end needs, set once the gate is started.
struct Session {
    gate_pid: Option<libc::pid_t>,
    sock: String,
    root: String,
    tree: String,
    gitstate: String,
    existed: String,
    pushed: String,
    mirror: String,
    name: String,
    home: String,
    before: String,
    ocj: String,
}

/// When a sandboxed session ends, however it ends: every step runs
/// whatever the one before it did; git's own files are defused first,
/// since sandbox_tracking runs git on the host.
fn run_cleanup() {
    let s = match CLEANUP.lock() {
        Ok(mut g) => g.take(),
        Err(_) => None,
    };
    let Some(s) = s else { return };
    // a signal that comes in from here on is sat out: the end runs once, whole
    CAUGHT.store(false, Ordering::SeqCst);
    let c = cfg();
    if let Some(pid) = s.gate_pid {
        unsafe { libc::kill(pid, libc::SIGTERM) };
    }
    cleared(&s.sock);
    cleared(&s.ocj);
    sandbox_git_defuse(&s.root, &s.gitstate);
    sandbox_defuse(&s.tree, &s.existed);
    sandbox_tracking(&s.root, &s.pushed, &s.mirror);
    sandbox_creds_out(&c, &s.name, &s.home, &s.before);
}

fn sandbox_run(c: &Cfg, name: &str, agent_args: Vec<OsString>) -> ! {
    let (st, mut root) = project_root(&pwd());
    common::exit_unless_ok(st);
    if root == c.home || root == "/" {
        die(&format!("the sandbox shows the agent one project; start it inside one, not in {root}"));
    }
    path_ok(&root);
    common::need("podman");
    common::need("git");
    let (mut wt, mut wtgit) = (String::new(), String::new());
    if let Some((m, g)) = worktree_main(&root) {
        wt = root.clone();
        root = m;
        wtgit = g;
    }
    // before anything here runs git in the project
    sandbox_git_check(&root);
    if !common::executable(&c.gate_tool) {
        die(&format!("the push gate is not staged in this image ({})", c.gate_tool));
    }
    let Some(acmd) = agent_command(name) else { die(&format!("{name} is not installed (pulsar agent add {name})")) };
    // the program's own name, and the file it really is
    let bin = agent_row(name).map_or_else(|| name.to_string(), |r| r.bin);
    let mut real = common::or_die(std::fs::canonicalize(&acmd), &acmd).to_string_lossy().into_owned();
    sandbox_build(c);
    let img = sandbox_image(c);

    let id = gate_id(&root);
    // the mirror is the repository's; the socket and the state files are
    // this session's, or two sandboxed sessions in one repository take
    // each other's
    let sid = format!("{id}.{}", std::process::id());
    let mirror = format!("{}/{id}.git", c.gate_dir);
    if run::status(&mut cmd(&c.gate_tool, &["setup", &mirror, &root, &c.gate_tool])) != 0 {
        die("could not set up the push gate");
    }
    let policy = setting_resolve("push", &root).0;
    // host-git: the gate's own mirror, which no agent writes
    common::exit_unless_ok(run::status(&mut cmd("git", &["-C", &mirror, "config", "pulsar.push", &policy])));

    let home = format!("{}/{name}", c.sandbox_homes);
    sandbox_sync_in(c, name, &home);
    let mut before = String::new();
    if let Some(cred) = agent_cred_path(name) {
        let hc = format!("{}/{cred}", c.home);
        if common::is_file(&hc) {
            before = sha256_hex(&common::or_die(std::fs::read(&hc), &hc));
        }
    }

    // A worktree session sees its own worktree, not the whole checkout.
    let tree = if wt.is_empty() { root.clone() } else { wt.clone() };
    let user = run::text(&mut cmd("id", &["-un"]), None, false).1;
    let rt = runtime();
    let mut args: Vec<String> = vec![
        "run".into(),
        "--rm".into(),
        "-i".into(),
        "--userns=keep-id".into(),
        "--security-opt".into(),
        "label=disable".into(),
        "-v".into(),
        format!("{home}:{}", c.home),
        "-v".into(),
        format!("{tree}:{tree}"),
        "-w".into(),
        pwd(),
        "-e".into(),
        format!("HOME={}", c.home),
        "-e".into(),
        format!("USER={user}"),
        "-e".into(),
        "PULSAR_SANDBOX=1".into(),
        // Fedora adds ~/.local/bin only for login shells; an agent's hooks
        // do not run in one, and it is where an allowed tool usually lives.
        "-e".into(),
        format!("PATH={h}/.local/bin:{h}/bin:/usr/local/bin:/usr/bin:/usr/local/sbin:/usr/sbin", h = c.home),
        "-e".into(),
        // no TERM in the environment: dumb
        format!("TERM={}", if std::env::var_os("TERM").is_none() { "dumb".into() } else { common::env_or("TERM", "xterm-256color") }),
        "-e".into(),
        format!("LANG={}", common::env_or("LANG", "C.UTF-8")),
    ];
    if unsafe { libc::isatty(0) } == 1 {
        args.push("-t".into());
    }
    for p in sandbox_git_mounts(c, &root, &wtgit) {
        if !p.is_empty() {
            args.push("-v".into());
            args.push(p);
        }
    }
    let gitstate = format!("{rt}/pulsar/gitstate-{sid}");
    common::or_die(std::fs::create_dir_all(above(&gitstate)), &above(&gitstate));
    let Some(mut gf) = create(&gitstate, None) else { exit(1) };
    let (state, stop) = sandbox_git_state(&root, true);
    let _ = gf.write_all(&state);
    drop(gf);
    if let Some(st) = stop {
        exit(st);
    }
    for p in sandbox_ro_mounts(c, name) {
        args.push("-v".into());
        args.push(p);
    }
    // opencode's config folder comes in read-only, as it is; its
    // opencode.json without the pulsar MCP server goes over that one file
    // (written outside the sandbox's home)
    let occ = format!("{}/opencode/opencode.json", c.config);
    let ocj = format!("{rt}/pulsar/opencode-{sid}.json");
    if name == "opencode"
        && common::is_file(&occ)
        && crate::jv::file_values(&occ).is_some_and(|vals| {
            // .mcp.pulsar set in the last value, and each one before it an object
            let mut last = false;
            for v in &vals {
                match crate::jv::path(v, &["mcp", "pulsar"]) {
                    Some(x) => last = crate::jv::truthy(x),
                    None => return false,
                }
            }
            last
        })
    {
        common::or_die(std::fs::create_dir_all(above(&ocj)), &above(&ocj));
        // private to the user; one that can't be written is left out
        let f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&ocj);
        if let Ok(mut f) = f {
            if crate::jv::edited(&occ, |v| crate::jv::del_path(v, &["mcp", "pulsar"])).is_some_and(|t| std::io::Write::write_all(&mut f, t.as_bytes()).is_ok()) {
                args.push("-v".into());
                args.push(format!("{ocj}:{occ}:ro"));
            }
        }
    }
    // The project's agent config, read-only in here; a link refused, since
    // a mount shows what it points at
    let existed = format!("{rt}/pulsar/agentconfig-{sid}");
    common::or_die(std::fs::create_dir_all(above(&existed)), &above(&existed));
    let Some(mut ef) = create(&existed, None) else { exit(1) };
    let (st, there) = sandbox_agent_config(&tree);
    let _ = ef.write_all(&there);
    drop(ef);
    common::exit_unless_ok(st);
    let mut link = String::new();
    for p in records(&there) {
        if common::is_link(&p) {
            link = p;
            break;
        }
        args.push("-v".into());
        args.push(format!("{p}:{p}:ro"));
    }
    if !link.is_empty() {
        cleared(&existed);
        let to = std::fs::read_link(&link).map(|t| t.to_string_lossy().into_owned()).unwrap_or_default();
        die(&format!(
            "{} is a link to {to}; the sandbox would show the agent what it points at. Make it a real file or folder, or remove it",
            link.strip_prefix(&format!("{tree}/")).unwrap_or(&link)
        ));
    }
    for p in [format!("{}/.gitconfig", c.home), format!("{}/git", c.config)] {
        if common::exists(&p) {
            args.push("-v".into());
            args.push(format!("{p}:{p}:ro"));
        }
    }
    // The agent itself: Pulsar's prefix, or the native install's real files.
    if is_our_shim(&format!("{}/{}", c.agent_shims, bin)) {
        args.extend(["-v".into(), format!("{p}:{p}:ro", p = c.agent_prefix), "-e".into(), format!("NPM_CONFIG_PREFIX={}", c.agent_prefix)]);
        real = format!("{}/bin/{}", c.agent_prefix, bin);
    } else {
        args.extend(["-v".into(), format!("{}:{}:ro", above(&real), above(&real))]);
    }
    for al in sandbox_allows(c, &root) {
        let al = al.as_str();
        if al.is_empty() {
            continue;
        }
        match al.strip_suffix(":rw") {
            Some(p) => {
                if common::exists(p) {
                    args.extend(["-v".into(), format!("{p}:{p}")]);
                }
            }
            None => {
                if common::exists(al) {
                    args.extend(["-v".into(), format!("{al}:{al}:ro")]);
                }
            }
        }
    }
    sandbox_hook_hints(c, name, &root);
    // The local model (pulsar agent model), if there is one, only while it
    // runs: pasta forwards exactly that port, and the key comes along.
    if common::is_file(&format!("{}/pulsar-model.container", c.model_unit_dir))
        && run::status_quiet(&mut cmd("systemctl", &["--user", "is-active", "--quiet", "pulsar-model.service"])) == 0
    {
        args.extend(["--network".into(), format!("pasta:-T,{}", c.model_port)]);
        if common::nonempty(&c.model_key) {
            args.extend(["-v".into(), format!("{k}:{k}:ro", k = c.model_key)]);
        }
    }
    // the session's scratch folder, the one place outside the project it may write
    let scratch = common::env_str("PULSAR_SCRATCH");
    if !scratch.is_empty() && common::is_dir(&scratch) {
        args.extend(["-v".into(), format!("{scratch}:{scratch}"), "-e".into(), format!("PULSAR_SCRATCH={scratch}")]);
    }
    if common::readable(&c.agents_md) {
        args.extend(["-v".into(), format!("{}:/usr/share/pulsar/AGENTS.md:ro", c.agents_md)]);
    }
    if common::is_dir(&c.skills_dir) {
        args.extend(["-v".into(), format!("{}:/usr/share/pulsar/skills:ro", c.skills_dir)]);
    }
    // The agent's own API key, if the user exported one; nothing else of the env.
    for p in ["ANTHROPIC_API_KEY", "OPENAI_API_KEY", "CODEX_API_KEY", "GEMINI_API_KEY", "GOOGLE_API_KEY", "OPENROUTER_API_KEY"] {
        if !common::env_str(p).is_empty() {
            args.extend(["-e".into(), p.into()]);
        }
    }
    // The agent's files are read-only in here, so its updater could only fail.
    args.extend(["-e".into(), "DISABLE_AUTOUPDATER=1".into(), "-e".into(), "AGY_CLI_DISABLE_AUTO_UPDATE=true".into()]);
    // agy's status reports, for a session's pane (alerts/follow.rs)
    if !common::env_str("PULSAR_SESSION_RECORD").is_empty() {
        args.extend(["-e".into(), "AGY_CLI_OSC7501=on".into()]);
    }

    // Every pinned remote's URL, rewritten to the gate, in the env rather
    // than in the project's config, which the user's own git keeps using.
    let sock = format!("{rt}/pulsar/gate-{sid}.sock");
    common::or_die(std::fs::create_dir_all(above(&sock)), &above(&sock));
    args.extend([
        "-v".into(),
        format!("{}:/usr/libexec/pulsar/pulsar-agent-gate:ro", c.gate_tool),
        "-v".into(),
        format!("{sock}:/run/pulsar-gate.sock"),
    ]);
    // `gh pr create`, through the gate; the only gh there is in here
    let ghw = format!("{rt}/pulsar/gh");
    let Some(mut gh) = create(&ghw, None) else { exit(1) };
    let _ = gh.write_all(
        b"#!/bin/sh\n# the sandbox's gh: pr create, through the gate (pulsar-agent-gate)\nexec /usr/libexec/pulsar/pulsar-agent-gate gh /run/pulsar-gate.sock \"$@\"\n",
    );
    drop(gh);
    common::or_die(std::fs::set_permissions(&ghw, std::fs::Permissions::from_mode(0o755)), &ghw);
    args.extend(["-v".into(), format!("{ghw}:/usr/local/bin/gh:ro")]);
    // .git/config is read-only in here, so `push -u` cannot record
    // tracking; autoSetupRemote makes a plain `git push` of a new branch
    // work without it.
    args.extend([
        "-e".into(),
        "GIT_CONFIG_KEY_0=protocol.ext.allow".into(),
        "-e".into(),
        "GIT_CONFIG_VALUE_0=always".into(),
        "-e".into(),
        "GIT_CONFIG_KEY_1=push.autoSetupRemote".into(),
        "-e".into(),
        "GIT_CONFIG_VALUE_1=true".into(),
    ]);
    let mut n = 2;
    // host-git: the gate's own mirror, which no agent writes
    let (_, remotes) = run::capture(&mut cmd("git", &["-C", &mirror, "config", "--get-regexp", "^remote\\..*\\.url$"]), None, false);
    for l in lines(&String::from_utf8_lossy(&remotes)) {
        let f = fields(&remote_line().replace(l, "${1} "), WS, 2);
        let (rname, url) = (&f[0], &f[1]);
        if url.is_empty() {
            continue;
        }
        args.extend([
            "-e".into(),
            format!("GIT_CONFIG_KEY_{n}=url.ext::/usr/libexec/pulsar/pulsar-agent-gate connect /run/pulsar-gate.sock %s {rname}.insteadOf"),
            "-e".into(),
            format!("GIT_CONFIG_VALUE_{n}={url}"),
        ]);
        n += 1;
        // host-git: reads config, runs nothing
        let (st, pin) = run::text(&mut cmd("git", &["-C", &root, "config", &format!("remote.{rname}.url")]), None, true);
        let pin = if st == 0 { pin } else { String::new() };
        if &pin != url {
            err(&format!(
                "note: {rname} is pinned to {url}, but the project now says {pin} (pulsar agent sandbox repin, if that is right)\n"
            ));
        }
    }
    args.extend(["-e".into(), format!("GIT_CONFIG_COUNT={n}")]);

    let pushed = format!("{rt}/pulsar/gate-{sid}.pushed");
    common::or_die(common::gone(&pushed), &pushed);
    // the gate, in the background: its stdin /dev/null, INT and QUIT ignored
    // (a Ctrl-C is the agent's), its stderr added to the log
    let log = format!("{rt}/pulsar/gate-{id}.log");
    let gate_pid = match std::fs::OpenOptions::new().append(true).create(true).open(&log) {
        Ok(lf) => {
            let mut g = cmd(&c.gate_tool, &["serve", &sock, &mirror]);
            g.env("PULSAR_GATE_PUSHED", &pushed).stdin(Stdio::null()).stderr(lf);
            unsafe {
                g.pre_exec(|| {
                    libc::signal(libc::SIGINT, libc::SIG_IGN);
                    libc::signal(libc::SIGQUIT, libc::SIG_IGN);
                    Ok(())
                });
            }
            common::flush();
            match g.spawn() {
                Ok(ch) => Some(ch.id() as libc::pid_t),
                Err(e) => {
                    run::not_started(g.get_program(), &e, false);
                    None
                }
            }
        }
        Err(e) => {
            err(&format!("pulsar: {log}: {}\n", e));
            None
        }
    };
    if let Ok(mut g) = CLEANUP.lock() {
        *g = Some(Session {
            gate_pid,
            sock: sock.clone(),
            root: root.clone(),
            tree: tree.clone(),
            gitstate,
            existed,
            pushed,
            mirror,
            name: name.into(),
            home,
            before,
            ocj,
        });
    }
    catch_signals();
    let mut waited = 0;
    while !is_socket(&sock) && waited < 50 {
        std::thread::sleep(std::time::Duration::from_millis(100));
        // a Ctrl-C while the gate starts ends the run, as any other signal does
        if SIG.load(Ordering::SeqCst) == libc::SIGINT {
            die_by(libc::SIGINT);
        }
        check_sig();
        waited += 1;
    }
    if !is_socket(&sock) {
        sdie(&format!("the push gate did not start (see {log})"));
    }

    err(&format!("sandboxed: {tree} and the paths you allowed are visible; push: {policy}, through the gate\n"));
    let mut tail: Vec<OsString> = Vec::new();
    if name == "aider" && common::readable(&c.agents_md) {
        tail.push("--read".into());
        tail.push("/usr/share/pulsar/AGENTS.md".into());
    }
    tail.extend(agent_args);
    let mut pc = Command::new("podman");
    pc.args(&args).arg(&img).arg(&real).args(&tail);
    let st = wait_fg(&mut pc);
    finish(st)
}

fn read_input_bytes(p: &str) -> Option<Vec<u8>> {
    match std::fs::read(p) {
        Ok(b) => Some(b),
        Err(e) => {
            err(&format!("pulsar: {p}: {}\n", e));
            None
        }
    }
}

fn is_socket(p: &str) -> bool {
    use std::os::unix::fs::FileTypeExt;
    std::fs::metadata(p).map_or(false, |m| m.file_type().is_socket())
}

/// on|off: whether an agent starts sandboxed in project root, given
/// --sandbox (on), --no-sandbox (off) or neither. A repo that says sandbox
/// beats --no-sandbox.
pub fn agent_mode(mode: &str, root: &str) -> String {
    let eff = setting_resolve("sandbox", root);
    if mode == "off" && eff.1 == "this project: .pulsar/agent.toml" {
        die("this project's .pulsar/agent.toml says to sandbox agents; remove that line to run one unsandboxed here");
    }
    if mode.is_empty() { eff.0 } else { mode.into() }
}

/// The one place that decides how an agent starts: the shim calls this.
/// Only what follows -- reaches the agent. A bare word after the name is
/// the session's folder (`--tmux work ~/code/x`), never a first prompt.
pub fn agent_run(args: &[OsString]) -> ! {
    let c = cfg();
    let s: Vec<String> = args.iter().map(|a| a.to_string_lossy().into_owned()).collect();
    let (mut name, mut mode, mut dir, mut bare) = (String::new(), String::new(), String::new(), String::new());
    let (mut fresh, mut tmux, mut worktree) = (false, false, false);
    let (mut title, mut prompt, mut tname) = (String::new(), String::new(), String::new());
    let mut i = 0;
    let mut agent_args: Vec<OsString> = Vec::new();
    while i < s.len() {
        let a = s[i].as_str();
        let has_next = i + 1 < s.len();
        match a {
            "--sandbox" => mode = "on".into(),
            "--no-sandbox" => mode = "off".into(),
            "--tmux" => {
                if !has_next {
                    die("--tmux wants a session name");
                }
                tmux = true;
                tname = s[i + 1].clone();
                i += 1;
            }
            _ if a.starts_with("--tmux=") => {
                tmux = true;
                tname = a["--tmux=".len()..].into();
            }
            "--new" => fresh = true,
            "--worktree" => worktree = true,
            "--dir" => {
                if !has_next {
                    die("--dir wants a folder");
                }
                dir = s[i + 1].clone();
                i += 1;
            }
            _ if a.starts_with("--dir=") => dir = a["--dir=".len()..].into(),
            "--title" => {
                if !has_next {
                    die("--title wants a title");
                }
                title = s[i + 1].clone();
                i += 1;
            }
            "--prompt" => {
                if !has_next {
                    die("--prompt wants what to ask the agent");
                }
                prompt = s[i + 1].clone();
                i += 1;
            }
            "--" => {
                agent_args = args[i + 1..].to_vec();
                break;
            }
            _ if a.starts_with('-') => die(&format!("unknown option: {a} ({AGENT_RUN_USAGE})")),
            _ => {
                if name.is_empty() {
                    name = a.into();
                } else if bare.is_empty() {
                    bare = a.into();
                } else {
                    die(&format!("one folder only, got {bare} and {a}; arguments for the agent go after --"));
                }
            }
        }
        i += 1;
    }
    if name.is_empty() {
        die(AGENT_RUN_USAGE);
    }
    let Some(row) = agent_row(&name) else { die(&format!("unknown agent: {name} (known: {})", agent_names())) };
    if !bare.is_empty() {
        if !tmux {
            die(&format!("a folder goes with --tmux <session>, got {bare}; arguments for the agent go after --"));
        }
        if !dir.is_empty() {
            die(&format!("two folders, --dir {dir} and {bare}"));
        }
        if !common::is_dir(&bare) {
            die(&format!("not a folder: {bare}; arguments for the agent go after --"));
        }
    }
    if !tmux && !(title.is_empty() && prompt.is_empty()) {
        die("--title and --prompt go with --tmux <session>");
    }
    if tmux {
        // AGENT_RUN_TITLE and AGENT_RUN_PROMPT, when the environment has
        // them, take this run's values: what this starts inherits them
        for (k, v) in [("AGENT_RUN_TITLE", &title), ("AGENT_RUN_PROMPT", &prompt)] {
            if std::env::var_os(k).is_some() {
                std::env::set_var(k, v);
            }
        }
        let dir = if bare.is_empty() { dir } else { bare };
        crate::tmux::agent_tmux(&tname, &name, &mode, fresh, &dir, worktree, &agent_args, &title, &prompt);
    }
    if fresh || !dir.is_empty() || worktree {
        die("--new, --dir and --worktree go with --tmux <session>");
    }
    let mode = agent_mode(&mode, &settings_root());
    if mode == "on" {
        sandbox_run(&c, &name, agent_args);
    }
    let Some(acmd) = agent_command(&name) else { die(&format!("{name} is not installed (pulsar agent add {name})")) };
    // aider reads nothing unless told, so it is told about the guide here
    let mut tail: Vec<OsString> = Vec::new();
    if name == "aider" && common::readable(&c.agents_md) {
        tail.push("--read".into());
        tail.push(c.agents_md.clone().into());
    }
    tail.extend(agent_args);
    if is_our_shim(&acmd) {
        // toolbox forwards only a fixed set of variables: a session's own
        // go along by hand. Not PULSAR_TTY: the box has /dev/pts of its own.
        let mut a: Vec<OsString> =
            vec!["run".into(), "-c".into(), c.agent_box.clone().into(), "env".into(), format!("NPM_CONFIG_PREFIX={}", c.agent_prefix).into()];
        for v in ["PULSAR_SESSION_RECORD", "PULSAR_SCRATCH"] {
            if let Some(x) = std::env::var_os(v) {
                if !x.is_empty() {
                    let mut kv = OsString::from(format!("{v}="));
                    kv.push(x);
                    a.push(kv);
                }
            }
        }
        a.push(format!("{}/bin/{}", c.agent_prefix, row.bin).into());
        a.extend(tail);
        common::exec(std::ffi::OsStr::new("toolbox"), &a)
    }
    common::exec(std::ffi::OsStr::new(&acmd), &tail)
}

