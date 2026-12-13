//! pulsar-screen -- copy the text, or the QR code, in a part of the screen.
//!
//! ```text
//! pulsar-screen text      pick an area; its text goes on the clipboard
//! pulsar-screen qr        pick an area; the QR code's contents do
//! ```
//!
//! Run by `pulsar screen`, the command menu and the Super+Print shortcut.
//! GNOME's own screenshot UI picks the area, asked for through the desktop
//! portal: on Wayland that is the one way a program may ask to see the
//! screen. tesseract reads the text (English: the image carries one language
//! pack), zbar reads the code, wl-copy puts it on the clipboard, and a
//! notification says what was copied. The screenshot itself is deleted: what
//! was asked for is the text, not a file in Pictures. Ctrl-C while the
//! picture is read stops the reader and deletes it too (status 130).
//!
//! PULSAR_SCREEN_IMAGE=<png> reads that file instead of asking the portal
//! (the tests, and trying it without a desktop).

pub mod portal;

use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};

pub const USAGE: &str = "usage: pulsar screen text | qr   (pick an area to copy its text or QR code to the clipboard)";
const PREVIEW: usize = 120;
const ZBAR_NS: &str = "http://zbar.sourceforge.net/2008/barcode";

/// The screenshot's path from the portal's answer, None when there is
/// nothing to read and nothing to say. 0 taken, 1 cancelled, 2 failed; but
/// GNOME's portal answers 2 when the person closes the screenshot UI
/// ("InteractiveScreenshot didn't return a file" in the journal), so 2 is a
/// cancel too: "can't take a screenshot" to someone who just pressed Esc is
/// wrong. A real failure leaves the portal's own line in the journal, and
/// this one beside it (written to `err`). Err is what to tell the person.
pub fn portal_result(code: u32, uri: Option<&str>, err: &mut dyn Write) -> Result<Option<PathBuf>, String> {
    if code == 1 || code == 2 {
        if code == 2 {
            let _ = writeln!(err, "pulsar-screen: the portal answered 2 (closed, or failed)");
        }
        return Ok(None);
    }
    let none = || "the screenshot portal did not return a picture".to_string();
    match uri {
        Some(u) if code == 0 && !u.is_empty() => Ok(Some(glib::filename_from_uri(u).map_err(|_| none())?.0)),
        _ => Err(none()),
    }
}

/// Whether Ctrl-C came
static INTERRUPTED: AtomicBool = AtomicBool::new(false);
/// The command being waited for, 0 for none: Ctrl-C stops it
static WAITING_FOR: AtomicI32 = AtomicI32::new(0);

/// From here on Ctrl-C stops the command being waited for and is seen by
/// interrupted() (signal-hook installs the handler); a SIGINT that was
/// ignored at the start stays ignored.
fn catch_interrupt() {
    // SAFETY: sigaction only reading the disposition. signal-hook has no
    // call that reads one, and it would catch a signal that was ignored.
    let ignored = unsafe {
        let mut old: libc::sigaction = std::mem::zeroed();
        libc::sigaction(libc::SIGINT, std::ptr::null(), &mut old) == 0 && old.sa_sigaction == libc::SIG_IGN
    };
    if ignored {
        return;
    }
    // The command is stopped from the handler itself, before the wait for
    // it can return, which a flag alone can't do.
    // SAFETY: the handler stores to an atomic, reads one and calls kill(2),
    // all of which a signal handler may do.
    let _ = unsafe {
        signal_hook::low_level::register(libc::SIGINT, || {
            INTERRUPTED.store(true, Ordering::SeqCst);
            let pid = WAITING_FOR.load(Ordering::SeqCst);
            if pid > 0 {
                libc::kill(pid, libc::SIGTERM);
            }
        })
    };
}

fn interrupted() -> bool {
    INTERRUPTED.load(Ordering::SeqCst)
}

fn command(argv: &[&OsStr]) -> Command {
    let mut c = Command::new(argv[0]);
    c.args(&argv[1..]);
    c
}

/// Wait for a started command, Ctrl-C stopping it
fn wait(child: Child) -> std::io::Result<std::process::Output> {
    WAITING_FOR.store(child.id() as i32, Ordering::SeqCst);
    if interrupted() {
        unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
    }
    let r = child.wait_with_output();
    WAITING_FOR.store(0, Ordering::SeqCst);
    r
}

