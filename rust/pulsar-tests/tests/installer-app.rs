// Ported from tests/installer-app.bats.
// The live installer's app (rust/pulsar-installer). Its disk logic, its
// pages' words and what it makes of its backend's events are the crate's
// tests (rust/pulsar-installer/src/tests.rs), and the backend's calls end to
// end are tests/run.rs there, which runs only under a display.
//
// Here: the fake backend the screenshots and those tests use, and the app run
// as a program. The program is PULSAR_INSTALLER (the image's
// /usr/libexec/pulsar/pulsar-installer, /usr/bin/pulsar-installer on the
// live ISO); its case skips without it or without a display. root-check
// runs this file against this commit's build under a private headless
// display.

#[path = "common/slice6.rs"]
mod slice6;
use slice6::*;
use std::process::Command;

fn fix() -> std::path::PathBuf {
    tests_dir().join("fixtures/installer")
}

#[test]
fn the_fake_backend_skips_the_unlock_stage_when_told_no_encrypt() {
    let t = TmpDir::new();
    let links_dir = t.join("links");
    links(&links_dir, &["sh", "sleep"]);
    let home = t.join("home");
    std::fs::create_dir_all(&home).expect("home");
    let mut c = clean(fix().join("fake-backend"), &links_dir.display().to_string(), &home);
    c.args(["--mode", "erase", "--no-encrypt", "/dev/x"]);
    let o = run_timeout(&mut c, 3);
    assert!(!o.has("unlock"), "{}", o.output);
    assert!(o.has("\"disk\""), "{}", o.output);
}

/// A session bus of the test's own, with nothing on it started on demand
/// (tests/app-session.bash's app_bus): its address and pid.
fn app_bus(t: &TmpDir, path: &str) -> Option<(String, i32)> {
    let conf = t.join("bus.conf");
    write(
        &conf,
        &format!(
            r#"<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:dir={}</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
"#,
            t.path().display()
        ),
    );
    let mut c = clean("dbus-daemon", path, t.path());
    c.arg(format!("--config-file={}", conf.display())).args(["--fork", "--print-address=1", "--print-pid=1"]);
    let o = run(&mut c);
    if o.status != 0 {
        return None;
    }
    let mut l = o.output.lines();
    let addr = l.next()?.to_string();
    let pid = l.next()?.trim().parse().ok()?;
    Some((addr, pid))
}

struct BusEnd(i32);
impl Drop for BusEnd {
    fn drop(&mut self) {
        unsafe {
            libc::kill(self.0, libc::SIGTERM);
        }
    }
}

#[test]
fn the_app_run_as_a_program_with_shots_every_page_with_the_fixture_s_disks_a_picture_of_each_through_the_fake_backend_and_it_ends_with_0(
) {
    let Some(app) = var("PULSAR_INSTALLER") else {
        return skip("no PULSAR_INSTALLER (a build of rust/pulsar-installer)");
    };
    if var("WAYLAND_DISPLAY").is_none() && var("DISPLAY").is_none() {
        return skip("no display");
    }
    let t = TmpDir::new();
    let home = t.join("home");
    std::fs::create_dir_all(&home).expect("home");
    // a PATH of links to what the fake backend runs, and bwrap (GTK's image
    // loader runs its SVG loader in it); never pkexec, lsblk or systemctl
    let links_dir = t.join("links");
    links(&links_dir, &["sh", "sleep", "bwrap"]);
    let bus_tools = t.join("bus-tools");
    links(&bus_tools, &["dbus-daemon"]);
    let (bus, pid) = app_bus(&t, &bus_tools.display().to_string()).expect("no bus");
    let _end = BusEnd(pid);
    let shots = t.join("shots");
    let log = t.join("install.log");
    let e = |n: &str| std::env::var(n).unwrap_or_default();
    let mut c = Command::new(&app);
    c.env_clear()
        .env("HOME", &home)
        .env("PATH", &links_dir)
        .env("PULSAR_INSTALLER_LSBLK", fix().join("disks.json"))
        .env("PULSAR_INSTALL_SYSTEM", fix().join("fake-backend"))
        .env("PULSAR_INSTALLER_PKEXEC", "")
        .env("PULSAR_INSTALLER_PAYLOAD", fix().join("payload.json"))
        .env("PULSAR_INSTALLER_LOG", &log)
        // app_env_vars: the display, the bus and the renderer
        .env("WAYLAND_DISPLAY", e("WAYLAND_DISPLAY"))
        .env("DISPLAY", e("DISPLAY"))
        .env("XDG_RUNTIME_DIR", e("XDG_RUNTIME_DIR"))
        .env("DBUS_SESSION_BUS_ADDRESS", &bus)
        .env("GDK_BACKEND", e("GDK_BACKEND"))
        .env("GSK_RENDERER", var("GSK_RENDERER").unwrap_or_else(|| "cairo".into()))
        .env("LD_PRELOAD", e("LD_PRELOAD"))
        .env("NO_AT_BRIDGE", "1")
        .env("GTK_A11Y", "none")
        .env("LANG", "C.UTF-8")
        .arg("--shots")
        .arg(&shots);
    let o = run_timeout(&mut c, 120);
    assert_eq!(o.status, 0, "{}", o.output);
    // every page but the installing one, whose picture the headless renderer
    // now and then doesn't write (it did the same for the Python app)
    for p in [
        "01-welcome", "02-disks", "03-method", "04-erase", "05-passphrase", "06-passphrase-off",
        "07-summary-erase-off", "08-done-off", "09-summary-erase", "10-summary", "12-done", "13-failed",
    ] {
        let f = shots.join(format!("{p}.png"));
        let ok = std::fs::metadata(&f).map(|m| m.len() > 0).unwrap_or(false);
        let have: Vec<_> = std::fs::read_dir(&shots).map(|d| d.flatten().map(|e| e.file_name()).collect()).unwrap_or_default();
        assert!(ok, "no {p}.png: {have:?}");
    }
    // the install it started went through the backend it was given, and the log says so
    let l = read(&log);
    assert!(l.contains(&format!("$ {} --mode alongside --key-file ", fix().join("fake-backend").display())), "{l}");
    assert!(l.contains(r#"{"stage": "check"}"#), "{l}");
}
