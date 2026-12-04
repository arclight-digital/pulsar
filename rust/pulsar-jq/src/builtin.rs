//! jq's operators and builtins, with jq 1.8.2's answers and messages. The
//! ones jq itself defines in jq (map, select, recurse, to_entries, walk...)
//! are PRELUDE, in jq.

use std::cmp::Ordering;

use crate::eval::{err, relay, Env, Interp, Out, Res, Stop, V};
use crate::json::{self, J};
use crate::num;
use crate::parse::Ast;
use crate::re;

pub const PRELUDE: &str = r#"
def tojson: __tojson;
def map(f): [.[] | f];
def select(f): if f then . else empty end;
def recurse(f): def r: ., (f | r); r;
def recurse: recurse(.[]?);
def values: select(. != null);
def nulls: select(. == null);
def strings: select(type == "string");
def numbers: select(type == "number");
def booleans: select(type == "boolean");
def arrays: select(type == "array");
def objects: select(type == "object");
def iterables: select(type == "array" or type == "object");
def scalars: select(type != "array" and type != "object");
def map_values(f): .[] |= f;
def add: reduce .[] as $x (null; . + $x);
def add(f): reduce f as $x (null; . + $x);
def to_entries: [keys_unsorted[] as $k | {key: $k, value: .[$k]}];
def from_entries: reduce .[] as $x ({};
    . + { ($x | if .key == null then .k // .name // .Name // .K // .Key else .key end
               | if type == "string" then . else __from_entries_key end):
          ($x | if has("value") then .value elif has("v") then .v else .Value end) });
def with_entries(f): to_entries | map(f) | from_entries;
def walk(f): def w: if type == "object" then map_values(w) elif type == "array" then map(w) else . end | f; w;
def any: reduce .[] as $x (false; . or $x);
def all: reduce .[] as $x (true; . and $x);
def any(f): reduce (.[] | f) as $x (false; . or $x);
def all(f): reduce (.[] | f) as $x (true; . and $x);
def any(g; cond): reduce (g | cond) as $x (false; . or $x);
def all(g; cond): reduce (g | cond) as $x (true; . and $x);
def isempty(g): label $go | (g | false, break $go), true;
def first(f): label $__first | (f | ., break $__first);
def last(f): reduce f as $x (null; $x);
def first: .[0];
def last: .[-1];
def nth($n): .[$n];
def until(cond; update): def _until: if cond then . else (update | _until) end; _until;
def while(cond; update): def _while: if cond then ., (update | _while) else empty end; _while;
def repeat(f): def _repeat: ., (f | _repeat); _repeat;
def in(xs): . as $x | xs | has($x);
def inside(xs): . as $x | xs | contains($x);
def paths: path(..) | select(length > 0);
def paths(node_filter): . as $dot | paths | select(. as $p | $dot | getpath($p) | node_filter);
def del(f): delpaths([path(f)]);
def todate: strftime("%Y-%m-%dT%H:%M:%SZ");
def index($i): indices($i) | .[0];
def rindex($i): indices($i) | .[-1:][0];
def join($x): reduce .[] as $i (null; (if . == null then "" else . + $x end) + ($i | if . == null then "" elif type == "boolean" or type == "number" then tojson else . end)) // "";
def ascii_downcase: __ascii(false);
def ascii_upcase: __ascii(true);
def capture(re): capture(re; null);
def test(re): test(re; null);
def match(re): match(re; null);
def scan(re): scan(re; null);
def sub(re; str): sub(re; str; "");
def gsub(re; str): sub(re; str; "g");
def gsub(re; str; $flags): sub(re; str; $flags + "g");
def finites: select(isinfinite or isnan | not);
def normals: select(isnormal);
def combinations: if length == 0 then [] else .[0][] as $x | (.[1:] | combinations) as $w | [$x] + $w end;
def env: $ENV;
def IN(s): any(s == .; .);
def IN(src; s): any(src == s; .);
.
"#;

pub fn kind_shown(v: &J) -> String {
    format!("{}{}", v.kind(), v.shown())
}

/// `.[k]` (jv_get)
pub fn index(t: &J, k: &J) -> Result<J, Stop> {
    match (t, k) {
        (J::Obj(kv), J::Str(s)) => Ok(kv.iter().find(|(n, _)| n == s).map(|(_, v)| v.clone()).unwrap_or(J::Null)),
        (J::Arr(a), J::Num(_)) => {
            let f = num::to_f64(k);
            if f.is_nan() {
                return Ok(J::Null);
            }
            let mut i = f.floor() as i64;
            if i < 0 {
                i += a.len() as i64;
            }
            Ok(if i < 0 { J::Null } else { a.get(i as usize).cloned().unwrap_or(J::Null) })
        }
        (J::Null, J::Str(_)) | (J::Null, J::Num(_)) | (J::Null, J::Null) => Ok(J::Null),
        (J::Arr(_), J::Obj(_)) | (J::Null, J::Obj(_)) | (J::Str(_), J::Obj(_)) => {
            let o = k;
            let get = |n: &str| match o {
                J::Obj(kv) => kv.iter().find(|(x, _)| x == n).map(|(_, v)| v.clone()).unwrap_or(J::Null),
                _ => J::Null,
            };
            slice(t, &get("start"), &get("end"))
        }
        (J::Arr(a), J::Arr(b)) => Ok(J::Arr(indices_arr(a, b).into())),
        _ => err(format!("Cannot index {} with {}{}", t.kind(), k.kind(), k.shown())),
    }
}

fn indices_arr(a: &[J], b: &[J]) -> Vec<J> {
    let mut out = Vec::new();
    if b.is_empty() {
        return out;
    }
    for i in 0..a.len() {
        if i + b.len() <= a.len() && a[i..i + b.len()].iter().zip(b).all(|(x, y)| x.same(y)) {
            out.push(json::int(i));
        }
    }
    out
}