/// A command's exit status, stdout and stderr as text
fn capture(argv: &[&OsStr]) -> Result<(ExitStatus, String, String), String> {
    let name = argv[0].to_string_lossy();
    let child = command(argv)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("{name} could not start: {e}"))?;
    let o = wait(child).map_err(|e| format!("{name}: {e}"))?;
    Ok((o.status, String::from_utf8_lossy(&o.stdout).into_owned(), String::from_utf8_lossy(&o.stderr).into_owned()))
}

/// What a failed reader said, shortened
fn said(stderr: &str) -> String {
    stderr.trim().chars().take(200).collect()
}

/// The text tesseract reads in the picture, lines kept, the blank ones at
/// either end dropped.
fn read_text(path: &OsStr) -> Result<String, String> {
    let (status, stdout, stderr) = capture(&[OsStr::new("tesseract"), path, OsStr::new("-"), OsStr::new("-l"), OsStr::new("eng")])?;
    if !status.success() {
        return Err(format!("tesseract failed: {}", said(&stderr)));
    }
    // tesseract ends paragraphs with blank lines and the page with a form feed
    let mut lines: Vec<&str> = stdout.split(['\n', '\x0c']).map(str::trim_end).collect();
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    let lead = lines.iter().take_while(|l| l.is_empty()).count();
    Ok(lines[lead..].join("\n"))
}

/// Every code in zbarimg's --xml output, each as read: the `data` elements
/// in zbar's namespace. One zbar gives as Base64 (a code that is not text)
/// is decoded.
pub fn zbar_codes(xml: &str) -> Result<Vec<String>, String> {
    let doc = roxmltree::Document::parse(xml).map_err(|e| format!("zbarimg's output is not XML: {e}"))?;
    let mut codes = Vec::new();
    for data in doc.descendants().filter(|n| n.has_tag_name((ZBAR_NS, "data"))) {
        let mut text = data.text().unwrap_or("").to_string();
        if data.attribute("format") == Some("base64") {
            text = String::from_utf8_lossy(&glib::base64_decode(&text)).into_owned();
        }
        if !text.is_empty() {
            codes.push(text);
        }
    }
    Ok(codes)
}

/// Every code in the picture. --xml, not --raw: --raw prints the codes one
/// after another, a line each, and a code can hold lines of its own (a
/// contact card), so its output can't be told apart into codes. Two codes
/// read as one, and the first one's "https:" sent both to xdg-open as one
/// link.
fn read_qr(path: &OsStr) -> Result<Vec<String>, String> {
    let (status, stdout, stderr) = capture(&[OsStr::new("zbarimg"), OsStr::new("--quiet"), OsStr::new("--xml"), path])?;
    // exit 4: no code found
    if status.code() == Some(4) {
        return Ok(Vec::new());
    }
    if !status.success() {
        return Err(format!("zbarimg failed: {}", said(&stderr)));
    }
    zbar_codes(&stdout)
}

/// `code` when it is one plain http(s) link and nothing else, else None:
/// the only thing offered to open. GLib reads the link (NON_DNS: the host
/// as written, not folded to ASCII); its host has to be there and ASCII, so no character a browser would fold into another
/// (a full-width slash) can change where the link goes.
pub fn safe_link(code: &str) -> Option<&str> {
    if code.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return None;
    }
    let u = glib::Uri::parse(code, glib::UriFlags::NON_DNS).ok()?;
    let host = u.host()?;
    let web = matches!(u.scheme().as_str(), "http" | "https");
    (web && !host.is_empty() && host.is_ascii()).then_some(code)
}

fn copy(text: &str) -> Result<(), String> {
    // wl-copy stays behind to serve the clipboard, so it must not hold our pipes
    let mut child = Command::new("wl-copy")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("wl-copy could not start: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(text.as_bytes());
    }
    let status = wait(child).map_err(|e| format!("wl-copy: {e}"))?.status;
    if status.success() {
        Ok(())
    } else {
        Err(format!("wl-copy failed ({status}). Nothing was copied."))
    }
}

