//! The original's command line, read as Python 3.15's argparse read it for
//! its parser: the same options and positionals, abbreviations (--key for
//! --key-file), --opt=value, "--", the mutually exclusive pair, errors in
//! the order argparse meets them and in its words ("maybe you meant"
//! included, from difflib's ratio), usage and help wrapped to $COLUMNS or
//! the terminal as its HelpFormatter wraps them, and colored when Python's
//! _colorize would color them (PYTHON_COLORS, NO_COLOR, FORCE_COLOR, TERM,
//! a terminal). Exit 2 for a usage error, 0 after -h.

use crate::json::int_from_str;
use crate::pystr::PyStr;
use crate::unicode;

pub const PROG: &str = "pulsar-install-disk";

/// What parse_args() gave.
#[derive(Debug, Default)]
pub struct Args {
    pub action: PyStr,
    pub mode: PyStr,
    pub key_file: Option<PyStr>,
    pub no_encrypt: bool,
    /// int(), as its decimal digits
    pub expect_size: Option<String>,
    pub expect_serial: Option<PyStr>,
    pub disk: PyStr,
}

/// Why parsing stopped: -h (help printed, exit 0), or a usage error.
#[derive(Debug)]
pub enum Exit {
    Help,
    Error(PyStr),
}

// The parser's actions, in the order the original added them (its
// _actions list): help, action, --mode, --key-file, --no-encrypt,
// --expect-size, --expect-serial, disk.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Act {
    Help,
    Action,
    Mode,
    KeyFile,
    NoEncrypt,
    ExpectSize,
    ExpectSerial,
    Disk,
}

const ACTIONS: [Act; 8] =
    [Act::Help, Act::Action, Act::Mode, Act::KeyFile, Act::NoEncrypt, Act::ExpectSize, Act::ExpectSerial, Act::Disk];

/// The option strings, in the order argparse registered them.
const OPTION_STRINGS: [(&str, Act); 7] = [
    ("-h", Act::Help),
    ("--help", Act::Help),
    ("--mode", Act::Mode),
    ("--key-file", Act::KeyFile),
    ("--no-encrypt", Act::NoEncrypt),
    ("--expect-size", Act::ExpectSize),
    ("--expect-serial", Act::ExpectSerial),
];

const MODES: [&str; 2] = ["alongside", "erase"];
const ACTIONS_CHOICES: [&str; 2] = ["plan", "apply"];

impl Act {
    fn options(self) -> &'static [&'static str] {
        match self {
            Act::Help => &["-h", "--help"],
            Act::Mode => &["--mode"],
            Act::KeyFile => &["--key-file"],
            Act::NoEncrypt => &["--no-encrypt"],
            Act::ExpectSize => &["--expect-size"],
            Act::ExpectSerial => &["--expect-serial"],
            Act::Action | Act::Disk => &[],
        }
    }

    /// 0 for a flag, 1 for one value
    fn nargs(self) -> usize {
        match self {
            Act::Help | Act::NoEncrypt => 0,
            _ => 1,
        }
    }

    fn required(self) -> bool {
        matches!(self, Act::Action | Act::Mode | Act::Disk)
    }

    /// _get_action_name
    fn name(self) -> String {
        match self {
            Act::Action => "action".into(),
            Act::Disk => "disk".into(),
            _ => self.options().join("/"),
        }
    }

    fn choices(self) -> Option<&'static [&'static str]> {
        match self {
            Act::Mode => Some(&MODES),
            Act::Action => Some(&ACTIONS_CHOICES),
            _ => None,
        }
    }

    fn help(self) -> Option<&'static str> {
        match self {
            Act::Help => Some("show this help message and exit"),
            Act::KeyFile => Some("encrypt the root with the passphrase in FILE"),
            Act::NoEncrypt => Some("a plain, unencrypted root"),
            Act::ExpectSize => Some("refuse unless DISK is this many bytes"),
            Act::ExpectSerial => Some("refuse unless DISK has this serial number"),
            _ => None,
        }
    }

    /// The other actions of its mutually exclusive group.
    fn conflicts(self) -> &'static [Act] {
        match self {
            Act::KeyFile => &[Act::NoEncrypt],
            Act::NoEncrypt => &[Act::KeyFile],
            _ => &[],
        }
    }
}

