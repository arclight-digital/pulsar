//! The engine: dconf and gsettings (or the tests' JSON stand-in), the
//! transaction that stages every file and key and records the baseline
//! `revert` restores, the targets, and the commands.

use crate::color::Color;
use crate::error::{Error, Kind, Result};
use crate::json::{self, Obj, ObjExt, Value};
use crate::sys::{self, eprint, print, Io};
use crate::text;
use crate::theme::{self, Theme};
use std::cell::RefCell;
use std::io::IsTerminal;
use indexmap::IndexMap;
use std::path::{Path, PathBuf};
use std::os::unix::ffi::OsStrExt;

pub const EXT_UUID: &str = "pulsar-theme@arclight.digital";
const ONE_MODE: &str = "one-mode.json";
const GLASS_MARK: &str = "pulsar window-glass: ";
const GTK3_HC_MARK: &str = "/* High contrast active: Pulsar GTK 3 overrides suspended. */";
const BRAND_WALLPAPER: [&str; 2] =
    ["/usr/share/backgrounds/pulsar/pulsar-nebula-dark.jxl", "/usr/share/backgrounds/pulsar/pulsar-nebula-light.jxl"];

// ------------------------------------------------------------- themes ----

/// Slug -> theme.toml, the first on the search path winning
pub fn find_themes() -> Vec<(String, PathBuf)> {
    let mut seen: Vec<(String, PathBuf)> = Vec::new();
    for root in &sys::fixed().theme_path {
        if !root.is_dir() {
            continue;
        }
        // each folder's theme.toml, sorted by path
        let pattern = format!("{}/*/theme.toml", glob::Pattern::escape(&sys::s(root)));
        for t in glob::glob(&pattern).into_iter().flatten().flatten() {
            // the folder the theme.toml is in names the theme
            let Some(slug) = t.parent().and_then(Path::file_name).map(|n| n.to_string_lossy().into_owned()) else { continue };
            if !seen.iter().any(|(s, _)| *s == slug) {
                seen.push((slug, t));
            }
        }
    }
    seen
}

/// Every theme on the search path in presentation order: brand first,
/// both-mode, dark-only, light-only, each by name; what does not parse last.
pub fn ordered_themes_all() -> Result<Vec<(String, Option<Theme>)>> {
    let mut rows: Vec<((bool, u8, String), String, Option<Theme>)> = Vec::new();
    for (slug, path) in find_themes() {
        match Theme::load(&path) {
            Ok(t) => {
                let kind = if t.both() { 0 } else if t.prefer == "dark" { 1 } else { 2 };
                rows.push(((slug != "pulsar" && slug != "pulsar-holo", kind, t.name.to_lowercase()), slug, Some(t)));
            }
            Err(e) if e.is_failure() => rows.push(((true, 3, slug.clone()), slug, None)),
            Err(e) => return Err(e),
        }
    }
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(rows.into_iter().map(|(_, s, t)| (s, t)).collect())
}

/// Themes visible today in presentation order: hides pure easter eggs and
/// out-of-season themes unless currently applied. Broken themes stay listed.
pub fn ordered_themes() -> Result<Vec<(String, Option<Theme>)>> {
    let cur = current_state().ok().and_then(|st| st_str(&st, "theme"));
    let (month, day) = sys::today();
    Ok(ordered_themes_all()?
        .into_iter()
        .filter(|(slug, t)| match t {
            None => true,
            Some(t) => t.visible_on(month, day) || cur.as_deref() == Some(slug.as_str()),
        })
        .collect())
}

pub fn load_theme(name: &str) -> Result<Theme> {
    Ok(load_theme_os(std::ffi::OsStr::new(name))?)
}

/// A theme by its slug, by a folder that holds a theme.toml, by a
/// theme.toml, or by the one slug the name is part of. The name comes from
/// the command line: as a path it may hold bytes that aren't UTF-8.
pub fn load_theme_os(name: &std::ffi::OsStr) -> Result<Theme> {
    let themes = find_themes();
    let text = name.to_str();
    if let Some((_, p)) = themes.iter().find(|(s, _)| text == Some(s.as_str())) {
        return Ok(Theme::load(p)?);
    }
    // a name with a NUL in it is no file's name
    if !name.as_bytes().contains(&0) {
        let p: PathBuf = Path::new(name).components().collect();
        if p.is_dir() && p.join("theme.toml").exists() {
            return Ok(Theme::load(&p.join("theme.toml"))?);
        }
        if p.file_name().is_some_and(|n| n == "theme.toml") && p.exists() {
            return Ok(Theme::load(&p)?);
        }
    }
    let close: Vec<&str> = match text {
        None => Vec::new(),
        Some(t) => {
            let low = t.to_lowercase();
            themes.iter().filter(|(s, _)| s.to_lowercase().contains(&low)).map(|(s, _)| s.as_str()).collect()
        }
    };
    if close.len() == 1 {
        return Ok(Theme::load(&themes.iter().find(|(s, _)| s == close[0]).unwrap().1)?);
    }
    let hint = if close.is_empty() { String::new() } else { format!(" (did you mean: {})", close.join(", ")) };
    return Err(Error::exit(1, format!("no theme '{}'{hint}", name.to_string_lossy())))
}

// -------------------------------------------------------------- dconf ----

fn fake() -> Option<PathBuf> {
    sys::fixed().fake_dconf.as_ref().map(PathBuf::from)
}

fn fake_load(f: &Path) -> Result<Obj> {
    if !f.exists() {
        return Ok(Obj::new());
    }
    Ok(match json::from_str::<Value>(&sys::read_text(f)?) {
        Ok(Value::Object(o)) => o,
        Ok(v) => return Err(Error::failed(format!("{}: must be a JSON object, found {}", sys::s(f), kind_of(&v)))),
        Err(m) => return Err(Error::bad_value(format!("{}: not JSON: {m}", sys::s(f)))),
    })
}

/// What a JSON value is, for a message
fn kind_of(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "a boolean",
        Value::Number(_) => "a number",
        Value::String(_) => "a string",
        Value::Array(_) => "a list",
        Value::Object(_) => "an object",
    }
}

/// The engine's own state files (current.json, the baseline's
/// manifest.json) hold what it wrote there. One that was edited by hand
/// into another shape is refused: the file, and what in it is missing or
/// of the wrong kind.
fn manifest_json() -> PathBuf {
    sys::state().join("baseline").join("manifest.json")
}

fn current_json() -> PathBuf {
    sys::state().join("current.json")
}

/// the baseline manifest has no `k`
fn missing(k: &str) -> Error {
    Error::failed(format!("{}: no {k}", sys::s(&manifest_json())))
}

/// the baseline manifest's `k` is not `want`
fn not_a(k: &str, want: &str, v: &Value) -> Error {
    Error::failed(format!("{}: {k} must be {want}, found {}", sys::s(&manifest_json()), kind_of(v)))
}

fn current_not_a(k: &str, want: &str, v: &Value) -> Error {
    Error::failed(format!("{}: {k} must be {want}, found {}", sys::s(&current_json()), kind_of(v)))
}

fn not_an_object(file: &Path, v: &Value) -> Error {
    Error::failed(format!("{}: must be a JSON object, found {}", sys::s(file), kind_of(v)))
}

fn unknown_setting(k: &str) -> String {
    format!("unknown setting {k} (known: {})", CONF_DEFAULTS.iter().map(|(n, _)| *n).collect::<Vec<_>>().join(", "))
}

/// A dconf value as the engine holds it: GVariant text, or None for unset.
/// (A stand-in value that is not a JSON string is read as its str().)
fn value_text(v: &Value) -> Option<String> {
    match v {
        Value::Null => None,
        Value::String(s) => Some(s.clone()),
        Value::Bool(b) => Some(if *b { "True" } else { "False" }.into()),
        other => Some(other.to_string()),
    }
}

/// current.json's theme name
fn st_theme(st: &Obj) -> String {
    st.get("theme").and_then(value_text).unwrap_or_default()
}

pub fn opt_value(v: &Option<String>) -> Value {
    json::opt_s(v.as_deref())
}

pub fn dconf_read(key: &str) -> Result<Option<String>> {
    if let Some(f) = fake() {
        return Ok(fake_load(&f)?.get(key).and_then(value_text));
    }
    let d = match sys::run(&["dconf", "read", key], Io::Capture, Io::Capture, None) {
        Ok(d) => d,
        Err(e) if e.is_not_found() => return Ok(None),
        Err(e) => return Err(e),
    };
    let v = sys::text(&d.stdout)?.trim().to_string();
    Ok((!v.is_empty()).then_some(v))
}

pub fn dconf_write(key: &str, value: Option<&str>) -> Result<()> {
    if let Some(f) = fake() {
        let mut d = fake_load(&f)?;
        match value {
            None => {
                d.pop(key);
            }
            Some(v) => d.set(key, json::s(v)),
        }
        sys::write_text(&f, &json::indented(&Value::Object(d), 1))?;
        return Ok(());
    }
    match value {
        None => {
            let argv = ["dconf", "reset", key];
            let d = sys::run(&argv, Io::Inherit, Io::Inherit, None)?;
            sys::check(&argv, &d)?;
        }
        Some(v) => {
            let argv = ["dconf", "write", key, v];
            let d = sys::run(&argv, Io::Inherit, Io::Null, None)?;
            sys::check(&argv, &d)?;
        }
    }
    Ok(())
}

pub fn gv_str(s: &str) -> String {
    format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'"))
}

pub fn gv_list(items: &[String]) -> String {
    if items.is_empty() {
        return "@as []".into();
    }
    format!("[{}]", items.iter().map(|x| gv_str(x)).collect::<Vec<_>>().join(", "))
}

/// Parsed as GVariant (GLib's own parser), else the
/// quoted strings in it
pub fn parse_gv_list(s: Option<&str>) -> Vec<String> {
    let Some(s) = s.filter(|s| !s.is_empty()) else { return Vec::new() };
    let stripped = s.trim();
    if let Ok(v) = glib::Variant::parse(Some(glib::VariantTy::STRING_ARRAY), stripped) {
        if let Some(l) = v.get::<Vec<String>>() {
            return l;
        }
    }
    let re = regex::Regex::new(r"'([^']*)'").unwrap();
    re.captures_iter(s).map(|c| c[1].to_string()).collect()
}

/// Two GVariant texts compared as values
pub fn gv_equal(a: Option<&str>, b: Option<&str>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => match (glib::Variant::parse(None, a), glib::Variant::parse(None, b)) {
            (Ok(x), Ok(y)) => x == y,
            _ => a.trim() == b.trim(),
        },
        (a, b) => a == b,
    }
}

pub fn gsettings_get(schema: &str, key: &str, path: Option<&str>) -> Result<Option<String>> {
    if fake().is_some() {
        let base = match path {
            Some(p) => p.to_string(),
            None => format!("/{}/", schema.replace('.', "/")),
        };
        return Ok(dconf_read(&format!("{base}{key}"))?);
    }
    let target = match path {
        Some(p) => format!("{schema}:{p}"),
        None => schema.to_string(),
    };
    let d = sys::run(&["gsettings", "get", &target, key], Io::Capture, Io::Capture, None)?;
    Ok(if d.code == 0 {
        Some(sys::text(&d.stdout)?.trim().to_string())
    } else {
        None
    })
}

/// Dconf key -> (schema id, path or None, key name)
fn key_schema(key: &str) -> (String, Option<String>, String) {
    let (d, name) = match key.rfind('/') {
        Some(i) => (&key[..i], &key[i + 1..]),
        None => ("", key),
    };
    if d.starts_with("/org/gnome/Ptyxis/Profiles/") {
        return ("org.gnome.Ptyxis.Profile".into(), Some(format!("{d}/")), name.into());
    }
    (d.trim_matches('/').replace('/', "."), None, name.into())
}

/// The schema files upstream_default() parses for `schema`, in its order:
/// each XDG_DATA_DIRS entry's glib-2.0/schemas/*.gschema.xml, sorted, that
/// mentions id="<schema>".
fn schema_files(schema: &str) -> Result<Vec<PathBuf>> {
    let dirs = std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into());
    let mut out = Vec::new();
    for d in dirs.split(':') {
        let d = Path::new(d).join("glib-2.0/schemas");
        if !d.is_dir() {
            continue;
        }
        let mut files: Vec<PathBuf> = std::fs::read_dir(&d)
            .map(|rd| {
                rd.flatten()
                    .filter(|e| e.file_name().to_string_lossy().ends_with(".gschema.xml"))
                    .map(|e| d.join(e.file_name()))
                    .collect()
            })
            .unwrap_or_default();
        files.sort();
        for x in files {
            // bytes that are not UTF-8 are passed over; a file that can't
            // be read is an error
            let t = sys::read_text_lossy(&x, true).map_err(|e| Error::io(&e, &x))?;
            if t.contains(&format!("id=\"{schema}\"")) {
                out.push(x);
            }
        }
    }
    Ok(out)
}

/// The default in the schema XML itself
/// i.e. before any vendor override (Fedora's, Pulsar's zz0). That is what
/// 'stock GNOME' means.
fn upstream_default(schema: &str, name: &str) -> Result<Option<String>> {
    for x in schema_files(schema)? {
        let bytes = sys::read_bytes(&x)?;
        let found = match std::str::from_utf8(&bytes) {
            Ok(xml) => default_in(xml, schema, name),
            Err(_) => Err("the XML is not UTF-8".to_string()),
        };
        match found {
            Ok(Some(d)) => return Ok(Some(d)),
            Ok(None) => {}
            Err(why) => return Err(Error::exit(1, format!("{}: {why}", sys::s(&x)))),
        }
    }
    Ok(None)
}

/// The default of `schema`'s key `name` in one schema file's XML, read with
/// roxmltree (a DTD's entities included): the text of the key's <default>
/// before its first child element, without the space around it. None when
/// the file has no such key or the key no <default>; roxmltree's words for
/// XML it refuses.
fn default_in(xml: &str, schema: &str, name: &str) -> Result<Option<String>, String> {
    let opt = roxmltree::ParsingOptions { allow_dtd: true, ..roxmltree::ParsingOptions::default() };
    let doc = roxmltree::Document::parse_with_options(xml, opt).map_err(|e| e.to_string())?;
    let el = |n: &roxmltree::Node, tag: &str| n.is_element() && n.tag_name().namespace().is_none() && n.tag_name().name() == tag;
    for sch in doc.descendants().filter(|n| el(n, "schema") && n.attribute("id") == Some(schema)) {
        for key in sch.descendants().filter(|n| el(n, "key") && n.attribute("name") == Some(name)) {
            let Some(def) = key.children().find(|n| el(n, "default")) else { continue };
            // a comment splits the text in two: both halves count
            let t: String = def.children().take_while(|c| !c.is_element()).filter(|c| c.is_text()).filter_map(|c| c.text()).collect();
            if t.is_empty() {
                return Err(format!("the <default> of {schema}'s key {name} is empty"));
            }
            return Ok(Some(t.trim().to_string()));
        }
    }
    Ok(None)
}

/// Before `revert --to stock` changes anything: a schema file it may read
/// that is not UTF-8 (roxmltree reads only UTF-8) stops it here, so it
/// never stops partway.
fn refuse_unreadable_schemas(base: &Obj) -> Result<()> {
    let mut schemas: Vec<String> = STOCK_KEYS.iter().map(|k| key_schema(k).0).collect();
    if let Some(Value::Object(keys)) = base.get("keys") {
        schemas.extend(keys.iter().map(|(k, _)| key_schema(&k.clone()).0));
    }
    let mut seen: Vec<PathBuf> = Vec::new();
    for sc in schemas {
        for x in schema_files(&sc)? {
            if seen.contains(&x) {
                continue;
            }
            if std::str::from_utf8(&sys::read_bytes(&x)?).is_err() {
                return Err(Error::exit(1, format!("{}: the XML is not UTF-8; nothing was reverted", sys::s(&x))));
            }
            seen.push(x);
        }
    }
    Ok(())
}

// -------------------------------------------------------- transaction ----

/// Stage everything, then commit. Each file is replaced with rename(2);
/// each dconf key is written once. The first time any path or key is ever
/// touched, its original state goes into the BASELINE, which `revert`
/// restores. If the commit fails part-way, this transaction's own
/// pre-images are put back, so a failed `set` leaves the desktop as it
/// found it.
pub struct Transaction {
    pub files: IndexMap<PathBuf, Option<Vec<u8>>>,
    pub shared: IndexMap<PathBuf, Obj>,
    pub keys: IndexMap<String, Option<String>>,
    after: Vec<(String, Box<dyn Fn() -> Result<()>>)>,
    dry: bool,
    base_dir: PathBuf,
    base_manifest: PathBuf,
}

fn undo(kind: &str) -> Obj {
    Obj::of(vec![("kind", json::s(kind))])
}

