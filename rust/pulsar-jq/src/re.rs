//! Regular expressions as jq's (Oniguruma, Perl syntax) reads the ones
//! Pulsar's programs use: literals, classes, `. ^ $`, `\b \B \d \s \w` and
//! their negations, groups (capturing, named, `(?:)`), lookahead `(?=)`
//! `(?!)`, alternation, and the greedy and lazy quantifiers; the `i` and
//! `x` flags. A backtracking matcher over code points: the first
//! alternative that leads to a match wins, as in Oniguruma. Anything else
//! in a pattern is refused, never guessed at.

use crate::json::J;

#[derive(Debug, Clone)]
enum Node {
    Char(char),
    Any,
    Class(Vec<Item>, bool),
    Start,
    End,
    WordB(bool),
    Group(Box<Node>, Option<usize>),
    Cat(Vec<Node>),
    Alt(Vec<Node>),
    Repeat(Box<Node>, usize, usize, bool),
    Look(Box<Node>, bool),
    /// (?<=x) and (?<!x): x ends where the match stands
    Behind(Box<Node>, bool),
}

#[derive(Debug, Clone)]
enum Item {
    Range(char, char),
    Digit(bool),
    Space(bool),
    Word(bool),
}

pub struct Regex {
    node: Node,
    ngroups: usize,
    names: Vec<(String, usize)>,
    icase: bool,
}

#[derive(Debug, Clone)]
pub struct Match {
    pub start: usize,
    pub end: usize,
    /// group 0 is the whole match
    pub groups: Vec<Option<(usize, usize)>>,
}

struct P<'a> {
    s: &'a [char],
    i: usize,
    ngroups: usize,
    names: Vec<(String, usize)>,
    extended: bool,
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

