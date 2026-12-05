//! boot-check -- boot an image the way the nightly's boot gate does, here.
//!
//!   pulsar-gate boot-check IMAGE@DIGEST --version V [--variant vanilla|nvidia]
//!   pulsar-gate boot-check localhost/NAME:TAG --version V [--variant ...]
//!   pulsar-gate boot-check IMAGE --version V --probe DIR [--probe-only] [--layer-run CMD]...
//!
//! A stock Fedora cloud VM (KVM, on this machine) runs the infra repo's own
//! run-gate.sh and gate-check.sh, unchanged: it pulls the image, installs it
//! over its root with bootc, reboots into it, and the image reports its first
//! boot (greenboot, display manager, scheduler, pulsar doctor...). The reports
//! come to a listener here instead of the nightly's bucket. A local image is
//! pushed to a throwaway registry on this machine for the VM to pull.
//!
//! --probe DIR: what the boot report doesn't look at, looked at in the booted
//! VM. Each probe in DIR (a program: an executable file, or a *.sh script)
//! goes into a thin layer on the image (the only difference from the image
//! under test), and a unit runs them once the boot has reached
//! multi-user.target; their output comes back to the listener and is printed.
//! A probe exits 0 for pass, and is reported by its name less any .sh.
//! assemble hands it this commit's (rust/pulsar-boot-probes, from the
//! Containerfile's boot-probes stage). --probe-only: the probes decide the
//! exit, not the boot report (for a boot the report would fail by design,
//! such as one made to come up without the desktop). --layer-run CMD: a RUN in that layer, for
//! such a boot (`systemctl set-default multi-user.target`).
//!
//! Exit 0 when the boot report says ok (and every probe passed); the report is
//! printed either way.
//! Needs: qemu-kvm, edk2-ovmf, podman, curl, gpg; the infra checkout beside
//! this one (--infra). The Fedora cloud image is fetched once into
//! ~/.cache/pulsar/boot-check, checked against Fedora's signed CHECKSUM.
//!
//! The reports decide the exit: one that isn't JSON, isn't an object, or
//! whose "ok" isn't true or false is an error (status 1), never a pass.

use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

use serde_json::Value;

use crate::containerfile::re;
use crate::{proc, Fail, R};

const NAME: &str = "boot-check";

const FEDORA: &str = "45";

fn cloud() -> String {
    format!("https://download.fedoraproject.org/pub/fedora/linux/releases/{FEDORA}/Cloud/x86_64/images")
}

/// The home folder: $HOME, else the passwd entry
pub fn home() -> String {
    if let Some(h) = std::env::var_os("HOME") {
        return h.to_string_lossy().into_owned();
    }
    // SAFETY: getpwuid's result is read before any other call
    unsafe {
        let pw = libc::getpwuid(libc::getuid());
        if pw.is_null() {
            return "~".into();
        }
        std::ffi::CStr::from_ptr((*pw).pw_dir).to_string_lossy().into_owned()
    }
}

/// $XDG_CACHE_HOME when it is set, else ~/.cache
pub fn cache_root() -> String {
    match std::env::var_os("XDG_CACHE_HOME") {
        Some(v) => v.to_string_lossy().into_owned(),
        None => crate::join(&home(), ".cache"),
    }
}

fn cache() -> String {
    crate::join(&cache_root(), "pulsar/boot-check")
}

/// The local time, HH:MM:SS.
fn hms() -> String {
    // SAFETY: localtime_r fills the struct it is given
    unsafe {
        let t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        format!("{:02}:{:02}:{:02}", tm.tm_hour, tm.tm_min, tm.tm_sec)
    }
}

pub fn say(msg: &str) {
    crate::say_out(&format!("==> [{}] {msg}", hms()));
}

fn run(argv: &[&str]) -> R<()> {
    proc::run(NAME, argv, proc::Sink::Inherit)
}

fn io(path: &str) -> impl Fn(std::io::Error) -> Fail + '_ {
    move |e| crate::io_fail(NAME, path, &e)
}

fn hex(d: &[u8]) -> String {
    d.iter().map(|b| format!("{b:02x}")).collect()
}

fn makedirs(p: &str) -> R<()> {
    std::fs::create_dir_all(p).map_err(io(p))
}

