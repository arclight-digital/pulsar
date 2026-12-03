//! The Python originals' argparse parsers, as Python 3.15's argparse parses
//! and words them: long options abbreviated to any unique prefix,
//! `--opt=value`, `--`, positionals anywhere among the options, -h/--help
//! with the help and usage wrapped to the terminal's width (COLUMNS, else
//! stdout's terminal, else 80, less 2), and each error's text: required,
//! ambiguous, unrecognized, expected one argument, ignored explicit
//! argument and invalid int value, after the usage, with status 2. Colors
//! are not done: 3.15 colors the help only for a terminal.

use crate::py;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    /// a value; the last one given wins
    Store,
    /// a value per use, collected
    Append,
    /// no value: true when given
    Flag,
}

/// One add_argument().
#[derive(Clone, Debug)]
pub struct Spec {
    /// "--repo", or a positional's name ("line")
    pub name: &'static str,
    pub kind: Kind,
    pub int: bool,
    pub required: bool,
    pub help: Option<&'static str>,
}

pub fn opt(name: &'static str) -> Spec {
    Spec { name, kind: Kind::Store, int: false, required: false, help: None }
}

pub fn pos(name: &'static str) -> Spec {
    Spec { name, kind: Kind::Store, int: false, required: true, help: None }
}

impl Spec {
    pub fn append(mut self) -> Spec {
        self.kind = Kind::Append;
        self
    }
    pub fn flag(mut self) -> Spec {
        self.kind = Kind::Flag;
        self
    }
    pub fn int(mut self) -> Spec {
        self.int = true;
        self
    }
    pub fn required(mut self) -> Spec {
        self.required = true;
        self
    }
    pub fn help(mut self, h: &'static str) -> Spec {
        self.help = Some(h);
        self
    }
    fn positional(&self) -> bool {
        !self.name.starts_with('-')
    }
    /// what the namespace calls it, and the metavar's source
    fn dest(&self) -> String {
        self.name.trim_start_matches('-').replace('-', "_")
    }
    fn metavar(&self) -> String {
        if self.positional() {
            self.name.to_string()
        } else {
            self.dest().to_uppercase()
        }
    }
    /// the name an error gives it
    fn shown(&self) -> String {
        self.name.to_string()
    }
}

/// What the parse gave.
#[derive(Debug, Default, Clone)]
pub struct Parsed {
    pub values: std::collections::HashMap<String, Vec<String>>,
    pub flags: std::collections::HashSet<String>,
}

impl Parsed {
    /// the last value given for a Store, or None
    pub fn get(&self, name: &str) -> Option<&str> {
        self.values.get(name).and_then(|v| v.last()).map(String::as_str)
    }
    /// the value where the original tests its truth (`if a.prep:`, `a.tag
    /// or ...`): None when absent or empty
    pub fn set(&self, name: &str) -> Option<&str> {
        self.get(name).filter(|s| !s.is_empty())
    }
    pub fn all(&self, name: &str) -> &[String] {
        self.values.get(name).map_or(&[], Vec::as_slice)
    }
    pub fn flag(&self, name: &str) -> bool {
        self.flags.contains(name)
    }
    /// an int-typed value, in range of i64 (a bigger one saturates)
    pub fn int(&self, name: &str) -> Option<i64> {
        self.get(name).map(to_i64)
    }
    pub fn ints(&self, name: &str) -> Vec<i64> {
        self.all(name).iter().map(|s| to_i64(s)).collect()
    }
}

fn to_i64(s: &str) -> i64 {
    s.parse().unwrap_or(if s.starts_with('-') { i64::MIN } else { i64::MAX })
}

/// How a parse ended early: the help (stdout, status 0), or an error
/// (usage and message on stderr, status 2).
#[derive(Debug, PartialEq)]
pub enum Stop {
    Help(String),
    Error(String),
}

pub struct Parser {
    pub prog: &'static str,
    pub specs: Vec<Spec>,
}

/// _negative_number_matcher
fn looks_negative(s: &str) -> bool {
    let Some(rest) = s.strip_prefix('-') else { return false };
    let digit = |c: char| py::decimal(c).is_some();
    if !rest.is_empty() && rest.chars().all(digit) {
        return true;
    }
    match rest.split_once('.') {
        Some((a, b)) => a.chars().all(digit) && !b.is_empty() && b.chars().all(digit),
        None => false,
    }
}

