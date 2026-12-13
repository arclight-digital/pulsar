//! The host's side: the mirror (setup), the socket the sandbox talks to
//! (serve, one child per connection), the policy in the mirror's
//! pre-receive (hook), and `gh pr create` as the user (pr-create).

use crate::http;
use crate::proc::{self, git, git_check, git_timeout, Failed};
use regex::Regex;
use serde_json::{json, Value};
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
/// transport that runs a command (ext::, fd::).
pub fn remote_ok(name: &str, url: &str) -> bool {
    let name_ok = Regex::new(r"^[A-Za-z0-9][A-Za-z0-9._/-]*$").expect("a fixed pattern").is_match(name);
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
/// space, the name between "remote." and ".url".
fn remote_lines(stdout: &str) -> Vec<(String, String)> {
    stdout
        .lines()
        .map(|line| {
            let (key, url) = line.split_once(' ').unwrap_or((line, ""));
            // (a name with a space in it is cut there, and is refused for what is left)
            let name = key.strip_prefix("remote.").map_or("", |k| k.strip_suffix(".url").unwrap_or(k));
            (name.to_string(), url.to_string())
        })
        .collect()
}

/// {name: url} of the remotes the mirror was made with.
fn pinned(mirror: &Path) -> Result<BTreeMap<String, String>, Failed> {
    let r = git(&["config", "--get-regexp", REMOTE_URLS], Some(mirror))?;
    Ok(remote_lines(&r.stdout).into_iter().filter(|(n, u)| remote_ok(n, u)).collect())
}

/// The remote's default branch, asked of it now (as the user).
fn default_branch(cwd: &Path, url: &str) -> Result<String, Failed> {
    let r = git_timeout(&["ls-remote", "--symref", "--", url, "HEAD"], Some(cwd), 60)?;
    let head = r.stdout.lines().find_map(|h| h.strip_prefix("ref: refs/heads/")?.split_whitespace().next());
    Ok(head.unwrap_or("").to_string())
}

fn config_key(prefix: &str, name: &OsStr) -> OsString {
    let mut k = OsString::from(prefix);
    k.push(name);
    k
}

// ------------------------------------------------------------------ host ----

/// The folder the mirror goes in, for the user only; the ones above it as
/// umask allows.
fn mirror_folder(mirror: &Path) -> Result<(), Failed> {
    let Some(dir) = mirror.parent().filter(|d| !d.as_os_str().is_empty()) else {
        return Err(Failed(format!("{}: a mirror needs a folder to go in", mirror.display())));
    };
    if let Some(above) = dir.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(above).map_err(|e| proc::os_error(&e, Some(above.as_os_str())))?;
    }
    match std::fs::DirBuilder::new().mode(0o700).create(dir) {
        Err(e) if !dir.is_dir() => Err(proc::os_error(&e, Some(dir.as_os_str()))),
        _ => Ok(()),
    }
}

