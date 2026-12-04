//! The screen reader (pulsar-screen), what runs it (the command menu, its
//! shortcut, `pulsar screen`), and the command menu (pulsar-menu).
//! The portal's screenshot UI needs a desktop session; what is tested here is
//! everything either side of it. tesseract and zbarimg are stubs: what they
//! make of a real screenshot was checked by hand (see the commit), and is
//! theirs to get right.
//!
//! The screen reader is rust/pulsar-screen, run from PULSAR_SCREEN
//! (rust/target/release/pulsar-screen once built, or
//! /usr/libexec/pulsar/pulsar-screen). Without it its cases skip. The crate's
//! own tests (rust/pulsar-screen/tests) run in every build and cover each of
//! these cases under its name. The shortcuts the screen reader and the menu
//! are offered on are rust/pulsar-shortcuts; its crate's tests run it on real
//! gsettings and a private keyfile store.
//!
//! The menu is rust/pulsar-menu, run from PULSAR_MENU (the image's
//! /usr/libexec/pulsar/pulsar-menu): its "menu:" case runs it as a program,
//! under a display, and skips without both. What it lists, works out and runs
//! is the crate's tests (rust/pulsar-menu/tests/menu.rs), each under the
//! name its case here had.
//!
//! Every PATH is the stand-ins and links to the few tools they use.
//! (Port of tests/desktop-commands.bats.)

#[path = "common/slice7.rs"]
mod slice7;
use slice7::*;
use std::process::{Command, Stdio};

/// What the CLI may run besides the stand-ins
const CLI_TOOLS: &[&str] = &[
    "bash", "sh", "cat", "sleep", "head", "realpath", "dirname", "basename", "jq", "sed", "awk", "grep", "tr", "cut",
    "date", "id", "uname", "mktemp", "rm", "mkdir", "env", "sort", "printf", "python3", "stat", "readlink", "wc",
];

struct Env {
    t: Tmp,
    stub: std::path::PathBuf,
    /// the stand-ins, then links to cat (the stand-ins' one tool)
    path: String,
    vars: Vec<(String, String)>,
}

fn setup() -> Env {
    // PULSAR_CLI: the CLI, a build of rust/pulsar-cli; there is no other
    // (its bash went in 2026-12), so without one every case fails here
    assert!(
        std::env::var("PULSAR_CLI").is_ok_and(|c| !c.is_empty()),
        "desktop-commands.bats runs the CLI: PULSAR_CLI=<a build of rust/pulsar-cli> (scripts/release-programs builds one)"
    );
    let t = Tmp::new();
    let home = t.join("home");
    std::fs::create_dir_all(&home).expect("home");
    let stub = t.join("stub");
    std::fs::write(t.join("notify.log"), "").expect("notify.log");
    // one argument a line, a blank line after each call
    slice7::stub(
        &stub,
        "notify-send",
        "#!/bin/sh\nfor a in \"$@\"; do printf \"%s\\n\" \"$a\"; done >> \"$NOTIFY_LOG\"; echo >> \"$NOTIFY_LOG\"\n",
    );
    slice7::stub(&stub, "wl-copy", "#!/bin/sh\ncat > \"$CLIP\"\n");
    std::fs::write(t.join("shot.png"), "").expect("shot");
    tool_links(&t.join("tools"), &["cat"]);
    let path = format!("{}:{}", stub.to_string_lossy(), t.s("tools"));
    let hs = home.to_string_lossy().into_owned();
    let vars = vec![
        ("HOME".to_string(), hs.clone()),
        ("XDG_CONFIG_HOME".to_string(), format!("{hs}/.config")),
        ("XDG_STATE_HOME".to_string(), format!("{hs}/.local/state")),
        ("NOTIFY_LOG".to_string(), t.s("notify.log")),
        ("CLIP".to_string(), t.s("clip")),
        ("PULSAR_SCREEN_IMAGE".to_string(), t.s("shot.png")),
    ];
    Env { t, stub, path, vars }
}

