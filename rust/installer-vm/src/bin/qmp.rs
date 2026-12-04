//! qmp: drive a VM through its QMP socket: screenshots and keyboard.
//!
//!     qmp SOCKET shot OUT.png        a screendump (PNG)
//!     qmp SOCKET keys KEY...         qemu key names, e.g. meta_l ctrl-alt-t ret
//!     qmp SOCKET type TEXT           types TEXT (US layout), no Enter
//!     qmp SOCKET wait-shot OUT.png SECONDS
//!                                    a screendump every SECONDS into OUT-<n>.png
//!                                    until killed (for a timelapse)
//!
//! (Port of tests/installer-vm/qmp.py; the same QMP commands, written as
//! Python's json.dumps wrote them, and the same messages.)
use serde_json::Value;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::process::exit;
use std::time::Duration;

// the original's docstring, as Python 3.13 prints it (indent stripped), with
// the program's new name
const USAGE: &str = "Drive a VM through its QMP socket: screenshots and keyboard.

qmp SOCKET shot OUT.png           a screendump (PNG)
qmp SOCKET keys KEY...            qemu key names, e.g. meta_l ctrl-alt-t ret
qmp SOCKET type TEXT              types TEXT (US layout), no Enter
qmp SOCKET wait-shot OUT.png SECONDS
                                  a screendump every SECONDS into OUT-<n>.png
                                  until killed (for a timelapse)
";

/// The characters typed with shift held, by the key under them.
fn shifted(ch: char) -> Option<&'static str> {
    Some(match ch {
        '~' => "grave_accent",
        '!' => "1",
        '@' => "2",
        '#' => "3",
        '$' => "4",
        '%' => "5",
        '^' => "6",
        '&' => "7",
        '*' => "8",
        '(' => "9",
        ')' => "0",
        '_' => "minus",
        '+' => "equal",
        '{' => "bracket_left",
        '}' => "bracket_right",
        '|' => "backslash",
        ':' => "semicolon",
        '"' => "apostrophe",
        '<' => "comma",
        '>' => "dot",
        '?' => "slash",
        _ => return None,
    })
}

/// The rest of the punctuation, as itself.
fn plain(ch: char) -> Option<&'static str> {
    Some(match ch {
        ' ' => "spc",
        '-' => "minus",
        '=' => "equal",
        '[' => "bracket_left",
        ']' => "bracket_right",
        '\\' => "backslash",
        ';' => "semicolon",
        '\'' => "apostrophe",
        ',' => "comma",
        '.' => "dot",
        '/' => "slash",
        '`' => "grave_accent",
        '\n' => "ret",
        _ => return None,
    })
}

