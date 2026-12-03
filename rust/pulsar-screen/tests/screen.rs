//! The screen cases of tests/desktop-commands.bats, run against the binary
//! with the bats file's stand-ins: a notify-send that logs one argument a
//! line and a blank line after each call, a wl-copy that keeps what it was
//! given, a tesseract that prints its text as tesseract does (paragraphs,
//! then a form feed), and a zbarimg that prints `--xml` as zbarimg 0.23
//! did. Two bats cases imported the Python module to call safe_link and
//! portal_result; here they call the library's own (safe_link_offers_...
//! and closing_the_screenshot_ui_...). Then what the bats file leaves out:
//! the click that opens the link, the screenshot portal unreachable, a
//! reader or wl-copy that fails, a code zbar gives as base64, no
//! notify-send, and the link urlparse refuses.
//!
//! Each run's PATH is its stand-in folder and a folder with a link to cat
//! (what the stand-ins use), never the system's own folders; its session
//! bus is a socket that isn't there, and it can't dump core.

use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_pulsar-screen");
const TOOLS: [&str; 1] = ["cat"];

const NOTIFY_SEND: &str = "#!/bin/sh\nfor a in \"$@\"; do printf \"%s\\n\" \"$a\"; done >> \"$NOTIFY_LOG\"; echo >> \"$NOTIFY_LOG\"\n\
    [ -z \"$NOTIFY_ANSWER\" ] || echo \"$NOTIFY_ANSWER\"\n";
const WL_COPY: &str = "#!/bin/sh\ncat > \"$CLIP\"\nexit ${WL_COPY_EXIT:-0}\n";
/// Its /proc stat first (field 6, the session, is its own pid when it leads
/// one), then the link.
const XDG_OPEN: &str = "#!/bin/sh\ncat /proc/$$/stat > \"$OPENED.stat\"\nprintf '%s\\n' \"$@\" > \"$OPENED\"\n";

/// A tool's path on the PATH the tests were started with.
fn which(tool: &str) -> PathBuf {
    std::env::var_os("PATH")
        .and_then(|p| std::env::split_paths(&p).map(|d| d.join(tool)).find(|f| f.is_file()))
        .unwrap_or_else(|| panic!("{tool} is not on PATH"))
}

