//! sign-file-oracle: sign kernel modules without ever holding the signing
//! key. It stands in for the kernel's scripts/sign-file inside the nvidia
//! image build (brp-kmodsign runs `scripts/sign-file sha256 <key> <cert>
//! <module>` on every uncompressed .ko): the module goes to the signer, a
//! detached signature comes back, and the real sign-file attaches it
//! (`sign-file -s <sig> sha256 <cert> <module>`). The <key> argument is
//! ignored: the key stays on the signer host. Fails closed, always: a
//! signer that is unreachable, unauthorised, slow or returning nonsense
//! fails the module, the RPM and the image build.
//!
//! Environment:
//!   PULSAR_SIGNER_URL     base URL of the signer
//!   PULSAR_SIGNER_TOKEN   bearer token, or
//!   PULSAR_SIGNER_TOKEN_FILE  path to read it from
//!   PULSAR_SIGNER_CA_FILE the signer's TLS certificate (pinned, never -k)
//!   PULSAR_SIGNER_TIMEOUT connect+total timeout in seconds (default 120)
//!   PULSAR_SIGN_FILE_REAL path to the real sign-file (default: alongside,
//!                         sign-file.real)
//!
//! It runs curl and the real sign-file. The token reaches curl on its
//! stdin (`-K -`), never its command line. Its two temporary files are
//! removed however it ends, a signal included; it then dies of that
//! signal. Every failure is one line, `sign-file-oracle: <why>`, and
//! exit 1.

use nix::sys::signal::{self, SigHandler, SigSet, Signal};
use nix::unistd::{access, AccessFlags};
use std::ffi::{OsStr, OsString};
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

/// What ends a kernel module that carries a signature.
const TRAILER: &[u8] = b"~Module signature appended~\n";

/// The signals that were ignored when the program started, a bit each.
static IGNORED_AT_START: AtomicU64 = AtomicU64::new(0);

/// Notes which signals arrived ignored. The program's entry runs this
/// before Rust's own start-up, which sets SIGPIPE to ignored whatever it
/// was.
pub fn record_ignored_at_start() {
    let mut m = 0u64;
    for s in 1..64 {
        // SAFETY: sigaction(2) with no new action only reads the current one.
        let mut old: libc::sigaction = unsafe { std::mem::zeroed() };
        if unsafe { libc::sigaction(s, std::ptr::null(), &mut old) } == 0 && old.sa_sigaction == libc::SIG_IGN {
            m |= 1 << s;
        }
    }
    IGNORED_AT_START.store(m, Ordering::SeqCst);
}

fn ignored_at_start(sig: Signal) -> bool {
    IGNORED_AT_START.load(Ordering::SeqCst) & (1 << sig as i32) != 0
}

/// A command that starts with the signals this program was started with:
/// Rust gives a child the default SIGPIPE, also when it came ignored.
fn cmd(program: impl AsRef<OsStr>) -> Command {
    let mut c = Command::new(program);
    if ignored_at_start(Signal::SIGPIPE) {
        // SAFETY: signal(2) between fork and exec.
        unsafe {
            c.pre_exec(|| {
                libc::signal(libc::SIGPIPE, libc::SIG_IGN);
                Ok(())
            });
        }
    }
    c
}

/// The temporary files, removed however the program ends.
static TEMPS: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

fn temps() -> std::sync::MutexGuard<'static, Vec<PathBuf>> {
    TEMPS.lock().unwrap_or_else(|e| e.into_inner())
}

fn temp() -> Result<PathBuf, String> {
    // held while the file is made, so a signal never finds one unlisted
    let mut list = temps();
    let made = tempfile::NamedTempFile::new().and_then(|f| f.keep().map_err(|e| e.error));
    let (_, path) = made.map_err(|e| format!("cannot make a temporary file: {e}"))?;
    list.push(path.clone());
    Ok(path)
}

fn remove(list: &mut Vec<PathBuf>) {
    for p in list.drain(..) {
        let _ = std::fs::remove_file(p);
    }
}

/// From here on HUP, INT and TERM remove the temporary files and then end
/// the program as that signal would have. One that was ignored at the
/// start stays ignored.
fn watch_signals() {
    let mut set = SigSet::empty();
    for s in [Signal::SIGHUP, Signal::SIGINT, Signal::SIGTERM] {
        if !ignored_at_start(s) {
            set.add(s);
        }
    }
    if set.thread_block().is_err() {
        return;
    }
    std::thread::spawn(move || loop {
        if let Ok(sig) = set.wait() {
            // never given back: nothing makes a file after this
            let mut list = temps();
            remove(&mut list);
            // SAFETY: the default action, then the signal itself.
            let _ = unsafe { signal::signal(sig, SigHandler::SigDfl) };
            let mut one = SigSet::empty();
            one.add(sig);
            let _ = one.thread_unblock();
            let _ = signal::raise(sig);
        }
    });
}

pub fn main() -> ! {
    let args: Vec<OsString> = std::env::args_os().collect();
    let status = match run(&args) {
        Ok(()) => 0,
        Err(why) => {
            eprintln!("sign-file-oracle: {why}");
            1
        }
    };
    remove(&mut temps());
    std::process::exit(status)
}

fn set(name: &str) -> Option<OsString> {
    std::env::var_os(name).filter(|v| !v.is_empty())
}

