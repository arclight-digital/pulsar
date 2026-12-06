//! boot-check with stand-ins: curl, rpm and gpg for the Fedora image,
//! qemu-img, podman for the probe layer and the throwaway registry, and a
//! qemu-kvm that plays the VM: it fetches the cloud-init it is served from
//! the listener and PUTs the install and boot reports (and the probes'
//! output) back, as run-gate.sh would. No VM, no image, no network but the
//! loopback.

mod common;
use common::T;
use sha2::{Digest, Sha256};

const LISTING: &str = "<a href=\"Fedora-Cloud-45-1.1-x86_64-CHECKSUM\">Fedora-Cloud-45-1.1-x86_64-CHECKSUM</a>\n";
const QCOW: &str = "Fedora-Cloud-Base-Generic-45-1.1.x86_64.qcow2";

/// curl: the listing, the CHECKSUM and the image, by what is asked
const CURL: &str = r#"#!/bin/sh
echo "curl $*" >> "$T/curl-calls"
out=; for a in "$@"; do [ "$prev" = -o ] && out=$a; prev=$a; done
case "$*" in
  *-CHECKSUM) cat "$T/checksum" > "$out" ;;
  *.qcow2) printf qcow > "$out" ;;
  *) cat "$T/listing" ;;
esac
"#;

const PODMAN: &str = r#"#!/bin/sh
echo "podman $*" >> "$T/podman-calls"
case "$1" in
  build) cp -R "$5" "$T/ctx" ;;
  push) printf 'sha256:abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789\n' > "$5" ;;
esac
exit 0
"#;