impl P<'_> {
    fn peek(&self) -> Option<char> {
        self.s.get(self.i).copied()
    }

    fn alt(&mut self) -> Result<Node, String> {
        let mut alts = vec![self.cat()?];
        while self.peek() == Some('|') {
            self.i += 1;
            alts.push(self.cat()?);
        }
        Ok(if alts.len() == 1 { alts.remove(0) } else { Node::Alt(alts) })
    }

    fn cat(&mut self) -> Result<Node, String> {
        let mut items = Vec::new();
        while let Some(c) = self.peek() {
            if c == '|' || c == ')' {
                break;
            }
            if self.extended {
                if c.is_whitespace() {
                    self.i += 1;
                    continue;
                }
                if c == '#' {
                    while self.peek().is_some_and(|c| c != '\n') {
                        self.i += 1;
                    }
                    continue;
                }
            }
            let atom = self.atom()?;
            items.push(self.quant(atom)?);
        }
        Ok(Node::Cat(items))
    }

    fn number(&mut self) -> Option<usize> {
        let s = self.i;
        while self.peek().is_some_and(|c| c.is_ascii_digit()) {
            self.i += 1;
        }
        if s == self.i {
            return None;
        }
        self.s[s..self.i].iter().collect::<String>().parse().ok()
    }

    fn quant(&mut self, atom: Node) -> Result<Node, String> {
        let (min, max) = match self.peek() {
            Some('*') => (0, usize::MAX),
            Some('+') => (1, usize::MAX),
            Some('?') => (0, 1),
            Some('{') => {
                let save = self.i;
                self.i += 1;
                let lo = self.number();
                let r = match (lo, self.peek()) {
                    (Some(n), Some('}')) => Some((n, n)),
                    (lo, Some(',')) => {
                        self.i += 1;
                        let hi = self.number();
                        if self.peek() == Some('}') && (lo.is_some() || hi.is_some()) {
                            Some((lo.unwrap_or(0), hi.unwrap_or(usize::MAX)))
                        } else {
                            None
                        }
                    }
                    _ => None,
                };
                match r {
                    Some(r) => r,
                    None => {
                        // not a quantifier: a literal brace
                        self.i = save;
                        return Ok(atom);
                    }
                }
            }
            _ => return Ok(atom),
        };
        self.i += 1;
        let mut greedy = true;
        match self.peek() {
            Some('?') => {
                greedy = false;
                self.i += 1;
            }
            Some('+') => return Err("pulsar-jq: possessive quantifiers are not supported".into()),
            _ => {}
        }
        let n = Node::Repeat(Box::new(atom), min, max, greedy);
        // a quantifier on a quantifier ((a*)* is fine, a** is not written)
        if matches!(self.peek(), Some('*') | Some('+')) {
            return Err("pulsar-jq: a quantifier after a quantifier is not supported".into());
        }
        Ok(n)
    }

    fn escape_class(&mut self, c: char) -> Option<Item> {
        Some(match c {
            'd' => Item::Digit(true),
            'D' => Item::Digit(false),
            's' => Item::Space(true),
            'S' => Item::Space(false),
            'w' => Item::Word(true),
            'W' => Item::Word(false),
            _ => return None,
        })
    }

    fn escape_char(&mut self, c: char) -> Result<char, String> {
        Ok(match c {
            'n' => '\n',
            't' => '\t',
            'r' => '\r',
            'f' => '\u{c}',
            'v' => '\u{b}',
            'a' => '\u{7}',
            'e' => '\u{1b}',
            '0' => '\0',
            'x' => {
                let h: String = self.s.get(self.i..self.i + 2).map(|x| x.iter().collect()).unwrap_or_default();
                let v = u32::from_str_radix(&h, 16).map_err(|_| "pulsar-jq: \\x needs two hex digits".to_string())?;
                self.i += 2;
                char::from_u32(v).unwrap_or('\u{fffd}')
            }
            c if c.is_ascii_alphanumeric() => return Err(format!("pulsar-jq: the regex escape \\{c} is not supported")),
            c => c,
        })
    }

    fn atom(&mut self) -> Result<Node, String> {
        let Some(c) = self.peek() else {
            return Err("end of pattern".into());
        };
        self.i += 1;
        match c {
            '.' => Ok(Node::Any),
            '^' => Ok(Node::Start),
            '$' => Ok(Node::End),
            '*' | '+' | '?' => Err("target of repeat operator is not specified".into()),
            '(' => {
                if self.peek() == Some('?') {
                    self.i += 1;
                    match self.peek() {
                        Some(':') => {
                            self.i += 1;
                            let n = self.alt()?;
                            self.close()?;
                            Ok(Node::Group(Box::new(n), None))
                        }
                        Some('=') | Some('!') => {
                            let neg = self.peek() == Some('!');
                            self.i += 1;
                            let n = self.alt()?;
                            self.close()?;
                            Ok(Node::Look(Box::new(n), neg))
                        }
                        Some('<') if matches!(self.s.get(self.i + 1), Some('=') | Some('!')) => {
                            let neg = self.s.get(self.i + 1) == Some(&'!');
                            self.i += 2;
                            let n = self.alt()?;
                            self.close()?;
                            Ok(Node::Behind(Box::new(n), neg))
                        }
                        Some('<') => {
                            self.i += 1;
                            let s = self.i;
                            while self.peek().is_some_and(|c| c != '>') {
                                self.i += 1;
                            }
                            let name: String = self.s[s..self.i].iter().collect();
                            if self.peek() != Some('>') || name.is_empty() {
                                return Err("group name is empty".into());
                            }
                            self.i += 1;
                            self.ngroups += 1;
                            let idx = self.ngroups;
                            self.names.push((name, idx));
                            let n = self.alt()?;
                            self.close()?;
                            Ok(Node::Group(Box::new(n), Some(idx)))
                        }
                        _ => Err("pulsar-jq: this (?...) group is not supported".into()),
                    }
                } else {
                    self.ngroups += 1;
                    let idx = self.ngroups;
                    let n = self.alt()?;
                    self.close()?;
                    Ok(Node::Group(Box::new(n), Some(idx)))
                }
            }
            '[' => self.class(),
            '\\' => {
                let Some(e) = self.peek() else {
                    return Err("end pattern at escape".into());
                };
                self.i += 1;
                match e {
                    'b' => Ok(Node::WordB(true)),
                    'B' => Ok(Node::WordB(false)),
                    'A' => Ok(Node::Start),
                    'z' => Err("pulsar-jq: \\z is not supported".into()),
                    '1'..='9' => Err("pulsar-jq: backreferences are not supported".into()),
                    _ => match self.escape_class(e) {
                        Some(it) => Ok(Node::Class(vec![it], false)),
                        None => Ok(Node::Char(self.escape_char(e)?)),
                    },
                }
            }
            c => Ok(Node::Char(c)),
        }
    }

    fn close(&mut self) -> Result<(), String> {
        if self.peek() == Some(')') {
            self.i += 1;
            Ok(())
        } else {
            Err("end pattern with unmatched parenthesis".into())
        }
    }

    fn class(&mut self) -> Result<Node, String> {
        let mut neg = false;
        if self.peek() == Some('^') {
            neg = true;
            self.i += 1;
        }
        let mut items = Vec::new();
        let mut first = true;
        loop {
            let Some(c) = self.peek() else {
                return Err("premature end of char-class".into());
            };
            self.i += 1;
            if c == ']' && !first {
                break;
            }
            first = false;
            let lo = match c {
                '[' => return Err("pulsar-jq: nested or POSIX character classes are not supported".into()),
                '\\' => {
                    let Some(e) = self.peek() else {
                        return Err("premature end of char-class".into());
                    };
                    self.i += 1;
                    if let Some(it) = self.escape_class(e) {
                        items.push(it);
                        continue;
                    }
                    if e == 'b' {
                        '\u{8}'
                    } else {
                        self.escape_char(e)?
                    }
                }
                '&' if self.peek() == Some('&') => return Err("pulsar-jq: && in a character class is not supported".into()),
                c => c,
            };
            // a range, unless the dash is the last thing in the class
            if self.peek() == Some('-') && self.s.get(self.i + 1).is_some_and(|c| *c != ']') {
                self.i += 1;
                let Some(h) = self.peek() else {
                    return Err("premature end of char-class".into());
                };
                self.i += 1;
                let hi = if h == '\\' {
                    let Some(e) = self.peek() else {
                        return Err("premature end of char-class".into());
                    };
                    self.i += 1;
                    self.escape_char(e)?
                } else {
                    h
                };
                if hi < lo {
                    return Err("empty range in char class".into());
                }
                items.push(Item::Range(lo, hi));
            } else {
                items.push(Item::Range(lo, lo));
            }
        }
        Ok(Node::Class(items, neg))
    }
}

