//! pulsar job: a long command (a training run, a build, a benchmark) in a
//! tmux session of its own, on a server of its own (so it is never taken
//! for an agent session), with its output in a log and a notification
//! when it ends. --notify <session> also tells that agent session, in its
//! prompt, between its turns (agent send). The pane stays after the
//! command ends, so `job attach` still shows it.

use crate::common::{self, die, exit_unless_ok, exit, out};
use crate::front::{self, Line};
use crate::run;
use std::ffi::OsString;
use std::os::unix::ffi::OsStrExt;
use std::process::{Command, Stdio};
use std::time::Duration;

/// What the pane runs: the command's words from their file, then `job done`
/// with its status and the token only the pane has.
const JOB_PANE: &str = r#"mapfile -d "" -t _a < "$1"; set -- "${_a[@]}"; "$@"; s=$?; exec "$PULSAR_JOB_CLI" job done "$0" "$s" "$PULSAR_JOB_TOKEN""#;

const USAGE: &str = "usage: pulsar job run [--name <name>] [--dir <folder>] [--notify <session>] -- <command>...
       pulsar job list | log <name> [--lines N] | wait <name> | stop <name> | rm <name> | attach <name>";

fn socket() -> String {
    common::env_or("PULSAR_JOB_TMUX_SOCKET", "pulsar-jobs")
}

fn jobs_dir() -> String {
    let st = common::env_str("XDG_STATE_HOME");
    let st = if st.is_empty() { format!("{}/.local/state", common::home()) } else { st };
    common::env_or("PULSAR_JOBS", &format!("{st}/pulsar/jobs"))
}

/// The jobs' tmux server keeps the environment of whoever starts it: never
/// an agent session's own (its record, its terminal), or every later job
/// would look like that session to whoami, inbox and the bell.
fn jtmux(args: &[&str]) -> Command {
    let mut c = Command::new("tmux");
    for v in ["PULSAR_SESSION_RECORD", "PULSAR_TTY", "PULSAR_SCRATCH", "TMUX"] {
        c.env_remove(v);
    }
    c.args(["-L", &socket(), "-f", "/dev/null"]).args(args);
    c
}