enum Class {
    /// a value or a positional
    A,
    /// an option: its spec (None: unknown) and an explicit `=value`
    O(Option<usize>, Option<String>, String),
    /// `--`
    Dashes,
}

impl Parser {
    fn options(&self) -> Vec<(String, Option<usize>)> {
        // '-h' and '--help' come first, as add_help puts them
        let mut v = vec![("-h".to_string(), None), ("--help".to_string(), None)];
        for (i, s) in self.specs.iter().enumerate() {
            if !s.positional() {
                v.push((s.name.to_string(), Some(i)));
            }
        }
        v
    }

    /// _parse_optional: what one argument is. Err is an error's message.
    fn classify(&self, arg: &str) -> Result<Class, String> {
        if arg.is_empty() || !arg.starts_with('-') {
            return Ok(Class::A);
        }
        let opts = self.options();
        let found = |name: &str| opts.iter().find(|(n, _)| n == name).map(|(n, i)| (n.clone(), *i));
        // a Some(None) spec is -h/--help: usize::MAX stands for it
        let id = |i: Option<usize>| Some(i.unwrap_or(usize::MAX));
        if let Some((n, i)) = found(arg) {
            return Ok(Class::O(id(i), None, n));
        }
        if arg.chars().count() == 1 {
            return Ok(Class::A);
        }
        if let Some((name, value)) = arg.split_once('=') {
            if let Some((n, i)) = found(name) {
                return Ok(Class::O(id(i), Some(value.to_string()), n));
            }
        }
        // abbreviations
        let mut tuples: Vec<(String, Option<usize>, Option<String>)> = Vec::new();
        if arg.starts_with("--") {
            let (prefix, explicit) = match arg.split_once('=') {
                Some((p, v)) => (p, Some(v.to_string())),
                None => (arg, None),
            };
            for (n, i) in &opts {
                if n.starts_with(prefix) {
                    tuples.push((n.clone(), *i, explicit.clone()));
                }
            }
        } else {
            let short: String = arg.chars().take(2).collect();
            let rest: String = arg.chars().skip(2).collect();
            for (n, i) in &opts {
                if *n == short {
                    tuples.push((n.clone(), *i, Some(rest.clone())));
                } else if n.starts_with(arg) {
                    tuples.push((n.clone(), *i, None));
                }
            }
        }
        if tuples.len() > 1 {
            let names: Vec<&str> = tuples.iter().map(|t| t.0.as_str()).collect();
            return Err(format!("ambiguous option: {arg} could match {}", names.join(", ")));
        }
        if let Some((n, i, explicit)) = tuples.pop() {
            return Ok(Class::O(id(i), explicit, n));
        }
        if looks_negative(arg) || arg.contains(' ') {
            return Ok(Class::A);
        }
        Ok(Class::O(None, None, arg.to_string()))
    }

    fn convert(&self, s: &Spec, v: &str) -> Result<String, String> {
        if !s.int {
            return Ok(v.to_string());
        }
        py::int(v).ok_or_else(|| format!("argument {}: invalid int value: {}", s.shown(), py::repr(v)))
    }

    pub fn parse(&self, argv: &[String]) -> Result<Parsed, Stop> {
        self.parse_inner(argv).map_err(|e| match e {
            Stop::Error(m) => Stop::Error(format!("{}{}: error: {m}\n", self.usage(), self.prog)),
            h => h,
        })
    }