fn undo_keys(kind: &str, group: Option<&str>, keys: &[&str]) -> Obj {
    let mut o = undo(kind);
    if let Some(g) = group {
        o.set("group", json::s(g));
    }
    o.set("keys", Value::Array(keys.iter().map(|k| json::s(k)).collect()));
    o
}

fn undo_list(items: &[&str]) -> Obj {
    let mut o = undo("list");
    o.set("group", json::s("Context"));
    o.set("key", json::s("filesystems"));
    o.set("items", Value::Array(items.iter().map(|k| json::s(k)).collect()));
    o
}

fn ostr(o: &Obj, k: &str) -> Result<String> {
    Ok(match o.get(k) {
        Some(Value::String(s)) => s.clone(),
        Some(_) => String::new(),
        None => return Err(missing(k)),
    })
}

fn ostrs(o: &Obj, k: &str) -> Result<Vec<String>> {
    Ok(match o.get(k) {
        Some(Value::Array(a)) => a.iter().map(|v| value_text(v).unwrap_or_default()).collect(),
        Some(_) => Vec::new(),
        None => return Err(missing(k)),
    })
}

fn string_or_null(v: Option<String>) -> Value {
    v.map_or(Value::Null, Value::String)
}

/// A keyfile edit's result, or the text as it was after a line on stderr
/// when GLib can't read the file: it is left alone
fn kf(edited: Result<String, String>, p: &Path, old: &str) -> String {
    edited.unwrap_or_else(|e| {
        eprint(&format!("pulsar-theme: {}: {e}; leaving it alone", sys::s(p)));
        old.to_string()
    })
}

/// One setting's value in a file the user shares
fn shared_value(text: &str, kind: &str, k: &str, group: Option<&str>) -> Value {
    match kind {
        "conf" => string_or_null(text::conf_value(text, k)),
        "json" => text::json_get(text, k).unwrap_or(Value::Null),
        _ => string_or_null(text::kf_get(text, group.unwrap_or(""), k)),
    }
}

fn obj_mut<'a>(o: &'a mut Obj, k: &str) -> Result<&'a mut Obj> {
    if o.get(k).is_none() {
        o.set(k, Value::Object(Obj::new()));
    }
    Ok(match o.get_mut(k) {
        Some(Value::Object(x)) => x,
        Some(v) => return Err(not_a(k, "an object", v)),
        None => unreachable!(),
    })
}

/// o[k], which must be there and an object
fn obj_ref<'a>(o: &'a Obj, k: &str) -> Result<&'a Obj> {
    Ok(match o.get(k) {
        Some(Value::Object(x)) => x,
        Some(v) => return Err(not_a(k, "an object", v)),
        None => return Err(missing(k)),
    })
}

fn load_json_file(p: &Path) -> Result<Value> {
    Ok(match json::from_str::<Value>(&sys::read_text(p)?) {
        Ok(v) => v,
        Err(m) => return Err(Error::bad_value(format!("{}: not JSON: {m}", sys::s(p)))),
    })
}

fn load_manifest(p: &Path) -> Result<Obj> {
    // the manifest is an object, or the run ends naming the file
    Ok(match load_json_file(p)? {
        Value::Object(o) => o,
        v => return Err(Error::failed(format!("{}: must be a JSON object, found {}", sys::s(p), kind_of(&v)))),
    })
}

/// A key still at what an interrupted commit meant to
/// write is the engine's
fn resolve_inflight(mut base: Obj) -> Result<Obj> {
    let inflight = match base.pop("inflight") {
        None => Obj::new(),
        Some(Value::Object(o)) => o,
        // "inflight" that is not an object is an error
        Some(v) => return Err(not_a("inflight", "an object", &v)),
    };
    {
        for (k, v) in inflight {
            let k = k.clone();
            let cur = dconf_read(&k)?;
            if cur.is_some() && gv_equal(cur.as_deref(), value_text(&v).as_deref()) {
                obj_mut(&mut base, "wrote")?.set(&k, opt_value(&cur));
            }
        }
    }
    Ok(base)
}

impl Transaction {
    pub fn new(dry: bool) -> Transaction {
        let base_dir = sys::state().join("baseline");
        Transaction {
            files: IndexMap::new(),
            shared: IndexMap::new(),
            keys: IndexMap::new(),
            after: Vec::new(),
            dry,
            base_manifest: base_dir.join("manifest.json"),
            base_dir,
        }
    }

    /// Stage a file; false when it is a link out of the home folder
    pub fn write(&mut self, path: &Path, content: Vec<u8>) -> bool {
        if let Some(real) = link_outside_home(path) {
            eprint(&format!(
                "  skip {}: it links outside your home folder ({}); not writing through it",
                sys::s(path),
                sys::s(&real)
            ));
            return false;
        }
        self.files.insert(path.to_path_buf(), Some(content));
        true
    }

    pub fn remove(&mut self, path: &Path) {
        self.files.insert(path.to_path_buf(), None);
    }

    /// A file the user owns too (gtk.css, btop.conf, a keyfile). Revert
    /// takes back only what `u` names -- the managed block, or these keys --
    /// and leaves every other line, including edits made since.
    pub fn edit(&mut self, path: &Path, content: &str, u: Obj) {
        if self.write(path, content.as_bytes().to_vec()) {
            self.shared.insert(path.to_path_buf(), u);
        }
    }

    pub fn set(&mut self, key: &str, value: Option<String>) {
        self.keys.insert(key.to_string(), value);
    }

    pub fn hook(&mut self, desc: &str, f: Box<dyn Fn() -> Result<()>>) {
        self.after.push((desc.into(), f));
    }

    fn load_baseline(&self) -> Result<Obj> {
        if self.base_manifest.exists() {
            return Ok(resolve_inflight(load_manifest(&self.base_manifest)?)?);
        }
        Ok(Obj::of(vec![
            ("created", json::s(&sys::now_iso())),
            ("files", Value::Object(Obj::new())),
            ("keys", Value::Object(Obj::new())),
        ]))
    }

    pub fn commit(&mut self) -> Result<()> {
        if self.dry {
            for (p, c) in &self.files {
                let n = match c {
                    None => "delete".to_string(),
                    Some(c) => c.len().to_string(),
                };
                print(&format!("  would write {} ({n} bytes)", sys::s(p)))?;
            }
            for (k, v) in &self.keys {
                print(&format!("  would set   {k} = {}", v.as_deref().unwrap_or("None")))?;
            }
            return Ok(());
        }
        let mut base = self.load_baseline()?;
        sys::mkdirs(&self.base_dir.join("files"))?;
        obj_mut(&mut base, "shared")?;
        obj_mut(&mut base, "wrote")?;
        for (p, u) in &self.shared {
            let sp = sys::s(p);
            let kind = ostr(u, "kind")?;
            {
                let shared = obj_mut(&mut base, "shared")?;
                if shared.get(&sp).is_none() {
                    let mut rec = Obj::new();
                    rec.set("existed", Value::Bool(p.exists()));
                    for (k, v) in u.iter() {
                        rec.set(&k.clone(), v.clone());
                    }
                    rec.set("orig", Value::Object(Obj::new()));
                    shared.set(&sp, Value::Object(rec));
                }
            }
            let rec = obj_mut(obj_mut(&mut base, "shared")?, &sp)?;
            if matches!(kind.as_str(), "conf" | "keyfile" | "json") {
                let Some(t) = sys::uread(p)? else { continue };
                let group = u.get("group").and_then(value_text);
                let keys = ostrs(u, "keys")?;
                let orig = match rec.get_mut("orig") {
                    Some(Value::Object(o)) => o,
                    _ => return Err(missing("orig")),
                };
                for k in keys {
                    if !orig.contains(&k) {
                        orig.set(&k, shared_value(&t, &kind, &k, group.as_deref()));
                    }
                }
            } else if kind == "list" {
                let Some(t) = sys::uread(p)? else { continue };
                let had = text::kf_items(text::kf_get(&t, &ostr(u, "group")?, &ostr(u, "key")?).as_deref());
                if rec.get("added").is_none() {
                    rec.set("added", Value::Array(Vec::new()));
                }
                let Some(Value::Array(added)) = rec.get_mut("added") else { return Err(missing("added")) };
                for it in ostrs(u, "items")? {
                    let in_added = added.iter().any(|v| matches!(v, Value::String(s) if *s == it));
                    if !had.contains(&it) && !in_added {
                        added.push(json::s(&it));
                    }
                }
            }
        }
        for p in self.files.keys().cloned().collect::<Vec<_>>() {
            let sp = sys::s(&p);
            if self.shared.contains_key(&p) {
                continue;
            }
            if !part(&mut base, "files")?.contains_key(&sp) {
                let rec = if p.exists() {
                    let blob_name = hex::encode(<sha2::Sha256 as sha2::Digest>::digest(sp.as_bytes()))[..16].to_string();
                    let blob = self.base_dir.join("files").join(&blob_name);
                    std::fs::copy(&p, &blob).map_err(|e| Error::io(&e, &p))?;
                    Obj::of(vec![("existed", Value::Bool(true)), ("backup", json::s(&blob_name))])
                } else {
                    Obj::of(vec![("existed", Value::Bool(false))])
                };
                part(&mut base, "files")?.set(&sp, Value::Object(rec));
            }
        }
        for k in self.keys.keys().cloned().collect::<Vec<_>>() {
            if !part(&mut base, "keys")?.contains_key(&k) {
                let v = dconf_read(&k)?;
                part(&mut base, "keys")?.set(&k, opt_value(&v));
            }
        }
        // In flight: what this commit is about to write. If the process dies
        // before `wrote` lands, the next run resolves it -- a key still at the
        // intended value is the engine's, not a user change. The manifest as
        // it was is kept for a rollback: a baseline recorded for keys and
        // files this commit never got to write would later be "restored"
        // over the user's own choices.
        let inflight: Obj =
            self.keys.iter().filter_map(|(k, v)| v.as_ref().map(|v| (k.clone(), json::s(v)))).collect();
        base.set("inflight", Value::Object(inflight));
        let pre_manifest = if self.base_manifest.is_file() { Some(sys::read_bytes(&self.base_manifest)?) } else { None };
        sys::atomic_write(&self.base_manifest, json::indented(&Value::Object(base.clone()), 1).as_bytes())?;
        let mut pre_files: Vec<(PathBuf, Option<Vec<u8>>)> = Vec::new();
        for p in self.files.keys().cloned().collect::<Vec<_>>() {
            let was = if p.is_file() { Some(sys::read_bytes(&p)?) } else { None };
            pre_files.push((p.clone(), was));
        }
        let mut pre_keys: Vec<(String, Option<String>)> = Vec::new();
        for k in self.keys.keys().cloned().collect::<Vec<_>>() {
            let was = dconf_read(&k)?;
            pre_keys.push((k.clone(), was));
        }
        let done_f: RefCell<Vec<PathBuf>> = RefCell::new(Vec::new());
        let done_k: RefCell<Vec<String>> = RefCell::new(Vec::new());
        let r = (|| -> Result<()> {
            for (p, c) in &self.files {
                match c {
                    None => {
                        if p.exists() {
                            sys::unlink(p)?;
                        }
                    }
                    Some(c) => sys::atomic_write(p, c)?,
                }
                done_f.borrow_mut().push(p.clone());
            }
            for (k, v) in &self.keys {
                dconf_write(k, v.as_deref())?;
                done_k.borrow_mut().push(k.clone());
            }
            Ok(())
        })();
        if let Err(e) = r {
            if !e.is_failure() {
                return Err(e);
            }
            eprint(&format!("pulsar-theme: commit failed ({}); rolling back", e.msg));
            for p in done_f.borrow().iter() {
                match pre_files.iter().find(|(x, _)| x == p).and_then(|(_, b)| b.clone()) {
                    None => sys::unlink_missing_ok(p)?,
                    Some(b) => sys::atomic_write(p, &b)?,
                }
            }
            for k in done_k.borrow().iter() {
                let v = pre_keys.iter().find(|(x, _)| x == k).and_then(|(_, v)| v.clone());
                dconf_write(k, v.as_deref())?;
            }
            match pre_manifest {
                None => sys::unlink_missing_ok(&self.base_manifest)?,
                Some(b) => sys::atomic_write(&self.base_manifest, &b)?,
            }
            return Err(e);
        }
        // What the engine last wrote, recorded only once it has landed, and
        // as read BACK (dconf's own printing, file values as they now stand),
        // so the comparison later is like with like. revert leaves anything
        // the user has changed since alone, and init tells its own writes
        // from the user's choices.
        for k in self.keys.keys().cloned().collect::<Vec<_>>() {
            let v = dconf_read(&k)?;
            obj_mut(&mut base, "wrote")?.set(&k, opt_value(&v));
        }
        base.pop("inflight");
        for (p, u) in &self.shared {
            let kind = ostr(u, "kind")?;
            if matches!(kind.as_str(), "conf" | "keyfile" | "json") {
                let Some(t) = sys::uread(p)? else { continue };
                let group = u.get("group").and_then(value_text);
                let rec = obj_mut(obj_mut(obj_mut(&mut base, "shared")?, &sys::s(p))?, "wrote")?;
                for k in ostrs(u, "keys")? {
                    rec.set(&k, shared_value(&t, &kind, &k, group.as_deref()));
                }
            }
        }
        sys::atomic_write(&self.base_manifest, json::indented(&Value::Object(base), 1).as_bytes())?;
        for (desc, f) in &self.after {
            if let Err(e) = f() {
                if !e.is_failure() {
                    return Err(e);
                }
                eprint(&format!("  note: {desc} failed: {}", e.msg));
            }
        }
        Ok(())
    }
}

/// Whether a path, links resolved, is inside the home folder
pub fn in_home(p: &Path) -> bool {
    sys::real(p).starts_with(sys::real(&sys::home()))
}

/// A dotfile that is a symlink out of the home folder
/// (a Nix store, a shared /etc file), or sits under a folder that is one:
/// where it really is. The engine neither writes through it nor replaces
/// the link.
pub fn link_outside_home(p: &Path) -> Option<PathBuf> {
    if p.is_symlink() && !in_home(p) {
        return Some(sys::real(p));
    }
    p.parent().is_some_and(|dir| !in_home(dir)).then(|| sys::real(p))
}

// ------------------------------------------------------------- revert ----

/// Keys the Pulsar IMAGE sets a default for (zz0: wallpaper, color-scheme);
/// `revert` sends them to upstream GNOME even if the engine never wrote them.
const STOCK_KEYS: [&str; 6] = [
    "/org/gnome/desktop/interface/accent-color",
    "/org/gnome/desktop/interface/color-scheme",
    "/org/gnome/desktop/background/picture-uri",
    "/org/gnome/desktop/background/picture-uri-dark",
    "/org/gnome/desktop/background/primary-color",
    "/org/gnome/TextEditor/style-scheme",
];

const MK: &str = "/org/gnome/settings-daemon/plugins/media-keys";

fn picker_path() -> String {
    format!("{MK}/custom-keybindings/pulsar-theme-picker/")
}

