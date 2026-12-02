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
//! was asked for is the text, not a file in Pictures.
//!
//! PULSAR_SCREEN_IMAGE=<png> reads that file instead of asking the portal
//! (the tests, and trying it without a desktop).
//!
//! Where the original died with a traceback (wl-copy missing or failing, a
//! QR link urlparse refuses, a portal path with a NUL in it), this prints
//! the traceback's last line and exits 1 as it did. Ctrl-C once the picture
//! is there (while a reader, wl-copy or notify-send runs) is the original's
//! KeyboardInterrupt: the command it waits for gets 0.25 s, then SIGKILL; a
//! screenshot the portal just made is deleted, as the original's finally
//! clause did; "KeyboardInterrupt" on stderr, and SIGINT ends it. Before
//! that (while the portal's screenshot UI is up) Ctrl-C ends it at once,
//! without the KeyboardInterrupt line. A print that can't be written ends
//! it with 120, as Python's flush at exit did (src/out.rs).
//!
//! Python 3.7+ started in the C locale sets LC_CTYPE=C.UTF-8 for itself and
//! for every command it runs (PEP 538): so does this (coerce_c_locale).
//! (Port of scripts/pulsar-screen; same arguments, commands, notifications
//! and exit codes.)

pub mod out;
pub mod portal;
pub mod pystr;
pub mod run;
pub mod unicode;
pub mod url;
pub mod xml;

use portal::Uri;
use run::Raised;
use std::ffi::{CStr, OsStr, OsString};
use std::io::Write;
use std::os::unix::ffi::OsStrExt;

pub const USAGE: &str = "usage: pulsar screen text | qr   (pick an area; its text or QR code goes on the clipboard)";
const PREVIEW: usize = 120;

/// The screenshot's path from the portal's answer, None when there is
/// nothing to read and nothing to say. 0 taken, 1 cancelled, 2 failed; but
/// GNOME's portal answers 2 when the person closes the screenshot UI
/// ("InteractiveScreenshot didn't return a file" in the journal), so 2 is a
/// cancel too: "can't take a screenshot" to someone who just pressed Esc is
/// wrong. A real failure leaves the portal's own line in the journal, and
/// this one beside it (written to `err`; when that fails, Err is the
/// OSError's text, as print() raised it). Err is the error's text.
pub fn portal_result(code: u32, uri: Option<&str>, err: &mut dyn Write) -> Result<Option<String>, String> {
    let uri = match uri {
        Some(s) => Uri::Str(s.to_string()),
        None => Uri::None,
    };
    portal_answer(code, &uri, err)
}

fn portal_answer(code: u32, uri: &Uri, err: &mut dyn Write) -> Result<Option<String>, String> {
    if code == 1 || code == 2 {
        if code == 2 {
            writeln!(err, "pulsar-screen: the portal answered 2 (closed, or failed)")
                .and_then(|()| err.flush())
                .map_err(|e| e.raw_os_error().map_or_else(|| e.to_string(), run::errno_text))?;
        }
        return Ok(None);
    }
    let truthy = match uri {
        Uri::None => false,
        Uri::Str(s) => !s.is_empty(),
        Uri::Scalar { truthy, .. } | Uri::Other { truthy } => *truthy,
    };
    if code != 0 || !truthy {
        return Err("the screenshot portal did not return a picture".into());
    }
    match uri {
        Uri::Str(s) => Ok(Some(url::unquote(&url::urlparse(s)?.path))),
        other => Err(format!("'{}' object has no attribute 'decode'", other.type_name())),
    }
}

/// The text tesseract reads in the picture, lines kept, the blank ones at
/// either end dropped.
fn read_text(path: &OsStr) -> Result<String, String> {
    let r = run::capture(&[OsStr::new("tesseract"), path, OsStr::new("-"), OsStr::new("-l"), OsStr::new("eng")])
        .map_err(|e| e.text)?;
    let stdout = pystr::text(&r.stdout)?;
    let stderr = pystr::text(&r.stderr)?;
    if r.code != 0 {
        return Err(format!("tesseract failed: {}", pystr::head(pystr::strip(&stderr), 200)));
    }
    // tesseract ends paragraphs with blank lines and the page with a form
    // feed, which splitlines() treats as a line break
    let mut lines: Vec<&str> = pystr::splitlines(&stdout).into_iter().map(pystr::rstrip).collect();
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    let lead = lines.iter().take_while(|l| l.is_empty()).count();
    Ok(lines[lead..].join("\n"))
}