    fn parse_inner(&self, argv: &[String]) -> Result<Parsed, Stop> {
        let mut classes = Vec::with_capacity(argv.len());
        let mut after_dashes = false;
        for a in argv {
            if after_dashes {
                classes.push(Class::A);
            } else if a == "--" {
                after_dashes = true;
                classes.push(Class::Dashes);
            } else {
                classes.push(self.classify(a).map_err(Stop::Error)?);
            }
        }
        let positionals: Vec<usize> = (0..self.specs.len()).filter(|&i| self.specs[i].positional()).collect();
        let mut next_pos = 0;
        let mut out = Parsed::default();
        let mut seen = std::collections::HashSet::new();
        let mut extras: Vec<String> = Vec::new();
        let mut dashes_dropped = false;
        let mut i = 0;
        while i < argv.len() {
            match &classes[i] {
                Class::Dashes => {
                    // the first `--` goes; any later one is a value
                    if dashes_dropped {
                        if let Some(&p) = positionals.get(next_pos) {
                            let s = &self.specs[p];
                            let v = self.convert(s, &argv[i]).map_err(Stop::Error)?;
                            out.values.entry(s.dest()).or_default().push(v);
                            seen.insert(p);
                            next_pos += 1;
                        } else {
                            extras.push(argv[i].clone());
                        }
                    }
                    dashes_dropped = true;
                    i += 1;
                }
                Class::A => {
                    if let Some(&p) = positionals.get(next_pos) {
                        let s = &self.specs[p];
                        let v = self.convert(s, &argv[i]).map_err(Stop::Error)?;
                        out.values.entry(s.dest()).or_default().push(v);
                        seen.insert(p);
                        next_pos += 1;
                    } else {
                        extras.push(argv[i].clone());
                    }
                    i += 1;
                }
                Class::O(None, _, _) => {
                    extras.push(argv[i].clone());
                    i += 1;
                }
                Class::O(Some(id), explicit, shown) => {
                    if *id == usize::MAX {
                        if let Some(e) = explicit {
                            return Err(Stop::Error(format!(
                                "argument -h/--help: ignored explicit argument {}",
                                py::repr(e)
                            )));
                        }
                        return Err(Stop::Help(self.help()));
                    }
                    let s = &self.specs[*id];
                    let _ = shown;
                    if s.kind == Kind::Flag {
                        if let Some(e) = explicit {
                            return Err(Stop::Error(format!(
                                "argument {}: ignored explicit argument {}",
                                s.shown(),
                                py::repr(e)
                            )));
                        }
                        out.flags.insert(s.dest());
                        seen.insert(*id);
                        i += 1;
                        continue;
                    }
                    let value = match explicit {
                        Some(e) => {
                            i += 1;
                            e.clone()
                        }
                        None => {
                            if i + 1 < argv.len() && matches!(classes[i + 1], Class::A) {
                                i += 2;
                                argv[i - 1].clone()
                            } else {
                                return Err(Stop::Error(format!("argument {}: expected one argument", s.shown())));
                            }
                        }
                    };
                    let v = self.convert(s, &value).map_err(Stop::Error)?;
                    let e = out.values.entry(s.dest()).or_default();
                    if s.kind == Kind::Store {
                        e.clear();
                    }
                    e.push(v);
                    seen.insert(*id);
                }
            }
        }
        let missing: Vec<String> = self
            .specs
            .iter()
            .enumerate()
            .filter(|(i, s)| s.required && !seen.contains(i))
            .map(|(_, s)| s.shown())
            .collect();
        if !missing.is_empty() {
            return Err(Stop::Error(format!("the following arguments are required: {}", missing.join(", "))));
        }
        if !extras.is_empty() {
            return Err(Stop::Error(format!("unrecognized arguments: {}", extras.join(" "))));
        }
        Ok(out)
    }

    fn width() -> usize {
        let cols = std::env::var("COLUMNS").ok().and_then(|c| c.trim().parse::<i64>().ok()).unwrap_or(0);
        let cols = if cols > 0 {
            cols
        } else {
            // SAFETY: TIOCGWINSZ fills the winsize it is given
            unsafe {
                let mut ws: libc::winsize = std::mem::zeroed();
                if libc::ioctl(1, libc::TIOCGWINSZ, &mut ws) == 0 && ws.ws_col > 0 {
                    ws.ws_col as i64
                } else {
                    80
                }
            }
        };
        (cols - 2).max(0) as usize
    }

    fn usage_parts(&self) -> (Vec<String>, Vec<String>) {
        let mut opt_parts = vec!["[-h]".to_string()];
        let mut pos_parts = Vec::new();
        for s in &self.specs {
            if s.positional() {
                pos_parts.push(s.name.to_string());
                continue;
            }
            let body = if s.kind == Kind::Flag { s.name.to_string() } else { format!("{} {}", s.name, s.metavar()) };
            opt_parts.push(if s.required { body } else { format!("[{body}]") });
        }
        (opt_parts, pos_parts)
    }

    /// format_usage(): "usage: ...\n"
    pub fn usage(&self) -> String {
        format!("usage: {}\n", self.usage_body(Self::width()))
    }

