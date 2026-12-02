//! The cases of tests/doc-portal-watch.bats, run against the binary.
//!
//! The bug these exist for: xdg-document-portal 1.22.1 deadlocked on cherenkov
//! on 2026-10-04 and again 2026-10-21 (document_add_full re-entered through
//! app_has_file_access's nested main loop), and before that lost its mount
//! twice. Either way every Flatpak app handed a file hung until someone
//! restarted the portal by hand.
//!
//! Pinned here: a healthy or not-yet-started portal is left alone; a missing
//! mount and an unanswered GetMountPoint each restart it, by SIGKILL and then
//! a start, never a plain stop (TERM is ignored while deadlocked); its stacks
//! are saved before the kill; and the apps that were running are named, by
//! their launchers' names, since they keep a dead view of the mount until
//! reopened. Only the notification's button closes them, and only by asking
//! each one through its own quit action: one that quits is started again, one
//! that does not (a save prompt) or cannot be asked is left open and named.
//! Nothing is ever killed.
//!
//! systemctl, systemd-run, gdbus, flatpak, gio, notify-send and eu-stack are
//! stand-ins on PATH, the bats file's own; timeout is the real one, so the
//! hang test times out for real. systemd-run runs the transient unit's command
//! in place, so the button's side is the real binary too. Each test has its
//! own folder and its own environment (cleared, then set), so nothing of the
//! caller's session, locale or bus reaches the binary. PATH is the stand-ins'
//! folder and a folder of links to the few harmless tools needed (TOOLS),
//! never /usr/bin, so no case can reach a real systemctl, flatpak or
//! notify-send.

use std::path::PathBuf;
use std::process::Command;
use std::time::Instant;

/// The program under test: the binary, or what PULSAR_DOC_PORTAL_WATCH names
/// (the original script, to check that these cases hold for it too).
fn bin() -> String {
    std::env::var("PULSAR_DOC_PORTAL_WATCH").unwrap_or_else(|_| env!("CARGO_BIN_EXE_doc-portal-watch").to_string())
}

const SYSTEMCTL: &str = r#"#!/usr/bin/env bash
echo "systemctl $*" >> "$LOG"
case "$2" in
  is-active) exit "${ACTIVE}" ;;
  show) [ -n "${SHOW_ERR:-}" ] && echo "$SHOW_ERR" >&2; echo 4242 ;;
  restart) exit "${RESTART_RC}" ;;
esac
"#;

const GDBUS: &str = r#"#!/usr/bin/env bash
echo "gdbus $*" >> "$LOG"
has() { case " $1 " in *" $2 "*) return 0 ;; esac; return 1; }
dest=""; prev=""
for a in "$@"; do [ "$prev" = --dest ] && dest=$a; prev=$a; done
case "$*" in
  *GetMountPoint*)
    [ "${HANG}" = 1 ] && exec sleep 30
    echo "(b'${XDG_RUNTIME_DIR}/doc',)" ;;
  *NameHasOwner*)
    if has "$QUITS $STAYS $SLOW $NOQUIT" "${!#}"; then echo '(true,)'; else echo '(false,)'; fi ;;
  *ActivateAction*)
    if has "$QUITS" "$dest"; then
      # LINGER: it takes that long to quit after answering, as a real app does
      ( sleep "${LINGER:-0}"; exec 9>"${APPS}.lock"; flock 9; grep -vx "$dest" "${APPS}" > "${APPS}.$$"; mv "${APPS}.$$" "${APPS}" ) >/dev/null 2>&1 &
      [ "${LINGER:-0}" = 0 ] && wait
      echo '()'
    elif has "$STAYS" "$dest"; then echo '()'
    elif has "$SLOW" "$dest"; then echo 'Error: Timeout was reached' >&2; exit 1
    elif has "$NOQUIT" "$dest"; then
      echo "Error: GDBus.Error:org.freedesktop.DBus.Error.InvalidArgs: Unknown action 'quit'" >&2; exit 1
    else echo "Error: GDBus.Error:org.freedesktop.DBus.Error.ServiceUnknown: The name is not activatable" >&2; exit 1
    fi ;;
esac
"#;

const FLATPAK: &str = r#"#!/usr/bin/env bash
case "$1" in
  ps) cat "${APPS}" ;;
  kill) echo "flatpak kill $2" >> "$LOG"
        grep -vx "$2" "${APPS}" > "${APPS}.new"; mv "${APPS}.new" "${APPS}" ;;
esac
"#;

