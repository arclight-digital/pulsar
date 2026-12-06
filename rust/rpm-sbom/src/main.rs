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
//! The document is built by jq, with the two programs below, so its JSON
//! (key order, escapes, how bytes that aren't UTF-8 are replaced) is jq's.
//! rpm, the container runtime and jq are run by name from PATH. A query that
//! fails ends the run with its status (128+N for a signal, 127 for a command
//! that isn't there, 126 for one that can't run) before anything is written;
//! the status of the two jq stages is the last one's that failed.
//!
//! The running system's name is PRETTY_NAME from /usr/lib/os-release, read
//! as os-release(5) describes the file: `NAME=value` lines, the value quoted
//! as a shell quotes it. A line that is anything else is passed over.

use libc::c_int;
use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering::Relaxed};

// EPOCH is the reason the lines go through jq rather than a plain --qf: rpm
// prints "(none)" for packages without one, and an SBOM that records a
// literal "(none):1.2-3" as the version breaks every comparison downstream.
// Epoch is folded in only when it exists, which is exactly how rpm itself
// renders NEVRA. rpm, not this program, turns these \t and \n into bytes.
const QF: &str = r"%{NAME}\t%{EPOCH}\t%{VERSION}\t%{RELEASE}\t%{ARCH}\t%{LICENSE}\n";

// The package lines as objects: jq's first program (`jq -R -s -c`).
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

// The document: jq's second program.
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

// Where jq is looked for when PATH is not set.
const DEFAULT_PATH: &str = "/usr/local/bin:/usr/bin";

fn main() {
    // SIGQUIT is ignored here; what this runs gets it as this was started
    // with it (see start_as_started).
    unsafe {
        libc::signal(libc::SIGQUIT, libc::SIG_IGN);
    }

    // Two sources, one implementation. CI describes an image it just built;
    // `pulsar sbom` describes the running system. Both are the same query
    // against the same database, so they must not be two pieces of code that
    // can disagree about what a package version looks like.
    let image_ref: Vec<u8> = std::env::args_os().nth(1).map(OsString::into_vec).unwrap_or_default();
    let path = std::env::var_os("PATH").unwrap_or_else(|| DEFAULT_PATH.into());
    if !std::env::split_paths(&path).any(|dir| dir.join("jq").is_file()) {
        say(b"jq is required");
        std::process::exit(1);
    }

    let runtime: OsString = match std::env::var_os("CONTAINER_RUNTIME") {
        Some(r) if !r.is_empty() => r,
        _ => "podman".into(),
    };

    let local = image_ref == b"--local" || image_ref.is_empty();
    let (name, digest) = if local {
        // An os-release that can't be read ends the run, status 1, with
        // nothing said.
        let Ok(text) = std::fs::read(OS_RELEASE) else { std::process::exit(1) };
        let env = std::env::var_os("PRETTY_NAME").map(OsString::into_vec);
        ([&b"local:"[..], &local_name(&text, env)].concat(), b"local".to_vec())
    } else {
        // Resolve the digest so the document identifies the exact bytes
        // described, not a tag that moves underneath it. Whatever the runtime
        // printed counts, even when it failed; its complaints are dropped.
        let mut c = command(&runtime, &[0]);
        c.args([OsStr::new("image"), OsStr::new("inspect"), OsStr::from_bytes(&image_ref)])
            .args(["--format", "{{.Digest}}"])
            .stdin(Stdio::inherit())
            .stderr(Stdio::null());
        let digest = capture(&mut c).map(|(out, _)| text_of(&out)).unwrap_or_default();
        let digest = if digest.is_empty() { b"unknown".to_vec() } else { digest };
        (image_ref.clone(), digest)
    };

    // The query, on this system or in a container of the image with no
    // network. A failure (or a runtime that can't start) ends the run with
    // its status before anything is written.
    let pkgs = {
        let name = if local { OsStr::new("rpm") } else { runtime.as_os_str() };
        let mut c = command(name, &[0, 2]);
        if local {
            c.args(["-qa", "--qf", QF]);
        } else {
            c.args(["run", "--rm", "--network=none"])
                .arg(OsStr::from_bytes(&image_ref))
                .args(["rpm", "-qa", "--qf", QF]);
        }
        match capture(c.stdin(Stdio::inherit()).stderr(Stdio::inherit())) {
            Ok((stdout, status)) if status.success() => text_of(&stdout),
            Ok((_, status)) => std::process::exit(code(status)),
            Err(e) => std::process::exit(not_started(name, &e)),
        }
    };

    let lines: Vec<&[u8]> = pkgs.split(|&b| b == b'\n').collect();

    // gpg-pubkey is not a package. rpm keeps imported signing keys in the
    // same database, versioned by key fingerprint; emitting them as SPDX
    // packages would describe the mise and rpmfusion keys as installed
    // software. They are dropped, and the count is REPORTED on stderr rather
    // than silently vanishing. A line's name is what comes before its first
    // tab, so a line with no tab is all name.
    let key = |l: &[u8]| l.split(|&b| b == b'\t').next() == Some(&b"gpg-pubkey"[..]);
    let keys = lines.iter().filter(|l| key(l)).count();
    // A note that can't be written (stderr closed or full) ends the run
    // there, status 1, before the document.
    if keys != 0 && !note(format!("note: excluded {keys} gpg-pubkey pseudo-package(s)").as_bytes()) {
        std::process::exit(1);
    }

    // A package line has at least five fields, and is not a key.
    let mut kept = Vec::new();
    for l in &lines {
        if !l.is_empty() && l.iter().filter(|&&b| b == b'\t').count() >= 4 && !key(l) {
            kept.extend_from_slice(l);
            kept.push(b'\n');
        }
    }

    let created = created();
    let ns = [b"https://pulsar.arclight.digital/spdx/", &digest[..]].concat();
    std::process::exit(document(kept, &ns, created.as_bytes(), &name, &digest));
}

