//! The command line as the original's argparse read it: the same
//! subcommands and options, prefixes of a long option (`--dry` for
//! `--dry-run`, an ambiguous one refused), `--opt=value`, `--` ending the
//! options, an option's value never taken from something that looks like
//! an option, positionals filled as argparse fills them around options
//! (its pattern matching, ported), the last of a repeated option winning,
//! --restart and --no-restart exclusive, and every usage error worded and
//! placed as argparse words it (the usage, then "prog: error: ...", on
//! stderr, status 2), an invalid choice with Python 3.15's "maybe you
//! meant" (difflib's closest match, suggest_on_error). The help and usage
//! texts are argparse's own output for an 80-column, colourless stream
//! (src/help), which is what a pipe, a unit or a log gets; on a terminal of
//! another width argparse wrapped them to that width (and Python 3.14 and
//! later colour them there).
//!
//! The arguments are Python strings (PyStr): bytes that aren't UTF-8 come
//! in as U+DC80..U+DCFF, as sys.argv has them, so a path keeps its bytes
//! and a message shows them as stderr's backslashreplace does.

use crate::pystr::PyStr;
use crate::sys;
use regex::Regex;
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq)]
enum Nargs {
    Zero,
    One,
    Optional,
    ZeroOrMore,
    Parser,
}

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Help,
    Store,
    StoreTrue,
    StoreConst(&'static str),
    Append,
    Sub,
}

struct Action {
    strings: Vec<&'static str>,
    dest: &'static str,
    nargs: Nargs,
    kind: Kind,
    choices: Option<Vec<&'static str>>,
    required: bool,
    group: Option<u8>,
}

impl Action {
    fn name(&self) -> String {
        if !self.strings.is_empty() {
            self.strings.join("/")
        } else {
            self.dest.to_string()
        }
    }
}

fn help() -> Action {
    Action { strings: vec!["-h", "--help"], dest: "help", nargs: Nargs::Zero, kind: Kind::Help, choices: None, required: false, group: None }
}

fn opt(s: &'static str, dest: &'static str, kind: Kind) -> Action {
    let nargs = match kind {
        Kind::Store | Kind::Append => Nargs::One,
        _ => Nargs::Zero,
    };
    Action { strings: vec![s], dest, nargs, kind, choices: None, required: false, group: None }
}

fn pos(dest: &'static str, nargs: Nargs) -> Action {
    Action {
        strings: vec![],
        dest,
        nargs,
        kind: if nargs == Nargs::Parser { Kind::Sub } else { Kind::Store },
        choices: None,
        required: matches!(nargs, Nargs::One | Nargs::Parser),
        group: None,
    }
}