const NOTIFY_SEND: &str = r#"#!/usr/bin/env bash
printf 'notify-send %s\n' "$*" >> "$LOG"
# NOTIFY_ERR: what a notify-send with no server to talk to says
[ -n "${NOTIFY_ERR:-}" ] && echo "$NOTIFY_ERR" >&2
# CLOSED: an app the user quits while the notification is up
if [ -n "${CLOSED:-}" ]; then grep -vx "${CLOSED}" "${APPS}" > "${APPS}.new"; mv "${APPS}.new" "${APPS}"; fi
[ -n "${ANSWER}" ] && echo "${ANSWER}"
exit 0
"#;

const SYSTEMD_RUN: &str = r#"#!/usr/bin/env bash
echo "systemd-run $*" >> "$LOG"
while [ "$1" != -- ]; do shift; done
shift
exec "$@"
"#;

const GIO: &str = r#"#!/usr/bin/env bash
echo "gio $*" >> "$LOG"
"#;

const EU_STACK: &str = r##"#!/usr/bin/env bash
echo "eu-stack $*" >> "$LOG"
echo "#2  document_add_full"
"##;

const LOUPE: &str = "[Desktop Entry]
# Name=Commented Out
Name[de]=Bildbetrachter
Name[pt_BR]=Visualizador de imagens
Name = Image Viewer
Name[pt]=Visualizador de imagem
Exec=loupe %U

[Desktop Action new-window]
Name=New Window
Name[fr]=Nouvelle fenêtre
";

/// What runs besides the stand-ins: bash for them, the coreutils and flock
/// they use, timeout, sort, id, date and sleep for the program, and awk, tr,
/// mkdir and realpath for the original script.
const TOOLS: &[&str] = &[
    "bash", "cat", "grep", "mv", "flock", "sleep", "timeout", "sort", "id", "date", "awk", "tr", "mkdir", "realpath",
];

struct Env {
    dir: PathBuf,
}

struct Run {
    code: i32,
    output: String,
}

