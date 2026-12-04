//! jq, in the process: `run` takes the arguments a `jq` command line had
//! and the bytes on its stdin, and gives back what jq 1.8.2 would have
//! written to stdout and stderr, and its exit status. For the programs
//! Pulsar's tools used to hand to the jq program; the language as far as
//! they use it (src/parse.rs, src/builtin.rs), and a construct outside
//! that is a compile error (status 3), never a guess.

pub mod builtin;
pub mod eval;
pub mod json;
pub mod num;
pub mod parse;
pub mod re;

use std::collections::HashSet;
use std::sync::OnceLock;

use eval::{bind, Bind, Env, Interp, Stop, V};
use json::J;
use parse::{Ast, Key, Part};

/// What a jq command did.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Ran {
    pub status: i32,
    pub out: Vec<u8>,
    pub err: Vec<u8>,
}

impl Ran {
    /// stdout as a command substitution has it: text, the newlines at its
    /// end dropped.
    pub fn text(&self) -> String {
        let s = String::from_utf8_lossy(&self.out);
        s.trim_end_matches('\n').to_string()
    }
}

fn prelude() -> &'static Ast {
    static P: OnceLock<Ast> = OnceLock::new();
    P.get_or_init(|| parse::parse(builtin::PRELUDE).expect("pulsar-jq's own definitions parse"))
}

const NATIVE: &[(&str, usize)] = &[
    ("empty", 0),
    ("error", 0),
    ("error", 1),
    ("not", 0),
    ("length", 0),
    ("utf8bytelength", 0),
    ("keys", 0),
    ("keys_unsorted", 0),
    ("has", 1),
    ("contains", 1),
    ("type", 0),
    ("tostring", 0),
    ("__tojson", 0),
    ("tonumber", 0),
    ("fromjson", 0),
    ("__from_entries_key", 0),
    ("__ascii", 1),
    ("ltrimstr", 1),
    ("rtrimstr", 1),
    ("startswith", 1),
    ("endswith", 1),
    ("trim", 0),
    ("ltrim", 0),
    ("rtrim", 0),
    ("split", 1),
    ("indices", 1),
    ("test", 2),
    ("capture", 2),
    ("scan", 2),
    ("match", 2),
    ("sub", 3),
    ("limit", 2),
    ("range", 1),
    ("range", 2),
    ("floor", 0),
    ("ceil", 0),
    ("round", 0),
    ("sqrt", 0),
    ("fabs", 0),
    ("abs", 0),
    ("isnan", 0),
    ("isinfinite", 0),
    ("isnormal", 0),
    ("now", 0),
    ("strftime", 1),
    ("sort", 0),
    ("unique", 0),
    ("min", 0),
    ("max", 0),
    ("reverse", 0),
    ("sort_by", 1),
    ("group_by", 1),
    ("unique_by", 1),
    ("min_by", 1),
    ("max_by", 1),
    ("flatten", 0),
    ("flatten", 1),
    ("path", 1),
    ("getpath", 1),
    ("setpath", 2),
    ("delpaths", 1),
    ("infinite", 0),
    ("nan", 0),
];

struct Scope {
    funcs: Vec<(String, usize)>,
    vars: Vec<String>,
    labels: Vec<String>,
}

/// What jq refuses when it compiles: a function, variable or label that is
/// not defined, and a format it does not have.
fn check(a: &Ast, s: &mut Scope) -> Result<(), String> {
    let (nf, nv, nl) = (s.funcs.len(), s.vars.len(), s.labels.len());
    let r = check_in(a, s);
    s.funcs.truncate(nf);
    s.vars.truncate(nv);
    s.labels.truncate(nl);
    r
}

fn check_parts(parts: &[Part], s: &mut Scope) -> Result<(), String> {
    for p in parts {
        if let Part::Expr(e) = p {
            check(e, s)?;
        }
    }
    Ok(())
}

const FORMATS: &[&str] = &["text", "json", "base64", "base64d", "tsv", "csv", "sh", "html", "uri"];

