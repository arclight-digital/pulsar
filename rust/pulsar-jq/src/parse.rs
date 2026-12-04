//! jq's grammar, as far as Pulsar's programs use it: a program's text to
//! its tree. Precedence is jq's: `|` loosest, then `,`, `//`, the
//! assignments, `or`, `and`, the comparisons, `+ -`, `* / %`, and the
//! postfix terms.

use crate::json::{canon, J};

#[derive(Debug, Clone, PartialEq)]
pub enum Part {
    Text(String),
    Expr(Ast),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Key {
    Name(String),
    Str(Vec<Part>),
    Var(String),
    Expr(Ast),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Ast {
    Identity,
    Recurse,
    /// target, key
    Index(Box<Ast>, Box<Ast>),
    Slice(Box<Ast>, Option<Box<Ast>>, Option<Box<Ast>>),
    Iterate(Box<Ast>),
    Try(Box<Ast>, Option<Box<Ast>>),
    Lit(J),
    /// an optional @format, and the parts
    Str(Option<String>, Vec<Part>),
    Format(String),
    Arr(Option<Box<Ast>>),
    Obj(Vec<(Key, Option<Ast>)>),
    Neg(Box<Ast>),
    Pipe(Box<Ast>, Box<Ast>),
    Comma(Box<Ast>, Box<Ast>),
    Alt(Box<Ast>, Box<Ast>),
    And(Box<Ast>, Box<Ast>),
    Or(Box<Ast>, Box<Ast>),
    /// + - * / %
    Bin(char, Box<Ast>, Box<Ast>),
    /// == != < <= > >=
    Cmp(&'static str, Box<Ast>, Box<Ast>),
    /// = |= += -= *= /= %= //=
    Assign(&'static str, Box<Ast>, Box<Ast>),
    If(Vec<(Ast, Ast)>, Option<Box<Ast>>),
    Reduce(Box<Ast>, String, Box<Ast>, Box<Ast>),
    Foreach(Box<Ast>, String, Box<Ast>, Box<Ast>, Option<Box<Ast>>),
    /// name, parameters ($-prefixed ones are values), body, the rest
    Def(String, Vec<String>, Box<Ast>, Box<Ast>),
    Call(String, Vec<Ast>),
    Var(String),
    As(Box<Ast>, String, Box<Ast>),
    Label(String, Box<Ast>),
    Break(String),
}

pub struct Parser<'a> {
    s: &'a [u8],
    i: usize,
}

type R<T> = Result<T, String>;

const KEYWORDS: &[&str] = &[
    "if", "then", "elif", "else", "end", "as", "def", "reduce", "foreach", "try", "catch", "label", "and", "or",
    "import", "include", "__loc__",
];

pub fn parse(text: &str) -> R<Ast> {
    let mut p = Parser { s: text.as_bytes(), i: 0 };
    p.ws();
    if p.i >= p.s.len() {
        return Ok(Ast::Identity);
    }
    let a = p.pipe()?;
    p.ws();
    if p.i < p.s.len() {
        return p.fail("syntax error: unexpected text");
    }
    Ok(a)
}

fn b(a: Ast) -> Box<Ast> {
    Box::new(a)
}

impl<'a> Parser<'a> {
    fn fail<T>(&self, what: &str) -> R<T> {
        let rest = String::from_utf8_lossy(&self.s[self.i.min(self.s.len())..]);
        let rest: String = rest.chars().take(40).collect();
        Err(format!("{what} at byte {} ({rest:?})", self.i))
    }

    fn ws(&mut self) {
        loop {
            while self.i < self.s.len() && matches!(self.s[self.i], b' ' | b'\t' | b'\n' | b'\r') {
                self.i += 1;
            }
            if self.s.get(self.i) == Some(&b'#') {
                while self.i < self.s.len() && self.s[self.i] != b'\n' {
                    self.i += 1;
                }
            } else {
                return;
            }
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.ws();
        self.s.get(self.i).copied()
    }

    fn at(&mut self, t: &str) -> bool {
        self.ws();
        self.s[self.i..].starts_with(t.as_bytes())
    }

    /// a punctuation token, not the start of a longer one
    fn eat(&mut self, t: &str) -> bool {
        if !self.at(t) {
            return false;
        }
        let next = self.s.get(self.i + t.len()).copied();
        let longer = match t {
            "|" => next == Some(b'='),
            "/" => matches!(next, Some(b'/') | Some(b'=')),
            "//" => next == Some(b'='),
            "=" => next == Some(b'='),
            "<" | ">" | "+" | "-" | "*" | "%" => next == Some(b'='),
            "." => matches!(next, Some(b'.')),
            "?" => next == Some(b'/') && self.s.get(self.i + 2) == Some(&b'/'),
            _ => false,
        };
        if longer {
            return false;
        }
        self.i += t.len();
        true
    }

    fn expect(&mut self, t: &str) -> R<()> {
        if self.eat(t) {
            Ok(())
        } else {
            self.fail(&format!("syntax error: expected {t}"))
        }
    }

    fn ident_at(&self, i: usize) -> Option<(String, usize)> {
        let s = self.s;
        let c = *s.get(i)?;
        if !(c.is_ascii_alphabetic() || c == b'_') {
            return None;
        }
        let mut j = i + 1;
        loop {
            while j < s.len() && (s[j].is_ascii_alphanumeric() || s[j] == b'_') {
                j += 1;
            }
            // a::b
            if s.get(j) == Some(&b':')
                && s.get(j + 1) == Some(&b':')
                && s.get(j + 2).is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_')
            {
                j += 3;
            } else {
                break;
            }
        }
        Some((String::from_utf8_lossy(&s[i..j]).into_owned(), j))
    }

    fn word(&mut self, w: &str) -> bool {
        self.ws();
        match self.ident_at(self.i) {
            Some((n, j)) if n == w => {
                self.i = j;
                true
            }
            _ => false,
        }
    }

    fn peek_word(&mut self) -> Option<String> {
        self.ws();
        self.ident_at(self.i).map(|x| x.0)
    }

    fn need_word(&mut self, w: &str) -> R<()> {
        if self.word(w) {
            Ok(())
        } else {
            self.fail(&format!("syntax error: expected {w}"))
        }
    }

    fn var(&mut self) -> R<String> {
        self.ws();
        if self.s.get(self.i) != Some(&b'$') {
            return self.fail("syntax error: expected a $variable");
        }
        match self.ident_at(self.i + 1) {
            Some((n, j)) => {
                self.i = j;
                Ok(n)
            }
            None => self.fail("syntax error: expected a $variable"),
        }
    }

    // Pipe: def... | term as $x | pipe | comma '|' pipe
    fn pipe(&mut self) -> R<Ast> {
        if self.peek_word().as_deref() == Some("def") {
            let (name, params, body) = self.def()?;
            let rest = self.pipe()?;
            return Ok(Ast::Def(name, params, b(body), b(rest)));
        }
        if self.word("label") {
            let v = self.var()?;
            self.expect("|")?;
            let body = self.pipe()?;
            return Ok(Ast::Label(v, b(body)));
        }
        let lhs = self.comma()?;
        if self.word("as") {
            let v = self.var()?;
            self.expect("|")?;
            let body = self.pipe()?;
            return Ok(Ast::As(b(lhs), v, b(body)));
        }
        if self.eat("|") {
            let rhs = self.pipe()?;
            return Ok(Ast::Pipe(b(lhs), b(rhs)));
        }
        Ok(lhs)
    }

    fn def(&mut self) -> R<(String, Vec<String>, Ast)> {
        self.need_word("def")?;
        self.ws();
        let Some((name, j)) = self.ident_at(self.i) else {
            return self.fail("syntax error: expected a name after def");
        };
        self.i = j;
        let mut params = Vec::new();
        if self.eat("(") {
            loop {
                self.ws();
                if self.s.get(self.i) == Some(&b'$') {
                    params.push(format!("${}", self.var()?));
                } else {
                    match self.ident_at(self.i) {
                        Some((n, j)) => {
                            self.i = j;
                            params.push(n);
                        }
                        None => return self.fail("syntax error: expected a parameter"),
                    }
                }
                if self.eat(";") {
                    continue;
                }
                self.expect(")")?;
                break;
            }
        }
        self.expect(":")?;
        let body = self.pipe()?;
        self.expect(";")?;
        Ok((name, params, body))
    }

    fn comma(&mut self) -> R<Ast> {
        let mut a = self.alt()?;
        while self.eat(",") {
            let r = self.alt()?;
            a = Ast::Comma(b(a), b(r));
        }
        Ok(a)
    }

    // `//` is right-associative and binds looser than the assignments
    fn alt(&mut self) -> R<Ast> {
        let a = self.assign()?;
        if self.eat("//") {
            let r = self.alt()?;
            return Ok(Ast::Alt(b(a), b(r)));
        }
        Ok(a)
    }

    fn assign(&mut self) -> R<Ast> {
        let a = self.or()?;
        for op in ["|=", "+=", "-=", "*=", "/=", "%=", "//=", "="] {
            if self.eat(op) {
                let r = self.alt()?;
                let op: &'static str = match op {
                    "|=" => "|=",
                    "+=" => "+=",
                    "-=" => "-=",
                    "*=" => "*=",
                    "/=" => "/=",
                    "%=" => "%=",
                    "//=" => "//=",
                    _ => "=",
                };
                return Ok(Ast::Assign(op, b(a), b(r)));
            }
        }
        Ok(a)
    }

    fn or(&mut self) -> R<Ast> {
        let mut a = self.and()?;
        while self.word("or") {
            let r = self.and()?;
            a = Ast::Or(b(a), b(r));
        }
        Ok(a)
    }

    fn and(&mut self) -> R<Ast> {
        let mut a = self.cmp()?;
        while self.word("and") {
            let r = self.cmp()?;
            a = Ast::And(b(a), b(r));
        }
        Ok(a)
    }

    fn cmp(&mut self) -> R<Ast> {
        let a = self.add()?;
        for (t, op) in [("==", "=="), ("!=", "!="), ("<=", "<="), (">=", ">="), ("<", "<"), (">", ">")] {
            if self.eat(t) {
                let r = self.add()?;
                return Ok(Ast::Cmp(op, b(a), b(r)));
            }
        }
        Ok(a)
    }

    fn add(&mut self) -> R<Ast> {
        let mut a = self.mul()?;
        loop {
            if self.eat("+") {
                let r = self.mul()?;
                a = Ast::Bin('+', b(a), b(r));
            } else if self.eat("-") {
                let r = self.mul()?;
                a = Ast::Bin('-', b(a), b(r));
            } else {
                return Ok(a);
            }
        }
    }

    fn mul(&mut self) -> R<Ast> {
        let mut a = self.unary()?;
        loop {
            if self.eat("*") {
                let r = self.unary()?;
                a = Ast::Bin('*', b(a), b(r));
            } else if self.eat("/") {
                let r = self.unary()?;
                a = Ast::Bin('/', b(a), b(r));
            } else if self.eat("%") {
                let r = self.unary()?;
                a = Ast::Bin('%', b(a), b(r));
            } else {
                return Ok(a);
            }
        }
    }

    fn unary(&mut self) -> R<Ast> {
        if self.at("-") && !self.at("-=") {
            // a negative number literal is a term; anything else is negation
            let save = self.i;
            self.i += 1;
            if self.s.get(self.i).is_some_and(|c| c.is_ascii_digit()) {
                self.i = save;
                return self.postfix();
            }
            let a = self.postfix()?;
            return Ok(Ast::Neg(b(a)));
        }
        self.postfix()
    }

    fn postfix(&mut self) -> R<Ast> {
        let mut t = self.term()?;
        loop {
            // no space before a suffix's dot or bracket is needed, and jq
            // allows none to be required
            let c = self.s.get(self.i).copied();
            match c {
                Some(b'.') if self.s.get(self.i + 1) != Some(&b'.') => {
                    let save = self.i;
                    self.i += 1;
                    if let Some((n, j)) = self.ident_at(self.i) {
                        self.i = j;
                        t = Ast::Index(b(t), b(Ast::Lit(J::Str(n))));
                    } else if self.s.get(self.i) == Some(&b'"') {
                        let parts = self.string_parts()?;
                        t = Ast::Index(b(t), b(Ast::Str(None, parts)));
                    } else if self.s.get(self.i) == Some(&b'[') {
                        t = self.bracket(t)?;
                    } else {
                        self.i = save;
                        return Ok(t);
                    }
                }
                Some(b'[') => t = self.bracket(t)?,
                Some(b'?') if !(self.s.get(self.i + 1) == Some(&b'/') && self.s.get(self.i + 2) == Some(&b'/')) => {
                    self.i += 1;
                    t = Ast::Try(b(t), None);
                }
                _ => return Ok(t),
            }
        }
    }

    /// `[...]` after a term: an index, a slice, or `[]`
    fn bracket(&mut self, t: Ast) -> R<Ast> {
        self.i += 1;
        if self.eat("]") {
            return Ok(Ast::Iterate(b(t)));
        }
        if self.eat(":") {
            let to = self.pipe()?;
            self.expect("]")?;
            return Ok(Ast::Slice(b(t), None, Some(b(to))));
        }
        let from = self.pipe()?;
        if self.eat(":") {
            if self.eat("]") {
                return Ok(Ast::Slice(b(t), Some(b(from)), None));
            }
            let to = self.pipe()?;
            self.expect("]")?;
            return Ok(Ast::Slice(b(t), Some(b(from)), Some(b(to))));
        }
        self.expect("]")?;
        Ok(Ast::Index(b(t), b(from)))
    }

    fn term(&mut self) -> R<Ast> {
        let Some(c) = self.peek() else {
            return self.fail("syntax error: unexpected end");
        };
        match c {
            b'.' => {
                if self.s.get(self.i + 1) == Some(&b'.') {
                    self.i += 2;
                    return Ok(Ast::Recurse);
                }
                self.i += 1;
                if let Some((n, j)) = self.ident_at(self.i) {
                    self.i = j;
                    return Ok(Ast::Index(b(Ast::Identity), b(Ast::Lit(J::Str(n)))));
                }
                if self.s.get(self.i) == Some(&b'"') {
                    let parts = self.string_parts()?;
                    return Ok(Ast::Index(b(Ast::Identity), b(Ast::Str(None, parts))));
                }
                if self.s.get(self.i) == Some(&b'[') {
                    return self.bracket(Ast::Identity);
                }
                Ok(Ast::Identity)
            }
            b'"' => Ok(Ast::Str(None, self.string_parts()?)),
            b'@' => {
                let Some((n, j)) = self.ident_at(self.i + 1) else {
                    return self.fail("syntax error: expected a format name");
                };
                self.i = j;
                if self.s.get(self.i) == Some(&b'"') || {
                    self.ws();
                    self.s.get(self.i) == Some(&b'"')
                } {
                    let parts = self.string_parts()?;
                    return Ok(Ast::Str(Some(n), parts));
                }
                Ok(Ast::Format(n))
            }
            b'$' => {
                let v = self.var()?;
                if v == "__loc__" {
                    return self.fail("unsupported: $__loc__");
                }
                Ok(Ast::Var(v))
            }
            b'(' => {
                self.i += 1;
                let a = self.pipe()?;
                self.expect(")")?;
                Ok(a)
            }
            b'[' => {
                self.i += 1;
                if self.eat("]") {
                    return Ok(Ast::Arr(None));
                }
                let a = self.pipe()?;
                self.expect("]")?;
                Ok(Ast::Arr(Some(b(a))))
            }
            b'{' => self.object(),
            b'-' | b'0'..=b'9' => self.number(),
            _ => self.word_term(),
        }
    }

    fn number(&mut self) -> R<Ast> {
        let s = self.i;
        if self.s[self.i] == b'-' {
            self.i += 1;
        }
        while self.i < self.s.len() && (self.s[self.i].is_ascii_digit() || self.s[self.i] == b'.') {
            self.i += 1;
        }
        if matches!(self.s.get(self.i), Some(b'e') | Some(b'E')) {
            let save = self.i;
            self.i += 1;
            if matches!(self.s.get(self.i), Some(b'+') | Some(b'-')) {
                self.i += 1;
            }
            if self.s.get(self.i).is_some_and(|c| c.is_ascii_digit()) {
                while self.i < self.s.len() && self.s[self.i].is_ascii_digit() {
                    self.i += 1;
                }
            } else {
                self.i = save;
            }
        }
        let lit = std::str::from_utf8(&self.s[s..self.i]).unwrap_or("");
        match canon(lit) {
            Some(n) => Ok(Ast::Lit(J::Num(n))),
            None => self.fail("syntax error: not a number"),
        }
    }

    fn word_term(&mut self) -> R<Ast> {
        let Some((w, j)) = self.ident_at(self.i) else {
            return self.fail("syntax error: unexpected character");
        };
        match w.as_str() {
            "if" => {
                self.i = j;
                let mut arms = Vec::new();
                let c = self.pipe()?;
                self.need_word("then")?;
                let t = self.pipe()?;
                arms.push((c, t));
                loop {
                    if self.word("elif") {
                        let c = self.pipe()?;
                        self.need_word("then")?;
                        let t = self.pipe()?;
                        arms.push((c, t));
                    } else if self.word("else") {
                        let e = self.pipe()?;
                        self.need_word("end")?;
                        return Ok(Ast::If(arms, Some(b(e))));
                    } else {
                        self.need_word("end")?;
                        return Ok(Ast::If(arms, None));
                    }
                }
            }
            "try" => {
                self.i = j;
                let body = self.postfix_try()?;
                if self.word("catch") {
                    let h = self.postfix_try()?;
                    return Ok(Ast::Try(b(body), Some(b(h))));
                }
                Ok(Ast::Try(b(body), None))
            }
            "reduce" => {
                self.i = j;
                let src = self.postfix()?;
                self.need_word("as")?;
                let v = self.var()?;
                self.expect("(")?;
                let init = self.pipe()?;
                self.expect(";")?;
                let upd = self.pipe()?;
                self.expect(")")?;
                Ok(Ast::Reduce(b(src), v, b(init), b(upd)))
            }
            "foreach" => {
                self.i = j;
                let src = self.postfix()?;
                self.need_word("as")?;
                let v = self.var()?;
                self.expect("(")?;
                let init = self.pipe()?;
                self.expect(";")?;
                let upd = self.pipe()?;
                let ext = if self.eat(";") { Some(b(self.pipe()?)) } else { None };
                self.expect(")")?;
                Ok(Ast::Foreach(b(src), v, b(init), b(upd), ext))
            }
            "break" => {
                self.i = j;
                let v = self.var()?;
                Ok(Ast::Break(v))
            }
            "null" => {
                self.i = j;
                Ok(Ast::Lit(J::Null))
            }
            "true" => {
                self.i = j;
                Ok(Ast::Lit(J::Bool(true)))
            }
            "false" => {
                self.i = j;
                Ok(Ast::Lit(J::Bool(false)))
            }
            w if KEYWORDS.contains(&w) => self.fail("syntax error: unexpected keyword"),
            _ => {
                self.i = j;
                let mut args = Vec::new();
                if self.s.get(self.i) == Some(&b'(') {
                    self.i += 1;
                    loop {
                        args.push(self.pipe()?);
                        if self.eat(";") {
                            continue;
                        }
                        self.expect(")")?;
                        break;
                    }
                }
                Ok(Ast::Call(w, args))
            }
        }
    }

    /// what `try` and `catch` take: a postfix term (jq's PostTerm), or a
    /// `try` of its own
    fn postfix_try(&mut self) -> R<Ast> {
        self.postfix()
    }

    fn object(&mut self) -> R<Ast> {
        self.i += 1;
        let mut items = Vec::new();
        if self.eat("}") {
            return Ok(Ast::Obj(items));
        }
        loop {
            let Some(c) = self.peek() else {
                return self.fail("syntax error: unfinished object");
            };
            let key = match c {
                b'"' => Key::Str(self.string_parts()?),
                b'$' => {
                    let v = self.var()?;
                    Key::Var(v)
                }
                b'(' => {
                    self.i += 1;
                    let a = self.pipe()?;
                    self.expect(")")?;
                    Key::Expr(a)
                }
                b'@' => {
                    // @fmt "..." as a key
                    let t = self.term()?;
                    Key::Expr(t)
                }
                _ => match self.ident_at(self.i) {
                    Some((n, j)) => {
                        self.i = j;
                        Key::Name(n)
                    }
                    None => {
                        if c.is_ascii_digit() {
                            return self.fail("unsupported: a number as an object key");
                        }
                        return self.fail("syntax error: expected an object key");
                    }
                },
            };
            let val = if self.eat(":") { Some(self.obj_value()?) } else { None };
            items.push((key, val));
            if self.eat(",") {
                continue;
            }
            self.expect("}")?;
            return Ok(Ast::Obj(items));
        }
    }

    /// an object's value: jq's ExpD, alternatives of `|`-joined terms with
    /// no comma
    fn obj_value(&mut self) -> R<Ast> {
        let a = self.alt_no_comma()?;
        if self.eat("|") {
            let r = self.obj_value()?;
            return Ok(Ast::Pipe(b(a), b(r)));
        }
        Ok(a)
    }

    fn alt_no_comma(&mut self) -> R<Ast> {
        self.alt()
    }

    /// a string literal at the cursor: its text and its \( ) parts
    fn string_parts(&mut self) -> R<Vec<Part>> {
        self.ws();
        if self.s.get(self.i) != Some(&b'"') {
            return self.fail("syntax error: expected a string");
        }
        self.i += 1;
        let mut parts = Vec::new();
        let mut cur: Vec<u8> = Vec::new();
        loop {
            let Some(&c) = self.s.get(self.i) else {
                return self.fail("syntax error: unfinished string");
            };
            self.i += 1;
            match c {
                b'"' => break,
                b'\\' => {
                    let Some(&e) = self.s.get(self.i) else {
                        return self.fail("syntax error: unfinished string");
                    };
                    self.i += 1;
                    match e {
                        b'(' => {
                            if !cur.is_empty() {
                                parts.push(Part::Text(String::from_utf8_lossy(&cur).into_owned()));
                                cur.clear();
                            }
                            let a = self.pipe()?;
                            self.expect(")")?;
                            parts.push(Part::Expr(a));
                        }
                        b'"' => cur.push(b'"'),
                        b'\\' => cur.push(b'\\'),
                        b'/' => cur.push(b'/'),
                        b'b' => cur.push(8),
                        b'f' => cur.push(12),
                        b'n' => cur.push(b'\n'),
                        b'r' => cur.push(b'\r'),
                        b't' => cur.push(b'\t'),
                        b'u' => {
                            let hi = self.hex4()?;
                            let cp = if (0xd800..0xdc00).contains(&hi) && self.s[self.i..].starts_with(b"\\u") {
                                self.i += 2;
                                let lo = self.hex4()?;
                                0x10000 + ((hi - 0xd800) << 10) + (lo.wrapping_sub(0xdc00) & 0x3ff)
                            } else {
                                hi
                            };
                            let ch = char::from_u32(cp).unwrap_or('\u{fffd}');
                            let mut buf = [0u8; 4];
                            cur.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                        }
                        _ => return self.fail("syntax error: invalid escape"),
                    }
                }
                _ => cur.push(c),
            }
        }
        if !cur.is_empty() || parts.is_empty() {
            parts.push(Part::Text(String::from_utf8_lossy(&cur).into_owned()));
        }
        Ok(parts)
    }

    fn hex4(&mut self) -> R<u32> {
        let h = self.s.get(self.i..self.i + 4).and_then(|h| std::str::from_utf8(h).ok());
        match h.and_then(|h| u32::from_str_radix(h, 16).ok()) {
            Some(v) => {
                self.i += 4;
                Ok(v)
            }
            None => self.fail("syntax error: invalid \\u escape"),
        }
    }
}
