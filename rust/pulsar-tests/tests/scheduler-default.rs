//! Pulsar's scheduler: the kernel's own (EEVDF) by default, scx.service opt-in.
//!
//! Decided 2026-11-03 on a 275HX (8 P + 16 E-cores): the shipped scx_bpfland
//! kept GNOME Shell on E-cores and animations jumped to their end; EEVDF kept it
//! on P-cores at the same package power. Turning the scheduler back on by
//! default is one `systemctl enable` line or one preset line, and nothing
//! would say so, so the default is pinned here.
//!
//! The checks that report on the scheduler have to agree with that default:
//! EEVDF is the healthy state, and only an opt-in that failed to attach may
//! warn. A boot check or doctor that warned on every default machine would
//! teach everyone to ignore both.
//!
//! The greenboot check is a Rust program (rust/pulsar-greenboot), installed
//! as /usr/lib/greenboot/check/wanted.d/20-scx-scheduler.
//! PULSAR_GREENBOOT_SCX names it (rust/target/release/greenboot-scx-scheduler
//! once built); without it the greenboot cases skip, as check's suite has no
//! build of it, and root-check runs them against the commit's userland. The
//! CLI is PULSAR_CLI, a build of rust/pulsar-cli: there is no other (its bash
//! went in 2026-12), so without one every case that runs it fails. Both run
//! with stand-ins for systemctl and journalctl and links to the harmless
//! tools they use; nothing else is on their PATH. (Port of
//! tests/scheduler-default.bats.)

#[path = "common/slice7.rs"]
mod slice7;
use slice7::*;

/// What the check and the CLI may run besides the stand-ins
const TOOLS: &[&str] = &[
    "bash", "sh", "cat", "sleep", "head", "realpath", "dirname", "basename", "jq", "sed", "awk", "grep", "tr", "cut",
    "date", "id", "uname", "mktemp", "rm", "mkdir", "env", "sort", "printf", "python3", "stat", "readlink", "wc",
];

struct Env {
    t: Tmp,
    path: String,
    pulsar: String,
    vars: Vec<(String, String)>,
}

fn setup() -> Env {
    let t = Tmp::new();
    let pulsar = std::env::var("PULSAR_CLI").unwrap_or_default();
    assert!(
        !pulsar.is_empty(),
        "scheduler-default.bats runs the CLI: PULSAR_CLI=<a build of rust/pulsar-cli> (scripts/release-programs builds one)"
    );
    let mut vars = Vec::new();
    // systemctl answers is-enabled from $SCX_ENABLED; journalctl says nothing
    stub(
        &t.join("stub"),
        "systemctl",
        "#!/bin/sh\ncase \"$1\" in\n    is-enabled) echo \"${SCX_ENABLED:-disabled}\"; [ \"${SCX_ENABLED:-disabled}\" = enabled ] ;;\n    is-active)  echo inactive; exit 3 ;;\n    *)          exit 0 ;;\nesac\n",
    );
    stub(&t.join("stub"), "journalctl", "#!/bin/sh\nexit 0\n");
    let available: Vec<&str> = TOOLS
        .iter()
        .copied()
        .filter(|x| ["/usr/bin", "/bin"].iter().any(|d| std::path::Path::new(d).join(x).exists()))
        .collect();
    tool_links(&t.join("tools"), &available);
    // a fake /sys/kernel/sched_ext and build marker
    vars.push(("PULSAR_SCHED_EXT".into(), t.s("sched_ext")));
    vars.push(("PULSAR_SCX_SUPPORTED".into(), t.s("scx-supported")));
    vars.push(("PULSAR_SCX_WAIT".into(), "2".into()));
    // doctor's manifest and disk checks need something to read
    std::fs::write(t.join("manifest.json"), "{\"image\":\"pulsar\",\"version\":\"1\",\"components\":{}}\n").expect("manifest");
    vars.push(("PULSAR_MANIFEST".into(), t.s("manifest.json")));
    let path = format!("{}:{}", t.s("stub"), t.s("tools"));
    Env { t, path, pulsar, vars }
}

