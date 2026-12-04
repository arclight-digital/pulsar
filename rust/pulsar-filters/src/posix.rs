//! POSIX regular expressions (basic and extended, with GNU's and awk's
//! escapes), written out as the regex crate's syntax.

use regex::bytes::{Regex, RegexBuilder};

#[derive(Clone, Copy, PartialEq)]
pub enum Syntax {
    /// grep's and sed's default
    Basic,
    /// grep -E, sed -E
    Extended,
    /// awk: extended, and a backslash escapes inside a bracket too
    Awk,
}

/// Which escapes mean a character (`\n`, `\t`, `\x1b`): sed and awk have
/// them, grep doesn't.
#[derive(Clone, Copy, PartialEq)]
pub enum Escapes {
    None,
    Gnu,
}

/// Whether the environment's locale is a UTF-8 one (LC_ALL, else LC_CTYPE,
/// else LANG), which is what makes the real tools take a character for
/// `.`, a bracket's member or a length; in the C locale it is a byte.
pub fn utf8() -> bool {
    for k in ["LC_ALL", "LC_CTYPE", "LANG"] {
        match std::env::var_os(k) {
            Some(v) if !v.is_empty() => {
                let v = v.to_string_lossy().to_ascii_lowercase();
                return v.contains("utf-8") || v.contains("utf8");
            }
            _ => {}
        }
    }
    false
}

pub fn compile(pat: &[u8], syn: Syntax, esc: Escapes, icase: bool) -> Result<Regex, String> {
    let s = translate(pat, syn, esc)?;
    RegexBuilder::new(&s)
        .case_insensitive(icase)
        .dot_matches_new_line(true)
        .unicode(utf8())
        .build()
        .map_err(|e| format!("regex {:?}: {e}", String::from_utf8_lossy(pat)))
}

/// Whether a pattern has an alternation: POSIX takes the longest of the
/// alternatives and the regex crate the first, which only shows where the
/// matched text is used (a substitution), not in match or no match.
pub fn alternates(pat: &[u8], syn: Syntax) -> bool {
    let mut i = 0;
    let mut in_br = false;
    while i < pat.len() {
        let c = pat[i];
        if in_br {
            if c == b']' {
                in_br = false;
            }
        } else if c == b'\\' {
            if syn == Syntax::Basic && pat.get(i + 1) == Some(&b'|') {
                return true;
            }
            i += 1;
        } else if c == b'[' {
            in_br = true;
            if pat.get(i + 1) == Some(&b'^') {
                i += 1;
            }
            if pat.get(i + 1) == Some(&b']') {
                i += 1;
            }
        } else if c == b'|' && syn != Syntax::Basic {
            return true;
        }
        i += 1;
    }
    false
}

fn lit(out: &mut String, c: char) {
    if c as u32 >= 0x80 && !utf8() {
        // a byte of the pattern, in the C locale
        out.push_str(&format!("\\x{:02X}", c as u32));
        return;
    }
    let mut b = [0u8; 4];
    out.push_str(&regex::escape(c.encode_utf8(&mut b)));
}

fn hex(c: char) -> Option<u32> {
    c.to_digit(16)
}

/// One escaped character's meaning, where `\c` names a character: its
/// value and how many characters after the backslash it took.
fn char_escape(p: &[char], i: usize, awk: bool) -> Option<(char, usize)> {
    Some(match p.get(i)? {
        'n' => ('\n', 1),
        't' => ('\t', 1),
        'r' => ('\r', 1),
        'f' => ('\x0c', 1),
        'v' => ('\x0b', 1),
        'a' => ('\x07', 1),
        'x' => {
            let mut v = 0;
            let mut n = 0;
            while n < 2 {
                match p.get(i + 1 + n).and_then(|c| hex(*c)) {
                    Some(d) => v = v * 16 + d,
                    None => break,
                }
                n += 1;
            }
            if n == 0 {
                return None;
            }
            (char::from_u32(v)?, 1 + n)
        }
        c @ '0'..='7' if awk => {
            let mut v = c.to_digit(8)?;
            let mut n = 1;
            while n < 3 {
                match p.get(i + n).and_then(|c| c.to_digit(8)) {
                    Some(d) => v = v * 8 + d,
                    None => break,
                }
                n += 1;
            }
            (char::from_u32(v)?, n)
        }
        _ => return None,
    })
}

