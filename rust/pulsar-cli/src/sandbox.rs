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
//! Every external command runs by the same name and with the same
//! arguments as the bash ran it (git, podman, awk with the same programs,
//! sed, sha256sum, cut, find, sort, realpath, mkdir, mktemp, mv, cp, rm,
//! chmod, jq, grep, cmp, head, readlink, timeout, sleep, systemctl, id,
//! python3 with safe_fs.py), so stand-ins on PATH see the same calls, and
//! set -e's exits are kept where the bash had them: a failure in a
//! function bash ran directly ends the run with its status; one in a
//! command substitution doesn't; one in a process substitution ends that
//! list early. A run --tmux is handed to the bash (agent_tmux is
//! sessions.sh's), as are `agent sandbox --help` (agent_help) and the
//! rest of `pulsar agent`.
//!
//! (Port of cli/lib/sandbox.sh, with what it uses from agents.sh: the
//! agents' table, agent_row, agent_names, agent_rows, is_our_shim,
//! native_launcher and agent_command; and from git.sh: worktree_dirs and
//! worktree_main.)

use crate::common::{self, die, exit, out};
use crate::run::{self, Input, Output, Stage};
use std::ffi::OsString;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicI32, Ordering};

// ---------------------------------------------------------------------------
// The agents' table (agents.sh).
// ---------------------------------------------------------------------------

/// name <TAB> command <TAB> installer <TAB> package <TAB> prompt <TAB> description.
const AGENTS_TABLE: &str = "claude\tclaude\tnpm\t@anthropic-ai/claude-code\targ\tClaude Code (Anthropic)
codex\tcodex\tnpm\t@openai/codex\targ\tCodex CLI (OpenAI)
agy\tagy\tdownload\tantigravity.google\ti\tAntigravity CLI (Google)
opencode\topencode\tnpm\t@opencode/cli\tprompt\topencode (open source, any provider)";

/// Rows no longer suggested, kept so an install made from them still runs.
const AGENTS_RETIRED: &str = "gemini\tgemini\tnpm\t@google/gemini-cli\ti\tGemini CLI (Google)
aider\taider\tuv\taider-chat\tread\taider (open source, any provider)";

const SHIM_MARK: &str = "# pulsar-agent-shim";

const AGENT_RUN_USAGE: &str = "usage: pulsar agent run <name> [--sandbox|--no-sandbox] [--tmux <session> [--new] [--dir <path> | <path>] [--worktree] [--title <text>] [--prompt <text>]] [-- args]";

/// Agent config in the project that an agent loads by itself.
const PROJECT_AGENT_CONFIG: &[&str] =
    &[".claude", ".mcp.json", ".codex", ".gemini", ".agents", ".opencode", "opencode.json", "opencode.jsonc", ".aider.conf.yml"];

/// The places and overrides, as the bash parts set them at the top.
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
    lib: String,
}

fn cfg() -> Cfg {
    let home = common::home();
    let config = {
        let x = common::env_str("XDG_CONFIG_HOME");
        if x.is_empty() { format!("{home}/.config") } else { x }
    };
    let data = {
        let x = common::env_str("XDG_DATA_HOME");
        if x.is_empty() { format!("{home}/.local/share") } else { x }
    };
    Cfg {
        agent_conf: common::env_or("PULSAR_AGENT_CONF", &format!("{config}/pulsar/agent.conf")),
        agent_projects: common::env_or("PULSAR_AGENT_PROJECTS", &format!("{config}/pulsar/agent-projects")),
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
        lib: pulsar_lib(),
        home,
        config,
    }
}

/// The bash CLI's parts, where it finds them: beside its own file, else
/// the image's folder. safe_fs.py is the one this module runs.
fn pulsar_lib() -> String {
    let sh = crate::front::bash_cli();
    if let Ok(real) = std::fs::canonicalize(&sh) {
        let lib = format!("{}/lib", common::dirname(&real.to_string_lossy()));
        if common::is_dir(&lib) {
            return lib;
        }
    }
    "/usr/lib/pulsar/cli".into()
}

fn runtime() -> String {
    common::env_or("XDG_RUNTIME_DIR", "/tmp")
}

// ---------------------------------------------------------------------------
// The shell's own ways, where the port has to do as it did.
// ---------------------------------------------------------------------------

fn cmd(prog: &str, args: &[&str]) -> Command {
    let mut c = Command::new(prog);
    c.args(args);
    c
}

/// `$(cmd)`, its stderr where the bash's went
fn sub(c: &mut Command) -> (i32, String) {
    run::subst(c, None, false)
}

/// `$(cmd 2>/dev/null)`
fn subq(c: &mut Command) -> (i32, String) {
    run::subst(c, None, true)
}

/// A line to stderr. Never a panic: a closed stderr is the shell's write
/// error, which it lets go.
fn err(s: &str) {
    common::flush();
    let _ = std::io::stderr().write_all(s.as_bytes());
    check_sig();
}

/// The lines `while read ...; do ...; done` reads: each ended by a
/// newline (a last one with none is read, but read fails and the loop
/// ends without it).
fn lines(text: &str) -> Vec<&str> {
    let mut v: Vec<&str> = text.split('\n').collect();
    v.pop();
    v
}

/// Records ended by NUL, as `read -d ''` reads them.
fn records(b: &[u8]) -> Vec<String> {
    let mut v: Vec<String> = b.split(|&c| c == 0).map(|r| String::from_utf8_lossy(r).into_owned()).collect();
    v.pop();
    v
}

