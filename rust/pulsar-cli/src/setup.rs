//! pulsar setup: the mutable-state recipes an image cannot bake. devbox and
//! quadlet configure the user's session; apps and gamemode are root's and
//! exec the programs the first-boot services run; gamescale hands other
//! Flatpak launchers to the staged upstream installer (gg and ggm go beside
//! it), and moves an older Steam or Faugus setup over to the copies the
//! image grants them. The commands it runs are systemctl, distrobox, flatpak,
//! the staged installer and `id -u`; files are read and written here. A
//! command that fails ends the run with its status, and a file that can't be
//! read or written ends it with one line saying why.

use crate::common::{self, die, exit_unless_ok, exit, or_die, out};
use crate::run;
use sha2::{Digest, Sha256};
use std::ffi::{OsStr, OsString};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::process::Command;

pub const SETUP_HELP: &str = "usage: pulsar setup <recipe>

  apps        install the default Flatpaks (root)
  devbox      create the default distrobox, pulsar-dev
  gamemode    add every human account (uid 1000 and up, with a login shell) to the
              gamemode group, for renice (root)
  quadlet     copy the example quadlet to ~/.config/containers/systemd; enable podman auto-update
  gamescale   Steam and Faugus get gg, ggm and gamescale from the image. Run bare, this points an
              older Steam setup at the copies in the image and removes the ones Pulsar put in
              ~/.local/bin. --platform <name>: install for another Flatpak launcher (other
              flags go to the gamescale installer)";

/// The sandbox PATHs pulsar-steam-grants.service sets. Kept equal to
/// rust/steam-grants; this crate's tests check these against it.
pub const STEAM_SANDBOX_PATH: &str = "/app/bin:/app/utils/bin:/usr/bin:/run/host/usr/lib/pulsar/sandbox-bin";
pub const FAUGUS_SANDBOX_PATH: &str = "/app/bin:/app/utils/bin:/usr/bin:/usr/lib/extensions/vulkan/MangoHud/bin:/usr/lib/extensions/vulkan/gamescope/bin:/usr/lib/extensions/vulkan/OBSVkCapture/bin:/run/host/usr/lib/pulsar/sandbox-bin";

const STEAM_LAUNCH: &str = "Steam launch options:  gg %command%   (ggm %command% adds the MangoHud overlay)\n";
/// The line the old gamescale installer put in a launcher's override.
const HOST_GRANT: &str = "org.freedesktop.Flatpak=talk";
const FAUGUS_LAUNCH: &str = "Faugus launch arguments:  gg   (ggm adds the MangoHud overlay)\n";

fn cmd(prog: &str, args: &[&str]) -> Command {
    let mut c = std::process::Command::new(prog);
    c.args(args);
    c
}

/// A command the recipe can't go on without: a failure ends the run with
/// its status.
fn must(prog: &str, args: &[&str]) {
    exit_unless_ok(run::status(&mut cmd(prog, args)));
}

/// Whether two files hold the same bytes; false when either can't be read.
fn same(a: &str, b: &str) -> bool {
    matches!((std::fs::read(a), std::fs::read(b)), (Ok(x), Ok(y)) if x == y)
}

/// Anything there, a dangling link included.
fn there(p: &str) -> bool {
    common::exists(p) || common::is_link(p)
}

/// The SHA-256 of a file's bytes, in hex.
fn hash_of(f: &str) -> String {
    Sha256::digest(or_die(std::fs::read(f), f)).iter().map(|b| format!("{b:02x}")).collect()
}

/// Records the hash of the copy just installed or adopted, a line of hex.
fn record_hash(f: &str, sum: &str) {
    or_die(std::fs::write(sum, format!("{}\n", hash_of(f))), sum);
}

/// A pid out of a pid file: a whole number, blanks around it allowed (a
/// file ending in \r or \v is still that pid), that fits a pid_t.
fn pid_number(s: &str) -> Option<i32> {
    i32::try_from(common::int(s)?).ok()
}

/// Whether a process with that pid is there to signal. A pid file that
/// holds -l or -L counts as a running app, as it always has.
fn alive(pid: &str) -> bool {
    if pid == "-l" || pid == "-L" {
        return true;
    }
    match pid_number(pid) {
        Some(p) => unsafe { libc::kill(p, 0) == 0 },
        None => false,
    }
}

