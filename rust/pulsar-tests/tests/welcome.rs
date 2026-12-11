//! The first-login welcome: who gets it, that it shows once, and that it
//! replaces the theme notice rather than adding to it. The window itself
//! needs a session; what is tested here is every decision around it.
//! (Port of tests/welcome.bats.)
//!
//! PULSAR_THEME, PULSAR_WELCOME and PULSAR_WHATS_NEW: builds of
//! rust/pulsar-theme and rust/pulsar-welcome (the image's
//! /usr/libexec/pulsar/pulsar-theme, pulsar-welcome and pulsar_whats_new).
//! The cases that run one skip without it; root-check runs this file
//! against this commit's builds.

#[path = "common/theme_welcome.rs"]
mod tw;

use tw::*;

/// setup(): the bench, with the fake dconf always
fn bench(name: &str) -> Bench {
    let mut b = Bench::new(name);
    b.fake_dconf();
    b
}

macro_rules! need {
    ($var:literal, $why:literal) => {
        match prog($var) {
            Some(p) => p,
            None => {
                skip($why);
                return;
            }
        }
    };
}

macro_rules! need_engine {
    () => {
        need!("PULSAR_THEME", "no PULSAR_THEME (a build of rust/pulsar-theme)")
    };
}

macro_rules! need_welcome {
    () => {
        need!("PULSAR_WELCOME", "no PULSAR_WELCOME (a build of rust/pulsar-welcome)")
    };
}

macro_rules! need_whats_new {
    () => {
        need!("PULSAR_WHATS_NEW", "no PULSAR_WHATS_NEW (rust/pulsar-welcome's pulsar_whats_new)")
    };
}

#[test]
fn a_new_accounts_first_login_queues_the_welcome_not_the_notice() {
    let engine = need_engine!();
    let b = bench("a_new_account");
    let ts = b.ts();
    b.ok(&engine, &["init"]);
    assert!(has_f(&ts.join("init.json"), "\"applied\""));
    assert!(has_f(&ts.join("init.json"), "\"fresh\": true"));
    assert!(exists(&ts.join("welcome.pending")));
    assert!(!exists(&ts.join("notice.json")));
}

#[test]
fn an_account_that_has_had_a_gnome_session_is_never_greeted_and_still_gets_the_notice() {
    let engine = need_engine!();
    let b = bench("had_a_session");
    let ts = b.ts();
    mkdirs(&b.data.join("gnome-shell"));
    b.ok(&engine, &["init"]);
    assert!(has_f(&ts.join("init.json"), "\"applied\""));
    assert!(has_f(&ts.join("init.json"), "\"fresh\": false"));
    assert!(!exists(&ts.join("welcome.pending")));
    assert!(exists(&ts.join("notice.json")));
}

#[test]
fn xdg_user_dirs_config_alone_also_marks_an_existing_account() {
    let engine = need_engine!();
    let b = bench("user_dirs");
    let ts = b.ts();
    mkdirs(&b.config);
    touch(&b.config.join("user-dirs.dirs"));
    b.ok(&engine, &["init"]);
    assert!(!exists(&ts.join("welcome.pending")));
    assert!(exists(&ts.join("notice.json")));
}

#[test]
fn a_customised_account_is_never_new_even_with_no_session_markers() {
    let engine = need_engine!();
    let b = bench("customised");
    let ts = b.ts();
    b.setkey("/org/gnome/desktop/interface/accent-color", "'red'");
    b.ok(&engine, &["init"]);
    assert!(has_f(&ts.join("init.json"), "\"skipped\""));
    assert!(!exists(&ts.join("welcome.pending")));
    assert!(exists(&ts.join("notice.json")));
}

#[test]
fn init_that_already_ran_never_queues_the_welcome() {
    let engine = need_engine!();
    let b = bench("already_ran");
    let ts = b.ts();
    mkdirs(&ts);
    std::fs::write(ts.join("init.json"), "{\"result\": \"applied\"}\n").unwrap();
    b.ok(&engine, &["init"]);
    assert!(!exists(&ts.join("welcome.pending")));
}