/// `read -r a b ...` with IFS made of the whitespace characters `ifs`:
/// leading and trailing ones dropped, a run of them one separator, the
/// last name taking the rest.
fn split_read(line: &str, ifs: &[char], n: usize) -> Vec<String> {
    let mut v = Vec::with_capacity(n);
    let mut s = line.trim_start_matches(|c| ifs.contains(&c));
    for i in 0..n {
        if i + 1 == n {
            v.push(s.trim_end_matches(|c| ifs.contains(&c)).to_string());
            break;
        }
        match s.find(|c| ifs.contains(&c)) {
            Some(j) => {
                v.push(s[..j].to_string());
                s = s[j..].trim_start_matches(|c| ifs.contains(&c));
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

/// bash's $PWD: the environment's when it names this folder, else the
/// folder's path.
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

/// The builtins and reserved words `command -v` names as themselves.
const BUILTINS: &[&str] = &[
    ".", ":", "[", "alias", "bg", "bind", "break", "builtin", "caller", "cd", "command", "compgen", "complete",
    "compopt", "continue", "declare", "dirs", "disown", "echo", "enable", "eval", "exec", "exit", "export", "false",
    "fc", "fg", "getopts", "hash", "help", "history", "jobs", "kill", "let", "local", "logout", "mapfile", "popd",
    "printf", "pushd", "pwd", "read", "readarray", "readonly", "return", "set", "shift", "shopt", "source",
    "suspend", "test", "times", "trap", "true", "type", "typeset", "ulimit", "umask", "unalias", "unset", "wait",
    "if", "then", "else", "elif", "fi", "case", "esac", "for", "select", "while", "until", "do", "done", "in",
    "function", "time", "{", "}", "!", "[[", "]]", "coproc",
];

/// `command -v name`: a builtin or reserved word as its name; a name with
/// a slash when it is an executable file; else the first executable of
/// that name on PATH, or failing that the first file of that name.
fn command_v(name: &str) -> Option<String> {
    use std::os::unix::fs::PermissionsExt;
    if name.is_empty() {
        return None;
    }
    if BUILTINS.contains(&name) {
        return Some(name.into());
    }
    if name.contains('/') {
        return (common::is_file(name) && common::executable(name)).then(|| name.into());
    }
    let mut first: Option<String> = None;
    for d in common::env_str("PATH").split(':') {
        let p = if d.is_empty() || d == "." { format!("{}/{name}", pwd()) } else { format!("{d}/{name}") };
        let Ok(m) = std::fs::metadata(&p) else { continue };
        if m.is_dir() {
            continue;
        }
        if common::executable(&p) && m.permissions().mode() & 0o111 != 0 {
            return Some(p);
        }
        first.get_or_insert(p);
    }
    first
}

/// `: > path` where a failure doesn't end the run: bash's complaint, and
/// false.
fn touch_empty(path: &str) -> bool {
    match std::fs::OpenOptions::new().write(true).create(true).truncate(true).open(path) {
        Ok(_) => true,
        Err(e) => {
            err(&format!("pulsar: {path}: {}\n", common::strerror(&e)));
            false
        }
    }
}

/// A file opened for `> path`, or bash's complaint.
fn create(path: &str, mode: Option<u32>) -> Option<std::fs::File> {
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    if let Some(m) = mode {
        o.mode(m);
    }
    match o.open(path) {
        Ok(f) => Some(f),
        Err(e) => {
            err(&format!("pulsar: {path}: {}\n", common::strerror(&e)));
            None
        }
    }
}

/// A glob's matches in a folder, `dir/*<suffix>` (no dot files), sorted as
/// bash sorts them; none, the pattern itself, as bash leaves it.
fn glob_suffix(dir: &str, suffix: &str) -> Vec<String> {
    let mut v: Vec<String> = match std::fs::read_dir(dir) {
        Ok(rd) => rd
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| !n.starts_with('.') && n.ends_with(suffix))
            .map(|n| format!("{dir}/{n}"))
            .collect(),
        Err(_) => Vec::new(),
    };
    v.sort_by(|a, b| crate::disk::collate(a, b));
    if v.is_empty() {
        v.push(format!("{dir}/*{suffix}"));
    }
    v
}

/// `$(dirname p)` and `$(basename p)`, run as the bash ran them
fn dn(p: &str) -> String {
    sub(&mut cmd("dirname", &[p])).1
}

fn bn(p: &str) -> String {
    sub(&mut cmd("basename", &[p])).1
}

fn realpath_m(p: &str) -> (i32, String) {
    sub(&mut cmd("realpath", &["-m", p]))
}

/// `head -n 1 file` as a command substitution has it.
fn head1(p: &str) -> String {
    sub(&mut cmd("head", &["-n", "1", p])).1
}

/// `mkdir -p dir`, its status
fn mkdir_p(d: &str) -> i32 {
    run::status(&mut cmd("mkdir", &["-p", d]))
}

/// `mktemp [template]`: the name and its status
fn mktemp(template: Option<&str>) -> (i32, String) {
    match template {
        Some(t) => sub(&mut cmd("mktemp", &[t])),
        None => sub(&mut cmd("mktemp", &[])),
    }
}

fn rm_f(paths: &[&str]) -> i32 {
    let mut a = vec!["-f"];
    a.extend_from_slice(paths);
    run::status(&mut cmd("rm", &a))
}

fn is_file_or_link(p: &str) -> bool {
    common::exists(p) || common::is_link(p)
}

// ---------------------------------------------------------------------------
// Signals, once the EXIT trap is set: bash runs the trap and dies by the
// signal for HUP, TERM and the others; for INT it waits for the
// foreground command and does so only if that died of INT too.
// ---------------------------------------------------------------------------

static SIG: AtomicI32 = AtomicI32::new(0);
static TRAPPED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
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

fn trap_signals() {
    for &s in TRAP_SIGNALS {
        unsafe {
            let mut sa: libc::sigaction = std::mem::zeroed();
            sa.sa_sigaction = on_signal as extern "C" fn(libc::c_int) as usize;
            sa.sa_flags = 0;
            libc::sigemptyset(&mut sa.sa_mask);
            libc::sigaction(s, &sa, std::ptr::null_mut());
        }
    }
    TRAPPED.store(true, Ordering::SeqCst);
}

/// The trap, then death by the signal, as bash dies of it.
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
    if !TRAPPED.load(Ordering::SeqCst) {
        return;
    }
    let s = SIG.load(Ordering::SeqCst);
    if s != 0 && s != libc::SIGINT {
        die_by(s);
    }
}

/// A foreground command after the trap: its status, the signals dealt
/// with as bash deals with them.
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

/// exit, with the trap run first once it is set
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
// agents.sh: which agents there are and where they are installed.
// ---------------------------------------------------------------------------

/// One row of the table, as agent_row loads it; None for an unknown name.
struct Row {
    bin: String,
}

fn agent_row(n: &str) -> Option<Row> {
    let table = format!("{AGENTS_TABLE}\n{AGENTS_RETIRED}\n");
    let (_, line) = run::pipeline(
        vec![Stage::new("awk", &["-F\\t", "-v", &format!("n={n}"), "$1 == n"])],
        Input::Bytes(table.into_bytes()),
        Output::Capture,
    );
    let line = run::subst_text(&line);
    if line.is_empty() {
        return None;
    }
    let first = line.split('\n').next().unwrap_or("");
    let f = split_read(first, TAB, 6);
    Some(Row { bin: f[1].clone() })
}

fn agent_names() -> String {
    let (_, o) = run::pipeline(
        vec![Stage::new("cut", &["-f1"]), Stage::new("paste", &["-sd ", "-"])],
        Input::Bytes(format!("{AGENTS_TABLE}\n").into_bytes()),
        Output::Capture,
    );
    run::subst_text(&o)
}

fn is_our_shim(p: &str) -> bool {
    common::is_file(p) && run::status_quiet(cmd("grep", &["-qxF", SHIM_MARK, p]).stdout(Stdio::null())) == 0
}

/// An install this recipe did not make: the path that runs it.
fn native_launcher(c: &Cfg, b: &str) -> Option<String> {
    let shim = format!("{}/{b}", c.agent_shims);
    if is_file_or_link(&shim) && !is_our_shim(&shim) {
        return Some(shim);
    }
    let found = command_v(b)?;
    if found == shim {
        return None;
    }
    Some(found)
}

/// The rows to look through: every suggested one, and a retired one only
/// where it is installed.
fn agent_rows(c: &Cfg) -> String {
    let mut s = format!("{AGENTS_TABLE}\n");
    for line in lines(&format!("{AGENTS_RETIRED}\n")) {
        let f = split_read(line, TAB, 3);
        if is_our_shim(&format!("{}/{}", c.agent_shims, f[1])) || native_launcher(c, &f[1]).is_some() {
            s.push_str(&format!("{}\t{}\t{}\n", f[0], f[1], f[2]));
        }
    }
    s
}

/// The path that runs agent `n` here, if it is installed.
fn agent_command(c: &Cfg, n: &str) -> Option<String> {
    let row = agent_row(n)?;
    let shim = format!("{}/{}", c.agent_shims, row.bin);
    if is_our_shim(&shim) {
        return Some(shim);
    }
    native_launcher(c, &row.bin)
}

// ---------------------------------------------------------------------------
// git.sh: a linked worktree, read from its files.
// ---------------------------------------------------------------------------

/// "common git directory <TAB> its own git directory", when wt is a linked
/// worktree, every link checked both ways.
fn worktree_dirs(wt: &str) -> Option<(String, String)> {
    let dotgit = format!("{wt}/.git");
    if !(common::is_file(&dotgit) && !common::is_link(&dotgit)) {
        return None;
    }
    let line = head1(&dotgit);
    let mut gd = line.strip_prefix("gitdir: ")?.to_string();
    if !gd.starts_with('/') {
        gd = format!("{wt}/{gd}");
    }
    let (st, gd) = subq(&mut cmd("realpath", &["-e", &gd]));
    if st != 0 {
        return None;
    }
    if !(common::is_file(&format!("{gd}/commondir")) && common::is_file(&format!("{gd}/gitdir"))) {
        return None;
    }
    let mut common_ = head1(&format!("{gd}/commondir"));
    if !common_.starts_with('/') {
        common_ = format!("{gd}/{common_}");
    }
    let (st, common_) = subq(&mut cmd("realpath", &["-e", &common_]));
    if st != 0 {
        return None;
    }
    if !(bn(&common_) == ".git" && dn(&gd) == format!("{common_}/worktrees")) {
        return None;
    }
    let back = head1(&format!("{gd}/gitdir"));
    if realpath_m(&back).1 != dotgit {
        return None;
    }
    let main = dn(&common_);
    if !(common::is_dir(&format!("{main}/.git")) && !common::is_link(&format!("{main}/.git"))) {
        return None;
    }
    Some((common_, gd))
}

/// "main checkout <TAB> git directory", for a linked worktree INSIDE its
/// main checkout.
fn worktree_main(wt: &str) -> Option<(String, String)> {
    let (common_, gd) = worktree_dirs(wt)?;
    let main = dn(&common_);
    let w = format!("{wt}/");
    let pre = format!("{main}/");
    if w.starts_with(&pre) && w.len() > pre.len() {
        Some((main, gd))
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// Settings.
// ---------------------------------------------------------------------------

/// The image: the host's own Fedora toolbox, plus what the agents run on:
/// the here-document cat prints (the first stage of what it goes into).
/// (Run where set -e is off or ignored, so a failed read is the default.)
fn sandbox_recipe(c: &Cfg) -> String {
    let (_, ver) = run::pipeline(
        vec![Stage::new("sed", &["-n", "s/^VERSION_ID=//p", "/etc/os-release"]).quiet(), Stage::new("tr", &["-d", "\""])],
        Input::Inherit,
        Output::Capture,
    );
    let mut ver = run::subst_text(&ver);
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
    let (_, h) = run::pipeline(
        vec![Stage::new("cat", &[]), Stage::new("sha256sum", &[]), Stage::new("cut", &["-c1-12"])],
        Input::Bytes(sandbox_recipe(c).into_bytes()),
        Output::Capture,
    );
    format!("localhost/pulsar-agent-sandbox:{}", run::subst_text(&h))
}

fn sandbox_build(c: &Cfg) {
    let img = sandbox_image(c);
    if run::status_quiet(&mut cmd("podman", &["image", "exists", &img])) == 0 {
        return;
    }
    err(&format!("building the sandbox image {img} (once)\n"));
    // sandbox_recipe | podman build ... >&2, under pipefail
    let to = {
        use std::os::fd::AsFd;
        match std::io::stderr().as_fd().try_clone_to_owned() {
            Ok(fd) => Output::File(std::fs::File::from(fd)),
            Err(_) => Output::Inherit,
        }
    };
    let (st, _) = run::pipeline(
        vec![Stage::new("cat", &[]), Stage::new("podman", &["build", "--quiet", "-t", &img, "-f", "-"])],
        Input::Bytes(sandbox_recipe(c).into_bytes()),
        to,
    );
    if st != 0 {
        die("could not build the sandbox image");
    }
}

/// The project an agent started here is working in: the git root, else here.
fn project_root(dir: &str) -> (i32, String) {
    let (st, o) = subq(&mut cmd("git", &["-C", dir, "rev-parse", "--show-toplevel"]));
    if st == 0 {
        return (0, o);
    }
    // (cd dir && pwd -P)
    match std::fs::metadata(dir) {
        Err(e) => {
            err(&format!("pulsar: cd: {dir}: {}\n", common::strerror(&e)));
            (1, String::new())
        }
        Ok(m) if !m.is_dir() => {
            err(&format!("pulsar: cd: {dir}: Not a directory\n"));
            (1, String::new())
        }
        Ok(_) if !common::executable(dir) => {
            err(&format!("pulsar: cd: {dir}: Permission denied\n"));
            (1, String::new())
        }
        Ok(_) => match std::fs::canonicalize(dir) {
            Ok(p) => (0, p.to_string_lossy().into_owned()),
            Err(_) => (1, String::new()),
        },
    }
}

/// key (sandbox|push|wrap) -> (value, where it came from), for project root.
fn setting_resolve(c: &Cfg, key: &str, root: &str) -> (String, String) {
    let (mut base, mut src) = (String::new(), String::new());
    if common::readable(&c.agent_projects) {
        base = sub(&mut cmd(
            "awk",
            &["-F\\t", "-v", &format!("k={key}"), "-v", &format!("p={root}"), "$1 == k && $2 == p { v = $3 } END { print v }", &c.agent_projects],
        ))
        .1;
        if !base.is_empty() {
            src = "this project, yours".into();
        }
    }
    if base.is_empty() && common::readable(&c.agent_conf) {
        base = sub(&mut cmd("awk", &["-F *= *", "-v", &format!("k={key}"), "$1 == k { v = $2 } END { print v }", &c.agent_conf])).1;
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
    let mut repo = String::new();
    let toml = format!("{root}/.pulsar/agent.toml");
    if common::readable(&toml) {
        let (st, r) = subq(&mut cmd(
            "timeout",
            &[
                "5",
                "awk",
                "-F *= *",
                "-v",
                &format!("k={key}"),
                "/^[[:space:]]*\\[/ { exit } $1 == k { sub(/[[:space:]]*#.*/, \"\", $2); gsub(/[\"\\047[:space:]]/, \"\", $2); v = $2 } END { print v }",
                &toml,
            ],
        ));
        repo = if st == 0 { r } else { String::new() };
    }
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
    (base, src)
}

/// A project's path or an allowed one goes in a tab-separated file, a row a line.
fn path_ok(p: &str) {
    if p.contains('\t') || p.contains('\n') {
        let q = String::from_utf8_lossy(&crate::quote::at_q(p.as_bytes())).into_owned();
        die(&format!("a path with a tab or a line break in it can't be a project's: {q}"));
    }
}

/// `{ ...; printf ...; } > tmp` for the settings files: an awk's output,
/// when the file is there to read, then the new line. The awk's failure
/// ends the run (set -e).
fn write_filtered(tmp: &str, awk: Option<Vec<String>>, line: &str) {
    let Some(mut f) = create(tmp, None) else { exit(1) };
    if let Some(a) = awk {
        let args: Vec<&str> = a.iter().map(|s| s.as_str()).collect();
        let mut c = cmd("awk", &args);
        if let Ok(g) = f.try_clone() {
            c.stdout(g);
        }
        common::errexit(run::status(&mut c));
    }
    if let Err(e) = f.write_all(line.as_bytes()) {
        err(&format!("pulsar: printf: write error: {}\n", common::strerror(&e)));
        exit(1);
    }
}

fn setting_write(c: &Cfg, key: &str, value: &str, here: bool, root: &str) {
    path_ok(root);
    if here {
        common::errexit(mkdir_p(&dn(&c.agent_projects)));
        let (st, tmp) = mktemp(None);
        common::errexit(st);
        let awk = common::readable(&c.agent_projects).then(|| {
            vec![
                "-F\\t".into(),
                "-v".into(),
                format!("k={key}"),
                "-v".into(),
                format!("p={root}"),
                "!($1 == k && $2 == p)".into(),
                c.agent_projects.clone(),
            ]
        });
        write_filtered(&tmp, awk, &format!("{key}\t{root}\t{value}\n"));
        common::errexit(run::status(&mut cmd("mv", &[&tmp, &c.agent_projects])));
    } else {
        common::errexit(mkdir_p(&dn(&c.agent_conf)));
        let (st, tmp) = mktemp(None);
        common::errexit(st);
        let awk = common::readable(&c.agent_conf)
            .then(|| vec!["-F *= *".into(), "-v".into(), format!("k={key}"), "$1 != k".into(), c.agent_conf.clone()]);
        write_filtered(&tmp, awk, &format!("{key} = {value}\n"));
        common::errexit(run::status(&mut cmd("mv", &[&tmp, &c.agent_conf])));
    }
}

fn gate_id(s: &str) -> String {
    let (_, o) = run::pipeline(
        vec![Stage::new("sha256sum", &[]), Stage::new("cut", &["-c1-16"])],
        Input::Bytes(s.as_bytes().to_vec()),
        Output::Capture,
    );
    run::subst_text(&o)
}

/// Extra paths the user lets into the sandbox, global and this project's:
/// "path" or "path:rw", one per line. Never from the repo file.
fn sandbox_allows(c: &Cfg, root: &str) -> String {
    let mut b: Vec<u8> = Vec::new();
    if common::readable(&c.agent_conf) {
        b.extend(run::capture(&mut cmd("awk", &["-F *= *", "$1 == \"allow\" { print $2 }", &c.agent_conf]), None, false).1);
    }
    if common::readable(&c.agent_projects) {
        b.extend(
            run::capture(
                &mut cmd("awk", &["-F\\t", "-v", &format!("p={root}"), "$1 == \"allow\" && $2 == p { print $3 }", &c.agent_projects]),
                None,
                false,
            )
            .1,
        );
    }
    let (_, o) = run::capture(&mut cmd("awk", &["!seen[$0]++"]), Some(&b), false);
    String::from_utf8_lossy(&o).into_owned()
}

fn sandbox_allow(c: &Cfg, want: &str, here: bool, root: &str, rw: bool) {
    if want.is_empty() {
        die("usage: pulsar agent sandbox allow <path> [--rw] [--here]");
    }
    let (st, path) = realpath_m(want);
    common::errexit(st);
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
    let (st, tmp) = mktemp(None);
    common::errexit(st);
    let file = if here {
        let f = c.agent_projects.clone();
        let awk = common::readable(&f).then(|| {
            vec![
                "-F\\t".into(),
                "-v".into(),
                format!("p={root}"),
                "-v".into(),
                format!("e={path}"),
                "!($1 == \"allow\" && $2 == p && ($3 == e || $3 == e \":rw\"))".into(),
                f.clone(),
            ]
        });
        write_filtered(&tmp, awk, &format!("allow\t{root}\t{entry}\n"));
        f
    } else {
        let f = c.agent_conf.clone();
        let awk = common::readable(&f).then(|| {
            vec![
                "-F *= *".into(),
                "-v".into(),
                format!("e={path}"),
                "!($1 == \"allow\" && ($2 == e || $2 == e \":rw\"))".into(),
                f.clone(),
            ]
        });
        write_filtered(&tmp, awk, &format!("allow = {entry}\n"));
        f
    };
    common::errexit(mkdir_p(&dn(&file)));
    common::errexit(run::status(&mut cmd("mv", &[&tmp, &file])));
    out(&format!(
        "allowed into the sandbox{}: {path} ({})\n",
        if here { format!(" for {root}") } else { String::new() },
        if rw { "read-write" } else { "read-only" }
    ));
}

fn sandbox_disallow(c: &Cfg, want: &str) {
    let (st, path) = realpath_m(want);
    common::errexit(st);
    let (st, tmp) = mktemp(None);
    common::errexit(st);
    if common::readable(&c.agent_conf) {
        if let Some(f) = create(&tmp, None) {
            let st = run::status(cmd("awk", &["-F *= *", "-v", &format!("e={path}"), "!($1 == \"allow\" && ($2 == e || $2 == e \":rw\"))", &c.agent_conf]).stdout(f));
            if st == 0 {
                common::errexit(run::status(&mut cmd("mv", &[&tmp, &c.agent_conf])));
            }
        }
    }
    let (st, tmp) = mktemp(None);
    common::errexit(st);
    if common::readable(&c.agent_projects) {
        if let Some(f) = create(&tmp, None) {
            let st = run::status(
                cmd("awk", &["-F\\t", "-v", &format!("e={path}"), "!($1 == \"allow\" && ($3 == e || $3 == e \":rw\"))", &c.agent_projects])
                    .stdout(f),
            );
            if st == 0 {
                common::errexit(run::status(&mut cmd("mv", &[&tmp, &c.agent_projects])));
            }
        }
    }
    common::errexit(rm_f(&[&tmp]));
    out(&format!("no longer allowed: {path}\n"));
}

/// Programs the agent's own hooks run that live in $HOME and are not let
/// in: the sandbox cannot see them. Claude Code only, for now. Its
/// pipeline's failure (settings that aren't JSON) ends the run, as set -e
/// and pipefail had it.
fn sandbox_hook_hints(c: &Cfg, name: &str, root: &str) {
    let settings = format!("{}/.claude/settings.json", c.home);
    if !(name == "claude" && common::readable(&settings) && common::have("jq")) {
        return;
    }
    let al = sandbox_allows(c, root);
    let (st, allows) = run::capture(&mut cmd("sed", &["s/:rw$//"]), Some(al.as_bytes()), false);
    common::errexit(st);
    let allows = run::subst_text(&allows);
    let (st, cmds) = run::pipeline(
        vec![
            Stage::new("jq", &["-r", ".. | objects | .command? // empty | strings", &settings]).quiet(),
            Stage::new("awk", &["{ print $1 }"]),
            Stage::new("sort", &["-u"]),
        ],
        Input::Inherit,
        Output::Capture,
    );
    let here_string = format!("{allows}\n");
    for cm in lines(&String::from_utf8_lossy(&cmds)) {
        let Some(bin) = command_v(cm) else { continue };
        if !bin.starts_with(&format!("{}/", c.home)) {
            continue;
        }
        if run::capture(&mut cmd("grep", &["-qxF", &bin]), Some(here_string.as_bytes()), false).0 == 0 {
            continue;
        }
        err(&format!(
            "note: your claude hooks run {cm} ({bin}), which the sandbox cannot see: pulsar agent sandbox allow {bin}\n"
        ));
    }
    common::errexit(st);
}

/// The project whose settings apply here: the git root, or for one of its
/// worktrees inside it, the main checkout.
fn settings_root() -> String {
    let r = project_root(&pwd()).1;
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
            let sb = setting_resolve(&c, "sandbox", &root);
            let push = setting_resolve(&c, "push", &root);
            let mirror = format!("{}/{}.git", c.gate_dir, gate_id(&root));
            out(&format!("project  {root}\n"));
            out(&format!("sandbox  {}  ({})\n", sb.0, sb.1));
            out(&format!("push     {}  ({})\n", push.0, push.1));
            for al in lines(&sandbox_allows(&c, &root)) {
                if !al.is_empty() {
                    out(&format!("allow    {al}\n"));
                }
            }
            if common::is_dir(&mirror) {
                // host-git: the gate's own mirror, which no agent writes
                let (st, _) = run::pipeline(
                    vec![
                        Stage::new("git", &["-C", &mirror, "config", "--get-regexp", "^remote\\..*\\.url$"]).quiet(),
                        Stage::new("sed", &["s/^remote\\.\\(.*\\)\\.url /remote   \\1 -> /; s/$/  (pinned)/"]),
                    ],
                    Input::Inherit,
                    Output::Inherit,
                );
                common::errexit(st);
            }
            let wrap = setting_resolve(&c, "wrap", &root).0;
            out(&format!(
                "wrap     {}  (typing an agent's name in bash goes through pulsar agent run)\n",
                if wrap == "off" { "off" } else { "on" }
            ));
            for row in lines(&agent_rows(&c)) {
                let n = split_read(row, TAB, 2)[0].clone();
                let Some(native) = native_launcher(&c, &n) else { continue };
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
            let eff = setting_resolve(&c, "sandbox", &root);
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
                let f = split_read(l, TAB, 3);
                let gone = if common::is_dir(&f[1]) { "" } else { "  (gone)" };
                out(&format!("{} {} {}{gone}\n", pad(&f[0], 8), pad(&f[2], 9), f[1]));
            }
        }
        "repin" => {
            // The remotes are pinned when a project first runs sandboxed.
            // After a real change of remote, the user says so, here.
            common::rm_tree(&format!("{}/{}.git", c.gate_dir, gate_id(&root)), &c.gate_dir);
            out(&format!("unpinned {root}: its remotes are pinned again on the next sandboxed run\n"));
        }
        _ => die(&format!("unknown sandbox command: {sub} (see: pulsar agent --help)")),
    }
    exit(0)
}

/// `< file` for a loop: its text, or bash's complaint.
fn read_input(p: &str) -> Option<String> {
    match std::fs::read(p) {
        Ok(b) => Some(String::from_utf8_lossy(&b).into_owned()),
        Err(e) => {
            err(&format!("pulsar: {p}: {}\n", common::strerror(&e)));
            None
        }
    }
}

/// printf's %-Ns: padded with spaces to N bytes.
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
            for f in glob_suffix(&format!("{}/.claude", c.home), ".md") {
                if common::exists(&f) {
                    s.push_str(&format!("copy .claude/{}\n", bn(&f)));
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
        if (common::is_link(&d) || (common::exists(&d) && !common::is_dir(&d))) && rm_f(&["--", &d]) != 0 {
            return false;
        }
        if !common::is_dir(&d) && run::status(&mut cmd("mkdir", &["-m", "0700", "--", &d])) != 0 {
            return false;
        }
    }
    true
}

fn sandbox_sync_in(c: &Cfg, name: &str, home: &str) {
    common::errexit(mkdir_p(home));
    common::errexit(run::status(&mut cmd("chmod", &["0700", home])));
    for l in lines(&agent_sync_paths(c, name)) {
        let f = split_read(l, WS, 2);
        let (how, rel) = (&f[0], &f[1]);
        if !(how == "copy" && !rel.is_empty()) {
            continue;
        }
        if !sandbox_home_dirs(home, &dn(rel)) {
            die(&format!("could not ready {home}/{} for the sandbox", dn(rel)));
        }
        let host = format!("{}/{rel}", c.home);
        let inside = format!("{home}/{rel}");
        if common::exists(&host) {
            common::errexit(run::status(&mut cmd("cp", &["-a", "--remove-destination", &host, &inside])));
            // the host's pulsar MCP server is not reachable from in here
            if (rel == ".claude.json" || rel == ".gemini/config/mcp_config.json") && common::have("jq") {
                let (st, t) = mktemp(None);
                common::errexit(st);
                let ok = match create(&t, None) {
                    Some(f) => run::status_quiet(cmd("jq", &["del(.mcpServers.pulsar)", &inside]).stdout(f)) == 0,
                    None => false,
                };
                if ok {
                    common::errexit(run::status(&mut cmd("mv", &[&t, &inside])));
                } else {
                    common::errexit(rm_f(&[&t]));
                }
            }
            // Codex: the block pulsar agent add wrote (marked), nothing of the user's
            if rel == ".codex/config.toml"
                && run::status(cmd("grep", &["-q", "^# pulsar-mcp: written by", &inside]).stdout(Stdio::null())) == 0
            {
                let (st, t) = mktemp(None);
                common::errexit(st);
                if let Some(f) = create(&t, None) {
                    let st = run::status(
                        cmd(
                            "awk",
                            &[
                                "/^# pulsar-mcp: written by/ { skip = 1; next }\n                     skip && /^\\[/ && !/^\\[mcp_servers\\.pulsar\\]/ { skip = 0 }\n                     !skip",
                                &inside,
                            ],
                        )
                        .stdout(f),
                    );
                    if st == 0 {
                        common::errexit(run::status(&mut cmd("mv", &[&t, &inside])));
                    }
                }
            }
        } else {
            // gone on the host: gone in here too, not left over from before
            common::errexit(rm_f(&[&inside]));
        }
    }
}

/// The read-only half, as podman -v arguments.
fn sandbox_ro_mounts(c: &Cfg, name: &str) -> Vec<String> {
    let mut v = Vec::new();
    for l in lines(&agent_sync_paths(c, name)) {
        let f = split_read(l, WS, 2);
        let p = format!("{}/{}", c.home, f[1]);
        if f[0] == "ro" && common::is_dir(&p) {
            v.push(format!("{p}:{p}:ro"));
        }
    }
    v
}

/// At the end of a session: the refreshed login goes back, if it is still
/// JSON, if it changed in here, and if the host's copy did NOT change
/// meanwhile. Read once, folder by folder never through a link (safe_fs).
fn sandbox_creds_out(c: &Cfg, name: &str, home: &str, before: &str) {
    let Some(rel) = agent_cred_path(name) else { return };
    let host = format!("{}/{rel}", c.home);
    if before.is_empty() {
        return;
    }
    if sha_file(&host, true).1 != before {
        return;
    }
    mkdir_p(&dn(&host));
    let (st, tmp) = mktemp(Some(&format!("{host}.XXXXXX")));
    if st != 0 {
        return;
    }
    let ok = match create(&tmp, None) {
        Some(f) => {
            run::status_quiet(
                cmd("python3", &["-I", &format!("{}/safe_fs.py", c.lib), "read", home, rel, "1048576"]).stdout(f),
            ) == 0
        }
        None => false,
    };
    if !ok {
        rm_f(&[&tmp]);
        return;
    }
    if run::status_quiet(cmd("jq", &["-e", ".", &tmp]).stdout(Stdio::null())) != 0
        || run::status_quiet(&mut cmd("cmp", &["-s", &tmp, &host])) == 0
    {
        rm_f(&[&tmp]);
        return;
    }
    if run::status(&mut cmd("chmod", &["0600", &tmp])) == 0 {
        run::status(&mut cmd("mv", &[&tmp, &host]));
    }
}

/// `sha256sum < file | cut -c1-64`: the status (pipefail's) and the hash.
/// A file that can't be opened is bash's complaint (the 2>/dev/null after
/// the < comes too late for it).
/// `quiet`: sha256sum's own stderr to /dev/null.
fn sha_file(p: &str, quiet: bool) -> (i32, String) {
    let input = match std::fs::File::open(p) {
        Ok(f) => Input::File(f),
        Err(e) => {
            err(&format!("pulsar: {p}: {}\n", common::strerror(&e)));
            Input::Failed
        }
    };
    let mut s = Stage::new("sha256sum", &[]);
    if quiet {
        s = s.quiet();
    }
    let (st, o) = run::pipeline(vec![s, Stage::new("cut", &["-c1-64"])], input, Output::Capture);
    (st, run::subst_text(&o))
}

/// Upstream tracking for what the agent pushed: only branch.<b>.remote and
/// .merge, only for a local branch of that name with no upstream yet, and
/// only for a remote the gate had pinned.
fn sandbox_tracking(root: &str, log: &str, mirror: &str) {
    if !common::nonempty(log) {
        rm_f(&[log]);
        return;
    }
    let (_, sorted) = run::capture(&mut cmd("sort", &["-u", log]), None, false);
    for l in lines(&String::from_utf8_lossy(&sorted)) {
        let f = split_read(l, TAB, 2);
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
    rm_f(&[log]);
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
    let mut d = dn(path);
    let pre = format!("{root}/");
    while d != root && d.starts_with(&pre) {
        out.push(format!("{d}:{d}"));
        d = dn(&d);
    }
}

/// `find ... -print0 | sort -z`: the records.
fn find_sorted(find_args: &[&str], quiet: bool) -> Vec<String> {
    let mut f = Stage::new("find", find_args);
    if quiet {
        f = f.quiet();
    }
    let (_, o) = run::pipeline(vec![f, Stage::new("sort", &["-z"])], Input::Inherit, Output::Capture);
    records(&o)
}

/// The git mounts, one podman -v per line: each git directory bound onto
/// itself and its config and hooks read-only, then what the project's
/// config points at. In a process substitution with set -e: a failure
/// ends the list there.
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
    if mkdir_p(&format!("{g}/hooks")) != 0 {
        return o;
    }
    o.push(format!("{g}/hooks:{g}/hooks:ro"));
    // per-worktree config, which git reads once the repository turns it on
    let cw = format!("{g}/config.worktree");
    if !is_file_or_link(&cw) && !touch_empty(&cw) {
        return o;
    }
    o.push(format!("{cw}:{cw}:ro"));
    // Pulsar's snapshots (agent undo, diff): not the agent's to delete or forge
    if mkdir_p(&format!("{g}/refs/pulsar")) != 0 {
        return o;
    }
    o.push(format!("{g}/refs:{g}/refs"));
    o.push(format!("{g}/refs/pulsar:{g}/refs/pulsar:ro"));
    // linked worktrees: their git side is not the agent's to change, nor is
    // the .git file in one that lives in the project
    if mkdir_p(&format!("{g}/worktrees")) != 0 {
        return o;
    }
    o.push(format!("{g}/worktrees:{g}/worktrees:ro"));
    for w in worktree_gitdirs(&g) {
        if !common::is_file(&w) {
            continue;
        }
        let (st, w) = realpath_m(&head1(&w));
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
        if !common::exists(&wcw) && !touch_empty(&wcw) {
            return o;
        }
        for f in ["commondir", "gitdir", "config.worktree"] {
            o.push(format!("{wtgit}/{f}:{wtgit}/{f}:ro"));
        }
    }
    if common::is_dir(&format!("{g}/modules")) {
        for p in find_sorted(&[&format!("{g}/modules"), "-name", "config", "-type", "f", "-print0"], false) {
            let d = dn(&p);
            if mkdir_p(&format!("{d}/hooks")) != 0 {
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
    for d in find_sorted(&[root, "(", "-path", &g, "-o", "-path", &wts, ")", "-prune", "-o", "-name", ".git", "-type", "d", "-print0"], true) {
        if !common::is_file(&format!("{d}/HEAD")) {
            continue;
        }
        if mkdir_p(&format!("{d}/hooks")) != 0 {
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
        if !is_file_or_link(&dcw) && !touch_empty(&dcw) {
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
            let (st, v) = realpath_m(&val);
            if st != 0 {
                return o;
            }
            val = v;
            if format!("{val}/").starts_with(&format!("{root}/")) && mkdir_p(&val) != 0 {
                return o;
            }
        } else {
            if !val.starts_with('/') {
                val = format!("{}/{val}", dn(src));
            }
            let (st, v) = realpath_m(&val);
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

/// `"$g"/worktrees/*/gitdir`, as bash expands it.
fn worktree_gitdirs(g: &str) -> Vec<String> {
    let dir = format!("{g}/worktrees");
    let mut v: Vec<String> = match std::fs::read_dir(&dir) {
        Ok(rd) => rd
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| !n.starts_with('.'))
            .map(|n| format!("{dir}/{n}/gitdir"))
            .filter(|p| is_file_or_link(p))
            .collect(),
        Err(_) => Vec::new(),
    };
    v.sort_by(|a, b| crate::disk::collate(a, b));
    if v.is_empty() {
        v.push(format!("{dir}/*/gitdir"));
    }
    v
}

fn safe_ident(c: &Cfg, p: &str) -> String {
    let (st, id) = subq(&mut cmd("python3", &["-I", &format!("{}/safe_fs.py", c.lib), "ident", p]));
    if st == 0 { id } else { String::new() }
}

/// What in the tree could make the user's git run something, as
/// NUL-separated records, each with its content or its identity. `ee`:
/// with set -e on, a failure stops it with that status.
fn sandbox_git_state(c: &Cfg, root: &str, ee: bool) -> (Vec<u8>, Option<i32>) {
    let mut o: Vec<u8> = Vec::new();
    let (_, found) =
        run::capture(&mut cmd("find", &[root, "-path", &format!("{root}/.git"), "-prune", "-o", "-name", ".git", "-print0"]), None, true);
    for p in records(&found) {
        let id = safe_ident(c, &p);
        match id.strip_prefix("id ") {
            Some(x) => o.extend(format!("x\t{x}\t{p}\0").into_bytes()),
            None => o.extend(format!("f\t{id}\t{p}\0").into_bytes()),
        }
    }
    let g = format!("{root}/.git");
    if !common::is_dir(&g) {
        return (o, None);
    }
    let (_, found) =
        run::capture(&mut cmd("find", &[&g, "-path", &format!("{g}/worktrees"), "-prune", "-o", "-name", "commondir", "-print0"]), None, true);
    for p in records(&found) {
        let id = safe_ident(c, &p);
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
            val = format!("{}/{val}", dn(src));
        }
        let (st, v) = realpath_m(&val);
        if st != 0 && ee {
            return (o, Some(st));
        }
        val = v;
        if !val.starts_with(&format!("{root}/")) {
            continue;
        }
        if is_file_or_link(&val) {
            let id = safe_ident(c, &val);
            o.extend(format!("i\t{}\t{val}\0", id.strip_prefix("id ").unwrap_or(&id)).into_bytes());
        }
    }
    (o, None)
}

/// Anything new or changed since `before` is renamed out of git's way.
fn sandbox_git_defuse(c: &Cfg, root: &str, before: &str) {
    let mut seen = std::collections::HashSet::new();
    if common::is_file(before) {
        if let Some(b) = read_input_bytes(before) {
            for r in records(&b) {
                seen.insert(r);
            }
        }
    }
    let (now, _) = sandbox_git_state(c, root, false);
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
        if bn(&p) == ".git" && worktree_main(&dn(&p)).is_some() {
            continue;
        }
        if !sandbox_aside(&p) {
            continue;
        }
        err(&format!(
            "note: the sandboxed agent left {}, which your git would follow; renamed to {}.from-sandbox. Read it, and any git directory it points at, before renaming it back.\n",
            p.strip_prefix(&format!("{root}/")).unwrap_or(&p),
            bn(&p)
        ));
    }
    rm_f(&[before]);
}

/// Each agent config in the tree, NUL-separated, as find prints it; its status.
fn sandbox_agent_config(tree: &str, to: Output) -> (i32, Vec<u8>) {
    let gitp = format!("{tree}/.git");
    let mut a: Vec<&str> = vec![tree, "(", "-path", &gitp, "-o", "-name", "node_modules", ")", "-prune", "-o", "("];
    for (i, n) in PROJECT_AGENT_CONFIG.iter().enumerate() {
        if i > 0 {
            a.push("-o");
        }
        a.push("-name");
        a.push(n);
    }
    a.extend([")", "-print0", "-prune"]);
    run::pipeline(vec![Stage::new("find", &a).quiet()], Input::Inherit, to)
}

/// Renamed to <path>.from-sandbox, out of the way of whatever would load
/// it; an older one there is kept as .from-sandbox.~N~.
fn sandbox_aside(p: &str) -> bool {
    let to = format!("{p}.from-sandbox");
    if run::status_quiet(&mut cmd("mv", &["-T", "--backup=numbered", "--", p, &to])) == 0 {
        return true;
    }
    run::status_quiet(&mut cmd("chmod", &["u+rwx", "--", &sub(&mut cmd("dirname", &["--", p])).1]));
    if !(common::is_link(p) || !common::is_dir(p)) {
        run::status_quiet(&mut cmd("chmod", &["u+rwx", "--", p]));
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
    let (_, now) = sandbox_agent_config(root, Output::Capture);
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
            bn(&p)
        ));
    }
    rm_f(&[existed]);
}

// ---------------------------------------------------------------------------
// The session.
// ---------------------------------------------------------------------------

/// What the trap needs, set once the gate is started.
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
    // signals that come in now are the trap's to sit out, as in bash
    TRAPPED.store(false, Ordering::SeqCst);
    let c = cfg();
    if let Some(pid) = s.gate_pid {
        unsafe { libc::kill(pid, libc::SIGTERM) };
    }
    rm_f(&[&s.sock, &s.ocj]);
    sandbox_git_defuse(&c, &s.root, &s.gitstate);
    sandbox_defuse(&s.tree, &s.existed);
    sandbox_tracking(&s.root, &s.pushed, &s.mirror);
    sandbox_creds_out(&c, &s.name, &s.home, &s.before);
}

fn sandbox_run(c: &Cfg, name: &str, agent_args: Vec<OsString>) -> ! {
    let (st, mut root) = project_root(&pwd());
    common::errexit(st);
    if root == c.home || root == "/" {
        die(&format!("the sandbox shows the agent one project; start it inside one, not in {root}"));
    }
    path_ok(&root);
    common::need("podman");
    common::need("python3");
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
    let Some(acmd) = agent_command(c, name) else { die(&format!("{name} is not installed (pulsar agent add {name})")) };
    // agent_row again, in this shell: A_BIN (agent_command's was a subshell's)
    let row = agent_row(name).unwrap_or(Row { bin: name.into() });
    let (st, mut real) = sub(&mut cmd("readlink", &["-f", &acmd]));
    common::errexit(st);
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
    let policy = setting_resolve(c, "push", &root).0;
    // host-git: the gate's own mirror, which no agent writes
    common::errexit(run::status(&mut cmd("git", &["-C", &mirror, "config", "pulsar.push", &policy])));

    let home = format!("{}/{name}", c.sandbox_homes);
    sandbox_sync_in(c, name, &home);
    let mut before = String::new();
    if let Some(cred) = agent_cred_path(name) {
        let hc = format!("{}/{cred}", c.home);
        if common::is_file(&hc) {
            let (st, h) = sha_file(&hc, false);
            common::errexit(st);
            before = h;
        }
    }

    // A worktree session sees its own worktree, not the whole checkout.
    let tree = if wt.is_empty() { root.clone() } else { wt.clone() };
    let user = sub(&mut cmd("id", &["-un"])).1;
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
        // bash sets TERM to "dumb" when the environment has none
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
    common::errexit(mkdir_p(&dn(&gitstate)));
    let Some(mut gf) = create(&gitstate, None) else { exit(1) };
    let (state, stop) = sandbox_git_state(c, &root, true);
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
        && common::have("jq")
        && run::status_quiet(cmd("jq", &["-e", ".mcp.pulsar", &occ]).stdout(Stdio::null())) == 0
    {
        common::errexit(mkdir_p(&dn(&ocj)));
        // (umask 077; jq 'del(.mcp.pulsar)' "$occ" > "$ocj") 2>/dev/null
        let f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&ocj);
        if let Ok(f) = f {
            if run::status_quiet(cmd("jq", &["del(.mcp.pulsar)", &occ]).stdout(f)) == 0 {
                args.push("-v".into());
                args.push(format!("{ocj}:{occ}:ro"));
            }
        }
    }
    // The project's agent config, read-only in here; a link refused, since
    // a mount shows what it points at
    let existed = format!("{rt}/pulsar/agentconfig-{sid}");
    common::errexit(mkdir_p(&dn(&existed)));
    let Some(ef) = create(&existed, None) else { exit(1) };
    let (st, _) = sandbox_agent_config(&tree, Output::File(ef));
    common::errexit(st);
    let mut link = String::new();
    if let Some(text) = read_input_bytes(&existed) {
        for p in records(&text) {
            if common::is_link(&p) {
                link = p;
                break;
            }
            args.push("-v".into());
            args.push(format!("{p}:{p}:ro"));
        }
    }
    if !link.is_empty() {
        rm_f(&[&existed]);
        let to = sub(&mut cmd("readlink", &["--", &link])).1;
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
    if is_our_shim(&format!("{}/{}", c.agent_shims, row.bin)) {
        args.extend(["-v".into(), format!("{p}:{p}:ro", p = c.agent_prefix), "-e".into(), format!("NPM_CONFIG_PREFIX={}", c.agent_prefix)]);
        real = format!("{}/bin/{}", c.agent_prefix, row.bin);
    } else {
        args.extend(["-v".into(), format!("{}:{}:ro", dn(&real), dn(&real))]);
    }
    for al in lines(&sandbox_allows(c, &root)) {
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

    // Every pinned remote's URL, rewritten to the gate, in the env rather
    // than in the project's config, which the user's own git keeps using.
    let sock = format!("{rt}/pulsar/gate-{sid}.sock");
    common::errexit(mkdir_p(&dn(&sock)));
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
    common::errexit(run::status(&mut cmd("chmod", &["0755", &ghw])));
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
    let (_, remotes) = run::pipeline(
        vec![
            Stage::new("git", &["-C", &mirror, "config", "--get-regexp", "^remote\\..*\\.url$"]),
            Stage::new("sed", &["s/^remote\\.\\(.*\\)\\.url /\\1 /"]),
        ],
        Input::Inherit,
        Output::Capture,
    );
    for l in lines(&String::from_utf8_lossy(&remotes)) {
        let f = split_read(l, WS, 2);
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
        let (st, pin) = subq(&mut cmd("git", &["-C", &root, "config", &format!("remote.{rname}.url")]));
        let pin = if st == 0 { pin } else { String::new() };
        if &pin != url {
            err(&format!(
                "note: {rname} is pinned to {url}, but the project now says {pin} (pulsar agent sandbox repin, if that is right)\n"
            ));
        }
    }
    args.extend(["-e".into(), format!("GIT_CONFIG_COUNT={n}")]);

    let pushed = format!("{rt}/pulsar/gate-{sid}.pushed");
    common::errexit(rm_f(&[&pushed]));
    // the gate, in the background as bash starts one: stdin from /dev/null,
    // INT and QUIT ignored, its stderr added to the log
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
            err(&format!("pulsar: {log}: {}\n", common::strerror(&e)));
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
    trap_signals();
    let mut waited = 0;
    while !is_socket(&sock) && waited < 50 {
        let st = wait_fg(&mut cmd("sleep", &["0.1"]));
        if st != 0 {
            finish(st);
        }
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
            err(&format!("pulsar: {p}: {}\n", common::strerror(&e)));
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
fn agent_mode(c: &Cfg, mode: &str, root: &str) -> String {
    let eff = setting_resolve(c, "sandbox", root);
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
    let (mut title, mut prompt) = (String::new(), String::new());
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
                i += 1;
            }
            _ if a.starts_with("--tmux=") => tmux = true,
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
        // agent_tmux is sessions.sh's: the bash takes the line from the top
        let argv: Vec<OsString> = std::env::args_os().skip(1).collect();
        crate::front::handoff(&argv);
    }
    if fresh || !dir.is_empty() || worktree {
        die("--new, --dir and --worktree go with --tmux <session>");
    }
    let mode = agent_mode(&c, &mode, &settings_root());
    if mode == "on" {
        sandbox_run(&c, &name, agent_args);
    }
    let Some(acmd) = agent_command(&c, &name) else { die(&format!("{name} is not installed (pulsar agent add {name})")) };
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