/// Whether a Flatpak app is running: a live pid in one of its instance
/// directories (those of an app that exited can linger).
fn flatpak_app_running(app: &str) -> bool {
    let mut rt = common::env_str("XDG_RUNTIME_DIR");
    if rt.is_empty() {
        rt = format!("/run/user/{}", run::text(&mut Command::new("id").arg("-u"), None, false).1);
    }
    let want = format!("name={app}");
    for info in common::matches(&format!("{rt}/.flatpak"), "*/info") {
        // the instance is the app's when a line of its info is exactly that
        let named = std::fs::read(&info).is_ok_and(|b| b.split(|&c| c == b'\n').any(|l| l == want.as_bytes()));
        if !named {
            continue;
        }
        let Ok(pid) = std::fs::read(std::path::Path::new(&info).with_file_name("pid")) else { continue };
        let pid = String::from_utf8_lossy(&pid);
        let pid = pid.trim_end_matches('\n');
        if !pid.is_empty() && alive(pid) {
            return true;
        }
    }
    false
}

/// Whether a user override's PATH includes the directory.
fn override_path_has(f: &str, dir: &str) -> bool {
    let Some(text) = common::read_text(f) else { return false };
    let paths: Vec<&str> = text.split('\n').filter_map(|l| l.strip_prefix("PATH=")).collect();
    format!(":{}:", paths.join("\n")).contains(&format!(":{dir}:"))
}

/// Whether a line of the text is exactly this.
fn has_line(text: &[u8], line: &str) -> bool {
    text.split(|&c| c == b'\n').any(|l| l == line.as_bytes())
}

/// gg and ggm, the Steam launch options, go beside the gamescale that
/// `setup gamescale` just put in ~/.local/bin. A Flatpak launcher's sandbox
/// PATH reaches that directory (the installer's grant) and never /usr/bin.
/// The source is the image's /usr/bin copy (PULSAR_LAUNCH_WRAPPERS), so this
/// never downloads anything. A file already there is the user's unless it
/// is provably ours: byte-identical to the image copy, or identical to what
/// this last installed (the recorded hash). Anything else is left exactly as
/// it is, and said so. GAMESCALE_BINDIR moves it, as it moves gamescale.
fn launch_wrappers(args: &[String]) {
    let (mut uninstall, mut dry) = (false, false);
    for a in args {
        match a.as_str() {
            "-h" | "--help" => return,
            "-u" | "--uninstall" => uninstall = true,
            "-n" | "--dry-run" => dry = true,
            _ => {}
        }
    }
    let home = common::home();
    let from = common::env_or("PULSAR_LAUNCH_WRAPPERS", "/usr/bin");
    let to = common::env_or("GAMESCALE_BINDIR", &format!("{home}/.local/bin"));
    let rec = format!("{}/pulsar/launch-wrappers", common::env_or("XDG_STATE_HOME", &format!("{home}/.local/state")));
    let mut installed = false;
    for w in ["gg", "ggm"] {
        let dst = format!("{to}/{w}");
        let src = format!("{from}/{w}");
        let sum = format!("{rec}/{w}.sha256");
        if !common::readable(&src) {
            out(&format!("{w} is not in this image ({src}); skipping it\n"));
            continue;
        }
        let mut ours = false;
        if common::is_file(&dst) && !common::is_link(&dst) {
            if same(&src, &dst) {
                ours = true;
            } else if common::readable(&sum) {
                let recorded = common::read_text(&sum).unwrap_or_default();
                ours = hash_of(&dst) == recorded.trim_end_matches('\n');
            }
        }

        if uninstall {
            if ours {
                if dry {
                    out(&format!("would remove {dst}\n"));
                } else {
                    or_die(common::gone(&dst), &dst);
                    or_die(common::gone(&sum), &sum);
                    out(&format!("removed {dst}\n"));
                }
            } else if there(&dst) {
                out(&format!("left {dst}: it is not the copy Pulsar installed\n"));
            }
            continue;
        }

        if there(&dst) {
            if ours && same(&src, &dst) {
                // identical is indistinguishable from ours, so adopt it: the
                // next image's gg can then replace it
                if !dry && !common::exists(&sum) {
                    or_die(std::fs::create_dir_all(&rec), &rec);
                    record_hash(&dst, &sum);
                }
                out(&format!("{dst} is current\n"));
                installed = true;
                continue;
            }
            if !ours {
                out(&format!("left {dst} alone: it is your own and differs from {src}\n"));
                continue;
            }
        }
        if dry {
            out(&format!("would install {dst}\n"));
            continue;
        }
        or_die(std::fs::create_dir_all(&to), &to);
        or_die(std::fs::create_dir_all(&rec), &rec);
        // a new file in place of an old copy, 0755 whatever the image's mode
        or_die(common::gone(&dst), &dst);
        or_die(std::fs::copy(&src, &dst), &dst);
        or_die(std::fs::set_permissions(&dst, std::fs::Permissions::from_mode(0o755)), &dst);
        record_hash(&dst, &sum);
        out(&format!("installed {dst}\n"));
        installed = true;
    }
    if !uninstall && !dry && installed {
        out(STEAM_LAUNCH);
    }
}

