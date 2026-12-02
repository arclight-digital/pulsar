//! pulsar-login-css: the login screen in Pulsar's colors, from GNOME's own
//! login rules.
//!
//! GDM runs its own Shell with the stock stylesheet: no extensions, so the
//! theme engine never reaches it, and its ground is stock's grey (#222226).
//! This reads stock's dark sheet, keeps every rule that styles the login and
//! lock screens, and swaps only their colors -- stock's grey ramp, its white
//! text and its accent -- for the Pulsar theme's dark palette. Sizes, radii,
//! spacing and states stay GNOME's, and a new login rule in a new GNOME is
//! picked up by the next build without anyone naming it.
//!
//!   pulsar-login-css <stock-dark.css> <theme.toml>   CSS on stdout
//!
//! The build appends the output to both of stock's sheets inside
//! gnome-shell-theme.gresource (Containerfile), so the login screen is
//! Pulsar's whatever the scheme. The lock screen shares these rules: it is
//! Pulsar's too, as extensions do not run there either.
//!
//! The original was Python, and the text handling here follows Python's
//! rules where Rust's differ: the sheet is read as text (UTF-8, strict, with
//! \r\n and a lone \r read as \n), the theme as tomllib reads it (\r\n
//! as \n, in strings too), whitespace is what str.split() and strip() and
//! re's \s take (which includes U+001C to U+001F) and, around a number,
//! what int() takes (which doesn't), a word character for \b is a letter,
//! a number or _ (str.isalnum()), \d is any decimal digit and int() reads
//! it, and a number in rgba() is any size.
//! Every failure is one of the original's uncaught exceptions: nothing on
//! stdout, the traceback's last line on stderr (repr() escaping what
//! str.isprintable() refuses), status 1. Known differences: a TOML syntax
//! error is worded by the toml crate, not as tomllib words it, and TOML
//! nested more than 80 deep is refused here (load_toml). A stdout that
//! can't be written ends with Python's exit-time flush message and status
//! 120. (Port of scripts/pulsar-login-css; same output, byte for byte.)

use std::collections::HashMap;
use std::ffi::OsStr;
use std::io::Write;
use std::process::ExitCode;

use regex::{Captures, Regex};

mod printable;

/// The login and lock screens' own rules, kept as they are.
const KEEP: [&str; 3] = ["login-dialog", "unlock-dialog", "#lockDialogGroup"];
/// Widgets they share with the session (the user list's avatars and names,
/// the caps-lock warning): scoped under the login and lock screens' group,
/// so the session's own copies stay stock's, or the theme's.
const SCOPE: [&str; 4] = ["user-widget", "user-icon", "framed-user-icon", "caps-lock-warning"];

/// stock's dark ramp -> the theme's roles, in the original's order (the
/// order its lookups fail in)
const GREYS: [(&str, &str); 11] = [
    ("#222226", "background"),
    ("#2e2e33", "window"),
    ("#36363a", "background_raised"),
    ("#38383b", "background_raised"),
    ("#39393d", "background_raised"),
    ("#404045", "popover"),
    ("#4a4a50", "popover"),
    ("#fafafb", "foreground"),
    ("#ffffff", "foreground"),
    ("#dedee4", "foreground_dim"),
    ("#cd9309", "yellow"),
];

const HEADER: &str =
    "/* Pulsar: the login and lock screens in the brand's colors (scripts/pulsar-login-css, at build) */";

/// Python's whitespace (str.isspace(), re's \s), as a regex class.
const PY_SPACE: &str = r"[\t\n\x0B\x0C\r\x1C-\x1F \x{85}\x{A0}\x{1680}\x{2000}-\x{200A}\x{2028}\x{2029}\x{202F}\x{205F}\x{3000}]";

/// A run that stops as one of the original's uncaught exceptions did: the
/// traceback's last line.
struct Exception(String);

fn py_space(c: char) -> bool {
    matches!(c, '\t'..='\r' | '\x1c'..='\x1f' | ' ' | '\u{85}' | '\u{a0}' | '\u{1680}'
        | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}')
}