fn act_error(act: Act, msg: impl Into<String>) -> Exit {
    Exit::Error(PyStr::from(format!("argument {}: {}", act.name(), msg.into())))
}

fn err_py(act: Option<Act>, msg: PyStr) -> Exit {
    match act {
        Some(a) => Exit::Error(PyStr::from(format!("argument {}: ", a.name())).plus(&msg)),
        None => Exit::Error(msg),
    }
}

/// One way an option string matched: the action (None: looks like an
/// option, but no such option), the option string, the separator ('=' or
/// '' or none) and the explicit argument.
#[derive(Clone)]
struct Tuple {
    act: Option<Act>,
    opt: PyStr,
    sep: Option<PyStr>,
    explicit: Option<PyStr>,
}

fn lookup(s: &PyStr) -> Option<Act> {
    OPTION_STRINGS.iter().find(|(o, _)| s.is(o)).map(|&(_, a)| a)
}

/// str.partition('=')
fn partition(s: &PyStr) -> (PyStr, Option<PyStr>, PyStr) {
    match s.0.iter().position(|&c| c == '=' as u32) {
        Some(i) => (PyStr(s.0[..i].to_vec()), Some(PyStr::from("=")), PyStr(s.0[i + 1..].to_vec())),
        None => (s.clone(), None, PyStr::default()),
    }
}

/// _parse_optional: None for a positional.
fn parse_optional(s: &PyStr) -> Option<Vec<Tuple>> {
    let dash = '-' as u32;
    if s.is_empty() || s.0[0] != dash {
        return None;
    }
    if let Some(a) = lookup(s) {
        return Some(vec![Tuple { act: Some(a), opt: s.clone(), sep: None, explicit: None }]);
    }
    if s.len() == 1 {
        return None;
    }
    let (opt, sep, explicit) = partition(s);
    if sep.is_some() {
        if let Some(a) = lookup(&opt) {
            return Some(vec![Tuple { act: Some(a), opt, sep, explicit: Some(explicit) }]);
        }
    }
    let tuples = option_tuples(s);
    if !tuples.is_empty() {
        return Some(tuples);
    }
    // -\.?\d: a negative number is a positional (no option looks like one)
    let digit = |i: usize| s.0.get(i).is_some_and(|&c| unicode::decimal(c).is_some());
    if digit(1) || (s.0.get(1) == Some(&('.' as u32)) && digit(2)) {
        return None;
    }
    if s.contains(' ') {
        return None;
    }
    Some(vec![Tuple { act: None, opt: s.clone(), sep: None, explicit: None }])
}

/// _get_option_tuples: the options an abbreviation could mean.
fn option_tuples(s: &PyStr) -> Vec<Tuple> {
    let dash = '-' as u32;
    let mut out = Vec::new();
    let (prefix, sep, explicit) = partition(s);
    let explicit = sep.as_ref().map(|_| explicit);
    if s.0[1] == dash {
        for &(o, a) in &OPTION_STRINGS {
            if PyStr::from(o).0.starts_with(&prefix.0) {
                out.push(Tuple { act: Some(a), opt: PyStr::from(o), sep: sep.clone(), explicit: explicit.clone() });
            }
        }
    } else {
        let short = PyStr(s.0[..2].to_vec());
        let short_explicit = PyStr(s.0[2..].to_vec());
        for &(o, a) in &OPTION_STRINGS {
            if short.is(o) {
                out.push(Tuple { act: Some(a), opt: PyStr::from(o), sep: Some(PyStr::default()), explicit: Some(short_explicit.clone()) });
            } else if PyStr::from(o).0.starts_with(&prefix.0) {
                out.push(Tuple { act: Some(a), opt: PyStr::from(o), sep: sep.clone(), explicit: explicit.clone() });
            }
        }
    }
    out
}

/// The parse in progress.
struct Parser<'a> {
    args: &'a [PyStr],
    out: Args,
    seen: Vec<Act>,
    seen_non_default: Vec<Act>,
}