/// Make the mirror if it is not there, pinning the project's remotes as
/// they are now. An existing mirror is left exactly as it is.
pub fn setup(mirror: &OsStr, project: &OsStr, hook_cmd: &OsStr) -> Result<i32, Failed> {
    let m = Path::new(mirror);
    if m.join("objects").is_dir() {
        return Ok(0);
    }
    let remotes = git(&["config", "--get-regexp", REMOTE_URLS], Some(Path::new(project)))?.stdout;
    let remotes = remote_lines(&remotes);
    if remotes.is_empty() {
        proc::say(&format!("pulsar-agent-gate: {} has no remotes; nothing to push to", project.to_string_lossy()))?;
    }
    mirror_folder(m)?;
    git_check(&[OsStr::new("init"), OsStr::new("--quiet"), OsStr::new("--bare"), mirror], None)?;
    git_check(&[OsStr::new("config"), OsStr::new("pulsar.project"), project], Some(m))?;
    git_check(&["config", "pulsar.push", "on"], Some(m))?;
    for (name, url) in remotes {
        if !remote_ok(&name, &url) {
            proc::say(&format!(
                "pulsar-agent-gate: not pinning the remote '{name}': its name or URL could be taken for an option or a command"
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
    let shown = hook.as_os_str();
    let mut f = std::fs::File::create(&hook).map_err(|e| proc::os_error(&e, Some(shown)))?;
    // hook_cmd is a command line Pulsar gives (the gate as installed)
    let text = [b"#!/bin/sh\nexec ", hook_cmd.as_bytes(), b" hook\n"].concat();
    f.write_all(&text).map_err(|e| proc::os_error(&e, Some(shown)))?;
    drop(f);
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755))
        .map_err(|e| proc::os_error(&e, Some(shown)))?;
    Ok(0)
}

/// Bring the mirror's branches up to the real remote's, as the user, one
/// fetch at a time.
fn refresh(mirror: &Path, remote: &str) -> Result<proc::Out, Failed> {
    let path = mirror.join("pulsar-refresh.lock");
    let lock = std::fs::File::create(&path).map_err(|e| proc::os_error(&e, Some(path.as_os_str())))?;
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

/// (owner, repo) of a GitHub URL
fn gh_url(url: &str) -> Option<(String, String)> {
    let re = Regex::new(
        r"^(?:https://(?:[^@/]+@)?github\.com/|git@github\.com:|ssh://git@github\.com/)([A-Za-z0-9_.-]+)/([A-Za-z0-9_.-]+?)(?:\.git)?/?$",
    )
    .expect("a fixed pattern");
    let m = re.captures(url)?;
    Some((m[1].to_string(), m[2].to_string()))
}

/// The user's password/token for https://<host>, from their own git
/// credential setup, never prompting.
fn credential(host: &str) -> Result<Option<String>, Failed> {
    let mut c = Command::new("git");
    c.args(["credential", "fill"]).env("GIT_TERMINAL_PROMPT", "0").env("GCM_INTERACTIVE", "never");
    let input = format!("protocol=https\nhost={host}\n\n");
    let r = proc::run(c, Some(input.as_bytes()), Some(Duration::from_secs(60)))?;
    Ok(r.stdout.lines().find_map(|line| line.strip_prefix("password=")).map(str::to_string))
}

fn error(msg: String) -> Value {
    json!({ "error": msg })
}

/// A field of the request that has to be text: "" when it is not there (or
/// null); Err names a field that holds something else.
fn text_field(req: &Value, k: &str) -> Result<String, Value> {
    match req.get(k) {
        None | Some(Value::Null) => Ok(String::new()),
        Some(Value::String(s)) => Ok(s.clone()),
        Some(_) => Err(error(format!("a malformed request: {k} is not text"))),
    }
}

fn pr_create(mirror: &Path, remote: &str, req: &Value) -> Result<Value, Failed> {
    let url = pinned(mirror)?.get(remote).cloned().unwrap_or_default();
    let Some((owner, repo)) = gh_url(&url) else {
        return Ok(error(format!("{remote} is {url}: pull requests through the gate work for GitHub remotes only, for now")));
    };
    let policy = git(&["config", "--default", "on", "pulsar.push"], Some(mirror))?.stdout;
    if policy.trim() == "off" {
        return Ok(error(
            "pushing is off for this project, and so are pull requests (on the host: pulsar agent sandbox push on)".into(),
        ));
    }
    let mut fields = Vec::new();
    for k in ["title", "body", "head", "base"] {
        match text_field(req, k) {
            Ok(v) => fields.push(v),
            Err(e) => return Ok(e),
        }
    }
    let [title, body, head, mut base]: [String; 4] = fields.try_into().expect("four fields");
    let title = title.trim().to_string();
    let draft = match req.get("draft") {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(_) => return Ok(error("a malformed request: draft is not true or false".into())),
    };
    if base.is_empty() {
        let key = format!("pulsar.defaultBranch.{remote}");
        base = git(&["config", &key], Some(mirror))?.stdout.trim().to_string();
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
    let data = json!({ "title": title, "body": body, "head": head, "base": base, "draft": draft });
    let headers = [
        ("Authorization", format!("Bearer {token}")),
        ("Accept", "application/vnd.github+json".to_string()),
        ("X-GitHub-Api-Version", "2022-11-28".to_string()),
        ("User-Agent", "pulsar-agent-gate".to_string()),
        ("Content-Type", "application/json".to_string()),
    ];
    let endpoint = format!("{}/repos/{owner}/{repo}/pulls", github_api());
    let r = match http::post(&endpoint, &headers, data.to_string().as_bytes(), Duration::from_secs(60)) {
        Ok(r) => r,
        Err(e) => return Ok(error(format!("could not reach GitHub: {e}"))),
    };
    let answer: Option<Value> = serde_json::from_slice(&r.body).ok().filter(Value::is_object);
    if (200..300).contains(&r.code) {
        return Ok(match answer {
            Some(out) => json!({ "url": out.get("html_url").and_then(Value::as_str).unwrap_or(""), "number": out.get("number") }),
            None => error(format!("GitHub answered {} and what it said could not be read; look for the pull request there", r.code)),
        });
    }
    // GitHub's own words for the refusal, where it gave them
    let text = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
    let msg = answer.as_ref().and_then(|a| text(a, "message")).unwrap_or_else(|| r.reason.clone());
    let detail: Vec<String> = answer
        .as_ref()
        .and_then(|a| a.get("errors")?.as_array().cloned())
        .unwrap_or_default()
        .iter()
        .filter_map(|x| text(x, "message"))
        .collect();
    let detail = if detail.is_empty() { String::new() } else { format!(" ({})", detail.join("; ")) };
    Ok(error(format!("GitHub said {}: {msg}{detail}", r.code)))
}

fn handle_pr(conn: &mut UnixStream, mirror: &Path, remote: &str) -> Result<(), Failed> {
    let mut buf = Vec::new();
    let mut b = vec![0u8; 65536];
    while !buf.ends_with(b"\n") && buf.len() < 70000 {
        let n = conn.read(&mut b).map_err(|e| proc::os_error(&e, None))?;
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&b[..n]);
    }
    let res = match serde_json::from_slice::<Value>(&buf) {
        Ok(r) if r.is_object() => pr_create(mirror, remote, &r)?,
        _ => error("a malformed request".into()),
    };
    conn.write_all(format!("{res}\n").as_bytes()).map_err(|e| proc::os_error(&e, None))
}

fn handle(mut conn: UnixStream, mirror: &OsStr) -> Result<(), Failed> {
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
    let parts: Vec<&str> = text.split_whitespace().collect();
    let service = parts.first().copied().unwrap_or("");
    let remote = parts.get(1).copied().unwrap_or("");
    // ext::'s %s is "upload-pack"; accept the git- form too
    let service = service.strip_prefix("git-").unwrap_or(service);
    if service == "pr-create" {
        if !pinned(m)?.contains_key(remote) {
            let res = error(format!("no pinned remote '{remote}' for this project"));
            let _ = conn.write_all(format!("{res}\n").as_bytes());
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
    if service == "receive-pack" && git(&["config", "--default", "on", "pulsar.push"], Some(m))?.stdout.trim() == "off" {
        refuse(&mut conn, PUSH_OFF.to_string());
        return Ok(());
    }
    let r = refresh(m, remote)?;
    if r.code != 0 {
        let msg = r.stderr.trim().lines().last().unwrap_or("fetch failed");
        refuse(&mut conn, format!("could not reach {url}: {msg}"));
        return Ok(());
    }
    // no environment value can hold a NUL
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
    let args: Vec<std::ffi::CString> = [OsStr::new("git"), OsStr::new(service), mirror]
        .iter()
        .map(|a| std::ffi::CString::new(a.as_bytes()).map_err(|_| Failed("a NUL in the mirror's path".into())))
        .collect::<Result<_, _>>()?;
    let mut argv: Vec<*const libc::c_char> = args.iter().map(|a| a.as_ptr()).collect();
    argv.push(std::ptr::null());
    unsafe { libc::execvp(argv[0], argv.as_ptr()) };
    Err(proc::os_error(&std::io::Error::last_os_error(), None))
}

pub fn serve(sock_path: &OsStr, mirror: &OsStr) -> Result<i32, Failed> {
    match std::fs::remove_file(sock_path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(proc::os_error(&e, Some(sock_path))),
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

/// pre-receive in the mirror: runs on the host, as the user.
pub fn hook() -> Result<i32, Failed> {
    let remote = std::env::var_os("PULSAR_GATE_REMOTE").unwrap_or_default();
    let policy = git(&["config", "--default", "on", "pulsar.push"], None)?.stdout.trim().to_string();
    let key = config_key("pulsar.defaultBranch.", &remote);
    let mut default = git(&[OsStr::new("config"), &key], None)?.stdout.trim().to_string();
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
        let line = line.strip_suffix(b"\n").unwrap_or(line);
        // "<old> <new> <ref>", as git writes it. Anything else, or a ref
        // name with whitespace of any kind in it, stops the whole push.
        let words: Vec<&[u8]> = line.split(|&b| b == b' ').collect();
        let shown_line = String::from_utf8_lossy(line);
        let [old, new, r] = words[..] else {
            return Err(Failed(format!("pulsar gate: not a ref update as git writes one: {shown_line}")));
        };
        let shown = String::from_utf8_lossy(r);
        if old.is_empty() || new.is_empty() || r.is_empty() || shown.chars().any(char::is_whitespace) {
            return Err(Failed(format!("pulsar gate: not a ref update as git writes one: {shown_line}")));
        }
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
            errors.push(format!("{shown}: pushing to {default} is not allowed from the sandbox (push = branches)"));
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
    for line in (r.stdout.clone() + &r.stderr).lines() {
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
            .map_err(|e| proc::os_error(&e, Some(&log)))?;
        for spec in &refspecs {
            let i = spec.iter().position(|&b| b == b':').unwrap();
            let line = [remote.as_bytes(), b"\t", &spec[i + 1..], b"\n"].concat();
            // the log is read as UTF-8 text: a name that isn't is not recorded
            if std::str::from_utf8(&line).is_err() {
                return Err(Failed(format!("pulsar gate: {} is not UTF-8, so it is not recorded as pushed", String::from_utf8_lossy(&spec[i + 1..]))));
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
        assert_eq!(g("https://github.com/o/r\n"), None);
        assert_eq!(g("https://github.com/o/r.git/").as_deref(), Some("o/r"));
        assert_eq!(g("https://evil.example/github.com/o/r"), None);
        assert_eq!(g("https://a/b@github.com/o/r"), None);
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
        assert!(!remote_ok("origin\n", "/x"));
        assert!(!remote_ok("or igin", "/x"));
    }

}
