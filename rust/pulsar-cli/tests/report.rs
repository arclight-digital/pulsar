//! pulsar report and pulsar crashes (src/report.rs), run as a program, as
//! tests/pulsar.bats runs them; each case named after the bats case it
//! stands for. The PATH is a folder of stand-ins and a folder of links to
//! exactly the harmless tools the report runs, never /usr/bin or /bin.
//! journalctl, systemctl, coredumpctl, rpm-ostree and flatpak are
//! stand-ins that write down what they were asked; jq is
//! tests/stand-in/jq-report, which knows only the report's programs, word
//! for word. doctor and manifest go through pulsar run again, which hands
//! them to the bash CLI: here a stand-in that answers both. Every child
//! runs with no core dumps.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};

const BIN: &str = env!("CARGO_BIN_EXE_pulsar");
const JQ: &str = include_str!("stand-in/jq-report");
const JQ_REDACT: &str = include_str!("stand-in/jq-report.redact");
/// jq for `pulsar manifest --json` and `pulsar doctor --json`, which the
/// report runs as pulsar again: their own groups' stand-ins, which
/// jq-report hands what it doesn't know (JQ_NEXT)
const SYSTEM_JQ: &str = include_str!("stand-in/system-jq");
const SHARED_JQ: &str = include_str!("stand-in/jq");
const JQ_DOCTOR: &str = include_str!("stand-in/jq-doctor");

/// The harmless tools the report and the stand-ins run.
const TOOLS: &[&str] = &[
    "sh", "bash", "cat", "sed", "tail", "head", "mkdir", "mv", "rm", "mktemp", "basename", "dirname", "env", "id",
    "getent", "awk", "cut", "grep", "uname", "readlink", "realpath", "python3", "sort", "uniq", "tr", "paste",
    "stat",
];

static N: AtomicU32 = AtomicU32::new(0);

struct T {
    dir: PathBuf,
    env: Vec<(String, String)>,
}

struct R {
    status: i32,
    out: String,
    err: String,
}

impl R {
    /// what bats' `run` puts in $output (stdout, then stderr)
    fn all(&self) -> String {
        format!("{}{}", self.out, self.err)
    }
    fn json(&self) -> Json {
        Json::parse(&self.out).unwrap_or_else(|| panic!("not JSON: {}", self.all()))
    }
}

fn write_exe(p: &Path, body: &str) {
    fs::write(p, body).unwrap();
    fs::set_permissions(p, fs::Permissions::from_mode(0o755)).unwrap();
}

fn find_tool(name: &str) -> Option<PathBuf> {
    ["/usr/bin", "/bin", "/usr/sbin", "/sbin"].iter().map(|d| Path::new(d).join(name)).find(|p| p.exists())
}

// The journal's lines, stuffed with exactly what must not survive: the
// hostname, the user, the home folder, a token, an address and a MAC.
const JOURNALCTL: &str = r#"#!/bin/sh
echo "$*" >> "$JOURNAL_LOG"
case " $* " in *" _PID="*) printf '{"__REALTIME_TIMESTAMP":"1790000000000000","PRIORITY":"6","MESSAGE":"pid line"}\n'; exit 0 ;; esac
if [ -n "${R_LINES:-}" ]; then
    case " $* " in *" --user "*) exit 0 ;; esac
    while IFS= read -r m; do
        python3 -I -c 'import json, sys; print(json.dumps({"__REALTIME_TIMESTAMP": "1790000000000000", "UNIT": "broken.service", "PRIORITY": "3", "MESSAGE": sys.argv[1]}))' "$m"
    done < "$R_LINES"
    exit 0
fi
case " $* " in *" --user "*) unit=gamescale-reconcile.service; key=USER_UNIT ;; *) unit=broken.service; key=UNIT ;; esac
printf '{"__REALTIME_TIMESTAMP":"1790000000000000","%s":"%s","PRIORITY":"3","MESSAGE":"%s: failed for %s in %s/project token=hunter2 from 192.168.1.20 via aa:bb:cc:dd:ee:ff"}\n' \
    "$key" "$unit" "$R_HOST" "$R_USER" "$HOME"
"#;

const SYSTEMCTL: &str = r#"#!/bin/sh
[ -n "${NO_USER_BUS:-}" ] && case "$*" in *--user*) exit 1 ;; esac
case " $* " in
    *" --failed "*)
        case " $* " in *" --user "*) echo "gamescale-reconcile.service loaded failed failed x" ;;
                       *) echo "broken.service loaded failed failed Broken" ;; esac ;;
    *) exit 0 ;;
esac
"#;

const RPM_OSTREE: &str = r#"#!/bin/sh
echo '{"deployments":[{"booted":true,"version":"44.1","pinned":false,"container-image-reference":"ostree-image-signed:docker://quay.io/fedora/fedora-silverblue:44","secret-field":"x"}]}'
"#;

const FLATPAK: &str = r#"#!/bin/sh
case "$*" in
    remotes*) printf 'flathub\thttps://dl.flathub.org/repo/\tsystem\n' ;;
    *--app*) printf 'org.mozilla.firefox\tstable\tflathub\tsystem\n' ;;
    *--runtime*) printf 'org.freedesktop.Platform\n' ;;
esac
"#;

// what coredumpctl prints for a real wireplumber abort: two threads, the
// crashing one first
const COREDUMPCTL: &str = r#"#!/bin/sh
case "$*" in
    *list*) [ -s "$CRASH_LIST" ] || { echo "No coredumps found." >&2; exit 1; }; cat "$CRASH_LIST" ;;
    *info*) cat <<'INFO'
           PID: 404 (wireplumber)
           UID: 1000 (someone)
        Signal: 6 (ABRT)
     Timestamp: Sun 2026-09-27 13:16:10 MDT (2h 36min ago)
       Boot ID: 5c1f0e2ad9b44e7fa3c2b1d0e9f8a7b6
  Command Line: /usr/bin/wireplumber
    Executable: /usr/bin/wireplumber
     User Unit: wireplumber.service
       Package: wireplumber/0.5.17-1.fc44
       Message: Process 404 (wireplumber) of user 1000 dumped core.

                Module libdbus-1.so.3 from rpm dbus-1.16.0-1.fc44.x86_64
                Stack trace of thread 404:
                #0  0x00007f34cb7bfccc __pthread_kill_implementation (libc.so.6 + 0x74ccc)
                #1  0x00007f34bd360f37 dbus_bus_add_match (libdbus-1.so.3 + 0xff37)

                Stack trace of thread 405:
                #0  0x00007f34cb83f37d syscall (libc.so.6 + 0xf437d)
