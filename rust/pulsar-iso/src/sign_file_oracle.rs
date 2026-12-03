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
//! The commands are the original's: the real sign-file, dirname, cat,
//! mktemp, curl, basename, tr, head, od, tail and rm, so a tool that can't
//! run fails the module where it failed the original (the DER check's
//! head | od | tr among them). The token reaches curl on its stdin
//! (`-K -`), never its command line.

use std::ffi::OsString;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;

use crate::sh::{self, cmd, os, Err2, Exit, In, Out, Sh, R};

fn log(sh: &Sh, msg: &[u8]) -> R<()> {
    sh.err(sh::cat(&[b"sign-file-oracle: ", msg, b"\n"]))
}

fn die(sh: &Sh, msg: &[u8]) -> R<()> {
    log(sh, msg)?;
    Err(Exit::Code(1))
}

pub fn main() -> ! {
    let sh = Sh::new();
    let mut temps: Vec<OsString> = Vec::new();
    let result = run(&sh, &mut temps);
    sh::finish(result, || {
        if temps.is_empty() {
            return Ok(());
        }
        sh::must(&sh, cmd(91, "rm").arg("-f").args(&temps))
    })
}

fn run(sh: &Sh, temps: &mut Vec<OsString>) -> R<()> {
    let real = match sh::var("PULSAR_SIGN_FILE_REAL") {
        Some(r) => r,
        // `REAL="${PULSAR_SIGN_FILE_REAL:-$(dirname "$0")/sign-file.real}"`:
        // the assignment's status is dirname's, under errexit
        None => {
            let mut r = os(sh::assign(sh, cmd(53, "dirname").arg(&sh.argv0), In::Inherit)?);
            r.push("/sign-file.real");
            r
        }
    };
    let realp = PathBuf::from(&real);
    // the original's variables, exported anew where it inherited them
    sh::setv("REAL", &real);
    if !sh::executable(&realp) {
        return die(sh, &sh::cat(&[b"real sign-file not found at ", real.as_bytes()]));
    }

    // Anything that is not the plain <hash> <key> <x509> <module> [dest]
    // form is not ours to intercept.
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    if args.len() < 4 || args[0].as_bytes().starts_with(b"-") {
        // exec "${REAL}" "$@"
        let path = sh::lookup(&real).path().map(|p| p.to_path_buf()).unwrap_or_else(|| realp.clone());
        // bash's exec takes SHLVL down one for what it runs
        let mut c = std::process::Command::new(&path);
        c.arg0(&real).args(&args).env("_", &path);
        sh::child_signals(&mut c);
        if let Some(l) = sh::shlvl_down() {
            c.env("SHLVL", l);
        }
        let e = c.exec();
        let errno = e.raw_os_error().unwrap_or(0);
        sh.bash_err(60, sh::cat(&[real.as_bytes(), b": ", sh::strerror(errno).as_bytes()]));
        return Err(Exit::Code(if errno == libc::ENOENT { 127 } else { 126 }));
    }
    let hash = &args[0];
    let cert = &args[2];
    let module = &args[3];
    let dest = args.get(4).cloned().unwrap_or_default();
    for (name, v) in [("HASH", hash), ("KEY_IGNORED", &args[1]), ("CERT", cert), ("MODULE", module), ("DEST", &dest)] {
        sh::setv(name, v);
    }

    if !sh::readable(&PathBuf::from(cert)) {
        return die(sh, &sh::cat(&[b"certificate not readable: ", cert.as_bytes()]));
    }
    if !sh::readable(&PathBuf::from(module)) {
        return die(sh, &sh::cat(&[b"module not readable: ", module.as_bytes()]));
    }

    let Some(url) = sh::var("PULSAR_SIGNER_URL") else {
        sh.bash_err(69, "PULSAR_SIGNER_URL: PULSAR_SIGNER_URL is not set");
        return Err(Exit::Code(1));
    };
    let timeout = sh::var_or("PULSAR_SIGNER_TIMEOUT", "120");
    sh::setv("URL", &url);
    sh::setv("TIMEOUT", &timeout);

    let mut token = sh::var("PULSAR_SIGNER_TOKEN").map(|t| t.as_bytes().to_vec()).unwrap_or_default();
    sh::setv("TOKEN", os(token.clone()));
    if token.is_empty() {
        if let Some(f) = sh::var("PULSAR_SIGNER_TOKEN_FILE") {
            token = sh::assign(sh, cmd(74, "cat").arg(f), In::Inherit)?;
            sh::setv("TOKEN", os(token.clone()));
        }
    }
    if token.is_empty() {
        return die(sh, b"no signer token (set PULSAR_SIGNER_TOKEN or _FILE)");
    }

    // Pinned trust, never -k; set but unreadable is a configuration error.
    let mut ca_args: Vec<OsString> = Vec::new();
    sh::seta("CA_ARGS");
    if let Some(ca) = sh::var("PULSAR_SIGNER_CA_FILE") {
        if !sh::readable(&PathBuf::from(&ca)) {
            return die(sh, &sh::cat(&[b"PULSAR_SIGNER_CA_FILE is set but unreadable: ", ca.as_bytes()]));
        }
        ca_args = vec!["--cacert".into(), ca];
    }

    // `SIG="$(mktemp)"; ERR="$(mktemp)"`, and only then the trap
    let sig = sh::assign(sh, cmd(90, "mktemp"), In::Inherit)?;
    sh::setv("SIG", os(sig.clone()));
    let err = sh::assign(sh, cmd(90, "mktemp"), In::Inherit)?;
    sh::setv("ERR", os(err.clone()));
    temps.push(os(sig.clone()));
    temps.push(os(err.clone()));

    // curl's stderr to its own file; the error page never in the signature
    // (--fail-with-body); the token in a header, through curl's config on
    // stdin.
    let base = url.as_bytes().strip_suffix(b"/").unwrap_or(url.as_bytes()).to_vec();
    let config = sh::cat(&[b"header = \"Authorization: Bearer ", &token, b"\"\n"]);
    // an argument's `$(basename "${MODULE}")`: its status stops nothing
    let module_name = sh::subst(sh, cmd(112, "basename").arg(module))?;
    let done = sh::run(
        sh,
        // a $(...) names the line it closes on
        cmd(112, "curl")
            .args(["-sS", "--fail-with-body", "-K", "-", "--max-time"])
            .arg(&timeout)
            .args(&ca_args)
            .arg("-o")
            .arg(os(sig.clone()))
            .args(["-w", "%{http_code}", "-H"])
            .arg(os(sh::cat(&[b"X-Pulsar-Hash-Algo: ", hash.as_bytes()])))
            .arg("-H")
            .arg(os(sh::cat(&[b"X-Pulsar-Module: ", &module_name])))
            .args(["-H", "Content-Type: application/octet-stream", "--data-binary"])
            .arg(os(sh::cat(&[b"@", module.as_bytes()])))
            .arg(os(sh::cat(&[&base, b"/sign-module"])))
            .stderr(Err2::File(PathBuf::from(os(err.clone())), false)),
        In::Bytes(config),
        Out::Capture,
    )?;
    sh::setv("http_code", os(done.text()));
    if !done.ok() {
        // $(tr '\n' ' ' < "${ERR}" | head -c 300)$(head -c 200 "${SIG}")
        let e = sh::subst_pipe(
            sh,
            113,
            vec![cmd(113, "tr").args(["\n", " "]), cmd(113, "head").args(["-c", "300"])],
            In::File(PathBuf::from(os(err.clone()))),
        )?;
        let s = sh::subst(sh, cmd(113, "head").args(["-c", "200"]).arg(os(sig.clone())))?;
        return die(sh, &sh::cat(&[b"signer request failed: ", &e, &s]));
    }
    let http_code = done.text();
    if http_code != b"200" {
        return die(sh, &sh::cat(&[b"signer returned HTTP ", &http_code]));
    }
    if !sh::nonempty(&PathBuf::from(os(sig.clone()))) {
        return die(sh, b"signer returned an empty signature");
    }
    // A PKCS#7/CMS signature is DER: it must start with a SEQUENCE tag.
    // first_byte="$(head -c 1 SIG | od -An -tx1 | tr -d ' \n')": under
    // pipefail and errexit, a tool that can't run stops it here
    let first_byte = sh::assign_pipe(
        sh,
        122,
        vec![
            cmd(122, "head").args(["-c", "1"]).arg(os(sig.clone())),
            cmd(122, "od").args(["-An", "-tx1"]),
            cmd(122, "tr").args(["-d", " \n"]),
        ],
        In::Inherit,
    )?;
    sh::setv("first_byte", os(first_byte.clone()));
    if first_byte != b"30" {
        let shown: &[u8] = if first_byte.is_empty() { b"??" } else { &first_byte };
        return die(sh, &sh::cat(&[b"signer response is not DER (first byte 0x", shown, b")"]));
    }

    let mut attach = cmd(126, &real).arg("-s").arg(os(sig.clone())).arg(hash).arg(cert).arg(module);
    if !dest.is_empty() {
        attach = attach.arg(&dest);
    }
    if sh::run0(sh, attach)? != 0 {
        return die(sh, &sh::cat(&[b"attaching the signature to ", module.as_bytes(), b" failed"]));
    }

    // The same trailer brp-kmodsign checks.
    let target = if dest.is_empty() { module.clone() } else { dest };
    sh::setv("target", &target);
    let tail = sh::subst(sh, cmd(132, "tail").args(["-c", "28"]).arg(&target))?;
    if tail != b"~Module signature appended~" {
        return die(sh, &sh::cat(&[b"no signature trailer on ", target.as_bytes(), b" after attaching"]));
    }

    let module_name = sh::subst(sh, cmd(135, "basename").arg(module))?;
    log(sh, &sh::cat(&[b"signed ", &module_name, b" via ", &base]))
}
