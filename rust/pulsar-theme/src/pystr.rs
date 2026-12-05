//! A string as the original's Python held it: a run of code points, lone
//! surrogates included. They are real there: bytes that aren't UTF-8 on
//! stdin come in as U+DC80..U+DCFF (Python 3.15 reads stdin with
//! surrogateescape), and a JSON "\ud800" escape stays one code point. They
//! go back out as the bytes they came from, or as \u escapes in JSON, and a
//! Rust String can hold neither, so this is the port's string type.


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

    pub fn ends_with(&self, s: &str) -> bool {
        let p: Vec<u32> = s.chars().map(|c| c as u32).collect();
        self.0.ends_with(&p)
    }

    /// str.strip(): Python's whitespace off both ends.
    pub fn strip(&self) -> PyStr {
        let v = &self.0;
        let start = v.iter().position(|&c| !char::from_u32(c).is_some_and(char::is_whitespace)).unwrap_or(v.len());
        let end = v.iter().rposition(|&c| !char::from_u32(c).is_some_and(char::is_whitespace)).map_or(start, |i| i + 1);
        PyStr(v[start..end].to_vec())
    }

    /// The text for a person, with any lone surrogate as U+FFFD (only for
    /// messages on stderr, never for what goes to a client or a command).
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

    /// The text as Python writes it to stderr (backslashreplace): a lone
    /// surrogate, a byte that wasn't UTF-8 on the way in, as \udcff.
    pub fn err(&self) -> String {
        let mut s = String::with_capacity(self.0.len());
        for &c in &self.0 {
            match char::from_u32(c) {
                Some(ch) => s.push(ch),
                None => s.push_str(&format!("\\u{c:04x}")),
            }
        }
        s
    }

    /// str.encode() (UTF-8, strict): Err is the UnicodeEncodeError's text
    pub fn encode_strict(&self) -> Result<Vec<u8>, String> {
        let v = &self.0;
        let mut out = Vec::with_capacity(v.len());
        let mut i = 0;
        while i < v.len() {
            match char::from_u32(v[i]) {
                Some(ch) => {
                    let mut buf = [0u8; 4];
                    out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
                    i += 1;
                }
                None => {
                    // the run of surrogates, as the encoder reports it
                    let end = (i..v.len()).find(|&k| char::from_u32(v[k]).is_some()).unwrap_or(v.len());
                    return Err(if end - i == 1 {
                        format!("'utf-8' codec can't encode character '\\u{:04x}' in position {i}: surrogates not allowed", v[i])
                    } else {
                        format!("'utf-8' codec can't encode characters in position {i}-{}: surrogates not allowed", end - 1)
                    });
                }
            }
        }
        Ok(out)
    }

    /// str.partition(sep) for one character: (head, found, tail)
    pub fn partition(&self, sep: char) -> (PyStr, bool, PyStr) {
        match self.0.iter().position(|&c| c == sep as u32) {
            Some(i) => (PyStr(self.0[..i].to_vec()), true, PyStr(self.0[i + 1..].to_vec())),
            None => (self.clone(), false, PyStr(Vec::new())),
        }
    }

    /// str.split(sep) for one character
    pub fn split(&self, sep: char) -> Vec<PyStr> {
        self.0.split(|&c| c == sep as u32).map(|x| PyStr(x.to_vec())).collect()
    }

    /// whether it has a code point a Rust string can't hold
    pub fn has_surrogates(&self) -> bool {
        self.0.iter().any(|&c| char::from_u32(c).is_none())
    }

    /// os.fsencode(self) for a string that came from argv or a file name
    /// (any surrogate in it is an escaped byte): the path it names
    pub fn path(&self) -> std::path::PathBuf {
        use std::os::unix::ffi::OsStringExt;
        let b: Vec<u8> = match self.fsencode() {
            Ok(b) => b,
            Err(m) => crate::exc::raise(if m.is("embedded null byte") { "ValueError" } else { "UnicodeEncodeError" }, m.lossy()),
        };
        std::path::PathBuf::from(std::ffi::OsString::from_vec(b))
    }

    /// What os.fsencode makes of it for an argv entry: UTF-8, U+DC80..U+DCFF
    /// back to their bytes, and Python's errors for any other surrogate and
    /// for a NUL.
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

    /// The UTF-8 bytes of a string with no surrogates in it (one this port
    /// decoded with replacement, or wrote itself).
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
                _ if char::from_u32(c).is_some_and(|c| !c.is_control()) => s.push(char::from_u32(c).unwrap()),
                _ if c <= 0xff => s.push_str(&format!("\\x{c:02x}")),
                _ if c <= 0xffff => s.push_str(&format!("\\u{c:04x}")),
                _ => s.push_str(&format!("\\U{c:08x}")),
            }
        }
        s.push(quote);
        s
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::ffi::OsStrExt;

    #[test]
    fn repr_quotes_and_escapes_as_python() {
        assert_eq!(PyStr::from("a'").repr(), "\"a'\"");
        assert_eq!(PyStr::from("c'\"").repr(), "'c\\'\"'");
        assert_eq!(PyStr(vec![0x0a, 0x00, 0xe9, 0x85, 0xd800]).repr(), "'\\n\\x00é\\x85\\ud800'");
    }

    #[test]
    fn decode_errors_are_worded_as_python() {
        assert_eq!(PyStr::decode_strict(b"ab\xe2\x82").unwrap_err().lossy(), "'utf-8' codec can't decode bytes in position 2-3: unexpected end of data");
        assert_eq!(PyStr::decode_strict(b"ab\xe2\x82(").unwrap_err().lossy(), "'utf-8' codec can't decode bytes in position 2-3: invalid continuation byte");
        assert_eq!(PyStr::decode_strict(b"ab\xff").unwrap_err().lossy(), "'utf-8' codec can't decode byte 0xff in position 2: invalid start byte");
    }

    #[test]
    fn fsencode_takes_escaped_bytes_back_and_refuses_other_surrogates() {
        assert_eq!(PyStr(vec![0x78, 0xdcff]).fsencode().unwrap(), b"x\xff");
        assert_eq!(PyStr(vec![0x78, 0xdc80, 0xd800, 0x79]).fsencode().unwrap_err().lossy(),
                   "'utf-8' codec can't encode character '\\ud800' in position 2: surrogates not allowed");
        assert_eq!(PyStr(vec![0xd800, 0xd801]).fsencode().unwrap_err().lossy(),
                   "'utf-8' codec can't encode characters in position 0-1: surrogates not allowed");
        assert_eq!(PyStr::from("a\0b").fsencode().unwrap_err().lossy(), "embedded null byte");
    }

    #[test]
    fn stderr_shows_escaped_bytes_and_strict_encoding_refuses_them() {
        let s = PyStr(vec![0x6f, 0xdcff, 0xe9]);
        assert_eq!(s.err(), "o\\udcff\u{e9}");
        assert_eq!(s.repr(), "'o\\udcff\u{e9}'");
        assert_eq!(s.encode_strict().unwrap_err(), "'utf-8' codec can't encode character '\\udcff' in position 1: surrogates not allowed");
        assert_eq!(PyStr(vec![0x61, 0xdc80, 0xdc81]).encode_strict().unwrap_err(),
                   "'utf-8' codec can't encode characters in position 1-2: surrogates not allowed");
        assert_eq!(PyStr::from("r\u{e9}d").encode_strict().unwrap(), "r\u{e9}d".as_bytes());
        assert_eq!(PyStr(vec![0x2f, 0x78, 0xdcff]).path(), std::path::PathBuf::from(std::ffi::OsStr::from_bytes(b"/x\xff")));
    }

    #[test]
    fn strip_takes_unicode_whitespace() {
        assert_eq!(PyStr::from("\n a \u{85}\u{3000}").strip(), PyStr::from("a"));
        assert_eq!(PyStr::from(" \t ").strip(), PyStr::from(""));
    }
}