INFO
    # a process with many threads: about 300 KB more, past a pipe's 64
    [ -z "${BIG_INFO:-}" ] || awk 'BEGIN { for (t = 0; t < 120; t++) {
        printf "\n                Stack trace of thread %d:\n", 500 + t
        for (f = 0; f < 40; f++) printf "                #%d  0x00007f34cb83f37d syscall (libc.so.6 + 0xf437d)\n", f } }'
    ;;
esac
"#;

// the bash CLI, which nothing the report runs is handed to any more
const PULSAR_SH: &str = r#"#!/bin/sh
for a in "$@"; do printf 'arg=%s\n' "$a"; done >> "$SH_LOG"
echo handed
"#;

// the free space doctor's disk check reads (tests/doctor.rs's df)
const DF: &str = "#!/bin/sh\ncase \"$*\" in\n    *-B1*pcent,avail*) printf 'Use%%        Avail\\n %s%% %s\\n' 50 100000000000 ;;\n    *) printf 'Avail\\n%s\\n' 100000000000 ;;\nesac\n";

// the baked manifest `pulsar manifest --json` gives back (the front's own)
const MANIFEST: &str =
    r#"{"image":"pulsar","variant":"vanilla","version":"44.20260805.0","base":"quay.io/fedora/fedora-silverblue:44"}"#;

impl T {
    fn new() -> T {
        let dir = std::env::temp_dir()
            .join(format!("pulsar-report-test.{}.{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        let _ = fs::remove_dir_all(&dir);
        for d in ["stub", "tools", "home", "state", "tmp"] {
            fs::create_dir_all(dir.join(d)).unwrap();
        }
        for t in TOOLS {
            if let Some(p) = find_tool(t) {
                std::os::unix::fs::symlink(p, dir.join("tools").join(t)).unwrap();
            }
        }
        let mut t = T { dir, env: Vec::new() };
        t.stub("jq", JQ);
        fs::write(t.p("stub/jq-report.redact"), JQ_REDACT).unwrap();
        t.stub("pulsar-sh", PULSAR_SH);
        t.stub("system-jq", SYSTEM_JQ);
        let doctor_jq =
            SHARED_JQ.replacen("\nif prog not in PROGRAMS:", &format!("\n{JQ_DOCTOR}\nif prog not in PROGRAMS:"), 1);
        t.stub("doctor-jq", &doctor_jq);
        let next = format!("{}:{}", t.s("stub/system-jq"), t.s("stub/doctor-jq"));
        t.set("JQ_NEXT", &next);
        fs::write(t.p("manifest.json"), MANIFEST).unwrap();
        let m = t.s("manifest.json");
        t.set("PULSAR_MANIFEST", &m);
        // doctor --json, also pulsar run again: every path it reads from
        // the machine a fixture here, as tests/doctor.rs has them, so its
        // checks come out the same on every machine
        t.stub("df", DF);
        for (k, v) in [
            ("PULSAR_DF", "stub/df"),
            ("PULSAR_UPDATE_STATE", "state"),
            ("PULSAR_SCHED_EXT", "sched_ext"),
            ("PULSAR_SCX_SUPPORTED", "scx-supported"),
            ("PULSAR_GAMEMODE_INI", "gamemode.ini"),
            ("PULSAR_GAMEMODE_DEFAULT_INI", "usr-gamemode.ini"),
            ("PULSAR_LIMITS_DIR", "limits.d"),
            ("PULSAR_LIMITS_CONF", "limits.conf"),
            ("PULSAR_FLATPAKS_LIST", "flatpaks.list"),
            ("PULSAR_PROC_MODULES", "modules"),
            ("PULSAR_SYS_PCI", "pci"),
            ("PULSAR_NVIDIA_VERSION_FILE", "nvidia-version"),
            ("PULSAR_NVIDIA_CTK", "nvidia-ctk"),
            ("PULSAR_SELINUX_BOOLEANS", "booleans"),
            ("PULSAR_NVIDIA_PARAMS", "params"),
            ("PULSAR_SYSTEM_CLI", "usr-bin-pulsar"),
            ("PULSAR_BOOT_ID_FILE", "boot_id"),
            ("PULSAR_CRASH_IGNORE", "crash-ignore"),
            ("TMPDIR", "tmp"),
        ] {
            let p = t.s(v);
            t.set(k, &p);
        }
        let cdi = format!("{} {}", t.s("etc-cdi"), t.s("run-cdi"));
        t.set("PULSAR_CDI_DIRS", &cdi);
        fs::write(t.p("modules"), "").unwrap();
        fs::write(t.p("boot_id"), "boot-a\n").unwrap();
        t.stub("journalctl", JOURNALCTL);
        t.stub("systemctl", SYSTEMCTL);
        t.stub("rpm-ostree", RPM_OSTREE);
        t.stub("flatpak", FLATPAK);
        t.set("R_HOST", "myhost-x");
        t.set("PULSAR_REPORT_HOSTNAME", "myhost-x");
        t.set("R_USER", "probeuser");
        t.set("SUDO_USER", "probeuser");
        t
    }

    /// crash_env: coredumpctl with two wireplumber aborts and a foo
    /// segfault of ours, and one crash of someone else's
    fn crashes(&mut self) {
        self.stub("coredumpctl", COREDUMPCTL);
        let me = unsafe { libc::getuid() };
        fs::write(
            self.p("crashes.json"),
            format!(
                r#"[{{"time":1,"pid":101,"uid":{me},"sig":6,"exe":"/usr/bin/wireplumber"}},
{{"time":2,"pid":202,"uid":{me},"sig":11,"exe":"/usr/bin/foo"}},
{{"time":3,"pid":303,"uid":4242,"sig":11,"exe":"/usr/bin/theirs"}},
{{"time":4,"pid":404,"uid":{me},"sig":6,"exe":"/usr/bin/wireplumber"}}]"#
            ),
        )
        .unwrap();
        let (l, i) = (self.s("crashes.json"), self.s("crash-ignore"));
        self.set("CRASH_LIST", &l);
        self.set("PULSAR_CRASH_IGNORE", &i);
    }

    fn p(&self, rel: &str) -> PathBuf {
        self.dir.join(rel)
    }

    fn s(&self, rel: &str) -> String {
        self.p(rel).to_string_lossy().into_owned()
    }

    fn stub(&self, name: &str, body: &str) {
        write_exe(&self.p("stub").join(name), body);
    }

    fn set(&mut self, k: &str, v: &str) {
        self.env.retain(|(a, _)| a != k);
        self.env.push((k.into(), v.into()));
    }

    fn unset(&mut self, k: &str) {
        self.env.retain(|(a, _)| a != k);
    }

    fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.p(rel)).unwrap_or_default()
    }

    fn run(&self, args: &[&str]) -> R {
        self.run_with(args, &[], Stdio::piped())
    }

    /// run, with variables whose values aren't UTF-8, and stdout where given
    fn run_with(&self, args: &[&str], extra: &[(&str, &std::ffi::OsStr)], stdout: Stdio) -> R {
        let mut c = Command::new(BIN);
        c.args(args).env_clear();
        c.env("PATH", format!("{}:{}", self.s("stub"), self.s("tools")));
        c.env("HOME", self.s("home"));
        c.env("LANG", "C.UTF-8");
        c.env("PULSAR_SH", self.s("stub/pulsar-sh"));
        c.env("SH_LOG", self.s("sh.log"));
        c.env("JQ_LOG", self.s("jq.log"));
        c.env("JOURNAL_LOG", self.s("journal.log"));
        c.env("PULSAR_RELEASE_FILE", self.s("release"));
        c.env("PULSAR_PROC_STAT", self.s("stat"));
        for (k, v) in &self.env {
            c.env(k, v);
        }
        for (k, v) in extra {
            c.env(k, v);
        }
        c.current_dir(&self.dir).stdin(Stdio::null()).stdout(stdout).stderr(Stdio::piped());
        unsafe {
            c.pre_exec(|| {
                let none = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
                libc::setrlimit(libc::RLIMIT_CORE, &none);
                Ok(())
            });
        }
        let o = c.spawn().unwrap().wait_with_output().unwrap();
        R {
            status: o.status.code().unwrap_or(128 + std::os::unix::process::ExitStatusExt::signal(&o.status).unwrap_or(0)),
            out: String::from_utf8_lossy(&o.stdout).into_owned(),
            err: String::from_utf8_lossy(&o.stderr).into_owned(),
        }
    }
}

