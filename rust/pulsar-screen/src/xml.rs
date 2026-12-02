//! What the original took from `zbarimg --xml` through
//! ElementTree.fromstring(...).iter(ZBAR_NS + "data"): each `data` element
//! in zbar's namespace, in document order, with its `format` attribute and
//! its text (character data and CDATA up to its first child, comments and
//! processing instructions skipped, as ElementTree's TreeBuilder does).
//! The document must be well-formed XML 1.0 with namespaces, or none of it
//! counts: ElementTree raised ParseError for the whole of it. There is no
//! XML crate in the toolchain, so this is a small reader of its own; its
//! error messages follow expat's wording but not always its line and column.

/// zbar's namespace, as ElementTree spells an element in it.
pub const ZBAR_NS: &str = "http://zbar.sourceforge.net/2008/barcode";

#[derive(Debug, PartialEq)]
pub struct Data {
    pub format: Option<String>,
    pub text: String,
}

struct Frame {
    qname: String,
    /// prefix bindings this element made: (prefix, uri); "" the default
    binds: Vec<(String, String)>,
    /// the index in the results of this element's Data, while its text is open
    data: Option<usize>,
}

struct Reader<'a> {
    s: &'a str,
    i: usize,
    /// where the markup being read began: expat puts "unclosed token" there
    tok: usize,
    /// reading an attribute value, whose tag is the token
    in_value: bool,
}

const XML_NS: &str = "http://www.w3.org/XML/1998/namespace";
const XMLNS_NS: &str = "http://www.w3.org/2000/xmlns/";

fn is_char(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\r' | '\u{20}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}' | '\u{10000}'..='\u{10FFFF}')
}

fn name_start(c: char) -> bool {
    c.is_ascii_alphabetic()
        || c == '_'
        || c == ':'
        || matches!(c, '\u{C0}'..='\u{D6}' | '\u{D8}'..='\u{F6}' | '\u{F8}'..='\u{2FF}' | '\u{370}'..='\u{37D}'
            | '\u{37F}'..='\u{1FFF}' | '\u{200C}'..='\u{200D}' | '\u{2070}'..='\u{218F}' | '\u{2C00}'..='\u{2FEF}'
            | '\u{3001}'..='\u{D7FF}' | '\u{F900}'..='\u{FDCF}' | '\u{FDF0}'..='\u{FFFD}' | '\u{10000}'..='\u{EFFFF}')
}

fn name_char(c: char) -> bool {
    name_start(c)
        || c.is_ascii_digit()
        || matches!(c, '-' | '.' | '\u{B7}' | '\u{300}'..='\u{36F}' | '\u{203F}'..='\u{2040}')
}

impl<'a> Reader<'a> {
    fn rest(&self) -> &'a str {
        &self.s[self.i..]
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn eat(&mut self, lit: &str) -> bool {
        if self.rest().starts_with(lit) {
            self.i += lit.len();
            true
        } else {
            false
        }
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.i += c.len_utf8();
        Some(c)
    }

    /// expat's "<message>: line L, column C" at the current position.
    fn err(&self, what: &str) -> String {
        let before = &self.s[..self.i];
        let line = before.matches('\n').count() + 1;
        let col = before.rsplit('\n').next().unwrap_or("").chars().count();
        format!("{what}: line {line}, column {col}")
    }

    /// The document ended inside the markup that began at `tok`.
    fn unclosed(&mut self) -> String {
        self.i = self.tok;
        self.err("unclosed token")
    }

    fn space(&mut self) -> bool {
        let start = self.i;
        while matches!(self.peek(), Some(' ' | '\t' | '\n' | '\r')) {
            self.i += 1;
        }
        self.i > start
    }

    fn name(&mut self) -> Result<String, String> {
        let start = self.i;
        match self.peek() {
            Some(c) if name_start(c) => {
                self.bump();
            }
            _ => return Err(self.bad_token()),
        }
        while matches!(self.peek(), Some(c) if name_char(c)) {
            self.bump();
        }
        Ok(self.s[start..self.i].to_string())
    }

    /// "unclosed token" at the end, else "not well-formed (invalid token)",
    /// here.
    fn bad_token(&mut self) -> String {
        if self.rest().is_empty() {
            return self.unclosed();
        }
        self.err("not well-formed (invalid token)")
    }

    /// A reference after its '&': the character it stands for. expat
    /// points at the first character that can't continue it, or at the '&'
    /// for one it can read but not use.
    fn reference(&mut self) -> Result<char, String> {
        let at = self.i - 1;
        // in text the reference is a token of its own; in a value, the tag is
        if !self.in_value {
            self.tok = at;
        }
        self.reference_body(at)
    }

