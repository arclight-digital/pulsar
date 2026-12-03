//! pulsar status and pulsar manifest (src/system.rs), run as a program as
//! tests/pulsar.bats runs the CLI, each case named after the bats case it
//! stands for (tests/pulsar.bats has none for status: those cases are this
//! file's own). The PATH is a folder of stand-ins and a folder of links to
//! exactly the harmless tools the commands use, never /usr/bin or /bin. jq,
//! rpm-ostree, tput and lspci are stand-ins (jq: tests/stand-in/system-jq,
//! which knows only these commands' programs); cat, sed and awk are the real
//! tools behind a wrapper that serves a fixture in place of a DMI file,
//! /proc/cpuinfo or /proc/meminfo when a test names one. Terminal cases run
//! the binary on a pty. Every child runs with no core dumps.

use std::fs::{self, File};
use std::io::Read;
use std::os::fd::FromRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};

const BIN: &str = env!("CARGO_BIN_EXE_pulsar");
const JQ: &str = include_str!("stand-in/system-jq");

/// The harmless tools the commands and the stand-ins run.
const TOOLS: &[&str] = &["cat", "sed", "head", "tr", "awk", "nproc", "id", "getent", "cut", "true", "false"];

/// tests/pulsar.bats' manifest
const MANIFEST: &str = r#"{
  "image": "pulsar",
  "variant": "vanilla",
  "release": "26.9.1",
  "version": "44.20260805.0",
  "base": "fedora-silverblue:44",
  "built": "2026-08-05T19:44:00Z",
  "kernel": "7.1.5-201.fc44.x86_64",
  "components": { "scheduler": "scx_bpfland", "gamescope": "3.16.14-1.fc44" },
  "changelog_url": "https://example.invalid/changelog.json",
  "attestation": "gh attestation verify oci://ghcr.io/x --owner y"
}
"#;

const DEPLOYMENTS: &str = r#"{"deployments":[
 {"booted":true,"version":"45.20261202.0","container-image-reference":"ostree-image-signed:docker://ghcr.io/arclight-digital/pulsar-nvidia:latest","container-image-reference-digest":"sha256:abc","pinned":false,"id":"x","origin":"o","osname":"default"},
 {"staged":true,"version":"45.20261203.0","container-image-reference":"ostree-unverified-registry:ghcr.io/arclight-digital/pulsar:45","pinned":true},
 {"version":"44.20261101.0","origin":"fedora:fedora/44/x86_64/silverblue","pinned":true}
]}
"#;

static N: AtomicU32 = AtomicU32::new(0);

struct T {
    dir: PathBuf,
    env: Vec<(String, String)>,
}

struct R {
    status: i32,
    out: String,
    err: String,
}

impl R {
    /// what bats' `run` puts in $output (stdout, then stderr)
    fn all(&self) -> String {
        format!("{}{}", self.out, self.err)
    }
}

fn write_exe(p: &Path, body: &str) {
    fs::write(p, body).unwrap();
    fs::set_permissions(p, fs::Permissions::from_mode(0o755)).unwrap();
}

fn find_tool(name: &str) -> Option<PathBuf> {
    ["/usr/bin", "/bin", "/usr/sbin", "/sbin"].iter().map(|d| Path::new(d).join(name)).find(|p| p.exists())
}

/// A synthetic mark: 19 lines, each 38 visible characters in colour.
fn logo() -> String {
    (0..19).map(|i| format!("\x1b[0;38;2;{i};199;255m{}\x1b[0m\n", if i % 2 == 0 { "#" } else { "*" }.repeat(38))).collect()
}

/// The text with the colour escapes taken out.
fn plain(s: &str) -> String {
    let mut o = String::new();
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\x1b' && it.peek() == Some(&'[') {
            for d in it.by_ref() {
                if d == 'm' {
                    break;
                }
            }
        } else {
            o.push(c);
        }
    }
    o
}