fn check_in(a: &Ast, s: &mut Scope) -> Result<(), String> {
    match a {
        Ast::Identity | Ast::Recurse | Ast::Lit(_) | Ast::Arr(None) => Ok(()),
        Ast::Var(n) => {
            if s.vars.iter().any(|v| v == n) || n == "ENV" || n == "__prog_args" {
                Ok(())
            } else {
                Err(format!("${n} is not defined"))
            }
        }
        Ast::Format(f) => {
            if FORMATS.contains(&f.as_str()) {
                Ok(())
            } else {
                Err(format!("{f} is not a valid format"))
            }
        }
        Ast::Str(f, parts) => {
            if let Some(f) = f {
                if !FORMATS.contains(&f.as_str()) {
                    return Err(format!("{f} is not a valid format"));
                }
            }
            check_parts(parts, s)
        }
        Ast::Index(t, k) => {
            check(t, s)?;
            check(k, s)
        }
        Ast::Slice(t, f, e) => {
            check(t, s)?;
            if let Some(f) = f {
                check(f, s)?;
            }
            if let Some(e) = e {
                check(e, s)?;
            }
            Ok(())
        }
        Ast::Iterate(t) | Ast::Neg(t) | Ast::Arr(Some(t)) => check(t, s),
        Ast::Try(b, h) => {
            check(b, s)?;
            if let Some(h) = h {
                check(h, s)?;
            }
            Ok(())
        }
        Ast::Obj(items) => {
            for (k, v) in items {
                match k {
                    Key::Name(_) => {}
                    Key::Var(n) => check(&Ast::Var(n.clone()), s)?,
                    Key::Str(parts) => check_parts(parts, s)?,
                    Key::Expr(e) => check(e, s)?,
                }
                if let Some(v) = v {
                    check(v, s)?;
                }
            }
            Ok(())
        }
        Ast::Pipe(l, r)
        | Ast::Comma(l, r)
        | Ast::Alt(l, r)
        | Ast::And(l, r)
        | Ast::Or(l, r)
        | Ast::Bin(_, l, r)
        | Ast::Cmp(_, l, r)
        | Ast::Assign(_, l, r) => {
            check(l, s)?;
            check(r, s)
        }
        Ast::If(arms, els) => {
            for (c, t) in arms {
                check(c, s)?;
                check(t, s)?;
            }
            if let Some(e) = els {
                check(e, s)?;
            }
            Ok(())
        }
        Ast::Reduce(src, var, init, upd) => {
            check(src, s)?;
            check(init, s)?;
            s.vars.push(var.clone());
            check(upd, s)
        }
        Ast::Foreach(src, var, init, upd, ext) => {
            check(src, s)?;
            check(init, s)?;
            s.vars.push(var.clone());
            check(upd, s)?;
            if let Some(e) = ext {
                check(e, s)?;
            }
            Ok(())
        }
        Ast::Def(name, params, body, rest) => {
            s.funcs.push((name.clone(), params.len()));
            let (nf, nv) = (s.funcs.len(), s.vars.len());
            for p in params {
                match p.strip_prefix('$') {
                    Some(v) => {
                        s.vars.push(v.to_string());
                        s.funcs.push((v.to_string(), 0));
                    }
                    None => s.funcs.push((p.clone(), 0)),
                }
            }
            check(body, s)?;
            s.funcs.truncate(nf);
            s.vars.truncate(nv);
            // `rest` sees the definition: check_in's caller truncates
            check_in(rest, s)
        }
        Ast::Call(name, args) => {
            if !s.funcs.iter().any(|(n, a)| n == name && *a == args.len())
                && !NATIVE.contains(&(name.as_str(), args.len()))
            {
                return Err(format!("{name}/{} is not defined", args.len()));
            }
            for x in args {
                check(x, s)?;
            }
            Ok(())
        }
        Ast::As(src, var, body) => {
            check(src, s)?;
            s.vars.push(var.clone());
            check_in(body, s)
        }
        Ast::Label(name, body) => {
            s.labels.push(name.clone());
            check_in(body, s)
        }
        Ast::Break(name) => {
            if s.labels.iter().any(|l| l == name) {
                Ok(())
            } else {
                Err(format!("$*label-{name} is not defined"))
            }
        }
    }
}