fn bad_name(n: &str) -> bool {
    n.is_empty() || n.starts_with('-') || !n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// a job's name as given to a subcommand: never a path
fn job_name(n: &str) {
    if bad_name(n) {
        die(&format!("no job called '{n}' (pulsar job list)"));
    }
}

/// One key of a job's record: `key=value` a line, the first line with that key.
pub fn job_get(n: &str, key: &str) -> Option<String> {
    let f = format!("{}/{n}.job", jobs_dir());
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
        // a value is the rest of the line, less one "=" at its end when it
        // holds no other ("b=" is b, "d==" stays)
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

fn job_get_or(n: &str, key: &str) -> String {
    job_get(n, key).unwrap_or_default()
}

/// One key of a job's record set, the others kept.
fn job_set(n: &str, key: &str, val: &str) {
    let dir = jobs_dir();
    let f = format!("{dir}/{n}.job");
    let mut text = Vec::new();
    if common::is_file(&f) {
        if let Ok(b) = std::fs::read(&f) {
            let pre = format!("{key}=");
            for l in b.split_inclusive(|&c| c == b'\n') {
                let body = l.strip_suffix(b"\n").unwrap_or(l);
                if !body.starts_with(pre.as_bytes()) {
                    text.extend_from_slice(body);
                    text.push(b'\n');
                }
            }
        }
    }
    text.extend_from_slice(format!("{key}={val}\n").as_bytes());
    // written beside the record, the user's alone, then put in its place
    let tmp = common::or_die(tempfile::Builder::new().prefix(&format!(".{n}.")).tempfile_in(&dir), &dir);
    common::or_die(std::fs::write(tmp.path(), &text), &f);
    common::or_die(tmp.persist(&f).map_err(|e| e.error), &f);
}

/// The pane's whole history as tmux prints it, the empty lines at its end
/// gone; and tmux's status.
fn pane_text(n: &str) -> (i32, Vec<u8>) {
    let (st, mut text) = run::capture(&mut jtmux(&["capture-pane", "-p", "-J", "-S", "-", "-t", &format!("={n}:")]), None, true);
    let end = text.iter().rposition(|&b| b != b'\n').map_or(0, |i| i + 1);
    if end < text.len() {
        text.truncate(end + usize::from(end > 0));
    }
    (st, text)
}

/// The pane's whole history, into the job's log file, while the pane is there.
fn job_save(n: &str) {
    let dir = jobs_dir();
    let tmp = format!("{dir}/{n}.log.tmp");
    let (st, text) = pane_text(n);
    if st == 0 && !text.is_empty() {
        match std::fs::write(&tmp, &text) {
            Ok(()) => common::or_die(std::fs::rename(&tmp, format!("{dir}/{n}.log")), &tmp),
            Err(e) => eprintln!("pulsar: {tmp}: {e}"),
        }
    }
    common::or_die(common::gone(&tmp), &tmp);
}

fn job_state(n: &str) -> &'static str {
    let st = job_get_or(n, "status");
    let has = run::status_quiet(&mut jtmux(&["has-session", "-t", &format!("={n}")])) == 0;
    if has {
        let (_, dead) = run::text(&mut jtmux(&["display", "-p", "-t", &format!("={n}:"), "#{pane_dead}"]), None, true);
        if dead != "1" {
            return "running";
        }
    }
    if st == "stopped" {
        "stopped"
    } else if !st.is_empty() {
        "done"
    } else {
        "gone"
    }
}

/// The log as a person reads it: no terminal escapes, no carriage-return
/// redraws, without its blank lines when `blank` says so, the last `lines`
/// of it. None, the reason said, when it can't be read.
fn log_end(n: &str, lines: &str, blank: bool) -> Option<Vec<u8>> {
    use regex::bytes::Regex;
    let log = format!("{}/{n}.log", jobs_dir());
    let text = match std::fs::read(&log) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("pulsar: {log}: {e}");
            return None;
        }
    };
    // a control sequence (its parameters, its intermediate bytes, its final
    // byte), a title or link sequence up to its BEL, and what a line held
    // before its last carriage return
    let csi = Regex::new(r"\x1b\[[0-9;?]*[ -/]*[@-~]").unwrap();
    let osc = Regex::new(r"\x1b\][^\x07]*\x07").unwrap();
    let redrawn = Regex::new(r".*\r").unwrap();
    // the spaces of the C library's UTF-8 locales: no no-break space
    let space = Regex::new(r"^[[:space:]\x{1680}\x{2000}-\x{2006}\x{2008}-\x{200A}\x{2028}\x{2029}\x{205F}\x{3000}]*$").unwrap();
    let mut kept: Vec<Vec<u8>> = Vec::new();
    for l in text.split_inclusive(|&b| b == b'\n') {
        let body = l.strip_suffix(b"\n").unwrap_or(l);
        let line = csi.replace_all(body, &b""[..]);
        let line = osc.replace_all(&line, &b""[..]);
        let mut line = redrawn.replace(&line, &b""[..]).into_owned();
        if blank && space.is_match(&line) {
            continue;
        }
        line.extend_from_slice(&l[body.len()..]);
        kept.push(line);
    }
    let count = lines.parse::<usize>().unwrap_or(usize::MAX);
    Some(kept[kept.len().saturating_sub(count)..].concat())
}

fn known(n: &str) {
    job_name(n);
    if !common::is_file(&format!("{}/{n}.job", jobs_dir())) {
        die(&format!("no job called {n} (pulsar job list)"));
    }
}

