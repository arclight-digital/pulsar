//! The grants, run against a stand-in flatpak that records its argv one
//! argument per line (and can exit with a status, or add a line to the
//! override it was asked to change, as the real one writes it), a manifest
//! the program reads itself, and a temp override folder (the bats cases in
//! tests/gg.bats, plus the edges it leaves out).

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_steam-grants");
const OURS: &str = "DXVK_CONFIG=dxvk.enableDescriptorHeap = False";
const STEAM: &str = "com.valvesoftware.Steam";
/// Steam's own, on every image: room for a game's thread-local storage
const TLS: &str = "GLIBC_TUNABLES=glibc.rtld.optional_static_tls=16384";
const FAUGUS: &str = "io.github.Faugus.faugus-launcher";

const FLATPAK: &str = "#!/bin/sh\n\
    printf '%s\\n' \"$@\" >> \"$FLATPAK_LOG\"\n\
    if [ -n \"$FLATPAK_WRITES\" ]; then for a; do app=$a; done; \
    mkdir -p \"$PULSAR_FLATPAK_OVERRIDES\"; printf '%s\\n' \"$FLATPAK_WRITES\" >> \"$PULSAR_FLATPAK_OVERRIDES/$app\"; fi\n\
    [ -z \"$FLATPAK_KILL\" ] || kill -\"$FLATPAK_KILL\" $$\n\
    exit \"${FLATPAK_EXIT:-0}\"\n";

struct Env {
    dir: PathBuf,
}

/// A program file is written with no command of these tests starting: a
/// command forked while the file is open for writing keeps it open until
/// its exec, and running the file meanwhile is "Text file busy".
static PROGRAMS: std::sync::RwLock<()> = std::sync::RwLock::new(());