/// A string as Python's json.dumps writes it (ensure_ascii).
fn json_str(s: &str) -> String {
    let mut o = String::from("\"");
    for ch in s.chars() {
        match ch {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            '\u{8}' => o.push_str("\\b"),
            '\u{c}' => o.push_str("\\f"),
            c if (c as u32) < 0x20 || (c as u32) > 0x7e => {
                let mut units = [0u16; 2];
                for u in c.encode_utf16(&mut units) {
                    o.push_str(&format!("\\u{:04x}", u));
                }
            }
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// A value as Python's repr shows it (the error in a failed command's
/// message: a dict of strings, as QEMU sends it).
fn py_repr(v: &Value) -> String {
    match v {
        Value::Null => "None".into(),
        Value::Bool(b) => if *b { "True" } else { "False" }.into(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => {
            let q = if s.contains('\'') && !s.contains('"') { '"' } else { '\'' };
            let mut o = String::from(q);
            for c in s.chars() {
                match c {
                    '\\' => o.push_str("\\\\"),
                    '\n' => o.push_str("\\n"),
                    '\r' => o.push_str("\\r"),
                    '\t' => o.push_str("\\t"),
                    c if c == q => {
                        o.push('\\');
                        o.push(c)
                    }
                    c => o.push(c),
                }
            }
            o.push(q);
            o
        }
        Value::Array(a) => format!("[{}]", a.iter().map(py_repr).collect::<Vec<_>>().join(", ")),
        Value::Object(m) => format!(
            "{{{}}}",
            m.iter().map(|(k, v)| format!("{}: {}", py_repr(&Value::String(k.clone())), py_repr(v))).collect::<Vec<_>>().join(", ")
        ),
    }
}

fn die(msg: &str) -> ! {
    eprintln!("{msg}");
    exit(1);
}

struct Qmp {
    w: UnixStream,
    r: BufReader<UnixStream>,
}

impl Qmp {
    fn new(path: &str) -> Qmp {
        let s = UnixStream::connect(path).unwrap_or_else(|e| die(&format!("qmp: {path}: {e}")));
        let r = BufReader::new(s.try_clone().unwrap_or_else(|e| die(&format!("qmp: {e}"))));
        let mut q = Qmp { w: s, r };
        q.read_json(); // greeting
        q.cmd("qmp_capabilities", &[]);
        q
    }

    fn read_json(&mut self) -> Value {
        let mut line = String::new();
        match self.r.read_line(&mut line) {
            Ok(0) => die("qmp: the monitor closed the connection"),
            Ok(_) => serde_json::from_str(&line).unwrap_or_else(|e| die(&format!("qmp: {e}"))),
            Err(e) => die(&format!("qmp: {e}")),
        }
    }

    /// One command, its arguments all strings; the events QEMU sends in
    /// between are passed over. An error ends the program with it.
    fn cmd(&mut self, name: &str, args: &[(&str, &str)]) -> Value {
        let args = args.iter().map(|(k, v)| format!("{}: {}", json_str(k), json_str(v))).collect::<Vec<_>>().join(", ");
        let line = format!("{{\"execute\": {}, \"arguments\": {{{}}}}}\n", json_str(name), args);
        if let Err(e) = self.w.write_all(line.as_bytes()).and_then(|_| self.w.flush()) {
            die(&format!("qmp: {e}"));
        }
        loop {
            let r = self.read_json();
            if let Some(err) = r.get("error") {
                die(&format!("QMP {name}: {}", py_repr(err)));
            }
            if let Some(ret) = r.get("return") {
                return ret.clone();
            }
        }
    }

    fn hmp(&mut self, line: &str) -> Value {
        self.cmd("human-monitor-command", &[("command-line", line)])
    }

    fn key(&mut self, k: &str) {
        self.hmp(&format!("sendkey {k}"));
        std::thread::sleep(Duration::from_millis(40));
    }

    fn type_text(&mut self, text: &str) {
        for ch in text.chars() {
            if ch.is_alphabetic() {
                if ch.is_uppercase() {
                    self.key(&format!("shift-{}", ch.to_lowercase()));
                } else {
                    self.key(&ch.to_string());
                }
            } else if ch.is_ascii_digit() {
                self.key(&ch.to_string());
            } else if let Some(k) = plain(ch) {
                self.key(k);
            } else if let Some(k) = shifted(ch) {
                self.key(&format!("shift-{k}"));
            } else {
                die(&format!("cannot type {}", py_repr(&Value::String(ch.to_string()))));
            }
        }
    }
}

fn main() {
    let argv: Vec<String> = std::env::args().collect();
    if argv.len() < 3 {
        die(USAGE);
    }
    let mut q = Qmp::new(&argv[1]);
    let arg = |i: usize| argv.get(i).cloned().unwrap_or_else(|| die(USAGE));
    match argv[2].as_str() {
        "shot" => {
            q.cmd("screendump", &[("filename", &arg(3)), ("format", "png")]);
        }
        "keys" => {
            for k in &argv[3..] {
                q.key(k);
            }
        }
        "type" => q.type_text(&argv[3..].join(" ")),
        "wait-shot" => {
            let out = arg(3);
            let base = out.strip_suffix(".png").unwrap_or(&out).to_string();
            let every: f64 = arg(4).trim().parse().unwrap_or_else(|_| die(USAGE));
            let mut n = 0u64;
            loop {
                q.cmd("screendump", &[("filename", &format!("{base}-{n:05}.png")), ("format", "png")]);
                n += 1;
                std::thread::sleep(Duration::from_secs_f64(every.max(0.0)));
            }
        }
        _ => die(USAGE),
    }
}
