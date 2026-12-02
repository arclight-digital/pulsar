//! The host's side: the mirror (setup), the socket the sandbox talks to
//! (serve, one child per connection), the policy in the mirror's
//! pre-receive (hook), and `gh pr create` as the user (pr-create).

use crate::http;
use crate::proc::{self, git, git_check, git_timeout, Raised};
use crate::py::{self, Json};
use crate::sock;
use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::Command;
use std::time::Duration;

const SERVICES: [&str; 2] = ["upload-pack", "receive-pack"];
// children serving the sandbox at once; more wait their turn by being refused
const MAX_CHILDREN: usize = 8;
const REMOTE_URLS: &str = r"^remote\..*\.url$";
const PUSH_OFF: &str = "pushing is off for this project (on the host: pulsar agent sandbox push on)";

/// A remote's name and URL as git takes them, never as an option, and no
/// transport that runs a command (ext::, fd::). The name is
/// ^[A-Za-z0-9][A-Za-z0-9._/-]*$, whose $ (Python's) also passes one
/// trailing newline.
pub fn remote_ok(name: &str, url: &str) -> bool {
    let n = name.strip_suffix('\n').unwrap_or(name);
    let mut cs = n.chars();
    let name_ok = cs.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && cs.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '/' | '-'));
    name_ok && !url.is_empty() && !url.starts_with('-') && !url.starts_with("ext::") && !url.starts_with("fd::")
}

/// git's all-zero id, for SHA-1 or SHA-256.
fn zero(oid: &[u8]) -> bool {
    !oid.is_empty() && oid.iter().all(|&b| b == b'0')
}

fn pkt(line: &str) -> Vec<u8> {
    let data = format!("{line}\n");
    let mut out = format!("{:04x}", data.len() + 4).into_bytes();
    out.extend_from_slice(data.as_bytes());
    out
}

/// `git config --get-regexp` lines as (name, url): the key cut at the first
/// space, then remote.<name>.url sliced by position (key[7:-4]).
fn remote_lines(stdout: &str) -> Vec<(String, String)> {
    py::splitlines(stdout)
        .into_iter()
        .map(|line| {
            let (key, url) = line.split_once(' ').unwrap_or((line, ""));
            (py::slice(key, 7, 4), url.to_string())
        })
        .collect()
}

/// {name: url} of the remotes the mirror was made with.
fn pinned(mirror: &Path) -> Result<BTreeMap<String, String>, Raised> {
    let r = git(&["config", "--get-regexp", REMOTE_URLS], Some(mirror))?;
    Ok(remote_lines(&r.stdout).into_iter().filter(|(n, u)| remote_ok(n, u)).collect())
}

/// The remote's default branch, asked of it now (as the user).
fn default_branch(cwd: &Path, url: &str) -> Result<String, Raised> {
    let r = git_timeout(&["ls-remote", "--symref", "--", url, "HEAD"], Some(cwd), 60)?;
    for h in py::splitlines(&r.stdout) {
        if h.starts_with("ref: refs/heads/") {
            return Ok(py::split(h)[1]["refs/heads/".len()..].to_string());
        }
    }
    Ok(String::new())
}

fn config_key(prefix: &str, name: &OsStr) -> OsString {
    let mut k = OsString::from(prefix);
    k.push(name);
    k
}

// ------------------------------------------------------------------ host ----

/// posixpath.dirname
fn dirname(p: &[u8]) -> &[u8] {
    let i = p.iter().rposition(|&b| b == b'/').map_or(0, |i| i + 1);
    let head = &p[..i];
    if !head.is_empty() && head.iter().any(|&b| b != b'/') {
        let end = head.iter().rposition(|&b| b != b'/').map_or(0, |i| i + 1);
        &head[..end]
    } else {
        head
    }
}

/// posixpath.split
fn split_path(p: &[u8]) -> (&[u8], &[u8]) {
    let i = p.iter().rposition(|&b| b == b'/').map_or(0, |i| i + 1);
    (dirname(p), &p[i..])
}

