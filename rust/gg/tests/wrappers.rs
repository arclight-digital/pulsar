//! The cases of tests/gg.bats, against the binaries, and what an exec has to
//! pass through untouched. gamescale is a stand-in on a temp PATH that holds
//! it and, for ggm, a link to this build's gg, nothing else: gamemoderun is
//! never run (gamescale would exec it), and a missing stand-in is "not
//! found", never the host's own gamescale.
//!
//! The stand-in records its argv one argument a line, so a split or merged
//! argument shows, and what it inherited: FD 9, an environment variable, and
//! its ignored and blocked signals.

use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

const GG: &str = env!("CARGO_BIN_EXE_gg");
const GGM: &str = env!("CARGO_BIN_EXE_ggm");

const GAMESCALE: &str = r#"#!/bin/sh
for a in "$@"; do printf '%s\n' "$a"; done > "$T/argv"
if [ -e /proc/self/fd/9 ]; then echo open > "$T/fd9"; fi
printf '%s\n' "${GG_PROBE-unset}" > "$T/env"
while read -r k v; do
    case "$k" in SigIgn:|SigBlk:) printf '%s %s\n' "$k" "$v" ;; esac
done < /proc/self/status > "$T/signals"
exit 7
"#;

struct Dir(PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn tmp() -> Dir {
    static N: AtomicUsize = AtomicUsize::new(0);
    let d = std::env::temp_dir().join(format!("gg-test.{}.{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("bin")).unwrap();
    Dir(d)
}

/// Held while a stand-in is written and while a child is started. A child
/// forked in another test's thread while a stand-in is open for writing
/// holds that fd until it execs, and running the stand-in then fails with
/// "Text file busy". spawn returns once the child has exec'd, so under this
/// lock no write is open across another's fork.
static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn put(path: &Path, body: &str, mode: u32) {
    let _held = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    std::fs::write(path, body).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

fn output(mut c: Command) -> Output {
    use std::process::Stdio;
    c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let child = {
        let _held = LOCK.lock().unwrap_or_else(|e| e.into_inner());
        c.spawn().unwrap()
    };
    child.wait_with_output().unwrap()
}

/// The test PATH: the stand-in gamescale and this build's gg.
fn world() -> Dir {
    let d = tmp();
    put(&d.0.join("bin/gamescale"), GAMESCALE, 0o755);
    std::os::unix::fs::symlink(GG, d.0.join("bin/gg")).unwrap();
    d
}

fn cmd(d: &Dir, prog: &str, args: &[&str]) -> Command {
    let mut c = Command::new(prog);
    c.args(args).env_clear().env("PATH", d.0.join("bin")).env("T", &d.0);
    // nothing here may dump core
    unsafe {
        c.pre_exec(|| {
            let zero = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
            libc::setrlimit(libc::RLIMIT_CORE, &zero);
            Ok(())
        });
    }
    c
}

fn run(d: &Dir, prog: &str, args: &[&str]) -> Output {
    output(cmd(d, prog, args))
}

fn read(d: &Dir, f: &str) -> String {
    std::fs::read_to_string(d.0.join(f)).unwrap_or_default()
}

/// gamescale's argv, one argument a line, as gg.bats's expect_argv.
fn expect_argv(d: &Dir, want: &[&str]) {
    let want: String = want.iter().map(|a| format!("{a}\n")).collect();
    assert_eq!(read(d, "argv"), want, "gamescale argv");
}

/// gg with these arguments hands gamescale that argv, and gamescale's exit
/// status is gg's: gg is gone, replaced by it.
fn gg(args: &[&str], want: &[&str]) {
    let d = world();
    let out = run(&d, GG, args);
    assert_eq!(out.status.code(), Some(7), "gg {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    expect_argv(&d, want);
}

#[test]
fn a_bare_command_path_goes_to_gamemoderun_untouched() {
    gg(&["/home/u/Steam Library/game.x86_64", "--fullscreen"], &["gamemoderun", "/home/u/Steam Library/game.x86_64", "--fullscreen"]);
}

#[test]
fn a_real_steam_command_is_not_mistaken_for_flags() {
    let cmd = [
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
    let mut want = vec!["gamemoderun"];
    want.extend(cmd);
    gg(&cmd, &want);
}

#[test]
fn x_goes_to_gamescale_not_gamemoderun() {
    gg(&["-x", "/games/game"], &["-x", "gamemoderun", "/games/game"]);
}

#[test]
fn combined_short_flags_go_through_as_one() {
    gg(&["-wn", "/games/game"], &["-wn", "gamemoderun", "/games/game"]);
}

#[test]
fn a_combined_flag_ending_in_s_or_e_takes_the_next_word() {
    gg(&["-fs", "1.5", "/games/game"], &["-fs", "1.5", "gamemoderun", "/games/game"]);
    gg(&["-we", "FOO=1", "/games/game"], &["-we", "FOO=1", "gamemoderun", "/games/game"]);
    // with the value attached it doesn't
    gg(&["-fs1.5", "/games/game"], &["-fs1.5", "gamemoderun", "/games/game"]);
    gg(&["-se1", "/games/game"], &["-se1", "gamemoderun", "/games/game"]);
}

#[test]
fn s_and_e_take_their_values() {
    gg(&["-s", "1.0", "/games/game"], &["-s", "1.0", "gamemoderun", "/games/game"]);
    gg(&["-e", "PROTON_ENABLE_WAYLAND=1", "/games/game"], &["-e", "PROTON_ENABLE_WAYLAND=1", "gamemoderun", "/games/game"]);
}

#[test]
fn the_long_forms_take_values_too_mixed_with_bare_flags() {
    gg(
        &["--scale", "1.25", "-x", "--env", "DXVK_HUD=fps", "/games/game"],
        &["--scale", "1.25", "-x", "--env", "DXVK_HUD=fps", "gamemoderun", "/games/game"],
    );
}

#[test]
fn double_dash_ends_the_flags_and_is_not_passed_on() {
    gg(&["-x", "--", "-game-that-starts-with-a-dash"], &["-x", "gamemoderun", "-game-that-starts-with-a-dash"]);
}

#[test]
fn flags_after_the_command_belong_to_the_game() {
    gg(&["/games/game", "-x", "-s", "2"], &["gamemoderun", "/games/game", "-x", "-s", "2"]);
}

#[test]
fn a_value_flag_with_nothing_after_it_ends_the_flags() {
    gg(&["-s"], &["gamemoderun", "-s"]);
    // a combined one is still a flag
    gg(&["-fs"], &["-fs", "gamemoderun"]);
    gg(&[], &["gamemoderun"]);
}

#[test]
fn ggm_is_gg_with_the_mangohud_flag() {
    let d = world();
    let out = run(&d, GGM, &["/games/game"]);
    assert_eq!(out.status.code(), Some(7));
    expect_argv(&d, &["-m", "gamemoderun", "/games/game"]);
}

#[test]
fn ggm_its_own_flags_follow_m_to_gamescale() {
    let d = world();
    let out = run(&d, GGM, &["-x", "-e", "K=V", "/games/game"]);
    assert_eq!(out.status.code(), Some(7));
    expect_argv(&d, &["-m", "-x", "-e", "K=V", "gamemoderun", "/games/game"]);
}

#[test]
fn fd_9_and_the_environment_reach_gamescale() {
    for prog in [GG, GGM] {
        let d = world();
        let lock = std::fs::File::create(d.0.join("lock")).unwrap();
        let mut c = cmd(&d, prog, &["/games/game"]);
        c.env("GG_PROBE", "a b=c");
        let fd = std::os::fd::AsRawFd::as_raw_fd(&lock);
        unsafe {
            c.pre_exec(move || {
                // gamescale's lock, as Steam's launch would carry it
                // when the lock is already fd 9, dup2 does nothing and it
                // would close on exec
                if fd == 9 {
                    if libc::fcntl(9, libc::F_SETFD, 0) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                } else if libc::dup2(fd, 9) != 9 {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let out = output(c);
        assert_eq!(out.status.code(), Some(7), "{prog}");
        assert_eq!(read(&d, "fd9"), "open\n", "{prog}: FD 9 did not reach gamescale");
        assert_eq!(read(&d, "env"), "a b=c\n", "{prog}");
        // and without one, there is none
        let d = world();
        assert_eq!(run(&d, prog, &["/games/game"]).status.code(), Some(7));
        assert_eq!(read(&d, "fd9"), "", "{prog}");
        assert_eq!(read(&d, "env"), "unset\n", "{prog}");
    }
}

/// The signal lines as gamescale saw them, when gg was started with this
/// disposition for SIGPIPE and SIGUSR1 blocked or not.
fn signals(prog: &str, ignore_pipe: bool, block_usr1: bool) -> String {
    let d = world();
    let mut c = cmd(&d, prog, &["/games/game"]);
    unsafe {
        c.pre_exec(move || {
            if ignore_pipe {
                libc::signal(libc::SIGPIPE, libc::SIG_IGN);
            }
            if block_usr1 {
                let mut set: libc::sigset_t = std::mem::zeroed();
                libc::sigemptyset(&mut set);
                libc::sigaddset(&mut set, libc::SIGUSR1);
                libc::sigprocmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
            }
            Ok(())
        });
    }
    assert_eq!(output(c).status.code(), Some(7));
    read(&d, "signals")
}

/// Whether signal `sig` is set in the mask on line `key` ("SigIgn:").
fn has(lines: &str, key: &str, sig: i32) -> bool {
    let hex = lines.lines().find_map(|l| l.strip_prefix(key)).unwrap_or_else(|| panic!("no {key} in {lines:?}"));
    let mask = u64::from_str_radix(hex.trim(), 16).unwrap();
    mask & (1 << (sig - 1)) != 0
}

#[test]
fn signals_reach_gamescale_as_they_arrived() {
    // The standard library's startup ignores SIGPIPE: a Rust main would hand
    // that to the game. Command::exec would reset SIGPIPE and the mask.
    for prog in [GG, GGM] {
        let plain = signals(prog, false, false);
        assert!(!has(&plain, "SigIgn:", libc::SIGPIPE), "{prog}: SIGPIPE ignored: {plain}");
        assert!(!has(&plain, "SigBlk:", libc::SIGUSR1), "{prog}: {plain}");
        let both = signals(prog, true, true);
        assert!(has(&both, "SigIgn:", libc::SIGPIPE), "{prog}: an ignored SIGPIPE was not passed on: {both}");
        assert!(has(&both, "SigBlk:", libc::SIGUSR1), "{prog}: a blocked SIGUSR1 was not passed on: {both}");
    }
}

#[test]
fn no_gamescale_is_127_and_says_so() {
    let d = tmp();
    let out = run(&d, GG, &["/games/game"]);
    assert_eq!(out.status.code(), Some(127));
    assert_eq!(String::from_utf8_lossy(&out.stderr), "gg: exec: gamescale: not found\n");
    // ggm with no gg
    let out = run(&d, GGM, &["/games/game"]);
    assert_eq!(out.status.code(), Some(127));
    assert_eq!(String::from_utf8_lossy(&out.stderr), "ggm: exec: gg: not found\n");
}

#[test]
fn a_gamescale_that_cannot_run_is_126() {
    let d = tmp();
    put(&d.0.join("bin/gamescale"), "#!/bin/sh\n", 0o644);
    let out = run(&d, GG, &["/games/game"]);
    assert_eq!(out.status.code(), Some(126));
    assert!(String::from_utf8_lossy(&out.stderr).starts_with("gg: exec: gamescale: cannot execute: "));
}
