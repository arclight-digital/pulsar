//! What `revert --to stock` needs of xml.etree.ElementTree, to read a key's
//! default out of the GSettings schema XML: the tree (roxmltree parses it,
//! DTD internal subsets and their entities included), each element's tag
//! as ElementTree names it ("{uri}local" in a namespace), its attributes,
//! and its .text: the character data before its first child element, with
//! comments and processing instructions dropped and the text either side
//! of them joined, as ElementTree's builder joins it, and None when there
//! is none.
//!
//! roxmltree reads UTF-8 text, so the bytes are decoded first by the XML
//! declaration's encoding, as expat and pyexpat's codec fallback decode
//! them: UTF-8 (by its own name), ISO-8859-1 and US-ASCII and their Python
//! aliases (a "utf8" alias reads only ASCII there, pyexpat maps a codec
//! byte by byte). Any other encoding is one this port can't read; revert
//! checks for one before it changes anything (`unreadable`), so it refuses
//! up front instead of stopping partway.
//!
//! A document that is not well-formed is a ParseError worded as expat
//! words the kind of error, at expat's line and column (for some invalid
//! tokens the column is a character off from expat's).

#[derive(Debug)]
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

#[derive(Clone, Copy, PartialEq, Debug)]
enum Enc {
    Utf8,
    Latin1,
    Ascii,
    /// UTF-16 declared in a document read as bytes: expat refuses it
    Utf16,
}

/// The XML declaration's encoding="..." value, if there is one.
fn declared(b: &[u8]) -> Option<String> {
    if !b.starts_with(b"<?xml") || !b.get(5).is_some_and(|c| c.is_ascii_whitespace()) {
        return None;
    }
    let end = b.windows(2).position(|w| w == b"?>")?;
    let decl = &b[..end];
    let i = decl.windows(8).position(|w| w == b"encoding")?;
    let mut j = i + 8;
    while decl.get(j).is_some_and(|c| c.is_ascii_whitespace()) {
        j += 1;
    }
    if decl.get(j) != Some(&b'=') {
        return None;
    }
    j += 1;
    while decl.get(j).is_some_and(|c| c.is_ascii_whitespace()) {
        j += 1;
    }
    let q = *decl.get(j)?;
    if q != b'"' && q != b'\'' {
        return None;
    }
    let close = decl[j + 1..].iter().position(|&c| c == q)? + j + 1;
    Some(String::from_utf8_lossy(&decl[j + 1..close]).into_owned())
}

/// encodings.normalize_encoding(name).lower(), as codecs.lookup reads a name
fn normalize(name: &str) -> String {
    let mut out = String::new();
    let mut punct = false;
    for c in name.chars() {
        if c.is_alphanumeric() || c == '.' {
            if punct && !out.is_empty() {
                out.push('_');
            }
            if c.is_ascii() {
                out.push(c.to_ascii_lowercase());
            }
            punct = false;
        } else {
            punct = true;
        }
    }
    out
}

/// How expat, then pyexpat's codec fallback, reads a declared encoding;
/// None for one this port can't read.
fn encoding(name: &str) -> Option<Enc> {
    // expat's own names, any case
    match name.to_ascii_uppercase().as_str() {
        "UTF-8" => return Some(Enc::Utf8),
        "ISO-8859-1" => return Some(Enc::Latin1),
        "US-ASCII" => return Some(Enc::Ascii),
        "UTF-16" | "UTF-16BE" | "UTF-16LE" => return Some(Enc::Utf16),
        _ => {}
    }
    // Python's codec names and aliases (encodings/aliases.py) for the
    // codecs that are ASCII, Latin-1, or UTF-8 (which pyexpat maps byte by
    // byte, so only its ASCII half reads)
    let n = normalize(name);
    let latin1 = [
        "latin_1", "latin1", "latin", "l1", "iso8859_1", "iso_8859_1", "iso_8859_1_1987", "8859", "cp819", "csisolatin1", "ibm819",
        "iso_ir_100",
    ];
    let ascii = [
        "ascii", "646", "ansi_x3.4_1968", "ansi_x3_4_1968", "ansi_x3.4_1986", "cp367", "csascii", "ibm367", "iso646_us",
        "iso_646.irv_1991", "iso_ir_6", "us", "us_ascii",
    ];
    let utf8 = ["utf_8", "utf8", "u8", "utf", "utf8_ucs2", "utf8_ucs4", "cp65001"];
    if latin1.contains(&n.as_str()) {
        Some(Enc::Latin1)
    } else if ascii.contains(&n.as_str()) || utf8.contains(&n.as_str()) {
        Some(Enc::Ascii)
    } else {
        None
    }
}

