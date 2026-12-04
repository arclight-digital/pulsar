//! A string as the original's Python held it: a run of code points, lone
//! surrogates included. An argument that isn't UTF-8 comes in as
//! U+DC80..U+DCFF (Python decodes argv with surrogateescape) and goes back
//! out to lsblk and systemd-repart as the bytes it came from; a JSON
//! "\ud800" escape stays one code point. A Rust String can hold neither, so
//! this is the port's string type. (From pulsar-mcp's, with splitlines and
//! the stderr encoding added.)

use crate::unicode;

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PyStr(pub Vec<u32>);

impl From<&str> for PyStr {
    fn from(s: &str) -> PyStr {
        PyStr(s.chars().map(|c| c as u32).collect())
    }
}

impl From<String> for PyStr {
    fn from(s: String) -> PyStr {
        PyStr::from(s.as_str())
    }
}

impl PyStr {
    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// This string followed by `s`.
    pub fn plus(mut self, s: &PyStr) -> PyStr {
        self.0.extend_from_slice(&s.0);
        self
    }

    pub fn plus_str(mut self, s: &str) -> PyStr {
        self.0.extend(s.chars().map(|c| c as u32));
        self
    }

    /// == a Rust string.
    pub fn is(&self, s: &str) -> bool {
        self.0.iter().copied().eq(s.chars().map(|c| c as u32))
    }

    pub fn starts_with(&self, s: &str) -> bool {
        let p: Vec<u32> = s.chars().map(|c| c as u32).collect();
        self.0.starts_with(&p)
    }

    pub fn contains(&self, c: char) -> bool {
        self.0.contains(&(c as u32))
    }

    /// s[-n:]
    pub fn last(&self, n: usize) -> PyStr {
        PyStr(self.0[self.0.len().saturating_sub(n)..].to_vec())
    }

    /// str.strip(): Python's whitespace off both ends.
    pub fn strip(&self) -> PyStr {
        let v = &self.0;
        let start = v.iter().position(|&c| !unicode::is_space(c)).unwrap_or(v.len());
        let end = v.iter().rposition(|&c| !unicode::is_space(c)).map_or(start, |i| i + 1);
        PyStr(v[start..end].to_vec())
    }

    /// str.splitlines(keepends): split at every line boundary Python knows
    /// (\n, \r, \r\n, \v, \f, \x1c, \x1d, \x1e, \x85, U+2028, U+2029).
    pub fn splitlines(&self, keepends: bool) -> Vec<PyStr> {
        let v = &self.0;
        let mut out = Vec::new();
        let mut start = 0;
        let mut i = 0;
        while i < v.len() {
            let c = v[i];
            if matches!(c, 0x0a | 0x0b | 0x0c | 0x0d | 0x1c | 0x1d | 0x1e | 0x85 | 0x2028 | 0x2029) {
                let mut end = i + 1;
                if c == 0x0d && v.get(i + 1) == Some(&0x0a) {
                    end += 1;
                }
                out.push(PyStr(v[start..if keepends { end } else { i }].to_vec()));
                start = end;
                i = end;
            } else {
                i += 1;
            }
        }
        if start < v.len() {
            out.push(PyStr(v[start..].to_vec()));
        }
        out
    }

    /// The text for a person, with any lone surrogate as U+FFFD.
    pub fn lossy(&self) -> String {
        self.0.iter().map(|&c| char::from_u32(c).unwrap_or('\u{fffd}')).collect()
    }

    /// bytes.decode("utf-8", "surrogateescape"): each byte that isn't part
    /// of a valid sequence becomes U+DC00 + the byte.
    pub fn decode_escape(bytes: &[u8]) -> PyStr {
        let mut out = Vec::with_capacity(bytes.len());
        let mut rest = bytes;
        loop {
            match std::str::from_utf8(rest) {
                Ok(s) => {
                    out.extend(s.chars().map(|c| c as u32));
                    return PyStr(out);
                }
                Err(e) => {
                    let good = e.valid_up_to();
                    out.extend(std::str::from_utf8(&rest[..good]).unwrap().chars().map(|c| c as u32));
                    let bad = e.error_len().unwrap_or(rest.len() - good);
                    out.extend(rest[good..good + bad].iter().map(|&b| 0xdc00 + b as u32));
                    rest = &rest[good + bad..];
                }
            }
        }
    }

