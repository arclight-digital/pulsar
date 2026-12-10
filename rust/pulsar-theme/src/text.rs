//! The edits the engine makes in files a person owns too: a managed CSS
//! block, `key = value` confs (through the regex crate), GLib keyfiles
//! (through GLib's own GKeyFile, which wrote them) and JSON (serde_json).
//! Such a file is read as UTF-8 text; one that is not UTF-8 is left alone
//! (sys::uread).

use crate::json::{self, ObjExt, Value};
use glib::{KeyFile, KeyFileFlags};
use regex::{NoExpand, Regex};

pub fn is_space(c: char) -> bool {
    c.is_whitespace()
}

/// A string in single quotes for a message, its control characters escaped
pub fn quote(s: &str) -> String {
    format!("'{}'", s.escape_debug())
}

fn re(pattern: &str) -> Regex {
    Regex::new(pattern).expect("a regex")
}

/// The managed block's fences in gtk.css.
pub const MARK_BEGIN: &str = "/* >>> pulsar-theme (managed; `pulsar theme revert` removes it) >>> */";
const LEGACY_MARK_BEGIN: &str = "/* >>> pulsar-theme (managed; `pulsar-theme revert` removes it) >>> */";
pub const MARK_END: &str = "/* <<< pulsar-theme <<< */";

/// The text without any managed block
fn drop_blocks(text: &str) -> String {
    let r = re(&format!(
        r"(?s)(?:{}|{}).*?{}\n?",
        regex::escape(MARK_BEGIN),
        regex::escape(LEGACY_MARK_BEGIN),
        regex::escape(MARK_END),
    ));
    r.replace_all(text, "").into_owned()
}

/// Our block at the end of the person's file, the rest untouched
pub fn managed(old: &str, block: &str) -> String {
    let old = drop_blocks(old);
    let mut out = old.trim_end().to_string();
    if !old.trim().is_empty() {
        out.push_str("\n\n");
    }
    out.push_str(&format!("{MARK_BEGIN}\n{}\n{MARK_END}\n", block.trim_end()));
    out
}

pub fn strip_block(text: &str) -> String {
    let t = drop_blocks(text);
    if t.trim().is_empty() {
        return String::new();
    }
    format!("{}\n", t.trim_end())
}

/// The value of the first `key = value` line
pub fn conf_value(text: &str, key: &str) -> Option<String> {
    let r = re(&format!(r"(?m)^{}\s*=\s*(.*)$", regex::escape(key)));
    r.captures(text).map(|c| c[1].trim().to_string())
}

/// The text without its `key = ...` lines
pub fn conf_unset(text: &str, key: &str) -> String {
    let r = re(&format!(r"(?m)^{}\s*=.*\n?", regex::escape(key)));
    r.replace_all(text, "").into_owned()
}

/// Every `key = ...` line replaced, or one appended
pub fn conf_set_text(text: &str, key: &str, value: &str) -> String {
    let line = format!("{key} = {value}");
    let r = re(&format!(r"(?m)^{}\s*=.*$", regex::escape(key)));
    if r.is_match(text) {
        return r.replace_all(text, NoExpand(&line)).into_owned();
    }
    let mut out = text.to_string();
    if !(out.is_empty() || out.ends_with('\n')) {
        out.push('\n');
    }
    out.push_str(&line);
    out.push('\n');
    out
}