impl Parser<'_> {
    /// take_action: convert and check the value, refuse a conflict, store.
    fn take(&mut self, act: Act, strings: Vec<PyStr>) -> Result<(), Exit> {
        self.seen.push(act);
        let value = if act.nargs() == 1 { Some(strings[0].clone()) } else { None };
        let mut size = None;
        if let Some(v) = &value {
            if act == Act::ExpectSize {
                match int_from_str(v) {
                    Ok(d) => size = Some(d),
                    Err(_) => return Err(err_py(Some(act), PyStr::from("invalid int value: ").plus(&v.repr_py()))),
                }
            }
            if let Some(choices) = act.choices() {
                if !choices.iter().any(|c| v.is(c)) {
                    let listed: Vec<String> = choices.iter().map(|c| PyStr::from(*c).repr()).collect();
                    let mut msg = PyStr::from("invalid choice: ").plus(&v.repr_py());
                    if let Some(best) = close_match(v, choices) {
                        msg = msg.plus_str(&format!(", maybe you meant {}?", PyStr::from(best).repr()));
                    }
                    msg = msg.plus_str(&format!(" (choose from {})", listed.join(", ")));
                    return Err(err_py(Some(act), msg));
                }
            }
        }
        if !act.options().is_empty() || !strings.is_empty() {
            self.seen_non_default.push(act);
            for c in act.conflicts() {
                if self.seen_non_default.contains(c) {
                    return Err(act_error(act, format!("not allowed with argument {}", c.name())));
                }
            }
        }
        match act {
            Act::Help => {
                print_help();
                return Err(Exit::Help);
            }
            Act::Action => self.out.action = value.unwrap(),
            Act::Mode => self.out.mode = value.unwrap(),
            Act::KeyFile => self.out.key_file = value,
            Act::NoEncrypt => self.out.no_encrypt = true,
            Act::ExpectSize => self.out.expect_size = size,
            Act::ExpectSerial => self.out.expect_serial = value,
            Act::Disk => self.out.disk = value.unwrap(),
        }
        Ok(())
    }
}

/// parse_args(argv) for the original's parser.
pub fn parse(args: &[PyStr]) -> Result<Args, Exit> {
    // the pattern: O an option, A an argument, - the first "--"
    let mut pattern: Vec<u8> = Vec::new();
    let mut tuples: Vec<Option<Vec<Tuple>>> = Vec::new();
    let mut after_dashes = false;
    for a in args {
        if after_dashes {
            pattern.push(b'A');
            tuples.push(None);
        } else if a.is("--") {
            pattern.push(b'-');
            tuples.push(None);
            after_dashes = true;
        } else {
            let t = parse_optional(a);
            pattern.push(if t.is_some() { b'O' } else { b'A' });
            tuples.push(t);
        }
    }
    let mut p = Parser { args, out: Args::default(), seen: Vec::new(), seen_non_default: Vec::new() };
    let mut positionals: Vec<Act> = vec![Act::Action, Act::Disk];
    let mut extras: Vec<PyStr> = Vec::new();

    // consume_positionals: as many positionals as the arguments from here fit
    let consume_positionals =
        |p: &mut Parser, positionals: &mut Vec<Act>, start: usize| -> Result<usize, Exit> {
            let counts = match_partial(positionals.len(), &pattern[start..]);
            let mut at = start;
            for (i, &n) in counts.iter().enumerate() {
                let mut strings: Vec<PyStr> = args[at..at + n].to_vec();
                if pattern[at..at + n].contains(&b'-') {
                    if let Some(k) = strings.iter().position(|s| s.is("--")) {
                        strings.remove(k);
                    }
                }
                at += n;
                p.take(positionals[i], strings)?;
            }
            positionals.drain(..counts.len());
            Ok(at)
        };

    let option_at = |i: usize| tuples.get(i).is_some_and(|t| t.is_some());
    let max_option = (0..args.len()).rev().find(|&i| option_at(i));
    let mut start = 0usize;
    if let Some(max_option) = max_option {
        while start <= max_option {
            let mut next = start;
            while next <= max_option && !option_at(next) {
                next += 1;
            }
            if start != next {
                let end = consume_positionals(&mut p, &mut positionals, start)?;
                if end > start {
                    start = end;
                    continue;
                }
                start = end;
            }
            if !option_at(start) {
                extras.extend_from_slice(&args[start..next]);
                start = next;
            }
            start = consume_optional(&mut p, &tuples, &pattern, start, &mut extras)?;
        }
    }
    let stop = consume_positionals(&mut p, &mut positionals, start)?;
    extras.extend_from_slice(&args[stop..]);

    let missing: Vec<String> = ACTIONS.iter().filter(|a| a.required() && !p.seen.contains(a)).map(|a| a.name()).collect();
    if !missing.is_empty() {
        return Err(Exit::Error(PyStr::from(format!("the following arguments are required: {}", missing.join(", ")))));
    }
    if !extras.is_empty() {
        let mut msg = PyStr::from("unrecognized arguments: ");
        for (n, e) in extras.iter().enumerate() {
            if n > 0 {
                msg = msg.plus_str(" ");
            }
            msg = msg.plus(e);
        }
        return Err(Exit::Error(msg));
    }
    Ok(p.out)
}