fn notify(title: &str, body: &str, url: Option<&str>) -> Result<(), String> {
    if glib::find_program_in_path("notify-send").is_none() {
        println!("{}", format!("{title}\n{body}").trim_end());
        return Ok(());
    }
    // -- : text read off the screen can start with "-" (a list item)
    let mut argv: Vec<&OsStr> =
        ["notify-send", "--app-name=Pulsar", "--icon=edit-copy-symbolic", "--", title, body].into_iter().map(OsStr::new).collect();
    if url.is_some() {
        // waits for the click, which is all this process has left to do
        argv.insert(1, OsStr::new("--action=open=Open link"));
    }
    let (_, answer, _) = capture(&argv)?;
    if let Some(url) = url.filter(|_| answer.trim() == "open") {
        // a session of its own: it outlives this program
        let mut c = Command::new("xdg-open");
        c.arg(url).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        unsafe {
            c.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
        c.spawn().map_err(|e| format!("xdg-open could not start: {e}"))?;
    }
    Ok(())
}

fn preview(text: &str) -> String {
    let one = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() <= PREVIEW {
        one
    } else {
        format!("{}…", one.chars().take(PREVIEW - 1).collect::<String>())
    }
}

enum Found {
    Text(String),
    Codes(Vec<String>),
}

pub fn main() -> i32 {
    match run() {
        // a command Ctrl-C stopped is not a failure to report
        _ if interrupted() => 130,
        Ok(code) => code,
        Err(e) => {
            eprintln!("pulsar-screen: {e}");
            1
        }
    }
}

fn run() -> Result<i32, String> {
    let argv: Vec<OsString> = std::env::args_os().collect();
    let kind = match argv.get(1).and_then(|a| a.to_str()) {
        Some(k @ ("text" | "qr")) if argv.len() == 2 => k,
        _ => {
            eprintln!("{USAGE}");
            return Ok(2);
        }
    };
    let tool = if kind == "text" { "tesseract" } else { "zbarimg" };
    if glib::find_program_in_path(tool).is_none() {
        notify("Can't read the screen", &format!("{tool} is not installed here."), None)?;
        return Ok(1);
    }
    let started = std::time::SystemTime::now();
    let mut path = std::env::var_os("PULSAR_SCREEN_IMAGE").map(PathBuf::from).filter(|p| !p.as_os_str().is_empty());
    let mut ours = false;
    if path.is_none() {
        let answer = portal::ask().and_then(|(code, uri)| portal_result(code, uri.as_deref(), &mut std::io::stderr()));
        match answer {
            // no portal, no session bus
            Err(e) => {
                notify("Can't take a screenshot", &format!("Nothing was copied.\n{e}"), None)?;
                return Ok(1);
            }
            Ok(None) => return Ok(0),
            Ok(Some(p)) => {
                // ours if the portal just made it; never a file that was already there
                let made = std::fs::metadata(&p).and_then(|m| m.modified());
                ours = made.is_ok_and(|m| m + std::time::Duration::from_secs(1) >= started);
                path = Some(p);
            }
        }
    }
    let path: &Path = path.as_deref().unwrap_or(Path::new(""));
    catch_interrupt();
    let read = if kind == "text" { read_text(path.as_os_str()).map(Found::Text) } else { read_qr(path.as_os_str()).map(Found::Codes) };
    if ours {
        let _ = std::fs::remove_file(path);
    }
    if interrupted() {
        return Ok(0);
    }
    let found = match read {
        Ok(f) => f,
        Err(e) => {
            notify("Can't read the screen", &format!("Nothing was copied.\n{e}"), None)?;
            return Ok(1);
        }
    };
    let (text, title, url) = match &found {
        Found::Text(t) if t.is_empty() => (None, "No text found".to_string(), None),
        Found::Codes(c) if c.is_empty() => (None, "No QR code found".to_string(), None),
        Found::Text(t) => {
            let n = t.matches('\n').count() + 1;
            (Some(t.clone()), format!("Copied {n} line{} of text", if n != 1 { "s" } else { "" }), None)
        }
        // one code, one link: with several, which one to open is a guess
        Found::Codes(c) if c.len() == 1 => (Some(c[0].clone()), "Copied the QR code".to_string(), safe_link(&c[0])),
        Found::Codes(c) => (Some(c.join("\n")), format!("Copied {} QR codes", c.len()), None),
    };
    let Some(text) = text else {
        notify(&title, "Nothing was copied. Pick an area with less around it, or zoom in first.", None)?;
        return Ok(0);
    };
    copy(&text)?;
    notify(&title, &preview(&text), url)?;
    Ok(0)
}