    fn reference_body(&mut self, at: usize) -> Result<char, String> {
        if self.eat("#") {
            let hex = self.eat("x");
            let start = self.i;
            while matches!(self.peek(), Some(c) if if hex { c.is_ascii_hexdigit() } else { c.is_ascii_digit() }) {
                self.i += 1;
            }
            let digits = &self.s[start..self.i];
            if digits.is_empty() || !self.rest().starts_with(';') {
                return Err(self.bad_token());
            }
            self.i += 1;
            let v = u32::from_str_radix(digits, if hex { 16 } else { 10 }).ok();
            return match v.and_then(char::from_u32) {
                Some(c) if is_char(c) => Ok(c),
                _ => {
                    self.i = at;
                    Err(self.err("reference to invalid character number"))
                }
            };
        }
        if !self.peek().is_some_and(name_start) {
            return Err(self.bad_token());
        }
        let start = self.i;
        while matches!(self.peek(), Some(c) if name_char(c)) {
            self.bump();
        }
        let name = &self.s[start..self.i];
        if !self.rest().starts_with(';') {
            return Err(self.bad_token());
        }
        self.i += 1;
        Ok(match name {
            "lt" => '<',
            "gt" => '>',
            "amp" => '&',
            "quot" => '"',
            "apos" => '\'',
            _ => {
                self.i = at;
                return Err(self.err("undefined entity"));
            }
        })
    }

    /// Up to and past `end`, every character a legal one; None when the
    /// document ends first.
    fn skip_to(&mut self, end: &str) -> Result<Option<&'a str>, String> {
        let e = self.rest().find(end).unwrap_or(self.rest().len());
        let body = &self.s[self.i..self.i + e];
        if let Some(bad) = body.char_indices().find(|&(_, c)| !is_char(c)) {
            self.i += bad.0;
            return Err(self.err("not well-formed (invalid token)"));
        }
        if e == self.rest().len() {
            self.i = self.s.len();
            return Ok(None);
        }
        self.i += e + end.len();
        Ok(Some(body))
    }

    /// A comment after its "<!--": no "--" inside it (expat points just
    /// past one).
    fn comment(&mut self) -> Result<(), String> {
        let start = self.i;
        match self.rest().find("--") {
            Some(d) if self.rest()[d..].starts_with("-->") => {
                if let Some(bad) = self.rest()[..d].char_indices().find(|&(_, c)| !is_char(c)) {
                    self.i += bad.0;
                    return Err(self.err("not well-formed (invalid token)"));
                }
                self.i += d + 3;
                Ok(())
            }
            Some(d) => {
                self.i = start + d + 2;
                Err(self.bad_token())
            }
            None => Err(self.unclosed()),
        }
    }

    /// A processing instruction after its "<?", which is at `open`.
    fn pi(&mut self, open: usize, at_start: bool) -> Result<(), String> {
        let target = self.name()?;
        if target.eq_ignore_ascii_case("xml") && target != "xml" {
            // expat reads "xml" in any other case as a bad name
            return Err(self.bad_token());
        }
        if target == "xml" && !at_start {
            self.i = open;
            return Err(self.err("XML or text declaration not at start of entity"));
        }
        if !self.space() && !self.rest().starts_with("?>") {
            return Err(self.bad_token());
        }
        match self.skip_to("?>")? {
            Some(_) => Ok(()),
            None => Err(self.unclosed()),
        }
    }

    fn doctype(&mut self) -> Result<(), String> {
        // a name, then anything up to the '>' outside any [...] subset
        let mut depth = 0;
        while let Some(c) = self.bump() {
            match c {
                '[' => depth += 1,
                ']' => depth -= 1,
                '>' if depth == 0 => return Ok(()),
                c if !is_char(c) => return Err(self.err("not well-formed (invalid token)")),
                _ => {}
            }
        }
        Err(self.unclosed())
    }

    fn attr_value(&mut self) -> Result<String, String> {
        let q = match self.peek() {
            Some(q @ ('"' | '\'')) => q,
            _ => return Err(self.bad_token()),
        };
        self.bump();
        self.in_value = true;
        let mut v = String::new();
        let r = loop {
            match self.peek() {
                Some(c) if c == '<' || !is_char(c) => break Err(self.bad_token()),
                None => break Err(self.bad_token()),
                Some(c) => {
                    self.bump();
                    match c {
                        _ if c == q => break Ok(v),
                        '&' => match self.reference() {
                            Ok(c) => v.push(c),
                            Err(e) => break Err(e),
                        },
                        '\t' | '\n' | '\r' => v.push(' '),
                        c => v.push(c),
                    }
                }
            }
        };
        self.in_value = false;
        r
    }
}

/// The namespace a prefix is bound to, innermost first ("" the default;
/// "xml" always the XML namespace).
fn lookup<'f>(stack: &'f [Frame], own: &'f [(String, String)], prefix: &str) -> Option<&'f str> {
    if prefix == "xml" {
        return Some(XML_NS);
    }
    own.iter()
        .chain(stack.iter().rev().flat_map(|f| f.binds.iter()))
        .find(|(p, _)| p == prefix)
        .map(|(_, u)| u.as_str())
}

