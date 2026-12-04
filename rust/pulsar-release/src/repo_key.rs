//! repo-key <url> <fingerprint> <name>: a third-party repository's signing
//! key for the image build, fetched and pinned.
//!
//! The key at <url> must be exactly one primary key, and that key's
//! fingerprint must be <fingerprint>: a bundle with another key beside the
//! right one passes an "is the right key in the rpmdb" check, and rpm imports
//! every key in it. Then it goes in as /etc/pki/rpm-gpg/RPM-GPG-KEY-<name>
//! (REPO_KEY_DIR overrides the folder), is imported, and the path is
//! printed, for the repo file's gpgkey=file://... . A gpgkey= URL instead
//! would let dnf fetch and trust whatever key the server hands over later,
//! with no check at all.
//!
//! Exits 2 when the key can't be fetched (worth another try), 1 when it is
//! the wrong key (not worth one: that is the server's answer). curl, gpg,
//! sleep and rpm are run as the script ran them; awk's reading of gpg's
//! colon listing, tr, grep -c, mkdir -p and install are done here. (Port of
//! scripts/repo-key.sh.)

use crate::sh::{self, Cmd, Exit, R};
use crate::tools;
use std::path::PathBuf;

const USAGE: &str = "usage: repo-key.sh <url> <fingerprint> <name>";

/// `${N:?usage...}` at the original's line.
fn arg(args: &[String], n: usize, line: u32) -> R<String> {
    match args.get(n - 1).filter(|a| !a.is_empty()) {
        Some(a) => Ok(a.clone()),
        None => Err(sh::param_unset(line, &n.to_string(), USAGE)),
    }
}

/// How bash's `$((attempt * ${REPO_KEY_RETRY_S:-15}))` went wrong.
#[derive(Debug, PartialEq)]
enum ArithErr {
    /// a syntax error, a bad number or a division by 0: bash's message, and
    /// the command it was in (the whole retry loop) is abandoned
    Abort(String),
    /// a name with no value, under set -u: bash's message, and the script
    /// ends with status 1
    Unbound(String),
}

/// bash's arithmetic, the part a value of REPO_KEY_RETRY_S can reach:
/// integers (decimal, 0-led octal, 0x hex, BASE#digits), names (a
/// variable's value is itself evaluated), + - * / % and unary signs,
/// parentheses, with bash's 64-bit wrapping and its error messages.
struct Arith<'a> {
    text: &'a str,
    b: &'a [u8],
    i: usize,
    depth: u32,
    vars: &'a dyn Fn(&str) -> Option<String>,
}

impl<'a> Arith<'a> {
    fn eval(text: &str, vars: &dyn Fn(&str) -> Option<String>, depth: u32) -> Result<i64, ArithErr> {
        let mut a = Arith { text, b: text.as_bytes(), i: 0, depth, vars };
        a.skip();
        if a.i == a.b.len() {
            return Ok(0);
        }
        let v = a.sum()?;
        a.skip();
        if a.i < a.b.len() {
            let what = if Arith::operand_char(a.b[a.i]) {
                "arithmetic syntax error in expression"
            } else {
                "arithmetic syntax error: invalid arithmetic operator"
            };
            return Err(a.fail(what));
        }
        Ok(v)
    }

    fn operand_char(c: u8) -> bool {
        c.is_ascii_alphanumeric() || c == b'_'
    }

    fn fail(&self, what: &str) -> ArithErr {
        ArithErr::Abort(format!("{}: {what} (error token is \"{}\")", self.text, &self.text[self.i..]))
    }

