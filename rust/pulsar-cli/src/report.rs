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
//! finished document in one pass (report_prog.rs), so a source added later
//! cannot forget it.
//!
//! Each source reads the machine's files itself and asks the programs that
//! know the rest, by name (journalctl, systemctl, coredumpctl, flatpak,
//! rpm-ostree, mokutil, lspci, id), and doctor and manifest through
//! pulsar run again (this program). Values travel as bytes: a path or a
//! name that isn't UTF-8 is still itself. A source that fails only changes
//! what its section holds; a section that is no JSON leaves no report.
//!
//! `pulsar crashes` with no arguments is doctor's crashes check
//! (doctor.rs), which reads the list with this file's crash_rows and
//! crash_unignored.
//!
//! `doctor crashes --notify` runs doctor's check, then crashes_notify here:
//! once per program per boot, with an Ask button for the user's agent.
//!
//! The GPU-fault watcher is doctor.rs's.

use crate::common::{self, die, exit_unless_ok, exit, out};
// what a command printed, without the newlines at its end
use crate::run::{self, trimmed_bytes};
// the report's parts on JSON, and the redaction
use crate::report_prog as prog;
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::process::{Command, Stdio};

fn os(b: &[u8]) -> &OsStr {
    OsStr::from_bytes(b)
}

/// A command's status, and what it printed without the newlines at its end.
fn capture(c: &mut Command, input: Option<&[u8]>, quiet: bool) -> (i32, Vec<u8>) {
    let (st, o) = run::capture(c, input, quiet);
    (st, trimmed_bytes(&o))
}

/// A value as one line of JSON.
fn line(v: &crate::jv::Value) -> Vec<u8> {
    format!("{}\n", crate::jv::compact(v)).into_bytes()
}

/// What a file holds, the newlines at its end off; None when it can't be
/// read.
fn value(path: &str) -> Option<Vec<u8>> {
    std::fs::read(path).ok().map(|b| trimmed_bytes(&b))
}

/// Text as its lines; a last one with no newline counts, and no text is no
/// line.
fn lines_of(text: &[u8]) -> impl Iterator<Item = &[u8]> {
    let n = if text.is_empty() { 0 } else { usize::MAX };
    text.strip_suffix(b"\n").unwrap_or(text).split(|&c| c == b'\n').take(n)
}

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
/// PULSAR_CRASH_IGNORE names the file; else it is pulsar/crash-ignore under
/// XDG_CONFIG_HOME, or under ~/.config. The variables' bytes as they are: a
/// path that isn't UTF-8 is still that path.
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

/// White space off both ends: the locale's (iswspace) for text that
/// decodes, the C library's isspace byte by byte otherwise.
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

/// Every line of a file's bytes, the last one too without its newline;
/// NUL bytes dropped.
fn read_lines_all(data: &[u8]) -> Vec<Vec<u8>> {
    let mut v: Vec<Vec<u8>> = data.split(|&c| c == b'\n').map(|l| l.iter().copied().filter(|&c| c != 0).collect()).collect();
    if data.is_empty() || data.ends_with(b"\n") {
        v.pop();
    }
    v
}

/// The whole lines: a last one with no newline is left out.
fn read_lines(data: &[u8]) -> Vec<&[u8]> {
    let mut v: Vec<&[u8]> = data.split(|&c| c == b'\n').collect();
    v.pop();
    v
}