fn program(p: &Path, body: &[u8]) {
    let _w = PROGRAMS.write().unwrap_or_else(|e| e.into_inner());
    std::fs::write(p, body).unwrap();
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

impl Env {
    fn new(name: &str) -> Env {
        let dir = std::env::temp_dir().join(format!("steam-grants-tests.{}.{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("stub")).unwrap();
        std::fs::create_dir_all(dir.join("overrides")).unwrap();
        for (name, body) in [("flatpak", FLATPAK)] {
            program(&dir.join("stub").join(name), body.as_bytes());
        }
        Env { dir }
    }

    /// The manifest of an image of this variant.
    fn manifest(&self, image: &str, variant: &str) {
        std::fs::write(self.manifest_path(), format!("{{\"image\": \"pulsar-{image}\", \"variant\": \"{variant}\"}}\n")).unwrap();
    }

    fn manifest_path(&self) -> PathBuf {
        self.dir.join("manifest.json")
    }

    fn overrides(&self) -> PathBuf {
        self.dir.join("overrides")
    }

    fn ov(&self, app: &str) -> PathBuf {
        self.overrides().join(app)
    }

    fn write(&self, app: &str, text: &str) {
        std::fs::write(self.ov(app), text).unwrap();
    }

    fn read(&self, app: &str) -> String {
        std::fs::read_to_string(self.ov(app)).unwrap()
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.dir.join("flatpak.log")).unwrap_or_default()
    }

    fn clear_log(&self) {
        let _ = std::fs::remove_file(self.dir.join("flatpak.log"));
    }

    fn cmd(&self) -> Command {
        let mut c = Command::new(BIN);
        c.env("PATH", format!("{}:{}", self.dir.join("stub").display(), std::env::var("PATH").unwrap()))
            .env("FLATPAK_LOG", self.dir.join("flatpak.log"))
            .env("PULSAR_MANIFEST", self.manifest_path())
            .env("PULSAR_FLATPAK_OVERRIDES", self.overrides())
            .env_remove("PULSAR_FLATPAK")
            .env_remove("FLATPAK_WRITES")
            .env_remove("FLATPAK_EXIT")
            .env_remove("FLATPAK_KILL");
        c
    }

    fn run_with(&self, c: &mut Command) -> (i32, String) {
        let out = {
            let _r = PROGRAMS.read().unwrap_or_else(|e| e.into_inner());
            c.output().unwrap()
        };
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        (out.status.code().unwrap_or(-1), text)
    }

    fn run(&self) -> (i32, String) {
        self.run_with(&mut self.cmd())
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn count(log: &str, line: &str) -> usize {
    log.lines().filter(|l| *l == line).count()
}

fn mode(p: &Path) -> u32 {
    std::fs::metadata(p).unwrap().permissions().mode() & 0o7777
}

const GRANTS: &str = "override\n--system\n--filesystem=host-os:ro\n\
    --filesystem=~/.local/state/gamescale:create\n--filesystem=xdg-run/app/com.discordapp.Discord:create\n";
const STEAM_PATH: &str = "--env=PATH=/app/bin:/app/utils/bin:/usr/bin:/run/host/usr/lib/pulsar/sandbox-bin\n";
const FAUGUS_PATH: &str = "--env=PATH=/app/bin:/app/utils/bin:/usr/bin:/usr/lib/extensions/vulkan/MangoHud/bin:\
    /usr/lib/extensions/vulkan/gamescope/bin:/usr/lib/extensions/vulkan/OBSVkCapture/bin:/run/host/usr/lib/pulsar/sandbox-bin\n";

#[test]
fn merges_the_grants_into_steam_and_faugus() {
    // the vanilla image (no manifest at all), whichever this machine runs
    let e = Env::new("merge");
    let (code, out) = e.run();
    assert_eq!(code, 0, "{out}");
    assert_eq!(e.log(), format!("{GRANTS}{STEAM_PATH}--env={TLS}\n{STEAM}\n{GRANTS}{FAUGUS_PATH}{FAUGUS}\n"));
    assert_eq!(out, "", "it prints nothing of its own");
}

#[test]
fn nvidia_turns_the_descriptor_heap_off_but_not_over_another_value() {
    let e = Env::new("nvidia");
    e.manifest("nvidia", "nvidia-open");
    let (code, out) = e.run();
    assert_eq!(code, 0, "{out}");
    let env = format!("--env={OURS}");
    let log = e.log();
    assert_eq!(count(&log, &env), 2, "{log}");
    // right after PATH, before the app
    assert!(log.contains(&format!("{STEAM_PATH}{env}\n--env={TLS}\n{STEAM}\n")), "{log}");
    assert!(log.contains(&format!("{FAUGUS_PATH}{env}\n{FAUGUS}\n")), "{log}");
    // ours again on the next boot; another value stays
    e.write(STEAM, &format!("[Environment]\n{OURS}\n"));
    e.write(FAUGUS, "[Environment]\nDXVK_CONFIG=dxvk.hud = fps\n");
    e.clear_log();
    let (code, out) = e.run();
    assert_eq!(code, 0, "{out}");
    let log = e.log();
    assert_eq!(count(&log, &env), 1, "{log}");
    assert!(log.contains(&format!("{env}\n--env={TLS}\n{STEAM}\n")), "{log}");
    // and nvidia leaves ours in place
    assert_eq!(e.read(STEAM), format!("[Environment]\n{OURS}\n"));
}

#[test]
fn other_variants_are_not_nvidia() {
    // nvidia-open alone counts, compared whole
    for v in ["nvidia", "vanilla", "nvidia-open-x", ""] {
        let e = Env::new(&format!("variant-{v}"));
        e.manifest("x", v);
        let (code, out) = e.run();
        assert_eq!(code, 0, "{out}");
        assert!(!e.log().contains("DXVK_CONFIG"), "{v}: {}", e.log());
    }
}

#[test]
fn two_dxvk_lines_are_neither_empty_nor_ours() {
    let e = Env::new("two-lines");
    e.manifest("nvidia", "nvidia-open");
    let two = format!("[Environment]\n{OURS}\n{OURS}\n");
    e.write(STEAM, &two);
    let (code, out) = e.run();
    assert_eq!(code, 0, "{out}");
    assert_eq!(count(&e.log(), &format!("--env={OURS}")), 1, "Faugus only: {}", e.log());
    // nor are they taken out elsewhere
    e.manifest("vanilla", "vanilla");
    let (code, out) = e.run();
    assert_eq!(code, 0, "{out}");
    assert_eq!(e.read(STEAM), two);
}

#[test]
fn elsewhere_it_takes_its_own_dxvk_config_out_and_only_its_own() {
    let e = Env::new("vanilla-drop");
    e.manifest("vanilla", "vanilla");
    e.write(STEAM, &format!("[Context]\nfilesystems=host-os:ro;\n\n[Environment]\n{OURS}\nPATH=/a\n"));
    std::fs::set_permissions(e.ov(STEAM), std::fs::Permissions::from_mode(0o640)).unwrap();
    e.write(FAUGUS, "[Environment]\nDXVK_CONFIG=dxvk.hud = fps\n");
    let (code, out) = e.run();
    assert_eq!(code, 0, "{out}");
    assert!(!e.log().contains("DXVK_CONFIG"), "{}", e.log());
    assert_eq!(e.read(STEAM), "[Context]\nfilesystems=host-os:ro;\n\n[Environment]\nPATH=/a\n");
    assert_eq!(mode(&e.ov(STEAM)), 0o640);
    assert_eq!(e.read(FAUGUS), "[Environment]\nDXVK_CONFIG=dxvk.hud = fps\n");
    // an unreadable manifest is the same, and the grant still goes ahead
    std::fs::write(e.manifest_path(), "{").unwrap();
    e.write(STEAM, &format!("[Environment]\n{OURS}\n"));
    e.clear_log();
    let (code, out) = e.run();
    assert_eq!(code, 0, "{out}");
    assert_eq!(count(&e.log(), STEAM), 1, "{}", e.log());
    assert!(!e.log().contains("DXVK_CONFIG"), "{}", e.log());
    assert_eq!(e.read(STEAM), "[Environment]\n");
}

#[test]
fn it_reads_the_manifest_itself_with_no_jq_on_path() {
    // a jq on PATH is never run: this one would say the image is vanilla
    let e = Env::new("no-jq");
    e.manifest("nvidia", "nvidia-open");
    let jq = e.dir.join("stub/jq");
    program(&jq, b"#!/bin/sh\necho vanilla\n");
    let (code, out) = e.run_with(e.cmd().env("PATH", e.dir.join("stub")));
    assert_eq!(code, 0, "{out}");
    assert_eq!(count(&e.log(), &format!("--env={OURS}")), 2, "{}", e.log());
    // and a manifest that is not JSON, or not there, is not nvidia
    for bad in ["{\"variant\": \"nvidia-open\"", ""] {
        std::fs::write(e.manifest_path(), bad).unwrap();
        e.clear_log();
        let (code, out) = e.run();
        assert_eq!(code, 0, "{out}");
        assert!(!e.log().contains("DXVK_CONFIG"), "{}", e.log());
    }
    std::fs::remove_file(e.manifest_path()).unwrap();
    e.clear_log();
    let (code, out) = e.run();
    assert_eq!(code, 0, "{out}");
    assert!(!e.log().contains("DXVK_CONFIG"), "{}", e.log());
}

#[test]
fn what_flatpak_writes_is_read_after_it_runs() {
    // the lines come out of the override as flatpak leaves it
    let e = Env::new("after");
    e.manifest("vanilla", "vanilla");
    let (code, out) = e.run_with(e.cmd().env("FLATPAK_WRITES", "org.freedesktop.Flatpak=talk"));
    assert_eq!(code, 0, "{out}");
    assert_eq!(e.read(STEAM), "");
    assert_eq!(e.read(FAUGUS), "");
    let (code, out) = e.run_with(e.cmd().env("FLATPAK_WRITES", OURS));
    assert_eq!(code, 0, "{out}");
    assert_eq!(e.read(STEAM), "");
}

#[test]
fn takes_the_old_flatpak_grant_out_and_nothing_else() {
    let e = Env::new("talk");
    e.manifest("vanilla", "vanilla");
    e.write(STEAM, "[Context]\nfilesystems=host-os:ro;\n\n[Session Bus Policy]\norg.freedesktop.Flatpak=talk\norg.example.Other=talk\n");
    std::fs::set_permissions(e.ov(STEAM), std::fs::Permissions::from_mode(0o644)).unwrap();
    e.write(FAUGUS, "[Session Bus Policy]\norg.freedesktop.Flatpak=none\n");
    std::fs::set_permissions(e.ov(FAUGUS), std::fs::Permissions::from_mode(0o600)).unwrap();
    let (code, out) = e.run();
    assert_eq!(code, 0, "{out}");
    assert_eq!(e.read(STEAM), "[Context]\nfilesystems=host-os:ro;\n\n[Session Bus Policy]\norg.example.Other=talk\n");
    assert_eq!(mode(&e.ov(STEAM)), 0o644);
    // someone's explicit denial is theirs
    assert_eq!(e.read(FAUGUS), "[Session Bus Policy]\norg.freedesktop.Flatpak=none\n");
    assert_eq!(mode(&e.ov(FAUGUS)), 0o600);
    assert!(!e.log().contains("--talk-name"), "{}", e.log());
    assert!(!e.log().contains("--no-talk-name"), "{}", e.log());
    // no temporary copies left beside them
    let left: Vec<_> = std::fs::read_dir(e.overrides()).unwrap().map(|d| d.unwrap().file_name()).collect();
    assert_eq!(left.len(), 2, "{left:?}");
}

#[test]
fn a_last_line_without_a_newline_gets_one_as_grep_writes_it() {
    let e = Env::new("newline");
    e.write(STEAM, "[Session Bus Policy]\norg.freedesktop.Flatpak=talk\nPATH=/a");
    let (code, out) = e.run();
    assert_eq!(code, 0, "{out}");
    assert_eq!(e.read(STEAM), "[Session Bus Policy]\nPATH=/a\n");
    // a blank first line is a line too
    e.write(STEAM, "\norg.freedesktop.Flatpak=talk\n\nx");
    let (code, out) = e.run();
    assert_eq!(code, 0, "{out}");
    assert_eq!(e.read(STEAM), "\n\nx\n");
    // and a whole-line match only: the grant with more on its line stays
    e.write(STEAM, "org.freedesktop.Flatpak=talk \n org.freedesktop.Flatpak=talk\norg.freedesktop.Flatpak=talk");
    let (code, out) = e.run();
    assert_eq!(code, 0, "{out}");
    assert_eq!(e.read(STEAM), "org.freedesktop.Flatpak=talk \n org.freedesktop.Flatpak=talk\n");
}

#[test]
fn a_missing_overrides_folder_is_fine() {
    let e = Env::new("no-dir");
    std::fs::remove_dir(e.overrides()).unwrap();
    let (code, out) = e.run();
    assert_eq!(code, 0, "{out}");
    assert_eq!(count(&e.log(), STEAM), 1);
    assert_eq!(count(&e.log(), FAUGUS), 1);
    assert!(!e.overrides().exists());
}

#[test]
fn a_failed_grant_fails_the_unit_with_flatpaks_status() {
    let e = Env::new("fail");
    e.write(STEAM, "org.freedesktop.Flatpak=talk\n");
    let (code, out) = e.run_with(e.cmd().env("FLATPAK_EXIT", "3"));
    assert_eq!(code, 3, "{out}");
    // stopped at Steam: Faugus not tried, the override not touched
    assert_eq!(count(&e.log(), STEAM), 1, "{}", e.log());
    assert_eq!(count(&e.log(), FAUGUS), 0, "{}", e.log());
    assert_eq!(e.read(STEAM), "org.freedesktop.Flatpak=talk\n");
}

#[test]
fn a_flatpak_killed_by_a_signal_is_128_plus_it() {
    let e = Env::new("signal");
    let (code, out) = e.run_with(e.cmd().env("FLATPAK_KILL", "TERM"));
    assert_eq!(code, 143, "{out}");
    assert_eq!(count(&e.log(), FAUGUS), 0);
}

#[test]
fn no_flatpak_is_127_and_pulsar_flatpak_names_another() {
    let e = Env::new("no-flatpak");
    let (code, out) = e.run_with(e.cmd().env("PULSAR_FLATPAK", e.dir.join("nowhere")));
    assert_eq!(code, 127, "{out}");
    let (code, out) = e.run_with(e.cmd().env("PULSAR_FLATPAK", "flatpak-not-here"));
    assert_eq!(code, 127, "{out}");
    assert!(out.contains("flatpak-not-here: command not found"), "{out}");
    // a named one runs; an empty one is the default, as ${VAR:-default} is
    let named = e.dir.join("named-flatpak");
    program(&named, &std::fs::read(e.dir.join("stub/flatpak")).unwrap());
    let (code, out) = e.run_with(e.cmd().env("PULSAR_FLATPAK", &named));
    assert_eq!(code, 0, "{out}");
    let (code, out) = e.run_with(e.cmd().env("PULSAR_FLATPAK", ""));
    assert_eq!(code, 0, "{out}");
    assert_eq!(count(&e.log(), STEAM), 2);
}

#[test]
fn a_drop_line_that_fails_ends_the_run_with_exit_1_before_faugus() {
    // drop_line's steps (the copy, its mode, the move) each stop the run with
    // status 1, before Faugus is granted. The temporary copy is made beside
    // the override as <file>.XXXXXX; an override path that fits
    // in PATH_MAX (4096 with its NUL) while that name does not makes the
    // create fail for root as well as for anyone else, and the tests run as
    // root in the image build.
    let e = Env::new("drop-fails");
    let mut ov = e.dir.join("deep");
    let want = 4092 - 1 - STEAM.len();
    while ov.as_os_str().len() < want {
        let n = (want - ov.as_os_str().len() - 1).min(200);
        assert!(n > 0, "{}", ov.display());
        ov.push("d".repeat(n));
    }
    std::fs::create_dir_all(&ov).unwrap();
    let file = ov.join(STEAM);
    assert_eq!(file.as_os_str().len(), 4092);
    let text = "[Session Bus Policy]\norg.freedesktop.Flatpak=talk\n";
    std::fs::write(&file, text).unwrap();
    // the stand-ins alone on PATH: they need nothing but the shell's builtins
    let (code, out) = e.run_with(e.cmd().env("PATH", e.dir.join("stub")).env("PULSAR_FLATPAK_OVERRIDES", &ov));
    assert_eq!(code, 1, "{out}");
    assert!(out.contains("steam-grants: could not make a copy beside "), "{out}");
    assert_eq!(count(&e.log(), STEAM), 1, "{}", e.log());
    assert_eq!(count(&e.log(), FAUGUS), 0, "{}", e.log());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
    assert_eq!(std::fs::read_dir(&ov).unwrap().count(), 1, "nothing left beside it");
}

#[test]
fn steam_gets_room_for_static_tls_but_not_over_another_value_and_faugus_none() {
    let e = Env::new("tls");
    let (code, out) = e.run();
    assert_eq!(code, 0, "{out}");
    let env = format!("--env={TLS}");
    let log = e.log();
    assert_eq!(count(&log, &env), 1, "{log}");
    assert!(log.contains(&format!("{STEAM_PATH}{env}\n{STEAM}\n")), "{log}");
    assert!(log.contains(&format!("{FAUGUS_PATH}{FAUGUS}\n")), "{log}");
    // ours again on the next boot
    e.write(STEAM, &format!("[Environment]\n{TLS}\n"));
    e.clear_log();
    let (code, out) = e.run();
    assert_eq!(code, 0, "{out}");
    assert_eq!(count(&e.log(), &env), 1, "{}", e.log());
    // someone else's stays, and so do two of them
    for theirs in ["GLIBC_TUNABLES=glibc.malloc.arena_max=2\n", &format!("{TLS}\nGLIBC_TUNABLES=glibc.malloc.arena_max=2\n")] {
        e.write(STEAM, &format!("[Environment]\n{theirs}"));
        e.clear_log();
        let (code, out) = e.run();
        assert_eq!(code, 0, "{out}");
        assert_eq!(count(&e.log(), &env), 0, "{}", e.log());
        assert_eq!(e.read(STEAM), format!("[Environment]\n{theirs}"));
    }
}