/// Put back everything the engine changed. Files come back byte-for-byte.
/// Keys the user had set come back to their value. Keys that were unset --
/// i.e. showing the IMAGE default, which on Pulsar is the Pulsar look --
/// are written to GNOME's upstream default (to="stock"), or just reset to
/// the image default (to="image").
pub fn revert(to: &str) -> Result<()> {
    let man = sys::state().join("baseline").join("manifest.json");
    let base = if man.exists() {
        resolve_inflight(load_manifest(&man)?)?
    } else {
        Obj::of(vec![("files", Value::Object(Obj::new())), ("keys", Value::Object(Obj::new()))])
    };
    if to == "stock" {
        refuse_unreadable_schemas(&base)?;
    }
    for (sp, info) in obj_ref(&base, "files")?.iter() {
        let p = PathBuf::from(sp);
        let info = match info {
            Value::Object(o) => o,
            _ => return Err(not_a(sp, "an object", info)),
        };
        if info.get("existed").and_then(Value::as_bool).unwrap_or(false) {
            let b = sys::read_bytes(&sys::state().join("baseline").join("files").join(ostr(info, "backup")?))?;
            sys::atomic_write(&p, &b)?;
            print(&format!("  restored {}", sys::s(&p)))?;
        } else if p.exists() {
            sys::unlink(&p)?;
            print(&format!("  removed  {}", sys::s(&p)))?;
        }
    }
    let empty = Obj::new();
    let shared = match base.get("shared") {
        Some(Value::Object(o)) => o,
        _ => &empty,
    };
    for (sp, rec) in shared.iter() {
        let p = PathBuf::from(sp);
        if !p.exists() {
            continue;
        }
        let Value::Object(rec) = rec else { continue };
        let Some(mut t) = sys::uread(&p)? else { continue };
        let kind = ostr(rec, "kind")?;
        let wrote = match rec.get("wrote") {
            Some(Value::Object(o)) => o.clone(),
            _ => Obj::new(),
        };
        let existed = rec.get("existed").and_then(Value::as_bool).unwrap_or(false);
        if kind == "block" {
            t = text::strip_block(&t);
        } else if kind == "conf" || kind == "keyfile" {
            let group = rec.get("group").and_then(value_text).unwrap_or_default();
            for (k, v) in obj_ref(rec, "orig")?.iter() {
                let k = k.clone();
                let now = if kind == "conf" { text::conf_value(&t, &k) } else { text::kf_get(&t, &group, &k) };
                if let Some(w) = wrote.get(&k) {
                    if !json::same(&string_or_null(now.clone()), w) {
                        print(&format!("  kept     {}: {k} (changed since the theme set it)", sys::s(&p)))?;
                        continue;
                    }
                }
                let v = match v {
                    Value::Null => None,
                    other => Some(value_text(other).unwrap_or_default()),
                };
                t = if kind == "conf" {
                    match v {
                        None => text::conf_unset(&t, &k),
                        Some(v) => text::conf_set_text(&t, &k, &v),
                    }
                } else {
                    match v {
                        None => kf(text::kf_remove(&t, &group, &k), &p, &t),
                        Some(v) => kf(text::kf_set(&t, &group, &k, &v), &p, &t),
                    }
                };
            }
        } else if kind == "json" {
            for (k, v) in obj_ref(rec, "orig")?.iter() {
                let k = k.clone();
                if let Some(w) = wrote.get(&k) {
                    let now = text::json_get(&t, &k).unwrap_or(Value::Null);
                    if !json::same(&now, w) {
                        print(&format!("  kept     {}: {k} (changed since the theme set it)", sys::s(&p)))?;
                        continue;
                    }
                }
                let v = match v {
                    Value::Null => None,
                    other => Some(other),
                };
                match text::json_set(&t, &k, v) {
                    Ok(n) => t = n,
                    Err(_) => {
                        print(&format!("  kept     {}: not JSON any more, left as it is", sys::s(&p)))?;
                        break;
                    }
                }
            }
            if !existed && matches!(t.trim(), "" | "{}") {
                t = String::new();
            }
        } else if kind == "list" {
            let group = ostr(rec, "group")?;
            let key = ostr(rec, "key")?;
            let cur = text::kf_items(text::kf_get(&t, &group, &key).as_deref());
            let added: Vec<String> = match rec.get("added") {
                Some(Value::Array(a)) => a.iter().filter_map(|v| v.as_str().map(String::from)).collect(),
                _ => Vec::new(),
            };
            let keep: Vec<String> = cur.into_iter().filter(|x| !added.contains(x)).collect();
            t = if keep.is_empty() {
                kf(text::kf_remove(&t, &group, &key), &p, &t)
            } else {
                kf(text::kf_set(&t, &group, &key, &text::kf_join(&keep)), &p, &t)
            };
        }
        if !existed && t.trim().is_empty() {
            sys::unlink(&p)?;
            print(&format!("  removed  {}", sys::s(&p)))?;
        } else {
            sys::atomic_write(&p, t.as_bytes())?;
            print(&format!("  cleaned  {}", sys::s(&p)))?;
        }
    }
    let wrote = match base.get("wrote") {
        Some(Value::Object(o)) => o.clone(),
        _ => Obj::new(),
    };
    let base_keys = obj_ref(&base, "keys")?;
    let mut keys: IndexMap<String, Option<String>> = IndexMap::new();
    for (k, v) in base_keys.iter() {
        let k = k.clone();
        if k == "/org/gnome/Ptyxis/profile-uuids" || k == "/org/gnome/Ptyxis/default-profile-uuid" {
            continue;
        }
        keys.insert(k, value_text(v));
    }
    for k in keys.keys().cloned().collect::<Vec<_>>() {
        if let Some(w) = wrote.get(&k) {
            if dconf_read(&k)? != value_text(w) {
                print(&format!("  kept     {k} (changed since the theme set it)"))?;
                keys.shift_remove(&k);
                if k == format!("{MK}/custom-keybindings") {
                    let before = base_keys.get(&k).and_then(value_text);
                    let had = if before.is_some() { parse_gv_list(before.as_deref()) } else { Vec::new() };
                    if !had.contains(&picker_path()) {
                        let rest: Vec<String> =
                            parse_gv_list(dconf_read(&k)?.as_deref()).into_iter().filter(|x| *x != picker_path()).collect();
                        dconf_write(&k, Some(&gv_list(&rest)))?;
                    }
                }
            }
        }
    }
    if to == "stock" {
        for k in STOCK_KEYS {
            // read whether or not it is kept
            let v = dconf_read(k)?;
            if !keys.contains_key(&k.to_string()) {
                keys.insert(k.to_string(), v);
            }
        }
    }
    for (k, v) in &keys {
        if k == "/org/gnome/shell/enabled-extensions" {
            continue;
        }
        if let Some(v) = v {
            dconf_write(k, Some(v))?;
            print(&format!("  restored {k} = {v}"))?;
            continue;
        }
        dconf_write(k, None)?;
        if to != "stock" {
            print(&format!("  reset    {k}"))?;
            continue;
        }
        let (schema, path, name) = key_schema(k);
        let up = upstream_default(&schema, &name)?;
        let eff = gsettings_get(&schema, &name, path.as_deref())?;
        match (up, eff) {
            (Some(up), Some(eff)) if up.replace(' ', "") != eff.replace(' ', "").replace("@as", "") => {
                let up = if up.replace(' ', "") == "[]" { "@as []".to_string() } else { up };
                match dconf_write(k, Some(&up)) {
                    Ok(()) => print(&format!("  stock    {k} = {up}  (image default was {eff})"))?,
                    Err(e) if e.kind == Kind::CommandFailed => print(&format!("  reset    {k}  (could not write upstream {up})"))?,
                    Err(e) => return Err(e),
                }
            }
            _ => print(&format!("  reset    {k}"))?,
        }
    }
    let ek = "/org/gnome/shell/enabled-extensions";
    if base_keys.contains(ek) {
        let before = base_keys.get(ek).and_then(value_text);
        let now = dconf_read(ek)?;
        let w = wrote.get(ek).map(value_text);
        if now.is_some() && w.is_some() && !gv_equal(now.as_deref(), w.clone().flatten().as_deref()) {
            let had = before.as_ref().map(|b| parse_gv_list(Some(b)));
            let drop = had.as_ref().is_some_and(|h| !h.contains(&EXT_UUID.to_string()));
            let keep: Vec<String> = parse_gv_list(now.as_deref()).into_iter().filter(|x| !(drop && x == EXT_UUID)).collect();
            dconf_write(ek, Some(&gv_list(&keep)))?;
            print(&format!(
                "  kept     {ek} (changed since the theme set it){}",
                if drop { format!(", without {EXT_UUID}") } else { String::new() }
            ))?;
        } else {
            dconf_write(ek, before.as_deref())?;
        }
    }
    let eff = parse_gv_list(gsettings_get("org.gnome.shell", "enabled-extensions", None)?.as_deref());
    if to == "stock" && eff.contains(&EXT_UUID.to_string()) {
        let rest: Vec<String> = eff.into_iter().filter(|x| x != EXT_UUID).collect();
        dconf_write("/org/gnome/shell/enabled-extensions", Some(&gv_list(&rest)))?;
        print(&format!("  disabled {EXT_UUID}"))?;
    }
    let st = sys::state();
    // a baseline that is not there, or will not go, stops nothing
    let _ = std::fs::remove_dir_all(st.join("baseline"));
    sys::unlink_missing_ok(&st.join("current.json"))?;
    sys::unlink_missing_ok(&st.join("notice.json"))?;
    sys::unlink_missing_ok(&st.join("init.pending"))?;
    let stamp = Obj::of(vec![("result", json::s("reverted")), ("to", json::s(to)), ("at", json::s(&sys::now_iso()))]);
    sys::atomic_write(&st.join("init.json"), Value::Object(stamp).to_string().as_bytes())?;
    reload_running()?;
    print(&format!("pulsar-theme: reverted to {}", if to == "stock" { "stock GNOME" } else { "the image defaults" }))?;
    Ok(())
}

fn reload_running() -> Result<()> {
    let d = sys::run(&["pkill", "-USR2", "-x", "btop"], Io::Capture, Io::Capture, None);
    if let Err(e) = d {
        return Err(e)
    }
    Ok(())
}

// --------------------------------------------------------- extension ----

thread_local! {
    static EXT_STATE: RefCell<Option<Option<(i64, bool, bool)>>> = const { RefCell::new(None) };
    static EXT_HELD: RefCell<bool> = const { RefCell::new(false) };
}

/// The glass state gtk4 was last written for
fn window_glass_written() -> Option<bool> {
    let t = sys::read_text_lossy(&sys::config().join("gtk-4.0").join("gtk.css"), false).ok()?;
    let i = t.find(GLASS_MARK)?;
    Some(t[i + GLASS_MARK.len()..].starts_with("on"))
}

/// Whether gtk3's managed block was last written suspended for High Contrast
fn gtk3_hc_written() -> Option<bool> {
    let t = sys::read_text_lossy(&sys::config().join("gtk-3.0").join("gtk.css"), false).ok()?;
    if !t.contains(text::MARK_BEGIN) {
        return None;
    }
    Some(t.contains(GTK3_HC_MARK))
}

fn high_contrast() -> Result<bool> {
    Ok(gsettings_get("org.gnome.desktop.a11y.interface", "high-contrast", None)?.as_deref() == Some("true"))
}

fn ext_turned_off() -> Result<bool> {
    Ok(parse_gv_list(gsettings_get("org.gnome.shell", "disabled-extensions", None)?.as_deref()).contains(&EXT_UUID.to_string()))
}

/// (state, error text non-empty, enabled) from the Shell's
/// GetExtensionInfo, asked once per run; None when no Shell answers
// GNOME Shell's ExtensionState (js/misc/extensionUtils.js): the two a
// failed load leaves (3 error, 4 out of date), and the ones it passes
// through while loading. 3 is also the state loadExtension starts from
// ("Default to error, we set success as the last step", GNOME 51), held
// while extension.js is imported; only logExtensionError fills in
// 'error', so a 3 with an empty 'error' is a load still under way. 6
// (initialized) is on the way to enabled, or where a disabled extension
// stays; the reply's 'enabled' tells the two apart.
//
// PULSAR_THEME_FAKE_SHELL_EXT names a file holding the Shell's reply, for
// the tests; with the fake dconf and no such file, no Shell answers.
fn ext_info() -> Result<Option<(i64, bool, bool)>> {
    if let Some(v) = EXT_STATE.with(|s| *s.borrow()) {
        return Ok(v);
    }
    let out = if let Some(f) = std::env::var_os("PULSAR_THEME_FAKE_SHELL_EXT").filter(|v| !v.is_empty()) {
        match sys::read_text_lossy(Path::new(&f), false) {
            Ok(_) => Some(sys::read_text(Path::new(&f))?),
            Err(_) => None,
        }
    } else if fake().is_some() {
        None
    } else {
        gdbus(&[EXT_UUID], Some(("org.gnome.Shell.Extensions", "/org/gnome/Shell/Extensions", "org.gnome.Shell.Extensions.GetExtensionInfo")))?
    };
    let out = out.unwrap_or_default();
    let state = regex::Regex::new(r"'state': <(\d+)(?:\.\d*)?>").unwrap();
    let info = state.captures(&out).map(|m| {
        let err = regex::Regex::new(r#"'error': <(['"])(.)"#).unwrap();
        let en = regex::Regex::new(r"'enabled': <(true|false)>").unwrap();
        let e = err.captures(&out).is_some_and(|c| c[2] != c[1]);
        let enabled = en.captures(&out).is_none_or(|c| &c[1] == "true");
        let n: i64 = m[1].parse().unwrap_or(i64::MAX);
        (n, e, enabled)
    });
    EXT_STATE.with(|s| *s.borrow_mut() = Some(info));
    Ok(info)
}

fn ext_loading(info: Option<(i64, bool, bool)>) -> bool {
    match info {
        None => false,
        Some((st, err, enabled)) => st == 8 || (st == 3 && !err) || (st == 6 && enabled),
    }
}

/// Whether the Shell tried to load the extension and could not (an error
/// in it, or a GNOME it does not declare). Then nothing draws the glass
/// behind GTK's clear windows, and they would show the desktop through.
/// A 3 still without an error is a load under way, not a failure, unless
/// it held through the whole of await_shell.
fn ext_broken() -> Result<bool> {
    Ok(match ext_info()? {
        Some((st, err, _)) if st == 3 || st == 4 => st != 3 || err || EXT_HELD.with(|h| *h.borrow()),
        _ => false,
    })
}

/// At login, wait for the extension to settle
pub fn await_shell() -> Result<()> {
    let timeout: f64 = match std::env::var_os("PULSAR_THEME_SHELL_WAIT") {
        Some(v) if !v.is_empty() => {
            let v = v.to_string_lossy();
            v.trim().parse::<f64>().ok().ok_or_else(|| Error::bad_value(format!("PULSAR_THEME_SHELL_WAIT must be a number of seconds, found {}", text::quote(&v))))?
        }
        _ => 60.0,
    };
    // seconds compared as numbers: an infinite or NaN timeout never ends,
    // a negative one has already
    let started = std::time::Instant::now();
    loop {
        EXT_STATE.with(|s| *s.borrow_mut() = None);
        let info = ext_info()?;
        if info.is_some() && !ext_loading(info) {
            return Ok(());
        }
        if started.elapsed().as_secs_f64() >= timeout {
            if info.is_some_and(|i| i.0 == 3) {
                EXT_HELD.with(|h| *h.borrow_mut() = true);
            }
            return Ok(());
        }
        std::thread::sleep(std::time::Duration::from_secs(1));
    }
}

/// Whether the Glow effect is on, as window_glass() reads the rest: the
/// Shell extension's switch, not high contrast, and the extension actually
/// running. The Shell half follows the extension live; this is GTK's half.
fn glow_on() -> Result<bool> {
    let sid = "org.gnome.shell.extensions.pulsar-theme";
    if gsettings_get(sid, "glow", None)?.as_deref() != Some("true") {
        return Ok(false);
    }
    if high_contrast()? {
        return Ok(false);
    }
    if gsettings_get("org.gnome.shell", "disable-user-extensions", None)?.as_deref() == Some("true") {
        return Ok(false);
    }
    if ext_turned_off()? || ext_broken()? {
        return Ok(false);
    }
    Ok(gsettings_get("org.gnome.shell", "enabled-extensions", None)?.unwrap_or_default().contains(&format!("'{EXT_UUID}'")))
}

/// Whether GTK windows go translucent: only while the Shell extension is
/// enabled and would draw its blur behind them -- Glass and Glass windows
/// on, high contrast off. Otherwise translucent windows would show the
/// desktop sharp. Off when the extension's schema is not installed, and
/// when the Shell failed to load it (ext_broken).
fn window_glass() -> Result<bool> {
    let sid = "org.gnome.shell.extensions.pulsar-theme";
    if gsettings_get(sid, "glass", None)?.as_deref() != Some("true") || gsettings_get(sid, "window-glass", None)?.as_deref() != Some("true") {
        return Ok(false);
    }
    if high_contrast()? {
        return Ok(false);
    }
    if gsettings_get("org.gnome.shell", "disable-user-extensions", None)?.as_deref() == Some("true") {
        return Ok(false);
    }
    if ext_turned_off()? || ext_broken()? {
        return Ok(false);
    }
    Ok(gsettings_get("org.gnome.shell", "enabled-extensions", None)?.unwrap_or_default().contains(&format!("'{EXT_UUID}'")))
}

// ------------------------------------------------------------- targets ----

#[derive(Clone, Copy, PartialEq)]
pub enum Target {
    Scheme,
    Gtk4,
    Gtk3,
    Ptyxis,
    SourceView,
    Wallpaper,
    Shell,
    Btop,
    Flatpak,
    Agents,
}

pub const TARGETS: [Target; 10] = [
    Target::Scheme,
    Target::Gtk4,
    Target::Gtk3,
    Target::Ptyxis,
    Target::SourceView,
    Target::Wallpaper,
    Target::Shell,
    Target::Btop,
    Target::Flatpak,
    Target::Agents,
];

const FLATPAK_ITEMS: [&str; 2] = ["xdg-config/gtk-4.0:ro", "xdg-config/gtk-3.0:ro"];

impl Target {
    pub fn name(&self) -> &'static str {
        match self {
            Target::Scheme => "scheme",
            Target::Gtk4 => "gtk4",
            Target::Gtk3 => "gtk3",
            Target::Ptyxis => "ptyxis",
            Target::SourceView => "gtksourceview",
            Target::Wallpaper => "wallpaper",
            Target::Shell => "shell",
            Target::Btop => "btop",
            Target::Flatpak => "flatpak",
            Target::Agents => "agents",
        }
    }

    fn desc(&self) -> &'static str {
        match self {
            Target::Scheme => "color-scheme + libadwaita system accent",
            Target::Gtk4 => "libadwaita CSS variables in gtk-4.0/gtk.css",
            Target::Gtk3 => "adw-gtk3 / Adwaita named colors in gtk-3.0/gtk.css",
            Target::Ptyxis => "Ptyxis palette file + palette key on every profile",
            Target::SourceView => "GtkSourceView 5 scheme + GNOME Text Editor style-scheme",
            Target::Wallpaper => "desktop + lock-screen background (light/dark pair)",
            Target::Shell => "GNOME Shell stylesheet via the pulsar-theme extension",
            Target::Btop => "btop theme + color_theme in btop.conf",
            Target::Flatpak => "let Flatpak apps read the host gtk.css (global user override)",
            Target::Agents => "coding agents (Claude Code, Gemini CLI, opencode) use the terminal's colors",
        }
    }

    fn live(&self) -> &'static str {
        match self {
            Target::Scheme => "live everywhere (Shell, GTK4, Flatpaks via portal)",
            Target::Gtk4 => "new windows only: GTK reads gtk.css once at startup",
            Target::Gtk3 => "new windows only",
            Target::Ptyxis => "live (Ptyxis watches its settings)",
            Target::SourceView => "live for the key; new scheme files need an app restart",
            Target::Wallpaper => "live",
            Target::Shell => "live (extension watches the file)",
            Target::Btop => "live (SIGUSR2 reloads btop)",
            Target::Flatpak => "per app launch",
            Target::Agents => "next time the agent starts",
        }
    }

    pub fn default(&self) -> bool {
        true
    }

    pub fn available(&self) -> bool {
        match self {
            // a ptyxis on PATH, or the image's
            Target::Ptyxis => {
                which::which("ptyxis").is_ok() || Path::new("/usr/bin/ptyxis").exists()
            }
            Target::Agents => !agents_plan("dark").is_empty(),
            _ => true,
        }
    }

    pub fn apply(&self, tx: &mut Transaction, theme: &mut Theme, vm: &str) -> Result<()> {
        match self {
            Target::Scheme => apply_scheme(tx, theme, vm)?,
            Target::Gtk4 => apply_gtk4(tx, theme, vm)?,
            Target::Gtk3 => apply_gtk3(tx, theme, vm)?,
            Target::Ptyxis => apply_ptyxis(tx, theme, vm)?,
            Target::SourceView => apply_sourceview(tx, theme)?,
            Target::Wallpaper => apply_wallpaper(tx, theme, vm)?,
            Target::Shell => apply_shell(tx, theme, vm)?,
            Target::Btop => apply_btop(tx, theme, vm)?,
            Target::Flatpak => apply_flatpak(tx)?,
            Target::Agents => apply_agents(tx, theme, vm)?,
        }
        Ok(())
    }
}

