//! signer-check -- the NVIDIA build's signing step, run for real, here.
//!
//!   pulsar-gate signer-check [--repo DIR] [--image IMAGE] [--infra DIR] [--after LINE]... [--keep]
//!
//! Containerfile.nvidia's phase 3 builds the NVIDIA modules and has each one
//! signed by halo's signd, which the build reaches with a secret token; phase 5
//! then checks every module against the cert the image ships. Neither can run
//! without a signer, so this stands one up: the infra repo's own signd, built
//! from its source, holding a TEST key made for this run (never one anyone
//! enrols), behind TLS with a test CA, and a token minted the way helios mints
//! one (pb1, module scope, one build id). Then, in a container of the published
//! NVIDIA image, put back to what phase 3 sees in a build (the shipped kmod
//! removed, its modules gone, the akmods hook off), phase 3 and phase 5 run
//! verbatim through run-step, with the test cert where the image ships its
//! MOK, this checkout's sign-file-oracle (rust/pulsar-iso) where the image
//! this commit builds would ship it, and the step's secrets handed over as the
//! build hands them.
//!
//! It passes when all of this holds:
//!   - phase 3 and phase 5 pass: every module built, signed, and its signature
//!   the test key's;
//!   - signd signed one module per request it logged, as many as phase 5 found;
//!   - the token never appeared on a command line in the build container
//!   (a watcher reads every process's argv while the step runs);
//!   - with the image's real MOK.der put back, phase 5 FAILS ("neither"): the
//!   check compares against the cert, not against itself;
//!   - a token signd didn't mint gets nothing: phase 3 fails at /cert and
//!   signd logs the refusal.
//!
//! What stays unproven here: halo's real key and its token minting, which only
//! the nightly exercises.
//!
//! signd's log decides the verdict: a line of it that isn't a JSON object,
//! or whose status or event is of the wrong type, is an error.

use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha256};

use crate::containerfile as cfile;
use crate::{proc, Fail, R};

const NAME: &str = "signer-check";

const PUBLISHED: &str = "ghcr.io/arclight-digital/pulsar-nvidia";
const GO: &str = "docker.io/library/golang:1.24";
const PORT: u16 = 8443;

fn cache() -> String {
    crate::join(&crate::boot_check::cache_root(), "pulsar/signer-check")
}

fn say(msg: &str) {
    crate::boot_check::say(msg);
}

fn os_err(e: std::io::Error, p: &str) -> Fail {
    crate::io_fail(NAME, p, &e)
}

fn hex(d: &[u8]) -> String {
    d.iter().map(|b| format!("{b:02x}")).collect()
}

/// the token spawn-builder.sh's signer_token_for makes: HMAC-SHA256 of
/// "pb1|scope|build|expiry" under the key, in hex, after the fields
pub fn mint(key: &str, build: &str, expiry: i64, scope: &str) -> R<String> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key.as_bytes())
        .map_err(|e| Fail::Msg(format!("{NAME}: the token's key can't be used: {e}")))?;
    mac.update(format!("pb1|{scope}|{build}|{expiry}").as_bytes());
    Ok(format!("pb1.{scope}.{build}.{expiry}.{}", hex(&mac.finalize().into_bytes())))
}

