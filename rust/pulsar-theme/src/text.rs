//! Python's str methods where the engine's results depend on them:
//! strip() and \s take Python's whitespace (U+001C..U+001F included),
//! splitlines() breaks at \v, \f, U+001C..U+001E, U+0085, U+2028 and
//! U+2029 as well as \n and \r, and the user's own files are held as code
//! points (PyStr) so a byte that is not UTF-8 survives as the original's
//! surrogateescape kept it. Also the edits the engine makes in those files:
//! a managed CSS block, `key = value` confs, GLib keyfiles and JSON.

use crate::json::{self, ObjExt, Value};
use crate::pystr::PyStr;
use crate::unicode;

pub fn is_space(c: char) -> bool {
    unicode::is_space(c as u32)
}

/// str.strip()
pub fn py_strip(s: &str) -> &str {
    s.trim_matches(is_space)
}

/// str.rstrip()
pub fn py_rstrip(s: &str) -> &str {
    s.trim_end_matches(is_space)
}

/// The whitespace class of Python's re (\s), for the regex crate.
pub const PY_SPACE: &str = r"[\t\n\x0B\x0C\r\x1C-\x1F \x{85}\x{A0}\x{1680}\x{2000}-\x{200A}\x{2028}\x{2029}\x{202F}\x{205F}\x{3000}]";

fn sp(c: u32) -> bool {
    unicode::is_space(c)
}

fn u(s: &str) -> Vec<u32> {
    s.chars().map(|c| c as u32).collect()
}

pub fn find(hay: &[u32], needle: &[u32], from: usize) -> Option<usize> {
    if needle.is_empty() {
        return Some(from.min(hay.len()));
    }
    if hay.len() < needle.len() {
        return None;
    }
    (from..=hay.len() - needle.len()).find(|&i| hay[i..i + needle.len()] == *needle)
}

pub fn contains(hay: &[u32], needle: &str) -> bool {
    find(hay, &u(needle), 0).is_some()
}

pub fn strip(v: &[u32]) -> &[u32] {
    let start = v.iter().position(|&c| !sp(c)).unwrap_or(v.len());
    let end = v.iter().rposition(|&c| !sp(c)).map_or(start, |i| i + 1);
    &v[start..end]
}

pub fn rstrip(v: &[u32]) -> &[u32] {
    let end = v.iter().rposition(|&c| !sp(c)).map_or(0, |i| i + 1);
    &v[..end]
}

fn is_line_break(c: u32) -> bool {
    matches!(c, 0x0a | 0x0b | 0x0c | 0x0d | 0x1c | 0x1d | 0x1e | 0x85 | 0x2028 | 0x2029)
}

/// str.splitlines()
pub fn splitlines(v: &[u32]) -> Vec<Vec<u32>> {
    let mut out = Vec::new();
    let mut i = 0;
    let mut start = 0;
    while i < v.len() {
        if is_line_break(v[i]) {
            out.push(v[start..i].to_vec());
            if v[i] == 0x0d && v.get(i + 1) == Some(&0x0a) {
                i += 1;
            }
            i += 1;
            start = i;
        } else {
            i += 1;
        }
    }
    if start < v.len() {
        out.push(v[start..].to_vec());
    }
    out
}

/// "\n".join(lines)
pub fn join_lines(lines: &[Vec<u32>]) -> Vec<u32> {
    let mut out = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        if i > 0 {
            out.push(0x0a);
        }
        out.extend_from_slice(l);
    }
    out
}

/// s.split(sep, 1)
fn split_once(v: &[u32], sep: u32) -> (&[u32], Option<&[u32]>) {
    match v.iter().position(|&c| c == sep) {
        Some(i) => (&v[..i], Some(&v[i + 1..])),
        None => (v, None),
    }
}

/// re.match(r"^\[(.*)\]\s*$", line): the group name of a header line
fn kf_header(line: &[u32]) -> Option<&[u32]> {
    if line.first() != Some(&(b'[' as u32)) || line.contains(&0x0a) {
        return None;
    }
    let body = rstrip(line);
    if body.len() >= 2 && *body.last().unwrap() == b']' as u32 {
        return Some(&body[1..body.len() - 1]);
    }
    None
}

