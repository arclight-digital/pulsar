//! What `pulsar report` makes of its sources, on JSON (crate::jv): each
//! source's shape, the assembled document, the redaction pass over every
//! string in it, and the text it is read as. A None is JSON of a shape
//! that can't be read here (a number where an object goes): the caller
//! leaves that part out, or the report.

use crate::jv::{self, json, Value};
use fancy_regex::Regex;

/// A command's output as its lines, the empty ones left out.
pub fn lines(b: &[u8]) -> Vec<Value> {
    String::from_utf8_lossy(b).split('\n').filter(|l| !l.is_empty()).map(Value::from).collect()
}

/// The names to redact: each line once, in order, never "root".
pub fn users(b: &[u8]) -> Vec<String> {
    let mut u: Vec<String> = String::from_utf8_lossy(b).split('\n').filter(|l| !l.is_empty() && *l != "root").map(String::from).collect();
    u.sort_by(|a, b| a.chars().cmp(b.chars()));
    u.dedup();
    u
}

/// coredumpctl's list (JSON) -> this user's crashes, a line each: pid,
/// time, signal and executable, tabs between. A value's rows stop at its
/// first entry that can't be read (no uid, a field that is no text or
/// number), and text that is not JSON gives none.
pub fn crash_rows(js: &[u8], uid: &[u8]) -> String {
    let me = jv::value(uid);
    let mut out = String::new();
    'vals: for v in jv::values(js).unwrap_or_default() {
        for it in jv::items_opt(&v) {
            let Some(u) = jv::key(it, "uid") else { continue 'vals };
            if me.as_ref().is_none_or(|m| jv::cmp(u, m).is_ne()) {
                continue;
            }
            let row: Option<Vec<Value>> = ["pid", "time", "sig", "exe"].iter().map(|k| jv::key(it, k).cloned()).collect();
            match row.and_then(|r| jv::tsv(&r)) {
                Some(l) => {
                    out.push_str(&l);
                    out.push('\n');
                }
                None => continue 'vals,
            }
        }
    }
    out
}

/// A journal entry's time: its microseconds since 1970 as a date.
fn stamp(e: &Value) -> Option<String> {
    let n = match jv::alt(jv::key(e, "__REALTIME_TIMESTAMP")?, "0".into()) {
        Value::Number(n) => n.as_f64()?,
        Value::String(s) => jv::tonumber(&s)?.as_f64()?,
        _ => return None,
    };
    Some(jv::todate((n / 1_000_000.0).floor() as i64))
}

fn entry(e: &Value, unit: bool) -> Option<Value> {
    let mut o = jv::Map::new();
    o.insert("time".into(), stamp(e)?.into());
    if unit {
        // UNIT/USER_UNIT name the unit a systemd message is ABOUT; without
        // them every "Failed to start x" is attributed to init.scope.
        let mut u = Value::from("?");
        for k in ["UNIT", "USER_UNIT", "_SYSTEMD_USER_UNIT", "_SYSTEMD_UNIT", "SYSLOG_IDENTIFIER"] {
            let x = jv::key(e, k)?;
            if jv::truthy(x) {
                u = x.clone();
                break;
            }
        }
        o.insert("unit".into(), u);
    }
    o.insert("priority".into(), jv::tostring(&jv::alt(jv::key(e, "PRIORITY")?, "?".into())).into());
    let m = jv::key(e, "MESSAGE")?;
    o.insert("message".into(), if m.is_string() { m.clone() } else { "<binary message>".into() });
    Some(Value::Object(o))
}

/// A crashed process's journal lines (journalctl -o json's entries).
pub fn crash_journal(entries: &[Value]) -> Option<Value> {
    entries.iter().map(|e| entry(e, false)).collect::<Option<Vec<Value>>>().map(Value::Array)
}

/// A journal section of the report.
pub fn journal(entries: &[Value], note: &str) -> Option<Value> {
    let lines = entries.iter().map(|e| entry(e, true)).collect::<Option<Vec<Value>>>()?;
    let mut v = json!({ "lines": lines });
    if !note.is_empty() {
        v["note"] = note.into();
    }
    Some(v)
}

