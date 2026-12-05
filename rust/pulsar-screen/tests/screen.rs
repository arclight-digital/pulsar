//! pulsar-screen against stand-ins: a notify-send that logs one argument a
//! line and a blank line after each call, a wl-copy that keeps what it was
//! given, a tesseract that prints its text as tesseract does (paragraphs,
//! then a form feed), and a zbarimg that prints `--xml` as zbarimg 0.23
//! did. Also the click that opens the link, the screenshot portal
//! unreachable, a reader or wl-copy that fails, a code zbar gives as
//! base64, no notify-send, and Ctrl-C.
//!
//! Each run's PATH is its stand-in folder and a folder with a link to cat
//! (what the stand-ins use) and, for the stand-ins that wait to be
//! stopped, sleep: never the system's own folders. Its session bus is a
//! socket that isn't there, except in the portal test, where the test
//! serves a stand-in bus and portal itself (portal_bus). It can't dump core,
//! and the only signal a test sends is SIGINT.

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

    /// The stand-ins first on PATH,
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
        ("http://[::1]:8080/", true),
        // a link GLib can't read
        ("http://[::1/", false),
        // a host that is not ASCII: a full-width slash a browser may fold into "/"
        ("https://getpulsar.dev\u{ff0f}x.example/", false),
    ];
    for (code, offered) in cases {
        assert_eq!(pulsar_screen::safe_link(code), offered.then_some(code), "{code:?}");
    }
}

