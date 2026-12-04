//! pulsar report and pulsar crashes: one bundle to paste, for an agent or a
//! human, and the list of programs whose crashes are not announced.
//!
//! The report gathers doctor, status, manifest, failed units, this boot's
//! warning-and-worse journal lines from the image's own units and the
//! failed ones, graphics, Flatpak and, with --crash, one crash as
//! systemd-coredump recorded it. It is built around what it leaves out:
//! the journal is never dumped, no environment variable is read beyond
//! USER and HOME (and SUDO_USER), and the hostname, the username, the home
//! path and secret-shaped text are rewritten out of every string of the
//! finished document by one jq program, so a source added later cannot
//! forget it.
//!
//! Every source runs as the bash ran it: the same commands by the same
//! names and arguments (journalctl, systemctl, coredumpctl, flatpak,
//! rpm-ostree, mokutil, lspci, uname, id, cat, awk, cut, tail, head, grep,
//! readlink, basename, dirname, mktemp, rm, mv, mkdir, env), jq with the
//! same programs word for word, and doctor and manifest through pulsar run
//! again (this program). Values travel as bytes, as bash's variables carry
//! them. Inside a `$(...)` bash runs without errexit, so a
//! source's own failures only change what it prints; the assignment's
//! status ends the report where bash's set -e ended it.
//!
//! `pulsar crashes` with no arguments is doctor's crashes check
//! (doctor.rs), which reads the list with this file's crash_rows and
//! crash_unignored.
//!
//! `doctor crashes --notify` runs doctor's check, then crashes_notify here:
//! once per program per boot, with an Ask button for the user's agent.
//!
//! (Port of cli/lib/report.sh's cmd_report, cmd_crashes, crashes_notify
//! and crash_notify_one, with the parts they use: crash_resolve,
//! crash_rows, crash_ignored, crash_json, failed_units_json, journal_json,
//! graphics_json, flatpak_json, report_help and JQ_REDACT; system.sh's
//! gpu_names (STATUS_JQ is system.rs's), and common.sh's json_or_null.
//! The GPU-fault watcher is doctor.rs's.)

use crate::common::{self, die, errexit, exit, out, out_echo};
// what `$(...)` keeps of output, as bytes
use crate::run::{self, subst_bytes as subst, Input, Output, Stage};
// the status group's pick of rpm-ostree's fields
use crate::system::STATUS_JQ;
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::process::{Command, Stdio};

fn os(b: &[u8]) -> &OsStr {
    OsStr::from_bytes(b)
}

/// `$(cmd)`: its status and output as a command substitution keeps it.
fn capture(c: &mut Command, input: Option<&[u8]>, quiet: bool) -> (i32, Vec<u8>) {
    let (st, o) = run::capture(c, input, quiet);
    (st, subst(&o))
}

fn stage(prog: &str, args: &[&OsStr]) -> Stage {
    let mut cmd = crate::filters::program(prog);
    cmd.args(args);
    Stage { cmd, quiet: false }
}

fn jq(args: &[&OsStr]) -> Command {
    let mut c = crate::jq::command();
    c.args(args);
    c
}

/// `$(cat file 2>/dev/null)`, and whether cat succeeded.
fn cat(path: &str) -> Option<Vec<u8>> {
    let (st, o) = capture(Command::new("cat").arg(path), None, true);
    (st == 0).then_some(o)
}

/// A glob's matches, sorted as bash sorts them; the pattern itself when
/// nothing matches (no nullglob).
fn glob_all(dir: &str) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| !n.starts_with('.'))
                .map(|n| format!("{dir}/{n}"))
                .collect()
        })
        .unwrap_or_default();
    v.sort_by(|a, b| crate::disk::collate(a, b));
    if v.is_empty() {
        v.push(format!("{dir}/*"));
    }
    v
}

const LINES_JQ: &str = r#"split("\n") | map(select(length > 0))"#;

const HELP: &str = r#"usage: pulsar report [--text] [--lines N] [--crash <pid|latest>]

A diagnosis bundle to paste into an issue or hand to a coding agent. JSON by
default; --text renders the same data for people. No root needed, though
without it (or wheel, adm or systemd-journal membership) the system journal may be
unreadable, which the report then says.

Included
  doctor      `pulsar doctor --json`
  status      deployments from `rpm-ostree status --json`: booted, staged,
              pinned, version, timestamp, checksum, image and digest, and
              layered packages
  manifest    `pulsar manifest --json`, host facts included
  units       failed system units and failed user units, by name
  journal     this boot's warning+ lines, last N (default 50, max 500), from
              pulsar-*, greenboot*, akmods*, gamescale* and the failed units:
              time, unit, priority and message only
  graphics    kernel release, taint, command line, loaded NVIDIA driver
              version, GPU names, display devices and the driver bound to
              each, Secure Boot state
  flatpak     remotes with their options, app IDs with branch, origin and
              installation, runtime count
  crash       with --crash: one of your crashes as systemd-coredump recorded
              it: program, signal, package, unit, command line, the crashing
              thread's stack trace (up to 40 frames), and that process's last
              30 journal lines. Never the core file itself

Not included
  the full journal, anything from a previous boot, environment variables,
  the machine ID, file contents from $HOME or /etc, Flatpak app data

Redacted, best effort
  the hostname (not a stock one: fedora, localhost, pulsar, silverblue,
  toolbox), your username and home path (as ~), MAC and IPv4 addresses,
  email addresses, values after words like token=, password:, api_key=,
  Authorization and Bearer, and tokens recognizable by their prefix (GitHub
  ghp_/github_pat_, GitLab glpat-, sk- API keys, Slack xox*-, AWS AKIA,
  JWTs). Journal messages are free text: read the report before posting it.
"#;

// ---------------------------------------------------------------------------
// crashes: what systemd-coredump caught. Only this user's, only this boot,
// for --crash latest; a PID from an earlier boot is still found by number.
// ---------------------------------------------------------------------------

/// The user's "Ignore this": programs whose crashes are not announced. One
/// pattern a line, '#' for comments. A bare name matches the executable's
/// name, wherever it ran from; a pattern with a '/' matches the end of its
/// path.
///
/// `${PULSAR_CRASH_IGNORE:-${XDG_CONFIG_HOME:-$HOME/.config}/pulsar/crash-ignore}`,
/// of the variables' bytes: a path that isn't UTF-8 is still that path.
fn crash_ignore_file() -> OsString {
    let var = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty());
    if let Some(v) = var("PULSAR_CRASH_IGNORE") {
        return v;
    }
    let mut base = match var("XDG_CONFIG_HOME") {
        Some(x) => x.into_vec(),
        None => [std::env::var_os("HOME").unwrap_or_default().as_bytes(), b"/.config"].concat(),
    };
    base.extend_from_slice(b"/pulsar/crash-ignore");
    OsString::from_vec(base)
}

/// `[[:space:]]` as bash's patterns read it: the locale's wide classes for
/// text that decodes, the C library's isspace byte by byte otherwise.
fn trim_space(b: &[u8]) -> &[u8] {
    extern "C" {
        fn iswspace(wc: u32) -> libc::c_int;
    }
    fn sp(c: char) -> bool {
        unsafe { iswspace(c as u32) != 0 }
    }
    match std::str::from_utf8(b) {
        Ok(s) => s.trim_matches(sp).as_bytes(),
        Err(_) => {
            let is = |c: &u8| unsafe { libc::isspace(*c as i32) != 0 };
            let start = b.iter().position(|c| !is(c)).unwrap_or(b.len());
            let end = b.iter().rposition(|c| !is(c)).map_or(start, |e| e + 1);
            &b[start..end.max(start)]
        }
    }
}