/// The Fedora cloud qcow2, fetched once, its hash checked against a CHECKSUM
/// file signed by Fedora's own key (the one this machine's rpm trusts).
fn fedora_cloud_image() -> R<String> {
    let cache = cache();
    makedirs(&cache)?;
    let cloud = cloud();
    // The CHECKSUM file's name from the listing (mirrors format listings
    // differently), then the image's name from the signed CHECKSUM itself.
    let listing = proc::capture(NAME, &["curl", "-fsSL", &format!("{cloud}/")])?;
    let Some(m) = re!(r"Fedora-Cloud-[A-Za-z0-9._-]*-CHECKSUM").find(&listing) else {
        return Err(Fail::Msg(format!("boot-check: no CHECKSUM file listed at {cloud}/")));
    };
    let csum = m.as_str().to_string();
    let csfile = crate::join(&cache, &csum);
    let tmp = std::env::var("TMPDIR").ok().filter(|t| std::path::Path::new(t).is_dir()).unwrap_or_else(|| "/tmp".into());
    let gnupg = proc::mkdtemp(NAME, "tmp", &tmp)?;
    let r = (|| -> R<String> {
        let keys = proc::capture(NAME, &["rpm", "-ql", "fedora-gpg-keys"])?;
        let suffix = format!("/RPM-GPG-KEY-fedora-{FEDORA}-primary");
        let Some(key) = keys.lines().find(|l| l.ends_with(&suffix)).map(str::to_string) else {
            return Err(Fail::Msg(format!("{NAME}: fedora-gpg-keys has no {}", &suffix[1..])));
        };
        run(&["gpg", "--homedir", &gnupg, "--batch", "--quiet", "--import", &key])?;
        run(&["curl", "-fsSL", "-o", &csfile, &format!("{cloud}/{csum}")])?;
        run(&["gpg", "--homedir", &gnupg, "--batch", "--quiet", "--verify", &csfile])?;
        let text = crate::containerfile::read_text(&csfile)?;
        let Some(m) = re!(r"SHA256 \((Fedora-Cloud-Base-Generic-[^)]+\.x86_64\.qcow2)\) = ([0-9a-f]+)").captures(&text) else {
            return Err(Fail::Msg(format!("boot-check: no Generic qcow2 in {csum}")));
        };
        let (qcow, want) = (m[1].to_string(), m[2].to_string());
        let path = crate::join(&cache, &qcow);
        if std::fs::metadata(&path).is_ok() {
            return Ok(path);
        }
        say(&format!("fetching {qcow}"));
        let part = format!("{path}.part");
        run(&["curl", "-fL", "--retry", "3", "-o", &part, &format!("{cloud}/{qcow}")])?;
        let mut h = Sha256::new();
        let mut f = std::fs::File::open(&part).map_err(io(&part))?;
        let mut buf = vec![0u8; 1 << 20];
        loop {
            let n = f.read(&mut buf).map_err(io(&part))?;
            if n == 0 {
                break;
            }
            h.update(&buf[..n]);
        }
        if hex(&h.finalize()) != want {
            let _ = std::fs::remove_file(&part);
            return Err(Fail::Msg(format!("boot-check: {qcow} does not match Fedora's signed checksum")));
        }
        std::fs::rename(&part, &path).map_err(io(&part))?;
        Ok(path)
    })();
    let _ = std::fs::remove_dir_all(&gnupg);
    r
}

fn free_port() -> R<u16> {
    let s = TcpListener::bind("127.0.0.1:0").map_err(io("a free port on 127.0.0.1"))?;
    s.local_addr().map(|a| a.port()).map_err(io("a free port on 127.0.0.1"))
}