/// Whether btop.conf names a theme a person chose: one that is not
/// Default, TTY or one of ours
pub fn btop_theme_chosen(text: &str) -> bool {
    let r = re(r#"(?m)^color_theme\s*=\s*"(.*)$"#);
    let chosen = |v: &str| !(v.starts_with("Default") || v.starts_with("TTY") || v.contains("pulsar-"));
    let found = r.captures_iter(text).any(|c| chosen(&c[1]));
    found
}

/// A keyfile as GLib reads it, comments kept; Err is GLib's message
fn keyfile(text: &str) -> Result<KeyFile, String> {
    let kf = KeyFile::new();
    kf.load_from_data(text, KeyFileFlags::KEEP_COMMENTS | KeyFileFlags::KEEP_TRANSLATIONS).map_err(|e| e.message().to_string())?;
    Ok(kf)
}

/// A key's value as it is written in the file
pub fn kf_get(text: &str, group: &str, key: &str) -> Option<String> {
    keyfile(text).ok()?.value(group, key).ok().map(|v| v.to_string())
}

/// The keyfile without that key, and without its group if that leaves it empty
pub fn kf_remove(text: &str, group: &str, key: &str) -> Result<String, String> {
    let kf = keyfile(text)?;
    if kf.remove_key(group, key).is_ok() && kf.keys(group).is_ok_and(|k| k.is_empty()) {
        let _ = kf.remove_group(group);
    }
    Ok(kf.to_data().to_string())
}

/// The keyfile with that key set to `value`, written as it is
pub fn kf_set(text: &str, group: &str, key: &str, value: &str) -> Result<String, String> {
    let kf = keyfile(text)?;
    kf.set_value(group, key, value);
    Ok(kf.to_data().to_string())
}

/// The items of a `a;b;` keyfile list, empty ones dropped
pub fn kf_items(v: Option<&str>) -> Vec<String> {
    v.unwrap_or("").split(';').filter(|x| !x.is_empty()).map(String::from).collect()
}

pub fn kf_join(items: &[String]) -> String {
    format!("{};", items.join(";"))
}

pub fn keyfile_list_add(text: &str, group: &str, key: &str, item: &str) -> Result<String, String> {
    let mut items = kf_items(kf_get(text, group, key).as_deref());
    if !items.iter().any(|x| x == item) {
        items.push(item.to_string());
    }
    kf_set(text, group, key, &kf_join(&items))
}

/// Why a JSON file can't be read or edited, in serde_json's words or ours
pub type JsonError = String;

/// None for text that isn't JSON or a missing key
pub fn json_get(text: &str, key: &str) -> Option<Value> {
    let obj = if text.trim().is_empty() {
        Value::Object(json::Obj::new())
    } else {
        json::from_str::<Value>(text).ok()?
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

/// Indent 2, UTF-8, a newline at the end
pub fn json_text(v: &Value) -> String {
    json::indented(v, 2) + "\n"
}

/// Err says why the text can't be edited
pub fn json_set(text: &str, key: &str, value: Option<&Value>) -> Result<String, JsonError> {
    let obj = if text.trim().is_empty() { Value::Object(json::Obj::new()) } else { json::from_str::<Value>(text).map_err(|e| e.to_string())? };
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

    #[test]
    fn conf_edits() {
        let t = "color_theme = \"Default\"\nupdate_ms = 1500\n";
        assert_eq!(conf_value(t, "update_ms").as_deref(), Some("1500"));
        assert_eq!(conf_unset(t, "color_theme"), "update_ms = 1500\n");
        assert_eq!(conf_set_text(t, "update_ms", "5"), "color_theme = \"Default\"\nupdate_ms = 5\n");
        assert_eq!(conf_set_text("a = 1", "b", "2"), "a = 1\nb = 2\n");
        assert_eq!(conf_set_text("", "b", "2"), "b = 2\n");
        // a value is written as it is, a '$' included
        assert_eq!(conf_set_text("b = 1\n", "b", "$1"), "b = $1\n");
        assert!(btop_theme_chosen("color_theme = \"gruvbox\"\n"));
        assert!(!btop_theme_chosen("color_theme = \"/x/pulsar-y.theme\"\n"));
        assert!(!btop_theme_chosen("color_theme = \"TTY\"\n"));
    }

    #[test]
    fn keyfile_edits_are_glibs() {
        let t = "[Context]\nfilesystems=xdg-download;\n";
        let t2 = keyfile_list_add(t, "Context", "filesystems", "xdg-config/gtk-4.0:ro").unwrap();
        assert_eq!(t2, "[Context]\nfilesystems=xdg-download;xdg-config/gtk-4.0:ro;\n");
        assert_eq!(kf_get(&t2, "Context", "filesystems").as_deref(), Some("xdg-download;xdg-config/gtk-4.0:ro;"));
        assert_eq!(kf_remove("[Context]\nfilesystems=a;\n", "Context", "filesystems").unwrap(), "");
        // GLib keeps the blank line that stood before the group it drops
        assert_eq!(kf_remove("# c\n[E]\n\n[Context]\nf=a;\n", "Context", "f").unwrap(), "# c\n[E]\n\n");
        assert_eq!(keyfile_list_add("# mine\n", "Context", "f", "x").unwrap(), "# mine\n[Context]\nf=x;\n");
        assert_eq!(kf_set("[A]\nk=1\n\n[B]\nj=2\n", "A", "k", "3").unwrap(), "[A]\nk=3\n\n[B]\nj=2\n");
        // what GLib can't read is not edited
        assert!(kf_set("k=1\n", "A", "k", "3").is_err());
    }

    #[test]
    fn managed_block_goes_last_and_comes_back_out() {
        let m = managed("/* mine */\n", "a {}\n");
        assert_eq!(m, format!("/* mine */\n\n{MARK_BEGIN}\na {{}}\n{MARK_END}\n"));
        assert_eq!(strip_block(&m), "/* mine */\n");
    }
}