    fn skip(&mut self) {
        while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b'\t' | b'\n') {
            self.i += 1;
        }
    }

    fn sum(&mut self) -> Result<i64, ArithErr> {
        let mut v = self.product()?;
        loop {
            self.skip();
            match self.b.get(self.i) {
                Some(b'+') => {
                    self.i += 1;
                    v = v.wrapping_add(self.product()?);
                }
                Some(b'-') => {
                    self.i += 1;
                    v = v.wrapping_sub(self.product()?);
                }
                _ => return Ok(v),
            }
        }
    }

    fn product(&mut self) -> Result<i64, ArithErr> {
        let mut v = self.unary()?;
        loop {
            self.skip();
            let op = match self.b.get(self.i) {
                Some(&c @ (b'*' | b'/' | b'%')) => c,
                _ => return Ok(v),
            };
            self.i += 1;
            let from = self.i;
            let r = self.unary()?;
            v = match op {
                b'*' => v.wrapping_mul(r),
                _ if r == 0 => {
                    let tok = self.text[from..].trim_start();
                    return Err(ArithErr::Abort(format!("{}: division by 0 (error token is \"{tok}\")", self.text)));
                }
                b'/' => v.wrapping_div(r),
                _ => v.wrapping_rem(r),
            };
        }
    }

    fn unary(&mut self) -> Result<i64, ArithErr> {
        self.skip();
        match self.b.get(self.i) {
            Some(b'-') => {
                self.i += 1;
                Ok(self.unary()?.wrapping_neg())
            }
            Some(b'+') => {
                self.i += 1;
                self.unary()
            }
            _ => self.primary(),
        }
    }

    fn primary(&mut self) -> Result<i64, ArithErr> {
        self.skip();
        let Some(&c) = self.b.get(self.i) else {
            return Err(self.fail("arithmetic syntax error: operand expected"));
        };
        if c == b'(' {
            self.i += 1;
            let v = self.sum()?;
            self.skip();
            if self.b.get(self.i) != Some(&b')') {
                return Err(self.fail("arithmetic syntax error: `)' expected"));
            }
            self.i += 1;
            return Ok(v);
        }
        if c.is_ascii_digit() {
            let start = self.i;
            while self.i < self.b.len() && (Arith::operand_char(self.b[self.i]) || matches!(self.b[self.i], b'#' | b'@')) {
                self.i += 1;
            }
            let tok = &self.text[start..self.i];
            return number(tok)
                .ok_or_else(|| ArithErr::Abort(format!("{}: value too great for base (error token is \"{tok}\")", self.text)));
        }
        if c.is_ascii_alphabetic() || c == b'_' {
            let start = self.i;
            while self.i < self.b.len() && Arith::operand_char(self.b[self.i]) {
                self.i += 1;
            }
            let name = &self.text[start..self.i];
            return match (self.vars)(name) {
                None => Err(ArithErr::Unbound(format!("{name}: unbound variable"))),
                Some(v) if self.depth >= 1024 => {
                    Err(ArithErr::Abort(format!("{v}: expression recursion level exceeded (error token is \"{v}\")")))
                }
                Some(v) => Arith::eval(&v, self.vars, self.depth + 1),
            };
        }
        Err(self.fail("arithmetic syntax error: operand expected"))
    }
}

/// One integer constant as bash reads it; None for a digit its base lacks.
fn number(tok: &str) -> Option<i64> {
    let (base, digits): (u32, &str) = if let Some((b, d)) = tok.split_once('#') {
        (b.parse().ok().filter(|b| (2..=64).contains(b))?, d)
    } else if let Some(h) = tok.strip_prefix("0x").or_else(|| tok.strip_prefix("0X")) {
        (16, h)
    } else if tok.len() > 1 && tok.starts_with('0') {
        (8, &tok[1..])
    } else {
        (10, tok)
    };
    let mut v: i64 = 0;
    for c in digits.bytes() {
        let d = match c {
            b'0'..=b'9' => u32::from(c - b'0'),
            b'a'..=b'z' => u32::from(c - b'a') + 10,
            b'A'..=b'Z' if base <= 36 => u32::from(c - b'A') + 10,
            b'A'..=b'Z' => u32::from(c - b'A') + 36,
            b'@' => 62,
            b'_' => 63,
            _ => return None,
        };
        if d >= base {
            return None;
        }
        v = v.wrapping_mul(i64::from(base)).wrapping_add(i64::from(d));
    }
    Some(v)
}

/// `$((attempt * ${REPO_KEY_RETRY_S:-15}))` for this attempt.
fn delay(attempt: i64, per: &str) -> Result<i64, ArithErr> {
    let vars = move |n: &str| if n == "attempt" { Some(attempt.to_string()) } else { std::env::var(n).ok() };
    Arith::eval(&format!("attempt * {per}"), &vars, 0)
}

fn primaries(colons: &str) -> String {
    let mut out = Vec::new();
    let mut want_fpr = false;
    // the here-string's lines: the text and the newline it adds
    let text = format!("{colons}\n");
    for l in text.strip_suffix('\n').unwrap_or(&text).split('\n') {
        let f: Vec<&str> = l.split(':').collect();
        match f[0] {
            "pub" => {
                want_fpr = true;
                continue;
            }
            "fpr" if want_fpr => {
                out.push(f.get(9).copied().unwrap_or("").to_ascii_uppercase());
                want_fpr = false;
            }
            "sub" => want_fpr = false,
            _ => {}
        }
    }
    sh::subst(out.iter().map(|l| format!("{l}\n")).collect::<String>().as_bytes())
}