// Runs every probe (each executable file beside it but itself, in name
// order), prints each one's output and verdict, and ends with
// "PROBES <number failed>".
pub const PROBE_RUNNER: &str = r#"#!/bin/bash
failed=0
for p in /usr/libexec/pulsar-boot-probes/*; do
  [ "$p" != /usr/libexec/pulsar-boot-probes/run ] && [ -f "$p" ] && [ -x "$p" ] || continue
  n=$(basename "$p" .sh)
  echo "== $n"
  if timeout 600 "$p" 2>&1; then echo "PASS $n"; else echo "FAIL $n"; failed=$((failed + 1)); fi
done
echo "PROBES $failed"
"#;

// After multi-user.target, so it runs on a boot with the desktop and on one
// without. A oneshot, so the boot is "starting" until the probes are done:
// the boot gate's check waits on is-system-running before it reports and
// powers the VM off. DefaultDependencies=no: a target is otherwise ordered
// after every unit it wants, which with After=multi-user.target is a cycle.
pub const PROBE_UNIT: &str = "[Unit]
Description=boot-check probes (a test layer; never in a shipped image)
DefaultDependencies=no
After=multi-user.target greenboot-healthcheck.service network-online.target
Wants=network-online.target
Conflicts=shutdown.target
Before=shutdown.target

[Service]
Type=oneshot
ExecStart=/bin/bash -c '/usr/libexec/pulsar-boot-probes/run > /run/pulsar-boot-probe.out 2>&1; curl -fsS --retry 5 -T /run/pulsar-boot-probe.out {url}'

[Install]
WantedBy=multi-user.target
";

/// The listener: files served on GET, reports kept from PUT.
#[derive(Default)]
struct Served {
    files: HashMap<String, Vec<u8>>,
    reports: HashMap<String, Vec<u8>>,
}

fn http_date() -> String {
    // SAFETY: gmtime_r fills the struct it is given
    unsafe {
        let t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::gmtime_r(&t, &mut tm);
        const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
        const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
        format!(
            "{}, {:02} {} {} {:02}:{:02}:{:02} GMT",
            DAYS[tm.tm_wday as usize % 7],
            tm.tm_mday,
            MONTHS[tm.tm_mon as usize % 12],
            tm.tm_year + 1900,
            tm.tm_hour,
            tm.tm_min,
            tm.tm_sec
        )
    }
}

/// One request, answered as http.server's BaseHTTPRequestHandler answers it
/// (HTTP/1.0, the connection closed after).
fn handle(stream: TcpStream, served: Arc<Mutex<Served>>) {
    let mut w = match stream.try_clone() {
        Ok(w) => w,
        Err(_) => return,
    };
    let mut r = BufReader::new(stream);
    let mut line = String::new();
    if r.read_line(&mut line).unwrap_or(0) == 0 {
        return;
    }
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or("").to_string();
    let path = parts.next().unwrap_or("").to_string();
    let mut length = 0usize;
    loop {
        let mut h = String::new();
        if r.read_line(&mut h).unwrap_or(0) == 0 {
            break;
        }
        let h = h.trim_end_matches(['\r', '\n']);
        if h.is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-length") {
                length = v.trim().parse().unwrap_or(0);
            }
        }
    }
    let head = |code: u16, reason: &str| {
        format!("HTTP/1.0 {code} {reason}\r\nServer: BaseHTTP/0.6 Python/3.15.2\r\nDate: {}\r\n", http_date())
    };
    match method.as_str() {
        "GET" => {
            let key = path.split('?').next().unwrap_or("").to_string();
            let body = served.lock().map(|s| s.files.get(&key).cloned()).unwrap_or(None);
            match body {
                None => {
                    let _ = w.write_all(format!("{}\r\n", head(404, "Not Found")).as_bytes());
                }
                Some(b) => {
                    let _ = w.write_all(format!("{}Content-Length: {}\r\n\r\n", head(200, "OK"), b.len()).as_bytes());
                    let _ = w.write_all(&b);
                }
            }
        }
        "PUT" => {
            let mut body = vec![0u8; length];
            let _ = r.read_exact(&mut body);
            if let Ok(mut s) = served.lock() {
                s.reports.insert(path, body);
            }
            let _ = w.write_all(format!("{}\r\n", head(200, "OK")).as_bytes());
        }
        _ => {
            let msg = format!("Unsupported method ('{}')", method.escape_debug());
            let _ = w.write_all(format!("{}Connection: close\r\n\r\n", head(501, &msg)).as_bytes());
        }
    }
    let _ = w.flush();
}

/// Boot an image the way the nightly's boot gate does, here.
#[derive(clap::Parser, Debug)]
#[command(name = "boot-check")]
pub struct Args {
    /// IMAGE@DIGEST, or a local image
    pub image: String,
    /// the version the image says it is (os-release)
    #[arg(long)]
    pub version: String,
    /// vanilla or nvidia
    #[arg(long, default_value = "vanilla")]
    pub variant: String,
    /// the infra checkout (default: beside the repo)
    #[arg(long)]
    pub infra: Option<String>,
    /// the VM's memory, in MiB
    #[arg(long, default_value = "8192")]
    pub memory: String,
    /// seconds to wait for the reports
    #[arg(long, default_value_t = 45 * 60)]
    pub timeout: u64,
    /// leave the VM's disk and log
    #[arg(long)]
    pub keep: bool,
    /// a folder of probes to run in the booted VM
    #[arg(long)]
    pub probe: Option<String>,
    /// the probes alone decide the exit
    #[arg(long)]
    pub probe_only: bool,
    /// a RUN in the probe layer
    #[arg(long, value_name = "CMD")]
    pub layer_run: Vec<String>,
}

/// What to stop at the end, last started first.
enum Started {
    Qemu(std::process::Child),
    Registry(String),
}

/// A probe: a regular file that is executable (a built program), or a *.sh
/// script whatever its mode.
fn is_probe(p: &std::path::Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).is_ok_and(|m| m.is_file() && (m.permissions().mode() & 0o111 != 0 || p.to_string_lossy().ends_with(".sh")))
}

/// The folder and everything in it, links followed.
fn copytree(from: &str, to: &str) -> R<()> {
    let err = |e: std::io::Error, p: &str| crate::io_fail(NAME, p, &e);
    std::fs::create_dir_all(to).map_err(|e| err(e, to))?;
    let mut names: Vec<_> = std::fs::read_dir(from).map_err(|e| err(e, from))?.filter_map(|d| d.ok()).collect();
    names.sort_by_key(|d| d.file_name());
    for d in names {
        let name = d.file_name().to_string_lossy().into_owned();
        let src = crate::join(from, &name);
        let dst = crate::join(to, &name);
        if std::fs::metadata(&src).map_err(|e| err(e, &src))?.is_dir() {
            copytree(&src, &dst)?;
        } else {
            std::fs::copy(&src, &dst).map_err(|e| err(e, &src))?;
        }
    }
    let perm = std::fs::metadata(from).map_err(|e| err(e, from))?.permissions();
    let _ = std::fs::set_permissions(to, perm);
    Ok(())
}

pub fn b64(b: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(b.len().div_ceil(3) * 4);
    for c in b.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if c.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if c.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}

/// A report the VM sent, read: a JSON object whose "ok" is true or false.
/// Anything else is an error, so a report that can't be read never passes.
pub fn read_report(what: &str, body: &[u8]) -> R<(Value, bool)> {
    let v: Value =
        serde_json::from_slice(body).map_err(|e| Fail::Msg(format!("{NAME}: the {what} report is not JSON: {e}")))?;
    let Some(ok) = v.as_object().and_then(|o| o.get("ok")).and_then(Value::as_bool) else {
        return Err(Fail::Msg(format!("{NAME}: the {what} report has no \"ok\" that is true or false")));
    };
    Ok((v, ok))
}

/// A report's field for a message: a string as it is, anything else as
/// JSON, "unknown" when it isn't there.
fn shown(v: &Value, k: &str) -> String {
    match v.get(k) {
        None | Some(Value::Null) => "unknown".into(),
        Some(Value::String(s)) => s.clone(),
        Some(other) => other.to_string(),
    }
}

pub fn main(argv: &[String]) -> R<i32> {
    let a: Args = crate::parse(NAME, argv);
    // a stopped check still stops its VM and registry and deletes its disk
    for sig in [libc::SIGINT, libc::SIGTERM] {
        proc::catch(sig);
    }
    let infra = crate::infra_dir(a.infra.as_deref());
    let gate_dir = crate::join(&infra, "services/builder");
    if !std::path::Path::new(&crate::join(&gate_dir, "run-gate.sh")).is_file() {
        return Err(Fail::Msg(format!("boot-check: no run-gate.sh under {gate_dir}; pass the infra checkout with --infra")));
    }
    let read = |p: String| std::fs::read(&p).map_err(io(&p));
    let run_gate = read(crate::join(&gate_dir, "run-gate.sh"))?;
    let gate_check = read(crate::join(&gate_dir, "gate-check.sh"))?;

    let work = proc::mkdtemp(NAME, "pulsar-boot-check.", "/var/tmp")?;
    let mut started: Vec<Started> = Vec::new();
    let mut probe_tag: Option<String> = None;
    let r = (|| -> R<i32> {
        let port = free_port()?;
        boot(&a, &work, port, &run_gate, &gate_check, &mut started, &mut probe_tag)
    })();
    for s in started.into_iter().rev() {
        match s {
            Started::Qemu(mut q) => {
                // SAFETY: a signal to our own child
                unsafe {
                    libc::kill(q.id() as i32, libc::SIGTERM);
                }
                let end = std::time::Instant::now() + std::time::Duration::from_secs(20);
                loop {
                    if let Ok(Some(_)) = q.try_wait() {
                        break;
                    }
                    if std::time::Instant::now() >= end {
                        let _ = q.kill();
                        let _ = q.wait();
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
            }
            // -v: the registry image declares a volume, and every check
            // left its copy of the pushed image there (3.8 GB each)
            Started::Registry(name) => proc::quiet(&["podman", "rm", "-f", "-v", &name]),
        }
    }
    if let Some(t) = &probe_tag {
        proc::quiet(&["podman", "rmi", "-f", t]);
    }
    if a.keep {
        crate::say_out(&format!("kept {work}"));
    } else {
        let _ = std::fs::remove_dir_all(&work);
    }
    r
}

#[allow(clippy::too_many_arguments)]
fn boot(
    a: &Args,
    work: &str,
    port: u16,
    run_gate: &[u8],
    gate_check: &[u8],
    started: &mut Vec<Started>,
    probe_tag: &mut Option<String>,
) -> R<i32> {
    let mut image = a.image.clone();
    let probe = a.probe.clone().filter(|p| !p.is_empty());
    let layer_run = &a.layer_run;
    if !layer_run.is_empty() && probe.is_none() {
        return Err(Fail::Msg("boot-check: --layer-run goes with --probe".into()));
    }
    if let Some(dir) = &probe {
        let mut probes: Vec<String> = std::fs::read_dir(dir)
            .map_err(io(dir))?
            .filter_map(|d| d.ok())
            .filter(|d| is_probe(&d.path()))
            .map(|d| d.file_name().to_string_lossy().into_owned())
            .collect();
        probes.sort();
        if probes.is_empty() {
            return Err(Fail::Msg(format!("boot-check: no probes in {dir}")));
        }
        let ctx = crate::join(work, "probe");
        copytree(dir, &crate::join(&ctx, "probes"))?;
        // the probes executable in the layer, and nothing else made so: the
        // runner runs every executable file there
        for p in &probes {
            use std::os::unix::fs::PermissionsExt;
            let f = crate::join(&crate::join(&ctx, "probes"), p);
            std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).map_err(io(&f))?;
        }
        let write = |name: &str, text: &str| {
            let p = crate::join(&ctx, name);
            std::fs::write(&p, text).map_err(io(&p))
        };
        write("run-probes", PROBE_RUNNER)?;
        write("pulsar-boot-probe.service", &PROBE_UNIT.replace("{url}", &format!("http://10.0.2.2:{port}/probe.txt")))?;
        let mut cf = format!(
            "FROM {image}\nCOPY probes/ /usr/libexec/pulsar-boot-probes/\nCOPY run-probes /usr/libexec/pulsar-boot-probes/run\nCOPY pulsar-boot-probe.service /usr/lib/systemd/system/\nRUN chmod 0755 /usr/libexec/pulsar-boot-probes/run && systemctl enable pulsar-boot-probe.service\n"
        );
        for c in layer_run {
            cf.push_str(&format!("RUN {c}\n"));
        }
        write("Containerfile", &cf)?;
        let tag = format!("localhost/pulsar-boot-probe:{}", std::process::id());
        *probe_tag = Some(tag.clone());
        say(&format!("a probe layer on {}: {}", image.chars().take(60).collect::<String>(), probes.join(", ")));
        proc::run(NAME, &["podman", "build", "-q", "-t", &tag, &ctx], proc::Sink::Null)?;
        image = tag;
    }
    let base = fedora_cloud_image()?;
    let disk = crate::join(work, "disk.qcow2");
    run(&["qemu-img", "create", "-q", "-f", "qcow2", "-F", "qcow2", "-b", &base, &disk, "60G"])?;
    let vars = crate::join(work, "OVMF_VARS.fd");
    std::fs::copy("/usr/share/edk2/ovmf/OVMF_VARS.fd", &vars).map_err(io("/usr/share/edk2/ovmf/OVMF_VARS.fd"))?;

    // The image: a registry digest as is; a local image through a
    // throwaway registry on this machine (10.0.2.2 from inside the VM).
    let mut insecure = String::new();
    let (image_name, digest) = if image.contains("@sha256:") {
        let parts: Vec<&str> = image.split('@').collect();
        if parts.len() != 2 {
            return Err(Fail::Msg(format!("{NAME}: {image}: give one IMAGE@DIGEST")));
        }
        (parts[0].to_string(), parts[1].to_string())
    } else {
        let rport = free_port()?;
        let name = format!("pulsar-boot-check-registry-{}", std::process::id());
        proc::run(
            NAME,
            &["podman", "run", "-d", "--rm", "--name", &name, "-p", &format!("127.0.0.1:{rport}:5000"), "docker.io/library/registry:2"],
            proc::Sink::Null,
        )?;
        started.push(Started::Registry(name));
        proc::sleep(2.0)?;
        let dest = format!("127.0.0.1:{rport}/pulsar-boot-check:latest");
        say(&format!("pushing {image} to the local registry"));
        let df = crate::join(work, "digest");
        run(&["podman", "push", "-q", "--tls-verify=false", "--digestfile", &df, &image, &format!("docker://{dest}")])?;
        let d = std::fs::read(&df).map_err(io(&df))?;
        insecure = format!("10.0.2.2:{rport}");
        (format!("10.0.2.2:{rport}/pulsar-boot-check"), String::from_utf8_lossy(&d).trim().to_string())
    };

    let host = format!("http://10.0.2.2:{port}");
    let pid = std::process::id();
    let variant = &a.variant;
    let version = &a.version;
    let env = format!(
        "BUILD_ID=local-{pid}\nVARIANT={variant}\nIMAGE={image_name}\nEXPECTED_DIGEST={digest}\nEXPECTED_VERSION={version}\nINSTALL_URL='{host}/install.json'\nBOOT_URL='{host}/boot.json'\n"
    );
    let registries = if insecure.is_empty() {
        String::new()
    } else {
        format!(
            "  - path: /etc/containers/registries.conf.d/50-boot-check.conf\n    content: |\n      [[registry]]\n      location = \"{insecure}\"\n      insecure = true\n"
        )
    };
    let user_data = format!(
        "#cloud-config
packages:
  - podman
  - curl
  - python3
write_files:
  - path: /usr/local/sbin/run-gate.sh
    permissions: '0700'
    encoding: b64
    content: {}
  - path: /usr/local/lib/pulsar-gate/gate-check.sh
    permissions: '0600'
    encoding: b64
    content: {}
  - path: /etc/pulsar/gate.env
    permissions: '0600'
    encoding: b64
    content: {}
{registries}runcmd:
  - [bash, /usr/local/sbin/run-gate.sh]
",
        b64(run_gate),
        b64(gate_check),
        b64(env.as_bytes())
    );
    let served = Arc::new(Mutex::new(Served::default()));
    if let Ok(mut s) = served.lock() {
        s.files.insert("/user-data".into(), user_data.into_bytes());
        s.files.insert("/meta-data".into(), b"instance-id: pulsar-boot-check\n".to_vec());
        s.files.insert("/vendor-data".into(), Vec::new());
    }
    let srv = TcpListener::bind(("127.0.0.1", port)).map_err(io(&format!("127.0.0.1:{port}")))?;
    {
        let served = served.clone();
        std::thread::spawn(move || {
            for s in srv.incoming().flatten() {
                let served = served.clone();
                std::thread::spawn(move || handle(s, served));
            }
        });
    }

    let log = crate::join(work, "serial.log");
    say(&format!("booting a Fedora {FEDORA} cloud VM to install {image_name}@{}", digest.chars().take(19).collect::<String>()));
    let memory = a.memory.clone();
    let qemu_argv: Vec<String> = [
        "qemu-kvm",
        "-machine",
        "q35,accel=kvm",
        "-cpu",
        "host",
        "-smp",
        "4",
        "-m",
        &memory,
        "-drive",
        "if=pflash,format=raw,readonly=on,file=/usr/share/edk2/ovmf/OVMF_CODE.fd",
        "-drive",
        &format!("if=pflash,format=raw,file={vars}"),
        "-drive",
        &format!("file={disk},if=virtio,format=qcow2"),
        // user networking: 10.0.2.2 is this machine's loopback, where the
        // listener and the local registry are
        "-netdev",
        "user,id=n0",
        "-device",
        "virtio-net-pci,netdev=n0",
        "-smbios",
        &format!("type=1,serial=ds=nocloud;s={host}/"),
        "-display",
        "none",
        "-serial",
        &format!("file:{log}"),
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let mut c = proc::command(&qemu_argv);
    c.stdin(std::process::Stdio::null());
    let qemu = proc::spawn(NAME, &mut c)?;
    started.push(Started::Qemu(qemu));

    let deadline = std::time::Instant::now()
        .checked_add(std::time::Duration::from_secs(a.timeout))
        .unwrap_or_else(|| std::time::Instant::now() + std::time::Duration::from_secs(1 << 40));
    let report = |k: &str| served.lock().ok().and_then(|s| s.reports.get(k).cloned());
    let mut said_install = false;
    while std::time::Instant::now() < deadline {
        let exited = match started.last_mut() {
            Some(Started::Qemu(q)) => q.try_wait().ok().flatten().is_some(),
            _ => false,
        };
        if exited && report("/boot.json").is_none() {
            // the VM is gone with no boot report: an install report that
            // can't be read is still an error
            if let Some(i) = report("/install.json") {
                read_report("install", &i)?;
            }
            break;
        }
        if let Some(i) = report("/install.json") {
            if !said_install {
                let (inst, ok) = read_report("install", &i)?;
                say(&format!(
                    "install: {}: {}",
                    if ok { "ok".to_string() } else { format!("FAILED at {}", shown(&inst, "failed_at")) },
                    shown(&inst, "detail")
                ));
                said_install = true;
                if !ok {
                    if inst.get("log_tail").is_some() {
                        crate::say_out(&shown(&inst, "log_tail"));
                    }
                    return Ok(1);
                }
            }
        }
        if report("/boot.json").is_some() && (probe.is_none() || report("/probe.txt").is_some()) {
            break;
        }
        proc::sleep(5.0)?;
    }
    let Some(rep) = report("/boot.json") else {
        say("no boot report before the deadline: the image did not come up (serial log tail below)");
        let text = std::fs::read(&log).map_err(io(&log))?;
        let text = String::from_utf8_lossy(&text);
        let lines: Vec<&str> = text.split_inclusive('\n').collect();
        crate::say_out(&lines[lines.len().saturating_sub(60)..].concat());
        return Ok(1);
    };
    // printed first when it is JSON at all, so a report that can't be used
    // is still seen
    if let Ok(v) = serde_json::from_slice::<Value>(&rep) {
        crate::say_out(&serde_json::to_string_pretty(&v).unwrap_or_default());
    }
    let (_, boot_ok) = read_report("boot", &rep)?;
    say(&format!("boot: {}", if boot_ok { "ok" } else { "FAILED" }));
    if probe.is_none() {
        return Ok(if boot_ok { 0 } else { 1 });
    }
    let Some(p) = report("/probe.txt") else {
        say("no probe report before the deadline");
        return Ok(1);
    };
    let text = String::from_utf8_lossy(&p).into_owned();
    crate::say_out(&text);
    let probes_ok = text.trim_end().lines().next_back() == Some("PROBES 0");
    say(&format!("probes: {}", if probes_ok { "all passed" } else { "FAILED" }));
    if a.probe_only {
        return Ok(if probes_ok { 0 } else { 1 });
    }
    Ok(if boot_ok && probes_ok { 0 } else { 1 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_of_the_files_cloud_init_writes() {
        assert_eq!(b64(b""), "");
        assert_eq!(b64(b"a"), "YQ==");
        assert_eq!(b64(b"ab"), "YWI=");
        assert_eq!(b64(b"abc"), "YWJj");
        assert_eq!(b64(b"BUILD_ID=local-1\n"), "QlVJTERfSUQ9bG9jYWwtMQo=");
    }
}
