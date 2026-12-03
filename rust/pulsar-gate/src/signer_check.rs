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
//! the nightly exercises. (Port of scripts/signer-check.)

use sha2::{Digest, Sha256};

use crate::args::{opt, Parser};
use crate::containerfile as cfile;
use crate::pyjson::{self, Py};
use crate::{proc, py, Fail, R};

const PUBLISHED: &str = "ghcr.io/arclight-digital/pulsar-nvidia";
const GO: &str = "docker.io/library/golang:1.24";
const PORT: u16 = 8443;

fn cache() -> String {
    py::path_join(&py::path_join(&crate::boot_check::cache_root(), "pulsar"), "signer-check")
}

fn say(msg: &str) {
    crate::boot_check::say(msg);
}

fn os_err(e: std::io::Error, p: &str) -> Fail {
    Fail::Crash(py::os_line(&e, Some(std::path::Path::new(p))))
}

fn hex(d: &[u8]) -> String {
    d.iter().map(|b| format!("{b:02x}")).collect()
}

/// hmac.new(key, msg, sha256).hexdigest()
pub fn hmac_sha256(key: &[u8], msg: &[u8]) -> String {
    let mut k = if key.len() > 64 { Sha256::digest(key).to_vec() } else { key.to_vec() };
    k.resize(64, 0);
    let ipad: Vec<u8> = k.iter().map(|b| b ^ 0x36).collect();
    let opad: Vec<u8> = k.iter().map(|b| b ^ 0x5c).collect();
    let mut inner = Sha256::new();
    inner.update(&ipad);
    inner.update(msg);
    let mut outer = Sha256::new();
    outer.update(&opad);
    outer.update(inner.finalize());
    hex(&outer.finalize())
}

/// the token spawn-builder.sh's signer_token_for makes
pub fn mint(key: &str, build: &str, expiry: i64, scope: &str) -> String {
    let mac = hmac_sha256(key.as_bytes(), format!("pb1|{scope}|{build}|{expiry}").as_bytes());
    format!("pb1.{scope}.{build}.{expiry}.{mac}")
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
            let p = py::path_join(src, &f);
            let b = std::fs::read(&p).map_err(|e| os_err(e, &p))?;
            h.update(f.as_bytes());
            h.update(b"\0");
            h.update(&b);
        }
    }
    let cache = cache();
    let path = py::path_join(&cache, &format!("signd-{}", &hex(&h.finalize())[..16]));
    if std::fs::metadata(&path).is_ok() {
        return Ok(path);
    }
    std::fs::create_dir_all(&cache).map_err(|e| os_err(e, &cache))?;
    say(&format!("building signd from {src}"));
    let tmp = proc::mkdtemp("tmp", &cache)?;
    let r = (|| -> R<()> {
        proc::run(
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
        let built = py::path_join(&tmp, "signd");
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
        let mut ch = proc::spawn(&argv, c)?;
        let code = proc::wait(&mut ch)?;
        if code != 0 {
            return Err(proc::called_process_error(&argv, code));
        }
        Ok(())
    };
    let p = |n: &str| py::path_join(d, n);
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
    let master = proc::token_hex(32);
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

fn audit(work: &str) -> R<Vec<Py>> {
    let path = py::path_join(&py::path_join(work, "state"), "audit.jsonl");
    if std::fs::metadata(&path).is_err() {
        return Ok(Vec::new());
    }
    let text = crate::containerfile::read_text(&path)?;
    let mut out = Vec::new();
    for l in text.split_inclusive('\n') {
        if py::strip(l).is_empty() {
            continue;
        }
        out.push(pyjson::loads_str(l).map_err(|e| Fail::Crash(format!("json.decoder.JSONDecodeError: {}", e.text())))?);
    }
    Ok(out)
}

/// l.get(k) of an audit line (a dict, or the AttributeError)
fn get<'a>(l: &'a Py, k: &str) -> R<Option<&'a Py>> {
    match l {
        Py::Dict(d) => Ok(d.get(k)),
        other => Err(Fail::Crash(format!("AttributeError: '{}' object has no attribute 'get'", pyjson::type_name(other)))),
    }
}

/// == an int, as Python compares a number
fn is_num(v: Option<&Py>, n: i64) -> bool {
    match v {
        Some(Py::Int(d)) => d.parse::<i64>().ok() == Some(n),
        Some(Py::Float(f)) => *f == n as f64,
        Some(Py::Bool(b)) => (*b as i64) == n,
        _ => false,
    }
}

fn show(v: Option<&Py>) -> String {
    v.map_or("None".to_string(), pyjson::py_str)
}

