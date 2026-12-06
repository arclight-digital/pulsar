//! pulsar agent disk: what's taking the disk agents write to. Free space
//! on /var, the room suspend needs, and the big things in /var/tmp,
//! ~/.cache and the sessions' scratch folders, which is where an agent's
//! leftovers end up; --delete removes one of those, and nothing else.
//! suspend_need and free_bytes are here too, for doctor.

use crate::common::{self, die, errexit, exit, out};
use crate::run;
use std::process::Command;

pub fn agent_scratch() -> String {
    common::env_or("PULSAR_AGENT_SCRATCH", "/var/tmp/pulsar-agents")
}

fn disk_tmp() -> String {
    common::env_or("PULSAR_DISK_TMP", "/var/tmp")
}

/// The two roots: (kind, folder).
fn disk_roots() -> Vec<(&'static str, String)> {
    let cache = common::xdg_home("CACHE", ".cache");
    vec![("tmp", disk_tmp()), ("cache", cache)]
}

/// Whether a path is one agent disk lists, so may delete: an entry right
/// in a root, or a session's scratch folder. Never a root itself, never
/// through a symlink, never the scratch root.
fn disk_deletable(p: &str) -> bool {
    // exactly as written, resolved: no symlink, no .., nothing relative, exists
    if !std::fs::canonicalize(p).is_ok_and(|real| real.as_os_str() == p) {
        return false;
    }
    let sc = agent_scratch();
    if p == sc {
        return false;
    }
    if let Some(rest) = p.strip_prefix(&format!("{sc}/")) {
        return !rest.contains('/');
    }
    let d = std::path::Path::new(p).parent();
    disk_roots().iter().any(|(_, root)| d == Some(std::path::Path::new(root)))
}

pub fn collate(a: &str, b: &str) -> std::cmp::Ordering {
    use std::ffi::CString;
    let (ca, cb) = (CString::new(a).unwrap_or_default(), CString::new(b).unwrap_or_default());
    let r = unsafe { libc::strcoll(ca.as_ptr(), cb.as_ptr()) };
    if r != 0 {
        return r.cmp(&0);
    }
    a.as_bytes().cmp(b.as_bytes())
}

/// Room to suspend: with PreserveVideoMemoryAllocations the NVIDIA driver
/// writes the GPU's memory to TemporaryFilePath as the machine suspends,
/// and aborts the suspend when it can't. (bytes, path) when it applies.
pub fn suspend_need() -> Option<(String, String)> {
    let params = common::env_or("PULSAR_NVIDIA_PARAMS", "/proc/driver/nvidia/params");
    let smi = common::env_or("PULSAR_NVIDIA_SMI", "nvidia-smi");
    if !common::readable(&params) {
        return None;
    }
    let text = std::fs::read(&params).ok()?;
    let text = String::from_utf8_lossy(&text);
    if !text.lines().any(|l| l == "PreserveVideoMemoryAllocations: 1") {
        return None;
    }
    let p: Vec<&str> = text
        .lines()
        .filter_map(|l| l.strip_prefix("TemporaryFilePath: \"").and_then(|r| r.strip_suffix('"')))
        .collect();
    let mut p = p.join("\n");
    if p.is_empty() {
        p = "/tmp".into();
    }
    // every GPU's memory in MiB, a line each; nvidia-smi failing (even
    // after printing a size) is no answer
    let (st, o) = run::capture(
        Command::new(&smi).args(["--query-gpu=memory.total", "--format=csv,noheader,nounits"]),
        None,
        true,
    );
    if st != 0 {
        return None;
    }
    let mib: i64 = String::from_utf8_lossy(&o)
        .lines()
        .map(|l| l.split_whitespace().next().and_then(|w| w.parse::<i64>().ok()).unwrap_or(0))
        .sum();
    if mib <= 0 {
        return None;
    }
    Some((mib.wrapping_mul(1048576).to_string(), p))
}

/// Free bytes on the filesystem holding a path, or its nearest existing parent.
pub fn free_bytes(path: &str) -> String {
    let df = common::env_or("PULSAR_DF", "df");
    let mut p = path.to_string();
    while !common::exists(&p) && p != "/" {
        p = match std::path::Path::new(&p).parent() {
            Some(d) if !d.as_os_str().is_empty() => d.to_string_lossy().into_owned(),
            _ => "/".into(),
        };
    }
    let (_, o) = run::capture(Command::new(&df).args(["-B1", "--output=avail", &p]), None, true);
    // the digits of df's last line
    let s = String::from_utf8_lossy(&o);
    s.lines().last().unwrap_or("").chars().filter(|c| c.is_ascii_digit()).collect()
}

const USAGE: &str = "usage: pulsar agent disk [--json] | --delete <path>";

