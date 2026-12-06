//! sign-file-oracle: sign kernel modules without ever holding the signing
//! key. It stands in for the kernel's scripts/sign-file inside the nvidia
//! image build (brp-kmodsign runs `scripts/sign-file sha256 <key> <cert>
//! <module>` on every uncompressed .ko): the module goes to the signer, a
//! detached signature comes back, and the real sign-file attaches it
//! (`sign-file -s <sig> sha256 <cert> <module>`). The <key> argument is
//! ignored: the key stays on the signer host. Fails closed, always, with
//! exit status 1: a signer that is unreachable, unauthorised, slow or
//! returning nonsense fails the module, the RPM and the image build.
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
//! curl talks to the signer and the real sign-file attaches the signature.
//! The token reaches curl on its stdin (`-K -`), never its command line.

use std::ffi::OsString;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};

use crate::run::{self, Res, Runner};

const NAME: &str = "sign-file-oracle";
/// What the kernel's sign-file ends a signed module with.
const TRAILER: &[u8] = b"~Module signature appended~\n";

pub fn main() -> ! {
    let args: Vec<OsString> = std::env::args_os().collect();
    // Anything that is not the plain <hash> <key> <x509> <module> [dest]
    // form is not ours to intercept.
    let ours = args.len() >= 5 && !args[1].as_encoded_bytes().starts_with(b"-");
    let r = if ours { Runner::watching(NAME, 1) } else { Runner::new(NAME, 1) };
    // run's scratch files are gone when it returns
    run::finish(run(&r, &args, ours))
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

fn run(r: &Runner, args: &[OsString], ours: bool) -> Res<()> {
    let real = match env("PULSAR_SIGN_FILE_REAL") {
        Some(p) => PathBuf::from(p),
        None => {
            let beside = Path::new(&args[0]).parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
            beside.join("sign-file.real")
        }
    };
    if nix::unistd::access(&real, nix::unistd::AccessFlags::X_OK).is_err() {
        return Err(r.fail(1, format_args!("real sign-file not found at {}", real.display())));
    }
    if !ours {
        let e = r.cmd(&real).args(&args[1..]).exec();
        return Err(r.fail(1, format_args!("cannot run {}: {e}", real.display())));
    }
    let (hash, cert, module, dest) = (&args[1], Path::new(&args[3]), Path::new(&args[4]), args.get(5));
    let hash = hash.to_string_lossy();

    if File::open(cert).is_err() {
        return Err(r.fail(1, format_args!("certificate not readable: {}", cert.display())));
    }
    if File::open(module).is_err() {
        return Err(r.fail(1, format_args!("module not readable: {}", module.display())));
    }

    let Some(url) = env("PULSAR_SIGNER_URL") else {
        return Err(r.fail(1, "PULSAR_SIGNER_URL is not set"));
    };
    let timeout = env("PULSAR_SIGNER_TIMEOUT").unwrap_or_else(|| "120".into());
    let token = match (env("PULSAR_SIGNER_TOKEN"), env("PULSAR_SIGNER_TOKEN_FILE")) {
        (Some(t), _) => t,
        (None, Some(f)) => std::fs::read_to_string(&f)
            .map_err(|e| r.fail(1, format_args!("cannot read the signer token from {f}: {e}")))?
            .trim_end_matches('\n')
            .to_string(),
        (None, None) => String::new(),
    };
    if token.is_empty() {
        return Err(r.fail(1, "no signer token (set PULSAR_SIGNER_TOKEN or _FILE)"));
    }

    // Pinned trust, never -k; set but unreadable is a configuration error.
    let ca = env("PULSAR_SIGNER_CA_FILE");
    if let Some(ca) = &ca {
        if File::open(ca).is_err() {
            return Err(r.fail(1, format_args!("PULSAR_SIGNER_CA_FILE is set but unreadable: {ca}")));
        }
    }

    let scratch = || tempfile::NamedTempFile::new().map_err(|e| r.fail(1, format_args!("cannot make a scratch file: {e}")));
    let (sig, err) = (scratch()?, scratch()?);
    let curl_stderr = err.reopen().map_err(|e| r.fail(1, format_args!("cannot open a scratch file: {e}")))?;

    // curl's stderr to its own file; the error page never in the signature
    // (--fail-with-body); the token in a header, through curl's config on
    // stdin.
    let base = url.strip_suffix('/').unwrap_or(&url);
    let module_name = module.file_name().unwrap_or_default().to_string_lossy();
    let mut curl = r.cmd("curl");
    curl.args(["-sS", "--fail-with-body", "-K", "-", "--max-time", &timeout]);
    if let Some(ca) = &ca {
        curl.args(["--cacert", ca]);
    }
    curl.arg("-o").arg(sig.path()).args(["-w", "%{http_code}", "-H"]);
    curl.arg(format!("X-Pulsar-Hash-Algo: {hash}")).arg("-H").arg(format!("X-Pulsar-Module: {module_name}"));
    curl.args(["-H", "Content-Type: application/octet-stream", "--data-binary"]);
    curl.arg(format!("@{}", module.display())).arg(format!("{base}/sign-module")).stderr(curl_stderr);
    let config = format!("header = \"Authorization: Bearer {token}\"\n");
    let (status, http_code) = r.output_given(&mut curl, Some(config.as_bytes()))?;
    let answer = std::fs::read(sig.path()).unwrap_or_default();
    if status != 0 {
        // what curl said, on one line, and the start of what the signer sent
        let said = std::fs::read(err.path()).unwrap_or_default();
        let said: String = String::from_utf8_lossy(&said).replace('\n', " ").chars().take(300).collect();
        let sent = String::from_utf8_lossy(&answer[..answer.len().min(200)]);
        return Err(r.fail(1, format_args!("signer request failed: {said}{sent}")));
    }
    let http_code = String::from_utf8_lossy(&http_code);
    if http_code != "200" {
        return Err(r.fail(1, format_args!("signer returned HTTP {http_code}")));
    }
    // A PKCS#7/CMS signature is DER: it must start with a SEQUENCE tag.
    match answer.first() {
        None => return Err(r.fail(1, "signer returned an empty signature")),
        Some(0x30) => {}
        Some(b) => return Err(r.fail(1, format_args!("signer response is not DER (first byte 0x{b:02x})"))),
    }

    let mut attach = r.cmd(&real);
    attach.arg("-s").arg(sig.path()).arg(&*hash).arg(cert).arg(module).args(dest);
    if r.status(&mut attach)? != 0 {
        return Err(r.fail(1, format_args!("attaching the signature to {} failed", module.display())));
    }

    // The same trailer brp-kmodsign checks.
    let target = dest.map_or(module, Path::new);
    let mut end = Vec::new();
    let read = File::open(target).and_then(|mut f| {
        f.seek(SeekFrom::End(-(TRAILER.len() as i64)))?;
        f.read_to_end(&mut end)
    });
    if read.is_err() || end != TRAILER {
        return Err(r.fail(1, format_args!("no signature trailer on {} after attaching", target.display())));
    }

    r.say(format_args!("signed {module_name} via {base}"));
    Ok(())
}