/// Every code in the picture, each as read. --xml, not --raw: --raw prints
/// the codes one after another, a line each, and a code can hold lines of
/// its own (a contact card), so its output can't be told apart into codes.
/// Two codes read as one, and the first one's "https:" sent both to
/// xdg-open as one link.
fn read_qr(path: &OsStr) -> Result<Vec<String>, String> {
    let r = run::capture(&[OsStr::new("zbarimg"), OsStr::new("--quiet"), OsStr::new("--xml"), path]).map_err(|e| e.text)?;
    let stdout = pystr::text(&r.stdout)?;
    let stderr = pystr::text(&r.stderr)?;
    // exit 4: no code found
    if r.code == 4 {
        return Ok(Vec::new());
    }
    if r.code != 0 {
        return Err(format!("zbarimg failed: {}", pystr::head(pystr::strip(&stderr), 200)));
    }
    let mut codes = Vec::new();
    for data in xml::zbar_data(&stdout)? {
        let mut text = data.text;
        if data.format.as_deref() == Some("base64") {
            // zbar's form for a code that is not text
            text = String::from_utf8_lossy(&pystr::b64decode(&text)?).into_owned();
        }
        if !text.is_empty() {
            codes.push(text);
        }
    }
    Ok(codes)
}

/// `code` when it is one plain http(s) link and nothing else, else None:
/// the only thing offered to open. Err is the ValueError urlparse raised.
pub fn safe_link(code: &str) -> Result<Option<&str>, String> {
    if code.chars().any(|c| unicode::is_space(c) || !unicode::is_printable(c)) {
        return Ok(None);
    }
    let u = url::urlparse(code)?;
    Ok(((u.scheme == "http" || u.scheme == "https") && !u.netloc.is_empty()).then_some(code))
}

fn copy(text: &str) -> Result<(), Raised> {
    // wl-copy stays behind to serve the clipboard, so it must not hold our pipes
    run::feed(&[OsStr::new("wl-copy")], text.as_bytes())
}

fn notify(title: &str, body: &str, url: Option<&str>) -> Result<(), Raised> {
    if run::which("notify-send").is_none() {
        let line = format!("{title}\n{body}");
        out::print(pystr::rstrip(&line));
        return Ok(());
    }
    // -- : text read off the screen can start with "-" (a list item)
    let mut argv: Vec<&OsStr> =
        ["notify-send", "--app-name=Pulsar", "--icon=edit-copy-symbolic", "--", title, body].into_iter().map(OsStr::new).collect();
    if let Some(url) = url {
        // waits for the click, which is all this process has left to do
        argv.insert(1, OsStr::new("--action=open=Open link"));
        let r = run::capture(&argv)?;
        let a = pystr::text(&r.stdout).map_err(|e| Raised::new("UnicodeDecodeError", e))?;
        pystr::text(&r.stderr).map_err(|e| Raised::new("UnicodeDecodeError", e))?;
        if pystr::strip(&a) == "open" {
            run::detach(&[OsStr::new("xdg-open"), OsStr::new(url)])?;
        }
        return Ok(());
    }
    run::call(&argv).map(drop)
}

fn preview(text: &str) -> String {
    let one = pystr::split(text).join(" ");
    if one.chars().count() <= PREVIEW {
        one
    } else {
        format!("{}…", pystr::head(&one, PREVIEW - 1))
    }
}

/// The reader `kind` needs, when it isn't here.
fn missing(kind: &str) -> Option<&'static str> {
    let tool = if kind == "text" { "tesseract" } else { "zbarimg" };
    run::which(tool).is_none().then_some(tool)
}

/// time.time(), as Python computes the float.
fn now() -> f64 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    unsafe { libc::clock_gettime(libc::CLOCK_REALTIME, &mut ts) };
    if ts.tv_nsec == 0 {
        ts.tv_sec as f64
    } else {
        (ts.tv_sec as i128 * 1_000_000_000 + ts.tv_nsec as i128) as f64 / 1e9
    }
}

/// os.stat(path).st_mtime, as Python computes the float.
fn mtime(path: &OsStr) -> std::io::Result<f64> {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::metadata(path)?;
    Ok(m.mtime() as f64 + m.mtime_nsec() as f64 * 1e-9)
}

enum Found {
    Text(String),
    Codes(Vec<String>),
}