/// os.makedirs(name, mode, exist_ok=True): the mode on the last folder
/// only, the ones above it made as umask allows. A failure names the folder
/// whose mkdir failed, as the OSError did.
fn makedirs(name: &[u8], mode: u32) -> Result<(), Raised> {
    let (mut head, mut tail) = split_path(name);
    if tail.is_empty() {
        (head, tail) = split_path(head);
    }
    let path = |b: &[u8]| Path::new(OsStr::from_bytes(b)).to_path_buf();
    if !head.is_empty() && !tail.is_empty() && std::fs::metadata(path(head)).is_err() {
        // FileExistsError from above is let go; nothing else is
        match makedirs(head, 0o777) {
            Err(Raised(e)) if e.starts_with("FileExistsError:") => {}
            r => r?,
        }
        if tail == b"." {
            return Ok(());
        }
    }
    match std::fs::DirBuilder::new().mode(mode).create(path(name)) {
        Ok(()) => Ok(()),
        Err(_) if path(name).is_dir() => Ok(()),
        Err(e) => Err(proc::os_error(&e, Some(name))),
    }
}

/// Make the mirror if it is not there, pinning the project's remotes as
/// they are now. An existing mirror is left exactly as it is.
pub fn setup(mirror: &OsStr, project: &OsStr, hook_cmd: &OsStr) -> Result<i32, Raised> {
    let m = Path::new(mirror);
    if m.join("objects").is_dir() {
        return Ok(0);
    }
    let remotes = git(&["config", "--get-regexp", REMOTE_URLS], Some(Path::new(project)))?.stdout;
    let remotes = remote_lines(&remotes);
    if remotes.is_empty() {
        proc::say(&format!("pulsar-agent-gate: {} has no remotes; nothing to push to", py::show_bytes(project.as_bytes())))?;
    }
    makedirs(dirname(mirror.as_bytes()), 0o700)?;
    git_check(&[OsStr::new("init"), OsStr::new("--quiet"), OsStr::new("--bare"), mirror], None)?;
    git_check(&[OsStr::new("config"), OsStr::new("pulsar.project"), project], Some(m))?;
    git_check(&["config", "pulsar.push", "on"], Some(m))?;
    for (name, url) in remotes {
        if !remote_ok(&name, &url) {
            proc::say(&format!(
                "pulsar-agent-gate: not pinning the remote {}: its name or URL could be taken for an option or a command",
                py::repr_str(&name)
            ))?;
            continue;
        }
        // a URL and nothing else: no fetch refspec, so a push from inside the
        // hook never tries to move a remote-tracking ref in quarantine
        git_check(&["config", &format!("remote.{name}.url"), &url], Some(m))?;
        // asked from the mirror, not the project, whose config could
        // rewrite the URL or the transport
        let head = default_branch(m, &url)?;
        if !head.is_empty() {
            git_check(&["config", &format!("pulsar.defaultBranch.{name}"), &head], Some(m))?;
        }
    }
    let hook = m.join("hooks").join("pre-receive");
    let shown = hook.as_os_str().as_bytes();
    let mut f = std::fs::File::create(&hook).map_err(|e| proc::os_error(&e, Some(shown)))?;
    // hook_cmd is a command line Pulsar gives (the gate as installed); the
    // file is written as UTF-8, so one that isn't left it empty and raised
    let text = [b"#!/bin/sh\nexec ", hook_cmd.as_bytes(), b" hook\n"].concat();
    if let Some(e) = py::encode_error(&text) {
        return Err(Raised(e));
    }
    f.write_all(&text).map_err(|e| proc::os_error(&e, None))?;
    drop(f);
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755))
        .map_err(|e| proc::os_error(&e, Some(shown)))?;
    Ok(0)
}

/// Bring the mirror's branches up to the real remote's, as the user, one
/// fetch at a time.
fn refresh(mirror: &Path, remote: &str) -> Result<proc::Out, Raised> {
    let path = mirror.join("pulsar-refresh.lock");
    let lock = std::fs::File::create(&path).map_err(|e| proc::os_error(&e, Some(path.as_os_str().as_bytes())))?;
    while unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX) } != 0 {
        let e = std::io::Error::last_os_error();
        if e.kind() != std::io::ErrorKind::Interrupted {
            return Err(proc::os_error(&e, None));
        }
    }
    let r = git_timeout(&["fetch", "--quiet", "--prune", "--", remote, "+refs/heads/*:refs/heads/*"], Some(mirror), 300);
    drop(lock);
    r
}