fn bound(v: &J, len: usize, default: usize, up: bool) -> Result<usize, Stop> {
    match v {
        J::Null => Ok(default),
        J::Num(_) => {
            let f = num::to_f64(v);
            let mut i = if up { f.ceil() } else { f.floor() };
            if i < 0.0 {
                i += len as f64;
            }
            Ok(i.clamp(0.0, len as f64) as usize)
        }
        _ => err("Start and end indices of an array slice must be numbers"),
    }
}

/// `.[s:e]`
pub fn slice(t: &J, s: &J, e: &J) -> Result<J, Stop> {
    match t {
        J::Null => Ok(J::Null),
        J::Arr(a) => {
            let (s, e) = (bound(s, a.len(), 0, false)?, bound(e, a.len(), a.len(), true)?);
            Ok(J::Arr(if s < e { a[s..e].to_vec().into() } else { Vec::new().into() }))
        }
        J::Str(x) => {
            let cs: Vec<char> = x.chars().collect();
            let (s, e) = (bound(s, cs.len(), 0, false)?, bound(e, cs.len(), cs.len(), true)?);
            Ok(J::Str(if s < e { cs[s..e].iter().collect() } else { String::new() }))
        }
        o => err(format!("Cannot index {} with object", o.kind())),
    }
}

fn kind_order(v: &J) -> u8 {
    match v {
        J::Null => 0,
        J::Bool(false) => 1,
        J::Bool(true) => 2,
        J::Num(_) => 3,
        J::Str(_) => 4,
        J::Arr(_) => 5,
        J::Obj(_) => 6,
    }
}

/// jq's order of all values
pub fn cmp(a: &J, b: &J) -> Ordering {
    let (ka, kb) = (kind_order(a), kind_order(b));
    if ka != kb {
        return ka.cmp(&kb);
    }
    match (a, b) {
        (J::Num(x), J::Num(y)) => {
            if json::num_key(x) == json::num_key(y) {
                Ordering::Equal
            } else {
                num::lit_f64(x).partial_cmp(&num::lit_f64(y)).unwrap_or(Ordering::Equal)
            }
        }
        (J::Str(x), J::Str(y)) => x.as_bytes().cmp(y.as_bytes()),
        (J::Arr(x), J::Arr(y)) => {
            for (p, q) in x.iter().zip(y.iter()) {
                let o = cmp(p, q);
                if o != Ordering::Equal {
                    return o;
                }
            }
            x.len().cmp(&y.len())
        }
        (J::Obj(x), J::Obj(y)) => {
            let mut kx: Vec<&String> = x.iter().map(|(k, _)| k).collect();
            let mut ky: Vec<&String> = y.iter().map(|(k, _)| k).collect();
            kx.sort_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
            ky.sort_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
            let o = kx.iter().map(|k| k.as_bytes()).cmp(ky.iter().map(|k| k.as_bytes()));
            if o != Ordering::Equal {
                return o;
            }
            for k in kx {
                let p = x.iter().find(|(n, _)| n == k).map(|(_, v)| v);
                let q = y.iter().find(|(n, _)| n == k).map(|(_, v)| v);
                if let (Some(p), Some(q)) = (p, q) {
                    let o = cmp(p, q);
                    if o != Ordering::Equal {
                        return o;
                    }
                }
            }
            Ordering::Equal
        }
        _ => Ordering::Equal,
    }
}

fn merge(a: &[(String, J)], b: &[(String, J)], deep: bool) -> Vec<(String, J)> {
    let mut out = a.to_vec();
    for (k, v) in b {
        let cur = out.iter().position(|(n, _)| n == k);
        match (cur, v) {
            (Some(i), J::Obj(bv)) if deep => {
                if let J::Obj(av) = &out[i].1 {
                    out[i].1 = J::Obj(merge(av, bv, true).into());
                } else {
                    out[i].1 = v.clone();
                }
            }
            (Some(i), _) => out[i].1 = v.clone(),
            (None, _) => out.push((k.clone(), v.clone())),
        }
    }
    out
}