/// The whitespace int() takes off around a number: ASCII's " \t\n\v\f\r"
/// (not U+001C to U+001F, which str.isspace() counts) and every
/// non-ASCII space str.isspace() counts.
fn int_space(c: char) -> bool {
    matches!(c, '\t'..='\r' | ' ') || (!c.is_ascii() && py_space(c))
}

/// str.strip()
fn py_strip(s: &str) -> &str {
    s.trim_matches(py_space)
}

/// " ".join(s.split())
fn py_squash(s: &str) -> String {
    s.split(py_space).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
}

/// repr() of a str, as an exception message shows it: every character
/// str.isprintable() refuses escaped, as \xhh, \uhhhh or \Uhhhhhhhh.
fn py_repr(s: &str) -> String {
    let q = if s.contains('\'') && !s.contains('"') { '"' } else { '\'' };
    let mut out = String::from(q);
    for c in s.chars() {
        let n = c as u32;
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == q => {
                out.push('\\');
                out.push(c);
            }
            c if printable::is_printable(c) => out.push(c),
            _ if n <= 0xff => out.push_str(&format!("\\x{n:02x}")),
            _ if n <= 0xffff => out.push_str(&format!("\\u{n:04x}")),
            _ => out.push_str(&format!("\\U{n:08x}")),
        }
    }
    out.push(q);
    out
}

/// The Python exception an OSError of this errno is.
fn os_class(e: &std::io::Error) -> &'static str {
    match e.raw_os_error() {
        Some(2) => "FileNotFoundError",
        Some(1) | Some(13) => "PermissionError",
        Some(21) => "IsADirectoryError",
        Some(20) => "NotADirectoryError",
        Some(32) => "BrokenPipeError",
        Some(4) => "InterruptedError",
        _ => "OSError",
    }
}

/// strerror's text, without std's " (os error N)".
fn strerror(e: &std::io::Error) -> String {
    let s = e.to_string();
    match s.rfind(" (os error ") {
        Some(i) => s[..i].to_string(),
        None => s,
    }
}

/// open(path) failing, as Python words it.
fn os_error(e: &std::io::Error, path: &OsStr) -> Exception {
    match e.raw_os_error() {
        Some(n) => Exception(format!(
            "{}: [Errno {n}] {}: {}",
            os_class(e),
            strerror(e),
            py_repr(&path.to_string_lossy())
        )),
        None => Exception(format!("OSError: {e}")),
    }
}

/// bytes.decode() failing, as Python words it: the bytes of the invalid
/// sequence, one or a range.
fn decode(bytes: Vec<u8>) -> Result<String, Exception> {
    String::from_utf8(bytes).map_err(|e| {
        let u = e.utf8_error();
        let at = u.valid_up_to();
        let b = e.as_bytes()[at];
        let (n, why) = match u.error_len() {
            None => (e.as_bytes().len() - at, "unexpected end of data"),
            Some(n) if (0x80..0xc2).contains(&b) || b > 0xf4 => (n, "invalid start byte"),
            Some(n) => (n, "invalid continuation byte"),
        };
        let what = if n > 1 {
            format!("bytes in position {at}-{}", at + n - 1)
        } else {
            format!("byte 0x{b:02x} in position {at}")
        };
        Exception(format!("UnicodeDecodeError: 'utf-8' codec can't decode {what}: {why}"))
    })
}

/// open(path).read(): UTF-8 text with universal newlines.
fn read_text(path: &OsStr) -> Result<String, Exception> {
    let bytes = std::fs::read(path).map_err(|e| os_error(&e, path))?;
    Ok(decode(bytes)?.replace("\r\n", "\n").replace('\r', "\n"))
}

/// The Python type a TOML value loads as, for a TypeError's message.
fn py_type(v: &toml::Value) -> &'static str {
    match v {
        toml::Value::String(_) => "str",
        toml::Value::Integer(_) => "int",
        toml::Value::Float(_) => "float",
        toml::Value::Boolean(_) => "bool",
        toml::Value::Array(_) => "list",
        toml::Value::Table(_) => "dict",
        toml::Value::Datetime(d) => match (&d.date, &d.time) {
            (Some(_), Some(_)) => "datetime.datetime",
            (Some(_), None) => "datetime.date",
            _ => "datetime.time",
        },
    }
}

