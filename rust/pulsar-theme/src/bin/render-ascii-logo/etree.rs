//! What split_glow needs of xml.etree.ElementTree: ET.fromstring's tree
//! (tags and attribute names as "{uri}local" in a namespace, attributes in
//! document order without the xmlns declarations, .text and .tail with
//! comments and processing instructions dropped and the text either side
//! of them joined, entities and character references expanded),
//! register_namespace's global prefix table, and ET.tostring(root,
//! encoding="unicode"): Python 3.15's _namespaces and _serialize_xml, so
//! the SVG handed to magick is the original's to the byte.
//!
//! roxmltree reads the document. A document it refuses is reported as
//! ElementTree's ParseError, worded by the engine's expat-compatible
//! reader (pulsar_theme::xml) where that one refuses it too. roxmltree
//! accepts a prefix declared with an empty uri (xmlns:p=""), which expat
//! refuses, so that is looked for and refused with expat's words.

use pulsar_theme::exc;

#[derive(Clone, Debug)]
pub struct Elem {
    pub tag: String,
    pub attrs: Vec<(String, String)>,
    pub text: Option<String>,
    pub tail: Option<String>,
    pub children: Vec<Elem>,
}

impl Elem {
    pub fn get(&self, k: &str) -> Option<&str> {
        self.attrs.iter().find(|(a, _)| a == k).map(|(_, v)| v.as_str())
    }
}

/// "{uri}local", or the bare name for no namespace. roxmltree gives an
/// element under xmlns="" (the default namespace undeclared) the empty
/// uri; expat gives it none, so ElementTree's tag is the bare name.
fn qname(ns: Option<&str>, name: &str) -> String {
    match ns {
        Some(u) if !u.is_empty() => format!("{{{u}}}{name}"),
        _ => name.to_string(),
    }
}

/// Whether the start tag `tag` begins (at its "<") declares a prefix with
/// an empty uri, xmlns:p="": Namespaces in XML 1.0 forbids that, and
/// expat refuses it where roxmltree lets it through
fn undeclares_prefix(tag: &str) -> bool {
    let b = tag.as_bytes();
    let ws = |c: u8| matches!(c, b' ' | b'\t' | b'\r' | b'\n');
    let mut i = 1;
    while i < b.len() && !ws(b[i]) && b[i] != b'/' && b[i] != b'>' {
        i += 1;
    }
    loop {
        while i < b.len() && ws(b[i]) {
            i += 1;
        }
        if i >= b.len() || b[i] == b'/' || b[i] == b'>' {
            return false;
        }
        let start = i;
        while i < b.len() && !ws(b[i]) && b[i] != b'=' {
            i += 1;
        }
        let name = &tag[start..i];
        while i < b.len() && ws(b[i]) {
            i += 1;
        }
        if i >= b.len() || b[i] != b'=' {
            return false;
        }
        i += 1;
        while i < b.len() && ws(b[i]) {
            i += 1;
        }
        let Some(&q) = b.get(i).filter(|&&q| q == b'"' || q == b'\'') else { return false };
        i += 1;
        let value = i;
        while i < b.len() && b[i] != q {
            i += 1;
        }
        if i >= b.len() {
            return false;
        }
        if name.starts_with("xmlns:") && i == value {
            return true;
        }
        i += 1;
    }
}

/// expat's "line L, column C" for byte offset `at`: lines from 1, the
/// column in characters from 0
fn position(text: &str, at: usize) -> String {
    let before = &text[..at];
    let line = before.matches('\n').count() + 1;
    let col = before.rsplit('\n').next().unwrap_or("").chars().count();
    format!("line {line}, column {col}")
}

fn push(t: &mut Option<String>, s: &str) {
    if s.is_empty() {
        return;
    }
    match t {
        Some(x) => x.push_str(s),
        None => *t = Some(s.to_string()),
    }
}