/// PEP 538, as Python 3.15 does it at start: with LC_ALL unset or empty,
/// and LC_CTYPE's locale (by LC_CTYPE, then LANG) C, POSIX or one that
/// isn't there, LC_CTYPE=C.UTF-8 goes in the environment (the first of
/// C.UTF-8, C.utf8 and UTF-8 that setlocale takes and that has a codeset),
/// so every command run gets it. The locale is then put back to C: nothing
/// here reads it. (PYTHONCOERCECLOCALE, like the other PYTHON* variables,
/// no longer applies.) Called before any thread starts.
fn coerce_c_locale() {
    if std::env::var_os("LC_ALL").is_some_and(|v| !v.is_empty()) {
        return;
    }
    unsafe {
        let ctype = libc::setlocale(libc::LC_CTYPE, c"".as_ptr());
        if ctype.is_null() || CStr::from_ptr(ctype).to_bytes() == b"C" {
            for target in [c"C.UTF-8", c"C.utf8", c"UTF-8"] {
                if libc::setlocale(libc::LC_CTYPE, target.as_ptr()).is_null() {
                    continue;
                }
                let codeset = libc::nl_langinfo(libc::CODESET);
                if codeset.is_null() || *codeset == 0 {
                    continue;
                }
                std::env::set_var("LC_CTYPE", target.to_str().unwrap_or("C.UTF-8"));
                break;
            }
        }
        libc::setlocale(libc::LC_CTYPE, c"C".as_ptr());
    }
}

pub fn main() -> i32 {
    run::remember_signal_mask();
    coerce_c_locale();
    let code = match real_main() {
        Ok(code) => code,
        Err(e) if e.interrupt => run::die_of_interrupt(),
        Err(e) => {
            // where the original's traceback ended
            let _ = std::io::stdout().flush();
            let _ = out::eprint(&e.line);
            1
        }
    };
    // a Ctrl-C with no command to stop still ended it
    if run::interrupted() {
        run::die_of_interrupt();
    }
    out::finish(code)
}

fn real_main() -> Result<i32, Raised> {
    let argv: Vec<OsString> = std::env::args_os().collect();
    let kind = match argv.get(1).map(|a| a.as_bytes()) {
        Some(b"text") if argv.len() == 2 => "text",
        Some(b"qr") if argv.len() == 2 => "qr",
        _ => {
            // a print that fails raises; the traceback can't be written either
            let _ = out::eprint(USAGE);
            return Ok(2);
        }
    };
    if let Some(tool) = missing(kind) {
        notify("Can't read the screen", &format!("{tool} is not installed here."), None)?;
        return Ok(1);
    }
    let started = now();
    let mut path = std::env::var_os("PULSAR_SCREEN_IMAGE").unwrap_or_default();
    let mut ours = false;
    if path.is_empty() {
        let answer = portal::ask().and_then(|(code, uri)| portal_answer(code, &uri, &mut out::Stderr));
        match answer {
            // no portal, no session bus
            Err(e) => {
                notify("Can't take a screenshot", &format!("Nothing was copied.\n{e}"), None)?;
                return Ok(1);
            }
            Ok(None) => return Ok(0),
            Ok(Some(p)) => path = OsString::from(p),
        }
        if path.as_bytes().contains(&0) {
            return Err(Raised::new("ValueError", "stat: embedded null character in path".into()));
        }
        // ours if the portal just made it; never a file that was already there
        ours = mtime(&path).is_ok_and(|m| m >= started - 1.0);
    }
    // Ctrl-C from here on is KeyboardInterrupt
    run::catch_interrupt();
    let read = if kind == "text" { read_text(&path).map(Found::Text) } else { read_qr(&path).map(Found::Codes) };
    let unlink = || {
        if ours {
            let _ = std::fs::remove_file(&path);
        }
    };
    // KeyboardInterrupt: no except clause takes it; the finally clause
    // deletes the screenshot on its way out
    if run::interrupted() {
        unlink();
        return Err(Raised::interrupt());
    }
    let found = match read {
        Ok(f) => {
            unlink();
            f
        }
        Err(e) => {
            // the except clause notifies; the finally clause then deletes
            let said = notify("Can't read the screen", &format!("Nothing was copied.\n{e}"), None);
            unlink();
            said?;
            return Ok(1);
        }
    };
    let empty = match &found {
        Found::Text(t) => t.is_empty(),
        Found::Codes(c) => c.is_empty(),
    };
    if empty {
        let title = if kind == "text" { "No text found" } else { "No QR code found" };
        notify(title, "Nothing was copied. Pick an area with less around it, or zoom in first.", None)?;
        return Ok(0);
    }
    match found {
        Found::Text(text) => {
            copy(&text)?;
            let n = text.matches('\n').count() + 1;
            notify(&format!("Copied {n} line{} of text", if n != 1 { "s" } else { "" }), &preview(&text), None)?;
        }
        Found::Codes(codes) => {
            let text = codes.join("\n");
            copy(&text)?;
            // one code, one link: with several, which one to open is a guess
            let url = if codes.len() == 1 {
                safe_link(&codes[0]).map_err(|e| Raised::new("ValueError", e))?
            } else {
                None
            };
            let title = if codes.len() == 1 { "Copied the QR code".to_string() } else { format!("Copied {} QR codes", codes.len()) };
            notify(&title, &preview(&text), url)?;
        }
    }
    Ok(0)
}
