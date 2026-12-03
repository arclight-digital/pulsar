//! pulsar agent sessions and agent usage: the agents' tmux sessions, live
//! and ended, from their records (AGENT_SESSIONS/<name>.session) and the
//! agents' server (tmux -L pulsar-agents); a session's title, archive, end
//! and forgetting; and what a Claude session's conversation has cost in
//! tokens, read from its own transcript.
//!
//! Every command runs here as the bash ran it: tmux on the agents' server,
//! jq with the same programs, git through ugit (the repository named from
//! its files, nothing it holds run), date, du, awk, sort, md5sum, pgrep,
//! realpath and rm by name, and the files an agent can write read only
//! through cli/lib/safe_fs.py (python3 -I), found as the bash finds its
//! parts: beside the bash CLI (PULSAR_SH), else /usr/lib/pulsar/cli.
//!
//! Where the bash ran a function in a command substitution (`--tidy`'s
//! `$(JSON=1 agent_sessions --forget <name>)`, the usage count, an
//! account), errexit was off there and a die ended only that substitution:
//! those return a failure here instead of ending the program. The `--json`
//! list's loop ran in a pipeline into `jq -s`, a subshell with errexit on:
//! a failed command there ends the loop, jq still prints what it was
//! given, and the program then exits with the status pipefail gives.
//!
//! (Port of cli/lib/sessions.sh's agent_sessions, agent_sessions_tidy,
//! agent_usage, session_usage, session_usage_count, agent_session_json,
//! agent_account, agy_conversation, agy_live_conversation, session_get,
//! session_set, atmux, atmux_running and atmux_end; with alerts.sh's
//! alert_now, agent_quiet and screen_key, undo.sh's session_top, git.sh's
//! ugit, ugit_dirs, worktree_dirs and undo_top, messages.sh's MSG_LOG,
//! MSG_TRASH and msg_trashed, sandbox.sh's SANDBOX_HOMES, and common.sh's
//! safe_fs, file_text, human_age and human_tokens, which they use. The
//! session's start, agent_tmux and agent attach, stay the bash's: they
//! need agent run's sandbox, undo, alerts and messages.)

use crate::common::{self, out};
use crate::run::{self, Input, Output, Stage};
use std::os::unix::fs::MetadataExt;
use std::process::{Command, Stdio};

/// A failure's exit status: a die's 1, or the status of the command that
/// failed under errexit.
type R<T> = Result<T, i32>;

const USAGE: &str = "usage: pulsar agent sessions [--kill|--forget|--archive|--unarchive <name> | --title <name> <text> | --tidy [--days <n>]] [--json]";
const USAGE_USAGE: &str = "usage: pulsar agent usage <session> [--json]";

/// tmux list-sessions' row for each session: name, created, last activity,
/// @pulsar-alert and @pulsar-exited, - for a field with no value (read
/// merges empty tab fields).
const LIVE_FMT: &str = "#{session_name}\t#{session_created}\t#{session_activity}\t#{?@pulsar-alert,#{@pulsar-alert},-}\t#{?#{!=:#{@pulsar-exited},},#{@pulsar-exited},-}";