/// signd built from the infra checkout's source, cached by that source
fn signd_binary(src: &str) -> R<String> {
    let mut h = Sha256::new();
    let mut names: Vec<String> = std::fs::read_dir(src)
        .map_err(|e| os_err(e, src))?
        .filter_map(|d| d.ok())
        .map(|d| d.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    for f in names {
        if f.ends_with(".go") || f == "go.mod" {
            let p = crate::join(src, &f);
            let b = std::fs::read(&p).map_err(|e| os_err(e, &p))?;
            h.update(f.as_bytes());
            h.update(b"\0");
            h.update(&b);
        }
    }
    let cache = cache();
    let path = crate::join(&cache, &format!("signd-{}", &hex(&h.finalize())[..16]));
    if std::fs::metadata(&path).is_ok() {
        return Ok(path);
    }
    std::fs::create_dir_all(&cache).map_err(|e| os_err(e, &cache))?;
    say(&format!("building signd from {src}"));
    let tmp = proc::mkdtemp(NAME, "tmp", &cache)?;
    let r = (|| -> R<()> {
        proc::run(
            NAME,
            &[
                "podman",
                "run",
                "--rm",
                "--security-opt",
                "label=disable",
                "-v",
                &format!("{src}:/src:ro"),
                "-v",
                &format!("{tmp}:/out"),
                "-w",
                "/src",
                "-e",
                "CGO_ENABLED=0",
                "-e",
                "GOCACHE=/tmp/gocache",
                "-e",
                "GOFLAGS=-buildvcs=false",
                GO,
                "go",
                "build",
                "-o",
                "/out/signd",
                ".",
            ],
            proc::Sink::Inherit,
        )?;
        let built = crate::join(&tmp, "signd");
        std::fs::rename(&built, &path).map_err(|e| os_err(e, &built))
    })();
    let _ = std::fs::remove_dir_all(&tmp);
    r.map(|_| path)
}

/// a test CA, a TLS cert for 127.0.0.1, a module key and cert, a master token
fn make_credentials(d: &str) -> R<String> {
    let ssl = |a: &[&str]| -> R<()> {
        let mut argv = vec!["openssl"];
        argv.extend_from_slice(a);
        let mut c = proc::command(&argv);
        c.stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        let code = proc::output(NAME, &mut c, None)?.code;
        if code != 0 {
            return Err(proc::failed(NAME, &argv, code));
        }
        Ok(())
    };
    let p = |n: &str| crate::join(d, n);
    ssl(&["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1", "-keyout", &p("ca.key"), "-out", &p("ca.pem"), "-subj", "/CN=signer-check test CA"])?;
    ssl(&["req", "-new", "-newkey", "rsa:2048", "-nodes", "-keyout", &p("tls.key"), "-out", &p("tls.csr"), "-subj", "/CN=127.0.0.1"])?;
    std::fs::write(p("tls.ext"), "subjectAltName=IP:127.0.0.1\n").map_err(|e| os_err(e, &p("tls.ext")))?;
    ssl(&[
        "x509", "-req", "-in", &p("tls.csr"), "-CA", &p("ca.pem"), "-CAkey", &p("ca.key"), "-CAcreateserial", "-days", "1",
        "-extfile", &p("tls.ext"), "-out", &p("tls.pem"),
    ])?;
    // the same shape as the real module key (RSA 4096, code signing)
    ssl(&[
        "req",
        "-x509",
        "-newkey",
        "rsa:4096",
        "-nodes",
        "-days",
        "1",
        "-keyout",
        &p("module.key"),
        "-outform",
        "DER",
        "-out",
        &p("module.der"),
        "-subj",
        "/O=signer-check/CN=TEST module key, made for one check, never enrol",
        "-addext",
        "basicConstraints=critical,CA:FALSE",
        "-addext",
        "keyUsage=digitalSignature",
        "-addext",
        "extendedKeyUsage=codeSigning",
        "-addext",
        "subjectKeyIdentifier=hash",
    ])?;
    let master = proc::token_hex(NAME, 32)?;
    std::fs::write(p("master"), format!("{master}\n")).map_err(|e| os_err(e, &p("master")))?;
    for n in ["ca.key", "tls.key", "module.key", "master"] {
        chmod(&p(n), 0o400)?;
    }
    Ok(master)
}

fn chmod(p: &str, mode: u32) -> R<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).map_err(|e| os_err(e, p))
}

/// One line of signd's audit log, as far as it is used. status and event
/// decide the verdict, so they are typed; detail and name are only shown.
#[derive(serde::Deserialize, Clone, Debug)]
pub struct AuditLine {
    #[serde(default)]
    pub event: Option<String>,
    #[serde(default)]
    pub status: Option<i64>,
    #[serde(default)]
    pub detail: Option<serde_json::Value>,
    #[serde(default)]
    pub name: Option<serde_json::Value>,
}

/// signd's audit log read: every line a JSON object with a status that is a
/// whole number and an event that is a string, where it has them. A line
/// that isn't is an error.
pub fn read_audit(text: &str) -> R<Vec<AuditLine>> {
    let mut out = Vec::new();
    for (i, l) in text.lines().enumerate() {
        if l.trim().is_empty() {
            continue;
        }
        let bad = |why: String| Fail::Msg(format!("{NAME}: signd's audit log, line {}: {why}", i + 1));
        let v: serde_json::Value = serde_json::from_str(l).map_err(|e| bad(e.to_string()))?;
        if !v.is_object() {
            return Err(bad("not a JSON object".into()));
        }
        out.push(serde_json::from_value(v).map_err(|e| bad(e.to_string()))?);
    }
    Ok(out)
}