impl T {
    fn new() -> T {
        let dir = std::env::temp_dir().join(format!("pulsar-system-test.{}.{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        let _ = fs::remove_dir_all(&dir);
        for d in ["stub", "tools", "home", "fx/dmi"] {
            fs::create_dir_all(dir.join(d)).unwrap();
        }
        for t in TOOLS {
            if let Some(p) = find_tool(t) {
                std::os::unix::fs::symlink(p, dir.join("tools").join(t)).unwrap();
            }
        }
        let t = T { dir, env: Vec::new() };
        let tools = t.s("tools");
        t.stub("jq", JQ);
        t.stub("rpm-ostree", "#!/bin/sh\necho \"$*\" >> \"$RPMO_LOG\"\n[ -z \"$RPMO_FAIL\" ] || { echo boom >&2; exit 1; }\ncat \"$RPMO\"\n");
        // TPUT_SAYS: what it prints in place of the terminal's width
        t.stub("tput", "#!/bin/sh\necho \"$*\" >> \"$TPUT_LOG\"\n[ \"$1\" = cols ] && [ -n \"$TPUT_COLS\" ] || exit 1\necho \"${TPUT_SAYS:-$TPUT_COLS}\"\n");
        t.stub("lspci", "#!/bin/sh\n[ \"$*\" = -mm ] || exit 1\ncat \"$LSPCI_OUT\"\n");
        // the real cat, sed and awk, with a fixture for a file of this machine
        t.stub(
            "cat",
            &format!("#!/bin/sh\ncase \"$1\" in /sys/devices/virtual/dmi/id/*) [ -z \"$FAKE_DMI\" ] || exec {tools}/cat \"$FAKE_DMI/${{1##*/}}\" ;; esac\nexec {tools}/cat \"$@\"\n"),
        );
        t.stub(
            "sed",
            &format!("#!/bin/sh\n[ -z \"$FAKE_CPUINFO\" ] || [ \"$3\" != /proc/cpuinfo ] || exec {tools}/sed \"$1\" \"$2\" \"$FAKE_CPUINFO\"\nexec {tools}/sed \"$@\"\n"),
        );
        t.stub(
            "awk",
            &format!("#!/bin/sh\n[ -z \"$FAKE_MEMINFO\" ] || [ \"$2\" != /proc/meminfo ] || exec {tools}/awk \"$1\" \"$FAKE_MEMINFO\"\nexec {tools}/awk \"$@\"\n"),
        );
        t.stub("nproc", "#!/bin/sh\n[ -n \"$NPROC_OUT\" ] || exit 1\necho \"$NPROC_OUT\"\n");
        fs::write(t.p("manifest.json"), MANIFEST).unwrap();
        fs::write(t.p("deps.json"), DEPLOYMENTS).unwrap();
        fs::write(t.p("logo.ansi"), logo()).unwrap();
        fs::write(t.p("fx/lspci-none"), "").unwrap();
        t
    }

    fn p(&self, rel: &str) -> PathBuf {
        self.dir.join(rel)
    }

    fn s(&self, rel: &str) -> String {
        self.p(rel).to_string_lossy().into_owned()
    }

    fn stub(&self, name: &str, body: &str) {
        write_exe(&self.p("stub").join(name), body);
    }

    fn set(&mut self, k: &str, v: &str) {
        self.env.retain(|(a, _)| a != k);
        self.env.push((k.into(), v.into()));
    }

    fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.p(rel)).unwrap_or_default()
    }

    /// This machine's facts from fixtures: a Lenovo's DMI, a CPU with its
    /// trademarks, two GPUs and a display controller, 64 GB with 40 free.
    fn fake_host(&mut self) {
        fs::write(self.p("fx/dmi/product_name"), "83F5\n").unwrap();
        fs::write(self.p("fx/dmi/product_version"), "Legion Pro 7 16IAX10H\n").unwrap();
        fs::write(
            self.p("fx/cpuinfo"),
            "processor\t: 0\nmodel name\t: Intel(R) Core(TM) Ultra 9  275HX\nprocessor\t: 1\nmodel name\t: other\n",
        )
        .unwrap();
        fs::write(self.p("fx/meminfo"), "MemTotal:       65170000 kB\nMemFree:  100 kB\nMemAvailable:   40000000 kB\n").unwrap();
        fs::write(
            self.p("fx/lspci"),
            concat!(
                "00:02.0 \"VGA compatible controller\" \"Intel Corporation\" \"Arrow Lake-S [Intel Graphics]\" -r06 -p00 \"Lenovo\" \"Device 800f\"\n",
                "01:00.0 \"3D controller\" \"NVIDIA Corporation\" \"GB203M / GN22-X9 [GeForce RTX 5080 Max-Q]\" -ra1 -p00 \"Lenovo\" \"Device 800f\"\n",
                "02:00.0 \"Display controller\" \"AMD\" \"Plain name\" -r00 \"x\" \"y\"\n",
                "04:00.0 \"Audio device\" \"Intel\" \"Not a GPU [x]\" -r00 \"x\" \"y\"\n",
            ),
        )
        .unwrap();
        self.set("FAKE_DMI", &self.s("fx/dmi"));
        self.set("FAKE_CPUINFO", &self.s("fx/cpuinfo"));
        self.set("FAKE_MEMINFO", &self.s("fx/meminfo"));
        self.set("LSPCI_OUT", &self.s("fx/lspci"));
        self.set("NPROC_OUT", "24");
        self.set("XDG_CURRENT_DESKTOP", "pop:GNOME");
        self.set("XDG_SESSION_TYPE", "wayland");
    }

    fn cmd(&self, args: &[&str]) -> Command {
        let mut c = Command::new(BIN);
        c.args(args).env_clear();
        c.env("PATH", format!("{}:{}", self.s("stub"), self.s("tools")));
        c.env("HOME", self.s("home"));
        c.env("LANG", "C.UTF-8");
        c.env("PULSAR_SH", self.s("stub/no-bash-here"));
        c.env("JQ_LOG", self.s("jq.log"));
        c.env("RPMO_LOG", self.s("rpmo.log"));
        c.env("TPUT_LOG", self.s("tput.log"));
        c.env("RPMO", self.s("deps.json"));
        c.env("LSPCI_OUT", self.s("fx/lspci-none"));
        c.env("PULSAR_MANIFEST", self.s("manifest.json"));
        c.env("PULSAR_RELEASE_FILE", self.s("release"));
        c.env("PULSAR_LOGO", self.s("logo.ansi"));
        for (k, v) in &self.env {
            c.env(k, v);
        }
        c.current_dir(&self.dir);
        unsafe {
            c.pre_exec(|| {
                let none = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
                libc::setrlimit(libc::RLIMIT_CORE, &none);
                Ok(())
            });
        }
        c
    }

