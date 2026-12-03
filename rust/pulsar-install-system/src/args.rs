//! The original's argparse parser, as Python 3.15's argparse parses and
//! words it: long options abbreviated to any unique prefix, `--opt=value`,
//! `--` before the disk, the disk anywhere among the options, the help
//! (`-h`/`--help`) and usage wrapped to the terminal's width (COLUMNS, else
//! stdout's terminal, else 80, less 2), and every error's text: required,
//! ambiguous, unrecognized, expected one argument, ignored explicit
//! argument, invalid choice (with difflib's "maybe you meant"), invalid int
//! value, and the mutually exclusive pair. Colors are not done: Python
//! 3.15 colors the usage and help only for a terminal (or FORCE_COLOR).

use crate::py::{self, repr};
use crate::Host;

/// What the parse gave: the namespace.
#[derive(Debug, Default, Clone)]
pub struct Args {
    pub mode: String,
    pub plan_only: bool,
    pub key_file: Option<String>,
    pub no_encrypt: bool,
    pub source_imgref: Option<String>,
    pub target_imgref: Option<String>,
    pub karg: Vec<String>,
    /// int() of it, in decimal digits
    pub expected_bytes: Option<String>,
    pub lang: Option<String>,
    pub keymap: Option<String>,
    pub xkb_layout: Option<String>,
    pub xkb_variant: String,
    pub expect_size: Option<String>,
    pub expect_serial: Option<String>,
    pub disk: String,
}

/// How the parse ended early: the help (stdout, status 0), or an error
/// (usage and message on stderr, status 2).
#[derive(Debug, PartialEq)]
pub enum Stop {
    Help,
    Error(String),
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Act {
    Help,
    Mode,
    PlanOnly,
    KeyFile,
    NoEncrypt,
    Source,
    Target,
    Karg,
    ExpectedBytes,
    Lang,
    Keymap,
    XkbLayout,
    XkbVariant,
    ExpectSize,
    ExpectSerial,
    Disk,
}

/// The option strings, in the order the parser has them.
const OPTIONS: [(&str, Act); 16] = [
    ("-h", Act::Help),
    ("--help", Act::Help),
    ("--mode", Act::Mode),
    ("--plan-only", Act::PlanOnly),
    ("--key-file", Act::KeyFile),
    ("--no-encrypt", Act::NoEncrypt),
    ("--source-imgref", Act::Source),
    ("--target-imgref", Act::Target),
    ("--karg", Act::Karg),
    ("--expected-bytes", Act::ExpectedBytes),
    ("--lang", Act::Lang),
    ("--keymap", Act::Keymap),
    ("--xkb-layout", Act::XkbLayout),
    ("--xkb-variant", Act::XkbVariant),
    ("--expect-size", Act::ExpectSize),
    ("--expect-serial", Act::ExpectSerial),
];

const CHOICES: [&str; 2] = ["erase", "alongside"];

impl Act {
    /// How an error names it.
    fn name(self) -> &'static str {
        match self {
            Act::Help => "-h/--help",
            Act::Disk => "disk",
            a => OPTIONS.iter().find(|(_, b)| *b == a).map_or("", |(s, _)| s),
        }
    }

    fn takes_value(self) -> bool {
        !matches!(self, Act::Help | Act::PlanOnly | Act::NoEncrypt)
    }