fn build(n: roxmltree::Node) -> Elem {
    let tag = qname(n.tag_name().namespace(), n.tag_name().name());
    let attrs = n.attributes().map(|a| (qname(a.namespace(), a.name()), a.value().to_string())).collect();
    let mut e = Elem { tag, attrs, text: None, tail: None, children: Vec::new() };
    for c in n.children() {
        if c.is_element() {
            e.children.push(build(c));
        } else if c.is_text() {
            let s = c.text().unwrap_or("");
            match e.children.last_mut() {
                Some(last) => push(&mut last.tail, s),
                None => push(&mut e.text, s),
            }
        }
    }
    e
}

/// ET.fromstring(text)
pub fn fromstring(text: &str) -> Elem {
    let opts = roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() };
    match roxmltree::Document::parse_with_options(text, opts) {
        Ok(doc) => {
            // the first element, in document order, that undeclares a
            // prefix: expat's error, at that element's "<"
            let bad = doc.descendants().filter(|n| n.is_element()).map(|n| n.range().start).find(|&at| undeclares_prefix(&text[at..]));
            if let Some(at) = bad {
                exc::raise("xml.etree.ElementTree.ParseError", format!("must not undeclare prefix: {}", position(text, at)));
            }
            build(doc.root_element())
        }
        Err(e) => {
            let msg = match (unclosed_token(text), pulsar_theme::xml::parse(text.as_bytes())) {
                (Some(m), _) => m,
                (None, Err(m)) => m,
                (None, Ok(_)) => e.to_string(),
            };
            exc::raise("xml.etree.ElementTree.ParseError", msg)
        }
    }
}

/// expat's error for a document that ends inside markup (a truncated
/// file): "unclosed token" at the "<" it began with
fn unclosed_token(text: &str) -> Option<String> {
    let at = text.rfind('<')?;
    if text[at..].contains('>') {
        return None;
    }
    Some(format!("unclosed token: {}", position(text, at)))
}

/// ElementTree's _namespace_map: uri -> prefix, in insertion order
pub struct NsMap(Vec<(String, String)>);

impl Default for NsMap {
    fn default() -> NsMap {
        NsMap(
            [
                ("http://www.w3.org/XML/1998/namespace", "xml"),
                ("http://www.w3.org/1999/xhtml", "html"),
                ("http://www.w3.org/1999/02/22-rdf-syntax-ns#", "rdf"),
                ("http://schemas.xmlsoap.org/wsdl/", "wsdl"),
                ("http://www.w3.org/2001/XMLSchema", "xs"),
                ("http://www.w3.org/2001/XMLSchema-instance", "xsi"),
                ("http://purl.org/dc/elements/1.1/", "dc"),
            ]
            .iter()
            .map(|(u, p)| (u.to_string(), p.to_string()))
            .collect(),
        )
    }
}

impl NsMap {
    /// ET.register_namespace(prefix, uri)
    pub fn register(&mut self, prefix: &str, uri: &str) {
        // re.match(r"ns\d+$", prefix)
        let reserved = prefix.strip_prefix("ns").is_some_and(|d| {
            let d = d.strip_suffix('\n').unwrap_or(d);
            !d.is_empty() && d.chars().all(|c| pulsar_theme::unicode::decimal(c as u32).is_some())
        });
        if reserved {
            exc::raise("ValueError", "Prefix format reserved for internal use");
        }
        self.0.retain(|(u, p)| u != uri && p != prefix);
        self.0.push((uri.to_string(), prefix.to_string()));
    }

    fn get(&self, uri: &str) -> Option<&str> {
        self.0.iter().find(|(u, _)| u == uri).map(|(_, p)| p.as_str())
    }
}