// jq's programs, as the bash wrote them.
const JQ_CLAUDE_ACCOUNT: &str = ".oauthAccount.emailAddress // empty | strings";
const JQ_CODEX_ACCOUNT: &str = ".tokens.id_token // empty | strings | split(\".\")[1] // empty | gsub(\"-\";\"+\") | gsub(\"_\";\"/\")
                           | . as $s | $s + (\"===\" | .[0:((4 - ($s | length) % 4) % 4)])
                           | @base64d | fromjson | .email // empty | strings";
const JQ_AGY_ACCOUNT: &str = ".active // empty | strings";
const JQ_AGY_CONV: &str = ".[$d] // empty | strings";
const JQ_MODE: &str = "select(.type == \"permission-mode\") | .permissionMode | strings";
const JQ_USAGE_ROWS: &str = "select(.type == \"assistant\" and .message.usage != null and .message.id != null
                  and .message.model != \"<synthetic>\")
           | .message.usage as $u
           | [.message.id, (.isSidechain // false), (.message.model // \"\"), (.timestamp // \"\"),
              ($u.input_tokens // 0), ($u.cache_creation_input_tokens // 0),
              ($u.cache_read_input_tokens // 0), ($u.output_tokens // 0)]";
const JQ_USAGE_SUM: &str = "reduce .[] as $r ({}; .[$r[0]] = (if .[$r[0]] == null or $r[7] > .[$r[0]][7] then $r else .[$r[0]] end))
        | [.[]] as $m
        | if ($m | length) == 0 then null else
          ([$m[] | select(.[1] | not)] | max_by(.[3])) as $last
          | {model: ($last[2] // \"\"),
             requests: ([$m[] | select(.[1] | not)] | length),
             subagent_requests: ([$m[] | select(.[1])] | length),
             context: (if $last then $last[4] + $last[5] + $last[6] else 0 end),
             read: ([$m[] | .[4] + .[5] + .[6]] | add),
             read_cached: ([$m[] | .[6]] | add),
             written: ([$m[] | .[7]] | add)}
            + (if $mode == \"\" then {} else {mode: $mode} end)
          end";
const JQ_STAGED: &str = "fromjson? // empty | select(type == \"object\" and .to == $n and .id) | .id";
const JQ_SESSION: &str = "def num: if . == \"\" then null else tonumber end;
         def str: if . == \"\" then null else . end;
         {name: $name, agent: ($agent | str),
          state: (if $live == \"\" then \"ended\" elif $alert != \"\" then \"waiting\" else \"running\" end),
          waiting_for: ($alert | str),
          started: ($created | num),
          dir: ($dir | str),
          worktree_of: ($repo | str),
          conversation: ($conv | str),
          snapshots: $snaps, usage: $usage,
          archived: ($archived | num), title: ($title | str),
          last_active: ($last | num), project: ($project | str),
          exited: (if $live == \"\" then null else ($exited | num) end),
          sandbox: ($sandbox | str), icon: ($icon | str), account: ($account | str),
          staged: $staged}";
const JQ_FORGOT: &str = "{name: $n, snapshots: $s, worktree: $w, dir: $d, reason: $r, scratch_freed: $f}";
const JQ_TIDY_LINE: &str = "\"forgot \\(.name)\" + (if .worktree == \"kept\" then \"; kept its worktree \\(.dir) (git worktree remove said: \\(.reason))\" else \"\" end)";
/// common.sh's human_tokens: 950, 12k, 273k, 25.1M
const AWK_TOKENS: &str = "{ n = $1 + 0
           if (n < 1000) printf \"%d\\n\", n
           else if (n < 1000000) printf \"%dk\\n\", int(n / 1000 + 0.5)
           else printf \"%.1fM\\n\", n / 1000000 }";

/// git's options for a project's files from the host (git.sh's UGIT_SAFE):
/// nothing the repository's own files name is run.
const UGIT_SAFE: &[&str] = &[
    "-c", "core.fsmonitor=false", "-c", "core.hooksPath=/dev/null", "-c", "diff.external=", "-c",
    "diff.ignoreSubmodules=all", "-c", "submodule.recurse=false", "-c", "status.submoduleSummary=false", "-c",
    "protocol.allow=never", "-c", "core.sshCommand=false", "-c", "credential.helper=", "-c", "core.askPass=false",
];

/// Where a run's output goes, and whether errexit holds. A command
/// substitution's run (`sub`) keeps what it prints, and a failed command
/// does not end it.
struct Cx {
    json: bool,
    sub: bool,
    buf: Vec<u8>,
}

impl Cx {
    fn say(&mut self, s: &str) {
        if self.sub {
            self.buf.extend_from_slice(s.as_bytes());
        } else {
            out(s);
        }
    }

    fn say_bytes(&mut self, b: &[u8]) {
        if self.sub {
            self.buf.extend_from_slice(b);
        } else {
            common::out_bytes(b);
        }
    }

    /// errexit: a statement that failed ends the run with its status.
    fn chk(&self, st: i32) -> R<()> {
        if st != 0 && !self.sub {
            Err(st)
        } else {
            Ok(())
        }
    }
}

/// die's words; the caller ends the run (or the substitution) with 1.
fn fail(msg: &str) -> i32 {
    common::flush();
    let c = common::colors();
    eprint!("{}pulsar:{} {}\n", c.fail, c.reset, msg);
    1
}

fn need_jq() -> R<()> {
    if common::have("jq") {
        Ok(())
    } else {
        Err(fail("required tool not found: jq"))
    }
}

// ---------------------------------------------------------------------------
// Where things are.
// ---------------------------------------------------------------------------

fn sessions_dir() -> String {
    let st = common::env_str("XDG_STATE_HOME");
    let st = if st.is_empty() { format!("{}/.local/state", common::home()) } else { st };
    common::env_or("PULSAR_AGENT_SESSIONS", &format!("{st}/pulsar/agents"))
}

fn record(n: &str) -> String {
    format!("{}/{n}.session", sessions_dir())
}

/// sandbox.sh's SANDBOX_HOMES: the sandbox's own home for each agent.
fn sandbox_homes() -> String {
    let d = common::env_str("XDG_DATA_HOME");
    let d = if d.is_empty() { format!("{}/.local/share", common::home()) } else { d };
    common::env_or("PULSAR_SANDBOX_HOMES", &format!("{d}/pulsar/sandbox"))
}

fn claude_config() -> String {
    common::env_or("CLAUDE_CONFIG_DIR", &format!("{}/.claude", common::home()))
}

/// The bash CLI's parts, as it finds them: beside its own file, else the
/// image's.
fn lib_dir() -> String {
    if let Ok(p) = std::fs::canonicalize(crate::front::bash_cli()) {
        let d = format!("{}/lib", common::dirname(&p.to_string_lossy()));
        if common::is_dir(&d) {
            return d;
        }
    }
    "/usr/lib/pulsar/cli".into()
}

/// `safe_fs <args>`: cli/lib/safe_fs.py, the one way to open a file an
/// agent can write.
fn safe_fs(args: &[&str]) -> Command {
    let mut c = Command::new("python3");
    c.arg("-I").arg(format!("{}/safe_fs.py", lib_dir())).args(args);
    c
}

/// `file_text <file> [<max>] | jq <args>` (file_text: a regular file's
/// contents, read for at most 2 s and 1 MiB, nothing for a link or a
/// FIFO), and jq's stderr thrown away: its output, and pipefail's status.
fn file_text_jq(f: &str, max: Option<&str>, jq: &[&str]) -> (i32, String) {
    let max = max.unwrap_or("1048576");
    let py = format!("{}/safe_fs.py", lib_dir());
    let (s1, text) = run::capture(
        Command::new("timeout").args(["2", "python3", "-I", &py, "cat", "--max", max, "--", f]),
        None,
        true,
    );
    let (s2, o) = run::capture(Command::new("jq").args(jq), Some(&text), true);
    (if s2 != 0 { s2 } else { s1 }, run::subst_text(&o))
}

// ---------------------------------------------------------------------------
// The agents' tmux server.
// ---------------------------------------------------------------------------

fn socket() -> String {
    common::env_or("PULSAR_AGENT_TMUX_SOCKET", "pulsar-agents")
}

/// tmux, on the agents' server. The config only matters when this starts it.
fn atmux(args: &[&str]) -> Command {
    let conf = common::env_or("PULSAR_AGENT_TMUX_CONF", "/usr/share/pulsar/agents-tmux.conf");
    let mut c = Command::new("tmux");
    c.args(["-L", &socket()]);
    if common::readable(&conf) {
        c.args(["-f", &conf]);
    }
    c.args(args);
    c
}

fn atmux_running(n: &str) -> bool {
    run::status_quiet(&mut atmux(&["has-session", "-t", &format!("={n}")])) == 0
}

/// A session and every view of it: a view left behind would keep its
/// windows, and so the agent, running. kill-session's status.
fn atmux_end(n: &str) -> i32 {
    let (_, o) = run::capture(&mut atmux(&["list-sessions", "-F", "#{session_name}"]), None, true);
    let pre = format!("{n}~");
    for v in complete_lines(&o) {
        if v.starts_with(&pre) {
            run::status_quiet(&mut atmux(&["kill-session", "-t", &format!("={v}")]));
        }
    }
    run::status(&mut atmux(&["kill-session", "-t", &format!("={n}")]))
}

/// The lines `while IFS= read -r` reads: each that ends in a newline, NUL
/// bytes dropped.
fn complete_lines(b: &[u8]) -> Vec<String> {
    b.split_inclusive(|&c| c == b'\n')
        .filter_map(|l| l.strip_suffix(b"\n"))
        .map(|l| String::from_utf8_lossy(&l.iter().copied().filter(|&c| c != 0).collect::<Vec<u8>>()).into_owned())
        .collect()
}

/// A session's screen: its size, and a hash of what's on it.
fn screen_key(n: &str) -> Option<String> {
    let t = format!("={n}:");
    let (st, size) = run::subst(
        atmux(&["display", "-p", "-t", &t, "#{pane_width}x#{pane_height}"]).stdin(Stdio::null()),
        None,
        true,
    );
    if st != 0 || size.is_empty() {
        return None;
    }
    // capture-pane | md5sum | cut -c1-16
    let mut cap = atmux(&["capture-pane", "-p", "-t", &t]);
    cap.stdin(Stdio::null()).stderr(Stdio::null());
    let (_, o) = run::pipeline(
        vec![Stage { cmd: cap, quiet: true }, Stage::new("md5sum", &[])],
        Input::Inherit,
        Output::Capture,
    );
    let cut: Vec<String> = String::from_utf8_lossy(&o)
        .split_inclusive('\n')
        .map(|l| {
            let l = l.strip_suffix('\n').unwrap_or(l);
            let b = l.as_bytes();
            String::from_utf8_lossy(&b[..b.len().min(16)]).into_owned()
        })
        .collect();
    Some(format!("{size}:{}", run::subst_text(cut.join("\n").as_bytes())))
}

fn before_colon(s: &str) -> &str {
    s.split(':').next().unwrap_or(s)
}

/// alerts.sh's alert_now: the session's alert as it stands. A Codex or agy
/// one lasts while the screen is the one the turn ended on; a new size only
/// moves that baseline.
fn alert_now(n: &str) -> String {
    let t = format!("={n}:");
    let opt = |o: &str| {
        let (st, v) = run::subst(atmux(&["show-options", "-v", "-t", &t, o]).stdin(Stdio::null()), None, true);
        if st == 0 { v } else { String::new() }
    };
    let a = opt("@pulsar-alert");
    if a.is_empty() {
        return a;
    }
    let k = opt("@pulsar-alert-screen");
    if !k.is_empty() {
        if let Some(now) = screen_key(n) {
            if before_colon(&now) != before_colon(&k) {
                run::status_quiet(
                    atmux(&["set-option", "-t", &t, "@pulsar-alert-screen", &now]).stdin(Stdio::null()),
                );
            } else if now != k {
                return String::new();
            }
        }
    }
    a
}

/// alerts.sh's agent_quiet: a Claude or Codex session not marked waiting
/// whose screen has stood still for PULSAR_QUIET_SECONDS (20) is at its
/// prompt, so it is marked waiting, and says so.
fn agent_quiet(n: &str, agent: &str) -> Option<String> {
    if agent != "claude" && agent != "codex" {
        return None;
    }
    let k = screen_key(n)?;
    let now = date_s();
    let t = format!("={n}:");
    let set = |args: &[&str]| {
        let mut a = vec!["set-option"];
        a.extend_from_slice(args);
        run::status_quiet(atmux(&a).stdin(Stdio::null()))
    };
    let (st, q) = run::subst(atmux(&["show-options", "-qv", "-t", &t, "@pulsar-quiet"]).stdin(Stdio::null()), None, true);
    let q = if st == 0 { q } else { String::new() };
    // ${t#* }: after the first space, if there is one
    let seen = q.split_once(' ').map_or(q.as_str(), |(_, b)| b);
    if seen != k {
        set(&["-t", &t, "@pulsar-quiet", &format!("{now} {k}")]);
        return None;
    }
    let since = q.split(' ').next().unwrap_or(&q);
    let (now_n, since_n) = (bash_int(&now).ok()?, bash_int(since).ok()?);
    let wait: i64 = common::env_or("PULSAR_QUIET_SECONDS", "20").trim().parse().ok()?;
    if now_n.wrapping_sub(since_n) < wait {
        return None;
    }
    set(&["-u", "-t", &t, "@pulsar-quiet"]);
    if agent == "claude" {
        if set(&["-t", &t, "@pulsar-alert", "Stop"]) != 0 {
            return None;
        }
        Some("Stop".into())
    } else {
        if set(&["-t", &t, "@pulsar-alert-screen", &k]) != 0 || set(&["-t", &t, "@pulsar-alert", "Waiting"]) != 0 {
            return None;
        }
        Some("Waiting".into())
    }
}

// ---------------------------------------------------------------------------
// The records.
// ---------------------------------------------------------------------------

/// session_get <session> <key>: one key of its record, as
/// `while IFS='=' read -r k v` reads it.
fn session_get(n: &str, key: &str) -> Option<String> {
    let f = record(n);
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
        // "=" when what's left is one field ("b=" is b, "d==" stays)
        if let Some(t) = v.strip_suffix('=') {
            if !t.contains('=') {
                v = t;
            }
        }
        if k == key {
            return Some(v.to_string());
        }
    }
    None
}

fn get_or(n: &str, key: &str, dflt: &str) -> String {
    session_get(n, key).unwrap_or_else(|| dflt.to_string())
}

/// mktemp's file for a template ending in XXXXXX: 0600, made new.
fn mktemp(dir: &str, prefix: &str) -> R<String> {
    use std::os::unix::fs::OpenOptionsExt;
    const CH: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let mut last = None;
    for _ in 0..100 {
        let suffix: String = random_bytes(6).iter().map(|v| CH[*v as usize % CH.len()] as char).collect();
        let p = format!("{dir}/{prefix}{suffix}");
        match std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&p) {
            Ok(_) => return Ok(p),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                last = Some(e);
                break;
            }
        }
    }
    let e = last.map(|e| common::strerror(&e)).unwrap_or_else(|| "File exists".into());
    eprintln!("mktemp: failed to create file via template '{dir}/{prefix}XXXXXX': {e}");
    Err(1)
}

fn random_bytes(n: usize) -> Vec<u8> {
    let h = common::random_hex(n);
    h.as_bytes()
        .chunks(2)
        .map(|c| u8::from_str_radix(std::str::from_utf8(c).unwrap_or("0"), 16).unwrap_or(0))
        .collect()
}

/// session_set <session> <key> <value>: one line of its record; an empty
/// value takes the key out. The record's time is when the session was
/// last active, so it is kept (touch -r).
fn session_set(n: &str, key: &str, val: &str) -> R<()> {
    let f = record(n);
    if !common::exists(&f) {
        return Err(1);
    }
    let tmp = mktemp(&sessions_dir(), &format!(".{n}."))?;
    // grep -v "^key=" "$f" > "$tmp" || true
    let mut text = Vec::new();
    match std::fs::read(&f) {
        Ok(b) => {
            let pre = format!("{key}=");
            for l in b.split_inclusive(|&c| c == b'\n') {
                let body = l.strip_suffix(b"\n").unwrap_or(l);
                if !body.starts_with(pre.as_bytes()) {
                    text.extend_from_slice(body);
                    text.push(b'\n');
                }
            }
        }
        Err(e) => eprintln!("grep: {f}: {}", common::strerror(&e)),
    }
    if !val.is_empty() {
        text.extend_from_slice(format!("{key}={}\n", val.replace('\n', " ")).as_bytes());
    }
    if let Err(e) = std::fs::write(&tmp, &text) {
        eprintln!("pulsar: {tmp}: {}", common::strerror(&e));
        return Err(1);
    }
    if let Err(e) = copy_times(&f, &tmp) {
        eprintln!("touch: failed to get attributes of '{f}': {}", common::strerror(&e));
        return Err(1);
    }
    if let Err(e) = std::fs::rename(&tmp, &f) {
        eprintln!("mv: cannot move '{tmp}' to '{f}': {}", common::strerror(&e));
        return Err(1);
    }
    Ok(())
}

/// touch -r <from> <to>: its access and modification times.
fn copy_times(from: &str, to: &str) -> std::io::Result<()> {
    let m = std::fs::metadata(from)?;
    let ts = [
        libc::timespec { tv_sec: m.atime() as libc::time_t, tv_nsec: m.atime_nsec() as _ },
        libc::timespec { tv_sec: m.mtime() as libc::time_t, tv_nsec: m.mtime_nsec() as _ },
    ];
    let c = std::ffi::CString::new(to).map_err(|_| std::io::Error::from_raw_os_error(libc::EINVAL))?;
    if unsafe { libc::utimensat(libc::AT_FDCWD, c.as_ptr(), ts.as_ptr(), 0) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// git on a project's files from the host (git.sh, undo.sh).
// ---------------------------------------------------------------------------

/// `$(head -n 1 file)`
fn head1(p: &str) -> String {
    match std::fs::read(p) {
        Ok(b) => {
            let l = b.split(|&c| c == b'\n').next().unwrap_or(&[]);
            run::subst_text(l)
        }
        Err(e) => {
            eprintln!("head: cannot open '{p}' for reading: {}", common::strerror(&e));
            String::new()
        }
    }
}

fn realpath(flag: &str, p: &str, quiet: bool) -> Option<String> {
    let (st, o) = run::subst(Command::new("realpath").args([flag, p]), None, quiet);
    if st == 0 { Some(o) } else { None }
}

/// worktree_dirs <wt>: (common git directory, its own git directory), when
/// wt is a linked worktree, every link checked both ways.
fn worktree_dirs(wt: &str) -> Option<(String, String)> {
    let g = format!("{wt}/.git");
    if !common::is_file(&g) || common::is_link(&g) {
        return None;
    }
    let line = head1(&g);
    let gd = line.strip_prefix("gitdir: ")?;
    let gd = if gd.starts_with('/') { gd.to_string() } else { format!("{wt}/{gd}") };
    let gd = realpath("-e", &gd, true)?;
    if !common::is_file(&format!("{gd}/commondir")) || !common::is_file(&format!("{gd}/gitdir")) {
        return None;
    }
    let common_ = head1(&format!("{gd}/commondir"));
    let common_ = if common_.starts_with('/') { common_ } else { format!("{gd}/{common_}") };
    let common_ = realpath("-e", &common_, true)?;
    if common::basename(&common_) != ".git" || common::dirname(&gd) != format!("{common_}/worktrees") {
        return None;
    }
    let back = head1(&format!("{gd}/gitdir"));
    if realpath("-m", &back, false).unwrap_or_default() != g {
        return None;
    }
    let main = common::dirname(&common_);
    let mg = format!("{main}/.git");
    if !common::is_dir(&mg) || common::is_link(&mg) {
        return None;
    }
    Some((common_, gd))
}

/// ugit_dirs <top>: (its git directory, the common one), found from the
/// files, never by git's search.
fn ugit_dirs(top: &str) -> Option<(String, String)> {
    let g = format!("{top}/.git");
    if common::is_dir(&g) && !common::is_link(&g) {
        return Some((g.clone(), g));
    }
    if let Some((c, gd)) = worktree_dirs(top) {
        return Some((gd, c));
    }
    if common::is_file(&g) && !common::is_link(&g) {
        let line = head1(&g);
        let gd = line.strip_prefix("gitdir: ")?;
        let gd = if gd.starts_with('/') { gd.to_string() } else { format!("{top}/{gd}") };
        let gd = realpath("-e", &gd, true)?;
        if !common::is_dir(&gd) {
            return None;
        }
        return Some((gd.clone(), gd));
    }
    None
}

/// ugit <top> <git args>: git on a project's files while an agent can
/// write them; None (and git's own words) when top holds no repository.
fn ugit(top: &str, args: &[&str]) -> Option<Command> {
    let Some((dir, common_)) = ugit_dirs(top) else {
        common::flush();
        eprintln!("fatal: not a git repository: {top}");
        return None;
    };
    let mut c = Command::new("git");
    c.env("GIT_DIR", dir).env("GIT_COMMON_DIR", common_).env("GIT_WORK_TREE", top);
    c.args(["-C", top]).args(UGIT_SAFE).args(args);
    Some(c)
}

/// undo_top <dir>: the top of the repository a folder is in, by git's own
/// search.
fn undo_top(d: &str) -> Option<String> {
    let mut c = Command::new("git");
    c.args(["-C", d]).args(UGIT_SAFE).args(["rev-parse", "--show-toplevel"]);
    let (st, o) = run::subst(&mut c, None, true);
    if st == 0 { Some(o) } else { None }
}

/// session_top <session>: the repository its snapshots live in, as its
/// start found it, else found from its folder.
fn session_top(n: &str) -> Option<String> {
    if let Some(t) = session_get(n, "top") {
        if !t.is_empty() {
            return if common::is_dir(&t) { Some(t) } else { None };
        }
    }
    let d = session_get(n, "dir")?;
    if !common::is_dir(&d) {
        return None;
    }
    undo_top(&d)
}

// ---------------------------------------------------------------------------
// Small things bash and coreutils did.
// ---------------------------------------------------------------------------

fn date_s() -> String {
    run::subst(Command::new("date").arg("+%s"), None, false).1
}

/// A number as bash's arithmetic reads a constant: decimal, octal with a
/// leading 0; Err with bash's words for one it can't.
fn bash_int(s: &str) -> Result<i64, String> {
    let t = s.trim();
    if t.is_empty() {
        return Ok(0);
    }
    let (neg, d) = match t.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, t.strip_prefix('+').unwrap_or(t)),
    };
    if d.is_empty() || !d.bytes().all(|b| b.is_ascii_digit()) {
        if t.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') && !t.as_bytes()[0].is_ascii_digit() {
            // a name: a shell variable this CLI doesn't set
            return Ok(0);
        }
        return Err(format!("{t}: syntax error: invalid arithmetic operator (error token is \"{t}\")"));
    }
    let (base, digits) = if d.len() > 1 && d.starts_with('0') { (8, &d[1..]) } else { (10, d) };
    let mut v: i64 = 0;
    for b in digits.bytes() {
        let x = (b - b'0') as i64;
        if x >= base {
            return Err(format!("{d}: value too great for base (error token is \"{d}\")"));
        }
        v = v.wrapping_mul(base).wrapping_add(x);
    }
    Ok(if neg { v.wrapping_neg() } else { v })
}

/// An arithmetic error ends the bash run: its words, and 1.
fn arith(s: &str) -> i64 {
    match bash_int(s) {
        Ok(v) => v,
        Err(e) => {
            common::flush();
            eprintln!("pulsar: {e}");
            common::exit(1)
        }
    }
}

/// 75 -> 1m, 7300 -> 2h 1m, 200000 -> 2d 7h
fn human_age(t: i64) -> String {
    if t < 3600 {
        format!("{}m", t / 60)
    } else if t < 86400 {
        format!("{}h {}m", t / 3600, t % 3600 / 60)
    } else {
        format!("{}d {}h", t / 86400, t % 86400 / 3600)
    }
}

/// `jq -r <field> <<<"$u" | human_tokens`
fn tokens(u: &str, field: &str) -> String {
    let (_, o) = run::pipeline(
        vec![Stage::new("jq", &["-r", field]), Stage::new("awk", &[AWK_TOKENS])],
        Input::Bytes(format!("{u}\n").into_bytes()),
        Output::Capture,
    );
    run::subst_text(&o)
}

/// `jq -r <field> <<<"$u"`
fn jq_field(u: &str, field: &str) -> String {
    run::subst(Command::new("jq").args(["-r", field]), Some(format!("{u}\n").as_bytes()), false).1
}

/// bash's printf `%-Ns`: padded to N bytes.
fn pad(s: &str, n: usize) -> String {
    let mut v = s.to_string();
    while v.len() < n {
        v.push(' ');
    }
    v
}

/// `IFS=$'\t' read -r a b c ...` of one line: tabs are IFS whitespace, so
/// runs of them are one separator and the ends are trimmed; the last name
/// takes the rest.
fn read_tab(line: &str, n: usize) -> Vec<String> {
    let mut rest = line.trim_start_matches('\t');
    let mut v = Vec::new();
    for i in 0..n {
        if i + 1 == n {
            v.push(rest.trim_end_matches('\t').to_string());
            break;
        }
        match rest.find('\t') {
            Some(p) => {
                v.push(rest[..p].to_string());
                rest = rest[p..].trim_start_matches('\t');
            }
            None => {
                v.push(rest.to_string());
                rest = "";
            }
        }
    }
    v
}

/// awk's records: lines, the last one without its newline too.
fn records(text: &str) -> Vec<&str> {
    if text.is_empty() {
        return Vec::new();
    }
    let t = text.strip_suffix('\n').unwrap_or(text);
    t.split('\n').collect()
}

/// `awk -F'\t' -v n="$n" '$1 == n' <<<"$live"`
fn rows_of(live: &str, n: &str) -> String {
    let mut v = Vec::new();
    for l in live.split('\n') {
        if l.split('\t').next().unwrap_or("") == n {
            v.push(l.to_string());
        }
    }
    run::subst_text(v.join("\n").as_bytes())
}

/// A glob's matches in a folder, sorted as bash sorts them: `dir/*<suffix>`.
fn glob(dir: &str, suffix: &str) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut v: Vec<String> = rd
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| !n.starts_with('.') && n.ends_with(suffix))
        .map(|n| format!("{dir}/{n}"))
        .collect();
    v.sort_by(|a, b| crate::disk::collate(a, b));
    v
}

/// `basename <path> <suffix>`
fn basename_s(p: &str, suffix: &str) -> String {
    let b = common::basename(p);
    match b.strip_suffix(suffix) {
        Some(s) if !s.is_empty() => s.to_string(),
        _ => b,
    }
}

/// a file's modification time, as bash's -nt compares them
fn mtime(p: &str) -> Option<(i64, i64)> {
    std::fs::metadata(p).ok().map(|m| (m.mtime(), m.mtime_nsec()))
}

/// `[ a -nt b ]`
fn newer(a: &str, b: &str) -> bool {
    match (mtime(a), mtime(b)) {
        (Some(x), Some(y)) => x > y,
        (Some(_), None) => true,
        _ => false,
    }
}

/// `stat -c %s:%Y <file>`; stat's complaint and nothing for one gone.
fn size_time(p: &str) -> Option<String> {
    match std::fs::metadata(p) {
        Ok(m) => Some(format!("{}:{}", m.len(), m.mtime())),
        Err(e) => {
            eprintln!("stat: cannot statx '{p}': {}", common::strerror(&e));
            None
        }
    }
}

/// `[ -f p ] && [ ! -L p ]`
fn plain(p: &str) -> bool {
    common::is_file(p) && !common::is_link(p)
}

unsafe extern "C" {
    fn iswprint(wc: u32) -> libc::c_int;
}

/// `case "$a" in *[![:print:]]*) a="" ;; esac; [ "${#a}" -le 120 ] || a=""`:
/// one line of printable text, in the locale's characters.
fn one_line(a: String) -> String {
    let (ok, len) = if crate::quote::utf8_locale() {
        (a.chars().all(|c| unsafe { iswprint(c as u32) } != 0), a.chars().count())
    } else {
        (a.bytes().all(|b| (0x20..0x7f).contains(&b)), a.len())
    };
    if ok && len <= 120 { a } else { String::new() }
}

// ---------------------------------------------------------------------------
// The agents' own files.
// ---------------------------------------------------------------------------

/// agent_account <agent> <sandbox on|off>: the account the agent signs in
/// with, from its own files in the home it runs with: an email, or
/// nothing. Only who; no token is read out.
fn agent_account(agent: &str, mode: &str) -> String {
    let h = if mode == "on" { format!("{}/{agent}", sandbox_homes()) } else { common::home() };
    let mut a = String::new();
    if common::have("jq") {
        match agent {
            "claude" => a = file_text_jq(&format!("{h}/.claude.json"), Some("4194304"), &["-r", JQ_CLAUDE_ACCOUNT]).1,
            "codex" => {
                let f = if mode == "on" {
                    format!("{h}/.codex/auth.json")
                } else {
                    format!("{}/auth.json", common::env_or("CODEX_HOME", &format!("{h}/.codex")))
                };
                a = file_text_jq(&f, None, &["-r", JQ_CODEX_ACCOUNT]).1
            }
            "agy" => a = file_text_jq(&format!("{h}/.gemini/google_accounts.json"), None, &["-r", JQ_AGY_ACCOUNT]).1,
            _ => {}
        }
    }
    one_line(a)
}

/// agy_conversation <sandbox on|off> <folder>: the conversation agy had
/// last in that folder, from its own cache.
fn agy_conversation(mode: &str, dir: &str) -> Option<String> {
    let f = if mode == "on" {
        format!("{}/agy/.gemini/antigravity-cli/cache/last_conversations.json", sandbox_homes())
    } else {
        format!("{}/.gemini/antigravity-cli/cache/last_conversations.json", common::home())
    };
    if !common::have("jq") {
        return None;
    }
    let (st, c) = file_text_jq(&f, None, &["-r", "--arg", "d", dir, JQ_AGY_CONV]);
    if st != 0 || c.is_empty() || !c.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return None;
    }
    Some(c)
}

/// The conversation a process of agy holds the presence lock of
/// (presence/<id>.lock among its open files), as
/// `find /proc/<p>/fd -maxdepth 1 -lname '*/presence/*.lock' -printf '%l\n' | sed ... | head -n 1`.
fn presence_lock(p: &str) -> Option<String> {
    let rd = std::fs::read_dir(format!("/proc/{p}/fd")).ok()?;
    for e in rd.flatten() {
        let Ok(t) = std::fs::read_link(e.path()) else { continue };
        let t = t.to_string_lossy().into_owned();
        let Some(s) = t.strip_suffix(".lock") else { continue };
        if s.len() < 36 || !s.is_char_boundary(s.len() - 36) {
            continue;
        }
        let (head, id) = s.split_at(s.len() - 36);
        if head.ends_with("/presence/") && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f' | b'-')) {
            return Some(id.to_string());
        }
    }
    None
}

/// agy_live_conversation <session>: the conversation the session's running
/// agy has open: the presence lock it holds names it. The pane's shell,
/// its agy, in a toolbox or sandbox a few levels down.
fn agy_live_conversation(n: &str) -> Option<String> {
    let (st, pp) = run::subst(&mut atmux(&["display", "-p", "-t", &format!("={n}:"), "#{pane_pid}"]), None, true);
    if st != 0 || pp.is_empty() {
        return None;
    }
    let mut todo = vec![pp];
    let mut depth = 0;
    while !todo.is_empty() && depth < 4 {
        let mut kids = Vec::new();
        for p in &todo {
            let comm = std::fs::read(format!("/proc/{p}/comm")).map(|b| run::subst_text(&b)).unwrap_or_default();
            if comm == "agy" {
                if let Some(c) = presence_lock(p) {
                    return Some(c);
                }
            }
            let (_, o) = run::capture(Command::new("pgrep").args(["-P", p]), None, true);
            kids.extend(complete_lines(&o));
            // mapfile keeps a last line without its newline too
            if let Some(last) = o.rsplit(|&c| c == b'\n').next() {
                if !last.is_empty() {
                    kids.push(String::from_utf8_lossy(last).into_owned());
                }
            }
        }
        todo = kids;
        depth += 1;
    }
    None
}

// ---------------------------------------------------------------------------
// agent usage: what a session's conversation has cost in tokens.
// ---------------------------------------------------------------------------

/// session_usage <session>: one JSON object, or None when there is nothing.
fn session_usage(s: &str) -> Option<String> {
    if session_get(s, "agent").as_deref() != Some("claude") {
        return None;
    }
    let id = session_get(s, "id")?;
    if id.is_empty() || !common::have("jq") {
        return None;
    }
    // in the home it runs with: a sandboxed one's, which every sandboxed
    // session can write, is never read for one that isn't
    let c = if session_get(s, "sandbox").as_deref() == Some("on") {
        format!("{}/claude/.claude", sandbox_homes())
    } else {
        claude_config()
    };
    let mut f = String::new();
    let projects = format!("{c}/projects");
    for d in glob(&projects, "") {
        let t = format!("{d}/{id}.jsonl");
        if !plain(&t) {
            continue;
        }
        if f.is_empty() || newer(&t, &f) {
            f = t;
        }
    }
    if f.is_empty() {
        return None;
    }
    // Claude can carry on in another transcript: a newer one in the same
    // folder whose derived-from names this id. Looked for once per state of
    // this file (follow_seen), and remembered as the session's id.
    let mt = size_time(&f).unwrap_or_default();
    let seen = get_or(s, "follow_seen", "");
    if seen != mt {
        let folder = f.rsplit_once('/').map_or(f.as_str(), |(a, _)| a).to_string();
        let mut next = String::new();
        let pat = format!("\"id\":\"{id}\",\"via\":");
        for t2 in glob(&folder, ".jsonl") {
            if !plain(&t2) || !newer(&t2, &f) {
                continue;
            }
            let has = |p: &str| {
                run::status_quiet(Command::new("timeout").args(["5", "grep", "-q", "-F", p, &t2]).stdout(Stdio::null()))
                    == 0
            };
            if has(&pat) && has("\"type\":\"derived-from\"") && (next.is_empty() || newer(&t2, &next)) {
                next = t2.clone();
            }
        }
        if !next.is_empty() {
            let t2 = basename_s(&next, ".jsonl");
            if !t2.is_empty() && t2.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b) || b == b'-') {
                // its hooks keep the id they were started with (hook_id)
                if session_get(s, "hook_id").is_none() {
                    let _ = session_set(s, "hook_id", &id);
                }
                let _ = session_set(s, "id", &t2);
                let _ = session_set(s, "follow_seen", "");
                f = next.clone();
            } else {
                next.clear();
            }
        }
        if next.is_empty() {
            let _ = session_set(s, "follow_seen", &mt);
        }
    }
    let mut files = vec![f.clone()];
    let base = f.strip_suffix(".jsonl").unwrap_or(&f);
    for t in glob(&format!("{base}/subagents"), ".jsonl") {
        if common::is_file(&t) && !common::is_link(&t) {
            files.push(t);
        }
    }
    // Kept in a cache, keyed by the files' sizes and times: a session at
    // rest costs nothing, and one over 16 MB is counted again at most
    // every 15 seconds while it grows.
    let x = common::env_str("XDG_CACHE_HOME");
    let cache = format!("{}/pulsar/usage", if x.is_empty() { format!("{}/.cache", common::home()) } else { x });
    let cf = format!("{cache}/{s}.json");
    let mut sig = format!("{f} ");
    for t in &files {
        if let Some(st) = size_time(t) {
            sig.push_str(&st);
            sig.push(' ');
        }
    }
    if common::is_file(&cf) {
        if let Ok(b) = std::fs::read(&cf) {
            // IFS= read -r line: a first line that ends in a newline
            if let Some(nl) = b.iter().position(|&c| c == b'\n') {
                let line = String::from_utf8_lossy(&b[..nl].iter().copied().filter(|&c| c != 0).collect::<Vec<u8>>())
                    .into_owned();
                let hit = line == sig || {
                    std::fs::metadata(&f).map_or(false, |m| m.len() > 16000000)
                        && line.split(' ').next().unwrap_or(&line) == f
                        && {
                            let age = bash_int(&date_s()).unwrap_or(0)
                                - std::fs::metadata(&cf).map(|m| m.mtime()).unwrap_or(0);
                            age < 15
                        }
                };
                if hit {
                    // tail -n +2 "$cf" | grep .
                    let rest = &b[nl + 1..];
                    let rest = rest.strip_suffix(b"\n").unwrap_or(rest);
                    let kept: Vec<&[u8]> = rest.split(|&c| c == b'\n').filter(|l| !l.is_empty()).collect();
                    if kept.is_empty() {
                        return None;
                    }
                    return Some(run::subst_text(&kept.join(&b'\n')));
                }
            }
        }
    }
    let out_ = session_usage_count(&f, &files).unwrap_or_default();
    // mkdir -p "$cache" && { printf ... > "${cf}.$$" && mv -f ...; } 2>/dev/null || true
    if mkdir_p(&cache) {
        let tmp = format!("{cf}.{}", std::process::id());
        if std::fs::write(&tmp, format!("{sig}\n{out_}\n")).is_ok() {
            let _ = std::fs::rename(&tmp, &cf);
        }
    }
    if out_.is_empty() {
        return None;
    }
    Some(out_)
}