    /// (invocation, help) for the help's list
    fn help(self) -> (&'static str, Option<&'static str>) {
        match self {
            Act::Help => ("-h, --help", Some("show this help message and exit")),
            Act::Mode => ("--mode {erase,alongside}", None),
            Act::PlanOnly => ("--plan-only", Some("print the disk plan; write nothing")),
            Act::KeyFile => ("--key-file KEY_FILE", Some("encrypt the root with the passphrase in FILE")),
            Act::NoEncrypt => ("--no-encrypt", Some("a plain, unencrypted root")),
            Act::Source => ("--source-imgref SOURCE_IMGREF", None),
            Act::Target => ("--target-imgref TARGET_IMGREF", None),
            Act::Karg => ("--karg KARG", None),
            Act::ExpectedBytes => ("--expected-bytes EXPECTED_BYTES", Some("the payload's unpacked size, for progress")),
            Act::Lang => ("--lang LANG", Some("the installed system's LANG (default: the live system's)")),
            Act::Keymap => ("--keymap KEYMAP", Some("its console keymap (default: the live system's)")),
            Act::XkbLayout => ("--xkb-layout XKB_LAYOUT", Some("its desktop keyboard layout (GNOME's), e.g. de")),
            Act::XkbVariant => ("--xkb-variant XKB_VARIANT", Some("and variant, e.g. nodeadkeys")),
            Act::ExpectSize => ("--expect-size EXPECT_SIZE", Some("the chosen disk's size in bytes: refuse any other")),
            Act::ExpectSerial => (
                "--expect-serial EXPECT_SERIAL",
                Some("the chosen disk's serial number (may be empty): refuse any other"),
            ),
            Act::Disk => ("disk", None),
        }
    }
}

const ACTIONS: [Act; 16] = [
    Act::Help,
    Act::Mode,
    Act::PlanOnly,
    Act::KeyFile,
    Act::NoEncrypt,
    Act::Source,
    Act::Target,
    Act::Karg,
    Act::ExpectedBytes,
    Act::Lang,
    Act::Keymap,
    Act::XkbLayout,
    Act::XkbVariant,
    Act::ExpectSize,
    Act::ExpectSerial,
    Act::Disk,
];

/// One way _parse_optional read an argument: the action (None: an option
/// this parser lacks), the option string, and the value after `=` or a
/// single-dash option's letters.
type Tuple = (Option<Act>, String, Option<String>, Option<String>);

/// Python's negative-number test: `-\.?\d` at the start.
fn looks_negative(s: &str) -> bool {
    let mut c = s.chars();
    if c.next() != Some('-') {
        return false;
    }
    let mut n = c.next();
    if n == Some('.') {
        n = c.next();
    }
    n.is_some_and(|d| d.is_ascii_digit() || py::decimal(d).is_some())
}

fn exact(s: &str) -> Option<Act> {
    OPTIONS.iter().find(|(o, _)| *o == s).map(|(_, a)| *a)
}

/// _parse_optional: None for a positional.
fn parse_optional(arg: &str) -> Option<Vec<Tuple>> {
    if arg.is_empty() || !arg.starts_with('-') {
        return None;
    }
    if let Some(a) = exact(arg) {
        return Some(vec![(Some(a), arg.to_string(), None, None)]);
    }
    if arg.chars().count() == 1 {
        return None;
    }
    if let Some((opt, val)) = arg.split_once('=') {
        if let Some(a) = exact(opt) {
            return Some(vec![(Some(a), opt.to_string(), Some("=".into()), Some(val.to_string()))]);
        }
    }
    let tuples = option_tuples(arg);
    if !tuples.is_empty() {
        return Some(tuples);
    }
    if looks_negative(arg) {
        return None;
    }
    if arg.contains(' ') {
        return None;
    }
    Some(vec![(None, arg.to_string(), None, None)])
}

/// _get_option_tuples: the options a prefix could be.
fn option_tuples(arg: &str) -> Vec<Tuple> {
    let mut out = Vec::new();
    let (prefix, sep, explicit) = match arg.split_once('=') {
        Some((p, v)) => (p, Some("=".to_string()), Some(v.to_string())),
        None => (arg, None, None),
    };
    let second = arg.chars().nth(1);
    if second == Some('-') {
        for (o, a) in OPTIONS {
            if o.starts_with(prefix) {
                out.push((Some(a), o.to_string(), sep.clone(), explicit.clone()));
            }
        }
    } else {
        let short: String = arg.chars().take(2).collect();
        let short_explicit: String = arg.chars().skip(2).collect();
        for (o, a) in OPTIONS {
            if o == short {
                out.push((Some(a), o.to_string(), Some(String::new()), Some(short_explicit.clone())));
            } else if o.starts_with(prefix) {
                out.push((Some(a), o.to_string(), sep.clone(), explicit.clone()));
            }
        }
    }
    out
}

