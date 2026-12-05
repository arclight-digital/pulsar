//! pulsar setup: the mutable-state recipes an image cannot bake. devbox and
//! quadlet configure the user's session; apps and gamemode are root's and
//! exec the programs the first-boot services run; gamescale hands other
//! Flatpak launchers to the staged upstream installer (gg and ggm go beside
//! it), and moves an older Steam or Faugus setup over to the copies the
//! image grants them. Each step runs the same external commands, by the same
//! names and with the same arguments, as the bash did (awk for a recipe's
//! help, grep, sed, cmp, sha256sum | cut, cat, mkdir, install, rm, cp,
//! mktemp, chmod, mv, systemctl, distrobox, flatpak), and stops where set -e
//! stopped it, with the failed command's status. (Port of cli/lib/setup.sh.)

use crate::common::{self, die, errexit, exit, out};
use crate::run::{self, Input, Output, Stage};
use std::ffi::{OsStr, OsString};
use std::fs::File;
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

/// One recipe's lines of the help, for `setup <recipe> --help`: every line
/// whose first word is the recipe, as the bash's awk picks them.
const RECIPE_HELP_AWK: &str =
    "$1 == r { sub(/^ +/, \"\"); print \"pulsar setup \" $0; f = 1 } END { exit !f }";

/// The sandbox PATHs pulsar-steam-grants.service sets. Kept equal to
/// rust/steam-grants (and to cli/lib/setup.sh's, which tests/gg.bats
/// checks); this crate's tests check these against rust/steam-grants.
pub const STEAM_SANDBOX_PATH: &str = "/app/bin:/app/utils/bin:/usr/bin:/run/host/usr/lib/pulsar/sandbox-bin";
pub const FAUGUS_SANDBOX_PATH: &str = "/app/bin:/app/utils/bin:/usr/bin:/usr/lib/extensions/vulkan/MangoHud/bin:/usr/lib/extensions/vulkan/gamescope/bin:/usr/lib/extensions/vulkan/OBSVkCapture/bin:/run/host/usr/lib/pulsar/sandbox-bin";

const STEAM_LAUNCH: &str = "Steam launch options:  gg %command%   (ggm %command% adds the MangoHud overlay)\n";
const FAUGUS_LAUNCH: &str = "Faugus launch arguments:  gg   (ggm adds the MangoHud overlay)\n";

fn cmd(prog: &str, args: &[&str]) -> Command {
    let mut c = std::process::Command::new(prog);
    c.args(args);
    c
}

/// A command run as a statement under set -e: a failure ends the run with
/// its status.
fn must(prog: &str, args: &[&str]) {
    errexit(run::status(&mut cmd(prog, args)));
}

/// `cmp -s a b`
fn same(a: &str, b: &str) -> bool {
    run::status(&mut cmd("cmp", &["-s", a, b])) == 0
}

/// `[ -e p ] || [ -L p ]`: anything there, a dangling link included.
fn there(p: &str) -> bool {
    common::exists(p) || common::is_link(p)
}

/// `> path` for the last command of a pipeline: the file, created 0666 less
/// the umask, or truncated; bash's complaint and None when it can't be.
fn redirect(path: &str) -> Option<File> {
    match std::fs::OpenOptions::new().write(true).create(true).truncate(true).open(path) {
        Ok(f) => Some(f),
        Err(e) => {
            eprintln!("pulsar: {path}: {}", common::strerror(&e));
            None
        }
    }
}

fn hash_stages() -> Vec<Stage> {
    vec![Stage::new("sha256sum", &[]), Stage::new("cut", &["-d ", "-f1"])]
}

fn input(path: &str) -> Input {
    match common::open_input(path) {
        Some(f) => Input::File(f),
        None => Input::Failed,
    }
}

/// `$(sha256sum < f | cut -d' ' -f1)`: pipefail's status, and the hash.
fn hash_of(f: &str) -> (i32, String) {
    let (st, o) = run::pipeline(hash_stages(), input(f), Output::Capture);
    (st, run::subst_text(&o))
}