/// The two jq stages, the first fed the kept lines (from a thread) and piped
/// to the second, whose output is ours. The status is that of the last
/// stage that failed, the feeding thread's being 141 when the first jq
/// stopped reading.
fn document(kept: Vec<u8>, ns: &[u8], created: &[u8], name: &[u8], digest: &[u8]) -> i32 {
    let mut status = [0i32; 3];

    let first = command(OsStr::new("jq"), &[2])
        .args(["-R", "-s", "-c", FILTER_PACKAGES])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn();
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
            // said, and the second stage runs on an empty input
            status[1] = not_started(OsStr::new("jq"), &e);
            (None, None, Stdio::null())
        }
    };

    let second = command(OsStr::new("jq"), &[1, 2])
        .arg("--arg")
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
        .spawn();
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

/// The creation time: SPDX 2.3 wants YYYY-MM-DDThh:mm:ssZ. It is
/// SOURCE_DATE_EPOCH (seconds since 1970) when that is set, else now. An
/// epoch that is not a time is said on stderr and leaves it empty; the
/// document still goes out.
fn created() -> String {
    let at = match std::env::var_os("SOURCE_DATE_EPOCH") {
        Some(epoch) if !epoch.is_empty() => {
            let at = epoch.to_str().and_then(|e| e.parse().ok()).and_then(|secs| chrono::DateTime::from_timestamp(secs, 0));
            if at.is_none() {
                say(format!("rpm-sbom: SOURCE_DATE_EPOCH is not a time: {}", epoch.to_string_lossy()).as_bytes());
            }
            at
        }
        _ => Some(chrono::DateTime::from(std::time::SystemTime::now())),
    };
    at.map(|at| at.format("%Y-%m-%dT%H:%M:%SZ").to_string()).unwrap_or_default()
}

/// A command's standard output and status.
fn capture(c: &mut Command) -> std::io::Result<(Vec<u8>, ExitStatus)> {
    let out = c.stdout(Stdio::piped()).output()?;
    Ok((out.stdout, out.status))
}

/// A command's output as the text this uses: NUL bytes dropped (one can't
/// go in an argument, and has no place in a package line), and every
/// trailing newline cut.
fn text_of(out: &[u8]) -> Vec<u8> {
    let mut v: Vec<u8> = out.iter().copied().filter(|&b| b != 0).collect();
    while v.last() == Some(&b'\n') {
        v.pop();
    }
    v
}

/// A finished command's status as this program's: 128+N for a signal.
fn code(s: ExitStatus) -> i32 {
    s.code().unwrap_or_else(|| 128 + s.signal().unwrap_or(0))
}

/// Why a command could not start, said in one line, and the status for it:
/// 127 for one that isn't there, 126 for one that can't run.
fn not_started(name: &OsStr, e: &std::io::Error) -> i32 {
    let slash = name.as_bytes().contains(&b'/');
    let (why, status) = match e.kind() {
        std::io::ErrorKind::NotFound if !slash => ("command not found".to_string(), 127),
        std::io::ErrorKind::NotFound => ("No such file or directory".to_string(), 127),
        std::io::ErrorKind::PermissionDenied => ("Permission denied".to_string(), 126),
        _ => (e.to_string(), 126),
    };
    say(&[b"rpm-sbom: ", name.as_bytes(), b": ", why.as_bytes()].concat());
    status
}

/// A line on stderr about a failure: a failed write changes nothing.
fn say(msg: &[u8]) {
    let mut e = std::io::stderr().lock();
    let _ = e.write_all(&[msg, b"\n"].concat());
}