fn split_bom(bytes: &[u8]) -> (bool, &[u8]) {
    match bytes.strip_prefix(b"\xef\xbb\xbf") {
        Some(rest) => (true, rest),
        None => (false, bytes),
    }
}

/// The declared encoding of a schema file this port can't read, if it has
/// one; revert refuses before changing anything.
pub fn unreadable(bytes: &[u8]) -> Option<String> {
    let (_, b) = split_bom(bytes);
    declared(b).filter(|e| encoding(e).is_none())
}

/// line and column of byte `at` as expat counts them: lines from 1,
/// characters from 0 (a UTF-8 sequence is one; `utf8` says the bytes are)
fn line_col(b: &[u8], at: usize, utf8: bool) -> (usize, usize) {
    let before = &b[..at.min(b.len())];
    let line = before.iter().filter(|&&c| c == b'\n').count() + 1;
    let tail = &before[before.iter().rposition(|&c| c == b'\n').map_or(0, |i| i + 1)..];
    let col = if utf8 { tail.iter().filter(|&&c| c & 0xc0 != 0x80).count() } else { tail.len() };
    (line, col)
}

const BAD: &str = "not well-formed (invalid token)";

fn decode(bytes: &[u8]) -> Result<String, String> {
    let (bom, b) = split_bom(bytes);
    let enc = match declared(b) {
        Some(e) => encoding(&e).ok_or_else(|| format!("unknown encoding: {e}"))?,
        None => Enc::Utf8,
    };
    match enc {
        Enc::Utf8 => std::str::from_utf8(b).map(str::to_string).map_err(|e| {
            let (l, c) = line_col(b, e.valid_up_to(), true);
            format!("{BAD}: line {l}, column {c}")
        }),
        Enc::Latin1 => Ok(b.iter().map(|&c| c as char).collect()),
        Enc::Ascii => match b.iter().position(|&c| c >= 0x80) {
            None => Ok(b.iter().map(|&c| c as char).collect()),
            Some(i) => {
                let (l, c) = line_col(b, i, false);
                Err(format!("{BAD}: line {l}, column {c}"))
            }
        },
        Enc::Utf16 if !bom => {
            // expat points at the value, just inside its quote
            let name_at = b.windows(8).position(|w| w == b"encoding").unwrap_or(0);
            let decl_at = b[name_at..].iter().position(|&c| c == b'"' || c == b'\'').map_or(0, |q| name_at + q + 1);
            let (l, c) = line_col(b, decl_at, false);
            Err(format!("encoding specified in XML declaration is incorrect: line {l}, column {c}"))
        }
        Enc::Utf16 => Err(format!("{BAD}: line 1, column 0")),
    }
}

/// expat's wording for the kind of error roxmltree found
fn message(e: &roxmltree::Error, text: &str) -> String {
    use roxmltree::Error as E;
    let what = match e {
        E::UnexpectedCloseTag(..) => "mismatched tag".to_string(),
        E::UnknownEntityReference(..) => "undefined entity".to_string(),
        E::EntityReferenceLoop(_) => "recursive entity reference".to_string(),
        E::DuplicatedAttribute(..) => "duplicate attribute".to_string(),
        E::NoRootNode | E::UnclosedRootNode => "no element found".to_string(),
        E::UnknownNamespace(..) => "unbound prefix".to_string(),
        E::UnexpectedDeclaration(_) => "XML or text declaration not at start of entity".to_string(),
        _ => BAD.to_string(),
    };
    // expat finds an unclosed document at its end
    if matches!(e, E::NoRootNode | E::UnclosedRootNode) {
        let (l, c) = line_col(text.as_bytes(), text.len(), true);
        return format!("{what}: line {l}, column {c}");
    }
    let p = e.pos();
    // something after the document element: the text up to it reads as a
    // whole document
    let at: usize = text
        .split_inclusive('\n')
        .take(p.row.saturating_sub(1) as usize)
        .map(str::len)
        .sum::<usize>()
        + text.split_inclusive('\n').nth(p.row.saturating_sub(1) as usize).map_or(0, |l| {
            l.char_indices().nth(p.col.saturating_sub(1) as usize).map_or(l.len(), |(i, _)| i)
        });
    let opt = roxmltree::ParsingOptions { allow_dtd: true, ..roxmltree::ParsingOptions::default() };
    if what == BAD && at <= text.len() && roxmltree::Document::parse_with_options(&text[..at], opt).is_ok() {
        return format!("junk after document element: line {}, column {}", p.row, p.col.saturating_sub(1));
    }
    // expat points at a close tag's name, past its "</", and at the "<" of
    // an element whose prefix is unbound
    let shift: i64 = match e {
        E::UnexpectedCloseTag(..) => 2,
        E::UnknownNamespace(..) => -1,
        _ => 0,
    };
    format!("{what}: line {}, column {}", p.row, (p.col as i64 + shift - 1).max(0))
}