/// A timestamp without the " (2h ago)" at its end, which is true once; a
/// saved report outlives it.
fn no_ago(t: &str) -> &str {
    let Some(body) = t.strip_suffix(')') else { return t };
    let from = body.rfind(')').map_or(0, |i| i + 1);
    match body[from..].find(" (") {
        Some(i) => &t[..from + i],
        None => t,
    }
}

/// One crash: coredumpctl's fields (name <TAB> value a line), the
/// crashing thread's frames, and its journal lines.
pub fn crash(fields: &str, frames: &str, journal: Value) -> Value {
    let mut f: Vec<(&str, Option<&str>)> = Vec::new();
    for l in fields.split('\n').filter(|l| !l.is_empty()) {
        let mut p = l.split('\t');
        let (k, v) = (p.next().unwrap_or(""), p.next());
        match f.iter_mut().find(|(x, _)| *x == k) {
            Some(slot) => slot.1 = v,
            None => f.push((k, v)),
        }
    }
    let get = |k: &str| f.iter().find(|(x, _)| *x == k).and_then(|(_, v)| *v);
    let pid = get("PID").unwrap_or("").split(' ').next().filter(|p| !p.is_empty()).and_then(jv::tonumber);
    json!({"executable": get("Executable"), "pid": pid, "signal": get("Signal"), "time": no_ago(get("Timestamp").unwrap_or("")),
        "package": get("Package"), "unit": get("User Unit").or(get("Unit")), "command_line": get("Command Line"),
        "stack": frames.split('\n').filter(|l| !l.is_empty()).collect::<Vec<_>>(), "journal": journal})
}

/// The graphics section; `tainted` a number where the kernel's is one.
pub fn graphics(kernel: &str, tainted: &str, cmdline: &str, nvidia: &str, secure_boot: &str, names: Value, devices: Value) -> Value {
    let or_null = |s: &str| if s.is_empty() { Value::Null } else { Value::from(s) };
    json!({"kernel": kernel, "tainted": jv::tonumber(tainted).unwrap_or_else(|| tainted.into()), "cmdline": cmdline,
        "nvidia_driver": or_null(nvidia), "secure_boot": or_null(secure_boot), "gpu_names": names, "display_devices": devices})
}

/// flatpak's columns (tab-separated lines) as objects with these names,
/// the first always there, the rest "" where a line has none.
pub fn table(b: &[u8], names: &[&str]) -> Value {
    let text = String::from_utf8_lossy(b);
    let rows = text.split('\n').filter(|l| !l.is_empty()).map(|l| {
        let f: Vec<&str> = l.split('\t').collect();
        let mut o = jv::Map::new();
        for (i, n) in names.iter().enumerate() {
            o.insert((*n).into(), f.get(i).copied().unwrap_or("").into());
        }
        Value::Object(o)
    });
    Value::Array(rows.collect())
}

/// The sections of the report, put together.
pub struct Parts {
    pub lines: Value,
    pub doctor: Value,
    pub status: Value,
    pub manifest: Value,
    pub failed_system: Value,
    pub failed_user: Value,
    pub journal_system: Value,
    pub journal_user: Value,
    pub graphics: Value,
    pub flatpak: Value,
    pub crash: Value,
}

pub fn assemble(version: &str, generated: i64, p: Parts) -> Value {
    let mut v = json!({
        "report": {"schema": 1, "tool": format!("pulsar {version}"), "generated": jv::todate(generated), "journal_lines": p.lines,
            "note": "hostname, username, home path, MAC/IPv4, email addresses and secret-shaped values are redacted; best effort"},
        "doctor": p.doctor, "status": p.status, "manifest": p.manifest,
        "units": {"failed_system": p.failed_system, "failed_user": p.failed_user},
        "journal": {"system": p.journal_system, "user": p.journal_user},
        "graphics": p.graphics, "flatpak": p.flatpak});
    if !p.crash.is_null() {
        v["crash"] = p.crash;
    }
    v
}