// ------------------------------------------------------ pull requests ----
//
// `gh pr create` inside the sandbox is this client, and this is the one thing
// it can do on the forge: open a pull request, as the user, with a token the
// host's own `git credential` gives for the pinned remote's host. The token
// never enters the sandbox. No merge, close, comment or edit. GitHub only,
// for now; the head branch must already be on the remote (pushed through the
// gate), and `push off` means no pull requests either.

fn github_api() -> String {
    std::env::var("PULSAR_GATE_GITHUB_API").unwrap_or_else(|_| "https://api.github.com".into())
}

/// (owner, repo) of a GitHub URL:
/// ^(?:https://(?:[^@/]+@)?github\.com/|git@github\.com:|ssh://git@github\.com/)
///  ([A-Za-z0-9_.-]+)/([A-Za-z0-9_.-]+?)(?:\.git)?/?$
fn gh_url(url: &str) -> Option<(String, String)> {
    let mut tails = Vec::new();
    if let Some(r) = url.strip_prefix("https://") {
        // the user@ part is tried first, as the regex does
        if let Some(i) = r.find(['@', '/']) {
            if i > 0 && r.as_bytes()[i] == b'@' {
                if let Some(t) = r[i + 1..].strip_prefix("github.com/") {
                    tails.push(t);
                }
            }
        }
        if let Some(t) = r.strip_prefix("github.com/") {
            tails.push(t);
        }
    } else if let Some(t) = url.strip_prefix("git@github.com:") {
        tails.push(t);
    } else if let Some(t) = url.strip_prefix("ssh://git@github.com/") {
        tails.push(t);
    }
    let class = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-');
    for t in tails {
        let Some(slash) = t.find('/') else { continue };
        let owner = &t[..slash];
        if owner.is_empty() || !owner.chars().all(class) {
            continue;
        }
        let rest = &t[slash + 1..];
        // the repo as short as it can be, then .git, /, and the end (or a
        // last newline, which Python's $ lets through)
        for (k, c) in rest.char_indices() {
            if !class(c) {
                break;
            }
            let rem = &rest[k + 1..];
            if matches!(rem, "" | "/" | ".git" | ".git/" | "\n" | "/\n" | ".git\n" | ".git/\n") {
                return Some((owner.to_string(), rest[..k + 1].to_string()));
            }
        }
    }
    None
}

/// The user's password/token for https://<host>, from their own git
/// credential setup, never prompting.
fn credential(host: &str) -> Result<Option<String>, Raised> {
    let mut c = Command::new("git");
    c.args(["credential", "fill"]).env("GIT_TERMINAL_PROMPT", "0").env("GCM_INTERACTIVE", "never");
    let input = format!("protocol=https\nhost={host}\n\n");
    let r = proc::run(c, Some(input.as_bytes()), Some(Duration::from_secs(60)))?;
    for line in py::splitlines(&r.stdout) {
        if let Some(p) = line.strip_prefix("password=") {
            return Ok(Some(p.to_string()));
        }
    }
    Ok(None)
}

fn error(msg: String) -> Json {
    let mut o = Json::obj();
    o.set("error", Json::Str(msg));
    o
}

