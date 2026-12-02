//! Which agent session this server serves, found as the original found it:
//! `pulsar agent whoami` first, and failing that, for an agent in the
//! agents toolbox, the session record in the environment of the agent that
//! started it through flatpak-spawn.

use crate::pystr::PyStr;
use crate::unicode;

/// A session or job name as the CLI takes it, or None: never an option.
pub fn session_name(v: &PyStr) -> Option<PyStr> {
    let ok = !v.is_empty()
        && !v.starts_with("-")
        && v.0.iter().all(|&c| unicode::is_alnum(c) || c == '-' as u32 || c == '_' as u32);
    ok.then(|| v.clone())
}

fn proc_file(pid: i64, name: &str) -> std::io::Result<Vec<u8>> {
    std::fs::read(format!("/proc/{pid}/{name}"))
}

/// The PPid line of /proc/<pid>/status (`^PPid:\s*(\d+)`, multiline).
fn ppid(status: &str) -> i64 {
    let line_starts = std::iter::once(0).chain(status.match_indices('\n').map(|(i, _)| i + 1));
    for at in line_starts {
        if let Some(tail) = status[at..].strip_prefix("PPid:") {
            // \s* may run on past the line's end, as the regex's does
            let tail = tail.trim_start_matches(|c: char| unicode::is_space(c as u32));
            let digits: String = tail.chars().take_while(|c| c.is_ascii_digit()).collect();
            if !digits.is_empty() {
                return digits.parse().unwrap_or(0);
            }
        }
    }
    0
}

/// PULSAR_SESSION_RECORD from pid's environment or its nearest parent's
/// that has one, as the CLI reads it (<session>.session), or None. Not past
/// the container: conmon carries the environment of whoever ran toolbox
/// run, which names that shell's session, not the agent's.
fn record_from(mut pid: i64) -> Option<PyStr> {
    for _ in 0..8 {
        if pid <= 1 {
            return None;
        }
        let comm = proc_file(pid, "comm").ok()?;
        if comm.starts_with(b"conmon") {
            return None;
        }
        let env = proc_file(pid, "environ").ok()?;
        let status = proc_file(pid, "status").ok()?;
        let status = String::from_utf8_lossy(&status);
        for e in env.split(|&b| b == 0) {
            if let Some(v) = e.strip_prefix(b"PULSAR_SESSION_RECORD=") {
                let v = String::from_utf8_lossy(v).to_string();
                let base = v.rsplit('/').next().unwrap_or("");
                if let Some(stem) = base.strip_suffix(".session") {
                    if session_name(&PyStr::from(stem)).is_some() {
                        return Some(PyStr::from(v));
                    }
                }
            }
        }
        pid = ppid(&status);
    }
    None
}

/// The session record of an agent in the agents toolbox, which starts this
/// server on the host through flatpak-spawn: that passes on neither the
/// agent's environment nor a parent to walk up from (the server's parent is
/// flatpak-session-helper). flatpak-spawn itself still holds the fd it gave
/// the server as stdin, and above it in the box is the agent, whose
/// environment names the session even when flatpak-spawn's doesn't (Codex
/// starts its servers with a scrubbed one). Only then: anywhere else the
/// process holding stdin is just the parent, which the CLI walks already.
pub fn caller_record() -> Option<PyStr> {
    let parent = std::os::unix::process::parent_id() as i64;
    let comm = proc_file(parent, "comm").ok()?;
    if !comm.starts_with(b"flatpak-session") {
        return None;
    }
    let mine = std::fs::read_link("/proc/self/fd/0").ok()?;
    let mine = mine.as_os_str().as_encoded_bytes().to_vec();
    // the same open file, whatever kind (a pipe, or the socketpair Node uses)
    if !(mine.starts_with(b"pipe:") || mine.starts_with(b"socket:")) {
        return None;
    }
    let me = std::process::id() as i64;
    for entry in std::fs::read_dir("/proc").ok()?.flatten() {
        let name = entry.file_name();
        let Some(p) = name.to_str().filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())) else {
            continue;
        };
        let Ok(p) = p.parse::<i64>() else { continue };
        if p == me {
            continue;
        }
        let Ok(fds) = std::fs::read_dir(format!("/proc/{p}/fd")) else { continue };
        for fd in fds.flatten() {
            match std::fs::read_link(fd.path()) {
                Ok(target) if target.as_os_str().as_encoded_bytes() == mine.as_slice() => {}
                _ => continue,
            }
            if let Some(rec) = record_from(p) {
                return Some(rec);
            }
            break;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_that_cant_be_options() {
        assert!(session_name(&PyStr::from("a-b_c9")).is_some());
        assert!(session_name(&PyStr::from("caf\u{e9}")).is_some());
        assert!(session_name(&PyStr::from("-x")).is_none());
        assert!(session_name(&PyStr::from("a b")).is_none());
        assert!(session_name(&PyStr::from("")).is_none());
        // a vowel sign is alphabetic to Rust, not alphanumeric to Python
        assert!(session_name(&PyStr::from("a\u{93e}")).is_none());
    }

    #[test]
    fn ppid_from_status() {
        assert_eq!(ppid("Name:\tx\nPPid:\t42\nTracerPid:\t0\n"), 42);
        assert_eq!(ppid("Name:\tx\n"), 0);
    }
}