/// Flatpak Steam and Faugus run the image's gg, ggm and gamescale
/// (rust/steam-grants says how), so for them there is nothing to install.
/// What is left is a home the old recipe set up: its user override's PATH
/// ends in ~/.local/bin and beats the image's, so the app keeps running the
/// copies there, which never update. This points that PATH at the image's
/// copies and removes the copies Pulsar can prove it made, unless something
/// still runs them. Anything else in ~/.local/bin is left, and named.
/// `names` are steam or faugus.
fn setup_builtin(dry: bool, keep_home: bool, names: &[&str]) {
    let home = common::home();
    let ovdir = format!("{}/flatpak/overrides", common::env_or("XDG_DATA_HOME", &format!("{home}/.local/share")));
    let bindir = common::env_or("GAMESCALE_BINDIR", &format!("{home}/.local/bin"));
    let gs_src = common::env_or("PULSAR_GAMESCALE_SYSTEM", "/usr/bin/gamescale");
    let mut moved = String::from(" ");
    let mut running = false;
    for &name in names {
        let (app, path, label, quit) = match name {
            "steam" => ("com.valvesoftware.Steam", STEAM_SANDBOX_PATH, "Steam", "Quit Steam (Steam menu > Exit)"),
            _ => ("io.github.Faugus.faugus-launcher", FAUGUS_SANDBOX_PATH, "Faugus", "Quit Faugus and any game it started"),
        };
        out(&format!("{label}: gg, ggm and gamescale come with the image; nothing to install\n"));
        let ov = format!("{ovdir}/{app}");
        // an override that sets a PATH, and not the image's
        let text = std::fs::read(&ov).unwrap_or_default();
        if text.split(|&c| c == b'\n').any(|l| l.starts_with(b"PATH=")) && !has_line(&text, &format!("PATH={path}")) {
            if dry {
                out(&format!("would point the PATH in your {label} override at the image copies\n"));
            } else {
                common::need("flatpak");
                must("flatpak", &["override", "--user", &format!("--env=PATH={path}"), app]);
                out(&format!("pointed the PATH in your {label} override at the image copies\n"));
            }
            moved.push_str(app);
            moved.push(' ');
        }
        // The old gamescale installer also granted org.freedesktop.Flatpak,
        // which lets anything in the app run any host command. gamescale
        // reaches the host through its broker now. The line is deleted:
        // --no-talk-name would record a denial.
        // (read again: flatpak has just rewritten the file)
        let text = std::fs::read(&ov).unwrap_or_default();
        if has_line(&text, HOST_GRANT) {
            if dry {
                out(&format!(
                    "would take the host-command grant (org.freedesktop.Flatpak) out of your {label} override\n"
                ));
            } else {
                // the user's file: every other byte of it stays
                let kept: Vec<u8> = text
                    .split_inclusive(|&c| c == b'\n')
                    .filter(|l| l.strip_suffix(b"\n").unwrap_or(l) != HOST_GRANT.as_bytes())
                    .flatten()
                    .copied()
                    .collect();
                or_die(common::replace_file(&ov, &kept), &ov);
                out(&format!(
                    "took the host-command grant (org.freedesktop.Flatpak) out of your {label} override; gamescale uses its broker\n"
                ));
            }
        }
        // A running app read its PATH when it started, and still finds gg in
        // ~/.local/bin: taking the copies away now would make every launch
        // exit at once ("gg: command not found") until it restarts.
        if !keep_home && !dry && flatpak_app_running(app) {
            out(&format!("{label} is open and still uses the copies in {bindir}. {quit} and open it again;\n"));
            out("it uses the image copies from then on. Run pulsar setup gamescale again afterwards to remove the old copies.\n");
            running = true;
        }
    }
    // Another launcher granted in the same run needs the home copies.
    if !keep_home && !running {
        // So does any app whose override this run did not move off them:
        // removing the copies under it is how Faugus lost gamescale.
        let mut stuck: Vec<String> = Vec::new();
        for f in common::matches(&ovdir, "*") {
            if !common::is_file(&f) {
                continue;
            }
            let base = f.rsplit('/').next().unwrap_or("").to_string();
            if moved.contains(&format!(" {base} ")) {
                continue;
            }
            if override_path_has(&f, &bindir) {
                stuck.push(base);
            }
        }
        if !stuck.is_empty() {
            out(&format!("left the copies in {bindir}: {} still runs them from there\n", stuck.join(" ")));
        } else {
            let mut a = vec!["--uninstall".to_string()];
            if dry {
                a.push("--dry-run".into());
            }
            launch_wrappers(&a);
            let dst = format!("{bindir}/gamescale");
            if common::is_file(&dst) && !common::is_link(&dst) && same(&gs_src, &dst) {
                if dry {
                    out(&format!("would remove {dst}\n"));
                } else {
                    or_die(common::gone(&dst), &dst);
                    out(&format!("removed {dst}\n"));
                }
            } else if there(&dst) {
                out(&format!("left {dst}: it differs from the image copy; remove it if Pulsar put it there\n"));
            }
        }
    }
    for &name in names {
        out(if name == "steam" { STEAM_LAUNCH } else { FAUGUS_LAUNCH });
    }
}