pub fn current_scheme() -> Result<String> {
    let v = gsettings_get("org.gnome.desktop.interface", "color-scheme", None)?.unwrap_or_default();
    Ok(if v.contains("dark") { "dark" } else { "light" }.into())
}

fn css_comment(s: &str) -> String {
    s.replace("*/", "* /")
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}

/// Dark Style is the user's switch. A two-variant theme follows it and
/// never writes it; only a theme with one variant, or an explicit
/// --variant, has a scheme to insist on.
fn apply_scheme(tx: &mut Transaction, theme: &Theme, vm: &str) -> Result<()> {
    let mode = if vm == "both" && theme.both() {
        current_scheme()?
    } else {
        let m = if vm == "both" { theme.prefer.clone() } else { vm.to_string() };
        tx.set("/org/gnome/desktop/interface/color-scheme", Some(gv_str(if m == "dark" { "prefer-dark" } else { "default" })));
        m
    };
    let v = theme.variant(if theme.has(&mode) { &mode } else { &theme.prefer })?;
    tx.set("/org/gnome/desktop/interface/accent-color", Some(gv_str(&v.gnome_accent)));
    Ok(())
}

fn apply_gtk4(tx: &mut Transaction, theme: &mut Theme, vm: &str) -> Result<()> {
    let glass = window_glass()?;
    let glow = glow_on()?;
    for v in theme.variants.iter_mut() {
        v.window_glass = glass;
        v.glow = glow;
    }
    let wrap = |m: Option<&str>, body: String| match m {
        None => body,
        Some(m) => format!("@media (prefers-color-scheme: {m}) {{\n{body}}}\n"),
    };
    let block = format!(
        "/* {} */\n/* {GLASS_MARK}{} */\n{}{}{}",
        css_comment(&theme.name),
        if glass { "on" } else { "off" },
        theme::variant_blocks(theme, vm, "gtk4.css", &wrap)?,
        theme::sheet_glass_blocks(theme, vm)?,
        theme::high_contrast_block(glass, glow),
    );
    let dir = sys::config().join("gtk-4.0");
    if glass {
        tx.write(&dir.join(theme::BACKDROP_SVG), theme::backdrop_svg(theme).into_bytes());
    }
    let p = dir.join("gtk.css");
    let Some(old) = sys::uread(&p)? else { return Ok(()) };
    tx.edit(&p, &text::managed(&old, &block), undo("block"));
    Ok(())
}

/// GTK3 has no media queries: it gets the variant for the scheme in effect
/// NOW. A later Dark Style flip is caught by the Shell extension, which
/// runs follow-scheme to redo just this target.
fn apply_gtk3(tx: &mut Transaction, theme: &mut Theme, vm: &str) -> Result<()> {
    if high_contrast()? {
        // High Contrast: suspend Pulsar's GTK 3 color overrides inside the
        // managed block and leave gtk-theme alone so GTK 3 stays on its
        // HighContrast theme. Turning High Contrast off invokes window-glass,
        // which restores the themed block and adw-gtk3.
        let p = sys::config().join("gtk-3.0").join("gtk.css");
        if let Some(old) = sys::uread(&p)? {
            let m = text::managed(&old, &format!("{GTK3_HC_MARK}\n"));
            tx.edit(&p, &m, undo("block"));
        }
        return Ok(());
    }
    let mode = if vm == "both" { if theme.both() { current_scheme()? } else { theme.prefer.clone() } } else { vm.to_string() };
    let mode = if theme.has(&mode) { mode } else { theme.prefer.clone() };
    let glow = glow_on()?;
    let glass = window_glass()?;
    let v = theme.variant_mut(&mode)?;
    v.glow = glow;
    v.window_glass = glass;
    let block = theme::render_tpl(&theme::need_template("gtk3.css")?, &theme.variant(&mode)?.ctx(), "gtk3.css")?;
    let p = sys::config().join("gtk-3.0").join("gtk.css");
    if let Some(old) = sys::uread(&p)? {
        let m = text::managed(&old, &format!("/* {} ({mode}) */\n{block}", css_comment(&theme.name)));
        tx.edit(&p, &m, undo("block"));
    }
    if [sys::data(), PathBuf::from("/usr/share")].iter().any(|d| d.join("themes").join("adw-gtk3").is_dir()) {
        tx.set(
            "/org/gnome/desktop/interface/gtk-theme",
            Some(gv_str(if mode == "dark" { "adw-gtk3-dark" } else { "adw-gtk3" })),
        );
    }
    Ok(())
}

fn apply_ptyxis(tx: &mut Transaction, theme: &Theme, vm: &str) -> Result<()> {
    let pid = format!("pulsar-{}", theme.slug);
    let mut lines = vec!["[Palette]".to_string(), format!("Name={}", theme.name), String::new()];
    let modes: [String; 2] = if vm == "both" && theme.both() {
        ["light".into(), "dark".into()]
    } else {
        let m = if vm == "both" { theme.prefer.clone() } else { vm.to_string() };
        [m.clone(), m]
    };
    for (section, m) in ["Light", "Dark"].iter().zip(modes.iter()) {
        lines.push(format!("[{section}]"));
        let r = theme::render_tpl(&theme::need_template("ptyxis.palette")?, &theme.variant(m)?.ctx(), "ptyxis.palette")?;
        lines.push(r.trim_end().to_string());
        lines.push(String::new());
    }
    tx.write(&sys::data().join("org.gnome.Ptyxis").join("palettes").join(format!("{pid}.palette")), lines.join("\n").into_bytes());
    let mut uuids = parse_gv_list(dconf_read("/org/gnome/Ptyxis/profile-uuids")?.as_deref());
    if uuids.is_empty() {
        // a new profile's uuid, as Ptyxis writes them: 32 hex digits
        let u = uuid::Uuid::new_v4().simple().to_string();
        uuids = vec![u.clone()];
        tx.set("/org/gnome/Ptyxis/profile-uuids", Some(format!("[{}]", gv_str(&u))));
        tx.set("/org/gnome/Ptyxis/default-profile-uuid", Some(gv_str(&u)));
    }
    // Glass windows: the terminal's background goes translucent over the
    // blur the Shell extension draws behind the window. Only a profile at
    // the default or at our own value (0.85 is what earlier releases set,
    // still ours to move): an opacity the user picked is theirs. Compared
    // as numbers: dconf reads 0.80 back as 0.80000000000000004.
    let glass = window_glass()?;
    let opacity = format!("{:?}", theme::GLASS_GROUND);
    for u in &uuids {
        tx.set(&format!("/org/gnome/Ptyxis/Profiles/{u}/palette"), Some(gv_str(&pid)));
        let key = format!("/org/gnome/Ptyxis/Profiles/{u}/opacity");
        let raw = dconf_read(&key)?;
        let cur = match raw.as_deref() {
            None | Some("") => Some(1.0),
            Some(s) => s.trim().parse::<f64>().ok(),
        };
        if let Some(cur) = cur {
            if [1.0, theme::GLASS_GROUND, 0.85].iter().any(|v| (cur - v).abs() < 1e-6) {
                tx.set(&key, Some(if glass { opacity.clone() } else { "1.0".into() }));
            }
        }
    }
    // Ptyxis ships interface-style='dark' regardless of the desktop; a
    // two-variant theme only follows the Dark Style toggle with 'system'.
    let style = if vm == "both" && theme.both() { "system".to_string() } else if vm == "both" { theme.prefer.clone() } else { vm.to_string() };
    tx.set("/org/gnome/Ptyxis/interface-style", Some(gv_str(&style)));
    Ok(())
}

fn apply_sourceview(tx: &mut Transaction, theme: &Theme) -> Result<()> {
    // Always stage styles and keyfile for Flatpak GNOME Text Editor (a core
    // Pulsar app) even before it has been launched once, so it opens themed on
    // first login.
    let flat = sys::home().join(".var").join("app").join("org.gnome.TextEditor");
    let dirs = vec![
        sys::data().join("gtksourceview-5").join("styles"),
        flat.join("data").join("gtksourceview-5").join("styles"),
    ];
    let base = format!("pulsar-{}", theme.slug);
    let modes: Vec<String> = if theme.both() { vec!["light".into(), "dark".into()] } else { vec![theme.prefer.clone()] };
    let glass = window_glass()?;
    for m in &modes {
        let v = theme.variant(m)?;
        let sid = if m == "light" || !theme.both() { base.clone() } else { format!("{base}-dark") };
        let (raised, ground) = (v["background_raised"].hex(), v["background"].hex());
        let mut ctx = v.ctx();
        ctx.insert("id".into(), sid.clone());
        ctx.insert("text_bg".into(), if glass { format!("{ground}00") } else { ground.clone() });
        ctx.insert("line_bg".into(), if glass { format!("{raised}59") } else { raised.clone() });
        let nm = format!("{}{}", theme.name, if sid.ends_with("-dark") && theme.both() { " Dark" } else { "" });
        ctx.insert("name".into(), xml_escape(&nm));
        ctx.insert("author".into(), xml_escape(if theme.author.is_empty() { "pulsar-theme" } else { &theme.author }));
        ctx.insert(
            "pair".into(),
            if theme.both() { if m == "light" { format!("{base}-dark") } else { base.clone() } } else { sid.clone() },
        );
        ctx.insert("pair_key".into(), if m == "light" { "dark-variant" } else { "light-variant" }.into());
        let xml = theme::render_tpl(&theme::need_template("gtksourceview.xml")?, &ctx, "gtksourceview.xml")?;
        for d in &dirs {
            tx.write(&d.join(format!("{sid}.xml")), xml.clone().into_bytes());
        }
    }
    tx.set("/org/gnome/TextEditor/style-scheme", Some(gv_str(&base)));
    let kf = flat.join("config").join("glib-2.0").join("settings").join("keyfile");
    if let Some(old) = sys::uread(&kf)? {
        match text::kf_set(&old, "org/gnome/TextEditor", "style-scheme", &gv_str(&base)) {
            Ok(t) => tx.edit(&kf, &t, undo_keys("keyfile", Some("org/gnome/TextEditor"), &["style-scheme"])),
            Err(e) => eprint(&format!("pulsar-theme: {}: {e}; leaving it alone", sys::s(&kf))),
        }
    }
    Ok(())
}

fn pick(l: &[PathBuf], i: i64) -> Option<PathBuf> {
    if l.is_empty() {
        return None;
    }
    let n = l.len() as i64;
    Some(l[(((i % n) + n) % n) as usize].clone())
}

