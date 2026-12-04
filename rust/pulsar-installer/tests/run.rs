//! The window's backend runs, end to end: the plan asked for with
//! --plan-only, and the install handed the passphrase in a key file that is
//! gone once it ends. GTK, so only with a display (a private headless
//! mutter), never bare; without one it skips, as in the image build. Its
//! own binary: the settings are read once, from this environment. The
//! backend is a stand-in that records its arguments; the PATH holds nothing
//! else.

use adw::prelude::*;
use gtk::{gio, glib};
use pulsar_installer::app::{self, Installer};
use pulsar_installer::disks;
use std::cell::RefCell;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

const BACKEND: &str = r#"#!/bin/sh
# records each run's arguments, and whether the key file it was given is there
log="${0%/*}/argv"
printf '%s\n' "$*" >> "$log"
prev=
for a; do
  [ "$prev" = --key-file ] && [ -f "$a" ] && { IFS= read -r k < "$a"; echo "key there: $k" >> "$log"; }
  prev=$a
done
case " $* " in
*" --plan-only "*) echo '{"stage": "plan", "plan": [{"type": "root-x86-64", "raw_size": 460000000000}]}'; exit 0 ;;
esac
echo '{"stage": "check"}'
echo '{"stage": "install"}'
echo '{"stage": "done", "ok": true, "windows_entry": false}'
"#;

#[test]
fn the_plan_asks_the_backend_with_plan_only_and_the_install_leaves_no_key_file_behind_real_gtk() {
    let Some(wl) = std::env::var_os("WAYLAND_DISPLAY") else {
        eprintln!("skip: no display");
        return;
    };
    let t = std::env::temp_dir().join(format!("pulsar-installer-run.{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&t);
    let run = t.join("run");
    std::fs::create_dir_all(&run).unwrap();
    std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o700)).unwrap();
    let backend = t.join("backend");
    std::fs::write(&backend, BACKEND).unwrap();
    std::fs::set_permissions(&backend, std::fs::Permissions::from_mode(0o755)).unwrap();
    // the display by its full path, so the key file's folder can be our own
    let wl = PathBuf::from(&wl);
    if wl.is_relative() {
        let rt = PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").expect("XDG_RUNTIME_DIR"));
        std::env::set_var("WAYLAND_DISPLAY", rt.join(wl));
    }
    // and bwrap: glycin, GTK's image loader, runs its SVG loader in it, found in PATH
    if std::path::Path::new("/usr/bin/bwrap").exists() {
        std::os::unix::fs::symlink("/usr/bin/bwrap", t.join("bwrap")).unwrap();
    }
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    std::env::set_var("XDG_RUNTIME_DIR", &run);
    std::env::set_var("PATH", &t);
    std::env::set_var("PULSAR_INSTALL_SYSTEM", &backend);
    std::env::set_var("PULSAR_INSTALLER_PKEXEC", "");
    std::env::set_var("PULSAR_INSTALLER_LSBLK", fixtures.join("disks.json"));
    std::fs::write(t.join("payload.json"), r#"{"source": "oci:/run/payload", "target": "ghcr.io/arclight-digital/pulsar:latest"}"#).unwrap();
    std::env::set_var("PULSAR_INSTALLER_PAYLOAD", t.join("payload.json"));
    std::env::set_var("PULSAR_INSTALLER_LOG", t.join("install.log"));
    if adw::init().is_err() {
        eprintln!("skip: no GTK 4 and libadwaita here");
        return;
    }
    let app = adw::Application::builder().application_id("digital.arclight.Pulsar.InstallerTest").flags(gio::ApplicationFlags::NON_UNIQUE).build();
    let seen: Rc<RefCell<Vec<String>>> = Rc::default();
    let s = seen.clone();
    // nothing in here may panic: a panic in a GTK callback aborts the test
    app.connect_activate(move |a| {
        let w = match Installer::new(a) {
            Ok(w) => w,
            Err(e) => {
                s.borrow_mut().push(format!("no window: {}", e.line()));
                return a.quit();
            }
        };
        w.win.present();
        let found = app::read_lsblk().and_then(|t| disks(&t)).unwrap_or_default();
        let Some(d) = found.iter().find(|d| pulsar_installer::options(d).erase.0).cloned() else {
            s.borrow_mut().push("no disk to erase".into());
            return a.quit();
        };
        {
            let mut st = w.st.borrow_mut();
            st.disk = Some(Rc::new(RefCell::new(d)));
            st.mode = Some("erase".into());
            st.encrypt = true;
        }
        // the passphrase page reads the keyboard layout the install is told
        if let Err(e) = w.passphrase_page() {
            s.borrow_mut().push(format!("no passphrase page: {}", e.line()));
            return a.quit();
        }
        w.plan(Some("correct horse battery".into()));
        let (w, s, t0) = (w.clone(), s.clone(), Instant::now());
        let mut installing = false;
        glib::timeout_add_local(Duration::from_millis(50), move || {
            let page = w.nav.visible_page().and_then(|p| p.tag()).map(|t| t.to_string()).unwrap_or_default();
            if t0.elapsed() > Duration::from_secs(20) {
                s.borrow_mut().push(format!("timed out on {page}"));
                w.app.quit();
                return glib::ControlFlow::Break;
            }
            if !installing && page == "summary" {
                installing = true;
                s.borrow_mut().push("planned".into());
                if let Err(e) = w.install() {
                    s.borrow_mut().push(format!("install raised {}", e.kind));
                }
                let key = w.st.borrow().key_path.clone().unwrap_or_default();
                s.borrow_mut().push(format!("key {}", if std::path::Path::new(&key).is_file() { "made" } else { "missing" }));
                s.borrow_mut().push(format!("key at {key}"));
            } else if installing && !w.st.borrow().installing && page != "installing" {
                s.borrow_mut().push(format!("ended on {page}"));
                w.app.quit();
                return glib::ControlFlow::Break;
            }
            glib::ControlFlow::Continue
        });
    });
    app.run_with_args(&["installer-test"]);
    let seen = seen.borrow().clone();
    let argv = std::fs::read_to_string(t.join("argv")).unwrap_or_default();
    let runs: Vec<&str> = argv.lines().collect();
    assert_eq!(seen.first().map(String::as_str), Some("planned"), "{seen:?}\n{argv}");
    assert_eq!(seen.get(1).map(String::as_str), Some("key made"), "{seen:?}");
    assert_eq!(seen.last().map(String::as_str), Some("ended on done"), "{seen:?}\n{argv}");
    // the plan: --plan-only, encrypted; then the install, with the key file it could read
    assert!(runs[0].starts_with("--mode erase --plan-only --expect-size "), "{argv}");
    assert!(runs[1].starts_with("--mode erase --key-file ") && !runs[1].contains("--plan-only"), "{argv}");
    assert!(runs[1].contains(" --source-imgref oci:/run/payload --target-imgref ghcr.io/arclight-digital/pulsar:latest --keymap "), "{argv}");
    assert_eq!(runs[2], "key there: correct horse battery", "{argv}");
    // and gone once the install ended
    let key = seen[2].strip_prefix("key at ").unwrap();
    assert!(key.starts_with(run.to_str().unwrap()) && !std::path::Path::new(key).exists(), "{key}");
    let left: Vec<String> = std::fs::read_dir(&run).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    assert!(left.iter().all(|n| !n.starts_with("pulsar-key-")), "{left:?}");
    let _ = std::fs::remove_dir_all(&t);
}
