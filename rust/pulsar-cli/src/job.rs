//! pulsar job: a long command (a training run, a build, a benchmark) in a
//! tmux session of its own, on a server of its own (so it is never taken
//! for an agent session), with its output in a log and a notification
//! when it ends. --notify <session> also tells that agent session, in its
//! prompt, between its turns (agent send). The pane stays after the
//! command ends, so `job attach` still shows it. (Port of cli/lib/job.sh.)

use crate::common::{self, die, errexit, exit, out};
use crate::front::{self, Line};
use crate::run::{self, Input, Output, Stage};
use std::ffi::OsString;
use std::os::unix::ffi::OsStrExt;
use std::process::Command;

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

/// One key of a job's record (`while IFS='=' read -r k v`).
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

fn job_get_or(n: &str, key: &str) -> String {
    job_get(n, key).unwrap_or_default()
}

/// mktemp's file for a template ending in XXXXXX: 0600, made new.
fn mktemp(dir: &str, prefix: &str) -> String {
    use std::os::unix::fs::OpenOptionsExt;
    const CH: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let mut last = None;
    for _ in 0..100 {
        let r = common::random_hex(6);
        let suffix: String = r.as_bytes().chunks(2).map(|c| {
            let v = u8::from_str_radix(std::str::from_utf8(c).unwrap_or("0"), 16).unwrap_or(0);
            CH[v as usize % CH.len()] as char
        }).collect();
        let p = format!("{dir}/{prefix}{suffix}");
        match std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&p) {
            Ok(_) => return p,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                last = Some(e);
                break;
            }
        }
    }
    let e = last.map(|e| common::strerror(&e)).unwrap_or_else(|| "File exists".into());
    eprintln!("mktemp: failed to create file via template '{dir}/{prefix}XXXXXX': {e}");
    exit(1)
}

/// One key of a job's record set, the others kept.
fn job_set(n: &str, key: &str, val: &str) {
    let dir = jobs_dir();
    let f = format!("{dir}/{n}.job");
    let tmp = mktemp(&dir, &format!(".{n}."));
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
    common::write_redirect(&tmp, &text, None);
    rename(&tmp, &f);
}

fn rename(from: &str, to: &str) {
    if let Err(e) = std::fs::rename(from, to) {
        eprintln!("mv: cannot move '{from}' to '{to}': {}", common::strerror(&e));
        exit(1);
    }
}

fn rm_f(p: &str) {
    if let Err(e) = std::fs::remove_file(p) {
        if e.kind() != std::io::ErrorKind::NotFound {
            eprintln!("rm: cannot remove '{p}': {}", common::strerror(&e));
            exit(1);
        }
    }
}

/// `sed -e :a -e '/^\n*$/{$d;N;ba' -e '}'`: the trailing blank lines gone.
fn trim_stage() -> Stage {
    Stage::new("sed", &["-e", ":a", "-e", r"/^\n*$/{$d;N;ba", "-e", "}"])
}

/// a log as a person reads it: no terminal escapes, no carriage-return redraws
fn clean_stage() -> Stage {
    Stage::new("sed", &["-e", r"s/\x1b\[[0-9;?]*[ -\/]*[@-~]//g", "-e", r"s/\x1b\][^\x07]*\x07//g", "-e", r"s/.*\r//"])
}

fn capture_stage(n: &str) -> Stage {
    Stage { cmd: jtmux(&["capture-pane", "-p", "-J", "-S", "-", "-t", &format!("={n}:")]), quiet: true }
}

/// The pane's whole history, into the job's log file, while the pane is there.
fn job_save(n: &str) {
    let dir = jobs_dir();
    let tmp = format!("{dir}/{n}.log.tmp");
    let written = match std::fs::OpenOptions::new().write(true).create(true).truncate(true).open(&tmp) {
        Ok(f) => run::pipeline(vec![capture_stage(n), trim_stage()], Input::Inherit, Output::File(f)).0 == 0,
        Err(e) => {
            eprintln!("pulsar: {tmp}: {}", common::strerror(&e));
            false
        }
    };
    if written && common::nonempty(&tmp) {
        rename(&tmp, &format!("{dir}/{n}.log"));
    }
    rm_f(&tmp);
}