    /// bytes.decode("utf-8") (strict), with the UnicodeDecodeError's text
    /// on failure, word for word as Python words it.
    pub fn decode_strict(bytes: &[u8]) -> Result<PyStr, PyStr> {
        match std::str::from_utf8(bytes) {
            Ok(s) => Ok(PyStr::from(s)),
            Err(e) => {
                let start = e.valid_up_to();
                let (end, reason) = match e.error_len() {
                    None => (bytes.len(), "unexpected end of data"),
                    Some(n) => {
                        let lead = bytes[start];
                        let bad_lead = (0x80..=0xc1).contains(&lead) || lead >= 0xf5;
                        (start + n, if bad_lead { "invalid start byte" } else { "invalid continuation byte" })
                    }
                };
                let msg = if end - start == 1 {
                    format!("'utf-8' codec can't decode byte 0x{:02x} in position {start}: {reason}", bytes[start])
                } else {
                    format!("'utf-8' codec can't decode bytes in position {start}-{}: {reason}", end - 1)
                };
                Err(PyStr::from(msg))
            }
        }
    }

    /// What os.fsencode makes of it for an argv entry or a path: UTF-8,
    /// U+DC80..U+DCFF back to their bytes, and Python's errors for any other
    /// surrogate and for a NUL.
    pub fn fsencode(&self) -> Result<Vec<u8>, PyStr> {
        let v = &self.0;
        let mut out = Vec::with_capacity(v.len());
        let mut i = 0;
        while i < v.len() {
            let c = v[i];
            if (0xd800..=0xdfff).contains(&c) {
                // the run of surrogates, as the encoder hands it to the error handler
                let mut end = i;
                while end < v.len() && (0xd800..=0xdfff).contains(&v[end]) {
                    end += 1;
                }
                if let Some(k) = (i..end).find(|&k| !(0xdc80..=0xdcff).contains(&v[k])) {
                    let msg = if end - k == 1 {
                        format!("'utf-8' codec can't encode character '\\u{:04x}' in position {k}: surrogates not allowed", v[k])
                    } else {
                        format!("'utf-8' codec can't encode characters in position {k}-{}: surrogates not allowed", end - 1)
                    };
                    return Err(PyStr::from(msg));
                }
                out.extend(v[i..end].iter().map(|&s| (s & 0xff) as u8));
                i = end;
                continue;
            }
            let ch = char::from_u32(c).unwrap();
            let mut buf = [0u8; 4];
            out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
            i += 1;
        }
        if out.contains(&0) {
            return Err(PyStr::from("embedded null byte"));
        }
        Ok(out)
    }

    /// What Python's sys.stderr writes for it: UTF-8, and a lone surrogate
    /// as its \udcXX escape (stderr's errors are always "backslashreplace").
    pub fn stderr_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.0.len());
        for &c in &self.0 {
            match char::from_u32(c) {
                Some(ch) => {
                    let mut buf = [0u8; 4];
                    out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                }
                None => out.extend_from_slice(format!("\\u{c:04x}").as_bytes()),
            }
        }
        out
    }

    /// The UTF-8 bytes of a string this port wrote or decoded strictly (no
    /// surrogates in it): what a file opened for text gets.
    pub fn utf8(&self) -> Vec<u8> {
        self.lossy().into_bytes()
    }

    /// repr(): quoted as Python quotes it, with its escapes.
    pub fn repr(&self) -> String {
        let has_single = self.0.contains(&('\'' as u32));
        let has_double = self.0.contains(&('"' as u32));
        let quote = if has_single && !has_double { '"' } else { '\'' };
        let mut s = String::with_capacity(self.0.len() + 2);
        s.push(quote);
        for &c in &self.0 {
            match c {
                _ if c == quote as u32 || c == '\\' as u32 => {
                    s.push('\\');
                    s.push(char::from_u32(c).unwrap());
                }
                0x09 => s.push_str("\\t"),
                0x0a => s.push_str("\\n"),
                0x0d => s.push_str("\\r"),
                _ if c < 0x20 || c == 0x7f => s.push_str(&format!("\\x{c:02x}")),
                _ if c < 0x7f => s.push(char::from_u32(c).unwrap()),
                _ if unicode::is_printable(c) => s.push(char::from_u32(c).unwrap()),
                _ if c <= 0xff => s.push_str(&format!("\\x{c:02x}")),
                _ if c <= 0xffff => s.push_str(&format!("\\u{c:04x}")),
                _ => s.push_str(&format!("\\U{c:08x}")),
            }
        }
        s.push(quote);
        s
    }

    /// repr() as a PyStr (it may carry a printable non-ASCII character).
    pub fn repr_py(&self) -> PyStr {
        PyStr::from(self.repr())
    }

    /// Python's newline translation on read (text mode, newline=None):
    /// "\r\n" and a lone "\r" become "\n".
    pub fn universal_newlines(&self) -> PyStr {
        let v = &self.0;
        let mut out = Vec::with_capacity(v.len());
        let mut i = 0;
        while i < v.len() {
            if v[i] == 0x0d {
                out.push(0x0a);
                if v.get(i + 1) == Some(&0x0a) {
                    i += 1;
                }
            } else {
                out.push(v[i]);
            }
            i += 1;
        }
        PyStr(out)
    }
}