/// pal[key]
fn index<'a>(pal: &'a toml::Value, key: &str) -> Result<&'a toml::Value, Exception> {
    match pal {
        toml::Value::Table(t) => t.get(key).ok_or_else(|| Exception(format!("KeyError: {}", py_repr(key)))),
        toml::Value::String(_) => Err(Exception("TypeError: string indices must be integers, not 'str'".into())),
        toml::Value::Array(_) => Err(Exception("TypeError: list indices must be integers or slices, not str".into())),
        v => Err(Exception(format!("TypeError: '{}' object is not subscriptable", py_type(v)))),
    }
}

/// tomllib.TOMLDecodeError at byte `at` of `text`
fn toml_error(text: &str, at: usize, msg: &str) -> Exception {
    let before: String = text.char_indices().take_while(|(i, _)| *i < at).map(|(_, c)| c).collect();
    let line = before.matches('\n').count() + 1;
    let col = before.rsplit('\n').next().unwrap_or("").chars().count() + 1;
    Exception(format!("tomllib.TOMLDecodeError: {msg} (at line {line}, column {col})"))
}

/// The dates and times the crate takes and tomllib refuses: year 0, which
/// Python's datetime has not, and a leap second, which tomllib's pattern
/// leaves out. (The crate gives no place for either, so the message has
/// none.)
fn python_dates(v: &toml::Value) -> Result<(), Exception> {
    match v {
        toml::Value::Datetime(d) => {
            if d.date.is_some_and(|d| d.year == 0) {
                return Err(Exception("tomllib.TOMLDecodeError: Invalid date or datetime".into()));
            }
            if d.time.is_some_and(|t| t.second == Some(60)) {
                return Err(Exception(
                    "tomllib.TOMLDecodeError: Expected newline or end of document after a statement".into(),
                ));
            }
            Ok(())
        }
        toml::Value::Array(a) => a.iter().try_for_each(python_dates),
        toml::Value::Table(t) => t.values().try_for_each(python_dates),
        _ => Ok(()),
    }
}

/// tomllib.load(...). Where the toml crate reads differently: it skips a
/// leading BOM, which tomllib refuses as an invalid statement; it takes
/// year 0 and a leap second (python_dates); and it refuses an integer
/// beyond 64 bits and a float beyond f64's range, which Python holds (as
/// an int, and as inf). Such a number is read as 0 or 0.0 here: only its
/// type can show (in a TypeError), and that stays the same. And it
/// refuses anything nested more than 80 deep (arrays, inline tables, the
/// parts of a dotted key or a table header), which tomllib takes to about
/// 500 arrays, 324 inline tables and 399 key parts: a TOMLDecodeError
/// ("cannot recurse further" or "recursion limit") where the original
/// loads the theme. Lifting the crate's limit would trade it for a stack
/// overflow.
fn load_toml(text: &str) -> Result<toml::Table, Exception> {
    // tomllib.loads turns every \r\n into \n first, inside strings too, and
    // reads (and places its errors in) what that leaves
    let text = &text.replace("\r\n", "\n");
    if text.starts_with('\u{feff}') {
        return Err(toml_error(text, 0, "Invalid statement"));
    }
    // a well-formed TOML number: if the crate refuses one, it is its size
    let int = Regex::new(
        r"^(?:[+-]?(?:0|[1-9](?:_?[0-9])*)|0x[0-9A-Fa-f](?:_?[0-9A-Fa-f])*|0o[0-7](?:_?[0-7])*|0b[01](?:_?[01])*)$",
    )
    .expect("a fixed pattern");
    let float = Regex::new(
        r"^[+-]?(?:0|[1-9](?:_?[0-9])*)(?:\.[0-9](?:_?[0-9])*(?:[eE][+-]?[0-9](?:_?[0-9])*)?|[eE][+-]?[0-9](?:_?[0-9])*)$",
    )
    .expect("a fixed pattern");
    // the crate's words for a number too big for its types, and nothing
    // else (a duplicated key 1 is refused at the key, and stays refused)
    let size = Regex::new(
        r"^(?:u64 value was too large|integer number overflowed|floating-point number overflowed|invalid type: integer `[^`]*` as [iu]128, .*)$",
    )
    .expect("a fixed pattern");
    let mut text = text.to_string();
    loop {
        let e = match text.parse::<toml::Table>() {
            Ok(t) => return t.values().try_for_each(python_dates).map(|()| t),
            Err(e) => e,
        };
        let msg = e.message().lines().next().unwrap_or("").to_string();
        let literal = e.span().and_then(|s| Some((text.get(s.clone())?.to_string(), s)));
        match literal {
            Some((v, s)) if size.is_match(&msg) && v != "0" && int.is_match(&v) => text.replace_range(s, "0"),
            Some((v, s)) if size.is_match(&msg) && v != "0.0" && float.is_match(&v) => text.replace_range(s, "0.0"),
            _ => return Err(toml_error(&text, e.span().map_or(0, |s| s.start), &msg)),
        }
    }
}