// ---------------------------------------------------------------------------
// redaction
// ---------------------------------------------------------------------------

enum Rule {
    /// every match replaced: by the text, after its group `k` where the
    /// rule keeps one
    Re(Regex, bool, &'static str),
    /// every occurrence of the first replaced by the second
    Lit(String, &'static str),
}

/// The redaction pass, over every string in the finished document.
/// Literal replacement rather than regex for the identifying values: a
/// hostname carries dots, and a regex built from one would match more than
/// the hostname.
pub struct Scrub(Vec<Rule>);

impl Scrub {
    /// The rules, for this home, hostname and these user names. The
    /// patterns use lookahead and lookbehind, which fancy-regex reads. None
    /// where one does not compile.
    pub fn new(home: &str, host: &str, users: &[String]) -> Option<Scrub> {
        let re = |p: &str, f: &str, keep: bool, to: &'static str| {
            let p = if f == "i" { format!("(?i){p}") } else { p.to_string() };
            fancy_regex::RegexBuilder::new(&p).backtrack_limit(usize::MAX).build().ok().map(|r| Rule::Re(r, keep, to))
        };
        let mut r = vec![
            // Secrets by shape, first, before the username pass can split an
            // address or a token around "<user>". An HTTP credential keeps its
            // scheme: "Authorization: Bearer abc" used to lose only the word
            // "Bearer" to the key rule below, and the token after it survived.
            re(r"(?<k>\b(bearer|basic)\s+)[A-Za-z0-9._~+/=-]{8,}", "i", true, "<redacted>")?,
            // Authorization with any other scheme (Token, ApiKey, Digest...):
            // the scheme stays, the rest goes
            re(r###"(?<k>authorization["'=: ]+(?!(?:bearer|basic)\s)(?:[A-Za-z-]+\s+)?)(?!<redacted>)[^\s"',;]+"###, "i", true, "<redacted>")?,
            // a password in a URL (scheme://user:password@host)
            re(r"(?<k>\b[a-z][a-z0-9+.-]*://[^/\s:@]+:)[^/\s@]+@", "i", true, "<redacted>@")?,
            // Tokens whose prefix says what they are, wherever they sit: GitHub,
            // GitLab, OpenAI/Anthropic-style sk- keys, Slack, AWS access key ids.
            re(
                r"\b(gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}|glpat-[A-Za-z0-9_-]{20,}|sk-[A-Za-z0-9_-]{20,}|xox[abprs]-[A-Za-z0-9-]{10,}|AKIA[0-9A-Z]{16})",
                "",
                false,
                "<redacted>",
            )?,
            // A JWT: three base64url parts, the first always "eyJ" ({"...).
            re(r"\beyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}", "", false, "<redacted>")?,
            // An email address needs a dotted domain ending in letters. A systemd
            // instance unit has the same shape (user@1000.service,
            // getty@tty1.service), so a unit-type suffix is never a top-level
            // domain here; and user@host with no dot, as a shell prompt prints
            // it, is left alone.
            re(
                r"[A-Za-z0-9._%+-]+@(?:[A-Za-z0-9-]+\.)+(?!(?:service|socket|timer|target|mount|automount|slice|scope|path|device|swap)\b)[A-Za-z]{2,}\b",
                "",
                false,
                "<email>",
            )?,
        ];
        // a HOME of "/" would otherwise turn every slash into a tilde
        if home.chars().count() > 1 {
            r.push(Rule::Lit(home.to_string(), "~"));
        }
        // a name that is a whole word of its own: ^[a-z_][a-z0-9_-]*$
        let wordy = |u: &str| {
            let mut c = u.chars();
            c.next().is_some_and(|x| x.is_ascii_lowercase() || x == '_') && c.all(|x| x.is_ascii_lowercase() || x.is_ascii_digit() || x == '_' || x == '-')
        };
        for u in users.iter().filter(|u| !u.is_empty()) {
            r.push(Rule::Lit(format!("/var/home/{u}"), "~"));
            r.push(Rule::Lit(format!("/home/{u}"), "~"));
            if u.chars().count() >= 3 && wordy(u) {
                r.push(re(&format!(r"\b{u}\b"), "", false, "<user>")?);
            }
        }
        // The hostname as a whole name only, never inside another word: a
        // machine called "pulsar" must not turn "pulsar-nvidia" into
        // "<hostname>-nvidia". Names that identify nobody and occur all over
        // this report (the Fedora fallback "fedora", localhost) are not
        // redacted at all: on a stock install they mangled the base image,
        // the remotes and the manifest.
        let common = ["fedora", "localhost", "localhost.localdomain", "pulsar", "silverblue", "toolbox"];
        if !host.is_empty() && !common.contains(&host.to_ascii_lowercase().as_str()) {
            let quoted = fancy_regex::escape(host);
            r.push(re(&format!("(?<![A-Za-z0-9_-]){quoted}(?![A-Za-z0-9_-])"), "", false, "<hostname>")?);
        }
        // The value after a key, unless it is a credential scheme the first
        // rule already handled ("Authorization: Bearer <redacted>" stays
        // readable). A key may be one word of a longer name:
        // AWS_SECRET_ACCESS_KEY, GITHUB_TOKEN, SECRET_KEY.
        r.push(re(
            r###"(?<k>[A-Za-z0-9_]*(token|secret|passw(or)?d|api[_-]?key|access[_-]?key|private[_-]?key|bearer)[A-Za-z0-9_]*["'=: ]+)(?!<redacted>)(?!(?:bearer|basic)\s)[^\s"',;]+"###,
            "i",
            true,
            "<redacted>",
        )?);
        r.push(re(r"\b([0-9a-fA-F]{2}:){5}[0-9a-fA-F]{2}\b", "", false, "<mac>")?);
        r.push(re(r"\b(?!127\.)([0-9]{1,3}\.){3}[0-9]{1,3}\b", "", false, "<ipv4>")?);
        Some(Scrub(r))
    }

    /// A string, redacted.
    pub fn text(&self, s: &str) -> String {
        let mut s = s.to_string();
        for rule in &self.0 {
            match rule {
                Rule::Lit(a, b) => {
                    if s.contains(a.as_str()) {
                        s = s.replace(a.as_str(), b);
                    }
                }
                Rule::Re(rx, keep, to) => {
                    let mut out = String::new();
                    let mut at = 0;
                    let mut failed = false;
                    for c in rx.captures_iter(&s) {
                        let Some(m) = c.as_ref().ok().and_then(|c| c.get(0)) else {
                            failed = true;
                            break;
                        };
                        out.push_str(&s[at..m.start()]);
                        if let Some(k) = c.as_ref().ok().filter(|_| *keep).and_then(|c| c.name("k")) {
                            out.push_str(k.as_str());
                        }
                        out.push_str(to);
                        at = m.end();
                    }
                    if failed {
                        // a match that could not be finished: nothing of the
                        // text is shown, rather than a secret it might hold
                        s = "<redacted>".to_string();
                    } else if at > 0 || !out.is_empty() {
                        out.push_str(&s[at..]);
                        s = out;
                    }
                }
            }
        }
        s
    }

    /// Every string value of a document, redacted; its keys are left.
    pub fn walk(&self, v: &mut Value) {
        match v {
            Value::String(s) => *s = self.text(s),
            Value::Array(a) => a.iter_mut().for_each(|x| self.walk(x)),
            Value::Object(o) => o.values_mut().for_each(|x| self.walk(x)),
            _ => {}
        }
    }
}

// ---------------------------------------------------------------------------
// the report as text
// ---------------------------------------------------------------------------

/// The value at a path as text; `d` where it is missing, null or false.
fn or(v: &Value, keys: &[&str], d: &str) -> Option<String> {
    Some(jv::tostring(&jv::alt(jv::path(v, keys)?, d.into())))
}

/// Each item indented by two spaces; "  (none)" for none.
fn rows(out: &mut Vec<String>, items: Vec<String>) {
    if items.is_empty() {
        out.push("  (none)".into());
    } else {
        out.extend(items.into_iter().map(|i| format!("  {i}")));
    }
}

/// What goes after a label: a string's text, nothing for null. None for
/// anything else.
fn added(v: &Value) -> Option<&str> {
    match v {
        Value::Null => Some(""),
        Value::String(s) => Some(s),
        _ => None,
    }
}

/// `pulsar report --text`: the report's lines. None, with the lines up to
/// there, where a part has a shape that can't be shown.
pub fn text(v: &Value, out: &mut Vec<String>) -> Option<()> {
    use jv::{items_opt, key, path, tostring, truthy};
    let s = |keys: &[&str]| path(v, keys).map(tostring);
    out.push(format!("pulsar report  {}  ({})", s(&["report", "generated"])?, s(&["report", "tool"])?));
    out.push(String::new());
    let doctor = if truthy(path(v, &["doctor", "ok"])?) {
        "no failures"
    } else if key(v, "doctor")?.is_null() {
        "unavailable"
    } else {
        "failures"
    };
    out.push(format!("doctor: {doctor}"));
    let mut r = Vec::new();
    for c in items_opt(path(v, &["doctor", "checks"])?) {
        r.push(format!("{}\t{}\t{}", tostring(key(c, "status")?), tostring(key(c, "id")?), tostring(key(c, "summary")?)));
    }
    rows(out, r);
    out.push(String::new());
    out.push("deployments".into());
    let mut r = Vec::new();
    for d in items_opt(path(v, &["status", "deployments"])?) {
        let which = if truthy(key(d, "booted")?) {
            "booted"
        } else if truthy(key(d, "staged")?) {
            "staged"
        } else {
            "-"
        };
        r.push(format!("{which}\t{}\t{}", or(d, &["version"], "?")?, if truthy(key(d, "pinned")?) { "pinned" } else { "" }));
    }
    rows(out, r);
    out.push(String::new());
    out.push(format!("image: {} {} {}", or(v, &["manifest", "image"], "?")?, or(v, &["manifest", "variant"], "")?, or(v, &["manifest", "version"], "?")?));
    out.push(format!(
        "kernel: {}  tainted: {}  nvidia: {}",
        s(&["graphics", "kernel"])?,
        s(&["graphics", "tainted"])?,
        or(v, &["graphics", "nvidia_driver"], "-")?
    ));
    let mut r = Vec::new();
    for d in items_opt(path(v, &["graphics", "display_devices"])?) {
        r.push(format!("{}  {}  driver={}", tostring(key(d, "slot")?), tostring(key(d, "id")?), tostring(key(d, "driver")?)));
    }
    rows(out, r);
    out.push(String::new());
    out.push("failed units".into());
    let mut r = Vec::new();
    for (k, label) in [("failed_system", "system  "), ("failed_user", "user    ")] {
        for u in items_opt(path(v, &["units", k])?) {
            r.push(format!("{label}{}", added(u)?));
        }
    }
    rows(out, r);
    out.push(String::new());
    out.push("journal (warning+, this boot)".into());
    let mut r = Vec::new();
    for k in ["system", "user"] {
        for l in items_opt(path(v, &["journal", k, "lines"])?) {
            r.push(format!("{}  {}  {}", tostring(key(l, "time")?), tostring(key(l, "unit")?), tostring(key(l, "message")?)));
        }
    }
    rows(out, r);
    let note = path(v, &["journal", "system", "note"])?;
    if truthy(note) {
        out.push(format!("  note: {}", tostring(note)));
    }
    out.push(String::new());
    out.push(format!("flatpak: {} apps, {} runtimes", or(v, &["flatpak", "app_count"], "0")?, or(v, &["flatpak", "runtime_count"], "0")?));
    let mut r = Vec::new();
    for x in items_opt(path(v, &["flatpak", "remotes"])?) {
        r.push(format!("remote {}  {}  {}", tostring(key(x, "name")?), tostring(key(x, "url")?), tostring(key(x, "options")?)));
    }
    rows(out, r);
    let c = key(v, "crash")?;
    if truthy(c) {
        out.push(String::new());
        out.push(format!("crash: {}  pid {}  {}", or(c, &["executable"], "?")?, or(c, &["pid"], "?")?, or(c, &["signal"], "")?));
        out.push(format!("  {}  package: {}  unit: {}", or(c, &["time"], "")?, or(c, &["package"], "-")?, or(c, &["unit"], "-")?));
        // the stack's frames; none where there is no stack
        let stack = key(c, "stack")?;
        let mut r = Vec::new();
        if truthy(stack) && crate::deploy::length(stack)? != 0.0 {
            for f in jv::items(stack)? {
                r.push(added(f)?.to_string());
            }
        }
        rows(out, r);
        let mut r = Vec::new();
        for l in items_opt(key(c, "journal")?) {
            r.push(format!("{}  {}", tostring(key(l, "time")?), tostring(key(l, "message")?)));
        }
        rows(out, r);
    }
    out.push(String::new());
    out.push(jv::raw(path(v, &["report", "note"])?));
    Some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// tests/data/report-jq.jsonl: calls of the report's parts (arguments
    /// by name, input) with the output and status each must give. The
    /// outputs were recorded before this code was written, from the
    /// programs it replaced.
    #[test]
    fn the_reports_parts_give_the_recorded_outputs() {
        let mut seen = std::collections::BTreeMap::new();
        for (i, l) in include_str!("../tests/data/report-jq.jsonl").lines().enumerate() {
            let r: Value = serde_json::from_str(l).unwrap();
            let arg = |k: &str| r["arg"][k].as_str().unwrap_or("").to_string();
            let stdin = r["stdin"].as_str().unwrap().as_bytes();
            let kind = r["kind"].as_str().unwrap();
            let line = |v: Value| format!("{}\n", jv::compact(&v));
            let got: Option<String> = match kind {
                "redact" => {
                    let users: Vec<String> = serde_json::from_str(&arg("users")).unwrap();
                    let scrub = Scrub::new(&arg("home"), &arg("host"), &users).unwrap();
                    jv::values(stdin).map(|vals| {
                        vals.into_iter()
                            .map(|mut v| {
                                scrub.walk(&mut v);
                                line(v)
                            })
                            .collect()
                    })
                }
                "text" => jv::values(stdin).and_then(|vals| {
                    let mut out = Vec::new();
                    for v in &vals {
                        text(v, &mut out)?;
                    }
                    Some(out.iter().map(|l| format!("{l}\n")).collect())
                }),
                "journal" => jv::values(stdin).and_then(|e| journal(&e, &arg("note"))).map(line),
                "crash_journal" => jv::values(stdin).and_then(|e| crash_journal(&e)).map(line),
                "crash" => Some(line(crash(&arg("fields"), &arg("frames"), jv::only(arg("journal").as_bytes()).unwrap()))),
                "graphics" => Some(line(graphics(
                    &arg("k"),
                    &arg("t"),
                    &arg("c"),
                    &arg("nv"),
                    &arg("sb"),
                    jv::only(arg("names").as_bytes()).unwrap(),
                    jv::only(arg("devs").as_bytes()).unwrap(),
                ))),
                k => panic!("{k}"),
            };
            if r["status"] == 0 {
                assert_eq!(got.as_deref(), r["out"].as_str(), "{kind}, line {}", i + 1);
            } else {
                assert_eq!(got, None, "{kind}, line {}", i + 1);
            }
            *seen.entry(kind.to_string()).or_insert(0) += 1;
        }
        assert_eq!(seen.len(), 6, "{seen:?}");
        assert!(seen["redact"] >= 20, "{seen:?}");
    }
}