    fn run(&self, args: &[&str]) -> R {
        let o = self.cmd(args).stdin(Stdio::null()).output().unwrap();
        R {
            status: o.status.code().unwrap_or(-1),
            out: String::from_utf8_lossy(&o.stdout).into_owned(),
            err: String::from_utf8_lossy(&o.stderr).into_owned(),
        }
    }

    /// The command on a terminal `cols` wide (tput says so too): stdout as
    /// the pty gave it, its \r taken out.
    fn run_pty(&mut self, args: &[&str], cols: u16) -> R {
        self.set("TPUT_COLS", &cols.to_string());
        let (mut m, mut s) = (0, 0);
        let ws = libc::winsize { ws_row: 60, ws_col: cols, ws_xpixel: 0, ws_ypixel: 0 };
        let rc = unsafe { libc::openpty(&mut m, &mut s, std::ptr::null_mut(), std::ptr::null(), &ws) };
        assert_eq!(rc, 0, "openpty");
        unsafe {
            libc::fcntl(m, libc::F_SETFD, libc::FD_CLOEXEC);
            libc::fcntl(s, libc::F_SETFD, libc::FD_CLOEXEC);
        }
        let master = unsafe { File::from_raw_fd(m) };
        let slave = unsafe { File::from_raw_fd(s) };
        let mut c = self.cmd(args);
        c.stdin(Stdio::null()).stdout(slave.try_clone().unwrap()).stderr(Stdio::piped());
        let mut child = c.spawn().unwrap();
        drop(c);
        drop(slave);
        let mut out = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            match (&master).read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => out.extend_from_slice(&buf[..n]),
            }
        }
        let mut err = String::new();
        child.stderr.take().unwrap().read_to_string(&mut err).unwrap();
        let st = child.wait().unwrap();
        R { status: st.code().unwrap_or(-1), out: String::from_utf8_lossy(&out).replace('\r', ""), err }
    }
}