/// json.load of a response body: bytes, decoded as json.detect_encoding
/// tells (UTF-8, a UTF-8 BOM skipped, or UTF-16 or UTF-32 by their BOM or
/// their zero bytes); None where it raised ValueError (UnicodeDecodeError
/// is one).
fn load_body(b: &[u8]) -> Option<Json> {
    let units = |n: usize, be: bool, b: &[u8]| -> Option<Vec<u32>> {
        if b.len() % n != 0 {
            return None;
        }
        Some(
            b.chunks(n)
                .map(|c| {
                    let mut v = 0u32;
                    for (i, &x) in c.iter().enumerate() {
                        let shift = if be { 8 * (n - 1 - i) } else { 8 * i };
                        v |= (x as u32) << shift;
                    }
                    v
                })
                .collect(),
        )
    };
    let utf16 = |be: bool, b: &[u8]| -> Option<String> {
        let u: Vec<u16> = units(2, be, b)?.into_iter().map(|x| x as u16).collect();
        char::decode_utf16(u).collect::<Result<String, _>>().ok()
    };
    let utf32 = |be: bool, b: &[u8]| -> Option<String> {
        units(4, be, b)?.into_iter().map(char::from_u32).collect::<Option<String>>()
    };
    let text = if let Some(r) = b.strip_prefix(b"\x00\x00\xfe\xff") {
        utf32(true, r)?
    } else if let Some(r) = b.strip_prefix(b"\xff\xfe\x00\x00") {
        utf32(false, r)?
    } else if let Some(r) = b.strip_prefix(b"\xfe\xff") {
        utf16(true, r)?
    } else if let Some(r) = b.strip_prefix(b"\xff\xfe") {
        utf16(false, r)?
    } else if let Some(r) = b.strip_prefix(b"\xef\xbb\xbf") {
        std::str::from_utf8(r).ok()?.to_string()
    } else if b.len() >= 4 && b[0] == 0 {
        if b[1] != 0 { utf16(true, b)? } else { utf32(true, b)? }
    } else if b.len() >= 4 && b[1] == 0 {
        if b[2] != 0 || b[3] != 0 { utf16(false, b)? } else { utf32(false, b)? }
    } else if b.len() == 2 && b[0] == 0 {
        utf16(true, b)?
    } else if b.len() == 2 && b[1] == 0 {
        utf16(false, b)?
    } else {
        std::str::from_utf8(b).ok()?.to_string()
    };
    py::loads(&text)
}

fn pr_create(mirror: &Path, remote: &str, req: &Json) -> Result<Json, Raised> {
    let url = pinned(mirror)?.get(remote).cloned().unwrap_or_default();
    let Some((owner, repo)) = gh_url(&url) else {
        return Ok(error(format!("{remote} is {url}: pull requests through the gate work for GitHub remotes only, for now")));
    };
    let policy = git(&["config", "--default", "on", "pulsar.push"], Some(mirror))?.stdout;
    if py::strip(&policy) == "off" {
        return Ok(error(
            "pushing is off for this project, and so are pull requests (on the host: pulsar agent sandbox push on)".into(),
        ));
    }
    // str(req.get(k) or "")
    let field = |k: &str| req.get(k).filter(|v| v.truthy()).map(Json::str).unwrap_or_default();
    let title = py::strip(&field("title")).to_string();
    let body = field("body");
    let head = field("head");
    let mut base = field("base");
    if base.is_empty() {
        let key = format!("pulsar.defaultBranch.{remote}");
        base = py::strip(&git(&["config", &key], Some(mirror))?.stdout).to_string();
    }
    if title.is_empty() || title.chars().count() > 256 {
        return Ok(error("a pull request needs a title, 256 characters at most".into()));
    }
    if body.chars().count() > 65536 {
        return Ok(error("the body is over 64 KiB".into()));
    }
    for (name, b) in [("head", &head), ("base", &base)] {
        if b.is_empty() || git(&["check-ref-format", "--branch", b], None)?.code != 0 {
            return Ok(error(format!("{name} '{b}' is not a branch name")));
        }
    }
    if refresh(mirror, remote)?.code != 0 {
        return Ok(error(format!("could not reach {url}")));
    }
    for (name, b) in [("head", &head), ("base", &base)] {
        let r = git(&["rev-parse", "--verify", "--quiet", &format!("refs/heads/{b}")], Some(mirror))?;
        if r.code != 0 {
            let push = if name == "head" { ": push it first" } else { "" };
            return Ok(error(format!("{name} branch '{b}' is not on {remote}{push}")));
        }
    }
    let token = credential("github.com")?.unwrap_or_default();
    if token.is_empty() {
        return Ok(error(
            "the host has no GitHub credential git can use (git credential fill for github.com gave none)".into(),
        ));
    }
    let mut data = Json::obj();
    data.set("title", Json::Str(title));
    data.set("body", Json::Str(body));
    data.set("head", Json::Str(head));
    data.set("base", Json::Str(base));
    data.set("draft", Json::Bool(req.get("draft").is_some_and(Json::truthy)));
    // the header names as urllib.request.Request capitalizes them
    let headers = [
        ("Authorization", format!("Bearer {token}")),
        ("Accept", "application/vnd.github+json".to_string()),
        ("X-github-api-version", "2022-11-28".to_string()),
        ("User-agent", "pulsar-agent-gate".to_string()),
        ("Content-type", "application/json".to_string()),
    ];
    let endpoint = format!("{}/repos/{owner}/{repo}/pulls", github_api());
    match http::post(&endpoint, &headers, data.dumps().as_bytes(), Duration::from_secs(60)) {
        Ok(r) if (200..300).contains(&r.code) => {
            let body = match r.body {
                Ok(b) => b,
                Err(http::Fail::Os(e)) => return Ok(error(format!("could not reach GitHub: {e}"))),
                Err(http::Fail::Raised(e)) => return Err(Raised(e)),
            };
            let out = load_body(&body).ok_or_else(|| Raised("the answer is not JSON".into()))?;
            if !matches!(out, Json::Obj(_)) {
                return Err(Raised("the answer is not a JSON object".into()));
            }
            let mut res = Json::obj();
            res.set("url", out.get("html_url").cloned().unwrap_or(Json::s("")));
            res.set("number", out.get("number").cloned().unwrap_or(Json::Null));
            Ok(res)
        }
        Ok(r) => {
            // urllib's HTTPError: its body read in the handler, where only
            // ValueError and AttributeError were caught
            let body = r.body.map_err(|_| Raised("reading the error body".into()))?;
            let plain = format!("HTTP Error {}: {}", r.code, r.reason);
            let (msg, detail) = match load_body(&body) {
                Some(err @ Json::Obj(_)) => {
                    let msg = err.get("message").cloned().unwrap_or(Json::s("")).str();
                    let items: Vec<Json> = match err.get("errors").cloned().unwrap_or(Json::Arr(vec![])) {
                        Json::Arr(a) => a,
                        // a dict iterates its keys, a str its characters: never a dict
                        Json::Obj(_) | Json::Str(_) => vec![],
                        _ => return Err(Raised("TypeError: errors is not iterable".into())),
                    };
                    let mut parts = Vec::new();
                    for x in items.iter().filter(|x| matches!(x, Json::Obj(_))) {
                        match x.get("message").cloned().unwrap_or(Json::s("")) {
                            Json::Str(s) => parts.push(s),
                            _ => return Err(Raised("TypeError: a message is not a str".into())),
                        }
                    }
                    (msg, parts.join("; "))
                }
                _ => (plain, String::new()),
            };
            let detail = if detail.is_empty() { String::new() } else { format!(" ({detail})") };
            Ok(error(format!("GitHub said {}: {msg}{detail}", r.code)))
        }
        Err(http::Fail::Os(e)) => Ok(error(format!("could not reach GitHub: {e}"))),
        Err(http::Fail::Raised(e)) => Err(Raised(e)),
    }
}