/// + - * / %
pub fn arith(op: char, a: &J, b: &J) -> Result<J, Stop> {
    let word = match op {
        '+' => "added",
        '-' => "subtracted",
        '*' => "multiplied",
        '/' => "divided",
        _ => "divided",
    };
    let bad = || err(format!("{} and {} cannot be {word}", kind_shown(a), kind_shown(b)));
    match op {
        '+' => match (a, b) {
            (J::Null, x) | (x, J::Null) => Ok(x.clone()),
            (J::Num(_), J::Num(_)) => Ok(num::from_f64(num::to_f64(a) + num::to_f64(b))),
            (J::Str(x), J::Str(y)) => Ok(J::Str(format!("{x}{y}"))),
            (J::Arr(x), J::Arr(y)) => Ok(J::Arr(x.iter().chain(y.iter()).cloned().collect::<Vec<_>>().into())),
            (J::Obj(x), J::Obj(y)) => Ok(J::Obj(merge(x, y, false).into())),
            _ => bad(),
        },
        '-' => match (a, b) {
            (J::Num(_), J::Num(_)) => Ok(num::from_f64(num::to_f64(a) - num::to_f64(b))),
            (J::Arr(x), J::Arr(y)) => Ok(J::Arr(x.iter().filter(|e| !y.iter().any(|f| e.same(f))).cloned().collect::<Vec<_>>().into())),
            _ => bad(),
        },
        '*' => match (a, b) {
            (J::Num(_), J::Num(_)) => Ok(num::from_f64(num::to_f64(a) * num::to_f64(b))),
            (J::Str(s), J::Num(_)) | (J::Num(_), J::Str(s)) => {
                let n = if matches!(a, J::Num(_)) { num::to_f64(a) } else { num::to_f64(b) };
                if n <= 0.0 || n.is_nan() {
                    Ok(J::Null)
                } else {
                    let reps = if n < 1.0 { 1 } else { n as usize };
                    Ok(J::Str(s.repeat(reps)))
                }
            }
            (J::Obj(x), J::Obj(y)) => Ok(J::Obj(merge(x, y, true).into())),
            _ => bad(),
        },
        '/' => match (a, b) {
            (J::Num(_), J::Num(_)) => {
                if num::to_f64(b) == 0.0 {
                    return err(format!(
                        "{} and {} cannot be divided because the divisor is zero",
                        kind_shown(a),
                        kind_shown(b)
                    ));
                }
                Ok(num::from_f64(num::to_f64(a) / num::to_f64(b)))
            }
            (J::Str(x), J::Str(y)) => Ok(J::Arr(split(x, y).into())),
            _ => bad(),
        },
        _ => match (a, b) {
            (J::Num(_), J::Num(_)) => {
                let (x, y) = (num::to_f64(a), num::to_f64(b));
                let (xi, yi) = (x as i64, y as i64);
                if yi == 0 {
                    return err(format!(
                        "{} and {} cannot be divided because the divisor is zero",
                        kind_shown(a),
                        kind_shown(b)
                    ));
                }
                let r = (xi.unsigned_abs() % yi.unsigned_abs()) as i64;
                Ok(num::from_f64(if xi < 0 { -r } else { r } as f64))
            }
            _ => bad(),
        },
    }
}

pub fn split(x: &str, sep: &str) -> Vec<J> {
    if x.is_empty() {
        return Vec::new();
    }
    if sep.is_empty() {
        return x.chars().map(|c| J::Str(c.to_string())).collect();
    }
    x.split(sep).map(|p| J::Str(p.to_string())).collect()
}

pub fn getpath(v: &J, p: &[J]) -> Result<J, Stop> {
    let mut cur = v.clone();
    for k in p {
        if matches!(cur, J::Null) {
            return Ok(J::Null);
        }
        cur = index(&cur, k)?;
    }
    Ok(cur)
}

pub fn setpath(v: &J, p: &[J], new: J) -> Result<J, Stop> {
    let Some((k, rest)) = p.split_first() else {
        return Ok(new);
    };
    match (v, k) {
        (J::Obj(_), J::Str(s)) | (J::Null, J::Str(s)) => {
            let mut kv = match v {
                J::Obj(kv) => kv.to_vec(),
                _ => Vec::new(),
            };
            let old = kv.iter().find(|(n, _)| n == s).map(|(_, x)| x.clone()).unwrap_or(J::Null);
            let nv = setpath(&old, rest, new)?;
            json::set(&mut kv, s.clone(), nv);
            Ok(J::Obj(kv.into()))
        }
        (J::Arr(_), J::Num(_)) | (J::Null, J::Num(_)) => {
            let mut a = match v {
                J::Arr(a) => a.to_vec(),
                _ => Vec::new(),
            };
            let mut i = num::to_i64(k);
            if i < 0 {
                i += a.len() as i64;
                if i < 0 {
                    return err("Out of bounds negative array index");
                }
            }
            let i = i as usize;
            if i > 0x1FFF_FFFF {
                return err("Array index too large");
            }
            while a.len() <= i {
                a.push(J::Null);
            }
            a[i] = setpath(&a[i].clone(), rest, new)?;
            Ok(J::Arr(a.into()))
        }
        (J::Arr(_), J::Obj(_)) | (J::Null, J::Obj(_)) => {
            let a = match v {
                J::Arr(a) => a.clone(),
                _ => Vec::new().into(),
            };
            let get = |n: &str| match k {
                J::Obj(kv) => kv.iter().find(|(x, _)| x == n).map(|(_, v)| v.clone()).unwrap_or(J::Null),
                _ => J::Null,
            };
            let (s, e) = (bound(&get("start"), a.len(), 0, false)?, bound(&get("end"), a.len(), a.len(), true)?);
            let e = e.max(s);
            let nv = setpath(&J::Arr(a[s..e].to_vec().into()), rest, new)?;
            let J::Arr(mid) = nv else {
                return err("A slice of an array can only be assigned another array");
            };
            let mut out = a[..s].to_vec();
            out.extend(mid.iter().cloned());
            out.extend_from_slice(&a[e..]);
            Ok(J::Arr(out.into()))
        }
        _ => err(format!("Cannot index {} with {}{}", v.kind(), k.kind(), k.shown())),
    }
}

fn delpath(v: &J, p: &[J]) -> Result<J, Stop> {
    let Some((k, rest)) = p.split_first() else {
        return Ok(J::Null);
    };
    if matches!(v, J::Null) {
        return Ok(J::Null);
    }
    if rest.is_empty() {
        return match (v, k) {
            (J::Obj(kv), J::Str(s)) => Ok(J::Obj(kv.iter().filter(|(n, _)| n != s).cloned().collect::<Vec<_>>().into())),
            (J::Arr(a), J::Num(_)) => {
                let mut i = num::to_i64(k);
                if i < 0 {
                    i += a.len() as i64;
                }
                let mut a = a.to_vec();
                if i >= 0 && (i as usize) < a.len() {
                    a.remove(i as usize);
                }
                Ok(J::Arr(a.into()))
            }
            (J::Arr(a), J::Obj(o)) => {
                let get = |n: &str| o.iter().find(|(x, _)| x == n).map(|(_, v)| v.clone()).unwrap_or(J::Null);
                let (s, e) = (bound(&get("start"), a.len(), 0, false)?, bound(&get("end"), a.len(), a.len(), true)?);
                let mut out = a[..s].to_vec();
                out.extend_from_slice(&a[e.max(s)..]);
                Ok(J::Arr(out.into()))
            }
            _ => err(format!("Cannot delete field at {} index of {}", index_word(k), v.kind())),
        };
    }
    let child = index(v, k)?;
    if matches!(child, J::Null) {
        return Ok(v.clone());
    }
    let nc = delpath(&child, rest)?;
    setpath(v, std::slice::from_ref(k), nc)
}