fn choices(mut a: Action, c: &[&'static str]) -> Action {
    a.choices = Some(c.to_vec());
    a
}

pub const COMMANDS: [&str; 18] = [
    "set", "list", "restart-apps", "config", "audit", "notice", "init", "next", "prev", "bg-next", "login-account",
    "follow-scheme", "window-glass", "current", "revert", "targets", "render", "import",
];

/// What each parser takes, in the order the original added it.
fn actions(cmd: &str) -> Vec<Action> {
    let mut a = vec![help()];
    match cmd {
        "" => a.push(choices(pos("cmd", Nargs::Parser), &COMMANDS)),
        "set" => {
            a.push(pos("theme", Nargs::One));
            a.push(choices(opt("--variant", "variant", Kind::Store), &["both", "dark", "light"]));
            a.push(opt("--only", "only", Kind::Store));
            a.push(opt("--with", "extra", Kind::Store));
            a.push(opt("--without", "without", Kind::Store));
            a.push(opt("--dry-run", "dry_run", Kind::StoreTrue));
            let mut r = opt("--restart", "restart", Kind::StoreConst("restart"));
            r.group = Some(0);
            a.push(r);
            let mut n = opt("--no-restart", "restart", Kind::StoreConst("note"));
            n.group = Some(0);
            a.push(n);
        }
        "restart-apps" => {
            a.push(opt("--yes", "yes", Kind::StoreTrue));
            a.push(opt("--json", "json", Kind::StoreTrue));
            a.push(opt("--ids", "ids", Kind::Store));
        }
        "config" => {
            a.push(pos("key", Nargs::Optional));
            a.push(pos("value", Nargs::Optional));
        }
        "audit" => a.push(pos("themes", Nargs::ZeroOrMore)),
        "init" => {
            a.push(opt("--theme", "theme", Kind::Store));
            a.push(opt("--force", "force", Kind::StoreTrue));
        }
        "window-glass" => {
            a.push(opt("--if-stale", "if_stale", Kind::StoreTrue));
            a.push(opt("--login", "login", Kind::StoreTrue));
        }
        "revert" => a.push(choices(opt("--to", "to", Kind::Store), &["stock", "image"])),
        "render" => {
            a.push(pos("theme", Nargs::One));
            a.push(pos("out", Nargs::One));
        }
        "import" => {
            a.push(choices(pos("kind", Nargs::One), &["base16"]));
            a.push(pos("src", Nargs::One));
            a.push(opt("--name", "name", Kind::Store));
            a.push(opt("--accent", "accent", Kind::Store));
            a.push(opt("--into", "into", Kind::Store));
            a.push(opt("--set", "set", Kind::Append));
        }
        _ => {}
    }
    a
}

fn help_text(cmd: &str) -> &'static str {
    match cmd {
        "" => include_str!("help/top.txt"),
        "set" => include_str!("help/set.txt"),
        "list" => include_str!("help/list.txt"),
        "restart-apps" => include_str!("help/restart-apps.txt"),
        "config" => include_str!("help/config.txt"),
        "audit" => include_str!("help/audit.txt"),
        "notice" => include_str!("help/notice.txt"),
        "init" => include_str!("help/init.txt"),
        "next" => include_str!("help/next.txt"),
        "prev" => include_str!("help/prev.txt"),
        "bg-next" => include_str!("help/bg-next.txt"),
        "login-account" => include_str!("help/login-account.txt"),
        "follow-scheme" => include_str!("help/follow-scheme.txt"),
        "window-glass" => include_str!("help/window-glass.txt"),
        "current" => include_str!("help/current.txt"),
        "revert" => include_str!("help/revert.txt"),
        "targets" => include_str!("help/targets.txt"),
        "render" => include_str!("help/render.txt"),
        _ => include_str!("help/import.txt"),
    }
}

/// format_usage(): the help's first block
fn usage(cmd: &str) -> String {
    let h = help_text(cmd);
    let end = h.find("\n\n").map_or(h.len(), |i| i + 1);
    h[..end].to_string()
}

fn prog(cmd: &str) -> String {
    if cmd.is_empty() {
        "pulsar theme".into()
    } else {
        format!("pulsar theme {cmd}")
    }
}

/// parser.error(msg): usage and message on stderr, status 2
fn error(cmd: &str, msg: &PyStr) -> ! {
    let code = sys::final_flush(2);
    let mut s = usage(cmd);
    s.push_str(&format!("{}: error: {}", prog(cmd), msg.err()));
    sys::eprint(&s);
    std::process::exit(code)
}

fn errs(cmd: &str, msg: &str) -> ! {
    error(cmd, &PyStr::from(msg))
}

/// difflib.get_close_matches(word, possibilities, n=1): the closest, if any
/// scores 0.6 or more (ties go to the greater string, as max() of
/// (score, string) pairs breaks them)
pub fn closest(word: &PyStr, possibilities: &[&str]) -> Option<String> {
    let mut best: Option<(f64, PyStr)> = None;
    for x in possibilities {
        let a = PyStr::from(*x);
        let r = ratio(&a.0, &word.0);
        if r >= 0.6 && best.as_ref().is_none_or(|(br, bx)| r > *br || (r == *br && a.0 > bx.0)) {
            best = Some((r, a));
        }
    }
    best.map(|(_, x)| x.lossy())
}