/// `sha256sum < f | cut -d' ' -f1 > to`: pipefail's status. A `> to` that
/// can't be opened fails cut's stage (1), and sha256sum still reads f.
fn hash_to(f: &str, to: &str) -> i32 {
    match redirect(to) {
        Some(o) => run::pipeline(hash_stages(), input(f), Output::File(o)).0,
        None => {
            let null = File::create("/dev/null").ok();
            let _ = run::pipeline(
                vec![Stage::new("sha256sum", &[])],
                input(f),
                null.map_or(Output::Capture, Output::File),
            );
            1
        }
    }
}

/// bash's check_binary_file, for a file the kernel wouldn't run: an ELF
/// header, or a NUL in its first line (its first two after a #!), in the
/// first 80 bytes. Such a file is not run as a script.
fn binary_file(prog: &OsStr) -> bool {
    use std::io::Read;
    let mut sample = Vec::new();
    if let Ok(f) = File::open(prog) {
        let _ = f.take(80).read_to_end(&mut sample);
    }
    if sample.starts_with(b"\x7fELF") {
        return true;
    }
    let mut lines = if sample.starts_with(b"#!") { 2 } else { 1 };
    for &c in &sample {
        if c == b'\n' {
            lines -= 1;
            if lines == 0 {
                return false;
            }
        }
        if c == 0 {
            return true;
        }
    }
    false
}

/// `"$prog" args...` as bash runs a path: a file with no #! line as a bash
/// script (unless it looks binary: 126), a folder "Is a directory" (126).
/// Its status.
fn run_prog(prog: &OsStr, args: &[OsString]) -> i32 {
    common::flush();
    match std::process::Command::new(prog).args(args).status() {
        Ok(st) => run::code(st),
        Err(e) if e.raw_os_error() == Some(libc::ENOEXEC) && binary_file(prog) => {
            eprintln!("pulsar: {}: cannot execute binary file: {}", prog.to_string_lossy(), common::strerror(&e));
            126
        }
        Err(e) if e.raw_os_error() == Some(libc::ENOEXEC) => run::status(Command::new("bash").arg(prog).args(args)),
        Err(e) => {
            let p = prog.to_string_lossy();
            if e.kind() != std::io::ErrorKind::NotFound && common::is_dir(&p) {
                eprintln!("pulsar: {p}: Is a directory");
                126
            } else {
                run::not_started(prog, &e, false)
            }
        }
    }
}

/// `"$dir"/*` (with `dirs`, `"$dir"/*/`, each with its trailing slash): the
/// names not starting with a dot, sorted as bash sorts a glob.
fn glob(dir: &str, dirs: bool) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut v: Vec<String> = rd
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| !n.starts_with('.'))
        .map(|n| format!("{dir}/{n}"))
        .filter(|p| !dirs || common::is_dir(p))
        .map(|p| if dirs { format!("{p}/") } else { p })
        .collect();
    v.sort_by(|a, b| crate::disk::collate(a, b));
    v
}

/// bash's kill builtin's reading of a pid: legal_number, as test reads a
/// number (any isspace() before and after it: a pid file ending in \r or
/// \v is still that pid), and one that fits a pid_t.
fn pid_number(s: &[u8]) -> Option<i32> {
    i32::try_from(common::int_value(s)?).ok()
}

/// `kill -0 "$pid" 2>/dev/null`. A pid of -l or -L is kill's option to
/// list the signals, which succeeds: the app counts as running.
fn alive(pid: &str) -> bool {
    if pid == "-l" || pid == "-L" {
        return true;
    }
    match pid_number(pid.as_bytes()) {
        Some(p) => unsafe { libc::kill(p, 0) == 0 },
        None => false,
    }
}