fn fold(c: char) -> char {
    let mut l = c.to_lowercase();
    match (l.next(), l.next()) {
        (Some(x), None) => x,
        _ => c,
    }
}

struct M<'a> {
    s: &'a [char],
    icase: bool,
}

type Caps = Vec<Option<(usize, usize)>>;

impl M<'_> {
    fn item(&self, it: &Item, c: char) -> bool {
        match it {
            Item::Range(lo, hi) => {
                if (*lo..=*hi).contains(&c) {
                    return true;
                }
                if self.icase {
                    let f = fold(c);
                    let u = c.to_uppercase().next().unwrap_or(c);
                    return (*lo..=*hi).contains(&f) || (*lo..=*hi).contains(&u);
                }
                false
            }
            Item::Digit(y) => c.is_ascii_digit() == *y,
            Item::Space(y) => c.is_whitespace() == *y,
            Item::Word(y) => is_word(c) == *y,
        }
    }

    /// Matches `n` at `i`, then the rest (`k`): true when the whole of it
    /// matched.
    fn m(&self, n: &Node, i: usize, caps: &mut Caps, k: &mut dyn FnMut(usize, &mut Caps) -> bool) -> bool {
        match n {
            Node::Char(c) => match self.s.get(i) {
                Some(x) if x == c || (self.icase && fold(*x) == fold(*c)) => k(i + 1, caps),
                _ => false,
            },
            Node::Any => match self.s.get(i) {
                Some(x) if *x != '\n' => k(i + 1, caps),
                _ => false,
            },
            Node::Class(items, neg) => match self.s.get(i) {
                Some(x) if items.iter().any(|it| self.item(it, *x)) != *neg => k(i + 1, caps),
                _ => false,
            },
            Node::Start => i == 0 && k(i, caps),
            Node::End => (i == self.s.len() || (i + 1 == self.s.len() && self.s[i] == '\n')) && k(i, caps),
            Node::WordB(want) => {
                let before = i > 0 && is_word(self.s[i - 1]);
                let after = i < self.s.len() && is_word(self.s[i]);
                ((before != after) == *want) && k(i, caps)
            }
            Node::Group(inner, idx) => match idx {
                None => self.m(inner, i, caps, k),
                Some(g) => {
                    let old = caps[*g];
                    let ok = self.m(inner, i, caps, &mut |j, caps| {
                        let prev = caps[*g];
                        caps[*g] = Some((i, j));
                        if k(j, caps) {
                            true
                        } else {
                            caps[*g] = prev;
                            false
                        }
                    });
                    if !ok {
                        caps[*g] = old;
                    }
                    ok
                }
            },
            Node::Cat(items) => self.cat(items, i, caps, k),
            Node::Alt(alts) => {
                for a in alts {
                    if self.m(a, i, caps, k) {
                        return true;
                    }
                }
                false
            }
            Node::Behind(inner, neg) => {
                let mut found = false;
                for j in (0..=i).rev() {
                    let mut c2 = caps.clone();
                    if self.m(inner, j, &mut c2, &mut |e, _| e == i) {
                        found = true;
                        break;
                    }
                }
                if found != *neg { k(i, caps) } else { false }
            }
            Node::Look(inner, neg) => {
                let mut c2 = caps.clone();
                let found = self.m(inner, i, &mut c2, &mut |_, _| true);
                if found != *neg {
                    if !*neg {
                        *caps = c2;
                    }
                    k(i, caps)
                } else {
                    false
                }
            }
            Node::Repeat(inner, min, max, greedy) => self.rep(inner, *min, *max, *greedy, 0, i, caps, k),
        }
    }

    fn cat(&self, items: &[Node], i: usize, caps: &mut Caps, k: &mut dyn FnMut(usize, &mut Caps) -> bool) -> bool {
        match items.split_first() {
            None => k(i, caps),
            Some((first, rest)) => self.m(first, i, caps, &mut |j, caps| self.cat(rest, j, caps, k)),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn rep(
        &self,
        inner: &Node,
        min: usize,
        max: usize,
        greedy: bool,
        done: usize,
        i: usize,
        caps: &mut Caps,
        k: &mut dyn FnMut(usize, &mut Caps) -> bool,
    ) -> bool {
        let more = |caps: &mut Caps, k: &mut dyn FnMut(usize, &mut Caps) -> bool| -> bool {
            if done >= max {
                return false;
            }
            self.m(inner, i, caps, &mut |j, caps| {
                // an empty turn past the minimum would loop forever
                if j == i && done >= min {
                    return false;
                }
                self.rep(inner, min, max, greedy, done + 1, j, caps, k)
            })
        };
        if done < min {
            return more(caps, k);
        }
        if greedy {
            more(caps, k) || k(i, caps)
        } else {
            k(i, caps) || more(caps, k)
        }
    }
}

impl Regex {
    pub fn new(pattern: &str, flags: &str) -> Result<Regex, String> {
        let mut icase = false;
        let mut extended = false;
        for f in flags.chars() {
            match f {
                'i' => icase = true,
                'x' => extended = true,
                'g' => {}
                _ => return Err(format!("pulsar-jq: the regex flag {f} is not supported")),
            }
        }
        let cs: Vec<char> = pattern.chars().collect();
        let mut p = P { s: &cs, i: 0, ngroups: 0, names: Vec::new(), extended };
        let node = p.alt().map_err(|m| format!("{pattern} (at offset {}) is not a valid regex: {m}", p.i))?;
        if p.i < cs.len() {
            return Err(format!("{pattern} (at offset {}) is not a valid regex: unmatched close parenthesis", p.i));
        }
        Ok(Regex { node, ngroups: p.ngroups, names: p.names, icase })
    }

    fn at(&self, s: &[char], start: usize) -> Option<Match> {
        let m = M { s, icase: self.icase };
        let mut caps: Caps = vec![None; self.ngroups + 1];
        let mut end = None;
        if m.m(&self.node, start, &mut caps, &mut |j, _| {
            end = Some(j);
            true
        }) {
            let end = end.unwrap_or(start);
            caps[0] = Some((start, end));
            Some(Match { start, end, groups: caps })
        } else {
            None
        }
    }

    /// The first match at or after `from`.
    pub fn find(&self, s: &[char], from: usize) -> Option<Match> {
        (from..=s.len()).find_map(|i| self.at(s, i))
    }

    /// Every match (the first alone unless `global`), none overlapping; an
    /// empty one moves on by a character.
    pub fn find_all(&self, s: &[char], global: bool) -> Vec<Match> {
        let mut out = Vec::new();
        let mut from = 0;
        while from <= s.len() {
            let Some(m) = self.find(s, from) else { break };
            from = if m.end == m.start { m.end + 1 } else { m.end };
            out.push(m);
            if !global {
                break;
            }
        }
        out
    }

    /// `capture`'s object: each named group's text, null for one that took
    /// no part.
    /// What jq's match gives for one match: where it is, its text, and
    /// each group the same way (an unmatched one at -1, its text null).
    pub fn match_object(&self, s: &[char], m: &Match) -> J {
        let num = |n: i64| J::Num(n.to_string());
        let text = |a: usize, b: usize| J::Str(s[a..b].iter().collect());
        let caps = (1..m.groups.len())
            .map(|i| {
                let name = self.names.iter().find(|(_, x)| *x == i).map(|(n, _)| J::Str(n.clone())).unwrap_or(J::Null);
                match m.groups[i] {
                    Some((a, b)) => J::Obj(vec![
                        ("offset".into(), num(a as i64)),
                        ("length".into(), num((b - a) as i64)),
                        ("string".into(), text(a, b)),
                        ("name".into(), name),
                    ].into()),
                    // jq's own key order for a group that took no part
                    None => J::Obj(vec![
                        ("offset".into(), num(-1)),
                        ("string".into(), J::Null),
                        ("length".into(), num(0)),
                        ("name".into(), name),
                    ].into()),
                }
            })
            .collect::<Vec<_>>();
        J::Obj(vec![
            ("offset".into(), num(m.start as i64)),
            ("length".into(), num((m.end - m.start) as i64)),
            ("string".into(), text(m.start, m.end)),
            ("captures".into(), J::Arr(caps.into())),
        ].into())
    }

    pub fn capture_object(&self, s: &[char], m: &Match) -> J {
        let mut kv: Vec<(String, J)> = Vec::new();
        for (name, idx) in &self.names {
            let v = match m.groups.get(*idx).copied().flatten() {
                Some((a, b)) => J::Str(s[a..b].iter().collect()),
                None => J::Null,
            };
            crate::json::set(&mut kv, name.clone(), v);
        }
        J::Obj(kv.into())
    }
}

#[cfg(test)]
mod tests {
    use super::Regex;

    fn all(p: &str, f: &str, s: &str) -> Vec<String> {
        let cs: Vec<char> = s.chars().collect();
        Regex::new(p, f).expect("pattern").find_all(&cs, true).iter().map(|m| cs[m.start..m.end].iter().collect()).collect()
    }

    #[test]
    fn the_first_alternative_that_matches_wins_and_quantifiers_backtrack() {
        assert_eq!(all("a|ab", "", "ab"), ["a"]);
        assert_eq!(all("a.*c", "", "abcbc"), ["abcbc"]);
        assert_eq!(all("a.*?c", "", "abcbc"), ["abc"]);
        assert_eq!(all("[a-c]{2,}", "", "abxcab"), ["ab", "cab"]);
        assert_eq!(all("\\bfoo\\b", "", "foo food a-foo"), ["foo", "foo"]);
        assert_eq!(all("B", "i", "abc"), ["b"]);
    }

    #[test]
    fn lookahead_holds_a_match_back_without_taking_text() {
        assert_eq!(all("a(?!b)", "", "ab ac"), ["a"]);
        assert_eq!(all("\\w+@(?:\\w+\\.)+(?!service\\b)[a-z]{2,}\\b", "", "x@a.com getty@tty1.service"), ["x@a.com"]);
        assert_eq!(all("a(?=c)", "", "ab ac"), ["a"]);
    }

    #[test]
    fn what_it_does_not_know_it_refuses() {
        assert!(Regex::new("(a)\\1", "").is_err());
        assert!(Regex::new("a++", "").is_err());
        assert!(Regex::new("[[:alpha:]]", "").is_err());
        assert!(Regex::new("(?>a)b", "").is_err());
    }
}