impl Env {
    fn vars_with<'a>(&'a self, extra: &'a [(String, String)]) -> Vec<(&'a str, &'a str)> {
        self.vars.iter().chain(extra.iter()).map(|(k, v)| (k.as_str(), v.as_str())).collect()
    }
    /// tesseract prints $OCR as it would: paragraphs, then a form feed
    fn ocr(&mut self, text: &str) {
        self.vars.retain(|(k, _)| k != "OCR");
        self.vars.push(("OCR".into(), text.into()));
        slice7::stub(
            &self.stub,
            "tesseract",
            "#!/bin/sh\n[ \"$2\" = - ] && [ \"$4\" = eng ] || { echo \"bad args: $*\" >&2; exit 1; }\nprintf \"\\n%s\\n\\n\\f\" \"$OCR\"\n",
        );
    }
    /// qr CODE...: zbarimg finds these codes, or nothing (exit 4) with none or "".
    /// Its output as zbarimg 0.23 printed it on cherenkov 2026-11-09 for a picture
    /// of two codes (one a link) and one of a contact card: --raw, each code then a
    /// newline; --xml, a <symbol> each, its data in CDATA.
    fn qr(&mut self, codes: &[&str]) {
        let dir = self.t.join("qr");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("qr");
        let mut n = 0;
        for c in codes {
            if c.is_empty() {
                continue;
            }
            n += 1;
            std::fs::write(dir.join(n.to_string()), c).expect("a code");
        }
        self.vars.retain(|(k, _)| k != "QR_DIR");
        self.vars.push(("QR_DIR".into(), dir.to_string_lossy().into_owned()));
        slice7::stub(
            &self.stub,
            "zbarimg",
            r#"#!/bin/bash
[ "$1" = --quiet ] || { echo "bad args: $*" >&2; exit 1; }
mode=$2
set -- "$QR_DIR"/*
[ -e "$1" ] || exit 4
case "$mode" in
    --raw) for f in "$@"; do cat "$f"; echo; done ;;
    --xml)
        printf "<barcodes xmlns='http://zbar.sourceforge.net/2008/barcode'>\n<source href='%s'>\n<index num='0'>\n" "$PULSAR_SCREEN_IMAGE"
        for f in "$@"; do
            printf "<symbol type='QR-Code' quality='1' orientation='UP'><polygon points='+25,+25 +25,+172 +174,+174 +172,+25'/><data><![CDATA[%s]]></data></symbol>\n" "$(cat "$f")"
        done
        printf '</index>\n</source>\n</barcodes>\n' ;;
esac
"#,
        );
    }
    fn screen(&self, prog: &str, args: &[&str]) -> Ran {
        run(prog, args, &self.path, &self.vars_with(&[]))
    }
    fn notify(&self) -> String {
        std::fs::read_to_string(self.t.join("notify.log")).expect("notify.log")
    }
    fn clear_notify(&self) {
        std::fs::write(self.t.join("notify.log"), "").expect("notify.log");
    }
    fn clip(&self) -> Option<String> {
        std::fs::read_to_string(self.t.join("clip")).ok()
    }
}

/// a screen case runs the built program, or skips
fn screen_tool() -> Option<String> {
    match std::env::var("PULSAR_SCREEN") {
        Ok(s) if std::path::Path::new(&s).is_file() => Some(s),
        _ => {
            pulsar_tests::skip("needs the program: PULSAR_SCREEN=<the built pulsar-screen>");
            None
        }
    }
}

/// $(cat file): its text less trailing newlines
fn chomp(s: &str) -> &str {
    s.trim_end_matches('\n')
}

#[test]
fn screen_text_the_text_goes_on_the_clipboard_as_read_and_the_notification_says_how_much() {
    let Some(screen) = screen_tool() else { return };
    let mut e = setup();
    e.ocr("git push origin release/26.11.1\nfatal: the remote end hung up");
    let r = e.screen(&screen, &["text"]);
    assert_eq!(r.status, 0, "{}", r.output);
    assert_eq!(chomp(&e.clip().expect("clip")), "git push origin release/26.11.1\nfatal: the remote end hung up");
    let n = e.notify();
    assert!(has_line(&n, "Copied 2 lines of text"), "{n}");
    assert!(has_line(&n, "git push origin release/26.11.1 fatal: the remote end hung up"), "{n}");
    // a file it did not make is never deleted
    assert!(e.t.join("shot.png").exists());
}

#[test]
fn screen_text_a_long_text_is_shortened_in_the_notification_never_on_the_clipboard() {
    let Some(screen) = screen_tool() else { return };
    let mut e = setup();
    // "$(printf 'word %.0s' $(seq 1 60))": the trailing space stays
    e.ocr(&"word ".repeat(60));
    let r = e.screen(&screen, &["text"]);
    assert_eq!(r.status, 0, "{}", r.output);
    assert_eq!(e.clip().expect("clip").len(), 299);
    let n = e.notify();
    assert!(has_line(&n, "Copied 1 line of text"), "{n}");
    // grep -x 'word word.*…' | wc -m: the line's characters and its newline
    let re = regex::Regex::new("^word word.*…$").expect("fixed");
    let chars: usize = n.lines().filter(|l| re.is_match(l)).map(|l| l.chars().count() + 1).sum();
    assert_eq!(chars, 121, "{n}");
}

#[test]
fn screen_text_nothing_read_means_nothing_copied_and_it_says_so() {
    let Some(screen) = screen_tool() else { return };
    let mut e = setup();
    e.ocr("");
    let r = e.screen(&screen, &["text"]);
    assert_eq!(r.status, 0, "{}", r.output);
    assert!(e.clip().is_none());
    assert!(has_line(&e.notify(), "No text found"));
}

#[test]
fn screen_qr_a_link_is_copied_and_offered_to_open_plain_text_is_just_copied() {
    let Some(screen) = screen_tool() else { return };
    let mut e = setup();
    e.qr(&["https://getpulsar.dev/blog"]);
    let r = e.screen(&screen, &["qr"]);
    assert_eq!(r.status, 0, "{}", r.output);
    assert_eq!(chomp(&e.clip().expect("clip")), "https://getpulsar.dev/blog");
    let n = e.notify();
    assert!(has_line(&n, "--action=open=Open link"), "{n}");
    assert!(has_line(&n, "Copied the QR code"), "{n}");
    e.clear_notify();
    e.qr(&["WIFI:S:home;T:WPA;P:hunter2;;"]);
    let _ = e.screen(&screen, &["qr"]);
    assert_eq!(chomp(&e.clip().expect("clip")), "WIFI:S:home;T:WPA;P:hunter2;;");
    assert!(!e.notify().contains("--action"));
    e.clear_notify();
    let _ = std::fs::remove_file(e.t.join("clip"));
    e.qr(&[""]);
    let r = e.screen(&screen, &["qr"]);
    assert_eq!(r.status, 0, "{}", r.output);
    assert!(e.clip().is_none());
    assert!(has_line(&e.notify(), "No QR code found"));
}

#[test]
fn regression_screen_qr_two_codes_are_both_copied_and_neither_is_offered_to_open() {
    let Some(screen) = screen_tool() else { return };
    let mut e = setup();
    // --raw put them on two lines; the first one's "https:" made the whole
    // two-line text "a link", handed to xdg-open as one
    e.qr(&["https://evil.example/x", "https://getpulsar.dev/blog"]);
    let r = e.screen(&screen, &["qr"]);
    assert_eq!(r.status, 0, "{}", r.output);
    assert_eq!(chomp(&e.clip().expect("clip")), "https://evil.example/x\nhttps://getpulsar.dev/blog");
    assert_eq!(
        chomp(&e.notify()),
        "--app-name=Pulsar\n--icon=edit-copy-symbolic\n--\nCopied 2 QR codes\nhttps://evil.example/x https://getpulsar.dev/blog"
    );
}

#[test]
fn screen_qr_a_code_of_several_lines_is_one_code_a_link_with_more_after_it_is_not_offered() {
    let Some(screen) = screen_tool() else { return };
    let mut e = setup();
    e.qr(&["BEGIN:VCARD\nN:Doe;John\nTEL:+15551234\nEND:VCARD"]);
    let r = e.screen(&screen, &["qr"]);
    assert_eq!(r.status, 0, "{}", r.output);
    assert_eq!(chomp(&e.clip().expect("clip")), "BEGIN:VCARD\nN:Doe;John\nTEL:+15551234\nEND:VCARD");
    assert!(has_line(&e.notify(), "Copied the QR code"));
    e.clear_notify();
    e.qr(&["https://getpulsar.dev/\nrm -rf ~"]);
    let r = e.screen(&screen, &["qr"]);
    assert_eq!(r.status, 0, "{}", r.output);
    let n = e.notify();
    assert!(has_line(&n, "Copied the QR code"), "{n}");
    assert_eq!(n.lines().filter(|l| l.contains("--action")).count(), 0, "{n}");
}

#[test]
fn screen_a_missing_reader_is_said_in_words_and_a_bad_call_is_a_usage_error() {
    let Some(screen) = screen_tool() else { return };
    let e = setup();
    // a PATH with nothing on it but the stubs: no tesseract
    let r = run(&screen, &["text"], &e.stub.to_string_lossy(), &e.vars_with(&[]));
    assert_eq!(r.status, 1, "{}", r.output);
    assert!(has_line(&e.notify(), "tesseract is not installed here."), "{}", e.notify());
    let r = e.screen(&screen, &["ocr"]);
    assert_eq!(r.status, 2, "{}", r.output);
    assert!(r.output.contains("usage: pulsar screen text | qr"), "{}", r.output);
}

#[test]
fn the_menu_the_shortcut_and_pulsar_screen_run_the_screen_reader_the_image_installs() {
    let m = read("rust/pulsar-menu/src/lib.rs");
    assert!(m.contains(r#"libexec: get("PULSAR_LIBEXEC").unwrap_or_else(|| "/usr/libexec/pulsar".into()),"#));
    assert!(m.contains(r#"s(&[&format!("{le}/pulsar-screen"), "text"]),"#));
    assert!(m.contains(r#"s(&[&format!("{le}/pulsar-screen"), "qr"]),"#));
    let sc = read("rust/pulsar-shortcuts/src/lib.rs");
    assert!(has_line(&sc, r#"pub const LIBEXEC: &str = "/usr/libexec/pulsar";"#));
    assert!(sc.contains(r#"command: format!("{LIBEXEC}/pulsar-screen text"),"#));
    assert!(read("rust/pulsar-cli/src/desktop.rs").contains(r#"common::env_or("PULSAR_SCREEN_TOOL", "/usr/libexec/pulsar/pulsar-screen")"#));
    assert!(image_installs_rust("pulsar-screen"));
    assert!(image_installs_rust("pulsar-shortcuts"));
    assert!(image_installs_rust("pulsar-menu"));
}

#[test]
fn the_shortcuts_are_offered_at_every_login_by_the_program_the_image_installs() {
    assert!(file_has_line(
        "system_files/usr/lib/systemd/user/pulsar-shortcuts.service",
        "ExecStart=/usr/libexec/pulsar/pulsar-shortcuts"
    ));
    assert!(image_enables_global("pulsar-shortcuts.service"));
    assert!(image_installs_rust("pulsar-shortcuts"));
}

#[test]
fn pulsar_screen_hands_text_qr_to_the_tool_and_nothing_else() {
    let e = setup();
    // PULSAR_CLI: the CLI, a build of rust/pulsar-cli (setup() fails without it)
    let pulsar = std::env::var("PULSAR_CLI").unwrap_or_default();
    let mut extra: Vec<(String, String)> = Vec::new();
    slice7::stub(&e.stub, "tool", "#!/bin/sh\necho \"tool $*\"\n");
    std::fs::write(e.t.join("m.json"), "{}\n").expect("manifest");
    extra.push(("PULSAR_SCREEN_TOOL".into(), e.stub.join("tool").to_string_lossy().into_owned()));
    extra.push(("PULSAR_MANIFEST".into(), e.t.s("m.json")));
    let available: Vec<&str> = CLI_TOOLS
        .iter()
        .copied()
        .filter(|x| ["/usr/bin", "/bin"].iter().any(|d| std::path::Path::new(d).join(x).exists()))
        .collect();
    tool_links(&e.t.join("cli-tools"), &available);
    let path_var = format!("{}:{}", e.stub.to_string_lossy(), e.t.s("cli-tools"));
    let vars = e.vars_with(&extra);
    let r = run(&pulsar, &["screen", "qr"], &path_var, &vars);
    assert_eq!(r.output, "tool qr");
    let r = run(&pulsar, &["screen", "text", "extra"], &path_var, &vars);
    assert_ne!(r.status, 0, "{}", r.output);
    let r = run(&pulsar, &["screen", "ocr"], &path_var, &vars);
    assert_ne!(r.status, 0, "{}", r.output);
    assert!(r.output.contains("usage: pulsar screen text | qr"), "{}", r.output);
}

// ---------------------------------------------------------------------------
// pulsar-menu, run as a program: under the display the test has (root-check
// gives it a private headless one), with a PATH of stand-ins and links to the
// few tools they use, never the image's
// ---------------------------------------------------------------------------

#[test]
fn menu_opened_it_asks_the_cli_for_the_live_sessions_and_the_default_agent_opened_again_the_open_one_closes_and_both_end_with_0(
) {
    let menu = std::env::var("PULSAR_MENU").unwrap_or_default();
    if menu.is_empty() {
        pulsar_tests::skip("no PULSAR_MENU (a build of rust/pulsar-menu)");
        return;
    }
    let display = format!(
        "{}{}",
        std::env::var("WAYLAND_DISPLAY").unwrap_or_default(),
        std::env::var("DISPLAY").unwrap_or_default()
    );
    if display.is_empty() {
        pulsar_tests::skip("no display");
        return;
    }
    let e = setup();
    let home = e.t.s("home");
    // menu_env: the stand-in CLI, a PATH of stand-ins and links, and nothing
    // of the caller's environment but the display, the bus and the home
    let bus = AppBus::start(&e.t).expect("no bus");
    let links = e.t.join("links");
    tool_links(&links, &["sh", "cat", "sleep"]);
    let calls = e.t.join("calls");
    std::fs::write(&calls, "").expect("calls");
    slice7::stub(
        &e.stub,
        "pulsar",
        &format!(
            "#!/bin/sh\necho \"pulsar $*\" >> \"{c}\"\ncase \"$*\" in\n\"agent sessions --json\") echo '[{{\"name\": \"fix\", \"agent\": \"claude\", \"state\": \"waiting\", \"dir\": \"{home}/p\"}}]' ;;\n\"agent default\") echo claude ;;\nesac\n",
            c = calls.to_string_lossy()
        ),
    );
    let menu_cmd = |stderr: Stdio| {
        let mut c = Command::new(&menu);
        c.env_clear()
            .env("HOME", &home)
            .env("PATH", format!("{}:{}", e.stub.to_string_lossy(), links.to_string_lossy()))
            .env("PULSAR_CLI", e.stub.join("pulsar"))
            .env("XDG_CACHE_HOME", format!("{home}/.cache"));
        for (k, v) in app_env_vars(&bus.address) {
            c.env(k, v);
        }
        c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(stderr);
        no_core(&mut c);
        c
    };
    let first_err = std::fs::File::create(e.t.join("first.err")).expect("first.err");
    let mut first = menu_cmd(Stdio::from(first_err)).spawn().expect("the menu");
    let read_calls = || std::fs::read_to_string(&calls).unwrap_or_default();
    for _ in 0..100 {
        let c = read_calls();
        if has_line(&c, "pulsar agent sessions --json") && has_line(&c, "pulsar agent default") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let first_err_text = || std::fs::read_to_string(e.t.join("first.err")).unwrap_or_default();
    if !has_line(&read_calls(), "pulsar agent sessions --json") || !has_line(&read_calls(), "pulsar agent default") {
        let _ = first.kill();
        let _ = first.wait();
        panic!("{}{}", read_calls(), first_err_text());
    }
    // the shortcut pressed again: a second launch, which closes the open menu
    let second = menu_cmd(Stdio::piped()).output().expect("the second menu");
    if !second.status.success() {
        let _ = first.kill();
        let _ = first.wait();
        panic!("second: {:?} {}", second.status, String::from_utf8_lossy(&second.stderr));
    }
    let mut ended = None;
    for _ in 0..100 {
        if let Some(st) = first.try_wait().expect("wait") {
            ended = Some(st);
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let Some(st) = ended else {
        unsafe { libc::kill(first.id() as i32, libc::SIGTERM) };
        let _ = first.wait();
        panic!("the open menu stayed open");
    };
    assert!(st.success(), "first: {st:?} {}", first_err_text());
    // it ran nothing else: no session opened, no command started
    let mut seen: Vec<&str> = Vec::new();
    let c = read_calls();
    for l in c.lines() {
        if !seen.contains(&l) {
            seen.push(l);
        }
    }
    seen.sort();
    assert_eq!(seen, vec!["pulsar agent default", "pulsar agent sessions --json"], "{c}");
}