#[test]
fn init_force_is_never_a_first_login() {
    let engine = need_engine!();
    let b = bench("init_force");
    let ts = b.ts();
    b.ok(&engine, &["init", "--force"]);
    assert!(!exists(&ts.join("welcome.pending")));
    assert!(exists(&ts.join("notice.json")));
}

#[test]
fn a_resumed_init_keeps_the_first_runs_fresh_decision() {
    let engine = need_engine!();
    let b = bench("resumed_fresh");
    let ts = b.ts();
    mkdirs(&ts);
    mkdirs(&b.data.join("gnome-shell"));
    std::fs::write(ts.join("init.pending"), "{\"decision\": \"apply\", \"theme\": \"pulsar\", \"fresh\": true}\n").unwrap();
    b.ok(&engine, &["init"]);
    assert!(exists(&ts.join("welcome.pending")));
    assert!(!exists(&ts.join("init.pending")));
}

#[test]
fn a_resumed_init_from_before_the_welcome_existed_does_not_greet() {
    let engine = need_engine!();
    let b = bench("resumed_old");
    let ts = b.ts();
    mkdirs(&ts);
    touch(&ts.join("init.pending"));
    b.ok(&engine, &["init"]);
    assert!(has_f(&ts.join("init.json"), "\"applied\""));
    assert!(!exists(&ts.join("welcome.pending")));
    assert!(exists(&ts.join("notice.json")));
}