pub fn main(args: &[String]) -> R {
    let url = arg(args, 1, 18)?;
    let want = arg(args, 2, 19)?;
    let name = arg(args, 3, 20)?;
    if !name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-')) {
        sh::eecho("repo-key: a name is letters, digits, . _ and -")?;
        return Err(Exit(1));
    }
    let want = sh::subst(want.to_ascii_uppercase().as_bytes());
    let dir = sh::var_or("REPO_KEY_DIR", "/etc/pki/rpm-gpg");
    let dest = PathBuf::from(format!("{dir}/RPM-GPG-KEY-{name}"));

    let tmp = tools::mktemp(false)?;
    // gpg's own home, a fresh one: in an image build /root is a link to
    // /var/roothome, which isn't there, and gpg can't make ~/.gnupg
    let gnupghome = tools::mktemp(true)?;
    sh::export("GNUPGHOME", &gnupghome.to_string_lossy());
    sh::trap_rm_file(Some(&tmp), 1);
    sh::trap_rm_dir(Some(&gnupghome), 1);

    let mut fetched = false;
    for attempt in 1..=3i64 {
        let ok = Cmd::new("curl", 35).args(["-fsSL", "--retry", "2", "-o"]).arg(&tmp).arg(&url).status() == 0;
        if ok {
            fetched = true;
            break;
        }
        sh::eecho(&format!("repo-key: attempt {attempt} to fetch {url} failed"))?;
        if attempt < 3 {
            match delay(attempt, &sh::var_or("REPO_KEY_RETRY_S", "15")) {
                Ok(s) => Cmd::new("sleep", 37).arg(s.to_string()).run()?,
                // bash abandons the loop and goes on to its next command
                Err(ArithErr::Abort(m)) => {
                    sh::err(&sh::bash_msg(37, &m))?;
                    break;
                }
                Err(ArithErr::Unbound(m)) => {
                    sh::err(&sh::bash_msg(37, &m))?;
                    return Err(Exit(1));
                }
            }
        }
    }
    if !fetched {
        sh::eecho(&format!("FATAL: could not fetch the {name} key from {url}"))?;
        return Err(Exit(2));
    }

    let (st, colons) = Cmd::new("gpg", 43)
        .args(["--batch", "--show-keys", "--with-colons"])
        .arg(&tmp)
        .stderr(sh::Io::Null)
        .output();
    if st != 0 {
        sh::eecho(&format!("FATAL: {url} is not an OpenPGP key"))?;
        return Err(Exit(1));
    }
    let primaries = primaries(&colons);
    let count = format!("{primaries}\n").split_terminator('\n').filter(|l| !l.is_empty()).count();
    if count != 1 || primaries != want {
        sh::eecho(&format!("FATAL: the {name} key at {url} is not just {want}; it holds:"))?;
        let shown = if primaries.is_empty() { "(no primary key)" } else { &primaries };
        sh::err(&format!("  {shown}\n"))?;
        return Err(Exit(1));
    }

    sh::mkdir_p(std::path::Path::new(&dir))?;
    tools::install(&tmp, &dest, 0o644, false)?;
    Cmd::new("rpm", 57).arg("--import").arg(&dest).run()?;
    sh::out_at(58, "printf", format!("{}\n", dest.display()).as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn primary_fingerprints() {
        let l = "pub:-:255:22:AAA:1:::-:::scESC:::::ed25519:::0:\nfpr:::::::::abcd1234:\nsub:-:255:18:BBB:1::::::e:::::cv25519::\nfpr:::::::::ffff0000:\n";
        assert_eq!(primaries(l.trim_end()), "ABCD1234");
        let two = format!("{l}{l}");
        assert_eq!(primaries(two.trim_end()), "ABCD1234\nABCD1234");
        assert_eq!(primaries(""), "");
    }

    /// Each answer is bash 5.3's for the same REPO_KEY_RETRY_S (the
    /// variable named holding /tmp/h, the lower-case names unset), on the
    /// script's own line.
    #[test]
    fn delays_and_bash_s_arithmetic_errors() {
        std::env::set_var("PULSAR_TEST_HOMEISH", "/tmp/h");
        let ok = |v: &str, want: i64| assert_eq!(delay(2, v), Ok(want), "{v}");
        ok("15", 30);
        ok("010", 16);
        ok(" 0x10 ", 32);
        ok("2+1", 5);
        ok("-3", -6);
        ok("10#5", 10);
        ok("0x", 0);
        ok("9999999999999999999999", 3729424098846048254);
        let abort = |v: &str, m: &str| assert_eq!(delay(1, v), Err(ArithErr::Abort(m.into())), "{v}");
        abort("08", "attempt * 08: value too great for base (error token is \"08\")");
        abort("1x", "attempt * 1x: value too great for base (error token is \"1x\")");
        abort("1.5", "attempt * 1.5: arithmetic syntax error: invalid arithmetic operator (error token is \".5\")");
        abort("/x", "attempt * /x: arithmetic syntax error: operand expected (error token is \"/x\")");
        abort("1 2", "attempt * 1 2: arithmetic syntax error in expression (error token is \"2\")");
        abort("PULSAR_TEST_HOMEISH", "/tmp/h: arithmetic syntax error: operand expected (error token is \"/tmp/h\")");
        assert_eq!(delay(1, "pulsar_unset_x"), Err(ArithErr::Unbound("pulsar_unset_x: unbound variable".into())));
        assert_eq!(delay(1, "a b"), Err(ArithErr::Unbound("a: unbound variable".into())));
    }
}
