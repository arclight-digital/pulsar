//! A tar stream read the way Python's tarfile reads one in stream mode
//! ("r|"), for userland-fingerprint: ustar names with their prefix, GNU long
//! names and links (L, K), pax extended and global headers (x, g) with
//! their path, linkpath and size, a directory's trailing slashes removed
//! where tarfile removes them, and the archive's end at the first header
//! that is all zeros, short, or fails its checksum (tarfile stops there
//! without complaint once a member has been read). GNU sparse files, which
//! podman export never makes, are refused.

use std::collections::HashMap;
use std::io::Read;

pub const BLOCK: usize = 512;

#[derive(Debug, Clone)]
pub struct Member {
    pub name: Vec<u8>,
    pub linkname: Vec<u8>,
    pub mode: i64,
    pub size: u64,
    pub kind: u8,
}

impl Member {
    pub fn is_dir(&self) -> bool {
        self.kind == b'5'
    }
    pub fn is_sym(&self) -> bool {
        self.kind == b'2'
    }
    /// isreg(): REGTYPE, AREGTYPE, CONTTYPE (and GNU sparse)
    pub fn is_file(&self) -> bool {
        matches!(self.kind, b'0' | 0 | b'7' | b'S')
    }
    fn supported(&self) -> bool {
        matches!(self.kind, b'0' | 0 | b'1' | b'2' | b'5' | b'6' | b'7' | b'3' | b'4' | b'L' | b'K' | b'S')
    }
}

pub struct Reader<R: Read> {
    r: R,
    /// bytes read so far
    pos: u64,
    /// where the next header starts
    next: u64,
    globals: HashMap<String, Vec<u8>>,
    started: bool,
}

/// The error tarfile raises (ReadError and the like), as text.
pub type Error = String;

fn nts(b: &[u8]) -> Vec<u8> {
    match b.iter().position(|&c| c == 0) {
        Some(p) => b[..p].to_vec(),
        None => b.to_vec(),
    }
}

/// nti(): a number field, octal text or base-256.
fn nti(b: &[u8]) -> Result<i64, ()> {
    if b[0] == 0o200 || b[0] == 0o377 {
        let mut n: i128 = 0;
        for &c in &b[1..] {
            n = (n << 8) + c as i128;
        }
        if b[0] == 0o377 {
            n -= 1i128 << (8 * (b.len() - 1));
        }
        return Ok(n as i64);
    }
    let s = nts(b);
    let s = std::str::from_utf8(&s).map_err(|_| ())?;
    let t = s.trim_matches(|c: char| crate::py::is_space(c));
    if t.is_empty() {
        return Ok(0);
    }
    let t = t.strip_prefix("0o").or_else(|| t.strip_prefix("0O")).unwrap_or(t);
    let (neg, digits) = match t.as_bytes()[0] {
        b'-' => (true, &t[1..]),
        b'+' => (false, &t[1..]),
        _ => (false, t),
    };
    let digits: String = digits.chars().filter(|&c| c != '_').collect();
    let n = i64::from_str_radix(&digits, 8).map_err(|_| ())?;
    Ok(if neg { -n } else { n })
}

fn checksum_ok(b: &[u8]) -> bool {
    let Ok(want) = nti(&b[148..156]) else { return false };
    let mut unsigned: i64 = 256;
    let mut signed: i64 = 256;
    for (i, &c) in b.iter().enumerate() {
        if (148..156).contains(&i) {
            continue;
        }
        unsigned += c as i64;
        signed += c as i8 as i64;
    }
    want == unsigned || want == signed
}

fn block_len(n: u64) -> u64 {
    n.div_ceil(BLOCK as u64) * BLOCK as u64
}

enum Head {
    Member(Member),
    End,
}

impl<R: Read> Reader<R> {
    pub fn new(r: R) -> Self {
        Reader { r, pos: 0, next: 0, globals: HashMap::new(), started: false }
    }