/// What a decimal digit (Unicode Nd) stands for, as int() reads it. Every
/// script's digits are a run of ten from 0, and runs that touch start each
/// at a 0, so the distance from the start of the run, mod 10, is the value.
fn digit_value(c: char, nd: &Regex) -> u32 {
    if c.is_ascii_digit() {
        return c as u32 - '0' as u32;
    }
    let is_nd = |n: u32| char::from_u32(n).is_some_and(|c| nd.is_match(c.encode_utf8(&mut [0; 4])));
    let mut start = c as u32;
    while start > 0 && is_nd(start - 1) {
        start -= 1;
    }
    (c as u32 - start) % 10
}

/// int(s, 16) for one of rgb()'s two-character slices: int()'s whitespace
/// around (int_space), a sign, then digits. (An underscore or a 0x needs
/// more than two characters around it, so neither can be valid here.)
fn int16(s: &str, nd: &Regex) -> Option<i64> {
    let t = s.trim_matches(int_space);
    let (neg, digits) = match t.strip_prefix('-') {
        Some(r) => (true, r),
        None => (false, t.strip_prefix('+').unwrap_or(t)),
    };
    if digits.is_empty() {
        return None;
    }
    let mut n: i64 = 0;
    for c in digits.chars() {
        let d = match c.to_digit(16) {
            Some(d) if c.is_ascii() => d,
            _ if nd.is_match(c.encode_utf8(&mut [0; 4])) => digit_value(c, nd),
            _ => return None,
        };
        n = n * 16 + d as i64;
    }
    Some(if neg { -n } else { n })
}

/// rgb(h): the value's first three pairs of characters, after any leading
/// #s, each read as hex.
fn rgb(v: &toml::Value, nd: &Regex) -> Result<[i64; 3], Exception> {
    let h = match v {
        toml::Value::String(s) => s.trim_start_matches('#'),
        v => return Err(Exception(format!("AttributeError: '{}' object has no attribute 'lstrip'", py_type(v)))),
    };
    let chars: Vec<char> = h.chars().collect();
    let mut out = [0; 3];
    for (n, i) in [0usize, 2, 4].into_iter().enumerate() {
        let piece: String = chars.iter().skip(i).take(2).collect();
        out[n] = int16(&piece, nd)
            .ok_or_else(|| Exception(format!("ValueError: invalid literal for int() with base 16: {}", py_repr(&piece))))?;
    }
    Ok(out)
}

/// A number from the sheet's rgba(), as "%d" prints int() of it: ASCII,
/// no leading zeros, any size.
fn decimal(s: &str, nd: &Regex) -> String {
    let digits: String = s.chars().map(|c| char::from_digit(digit_value(c, nd), 10).unwrap()).collect();
    let t = digits.trim_start_matches('0');
    if t.is_empty() { "0".into() } else { t.into() }
}