/// the prelude's definitions as an environment, and their names
fn base_env() -> (Env<'static>, Vec<(String, usize)>) {
    let mut env: Env<'static> = None;
    let mut names = Vec::new();
    let mut a = prelude();
    while let Ast::Def(name, params, body, rest) = a {
        env = bind(&env, Bind::Func(name, params, body));
        names.push((name.clone(), params.len()));
        a = rest;
    }
    (env, names)
}

#[derive(Default)]
struct Opts {
    raw: bool,
    join: bool,
    compact: bool,
    tab: bool,
    exit: bool,
    null: bool,
    slurp: bool,
    raw_in: bool,
    sort: bool,
}

fn usage_fail(msg: &str) -> Ran {
    Ran {
        status: 2,
        out: Vec::new(),
        err: format!(
            "jq: {msg}\nUse jq --help for help with command-line options,\nor see the jq manpage, or online docs at https://jqlang.org\n"
        )
        .into_bytes(),
    }
}

fn strerror(e: &std::io::Error) -> String {
    match e.raw_os_error() {
        Some(2) => "No such file or directory".into(),
        Some(13) => "Permission denied".into(),
        Some(21) => "Is a directory".into(),
        _ => {
            // "No such file or directory (os error 2)" less its tail
            let s = e.to_string();
            match s.rfind(" (os error") {
                Some(i) => s[..i].to_string(),
                None => s,
            }
        }
    }
}

fn dump(v: &J, o: &Opts) -> String {
    if o.compact {
        if o.sort {
            // -S sorts at every depth; pretty(true) does, so print that
            // way and close it up
            return compact_sorted(v);
        }
        return v.compact();
    }
    let p = v.pretty(o.sort);
    if o.tab {
        let mut s = String::new();
        for (i, line) in p.split('\n').enumerate() {
            if i > 0 {
                s.push('\n');
            }
            let lead = line.len() - line.trim_start_matches(' ').len();
            for _ in 0..lead / 2 {
                s.push('\t');
            }
            s.push_str(&line[lead..]);
        }
        return s;
    }
    p
}

fn compact_sorted(v: &J) -> String {
    match v {
        J::Arr(a) => format!("[{}]", a.iter().map(compact_sorted).collect::<Vec<_>>().join(",")),
        J::Obj(kv) => {
            let mut items: Vec<&(String, J)> = kv.iter().collect();
            items.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
            let parts: Vec<String> =
                items.into_iter().map(|(k, x)| format!("{}:{}", J::Str(k.clone()).compact(), compact_sorted(x))).collect();
            format!("{{{}}}", parts.join(","))
        }
        o => o.compact(),
    }
}

/// `jq ARGS...` with `stdin` on its standard input.
pub fn run(args: &[&str], stdin: &[u8]) -> Ran {
    run_with(args, &mut || stdin.to_vec())
}

/// `run`, its standard input read only if the command line reads it (no
/// -n, no file): `stdin` is called then, once.
pub fn run_with(args: &[&str], stdin: &mut dyn FnMut() -> Vec<u8>) -> Ran {
    run_files(args, stdin, &|f| std::fs::read(f))
}

/// `run_with` for arguments as a process has them, which need not be
/// UTF-8: a file is opened by the bytes it was named with, and named in
/// messages as text.
pub fn run_os(args: &[std::ffi::OsString], stdin: &mut dyn FnMut() -> Vec<u8>) -> Ran {
    let text: Vec<String> = args.iter().map(|a| a.to_string_lossy().into_owned()).collect();
    let strs: Vec<&str> = text.iter().map(String::as_str).collect();
    run_files(&strs, stdin, &|f| match text.iter().position(|t| t == f) {
        Some(i) => std::fs::read(&args[i]),
        None => std::fs::read(f),
    })
}