/// consume_optional: the option at `start` and its argument; where the
/// next one begins.
fn consume_optional(
    p: &mut Parser,
    tuples: &[Option<Vec<Tuple>>],
    pattern: &[u8],
    start: usize,
    extras: &mut Vec<PyStr>,
) -> Result<usize, Exit> {
    let ts = tuples[start].as_ref().unwrap();
    if ts.len() > 1 {
        let matches: Vec<String> = ts.iter().map(|t| t.opt.lossy()).collect();
        return Err(Exit::Error(
            PyStr::from("ambiguous option: ").plus(&p.args[start]).plus_str(&format!(" could match {}", matches.join(", "))),
        ));
    }
    let Tuple { act, mut opt, mut sep, mut explicit } = ts[0].clone();
    let mut act = act;
    let mut taken: Vec<(Act, Vec<PyStr>)> = Vec::new();
    let stop;
    loop {
        let Some(a) = act else {
            extras.push(p.args[start].clone());
            return Ok(start + 1);
        };
        if let Some(ex) = explicit.clone() {
            let count = a.nargs();
            if count == 0 && opt.0[1] != '-' as u32 && !ex.is_empty() {
                // -xyz: more single-dash flags in the tail
                if sep.as_ref().is_some_and(|s| !s.is_empty()) || ex.0[0] == '-' as u32 {
                    return Err(err_py(Some(a), PyStr::from("ignored explicit argument ").plus(&ex.repr_py())));
                }
                taken.push((a, Vec::new()));
                let next_opt = PyStr(vec![opt.0[0], ex.0[0]]);
                if let Some(na) = lookup(&next_opt) {
                    act = Some(na);
                    opt = next_opt;
                    let rest = PyStr(ex.0[1..].to_vec());
                    if rest.is_empty() {
                        sep = None;
                        explicit = None;
                    } else if rest.0[0] == '=' as u32 {
                        sep = Some(PyStr::from("="));
                        explicit = Some(PyStr(rest.0[1..].to_vec()));
                    } else {
                        sep = Some(PyStr::default());
                        explicit = Some(rest);
                    }
                    continue;
                }
                extras.push(PyStr(vec![opt.0[0]]).plus(&ex));
                stop = start + 1;
                break;
            } else if count == 1 {
                stop = start + 1;
                taken.push((a, vec![ex]));
                break;
            } else {
                return Err(err_py(Some(a), PyStr::from("ignored explicit argument ").plus(&ex.repr_py())));
            }
        }
        // the arguments that follow
        let from = start + 1;
        let count = a.nargs();
        if count == 1 && pattern.get(from) != Some(&b'A') {
            return Err(act_error(a, "expected one argument"));
        }
        stop = from + count;
        taken.push((a, p.args[from..stop].to_vec()));
        break;
    }
    for (a, strings) in taken {
        p.take(a, strings)?;
    }
    Ok(stop)
}