impl Drop for T {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

// ---------------------------------------------------------------------------
// manifest
// ---------------------------------------------------------------------------

#[test]
fn manifest_renders_every_key_with_its_value_on_the_same_line() {
    let t = T::new();
    let r = t.run(&["manifest"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert!(r.out.contains("44.20260805.0") && r.out.contains("scx_bpfland"), "{}", r.out);
    // the rows the image gives, in order, padded to the longest key
    assert!(r.out.starts_with(concat!(
        "image      pulsar (vanilla)\n",
        "release    26.9.1\n",
        "build      44.20260805.0\n",
        "base       fedora-silverblue:44\n",
        "built      2026-08-05T19:44:00Z\n",
        "kernel     7.1.5-201.fc44.x86_64\n",
    )), "{}", r.out);
    assert!(r.out.ends_with("scheduler  scx_bpfland\ngamescope  3.16.14-1.fc44\n"), "{}", r.out);
}

#[test]
fn manifest_shows_the_pulsar_release_beside_the_nightly_build() {
    let t = T::new();
    let r = t.run(&["manifest"]);
    assert_eq!(r.status, 0);
    assert!(r.out.lines().any(|l| l.starts_with("release") && l.ends_with("26.9.1")), "{}", r.out);
    assert!(r.out.lines().any(|l| l.starts_with("build") && l.ends_with("44.20260805.0")), "{}", r.out);
}

#[test]
fn manifest_lists_facts_not_other_commands_to_run() {
    let t = T::new();
    let r = t.run(&["manifest"]);
    assert_eq!(r.status, 0);
    for s in ["pulsar sbom", "pulsar attest", "gh attestation"] {
        assert!(!r.out.contains(s), "{s}: {}", r.out);
    }
}

#[test]
fn manifest_json_is_machine_readable_and_unstyled() {
    let mut t = T::new();
    let r = t.run_pty(&["manifest", "--json"], 120);
    assert_eq!(r.status, 0, "{}", r.all());
    assert!(r.out.contains("\"version\": \"44.20260805.0\""), "{}", r.out);
    assert!(!r.out.contains('\x1b'), "{}", r.out);
}

#[test]
fn manifest_json_carries_the_host_facts_the_rows_show() {
    let mut t = T::new();
    t.fake_host();
    let r = t.run(&["manifest", "--json"]);
    assert_eq!(r.status, 0, "{}", r.all());
    let host = r.out.split("\"host\": ").nth(1).expect("a host key");
    assert!(host.starts_with(concat!(
        "{\n",
        "    \"model\": \"Legion Pro 7 16IAX10H\",\n",
        "    \"cpu\": \"Intel Core Ultra 9 275HX\",\n",
        "    \"cpu_threads\": 24,\n",
        "    \"gpu\": [\n",
        "      \"Intel Graphics\",\n",
        "      \"GeForce RTX 5080 Max-Q\",\n",
        "      \"Plain name\"\n",
        "    ],\n",
        "    \"memory\": {\n",
        "      \"used_bytes\": 25774080000,\n",
        "      \"total_bytes\": 66734080000\n",
        "    },\n",
        "    \"session\": {\n",
        "      \"desktop\": \"GNOME\",\n",
        "      \"type\": \"wayland\"\n",
        "    },\n",
        "    \"uptime_s\": ",
    )), "{host}");
    // /proc/uptime is there on anything this runs on, and goes out as a number
    let up = host.split("\"uptime_s\": ").nth(1).unwrap();
    assert!(up.starts_with(|c: char| c.is_ascii_digit()), "{up}");
    // the facts went to jq as data: numbers raw, the GPUs as a list
    let log = t.read("jq.log");
    assert!(log.contains(r#""--argjson", "threads", "24", "--argjson", "used", "25170000", "--argjson", "total", "65170000""#), "{log}");
}

#[test]
fn deleting_the_host_key_leaves_exactly_the_baked_manifest() {
    // host is one key added to the baked document, never fields merged in
    let mut t = T::new();
    t.fake_host();
    let r = t.run(&["manifest", "--json"]);
    assert_eq!(r.status, 0, "{}", r.all());
    let (baked, host) = r.out.split_once(",\n  \"host\": ").expect("host last");
    assert_eq!(
        format!("{baked}\n}}\n"),
        concat!(
            "{\n  \"image\": \"pulsar\",\n  \"variant\": \"vanilla\",\n  \"release\": \"26.9.1\",\n",
            "  \"version\": \"44.20260805.0\",\n  \"base\": \"fedora-silverblue:44\",\n",
            "  \"built\": \"2026-08-05T19:44:00Z\",\n  \"kernel\": \"7.1.5-201.fc44.x86_64\",\n",
            "  \"components\": {\n    \"scheduler\": \"scx_bpfland\",\n    \"gamescope\": \"3.16.14-1.fc44\"\n  },\n",
            "  \"changelog_url\": \"https://example.invalid/changelog.json\",\n",
            "  \"attestation\": \"gh attestation verify oci://ghcr.io/x --owner y\"\n}\n"
        )
    );
    assert!(host.ends_with("}\n}\n"), "{host}");
    let log = t.read("jq.log");
    assert!(log.contains(&format!("\". + {{ host: $host }}\", \"{}\"]", t.s("manifest.json"))), "{log}");
}

#[test]
fn host_facts_never_contain_the_hostname() {
    // the rows identify the hardware, not the machine or its owner: this
    // output gets pasted into public bug reports
    let host = fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default().trim().to_string();
    if host.is_empty() {
        eprintln!("skip: no hostname to look for");
        return;
    }
    let mut t = T::new();
    t.set("LSPCI_OUT", "/proc/self/no-such-file");
    let r = t.run(&["manifest"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert!(!r.out.contains(&host), "{}", r.out);
    let r = t.run(&["manifest", "--json"]);
    assert!(!r.out.contains(&format!("\"{host}\"")), "{}", r.out);
}

#[test]
fn piped_output_carries_no_ansi_escapes() {
    let mut t = T::new();
    t.fake_host();
    let r = t.run(&["manifest"]);
    assert_eq!(r.status, 0);
    assert!(!r.out.contains('\x1b'), "{}", r.out);
    // and the terminal's width isn't asked for
    assert_eq!(t.read("tput.log"), "");
}

#[test]
fn a_missing_manifest_is_an_error_not_a_crash() {
    let mut t = T::new();
    t.set("PULSAR_MANIFEST", &t.s("nope.json"));
    let r = t.run(&["manifest"]);
    assert_eq!(r.status, 1);
    assert_eq!(r.err, format!("pulsar: no manifest at {} (image predates it, or was built without one)\n", t.s("nope.json")));
    assert_eq!(t.run(&["manifest", "--json"]).status, 1);
}

#[test]
fn manifest_key_column_is_measured_from_the_longest_key() {
    let mut t = T::new();
    t.fake_host();
    fs::write(t.p("manifest.json"), r#"{"image":"pulsar","version":"1","components":{"a":"x","scheduler_btf":"malformed"}}"#).unwrap();
    let r = t.run(&["manifest"]);
    assert_eq!(r.status, 0, "{}", r.all());
    // every value starts at the same column: the longest key and two spaces
    for l in r.out.lines() {
        assert_eq!(l.as_bytes()[13..15], *b"  ", "{l}");
        assert_ne!(l.as_bytes()[15], b' ', "{l}");
    }
    assert!(r.out.contains("\nscheduler_btf  malformed\n") && r.out.contains("\ngpu            Intel Graphics\n"), "{}", r.out);
}

#[test]
fn manifest_survives_a_key_longer_than_any_built_in_one() {
    let t = T::new();
    fs::write(t.p("manifest.json"), r#"{"image":"pulsar","components":{"an_absurdly_long_component_key":"v"}}"#).unwrap();
    let r = t.run(&["manifest"]);
    assert_eq!(r.status, 0);
    assert!(r.out.contains("an_absurdly_long_component_key  v"), "{}", r.out);
}

#[test]
fn a_corrupt_manifest_fails_loudly_instead_of_printing_nothing() {
    let t = T::new();
    fs::write(t.p("manifest.json"), "not json at all\n").unwrap();
    let r = t.run(&["manifest"]);
    assert_eq!(r.status, 1);
    assert_eq!(r.out, "");
    assert!(r.err.ends_with(&format!("pulsar: manifest at {} is not valid JSON\n", t.s("manifest.json"))), "{}", r.err);
    let r = t.run(&["manifest", "--json"]);
    assert_eq!(r.status, 1);
    assert!(r.err.ends_with("is not valid JSON\n"), "{}", r.err);
}

#[test]
fn the_art_is_pasted_at_its_own_width_with_no_margin_in_between() {
    // 38 columns of art, then the two spaces paste_logo adds, then the key
    let mut t = T::new();
    let r = t.run_pty(&["manifest"], 200);
    assert_eq!(r.status, 0, "{}", r.all());
    let first = plain(r.out.lines().next().unwrap());
    assert_eq!(first, format!("{}  image      pulsar (vanilla)", "#".repeat(38)));
    // the art is taller here: its last lines have nothing beside them
    assert_eq!(plain(r.out.lines().nth(18).unwrap()), format!("{}  ", "#".repeat(38)));
    // a shorter mark runs out first, and the readout goes on at its width
    fs::write(t.p("logo.ansi"), "\x1b[1m@@@@\x1b[0m\n\x1b[1m@@@@\x1b[0m\n").unwrap();
    let r = t.run_pty(&["manifest"], 200);
    let lines: Vec<String> = r.out.lines().map(plain).collect();
    assert_eq!(lines[1], "@@@@  release    26.9.1");
    assert_eq!(lines[2], "      build      44.20260805.0");
}

#[test]
fn a_terminal_too_narrow_for_the_art_gets_the_readout_alone() {
    // the art stays only while the values keep 24 columns: with this
    // manifest's 9-character key column the mark needs 75
    let mut t = T::new();
    let r = t.run_pty(&["manifest"], 40);
    assert!(plain(&r.out).starts_with("image      pulsar (vanilla)\n"), "{}", r.out);
    let r = t.run_pty(&["manifest"], 74);
    assert!(plain(&r.out).starts_with("image "), "{}", r.out);
    let r = t.run_pty(&["manifest"], 75);
    assert!(plain(&r.out).starts_with("#####"), "{}", r.out);
}

#[test]
fn the_trimmed_mark_is_drawn_on_terminals_the_untrimmed_one_lost() {
    let mut t = T::new();
    let r = t.run_pty(&["manifest"], 80);
    let first = plain(r.out.lines().next().unwrap());
    assert!(first.starts_with(&format!("{}  image", "#".repeat(38))), "{first}");
}

#[test]
fn manifest_draws_the_logo_when_asked_and_omits_it_when_told_not_to() {
    let mut t = T::new();
    t.set("LOGO", "always");
    let r = t.run(&["manifest"]);
    assert_eq!(r.status, 0);
    assert!(r.out.contains('\x1b'), "{}", r.out);
    assert!(plain(&r.out).starts_with(&format!("{}  image", "#".repeat(38))), "{}", r.out);
    // a flag beats the environment, and the last flag wins
    assert!(!t.run(&["manifest", "--no-logo"]).out.contains('\x1b'));
    t.set("LOGO", "never");
    let r = t.run(&["manifest"]);
    assert_eq!(r.status, 0);
    assert!(!r.out.contains('\x1b'), "{}", r.out);
    assert!(t.run(&["--no-logo", "manifest", "--logo"]).out.contains('\x1b'));
    // on a terminal, never means never
    let r = t.run_pty(&["manifest"], 200);
    assert!(plain(&r.out).starts_with("image "), "{}", r.out);
}

#[test]
fn the_logo_never_appears_in_piped_output() {
    let mut t = T::new();
    t.fake_host();
    let r = t.run(&["manifest"]);
    assert!(!r.out.contains('\x1b'));
    for l in r.out.lines() {
        assert!(l.starts_with(|c: char| c.is_ascii_lowercase()) && l.contains(' '), "not a key row: {l}");
    }
}

#[test]
fn commands_that_take_no_arguments_reject_them() {
    let t = T::new();
    let r = t.run(&["manifest", "extra"]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: 'manifest' takes no arguments (got: extra)\n"));
    let r = t.run(&["status", "now", "please"]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: 'status' takes no arguments (got: now please)\n"));
    assert_eq!(t.read("rpmo.log"), "");
    let r = t.run(&["manifest", "--help"]);
    assert_eq!((r.status, r.out.as_str()), (0, "  pulsar manifest          what is in this image, and what it runs on\n"));
}

#[test]
fn runs_with_no_home_at_all_the_way_a_system_service_starts_it() {
    let t = T::new();
    let o = t.cmd(&["manifest", "--json"]).env_remove("HOME").stdin(Stdio::null()).output().unwrap();
    assert_eq!(o.status.code(), Some(0), "{}", String::from_utf8_lossy(&o.stderr));
    let out = String::from_utf8_lossy(&o.stdout);
    assert!(out.contains("\"variant\""), "{out}");
    assert!(!String::from_utf8_lossy(&o.stderr).contains("unbound variable"));
}

#[test]
fn manifest_host_rows_sit_between_the_image_and_its_components() {
    let mut t = T::new();
    t.fake_host();
    let r = t.run(&["manifest"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert!(r.out.contains(concat!(
        "kernel     7.1.5-201.fc44.x86_64\n",
        "host       Legion Pro 7 16IAX10H\n",
        "cpu        Intel Core Ultra 9 275HX (24 threads)\n",
        "gpu        Intel Graphics\n",
        "gpu        GeForce RTX 5080 Max-Q\n",
        "gpu        Plain name\n",
        "memory     24.0 GiB / 62.2 GiB\n",
        "session    GNOME (wayland)\n",
        "uptime     ",
    )), "{}", r.out);
    // a placeholder is no name; without MemAvailable, the total alone
    fs::write(t.p("fx/dmi/product_version"), "Not Specified\n").unwrap();
    fs::write(t.p("fx/dmi/product_family"), "To Be Filled By O.E.M.\n").unwrap();
    fs::write(t.p("fx/meminfo"), "MemTotal:       65170000 kB\n").unwrap();
    t.set("XDG_CURRENT_DESKTOP", "");
    let r = t.run(&["manifest"]);
    assert!(r.out.contains("\nhost       83F5\n") && r.out.contains("\nmemory     62.2 GiB\nsession    wayland\n"), "{}", r.out);
    let r = t.run(&["manifest", "--json"]);
    assert!(r.out.contains("\"memory\": {\n      \"total_bytes\": 66734080000\n    },"), "{}", r.out);
}

#[test]
fn manifest_rows_a_machine_will_not_admit_to_are_dropped() {
    let mut t = T::new();
    t.set("FAKE_DMI", &t.s("fx/none"));
    t.set("FAKE_CPUINFO", &t.s("fx/none"));
    t.set("FAKE_MEMINFO", &t.s("fx/none"));
    let r = t.run(&["manifest"]);
    assert_eq!(r.status, 0, "{}", r.all());
    for k in ["host", "cpu", "gpu", "memory", "session", "?"] {
        assert!(!r.out.lines().any(|l| l.starts_with(k)), "{k}: {}", r.out);
    }
    let r = t.run(&["manifest", "--json"]);
    assert!(!r.out.contains("\"gpu\"") && !r.out.contains("\"memory\"") && !r.out.contains("\"cpu"), "{}", r.out);
}

#[test]
fn manifest_values_wrap_inside_their_column_on_a_terminal() {
    let mut t = T::new();
    fs::write(
        t.p("manifest.json"),
        r#"{"image":"p","components":{"notes":"one two three four five six seven eight nine ten eleven twelve","ref":"oci://ghcr.io/arclight-digital/pulsar-nvidia@sha256:0123456789abcdef0123456789abcdef"}}"#,
    )
    .unwrap();
    t.set("LOGO", "never");
    let r = t.run_pty(&["manifest"], 40);
    let p = plain(&r.out);
    // 40 columns less the key column ("kernel" and two spaces) is 32 for
    // the values
    assert!(p.contains("notes   one two three four five six\n        seven eight nine ten eleven\n        twelve\n"), "{p}");
    // a word longer than the column is left whole
    assert!(p.contains("ref     oci://ghcr.io/arclight-digital/pulsar-nvidia@sha256:0123456789abcdef0123456789abcdef\n"), "{p}");
    // a pipe wraps nothing
    assert!(t.run(&["manifest"]).out.contains("notes   one two three four five six seven eight nine ten eleven twelve\n"));
}

#[test]
fn manifest_on_a_terminal_colours_its_keys_and_closes_with_the_palette() {
    let mut t = T::new();
    t.set("LOGO", "never");
    let r = t.run_pty(&["manifest"], 120);
    assert!(r.out.starts_with("\x1b[36mimage      \x1b[0mpulsar (vanilla)\n"), "{:?}", r.out);
    assert!(r.out.ends_with(concat!(
        "\n\n\x1b[48;2;11;14;26m   \x1b[0m\x1b[48;2;36;31;61m   \x1b[0m\x1b[48;2;62;203;255m   \x1b[0m",
        "\x1b[48;2;143;168;255m   \x1b[0m\x1b[48;2;75;63;212m   \x1b[0m\x1b[48;2;233;237;247m   \x1b[0m\n"
    )), "{:?}", r.out);
    assert_eq!(t.read("tput.log"), "cols\n");
    // NO_COLOR: no colour, no palette, no width asked
    t.set("NO_COLOR", "1");
    let r = t.run_pty(&["manifest"], 120);
    assert!(!r.out.contains('\x1b') && r.out.ends_with("gamescope  3.16.14-1.fc44\n"), "{:?}", r.out);
}

// ---------------------------------------------------------------------------
// status (no bats cases: these are this file's own)
// ---------------------------------------------------------------------------

#[test]
fn status_lists_every_deployment_marked_booted_staged_or_pinned() {
    let t = T::new();
    let r = t.run(&["status"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert_eq!(
        r.out,
        concat!(
            "STATE    VERSION       IMAGE                                         PINNED\n",
            "booted   45.20261202.0 ghcr.io/arclight-digital/pulsar-nvidia:latest no\n",
            "staged   45.20261203.0 ghcr.io/arclight-digital/pulsar:45            yes\n",
            "-        44.20261101.0 fedora/44/x86_64/silverblue                   yes\n",
        )
    );
    assert_eq!(t.read("rpmo.log"), "status --json\n");
}

#[test]
fn status_json_is_the_fields_that_matter() {
    let t = T::new();
    let r = t.run(&["--json", "status"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert!(r.out.starts_with("{\n  \"deployments\": [\n    {\n      \"booted\": true,\n      \"version\": \"45.20261202.0\",\n"), "{}", r.out);
    assert!(r.out.contains("\"container-image-reference-digest\": \"sha256:abc\""), "{}", r.out);
    // rpm-ostree's other fields stay out
    assert!(!r.out.contains("\"id\"") && !r.out.contains("\"origin\"") && !r.out.contains("osname"), "{}", r.out);
}

#[test]
fn status_with_no_deployments_says_so() {
    let mut t = T::new();
    fs::write(t.p("none.json"), "{\"deployments\":[]}\n").unwrap();
    t.set("RPMO", &t.s("none.json"));
    let r = t.run(&["status"]);
    assert_eq!((r.status, r.out.as_str()), (0, "no deployments reported\n"));
    let r = t.run(&["status", "--json"]);
    assert_eq!((r.status, r.out.as_str()), (0, "{\n  \"deployments\": []\n}\n"));
}

#[test]
fn status_fails_when_it_cannot_read_the_deployments() {
    let mut t = T::new();
    t.set("RPMO_FAIL", "1");
    let r = t.run(&["status"]);
    // rpm-ostree's own words are not shown: the CLI's are
    assert_eq!((r.status, r.out.as_str(), r.err.as_str()), (1, "", "pulsar: could not read deployment status\n"));
    assert_eq!(t.run(&["status", "--json"]).status, 1);
    // output that isn't JSON: jq's error and its status
    t.set("RPMO_FAIL", "");
    fs::write(t.p("garbage.json"), "garbage\n").unwrap();
    t.set("RPMO", &t.s("garbage.json"));
    let r = t.run(&["status"]);
    assert_eq!((r.status, r.out.as_str()), (2, ""), "{}", r.all());
    assert!(r.err.contains("Cannot parse"), "{}", r.err);
}

#[test]
fn status_needs_rpm_ostree() {
    let t = T::new();
    fs::remove_file(t.p("stub/rpm-ostree")).unwrap();
    let r = t.run(&["status"]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: required tool not found: rpm-ostree\n"));
}

#[test]
fn status_truncates_the_image_only_on_a_terminal_too_narrow_for_it() {
    let mut t = T::new();
    let r = t.run_pty(&["status"], 60);
    assert_eq!(r.status, 0, "{}", r.all());
    // 60 columns: 8 state, 13 version, 6 pinned and the gaps leave the
    // image 30, its last three a "..."
    assert_eq!(
        r.out,
        concat!(
            "\x1b[1mSTATE    VERSION       IMAGE                          PINNED\x1b[0m\n",
            "booted   45.20261202.0 ghcr.io/arclight-digital/pu... no\n",
            "staged   45.20261203.0 ghcr.io/arclight-digital/pu... yes\n",
            "-        44.20261101.0 fedora/44/x86_64/silverblue    yes\n",
        )
    );
    // wide enough: whole; too narrow to leave 12: whole too
    assert!(t.run_pty(&["status"], 200).out.contains("pulsar-nvidia:latest no\n"));
    assert!(t.run_pty(&["status"], 40).out.contains("pulsar-nvidia:latest no\n"));
    // a pipe always gets the whole reference
    assert!(t.run(&["status"]).out.contains("pulsar-nvidia:latest no\n"));
}

#[test]
fn status_measures_in_characters_and_pads_in_bytes() {
    let mut t = T::new();
    fs::write(
        t.p("odd.json"),
        r#"{"deployments":[{"booted":true,"version":"vé","container-image-reference":"docker://ghcr.io/é-ü/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa:1"}]}"#,
    )
    .unwrap();
    t.set("RPMO", &t.s("odd.json"));
    let r = t.run_pty(&["status"], 60);
    assert_eq!(
        r.out,
        concat!(
            "\x1b[1mSTATE    VERSION IMAGE                                PINNED\x1b[0m\n",
            "booted   vé     ghcr.io/é-ü/aaaaaaaaaaaaaaaaaaaaa... no\n",
        ),
        "{:?}",
        r.out
    );
}

// ---------------------------------------------------------------------------
// the bash's own arithmetic, warnings and write errors (checked against bash
// 5.3)
// ---------------------------------------------------------------------------

#[test]
fn manifest_a_line_exactly_as_wide_as_the_column_stays_on_it() {
    let mut t = T::new();
    // the values' column is 32 at 40 columns: "one ... six abcd" is 32
    fs::write(t.p("manifest.json"), r#"{"image":"p","components":{"notes":"one two three four five six abcd efgh"}}"#).unwrap();
    t.set("LOGO", "never");
    let p = plain(&t.run_pty(&["manifest"], 40).out);
    assert!(p.contains("notes   one two three four five six abcd\n        efgh\n"), "{p}");
}

#[test]
fn status_tput_says_cols_and_arithmetic_reads_it_as_bash_does() {
    let mut t = T::new();
    // 060 is sixty to test and 48 to arithmetic: the image gets 18
    t.set("TPUT_SAYS", "060");
    let r = t.run_pty(&["status"], 60);
    assert_eq!(r.status, 0, "{}", r.all());
    assert!(r.out.contains("\nbooted   45.20261202.0 ghcr.io/arcligh... no\n"), "{:?}", r.out);
    // 08 is eight to test and no number to arithmetic: the run ends
    t.set("TPUT_SAYS", "08");
    let r = t.run_pty(&["status"], 60);
    assert_eq!((r.status, r.out.as_str(), r.err.as_str()), (1, "", "pulsar: 08: value too great for base (error token is \"08\")\n"));
    t.set("LOGO", "never");
    let r = t.run_pty(&["manifest"], 60);
    assert_eq!((r.status, r.out.as_str(), r.err.as_str()), (1, "", "pulsar: 08: value too great for base (error token is \"08\")\n"));
}

#[test]
fn status_and_manifest_warn_of_a_nul_byte_as_bash_does_once_a_substitution() {
    let mut t = T::new();
    let mut deps = DEPLOYMENTS.as_bytes().to_vec();
    deps.push(0);
    fs::write(t.p("nul.json"), deps).unwrap();
    t.set("RPMO", &t.s("nul.json"));
    let r = t.run(&["status"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert_eq!(r.err, "pulsar: warning: command substitution: ignored null byte in input\n");
    assert!(r.out.starts_with("STATE    VERSION"), "{}", r.out);
    // one in the image's name and one in a component's: the head and the rest
    fs::write(t.p("manifest.json"), r#"{"image":"pul\u0000sar","components":{"gamescope":"3.16\u0000.14"}}"#).unwrap();
    let r = t.run(&["manifest"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert_eq!(r.err, "pulsar: warning: command substitution: ignored null byte in input\n".repeat(2));
    assert!(r.out.contains("pulsar") && r.out.contains("gamescope  3.16.14\n") && !r.out.contains('\0'), "{:?}", r.out);
}

#[test]
fn status_a_jq_it_cannot_run_is_named_by_the_path_bash_found() {
    let t = T::new();
    fs::set_permissions(t.p("stub/jq"), fs::Permissions::from_mode(0o644)).unwrap();
    let r = t.run(&["status"]);
    assert_eq!((r.status, r.err.clone()), (126, format!("pulsar: {}: Permission denied\n", t.s("stub/jq"))));
}

#[test]
fn manifest_a_write_that_fails_is_printfs_and_a_long_one_says_so_twice() {
    let mut t = T::new();
    t.set("LOGO", "never");
    let full = || fs::OpenOptions::new().write(true).open("/dev/full").unwrap();
    let o = t.cmd(&["manifest"]).stdin(Stdio::null()).stdout(full()).output().unwrap();
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(String::from_utf8_lossy(&o.stderr), "pulsar: printf: write error: No space left on device\n");
    // rows longer than stdio's buffer: glibc writes them through, and bash's
    // printf reports that first
    let long = "x".repeat(5000);
    fs::write(t.p("manifest.json"), format!(r#"{{"image":"p","components":{{"notes":"{long}"}}}}"#)).unwrap();
    let o = t.cmd(&["manifest"]).stdin(Stdio::null()).stdout(full()).output().unwrap();
    assert_eq!(o.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&o.stderr),
        "pulsar: printf: No space left on device\npulsar: printf: write error: No space left on device\n"
    );
}

#[test]
fn manifest_a_logo_line_ends_at_a_nul_byte_as_mapfile_reads_it() {
    let mut t = T::new();
    fs::write(t.p("nul-logo"), b"ab\x00cd\nef\x00gh\n").unwrap();
    t.set("PULSAR_LOGO", &t.s("nul-logo"));
    let r = t.run(&["manifest", "--logo"]);
    assert_eq!((r.status, r.err.as_str()), (0, ""), "{}", r.all());
    let first = r.out.lines().next().unwrap_or("");
    assert!(first.starts_with("ab ") && !first.contains("cd"), "{:?}", r.out);
    assert!(r.out.lines().nth(1).unwrap_or("").starts_with("ef "), "{:?}", r.out);
}