struct Parse {
    a: Args,
    seen: Vec<Act>,
    /// --key-file or --no-encrypt given
    exclusive: Option<Act>,
}

impl Parse {
    /// take_action: the value converted and checked, the pair checked,
    /// then stored. Err is the error's message; Help ends the parse.
    fn take(&mut self, act: Act, values: &[String]) -> Result<(), Stop> {
        self.seen.push(act);
        let err = |msg: String| Stop::Error(format!("argument {}: {msg}", act.name()));
        let value = values.first().cloned();
        let int = |v: &str| py::int(v).ok_or_else(|| err(format!("invalid int value: {}", repr(v))));
        let converted = match act {
            Act::ExpectedBytes | Act::ExpectSize => Some(int(value.as_deref().unwrap_or(""))?),
            _ => None,
        };
        if act == Act::Mode {
            let v = value.clone().unwrap_or_default();
            if !CHOICES.contains(&v.as_str()) {
                let choices = CHOICES.iter().map(|c| repr(c)).collect::<Vec<_>>().join(", ");
                return Err(err(match close_match(&v) {
                    Some(m) => format!("invalid choice: {}, maybe you meant {}? (choose from {choices})", repr(&v), repr(m)),
                    None => format!("invalid choice: {} (choose from {choices})", repr(&v)),
                }));
            }
        }
        if matches!(act, Act::KeyFile | Act::NoEncrypt) {
            match self.exclusive {
                Some(other) if other != act => {
                    return Err(err(format!("not allowed with argument {}", other.name())));
                }
                _ => self.exclusive = Some(act),
            }
        }
        let v = value.unwrap_or_default();
        match act {
            Act::Help => return Err(Stop::Help),
            Act::Mode => self.a.mode = v,
            Act::PlanOnly => self.a.plan_only = true,
            Act::KeyFile => self.a.key_file = Some(v),
            Act::NoEncrypt => self.a.no_encrypt = true,
            Act::Source => self.a.source_imgref = Some(v),
            Act::Target => self.a.target_imgref = Some(v),
            Act::Karg => self.a.karg.push(v),
            Act::ExpectedBytes => self.a.expected_bytes = converted,
            Act::Lang => self.a.lang = Some(v),
            Act::Keymap => self.a.keymap = Some(v),
            Act::XkbLayout => self.a.xkb_layout = Some(v),
            Act::XkbVariant => self.a.xkb_variant = v,
            Act::ExpectSize => self.a.expect_size = converted,
            Act::ExpectSerial => self.a.expect_serial = Some(v),
            Act::Disk => self.a.disk = v,
        }
        Ok(())
    }
}