/// The managed block's fences in gtk.css.
pub const MARK_BEGIN: &str = "/* >>> pulsar-theme (managed; `pulsar-theme revert` removes it) >>> */";
pub const MARK_END: &str = "/* <<< pulsar-theme <<< */";

/// re.sub(BEGIN .*? END \n?, "", text, flags=re.S)
fn drop_blocks(text: &[u32]) -> Vec<u32> {
    let (b, e) = (u(MARK_BEGIN), u(MARK_END));
    let mut out = Vec::new();
    let mut pos = 0;
    loop {
        let Some(s) = find(text, &b, pos) else { break };
        let Some(end) = find(text, &e, s + b.len()) else { break };
        let mut stop = end + e.len();
        if text.get(stop) == Some(&0x0a) {
            stop += 1;
        }
        out.extend_from_slice(&text[pos..s]);
        pos = stop;
    }
    out.extend_from_slice(&text[pos..]);
    out
}

/// managed(): our block at the end of the user's file, the rest untouched
pub fn managed(old: &PyStr, block: &str) -> PyStr {
    let old = drop_blocks(&old.0);
    let mut out = rstrip(&old).to_vec();
    if !strip(&old).is_empty() {
        out.extend(u("\n\n"));
    }
    out.extend(u(MARK_BEGIN));
    out.push(0x0a);
    out.extend(u(py_rstrip(block)));
    out.push(0x0a);
    out.extend(u(MARK_END));
    out.push(0x0a);
    PyStr(out)
}

pub fn strip_block(text: &PyStr) -> PyStr {
    let t = drop_blocks(&text.0);
    if strip(&t).is_empty() {
        return PyStr(Vec::new());
    }
    let mut out = rstrip(&t).to_vec();
    out.push(0x0a);
    PyStr(out)
}

/// Whether a line of `text` starts at `pos` (re.M's ^)
fn line_start(text: &[u32], pos: usize) -> bool {
    pos == 0 || text[pos - 1] == 0x0a
}

/// `^key\s*=` at pos: the index just past the '='
fn key_eq(text: &[u32], pos: usize, key: &[u32]) -> Option<usize> {
    if !line_start(text, pos) || !text[pos..].starts_with(key) {
        return None;
    }
    let mut i = pos + key.len();
    while i < text.len() && sp(text[i]) {
        i += 1;
    }
    (text.get(i) == Some(&(b'=' as u32))).then_some(i + 1)
}

fn line_end(text: &[u32], from: usize) -> usize {
    text[from..].iter().position(|&c| c == 0x0a).map_or(text.len(), |n| from + n)
}

/// conf_value(text, key): re.search(rf"^{key}\s*=\s*(.*)$", text, re.M), stripped
pub fn conf_value(text: &PyStr, key: &str) -> Option<PyStr> {
    let (t, k) = (&text.0, u(key));
    for pos in 0..=t.len() {
        if let Some(mut i) = key_eq(t, pos, &k) {
            while i < t.len() && sp(t[i]) {
                i += 1;
            }
            let end = line_end(t, i);
            return Some(PyStr(strip(&t[i..end]).to_vec()));
        }
    }
    None
}

/// conf_unset: re.sub(rf"^{key}\s*=.*\n?", "", text, flags=re.M)
pub fn conf_unset(text: &PyStr, key: &str) -> PyStr {
    let (t, k) = (&text.0, u(key));
    let mut out = Vec::new();
    let mut pos = 0;
    let mut copied = 0;
    while pos <= t.len() {
        if let Some(i) = key_eq(t, pos, &k) {
            let mut end = line_end(t, i);
            if end < t.len() {
                end += 1;
            }
            out.extend_from_slice(&t[copied..pos]);
            copied = end;
            pos = end;
            if end == t.len() {
                break;
            }
            continue;
        }
        pos += 1;
    }
    out.extend_from_slice(&t[copied.min(t.len())..]);
    PyStr(out)
}

