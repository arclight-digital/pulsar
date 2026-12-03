//! The command line as the original's argparse read it: the same
//! subcommands and options, prefixes of a long option (`--dry` for
//! `--dry-run`, an ambiguous one refused), `--opt=value`, `--` ending the
//! options, an option's value never taken from something that looks like
//! an option, positionals filled as argparse fills them around options
//! (its pattern matching, ported), the last of a repeated option winning,
//! --restart and --no-restart exclusive, and every usage error worded and
//! placed as argparse words it (the usage, then "prog: error: ...", on
//! stderr, status 2). The help and usage texts are argparse's own output
//! for an 80-column, colourless stream (src/help), which is what a pipe,
//! a unit or a log gets; on a terminal of another width argparse wrapped
//! them to that width (and Python 3.14 and later colour them there).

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
fn error(cmd: &str, msg: &str) -> ! {
    let code = sys::final_flush(2);
    let mut s = usage(cmd);
    s.push_str(&format!("{}: error: {msg}", prog(cmd)));
    sys::eprint(&s);
    std::process::exit(code)
}

#[derive(Clone, Debug, Default)]
pub struct Args {
    pub cmd: String,
    pub vals: HashMap<&'static str, Val>,
}

#[derive(Clone, Debug)]
pub enum Val {
    Str(String),
    Bool(bool),
    List(Vec<String>),
}

impl Args {
    pub fn str(&self, k: &str) -> Option<String> {
        match self.vals.get(k) {
            Some(Val::Str(s)) => Some(s.clone()),
            _ => None,
        }
    }

    pub fn flag(&self, k: &str) -> bool {
        matches!(self.vals.get(k), Some(Val::Bool(true)))
    }

    pub fn list(&self, k: &str) -> Option<Vec<String>> {
        match self.vals.get(k) {
            Some(Val::List(l)) => Some(l.clone()),
            _ => None,
        }
    }
}

type Tuple = (Option<usize>, String, Option<String>, Option<String>);