/// portal_result's note and answer in one stream, in order.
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
            Ok(Some(p)) => format!("'{}'", p.display()),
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
         Nothing was copied.\nCould not connect: No such file or directory\n\n"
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
fn wl_copy_failing_is_said_on_stderr_and_nothing_more_is_notified() {
    let t = T::new("wlfail");
    t.ocr("text");
    let mut c = t.cmd(&["text"]);
    c.env("WL_COPY_EXIT", "3");
    let r = t.go(c);
    assert_eq!(r.status, 1);
    assert_eq!(r.stderr, "pulsar-screen: wl-copy failed (exit status: 3); nothing was copied\n");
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
    // GLib decodes what whole groups there are: none here, so no code
    assert_eq!(r.status, 0);
    assert_eq!(t.clip().as_deref(), None);
    assert!(t.log_has_line("No QR code found"), "{}", t.log());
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
fn a_link_that_cant_be_read_as_one_is_copied_and_not_offered() {
    let t = T::new("ipv6");
    t.qr(&["http://[::1/"]);
    let r = t.run(&["qr"]);
    assert_eq!(r.status, 0, "{}", r.stderr);
    assert_eq!(t.clip().as_deref(), Some("http://[::1/"));
    assert!(t.log_has_line("Copied the QR code"));
    assert!(!t.log().contains("--action"));
}

// ---------------------------------------------------------------------------
// Ctrl-C while a command is waited for: the command is stopped, a
// screenshot the portal made is deleted, and the status is 130.
// ---------------------------------------------------------------------------

/// A tesseract that says it started (its pid) and then sleeps, as a reader
/// busy with a big picture does.
const SLOW_READER: &str = "#!/bin/sh\necho $$ > \"$T/reader.pid\"\nexec sleep \"${READER_SLEEP:-30}\"\n";

/// Whether `pid` is running (a zombie is not).
fn alive(pid: i32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .is_ok_and(|s| s.rsplit(')').next().and_then(|r| r.split_whitespace().next()) != Some("Z"))
}

/// Start `c`, wait for the reader to start, give it 0.2 s, send SIGINT to
/// the program alone; how the program ended, how long that took, and the
/// reader's pid.
fn interrupt_while_reading(t: &T, mut c: Command) -> (std::process::Output, std::time::Duration, i32) {
    c.stdout(Stdio::piped()).stderr(Stdio::piped());
    let child = c.spawn().unwrap();
    let mut pid = None;
    for _ in 0..500 {
        pid = t.read("reader.pid").and_then(|p| p.trim().parse::<i32>().ok());
        if pid.is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let reader = pid.expect("the reader started");
    std::thread::sleep(std::time::Duration::from_millis(200));
    let at = std::time::Instant::now();
    unsafe { libc::kill(child.id() as i32, libc::SIGINT) };
    let out = child.wait_with_output().unwrap();
    (out, at.elapsed(), reader)
}

/// Ctrl-C while the reader runs stops it; nothing is said or copied. (A
/// picture it didn't make stays; the portal test below has one it made.)
#[test]
fn ctrl_c_while_the_reader_runs_stops_it_and_ends_with_130() {
    let t = T::new("ctrlc");
    std::os::unix::fs::symlink(which("sleep"), t.p("tools/sleep")).unwrap();
    write_exe(&t.p("stub/tesseract"), SLOW_READER);
    let (out, took, reader) = interrupt_while_reading(&t, t.cmd(&["text"]));
    assert_eq!(out.status.code(), Some(130), "{:?}", out.status);
    assert!(out.stderr.is_empty() && out.stdout.is_empty());
    assert!(!alive(reader), "the reader was left running");
    assert!(took < std::time::Duration::from_secs(10), "{took:?}");
    assert_eq!(t.log(), "");
    assert!(t.clip().is_none());
    assert!(t.p("shot.png").exists());
}

/// The same for wl-copy and notify-send, the other commands it waits for.
#[test]
fn ctrl_c_while_wl_copy_or_notify_send_runs_stops_it_too() {
    for (name, body) in [
        ("wl-copy", "#!/bin/sh\ncat > \"$CLIP\"\necho $$ > \"$T/reader.pid\"\nexec sleep 30\n"),
        (
            "notify-send",
            "#!/bin/sh\nfor a in \"$@\"; do printf \"%s\\n\" \"$a\"; done >> \"$NOTIFY_LOG\"\necho $$ > \"$T/reader.pid\"\nexec sleep 30\n",
        ),
    ] {
        let t = T::new(&format!("ctrlc-{name}"));
        std::os::unix::fs::symlink(which("sleep"), t.p("tools/sleep")).unwrap();
        t.ocr("hello");
        write_exe(&t.p("stub").join(name), body);
        let (out, took, pid) = interrupt_while_reading(&t, t.cmd(&["text"]));
        assert_eq!(out.status.code(), Some(130), "{name}: {:?}", out.status);
        assert!(out.stderr.is_empty(), "{name}");
        assert!(!alive(pid), "{name} was left running");
        assert!(took < std::time::Duration::from_secs(10), "{name} was waited out, not stopped: {took:?}");
        assert_eq!(t.clip().as_deref(), Some("hello"), "{name}");
    }
}

/// Started with SIGINT ignored (a job a shell put in the background), it
/// stays ignored: the run goes on to its end.
#[test]
fn ctrl_c_ignored_at_start_stays_ignored() {
    let t = T::new("ctrlc-ignored");
    std::os::unix::fs::symlink(which("sleep"), t.p("tools/sleep")).unwrap();
    write_exe(&t.p("stub/tesseract"), SLOW_READER);
    let mut c = t.cmd(&["text"]);
    c.env("READER_SLEEP", "1");
    unsafe {
        c.pre_exec(|| {
            libc::signal(libc::SIGINT, libc::SIG_IGN);
            Ok(())
        });
    }
    let (out, _, _) = interrupt_while_reading(&t, c);
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(out.stderr.is_empty());
    assert!(t.log_has_line("No text found"), "{}", t.log());
}

/// A stand-in session bus with a stand-in screenshot portal on it, served
/// from this process (the toolchain image has no bus daemon): it answers
/// what GDBus asks of a bus (Hello, AddMatch, GetNameOwner and the like)
/// and the portal's Screenshot call, makes `shot` fresh, as the portal
/// does, and sends the Response the portal would: `code` and a uri to it.
/// Its address.
fn portal_bus(dir: &Path, code: u32, shot: &Path) -> String {
    use glib::prelude::*;
    let address = format!("unix:path={}", dir.join("bus").display());
    let (ready, wait) = std::sync::mpsc::channel();
    let (addr, shot) = (address.clone(), shot.to_path_buf());
    std::thread::spawn(move || {
        let ctx = glib::MainContext::new();
        ctx.with_thread_default(|| {
            let guid = gio::dbus_generate_guid();
            let server =
                gio::DBusServer::new_sync(&addr, gio::DBusServerFlags::NONE, &guid, None, gio::Cancellable::NONE).unwrap();
            server.connect_new_connection(move |_, conn| {
                let shot = shot.clone();
                conn.add_filter(move |conn, msg, incoming| {
                    if !incoming || msg.message_type() != gio::DBusMessageType::MethodCall {
                        return Some(msg.clone());
                    }
                    let reply = msg.new_method_reply();
                    let mut response = None;
                    match msg.member().as_deref() {
                        Some("Hello") => reply.set_body(&(":1.1",).to_variant()),
                        Some("GetNameOwner") => reply.set_body(&(":1.0",).to_variant()),
                        Some("Screenshot") => {
                            let options = msg.body().unwrap().child_value(1);
                            let token = (0..options.n_children())
                                .map(|i| options.child_value(i))
                                .find(|e| e.child_value(0).str() == Some("handle_token"))
                                .and_then(|e| e.child_value(1).as_variant())
                                .and_then(|v| v.str().map(String::from))
                                .unwrap();
                            let handle = format!("/org/freedesktop/portal/desktop/request/1_1/{token}");
                            reply.set_body(&(glib::variant::ObjectPath::try_from(handle.clone()).unwrap(),).to_variant());
                            std::fs::write(&shot, b"png").unwrap();
                            let uri = std::collections::HashMap::from([(
                                "uri".to_string(),
                                format!("file://{}", shot.display()).to_variant(),
                            )]);
                            let signal = gio::DBusMessage::new_signal(&handle, "org.freedesktop.portal.Request", "Response");
                            signal.set_sender(Some(":1.0"));
                            signal.set_destination(Some(":1.1"));
                            signal.set_body(&(code, uri).to_variant());
                            response = Some(signal);
                        }
                        _ => {}
                    }
                    let _ = conn.send_message(&reply, gio::DBusSendMessageFlags::NONE);
                    if let Some(signal) = response {
                        let _ = conn.send_message(&signal, gio::DBusSendMessageFlags::NONE);
                    }
                    None
                });
                // accepted: the server's side of it lives as long as the test
                std::mem::forget(conn.clone());
                true
            });
            server.start();
            ready.send(()).unwrap();
            glib::MainLoop::new(Some(&ctx), false).run();
        })
        .unwrap();
    });
    wait.recv().unwrap();
    address
}

/// The screenshot the portal just made is deleted, once read, and when
/// Ctrl-C stops the reader; a portal answer of 2 is silent but for a note.
#[test]
fn the_screenshot_the_portal_made_is_deleted_even_on_ctrl_c() {
    // read, copied, deleted
    let t = T::new("portal");
    let shot = t.p("Screenshot.png");
    let bus = portal_bus(&t.dir, 0, &shot);
    t.ocr("from the portal");
    let mut c = t.cmd(&["text"]);
    c.env_remove("PULSAR_SCREEN_IMAGE").env("DBUS_SESSION_BUS_ADDRESS", &bus);
    let r = t.go(c);
    assert_eq!(r.status, 0, "{}", r.stderr);
    assert_eq!(t.clip().as_deref(), Some("from the portal"));
    assert!(!shot.exists(), "the screenshot was left behind");

    // Ctrl-C while it is read: deleted all the same
    let t = T::new("portal-ctrlc");
    let shot = t.p("Screenshot.png");
    let bus = portal_bus(&t.dir, 0, &shot);
    std::os::unix::fs::symlink(which("sleep"), t.p("tools/sleep")).unwrap();
    write_exe(&t.p("stub/tesseract"), SLOW_READER);
    let mut c = t.cmd(&["text"]);
    c.env_remove("PULSAR_SCREEN_IMAGE").env("DBUS_SESSION_BUS_ADDRESS", &bus);
    let (out, _, reader) = interrupt_while_reading(&t, c);
    assert_eq!(out.status.code(), Some(130), "{:?}", out.status);
    assert!(!alive(reader), "the reader was left running");
    assert!(!shot.exists(), "the screenshot was left behind");
    assert_eq!(t.log(), "");

    // 2: closed, or failed. A note on stderr, nothing said or copied
    let t = T::new("portal-2");
    let shot = t.p("Screenshot.png");
    let bus = portal_bus(&t.dir, 2, &shot);
    t.ocr("text");
    let mut c = t.cmd(&["text"]);
    c.env_remove("PULSAR_SCREEN_IMAGE").env("DBUS_SESSION_BUS_ADDRESS", &bus);
    let r = t.go(c);
    assert_eq!(r.status, 0);
    assert_eq!(r.stderr, "pulsar-screen: the portal answered 2 (closed, or failed)\n");
    assert_eq!(t.log(), "");
    assert!(t.clip().is_none());
}