/// conf_set_text: replace every `key = ...` line, or append one
pub fn conf_set_text(text: &PyStr, key: &str, value: &PyStr) -> PyStr {
    let (t, k) = (&text.0, u(key));
    let mut line = u(key);
    line.extend(u(" = "));
    line.extend_from_slice(&value.0);
    if (0..=t.len()).any(|p| key_eq(t, p, &k).is_some()) {
        let mut out = Vec::new();
        let mut pos = 0;
        let mut copied = 0;
        while pos <= t.len() {
            if let Some(i) = key_eq(t, pos, &k) {
                let end = line_end(t, i);
                out.extend_from_slice(&t[copied..pos]);
                out.extend_from_slice(&line);
                copied = end;
                pos = end + 1;
                continue;
            }
            pos += 1;
        }
        out.extend_from_slice(&t[copied.min(t.len())..]);
        return PyStr(out);
    }
    let mut out = t.clone();
    if !(t.is_empty() || *t.last().unwrap() == 0x0a) {
        out.push(0x0a);
    }
    out.extend(line);
    out.push(0x0a);
    PyStr(out)
}

/// customised()'s btop check: re.search(r'^color_theme\s*=\s*"(?!Default|TTY|.*pulsar-)', text, re.M)
pub fn btop_theme_chosen(text: &PyStr) -> bool {
    let (t, k) = (&text.0, u("color_theme"));
    for pos in 0..=t.len() {
        let Some(mut i) = key_eq(t, pos, &k) else { continue };
        while i < t.len() && sp(t[i]) {
            i += 1;
        }
        if t.get(i) != Some(&(b'"' as u32)) {
            continue;
        }
        let rest = &t[i + 1..];
        let line = &rest[..rest.iter().position(|&c| c == 0x0a).unwrap_or(rest.len())];
        if rest.starts_with(&u("Default")) || rest.starts_with(&u("TTY")) || find(line, &u("pulsar-"), 0).is_some() {
            continue;
        }
        return true;
    }
    false
}

/// _kf_get(text, group, key)
pub fn kf_get(text: &PyStr, group: &str, key: &str) -> Option<PyStr> {
    let (g, k) = (u(group), u(key));
    let mut in_g = false;
    for ln in splitlines(&text.0) {
        if let Some(name) = kf_header(&ln) {
            in_g = name == g.as_slice();
        } else if in_g {
            let (lhs, rhs) = split_once(&ln, b'=' as u32);
            if strip(lhs) == k.as_slice() {
                if let Some(rhs) = rhs {
                    return Some(PyStr(rhs.to_vec()));
                }
            }
        }
    }
    None
}

/// _kf_remove(text, group, key)
pub fn kf_remove(text: &PyStr, group: &str, key: &str) -> PyStr {
    let (g, k) = (u(group), u(key));
    let mut out: Vec<Vec<u32>> = Vec::new();
    let (mut in_g, mut removed, mut start) = (false, false, None);
    for ln in splitlines(&text.0) {
        if let Some(name) = kf_header(&ln) {
            in_g = name == g.as_slice();
            if in_g {
                start = Some(out.len());
            }
        } else if in_g && ln.contains(&(b'=' as u32)) && strip(split_once(&ln, b'=' as u32).0) == k.as_slice() {
            removed = true;
            continue;
        }
        out.push(ln);
    }
    if let (true, Some(start)) = (removed, start) {
        let mut end = start + 1;
        while end < out.len() && kf_header(&out[end]).is_none() {
            end += 1;
        }
        if !out[(start + 1).min(out.len())..end.min(out.len())].iter().any(|b| !strip(b).is_empty()) {
            out.drain(start..end.min(out.len()));
        }
    }
    while out.last().is_some_and(|l| strip(l).is_empty()) {
        out.pop();
    }
    let mut v = join_lines(&out);
    if !out.is_empty() {
        v.push(0x0a);
    }
    PyStr(v)
}