/// pulsar setup gamescale: other Flatpak launchers go to upstream's
/// installer, staged in the image (offline, pinned, hash-verified), so the
/// ~/.local copy matches the image exactly; Steam and Faugus come out of the
/// platform list (the image grants them). --help, --uninstall and `all` pass
/// through untouched: they are upstream's to interpret.
fn gamescale(args: &[OsString]) -> ! {
    common::need_user("setup gamescale");
    let src = common::env_or("PULSAR_GAMESCALE_INSTALLER", "/usr/share/pulsar/gamescale/install.sh");
    if !common::executable(&src) {
        die(&format!("gamescale is not staged in this image ({src})"));
    }
    let (mut in_plat, mut saw_plat, mut dry, mut raw) = (false, false, false, false);
    let mut pass: Vec<OsString> = Vec::new();
    let mut plats: Vec<OsString> = Vec::new();
    for a in args {
        let s = a.to_string_lossy();
        match s.as_ref() {
            "-h" | "--help" | "-u" | "--uninstall" => raw = true,
            "-n" | "--dry-run" => dry = true,
            _ => {}
        }
        if s == "--platform" {
            in_plat = true;
            saw_plat = true;
            continue;
        }
        if in_plat && !s.starts_with('-') {
            plats.push(a.clone());
            continue;
        }
        in_plat = false;
        pass.push(a.clone());
    }
    if !saw_plat {
        plats = vec!["steam".into()];
    }
    let mut rest: Vec<OsString> = Vec::new();
    let mut builtin: Vec<&str> = Vec::new();
    for a in &plats {
        match a.to_string_lossy().as_ref() {
            "steam" | "com.valvesoftware.Steam" => builtin.push("steam"),
            "faugus" | "io.github.Faugus.faugus-launcher" => builtin.push("faugus"),
            "all" => raw = true,
            _ => rest.push(a.clone()),
        }
    }
    let lossy = |v: &[OsString]| -> Vec<String> { v.iter().map(|a| a.to_string_lossy().into_owned()).collect() };
    if raw {
        out("running the staged gamescale installer (offline, pinned)\n");
        exit_unless_ok(run::status(Command::new(&src).args(args)));
        launch_wrappers(&lossy(args));
        exit(0);
    }
    if !rest.is_empty() {
        out("running the staged gamescale installer (offline, pinned)\n");
        // a failed install stops here, before gg lands beside nothing
        let mut a = pass.clone();
        a.push("--platform".into());
        a.extend(rest.iter().cloned());
        exit_unless_ok(run::status(Command::new(&src).args(&a)));
        launch_wrappers(&lossy(&pass));
    }
    if !builtin.is_empty() {
        setup_builtin(dry, !rest.is_empty(), &builtin);
    }
    exit(0)
}