fn write_exe(p: &Path, body: &str) {
    std::fs::write(p, body).unwrap();
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

struct T {
    dir: PathBuf,
}

struct Run {
    status: i32,
    stdout: String,
    stderr: String,
}

impl T {
    fn new(name: &str) -> T {
        let dir = std::env::temp_dir().join(format!("pulsar-screen-test.{}.{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("stub")).unwrap();
        std::fs::create_dir_all(dir.join("tools")).unwrap();
        for tool in TOOLS {
            std::os::unix::fs::symlink(which(tool), dir.join("tools").join(tool)).unwrap();
        }
        write_exe(&dir.join("stub/notify-send"), NOTIFY_SEND);
        write_exe(&dir.join("stub/wl-copy"), WL_COPY);
        std::fs::write(dir.join("shot.png"), b"").unwrap();
        std::fs::write(dir.join("notify.log"), b"").unwrap();
        T { dir }
    }

    fn p(&self, rel: &str) -> PathBuf {
        self.dir.join(rel)
    }

    fn read(&self, rel: &str) -> Option<String> {
        std::fs::read_to_string(self.p(rel)).ok()
    }

    fn log(&self) -> String {
        self.read("notify.log").unwrap_or_default()
    }

    fn log_has_line(&self, line: &str) -> bool {
        self.log().lines().any(|l| l == line)
    }

    fn clip(&self) -> Option<String> {
        self.read("clip")
    }

    fn reset(&self) {
        std::fs::write(self.p("notify.log"), b"").unwrap();
        let _ = std::fs::remove_file(self.p("clip"));
    }

    /// tesseract prints `text` as it would: paragraphs, then a form feed.
    fn ocr(&self, text: &str) {
        std::fs::write(self.p("ocr"), text).unwrap();
        write_exe(
            &self.p("stub/tesseract"),
            "#!/bin/sh\n[ \"$2\" = - ] && [ \"$4\" = eng ] || { echo \"bad args: $*\" >&2; exit 1; }\n\
             [ -z \"$OCR_FAIL\" ] || { echo \"$OCR_FAIL\" >&2; exit 1; }\n\
             printf '\\n'; cat \"$T/ocr\"; printf '\\n\\n\\f'\n",
        );
    }

    /// zbarimg finds these codes (each data in CDATA, as zbarimg 0.23
    /// prints --xml), or nothing (exit 4) with none.
    fn qr(&self, codes: &[&str]) {
        self.qr_data(&codes.iter().map(|c| format!("<data><![CDATA[{c}]]></data>")).collect::<Vec<_>>());
    }

    fn qr_data(&self, datas: &[String]) {
        let mut xml = String::new();
        if !datas.is_empty() {
            xml.push_str("<barcodes xmlns='http://zbar.sourceforge.net/2008/barcode'>\n<source href='shot.png'>\n<index num='0'>\n");
            for d in datas {
                xml.push_str(&format!(
                    "<symbol type='QR-Code' quality='1' orientation='UP'><polygon points='+25,+25 +25,+172 +174,+174 +172,+25'/>{d}</symbol>\n"
                ));
            }
            xml.push_str("</index>\n</source>\n</barcodes>\n");
        }
        std::fs::write(self.p("zbar.xml"), xml).unwrap();
        write_exe(
            &self.p("stub/zbarimg"),
            "#!/bin/sh\n[ \"$1\" = --quiet ] && [ \"$2\" = --xml ] || { echo \"bad args: $*\" >&2; exit 1; }\n\
             [ -s \"$T/zbar.xml\" ] || exit 4\ncat \"$T/zbar.xml\"\n",
        );
    }

    /// The command the bats file's setup gives: the stand-ins first on PATH,
    /// the picture a file of the test's own, no session bus to reach.
    fn cmd(&self, args: &[&str]) -> Command {
        let mut c = Command::new(BIN);
        c.args(args)
            .env_clear()
            .env("PATH", format!("{}:{}", self.p("stub").display(), self.p("tools").display()))
            .env("HOME", &self.dir)
            .env("T", &self.dir)
            .env("NOTIFY_LOG", self.p("notify.log"))
            .env("CLIP", self.p("clip"))
            .env("OPENED", self.p("opened"))
            .env("PULSAR_SCREEN_IMAGE", self.p("shot.png"))
            .env("DBUS_SESSION_BUS_ADDRESS", format!("unix:path={}", self.p("no-bus").display()))
            .env("XDG_RUNTIME_DIR", &self.dir)
            .stdin(Stdio::null());
        unsafe {
            c.pre_exec(|| {
                let zero = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
                libc::setrlimit(libc::RLIMIT_CORE, &zero);
                Ok(())
            });
        }
        c
    }

    fn go(&self, mut c: Command) -> Run {
        let o = c.output().unwrap();
        Run {
            status: o.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
        }
    }

    fn run(&self, args: &[&str]) -> Run {
        self.go(self.cmd(args))
    }
}

impl Drop for T {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn screen_text_the_text_goes_on_the_clipboard_as_read_and_the_notification_says_how_much() {
    let t = T::new("text");
    t.ocr("git push origin release/26.11.1\nfatal: the remote end hung up");
    let r = t.run(&["text"]);
    assert_eq!(r.status, 0, "{}", r.stderr);
    assert_eq!(t.clip().as_deref(), Some("git push origin release/26.11.1\nfatal: the remote end hung up"));
    assert!(t.log_has_line("Copied 2 lines of text"), "{}", t.log());
    assert!(t.log_has_line("git push origin release/26.11.1 fatal: the remote end hung up"));
    // a file it did not make is never deleted
    assert!(t.p("shot.png").exists());
}

#[test]
fn screen_text_a_long_text_is_shortened_in_the_notification_never_on_the_clipboard() {
    let t = T::new("long");
    t.ocr(&"word ".repeat(60));
    let r = t.run(&["text"]);
    assert_eq!(r.status, 0, "{}", r.stderr);
    assert_eq!(t.clip().unwrap().len(), 299);
    assert!(t.log_has_line("Copied 1 line of text"));
    let short: Vec<String> = t.log().lines().filter(|l| l.starts_with("word word") && l.ends_with('…')).map(String::from).collect();
    assert_eq!(short.len(), 1);
    assert_eq!(short[0].chars().count(), 120);
}

#[test]
fn screen_text_nothing_read_means_nothing_copied_and_it_says_so() {
    let t = T::new("nothing");
    t.ocr("");
    let r = t.run(&["text"]);
    assert_eq!(r.status, 0);
    assert!(t.clip().is_none());
    assert!(t.log_has_line("No text found"));
}

#[test]
fn screen_qr_a_link_is_copied_and_offered_to_open_plain_text_is_just_copied() {
    let t = T::new("qr");
    t.qr(&["https://getpulsar.dev/blog"]);
    let r = t.run(&["qr"]);
    assert_eq!(r.status, 0, "{}", r.stderr);
    assert_eq!(t.clip().as_deref(), Some("https://getpulsar.dev/blog"));
    assert!(t.log_has_line("--action=open=Open link"), "{}", t.log());
    assert!(t.log_has_line("Copied the QR code"));
    t.reset();
    t.qr(&["WIFI:S:home;T:WPA;P:hunter2;;"]);
    t.run(&["qr"]);
    assert_eq!(t.clip().as_deref(), Some("WIFI:S:home;T:WPA;P:hunter2;;"));
    assert!(!t.log().contains("--action"));
    t.reset();
    t.qr(&[]);
    let r = t.run(&["qr"]);
    assert_eq!(r.status, 0);
    assert!(t.clip().is_none());
    assert!(t.log_has_line("No QR code found"));
}

#[test]
fn regression_screen_qr_two_codes_are_both_copied_and_neither_is_offered_to_open() {
    // --raw put them on two lines; the first one's "https:" made the whole
    // two-line text "a link", handed to xdg-open as one
    let t = T::new("two");
    t.qr(&["https://evil.example/x", "https://getpulsar.dev/blog"]);
    let r = t.run(&["qr"]);
    assert_eq!(r.status, 0, "{}", r.stderr);
    assert_eq!(t.clip().as_deref(), Some("https://evil.example/x\nhttps://getpulsar.dev/blog"));
    assert_eq!(
        t.log(),
        "--app-name=Pulsar\n--icon=edit-copy-symbolic\n--\nCopied 2 QR codes\nhttps://evil.example/x https://getpulsar.dev/blog\n\n"
    );
}

#[test]
fn screen_qr_a_code_of_several_lines_is_one_code_a_link_with_more_after_it_is_not_offered() {
    let t = T::new("lines");
    t.qr(&["BEGIN:VCARD\nN:Doe;John\nTEL:+15551234\nEND:VCARD"]);
    let r = t.run(&["qr"]);
    assert_eq!(r.status, 0, "{}", r.stderr);
    assert_eq!(t.clip().as_deref(), Some("BEGIN:VCARD\nN:Doe;John\nTEL:+15551234\nEND:VCARD"));
    assert!(t.log_has_line("Copied the QR code"));
    t.reset();
    t.qr(&["https://getpulsar.dev/\nrm -rf ~"]);
    let r = t.run(&["qr"]);
    assert_eq!(r.status, 0, "{}", r.stderr);
    assert!(t.log_has_line("Copied the QR code"));
    assert!(!t.log().contains("--action"));
}

/// The bats case that loaded the Python module and called safe_link.
#[test]
fn screen_qr_only_a_plain_http_s_link_with_a_host_is_offered_to_open() {
    let cases = [
        ("https://getpulsar.dev/blog?a=1#b", true),
        ("http://192.168.1.1/", true),
        ("HTTPS://getpulsar.dev/", true),
        ("https:///etc/passwd", false),
        ("file:///etc/passwd", false),
        ("javascript:alert(1)", false),
        ("https://a.example/ b", false),
        ("https://a.example/\tb", false),
        ("https://a.example/\x1b[2J", false),
        ("getpulsar.dev", false),
    ];
    for (code, offered) in cases {
        assert_eq!(pulsar_screen::safe_link(code), Ok(offered.then_some(code)), "{code:?}");
    }
}

/// The bats case that loaded the Python module and called portal_result,
/// its stderr and stdout in one stream, in order.
#[test]
fn screen_closing_the_screenshot_ui_is_silent_only_a_real_failure_is_said() {
    // GNOME's portal answers 2, not 1, when the person presses Esc
    let mut out: Vec<u8> = Vec::new();
    for (code, uri) in [
        (1, None),
        (2, None),
        (0, Some("file:///home/u/Pictures/Screenshots/Screenshot%20From%20x.png")),
        (0, None),
        (0, Some("")),
        (3, Some("file:///x.png")),
    ] {
        let mut err: Vec<u8> = Vec::new();
        let r = pulsar_screen::portal_result(code, uri, &mut err);
        out.extend_from_slice(&err);
        let shown = match r {
            Ok(None) => "None".to_string(),
            Ok(Some(p)) => format!("'{p}'"),
            Err(e) => format!("error: {e}"),
        };
        out.extend_from_slice(format!("{code} {shown}\n").as_bytes());
    }
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "1 None\n\
         pulsar-screen: the portal answered 2 (closed, or failed)\n\
         2 None\n\
         0 '/home/u/Pictures/Screenshots/Screenshot From x.png'\n\
         0 error: the screenshot portal did not return a picture\n\
         0 error: the screenshot portal did not return a picture\n\
         3 error: the screenshot portal did not return a picture\n"
    );
}

#[test]
fn screen_a_missing_reader_is_said_in_words_and_a_bad_call_is_a_usage_error() {
    // a PATH with nothing on it but the stubs: no tesseract
    let t = T::new("missing");
    let mut c = t.cmd(&["text"]);
    c.env("PATH", t.p("stub"));
    let r = t.go(c);
    assert_eq!(r.status, 1);
    assert!(t.log_has_line("tesseract is not installed here."), "{}", t.log());
    let r = t.run(&["ocr"]);
    assert_eq!(r.status, 2);
    assert!(r.stderr.contains("usage: pulsar screen text | qr"));
    for args in [&[][..], &["text", "qr"][..], &["TEXT"][..]] {
        assert_eq!(t.run(args).status, 2, "{args:?}");
    }
}

#[test]
fn a_click_on_open_link_opens_it_in_a_session_of_its_own() {
    let t = T::new("click");
    write_exe(&t.p("stub/xdg-open"), XDG_OPEN);
    t.qr(&["https://getpulsar.dev/blog"]);
    let mut c = t.cmd(&["qr"]);
    c.env("NOTIFY_ANSWER", "open");
    let r = t.go(c);
    assert_eq!(r.status, 0, "{}", r.stderr);
    // not waited for: give it a moment
    let mut opened = None;
    for _ in 0..100 {
        opened = t.read("opened");
        if opened.is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    assert_eq!(opened.as_deref(), Some("https://getpulsar.dev/blog\n"));
    // start_new_session: it leads a session, so it outlives this one's end
    let stat = t.read("opened.stat").unwrap();
    let after = &stat[stat.rfind(')').unwrap() + 2..];
    let fields: Vec<&str> = after.split(' ').collect();
    let pid = stat.split(' ').next().unwrap();
    assert_eq!(fields[3], pid, "session of {stat}");
    // any other answer opens nothing
    let _ = std::fs::remove_file(t.p("opened"));
    let mut c = t.cmd(&["qr"]);
    c.env("NOTIFY_ANSWER", "Open");
    t.go(c);
    std::thread::sleep(std::time::Duration::from_millis(200));
    assert!(t.read("opened").is_none());
}

#[test]
fn without_the_portal_nothing_is_copied_and_the_reason_is_said() {
    let t = T::new("nobus");
    t.ocr("text");
    let mut c = t.cmd(&["text"]);
    c.env_remove("PULSAR_SCREEN_IMAGE");
    let r = t.go(c);
    assert_eq!(r.status, 1, "{}", r.stderr);
    assert!(t.clip().is_none());
    assert_eq!(
        t.log(),
        "--app-name=Pulsar\n--icon=edit-copy-symbolic\n--\nCan't take a screenshot\n\
         Nothing was copied.\ng-io-error-quark: Could not connect: No such file or directory (1)\n\n"
    );
}

#[test]
fn a_reader_that_fails_is_said_and_nothing_is_copied() {
    let t = T::new("fails");
    t.ocr("text");
    let mut c = t.cmd(&["text"]);
    c.env("OCR_FAIL", "  Error, cannot read input file  ");
    let r = t.go(c);
    assert_eq!(r.status, 1);
    assert!(t.clip().is_none());
    assert!(t.log_has_line("Can't read the screen"));
    assert!(t.log().contains("Nothing was copied.\ntesseract failed: Error, cannot read input file\n"), "{}", t.log());
    assert!(t.p("shot.png").exists());
}

#[test]
fn wl_copy_failing_ends_it_as_the_original_s_traceback_did() {
    let t = T::new("wlfail");
    t.ocr("text");
    let mut c = t.cmd(&["text"]);
    c.env("WL_COPY_EXIT", "3");
    let r = t.go(c);
    assert_eq!(r.status, 1);
    assert_eq!(r.stderr, "subprocess.CalledProcessError: Command ['wl-copy'] returned non-zero exit status 3.\n");
    assert_eq!(t.log(), "");
}

#[test]
fn a_code_zbar_gives_as_base64_is_copied_decoded() {
    let t = T::new("b64");
    t.qr_data(&["<data format='base64' length='5'><![CDATA[aMOpbGxv]]></data>".to_string()]);
    let r = t.run(&["qr"]);
    assert_eq!(r.status, 0, "{}", r.stderr);
    assert_eq!(t.clip().as_deref(), Some("héllo"));
    t.reset();
    t.qr_data(&["<data format='base64'><![CDATA[aGk]]></data>".to_string()]);
    let r = t.run(&["qr"]);
    assert_eq!(r.status, 1);
    assert!(t.log().contains("Nothing was copied.\nIncorrect padding\n"), "{}", t.log());
}

#[test]
fn without_notify_send_the_notification_is_printed() {
    let t = T::new("nonotify");
    std::fs::remove_file(t.p("stub/notify-send")).unwrap();
    t.ocr("one\ntwo");
    let r = t.run(&["text"]);
    assert_eq!(r.status, 0, "{}", r.stderr);
    assert_eq!(r.stdout, "Copied 2 lines of text\none two\n");
    assert_eq!(t.clip().as_deref(), Some("one\ntwo"));
}

#[test]
fn a_link_urlparse_refuses_is_copied_then_ends_it_as_the_original_s_traceback_did() {
    let t = T::new("ipv6");
    t.qr(&["http://[::1/"]);
    let r = t.run(&["qr"]);
    assert_eq!(r.status, 1);
    assert_eq!(r.stderr, "ValueError: Invalid IPv6 URL\n");
    assert_eq!(t.clip().as_deref(), Some("http://[::1/"));
    assert_eq!(t.log(), "");
}