/// Path.as_uri()
fn as_uri(p: &Path) -> Result<String> {
    let s = sys::s(p);
    if !p.is_absolute() {
        return Err(Error::failed(format!("{s} is not an absolute path, so it has no file:// address")));
    }
    let (root, tail) = if s.starts_with("//") && !s.starts_with("///") { ("//", &s[2..]) } else { ("/", &s[1..]) };
    let mut out = format!("file://{root}");
    for b in tail.bytes() {
        if b.is_ascii_alphanumeric() || b"_.-~/".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    Ok(out)
}

fn wallpaper_index_of(st: &Obj, slug: &str) -> Result<i64> {
    Ok(if st.get("theme").and_then(value_text).as_deref() == Some(slug) {
        match st.get("wallpaper_index") {
            None => 0,
            Some(Value::Number(n)) if !n.is_f64() => n.as_i64().unwrap_or(0),
            Some(Value::Bool(b)) => *b as i64,
            Some(v) => return Err(current_not_a("wallpaper_index", "a whole number", v)),
        }
    } else {
        0
    })
}

/// Renders are build output; an image built with --no-wallpapers has none,
/// and pointing GNOME at a missing file shows a grey desktop: then the
/// brand pair, for the modes the theme has (a dark-only theme keeps a dark
/// desktop when Dark Style is flipped from Settings). Pinned to one mode
/// (--variant, or a one-mode theme), both wallpapers are that mode's. No
/// org.gnome.desktop.screensaver write: GNOME 50's unlock dialog blurs the
/// desktop background and never reads that key.
fn apply_wallpaper(tx: &mut Transaction, theme: &mut Theme, vm: &str) -> Result<()> {
    let idx = wallpaper_index_of(&current_state()?, &theme.slug)?;
    let have = |m: usize| -> Vec<PathBuf> { theme.wallpapers[m].iter().filter(|w| w.exists()).cloned().collect() };
    let mut h = [have(0), have(1)];
    if h[0].is_empty() && h[1].is_empty() {
        h = [0, 1].map(|i| {
            let b = PathBuf::from(BRAND_WALLPAPER[i]);
            let m = if i == 0 { "dark" } else { "light" };
            if b.exists() && theme.has(m) {
                vec![b]
            } else {
                Vec::new()
            }
        });
    }
    theme.wallpapers = h;
    let mut dark = pick(&theme.wallpapers[0], idx).or_else(|| pick(&theme.wallpapers[1], idx));
    let mut light = pick(&theme.wallpapers[1], idx).or_else(|| dark.clone());
    if vm == "dark" || vm == "light" {
        let w = pick(theme.wallpapers(vm), idx).or_else(|| dark.clone());
        light = w.clone();
        dark = w;
    }
    let Some(dark) = dark else { return Ok(()) };
    let light = light.unwrap();
    tx.set("/org/gnome/desktop/background/picture-uri", Some(gv_str(&as_uri(&light)?)));
    tx.set("/org/gnome/desktop/background/picture-uri-dark", Some(gv_str(&as_uri(&dark)?)));
    tx.set("/org/gnome/desktop/background/picture-options", Some(gv_str("zoom")));
    let bg = theme.variant(&theme.prefer)?["background_deep"].hex();
    tx.set("/org/gnome/desktop/background/primary-color", Some(gv_str(&bg)));
    Ok(())
}

fn apply_shell(tx: &mut Transaction, theme: &Theme, vm: &str) -> Result<()> {
    for scheme in ["dark", "light"] {
        let mode = if vm == "both" && theme.has(scheme) {
            scheme.to_string()
        } else if vm == "both" {
            theme.prefer.clone()
        } else {
            vm.to_string()
        };
        let ctx = theme.variant(&mode)?.ctx();
        let mut css = theme::render_tpl(&theme::need_template("gnome-shell.css")?, &ctx, "gnome-shell.css")?;
        css.push('\n');
        css.push_str(&theme::render_tpl(&theme::need_template("gnome-shell-glow.css")?, &ctx, "gnome-shell-glow.css")?);
        tx.write(
            &sys::state().join("shell").join(format!("gnome-shell-{scheme}.css")),
            format!("/* {} ({mode}) */\n{css}", css_comment(&theme.name)).into_bytes(),
        );
    }
    // A theme with one mode (or one pinned with --variant) has nothing for
    // Dark Style to swap to: the extension greys the Quick Settings toggle
    // out while this file names the mode in effect. A file, not a key: the
    // extension already watches this directory, and it costs no dconf
    // write. Revert and a two-mode theme remove it. Then enable the
    // extension, unless the user switched it off: that choice is theirs,
    // and re-adding it to enabled-extensions would not turn it back on
    // anyway (disabled-extensions wins) -- only confuse window_glass().
    let lock = sys::state().join("shell").join(ONE_MODE);
    if vm == "both" && theme.both() {
        if lock.exists() {
            tx.remove(&lock);
        }
    } else {
        let mode = if vm == "both" { theme.prefer.clone() } else { vm.to_string() };
        let o = Obj::of(vec![("mode", json::s(&mode)), ("name", json::s(&theme.name)), ("pinned", Value::Bool(theme.both()))]);
        tx.write(&lock, format!("{}\n", Value::Object(o)).into_bytes());
    }
    let eff = gsettings_get("org.gnome.shell", "enabled-extensions", None)?;
    let list = parse_gv_list(eff.as_deref());
    if !list.contains(&EXT_UUID.to_string()) && !ext_turned_off()? {
        let mut l = list;
        l.push(EXT_UUID.into());
        tx.set("/org/gnome/shell/enabled-extensions", Some(format!("[{}]", l.iter().map(|x| gv_str(x)).collect::<Vec<_>>().join(", "))));
    }
    Ok(())
}

/// btop has one theme file and no light/dark notion, so like GTK3 it is
/// written for the scheme in effect and follow-scheme redoes it on a flip.
/// (Its built-in TTY theme would follow the terminal for free, but draws
/// its labels in ANSI white, pale gray on a light palette.) No painted
/// background: the terminal's own ground is right.
fn apply_btop(tx: &mut Transaction, theme: &Theme, vm: &str) -> Result<()> {
    let conf = sys::config().join("btop").join("btop.conf");
    let mode = if vm == "both" { if theme.both() { current_scheme()? } else { theme.prefer.clone() } } else { vm.to_string() };
    let mode = if theme.has(&mode) { mode } else { theme.prefer.clone() };
    let path = sys::config().join("btop").join("themes").join(format!("pulsar-{}.theme", theme.slug));
    let r = theme::render_tpl(&theme::need_template("btop.theme")?, &theme.variant(&mode)?.ctx(), "btop.theme")?;
    // btop.conf is text: a theme file whose path is not UTF-8 can't be
    // named in it
    let Some(named) = path.to_str() else {
        eprint(&format!("pulsar-theme: {} is not UTF-8; leaving btop alone", sys::s(&path)));
        return Ok(());
    };
    let Some(mut t) = sys::uread(&conf)? else { return Ok(()) };
    tx.write(&path, r.into_bytes());
    t = text::conf_set_text(&t, "color_theme", &format!("\"{named}\""));
    t = text::conf_set_text(&t, "theme_background", "False");
    tx.edit(&conf, &t, undo_keys("conf", None, &["color_theme", "theme_background"]));
    tx.hook(
        "signal btop",
        Box::new(|| sys::run(&["pkill", "-USR2", "-x", "btop"], Io::Inherit, Io::Inherit, None).map(|_| ())),
    );
    Ok(())
}

fn flatpak_global() -> PathBuf {
    sys::data().join("flatpak").join("overrides").join("global")
}

/// On by default: most of the desktop's own apps (Calculator, Calendar,
/// Text Editor, Loupe, Papers...) are Flatpaks here, and without this they
/// keep stock colours under every theme. The grant is read-only and names
/// only the two gtk.css dirs; --without flatpak turns it off and it stays
/// off across later switches.
fn apply_flatpak(tx: &mut Transaction) -> Result<()> {
    let p = flatpak_global();
    let Some(mut t) = sys::uread(&p)? else { return Ok(()) };
    for fs in FLATPAK_ITEMS {
        match text::keyfile_list_add(&t, "Context", "filesystems", fs) {
            Ok(n) => t = n,
            Err(e) => {
                eprint(&format!("pulsar-theme: {}: {e}; leaving it alone", sys::s(&p)));
                return Ok(());
            }
        }
    }
    tx.edit(&p, &t, undo_list(&FLATPAK_ITEMS));
    Ok(())
}

/// Flatpak.remove(): take back exactly the entries the engine added
fn flatpak_remove(tx: &mut Transaction) -> Result<bool> {
    let p = flatpak_global();
    let man = sys::state().join("baseline").join("manifest.json");
    if !p.exists() || !man.exists() {
        return Ok(false);
    }
    let m = load_manifest(&man)?;
    let rec = match m.get("shared") {
        Some(Value::Object(s)) => s.get(&sys::s(&p)).cloned(),
        _ => None,
    };
    let rec = match rec {
        None | Some(Value::Null) => return Ok(false),
        Some(Value::Object(rec)) if rec.is_empty() => return Ok(false),
        Some(Value::Object(rec)) => rec,
        Some(rec) => return Err(not_a(&sys::s(&p), "an object", &rec)),
    };
    let Some(t) = sys::uread(&p)? else { return Ok(false) };
    let cur = text::kf_items(text::kf_get(&t, "Context", "filesystems").as_deref());
    let added: Vec<String> = match rec.get("added") {
        Some(Value::Array(a)) => a.iter().filter_map(|v| v.as_str().map(String::from)).collect(),
        _ => Vec::new(),
    };
    let keep: Vec<String> = cur.into_iter().filter(|x| !added.contains(x)).collect();
    let t = if keep.is_empty() {
        kf(text::kf_remove(&t, "Context", "filesystems"), &p, &t)
    } else {
        kf(text::kf_set(&t, "Context", "filesystems", &text::kf_join(&keep)), &p, &t)
    };
    let u = undo_list(&[]);
    if !rec.get("existed").and_then(Value::as_bool).unwrap_or(false) && t.trim().is_empty() {
        tx.files.insert(p.clone(), None);
        tx.shared.insert(p, u);
    } else {
        tx.edit(&p, &t, u);
    }
    Ok(true)
}

/// Terminal coding agents draw their own colors. Where one can draw with
/// the terminal's 16 ANSI colors instead, it is set to, so it wears
/// whatever Ptyxis wears -- which is this theme. Only agents that are
/// already set up here: a config file is never created for an agent
/// nobody installed.
///
///   Claude Code  ~/.claude/settings.json "theme": dark-ansi, where /config
///                has saved it since 2.1.119 (and where it beats the older
///                ~/.claude.json). Light gets Claude's own "light": its
///                light-ansi draws code in ANSI color 7, which every light
///                palette puts a shade off the background
///                (anthropics/claude-code#40905).
///   Gemini CLI   ~/.gemini/settings.json ui.theme: "ANSI"; light gets
///                "Default Light", for the same reason until checked. Only
///                where that file exists: agy shares ~/.gemini but not it.
///   opencode     theme "system", which follows the terminal in both
///                variants: opencode 2's ~/.config/opencode/cli.json
///                theme.name where it exists, else 1.x's tui.json, which 2
///                copies into cli.json on its first start.
///
/// agy needs nothing: its colorScheme defaults to "terminal". Like GTK3 it
/// is written for the scheme in effect, and follow-scheme redoes it when
/// Dark Style flips.
fn agents_plan(mode: &str) -> Vec<(PathBuf, &'static str, &'static str)> {
    let dark = mode == "dark";
    let home = sys::home();
    let config = sys::config();
    let mut out = Vec::new();
    if home.join(".claude.json").is_file() {
        out.push((home.join(".claude").join("settings.json"), "theme", if dark { "dark-ansi" } else { "light" }));
    }
    let gem = home.join(".gemini").join("settings.json");
    if gem.is_file() {
        out.push((gem, "ui.theme", if dark { "ANSI" } else { "Default Light" }));
    }
    let oc = config.join("opencode");
    if oc.is_dir() {
        if oc.join("cli.json").is_file() {
            out.push((oc.join("cli.json"), "theme.name", "system"));
        } else {
            out.push((oc.join("tui.json"), "theme", "system"));
        }
    }
    out
}

fn apply_agents(tx: &mut Transaction, theme: &Theme, vm: &str) -> Result<()> {
    let mode = if vm == "both" { if theme.both() { current_scheme()? } else { theme.prefer.clone() } } else { vm.to_string() };
    let mode = if theme.has(&mode) { mode } else { theme.prefer.clone() };
    for (path, key, value) in agents_plan(&mode) {
        let Some(t) = sys::uread(&path)? else { continue };
        let v = json::s(value);
        let new = match text::json_set(&t, key, Some(&v)) {
            Ok(n) => n,
            Err(e) => {
                eprint(&format!("pulsar-theme: {}: {e}; leaving it alone", sys::s(&path)));
                continue;
            }
        };
        let cur = text::json_get(&t, key);
        if !cur.is_some_and(|c| json::same(&c, &v)) {
            tx.edit(&path, &new, undo_keys("json", None, &[key]));
        }
    }
    Ok(())
}

// -------------------------------------------------------------- state ----

/// Current.json as it reads, whatever JSON it holds
pub fn current_state_value() -> Result<Value> {
    let p = sys::state().join("current.json");
    if !p.exists() {
        return Ok(Value::Object(Obj::new()));
    }
    Ok(load_json_file(&p)?)
}

/// What current.json holds, which must be an object
pub fn current_state() -> Result<Obj> {
    Ok(match current_state_value()? {
        Value::Object(o) => o,
        v => return Err(not_an_object(&current_json(), &v)),
    })
}

/// The manifest's `name` part, which must be there and be an object
fn part<'a>(base: &'a mut Obj, name: &str) -> Result<&'a mut Obj> {
    match base.get_mut(name) {
        Some(Value::Object(x)) => Ok(x),
        Some(v) => Err(not_a(name, "an object", v)),
        None => Err(missing(name)),
    }
}

fn st_list(st: &Obj, k: &str) -> Vec<String> {
    match st.get(k) {
        Some(Value::Array(a)) => a.iter().filter_map(value_text).collect(),
        _ => Vec::new(),
    }
}

fn st_str(st: &Obj, k: &str) -> Option<String> {
    st.get(k).and_then(value_text)
}

// ------------------------------------------------------------- config ----

const CONF_DEFAULTS: [(&str, &str); 1] = [("restart-prompt", "on")];

pub fn conf_get(k: &str) -> Result<String> {
    let conf = sys::fixed().conf.clone();
    if conf.exists() {
        for ln in sys::read_text(&conf)?.split('\n').flat_map(|l| l.split(['\r', '\x0b', '\x0c', '\x1c', '\x1d', '\x1e', '\u{85}', '\u{2028}', '\u{2029}'])) {
            let (kk, v) = ln.split_once('=').unwrap_or((ln, ""));
            if kk.trim() == k && !ln.trim_start_matches(text::is_space).starts_with('#') {
                return Ok(v.trim().to_string());
            }
        }
    }
    CONF_DEFAULTS.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string()).ok_or_else(|| Error::failed(unknown_setting(k)))
}

pub fn conf_put(k: &str, v: &str) -> Result<()> {
    let Some((k, _)) = CONF_DEFAULTS.iter().find(|(n, _)| k == *n) else {
        return Err(Error::exit(1, unknown_setting(k)));
    };
    let conf = sys::fixed().conf.clone();
    // a theme.conf that is not UTF-8 is left as it is
    let Some(old) = sys::uread(&conf)? else { return Err(Error::status(1)) };
    sys::atomic_write(&conf, text::conf_set_text(&old, k, v).as_bytes())?;
    Ok(())
}

// ------------------------------------------------------------ restart ----

// gtk.css is read once per process, so open GTK windows keep the old
// palette. The fix offered is a GRACEFUL restart only: activate the app's
// own `app.quit` (org.gtk.Actions), which is exactly what Ctrl+Q does -- an
// app with unsaved work raises its own "save changes?" dialog and stays
// open. Nothing is ever killed; only apps that actually exited are
// relaunched. Terminals are never restarted: quitting one ends every
// shell in it, and their palette is live anyway.
pub const NOTE: &str = "open apps pick up the new colors when they are relaunched";
const NEVER_RESTART: [&str; 5] =
    ["org.gnome.Ptyxis", "org.gnome.Ptyxis.Devel", "org.gnome.Console", "org.gnome.Terminal", "digital.arclight.Pulsar.ThemePicker"];

/// Gdbus call --session ...; None when it fails, times out
/// (5 s) or is not there
pub fn gdbus(args: &[&str], dest: Option<(&str, &str, &str)>) -> Result<Option<String>> {
    let mut argv: Vec<&str> = vec!["gdbus", "call", "--session"];
    if let Some((d, p, m)) = dest {
        argv.extend(["--dest", d, "--object-path", p, "--method", m]);
    }
    argv.extend(args);
    Ok(match sys::run(&argv, Io::Capture, Io::Capture, Some(5.0)) {
        Ok(d) if d.code == 0 => Some(sys::text(&d.stdout)?),
        Ok(_) => None,
        Err(e) if e.kind == Kind::TimedOut || e.is_not_found() => None,
        Err(e) => return Err(e),
    })
}

fn bus(method: &str, args: &[&str]) -> Result<Option<String>> {
    Ok(gdbus(args, Some(("org.freedesktop.DBus", "/org/freedesktop/DBus", &format!("org.freedesktop.DBus.{method}"))))?)
}

fn data_dirs() -> Vec<PathBuf> {
    std::env::var("XDG_DATA_DIRS").unwrap_or_else(|_| "/usr/local/share:/usr/share".into()).split(':').map(PathBuf::from).collect()
}

fn desktop_file(app_id: &str) -> Option<PathBuf> {
    let mut roots = vec![sys::data()];
    roots.extend(data_dirs());
    roots.push(sys::data().join("flatpak").join("exports").join("share"));
    roots.push(PathBuf::from("/var/lib/flatpak/exports/share"));
    for r in roots {
        let f = r.join("applications").join(format!("{app_id}.desktop"));
        if f.exists() {
            return Some(f);
        }
    }
    None
}

#[derive(Clone, Debug)]
pub struct App {
    pub id: String,
    pub path: String,
    pub name: String,
    pub flatpak: bool,
    pub desktop: String,
    pub pid: Option<i64>,
}

impl App {
    /// the entry as JSON: id, path, name, flatpak, desktop, pid
    pub fn json(&self) -> Value {
        Value::Object(Obj::of(vec![
            ("id", json::s(&self.id)),
            ("path", json::s(&self.path)),
            ("name", json::s(&self.name)),
            ("flatpak", Value::Bool(self.flatpak)),
            ("desktop", json::s(&self.desktop)),
            ("pid", self.pid.map_or(Value::Null, Value::from)),
        ]))
    }
}

fn app_entry(n: &str, flatpak_on: bool) -> Result<Option<(bool, App)>> {
    let prefixes =
        ["org.freedesktop.", "org.gtk.", "org.gnome.Shell", "org.gnome.SettingsDaemon", "org.a11y.", "ca.desrt.", "org.gnome.evolution", "org.gnome.OnlineAccounts"];
    if NEVER_RESTART.contains(&n) || prefixes.iter().any(|p| n.starts_with(p)) {
        return Ok(None);
    }
    let Some(df) = desktop_file(n) else { return Ok(None) };
    let path = format!("/{}", n.replace('.', "/").replace('-', "_"));
    let Some(intro) = gdbus(&[], Some((n, &path, "org.freedesktop.DBus.Introspectable.Introspect")))? else { return Ok(None) };
    if !intro.contains("org.gtk.Application") {
        return Ok(None);
    }
    let pidre = regex::Regex::new(r"uint32 (\d+)").unwrap();
    let pid_out = bus("GetConnectionUnixProcessID", &[n])?.unwrap_or_default();
    let pid: Option<String> = pidre.captures(&pid_out).map(|c| c[1].to_string());
    let sandboxed = pid.as_ref().is_some_and(|p| Path::new(&format!("/proc/{p}/root/.flatpak-info")).exists());
    if sandboxed && !flatpak_on {
        return Ok(None);
    }
    let label = sys::read_text_lossy(&df, false)
        .map_err(|e| Error::io(&e, &df))?
        .split('\n')
        .find_map(|ln| ln.strip_prefix("Name=").map(|s| s.to_string()))
        .unwrap_or_else(|| n.to_string());
    let acts = gdbus(&[], Some((n, &path, "org.gtk.Actions.List")))?.unwrap_or_default();
    let entry = App {
        id: n.into(),
        path,
        name: label,
        flatpak: sandboxed,
        desktop: sys::s(&df),
        pid: pid.and_then(|p| p.parse().ok()),
    };
    Ok(Some((acts.contains("'quit'"), entry)))
}