/// _match_arguments_partial for positionals that each take one argument
/// ('(-*A-*)' apiece): how many arguments each of the first ones gets.
fn match_partial(n: usize, pattern: &[u8]) -> Vec<usize> {
    for k in (1..=n).rev() {
        let mut counts = Vec::new();
        let mut i = 0;
        let mut ok = true;
        for _ in 0..k {
            let begin = i;
            while pattern.get(i) == Some(&b'-') {
                i += 1;
            }
            if pattern.get(i) != Some(&b'A') {
                ok = false;
                break;
            }
            i += 1;
            while pattern.get(i) == Some(&b'-') {
                i += 1;
            }
            counts.push(i - begin);
        }
        if ok {
            return counts;
        }
    }
    Vec::new()
}

// ---------------------------------------------------------------------------
// difflib.get_close_matches(value, choices, 1): the "maybe you meant".
// ---------------------------------------------------------------------------

fn close_match<'a>(word: &PyStr, choices: &[&'a str]) -> Option<&'a str> {
    let b = &word.0;
    let mut best: Option<(f64, &'a str)> = None;
    for &x in choices {
        let a: Vec<u32> = x.chars().map(|c| c as u32).collect();
        let ratio = |m: usize| if a.len() + b.len() > 0 { 2.0 * m as f64 / (a.len() + b.len()) as f64 } else { 1.0 };
        if ratio(a.len().min(b.len())) < 0.6 || ratio(quick_matches(&a, b)) < 0.6 {
            continue;
        }
        let r = ratio(matching_total(&a, b));
        if r >= 0.6 {
            // nlargest(1) of (ratio, x): a tie goes to the larger string
            if best.is_none_or(|(br, bx)| r > br || (r == br && x > bx)) {
                best = Some((r, x));
            }
        }
    }
    best.map(|(_, x)| x)
}

/// quick_ratio's count: the characters the two have in common, as multisets.
fn quick_matches(a: &[u32], b: &[u32]) -> usize {
    let mut avail: std::collections::HashMap<u32, isize> = std::collections::HashMap::new();
    for &c in b {
        *avail.entry(c).or_insert(0) += 1;
    }
    let mut m = 0;
    for &c in a {
        let e = avail.entry(c).or_insert(0);
        if *e > 0 {
            m += 1;
        }
        *e -= 1;
    }
    m
}