/// The run, on a thread of its own with a stack deep enough for jq's own
/// limit: JSON may nest 10000 deep, and `..`, paths, walk and del recurse
/// once per level, which the caller's stack (8 MiB at most, less on a
/// thread) doesn't hold. The pages are only touched as deep as a run goes.
fn run_files(args: &[&str], stdin: &mut dyn FnMut() -> Vec<u8>, read: &dyn Fn(&str) -> std::io::Result<Vec<u8>>) -> Ran {
    struct Here<T>(T);
    // SAFETY: the thread is joined before this function returns and the
    // caller does nothing meanwhile, so what it lent is used by one thread
    // at a time, as if called in place.
    unsafe impl<T> Send for Here<T> {}
    impl<T> Here<T> {
        fn take(self) -> T {
            self.0
        }
    }
    let lent = Here((args, stdin, read));
    std::thread::scope(|sc| {
        let t = std::thread::Builder::new().stack_size(STACK).spawn_scoped(sc, move || {
            let (args, stdin, read) = lent.take();
            run_here(args, stdin, read)
        });
        match t.map(|t| t.join()) {
            Ok(Ok(r)) => r,
            Ok(Err(p)) => std::panic::resume_unwind(p),
            Err(e) => Ran { status: 2, out: Vec::new(), err: format!("jq: error: no thread to run on: {e}\n").into_bytes() },
        }
    })
}

const STACK: usize = 1 << 30;