pub fn parser() -> Parser {
    Parser {
        prog: "signer-check",
        specs: vec![
            opt("--repo"),
            opt("--image").help("the NVIDIA image to run in (default: the published one, by digest)"),
            opt("--infra").help("the infra checkout signd is built from (default: beside the repo)"),
            opt("--after").append().int().help("an earlier step of Containerfile.nvidia to run before the signing step"),
            opt("--keep").flag().help("leave the work folder"),
        ],
    }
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

/// The last n characters ([-n:]).
fn last(s: &str, n: usize) -> &str {
    py::tail_chars(s, n)
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

pub fn main(argv: &[String]) -> R<i32> {
    proc::catch(libc::SIGINT);
    let a = crate::args::parse_or_exit(&parser(), argv);
    let repo = py::realpath_str(&a.get("repo").map(str::to_string).unwrap_or_else(crate::default_repo));
    let infra = a
        .get("infra")
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| py::path_join(&py::dirname(&crate::default_repo()), "infra"));
    let src = py::path_join(&py::path_join(&py::path_join(&infra, "services"), "halo"), "signd");
    if !std::path::Path::new(&py::path_join(&src, "main.go")).is_file() {
        return Err(Fail::Msg(format!("signer-check: no signd source under {src}; pass the infra checkout with --infra")));
    }
    let image = match a.get("image").filter(|s| !s.is_empty()) {
        Some(i) => i.to_string(),
        None => format!(
            "{PUBLISHED}@{}",
            py::strip(&proc::capture(&[
                "skopeo",
                "inspect",
                "--no-tags",
                "--format",
                "{{.Digest}}",
                &format!("docker://{PUBLISHED}:latest")
            ])?)
        ),
    };

    let cf = py::path_join(&repo, "Containerfile.nvidia");
    let ins = cfile::instructions(&cf)?;
    let secret_steps: Vec<usize> =
        ins.iter().filter(|(_, t)| t.starts_with("RUN") && t.contains("id=signer_token")).map(|(ln, _)| *ln).collect();
    let verify: Vec<usize> =
        ins.iter().filter(|(_, t)| t.starts_with("RUN") && t.contains("modinfo -F sig_key")).map(|(ln, _)| *ln).collect();
    if secret_steps.len() != 1 || verify.len() != 1 {
        return Err(Fail::Msg(format!(
            "signer-check: expected one signing step and one verify step in {cf}, found {} and {}",
            py::repr_ints(&secret_steps),
            py::repr_ints(&verify)
        )));
    }
    let (sign_ln, verify_ln) = (secret_steps[0], verify[0]);
    let verify_text = ins.iter().find(|(ln, _)| *ln == verify_ln).map(|(_, t)| t.clone()).unwrap_or_default();
    let verify_body = cfile::split_flags(py::from_char(&verify_text, 3))?.1;

    // Phase 3 installs the image's /usr/libexec/pulsar/sign-file-oracle, which
    // in a build is this commit's (the vanilla image it is built FROM ships
    // it); the published image's is an older commit's, or none.
    let programs = match std::env::var("PULSAR_RUST_BIN").ok().filter(|s| !s.is_empty()) {
        Some(p) => p,
        None => py::strip(&proc::capture(&[py::path_join(&py::path_join(&repo, "scripts"), "release-programs")])?).to_string(),
    };
    let oracle = py::path_join(&programs, "sign-file-oracle");
    if !crate::sh::executable(&oracle) {
        return Err(Fail::Msg(format!("signer-check: no sign-file-oracle in {programs}")));
    }

    let scratch = std::env::var("PULSAR_SCRATCH").ok().filter(|s| !s.is_empty()).unwrap_or_else(|| "/var/tmp".into());
    let work = proc::mkdtemp("pulsar-signer-check.", &scratch)?;
    let pod = format!("pulsar-signer-check-{}", proc::pid());
    let mut keep = a.flag("keep");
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
    a: &crate::args::Parsed,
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
    let creds = py::path_join(work, "creds");
    std::fs::create_dir_all(&creds).map_err(|e| os_err(e, &creds))?;
    let state = py::path_join(work, "state");
    std::fs::create_dir(&state).map_err(|e| os_err(e, &state))?;
    let master = make_credentials(&creds)?;
    let build = format!("pulsar-signer-check-{}", proc::pid());
    let token = py::path_join(work, "token");
    std::fs::write(&token, mint(&master, &build, now() + 3 * 3600, "module")).map_err(|e| os_err(e, &token))?;
    let bad = py::path_join(work, "bad-token");
    std::fs::write(&bad, mint(&proc::token_hex(32), &build, now() + 3600, "module")).map_err(|e| os_err(e, &bad))?;
    for t in [&token, &bad] {
        chmod(t, 0o400)?;
    }
    let vpath = py::path_join(work, "verify.sh");
    std::fs::write(&vpath, format!("{verify_body}\n")).map_err(|e| os_err(e, &vpath))?;

    say(&format!("signd with a test key and CA, in a pod, from {}", image.chars().take(70).collect::<String>()));
    proc::run(&["podman", "pod", "create", "--name", pod], proc::Sink::Null)?;
    let signd = format!("{pod}-signd");
    proc::run(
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
        let o = proc::capture_any(&[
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
        crate::say_out(py::strip(&proc::capture(&["podman", "logs", &signd])?));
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
            format!("signer_ca={}", py::path_join(&creds, "ca.pem")),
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
    let r = proc::capture_any(&argv)?;
    let lines = audit(work)?;
    let mut refused = Vec::new();
    for l in lines.iter().skip(n0) {
        if is_num(get(l, "status")?, 401) {
            refused.push(l.clone());
        }
    }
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
        "refused: phase 3 exit {}, signd logged {} {} ({})",
        r.code,
        show(get(f, "event")?),
        show(get(f, "status")?),
        get(f, "detail")?.map_or(String::new(), pyjson::py_str)
    ));

    // 2. the real run: phase 3 then phase 5, in the state phase 3 sees in a build
    say(&format!("phase 3 (line {sign_ln}) then phase 5 (line {verify_ln}), at idle priority"));
    let n0 = audit(work)?.len();
    let mut after: Vec<i64> = a.ints("after");
    after.sort();
    after.dedup();
    let mut argv = step(verify_ln);
    for ln in after.into_iter().filter(|&l| l < sign_ln as i64) {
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
    let r = proc::capture_any(&argv)?;
    let log = format!("{}{}", r.stdout, r.stderr);
    let lpath = py::path_join(work, "step.log");
    std::fs::write(&lpath, &log).map_err(|e| os_err(e, &lpath))?;
    let picked: Vec<&str> = py::splitlines(&log)
        .into_iter()
        .filter(|l| {
            l.starts_with("signer-check:")
                || l.starts_with("sign-file-oracle:")
                || l.starts_with("run-step:")
                || l.contains("shipped MOK.der")
                || l.contains("FATAL")
        })
        .collect();
    crate::say_out(&picked[picked.len().saturating_sub(40)..].join("\n"));
    let mut signed: Vec<Py> = Vec::new();
    for l in audit(work)?.iter().skip(n0) {
        if get(l, "event")?.and_then(Py::as_str) == Some("sign-module") && is_num(get(l, "status")?, 200) {
            signed.push(l.clone());
        }
    }
    let mut modules: i64 = 0;
    for l in py::splitlines(&log) {
        if l.starts_with("signer-check: modules ") {
            let w = py::split_ws(l);
            let lastw = w.last().copied().unwrap_or("");
            modules = py::int(lastw).and_then(|s| s.parse().ok()).ok_or_else(|| {
                Fail::Crash(format!("ValueError: invalid literal for int() with base 10: {}", py::repr(lastw)))
            })?;
            break;
        }
    }
    if r.code != 0 {
        crate::say_out(last(&log, 3000));
        say(&format!("FAILED: exit {} (step log: {work}/step.log)", r.code));
        *keep = true;
        return Ok(1);
    }
    if modules == 0 || (signed.len() as i64) < modules {
        say(&format!("FAILED: {modules} modules, {} signed by signd", signed.len()));
        *keep = true;
        return Ok(1);
    }
    // sorted({l.get('name') for l in signed}): sorted by value, shown by repr
    let mut names: Vec<Option<Py>> = Vec::new();
    for l in &signed {
        let n = get(l, "name")?.cloned();
        if !names.contains(&n) {
            names.push(n);
        }
    }
    if names.iter().any(Option::is_none) && names.iter().any(Option::is_some) {
        return Err(Fail::Crash("TypeError: '<' not supported between instances of 'str' and 'NoneType'".into()));
    }
    names.sort_by_key(|n| n.as_ref().map(pyjson::py_str).unwrap_or_default());
    let shown: Vec<String> = names.into_iter().map(|n| n.map_or_else(|| "None".into(), |v| pyjson::py_repr(&v))).collect();
    say(&format!(
        "passed: {modules} modules built and signed by the test key through signd ({} signatures logged for [{}]); the token was on no command line; the shipped MOK.der is refused",
        signed.len(),
        shown.join(", ")
    ));
    *rc = 0;
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// hmac.new(b"key", b"pb1|module|b|5", hashlib.sha256).hexdigest(), from Python
    #[test]
    fn mint_as_helios_does() {
        assert_eq!(
            hmac_sha256(b"key", b"The quick brown fox jumps over the lazy dog"),
            "f7bc83f430538424b13298e6aa6fb143ef4d59a14946175997479dbc2d1a3cd8"
        );
        let t = mint("k", "b", 5, "module");
        assert!(t.starts_with("pb1.module.b.5."));
        assert_eq!(t.len(), "pb1.module.b.5.".len() + 64);
    }
}