    fn usage_body(&self, text_width: usize) -> String {
        let prog = self.prog;
        let prefix = "usage: ";
        let (opt_parts, pos_parts) = self.usage_parts();
        let all: Vec<String> = opt_parts.iter().chain(pos_parts.iter()).cloned().collect();
        let action_usage = all.join(" ");
        let usage = if action_usage.is_empty() { prog.to_string() } else { format!("{prog} {action_usage}") };
        if prefix.len() + usage.chars().count() <= text_width {
            return usage;
        }
        let get_lines = |parts: &[String], indent: &str, prefix: Option<&str>| -> Vec<String> {
            let mut lines = Vec::new();
            let mut line: Vec<&str> = Vec::new();
            let indent_len = indent.chars().count();
            let mut line_len = match prefix {
                Some(p) => p.chars().count() as i64 - 1,
                None => indent_len as i64 - 1,
            };
            for part in parts {
                let plen = part.chars().count() as i64;
                if line_len + 1 + plen > text_width as i64 && !line.is_empty() {
                    lines.push(format!("{indent}{}", line.join(" ")));
                    line.clear();
                    line_len = indent_len as i64 - 1;
                }
                line.push(part);
                line_len += plen + 1;
            }
            if !line.is_empty() {
                lines.push(format!("{indent}{}", line.join(" ")));
            }
            if prefix.is_some() && !lines.is_empty() {
                lines[0] = py::from_char(&lines[0], indent_len).to_string();
            }
            lines
        };
        let lines: Vec<String> = if (prefix.len() + prog.len()) as f64 <= 0.75 * text_width as f64 {
            let indent = " ".repeat(prefix.len() + prog.len() + 1);
            let mut first = vec![prog.to_string()];
            if !opt_parts.is_empty() {
                first.extend(opt_parts.iter().cloned());
                let mut l = get_lines(&first, &indent, Some(prefix));
                l.extend(get_lines(&pos_parts, &indent, None));
                l
            } else if !pos_parts.is_empty() {
                first.extend(pos_parts.iter().cloned());
                get_lines(&first, &indent, Some(prefix))
            } else {
                vec![prog.to_string()]
            }
        } else {
            let indent = " ".repeat(prefix.len());
            let parts: Vec<String> = opt_parts.iter().chain(pos_parts.iter()).cloned().collect();
            let mut l = get_lines(&parts, &indent, None);
            if l.len() > 1 {
                l = get_lines(&opt_parts, &indent, None);
                l.extend(get_lines(&pos_parts, &indent, None));
            }
            let mut out = vec![prog.to_string()];
            out.extend(l);
            out
        };
        lines.join("\n")
    }

    /// format_help()
    pub fn help(&self) -> String {
        let width = Self::width();
        let max_help_position = 24usize.min(width.saturating_sub(20).max(4));
        let mut rows: Vec<(String, Option<&str>)> = Vec::new();
        let mut pos_rows = Vec::new();
        rows.push(("-h, --help".to_string(), Some("show this help message and exit")));
        for s in &self.specs {
            if s.positional() {
                pos_rows.push((s.name.to_string(), s.help));
            } else if s.kind == Kind::Flag {
                rows.push((s.name.to_string(), s.help));
            } else {
                rows.push((format!("{} {}", s.name, s.metavar()), s.help));
            }
        }
        let max_len = rows.iter().chain(pos_rows.iter()).map(|(inv, _)| inv.chars().count() + 2).max().unwrap_or(0);
        let help_position = (max_len + 2).min(max_help_position);
        let help_width = width.saturating_sub(help_position).max(11);
        let action_width = help_position.saturating_sub(4);
        let section = |title: &str, rows: &[(String, Option<&str>)]| -> String {
            let mut out = format!("{title}:\n");
            for (inv, help) in rows {
                match help {
                    None => out.push_str(&format!("  {inv}\n")),
                    Some(h) => {
                        let lines = wrap(h, help_width);
                        if inv.chars().count() <= action_width {
                            out.push_str(&format!("  {inv:<action_width$}  {}\n", lines[0]));
                        } else {
                            out.push_str(&format!("  {inv}\n{}{}\n", " ".repeat(help_position), lines[0]));
                        }
                        for l in &lines[1..] {
                            out.push_str(&format!("{}{l}\n", " ".repeat(help_position)));
                        }
                    }
                }
            }
            out
        };
        let mut out = format!("usage: {}\n\n", self.usage_body(width));
        if !pos_rows.is_empty() {
            out.push_str(&section("positional arguments", &pos_rows));
            out.push('\n');
        }
        out.push_str(&section("options", &rows));
        out
    }
}

