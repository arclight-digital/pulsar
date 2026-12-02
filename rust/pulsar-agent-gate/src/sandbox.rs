//! The sandbox's side: git's ext:: transport (connect) and the sandbox's
//! `gh`, which does `gh pr create` and nothing else.

use crate::proc::{git, os_error, say, Raised};
use crate::py::{self, Json};
use crate::sock;
use std::ffi::{OsStr, OsString};
use std::io::{Read, Write};
use std::mem::ManuallyDrop;
use std::os::fd::FromRawFd;
use std::os::unix::ffi::OsStrExt;

/// An argument as a str. Python carried bytes that aren't UTF-8 on as
/// surrogate escapes; here they stop the command, with the error Python
/// gave where it wrote such a str out.
fn utf8(a: &OsStr) -> Result<&str, Raised> {
    a.to_str().ok_or_else(|| Raised(py::encode_error(a.as_bytes()).unwrap_or_default()))
}

/// git's ext:: transport: our stdio is the git protocol stream.
pub fn connect(sock_path: &OsStr, service: &OsStr, remote: &OsStr) -> Result<i32, Raised> {
    let mut s = sock::connect(sock_path).map_err(|e| os_error(&e, None))?;
    let proto = std::env::var_os("GIT_PROTOCOL").unwrap_or_default();
    let header = [service.as_bytes(), b" ", remote.as_bytes(), b" ", proto.as_bytes(), b"\n"].concat();
    // .encode(): a byte that came in as a surrogate escape can't go out
    if let Some(e) = py::encode_error(&header) {
        return Err(Raised(e));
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

/// open(path, encoding="utf-8").read(): universal newlines.
fn read_file(path: &str) -> Result<String, Raised> {
    let b = std::fs::read(path).map_err(|e| os_error(&e, Some(path.as_bytes())))?;
    py::text(&b).ok_or_else(|| Raised(py::decode_error(&b)))
}

/// The sandbox's `gh`: `gh pr create` and nothing else.
pub fn gh(sock_path: &OsStr, args: &[OsString]) -> Result<i32, Raised> {
    let args: Vec<&str> = args.iter().map(|a| utf8(a)).collect::<Result<_, _>>()?;
    if args.len() < 2 || args[..2] != ["pr", "create"] {
        say("gh: only `gh pr create` works in Pulsar's sandbox, through its gate. Ask the user for anything else on GitHub.")?;
        return Ok(1);
    }
    let mut req = Json::obj();
    req.set("draft", Json::Bool(false));
    let mut rest: Vec<String> = args[2..].iter().map(|a| a.to_string()).collect();
    let mut fill = false;
    let mut i = 0;
    let opt = |v: Option<&String>| v.map_or(Json::Null, |s| Json::Str(s.clone()));
    while i < rest.len() {
        let a = rest[i].clone();
        let val = rest.get(i + 1);
        match a.as_str() {
            "-t" | "--title" => {
                req.set("title", opt(val));
                i += 2;
            }
            "-b" | "--body" => {
                req.set("body", opt(val));
                i += 2;
            }
            "-F" | "--body-file" => {
                let body = match val.map(String::as_str) {
                    // stdin is read as it comes (no newline translation)
                    Some("-") => {
                        let mut b = Vec::new();
                        std::io::stdin().read_to_end(&mut b).map_err(|e| os_error(&e, None))?;
                        // Python read it with surrogate escapes and went on;
                        // here it stops (a String can't hold one)
                        String::from_utf8(b).map_err(|e| Raised(py::decode_error(e.as_bytes())))?
                    }
                    Some(p) => read_file(p)?,
                    // open(None)
                    None => {
                        return Err(Raised("TypeError: expected str, bytes or os.PathLike object, not NoneType".into()))
                    }
                };
                req.set("body", Json::Str(body));
                i += 2;
            }
            "-B" | "--base" => {
                req.set("base", opt(val));
                i += 2;
            }
            "-H" | "--head" => {
                req.set("head", opt(val));
                i += 2;
            }
            "-d" | "--draft" => {
                req.set("draft", Json::Bool(true));
                i += 1;
            }
            "-f" | "--fill" => {
                fill = true;
                i += 1;
            }
            _ if a.split_once('=').is_some_and(|(k, _)| {
                ["--title", "--body", "--base", "--head", "--body-file"].contains(&k)
            }) =>
            {
                let (k, v) = a.split_once('=').unwrap();
                rest.splice(i..i + 1, [k.to_string(), v.to_string()]);
            }
            _ => {
                say(&format!(
                    "gh: '{a}' is not supported in the sandbox (use --title, --body, --body-file, --base, --head, --draft, --fill)"
                ))?;
                return Ok(1);
            }
        }
    }
    let head = match req.get("head").filter(|v| v.truthy()) {
        Some(h) => h.clone(),
        None => Json::Str(py::strip(&git(&["rev-parse", "--abbrev-ref", "HEAD"], None)?.stdout).to_string()),
    };
    req.set("head", head.clone());
    if fill && !req.get("title").is_some_and(Json::truthy) {
        let title = py::strip(&git(&["log", "-1", "--format=%s"], None)?.stdout).to_string();
        req.set("title", Json::Str(title));
        // setdefault's argument is worked out whether it is used or not
        let body = py::strip(&git(&["log", "-1", "--format=%b"], None)?.stdout).to_string();
        if !req.has("body") {
            req.set("body", Json::Str(body));
        }
    }
    if !req.get("title").is_some_and(Json::truthy) {
        say("gh: a title is needed (--title, or --fill for the last commit's)")?;
        return Ok(1);
    }
    let key = format!("branch.{}.remote", head.str());
    let remote = py::strip(&git(&["config", &key], None)?.stdout).to_string();
    let remote = if remote.is_empty() { "origin".to_string() } else { remote };
    let mut s = sock::connect(sock_path).map_err(|e| os_error(&e, None))?;
    s.write_all(format!("pr-create {remote}\n{}\n", req.dumps()).as_bytes()).map_err(|e| os_error(&e, None))?;
    let mut buf = Vec::new();
    s.read_to_end(&mut buf).map_err(|e| os_error(&e, None))?;
    let Some(res) = std::str::from_utf8(&buf).ok().and_then(py::loads) else {
        say("gh: no answer from the gate")?;
        return Ok(1);
    };
    if !matches!(res, Json::Obj(_)) {
        return Err(Raised(format!("AttributeError: '{}' object has no attribute 'get'", res.type_name())));
    }
    if let Some(e) = res.get("error").filter(|e| e.truthy()) {
        say(&format!("gh: {}", e.str()))?;
        return Ok(1);
    }
    // print(): stdout is flushed as Python exits, and a flush that fails
    // there makes the exit status 120
    let url = res.get("url").cloned().unwrap_or(Json::s("")).str();
    let mut out = std::io::stdout().lock();
    if out.write_all(format!("{url}\n").as_bytes()).and_then(|_| out.flush()).is_err() {
        return Ok(120);
    }
    Ok(0)
}