pub fn open_gtk_apps(ids: Option<Vec<String>>) -> Result<(Vec<App>, Vec<App>)> {
    let names: Vec<String> = match ids {
        Some(i) => i,
        None => {
            let re = regex::Regex::new(r"'([A-Za-z][\w-]*(?:\.[\w-]+){2,})'").unwrap();
            let out = bus("ListNames", &[])?.unwrap_or_default();
            re.captures_iter(&out).map(|c| c[1].to_string()).collect()
        }
    };
    let flatpak_on = st_list(&current_state()?, "targets").contains(&"flatpak".to_string());
    let mut sorted = names;
    sorted.sort();
    sorted.dedup();
    let (mut restart, mut manual) = (Vec::new(), Vec::new());
    for n in sorted {
        if let Some((r, a)) = app_entry(&n, flatpak_on)? {
            if r {
                restart.push(a)
            } else {
                manual.push(a)
            }
        }
    }
    Ok((restart, manual))
}

/// The [Desktop Entry] Exec line, field codes dropped. Run directly rather
/// than through `gio launch`: for DBusActivatable apps that goes via D-Bus
/// activation, which in testing raced the old instance's exit and came up
/// windowless. Direct exec of a unique app is what the dash does anyway.
fn desktop_exec(path: &str) -> Result<Vec<String>> {
    let t = sys::read_text_lossy(Path::new(path), true).map_err(|e| Error::io(&e, Path::new(path)))?;
    let mut ex: Option<String> = None;
    let mut in_main = false;
    for ln in t.split('\n') {
        if ln.starts_with('[') {
            in_main = ln.trim() == "[Desktop Entry]";
        } else if in_main && ln.starts_with("Exec=") {
            ex = Some(ln[5..].to_string());
            break;
        }
    }
    // GLib's own split, the one GIO starts a desktop file's command with.
    // A line that is missing, empty or blank has no words; GLib takes
    // none of those, so it is not asked.
    let ex = ex.unwrap_or_default();
    let parts = if ex.trim().is_empty() {
        Vec::new()
    } else {
        glib::shell_parse_argv(&ex).map_err(|e| Error::bad_value(format!("{path}: Exec= is not a command line ({})", e.message())))?
    };
    let fc = regex::Regex::new(r"^%[a-zA-Z]$").unwrap();
    let argv: Vec<String> = parts.into_iter().map(|x| x.to_string_lossy().into_owned()).filter(|x| !fc.is_match(x)).collect();
    Ok(if argv.is_empty() {
        vec!["gio".into(), "launch".into(), path.into()]
    } else {
        argv
    })
}

fn alive(pid: Option<i64>) -> Result<bool> {
    let Some(pid) = pid else { return Ok(false) };
    let Ok(st) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else { return Ok(false) };
    Ok(match st.rsplit_once(')') {
        Some((_, rest)) => rest.split_whitespace().next().is_some_and(|s| s != "Z" && s != "X"),
        None => return Err(Error::failed(format!("/proc/{pid}/stat is not a process's stat line"))),
    })
}

/// Apps that stay resident in --gapplication-service mode and ignore their
/// quit action there (measured: Files was still running 30 s after it),
/// keeping the old palette until told to quit their own way. Whether one
/// has a window open cannot be told reliably over D-Bus (Files keeps a
/// hidden window object), so they are not relaunched: they start again on
/// demand, in the new colours.
fn service_quit(id: &str) -> Option<[&'static str; 2]> {
    match id {
        "org.gnome.Software" => Some(["gnome-software", "--quit"]),
        "org.gnome.Nautilus" => Some(["nautilus", "--quit"]),
        _ => None,
    }
}

/// Ask each app to quit; relaunch the ones that did. Success is the OLD
/// PROCESS being gone, not the bus name: a D-Bus-activated app (Files) is
/// started again on demand the moment anything asks for it, so its name
/// can be owned by a fresh instance before we look. That fresh instance
/// already has the new palette, and is not launched a second time. The
/// process itself is waited on: relaunching while the old one is still
/// writing its session state races it (seen with Text Editor).
fn restart_apps(apps: &[App], wait: f64) -> Result<Vec<(App, String)>> {
    for a in apps {
        gdbus(&["quit", "[]", "{}"], Some((&a.id, &a.path, "org.gtk.Actions.Activate")))?;
        if let Some(cmd) = service_quit(&a.id) {
            match sys::run(&cmd, Io::Null, Io::Null, Some(5.0)) {
                Ok(_) => {}
                Err(e) if e.is_io() || e.kind == Kind::TimedOut => {}
                Err(e) => return Err(e),
            }
        }
    }
    let mut pending: IndexMap<String, App> = IndexMap::new();
    for a in apps {
        pending.insert(a.id.clone(), a.clone());
    }
    let mut out = Vec::new();
    let end = std::time::Instant::now() + std::time::Duration::from_secs_f64(wait);
    while !pending.is_empty() && std::time::Instant::now() < end {
        std::thread::sleep(std::time::Duration::from_millis(250));
        for i in pending.keys().cloned().collect::<Vec<_>>() {
            let a = pending.get(&i).unwrap().clone();
            if alive(a.pid)? {
                continue;
            }
            pending.shift_remove(&i);
            if service_quit(&i).is_some() {
                out.push((a, "closed; reopen it and it is in the new colors".to_string()));
            } else if bus("NameHasOwner", &[&i])?.unwrap_or_default().contains("true") {
                out.push((a, "restarted".to_string()));
            } else {
                let cmd = if a.flatpak { vec!["flatpak".into(), "run".into(), a.id.clone()] } else { desktop_exec(&a.desktop)? };
                sys::start_detached(&cmd)?;
                out.push((a, "restarted".to_string()));
            }
        }
    }
    for (_, a) in pending {
        out.push((a, "still open, so not restarted (it may be asking to save changes)".to_string()));
    }
    Ok(out)
}

/// policy: ask (prompt on a TTY if the user has not opted out), restart,
/// or note (never prompt: scripts, first login).
fn after_switch(policy: &str) -> Result<()> {
    let (restart, manual) = open_gtk_apps(None)?;
    if restart.is_empty() && manual.is_empty() {
        return Ok(());
    }
    let ask = policy == "ask" && conf_get("restart-prompt")? == "on" && std::io::stdin().is_terminal() && std::io::stdout().is_terminal();
    let names = |l: &[App]| l.iter().map(|a| a.name.clone()).collect::<Vec<_>>().join(", ");
    if policy != "restart" && !ask {
        let all: Vec<App> = restart.iter().chain(manual.iter()).cloned().collect();
        print(&format!("pulsar-theme: {NOTE} ({})", names(&all)))?;
        return Ok(());
    }
    if !manual.is_empty() {
        print(&format!("  reopen these yourself (they can't be quit from here): {}", names(&manual)))?;
    }
    if restart.is_empty() {
        return Ok(());
    }
    if ask {
        // the question on stderr, the answer a line from stdin
        eprint!(
            "Restart {} open app{} so they show the new colors? ({})\n[R]estart  [l]ater  [d]on't ask again: ",
            restart.len(),
            if restart.len() != 1 { "s" } else { "" },
            names(&restart)
        );
        let mut ans = String::new();
        if std::io::stdin().read_line(&mut ans).unwrap_or(0) == 0 {
            return Err(Error::failed("the input ended before an answer"));
        }
        let ans = ans.trim().to_lowercase();
        if ans.starts_with('l') {
            return Ok(());
        }
        if ans.starts_with('d') {
            conf_put("restart-prompt", "off")?;
            print(&format!(
                "  won't ask again ({}); turn it back on with: pulsar theme config restart-prompt on",
                sys::s(&sys::fixed().conf)
            ))?;
            print(&format!("pulsar-theme: {NOTE}"))?;
            return Ok(());
        }
    }
    for (a, outcome) in restart_apps(&restart, 6.0)? {
        print(&format!("  {}: {outcome}", a.name))?;
    }
    Ok(())
}

// -------------------------------------------------------------- audit ----

pub fn cmd_audit(names: &[String]) -> Result<usize> {
    let mut bad = 0;
    for n in names {
        let th = load_theme(n)?;
        for v in &th.variants {
            let res = theme::audit_variant(v);
            let fails: Vec<&theme::Check> = res.iter().filter(|x| x.got < x.floor).collect();
            let warns = res.iter().filter(|x| x.floor <= x.got && x.got < x.target).count();
            bad += fails.len();
            let status = if fails.is_empty() { "PASS".to_string() } else { format!("FAIL {}", fails.len()) };
            let mut lo = &res[0];
            for x in &res[1..5] {
                if x.got < lo.got {
                    lo = x;
                }
            }
            print(&format!(
                "{:14} {:5} {:7} body text >= {}:1{}",
                th.slug,
                v.mode,
                status,
                crate::num::fixed(lo.got, 1),
                if warns > 0 { format!("  (below AAA 7:1 on {warns} surface{})", if warns == 1 { "" } else { "s" }) } else { String::new() }
            ))?;
            for x in fails {
                print(&format!("    FAIL {}: {} < {:?}", x.label, crate::num::fixed(x.got, 2), x.floor))?;
            }
        }
    }
    Ok(bad)
}

// --------------------------------------------------------------- init ----

fn engine_wrote() -> Result<Vec<String>> {
    let man = sys::state().join("baseline").join("manifest.json");
    if !man.exists() {
        return Ok(Vec::new());
    }
    let base = resolve_inflight(load_manifest(&man)?)?;
    let mut out = Vec::new();
    if let Some(Value::Object(w)) = base.get("wrote") {
        for (k, v) in w.iter() {
            let k = k.clone();
            if dconf_read(&k)? == value_text(v) {
                out.push(k);
            }
        }
    }
    Ok(out)
}

/// Reasons the user has made the look their own. Any one of them means
/// first-login leaves the desktop alone and only says the themes exist.
/// Values the engine wrote itself (an earlier, interrupted init) are not
/// the user's and do not count.
fn customised() -> Result<Vec<String>> {
    let mut why: Vec<String> = Vec::new();
    let ours = engine_wrote()?;
    for f in [sys::config().join("gtk-4.0").join("gtk.css"), sys::config().join("gtk-3.0").join("gtk.css")] {
        if f.exists() {
            let Some(t) = sys::uread(&f)? else { continue };
            if !t.trim().is_empty() && !t.contains(text::MARK_BEGIN) {
                why.push(format!("own {}", f.strip_prefix(sys::home()).unwrap_or(&f).display()));
            }
        }
    }
    for (k, label) in [
        ("/org/gnome/desktop/interface/accent-color", "chose an accent color"),
        ("/org/gnome/desktop/interface/gtk-theme", "set a GTK theme"),
        ("/org/gnome/desktop/background/picture-uri", "chose a wallpaper"),
        ("/org/gnome/desktop/background/picture-uri-dark", "chose a wallpaper"),
        ("/org/gnome/TextEditor/style-scheme", "chose an editor color scheme"),
        ("/org/gnome/shell/extensions/user-theme/name", "uses a Shell theme"),
    ] {
        if dconf_read(k)?.is_some() && !ours.contains(&k.to_string()) && !why.contains(&label.to_string()) {
            why.push(label.into());
        }
    }
    for u in parse_gv_list(dconf_read("/org/gnome/Ptyxis/profile-uuids")?.as_deref()) {
        let key = format!("/org/gnome/Ptyxis/Profiles/{u}/palette");
        let pal = dconf_read(&key)?;
        if let Some(pal) = pal.filter(|p| !p.is_empty()) {
            if !pal.trim_matches('\'').starts_with("pulsar-") && !ours.contains(&key) {
                why.push("chose a terminal palette".into());
                break;
            }
        }
    }
    let bt = sys::config().join("btop").join("btop.conf");
    if bt.exists() && sys::uread(&bt)?.is_some_and(|t| text::btop_theme_chosen(&t)) {
        why.push("chose a btop theme".into());
    }
    Ok(why)
}

/// Queue a notification for pulsar-theme-notice.service. `init` runs
/// before the Shell exists, so there is nobody to hand it to yet; the
/// notice unit delivers it once the session is up, and keeps it for the
/// next login if delivery fails. One file, so it can never be shown twice.
fn notify(summary: &str, body: &str) -> Result<()> {
    let o = Obj::of(vec![("summary", json::s(summary)), ("body", json::s(body))]);
    sys::atomic_write(&sys::state().join("notice.json"), Value::Object(o).to_string().as_bytes())?;
    Ok(())
}

pub fn cmd_notice() -> Result<()> {
    let f = sys::state().join("notice.json");
    if !f.exists() || !login_account() {
        return Ok(());
    }
    let n = load_json_file(&f)?;
    let get = |k: &str| match &n {
        Value::Object(o) => o.get(k).and_then(value_text).ok_or_else(|| Error::failed(format!("{}: no {k}", sys::s(&f)))),
        _ => Err(Error::failed(format!("{}: must be a JSON object, found {}", sys::s(&f), kind_of(&n)))),
    };
    let (summary, body) = (get("summary")?, get("body")?);
    let out = gdbus(
        &["pulsar-theme", "0", "digital.arclight.Pulsar.ThemePicker-symbolic", &summary, &body, "[]", "{}", "15000"],
        Some(("org.freedesktop.Notifications", "/org/freedesktop/Notifications", "org.freedesktop.Notifications.Notify")),
    )?;
    if out.is_none() {
        return Err(Error::exit(1, "notification service not reachable; keeping the notice for next login"));
    }
    sys::unlink(&f)?;
    Ok(())
}

// The picker's shortcut: Super+T, T for themes. Free in stock GNOME 50
// (checked against every keybinding schema the Shell, mutter and
// settings-daemon ship), so the plain chord rather than a Shift variant;
// `init` still checks the ACCOUNT, because a user may have taken it.
const PICKER_ACCEL: &str = "<Super>t";
const PICKER_CMD: &str = "/usr/libexec/pulsar/pulsar-theme-picker";
const KEYBINDING_SCHEMAS: [&str; 5] = [
    "org.gnome.desktop.wm.keybindings",
    "org.gnome.shell.keybindings",
    "org.gnome.mutter.keybindings",
    "org.gnome.mutter.wayland.keybindings",
    "org.gnome.settings-daemon.plugins.media-keys",
];

fn accel_key(a: &str) -> (Vec<String>, String) {
    let mods_re = regex::Regex::new(r"<([^>]+)>").unwrap();
    let mut mods: Vec<String> = mods_re
        .captures_iter(a)
        .map(|c| {
            let m = c[1].to_lowercase();
            match m.as_str() {
                "primary" | "ctrl" => "control".to_string(),
                _ => m,
            }
        })
        .collect();
    mods.sort();
    mods.dedup();
    (mods, mods_re.replace_all(a, "").to_lowercase())
}

fn accel_taken(accel: &str) -> Result<Option<String>> {
    let want = accel_key(accel);
    if fake().is_none() {
        for schema in KEYBINDING_SCHEMAS {
            let d = sys::run(&["gsettings", "list-recursively", schema], Io::Capture, Io::Capture, None)
                ?;
            let out = sys::text(&d.stdout)?;
            let q = regex::Regex::new(r"'([^']*)'").unwrap();
            for ln in out.split('\n') {
                for c in q.captures_iter(ln) {
                    let a = &c[1];
                    if !a.is_empty() && accel_key(a) == want {
                        return Ok(Some(ln.split_whitespace().nth(1).map(String::from).ok_or_else(|| Error::failed(format!("gsettings list-recursively {schema}: a line with no key: {}", text::quote(ln))))?));
                    }
                }
            }
        }
    }
    for path in parse_gv_list(gsettings_get("org.gnome.settings-daemon.plugins.media-keys", "custom-keybindings", None)?.as_deref()) {
        let b = dconf_read(&format!("{}/binding", path.trim_end_matches('/')))?;
        if let Some(b) = b.filter(|b| !b.is_empty()) {
            if accel_key(b.trim_matches('\'')) == want {
                return Ok(Some(format!("custom shortcut {path}")));
            }
        }
    }
    Ok(None)
}