/// _parse_optional: None for a positional, else the candidate actions
fn parse_optional(acts: &[Action], s: &str) -> Option<Vec<Tuple>> {
    if s.is_empty() || !s.starts_with('-') {
        return None;
    }
    let strings: Vec<(&str, usize)> =
        acts.iter().enumerate().flat_map(|(i, a)| a.strings.iter().map(move |o| (*o, i))).collect();
    if let Some((_, i)) = strings.iter().find(|(o, _)| *o == s) {
        return Some(vec![(Some(*i), s.to_string(), None, None)]);
    }
    if s.chars().count() == 1 {
        return None;
    }
    if let Some((o, ea)) = s.split_once('=') {
        if let Some((_, i)) = strings.iter().find(|(x, _)| *x == o) {
            return Some(vec![(Some(*i), o.to_string(), Some("=".into()), Some(ea.to_string()))]);
        }
    }
    let mut result = Vec::new();
    let second = s.chars().nth(1).unwrap();
    let (prefix, sep, ea) = match s.split_once('=') {
        Some((p, e)) => (p.to_string(), Some("=".to_string()), Some(e.to_string())),
        None => (s.to_string(), None, None),
    };
    if second == '-' {
        for (o, i) in &strings {
            if o.starts_with(&prefix) {
                result.push((Some(*i), o.to_string(), sep.clone(), ea.clone()));
            }
        }
    } else {
        let short: String = s.chars().take(2).collect();
        let short_ea: String = s.chars().skip(2).collect();
        for (o, i) in &strings {
            if *o == short {
                result.push((Some(*i), o.to_string(), Some(String::new()), Some(short_ea.clone())));
            } else if o.starts_with(&prefix) {
                result.push((Some(*i), o.to_string(), sep.clone(), ea.clone()));
            }
        }
    }
    if !result.is_empty() {
        return Some(result);
    }
    let neg = Regex::new(r"^-\d+$|^-\d*\.\d+$").unwrap();
    if neg.is_match(s) {
        return None;
    }
    if s.contains(' ') {
        return None;
    }
    Some(vec![(None, s.to_string(), None, None)])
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
fn parse_known(cmd: &str, argv: &[String], out: &mut Args) -> Vec<String> {
    let acts = actions(cmd);
    // the pattern: O an option, A an argument, - the first "--"
    let mut pattern = String::new();
    let mut opts: HashMap<usize, Vec<Tuple>> = HashMap::new();
    let mut dashed = false;
    for (i, s) in argv.iter().enumerate() {
        if dashed {
            pattern.push('A');
        } else if s == "--" {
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
    let mut extras: Vec<String> = Vec::new();
    let mut positionals: Vec<usize> = (0..acts.len()).filter(|&i| acts[i].strings.is_empty()).collect();

    let mut take = |out: &mut Args, extras: &mut Vec<String>, ai: usize, args: Vec<String>, seen: &mut Vec<usize>, snd: &mut Vec<usize>| {
        let a = &acts[ai];
        seen.push(ai);
        // _get_values
        let check = |v: &str| {
            if let Some(c) = &a.choices {
                if !c.contains(&v) {
                    let list = c.iter().map(|x| crate::pystr::PyStr::from(*x).repr()).collect::<Vec<_>>().join(", ");
                    error(
                        cmd,
                        &format!(
                            "argument {}: invalid choice: {} (choose from {list})",
                            a.name(),
                            crate::pystr::PyStr::from(v).repr()
                        ),
                    );
                }
            }
        };
        if !args.is_empty() || !a.strings.is_empty() {
            snd.push(ai);
            if let Some(g) = a.group {
                for (j, other) in acts.iter().enumerate() {
                    if j != ai && other.group == Some(g) && snd.contains(&j) {
                        error(cmd, &format!("argument {}: not allowed with argument {}", a.name(), other.name()));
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
                out.cmd = args[0].clone();
                let sub = parse_known(&args[0], &args[1..], out);
                extras.extend(sub);
            }
        }
    };

    let consume_positionals = |start: usize,
                               positionals: &mut Vec<usize>,
                               out: &mut Args,
                               extras: &mut Vec<String>,
                               seen: &mut Vec<usize>,
                               snd: &mut Vec<usize>,
                               take: &mut dyn FnMut(&mut Args, &mut Vec<String>, usize, Vec<String>, &mut Vec<usize>, &mut Vec<usize>)|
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
            let mut args: Vec<String> = argv[idx..idx + count].to_vec();
            if acts[ai].nargs == Nargs::Parser {
                if pattern.as_bytes().get(idx) == Some(&b'-') {
                    args.remove(0);
                }
            } else if pattern[idx..idx + count].contains('-') {
                if let Some(p) = args.iter().position(|x| x == "--") {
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
                            extras: &mut Vec<String>,
                            seen: &mut Vec<usize>,
                            snd: &mut Vec<usize>,
                            take: &mut dyn FnMut(&mut Args, &mut Vec<String>, usize, Vec<String>, &mut Vec<usize>, &mut Vec<usize>)|
     -> usize {
        let tuples = &opts[&start];
        if tuples.len() > 1 {
            let names = tuples.iter().map(|t| t.1.clone()).collect::<Vec<_>>().join(", ");
            error(cmd, &format!("ambiguous option: {} could match {names}", argv[start]));
        }
        let (mut ai, mut ostr, mut sep, mut ea) = tuples[0].clone();
        let mut todo: Vec<(usize, Vec<String>)> = Vec::new();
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
                    if sep.as_deref().is_some_and(|s| !s.is_empty()) || e.starts_with('-') {
                        error(cmd, &format!("argument {}: ignored explicit argument {}", act.name(), crate::pystr::PyStr::from(e.as_str()).repr()));
                    }
                    todo.push((a, vec![]));
                    let first: String = e.chars().take(1).collect();
                    let short = format!("-{first}");
                    match acts.iter().position(|x| x.strings.contains(&short.as_str())) {
                        Some(j) => {
                            ai = Some(j);
                            ostr = short;
                            let rest: String = e.chars().skip(1).collect();
                            if rest.is_empty() {
                                sep = None;
                                ea = None;
                            } else if let Some(r) = rest.strip_prefix('=') {
                                sep = Some("=".into());
                                ea = Some(r.to_string());
                            } else {
                                sep = Some(String::new());
                                ea = Some(rest);
                            }
                        }
                        None => {
                            extras.push(format!("-{e}"));
                            stop = start + 1;
                            break;
                        }
                    }
                } else if count == 1 {
                    stop = start + 1;
                    todo.push((a, vec![e]));
                    break;
                } else {
                    error(cmd, &format!("argument {}: ignored explicit argument {}", act.name(), crate::pystr::PyStr::from(e.as_str()).repr()));
                }
            } else {
                let s = start + 1;
                let count = match act.nargs {
                    Nargs::Zero => 0,
                    _ => {
                        if pattern.as_bytes().get(s) == Some(&b'A') {
                            1
                        } else {
                            error(cmd, &format!("argument {}: expected one argument", act.name()));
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
        error(cmd, &format!("the following arguments are required: {}", missing.join(", ")));
    }
    extras
}

/// parse_args(argv)
pub fn parse(argv: &[String]) -> Args {
    let mut out = Args::default();
    let extras = parse_known("", argv, &mut out);
    if !extras.is_empty() {
        error("", &format!("unrecognized arguments: {}", extras.join(" ")));
    }
    out
}