fn handle_pr(conn: &mut UnixStream, mirror: &Path, remote: &str) -> Result<(), Raised> {
    let mut buf = Vec::new();
    let mut b = vec![0u8; 65536];
    while !buf.ends_with(b"\n") && buf.len() < 70000 {
        let n = conn.read(&mut b).map_err(|e| proc::os_error(&e, None))?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&b[..n]);
    }
    let req = std::str::from_utf8(&buf).ok().and_then(py::loads);
    let res = match req {
        Some(r @ Json::Obj(_)) => pr_create(mirror, remote, &r)?,
        _ => error("a malformed request".into()),
    };
    conn.write_all(format!("{}\n", res.dumps()).as_bytes()).map_err(|e| proc::os_error(&e, None))
}

fn handle(mut conn: UnixStream, mirror: &OsStr) -> Result<(), Raised> {
    let m = Path::new(mirror);
    // a client that connects and says nothing doesn't hold a child for good
    let _ = conn.set_read_timeout(Some(Duration::from_secs(10)));
    let _ = conn.set_write_timeout(Some(Duration::from_secs(10)));
    let mut header = Vec::new();
    while !header.ends_with(b"\n") {
        let mut b = [0u8; 1];
        match conn.read(&mut b) {
            Ok(1) if header.len() <= 512 => header.push(b[0]),
            _ => return Ok(()),
        }
    }
    let text = String::from_utf8_lossy(&header);
    let parts = py::split(&text);
    let service = parts.first().copied().unwrap_or("");
    let remote = parts.get(1).copied().unwrap_or("");
    // ext::'s %s is "upload-pack"; accept the git- form too
    let service = service.strip_prefix("git-").unwrap_or(service);
    if service == "pr-create" {
        if !pinned(m)?.contains_key(remote) {
            let res = error(format!("no pinned remote '{remote}' for this project"));
            let _ = conn.write_all(format!("{}\n", res.dumps()).as_bytes());
            return Ok(());
        }
        return handle_pr(&mut conn, m, remote);
    }
    let proto = parts.get(2).copied().unwrap_or("");
    let remotes = pinned(m)?;
    let refuse = |conn: &mut UnixStream, msg: String| {
        let _ = conn.write_all(&pkt(&format!("ERR pulsar gate: {msg}")));
    };
    if !SERVICES.contains(&service) {
        refuse(&mut conn, format!("'{service}' is not a git service the gate serves"));
        return Ok(());
    }
    let Some(url) = remotes.get(remote) else {
        refuse(&mut conn, format!("no pinned remote '{remote}' for this project"));
        return Ok(());
    };
    // pushing off: refused before anything is fetched or received
    if service == "receive-pack" && py::strip(&git(&["config", "--default", "on", "pulsar.push"], Some(m))?.stdout) == "off" {
        refuse(&mut conn, PUSH_OFF.to_string());
        return Ok(());
    }
    let r = refresh(m, remote)?;
    if r.code != 0 {
        let lines = py::splitlines(py::strip(&r.stderr));
        let msg = lines.last().copied().unwrap_or("fetch failed");
        refuse(&mut conn, format!("could not reach {url}: {msg}"));
        return Ok(());
    }
    // an environment value with a NUL in it raised
    if proto.contains('\0') {
        return Ok(());
    }
    std::env::set_var("PULSAR_GATE_REMOTE", remote);
    if !proto.is_empty() {
        std::env::set_var("GIT_PROTOCOL", proto);
    }
    let _ = conn.set_read_timeout(None);
    let _ = conn.set_write_timeout(None);
    let fd = conn.as_raw_fd();
    unsafe {
        libc::dup2(fd, 0);
        libc::dup2(fd, 1);
    }
    // exec'd as os.execvpe does: signals Python ignored (SIGPIPE) stay so
    let args: Vec<std::ffi::CString> = [OsStr::new("git"), OsStr::new(service), mirror]
        .iter()
        .map(|a| std::ffi::CString::new(a.as_bytes()).map_err(|_| Raised("ValueError: embedded null byte".into())))
        .collect::<Result<_, _>>()?;
    let mut argv: Vec<*const libc::c_char> = args.iter().map(|a| a.as_ptr()).collect();
    argv.push(std::ptr::null());
    unsafe { libc::execvp(argv[0], argv.as_ptr()) };
    Err(proc::os_error(&std::io::Error::last_os_error(), None))
}