fn run_here(args: &[&str], stdin: &mut dyn FnMut() -> Vec<u8>, read: &dyn Fn(&str) -> std::io::Result<Vec<u8>>) -> Ran {
    let mut o = Opts::default();
    let mut vars: Vec<(String, J)> = Vec::new();
    let mut named: Vec<(String, J)> = Vec::new();
    let mut program: Option<&str> = None;
    let mut files: Vec<&str> = Vec::new();
    let mut positional: Vec<J> = Vec::new();
    let mut rest_mode: Option<bool> = None;
    let mut i = 0;
    while i < args.len() {
        let a = args[i];
        i += 1;
        let take = |n: usize, i: &mut usize| -> Option<Vec<&str>> {
            if *i + n > args.len() {
                return None;
            }
            let v = args[*i..*i + n].to_vec();
            *i += n;
            Some(v)
        };
        match a {
            "--arg" | "--argjson" | "--slurpfile" | "--rawfile" => {
                let Some(v) = take(2, &mut i) else {
                    return usage_fail(&format!("{a} takes two parameters (e.g. {a} name value)"));
                };
                let (name, val) = (v[0], v[1]);
                let j = match a {
                    "--arg" => J::Str(val.to_string()),
                    "--argjson" => match json::parse_all(val.as_bytes()) {
                        Ok(vs) if vs.len() == 1 => vs.into_iter().next().unwrap_or(J::Null),
                        _ => return usage_fail("invalid JSON text passed to --argjson"),
                    },
                    _ => {
                        let bad = |why: String| Ran {
                            status: 2,
                            out: Vec::new(),
                            err: format!("jq: Bad JSON in {a} {name} {val}: {why}\n").into_bytes(),
                        };
                        match read(val) {
                            Err(e) => return bad(format!("Could not open {val}: {}", strerror(&e))),
                            Ok(b) if a == "--rawfile" => J::Str(json::lossy(&b)),
                            Ok(b) => match json::parse_all(&b) {
                                Ok(vs) => J::Arr(vs.into()),
                                Err(m) => return bad(m),
                            },
                        }
                    }
                };
                json::set(&mut vars, name.to_string(), j.clone());
                json::set(&mut named, name.to_string(), j);
            }
            "--args" => rest_mode = Some(false),
            "--jsonargs" => rest_mode = Some(true),
            "--raw-output" => o.raw = true,
            "--join-output" => {
                o.raw = true;
                o.join = true;
            }
            "--compact-output" => o.compact = true,
            "--tab" => o.tab = true,
            "--exit-status" => o.exit = true,
            "--null-input" => o.null = true,
            "--slurp" => o.slurp = true,
            "--raw-input" => o.raw_in = true,
            "--sort-keys" => o.sort = true,
            "--" => {
                for x in &args[i..] {
                    if program.is_none() {
                        program = Some(x);
                    } else {
                        files.push(x);
                    }
                }
                break;
            }
            a if a.starts_with("--") => return usage_fail(&format!("Unknown option: {a}")),
            a if a.starts_with('-') && a.len() > 1 => {
                for c in a[1..].chars() {
                    match c {
                        'r' => o.raw = true,
                        'j' => {
                            o.raw = true;
                            o.join = true;
                        }
                        'c' => o.compact = true,
                        'e' => o.exit = true,
                        'n' => o.null = true,
                        's' => o.slurp = true,
                        'R' => o.raw_in = true,
                        'S' => o.sort = true,
                        'M' | 'a' | 'C' => {
                            if c != 'M' {
                                return usage_fail(&format!("Unknown option: {a}"));
                            }
                        }
                        _ => return usage_fail(&format!("Unknown option: {a}")),
                    }
                }
            }
            a => {
                if program.is_none() {
                    program = Some(a);
                } else {
                    match rest_mode {
                        None => files.push(a),
                        Some(false) => positional.push(J::Str(a.to_string())),
                        Some(true) => match json::parse_all(a.as_bytes()) {
                            Ok(vs) if vs.len() == 1 => positional.extend(vs),
                            _ => return usage_fail("Invalid JSON text passed to --jsonargs"),
                        },
                    }
                }
            }
        }
    }
    let Some(program) = program else {
        return usage_fail("no program given");
    };
    json::set(
        &mut vars,
        "ARGS".into(),
        J::Obj(vec![("positional".into(), J::Arr(positional.into())), ("named".into(), J::Obj(named.into()))].into()),
    );

    let compile_fail = |m: &str| Ran {
        status: 3,
        out: Vec::new(),
        err: format!("jq: error: {m}\njq: 1 compile error\n").into_bytes(),
    };
    let ast = match parse::parse(program) {
        Ok(a) => a,
        Err(m) => return compile_fail(&m),
    };
    let (base, names) = base_env();
    let mut scope = Scope { funcs: names, vars: vars.iter().map(|(k, _)| k.clone()).collect(), labels: Vec::new() };
    if let Err(m) = check(&ast, &mut scope) {
        return compile_fail(&m);
    }
    let mut env: Env = base;
    for (k, v) in &vars {
        env = bind(&env, Bind::Var(k, v.clone()));
    }

    let it = Interp::new();
    let mut r = Ran::default();
    let mut last: Option<bool> = None;
    let mut failed_open = false;

    // one input value: its results printed, an error as jq's message
    let one = |v: J, at: &str, r: &mut Ran, last: &mut Option<bool>| {
        let mut outs: Vec<J> = Vec::new();
        let res = it.eval(&ast, &env, &V::plain(v), &mut |x| {
            outs.push(x.v);
            Ok(())
        });
        for x in outs {
            let mut line = match (&x, o.raw) {
                (J::Str(s), true) => s.clone(),
                _ => dump(&x, &o),
            };
            if !o.join {
                line.push('\n');
            }
            r.out.extend_from_slice(line.as_bytes());
            *last = Some(x.truthy());
        }
        match res {
            Ok(()) => r.status = 0,
            Err(Stop::Err(e)) => {
                let m = match &e {
                    J::Str(s) => format!("jq: error (at {at}): {s}\n"),
                    J::Obj(kv) if kv.len() == 1 && kv[0].0 == "__pulsar_jq_compile" => {
                        format!("jq: error (at {at}): {}\n", kv[0].1.tostring())
                    }
                    other => format!("jq: error (at {at}) (not a string): {}\n", other.compact()),
                };
                r.err.extend_from_slice(m.as_bytes());
                r.status = 5;
            }
            Err(Stop::Break(_)) | Err(Stop::Down) => {
                r.err.extend_from_slice(format!("jq: error (at {at}): break\n").as_bytes());
                r.status = 5;
            }
        }
    };

    if o.null {
        one(J::Null, "<unknown>", &mut r, &mut last);
    } else {
        // the documents: stdin, or each file in turn
        // (name, bytes, whether a file before it could not be opened)
        let mut docs: Vec<(String, Vec<u8>, bool)> = Vec::new();
        if files.is_empty() {
            docs.push(("<stdin>".into(), stdin(), false));
        } else {
            for f in &files {
                match read(f) {
                    Ok(b) => docs.push((f.to_string(), b, failed_open)),
                    Err(e) => {
                        r.err.extend_from_slice(
                            format!("jq: error: Could not open file {f}: {}\n", strerror(&e)).as_bytes(),
                        );
                        failed_open = true;
                    }
                }
            }
        }
        if o.raw_in {
            if o.slurp {
                let all: Vec<u8> = docs.iter().flat_map(|d| d.1.iter().copied()).collect();
                let name = docs.last().map(|d| d.0.clone()).unwrap_or_else(|| "<stdin>".into());
                let n = all.iter().filter(|&&c| c == b'\n').count();
                one(J::Str(json::lossy(&all)), &format!("{name}:{n}"), &mut r, &mut last);
            } else {
                'raw: for (name, b, after_fail) in &docs {
                    let mut n = 0;
                    let mut rest: &[u8] = b;
                    while !rest.is_empty() {
                        let (line, more) = match rest.iter().position(|&c| c == b'\n') {
                            Some(p) => {
                                n += 1;
                                (&rest[..p], &rest[p + 1..])
                            }
                            None => (rest, &rest[rest.len()..]),
                        };
                        one(J::Str(json::lossy(line)), &format!("{name}:{n}"), &mut r, &mut last);
                        rest = more;
                        if *after_fail {
                            break 'raw;
                        }
                    }
                }
            }
        } else {
            let mut slurped: Vec<J> = Vec::new();
            let mut parse_failed = false;
            let mut last_at = String::from("<stdin>:0");
            'docs: for (name, b, after_fail) in &docs {
                let mut p = json::P { b, i: 0 };
                loop {
                    p.ws();
                    if p.i >= b.len() {
                        break;
                    }
                    match p.value(0) {
                        Ok(v) => {
                            // jq reads a line at a time: the count is of
                            // the lines up to the end of the one the value
                            // ended on
                            let end = b[p.i..].iter().position(|&c| c == b'\n').map(|x| p.i + x + 1).unwrap_or(b.len());
                            let n = b[..end].iter().filter(|&&c| c == b'\n').count();
                            last_at = format!("{name}:{n}");
                            if o.slurp {
                                slurped.push(v);
                            } else {
                                one(v, &last_at, &mut r, &mut last);
                                // jq's loop asks "any input errors?" before
                                // each read, and meets the missing file
                                // while reading the value after it: that
                                // value is its last
                                if *after_fail {
                                    break 'docs;
                                }
                            }
                        }
                        Err(m) => {
                            r.err.extend_from_slice(format!("jq: parse error: {m}\n").as_bytes());
                            parse_failed = true;
                            break 'docs;
                        }
                    }
                }
                let n = b.iter().filter(|&&c| c == b'\n').count();
                last_at = format!("{name}:{n}");
            }
            if parse_failed {
                r.status = 5;
                return r;
            }
            if o.slurp {
                one(J::Arr(slurped.into()), &last_at, &mut r, &mut last);
            }
        }
    }
    if failed_open {
        r.status = 2;
    } else if o.exit && r.status == 0 {
        r.status = match last {
            None => 4,
            Some(true) => 0,
            Some(false) => 1,
        };
    }
    r
}

/// Whether a program compiles here: a test that every program a tool
/// carries is one this crate runs.
pub fn compiles(program: &str, vars: &[&str]) -> Result<(), String> {
    let ast = parse::parse(program)?;
    let (_, names) = base_env();
    let mut vs: HashSet<String> = vars.iter().map(|v| v.to_string()).collect();
    vs.insert("ARGS".into());
    let mut scope = Scope { funcs: names, vars: vs.into_iter().collect(), labels: Vec::new() };
    check(&ast, &mut scope)
}