/// A letter as textwrap's pattern has it ([^\d\W]).
fn letter(c: Option<char>) -> bool {
    c.is_some_and(|c| c.is_alphabetic() || (c == '_'))
}

/// textwrap's chunks of a word: broken after a hyphen between letters
/// ("boot-check" is "boot-", "check"), as its wordsep_re splits.
fn word_chunks(word: &str) -> Vec<String> {
    let cs: Vec<char> = word.chars().collect();
    let mut out = Vec::new();
    let mut start = 0;
    for i in 0..cs.len() {
        if cs[i] != '-' || i == 0 {
            continue;
        }
        let at = |k: isize| -> Option<char> {
            let j = i as isize + k;
            (j >= 0).then(|| cs.get(j as usize).copied()).flatten()
        };
        // (?<=lt{2}-) | (?<=lt-lt-), then (?= lt -? lt)
        let before = (letter(at(-1)) && letter(at(-2))) || (letter(at(-1)) && at(-2) == Some('-') && letter(at(-3)));
        let after = letter(at(1)) && (letter(at(2)) || (at(2) == Some('-') && letter(at(3))));
        if before && after && i + 1 > start {
            out.push(cs[start..=i].iter().collect());
            start = i + 1;
        }
    }
    if start < cs.len() {
        out.push(cs[start..].iter().collect());
    }
    out
}

/// textwrap.wrap(text, width) for help text: whitespace runs collapsed,
/// chunks packed greedily (a hyphenated word may break after its hyphen),
/// a chunk longer than the width broken.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut chunks: Vec<String> = Vec::new();
    for (k, word) in py::split_ws(text).into_iter().enumerate() {
        if k > 0 {
            chunks.push(" ".into());
        }
        chunks.extend(word_chunks(word));
    }
    chunks.reverse();
    let len = |s: &str| s.chars().count();
    let mut lines: Vec<String> = Vec::new();
    while !chunks.is_empty() {
        let mut cur: Vec<String> = Vec::new();
        let mut cur_len = 0;
        if !lines.is_empty() && chunks.last().is_some_and(|c| c.trim().is_empty()) {
            chunks.pop();
        }
        while let Some(c) = chunks.last() {
            if cur_len + len(c) <= width {
                cur_len += len(c);
                cur.push(chunks.pop().unwrap());
            } else {
                break;
            }
        }
        if chunks.last().is_some_and(|c| len(c) > width) {
            // _handle_long_word
            let space_left = if width < 1 { 1 } else { width - cur_len };
            let chunk: Vec<char> = chunks.last().unwrap().chars().collect();
            let mut end = space_left;
            if chunk.len() > space_left {
                if let Some(h) = chunk[..space_left.min(chunk.len())].iter().rposition(|&c| c == '-') {
                    if h > 0 && chunk[..h].iter().any(|&c| c != '-') {
                        end = h + 1;
                    }
                }
            }
            cur.push(chunk[..end.min(chunk.len())].iter().collect());
            *chunks.last_mut().unwrap() = chunk[end.min(chunk.len())..].iter().collect();
            if chunks.last().is_some_and(|c| c.is_empty()) {
                chunks.pop();
            }
        }
        if cur.last().is_some_and(|c| c.trim().is_empty()) {
            cur.pop();
        }
        if !cur.is_empty() {
            lines.push(cur.concat());
        }
    }
    if lines.is_empty() {
        lines.push(String::new());
    }
    lines
}