/// _kf_edit(text, group, key, fn): fn gets the old value (None if absent)
pub fn kf_edit(text: &PyStr, group: &str, key: &str, f: &dyn Fn(Option<&PyStr>) -> PyStr) -> PyStr {
    let (g, k) = (u(group), u(key));
    let set = |v: PyStr| {
        let mut l = k.clone();
        l.push(b'=' as u32);
        l.extend(v.0);
        l
    };
    let mut out: Vec<Vec<u32>> = Vec::new();
    let (mut in_g, mut done, mut seen_g) = (false, false, false);
    for ln in splitlines(&text.0) {
        if let Some(name) = kf_header(&ln) {
            if in_g && !done {
                out.push(set(f(None)));
                done = true;
            }
            in_g = name == g.as_slice();
            seen_g = seen_g || in_g;
        } else if in_g && strip(split_once(&ln, b'=' as u32).0) == k.as_slice() {
            // ln.split('=', 1)[1]: an IndexError when the line has no '='
            // (a bare key name), as the original's
            let old = split_once(&ln, b'=' as u32).1.map(|r| PyStr(r.to_vec()));
            match old {
                Some(o) => out.push(set(f(Some(&o)))),
                None => crate::exc::raise("IndexError", "list index out of range"),
            }
            done = true;
            continue;
        }
        out.push(ln);
    }
    if !done {
        if !seen_g {
            if out.last().is_some_and(|l| !strip(l).is_empty()) {
                out.push(Vec::new());
            }
            let mut h = vec![b'[' as u32];
            h.extend_from_slice(&g);
            h.push(b']' as u32);
            out.push(h);
        }
        out.push(set(f(None)));
    }
    let mut v = join_lines(&out);
    v.push(0x0a);
    PyStr(v)
}

/// The items of a `a;b;` keyfile list, empty ones dropped
pub fn kf_items(v: Option<&PyStr>) -> Vec<PyStr> {
    match v {
        None => Vec::new(),
        Some(v) => v.0.split(|&c| c == b';' as u32).filter(|x| !x.is_empty()).map(|x| PyStr(x.to_vec())).collect(),
    }
}

pub fn kf_join(items: &[PyStr]) -> PyStr {
    let mut v = Vec::new();
    for (i, x) in items.iter().enumerate() {
        if i > 0 {
            v.push(b';' as u32);
        }
        v.extend_from_slice(&x.0);
    }
    v.push(b';' as u32);
    PyStr(v)
}

pub fn keyfile_list_add(text: &PyStr, group: &str, key: &str, item: &str) -> PyStr {
    let item = PyStr::from(item);
    kf_edit(text, group, key, &|old| {
        let mut items = kf_items(old);
        if !items.contains(&item) {
            items.push(item.clone());
        }
        kf_join(&items)
    })
}

/// A JSON decode failure: json.JSONDecodeError's text, or another
/// ValueError's (an int past 4300 digits).
pub type JsonError = String;

/// A JSON file's text as UTF-8. One with bytes that aren't UTF-8 is not
/// JSON: it is never read lossily, so it is never written back changed.
fn json_source(text: &PyStr) -> Result<String, JsonError> {
    if text.has_surrogates() {
        return Err("not UTF-8".into());
    }
    Ok(text.lossy())
}

/// json_get(text, key): None for text that isn't JSON or a missing key
pub fn json_get(text: &PyStr, key: &str) -> Option<Value> {
    let obj = if strip(&text.0).is_empty() {
        Value::Object(json::Obj::new())
    } else {
        json::loads(&json_source(text).ok()?).ok()?
    };
    let mut obj = obj;
    for part in key.split('.') {
        match obj {
            Value::Object(o) => match o.get(part) {
                Some(v) => obj = v.clone(),
                None => return None,
            },
            _ => return None,
        }
    }
    Some(obj)
}

/// json_text(obj): indent 2, UTF-8, a newline at the end
pub fn json_text(v: &Value) -> PyStr {
    PyStr::from(json::dumps(v, Some(2)) + "\n")
}