/// parse_args() over the arguments after the program's name.
pub fn parse(argv: &[String]) -> Result<Args, Stop> {
    // 'O' an option, 'A' an argument, '-' the first "--"
    let mut pattern = Vec::with_capacity(argv.len());
    let mut options: Vec<Option<Vec<Tuple>>> = Vec::with_capacity(argv.len());
    let mut after = false;
    for arg in argv {
        if after {
            pattern.push('A');
            options.push(None);
        } else if arg == "--" {
            pattern.push('-');
            options.push(None);
            after = true;
        } else {
            let t = parse_optional(arg);
            pattern.push(if t.is_some() { 'O' } else { 'A' });
            options.push(t);
        }
    }
    let pat: String = pattern.iter().collect();
    let mut p = Parse { a: Args::default(), seen: Vec::new(), exclusive: None };
    let mut extras: Vec<String> = Vec::new();
    let mut disk_left = true;
    let max_option = options.iter().rposition(Option::is_some);

    // consume_positionals: the disk, if the arguments from `start` begin
    // with one ("-*A-*", the "--" dropped)
    let consume_positionals = |p: &mut Parse, disk_left: &mut bool, start: usize| -> Result<usize, Stop> {
        if !*disk_left {
            return Ok(start);
        }
        let rest = &pat[start..];
        let dashes = rest.chars().take_while(|&c| c == '-').count();
        if rest[dashes..].starts_with('A') {
            let after_a = dashes + 1;
            let trailing = rest[after_a..].chars().take_while(|&c| c == '-').count();
            let n = after_a + trailing;
            let mut args: Vec<String> = argv[start..start + n].to_vec();
            if pat[start..start + n].contains('-') {
                if let Some(i) = args.iter().position(|a| a == "--") {
                    args.remove(i);
                }
            }
            *disk_left = false;
            p.take(Act::Disk, &args)?;
            return Ok(start + n);
        }
        Ok(start)
    };

    let mut start = 0;
    if let Some(max_option) = max_option {
        while start <= max_option {
            let mut next = start;
            while next <= max_option && options[next].is_none() {
                next += 1;
            }
            if start != next {
                let end = consume_positionals(&mut p, &mut disk_left, start)?;
                if end > start {
                    start = end;
                    continue;
                }
                start = end;
            }
            if options[start].is_none() {
                extras.extend(argv[start..next].iter().cloned());
                start = next;
            }
            // consume_optional
            let tuples = options[start].clone().expect("an option");
            if tuples.len() > 1 {
                let matches = tuples.iter().map(|t| t.1.clone()).collect::<Vec<_>>().join(", ");
                return Err(Stop::Error(format!("ambiguous option: {} could match {matches}", argv[start])));
            }
            let (act, opt, sep, explicit) = tuples.into_iter().next().expect("one");
            let Some(act) = act else {
                extras.push(argv[start].clone());
                start += 1;
                continue;
            };
            let mut taken: Vec<(Act, Vec<String>)> = Vec::new();
            let stop;
            match explicit {
                Some(explicit) => {
                    if !act.takes_value() {
                        let single = opt.chars().nth(1) != Some('-');
                        if single && !explicit.is_empty() {
                            if sep.as_deref() == Some("=") || explicit.starts_with('-') {
                                return Err(Stop::Error(format!(
                                    "argument {}: ignored explicit argument {}",
                                    act.name(),
                                    repr(&explicit)
                                )));
                            }
                            // -hX: -h, then -X, which this parser lacks
                            taken.push((act, Vec::new()));
                            let first: String = explicit.chars().take(1).collect();
                            let flag = format!("-{first}");
                            match exact(&flag) {
                                Some(_) => {
                                    // only -h is a single-dash option, and it
                                    // ends the parse before this matters
                                    extras.push(format!("-{explicit}"));
                                }
                                None => extras.push(format!("-{explicit}")),
                            }
                            stop = start + 1;
                        } else {
                            return Err(Stop::Error(format!(
                                "argument {}: ignored explicit argument {}",
                                act.name(),
                                repr(&explicit)
                            )));
                        }
                    } else {
                        taken.push((act, vec![explicit]));
                        stop = start + 1;
                    }
                }
                None => {
                    if act.takes_value() {
                        if pat.as_bytes().get(start + 1) != Some(&b'A') {
                            return Err(Stop::Error(format!("argument {}: expected one argument", act.name())));
                        }
                        taken.push((act, vec![argv[start + 1].clone()]));
                        stop = start + 2;
                    } else {
                        taken.push((act, Vec::new()));
                        stop = start + 1;
                    }
                }
            }
            for (act, values) in taken {
                p.take(act, &values)?;
            }
            start = stop;
        }
    }
    let stop_index = consume_positionals(&mut p, &mut disk_left, start)?;
    extras.extend(argv[stop_index..].iter().cloned());

    let mut required = Vec::new();
    if !p.seen.contains(&Act::Mode) {
        required.push("--mode");
    }
    if !p.seen.contains(&Act::Disk) {
        required.push("disk");
    }
    if !required.is_empty() {
        return Err(Stop::Error(format!("the following arguments are required: {}", required.join(", "))));
    }
    if !extras.is_empty() {
        return Err(Stop::Error(format!("unrecognized arguments: {}", extras.join(" "))));
    }
    Ok(p.a)
}

