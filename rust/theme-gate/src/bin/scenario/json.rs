//! JSON as the original's json module had it: objects keep their keys in
//! the order they were made (or read), numbers stay int or float as written,
//! and dump() writes what json.dumps(v, indent=1) did, ASCII-escaped. Hand
//! written so the gate's reports come out key for key as before, which a
//! sorted map would not.

#[derive(Clone, Debug, PartialEq)]
pub enum Json {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    List(Vec<Json>),
    Obj(Vec<(String, Json)>),
}

impl Json {
    pub fn get(&self, k: &str) -> Option<&Json> {
        match self {
            Json::Obj(kv) => kv.iter().find(|(key, _)| key == k).map(|(_, v)| v),
            _ => None,
        }
    }
    /// Python's `rec.get(k)`, falsy as None: a missing key, null, false,
    /// 0, "", [] and {} are all None here.
    pub fn truthy(&self, k: &str) -> Option<&Json> {
        self.get(k).filter(|v| v.is_truthy())
    }
    pub fn is_truthy(&self) -> bool {
        match self {
            Json::Null => false,
            Json::Bool(b) => *b,
            Json::Int(i) => *i != 0,
            Json::Float(f) => *f != 0.0,
            Json::Str(s) => !s.is_empty(),
            Json::List(l) => !l.is_empty(),
            Json::Obj(o) => !o.is_empty(),
        }
    }
    pub fn num(&self) -> Option<f64> {
        match self {
            Json::Int(i) => Some(*i as f64),
            Json::Float(f) => Some(*f),
            // a bool is an int to isinstance(v, (int, float))
            Json::Bool(b) => Some(*b as i64 as f64),
            _ => None,
        }
    }
    pub fn str(&self) -> Option<&str> {
        match self {
            Json::Str(s) => Some(s),
            _ => None,
        }
    }
    pub fn list(&self) -> Option<&Vec<Json>> {
        match self {
            Json::List(l) => Some(l),
            _ => None,
        }
    }
    pub fn set(&mut self, k: &str, v: Json) {
        if let Json::Obj(kv) = self {
            if let Some(slot) = kv.iter_mut().find(|(key, _)| key == k) {
                slot.1 = v;
            } else {
                kv.push((k.to_string(), v));
            }
        }
    }
    pub fn obj() -> Json {
        Json::Obj(Vec::new())
    }
    pub fn strs<S: AsRef<str>>(items: &[S]) -> Json {
        Json::List(items.iter().map(|s| Json::Str(s.as_ref().to_string())).collect())
    }

    /// json.dumps(v, indent=1)
    pub fn dump(&self) -> String {
        self.dump_indent(1)
    }

    /// json.dumps(v, indent=n)
    pub fn dump_indent(&self, n: usize) -> String {
        let mut out = String::new();
        dump(self, 0, n, &mut out);
        out
    }