/// A PyStr built from pieces: Rust text and PyStrs, as an f-string joins them.
#[macro_export]
macro_rules! pyfmt {
    ($($part:expr),* $(,)?) => {{
        let mut s = $crate::pystr::PyStr::default();
        $( s = $crate::pystr::Piece::append(&$part, s); )*
        s
    }};
}

/// One piece of a pyfmt!.
pub trait Piece {
    fn append(&self, to: PyStr) -> PyStr;
}

impl Piece for PyStr {
    fn append(&self, to: PyStr) -> PyStr {
        to.plus(self)
    }
}

impl Piece for &str {
    fn append(&self, to: PyStr) -> PyStr {
        to.plus_str(self)
    }
}

impl Piece for String {
    fn append(&self, to: PyStr) -> PyStr {
        to.plus_str(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repr_quotes_and_escapes_as_python() {
        assert_eq!(PyStr::from("a'").repr(), "\"a'\"");
        assert_eq!(PyStr::from("c'\"").repr(), "'c\\'\"'");
        assert_eq!(PyStr(vec![0x0a, 0x00, 0xe9, 0x200b, 0xd800]).repr(), "'\\n\\x00é\\u200b\\ud800'");
    }

    #[test]
    fn splitlines_as_python() {
        let s = PyStr::from("a\r\nb\rc\x0bd\u{2028}e\n\nf");
        let kept: Vec<String> = s.splitlines(true).iter().map(|l| l.lossy()).collect();
        assert_eq!(kept, ["a\r\n", "b\r", "c\x0b", "d\u{2028}", "e\n", "\n", "f"]);
        let bare: Vec<String> = PyStr::from("x\n").splitlines(false).iter().map(|l| l.lossy()).collect();
        assert_eq!(bare, ["x"]);
        assert!(PyStr::from("").splitlines(true).is_empty());
    }

    #[test]
    fn stderr_escapes_lone_surrogates() {
        assert_eq!(PyStr(vec![0x61, 0xdcff, 0xe9]).stderr_bytes(), b"a\\udcff\xc3\xa9");
    }

    #[test]
    fn decode_errors_are_worded_as_python() {
        assert_eq!(PyStr::decode_strict(b"ab\xe2\x82").unwrap_err().lossy(), "'utf-8' codec can't decode bytes in position 2-3: unexpected end of data");
        assert_eq!(PyStr::decode_strict(b"ab\xff").unwrap_err().lossy(), "'utf-8' codec can't decode byte 0xff in position 2: invalid start byte");
    }

    #[test]
    fn fsencode_takes_escaped_bytes_back() {
        assert_eq!(PyStr(vec![0x78, 0xdcff]).fsencode().unwrap(), b"x\xff");
        assert_eq!(PyStr::from("a\0b").fsencode().unwrap_err().lossy(), "embedded null byte");
    }

    #[test]
    fn strip_takes_pythons_whitespace() {
        assert_eq!(PyStr::from("\u{1c} a \u{85}\u{3000}").strip(), PyStr::from("a"));
    }
}