/// Add the picker shortcut through the same transaction, so `revert`
/// removes it. Returns true if bound.
fn bind_picker(tx: &mut Transaction) -> Result<bool> {
    let cmd = std::env::var_os("PULSAR_THEME_PICKER").unwrap_or_else(|| PICKER_CMD.into());
    if !Path::new(&cmd).exists() || accel_taken(PICKER_ACCEL)?.is_some() {
        return Ok(false);
    }
    let cur = parse_gv_list(gsettings_get("org.gnome.settings-daemon.plugins.media-keys", "custom-keybindings", None)?.as_deref());
    if !cur.contains(&picker_path()) {
        let mut l = cur;
        l.push(picker_path());
        tx.set(&format!("{MK}/custom-keybindings"), Some(format!("[{}]", l.iter().map(|x| gv_str(x)).collect::<Vec<_>>().join(", "))));
    }
    tx.set(&format!("{}name", picker_path()), Some(gv_str("Open Themes")));
    tx.set(&format!("{}command", picker_path()), Some(gv_str(PICKER_CMD)));
    tx.set(&format!("{}binding", picker_path()), Some(gv_str(PICKER_ACCEL)));
    Ok(true)
}

pub fn login_account() -> bool {
    let uid = nix::unistd::Uid::current();
    // the account's name in passwd, or USER when it has no entry
    let name = match nix::unistd::User::from_uid(uid) {
        Ok(Some(user)) => user.name,
        _ => std::env::var("USER").unwrap_or_default(),
    };
    login_account_for(&name, uid.as_raw(), std::env::var_os("XDG_SESSION_CLASS").is_some_and(|c| c == "greeter"))
}

/// login_account() for an account name, its uid, and whether the session
/// is the greeter's: false for the login screen's own accounts
// The login screen's own accounts. GDM runs its greeter as dynamic users
// (gdm-greeter, gdm-greeter-2, ...) from the UID range systemd reserves
// for greeters (60578-60705), and the global user units reach its session
// as well. The journal once showed init theming the greeter's account
// and binding a shortcut there. ConditionUser=!@system in the units only
// catches the static gdm user (UID 42), so the engine asks itself too.
pub fn login_account_for(name: &str, uid: u32, greeter_session: bool) -> bool {
    !(name == "gdm" || name.starts_with("gdm-") || (60578..60706).contains(&uid) || greeter_session)
}

/// The file in STATE that `init` leaves for the welcome to find
pub const WELCOME_PENDING: &str = "welcome.pending";

/// True only for an account whose first desktop login this is: neither of
/// the markers a desktop session leaves exists yet (the Shell's own data
/// dir, and xdg-user-dirs' config, which xdg-user-dirs.service writes at
/// every login; init's unit is ordered before both). The welcome runs on
/// exactly this, so an existing account that meets init on the update
/// that ships it is never greeted as if it were new.
fn fresh_account() -> bool {
    !sys::fixed().session_markers.iter().any(|m| m.exists())
}

/// First login. Runs once (stamped); the user unit calls this before the
/// Shell starts. A fresh account gets the full Pulsar theme through the
/// engine; an account that has made its look its own is left alone. An
/// interrupted earlier run left init.pending: what it wrote is the
/// engine's, so the job is finished rather than taken for
/// customisation. Fresh is decided once, on the first run, before
/// anything is written; it requires "apply" and never holds for --force.
pub fn cmd_init(theme_name: &std::ffi::OsStr, force: bool) -> Result<()> {
    let st = sys::state();
    let stamp = st.join("init.json");
    let pending = st.join("init.pending");
    if !login_account() {
        print("pulsar-theme: the login screen's account; nothing to do")?;
        return Ok(());
    }
    if stamp.exists() && !force {
        let r = match load_json_file(&stamp)? {
            Value::Object(o) => o.get("result").cloned().unwrap_or(Value::Null),
            v => return Err(Error::failed(format!("{}: must be a JSON object, found {}", sys::s(&stamp), kind_of(&v)))),
        };
        print(&format!("pulsar-theme: init already done ({})", r.as_str().map_or_else(|| r.to_string(), str::to_string)))?;
        return Ok(());
    }
    let resumed = pending.exists();
    let why = if resumed { Vec::new() } else { customised()? };
    let fresh = if resumed {
        match (|| -> Result<bool> {
            let t = sys::read_text(&pending)?;
            let t = if t.is_empty() { "{}".to_string() } else { t };
            match json::from_str::<Value>(&t) {
                Ok(Value::Object(o)) => Ok(o.get("fresh").and_then(Value::as_bool).unwrap_or(false)),
                Ok(v) => Err(Error::failed(format!("{}: must be a JSON object, found {}", sys::s(&pending), kind_of(&v)))),
                Err(m) => Err(Error::bad_value(format!("{}: not JSON: {m}", sys::s(&pending)))),
            }
        })() {
            Ok(f) => f,
            Err(e) if e.kind == Kind::BadValue => false,
            Err(e) => return Err(e),
        }
    } else {
        why.is_empty() && !force && fresh_account()
    };
    if why.is_empty() {
        let o = Obj::of(vec![("decision", json::s("apply")), ("theme", Value::String(theme_name.to_string_lossy().into_owned())), ("fresh", Value::Bool(fresh))]);
        sys::atomic_write(&pending, Value::Object(o).to_string().as_bytes())?;
    }
    let mut rec = Obj::of(vec![("at", json::s(&sys::now_iso())), ("resumed", Value::Bool(resumed)), ("fresh", Value::Bool(fresh))]);
    if !why.is_empty() {
        rec.set("result", json::s("skipped"));
        rec.set("reasons", Value::Array(why.iter().map(|w| json::s(w)).collect()));
        print(&format!("pulsar-theme: first login, but this account has its own look ({}); leaving it alone", why.join("; ")))?;
        notify("Pulsar themes are available", "Your own look was kept. Open Themes from the app grid to try one.")?;
    } else {
        let mut th = load_theme_os(theme_name)?;
        cmd_set(&mut th, "both", None, false, None, "none", None, None, Some("init"))?;
        // Record bound only after commit succeeds so init.json and
        // welcome.pending never claim Super+T is bound if the write failed.
        let bound = std::cell::Cell::new(false);
        let mut picker_failed = false;
        if let Err(e) = (|| -> Result<()> {
            let mut tx = Transaction::new(false);
            if bind_picker(&mut tx)? {
                tx.commit()?;
                bound.set(true);
            }
            Ok(())
        })() {
            if !e.is_failure() {
                return Err(e);
            }
            picker_failed = true;
            eprint(&format!("pulsar-theme: picker shortcut not set: {}", e.msg));
        }
        let bound = bound.get();
        rec.set("result", json::s("applied"));
        rec.set("theme", Value::String(theme_name.to_string_lossy().into_owned()));
        rec.set("shortcut", if bound { json::s(PICKER_ACCEL) } else { Value::Null });
        if bound {
            print("pulsar-theme: picker shortcut Super+T")?;
        } else if !picker_failed {
            print("pulsar-theme: picker shortcut not set (taken in this account)")?;
        }
        if fresh {
            let o = Obj::of(vec![("shortcut", rec.get("shortcut").cloned().unwrap_or(Value::Null))]);
            sys::atomic_write(&st.join(WELCOME_PENDING), Value::Object(o).to_string().as_bytes())?;
        } else {
            notify(
                "Pulsar theme applied",
                &format!("{} pulsar theme revert puts stock GNOME back.", if bound { "Super+T opens Themes." } else { "Themes is in the app grid." }),
            )?;
        }
    }
    sys::atomic_write(&stamp, json::indented(&Value::Object(rec), 1).as_bytes())?;
    sys::unlink_missing_ok(&pending)?;
    Ok(())
}

// ----------------------------------------------------------- commands ----

/// GTK3 has no media queries, so its gtk.css and gtk-theme are written for
/// the scheme in effect at the switch, and so are btop's theme and the
/// agents'; everything else follows Dark Style on its own. On a flip, redo
/// just those. So is the system accent, where the two variants' differ
/// (Pulsar's is teal on dark, blue on light): it is redone only when the
/// key does not already hold the new one, since a flip must not write
/// dconf for nothing. A no-op unless a two-variant theme is applied in
/// "both" mode.
pub fn cmd_follow_scheme() -> Result<()> {
    let st = current_state()?;
    let targets = st_list(&st, "targets");
    let mut redo: Vec<String> = ["gtk3", "btop", "agents"].iter().filter(|t| targets.contains(&t.to_string())).map(|t| t.to_string()).collect();
    let variant = st.get("variant").map_or(Some("both".to_string()), value_text);
    if !st.get("theme").and_then(Value::as_str).is_some_and(|t| !t.is_empty()) || variant.as_deref() != Some("both") || !(!redo.is_empty() || targets.contains(&"scheme".to_string())) {
        return Ok(());
    }
    let mut th = match load_theme(&st_theme(&st)) {
        Ok(t) => t,
        Err(e) if matches!(e.kind, Kind::Exit(_)) => return Ok(()),
        Err(e) => return Err(e),
    };
    if !th.both() {
        return Ok(());
    }
    if targets.contains(&"scheme".to_string()) {
        let key = "/org/gnome/desktop/interface/accent-color";
        let want = gv_str(&th.variant(&current_scheme()?)?.gnome_accent);
        if !gv_equal(dconf_read(key)?.as_deref(), Some(&want)) {
            redo.push("scheme".into());
        }
    }
    if !redo.is_empty() {
        cmd_set(&mut th, "both", Some(redo), false, None, "none", None, None, Some("follow"))?;
    }
    Ok(())
}

/// The Shell extension's Glass windows switch changed: redo just the
/// halves it touches -- GTK4 (apps opened from now on) and the terminal's
/// background (live) -- never asking about open apps. With if_stale, only
/// when gtk4 was written for the other state; and when an image update
/// brought new templates, every templated target the theme wrote is
/// redone from them, quietly, once.
pub fn cmd_window_glass(if_stale: bool) -> Result<()> {
    let st = current_state()?;
    let targets = st_list(&st, "targets");
    let variant = st_str(&st, "variant").unwrap_or_else(|| "both".into());
    if if_stale {
        let seen = theme::templates_seen()?;
        if st.get("theme").and_then(Value::as_str).is_some_and(|t| !t.is_empty()) && st_str(&st, "templates").as_deref() != Some(seen.as_str()) {
            let redo: Vec<String> = theme::TEMPLATED.iter().map(|(t, _)| t.to_string()).filter(|t| targets.contains(t)).collect();
            let mut th = match load_theme(&st_theme(&st)) {
                Ok(t) => t,
                Err(e) if matches!(e.kind, Kind::Exit(_)) => return Ok(()),
                Err(e) => return Err(e),
            };
            if !redo.is_empty() {
                cmd_set(&mut th, &variant, Some(redo), false, None, "none", None, None, Some("follow"))?;
            }
            let mut st = current_state()?;
            st.set("templates", json::s(&theme::templates_seen()?));
            sys::atomic_write(&sys::state().join("current.json"), json::indented(&Value::Object(st), 1).as_bytes())?;
            return Ok(());
        }
        let gtk4_stale = targets.contains(&"gtk4".to_string()) && window_glass_written() != Some(window_glass()?);
        let hc = high_contrast()?;
        let gtk3_stale = targets.contains(&"gtk3".to_string()) && gtk3_hc_written().is_some_and(|w| w != hc);
        if !gtk4_stale && !gtk3_stale {
            return Ok(());
        }
    }
    let redo: Vec<String> =
        ["gtk4", "gtk3", "ptyxis", "gtksourceview", "shell"].iter().map(|t| t.to_string()).filter(|t| targets.contains(t)).collect();
    if !st.get("theme").and_then(Value::as_str).is_some_and(|t| !t.is_empty()) || redo.is_empty() {
        return Ok(());
    }
    let mut th = match load_theme(&st_theme(&st)) {
        Ok(t) => t,
        Err(e) if matches!(e.kind, Kind::Exit(_)) => return Ok(()),
        Err(e) => return Err(e),
    };
    cmd_set(&mut th, &variant, Some(redo), false, None, "none", None, None, None)?;
    Ok(())
}