pub fn agent_disk(json: bool, args: &[String]) -> ! {
    match args.first().map(String::as_str).unwrap_or("") {
        "-h" | "--help" => {
            out(&format!("{USAGE}\n"));
            exit(0)
        }
        "--delete" => {
            if args.len() != 2 {
                die(USAGE);
            }
            let p = &args[1];
            if !disk_deletable(p) {
                die(&format!("not one of the things agent disk lists: {p}"));
            }
            let (st, o) = run::capture(Command::new("du").args(["-sb", "--", p]), None, true);
            // du's line is the size, a tab, the path
            let b = if st == 0 { String::from_utf8_lossy(&o).split('\t').next().unwrap_or("").to_string() } else { "0".into() };
            errexit(run::status(Command::new("rm").args(["-rf", "--one-file-system", "--", p])));
            if common::exists(p) {
                die(&format!("could not delete all of {p}"));
            }
            out(&format!("deleted {p} ({})\n", common::human_bytes(if b.is_empty() { "0" } else { &b })));
            exit(0)
        }
        "" => {}
        _ => die(USAGE),
    }
    let free = free_bytes(&disk_tmp());
    let (need_b, spath) = suspend_need().unwrap_or_default();
    let scratch = agent_scratch();
    let min = common::env_or("PULSAR_DISK_MIN", "1000000000");
    let mut found: Vec<(&str, String)> = Vec::new();
    if common::is_dir(&scratch) {
        for e in common::matches(&scratch, "*") {
            if common::is_dir(&e) && !common::is_link(&e) {
                found.push(("session", e));
            }
        }
    }
    for (kind, root) in disk_roots() {
        if !common::is_dir(&root) {
            continue;
        }
        // every entry, then the ones named with a leading dot
        for e in common::matches(&root, "*").into_iter().chain(common::matches(&root, ".[!.]*")) {
            if common::exists(&e) && !common::is_link(&e) && e != scratch {
                found.push((kind, e));
            }
        }
    }
    // sizes at idle priority: ~/.cache can be tens of GB of small files
    let mut rows: Vec<crate::jv::Value> = Vec::new();
    for (kind, e) in &found {
        let (st, o) = run::capture(Command::new("nice").args(["-n", "19", "ionice", "-c3", "du", "-sb", "--", e]), None, true);
        if st != 0 {
            continue;
        }
        let b = String::from_utf8_lossy(&o).split('\t').next().unwrap_or("").to_string();
        if b.is_empty() {
            continue;
        }
        // a session's folder is listed whatever its size: it's named
        if *kind != "session" {
            match (b.parse::<i64>(), min.parse::<i64>()) {
                (Ok(x), Ok(m)) if x >= m => {}
                _ => continue,
            }
        }
        // gone since it was measured: not listed
        let Ok(t) = std::fs::symlink_metadata(e).map(|m| std::os::unix::fs::MetadataExt::mtime(&m)) else { continue };
        let Some(bv) = crate::jv::value(b.as_bytes()) else { continue };
        let tv = crate::jv::Value::from(t);
        let mut row = crate::jv::json!({"kind": kind, "path": e, "bytes": bv, "modified": tv});
        if *kind == "session" {
            row["session"] = crate::jv::Value::from(e.rsplit('/').next().unwrap_or(""));
        }
        rows.push(row);
    }
    // largest first; rows of the same size keep their order
    rows.sort_by(|a, b| crate::jv::cmp(&b["bytes"], &a["bytes"]));
    if json {
        use crate::jv::{json, Value};
        let Some(f) = (if free.is_empty() { Some(Value::Null) } else { crate::jv::value(free.as_bytes()) }) else { exit(2) };
        // a need that is no number ends the run with status 5
        let need = if need_b.is_empty() { Some(Value::Null) } else { crate::jv::value(need_b.as_bytes()).filter(Value::is_number) };
        let Some(need) = need else { exit(5) };
        out(&format!(
            "{}\n",
            crate::jv::compact(&json!({"free": f, "suspend_need": need,
                "suspend_path": if spath.is_empty() { Value::Null } else { Value::from(spath.as_str()) }, "items": rows}))
        ));
        exit(0);
    }
    let mut head = format!("{} free", common::human_bytes(if free.is_empty() { "0" } else { &free }));
    if !need_b.is_empty() {
        head.push_str(&format!("; suspend needs {} in {}", common::human_bytes(&need_b), spath));
    }
    out(&format!("{head}\n"));
    let mut st = 0;
    let mut o = String::new();
    for r in &rows {
        match crate::jv::tsv(&[r["bytes"].clone(), r["path"].clone()]) {
            Some(l) => o.push_str(&format!("{l}\n")),
            None => {
                st = 5;
                break;
            }
        }
    }
    let o = o.into_bytes();
    for l in String::from_utf8_lossy(&o).split_inclusive('\n') {
        // each line is bytes<TAB>path; a last line with no newline is skipped
        let Some(l) = l.strip_suffix('\n') else { break };
        let l = l.trim_matches('\t');
        let (b, e) = match l.split_once('\t') {
            Some((b, e)) => (b, e.trim_start_matches('\t')),
            None => (l, ""),
        };
        out(&format!("{:>8}  {}\n", common::human_bytes(b), common::tilde(e)));
    }
    exit(st)
}