/// SequenceMatcher(None, a, b).ratio(): its autojunk heuristic, its
/// longest-match search and the matching blocks it adds up
fn ratio(a: &[u32], b: &[u32]) -> f64 {
    let mut b2j: HashMap<u32, Vec<usize>> = HashMap::new();
    for (j, &e) in b.iter().enumerate() {
        b2j.entry(e).or_default().push(j);
    }
    if b.len() >= 200 {
        let ntest = b.len() / 100 + 1;
        b2j.retain(|_, v| v.len() <= ntest);
    }
    let longest = |alo: usize, ahi: usize, blo: usize, bhi: usize| -> (usize, usize, usize) {
        let (mut besti, mut bestj, mut bestsize) = (alo, blo, 0);
        let mut j2len: HashMap<usize, usize> = HashMap::new();
        for i in alo..ahi {
            let mut newj2len = HashMap::new();
            for &j in b2j.get(&a[i]).map(Vec::as_slice).unwrap_or(&[]) {
                if j < blo {
                    continue;
                }
                if j >= bhi {
                    break;
                }
                let k = j.checked_sub(1).and_then(|p| j2len.get(&p)).copied().unwrap_or(0) + 1;
                newj2len.insert(j, k);
                if k > bestsize {
                    besti = i + 1 - k;
                    bestj = j + 1 - k;
                    bestsize = k;
                }
            }
            j2len = newj2len;
        }
        // no junk: these extend over the "popular" elements autojunk dropped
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
    let length = a.len() + b.len();
    if length == 0 {
        1.0
    } else {
        2.0 * matches as f64 / length as f64
    }
}

#[derive(Clone, Debug, Default)]
pub struct Args {
    pub cmd: String,
    pub vals: HashMap<&'static str, Val>,
}

#[derive(Clone, Debug)]
pub enum Val {
    Str(PyStr),
    Bool(bool),
    List(Vec<PyStr>),
}

impl Args {
    /// an argument as Python had it
    pub fn py(&self, k: &str) -> Option<PyStr> {
        match self.vals.get(k) {
            Some(Val::Str(s)) => Some(s.clone()),
            _ => None,
        }
    }

    /// one that is a choice or a constant, so plain text
    pub fn str(&self, k: &str) -> Option<String> {
        self.py(k).map(|s| s.lossy())
    }

    pub fn flag(&self, k: &str) -> bool {
        matches!(self.vals.get(k), Some(Val::Bool(true)))
    }

    pub fn list(&self, k: &str) -> Option<Vec<PyStr>> {
        match self.vals.get(k) {
            Some(Val::List(l)) => Some(l.clone()),
            _ => None,
        }
    }
}

type Tuple = (Option<usize>, String, Option<String>, Option<PyStr>);

/// _parse_optional: None for a positional, else the candidate actions
fn parse_optional(acts: &[Action], s: &PyStr) -> Option<Vec<Tuple>> {
    if s.is_empty() || !s.starts_with("-") {
        return None;
    }
    let strings: Vec<(&str, usize)> =
        acts.iter().enumerate().flat_map(|(i, a)| a.strings.iter().map(move |o| (*o, i))).collect();
    if let Some((o, i)) = strings.iter().find(|(o, _)| s.is(o)) {
        return Some(vec![(Some(*i), o.to_string(), None, None)]);
    }
    if s.len() == 1 {
        return None;
    }
    let eq = s.0.iter().position(|&c| c == '=' as u32);
    let (prefix, sep, ea) = match eq {
        Some(k) => (PyStr(s.0[..k].to_vec()), Some("=".to_string()), Some(PyStr(s.0[k + 1..].to_vec()))),
        None => (s.clone(), None, None),
    };
    if sep.is_some() {
        if let Some((o, i)) = strings.iter().find(|(o, _)| prefix.is(o)) {
            return Some(vec![(Some(*i), o.to_string(), sep, ea)]);
        }
    }
    let mut result = Vec::new();
    let opt_starts = |o: &str, p: &PyStr| PyStr::from(o).0.starts_with(&p.0);
    if s.0[1] == '-' as u32 {
        for (o, i) in &strings {
            if opt_starts(o, &prefix) {
                result.push((Some(*i), o.to_string(), sep.clone(), ea.clone()));
            }
        }
    } else {
        let short = PyStr(s.0[..2].to_vec());
        let short_ea = PyStr(s.0[2..].to_vec());
        for (o, i) in &strings {
            if short.is(o) {
                result.push((Some(*i), o.to_string(), Some(String::new()), Some(short_ea.clone())));
            } else if opt_starts(o, &prefix) {
                result.push((Some(*i), o.to_string(), sep.clone(), ea.clone()));
            }
        }
    }
    if !result.is_empty() {
        return Some(result);
    }
    // Python 3.13 and later: anything starting like a negative number
    // (and no option here looks like one) is a positional
    let neg = Regex::new(r"^-\.?\d").unwrap();
    if neg.is_match(&s.lossy()) {
        return None;
    }
    if s.0.contains(&(' ' as u32)) {
        return None;
    }
    Some(vec![(None, s.lossy(), None, None)])
}

fn nargs_pattern(a: &Action) -> &'static str {
    let option = !a.strings.is_empty();
    match (a.nargs, option) {
        (Nargs::Zero, true) => "()",
        (Nargs::One, true) => "([A])",
        (Nargs::One, false) => "(-*A-*)",
        (Nargs::Optional, false) => "(-*A?-*)",
        (Nargs::ZeroOrMore, false) => "(-*[A-]*)",
        (Nargs::Parser, false) => "(-*A[-AO]*)",
        _ => "()",
    }
}