pub fn translate(pat: &[u8], syn: Syntax, esc: Escapes) -> Result<String, String> {
    // characters in a UTF-8 locale, bytes in the C one
    let p: Vec<char> = if utf8() { String::from_utf8_lossy(pat).chars().collect() } else { pat.iter().map(|b| *b as char).collect() };
    let basic = syn == Syntax::Basic;
    let gnu = esc == Escapes::Gnu;
    let awk = syn == Syntax::Awk;
    let mut out = String::new();
    let mut i = 0;
    // whether the next character opens an expression (BRE: `*` and `^` there are their plain selves or anchors)
    let mut start = true;
    while i < p.len() {
        let c = p[i];
        i += 1;
        let was_start = start;
        start = false;
        match c {
            '\\' => {
                let Some(&n) = p.get(i) else {
                    return Err("trailing backslash".into());
                };
                if basic && matches!(n, '(' | ')' | '{' | '}' | '|' | '+' | '?') {
                    i += 1;
                    match n {
                        '{' => {
                            let end = p[i..].iter().position(|&x| x == '\\').ok_or("unmatched \\{")?;
                            out.push('{');
                            out.extend(&p[i..i + end]);
                            out.push('}');
                            i += end + 2;
                        }
                        '}' => return Err("unmatched \\}".into()),
                        '(' | '|' => {
                            out.push(n);
                            start = true;
                        }
                        _ => out.push(n),
                    }
                    continue;
                }
                if gnu || awk {
                    if let Some((ch, used)) = char_escape(&p, i, awk) {
                        i += used;
                        lit(&mut out, ch);
                        continue;
                    }
                }
                i += 1;
                match n {
                    '<' | '>' | 'b' | 'B' | 'w' | 'W' | 's' | 'S' if !awk || matches!(n, '<' | '>' | 'B' | 'w' | 'W' | 's' | 'S') => {
                        out.push('\\');
                        out.push(n);
                    }
                    'y' if awk => out.push_str("\\b"),
                    '`' => out.push_str("\\A"),
                    '\'' => out.push_str("\\z"),
                    '1'..='9' => return Err("a back-reference in a pattern".into()),
                    _ => lit(&mut out, n),
                }
            }
            '[' => {
                out.push('[');
                if p.get(i) == Some(&'^') {
                    out.push('^');
                    i += 1;
                }
                let mut first = true;
                loop {
                    let Some(&b) = p.get(i) else {
                        return Err("unmatched [".into());
                    };
                    i += 1;
                    if b == ']' && !first {
                        break;
                    }
                    first = false;
                    if b == '[' && matches!(p.get(i), Some(':')) {
                        let end = p[i + 1..].iter().position(|&x| x == ':').ok_or("unmatched [:")?;
                        if p.get(i + 1 + end + 1) != Some(&']') {
                            return Err("unmatched [:".into());
                        }
                        out.push_str("[:");
                        out.extend(&p[i + 1..i + 1 + end]);
                        out.push_str(":]");
                        i += end + 3;
                        continue;
                    }
                    if b == '[' && matches!(p.get(i), Some('.' | '=')) {
                        return Err("a collating element in a bracket".into());
                    }
                    let mut ch = b;
                    if b == '\\' && (gnu || awk) {
                        if let Some((e, used)) = char_escape(&p, i, awk) {
                            ch = e;
                            i += used;
                        } else if awk {
                            if let Some(&n) = p.get(i) {
                                ch = n;
                                i += 1;
                            }
                        }
                    }
                    // a range's dash: between two members, not before the closing bracket
                    if ch == '-' && b == '-' && !out.ends_with('[') && !out.ends_with("[^") && p.get(i) != Some(&']') {
                        out.push('-');
                        continue;
                    }
                    if matches!(ch, '[' | ']' | '\\' | '^' | '-' | '&' | '~') {
                        out.push('\\');
                    }
                    if ch as u32 >= 0x80 && !utf8() {
                        out.push_str(&format!("\\x{:02X}", ch as u32));
                    } else {
                        out.push(ch);
                    }
                }
                out.push(']');
            }
            '*' if basic && was_start => lit(&mut out, '*'),
            '^' if basic && !was_start => lit(&mut out, '^'),
            '^' => {
                out.push('^');
                start = basic;
            }
            '$' if basic => {
                // an anchor only at the end, or before \) or \|
                let rest = &p[i..];
                if rest.is_empty() || (rest.len() >= 2 && rest[0] == '\\' && matches!(rest[1], ')' | '|')) {
                    out.push('$');
                } else {
                    lit(&mut out, '$');
                }
            }
            '(' | ')' | '|' | '+' | '?' | '{' | '}' if basic => lit(&mut out, c),
            '{' => {
                // an interval, or a brace
                let end = p[i..].iter().position(|&x| x == '}');
                let ok = end.is_some_and(|e| {
                    let body: String = p[i..i + e].iter().collect();
                    let mut parts = body.splitn(2, ',');
                    let a = parts.next().unwrap_or("");
                    let b = parts.next();
                    !a.is_empty() && a.chars().all(|c| c.is_ascii_digit()) && b.is_none_or(|b| b.chars().all(|c| c.is_ascii_digit()))
                });
                if ok {
                    out.push('{');
                } else {
                    lit(&mut out, '{');
                }
            }
            '}' => {
                // closes an interval this wrote, else a brace
                let open = out.rfind('{');
                let closes = open.is_some_and(|o| !out[..o].ends_with('\\') && out[o + 1..].chars().all(|c| c.is_ascii_digit() || c == ','));
                if closes {
                    out.push('}');
                } else {
                    lit(&mut out, '}');
                }
            }
            '(' | '|' => {
                out.push(c);
                start = true;
            }
            ')' | '*' | '+' | '?' | '.' | '$' => out.push(c),
            _ => lit(&mut out, c),
        }
    }
    Ok(out)
}

