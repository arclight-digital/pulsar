//! tests/welcome.bats's engine cases: who gets the first-login welcome,
//! that it shows once, and that it replaces the theme notice.

mod common;
use common::*;

fn ts(e: &Env, f: &str) -> std::path::PathBuf {
    e.state.join(f)
}

#[test]
fn a_new_accounts_first_login_queues_the_welcome_not_the_notice() {
    let e = Env::new("w-new");
    e.ok(&["init"]);
    let j = e.read(&ts(&e, "init.json"));
    assert!(j.contains("\"applied\"") && j.contains("\"fresh\": true"));
    assert!(ts(&e, "welcome.pending").exists());
    assert!(!ts(&e, "notice.json").exists());
    assert_eq!(e.read(&ts(&e, "welcome.pending")), "{\"shortcut\": null}");
}

#[test]
fn an_account_that_has_had_a_gnome_session_is_never_greeted_and_still_gets_the_notice() {
    let e = Env::new("w-session");
    mkdirs(&e.data.join("gnome-shell"));
    e.ok(&["init"]);
    let j = e.read(&ts(&e, "init.json"));
    assert!(j.contains("\"applied\"") && j.contains("\"fresh\": false"));
    assert!(!ts(&e, "welcome.pending").exists());
    assert_eq!(
        e.read(&ts(&e, "notice.json")),
        "{\"summary\": \"Pulsar theme applied\", \"body\": \"Themes is in the app grid. pulsar theme revert puts stock GNOME back.\"}"
    );
}

#[test]
fn xdg_user_dirs_config_alone_also_marks_an_existing_account() {
    let e = Env::new("w-userdirs");
    mkdirs(&e.config);
    std::fs::write(e.config.join("user-dirs.dirs"), "").unwrap();
    e.ok(&["init"]);
    assert!(!ts(&e, "welcome.pending").exists());
    assert!(ts(&e, "notice.json").exists());
    assert!(e.read(&ts(&e, "init.json")).contains("\"fresh\": false"));
}

#[test]
fn a_customised_account_is_never_new_even_with_no_session_markers() {
    let e = Env::new("w-custom");
    e.setkey("/org/gnome/desktop/interface/accent-color", "'red'");
    e.ok(&["init"]);
    assert!(e.read(&ts(&e, "init.json")).contains("\"skipped\""));
    assert!(!ts(&e, "welcome.pending").exists());
    assert!(ts(&e, "notice.json").exists());
}

#[test]
fn init_that_already_ran_never_queues_the_welcome() {
    let e = Env::new("w-ran");
    mkdirs(&e.state);
    std::fs::write(ts(&e, "init.json"), "{\"result\": \"applied\"}\n").unwrap();
    let o = e.ok(&["init"]);
    assert_eq!(o.stdout, "pulsar-theme: init already done (applied)\n");
    assert!(!ts(&e, "welcome.pending").exists());
}

#[test]
fn init_force_is_never_a_first_login() {
    let e = Env::new("w-force");
    e.ok(&["init", "--force"]);
    assert!(!ts(&e, "welcome.pending").exists());
    assert!(ts(&e, "notice.json").exists());
}

#[test]
fn a_resumed_init_keeps_the_first_runs_fresh_decision() {
    let e = Env::new("w-resumed");
    mkdirs(&e.state);
    mkdirs(&e.data.join("gnome-shell"));
    std::fs::write(ts(&e, "init.pending"), "{\"decision\": \"apply\", \"theme\": \"pulsar\", \"fresh\": true}\n").unwrap();
    e.ok(&["init"]);
    assert!(ts(&e, "welcome.pending").exists());
    assert!(!ts(&e, "init.pending").exists());
}

#[test]
fn a_resumed_init_from_before_the_welcome_existed_does_not_greet() {
    let e = Env::new("w-resumed-old");
    mkdirs(&e.state);
    std::fs::write(ts(&e, "init.pending"), "").unwrap();
    e.ok(&["init"]);
    assert!(e.read(&ts(&e, "init.json")).contains("\"applied\""));
    assert!(!ts(&e, "welcome.pending").exists());
    assert!(ts(&e, "notice.json").exists());
}

#[test]
fn the_login_screens_accounts_get_no_first_login_setup_welcome_or_notice() {
    let mut e = Env::new("w-greeter");
    e.with_env("XDG_SESSION_CLASS", "greeter");
    let o = e.ok(&["init"]);
    assert_eq!(o.stdout, "pulsar-theme: the login screen's account; nothing to do\n");
    assert!(!ts(&e, "init.json").exists() && !ts(&e, "welcome.pending").exists() && !ts(&e, "notice.json").exists());
    assert_eq!(e.run(&["login-account"]).status, 1);
    e.without_env("XDG_SESSION_CLASS");
    assert_eq!(e.run(&["login-account"]).status, 0);
}

#[test]
fn init_looks_at_the_account_before_xdg_user_dirs_writes_into_it() {
    let e = Env::new("w-before-userdirs");
    mkdirs(&e.config);
    std::fs::write(e.config.join("user-dirs.dirs"), "").unwrap();
    e.ok(&["init"]);
    assert!(e.read(&ts(&e, "init.json")).contains("\"fresh\": false"));
    assert!(!ts(&e, "welcome.pending").exists());
}

#[test]
fn the_picker_shortcut_is_bound_once_and_revert_takes_it_back() {
    let mut e = Env::new("w-picker");
    let picker = e.dir.join("picker");
    std::fs::write(&picker, "").unwrap();
    e.with_env("PULSAR_THEME_PICKER", picker.to_str().unwrap());
    let o = e.ok(&["init"]);
    assert!(o.stdout.contains("pulsar-theme: picker shortcut Super+T"));
    let p = "/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/pulsar-theme-picker/";
    assert_eq!(e.key(&format!("{p}binding")), "'<Super>t'");
    assert_eq!(e.key(&format!("{p}command")), "'/usr/libexec/pulsar/pulsar-theme-picker'");
    assert_eq!(e.key("/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings"), format!("['{p}']"));
    assert_eq!(e.read(&ts(&e, "welcome.pending")), "{\"shortcut\": \"<Super>t\"}");
    e.ok(&["revert", "--to", "image"]);
    assert_eq!(e.key(&format!("{p}binding")), "");
    assert_eq!(e.read(&ts(&e, "init.json")).contains("\"reverted\""), true);
}

#[test]
fn notice_delivers_once_or_keeps_it_when_nobody_answers() {
    let e = Env::new("w-notice");
    mkdirs(&e.data.join("gnome-shell"));
    e.ok(&["init"]);
    // no gdbus here: nobody to hand it to
    let o = e.run(&["notice"]);
    assert_eq!(o.status, 1);
    assert_eq!(o.stderr, "pulsar-theme: notification service not reachable; keeping the notice for next login\n");
    assert!(ts(&e, "notice.json").exists());
    e.stub("gdbus", "#!/bin/sh\nprintf 'gdbus %s\\n' \"$*\" >> \"$STUBLOG\"\necho '(uint32 7,)'\n");
    e.ok(&["notice"]);
    assert!(!ts(&e, "notice.json").exists());
    assert!(e.log().contains(
        "gdbus call --session --dest org.freedesktop.Notifications --object-path /org/freedesktop/Notifications --method org.freedesktop.Notifications.Notify pulsar-theme 0 digital.arclight.Pulsar.ThemePicker-symbolic Pulsar theme applied Themes is in the app grid."
    ));
    e.ok(&["notice"]);
}