/// `while IFS= read -r line || [ -n "$line" ]` over a file's bytes: every
/// line, the last one too without its newline; NUL bytes dropped.
fn read_lines_all(data: &[u8]) -> Vec<Vec<u8>> {
    let mut v: Vec<Vec<u8>> = data.split(|&c| c == b'\n').map(|l| l.iter().copied().filter(|&c| c != 0).collect()).collect();
    if data.is_empty() || data.ends_with(b"\n") {
        v.pop();
    }
    v
}

/// `while read` without the `|| [ -n ]`: a last line with no newline is
/// left out.
fn read_lines(data: &[u8]) -> Vec<&[u8]> {
    let mut v: Vec<&[u8]> = data.split(|&c| c == b'\n').collect();
    v.pop();
    v
}

/// `IFS=$'\t' read -r a b c d`: a tab is IFS whitespace, so tabs at either
/// end go and a run of them is one separator; the last name takes the rest.
fn read_tab_fields(line: &[u8], n: usize) -> Vec<Vec<u8>> {
    let l: Vec<u8> = line.iter().copied().filter(|&c| c != 0).collect();
    let mut rest: &[u8] = &l;
    let skip = |r: &[u8]| -> usize { r.iter().position(|&c| c != b'\t').unwrap_or(r.len()) };
    rest = &rest[skip(rest)..];
    let mut out = Vec::new();
    for i in 0..n {
        if i + 1 == n {
            let end = rest.iter().rposition(|&c| c != b'\t').map_or(0, |e| e + 1);
            out.push(rest[..end].to_vec());
            break;
        }
        let end = rest.iter().position(|&c| c == b'\t').unwrap_or(rest.len());
        out.push(rest[..end].to_vec());
        rest = &rest[end..];
        rest = &rest[skip(rest)..];
    }
    out
}

/// The patterns of the ignore list, as crash_ignored reads them: the text
/// before any '#', trimmed; blank ones left out. None when the file isn't
/// readable. Err when reading it ended bash's subshell: a folder there
/// fails the first read, which leaves `pat` unset, and set -u ends the
/// pipeline stage at `[ -n "$pat" ]`.
fn ignore_patterns() -> Result<Option<Vec<Vec<u8>>>, ()> {
    let f = crash_ignore_file();
    if !common::readable_os(&f) {
        return Ok(None);
    }
    let data = match std::fs::read(&f) {
        Ok(d) => d,
        Err(e) if e.raw_os_error() == Some(libc::EISDIR) => {
            eprintln!("pulsar: read: 0: read error: {}", common::strerror(&e));
            eprintln!("pulsar: pat: unbound variable");
            return Err(());
        }
        Err(e) => {
            // `< file` could not be opened: the loop never runs
            eprintln!("pulsar: {}: {}", f.to_string_lossy(), common::strerror(&e));
            return Ok(Some(Vec::new()));
        }
    };
    let mut v = Vec::new();
    for l in read_lines_all(&data) {
        let p = match l.iter().position(|&c| c == b'#') {
            Some(i) => &l[..i],
            None => &l[..],
        };
        let p = trim_space(p);
        if !p.is_empty() {
            v.push(p.to_vec());
        }
    }
    Ok(Some(v))
}

/// crash_ignored: whether a program's crashes are on the list.
fn crash_ignored(pats: &Option<Vec<Vec<u8>>>, exe: &[u8]) -> bool {
    let Some(pats) = pats else { return false };
    for pat in pats {
        if pat.contains(&b'/') {
            let mut suffix = vec![b'/'];
            suffix.extend_from_slice(pat);
            if exe.ends_with(&suffix) || exe == &pat[..] {
                return true;
            }
        } else {
            let (_, b) = common::basename_cmd(&[b"--", exe], false);
            if &b == pat {
                return true;
            }
        }
    }
    false
}

/// crash_rows without the ignored ones.
fn crash_unignored(rows: &[u8]) -> Vec<u8> {
    crash_unignored_st(rows).0
}

/// crash_unignored, and its status as the last stage of a pipeline: 1
/// where reading the list ended it (set -u), as doctor's check_crashes
/// sees it under errexit.
pub fn crash_unignored_st(rows: &[u8]) -> (Vec<u8>, i32) {
    let mut out = Vec::new();
    for line in read_lines(rows) {
        let f = read_tab_fields(line, 4);
        if f[0].is_empty() {
            continue;
        }
        // the list is read again for each crash, as crash_ignored reads it
        let Ok(pats) = ignore_patterns() else { return (out, 1) };
        if !crash_ignored(&pats, &f[3]) {
            out.extend_from_slice(&f.join(&b'\t'));
            out.push(b'\n');
        }
    }
    (out, 0)
}

/// pid <TAB> time (us) <TAB> signal <TAB> exe, oldest first. `all` drops
/// the this-boot limit (an explicit PID may be from an earlier boot); `raw`
/// keeps the ignored ones. Without either, ignored programs are left out.
pub fn crash_rows(mode: &str) -> Vec<u8> {
    match mode {
        "all" | "raw" => crash_rows_raw(mode),
        _ => crash_unignored(&crash_rows_raw("")),
    }
}