/// `mkdir -p`, its complaint on stderr
fn mkdir_p(d: &str) -> bool {
    match std::fs::create_dir_all(d) {
        Ok(()) => true,
        Err(e) => {
            eprintln!("mkdir: cannot create directory '{d}': {}", common::strerror(&e));
            false
        }
    }
}

/// session_usage_count <main transcript> <all transcripts>: the numbers.
/// Read through safe_fs: a sandboxed Claude writes these as it runs, and a
/// FIFO swapped in for one would hang jq.
fn session_usage_count(f: &str, files: &[String]) -> Option<String> {
    // its permission mode as it stands: Claude writes it down when it changes
    let (s1, b1) = run::capture(&mut safe_fs(&["cat", "--skip", f]), None, false);
    let (s2, b2) = run::capture(Command::new("jq").args(["-r", JQ_MODE]), Some(&b1), true);
    let mut mode = String::new();
    if s1 == 0 && s2 == 0 {
        // tail -n 1
        let t = b2.strip_suffix(b"\n").unwrap_or(&b2);
        let last = t.rsplit(|&c| c == b'\n').next().unwrap_or(&[]);
        mode = run::subst_text(last);
    }
    if !mode.bytes().all(|b| b.is_ascii_alphabetic()) {
        mode.clear();
    }
    let mut args = vec!["cat", "--skip"];
    args.extend(files.iter().map(String::as_str));
    let (_, all) = run::capture(&mut safe_fs(&args), None, false);
    let (s4, rows) = run::capture(Command::new("jq").args(["-c", JQ_USAGE_ROWS]), Some(&all), true);
    let (s5, sum) = run::capture(Command::new("jq").args(["-s", "-c", "--arg", "mode", &mode, JQ_USAGE_SUM]), Some(&rows), false);
    // grep -v '^null$'
    let text = String::from_utf8_lossy(&sum).into_owned();
    let kept: Vec<&str> = records(&text).into_iter().filter(|l| *l != "null").collect();
    let s6 = if kept.is_empty() { 1 } else { 0 };
    let st = [s4, s5, s6].iter().rev().find(|&&c| c != 0).copied().unwrap_or(0);
    if st != 0 {
        return None;
    }
    Some(run::subst_text(kept.join("\n").as_bytes()))
}