fn index_word(k: &J) -> &'static str {
    match k {
        J::Str(_) => "object",
        J::Num(_) => "array",
        _ => "that",
    }
}

pub fn delpaths(v: &J, mut paths: Vec<Vec<J>>) -> Result<J, Stop> {
    // longest and last first, so a deletion never moves one still to do
    paths.sort_by(|a, b| cmp(&J::Arr(b.clone().into()), &J::Arr(a.clone().into())));
    let mut cur = v.clone();
    for p in paths {
        if p.is_empty() {
            return Ok(J::Null);
        }
        cur = delpath(&cur, &p)?;
    }
    Ok(cur)
}

pub fn env_object() -> J {
    let mut kv: Vec<(String, J)> = std::env::vars_os()
        .map(|(k, v)| (k.to_string_lossy().into_owned(), J::Str(v.to_string_lossy().into_owned())))
        .collect();
    kv.dedup_by(|a, b| a.0 == b.0);
    J::Obj(kv.into())
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn base64(b: &[u8]) -> String {
    let mut o = String::new();
    for c in b.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        o.push(B64[(n >> 18) as usize & 63] as char);
        o.push(B64[(n >> 12) as usize & 63] as char);
        o.push(if c.len() > 1 { B64[(n >> 6) as usize & 63] as char } else { '=' });
        o.push(if c.len() > 2 { B64[n as usize & 63] as char } else { '=' });
    }
    o
}

/// jq's @base64d: every group of four it can take; what is left over is an
/// error only when it is a single character, and a character outside the
/// alphabet is one too.
fn base64d(v: &J, s: &str) -> Result<String, Stop> {
    let mut out: Vec<u8> = Vec::new();
    let mut acc: u32 = 0;
    let mut n = 0;
    let mut seen = 0;
    for &c in s.as_bytes() {
        if c == b'=' {
            break;
        }
        let Some(d) = B64.iter().position(|&x| x == c) else {
            return err(format!("{} is not valid base64 data", kind_shown(v)));
        };
        acc = acc << 6 | d as u32;
        n += 1;
        seen += 1;
        if n == 4 {
            out.extend_from_slice(&[(acc >> 16) as u8, (acc >> 8) as u8, acc as u8]);
            acc = 0;
            n = 0;
        }
    }
    match n {
        1 => return err(format!("{} trailing base64 byte found", kind_shown(v))),
        2 => out.push((acc >> 4) as u8),
        3 => out.extend_from_slice(&[(acc >> 10) as u8, (acc >> 2) as u8]),
        _ => {}
    }
    let _ = seen;
    Ok(crate::json::lossy(&out))
}

/// `@name`
pub fn format(name: &str, v: &J) -> Result<String, Stop> {
    match name {
        "text" => Ok(v.tostring()),
        "json" => Ok(v.compact()),
        "base64" => Ok(base64(v.tostring().as_bytes())),
        "base64d" => {
            let s = v.tostring();
            base64d(&J::Str(s.clone()), &s)
        }
        "tsv" | "csv" => {
            let J::Arr(a) = v else {
                return err(format!("{} cannot be {name}-formatted, only array", kind_shown(v)));
            };
            let mut parts = Vec::new();
            for x in a.iter() {
                parts.push(match x {
                    J::Null => String::new(),
                    J::Bool(b) => b.to_string(),
                    J::Num(n) => n.clone(),
                    J::Str(s) if name == "tsv" => {
                        s.replace('\\', "\\\\").replace('\t', "\\t").replace('\n', "\\n").replace('\r', "\\r")
                    }
                    J::Str(s) => format!("\"{}\"", s.replace('"', "\"\"")),
                    o => return err(format!("{} is not valid in a csv row", kind_shown(o))),
                });
            }
            Ok(parts.join(if name == "tsv" { "\t" } else { "," }))
        }
        "sh" => {
            let one = |x: &J| -> Result<String, Stop> {
                match x {
                    J::Str(s) => Ok(format!("'{}'", s.replace('\'', "'\\''"))),
                    J::Arr(_) | J::Obj(_) => err(format!("{} can not be escaped for shell", kind_shown(x))),
                    o => Ok(o.compact()),
                }
            };
            match v {
                J::Arr(a) => Ok(a.iter().map(one).collect::<Result<Vec<_>, _>>()?.join(" ")),
                o => one(o),
            }
        }
        "html" => Ok(v
            .tostring()
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('\'', "&#39;")
            .replace('"', "&quot;")),
        "uri" => {
            let mut o = String::new();
            for &c in v.tostring().as_bytes() {
                if c.is_ascii_alphanumeric() || b"-_.~".contains(&c) {
                    o.push(c as char);
                } else {
                    o.push_str(&format!("%{c:02X}"));
                }
            }
            Ok(o)
        }
        _ => err(format!("{name} is not a valid format")),
    }
}