/// Parse `argv` for parser `cmd`; the extras argparse leaves unrecognised.
fn parse_known(cmd: &str, argv: &[PyStr], out: &mut Args) -> Vec<PyStr> {
    let acts = actions(cmd);
    // the pattern: O an option, A an argument, - the first "--"
    let mut pattern = String::new();
    let mut opts: HashMap<usize, Vec<Tuple>> = HashMap::new();
    let mut dashed = false;
    for (i, s) in argv.iter().enumerate() {
        if dashed {
            pattern.push('A');
        } else if s.is("--") {
            pattern.push('-');
            dashed = true;
        } else {
            match parse_optional(&acts, s) {
                None => pattern.push('A'),
                Some(t) => {
                    opts.insert(i, t);
                    pattern.push('O');
                }
            }
        }
    }
    let mut seen: Vec<usize> = Vec::new();
    let mut seen_non_default: Vec<usize> = Vec::new();
    let mut extras: Vec<PyStr> = Vec::new();
    let mut positionals: Vec<usize> = (0..acts.len()).filter(|&i| acts[i].strings.is_empty()).collect();

    let mut take = |out: &mut Args, extras: &mut Vec<PyStr>, ai: usize, args: Vec<PyStr>, seen: &mut Vec<usize>, snd: &mut Vec<usize>| {
        let a = &acts[ai];
        seen.push(ai);
        // _get_values
        let check = |v: &PyStr| {
            if let Some(c) = &a.choices {
                if !c.iter().any(|x| v.is(x)) {
                    let list = c.iter().map(|x| PyStr::from(*x).repr()).collect::<Vec<_>>().join(", ");
                    let maybe = match closest(v, c) {
                        Some(m) => format!(", maybe you meant {}?", PyStr::from(m).repr()),
                        None => String::new(),
                    };
                    errs(cmd, &format!("argument {}: invalid choice: {}{maybe} (choose from {list})", a.name(), v.repr()));
                }
            }
        };
        if !args.is_empty() || !a.strings.is_empty() {
            snd.push(ai);
            if let Some(g) = a.group {
                for (j, other) in acts.iter().enumerate() {
                    if j != ai && other.group == Some(g) && snd.contains(&j) {
                        errs(cmd, &format!("argument {}: not allowed with argument {}", a.name(), other.name()));
                    }
                }
            }
        }
        match a.kind {
            Kind::Help => {
                sys::write_out(help_text(cmd).as_bytes());
                let code = sys::final_flush(0);
                std::process::exit(code);
            }
            Kind::StoreTrue => {
                out.vals.insert(a.dest, Val::Bool(true));
            }
            Kind::StoreConst(c) => {
                out.vals.insert(a.dest, Val::Str(c.into()));
            }
            Kind::Append => {
                check(&args[0]);
                let mut l = out.list(a.dest).unwrap_or_default();
                l.push(args[0].clone());
                out.vals.insert(a.dest, Val::List(l));
            }
            Kind::Store => match a.nargs {
                Nargs::One => {
                    check(&args[0]);
                    out.vals.insert(a.dest, Val::Str(args[0].clone()));
                }
                Nargs::Optional => {
                    if let Some(v) = args.first() {
                        check(v);
                        out.vals.insert(a.dest, Val::Str(v.clone()));
                    }
                }
                Nargs::ZeroOrMore => {
                    for v in &args {
                        check(v);
                    }
                    out.vals.insert(a.dest, Val::List(args));
                }
                _ => {}
            },
            Kind::Sub => {
                check(&args[0]);
                out.cmd = args[0].lossy();
                let sub = parse_known(&args[0].lossy(), &args[1..], out);
                extras.extend(sub);
            }
        }
    };

    let consume_positionals = |start: usize,
                               positionals: &mut Vec<usize>,
                               out: &mut Args,
                               extras: &mut Vec<PyStr>,
                               seen: &mut Vec<usize>,
                               snd: &mut Vec<usize>,
                               take: &mut dyn FnMut(&mut Args, &mut Vec<PyStr>, usize, Vec<PyStr>, &mut Vec<usize>, &mut Vec<usize>)|
     -> usize {
        let sel = &pattern[start..];
        let mut counts: Vec<usize> = Vec::new();
        for n in (1..=positionals.len()).rev() {
            let pat: String = positionals[..n].iter().map(|&i| nargs_pattern(&acts[i])).collect();
            let re = Regex::new(&format!("^{pat}")).unwrap();
            if let Some(m) = re.captures(sel) {
                counts = (1..m.len()).map(|g| m.get(g).map_or(0, |x| x.len())).collect();
                let end = m.get(0).unwrap().end();
                if end < sel.len() && sel.as_bytes()[end] == b'O' {
                    while counts.last() == Some(&0) {
                        counts.pop();
                    }
                }
                break;
            }
        }
        let mut idx = start;
        for (k, &count) in counts.iter().enumerate() {
            let ai = positionals[k];
            let mut args: Vec<PyStr> = argv[idx..idx + count].to_vec();
            if acts[ai].nargs == Nargs::Parser {
                if pattern.as_bytes().get(idx) == Some(&b'-') {
                    args.remove(0);
                }
            } else if pattern[idx..idx + count].contains('-') {
                if let Some(p) = args.iter().position(|x| x.is("--")) {
                    args.remove(p);
                }
            }
            idx += count;
            take(out, extras, ai, args, seen, snd);
        }
        positionals.drain(..counts.len());
        idx
    };

    let consume_optional = |start: usize,
                            out: &mut Args,
                            extras: &mut Vec<PyStr>,
                            seen: &mut Vec<usize>,
                            snd: &mut Vec<usize>,
                            take: &mut dyn FnMut(&mut Args, &mut Vec<PyStr>, usize, Vec<PyStr>, &mut Vec<usize>, &mut Vec<usize>)|
     -> usize {
        let tuples = &opts[&start];
        if tuples.len() > 1 {
            let names = tuples.iter().map(|t| t.1.clone()).collect::<Vec<_>>().join(", ");
            error(cmd, &PyStr::from("ambiguous option: ").plus(&argv[start]).plus_str(&format!(" could match {names}")));
        }
        let (mut ai, mut ostr, mut sep, mut ea) = tuples[0].clone();
        let mut todo: Vec<(usize, Vec<PyStr>)> = Vec::new();
        let stop;
        loop {
            let Some(a) = ai else {
                extras.push(argv[start].clone());
                return start + 1;
            };
            let act = &acts[a];
            if let Some(e) = ea.clone() {
                let count = if act.nargs == Nargs::Zero { 0 } else { 1 };
                if count == 0 && !ostr[1..].starts_with('-') && !e.is_empty() {
                    if sep.as_deref().is_some_and(|s| !s.is_empty()) || e.starts_with("-") {
                        errs(cmd, &format!("argument {}: ignored explicit argument {}", act.name(), e.repr()));
                    }
                    todo.push((a, vec![]));
                    let short = PyStr::from("-").plus(&PyStr(e.0[..1].to_vec()));
                    match acts.iter().position(|x| x.strings.iter().any(|o| short.is(o))) {
                        Some(j) => {
                            ai = Some(j);
                            ostr = short.lossy();
                            let rest = PyStr(e.0[1..].to_vec());
                            if rest.is_empty() {
                                sep = None;
                                ea = None;
                            } else if rest.starts_with("=") {
                                sep = Some("=".into());
                                ea = Some(PyStr(rest.0[1..].to_vec()));
                            } else {
                                sep = Some(String::new());
                                ea = Some(rest);
                            }
                        }
                        None => {
                            extras.push(PyStr::from("-").plus(&e));
                            stop = start + 1;
                            break;
                        }
                    }
                } else if count == 1 {
                    stop = start + 1;
                    todo.push((a, vec![e]));
                    break;
                } else {
                    errs(cmd, &format!("argument {}: ignored explicit argument {}", act.name(), e.repr()));
                }
            } else {
                let s = start + 1;
                let count = match act.nargs {
                    Nargs::Zero => 0,
                    _ => {
                        if pattern.as_bytes().get(s) == Some(&b'A') {
                            1
                        } else {
                            errs(cmd, &format!("argument {}: expected one argument", act.name()));
                        }
                    }
                };
                stop = s + count;
                todo.push((a, argv[s..stop].to_vec()));
                break;
            }
        }
        for (a, args) in todo {
            take(out, extras, a, args, seen, snd);
        }
        let _ = ostr;
        stop
    };

    let mut start = 0usize;
    let max_opt = opts.keys().copied().max();
    if let Some(max_opt) = max_opt {
        while start <= max_opt {
            let mut next = start;
            while next <= max_opt && !opts.contains_key(&next) {
                next += 1;
            }
            if start != next {
                let end = consume_positionals(start, &mut positionals, out, &mut extras, &mut seen, &mut seen_non_default, &mut take);
                if end > start {
                    start = end;
                    continue;
                }
                start = end;
            }
            if !opts.contains_key(&start) {
                extras.extend(argv[start..next].iter().cloned());
                start = next;
            }
            start = consume_optional(start, out, &mut extras, &mut seen, &mut seen_non_default, &mut take);
        }
    }
    let stop = consume_positionals(start, &mut positionals, out, &mut extras, &mut seen, &mut seen_non_default, &mut take);
    extras.extend(argv[stop..].iter().cloned());
    let missing: Vec<String> =
        acts.iter().enumerate().filter(|(i, a)| a.required && !seen.contains(i)).map(|(_, a)| a.name()).collect();
    if !missing.is_empty() {
        errs(cmd, &format!("the following arguments are required: {}", missing.join(", ")));
    }
    extras
}

