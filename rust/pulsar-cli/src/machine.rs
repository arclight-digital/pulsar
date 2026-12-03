//! pulsar machine: your other Pulsar machines, reached over SSH, so the
//! Agents app (and later your agents) can see and attach to their sessions.
//!
//! A machine is a name and an ssh target ("magnetar", "nick@10.0.0.5"), in
//! MACHINES. Every call goes through one shared connection per machine
//! (ControlMaster, kept until it breaks or the user logs out), with
//! BatchMode: a key that needs a passphrase prompt or a new host key fails
//! here instead of asking; add the host with plain ssh once. An SSH agent
//! (1Password's) still asks on screen for each new connection, BatchMode or
//! not, so what runs by itself doesn't make one: `pulsar machine
//! --no-connect ...` uses a connection that is already open, or fails.
//! Nothing but `pulsar agent ...` runs on the other side through exec, and
//! its own Pulsar decides what that may do.
//!
//! Each subcommand runs the same external commands, by the same names and
//! with the same arguments, as the bash did (ssh as PULSAR_SSH, git, awk,
//! cut, jq with the same programs, column, base64, mktemp, tail, grep,
//! systemctl, avahi-browse and avahi-publish, hostname, timeout, date, tr,
//! basename, dirname, head, realpath, ls, mkdir, mv, rm, sleep, and
//! safe_fs.py through python3), and set -e's exits where one fails.
//! `agent whoami` is done here as messages.sh did it; staging a prompt on
//! the other machine (`agent send <session>@<machine>`) is pulsar's own
//! `agent send`, run again, as job.sh's `job done` runs it.
//!
//! (Port of cli/lib/machine.sh, with git.sh's ugit, worktree_dirs and
//! undo_top, sessions.sh's session_get, undo.sh's session_top and
//! messages.sh's agent_whoami that it uses.)

