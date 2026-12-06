//! pulsar setup's tests: the binary run as a program, as tests/pulsar.bats
//! and tests/gg.bats run the CLI, each case named after the bats case it
//! stands for. The PATH is a folder of stand-ins (jq, id, distrobox,
//! systemctl, flatpak, the gamescale installer) and a folder of links to
//! the two tools the stand-ins and the cases need, never /usr/bin or /bin:
//! the recipes read and write their files themselves.
//! Every child runs with no core dumps; the recipes refuse root, so they run
//! as nobody (65534) when the tests run as root. apps and gamemode exec
//! fixed paths under /usr/libexec/pulsar with no override: their cases go
//! past the root check only where those paths are absent.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};

const BIN: &str = env!("CARGO_BIN_EXE_pulsar");

/// What the stand-ins run (sh) and a case's own live process (sleep).
const TOOLS: &[&str] = &["sh", "sleep"];

const HELP: &str = "usage: pulsar setup <recipe>

  apps        install the default Flatpaks (root)
  devbox      create the default distrobox, pulsar-dev
  gamemode    add every human account (uid 1000 and up, with a login shell) to the
              gamemode group, for renice (root)
  quadlet     copy the example quadlet to ~/.config/containers/systemd; enable podman auto-update
  gamescale   Steam and Faugus get gg, ggm and gamescale from the image. Run bare, this points an
              older Steam setup at the copies in the image and removes the ones Pulsar put in
              ~/.local/bin. --platform <name>: install for another Flatpak launcher (other
              flags go to the gamescale installer)
";

const STEAM_LAUNCH: &str = "Steam launch options:  gg %command%   (ggm %command% adds the MangoHud overlay)\n";
const STEAM_OV: &str = "com.valvesoftware.Steam";
const FAUGUS_OV: &str = "io.github.Faugus.faugus-launcher";

static N: AtomicU32 = AtomicU32::new(0);

fn root() -> bool {
    unsafe { libc::geteuid() == 0 }
}

struct T {
    dir: PathBuf,
    as_user: bool,
    env: Vec<(String, String)>,
}

struct R {
    status: i32,
    out: String,
    err: String,
}

fn write_exe(p: &Path, body: &str) {
    fs::write(p, body).unwrap();
    fs::set_permissions(p, fs::Permissions::from_mode(0o755)).unwrap();
}

fn find_tool(name: &str) -> Option<PathBuf> {
    ["/usr/bin", "/bin", "/usr/sbin", "/sbin"].iter().map(|d| Path::new(d).join(name)).find(|p| p.exists())
}

fn mode(p: &Path) -> u32 {
    fs::symlink_metadata(p).unwrap().permissions().mode() & 0o7777
}

impl T {
    fn new() -> T {
        let dir = std::env::temp_dir().join(format!("pulsar-setup-test.{}.{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        let _ = fs::remove_dir_all(&dir);
        for d in ["stub", "tools", "home", "image", "run"] {
            fs::create_dir_all(dir.join(d)).unwrap();
        }
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        for t in TOOLS {
            if let Some(p) = find_tool(t) {
                std::os::unix::fs::symlink(p, dir.join("tools").join(t)).unwrap();
            }
        }
        let mut t = T { dir, as_user: root(), env: Vec::new() };
        // needed (main's `need jq`), never run by setup
        t.stub("id", "#!/bin/sh\n[ \"$1\" = -u ] && { echo \"${FAKE_UID:-1000}\"; exit 0; }\nexit 1\n");
        // the image's gg and ggm, and its gamescale
        fs::write(t.p("image/gg"), "#!/bin/sh\n# the image gg\nexec gamescale gamemoderun \"$@\"\n").unwrap();
        fs::write(t.p("image/ggm"), "#!/bin/sh\n# the image ggm\nexec gg -m \"$@\"\n").unwrap();
        fs::write(t.p("image/gamescale"), "#!/bin/sh\n# the image gamescale\n").unwrap();
        // upstream's installer: what it was given, a line a run
        t.stub("install.sh", "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$INSTALLER_LOG\"\nexit \"${INSTALLER_EXIT:-0}\"\n");
        t.stub("flatpak", "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$FLATPAK_LOG\"\n");
        t.stub("systemctl", "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$SYSTEMCTL_LOG\"\n");
        t.stub("distrobox", "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$DISTROBOX_LOG\"\nexit \"${DISTROBOX_EXIT:-0}\"\n");
        let pairs = [
            ("PULSAR_LAUNCH_WRAPPERS", "image"),
            ("PULSAR_GAMESCALE_INSTALLER", "stub/install.sh"),
            ("PULSAR_GAMESCALE_SYSTEM", "image/gamescale"),
            ("INSTALLER_LOG", "installer"),
            ("FLATPAK_LOG", "flatpak"),
            ("SYSTEMCTL_LOG", "systemctl"),
            ("DISTROBOX_LOG", "distrobox"),
            ("XDG_RUNTIME_DIR", "run"),
        ];
        for (k, v) in pairs {
            let v = t.s(v);
            t.set(k, &v);
        }
        t
    }

    fn p(&self, rel: &str) -> PathBuf {
        self.dir.join(rel)
    }

    fn s(&self, rel: &str) -> String {
        self.p(rel).to_string_lossy().into_owned()
    }

    /// ~/.local/bin/<name>
    fn lb(&self, name: &str) -> PathBuf {
        self.p("home/.local/bin").join(name)
    }

    fn lbs(&self, name: &str) -> String {
        self.lb(name).to_string_lossy().into_owned()
    }

    fn ov(&self, app: &str) -> PathBuf {
        self.p("home/.local/share/flatpak/overrides").join(app)
    }

    fn stub(&self, name: &str, body: &str) {
        write_exe(&self.p("stub").join(name), body);
    }

    fn set(&mut self, k: &str, v: &str) {
        self.env.retain(|(a, _)| a != k);
        self.env.push((k.into(), v.into()));
    }

    fn unset(&mut self, k: &str) {
        self.env.retain(|(a, _)| a != k);
    }

    fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.p(rel)).unwrap_or_default()
    }