struct Palette {
    /// stock's hex -> the theme's
    hexes: HashMap<String, String>,
    /// stock's rgb -> the theme's, as decimal text
    rgbs: HashMap<[String; 3], [i64; 3]>,
    /// pal["accent"], or the exception looking it up raises: the original
    /// reads it only when a value is recolored
    accent: Result<String, String>,
    /// pal["background"]
    background: String,
}

struct Patterns {
    comment: Regex,
    rule: Regex,
    rgba: Regex,
    comma: Regex,
    nd: Regex,
    word: Regex,
}

impl Patterns {
    fn new() -> Patterns {
        let re = |p: &str| Regex::new(p).expect("a fixed pattern");
        Patterns {
            comment: re(r"(?s)/\*.*?\*/"),
            rule: re(r"([^{}@;]+)\{([^{}]*)\}"),
            rgba: re(&format!(r"rgba\((\p{{Nd}}+,{s}*\p{{Nd}}+,{s}*\p{{Nd}}+),{s}*([\p{{Nd}}.]+)\)", s = PY_SPACE)),
            comma: re(&format!(r",{PY_SPACE}*")),
            nd: re(r"^\p{Nd}$"),
            // Python's \w: str.isalnum() or _
            word: re(r"^[\p{L}\p{N}_]$"),
        }
    }

    fn is_word(&self, c: char) -> bool {
        self.word.is_match(c.encode_utf8(&mut [0; 4]))
    }

    /// The length of the run of ASCII hex digits at the start of `s`, and
    /// whether a \b follows it (end, or a non-word character).
    fn hex_run(&self, s: &str) -> (usize, bool) {
        let n = s.bytes().take_while(u8::is_ascii_hexdigit).count();
        (n, s[n..].chars().next().map_or(true, |c| !self.is_word(c)))
    }

    /// re.search(r"#[0-9a-fA-F]{3,8}\b", s): after a #, a run of hex
    /// digits that's shorter can't end at a boundary (a hex digit follows),
    /// so only the whole run, of 3 to 8, can match.
    fn has_hex(&self, s: &str) -> bool {
        s.match_indices('#').any(|(i, _)| {
            let (n, b) = self.hex_run(&s[i + 1..]);
            (3..=8).contains(&n) && b
        })
    }

    /// re.sub(r"#[0-9a-fA-F]{6}\b", lambda m: hexes.get(m.group(0).lower(), m.group(0)), s)
    fn sub_hex(&self, s: &str, hexes: &HashMap<String, String>) -> String {
        let mut out = String::with_capacity(s.len());
        let mut rest = s;
        while let Some(i) = rest.find('#') {
            out.push_str(&rest[..i]);
            let (n, b) = self.hex_run(&rest[i + 1..]);
            if n == 6 && b {
                let m = &rest[i..i + 7];
                out.push_str(hexes.get(&m.to_ascii_lowercase()).map_or(m, String::as_str));
                rest = &rest[i + 7..];
            } else {
                out.push('#');
                rest = &rest[i + 1..];
            }
        }
        out.push_str(rest);
        out
    }

    fn recolor(&self, value: &str, pal: &Palette) -> Result<String, Exception> {
        let accent = pal.accent.as_ref().map_err(|e| Exception(e.clone()))?;
        let value = value.replace("-st-accent-color", accent);
        let value = self.sub_hex(&value, &pal.hexes);
        Ok(self
            .rgba
            .replace_all(&value, |m: &Captures| {
                let c: Vec<String> = self.comma.split(&m[1]).map(|x| decimal(x, &self.nd)).collect();
                let c = [c[0].clone(), c[1].clone(), c[2].clone()];
                let c = match pal.rgbs.get(&c) {
                    Some(t) => t.map(|x| x.to_string()),
                    None => c,
                };
                format!("rgba({}, {}, {}, {})", c[0], c[1], c[2], &m[2])
            })
            .into_owned())
    }
}