use crate::common::{self, die, exit, out};
use crate::front::{self, Line};
use crate::quote::printf_q;
use crate::run::{self, Input, Output, Stage};
use std::ffi::{OsStr, OsString};
use std::io::{Read, Write};
use std::os::fd::{AsFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::Arc;

const USAGE: &str = "usage: pulsar machine add <name> <ssh target> | remove <name> | list | check [<name>] | sessions [--hold <name>]...
       pulsar machine run <name> <agent> [--name <session>] [--dir <folder>] [--prompt <text> [--stage]] [--sandbox]
       pulsar machine job <name> [--name <job>] [--dir <folder>] [--notify <session>] -- <command>...
       pulsar machine fetch <name> <session> [--dir <folder>]
       pulsar machine exec <name> -- agent <args> | job wait|log|list|stop <args>
       pulsar machine shell <name> [--dir <folder>]
       pulsar machine discover | announce [on|off]
       pulsar machine --no-connect ...: only over a connection that is already open";

// The jq programs, as the bash wrote them, character for character.
const JQ_LIST: &str = r#"split("\n") | map(select(length > 0) | split("\t") | {name: .[0], target: .[1]})"#;
const JQ_CHECK_ROW: &str = r#"{name: $n, target: $t, reachable: true, release: $m.release, version: $m.version,
                          variant: $m.variant, gpu: ($m.host.gpu // null),
                          agents: [$a[]? | select(.state == "installed" or .state == "native") | .name]}"#;
const JQ_CHECK_DOWN: &str = r#"{name: $n, target: $t, reachable: false, error: $e}"#;
const JQ_CHECK_TEXT: &str = r#"if .reachable
                then "\(.name)\t\(.target)\tPulsar \(.release // "?") (\(.version // "?"))\t\(.agents | join(" "))"
                else "\(.name)\t\(.target)\tunreachable: \(.error)" end"#;
const JQ_SESSIONS_KEEP: &str = r#"if type == "array" then map(select(type == "object" and (.name | type) == "string")) else error("not a list") end"#;
const JQ_SESSIONS_OK: &str = r#".machines += [{name: $n, ok: true}] | .sessions += [$s[0][] | .machine = $n]"#;
const JQ_SESSIONS_DOWN: &str = r#".machines += [{name: $n, ok: false, why: $w, error: $e}]"#;
const JQ_SESSIONS_TEXT: &str = r#"(.machines[] | select(.ok | not) | "\(.name): unreachable (\(.error))"),
                   (.sessions[] | "\(.machine)\t\(.name)\t\(.agent // "-")\t\(.state)\t\(.dir // "-")")"#;
const JQ_ANNOUNCE: &str = r#"{announce: $s}"#;
const JQ_ADDED: &str = r#"split("\n") | map(select(length > 0))"#;
const JQ_DISCOVER: &str = r#"
                split("\n") | map(select(length > 0) | split(";")
                  | {proto: .[2], address: .[7], mdns: .[6], txt: ((.[9] // "") | reduce (scan("\"([^\"]*)\"")[0] | capture("(?<k>[^=]+)=(?<v>.*)")) as $kv ({}; .[$kv.k] = $kv.v))})
                | group_by(.mdns)
                | map((map(select(.proto == "IPv4")) + .)[0])
                | map(select(((.txt.user // "") | test("^([a-z_][a-z0-9_-]*)?$"))
                             and ((.txt.host // "x") | ascii_downcase | test("^[a-z0-9][a-z0-9-]*$"))
                             and (.mdns | test("^[A-Za-z0-9][A-Za-z0-9-]*\\.local$"))))
                | map({name: (.mdns | sub("\\.local$"; "") | ascii_downcase),
                       mdns: .mdns, address: .address, user: (.txt.user // null),
                       release: ((.txt.release // null) | if type == "string" and test("^[0-9][0-9.]*$|^dev$") then . else null end), ssh: (.txt.ssh == "on")}
                      | . + {target: ((if .user then .user + "@" else "" end) + .mdns),
                             self: (.name == $me)}
                      | . + {added: (([.target, .mdns, .address, .name, ((.user // "") + "@" + .address)] - ([.target, .mdns, .address, .name, ((.user // "") + "@" + .address)] - $added)) | length > 0)})
                | sort_by(.name)"#;
const JQ_DISCOVER_TEXT: &str = r#".[] | "\(.name)\t\(.target)\tPulsar \(.release // "?")\(if .self then "\t(this machine)" elif .added then "\tadded" else "\tpulsar machine add \(.name) \(.target)" end)""#;

/// What the shell over there runs: a login shell in the folder asked for,
/// else its home.
const SHELL_THERE: &str = r#"{ [ -n "$1" ] && cd "$1" 2>/dev/null; } || cd; exec "${SHELL:-/bin/bash}" -l"#;

// ---------------------------------------------------------------------------
// Where a command's output goes: the bash's redirections and $(...)
// ---------------------------------------------------------------------------

#[derive(Clone)]
enum Dest {
    Inherit,
    Null,
    Fd(Arc<OwnedFd>),
}

impl Dest {
    fn stdio(&self) -> Stdio {
        match self {
            Dest::Inherit => Stdio::inherit(),
            Dest::Null => Stdio::null(),
            Dest::Fd(f) => f.try_clone().map(Stdio::from).unwrap_or_else(|_| Stdio::null()),
        }
    }
}

/// A command's stdin, stdout and stderr, as a redirection set them.
#[derive(Clone)]
struct Io {
    stdin_null: bool,
    out: Dest,
    err: Dest,
}

impl Io {
    fn inherit() -> Io {
        Io { stdin_null: false, out: Dest::Inherit, err: Dest::Inherit }
    }

    /// stdout to /dev/null (`>/dev/null`)
    fn quiet_out() -> Io {
        Io { stdin_null: false, out: Dest::Null, err: Dest::Inherit }
    }

    /// `printf ... >&2`, wherever stderr goes
    fn say(&self, s: &str) {
        match &self.err {
            Dest::Inherit => {
                common::flush();
                eprint!("{s}");
            }
            Dest::Null => {}
            Dest::Fd(f) => {
                if let Ok(c) = f.try_clone() {
                    let _ = std::fs::File::from(c).write_all(s.as_bytes());
                }
            }
        }
    }

    fn apply(&self, c: &mut Command) {
        if self.stdin_null {
            c.stdin(Stdio::null());
        }
        c.stdout(self.out.stdio());
        c.stderr(self.err.stdio());
    }

    /// Runs the command with these; its status, or bash's words for one
    /// that couldn't start, on this stderr.
    fn run(&self, c: &mut Command) -> i32 {
        self.apply(c);
        common::flush();
        match c.status() {
            Ok(st) => run::code(st),
            Err(e) => {
                let (msg, st) = run::not_started_words(c.get_program(), &e);
                self.say(&format!("pulsar: {}: {msg}\n", c.get_program().to_string_lossy()));
                st
            }
        }
    }
}

/// stderr in a command substitution: `2>&1`, `2>/dev/null` or as it is.
#[derive(Clone, Copy, PartialEq)]
enum Err2 {
    Merge,
    Null,
    Inherit,
}

/// `$(...)` around what `f` runs: its status, and what it printed (with
/// stderr too for Err2::Merge), trailing newlines gone.
fn capture(err: Err2, f: impl FnOnce(&Io) -> i32) -> (i32, String) {
    let mut fds = [0; 2];
    if unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) } != 0 {
        eprintln!("pulsar: cannot make pipe for command substitution: {}", common::strerror(&std::io::Error::last_os_error()));
        exit(1);
    }
    let r = unsafe { OwnedFd::from_raw_fd(fds[0]) };
    let w = Arc::new(unsafe { OwnedFd::from_raw_fd(fds[1]) });
    // read as it comes: a full pipe would stop the command
    let reader = std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = std::fs::File::from(r).read_to_end(&mut v);
        v
    });
    let io = Io {
        stdin_null: false,
        out: Dest::Fd(w.clone()),
        err: match err {
            Err2::Merge => Dest::Fd(w.clone()),
            Err2::Null => Dest::Null,
            Err2::Inherit => Dest::Inherit,
        },
    };
    drop(w);
    let st = f(&io);
    drop(io);
    let out = reader.join().unwrap_or_default();
    (st, run::subst_text(&out))
}

/// `$(prog args...)`, stderr as it is
fn sub(prog: &str, args: &[&str]) -> (i32, String) {
    run::subst(Command::new(prog).args(args), None, false)
}

/// `$(prog args... 2>/dev/null)`
fn sub_q(prog: &str, args: &[&str]) -> (i32, String) {
    run::subst(Command::new(prog).args(args), None, true)
}

/// The part of a command substitution's text after its last line break
/// (`${v##*$'\n'}`).
fn last_line(s: &str) -> &str {
    s.rsplit('\n').next().unwrap_or(s)
}

/// `[!set]` over each character: whether any falls outside `ok`.
fn any_outside(s: &str, ok: impl Fn(char) -> bool) -> bool {
    s.chars().any(|c| !ok(c))
}

fn name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-'
}

extern "C" {
    // the C library's, which bash's [[:space:]] asks
    fn iswspace(wc: u32) -> libc::c_int;
}

/// bash's [[:space:]] for one character, as the locale has it
fn is_space(c: char) -> bool {
    unsafe { iswspace(c as u32) != 0 }
}

/// `$PWD`: the environment's when it names this folder, as bash keeps it,
/// else the folder's real path.
fn pwd() -> String {
    use std::os::unix::fs::MetadataExt;
    let p = common::env_str("PWD");
    if p.starts_with('/') {
        if let (Ok(a), Ok(b)) = (std::fs::metadata(&p), std::fs::metadata(".")) {
            if a.dev() == b.dev() && a.ino() == b.ino() {
                return p;
            }
        }
    }
    std::env::current_dir().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default()
}

/// The die() message on stderr, for a die inside a command substitution:
/// that subshell ends, the command goes on.
fn say_die(msg: &str) {
    common::flush();
    let c = common::colors();
    eprint!("{}pulsar:{} {}\n", c.fail, c.reset, msg);
}

/// set -e: a command that failed outside a test ends the run with its status.
fn errexit(st: i32) {
    common::errexit(st)
}

// ---------------------------------------------------------------------------
// Machines and their connections
// ---------------------------------------------------------------------------

struct M {
    json: bool,
    /// false: --no-connect
    connect: bool,
    machines: String,
    remote: String,
}

fn machines_file() -> String {
    let cfg = common::env_str("XDG_CONFIG_HOME");
    let cfg = if cfg.is_empty() { format!("{}/.config", common::home()) } else { cfg };
    common::env_or("PULSAR_MACHINES", &format!("{cfg}/pulsar/machines"))
}

fn ssh_prog() -> String {
    common::env_or("PULSAR_SSH", "ssh")
}

impl M {
    /// machine_target <name>: its ssh target, from MACHINES
    fn target(&self, n: &str) -> Option<String> {
        if !common::readable(&self.machines) {
            return None;
        }
        let (st, t) = sub("awk", &["-F\t", "-v", &format!("n={n}"), "$1 == n { print $2; f = 1; exit } END { exit !f }", &self.machines]);
        (st == 0).then_some(t)
    }

    /// `t=$(machine_target "$n") || die "no machine called ..."`
    fn target_or_die(&self, n: &str) -> String {
        self.target(n).unwrap_or_else(|| die(&format!("no machine called {n} (pulsar machine list)")))
    }

    /// machine_names: the names, as `cut -f1` prints them
    fn names_text(&self) -> String {
        if !common::readable(&self.machines) {
            return String::new();
        }
        sub("cut", &["-f1", &self.machines]).1
    }

    /// `while IFS= read -r n; do ... done < <(machine_names)`: each whole line
    fn names_lines(&self) -> Vec<String> {
        if !common::readable(&self.machines) {
            return Vec::new();
        }
        let (_, b) = run::capture(Command::new("cut").args(["-f1", &self.machines]), None, false);
        let t = String::from_utf8_lossy(&b).into_owned();
        let mut v = Vec::new();
        for l in t.split_inclusive('\n') {
            match l.strip_suffix('\n') {
                Some(l) => v.push(l.replace('\0', "")),
                // read's last line, with no line break after it, ends the loop
                None => break,
            }
        }
        v
    }
}

/// SSH_OPTS, for every call. The connection's socket lets whoever opens it
/// run commands there, so it is only ever in the user's own runtime folder
/// (which a sandbox doesn't see); with none, nothing is shared. The
/// keepalive is what ends a connection that died in sleep: 45 s, then
/// calls stop hanging.
fn ssh_opts() -> Vec<String> {
    let mut base = common::env_str("XDG_RUNTIME_DIR");
    if base.is_empty() {
        base = format!("/run/user/{}", sub("id", &["-u"]).1);
    }
    let d = format!("{base}/pulsar");
    let mut o: Vec<String> =
        ["-o", "BatchMode=yes", "-o", "ConnectTimeout=5", "-o", "ServerAliveInterval=15"].iter().map(|s| s.to_string()).collect();
    // (umask 077; mkdir -p "$d") 2>/dev/null
    let mut mk = Command::new("mkdir");
    mk.args(["-p", &d]);
    unsafe {
        mk.pre_exec(|| {
            libc::umask(0o077);
            Ok(())
        });
    }
    if run::status_quiet(&mut mk) == 0 {
        o.extend(["-o".into(), "ControlMaster=auto".into(), "-o".into(), format!("ControlPath={d}/ssh-%C"), "-o".into(), "ControlPersist=yes".into()]);
    } else {
        o.extend(["-o".into(), "ControlPath=none".into()]);
    }
    o
}

/// Only an open connection, never a new one that could put a key prompt on
/// screen: ssh takes the first of each option, so these go in front.
fn no_connect_opts(o: Vec<String>) -> Vec<String> {
    let mut v: Vec<String> = ["-o", "ControlMaster=no", "-o", "IdentityAgent=none", "-o", "PubkeyAuthentication=no"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    v.extend(o);
    v
}

/// machine_open <target>: whether its connection is open (never makes one)
fn machine_open(t: &str) -> bool {
    let mut c = Command::new(ssh_prog());
    c.args(ssh_opts()).args(["-O", "check", t]).stdin(Stdio::null());
    run::status_quiet(common::silent(&mut c)) == 0
}

impl M {
    /// machine_close <target>: its connection ends, unless a machine still has that target
    fn close(&self, t: &str) {
        if common::readable(&self.machines) {
            let mut c = Command::new("awk");
            c.args(["-F\t", "-v", &format!("t={t}"), "$2 == t { f = 1 } END { exit !f }", &self.machines]);
            if run::status(&mut c) == 0 {
                return;
            }
        }
        let mut c = Command::new(ssh_prog());
        c.args(ssh_opts()).args(["-O", "exit", t]).stdin(Stdio::null());
        run::status_quiet(common::silent(&mut c));
    }
}

/// mssh [-t] <target> <word>...: the words run on the other side as
/// written (each quoted for its shell). `connect` false is --no-connect.
fn mssh(tty: bool, t: &str, words: &[OsString], connect: bool, io: &Io) -> i32 {
    let mut opts = ssh_opts();
    if !connect {
        if !machine_open(t) {
            io.say(&format!("no open connection to {t}\n"));
            return 255;
        }
        // ssh makes a connection of its own when the shared one ends after
        // that check, or has no room for another session (sshd's
        // MaxSessions): that one gets no key, so it can't ask for one.
        opts = no_connect_opts(opts);
    }
    let mut line: Vec<u8> = Vec::new();
    for w in words {
        line.push(b' ');
        line.extend(printf_q(w.as_bytes()));
    }
    // That line is bash's own quoting ($'...' for a line break or an é),
    // and the login shell over there may be fish or dash, which read it
    // otherwise. So it goes as base64 (letters, digits, + / =: the same to
    // every shell) and bash runs it there.
    let line = line.strip_prefix(b" ").unwrap_or(&line).to_vec();
    let (_, b64) = run::subst(Command::new("base64").arg("-w0"), Some(&line), false);
    let mut c = Command::new(ssh_prog());
    c.args(&opts);
    if tty {
        c.arg("-t");
    }
    c.arg(t).arg("--").arg(format!("bash -c \"$(printf %s {b64} | base64 -d)\""));
    let st = io.run(&mut c);
    if st == 255 && !connect && machine_open(t) {
        io.say(&format!(
            "the connection to {t} is full: close a terminal or shell on it to open another (sshd allows 10 unless its MaxSessions says more)\n"
        ));
    }
    st
}

/// git over the same shared connection as mssh
fn machine_git(args: &[&str], connect: bool, io: &Io) -> i32 {
    let mut opts = ssh_opts();
    // --no-connect holds for git too: only an open connection, never a new
    // one that could put a key prompt on screen
    if !connect {
        opts = no_connect_opts(opts);
    }
    let mut sshc = ssh_prog().into_bytes();
    sshc.push(b' ');
    for o in &opts {
        sshc.extend(printf_q(o.as_bytes()));
        sshc.push(b' ');
    }
    let mut c = Command::new("git");
    c.args(args).env("GIT_SSH_COMMAND", OsStr::from_bytes(&sshc));
    io.run(&mut c)
}

fn os(v: &[&str]) -> Vec<OsString> {
    v.iter().map(OsString::from).collect()
}

// ---------------------------------------------------------------------------
// git on a project's files from the host (git.sh)
// ---------------------------------------------------------------------------

const UGIT_SAFE: &[&str] = &[
    "-c", "core.fsmonitor=false", "-c", "core.hooksPath=/dev/null", "-c", "diff.external=", "-c", "diff.ignoreSubmodules=all",
    "-c", "submodule.recurse=false", "-c", "status.submoduleSummary=false", "-c", "protocol.allow=never",
    "-c", "core.sshCommand=false", "-c", "credential.helper=", "-c", "core.askPass=false",
];

/// `$(head -n 1 file)`
fn head1(f: &str) -> String {
    sub("head", &["-n", "1", f]).1
}

/// worktree_dirs <wt>: (common git directory, its own git directory), when
/// wt is a linked worktree, wherever it is. Read from the files, not by
/// asking git, and every link checked both ways: a worktree whose pointers
/// have been bent is not one.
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
    let (st, g) = sub_q("realpath", &["-e", &gd]);
    if st != 0 {
        return None;
    }
    let gd = g;
    if !(common::is_file(&format!("{gd}/commondir")) && common::is_file(&format!("{gd}/gitdir"))) {
        return None;
    }
    let mut common = head1(&format!("{gd}/commondir"));
    if !common.starts_with('/') {
        common = format!("{gd}/{common}");
    }
    let (st, c) = sub_q("realpath", &["-e", &common]);
    if st != 0 {
        return None;
    }
    let common = c;
    if sub("basename", &[&common]).1 != ".git" || sub("dirname", &[&gd]).1 != format!("{common}/worktrees") {
        return None;
    }
    let back = head1(&format!("{gd}/gitdir"));
    if sub("realpath", &["-m", &back]).1 != dotgit {
        return None;
    }
    let main = sub("dirname", &[&common]).1;
    let mg = format!("{main}/.git");
    if !(common::is_dir(&mg) && !common::is_link(&mg)) {
        return None;
    }
    Some((common, gd))
}

/// ugit_dirs <top>: (UGIT_DIR, UGIT_COMMON), the repository named from the
/// files, not by git's search.
fn ugit_dirs(top: &str) -> Option<(String, String)> {
    let dotgit = format!("{top}/.git");
    if common::is_dir(&dotgit) && !common::is_link(&dotgit) {
        return Some((dotgit.clone(), dotgit));
    }
    if let Some((common, gd)) = worktree_dirs(top) {
        // a linked worktree, inside its main checkout or not
        return Some((gd, common));
    }
    if common::is_file(&dotgit) && !common::is_link(&dotgit) {
        // a submodule's or --separate-git-dir's: that folder, alone
        let line = head1(&dotgit);
        let mut gd = line.strip_prefix("gitdir: ")?.to_string();
        if !gd.starts_with('/') {
            gd = format!("{top}/{gd}");
        }
        let (st, g) = sub_q("realpath", &["-e", &gd]);
        if st != 0 || !common::is_dir(&g) {
            return None;
        }
        return Some((g.clone(), g));
    }
    None
}

/// ugit <top> <git args>: git on a project's files from the host, while an
/// agent can write them; nothing it would take from the repository's own
/// files runs a command. None, with git's words on `io`'s stderr, when
/// <top> isn't a repository (status 128).
fn ugit(top: &str, args: &[&str], index: Option<&str>, io: &Io) -> Option<Command> {
    let Some((d, common)) = ugit_dirs(top) else {
        io.say(&format!("fatal: not a git repository: {top}\n"));
        return None;
    };
    let mut c = Command::new("git");
    if let Some(i) = index {
        c.env("GIT_INDEX_FILE", i);
    }
    c.env("GIT_DIR", d).env("GIT_COMMON_DIR", common).env("GIT_WORK_TREE", top);
    c.arg("-C").arg(top).args(UGIT_SAFE).args(args);
    Some(c)
}

/// `$(ugit top args...)`, stderr as `err` says
fn ugit_sub(top: &str, args: &[&str], index: Option<&str>, err: Err2) -> (i32, String) {
    capture(err, |io| match ugit(top, args, index, io) {
        Some(mut c) => io.run(&mut c),
        None => 128,
    })
}

/// undo_top <dir>: the top of the repository a folder is in, by git's own
/// search, with ugit's options; runs nothing
fn undo_top(dir: &str) -> (i32, String) {
    let mut a = vec!["-C", dir];
    a.extend(UGIT_SAFE);
    a.extend(["rev-parse", "--show-toplevel"]);
    sub_q("git", &a)
}

/// Where the bash CLI's parts are (safe_fs.py among them): beside the bash
/// the front hands to, else the image's folder, as cli/pulsar finds them.
fn pulsar_lib() -> String {
    let sh = front::bash_cli();
    if let Ok(p) = std::fs::canonicalize(&sh) {
        let lib = format!("{}/lib", common::dirname(&p.to_string_lossy()));
        if common::is_dir(&lib) {
            return lib;
        }
    }
    "/usr/lib/pulsar/cli".into()
}

/// The commit that is a folder's work as it stands: HEAD, plus one commit
/// on top with what isn't committed (new files too, not ignored ones), made
/// in a scratch index so the user's own index and checkout are left as they
/// were. Through ugit: an agent can be writing the folder. TOP is the
/// repository, when a session's record names it; else the folder's. Its
/// status and what it printed, as `$(wip_commit ...)` has them.
fn wip_commit(dir: &str, msg: &str, top: &str) -> (i32, String) {
    let mut top = top.to_string();
    if top.is_empty() {
        let (st, t) = undo_top(dir);
        if st != 0 {
            return (1, String::new());
        }
        top = t;
    }
    let (st, head) = ugit_sub(&top, &["rev-parse", "--verify", "-q", "HEAD"], None, Err2::Inherit);
    if st != 0 {
        return (1, String::new());
    }
    let (st, idx) = sub("mktemp", &[]);
    if st != 0 {
        return (1, String::new());
    }
    let rm_idx = || {
        run::status(Command::new("rm").args(["-f", &idx]));
    };
    // a checkout with no index (clone --no-checkout): one read from HEAD,
    // not an empty file, which git refuses
    let (_, index) = ugit_sub(&top, &["rev-parse", "--path-format=absolute", "--git-path", "index"], None, Err2::Inherit);
    let lib = pulsar_lib();
    let copied = run::status_quiet(Command::new("python3").args(["-I", &format!("{lib}/safe_fs.py"), "copy", &index, &idx])) == 0;
    if !copied {
        let io = Io::inherit();
        let read = match ugit(&top, &["read-tree", &head], Some(&idx), &io) {
            Some(mut c) => io.run(&mut c),
            None => 128,
        };
        if read != 0 {
            rm_idx();
            return (1, String::new());
        }
    }
    let quiet = Io { stdin_null: false, out: Dest::Inherit, err: Dest::Null };
    let added = match ugit(&top, &["add", "-A", ":/"], Some(&idx), &quiet) {
        Some(mut c) => quiet.run(&mut c),
        None => 128,
    };
    if added != 0 {
        rm_idx();
        return (1, String::new());
    }
    let (st, tree) = ugit_sub(&top, &["write-tree"], Some(&idx), Err2::Inherit);
    if st != 0 {
        rm_idx();
        return (1, String::new());
    }
    rm_idx();
    let (_, htree) = ugit_sub(&top, &["rev-parse", &format!("{head}^{{tree}}")], None, Err2::Inherit);
    if tree == htree {
        return (0, head);
    }
    let name = format!("user.name={}", common::env_or("GIT_AUTHOR_NAME", "Pulsar"));
    let email = format!("user.email={}", common::env_or("GIT_AUTHOR_EMAIL", "pulsar@localhost"));
    ugit_sub(&top, &["-c", &name, "-c", &email, "commit-tree", &tree, "-p", &head, "-m", msg], None, Err2::Inherit)
}

/// The project a folder is in: its main checkout (a worktree's too), under
/// $HOME. Err when it isn't, the reason said as die says it.
fn handoff_project(dir: &str) -> Result<String, ()> {
    // host-git: reads a path, runs nothing
    let (st, common) = sub_q("git", &["-C", dir, "rev-parse", "--path-format=absolute", "--git-common-dir"]);
    if st != 0 {
        say_die(&format!("{dir} is not in a git repository: work goes to another machine by git"));
        return Err(());
    }
    if sub("basename", &[&common]).1 != ".git" {
        say_die(&format!("{common} is a bare repository"));
        return Err(());
    }
    let (st, main) = sub("dirname", &[&common]);
    if st != 0 {
        return Err(());
    }
    let h = common::home();
    if !format!("{main}/").starts_with(&format!("{h}/")) {
        say_die(&format!("{main} is not under your home, where the other machine would put it too"));
        return Err(());
    }
    Ok(main)
}

/// `main=$(handoff_project "$dir")` where set -e ends the run on its failure
fn handoff_project_or_exit(dir: &str) -> String {
    handoff_project(dir).unwrap_or_else(|_| exit(1))
}

/// a name for a new session or job from words: the first few, as a slug, and the time
fn handoff_name(words: &[u8]) -> String {
    let (_, w) = run::pipeline(
        vec![
            Stage::new("tr", &["[:upper:]", "[:lower:]"]),
            Stage::new("tr", &["-c", "a-z0-9", " "]),
            Stage::new("awk", &["{ for (i = 1; i <= NF && i <= 3; i++) printf \"%s%s\", (i > 1 ? \"-\" : \"\"), $i }"]),
        ],
        Input::Bytes(words.to_vec()),
        Output::Capture,
    );
    let w = run::subst_text(&w);
    let (_, t) = sub("date", &["+%H%M"]);
    format!("{}-{}", if w.is_empty() { "work" } else { &w }, t)
}

/// What machine_send leaves: the project there, its path under home (the
/// same on both), the commit, the target.
struct Sent {
    path: String,
    rel: String,
    commit: String,
    target: String,
}

impl M {
    /// machine_send <machine> <folder> <branch>: the folder's work, as it
    /// stands, onto <branch> in the same project (by its path under your
    /// home) on that machine, which makes the project there if it has none.
    fn send(&self, m: &str, dir: &str, branch: &str) -> Sent {
        let t = self.target_or_die(m);
        let main = handoff_project_or_exit(dir);
        let h = common::home();
        let rel = main.strip_prefix(&format!("{h}/")).unwrap_or(&main).to_string();
        let (st, commit) = wip_commit(dir, &format!("Work in progress, handed to {m} by Pulsar"), "");
        if st != 0 {
            die(&format!("{dir} has no commit yet: commit something first"));
        }
        let words = os(&[&self.remote, "machine", "receive", &rel]);
        let (st, there) = capture(Err2::Merge, |io| mssh(false, &t, &words, self.connect, io));
        if st != 0 {
            die(&format!("{m} could not take {rel}: {}", last_line(&there)));
        }
        let there = last_line(&there).to_string();
        if !there.starts_with('/') {
            die(&format!("{m} answered something that isn't a folder: {there}"));
        }
        let (st, out) = capture(Err2::Merge, |io| {
            machine_git(
                &["-C", dir, "push", "--quiet", &format!("{t}:{there}"), &format!("{commit}:refs/heads/{branch}")],
                self.connect,
                io,
            )
        });
        if st != 0 {
            if ["[rejected]", "already exists", "non-fast-forward", "fetch first"].iter().any(|s| out.contains(s)) {
                die(&format!("{m} has a branch {branch} already: pick another --name"));
            }
            die(&format!("could not send the work to {m}: {}", last_line(&out)));
        }
        Sent { path: there, rel, commit, target: t }
    }
}

// ---------------------------------------------------------------------------
// Sessions here (sessions.sh, undo.sh, messages.sh)
// ---------------------------------------------------------------------------

fn agent_sessions_dir() -> String {
    let st = common::env_str("XDG_STATE_HOME");
    let st = if st.is_empty() { format!("{}/.local/state", common::home()) } else { st };
    common::env_or("PULSAR_AGENT_SESSIONS", &format!("{st}/pulsar/agents"))
}

/// session_get <session> <key>: one key of its record, as
/// `while IFS='=' read -r k v` reads it.
fn session_get(s: &str, key: &str) -> Option<String> {
    let f = format!("{}/{s}.session", agent_sessions_dir());
    if !common::readable(&f) {
        return None;
    }
    let data = std::fs::read(&f).ok()?;
    let data: Vec<u8> = data.into_iter().filter(|&b| b != 0).collect();
    let text = String::from_utf8_lossy(&data);
    for l in text.split_inclusive('\n') {
        let Some(l) = l.strip_suffix('\n') else { break };
        let (k, mut v) = match l.split_once('=') {
            Some((k, v)) => (k, v),
            None => (l, ""),
        };
        // read's last name takes the rest of the line, less a trailing
        // "=" when what's left is one field
        if let Some(t) = v.strip_suffix('=') {
            if !t.contains('=') {
                v = t;
            }
        }
        if k == key {
            // printf '%s\n' "$v" in a $(...): trailing line breaks go
            return Some(v.trim_end_matches('\n').to_string());
        }
    }
    None
}

/// session_top <session>: the repository a session started in, from its
/// record, else its folder's
fn session_top(s: &str) -> String {
    if let Some(t) = session_get(s, "top") {
        if !t.is_empty() {
            return if common::is_dir(&t) { t } else { String::new() };
        }
    }
    let Some(d) = session_get(s, "dir") else { return String::new() };
    if !common::is_dir(&d) {
        return String::new();
    }
    undo_top(&d).1
}

/// tmux on the agents' server
fn atmux(args: &[&str]) -> Command {
    let mut c = Command::new("tmux");
    c.args(["-L", &common::env_or("PULSAR_AGENT_TMUX_SOCKET", "pulsar-agents")]);
    let conf = common::env_or("PULSAR_AGENT_TMUX_CONF", "/usr/share/pulsar/agents-tmux.conf");
    if common::readable(&conf) {
        c.args(["-f", &conf]);
    }
    c.args(args);
    c
}

/// `JSON=0 agent_whoami 2>/dev/null`: the agent session this runs in, by
/// its record, else the tmux pane above it; None outside one. Everything
/// it runs has its stderr thrown away, as the whole function had.
fn whoami() -> Option<String> {
    let rec = common::env_str("PULSAR_SESSION_RECORD");
    let mut name = String::new();
    if !rec.is_empty() {
        name = sub_q("basename", &[&rec, ".session"]).1;
    } else if common::have("tmux") {
        let (st, panes) = run::pipeline(
            vec![
                Stage { cmd: atmux(&["list-panes", "-a", "-F", "#{pane_pid} #{session_name}"]), quiet: true },
                Stage::new("awk", &["$2 !~ /~/"]).quiet(),
            ],
            Input::Inherit,
            Output::Capture,
        );
        let panes = if st == 0 { run::subst_text(&panes) } else { String::new() };
        let mut pid = std::os::unix::process::parent_id().to_string();
        while !pid.is_empty() && pid.trim().parse::<i64>().map_or(false, |p| p > 1) {
            let mut input = panes.clone().into_bytes();
            input.push(b'\n');
            name = run::subst(
                Command::new("awk").args(["-v", &format!("p={pid}"), "$1 == p { print $2; exit }"]),
                Some(&input),
                true,
            )
            .1;
            if !name.is_empty() {
                break;
            }
            let (st, p) = sub_q("awk", &["/^PPid:/ { print $2 }", &format!("/proc/{pid}/status")]);
            pid = if st == 0 { p } else { String::new() };
        }
    }
    (!name.is_empty()).then_some(name)
}

// ---------------------------------------------------------------------------
// pulsar machine
// ---------------------------------------------------------------------------

pub fn cmd_machine(line: &Line) -> ! {
    let mut args: Vec<OsString> = line.args.clone();
    let mut connect = true;
    if args.first().map_or(false, |a| a == "--no-connect") {
        connect = false;
        args.remove(0);
    }
    let sub_cmd = args.first().map(|a| a.to_string_lossy().into_owned()).unwrap_or_default();
    let sub_cmd = if sub_cmd.is_empty() { "list".to_string() } else { sub_cmd };
    if !args.is_empty() {
        args.remove(0);
    }
    let a: Vec<String> = args.iter().map(|x| x.to_string_lossy().into_owned()).collect();
    let m = M { json: line.json, connect, machines: machines_file(), remote: common::env_or("PULSAR_REMOTE_CLI", "/usr/bin/pulsar") };
    let st = match sub_cmd.as_str() {
        "-h" | "--help" => {
            out(&format!("{USAGE}\n"));
            0
        }
        "add" => m.add(&a),
        "remove" => m.remove(&a),
        "list" => m.list(&a),
        "check" => m.check(&a),
        "sessions" => m.sessions(&a),
        "run" => m.run(&a, &args),
        "job" => m.job(&a, &args),
        "fetch" => m.fetch(&a),
        "announce" => m.announce(&a),
        "discover" => m.discover(),
        "receive" => m.receive(&a),
        "wait" => m.wait(&a),
        "shell" => m.shell(&a),
        "exec" => m.exec(&a, &args),
        _ => die(USAGE),
    };
    exit(st)
}

impl M {
    fn add(&self, a: &[String]) -> i32 {
        if a.len() != 2 {
            die(USAGE);
        }
        let (n, t) = (&a[0], &a[1]);
        if n == "local" || n.is_empty() {
            die(&format!("'{n}' can't be a machine's name"));
        }
        if any_outside(n, |c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') || n.starts_with('-') {
            die(&format!("a machine's name is lowercase letters, digits and -: '{n}'"));
        }
        if t.starts_with('-') || t.chars().any(is_space) || t.is_empty() {
            die(&format!("not an ssh target: '{t}'"));
        }
        let was = self.target(n).unwrap_or_default();
        let words = os(&[&self.remote, "--version"]);
        let (st, v) = capture(Err2::Merge, |io| mssh(false, t, &words, self.connect, io));
        if st != 0 {
            die(&format!(
                "could not reach Pulsar on {t} over ssh (BatchMode: no prompts; ssh {t} once to accept its key): {}",
                last_line(&v)
            ));
        }
        let dir = sub("dirname", &[&self.machines]).1;
        errexit(run::status(Command::new("mkdir").args(["-p", &dir])));
        let tmp = format!("{}.tmp", self.machines);
        // { [ ! -r M ] || awk ...; printf ...; } > M.tmp && mv M.tmp M
        match std::fs::OpenOptions::new().write(true).create(true).truncate(true).open(&tmp) {
            Ok(mut f) => {
                if common::readable(&self.machines) {
                    let mut c = Command::new("awk");
                    c.args(["-F\t", "-v", &format!("n={n}"), "$1 != n", &self.machines]);
                    if let Ok(o) = f.try_clone() {
                        c.stdout(o);
                    }
                    run::status(&mut c);
                }
                if f.write_all(format!("{n}\t{t}\n").as_bytes()).is_ok() {
                    errexit(run::status(Command::new("mv").args([&tmp, &self.machines])));
                }
            }
            Err(e) => eprintln!("pulsar: {tmp}: {}", common::strerror(&e)),
        }
        if !was.is_empty() {
            self.close(&was);
        }
        out(&format!("added {n} ({t}): {v}\n"));
        0
    }

    fn remove(&self, a: &[String]) -> i32 {
        if a.len() != 1 {
            die(USAGE);
        }
        let n = &a[0];
        let t = self.target_or_die(n);
        let tmp = format!("{}.tmp", self.machines);
        // awk ... > M.tmp && mv M.tmp M
        match std::fs::OpenOptions::new().write(true).create(true).truncate(true).open(&tmp) {
            Ok(f) => {
                let mut c = Command::new("awk");
                c.args(["-F\t", "-v", &format!("n={n}"), "$1 != n", &self.machines]).stdout(f);
                if run::status(&mut c) == 0 {
                    errexit(run::status(Command::new("mv").args([&tmp, &self.machines])));
                }
            }
            Err(e) => eprintln!("pulsar: {tmp}: {}", common::strerror(&e)),
        }
        self.close(&t);
        out(&format!("removed {n}\n"));
        0
    }

    fn list(&self, a: &[String]) -> i32 {
        if !a.is_empty() {
            die(USAGE);
        }
        if self.json {
            let mut stages = Vec::new();
            if common::readable(&self.machines) {
                stages.push(Stage::new("cat", &[&self.machines]));
            }
            stages.push(Stage::new("jq", &["-R", "-s", "-c", JQ_LIST]));
            let input = if stages.len() == 1 { Input::Bytes(Vec::new()) } else { Input::Inherit };
            let (st, _) = run::pipeline(stages, input, Output::Inherit);
            errexit(st);
            return 0;
        }
        if !common::nonempty(&self.machines) {
            out("no machines  (pulsar machine add <name> <ssh target>)\n");
            return 0;
        }
        run::status(Command::new("column").args(["-t", "-s", "\t", &self.machines]))
    }

    /// `for n in ${1:-$(machine_names)}`: split on blanks, and each word a
    /// glob, as an unquoted word is.
    fn check_names(&self, a: &[String]) -> Vec<String> {
        let w = match a.first() {
            Some(x) if !x.is_empty() => x.clone(),
            _ => self.names_text(),
        };
        let mut v = Vec::new();
        for word in w.split([' ', '\t', '\n']).filter(|s| !s.is_empty()) {
            v.extend(glob_word(word));
        }
        v
    }

    fn check(&self, a: &[String]) -> i32 {
        if a.len() > 1 {
            die(USAGE);
        }
        let mut rows: Vec<String> = Vec::new();
        for n in self.check_names(a) {
            let t = self.target_or_die(&n);
            let words = os(&[&self.remote, "manifest", "--json"]);
            let (st, o) = capture(Err2::Merge, |io| mssh(false, &t, &words, self.connect, io));
            let mut good = false;
            if st == 0 {
                let mut input = o.clone().into_bytes();
                input.push(b'\n');
                let mut c = Command::new("jq");
                c.args(["-e", "."]).stdout(Stdio::null());
                good = run::capture(&mut c, Some(&input), true).0 == 0;
            }
            let row = if good {
                let words = os(&[&self.remote, "agent", "list", "--json"]);
                let (st, ag) = capture(Err2::Null, |io| mssh(false, &t, &words, self.connect, io));
                let agents = if st == 0 { ag } else { "[]".into() };
                let (st, r) = sub(
                    "jq",
                    &["-n", "-c", "--arg", "n", &n, "--arg", "t", &t, "--argjson", "m", &o, "--argjson", "a", &agents, JQ_CHECK_ROW],
                );
                errexit(st);
                r
            } else {
                let (st, r) = sub("jq", &["-n", "-c", "--arg", "n", &n, "--arg", "t", &t, "--arg", "e", last_line(&o), JQ_CHECK_DOWN]);
                errexit(st);
                r
            };
            rows.push(row);
        }
        let mut lines = String::new();
        for r in &rows {
            lines.push_str(r);
            lines.push('\n');
        }
        if rows.is_empty() {
            // printf '%s\n' with no words prints one empty line
            lines.push('\n');
        }
        if self.json {
            let (st, _) = run::pipeline(vec![Stage::new("jq", &["-s", "-c", "."])], Input::Bytes(lines.into_bytes()), Output::Inherit);
            errexit(st);
            return 0;
        }
        if rows.is_empty() {
            out("no machines\n");
            return 0;
        }
        let (st, _) = run::pipeline(
            vec![Stage::new("jq", &["-r", JQ_CHECK_TEXT]), Stage::new("column", &["-t", "-s", "\t"])],
            Input::Bytes(lines.into_bytes()),
            Output::Inherit,
        );
        st
    }

    fn sessions(&self, a: &[String]) -> i32 {
        // --hold <name>: no new connection to that one (its key was refused)
        let mut hold = String::from(" ");
        let mut i = 0;
        while i < a.len() {
            match a[i].as_str() {
                "--hold" => {
                    if i + 1 >= a.len() {
                        die(USAGE);
                    }
                    hold.push_str(&a[i + 1]);
                    hold.push(' ');
                    i += 1;
                }
                _ => die(USAGE),
            }
            i += 1;
        }
        // every machine at once; a slow or gone one costs its timeout, not the others'
        let (st, d) = sub("mktemp", &["-d"]);
        errexit(st);
        let mut jobs = Vec::new();
        for n in self.names_lines() {
            if n.is_empty() {
                continue;
            }
            let Some(t) = self.target(&n) else { continue };
            let (d, remote, hold) = (d.clone(), self.remote.clone(), hold.clone());
            let mut connect = self.connect;
            jobs.push(std::thread::spawn(move || {
                // kept only as a list of sessions with names: anything else
                // that machine says is its own problem, not every machine's
                if fnmatch(&format!("* {n} *"), &hold) {
                    connect = false;
                }
                // an open connection is only ever used: were it out of
                // room, ssh would make another and ask for the key
                if machine_open(&t) {
                    connect = false;
                }
                let raw = format!("{d}/{n}.raw");
                let err = format!("{d}/{n}.err");
                let st = match (open_w(&raw), open_w(&err)) {
                    (Some(o), Some(e)) => {
                        // a background job's stdin is /dev/null
                        let io = Io { stdin_null: true, out: Dest::Fd(Arc::new(o.into())), err: Dest::Fd(Arc::new(e.into())) };
                        mssh(false, &t, &os(&[&remote, "agent", "sessions", "--json"]), connect, &io)
                    }
                    _ => 1,
                };
                let mut why = "unreachable";
                if st == 255 {
                    if !connect {
                        why = "closed";
                        if machine_open(&t) {
                            why = "full";
                        }
                    } else if run::status(Command::new("grep").args([
                        "-qE",
                        r"signing failed for .* from agent|Permission denied \(|Too many authentication failures",
                        &err,
                    ])) == 0
                    {
                        why = "refused";
                    }
                }
                let Some(mut w) = open_w(&format!("{d}/{n}.why")) else { return };
                if w.write_all(why.as_bytes()).is_err() {
                    return;
                }
                let outp = format!("{d}/{n}.out");
                let mut kept = false;
                if st == 0 {
                    if let Some(o) = open_w(&outp) {
                        let mut c = Command::new("jq");
                        c.args(["-c", JQ_SESSIONS_KEEP, &raw]).stdout(o);
                        kept = run::status_quiet(&mut c) == 0;
                    }
                }
                if !kept {
                    run::status(Command::new("rm").args(["-f", &outp]));
                }
            }));
        }
        for j in jobs {
            let _ = j.join();
        }
        let mut res = String::from(r#"{"machines": [], "sessions": []}"#);
        for n in self.names_lines() {
            if n.is_empty() {
                continue;
            }
            let outp = format!("{d}/{n}.out");
            let mut input = res.clone().into_bytes();
            input.push(b'\n');
            let (st, r) = if common::is_file(&outp) {
                run::subst(Command::new("jq").args(["-c", "--arg", "n", &n, "--slurpfile", "s", &outp, JQ_SESSIONS_OK]), Some(&input), false)
            } else {
                let e = sub_q("tail", &["-n", "1", &format!("{d}/{n}.err")]).1;
                let w = sub_q("cat", &[&format!("{d}/{n}.why")]).1;
                run::subst(
                    Command::new("jq").args(["-c", "--arg", "n", &n, "--arg", "e", &e, "--arg", "w", &w, JQ_SESSIONS_DOWN]),
                    Some(&input),
                    false,
                )
            };
            errexit(st);
            res = r;
        }
        let tmpdir = common::env_or("TMPDIR", "/tmp");
        if !common::rm_tree(&d, &tmpdir) {
            exit(1);
        }
        if self.json {
            out(&format!("{res}\n"));
            return 0;
        }
        let mut input = res.into_bytes();
        input.push(b'\n');
        let (st, _) = run::pipeline(vec![Stage::new("jq", &["-r", JQ_SESSIONS_TEXT])], Input::Bytes(input), Output::Inherit);
        st
    }

    fn run(&self, a: &[String], raw: &[OsString]) -> i32 {
        // your work to that machine, and an agent on it there in a worktree
        let n = a.first().cloned().unwrap_or_default();
        let agent = a.get(1).cloned().unwrap_or_default();
        if a.len() < 2 {
            die(USAGE);
        }
        let (mut name, mut dir, mut prompt) = (String::new(), pwd(), OsString::new());
        let mut sb: Option<String> = None;
        let mut stage = false;
        let mut i = 2;
        while i < a.len() {
            match a[i].as_str() {
                "--name" | "--dir" | "--prompt" => {
                    if i + 1 >= a.len() {
                        die(USAGE);
                    }
                    match a[i].as_str() {
                        "--name" => name = a[i + 1].clone(),
                        "--dir" => dir = a[i + 1].clone(),
                        _ => prompt = raw[i + 1].clone(),
                    }
                    i += 1;
                }
                "--stage" => stage = true,
                "--sandbox" | "--no-sandbox" => sb = Some(a[i].clone()),
                _ => die(USAGE),
            }
            i += 1;
        }
        if agent.is_empty() || agent.starts_with('-') || any_outside(&agent, |c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') {
            die(USAGE);
        }
        if name.is_empty() {
            let words: Vec<u8> = if !prompt.is_empty() {
                prompt.as_bytes().to_vec()
            } else {
                // $(basename "$(handoff_project "$dir")"): a die in there
                // ends only that substitution
                let p = handoff_project(&dir).unwrap_or_default();
                sub("basename", &[&p]).1.into_bytes()
            };
            name = handoff_name(&words);
        }
        if name.starts_with('-') || any_outside(&name, name_char) {
            die(&format!("a session's name is letters, digits, - and _: '{name}'"));
        }
        let s = self.send(&n, &dir, &name);
        // an agent session asking (it ran this, or its MCP server did): the
        // prompt is its text, not yours, so the new session starts with
        // none and the prompt waits in its inbox for you to put in. Only
        // you, at a terminal, start one on its prompt: anything else that
        // can't say which session it is (no terminal, or --stage, which
        // the MCP server always passes) stages it too.
        let me = whoami().unwrap_or_default();
        let mut pa: Vec<OsString> = Vec::new();
        let mut staged = false;
        if !prompt.is_empty() {
            if me.is_empty() && !stage && unsafe { libc::isatty(0) } == 1 {
                pa = vec!["--prompt".into(), prompt.clone()];
            } else {
                staged = true;
            }
        }
        let mut words = os(&[&self.remote, "agent", "run", &agent, "--tmux", &name, "--new", "--dir", &s.path, "--worktree"]);
        if let Some(x) = &sb {
            words.push(x.into());
        }
        words.extend(pa);
        if mssh(false, &s.target, &words, self.connect, &Io::quiet_out()) != 0 {
            die(&format!("{n} could not start {agent} (pulsar machine exec {n} -- agent sessions)"));
        }
        // host-git: rev-parse of a commit Pulsar made; runs nothing
        let short = sub("git", &["-C", &dir, "rev-parse", "--short", &s.commit]).1;
        out(&format!("{name} is running on {n}, on its branch {name} (your work as of {short})\n"));
        if staged {
            // the message to a session on another machine is agent send's
            // (messages.sh), run again through this CLI
            let mut c = Command::new(front::self_path());
            if self.json {
                c.arg("--json");
            }
            c.args(["agent", "send", &format!("{name}@{n}"), "--from", &me, "--"]).arg(&prompt).stdout(Stdio::null());
            if run::status(&mut c) == 0 {
                out("its first message is staged there, not sent: the user pastes it in from the Agents app\n");
            } else {
                out("its first message could not be staged there; nothing was sent\n");
            }
        }
        out(&format!("Agents shows it as {name}@{n}; pulsar machine fetch {n} {name} brings its branch back\n"));
        0
    }

    fn job(&self, a: &[String], raw: &[OsString]) -> i32 {
        // your work to that machine, and a command run there as a job
        if a.is_empty() {
            die(USAGE);
        }
        let n = a[0].clone();
        let (mut name, mut dir, mut notify) = (String::new(), pwd(), String::new());
        let mut i = 1;
        while i < a.len() {
            match a[i].as_str() {
                "--name" | "--dir" | "--notify" => {
                    if i + 1 >= a.len() {
                        die(USAGE);
                    }
                    let v = a[i + 1].clone();
                    match a[i].as_str() {
                        "--name" => name = v,
                        "--dir" => dir = v,
                        _ => notify = v,
                    }
                    i += 1;
                }
                "--" => {
                    i += 1;
                    break;
                }
                _ => die(USAGE),
            }
            i += 1;
        }
        let cmd: Vec<OsString> = raw[i.min(raw.len())..].to_vec();
        if cmd.is_empty() {
            die(USAGE);
        }
        if any_outside(&notify, name_char) {
            die("--notify is a session's name here");
        }
        if name.is_empty() {
            let b = run::subst(Command::new("basename").arg("--").arg(&cmd[0]), None, false).1;
            name = handoff_name(b.as_bytes());
        }
        if name.starts_with('-') || any_outside(&name, name_char) {
            die(&format!("a job's name is letters, digits, - and _: '{name}'"));
        }
        let branch = format!("job-{name}");
        let s = self.send(&n, &dir, &branch);
        let words = os(&[&self.remote, "machine", "receive", &s.rel, "--checkout", &branch]);
        let (st, wt) = capture(Err2::Merge, |io| mssh(false, &s.target, &words, self.connect, io));
        if st != 0 {
            die(&format!("{n} could not check out the work: {}", last_line(&wt)));
        }
        let wt = last_line(&wt).to_string();
        let mut words = os(&[&self.remote, "job", "run", "--name", &name, "--dir", &wt, "--"]);
        words.extend(cmd);
        if mssh(false, &s.target, &words, self.connect, &Io::quiet_out()) != 0 {
            die(&format!("{n} could not start the job"));
        }
        out(&format!("{name} is running on {n} in {wt}\n"));
        if !notify.is_empty() {
            // here, a job that waits on that one, so how it ends reaches
            // the session here as any job's does; that machine never has
            // to reach this one
            let me = front::self_path();
            let mut c = Command::new(&me);
            c.args(["job", "run", "--name", &format!("{n}-{name}"), "--notify", &notify, "--"])
                .arg(&me)
                .args(["machine", "wait", &n, &name])
                .stdout(Stdio::null());
            if run::status(&mut c) != 0 {
                die(&format!("started, but could not watch it for {notify}"));
            }
            out(&format!("{notify} hears how it ends\n"));
        }
        0
    }

    fn fetch(&self, a: &[String]) -> i32 {
        // a session's branch from that machine, its uncommitted work on
        // top, as <machine>/<session>; your checkout is left alone
        if a.len() < 2 {
            die(USAGE);
        }
        let (n, sname) = (a[0].clone(), a[1].clone());
        let mut dir = pwd();
        let mut i = 2;
        while i < a.len() {
            match a[i].as_str() {
                "--dir" => {
                    if i + 1 >= a.len() {
                        die(USAGE);
                    }
                    dir = a[i + 1].clone();
                    i += 1;
                }
                _ => die(USAGE),
            }
            i += 1;
        }
        if sname.is_empty() || sname.starts_with('-') || any_outside(&sname, name_char) {
            die(USAGE);
        }
        let t = self.target_or_die(&n);
        let main = handoff_project_or_exit(&dir);
        let words = os(&[&self.remote, "machine", "receive", "--snapshot", &sname]);
        let (st, got) = capture(Err2::Merge, |io| mssh(false, &t, &words, self.connect, io));
        if st != 0 {
            die(&format!("{n}: {}", last_line(&got)));
        }
        let got = last_line(&got).to_string();
        let there = got.split('\t').next().unwrap_or("").to_string();
        let r#ref = match got.split_once('\t') {
            Some((_, r)) => r.to_string(),
            None => got.clone(),
        };
        // what came back is a project path and that session's ref, or nothing is fetched
        if !there.starts_with('/') {
            die(&format!("{n} answered something that isn't a folder: {there}"));
        }
        if r#ref != format!("refs/handoff/{sname}") {
            die(&format!("{n} answered something that isn't {sname}'s branch: {}", r#ref));
        }
        // --no-tags: that machine's tags stay there
        let st = machine_git(
            &[
                "-C",
                &main,
                "fetch",
                "--quiet",
                "--no-tags",
                &format!("{t}:{there}"),
                &format!("+{}:refs/remotes/{n}/{sname}", r#ref),
            ],
            self.connect,
            &Io::inherit(),
        );
        if st != 0 {
            die(&format!("could not fetch {sname} from {n}"));
        }
        // host-git: counts commits; runs nothing
        let (st, ahead) = sub_q("git", &["-C", &main, "rev-list", "--count", &format!("HEAD..refs/remotes/{n}/{sname}")]);
        let ahead = if st == 0 { ahead } else { "?".into() };
        out(&format!("fetched {n}/{sname}: {ahead} commit(s) your HEAD does not have\n"));
        out(&format!("see them: git log HEAD..{n}/{sname}   the change: git diff HEAD...{n}/{sname}\n"));
        0
    }

    fn announce(&self, a: &[String]) -> i32 {
        // Off unless you turn it on: a user service that publishes this
        // machine on the local network over mDNS (_pulsar._tcp), with your
        // user name and release, so `machine discover` on your other
        // machines lists it. Nothing is published as root.
        let unit = "pulsar-announce.service";
        let what = match a.first() {
            Some(x) if !x.is_empty() => x.as_str(),
            _ => "status",
        };
        match what {
            "on" => {
                let mut c = Command::new("systemctl");
                c.args(["--user", "enable", "--now", unit]);
                if run::status_quiet(common::silent(&mut c)) != 0 {
                    die(&format!("could not start {unit} (systemctl --user status {unit})"));
                }
                out("other Pulsar machines on this network can find this one now (pulsar machine announce off stops it)\n");
                0
            }
            "off" => {
                let mut c = Command::new("systemctl");
                c.args(["--user", "disable", "--now", unit]);
                run::status_quiet(common::silent(&mut c));
                out("this machine is no longer announced\n");
                0
            }
            "status" => {
                let mut c = Command::new("systemctl");
                c.args(["--user", "is-active", "--quiet", unit]);
                let st = if run::status_quiet(&mut c) == 0 { "on" } else { "off" };
                if self.json {
                    run::status(Command::new("jq").args(["-n", "-c", "--arg", "s", st, JQ_ANNOUNCE]))
                } else {
                    out(&format!("announce {st}\n"));
                    0
                }
            }
            "--run" => {
                // the service's own: publish until stopped
                common::need("avahi-publish");
                let (st, h) = sub_q("hostname", &["-s"]);
                let host = if st == 0 { h } else { "pulsar".into() };
                let mut c = Command::new("systemctl");
                c.args(["is-active", "--quiet", "sshd"]);
                let ssh = if run::status_quiet(&mut c) == 0 { "on" } else { "off" };
                let user = sub("id", &["-un"]).1;
                common::exec(
                    OsStr::new("avahi-publish"),
                    &os(&[
                        "-s",
                        &format!("Pulsar on {host}"),
                        "_pulsar._tcp",
                        "22",
                        &format!("user={user}"),
                        &format!("host={host}"),
                        &format!("release={}", common::version()),
                        &format!("ssh={ssh}"),
                    ]),
                )
            }
            _ => die("usage: pulsar machine announce [on|off|status]"),
        }
    }

    fn discover(&self) -> i32 {
        // Pulsar machines announcing themselves on this network: name,
        // where, whose, and whether it's added here already
        common::need("jq");
        if !common::have("avahi-browse") {
            die("avahi-browse is missing");
        }
        let (st, me) = run::pipeline(
            vec![Stage::new("hostname", &["-s"]).quiet(), Stage::new("tr", &["[:upper:]", "[:lower:]"])],
            Input::Inherit,
            Output::Capture,
        );
        errexit(st);
        let me = run::subst_text(&me);
        let secs = common::env_or("PULSAR_DISCOVER_SECONDS", "4");
        let raw = sub_q("timeout", &[&secs, "avahi-browse", "-rtp", "_pulsar._tcp"]).1;
        let mut stages = Vec::new();
        if common::readable(&self.machines) {
            stages.push(Stage::new("cut", &["-f2", &self.machines]));
        }
        stages.push(Stage::new("jq", &["-R", "-s", "-c", JQ_ADDED]));
        let input = if stages.len() == 1 { Input::Bytes(Vec::new()) } else { Input::Inherit };
        let (st, added) = run::pipeline(stages, input, Output::Capture);
        errexit(st);
        let added = run::subst_text(&added);
        let (st, rows) = run::pipeline(
            vec![
                Stage::new("awk", &["-F;", "$1 == \"=\" { print }"]),
                Stage::new("jq", &["-R", "-s", "-c", "--arg", "me", &me, "--argjson", "added", &added, JQ_DISCOVER]),
            ],
            Input::Bytes(format!("{raw}\n").into_bytes()),
            Output::Capture,
        );
        errexit(st);
        let rows = run::subst_text(&rows);
        if self.json {
            out(&format!("{rows}\n"));
            return 0;
        }
        let n = run::subst(Command::new("jq").arg("length"), Some(format!("{rows}\n").as_bytes()), false).1;
        if n.trim().parse::<i64>().map_or(true, |x| x <= 0) {
            out("no Pulsar machines announcing on this network (pulsar machine announce on, on each)\n");
            return 0;
        }
        let (st, _) = run::pipeline(
            vec![Stage::new("jq", &["-r", JQ_DISCOVER_TEXT]), Stage::new("column", &["-t", "-s", "\t"])],
            Input::Bytes(format!("{rows}\n").into_bytes()),
            Output::Inherit,
        );
        st
    }

    fn receive(&self, a: &[String]) -> i32 {
        // the other side of run, job and fetch: this machine's end
        if a.first().map(String::as_str) == Some("--snapshot") {
            // a session's worktree as it stands, as refs/handoff/<session>
            let sname = a.get(1).cloned().unwrap_or_default();
            if sname.is_empty() || sname.starts_with('-') || any_outside(&sname, name_char) {
                die("usage: pulsar machine receive --snapshot <session>");
            }
            let wd = session_get(&sname, "dir").unwrap_or_else(|| die(&format!("no session called {sname} here")));
            if !common::is_dir(&wd) {
                die(&format!("{sname}'s folder {wd} is gone"));
            }
            let top = session_top(&sname);
            let (st, c) = wip_commit(&wd, &format!("Work in progress in {sname}, fetched by Pulsar"), &top);
            if st != 0 {
                die(&format!("{wd} has no commit"));
            }
            let mn = handoff_project_or_exit(&wd);
            // host-git: writes one ref; runs nothing
            errexit(run::status(Command::new("git").args(["-C", &mn, "update-ref", &format!("refs/handoff/{sname}"), &c])));
            out(&format!("{mn}\trefs/handoff/{sname}\n"));
            return 0;
        }
        let rel = a.first().cloned().unwrap_or_default();
        if rel.is_empty() || rel.starts_with('/') || rel.contains("..") || rel.starts_with('-') {
            die("usage: pulsar machine receive <path under home> [--checkout <branch>]");
        }
        let p = format!("{}/{rel}", common::home());
        if a.get(1).map(String::as_str) == Some("--checkout") {
            let br = a.get(2).cloned().unwrap_or_default();
            if br.is_empty() || br.starts_with('-') || any_outside(&br, name_char) {
                die("--checkout takes a branch");
            }
            // host-git: reads one ref; runs nothing
            let mut c = Command::new("git");
            c.args(["-C", &p, "show-ref", "--verify", "--quiet", &format!("refs/heads/{br}")]);
            if run::status(&mut c) != 0 {
                die(&format!("no branch {br} in {p}"));
            }
            let wt = format!("{p}/.worktrees/{br}");
            if !common::exists(&wt) {
                // host-git: reads a path, runs nothing
                let (st, excl) = sub("git", &["-C", &p, "rev-parse", "--path-format=absolute", "--git-path", "info/exclude"]);
                errexit(st);
                let d = sub("dirname", &[&excl]).1;
                errexit(run::status(Command::new("mkdir").args(["-p", &d])));
                let mut g = Command::new("grep");
                g.args(["-qxF", "/.worktrees/", &excl]);
                if run::status_quiet(&mut g) != 0 {
                    match std::fs::OpenOptions::new().append(true).create(true).open(&excl) {
                        Ok(mut f) => {
                            if f.write_all(b"/.worktrees/\n").is_err() {
                                exit(1);
                            }
                        }
                        Err(e) => {
                            eprintln!("pulsar: {excl}: {}", common::strerror(&e));
                            exit(1);
                        }
                    }
                }
                // host-git: the user's checkout at the user's command, before
                // any agent is there: its post-checkout hook is the user's to run
                let mut c = Command::new("git");
                c.args(["-C", &p, "worktree", "add", "--quiet", &wt, &br]);
                if let Ok(e) = std::io::stderr().as_fd().try_clone_to_owned() {
                    c.stdout(e);
                }
                if run::status(&mut c) != 0 {
                    die(&format!("git could not check out {br}"));
                }
            }
            out(&format!("{wt}\n"));
            return 0;
        }
        if !common::exists(&format!("{p}/.git")) {
            if common::exists(&p) && !sub_q("ls", &["-A", &p]).1.is_empty() {
                die(&format!("{p} is there and isn't a git repository"));
            }
            // host-git: a new, empty folder
            let made = run::status(Command::new("mkdir").args(["-p", &p])) == 0
                && run::status(Command::new("git").args(["-C", &p, "init", "--quiet"])) == 0;
            if !made {
                die(&format!("could not make {p}"));
            }
        }
        out(&format!("{p}\n"));
        0
    }

    fn wait(&self, a: &[String]) -> i32 {
        // a job there, until it ends, through any number of dropped
        // connections (the laptop sleeping, Wi-Fi): only the job's own end
        // is its result; ssh failing (255) is waited out, for a day at most
        let n = a.first().cloned().unwrap_or_default();
        let j = a.get(1).cloned().unwrap_or_default();
        if j.is_empty() || j.starts_with('-') || any_outside(&j, name_char) {
            die("usage: pulsar machine wait <machine> <job>");
        }
        if self.target(&n).is_none() {
            die(&format!("no machine called {n} (pulsar machine list)"));
        }
        let mut tries = 0;
        loop {
            let st = self.exec_job(&n, &os(&["wait", &j]));
            if st != 255 {
                return st;
            }
            tries += 1;
            if tries >= 2880 {
                die(&format!("lost {n} for a day; the job may still be running there (pulsar machine exec {n} -- job list)"));
            }
            errexit(run::status(Command::new("sleep").arg(common::env_or("PULSAR_MACHINE_RETRY", "30"))));
        }
    }

    fn shell(&self, a: &[String]) -> i32 {
        // a login shell there, in a folder: the Agents app's shell panel
        // under a session on that machine
        let n = a.first().cloned().unwrap_or_default();
        let mut dir = String::new();
        let mut i = 1;
        while i < a.len() {
            match a[i].as_str() {
                "--dir" => {
                    if i + 1 >= a.len() {
                        die(USAGE);
                    }
                    dir = a[i + 1].clone();
                    i += 1;
                }
                _ => die(USAGE),
            }
            i += 1;
        }
        let t = self.target_or_die(&n);
        let tty = unsafe { libc::isatty(0) == 1 && libc::isatty(1) == 1 };
        mssh(tty, &t, &os(&["sh", "-c", SHELL_THERE, "sh", &dir]), self.connect, &Io::inherit())
    }

    /// `machine exec <n> -- job <args>`: a job's state from there (wait, the
    /// --notify watcher; log, list, stop)
    fn exec_job(&self, n: &str, args: &[OsString]) -> i32 {
        let t = self.target_or_die(n);
        let mut words = os(&[&self.remote, "job"]);
        if self.json {
            words.push("--json".into());
        }
        words.extend(args.iter().cloned());
        mssh(false, &t, &words, self.connect, &Io::inherit())
    }

    fn exec(&self, a: &[String], raw: &[OsString]) -> i32 {
        let n = a.first().cloned().unwrap_or_default();
        let w = |i: usize| a.get(i).map(String::as_str).unwrap_or("");
        if w(1) == "--" && w(2) == "job" {
            if !matches!(w(3), "wait" | "log" | "list" | "stop") {
                die(USAGE);
            }
            return self.exec_job(&n, &raw[3..]);
        }
        if !(w(1) == "--" && w(2) == "agent") {
            die(USAGE);
        }
        // what the Agents app and messages between machines use there, and
        // nothing that changes the other machine's settings or sandbox
        // (agent sandbox off, run --no-sandbox, disk --delete): for those,
        // pulsar machine shell
        if !matches!(w(3), "sessions" | "attach" | "diff" | "undo" | "inbox" | "stage" | "sizes" | "read" | "usage") {
            die(&format!(
                "machine exec runs the agent commands the Agents app uses there (sessions, attach, diff, undo, inbox, stage, sizes, read, usage); for anything else: pulsar machine shell {n}"
            ));
        }
        let t = self.target_or_die(&n);
        // the app's own view of a session, there as here; with the mouse
        // on, since the app can't drive that machine's tmux to scroll; and
        // the view's tag, by which the app later marks it hidden there
        // (agent sizes --view)
        let mut words: Vec<OsString> = Vec::new();
        if common::env_or("PULSAR_AGENT_VIEW", "0") == "1" {
            words.extend(os(&["env", "PULSAR_AGENT_VIEW=1", "PULSAR_AGENT_VIEW_MOUSE=on"]));
            let tag = common::env_str("PULSAR_AGENT_VIEW_TAG");
            if !tag.is_empty() && !any_outside(&tag, name_char) {
                words.push(format!("PULSAR_AGENT_VIEW_TAG={tag}").into());
            }
        }
        let tty = unsafe { libc::isatty(0) == 1 && libc::isatty(1) == 1 };
        words.push(self.remote.clone().into());
        words.push("agent".into());
        if self.json {
            words.push("--json".into());
        }
        words.extend(raw[3..].iter().cloned());
        mssh(tty, &t, &words, self.connect, &Io::inherit())
    }
}

/// A file opened as `> path` opens it; bash's complaint when it can't be.
fn open_w(p: &str) -> Option<std::fs::File> {
    match std::fs::OpenOptions::new().write(true).create(true).truncate(true).open(p) {
        Ok(f) => Some(f),
        Err(e) => {
            eprintln!("pulsar: {p}: {}", common::strerror(&e));
            None
        }
    }
}

/// `case "$s" in $pattern)`: bash's pattern match, as fnmatch does it
fn fnmatch(pattern: &str, s: &str) -> bool {
    let (Ok(p), Ok(s)) = (std::ffi::CString::new(pattern), std::ffi::CString::new(s)) else { return false };
    unsafe { libc::fnmatch(p.as_ptr(), s.as_ptr(), 0) == 0 }
}

/// An unquoted word's pathname expansion: its matches, sorted as the C
/// library sorts them, or the word itself when nothing matches.
fn glob_word(w: &str) -> Vec<String> {
    if !w.contains(['*', '?', '[']) {
        return vec![w.to_string()];
    }
    let Ok(p) = std::ffi::CString::new(w) else { return vec![w.to_string()] };
    let mut g: libc::glob_t = unsafe { std::mem::zeroed() };
    let r = unsafe { libc::glob(p.as_ptr(), 0, None, &mut g) };
    let mut v = Vec::new();
    if r == 0 {
        for i in 0..g.gl_pathc {
            let s = unsafe { std::ffi::CStr::from_ptr(*g.gl_pathv.add(i)) };
            v.push(s.to_string_lossy().into_owned());
        }
    }
    unsafe { libc::globfree(&mut g) };
    if v.is_empty() {
        v.push(w.to_string());
    }
    v
}