    fn write(&self, p: &Path, body: &str) {
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, body).unwrap();
    }

    /// nobody owns the test's folder, when the commands run as nobody
    fn own(&self) {
        if !self.as_user {
            return;
        }
        fn walk(p: &Path) {
            let c = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()).unwrap();
            unsafe { libc::lchown(c.as_ptr(), 65534, 65534) };
            if p.is_dir() && !p.is_symlink() {
                for e in fs::read_dir(p).unwrap().flatten() {
                    if e.file_name() != "tools" {
                        walk(&e.path());
                    }
                }
            }
        }
        walk(&self.dir);
    }

    fn cmd<S: AsRef<std::ffi::OsStr>>(&self, prog: S, args: &[&str]) -> Command {
        self.own();
        let mut c = Command::new(prog);
        c.args(args).env_clear();
        c.env("PATH", format!("{}:{}", self.s("stub"), self.s("tools")));
        c.env("HOME", self.s("home"));
        c.env("LANG", "C.UTF-8");
        for (k, v) in &self.env {
            c.env(k, v);
        }
        c.current_dir(&self.dir);
        let user = self.as_user;
        unsafe {
            c.pre_exec(move || {
                let none = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
                libc::setrlimit(libc::RLIMIT_CORE, &none);
                if user {
                    if libc::setgroups(0, std::ptr::null()) != 0 || libc::setgid(65534) != 0 || libc::setuid(65534) != 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                }
                Ok(())
            });
        }
        c
    }

    fn run(&self, args: &[&str]) -> R {
        let o = self.cmd(BIN, args).stdin(Stdio::null()).output().unwrap();
        R {
            status: o.status.code().unwrap_or(128 + std::os::unix::process::ExitStatusExt::signal(&o.status).unwrap_or(0)),
            out: String::from_utf8_lossy(&o.stdout).into_owned(),
            err: String::from_utf8_lossy(&o.stderr).into_owned(),
        }
    }

    fn ok(&self, args: &[&str]) -> String {
        let r = self.run(args);
        assert_eq!(r.status, 0, "{args:?}: {}{}", r.out, r.err);
        r.out
    }

    /// a Flatpak instance folder for the app, its pid the given one
    fn instance(&self, n: &str, app: &str, pid: &str) {
        self.write(&self.p("run/.flatpak").join(n).join("info"), &format!("[Application]\nname={app}\n"));
        self.write(&self.p("run/.flatpak").join(n).join("pid"), &format!("{pid}\n"));
    }

    /// an old setup: the copies installed for another launcher, and an
    /// override whose PATH ends in ~/.local/bin
    fn old_home(&self, app: &str, gamescale_too: bool) {
        self.ok(&["setup", "gamescale", "--platform", "lutris"]);
        if gamescale_too {
            fs::copy(self.p("image/gamescale"), self.lb("gamescale")).unwrap();
        }
        self.write(&self.ov(app), &format!("[Environment]\nPATH=/app/bin:/app/utils/bin:/usr/bin:{}\n", self.s("home/.local/bin")));
        let _ = fs::remove_file(self.p("installer"));
    }
}

