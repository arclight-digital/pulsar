//! The sandbox's side: git's ext:: transport (connect) and the sandbox's
//! `gh`, which does `gh pr create` and nothing else.

use crate::proc::{git, os_error, say, Failed};
use serde_json::{json, Value};
use crate::sock;
use std::ffi::{OsStr, OsString};
use std::io::{Read, Write};
use std::mem::ManuallyDrop;
use std::os::fd::FromRawFd;
use std::os::unix::ffi::OsStrExt;

/// git's ext:: transport: our stdio is the git protocol stream.
pub fn connect(sock_path: &OsStr, service: &OsStr, remote: &OsStr) -> Result<i32, Failed> {
    let mut s = sock::connect(sock_path).map_err(|e| os_error(&e, Some(sock_path)))?;
    let proto = std::env::var_os("GIT_PROTOCOL").unwrap_or_default();
    let header = [service.as_bytes(), b" ", remote.as_bytes(), b" ", proto.as_bytes(), b"\n"].concat();
    // the gate reads the line as text
    if std::str::from_utf8(&header).is_err() {
        return Err(Failed("the service, remote or GIT_PROTOCOL is not UTF-8".into()));
    }
    if let Err(e) = s.write_all(&header) {
        // the gate said no and closed: what it said is still there to read
        if e.kind() != std::io::ErrorKind::BrokenPipe {
            return Err(os_error(&e, None));
        }
    }
    let mut up = s.try_clone().map_err(|e| os_error(&e, None))?;
    std::thread::spawn(move || {
        let mut stdin = ManuallyDrop::new(unsafe { std::fs::File::from_raw_fd(0) });
        let mut b = vec![0u8; 65536];
        loop {
            match stdin.read(&mut b) {
                Ok(0) => break,
                Ok(n) => {
                    if up.write_all(&b[..n]).is_err() {
                        return;
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => return,
            }
        }
        let _ = up.shutdown(std::net::Shutdown::Write);
    });
    let mut stdout = ManuallyDrop::new(unsafe { std::fs::File::from_raw_fd(1) });
    let mut b = vec![0u8; 65536];
    loop {
        let n = match s.read(&mut b) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(os_error(&e, None)),
        };
        stdout.write_all(&b[..n]).map_err(|e| os_error(&e, None))?;
    }
    Ok(0)
}

/// The sandbox's `gh`: `gh pr create` and nothing else.
pub fn gh(sock_path: &OsStr, args: &[OsString]) -> Result<i32, Failed> {
    let Some(args) = args.iter().map(|a| a.to_str()).collect::<Option<Vec<&str>>>() else {
        return Err(Failed("gh: an argument is not UTF-8".into()));
    };
    if args.len() < 2 || args[..2] != ["pr", "create"] {
        say("gh: only `gh pr create` works in Pulsar's sandbox, through its gate. Ask the user for anything else on GitHub.")?;
        return Ok(1);
    }
    let (mut title, mut body, mut base, mut head): (Option<String>, Option<String>, Option<String>, Option<String>) =
        (None, None, None, None);
    let (mut draft, mut fill) = (false, false);
    let mut rest = args[2..].iter();
    while let Some(&a) = rest.next() {
        // --name=value, or the value in the next argument
        let (name, inline) = match a.split_once('=') {
            Some((k, v)) if ["--title", "--body", "--base", "--head", "--body-file"].contains(&k) => (k, Some(v)),
            _ => (a, None),
        };
        let mut value = || -> Result<Option<String>, Failed> {
            match inline.or_else(|| rest.next().copied()) {
                Some(v) => Ok(Some(v.to_string())),
                None => {
                    say(&format!("gh: {name} needs a value"))?;
                    Ok(None)
                }
            }
        };
        match name {
            "-t" | "--title" => title = Some(match value()? { Some(v) => v, None => return Ok(1) }),
            "-b" | "--body" => body = Some(match value()? { Some(v) => v, None => return Ok(1) }),
            "-B" | "--base" => base = Some(match value()? { Some(v) => v, None => return Ok(1) }),
            "-H" | "--head" => head = Some(match value()? { Some(v) => v, None => return Ok(1) }),
            "-F" | "--body-file" => {
                let Some(path) = value()? else { return Ok(1) };
                let bytes = if path == "-" {
                    let mut b = Vec::new();
                    std::io::stdin().read_to_end(&mut b).map_err(|e| os_error(&e, None))?;
                    b
                } else {
                    std::fs::read(&path).map_err(|e| os_error(&e, Some(OsStr::new(&path))))?
                };
                body = Some(String::from_utf8(bytes).map_err(|_| Failed(format!("gh: {path}: not UTF-8")))?);
            }
            "-d" | "--draft" if inline.is_none() => draft = true,
            "-f" | "--fill" if inline.is_none() => fill = true,
            _ => {
                say(&format!(
                    "gh: '{a}' is not supported in the sandbox (use --title, --body, --body-file, --base, --head, --draft, --fill)"
                ))?;
                return Ok(1);
            }
        }
    }
    let one = |args: &[&str]| -> Result<String, Failed> { Ok(git(args, None)?.stdout.trim().to_string()) };
    let head = match head.filter(|h| !h.is_empty()) {
        Some(h) => h,
        None => one(&["rev-parse", "--abbrev-ref", "HEAD"])?,
    };
    if fill && title.as_deref().unwrap_or("").is_empty() {
        title = Some(one(&["log", "-1", "--format=%s"])?);
        if body.is_none() {
            body = Some(one(&["log", "-1", "--format=%b"])?);
        }
    }
    let Some(title) = title.filter(|t| !t.is_empty()) else {
        say("gh: a title is needed (--title, or --fill for the last commit's)")?;
        return Ok(1);
    };
    let remote = one(&["config", &format!("branch.{head}.remote")])?;
    let remote = if remote.is_empty() { "origin".to_string() } else { remote };
    let req = json!({ "draft": draft, "title": title, "body": body, "base": base, "head": head });
    let mut s = sock::connect(sock_path).map_err(|e| os_error(&e, Some(sock_path)))?;
    s.write_all(format!("pr-create {remote}\n{req}\n").as_bytes()).map_err(|e| os_error(&e, None))?;
    let mut buf = Vec::new();
    s.read_to_end(&mut buf).map_err(|e| os_error(&e, None))?;
    let Some(res) = serde_json::from_slice::<Value>(&buf).ok().filter(Value::is_object) else {
        say("gh: no answer from the gate")?;
        return Ok(1);
    };
    if let Some(e) = res.get("error").filter(|e| !e.is_null()) {
        say(&format!("gh: {}", e.as_str().map_or_else(|| e.to_string(), str::to_string)))?;
        return Ok(1);
    }
    let url = res.get("url").and_then(Value::as_str).unwrap_or("");
    let mut out = std::io::stdout().lock();
    out.write_all(format!("{url}\n").as_bytes()).and_then(|_| out.flush()).map_err(|e| os_error(&e, None))?;
    Ok(0)
}