impl Env {
    fn new(name: &str) -> Env {
        let dir = std::env::temp_dir().join(format!("doc-portal-watch-test.{}.{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for d in ["bin", "tools", "run", "state", "exports"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        let env = Env { dir };
        // The harmless tools the program and the stand-ins run, each linked by
        // name. PATH is bin and tools only, never /usr/bin: a command with no
        // stand-in here is "command not found", never the host's own.
        let path = std::env::var("PATH").unwrap_or_default();
        for tool in TOOLS {
            let found = path
                .split(':')
                .map(|d| PathBuf::from(d).join(tool))
                .find(|p| p.is_file())
                .unwrap_or_else(|| panic!("{tool} is not on PATH; the tests need it"));
            std::os::unix::fs::symlink(found, env.dir.join("tools").join(tool)).unwrap();
        }
        for (name, body) in [
            ("systemctl", SYSTEMCTL),
            ("gdbus", GDBUS),
            ("flatpak", FLATPAK),
            ("notify-send", NOTIFY_SEND),
            ("systemd-run", SYSTEMD_RUN),
            ("gio", GIO),
            ("eu-stack", EU_STACK),
        ] {
            let p = env.dir.join("bin").join(name);
            std::fs::write(&p, body).unwrap();
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        // Steam, Discord, Loupe and Text Editor have launchers; NautilusPreviewer,
        // a helper, does not. Loupe's name is nothing like its ID's tail, and
        // translated; its action's names are not the app's.
        let ex = env.exports();
        std::fs::write(format!("{ex}/com.valvesoftware.Steam.desktop"), "[Desktop Entry]\nName=Steam\nExec=steam\n").unwrap();
        std::fs::write(format!("{ex}/com.discordapp.Discord.desktop"), "[Desktop Entry]\nName=Discord\nExec=discord\n").unwrap();
        std::fs::write(
            format!("{ex}/org.gnome.TextEditor.desktop"),
            "[Desktop Entry]\nName=Text Editor\nExec=gnome-text-editor\n",
        )
        .unwrap();
        std::fs::write(format!("{ex}/org.gnome.Loupe.desktop"), LOUPE).unwrap();
        // The portal's line, as /proc/self/mountinfo shows it.
        std::fs::write(
            env.path("mountinfo"),
            format!(
                "36 25 0:50 / {}/doc rw,nosuid,nodev,relatime - fuse.portal portal rw,user_id=1000\n",
                env.path("run")
            ),
        )
        .unwrap();
        std::fs::write(env.path("apps"), "").unwrap();
        std::fs::write(env.path("calls"), "").unwrap();
        env
    }

    fn path(&self, name: &str) -> String {
        self.dir.join(name).to_string_lossy().into_owned()
    }

    fn exports(&self) -> String {
        self.path("exports")
    }

    /// The running Flatpak apps, one per line; a quit takes one out.
    fn apps(&self, apps: &[&str]) {
        std::fs::write(self.path("apps"), apps.iter().map(|a| format!("{a}\n")).collect::<String>()).unwrap();
    }

    fn running(&self) -> Vec<String> {
        let mut v: Vec<String> =
            std::fs::read_to_string(self.path("apps")).unwrap().lines().map(str::to_string).collect();
        v.sort();
        v
    }

    fn calls(&self) -> Vec<String> {
        std::fs::read_to_string(self.path("calls")).unwrap().lines().map(str::to_string).collect()
    }

    fn clear_calls(&self) {
        std::fs::write(self.path("calls"), "").unwrap();
    }

    fn has_call(&self, line: &str) -> bool {
        self.calls().iter().any(|c| c == line)
    }

    fn count(&self, pred: impl Fn(&str) -> bool) -> usize {
        self.calls().iter().filter(|c| pred(c)).count()
    }

    /// The line number of the first call that `pred` matches.
    fn first(&self, pred: impl Fn(&str) -> bool) -> usize {
        self.calls().iter().position(|c| pred(c)).unwrap_or_else(|| panic!("no such call in {:?}", self.calls()))
    }

    fn launcher(&self, id: &str) -> String {
        format!("{}/{id}.desktop", self.exports())
    }

    /// Run the binary. The defaults are the bats file's: an active portal that
    /// answers, a restart that works, no answer to the notification, no app on
    /// the bus, LANG=C. `vars` adds to or overrides them.
    fn run(&self, args: &[&str], vars: &[(&str, &str)]) -> Run {
        self.run_as(None, args, vars)
    }

    /// Run the binary with ARG0 as its argv[0] when given.
    fn run_as(&self, arg0: Option<&str>, args: &[&str], vars: &[(&str, &str)]) -> Run {
        let path = format!("{}:{}", self.path("bin"), self.path("tools"));
        let mut cmd = Command::new(bin());
        if let Some(a) = arg0 {
            use std::os::unix::process::CommandExt;
            cmd.arg0(a).current_dir(&self.dir);
        }
        cmd.args(args)
            .env_clear()
            .env("PATH", path)
            .env("HOME", self.path("home"))
            .env("LOG", self.path("calls"))
            .env("APPS", self.path("apps"))
            .env("XDG_RUNTIME_DIR", self.path("run"))
            .env("XDG_STATE_HOME", self.path("state"))
            .env("PULSAR_MOUNTINFO", self.path("mountinfo"))
            .env("PULSAR_FLATPAK_EXPORTS", self.exports())
            .env("PULSAR_DOC_PORTAL_TIMEOUT", "1")
            .env("PULSAR_DOC_PORTAL_POLL", "0")
            .env("PULSAR_DOC_PORTAL_QUIT_WAIT", "2")
            .env("LANG", "C");
        for (k, v) in [("ACTIVE", "0"), ("HANG", "0"), ("RESTART_RC", "0"), ("ANSWER", "")] {
            cmd.env(k, v);
        }
        for k in ["QUITS", "STAYS", "SLOW", "NOQUIT"] {
            cmd.env(k, "");
        }
        for (k, v) in vars {
            cmd.env(k, v);
        }
        let out = cmd.output().unwrap();
        Run {
            code: out.status.code().unwrap_or(-1),
            output: format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)),
        }
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn is_restart(c: &str) -> bool {
    c.starts_with("systemctl --user kill") || c.starts_with("systemctl --user restart")
}

const HANG: (&str, &str) = ("HANG", "1");
const REOPEN: (&str, &str) = ("ANSWER", "reopen");

#[test]
fn a_portal_that_answers_is_left_alone() {
    let e = Env::new("answers");
    let r = e.run(&[], &[]);
    assert_eq!(r.code, 0);
    assert_eq!(r.output, "");
    assert!(e.calls().iter().any(|c| c.starts_with("gdbus call --session --dest org.freedesktop.portal.Documents ")
        && c.ends_with("GetMountPoint")));
    assert_eq!(e.count(is_restart), 0);
}

#[test]
fn a_portal_that_is_not_running_is_not_probed_or_started() {
    let e = Env::new("inactive");
    let r = e.run(&[], &[("ACTIVE", "3")]);
    assert_eq!(r.code, 0);
    assert!(e.has_call("systemctl --user is-active --quiet xdg-document-portal.service"));
    assert_eq!(e.count(|c| c.starts_with("gdbus")), 0);
    assert_eq!(e.count(is_restart), 0);
}

#[test]
fn a_vanished_mount_restarts_the_portal_without_asking_it_anything() {
    let e = Env::new("vanished");
    std::fs::write(e.path("mountinfo"), "").unwrap();
    let r = e.run(&[], &[]);
    assert_eq!(r.code, 0);
    assert!(r.output.contains(&format!("its mount at {}/doc is gone", e.path("run"))), "{}", r.output);
    assert_eq!(e.count(|c| c.starts_with("gdbus")), 0);
    assert!(e.has_call("systemctl --user restart xdg-document-portal.service"));
}

#[test]
fn a_mountinfo_that_cannot_be_read_counts_as_no_mount() {
    let e = Env::new("nomountinfo");
    std::fs::remove_file(e.path("mountinfo")).unwrap();
    let r = e.run(&[], &[]);
    assert_eq!(r.code, 0);
    assert!(r.output.contains("is gone"), "{}", r.output);
    assert!(e.has_call("systemctl --user restart xdg-document-portal.service"));
}

#[test]
fn a_portal_that_does_not_answer_is_killed_then_started_and_the_wait_is_bounded() {
    let e = Env::new("hang");
    let t = Instant::now();
    let r = e.run(&[], &[HANG]);
    assert!(t.elapsed().as_secs() < 10);
    assert_eq!(r.code, 0);
    assert!(r.output.contains("did not answer GetMountPoint within 1s"), "{}", r.output);
    assert_eq!(
        r.output.lines().next(),
        Some("doc-portal-watch: restarting xdg-document-portal.service: it did not answer GetMountPoint within 1s")
    );
    assert!(r.output.contains("doc-portal-watch: restarted\n"));
    assert!(e.has_call("systemctl --user kill --signal=SIGKILL xdg-document-portal.service"));
    assert!(
        e.first(|c| c.starts_with("systemctl --user kill")) < e.first(|c| c.starts_with("systemctl --user restart"))
    );
    // Never a stop: TERM is what the deadlocked portal ignores.
    assert_eq!(e.count(|c| c.starts_with("systemctl --user stop")), 0);
}

#[test]
fn the_hung_portals_stacks_are_saved_before_it_is_killed() {
    let e = Env::new("stacks");
    let r = e.run(&[], &[HANG]);
    assert_eq!(r.code, 0);
    assert!(e.has_call("eu-stack -p 4242"));
    assert!(e.first(|c| c.starts_with("eu-stack")) < e.first(|c| c.starts_with("systemctl --user kill")));
    let dir = e.dir.join("state/pulsar");
    let files: Vec<PathBuf> = std::fs::read_dir(&dir).unwrap().map(|f| f.unwrap().path()).collect();
    assert_eq!(files.len(), 1);
    let f = files[0].to_string_lossy().into_owned();
    let name = files[0].file_name().unwrap().to_string_lossy().into_owned();
    // doc-portal-hang-YYYYmmdd-HHMMSS.txt
    let stamp = name.strip_prefix("doc-portal-hang-").and_then(|n| n.strip_suffix(".txt")).unwrap_or("");
    assert!(
        stamp.len() == 15 && stamp.char_indices().all(|(i, c)| if i == 8 { c == '-' } else { c.is_ascii_digit() }),
        "{name}"
    );
    assert!(std::fs::read_to_string(&f).unwrap().contains("document_add_full"));
    assert!(r.output.contains(&format!("its stacks are in {f}")), "{}", r.output);
}

#[test]
fn the_apps_open_across_the_restart_are_named_once_each_and_offered_a_button() {
    let e = Env::new("offered");
    e.apps(&["com.valvesoftware.Steam", "com.discordapp.Discord", "com.discordapp.Discord"]);
    let r = e.run(&[], &[HANG]);
    assert_eq!(r.code, 0);
    // In a unit of its own, which does not take the apps it starts with it,
    // running this same program, by its real path.
    let me = std::fs::canonicalize(bin()).unwrap().to_string_lossy().into_owned();
    let run = e.calls().into_iter().find(|c| c.starts_with("systemd-run")).expect("no systemd-run");
    let rest = run
        .strip_prefix("systemd-run --user --collect --quiet -p KillMode=process --unit=pulsar-doc-portal-reopen-")
        .unwrap_or_else(|| panic!("{run}"));
    let (epoch, cmd) = rest.split_once(' ').unwrap();
    assert!(!epoch.is_empty() && epoch.bytes().all(|b| b.is_ascii_digit()), "{run}");
    assert_eq!(cmd, format!("-- {me} --offer com.discordapp.Discord com.valvesoftware.Steam"));
    assert!(e.has_call(
        "notify-send --app-name=Pulsar --icon=dialog-warning --action=reopen=Quit and Reopen \
         Pulsar restarted file access for Flatpak apps Discord, Steam can't open or save files until reopened."
    ));
}

#[test]
fn apps_are_named_by_their_launchers_in_the_users_language_else_by_their_id() {
    let e = Env::new("names");
    e.apps(&["org.gnome.Loupe", "org.gnome.NautilusPreviewer", "com.valvesoftware.Steam"]);
    let named = |e: &Env, text: &str| e.calls().iter().any(|c| c.contains(&format!("Flatpak apps {text} can't open or save files")));
    assert_eq!(e.run(&[], &[HANG]).code, 0);
    assert!(named(&e, "Image Viewer, org.gnome.NautilusPreviewer, Steam"), "{:?}", e.calls());
    // Name[de] for de_DE; the most specific match first; the language alone
    // when the country has none; LC_ALL over LANG; and never a name from an
    // action's group.
    for (vars, want) in [
        (vec![("LANG", "de_DE.UTF-8")], "Bildbetrachter"),
        (vec![("LANG", "pt_BR.UTF-8")], "Visualizador de imagens"),
        (vec![("LANG", "pt_PT.UTF-8")], "Visualizador de imagem"),
        (vec![("LANG", "de_DE.UTF-8"), ("LC_ALL", "pt_BR.UTF-8")], "Visualizador de imagens"),
        (vec![("LANG", "de_DE.UTF-8"), ("LC_MESSAGES", "pt_PT")], "Visualizador de imagem"),
        (vec![("LANG", "fr_FR.UTF-8")], "Image Viewer"),
        (vec![("LANG", "")], "Image Viewer"),
    ] {
        e.clear_calls();
        assert_eq!(e.run(&["--offer", "org.gnome.Loupe"], &vars).code, 0);
        assert!(named(&e, want), "{vars:?}: {:?}", e.calls());
    }
}

#[test]
fn a_launcher_whose_first_name_is_empty_names_the_app_by_its_id() {
    let e = Env::new("emptyname");
    std::fs::write(e.launcher("org.example.Blank"), "[Desktop Entry]\nName=\nName=Later\n").unwrap();
    std::fs::write(e.launcher("org.example.Other"), "[Other]\nName=Wrong\n[Desktop Entry] \nName=Wrong too\n").unwrap();
    assert_eq!(e.run(&["--offer", "org.example.Blank", "org.example.Other"], &[]).code, 0);
    assert!(e.calls().iter().any(|c| c.contains("Flatpak apps org.example.Blank, org.example.Other can't")), "{:?}", e.calls());
}

#[test]
fn without_a_click_nothing_is_asked_closed_or_started() {
    let e = Env::new("noclick");
    e.apps(&["org.gnome.Loupe", "com.discordapp.Discord"]);
    let r = e.run(&[], &[("QUITS", "org.gnome.Loupe"), HANG]);
    assert_eq!(r.code, 0);
    assert_eq!(e.count(|c| c.starts_with("notify-send")), 1);
    assert_eq!(e.count(|c| c.starts_with("flatpak kill")), 0);
    assert_eq!(e.count(|c| c.contains("ActivateAction")), 0);
    assert_eq!(e.count(|c| c.starts_with("gio")), 0);
    assert_eq!(e.running(), ["com.discordapp.Discord", "org.gnome.Loupe"]);
}

#[test]
fn the_button_asks_each_app_to_quit_and_starts_it_again_each_one_gone_before_it_starts() {
    let e = Env::new("reopen");
    e.apps(&["org.gnome.Loupe", "org.gnome.TextEditor"]);
    let t = Instant::now();
    // A real poll interval: apps that have quit are not waited on further.
    // They quit a second after they are asked, and are started only after.
    let r = e.run(
        &[],
        &[
            ("LINGER", "1"),
            ("QUITS", "org.gnome.Loupe org.gnome.TextEditor"),
            ("PULSAR_DOC_PORTAL_POLL", "1"),
            REOPEN,
            HANG,
        ],
    );
    assert!(t.elapsed().as_secs() < 8);
    assert_eq!(r.code, 0);
    // Through the app's own quit action at its GApplication path, never a kill.
    for (app, path) in [("org.gnome.Loupe", "/org/gnome/Loupe"), ("org.gnome.TextEditor", "/org/gnome/TextEditor")] {
        assert!(e.has_call(&format!(
            "gdbus call --session --timeout 5 --dest {app} --object-path {path} \
             --method org.freedesktop.Application.ActivateAction quit [] {{}}"
        )));
        assert!(e.has_call(&format!("gio launch {}", e.launcher(app))));
        assert!(r.output.contains(&format!("doc-portal-watch: asked {app} to quit\n")));
        assert!(r.output.contains(&format!("doc-portal-watch: reopening {app}\n")));
    }
    assert_eq!(e.count(|c| c.starts_with("flatpak kill")), 0);
    assert!(
        e.first(|c| c.contains("dest org.gnome.Loupe ") && c.contains("ActivateAction"))
            < e.first(|c| c.starts_with("gio launch") && c.contains("Loupe"))
    );
    // All of them reopened: no notification about any left open.
    assert_eq!(e.count(|c| c.starts_with("notify-send")), 1);
}

#[test]
fn an_app_that_does_not_quit_or_cannot_be_asked_is_left_open_and_named() {
    let e = Env::new("leftopen");
    e.apps(&[
        "org.gnome.Loupe",
        "org.gnome.TextEditor",
        "com.valvesoftware.Steam",
        "com.discordapp.Discord",
        "org.gnome.NautilusPreviewer",
    ]);
    let t = Instant::now();
    let r = e.run(
        &[],
        &[
            ("QUITS", "org.gnome.Loupe"),
            ("STAYS", "org.gnome.TextEditor"),
            ("SLOW", "com.discordapp.Discord"),
            ("NOQUIT", "org.gnome.NautilusPreviewer"),
            REOPEN,
            HANG,
        ],
    );
    // The wait for the one with a save prompt up is bounded.
    assert!(t.elapsed().as_secs() < 8);
    assert_eq!(r.code, 0);
    assert_eq!(e.count(|c| c.starts_with("flatpak kill")), 0);
    // Steam owns no bus name: it is not called at all, so not activated.
    assert_eq!(e.count(|c| c.contains("dest com.valvesoftware.Steam")), 0);
    assert!(e.has_call(&format!("gio launch {}", e.launcher("org.gnome.Loupe"))));
    assert_eq!(e.count(|c| c.starts_with("gio launch")), 1);
    for line in [
        "asked org.gnome.TextEditor to quit",
        "asked com.discordapp.Discord to quit",
        "org.gnome.TextEditor is still open; leaving it to the user",
        "com.valvesoftware.Steam has no quit action to call; leaving it open",
        "org.gnome.NautilusPreviewer has no quit action to call; leaving it open",
    ] {
        assert!(r.output.contains(&format!("doc-portal-watch: {line}\n")), "{line}: {}", r.output);
    }
    // The rest are named, by their launchers' names, alphabetically.
    assert!(e.has_call(
        "notify-send --app-name=Pulsar --icon=dialog-warning Close and reopen these apps yourself \
         Still open: Discord, org.gnome.NautilusPreviewer, Steam, Text Editor. \
         They can't open or save files until you reopen them."
    ), "{:?}", e.calls());
    // and every one of them is still running
    assert_eq!(
        e.running(),
        ["com.discordapp.Discord", "com.valvesoftware.Steam", "org.gnome.NautilusPreviewer", "org.gnome.TextEditor"]
    );
}

#[test]
fn an_app_closed_before_the_click_is_not_started_again() {
    let e = Env::new("closed");
    e.apps(&["com.valvesoftware.Steam", "com.discordapp.Discord"]);
    let r = e.run(
        &[],
        &[("QUITS", "com.valvesoftware.Steam com.discordapp.Discord"), ("CLOSED", "com.discordapp.Discord"), REOPEN, HANG],
    );
    assert_eq!(r.code, 0);
    assert!(r.output.contains("doc-portal-watch: com.discordapp.Discord is closed already; not starting it\n"));
    // the one still open is reopened, the closed one is left alone
    assert_eq!(e.count(|c| c.contains("dest com.valvesoftware.Steam ") && c.contains("ActivateAction")), 1);
    assert!(e.has_call(&format!("gio launch {}", e.launcher("com.valvesoftware.Steam"))));
    assert_eq!(e.count(|c| c.contains("ActivateAction")), 1);
    assert_eq!(e.count(|c| c.starts_with("gio launch")), 1);
}

#[test]
fn a_helper_with_no_launcher_is_asked_to_quit_and_not_started() {
    let e = Env::new("helper");
    e.apps(&["org.gnome.NautilusPreviewer"]);
    let r = e.run(&[], &[("QUITS", "org.gnome.NautilusPreviewer"), REOPEN, HANG]);
    assert_eq!(r.code, 0);
    assert_eq!(e.count(|c| c.contains("dest org.gnome.NautilusPreviewer ") && c.contains("ActivateAction quit")), 1);
    assert!(r.output.contains("doc-portal-watch: org.gnome.NautilusPreviewer quit and has no launcher; not starting it\n"));
    assert_eq!(e.count(|c| c.starts_with("flatpak kill")), 0);
    assert_eq!(e.count(|c| c.starts_with("gio")), 0);
}

#[test]
fn an_app_that_will_not_close_is_not_started_again_into_its_old_sandbox() {
    let e = Env::new("stays");
    e.apps(&["com.valvesoftware.Steam"]);
    let r = e.run(&[], &[("STAYS", "com.valvesoftware.Steam"), REOPEN, HANG]);
    assert_eq!(r.code, 0);
    assert_eq!(e.count(|c| c.contains("dest com.valvesoftware.Steam ") && c.contains("ActivateAction quit")), 1);
    assert!(r.output.contains("doc-portal-watch: com.valvesoftware.Steam is still open; leaving it to the user\n"));
    assert_eq!(e.count(|c| c.starts_with("gio")), 0);
}

#[test]
fn with_no_app_running_there_is_nothing_to_reopen_and_no_notification() {
    let e = Env::new("noapps");
    let r = e.run(&[], &[HANG]);
    assert_eq!(r.code, 0);
    assert_eq!(e.count(|c| c.starts_with("systemd-run")), 0);
    assert_eq!(e.count(|c| c.starts_with("notify-send")), 0);
}

#[test]
fn a_portal_that_does_not_come_back_fails_the_unit_and_says_so() {
    let e = Env::new("noback");
    e.apps(&["com.valvesoftware.Steam"]);
    let r = e.run(&[], &[HANG, ("RESTART_RC", "1")]);
    assert_eq!(r.code, 1);
    assert!(r.output.contains("doc-portal-watch: the portal did not come back\n"), "{}", r.output);
    assert!(!r.output.contains("restarted"));
    assert_eq!(e.count(|c| c.starts_with("systemd-run")), 0);
}

#[test]
fn what_the_commands_it_reads_say_on_standard_error_reaches_the_journal() {
    let e = Env::new("stderr");
    e.apps(&["com.valvesoftware.Steam"]);
    let r = e.run(
        &[],
        &[HANG, ("SHOW_ERR", "Failed to connect to bus: No medium found"), ("NOTIFY_ERR", "No notification server")],
    );
    assert_eq!(r.code, 0);
    assert!(r.output.contains("Failed to connect to bus: No medium found\n"), "{}", r.output);
    assert!(r.output.contains("No notification server\n"), "{}", r.output);
}

/// The systemd-run call's command, after "-- ".
fn offered(e: &Env) -> String {
    let run = e.calls().into_iter().find(|c| c.starts_with("systemd-run")).expect("no systemd-run");
    run.split_once(" -- ").map(|(_, c)| c.to_string()).unwrap_or_else(|| panic!("{run}"))
}

#[test]
fn a_blank_line_from_flatpak_ps_is_an_app_with_no_id_wherever_it_falls() {
    // An instance with no application ID (a runtime started on its own) is a
    // blank line in flatpak ps. It went to sort -u as it was, so it is one
    // empty app whether it comes first, last or alone.
    let me = std::fs::canonicalize(bin()).unwrap().to_string_lossy().into_owned();
    for (ps, want) in [
        ("\ncom.valvesoftware.Steam\n", "  com.valvesoftware.Steam"),
        ("com.valvesoftware.Steam\n\n", "  com.valvesoftware.Steam"),
        ("com.valvesoftware.Steam\n\n\n", "  com.valvesoftware.Steam"),
        ("\n", " "),
    ] {
        let e = Env::new("blank");
        std::fs::write(e.path("apps"), ps).unwrap();
        assert_eq!(e.run(&[], &[HANG]).code, 0);
        assert_eq!(offered(&e), format!("{me} --offer{want}"), "{ps:?}");
        assert_eq!(e.count(|c| c.starts_with("notify-send")), 1, "{ps:?}: {:?}", e.calls());
    }
}

#[test]
fn an_app_with_no_name_leaves_no_separator_at_the_front_of_the_list() {
    // The empty name sorts first; the original's join adds ", " only once
    // there is text before it.
    let e = Env::new("joinfront");
    std::fs::write(e.path("apps"), "\ncom.valvesoftware.Steam\n").unwrap();
    assert_eq!(e.run(&[], &[HANG]).code, 0);
    assert!(e.has_call(
        "notify-send --app-name=Pulsar --icon=dialog-warning --action=reopen=Quit and Reopen \
         Pulsar restarted file access for Flatpak apps Steam can't open or save files until reopened."
    ), "{:?}", e.calls());
}

#[test]
fn an_app_with_no_id_counts_as_running_while_flatpak_ps_has_a_blank_line() {
    // grep -x '' matches a blank line, so the empty app is still running and
    // is asked, not reported closed. Every bus list is set so the gdbus
    // stand-in does not take the empty name for one of them.
    let e = Env::new("blankrunning");
    std::fs::write(e.path("apps"), "\n").unwrap();
    let r = e.run(
        &["--offer", ""],
        &[REOPEN, ("QUITS", "a.a"), ("STAYS", "b.b"), ("SLOW", "c.c"), ("NOQUIT", "d.d")],
    );
    assert_eq!(r.code, 0);
    assert!(r.output.contains("doc-portal-watch:  has no quit action to call; leaving it open\n"), "{}", r.output);
    assert!(!r.output.contains("closed already"), "{}", r.output);
}

#[test]
fn a_quit_wait_in_hex_is_read_as_bash_arithmetic_reads_it() {
    // 0x4 is 4 seconds to bash; the app quits a second after it is asked.
    let e = Env::new("hexwait");
    e.apps(&["org.gnome.Loupe"]);
    let r = e.run(
        &["--offer", "org.gnome.Loupe"],
        &[REOPEN, ("QUITS", "org.gnome.Loupe"), ("LINGER", "1"), ("PULSAR_DOC_PORTAL_QUIT_WAIT", "0x4")],
    );
    assert_eq!(r.code, 0);
    assert!(r.output.contains("doc-portal-watch: reopening org.gnome.Loupe\n"), "{}", r.output);
    assert!(e.has_call(&format!("gio launch {}", e.launcher("org.gnome.Loupe"))));
}

/// The cases below set argv[0], which a script's $0 ignores (the kernel hands
/// bash the script's path), so they hold for the binary only.
fn binary_only() -> bool {
    std::env::var_os("PULSAR_DOC_PORTAL_WATCH").is_none()
}

#[test]
fn the_offer_runs_the_program_by_the_path_it_was_started_by_with_links_resolved() {
    if !binary_only() {
        return;
    }
    // A program installed as doc-portal-watch.sh offers doc-portal-watch.sh,
    // as `realpath "$0"` gave, whatever file the running image is.
    let e = Env::new("selfpath");
    std::fs::create_dir_all(e.path("libexec")).unwrap();
    let named = e.path("libexec/doc-portal-watch.sh");
    std::fs::write(&named, "#!/usr/bin/env bash\necho \"offered $*\" >> \"$LOG\"\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&named, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::os::unix::fs::symlink(&named, e.path("link")).unwrap();
    let named = std::fs::canonicalize(&named).unwrap().to_string_lossy().into_owned();
    for arg0 in [e.path("libexec/doc-portal-watch.sh"), "./libexec/../link".to_string()] {
        e.clear_calls();
        e.apps(&["com.valvesoftware.Steam"]);
        assert_eq!(e.run_as(Some(&arg0), &[], &[HANG]).code, 0);
        assert_eq!(offered(&e), format!("{named} --offer com.valvesoftware.Steam"), "{arg0}");
        assert!(e.has_call("offered --offer com.valvesoftware.Steam"), "{arg0}: {:?}", e.calls());
    }
}

#[test]
fn a_start_path_that_cannot_be_resolved_offers_an_empty_command_as_the_original_did() {
    if !binary_only() {
        return;
    }
    // realpath fails, says why, and prints nothing; systemd-run then has no
    // program to run.
    let e = Env::new("selfgone");
    e.apps(&["com.valvesoftware.Steam"]);
    let r = e.run_as(Some("/nonexistent/doc-portal-watch"), &[], &[HANG]);
    assert_eq!(r.code, 0);
    assert!(r.output.contains("realpath: /nonexistent/doc-portal-watch: No such file or directory\n"), "{}", r.output);
    assert_eq!(offered(&e), " --offer com.valvesoftware.Steam");
    assert!(r.output.contains("doc-portal-watch: could not offer to reopen com.valvesoftware.Steam\n"), "{}", r.output);
    // GNU realpath lets the last component be missing: the folder is
    // resolved and the name kept, with nothing said. A link to a missing
    // file resolves to that file's path the same way.
    let dir = std::fs::canonicalize(&e.dir).unwrap().to_string_lossy().into_owned();
    std::os::unix::fs::symlink("gone-too", e.path("dangling")).unwrap();
    for (arg0, want) in [(e.path("gone"), format!("{dir}/gone")), ("./dangling".to_string(), format!("{dir}/gone-too"))] {
        e.clear_calls();
        let r = e.run_as(Some(&arg0), &[], &[HANG]);
        assert_eq!(r.code, 0);
        assert!(!r.output.contains("realpath:"), "{arg0}: {}", r.output);
        assert_eq!(offered(&e), format!("{want} --offer com.valvesoftware.Steam"), "{arg0}");
    }
}
