//! The bats cases of tests/gl-nvidia.bats, run against the binary with the
//! same flatpak stand-in on PATH (plus a log of every call's arguments and
//! LC_ALL, which the bats file does not keep) and a jq stand-in: the image
//! that runs these tests has no jq. The stand-in answers only the one query
//! gl-nvidia asks, `jq -r '.nvidia_driver // empty' <file>`, and exits 64 on
//! anything else.
//!
//! The bugs these exist for: on 2026-09-26 cherenkov booted a new image with
//! a new NVIDIA driver, Steam autostarted, and the matching
//! GL.nvidia-<version> extension arrived 16 seconds later, so Steam had no
//! NVIDIA driver and its games rendered black on the iGPU; and on 2026-10-07
//! GNOME Software deployed a flathub rebuild of the running driver's
//! extension 34 seconds after Steam autostarted, with the same result.

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_gl-nvidia");

const GL610: &str = "org.freedesktop.Platform.GL.nvidia-610-57-04";
const GL32_610: &str = "org.freedesktop.Platform.GL32.nvidia-610-57-04";
const GL615: &str = "org.freedesktop.Platform.GL.nvidia-615-71-09";
const GL32_615: &str = "org.freedesktop.Platform.GL32.nvidia-615-71-09";
const GL595: &str = "org.freedesktop.Platform.GL.nvidia-595-80";
const COMPAT: &str = "org.freedesktop.Platform.Compat.i386";

// Checked against flatpak 1.18.4 (see the bats file): `mask` lists patterns
// two spaces in; `mask --remove` of an unmasked ref exits 1; `info -c` and
// `remote-info -c` print the bare commit; an unpublished extension fails
// with "Nothing matches <ref> in remote flathub"; plain `info` (C locale)
// prints "Active commit:" and "Latest commit:" when the local repo holds a
// build that is not deployed, one "Commit:" line otherwise.
const FLATPAK: &str = r#"#!/bin/sh
printf '%s|%s\n' "${LC_ALL-unset}" "$*" >> "$FLATPAK_ARGV"
cmd=$1; shift
ref="" reinstall="" nodeploy="" nopull="" remove="" showc=""
for a in "$@"; do
    case "$a" in
        -c)          showc=1 ;;
        --reinstall) reinstall=1 ;;
        --no-deploy) nodeploy=1 ;;
        --no-pull)   nopull=1 ;;
        --remove)    remove=1 ;;
        -*) ;;
        *) ref="$a" ;;
    esac
done
commit() { awk -v r="$1" '$1 == r { v = $2 } END { if (v == "") exit 1; print v }' "$2"; }
case "$cmd" in
    list)    cat "$FLATPAK_STATE"; exit 0 ;;
    remotes) printf '%s\n' $FLATPAK_REMOTES; exit 0 ;;
    info)
        grep -qFx "$ref" "$FLATPAK_STATE" || exit 1
        active=$(commit "$ref" "$FLATPAK_COMMITS" || echo c0)
        [ -n "$showc" ] && { echo "$active"; exit 0; }
        [ -n "$FLATPAK_INFO_FAIL" ] && exit 3
        latest=$(commit "$ref" "$FLATPAK_PULLED" || echo "$active")
        printf '            ID: %s\n        Origin: flathub\n\n' "$ref"
        if [ "$latest" = "$active" ]; then
            printf '        Commit: %s\n' "$active"
        else
            printf ' Active commit: %s\n Latest commit: %s\n' "$active" "$latest"
        fi
        printf '       Subject: Add 615.78.08 (1dd0ef3)\n'
        exit 0 ;;
    remote-info)
        [ -n "$FLATPAK_OFFLINE" ] && { echo "error: Could not resolve host: dl.flathub.org" >&2; exit 1; }
        commit "$ref" "$FLATPAK_REMOTE" || commit "$ref" "$FLATPAK_COMMITS" || echo c0
        exit 0 ;;
    mask)
        [ -z "$ref" ] && { sed 's/^/  /' "$FLATPAK_MASKS"; exit 0; }
        if [ -n "$remove" ]; then
            grep -qFx "$ref" "$FLATPAK_MASKS" || { echo "error: No current masked pattern matching $ref" >&2; exit 1; }
            grep -vFx "$ref" "$FLATPAK_MASKS" > "$FLATPAK_MASKS.n"; mv "$FLATPAK_MASKS.n" "$FLATPAK_MASKS"
            exit 0
        fi
        [ -n "$FLATPAK_MASK_FAIL" ] && { echo "error: cannot mask $ref" >&2; exit 1; }
        grep -qFx "$ref" "$FLATPAK_MASKS" || echo "$ref" >> "$FLATPAK_MASKS"
        exit 0 ;;
    install)
        [ -n "$FLATPAK_OFFLINE" ] && [ -z "$nopull" ] && { echo "error: Could not resolve host: dl.flathub.org" >&2; exit 1; }
        if [ -n "$reinstall" ] && [ -n "$nodeploy" ]; then
            [ -n "$FLATPAK_PULL_FAIL" ] && { echo "error: Failed to pull $ref from flathub" >&2; exit 1; }
            echo "pull:$ref" >> "$FLATPAK_LOG"
            echo "$ref $(commit "$ref" "$FLATPAK_REMOTE")" >> "$FLATPAK_PULLED"; exit 0
        fi
        if [ -n "$reinstall" ] && [ -n "$nopull" ]; then
            new=$(commit "$ref" "$FLATPAK_PULLED") || { echo "error: $ref not found in local repo" >&2; exit 1; }
            [ -n "$FLATPAK_DEPLOY_HOOK" ] && sh -c "$FLATPAK_DEPLOY_HOOK"
            echo "deploy:$ref" >> "$FLATPAK_LOG"
            echo "$ref $new" >> "$FLATPAK_COMMITS"; exit 0
        fi
        case " $FLATPAK_UNPUBLISHED " in *" $ref "*)
            echo "error: Nothing matches $ref in remote flathub" >&2; exit 1 ;;
        esac
        echo "$ref" >> "$FLATPAK_LOG"; echo "$ref" >> "$FLATPAK_STATE"; exit 0 ;;
    uninstall)
        echo "-$ref" >> "$FLATPAK_LOG"
        grep -vFx "$ref" "$FLATPAK_STATE" > "$FLATPAK_STATE.n"; mv "$FLATPAK_STATE.n" "$FLATPAK_STATE"
        exit 0 ;;