/// json_set(text, key, value): Err says why the text can't be edited
pub fn json_set(text: &PyStr, key: &str, value: Option<&Value>) -> Result<PyStr, JsonError> {
    let obj = if strip(&text.0).is_empty() { Value::Object(json::Obj::new()) } else { json::loads(&json_source(text)?)? };
    let Value::Object(mut root) = obj else { return Err("not a JSON object".into()) };
    let parts: Vec<&str> = key.split('.').collect();
    // walk down by path, so each level can be borrowed in turn
    let (last, parents) = parts.split_last().unwrap();
    {
        let mut cur = &mut root;
        for part in parents {
            if value.is_none() && !matches!(cur.get(*part), Some(Value::Object(_))) {
                return Ok(json_text(&Value::Object(root)));
            }
            if cur.get(*part).is_none() {
                cur.set(part, Value::Object(json::Obj::new()));
            }
            match cur.get_mut(*part) {
                Some(Value::Object(o)) => cur = o,
                _ => return Err(format!("{part} is not a JSON object")),
            }
        }
        match value {
            Some(v) => cur.set(last, v.clone()),
            None => {
                cur.pop(last);
            }
        }
    }
    if value.is_none() {
        // the parents it leaves empty go too, innermost first
        for depth in (1..parts.len()).rev() {
            let mut cur = &mut root;
            for part in &parts[..depth - 1] {
                match cur.get_mut(*part) {
                    Some(Value::Object(o)) => cur = o,
                    _ => unreachable!(),
                }
            }
            if matches!(cur.get(parts[depth - 1]), Some(Value::Object(o)) if o.is_empty()) {
                cur.pop(parts[depth - 1]);
            }
        }
    }
    Ok(json_text(&Value::Object(root)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(s: &str) -> PyStr {
        PyStr::from(s)
    }

    #[test]
    fn conf_edits_are_the_originals() {
        let t = p("color_theme = \"Default\"\nupdate_ms = 1500\n");
        assert_eq!(conf_value(&t, "update_ms"), Some(p("1500")));
        assert_eq!(conf_unset(&t, "color_theme"), p("update_ms = 1500\n"));
        assert_eq!(conf_set_text(&t, "update_ms", &p("5")), p("color_theme = \"Default\"\nupdate_ms = 5\n"));
        assert_eq!(conf_set_text(&p("a = 1"), "b", &p("2")), p("a = 1\nb = 2\n"));
        assert_eq!(conf_set_text(&p(""), "b", &p("2")), p("b = 2\n"));
        assert!(btop_theme_chosen(&p("color_theme = \"gruvbox\"\n")));
        assert!(!btop_theme_chosen(&p("color_theme = \"/x/pulsar-y.theme\"\n")));
        assert!(!btop_theme_chosen(&p("color_theme = \"TTY\"\n")));
    }

    #[test]
    fn keyfile_edits_are_the_originals() {
        let t = p("[Context]\nfilesystems=xdg-download;\n");
        let t2 = keyfile_list_add(&t, "Context", "filesystems", "xdg-config/gtk-4.0:ro");
        assert_eq!(t2, p("[Context]\nfilesystems=xdg-download;xdg-config/gtk-4.0:ro;\n"));
        assert_eq!(kf_remove(&p("[Context]\nfilesystems=a;\n"), "Context", "filesystems"), p(""));
        assert_eq!(kf_remove(&p("# c\n[E]\n\n[Context]\nf=a;\n"), "Context", "f"), p("# c\n[E]\n"));
        let n = keyfile_list_add(&p("# mine\n"), "Context", "f", "x");
        assert_eq!(n, p("# mine\n\n[Context]\nf=x;\n"));
    }

    #[test]
    fn managed_block_goes_last_and_comes_back_out() {
        let m = managed(&p("/* mine */\n"), "a {}\n");
        assert_eq!(m, p(&format!("/* mine */\n\n{MARK_BEGIN}\na {{}}\n{MARK_END}\n")));
        assert_eq!(strip_block(&m), p("/* mine */\n"));
    }
}