pub fn serve(sock_path: &OsStr, mirror: &OsStr) -> Result<i32, Raised> {
    match std::fs::remove_file(sock_path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(proc::os_error(&e, Some(sock_path.as_bytes()))),
    }
    let srv = sock::listen(sock_path).map_err(|e| proc::os_error(&e, None))?;
    let mut children: Vec<libc::pid_t> = Vec::new();
    loop {
        let (mut conn, _) = srv.accept().map_err(|e| proc::os_error(&e, None))?;
        children.retain(|&pid| loop {
            let r = unsafe { libc::waitpid(pid, std::ptr::null_mut(), libc::WNOHANG) };
            if r == 0 {
                break true;
            }
            if r > 0 {
                break false;
            }
            match std::io::Error::last_os_error().raw_os_error() {
                Some(libc::EINTR) => continue,
                Some(libc::ECHILD) => break false,
                _ => break true,
            }
        });
        if children.len() >= MAX_CHILDREN {
            // its request line read first, so the client hears why rather
            // than a closed socket
            let _ = conn.set_read_timeout(Some(Duration::from_secs(1)));
            let _ = conn.set_write_timeout(Some(Duration::from_secs(1)));
            let mut b = [0u8; 512];
            if conn.read(&mut b).is_ok() {
                let _ = conn.write_all(&pkt("ERR pulsar gate: busy with other requests from this sandbox; try again"));
            }
            drop(conn);
            continue;
        }
        let pid = unsafe { libc::fork() };
        if pid < 0 {
            return Err(proc::os_error(&std::io::Error::last_os_error(), None));
        }
        if pid == 0 {
            unsafe { libc::close(srv.as_raw_fd()) };
            // whatever happens in here, the child ends here, with 0
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| handle(conn, mirror)));
            unsafe { libc::_exit(0) };
        }
        children.push(pid);
        drop(conn);
    }
}

