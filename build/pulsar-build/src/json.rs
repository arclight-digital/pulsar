//! Just enough JSON to write what the build writes, laid out the way jq
//! prints it (two-space indent, "key": value), so a file the shell wrote
//! with jq comes out byte for byte the same.

pub enum Json {
    Str(String),
    Obj(Vec<(String, Json)>),
}

pub fn s(v: impl Into<String>) -> Json {
    Json::Str(v.into())
}

impl Json {
    /// jq's default output, with its trailing newline.
    pub fn pretty(&self) -> String {
        let mut out = String::new();
        self.write(&mut out, 0);
        out.push('\n');
        out
    }

    fn write(&self, out: &mut String, depth: usize) {
        match self {
            Json::Str(v) => quote(out, v),
            Json::Obj(fields) if fields.is_empty() => out.push_str("{}"),
            Json::Obj(fields) => {
                out.push_str("{\n");
                for (i, (k, v)) in fields.iter().enumerate() {
                    out.push_str(&"  ".repeat(depth + 1));
                    quote(out, k);
                    out.push_str(": ");
                    v.write(out, depth + 1);
                    if i + 1 < fields.len() {
                        out.push(',');
                    }
                    out.push('\n');
                }
                out.push_str(&"  ".repeat(depth));
                out.push('}');
            }
        }
    }
}

/// A string as jq escapes it: quotes, backslashes and control characters.
fn quote(out: &mut String, v: &str) {
    out.push('"');
    for c in v.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 || c as u32 == 0x7f => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn like_jq() {
        let j = Json::Obj(vec![
            ("a".into(), s("x\"y\\z\n\u{1}")),
            ("b".into(), Json::Obj(vec![("c".into(), s("é"))])),
            ("d".into(), Json::Obj(vec![])),
        ]);
        assert_eq!(j.pretty(), "{\n  \"a\": \"x\\\"y\\\\z\\n\\u0001\",\n  \"b\": {\n    \"c\": \"é\"\n  },\n  \"d\": {}\n}\n");
    }
}