// --- difflib.get_close_matches(value, choices, 1) -------------------------------------

/// SequenceMatcher(None, a, b).ratio()
fn ratio(a: &[char], b: &[char]) -> f64 {
    let total = a.len() + b.len();
    if total == 0 {
        return 1.0;
    }
    // b2j, with autojunk's popular elements taken out for a long b
    let mut b2j: std::collections::HashMap<char, Vec<usize>> = std::collections::HashMap::new();
    for (j, &c) in b.iter().enumerate() {
        b2j.entry(c).or_default().push(j);
    }
    if b.len() >= 200 {
        let ntest = b.len() / 100 + 1;
        b2j.retain(|_, v| v.len() <= ntest);
    }
    let longest = |alo: usize, ahi: usize, blo: usize, bhi: usize| -> (usize, usize, usize) {
        let (mut besti, mut bestj, mut bestsize) = (alo, blo, 0usize);
        let mut j2len: std::collections::HashMap<usize, usize> = std::collections::HashMap::new();
        for (i, c) in a.iter().enumerate().take(ahi).skip(alo) {
            let mut new: std::collections::HashMap<usize, usize> = std::collections::HashMap::new();
            if let Some(js) = b2j.get(c) {
                for &j in js {
                    if j < blo {
                        continue;
                    }
                    if j >= bhi {
                        break;
                    }
                    let k = j.checked_sub(1).and_then(|p| j2len.get(&p)).copied().unwrap_or(0) + 1;
                    new.insert(j, k);
                    if k > bestsize {
                        besti = i + 1 - k;
                        bestj = j + 1 - k;
                        bestsize = k;
                    }
                }
            }
            j2len = new;
        }
        while besti > alo && bestj > blo && a[besti - 1] == b[bestj - 1] {
            besti -= 1;
            bestj -= 1;
            bestsize += 1;
        }
        while besti + bestsize < ahi && bestj + bestsize < bhi && a[besti + bestsize] == b[bestj + bestsize] {
            bestsize += 1;
        }
        (besti, bestj, bestsize)
    };
    let mut matches = 0;
    let mut queue = vec![(0, a.len(), 0, b.len())];
    while let Some((alo, ahi, blo, bhi)) = queue.pop() {
        let (i, j, k) = longest(alo, ahi, blo, bhi);
        if k > 0 {
            matches += k;
            if alo < i && blo < j {
                queue.push((alo, i, blo, j));
            }
            if i + k < ahi && j + k < bhi {
                queue.push((i + k, ahi, j + k, bhi));
            }
        }
    }
    2.0 * matches as f64 / total as f64
}

/// The choice difflib finds closest (ratio at least 0.6), if any.
fn close_match(value: &str) -> Option<&'static str> {
    let b: Vec<char> = value.chars().collect();
    let mut best: Option<(f64, &'static str)> = None;
    for c in CHOICES {
        let a: Vec<char> = c.chars().collect();
        let r = ratio(&a, &b);
        if r >= 0.6 && best.is_none_or(|(s, x)| (r, c) > (s, x)) {
            best = Some((r, c));
        }
    }
    best.map(|(_, c)| c)
}

// --- usage and help ----------------------------------------------------------------------

/// shutil.get_terminal_size().columns: COLUMNS if it is an int above 0,
/// else stdout's terminal, else 80.
fn columns(h: &Host) -> i64 {
    let env = h.var("COLUMNS").and_then(|c| py::int(&c.to_string_lossy())).map(|d| d.parse::<i64>().unwrap_or(i64::MAX / 4));
    if let Some(c) = env.filter(|&c| c > 0) {
        return c;
    }
    unsafe {
        let mut ws: libc::winsize = std::mem::zeroed();
        if libc::ioctl(1, libc::TIOCGWINSZ, &mut ws) == 0 && ws.ws_col > 0 {
            return ws.ws_col as i64;
        }
    }
    80
}

const PROG: &str = "pulsar-install-system";

