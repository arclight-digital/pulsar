//! rpm-sbom: emit an SPDX 2.3 SBOM for a bootc image, from its RPM database.
//!
//!   rpm-sbom IMAGE_REF > sbom.spdx.json   describe a container image
//!   rpm-sbom --local  > sbom.spdx.json   describe the running system
//!
//! Why not syft, which is the obvious tool and the one this repo reached for
//! first: syft scans an IMAGE by squashing and indexing every layer, and on
//! this image that needs more than 16GB. Measured, not guessed -- the OOM
//! killer logged 16.67GB against a 16GB cap with stock settings, 16.74GB with
//! file analysis disabled, and 16.74GB with only the RPM cataloger selected.
//! The number barely moves because the cost is the layer indexing, which
//! happens before any cataloger runs. GitHub's standard runner has 16GB, so
//! that approach could never have worked here.
//!
//! What it was spending 16GB to rediscover is a database the image already
//! carries. `rpm -qa` produces the SAME 1790 packages in 0.49s and 52MB of
//! RSS -- verified against syft's own rpm-db cataloger output on this image,
//! which agreed exactly. For an RPM-based OS the rpm database IS the package
//! manifest; walking the filesystem to infer it is work with no product.
//!
//! The trade is that this program, rather than a widely-used scanner, is now
//! responsible for emitting valid SPDX. It is deliberately minimal and
//! package-only: no file-level records, which is what SPDX calls
//! filesAnalyzed:false, and no attempt at dependency relationships.
//!
//! The document is still built by jq, with the original's two programs word
//! for word, so its JSON (key order, escapes, how bytes that aren't UTF-8 are
//! replaced) is jq's and nothing here can drift from it. What the shell did
//! around jq is done here: the PATH search and the errors of a command bash
//! could not start, `$(...)` (NUL bytes dropped, trailing newlines cut), the
//! awk filters on the package lines, and `set -euo pipefail` (a failed query
//! ends the run with its status; the jq pipeline's status is its rightmost
//! failure). rpm, the container runtime and date are run by name, as the
//! original runs them.
//! (Port of scripts/rpm-sbom.sh; same rpm, runtime, date and jq calls, same
//! output.)

use libc::c_int;
use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering::Relaxed};

// EPOCH is the reason for the awk-and-jq step rather than a plain --qf: rpm
// prints "(none)" for packages without one, and an SBOM that records a
// literal "(none):1.2-3" as the version breaks every comparison downstream.
// Epoch is folded in only when it exists, which is exactly how rpm itself
// renders NEVRA. Single-quoted in the original, so rpm, not the shell, turns
// these \t and \n into bytes.
const QF: &str = r"%{NAME}\t%{EPOCH}\t%{VERSION}\t%{RELEASE}\t%{ARCH}\t%{LICENSE}\n";

