//! What `revert --to stock` needs to read a key's default out of the
//! GSettings schema XML: the tree, through roxmltree (DTD internal subsets
//! and their entities included), each element's tag ("{uri}local" in a
//! namespace), its attributes, and its text: the character data before its
//! first child element.
//!
//! roxmltree reads UTF-8. A file in another encoding is not read; revert
//! checks for one before it changes anything (`unreadable`).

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

/// The root element of a document, or roxmltree's words for what is wrong
/// with it
pub fn parse(bytes: &[u8]) -> Result<Elem, String> {
    let text = std::str::from_utf8(bytes).map_err(|_| "not UTF-8".to_string())?;
    let opt = roxmltree::ParsingOptions { allow_dtd: true, ..roxmltree::ParsingOptions::default() };
    let doc = roxmltree::Document::parse_with_options(text, opt).map_err(|e| e.to_string())?;
    Ok(build(doc.root_element()))
}

/// Whether a file is one `parse` can't read for its encoding
pub fn unreadable(bytes: &[u8]) -> bool {
    std::str::from_utf8(bytes).is_err()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_keys_default_is_read_with_entities_and_namespaces() {
        let root = parse(b"<!DOCTYPE l [ <!ENTITY a \"'teal'\"> ]><l xmlns:x=\"urn:x\"><schema id=\"s\"><key name=\"k\" x:n=\"1\"><default><!-- c -->&a;</default></key></schema></l>").unwrap();
        let key = root.iter("key")[0];
        assert_eq!((key.get("name"), key.get("{urn:x}n")), (Some("k"), Some("1")));
        assert_eq!(key.find("default").unwrap().text.as_deref(), Some("'teal'"));
    }

    #[test]
    fn a_document_that_is_not_well_formed_or_not_utf8_is_an_error() {
        assert!(parse(b"<a><b></a>").is_err());
        assert_eq!(parse(b"<a>\xe9</a>").unwrap_err(), "not UTF-8");
        assert!(unreadable(b"<a>\xe9</a>") && !unreadable("<a>\u{e9}</a>".as_bytes()));
    }
}