impl Env {
    /// sched_ext <state> [ops]: what the kernel reports
    fn sched_ext(&self, state: &str, ops: Option<&str>) {
        std::fs::create_dir_all(self.t.join("sched_ext/root")).expect("sched_ext");
        std::fs::write(self.t.join("sched_ext/state"), format!("{state}\n")).expect("state");
        if let Some(o) = ops {
            std::fs::write(self.t.join("sched_ext/root/ops"), format!("{o}\n")).expect("ops");
        }
    }
    fn supported(&self) {
        std::fs::write(self.t.join("scx-supported"), "").expect("marker");
    }
    fn vars<'a>(&'a self, extra: &'a [(&'a str, &'a str)]) -> Vec<(&'a str, &'a str)> {
        let mut v: Vec<(&str, &str)> = self.vars.iter().map(|(k, x)| (k.as_str(), x.as_str())).collect();
        v.extend_from_slice(extra);
        v
    }
    fn check(&self, check: &str, extra: &[(&str, &str)]) -> Ran {
        run_in(Some(&repo()), check, &[], &self.path, &self.vars(extra))
    }
    /// doctor scheduler --json: the whole output, and the scheduler check's
    /// status and summary
    fn doctor(&self, extra: &[(&str, &str)]) -> (String, String, String) {
        let r = run_in(Some(&repo()), &self.pulsar, &["doctor", "scheduler", "--json"], &self.path, &self.vars(extra));
        let (mut status, mut summary) = (Vec::new(), Vec::new());
        // jq -r '.checks[] | select(.id=="scheduler") | .status', over each
        // JSON value in the output
        for v in serde_json::Deserializer::from_str(&r.output).into_iter::<serde_json::Value>() {
            let Ok(v) = v else { break };
            for c in v["checks"].as_array().into_iter().flatten() {
                if c["id"] == "scheduler" {
                    status.push(c["status"].as_str().map(String::from).unwrap_or_else(|| c["status"].to_string()));
                    summary.push(c["summary"].as_str().map(String::from).unwrap_or_else(|| c["summary"].to_string()));
                }
            }
        }
        (r.output, status.join("\n"), summary.join("\n"))
    }
}

// --- the default ------------------------------------------------------------

#[test]
fn the_image_does_not_enable_scx_service() {
    // commands only: the comments explain how to opt in
    let cf = read("Containerfile");
    let comment = regex::Regex::new(r"^[[:space:]]*#").expect("fixed");
    let enable = regex::Regex::new(r"systemctl (--[a-z-]+ )*enable[^|&;]*scx\.service").expect("fixed");
    assert!(!cf.lines().filter(|l| !comment.is_match(l)).any(|l| enable.is_match(l)));
}

#[test]
fn the_preset_does_not_enable_scx_service() {
    assert!(!any_line_matches(&read("system_files/usr/lib/systemd/system-preset/50-pulsar.preset"), r"^enable scx\.service"));
}