/// pulsar agent usage <session> [--json]
pub fn agent_usage(json: bool, args: &[String]) -> ! {
    match usage(json, args) {
        Ok(()) => common::exit(0),
        Err(c) => common::exit(c),
    }
}

fn usage(json: bool, a: &[String]) -> R<()> {
    let s = a.first().cloned().unwrap_or_default();
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
        return Err(fail(USAGE_USAGE));
    }
    if a.len() != 1 {
        return Err(fail(USAGE_USAGE));
    }
    need_jq()?;
    let Some(agent) = session_get(&s, "agent") else {
        return Err(fail(&format!("no session called {s} (pulsar agent sessions)")));
    };
    if agent != "claude" {
        return Err(fail(&format!("{s} runs {agent}; usage is read from Claude Code's transcripts only")));
    }
    let Some(u) = session_usage(&s) else {
        return Err(fail(&format!("{s} has no conversation on disk yet")));
    };
    if json {
        out(&format!("{u}\n"));
        return Ok(());
    }
    out(&format!("{s}  {}\n", jq_field(&u, ".model")));
    out(&format!("  context now  {} tokens\n", tokens(&u, ".context")));
    out(&format!("  requests     {}", jq_field(&u, ".requests")));
    if jq_field(&u, ".subagent_requests") != "0" {
        out(&format!(", and {} by subagents", jq_field(&u, ".subagent_requests")));
    }
    let read = tokens(&u, ".read");
    let cached = tokens(&u, ".read_cached");
    out(&format!("\n  read         {read} tokens ({cached} of them from the cache)\n"));
    out(&format!("  written      {} tokens\n", tokens(&u, ".written")));
    Ok(())
}