fn audit(work: &str) -> R<Vec<AuditLine>> {
    let path = crate::join(work, "state/audit.jsonl");
    match std::fs::read(&path) {
        Ok(b) => read_audit(&String::from_utf8_lossy(&b)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(os_err(e, &path)),
    }
}

/// A value of the log for a message: a string as it is, anything else as
/// JSON, "unknown" when it isn't there.
fn shown(v: Option<&serde_json::Value>) -> String {
    match v {
        None | Some(serde_json::Value::Null) => "unknown".into(),
        Some(serde_json::Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    }
}

/// The NVIDIA build's signing step, run for real, here.
#[derive(clap::Parser, Debug)]
#[command(name = "signer-check")]
pub struct Args {
    /// the checkout (default: this one)
    #[arg(long)]
    pub repo: Option<String>,
    /// the NVIDIA image to run in (default: the published one, by digest)
    #[arg(long)]
    pub image: Option<String>,
    /// the infra checkout signd is built from (default: beside the repo)
    #[arg(long)]
    pub infra: Option<String>,
    /// an earlier step of Containerfile.nvidia to run before the signing step
    #[arg(long, value_name = "LINE")]
    pub after: Vec<usize>,
    /// leave the work folder
    #[arg(long)]
    pub keep: bool,
}

// The state phase 3 sees in a build, and the argv watcher.
pub const PREP: &str = r#"
renice -n 19 -p "$PPID" >/dev/null 2>&1 || true
ionice -c 3 -p "$PPID" >/dev/null 2>&1 || true
KV=$(rpm -q --qf '%{VERSION}-%{RELEASE}.%{ARCH}' kernel-core)
kmods=$(rpm -qa 'kmod-nvidia-open*')
[ -n "$kmods" ] && rpm -e --nodeps --noscripts $kmods
D="/lib/modules/${KV}/extra/nvidia-open"
if [ -d "$D" ] && [ -n "$(find "$D" -name '*.ko*')" ]; then
  echo "signer-check: shipped modules still in $D after removing the kmod" >&2; exit 1
fi
chmod -x /usr/sbin/akmods-ostree-post
# the published image's /tmp is 0755 (a tmpfs covers it at boot); the build's
# is the base's 1777, which akmodsbuild, running as akmods, needs
chmod 1777 /tmp
echo "signer-check: akmod source $(ls /usr/src/akmods/*.src.rpm)" >&2
cp /etc/pki/pulsar/MOK.der /tmp/MOK.shipped.der
cp /signer-check/module.der /etc/pki/pulsar/MOK.der
tok=$(cat /run/secrets/signer_token)
: > /tmp/argv-hits
( while :; do
    for f in /proc/[0-9]*/cmdline; do
      a=$( { tr '\0' ' ' < "$f"; } 2>/dev/null ) || continue
      case "$a" in *"$tok"*) echo "${a%%"$tok"*}<token>" >> /tmp/argv-hits ;; esac
    done
  done ) &
"#;

pub const CHECK: &str = r#"
if [ -s /tmp/argv-hits ]; then
  echo "signer-check: the token was on a command line:" >&2; sort -u /tmp/argv-hits | cut -c1-200 >&2; exit 3
fi
KV=$(rpm -q --qf '%{VERSION}-%{RELEASE}.%{ARCH}' kernel-core)
echo "signer-check: modules $(find "/lib/modules/${KV}/extra/nvidia-open" -name '*.ko.xz' | wc -l)" >&2
cp /tmp/MOK.shipped.der /etc/pki/pulsar/MOK.der
if /bin/sh /signer-check/verify.sh > /tmp/control 2>&1; then
  echo "signer-check: phase 5 passed against the shipped MOK.der too: it checks nothing" >&2; exit 4
fi
grep -q "neither" /tmp/control || { echo "signer-check: phase 5 failed for another reason:" >&2; cat /tmp/control >&2; exit 4; }
echo "signer-check: against the shipped MOK.der, phase 5 refuses: $(grep -m1 FATAL /tmp/control)" >&2
"#;

/// The last n characters.
fn last(s: &str, n: usize) -> &str {
    match s.char_indices().rev().nth(n.saturating_sub(1)) {
        Some((i, _)) if n > 0 => &s[i..],
        _ => s,
    }
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

pub fn main(argv: &[String]) -> R<i32> {
    let a: Args = crate::parse(NAME, argv);
    proc::catch(libc::SIGINT);
    let repo = crate::repo_dir(NAME, a.repo.as_deref())?;
    let infra = crate::infra_dir(a.infra.as_deref().filter(|s| !s.is_empty()));
    let src = crate::join(&infra, "services/halo/signd");
    if !std::path::Path::new(&crate::join(&src, "main.go")).is_file() {
        return Err(Fail::Msg(format!("signer-check: no signd source under {src}; pass the infra checkout with --infra")));
    }
    let image = match a.image.as_deref().filter(|s| !s.is_empty()) {
        Some(i) => i.to_string(),
        None => {
            let digest = proc::capture(
                NAME,
                &["skopeo", "inspect", "--no-tags", "--format", "{{.Digest}}", &format!("docker://{PUBLISHED}:latest")],
            )?;
            let digest = digest.trim();
            if !digest.starts_with("sha256:") {
                return Err(Fail::Msg(format!("{NAME}: skopeo gave no digest for {PUBLISHED}:latest: {}", digest.escape_debug())));
            }
            format!("{PUBLISHED}@{digest}")
        }
    };

    let cf = crate::join(&repo, "Containerfile.nvidia");
    let ins = cfile::instructions(&cf)?;
    let secret_steps: Vec<usize> =
        ins.iter().filter(|(_, t)| t.starts_with("RUN") && t.contains("id=signer_token")).map(|(ln, _)| *ln).collect();
    let verify: Vec<usize> =
        ins.iter().filter(|(_, t)| t.starts_with("RUN") && t.contains("modinfo -F sig_key")).map(|(ln, _)| *ln).collect();
    if secret_steps.len() != 1 || verify.len() != 1 {
        return Err(Fail::Msg(format!(
            "signer-check: expected one signing step and one verify step in {cf}, found {secret_steps:?} and {verify:?}"
        )));
    }
    let (sign_ln, verify_ln) = (secret_steps[0], verify[0]);
    let verify_text = ins.iter().find(|(ln, _)| *ln == verify_ln).map(|(_, t)| t.clone()).unwrap_or_default();
    let verify_body = cfile::split_flags(verify_text.get(3..).unwrap_or_default())?.1;

    // Phase 3 installs the image's /usr/libexec/pulsar/sign-file-oracle, which
    // in a build is this commit's (the vanilla image it is built FROM ships
    // it); the published image's is an older commit's, or none.
    let programs = match std::env::var("PULSAR_RUST_BIN").ok().filter(|s| !s.is_empty()) {
        Some(p) => p,
        None => proc::capture(NAME, &[crate::join(&repo, "scripts/release-programs")])?.trim().to_string(),
    };
    let oracle = crate::join(&programs, "sign-file-oracle");
    if !proc::executable(&oracle) {
        return Err(Fail::Msg(format!("signer-check: no sign-file-oracle in {programs}")));
    }

    let scratch = std::env::var("PULSAR_SCRATCH").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/var/tmp".into());
    let work = proc::mkdtemp(NAME, "pulsar-signer-check.", &scratch)?;
    let pod = format!("pulsar-signer-check-{}", std::process::id());
    let mut keep = a.keep;
    let mut rc = 1;
    let r = run(&a, &repo, &src, &image, &oracle, sign_ln, verify_ln, &verify_body, &work, &pod, &mut keep, &mut rc);
    proc::quiet(&["podman", "pod", "rm", "-f", &pod]);
    if keep || rc != 0 {
        crate::say_out(&format!("kept {work}"));
    } else {
        let _ = std::fs::remove_dir_all(&work);
    }
    r
}

#[allow(clippy::too_many_arguments)]
fn run(
    a: &Args,
    repo: &str,
    src: &str,
    image: &str,
    oracle: &str,
    sign_ln: usize,
    verify_ln: usize,
    verify_body: &str,
    work: &str,
    pod: &str,
    keep: &mut bool,
    rc: &mut i32,
) -> R<i32> {
    let binary = signd_binary(src)?;
    let creds = crate::join(work, "creds");
    std::fs::create_dir_all(&creds).map_err(|e| os_err(e, &creds))?;
    let state = crate::join(work, "state");
    std::fs::create_dir(&state).map_err(|e| os_err(e, &state))?;
    let master = make_credentials(&creds)?;
    let build = format!("pulsar-signer-check-{}", std::process::id());
    let token = crate::join(work, "token");
    std::fs::write(&token, mint(&master, &build, now() + 3 * 3600, "module")?).map_err(|e| os_err(e, &token))?;
    let bad = crate::join(work, "bad-token");
    std::fs::write(&bad, mint(&proc::token_hex(NAME, 32)?, &build, now() + 3600, "module")?).map_err(|e| os_err(e, &bad))?;
    for t in [&token, &bad] {
        chmod(t, 0o400)?;
    }
    let vpath = crate::join(work, "verify.sh");
    std::fs::write(&vpath, format!("{verify_body}\n")).map_err(|e| os_err(e, &vpath))?;

    say(&format!("signd with a test key and CA, in a pod, from {}", image.chars().take(70).collect::<String>()));
    proc::run(NAME, &["podman", "pod", "create", "--name", pod], proc::Sink::Null)?;
    let signd = format!("{pod}-signd");
    proc::run(
        NAME,
        &[
            "podman",
            "run",
            "-d",
            "--pod",
            pod,
            "--name",
            &signd,
            "--security-opt",
            "label=disable",
            "-v",
            &format!("{binary}:/usr/local/bin/signd:ro"),
            "-v",
            &format!("{creds}:/creds:ro"),
            "-v",
            &format!("{state}:/state"),
            "-e",
            "SIGND_TOKEN_FILE=/creds/master",
            "-e",
            "SIGND_KEY=/creds/module.key",
            "-e",
            "SIGND_CERT=/creds/module.der",
            "-e",
            "SIGND_TLS_CERT=/creds/tls.pem",
            "-e",
            "SIGND_TLS_KEY=/creds/tls.key",
            "-e",
            "SIGND_AUDIT=/state/audit.jsonl",
            "-e",
            "SIGND_REVOCATIONS=/state/revoked",
            "-e",
            "SIGND_BIND=127.0.0.1",
            "-e",
            &format!("SIGND_PORT={PORT}"),
            image,
            "sh",
            "-c",
            "SIGND_SIGN_FILE=$(ls /usr/src/kernels/*/scripts/sign-file | head -1) exec signd",
        ],
        proc::Sink::Null,
    )?;
    let mut up = false;
    for _ in 0..30 {
        let o = proc::capture_any(NAME, &[
            "podman",
            "exec",
            &signd,
            "curl",
            "-fsS",
            "--cacert",
            "/creds/ca.pem",
            &format!("https://127.0.0.1:{PORT}/healthz"),
        ])?;
        if o.code == 0 {
            up = true;
            break;
        }
        proc::sleep(1.0)?;
    }
    if !up {
        crate::say_out(proc::capture(NAME, &["podman", "logs", &signd])?.trim());
        return Err(Fail::Msg("signer-check: signd did not come up".into()));
    }

    let url = format!("https://127.0.0.1:{PORT}");
    let step = |ln: usize| -> Vec<String> {
        vec![
            crate::me(),
            "run-step".into(),
            "Containerfile.nvidia".into(),
            ln.to_string(),
            "--repo".into(),
            repo.into(),
            "--image".into(),
            image.into(),
            "--pod".into(),
            pod.into(),
            "--build-arg".into(),
            format!("PULSAR_SIGNER_URL={url}"),
            "--secret".into(),
            format!("signer_ca={}", crate::join(&creds, "ca.pem")),
            "--volume".into(),
            format!("{creds}/module.der:/signer-check/module.der:ro"),
            "--volume".into(),
            format!("{oracle}:/usr/libexec/pulsar/sign-file-oracle:ro"),
            "--volume".into(),
            format!("{work}/verify.sh:/signer-check/verify.sh:ro"),
        ]
    };

    // 1. a token signd didn't mint: refused at /cert, before any compiling
    say("control: a token signd didn't mint");
    let n0 = audit(work)?.len();
    let mut argv = step(sign_ln);
    argv.push("--secret".into());
    argv.push(format!("signer_token={bad}"));
    let r = proc::capture_any(NAME, &argv)?;
    let refused: Vec<AuditLine> = audit(work)?.into_iter().skip(n0).filter(|l| l.status == Some(401)).collect();
    if r.code == 0 || refused.is_empty() {
        crate::say_out(&format!("{} {}", last(&r.stdout, 2000), last(&r.stderr, 2000)));
        say(&format!(
            "FAILED: an unminted token was not refused (exit {}, {} refusals logged)",
            r.code,
            refused.len()
        ));
        return Ok(1);
    }
    let f = &refused[0];
    say(&format!(
        "refused: phase 3 exit {}, signd logged {} 401 ({})",
        r.code,
        f.event.as_deref().unwrap_or("unknown"),
        shown(f.detail.as_ref())
    ));

    // 2. the real run: phase 3 then phase 5, in the state phase 3 sees in a build
    say(&format!("phase 3 (line {sign_ln}) then phase 5 (line {verify_ln}), at idle priority"));
    let n0 = audit(work)?.len();
    let mut after = a.after.clone();
    after.sort();
    after.dedup();
    let mut argv = step(verify_ln);
    for ln in after.into_iter().filter(|&l| l < sign_ln) {
        argv.push("--after".into());
        argv.push(ln.to_string());
    }
    argv.extend([
        "--after".into(),
        sign_ln.to_string(),
        "--secret".into(),
        format!("signer_token={token}"),
        "--prep".into(),
        PREP.into(),
        "--check".into(),
        CHECK.into(),
    ]);
    let r = proc::capture_any(NAME, &argv)?;
    let log = format!("{}{}", r.stdout, r.stderr);
    let lpath = crate::join(work, "step.log");
    std::fs::write(&lpath, &log).map_err(|e| os_err(e, &lpath))?;
    let picked: Vec<&str> = log
        .lines()
        .filter(|l| {
            l.starts_with("signer-check:")
                || l.starts_with("sign-file-oracle:")
                || l.starts_with("run-step:")
                || l.contains("shipped MOK.der")
                || l.contains("FATAL")
        })
        .collect();
    crate::say_out(&picked[picked.len().saturating_sub(40)..].join("\n"));
    let signed: Vec<AuditLine> = audit(work)?
        .into_iter()
        .skip(n0)
        .filter(|l| l.event.as_deref() == Some("sign-module") && l.status == Some(200))
        .collect();
    // the count the check script printed: a line that names no number is an
    // error, never a count of its own
    let mut modules: usize = 0;
    if let Some(l) = log.lines().find(|l| l.starts_with("signer-check: modules ")) {
        modules = l
            .split_whitespace()
            .next_back()
            .and_then(|w| w.parse().ok())
            .ok_or_else(|| Fail::Msg(format!("{NAME}: the step's log gives no module count: {}", l.escape_debug())))?;
    }
    if r.code != 0 {
        crate::say_out(last(&log, 3000));
        say(&format!("FAILED: exit {} (step log: {work}/step.log)", r.code));
        *keep = true;
        return Ok(1);
    }
    if modules == 0 || signed.len() < modules {
        say(&format!("FAILED: {modules} modules, {} signed by signd", signed.len()));
        *keep = true;
        return Ok(1);
    }
    // the names signd logged, each once, sorted
    let names: std::collections::BTreeSet<String> = signed.iter().map(|l| shown(l.name.as_ref())).collect();
    say(&format!(
        "passed: {modules} modules built and signed by the test key through signd ({} signatures logged for {}); the token was on no command line; the shipped MOK.der is refused",
        signed.len(),
        names.into_iter().collect::<Vec<_>>().join(", ")
    ));
    *rc = 0;
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The tokens the hand-written HMAC this replaced minted for the same
    /// inputs (the first two also checked with `openssl dgst -sha256
    /// -hmac`): a key of the hash's block size, as the real master is (64
    /// hex characters), longer ones, which HMAC hashes first, short ones.
    #[test]
    fn mint_as_helios_does() {
        let k64 = "0123456789abcdef".repeat(4);
        let k65 = "k".repeat(65);
        let k200 = "Z9".repeat(100);
        for (k, b, e, s, want) in [
            (
                k64.as_str(),
                "pulsar-signer-check-4242",
                1796515200i64,
                "module",
                "pb1.module.pulsar-signer-check-4242.1796515200.f838a5f7557f9057d5e7ac00d419993717cf3355a14b43ae31c65edc5a04fab6",
            ),
            (
                k65.as_str(),
                "nightly-20261205",
                1796515201,
                "blob",
                "pb1.blob.nightly-20261205.1796515201.f3283685dfcc3251f38f2c83662a24aac5f6c67abc9c96af7b40e0104003d440",
            ),
            (k200.as_str(), "b", 0, "module", "pb1.module.b.0.ea84a009a8b50c76d16dbe62506fb43e78d192b1f44526ea20d59a9c2fd4fd32"),
            ("k", "b", 5, "module", "pb1.module.b.5.30d5c368819ab98d6bc5c5e3be52e2aece3afd407e58a78a01d4ee2cebd02162"),
            ("", "", -1, "", "pb1...-1.d7f62280b4a74ef9701ad924c62a9608294c01f2e9a24e110440f3b9796990ef"),
        ] {
            assert_eq!(mint(k, b, e, s).ok().as_deref(), Some(want));
        }
    }
}