/// The folder this runs in, by the path the user took to it (PWD, when it
/// names this folder), else the folder's own path.
fn here() -> String {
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

pub fn cmd_job(line: &Line) -> ! {
    let args = &line.args;
    let a = line.strs();
    let sub = a.first().filter(|s| !s.is_empty()).cloned().unwrap_or_else(|| "list".into());
    let rest: &[String] = if a.is_empty() { &[] } else { &a[1..] };
    let rest_os: &[OsString] = if args.is_empty() { &[] } else { &args[1..] };
    match sub.as_str() {
        "-h" | "--help" => {
            out(&format!("{USAGE}\n"));
            exit(0)
        }
        "run" => run_job(rest, rest_os),
        "done" => job_done(rest),
        "list" => {
            if !rest.is_empty() {
                die(USAGE);
            }
            list(line.json)
        }
        "log" => {
            let n = rest.first().cloned().unwrap_or_default();
            let mut lines = "50".to_string();
            if rest.get(1).map(String::as_str) == Some("--lines") {
                lines = rest.get(2).filter(|s| !s.is_empty()).cloned().unwrap_or_else(|| "50".into());
            }
            if lines.is_empty() || !lines.bytes().all(|b| b.is_ascii_digit()) {
                die("--lines wants a number");
            }
            known(&n);
            let o = if job_state(&n) == "running" {
                let (st, pane) = pane_text(&n);
                exit_unless_ok(st);
                let all: Vec<&[u8]> = pane.split_inclusive(|&b| b == b'\n').collect();
                all[all.len().saturating_sub(lines.parse::<usize>().unwrap_or(usize::MAX))..].concat()
            } else {
                log_end(&n, &lines, false).unwrap_or_else(|| exit(1))
            };
            let text = run::trimmed(&o);
            if line.json {
                let s = job_state(&n);
                out(&format!("{}\n", crate::jv::compact(&crate::jv::json!({"name": n, "state": s, "text": text}))));
                exit(0);
            }
            out(&format!("{text}\n"));
            exit(0)
        }
        "wait" => {
            // until it ends: its last lines, and its exit status as ours
            let n = rest.first().cloned().unwrap_or_default();
            known(&n);
            let poll = common::env_or("PULSAR_JOB_POLL", "2");
            while job_state(&n) == "running" {
                match poll.parse::<f64>().ok().and_then(|s| Duration::try_from_secs_f64(s).ok()) {
                    Some(d) => std::thread::sleep(d),
                    None => die(&format!("PULSAR_JOB_POLL is a number of seconds: '{poll}'")),
                }
            }
            std::thread::sleep(Duration::from_millis(500));
            common::out_bytes(&log_end(&n, "20", true).unwrap_or_else(|| exit(1)));
            let st = job_get(&n, "status").unwrap_or_else(|| "1".into());
            exit(match st.as_str() {
                "stopped" => 143,
                s if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) => 1,
                s => s.parse::<u64>().map_or(2, |v| (v & 255) as i32),
            })
        }
        "stop" => {
            let n = rest.first().cloned().unwrap_or_default();
            known(&n);
            if job_state(&n) != "running" {
                die(&format!("{n} is not running"));
            }
            job_set(&n, "status", "stopped");
            job_save(&n);
            exit_unless_ok(run::status(&mut jtmux(&["kill-session", "-t", &format!("={n}")])));
            out(&format!("stopped {n}\n"));
            exit(0)
        }
        "rm" => {
            let n = rest.first().cloned().unwrap_or_default();
            known(&n);
            if job_state(&n) == "running" {
                die(&format!("{n} is running; pulsar job stop {n} first"));
            }
            run::status_quiet(&mut jtmux(&["kill-session", "-t", &format!("={n}")]));
            let d = jobs_dir();
            let gone = [format!("{d}/{n}.job"), format!("{d}/{n}.log")]
                .map(|f| common::gone(&f).map_err(|e| eprintln!("pulsar: {f}: {e}")).is_ok());
            if gone.contains(&false) {
                exit(1);
            }
            out(&format!("removed {n}\n"));
            exit(0)
        }
        "attach" => {
            let n = rest.first().cloned().unwrap_or_default();
            known(&n);
            if run::status_quiet(&mut jtmux(&["has-session", "-t", &format!("={n}")])) != 0 {
                die(&format!("{n} has ended; pulsar job log {n}"));
            }
            std::env::remove_var("TMUX");
            let a: Vec<OsString> = ["-L".to_string(), socket(), "attach-session".into(), "-t".into(), format!("={n}")]
                .into_iter()
                .map(OsString::from)
                .collect();
            common::exec(std::ffi::OsStr::new("tmux"), &a)
        }
        _ => die(USAGE),
    }
}