/// The usage parts: options, then the disk.
fn usage_parts() -> (Vec<&'static str>, Vec<&'static str>) {
    (
        vec![
            "[-h]",
            "--mode {erase,alongside}",
            "[--plan-only]",
            "[--key-file KEY_FILE |",
            "--no-encrypt]",
            "[--source-imgref SOURCE_IMGREF]",
            "[--target-imgref TARGET_IMGREF]",
            "[--karg KARG]",
            "[--expected-bytes EXPECTED_BYTES]",
            "[--lang LANG]",
            "[--keymap KEYMAP]",
            "[--xkb-layout XKB_LAYOUT]",
            "[--xkb-variant XKB_VARIANT]",
            "[--expect-size EXPECT_SIZE]",
            "[--expect-serial EXPECT_SERIAL]",
        ],
        vec!["disk"],
    )
}

/// HelpFormatter._format_usage: "usage: ...\n\n".
fn format_usage(width: i64) -> String {
    let prefix = "usage: ";
    let (opt, pos) = usage_parts();
    let full = std::iter::once(PROG).chain(opt.iter().copied()).chain(pos.iter().copied()).collect::<Vec<_>>().join(" ");
    let text_width = width;
    let usage = if (prefix.len() + full.len()) as i64 > text_width {
        let get_lines = |parts: &[&str], indent: &str, prefix: Option<&str>| -> Vec<String> {
            let mut lines = Vec::new();
            let mut line: Vec<&str> = Vec::new();
            let indent_len = indent.len() as i64;
            let mut line_len = match prefix {
                Some(p) => p.len() as i64 - 1,
                None => indent_len - 1,
            };
            for part in parts {
                let part_len = part.chars().count() as i64;
                if line_len + 1 + part_len > text_width && !line.is_empty() {
                    lines.push(format!("{indent}{}", line.join(" ")));
                    line.clear();
                    line_len = indent_len - 1;
                }
                line.push(part);
                line_len += part_len + 1;
            }
            if !line.is_empty() {
                lines.push(format!("{indent}{}", line.join(" ")));
            }
            if prefix.is_some() && !lines.is_empty() {
                lines[0] = lines[0][indent.len()..].to_string();
            }
            lines
        };
        let lines = if (prefix.len() + PROG.len()) as f64 <= 0.75 * text_width as f64 {
            let indent = " ".repeat(prefix.len() + PROG.len() + 1);
            let mut first = vec![PROG];
            first.extend(opt.iter().copied());
            let mut lines = get_lines(&first, &indent, Some(prefix));
            lines.extend(get_lines(&pos, &indent, None));
            lines
        } else {
            let indent = " ".repeat(prefix.len());
            let all: Vec<&str> = opt.iter().chain(pos.iter()).copied().collect();
            let mut lines = get_lines(&all, &indent, None);
            if lines.len() > 1 {
                lines = get_lines(&opt, &indent, None);
                lines.extend(get_lines(&pos, &indent, None));
            }
            std::iter::once(PROG.to_string()).chain(lines).collect()
        };
        lines.join("\n")
    } else {
        full
    };
    format!("{prefix}{usage}\n\n")
}