/// ElementTree's name for a qualified name: "{uri}local", or "local".
fn expand(stack: &[Frame], own: &[(String, String)], qname: &str, element: bool) -> Option<String> {
    match qname.split_once(':') {
        Some((p, local)) => lookup(stack, own, p).filter(|u| !u.is_empty()).map(|u| format!("{{{u}}}{local}")),
        None if element => Some(match lookup(stack, own, "") {
            Some(u) if !u.is_empty() => format!("{{{u}}}{qname}"),
            _ => qname.to_string(),
        }),
        None => Some(qname.to_string()),
    }
}

/// Every zbar `data` element of `doc`, or the ParseError's message.
pub fn zbar_data(doc: &str) -> Result<Vec<Data>, String> {
    let want = format!("{{{ZBAR_NS}}}data");
    let mut r = Reader { s: doc, i: 0, tok: 0, in_value: false };
    r.eat("\u{FEFF}");
    // the XML declaration may only come first
    let decl_at = r.i;
    let mut out: Vec<Data> = Vec::new();
    let mut stack: Vec<Frame> = Vec::new();
    let mut seen_root = false;
    loop {
        if stack.is_empty() {
            // the prolog, or what may follow the root: space, comments, PIs
            r.space();
            if r.rest().is_empty() {
                return if seen_root { Ok(out) } else { Err(r.err("no element found")) };
            }
            let at = r.i;
            r.tok = at;
            if r.eat("<?") {
                r.pi(at, at == decl_at)?;
                continue;
            }
            if r.eat("<!--") {
                r.comment()?;
                continue;
            }
            if !r.peek().is_some_and(is_char) {
                return Err(r.bad_token());
            }
            if r.rest().starts_with("</") {
                // no end tag outside the root: expat stops at its '/'
                r.i += 1;
                return Err(r.bad_token());
            }
            if seen_root {
                return Err(r.err("junk after document element"));
            }
            if r.eat("<!DOCTYPE") {
                r.doctype()?;
                continue;
            }
            if r.rest().starts_with("<!") {
                return Err(r.err("syntax error"));
            }
            if !r.rest().starts_with('<') {
                // a word where markup belongs (a '#' and a name is one too):
                // expat stops at the first character that can't continue
                // it, or calls the word itself a syntax error
                if r.eat("#") || r.peek().is_some_and(name_start) {
                    while matches!(r.peek(), Some(c) if name_char(c)) {
                        r.bump();
                    }
                    if matches!(r.peek(), Some(c) if !matches!(c, ' ' | '\t' | '\n' | '\r')) {
                        return Err(r.bad_token());
                    }
                    r.i = at;
                }
                return Err(r.err("syntax error"));
            }
        }
        // content of the open element (or the root's start tag)
        if r.rest().is_empty() {
            return Err(r.err("no element found"));
        }
        let open = r.i;
        r.tok = open;
        if r.eat("<![CDATA[") {
            match r.skip_to("]]>")? {
                Some(body) => push_text(&stack, &mut out, body),
                // expat says this one at the end
                None => return Err(r.err("unclosed CDATA section")),
            }
            continue;
        }
        if r.eat("<!--") {
            r.comment()?;
            continue;
        }
        if r.eat("<?") {
            r.pi(open, false)?;
            continue;
        }
        if r.eat("</") {
            let name_at = r.i;
            let name = r.name()?;
            r.space();
            if !r.eat(">") {
                return Err(r.bad_token());
            }
            match stack.pop() {
                Some(f) if f.qname == name => {}
                _ => {
                    r.i = name_at;
                    return Err(r.err("mismatched tag"));
                }
            }
            if stack.is_empty() {
                seen_root = true;
            }
            continue;
        }
        if r.eat("<") {
            if r.rest().starts_with('!') {
                return Err(r.err("syntax error"));
            }
            let qname = r.name()?;
            // namespace errors are the start tag's, and point at its '<'
            let tag_err = |r: &mut Reader, what: &str| {
                r.i = open;
                Err(r.err(what))
            };
            let mut attrs: Vec<(String, String)> = Vec::new();
            let mut own: Vec<(String, String)> = Vec::new();
            let empty = loop {
                let spaced = r.space();
                if r.eat("/>") {
                    break true;
                }
                if r.eat(">") {
                    break false;
                }
                if r.rest().starts_with('/') {
                    // a '/' not followed by '>': expat points past it
                    r.i += 1;
                    return Err(r.bad_token());
                }
                if !spaced {
                    return Err(r.bad_token());
                }
                let an_at = r.i;
                let an = r.name()?;
                r.space();
                if !r.eat("=") {
                    return Err(r.bad_token());
                }
                r.space();
                let v = r.attr_value()?;
                if attrs.iter().any(|(n, _)| *n == an) {
                    r.i = an_at;
                    return Err(r.err("duplicate attribute"));
                }
                let reserved = v == XML_NS || v == XMLNS_NS;
                if an == "xmlns" {
                    if reserved {
                        return tag_err(&mut r, "prefix must not be bound to one of the reserved namespace names");
                    }
                    own.push((String::new(), v.clone()));
                } else if let Some(p) = an.strip_prefix("xmlns:") {
                    if p == "xmlns" {
                        return tag_err(&mut r, "reserved prefix (xmlns) must not be declared or undeclared");
                    }
                    if p == "xml" && v != XML_NS {
                        return tag_err(&mut r, "reserved prefix (xml) must not be undeclared or bound to another namespace name");
                    }
                    if p != "xml" && reserved {
                        return tag_err(&mut r, "prefix must not be bound to one of the reserved namespace names");
                    }
                    if v.is_empty() {
                        return tag_err(&mut r, "must not undeclare prefix");
                    }
                    own.push((p.to_string(), v.clone()));
                }
                attrs.push((an, v));
            };
            let Some(expanded) = expand(&stack, &own, &qname, true) else {
                return tag_err(&mut r, "unbound prefix");
            };
            let mut format = None;
            for (an, v) in &attrs {
                if an == "xmlns" || an.starts_with("xmlns:") {
                    continue;
                }
                match expand(&stack, &own, an, false) {
                    None => return tag_err(&mut r, "unbound prefix"),
                    Some(n) if n == "format" => format = Some(v.clone()),
                    Some(_) => {}
                }
            }
            // a child closes its parent's text
            if let Some(top) = stack.last_mut() {
                top.data = None;
            }
            let data = (expanded == want).then(|| {
                out.push(Data { format, text: String::new() });
                out.len() - 1
            });
            if empty {
                if stack.is_empty() {
                    seen_root = true;
                }
            } else {
                stack.push(Frame { qname, binds: own, data });
            }
            continue;
        }
        // character data, up to the next markup
        let end = r.rest().find(['<', '&']).map_or(r.s.len(), |e| r.i + e);
        let chunk = &r.s[r.i..end];
        if let Some(bad) = chunk.char_indices().find(|&(_, c)| !is_char(c)) {
            r.i += bad.0;
            return Err(r.err("not well-formed (invalid token)"));
        }
        if let Some(e) = chunk.find("]]>") {
            // expat points at its '>'
            r.i += e + 2;
            return Err(r.err("not well-formed (invalid token)"));
        }
        push_text(&stack, &mut out, chunk);
        r.i = end;
        if r.eat("&") {
            let c = r.reference()?;
            push_text(&stack, &mut out, c.encode_utf8(&mut [0; 4]));
        }
    }
}