pub fn cmd_setup(args: &[OsString]) -> ! {
    let recipe = args.first().map(|a| a.to_string_lossy().into_owned()).unwrap_or_default();
    let rest: &[OsString] = args.get(1..).unwrap_or(&[]);
    let rest_s: Vec<String> = rest.iter().map(|a| a.to_string_lossy().into_owned()).collect();
    match recipe.as_str() {
        "" | "-h" | "--help" | "help" => {
            out(&format!("{SETUP_HELP}\n"));
            exit(0)
        }
        // gamescale hands its arguments to upstream's installer, --help too
        "gamescale" => {}
        _ => {
            if matches!(rest_s.first().map(String::as_str), Some("-h" | "--help")) {
                // the recipe's line and any indented continuation lines
                let mut lines: Vec<&str> = Vec::new();
                let mut capturing = false;
                for l in SETUP_HELP.lines() {
                    if l.starts_with("  ") && !l.starts_with("   ") {
                        capturing = l.split_ascii_whitespace().next() == Some(recipe.as_str());
                        if capturing {
                            lines.push(l);
                        }
                    } else if capturing && l.starts_with("   ") {
                        lines.push(l);
                    } else {
                        capturing = false;
                    }
                }
                if lines.is_empty() {
                    die(&format!("unknown recipe: {recipe} (see: pulsar setup --help)"));
                }
                for (i, l) in lines.iter().enumerate() {
                    let rest = l.strip_prefix("  ").unwrap_or(l);
                    if i == 0 {
                        out(&format!("pulsar setup {rest}\n"));
                    } else {
                        out(&format!("             {rest}\n"));
                    }
                }
                exit(0)
            }
            if !rest_s.is_empty() {
                die(&format!("'setup {recipe}' takes no arguments (got: {})", rest_s.join(" ")));
            }
        }
    }
    match recipe.as_str() {
        "devbox" => {
            common::need_user("setup devbox");
            common::need("distrobox");
            let ini = "/usr/share/pulsar/distrobox.ini";
            if !common::readable(ini) {
                die(&format!("no distrobox manifest at {ini}"));
            }
            exit(run::status(&mut cmd("distrobox", &["assemble", "create", "--file", ini])))
        }
        "quadlet" => {
            common::need_user("setup quadlet");
            let tpl = "/usr/share/pulsar/templates/example.container";
            let dir = format!("{}/.config/containers/systemd", common::home());
            if !common::readable(tpl) {
                die(&format!("no quadlet template at {tpl}"));
            }
            or_die(std::fs::create_dir_all(&dir), &dir);
            let dst = format!("{dir}/example.container");
            if common::exists(&dst) {
                out("example.container already exists; leaving it alone\n");
            } else {
                // a new file with the template's mode, less the umask
                let mut from = or_die(std::fs::File::open(tpl), tpl);
                let mode = or_die(from.metadata(), tpl).permissions().mode() & 0o777;
                let mut to = or_die(std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(mode).open(&dst), &dst);
                or_die(std::io::copy(&mut from, &mut to), &dst);
                out(&format!("copied template to {dst}\n"));
            }
            must("systemctl", &["--user", "daemon-reload"]);
            must("systemctl", &["--user", "enable", "--now", "podman-auto-update.timer"]);
            out("edit it, then: systemctl --user start example\n");
            exit(0)
        }
        // The one recipe that is root, not user: the defaults install
        // system-wide, same as the first-boot service, which runs the same
        // program (so this is also its manual retry path).
        "apps" => {
            common::need_root("setup apps");
            common::need("flatpak");
            let script = "/usr/libexec/pulsar/flatpak-defaults";
            if !common::executable(script) {
                die(&format!("flatpak-defaults is not staged in this image ({script})"));
            }
            common::exec(OsStr::new(script), &[])
        }
        // Root, like apps: this writes /etc/group, not $HOME. The same
        // program as the first-boot service; idempotent.
        "gamemode" => {
            common::need_root("setup gamemode");
            let script = "/usr/libexec/pulsar/gamemode-group";
            if !common::executable(script) {
                die(&format!("gamemode-group is not staged in this image ({script})"));
            }
            common::exec(OsStr::new(script), &[])
        }
        "gamescale" => gamescale(rest),
        _ => die(&format!("unknown recipe: {recipe} (see: pulsar setup --help)")),
    }
}
