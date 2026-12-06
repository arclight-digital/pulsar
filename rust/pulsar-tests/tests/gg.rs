// Ported from tests/gg.bats.
// Tests for gg and ggm, the Steam launch options, and for the part of
// `pulsar setup gamescale` that puts them in ~/.local/bin for launchers
// other than Steam, and for the image grant that makes Steam need none.
//
// gg and ggm are rust/gg, static binaries at /usr/bin/gg and ggm, run from
// PULSAR_GG and PULSAR_GGM (rust/target/x86_64-unknown-linux-gnu/release/gg
// and ggm once built, or the image's /usr/bin ones). Without them their
// cases skip: check's container has no Rust binaries. The crate's own tests
// (rust/gg/tests) run in every build. The setup cases only copy gg and ggm
// around, so without the programs they copy stand-in files.
//
// Two things are pinned.
//
// 1. Flag forwarding. gg exists because `gamescale gamemoderun %command%`
//    hands a leading -x to gamemoderun, which tries to execute it and the game
//    never starts. So every case here asserts the exact argv gamescale
//    receives, one argument per line, so a split or merged argument shows.
//
// 2. The setup never clobbers. ~/.local/bin/gg may be someone's own script;
//    it was, on the machine these came from. A file that is not provably ours
//    must come out of setup byte-identical.
//
// PULSAR_CLI: the CLI, a build of rust/pulsar-cli; there is no other (its
// bash went in 2026-12), so without one every case fails.

#[path = "common/slice6.rs"]
mod slice6;
use slice6::*;
use std::path::{Path, PathBuf};
use std::process::Command;

struct Env {
    t: TmpDir,
    gg_dir: PathBuf,
    pulsar: PathBuf,
    bin: PathBuf,
    argv_log: PathBuf,
    fd9_log: PathBuf,
    path: String,
    // setup_env
    home: PathBuf,
    wrappers: PathBuf,
    installer_log: PathBuf,
    installer: PathBuf,
    lb: PathBuf,
    // steam_env
    flatpak_log: PathBuf,
    gamescale_system: PathBuf,
    ov: PathBuf,
    runtime: PathBuf,
    steam: bool,
}