/// The line on stderr that counts the keys left out: whether it was
/// written. A stderr closed at start can't be (std reopened it on
/// /dev/null). A pipe with no reader ends this by SIGPIPE, unless it
/// started with SIGPIPE ignored.
fn note(msg: &[u8]) -> bool {
    if CLOSED_AT_START.load(Relaxed) & (1 << 2) != 0 {
        return false;
    }
    let mut e = std::io::stderr().lock();
    match e.write_all(&[msg, b"\n"].concat()).and_then(|()| e.flush()) {
        Ok(()) => true,
        Err(err) => {
            if err.kind() == std::io::ErrorKind::BrokenPipe && !PIPE_IGNORED_AT_START.load(Relaxed) {
                unsafe {
                    libc::signal(libc::SIGPIPE, libc::SIG_DFL);
                    libc::raise(libc::SIGPIPE);
                }
            }
            false
        }
    }
}

/// A Command for `name`, found on PATH when it is run. `inherited` are the
/// standard fds it gets from this process rather than a pipe or /dev/null
/// (see start_as_started).
fn command(name: &OsStr, inherited: &'static [c_int]) -> Command {
    let mut c = Command::new(name);
    start_as_started(&mut c, inherited);
    c
}

// ---------------------------------------------------------------------------
// What this runs starts with what this was started with. std reopens a
// standard fd that was closed at start on /dev/null, and ignores SIGPIPE,
// before main; a command here gets the closed fd (a jq writing to a closed
// stdout fails, status 2) and SIGPIPE as this got them, and SIGQUIT, which
// this ignores, as this got it.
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

/// Makes `cmd` start with this process's start state: each of `inherited`
/// closed if it was closed at start, SIGPIPE ignored if it was ignored at
/// start (std sets it back to the default in every child, and resets the
/// signal mask, before this runs), and SIGQUIT, which this process ignores
/// and an exec would hand on ignored, back at the default unless it was
/// ignored at start.
fn start_as_started(cmd: &mut Command, inherited: &'static [c_int]) {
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

/// The running system's name: the last PRETTY_NAME in os-release's text,
/// else the one in our environment, else "unknown" (also for an empty one).
/// os-release(5): a line is `NAME=value`, the value quoted as a shell
/// quotes it, so each line is split as a shell splits it and a line that
/// is not one such word (a comment, a blank line, anything else) sets
/// nothing.
fn local_name(text: &[u8], env: Option<Vec<u8>>) -> Vec<u8> {
    let name = text
        .split(|&b| b == b'\n')
        .filter_map(shlex::bytes::split)
        .filter_map(|words| match &words[..] {
            [word] => word.strip_prefix(b"PRETTY_NAME=").map(<[u8]>::to_vec),
            _ => None,
        })
        .last()
        .or(env)
        .unwrap_or_default();
    if name.is_empty() {
        b"unknown".to_vec()
    } else {
        name
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(text: &str, env: Option<&str>) -> String {
        String::from_utf8(local_name(text.as_bytes(), env.map(|e| e.as_bytes().to_vec()))).unwrap()
    }

    #[test]
    fn the_name_is_os_releases_pretty_name_as_quoted() {
        let fedora = "NAME=\"Fedora Linux\"\n# a comment\n\nPRETTY_NAME=\"Fedora Linux 45 (Silverblue)\"\nID=fedora\n";
        assert_eq!(name(fedora, Some("env")), "Fedora Linux 45 (Silverblue)");
        assert_eq!(name("PRETTY_NAME='it''s \"x\"'\n", None), "its \"x\"");
        assert_eq!(name("PRETTY_NAME=\"a \\\"b\\\" \\$c\"\n", None), "a \"b\" $c");
        assert_eq!(name("PRETTY_NAME=plain\n", None), "plain");
        assert_eq!(name("PRETTY_NAME=a\nPRETTY_NAME=b\n", None), "b");
        assert_eq!(name("XPRETTY_NAME=a\n", None), "unknown");
    }

    #[test]
    fn unset_or_empty_is_unknown_and_the_environment_fills_in() {
        assert_eq!(name("ID=x\n", None), "unknown");
        assert_eq!(name("PRETTY_NAME=\n", Some("env")), "unknown");
        assert_eq!(name("ID=x\n", Some("env")), "env");
        assert_eq!(name("ID=x\n", Some("")), "unknown");
        // not a NAME=value line: passed over
        assert_eq!(name("PRETTY_NAME=a b\nID=x\n", Some("env")), "env");
        assert_eq!(name("PRETTY_NAME=\"a\n", None), "unknown");
    }

    #[test]
    fn a_commands_text_has_no_nul_and_no_trailing_newlines() {
        assert_eq!(text_of(b"a\0b\n\n\n"), b"ab".to_vec());
        assert_eq!(text_of(b"\n"), b"".to_vec());
        assert_eq!(text_of(b"a\nb\n"), b"a\nb".to_vec());
    }
}
