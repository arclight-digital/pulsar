//! Running a parsed program: jq's backtracking as callbacks (each result
//! is handed to `out` as it is made), its paths (a value carries the path
//! it was reached by, for `|=`, `del`, `path`), its errors as values, and
//! `label`/`break`.

use std::cell::Cell;
use std::rc::Rc;

use crate::builtin;
use crate::json::{self, J};
use crate::num;
use crate::parse::{Ast, Key, Part};

/// A value, and the path it was reached by when one is being followed.
#[derive(Clone, Debug)]
pub struct V {
    pub p: Option<Vec<J>>,
    pub v: J,
}

impl V {
    pub fn plain(v: J) -> V {
        V { p: None, v }
    }
}

#[derive(Debug)]
pub enum Stop {
    /// an error: its value (`error(v)`), a message when a string
    Err(J),
    Break(usize),
    /// a stop the consumer raised, kept by whoever relays it (`try` must
    /// not catch what was raised after its body's results left it)
    Down,
}

pub type Res = Result<(), Stop>;
pub type Out<'o> = &'o mut dyn FnMut(V) -> Res;

pub fn err<T>(msg: impl Into<String>) -> Result<T, Stop> {
    Err(Stop::Err(J::Str(msg.into())))
}

pub enum Bind<'a> {
    Var(&'a str, J),
    Func(&'a str, &'a [String], &'a Ast),
    Closure(&'a str, &'a Ast, Env<'a>),
    Label(&'a str, usize),
}

pub struct Node<'a> {
    b: Bind<'a>,
    next: Env<'a>,
}

pub type Env<'a> = Option<Rc<Node<'a>>>;

pub fn bind<'a>(env: &Env<'a>, b: Bind<'a>) -> Env<'a> {
    Some(Rc::new(Node { b, next: env.clone() }))
}

pub struct Interp {
    labels: Cell<usize>,
}

/// Relays results to `out`, keeping a stop it raised apart from one the
/// body raised: `run` gets the body's own outcome, `Err(Stop::Down)` being
/// replaced by what the consumer said.
pub fn relay(out: Out, body: impl FnOnce(Out) -> Res) -> (Res, Option<Stop>) {
    let mut down: Option<Stop> = None;
    let r = body(&mut |v| match out(v) {
        Ok(()) => Ok(()),
        Err(e) => {
            down = Some(e);
            Err(Stop::Down)
        }
    });
    (r, down)
}

impl Interp {
    pub fn new() -> Interp {
        Interp { labels: Cell::new(0) }
    }

    pub fn fresh(&self) -> usize {
        self.labels.set(self.labels.get() + 1);
        self.labels.get()
    }

    /// every result's value
    pub fn vals<'a>(&self, a: &'a Ast, env: &Env<'a>, inp: &V) -> Result<Vec<J>, Stop> {
        let mut o = Vec::new();
        self.eval(a, env, &V::plain(inp.v.clone()), &mut |v| {
            o.push(v.v);
            Ok(())
        })?;
        Ok(o)
    }

    /// every result's path, the input being the root
    pub fn paths<'a>(&self, a: &'a Ast, env: &Env<'a>, inp: &J) -> Result<Vec<Vec<J>>, Stop> {
        let mut o = Vec::new();
        self.eval(a, env, &V { p: Some(Vec::new()), v: inp.clone() }, &mut |v| match v.p {
            Some(p) => {
                o.push(p);
                Ok(())
            }
            None => err(format!("Invalid path expression with result {}", shown_plain(&v.v))),
        })?;
        Ok(o)
    }

    pub fn eval<'a>(&self, a: &'a Ast, env: &Env<'a>, inp: &V, out: Out) -> Res {
        match a {
            Ast::Identity => out(inp.clone()),
            Ast::Recurse => self.call("recurse", &[], env, inp, out),
            Ast::Lit(j) => out(V::plain(j.clone())),
            Ast::Var(n) => out(V::plain(self.var(n, env)?)),
            Ast::Index(t, k) => self.eval(t, env, inp, &mut |tv| {
                for kv in self.vals(k, env, inp)? {
                    let v = builtin::index(&tv.v, &kv)?;
                    let p = tv.p.as_ref().map(|p| {
                        let mut p = p.clone();
                        p.push(kv.clone());
                        p
                    });
                    out(V { p, v })?;
                }
                Ok(())
            }),
            Ast::Slice(t, from, to) => self.eval(t, env, inp, &mut |tv| {
                let tos = match to {
                    Some(e) => self.vals(e, env, inp)?,
                    None => vec![J::Null],
                };
                let froms = match from {
                    Some(e) => self.vals(e, env, inp)?,
                    None => vec![J::Null],
                };
                for e in &tos {
                    for s in &froms {
                        let v = builtin::slice(&tv.v, s, e)?;
                        let p = tv.p.as_ref().map(|p| {
                            let mut p = p.clone();
                            p.push(J::Obj(vec![("start".into(), s.clone()), ("end".into(), e.clone())].into()));
                            p
                        });
                        out(V { p, v })?;
                    }
                }
                Ok(())
            }),
            Ast::Iterate(t) => self.eval(t, env, inp, &mut |tv| match &tv.v {
                J::Arr(xs) => {
                    for (i, x) in xs.iter().enumerate() {
                        let p = tv.p.as_ref().map(|p| {
                            let mut p = p.clone();
                            p.push(json::int(i));
                            p
                        });
                        out(V { p, v: x.clone() })?;
                    }
                    Ok(())
                }
                J::Obj(kv) => {
                    for (k, x) in kv.iter() {
                        let p = tv.p.as_ref().map(|p| {
                            let mut p = p.clone();
                            p.push(J::Str(k.clone()));
                            p
                        });
                        out(V { p, v: x.clone() })?;
                    }
                    Ok(())
                }
                o => err(format!("Cannot iterate over {}{}", o.kind(), o.shown())),
            }),
            Ast::Try(body, handler) => {
                let (r, down) = relay(out, |o| self.eval(body, env, inp, o));
                if let Some(d) = down {
                    return Err(d);
                }
                match r {
                    Err(Stop::Err(e)) => match handler {
                        // `error(null)` caught is jq's way to stop quietly:
                        // its handler does not run
                        Some(h) => {
                            if is_break_signal(&e) {
                                return Ok(());
                            }
                            self.eval(h, env, &V::plain(e), out)
                        }
                        None => Ok(()),
                    },
                    other => other,
                }
            }
            Ast::Str(fmt, parts) => self.string(fmt.as_deref(), parts, parts.len(), String::new(), env, inp, out),
            Ast::Format(f) => out(V::plain(J::Str(builtin::format(f, &inp.v)?))),
            Ast::Arr(None) => out(V::plain(J::Arr(Vec::new().into()))),
            Ast::Arr(Some(e)) => out(V::plain(J::Arr(self.vals(e, env, inp)?.into()))),
            Ast::Obj(items) => self.object(items, 0, Vec::new(), env, inp, out),
            Ast::Neg(e) => self.eval(e, env, &V::plain(inp.v.clone()), &mut |v| match &v.v {
                J::Num(_) => out(V::plain(num::from_f64(-num::to_f64(&v.v)))),
                o => err(format!("{}{} cannot be negated", o.kind(), o.shown())),
            }),
            Ast::Pipe(l, r) => self.eval(l, env, inp, &mut |v| self.eval(r, env, &v, out)),
            Ast::Comma(l, r) => {
                self.eval(l, env, inp, out)?;
                self.eval(r, env, inp, out)
            }
            Ast::Alt(l, r) => {
                let mut any = false;
                // an error in the left side goes through (jq 1.8), after
                // the values before it
                self.eval(l, env, inp, &mut |v| {
                    if v.v.truthy() {
                        any = true;
                        out(v)
                    } else {
                        Ok(())
                    }
                })?;
                if any {
                    Ok(())
                } else {
                    self.eval(r, env, inp, out)
                }
            }
            Ast::And(l, r) => self.eval(l, env, &V::plain(inp.v.clone()), &mut |lv| {
                if !lv.v.truthy() {
                    return out(V::plain(J::Bool(false)));
                }
                self.eval(r, env, &V::plain(inp.v.clone()), &mut |rv| out(V::plain(J::Bool(rv.v.truthy()))))
            }),
            Ast::Or(l, r) => self.eval(l, env, &V::plain(inp.v.clone()), &mut |lv| {
                if lv.v.truthy() {
                    return out(V::plain(J::Bool(true)));
                }
                self.eval(r, env, &V::plain(inp.v.clone()), &mut |rv| out(V::plain(J::Bool(rv.v.truthy()))))
            }),
            Ast::Bin(op, l, r) => {
                for rv in self.vals(r, env, inp)? {
                    for lv in self.vals(l, env, inp)? {
                        out(V::plain(builtin::arith(*op, &lv, &rv)?))?;
                    }
                }
                Ok(())
            }
            Ast::Cmp(op, l, r) => {
                for rv in self.vals(r, env, inp)? {
                    for lv in self.vals(l, env, inp)? {
                        let o = builtin::cmp(&lv, &rv);
                        let b = match *op {
                            "==" => o == std::cmp::Ordering::Equal,
                            "!=" => o != std::cmp::Ordering::Equal,
                            "<" => o == std::cmp::Ordering::Less,
                            "<=" => o != std::cmp::Ordering::Greater,
                            ">" => o == std::cmp::Ordering::Greater,
                            _ => o != std::cmp::Ordering::Less,
                        };
                        out(V::plain(J::Bool(b)))?;
                    }
                }
                Ok(())
            }
            Ast::Assign(op, l, r) => self.assign(op, l, r, env, inp, out),
            Ast::If(arms, els) => self.if_(arms, 0, els.as_deref(), env, inp, out),
            Ast::Reduce(src, var, init, upd) => {
                for i in self.vals(init, env, inp)? {
                    let mut acc: Option<J> = Some(i);
                    self.eval(src, env, &V::plain(inp.v.clone()), &mut |x| {
                        let e2 = bind(env, Bind::Var(var, x.v));
                        let cur = acc.take().unwrap_or(J::Null);
                        // the last result is the state; none is null
                        let mut last = None;
                        self.eval(upd, &e2, &V::plain(cur), &mut |n| {
                            last = Some(n.v);
                            Ok(())
                        })?;
                        acc = Some(last.unwrap_or(J::Null));
                        Ok(())
                    })?;
                    out(V::plain(acc.unwrap_or(J::Null)))?;
                }
                Ok(())
            }
            Ast::Foreach(src, var, init, upd, ext) => {
                for i in self.vals(init, env, inp)? {
                    let mut acc = i;
                    let (r, down) = relay(out, |o| {
                        self.eval(src, env, &V::plain(inp.v.clone()), &mut |x| {
                            let e2 = bind(env, Bind::Var(var, x.v));
                            let cur = std::mem::replace(&mut acc, J::Null);
                            let mut news = Vec::new();
                            self.eval(upd, &e2, &V::plain(cur), &mut |n| {
                                news.push(n.v);
                                Ok(())
                            })?;
                            for n in news {
                                acc = n.clone();
                                match ext {
                                    Some(e) => self.eval(e, &e2, &V::plain(n), o)?,
                                    None => o(V::plain(n))?,
                                }
                            }
                            Ok(())
                        })
                    });
                    if let Some(d) = down {
                        return Err(d);
                    }
                    r?;
                }
                Ok(())
            }
            Ast::Def(name, params, body, rest) => {
                let e2 = bind(env, Bind::Func(name, params, body));
                self.eval(rest, &e2, inp, out)
            }
            Ast::Call(name, args) => self.call(name, args, env, inp, out),
            Ast::As(src, var, body) => self.eval(src, env, &V::plain(inp.v.clone()), &mut |x| {
                let e2 = bind(env, Bind::Var(var, x.v));
                self.eval(body, &e2, inp, out)
            }),
            Ast::Label(name, body) => {
                let id = self.fresh();
                let e2 = bind(env, Bind::Label(name, id));
                let (r, down) = relay(out, |o| self.eval(body, &e2, inp, o));
                if let Some(d) = down {
                    return Err(d);
                }
                match r {
                    Err(Stop::Break(b)) if b == id => Ok(()),
                    other => other,
                }
            }
            Ast::Break(name) => {
                let mut n = env.as_ref();
                while let Some(node) = n {
                    if let Bind::Label(l, id) = &node.b {
                        if l == name {
                            return Err(Stop::Break(*id));
                        }
                    }
                    n = node.next.as_ref();
                }
                err(format!("$*label-{name} is not defined"))
            }
        }
    }

    fn var<'a>(&self, name: &str, env: &Env<'a>) -> Result<J, Stop> {
        let mut n = env.as_ref();
        while let Some(node) = n {
            if let Bind::Var(v, j) = &node.b {
                if *v == name {
                    return Ok(j.clone());
                }
            }
            n = node.next.as_ref();
        }
        if name == "ENV" {
            return Ok(builtin::env_object());
        }
        // jq refuses this when it compiles: status 3
        Err(Stop::Err(J::Obj(vec![("__pulsar_jq_compile".into(), J::Str(format!("${name} is not defined")))].into())))
    }

    fn if_<'a>(&self, arms: &'a [(Ast, Ast)], i: usize, els: Option<&'a Ast>, env: &Env<'a>, inp: &V, out: Out) -> Res {
        let (c, t) = &arms[i];
        self.eval(c, env, &V::plain(inp.v.clone()), &mut |cv| {
            if cv.v.truthy() {
                self.eval(t, env, inp, out)
            } else if i + 1 < arms.len() {
                self.if_(arms, i + 1, els, env, inp, out)
            } else {
                match els {
                    Some(e) => self.eval(e, env, inp, out),
                    None => out(inp.clone()),
                }
            }
        })
    }

    /// A string's parts, joined. With several results in more than one
    /// part, the later part is the outer loop, as in jq: `i` parts are
    /// still to go, before `tail`.
    #[allow(clippy::too_many_arguments)]
    fn string<'a>(
        &self,
        fmt: Option<&str>,
        parts: &'a [Part],
        i: usize,
        tail: String,
        env: &Env<'a>,
        inp: &V,
        out: Out,
    ) -> Res {
        if i == 0 {
            return out(V::plain(J::Str(tail)));
        }
        match &parts[i - 1] {
            Part::Text(t) => self.string(fmt, parts, i - 1, format!("{t}{tail}"), env, inp, out),
            Part::Expr(e) => self.eval(e, env, &V::plain(inp.v.clone()), &mut |v| {
                let s = match fmt {
                    Some(f) => builtin::format(f, &v.v)?,
                    None => v.v.tostring(),
                };
                self.string(fmt, parts, i - 1, format!("{s}{tail}"), env, inp, out)
            }),
        }
    }

    fn object<'a>(
        &self,
        items: &'a [(Key, Option<Ast>)],
        i: usize,
        acc: Vec<(String, J)>,
        env: &Env<'a>,
        inp: &V,
        out: Out,
    ) -> Res {
        if i == items.len() {
            return out(V::plain(J::Obj(acc.into())));
        }
        let (k, val) = &items[i];
        let plain = V::plain(inp.v.clone());
        // the key's values, then the value's: (key, value) pairs
        let mut keys: Vec<J> = Vec::new();
        match k {
            Key::Name(n) => keys.push(J::Str(n.clone())),
            Key::Var(n) => keys.push(J::Str(n.clone())),
            Key::Str(parts) => {
                self.string(None, parts, parts.len(), String::new(), env, &plain, &mut |v| {
                    keys.push(v.v);
                    Ok(())
                })?;
            }
            Key::Expr(e) => keys = self.vals(e, env, &plain)?,
        }
        for key in keys {
            let J::Str(key) = key else {
                return err(format!("Object keys must be strings"));
            };
            let vals: Vec<J> = match (val, k) {
                (Some(e), _) => self.vals(e, env, &plain)?,
                (None, Key::Var(n)) => vec![self.var(n, env)?],
                (None, _) => vec![builtin::index(&inp.v, &J::Str(key.clone()))?],
            };
            for v in vals {
                let mut a = acc.clone();
                json::set(&mut a, key.clone(), v);
                self.object(items, i + 1, a, env, inp, out)?;
            }
        }
        Ok(())
    }

    fn assign<'a>(&self, op: &str, l: &'a Ast, r: &'a Ast, env: &Env<'a>, inp: &V, out: Out) -> Res {
        let root = &inp.v;
        if op == "|=" {
            let paths = self.paths(l, env, root)?;
            let mut cur = root.clone();
            let mut gone: Vec<Vec<J>> = Vec::new();
            for p in paths {
                let old = builtin::getpath(&cur, &p)?;
                let mut new: Option<J> = None;
                let id = self.fresh();
                let r2 = self.eval(r, env, &V::plain(old), &mut |v| {
                    new = Some(v.v);
                    Err(Stop::Break(id))
                });
                match r2 {
                    Ok(()) => {}
                    Err(Stop::Break(b)) if b == id => {}
                    Err(e) => return Err(e),
                }
                match new {
                    Some(n) => cur = builtin::setpath(&cur, &p, n)?,
                    None => gone.push(p),
                }
            }
            if !gone.is_empty() {
                cur = builtin::delpaths(&cur, gone)?;
            }
            return out(V::plain(cur));
        }
        for rv in self.vals(r, env, inp)? {
            let paths = self.paths(l, env, root)?;
            let mut cur = root.clone();
            for p in paths {
                let new = if op == "=" {
                    rv.clone()
                } else {
                    let old = builtin::getpath(&cur, &p)?;
                    match op {
                        "//=" => {
                            if old.truthy() {
                                old
                            } else {
                                rv.clone()
                            }
                        }
                        _ => builtin::arith(op.chars().next().unwrap_or('+'), &old, &rv)?,
                    }
                };
                cur = builtin::setpath(&cur, &p, new)?;
            }
            out(V::plain(cur))?;
        }
        Ok(())
    }

    /// A call: a parameter or a definition in scope, else a builtin.
    pub fn call<'a>(&self, name: &'a str, args: &'a [Ast], env: &Env<'a>, inp: &V, out: Out) -> Res {
        let mut n = env.as_ref();
        while let Some(node) = n {
            match &node.b {
                Bind::Closure(c, ast, cenv) if *c == name && args.is_empty() => {
                    return self.eval(ast, cenv, inp, out);
                }
                Bind::Func(f, params, body) if *f == name && params.len() == args.len() => {
                    // its body sees itself and what was in scope where it
                    // was defined
                    let fenv: Env<'a> = Some(node.clone());
                    return self.apply(params, args, 0, fenv, body, env, inp, out);
                }
                _ => {}
            }
            n = node.next.as_ref();
        }
        builtin::call(self, name, args, env, inp, out)
    }

    #[allow(clippy::too_many_arguments)]
    fn apply<'a>(
        &self,
        params: &'a [String],
        args: &'a [Ast],
        i: usize,
        fenv: Env<'a>,
        body: &'a Ast,
        caller: &Env<'a>,
        inp: &V,
        out: Out,
    ) -> Res {
        if i == params.len() {
            return self.eval(body, &fenv, inp, out);
        }
        let p = params[i].as_str();
        match p.strip_prefix('$') {
            // `def f($a)`: f(a) with `a as $a` around its body
            Some(v) => self.eval(&args[i], caller, &V::plain(inp.v.clone()), &mut |x| {
                let e2 = bind(&fenv, Bind::Var(v, x.v));
                let e3 = bind(&e2, Bind::Closure(v, &args[i], caller.clone()));
                self.apply(params, args, i + 1, e3, body, caller, inp, out)
            }),
            None => {
                let e2 = bind(&fenv, Bind::Closure(p, &args[i], caller.clone()));
                self.apply(params, args, i + 1, e2, body, caller, inp, out)
            }
        }
    }
}

impl Default for Interp {
    fn default() -> Self {
        Interp::new()
    }
}

/// `error(null)`'s value as `try` sees it: jq's `break`.
fn is_break_signal(e: &J) -> bool {
    matches!(e, J::Obj(kv) if kv.len() == 1 && kv[0].0 == "__jq")
}

pub fn shown_plain(v: &J) -> String {
    v.compact()
}