impl Drop for T {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// Just enough JSON to read the report back: the toolchain has no jq, and
/// the tests take no crates.
#[derive(Debug, Clone, PartialEq)]
enum Json {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    fn parse(s: &str) -> Option<Json> {
        let b = s.as_bytes();
        let mut i = 0;
        let v = Self::value(b, &mut i)?;
        Self::ws(b, &mut i);
        (i == b.len()).then_some(v)
    }
    fn ws(b: &[u8], i: &mut usize) {
        while *i < b.len() && b" \t\r\n".contains(&b[*i]) {
            *i += 1;
        }
    }
    fn value(b: &[u8], i: &mut usize) -> Option<Json> {
        Self::ws(b, i);
        match *b.get(*i)? {
            b'{' => {
                *i += 1;
                let mut o = Vec::new();
                Self::ws(b, i);
                if b.get(*i) == Some(&b'}') {
                    *i += 1;
                    return Some(Json::Obj(o));
                }
                loop {
                    Self::ws(b, i);
                    let Json::Str(k) = Self::value(b, i)? else { return None };
                    Self::ws(b, i);
                    (b.get(*i) == Some(&b':')).then_some(())?;
                    *i += 1;
                    o.push((k, Self::value(b, i)?));
                    Self::ws(b, i);
                    match b.get(*i)? {
                        b',' => *i += 1,
                        b'}' => {
                            *i += 1;
                            return Some(Json::Obj(o));
                        }
                        _ => return None,
                    }
                }
            }
            b'[' => {
                *i += 1;
                let mut a = Vec::new();
                Self::ws(b, i);
                if b.get(*i) == Some(&b']') {
                    *i += 1;
                    return Some(Json::Arr(a));
                }
                loop {
                    a.push(Self::value(b, i)?);
                    Self::ws(b, i);
                    match b.get(*i)? {
                        b',' => *i += 1,
                        b']' => {
                            *i += 1;
                            return Some(Json::Arr(a));
                        }
                        _ => return None,
                    }
                }
            }
            b'"' => {
                *i += 1;
                let mut s = Vec::new();
                loop {
                    match *b.get(*i)? {
                        b'"' => {
                            *i += 1;
                            return Some(Json::Str(String::from_utf8(s).ok()?));
                        }
                        b'\\' => {
                            *i += 1;
                            let c = *b.get(*i)?;
                            *i += 1;
                            match c {
                                b'n' => s.push(b'\n'),
                                b't' => s.push(b'\t'),
                                b'r' => s.push(b'\r'),
                                b'b' => s.push(8),
                                b'f' => s.push(12),
                                b'u' => {
                                    let h = std::str::from_utf8(b.get(*i..*i + 4)?).ok()?;
                                    *i += 4;
                                    let c = char::from_u32(u32::from_str_radix(h, 16).ok()?).unwrap_or('\u{fffd}');
                                    s.extend_from_slice(c.to_string().as_bytes());
                                }
                                c => s.push(c),
                            }
                        }
                        c => {
                            s.push(c);
                            *i += 1;
                        }
                    }
                }
            }
            b't' if b[*i..].starts_with(b"true") => {
                *i += 4;
                Some(Json::Bool(true))
            }
            b'f' if b[*i..].starts_with(b"false") => {
                *i += 5;
                Some(Json::Bool(false))
            }
            b'n' if b[*i..].starts_with(b"null") => {
                *i += 4;
                Some(Json::Null)
            }
            _ => {
                let st = *i;
                while *i < b.len() && b"+-.0123456789eE".contains(&b[*i]) {
                    *i += 1;
                }
                std::str::from_utf8(&b[st..*i]).ok()?.parse().ok().map(Json::Num)
            }
        }
    }
    /// `.a.b[0]`, by path; Null for what isn't there
    fn at(&self, path: &str) -> Json {
        let mut v = self.clone();
        for k in path.split('.').filter(|k| !k.is_empty()) {
            v = match (v, k.parse::<usize>()) {
                (Json::Arr(a), Ok(n)) => a.get(n).cloned().unwrap_or(Json::Null),
                (Json::Obj(o), _) => o.into_iter().find(|(x, _)| x == k).map(|(_, v)| v).unwrap_or(Json::Null),
                _ => Json::Null,
            }
        }
        v
    }
    fn has(&self, k: &str) -> bool {
        matches!(self, Json::Obj(o) if o.iter().any(|(x, _)| x == k))
    }
    fn str(&self) -> &str {
        match self {
            Json::Str(s) => s,
            _ => "",
        }
    }
    fn len(&self) -> usize {
        match self {
            Json::Arr(a) => a.len(),
            Json::Obj(o) => o.len(),
            _ => 0,
        }
    }
}

fn strs(v: &Json) -> Vec<String> {
    match v {
        Json::Arr(a) => a.iter().map(|x| x.str().to_string()).collect(),
        _ => Vec::new(),
    }
}

// ---------------------------------------------------------------------------
// report: the privacy contract, bounded journal reads, redaction of the
// machine's and the user's identity, nothing from the environment
// ---------------------------------------------------------------------------

#[test]
fn report_is_one_json_document_with_every_section() {
    let t = T::new();
    let r = t.run(&["report"]);
    assert_eq!(r.status, 0, "{}", r.all());
    let j = r.json();
    assert_eq!(j.at("report.schema"), Json::Num(1.0));
    for k in ["doctor", "status", "manifest", "units", "journal", "graphics", "flatpak"] {
        assert!(j.has(k), "no .{k}");
    }
    assert!(!j.has("crash"));
    assert_eq!(strs(&j.at("units.failed_system")), ["broken.service"]);
    assert_eq!(strs(&j.at("units.failed_user")), ["gamescale-reconcile.service"]);
    assert_eq!(j.at("status.deployments.0.version").str(), "44.1");
    // STATUS_JQ's fields only
    assert!(!j.at("status.deployments.0").has("secret-field"));
    assert_eq!(j.at("journal.system.lines.0.unit").str(), "broken.service");
    assert_eq!(j.at("journal.system.lines.0.time").str(), "2026-09-21T14:13:20Z");
    assert_eq!(j.at("journal.user.lines.0.unit").str(), "gamescale-reconcile.service");
    // doctor's own JSON: what `pulsar doctor --json` prints here
    let d = t.run(&["doctor", "--json"]);
    assert_eq!(j.at("doctor"), d.json(), "{}", d.all());
    assert_eq!(j.at("doctor.checks.0.id").str(), "scheduler");
    assert_eq!(j.at("manifest.image").str(), "pulsar", "{}", r.err);
    assert_eq!(j.at("flatpak.apps.0.id").str(), "org.mozilla.firefox");
    assert_eq!(j.at("flatpak.runtime_count"), Json::Num(1.0));
    assert_eq!(j.at("report.tool").str(), "pulsar dev");
    // doctor and manifest are pulsar run again, the front's own: nothing
    // is handed to bash
    assert_eq!(t.read("sh.log"), "");
    // pretty-printed by jq .
    assert!(r.out.starts_with("{\n  \"report\": {\n"), "{}", r.out);
}

#[test]
fn report_never_reads_the_journal_unbounded_or_outside_the_images_units() {
    let t = T::new();
    let r = t.run(&["report"]);
    assert_eq!(r.status, 0, "{}", r.all());
    let log = t.read("journal.log");
    assert_eq!(
        log,
        "--no-pager -b -p warning -n 50 -o json -u pulsar-* -u greenboot* -u akmods* -u gamescale* -u broken.service\n\
         --no-pager -b -p warning -n 50 -o json --user --user-unit pulsar-* --user-unit greenboot* --user-unit akmods* --user-unit gamescale* --user-unit gamescale-reconcile.service\n"
    );
}

#[test]
fn report_lines_bounds_the_journal_and_is_capped() {
    let t = T::new();
    let r = t.run(&["report", "--lines", "7"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert!(t.read("journal.log").lines().all(|l| l.contains(" -n 7 ")));
    assert_eq!(r.json().at("report.journal_lines"), Json::Num(7.0));
    for (args, err) in [
        (vec!["report", "--lines", "100000"], "pulsar: --lines must be 1..500\n"),
        (vec!["report", "--lines=0"], "pulsar: --lines must be 1..500\n"),
        (vec!["report", "--lines", "501"], "pulsar: --lines must be 1..500\n"),
        (vec!["report", "--lines", "lots"], "pulsar: --lines wants a number\n"),
        (vec!["report", "--lines=+5"], "pulsar: --lines wants a number\n"),
        (vec!["report", "--lines="], "pulsar: --lines wants a number\n"),
    ] {
        let r = t.run(&args);
        assert_eq!((r.status, r.err.as_str()), (1, err), "{args:?}");
    }
    let r = t.run(&["report", "--lines", "500"]);
    assert_eq!(r.status, 0);
    // past what bash's test can read as a number: its complaint, then the cap
    let r = t.run(&["report", "--lines", "99999999999999999999"]);
    assert_eq!(
        (r.status, r.err.as_str()),
        (1, "pulsar: [: 99999999999999999999: integer expected\npulsar: --lines must be 1..500\n")
    );
}

#[test]
fn report_redacts_the_hostname_the_user_the_home_path_and_secrets() {
    let t = T::new();
    let r = t.run(&["report"]);
    assert_eq!(r.status, 0, "{}", r.all());
    for leak in ["myhost-x", "probeuser", &t.s("home"), "hunter2", "192.168.1.20", "aa:bb:cc:dd:ee:ff"] {
        assert!(!r.out.contains(leak), "leaked {leak}: {}", r.out);
    }
    let msg = r.json().at("journal.system.lines.0.message").str().to_string();
    assert_eq!(msg, "<hostname>: failed for <user> in ~/project token=<redacted> from <ipv4> via <mac>");
    // the jq programs and what they were given: home, host and the users
    // (never root), and the redaction last, over the whole document
    let jq = t.read("jq.log");
    let last_redact = jq.lines().filter(|l| l.contains("def scrub")).collect::<Vec<_>>();
    assert_eq!(last_redact.len(), 1);
    assert!(
        last_redact[0].starts_with(&format!(
            r#"["-c", "--arg", "home", "{}", "--arg", "host", "myhost-x", "--argjson", "users", "["#,
            t.s("home")
        )),
        "{}",
        last_redact[0]
    );
    assert!(last_redact[0].contains(r#"\"probeuser\""#) && !last_redact[0].contains(r#"\"root\""#));
}

// the secret-shaped lines of tests/fixtures/report-secrets.txt
const SECRETS: &str = "curl: Authorization: Bearer abcDEF1234567890xyz.tok rejected
proxy sent Basic dXNlcjpodW50ZXIyaHVudGVy
git: remote said ghp_AbCdEfGhIjKlMnOpQrStUvWxYz0123456789 is invalid
git: github_pat_11ABCDEFG0123456789_abcdefghijklmnopqrstuv expired
gitlab: glpat-AbCdEfGhIjKlMnOpQrSt refused
agent: key sk-ant-api03-AbCdEfGhIjKlMnOpQrStUvWx rejected
slack: xoxb-1234567890-abcdefghij failed
aws: AKIAIOSFODNN7EXAMPLE denied
session eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c
mail for jane.doe+pulsar@example.co.uk bounced
http: Authorization: Token tokEN0123456789abcdef refused
env: AWS_SECRET_ACCESS_KEY=wJalrXUtnFEMIK7MDENGbPxRfiCYEXAMPLEKEY set
env: GITHUB_TOKEN=plainvalue0123456789 and SECRET_KEY: hunter2hunter2
fetch https://deploy:s3cretPassw0rd@git.internal:8443/repo.git failed
";

// and those of report-keep.txt, which look close but must survive
const KEEP: &str = "Started user@1000.service - User Manager for UID 1000
getty@tty1.service: Deactivated successfully
pulsar-nvidia 44.20260928.0 sha256:8f2c1e0d9b7a6f5e4d3c2b1a0f9e8d7c6b5a4f3e2d1c0b9a8f7e6d5c4b3a2f1e
kernel 7.2.7-200.fc44.x86_64 mesa 25.2.3-1.fc44
ssh: connection to builder@vhelios closed
task-list: a skill with no key
fetch https://git.internal/repo.git ok
";

fn report_messages(t: &mut T, lines: &str) {
    fs::write(t.p("lines"), lines).unwrap();
    let l = t.s("lines");
    t.set("R_LINES", &l);
}

fn messages(r: &R) -> String {
    match r.json().at("journal.system.lines") {
        Json::Arr(a) => a.iter().map(|l| format!("{}\n", l.at("message").str())).collect(),
        _ => String::new(),
    }
}

#[test]
fn report_redacts_tokens_by_prefix_bearer_credentials_jwts_and_email_addresses() {
    let mut t = T::new();
    report_messages(&mut t, SECRETS);
    let r = t.run(&["report"]);
    assert_eq!(r.status, 0, "{}", r.all());
    for s in [
        "abcDEF1234567890xyz", "dXNlcjpodW50ZXIyaHVudGVy", "ghp_AbCdEf", "github_pat_11ABC", "glpat-AbCd", "sk-ant-api03",
        "xoxb-1234567890", "AKIAIOSFODNN7EXAMPLE", "eyJhbGciOiJIUzI1NiJ9", "jane.doe", "example.co.uk", "tokEN0123456789",
        "wJalrXUtnFEMI", "plainvalue0123", "hunter2hunter2", "s3cretPassw0rd",
    ] {
        assert!(!r.out.contains(s), "leaked: {s}");
    }
    let m = messages(&r);
    assert!(m.contains("Bearer <redacted>"), "{m}");
    assert!(m.contains("mail for <email> bounced"), "{m}");
    assert!(m.contains("Authorization: Token <redacted>"), "{m}");
    assert!(m.contains("https://deploy:<redacted>@"), "{m}");
}

#[test]
fn report_keeps_what_only_looks_like_a_secret_or_an_address() {
    let mut t = T::new();
    report_messages(&mut t, KEEP);
    let r = t.run(&["report"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert_eq!(messages(&r), KEEP);
}

#[test]
fn report_carries_nothing_from_the_environment() {
    let mut t = T::new();
    t.set("SOME_API_TOKEN", "do-not-print-me-7f3a");
    let r = t.run(&["report", "--text"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert!(!r.out.contains("do-not-print-me-7f3a"));
    let r = t.run(&["report"]);
    assert!(!r.out.contains("do-not-print-me-7f3a"));
}

#[test]
fn report_text_is_for_people_from_the_same_data() {
    let t = T::new();
    let r = t.run(&["report", "--text"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert!(r.out.starts_with("pulsar report  "), "{}", r.out);
    // doctor's rows, from what `pulsar doctor --json` prints here
    let d = t.run(&["doctor", "--json"]).json();
    let mut rows = String::new();
    if let Json::Arr(cs) = d.at("checks") {
        for c in cs {
            rows.push_str(&format!("  {}\t{}\t{}\n", c.at("status").str(), c.at("id").str(), c.at("summary").str()));
        }
    }
    let verdict = if d.at("ok") == Json::Bool(true) { "no failures" } else { "failures" };
    let want = format!("(pulsar dev)\n\ndoctor: {verdict}\n{rows}\ndeployments\n  booted\t44.1\t\n");
    assert!(rows.contains("\tscheduler\t") && r.out.contains(&want), "{}\n---\n{want}", r.out);
    assert!(r.out.contains("\nfailed units\n  system  broken.service\n  user    gamescale-reconcile.service\n"));
    assert!(r.out.contains("\nflatpak: 1 apps, 1 runtimes\n  remote flathub  https://dl.flathub.org/repo/  system\n"));
    assert!(r.out.ends_with(
        "\nhostname, username, home path, MAC/IPv4, email addresses and secret-shaped values are redacted; best effort\n"
    ));
    assert!(!r.out.contains("myhost-x"));
    assert!(!r.out.starts_with('{'));
    // --json changes nothing: report is JSON already, --text is text
    let r = t.run(&["--json", "report", "--text"]);
    assert!(r.out.starts_with("pulsar report  "));
}

#[test]
fn report_help_says_what_is_and_is_not_included() {
    let t = T::new();
    for h in [&["report", "--help"][..], &["report", "-h"], &["help", "report"], &["report", "--text", "--help"]] {
        let r = t.run(h);
        assert_eq!(r.status, 0, "{h:?}");
        assert!(r.out.starts_with("usage: pulsar report [--text] [--lines N] [--crash <pid|latest>]\n\nA diagnosis"));
        assert!(r.out.contains("\nNot included\n  the full journal"));
        assert!(r.out.contains("environment variables"));
        assert!(r.out.contains("\nRedacted, best effort\n"));
        assert!(r.out.ends_with("read the report before posting it.\n"));
    }
    // help needs no jq; an option it doesn't take is an error
    fs::remove_file(t.p("stub/jq")).unwrap();
    assert_eq!(t.run(&["report", "--help"]).status, 0);
    let r = t.run(&["report", "--bogus", "--help"]);
    assert_eq!(r.err, "pulsar: 'report' does not take '--bogus' (see: pulsar report --help)\n");
    let r = t.run(&["report"]);
    assert_eq!(r.err, "pulsar: required tool not found: jq\n");
}

#[test]
fn report_still_reports_when_a_source_is_missing() {
    // no rpm-ostree: that section goes null, the rest stand
    let mut t = T::new();
    fs::remove_file(t.p("stub/rpm-ostree")).unwrap();
    let r = t.run(&["report"]);
    assert_eq!(r.status, 0, "{}", r.all());
    let j = r.json();
    assert_eq!(j.at("status"), Json::Null);
    assert_eq!(j.at("units.failed_system").len(), 1);
    // nor journalctl, flatpak or systemctl, and a doctor that prints no JSON
    for s in ["journalctl", "flatpak", "systemctl"] {
        fs::remove_file(t.p("stub").join(s)).unwrap();
    }
    // (a jq that doesn't know doctor's programs: doctor gives no JSON)
    let next = t.s("stub/system-jq");
    t.set("JQ_NEXT", &next);
    let r = t.run(&["report"]);
    assert_eq!(r.status, 0, "{}", r.all());
    let j = r.json();
    assert_eq!(j.at("doctor"), Json::Null);
    assert_eq!(j.at("flatpak"), Json::Null);
    assert_eq!(j.at("units.failed_system").len(), 0);
    assert_eq!(j.at("journal.system.note").str(), "journalctl not available");
    let r = t.run(&["report", "--text"]);
    assert!(r.out.contains("\ndoctor: unavailable\n  (none)\n"), "{}", r.out);
}

#[test]
fn regression_report_completes_when_there_is_no_user_bus() {
    let mut t = T::new();
    t.set("NO_USER_BUS", "1");
    let r = t.run(&["report"]);
    assert_eq!(r.status, 0, "{}", r.all());
    let j = r.json();
    assert_eq!(j.at("units.failed_user").len(), 0);
    assert_eq!(j.at("units.failed_system").len(), 1);
}

#[test]
fn report_a_generic_hostname_like_fedora_is_not_redacted_out_of_image_names() {
    let mut t = T::new();
    t.set("PULSAR_REPORT_HOSTNAME", "fedora");
    let r = t.run(&["report"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert!(!r.out.contains("<hostname>"));
    assert!(r.out.contains("quay.io/fedora/fedora-silverblue:44"), "{}", r.out);
}

#[test]
fn report_a_hostname_is_redacted_as_a_whole_name_never_inside_another_word() {
    let mut t = T::new();
    t.set("PULSAR_REPORT_HOSTNAME", "silverblue-x");
    t.set("R_HOST", "silverblue-x");
    let r = t.run(&["report"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert!(r.out.contains("fedora-silverblue:44"), "{}", r.out);
    assert!(r.out.contains("<hostname>: failed"));
    t.set("PULSAR_REPORT_HOSTNAME", "fedora-silverblue");
    let r = t.run(&["report"]);
    assert!(r.out.contains("quay.io/fedora/<hostname>:44"), "{}", r.out);
    t.set("PULSAR_REPORT_HOSTNAME", "silverblue");
    let r = t.run(&["report"]);
    assert!(!r.out.contains("fedora-<hostname>"));
}

#[test]
fn report_lines_with_no_value_says_so() {
    let t = T::new();
    let r = t.run(&["report", "--lines"]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: --lines wants a number\n"));
    let r = t.run(&["report", "--crash"]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: --crash wants a PID or 'latest'\n"));
    // the value is the option's, whatever it reads like
    let mut t = T::new();
    t.crashes();
    let r = t.run(&["report", "--crash", "--json"]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: --crash wants a PID or 'latest' (got: --json)\n"));
}

// ---------------------------------------------------------------------------
// crashes: report --crash, and the ignore list
// ---------------------------------------------------------------------------

#[test]
fn report_crash_carries_the_crashing_thread_not_the_others_and_no_stale_ago() {
    let mut t = T::new();
    t.crashes();
    fs::write(t.p("stat"), "cpu 1 2 3\nbtime 1764700000\n").unwrap();
    let r = t.run(&["report", "--crash", "latest"]);
    assert_eq!(r.status, 0, "{}", r.all());
    let c = r.json().at("crash");
    assert_eq!(c.at("executable").str(), "/usr/bin/wireplumber");
    assert_eq!(c.at("unit").str(), "wireplumber.service");
    assert_eq!(c.at("time").str(), "Sun 2026-09-27 13:16:10 MDT");
    assert_eq!(c.at("pid"), Json::Num(404.0));
    assert_eq!(c.at("signal").str(), "6 (ABRT)");
    assert_eq!(c.at("stack").len(), 2);
    assert!(c.at("stack.1").str().contains("dbus_bus_add_match"));
    assert_eq!(c.at("journal.0.message").str(), "pid line");
    // the PID's lines come from the boot it crashed in, not this one, and
    // latest is of this boot's
    assert!(t.read("journal.log").contains("-b 5c1f0e2ad9b44e7fa3c2b1d0e9f8a7b6 --no-pager -o json _PID=404 -n 30\n"));
    assert!(t.read("jq.log").contains(r#""-r", "--argjson", "u", ""#));
    let r = t.run(&["report", "--crash", "999"]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: no crash of yours with PID 999 (see: coredumpctl list)\n"));
    assert_eq!(r.out, "");
    // someone else's
    assert_eq!(t.run(&["report", "--crash", "303"]).status, 1);
    let r = t.run(&["report", "--crash", "abc"]);
    assert_eq!(r.err, "pulsar: --crash wants a PID or 'latest' (got: abc)\n");
    let r = t.run(&["report", "--crash=202", "--text"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert!(r.out.contains("\ncrash: /usr/bin/wireplumber  pid 404  6 (ABRT)\n  Sun 2026-09-27 13:16:10 MDT  package: wireplumber/0.5.17-1.fc44  unit: wireplumber.service\n  #0  0x00007f34cb7bfccc"), "{}", r.out);
    // none this boot
    fs::write(t.p("crashes.json"), "").unwrap();
    let r = t.run(&["report", "--crash", "latest"]);
    assert_eq!(r.err, "pulsar: no crashes this boot (older ones: coredumpctl list, then --crash <pid>)\n");
}

#[test]
fn crashes_ignore_an_ignored_program_is_not_announced_but_still_counted_and_still_found_by_pid() {
    let mut t = T::new();
    t.crashes();
    let r = t.run(&["crashes", "ignore", "list"]);
    assert_eq!((r.status, r.out.as_str()), (0, "nothing ignored: every crash is announced\n"));
    assert_eq!(t.run(&["crashes", "ignore"]).out, "nothing ignored: every crash is announced\n");
    let r = t.run(&["crashes", "ignore", "add", "wireplumber"]);
    assert_eq!(
        (r.status, r.out.as_str()),
        (0, "ignoring crashes of wireplumber (undo: pulsar crashes ignore remove wireplumber)\n")
    );
    let r = t.run(&["crashes", "ignore", "add", "wireplumber"]);
    assert_eq!(r.out, "already ignored: wireplumber\n");
    assert_eq!(t.read("crash-ignore"), "wireplumber\n");
    // --crash latest is the newest one not ignored; the ignored one by PID still works
    let r = t.run(&["report", "--crash", "latest"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert!(t.read("journal.log").contains("_PID=202 "), "{}", t.read("journal.log"));
    t.run(&["crashes", "ignore", "add", "foo"]);
    assert_eq!(t.run(&["crashes", "ignore", "list"]).out, "wireplumber\nfoo\n");
    let r = t.run(&["report", "--crash", "latest"]);
    assert_eq!(r.status, 1);
    let r = t.run(&["report", "--crash", "404"]);
    assert_eq!(r.status, 0, "{}", r.all());
    let r = t.run(&["crashes", "ignore", "remove", "foo"]);
    assert_eq!((r.status, r.out.as_str()), (0, "crashes of foo are announced again\n"));
    assert_eq!(t.read("crash-ignore"), "wireplumber\n");
    // mktemp's 0600 is the list's mode from then on, as mv left it
    assert_eq!(fs::metadata(t.p("crash-ignore")).unwrap().permissions().mode() & 0o777, 0o600);
    let r = t.run(&["crashes", "ignore", "remove", "foo"]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: not on the list: foo\n"));
    for (args, err) in [
        (&["crashes", "ignore", "add"][..], "pulsar: usage: pulsar crashes ignore add <pattern>\n"),
        (&["crashes", "ignore", "remove"], "pulsar: usage: pulsar crashes ignore remove <pattern>\n"),
        (&["crashes", "ignore", "bogus"], "pulsar: usage: pulsar crashes [ignore [list | add <pattern> | remove <pattern>]]\n"),
        (&["crashes", "bogus"], "pulsar: usage: pulsar crashes [ignore [list | add <pattern> | remove <pattern>]]\n"),
        (&["crashes", "--json", "ignore"], "pulsar: 'crashes' has no --json output\n"),
    ] {
        let r = t.run(args);
        assert_eq!((r.status, r.err.as_str()), (1, err), "{args:?}");
    }
    // the folder is made when there is none: XDG_CONFIG_HOME's, else ~/.config
    t.env.retain(|(k, _)| k != "PULSAR_CRASH_IGNORE");
    t.run(&["crashes", "ignore", "add", "bar"]);
    assert_eq!(t.read("home/.config/pulsar/crash-ignore"), "bar\n");
    let x = t.s("xdg");
    t.set("XDG_CONFIG_HOME", &x);
    t.run(&["crashes", "ignore", "add", "baz"]);
    assert_eq!(t.read("xdg/pulsar/crash-ignore"), "baz\n");
}

#[test]
fn crashes_ignore_a_pattern_with_a_slash_matches_the_end_of_the_path_not_the_name_anywhere() {
    let mut t = T::new();
    t.crashes();
    fs::write(t.p("crash-ignore"), "# comments and blank lines are fine\n\nlocal/bin/wireplumber\n").unwrap();
    t.run(&["report", "--crash", "latest"]);
    assert!(t.read("journal.log").contains("_PID=404 "));
    // a trailing comment, spaces around, and a last line with no newline
    fs::write(t.p("crash-ignore"), "  usr/bin/wireplumber  # this one\n\tfo").unwrap();
    let _ = fs::remove_file(t.p("journal.log"));
    t.run(&["report", "--crash", "latest"]);
    assert!(t.read("journal.log").contains("_PID=202 "), "{}", t.read("journal.log"));
    let r = t.run(&["crashes", "ignore", "list"]);
    assert_eq!(r.out, "  usr/bin/wireplumber  # this one\n\tfo\n");
    fs::write(t.p("crash-ignore"), "usr/bin/wireplumber\nfoo").unwrap();
    let r = t.run(&["report", "--crash", "latest"]);
    assert_eq!(r.err, "pulsar: no crashes this boot (older ones: coredumpctl list, then --crash <pid>)\n");
}

#[test]
fn crashes_with_no_arguments_is_doctors_check() {
    let mut t = T::new();
    t.crashes();
    let doctor = t.run(&["doctor", "crashes"]);
    assert!(doctor.out.contains("crashes"), "{}", doctor.all());
    for line in [vec!["crashes"], vec!["crashes", ""], vec!["--logo", "crashes"], vec!["crashes", "", "x"]] {
        let r = t.run(&line);
        assert_eq!((r.status, r.out.clone(), r.err.clone()), (doctor.status, doctor.out.clone(), doctor.err.clone()), "{line:?}");
    }
    // the front's doctor: nothing handed to bash
    assert_eq!(t.read("sh.log"), "");
    let r = t.run(&["crashes", "--help"]);
    assert_eq!(
        r.out,
        "usage: pulsar crashes [ignore [list | add <pattern> | remove <pattern>]]\n  with no arguments: this boot's crashes (pulsar doctor crashes)\n  ignore: programs whose crashes and GPU faults are not announced. A name\n  matches that program wherever it ran from; a pattern with a / matches the\n  end of its path.\n"
    );
    assert_eq!(t.run(&["help", "crashes"]).out, r.out);
}

#[test]
fn report_crash_with_a_coredumpctl_info_longer_than_a_pipe_still_reports() {
    // the frames' awk stops reading after the first thread's trace: the
    // rest of what the front feeds it gets EPIPE, as bash's printf did,
    // and the report goes on (no SIGPIPE ends the front)
    let mut t = T::new();
    t.crashes();
    t.set("BIG_INFO", "1");
    for line in [vec!["report", "--crash", "404"], vec!["report", "--crash", "latest"]] {
        let r = t.run(&line);
        assert_eq!(r.status, 0, "{line:?}: {}", r.all());
        let j = r.json();
        assert_eq!(j.at("crash.pid"), Json::Num(404.0), "{line:?}");
        assert_eq!(
            strs(&j.at("crash.stack")),
            [
                "#0  0x00007f34cb7bfccc __pthread_kill_implementation (libc.so.6 + 0x74ccc)",
                "#1  0x00007f34bd360f37 dbus_bus_add_match (libdbus-1.so.3 + 0xff37)"
            ],
            "{line:?}"
        );
    }
    let r = t.run(&["report", "--crash", "latest", "--text"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert!(r.out.contains("\ncrash: /usr/bin/wireplumber  pid 404  "), "{}", r.out);
}

#[test]
fn crashes_ignore_a_list_path_that_isnt_utf8_is_that_path() {
    // the variables' bytes, as bash's ${PULSAR_CRASH_IGNORE:-${XDG_CONFIG_HOME:-...}}
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    let mut t = T::new();
    t.unset("PULSAR_CRASH_IGNORE");
    let p = [t.s("ig").as_bytes(), b"\xff"].concat();
    let r = t.run_with(&["crashes", "ignore", "add", "foo"], &[("PULSAR_CRASH_IGNORE", OsStr::from_bytes(&p))], Stdio::piped());
    assert_eq!(r.status, 0, "{}", r.all());
    assert_eq!(fs::read(OsStr::from_bytes(&p)).unwrap(), b"foo\n");
    let x = [t.s("cfg").as_bytes(), b"\xfe"].concat();
    let r = t.run_with(&["crashes", "ignore", "add", "bar"], &[("XDG_CONFIG_HOME", OsStr::from_bytes(&x))], Stdio::piped());
    assert_eq!(r.status, 0, "{}", r.all());
    let f = [&x[..], b"/pulsar/crash-ignore"].concat();
    assert_eq!(fs::read(OsStr::from_bytes(&f)).unwrap(), b"bar\n");
    let r = t.run_with(&["crashes", "ignore", "list"], &[("XDG_CONFIG_HOME", OsStr::from_bytes(&x))], Stdio::piped());
    assert_eq!(r.out, "bar\n");
    let r = t.run_with(&["crashes", "ignore", "remove", "bar"], &[("XDG_CONFIG_HOME", OsStr::from_bytes(&x))], Stdio::piped());
    assert_eq!((r.status, r.out.as_str()), (0, "crashes of bar are announced again\n"), "{}", r.err);
    assert_eq!(fs::read(OsStr::from_bytes(&f)).unwrap(), b"");
}

#[test]
fn crashes_ignore_a_failed_write_is_echos() {
    // what crashes ignore says goes out through echo: its words, and 1
    let t = T::new();
    let full = || Stdio::from(fs::OpenOptions::new().write(true).open("/dev/full").unwrap());
    for line in [vec!["crashes", "ignore", "list"], vec!["crashes", "ignore", "add", "foo"], vec!["crashes", "ignore", "add", "foo"]]
    {
        let r = t.run_with(&line, &[], full());
        assert_eq!((r.status, r.err.as_str()), (1, "pulsar: echo: write error: No space left on device\n"), "{line:?}");
    }
    assert_eq!(t.read("crash-ignore"), "foo\n");
}
