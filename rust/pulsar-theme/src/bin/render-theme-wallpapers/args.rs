//! The command line as the script's argparse read it: --only (repeatable),
//! --width and --height (int() of the value), --preview, --sheet,
//! --sheet-only, --uniforms FILE and -h; a long option by any prefix that
//! is not ambiguous, `--opt=value`, a value never taken from something that
//! looks like an option (a negative number is a value), the last of a
//! repeated option winning, and every error worded as argparse words it
//! (the usage, then "<prog>: error: ...", on stderr, status 2). The help
//! and usage are argparse's own for an 80-column stream, under the
//! program's name, render-theme-wallpapers.

use pulsar_theme::exc;
use pulsar_theme::pystr::PyStr;
use pulsar_theme::{sys, text, unicode};

pub const USAGE: &str = "usage: render-theme-wallpapers [-h] [--only ONLY] [--width WIDTH]
                               [--height HEIGHT] [--preview] [--sheet]
                               [--sheet-only] [--uniforms FILE]
";

pub const HELP: &str = "
options:
  -h, --help       show this help message and exit
  --only ONLY
  --width WIDTH
  --height HEIGHT
  --preview        640x400 into .preview/themes/, for tuning
  --sheet          also write .preview/theme-wallpapers.png
  --sheet-only
  --uniforms FILE  write every theme's render uniforms as JSON (no GL needed)
                   and exit
";

#[derive(Debug, PartialEq)]
pub struct Args {
    pub only: Vec<String>,
    pub width: i64,
    pub height: i64,
    pub preview: bool,
    pub sheet: bool,
    pub sheet_only: bool,
    pub uniforms: Option<String>,
}

/// The parser's options, in the order argparse lists them
const OPTIONS: [&str; 9] = ["-h", "--help", "--only", "--width", "--height", "--preview", "--sheet", "--sheet-only", "--uniforms"];

/// What an option string stands for: its dest, and whether it takes a value
fn action(o: &str) -> (&'static str, bool) {
    match o {
        "-h" | "--help" => ("help", false),
        "--only" => ("only", true),
        "--width" => ("width", true),
        "--height" => ("height", true),
        "--preview" => ("preview", false),
        "--sheet" => ("sheet", false),
        "--sheet-only" => ("sheet_only", false),
        "--uniforms" => ("uniforms", true),
        _ => unreachable!("{o} is an option"),
    }
}

/// argparse's name for an action in a message
fn display(dest: &str) -> &'static str {
    match dest {
        "help" => "-h/--help",
        "only" => "--only",
        "width" => "--width",
        "height" => "--height",
        "preview" => "--preview",
        "sheet" => "--sheet",
        "sheet_only" => "--sheet-only",
        _ => "--uniforms",
    }
}

/// parser.error(msg): the usage and the message on stderr, status 2
fn error(msg: &str) -> ! {
    let _ = sys::flush_out();
    eprint!("{USAGE}render-theme-wallpapers: error: {msg}\n");
    exc::exit_code(2)
}

/// int(s), as Python reads a str: whitespace around it, a sign, digits of
/// any script, single underscores between them
pub fn py_int(s: &str) -> Option<i64> {
    let t = text::py_strip(s);
    let (neg, body) = match t.chars().next() {
        Some('-') => (true, &t[1..]),
        Some('+') => (false, &t[1..]),
        _ => (false, t),
    };
    let mut n: i64 = 0;
    let mut digits = 0;
    let mut last_us = true;
    for c in body.chars() {
        if c == '_' {
            if last_us {
                return None;
            }
            last_us = true;
            continue;
        }
        let d = unicode::decimal(c as u32)? as i64;
        n = n.saturating_mul(10).saturating_add(d);
        digits += 1;
        last_us = false;
    }
    if digits == 0 || last_us {
        return None;
    }
    Some(if neg { -n } else { n })
}