/// The first `n` tab-separated fields of a line. Tabs at either end go and
/// a run of them is one separator, so an empty field is no field and the
/// ones after it move up; the last takes the rest. NUL bytes dropped.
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
/// readable. Err when it is a folder: one line saying so, and whoever
/// wanted the patterns ends.
fn ignore_patterns() -> Result<Option<Vec<Vec<u8>>>, ()> {
    let f = crash_ignore_file();
    if !common::readable_os(&f) {
        return Ok(None);
    }
    let data = match std::fs::read(&f) {
        Ok(d) => d,
        Err(e) if e.raw_os_error() == Some(libc::EISDIR) => {
            eprintln!("pulsar: {}: {}", f.to_string_lossy(), e);
            return Err(());
        }
        Err(e) => {
            // it can't be read after all: no patterns
            eprintln!("pulsar: {}: {}", f.to_string_lossy(), e);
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
            if std::path::Path::new(OsStr::from_bytes(exe)).file_name().is_some_and(|n| n.as_bytes() == &pat[..]) {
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

/// crash_unignored, and 1 where reading the list ended it (doctor's
/// crashes check ends there too), else 0.
pub fn crash_unignored_st(rows: &[u8]) -> (Vec<u8>, i32) {
    let mut out = Vec::new();
    for line in read_lines(rows) {
        let f = read_tab_fields(line, 4);
        if f[0].is_empty() {
            continue;
        }
        // the list is read again for each crash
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
        // when this boot started: the number after "btime" in /proc/stat
        let stat = std::fs::read(&stat).unwrap_or_default();
        let blank = |c: &u8| matches!(c, b' ' | b'\t');
        let btime: Vec<&[u8]> = lines_of(&stat)
            .filter(|l| l.split(blank).find(|w| !w.is_empty()) == Some(&b"btime"[..]))
            .map(|l| l.split(blank).filter(|w| !w.is_empty()).nth(1).unwrap_or(&[]))
            .collect();
        let btime = trimmed_bytes(&btime.join(&b'\n'));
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
    let (_, js) = run::capture(&mut list, None, true);
    prog::crash_rows(&js, &uid).into_bytes()
}

/// latest | <pid> -> a pid of this user's that coredumpctl knows; the
/// report ends there otherwise, saying so.
fn crash_resolve(want: &[u8]) -> Vec<u8> {
    let w = String::from_utf8_lossy(want);
    if want == b"latest" {
        // the newest row's pid
        let rows = trimmed_bytes(&crash_rows(""));
        let last = rows.rsplit(|&c| c == b'\n').next().unwrap_or(&[]);
        let pid = last.split(|&c| c == b'\t').next().unwrap_or(&[]).to_vec();
        if pid.is_empty() {
            die("no crashes this boot (older ones: coredumpctl list, then --crash <pid>)");
        }
        return pid;
    }
    if want.is_empty() || !want.iter().all(u8::is_ascii_digit) {
        die(&format!("--crash wants a PID or 'latest' (got: {w})"));
    }
    let rows = crash_rows("all");
    if !lines_of(&rows).any(|l| l.split(|&c| c == b'\t').next() == Some(want)) {
        die(&format!("no crash of yours with PID {w} (see: coredumpctl list)"));
    }
    want.to_vec()
}

/// coredumpctl's "Name: value" lines up to its Message, as name <TAB>
/// value, a line each.
fn crash_fields(info: &[u8]) -> Vec<u8> {
    let named = regex::bytes::Regex::new("^ *[A-Z][A-Za-z ]*: ").expect("a pattern");
    let mut out = Vec::new();
    for l in info.split(|&c| c == b'\n').filter(|l| named.is_match(l)) {
        let l = &l[l.iter().position(|&c| c != b' ').unwrap_or(0)..];
        let at = l.windows(2).position(|w| w == b": ").unwrap_or(l.len());
        if &l[..at] == b"Message" {
            break;
        }
        out.extend_from_slice(&[&l[..at], b"\t", l.get(at + 2..).unwrap_or(&[]), b"\n"].concat());
    }
    trimmed_bytes(&out)
}

/// The crashing thread's frames: the lines after the first "Stack trace of
/// thread" up to a blank one, 40 at most, without their indent.
fn crash_frames(info: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let (mut inside, mut n) = (false, 0);
    for l in info.split(|&c| c == b'\n') {
        if l.windows(21).any(|w| w == b"Stack trace of thread") {
            inside = true;
        } else if inside && l.iter().all(|&c| c == b' ') {
            break;
        } else if inside && n < 40 {
            out.extend_from_slice(&l[l.iter().position(|&c| c != b' ').unwrap_or(0)..]);
            out.push(b'\n');
            n += 1;
        }
    }
    trimmed_bytes(&out)
}

/// One crash as JSON: what coredumpctl says about it, the crashing
/// thread's frames (the first trace it prints), and that process's journal
/// lines; null for one coredumpctl can't show.
fn crash_json(pid: &[u8]) -> Vec<u8> {
    let (st, info) = capture(Command::new("coredumpctl").args(["-1", "info", "--no-pager"]).arg(os(pid)), None, true);
    if st != 0 {
        return b"null".to_vec();
    }
    let fields = crash_fields(&info);
    let frames = crash_frames(&info);
    // the crash's own boot: a PID from another boot is another process, and
    // this boot's lines for it would be that process's
    let boot = fields.split(|&c| c == b'\n').find_map(|l| l.strip_prefix(b"Boot ID\t")).unwrap_or(&[]);
    let boot = boot.split(|&c| c == b'\t').next().unwrap_or(&[]).to_vec();
    let mut which: Vec<&OsStr> = vec![OsStr::new("-b")];
    if !boot.is_empty() && boot.iter().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(c)) {
        which.push(os(&boot));
    }
    let mut pidarg = OsString::from("_PID=");
    pidarg.push(os(pid));
    let mut jc = Command::new("journalctl");
    jc.args(&which).args(["--no-pager", "-o", "json"]).arg(&pidarg).args(["-n", "30"]);
    // its lines, or none where journalctl fails or prints what isn't its JSON
    let (st, entries) = run::capture(&mut jc, None, true);
    let journal = if st == 0 { crate::jv::values(&entries).and_then(|e| prog::crash_journal(&e)) } else { None };
    let journal = journal.unwrap_or_else(|| crate::jv::json!([]));
    line(&prog::crash(&String::from_utf8_lossy(&fields), &String::from_utf8_lossy(&frames), journal))
}

// ---------------------------------------------------------------------------
// the report's sources
// ---------------------------------------------------------------------------

/// A JSON value from a command, or null when the command fails or prints
/// something that is not JSON. One broken source must not cost the others.
fn json_or_null(c: &mut Command) -> Vec<u8> {
    let (_, o) = capture(c, None, true);
    if !o.is_empty() {
        if crate::jv::holds(&o) {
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
    let (_, o) = run::capture(&mut sc, None, true);
    // a unit's name: the first word of its line, where that has a dot in it
    let names: Vec<crate::jv::Value> = String::from_utf8_lossy(&o)
        .split('\n')
        .filter_map(|l| l.split([' ', '\t']).find(|w| !w.is_empty()))
        .filter(|w| w.contains('.'))
        .map(Into::into)
        .collect();
    line(&crate::jv::Value::Array(names))
}

/// A journal section: system or user, a line cap, and a JSON array of
/// extra units. -o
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
    // the failed units: each name, a line
    let units: String = crate::jv::values(extra)
        .unwrap_or_default()
        .iter()
        .flat_map(|v| crate::jv::items_opt(v).into_iter().map(|u| format!("{}\n", crate::jv::raw(u))).collect::<Vec<_>>())
        .collect();
    for u in read_lines(units.as_bytes()) {
        let u: Vec<u8> = u.iter().copied().filter(|&c| c != 0).collect();
        if !u.is_empty() {
            args.push(sel.into());
            args.push(os(&u).into());
        }
    }
    // What journalctl says on stderr is kept in a file of its own, gone
    // when this is done.
    let kept = tempfile::NamedTempFile::new().and_then(|t| Ok((t.reopen()?, t)));
    let (o, said) = match kept {
        Ok((f, t)) => {
            let o = capture(Command::new("journalctl").args(&args).stderr(f), None, false).1;
            (o, std::fs::read(t.path()).unwrap_or_default())
        }
        Err(e) => {
            eprintln!("pulsar: {}: {e}", std::env::temp_dir().display());
            (Vec::new(), Vec::new())
        }
    };
    // A user outside wheel/adm/systemd-journal does not get an error:
    // journalctl opens their own journal and only hints that the rest is
    // hidden. That hint counts too, or an empty section reads as "no
    // warnings".
    let said = String::from_utf8_lossy(&said).to_lowercase();
    let hidden = ["insufficient permissions", "permission denied", "not seeing messages from other users"];
    let mut note = String::new();
    if hidden.iter().any(|w| said.contains(w)) {
        note = format!(
            "the {scope} journal is not readable by this user; run as root or join the wheel, adm or systemd-journal group"
        );
    }
    match crate::jv::values(&o).and_then(|e| prog::journal(&e, &note)) {
        Some(j) => line(&j),
        None => br#"{"lines":[],"note":"journal output could not be parsed"}"#.to_vec(),
    }
}

/// One row per display-class PCI device, in bus order. With lspci, the
/// bracketed marketing name; without, the vendor:device pair. Its output,
/// and whether it found one. Nothing it runs says anything.
fn gpu_names() -> (Vec<u8>, bool) {
    let mut out = Vec::new();
    let mut found = false;
    if common::have("lspci") {
        // lspci -mm quotes its fields: the class is the second piece
        // between quotes, the device's name the sixth
        let (_, o) = run::capture(Command::new("lspci").arg("-mm"), None, true);
        let display = [&b"VGA compatible controller"[..], b"3D controller", b"Display controller"];
        for l in o.split(|&c| c == b'\n') {
            let f: Vec<&[u8]> = l.split(|&c| c == b'"').collect();
            let class = f.get(1).copied().unwrap_or(&[]);
            if !display.iter().any(|k| class.windows(k.len()).any(|w| w == *k)) {
                continue;
            }
            let mut d: Vec<u8> = f.get(5).copied().unwrap_or(&[]).iter().copied().filter(|&c| c != 0).collect();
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
        // the devices by slot, sorted by its bytes
        for line in common::matches("/sys/bus/pci/devices", "*") {
            if value(&format!("{line}/class")).unwrap_or_default().starts_with(b"0x03") {
                out.extend_from_slice(&value(&format!("{line}/vendor")).unwrap_or_default());
                out.push(b':');
                out.extend_from_slice(&value(&format!("{line}/device")).unwrap_or_default());
                out.push(b'\n');
                found = true;
            }
        }
    }
    (out, found)
}

fn graphics_json() -> Vec<u8> {
    let kernel = value("/proc/sys/kernel/osrelease").unwrap_or_default();
    let taint = value("/proc/sys/kernel/tainted").unwrap_or_default();
    let cmdline = value("/proc/cmdline").unwrap_or_default();
    let nv = value("/sys/module/nvidia/version").unwrap_or_default();
    let mut sb = Vec::new();
    if common::have("mokutil") {
        // its first line
        let (st, o) = run::capture(Command::new("mokutil").arg("--sb-state"), None, true);
        if st == 0 {
            sb = o.split(|&c| c == b'\n').next().unwrap_or(&[]).to_vec();
        }
    }
    // One entry per display-class device with the driver actually bound to
    // it, which is the fact lspci alone does not give.
    let mut devs: Vec<crate::jv::Value> = Vec::new();
    // (by slot, sorted by its bytes)
    for d in common::matches("/sys/bus/pci/devices", "*") {
        let Some(cls) = value(&format!("{d}/class")) else { continue };
        if !cls.starts_with(b"0x03") {
            continue;
        }
        let slot = d.rsplit('/').next().unwrap_or("").to_string();
        let mut id = value(&format!("{d}/vendor")).unwrap_or_default();
        id.push(b':');
        id.extend_from_slice(&value(&format!("{d}/device")).unwrap_or_default());
        // the driver: the name of what the device's `driver` link points at
        let link = std::fs::read_link(format!("{d}/driver")).ok();
        let drv = link.and_then(|l| l.file_name().map(|n| n.as_bytes().to_vec())).unwrap_or_default();
        let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
        devs.push(crate::jv::json!({"slot": slot, "id": text(&id), "driver": text(&drv)}));
    }
    let (names, found) = gpu_names();
    let names = if found { prog::lines(&names) } else { Vec::new() };
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    line(&prog::graphics(&text(&kernel), &text(&taint), &text(&cmdline), &text(&nv), &text(&sb), names.into(), devs.into()))
}

/// What `flatpak <args>` lists, its columns under these names; nothing
/// where flatpak fails.
fn flatpak_rows(args: &[&str], names: &[&str]) -> crate::jv::Value {
    let mut f = Command::new("flatpak");
    f.args(args);
    let (st, o) = run::capture(&mut f, None, true);
    if st == 0 {
        prog::table(&o, names)
    } else {
        crate::jv::json!([])
    }
}

fn flatpak_json() -> Vec<u8> {
    if !common::have("flatpak") {
        return b"null".to_vec();
    }
    let remotes = flatpak_rows(&["remotes", "--columns=name,url,options"], &["name", "url", "options"]);
    let apps = flatpak_rows(&["list", "--app", "--columns=application,branch,origin,installation"], &["id", "branch", "origin", "installation"]);
    // the runtimes: a line each
    let (_, o) = run::capture(Command::new("flatpak").args(["list", "--runtime", "--columns=application"]), None, true);
    let runtimes = o.split(|&c| c == b'\n').filter(|l| !l.is_empty()).count();
    let count = apps.as_array().map_or(0, Vec::len);
    line(&crate::jv::json!({"remotes": remotes, "apps": apps, "app_count": count, "runtime_count": runtimes}))
}

/// Whether --lines is 1 to 500. Digits past 64 bits are no number: that is
/// said, and it isn't.
fn lines_in_range(lines: &str) -> bool {
    common::int_or_say(lines).is_some_and(|n| (1..=500).contains(&n))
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
    let doctor = json_or_null(Command::new(&me).env("NO_COLOR", "1").args(["doctor", "--json"]));
    let status = if common::have("rpm-ostree") {
        let s = json_or_null(Command::new("rpm-ostree").args(["status", "--json"]));
        // its fields that matter, of each value; null stays null
        let (st, o) = crate::jv::each(crate::jv::values(&s), |v| {
            Some(vec![crate::jv::compact(&if v.is_null() { crate::jv::Value::Null } else { crate::system::status_fields(v)? })])
        });
        if st != 0 {
            eprintln!("pulsar: rpm-ostree status --json: not read as the JSON it should be");
        }
        exit_unless_ok(st);
        trimmed_bytes(o.as_bytes())
    } else {
        b"null".to_vec()
    };
    let manifest = json_or_null(Command::new(&me).args(["manifest", "--json", "--no-logo"]));
    let fsys = trimmed_bytes(&failed_units_json(&[]));
    let fusr = trimmed_bytes(&failed_units_json(&["--user"]));
    let jsys = trimmed_bytes(&journal_json("system", &lines, &fsys));
    let jusr = trimmed_bytes(&journal_json("user", &lines, &fusr));
    let gfx = trimmed_bytes(&graphics_json());
    let fp = trimmed_bytes(&flatpak_json());
    // Resolved before the crash's JSON: a PID that isn't one of yours ends
    // the report, with no crash-less report printed.
    let mut cr = b"null".to_vec();
    if !crash.is_empty() {
        let cpid = crash_resolve(&crash);
        cr = trimmed_bytes(&crash_json(&cpid));
    }

    let host: Vec<u8> = match std::env::var_os("PULSAR_REPORT_HOSTNAME") {
        Some(h) if !h.is_empty() => h.as_bytes().to_vec(),
        _ => value("/proc/sys/kernel/hostname").unwrap_or_default(),
    };
    // Never "root": under sudo it is id -un, and redacting the word turned
    // `root=UUID=...` on the kernel command line into `<user>=UUID=...`.
    let (_, me_user) = capture(Command::new("id").arg("-un"), None, true);
    let mut ul = me_user;
    ul.push(b'\n');
    ul.extend_from_slice(std::env::var_os("SUDO_USER").unwrap_or_default().as_bytes());
    ul.push(b'\n');
    let users = prog::users(&ul);

    // each section is the JSON its source made; one that isn't JSON leaves
    // no report
    let part = |b: &[u8]| crate::jv::only(b);
    let text_of = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    let home = std::env::var_os("HOME").unwrap_or_default();
    let doc = (|| {
        let parts = prog::Parts {
            lines: part(&lines)?,
            doctor: part(&doctor)?,
            status: part(&status)?,
            manifest: part(&manifest)?,
            failed_system: part(&fsys)?,
            failed_user: part(&fusr)?,
            journal_system: part(&jsys)?,
            journal_user: part(&jusr)?,
            graphics: part(&gfx)?,
            flatpak: part(&fp)?,
            crash: part(&cr)?,
        };
        let mut doc = prog::assemble(&common::version(), chrono::Utc::now().timestamp(), parts);
        prog::Scrub::new(&text_of(home.as_bytes()), &text_of(&host), &users)?.walk(&mut doc);
        Some(doc)
    })();
    let Some(doc) = doc else { die("could not assemble the report") };

    if text {
        let mut lines = Vec::new();
        let ok = prog::text(&doc, &mut lines).is_some();
        for l in &lines {
            out(&format!("{l}\n"));
        }
        exit(if ok { 0 } else { 5 })
    }
    out(&format!("{}\n", crate::jv::pretty(&doc)));
    exit(0)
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
            // the patterns: every line that is neither blank nor a comment
            let noise = regex::bytes::Regex::new("^[[:space:]]*(#|$)").expect("a pattern");
            let text = if common::nonempty_os(&file) { std::fs::read(&file).unwrap_or_default() } else { Vec::new() };
            let patterns: Vec<&[u8]> = lines_of(&text).filter(|l| !noise.is_match(l)).collect();
            if patterns.is_empty() {
                common::out_bytes(b"nothing ignored: every crash is announced\n");
            } else {
                common::out_bytes(&[&patterns.join(&b'\n')[..], b"\n"].concat());
            }
            exit(0)
        }
        b"add" => {
            if pat.is_empty() {
                die("usage: pulsar crashes ignore add <pattern>");
            }
            if let Some(d) = std::path::Path::new(&file).parent() {
                common::or_die(std::fs::create_dir_all(d), &d.to_string_lossy());
            }
            if on_list(&file, pat) {
                common::out_bytes(&[b"already ignored: ", pat, b"\n"].concat());
                exit(0);
            }
            append(&file, &[pat, b"\n"].concat());
            common::out_bytes(&[b"ignoring crashes of ", pat, b" (undo: pulsar crashes ignore remove ", pat, b")\n"].concat());
            exit(0)
        }
        b"remove" => {
            use std::io::Write;
            if pat.is_empty() {
                die("usage: pulsar crashes ignore remove <pattern>");
            }
            if !on_list(&file, pat) {
                die(&format!("not on the list: {p}"));
            }
            let name = file.to_string_lossy();
            // the list without those lines, its other bytes as they were
            // (a last line gets the newline it lacked)
            let text = common::or_die(std::fs::read(&file), &name);
            let mut kept: Vec<u8> = Vec::new();
            for l in lines_of(&text).filter(|l| !pat.split(|&c| c == b'\n').any(|p| p == *l)) {
                kept.extend_from_slice(l);
                kept.push(b'\n');
            }
            // Written beside the list, then moved over it in one step. The
            // new list is the user's alone to read (0600).
            let dir = std::path::Path::new(&file).parent().filter(|d| !d.as_os_str().is_empty());
            let put = tempfile::NamedTempFile::new_in(dir.unwrap_or(std::path::Path::new("."))).and_then(|mut t| {
                t.write_all(&kept)?;
                t.persist(&file).map_err(|e| e.error)?;
                Ok(())
            });
            common::or_die(put, &name);
            common::out_bytes(&[b"crashes of ", pat, b" are announced again\n"].concat());
            exit(0)
        }
        _ => die(CRASHES_USAGE),
    }
}

/// Whether a line of the list is the pattern (any of its lines, for a
/// pattern of several).
fn on_list(file: &OsStr, pat: &[u8]) -> bool {
    let Ok(text) = std::fs::read(file) else { return false };
    let found = lines_of(&text).any(|l| pat.split(|&c| c == b'\n').any(|p| p == l));
    found
}

/// Adds to the end of a file, created 0666 less the umask where there is
/// none. A failure is one line saying why, and exit 1.
fn append(path: &OsStr, data: &[u8]) {
    use std::io::Write;
    let r = std::fs::OpenOptions::new().append(true).create(true).open(path);
    if let Err(e) = r.and_then(|mut f| f.write_all(data)) {
        eprintln!("pulsar: {}: {}", path.to_string_lossy(), e);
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

/// An agent's description up to its first " (".
pub fn desc_short(desc: &str) -> &str {
    desc.find(" (").map_or(desc, |i| &desc[..i])
}

/// crash_ignored for one program. A list that can't be read (a folder)
/// ends the run, status 1.
pub fn crash_ignored_now(exe: &[u8]) -> bool {
    match ignore_patterns() {
        Ok(p) => crash_ignored(&p, exe),
        Err(()) => exit(1),
    }
}

/// crashes_notify: 0, or the status doctor ends with where the state can't
/// be kept.
pub fn crashes_notify() -> i32 {
    // only with an agent to hand the crash to
    let Some(agent) = crate::agents::agent_default_name() else { return 0 };
    let Some(row) = crate::agents::agent_row(&agent) else { return 0 };
    let us = crate::update::update_state();
    let state = format!("{us}/crash-notified");
    let boot = value(&common::env_or("PULSAR_BOOT_ID_FILE", "/proc/sys/kernel/random/boot_id"))
        .unwrap_or_else(|| b"unknown".to_vec());
    // The state: "<boot> TAB <program>" a line (a program's path can have
    // spaces in it). Only this boot's lines are read, and kept.
    let this_boot = |text: &[u8]| -> Vec<u8> {
        let mut out = Vec::new();
        for l in text.split(|&c| c == b'\n').filter(|l| l.split(|&c| c == b'\t').next() == Some(&boot[..])) {
            out.extend_from_slice(l);
            out.push(b'\n');
        }
        out
    };
    // (a state that can't be read holds none; keeping it, below, says why)
    let text = std::fs::read(&state).unwrap_or_default();
    let mut seen = trimmed_bytes(&this_boot(text.strip_suffix(b"\n").unwrap_or(&text)));
    let rows = trimmed_bytes(&crash_rows(""));
    if rows.is_empty() {
        return 0;
    }
    // newest crash per program, newest first
    let mut fresh: Vec<Vec<u8>> = Vec::new();
    for line in rows.split(|&c| c == b'\n').rev() {
        let f = read_tab_fields(line, 4);
        let (pid, exe) = (&f[0], &f[3]);
        // announced this boot already
        if seen.split(|&c| c == b'\n').any(|l| l.split(|&c| c == b'\t').nth(1).unwrap_or(&[]) == &exe[..]) {
            continue;
        }
        // or earlier in this run
        let joined = [&b" "[..], &fresh.join(&b' '), b" "].concat();
        let needle = [&b" "[..], exe, b" "].concat();
        if joined.windows(needle.len()).any(|w| w == &needle[..]) {
            continue;
        }
        fresh.push(exe.clone());
        seen.extend_from_slice(&[&b"\n"[..], &boot, b"\t", exe].concat());
        let name = std::path::Path::new(OsStr::from_bytes(exe)).file_name().map(|n| n.as_bytes().to_vec()).unwrap_or_default();
        crash_notify_one(pid, &name, exe, &row.desc);
    }
    if fresh.is_empty() {
        return 0;
    }
    if let Err(e) = std::fs::create_dir_all(&us) {
        eprintln!("pulsar: {us}: {e}");
        return 1;
    }
    match std::fs::write(&state, this_boot(&seen)) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("pulsar: {state}: {e}");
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
    // this program's own file, links followed: the unit runs it by that path
    let me = crate::front::self_path();
    let me = common::or_die(std::fs::canonicalize(&me), &me.to_string_lossy()).into_os_string().into_vec();
    let ask = [&me[..], b" agent ask --crash ", pid].concat();
    let unit = [&b"--unit=pulsar-crash-"[..], pid].concat();
    let base = std::path::Path::new(OsStr::from_bytes(exe)).file_name().map(|n| n.as_bytes().to_vec()).unwrap_or_default();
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