/// _escape_cdata
fn escape_cdata(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// _escape_attrib
fn escape_attrib(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\r', "&#13;")
        .replace('\n', "&#10;")
        .replace('\t', "&#09;")
}

/// _namespaces: each qname's serialized name, and the uris declared
struct Names {
    qnames: Vec<(String, String)>,
    namespaces: Vec<(String, String)>,
}

impl Names {
    fn add(&mut self, map: &NsMap, q: &str) {
        if self.qnames.iter().any(|(k, _)| k == q) {
            return;
        }
        let v = if let Some(rest) = q.strip_prefix('{') {
            let (uri, tag) = rest.rsplit_once('}').unwrap_or((rest, ""));
            let prefix = match self.namespaces.iter().find(|(u, _)| u == uri) {
                Some((_, p)) => p.clone(),
                None => {
                    let p = map.get(uri).map(str::to_string).unwrap_or_else(|| format!("ns{}", self.namespaces.len()));
                    if p != "xml" {
                        self.namespaces.push((uri.to_string(), p.clone()));
                    }
                    p
                }
            };
            if prefix.is_empty() {
                tag.to_string()
            } else {
                format!("{prefix}:{tag}")
            }
        } else {
            q.to_string()
        };
        self.qnames.push((q.to_string(), v));
    }

    fn walk(&mut self, map: &NsMap, e: &Elem) {
        self.add(map, &e.tag);
        for (k, _) in &e.attrs {
            self.add(map, k);
        }
        for c in &e.children {
            self.walk(map, c);
        }
    }

    fn q(&self, k: &str) -> &str {
        &self.qnames.iter().find(|(q, _)| q == k).expect("every name was added").1
    }
}

fn serialize(out: &mut String, e: &Elem, names: &Names, declare: bool) {
    let tag = names.q(&e.tag);
    out.push('<');
    out.push_str(tag);
    if declare {
        let mut ns: Vec<&(String, String)> = names.namespaces.iter().collect();
        // sorted on prefix (stable)
        ns.sort_by(|a, b| a.1.cmp(&b.1));
        for (uri, prefix) in ns {
            let k = if prefix.is_empty() { String::new() } else { format!(":{prefix}") };
            out.push_str(&format!(" xmlns{k}=\"{}\"", escape_attrib(uri)));
        }
    }
    for (k, v) in &e.attrs {
        out.push_str(&format!(" {}=\"{}\"", names.q(k), escape_attrib(v)));
    }
    let text = e.text.as_deref().filter(|t| !t.is_empty());
    if text.is_some() || !e.children.is_empty() {
        out.push('>');
        if let Some(t) = text {
            out.push_str(&escape_cdata(t));
        }
        for c in &e.children {
            serialize(out, c, names, false);
        }
        out.push_str(&format!("</{tag}>"));
    } else {
        out.push_str(" />");
    }
    if let Some(t) = e.tail.as_deref().filter(|t| !t.is_empty()) {
        out.push_str(&escape_cdata(t));
    }
}

/// ET.tostring(root, encoding="unicode")
pub fn tostring(root: &Elem, map: &NsMap) -> String {
    let mut names = Names { qnames: Vec::new(), namespaces: Vec::new() };
    names.walk(map, root);
    let mut out = String::new();
    serialize(&mut out, root, &names, true);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tree_goes_back_out_as_elementtree_writes_it() {
        let src = "<?xml version=\"1.0\"?>\n<!-- c --><svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:x=\"urn:x\" a=\"1&amp;2\" x:b=\"q&#10;\">\n  <g class=\"k\">t<!-- c -->u<![CDATA[<v>]]></g><x:e/>tail&gt;\n<p y=\"&quot;\t\"/></svg>";
        let mut map = NsMap::default();
        map.register("", "http://www.w3.org/2000/svg");
        map.register("x", "urn:x");
        let e = fromstring(src);
        assert_eq!(
            tostring(&e, &map),
            "<svg xmlns=\"http://www.w3.org/2000/svg\" xmlns:x=\"urn:x\" a=\"1&amp;2\" x:b=\"q&#10;\">\n  <g class=\"k\">tu&lt;v&gt;</g><x:e />tail&gt;\n<p y=\"&quot; \" /></svg>"
        );
        // an unregistered namespace is ns0, ns1...
        let e = fromstring("<a xmlns=\"urn:q\"><b xmlns=\"urn:r\"/></a>");
        assert_eq!(tostring(&e, &NsMap::default()), "<ns0:a xmlns:ns0=\"urn:q\" xmlns:ns1=\"urn:r\"><ns1:b /></ns0:a>");
    }
}