/// argparse's _negative_number_matcher: '^-\d+$|^-\d*\.\d+$'
fn negative_number(s: &str) -> bool {
    let Some(b) = s.strip_prefix('-') else { return false };
    let digits = |x: &str| !x.is_empty() && x.chars().all(|c| unicode::decimal(c as u32).is_some());
    if digits(b) {
        return true;
    }
    match b.split_once('.') {
        Some((i, f)) => (i.is_empty() || digits(i)) && digits(f) && !f.contains('.'),
        None => false,
    }
}

enum Opt {
    /// an option of ours, maybe with its value after "="
    Ours(&'static str, Option<String>, bool),
    /// looks like an option, is not one of ours
    Unknown,
    /// a positional
    Positional,
}

/// _parse_optional
fn classify(arg: &str) -> Opt {
    if !arg.starts_with('-') {
        return Opt::Positional;
    }
    if let Some(o) = OPTIONS.iter().find(|o| **o == arg) {
        return Opt::Ours(o, None, false);
    }
    if arg.chars().count() == 1 {
        return Opt::Positional;
    }
    if let Some((o, v)) = arg.split_once('=') {
        if let Some(o) = OPTIONS.iter().find(|x| **x == o) {
            return Opt::Ours(o, Some(v.to_string()), true);
        }
    }
    // abbreviations: every option a long prefix starts, or -h with its rest attached
    let mut matches: Vec<(&'static str, Option<String>, bool)> = Vec::new();
    if arg.starts_with("--") {
        let (prefix, value) = match arg.split_once('=') {
            Some((p, v)) => (p, Some(v.to_string())),
            None => (arg, None),
        };
        let sep = value.is_some();
        for o in OPTIONS {
            if o.starts_with(prefix) {
                matches.push((o, value.clone(), sep));
            }
        }
    } else {
        let short: String = arg.chars().take(2).collect();
        let rest: String = arg.chars().skip(2).collect();
        for o in OPTIONS {
            if o == short {
                matches.push((o, Some(rest.clone()), false));
            } else if o.starts_with(arg) {
                matches.push((o, None, false));
            }
        }
    }
    if matches.len() > 1 {
        let names: Vec<&str> = matches.iter().map(|m| m.0).collect();
        error(&format!("ambiguous option: {} could match {}", arg, names.join(", ")));
    }
    if let Some((o, v, sep)) = matches.pop() {
        return Opt::Ours(o, v, sep);
    }
    if negative_number(arg) {
        return Opt::Positional;
    }
    if arg.contains(' ') {
        return Opt::Positional;
    }
    Opt::Unknown
}

fn int_value(dest: &str, v: &str) -> i64 {
    py_int(v).unwrap_or_else(|| error(&format!("argument {}: invalid int value: {}", display(dest), PyStr::from(v).repr())))
}

pub fn parse(argv: &[PyStr]) -> Args {
    let argv: Vec<String> = argv.iter().map(|a| a.lossy()).collect();
    // argparse reads every argument's kind first (an ambiguous prefix fails
    // here, before anything runs): an option, or a value; after "--" every
    // argument is a value
    let mut kinds: Vec<Opt> = Vec::new();
    let mut dashes = argv.len();
    for (n, arg) in argv.iter().enumerate() {
        if arg == "--" {
            dashes = n;
            break;
        }
        kinds.push(classify(arg));
    }
    let is_value = |n: usize| n < dashes && matches!(kinds[n], Opt::Positional);
    let mut a = Args { only: Vec::new(), width: 2560, height: 1600, preview: false, sheet: false, sheet_only: false, uniforms: None };
    let mut extras: Vec<String> = Vec::new();
    let mut i = 0;
    while i < dashes {
        let n = i;
        i += 1;
        let (o, explicit, sep) = match &kinds[n] {
            Opt::Positional | Opt::Unknown => {
                extras.push(argv[n].clone());
                continue;
            }
            Opt::Ours(o, v, sep) => (*o, v.clone(), *sep),
        };
        let (dest, takes) = action(o);
        let value = match (takes, explicit) {
            // --opt=value, even an empty one
            (true, Some(v)) => v,
            (true, None) if is_value(i) => {
                i += 1;
                argv[n + 1].clone()
            }
            (true, None) => error(&format!("argument {}: expected one argument", display(dest))),
            (false, None) => String::new(),
            // -h with more after it: flags run together; -h runs first and exits
            (false, Some(v)) if !o.starts_with("--") && !v.is_empty() && !sep && !v.starts_with('-') => String::new(),
            (false, Some(v)) => {
                error(&format!("argument {}: ignored explicit argument {}", display(dest), PyStr::from(v.as_str()).repr()))
            }
        };
        match dest {
            "help" => {
                sys::print(&format!("{USAGE}{}", HELP.trim_end_matches('\n')));
                exc::exit_code(0);
            }
            "only" => a.only.push(value),
            "width" => a.width = int_value(dest, &value),
            "height" => a.height = int_value(dest, &value),
            "preview" => a.preview = true,
            "sheet" => a.sheet = true,
            "sheet_only" => a.sheet_only = true,
            _ => a.uniforms = Some(value),
        }
    }
    // this parser has no positionals: "--" and what follows are left over too
    extras.extend(argv[dashes..].iter().cloned());
    if !extras.is_empty() {
        error(&format!("unrecognized arguments: {}", extras.join(" ")));
    }
    a
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ints_read_as_python_reads_them() {
        assert_eq!(py_int(" 7 "), Some(7));
        assert_eq!(py_int("1_000"), Some(1000));
        assert_eq!(py_int("+3"), Some(3));
        assert_eq!(py_int("-5"), Some(-5));
        assert_eq!(py_int("\u{663}"), Some(3));
        assert_eq!(py_int("1__0"), None);
        assert_eq!(py_int("_1"), None);
        assert_eq!(py_int("1_"), None);
        assert_eq!(py_int("0x10"), None);
        assert_eq!(py_int(""), None);
        assert_eq!(py_int("-"), None);
    }

    /// argparse's namespace for each command line (Python 3.15's, recorded)
    #[test]
    fn command_lines_parse_as_argparse_parsed_them() {
        let d = || Args { only: vec![], width: 2560, height: 1600, preview: false, sheet: false, sheet_only: false, uniforms: None };
        let only = |l: &[&str]| Args { only: l.iter().map(|s| s.to_string()).collect(), ..d() };
        let width = |w| Args { width: w, ..d() };
        let cases: Vec<(&[&str], Args)> = vec![
            (&[], d()),
            (&["--width=12"], width(12)),
            (&["--wid", "5"], width(5)),
            (&["--sheet"], Args { sheet: true, ..d() }),
            (&["--sheet-o"], Args { sheet_only: true, ..d() }),
            (&["--only", "a", "--only", "b"], only(&["a", "b"])),
            (&["--uniforms", "f"], Args { uniforms: Some("f".into()), ..d() }),
            (&["--width", " 7 "], width(7)),
            (&["--width", "1_000"], width(1000)),
            (&["--width", "-5"], width(-5)),
            (&["--width", "5", "--width", "6"], width(6)),
            (&["--uni=f"], Args { uniforms: Some("f".into()), ..d() }),
            (&["--only=a"], only(&["a"])),
            (&["--preview", "--sheet-only", "--width", "+3"], Args { preview: true, sheet_only: true, width: 3, ..d() }),
            (&["--width", "\u{663}"], width(3)),
            (&["--only", "-5"], only(&["-5"])),
            (&["--only="], only(&[""])),
            (&["--preview", "--preview"], Args { preview: true, ..d() }),
            (&["--height", "9"], Args { height: 9, ..d() }),
        ];
        for (argv, want) in cases {
            let argv: Vec<PyStr> = argv.iter().map(|s| PyStr::from(*s)).collect();
            assert_eq!(parse(&argv), want, "{argv:?}");
        }
    }

    #[test]
    fn negative_numbers_are_values() {
        assert!(negative_number("-5"));
        assert!(negative_number("-.5"));
        assert!(negative_number("-1.5"));
        assert!(!negative_number("-x"));
        assert!(!negative_number("-"));
        assert!(!negative_number("-1."));
    }
}