#[test]
fn the_manifest_names_eevdf_as_the_scheduler_whatever_the_kernel_can_load() {
    assert!(read("build/pulsar-build/src/steps/cli.rs").contains(r#"components: {scheduler: \"eevdf\","#));
}

#[test]
fn the_opt_in_unit_is_still_there_to_opt_into() {
    let u = read("system_files/usr/lib/systemd/system/scx.service");
    assert!(u.lines().any(|l| l.starts_with("ExecStart=/usr/bin/scx_")));
    assert!(u.lines().any(|l| l.starts_with("WantedBy=multi-user.target")));
}

// --- greenboot ----------------------------------------------------------------

/// The check (PULSAR_GREENBOOT_SCX), or None and the case skips: needs_check
fn needs_check() -> Option<String> {
    use std::os::unix::fs::PermissionsExt;
    let c = std::env::var("PULSAR_GREENBOOT_SCX").unwrap_or_default();
    if std::fs::metadata(&c).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0) {
        Some(c)
    } else {
        pulsar_tests::skip("needs the check: PULSAR_GREENBOOT_SCX=<the built greenboot-scx-scheduler>");
        None
    }
}

#[test]
fn greenboot_default_machine_on_eevdf_is_healthy() {
    let e = setup();
    let Some(check) = needs_check() else { return };
    e.sched_ext("disabled", None);
    e.supported();
    let r = e.check(&check, &[]);
    assert_eq!(r.status, 0, "{}", r.output);
    assert!(r.output.contains("Pulsar's default"), "{}", r.output);
}

#[test]
fn greenboot_a_kernel_without_sched_ext_is_healthy() {
    let e = setup();
    let Some(check) = needs_check() else { return };
    let r = e.check(&check, &[]);
    assert_eq!(r.status, 0, "{}", r.output);
}

#[test]
fn greenboot_an_opt_in_that_attached_is_healthy_and_named() {
    let e = setup();
    let Some(check) = needs_check() else { return };
    e.sched_ext("enabled", Some("bpfland_1.1.4_x86_64"));
    e.supported();
    let r = e.check(&check, &[("SCX_ENABLED", "enabled")]);
    assert_eq!(r.status, 0, "{}", r.output);
    assert!(r.output.contains("bpfland_1.1.4"), "{}", r.output);
}

#[test]
fn greenboot_an_opt_in_that_did_not_attach_warns() {
    let e = setup();
    let Some(check) = needs_check() else { return };
    e.sched_ext("disabled", None);
    e.supported();
    let r = e.check(&check, &[("SCX_ENABLED", "enabled")]);
    assert_eq!(r.status, 1, "{}", r.output);
    assert!(r.output.contains("enabled but sched_ext is 'disabled'"), "{}", r.output);
}

#[test]
fn greenboot_a_scheduler_that_attaches_a_moment_after_scx_service_started_is_not_a_fault() {
    let e = setup();
    let Some(check) = needs_check() else { return };
    e.sched_ext("disabled", None);
    e.supported();
    let state = e.t.join("sched_ext/state");
    let later = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(1));
        std::fs::write(state, "enabled\n").expect("state");
    });
    let r = e.check(&check, &[("SCX_ENABLED", "enabled")]);
    later.join().expect("the write");
    assert_eq!(r.status, 0, "{}", r.output);
    assert!(r.output.contains("sched_ext enabled"), "{}", r.output);
}

#[test]
fn scx_service_starts_before_greenboot_checks_it_not_after_multi_user_target_which_greenboot_comes_before() {
    let u = read("system_files/usr/lib/systemd/system/scx.service");
    assert!(has_line(&u, "Before=greenboot-healthcheck.service"));
    assert!(!any_line_matches(&u, r"^After=.*multi-user\.target"));
}

#[test]
fn greenboot_an_opt_in_on_a_kernel_that_cannot_load_a_scheduler_is_not_a_fault() {
    let e = setup();
    let Some(check) = needs_check() else { return };
    e.sched_ext("disabled", None);
    let r = e.check(&check, &[("SCX_ENABLED", "enabled")]);
    assert_eq!(r.status, 0, "{}", r.output);
    assert!(r.output.contains("cannot load a BPF scheduler"), "{}", r.output);
}

// --- pulsar doctor ------------------------------------------------------------

#[test]
fn doctor_default_machine_on_eevdf_is_ok_and_says_how_to_opt_in() {
    let e = setup();
    e.sched_ext("disabled", None);
    e.supported();
    let (output, status, summary) = e.doctor(&[]);
    assert_eq!(status, "ok", "{output}");
    assert!(summary.contains("Pulsar's default"), "{output}");
    assert!(output.contains("systemctl enable --now scx.service"), "{output}");
}

#[test]
fn doctor_an_opt_in_that_attached_is_ok_and_named() {
    let e = setup();
    e.sched_ext("enabled", Some("bpfland_1.1.4_x86_64"));
    e.supported();
    let (output, status, _) = e.doctor(&[("SCX_ENABLED", "enabled")]);
    assert_eq!(status, "ok", "{output}");
    assert!(output.contains("bpfland_1.1.4"), "{output}");
}

#[test]
fn doctor_an_opt_in_that_did_not_attach_warns() {
    let e = setup();
    e.sched_ext("disabled", None);
    e.supported();
    let (output, status, _) = e.doctor(&[("SCX_ENABLED", "enabled")]);
    assert_eq!(status, "warn", "{output}");
}

#[test]
fn doctor_an_opt_in_on_a_kernel_that_cannot_load_a_scheduler_is_ok() {
    let e = setup();
    e.sched_ext("disabled", None);
    let (output, status, summary) = e.doctor(&[("SCX_ENABLED", "enabled")]);
    assert_eq!(status, "ok", "{output}");
    assert!(summary.contains("cannot load a BPF scheduler"), "{output}");
}