    /// up to n bytes (fewer only at the stream's end)
    fn read_n(&mut self, n: usize) -> Result<Vec<u8>, Error> {
        let mut buf = vec![0u8; n];
        let mut got = 0;
        while got < n {
            match self.r.read(&mut buf[got..]) {
                Ok(0) => break,
                Ok(k) => got += k,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e.to_string()),
            }
        }
        buf.truncate(got);
        self.pos += got as u64;
        Ok(buf)
    }

    fn skip_to(&mut self, at: u64) -> Result<(), Error> {
        while self.pos < at {
            let n = ((at - self.pos) as usize).min(1 << 16);
            if self.read_n(n)?.is_empty() {
                return Err("unexpected end of data".into());
            }
        }
        Ok(())
    }

    /// One header block as tarfile's _frombuf reads it; None at the end.
    fn frombuf(&mut self, dircheck: bool) -> Result<Option<(Member, Vec<u8>)>, Error> {
        let b = self.read_n(BLOCK)?;
        if b.len() != BLOCK || b.iter().all(|&c| c == 0) || !checksum_ok(&b) {
            return Ok(None);
        }
        let num = |r: std::ops::Range<usize>| nti(&b[r]).map_err(|_| "invalid header".to_string());
        let mut m = Member {
            name: nts(&b[0..100]),
            mode: num(100..108)?,
            size: num(124..136)?.max(0) as u64,
            kind: b[156],
            linkname: nts(&b[157..257]),
        };
        let prefix = nts(&b[345..500]);
        if dircheck && m.kind == 0 && m.name.ends_with(b"/") {
            m.kind = b'5';
        }
        if m.is_dir() {
            while m.name.ends_with(b"/") {
                m.name.pop();
            }
        }
        if !prefix.is_empty() && !matches!(m.kind, b'L' | b'K' | b'S') {
            let mut n = prefix;
            n.push(b'/');
            n.extend_from_slice(&m.name);
            m.name = n;
        }
        Ok(Some((m, b)))
    }

    fn apply_pax(m: &mut Member, pax: &HashMap<String, Vec<u8>>) {
        for (k, v) in pax {
            match k.as_str() {
                "GNU.sparse.name" => m.name = v.clone(),
                "path" => {
                    let mut v = v.clone();
                    while v.ends_with(b"/") {
                        v.pop();
                    }
                    m.name = v;
                }
                "linkpath" => m.linkname = v.clone(),
                "size" | "GNU.sparse.size" | "GNU.sparse.realsize" => {
                    m.size = std::str::from_utf8(v).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0)
                }
                _ => {}
            }
        }
    }

    /// _fromtarfile + _proc_member: the next member, or End.
    fn member(&mut self, dircheck: bool) -> Result<Head, Error> {
        let start = self.pos;
        let Some((mut m, _)) = self.frombuf(dircheck)? else { return Ok(Head::End) };
        match m.kind {
            b'L' | b'K' => {
                let data = self.read_n(block_len(m.size) as usize)?;
                let data = data[..data.len().min(m.size as usize)].to_vec();
                let mut next = match self.member(false)? {
                    Head::Member(n) => n,
                    Head::End => return Err("unexpected end of data".into()),
                };
                if m.kind == b'L' {
                    next.name = nts(&data);
                } else {
                    next.linkname = nts(&data);
                }
                if next.is_dir() && next.name.ends_with(b"/") {
                    next.name.pop();
                }
                Ok(Head::Member(next))
            }
            b'S' => Err("GNU sparse files are not read here".into()),
            b'x' | b'g' | b'X' => {
                let data = self.read_n(block_len(m.size) as usize)?;
                let data = &data[..data.len().min(m.size as usize)];
                let mut pax = if m.kind == b'g' { HashMap::new() } else { self.globals.clone() };
                let mut pos = 0;
                while pos < data.len() && data[pos] != 0 {
                    let sp = data[pos..].iter().position(|&c| c == b' ').ok_or("invalid header")?;
                    let len: usize = std::str::from_utf8(&data[pos..pos + sp])
                        .ok()
                        .and_then(|s| s.parse().ok())
                        .ok_or("invalid header")?;
                    if len < 5 || pos + len > data.len() || data[pos + len - 1] != b'\n' {
                        return Err("invalid header".into());
                    }
                    let kv = &data[pos + sp + 1..pos + len - 1];
                    let eq = kv.iter().position(|&c| c == b'=').ok_or("invalid header")?;
                    if eq == 0 {
                        return Err("invalid header".into());
                    }
                    pax.insert(String::from_utf8_lossy(&kv[..eq]).into_owned(), kv[eq + 1..].to_vec());
                    pos += len;
                }
                if m.kind == b'g' {
                    for (k, v) in pax.drain() {
                        self.globals.insert(k, v);
                    }
                    pax = self.globals.clone();
                }
                let mut next = match self.member(false)? {
                    Head::Member(n) => n,
                    Head::End => return Err("unexpected end of data".into()),
                };
                if m.kind != b'g' {
                    Self::apply_pax(&mut next, &pax);
                    if pax.contains_key("size") {
                        // the next header is after this member's data, at its new size
                        let data_at = self.pos;
                        let skip = if next.is_file() || !next.supported() { block_len(next.size) } else { 0 };
                        self.next = data_at + skip;
                    }
                }
                let _ = start;
                Ok(Head::Member(next))
            }
            _ => {
                // _proc_builtin
                let data_at = self.pos;
                self.next = data_at + if m.is_file() || !m.supported() { block_len(m.size) } else { 0 };
                let globals = self.globals.clone();
                Self::apply_pax(&mut m, &globals);
                if m.is_dir() {
                    while m.name.ends_with(b"/") {
                        m.name.pop();
                    }
                }
                Ok(Head::Member(m))
            }
        }
    }

    /// The next member and, for a regular file, its content (read whole,
    /// as extractfile().read() in chunks gives it); None at the end.
    pub fn next(&mut self) -> Result<Option<(Member, Option<Vec<u8>>)>, Error> {
        if self.started {
            self.skip_to(self.next)?;
        }
        self.started = true;
        match self.member(true)? {
            Head::End => Ok(None),
            Head::Member(m) => {
                let data_at = self.pos;
                let content = if m.is_file() {
                    let d = self.read_n(m.size as usize)?;
                    if (d.len() as u64) < m.size {
                        return Err("unexpected end of data".into());
                    }
                    Some(d)
                } else {
                    None
                };
                let _ = data_at;
                Ok(Some((m, content)))
            }
        }
    }
}