// The package lines as objects, jq's first program (`jq -R -s -c`), exactly
// as the original passes it.
const FILTER_PACKAGES: &str = r#"
      split("\n") | map(select(length > 0) | split("\t"))
      | map({
          name:    .[0],
          epoch:   .[1],
          version: .[2],
          release: .[3],
          arch:    .[4],
          license: (.[5] // "NOASSERTION")
        })
      | map(. + {
          # The whole value stays parenthesised. Inside object construction jq
          # parses values at a restricted precedence, and older builds reject a
          # bare "(if ... end) + .x" here with "unexpected +, expecting }" --
          # which newer jq accepts, so this passed on Fedora and failed on the
          # Ubuntu runner.
          nevr: ((if .epoch == "(none)" or .epoch == "" then "" else .epoch + ":" end)
                 + .version + "-" + .release)
        })"#;

// The document, jq's second program, exactly as the original passes it.
const FILTER_DOCUMENT: &str = r#"
      {
        spdxVersion: "SPDX-2.3",
        dataLicense: "CC0-1.0",
        SPDXID: "SPDXRef-DOCUMENT",
        name: $ref,
        documentNamespace: $ns,
        creationInfo: {
          created: $created,
          creators: ["Tool: pulsar-rpm-sbom", "Organization: Arclight"]
        },
        comment: "Package inventory read from the image RPM database. filesAnalyzed is false throughout: no file-level records are produced.",
        packages: (to_entries | map(
          .key as $i | .value as $p | {
            SPDXID: ("SPDXRef-Package-rpm-" + ($p.name | gsub("[^a-zA-Z0-9.-]"; "-")) + "-" + ($i | tostring)),
            name: $p.name,
            versionInfo: $p.nevr,
            downloadLocation: "NOASSERTION",
            filesAnalyzed: false,
            licenseConcluded: "NOASSERTION",
            licenseDeclared: ($p.license // "NOASSERTION"),
            copyrightText: "NOASSERTION",
            externalRefs: [{
              referenceCategory: "PACKAGE-MANAGER",
              referenceType: "purl",
              referenceLocator: ("pkg:rpm/fedora/" + $p.name + "@" + $p.nevr + "?arch=" + $p.arch)
            }]
          })),
        relationships: (to_entries | map({
          spdxElementId: "SPDXRef-DOCUMENT",
          relatedSpdxElement: ("SPDXRef-Package-rpm-" + (.value.name | gsub("[^a-zA-Z0-9.-]"; "-")) + "-" + (.key | tostring)),
          relationshipType: "DESCRIBES"
        }))
      }"#;

const OS_RELEASE: &str = "/usr/lib/os-release";

// What bash searches when PATH is not in its environment (Fedora's build),
// without exporting it to what it runs.
const BASH_DEFAULT_PATH: &str = "/usr/local/bin:/usr/bin";

fn main() {
    // bash ignores SIGQUIT for itself; as_bash gives it back to what this runs.
    unsafe {
        libc::signal(libc::SIGQUIT, libc::SIG_IGN);
    }

    // Two sources, one implementation. CI describes an image it just built;
    // `pulsar sbom` describes the running system. Both are the same query
    // against the same database, so they must not be two pieces of code that
    // can disagree about what a package version looks like.
    let image_ref: Vec<u8> = std::env::args_os().nth(1).map(OsString::into_vec).unwrap_or_default();
    if !command_v("jq") {
        say(b"jq is required");
        std::process::exit(1);
    }

    let runtime: OsString = match std::env::var_os("CONTAINER_RUNTIME") {
        Some(r) if !r.is_empty() => r,
        _ => "podman".into(),
    };

    let local = image_ref == b"--local" || image_ref.is_empty();
    let (name, digest) = if local {
        // `. /usr/lib/os-release` failing (no file) fails the assignment, and
        // set -e ends the run there, with nothing said: the error went to
        // /dev/null.
        let Some(pretty) = pretty_name() else { std::process::exit(1) };
        (cat(&[b"local:", &pretty]), b"local".to_vec())
    } else {
        // Resolve the digest so the document identifies the exact bytes
        // described, not a tag that moves underneath it. Whatever the runtime
        // printed counts, even when it failed; its complaints are dropped.
        let digest = match command(&runtime, &[0]) {
            Ok(mut c) => {
                c.args([OsStr::new("image"), OsStr::new("inspect"), OsStr::from_bytes(&image_ref)])
                    .args(["--format", "{{.Digest}}"])
                    .stdin(Stdio::inherit())
                    .stderr(Stdio::null());
                capture(&mut c).map(|(out, _)| subst(&out)).unwrap_or_default()
            }
            Err(_) => Vec::new(),
        };
        let digest = if digest.is_empty() { b"unknown".to_vec() } else { digest };
        (image_ref.clone(), digest)
    };

    // The query, on this system or in a container of the image with no
    // network. A failure (or a runtime that can't start) ends the run with
    // its status, as set -e did, before anything is written.
    let pkgs = {
        let name = if local { OsStr::new("rpm") } else { runtime.as_os_str() };
        let out = command(name, &[0, 2]).and_then(|mut c| {
            if local {
                c.args(["-qa", "--qf", QF]);
            } else {
                c.args(["run", "--rm", "--network=none"])
                    .arg(OsStr::from_bytes(&image_ref))
                    .args(["rpm", "-qa", "--qf", QF]);
            }
            capture(c.stdin(Stdio::inherit()).stderr(Stdio::inherit()))
        });
        match out {
            Ok((stdout, status)) if status.success() => subst(&stdout),
            Ok((_, status)) => std::process::exit(code(status)),
            Err(e) => std::process::exit(not_started(name, &e)),
        }
    };

    // printf '%s\n' "$pkgs": the lines, the last one ended again (an empty
    // result is one empty line).
    let lines: Vec<&[u8]> = pkgs.split(|&b| b == b'\n').collect();

    // gpg-pubkey is not a package. rpm keeps imported signing keys in the
    // same database, versioned by key fingerprint; emitting them as SPDX
    // packages would describe the mise and rpmfusion keys as installed
    // software. They are dropped, and the count is REPORTED on stderr rather
    // than silently vanishing. awk -F'\t': a field ends at each tab, so a
    // line with no tab is all one field.
    let key = |l: &[u8]| l.split(|&b| b == b'\t').next() == Some(&b"gpg-pubkey"[..]);
    let keys = lines.iter().filter(|l| key(l)).count();
    if keys != 0 {
        say(format!("note: excluded {keys} gpg-pubkey pseudo-package(s)").as_bytes());
    }

    // awk 'NF >= 5 && $1 != "gpg-pubkey"': at least five fields (an empty
    // line has none), and not a key.
    let mut kept = Vec::new();
    for l in &lines {
        if !l.is_empty() && l.iter().filter(|&&b| b == b'\t').count() >= 4 && !key(l) {
            kept.extend_from_slice(l);
            kept.push(b'\n');
        }
    }

    let created = created();
    let mut ns = b"https://pulsar.arclight.digital/spdx/".to_vec();
    ns.extend_from_slice(&digest);
    std::process::exit(document(kept, &ns, &created, &name, &digest));
}

/// The two jq stages, the first fed the kept lines (by awk, here a thread)
/// and piped to the second, whose output is ours. pipefail: the status is
/// the rightmost stage's that failed, awk's being 141 when the first jq
/// stopped reading.
fn document(kept: Vec<u8>, ns: &[u8], created: &[u8], name: &[u8], digest: &[u8]) -> i32 {
    let mut status = [0i32; 3];

    let first = command(OsStr::new("jq"), &[2]).and_then(|mut c| {
        c.args(["-R", "-s", "-c", FILTER_PACKAGES])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
    });
    let (mut first, writer, between) = match first {
        Ok(mut child) => {
            let mut stdin = child.stdin.take().expect("piped");
            let writer = std::thread::spawn(move || match stdin.write_all(&kept) {
                Ok(()) => 0,
                Err(e) if e.kind() == std::io::ErrorKind::BrokenPipe => 141,
                Err(_) => 2,
            });
            let between = Stdio::from(child.stdout.take().expect("piped"));
            (Some(child), Some(writer), between)
        }
        Err(e) => {
            // bash reports it and runs the next stage on an empty pipe
            status[1] = not_started(OsStr::new("jq"), &e);
            (None, None, Stdio::null())
        }
    };

    let second = command(OsStr::new("jq"), &[1, 2]).and_then(|mut c| {
        c.arg("--arg")
            .arg("ns")
            .arg(OsStr::from_bytes(ns))
            .arg("--arg")
            .arg("created")
            .arg(OsStr::from_bytes(created))
            .arg("--arg")
            .arg("ref")
            .arg(OsStr::from_bytes(name))
            .arg("--arg")
            .arg("digest")
            .arg(OsStr::from_bytes(digest))
            .arg(FILTER_DOCUMENT)
            .stdin(between)
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .spawn()
    });
    match second {
        Ok(mut child) => status[2] = child.wait().map(code).unwrap_or(1),
        Err(e) => status[2] = not_started(OsStr::new("jq"), &e),
    }
    if let Some(child) = first.as_mut() {
        status[1] = child.wait().map(code).unwrap_or(1);
    }
    if let Some(w) = writer {
        status[0] = w.join().unwrap_or(1);
    }
    status.iter().rev().copied().find(|&s| s != 0).unwrap_or(0)
}

/// The creation time, as `date -u -d "@${SOURCE_DATE_EPOCH:-$(date -u +%s)}"
/// +%Y-%m-%dT%H:%M:%SZ` gives it: SPDX 2.3 wants YYYY-MM-DDThh:mm:ssZ, and
/// SOURCE_DATE_EPOCH is seconds since 1970. A date that fails (an epoch it
/// can't read) says so on stderr and leaves it empty; the document still
/// goes out, as it did.
fn created() -> Vec<u8> {
    let epoch = match std::env::var_os("SOURCE_DATE_EPOCH") {
        Some(e) if !e.is_empty() => e.into_vec(),
        _ => date(&[OsStr::new("-u"), OsStr::new("+%s")]),
    };
    let at = OsString::from_vec(cat(&[b"@", &epoch]));
    date(&[OsStr::new("-u"), OsStr::new("-d"), &at, OsStr::new("+%Y-%m-%dT%H:%M:%SZ")])
}

/// `$(date ...)`: its output whatever its status.
fn date(args: &[&OsStr]) -> Vec<u8> {
    let out = command(OsStr::new("date"), &[0, 2])
        .and_then(|mut c| capture(c.args(args).stdin(Stdio::inherit()).stderr(Stdio::inherit())));
    match out {
        Ok((stdout, _)) => subst(&stdout),
        Err(e) => {
            not_started(OsStr::new("date"), &e);
            Vec::new()
        }
    }
}

/// A command's standard output and status.
fn capture(c: &mut Command) -> std::io::Result<(Vec<u8>, ExitStatus)> {
    let out = c.stdout(Stdio::piped()).output()?;
    Ok((out.stdout, out.status))
}

/// What `$(...)` makes of output: NUL bytes dropped (bash warns, once per
/// substitution, and drops them), and every trailing newline cut.
fn subst(out: &[u8]) -> Vec<u8> {
    if out.contains(&0) {
        say(b"rpm-sbom: warning: command substitution: ignored null byte in input");
    }
    let mut v: Vec<u8> = out.iter().copied().filter(|&b| b != 0).collect();
    while v.last() == Some(&b'\n') {
        v.pop();
    }
    v
}

/// A finished command's status as the shell gives it: 128+N for a signal.
fn code(s: ExitStatus) -> i32 {
    s.code().unwrap_or_else(|| 128 + s.signal().unwrap_or(0))
}

/// Why a command could not start, said as bash says it (after our name, not
/// the script's line), and the status bash gives it. A file that was found
/// and would not run is named by the path it was found at.
fn not_started(name: &OsStr, e: &std::io::Error) -> i32 {
    let slash = name.as_bytes().contains(&b'/');
    let (why, status) = match e.kind() {
        std::io::ErrorKind::NotFound if !slash => ("command not found".to_string(), 127),
        std::io::ErrorKind::NotFound => ("No such file or directory".to_string(), 127),
        std::io::ErrorKind::PermissionDenied => ("Permission denied".to_string(), 126),
        _ => (e.to_string(), 126),
    };
    let shown = match e.kind() {
        std::io::ErrorKind::NotFound => name.to_os_string(),
        _ => find(name).map_or_else(|| name.to_os_string(), PathBuf::into_os_string),
    };
    say(&cat(&[b"rpm-sbom: ", shown.as_bytes(), b": ", why.as_bytes()]));
    status
}

/// A line on stderr.
fn say(msg: &[u8]) {
    let mut e = std::io::stderr().lock();
    let _ = e.write_all(&cat(&[msg, b"\n"]));
}

fn cat(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}

// ---------------------------------------------------------------------------
// Finding a command as bash does: a name with a slash is used as it is;
// otherwise the first executable file of that name on PATH (an empty entry
// being the current folder), else the first such file at all, which then
// fails to run as "Permission denied". PATH not set: bash's own default,
// which its children don't get. argv[0] stays the name as written.
// ---------------------------------------------------------------------------

fn search_path() -> Vec<u8> {
    std::env::var_os("PATH").map(OsString::into_vec).unwrap_or_else(|| BASH_DEFAULT_PATH.as_bytes().to_vec())
}

fn executable(p: &Path) -> bool {
    let c = std::ffi::CString::new(p.as_os_str().as_bytes()).unwrap_or_default();
    unsafe { libc::faccessat(libc::AT_FDCWD, c.as_ptr(), libc::X_OK, libc::AT_EACCESS) == 0 }
}

/// The file `name` runs, by bash's search; None when there is none.
fn find(name: &OsStr) -> Option<PathBuf> {
    if name.as_bytes().contains(&b'/') {
        return Some(PathBuf::from(name));
    }
    let mut fallback = None;
    for dir in search_path().split(|&b| b == b':') {
        let dir: &[u8] = if dir.is_empty() { b"." } else { dir };
        let p = Path::new(OsStr::from_bytes(dir)).join(name);
        match std::fs::metadata(&p) {
            Ok(m) if !m.is_dir() => {
                if executable(&p) {
                    return Some(p);
                }
                fallback.get_or_insert(p);
            }
            _ => {}
        }
    }
    fallback
}

/// `command -v NAME >/dev/null`: whether the search finds a file at all.
fn command_v(name: &str) -> bool {
    find(OsStr::new(name)).is_some()
}

/// A Command for `name` as bash would run it, or NotFound. `inherited` are
/// the standard fds it gets from this process rather than a pipe or
/// /dev/null (see as_bash).
fn command(name: &OsStr, inherited: &'static [c_int]) -> std::io::Result<Command> {
    let path = find(name).ok_or_else(|| std::io::Error::from(std::io::ErrorKind::NotFound))?;
    let mut c = Command::new(path);
    c.arg0(name);
    as_bash(&mut c, inherited);
    Ok(c)
}

// ---------------------------------------------------------------------------
// How bash starts what it runs. std reopens a standard fd that was closed at
// start on /dev/null, and ignores SIGPIPE, before main; bash would hand the
// closed fd (a jq writing to a closed stdout fails, status 2) and SIGPIPE as
// it got them. bash ignores SIGQUIT for itself and gives what it runs the
// disposition it started with.
// ---------------------------------------------------------------------------

/// Bit n set: fd n (0, 1 or 2) was closed at start.
static CLOSED_AT_START: AtomicU8 = AtomicU8::new(0);
static PIPE_IGNORED_AT_START: AtomicBool = AtomicBool::new(false);
static QUIT_IGNORED_AT_START: AtomicBool = AtomicBool::new(false);

extern "C" fn record_start_state() {
    let mut closed = 0;
    for fd in 0..3 {
        if unsafe { libc::fcntl(fd, libc::F_GETFD) } == -1 {
            closed |= 1 << fd;
        }
    }
    CLOSED_AT_START.store(closed, Relaxed);
    PIPE_IGNORED_AT_START.store(ignored(libc::SIGPIPE), Relaxed);
    QUIT_IGNORED_AT_START.store(ignored(libc::SIGQUIT), Relaxed);
}

// The dynamic loader runs .init_array before main, so before std's start-up.
#[used]
#[link_section = ".init_array"]
static RECORD_START_STATE: extern "C" fn() = record_start_state;

/// Whether `sig` is ignored (SIG_IGN) right now.
fn ignored(sig: c_int) -> bool {
    unsafe {
        let mut old: libc::sigaction = std::mem::zeroed();
        libc::sigaction(sig, std::ptr::null(), &mut old) == 0 && old.sa_sigaction == libc::SIG_IGN
    }
}

/// Makes `cmd` start as bash would start it: each of `inherited` closed if
/// it was closed at start, SIGPIPE ignored if it was ignored at start (std
/// sets it back to the default in every child, and resets the signal mask,
/// before this runs), and SIGQUIT, which this process ignores and an exec
/// would hand on ignored, back at the default unless it was ignored at
/// start.
fn as_bash(cmd: &mut Command, inherited: &'static [c_int]) {
    let closed = CLOSED_AT_START.load(Relaxed);
    let pipe_ignored = PIPE_IGNORED_AT_START.load(Relaxed);
    let quit_ignored = QUIT_IGNORED_AT_START.load(Relaxed);
    unsafe {
        cmd.pre_exec(move || {
            for &fd in inherited {
                if closed & (1 << fd) != 0 {
                    libc::close(fd);
                }
            }
            if pipe_ignored {
                libc::signal(libc::SIGPIPE, libc::SIG_IGN);
            }
            if !quit_ignored {
                libc::signal(libc::SIGQUIT, libc::SIG_DFL);
            }
            Ok(())
        });
    }
}

// ---------------------------------------------------------------------------
// `$(. /usr/lib/os-release 2>/dev/null && echo "${PRETTY_NAME:-unknown}")`:
// the file is shell assignments, read here rather than run. The last
// PRETTY_NAME it sets, else the one in our environment, else "unknown" (also
// for an empty one). None when the file can't be read, which ended the
// original.
// ---------------------------------------------------------------------------

fn pretty_name() -> Option<Vec<u8>> {
    let text = std::fs::read(OS_RELEASE).ok()?;
    let value = match assigned(&text, b"PRETTY_NAME") {
        Some(v) => v,
        None => std::env::var_os("PRETTY_NAME").map(OsString::into_vec).unwrap_or_default(),
    };
    let value = if value.is_empty() { b"unknown".to_vec() } else { value };
    Some(subst(&echo(value)))
}

/// What bash's echo prints of one argument, less the newline: nothing for
/// an argument it takes as its options (-n, -e, -E and their mixes).
fn echo(arg: Vec<u8>) -> Vec<u8> {
    let options = arg.len() > 1 && arg[0] == b'-' && arg[1..].iter().all(|b| matches!(b, b'n' | b'e' | b'E'));
    if options {
        Vec::new()
    } else {
        arg
    }
}

/// The value the last `NAME=...` in `text` gives NAME, read with the shell's
/// quoting: '...' as is, "..." with \ before $ ` " \ and newline, and \ on
/// its own before any character; a backslash-newline joins lines. Comments
/// and blank lines are skipped. A line that is not assignments (a command)
/// is skipped whole, and $ and ` are kept as they are, not expanded:
/// os-release(5) allows neither.
fn assigned(text: &[u8], name: &[u8]) -> Option<Vec<u8>> {
    let mut found = None;
    let mut i = 0;
    let n = text.len();
    let blank = |b: u8| b == b' ' || b == b'\t';
    let ends = |b: u8| blank(b) || matches!(b, b'\n' | b';' | b'&' | b'|' | b'<' | b'>' | b'(' | b')');
    while i < n {
        // the start of a word
        while i < n && (blank(text[i]) || text[i] == b'\n' || text[i] == b';') {
            i += 1;
        }
        if i >= n {
            break;
        }
        if text[i] == b'#' {
            while i < n && text[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        let start = i;
        while i < n && (text[i].is_ascii_alphanumeric() || text[i] == b'_') {
            i += 1;
        }
        let word = &text[start..i];
        let is_name = !word.is_empty() && !word[0].is_ascii_digit();
        if !(is_name && i < n && text[i] == b'=') {
            // not an assignment: skip the rest of the line
            while i < n && text[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        i += 1;
        let mut value = Vec::new();
        while i < n && !ends(text[i]) {
            match text[i] {
                b'\\' => {
                    if i + 1 < n {
                        if text[i + 1] != b'\n' {
                            value.push(text[i + 1]);
                        }
                        i += 2;
                    } else {
                        value.push(b'\\');
                        i += 1;
                    }
                }
                b'\'' => {
                    i += 1;
                    while i < n && text[i] != b'\'' {
                        value.push(text[i]);
                        i += 1;
                    }
                    i += 1;
                }
                b'"' => {
                    i += 1;
                    while i < n && text[i] != b'"' {
                        if text[i] == b'\\' && i + 1 < n && matches!(text[i + 1], b'$' | b'`' | b'"' | b'\\' | b'\n') {
                            if text[i + 1] != b'\n' {
                                value.push(text[i + 1]);
                            }
                            i += 2;
                        } else {
                            value.push(text[i]);
                            i += 1;
                        }
                    }
                    i += 1;
                }
                b => {
                    value.push(b);
                    i += 1;
                }
            }
        }
        if word == name {
            found = Some(value);
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pn(text: &str) -> Option<String> {
        assigned(text.as_bytes(), b"PRETTY_NAME").map(|v| String::from_utf8(v).unwrap())
    }

    #[test]
    fn fedora_os_release() {
        let text = "NAME=\"Fedora Linux\"\nVERSION=\"44 (Container Image)\"\nID=fedora\n\
                    PRETTY_NAME=\"Fedora Linux 44 (Container Image)\"\nANSI_COLOR=\"0;38;2;60;110;180\"\n";
        assert_eq!(pn(text).as_deref(), Some("Fedora Linux 44 (Container Image)"));
    }

    #[test]
    fn shell_quoting() {
        assert_eq!(pn("PRETTY_NAME='a \"b\" \\c'").as_deref(), Some("a \"b\" \\c"));
        assert_eq!(pn("PRETTY_NAME=\"a \\\"b\\\" \\c \\$x\"").as_deref(), Some("a \"b\" \\c $x"));
        assert_eq!(pn("PRETTY_NAME=a\\ b c").as_deref(), Some("a b"));
        assert_eq!(pn("PRETTY_NAME=\"one\ntwo\"").as_deref(), Some("one\ntwo"));
        assert_eq!(pn("PRETTY_NAME=\"one\\\ntwo\"").as_deref(), Some("onetwo"));
        assert_eq!(pn("PRETTY_NAME=").as_deref(), Some(""));
    }

    #[test]
    fn last_assignment_wins_and_others_are_skipped() {
        let text = "# PRETTY_NAME=comment\nPRETTY_NAME=first\nexport PRETTY_NAME=cmd\n  A=1 PRETTY_NAME=second; B=2\nXPRETTY_NAME=no\n";
        assert_eq!(pn(text).as_deref(), Some("second"));
        assert_eq!(pn("NAME=x\nID=y\n"), None);
    }

    #[test]
    fn subst_drops_nul_and_trailing_newlines() {
        assert_eq!(subst(b"a\0b\n\n\n"), b"ab".to_vec());
        assert_eq!(subst(b"\n"), b"".to_vec());
        assert_eq!(subst(b"a\nb\n"), b"a\nb".to_vec());
    }
}