/// Whether a pattern's alternations can't tell POSIX's longest match from
/// the first: every alternative plain text, none the start of another.
pub fn alternation_is_plain(pat: &[u8], syn: Syntax) -> bool {
    let basic = syn == Syntax::Basic;
    let (open, close, bar): (&[u8], &[u8], &[u8]) = if basic { (b"\\(", b"\\)", b"\\|") } else { (b"(", b")", b"|") };
    let plain = |t: &[u8]| t.iter().all(|c| c.is_ascii_alphanumeric() || matches!(c, b' ' | b'-' | b'_'));
    let ok = |alts: &[Vec<u8>]| alts.iter().all(|a| plain(a)) && !alts.iter().enumerate().any(|(i, a)| alts.iter().enumerate().any(|(j, b)| i != j && b.starts_with(a)));
    // each group that has a bar: its text between the brackets, split at the bars
    let mut stack: Vec<Vec<Vec<u8>>> = vec![vec![Vec::new()]];
    let mut i = 0;
    while i < pat.len() {
        if pat[i..].starts_with(open) {
            stack.push(vec![Vec::new()]);
            i += open.len();
        } else if pat[i..].starts_with(close) {
            let Some(g) = stack.pop() else { return false };
            if stack.is_empty() || (g.len() > 1 && !ok(&g)) {
                return false;
            }
            i += close.len();
        } else if pat[i..].starts_with(bar) {
            if stack.len() == 1 {
                // an alternation of the whole pattern: anchors and all, not plain text
                return false;
            }
            stack.last_mut().unwrap().push(Vec::new());
            i += bar.len();
        } else {
            stack.last_mut().unwrap().last_mut().unwrap().push(pat[i]);
            i += 1;
        }
    }
    stack.len() == 1
}

/// Whether where a match of this pattern ends could differ between POSIX
/// (the longest from the leftmost start) and the regex crate (the first
/// alternative, the greedy choice): an alternation that isn't between
/// plain words, or a group that repeats or may be absent. A caller that
/// uses the match's extent, not just whether there is one, refuses these.
pub fn extent_differs(pat: &[u8], syn: Syntax) -> bool {
    if alternates(pat, syn) && !alternation_is_plain(pat, syn) {
        return true;
    }
    let basic = syn == Syntax::Basic;
    let close: &[u8] = if basic { b"\\)" } else { b")" };
    let mut i = 0;
    let mut in_br = false;
    while i < pat.len() {
        if in_br {
            if pat[i] == b']' {
                in_br = false;
            }
            i += 1;
        } else if pat[i..].starts_with(close) {
            i += close.len();
            let quantified = match pat.get(i) {
                Some(b'*') | Some(b'{') => true,
                Some(b'?' | b'+') => !basic,
                Some(b'\\') => basic && matches!(pat.get(i + 1), Some(b'?' | b'+' | b'{')),
                _ => false,
            };
            if quantified {
                // anchored at the line's end right after, there is one place to stop
                let rest = &pat[i..];
                let after = match rest.iter().position(|c| *c == b'}') {
                    Some(k) if rest[0] == b'{' || rest.get(1) == Some(&b'{') => &rest[k + 1..],
                    _ if rest[0] == b'\\' => &rest[2..],
                    _ => &rest[1..],
                };
                if after != b"$" {
                    return true;
                }
            }
        } else if pat[i] == b'\\' {
            i += 2;
        } else if pat[i] == b'[' {
            in_br = true;
            i += 1;
            if pat.get(i) == Some(&b'^') {
                i += 1;
            }
            if pat.get(i) == Some(&b']') {
                i += 1;
            }
        } else {
            i += 1;
        }
    }
    false
}