esac
exit 1
"#;

const JQ: &str = r#"#!/bin/sh
[ "$#" -eq 3 ] && [ "$1" = -r ] && [ "$2" = '.nvidia_driver // empty' ] || exit 64
sed -n 's/.*"nvidia_driver":"\([^"]*\)".*/\1/p' "$3"
"#;

struct Env {
    dir: PathBuf,
    vars: Vec<(String, String)>,
    instances: u32,
}

struct Out {
    code: i32,
    stdout: String,
    stderr: String,
}

impl Out {
    fn all(&self) -> String {
        format!("{}{}", self.stdout, self.stderr)
    }
}

fn write_exec(p: &Path, body: &str) {
    std::fs::write(p, body).unwrap();
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

extern "C" {
    fn mkfifo(path: *const std::ffi::c_char, mode: u32) -> i32;
}

fn make_fifo(p: &Path) {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(p.as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { mkfifo(c.as_ptr(), 0o644) }, 0, "mkfifo {}", p.display());
}

impl Env {
    fn new(name: &str) -> Env {
        let dir = std::env::temp_dir().join(format!("gl-nvidia-test.{}.{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("stub")).unwrap();
        write_exec(&dir.join("stub/flatpak"), FLATPAK);
        write_exec(&dir.join("stub/jq"), JQ);
        let p = |f: &str| dir.join(f).display().to_string();
        let vars = vec![
            ("PULSAR_NVIDIA_VERSION_FILE".into(), p("nvidia-version")),
            ("PULSAR_SYSROOT".into(), p("sysroot")),
            ("PULSAR_RUN_ROOT".into(), p("run")),
            ("FLATPAK_STATE".into(), p("installed")),
            ("FLATPAK_LOG".into(), p("install.log")),
            ("FLATPAK_ARGV".into(), p("argv.log")),
            // "<ref> <commit>" lines, the last for a ref winning: the build
            // deployed, and the build flathub has (by default the same one)
            ("FLATPAK_COMMITS".into(), p("commits")),
            ("FLATPAK_REMOTE".into(), p("remote")),
            // a build downloaded into the local repo and not deployed yet
            ("FLATPAK_PULLED".into(), p("pulled")),
            ("FLATPAK_MASKS".into(), p("masks")),
            ("FLATPAK_DEPLOY_HOOK".into(), String::new()),
            ("FLATPAK_UNPUBLISHED".into(), String::new()),
            ("FLATPAK_OFFLINE".into(), String::new()),
            ("FLATPAK_PULL_FAIL".into(), String::new()),
            ("FLATPAK_INFO_FAIL".into(), String::new()),
            ("FLATPAK_MASK_FAIL".into(), String::new()),
            // `flatpak remotes --system --columns=name` on cherenkov
            ("FLATPAK_REMOTES".into(), "fedora flathub".into()),
        ];
        for f in ["installed", "install.log", "argv.log", "commits", "remote", "masks", "pulled"] {
            std::fs::write(dir.join(f), "").unwrap();
        }
        std::fs::write(dir.join("nvidia-version"), "610.57.04\n").unwrap();
        Env { dir, vars, instances: 0 }
    }

    fn path(&self, f: &str) -> PathBuf {
        self.dir.join(f)
    }

    fn set(&mut self, k: &str, v: &str) {
        self.vars.retain(|(n, _)| n != k);
        self.vars.push((k.into(), v.into()));
    }

    fn write(&self, f: &str, lines: &[&str]) {
        let mut s = lines.join("\n");
        s.push('\n');
        std::fs::write(self.path(f), s).unwrap();
    }

    fn read(&self, f: &str) -> String {
        std::fs::read_to_string(self.path(f)).unwrap()
    }

    /// The file's lines, as `run cat` leaves them in $output.
    fn cat(&self, f: &str) -> String {
        self.read(f).trim_end_matches('\n').to_string()
    }

    fn has_line(&self, f: &str, want: &str) -> bool {
        self.read(f).lines().any(|l| l == want)
    }

    /// A deployment on disk whose manifest names driver `v`.
    fn stage(&self, v: &str, sum: &str) {
        let d = self.path(&format!("sysroot/ostree/deploy/fedora/deploy/{sum}.0/usr/share/pulsar"));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("manifest.json"), format!("{{\"variant\":\"nvidia-open\",\"nvidia_driver\":\"{v}\"}}\n"))
            .unwrap();
    }

    /// A running instance of `app` (pid `pid`) that mounted extension `ext`,
    /// laid out as Steam's real one on cherenkov (2026-10-11): GL.* among
    /// the runtime-extensions, GL32.* among the app-extensions, and a pid
    /// file with no trailing newline. Ids count up.
    fn instance(&mut self, app: &str, pid: u32, ext: &str) {
        self.instances += 1;
        let dir = self.path(&format!("run/1000/.flatpak/{}", self.instances));
        let mut app_ext = "org.freedesktop.Platform.Compat.i386=bbb;org.freedesktop.Platform.GL32.default=ccc".to_string();
        let mut rt_ext = "org.freedesktop.Platform.GL.default=aaa".to_string();
        if ext.contains(".GL32.") {
            app_ext += &format!(";{ext}=c0");
        } else {
            rt_ext += &format!(";{ext}=c0");
        }
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("info"),
            format!(
                "[Application]\nname={app}\nruntime=runtime/org.freedesktop.Platform/x86_64/26.08\n\n[Instance]\ninstance-id={}\napp-extensions={app_ext}\nruntime-extensions={rt_ext}\n",
                self.instances
            ),
        )
        .unwrap();
        std::fs::write(dir.join("pid"), pid.to_string()).unwrap();
    }

    fn command(&self, prog: &str) -> Command {
        let mut c = Command::new(prog);
        c.env("PATH", format!("{}:{}", self.path("stub").display(), std::env::var("PATH").unwrap_or_default()))
            .env_remove("LC_ALL")
            .stdin(Stdio::null());
        for (k, v) in &self.vars {
            c.env(k, v);
        }
        c
    }

    /// The program, killed if it is still running after 30 s.
    fn run(&self) -> Out {
        let mut child =
            self.command(BIN).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        let deadline = Instant::now() + Duration::from_secs(30);
        while child.try_wait().unwrap().is_none() {
            if Instant::now() > deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("gl-nvidia still running after 30 s");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let out = child.wait_with_output().unwrap();
        Out {
            code: out.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        }
    }

    /// The deployed commit of `r`, as the stand-in's `info -c` reports it.
    fn active_commit(&self, r: &str) -> String {
        let out = self.command(&self.path("stub/flatpak").display().to_string())
            .args(["info", "--system", "-c", r])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).trim_end().to_string()
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A pid that is certainly not running.
fn dead_pid() -> u32 {
    let mut c = Command::new("true").spawn().unwrap();
    let p = c.id();
    c.wait().unwrap();
    p
}

fn me() -> u32 {
    std::process::id()
}

#[test]
fn regression_the_staged_updates_driver_extension_is_fetched_before_the_reboot() {
    let e = Env::new("staged");
    e.write("installed", &[GL610]);
    e.stage("615.71.09", "abc123");
    let o = e.run();
    assert_eq!(o.code, 0, "{}", o.all());
    assert_eq!(e.cat("install.log"), GL615);
}

#[test]
fn the_booted_drivers_extension_is_fetched_when_it_is_missing() {
    let e = Env::new("booted");
    let o = e.run();
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(e.has_line("install.log", GL610));
    assert!(o.stdout.contains(&format!("gl-nvidia: installed {GL610}\n")), "{}", o.stdout);
}

#[test]
fn gl32_comes_along_when_a_32_bit_compat_runtime_is_installed() {
    let e = Env::new("gl32");
    e.write("installed", &[COMPAT]);
    e.stage("615.71.09", "abc123");
    let o = e.run();
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(e.has_line("install.log", GL32_615), "{}", e.read("install.log"));
    assert!(e.has_line("install.log", GL32_610), "{}", e.read("install.log"));
}

#[test]
fn no_gl32_without_anything_32_bit_to_load_it() {
    let e = Env::new("nogl32");
    e.stage("615.71.09", "abc123");
    let o = e.run();
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(!e.read("install.log").contains("GL32"));
}

#[test]
fn everything_present_means_no_install_and_no_network() {
    let mut e = Env::new("present");
    e.write("installed", &[GL610]);
    e.set("FLATPAK_OFFLINE", "1");
    let o = e.run();
    assert_eq!(o.code, 0, "{}", o.all());
    assert_eq!(e.read("install.log"), "");
    assert_eq!(o.stdout, "gl-nvidia: GL extensions present for driver(s): 610.57.04\n");
}

#[test]
fn an_extension_flathub_has_not_published_yet_is_not_a_failure() {
    let mut e = Env::new("unpublished");
    e.stage("999.1.2", "abc123");
    e.write("installed", &[GL610]);
    e.set("FLATPAK_UNPUBLISHED", "org.freedesktop.Platform.GL.nvidia-999-1-2");
    let o = e.run();
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(o.stdout.contains("not on flathub yet"), "{}", o.all());
}

#[test]
fn a_real_install_failure_exits_nonzero_so_the_unit_retries() {
    let mut e = Env::new("fail");
    e.set("FLATPAK_OFFLINE", "1");
    let o = e.run();
    assert_eq!(o.code, 1, "{}", o.all());
    assert!(o.stderr.contains(&format!("gl-nvidia: could not install {GL610}; will retry\n")), "{}", o.all());
}

#[test]
fn a_driver_version_that_is_not_version_shaped_is_ignored_not_installed() {
    let e = Env::new("notversion");
    std::fs::write(e.path("nvidia-version"), "package kmod-nvidia-open is not installed\n").unwrap();
    let o = e.run();
    assert_eq!(o.code, 0, "{}", o.all());
    assert_eq!(e.read("install.log"), "");
    assert!(o.all().contains("nothing to do"), "{}", o.all());
}

#[test]
fn a_deployment_with_no_manifest_falls_back_to_the_booted_driver() {
    let e = Env::new("nomanifest");
    std::fs::create_dir_all(e.path("sysroot/ostree/deploy/fedora/deploy/nomanifest.0/usr")).unwrap();
    let o = e.run();
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(e.has_line("install.log", GL610));
}

#[test]
fn extensions_for_drivers_no_deployment_carries_are_removed() {
    let e = Env::new("prune");
    e.write(
        "installed",
        &[COMPAT, GL595, GL610, GL32_610, GL615, GL32_615, "org.freedesktop.Platform.GL.default"],
    );
    e.stage("610.57.04", "rollback"); // the rollback deployment's driver stays
    e.stage("615.71.09", "staged");
    let o = e.run();
    assert_eq!(o.code, 0, "{}", o.all());
    assert_eq!(e.cat("install.log"), format!("-{GL595}"));
    assert!(e.has_line("installed", "org.freedesktop.Platform.GL.default"));
    assert!(o.stdout.contains(&format!("gl-nvidia: removed {GL595}: no deployment runs that driver\n")));
    // the running driver first, then the deployments in glob order
    assert!(o.stdout.contains("present for driver(s): 610.57.04 615.71.09\n"), "{}", o.stdout);
}

#[test]
fn nothing_is_removed_when_the_new_drivers_extension_could_not_be_installed() {
    let mut e = Env::new("noprune");
    e.write("installed", &[GL595]);
    e.set("FLATPAK_OFFLINE", "1");
    let o = e.run();
    assert_eq!(o.code, 1, "{}", o.all());
    assert!(e.has_line("installed", GL595));
}

#[test]
fn no_stale_extensions_is_a_clean_run() {
    let e = Env::new("clean");
    e.write("installed", &[GL610]);
    let o = e.run();
    assert_eq!(o.code, 0, "{}", o.all());
}

#[test]
fn regression_every_installed_nvidia_gl_extension_is_masked_so_no_update_swaps_it() {
    let e = Env::new("masked");
    e.write("installed", &[COMPAT, "org.freedesktop.Platform.GL.default", GL610, GL32_610]);
    let o = e.run();
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(e.has_line("masks", GL610));
    assert!(e.has_line("masks", GL32_610));
    // only those: a pattern would stop a new driver's extension installing
    assert_eq!(e.read("masks").lines().count(), 2);
}

#[test]
fn an_extension_installed_for_a_new_driver_is_masked_too() {
    let e = Env::new("masknew");
    e.write("installed", &[GL610]);
    e.stage("615.71.09", "abc123");
    let o = e.run();
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(e.has_line("masks", GL615));
}

#[test]
fn a_newer_build_of_the_running_drivers_extension_goes_in_when_no_app_holds_it() {
    let mut e = Env::new("newer");
    e.write("installed", &[GL610]);
    e.write("remote", &[&format!("{GL610} c1")]);
    e.instance("com.valvesoftware.Steam", dead_pid(), GL610);
    let o = e.run();
    assert_eq!(o.code, 0, "{}", o.all());
    assert_eq!(e.cat("install.log"), format!("pull:{GL610}\ndeploy:{GL610}"));
    assert!(o.stdout.contains(&format!("gl-nvidia: updated {GL610} to flathub's newer build\n")), "{}", o.all());
}

#[test]
fn regression_a_newer_build_waits_downloaded_while_a_running_app_holds_the_extension() {
    let mut e = Env::new("held");
    e.write("installed", &[GL610]);
    e.write("remote", &[&format!("{GL610} c1")]);
    e.instance("com.valvesoftware.Steam", me(), GL610);
    e.instance("com.discordapp.Discord", me(), GL610);
    let o = e.run();
    assert_eq!(o.code, 0, "{}", o.all());
    // found Steam first, named in a fixed order
    assert!(
        o.stdout.contains(&format!(
            "gl-nvidia: newer {GL610} downloaded; Discord, Steam use the current one, so it goes in at the next boot\n"
        )),
        "{}",
        o.all()
    );
    assert!(e.has_line("install.log", &format!("pull:{GL610}")));
    assert!(!e.read("install.log").contains("deploy:"));
}

#[test]
fn a_fifo_a_link_or_junk_where_instance_files_are_hangs_nothing_and_counts_as_no_app() {
    let e = Env::new("junk");
    e.write("installed", &[GL610]);
    e.write("remote", &[&format!("{GL610} c1")]);
    let d = e.path("run/1000/.flatpak");
    for s in ["a", "b", "c"] {
        std::fs::create_dir_all(d.join(s)).unwrap();
    }
    make_fifo(&d.join("a/pid"));
    std::fs::write(d.join("a/info"), format!("runtime-extensions={GL610}=c0\n")).unwrap();
    std::fs::write(d.join("b/pid"), me().to_string()).unwrap();
    make_fifo(&d.join("b/info"));
    std::fs::write(d.join("c/pid"), "1 2 3").unwrap();
    std::os::unix::fs::symlink("/dev/zero", d.join("c/info")).unwrap();
    let o = e.run();
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(e.has_line("install.log", &format!("deploy:{GL610}")));
}

#[test]
fn an_instance_whose_pid_names_a_live_process_but_whose_info_is_a_link_counts_as_no_app() {
    let e = Env::new("infolink");
    e.write("installed", &[GL610]);
    e.write("remote", &[&format!("{GL610} c1")]);
    let d = e.path("run/1000/.flatpak/x");
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(e.path("real-info"), format!("name=com.valvesoftware.Steam\nruntime-extensions={GL610}=c0\n"))
        .unwrap();
    std::os::unix::fs::symlink(e.path("real-info"), d.join("info")).unwrap();
    std::fs::write(d.join("pid"), me().to_string()).unwrap();
    let o = e.run();
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(e.has_line("install.log", &format!("deploy:{GL610}")));
}

#[test]
fn a_running_app_holding_another_drivers_extension_does_not_hold_back_this_one() {
    let mut e = Env::new("other");
    e.write("installed", &[GL610]);
    e.write("remote", &[&format!("{GL610} c1")]);
    e.instance("com.valvesoftware.Steam", me(), &format!("{GL610}-1"));
    let o = e.run();
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(e.has_line("install.log", &format!("deploy:{GL610}")));
}

#[test]
fn only_the_running_drivers_extensions_are_refreshed() {
    let e = Env::new("onlyrunning");
    e.write("installed", &[GL610, GL615]);
    e.stage("615.71.09", "abc123");
    e.write("remote", &[&format!("{GL615} c1")]);
    let o = e.run();
    assert_eq!(o.code, 0, "{}", o.all());
    assert_eq!(e.read("install.log"), "");
}

#[test]
fn a_refresh_that_cannot_reach_flathub_is_not_a_failure() {
    let mut e = Env::new("offlinerefresh");
    e.write("installed", &[GL610]);
    e.write("remote", &[&format!("{GL610} c1")]);
    e.set("FLATPAK_OFFLINE", "1");
    let o = e.run();
    assert_eq!(o.code, 0, "{}", o.all());
    assert_eq!(e.read("install.log"), "");
}

#[test]
fn regression_a_build_downloaded_under_a_running_app_goes_in_at_the_next_boot_before_the_network() {
    // cherenkov 2026-11-09: deployed 79a0490e, flathub and the local repo
    // 6f68c3e6, downloaded by an earlier run while Steam held it.
    let mut e = Env::new("bootdeploy");
    e.write("installed", &[GL610]);
    e.write("commits", &[&format!("{GL610} 79a0490e")]);
    e.write("pulled", &[&format!("{GL610} 6f68c3e6")]);
    e.set("FLATPAK_OFFLINE", "1");
    let o = e.run();
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(o.stdout.contains(&format!("updated {GL610} to flathub's newer build")), "{}", o.all());
    assert_eq!(e.cat("install.log"), format!("deploy:{GL610}"));
    assert_eq!(e.active_commit(GL610), "6f68c3e6");
}

#[test]
fn offline_a_downloaded_build_still_waits_while_a_running_app_holds_the_extension() {
    let mut e = Env::new("offlineheld");
    e.write("installed", &[GL610]);
    e.write("pulled", &[&format!("{GL610} 6f68c3e6")]);
    e.instance("com.valvesoftware.Steam", me(), GL610);
    e.set("FLATPAK_OFFLINE", "1");
    let o = e.run();
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(o.stdout.contains("GL.nvidia-610-57-04 downloaded; Steam use the current one"), "{}", o.all());
    assert_eq!(e.read("install.log"), "");
}

#[test]
fn offline_nothing_is_deployed_when_the_downloaded_build_is_the_one_in_use() {
    let mut e = Env::new("offlinesame");
    e.write("installed", &[GL610]);
    e.write("commits", &[&format!("{GL610} 6f68c3e6")]);
    e.write("pulled", &[&format!("{GL610} 6f68c3e6")]);
    e.set("FLATPAK_OFFLINE", "1");
    let o = e.run();
    assert_eq!(o.code, 0, "{}", o.all());
    assert_eq!(e.read("install.log"), "");
}

#[test]
fn online_a_build_already_downloaded_is_deployed_without_downloading_it_again() {
    let e = Env::new("onlinepulled");
    e.write("installed", &[GL610]);
    e.write("remote", &[&format!("{GL610} c1")]);
    e.write("pulled", &[&format!("{GL610} c1")]);
    let o = e.run();
    assert_eq!(o.code, 0, "{}", o.all());
    assert_eq!(e.cat("install.log"), format!("deploy:{GL610}"));
}

#[test]
fn online_flathubs_build_is_fetched_when_the_local_repo_holds_an_older_download() {
    let e = Env::new("onlineolder");
    e.write("installed", &[GL610]);
    e.write("remote", &[&format!("{GL610} c2")]);
    e.write("pulled", &[&format!("{GL610} c1")]);
    let o = e.run();
    assert_eq!(o.code, 0, "{}", o.all());
    assert_eq!(e.active_commit(GL610), "c2");
}

#[test]
fn an_app_that_starts_while_the_extension_is_replaced_is_named_in_the_journal() {
    let mut e = Env::new("racer");
    e.write("installed", &[GL610]);
    e.write("pulled", &[&format!("{GL610} c1")]);
    e.set("FLATPAK_OFFLINE", "1");
    let dir = e.path("run/1000/.flatpak/9").display().to_string();
    e.set(
        "FLATPAK_DEPLOY_HOOK",
        &format!(
            "mkdir -p '{dir}' && printf '[Application]\\nname=com.valvesoftware.Steam\\n\\n[Instance]\\nruntime-extensions={GL610}=c0\\n' > '{dir}/info' && printf '%s' {} > '{dir}/pid'",
            me()
        ),
    );
    let o = e.run();
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(e.has_line("install.log", &format!("deploy:{GL610}")));
    assert!(
        o.stderr.contains(&format!(
            "gl-nvidia: Steam started while {GL610} was replaced; restart it if its games fall back to the iGPU\n"
        )),
        "{}",
        o.all()
    );
}

#[test]
fn a_removed_extension_loses_its_mask() {
    let e = Env::new("unmask");
    e.write("installed", &[GL595, GL610]);
    e.write("masks", &[GL595]);
    let o = e.run();
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(!e.has_line("masks", GL595));
    assert!(e.has_line("masks", GL610));
}

#[test]
fn an_extension_masked_and_removed_in_the_same_run_leaves_no_mask_behind() {
    // A host from before the masks: the run masks the stale extension first
    // and removes it after, and the mask it made goes with it.
    let e = Env::new("maskremove");
    e.write("installed", &[GL595, GL610]);
    let o = e.run();
    assert_eq!(o.code, 0, "{}", o.all());
    assert_eq!(e.cat("masks"), GL610);
}

#[test]
fn with_no_nvidia_module_loaded_the_staged_drivers_extension_is_still_fetched() {
    let e = Env::new("nomodule");
    std::fs::remove_file(e.path("nvidia-version")).unwrap();
    e.stage("615.71.09", "abc123");
    let o = e.run();
    assert_eq!(o.code, 0, "{}", o.all());
    assert_eq!(e.cat("install.log"), GL615);
}

#[test]
fn with_no_driver_version_known_at_all_no_extension_is_removed() {
    let e = Env::new("noversion");
    std::fs::remove_file(e.path("nvidia-version")).unwrap();
    e.write("installed", &[GL610, GL32_610]);
    let o = e.run();
    assert_eq!(o.code, 0, "{}", o.all());
    assert_eq!(o.stdout, "gl-nvidia: no NVIDIA driver version to match, running or staged; nothing to do\n");
    assert_eq!(e.read("install.log"), "");
    assert_eq!(e.read("installed").lines().count(), 2);
}

#[test]
fn a_newer_build_that_could_not_be_downloaded_is_not_deployed() {
    let mut e = Env::new("pullfail");
    e.write("installed", &[GL610]);
    e.write("remote", &[&format!("{GL610} c1")]);
    e.set("FLATPAK_PULL_FAIL", "1");
    let o = e.run();
    assert_eq!(o.code, 0, "{}", o.all());
    assert_eq!(e.read("install.log"), "");
    // on stdout, as the original has it
    assert!(o.stdout.contains(&format!("gl-nvidia: could not download the newer {GL610}; the next run tries again\n")));
}

#[test]
fn a_missing_flathub_remote_is_not_a_failure_since_retrying_cannot_add_one() {
    let mut e = Env::new("noremote");
    e.set("FLATPAK_REMOTES", "fedora");
    let o = e.run();
    assert_eq!(o.code, 0, "{}", o.all());
    assert_eq!(e.read("install.log"), "");
    assert_eq!(o.stdout, format!("gl-nvidia: no flathub remote configured; cannot fetch {GL610}\n"));
}

#[test]
fn a_real_install_failure_puts_flatpaks_own_error_in_the_journal() {
    let mut e = Env::new("ownerror");
    e.set("FLATPAK_OFFLINE", "1");
    let o = e.run();
    assert_eq!(o.code, 1, "{}", o.all());
    assert_eq!(
        o.stderr,
        format!(
            "error: Could not resolve host: dl.flathub.org\ngl-nvidia: could not install {GL610}; will retry\n"
        )
    );
}

#[test]
fn a_run_that_installs_the_staged_drivers_extension_still_refreshes_the_running_ones() {
    let e = Env::new("installrefresh");
    e.write("installed", &[GL610]);
    e.write("remote", &[&format!("{GL610} c1")]);
    e.stage("615.71.09", "abc123");
    let o = e.run();
    assert_eq!(o.code, 0, "{}", o.all());
    assert_eq!(e.cat("install.log"), format!("{GL615}\npull:{GL610}\ndeploy:{GL610}"));
}

#[test]
fn a_run_that_installs_the_staged_drivers_extension_also_removes_stale_ones() {
    let e = Env::new("installprune");
    e.write("installed", &[GL595, GL610]);
    e.stage("615.71.09", "abc123");
    let o = e.run();
    assert_eq!(o.code, 0, "{}", o.all());
    assert_eq!(e.cat("install.log"), format!("{GL615}\n-{GL595}"));
}

#[test]
fn steams_32_bit_half_holds_gl32_back_too_mounted_as_an_app_extension() {
    let mut e = Env::new("gl32held");
    e.write("installed", &[COMPAT, GL610, GL32_610]);
    e.write("remote", &[&format!("{GL32_610} c1")]);
    e.instance("com.valvesoftware.Steam", me(), GL32_610);
    let o = e.run();
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(o.stdout.contains("GL32.nvidia-610-57-04 downloaded; Steam use the current one"), "{}", o.all());
    assert_eq!(e.cat("install.log"), format!("pull:{GL32_610}"));
}

// Beyond the bats file: what the bats stand-in cannot see, because it
// ignores every flag and does not record LC_ALL.

#[test]
fn every_flatpak_call_has_the_originals_arguments_and_locale() {
    let e = Env::new("argv");
    e.write("installed", &[GL595, GL610]);
    e.write("remote", &[&format!("{GL610} c1")]);
    e.stage("615.71.09", "abc123");
    let o = e.run();
    assert_eq!(o.code, 0, "{}", o.all());
    let want = [
        "unset|list --system --runtime --columns=application".to_string(),
        "unset|mask --system".into(),
        format!("unset|mask --system {GL595}"),
        format!("unset|mask --system {GL610}"),
        "unset|remotes --system --columns=name".into(),
        format!("C|install --system --noninteractive flathub {GL615}"),
        format!("unset|mask --system {GL615}"),
        format!("unset|info --system -c {GL610}"),
        format!("C|info --system {GL610}"),
        format!("C|remote-info --system -c flathub {GL610}"),
        format!("C|install --system --noninteractive --reinstall --no-deploy flathub {GL610}"),
        format!("C|install --system --noninteractive --reinstall --no-pull flathub {GL610}"),
        format!("unset|uninstall --system --noninteractive {GL595}"),
        format!("unset|mask --system --remove {GL595}"),
    ]
    .join("\n");
    assert_eq!(e.cat("argv.log"), want);
    assert_eq!(
        o.stdout,
        format!(
            "gl-nvidia: installed {GL615}\ngl-nvidia: updated {GL610} to flathub's newer build\ngl-nvidia: removed {GL595}: no deployment runs that driver\n"
        )
    );
    assert_eq!(o.stderr, "");
}

#[test]
fn a_failing_flatpak_info_mid_refresh_ends_the_run_with_its_status_as_set_e_did() {
    let mut e = Env::new("infofail");
    e.write("installed", &[GL595, GL610]);
    e.write("remote", &[&format!("{GL610} c1")]);
    e.set("FLATPAK_INFO_FAIL", "1");
    let o = e.run();
    assert_eq!(o.code, 3, "{}", o.all());
    // nothing after it ran: no refresh, no prune
    assert_eq!(e.read("install.log"), "");
}

#[test]
fn a_mask_that_fails_is_reported_and_the_run_goes_on() {
    let mut e = Env::new("maskfail");
    e.write("installed", &[GL610]);
    e.set("FLATPAK_MASK_FAIL", "1");
    let o = e.run();
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(
        o.stderr.contains(&format!("gl-nvidia: could not mask {GL610}; an update could replace it under a running app\n")),
        "{}",
        o.all()
    );
}

#[test]
fn version_files_are_read_whitespace_free_and_manifests_that_are_not_versions_are_ignored() {
    let e = Env::new("shapes");
    // whitespace anywhere is dropped, as tr -d '[:space:]' drops it
    std::fs::write(e.path("nvidia-version"), " 610.57\x0b.04\r\n").unwrap();
    e.stage("615", "a1");
    e.stage("615.71.09-1", "a2");
    let o = e.run();
    assert_eq!(o.code, 0, "{}", o.all());
    assert_eq!(e.cat("install.log"), GL610);
}

#[test]
fn a_nameless_instance_holds_nothing_and_a_holder_is_named_once() {
    let mut e = Env::new("names");
    e.write("installed", &[GL610]);
    e.write("remote", &[&format!("{GL610} c1")]);
    e.instance("com.valvesoftware.Steam", me(), GL610);
    e.instance("com.valvesoftware.Steam", me(), GL610);
    let o = e.run();
    assert!(o.stdout.contains("downloaded; Steam use the current one"), "{}", o.all());

    let e = Env::new("nameless");
    e.write("installed", &[GL610]);
    e.write("remote", &[&format!("{GL610} c1")]);
    let d = e.path("run/1000/.flatpak/1");
    std::fs::create_dir_all(&d).unwrap();
    std::fs::write(d.join("info"), format!("[Instance]\nruntime-extensions={GL610}=c0\n")).unwrap();
    std::fs::write(d.join("pid"), me().to_string()).unwrap();
    let o = e.run();
    assert_eq!(o.code, 0, "{}", o.all());
    assert!(e.has_line("install.log", &format!("deploy:{GL610}")));
}