#[cfg(test)]
pub mod tests {
    /// One ustar header block for `name` of `kind`, with `size` and `mode`.
    pub fn header(name: &[u8], kind: u8, size: u64, mode: u32, link: &[u8], prefix: &[u8]) -> Vec<u8> {
        let mut b = vec![0u8; 512];
        b[..name.len()].copy_from_slice(name);
        let oct = |n: u64, w: usize| format!("{:0w$o}\0", n, w = w - 1).into_bytes();
        b[100..108].copy_from_slice(&oct(mode as u64, 8));
        b[108..116].copy_from_slice(&oct(0, 8));
        b[116..124].copy_from_slice(&oct(0, 8));
        b[124..136].copy_from_slice(&oct(size, 12));
        b[136..148].copy_from_slice(&oct(0, 12));
        b[156] = kind;
        b[157..157 + link.len()].copy_from_slice(link);
        b[257..263].copy_from_slice(b"ustar\0");
        b[263..265].copy_from_slice(b"00");
        b[345..345 + prefix.len()].copy_from_slice(prefix);
        for i in 148..156 {
            b[i] = b' ';
        }
        let sum: u64 = b.iter().map(|&c| c as u64).sum();
        b[148..156].copy_from_slice(format!("{sum:06o}\0 ").as_bytes());
        b
    }

    pub fn pad(mut d: Vec<u8>) -> Vec<u8> {
        let n = d.len().div_ceil(512) * 512;
        d.resize(n, 0);
        d
    }

    #[test]
    fn reads_what_tarfile_reads() {
        let mut t = Vec::new();
        t.extend(header(b"./", b'5', 0, 0o755, b"", b""));
        t.extend(header(b"usr/bin/", 0, 0, 0o755, b"", b""));
        t.extend(header(b"tool", b'0', 3, 0o755, b"", b"usr/bin"));
        t.extend(pad(b"abc".to_vec()));
        t.extend(header(b"usr/bin/link", b'2', 0, 0o777, b"tool", b""));
        // a pax path and size for the next member
        let rec = |k: &str, v: &str| {
            let body = format!(" {k}={v}\n");
            let mut n = body.len() + 1;
            while n.to_string().len() + body.len() != n {
                n = body.len() + n.to_string().len();
            }
            format!("{n}{body}")
        };
        let pax = format!("{}{}", rec("path", "usr/share/a-very-long-name/"), rec("size", "2"));
        t.extend(header(b"PaxHeader", b'x', pax.len() as u64, 0o644, b"", b""));
        t.extend(pad(pax.into_bytes()));
        t.extend(header(b"short", b'0', 0, 0o644, b"", b""));
        t.extend(pad(b"hi".to_vec()));
        t.extend(header(b"././@LongLink", b'L', 8, 0o644, b"", b""));
        t.extend(pad(b"etc/x/y\0".to_vec()));
        t.extend(header(b"trunc", b'5', 0, 0o755, b"", b""));
        t.extend(vec![0u8; 1024]);
        let mut r = super::Reader::new(&t[..]);
        let mut got = Vec::new();
        while let Some((m, c)) = r.next().unwrap() {
            got.push((String::from_utf8(m.name).unwrap(), m.kind, c, String::from_utf8(m.linkname).unwrap()));
        }
        assert_eq!(got[0].0, ".");
        assert_eq!(got[1].0, "usr/bin");
        assert_eq!(got[1].1, b'5');
        assert_eq!(got[2].0, "usr/bin/tool");
        assert_eq!(got[2].2.as_deref(), Some(&b"abc"[..]));
        assert_eq!(got[3].3, "tool");
        assert_eq!(got[4].0, "usr/share/a-very-long-name");
        assert_eq!(got[4].2.as_deref(), Some(&b"hi"[..]));
        // the long name is taken as written: one trailing slash would go
        assert_eq!(got[5].0, "etc/x/y");
        assert_eq!(got.len(), 6);
    }
}