/// qemu-kvm, playing the VM with the real curl (vm-curl: bin/curl is the
/// stand-in the Fedora image is "fetched" with). It asks the listener what
/// cloud-init asks it (the address is 10.0.2.2 inside a VM, this machine's
/// loopback), then sends the reports with the command lines run-gate.sh,
/// gate-check.sh and the probe unit send them with.
const VM: &str = r#"#!/bin/sh
echo "qemu-kvm $*" >> "$T/qemu-calls"
for a in "$@"; do case "$a" in type=1,serial=*) url=${a##*s=} ;; esac; done
url="http://127.0.0.1:${url##*:}"
for f in meta-data user-data vendor-data; do
  vm-curl -fsS -o "$T/$f" "${url}$f" || { echo "GET $f: $?" >> "$T/vm-errors"; exit 1; }
done
vm-curl -fsS -o "$T/network-config" "${url}network-config" 2>/dev/null; echo "$?" > "$T/network-config-status"
put() {
  printf '%s' "$2" > "$T/put-body"
  vm-curl -fsS --max-time 30 -X PUT -H 'Content-Type: application/json' --upload-file "$T/put-body" "${url}$1" >/dev/null \
    || { echo "PUT $1: $?" >> "$T/vm-errors"; exit 1; }
}
installed='{"ok": true, "detail": "installed"}'
put install.json "${INSTALL:-$installed}"
[ -z "${BOOT:-}" ] || put boot.json "$BOOT"
if [ -n "${PROBE:-}" ]; then
  printf '%s' "$PROBE" > "$T/put-body"
  vm-curl -fsS --retry 5 -T "$T/put-body" "${url}probe.txt" || { echo "PUT probe.txt: $?" >> "$T/vm-errors"; exit 1; }
fi
exec sleep 600
"#;

fn setup(name: &str) -> Option<T> {
    // the path boot-check copies its EFI variables from, which only a
    // machine with edk2-ovmf has (the published image does; the toolchain
    // the crate's tests run in at build time does not)
    if !std::path::Path::new("/usr/share/edk2/ovmf/OVMF_VARS.fd").exists() {
        eprintln!("skip: no /usr/share/edk2/ovmf/OVMF_VARS.fd here");
        return None;
    }
    // the VM's client is the real curl
    if !std::path::Path::new("/usr/bin/curl").exists() {
        eprintln!("skip: no /usr/bin/curl here");
        return None;
    }
    let t = stubs(name);
    std::os::unix::fs::symlink("/usr/bin/curl", t.p("bin/vm-curl")).unwrap();
    Some(t)
}

fn stubs(name: &str) -> T {
    let t = T::new(name);
    t.stub("curl", CURL);
    t.stub("podman", PODMAN);
    t.stub("rpm", "#!/bin/sh\necho /etc/pki/rpm-gpg/RPM-GPG-KEY-fedora-44-primary\necho /etc/pki/rpm-gpg/RPM-GPG-KEY-fedora-45-primary\n");
    t.stub("gpg", "#!/bin/sh\necho \"gpg $*\" >> \"$T/gpg-calls\"\n");
    t.stub("qemu-img", "#!/bin/sh\necho \"qemu-img $*\" >> \"$T/qemu-calls\"\n");
    t.stub("qemu-kvm", VM);
    t.link("cp");
    t.write("listing", LISTING);
    let sum = hex::encode(Sha256::digest(b"qcow"));
    t.write("checksum", &format!("# signed\nSHA256 ({QCOW}) = {sum}\n"));
    t.write("infra/services/builder/run-gate.sh", "#!/bin/bash\necho gate\n");
    t.write("infra/services/builder/gate-check.sh", "check\n");
    t
}

fn run(t: &T, args: &[&str], extra: &[(&str, &str)]) -> (i32, String, String) {
    let tt = t.s("");
    let cache = t.s("cache");
    let infra = t.s("infra");
    let mut env = vec![("T", tt.as_str()), ("XDG_CACHE_HOME", cache.as_str())];
    env.extend_from_slice(extra);
    let mut a = vec!["boot-check"];
    a.extend_from_slice(args);
    a.push("--infra");
    a.push(&infra);
    t.run(&a, ".", &env)
}

/// "==> [12:34:56] x" as "==> [T] x"
fn untimed(s: &str) -> String {
    s.lines()
        .map(|l| match l.strip_prefix("==> [") {
            Some(rest) if rest.len() > 10 && &rest[8..10] == "] " => format!("==> [T] {}", &rest[10..]),
            _ => l.to_string(),
        })
        .map(|l| l + "\n")
        .collect()
}

#[test]
fn a_digest_image_booted_and_reported_ok() {
    let Some(t) = setup("bk-digest") else { return };
    let boot = r#"{"ok": true, "version": "45.1", "checks": {"greenboot": "ok", "scheduler": ["eevdf"], "none": {}}, "took": 1.5, "uni": "café"}"#;
    let (rc, out, err) = run(&t, &["ghcr.io/x/pulsar@sha256:1111", "--version", "45.1"], &[("BOOT", boot)]);
    assert_eq!(rc, 0, "{out}{err}");
    let sum = hex::encode(Sha256::digest(b"qcow"));
    let _ = sum;
    assert_eq!(
        untimed(&out),
        format!(
            "==> [T] fetching {QCOW}\n==> [T] booting a Fedora 45 cloud VM to install ghcr.io/x/pulsar@sha256:1111\n==> [T] install: ok: installed\n{{\n  \"ok\": true,\n  \"version\": \"45.1\",\n  \"checks\": {{\n    \"greenboot\": \"ok\",\n    \"scheduler\": [\n      \"eevdf\"\n    ],\n    \"none\": {{}}\n  }},\n  \"took\": 1.5,\n  \"uni\": \"café\"\n}}\n==> [T] boot: ok\n"
        )
    );
    // the cloud-init it served the VM
    let ud = t.read("user-data");
    let pid_line = ud.lines().find(|l| l.contains("content:") && !l.contains("IyEvYmluL2Jhc2gK") && !l.contains("Y2hlY2sK")).unwrap();
    assert!(ud.starts_with("#cloud-config\npackages:\n  - podman\n  - curl\n  - python3\nwrite_files:\n  - path: /usr/local/sbin/run-gate.sh\n    permissions: '0700'\n    encoding: b64\n    content: IyEvYmluL2Jhc2gKZWNobyBnYXRlCg==\n"), "{ud}");
    assert!(ud.ends_with("runcmd:\n  - [bash, /usr/local/sbin/run-gate.sh]\n"), "{ud}");
    assert!(!ud.contains("registries.conf.d"));
    // and the rest of what cloud-init asks for: an instance id, no vendor
    // data, and no network config (curl -f: 22 for the 404)
    assert_eq!(t.read("vm-errors"), "");
    assert_eq!(t.read("meta-data"), "instance-id: pulsar-boot-check\n");
    assert!(t.p("vendor-data").exists() && t.read("vendor-data").is_empty());
    assert_eq!(t.read("network-config-status"), "22\n");
    let _ = pid_line;
    let q = t.read("qemu-calls");
    assert!(q.starts_with("qemu-img create -q -f qcow2 -F qcow2 -b "), "{q}");
    assert!(q.contains(&format!("{}/pulsar/boot-check/{QCOW} /var/tmp/pulsar-boot-check.", t.s("cache"))), "{q}");
    assert!(q.contains(" -m 8192 -drive if=pflash,format=raw,readonly=on,file=/usr/share/edk2/ovmf/OVMF_CODE.fd "), "{q}");
    // the cached image is there for the next run, its .part gone
    assert!(t.p(&format!("cache/pulsar/boot-check/{QCOW}")).exists());
}

#[test]
fn a_local_image_through_a_registry_with_probes() {
    let Some(t) = setup("bk-local") else { return };
    // a script by its .sh, whatever its mode, and a program by its mode
    t.write("probes/b.sh", "#!/bin/sh\nexit 0\n");
    t.write("probes/a", "\x7fELF\n");
    std::fs::set_permissions(t.p("probes/a"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    t.write("probes/notes.txt", "not a probe\n");
    // a folder with its own mode, and a link to it: the folder's files go in, and again under the link's name
    t.write("probes/lib/deep/helper", "a helper\n");
    std::fs::set_permissions(t.p("probes/lib"), std::os::unix::fs::PermissionsExt::from_mode(0o750)).unwrap();
    std::os::unix::fs::symlink("lib", t.p("probes/linked")).unwrap();
    let probes = t.s("probes");
    let (rc, out, err) = run(
        &t,
        &["localhost/test:1", "--version", "45.1", "--probe", &probes, "--layer-run", "systemctl set-default multi-user.target", "--memory", "4096"],
        &[("BOOT", "{\"ok\": false}"), ("PROBE", "== a\nPASS a\n== b\nPASS b\nPROBES 0\n")],
    );
    // the boot report failed, so the probes passing don't make it pass
    assert_eq!(rc, 1, "{out}{err}");
    let o = untimed(&out);
    assert!(o.starts_with("==> [T] a probe layer on localhost/test:1: a, b.sh\n==> [T] fetching "), "{o}");
    assert!(o.contains("==> [T] pushing localhost/pulsar-boot-probe:"), "{o}");
    assert!(o.contains(" cloud VM to install 10.0.2.2:"), "{o}");
    assert!(o.ends_with("==> [T] install: ok: installed\n{\n  \"ok\": false\n}\n==> [T] boot: FAILED\n== a\nPASS a\n== b\nPASS b\nPROBES 0\n\n==> [T] probes: all passed\n"), "{o}");
    let cf = t.read("ctx/Containerfile");
    assert_eq!(
        cf,
        "FROM localhost/test:1\nCOPY probes/ /usr/libexec/pulsar-boot-probes/\nCOPY run-probes /usr/libexec/pulsar-boot-probes/run\nCOPY pulsar-boot-probe.service /usr/lib/systemd/system/\nRUN chmod 0755 /usr/libexec/pulsar-boot-probes/run && systemctl enable pulsar-boot-probe.service\nRUN systemctl set-default multi-user.target\n"
    );
    assert!(t.read("ctx/pulsar-boot-probe.service").contains("curl -fsS --retry 5 -T /run/pulsar-boot-probe.out http://10.0.2.2:"));
    // the probes go in executable (the runner runs what is), the rest as it was
    let mode = |p: &str| std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(t.p(p)).unwrap().permissions()) & 0o777;
    assert_eq!((mode("ctx/probes/a"), mode("ctx/probes/b.sh"), mode("ctx/probes/notes.txt")), (0o755, 0o755, 0o644));
    assert_eq!((t.read("ctx/probes/lib/deep/helper").as_str(), mode("ctx/probes/lib")), ("a helper\n", 0o750));
    assert_eq!(t.read("ctx/probes/linked/deep/helper"), "a helper\n");
    assert!(std::fs::symlink_metadata(t.p("ctx/probes/linked")).unwrap().is_dir());
    let ud = t.read("user-data");
    assert!(ud.contains("  - path: /etc/containers/registries.conf.d/50-boot-check.conf\n    content: |\n      [[registry]]\n      location = \"10.0.2.2:"), "{ud}");
    let pc = t.read("podman-calls");
    assert!(pc.contains(" -p 127.0.0.1:") && pc.contains(":5000 docker.io/library/registry:2\n"), "{pc}");
    // the registry is removed with its volume, the probe layer with it
    assert!(pc.contains("podman rm -f -v pulsar-boot-check-registry-"), "{pc}");
    assert!(pc.lines().last().unwrap().starts_with("podman rmi -f localhost/pulsar-boot-probe:"), "{pc}");
    assert!(q_has(&t, " -m 4096 "));
    // the layer's runner and unit, and the cloud-init, word for word
    let q = t.read("qemu-calls");
    let port = q.split("serial=ds=nocloud;s=http://10.0.2.2:").nth(1).unwrap().split('/').next().unwrap().to_string();
    let rport = pc.split(" -p 127.0.0.1:").nth(1).unwrap().split(':').next().unwrap().to_string();
    let pid = pc.split("pulsar-boot-check-registry-").nth(1).unwrap().split(' ').next().unwrap().to_string();
    assert_eq!(t.read("ctx/run-probes"), pulsar_gate::boot_check::PROBE_RUNNER);
    assert_eq!(
        t.read("ctx/pulsar-boot-probe.service"),
        pulsar_gate::boot_check::PROBE_UNIT.replace("{url}", &format!("http://10.0.2.2:{port}/probe.txt"))
    );
    assert!(pulsar_gate::boot_check::PROBE_UNIT.contains("ExecStart=/bin/bash -c '/usr/libexec/pulsar-boot-probes/run > /run/pulsar-boot-probe.out 2>&1; curl -fsS --retry 5 -T /run/pulsar-boot-probe.out {url}'\n"));
    let env = format!(
        "BUILD_ID=local-{pid}\nVARIANT=vanilla\nIMAGE=10.0.2.2:{rport}/pulsar-boot-check\nEXPECTED_DIGEST=sha256:abcdef0123456789abcdef0123456789abcdef0123456789abcdef0123456789\nEXPECTED_VERSION=45.1\nINSTALL_URL='http://10.0.2.2:{port}/install.json'\nBOOT_URL='http://10.0.2.2:{port}/boot.json'\n"
    );
    assert_eq!(
        ud,
        format!(
            "#cloud-config\npackages:\n  - podman\n  - curl\n  - python3\nwrite_files:\n  - path: /usr/local/sbin/run-gate.sh\n    permissions: '0700'\n    encoding: b64\n    content: IyEvYmluL2Jhc2gKZWNobyBnYXRlCg==\n  - path: /usr/local/lib/pulsar-gate/gate-check.sh\n    permissions: '0600'\n    encoding: b64\n    content: Y2hlY2sK\n  - path: /etc/pulsar/gate.env\n    permissions: '0600'\n    encoding: b64\n    content: {}\n  - path: /etc/containers/registries.conf.d/50-boot-check.conf\n    content: |\n      [[registry]]\n      location = \"10.0.2.2:{rport}\"\n      insecure = true\nruncmd:\n  - [bash, /usr/local/sbin/run-gate.sh]\n",
            pulsar_gate::boot_check::b64(env.as_bytes())
        )
    );
}

fn q_has(t: &T, s: &str) -> bool {
    t.read("qemu-calls").contains(s)
}

#[test]
fn a_failed_install_prints_its_log_tail() {
    let Some(t) = setup("bk-install") else { return };
    let (rc, out, _) = run(
        &t,
        &["ghcr.io/x/pulsar@sha256:1111", "--version", "45.1", "--keep"],
        &[("INSTALL", "{\"ok\": false, \"failed_at\": \"bootc\", \"detail\": \"no space\", \"log_tail\": \"line 1\\nline 2\"}")],
    );
    assert_eq!(rc, 1);
    let o = untimed(&out);
    assert!(o.contains("==> [T] install: FAILED at bootc: no space\nline 1\nline 2\nkept /var/tmp/pulsar-boot-check."), "{o}");
    let kept = o.lines().last().unwrap().strip_prefix("kept ").unwrap().to_string();
    assert!(std::path::Path::new(&kept).join("disk.qcow2").exists() || std::path::Path::new(&kept).exists());
    let _ = std::fs::remove_dir_all(kept);
}

/// The reports decide the verdict: one that can't be read ends the check
/// with an error, and never reads as a pass.
#[test]
fn a_report_that_cant_be_read_is_an_error() {
    let Some(t) = setup("bk-junk") else { return };
    let img = ["ghcr.io/x/pulsar@sha256:1111", "--version", "45.1"];
    for (boot, why) in [
        ("not json", "boot-check: the boot report is not JSON: expected ident at line 1 column 2\n"),
        ("{\"ok\": \"true\"}", "boot-check: the boot report has no \"ok\" that is true or false\n"),
        ("{\"version\": \"45.1\"}", "boot-check: the boot report has no \"ok\" that is true or false\n"),
        ("[true]", "boot-check: the boot report has no \"ok\" that is true or false\n"),
    ] {
        let (rc, out, err) = run(&t, &img, &[("BOOT", boot)]);
        assert_eq!((rc, err.as_str()), (1, why), "{boot}: {out}");
        assert!(!out.contains("boot: ok"), "{boot}: {out}");
    }
    let (rc, out, err) = run(&t, &img, &[("INSTALL", "{\"ok\": 1}"), ("BOOT", "{\"ok\": true}")]);
    assert_eq!((rc, err.as_str()), (1, "boot-check: the install report has no \"ok\" that is true or false\n"), "{out}");
    assert!(!out.contains("install: ok") && !out.contains("boot: ok"), "{out}");
}

/// The probes pass only when their runner's last line says none failed.
#[test]
fn probes_whose_last_line_is_no_count_of_zero_fail() {
    let Some(t) = setup("bk-probes") else { return };
    t.write("probes/b.sh", "#!/bin/sh\nexit 0\n");
    let probes = t.s("probes");
    for probe in ["== b\nPASS b\n", "== b\nPROBES 0\nPASS b\n", "== b\nFAIL b\nPROBES 1\n", "PROBES 0 or so\n"] {
        let (rc, out, err) = run(
            &t,
            &["localhost/test:1", "--version", "45.1", "--probe", &probes],
            &[("BOOT", "{\"ok\": true}"), ("PROBE", probe)],
        );
        assert_eq!(rc, 1, "{probe}: {out}{err}");
        assert!(untimed(&out).ends_with("==> [T] probes: FAILED\n"), "{probe}: {out}");
    }
    let (rc, out, err) = run(
        &t,
        &["localhost/test:1", "--version", "45.1", "--probe", &probes],
        &[("BOOT", "{\"ok\": true}"), ("PROBE", "== b\nPASS b\nPROBES 0\n")],
    );
    assert_eq!(rc, 0, "{out}{err}");
}

#[test]
fn refusals_before_anything_runs() {
    let t = stubs("bk-refuse");
    let (rc, _, err) = run(&t, &["img", "--version", "1", "--layer-run", "x"], &[]);
    assert_eq!((rc, err.as_str()), (1, "boot-check: --layer-run goes with --probe\n"));
    std::fs::create_dir_all(t.p("empty")).unwrap();
    let empty = t.s("empty");
    let (rc, _, err) = run(&t, &["img", "--version", "1", "--probe", &empty], &[]);
    assert_eq!((rc, err), (1, format!("boot-check: no probes in {empty}\n")));
    // a file that is neither executable nor *.sh is no probe
    t.write("empty/notes.txt", "not a probe\n");
    let (rc, _, err) = run(&t, &["img", "--version", "1", "--probe", &empty], &[]);
    assert_eq!((rc, err), (1, format!("boot-check: no probes in {empty}\n")));
    t.write("listing", "nothing here\n");
    let (rc, _, err) = run(&t, &["img@sha256:1", "--version", "1"], &[]);
    assert_eq!(
        (rc, err.as_str()),
        (1, "boot-check: no CHECKSUM file listed at https://download.fedoraproject.org/pub/fedora/linux/releases/45/Cloud/x86_64/images/\n")
    );
    let (rc, _, err) = t.run(&["boot-check", "img", "--version", "1", "--infra", "/nowhere"], ".", &[]);
    assert_eq!((rc, err.as_str()), (1, "boot-check: no run-gate.sh under /nowhere/services/builder; pass the infra checkout with --infra\n"));
    // a CHECKSUM that doesn't match what came down
    t.write("listing", LISTING);
    t.write("checksum", &format!("SHA256 ({QCOW}) = 00\n"));
    let (rc, out, err) = run(&t, &["img@sha256:1", "--version", "1"], &[]);
    assert_eq!((rc, err), (1, format!("boot-check: {QCOW} does not match Fedora's signed checksum\n")));
    assert!(untimed(&out).ends_with(&format!("==> [T] fetching {QCOW}\n")));
    assert!(!t.p(&format!("cache/pulsar/boot-check/{QCOW}.part")).exists());
    assert_eq!(t.read("gpg-calls").lines().count(), 2);
}

/// The time on a line is this machine's local time, which TZ can name:
/// two zones 23 hours apart, each line within the seconds the run took.
#[test]
fn the_time_on_a_line_is_local_time() {
    let t = stubs("bk-time");
    t.write("checksum", &format!("SHA256 ({QCOW}) = 00\n"));
    let now = || std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64;
    let mut hours = Vec::new();
    // POSIX TZ: the offset is what is added to local time to get UTC
    for (tz, offset) in [("AAA-13", 13 * 3600), ("BBB10", -10 * 3600)] {
        let before = now();
        let (rc, out, err) = run(&t, &["img@sha256:1", "--version", "1"], &[("TZ", tz)]);
        let after = now();
        assert_eq!(rc, 1, "{out}{err}");
        let line = out.lines().last().unwrap_or_default().to_string();
        let said = line.strip_prefix("==> [").and_then(|l| l.strip_suffix(&format!("] fetching {QCOW}"))).unwrap_or_else(|| panic!("{line}"));
        let possible: Vec<String> = (before..=after)
            .map(|s| {
                let d = (s + offset).rem_euclid(86400);
                format!("{:02}:{:02}:{:02}", d / 3600, d / 60 % 60, d % 60)
            })
            .collect();
        assert!(possible.iter().any(|p| p == said), "{tz}: {said} is none of {possible:?}");
        hours.push(said[..2].to_string());
    }
    assert_ne!(hours[0], hours[1]);
}

#[test]
fn an_empty_probe_folder_is_no_probe() {
    // --probe '' asks for no probes, so --layer-run is refused
    let t = stubs("bk-empty-probe");
    let (rc, _, err) = run(&t, &["img", "--version", "1", "--probe", "", "--layer-run", "x"], &[]);
    assert_eq!((rc, err.as_str()), (1, "boot-check: --layer-run goes with --probe\n"));
}