/// Words of a line split as str.split() splits one that was read with
/// surrogateescape: on whitespace characters, the bytes that aren't UTF-8
/// kept as they are.
fn split_bytes(line: &[u8]) -> Vec<Vec<u8>> {
    let mut words = Vec::new();
    let mut cur = Vec::new();
    let mut rest = line;
    let flush = |cur: &mut Vec<u8>, words: &mut Vec<Vec<u8>>| {
        if !cur.is_empty() {
            words.push(std::mem::take(cur));
        }
    };
    while !rest.is_empty() {
        let (good, bad_len) = match std::str::from_utf8(rest) {
            Ok(s) => (s, 0),
            Err(e) => (
                std::str::from_utf8(&rest[..e.valid_up_to()]).unwrap(),
                e.error_len().unwrap_or(rest.len() - e.valid_up_to()),
            ),
        };
        for c in good.chars() {
            if py::is_space(c) {
                flush(&mut cur, &mut words);
            } else {
                let mut b = [0u8; 4];
                cur.extend_from_slice(c.encode_utf8(&mut b).as_bytes());
            }
        }
        let at = good.len();
        cur.extend_from_slice(&rest[at..at + bad_len]);
        rest = &rest[at + bad_len..];
    }
    flush(&mut cur, &mut words);
    words
}