#[test]
fn the_first_login_run_stamps_shown_and_clears_the_marker_later_runs_do_nothing() {
    let welcome = need_welcome!();
    let b = bench("stamp");
    let ts = b.ts();
    let shown = b.state.join("pulsar-welcome/shown.json");
    mkdirs(&ts);
    std::fs::write(ts.join("welcome.pending"), "{}\n").unwrap();
    let o = b.run_with(&[("PULSAR_WELCOME_STAMP_ONLY", "1")], &welcome, &[]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(!exists(&shown));
    let o = b.run_with(&[("PULSAR_WELCOME_STAMP_ONLY", "1")], &welcome, &["--first-login"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(nonempty(&shown));
    assert!(!exists(&ts.join("welcome.pending")));
    // a stray marker after the stamp is cleared without showing anything
    std::fs::write(ts.join("welcome.pending"), "{}\n").unwrap();
    let o = b.run(&welcome, &["--first-login"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(!exists(&ts.join("welcome.pending")));
}

#[test]
fn the_unit_conditions_on_exactly_the_files_init_and_the_welcome_write() {
    let r = repo();
    let unit = r.join("system_files/usr/lib/systemd/user/pulsar-welcome.service");
    assert!(has_line(&unit, "ConditionPathExists=%S/pulsar-theme/welcome.pending"));
    assert!(has_line(&unit, "ConditionPathExists=!%S/pulsar-welcome/shown.json"));
    assert!(has_line(&unit, "ExecStart=/usr/libexec/pulsar/pulsar-welcome --first-login"));
    assert!(has_line(&r.join("rust/pulsar-theme/src/engine.rs"), "pub const WELCOME_PENDING: &str = \"welcome.pending\";"));
    assert!(has_f(&r.join("rust/pulsar-welcome/src/logic.rs"), ".join(\"pulsar-welcome\").join(\"shown.json\")"));
}

#[test]
fn the_welcome_is_installed_enabled_global_and_in_the_user_preset_in_lockstep() {
    let r = repo();
    let preset = r.join("system_files/usr/lib/systemd/user-preset/50-pulsar.preset");
    assert!(has_line(&preset, "enable pulsar-welcome.service"));
    assert!(image_enables_global("pulsar-welcome.service"));
    assert!(image_installs_rust("pulsar-welcome"));
    // the preset assertion loop names it too
    assert!(image_preset_checked("pulsar-welcome.service"));
    // and every --global unit in finish.rs has its preset line, as the build asserts
    let units = image_global_units();
    assert!(!units.is_empty(), "finish.rs USER unit list is empty");
    for u in units {
        assert!(has_line(&preset, &format!("enable {u}")), "{u}");
    }
}

#[test]
fn the_app_grid_entry_opens_the_welcome_without_first_login() {
    let b = bench("app_grid");
    let d = repo().join("system_files/usr/share/applications/digital.arclight.Pulsar.Welcome.desktop");
    assert!(has_line(&d, "Name=Welcome to Pulsar"));
    assert!(has_line(&d, "Exec=/usr/libexec/pulsar/pulsar-welcome"));
    if let Some(v) = tool("desktop-file-validate") {
        let o = b.run(v.to_str().unwrap(), &[d.to_str().unwrap()]);
        assert_eq!(o.status, 0, "{}", o.output);
    }
}

#[test]
fn gnomes_own_welcome_dialog_is_switched_off_by_default() {
    let o = repo().join("system_files/usr/share/glib-2.0/schemas/zz0-pulsar.gschema.override");
    // the welcome-dialog-last-shown-version= lines of the [org.gnome.shell] section
    let mut s = String::new();
    let mut hits = Vec::new();
    for l in read(&o).lines() {
        if l.starts_with('[') {
            s = l.to_string();
        }
        if s == "[org.gnome.shell]" && l.starts_with("welcome-dialog-last-shown-version=") {
            hits.push(l.to_string());
        }
    }
    assert!(hits.iter().any(|l| l.contains("='999999'")), "{hits:?}");
    let s = std::path::Path::new("/usr/share/glib-2.0/schemas/org.gnome.shell.gschema.xml");
    if std::fs::File::open(s).is_ok() {
        assert!(has_f(s, "key name=\"welcome-dialog-last-shown-version\""));
    }
}

#[test]
fn the_welcomes_brand_marks_are_the_designers_files_unchanged() {
    let r = repo();
    for m in ["pulsar-mark", "pulsar-mark-light"] {
        assert!(
            same_bytes(
                &r.join(format!("assets/brand/svg/{m}.svg")),
                &r.join(format!("system_files/usr/share/pulsar/brand/{m}.svg"))
            ),
            "{m}"
        );
    }
}

#[test]
fn the_login_screens_accounts_get_no_first_login_setup_welcome_or_notice() {
    let engine = need_engine!();
    let b = bench("greeter");
    let ts = b.ts();
    let o = b.run_with(&[("XDG_SESSION_CLASS", "greeter")], &engine, &["init"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(!exists(&ts.join("init.json")) && !exists(&ts.join("welcome.pending")) && !exists(&ts.join("notice.json")));
    let o = b.run_with(&[("XDG_SESSION_CLASS", "greeter")], &engine, &["login-account"]);
    assert_eq!(o.status, 1, "{}", o.output);
    let o = b.run(&engine, &["login-account"]);
    assert_eq!(o.status, 0, "{}", o.output);
    // GDM's dynamic greeter users by name and by UID, and the static gdm
    // user: rust/pulsar-theme/tests/module.rs,
    // the_login_screens_accounts_by_name_and_by_uid_and_the_static_gdm_user
    // the units: the static gdm user by condition, the welcome through the engine
    let u = repo().join("system_files/usr/lib/systemd/user");
    for n in ["pulsar-theme-init", "pulsar-theme-notice", "pulsar-welcome"] {
        assert!(has_line(&u.join(format!("{n}.service")), "ConditionUser=!@system"), "{n}");
    }
    assert!(has_line(&u.join("pulsar-welcome.service"), "ExecCondition=/usr/libexec/pulsar/pulsar-theme login-account"));
}

#[test]
fn init_looks_at_the_account_before_xdg_user_dirs_writes_into_it() {
    let engine = need_engine!();
    let b = bench("before_user_dirs");
    let ts = b.ts();
    // On Fedora 45 xdg-user-dirs.service writes ~/.config/user-dirs.dirs, a
    // first-login mark, in the same instant init starts; unordered, it won,
    // and no new account was ever greeted.
    let unit = repo().join("system_files/usr/lib/systemd/user/pulsar-theme-init.service");
    assert!(has_line(&unit, "After=gnome-initial-setup-copy-worker.service"));
    assert!(has_line(&unit, "Before=xdg-user-dirs.service"));
    assert!(has_line(&unit, "Before=gnome-session-pre.target"));
    // and that file is still one of the marks: an account that has it is not new
    mkdirs(&b.config);
    touch(&b.config.join("user-dirs.dirs"));
    b.ok(&engine, &["init"]);
    assert!(has_f(&ts.join("init.json"), "\"fresh\": false"));
    assert!(!exists(&ts.join("welcome.pending")));
}

#[test]
fn first_login_user_units_wait_for_gnome_initial_setup_and_theme_init() {
    let u = repo().join("system_files/usr/lib/systemd/user");
    let welcome = u.join("pulsar-welcome.service");
    let shortcuts = u.join("pulsar-shortcuts.service");
    let notice = u.join("pulsar-theme-notice.service");
    assert!(has_re(&welcome, r"^After=.*gnome-initial-setup-first-login\.service"));
    assert!(has_re(&welcome, r"^After=.*pulsar-theme-init\.service"));
    assert!(has_re(&shortcuts, r"^After=.*gnome-initial-setup-first-login\.service"));
    assert!(has_re(&shortcuts, r"^After=.*pulsar-theme-init\.service"));
    assert!(has_re(&notice, r"^After=.*pulsar-theme-init\.service"));
}

// ---------------------------------------------------------------------------
// What's new: the notes for this release, and one notice per release
// ---------------------------------------------------------------------------

const NOTES: &str = "# Releases

Intro that is not a release.

## 26.12.1

Snow, and `pulsar snow` for it.

### Desktop

- Snow falls on the **top bar**, as
  [documented](https://example.invalid) & tested.
- Second <point>.

### Gaming

- `gg` is faster.

## 26.11.1

Older.
";

struct News {
    release: std::path::PathBuf,
    notes: std::path::PathBuf,
    log: std::path::PathBuf,
    opened: std::path::PathBuf,
}

/// news_env: the notes and the release, notify-send and the welcome as
/// stand-ins (notify-send logs its arguments a line each, and answers
/// "open" when CLICK is set)
fn news_env(b: &mut Bench) -> News {
    let n = News {
        release: b.tmp("release"),
        notes: b.tmp("releases.md"),
        log: b.tmp("notify.log"),
        opened: b.tmp("opened"),
    };
    std::fs::write(&n.notes, NOTES).unwrap();
    std::fs::write(&n.release, "26.12.1\n").unwrap();
    b.stub(
        "notify-send",
        "#!/bin/sh\nfor a in \"$@\"; do printf \"%s\\n\" \"$a\"; done >> \"$NOTIFY_LOG\"\n[ -n \"$CLICK\" ] && echo open\nexit 0\n",
    );
    b.stub("welcome", &format!("#!/bin/sh\necho \"welcome $*\" > \"{}\"\n", n.opened.display()));
    let (r, m, l, w) = (n.release.clone(), n.notes.clone(), n.log.clone(), b.stub.join("welcome"));
    b.set("PULSAR_RELEASE_FILE", r.to_str().unwrap());
    b.set("PULSAR_RELEASE_NOTES", m.to_str().unwrap());
    b.set("NOTIFY_LOG", l.to_str().unwrap());
    b.set("CLICK", "");
    b.set("PULSAR_WELCOME", w.to_str().unwrap());
    n
}

#[test]
fn whats_new_the_releases_own_section_of_the_notes_as_markup() {
    let wn = need_whats_new!();
    let mut b = bench("wn_markup");
    let n = news_env(&mut b);
    let o = b.run(&wn, &["--print"]);
    assert_eq!(o.status, 0, "{}", o.output);
    let lines = o.lines();
    assert_eq!(lines[0], "26.12.1: Snow, and <tt>pulsar snow</tt> for it.");
    assert_eq!(lines[1], "Desktop");
    // a bullet's wrapped lines joined; bold, links and what Pango would read as tags
    assert_eq!(lines[2], "  - Snow falls on the <b>top bar</b>, as documented &amp; tested.");
    assert_eq!(lines[3], "  - Second &lt;point&gt;.");
    assert_eq!(lines[4], "Gaming");
    assert_eq!(lines[5], "  - <tt>gg</tt> is faster.");
    assert_eq!(lines.len(), 6);
    std::fs::write(&n.release, "99.1.1\n").unwrap();
    let o = b.run(&wn, &["--print"]);
    assert_eq!(o.status, 1, "{}", o.output);
}

#[test]
fn whats_new_the_crates_copies_of_the_shipped_notes_are_the_shipped_notes() {
    // rust/pulsar-welcome's test of the shipped notes reads copies: the
    // image build tests rust/ alone. After a release or notes change:
    //   cp system_files/usr/share/pulsar/release docs/releases.md rust/pulsar-welcome/tests/fixtures/
    let r = repo();
    assert!(same_bytes(&r.join("system_files/usr/share/pulsar/release"), &r.join("rust/pulsar-welcome/tests/fixtures/release")));
    assert!(same_bytes(&r.join("docs/releases.md"), &r.join("rust/pulsar-welcome/tests/fixtures/releases.md")));
}

#[test]
fn whats_new_the_shipped_notes_have_a_section_for_the_shipped_release() {
    let wn = need_whats_new!();
    let b = bench("wn_shipped");
    let r = repo();
    let rel = r.join("system_files/usr/share/pulsar/release");
    let o = b.run_with(
        &[("PULSAR_RELEASE_FILE", rel.to_str().unwrap()), ("PULSAR_RELEASE_NOTES", r.join("docs/releases.md").to_str().unwrap())],
        &wn,
        &["--print"],
    );
    assert_eq!(o.status, 0, "the release in system_files/usr/share/pulsar/release has no section in docs/releases.md");
    let head = format!("{}: ", text_of(&rel));
    let l0 = o.lines().first().copied().unwrap_or("").to_string();
    assert!(l0.starts_with(&head) && l0.len() > head.len(), "{l0}");
}

#[test]
fn whats_new_an_updated_account_is_told_once_per_release_and_the_button_opens_the_page() {
    let wn = need_whats_new!();
    let mut b = bench("wn_once");
    let n = news_env(&mut b);
    let o = b.run(&wn, &["--notify"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(has_line(&n.log, "Updated to Pulsar 26.12.1"));
    assert!(has_line(&n.log, "Snow, and pulsar snow for it."));
    assert!(has_line(&n.log, "--action=open=See what's new"));
    assert_eq!(text_of(&b.state.join("pulsar-welcome/release")), "26.12.1");
    assert!(!exists(&n.opened));
    // the same release again: nothing
    touch(&n.log);
    b.ok(&wn, &["--notify"]);
    assert!(!nonempty(&n.log));
    // the next one, clicked: the page opens
    replace_line(&n.notes, "## 26.11.1", "## 27.1.1");
    std::fs::write(&n.release, "27.1.1\n").unwrap();
    b.ok_with(&[("CLICK", "1")], &wn, &["--notify"]);
    assert!(has_line(&n.log, "Updated to Pulsar 27.1.1"));
    assert_eq!(text_of(&n.opened), "welcome --whats-new");
}

#[test]
fn whats_new_a_rollback_says_nothing_and_neither_does_rolling_forward_again() {
    let wn = need_whats_new!();
    let mut b = bench("wn_rollback");
    let n = news_env(&mut b);
    let rec = b.state.join("pulsar-welcome/release");
    b.ok(&wn, &["--notify"]);
    assert!(has_line(&n.log, "Updated to Pulsar 26.12.1"));
    // greenboot or the user rolls back: 26.11.1 has notes, and is not news
    touch(&n.log);
    std::fs::write(&n.release, "26.11.1\n").unwrap();
    b.ok(&wn, &["--notify"]);
    assert!(!nonempty(&n.log));
    assert_eq!(text_of(&rec), "26.12.1");
    // forward again: 26.12.1 was told already
    std::fs::write(&n.release, "26.12.1\n").unwrap();
    b.ok(&wn, &["--notify"]);
    assert!(!nonempty(&n.log));
    assert_eq!(text_of(&rec), "26.12.1");
}

#[test]
fn whats_new_releases_compare_as_numbers_26_9_1_before_26_10_1() {
    let wn = need_whats_new!();
    let mut b = bench("wn_numbers");
    let n = news_env(&mut b);
    let rec = b.state.join("pulsar-welcome/release");
    replace_line(&n.notes, "## 26.12.1", "## 26.10.1");
    replace_line(&n.notes, "## 26.11.1", "## 26.9.1");
    // the record as an older image left it: one line, the release last told
    mkdirs(&b.state.join("pulsar-welcome"));
    std::fs::write(&rec, "26.9.1\n").unwrap();
    std::fs::write(&n.release, "26.10.1\n").unwrap();
    b.ok(&wn, &["--notify"]);
    assert!(has_line(&n.log, "Updated to Pulsar 26.10.1"));
    assert_eq!(text_of(&rec), "26.10.1");
    // and back to 26.9.1, which sorts after 26.10.1 as a string
    touch(&n.log);
    std::fs::write(&n.release, "26.9.1\n").unwrap();
    b.ok(&wn, &["--notify"]);
    assert!(!nonempty(&n.log));
    assert_eq!(text_of(&rec), "26.10.1");
}

#[test]
fn whats_new_skipping_a_release_the_one_installed_is_told_once() {
    let wn = need_whats_new!();
    let mut b = bench("wn_skipping");
    let n = news_env(&mut b);
    mkdirs(&b.state.join("pulsar-welcome"));
    std::fs::write(b.state.join("pulsar-welcome/release"), "26.10.1\n").unwrap();
    b.ok(&wn, &["--notify"]);
    assert_eq!(count_line(&n.log, "Updated to Pulsar 26.12.1"), 1);
    b.ok(&wn, &["--notify"]);
    assert_eq!(count_line(&n.log, "Updated to Pulsar 26.12.1"), 1);
}

#[test]
fn whats_new_a_new_account_gets_the_tour_not_the_notice_a_release_without_notes_says_nothing() {
    let wn = need_whats_new!();
    let mut b = bench("wn_tour");
    let n = news_env(&mut b);
    let ts = b.ts();
    let rec = b.state.join("pulsar-welcome/release");
    mkdirs(&ts);
    touch(&ts.join("welcome.pending"));
    b.ok(&wn, &["--notify"]);
    assert!(!nonempty(&n.log));
    // recorded all the same: the next release is news
    assert_eq!(text_of(&rec), "26.12.1");
    std::fs::remove_file(ts.join("welcome.pending")).unwrap();
    std::fs::write(&n.release, "99.1.1\n").unwrap();
    b.ok(&wn, &["--notify"]);
    assert!(!nonempty(&n.log));
    assert_eq!(text_of(&rec), "99.1.1");
}

#[test]
fn whats_new_the_notes_ship_the_unit_is_enabled_with_the_welcome_and_the_app_grid_has_the_page() {
    let r = repo();
    assert!(has_line(&r.join("Containerfile"), "COPY docs/releases.md /usr/share/pulsar/releases.md"));
    assert!(image_installs_rust("pulsar_whats_new"));
    assert!(has_line(
        &r.join("system_files/usr/lib/systemd/user/pulsar-whats-new.service"),
        "ExecStart=/usr/libexec/pulsar/pulsar_whats_new --notify"
    ));
    assert!(image_enables_global("pulsar-whats-new.service"));
    assert!(has_line(&r.join("system_files/usr/lib/systemd/user-preset/50-pulsar.preset"), "enable pulsar-whats-new.service"));
    let d = r.join("system_files/usr/share/applications/digital.arclight.Pulsar.Welcome.desktop");
    assert!(has_line(&d, "Actions=whats-new;"));
    assert!(has_line(&d, "Exec=/usr/libexec/pulsar/pulsar-welcome --whats-new"));
}

#[test]
fn no_pulsar_app_hands_glib_idle_add_a_bare_grab_focus_it_returns_true_once_it_has_the_focus_and_the_idle_callback_runs_again_forever_a_core_at_100_while_the_window_is_open(
) {
    let mut hits = lines_matching_under(&repo().join("scripts"), r"idle_add\([A-Za-z_][A-Za-z0-9_.]*\.grab_focus\)", Files::Text);
    // In Rust GTK4 apps, focus grabs must use idle_add_local_once (or return ControlFlow::Break),
    // never idle_add_local with a grab_focus call that keeps returning Continue.
    hits.extend(lines_matching_under(&repo().join("rust"), r"idle_add_local\([^;]*grab_focus", Files::Text));
    assert!(hits.is_empty(), "{}", hits.join("\n"));
}