/// SequenceMatcher(None, a, b): the sum of its matching blocks' sizes.
fn matching_total(a: &[u32], b: &[u32]) -> usize {
    let mut b2j: std::collections::HashMap<u32, Vec<usize>> = std::collections::HashMap::new();
    for (j, &c) in b.iter().enumerate() {
        b2j.entry(c).or_default().push(j);
    }
    // autojunk: in a b of 200 or more, a character in over 1% of it is
    // left out of the index ("popular")
    if b.len() >= 200 {
        let ntest = b.len() / 100 + 1;
        b2j.retain(|_, idx| idx.len() <= ntest);
    }
    let longest = |alo: usize, ahi: usize, blo: usize, bhi: usize| -> (usize, usize, usize) {
        let (mut besti, mut bestj, mut bestsize) = (alo, blo, 0);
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
        // no junk: only the extension over equal "popular" characters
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
    let mut queue = vec![(0, a.len(), 0, b.len())];
    let mut total = 0;
    while let Some((alo, ahi, blo, bhi)) = queue.pop() {
        let (i, j, k) = longest(alo, ahi, blo, bhi);
        if k > 0 {
            total += k;
            if alo < i && blo < j {
                queue.push((alo, i, blo, j));
            }
            if i + k < ahi && j + k < bhi {
                queue.push((i + k, ahi, j + k, bhi));
            }
        }
    }
    total
}

// ---------------------------------------------------------------------------
// Usage and help, as HelpFormatter lays them out.
// ---------------------------------------------------------------------------

/// _colorize's argparse theme, or every code empty.
pub struct Colors {
    on: bool,
}

impl Colors {
    fn c(&self, code: &'static str) -> &'static str {
        if self.on {
            code
        } else {
            ""
        }
    }
}

const RESET: &str = "\x1b[0m";
const BOLD_BLUE: &str = "\x1b[1;34m";
const BOLD_MAGENTA: &str = "\x1b[1;35m";
const MAGENTA: &str = "\x1b[35m";
const CYAN: &str = "\x1b[36m";
const GREEN: &str = "\x1b[32m";
const YELLOW: &str = "\x1b[33m";
const BOLD_CYAN: &str = "\x1b[1;36m";
const BOLD_GREEN: &str = "\x1b[1;32m";
const BOLD_YELLOW: &str = "\x1b[1;33m";

/// _colorize.can_colorize(file=fd)
pub fn can_colorize(fd: i32) -> Colors {
    let env = |k: &str| std::env::var_os(k);
    let on = match env("PYTHON_COLORS").as_deref().map(|v| v.as_encoded_bytes()) {
        Some(b"0") => false,
        Some(b"1") => true,
        _ => {
            if env("NO_COLOR").is_some_and(|v| !v.is_empty()) {
                false
            } else if env("FORCE_COLOR").is_some_and(|v| !v.is_empty()) {
                true
            } else if env("TERM").as_deref().map(|v| v.as_encoded_bytes()) == Some(b"dumb") {
                false
            } else {
                unsafe { libc::isatty(fd) == 1 }
            }
        }
    };
    Colors { on }
}

/// shutil.get_terminal_size().columns: $COLUMNS when it is a positive
/// int, else the terminal on stdout, else 80.
fn columns() -> i64 {
    let from_env = std::env::var_os("COLUMNS")
        .and_then(|v| int_from_str(&PyStr::decode_escape(v.as_encoded_bytes())).ok())
        .map(|d| if d.starts_with('-') { 0 } else if d.len() > 15 { i64::MAX / 4 } else { d.parse::<i64>().unwrap_or(0) })
        .unwrap_or(0);
    if from_env > 0 {
        return from_env;
    }
    let mut ws: libc::winsize = unsafe { std::mem::zeroed() };
    let ok = unsafe { libc::ioctl(1, libc::TIOCGWINSZ, &mut ws) } == 0;
    if ok && ws.ws_col > 0 {
        ws.ws_col as i64
    } else {
        80
    }
}

/// A piece of text with its colors and its length without them.
#[derive(Clone)]
struct Part {
    text: String,
    len: i64,
}

fn part(plain: &str, colored: String) -> Part {
    Part { text: colored, len: plain.chars().count() as i64 }
}

/// The usage parts: the optionals, then the positionals.
fn usage_parts(t: &Colors) -> (Vec<Part>, Vec<Part>) {
    let (r, short, long, label, action) = (t.c(RESET), t.c(GREEN), t.c(CYAN), t.c(YELLOW), t.c(GREEN));
    let opt = vec![
        part("[-h]", format!("[{short}-h{r}]")),
        part("--mode {alongside,erase}", format!("{long}--mode {label}{{alongside,erase}}{r}")),
        part("[--key-file KEY_FILE |", format!("[{long}--key-file {label}KEY_FILE{r} |")),
        part("--no-encrypt]", format!("{long}--no-encrypt{r}]")),
        part("[--expect-size EXPECT_SIZE]", format!("[{long}--expect-size {label}EXPECT_SIZE{r}]")),
        part("[--expect-serial EXPECT_SERIAL]", format!("[{long}--expect-serial {label}EXPECT_SERIAL{r}]")),
    ];
    let pos = vec![part("{plan,apply}", format!("{action}{{plan,apply}}{r}")), part("disk", format!("{action}disk{r}"))];
    (opt, pos)
}

/// _format_usage: "usage: ...\n\n", wrapped to the width.
fn format_usage(t: &Colors, width: i64) -> String {
    let prefix = "usage: ";
    let prog = PROG;
    let (opt, pos) = usage_parts(t);
    let text_width = width;
    let all: Vec<Part> = opt.iter().chain(pos.iter()).cloned().collect();
    let full_len = prog.len() as i64 + all.iter().map(|p| p.len + 1).sum::<i64>();
    let usage_rest = if prefix.len() as i64 + full_len > text_width {
        let get_lines = |parts: &[Part], indent: &str, with_prefix: bool| -> Vec<String> {
            let mut lines: Vec<String> = Vec::new();
            let mut line: Vec<&Part> = Vec::new();
            let indent_len = indent.len() as i64;
            let mut line_len = if with_prefix { prefix.len() as i64 - 1 } else { indent_len - 1 };
            for p in parts {
                if line_len + 1 + p.len > text_width && !line.is_empty() {
                    lines.push(format!("{indent}{}", line.iter().map(|p| p.text.as_str()).collect::<Vec<_>>().join(" ")));
                    line.clear();
                    line_len = indent_len - 1;
                }
                line.push(p);
                line_len += p.len + 1;
            }
            if !line.is_empty() {
                lines.push(format!("{indent}{}", line.iter().map(|p| p.text.as_str()).collect::<Vec<_>>().join(" ")));
            }
            if with_prefix {
                lines[0] = lines[0][indent.len()..].to_string();
            }
            lines
        };
        let prog_part = Part { text: prog.to_string(), len: prog.len() as i64 };
        let lines: Vec<String> = if (prefix.len() + prog.len()) as f64 <= 0.75 * text_width as f64 {
            // a short prog: the rest follows it, indented to line up
            let indent = " ".repeat(prefix.len() + prog.len() + 1);
            let mut first = vec![prog_part];
            first.extend(opt.iter().cloned());
            let mut lines = get_lines(&first, &indent, true);
            lines.extend(get_lines(&pos, &indent, false));
            lines
        } else {
            // a long prog: on its own line
            let indent = " ".repeat(prefix.len());
            let mut lines = get_lines(&all, &indent, false);
            if lines.len() > 1 {
                lines = get_lines(&opt, &indent, false);
                lines.extend(get_lines(&pos, &indent, false));
            }
            let mut out = vec![prog.to_string()];
            out.extend(lines);
            out
        };
        let joined = lines.join("\n");
        joined.strip_prefix(prog).unwrap_or(&joined).to_string()
    } else {
        all.iter().map(|p| format!(" {}", p.text)).collect::<String>()
    };
    format!("{}{prefix}{}{}{prog}{}{usage_rest}\n\n", t.c(BOLD_BLUE), t.c(RESET), t.c(BOLD_MAGENTA), t.c(RESET))
}

/// The usage line(s) as print_usage() writes them.
pub fn usage_text(t: &Colors) -> String {
    let width = columns() - 2;
    finish(format_usage(t, width))
}

/// HelpFormatter.format_help's last step: runs of blank lines to one, and
/// one newline at the end.
fn finish(mut help: String) -> String {
    while help.contains("\n\n\n") {
        help = help.replace("\n\n\n", "\n\n");
    }
    format!("{}\n", help.trim_matches('\n'))
}

/// The invocation shown in help, plain and colored.
fn invocation(act: Act, t: &Colors) -> (String, String) {
    let r = t.c(RESET);
    match act {
        Act::Action => ("{plan,apply}".into(), format!("{}{{plan,apply}}{r}", t.c(BOLD_GREEN))),
        Act::Disk => ("disk".into(), format!("{}disk{r}", t.c(BOLD_GREEN))),
        Act::Help => ("-h, --help".into(), format!("{}-h{r}, {}--help{r}", t.c(BOLD_GREEN), t.c(BOLD_CYAN))),
        Act::NoEncrypt => ("--no-encrypt".into(), format!("{}--no-encrypt{r}", t.c(BOLD_CYAN))),
        _ => {
            let (o, m) = match act {
                Act::Mode => ("--mode", "{alongside,erase}"),
                Act::KeyFile => ("--key-file", "KEY_FILE"),
                Act::ExpectSize => ("--expect-size", "EXPECT_SIZE"),
                _ => ("--expect-serial", "EXPECT_SERIAL"),
            };
            (format!("{o} {m}"), format!("{}{o}{r} {}{m}{r}", t.c(BOLD_CYAN), t.c(BOLD_YELLOW)))
        }
    }
}

/// textwrap.wrap(text, width) for help text whose words are all shorter
/// than any width it gets (11 or more).
fn wrap(text: &str, width: i64) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for w in text.split_whitespace() {
        if !line.is_empty() && (line.chars().count() + 1 + w.chars().count()) as i64 > width {
            lines.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(w);
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

/// print_help(): the help, on stdout.
fn print_help() {
    let t = can_colorize(1);
    let width = columns() - 2;
    let max_help_position = 24.min((width - 20).max(4));
    let indent = 2i64;
    let max_len = ACTIONS.iter().map(|&a| invocation(a, &t).0.chars().count() as i64 + indent).max().unwrap_or(0);
    let help_position = (max_len + 2).min(max_help_position);
    let help_width = (width - help_position).max(11);
    let action_width = help_position - indent - 2;
    let format_action = |act: Act| -> String {
        let (plain, colored) = invocation(act, &t);
        let pad = " ".repeat(indent as usize);
        let Some(help) = act.help() else { return format!("{pad}{colored}\n") };
        let (mut out, indent_first) = if plain.chars().count() as i64 <= action_width {
            let padded = format!("{pad}{plain:<w$}  ", w = action_width.max(0) as usize);
            (padded.replacen(&plain, &colored, 1), 0)
        } else {
            (format!("{pad}{colored}\n"), help_position)
        };
        let lines = wrap(help, help_width);
        out.push_str(&format!("{}{}\n", " ".repeat(indent_first as usize), lines[0]));
        for l in &lines[1..] {
            out.push_str(&format!("{}{l}\n", " ".repeat(help_position as usize)));
        }
        out
    };
    let section = |heading: &str, acts: &[Act]| -> String {
        let items: String = acts.iter().map(|&a| format_action(a)).collect();
        format!("\n{}{heading}:{}\n{items}\n", t.c(BOLD_BLUE), t.c(RESET))
    };
    let help = format!(
        "{}{}{}",
        format_usage(&t, width),
        section("positional arguments", &[Act::Action, Act::Disk]),
        section("options", &[Act::Help, Act::Mode, Act::KeyFile, Act::NoEncrypt, Act::ExpectSize, Act::ExpectSerial]),
    );
    crate::out::print_bytes(finish(help).as_bytes());
}

/// ap.error(message): usage and the message on stderr.
pub fn error_text(message: &PyStr) -> Vec<u8> {
    let t = can_colorize(2);
    let mut out = usage_text(&t).into_bytes();
    out.extend_from_slice(format!("{PROG}: {}error:{} {}", t.c(BOLD_MAGENTA), t.c(RESET), t.c(MAGENTA)).as_bytes());
    out.extend_from_slice(&message.stderr_bytes());
    out.extend_from_slice(format!("{}\n", t.c(RESET)).as_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(word: &str, choices: &[&'static str]) -> Option<&'static str> {
        close_match(&PyStr::from(word), choices)
    }

    #[test]
    fn suggestions_as_difflib_makes_them() {
        assert_eq!(close("eras", &MODES), Some("erase"));
        assert_eq!(close("Erase", &MODES), Some("erase"));
        assert_eq!(close("ERASE", &MODES), None);
        assert_eq!(close("along", &MODES), Some("alongside"));
        assert_eq!(close("a", &MODES), None);
        assert_eq!(close("plna", &ACTIONS_CHOICES), Some("plan"));
        assert_eq!(close("p", &ACTIONS_CHOICES), None);
    }

    #[test]
    fn usage_wraps_as_helpformatter_does() {
        let t = Colors { on: false };
        assert_eq!(
            finish(format_usage(&t, 78)),
            "usage: pulsar-install-disk [-h] --mode {alongside,erase}\n                           \
             [--key-file KEY_FILE | --no-encrypt]\n                           \
             [--expect-size EXPECT_SIZE]\n                           \
             [--expect-serial EXPECT_SERIAL]\n                           {plan,apply} disk\n"
        );
    }
}