/// Whether a Flatpak app is running: a live pid in one of its instance
/// directories (those of an app that exited can linger).
fn flatpak_app_running(app: &str) -> bool {
    let mut rt = common::env_str("XDG_RUNTIME_DIR");
    if rt.is_empty() {
        rt = format!("/run/user/{}", run::subst(&mut Command::new("id").arg("-u"), None, false).1);
    }
    let mut dirs = glob(&format!("{rt}/.flatpak"), true);
    if dirs.is_empty() {
        // a glob that matched nothing stays as it was written, and no file
        // has that name
        dirs.push(format!("{rt}/.flatpak/*/"));
    }
    for d in dirs {
        // grep -qx "name=$app": a line of the instance's info that is that
        let want = format!("name={app}");
        let named = std::fs::read(format!("{d}info")).is_ok_and(|b| b.split(|&c| c == b'\n').any(|l| l == want.as_bytes()));
        if !named {
            continue;
        }
        let (st, pid) = run::subst(&mut cmd("cat", &[&format!("{d}pid")]), None, true);
        if st != 0 {
            continue;
        }
        if !pid.is_empty() && alive(&pid) {
            return true;
        }
    }
    false
}

/// Whether a user override's PATH includes the directory.
fn override_path_has(f: &str, dir: &str) -> bool {
    let (st, p) = run::subst(&mut cmd("sed", &["-n", "s/^PATH=//p", f]), None, true);
    st == 0 && format!(":{p}:").contains(&format!(":{dir}:"))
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
                let (st, have) = hash_of(&dst);
                errexit(st);
                let recorded = run::subst(&mut cmd("cat", &[&sum]), None, false).1;
                ours = have == recorded;
            }
        }

        if uninstall {
            if ours {
                if dry {
                    out(&format!("would remove {dst}\n"));
                } else {
                    must("rm", &["-f", &dst, &sum]);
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
                    must("mkdir", &["-p", &rec]);
                    errexit(hash_to(&dst, &sum));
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
        must("mkdir", &["-p", &to, &rec]);
        must("install", &["-m", "0755", &src, &dst]);
        errexit(hash_to(&dst, &sum));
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
        if common::readable(&ov)
            && run::status(&mut cmd("grep", &["-q", "^PATH=", &ov])) == 0
            && run::status(&mut cmd("grep", &["-qx", &format!("PATH={path}"), &ov])) != 0
        {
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
        if run::status(&mut cmd("grep", &["-qsx", "org.freedesktop.Flatpak=talk", &ov])) == 0 {
            if dry {
                out(&format!(
                    "would take the host-command grant (org.freedesktop.Flatpak) out of your {label} override\n"
                ));
            } else {
                let (st, tmp) = run::subst(&mut cmd("mktemp", &[&format!("{ov}.XXXXXX")]), None, false);
                errexit(st);
                // grep -vx ... > "$tmp" || true
                if let Some(f) = redirect(&tmp) {
                    let mut g = cmd("grep", &["-vx", "org.freedesktop.Flatpak=talk", &ov]);
                    g.stdout(f);
                    run::status(&mut g);
                }
                // chmod && mv: only mv's failure ends the run
                if run::status(&mut cmd("chmod", &[&format!("--reference={ov}"), &tmp])) == 0 {
                    must("mv", &[&tmp, &ov]);
                }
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
        for f in glob(&ovdir, false) {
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
                    must("rm", &["-f", &dst]);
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
        errexit(run_prog(OsStr::new(&src), args));
        launch_wrappers(&lossy(args));
        exit(0);
    }
    if !rest.is_empty() {
        out("running the staged gamescale installer (offline, pinned)\n");
        // set -e: a failed install stops here, before gg lands beside nothing
        let mut a = pass.clone();
        a.push("--platform".into());
        a.extend(rest.iter().cloned());
        errexit(run_prog(OsStr::new(&src), &a));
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
                let mut r = OsString::from("r=");
                r.push(&args[0]);
                let mut awk = std::process::Command::new("awk");
                awk.arg("-v").arg(r).arg(RECIPE_HELP_AWK);
                let (st, _) = run::pipeline(
                    vec![Stage { cmd: awk, quiet: false }],
                    Input::Bytes(format!("{SETUP_HELP}\n").into_bytes()),
                    Output::Inherit,
                );
                if st != 0 {
                    die(&format!("unknown recipe: {recipe} (see: pulsar setup --help)"));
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
            must("mkdir", &["-p", &dir]);
            let dst = format!("{dir}/example.container");
            if common::exists(&dst) {
                out("example.container already exists; leaving it alone\n");
            } else {
                must("cp", &[tpl, &dst]);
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