fn contains(a: &J, b: &J) -> Result<bool, Stop> {
    match (a, b) {
        (J::Obj(x), J::Obj(y)) => {
            for (k, bv) in y.iter() {
                match x.iter().find(|(n, _)| n == k) {
                    Some((_, av)) => {
                        if !contains(av, bv)? {
                            return Ok(false);
                        }
                    }
                    None => return Ok(false),
                }
            }
            Ok(true)
        }
        (J::Arr(x), J::Arr(y)) => {
            for bv in y.iter() {
                let mut any = false;
                for av in x.iter() {
                    if av.kind() == bv.kind() && contains(av, bv)? {
                        any = true;
                        break;
                    }
                }
                if !any {
                    return Ok(false);
                }
            }
            Ok(true)
        }
        (J::Str(x), J::Str(y)) => Ok(x.contains(y.as_str())),
        _ if a.kind() == b.kind() => Ok(a.same(b)),
        _ => err(format!("{} and {} cannot have their containment checked", kind_shown(a), kind_shown(b))),
    }
}

/// seconds since the epoch as UTC's year, month, day, hour, minute, second
fn gmtime(t: i64) -> (i64, u32, u32, u32, u32, u32) {
    let days = t.div_euclid(86400);
    let secs = t.rem_euclid(86400);
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    (y, m, d, (secs / 3600) as u32, (secs % 3600 / 60) as u32, (secs % 60) as u32)
}

fn sorted(a: &[J]) -> Vec<J> {
    let mut v = a.to_vec();
    v.sort_by(cmp);
    v
}

fn want_arr<'v>(v: &'v J, what: &str) -> Result<&'v Vec<J>, Stop> {
    match v {
        J::Arr(a) => Ok(a),
        o => err(format!("{} cannot be {what}, as it is not an array", kind_shown(o))),
    }
}

fn one<'a>(it: &Interp, a: &'a Ast, env: &Env<'a>, inp: &V, f: &mut dyn FnMut(J) -> Res) -> Res {
    it.eval(a, env, &V::plain(inp.v.clone()), &mut |v| f(v.v))
}

/// each element with its key: `[f]` over it
fn keyed<'a>(it: &Interp, f: &'a Ast, env: &Env<'a>, a: &[J]) -> Result<Vec<(J, J)>, Stop> {
    let mut out = Vec::new();
    for x in a {
        let k = it.vals(f, env, &V::plain(x.clone()))?;
        out.push((J::Arr(k.into()), x.clone()));
    }
    Ok(out)
}

fn str_arg(v: &J) -> Option<&str> {
    match v {
        J::Str(s) => Some(s),
        _ => None,
    }
}

fn ok(out: Out, j: J) -> Res {
    out(V::plain(j))
}

const MONTHS: [&str; 12] =
    ["January", "February", "March", "April", "May", "June", "July", "August", "September", "October", "November", "December"];
const DAYS: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];