fn palette(table: &toml::Table, nd: &Regex) -> Result<Palette, Exception> {
    let pal = table.get("dark").ok_or_else(|| Exception("KeyError: 'dark'".into()))?;
    let mut hexes = HashMap::new();
    let mut values = Vec::new();
    for (k, role) in GREYS {
        let v = index(pal, role)?;
        values.push((k, v));
    }
    let mut rgbs = HashMap::new();
    for (k, v) in &values {
        let key = rgb(&toml::Value::String(k.to_string()), nd)?.map(|x| x.to_string());
        rgbs.insert(key, rgb(v, nd)?);
        if let toml::Value::String(s) = v {
            hexes.insert(k.to_string(), s.clone());
        }
    }
    let accent = match index(pal, "accent") {
        Ok(toml::Value::String(s)) => Ok(s.clone()),
        Ok(v) => Err(format!("TypeError: replace() argument 2 must be str, not {}", py_type(v))),
        Err(Exception(e)) => Err(e),
    };
    // rgb() took every one of them as a str, the ground among them
    let background = hexes.get("#222226").cloned().unwrap_or_default();
    Ok(Palette { hexes, rgbs, accent, background })
}

fn run() -> Result<String, Exception> {
    let args: Vec<_> = std::env::args_os().collect();
    let index_error = || Exception("IndexError: list index out of range".into());
    let stock = read_text(args.get(1).ok_or_else(index_error)?)?;
    let theme = args.get(2).ok_or_else(index_error)?;
    let theme = decode(std::fs::read(theme).map_err(|e| os_error(&e, theme))?)?;
    let p = Patterns::new();
    let pal = palette(&load_toml(&theme)?, &p.nd)?;

    let mut out = vec![HEADER.to_string()];
    let css = p.comment.replace_all(&stock, "");
    for m in p.rule.captures_iter(&css) {
        let sels: Vec<String> = m[1].split(',').map(py_squash).collect();
        let body = &m[2];
        let keep = |s: &str| KEEP.iter().any(|k| s.contains(k));
        let scope = |s: &str| SCOPE.iter().any(|k| s.contains(k));
        let mut picked: Vec<String> = sels.iter().filter(|s| keep(s)).cloned().collect();
        picked.extend(sels.iter().filter(|s| !keep(s) && scope(s)).map(|s| format!("#lockDialogGroup {s}")));
        if picked.is_empty() {
            continue;
        }
        let decls: Vec<&str> = body.split(';').filter(|d| d.contains(':')).map(py_strip).collect();
        let colored: Vec<(&str, &str)> = decls
            .iter()
            .map(|d| d.split_once(':').unwrap())
            .filter(|(_, v)| p.has_hex(v) || v.contains("-st-accent-color") || v.contains("rgba("))
            .collect();
        if colored.is_empty() {
            continue;
        }
        // filled with the accent itself (a default button), not a focus
        // fill that mixes a few percent of it into the button's own grey
        let on_accent = colored.iter().any(|(k, v)| {
            let v = py_strip(v);
            py_strip(k).starts_with("background")
                && ["-st-accent-color", "st-lighten(-st-accent-color", "st-darken(-st-accent-color"]
                    .iter()
                    .any(|a| v.starts_with(a))
        });
        let mut new = Vec::new();
        for (k, v) in colored {
            let (k, v) = (py_strip(k), py_strip(v));
            // text on an accent fill: the ground, as the theme's accent-fg is
            if on_accent && k == "color" {
                new.push(format!("{k}: {}", pal.background));
            } else {
                new.push(format!("{k}: {}", p.recolor(v, &pal)?));
            }
        }
        out.push(format!("{} {{\n  {}; }}", picked.join(",\n"), new.join(";\n  ")));
    }
    Ok(out.join("\n") + "\n")
}

fn main() -> ExitCode {
    match run() {
        Ok(text) => {
            let mut stdout = std::io::stdout().lock();
            match stdout.write_all(text.as_bytes()).and_then(|()| stdout.flush()) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    // print() buffers; Python's exit-time flush reports it
                    let errno = e.raw_os_error().map_or(String::new(), |n| format!("[Errno {n}] "));
                    eprintln!("Exception ignored while flushing sys.stdout:\n{}: {errno}{}", os_class(&e), strerror(&e));
                    ExitCode::from(120)
                }
            }
        }
        Err(Exception(msg)) => {
            eprintln!("{msg}");
            ExitCode::from(1)
        }
    }
}