fn run_job(args: &[String], args_os: &[OsString]) -> ! {
    common::need("tmux");
    let (mut name, mut dir, mut notify) = (String::new(), here(), String::new());
    let mut i = 0;
    loop {
        let Some(a) = args.get(i) else { break };
        match a.as_str() {
            "--name" | "--dir" | "--notify" => {
                let Some(v) = args.get(i + 1) else { die(USAGE) };
                match a.as_str() {
                    "--name" => name = v.clone(),
                    "--dir" => dir = v.clone(),
                    _ => notify = v.clone(),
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
    let words: &[OsString] = &args_os[i.min(args_os.len())..];
    if words.is_empty() {
        die(USAGE);
    }
    if !common::is_dir(&dir) {
        die(&format!("no folder {dir}"));
    }
    // the folder's real path, when it can be entered
    if !common::executable(&dir) {
        eprintln!("pulsar: {dir}: Permission denied");
        exit(1);
    }
    dir = match std::fs::canonicalize(&dir) {
        Ok(p) => p.to_string_lossy().into_owned(),
        Err(e) => {
            eprintln!("pulsar: {dir}: {}", e);
            exit(1)
        }
    };
    if !notify.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
        die("--notify is an agent session's name");
    }
    if name.is_empty() {
        // the command's own name, what can't be in a job's name as "-",
        // none of those at its end; then the time
        let b = std::path::Path::new(&words[0]).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let mut t: Vec<u8> = b
            .bytes()
            .map(|c| if c.is_ascii_alphanumeric() || c == b'_' || c == b'-' { c } else { b'-' })
            .collect();
        while t.last() == Some(&b'-') {
            t.pop();
        }
        let base = String::from_utf8_lossy(&t).into_owned();
        name = format!("{}-{}", if base.is_empty() { "job" } else { &base }, chrono::Local::now().format("%H%M%S"));
    }
    if bad_name(&name) {
        die(&format!("a job's name is letters, digits, - and _: '{name}'"));
    }
    if run::status_quiet(&mut jtmux(&["has-session", "-t", &format!("={name}")])) == 0 {
        // an ended one's pane stays for `job attach`; its name can be used again
        if job_state(&name) == "running" {
            die(&format!("a job called {name} is running"));
        }
        run::status_quiet(&mut jtmux(&["kill-session", "-t", &format!("={name}")]));
    }
    let jobs = jobs_dir();
    common::or_die(std::fs::create_dir_all(&jobs), &jobs);
    let log = format!("{jobs}/{name}.log");
    // the command as the record and `job list` show it: its words quoted
    // for a shell (shlex), and a control character in one (a line break
    // would end the record's line) as std writes it: \n, \t, \x01
    let cmdline: Vec<u8> = match shlex::bytes::try_join(words.iter().map(|w| w.as_bytes())) {
        Ok(l) => l.into_iter().flat_map(|b| if b.is_ascii_control() { std::ascii::escape_default(b).collect() } else { vec![b] }).collect(),
        Err(e) => die(&format!("a job's command can't hold that: {e}")),
    };
    common::write_redirect(&log, b"", None);
    // only the job's own pane may say how it ended (job done): it alone
    // has this token
    let token = common::random_hex(16);
    let started = chrono::Utc::now().timestamp();
    let mut rec = format!("dir={dir}\ncommand=").into_bytes();
    rec.extend_from_slice(&cmdline);
    rec.extend_from_slice(format!("\nstarted={started}\nnotify={notify}\ntoken={token}\n").as_bytes());
    common::write_redirect(&format!("{jobs}/{name}.job"), &rec, Some(0o077));
    // its words in a file, not as tmux arguments (a word ending in ";"
    // would end tmux's own command)
    let mut argv = Vec::new();
    for w in words {
        argv.extend_from_slice(w.as_bytes());
        argv.push(0);
    }
    let argv_file = format!("{jobs}/{name}.argv");
    common::write_redirect(&argv_file, &argv, None);
    let cli = std::fs::canonicalize(front::self_path()).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    // the pane's history is the log while it runs (a long one, set before
    // the pane exists), saved to the log file as it ends
    let st = run::status(&mut jtmux(&[
        "start-server", ";", "set-option", "-g", "history-limit", "200000", ";", "new-session", "-d", "-s", &name,
        "-x", "200", "-y", "50", "-c", &dir, "-e", &format!("PULSAR_JOB_CLI={cli}"), "-e",
        &format!("PULSAR_JOB_TOKEN={token}"), "--", "bash", "-c", JOB_PANE, &name, &argv_file,
    ]));
    if st != 0 {
        die(&format!("tmux could not start {name}"));
    }
    run::status_quiet(&mut jtmux(&["set-option", "-t", &format!("={name}:"), "remain-on-exit", "on"]));
    out(&format!(
        "{name} is running in {}: pulsar job log {name}, pulsar job attach {name}\n",
        common::tilde(&dir)
    ));
    exit(0)
}

/// the pane's last word: the command ended with `st`
fn job_done(args: &[String]) -> ! {
    let usage = "usage: pulsar job done <name> <status> (the job's pane runs this)";
    let n = args.first().cloned().unwrap_or_default();
    let st = args.get(1).cloned().unwrap_or_default();
    let tok = args.get(2).cloned().unwrap_or_default();
    if n.is_empty() || !n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
        die(usage);
    }
    if st.is_empty() || !st.bytes().all(|b| b.is_ascii_digit()) {
        die(usage);
    }
    let jobs = jobs_dir();
    if !common::is_file(&format!("{jobs}/{n}.job")) {
        exit(0);
    }
    if tok.is_empty() || tok != job_get_or(&n, "token") {
        die(&format!("only {n}'s own pane says how it ended"));
    }
    let argv = format!("{jobs}/{n}.argv");
    common::or_die(common::gone(&argv), &argv);
    job_save(&n);
    if job_get_or(&n, "status") != "stopped" {
        job_set(&n, "status", &st);
    }
    job_set(&n, "ended", &chrono::Utc::now().timestamp().to_string());
    let last = run::trimmed(&log_end(&n, "5", true).unwrap_or_else(|| exit(1)));
    let head = if st == "0" { format!("{n} finished") } else { format!("{n} failed (exit {st})") };
    if common::have("notify-send") {
        let tail = last.rsplit('\n').next().unwrap_or("");
        run::status_quiet(Command::new("notify-send").args([
            "--app-name=Pulsar",
            "--icon=digital.arclight.Pulsar.Agents",
            "--",
            &format!("Job {head}"),
            tail,
        ]));
    }
    let to = job_get_or(&n, "notify");
    if !to.is_empty() {
        run::status(
            common::silent(
                Command::new(front::self_path())
                    .args(["agent", "send", &to, "--job", &n, "--"])
                    .arg(format!("The job {head}. Its last lines:\n{last}\n(pulsar job log {n} for more)")),
            )
            .env("PULSAR_JOB_TOKEN", &tok),
        );
    }
    exit(0)
}

fn list(json: bool) -> ! {
    let files = common::matches(&jobs_dir(), "*.job");
    let mut rows: Vec<crate::jv::Value> = Vec::new();
    for f in files {
        if !common::exists(&f) {
            continue;
        }
        let n = std::path::Path::new(&f).file_name().map(|n| n.to_string_lossy()).map(|n| n.strip_suffix(".job").unwrap_or(&n).to_string()).unwrap_or_default();
        let (s, d, c, st, t, e, no) = (
            job_state(&n),
            job_get_or(&n, "dir"),
            job_get_or(&n, "command"),
            job_get_or(&n, "status"),
            job_get_or(&n, "started"),
            job_get_or(&n, "ended"),
            job_get_or(&n, "notify"),
        );
        use crate::jv::{json, tonumber, Value};
        let text_or_null = |x: &str| if x.is_empty() { Value::Null } else { Value::from(x) };
        rows.push(json!({"name": n, "state": s, "dir": d, "command": c, "started": tonumber(&t).unwrap_or(Value::Null),
            "ended": tonumber(&e).unwrap_or(Value::Null), "status": tonumber(&st).unwrap_or_else(|| text_or_null(&st)),
            "notify": text_or_null(&no)}));
    }
    if json {
        // the newest first; ones started at the same time (or with no time) as they were
        rows.sort_by(|a, b| b["started"].as_f64().unwrap_or(0.0).total_cmp(&a["started"].as_f64().unwrap_or(0.0)));
        out(&format!("{}\n", crate::jv::compact(&crate::jv::Value::Array(rows))));
        exit(0);
    }
    if rows.is_empty() {
        out("no jobs  (pulsar job run -- <command>)\n");
        exit(0);
    }
    let mut input = String::new();
    for r in &rows {
        let text = |k: &str| crate::jv::tostring(&r[k]);
        let ended = if !r["status"].is_null() && r["state"] == "done" { format!(" (exit {})", text("status")) } else { String::new() };
        input.push_str(&format!("{}\t{}{ended}\t{}\n", text("name"), text("state"), text("command")));
    }
    // column lays the table out, fed through a pipe
    let (rows, fed) = run::fed(input.into_bytes());
    let st = run::status(Command::new("column").args(["-t", "-s", "\t"]).stdin(Stdio::from(rows)));
    let _ = fed.join();
    exit(st)
}