pub fn call<'a>(it: &Interp, name: &'a str, args: &'a [Ast], env: &Env<'a>, inp: &V, out: Out) -> Res {
    let v = &inp.v;
    match (name, args.len()) {
        ("empty", 0) => Ok(()),
        ("error", 0) => Err(Stop::Err(v.clone())),
        ("error", 1) => one(it, &args[0], env, inp, &mut |m| Err(Stop::Err(m))),
        ("not", 0) => ok(out, J::Bool(!v.truthy())),
        ("length", 0) => match v.length() {
            Ok(n) => ok(out, n),
            Err(e) => err(e.msg),
        },
        ("utf8bytelength", 0) => match v {
            J::Str(s) => ok(out, json::int(s.len())),
            o => err(format!("{} only strings have UTF-8 byte length", kind_shown(o))),
        },
        ("keys", 0) | ("keys_unsorted", 0) => match v {
            J::Obj(kv) => {
                let mut ks: Vec<&String> = kv.iter().map(|(k, _)| k).collect();
                if name == "keys" {
                    ks.sort_by(|a, b| a.as_bytes().cmp(b.as_bytes()));
                }
                ok(out, J::Arr(ks.into_iter().map(|k| J::Str(k.clone())).collect::<Vec<_>>().into()))
            }
            J::Arr(a) => ok(out, J::Arr((0..a.len()).map(json::int).collect::<Vec<_>>().into())),
            o => err(format!("{} has no keys", kind_shown(o))),
        },
        ("has", 1) => one(it, &args[0], env, inp, &mut |k| match (v, &k) {
            (J::Obj(kv), J::Str(s)) => ok(out, J::Bool(kv.iter().any(|(n, _)| n == s))),
            (J::Arr(a), J::Num(_)) => {
                let i = num::to_f64(&k);
                ok(out, J::Bool(i >= 0.0 && (i as usize) < a.len()))
            }
            (J::Null, J::Str(_)) | (J::Null, J::Num(_)) => ok(out, J::Bool(false)),
            _ => err(format!("Cannot check whether {} has a {} key", v.kind(), k.kind())),
        }),
        ("contains", 1) => one(it, &args[0], env, inp, &mut |b| ok(out, J::Bool(contains(v, &b)?))),
        ("type", 0) => ok(out, J::Str(v.kind().into())),
        ("tostring", 0) => ok(out, J::Str(v.tostring())),
        ("__tojson", 0) => ok(out, J::Str(v.compact())),
        ("tonumber", 0) => match v {
            J::Num(_) => ok(out, v.clone()),
            J::Str(s) => match json::canon(s) {
                Some(n) => ok(out, J::Num(n)),
                None => err(format!("{} cannot be parsed as a number", kind_shown(v))),
            },
            o => err(format!("{} cannot be parsed as a number", kind_shown(o))),
        },
        ("fromjson", 0) => match v {
            J::Str(s) => match json::parse_all(s.as_bytes()) {
                Ok(vals) if vals.len() == 1 => ok(out, vals.into_iter().next().unwrap_or(J::Null)),
                Ok(vals) if vals.is_empty() => err(format!("Expected JSON value (while parsing '{s}')")),
                Ok(_) => err(format!("Unexpected extra JSON values (while parsing '{s}')")),
                Err(m) => err(format!("{m} (while parsing '{s}')")),
            },
            o => err(format!("{} only strings can be parsed", kind_shown(o))),
        },
        ("__from_entries_key", 0) => err(format!("Cannot use {} as object key", kind_shown(v))),
        ("__ascii", 1) => {
            let up = matches!(&args[0], Ast::Lit(J::Bool(true)));
            match v {
                J::Str(s) => ok(out, J::Str(if up { s.to_ascii_uppercase() } else { s.to_ascii_lowercase() })),
                _ => err("explode input must be a string"),
            }
        }
        ("ltrimstr", 1) | ("rtrimstr", 1) | ("startswith", 1) | ("endswith", 1) => {
            one(it, &args[0], env, inp, &mut |x| match (v, &x) {
                (J::Str(s), J::Str(p)) => ok(
                    out,
                    match name {
                        "ltrimstr" => J::Str(s.strip_prefix(p.as_str()).unwrap_or(s).to_string()),
                        "rtrimstr" => J::Str(s.strip_suffix(p.as_str()).unwrap_or(s).to_string()),
                        "startswith" => J::Bool(s.starts_with(p.as_str())),
                        _ => J::Bool(s.ends_with(p.as_str())),
                    },
                ),
                _ => {
                    if name.ends_with("trimstr") && !matches!(v, J::Str(_)) {
                        // jq 1.8.2: its startswith refuses first
                        let w = if name == "ltrimstr" { "startswith" } else { "endswith" };
                        return err(format!("{w}() requires string inputs"));
                    }
                    if name.ends_with("trimstr") {
                        return ok(out, v.clone());
                    }
                    err(format!("{name}() requires string inputs"))
                }
            })
        }
        ("trim", 0) | ("ltrim", 0) | ("rtrim", 0) => match v {
            J::Str(s) => {
                let ws = |c: char| matches!(c, ' ' | '\t' | '\n' | '\r' | '\u{b}' | '\u{c}');
                ok(
                    out,
                    J::Str(
                        match name {
                            "trim" => s.trim_matches(ws),
                            "ltrim" => s.trim_start_matches(ws),
                            _ => s.trim_end_matches(ws),
                        }
                        .to_string(),
                    ),
                )
            }
            o => err(format!("{} cannot be trimmed", kind_shown(o))),
        },
        ("split", 1) => one(it, &args[0], env, inp, &mut |sep| match (v, &sep) {
            (J::Str(s), J::Str(p)) => ok(out, J::Arr(split(s, p).into())),
            _ => err("split input and separator must be strings"),
        }),
        ("indices", 1) => one(it, &args[0], env, inp, &mut |x| match (v, &x) {
            (J::Null, _) => ok(out, J::Null),
            (J::Arr(a), J::Arr(b)) => ok(out, J::Arr(indices_arr(a, b).into())),
            (J::Arr(a), _) => {
                ok(out, J::Arr(a.iter().enumerate().filter(|(_, e)| e.same(&x)).map(|(i, _)| json::int(i)).collect::<Vec<_>>().into()))
            }
            (J::Str(s), J::Str(p)) => {
                let mut o = Vec::new();
                if !p.is_empty() {
                    let (sb, pb) = (s.as_bytes(), p.as_bytes());
                    let mut i = 0;
                    while i + pb.len() <= sb.len() {
                        if &sb[i..i + pb.len()] == pb {
                            o.push(json::int(s[..i].chars().count()));
                        }
                        i += 1;
                    }
                }
                ok(out, J::Arr(o.into()))
            }
            _ => err(format!("Cannot determine indices of {} in {}", x.kind(), v.kind())),
        }),
        ("test", 2) | ("capture", 2) | ("scan", 2) | ("match", 2) => {
            let J::Str(s) = v else {
                return err(format!("{} cannot be matched, as it is not a string", kind_shown(v)));
            };
            for flags in it.vals(&args[1], env, inp)? {
                for pat in it.vals(&args[0], env, inp)? {
                    let (Some(pat), fl) = (str_arg(&pat), &flags) else {
                        return err(format!("{} not a string or array", pat.kind()));
                    };
                    let fl = match fl {
                        J::Null => "",
                        J::Str(f) => f.as_str(),
                        o => return err(format!("{} is not a string", kind_shown(o))),
                    };
                    let rx = re::Regex::new(pat, fl).map_err(|m| Stop::Err(J::Str(m)))?;
                    let cs: Vec<char> = s.chars().collect();
                    match name {
                        "test" => ok(out, J::Bool(rx.find(&cs, 0).is_some()))?,
                        "match" => {
                            for m in rx.find_all(&cs, fl.contains('g')) {
                                ok(out, rx.match_object(&cs, &m))?;
                            }
                        }
                        "capture" => {
                            for m in rx.find_all(&cs, fl.contains('g')) {
                                ok(out, rx.capture_object(&cs, &m))?;
                            }
                        }
                        _ => {
                            for m in rx.find_all(&cs, true) {
                                if m.groups.len() > 1 {
                                    let gs = m.groups[1..]
                                        .iter()
                                        .map(|g| match g {
                                            Some((a, b)) => J::Str(cs[*a..*b].iter().collect()),
                                            None => J::Null,
                                        })
                                        .collect::<Vec<_>>();
                                    ok(out, J::Arr(gs.into()))?;
                                } else {
                                    ok(out, J::Str(cs[m.start..m.end].iter().collect()))?;
                                }
                            }
                        }
                    }
                }
            }
            Ok(())
        }
        ("sub", 3) => {
            let J::Str(s) = v else {
                return err(format!("{} cannot be matched, as it is not a string", kind_shown(v)));
            };
            for flags in it.vals(&args[2], env, inp)? {
                for pat in it.vals(&args[0], env, inp)? {
                    let Some(pat) = str_arg(&pat) else {
                        return err(format!("{} not a string or array", pat.kind()));
                    };
                    let fl = str_arg(&flags).unwrap_or("");
                    let global = fl.contains('g');
                    let rx = re::Regex::new(pat, &fl.replace('g', "")).map_err(|m| Stop::Err(J::Str(m)))?;
                    let cs: Vec<char> = s.chars().collect();
                    let ms = rx.find_all(&cs, global);
                    // each match's replacement: its results multiply the
                    // answers, the first match the outer loop
                    let mut results: Vec<String> = vec![String::new()];
                    let mut at = 0;
                    for m in &ms {
                        let before: String = cs[at..m.start].iter().collect();
                        let cap = rx.capture_object(&cs, m);
                        let reps = it.vals(&args[1], env, &V::plain(cap))?;
                        let mut next = Vec::new();
                        for r in &results {
                            for rep in &reps {
                                let J::Str(rep) = rep else {
                                    return err(format!("{} cannot be added to a string", kind_shown(rep)));
                                };
                                next.push(format!("{r}{before}{rep}"));
                            }
                        }
                        results = next;
                        at = m.end;
                    }
                    let rest: String = cs[at..].iter().collect();
                    for r in results {
                        ok(out, J::Str(format!("{r}{rest}")))?;
                    }
                }
            }
            Ok(())
        }
        ("limit", 2) => {
            for n in it.vals(&args[0], env, inp)? {
                let n = num::to_f64(&n);
                if n <= 0.0 {
                    continue;
                }
                let n = n as usize;
                let id = it.fresh();
                let mut seen = 0;
                let (r, down) = relay(out, |o| {
                    it.eval(&args[1], env, inp, &mut |x| {
                        seen += 1;
                        o(x)?;
                        if seen >= n {
                            Err(Stop::Break(id))
                        } else {
                            Ok(())
                        }
                    })
                });
                if let Some(d) = down {
                    return Err(d);
                }
                match r {
                    Err(Stop::Break(b)) if b == id => {}
                    other => other?,
                }
            }
            Ok(())
        }
        ("range", 1) => one(it, &args[0], env, inp, &mut |n| {
            let n = num::to_f64(&n);
            let mut i = 0.0;
            while i < n {
                ok(out, num::from_f64(i))?;
                i += 1.0;
            }
            Ok(())
        }),
        ("range", 2) => {
            for to in it.vals(&args[1], env, inp)? {
                for from in it.vals(&args[0], env, inp)? {
                    let (mut i, n) = (num::to_f64(&from), num::to_f64(&to));
                    while i < n {
                        ok(out, num::from_f64(i))?;
                        i += 1.0;
                    }
                }
            }
            Ok(())
        }
        ("floor", 0) | ("ceil", 0) | ("round", 0) | ("sqrt", 0) | ("fabs", 0) | ("abs", 0) => match v {
            J::Num(n) => {
                let f = num::to_f64(v);
                if name == "abs" {
                    return ok(out, J::Num(n.trim_start_matches('-').to_string()));
                }
                ok(
                    out,
                    num::from_f64(match name {
                        "floor" => f.floor(),
                        "ceil" => f.ceil(),
                        "round" => f.round(),
                        "sqrt" => f.sqrt(),
                        _ => f.abs(),
                    }),
                )
            }
            o => err(format!("{} number required", kind_shown(o))),
        },
        ("isnan", 0) | ("isinfinite", 0) | ("isnormal", 0) => ok(out, J::Bool(name == "isnormal" && num::to_f64(v) != 0.0)),
        ("now", 0) => {
            let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0);
            ok(out, num::from_f64(t))
        }
        ("strftime", 1) => one(it, &args[0], env, inp, &mut |f| {
            let J::Num(_) = v else {
                return err("strftime/1 requires parsed datetime inputs");
            };
            let Some(f) = str_arg(&f) else {
                return err("strftime/1 requires a string format");
            };
            let secs = num::to_f64(v).floor() as i64;
            let (y, mo, d, h, mi, s) = gmtime(secs);
            // 1970-01-01 was a Thursday
            let wday = (secs.div_euclid(86400) + 4).rem_euclid(7) as usize;
            let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
            let yday = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334][(mo - 1) as usize] + d - 1 + u32::from(leap && mo > 2);
            let mut o = String::new();
            let mut cs = f.chars();
            while let Some(c) = cs.next() {
                if c != '%' {
                    o.push(c);
                    continue;
                }
                match cs.next() {
                    Some('Y') => o.push_str(&y.to_string()),
                    Some('m') => o.push_str(&format!("{mo:02}")),
                    Some('d') => o.push_str(&format!("{d:02}")),
                    Some('H') => o.push_str(&format!("{h:02}")),
                    Some('M') => o.push_str(&format!("{mi:02}")),
                    Some('S') => o.push_str(&format!("{s:02}")),
                    Some('Z') => o.push_str("GMT"),
                    Some('e') => o.push_str(&format!("{d:2}")),
                    Some('b') => o.push_str(&MONTHS[(mo - 1) as usize][..3]),
                    Some('B') => o.push_str(MONTHS[(mo - 1) as usize]),
                    Some('a') => o.push_str(&DAYS[wday][..3]),
                    Some('A') => o.push_str(DAYS[wday]),
                    Some('j') => o.push_str(&format!("{:03}", yday + 1)),
                    Some('%') => o.push('%'),
                    Some(x) => return err(format!("pulsar-jq: strftime %{x} is not supported")),
                    None => o.push('%'),
                }
            }
            ok(out, J::Str(o))
        }),
        ("sort", 0) => ok(out, J::Arr(sorted(want_arr(v, "sorted")?).into())),
        ("unique", 0) => {
            let mut s = sorted(want_arr(v, "sorted")?);
            s.dedup_by(|a, b| cmp(a, b) == Ordering::Equal);
            ok(out, J::Arr(s.into()))
        }
        ("min", 0) | ("max", 0) => {
            let a = want_arr(v, "iterated over")?;
            let mut best: Option<&J> = None;
            for x in a {
                best = match best {
                    None => Some(x),
                    Some(b) => {
                        let o = cmp(x, b);
                        // max takes the last of equals, min the first
                        if (name == "max" && o != Ordering::Less) || (name == "min" && o == Ordering::Less) {
                            Some(x)
                        } else {
                            Some(b)
                        }
                    }
                };
            }
            ok(out, best.cloned().unwrap_or(J::Null))
        }
        ("reverse", 0) => match v {
            J::Arr(a) => ok(out, J::Arr(a.iter().rev().cloned().collect::<Vec<_>>().into())),
            J::Str(s) => ok(out, J::Str(s.chars().rev().collect())),
            J::Null => ok(out, J::Arr(Vec::new().into())),
            o => err(format!("Cannot reverse {}", kind_shown(o))),
        },
        ("sort_by", 1) | ("group_by", 1) | ("unique_by", 1) | ("min_by", 1) | ("max_by", 1) => {
            let what = match name {
                "sort_by" => "sorted",
                "group_by" => "grouped",
                _ => "iterated over",
            };
            let a = want_arr(v, what)?;
            let mut ks = keyed(it, &args[0], env, a)?;
            match name {
                "min_by" | "max_by" => {
                    let mut best: Option<&(J, J)> = None;
                    for x in &ks {
                        best = match best {
                            None => Some(x),
                            Some(b) => {
                                let o = cmp(&x.0, &b.0);
                                if (name == "max_by" && o != Ordering::Less) || (name == "min_by" && o == Ordering::Less) {
                                    Some(x)
                                } else {
                                    Some(b)
                                }
                            }
                        };
                    }
                    ok(out, best.map(|b| b.1.clone()).unwrap_or(J::Null))
                }
                _ => {
                    ks.sort_by(|a, b| cmp(&a.0, &b.0));
                    if name == "sort_by" {
                        return ok(out, J::Arr(ks.into_iter().map(|x| x.1).collect::<Vec<_>>().into()));
                    }
                    let mut groups: Vec<(J, Vec<J>)> = Vec::new();
                    for (k, x) in ks {
                        match groups.last_mut() {
                            Some(g) if cmp(&g.0, &k) == Ordering::Equal => g.1.push(x),
                            _ => groups.push((k, vec![x])),
                        }
                    }
                    if name == "group_by" {
                        ok(out, J::Arr(groups.into_iter().map(|g| J::Arr((g.1).into())).collect::<Vec<_>>().into()))
                    } else {
                        ok(out, J::Arr(groups.into_iter().filter_map(|g| g.1.into_iter().next()).collect::<Vec<_>>().into()))
                    }
                }
            }
        }
        ("flatten", 0) | ("flatten", 1) => {
            let depths = if args.is_empty() { vec![J::Num("1000000000".into())] } else { it.vals(&args[0], env, inp)? };
            fn flat(a: &[J], d: i64, o: &mut Vec<J>) {
                for x in a {
                    match x {
                        J::Arr(b) if d > 0 => flat(b, d - 1, o),
                        _ => o.push(x.clone()),
                    }
                }
            }
            for d in depths {
                let a = want_arr(v, "flattened")?;
                let mut o = Vec::new();
                flat(a, num::to_i64(&d), &mut o);
                ok(out, J::Arr(o.into()))?;
            }
            Ok(())
        }
        ("path", 1) => {
            for p in it.paths(&args[0], env, v)? {
                ok(out, J::Arr(p.into()))?;
            }
            Ok(())
        }
        ("getpath", 1) => one(it, &args[0], env, inp, &mut |p| {
            let J::Arr(p) = p else {
                return err("Path must be specified as an array");
            };
            let got = match getpath(v, &p) {
                Ok(g) => g,
                Err(Stop::Err(_)) => return err(format!("Cannot index {} with path", v.kind())),
                Err(e) => return Err(e),
            };
            let np = inp.p.as_ref().map(|base| {
                let mut b = base.clone();
                b.extend(p.iter().cloned());
                b
            });
            out(V { p: np, v: got })
        }),
        ("setpath", 2) => {
            for nv in it.vals(&args[1], env, inp)? {
                for p in it.vals(&args[0], env, inp)? {
                    let J::Arr(p) = p else {
                        return err("Path must be specified as an array");
                    };
                    ok(out, setpath(v, &p, nv.clone())?)?;
                }
            }
            Ok(())
        }
        ("delpaths", 1) => one(it, &args[0], env, inp, &mut |ps| {
            let J::Arr(ps) = ps else {
                return err("Paths must be specified as an array");
            };
            let mut paths = Vec::new();
            for p in ps.iter() {
                match p {
                    J::Arr(p) => paths.push(p.to_vec()),
                    _ => return err("Path must be specified as an array"),
                }
            }
            ok(out, delpaths(v, paths)?)
        }),
        ("input", 0) | ("inputs", 0) | ("input_line_number", 0) | ("debug", 0) | ("stderr", 0) | ("halt", 0) => {
            err(format!("pulsar-jq: {name} is not supported"))
        }
        ("infinite", 0) => ok(out, num::from_f64(f64::INFINITY)),
        ("nan", 0) => ok(out, J::Null),
        _ => Err(Stop::Err(J::Obj(vec![(
            "__pulsar_jq_compile".into(),
            J::Str(format!("{name}/{} is not defined", args.len())),
        )].into()))),
    }
}