fn job_state(n: &str) -> &'static str {
    let st = job_get_or(n, "status");
    let has = run::status_quiet(&mut jtmux(&["has-session", "-t", &format!("={n}")])) == 0;
    if has {
        let (_, dead) = run::subst(&mut jtmux(&["display", "-p", "-t", &format!("={n}:"), "#{pane_dead}"]), None, true);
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

/// The log, cleaned, its blank lines gone, the last `lines` of it: to
/// stdout, or captured.
fn log_tail(n: &str, lines: &str, blank: bool, output: Output) -> (i32, Vec<u8>) {
    let log = format!("{}/{n}.log", jobs_dir());
    let input = match common::open_input(&log) {
        Some(f) => Input::File(f),
        None => Input::Failed,
    };
    let mut stages = vec![clean_stage()];
    if blank {
        stages.push(Stage::new("sed", &["/^[[:space:]]*$/d"]));
    }
    stages.push(Stage::new("tail", &["-n", lines]));
    run::pipeline(stages, input, output)
}

fn known(n: &str) {
    job_name(n);
    if !common::is_file(&format!("{}/{n}.job", jobs_dir())) {
        die(&format!("no job called {n} (pulsar job list)"));
    }
}

fn date(fmt: &str) -> String {
    let (st, s) = run::subst(Command::new("date").arg(fmt), None, false);
    errexit(st);
    s
}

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
            let (st, o) = if job_state(&n) == "running" {
                run::pipeline(
                    vec![capture_stage(&n), trim_stage(), Stage::new("tail", &["-n", &lines])],
                    Input::Inherit,
                    Output::Capture,
                )
            } else {
                log_tail(&n, &lines, false, Output::Capture)
            };
            errexit(st);
            let text = run::subst_text(&o);
            if line.json {
                let s = job_state(&n);
                exit(run::status(crate::jq::command().args([
                    "-n", "-c", "--arg", "n", &n, "--arg", "s", s, "--arg", "t", &text, "{name: $n, state: $s, text: $t}",
                ])));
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
                errexit(run::status(Command::new("sleep").arg(&poll)));
            }
            errexit(run::status(Command::new("sleep").arg("0.5")));
            errexit(log_tail(&n, "20", true, Output::Inherit).0);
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
            errexit(run::status(&mut jtmux(&["kill-session", "-t", &format!("={n}")])));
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
            errexit(run::status(Command::new("rm").args(["-f", &format!("{d}/{n}.job"), &format!("{d}/{n}.log")])));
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
    let (mut name, mut dir, mut notify) = (String::new(), pwd(), String::new());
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
    // dir=$(cd "$dir" && pwd -P)
    if !common::executable(&dir) {
        eprintln!("pulsar: cd: {dir}: Permission denied");
        exit(1);
    }
    dir = match std::fs::canonicalize(&dir) {
        Ok(p) => p.to_string_lossy().into_owned(),
        Err(e) => {
            eprintln!("pulsar: cd: {dir}: {}", common::strerror(&e));
            exit(1)
        }
    };
    if !notify.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
        die("--notify is an agent session's name");
    }
    if name.is_empty() {
        // basename -- "$1" | tr -c 'A-Za-z0-9_-' '-' | sed 's/-*$//'
        let b = {
            use std::os::unix::ffi::OsStrExt;
            String::from_utf8_lossy(&common::basename_cmd(&[b"--", words[0].as_bytes()], false).1).into_owned()
        };
        let mut t: Vec<u8> = format!("{b}\n")
            .bytes()
            .map(|c| if c.is_ascii_alphanumeric() || c == b'_' || c == b'-' { c } else { b'-' })
            .collect();
        while t.last() == Some(&b'-') {
            t.pop();
        }
        let base = String::from_utf8_lossy(&t).into_owned();
        name = format!("{}-{}", if base.is_empty() { "job" } else { &base }, date("+%H%M%S"));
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
    errexit(run::status(Command::new("mkdir").args(["-p", &jobs])));
    let log = format!("{jobs}/{name}.log");
    let mut cmdline: Vec<u8> = Vec::new();
    for w in words {
        cmdline.push(b' ');
        cmdline.extend(crate::quote::printf_q(w.as_bytes()));
    }
    common::write_redirect(&log, b"", None);
    // only the job's own pane may say how it ended (job done): it alone
    // has this token
    let token = common::random_hex(16);
    // an argument's $(date +%s): a failure is an empty value, not the end
    let started = run::subst(Command::new("date").arg("+%s"), None, false).1;
    let mut rec = format!("dir={dir}\ncommand=").into_bytes();
    rec.extend_from_slice(&cmdline[1.min(cmdline.len())..]);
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
    rm_f(&format!("{jobs}/{n}.argv"));
    job_save(&n);
    if job_get_or(&n, "status") != "stopped" {
        job_set(&n, "status", &st);
    }
    job_set(&n, "ended", &date("+%s"));
    let (pst, o) = log_tail(&n, "5", true, Output::Capture);
    errexit(pst);
    let last = run::subst_text(&o);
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
    let mut files: Vec<String> = std::fs::read_dir(jobs_dir())
        .map(|rd| {
            rd.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| !n.starts_with('.') && n.ends_with(".job"))
                .map(|n| format!("{}/{n}", jobs_dir()))
                .collect()
        })
        .unwrap_or_default();
    files.sort_by(|a, b| crate::disk::collate(a, b));
    let mut rows: Vec<String> = Vec::new();
    for f in files {
        if !common::exists(&f) {
            continue;
        }
        let n = common::basename_cmd_s(&[&f, ".job"], false).1;
        let (s, d, c, st, t, e, no) = (
            job_state(&n),
            job_get_or(&n, "dir"),
            job_get_or(&n, "command"),
            job_get_or(&n, "status"),
            job_get_or(&n, "started"),
            job_get_or(&n, "ended"),
            job_get_or(&n, "notify"),
        );
        // rows+=("$(jq ...)"): the assignment fails, and the run ends, with jq
        let (st, row) = crate::jq::subst(&[
                "-n", "-c", "--arg", "n", &n, "--arg", "s", s, "--arg", "d", &d, "--arg", "c", &c, "--arg", "st", &st,
                "--arg", "t", &t, "--arg", "e", &e, "--arg", "no", &no,
                "{name: $n, state: $s, dir: $d, command: $c, started: ($t | tonumber? // null),\n                      ended: ($e | tonumber? // null), status: ($st | tonumber? // (if $st == \"\" then null else $st end)),\n                      notify: (if $no == \"\" then null else $no end)}",
            ],
            None,
            false,
        );
        errexit(st);
        rows.push(row);
    }
    let input: Vec<u8> = if rows.is_empty() { b"\n".to_vec() } else { rows.iter().map(|r| format!("{r}\n")).collect::<String>().into_bytes() };
    if json {
        let (st, _) = run::pipeline(
            vec![Stage::new(crate::jq::SELF, &[crate::jq::ARG, "-s", "-c", "sort_by(-(.started // 0))"])],
            Input::Bytes(input),
            Output::Inherit,
        );
        errexit(st);
        exit(0);
    }
    if rows.is_empty() {
        out("no jobs  (pulsar job run -- <command>)\n");
        exit(0);
    }
    let (st, _) = run::pipeline(
        vec![
            Stage::new(crate::jq::SELF, &[crate::jq::ARG, "-r", r#""\(.name)\t\(.state)\(if .status != null and .state == "done" then " (exit \(.status))" else "" end)\t\(.command)""#],
            ),
            Stage::new("column", &["-t", "-s", "\t"]),
        ],
        Input::Bytes(input),
        Output::Inherit,
    );
    exit(st)
}