// ---------------------------------------------------------------------------
// agent sessions
// ---------------------------------------------------------------------------

/// pulsar agent sessions [...]
pub fn agent_sessions(json: bool, args: &[String]) -> ! {
    let mut cx = Cx { json, sub: false, buf: Vec::new() };
    match sessions(&mut cx, args) {
        Ok(()) => common::exit(0),
        Err(c) => common::exit(c),
    }
}

fn bad_name(s: &str) -> bool {
    s.is_empty() || !s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn sessions(cx: &mut Cx, a: &[String]) -> R<()> {
    let first = a.first().map(String::as_str).unwrap_or("");
    match first {
        "-h" | "--help" => {
            cx.say(&format!("{USAGE}\n"));
            return Ok(());
        }
        "--kill" | "--forget" | "--archive" | "--unarchive" | "--title" => {
            if a.len() != if first == "--title" { 3 } else { 2 } {
                return Err(fail(USAGE));
            }
            if bad_name(&a[1]) {
                return Err(fail(&format!("not a session name: '{}'", a[1])));
            }
        }
        "--tidy" => {
            match (a.len(), a.get(1).map(String::as_str).unwrap_or("")) {
                (1, "") => {}
                (3, "--days") => {
                    if a[2].is_empty() || !a[2].bytes().all(|b| b.is_ascii_digit()) {
                        return Err(fail("--days wants a number of days"));
                    }
                }
                _ => return Err(fail(USAGE)),
            }
            let days = if a.len() == 3 { a[2].clone() } else { common::env_or("PULSAR_SESSION_TIDY_DAYS", "7") };
            return tidy(cx, &days);
        }
        "" if a.is_empty() => {}
        _ => return Err(fail(USAGE)),
    }
    let name = a.get(1).cloned().unwrap_or_default();
    let running = common::have("tmux") && atmux_running(&name);
    match first {
        "--archive" => {
            if !common::exists(&record(&name)) {
                return Err(fail(&format!("no session called {name}")));
            }
            // an archived session is one that is done with: it stops
            if running {
                cx.chk(atmux_end(&name))?;
            }
            let at = date_s();
            chk_set(cx, session_set(&name, "archived", &at))?;
            if cx.json {
                need_jq()?;
                let (st, o) = run::capture(
                    Command::new("jq").args(["-nc", "--arg", "n", &name, "--argjson", "a", &at, "{name: $n, archived: $a}"]),
                    None,
                    false,
                );
                cx.say_bytes(&o);
                cx.chk(st)?;
            } else {
                cx.say(&format!(
                    "archived {name}{}; its files, worktree and undo snapshots stay (pulsar agent sessions --unarchive {name})\n",
                    if running { " and ended it" } else { "" }
                ));
            }
            Ok(())
        }
        "--unarchive" => {
            if !common::exists(&record(&name)) {
                return Err(fail(&format!("no session called {name}")));
            }
            chk_set(cx, session_set(&name, "archived", ""))?;
            if cx.json {
                need_jq()?;
                let (st, o) =
                    run::capture(Command::new("jq").args(["-nc", "--arg", "n", &name, "{name: $n, archived: null}"]), None, false);
                cx.say_bytes(&o);
                cx.chk(st)?;
            } else {
                cx.say(&format!("unarchived {name}\n"));
            }
            Ok(())
        }
        "--title" => {
            if !common::exists(&record(&name)) {
                return Err(fail(&format!("no session called {name}")));
            }
            if cx.json {
                return Err(fail("'agent sessions --title' has no --json output"));
            }
            // a new name is a new face: the app draws the session's icon from
            // this seed when there is one (else from its name)
            let was = get_or(&name, "title", "");
            chk_set(cx, session_set(&name, "title", &a[2]))?;
            if get_or(&name, "title", "") != was {
                // od -An -N4 -tx4 /dev/urandom | tr -d ' '
                let r = random_bytes(4);
                let seed = format!("{:08x}", u32::from_ne_bytes([r[0], r[1], r[2], r[3]]));
                chk_set(cx, session_set(&name, "icon", &format!("{name}:{seed}")))?;
            }
            if !a[2].is_empty() {
                let t = get_or(&name, "title", "");
                cx.say(&format!("{name} is titled: {t}\n"));
            } else {
                cx.say(&format!("{name} has no title\n"));
            }
            Ok(())
        }
        "--kill" => {
            if !running {
                return Err(fail(&format!("{name} is not running")));
            }
            cx.chk(atmux_end(&name))?;
            if get_or(&name, "agent", "") == "claude" {
                cx.say(&format!("ended {name}; pulsar agent attach {name} brings it back on the same conversation\n"));
            } else {
                cx.say(&format!("ended {name}; pulsar agent attach {name} starts it again\n"));
            }
            Ok(())
        }
        "--forget" => forget(cx, &name, running),
        _ => list(cx),
    }
}

/// session_set as a statement: under errexit its failure ends the run.
fn chk_set(cx: &Cx, r: R<()>) -> R<()> {
    match r {
        Ok(()) => Ok(()),
        Err(c) => cx.chk(c),
    }
}

/// `$(cmd 2>&1)`: stdout and stderr in one pipe, as they came.
fn capture_both(prog: &str, args: &[&str]) -> (i32, Vec<u8>) {
    use std::io::Read;
    common::flush();
    let Ok((mut r, w)) = std::io::pipe() else { return (1, Vec::new()) };
    let Ok(w2) = w.try_clone() else { return (1, Vec::new()) };
    let child = {
        let mut c = Command::new(prog);
        c.args(args).stdout(w).stderr(w2);
        let ch = c.spawn();
        drop(c);
        ch
    };
    let mut child = match child {
        Ok(ch) => ch,
        Err(e) => {
            let st = run::not_started(std::ffi::OsStr::new(prog), &e, true);
            let msg = format!("pulsar: {prog}: {}\n", if st == 127 { "command not found".into() } else { common::strerror(&e) });
            return (st, msg.into_bytes());
        }
    };
    let mut o = Vec::new();
    let _ = r.read_to_end(&mut o);
    let st = child.wait().map(run::code).unwrap_or(1);
    (st, o)
}

fn forget(cx: &mut Cx, n: &str, running: bool) -> R<()> {
    if running {
        return Err(fail(&format!("{n} is running; end it first (pulsar agent sessions --kill {n})")));
    }
    let rec = record(n);
    if !common::exists(&rec) {
        return Err(fail(&format!("no session called {n}")));
    }
    let repo = get_or(n, "repo", "");
    let dir = get_or(n, "dir", "");
    // the snapshots, so a later session of this name starts clean; a
    // worktree's are in its repository's refs, gone folder or not
    let top = if let Some(t) = session_top(n) {
        t
    } else if !repo.is_empty() && common::is_dir(&repo) {
        undo_top(&repo).unwrap_or_default()
    } else {
        String::new()
    };
    let mut snaps = "none";
    if !top.is_empty() {
        let (a, b, c) = (format!("refs/pulsar/undo/{n}/"), format!("refs/pulsar/undone/{n}/"), format!("refs/pulsar/turn/{n}/"));
        let refs = match ugit(&top, &["for-each-ref", "--format=%(refname)", &a, &b, &c]) {
            Some(mut g) => run::capture(&mut g, None, false).1,
            None => Vec::new(),
        };
        for r in complete_lines(&refs) {
            let st = match ugit(&top, &["update-ref", "-d", &r]) {
                Some(mut g) => run::status(&mut g),
                None => 128,
            };
            cx.chk(st)?;
        }
        snaps = "dropped";
    } else if !dir.is_empty() && !common::is_dir(&dir) {
        snaps = "left";
    }
    let (mut wt, mut why) = ("none", String::new());
    if !repo.is_empty() && common::is_dir(&dir) {
        // never forced: what is in it might be the only copy. git's own
        // refusal is the reason, so it is passed on as it is.
        let (st, o) = capture_both("git", &["-C", &repo, "worktree", "remove", &dir]);
        if st == 0 {
            wt = "removed";
        } else {
            wt = "kept";
            let w = run::subst_text(&o);
            // sed '/^[[:space:]]*$/d' | paste -sd ';' - | sed 's/;/; /g'
            let lines: Vec<&str> = w
                .split('\n')
                .filter(|l| !l.chars().all(|c| matches!(c, ' ' | '\t' | '\r' | '\x0b' | '\x0c')))
                .collect();
            why = lines.join(";").replace(';', "; ");
        }
    }
    if let Err(e) = std::fs::remove_file(&rec) {
        if e.kind() != std::io::ErrorKind::NotFound {
            eprintln!("rm: cannot remove '{rec}': {}", common::strerror(&e));
            cx.chk(1)?;
        }
    }
    // its scratch folder: made for leftovers, so it goes whole
    let scratch_root = crate::disk::agent_scratch();
    let scratch = format!("{scratch_root}/{n}");
    let mut freed = "0".to_string();
    if common::is_dir(&scratch) {
        // freed=$(du -sb "$scratch" 2>/dev/null | cut -f1) || freed=0
        let (st, o) = run::capture(Command::new("du").args(["-sb", &scratch]), None, true);
        freed = if st == 0 {
            let t = String::from_utf8_lossy(&o).into_owned();
            let cut: Vec<&str> = records(&t).into_iter().map(|l| l.split('\t').next().unwrap_or("")).collect();
            run::subst_text(cut.join("\n").as_bytes())
        } else {
            "0".into()
        };
        common::rm_tree(&scratch, &scratch_root);
    }
    let freed_or0 = if freed.is_empty() { "0".to_string() } else { freed.clone() };
    // --json: what was left behind, for Pulsar Settings to say so
    if cx.json {
        need_jq()?;
        let (st, o) = run::capture(
            Command::new("jq").args([
                "-n", "-c", "--arg", "n", n, "--arg", "s", snaps, "--arg", "w", wt, "--arg", "d", &dir, "--arg", "r", &why,
                "--argjson", "f", &freed_or0, JQ_FORGOT,
            ]),
            None,
            false,
        );
        cx.say_bytes(&o);
        cx.chk(st)?;
        return Ok(());
    }
    // [ "${freed:-0}" -eq 0 ] || printf ...: a number that isn't 0, or not a number
    if freed_or0.trim().parse::<i64>().map_or(true, |v| v != 0) {
        let hb = common::human_bytes(&freed);
        cx.say(&format!("deleted its scratch folder ({hb})\n"));
    }
    if snaps == "left" {
        cx.say(&format!(
            "note: {} is gone, so its undo snapshots could not be dropped; if it was in a git repository, git for-each-ref refs/pulsar/undo/{n}/ refs/pulsar/undone/{n}/ there lists them (git update-ref -d each)\n",
            common::tilde(&dir)
        ));
    }
    match wt {
        "removed" => cx.say(&format!("removed the worktree {}; the branch {n} stays\n", common::tilde(&dir))),
        "kept" => {
            if !why.is_empty() {
                cx.say(&format!("kept the worktree {}; git worktree remove said: {why}\n", common::tilde(&dir)));
            } else {
                cx.say(&format!("kept the worktree {}; git worktree remove failed and gave no reason\n", common::tilde(&dir)));
            }
        }
        _ => {}
    }
    cx.say(&format!("forgot {n} (the agent's own history is not touched)\n"));
    Ok(())
}

/// Archived sessions older than this many days are forgotten by --tidy (the
/// Agents app runs it at each start). --forget's rules hold: a worktree
/// with work in it stays, and so does every branch.
fn tidy(cx: &mut Cx, days: &str) -> R<()> {
    let now = date_s();
    let mut gone: Vec<String> = Vec::new();
    for f in glob(&sessions_dir(), ".session") {
        if !common::exists(&f) {
            continue;
        }
        let n = basename_s(&f, ".session");
        let Some(at) = session_get(&n, "archived") else { continue };
        if at.is_empty() || !at.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let age = arith(&now).wrapping_sub(arith(&at));
        if age < arith(days).wrapping_mul(86400) {
            continue;
        }
        if common::have("tmux") && atmux_running(&n) {
            continue;
        }
        // out=$(JSON=1 agent_sessions --forget "$n") || continue
        let mut sub = Cx { json: true, sub: true, buf: Vec::new() };
        if sessions(&mut sub, &["--forget".into(), n.clone()]).is_err() {
            continue;
        }
        gone.push(run::subst_text(&sub.buf));
    }
    if cx.json {
        need_jq()?;
        let mut input = String::new();
        if gone.is_empty() {
            input.push('\n');
        }
        for g in &gone {
            input.push_str(g);
            input.push('\n');
        }
        let (st, o) = run::capture(Command::new("jq").args(["-cs", "."]), Some(input.as_bytes()), false);
        cx.say_bytes(&o);
        return cx.chk(st);
    }
    for g in &gone {
        let (st, o) = run::capture(Command::new("jq").args(["-r", JQ_TIDY_LINE]), Some(format!("{g}\n").as_bytes()), false);
        cx.say_bytes(&o);
        cx.chk(st)?;
    }
    Ok(())
}

/// The live sessions (not the app's views), each with its "waiting" as it
/// stands: a Codex or agy session's (alert_now), a Claude or Codex one at
/// its prompt with nothing to say so (agent_quiet).
fn live_rows() -> String {
    if !common::have("tmux") {
        return String::new();
    }
    let (st, o) = run::capture(&mut atmux(&["list-sessions", "-F", LIVE_FMT]), None, true);
    if st != 0 {
        return String::new();
    }
    let text = String::from_utf8_lossy(&o).into_owned();
    let kept: Vec<&str> =
        records(&text).into_iter().filter(|l| !l.split('\t').next().unwrap_or("").contains('~')).collect();
    let live = run::subst_text(kept.join("\n").as_bytes());
    let mut rows = Vec::new();
    for line in live.split('\n') {
        let f = read_tab(line, 5);
        let (ln, lc, la, mut lal, le) = (&f[0], &f[1], &f[2], f[3].clone(), &f[4]);
        if ln.is_empty() {
            continue;
        }
        if lal != "-" {
            lal = alert_now(ln);
            if lal.is_empty() {
                lal = "-".into();
            }
        }
        if lal == "-" && le == "-" {
            lal = agent_quiet(ln, &get_or(ln, "agent", "")).unwrap_or_else(|| "-".into());
        }
        rows.push(format!("{ln}\t{lc}\t{la}\t{lal}\t{le}"));
    }
    run::subst_text(rows.join("\n").as_bytes())
}

fn list(cx: &mut Cx) -> R<()> {
    let live = live_rows();
    // the live ones and the recorded ones, once each: cut -f1, the records'
    // names, | sed '/^$/d' | sort -u
    let mut input = String::new();
    for l in live.split('\n') {
        let f = l.split('\t').next().unwrap_or("");
        if !f.is_empty() {
            input.push_str(f);
            input.push('\n');
        }
    }
    for f in glob(&sessions_dir(), ".session") {
        if common::exists(&f) {
            let b = basename_s(&f, ".session");
            if !b.is_empty() {
                input.push_str(&b);
                input.push('\n');
            }
        }
    }
    let names = run::subst(Command::new("sort").arg("-u"), Some(input.as_bytes()), false).1;
    if cx.json {
        need_jq()?;
        // the loop is a pipeline's subshell: errexit ends it, and jq -s
        // still reads what it printed
        let mut objs = Vec::new();
        let mut loop_st = 0;
        for n in names.split('\n') {
            if n.is_empty() {
                continue;
            }
            match session_json(n, &rows_of(&live, n)) {
                Ok(b) => objs.extend_from_slice(&b),
                Err(c) => {
                    loop_st = c;
                    break;
                }
            }
        }
        let (st, o) = run::capture(Command::new("jq").args(["-s", "."]), Some(&objs), false);
        cx.say_bytes(&o);
        let st = if st != 0 { st } else { loop_st };
        return cx.chk(st);
    }
    if names.is_empty() {
        cx.say("no agent sessions  (pulsar agent run <name> --tmux <session>)\n");
        return Ok(());
    }
    let now = date_s();
    cx.say(&format!(
        "{} {} {} {} {} {}\n",
        pad("NAME", 16),
        pad("AGENT", 9),
        pad("STATE", 8),
        pad("SINCE", 8),
        pad("CONTEXT", 8),
        "FOLDER"
    ));
    for n in names.split('\n') {
        let row = rows_of(&live, n);
        let agent = get_or(n, "agent", "-");
        let dir = get_or(n, "dir", "-");
        let (mut state, mut since, mut ctx) = ("ended".to_string(), "-".to_string(), "-".to_string());
        if !row.is_empty() {
            let f = read_tab(row.split('\n').next().unwrap_or(""), 5);
            since = human_age(arith(&now).wrapping_sub(arith(&f[1])));
            state = if f[3].is_empty() || f[3] == "-" { "running".into() } else { "waiting".into() };
        }
        if agent == "claude" {
            if let Some(u) = session_usage(n) {
                ctx = tokens(&u, ".context");
            }
        }
        cx.say(&format!(
            "{} {} {} {} {} {}\n",
            pad(n, 16),
            pad(&agent, 9),
            pad(&state, 8),
            pad(&since, 8),
            pad(&ctx, 8),
            common::tilde(&dir)
        ));
    }
    Ok(())
}

/// agent_session_json: one session, as `agent sessions --json` lists it,
/// from its record and its tmux row (empty when it isn't live). A failed
/// command is errexit's: the status, and nothing more.
fn session_json(n: &str, row: &str) -> R<Vec<u8>> {
    let (mut created, mut activity, mut alert, mut exited) = (String::new(), String::new(), String::new(), String::new());
    if !row.is_empty() {
        let f = read_tab(row.split('\n').next().unwrap_or(""), 5);
        created = f[1].clone();
        activity = f[2].clone();
        alert = f[3].clone();
        exited = f[4].clone();
    }
    if alert == "-" {
        alert.clear();
    }
    if exited == "-" {
        exited.clear();
    }
    let dir = get_or(n, "dir", "");
    let repo = get_or(n, "repo", "");
    let agent = get_or(n, "agent", "");
    let mut conv = get_or(n, "id", "");
    let mut top = String::new();
    let mut snaps = "0".to_string();
    if let Some(t) = session_top(n) {
        top = t;
        // snaps=$(ugit "$top" for-each-ref --format=x "refs/pulsar/undo/${n}/" | wc -l)
        let r = format!("refs/pulsar/undo/{n}/");
        let (st, o) = match ugit(&top, &["for-each-ref", "--format=x", &r]) {
            Some(mut g) => run::capture(&mut g, None, false),
            None => (128, Vec::new()),
        };
        if st != 0 {
            return Err(st);
        }
        snaps = o.iter().filter(|&&c| c == b'\n').count().to_string();
    }
    // the project it belongs to: a worktree's repository, else its checkout
    let project = if !repo.is_empty() {
        repo.clone()
    } else if !top.is_empty() {
        top.clone()
    } else {
        dir.clone()
    };
    // while it runs: the conversation its agy has open, if that's another
    // (agy moved on by itself, or you switched to it there)
    if agent == "agy" && !row.is_empty() {
        if let Some(live) = agy_live_conversation(n) {
            if live != conv {
                conv = live;
                session_set(n, "id", &conv)?;
                session_set(n, "agy_before", "")?;
            }
        }
    }
    // agy names its conversation itself; while this session runs it is the
    // last one in its folder. Not while the folder's cache still names the
    // one it had before a fresh start.
    if agent == "agy" && conv.is_empty() && !row.is_empty() && !dir.is_empty() {
        if let Some(c) = agy_conversation(&get_or(n, "sandbox", "off"), &dir) {
            conv = c;
            if conv == get_or(n, "agy_before", "") {
                conv.clear();
            } else {
                session_set(n, "id", &conv)?;
                session_set(n, "agy_before", "")?;
            }
        }
    }
    let rec = record(n);
    let last = if !row.is_empty() {
        if activity.is_empty() { created.clone() } else { activity.clone() }
    } else if common::exists(&rec) {
        match std::fs::metadata(&rec) {
            Ok(m) => m.mtime().to_string(),
            Err(e) => {
                eprintln!("stat: cannot statx '{rec}': {}", common::strerror(&e));
                return Err(1);
            }
        }
    } else {
        String::new()
    };
    let u = session_usage(n).unwrap_or_else(|| "null".into());
    let staged = staged_count(n);
    let live_flag = if row.is_empty() { "" } else { "1" };
    let archived = get_or(n, "archived", "");
    let title = get_or(n, "title", "");
    let sandbox = get_or(n, "sandbox", "");
    let icon = get_or(n, "icon", "");
    let account = agent_account(&agent, &get_or(n, "sandbox", "off"));
    let (st, o) = run::capture(
        Command::new("jq").args([
            "-n", "-c", "--arg", "name", n, "--arg", "agent", &agent, "--arg", "dir", &dir, "--arg", "conv", &conv,
            "--arg", "repo", &repo, "--arg", "live", live_flag, "--arg", "created", &created, "--arg", "alert", &alert,
            "--arg", "archived", &archived, "--arg", "title", &title, "--arg", "last", &last, "--arg", "project",
            &project, "--arg", "exited", &exited, "--arg", "sandbox", &sandbox, "--arg", "icon", &icon, "--arg",
            "account", &account, "--argjson", "snaps", &snaps, "--argjson", "usage", &u, "--argjson", "staged",
            &staged, JQ_SESSION,
        ]),
        None,
        false,
    );
    if st != 0 {
        return Err(st);
    }
    Ok(o)
}

/// Messages to a session that nobody has given it yet (agent send stages
/// them): the log's ids to it, less the ones it read and the deleted ones.
fn staged_count(n: &str) -> String {
    let dir = sessions_dir();
    let log = format!("{dir}/messages.log");
    let pat = format!("\"to\":\"{n}\"");
    if !common::is_file(&log) {
        return "0".into();
    }
    let Ok(b) = std::fs::read(&log) else { return "0".into() };
    let has = |l: &[u8]| l.windows(pat.len()).any(|w| w == pat.as_bytes());
    if !has(&b) {
        return "0".into();
    }
    // grep -F "$pat" "$MSG_LOG" | jq -r -R --arg n "$n" '...'
    let mut lines = Vec::new();
    for l in b.split_inclusive(|&c| c == b'\n') {
        if has(l) {
            lines.extend_from_slice(l);
            if !l.ends_with(b"\n") {
                lines.push(b'\n');
            }
        }
    }
    let (_, ids) = run::capture(Command::new("jq").args(["-r", "-R", "--arg", "n", n, JQ_STAGED]), Some(&lines), false);
    // | grep -cvxF -f <(cat "<session>.read" 2>/dev/null; msg_trashed; echo .)
    let mut pats = std::fs::read(format!("{dir}/{n}.read")).unwrap_or_default();
    let trash = format!("{dir}/messages.trash");
    if common::is_file(&trash) {
        if let Ok(t) = std::fs::read(&trash) {
            for l in String::from_utf8_lossy(&t).split('\n') {
                if let Some(id) = l.split([' ', '\t']).find(|w| !w.is_empty()) {
                    pats.extend_from_slice(id.as_bytes());
                    pats.push(b'\n');
                }
            }
        }
    }
    pats.extend_from_slice(b".\n");
    let pats: Vec<&[u8]> = {
        let t = pats.strip_suffix(b"\n").unwrap_or(&pats);
        t.split(|&c| c == b'\n').collect()
    };
    let ids_t = ids.strip_suffix(b"\n").unwrap_or(&ids);
    let count = if ids.is_empty() {
        0
    } else {
        ids_t.split(|&c| c == b'\n').filter(|l| !pats.contains(l)).count()
    };
    count.to_string()
}