fn tag(name: roxmltree::ExpandedName) -> String {
    match name.namespace() {
        Some(ns) => format!("{{{ns}}}{}", name.name()),
        None => name.name().to_string(),
    }
}

fn build(n: roxmltree::Node) -> Elem {
    let mut text: Option<String> = None;
    let mut children = Vec::new();
    for c in n.children() {
        if c.is_element() {
            children.push(build(c));
        } else if c.is_text() && children.is_empty() {
            let t = c.text().unwrap_or("");
            if !t.is_empty() {
                text.get_or_insert_with(String::new).push_str(t);
            }
        }
    }
    let attrs = n
        .attributes()
        .map(|a| {
            let k = match a.namespace() {
                Some(ns) => format!("{{{ns}}}{}", a.name()),
                None => a.name().to_string(),
            };
            (k, a.value().to_string())
        })
        .collect();
    Elem { tag: tag(n.tag_name()), attrs, text, children }
}

/// ElementTree.parse(file).getroot(); Err is the ParseError's text
pub fn parse(bytes: &[u8]) -> Result<Elem, String> {
    let text = decode(bytes)?;
    let opt = roxmltree::ParsingOptions { allow_dtd: true, ..roxmltree::ParsingOptions::default() };
    let doc = roxmltree::Document::parse_with_options(&text, opt).map_err(|e| message(&e, &text))?;
    Ok(build(doc.root_element()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: (&str, &str) = ("<schemalist><schema id=\"s\"><key name=\"k\"><default>", "</default></key></schema></schemalist>");

    fn s(body: &[u8]) -> Vec<u8> {
        [S.0.as_bytes(), body, S.1.as_bytes()].concat()
    }

    /// what upstream_default reads: schema s, key k's default .text
    fn lookup(doc: &[u8]) -> String {
        match parse(doc) {
            Err(m) => format!("ParseError: {m}"),
            Ok(root) => {
                for sch in root.iter("schema") {
                    if sch.get("id") != Some("s") {
                        continue;
                    }
                    for k in sch.iter("key") {
                        if k.get("name") == Some("k") {
                            if let Some(d) = k.find("default") {
                                return match &d.text {
                                    None => "None".into(),
                                    Some(t) => format!("text:{t}"),
                                };
                            }
                        }
                    }
                }
                "nothing".into()
            }
        }
    }

    /// ElementTree's answers in the image's Python 3.15.2, for the same
    /// documents
    #[test]
    fn schema_defaults_read_as_elementtree_reads_them() {
        let dt = |subset: &str, body: &[u8]| [format!("<!DOCTYPE schemalist [ {subset} ]>").as_bytes(), &s(body)].concat();
        let decl = |enc: &str, body: &[u8]| [format!("<?xml version=\"1.0\" encoding=\"{enc}\"?>").as_bytes(), &s(body)].concat();
        let cases: Vec<(Vec<u8>, &str)> = vec![
            (s(b"'teal'"), "text:'teal'"),
            (s(b"'te<!-- c -->al'"), "text:'teal'"),
            (s(b"<![CDATA['te<a>l']]>"), "text:'te<a>l'"),
            (s(b"&#39;teal&#x27; &amp; &lt;x&gt; &quot;&apos;"), "text:'teal' & <x> \"'"),
            ([b"<?xml version=\"1.0\"?>".as_slice(), &dt("<!ENTITY acc \"'teal'\">", b"&acc;")].concat(), "text:'teal'"),
            (dt("<!ENTITY a \"x&b;y\"> <!ENTITY b \"Q\">", b"&a;"), "text:xQy"),
            (dt("<!ENTITY a \"<i>z</i>\">", b"p&a;q"), "text:p"),
            (dt("<!ENTITY % pe \"x\"> <!ENTITY a \"v\">", b"&a;"), "text:v"),
            (dt("<!ATTLIST key name CDATA #IMPLIED> <!ELEMENT schemalist ANY> <!ENTITY a \"v\">", b"&a;"), "text:v"),
            (dt("<!ENTITY a 'sq\"x'>", b"&a;"), "text:sq\"x"),
            ([b"<!DOCTYPE schemalist SYSTEM \"x.dtd\">".as_slice(), &s(b"'s'")].concat(), "text:'s'"),
            ([b"<!DOCTYPE schemalist>".as_slice(), &s(b"'s'")].concat(), "text:'s'"),
            (s(b""), "None"),
            (b"<schemalist><schema id=\"s\"><key name=\"k\"><default/></key></schema></schemalist>".to_vec(), "None"),
            (s(b"a<b>c</b>d"), "text:a"),
            (s(b"<b>c</b>d"), "None"),
            (s(b"\r\n  'x'\r\n"), "text:\n  'x'\n"),
            (s(b"a\rb"), "text:a\nb"),
            (s(b"a<?pi x?>b"), "text:ab"),
            (decl("ISO-8859-1", b"'r\xe9d'"), "text:'r\u{e9}d'"),
            (decl("iso-8859-1", b"'r\xe9d'"), "text:'r\u{e9}d'"),
            (decl("latin-1", b"'r\xe9d'"), "text:'r\u{e9}d'"),
            (decl("latin1", b"'r\xe9d'"), "text:'r\u{e9}d'"),
            (decl("US-ASCII", b"'red'"), "text:'red'"),
            (decl("US-ASCII", b"'r\xe9d'"), "ParseError: not well-formed (invalid token): line 1, column 93"),
            (decl("ascii", b"'r\xe9d'"), "ParseError: not well-formed (invalid token): line 1, column 90"),
            (decl("UTF-8", b"'r\xc3\xa9d'"), "text:'r\u{e9}d'"),
            (decl("utf-8", b"'r\xc3\xa9d'"), "text:'r\u{e9}d'"),
            (decl("utf8", b"'r\xc3\xa9d'"), "ParseError: not well-formed (invalid token): line 1, column 89"),
            (decl("UTF-8", b"'r\xe9d'"), "ParseError: not well-formed (invalid token): line 1, column 90"),
            ([b"<?xml version=\"1.0\"?>".as_slice(), &s(b"'r\xe9d'")].concat(), "ParseError: not well-formed (invalid token): line 1, column 73"),
            (decl("UTF-16", b"'red'"), "ParseError: encoding specified in XML declaration is incorrect: line 1, column 30"),
            ([b"<?xml version='1.0' encoding='ISO-8859-1'?>".as_slice(), &s(b"'r\xe9d'")].concat(), "text:'r\u{e9}d'"),
            ([b"\xef\xbb\xbf".as_slice(), &s(b"'bom'")].concat(), "text:'bom'"),
            ([b"\xef\xbb\xbf".as_slice(), &decl("ISO-8859-1", b"'r\xc3\xa9d'")].concat(), "text:'r\u{c3}\u{a9}d'"),
            ([b"<?xml version=\"1.0\" standalone=\"yes\"?>".as_slice(), &s(b"'s'")].concat(), "text:'s'"),
            (s(b"&nope;"), "ParseError: undefined entity: line 1, column 50"),
            (b"<schemalist><schema id=\"s\"><key name=\"k\"><default>x</default></key></schema>".to_vec(), "ParseError: no element found: line 1, column 76"),
            // expat counts characters, not bytes
            (b"<a>\xc3\xa9\xc3\xa9".to_vec(), "ParseError: no element found: line 1, column 5"),
            (b"<a>\n\xc3\xa9x".to_vec(), "ParseError: no element found: line 2, column 2"),
            (b"<a>xx\n".to_vec(), "ParseError: no element found: line 2, column 0"),
            (b"<a>\xc3\xa9&x;".to_vec(), "ParseError: undefined entity: line 1, column 4"),
            (b"<?xml version=\"1.0\" encoding=\"ISO-8859-1\"?><a>\xe9\xe9&x;".to_vec(), "ParseError: undefined entity: line 1, column 48"),
            (b"<a>\xc3\xa9\xff".to_vec(), "ParseError: not well-formed (invalid token): line 1, column 4"),
            (b"<schemalist xmlns=\"urn:x\"><schema id=\"s\"><key name=\"k\"><default>ns</default></key></schema></schemalist>".to_vec(), "nothing"),
            (b"<schemalist><schema id=\"s\" id=\"t\"><key name=\"k\"><default>d</default></key></schema></schemalist>".to_vec(), "ParseError: duplicate attribute: line 1, column 27"),
            (b"<schemalist><schema id=\"s\"><key name=\"k\"><default>a</defaulx></key></schema></schemalist>".to_vec(), "ParseError: mismatched tag: line 1, column 53"),
            (b"<a:schemalist><schema id=\"s\"/></a:schemalist>".to_vec(), "ParseError: unbound prefix: line 1, column 0"),
            (s(b"a & b"), "ParseError: not well-formed (invalid token)"),
            (s(b"a < b"), "ParseError: not well-formed (invalid token)"),
            (s(b"\x01"), "ParseError: not well-formed (invalid token)"),
            (dt("<!ENTITY a \"&a;\">", b"&a;"), "ParseError: recursive entity reference"),
            ([s(b"'x'").as_slice(), b"junk"].concat(), "ParseError: junk after document element: line 1, column 91"),
            ([s(b"'x'").as_slice(), b"<more/>"].concat(), "ParseError: junk after document element: line 1, column 91"),
            (b"<schemalist><schema id=\"s\"><key name=\"k\" a=\"1\t2\n3\"><default>t</default></key></schema></schemalist>".to_vec(), "text:t"),
            (b"<schemalist><schema id=\"s\"><key name=\"k\"><default>one</default><default>two</default></key><key name=\"k\"><default>three</default></key></schema><schema id=\"s\"><key name=\"k\"><default>four</default></key></schema></schemalist>".to_vec(), "text:one"),
            (b"<schemalist><schema id=\"s\"><child><key name=\"k\"><default>deep</default></key></child></schema></schemalist>".to_vec(), "text:deep"),
            (b"<schemalist><schema id=\"s\"><key name=\"k\"><x><default>notdirect</default></x></key></schema></schemalist>".to_vec(), "nothing"),
            (b"<schemalist><schema id=\"t\"><schema id=\"s\"><key name=\"k\"><default>nested</default></key></schema></schema></schemalist>".to_vec(), "text:nested"),
            (b"<!-- lead --><schemalist><schema id=\"s\"><key name=\"k\"><default> sp </default></key></schema></schemalist>".to_vec(), "text: sp "),
        ];
        for (doc, want) in cases {
            let got = lookup(&doc);
            // where the table has no position, only the kind of error is
            // checked: for these invalid tokens expat's column and
            // roxmltree's are a character apart
            if want.starts_with("ParseError") && !want.contains("line") {
                assert_eq!(got.split(": line").next().unwrap(), want, "{}", String::from_utf8_lossy(&doc));
            } else {
                assert_eq!(got, want, "{}", String::from_utf8_lossy(&doc));
            }
        }
    }

    #[test]
    fn an_encoding_it_cant_read_is_named_before_anything_is_parsed() {
        let d = |e: &str| format!("<?xml version=\"1.0\" encoding=\"{e}\"?><schemalist/>").into_bytes();
        assert_eq!(unreadable(&d("windows-1252")).as_deref(), Some("windows-1252"));
        assert_eq!(unreadable(&d("bogus")).as_deref(), Some("bogus"));
        for ok in ["UTF-8", "utf-8", "ISO-8859-1", "Latin_1", "US-ASCII", "ascii", "utf8", "UTF-16"] {
            assert_eq!(unreadable(&d(ok)), None, "{ok}");
        }
        assert_eq!(unreadable(b"<schemalist/>"), None);
        assert!(parse(&d("windows-1252")).unwrap_err().starts_with("unknown encoding"));
    }
}