/// pre-receive in the mirror: runs on the host, as the user.
pub fn hook() -> Result<i32, Raised> {
    let remote = std::env::var_os("PULSAR_GATE_REMOTE").unwrap_or_default();
    let policy = py::strip(&git(&["config", "--default", "on", "pulsar.push"], None)?.stdout).to_string();
    let key = config_key("pulsar.defaultBranch.", &remote);
    let mut default = py::strip(&git(&[OsStr::new("config"), &key], None)?.stdout).to_string();
    // not known yet (the remote couldn't be reached when the mirror was
    // made): asked now, and with `branches` nothing goes until it's known
    if policy == "branches" && default.is_empty() {
        let pins = pinned(Path::new("."))?;
        let url = remote.to_str().and_then(|r| pins.get(r)).cloned().unwrap_or_default();
        default = if url.is_empty() { String::new() } else { default_branch(Path::new("."), &url)? };
        if !default.is_empty() {
            git(&[OsStr::new("config"), &key, OsStr::new(&default)], None)?;
        }
    }
    let mut stdin = Vec::new();
    std::io::stdin().read_to_end(&mut stdin).map_err(|e| proc::os_error(&e, None))?;
    let mut refspecs: Vec<Vec<u8>> = Vec::new();
    let mut errors: Vec<String> = Vec::new();
    for line in stdin.split_inclusive(|&b| b == b'\n') {
        let words = split_bytes(line);
        // old, new, ref = line.split()
        let [old, new, r] = &words[..] else {
            let n = words.len();
            let how = if n < 3 { "not enough" } else { "too many" };
            return Err(Raised(format!("ValueError: {how} values to unpack (expected 3, got {n})")));
        };
        let shown = py::show_bytes(r);
        if policy == "off" {
            errors.push(format!("{shown}: {PUSH_OFF}"));
        } else if policy == "branches" && default.is_empty() {
            errors.push(format!(
                "{shown}: push = branches, and the remote's default branch couldn't be found to keep it safe; nothing was pushed"
            ));
        } else if !r.starts_with(b"refs/heads/") {
            errors.push(format!("{shown}: only branches can be pushed from the sandbox, not tags"));
        } else if zero(new) {
            errors.push(format!("{shown}: deleting a branch is not allowed from the sandbox"));
        } else if !zero(old)
            && git(&[OsStr::new("merge-base"), OsStr::new("--is-ancestor"), OsStr::from_bytes(old), OsStr::from_bytes(new)], None)?
                .code
                != 0
        {
            errors.push(format!("{shown}: force-push is not allowed from the sandbox"));
        } else if policy == "branches" && !default.is_empty() && r[..] == *format!("refs/heads/{default}").as_bytes() {
            errors.push(format!("{shown}: this project only allows pushing to other branches (push = branches)"));
        } else {
            refspecs.push([&new[..], b":", &r[..]].concat());
        }
    }
    if !errors.is_empty() {
        for e in errors {
            proc::say(&format!("pulsar gate: {e}"))?;
        }
        return Ok(1);
    }
    if refspecs.is_empty() {
        return Ok(0);
    }
    // As the user, with their credentials; never --force. The new objects are
    // still in quarantine, which the object-directory variables let this push
    // read. GIT_QUARANTINE_PATH itself only forbids ref updates, and a remote
    // on a local path would inherit it and refuse the push, so it goes.
    let mut c = Command::new("git");
    c.args(["push", "--atomic", "--no-verify", "--"]).arg(&remote);
    c.args(refspecs.iter().map(|s| OsStr::from_bytes(s)));
    c.env_remove("GIT_QUARANTINE_PATH");
    let r = proc::run(c, None, None)?;
    for line in py::splitlines(&(r.stdout.clone() + &r.stderr)) {
        proc::say(&format!("pulsar gate: {line}"))?;
    }
    // What went through, for the host to record as upstream tracking when the
    // session ends: inside, .git/config is read-only and `push -u` cannot.
    let log = std::env::var_os("PULSAR_GATE_PUSHED").filter(|l| !l.is_empty());
    if let (0, Some(log)) = (r.code, log) {
        let mut f = std::fs::OpenOptions::new()
            .append(true)
            .create(true)
            .open(&log)
            .map_err(|e| proc::os_error(&e, Some(log.as_bytes())))?;
        for spec in &refspecs {
            let i = spec.iter().position(|&b| b == b':').unwrap();
            let line = [remote.as_bytes(), b"\t", &spec[i + 1..], b"\n"].concat();
            // the log is written as UTF-8: a name that isn't stopped it there
            if let Some(e) = py::encode_error(&line) {
                return Err(Raised(e));
            }
            f.write_all(&line).map_err(|e| proc::os_error(&e, None))?;
        }
    }
    Ok(r.code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn github_urls() {
        let g = |u: &str| gh_url(u).map(|(a, b)| format!("{a}/{b}"));
        assert_eq!(g("https://github.com/o/r").as_deref(), Some("o/r"));
        assert_eq!(g("https://x:y@github.com/o/r.git").as_deref(), Some("o/r"));
        assert_eq!(g("git@github.com:o/r.git/").as_deref(), Some("o/r"));
        assert_eq!(g("ssh://git@github.com/o/r.git.git").as_deref(), Some("o/r.git"));
        assert_eq!(g("https://github.com/o/r\n").as_deref(), Some("o/r"));
        assert_eq!(g("https://github.com/o/r/x"), None);
        assert_eq!(g("https://gitlab.com/o/r"), None);
        assert_eq!(g("https://github.com/o/"), None);
    }

    #[test]
    fn remote_names() {
        assert!(remote_ok("origin", "/x"));
        assert!(remote_ok("a/b.c_d-e", "https://h/x"));
        assert!(!remote_ok("-x", "/x"));
        assert!(!remote_ok("", "/x"));
        assert!(!remote_ok("origin", ""));
        assert!(!remote_ok("origin", "--upload-pack=x"));
        assert!(!remote_ok("origin", "ext::sh -c x"));
        assert!(!remote_ok("origin", "fd::3"));
        assert!(remote_ok("origin", "EXT::x"));
    }

    #[test]
    fn dirnames() {
        assert_eq!(dirname(b"/a/b"), b"/a");
        assert_eq!(dirname(b"/a/b/"), b"/a/b");
        assert_eq!(dirname(b"/a//b"), b"/a");
        assert_eq!(dirname(b"b"), b"");
        assert_eq!(dirname(b"/b"), b"/");
        assert_eq!(dirname(b"//b"), b"//");
    }

    #[test]
    fn ref_lines_split_on_python_whitespace() {
        assert_eq!(split_bytes(b"a b\xff\tc\n"), vec![b"a".to_vec(), b"b\xff".to_vec(), b"c".to_vec()]);
        assert_eq!(split_bytes(b"a\xc2\xa0b"), vec![b"a".to_vec(), b"b".to_vec()]);
    }
}
