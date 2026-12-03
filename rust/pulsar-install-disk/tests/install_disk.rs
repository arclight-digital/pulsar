//! pulsar-install-disk run against a stand-in systemd-repart and lsblk: the
//! bats cases in tests/install-disk.bats and the disk-tool cases
//! tests/installer-backend.bats had while the program was Python, with what repart answers taken from real
//! dry runs (tests/fixtures/*.json) and what the original printed for them
//! frozen beside them (*.out, help.txt). The bats file drives the real
//! systemd-repart on disk images; these check what this program decides and
//! writes around it: the definitions each repart run is given (a snapshot,
//! since the scratch folder is gone when the run ends), the commands, their
//! order and environment, the exit codes and every message.
//!
//! The stand-ins are sh scripts. Each run's PATH is the stand-in folder and
//! a folder of links to cat, stat and sleep, nothing else: a case without a
//! stand-in finds no command at all. Every run gets RLIMIT_CORE 0, its own
//! TMPDIR, which must be empty when it ends, and the layouts in
//! tests/fixtures/repart (a copy of system_files/usr/share/pulsar/installer/
//! repart, which the bats file uses directly).

use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_pulsar-install-disk");

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
}

fn read_fixture(name: &str) -> String {
    std::fs::read_to_string(fixture(name)).unwrap()
}

/// A tool's path on the PATH the tests were started with.
fn tool(name: &str) -> PathBuf {
    std::env::var_os("PATH")
        .and_then(|p| std::env::split_paths(&p).map(|d| d.join(name)).find(|f| f.is_file()))
        .unwrap_or_else(|| panic!("{name} is not on PATH"))
}

/// repart: logs its argv and environment and a snapshot of the definitions
/// folder; answers SURVEY_* for a run on the empty survey folder, PLAN_*
/// for another dry run, REAL_* for the write (_FILE: what it prints, _RC:
/// its exit, _ERR: a line on stderr first, _HANG: ignore Ctrl-C and sleep,
/// _TRAP: wait, and on Ctrl-C log "late write" 0.1 s later and exit, with
/// _CLOSE: its stdout closed first).
const REPART: &str = r#"#!/bin/sh
printf 'repart' >> "$LOG"; for a; do printf ' %s' "$a" >> "$LOG"; done; printf '\n' >> "$LOG"
printf 'env %s %s\n' "${SYSTEMD_REPART_MKFS_OPTIONS_BTRFS-unset}" "${LC_CTYPE-unset}" >> "$LOG"
d=; dry=
for a; do case $a in --definitions=*) d=${a#--definitions=};; --dry-run=*) dry=${a#--dry-run=};; esac; done
for f in "$d"/*; do [ -e "$f" ] || continue; printf '== %s %s\n' "${f##*/}" "$(stat -c %a "$f")" >> "$LOG"; cat "$f" >> "$LOG"; done
case "$d" in */survey) w=SURVEY;; *) if [ "$dry" = yes ]; then w=PLAN; else w=REAL; fi;; esac
eval "out=\${${w}_FILE-}; rc=\${${w}_RC-0}; err=\${${w}_ERR-}; hang=\${${w}_HANG-}; trp=\${${w}_TRAP-}; cls=\${${w}_CLOSE-}"
[ -n "$err" ] && printf '%s\n' "$err" >&2
if [ -n "$hang" ]; then trap '' INT; echo "$w waiting" >> "$LOG"; sleep 30; fi
if [ -n "$trp" ]; then
  [ -n "$cls" ] && exec >&-
  trap 'sleep 0.1; echo "$w late write" >> "$LOG"; exit 0' INT
  echo "$w waiting" >> "$LOG"
  sleep 5 </dev/null >/dev/null 2>&1 & wait
fi
[ -n "$out" ] && cat "$out"
exit "$rc"
"#;

/// lsblk: logs its argv; the Nth call prints $LSBLK_DIR/N (and N.err on
/// stderr, and exits with N.rc).
const LSBLK: &str = r#"#!/bin/sh
n=$(cat "$LSBLK_DIR/n" 2>/dev/null || echo 0); n=$((n+1)); echo $n > "$LSBLK_DIR/n"
printf 'lsblk' >> "$LOG"; for a; do printf ' %s' "$a" >> "$LOG"; done; printf '\n' >> "$LOG"
[ -f "$LSBLK_DIR/$n.err" ] && cat "$LSBLK_DIR/$n.err" >&2
[ -f "$LSBLK_DIR/$n" ] && cat "$LSBLK_DIR/$n"
exit "$(cat "$LSBLK_DIR/$n.rc" 2>/dev/null || echo 0)"
"#;

struct T {
    dir: PathBuf,
    env: Vec<(String, String)>,
}