/// Unstage what the user chose, for runs nobody asked for
///
/// follow-scheme (a Dark Style flip, in the background): a key, or a
/// setting in a file the user shares with the engine (btop's color_theme,
/// an agent's theme), that no longer holds what the engine last wrote
/// there was changed since, by the user, and is left alone. First login:
/// an agent's theme, or the Flatpak Text Editor's scheme, that is already
/// set and was never written by the engine was chosen by the user before
/// Pulsar's themes arrived.
fn leave_users(tx: &mut Transaction, first_login: bool) -> Result<()> {
    let man = sys::state().join("baseline").join("manifest.json");
    let base = if man.exists() { resolve_inflight(load_manifest(&man)?)? } else { Obj::new() };
    let wrote = match base.get("wrote") {
        Some(Value::Object(o)) => o.clone(),
        _ => Obj::new(),
    };
    if !first_login {
        for k in tx.keys.keys().cloned().collect::<Vec<_>>() {
            if let Some(w) = wrote.get(&k) {
                if !gv_equal(dconf_read(&k)?.as_deref(), value_text(w).as_deref()) {
                    print(&format!("  kept {k} (yours: changed since the theme set it)"))?;
                    tx.keys.shift_remove(&k);
                }
            }
        }
    }
    let kinds: &[&str] = if first_login { &["json", "keyfile"] } else { &["conf", "json", "keyfile"] };
    for (p, u) in tx.shared.clone() {
        let kind = ostr(&u, "kind")?;
        if !kinds.contains(&kind.as_str()) || !p.exists() {
            continue;
        }
        let was = match base.get("shared") {
            Some(Value::Object(s)) => match s.get(&sys::s(&p)) {
                Some(Value::Object(r)) => match r.get("wrote") {
                    Some(Value::Object(w)) => w.clone(),
                    _ => Obj::new(),
                },
                _ => Obj::new(),
            },
            _ => Obj::new(),
        };
        let Some(t) = sys::uread(&p)? else { continue };
        let group = u.get("group").and_then(value_text);
        for k in ostrs(&u, "keys")? {
            let now = shared_value(&t, &kind, &k, group.as_deref());
            if !matches!(now, Value::Null) && (!was.contains(&k) || !json::same(&now, was.get(&k).unwrap())) {
                print(&format!("  kept {}: {k} (yours)", sys::s(&p)))?;
                tx.files.shift_remove(&p);
                tx.shared.shift_remove(&p);
                break;
            }
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
/// `set`'s target lists from the command line: cmd_set's reads before its
/// check (current.json, for their errors), then the check itself on the
/// names as given, then cmd_set with what are by then known target names
#[allow(clippy::too_many_arguments)]
pub fn cmd_set_args(
    theme: &mut Theme,
    variant: &str,
    only: Option<Vec<String>>,
    dry: bool,
    restart_policy: &str,
    extra: Option<Vec<String>>,
    without: Option<Vec<String>>,
) -> Result<()> {
    let _ = current_state()?;
    let mut unknown: Vec<&String> = only
        .iter()
        .flatten()
        .chain(extra.iter().flatten())
        .chain(without.iter().flatten())
        .filter(|n| !TARGETS.iter().any(|t| *n == t.name()))
        .collect();
    unknown.sort();
    unknown.dedup();
    if !unknown.is_empty() {
        return Err(Error::exit(1, format!("unknown target(s): {}", unknown.iter().map(|n| n.as_str()).collect::<Vec<_>>().join(", "))));
    }
    cmd_set(theme, variant, only, dry, None, restart_policy, extra, without, None)?;
    Ok(())
}

pub fn cmd_set(
    theme: &mut Theme,
    variant: &str,
    only: Option<Vec<String>>,
    dry: bool,
    wallpaper_index: Option<i64>,
    restart_policy: &str,
    extra: Option<Vec<String>>,
    without: Option<Vec<String>>,
    gentle: Option<&str>,
) -> Result<()> {
    let mut extra = extra.unwrap_or_default();
    let without_l = without.clone().unwrap_or_default();
    let mut off: Vec<String> = st_list(&current_state()?, "off");
    for w in &without_l {
        if !off.contains(w) {
            off.push(w.clone());
        }
    }
    off.retain(|x| !extra.contains(x));
    if only.is_none() {
        let cur_t = st_list(&current_state()?, "targets");
        let on: Vec<String> =
            TARGETS.iter().filter(|t| !t.default() && cur_t.contains(&t.name().to_string())).map(|t| t.name().to_string()).collect();
        for n in on {
            if !extra.contains(&n) && !without_l.contains(&n) {
                extra.push(n);
            }
        }
    }
    let selected: Vec<Target> = TARGETS
        .iter()
        .copied()
        .filter(|t| {
            let n = t.name().to_string();
            match &only {
                Some(o) if !o.is_empty() => o.contains(&n),
                _ => (t.default() && !off.contains(&n)) || extra.contains(&n),
            }
        })
        .collect();
    let mut unknown: Vec<String> = only
        .iter()
        .flatten()
        .chain(extra.iter())
        .chain(without_l.iter())
        .filter(|n| !TARGETS.iter().any(|t| t.name() == n.as_str()))
        .cloned()
        .collect();
    unknown.sort();
    unknown.dedup();
    if !unknown.is_empty() {
        return Err(Error::exit(1, format!("unknown target(s): {}", unknown.join(", "))));
    }
    let mut variant = variant.to_string();
    if variant != "both" && !theme.has(&variant) {
        eprint(&format!("  note: {} has no {variant} palette; using {}", theme.name, theme.prefer));
        variant = theme.prefer.clone();
    }
    let mut tx = Transaction::new(dry);
    let mut applied: Vec<String> = Vec::new();
    for t in &selected {
        if !t.available() {
            print(&format!("  skip {}: not available here", t.name()))?;
            continue;
        }
        t.apply(&mut tx, theme, &variant)?;
        applied.push(t.name().to_string());
    }
    if let Some(g) = gentle {
        leave_users(&mut tx, g == "init")?;
    }
    if only.is_none() {
        for f in st_list(&current_state()?, "files") {
            let p = PathBuf::from(&f);
            if !tx.files.contains_key(&p) {
                tx.remove(&p);
            }
        }
        if without_l.contains(&"flatpak".to_string()) && st_list(&current_state()?, "targets").contains(&"flatpak".to_string()) && flatpak_remove(&mut tx)?
        {
            print("  flatpak: the gtk.css override is off again")?;
        }
    }
    print(&format!("pulsar-theme: {} ({variant}) -> {}", theme.name, applied.join(", ")))?;
    tx.commit()?;
    if !dry {
        let prev = current_state()?;
        let mut st = Obj::new();
        st.set("theme", json::s(&theme.slug));
        st.set("name", json::s(&theme.name));
        st.set("variant", json::s(&variant));
        let strs = |l: &[String]| Value::Array(l.iter().map(|x| json::s(x)).collect());
        st.set(
            "targets",
            if only.is_none() { strs(&applied) } else { prev.get("targets").cloned().unwrap_or_else(|| strs(&applied)) },
        );
        let mut off_sorted = off.clone();
        off_sorted.sort();
        st.set("off", if only.is_none() { strs(&off_sorted) } else { prev.get("off").cloned().unwrap_or(Value::Array(Vec::new())) });
        st.set("applied", json::s(&sys::now_iso()));
        let mut files: Vec<String> = tx
            .files
            .iter()
            .filter(|(f, c)| c.is_some() && !tx.shared.contains_key(*f))
            .map(|(f, _)| sys::s(f))
            .collect();
        if only.is_some() {
            files.extend(st_list(&prev, "files"));
        }
        files.sort();
        files.dedup();
        st.set("files", strs(&files));
        st.set(
            "templates",
            if only.is_none() { json::s(&theme::templates_seen()?) } else { prev.get("templates").cloned().unwrap_or(Value::Null) },
        );
        let wi = match wallpaper_index {
            Some(i) => i,
            None => wallpaper_index_of(&current_state()?, &theme.slug)?,
        };
        st.set("wallpaper_index", Value::from(wi));
        sys::atomic_write(&sys::state().join("current.json"), json::indented(&Value::Object(st), 1).as_bytes())?;
        if (applied.contains(&"gtk4".to_string()) || applied.contains(&"gtk3".to_string())) && restart_policy != "none" {
            LOCK.with(|l| {
                if let Some(f) = l.borrow().as_ref() {
                    let _ = f.unlock();
                }
            });
            after_switch(restart_policy)?;
        }
    }
    Ok(())
}

thread_local! {
    pub static LOCK: RefCell<Option<std::fs::File>> = const { RefCell::new(None) };
}

/// Render every target's files into `out` (HOME-shaped), touching nothing.
/// HOME moves too: the agents' configs and the Flatpak Text Editor's live
/// under HOME itself, not under an XDG dir, and render once rewrote the
/// real ones. Anything that still resolves outside `out` is refused.
pub fn cmd_render(theme: &mut Theme, out: &Path) -> Result<()> {
    // the folder in full, links followed: what "inside it" is measured against
    let out = sys::real(&std::path::absolute(out).map_err(|e| Error::io(&e, out))?);
    sys::set_home(&out);
    let mut tx = Transaction::new(true);
    for t in TARGETS {
        t.apply(&mut tx, theme, "both")?;
    }
    let stray: Vec<&PathBuf> =
        tx.files.iter().filter(|(p, c)| c.is_some() && !sys::real(p).starts_with(&out)).map(|(p, _)| p).collect();
    if let Some(s) = stray.first() {
        return Err(Error::exit(1, format!("render would write {}, outside {}; refusing", sys::s(s), sys::s(&out))));
    }
    for (p, c) in &tx.files {
        if let Some(c) = c {
            sys::atomic_write(p, c)?;
            sys::print_path("", p)?;
        }
    }
    for (k, v) in &tx.keys {
        print(&format!("dconf {k} = {}", v.as_deref().unwrap_or("None")))?;
    }
    Ok(())
}

pub fn cmd_cycle(step: i64) -> Result<()> {
    let themes: Vec<(String, Theme)> = ordered_themes()?.into_iter().filter_map(|(s, t)| t.map(|t| (s, t))).collect();
    let cur = st_str(&current_state()?, "theme");
    let i = match cur.and_then(|c| themes.iter().position(|(s, _)| *s == c)) {
        Some(p) => {
            if themes.is_empty() {
                return Err(Error::failed("no themes found"));
            }
            let n = themes.len() as i64;
            (((p as i64 + step) % n + n) % n) as usize
        }
        None => 0,
    };
    let Some((_, t)) = themes.get(i) else { return Err(Error::failed("no themes found")) };
    let mut t = t.clone();
    cmd_set(&mut t, "both", None, false, None, "ask", None, None, None)?;
    Ok(())
}

pub fn cmd_bg_next() -> Result<()> {
    let st = current_state_value()?;
    if st.is_null() || st.as_object().is_some_and(|o| o.is_empty()) {
        return Err(Error::exit(1, "no theme applied"));
    }
    let mut st = match st {
        Value::Object(o) => o,
        v => return Err(not_an_object(&current_json(), &v)),
    };
    if st.get("theme").is_none() {
        return Err(Error::failed(format!("{}: no theme", sys::s(&current_json()))));
    }
    let mut th = load_theme(&st_theme(&st))?;
    let idx = match st.get("wallpaper_index") {
        None => 0,
        Some(Value::Number(n)) if !n.is_f64() => n.as_i64().unwrap_or(0),
        Some(Value::Bool(b)) => *b as i64,
        Some(v) => return Err(current_not_a("wallpaper_index", "a whole number", v)),
    } + 1;
    st.set("wallpaper_index", Value::from(idx));
    sys::atomic_write(&sys::state().join("current.json"), json::indented(&Value::Object(st.clone()), 1).as_bytes())?;
    let variant = st.get("variant").and_then(value_text).ok_or_else(|| Error::failed(format!("{}: no variant", sys::s(&current_json()))))?;
    cmd_set(&mut th, &variant, Some(vec!["wallpaper".into()]), false, Some(idx), "none", None, None, None)?;
    Ok(())
}

fn ansi_swatch(c: &Color) -> String {
    if std::io::stdout().is_terminal() {
        let r = crate::num::round_int(c.r * 255.0);
        let g = crate::num::round_int(c.g * 255.0);
        let b = crate::num::round_int(c.b * 255.0);
        format!("\x1b[48;2;{r};{g};{b}m  \x1b[0m")
    } else {
        c.hex()
    }
}

pub fn cmd_list(all: bool) -> Result<()> {
    let cur = st_str(&current_state()?, "theme");
    let paths = find_themes();
    let list = if all { ordered_themes_all()? } else { ordered_themes()? };
    for (slug, t) in list {
        let r = (|| -> Result<String> {
            let t = match t {
                Some(t) => t,
                None => Theme::load(&paths.iter().find(|(s, _)| *s == slug).unwrap().1)?,
            };
            let vs = ["dark", "light"].iter().filter(|m| t.has(m)).copied().collect::<Vec<_>>().join("+");
            let v = t.variant(&t.prefer)?;
            let sw = ["background", "accent", "red", "green", "yellow", "blue", "magenta", "cyan"]
                .iter()
                .map(|k| ansi_swatch(&v[k]))
                .collect::<Vec<_>>()
                .join(" ");
            Ok(format!("{} {:24} {sw}  {} [{vs}]", if cur.as_deref() == Some(slug.as_str()) { "*" } else { " " }, slug, t.name))
        })();
        match r {
            Ok(line) => print(&line)?,
            Err(e) if e.is_failure() => print(&format!("! {slug:24} broken: {}", e.msg))?,
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

pub fn cmd_targets() -> Result<()> {
    for t in TARGETS {
        print(&format!(
            "{:14} {} {} {}\n{:19}{}",
            t.name(),
            if t.default() { "on " } else { "opt" },
            if t.available() { "ok  " } else { "n/a " },
            t.desc(),
            "",
            t.live()
        ))?;
    }
    Ok(())
}

pub fn cmd_restart_apps(ids: Option<String>, yes: bool, as_json: bool) -> Result<()> {
    let (restart, manual) = open_gtk_apps(ids.map(|i| i.split(',').map(String::from).collect()))?;
    if as_json && !yes {
        let o = Obj::of(vec![
            ("restart", Value::Array(restart.iter().map(App::json).collect())),
            ("manual", Value::Array(manual.iter().map(App::json).collect())),
        ]);
        print(&Value::Object(o).to_string())?;
    } else if yes {
        let res = restart_apps(&restart, 6.0)?;
        if as_json {
            let l: Vec<Value> =
                res.iter().map(|(x, o)| Value::Object(Obj::of(vec![("id", json::s(&x.id)), ("outcome", json::s(o))]))).collect();
            print(&Value::Array(l).to_string())?;
        } else {
            for (x, o) in res {
                print(&format!("{}: {o}", x.name))?;
            }
        }
    } else {
        for x in &restart {
            print(&format!("restartable  {}  ({})", x.id, x.name))?;
        }
        for x in &manual {
            print(&format!("manual       {}  ({})", x.id, x.name))?;
        }
    }
    Ok(())
}

pub fn cmd_config(key: Option<String>, value: Option<String>) -> Result<()> {
    if let (Some(k), Some(v)) = (key.as_ref().filter(|k| !k.is_empty()), value.as_ref().filter(|v| !v.is_empty())) {
        conf_put(k, v)?;
    }
    for (k, _) in CONF_DEFAULTS {
        if key.as_ref().is_none_or(|x| x.is_empty()) || key.as_deref() == Some(k) {
            print(&format!("{k} = {}", conf_get(k)?))?;
        }
    }
    print(&format!("# {}", sys::s(&sys::fixed().conf)))?;
    Ok(())
}

pub fn cmd_current() -> Result<()> {
    // current.json as it is, whatever it holds, indented by one space
    print(&json::indented(&current_state_value()?, 1))?;
    Ok(())
}

pub fn cmd_import_base16(src: &std::ffi::OsStr, slug: Option<String>, accent: Option<String>, out_root: Option<PathBuf>, overrides: Vec<String>) -> Result<()> {
    use crate::import::Y;
    let y = crate::import::base16_scheme(&crate::import::fetch(src)?)?;
    let pal: Vec<(String, Y)> = match y.get("palette") {
        Some(Y::Map(m)) => m.iter().map(|(k, v)| (k.clone(), Y::Str(v.clone()))).collect(),
        _ => y.0.clone(),
    };
    // text, and not empty (a nested map there is not a scheme the reader takes)
    let ystr = |k: &str| match y.get(k) {
        Some(Y::Str(s)) if !s.is_empty() => Some(s.clone()),
        _ => None,
    };
    let name = match ystr("name") {
        Some(n) => n,
        None => ystr("scheme").unwrap_or_else(|| "Imported".into()),
    };
    let author = match y.get("author") {
        Some(crate::import::Y::Str(s)) => s.clone(),
        _ => String::new(),
    };
    let mut p = crate::import::base16_to_palette(&pal)?;
    if p.len() < 16 {
        return Err(Error::exit(1, format!("{} does not look like a base16/base24 scheme", src.to_string_lossy())));
    }
    for kv in overrides {
        let (k, v) = kv.split_once('=').unwrap_or((kv.as_str(), ""));
        let (k, v) = (k.trim(), v.trim());
        let val = p.get(v).cloned().unwrap_or_else(|| v.to_string());
        p.set(k, val);
    }
    if let Some(a) = accent.filter(|a| !a.is_empty()) {
        let val = p.get(&a).cloned().unwrap_or(a);
        p.set("accent", val);
    }
    crate::import::hue_audit(&p)?;
    let bg = Color::parse(p.get("background").ok_or_else(|| Error::failed("the scheme has no background color"))?).map_err(|m| Error::bad_value(format!("background: {m}")))?;
    let variant = ystr("variant").unwrap_or_else(|| if bg.lum() > 0.4 { "light".into() } else { "dark".into() });
    let slug = slug.filter(|s| !s.is_empty()).unwrap_or_else(|| {
        let re = regex::Regex::new("[^a-z0-9]+").unwrap();
        re.replace_all(&name.to_lowercase(), "-").trim_matches('-').to_string()
    });
    let source = format!("base16 import: {}", src.to_string_lossy());
    crate::import::write_theme(&slug, &name, &author, &source, &variant, &p, out_root.as_deref())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{default_in, desktop_exec};

    fn exec_of(name: &str, exec_line: &str) -> crate::error::Result<Vec<String>> {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join(name);
        std::fs::write(&p, format!("[Desktop Action x]\nExec=wrong\n[Desktop Entry]\nName=App\n{exec_line}[Desktop Action y]\nExec=later\n")).unwrap();
        desktop_exec(p.to_str().unwrap()).map(|v| v.into_iter().map(|w| w.replace(d.path().to_str().unwrap(), "DIR")).collect())
    }

    #[test]
    fn an_exec_line_is_split_as_glib_splits_it_and_its_field_codes_are_dropped() {
        let words = |l: &str| exec_of("a.desktop", l).unwrap();
        assert_eq!(words("Exec=app --new-window %U\n"), ["app", "--new-window"]);
        // quoted words keep their spaces, and a quoted or inner # is a character
        assert_eq!(words("Exec=\"/opt/My App/run\" --title \"a  b\" 'c d' \"#tag\" x#y %f\n"), ["/opt/My App/run", "--title", "a  b", "c d", "#tag", "x#y"]);
        assert_eq!(words("Exec=sh -c \"echo \\\"hi\\\"\"\n"), ["sh", "-c", "echo \"hi\""]);
        // a # that starts a word unquoted starts a comment to GLib (and so
        // to GIO, which starts the app): the desktop entry spec has such a
        // word quoted
        assert_eq!(words("Exec=app --color #fff %u\n"), ["app", "--color"]);
        // no Exec line, an empty or blank one, or only field codes: gio launch
        for l in ["", "Exec=\n", "Exec=   \n", "Exec=%U\n"] {
            assert_eq!(words(l), ["gio", "launch", "DIR/a.desktop"], "{l:?}");
        }
    }

    #[test]
    fn an_exec_line_with_an_open_quote_is_an_error_that_names_the_file() {
        let e = exec_of("q.desktop", "Exec=app \"open\n").unwrap_err();
        assert!(e.msg.contains("q.desktop: Exec= is not a command line ("), "{}", e.msg);
        // a line that is all comment
        let e = exec_of("c.desktop", "Exec=#app\n").unwrap_err();
        assert!(e.msg.contains("c.desktop: Exec= is not a command line ("), "{}", e.msg);
    }

    #[test]
    fn a_keys_default_is_read_with_entities_past_a_comment_and_only_for_its_own_schema() {
        let xml = "<!DOCTYPE l [ <!ENTITY a \"'teal'\"> ]><l xmlns:x=\"urn:x\">\
            <schema id=\"other\"><key name=\"k\"><default>'red'</default></key></schema>\
            <schema id=\"s\"><key name=\"j\"><default>1</default></key>\
            <key name=\"k\" x:n=\"1\"><summary>x</summary><default> <!-- c -->&a;\n<b/>tail</default></key>\
            <x:key name=\"n\"><default>2</default></x:key><key name=\"none\"/><key name=\"empty\"><default/></key></schema></l>";
        assert_eq!(default_in(xml, "s", "k"), Ok(Some("'teal'".to_string())));
        assert_eq!(default_in(xml, "other", "k"), Ok(Some("'red'".to_string())));
        assert_eq!(default_in(xml, "s", "j"), Ok(Some("1".to_string())));
        // a key in a namespace is not a schema's key; one without a default has none
        assert_eq!(default_in(xml, "s", "n"), Ok(None));
        assert_eq!(default_in(xml, "s", "none"), Ok(None));
        assert_eq!(default_in(xml, "missing", "k"), Ok(None));
        assert_eq!(default_in(xml, "s", "empty"), Err("the <default> of s's key empty is empty".to_string()));
    }

    #[test]
    fn xml_that_is_not_well_formed_is_an_error_not_a_missing_default() {
        assert!(default_in("<schemalist><schema id=\"s\"><key name=\"k\"></schema></schemalist>", "s", "k").is_err());
        assert!(default_in("", "s", "k").is_err());
    }
}