fn crash_rows_raw(mode: &str) -> Vec<u8> {
    if !common::have("coredumpctl") {
        return Vec::new();
    }
    let mut since: Vec<OsString> = Vec::new();
    if mode != "all" {
        let stat = common::env_or("PULSAR_PROC_STAT", "/proc/stat");
        let (st, btime) = capture(crate::filters::program("awk").args([r#"$1 == "btime" { print $2 }"#, &stat]), None, true);
        let btime = if st == 0 { btime } else { Vec::new() };
        if !btime.is_empty() {
            let mut s = OsString::from("--since=@");
            s.push(os(&btime));
            since.push(s);
        }
    }
    // exits 1 with "No coredumps found" when there are none: not an error here
    let mut list = Command::new("coredumpctl");
    list.args(["list", "--json=short", "--no-pager"]).args(&since);
    let (_, uid) = capture(Command::new("id").arg("-u"), None, false);
    let mut q = crate::jq::command();
    q.args([OsStr::new("-r"), OsStr::new("--argjson"), OsStr::new("u"), os(&uid)])
        .arg(".[]? | select(.uid == $u) | [.pid, .time, .sig, .exe] | @tsv");
    let (_, o) = run::pipeline(
        vec![Stage { cmd: list, quiet: true }, Stage { cmd: q, quiet: true }],
        Input::Inherit,
        Output::Capture,
    );
    o
}

/// latest | <pid> -> a pid of this user's that coredumpctl knows; dies
/// otherwise, as crash_resolve's die ended its subshell and `|| exit 1`
/// the report.
fn crash_resolve(want: &[u8]) -> Vec<u8> {
    let w = String::from_utf8_lossy(want);
    if want == b"latest" {
        let rows = subst(&crash_rows(""));
        let (_, pid) = run::pipeline(
            vec![stage("tail", &[OsStr::new("-1")]), stage("cut", &[OsStr::new("-f1")])],
            Input::Bytes(rows),
            Output::Capture,
        );
        let pid = subst(&pid);
        if pid.is_empty() {
            die("no crashes this boot (older ones: coredumpctl list, then --crash <pid>)");
        }
        return pid;
    }
    if want.is_empty() || !want.iter().all(u8::is_ascii_digit) {
        die(&format!("--crash wants a PID or 'latest' (got: {w})"));
    }
    let mut rows = subst(&crash_rows("all"));
    rows.push(b'\n');
    let (st, _) = run::pipeline(
        vec![stage("cut", &[OsStr::new("-f1")]), stage("grep", &[OsStr::new("-qx"), os(want)])],
        Input::Bytes(rows),
        Output::Capture,
    );
    if st != 0 {
        die(&format!("no crash of yours with PID {w} (see: coredumpctl list)"));
    }
    want.to_vec()
}

const CRASH_FIELDS_AWK: &str = r#"
        /^ *[A-Z][A-Za-z ]*: / && !seen_msg {
            k = $0; sub(/^ */, "", k); v = k; sub(/: .*/, "", k); sub(/^[^:]*: /, "", v)
            if (k == "Message") { seen_msg = 1; next }
            printf "%s\t%s\n", k, v
        }"#;

const CRASH_FRAMES_AWK: &str = r#"
        /Stack trace of thread/ { if (done) exit; t = 1; next }
        t && /^ *$/ { done = 1; t = 0; exit }
        t && n < 40 { sub(/^ */, ""); print; n++ }"#;

const CRASH_JOURNAL_JQ: &str = r#"map({
            time: ((.__REALTIME_TIMESTAMP // "0") | tonumber / 1000000 | floor | todate),
            priority: ((.PRIORITY // "?") | tostring),
            message: (.MESSAGE | if type == "string" then . else "<binary message>" end)})"#;

const CRASH_JQ: &str = r#"
        ($fields | split("\n") | map(select(length > 0) | split("\t") | {(.[0]): .[1]}) | add // {}) as $f
        | { executable: $f["Executable"], pid: ($f["PID"] // "" | split(" ")[0] | tonumber? // null),
            # "(2h ago)" is true once; a saved report outlives it
            signal: $f["Signal"], time: ($f["Timestamp"] // "" | sub(" \\([^)]*\\)$"; "")), package: $f["Package"],
            unit: ($f["User Unit"] // $f["Unit"]), command_line: $f["Command Line"],
            stack: ($frames | split("\n") | map(select(length > 0))),
            journal: $journal }"#;

/// `printf '%s\n' "$x" | awk PROG` (awk's own arguments before the program)
fn awk_on(x: &[u8], pre: &[&str], prog: &str) -> Vec<u8> {
    let mut input = x.to_vec();
    input.push(b'\n');
    capture(crate::filters::program("awk").args(pre).arg(prog), Some(&input), false).1
}

/// One crash as JSON: what coredumpctl says about it, the crashing
/// thread's frames (the first trace it prints), and that process's journal
/// lines. Its status and what it printed.
fn crash_json(pid: &[u8]) -> (i32, Vec<u8>) {
    let (st, info) = capture(Command::new("coredumpctl").args(["-1", "info", "--no-pager"]).arg(os(pid)), None, true);
    if st != 0 {
        return (0, b"null".to_vec());
    }
    let fields = awk_on(&info, &[], CRASH_FIELDS_AWK);
    let frames = awk_on(&info, &[], CRASH_FRAMES_AWK);
    // the crash's own boot: a PID from another boot is another process, and
    // this boot's lines for it would be that process's
    let boot = awk_on(&fields, &[r"-F\t"], r#"$1 == "Boot ID" { print $2; exit }"#);
    let mut which: Vec<&OsStr> = vec![OsStr::new("-b")];
    if !boot.is_empty() && boot.iter().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(c)) {
        which.push(os(&boot));
    }
    let mut pidarg = OsString::from("_PID=");
    pidarg.push(os(pid));
    let mut jc = Command::new("journalctl");
    jc.args(&which).args(["--no-pager", "-o", "json"]).arg(&pidarg).args(["-n", "30"]);
    let (st, journal) = run::pipeline(
        vec![Stage { cmd: jc, quiet: true }, Stage { cmd: jq(&[OsStr::new("-s"), OsStr::new("-c"), OsStr::new(CRASH_JOURNAL_JQ)]), quiet: true }],
        Input::Inherit,
        Output::Capture,
    );
    let mut journal = if st == 0 { subst(&journal) } else { b"[]".to_vec() };
    if journal.is_empty() {
        journal = b"[]".to_vec();
    }
    let a: [&OsStr; 11] = [
        OsStr::new("-n"),
        OsStr::new("-c"),
        OsStr::new("--arg"),
        OsStr::new("fields"),
        os(&fields),
        OsStr::new("--arg"),
        OsStr::new("frames"),
        os(&frames),
        OsStr::new("--argjson"),
        OsStr::new("journal"),
        os(&journal),
    ];
    run::capture(jq(&a).arg(CRASH_JQ), None, false)
}

// ---------------------------------------------------------------------------
// the report's sources
// ---------------------------------------------------------------------------

/// A JSON value from a command, or null when the command fails or prints
/// something that is not JSON. One broken source must not cost the others.
fn json_or_null(c: &mut Command) -> Vec<u8> {
    let (_, o) = capture(c, None, true);
    if !o.is_empty() {
        let (st, _) = run::capture(jq(&[OsStr::new("-e"), OsStr::new(".")]).stdout(Stdio::null()), Some(&o), true);
        if st == 0 {
            return o;
        }
    }
    b"null".to_vec()
}

/// Failed units as a JSON array of names. --plain drops the bullet, so the
/// name is the first field; --no-legend drops the header and footer. With
/// no user bus `systemctl --user` fails; the (empty) array still stands.
fn failed_units_json(pre: &[&str]) -> Vec<u8> {
    if !common::have("systemctl") {
        return b"[]".to_vec();
    }
    let mut sc = Command::new("systemctl");
    sc.args(pre).args(["--failed", "--plain", "--no-legend", "--no-pager"]);
    let (_, o) = run::pipeline(
        vec![
            Stage { cmd: sc, quiet: true },
            stage("awk", &[OsStr::new(r#"$1 ~ /\./ { print $1 }"#)]),
            stage(crate::jq::SELF, &[OsStr::new(crate::jq::ARG), OsStr::new("-R"), OsStr::new("-s"), OsStr::new("-c"), OsStr::new(LINES_JQ)]),
        ],
        Input::Inherit,
        Output::Capture,
    );
    o
}

const JOURNAL_JQ: &str = r#"{
        lines: map({
            time: ((.__REALTIME_TIMESTAMP // "0") | tonumber / 1000000 | floor | todate),
            # UNIT/USER_UNIT name the unit a systemd message is ABOUT; without
            # them every "Failed to start x" is attributed to init.scope.
            unit: (.UNIT // .USER_UNIT // ._SYSTEMD_USER_UNIT // ._SYSTEMD_UNIT // .SYSLOG_IDENTIFIER // "?"),
            priority: ((.PRIORITY // "?") | tostring),
            message: (.MESSAGE | if type == "string" then . else "<binary message>" end)
        })
      } + (if $note == "" then {} else {note: $note} end)"#;

/// `2>"$err"` for a command: the file opened for it, or bash's complaint
/// (the command then doesn't run).
fn err_file(path: &[u8]) -> Option<std::fs::File> {
    match std::fs::OpenOptions::new().write(true).create(true).truncate(true).open(os(path)) {
        Ok(f) => Some(f),
        Err(e) => {
            eprintln!("pulsar: {}: {}", String::from_utf8_lossy(path), common::strerror(&e));
            None
        }
    }
}

/// $1 = system|user, $2 = line cap, $3 = JSON array of extra units. -o
/// json and a field pick rather than -o short: the short format leads
/// every line with the hostname, a leak this can simply not make.
fn journal_json(scope: &str, lines: &[u8], extra: &[u8]) -> Vec<u8> {
    if !common::have("journalctl") {
        return br#"{"lines":[],"note":"journalctl not available"}"#.to_vec();
    }
    let mut args: Vec<OsString> =
        ["--no-pager", "-b", "-p", "warning", "-n"].iter().map(OsString::from).collect();
    args.push(os(lines).into());
    args.extend(["-o", "json"].iter().map(OsString::from));
    // -u matches the SYSTEM unit field; a user unit's lines carry its name
    // in _SYSTEMD_USER_UNIT, which only --user-unit matches.
    let mut sel = "-u";
    if scope == "user" {
        args.push("--user".into());
        sel = "--user-unit";
    }
    for u in ["pulsar-*", "greenboot*", "akmods*", "gamescale*"] {
        args.push(sel.into());
        args.push(u.into());
    }
    let (_, units) = run::capture(&mut jq(&[OsStr::new("-r"), OsStr::new(".[]")]), Some(extra), false);
    for u in read_lines(&units) {
        let u: Vec<u8> = u.iter().copied().filter(|&c| c != 0).collect();
        if !u.is_empty() {
            args.push(sel.into());
            args.push(os(&u).into());
        }
    }
    let (_, err) = capture(&mut Command::new("mktemp"), None, false);
    let o = match err_file(&err) {
        Some(f) => capture(Command::new("journalctl").args(&args).stderr(f), None, false).1,
        None => Vec::new(),
    };
    // A user outside wheel/adm/systemd-journal does not get an error:
    // journalctl opens their own journal and only hints that the rest is
    // hidden. That hint counts too, or an empty section reads as "no
    // warnings".
    let mut note = String::new();
    let st = run::status(
        crate::filters::program("grep")
            .args(["-qi", r"insufficient permissions\|permission denied\|not seeing messages from other users"])
            .arg(os(&err)),
    );
    if st == 0 {
        note = format!(
            "the {scope} journal is not readable by this user; run as root or join the wheel, adm or systemd-journal group"
        );
    }
    run::status(Command::new("rm").arg("-f").arg(os(&err)));
    let (st, mut j) = run::capture(
        &mut jq(&[OsStr::new("-s"), OsStr::new("-c"), OsStr::new("--arg"), OsStr::new("note"), OsStr::new(&note), OsStr::new(JOURNAL_JQ)]),
        Some(&o),
        true,
    );
    if st != 0 {
        j.extend_from_slice(br#"{"lines":[],"note":"journal output could not be parsed"}"#);
    }
    j
}

/// One row per display-class PCI device, in bus order. With lspci, the
/// bracketed marketing name; without, the vendor:device pair. Its output,
/// and whether it found one (gpu_names's status). (system.sh's gpu_names;
/// called with 2>/dev/null, so nothing it runs says anything.)
fn gpu_names() -> (Vec<u8>, bool) {
    let mut out = Vec::new();
    let mut found = false;
    if common::have("lspci") {
        let (_, o) = run::pipeline(
            vec![
                stage("lspci", &[OsStr::new("-mm")]).quiet(),
                stage(
                    "awk",
                    &[
                        OsStr::new("-F\""),
                        OsStr::new(r#"$2 ~ /VGA compatible controller|3D controller|Display controller/ { print $6 }"#),
                    ],
                )
                .quiet(),
            ],
            Input::Inherit,
            Output::Capture,
        );
        for d in read_lines(&o) {
            let mut d: Vec<u8> = d.iter().copied().filter(|&c| c != 0).collect();
            if d.is_empty() {
                continue;
            }
            // "GB203M / GN22-X9 [GeForce RTX 5080 Max-Q]" -> the bracketed name
            if let Some(i) = d.iter().position(|&c| c == b'[') {
                if d[i..].contains(&b']') {
                    let j = d.iter().rposition(|&c| c == b'[').unwrap();
                    d = d[j + 1..].to_vec();
                    if let Some(k) = d.iter().position(|&c| c == b']') {
                        d.truncate(k);
                    }
                }
            }
            out.extend_from_slice(&d);
            out.push(b'\n');
            found = true;
        }
    } else {
        for line in glob_all("/sys/bus/pci/devices") {
            if cat(&format!("{line}/class")).unwrap_or_default().starts_with(b"0x03") {
                out.extend_from_slice(&cat(&format!("{line}/vendor")).unwrap_or_default());
                out.push(b':');
                out.extend_from_slice(&cat(&format!("{line}/device")).unwrap_or_default());
                out.push(b'\n');
                found = true;
            }
        }
    }
    (out, found)
}

const GRAPHICS_JQ: &str = r#"
        { kernel: $k, tainted: ($t | tonumber? // $t), cmdline: $c,
          nvidia_driver: (if $nv == "" then null else $nv end),
          secure_boot: (if $sb == "" then null else $sb end),
          gpu_names: $names, display_devices: $devs }"#;

fn graphics_json() -> (i32, Vec<u8>) {
    let (st, kernel) = capture(Command::new("uname").arg("-r"), None, true);
    let kernel = if st == 0 { kernel } else { Vec::new() };
    let taint = cat("/proc/sys/kernel/tainted").unwrap_or_default();
    let cmdline = cat("/proc/cmdline").unwrap_or_default();
    let nv = cat("/sys/module/nvidia/version").unwrap_or_default();
    let mut sb = Vec::new();
    if common::have("mokutil") {
        let (st, o) = run::pipeline(
            vec![stage("mokutil", &[OsStr::new("--sb-state")]).quiet(), stage("head", &[OsStr::new("-1")])],
            Input::Inherit,
            Output::Capture,
        );
        if st == 0 {
            sb = subst(&o);
        }
    }
    // One entry per display-class device with the driver actually bound to
    // it, which is the fact lspci alone does not give.
    let mut devs: Vec<u8> = Vec::new();
    for d in glob_all("/sys/bus/pci/devices") {
        let Some(cls) = cat(&format!("{d}/class")) else { continue };
        if !cls.starts_with(b"0x03") {
            continue;
        }
        let slot = d.rsplit('/').next().unwrap_or("").to_string();
        let mut id = cat(&format!("{d}/vendor")).unwrap_or_default();
        id.push(b':');
        id.extend_from_slice(&cat(&format!("{d}/device")).unwrap_or_default());
        let (_, link) = capture(Command::new("readlink").arg(format!("{d}/driver")), None, true);
        let (_, drv) = common::basename_cmd(&[&link], true);
        let (_, o) = capture(
            &mut jq(&[
                OsStr::new("-n"),
                OsStr::new("-c"),
                OsStr::new("--arg"),
                OsStr::new("slot"),
                OsStr::new(&slot),
                OsStr::new("--arg"),
                OsStr::new("id"),
                os(&id),
                OsStr::new("--arg"),
                OsStr::new("drv"),
                os(&drv),
                OsStr::new("{slot: $slot, id: $id, driver: $drv}"),
            ]),
            None,
            false,
        );
        devs.extend_from_slice(&o);
        devs.push(b',');
    }
    let (names, found) = gpu_names();
    let (st, n) = run::capture(&mut jq(&[OsStr::new("-R"), OsStr::new("-s"), OsStr::new("-c"), OsStr::new(LINES_JQ)]), Some(&names), false);
    let mut names = if found && st == 0 { subst(&n) } else { b"[]".to_vec() };
    if names.is_empty() {
        names = b"[]".to_vec();
    }
    if devs.last() == Some(&b',') {
        devs.pop();
    }
    let mut devs_arg = b"[".to_vec();
    devs_arg.extend_from_slice(&devs);
    devs_arg.push(b']');
    run::capture(
        &mut jq(&[
            OsStr::new("-n"),
            OsStr::new("-c"),
            OsStr::new("--arg"),
            OsStr::new("k"),
            os(&kernel),
            OsStr::new("--arg"),
            OsStr::new("t"),
            os(&taint),
            OsStr::new("--arg"),
            OsStr::new("c"),
            os(&cmdline),
            OsStr::new("--arg"),
            OsStr::new("nv"),
            os(&nv),
            OsStr::new("--arg"),
            OsStr::new("sb"),
            os(&sb),
            OsStr::new("--argjson"),
            OsStr::new("devs"),
            os(&devs_arg),
            OsStr::new("--argjson"),
            OsStr::new("names"),
            os(&names),
            OsStr::new(GRAPHICS_JQ),
        ]),
        None,
        false,
    )
}

const REMOTES_JQ: &str = r#"
        split("\n") | map(select(length > 0) | split("\t")
          | {name: .[0], url: (.[1] // ""), options: (.[2] // "")})"#;

const APPS_JQ: &str = r#"
        split("\n") | map(select(length > 0) | split("\t")
          | {id: .[0], branch: (.[1] // ""), origin: (.[2] // ""), installation: (.[3] // "")})"#;

/// `x=$(flatpak ARGS 2>/dev/null | jq -R -s -c PROG) || x='[]'`
fn flatpak_rows(args: &[&str], prog: &str) -> Vec<u8> {
    let mut f = Command::new("flatpak");
    f.args(args);
    let (st, o) = run::pipeline(
        vec![Stage { cmd: f, quiet: true }, stage(crate::jq::SELF, &[OsStr::new(crate::jq::ARG), OsStr::new("-R"), OsStr::new("-s"), OsStr::new("-c"), OsStr::new(prog)])],
        Input::Inherit,
        Output::Capture,
    );
    if st == 0 {
        subst(&o)
    } else {
        b"[]".to_vec()
    }
}

fn flatpak_json() -> (i32, Vec<u8>) {
    if !common::have("flatpak") {
        return (0, b"null".to_vec());
    }
    let remotes = flatpak_rows(&["remotes", "--columns=name,url,options"], REMOTES_JQ);
    let apps = flatpak_rows(&["list", "--app", "--columns=application,branch,origin,installation"], APPS_JQ);
    let mut f = Command::new("flatpak");
    f.args(["list", "--runtime", "--columns=application"]);
    let (_, n) = run::pipeline(
        vec![Stage { cmd: f, quiet: true }, stage("grep", &[OsStr::new("-c"), OsStr::new(".")])],
        Input::Inherit,
        Output::Capture,
    );
    let or = |v: Vec<u8>, d: &[u8]| if v.is_empty() { d.to_vec() } else { v };
    let (remotes, apps, n) = (or(remotes, b"[]"), or(apps, b"[]"), or(subst(&n), b"0"));
    run::capture(
        &mut jq(&[
            OsStr::new("-n"),
            OsStr::new("-c"),
            OsStr::new("--argjson"),
            OsStr::new("r"),
            os(&remotes),
            OsStr::new("--argjson"),
            OsStr::new("a"),
            os(&apps),
            OsStr::new("--argjson"),
            OsStr::new("n"),
            os(&n),
            OsStr::new("{remotes: $r, apps: $a, app_count: ($a | length), runtime_count: $n}"),
        ]),
        None,
        false,
    )
}

/// The redaction pass, over every string in the finished document.
/// Literal split/join rather than regex for the identifying values: a
/// hostname carries dots, and a regex built from one would match more than
/// the hostname. (JQ_REDACT as bash hands it to jq, word for word.)
const JQ_REDACT: &str = r##"
  def lit(a; b): if (a | length) == 0 then . else split(a) | join(b) end;
  def scrub:
      # Secrets by shape, first, before the username pass can split an
      # address or a token around "<user>". An HTTP credential keeps its
      # scheme: "Authorization: Bearer abc" used to lose only the word
      # "Bearer" to the key rule below, and the token after it survived.
      gsub("(?<k>\\b(bearer|basic)\\s+)[A-Za-z0-9._~+/=-]{8,}"; "\(.k)<redacted>"; "i")
    # Authorization with any other scheme (Token, ApiKey, Digest...): the
    # scheme stays, the rest goes
    | gsub("(?<k>authorization[\"'=: ]+(?!(?:bearer|basic)\\s)(?:[A-Za-z-]+\\s+)?)(?!<redacted>)[^\\s\"',;]+"; "\(.k)<redacted>"; "i")
    # a password in a URL (scheme://user:password@host)
    | gsub("(?<k>\\b[a-z][a-z0-9+.-]*://[^/\\s:@]+:)[^/\\s@]+@"; "\(.k)<redacted>@"; "i")
    # Tokens whose prefix says what they are, wherever they sit: GitHub,
    # GitLab, OpenAI/Anthropic-style sk- keys, Slack, AWS access key ids.
    | gsub("\\b(gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}|glpat-[A-Za-z0-9_-]{20,}|sk-[A-Za-z0-9_-]{20,}|xox[abprs]-[A-Za-z0-9-]{10,}|AKIA[0-9A-Z]{16})"; "<redacted>")
    # A JWT: three base64url parts, the first always "eyJ" ({"...).
    | gsub("\\beyJ[A-Za-z0-9_-]{8,}\\.[A-Za-z0-9_-]{8,}\\.[A-Za-z0-9_-]{8,}"; "<redacted>")
    # An email address needs a dotted domain ending in letters. A systemd
    # instance unit has the same shape (user@1000.service, getty@tty1.service),
    # so a unit-type suffix is never a top-level domain here; and user@host
    # with no dot, as a shell prompt prints it, is left alone.
    | gsub("[A-Za-z0-9._%+-]+@(?:[A-Za-z0-9-]+\\.)+(?!(?:service|socket|timer|target|mount|automount|slice|scope|path|device|swap)\\b)[A-Za-z]{2,}\\b"; "<email>")
      # a HOME of "/" would otherwise turn every slash into a tilde
    | lit(if ($home | length) > 1 then $home else "" end; "~")
    | reduce ($users[] | select(length > 0)) as $u (.;
        lit("/var/home/" + $u; "~") | lit("/home/" + $u; "~")
        | if ($u | length) >= 3 and ($u | test("^[a-z_][a-z0-9_-]*$"))
          then gsub("\\b" + $u + "\\b"; "<user>") else . end)
    # The hostname as a whole name only, never inside another word: a machine
    # called "pulsar" must not turn "pulsar-nvidia" into "<hostname>-nvidia".
    # Names that identify nobody and occur all over this report (the Fedora
    # fallback "fedora", localhost) are not redacted at all: on a stock
    # install they mangled the base image, the remotes and the manifest.
    | if ($host | length) == 0 or ($host | ascii_downcase | IN("fedora", "localhost", "localhost.localdomain", "pulsar", "silverblue", "toolbox"))
      then .
      else gsub("(?<![A-Za-z0-9_-])" + ($host | gsub("(?<c>[.*+?^${}()|\\[\\]\\\\])"; "\\\(.c)")) + "(?![A-Za-z0-9_-])"; "<hostname>")
      end
    # The value after a key, unless it is a credential scheme the first rule
    # already handled ("Authorization: Bearer <redacted>" stays readable).
    # A key may be one word of a longer name: AWS_SECRET_ACCESS_KEY,
    # GITHUB_TOKEN, SECRET_KEY.
    | gsub("(?<k>[A-Za-z0-9_]*(token|secret|passw(or)?d|api[_-]?key|access[_-]?key|private[_-]?key|bearer)[A-Za-z0-9_]*[\"'=: ]+)(?!<redacted>)(?!(?:bearer|basic)\\s)[^\\s\"',;]+"; "\(.k)<redacted>"; "i")
    | gsub("\\b([0-9a-fA-F]{2}:){5}[0-9a-fA-F]{2}\\b"; "<mac>")
    | gsub("\\b(?!127\\.)([0-9]{1,3}\\.){3}[0-9]{1,3}\\b"; "<ipv4>");
  walk(if type == "string" then scrub else . end)"##;

const ASSEMBLE_JQ: &str = r#"
        { report: { schema: 1, tool: ("pulsar " + $version),
                    generated: (now | floor | todate), journal_lines: $lines,
                    note: "hostname, username, home path, MAC/IPv4, email addresses and secret-shaped values are redacted; best effort" },
          doctor: $doctor, status: $status, manifest: $manifest,
          units: { failed_system: $fsys, failed_user: $fusr },
          journal: { system: $jsys, user: $jusr },
          graphics: $gfx, flatpak: $fp }
        + (if $cr == null then {} else {crash: $cr} end)"#;

const USERS_JQ: &str = r#"split("\n") | map(select(length > 0 and . != "root")) | unique"#;

const TEXT_JQ: &str = r#"
      def rows(f): if (f | length) == 0 then "  (none)" else (f[] | "  " + .) end;
      "pulsar report  \(.report.generated)  (\(.report.tool))",
      "", "doctor: \(if .doctor.ok then "no failures" elif .doctor == null then "unavailable" else "failures" end)",
      rows([.doctor.checks[]? | "\(.status)\t\(.id)\t\(.summary)"]),
      "", "deployments",
      rows([.status.deployments[]? | "\(if .booted then "booted" elif .staged then "staged" else "-" end)\t\(.version // "?")\t\(if .pinned then "pinned" else "" end)"]),
      "", "image: \(.manifest.image // "?") \(.manifest.variant // "") \(.manifest.version // "?")",
      "kernel: \(.graphics.kernel)  tainted: \(.graphics.tainted)  nvidia: \(.graphics.nvidia_driver // "-")",
      rows([.graphics.display_devices[]? | "\(.slot)  \(.id)  driver=\(.driver)"]),
      "", "failed units",
      rows([(.units.failed_system[]? | "system  " + .), (.units.failed_user[]? | "user    " + .)]),
      "", "journal (warning+, this boot)",
      rows([(.journal.system.lines[]?, .journal.user.lines[]?) | "\(.time)  \(.unit)  \(.message)"]),
      (if .journal.system.note then "  note: \(.journal.system.note)" else empty end),
      "", "flatpak: \(.flatpak.app_count // 0) apps, \(.flatpak.runtime_count // 0) runtimes",
      rows([.flatpak.remotes[]? | "remote \(.name)  \(.url)  \(.options)"]),
      (if .crash then
        "", "crash: \(.crash.executable // "?")  pid \(.crash.pid // "?")  \(.crash.signal // "")",
        "  \(.crash.time // "")  package: \(.crash.package // "-")  unit: \(.crash.unit // "-")",
        rows(.crash.stack // []),
        rows([.crash.journal[]? | "\(.time)  \(.message)"])
       else empty end),
      "", .report.note"#;

/// `[ "$lines" -ge 1 ] && [ "$lines" -le 500 ]`: bash's test reads the
/// number (common::test_int); one past 64 bits is its "integer expected",
/// and the test fails.
fn lines_in_range(lines: &str) -> bool {
    common::test_int(lines).is_some_and(|n| (1..=500).contains(&n))
}

/// pulsar report [--text] [--lines N] [--crash <pid|latest>]
pub fn cmd_report(args: &[OsString]) -> ! {
    let mut text = false;
    let mut lines: Vec<u8> = b"50".to_vec();
    let mut crash: Vec<u8> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_bytes();
        match a {
            b"--text" => text = true,
            b"--crash" => {
                if i + 1 >= args.len() {
                    die("--crash wants a PID or 'latest'");
                }
                i += 1;
                crash = args[i].as_bytes().to_vec();
            }
            b"--lines" => {
                if i + 1 >= args.len() {
                    die("--lines wants a number");
                }
                i += 1;
                lines = args[i].as_bytes().to_vec();
            }
            b"-h" | b"--help" => {
                out(HELP);
                exit(0)
            }
            _ if a.starts_with(b"--crash=") => crash = a[8..].to_vec(),
            _ if a.starts_with(b"--lines=") => lines = a[8..].to_vec(),
            _ => die(&format!("'report' does not take '{}' (see: pulsar report --help)", String::from_utf8_lossy(a))),
        }
        i += 1;
    }
    if lines.is_empty() || !lines.iter().all(u8::is_ascii_digit) {
        die("--lines wants a number");
    }
    // A cap, not a default: the point is a summary someone will read, and a
    // thousand lines of journal is where tokens and addresses hide.
    if !lines_in_range(std::str::from_utf8(&lines).unwrap_or("")) {
        die("--lines must be 1..500");
    }

    let me = crate::front::self_path();
    let doctor = json_or_null(Command::new("env").arg("NO_COLOR=1").arg(&me).args(["doctor", "--json"]));
    let status = if common::have("rpm-ostree") {
        let s = json_or_null(Command::new("rpm-ostree").args(["status", "--json"]));
        let prog = format!("if . == null then null else {STATUS_JQ} end");
        let (st, o) = capture(&mut jq(&[OsStr::new("-c"), OsStr::new(&prog)]), Some(&s), false);
        errexit(st);
        o
    } else {
        b"null".to_vec()
    };
    let manifest = json_or_null(Command::new(&me).args(["manifest", "--json", "--no-logo"]));
    let fsys = subst(&failed_units_json(&[]));
    let fusr = subst(&failed_units_json(&["--user"]));
    let jsys = subst(&journal_json("system", &lines, &fsys));
    let jusr = subst(&journal_json("user", &lines, &fusr));
    let (st, gfx) = graphics_json();
    errexit(st);
    let gfx = subst(&gfx);
    let (st, fp) = flatpak_json();
    errexit(st);
    let fp = subst(&fp);
    // Resolved before the crash's JSON: a PID that isn't one of yours ends
    // the report, with no crash-less report printed.
    let mut cr = b"null".to_vec();
    if !crash.is_empty() {
        let cpid = crash_resolve(&crash);
        let (st, c) = crash_json(&cpid);
        errexit(st);
        cr = subst(&c);
    }

    let host: Vec<u8> = match std::env::var_os("PULSAR_REPORT_HOSTNAME") {
        Some(h) if !h.is_empty() => h.as_bytes().to_vec(),
        _ => cat("/proc/sys/kernel/hostname").unwrap_or_default(),
    };
    // Never "root": under sudo it is id -un, and redacting the word turned
    // `root=UUID=...` on the kernel command line into `<user>=UUID=...`.
    let (_, me_user) = capture(Command::new("id").arg("-un"), None, true);
    let mut ul = me_user;
    ul.push(b'\n');
    ul.extend_from_slice(std::env::var_os("SUDO_USER").unwrap_or_default().as_bytes());
    ul.push(b'\n');
    let (st, users) = capture(&mut jq(&[OsStr::new("-R"), OsStr::new("-s"), OsStr::new("-c"), OsStr::new(USERS_JQ)]), Some(&ul), false);
    errexit(st);

    let version = common::version();
    let home = std::env::var_os("HOME").unwrap_or_default();
    let assemble = stage(crate::jq::SELF, &[OsStr::new(crate::jq::ARG), 
            OsStr::new("-n"),
            OsStr::new("-c"),
            OsStr::new("--arg"),
            OsStr::new("version"),
            OsStr::new(&version),
            OsStr::new("--argjson"),
            OsStr::new("lines"),
            os(&lines),
            OsStr::new("--argjson"),
            OsStr::new("doctor"),
            os(&doctor),
            OsStr::new("--argjson"),
            OsStr::new("status"),
            os(&status),
            OsStr::new("--argjson"),
            OsStr::new("manifest"),
            os(&manifest),
            OsStr::new("--argjson"),
            OsStr::new("fsys"),
            os(&fsys),
            OsStr::new("--argjson"),
            OsStr::new("fusr"),
            os(&fusr),
            OsStr::new("--argjson"),
            OsStr::new("jsys"),
            os(&jsys),
            OsStr::new("--argjson"),
            OsStr::new("jusr"),
            os(&jusr),
            OsStr::new("--argjson"),
            OsStr::new("gfx"),
            os(&gfx),
            OsStr::new("--argjson"),
            OsStr::new("fp"),
            os(&fp),
            OsStr::new("--argjson"),
            OsStr::new("cr"),
            os(&cr),
            OsStr::new(ASSEMBLE_JQ),
        ],
    );
    let redact = stage(crate::jq::SELF, &[OsStr::new(crate::jq::ARG), 
            OsStr::new("-c"),
            OsStr::new("--arg"),
            OsStr::new("home"),
            &home,
            OsStr::new("--arg"),
            OsStr::new("host"),
            os(&host),
            OsStr::new("--argjson"),
            OsStr::new("users"),
            os(&users),
            OsStr::new(JQ_REDACT),
        ],
    );
    let (st, js) = run::pipeline(vec![assemble, redact], Input::Inherit, Output::Capture);
    if st != 0 {
        die("could not assemble the report");
    }
    let mut js = subst(&js);
    js.push(b'\n');

    let render = if text { stage(crate::jq::SELF, &[OsStr::new(crate::jq::ARG), OsStr::new("-r"), OsStr::new(TEXT_JQ)]) } else { stage(crate::jq::SELF, &[OsStr::new(crate::jq::ARG), OsStr::new(".")]) };
    let (st, _) = run::pipeline(vec![render], Input::Bytes(js), Output::Inherit);
    exit(st)
}

// ---------------------------------------------------------------------------
// pulsar crashes ignore [list | add <pattern> | remove <pattern>]
// ---------------------------------------------------------------------------

const CRASHES_USAGE: &str = "usage: pulsar crashes [ignore [list | add <pattern> | remove <pattern>]]";

/// pulsar crashes ignore ... and --help. The bare command is doctor's
/// crashes check (front.rs sends it to doctor.rs), never this.
pub fn cmd_crashes(args: &[OsString]) -> ! {
    let a = |i: usize| args.get(i).map(|s| s.as_bytes()).unwrap_or(b"");
    match a(0) {
        b"ignore" => {}
        b"-h" | b"--help" => {
            out(&format!(
                "{CRASHES_USAGE}\n  with no arguments: this boot's crashes (pulsar doctor crashes)\n  ignore: programs whose crashes and GPU faults are not announced. A name\n  matches that program wherever it ran from; a pattern with a / matches the\n  end of its path.\n"
            ));
            exit(0)
        }
        _ => die(CRASHES_USAGE),
    }
    let act = if a(1).is_empty() { &b"list"[..] } else { a(1) };
    let pat = a(2);
    let file = crash_ignore_file();
    let p = String::from_utf8_lossy(pat);
    match act {
        b"list" => {
            let listed = common::nonempty_os(&file)
                && run::status(crate::filters::program("grep").args(["-qvE", "^[[:space:]]*(#|$)"]).arg(&file)) == 0;
            if listed {
                exit(run::status(crate::filters::program("grep").args(["-vE", "^[[:space:]]*(#|$)"]).arg(&file)));
            }
            out_echo(b"nothing ignored: every crash is announced\n");
            exit(0)
        }
        b"add" => {
            if pat.is_empty() {
                die("usage: pulsar crashes ignore add <pattern>");
            }
            let (_, d) = capture(Command::new("dirname").arg(&file), None, false);
            errexit(run::status(Command::new("mkdir").arg("-p").arg(os(&d))));
            if run::status_quiet(crate::filters::program("grep").args(["-qxF", "--"]).arg(os(pat)).arg(&file)) == 0 {
                out_echo(&[b"already ignored: ", pat, b"\n"].concat());
                exit(0);
            }
            append(&file, &[pat, b"\n"].concat());
            out_echo(&[b"ignoring crashes of ", pat, b" (undo: pulsar crashes ignore remove ", pat, b")\n"].concat());
            exit(0)
        }
        b"remove" => {
            if pat.is_empty() {
                die("usage: pulsar crashes ignore remove <pattern>");
            }
            if run::status_quiet(crate::filters::program("grep").args(["-qxF", "--"]).arg(os(pat)).arg(&file)) != 0 {
                die(&format!("not on the list: {p}"));
            }
            let mut template = file.clone();
            template.push(".XXXXXX");
            let (st, tmp) = capture(Command::new("mktemp").arg(template), None, false);
            errexit(st);
            if let Some(f) = err_file(&tmp) {
                run::status(crate::filters::program("grep").args(["-vxF", "--"]).arg(os(pat)).arg(&file).stdout(f));
            }
            errexit(run::status(Command::new("mv").arg("-f").arg(os(&tmp)).arg(&file)));
            out_echo(&[b"crashes of ", pat, b" are announced again\n"].concat());
            exit(0)
        }
        _ => die(CRASHES_USAGE),
    }
}

/// `printf ... >> file`: created 0666 less the umask, or appended to. A
/// failure is bash's: the reason, and exit 1.
fn append(path: &OsStr, data: &[u8]) {
    use std::io::Write;
    let r = std::fs::OpenOptions::new().append(true).create(true).open(path);
    if let Err(e) = r.and_then(|mut f| f.write_all(data)) {
        eprintln!("pulsar: {}: {}", path.to_string_lossy(), common::strerror(&e));
        exit(1);
    }
}

// ---------------------------------------------------------------------------
// doctor crashes --notify: once per program per boot, not once per crash
// (a service that aborts every hundred minutes is one piece of news, not
// fourteen). Only when there is an agent to hand it to: without one this
// would be a crash nagger, and `pulsar doctor` already lists them.
// ---------------------------------------------------------------------------

/// What a click on a crash notification runs, in a transient unit of its
/// own: Ask (the agent on the crash, in a terminal) or Ignore this (that
/// program's crashes are not announced again, by its name: a Proton
/// update moves the path, not the name). $1 the Ask button, $2 title, $3
/// body, $4 the ask command, $5 this CLI, $6 the program's name.
const CRASH_NOTIFY_SH: &str = r#"a=$(notify-send --app-name=Pulsar --icon=dialog-warning --action=ask="$1" --action=ignore="Ignore this" "$2" "$3") || exit 0
case "$a" in
    ask) exec ptyxis -s --new-window -d "$HOME" -x "$4" ;;
    ignore) exec "$5" crashes ignore add "$6" ;;
esac"#;

/// `${A_DESC%% (*}`: an agent's description up to its " (".
pub fn desc_short(desc: &str) -> &str {
    desc.find(" (").map_or(desc, |i| &desc[..i])
}

/// crash_ignored for one program, the list read as bash read it: a list
/// that is a folder ends the run at set -u's unset $pat (status 1).
pub fn crash_ignored_now(exe: &[u8]) -> bool {
    match ignore_patterns() {
        Ok(p) => crash_ignored(&p, exe),
        Err(()) => exit(1),
    }
}

/// `printf '%s\n' "$x" | awk -F'\t' -v <var> '<prog>'` with its output
/// where `to` says; the pipeline's status.
fn awk_tab(x: &[u8], var: &[u8], prog: &str, to: Output) -> (i32, Vec<u8>) {
    run::pipeline(
        vec![stage("awk", &[OsStr::new(r"-F\t"), OsStr::new("-v"), os(var), OsStr::new(prog)])],
        Input::Bytes([x, b"\n"].concat()),
        to,
    )
}

/// crashes_notify: the status it returns (its last command's), which
/// doctor's errexit reads.
pub fn crashes_notify() -> i32 {
    // agent=$(agent_default_name 2>/dev/null) || return 0; agent_row || return 0
    let Some(agent) = crate::agents::agent_default_name() else { return 0 };
    let Some(row) = crate::agents::agent_row(&agent) else { return 0 };
    let us = crate::update::update_state();
    let state = format!("{us}/crash-notified");
    let boot = cat(&common::env_or("PULSAR_BOOT_ID_FILE", "/proc/sys/kernel/random/boot_id"))
        .unwrap_or_else(|| b"unknown".to_vec());
    let bopt = [&b"b="[..], &boot].concat();
    // "<boot> TAB <program>": a program's path can have spaces in it
    let mut seen: Vec<u8> = Vec::new();
    if common::readable(&state) {
        let mut c = crate::filters::program("awk");
        c.args([OsStr::new(r"-F\t"), OsStr::new("-v"), os(&bopt), OsStr::new("$1 == b"), OsStr::new(&state)]);
        let (st, s) = capture(&mut c, None, false);
        errexit(st);
        seen = s;
    }
    let rows = subst(&crash_rows(""));
    if rows.is_empty() {
        return 0;
    }
    // newest crash per program, newest first
    let (_, rev) = run::pipeline(vec![stage("tac", &[])], Input::Bytes([&rows[..], b"\n"].concat()), Output::Capture);
    let mut fresh: Vec<Vec<u8>> = Vec::new();
    for line in read_lines(&rev) {
        let f = read_tab_fields(line, 4);
        let (pid, exe) = (&f[0], &f[3]);
        let eopt = [&b"e="[..], exe].concat();
        if awk_tab(&seen, &eopt, "$2 == e { f = 1 } END { exit !f }", Output::Inherit).0 == 0 {
            continue;
        }
        // case " ${fresh[*]-} " in *" ${exe} "*) continue
        let joined = [&b" "[..], &fresh.join(&b' '), b" "].concat();
        let needle = [&b" "[..], exe, b" "].concat();
        if joined.windows(needle.len()).any(|w| w == &needle[..]) {
            continue;
        }
        fresh.push(exe.clone());
        seen.extend_from_slice(&[&b"\n"[..], &boot, b"\t", exe].concat());
        // name=$(basename "$exe"): no --, and its failure ends the run
        let (st, name) = common::basename_cmd(&[exe], false);
        errexit(st);
        crash_notify_one(pid, &name, exe, &row.desc);
    }
    if fresh.is_empty() {
        return 0;
    }
    // mkdir -p "$UPDATE_STATE" && printf '%s\n' "$seen" | awk ... > "$state"
    let st = run::status(Command::new("mkdir").args(["-p", &us]));
    if st != 0 {
        return st;
    }
    match std::fs::OpenOptions::new().write(true).create(true).truncate(true).open(&state) {
        Ok(f) => awk_tab(&seen, &bopt, "$1 == b", Output::File(f)).0,
        Err(e) => {
            eprintln!("pulsar: {state}: {}", common::strerror(&e));
            1
        }
    }
}

fn crash_notify_one(pid: &[u8], name: &[u8], exe: &[u8], desc: &str) {
    let d = desc_short(desc);
    let title = [name, b" crashed"].concat();
    let body = format!("Ask {d} opens a terminal with a redacted report of the crash.");
    if !common::have("notify-send") {
        return;
    }
    // The click has to outlive this oneshot unit, so the waiting
    // notification runs as a transient unit of its own. Without
    // systemd-run it still says so, just without the button.
    if !common::have("systemd-run") {
        run::status(
            Command::new("notify-send")
                .args(["--app-name=Pulsar", "--icon=dialog-warning"])
                .arg(os(&title))
                .arg(os(&[&b"Details: pulsar agent ask --crash "[..], pid].concat())),
        );
        return;
    }
    // self=$(realpath "$SELF"), an errexit point
    let (st, me) = capture(Command::new("realpath").arg(crate::front::self_path()), None, false);
    errexit(st);
    let ask = [&me[..], b" agent ask --crash ", pid].concat();
    let unit = [&b"--unit=pulsar-crash-"[..], pid].concat();
    let (_, base) = common::basename_cmd(&[b"--", exe], false);
    let mut c = Command::new("systemd-run");
    c.args(["--user", "--collect", "--quiet"])
        .arg(os(&unit))
        .args(["--", "sh", "-c", CRASH_NOTIFY_SH, "sh", &format!("Ask {d}")])
        .arg(os(&title))
        .arg(&body)
        .arg(os(&ask))
        .arg(os(&me))
        .arg(os(&base))
        .stderr(Stdio::null());
    run::status(&mut c);
}