impl T {
    fn new(name: &str) -> T {
        let dir = std::env::temp_dir().join(format!("pulsar-install-disk-tests.{}.{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for d in ["stub", "tools", "tmp", "lsblk", "layouts"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        for (name, body) in [("systemd-repart", REPART), ("lsblk", LSBLK)] {
            let p = dir.join("stub").join(name);
            std::fs::write(&p, body).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        // links: nothing else of the system's is on the PATH
        for t in ["cat", "stat", "sleep"] {
            std::os::unix::fs::symlink(tool(t), dir.join("tools").join(t)).unwrap();
        }
        for mode in ["erase", "alongside"] {
            let to = dir.join("layouts").join(mode);
            std::fs::create_dir_all(&to).unwrap();
            for f in ["10-esp.conf", "20-boot.conf", "30-root.conf"] {
                std::fs::copy(fixture(&format!("repart/{mode}/{f}")), to.join(f)).unwrap();
            }
        }
        std::fs::write(dir.join("log"), "").unwrap();
        T { dir, env: Vec::new() }
    }

    fn p(&self, rel: &str) -> PathBuf {
        self.dir.join(rel)
    }

    fn set(&mut self, k: &str, v: &str) -> &mut T {
        self.env.push((k.into(), v.into()));
        self
    }

    /// repart prints this fixture (or text) for SURVEY, PLAN or REAL.
    fn answer(&mut self, which: &str, json: &str) -> &mut T {
        let path = if json.ends_with(".json") {
            fixture(json)
        } else {
            let p = self.p(&format!("{which}.json"));
            std::fs::write(&p, json).unwrap();
            p
        };
        self.set(&format!("{which}_FILE"), path.to_str().unwrap())
    }

    /// The Nth lsblk call reports this size and serial.
    fn lsblk(&mut self, n: usize, size: &str, serial: &str) -> &mut T {
        std::fs::write(self.p(&format!("lsblk/{n}")), format!(r#"{{"blockdevices": [{{"size": {size}, "serial": {serial}}}]}}"#)).unwrap();
        self
    }

    fn cmd(&self, args: &[&str]) -> Command {
        let mut c = Command::new(BIN);
        c.args(args)
            .env_clear()
            .env("PATH", format!("{}:{}", self.p("stub").display(), self.p("tools").display()))
            .env("TMPDIR", self.p("tmp"))
            .env("LOG", self.p("log"))
            .env("LSBLK_DIR", self.p("lsblk"))
            .env("PULSAR_INSTALLER_LAYOUTS", self.p("layouts"))
            .stdin(Stdio::null());
        for (k, v) in &self.env {
            c.env(k, v);
        }
        unsafe {
            c.pre_exec(|| {
                let zero = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
                libc::setrlimit(libc::RLIMIT_CORE, &zero);
                Ok(())
            });
        }
        c
    }

    /// Run it: exit code, stdout, stderr. Whatever the outcome, the scratch
    /// folder is gone.
    fn run(&self, args: &[&str]) -> (i32, String, String) {
        let out: Output = self.cmd(args).output().unwrap();
        let left: Vec<_> = std::fs::read_dir(self.p("tmp")).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert!(left.is_empty(), "left in TMPDIR: {left:?}");
        (
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    /// The stand-ins' log, with the scratch folder's random name and this
    /// test's folder made constant.
    fn log(&self) -> String {
        self.scrub(&std::fs::read_to_string(self.p("log")).unwrap())
    }

    /// This test's folder as T, the scratch folder's random name as X.
    fn scrub(&self, text: &str) -> String {
        let text = text.replace(&self.dir.display().to_string(), "T");
        let mut out = String::new();
        let mut rest = text.as_str();
        while let Some(i) = rest.find("/pulsar-layouts-") {
            out.push_str(&rest[..i]);
            out.push_str("/pulsar-layouts-X");
            rest = &rest[i + "/pulsar-layouts-".len() + 8..];
        }
        out.push_str(rest);
        out
    }

    /// Just the commands run, in order.
    fn commands(&self) -> Vec<String> {
        self.log().lines().filter(|l| l.starts_with("repart ") || l.starts_with("lsblk ")).map(String::from).collect()
    }
}

impl Drop for T {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

const REPART_ARGS: &str = "--json=short --no-pager --seed=random";
const ID: [&str; 4] = ["--expect-size", "1000204886016", "--expect-serial", "S6B0NX0R123456A"];

fn layout(mode: &str, file: &str) -> String {
    read_fixture(&format!("repart/{mode}/{file}"))
}

#[test]
fn erase_plans_with_the_shipped_layout_and_prints_the_plan_as_the_original_did() {
    let mut t = T::new("erase-plan");
    t.answer("PLAN", "erase-plan.json");
    let (code, out, err) = t.run(&["plan", "--mode", "erase", "/dev/x"]);
    assert_eq!((code, err.as_str()), (0, ""));
    assert_eq!(out, read_fixture("erase-plan.out"));
    let snapshot: String = ["10-esp.conf", "20-boot.conf", "30-root.conf"]
        .iter()
        .map(|f| format!("== {f} 644\n{}", layout("erase", f)))
        .collect();
    // PEP 538: started without a locale, LC_CTYPE=C.UTF-8 for the commands
    assert_eq!(
        t.log(),
        format!(
            "repart --definitions=T/layouts/erase --empty=force --dry-run=yes {REPART_ARGS} /dev/x\nenv --nodiscard C.UTF-8\n{snapshot}"
        )
    );
}

#[test]
fn erase_refuses_what_repart_refuses_with_its_first_line() {
    let mut t = T::new("erase-small");
    t.set("PLAN_RC", "1").set(
        "PLAN_ERR",
        "  Can't fit requested partitions into available free space (19.9G), refusing.\nAutomatically determined minimal disk image size as 34.5G, current block device/image size is 20G.",
    );
    let (code, out, err) = t.run(&["plan", "--mode", "erase", "/dev/x"]);
    assert_eq!((code, out.as_str()), (2, ""));
    assert_eq!(err, "pulsar-install-disk: refused: Can't fit requested partitions into available free space (19.9G), refusing.\n");
    // a repart that fails without a word: its status
    let mut t = T::new("erase-silent");
    t.set("PLAN_RC", "7");
    assert_eq!(t.run(&["plan", "--mode", "erase", "/dev/x"]).2, "pulsar-install-disk: refused: systemd-repart exited 7\n");
}

#[test]
fn alongside_windows_keeps_every_partition_and_holds_the_esp_at_its_size() {
    let mut t = T::new("along-win");
    t.answer("SURVEY", "win-survey.json").answer("PLAN", "win-plan.json");
    let (code, out, err) = t.run(&["plan", "--mode", "alongside", "/dev/x"]);
    assert_eq!((code, err.as_str()), (0, ""));
    assert_eq!(out, read_fixture("win-plan.out"));
    let log = t.log();
    assert_eq!(
        t.commands(),
        [
            format!("repart --definitions=T/tmp/pulsar-layouts-X/survey --empty=refuse --dry-run=yes {REPART_ARGS} /dev/x"),
            format!("repart --definitions=T/tmp/pulsar-layouts-X/held --empty=refuse --dry-run=yes {REPART_ARGS} /dev/x"),
        ]
    );
    // the survey folder is empty; the plan's is the shipped layout, its ESP
    // pinned at the size the disk's has, and no placeholder (Windows'
    // partitions aren't of a type Pulsar makes)
    let held = log.split_once("held --empty").unwrap().1;
    let esp = format!("{}SizeMinBytes=104857600\nSizeMaxBytes=104857600\n", layout("alongside", "10-esp.conf"));
    assert!(held.contains(&format!("== 10-esp.conf 644\n{esp}== 20-boot.conf 644\n")), "{held}");
    assert!(!log.contains("00-existing"), "{log}");
}

#[test]
fn another_linux_keeps_its_boot_and_root_through_placeholders() {
    let mut t = T::new("along-linux");
    t.answer("SURVEY", "linux-survey.json").answer("PLAN", "linux-plan.json");
    let (code, out, err) = t.run(&["plan", "--mode", "alongside", "/dev/x"]);
    assert_eq!((code, err.as_str()), (0, ""));
    assert_eq!(out, read_fixture("linux-plan.out"));
    let log = t.log();
    assert!(log.contains(
        "== 00-existing-root-x86-64-0.conf 644\n[Partition]\nType=root-x86-64\nSizeMinBytes=32212254720\nSizeMaxBytes=32212254720\nWeight=0\n\
         == 00-existing-xbootldr-0.conf 644\n[Partition]\nType=xbootldr\nSizeMinBytes=67108864\nSizeMaxBytes=67108864\nWeight=0\n\
         == 10-esp.conf 644\n"
    ), "{log}");
}

/// A survey with two roots out of partno order and the ESP; the plan
/// keeps them, or changes one of them.
fn held_case(name: &str, change: &str) -> (T, (i32, String, String)) {
    let mut t = T::new(name);
    let kept = |root_change: &str| {
        format!(
            r#"{{"type":"root-x86-64","label":"home","uuid":"b","partno":3,"offset":2147483648,"raw_size":8589934592,"activity":"unchanged"}},
               {{"type":"root-x86-64","label":"root","uuid":"a","partno":2,"offset":1073741824,"raw_size":314572800,"activity":"unchanged"{root_change}}},
               {{"type":"esp","label":"EFI","uuid":"e","partno":0,"offset":1048576,"raw_size":104857600,"activity":"unchanged"}}"#
        )
    };
    t.answer("SURVEY", &format!("[{}]", kept("")));
    t.answer(
        "PLAN",
        &format!(
            r#"[{}, {{"type":"xbootldr","activity":"create","label":"boot","uuid":"n1","offset":0,"raw_size":0}},
                {{"type":"root-x86-64","activity":"create","label":"pulsar","uuid":"n2","offset":0,"raw_size":0}}]"#,
            kept(change)
        ),
    );
    let r = t.run(&["plan", "--mode", "alongside", "/dev/x"]);
    (t, r)
}

#[test]
fn each_held_partition_is_pinned_at_its_size_and_a_plan_that_moves_or_grows_one_is_refused() {
    let (t, (code, _, err)) = held_case("held", "");
    assert_eq!((code, err.as_str()), (0, ""));
    let log = t.log();
    // numbered by partno within the type, whatever order the survey gave
    assert!(log.contains(
        "== 00-existing-root-x86-64-0.conf 644\n[Partition]\nType=root-x86-64\nSizeMinBytes=314572800\nSizeMaxBytes=314572800\nWeight=0\n\
         == 00-existing-root-x86-64-1.conf 644\n[Partition]\nType=root-x86-64\nSizeMinBytes=8589934592\nSizeMaxBytes=8589934592\nWeight=0\n"
    ), "{log}");
    assert!(log.contains("Weight=0\nSizeMinBytes=104857600\nSizeMaxBytes=104857600\n== 20-boot.conf"), "{log}");
    for (name, change, why) in [
        ("held-grown", r#","raw_size":315621376"#, "plan would move or resize partition root-x86-64 (root)"),
        ("held-moved", r#","offset":1073745920"#, "plan would move or resize partition root-x86-64 (root)"),
        ("held-resize", r#","activity":"resize""#, "plan would resize partition root-x86-64 (root)"),
    ] {
        let (_t, (code, out, err)) = held_case(name, change);
        assert_eq!((code, out.as_str()), (2, ""), "{name}");
        assert_eq!(err, format!("pulsar-install-disk: refused: {why}\n"), "{name}");
    }
}

#[test]
fn alongside_refusals_name_what_they_caught() {
    let esp = r#"{"type":"esp","label":"","uuid":"e","partno":0,"offset":1048576,"raw_size":104857600,"activity":"unchanged"}"#;
    let new = r#"{"type":"xbootldr","label":"boot","uuid":"n1","activity":"create","offset":0,"raw_size":0},{"type":"root-x86-64","label":"pulsar","uuid":"n2","activity":"create","offset":0,"raw_size":0}"#;
    let pulsar = r#"{"type":"root-x86-64","label":"pulsar","uuid":"r","partno":5,"offset":135275741184,"raw_size":34359738368,"activity":"unchanged"}"#;
    let data = r#"{"type":"basic","label":"D","uuid":"d","partno":1,"offset":209715200,"raw_size":32212254720,"activity":"unchanged"}"#;
    for (name, survey, plan, why) in [
        ("only-esp", format!("[{esp}]"), format!("[{esp},{new}]"), "nothing to install alongside: the disk has only an EFI system partition"),
        (
            "pulsar-there",
            format!("[{esp},{pulsar}]"),
            format!("[{esp},{pulsar},{new}]"),
            "Pulsar is already on this disk (a root partition named pulsar): erase the disk to install it again",
        ),
        (
            "no-esp",
            format!("[{data}]"),
            format!(r#"[{data},{{"type":"esp","label":"esp","uuid":"n0","activity":"create"}},{new}]"#),
            "plan would create ['esp', 'root-x86-64', 'xbootldr'], expected ['root-x86-64', 'xbootldr']",
        ),
        ("esp-lost", format!("[{esp},{data}]"), format!("[{data},{new}]"), "plan would move or resize partition esp ()"),
    ] {
        let mut t = T::new(name);
        t.answer("SURVEY", &survey).answer("PLAN", &plan);
        let (code, out, err) = t.run(&["plan", "--mode", "alongside", "/dev/x"]);
        assert_eq!((code, out.as_str()), (2, ""), "{name}");
        assert_eq!(err, format!("pulsar-install-disk: refused: {why}\n"), "{name}");
    }
    // a blank disk: repart's own refusal, from the survey
    let mut t = T::new("blank");
    t.set("SURVEY_RC", "1").set("SURVEY_ERR", "Failed to load partition table.");
    assert_eq!(t.run(&["plan", "--mode", "alongside", "/dev/x"]).2, "pulsar-install-disk: refused: Failed to load partition table.\n");
    assert_eq!(t.commands().len(), 1);
}

#[test]
fn a_partition_repart_cant_hold_at_its_size_is_refused() {
    let mut t = T::new("non4096");
    t.answer(
        "SURVEY",
        r#"[{"type":"esp","label":"EFI","uuid":"e","partno":0,"offset":1048576,"raw_size":104857600},
            {"type":"root-x86-64","label":"root","uuid":"r","partno":2,"offset":173015040,"raw_size":314573312}]"#,
    );
    let (code, _, err) = t.run(&["plan", "--mode", "alongside", "/dev/x"]);
    assert_eq!(code, 2);
    assert_eq!(
        err,
        "pulsar-install-disk: refused: partition root-x86-64 (root) is 314573312 bytes, not a multiple of 4096: \
         systemd-repart can't keep it at that size\n"
    );
    // the survey was the only repart run
    assert_eq!(t.commands().len(), 1);
}

#[test]
fn an_erase_plan_that_keeps_any_partition_is_refused_whatever_its_type() {
    let new = r#"{"type":"esp","activity":"create","label":"esp"},{"type":"xbootldr","activity":"create","label":"x"},{"type":"root-x86-64","activity":"create","label":"r"}"#;
    for (kept, why) in [
        (r#"{"type":"root-x86-64","activity":"unchanged","label":"root"}"#, "an erase plan kept partition root-x86-64 (root)"),
        (r#"{"type":"basic","activity":"unchanged","label":"Data"}"#, "an erase plan kept partition basic (Data)"),
        (r#"{"type":"basic","activity":"delete","label":"Data"}"#, "plan would delete partition basic (Data)"),
        (r#"{"type":"swap","activity":"create","label":"s"}"#, "plan would create ['esp', 'root-x86-64', 'swap', 'xbootldr'], expected ['esp', 'root-x86-64', 'xbootldr']"),
    ] {
        let mut t = T::new("erase-kept");
        t.answer("PLAN", &format!("[{new},{kept}]"));
        let (code, out, err) = t.run(&["apply", "--mode", "erase", "--no-encrypt", "/dev/x"]);
        assert_eq!((code, out.as_str()), (2, ""));
        assert_eq!(err, format!("pulsar-install-disk: refused: {why}\n"));
        // never written
        assert_eq!(t.commands().len(), 1, "{}", t.log());
    }
}

#[test]
fn apply_writes_what_it_planned_and_prints_the_writes_plan() {
    let mut t = T::new("apply");
    t.answer("SURVEY", "win-survey.json").answer("PLAN", "win-plan.json").answer("REAL", "erase-plan.json");
    t.set("REAL_ERR", "Encrypting future partition 6...");
    let (code, out, err) = t.run(&["apply", "--mode", "alongside", "--key-file", "/run/key", "/dev/x"]);
    assert_eq!(code, 0);
    // repart's own log reaches stderr as it works, and stdout is the plan
    // the write printed
    assert_eq!(err, "Encrypting future partition 6...\n");
    assert_eq!(out, read_fixture("erase-plan.out"));
    let held = "--definitions=T/tmp/pulsar-layouts-X/held --empty=refuse";
    assert_eq!(
        t.commands(),
        [
            format!("repart --definitions=T/tmp/pulsar-layouts-X/survey --empty=refuse --dry-run=yes {REPART_ARGS} /dev/x"),
            format!("repart {held} --dry-run=yes {REPART_ARGS} --key-file=/run/key /dev/x"),
            format!("repart {held} --dry-run=no {REPART_ARGS} --key-file=/run/key /dev/x"),
        ]
    );
    // the write is told not to TRIM the root twice
    assert_eq!(t.log().matches("env --nodiscard").count(), 3);
}

#[test]
fn apply_needs_key_file_or_no_encrypt_and_never_both() {
    let t = T::new("apply-needs");
    let (code, out, err) = t.run(&["apply", "--mode", "erase", "/dev/x"]);
    assert_eq!((code, out.as_str()), (2, ""));
    assert_eq!(err, read_fixture("apply-needs-key.txt"));
    // an empty --key-file is none
    assert_eq!(t.run(&["apply", "--mode", "erase", "--key-file", "", "/dev/x"]).2, err);
    for args in [
        ["apply", "--mode", "erase", "--key-file", "/k", "--no-encrypt", "/dev/x"],
        ["apply", "--mode", "erase", "--no-encrypt", "--key-file", "/k", "/dev/x"],
    ] {
        let (code, _, err) = t.run(&args);
        assert_eq!(code, 2);
        let last = err.lines().last().unwrap();
        assert!(last.contains("not allowed with argument"), "{err}");
        assert!(err.starts_with("usage: pulsar-install-disk [-h] --mode {alongside,erase}\n"), "{err}");
    }
    assert_eq!(t.commands().len(), 0);
}

#[test]
fn unencrypted_is_a_copy_without_the_encrypt_line_and_encrypted_is_the_shipped_layout() {
    for mode in ["erase", "alongside"] {
        let mut t = T::new(&format!("plain-{mode}"));
        t.set("PLAN_RC", "1").answer("SURVEY", "[]");
        let _ = t.run(&["plan", "--mode", mode, "--no-encrypt", "/dev/x"]);
        let log = t.log();
        let plan_run = log.lines().filter(|l| l.contains("--dry-run=yes")).last().unwrap().to_string();
        assert!(plan_run.starts_with(&format!("repart --definitions=T/tmp/pulsar-layouts-X/{mode} ")), "{plan_run}");
        let root = layout(mode, "30-root.conf").replace("Encrypt=key-file\n", "");
        let expected: String = [("10-esp.conf", layout(mode, "10-esp.conf")), ("20-boot.conf", layout(mode, "20-boot.conf")), ("30-root.conf", root)]
            .iter()
            .map(|(f, body)| format!("== {f} 644\n{body}"))
            .collect();
        assert!(log.ends_with(&expected), "{log}");
        let mut t = T::new(&format!("enc-{mode}"));
        t.set("PLAN_RC", "1").answer("SURVEY", "[]");
        let _ = t.run(&["plan", "--mode", mode, "/dev/x"]);
        let plan_run = t.log().lines().filter(|l| l.contains("--dry-run=yes")).last().unwrap().to_string();
        assert!(plan_run.starts_with(&format!("repart --definitions=T/layouts/{mode} ")), "{plan_run}");
    }
}

#[test]
fn a_shipped_root_that_does_not_encrypt_is_refused_either_way() {
    for extra in [&[][..], &["--no-encrypt"][..]] {
        let t = T::new("no-encrypt-line");
        let root = t.p("layouts/erase/30-root.conf");
        std::fs::write(&root, layout("erase", "30-root.conf").replace("Encrypt=key-file\n", "")).unwrap();
        let mut args = vec!["plan", "--mode", "erase"];
        args.extend_from_slice(extra);
        args.push("/dev/x");
        let (code, _, err) = t.run(&args);
        assert_eq!(code, 2);
        assert_eq!(err, "pulsar-install-disk: refused: erase/30-root.conf should have exactly one Encrypt=key-file line, has []\n");
        assert_eq!(t.commands().len(), 0);
    }
    let t = T::new("two-encrypt-lines");
    let root = t.p("layouts/erase/30-root.conf");
    std::fs::write(&root, format!("{} Encrypt=tpm2 \x0b\n", layout("erase", "30-root.conf"))).unwrap();
    assert_eq!(
        t.run(&["plan", "--mode", "erase", "/dev/x"]).2,
        "pulsar-install-disk: refused: erase/30-root.conf should have exactly one Encrypt=key-file line, \
         has ['Encrypt=key-file\\n', ' Encrypt=tpm2 \\x0b']\n"
    );
    // another file that still encrypts is refused for an unencrypted install
    let t = T::new("extra-encrypt");
    std::fs::write(t.p("layouts/erase/40-x.conf"), "[Partition]\n  Encrypt=key-file\n").unwrap();
    assert_eq!(
        t.run(&["plan", "--mode", "erase", "--no-encrypt", "/dev/x"]).2,
        "pulsar-install-disk: refused: the unencrypted layout still encrypts 40-x.conf\n"
    );
    // read as Python's text file reads it, 8 KiB at a time: the line that
    // encrypts is met before bad UTF-8 past the first 8 KiB, and bad UTF-8
    // with no such line first is the decoder's error, counted in its chunk
    let mut big = b"Encrypt=x\n".to_vec();
    big.extend(std::iter::repeat_n(b'#', 9000));
    big.extend(b"\n\xff");
    std::fs::write(t.p("layouts/erase/40-x.conf"), &big).unwrap();
    assert_eq!(
        t.run(&["plan", "--mode", "erase", "--no-encrypt", "/dev/x"]).2,
        "pulsar-install-disk: refused: the unencrypted layout still encrypts 40-x.conf\n"
    );
    big[..10].copy_from_slice(b"A=1\n######");
    std::fs::write(t.p("layouts/erase/40-x.conf"), &big).unwrap();
    assert_eq!(
        t.run(&["plan", "--mode", "erase", "--no-encrypt", "/dev/x"]),
        (1, String::new(), "UnicodeDecodeError: 'utf-8' codec can't decode byte 0xff in position 819: invalid start byte\n".into())
    );
}

#[test]
fn the_chosen_drive_is_checked_before_planning_and_again_just_before_writing() {
    let mut t = T::new("id-ok");
    t.lsblk(1, "1000204886016", r#""S6B0NX0R123456A""#).lsblk(2, "1000204886016", r#""S6B0NX0R123456A""#);
    t.answer("PLAN", "erase-plan.json").answer("REAL", "erase-plan.json");
    let mut args = vec!["apply", "--mode", "erase", "--key-file", "/k"];
    args.extend_from_slice(&ID);
    args.push("/dev/x");
    let (code, _, err) = t.run(&args);
    assert_eq!((code, err.as_str()), (0, ""));
    let seq: Vec<String> = t.commands().iter().map(|c| c.split(" --").next().unwrap().replace(" -J -b -d -o SIZE,SERIAL /dev/x", "")).collect();
    assert_eq!(seq, ["lsblk", "repart", "lsblk", "repart"]);
    assert_eq!(t.commands()[0], "lsblk -J -b -d -o SIZE,SERIAL /dev/x");
    assert!(t.commands()[3].contains("--dry-run=no"));
}

#[test]
fn a_different_drive_at_the_chosen_name_is_refused_and_never_written() {
    let mut args = vec!["apply", "--mode", "erase", "--key-file", "/k"];
    args.extend_from_slice(&ID);
    args.push("/dev/x");
    // swapped while the plan was made: the first look matched, the second didn't
    let mut t = T::new("id-swapped");
    t.lsblk(1, "1000204886016", r#""S6B0NX0R123456A""#).lsblk(2, "256060514304", r#""WD-WX12A3456789""#);
    t.answer("PLAN", "erase-plan.json").answer("REAL", "erase-plan.json");
    let (code, out, err) = t.run(&args);
    assert_eq!((code, out.as_str()), (2, ""));
    assert_eq!(
        err,
        "pulsar-install-disk: refused: /dev/x is no longer the disk you chose: it was 1000204886016 bytes, serial ending 456A, \
         and is now 256060514304 bytes, serial ending 6789. Was a disk unplugged or swapped?\n"
    );
    assert!(!t.log().contains("--dry-run=no"));
    // same size, another serial: refused before planning
    let mut t = T::new("id-serial");
    t.lsblk(1, "1000204886016", r#""S6B0NX0R999999Z""#);
    let mut plan = vec!["plan", "--mode", "erase"];
    plan.extend_from_slice(&ID);
    plan.push("/dev/x");
    assert_eq!(t.run(&plan).0, 2);
    assert_eq!(t.commands().len(), 1);
    // same serial, another size (a card reader's slot, a reformatted namespace)
    let mut t = T::new("id-size");
    t.lsblk(1, "500107862016", r#""  S6B0NX0R123456A ""#);
    assert_eq!(
        t.run(&plan).2,
        "pulsar-install-disk: refused: /dev/x is no longer the disk you chose: it was 1000204886016 bytes, serial ending 456A, \
         and is now 500107862016 bytes, serial ending 456A. Was a disk unplugged or swapped?\n"
    );
    // a drive with no serial must still have none
    let mut t = T::new("id-noserial");
    t.lsblk(1, "1000204886016", r#""S6B0NX0R123456A""#);
    let (code, _, err) = t.run(&["plan", "--mode", "erase", "--expect-size", "1000204886016", "--expect-serial", "", "/dev/x"]);
    assert_eq!(code, 2);
    assert!(err.contains("it was 1000204886016 bytes, no serial number, and is now"), "{err}");
}

#[test]
fn the_expected_size_is_an_int_as_python_reads_one() {
    let mut t = T::new("id-forms");
    t.lsblk(1, r#""12""#, "null").answer("PLAN", "erase-plan.json");
    assert_eq!(t.run(&["plan", "--mode", "erase", "--expect-size", " +0_12 ", "/dev/x"]).0, 0);
    let t = T::new("id-bad-int");
    let (code, _, err) = t.run(&["plan", "--mode", "erase", "--expect-size", "1e3", "/dev/x"]);
    assert_eq!(code, 2);
    assert!(err.ends_with("pulsar-install-disk: error: argument --expect-size: invalid int value: '1e3'\n"), "{err}");
}

#[test]
fn what_lsblk_says_that_cant_be_read_is_refused_in_pythons_words() {
    for (name, answer, why) in [
        ("lsblk-json", r#"{"blockdevices": [1,]}"#, "Illegal trailing comma before end of array: line 1 column 20 (char 19)"),
        ("lsblk-key", r#"{"x": 1}"#, "'blockdevices'"),
        ("lsblk-empty", r#"{"blockdevices": []}"#, "list index out of range"),
        ("lsblk-size", r#"{"blockdevices": [{"size": "1e3"}]}"#, "invalid literal for int() with base 10: '1e3'"),
        ("lsblk-nan", r#"{"blockdevices": [{"size": NaN}]}"#, "cannot convert float NaN to integer"),
    ] {
        let t = T::new(name);
        std::fs::write(t.p("lsblk/1"), answer).unwrap();
        let (code, _, err) = t.run(&["plan", "--mode", "erase", "--expect-serial", "S", "/dev/x"]);
        assert_eq!(code, 2, "{name}");
        assert_eq!(err, format!("pulsar-install-disk: refused: can't read /dev/x to check it is the disk you chose: {why}\n"), "{name}");
    }
    let t = T::new("lsblk-fails");
    std::fs::write(t.p("lsblk/1.rc"), "32").unwrap();
    std::fs::write(t.p("lsblk/1.err"), "lsblk: /dev/x: not a block device\n").unwrap();
    assert_eq!(
        t.run(&["plan", "--mode", "erase", "--expect-serial", "S", "/dev/x"]).2,
        "pulsar-install-disk: refused: can't read /dev/x to check it is the disk you chose: lsblk: /dev/x: not a block device\n"
    );
    // what the original didn't catch stops it, with its traceback's last line
    let t = T::new("lsblk-attr");
    std::fs::write(t.p("lsblk/1"), r#"{"blockdevices": [[1]]}"#).unwrap();
    assert_eq!(
        t.run(&["plan", "--mode", "erase", "--expect-serial", "S", "/dev/x"]),
        (1, String::new(), "AttributeError: 'list' object has no attribute 'get'\n".into())
    );
}

#[test]
fn refused_before_writing_exits_2_and_failed_while_writing_exits_3() {
    let mut t = T::new("write-fails");
    t.answer("PLAN", "erase-plan.json").set("REAL_RC", "1").set("REAL_ERR", "Device busy");
    let (code, out, err) = t.run(&["apply", "--mode", "erase", "--key-file", "/k", "/dev/x"]);
    assert_eq!((code, out.as_str()), (3, ""));
    assert_eq!(err, "Device busy\npulsar-install-disk: failed while writing the disk: systemd-repart exited 1\n");
    let mut t = T::new("write-unreadable");
    t.answer("PLAN", "erase-plan.json").answer("REAL", "");
    assert_eq!(
        t.run(&["apply", "--mode", "erase", "--key-file", "/k", "/dev/x"]),
        (
            3,
            String::new(),
            "pulsar-install-disk: failed while writing the disk: systemd-repart wrote the disk but its plan can't be read: \
             Expecting value: line 1 column 1 (char 0)\n"
                .into()
        )
    );
}

#[test]
fn a_plan_that_cant_be_read_stops_before_anything_is_written() {
    for (name, plan, line) in [
        ("plan-json", "[1\n 2]", "json.decoder.JSONDecodeError: Expecting ',' delimiter: line 2 column 2 (char 4)"),
        ("plan-key", r#"[{"type": "esp"}]"#, "KeyError: 'activity'"),
        ("plan-int", "5", "TypeError: 'int' object is not iterable"),
        ("plan-types", r#"[{"type":1,"activity":"create"},{"type":"esp","activity":"create"}]"#, "TypeError: '<' not supported between instances of 'str' and 'int'"),
    ] {
        let mut t = T::new(name);
        t.answer("PLAN", plan).answer("REAL", "erase-plan.json");
        assert_eq!(t.run(&["apply", "--mode", "erase", "--no-encrypt", "/dev/x"]), (1, String::new(), format!("{line}\n")), "{name}");
        assert!(!t.log().contains("--dry-run=no"), "{name}");
    }
}

#[test]
fn a_command_that_is_not_there_is_pythons_file_not_found() {
    let t = T::new("no-lsblk");
    std::fs::remove_file(t.p("stub/lsblk")).unwrap();
    assert_eq!(
        t.run(&["plan", "--mode", "erase", "--expect-serial", "S", "/dev/x"]),
        (1, String::new(), "FileNotFoundError: [Errno 2] No such file or directory: 'lsblk'\n".into())
    );
    let t = T::new("no-repart");
    std::fs::remove_file(t.p("stub/systemd-repart")).unwrap();
    assert_eq!(
        t.run(&["plan", "--mode", "erase", "/dev/x"]),
        (1, String::new(), "FileNotFoundError: [Errno 2] No such file or directory: 'systemd-repart'\n".into())
    );
}

#[test]
fn help_and_usage_errors_are_argparses() {
    let t = T::new("help");
    let (code, out, err) = t.run(&["-h"]);
    assert_eq!((code, out.as_str(), err.as_str()), (0, read_fixture("help.txt").as_str(), ""));
    let (code, out, err) = t.run(&["plan", "--mode", "eras", "/dev/x"]);
    assert_eq!((code, out.as_str()), (2, ""));
    assert!(err.ends_with(
        "pulsar-install-disk: error: argument --mode: invalid choice: 'eras', maybe you meant 'erase'? (choose from 'alongside', 'erase')\n"
    ), "{err}");
    let (_, _, err) = t.run(&["plan", "--mode", "erase", "--expect", "5", "/dev/x"]);
    assert!(err.ends_with("pulsar-install-disk: error: ambiguous option: --expect could match --expect-size, --expect-serial\n"), "{err}");
    let (_, _, err) = t.run(&[]);
    assert!(err.ends_with("pulsar-install-disk: error: the following arguments are required: action, --mode, disk\n"), "{err}");
    // abbreviations and --opt=value, as argparse takes them
    let mut t = T::new("abbrev");
    t.answer("PLAN", "erase-plan.json");
    assert_eq!(t.run(&["--mo=erase", "plan", "--key", "/k", "/dev/x"]).0, 0);
    assert!(t.log().contains("--key-file=/k /dev/x"));
    assert_eq!(t.commands().len(), 1);
}

#[test]
fn ctrl_c_while_repart_runs_ends_it_as_keyboardinterrupt_did() {
    let mut t = T::new("ctrl-c");
    t.set("PLAN_HANG", "1");
    let mut c = t.cmd(&["plan", "--mode", "erase", "/dev/x"]);
    c.process_group(0).stdout(Stdio::piped()).stderr(Stdio::piped());
    let child = c.spawn().unwrap();
    let pid = child.id() as i32;
    // repart started, and ignores Ctrl-C
    let start = std::time::Instant::now();
    while !t.log().contains("PLAN waiting") {
        assert!(start.elapsed().as_secs() < 20, "repart never started: {}", t.log());
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let sent = std::time::Instant::now();
    unsafe { libc::kill(-pid, libc::SIGINT) };
    let out = child.wait_with_output().unwrap();
    // 0.25 s for repart to end, then SIGKILL; then SIGINT ends it
    assert!(sent.elapsed().as_secs_f64() < 5.0, "took {:?}", sent.elapsed());
    assert_eq!(out.status.signal(), Some(libc::SIGINT));
    assert_eq!(String::from_utf8_lossy(&out.stderr), "KeyboardInterrupt\n");
    assert!(out.stdout.is_empty());
    let left: Vec<_> = std::fs::read_dir(t.p("tmp")).unwrap().collect();
    // the stand-in's sleep ignored Ctrl-C too, and outlived it: gone now
    unsafe { libc::kill(-pid, libc::SIGKILL) };
    assert!(left.is_empty(), "the scratch folder stayed");
}

/// Start it in its own process group, wait for the stand-in to log `mark`
/// (and `settle` more), then Ctrl-C: SIGINT to the group, as a terminal
/// sends it. Checks it ended as KeyboardInterrupt did.
fn ctrl_c_at(t: &T, args: &[&str], mark: &str, settle: std::time::Duration) {
    let mut c = t.cmd(args);
    c.process_group(0).stdout(Stdio::piped()).stderr(Stdio::piped());
    let child = c.spawn().unwrap();
    let pid = child.id() as i32;
    let start = std::time::Instant::now();
    while !t.log().contains(mark) {
        assert!(start.elapsed().as_secs() < 20, "repart never got there: {}", t.log());
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    std::thread::sleep(settle);
    unsafe { libc::kill(-pid, libc::SIGINT) };
    let out = child.wait_with_output().unwrap();
    // long enough for a stand-in that outlived it to log what it would
    std::thread::sleep(std::time::Duration::from_millis(300));
    // the stand-in's background sleep ignores Ctrl-C (an async command's
    // SIGINT is ignored): gone now
    unsafe { libc::kill(-pid, libc::SIGKILL) };
    assert_eq!(out.status.signal(), Some(libc::SIGINT), "{out:?}");
    assert_eq!(String::from_utf8_lossy(&out.stderr), "KeyboardInterrupt\n");
    assert!(out.stdout.is_empty());
    let left: Vec<_> = std::fs::read_dir(t.p("tmp")).unwrap().collect();
    assert!(left.is_empty(), "the scratch folder stayed");
}

#[test]
fn ctrl_c_while_the_writes_output_is_read_kills_repart_at_once() {
    // stdout=PIPE with stderr shared: communicate()'s one-pipe read has no
    // KeyboardInterrupt handler, and run() kills repart at once, with no
    // 0.25 s in which to go on writing
    let mut t = T::new("ctrl-c-write");
    t.answer("PLAN", "erase-plan.json").set("REAL_TRAP", "1");
    ctrl_c_at(&t, &["apply", "--mode", "erase", "--key-file", "/k", "/dev/x"], "REAL waiting", Default::default());
    assert!(!t.log().contains("REAL late write"), "{}", t.log());
}

#[test]
fn ctrl_c_once_the_writes_output_has_ended_gives_repart_its_quarter_second() {
    // the pipe at its end, communicate() is in wait(), which gives 0.25 s
    let mut t = T::new("ctrl-c-write-ended");
    t.answer("PLAN", "erase-plan.json").set("REAL_TRAP", "1").set("REAL_CLOSE", "1");
    ctrl_c_at(&t, &["apply", "--mode", "erase", "--key-file", "/k", "/dev/x"], "REAL waiting", std::time::Duration::from_millis(100));
    assert!(t.log().contains("REAL late write"), "{}", t.log());
}

#[test]
fn ctrl_c_while_a_dry_run_is_read_gives_repart_its_quarter_second() {
    // both outputs captured: _communicate()'s KeyboardInterrupt handler waits
    let mut t = T::new("ctrl-c-plan");
    t.set("PLAN_TRAP", "1");
    ctrl_c_at(&t, &["plan", "--mode", "erase", "/dev/x"], "PLAN waiting", Default::default());
    assert!(t.log().contains("PLAN late write"), "{}", t.log());
}

/// Run it, killed (and the test failed) if it takes more than 20 s.
fn run_within(t: &T, args: &[&str]) -> (i32, String, String) {
    let mut c = t.cmd(args);
    c.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = c.spawn().unwrap();
    let start = std::time::Instant::now();
    while child.try_wait().unwrap().is_none() {
        if start.elapsed().as_secs() >= 20 {
            let _ = child.kill();
            let _ = child.wait();
            panic!("still running after 20 s: {}", t.log());
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let out = child.wait_with_output().unwrap();
    let left: Vec<_> = std::fs::read_dir(t.p("tmp")).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert!(left.is_empty(), "left in TMPDIR: {left:?}");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        t.scrub(&String::from_utf8_lossy(&out.stderr)),
    )
}

fn mkfifo(p: &Path) {
    let c = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o644) }, 0, "mkfifo {}", p.display());
}

#[test]
fn a_named_pipe_in_a_layout_is_shutils_special_file_error_never_opened() {
    // the unencrypted copy: refused as copyfile refused it, exit 1, nothing run
    let t = T::new("fifo-plain");
    mkfifo(&t.p("layouts/erase/15-fifo.conf"));
    assert_eq!(
        run_within(&t, &["plan", "--mode", "erase", "--no-encrypt", "/dev/x"]),
        (
            1,
            String::new(),
            "shutil.Error: [('T/layouts/erase/15-fifo.conf', 'T/tmp/pulsar-layouts-X/erase/15-fifo.conf', \
             '`T/layouts/erase/15-fifo.conf` is a named pipe')]\n"
                .into()
        )
    );
    assert!(t.commands().is_empty(), "{:?}", t.commands());
    // a link to one is followed, and named by the link
    let t = T::new("fifo-link");
    mkfifo(&t.p("fifo"));
    std::os::unix::fs::symlink(t.p("fifo"), t.p("layouts/erase/15-link.conf")).unwrap();
    assert_eq!(
        run_within(&t, &["plan", "--mode", "erase", "--no-encrypt", "/dev/x"]).2,
        "shutil.Error: [('T/layouts/erase/15-link.conf', 'T/tmp/pulsar-layouts-X/erase/15-link.conf', \
         '`T/layouts/erase/15-link.conf` is a named pipe')]\n"
    );
    // the copy that holds another Linux's partitions, after the survey
    let mut t = T::new("fifo-held");
    t.answer("SURVEY", "linux-survey.json");
    mkfifo(&t.p("layouts/alongside/15-fifo.conf"));
    assert_eq!(
        run_within(&t, &["plan", "--mode", "alongside", "/dev/x"]),
        (
            1,
            String::new(),
            "shutil.Error: [('T/layouts/alongside/15-fifo.conf', 'T/tmp/pulsar-layouts-X/held/15-fifo.conf', \
             '`T/layouts/alongside/15-fifo.conf` is a named pipe')]\n"
                .into()
        )
    );
    assert_eq!(t.commands().len(), 1);
    assert!(t.commands()[0].contains("/survey "), "{:?}", t.commands());
}