    /// json.dumps(v): one line, ", " and ": " between things
    pub fn dumps(&self) -> String {
        match self {
            Json::List(l) => format!("[{}]", l.iter().map(Json::dumps).collect::<Vec<_>>().join(", ")),
            Json::Obj(o) => format!(
                "{{{}}}",
                o.iter()
                    .map(|(k, v)| {
                        let mut key = String::new();
                        esc(k, &mut key);
                        format!("{key}: {}", v.dumps())
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            v => v.dump(),
        }
    }

    /// The i-th item of a list; null when there is none.
    pub fn at(&self, i: usize) -> &Json {
        const NULL: Json = Json::Null;
        match self {
            Json::List(l) => l.get(i).unwrap_or(&NULL),
            _ => &NULL,
        }
    }

    /// Python's str(): a string as it is, anything else its repr.
    pub fn py_str(&self) -> String {
        match self {
            Json::Str(s) => s.clone(),
            v => v.repr(),
        }
    }

    pub fn len(&self) -> usize {
        match self {
            Json::List(l) => l.len(),
            Json::Obj(o) => o.len(),
            Json::Str(s) => s.chars().count(),
            _ => 0,
        }
    }

    /// Python's repr() of the value json.loads would have made of it: what
    /// an f-string printed ({'a': 1}, [1.5, None], True, 'x').
    pub fn repr(&self) -> String {
        match self {
            Json::Null => "None".into(),
            Json::Bool(b) => if *b { "True" } else { "False" }.into(),
            Json::Int(i) => i.to_string(),
            Json::Float(f) => py_float(*f),
            Json::Str(s) => py_repr_str(s),
            Json::List(l) => format!("[{}]", l.iter().map(Json::repr).collect::<Vec<_>>().join(", ")),
            Json::Obj(o) => format!(
                "{{{}}}",
                o.iter().map(|(k, v)| format!("{}: {}", py_repr_str(k), v.repr())).collect::<Vec<_>>().join(", ")
            ),
        }
    }
}

/// Python's repr() of a float: always a point or an exponent.
pub fn py_float(f: f64) -> String {
    if f.is_nan() {
        return "nan".into();
    }
    if f.is_infinite() {
        return if f > 0.0 { "inf" } else { "-inf" }.into();
    }
    let a = f.abs();
    if a != 0.0 && !(1e-4..1e16).contains(&a) {
        // 1e-05, 1e+16: Rust's {:e} is 1e-5, 1e16
        let s = format!("{f:e}");
        let (m, e) = s.split_once('e').unwrap_or((&s, "0"));
        let e: i32 = e.parse().unwrap_or(0);
        return format!("{m}e{}{:02}", if e < 0 { '-' } else { '+' }, e.abs());
    }
    let s = format!("{f}");
    if s.contains('.') { s } else { format!("{s}.0") }
}

/// Python's repr() of a str.
pub fn py_repr_str(s: &str) -> String {
    let q = if s.contains('\'') && !s.contains('"') { '"' } else { '\'' };
    let mut out = String::new();
    out.push(q);
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == q => {
                out.push('\\');
                out.push(c);
            }
            c if (c as u32) < 0x20 || c as u32 == 0x7f => out.push_str(&format!("\\x{:02x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push(q);
    out
}

/// A list of strings as Python printed one: ['a', 'b'].
pub fn py_list(items: &[String]) -> String {
    format!("[{}]", items.iter().map(|s| py_repr_str(s)).collect::<Vec<_>>().join(", "))
}

fn esc(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 || (c as u32) > 0x7e => {
                let mut b = [0u16; 2];
                for u in c.encode_utf16(&mut b) {
                    out.push_str(&format!("\\u{:04x}", u));
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn dump(v: &Json, level: usize, step: usize, out: &mut String) {
    let pad = |n: usize, out: &mut String| {
        out.push('\n');
        out.push_str(&" ".repeat(n * step));
    };
    match v {
        Json::Null => out.push_str("null"),
        Json::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Json::Int(i) => out.push_str(&i.to_string()),
        Json::Float(f) => out.push_str(&if f.is_nan() {
            "NaN".to_string()
        } else if f.is_infinite() {
            if *f > 0.0 { "Infinity" } else { "-Infinity" }.to_string()
        } else {
            py_float(*f)
        }),
        Json::Str(s) => esc(s, out),
        Json::List(l) if l.is_empty() => out.push_str("[]"),
        Json::Obj(o) if o.is_empty() => out.push_str("{}"),
        Json::List(l) => {
            out.push('[');
            for (i, x) in l.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                pad(level + 1, out);
                dump(x, level + 1, step, out);
            }
            pad(level, out);
            out.push(']');
        }
        Json::Obj(o) => {
            out.push('{');
            for (i, (k, x)) in o.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                pad(level + 1, out);
                esc(k, out);
                out.push_str(": ");
                dump(x, level + 1, step, out);
            }
            pad(level, out);
            out.push('}');
        }
    }
}

/// json.loads: None when it is not JSON.
pub fn parse(s: &str) -> Option<Json> {
    let mut p = P { b: s.as_bytes(), i: 0 };
    p.ws();
    let v = p.value()?;
    p.ws();
    (p.i == p.b.len()).then_some(v)
}

struct P<'a> {
    b: &'a [u8],
    i: usize,
}

impl P<'_> {
    fn ws(&mut self) {
        while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b'\t' | b'\n' | b'\r') {
            self.i += 1;
        }
    }
    fn lit(&mut self, w: &str) -> bool {
        if self.b[self.i..].starts_with(w.as_bytes()) {
            self.i += w.len();
            true
        } else {
            false
        }
    }
    fn value(&mut self) -> Option<Json> {
        let c = *self.b.get(self.i)?;
        match c {
            b'n' => self.lit("null").then_some(Json::Null),
            b't' => self.lit("true").then_some(Json::Bool(true)),
            b'f' => self.lit("false").then_some(Json::Bool(false)),
            b'N' => self.lit("NaN").then_some(Json::Float(f64::NAN)),
            b'I' => self.lit("Infinity").then_some(Json::Float(f64::INFINITY)),
            b'"' => self.string().map(Json::Str),
            b'[' => {
                self.i += 1;
                let mut l = Vec::new();
                self.ws();
                if self.lit("]") {
                    return Some(Json::List(l));
                }
                loop {
                    self.ws();
                    l.push(self.value()?);
                    self.ws();
                    if self.lit(",") {
                        continue;
                    }
                    return self.lit("]").then_some(Json::List(l));
                }
            }
            b'{' => {
                self.i += 1;
                let mut o: Vec<(String, Json)> = Vec::new();
                self.ws();
                if self.lit("}") {
                    return Some(Json::Obj(o));
                }
                loop {
                    self.ws();
                    let k = self.string()?;
                    self.ws();
                    if !self.lit(":") {
                        return None;
                    }
                    self.ws();
                    let v = self.value()?;
                    // a repeated key: the last one wins, where the first stood
                    if let Some(slot) = o.iter_mut().find(|(key, _)| *key == k) {
                        slot.1 = v;
                    } else {
                        o.push((k, v));
                    }
                    self.ws();
                    if self.lit(",") {
                        continue;
                    }
                    return self.lit("}").then_some(Json::Obj(o));
                }
            }
            _ => self.number(),
        }
    }
    fn number(&mut self) -> Option<Json> {
        if self.lit("-Infinity") {
            return Some(Json::Float(f64::NEG_INFINITY));
        }
        let start = self.i;
        let mut float = false;
        while self.i < self.b.len() {
            match self.b[self.i] {
                b'0'..=b'9' | b'-' | b'+' => {}
                b'.' | b'e' | b'E' => float = true,
                _ => break,
            }
            self.i += 1;
        }
        let t = std::str::from_utf8(&self.b[start..self.i]).ok()?;
        if t.is_empty() {
            return None;
        }
        if float {
            t.parse().ok().map(Json::Float)
        } else {
            t.parse::<i64>().ok().map(Json::Int).or_else(|| t.parse().ok().map(Json::Float))
        }
    }
    fn string(&mut self) -> Option<String> {
        if !self.lit("\"") {
            return None;
        }
        let mut out = String::new();
        loop {
            let c = *self.b.get(self.i)?;
            self.i += 1;
            match c {
                b'"' => return Some(out),
                b'\\' => {
                    let e = *self.b.get(self.i)?;
                    self.i += 1;
                    match e {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{8}'),
                        b'f' => out.push('\u{c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let mut u = self.hex4()?;
                            if (0xd800..0xdc00).contains(&u) && self.b[self.i..].starts_with(b"\\u") {
                                self.i += 2;
                                let lo = self.hex4()?;
                                u = 0x10000 + ((u - 0xd800) << 10) + (lo.wrapping_sub(0xdc00) & 0x3ff);
                            }
                            out.push(char::from_u32(u).unwrap_or('\u{fffd}'));
                        }
                        _ => return None,
                    }
                }
                _ => {
                    // one UTF-8 character, whole
                    let start = self.i - 1;
                    let len = match c {
                        0..=0x7f => 1,
                        0xc0..=0xdf => 2,
                        0xe0..=0xef => 3,
                        _ => 4,
                    };
                    self.i = start + len;
                    out.push_str(std::str::from_utf8(self.b.get(start..self.i)?).ok()?);
                }
            }
        }
    }
    fn hex4(&mut self) -> Option<u32> {
        let t = std::str::from_utf8(self.b.get(self.i..self.i + 4)?).ok()?;
        self.i += 4;
        u32::from_str_radix(t, 16).ok()
    }
}