fn run(argv: &[OsString]) -> Result<(), String> {
    let real = set("PULSAR_SIGN_FILE_REAL").map(PathBuf::from).unwrap_or_else(|| {
        let me = argv.first().map(Path::new).and_then(Path::parent).filter(|d| !d.as_os_str().is_empty());
        me.unwrap_or(Path::new(".")).join("sign-file.real")
    });
    if !real.is_file() || access(&real, AccessFlags::X_OK).is_err() {
        return Err(format!("real sign-file not found at {}", real.display()));
    }

    // Anything that is not the plain <hash> <key> <x509> <module> [dest]
    // form is not ours to intercept.
    let args = argv.get(1..).unwrap_or_default();
    if args.len() < 4 || args[0].as_bytes().starts_with(b"-") {
        let e = cmd(&real).args(args).exec();
        return Err(format!("cannot run {}: {e}", real.display()));
    }
    let (hash, cert, module, dest) = (&args[0], Path::new(&args[2]), Path::new(&args[3]), args.get(4).filter(|d| !d.is_empty()));
    if access(cert, AccessFlags::R_OK).is_err() {
        return Err(format!("certificate not readable: {}", cert.display()));
    }
    if access(module, AccessFlags::R_OK).is_err() {
        return Err(format!("module not readable: {}", module.display()));
    }

    let url = set("PULSAR_SIGNER_URL").ok_or("PULSAR_SIGNER_URL is not set")?;
    let url = url.to_string_lossy();
    let base = url.strip_suffix('/').unwrap_or(&url);
    let timeout = set("PULSAR_SIGNER_TIMEOUT").unwrap_or_else(|| "120".into());
    let token = match (set("PULSAR_SIGNER_TOKEN"), set("PULSAR_SIGNER_TOKEN_FILE")) {
        (Some(t), _) => t.into_encoded_bytes(),
        (None, Some(f)) => {
            let read = std::fs::read(&f).map_err(|e| format!("cannot read the signer token from {}: {e}", Path::new(&f).display()))?;
            read.trim_ascii_end().to_vec()
        }
        (None, None) => Vec::new(),
    };
    if token.is_empty() {
        return Err("no signer token (set PULSAR_SIGNER_TOKEN or _FILE)".into());
    }
    // Pinned trust, never -k; set but unreadable is a configuration error.
    let ca = set("PULSAR_SIGNER_CA_FILE");
    if let Some(ca) = ca.as_deref().map(Path::new) {
        if access(ca, AccessFlags::R_OK).is_err() {
            return Err(format!("PULSAR_SIGNER_CA_FILE is set but unreadable: {}", ca.display()));
        }
    }

    watch_signals();
    let sig = temp()?;
    let said = temp()?;

    // curl's stderr to its own file; the error page never in the signature
    // (--fail-with-body); the token in a header, through curl's config on
    // stdin.
    let module_name = module.file_name().unwrap_or_default().to_string_lossy();
    let mut data = OsString::from("@");
    data.push(module);
    let mut curl = cmd("curl");
    curl.args(["-sS", "--fail-with-body", "-K", "-", "--max-time"]).arg(&timeout);
    if let Some(ca) = &ca {
        curl.arg("--cacert").arg(ca);
    }
    curl.arg("-o").arg(&sig).args(["-w", "%{http_code}", "-H"]);
    curl.arg(format!("X-Pulsar-Hash-Algo: {}", hash.to_string_lossy()));
    curl.arg("-H").arg(format!("X-Pulsar-Module: {module_name}"));
    curl.args(["-H", "Content-Type: application/octet-stream", "--data-binary"]).arg(data);
    curl.arg(format!("{base}/sign-module"));
    let errors = std::fs::File::create(&said).map_err(|e| format!("cannot write {}: {e}", said.display()))?;
    let mut curl = curl
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(errors)
        .spawn()
        .map_err(|e| format!("cannot run curl: {e}"))?;
    if let Some(mut config) = curl.stdin.take() {
        // a curl that never reads it fails the request below
        let _ = config.write_all(&[b"header = \"Authorization: Bearer ", token.as_slice(), b"\"\n"].concat());
    }
    let asked = curl.wait_with_output().map_err(|e| format!("cannot run curl: {e}"))?;
    let signature = std::fs::read(&sig).unwrap_or_default();
    if !asked.status.success() {
        // what curl said, on one line, and the start of the signer's answer
        let said = std::fs::read(&said).unwrap_or_default();
        let said = String::from_utf8_lossy(&said[..said.len().min(300)]).replace('\n', " ");
        let page = String::from_utf8_lossy(&signature[..signature.len().min(200)]);
        return Err(format!("signer request failed: {said}{}", page.trim_end_matches('\n')));
    }
    let http_code = String::from_utf8_lossy(&asked.stdout);
    if http_code != "200" {
        return Err(format!("signer returned HTTP {http_code}"));
    }
    // A PKCS#7/CMS signature is DER: it must start with a SEQUENCE tag.
    match signature.first() {
        None => return Err("signer returned an empty signature".into()),
        Some(0x30) => {}
        Some(other) => return Err(format!("signer response is not DER (first byte 0x{other:02x})")),
    }

    let mut attach = cmd(&real);
    attach.arg("-s").arg(&sig).arg(hash).arg(cert).arg(module).args(dest);
    if !attach.status().is_ok_and(|s| s.success()) {
        return Err(format!("attaching the signature to {} failed", module.display()));
    }

    // The same trailer brp-kmodsign checks.
    let target = dest.map_or(module, Path::new);
    let mut end = Vec::new();
    let read = std::fs::File::open(target).and_then(|mut f| {
        f.seek(SeekFrom::End(-(TRAILER.len() as i64)))?;
        f.read_to_end(&mut end)
    });
    if read.is_err() || end != TRAILER {
        return Err(format!("no signature trailer on {} after attaching", target.display()));
    }
    eprintln!("sign-file-oracle: signed {module_name} via {base}");
    Ok(())
}