/// parse_args(argv)
pub fn parse(argv: &[PyStr]) -> Args {
    let mut out = Args::default();
    let extras = parse_known("", argv, &mut out);
    if !extras.is_empty() {
        let mut msg = PyStr::from("unrecognized arguments:");
        for x in &extras {
            msg = msg.plus_str(" ").plus(x);
        }
        error("", &msg);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// difflib.get_close_matches(word, choices, 1) in the image's Python
    /// 3.15.2, for the choices argparse offers here
    #[test]
    fn suggestions_are_difflibs() {
        let cmds: Vec<&str> = COMMANDS.to_vec();
        for (word, want) in [
            ("se", Some("set")),
            ("lst", Some("list")),
            ("nxt", Some("next")),
            ("pre", Some("prev")),
            ("current-", Some("current")),
            ("bgnext", Some("bg-next")),
            ("ini", Some("init")),
            ("rest", Some("revert")),
            ("restart", Some("restart-apps")),
            ("targ", Some("targets")),
            ("x", None),
            ("", None),
            ("follow", Some("follow-scheme")),
            ("window", Some("window-glass")),
            ("audits", Some("audit")),
            ("notic", Some("notice")),
            ("login", None),
            ("rendr", Some("render")),
            ("impor", Some("import")),
            ("config", Some("config")),
            ("re", Some("prev")),
            ("e", None),
            ("nt", Some("next")),
            ("rt", None),
        ] {
            assert_eq!(closest(&PyStr::from(word), &cmds).as_deref(), want, "{word:?}");
        }
        // a byte that isn't UTF-8 is one more character to match
        assert_eq!(closest(&PyStr(vec![0x73, 0x65, 0x74, 0xdcff]), &cmds).as_deref(), Some("set"));
        for (word, want) in [("dak", Some("dark")), ("lite", Some("light")), ("bth", Some("both")), ("d", None), ("ark", Some("dark"))] {
            assert_eq!(closest(&PyStr::from(word), &["both", "dark", "light"]).as_deref(), want, "{word:?}");
        }
        for (word, want) in [("stok", Some("stock")), ("imag", Some("image")), ("s", None)] {
            assert_eq!(closest(&PyStr::from(word), &["stock", "image"]).as_deref(), want, "{word:?}");
        }
        assert_eq!(closest(&PyStr::from("base1"), &["base16"]).as_deref(), Some("base16"));
        // a tie: the greater string wins
        assert_eq!(closest(&PyStr::from("abc"), &["abx", "aby"]).as_deref(), Some("aby"));
        assert_eq!(closest(&PyStr::from("abc"), &["aby", "abx"]).as_deref(), Some("aby"));
        assert_eq!(closest(&PyStr::from("abcd"), &["abxd", "abyd", "zbcd"]).as_deref(), Some("zbcd"));
    }
}