fn push_text(stack: &[Frame], out: &mut [Data], s: &str) {
    if let Some(i) = stack.last().and_then(|f| f.data) {
        out[i].text.push_str(s);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DOC: &str = "<barcodes xmlns='http://zbar.sourceforge.net/2008/barcode'>\n<source href='x'>\n<index num='0'>\n\
        <symbol type='QR-Code' quality='1'><polygon points='+1,+1'/><data><![CDATA[a]]]]><![CDATA[>b]]></data></symbol>\n\
        <symbol type='QR-Code'><data format=\"base64\" length='2'><![CDATA[aGk=]]></data></symbol>\n\
        </index>\n</source>\n</barcodes>\n";

    #[test]
    fn reads_zbar_output() {
        let d = zbar_data(DOC).unwrap();
        assert_eq!(
            d,
            vec![
                Data { format: None, text: "a]]>b".into() },
                Data { format: Some("base64".into()), text: "aGk=".into() }
            ]
        );
    }

    #[test]
    fn namespaces_decide() {
        assert!(zbar_data("<data>x</data>").unwrap().is_empty());
        let d = zbar_data(&format!("<z:a xmlns:z='{ZBAR_NS}'><z:data>x<!-- c -->y<b/>z</z:data></z:a>")).unwrap();
        assert_eq!(d, vec![Data { format: None, text: "xy".into() }]);
        assert!(zbar_data("<z:a/>").unwrap_err().starts_with("unbound prefix"));
    }

    #[test]
    fn malformed_is_an_error() {
        for bad in ["", "<a>", "<a></b>", "<a/><b/>", "<a>&foo;</a>", "<a>\u{1}</a>", "<a x='1' x='2'/>", "x<a/>", "<a>]]></a>"] {
            assert!(zbar_data(bad).is_err(), "{bad:?}");
        }
        assert_eq!(zbar_data("").unwrap_err(), "no element found: line 1, column 0");
    }
}
