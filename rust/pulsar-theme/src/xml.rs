//! Enough of xml.etree.ElementTree for `revert --to stock`, which reads a
//! key's default out of the GSettings schema XML: elements, attributes,
//! text (an element's .text is what comes before its first child,
//! comments dropped and the text either side joined, as ElementTree's
//! builder joins it), the five named entities, character references and
//! CDATA. No crate in the toolchain reads XML. A document it can't read
//! is a ParseError, as there, but worded "not well-formed" without
//! expat's line and column.

pub struct Elem {
    pub tag: String,
    pub attrs: Vec<(String, String)>,
    pub text: Option<String>,
    pub children: Vec<Elem>,
}

impl Elem {
    pub fn get(&self, k: &str) -> Option<&str> {
        self.attrs.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str())
    }

    /// Element.iter(tag): this element and every descendant, in document order
    pub fn iter<'a>(&'a self, tag: &str) -> Vec<&'a Elem> {
        let mut out = Vec::new();
        self.walk(tag, &mut out);
        out
    }

    fn walk<'a>(&'a self, tag: &str, out: &mut Vec<&'a Elem>) {
        if self.tag == tag {
            out.push(self);
        }
        for c in &self.children {
            c.walk(tag, out);
        }
    }

    /// Element.find(tag): the first direct child
    pub fn find(&self, tag: &str) -> Option<&Elem> {
        self.children.iter().find(|c| c.tag == tag)
    }
}

const BAD: &str = "not well-formed (invalid token)";

fn unescape(s: &str) -> Result<String, String> {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        let end = after.find(';').ok_or_else(|| BAD.to_string())?;
        let ent = &after[..end];
        let ch = match ent {
            "lt" => '<',
            "gt" => '>',
            "amp" => '&',
            "quot" => '"',
            "apos" => '\'',
            _ if ent.starts_with("#x") => u32::from_str_radix(&ent[2..], 16).ok().and_then(char::from_u32).ok_or("reference to invalid character number")?,
            _ if ent.starts_with('#') => ent[1..].parse::<u32>().ok().and_then(char::from_u32).ok_or("reference to invalid character number")?,
            _ => return Err("undefined entity".into()),
        };
        out.push(ch);
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

pub fn parse(bytes: &[u8]) -> Result<Elem, String> {
    let s = std::str::from_utf8(bytes).map_err(|_| BAD.to_string())?;
    let s = s.replace("\r\n", "\n");
    let mut stack: Vec<Elem> = Vec::new();
    let mut root: Option<Elem> = None;
    let mut i = 0;
    let b = s.as_bytes();
    // where text goes: before the first child into .text, after it nowhere
    // this reader needs (an element's .tail)
    let push_text = |stack: &mut Vec<Elem>, t: &str| {
        if let Some(top) = stack.last_mut() {
            if top.children.is_empty() {
                top.text.get_or_insert_with(String::new).push_str(t);
            }
        }
    };
    while i < b.len() {
        if b[i] != b'<' {
            let end = s[i..].find('<').map_or(b.len(), |n| i + n);
            let t = unescape(&s[i..end])?;
            if stack.is_empty() {
                if !t.trim().is_empty() {
                    return Err(if root.is_some() { "junk after document element".into() } else { "syntax error".into() });
                }
            } else {
                push_text(&mut stack, &t);
            }
            i = end;
            continue;
        }
        let rest = &s[i..];
        if rest.starts_with("<!--") {
            let end = rest.find("-->").ok_or("unclosed token")?;
            i += end + 3;
        } else if rest.starts_with("<![CDATA[") {
            let end = rest.find("]]>").ok_or("unclosed CDATA section")?;
            push_text(&mut stack, &rest[9..end]);
            i += end + 3;
        } else if rest.starts_with("<?") {
            let end = rest.find("?>").ok_or("unclosed token")?;
            i += end + 2;
        } else if rest.starts_with("<!") {
            let end = rest.find('>').ok_or("unclosed token")?;
            i += end + 1;
        } else if rest.starts_with("</") {
            let end = rest.find('>').ok_or("unclosed token")?;
            let name = rest[2..end].trim();
            let el = stack.pop().ok_or_else(|| BAD.to_string())?;
            if el.tag != name {
                return Err("mismatched tag".into());
            }
            match stack.last_mut() {
                Some(p) => p.children.push(el),
                None => root = Some(el),
            }
            i += end + 1;
        } else {
            // a start tag: name, attributes, maybe self-closing
            let mut j = 1;
            let rb = rest.as_bytes();
            while j < rb.len() && !rb[j].is_ascii_whitespace() && rb[j] != b'>' && rb[j] != b'/' {
                j += 1;
            }
            let tag = rest[1..j].to_string();
            if tag.is_empty() {
                return Err(BAD.into());
            }
            let mut attrs = Vec::new();
            loop {
                while j < rb.len() && rb[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j >= rb.len() {
                    return Err("unclosed token".into());
                }
                if rb[j] == b'>' {
                    j += 1;
                    stack.push(Elem { tag, attrs, text: None, children: Vec::new() });
                    break;
                }
                if rest[j..].starts_with("/>") {
                    j += 2;
                    let el = Elem { tag, attrs, text: None, children: Vec::new() };
                    match stack.last_mut() {
                        Some(p) => p.children.push(el),
                        None => root = Some(el),
                    }
                    break;
                }
                let eq = rest[j..].find('=').ok_or_else(|| BAD.to_string())? + j;
                let name = rest[j..eq].trim().to_string();
                let mut k = eq + 1;
                while k < rb.len() && rb[k].is_ascii_whitespace() {
                    k += 1;
                }
                let q = *rb.get(k).ok_or_else(|| BAD.to_string())?;
                if q != b'"' && q != b'\'' {
                    return Err(BAD.into());
                }
                let close = rest[k + 1..].find(q as char).ok_or_else(|| BAD.to_string())? + k + 1;
                attrs.push((name, unescape(&rest[k + 1..close])?));
                j = close + 1;
            }
            i += j;
        }
    }
    if !stack.is_empty() {
        return Err("no element found".into());
    }
    root.ok_or_else(|| "no element found".into())
}