impl Drop for T {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// The PATH rust/steam-grants sets for the app (steam or faugus): its
/// format! string, \-continued lines joined as Rust joins them, SANDBOX_BIN
/// filled in.
fn grant_path(app: &str) -> String {
    let src = include_str!("../../steam-grants/src/main.rs");
    let bin = src
        .lines()
        .find_map(|l| l.strip_prefix("const SANDBOX_BIN: &str = \"").and_then(|r| r.strip_suffix("\";")))
        .expect("SANDBOX_BIN");
    let start = src.find(&format!("let {app}_path = format!(")).expect("the app's path");
    let text = &src[start..];
    let text = &text[..text.find(");").unwrap()];
    let mut joined = String::new();
    let mut lines = text.split('\n');
    while let Some(l) = lines.next() {
        if let Some(head) = l.strip_suffix('\\') {
            joined.push_str(head);
            if let Some(next) = lines.next() {
                joined.push_str(next.trim_start());
                // a following continuation is handled by the loop
                while joined.ends_with('\\') {
                    joined.pop();
                    match lines.next() {
                        Some(n) => joined.push_str(n.trim_start()),
                        None => break,
                    }
                }
            }
        } else {
            joined.push_str(l);
            joined.push('\n');
        }
    }
    let q = joined.find('"').unwrap();
    let rest = &joined[q + 1..];
    rest[..rest.find('"').unwrap()].replace("{SANDBOX_BIN}", bin)
}

// ---------------------------------------------------------------------------
// tests/pulsar.bats: help, arguments, root and user
// ---------------------------------------------------------------------------

#[test]
fn help_after_a_subcommand_belongs_to_that_subcommand() {
    let t = T::new();
    for line in [vec!["setup", "--help"], vec!["setup"], vec!["setup", "-h"], vec!["setup", "help"], vec!["help", "setup"]] {
        let r = t.run(&line);
        assert_eq!((r.status, r.out.as_str(), r.err.as_str()), (0, HELP, ""), "{line:?}");
    }
    // nothing was handed to the bash CLI (there is none here)
    assert!(!t.run(&["setup", "--help"]).out.contains("pulsar rollback"));
}

#[test]
fn unknown_setup_recipe_fails() {
    let t = T::new();
    let r = t.run(&["setup", "not-a-recipe"]);
    assert_eq!((r.status, r.out.as_str()), (1, ""));
    assert_eq!(r.err, "pulsar: unknown recipe: not-a-recipe (see: pulsar setup --help)\n");
    // and its --help says the same
    let r = t.run(&["setup", "not-a-recipe", "--help"]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: unknown recipe: not-a-recipe (see: pulsar setup --help)\n"));
}

#[test]
fn commands_that_take_no_arguments_reject_them() {
    let t = T::new();
    let r = t.run(&["setup", "devbox", "extra"]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: 'setup devbox' takes no arguments (got: extra)\n"));
    // before the unknown recipe, as the bash checks them
    let r = t.run(&["setup", "bogus", "a", "b"]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: 'setup bogus' takes no arguments (got: a b)\n"));
    assert!(!t.p("distrobox").exists());
}

#[test]
fn setup_help_lists_the_recipes_and_a_recipes_help_runs_nothing() {
    let t = T::new();
    let r = t.run(&["setup", "devbox", "--help"]);
    assert_eq!((r.status, r.out.as_str()), (0, "pulsar setup devbox      create the default distrobox, pulsar-dev\n"));
    assert!(!t.p("distrobox").exists());
    // every line whose first word is the recipe
    let r = t.run(&["setup", "gamemode", "-h"]);
    assert_eq!(
        r.out,
        "pulsar setup gamemode    add every human account (uid 1000 and up, with a login shell) to the\npulsar setup gamemode group, for renice (root)\n"
    );
    let r = t.run(&["setup", "older", "--help"]);
    assert_eq!((r.status, r.out.as_str()), (0, "pulsar setup older Steam setup at the copies in the image and removes the ones Pulsar put in\n"));
    assert_eq!(t.run(&["setup", "quadlet", "--help"]).status, 0);
    let r = t.run(&["setup", "quadlet"]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: no quadlet template at /usr/share/pulsar/templates/example.container\n"));
}

#[test]
fn setup_has_no_json_output() {
    let t = T::new();
    for line in [vec!["--json", "setup", "quadlet"], vec!["setup", "--json"]] {
        let r = t.run(&line);
        assert_eq!((r.status, r.err.as_str()), (1, "pulsar: 'setup' has no --json output\n"), "{line:?}");
    }
}

#[test]
fn root_only_commands_refuse_to_run_as_a_normal_user() {
    let t = T::new();
    for c in ["apps", "gamemode"] {
        let r = t.run(&["setup", c]);
        assert_eq!(r.status, 1, "{c}");
        assert_eq!(r.err, format!("pulsar: 'setup {c}' needs root. Run: sudo pulsar setup {c}\n"));
    }
}

#[test]
fn root_recipes_need_their_programs_staged() {
    // past the root check (id says 0) only where the real programs are not
    let mut t = T::new();
    t.set("FAKE_UID", "0");
    if !Path::new("/usr/libexec/pulsar/flatpak-defaults").exists() {
        let r = t.run(&["setup", "apps"]);
        assert_eq!(
            (r.status, r.err.as_str()),
            (1, "pulsar: flatpak-defaults is not staged in this image (/usr/libexec/pulsar/flatpak-defaults)\n")
        );
        fs::remove_file(t.p("stub/flatpak")).unwrap();
        let r = t.run(&["setup", "apps"]);
        assert_eq!(r.err, "pulsar: required tool not found: flatpak\n");
    }
    if !Path::new("/usr/libexec/pulsar/gamemode-group").exists() {
        let r = t.run(&["setup", "gamemode"]);
        assert_eq!(
            (r.status, r.err.as_str()),
            (1, "pulsar: gamemode-group is not staged in this image (/usr/libexec/pulsar/gamemode-group)\n")
        );
    }
}

#[test]
fn setup_recipes_refuse_to_run_as_root() {
    let mut t = T::new();
    t.set("FAKE_UID", "0");
    for c in ["quadlet", "devbox", "gamescale"] {
        let r = t.run(&["setup", c]);
        assert_eq!(r.status, 1, "{c}");
        assert_eq!(r.err, format!("pulsar: 'setup {c}' configures your session, so run it without sudo\n"));
    }
    assert!(!t.p("installer").exists() && !t.p("distrobox").exists() && !t.p("systemctl").exists());
}

#[test]
fn devbox_and_quadlet_use_the_images_files() {
    let t = T::new();
    let ini = "/usr/share/pulsar/distrobox.ini";
    let r = t.run(&["setup", "devbox"]);
    if Path::new(ini).exists() {
        assert_eq!(r.status, 0);
        assert_eq!(t.read("distrobox"), format!("assemble create --file {ini}\n"));
    } else {
        assert_eq!((r.status, r.err.as_str()), (1, format!("pulsar: no distrobox manifest at {ini}\n").as_str()));
    }
    let tpl = "/usr/share/pulsar/templates/example.container";
    let r = t.run(&["setup", "quadlet"]);
    if Path::new(tpl).exists() {
        let dir = t.s("home/.config/containers/systemd");
        assert_eq!(
            r.out,
            format!("copied template to {dir}/example.container\nedit it, then: systemctl --user start example\n")
        );
        assert_eq!(t.read("systemctl"), "--user daemon-reload\n--user enable --now podman-auto-update.timer\n");
        let r = t.run(&["setup", "quadlet"]);
        assert!(r.out.starts_with("example.container already exists; leaving it alone\n"));
    } else {
        assert_eq!((r.status, r.err.as_str()), (1, format!("pulsar: no quadlet template at {tpl}\n").as_str()));
        assert!(!t.p("systemctl").exists());
    }
}

#[test]
fn devbox_needs_distrobox() {
    let t = T::new();
    fs::remove_file(t.p("stub/distrobox")).unwrap();
    let r = t.run(&["setup", "devbox"]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: required tool not found: distrobox\n"));
}

// ---------------------------------------------------------------------------
// tests/gg.bats: setup gamescale, gg and ggm beside gamescale
// ---------------------------------------------------------------------------

#[test]
fn setup_gamescale_installs_gg_and_ggm_beside_gamescale() {
    let t = T::new();
    let out = t.ok(&["setup", "gamescale", "--platform", "lutris"]);
    assert_eq!(t.read("installer"), "--platform lutris\n");
    assert_eq!(
        out,
        format!(
            "running the staged gamescale installer (offline, pinned)\ninstalled {}\ninstalled {}\n{STEAM_LAUNCH}",
            t.lbs("gg"),
            t.lbs("ggm")
        )
    );
    for w in ["gg", "ggm"] {
        assert_eq!(fs::read(t.lb(w)).unwrap(), fs::read(t.p("image").join(w)).unwrap());
        assert_eq!(mode(&t.lb(w)), 0o755);
        // the SHA-256 of what it installed, a line of hex
        let want: String = {
            use sha2::Digest;
            sha2::Sha256::digest(fs::read(t.lb(w)).unwrap()).iter().map(|b| format!("{b:02x}")).collect()
        };
        let rec = t.read(&format!("home/.local/state/pulsar/launch-wrappers/{w}.sha256"));
        assert_eq!(rec.len(), 65, "{rec:?}");
        assert!(rec.ends_with('\n') && rec[..64].bytes().all(|b| b.is_ascii_hexdigit()));
        assert_eq!(rec, format!("{want}\n"));
    }
}

#[test]
fn setup_gamescale_someones_own_gg_is_left_byte_identical() {
    let t = T::new();
    t.write(&t.lb("gg"), "#!/bin/sh\n# mine\nexec gamescale -x \"$@\"\n");
    fs::set_permissions(t.lb("gg"), fs::Permissions::from_mode(0o700)).unwrap();
    let out = t.ok(&["setup", "gamescale", "--platform", "lutris"]);
    assert_eq!(t.read("home/.local/bin/gg"), "#!/bin/sh\n# mine\nexec gamescale -x \"$@\"\n");
    assert_eq!(mode(&t.lb("gg")), 0o700);
    assert!(out.contains(&format!("left {} alone: it is your own and differs from {}\n", t.lbs("gg"), t.s("image/gg"))));
    // and the one that was not taken still arrives
    assert_eq!(fs::read(t.lb("ggm")).unwrap(), fs::read(t.p("image/ggm")).unwrap());
}

#[test]
fn setup_gamescale_a_symlink_named_gg_is_the_users_and_stays_a_symlink() {
    let t = T::new();
    fs::copy(t.p("image/gg"), t.p("elsewhere")).unwrap();
    fs::create_dir_all(t.p("home/.local/bin")).unwrap();
    std::os::unix::fs::symlink(t.p("elsewhere"), t.lb("gg")).unwrap();
    t.ok(&["setup", "gamescale", "--platform", "lutris"]);
    assert_eq!(fs::read_link(t.lb("gg")).unwrap(), t.p("elsewhere"));
}

#[test]
fn setup_gamescale_an_identical_gg_is_fine_and_rerunning_changes_nothing() {
    let t = T::new();
    t.write(&t.lb("gg"), &t.read("image/gg"));
    let out = t.ok(&["setup", "gamescale", "--platform", "lutris"]);
    assert!(out.contains(&format!("{} is current\n", t.lbs("gg"))), "{out}");
    assert!(!out.contains("alone"));
    // adopted: its hash is recorded
    assert!(t.p("home/.local/state/pulsar/launch-wrappers/gg.sha256").exists());
    let out = t.ok(&["setup", "gamescale", "--platform", "lutris"]);
    assert!(out.contains(&format!("{} is current\n{} is current\n", t.lbs("gg"), t.lbs("ggm"))), "{out}");
    assert!(out.ends_with(STEAM_LAUNCH));
}

#[test]
fn setup_gamescale_the_copy_it_installed_is_updated_when_the_images_changes() {
    let t = T::new();
    t.ok(&["setup", "gamescale", "--platform", "lutris"]);
    let mut f = fs::OpenOptions::new().append(true).open(t.p("image/gg")).unwrap();
    std::io::Write::write_all(&mut f, b"# fixed upstream\n").unwrap();
    let out = t.ok(&["setup", "gamescale", "--platform", "lutris"]);
    assert_eq!(fs::read(t.lb("gg")).unwrap(), fs::read(t.p("image/gg")).unwrap());
    assert!(out.contains(&format!("installed {}\n", t.lbs("gg"))), "{out}");
}

#[test]
fn setup_gamescale_a_copy_edited_after_install_is_the_users_now() {
    let t = T::new();
    t.ok(&["setup", "gamescale", "--platform", "lutris"]);
    let mine = format!("{}# my tweak\n", t.read("home/.local/bin/gg"));
    fs::write(t.lb("gg"), &mine).unwrap();
    let mut f = fs::OpenOptions::new().append(true).open(t.p("image/gg")).unwrap();
    std::io::Write::write_all(&mut f, b"# fixed upstream\n").unwrap();
    let out = t.ok(&["setup", "gamescale", "--platform", "lutris"]);
    assert_eq!(t.read("home/.local/bin/gg"), mine);
    assert!(out.contains(&format!("left {} alone", t.lbs("gg"))));
}

#[test]
fn setup_gamescale_a_failed_install_puts_nothing_in_local_bin() {
    let mut t = T::new();
    t.set("INSTALLER_EXIT", "3");
    let r = t.run(&["setup", "gamescale", "--platform", "lutris"]);
    // set -e: the installer's own status
    assert_eq!((r.status, r.out.as_str()), (3, "running the staged gamescale installer (offline, pinned)\n"));
    assert!(!t.lb("gg").exists() && !t.lb("ggm").exists());
}

#[test]
fn setup_gamescale_dry_run_and_help_write_nothing() {
    let t = T::new();
    let out = t.ok(&["setup", "gamescale", "--dry-run", "--platform", "lutris"]);
    assert_eq!(t.read("installer"), "--dry-run --platform lutris\n");
    assert!(out.contains(&format!("would install {}\n", t.lbs("gg"))));
    assert!(!out.contains("Steam launch options"));
    assert!(!t.lb("gg").exists());
    let out = t.ok(&["setup", "gamescale", "--help"]);
    assert_eq!(out, "running the staged gamescale installer (offline, pinned)\n");
    assert_eq!(t.read("installer"), "--dry-run --platform lutris\n--help\n");
    assert!(!t.lb("gg").exists());
    assert!(!t.p("home/.local/state").exists());
}

#[test]
fn setup_gamescale_gamescale_bindir_moves_gg_with_gamescale() {
    let mut t = T::new();
    let to = t.s("home/games/bin");
    t.set("GAMESCALE_BINDIR", &to);
    t.ok(&["setup", "gamescale", "--platform", "lutris"]);
    assert_eq!(fs::read(t.p("home/games/bin/gg")).unwrap(), fs::read(t.p("image/gg")).unwrap());
    assert!(!t.lb("gg").exists());
}

#[test]
fn setup_gamescale_uninstall_removes_its_own_copies_never_the_users() {
    let t = T::new();
    t.ok(&["setup", "gamescale", "--platform", "lutris"]);
    fs::write(t.lb("gg"), "#!/bin/sh\n# mine\n").unwrap();
    let out = t.ok(&["setup", "gamescale", "--uninstall"]);
    assert_eq!(
        out,
        format!(
            "running the staged gamescale installer (offline, pinned)\nleft {}: it is not the copy Pulsar installed\nremoved {}\n",
            t.lbs("gg"),
            t.lbs("ggm")
        )
    );
    assert_eq!(t.read("installer"), "--platform lutris\n--uninstall\n");
    assert!(!t.lb("ggm").exists());
    assert!(!t.p("home/.local/state/pulsar/launch-wrappers/ggm.sha256").exists());
    assert_eq!(t.read("home/.local/bin/gg"), "#!/bin/sh\n# mine\n");
}

#[test]
fn setup_gamescale_all_goes_to_the_installer_whole() {
    let t = T::new();
    let out = t.ok(&["setup", "gamescale", "--platform", "steam", "all", "-n"]);
    assert_eq!(t.read("installer"), "--platform steam all -n\n");
    assert!(out.contains(&format!("would install {}\n", t.lbs("gg"))), "{out}");
    assert!(!out.contains("nothing to install"));
}

#[test]
fn setup_gamescale_an_installer_that_isnt_there() {
    let mut t = T::new();
    t.set("PULSAR_GAMESCALE_INSTALLER", "/nonexistent/install.sh");
    let r = t.run(&["setup", "gamescale"]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: gamescale is not staged in this image (/nonexistent/install.sh)\n"));
}

// ---------------------------------------------------------------------------
// Steam and Faugus: nothing to install; an older home setup moves over
// ---------------------------------------------------------------------------

#[test]
fn steam_grants_setup_migrates_to_the_same_path_the_grant_sets() {
    let steam = grant_path("steam");
    let faugus = grant_path("faugus");
    assert!(steam.starts_with("/app/bin:") && steam.ends_with(":/run/host/usr/lib/pulsar/sandbox-bin"), "{steam}");
    assert!(faugus.contains("/OBSVkCapture/bin:"), "{faugus}");
    let t = T::new();
    t.old_home(STEAM_OV, false);
    t.write(&t.ov(FAUGUS_OV), &format!("[Environment]\nPATH=/usr/bin:{}\n", t.s("home/.local/bin")));
    t.ok(&["setup", "gamescale", "--platform", "steam", "faugus"]);
    assert_eq!(
        t.read("flatpak"),
        format!("override --user --env=PATH={steam} {STEAM_OV}\noverride --user --env=PATH={faugus} {FAUGUS_OV}\n")
    );
}

#[test]
fn setup_gamescale_steam_alone_installs_nothing() {
    let t = T::new();
    let out = t.ok(&["setup", "gamescale"]);
    assert_eq!(out, format!("Steam: gg, ggm and gamescale come with the image; nothing to install\n{STEAM_LAUNCH}"));
    assert!(!t.p("installer").exists() && !t.lb("gg").exists() && !t.lb("gamescale").exists());
    assert!(!t.p("flatpak").exists());
    assert_eq!(t.ok(&["setup", "gamescale", "--platform", "steam"]), out);
    assert_eq!(t.ok(&["setup", "gamescale", "--platform", "com.valvesoftware.Steam"]), out);
    assert!(!t.p("installer").exists());
}

#[test]
fn setup_gamescale_an_old_steam_setup_moves_to_the_image_copies() {
    let t = T::new();
    t.old_home(STEAM_OV, true);
    let out = t.ok(&["setup", "gamescale"]);
    assert_eq!(t.read("flatpak"), format!("override --user --env=PATH={} {STEAM_OV}\n", grant_path("steam")));
    assert_eq!(
        out,
        format!(
            "Steam: gg, ggm and gamescale come with the image; nothing to install\n\
             pointed the PATH in your Steam override at the image copies\n\
             removed {}\nremoved {}\nremoved {}\n{STEAM_LAUNCH}",
            t.lbs("gg"),
            t.lbs("ggm"),
            t.lbs("gamescale")
        )
    );
    assert!(!t.lb("gg").exists() && !t.lb("ggm").exists() && !t.lb("gamescale").exists());
    assert!(!t.p("installer").exists());
}

#[test]
fn setup_gamescale_a_running_steam_keeps_its_old_copies_until_it_restarts() {
    let t = T::new();
    t.old_home(STEAM_OV, false);
    // Steam, alive (a process of the same user), and a stale instance
    let mut sleeper = t.cmd(t.p("tools/sleep"), &["30"]).spawn().unwrap();
    t.instance("1", STEAM_OV, &sleeper.id().to_string());
    t.instance("2", STEAM_OV, "999999999");
    let out = t.ok(&["setup", "gamescale"]);
    assert_eq!(t.read("flatpak"), format!("override --user --env=PATH={} {STEAM_OV}\n", grant_path("steam")));
    assert!(t.lb("gg").exists() && t.lb("ggm").exists());
    assert!(
        out.contains(&format!(
            "Steam is open and still uses the copies in {}. Quit Steam (Steam menu > Exit) and open it again;\n\
             it uses the image copies from then on. Run pulsar setup gamescale again afterwards to remove the old copies.\n",
            t.s("home/.local/bin")
        )),
        "{out}"
    );
    // once Steam has exited (its pid gone), the same run removes them
    let _ = sleeper.kill();
    let _ = sleeper.wait();
    t.instance("1", STEAM_OV, "999999999");
    let out = t.ok(&["setup", "gamescale"]);
    assert!(!out.contains("is open"), "{out}");
    assert!(!t.lb("gg").exists() && !t.lb("ggm").exists());
}

#[test]
fn setup_gamescale_a_pid_that_isnt_a_number_is_no_app() {
    // kill -0 reads it as bash's kill builtin does: a number, white space
    // around it allowed, nothing else
    let t = T::new();
    t.old_home(STEAM_OV, false);
    let mut sleeper = t.cmd(t.p("tools/sleep"), &["30"]).spawn().unwrap();
    let pid = sleeper.id();
    // another app's instance, alive, is not Steam
    t.instance("1", FAUGUS_OV, &pid.to_string());
    t.instance("2", STEAM_OV, &format!("{pid}x"));
    t.instance("3", STEAM_OV, "");
    let out = t.ok(&["setup", "gamescale"]);
    let _ = sleeper.kill();
    let _ = sleeper.wait();
    assert!(!out.contains("is open"), "{out}");
    assert!(!t.lb("gg").exists() && !t.lb("ggm").exists());
}

#[test]
fn setup_gamescale_takes_the_old_installers_flatpak_grant_out_of_steams_and_faugus_s_user_overrides() {
    let t = T::new();
    let (steam, faugus) = (grant_path("steam"), grant_path("faugus"));
    t.write(&t.ov(STEAM_OV), &format!("[Session Bus Policy]\norg.freedesktop.Flatpak=talk\n\n[Environment]\nPATH={steam}\n"));
    t.write(&t.ov(FAUGUS_OV), &format!("[Session Bus Policy]\norg.freedesktop.Flatpak=talk\n\n[Environment]\nPATH={faugus}\n"));
    fs::set_permissions(t.ov(STEAM_OV), fs::Permissions::from_mode(0o640)).unwrap();
    let out = t.ok(&["setup", "gamescale", "--platform", "steam", "faugus", "--dry-run"]);
    assert!(out.contains("would take the host-command grant (org.freedesktop.Flatpak) out of your Steam override\n"));
    assert!(out.contains("would take the host-command grant (org.freedesktop.Flatpak) out of your Faugus override\n"));
    assert!(t.read("home/.local/share/flatpak/overrides/com.valvesoftware.Steam").contains("Flatpak=talk"));
    let out = t.ok(&["setup", "gamescale", "--platform", "steam", "faugus"]);
    assert!(out.contains(
        "took the host-command grant (org.freedesktop.Flatpak) out of your Faugus override; gamescale uses its broker\n"
    ));
    assert_eq!(
        fs::read_to_string(t.ov(STEAM_OV)).unwrap(),
        format!("[Session Bus Policy]\n\n[Environment]\nPATH={steam}\n")
    );
    assert_eq!(
        fs::read_to_string(t.ov(FAUGUS_OV)).unwrap(),
        format!("[Session Bus Policy]\n\n[Environment]\nPATH={faugus}\n")
    );
    // the override keeps its mode, and no temp file is left
    assert_eq!(mode(&t.ov(STEAM_OV)), 0o640);
    assert_eq!(fs::read_dir(t.p("home/.local/share/flatpak/overrides")).unwrap().count(), 2);
    assert!(!t.p("flatpak").exists());
    // only the grant's line goes: a last line with no newline stays as it is,
    // and a longer line that holds the grant is not it
    t.write(&t.ov(STEAM_OV), &format!("[Session Bus Policy]\norg.freedesktop.Flatpak=talk\norg.freedesktop.Flatpak=talk \nPATH={steam}"));
    t.ok(&["setup", "gamescale"]);
    assert_eq!(
        fs::read_to_string(t.ov(STEAM_OV)).unwrap(),
        format!("[Session Bus Policy]\norg.freedesktop.Flatpak=talk \nPATH={steam}")
    );
}

#[test]
fn setup_gamescale_steams_migration_leaves_the_users_own_files() {
    let t = T::new();
    t.write(&t.lb("gg"), "#!/bin/sh\n# mine\n");
    t.write(&t.lb("gamescale"), "#!/bin/sh\n# an older gamescale\n");
    let out = t.ok(&["setup", "gamescale"]);
    assert_eq!(t.read("home/.local/bin/gg"), "#!/bin/sh\n# mine\n");
    assert_eq!(t.read("home/.local/bin/gamescale"), "#!/bin/sh\n# an older gamescale\n");
    assert!(out.contains(&format!("left {}: it is not the copy Pulsar installed\n", t.lbs("gg"))));
    assert!(out.contains(&format!(
        "left {}: it differs from the image copy; remove it if Pulsar put it there\n",
        t.lbs("gamescale")
    )));
}

#[test]
fn setup_gamescale_an_override_already_on_the_image_path_is_not_rewritten() {
    let t = T::new();
    t.write(&t.ov(STEAM_OV), &format!("[Environment]\nPATH={}\n", grant_path("steam")));
    t.ok(&["setup", "gamescale"]);
    assert!(!t.p("flatpak").exists());
}

#[test]
fn setup_gamescale_steam_with_another_launcher_grants_only_the_other_and_keeps_gg() {
    let t = T::new();
    let out = t.ok(&["setup", "gamescale", "--platform", "steam", "lutris"]);
    assert_eq!(t.read("installer"), "--platform lutris\n");
    assert_eq!(fs::read(t.lb("gg")).unwrap(), fs::read(t.p("image/gg")).unwrap());
    assert!(out.ends_with(&format!(
        "Steam: gg, ggm and gamescale come with the image; nothing to install\n{STEAM_LAUNCH}"
    )));
}

#[test]
fn setup_gamescale_dry_run_changes_nothing_for_steam() {
    let t = T::new();
    t.ok(&["setup", "gamescale", "--platform", "lutris"]);
    t.write(&t.ov(STEAM_OV), &format!("[Environment]\nPATH=/usr/bin:{}\n", t.s("home/.local/bin")));
    let out = t.ok(&["setup", "gamescale", "--dry-run"]);
    assert_eq!(
        out,
        format!(
            "Steam: gg, ggm and gamescale come with the image; nothing to install\n\
             would point the PATH in your Steam override at the image copies\n\
             would remove {}\nwould remove {}\n{STEAM_LAUNCH}",
            t.lbs("gg"),
            t.lbs("ggm")
        )
    );
    assert!(t.lb("gg").exists());
    assert!(!t.p("flatpak").exists());
}

#[test]
fn setup_gamescale_faugus_installs_nothing_and_moves_to_the_image_copies() {
    let t = T::new();
    t.write(&t.ov(FAUGUS_OV), &format!("[Environment]\nPATH=/app/bin:/usr/bin:{}\n", t.s("home/.local/bin")));
    let out = t.ok(&["setup", "gamescale", "--platform", "faugus"]);
    assert!(!t.p("installer").exists() && !t.lb("gamescale").exists());
    assert_eq!(t.read("flatpak"), format!("override --user --env=PATH={} {FAUGUS_OV}\n", grant_path("faugus")));
    assert!(out.ends_with("Faugus launch arguments:  gg   (ggm adds the MangoHud overlay)\n"), "{out}");
    assert!(out.starts_with("Faugus: gg, ggm and gamescale come with the image; nothing to install\n"));
}

#[test]
fn setup_gamescale_the_copies_stay_while_another_apps_override_still_runs_them() {
    let t = T::new();
    t.old_home(STEAM_OV, true);
    t.write(&t.ov(FAUGUS_OV), &format!("[Environment]\nPATH=/app/bin:/usr/bin:{}\n", t.s("home/.local/bin")));
    // and one more, sorted after it, that also runs them
    t.write(&t.ov("org.other.App"), &format!("[Environment]\nPATH={}\n", t.s("home/.local/bin")));
    // Steam alone moves Steam, and leaves the others their copies
    let out = t.ok(&["setup", "gamescale"]);
    assert!(t.lb("gg").exists() && t.lb("ggm").exists() && t.lb("gamescale").exists());
    assert!(
        out.contains(&format!(
            "left the copies in {}: {FAUGUS_OV} org.other.App still runs them from there\n",
            t.s("home/.local/bin")
        )),
        "{out}"
    );
    // moving both still leaves the third's
    fs::remove_file(t.ov("org.other.App")).unwrap();
    t.ok(&["setup", "gamescale", "--platform", "steam", "faugus"]);
    assert!(!t.lb("gg").exists() && !t.lb("ggm").exists() && !t.lb("gamescale").exists());
}

#[test]
fn setup_gamescale_a_running_faugus_keeps_its_old_copies_until_it_restarts() {
    let t = T::new();
    t.ok(&["setup", "gamescale", "--platform", "lutris"]);
    let mut sleeper = t.cmd(t.p("tools/sleep"), &["30"]).spawn().unwrap();
    t.instance("1", FAUGUS_OV, &format!(" {} ", sleeper.id()));
    let out = t.ok(&["setup", "gamescale", "--platform", "faugus"]);
    let _ = sleeper.kill();
    let _ = sleeper.wait();
    assert!(t.lb("gg").exists() && t.lb("ggm").exists());
    assert!(out.contains("Quit Faugus and any game it started and open it again"), "{out}");
}

#[test]
fn setup_gamescale_a_platform_listed_twice_is_said_twice() {
    let mut t = T::new();
    // the runtime folder from id -u: one no machine has
    t.unset("XDG_RUNTIME_DIR");
    t.set("FAKE_UID", "4242424");
    let out = t.ok(&["setup", "gamescale", "--platform", "steam", "steam"]);
    let line = "Steam: gg, ggm and gamescale come with the image; nothing to install\n";
    assert_eq!(out, format!("{line}{line}{STEAM_LAUNCH}{STEAM_LAUNCH}"));
    // and a --platform naming none runs nothing at all
    assert_eq!(t.ok(&["setup", "gamescale", "--platform"]), "");
    assert!(!t.p("installer").exists());
}

#[test]
fn setup_gamescale_a_pid_file_read_as_kill_reads_it() {
    // kill -0 "$pid": the number with any isspace() after it (bash's
    // legal_number), so a pid file ending in \r, \v, \f or a newline and
    // a blank is still that live pid, and the copies stay while it runs
    let t = T::new();
    t.old_home(STEAM_OV, false);
    let mut sleeper = t.cmd(t.p("tools/sleep"), &["30"]).spawn().unwrap();
    let pid = sleeper.id();
    for end in ["\r", "\n \n", "\x0b", "\x0c", "\r\n", " \t"] {
        t.instance("1", STEAM_OV, &format!("{pid}{end}"));
        let out = t.ok(&["setup", "gamescale"]);
        assert!(out.contains("Steam is open and still uses the copies"), "{end:?}: {out}");
        assert!(t.lb("gg").exists() && t.lb("ggm").exists(), "{end:?}");
    }
    // kill's -l (list the signals) succeeds: running
    t.instance("1", STEAM_OV, "-l");
    let out = t.ok(&["setup", "gamescale"]);
    assert!(out.contains("Steam is open"), "{out}");
    // a space past ASCII is no blank to test: no number, no app
    t.instance("1", STEAM_OV, &format!("{pid}\u{a0}"));
    let out = t.ok(&["setup", "gamescale"]);
    let _ = sleeper.kill();
    let _ = sleeper.wait();
    assert!(!out.contains("is open"), "{out}");
    assert!(!t.lb("gg").exists() && !t.lb("ggm").exists());
}

#[test]
fn setup_gamescale_no_instance_folders_is_an_app_that_is_not_open() {
    // no instance folder at all: nothing is running, the old copies go,
    // and no grep is run to find any of it out
    let mut t = T::new();
    t.old_home(STEAM_OV, false);
    t.stub("grep", "#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$GREP_LOG\"\nexit 2\n");
    let log = t.s("grep.log");
    t.set("GREP_LOG", &log);
    let out = t.ok(&["setup", "gamescale"]);
    assert!(!out.contains("is open"), "{out}");
    assert!(out.contains("pointed the PATH in your Steam override at the image copies\n"), "{out}");
    assert!(!t.lb("gg").exists() && !t.lb("ggm").exists());
    assert!(!t.p("grep.log").exists(), "{}", t.read("grep.log"));
}

#[test]
fn setup_gamescale_an_installer_the_kernel_wont_run() {
    // a file with no #! line is not run through a shell: 126, and one line
    // says why
    let mut t = T::new();
    let inst = t.p("stub/bin-install.sh");
    fs::write(&inst, b"echo bin\0ary\n").unwrap();
    fs::set_permissions(&inst, fs::Permissions::from_mode(0o755)).unwrap();
    let p = t.s("stub/bin-install.sh");
    t.set("PULSAR_GAMESCALE_INSTALLER", &p);
    let r = t.run(&["setup", "gamescale", "--platform", "heroic"]);
    assert_eq!(r.status, 126, "{}{}", r.out, r.err);
    assert_eq!(r.err, format!("pulsar: can't run {p}: Exec format error (os error 8)\n"));
    assert!(!t.lb("gg").exists());
    // one that reads as a script is no different
    fs::write(&inst, b"printf 'ran %s\\n' \"$*\"\n").unwrap();
    let r = t.run(&["setup", "gamescale", "--platform", "heroic"]);
    assert_eq!(r.status, 126, "{}{}", r.out, r.err);
    assert_eq!(r.err, format!("pulsar: can't run {p}: Exec format error (os error 8)\n"));
    assert!(!r.out.contains("ran "), "{}", r.out);
    assert!(!t.lb("gg").exists());
}

#[test]
fn root_and_session_checks_read_id_as_test_does() {
    // [ "$(id -u)" -eq 0 ]: ASCII blanks around the number only; a space
    // past ASCII (U+00A0) is no number, test says so, and the check fails
    let mut t = T::new();
    for uid in ["0\u{a0}", "\u{a0}0"] {
        t.set("FAKE_UID", uid);
        for c in ["apps", "gamemode"] {
            let r = t.run(&["setup", c]);
            assert_eq!(
                (r.status, r.err.clone()),
                (1, format!("pulsar: {uid}: not a number\npulsar: 'setup {c}' needs root. Run: sudo pulsar setup {c}\n"))
            );
        }
    }
    for uid in ["1000\u{a0}", "\u{a0}1000"] {
        t.set("FAKE_UID", uid);
        for c in ["quadlet", "devbox", "gamescale"] {
            let r = t.run(&["setup", c]);
            assert_eq!(
                (r.status, r.err.clone()),
                (
                    1,
                    format!("pulsar: {uid}: not a number\npulsar: 'setup {c}' configures your session, so run it without sudo\n")
                )
            );
        }
    }
    assert!(!t.p("installer").exists() && !t.p("distrobox").exists() && !t.p("systemctl").exists());
    // ASCII blanks are fine: past the check
    t.set("FAKE_UID", "1000\r");
    let r = t.run(&["setup", "gamescale", "--platform", "heroic"]);
    assert_eq!(r.status, 0, "{}{}", r.out, r.err);
    assert!(t.p("installer").exists());
}
