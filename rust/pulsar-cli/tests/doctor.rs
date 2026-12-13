//! `pulsar doctor` run as a program, as tests/pulsar.bats and
//! tests/scheduler-default.bats run it, each case named after the bats case
//! it stands for. The PATH is a folder of stand-ins and a folder of links
//! to exactly the harmless tools doctor uses, never /usr/bin or /bin, so
//! no systemctl, flatpak, rpm-ostree, journalctl or coredumpctl but a
//! stand-in is ever reached: a check whose tool is missing reports that,
//! as on a machine without it. Every fixture doctor reads
//! is a file in the test's folder; every child runs with no core dumps.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};

const BIN: &str = env!("CARGO_BIN_EXE_pulsar");

/// The harmless tools doctor and the stand-ins run.
const TOOLS: &[&str] = &[
    "sh", "bash", "cat", "mktemp", "id", "getent", "stat", "env", "chmod", "touch", "true", "false",
];

const MANIFEST: &str = r#"{
  "image": "pulsar",
  "variant": "vanilla",
  "release": "26.9.1",
  "version": "44.20260805.0"
}
"#;

static N: AtomicU32 = AtomicU32::new(0);

/// The root doctor's disk check reads: /sysroot on an ostree system, else /.
fn root() -> &'static str {
    if Path::new("/sysroot").is_dir() { "/sysroot" } else { "/" }
}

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
    fn all(&self) -> String {
        format!("{}{}", self.out, self.err)
    }
}

fn write_exe(p: &Path, body: &str) {
    fs::write(p, body).unwrap();
    fs::set_permissions(p, fs::Permissions::from_mode(0o755)).unwrap();
}

fn find_tool(name: &str) -> Option<PathBuf> {
    ["/usr/bin", "/bin", "/usr/sbin", "/sbin"].iter().map(|d| Path::new(d).join(name)).find(|p| p.exists())
}