/// Parse, or print the help (exit 0) or the error (exit 2).
pub fn parse_or_exit(p: &Parser, argv: &[String]) -> Parsed {
    match p.parse(argv) {
        Ok(a) => a,
        Err(Stop::Help(h)) => {
            print!("{h}");
            crate::flush();
            std::process::exit(0);
        }
        Err(Stop::Error(e)) => {
            crate::flush();
            eprint!("{e}");
            std::process::exit(2);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_step() -> Parser {
        Parser {
            prog: "run-step",
            specs: vec![
                pos("containerfile"),
                pos("line").int(),
                opt("--image"),
                opt("--build-arg").append(),
                opt("--after").append().int(),
                opt("--repo"),
                opt("--shell").flag().help("a shell in the prepared container instead"),
                opt("--secret").append().help("ID=FILE: the file a secret mount gets"),
                opt("--pod"),
                opt("--volume").append(),
                opt("--prep").help("a command run first, in the container"),
                opt("--check").help("a command run after the step passes, in the container"),
                opt("--no-copies").flag().help("replay no COPY (a base step, which a build runs before any)"),
            ],
        }
    }

    fn err(a: &[&str]) -> String {
        let argv: Vec<String> = a.iter().map(|s| s.to_string()).collect();
        match run_step().parse_inner(&argv) {
            Err(Stop::Error(e)) => e,
            other => panic!("{other:?}"),
        }
    }

    fn ok(a: &[&str]) -> Parsed {
        let argv: Vec<String> = a.iter().map(|s| s.to_string()).collect();
        run_step().parse_inner(&argv).unwrap()
    }

    #[test]
    fn errors_as_argparse_words_them() {
        assert_eq!(err(&[]), "the following arguments are required: containerfile, line");
        assert_eq!(err(&["C"]), "the following arguments are required: line");
        assert_eq!(err(&["C", "x"]), "argument line: invalid int value: 'x'");
        assert_eq!(err(&["C", "1", "--p"]), "ambiguous option: --p could match --pod, --prep");
        assert_eq!(err(&["C", "1", "--pr"]), "argument --prep: expected one argument");
        assert_eq!(err(&["C", "1", "--shell=1"]), "argument --shell: ignored explicit argument '1'");
        assert_eq!(err(&["C", "1", "extra", "more"]), "unrecognized arguments: extra more");
        assert_eq!(err(&["C", "1", "--zz"]), "unrecognized arguments: --zz");
        assert_eq!(err(&["C", "1", "--after", "-x"]), "argument --after: expected one argument");
        assert_eq!(err(&["--after=3", "C", "1", "--after", "0x"]), "argument --after: invalid int value: '0x'");
    }

    #[test]
    fn values_as_argparse_reads_them() {
        let a = ok(&["--after", "-1", "C", "--repo=/r", "3", "--after", "2", "--sh", "--build-arg", "A=1"]);
        assert_eq!(a.ints("after"), [-1, 2]);
        assert_eq!(a.get("containerfile"), Some("C"));
        assert_eq!(a.int("line"), Some(3));
        assert_eq!(a.get("repo"), Some("/r"));
        assert!(a.flag("shell"));
        assert_eq!(a.all("build_arg"), ["A=1"]);
        let a = ok(&["C", "--", "3"]);
        assert_eq!(a.int("line"), Some(3));
        let a = ok(&["C", "1", "--prep", "echo a b"]);
        assert_eq!(a.get("prep"), Some("echo a b"));
        let a = ok(&["C", "1", "--check", "-x y"]);
        assert_eq!(a.get("check"), Some("-x y"));
    }

    #[test]
    fn wraps_as_textwrap_does() {
        assert_eq!(
            wrap("the infra checkout boot-check takes the gate scripts from", 24),
            ["the infra checkout boot-", "check takes the gate", "scripts from"]
        );
        // Python 3.15's textwrap.wrap for each
        assert_eq!(wrap("a-b x9-y abc-1", 3), ["a-b", "x9-", "y a", "bc-", "1"]);
        assert_eq!(wrap("averyveryverylongword", 8), ["averyver", "yverylon", "gword"]);
        assert_eq!(
            wrap("xx-yy-zz long-hyphenated-words-here ok", 7),
            ["xx-yy-", "zz", "long-hy", "phenate", "d-", "words-", "here ok"]
        );
        assert_eq!(wrap("aaaa-bbbbbbbbbb", 6), ["aaaa-b", "bbbbbb", "bbb"]);
    }

    #[test]
    fn help_as_argparse_lays_it_out() {
        std::env::set_var("COLUMNS", "80");
        let h = run_step().help();
        let want = "usage: run-step [-h] [--image IMAGE] [--build-arg BUILD_ARG] [--after AFTER]
                [--repo REPO] [--shell] [--secret SECRET] [--pod POD]
                [--volume VOLUME] [--prep PREP] [--check CHECK] [--no-copies]
                containerfile line

positional arguments:
  containerfile
  line

options:
  -h, --help            show this help message and exit
  --image IMAGE
  --build-arg BUILD_ARG
  --after AFTER
  --repo REPO
  --shell               a shell in the prepared container instead
  --secret SECRET       ID=FILE: the file a secret mount gets
  --pod POD
  --volume VOLUME
  --prep PREP           a command run first, in the container
  --check CHECK         a command run after the step passes, in the container
  --no-copies           replay no COPY (a base step, which a build runs before
                        any)
";
        assert_eq!(h, want);
    }
}