fn setup() -> Env {
    let t = TmpDir::new();
    // gg_dir: the gg and ggm this run tests, as the image's /usr/bin has them
    let gg_dir = t.join("wrappers");
    std::fs::create_dir_all(&gg_dir).expect("wrappers");
    for (w, v) in [("gg", "PULSAR_GG"), ("ggm", "PULSAR_GGM")] {
        match var(v) {
            Some(p) => {
                std::fs::copy(&p, gg_dir.join(w)).expect("copy the program");
            }
            None => write(&gg_dir.join(w), &format!("#!/bin/sh\n# a stand-in {w}\nexit 99\n")),
        }
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(gg_dir.join(w), std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }
    let pulsar = PathBuf::from(var("PULSAR_CLI").expect(
        "gg.bats runs the CLI: PULSAR_CLI=<a build of rust/pulsar-cli> (scripts/release-programs builds one)",
    ));
    let bin = t.join("bin");
    std::fs::create_dir_all(&bin).expect("bin");
    for f in ["gg", "ggm"] {
        std::fs::copy(gg_dir.join(f), bin.join(f)).expect("copy");
    }
    // gamescale records its argv, and whether it has an FD 9, and stops;
    // gamemoderun never runs, because gamescale is what would exec it.
    write_exec(
        &bin.join("gamescale"),
        "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"$ARGV_LOG\"\nif [ -e /proc/self/fd/9 ]; then echo open > \"$FD9_LOG\"; fi\n",
    );
    let tools = t.join("tools");
    links(&tools, HARMLESS);
    let home = t.join("home");
    std::fs::create_dir_all(&home).expect("home");
    Env {
        argv_log: t.join("argv"),
        fd9_log: t.join("fd9"),
        path: format!("{}:{}", bin.display(), tools.display()),
        lb: home.join(".local/bin"),
        wrappers: t.join("image"),
        installer_log: t.join("installer"),
        installer: t.join("install.sh"),
        flatpak_log: t.join("flatpak"),
        gamescale_system: t.join("image/gamescale"),
        ov: home.join(".local/share/flatpak/overrides/com.valvesoftware.Steam"),
        runtime: t.join("run"),
        home,
        steam: false,
        gg_dir,
        pulsar,
        bin,
        t,
    }
}

impl Env {
    fn cmd(&self, prog: &Path) -> Command {
        let mut c = clean(prog, &self.path, &self.home);
        c.env("ARGV_LOG", &self.argv_log).env("FD9_LOG", &self.fd9_log);
        c
    }
    fn gg(&self, prog: &str, args: &[&str]) -> Out {
        run(self.cmd(Path::new(prog)).args(args))
    }
    // The argv gamescale should have received, one argument per line.
    fn expect_argv(&self, want: &[&str]) {
        let want: String = want.iter().map(|a| format!("{a}\n")).collect();
        let got = read(&self.argv_log);
        assert_eq!(got, want, "gamescale argv");
    }
    fn pulsar_cmd(&self, vars: &[(&str, &str)], args: &[&str]) -> Command {
        let mut c = self.cmd(&self.pulsar);
        c.env("PULSAR_LAUNCH_WRAPPERS", &self.wrappers).env("INSTALLER_LOG", &self.installer_log).env(
            "PULSAR_GAMESCALE_INSTALLER",
            &self.installer,
        );
        if self.steam {
            c.env("FLATPAK_LOG", &self.flatpak_log)
                .env("PULSAR_GAMESCALE_SYSTEM", &self.gamescale_system)
                .env("XDG_RUNTIME_DIR", &self.runtime);
        }
        for (k, v) in vars {
            c.env(k, v);
        }
        c.args(args);
        c
    }
    fn pulsar(&self, args: &[&str]) -> Out {
        run(&mut self.pulsar_cmd(&[], args))
    }
    fn pulsar_with(&self, vars: &[(&str, &str)], args: &[&str]) -> Out {
        run(&mut self.pulsar_cmd(vars, args))
    }
    fn lb(&self, f: &str) -> PathBuf {
        self.lb.join(f)
    }
    fn image_gg(&self, f: &str) -> PathBuf {
        self.gg_dir.join(f)
    }
}

// ---------------------------------------------------------------------------
// gg and ggm: flag forwarding
// ---------------------------------------------------------------------------

/// A case that runs gg or ggm needs the programs: false, with the skip
/// said, without them.
fn wrappers() -> bool {
    if var("PULSAR_GG").is_none() || var("PULSAR_GGM").is_none() {
        skip("needs the programs: PULSAR_GG and PULSAR_GGM=<the built gg and ggm>");
        return false;
    }
    true
}

#[test]
fn gg_a_bare_command_path_goes_to_gamemoderun_untouched() {
    if !wrappers() {
        return;
    }
    let e = setup();
    let o = e.gg("gg", &["/home/u/Steam Library/game.x86_64", "--fullscreen"]);
    assert_eq!(o.status, 0, "{}", o.output);
    e.expect_argv(&["gamemoderun", "/home/u/Steam Library/game.x86_64", "--fullscreen"]);
}

#[test]
fn gg_a_real_steam_command_is_not_mistaken_for_flags() {
    if !wrappers() {
        return;
    }
    let e = setup();
    let a = [
        "/home/u/.steam/steam/ubuntu12_32/steam-launch-wrapper",
        "--",
        "/home/u/.steam/steam/ubuntu12_32/reaper",
        "SteamLaunch",
        "AppId=1091500",
        "--",
        "/home/u/Proton - Experimental/proton",
        "waitforexitandrun",
        "/games/Cyberpunk 2077/bin/x64/Cyberpunk2077.exe",
        "-skipStartScreen",
    ];
    let o = e.gg("gg", &a);
    assert_eq!(o.status, 0, "{}", o.output);
    let mut want = vec!["gamemoderun"];
    want.extend_from_slice(&a);
    e.expect_argv(&want);
}

#[test]
fn gg_x_goes_to_gamescale_not_gamemoderun() {
    if !wrappers() {
        return;
    }
    let e = setup();
    let o = e.gg("gg", &["-x", "/games/game"]);
    assert_eq!(o.status, 0, "{}", o.output);
    e.expect_argv(&["-x", "gamemoderun", "/games/game"]);
}

#[test]
fn gg_combined_short_flags_go_through_as_one() {
    if !wrappers() {
        return;
    }
    let e = setup();
    let o = e.gg("gg", &["-wn", "/games/game"]);
    assert_eq!(o.status, 0, "{}", o.output);
    e.expect_argv(&["-wn", "gamemoderun", "/games/game"]);
}

#[test]
fn gg_a_combined_flag_ending_in_s_or_e_takes_the_next_word_as_its_value_one_with_the_value_attached_doesn_t() {
    if !wrappers() {
        return;
    }
    let e = setup();
    let o = e.gg("gg", &["-fs", "1.5", "/games/game"]);
    assert_eq!(o.status, 0, "{}", o.output);
    e.expect_argv(&["-fs", "1.5", "gamemoderun", "/games/game"]);
    e.gg("gg", &["-we", "FOO=1", "/games/game"]);
    e.expect_argv(&["-we", "FOO=1", "gamemoderun", "/games/game"]);
    e.gg("gg", &["-fs1.5", "/games/game"]);
    e.expect_argv(&["-fs1.5", "gamemoderun", "/games/game"]);
    e.gg("gg", &["-se1", "/games/game"]);
    e.expect_argv(&["-se1", "gamemoderun", "/games/game"]);
}

#[test]
fn gg_s_takes_its_value_with_it() {
    if !wrappers() {
        return;
    }
    let e = setup();
    let o = e.gg("gg", &["-s", "1.0", "/games/game"]);
    assert_eq!(o.status, 0, "{}", o.output);
    e.expect_argv(&["-s", "1.0", "gamemoderun", "/games/game"]);
}

#[test]
fn gg_e_takes_its_value_with_it_and_all() {
    if !wrappers() {
        return;
    }
    let e = setup();
    let o = e.gg("gg", &["-e", "PROTON_ENABLE_WAYLAND=1", "/games/game"]);
    assert_eq!(o.status, 0, "{}", o.output);
    e.expect_argv(&["-e", "PROTON_ENABLE_WAYLAND=1", "gamemoderun", "/games/game"]);
}

#[test]
fn gg_the_long_forms_take_values_too_mixed_with_bare_flags() {
    if !wrappers() {
        return;
    }
    let e = setup();
    let o = e.gg("gg", &["--scale", "1.25", "-x", "--env", "DXVK_HUD=fps", "/games/game"]);
    assert_eq!(o.status, 0, "{}", o.output);
    e.expect_argv(&["--scale", "1.25", "-x", "--env", "DXVK_HUD=fps", "gamemoderun", "/games/game"]);
}

#[test]
fn gg_ends_gamescale_s_flags_and_is_not_passed_on() {
    if !wrappers() {
        return;
    }
    let e = setup();
    let o = e.gg("gg", &["-x", "--", "-game-that-starts-with-a-dash"]);
    assert_eq!(o.status, 0, "{}", o.output);
    e.expect_argv(&["-x", "gamemoderun", "-game-that-starts-with-a-dash"]);
}

#[test]
fn gg_flags_after_the_command_belong_to_the_game() {
    if !wrappers() {
        return;
    }
    let e = setup();
    let o = e.gg("gg", &["/games/game", "-x", "-s", "2"]);
    assert_eq!(o.status, 0, "{}", o.output);
    e.expect_argv(&["gamemoderun", "/games/game", "-x", "-s", "2"]);
}

#[test]
fn gg_a_value_flag_with_nothing_after_it_ends_the_flags_instead_of_hanging() {
    // `shift 2` with one argument left fails and shifts nothing, so without
    // the count check the parser spins on -s forever and nothing ever starts.
    if !wrappers() {
        return;
    }
    let e = setup();
    let o = run_timeout(e.cmd(Path::new("gg")).arg("-s"), 10);
    assert_eq!(o.status, 0, "{}", o.output);
    e.expect_argv(&["gamemoderun", "-s"]);
}

#[test]
fn ggm_is_gg_with_the_mangohud_flag() {
    if !wrappers() {
        return;
    }
    let e = setup();
    let o = e.gg("ggm", &["/games/game"]);
    assert_eq!(o.status, 0, "{}", o.output);
    e.expect_argv(&["-m", "gamemoderun", "/games/game"]);
}

#[test]
fn ggm_its_own_flags_follow_m_to_gamescale() {
    if !wrappers() {
        return;
    }
    let e = setup();
    let o = e.gg("ggm", &["-x", "-e", "K=V", "/games/game"]);
    assert_eq!(o.status, 0, "{}", o.output);
    e.expect_argv(&["-m", "-x", "-e", "K=V", "gamemoderun", "/games/game"]);
}

#[test]
fn gg_fd_9_gamescale_s_restore_lock_reaches_gamescale_through_gg_and_ggm() {
    if !wrappers() {
        return;
    }
    let e = setup();
    let lock = e.t.join("lock");
    for prog in ["gg", "ggm"] {
        let _ = std::fs::remove_file(&e.fd9_log);
        // run gg /games/game 9>"${BATS_TEST_TMPDIR}/lock"
        let f = std::fs::File::create(&lock).expect("the lock");
        let mut c = e.cmd(Path::new(prog));
        c.arg("/games/game");
        {
            use std::os::fd::AsRawFd;
            use std::os::unix::process::CommandExt;
            let fd = f.as_raw_fd();
            unsafe {
                c.pre_exec(move || {
                    // the file may already be fd 9 (the cases run at once and
                    // share the numbers), and dup2 onto itself leaves its
                    // close-on-exec flag set: clear it, as bash's 9> does
                    if fd == 9 {
                        let flags = libc::fcntl(9, libc::F_GETFD);
                        if flags < 0 || libc::fcntl(9, libc::F_SETFD, flags & !libc::FD_CLOEXEC) < 0 {
                            return Err(std::io::Error::last_os_error());
                        }
                    } else if libc::dup2(fd, 9) < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
        }
        let o = run(&mut c);
        drop(f);
        assert_eq!(o.status, 0, "{prog}: {}", o.output);
        assert_eq!(read(&e.fd9_log).trim_end_matches('\n'), "open", "{prog}");
    }
}

// Flatpak Steam and Faugus run gg inside their own runtime, whose glibc is
// older than the image's: a gg linked against the image's glibc would not
// start there. Runs ggm and gg in a throwaway container of Debian 11, glibc
// 2.31 (Steam Runtime 3's base; PULSAR_GG_OLD_IMAGE names another), with the
// stand-in gamescale. A dynamic build of rust/gg needs GLIBC_2.34 and stops
// there with "version `GLIBC_2.34' not found"; Fedora 40's 2.39 would not
// tell them apart. Needs podman and that image already pulled; not a "gg:"
// case, so the gate's run of this file, which has neither, leaves it out.
#[test]
fn static_gg_and_ggm_start_under_an_older_glibc() {
    if !wrappers() {
        return;
    }
    let e = setup();
    let image = var("PULSAR_GG_OLD_IMAGE").unwrap_or_else(|| "docker.io/library/debian:bullseye-slim".into());
    // command -v podman, on the PATH the suite runs with: this case starts a
    // throwaway container, as the bats case did, and nothing else
    let podman = std::env::var_os("PATH")
        .and_then(|p| std::env::split_paths(&p).map(|d| d.join("podman")).find(|p| p.is_file()));
    let Some(podman) = podman else {
        skip("needs podman");
        return;
    };
    let exists = run(Command::new(&podman).args(["image", "exists", &image]));
    if exists.status != 0 {
        skip(&format!("needs {image} pulled"));
        return;
    }
    let o = run(Command::new(&podman)
        .args(["run", "--rm", "--network", "none", "--ulimit", "core=0", "--security-opt", "label=disable"])
        .arg("-v")
        .arg(format!("{}:/t:ro", e.bin.display()))
        .args(["-e", "PATH=/t:/usr/bin", "-e", "ARGV_LOG=/dev/stdout", "-e", "FD9_LOG=/dev/null"])
        .args([image.as_str(), "/t/ggm", "-x", "/games/game"]));
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(o.output, "-m\n-x\ngamemoderun\n/games/game");
}

// ---------------------------------------------------------------------------
// pulsar setup gamescale: gg and ggm land beside gamescale in ~/.local/bin.
//
// Runs against a temporary HOME with a stub installer, and an `id` that says
// "not root", because the nightly runs this suite as root and the recipe
// refuses root.
// ---------------------------------------------------------------------------

fn setup_env() -> Env {
    let e = setup();
    std::fs::create_dir_all(&e.wrappers).expect("wrappers");
    for f in ["gg", "ggm"] {
        std::fs::copy(e.gg_dir.join(f), e.wrappers.join(f)).expect("copy");
    }
    write_exec(&e.installer, "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$INSTALLER_LOG\"\nexit \"${INSTALLER_EXIT:-0}\"\n");
    write_exec(&e.bin.join("id"), "#!/bin/sh\n[ \"$1\" = \"-u\" ] && { echo 1000; exit 0; }\nexec /usr/bin/id \"$@\"\n");
    e
}

fn mode(p: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).map(|m| m.permissions().mode() & 0o7777).unwrap_or(0)
}

fn line2(p: &Path) -> String {
    read(p).lines().nth(1).unwrap_or("").to_string()
}

#[test]
fn setup_gamescale_installs_gg_and_ggm_beside_gamescale() {
    let e = setup_env();
    let o = e.pulsar(&["setup", "gamescale", "--platform", "lutris"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(read(&e.installer_log).trim_end_matches('\n'), "--platform lutris");
    assert!(same_bytes(&e.image_gg("gg"), &e.lb("gg")));
    assert!(same_bytes(&e.image_gg("ggm"), &e.lb("ggm")));
    assert!(mode(&e.lb("gg")) & 0o111 != 0 && mode(&e.lb("ggm")) & 0o111 != 0);
    assert!(o.has("gg %command%"), "{}", o.output);
}

#[test]
fn setup_gamescale_someone_s_own_gg_is_left_byte_identical() {
    let e = setup_env();
    write(&e.lb("gg"), "#!/bin/sh\n# mine\nexec gamescale -x \"$@\"\n");
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(e.lb("gg"), std::fs::Permissions::from_mode(0o700)).expect("chmod");
    }
    let mine = e.t.join("mine");
    std::fs::copy(e.lb("gg"), &mine).expect("copy");
    let o = e.pulsar(&["setup", "gamescale", "--platform", "lutris"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(same_bytes(&mine, &e.lb("gg")));
    assert_eq!(mode(&e.lb("gg")), 0o700);
    assert!(o.has(&format!("left {} alone", e.lb("gg").display())), "{}", o.output);
    // and the one that was not taken still arrives
    assert!(same_bytes(&e.image_gg("ggm"), &e.lb("ggm")));
}

#[test]
fn setup_gamescale_a_symlink_named_gg_is_the_user_s_and_stays_a_symlink() {
    let e = setup_env();
    std::fs::create_dir_all(&e.lb).expect("lb");
    let elsewhere = e.t.join("elsewhere");
    std::fs::copy(e.image_gg("gg"), &elsewhere).expect("copy");
    std::os::unix::fs::symlink(&elsewhere, e.lb("gg")).expect("ln");
    let o = e.pulsar(&["setup", "gamescale", "--platform", "lutris"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(std::fs::symlink_metadata(e.lb("gg")).expect("gg").file_type().is_symlink());
    assert_eq!(std::fs::read_link(e.lb("gg")).expect("link"), elsewhere);
}

#[test]
fn setup_gamescale_an_identical_gg_is_fine_and_rerunning_changes_nothing() {
    let e = setup_env();
    std::fs::create_dir_all(&e.lb).expect("lb");
    std::fs::copy(e.image_gg("gg"), e.lb("gg")).expect("copy");
    let o = e.pulsar(&["setup", "gamescale", "--platform", "lutris"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(o.has(&format!("{} is current", e.lb("gg").display())), "{}", o.output);
    assert!(!o.has("alone"), "{}", o.output);
    let o = e.pulsar(&["setup", "gamescale", "--platform", "lutris"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(same_bytes(&e.image_gg("gg"), &e.lb("gg")));
    assert!(same_bytes(&e.image_gg("ggm"), &e.lb("ggm")));
}

fn append(p: &Path, s: &str) {
    let mut t = read(p);
    t.push_str(s);
    std::fs::write(p, t).expect("append");
}

#[test]
fn setup_gamescale_the_copy_it_installed_is_updated_when_the_image_s_changes() {
    let e = setup_env();
    let o = e.pulsar(&["setup", "gamescale", "--platform", "lutris"]);
    assert_eq!(o.status, 0, "{}", o.output);
    append(&e.wrappers.join("gg"), "# fixed upstream\n");
    let o = e.pulsar(&["setup", "gamescale", "--platform", "lutris"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(same_bytes(&e.wrappers.join("gg"), &e.lb("gg")));
}

#[test]
fn setup_gamescale_a_copy_edited_after_install_is_the_user_s_now() {
    let e = setup_env();
    let o = e.pulsar(&["setup", "gamescale", "--platform", "lutris"]);
    assert_eq!(o.status, 0, "{}", o.output);
    append(&e.lb("gg"), "# my tweak\n");
    let mine = e.t.join("mine");
    std::fs::copy(e.lb("gg"), &mine).expect("copy");
    append(&e.wrappers.join("gg"), "# fixed upstream\n");
    let o = e.pulsar(&["setup", "gamescale", "--platform", "lutris"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(same_bytes(&mine, &e.lb("gg")));
    assert!(o.has(&format!("left {} alone", e.lb("gg").display())), "{}", o.output);
}

#[test]
fn setup_gamescale_a_failed_install_puts_nothing_in_local_bin() {
    let e = setup_env();
    let o = e.pulsar_with(&[("INSTALLER_EXIT", "1")], &["setup", "gamescale", "--platform", "lutris"]);
    assert_ne!(o.status, 0, "{}", o.output);
    assert!(!e.lb("gg").exists());
    assert!(!e.lb("ggm").exists());
}

#[test]
fn setup_gamescale_dry_run_and_help_write_nothing() {
    let e = setup_env();
    let o = e.pulsar(&["setup", "gamescale", "--dry-run", "--platform", "lutris"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(o.has(&format!("would install {}", e.lb("gg").display())), "{}", o.output);
    assert!(!e.lb("gg").exists());
    let o = e.pulsar(&["setup", "gamescale", "--help"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(!e.lb("gg").exists());
    assert!(!e.home.join(".local/state").exists());
}

#[test]
fn setup_gamescale_gamescale_bindir_moves_gg_with_gamescale() {
    let e = setup_env();
    let dir = e.home.join("games/bin");
    let o = e.pulsar_with(&[("GAMESCALE_BINDIR", dir.to_str().expect("utf-8"))], &["setup", "gamescale", "--platform", "lutris"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(same_bytes(&e.image_gg("gg"), &dir.join("gg")));
    assert!(!e.lb("gg").exists());
}

#[test]
fn setup_gamescale_uninstall_removes_its_own_copies_never_the_user_s() {
    let e = setup_env();
    let o = e.pulsar(&["setup", "gamescale", "--platform", "lutris"]);
    assert_eq!(o.status, 0, "{}", o.output);
    write(&e.lb("gg"), "#!/bin/sh\n# mine\n");
    let o = e.pulsar(&["setup", "gamescale", "--uninstall"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(!e.lb("ggm").exists());
    assert_eq!(line2(&e.lb("gg")), "# mine");
    assert!(o.has(&format!("left {}", e.lb("gg").display())), "{}", o.output);
}

// ---------------------------------------------------------------------------
// Steam needs no setup: pulsar-steam-grants.service shows it the image's copies
// through host-os. What setup does for Steam is move an older home setup over.
// ---------------------------------------------------------------------------

fn steam_env() -> Env {
    let mut e = setup_env();
    write_exec(&e.bin.join("flatpak"), "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$FLATPAK_LOG\"\n");
    write(&e.gamescale_system, "#!/bin/sh\n# the image gamescale\n");
    // no Steam running unless a test says so, whatever the host's is doing
    e.steam = true;
    e
}

// The PATH the grant sets and the PATH setup migrates to must be one PATH.
// APP is steam or faugus. The grant's side is read from the program's source,
// rust/steam-grants (its crate tests pin the flatpak call that sets it): the
// format! string of <app>_path, its \-continued lines joined as Rust joins
// them, SANDBOX_BIN filled in.
fn image_path(app: &str) -> String {
    let src = read(&repo().join("rust/steam-grants/src/main.rs"));
    let bin = src
        .lines()
        .find_map(|l| l.strip_prefix("const SANDBOX_BIN: &str = \"").and_then(|r| r.strip_suffix("\";")))
        .expect("SANDBOX_BIN");
    let start = format!("let {app}_path = format!(");
    let mut text = String::new();
    let mut on = false;
    let mut done = false;
    for l in src.lines() {
        if !done && l.contains(&start) {
            on = true;
        }
        if on {
            text.push_str(l);
            text.push('\n');
            if l.contains(");") {
                on = false;
                done = true;
            }
        }
    }
    assert!(done, "no {app}_path");
    // gsub(/\\\n[ \t]*/, "")
    let mut joined = String::new();
    let mut rest = text.as_str();
    while let Some(i) = rest.find("\\\n") {
        joined.push_str(&rest[..i]);
        rest = rest[i + 2..].trim_start_matches([' ', '\t']);
    }
    joined.push_str(rest);
    let a = joined.find('"').expect("a string");
    let b = joined[a + 1..].find('"').expect("its end") + a + 1;
    joined[a + 1..b].replace("{SANDBOX_BIN}", bin)
}

#[test]
fn steam_grants_the_image_ships_gamescale_s_broker_and_starts_its_socket_in_every_session() {
    // fetched from the tag, checked against a pinned hash, installed as user units
    let step = read(&repo().join("build/pulsar-build/src/steps/gamescale.rs"));
    assert!(step.contains(r#"("tag", "systemd/gamescale-broker.socket","#));
    assert!(step.contains(r#"("tag", "systemd/gamescale-broker@.service","#));
    // the program the units run: the release's static binary, at /usr/bin
    assert!(step.contains(r#"("rel", "gamescale-x86_64","#));
    assert!(step.contains(r#"must("install", &["-m", "0755", &format!("{SRC}/gamescale-x86_64"), "/usr/bin/gamescale"])"#));
    assert!(step.contains(r#"for f in ["gamescale-broker.socket", "gamescale-broker@.service"]"#));
    assert!(step.contains(r#"format!("/usr/lib/systemd/user/{f}")"#));
    assert!(image_enables_global("gamescale-broker.socket"));
    assert!(file_has_line(
        &repo().join("system_files/usr/lib/systemd/user-preset/50-pulsar.preset"),
        "enable gamescale-broker.socket"
    ));
}

#[test]
fn steam_grants_setup_migrates_to_the_same_path_the_grant_sets() {
    let steam = image_path("steam");
    let faugus = image_path("faugus");
    assert!(steam.starts_with("/app/bin:") && steam.ends_with(":/run/host/usr/lib/pulsar/sandbox-bin"), "{steam}");
    assert!(
        faugus.starts_with("/app/bin:") && faugus.ends_with("/OBSVkCapture/bin:/run/host/usr/lib/pulsar/sandbox-bin"),
        "{faugus}"
    );
    // pulsar setup's (the Rust front's setup.rs)
    let setup = repo().join("rust/pulsar-cli/src/setup.rs");
    assert!(file_has_line(&setup, &format!("pub const STEAM_SANDBOX_PATH: &str = \"{steam}\";")));
    assert!(file_has_line(&setup, &format!("pub const FAUGUS_SANDBOX_PATH: &str = \"{faugus}\";")));
}

#[test]
fn steam_grants_the_unit_runs_the_program_the_image_installs_every_boot() {
    let unit = read(&repo().join("system_files/usr/lib/systemd/system/pulsar-steam-grants.service"));
    let cf = read(&repo().join("Containerfile"));
    assert!(has_line(&unit, "ExecStart=/usr/libexec/pulsar/steam-grants"));
    assert!(!unit.lines().any(|l| l.starts_with("ConditionPathExists=!")));
    // the rust stage installs it, and userland takes the rust stage's /out
    // (grep -qE '^    for p in .*\bsteam-grants\b.*; do')
    assert!(cf.lines().any(|l| {
        l.strip_prefix("    for p in ")
            .and_then(|r| r.rfind("; do").map(|i| &r[..i]))
            .map(|w| w.split(' ').any(|x| x == "steam-grants"))
            .unwrap_or(false)
    }));
    assert!(cf.contains(r#"install -D -m 0755 "target/release/${p}" "/out/usr/libexec/pulsar/${p}""#));
    assert!(has_line(&cf, "COPY --from=rust /out/ /"));
    assert!(file_has_line(
        &repo().join("system_files/usr/lib/systemd/system-preset/50-pulsar.preset"),
        "enable pulsar-steam-grants.service"
    ));
}

#[test]
fn setup_gamescale_steam_alone_installs_nothing() {
    let e = steam_env();
    let o = e.pulsar(&["setup", "gamescale"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(o.has("nothing to install"), "{}", o.output);
    assert!(o.has("gg %command%"), "{}", o.output);
    assert!(!e.installer_log.exists());
    assert!(!e.lb("gg").exists() && !e.lb("gamescale").exists());
    assert!(!e.flatpak_log.exists());
    let o = e.pulsar(&["setup", "gamescale", "--platform", "steam"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(!e.installer_log.exists());
}

fn flatpak_override(app_path: &str, app: &str) -> String {
    format!("override --user --env=PATH={app_path} {app}")
}

#[test]
fn setup_gamescale_an_old_steam_setup_moves_to_the_image_copies() {
    let e = steam_env();
    let o = e.pulsar(&["setup", "gamescale", "--platform", "lutris"]);
    assert_eq!(o.status, 0, "{}", o.output);
    std::fs::copy(&e.gamescale_system, e.lb("gamescale")).expect("copy");
    write(&e.ov, &format!("[Environment]\nPATH=/app/bin:/app/utils/bin:/usr/bin:{}\n", e.lb.display()));
    let _ = std::fs::remove_file(&e.installer_log);
    let o = e.pulsar(&["setup", "gamescale"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(read(&e.flatpak_log).trim_end_matches('\n'), flatpak_override(&image_path("steam"), "com.valvesoftware.Steam"));
    assert!(!e.lb("gg").exists() && !e.lb("ggm").exists() && !e.lb("gamescale").exists());
    assert!(!e.installer_log.exists());
}

fn flatpak_instance(e: &Env, n: &str, app: &str, pid: &str) {
    let d = e.runtime.join(".flatpak").join(n);
    write(&d.join("info"), &format!("[Application]\nname={app}\n"));
    write(&d.join("pid"), &format!("{pid}\n"));
}

#[test]
fn setup_gamescale_a_running_steam_keeps_its_old_copies_until_it_restarts() {
    let e = steam_env();
    let o = e.pulsar(&["setup", "gamescale", "--platform", "lutris"]);
    assert_eq!(o.status, 0, "{}", o.output);
    write(&e.ov, &format!("[Environment]\nPATH=/app/bin:/app/utils/bin:/usr/bin:{}\n", e.lb.display()));
    // an instance directory for Steam, alive (this test), and a stale one
    std::fs::create_dir_all(e.runtime.join(".flatpak/2")).expect("stale");
    flatpak_instance(&e, "1", "com.valvesoftware.Steam", &std::process::id().to_string());
    let o = e.pulsar(&["setup", "gamescale"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(read(&e.flatpak_log).trim_end_matches('\n'), flatpak_override(&image_path("steam"), "com.valvesoftware.Steam"));
    assert!(e.lb("gg").exists() && e.lb("ggm").exists());
    assert!(o.has("Quit Steam (Steam menu > Exit) and open it again"), "{}", o.output);
    // once Steam has exited (its pid gone), the same run removes them
    write(&e.runtime.join(".flatpak/1/pid"), "999999999\n");
    let o = e.pulsar(&["setup", "gamescale"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(!e.lb("gg").exists() && !e.lb("ggm").exists());
}

#[test]
fn setup_gamescale_takes_the_old_installer_s_org_freedesktop_flatpak_grant_out_of_steam_s_and_faugus_s_user_overrides() {
    let e = steam_env();
    let fov = e.home.join(".local/share/flatpak/overrides/io.github.Faugus.faugus-launcher");
    write(&e.ov, &format!("[Session Bus Policy]\norg.freedesktop.Flatpak=talk\n\n[Environment]\nPATH={}\n", image_path("steam")));
    write(&fov, &format!("[Session Bus Policy]\norg.freedesktop.Flatpak=talk\n\n[Environment]\nPATH={}\n", image_path("faugus")));
    let o = e.pulsar(&["setup", "gamescale", "--platform", "steam", "faugus", "--dry-run"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(o.has("would take the host-command grant (org.freedesktop.Flatpak) out of your Steam override"), "{}", o.output);
    assert!(file_has_line(&e.ov, "org.freedesktop.Flatpak=talk"));
    let o = e.pulsar(&["setup", "gamescale", "--platform", "steam", "faugus"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(o.has("out of your Faugus override"), "{}", o.output);
    // $(cat f) drops the last newlines
    assert_eq!(
        read(&e.ov).trim_end_matches('\n'),
        format!("[Session Bus Policy]\n\n[Environment]\nPATH={}", image_path("steam"))
    );
    assert_eq!(
        read(&fov).trim_end_matches('\n'),
        format!("[Session Bus Policy]\n\n[Environment]\nPATH={}", image_path("faugus"))
    );
    assert!(!e.flatpak_log.exists());
}

#[test]
fn setup_gamescale_steam_s_migration_leaves_the_user_s_own_files() {
    let e = steam_env();
    write(&e.lb("gg"), "#!/bin/sh\n# mine\n");
    write(&e.lb("gamescale"), "#!/bin/sh\n# an older gamescale\n");
    let o = e.pulsar(&["setup", "gamescale"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(line2(&e.lb("gg")), "# mine");
    assert_eq!(line2(&e.lb("gamescale")), "# an older gamescale");
    assert!(o.has(&format!("left {}", e.lb("gamescale").display())), "{}", o.output);
}

#[test]
fn setup_gamescale_an_override_already_on_the_image_path_is_not_rewritten() {
    let e = steam_env();
    write(&e.ov, &format!("[Environment]\nPATH={}\n", image_path("steam")));
    let o = e.pulsar(&["setup", "gamescale"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(!e.flatpak_log.exists());
}

#[test]
fn setup_gamescale_steam_with_another_launcher_grants_only_the_other_and_keeps_gg() {
    let e = steam_env();
    let o = e.pulsar(&["setup", "gamescale", "--platform", "steam", "lutris"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(read(&e.installer_log).trim_end_matches('\n'), "--platform lutris");
    assert!(same_bytes(&e.image_gg("gg"), &e.lb("gg")));
}

#[test]
fn setup_gamescale_dry_run_changes_nothing_for_steam() {
    let e = steam_env();
    e.pulsar(&["setup", "gamescale", "--platform", "lutris"]);
    write(&e.ov, &format!("[Environment]\nPATH=/usr/bin:{}\n", e.lb.display()));
    let o = e.pulsar(&["setup", "gamescale", "--dry-run"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(o.has("would point the PATH"), "{}", o.output);
    assert!(e.lb("gg").exists());
    assert!(!e.flatpak_log.exists());
}

// ---------------------------------------------------------------------------
// Faugus is granted like Steam. Its games' launch arguments ran gamescale from
// ~/.local/bin until the copies there went, and then every launch hung.
// ---------------------------------------------------------------------------

#[test]
fn setup_gamescale_faugus_installs_nothing_and_moves_to_the_image_copies() {
    let e = steam_env();
    let fov = e.home.join(".local/share/flatpak/overrides/io.github.Faugus.faugus-launcher");
    write(&fov, &format!("[Environment]\nPATH=/app/bin:/usr/bin:{}\n", e.lb.display()));
    let o = e.pulsar(&["setup", "gamescale", "--platform", "faugus"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(!e.installer_log.exists());
    assert!(!e.lb("gamescale").exists());
    assert_eq!(
        read(&e.flatpak_log).trim_end_matches('\n'),
        flatpak_override(&image_path("faugus"), "io.github.Faugus.faugus-launcher")
    );
    assert!(o.has("Faugus launch arguments:  gg"), "{}", o.output);
}

#[test]
fn setup_gamescale_the_copies_stay_while_another_app_s_override_still_runs_them() {
    let e = steam_env();
    let o = e.pulsar(&["setup", "gamescale", "--platform", "lutris"]);
    assert_eq!(o.status, 0, "{}", o.output);
    std::fs::copy(&e.gamescale_system, e.lb("gamescale")).expect("copy");
    write(&e.ov, &format!("[Environment]\nPATH=/usr/bin:{}\n", e.lb.display()));
    let fov = e.ov.parent().expect("overrides").join("io.github.Faugus.faugus-launcher");
    write(&fov, &format!("[Environment]\nPATH=/app/bin:/usr/bin:{}\n", e.lb.display()));
    // Steam alone moves Steam, and leaves Faugus its copies
    let o = e.pulsar(&["setup", "gamescale"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(e.lb("gg").exists() && e.lb("ggm").exists() && e.lb("gamescale").exists());
    assert!(o.has("io.github.Faugus.faugus-launcher still runs them"), "{}", o.output);
    // moving both lets them go
    let o = e.pulsar(&["setup", "gamescale", "--platform", "steam", "faugus"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(!e.lb("gg").exists() && !e.lb("ggm").exists() && !e.lb("gamescale").exists());
}

#[test]
fn setup_gamescale_a_running_faugus_keeps_its_old_copies_until_it_restarts() {
    let e = steam_env();
    let o = e.pulsar(&["setup", "gamescale", "--platform", "lutris"]);
    assert_eq!(o.status, 0, "{}", o.output);
    flatpak_instance(&e, "1", "io.github.Faugus.faugus-launcher", &std::process::id().to_string());
    let o = e.pulsar(&["setup", "gamescale", "--platform", "faugus"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(e.lb("gg").exists() && e.lb("ggm").exists());
    assert!(o.has("Quit Faugus and any game it started and open it again"), "{}", o.output);
}