impl T {
    fn new() -> T {
        let dir = std::env::temp_dir().join(format!(
            "pulsar-doctor-test.{}.{}",
            std::process::id(),
            N.fetch_add(1, Ordering::SeqCst)
        ));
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
        t.stub("notify-send", "#!/bin/sh\necho \"$*\" >> \"$NOTES\"\n");
        fs::write(t.p("manifest.json"), MANIFEST).unwrap();
        // doctor's disk check reads this, not the disk the tests run on
        t.stub(
            "df",
            "#!/bin/sh\ncase \"$*\" in\n    *-B1*pcent,avail*) printf 'Use%%        Avail\\n %s%% %s\\n' \"${DF_PCT:-50}\" \"${DF_AVAIL:-100000000000}\" ;;\n    *) printf 'Avail\\n%s\\n' \"$FREE\" ;;\nesac\n",
        );
        // every path doctor reads from the machine, a fixture here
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
            ("PULSAR_STATE_DIR", "pulsar-state"),
            ("PULSAR_FLATPAKS_STATUS", "flatpaks-status.json"),
            ("PULSAR_FLATPAK_CONFIG", "flatpak-repo-config"),
            ("PULSAR_PROC_MODULES", "modules"),
            ("PULSAR_SYS_PCI", "pci"),
            ("PULSAR_NVIDIA_VERSION_FILE", "nvidia-version"),
            ("PULSAR_NVIDIA_CTK", "nvidia-ctk"),
            ("PULSAR_SELINUX_BOOLEANS", "booleans"),
            ("PULSAR_NVIDIA_PARAMS", "params"),
            ("PULSAR_SYSTEM_CLI", "usr-bin-pulsar"),
            ("PULSAR_PROC_STAT", "proc-stat"),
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
        t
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

    fn write(&self, rel: &str, body: &str) {
        let p = self.p(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, body).unwrap();
    }

    fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.p(rel)).unwrap_or_default()
    }

    fn variant(&self, v: &str) {
        fs::write(self.p("manifest.json"), MANIFEST.replace("\"vanilla\"", &format!("\"{v}\""))).unwrap();
    }

    fn run(&self, args: &[&str]) -> R {
        let mut c = Command::new(BIN);
        c.args(args).env_clear();
        c.env("PATH", format!("{}:{}", self.s("stub"), self.s("tools")));
        c.env("HOME", self.s("home"));
        c.env("LANG", "C.UTF-8");
        c.env("SH_LOG", self.s("sh.log"));
        c.env("NOTES", self.s("notes"));
        c.env("PULSAR_MANIFEST", self.s("manifest.json"));
        c.env("PULSAR_RELEASE_FILE", self.s("release"));
        for (k, v) in &self.env {
            c.env(k, v);
        }
        c.current_dir(&self.dir);
        unsafe {
            c.pre_exec(|| {
                let none = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
                libc::setrlimit(libc::RLIMIT_CORE, &none);
                Ok(())
            });
        }
        let o = c.stdin(Stdio::null()).output().unwrap();
        R {
            status: o.status.code().unwrap_or(-1),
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

// ---------------------------------------------------------------------------
// reading doctor --json without a JSON crate: {"checks":[{id, status,
// summary, detail}...],"ok":bool}, on one line
// ---------------------------------------------------------------------------

/// A JSON string at the start of `s`: its value, and what follows it.
fn jstr(s: &str) -> (String, &str) {
    assert!(s.starts_with('"'), "not a string: {s}");
    let mut v = String::new();
    let mut it = s[1..].char_indices();
    while let Some((i, c)) = it.next() {
        match c {
            '"' => return (v, &s[i + 2..]),
            '\\' => match it.next().unwrap().1 {
                'n' => v.push('\n'),
                't' => v.push('\t'),
                'u' => {
                    let h: String = (0..4).map(|_| it.next().unwrap().1).collect();
                    v.push(char::from_u32(u32::from_str_radix(&h, 16).unwrap()).unwrap_or('\u{fffd}'));
                }
                o => v.push(o),
            },
            o => v.push(o),
        }
    }
    panic!("unterminated string: {s}")
}

/// Every check: (id, status, summary, detail).
fn checks(json: &str) -> Vec<(String, String, String, String)> {
    let mut v = Vec::new();
    let mut rest = json;
    while let Some(i) = rest.find("{\"id\":") {
        let (id, r) = jstr(&rest[i + 6..]);
        let (st, r) = jstr(r.strip_prefix(",\"status\":").unwrap());
        let (su, r) = jstr(r.strip_prefix(",\"summary\":").unwrap());
        let (de, r) = jstr(r.strip_prefix(",\"detail\":").unwrap());
        v.push((id, st, su, de));
        rest = r;
    }
    v
}

/// One check, as "status summary detail".
fn check(json: &str, id: &str) -> String {
    checks(json)
        .into_iter()
        .find(|c| c.0 == id)
        .map(|(_, st, su, de)| format!("{st} {su} {de}"))
        .unwrap_or_default()
}

fn ok_field(json: &str) -> bool {
    if json.trim_end().ends_with(",\"ok\":true}") {
        true
    } else {
        assert!(json.trim_end().ends_with(",\"ok\":false}"), "no ok field: {json}");
        false
    }
}

/// `doctor --json`'s check of that id: status summary detail
fn doctor_check(t: &T, id: &str) -> String {
    check(&t.run(&["doctor", "--json"]).out, id)
}

// ---------------------------------------------------------------------------
// the run: header, JSON, exit code, parsing, help
// ---------------------------------------------------------------------------

#[test]
fn doctor_s_header_names_the_full_release_and_the_build() {
    let t = T::new();
    let r = t.run(&["doctor"]);
    let first = r.out.lines().next().unwrap();
    assert_eq!(first, "Pulsar health  26.9.1 · build 44.20260805.0");
    assert_eq!(r.out.lines().nth(1), Some(""));
    // a full run ends with its verdict; a named check has no header or verdict
    assert!(r.out.ends_with("\nno failures\n") || r.out.ends_with("\none or more checks failed\n"), "{}", r.out);
    let r = t.run(&["doctor", "disk"]);
    assert_eq!(r.out, format!("ok    disk           {} has 100.0 GB free (50% used)\n", root()));
    // no release: the build alone
    fs::write(t.p("manifest.json"), "{\"version\":\"44.1\"}\n").unwrap();
    assert!(t.run(&["doctor"]).out.starts_with("Pulsar health  44.1\n\n"));
}

#[test]
fn doctor_produces_valid_json_even_off_a_pulsar_system() {
    let t = T::new();
    for line in [vec!["doctor", "--json"], vec!["--json"], vec!["--json", "doctor"]] {
        let r = t.run(&line);
        assert!(r.out.starts_with("{\"checks\":[{\"id\":\"scheduler\","), "{line:?}: {}", r.all());
        let ids: Vec<String> = checks(&r.out).into_iter().map(|c| c.0).collect();
        // off a Pulsar system the checks that do not apply say nothing
        assert_eq!(ids, ["scheduler", "ntsync", "gamemode", "mangohud", "greenboot", "flathub", "updates", "disk", "cli"]);
        ok_field(&r.out);
    }
    // the human run, the same checks
    let r = t.run(&[]);
    assert!(r.out.contains("\nwarn  flathub        flatpak is not installed\n"), "{}", r.out);
    assert!(r.out.contains("\nwarn  updates        rpm-ostree not available\n"));
}

#[test]
fn doctor_json_marks_every_check_with_a_known_severity() {
    let t = T::new();
    let r = t.run(&["doctor", "--json"]);
    for c in checks(&r.out) {
        assert!(["ok", "warn", "fail"].contains(&c.1.as_str()), "{c:?}");
    }
    // a named check that does not apply is "skip", in JSON and in words
    let r = t.run(&["doctor", "nvidia", "disk", "--json"]);
    assert_eq!(
        r.out,
        format!("{{\"checks\":[{{\"id\":\"nvidia\",\"status\":\"skip\",\"summary\":\"does not apply on this machine\",\"detail\":\"\"}},{{\"id\":\"disk\",\"status\":\"ok\",\"summary\":\"{} has 100.0 GB free (50% used)\",\"detail\":\"\"}}],\"ok\":true}}\n", root())
    );
    let r = t.run(&["doctor", "nvidia"]);
    assert_eq!(r.out, "skip  nvidia         does not apply on this machine\n");
}

#[test]
fn doctor_exit_code_agrees_with_the_ok_field() {
    let mut t = T::new();
    let r = t.run(&["doctor", "--json"]);
    assert_eq!(ok_field(&r.out), r.status == 0, "{}", r.all());
    t.set("DF_AVAIL", "1000");
    let r = t.run(&["doctor", "--json"]);
    assert!(!ok_field(&r.out));
    assert_eq!(r.status, 1);
    let r = t.run(&["doctor"]);
    assert_eq!(r.status, 1);
    assert!(r.out.ends_with("\n\none or more checks failed\n"), "{}", r.out);
}

#[test]
fn commands_that_take_no_arguments_reject_them() {
    let t = T::new();
    let r = t.run(&["doctor", "tomorrow"]);
    assert_eq!(r.status, 1);
    assert_eq!(
        r.err,
        "pulsar: no such check: tomorrow (checks: scheduler ntsync gamemode mangohud greenboot nvidia flatpak-gl gpu-faults gpu-containers flathub fedora apps origin updates disk suspend-room crashes cli)\n"
    );
    assert_eq!(t.run(&["doctor", "--tomorrow"]).err, "pulsar: unknown option: --tomorrow (see: pulsar doctor --help)\n");
    // a phrase of check names is no check
    let r = t.run(&["doctor", "ntsync gamemode"]);
    assert_eq!((r.status, r.err.as_str()), (127, "pulsar: no such check: ntsync gamemode\n"));
}

#[test]
fn commands_that_take_no_arguments_still_answer_help() {
    let t = T::new();
    for line in [vec!["doctor", "--help"], vec!["doctor", "disk", "-h"], vec!["help", "doctor"]] {
        let r = t.run(&line);
        assert_eq!(r.status, 0, "{line:?}");
        assert!(r.out.starts_with("usage: pulsar doctor [check...]      health checks; exit 1 if one fails\n"), "{line:?}: {}", r.out);
        assert!(r.out.contains("\nchecks: scheduler ntsync gamemode mangohud greenboot nvidia flatpak-gl gpu-faults gpu-containers flathub fedora apps origin updates disk suspend-room crashes cli\n"));
        assert!(r.out.ends_with("does not apply here reports nothing, or status \"skip\" when named.\n"));
    }
    assert_eq!(t.run(&["doctor", "-h"]).status, 0);
}

#[test]
fn doctor_notify_and_watch_go_with_one_check() {
    let t = T::new();
    for (line, err) in [
        (vec!["doctor", "--notify"], "pulsar: --notify goes with one check: pulsar doctor flatpak-gl --notify, or crashes --notify\n"),
        (vec!["doctor", "disk", "--notify"], "pulsar: --notify goes with one check: pulsar doctor flatpak-gl --notify, or crashes --notify\n"),
        (vec!["doctor", "crashes", "--watch"], "pulsar: --watch goes with one check: pulsar doctor gpu-faults --watch\n"),
        (vec!["doctor", "gpu-faults", "--watch", "--notify"], "pulsar: --notify goes with one check: pulsar doctor flatpak-gl --notify, or crashes --notify\n"),
        (vec!["doctor", "gpu-faults", "gpu-faults", "--watch"], "pulsar: --watch goes with one check: pulsar doctor gpu-faults --watch\n"),
    ] {
        let r = t.run(&line);
        assert_eq!((r.status, r.err.as_str()), (1, err), "{line:?}");
    }
    // the crash notifications and the GPU-fault watcher are the front's
    // own: off a Pulsar system, the check's line and nothing to watch
    let r = t.run(&["--json", "doctor", "crashes", "--notify"]);
    assert_eq!(
        (r.status, r.out.as_str()),
        (0, "{\"checks\":[{\"id\":\"crashes\",\"status\":\"skip\",\"summary\":\"does not apply on this machine\",\"detail\":\"\"}],\"ok\":true}\n")
    );
    let r = t.run(&["doctor", "gpu-faults", "--watch"]);
    assert_eq!((r.status, r.out.as_str(), r.err.as_str()), (0, "", ""));
    assert_eq!(t.sh_log_or_empty(), "");
}

impl T {
    fn sh_log_or_empty(&self) -> String {
        self.read("sh.log")
    }
}

#[test]
fn piped_output_carries_no_ansi_escapes() {
    let mut t = T::new();
    t.set("DF_AVAIL", "1000");
    let r = t.run(&["doctor"]);
    assert!(!r.out.contains('\x1b'), "{}", r.out);
    assert!(r.out.contains("FAIL  disk "));
}

// ---------------------------------------------------------------------------
// scheduler (tests/scheduler-default.bats)
// ---------------------------------------------------------------------------

fn sched(t: &mut T, state: Option<&str>, ops: Option<&str>, supported: bool) {
    let d = t.p("sched_ext");
    let _ = fs::remove_dir_all(&d);
    if let Some(s) = state {
        fs::create_dir_all(d.join("root")).unwrap();
        fs::write(d.join("state"), format!("{s}\n")).unwrap();
        if let Some(o) = ops {
            fs::write(d.join("root/ops"), format!("{o}\n")).unwrap();
        }
    }
    if supported {
        fs::write(t.p("scx-supported"), "").unwrap();
    }
    // systemctl answers is-enabled from $SCX_ENABLED; journalctl from $SCX_LAST
    t.stub(
        "systemctl",
        "#!/bin/sh\ncase \"$1\" in\n    is-enabled) echo \"${SCX_ENABLED:-disabled}\"; [ \"${SCX_ENABLED:-disabled}\" = enabled ] ;;\n    is-active)  echo inactive; exit 3 ;;\n    *)          exit 0 ;;\nesac\n",
    );
    t.stub("journalctl", "#!/bin/sh\nprintf '%s' \"$SCX_LAST\"\n");
}

fn doctor_scheduler(t: &T) -> R {
    t.run(&["doctor", "scheduler", "--json"])
}

#[test]
fn doctor_default_machine_on_eevdf_is_ok_and_says_how_to_opt_in() {
    let mut t = T::new();
    sched(&mut t, Some("disabled"), None, true);
    let r = doctor_scheduler(&t);
    assert_eq!(
        check(&r.out, "scheduler"),
        "ok EEVDF, Pulsar's default a sched_ext scheduler is opt-in: sudo systemctl enable --now scx.service"
    );
    // a kernel without sched_ext
    sched(&mut t, None, None, true);
    assert_eq!(check(&doctor_scheduler(&t).out, "scheduler"), "ok EEVDF (kernel has no sched_ext) ");
}

#[test]
fn doctor_an_opt_in_that_attached_is_ok_and_named() {
    let mut t = T::new();
    sched(&mut t, Some("enabled"), Some("bpfland_1.1.4_x86_64"), true);
    t.set("SCX_ENABLED", "enabled");
    let r = doctor_scheduler(&t);
    assert_eq!(check(&r.out, "scheduler"), "ok sched_ext scheduler attached (opt-in) root scheduler: bpfland_1.1.4_x86_64");
    sched(&mut t, Some("enabled"), None, true);
    assert!(check(&doctor_scheduler(&t).out, "scheduler").ends_with("root scheduler: unknown"));
}

#[test]
fn doctor_an_opt_in_that_did_not_attach_warns() {
    let mut t = T::new();
    sched(&mut t, Some("disabled"), None, true);
    t.set("SCX_ENABLED", "enabled");
    let r = doctor_scheduler(&t);
    assert_eq!(r.status, 0);
    assert_eq!(
        check(&r.out, "scheduler"),
        "warn scx.service is enabled but sched_ext is 'disabled', so EEVDF is running scx.service: inactive"
    );
    // what the unit last said, its first 200 bytes
    t.set("SCX_LAST", &format!("Failed: {}", "x".repeat(300)));
    let c = check(&doctor_scheduler(&t).out, "scheduler");
    assert!(c.ends_with(&format!("scx.service: inactive; last: Failed: {}", "x".repeat(192))), "{c}");
}

#[test]
fn doctor_an_opt_in_on_a_kernel_that_cannot_load_a_scheduler_is_ok() {
    let mut t = T::new();
    sched(&mut t, Some("disabled"), None, false);
    t.set("SCX_ENABLED", "enabled");
    assert_eq!(
        check(&doctor_scheduler(&t).out, "scheduler"),
        "ok EEVDF: scx.service is enabled, but this kernel cannot load a BPF scheduler "
    );
}

// ---------------------------------------------------------------------------
// gamemode
// ---------------------------------------------------------------------------

/// db: groups `id -nG <user>` reports; session: groups `id -nG` reports
fn stub_gamemode_env(t: &mut T, db: &str, session: &str) {
    t.set("DB_GROUPS", db);
    t.set("SESSION_GROUPS", session);
    t.stub(
        "getent",
        "#!/bin/sh\nif [ \"$1\" = passwd ]; then\n    [ \"$2\" = proto ] && printf 'proto:x:1000:1000::%s:/bin/bash\\n' \"$GM_HOME\"\n    exit 0\nfi\n[ \"$1\" = group ] || exit 0\n[ \"${GM_GROUP_EXISTS:-1}\" = 1 ] || exit 2\nprintf 'gamemode:x:983:\\n'\n",
    );
    t.stub(
        "id",
        "#!/bin/sh\ncase \"$1\" in\n    -u)  echo 1000 ;;\n    -un) echo proto ;;\n    -nG) if [ -n \"$2\" ]; then echo \"$DB_GROUPS\"; else echo \"$SESSION_GROUPS\"; fi ;;\n    *)   exit 1 ;;\nesac\n",
    );
    t.write("usr-gamemode.ini", "[general]\nrenice=0\nigpu_power_threshold=0.3\n");
    t.write("gamemode.ini", "[general]\nigpu_power_threshold=-1\nrenice=10\n");
    let h = t.s("gmhome");
    fs::create_dir_all(t.p("gmhome/.config")).unwrap();
    t.set("GM_HOME", &h);
    t.set("HOME", &h);
    t.unset("XDG_CONFIG_HOME");
    t.unset("SUDO_USER");
    t.write("limits.conf", "");
    t.write("limits.d/10-gamemode.conf", "@gamemode - nice -10\n");
}

fn gm_check(t: &T) -> String {
    doctor_check(t, "gamemode")
}

#[test]
fn doctor_gamemode_enrolled_and_live_in_this_session_is_ok() {
    let mut t = T::new();
    stub_gamemode_env(&mut t, "proto wheel gamemode", "proto wheel gamemode");
    let ini = t.s("gamemode.ini");
    assert_eq!(
        gm_check(&t),
        format!("ok proto is in gamemode; renice=10 available iGPU governor switch off (igpu_power_threshold=-1 in {ini})")
    );
}

#[test]
fn doctor_enrolled_but_the_session_predates_it_is_a_warning_not_ok() {
    let mut t = T::new();
    stub_gamemode_env(&mut t, "proto wheel gamemode", "proto wheel");
    assert_eq!(
        gm_check(&t),
        "warn proto is enrolled in gamemode, but this session predates it log out and back in; renice=10 applies from the next login"
    );
}

#[test]
fn doctor_an_unenrolled_account_names_the_command_that_fixes_it() {
    let mut t = T::new();
    stub_gamemode_env(&mut t, "proto wheel", "proto wheel");
    assert_eq!(
        gm_check(&t),
        "warn proto is not in the gamemode group; renice=10 does nothing sudo pulsar setup gamemode, then log out and back in"
    );
}

#[test]
fn doctor_a_missing_nice_grant_is_reported_as_inert_not_as_unenrolled() {
    let mut t = T::new();
    stub_gamemode_env(&mut t, "proto wheel gamemode", "proto wheel gamemode");
    fs::remove_file(t.p("limits.d/10-gamemode.conf")).unwrap();
    assert_eq!(
        gm_check(&t),
        "warn no '@gamemode' nice grant, so renice=10 is inert expected /etc/security/limits.d/10-gamemode.conf"
    );
    // limits.conf counts as well
    t.write("limits.conf", "@gamemode - nice -10\n");
    assert!(gm_check(&t).starts_with("ok "));
}

#[test]
fn doctor_a_missing_gamemode_group_is_reported_as_inert() {
    let mut t = T::new();
    t.set("GM_GROUP_EXISTS", "0");
    stub_gamemode_env(&mut t, "proto wheel", "proto wheel");
    assert_eq!(gm_check(&t), "warn no 'gamemode' group, so renice=10 is inert the gamemode package normally creates it");
}

#[test]
fn doctor_renice_0_means_membership_is_irrelevant_and_is_not_warned_about() {
    let mut t = T::new();
    stub_gamemode_env(&mut t, "proto wheel", "proto wheel");
    t.write("gamemode.ini", "[general]\nrenice=0\n");
    let ini = t.s("gamemode.ini");
    assert_eq!(gm_check(&t), format!("ok gamemode present; renice not requested (renice=0 in {ini}) "));
    // no file sets it at all
    t.write("gamemode.ini", "[general]\n");
    t.write("usr-gamemode.ini", "");
    assert_eq!(gm_check(&t), "ok gamemode present; renice not requested ");
    // and no gamemode at all
    fs::remove_file(t.p("gamemode.ini")).unwrap();
    assert_eq!(gm_check(&t), "ok gamemode not installed ");
}

#[test]
fn doctor_gamemode_reads_renice_the_way_gamemoded_does_the_user_s_files_last() {
    let mut t = T::new();
    stub_gamemode_env(&mut t, "proto wheel", "proto wheel");
    assert!(gm_check(&t).starts_with("warn proto is not in the gamemode group"));
    t.write("gmhome/.config/gamemode.ini", "[general]\nrenice=0\n");
    let h = t.s("gmhome");
    assert_eq!(gm_check(&t), format!("ok gamemode present; renice not requested (renice=0 in {h}/.config/gamemode.ini) "));
    // $XDG_CONFIG_HOME replaces ~/.config
    t.write("xdg/gamemode.ini", "[general]\nrenice = 5 ; the user wants less\n");
    let x = t.s("xdg");
    t.set("XDG_CONFIG_HOME", &x);
    assert!(gm_check(&t).starts_with("warn proto is not in the gamemode group; renice=5 does nothing"));
    // gamemoded's working directory, the home, is read last
    t.write("gmhome/gamemode.ini", "[general]\nrenice=0\n");
    assert_eq!(gm_check(&t), format!("ok gamemode present; renice not requested (renice=0 in {h}/gamemode.ini) "));
}

#[test]
fn doctor_a_renice_gamemoded_would_not_use_does_not_count() {
    let mut t = T::new();
    stub_gamemode_env(&mut t, "proto wheel", "proto wheel");
    t.write("gmhome/.config/gamemode.ini", "[filter]\nrenice=0\n[general]\n;renice=0\n#renice=0\nrenice=zero\n");
    assert!(gm_check(&t).starts_with("warn proto is not in the gamemode group; renice=10 does nothing"));
    t.write("gmhome/.config/gamemode.ini", "[general]\nrenice=25\n");
    let h = t.s("gmhome");
    assert_eq!(
        gm_check(&t),
        format!("warn renice=25 in {h}/.config/gamemode.ini is outside 1 to 20, so gamemode ignores it ")
    );
    // a + is dropped; a number past 64 bits is said to be none, and it goes on
    t.write("gmhome/.config/gamemode.ini", "[general]\nrenice=+7\n");
    assert!(gm_check(&t).starts_with("warn proto is not in the gamemode group; renice=7 does nothing"));
    t.write("gmhome/.config/gamemode.ini", "[general]\nrenice=99999999999999999999\n");
    let r = t.run(&["doctor", "gamemode"]);
    assert!(r.out.starts_with("warn  gamemode       proto is not in the gamemode group; renice=99999999999999999999"), "{}", r.out);
    assert_eq!(r.err, "pulsar: 99999999999999999999: not a number\n");
}

#[test]
fn doctor_gamemode_s_igpu_detail_is_the_threshold_gamemoded_will_use() {
    let mut t = T::new();
    stub_gamemode_env(&mut t, "proto wheel gamemode", "proto wheel gamemode");
    let (ini, h) = (t.s("gamemode.ini"), t.s("gmhome"));
    assert!(gm_check(&t).ends_with(&format!("iGPU governor switch off (igpu_power_threshold=-1 in {ini})")));
    t.write("gmhome/.config/gamemode.ini", "[general]\nigpu_power_threshold=0.5\n");
    assert!(gm_check(&t).ends_with(&format!("iGPU governor switch on (igpu_power_threshold=0.5 in {h}/.config/gamemode.ini)")));
    t.write("gmhome/.config/gamemode.ini", "[general]\nigpu_power_threshold=-.5e1\n");
    assert!(gm_check(&t).contains("switch off (igpu_power_threshold=-.5e1 in "));
    fs::remove_file(t.p("gmhome/.config/gamemode.ini")).unwrap();
    fs::remove_file(t.p("usr-gamemode.ini")).unwrap();
    t.write("gamemode.ini", "[general]\nrenice=10\n");
    assert!(gm_check(&t).ends_with("iGPU governor switch on (igpu_power_threshold=0.3, gamemode's default)"));
}

#[test]
fn doctor_under_sudo_gamemode_reads_the_human_account_s_own_gamemode_ini() {
    let mut t = T::new();
    stub_gamemode_env(&mut t, "proto wheel", "root");
    t.set("SUDO_USER", "proto");
    let rh = t.s("roothome");
    fs::create_dir_all(t.p("roothome/.config")).unwrap();
    t.set("HOME", &rh);
    t.write("gmhome/.config/gamemode.ini", "[general]\nrenice=0\n");
    assert!(gm_check(&t).starts_with("ok gamemode present; renice not requested"), "{}", gm_check(&t));
}

#[test]
fn doctor_under_sudo_the_human_account_is_checked_not_root() {
    let mut t = T::new();
    stub_gamemode_env(&mut t, "proto wheel gamemode", "root");
    t.set("SUDO_USER", "proto");
    assert!(gm_check(&t).starts_with("ok proto is in gamemode; renice=10 available"));
}

#[test]
fn doctor_gamemode_never_fails_the_exit_code_it_only_warns() {
    let mut t = T::new();
    stub_gamemode_env(&mut t, "proto wheel", "proto wheel");
    let r = t.run(&["doctor", "gamemode", "--json"]);
    assert!(check(&r.out, "gamemode").starts_with("warn"));
    assert_eq!(r.status, 0);
}

// ---------------------------------------------------------------------------
// mangohud
// ---------------------------------------------------------------------------

/// branches installed, Steam's runtime branch ("" none), the pin ("" none)
fn stub_mangohud(t: &mut T, ext: &str, steam: &str, pin: &str) {
    t.set("EXT_BRANCHES", ext);
    t.set("STEAM_RUNTIME", steam);
    let mut l = "# a comment naming the id, which must not be parsed as an entry\n# org.freedesktop.Platform.VulkanLayer.MangoHud//99.99\ncom.valvesoftware.Steam\n".to_string();
    if !pin.is_empty() {
        l.push_str(&format!("org.freedesktop.Platform.VulkanLayer.MangoHud//{pin}\n"));
    }
    t.write("flatpaks.list", &l);
    t.stub(
        "flatpak",
        r#"#!/bin/sh
only_apps=0
for a in "$@"; do [ "$a" = "--app" ] && only_apps=1; done
if [ "$only_apps" = 1 ]; then
    [ -n "$STEAM_RUNTIME" ] && \
        printf 'com.valvesoftware.Steam\torg.freedesktop.Platform/x86_64/%s\n' "$STEAM_RUNTIME"
    printf 'com.github.tchx84.Flatseal\torg.freedesktop.Platform/x86_64/25.08\n'
    exit 0
fi
printf 'org.freedesktop.Platform\t25.08\n'
for b in $EXT_BRANCHES; do
    printf 'org.freedesktop.Platform.VulkanLayer.MangoHud\t%s\n' "$b"
done
exit 0
"#,
    );
}

fn mh_check(t: &T) -> String {
    doctor_check(t, "mangohud")
}

#[test]
fn doctor_mangohud_layer_matching_steam_s_runtime_is_ok() {
    let mut t = T::new();
    stub_mangohud(&mut t, "25.08", "25.08", "25.08");
    assert_eq!(mh_check(&t), "ok MangoHud layer 25.08 matches Steam's runtime ");
}

#[test]
fn doctor_a_rotted_pin_is_reported_as_invisible_with_the_branch_to_move_to() {
    let mut t = T::new();
    stub_mangohud(&mut t, "25.08", "26.08", "25.08");
    assert_eq!(
        mh_check(&t),
        "warn MangoHud layer is 25.08, but Steam runs on 26.08 the overlay is invisible to Flatpak games; install org.freedesktop.Platform.VulkanLayer.MangoHud//26.08 or update Pulsar"
    );
}

#[test]
fn doctor_a_drifted_pin_still_covered_by_an_installed_branch_warns_early() {
    let mut t = T::new();
    stub_mangohud(&mut t, "25.08 26.08", "26.08", "25.08");
    assert_eq!(
        mh_check(&t),
        "warn flatpaks.list pins //25.08, Steam runs on 26.08 installed (25.08,26.08) still covers it; update Pulsar once flatpaks.list moves to //26.08"
    );
}

#[test]
fn doctor_a_missing_layer_names_the_command_that_installs_it() {
    let mut t = T::new();
    stub_mangohud(&mut t, "", "25.08", "25.08");
    assert_eq!(
        mh_check(&t),
        "warn MangoHud layer not installed; Flatpak games get no overlay sudo flatpak install flathub org.freedesktop.Platform.VulkanLayer.MangoHud//25.08"
    );
}

#[test]
fn doctor_no_steam_means_there_is_nothing_to_be_out_of_step_with() {
    let mut t = T::new();
    stub_mangohud(&mut t, "25.08", "", "25.08");
    assert_eq!(mh_check(&t), "ok MangoHud layer present (25.08); no Steam to check against ");
}

#[test]
fn doctor_a_list_with_no_mangohud_entry_is_not_a_finding() {
    let mut t = T::new();
    stub_mangohud(&mut t, "", "25.08", "");
    assert_eq!(mh_check(&t), "ok the MangoHud layer is not in the defaults ");
    // no list (or no flatpak): nothing to check against
    fs::remove_file(t.p("flatpaks.list")).unwrap();
    assert_eq!(mh_check(&t), "ok no flatpak defaults here ");
}

#[test]
fn doctor_a_commented_out_entry_is_not_read_as_a_pin() {
    let mut t = T::new();
    stub_mangohud(&mut t, "25.08", "25.08", "25.08");
    let c = mh_check(&t);
    assert!(!c.contains("99.99") && c.starts_with("ok"), "{c}");
}

#[test]
fn doctor_mangohud_never_fails_the_exit_code_it_only_warns() {
    let mut t = T::new();
    stub_mangohud(&mut t, "", "25.08", "25.08");
    let r = t.run(&["doctor", "mangohud", "--json"]);
    assert!(check(&r.out, "mangohud").starts_with("warn"));
    assert_eq!(r.status, 0);
}

// ---------------------------------------------------------------------------
// flatpak-gl
// ---------------------------------------------------------------------------

const GL_DEF: &str = "org.freedesktop.Platform.GL.default=d1";
const GL32_DEF: &str = "org.freedesktop.Platform.GL32.default=d2";
const GL_NV: &str = "org.freedesktop.Platform.GL.nvidia-615-71-09";
const GL32_NV: &str = "org.freedesktop.Platform.GL32.nvidia-615-71-09";

/// runtimes: installed, space separated
fn stub_gl(t: &mut T, runtimes: &str) {
    t.variant("nvidia-open");
    t.write("nvidia-version", "615.71.09\n");
    t.write("modules", "nvidia 1 0 - Live 0x0\n");
    let (run, roots) = (t.s("run"), t.s("flatpak"));
    fs::create_dir_all(&run).unwrap();
    t.set("PULSAR_FLATPAK_RUN", &run);
    t.set("PULSAR_FLATPAK_ROOTS", &roots);
    t.set("GL_RUNTIMES", runtimes);
    t.set("PS", &t.s("ps"));
    t.write("ps", "");
    t.stub("flatpak", "#!/bin/sh\ncase \"$1\" in\n    list) printf '%s\\n' $GL_RUNTIMES ;;\n    ps)   cat \"$PS\" ;;\nesac\nexit 0\n");
}

fn deploy(t: &T, kind: &str, commit: &str) {
    fs::create_dir_all(t.p(&format!("flatpak/runtime/org.freedesktop.Platform.{kind}.nvidia-615-71-09/x86_64/1.4/{commit}")))
        .unwrap();
}

fn instance(t: &T, id: &str, app: &str, exts: &[&str]) {
    t.write(
        &format!("run/{id}/info"),
        &format!("[Application]\nname={app}\n\n[Instance]\nruntime-extensions={}\n", exts.join(";")),
    );
    let mut ps = t.read("ps");
    ps.push_str(&format!("{id}\t{app}\n"));
    t.write("ps", &ps);
}

fn gl_check(t: &T) -> String {
    doctor_check(t, "flatpak-gl")
}

#[test]
fn doctor_an_app_holding_the_live_extension_is_ok() {
    let mut t = T::new();
    stub_gl(&mut t, GL_NV);
    deploy(&t, "GL", "c1");
    instance(&t, "1", "com.discordapp.Discord", &[GL_DEF, &format!("{GL_NV}=c1")]);
    assert_eq!(gl_check(&t), "ok running Flatpak apps have the NVIDIA 615.71.09 driver ");
}

#[test]
fn regression_an_app_that_started_before_the_extension_landed_is_stale() {
    let mut t = T::new();
    stub_gl(&mut t, GL_NV);
    deploy(&t, "GL", "c1");
    instance(&t, "1", "com.valvesoftware.Steam", &[GL_DEF]);
    assert_eq!(
        gl_check(&t),
        "warn Steam started without the NVIDIA 615.71.09 driver quit fully and reopen; until then, games launched from it get the iGPU and can show a black window"
    );
    // two apps, one name each
    instance(&t, "2", "com.other.Steam", &[GL_DEF]);
    instance(&t, "3", "com.discordapp.Discord", &[GL_DEF]);
    assert!(gl_check(&t).starts_with("warn Steam, Discord started without"));
}

#[test]
fn regression_an_app_holding_a_redeployed_and_deleted_commit_is_stale() {
    let mut t = T::new();
    stub_gl(&mut t, GL_NV);
    deploy(&t, "GL", "c2");
    instance(&t, "1", "com.valvesoftware.Steam", &[GL_DEF, &format!("{GL_NV}=c1")]);
    assert!(gl_check(&t).starts_with("warn Steam started without"));
}

#[test]
fn doctor_a_multiarch_app_is_held_to_gl32_as_well() {
    let mut t = T::new();
    stub_gl(&mut t, &format!("{GL_NV} {GL32_NV}"));
    deploy(&t, "GL", "c1");
    instance(&t, "1", "com.valvesoftware.Steam", &[GL_DEF, GL32_DEF, &format!("{GL_NV}=c1")]);
    assert!(gl_check(&t).starts_with("warn"));
    deploy(&t, "GL32", "c3");
    t.write("ps", "");
    instance(&t, "1", "com.valvesoftware.Steam", &[GL_DEF, GL32_DEF, &format!("{GL_NV}=c1"), &format!("{GL32_NV}=c3")]);
    assert!(gl_check(&t).starts_with("ok"));
}

#[test]
fn doctor_an_app_with_no_gl_extension_point_is_not_judged() {
    let mut t = T::new();
    stub_gl(&mut t, GL_NV);
    instance(&t, "1", "org.example.NoGL", &["org.fedoraproject.Platform.GL.default=x"]);
    assert!(gl_check(&t).starts_with("ok"));
}

#[test]
fn doctor_a_missing_extension_names_the_unit_that_installs_it() {
    let mut t = T::new();
    stub_gl(&mut t, "");
    instance(&t, "1", "com.valvesoftware.Steam", &[GL_DEF]);
    assert_eq!(
        gl_check(&t),
        "warn Flatpak GL driver for NVIDIA 615.71.09 is missing or incomplete; Flatpak games run on the wrong GPU sudo systemctl start pulsar-gl-nvidia.service"
    );
}

#[test]
fn doctor_the_vanilla_image_has_no_flatpak_gl_finding_at_all() {
    let mut t = T::new();
    stub_gl(&mut t, GL_NV);
    t.variant("vanilla");
    assert_eq!(gl_check(&t), "");
    // nor a driver that is not loaded, nor a machine with no flatpak
    t.variant("nvidia");
    t.write("nvidia-version", "\n");
    assert_eq!(gl_check(&t), "");
    t.write("nvidia-version", "615.71.09\n");
    fs::remove_file(t.p("stub/flatpak")).unwrap();
    assert_eq!(gl_check(&t), "");
}

#[test]
fn doctor_flatpak_gl_never_fails_the_exit_code_it_only_warns() {
    let mut t = T::new();
    stub_gl(&mut t, GL_NV);
    instance(&t, "1", "com.valvesoftware.Steam", &[GL_DEF]);
    let r = t.run(&["doctor", "flatpak-gl", "--json"]);
    assert!(check(&r.out, "flatpak-gl").starts_with("warn"));
    assert_eq!(r.status, 0);
}

#[test]
fn doctor_flatpak_gl_notify_says_so_once_per_stale_instance_and_again_for_a_new_one() {
    let mut t = T::new();
    stub_gl(&mut t, GL_NV);
    deploy(&t, "GL", "c1");
    instance(&t, "111", "com.valvesoftware.Steam", &[GL_DEF]);
    let r = t.run(&["doctor", "flatpak-gl", "--notify"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert!(r.out.starts_with("warn  flatpak-gl     Steam started without"));
    t.run(&["doctor", "flatpak-gl", "--notify"]);
    assert_eq!(
        t.read("notes"),
        "--app-name=Pulsar --icon=dialog-warning Restart Steam to use the NVIDIA GPU Its games run on the iGPU and can show a black window. Quit it from its menu (Steam: Steam > Exit).\n"
    );
    assert_eq!(t.read("state/gl-notified"), "111 \n");
    // a second stale instance is news
    instance(&t, "222", "com.discordapp.Discord", &[GL_DEF]);
    t.run(&["doctor", "flatpak-gl", "--notify"]);
    let notes = t.read("notes");
    assert_eq!(notes.lines().count(), 2);
    assert!(notes.ends_with("Restart Steam, Discord to use the NVIDIA GPU Their games run on the iGPU and can show a black window. Quit each from its menu (Steam: Steam > Exit).\n"));
    assert_eq!(t.read("state/gl-notified"), "111 222 \n");
}

#[test]
fn doctor_flatpak_gl_notify_stays_quiet_while_the_extension_is_still_missing() {
    let mut t = T::new();
    stub_gl(&mut t, "");
    instance(&t, "1", "com.valvesoftware.Steam", &[GL_DEF]);
    let r = t.run(&["doctor", "flatpak-gl", "--notify"]);
    assert_eq!(r.status, 0);
    assert_eq!(t.read("notes"), "");
    assert!(!t.p("state/gl-notified").exists());
}

#[test]
fn doctor_flatpak_gl_gl32_still_to_land_is_missing_not_a_reason_to_restart() {
    let mut t = T::new();
    stub_gl(&mut t, GL_NV);
    deploy(&t, "GL", "c1");
    instance(&t, "1", "com.valvesoftware.Steam", &[GL_DEF, GL32_DEF, &format!("{GL_NV}=c1")]);
    let r = t.run(&["doctor", "flatpak-gl", "--notify"]);
    assert!(r.out.starts_with("warn  flatpak-gl     Flatpak GL driver for NVIDIA 615.71.09 is missing or incomplete"), "{}", r.out);
    assert_eq!(t.read("notes"), "");
}

#[test]
fn doctor_flatpak_gl_notify_a_state_that_can_t_be_written_ends_the_run() {
    let mut t = T::new();
    stub_gl(&mut t, GL_NV);
    instance(&t, "1", "com.valvesoftware.Steam", &[GL_DEF]);
    fs::write(t.p("notadir"), "").unwrap();
    let s = t.s("notadir/state");
    t.set("PULSAR_UPDATE_STATE", &s);
    let r = t.run(&["doctor", "flatpak-gl", "--notify", "--json"]);
    // the state folder can't be made: no JSON, one line saying why
    assert_eq!(r.status, 1);
    assert_eq!(r.out, "");
    assert_eq!(r.err, format!("pulsar: {s}: Not a directory (os error 20)\n"));
}

// ---------------------------------------------------------------------------
// greenboot, a failing flatpak, unreadable deployments
// ---------------------------------------------------------------------------

#[test]
fn doctor_does_not_claim_greenboot_is_healthy_when_it_is_absent() {
    let t = T::new();
    // no systemctl at all: is-enabled said nothing
    assert_eq!(
        doctor_check(&t, "greenboot"),
        "warn greenboot is not installed on this deployment a boot that fails its health checks will not be rolled back"
    );
    // is-enabled prints not-found AND exits nonzero
    t.stub("systemctl", "#!/bin/sh\ncase \"$*\" in *is-enabled*) echo not-found; exit 1 ;; esac\nexit 1\n");
    assert!(doctor_check(&t, "greenboot").starts_with("warn greenboot is not installed"));
    t.stub("systemctl", "#!/bin/sh\ncase \"$*\" in *is-enabled*) echo masked; exit 1 ;; esac\nexit 1\n");
    assert_eq!(
        doctor_check(&t, "greenboot"),
        "warn greenboot is masked a boot that fails its health checks will not be rolled back: sudo systemctl unmask --now greenboot-healthcheck.service"
    );
}

#[test]
fn doctor_a_greenboot_that_has_not_run_is_not_a_green_boot() {
    let t = T::new();
    t.stub(
        "systemctl",
        "#!/bin/sh\ncase \"$*\" in\n    *is-enabled*greenboot*) echo enabled ;;\n    *\"-p Result\"*greenboot*) echo \"${RESULT:-success}\" ;;\n    *\"-p ActiveState\"*greenboot*) echo \"$ACTIVE\" ;;\n    *) exit 1 ;;\nesac\n",
    );
    let mut t = t;
    t.set("ACTIVE", "inactive");
    assert_eq!(
        doctor_check(&t, "greenboot"),
        "warn health checks have not finished this boot (inactive) journalctl -u greenboot-healthcheck.service"
    );
    t.set("ACTIVE", "");
    assert!(doctor_check(&t, "greenboot").starts_with("warn health checks have not finished this boot (unknown)"));
    t.set("ACTIVE", "active");
    assert_eq!(doctor_check(&t, "greenboot"), "ok health checks passed boot marked green");
    // a red boot fails the run
    t.set("RESULT", "exit-code");
    let r = t.run(&["doctor", "--json"]);
    assert_eq!(check(&r.out, "greenboot"), "fail last health check result: exit-code journalctl -u greenboot-healthcheck.service");
    assert_eq!(r.status, 1);
}

#[test]
fn doctor_a_disabled_greenboot_says_rollback_is_not_armed() {
    let t = T::new();
    t.stub("systemctl", "#!/bin/sh\ncase \"$*\" in *is-enabled*) echo disabled; exit 1 ;; esac\nexit 1\n");
    assert_eq!(
        doctor_check(&t, "greenboot"),
        "warn greenboot is installed but disabled a boot that fails its health checks will not be rolled back: sudo systemctl enable greenboot-healthcheck.service"
    );
}

#[test]
fn doctor_a_failing_flatpak_still_yields_a_whole_json_report() {
    let t = T::new();
    t.stub("flatpak", "#!/bin/sh\nexit 1\n");
    let r = t.run(&["doctor", "--json"]);
    assert!(checks(&r.out).len() > 3, "{}", r.all());
    assert_eq!(
        check(&r.out, "flathub"),
        "warn flathub remote is not configured add it with: flatpak remote-add --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo"
    );
    assert!(check(&r.out, "fedora").starts_with("warn fedora remote is not configured"));
}

#[test]
fn doctor_flathub_filtered_or_not_and_fedora_by_its_name_alone() {
    let t = T::new();
    t.stub(
        "flatpak",
        "#!/bin/sh\ncase \"$*\" in\n    \"remotes --columns=name,options\") printf 'flathub\\t%s\\nfedora-testing\\t\\n' \"$OPTS\" ;;\n    \"remotes --columns=name\") printf 'flathub\\n%s\\n' \"$FEDORA\" ;;\nesac\n",
    );
    let mut t = t;
    t.set("OPTS", "filter=/etc/x");
    t.set("FEDORA", "fedora-testing");
    let r = t.run(&["doctor", "flathub", "fedora", "--json"]);
    assert_eq!(
        check(&r.out, "flathub"),
        "warn flathub is filtered apps outside its filter cannot be installed from it; fix: sudo flatpak remote-modify --system --no-filter flathub"
    );
    assert_eq!(
        check(&r.out, "fedora"),
        "warn fedora remote is not configured the stock Silverblue apps cannot install; it ships at /etc/flatpak/remotes.d/fedora.flatpakrepo"
    );
    t.set("OPTS", "system");
    t.set("FEDORA", "fedora");
    let r = t.run(&["doctor", "flathub", "fedora"]);
    assert_eq!(r.out, "ok    flathub        flathub present and unfiltered\nok    fedora         fedora remote present\n");
    // Fedora 45 ships an "# Unfiltered" filter file referenced by xa.filter:
    // flatpak reports "filtered", yet every rule line is a comment or blank.
    t.write("empty.filter", "# Unfiltered\n\n");
    t.write("flatpak-repo-config", &format!("[remote \"flathub\"]\nxa.filter={}\n", t.s("empty.filter")));
    t.set("OPTS", "system,filtered");
    let r = t.run(&["doctor", "flathub", "--json"]);
    assert_eq!(check(&r.out, "flathub"), "ok flathub present and unfiltered ");
    // A real filter rule still warns.
    t.write("empty.filter", "deny *\nallow org.gnome.*\n");
    let r = t.run(&["doctor", "flathub", "--json"]);
    assert!(check(&r.out, "flathub").starts_with("warn flathub is filtered "), "{}", r.out);
}

#[test]
fn doctor_apps_reports_stamp_live_status_and_skips_when_absent() {
    let t = T::new();
    // Neither stamp nor status file: silent in full run, skip when named.
    assert_eq!(doctor_check(&t, "apps"), "");
    assert_eq!(t.run(&["doctor", "apps"]).out, "skip  apps           does not apply on this machine\n");
    // Running status reports progress and current app.
    t.write("flatpaks-status.json", r#"{"state":"running","done":4,"total":12,"current":"com.valvesoftware.Steam"}"#);
    assert_eq!(
        doctor_check(&t, "apps"),
        "warn installing default apps (4 of 12) downloading com.valvesoftware.Steam"
    );
    // Waiting for network warns with setup hint.
    t.write("flatpaks-status.json", r#"{"state":"waiting-network","done":0,"total":12}"#);
    assert_eq!(
        doctor_check(&t, "apps"),
        "warn waiting for network to install default apps connect to a network or run: sudo pulsar setup apps"
    );
    // Partial warns with missing count.
    t.write("flatpaks-status.json", r#"{"state":"partial","done":10,"total":12,"missing":2}"#);
    assert_eq!(
        doctor_check(&t, "apps"),
        "warn default apps unfinished (2 missing) systemctl status pulsar-flatpaks.service or sudo pulsar setup apps"
    );
    // Stamp present wins and reports ok.
    t.write("pulsar-state/flatpaks-installed", "");
    assert_eq!(doctor_check(&t, "apps"), "ok default apps installed ");
}

#[test]
fn doctor_unreadable_deployment_status_is_a_warning_not_no_update_staged() {
    let t = T::new();
    t.stub("rpm-ostree", "#!/bin/sh\nexit 1\n");
    assert_eq!(doctor_check(&t, "updates"), "warn could not read deployment status rpm-ostree status --json");
    t.stub("rpm-ostree", "#!/bin/sh\necho 'not json'\n");
    assert_eq!(doctor_check(&t, "updates"), "warn could not read deployment status rpm-ostree status --json");
    assert_eq!(doctor_check(&t, "origin"), "ok not pinned to a digest ");
}

// ---------------------------------------------------------------------------
// origin and updates (rpm-ostree)
// ---------------------------------------------------------------------------

fn stub_ostree(t: &T, json: &str) {
    t.write("status.json", json);
    t.stub("rpm-ostree", &format!("#!/bin/sh\ncat '{}'\n", t.s("status.json")));
}

const LAYERED_STATUS: &str = r#"{"deployments":[{"booted":true,"version":"44.1","requested-packages":["a","b"],"requested-local-packages":["c.rpm"]}]}"#;
const CLEAN_STATUS: &str = r#"{"deployments":[{"booted":true,"version":"44.1"}]}"#;

#[test]
fn doctor_reports_layering_on_the_booted_deployment() {
    let t = T::new();
    stub_ostree(&t, LAYERED_STATUS);
    assert_eq!(
        doctor_check(&t, "updates"),
        "ok no update staged 1 deployment(s), 0 pinned, 3 layered, so updates go through rpm-ostree"
    );
}

#[test]
fn doctor_does_not_invent_layering_on_a_clean_deployment() {
    let t = T::new();
    stub_ostree(&t, CLEAN_STATUS);
    assert_eq!(doctor_check(&t, "updates"), "ok no update staged 1 deployment(s), 0 pinned");
}

#[test]
fn layering_on_a_deployment_that_is_not_booted_is_not_this_system_s() {
    let t = T::new();
    stub_ostree(
        &t,
        r#"{"deployments":[{"booted":true,"version":"44.1"},{"staged":true,"version":"44.2","requested-packages":["x"],"pinned":true}]}"#,
    );
    let c = doctor_check(&t, "updates");
    assert_eq!(c, "ok update staged: 44.2 restart to use it");
    assert!(!c.contains("layered"));
}

#[test]
fn doctor_fails_a_digest_pinned_origin_and_names_the_fix() {
    let t = T::new();
    stub_ostree(
        &t,
        r#"{"deployments":[{"booted":true,"version":"44.1","container-image-reference":"ostree-unverified-registry:ghcr.io/x/pulsar-nvidia@sha256:abc"}]}"#,
    );
    let r = t.run(&["doctor", "--json"]);
    assert_eq!(
        check(&r.out, "origin"),
        "fail this system follows one image digest, so it will never update fix: sudo rpm-ostree rebase ostree-unverified-registry:ghcr.io/x/pulsar-nvidia:latest"
    );
    assert_eq!(r.status, 1);
}

#[test]
fn a_tag_following_origin_is_not_mistaken_for_a_pinned_one() {
    let t = T::new();
    stub_ostree(
        &t,
        r#"{"deployments":[{"booted":true,"version":"44.1","container-image-reference":"ostree-unverified-registry:ghcr.io/x/pulsar:latest","container-image-reference-digest":"sha256:aaa"}]}"#,
    );
    assert_eq!(doctor_check(&t, "origin"), "ok not pinned to a digest ");
}

// ---------------------------------------------------------------------------
// nvidia, GPU containers
// ---------------------------------------------------------------------------

fn pci_fixture(t: &T, devs: &[(&str, &str)]) {
    let _ = fs::remove_dir_all(t.p("pci"));
    for (i, (v, c)) in devs.iter().enumerate() {
        t.write(&format!("pci/0000:00:0{i}.0/vendor"), &format!("{v}\n"));
        t.write(&format!("pci/0000:00:0{i}.0/class"), &format!("{c}\n"));
    }
}

fn nvidia_status(t: &T) -> String {
    doctor_check(t, "nvidia")
}

#[test]
fn doctor_an_nvidia_gpu_with_no_module_loaded_fails() {
    let t = T::new();
    t.variant("nvidia-open");
    pci_fixture(&t, &[("0x8086", "0x030000"), ("0x10de", "0x030000")]);
    assert_eq!(
        nvidia_status(&t),
        "fail NVIDIA image, but no nvidia module is loaded with Secure Boot on, the module loads only after Pulsar's key is enrolled: mokutil --test-key /etc/pki/pulsar/MOK.der (enroll with: sudo mokutil --import /etc/pki/pulsar/MOK.der, then reboot)"
    );
}

#[test]
fn doctor_the_nvidia_image_on_a_machine_with_no_nvidia_gpu_warns_and_says_which_image_fits() {
    let t = T::new();
    t.variant("nvidia-open");
    pci_fixture(&t, &[("0x8086", "0x030000"), ("0x10de", "0x040300")]);
    assert_eq!(
        nvidia_status(&t),
        "warn NVIDIA image, but this machine has no NVIDIA GPU the vanilla image fits it: sudo bootc switch ghcr.io/arclight-digital/pulsar:latest"
    );
}

#[test]
fn doctor_no_readable_pci_bus_keeps_the_strict_reading() {
    let t = T::new();
    t.variant("nvidia-open");
    assert!(nvidia_status(&t).starts_with("fail "));
    // vanilla says nothing; no manifest asks the modules
    t.variant("vanilla");
    assert_eq!(nvidia_status(&t), "");
    fs::remove_file(t.p("manifest.json")).unwrap();
    assert_eq!(nvidia_status(&t), "");
    t.write("modules", "nvidia 1 0 - Live 0x0\n");
    assert!(nvidia_status(&t).starts_with("ok nvidia-open "));
}

/// running driver, the spec's ("" none), the SELinux boolean
fn stub_cdi(t: &T, running: &str, spec: &str, sebool: &str) {
    t.variant("nvidia-open");
    write_exe(&t.p("nvidia-ctk"), "#!/bin/sh\n");
    t.write("nvidia-version", &format!("{running}\n"));
    fs::create_dir_all(t.p("etc-cdi")).unwrap();
    fs::create_dir_all(t.p("run-cdi")).unwrap();
    t.write("booleans/container_use_xserver_devices", &format!("{sebool} {sebool}\n"));
    if !spec.is_empty() {
        cdi_spec(t, "run-cdi/nvidia.yaml", spec);
    }
}

fn cdi_spec(t: &T, rel: &str, v: &str) {
    t.write(
        rel,
        &format!("---\ncdiVersion: 0.7.0\nkind: nvidia.com/gpu\ndevices:\n    - name: all\ncontainerEdits:\n    hooks:\n        - hookName: createContainer\n          path: /usr/bin/nvidia-cdi-hook\n          args:\n            - nvidia-cdi-hook\n            - enable-cuda-compat\n            - --host-driver-version={v}\n    mounts:\n        - hostPath: /usr/lib64/libcuda.so.{v}\n          containerPath: /usr/lib64/libcuda.so.{v}\n"),
    );
}

fn gpu_check(t: &T) -> String {
    doctor_check(t, "gpu-containers")
}

#[test]
fn doctor_a_cdi_spec_for_the_running_driver_is_ok_and_says_how_to_use_it() {
    let t = T::new();
    stub_cdi(&t, "615.71.09", "615.71.09", "1");
    assert_eq!(gpu_check(&t), "ok CDI spec matches driver 615.71.09 podman run --rm --device nvidia.com/gpu=all IMAGE");
}

#[test]
fn doctor_a_cdi_spec_for_another_driver_is_stale_and_names_the_file() {
    let t = T::new();
    stub_cdi(&t, "615.71.09", "610.57.04", "1");
    let f = t.s("run-cdi/nvidia.yaml");
    assert_eq!(
        gpu_check(&t),
        format!("warn stale CDI spec for driver 615.71.09: {f} (610.57.04) delete it: the boot unit keeps /var/run/cdi current, and a spec written by hand in /etc/cdi goes stale with every driver update")
    );
}

#[test]
fn doctor_a_hand_written_etc_cdi_spec_from_an_old_driver_is_caught_beside_a_fresh_one() {
    let t = T::new();
    stub_cdi(&t, "615.71.09", "615.71.09", "1");
    cdi_spec(&t, "etc-cdi/nvidia.yaml", "595.58.03");
    cdi_spec(&t, "etc-cdi/a.json", "590.1.1");
    cdi_spec(&t, "etc-cdi/B.yaml", "591.1.1");
    let c = gpu_check(&t);
    // the folders in order, each one's files sorted by name, .yaml before .json
    let (b, n, a) = (t.s("etc-cdi/B.yaml"), t.s("etc-cdi/nvidia.yaml"), t.s("etc-cdi/a.json"));
    assert!(c.starts_with(&format!("warn stale CDI spec for driver 615.71.09: {b} (591.1.1), {n} (595.58.03), {a} (590.1.1) ")), "{c}");
    assert!(!c.contains("run-cdi"));
}

#[test]
fn doctor_the_libcuda_soname_is_enough_when_the_compat_hook_is_absent() {
    let t = T::new();
    stub_cdi(&t, "615.71.09", "", "1");
    t.write("run-cdi/nvidia.yaml", "kind: nvidia.com/gpu\nmounts:\n  - hostPath: /usr/lib64/libcuda.so.615.71.09\n");
    assert!(gpu_check(&t).starts_with("ok"));
}

#[test]
fn doctor_a_spec_with_no_readable_driver_version_is_stale_not_ok() {
    let t = T::new();
    stub_cdi(&t, "615.71.09", "", "1");
    t.write("run-cdi/nvidia.yaml", "kind: nvidia.com/gpu\n");
    let f = t.s("run-cdi/nvidia.yaml");
    assert!(gpu_check(&t).starts_with(&format!("warn stale CDI spec for driver 615.71.09: {f} (no driver version)")));
}

#[test]
fn doctor_no_cdi_spec_at_all_warns_with_the_unit_to_restart() {
    let t = T::new();
    stub_cdi(&t, "615.71.09", "", "1");
    assert_eq!(
        gpu_check(&t),
        "warn no CDI spec, so containers cannot be given the GPU sudo systemctl restart nvidia-cdi-refresh.service; journalctl -b -u nvidia-cdi-refresh.service"
    );
}

#[test]
fn doctor_a_non_nvidia_cdi_spec_is_not_mistaken_for_the_gpu_one() {
    let t = T::new();
    stub_cdi(&t, "615.71.09", "", "1");
    t.write("etc-cdi/fpga.yaml", "cdiVersion: 0.7.0\nkind: example.com/fpga\n");
    assert!(gpu_check(&t).contains("no CDI spec"));
}

#[test]
fn doctor_selinux_blocking_container_gpu_access_is_reported_even_with_a_good_spec() {
    let t = T::new();
    stub_cdi(&t, "615.71.09", "615.71.09", "0");
    assert_eq!(
        gpu_check(&t),
        "warn CDI spec matches 615.71.09, but SELinux blocks containers from the GPU container_use_xserver_devices is off: systemctl status pulsar-gpu-containers.service"
    );
}

#[test]
fn doctor_the_gpu_container_check_only_warns_never_fails() {
    let t = T::new();
    stub_cdi(&t, "615.71.09", "610.57.04", "0");
    assert!(gpu_check(&t).starts_with("warn"));
}

#[test]
fn doctor_the_gpu_container_check_is_silent_on_vanilla_and_on_pre_toolkit_images() {
    let t = T::new();
    stub_cdi(&t, "615.71.09", "", "1");
    t.variant("vanilla");
    assert_eq!(gpu_check(&t), "");
    stub_cdi(&t, "615.71.09", "", "1");
    fs::remove_file(t.p("nvidia-ctk")).unwrap();
    assert_eq!(gpu_check(&t), "");
}

#[test]
fn doctor_no_loaded_module_leaves_the_gpu_container_check_to_check_nvidia() {
    let t = T::new();
    stub_cdi(&t, "", "", "1");
    assert_eq!(gpu_check(&t), "");
}

// ---------------------------------------------------------------------------
// disk, suspend room
// ---------------------------------------------------------------------------

#[test]
fn doctor_the_disk_check_goes_by_free_space_not_percent_used() {
    let mut t = T::new();
    let disk = |t: &T| doctor_check(t, "disk");
    t.set("DF_PCT", "85");
    t.set("DF_AVAIL", "9600000000");
    let r = t.run(&["doctor", "--json"]);
    assert_eq!(r.status, 1);
    assert_eq!(
        check(&r.out, "disk"),
        format!("fail {} has 9.6 GB free staging an update needs about 10 GB free; with less, it fails, often with what looks like a network error", root())
    );
    t.set("DF_PCT", "91");
    t.set("DF_AVAIL", "180000000000");
    assert_eq!(disk(&t), format!("ok {} has 180.0 GB free (91% used) ", root()));
    t.set("DF_PCT", "60");
    t.set("DF_AVAIL", "14000000000");
    assert_eq!(disk(&t), format!("warn {} has 14.0 GB free staging an update needs about 10 GB free", root()));
    t.set("DF_AVAIL", "10000000000");
    assert!(disk(&t).starts_with("warn "));
    t.set("DF_AVAIL", "20000000000");
    assert!(disk(&t).starts_with("ok "));
    // digits past 64 bits are no number: said once, and the disk passes
    t.set("DF_AVAIL", "99999999999999999999");
    let r = t.run(&["doctor", "disk"]);
    assert_eq!(r.err, "pulsar: 99999999999999999999: not a number\n");
    assert!(r.out.starts_with(&format!("ok    disk           {} has 100000000000.0 GB free", root())), "{}", r.out);
    t.set("DF_AVAIL", "20000000000");
    // df failing is a warning, not a pass
    t.stub("df", "#!/bin/sh\nexit 1\n");
    assert_eq!(disk(&t), format!("warn could not read free space on {} ", root()));
}

#[test]
fn doctor_suspend_room_on_the_nvidia_image_fails_when_var_has_less_free_than_the_gpu_s_memory() {
    let mut t = T::new();
    t.write("params", "PreserveVideoMemoryAllocations: 1\nTemporaryFilePath: \"/var/lib/systemd/sleep\"\n");
    t.stub("smi", "#!/bin/sh\nprintf \"16303\\n\"\n");
    let smi = t.s("stub/smi");
    t.set("PULSAR_NVIDIA_SMI", &smi);
    t.set("FREE", "3000000000");
    let r = t.run(&["doctor", "suspend-room", "--json"]);
    assert_eq!(r.status, 1, "{}", r.all());
    assert_eq!(
        check(&r.out, "suspend-room"),
        "fail suspend will fail: 3.0 GB free, the GPU needs 17 GB the NVIDIA driver saves the GPU's memory to /var/lib/systemd/sleep as the machine suspends, and aborts without room; free some space (pulsar agent disk lists what agents left)"
    );
    t.set("FREE", "17094934529");
    let r = t.run(&["doctor", "suspend-room", "--json"]);
    assert_eq!(r.status, 0);
    assert_eq!(check(&r.out, "suspend-room"), "ok room to suspend: 17.1 GB free, the GPU needs 17 GB ");
    // two GPUs: both are saved
    t.stub("smi", "#!/bin/sh\nprintf \"8000\\n8000\\n\"\n");
    t.set("FREE", "10000000000");
    assert!(check(&t.run(&["doctor", "suspend-room", "--json"]).out, "suspend-room").starts_with("fail"));
    // nvidia-smi printing a size and then failing: its size is not used,
    // and the check doesn't apply (no df asked)
    t.stub("smi", "#!/bin/sh\nprintf \"16303\\n\"\nexit 1\n");
    t.set("FREE", "1");
    t.stub("df", "#!/bin/sh\necho df >> \"$DF_LOG\"\nprintf 'Avail\\n%s\\n' \"$FREE\"\n");
    let dl = t.s("df.log");
    t.set("DF_LOG", &dl);
    let r = t.run(&["doctor", "suspend-room", "--json"]);
    assert_eq!((r.status, check(&r.out, "suspend-room").as_str()), (0, "skip does not apply on this machine "));
    assert_eq!(t.read("df.log"), "");
    t.stub("smi", "#!/bin/sh\nprintf \"8000\\n8000\\n\"\n");
    t.stub(
        "df",
        "#!/bin/sh\ncase \"$*\" in\n    *-B1*pcent,avail*) printf 'Use%%        Avail\\n %s%% %s\\n' \"${DF_PCT:-50}\" \"${DF_AVAIL:-100000000000}\" ;;\n    *) printf 'Avail\\n%s\\n' \"$FREE\" ;;\nesac\n",
    );
    // df saying nothing
    t.set("FREE", "");
    assert_eq!(
        check(&t.run(&["doctor", "suspend-room", "--json"]).out, "suspend-room"),
        "warn could not read free space for /var/lib/systemd/sleep "
    );
    // without preserved video memory there is nothing to check
    t.write("params", "PreserveVideoMemoryAllocations: 0\n");
    t.set("FREE", "1");
    let r = t.run(&["doctor", "suspend-room", "--json"]);
    assert_eq!(check(&r.out, "suspend-room"), "skip does not apply on this machine ");
    let nx = t.s("nonexistent");
    t.set("PULSAR_NVIDIA_PARAMS", &nx);
    let r = t.run(&["doctor", "--json"]);
    assert!(!r.out.contains("suspend-room"));
}

// ---------------------------------------------------------------------------
// cli
// ---------------------------------------------------------------------------

fn cli_check(t: &T) -> String {
    doctor_check(t, "cli").trim_end().to_string()
}

#[test]
fn doctor_an_editor_s_pulsar_earlier_on_path_is_a_warning_that_names_it() {
    let mut t = T::new();
    t.set("PULSAR_SYSTEM_CLI", BIN);
    t.stub("pulsar", "#!/bin/sh\necho \"Pulsar editor\"\n");
    let p = t.s("stub/pulsar");
    assert!(cli_check(&t).starts_with(&format!("warn another 'pulsar' comes first on PATH: {p} ")));
    let r = t.run(&["doctor", "cli", "--json"]);
    assert!(r.out.contains(&format!("probably the Pulsar code editor; typing 'pulsar' runs it. Use {BIN}, or rename that one")));
    // a file that can't run still counts, where no other can
    fs::set_permissions(t.p("stub/pulsar"), fs::Permissions::from_mode(0o644)).unwrap();
    assert!(cli_check(&t).starts_with(&format!("warn another 'pulsar' comes first on PATH: {p} ")));
}

#[test]
fn doctor_a_usr_bin_pulsar_that_is_not_ours_fails() {
    let mut t = T::new();
    write_exe(&t.p("fake"), "#!/bin/sh\necho \"Pulsar editor\"\n");
    let f = t.s("fake");
    t.set("PULSAR_SYSTEM_CLI", &f);
    assert_eq!(cli_check(&t), format!("fail {f} is not the Pulsar CLI (a layered Pulsar editor RPM?) the update checks call it; remove the package that replaced it (rpm-ostree status)"));
}

#[test]
fn doctor_our_own_cli_first_on_path_is_ok() {
    let mut t = T::new();
    t.set("PULSAR_SYSTEM_CLI", BIN);
    // the binary carries the line too, so its own copy passes
    std::os::unix::fs::symlink(BIN, t.p("stub/pulsar")).unwrap();
    assert_eq!(cli_check(&t), "ok 'pulsar' is this system's CLI");
    // and with no pulsar on PATH and none at /usr/bin's place, nothing to say
    fs::remove_file(t.p("stub/pulsar")).unwrap();
    let nx = t.s("none");
    t.set("PULSAR_SYSTEM_CLI", &nx);
    assert_eq!(cli_check(&t), "ok 'pulsar' is this system's CLI");
}

// ---------------------------------------------------------------------------
// crashes and GPU faults (report.sh's checks, run by doctor)
// ---------------------------------------------------------------------------

fn me() -> String {
    unsafe { libc::getuid() }.to_string()
}

fn crash_env(t: &mut T) {
    let m = me();
    t.write(
        "crashes.json",
        &format!(
            "[{{\"time\":1,\"pid\":101,\"uid\":{m},\"sig\":6,\"exe\":\"/usr/bin/wireplumber\"}},\n{{\"time\":2,\"pid\":202,\"uid\":{m},\"sig\":11,\"exe\":\"/usr/bin/foo\"}},\n{{\"time\":3,\"pid\":303,\"uid\":4242,\"sig\":11,\"exe\":\"/usr/bin/theirs\"}},\n{{\"time\":4,\"pid\":404,\"uid\":{m},\"sig\":6,\"exe\":\"/usr/bin/wireplumber\"}}]"
        ),
    );
    let l = t.s("crashes.json");
    t.set("CRASH_LIST", &l);
    t.set("CD_LOG", &t.s("coredumpctl.log"));
    t.stub(
        "coredumpctl",
        "#!/bin/sh\necho \"$*\" >> \"$CD_LOG\"\ncase \"$*\" in\n    *list*) [ -s \"$CRASH_LIST\" ] || { echo \"No coredumps found.\" >&2; exit 1; }; cat \"$CRASH_LIST\" ;;\nesac\n",
    );
    t.write("proc-stat", "cpu 1 2 3\nbtime 1764700000\n");
}

#[test]
fn doctor_crashes_counts_this_user_s_crashes_by_program_never_someone_else_s() {
    let mut t = T::new();
    crash_env(&mut t);
    let r = t.run(&["doctor", "crashes"]);
    assert_eq!(r.status, 0);
    assert_eq!(
        r.out,
        "warn  crashes        3 crash(es) of yours this boot: wireplumber (2), foo\n                     latest: wireplumber. pulsar agent ask --crash latest, or pulsar report --crash latest --text\n"
    );
    // this boot's, from /proc/stat's btime
    assert_eq!(t.read("coredumpctl.log"), "list --json=short --no-pager --since=@1764700000\n");
    t.write("crashes.json", "");
    let r = t.run(&["doctor", "crashes"]);
    assert_eq!(r.out, "ok    crashes        no crashes of yours this boot\n");
    // no coredumpctl: nothing to say
    fs::remove_file(t.p("stub/coredumpctl")).unwrap();
    assert_eq!(t.run(&["doctor", "crashes"]).out, "skip  crashes        does not apply on this machine\n");
}

#[test]
fn a_game_whose_path_has_a_quote_and_spaces_in_it_baldur_s_gate_3_is_counted_and_announced_once_and_doctor_still_answers() {
    let mut t = T::new();
    crash_env(&mut t);
    let mut j = t.read("crashes.json");
    j.truncate(j.len() - 1);
    j.push_str(&format!(",{{\"time\":6,\"pid\":606,\"uid\":{},\"sig\":11,\"exe\":\"/games/Baldur's Gate 3/bin/bg3\"}}]", me()));
    t.write("crashes.json", &j);
    let r = t.run(&["doctor", "crashes"]);
    assert_eq!(r.status, 0);
    assert!(r.out.starts_with("warn  crashes        4 crash(es) of yours this boot: wireplumber (2), "), "{}", r.out);
    assert!(r.out.lines().next().unwrap().contains("bg3") && r.out.lines().next().unwrap().contains("foo"));
    assert!(r.out.contains("latest: bg3. "));
}

#[test]
fn crashes_ignore_an_ignored_program_is_not_announced_but_still_counted_and_still_found_by_pid() {
    let mut t = T::new();
    crash_env(&mut t);
    t.write("crash-ignore", "wireplumber\n");
    assert!(t
        .run(&["doctor", "crashes"])
        .out
        .starts_with("warn  crashes        1 crash(es) of yours this boot: foo (2 ignored: pulsar crashes ignore list)\n"));
    t.write("crash-ignore", "wireplumber\nfoo\n");
    assert_eq!(
        t.run(&["doctor", "crashes"]).out,
        "ok    crashes        no crashes of yours this boot (3 ignored: pulsar crashes ignore list)\n"
    );
    // no notification for an ignored program
    notify_env(&mut t);
    fake_agent(&t, "claude");
    let r = t.run(&["doctor", "crashes", "--notify"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert_eq!(t.read("run.log"), "");
    t.write("crash-ignore", "wireplumber\n");
    t.run(&["doctor", "crashes", "--notify"]);
    assert!(t.read("run.log").contains("foo crashed"));
    assert!(!t.read("run.log").contains("wireplumber crashed"));
    assert_eq!(t.read("sh.log"), "");
}

#[test]
fn crashes_ignore_a_pattern_with_a_slash_matches_the_end_of_the_path_not_the_name_anywhere() {
    let mut t = T::new();
    crash_env(&mut t);
    t.write("crash-ignore", "# comments and blank lines are fine\n\nlocal/bin/wireplumber\n");
    assert!(t.run(&["doctor", "crashes"]).out.contains("this boot: wireplumber (2), foo\n"));
    t.write("crash-ignore", "  usr/bin/wireplumber  # with a comment\n\tfoo");
    assert!(t
        .run(&["doctor", "crashes"])
        .out
        .starts_with("ok    crashes        no crashes of yours this boot (3 ignored"));
}

#[test]
fn crashes_ignore_a_folder_where_the_list_goes_ends_doctor_with_one_line() {
    // the ignore list is a folder: reading it fails, one line says so,
    // and doctor ends there
    let mut t = T::new();
    crash_env(&mut t);
    fs::create_dir_all(t.p("crash-ignore")).unwrap();
    let r = t.run(&["doctor", "crashes"]);
    assert_eq!(
        (r.status, r.out.as_str(), r.err.as_str()),
        (1, "", format!("pulsar: {}: Is a directory (os error 21)\n", t.s("crash-ignore")).as_str())
    );
    let r = t.run(&["--json", "doctor", "crashes"]);
    assert_eq!((r.status, r.out.as_str()), (1, ""));
    // with no crash to look up, the list is never read
    t.write("crashes.json", "");
    assert_eq!(t.run(&["doctor", "crashes"]).out, "ok    crashes        no crashes of yours this boot\n");
}

#[test]
fn crashes_the_latest_crash_named_by_basename_the_program() {
    // an executable whose name starts with - is named like any other
    let mut t = T::new();
    crash_env(&mut t);
    t.write("crashes.json", &format!("[{{\"time\":1,\"pid\":101,\"uid\":{},\"sig\":6,\"exe\":\"-weird\"}}]", me()));
    let r = t.run(&["doctor", "crashes"]);
    assert_eq!(
        r.out,
        "warn  crashes        1 crash(es) of yours this boot: -weird\n                     latest: -weird. pulsar agent ask --crash latest, or pulsar report --crash latest --text\n"
    );
    assert_eq!(r.err, "");
}

#[test]
fn doctor_an_empty_first_word_is_doctor() {
    // ${1:-doctor}, then shifted off
    let t = T::new();
    let want = t.run(&["doctor", "cli"]);
    let r = t.run(&["", "cli"]);
    assert_eq!((r.status, r.out.clone(), r.err.clone()), (want.status, want.out.clone(), want.err.clone()));
    assert!(r.out.contains("cli"), "{}", r.all());
    let want = t.run(&["--json", "doctor", "cli"]);
    assert_eq!(t.run(&["--json", "", "cli"]).out, want.out);
    assert_eq!(t.read("sh.log"), "");
}

fn gpu_env(t: &mut T) {
    t.variant("nvidia");
    t.write("modules", "nvidia 1 0 - Live 0x0\n");
    t.write("klog", "");
    let k = t.s("klog");
    t.set("KLOG", &k);
    t.set("JOURNAL_ERR", "");
    t.set("JOURNAL_ARGS", &t.s("journal.args"));
    t.stub(
        "journalctl",
        "#!/bin/sh\necho \"$*\" >> \"$JOURNAL_ARGS\"\n[ -n \"$JOURNAL_ERR\" ] && echo \"$JOURNAL_ERR\" >&2\ncat \"$KLOG\"\n",
    );
}

fn klog(t: &T, lines: &[&str]) {
    let mut k = t.read("klog");
    for l in lines {
        k.push_str(l);
        k.push('\n');
    }
    t.write("klog", &k);
}

const HIU_13: &str = "NVRM: Xid (PCI:0000:02:00): 13, pid=4242, name=GameThread, Graphics Exception: channel 0x00000028, Class 0000ce97, Offset 00000000, Data 00000000";
const HIU_13_DETAIL: &str = "NVRM: Xid (PCI:0000:02:00): 13, Graphics SM Warp Exception on (GPC 3, TPC 4, SM 1): MMU Fault";
const HIU_43: &str = "NVRM: Xid (PCI:0000:02:00): 43, pid=4242, name=GameThread, Ch 00000028";
const GONE_32: &str = "NVRM: Xid (PCI:0000:02:00): 32, pid=6161, name=StateOfDecay2-W, channel 0x00000014 intr0 00040000";
const UNKNOWN_31: &str = "NVRM: Xid (PCI:0000:02:00): 31, pid='<unknown>', name=<unknown>, Ch 00000010, intr 00000000. MMU Fault: ENGINE GRAPHICS GPC2 GPCCLIENT_T1_3 faulted @ 0x7f3a_1c400000. Fault is of type FAULT_PDE ACCESS_TYPE_VIRT_READ";
const UNKNOWN_13_WARP: &str = "NVRM: Xid (PCI:0000:02:00): 13, pid='<unknown>', name=<unknown>, Graphics SM Warp Exception on (GPC 3, TPC 4, SM 1): Out Of Range Address";
const UNKNOWN_13_ESR: &str = "NVRM: Xid (PCI:0000:02:00): 13, pid='<unknown>', name=<unknown>, Graphics Exception: ESR 0x51df30=0x1c813b60 0x51df34=0x4 0x51df28=0x0 0x51df2c=0x0";
const RESET_154: &str = "NVRM: Xid (PCI:0000:02:00): 154, GPU recovery action changed from 0x0 (None) to 0x1 (GPU Reset Required)";
const NONE_154: &str = "NVRM: Xid (PCI:0000:02:00): 154, GPU recovery action changed from 0x1 (GPU Reset Required) to 0x0 (None)";

#[test]
fn gpu_faults_the_gpu_itself_falling_off_the_bus_is_about_the_gpu_even_with_no_program_named() {
    let mut t = T::new();
    gpu_env(&mut t);
    klog(&t, &["NVRM: Xid (PCI:0000:02:00): 79, pid='<unknown>', name=<unknown>, GPU has fallen off the bus."]);
    let r = t.run(&["doctor", "gpu-faults"]);
    assert_eq!(
        r.out,
        "warn  gpu-faults     1 GPU fault(s) this boot: GPU (Xid 79)\n                     Xid 79: The NVIDIA GPU stopped answering the system.\n"
    );
    // and the temporary file for journalctl's complaints is gone
    assert_eq!(fs::read_dir(t.p("tmp")).unwrap().count(), 0);
}

#[test]
fn doctor_gpu_faults_counts_a_fault_tied_to_no_program_once_per_fault() {
    let mut t = T::new();
    gpu_env(&mut t);
    klog(&t, &[UNKNOWN_13_WARP, UNKNOWN_13_ESR, UNKNOWN_31]);
    let r = t.run(&["doctor", "gpu-faults"]);
    assert_eq!(r.status, 0);
    assert!(r.out.starts_with("warn  gpu-faults     2 GPU fault(s) this boot: an unnamed program (Xid 13), an unnamed program (Xid 31)\n"), "{}", r.out);
    // Xid 13: the advice
    assert!(r.out.contains("Xid 13: a fault in graphics work; Xid 31: a GPU memory access outside the program's own memory. If a game keeps faulting, disable DLSS"));
}

#[test]
fn gpu_faults_an_xid_154_back_to_no_recovery_action_is_not_news_one_asking_for_a_reset_is() {
    let mut t = T::new();
    gpu_env(&mut t);
    klog(&t, &[NONE_154]);
    assert_eq!(t.run(&["doctor", "gpu-faults"]).out, "ok    gpu-faults     no GPU faults this boot\n");
    klog(&t, &[RESET_154]);
    assert!(t.run(&["doctor", "gpu-faults"]).out.starts_with("warn  gpu-faults     1 GPU fault(s) this boot: GPU (Xid 154)\n"));
}

#[test]
fn doctor_gpu_faults_lists_this_boot_s_faults_by_the_names_the_watcher_found() {
    let mut t = T::new();
    gpu_env(&mut t);
    assert_eq!(t.run(&["doctor", "gpu-faults"]).out, "ok    gpu-faults     no GPU faults this boot\n");
    klog(&t, &[HIU_13, HIU_13_DETAIL, HIU_43, GONE_32]);
    // what the watcher wrote for this boot (and a name from another boot)
    t.write("state/gpu-faults", "boot-a\t4242\t13\tHell Is Us\nboot-b\t6161\t32\tOther\n");
    let r = t.run(&["doctor", "gpu-faults"]);
    assert_eq!(r.status, 0);
    assert!(r.out.starts_with("warn  gpu-faults     2 GPU fault(s) this boot: Hell Is Us (Xid 13), StateOfDecay2-W (Xid 32)\n"), "{}", r.out);
    assert!(r.out.contains("Xid 13: a fault in graphics work; Xid 32: a corrupted stream of GPU commands. If a game"));
    klog(&t, &[&HIU_13.replace("pid=4242", "pid=4243")]);
    let r = t.run(&["doctor", "gpu-faults", "--json"]);
    assert!(check(&r.out, "gpu-faults").starts_with("warn 3 GPU fault(s) this boot: Hell Is Us (Xid 13), StateOfDecay2-W (Xid 32), GameThread (Xid 13)"));
}

#[test]
fn doctor_gpu_faults_a_journal_error_file_that_cant_be_opened_is_said_once() {
    // the file mktemp named for journalctl's stderr can't be opened: one
    // line says so, journalctl doesn't run, and no fault is found
    let mut t = T::new();
    gpu_env(&mut t);
    klog(&t, &[HIU_13]);
    t.stub("mktemp", "#!/bin/sh\necho /nonexistent/dir/x\n");
    let r = t.run(&["doctor", "gpu-faults"]);
    assert_eq!(r.err, "pulsar: /nonexistent/dir/x: No such file or directory (os error 2)\n");
    assert_eq!(r.out, "ok    gpu-faults     no GPU faults this boot\n");
    assert_eq!(t.read("journal.args"), "");
}

#[test]
fn doctor_gpu_faults_says_so_when_it_cannot_read_the_kernel_log_silent_off_the_nvidia_image() {
    let mut t = T::new();
    gpu_env(&mut t);
    klog(&t, &[HIU_13]);
    t.set("JOURNAL_ERR", "Hint: You are currently not seeing messages from other users and the system.");
    assert_eq!(
        t.run(&["doctor", "gpu-faults"]).out,
        "warn  gpu-faults     cannot read the kernel log\n                     join the wheel, adm or systemd-journal group, or run: sudo pulsar doctor gpu-faults\n"
    );
    assert_eq!(fs::read_dir(t.p("tmp")).unwrap().count(), 0);
    t.variant("vanilla");
    assert_eq!(t.run(&["doctor", "gpu-faults"]).out, "skip  gpu-faults     does not apply on this machine\n");
    // nor does the watcher, which reads nothing
    let before = t.read("journal.args");
    let r = t.run(&["doctor", "gpu-faults", "--watch"]);
    assert_eq!((r.status, r.out.as_str()), (0, ""));
    assert_eq!(t.read("journal.args"), before);
    let r = t.run(&["doctor", "crashes", "--watch"]);
    assert_eq!(r.status, 1);
    assert!(r.err.contains("--watch goes with one check: pulsar doctor gpu-faults --watch"));
}

// ---------------------------------------------------------------------------
// the crash notifications and the GPU-fault watcher (report.sh's
// crashes_notify, crash_notify_one, gpu_faults_watch and what they call)
// ---------------------------------------------------------------------------

/// What crash_notify_one's transient unit runs, as report.sh has it.
const CRASH_SCRIPT: &str = r#"a=$(notify-send --app-name=Pulsar --icon=dialog-warning --action=ask="$1" --action=ignore="Ignore this" "$2" "$3") || exit 0
case "$a" in
    ask) exec ptyxis -s --new-window -d "$HOME" -x "$4" ;;
    ignore) exec "$5" crashes ignore add "$6" ;;
esac"#;

/// What gpu_fault_notify_one's transient unit runs, as report.sh has it.
const GPU_SCRIPT: &str = r#"if [ -n "$1" ] && [ -n "$6" ]; then
    a=$(notify-send --app-name=Pulsar --icon=dialog-warning --action=ask="$1" --action=ignore="Ignore this" "$2" "$3") || exit 0
elif [ -n "$1" ]; then
    a=$(notify-send --app-name=Pulsar --icon=dialog-warning --action=ask="$1" "$2" "$3") || exit 0
elif [ -n "$6" ]; then
    a=$(notify-send --app-name=Pulsar --icon=dialog-warning --action=ignore="Ignore this" "$2" "$3") || exit 0
else
    exec notify-send --app-name=Pulsar --icon=dialog-warning "$2" "$3"
fi
case "$a" in
    ask) [ -z "$1" ] || exec ptyxis -s --new-window -d "$HOME" -- "$5" agent ask "$4" ;;
    ignore) [ -z "$6" ] || exec "$5" crashes ignore add "$6" ;;
esac"#;

/// The notifications' stand-ins, as the bats file's crash_env has them:
/// systemd-run and notify-send write "$*" a line (run.log, notify.log),
/// and systemd-run each call's arguments, NUL-separated and a line each
/// (run.args).
fn notify_env(t: &mut T) {
    let (rl, nl, ra) = (t.s("run.log"), t.s("notify.log"), t.s("run.args"));
    t.set("RUN_LOG", &rl);
    t.set("NOTIFY_LOG", &nl);
    t.set("RUN_ARGS", &ra);
    t.stub("systemd-run", "#!/bin/sh\necho \"$*\" >> \"$RUN_LOG\"\nprintf '%s\\0' \"$@\" >> \"$RUN_ARGS\"\necho >> \"$RUN_ARGS\"\n");
    t.stub("notify-send", "#!/bin/sh\necho \"$*\" >> \"$NOTIFY_LOG\"\n");
}

/// a native install of `name`: on the PATH, doing nothing
fn fake_agent(t: &T, name: &str) {
    t.stub(name, "#!/bin/sh\nexit 0\n");
}

/// systemd-run's calls, each its arguments
fn run_calls(t: &T) -> Vec<Vec<String>> {
    t.read("run.args")
        .split("\0\n")
        .filter(|c| !c.is_empty())
        .map(|c| c.split('\0').map(String::from).collect())
        .collect()
}

fn count(hay: &str, needle: &str) -> usize {
    hay.lines().filter(|l| l.contains(needle)).count()
}

fn self_real() -> String {
    fs::canonicalize(BIN).unwrap().to_string_lossy().into_owned()
}

fn strings(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

/// crashes.json with one more crash of ours
fn add_crash(t: &T, pid: u32, exe: &str) {
    let mut j = t.read("crashes.json");
    j.truncate(j.len() - 1);
    j.push_str(&format!(",{{\"time\":9,\"pid\":{pid},\"uid\":{},\"sig\":11,\"exe\":\"{exe}\"}}]", me()));
    t.write("crashes.json", &j);
}

#[test]
fn crash_notifications_need_an_agent_and_come_once_per_program_per_boot() {
    let mut t = T::new();
    crash_env(&mut t);
    notify_env(&mut t);
    let r = t.run(&["doctor", "crashes", "--notify"]);
    assert_eq!(r.status, 0, "{}", r.all());
    // the check's own line first, as without --notify
    assert!(r.out.starts_with("warn  crashes        3 crash(es) of yours this boot"), "{}", r.out);
    assert_eq!(t.read("run.log"), "");
    fake_agent(&t, "claude");
    let r = t.run(&["doctor", "crashes", "--notify"]);
    assert_eq!(r.status, 0, "{}", r.all());
    let calls = run_calls(&t);
    assert_eq!(calls.len(), 2, "{calls:?}");
    // the newest wireplumber crash first, its buttons and what they run
    let me = self_real();
    let ask = format!("{me} agent ask --crash 404");
    let want = strings(&[
        "--user",
        "--collect",
        "--quiet",
        "--unit=pulsar-crash-404",
        "--",
        "sh",
        "-c",
        CRASH_SCRIPT,
        "sh",
        "Ask Claude Code",
        "wireplumber crashed",
        "Ask Claude Code opens a terminal with a redacted report of the crash.",
        &ask,
        &me,
        "wireplumber",
    ]);
    assert_eq!(calls[0], want);
    assert_eq!(calls[1][3], "--unit=pulsar-crash-202");
    assert_eq!(calls[1][10], "foo crashed");
    assert_eq!(t.read("state/crash-notified"), "boot-a\t/usr/bin/wireplumber\nboot-a\t/usr/bin/foo\n");
    // a third wireplumber abort is not news; a new program is
    t.run(&["doctor", "crashes", "--notify"]);
    assert_eq!(count(&t.read("run.log"), "--user"), 2);
    add_crash(&t, 505, "/usr/bin/bar");
    t.run(&["doctor", "crashes", "--notify"]);
    assert_eq!(count(&t.read("run.log"), "--user"), 3);
    assert!(t.read("run.log").lines().last().unwrap().contains("bar crashed"));
    // after a reboot, the same program is news again, and the last boot's
    // record goes
    t.write("boot_id", "boot-b\n");
    t.run(&["doctor", "crashes", "--notify"]);
    assert_eq!(count(&t.read("run.log"), "--user"), 6);
    assert!(!t.read("state/crash-notified").contains("boot-a"), "{}", t.read("state/crash-notified"));
    // without systemd-run: a plain notification that names the command
    fs::remove_file(t.p("stub/systemd-run")).unwrap();
    t.write("boot_id", "boot-c\n");
    t.run(&["doctor", "crashes", "--notify"]);
    assert!(t
        .read("notify.log")
        .contains("--app-name=Pulsar --icon=dialog-warning bar crashed Details: pulsar agent ask --crash 505\n"));
    // and without notify-send, nothing, but the record
    fs::remove_file(t.p("stub/notify-send")).unwrap();
    t.write("boot_id", "boot-d\n");
    let r = t.run(&["doctor", "crashes", "--notify"]);
    assert_eq!(r.status, 0);
    assert!(t.read("state/crash-notified").starts_with("boot-d\t"));
}

#[test]
fn crash_notifications_a_state_that_cant_be_written_ends_doctor_with_its_status() {
    // keeping the state is the last thing crashes_notify does, and doctor
    // ends with its status
    let mut t = T::new();
    crash_env(&mut t);
    notify_env(&mut t);
    fake_agent(&t, "claude");
    fs::create_dir_all(t.p("state/crash-notified/x")).unwrap();
    let r = t.run(&["doctor", "crashes", "--notify"]);
    assert_eq!(r.status, 1, "{}", r.all());
    assert!(r.err.ends_with(&format!("pulsar: {}: Is a directory (os error 21)\n", t.s("state/crash-notified"))), "{}", r.err);
    assert_eq!(count(&t.read("run.log"), "--user"), 2);
}

#[test]
fn crash_notifications_an_executable_named_with_a_dash_is_announced_by_that_name() {
    let mut t = T::new();
    crash_env(&mut t);
    notify_env(&mut t);
    fake_agent(&t, "claude");
    add_crash(&t, 707, "-weird");
    let r = t.run(&["doctor", "crashes", "--notify"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert_eq!(run_calls(&t)[0][10], "-weird crashed");
}

#[test]
fn a_game_whose_path_has_a_quote_and_spaces_in_it_baldur_s_gate_3_is_announced_once() {
    let mut t = T::new();
    crash_env(&mut t);
    notify_env(&mut t);
    fake_agent(&t, "claude");
    add_crash(&t, 606, "/games/Baldur's Gate 3/bin/bg3");
    let r = t.run(&["doctor", "crashes", "--notify"]);
    assert_eq!(r.status, 0, "{}", r.all());
    let n = count(&t.read("run.log"), "--user");
    assert_eq!(n, 3);
    assert_eq!(run_calls(&t)[0][10], "bg3 crashed");
    t.run(&["doctor", "crashes", "--notify"]);
    assert_eq!(count(&t.read("run.log"), "--user"), n, "announced again: {}", t.read("run.log"));
}

/// gpu_env, and the fixtures bats' gpu_env adds: a Flatpak Steam whose
/// game is in a second library, /proc with a Steam game (4242) and a
/// Faugus (Wine) game (5151), the stand-ins for the notifications.
fn gpu_watch_env(t: &mut T) {
    crash_env(t);
    gpu_env(t);
    notify_env(t);
    let steam = t.s("home/.var/app/com.valvesoftware.Steam/.local/share/Steam");
    let lib = t.s("games");
    t.write(
        "home/.var/app/com.valvesoftware.Steam/.local/share/Steam/steamapps/libraryfolders.vdf",
        &format!("\"libraryfolders\"\n{{\n\t\"0\"\n\t{{\n\t\t\"path\"\t\t\"{steam}\"\n\t}}\n\t\"1\"\n\t{{\n\t\t\"path\"\t\t\"{lib}\"\n\t}}\n}}\n"),
    );
    t.write("games/steamapps/appmanifest_1620730.acf", "\"AppState\"\n{\n\t\"appid\"\t\t\"1620730\"\n\t\"name\"\t\t\"Hell Is Us\"\n}\n");
    t.write("proc/4242/environ", "SteamAppId=1620730\0STEAM_COMPAT_DATA_PATH=/x\0");
    t.write("proc/4242/cmdline", "Z:\\games\\HellIsUs\\HellIsUs-Win64-Shipping.exe\0");
    t.write("proc/5151/environ", "WINEPREFIX=/home/x/prefix\0");
    t.write("proc/5151/cmdline", "/home/x/Faugus/freelode/Freelode.exe\0-dx12\0");
    let p = t.s("proc");
    t.set("PULSAR_PROC", &p);
}

const FREELODE_13: &str = "NVRM: Xid (PCI:0000:02:00): 13, pid=5151, name=freelode, Graphics Exception: channel 0x00000037, Class 0000ce97, Offset 00000000, Data 00000000";

fn watch(t: &T) -> R {
    t.run(&["doctor", "gpu-faults", "--watch"])
}

#[test]
fn gpu_faults_a_game_s_xid_is_one_notification_naming_the_game_and_what_to_try() {
    let mut t = T::new();
    gpu_watch_env(&mut t);
    klog(&t, &[HIU_13, HIU_13_DETAIL, HIU_13_DETAIL, HIU_43]);
    let r = watch(&t);
    assert_eq!((r.status, r.out.as_str()), (0, ""), "{}", r.all());
    // the kernel log, followed from now
    assert_eq!(t.read("journal.args"), "-k -f -n 0 -o cat --no-pager\n");
    // one fault, not one per line: the detail lines and the Xid 43 are the same one
    let calls = run_calls(&t);
    assert_eq!(calls.len(), 1, "{calls:?}");
    let me = self_real();
    let want = strings(&[
        "--user",
        "--collect",
        "--quiet",
        "--unit=pulsar-gpu-fault-4242",
        "--",
        "sh",
        "-c",
        GPU_SCRIPT,
        "sh",
        // no agent installed: no Ask button; Ignore by the game's name
        "",
        "Hell Is Us hit a GPU fault",
        "Xid 13: a fault in graphics work. If a game keeps faulting, disable DLSS in its settings if available. If its launch options set DXVK_CONFIG, that replaces Pulsar's dxvk.enableDescriptorHeap = False, so add that setting to yours. Details: pulsar doctor gpu-faults",
        "Hell Is Us hit an NVIDIA GPU fault (Xid 13, a fault in graphics work); pulsar doctor gpu-faults lists this boot's. Explain what this Xid means, search for reports of it with Hell Is Us and this driver, and tell me what to try.",
        &me,
        "Hell Is Us",
    ]);
    assert_eq!(calls[0], want);
    // remembered for doctor, each fault: this boot, the pid, the Xid, the name
    assert_eq!(t.read("state/gpu-faults"), "boot-a\t4242\t13\tHell Is Us\nboot-a\t4242\t43\tHell Is Us\n");
}

#[test]
fn gpu_faults_a_wine_game_is_named_by_its_exe_a_gone_process_by_its_thread_neither_twice() {
    let mut t = T::new();
    gpu_watch_env(&mut t);
    klog(&t, &[FREELODE_13, GONE_32]);
    let r = watch(&t);
    assert_eq!(r.status, 0, "{}", r.all());
    let log = t.read("run.log");
    assert!(log.contains("Freelode hit a GPU fault"), "{log}");
    assert!(log.contains("StateOfDecay2-W hit a GPU fault"), "{log}");
    // the gone one can't be told from a desktop program: no game advice
    assert_eq!(count(&log, "disable DLSS"), 1, "{log}");
    assert!(log.lines().find(|l| l.contains("Freelode hit")).unwrap().contains("disable DLSS"));
    // nor, for the Xid the advice is for, a program that is no game
    klog(&t, &["NVRM: Xid (PCI:0000:02:00): 13, pid=8888, name=gnome-shell, Graphics Exception: x"]);
    watch(&t);
    let call = run_calls(&t).into_iter().find(|c| c[10] == "gnome-shell hit a GPU fault").expect("gnome-shell's");
    assert_eq!(call[11], "Xid 13: a fault in graphics work. Details: pulsar doctor gpu-faults");
    // Freelode again, as a new process (relaunched): not news this boot
    fs::create_dir_all(t.p("proc/5152")).unwrap();
    fs::copy(t.p("proc/5151/environ"), t.p("proc/5152/environ")).unwrap();
    fs::copy(t.p("proc/5151/cmdline"), t.p("proc/5152/cmdline")).unwrap();
    t.write("klog", "");
    t.write("run.log", "");
    klog(&t, &[&FREELODE_13.replace("pid=5151", "pid=5152")]);
    watch(&t);
    assert_eq!(t.read("run.log"), "");
    // after a reboot it is
    t.write("boot_id", "boot-b\n");
    watch(&t);
    assert!(t.read("run.log").contains("Freelode hit a GPU fault"));
}

#[test]
fn gpu_faults_an_xid_45_alone_is_not_news_the_gpu_itself_is_with_no_ignore() {
    let mut t = T::new();
    gpu_watch_env(&mut t);
    klog(&t, &["NVRM: Xid (PCI:0000:02:00): 45, pid=4242, name=GameThread, Ch 00000028"]);
    watch(&t);
    assert_eq!(t.read("run.log"), "");
    klog(&t, &["NVRM: Xid (PCI:0000:02:00): 79, GPU has fallen off the bus."]);
    watch(&t);
    let calls = run_calls(&t);
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert!(calls[0][3].starts_with("--unit=pulsar-gpu-fault-xid79-"), "{}", calls[0][3]);
    assert_eq!(calls[0][10], "The NVIDIA GPU stopped answering the system");
    assert_eq!(calls[0][11], "Xid 79. If apps stop drawing, save what you can and restart. Details: pulsar doctor gpu-faults");
    assert_eq!(
        calls[0][12],
        "The NVIDIA driver logged Xid 79 (The NVIDIA GPU stopped answering the system). Explain what it means on this machine and whether it points to the driver, the GPU or its power, and what I should do."
    );
    // nothing to ignore it by: the last argument is empty
    assert_eq!(calls[0][14], "");
    assert!(t.read("state/gpu-faults").contains("boot-a\t-\t79\tthe GPU\n"), "{}", t.read("state/gpu-faults"));
}

#[test]
fn gpu_faults_an_ignored_game_is_not_announced_with_an_agent_there_is_an_ask_button() {
    let mut t = T::new();
    gpu_watch_env(&mut t);
    t.write("crash-ignore", "Hell Is Us\n");
    fake_agent(&t, "claude");
    klog(&t, &[HIU_13, FREELODE_13]);
    watch(&t);
    let log = t.read("run.log");
    assert!(!log.contains("Hell Is Us hit"), "{log}");
    let calls = run_calls(&t);
    assert_eq!(calls.len(), 1, "{calls:?}");
    assert_eq!(calls[0][9], "Ask Claude Code");
    assert_eq!(calls[0][10], "Freelode hit a GPU fault");
    assert!(calls[0][12].contains("search for reports of it with Freelode"));
    // the ignored one is still remembered for doctor
    assert!(t.read("state/gpu-faults").contains("\t4242\t13\tHell Is Us\n"));
}

#[test]
fn gpu_faults_a_fault_the_driver_tied_to_no_program_is_announced_once_naming_none() {
    let mut t = T::new();
    gpu_watch_env(&mut t);
    klog(&t, &[UNKNOWN_31, UNKNOWN_31]);
    let r = watch(&t);
    assert_eq!(r.status, 0, "{}", r.all());
    let calls = run_calls(&t);
    assert_eq!(calls.len(), 1, "{calls:?}");
    let run_id = calls[0][3].strip_prefix("--unit=pulsar-gpu-fault-xid31-").expect("the Xid and this run");
    assert!(run_id.parse::<u32>().is_ok(), "{}", calls[0][3]);
    assert_eq!(calls[0][10], "A program hit a GPU fault");
    assert_eq!(
        calls[0][11],
        "Xid 31: a GPU memory access outside the program's own memory. The NVIDIA driver did not log which program. Details: pulsar doctor gpu-faults"
    );
    assert!(!t.read("run.log").contains("<unknown>"));
    assert_eq!(calls[0][14], "");
    assert_eq!(t.read("state/gpu-faults"), "boot-a\t?\t31\t\nboot-a\t?\t31\t\n");
}

#[test]
fn gpu_faults_the_gpu_itself_falling_off_the_bus_is_announced_even_with_no_program_named() {
    let mut t = T::new();
    gpu_watch_env(&mut t);
    klog(&t, &["NVRM: Xid (PCI:0000:02:00): 79, pid='<unknown>', name=<unknown>, GPU has fallen off the bus."]);
    watch(&t);
    assert_eq!(count(&t.read("run.log"), "--user"), 1);
    assert!(t.read("run.log").contains(
        "The NVIDIA GPU stopped answering the system Xid 79. If apps stop drawing, save what you can and restart. Details: pulsar doctor gpu-faults"
    ));
}

/// A systemd-run that runs the notification's script here, and a
/// notify-send that clicks "Ignore this" whenever it is offered.
fn click_ignore_env(t: &T) {
    t.stub(
        "systemd-run",
        "#!/bin/sh\necho \"$*\" >> \"$RUN_LOG\"\nwhile [ $# -gt 0 ] && [ \"$1\" != -- ]; do shift; done\nshift\n\"$@\"\n",
    );
    t.stub(
        "notify-send",
        "#!/bin/sh\necho \"$*\" >> \"$NOTIFY_LOG\"\ncase \"$*\" in *--action=ignore=*) echo ignore ;; esac\n",
    );
}

#[test]
fn gpu_faults_ignore_is_offered_only_when_there_is_a_program_to_ignore_agent_or_not() {
    let mut t = T::new();
    gpu_watch_env(&mut t);
    click_ignore_env(&t);
    fake_agent(&t, "claude");
    // the GPU itself, and a program the driver did not name: Ask, no Ignore
    klog(&t, &["NVRM: Xid (PCI:0000:02:00): 79, GPU has fallen off the bus.", UNKNOWN_31]);
    let r = watch(&t);
    assert_eq!(r.status, 0, "{}", r.all());
    let n = t.read("notify.log");
    assert_eq!(count(&n, "--action=ask="), 2, "{n}");
    assert_eq!(count(&n, "--action=ignore="), 0, "{n}");
    assert!(!t.p("crash-ignore").exists());
    // without an agent, the same faults get a plain notification
    fs::remove_file(t.p("stub/claude")).unwrap();
    t.write("klog", "");
    t.write("notify.log", "");
    t.write("boot_id", "boot-b\n");
    klog(&t, &["NVRM: Xid (PCI:0000:02:00): 79, GPU has fallen off the bus.", UNKNOWN_31]);
    watch(&t);
    let n = t.read("notify.log");
    assert_eq!(n.lines().filter(|l| l.contains("GPU fault") || l.contains("NVIDIA GPU")).count(), 2, "{n}");
    assert_eq!(count(&n, "--action="), 0, "{n}");
    // a named game does get it, and the click ignores it by name
    fake_agent(&t, "claude");
    klog(&t, &[HIU_13]);
    watch(&t);
    let n = t.read("notify.log");
    assert!(n.lines().find(|l| l.contains("Hell Is Us hit")).unwrap().contains("--action=ignore=Ignore this"), "{n}");
    assert_eq!(t.read("crash-ignore"), "Hell Is Us\n");
}

#[test]
fn regression_gpu_faults_a_game_s_later_xid_after_it_quit_is_not_a_second_notification() {
    let mut t = T::new();
    gpu_watch_env(&mut t);
    klog(&t, &[HIU_13]);
    watch(&t);
    assert!(t.read("run.log").contains("Hell Is Us hit a GPU fault"));
    // the game has gone; its pid's next Xid can only be named "GameThread"
    fs::remove_dir_all(t.p("proc/4242")).unwrap();
    t.write("klog", "");
    t.write("run.log", "");
    klog(&t, &[HIU_43]);
    let r = watch(&t);
    assert_eq!(r.status, 0, "{}", r.all());
    assert_eq!(t.read("run.log"), "");
}

#[test]
fn gpu_faults_an_xid_154_back_to_no_recovery_action_is_not_news_one_asking_for_a_reset_is_announced() {
    let mut t = T::new();
    gpu_watch_env(&mut t);
    klog(&t, &[NONE_154]);
    let r = watch(&t);
    assert_eq!(r.status, 0, "{}", r.all());
    assert_eq!(t.read("run.log"), "");
    klog(&t, &[RESET_154]);
    watch(&t);
    assert!(t.read("run.log").contains("The NVIDIA driver says the GPU needs recovery Xid 154."));
}

#[test]
fn doctor_gpu_faults_lists_this_boot_s_faults_by_the_names_the_watcher_wrote() {
    let mut t = T::new();
    gpu_watch_env(&mut t);
    klog(&t, &[HIU_13, HIU_13_DETAIL, HIU_43, GONE_32]);
    watch(&t);
    let r = t.run(&["doctor", "gpu-faults"]);
    assert!(
        r.out.starts_with("warn  gpu-faults     2 GPU fault(s) this boot: Hell Is Us (Xid 13), StateOfDecay2-W (Xid 32)\n"),
        "{}",
        r.out
    );
    // the same game twice is counted, once
    klog(&t, &[&HIU_13.replace("pid=4242", "pid=4243")]);
    let r = t.run(&["doctor", "gpu-faults"]);
    assert!(
        r.out.starts_with(
            "warn  gpu-faults     3 GPU fault(s) this boot: Hell Is Us (Xid 13), StateOfDecay2-W (Xid 32), GameThread (Xid 13)\n"
        ),
        "{}",
        r.out
    );
}

#[test]
fn gpu_faults_a_name_keeps_no_slash_and_with_none_the_game_flag_stands_in() {
    // "Ignore this" stores the name as a pattern, where a / means a path
    let mut t = T::new();
    gpu_watch_env(&mut t);
    t.write("games/steamapps/appmanifest_1620730.acf", "\"AppState\"\n{\n\t\"name\"\t\t\"Hell/Is Us\"\n}\n");
    klog(&t, &[HIU_13]);
    watch(&t);
    assert_eq!(run_calls(&t)[0][10], "Hell-Is Us hit a GPU fault");
    // the driver logged no name and none is found: the name and the flag
    // travel as one tab-separated line, where an empty column is no
    // column, so the flag (0) is read as the name
    t.write("boot_id", "boot-b\n");
    t.write("run.args", "");
    klog(&t, &["NVRM: Xid (PCI:0000:02:00): 13, pid=7777, name=, Graphics Exception: x"]);
    watch(&t);
    assert_eq!(run_calls(&t).last().unwrap()[10], "0 hit a GPU fault");
}

#[test]
fn gpu_faults_off_the_nvidia_image_or_without_the_driver_the_watcher_reads_nothing() {
    let mut t = T::new();
    gpu_watch_env(&mut t);
    klog(&t, &[HIU_13]);
    t.write("modules", "");
    let r = watch(&t);
    assert_eq!((r.status, r.out.as_str()), (0, ""));
    assert_eq!(t.read("journal.args"), "");
    t.write("modules", "nvidia 1 0 - Live 0x0\n");
    t.variant("vanilla");
    watch(&t);
    assert_eq!(t.read("journal.args"), "");
    assert_eq!(t.read("run.log"), "");
}

#[test]
fn gpu_faults_an_ignore_list_that_is_a_folder_ends_the_watcher_with_one_line() {
    let mut t = T::new();
    gpu_watch_env(&mut t);
    fs::create_dir_all(t.p("crash-ignore")).unwrap();
    klog(&t, &[HIU_13, FREELODE_13]);
    let r = watch(&t);
    assert_eq!(
        (r.status, r.err.as_str()),
        (1, format!("pulsar: {}: Is a directory (os error 21)\n", t.s("crash-ignore")).as_str())
    );
    assert_eq!(t.read("run.log"), "");
}