/// textwrap.wrap(text, width) for help texts whose words all fit.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split(' ').filter(|w| !w.is_empty()) {
        let wl = word.chars().count();
        if !line.is_empty() && line.chars().count() + 1 + wl > width {
            lines.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

/// The help, as print_help() writes it.
pub fn help(h: &Host) -> String {
    let width = columns(h) - 2;
    let indent = 2i64;
    let max_help = 24i64.min((width - 20).max(4));
    let max_len = ACTIONS.iter().map(|a| a.help().0.len() as i64 + indent).max().unwrap_or(0);
    let help_position = (max_len + 2).min(max_help);
    let help_width = (width - help_position).max(11) as usize;
    let action_width = help_position - indent - 2;
    let format_action = |a: Act| -> String {
        let (inv, text) = a.help();
        let pad = " ".repeat(indent as usize);
        let Some(text) = text else { return format!("{pad}{inv}\n") };
        let (mut out, indent_first) = if (inv.len() as i64) <= action_width {
            (format!("{pad}{inv:<w$}  ", w = action_width.max(0) as usize), 0)
        } else {
            (format!("{pad}{inv}\n"), help_position)
        };
        let lines = wrap(text, help_width);
        out.push_str(&format!("{}{}\n", " ".repeat(indent_first.max(0) as usize), lines[0]));
        for l in &lines[1..] {
            out.push_str(&format!("{}{l}\n", " ".repeat(help_position.max(0) as usize)));
        }
        out
    };
    let mut text = format_usage(width);
    text.push_str("\npositional arguments:\n");
    text.push_str(&format_action(Act::Disk));
    text.push('\n');
    text.push_str("\noptions:\n");
    for a in &ACTIONS[..15] {
        text.push_str(&format_action(*a));
    }
    text.push('\n');
    while text.contains("\n\n\n") {
        text = text.replace("\n\n\n", "\n\n");
    }
    format!("{}\n", text.trim_matches('\n'))
}

/// print_usage(): "usage: ...\n".
pub fn usage(h: &Host) -> String {
    let u = format_usage(columns(h) - 2);
    format!("{}\n", u.trim_matches('\n'))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &[&str]) -> Result<Args, Stop> {
        parse(&s.iter().map(|x| x.to_string()).collect::<Vec<_>>())
    }

    fn err(s: &[&str]) -> String {
        match args(s) {
            Err(Stop::Error(m)) => m,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn options_and_the_disk_in_any_order() {
        let a = args(&["/dev/sda", "--mo=erase", "--plan", "--karg", "a", "--karg=b", "--expect-si", " 1_0 "]).unwrap();
        assert_eq!((a.mode.as_str(), a.plan_only, a.disk.as_str()), ("erase", true, "/dev/sda"));
        assert_eq!(a.karg, ["a", "b"]);
        assert_eq!(a.expect_size.as_deref(), Some("10"));
        let a = args(&["--mode", "erase", "--", "-x"]).unwrap();
        assert_eq!(a.disk, "-x");
        let a = args(&["--mode", "alongside", "-5"]).unwrap();
        assert_eq!(a.disk, "-5");
    }

    #[test]
    fn errors_word_for_word() {
        assert_eq!(err(&[]), "the following arguments are required: --mode, disk");
        assert_eq!(err(&["--mode", "erase"]), "the following arguments are required: disk");
        assert_eq!(err(&["--mode", "erase", "a", "b"]), "unrecognized arguments: b");
        assert_eq!(err(&["--mode", "erase", "a", "-x"]), "unrecognized arguments: -x");
        assert_eq!(
            err(&["--expect", "1", "--mode", "erase", "a"]),
            "ambiguous option: --expect could match --expected-bytes, --expect-size, --expect-serial"
        );
        assert_eq!(err(&["--mode"]), "argument --mode: expected one argument");
        assert_eq!(err(&["--mode", "--plan-only"]), "argument --mode: expected one argument");
        assert_eq!(
            err(&["--mode", "erasee", "a"]),
            "argument --mode: invalid choice: 'erasee', maybe you meant 'erase'? (choose from 'erase', 'alongside')"
        );
        assert_eq!(err(&["--mode", "x", "a"]), "argument --mode: invalid choice: 'x' (choose from 'erase', 'alongside')");
        assert_eq!(err(&["--expect-size", "1e3"]), "argument --expect-size: invalid int value: '1e3'");
        assert_eq!(
            err(&["--key-file", "k", "--no-encrypt", "--mode", "erase", "a"]),
            "argument --no-encrypt: not allowed with argument --key-file"
        );
        assert_eq!(err(&["--plan-only=1"]), "argument --plan-only: ignored explicit argument '1'");
        assert_eq!(err(&["-h=1"]), "argument -h/--help: ignored explicit argument '1'");
        assert_eq!(args(&["-hx"]).unwrap_err(), Stop::Help);
    }
}
