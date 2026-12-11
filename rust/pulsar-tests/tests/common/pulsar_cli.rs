//! Helpers for tests/pulsar.rs (the port of tests/pulsar.bats): the bats
//! file's setup, its `run`, its stand-ins, and the shell matching its
//! assertions used.
#![allow(dead_code)]

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

/// The checkout the tests read: PULSAR_TESTS_REPO, or the one this crate sits in.
pub fn repo() -> PathBuf {
    pulsar_tests::repo()
}

/// The harmless tools a case's PATH links to. Never the whole of /usr/bin:
/// a case can then only reach a system tool through a stand-in of its own,
/// and one it removes is "command not found", not the host's program.
const TOOLS: &[&str] = &[
    "bash", "sh", "env", "cat", "jq", "sed", "grep", "awk", "gawk", "head", "tail", "tr", "cut", "sort",
    "uniq", "wc", "date", "mkdir", "rmdir", "rm", "cp", "mv", "ln", "ls", "chmod", "stat", "readlink",
    "realpath", "dirname", "basename", "printf", "echo", "test", "[", "true", "false", "id", "uname",
    "mktemp", "touch", "find", "xargs", "tee", "seq", "sleep", "od", "numfmt", "getent", "whoami",
    "expr", "fold", "column", "paste", "comm", "diff", "cmp", "base64", "sha256sum", "md5sum", "tac",
    "nproc", "timeout", "flock", "python3", "install", "du", "sum", "fmt", "nl", "join", "iconv",
    "less", "more", "file", "hostname", "tput", "stty", "ps", "pgrep", "kill", "setsid", "nohup",
    "unshare", "tar", "gzip", "zcat", "xxd", "git", "mountpoint", "node", "sha512sum", "shellcheck",
];

static N: AtomicUsize = AtomicUsize::new(0);

/// the value `unset` leaves in T's variables: removed from the command's
const UNSET: &str = "\u{0}unset";

/// What `run` leaves: the exit status, stdout and stderr in one (less its
/// trailing newlines, as bats keeps it), and its non-empty lines.
pub struct Out {
    pub status: i32,
    pub output: String,
    pub lines: Vec<String>,
}

/// One case's world: bats' setup() for pulsar.bats.
pub struct T {
    /// BATS_TEST_TMPDIR
    pub dir: PathBuf,
    /// the CLI the case runs: PULSAR_CLI, a build of rust/pulsar-cli
    pub pulsar: String,
    /// the variables every command gets (the setup's exports)
    pub env: Vec<(String, String)>,
    /// folders put before the tools on PATH, newest first
    pub path_front: Vec<PathBuf>,
    tools: PathBuf,
}

impl T {
    pub fn new() -> T {
        let base = std::env::temp_dir();
        let n = N.fetch_add(1, Ordering::SeqCst);
        let dir = base.join(format!("pulsar-tests.{}.{}", std::process::id(), n));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("temp dir");
        let dir = dir.canonicalize().expect("temp dir");
        // PULSAR_CLI: the CLI these cases run, a build of rust/pulsar-cli.
        // There is no other (its bash went in 2026-12), so without one every
        // case fails, saying so.
        let pulsar = std::env::var("PULSAR_CLI").unwrap_or_default();
        assert!(
            !pulsar.is_empty(),
            "pulsar.bats runs the CLI: PULSAR_CLI=<a build of rust/pulsar-cli> (scripts/release-programs builds one)"
        );
        let mut env = Vec::new();
        let manifest = dir.join("manifest.json");
        fs::write(&manifest, MANIFEST).expect("manifest");
        env.push(("PULSAR_MANIFEST".to_string(), manifest.to_string_lossy().into_owned()));
        // the harmless tools, linked from wherever this system keeps them
        let tools = dir.join(".tools");
        fs::create_dir_all(&tools).expect("tools");
        let sys_path = std::env::var("PATH").unwrap_or_default();
        for t in TOOLS {
            for d in sys_path.split(':').filter(|d| !d.is_empty()) {
                let p = Path::new(d).join(t);
                if p.is_file() {
                    let _ = std::os::unix::fs::symlink(&p, tools.join(t));
                    break;
                }
            }
        }
        // curl: the changelog cases serve their file:// URLs; anything else
        // is a network the tests never reach
        write_exec(&tools.join("curl"), CURL);
        let mut t = T { dir, pulsar, env, path_front: Vec::new(), tools };
        // doctor's disk check and first-boot checks read fixtures, not the host
        t.stub_df(50, 100000000000);
        let state_dir = t.ps("pulsar-state");
        let apps_status = t.ps("flatpaks-status.json");
        let flatpak_cfg = t.ps("flatpak-repo-config");
        t.set("PULSAR_STATE_DIR", &state_dir);
        t.set("PULSAR_FLATPAKS_STATUS", &apps_status);
        t.set("PULSAR_FLATPAK_CONFIG", &flatpak_cfg);
        t
    }

    /// a path in the case's temp folder
    pub fn p(&self, rel: &str) -> PathBuf {
        self.dir.join(rel)
    }

    pub fn ps(&self, rel: &str) -> String {
        self.p(rel).to_string_lossy().into_owned()
    }

    /// the case's PATH: its stand-in folders, then the harmless tools
    pub fn path(&self) -> String {
        let mut parts: Vec<String> = self.path_front.iter().map(|p| p.to_string_lossy().into_owned()).collect();
        parts.push(self.tools.to_string_lossy().into_owned());
        parts.join(":")
    }

    /// export NAME=value for every command after
    pub fn set(&mut self, k: &str, v: &str) {
        self.env.retain(|(a, _)| a != k);
        self.env.push((k.to_string(), v.to_string()));
    }

    /// unset NAME for every command after
    pub fn unset(&mut self, k: &str) {
        self.env.retain(|(a, _)| a != k);
        self.env.push((k.to_string(), UNSET.to_string()));
    }

    pub fn get(&self, k: &str) -> String {
        self.env.iter().rev().find(|(a, _)| a == k).map(|(_, v)| v.clone()).filter(|v| v != UNSET).unwrap_or_default()
    }

    /// PATH="<dir>:$PATH"
    pub fn prepend_path(&mut self, d: &Path) {
        self.path_front.insert(0, d.to_path_buf());
    }

    /// stub_df <percent used> <free bytes>: what doctor's disk check sees
    pub fn stub_df(&mut self, pct: u32, free: u64) {
        let df = self.p("df");
        let body = format!(
            "#!/bin/sh\ncase \"$*\" in\n    *-B1*pcent,avail*) printf 'Use%%        Avail\\n %s%% %s\\n' \"{pct}\" \"{free}\" ;;\n    *) exit 1 ;;\nesac\n"
        );
        write_exec(&df, &body);
        self.set("PULSAR_DF", &df.to_string_lossy());
    }

    /// `run "$PULSAR" args...`
    pub fn run(&self, args: &[&str]) -> Out {
        self.run_env(&[], args)
    }

    /// `NAME=value ... run "$PULSAR" args...`
    pub fn run_env(&self, extra: &[(&str, &str)], args: &[&str]) -> Out {
        let mut a = vec![self.pulsar.as_str()];
        a.extend_from_slice(args);
        self.run_cmd(extra, &a)
    }

    /// `run <any command>`, with the case's PATH and variables
    pub fn run_cmd(&self, extra: &[(&str, &str)], argv: &[&str]) -> Out {
        let mut c = self.command(extra);
        c.arg("-c").arg("exec \"$@\" 2>&1").arg("run").args(argv);
        finish(c)
    }

    /// `run bash -c <script>` in the case's world: $PULSAR,
    /// $BATS_TEST_TMPDIR and the exports set
    pub fn sh(&self, extra: &[(&str, &str)], script: &str) -> Out {
        let mut c = self.command(extra);
        c.arg("-c").arg(format!("exec 2>&1\n{script}"));
        finish(c)
    }

    fn command(&self, extra: &[(&str, &str)]) -> Command {
        let bash = self.tools.join("bash");
        let mut c = Command::new(bash);
        for k in [
            "PULSAR_CLI",
            "PULSAR_SESSION_RECORD",
            "PULSAR_TTY",
            "PULSAR_SCRATCH",
            "PULSAR_AGENT_VIEW",
            "TMUX",
            "TMUX_PANE",
            "PULSAR_TESTS_REPO",
        ] {
            c.env_remove(k);
        }
        c.env("PATH", self.path());
        c.env("PULSAR", &self.pulsar);
        c.env("BATS_TEST_TMPDIR", &self.dir);
        for (k, v) in &self.env {
            if v == UNSET {
                c.env_remove(k);
            } else {
                c.env(k, v);
            }
        }
        for (k, v) in extra {
            c.env(k, v);
        }
        c.stdin(Stdio::null());
        c.current_dir(&self.dir);
        unsafe {
            c.pre_exec(|| {
                let r = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
                libc::setrlimit(libc::RLIMIT_CORE, &r);
                Ok(())
            });
        }
        c
    }

}

impl Drop for T {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn finish(mut c: Command) -> Out {
    let o = c.output().expect("run");
    let status = o.status.code().unwrap_or_else(|| 128 + std::os::unix::process::ExitStatusExt::signal(&o.status).unwrap_or(0));
    let mut output = String::from_utf8_lossy(&o.stdout).into_owned();
    output.push_str(&String::from_utf8_lossy(&o.stderr));
    while output.ends_with('\n') {
        output.pop();
    }
    let lines = output.split('\n').filter(|l| !l.is_empty()).map(String::from).collect();
    Out { status, output, lines }
}

/// write an executable file
pub fn write_exec(p: &Path, body: &str) {
    if let Some(d) = p.parent() {
        fs::create_dir_all(d).expect("mkdir");
    }
    fs::write(p, body).expect("write");
    fs::set_permissions(p, fs::Permissions::from_mode(0o755)).expect("chmod");
}

pub fn read(p: &Path) -> String {
    fs::read_to_string(p).unwrap_or_default()
}

/// bash's [[ s == pattern ]]: * and ? and [...], the rest literal
pub fn glob(pat: &str, s: &str) -> bool {
    let p: Vec<char> = pat.chars().collect();
    let t: Vec<char> = s.chars().collect();
    fn m(p: &[char], t: &[char]) -> bool {
        if p.is_empty() {
            return t.is_empty();
        }
        match p[0] {
            '*' => (0..=t.len()).any(|i| m(&p[1..], &t[i..])),
            '?' => !t.is_empty() && m(&p[1..], &t[1..]),
            '[' => {
                if let Some(end) = p.iter().skip(2).position(|&c| c == ']').map(|i| i + 2) {
                    if t.is_empty() {
                        return false;
                    }
                    let set = &p[1..end];
                    let (neg, set) = if set.first() == Some(&'!') || set.first() == Some(&'^') { (true, &set[1..]) } else { (false, set) };
                    let mut hit = false;
                    let mut i = 0;
                    while i < set.len() {
                        if i + 2 < set.len() && set[i + 1] == '-' {
                            if set[i] <= t[0] && t[0] <= set[i + 2] {
                                hit = true;
                            }
                            i += 3;
                        } else {
                            if set[i] == t[0] {
                                hit = true;
                            }
                            i += 1;
                        }
                    }
                    hit != neg && m(&p[end + 1..], &t[1..])
                } else {
                    !t.is_empty() && t[0] == '[' && m(&p[1..], &t[1..])
                }
            }
            c => !t.is_empty() && t[0] == c && m(&p[1..], &t[1..]),
        }
    }
    m(&p, &t)
}

/// `[[ "$output" == *"needle"* ]]`
pub fn has(s: &str, needle: &str) -> bool {
    s.contains(needle)
}

/// parse JSON, failing the case on anything else
pub fn json(s: &str) -> serde_json::Value {
    serde_json::from_str(s).unwrap_or_else(|e| panic!("not JSON ({e}): {s}"))
}

/// A doctor check out of doctor --json: "<status> <summary><sep><detail>"
pub fn check_line(out: &str, id: &str, sep: &str) -> String {
    let v = json(out);
    let mut r = Vec::new();
    for c in v["checks"].as_array().cloned().unwrap_or_default() {
        if c["id"] == id {
            let s = |k: &str| c[k].as_str().unwrap_or("").to_string();
            r.push(format!("{} {}{}{}", s("status"), s("summary"), sep, s("detail")));
        }
    }
    r.join("\n")
}

/// A doctor check's status out of doctor --json
pub fn check_status(out: &str, id: &str) -> String {
    let v = json(out);
    let mut r = Vec::new();
    for c in v["checks"].as_array().cloned().unwrap_or_default() {
        if c["id"] == id {
            r.push(c["status"].as_str().unwrap_or("").to_string());
        }
    }
    r.join("\n")
}

/// `id -u`
pub fn uid() -> u32 {
    unsafe { libc::getuid() }
}

pub const MANIFEST: &str = r#"{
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

impl T {
    /// the stand-in folder (bats' $STUB), on PATH from its first use
    pub fn stub_dir(&mut self) -> PathBuf {
        let d = self.p("stub");
        if !d.is_dir() {
            fs::create_dir_all(&d).expect("stub");
        }
        if !self.path_front.contains(&d) {
            self.prepend_path(&d);
        }
        d
    }

    /// stub_ostree <status json>: rpm-ostree prints it for `status`, and
    /// both it and bootc echo the argv they were handed
    pub fn stub_ostree(&mut self, status: &str) {
        let s = self.stub_dir();
        fs::write(self.p("status.json"), status).expect("status.json");
        write_exec(
            &s.join("rpm-ostree"),
            &format!("#!/bin/sh\n[ \"$1\" = status ] && exec cat \"{}\"\necho \"rpm-ostree $*\"\n", self.ps("status.json")),
        );
        write_exec(&s.join("bootc"), "#!/bin/sh\necho \"bootc $*\"\n");
    }

    /// as_root: the CLI in an unprivileged user namespace where it is root;
    /// None (a skip) where the system forbids one
    pub fn as_root(&self, args: &[&str]) -> Option<Out> {
        let path = format!("PATH={}", self.path());
        let man = format!("PULSAR_MANIFEST={}", self.get("PULSAR_MANIFEST"));
        let mut a: Vec<&str> = Vec::new();
        if uid() != 0 {
            if self.run_cmd(&[], &["unshare", "-r", "true"]).status != 0 {
                pulsar_tests::skip("no unprivileged user namespaces");
                return None;
            }
            a.extend(["unshare", "-r"]);
        }
        a.extend(["env", path.as_str(), man.as_str(), self.pulsar.as_str()]);
        a.extend_from_slice(args);
        Some(self.run_cmd(&[], &a))
    }

    /// stub_skopeo <digest> <version>: what the tag resolves to
    pub fn stub_skopeo(&mut self, digest: &str, version: &str) {
        let s = self.stub_dir();
        fs::write(
            self.p("inspect.json"),
            format!("{{\"Digest\":\"{digest}\",\"Labels\":{{\"org.opencontainers.image.version\":\"{version}\"}}}}"),
        )
        .expect("inspect.json");
        write_exec(
            &s.join("skopeo"),
            &format!("#!/bin/sh\n[ \"$1\" = inspect ] && exec cat \"{}\"\nexit 1\n", self.ps("inspect.json")),
        );
    }

    /// stub_notify: notify-send, systemd-run, systemctl and
    /// gnome-session-quit, logged and never real
    pub fn stub_notify(&mut self) {
        let s = self.stub_dir();
        let nl = self.ps("notify.log");
        let al = self.ps("action.log");
        let tmp = self.dir.to_string_lossy().into_owned();
        fs::write(&nl, "").expect("notify.log");
        fs::write(&al, "").expect("action.log");
        write_exec(
            &s.join("notify-send"),
            &format!("#!/bin/sh\necho \"$*\" >> \"{nl}\"\ncase \"$*\" in *--action=*) [ -z \"${{NOTIFY_ACTION:-}}\" ] || echo \"$NOTIFY_ACTION\" ;; esac\n"),
        );
        write_exec(&s.join("systemd-run"), "#!/bin/sh\nwhile [ \"$#\" -gt 0 ] && [ \"$1\" != -- ]; do shift; done\nshift\nexec \"$@\"\n");
        write_exec(
            &s.join("systemctl"),
            &format!(
                "#!/bin/sh\necho \"systemctl $*\" >> \"{al}\"\ncase \"$1\" in\n    is-enabled) if [ -e \"{tmp}/auto-enabled\" ]; then echo enabled; else echo disabled; fi ;;\n    start) [ -z \"${{STAGE_TO:-}}\" ] || cp \"$STAGE_TO\" \"{tmp}/status.json\"\n           [ -z \"${{STAGE_FAILS:-}}\" ] || {{ echo \"$STAGE_FAILS\" >&2; exit 1; }} ;;\nesac\n"
            ),
        );
        write_exec(&s.join("gnome-session-quit"), &format!("#!/bin/sh\necho \"gnome-session-quit $*\" >> \"{al}\"\n"));
        let st = self.ps("state");
        self.set("PULSAR_UPDATE_STATE", &st);
    }

    /// fake_verify_env: a booted tagged ghcr ref and a cosign that accepts
    /// what $COSIGN_OK names, with bundles as $COSIGN_BUNDLE says
    pub fn fake_verify_env(&mut self) {
        let bin = self.p("bin");
        write_exec(
            &bin.join("rpm-ostree"),
            "#!/bin/sh\necho '{\"deployments\":[{\"booted\":true,\"container-image-reference\":\"ostree-unverified-registry:ghcr.io/x/pulsar-nvidia:latest\",\"container-image-reference-digest\":\"sha256:abc\"}]}'\n",
        );
        write_exec(&bin.join("cosign"), COSIGN);
        self.prepend_path(&bin);
        let log = self.ps("cosign.log");
        self.set("COSIGN_LOG", &log);
        let key = self.ps("pulsar.pub");
        fs::write(&key, "key\n").expect("key");
        self.set("PULSAR_COSIGN_KEY", &key);
    }
}

const COSIGN: &str = r#"#!/bin/sh
echo "$*" >> "$COSIGN_LOG"
bare='{"Base64Signature":"c2ln","Payload":"e30=","Cert":null,"Chain":null,"Bundle":null,"RFC3161Timestamp":null}'
bundled='{"Base64Signature":"c2ln","Payload":"e30=","Cert":null,"Chain":null,"Bundle":{"SignedEntryTimestamp":"c2V0","Payload":{"body":"e30=","integratedTime":1759500000,"logIndex":1,"logID":"x"}},"RFC3161Timestamp":null}'
critical='"critical":{"identity":{"docker-reference":"ghcr.io/x/pulsar-nvidia"},"image":{"docker-manifest-digest":"sha256:abc"},"type":"cosign container image signature"}'
case "$1" in
download)
    [ "${COSIGN_DOWNLOAD:-ok}" = ok ] || { echo "Error: GET https://ghcr.io: connection refused" >&2; exit 1; }
    case "${COSIGN_BUNDLE:-none}" in
        none) echo "$bare" ;;
        other) echo "$bundled"; echo "$bare" ;;
        *) echo "$bundled" ;;
    esac
    exit 0 ;;
esac
case "$*" in
*insecure-ignore-tlog*)
    [ "$COSIGN_OK" = logged ] || [ "$COSIGN_OK" = key ] || exit 1
    case "${COSIGN_BUNDLE:-none}" in
        none|unreported) echo "[{${critical},\"optional\":null}]" ;;
        *) echo "[{${critical},\"optional\":{\"Bundle\":{\"SignedEntryTimestamp\":\"c2V0\"}}}]" ;;
    esac ;;
*) [ "$COSIGN_OK" = logged ] ;;
esac
"#;

/// a curl that fetches file:// URLs (to -o FILE, or stdout) and fails any
/// other, as an offline machine's would
const CURL: &str = r#"#!/bin/sh
url=""; out=""
while [ "$#" -gt 0 ]; do
    case "$1" in
        -o|--output) out="$2"; shift ;;
        file://*) url="$1" ;;
        http://*|https://*) echo "curl: (6) Could not resolve host" >&2; exit 6 ;;
    esac
    shift
done
[ -n "$url" ] || { echo "curl: no URL" >&2; exit 2; }
f="${url#file://}"
[ -r "$f" ] || { echo "curl: (37) Couldn't open file $f" >&2; exit 37; }
if [ -n "$out" ]; then cat "$f" > "$out"; else cat "$f"; fi
"#;

pub const CLEAN_STATUS: &str = r#"{"deployments":[{"booted":true,"version":"44.1","pinned":false}]}"#;
pub const LAYERED_STATUS: &str = r#"{"deployments":[{"booted":true,"version":"44.1",
  "requested-packages":["1password"],
  "requested-local-packages":["some-local-1.0.rpm"],
  "requested-base-removals":["firefox"]}]}"#;
pub const CHECK_STATUS: &str = r#"{"deployments":[{"booted":true,"version":"44.1",
  "container-image-reference":"ostree-unverified-registry:ghcr.io/x/pulsar:latest",
  "container-image-reference-digest":"sha256:aaa"}]}"#;
pub const CHECK_LAYERED: &str = r#"{"deployments":[{"booted":true,"version":"44.1",
  "requested-packages":["1password"],
  "container-image-reference":"ostree-unverified-registry:ghcr.io/x/pulsar:latest",
  "container-image-reference-digest":"sha256:aaa"}]}"#;
pub const CHECK_STAGED: &str = r#"{"deployments":[
  {"staged":true,"version":"44.2","container-image-reference-digest":"sha256:bbb"},
  {"booted":true,"version":"44.1",
   "container-image-reference":"ostree-unverified-registry:ghcr.io/x/pulsar:latest",
   "container-image-reference-digest":"sha256:aaa"}]}"#;

/// How many lines a file has
pub fn line_count(p: &Path) -> usize {
    read(p).matches('\n').count()
}

/// a file of the checkout, read
pub fn repo_file(rel: &str) -> String {
    fs::read_to_string(repo().join(rel)).unwrap_or_else(|e| panic!("{rel}: {e}"))
}

/// the lines between `start` (a line starting so) and the first `end` line
/// after it, both included
pub fn lines_from_through(text: &str, start: &str, end: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut on = false;
    for l in text.split('\n') {
        if !on && l.starts_with(start) {
            on = true;
        }
        if on {
            out.push(l.to_string());
            if l.starts_with(end) && out.len() > 1 {
                on = false;
            }
        }
    }
    out
}

/// tests/image-steps.bash's image_system_units / image_global_units: the
/// units build/pulsar-build's finish step enables
pub fn image_units(which: &str) -> Vec<String> {
    let f = repo_file("build/pulsar-build/src/steps/finish.rs");
    let mut r = Vec::new();
    for l in lines_from_through(&f, &format!("const {which}: "), "];") {
        let mut rest = l.as_str();
        while let Some(i) = rest.find("u(\"") {
            let s = &rest[i + 3..];
            if let Some(j) = s.find('"') {
                if j > 0 {
                    r.push(s[..j].to_string());
                }
                rest = &s[j..];
            } else {
                break;
            }
        }
    }
    r
}

/// strip the colour escapes: sed $'s/\033\\[[0-9;]*m//g'
pub fn strip_ansi(s: &str) -> String {
    let b: Vec<char> = s.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == '\x1b' && i + 1 < b.len() && b[i + 1] == '[' {
            let mut j = i + 2;
            while j < b.len() && (b[j].is_ascii_digit() || b[j] == ';') {
                j += 1;
            }
            if j < b.len() && b[j] == 'm' {
                i = j + 1;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    out
}

/// Whether a file holds the text
pub fn file_has(p: &Path, needle: &str) -> bool {
    read(p).split('\n').any(|l| l.contains(needle))
}

/// Whether a file has a line that is exactly this
pub fn file_has_line(p: &Path, line: &str) -> bool {
    read(p).split('\n').any(|l| l == line)
}

pub const CHECK_NVIDIA: &str = r#"{"deployments":[{"booted":true,"version":"44.1",
  "container-image-reference":"ostree-unverified-registry:ghcr.io/x/pulsar-nvidia:latest",
  "container-image-reference-digest":"sha256:aaa"}]}"#;

impl T {
    /// stub_skopeo_pair <nv digest> <nv version> <vanilla digest> <vanilla
    /// version>: skopeo answering per image, logging each one asked about
    pub fn stub_skopeo_pair(&mut self, nd: &str, nv: &str, vd: &str, vv: &str) {
        let s = self.stub_dir();
        let log = self.ps("skopeo.log");
        fs::write(&log, "").expect("skopeo.log");
        let lbl = |d: &str, v: &str| format!("{{\"Digest\":\"{d}\",\"Labels\":{{\"org.opencontainers.image.version\":\"{v}\"}}}}");
        fs::write(self.p("nv.json"), lbl(nd, nv)).expect("nv.json");
        fs::write(self.p("van.json"), lbl(vd, vv)).expect("van.json");
        write_exec(
            &s.join("skopeo"),
            &format!(
                "#!/bin/sh\nfor a in \"$@\"; do last=\"$a\"; done\necho \"$last\" >> \"{log}\"\ncase \"$last\" in\n    *pulsar-nvidia:latest) exec cat \"{nvj}\" ;;\n    *pulsar:latest)        exec cat \"{vanj}\" ;;\nesac\nexit 1\n",
                nvj = self.ps("nv.json"),
                vanj = self.ps("van.json")
            ),
        );
    }

    /// held_changelog <vanilla digest> [reason]: the published changelog,
    /// with nvidia held for the reason, and the manifest pointing at it
    pub fn held_changelog(&self, d: &str, reason: &str) {
        let cl = self.p("cl.json");
        let mut v = serde_json::json!({
            "generated": "2026-11-12T03:00:00Z",
            "to": {"ref": format!("ghcr.io/x/pulsar@{d}"), "digest": d},
            "summary": {"upgraded": 0, "added": 0, "removed": 0}
        });
        if !reason.is_empty() {
            v["held"] = serde_json::json!({"nvidia": reason});
        }
        fs::write(&cl, v.to_string()).expect("cl.json");
        let mp = self.get("PULSAR_MANIFEST");
        let mut m = json(&read(Path::new(&mp)));
        m["changelog_url"] = serde_json::Value::String(format!("file://{}", cl.to_string_lossy()));
        fs::write(&mp, serde_json::to_string_pretty(&m).expect("json")).expect("manifest");
    }

    /// bg_env <digest> <version>: a registry answer, a power-supply folder
    /// and NetworkManager's metered verdict (busctl)
    pub fn bg_env(&mut self, d: &str, v: &str) {
        self.stub_skopeo(d, v);
        fs::create_dir_all(self.p("power")).expect("power");
        let s = self.stub_dir();
        write_exec(&s.join("busctl"), &format!("#!/bin/sh\necho \"u $(cat \"{}\" 2>/dev/null || echo 4)\"\n", self.ps("metered")));
    }

    /// supply <name> <type> <online>
    pub fn supply(&self, name: &str, ty: &str, online: &str) {
        let d = self.p("power").join(name);
        fs::create_dir_all(&d).expect("supply");
        fs::write(d.join("type"), format!("{ty}\n")).expect("type");
        fs::write(d.join("online"), format!("{online}\n")).expect("online");
    }

    /// bg_root: `update --background` as root in a user namespace
    pub fn bg_root(&self) -> Option<Out> {
        let path = format!("PATH={}", self.path());
        let man = format!("PULSAR_MANIFEST={}", self.get("PULSAR_MANIFEST"));
        let pw = format!("PULSAR_POWER_SUPPLY_DIR={}", self.ps("power"));
        let mut a: Vec<&str> = Vec::new();
        if uid() != 0 {
            if self.run_cmd(&[], &["unshare", "-r", "true"]).status != 0 {
                pulsar_tests::skip("no unprivileged user namespaces");
                return None;
            }
            a.extend(["unshare", "-r"]);
        }
        a.extend(["env", path.as_str(), man.as_str(), pw.as_str(), self.pulsar.as_str(), "update", "--background"]);
        Some(self.run_cmd(&[], &a))
    }

    /// stub_gamemode_env <account groups> <session groups>: getent and id
    /// stand-ins, gamemode's ini files, a home and the limits grant, never
    /// the machine's own. GM_GROUP_EXISTS (default 1) as set before.
    pub fn stub_gamemode_env(&mut self, db: &str, session: &str) {
        let s = self.stub_dir();
        self.set("DB_GROUPS", db);
        self.set("SESSION_GROUPS", session);
        if self.get("GM_GROUP_EXISTS").is_empty() {
            self.set("GM_GROUP_EXISTS", "1");
        }
        write_exec(
            &s.join("getent"),
            "#!/bin/sh\nif [ \"$1\" = passwd ]; then\n    [ \"$2\" = proto ] && printf 'proto:x:1000:1000::%s:/bin/bash\\n' \"$GM_HOME\"\n    exit 0\nfi\n[ \"$1\" = group ] || exit 0\n[ \"${GM_GROUP_EXISTS}\" = 1 ] || exit 2\nprintf 'gamemode:x:983:\\n'\n",
        );
        write_exec(
            &s.join("id"),
            "#!/bin/sh\ncase \"$1\" in\n    -u)  echo 1000 ;;\n    -un) echo proto ;;\n    -nG) if [ -n \"$2\" ]; then echo \"$DB_GROUPS\"; else echo \"$SESSION_GROUPS\"; fi ;;\n    *)   exit 1 ;;\nesac\n",
        );
        let di = self.ps("usr-gamemode.ini");
        fs::write(&di, "[general]\nrenice=0\nigpu_power_threshold=0.3\n").unwrap();
        self.set("PULSAR_GAMEMODE_DEFAULT_INI", &di);
        let gi = self.ps("gamemode.ini");
        fs::write(&gi, "[general]\nigpu_power_threshold=-1\nrenice=10\n").unwrap();
        self.set("PULSAR_GAMEMODE_INI", &gi);
        let home = self.ps("gmhome");
        fs::create_dir_all(format!("{home}/.config")).unwrap();
        self.set("GM_HOME", &home);
        self.set("HOME", &home);
        self.unset("XDG_CONFIG_HOME");
        let ld = self.ps("limits.d");
        let lc = self.ps("limits.conf");
        fs::create_dir_all(&ld).unwrap();
        fs::write(&lc, "").unwrap();
        fs::write(format!("{ld}/10-gamemode.conf"), "@gamemode - nice -10\n").unwrap();
        self.set("PULSAR_LIMITS_DIR", &ld);
        self.set("PULSAR_LIMITS_CONF", &lc);
        self.unset("SUDO_USER");
    }

    /// `"$PULSAR" doctor --json | jq -r '.checks[] | select(.id==ID) |
    /// .status + " " + .summary + " " + .detail'`, with NAME=value before it
    pub fn check_of(&self, extra: &[(&str, &str)], id: &str) -> String {
        let o = self.run_env(extra, &["doctor", "--json"]);
        check_line(&o.output, id, " ")
    }

    /// stub_mangohud <extension branches> <Steam's runtime> <pinned branch>
    pub fn stub_mangohud(&mut self, ext: &str, steam: &str, pin: &str) {
        let s = self.stub_dir();
        self.set("EXT_BRANCHES", ext);
        self.set("STEAM_RUNTIME", steam);
        let list = self.ps("flatpaks.list");
        let mut l = String::from("# a comment naming the id, which must not be parsed as an entry\n# org.freedesktop.Platform.VulkanLayer.MangoHud//99.99\ncom.valvesoftware.Steam\n");
        if !pin.is_empty() {
            l.push_str(&format!("org.freedesktop.Platform.VulkanLayer.MangoHud//{pin}\n"));
        }
        fs::write(&list, l).unwrap();
        self.set("PULSAR_FLATPAKS_LIST", &list);
        write_exec(&s.join("flatpak"), MANGOHUD_FLATPAK);
    }
}

const MANGOHUD_FLATPAK: &str = r#"#!/bin/sh
only_apps=0
for a in "$@"; do [ "$a" = "--app" ] && only_apps=1; done
if [ "$only_apps" = 1 ]; then
    [ -n "$STEAM_RUNTIME" ] && \
        printf 'com.valvesoftware.Steam\torg.freedesktop.Platform/x86_64/%s\n' "$STEAM_RUNTIME"
    printf 'com.github.tchx84.Flatseal\torg.freedesktop.Platform/x86_64/25.08\n'
    exit 0
fi
printf 'org.freedesktop.Platform\t25.08\n'
for b in $EXT_BRANCHES; do
    printf 'org.freedesktop.Platform.VulkanLayer.MangoHud\t%s\n' "$b"
done
exit 0
"#;

/// manifest_first_line's terminal: runs `pulsar manifest` on a pty of the
/// given width and prints what it drew
pub const PTY_PY: &str = r#"
import os, pty, sys, fcntl, termios, struct, select
cols, pulsar = int(sys.argv[1]), sys.argv[2]
pid, fd = pty.fork()
if pid == 0:
    os.execvp(pulsar, [pulsar, "manifest"])
fcntl.ioctl(fd, termios.TIOCSWINSZ, struct.pack("HHHH", 60, cols, 0, 0))
buf = b""
while True:
    try:
        r, _, _ = select.select([fd], [], [], 20)
        if not r:
            break
        d = os.read(fd, 65536)
        if not d:
            break
        buf += d
    except OSError:
        break
os.waitpid(pid, 0)
sys.stdout.write(buf.decode("utf-8", "replace"))
"#;

impl T {
    /// manifest_first_line <cols>: the first line `pulsar manifest` draws on
    /// a terminal that wide, colour escapes and CR stripped
    pub fn manifest_first_line(&self, cols: &str) -> String {
        let logo = repo().join("system_files/usr/share/pulsar").to_string_lossy().into_owned();
        let o = self.run_cmd(
            &[("TERM", "xterm-256color"), ("PULSAR_LOGO_DIR", &logo)],
            &["python3", "-c", PTY_PY, cols, &self.pulsar],
        );
        let first = o.output.split('\n').next().unwrap_or("").to_string();
        let s = strip_ansi(&first);
        s.strip_suffix('\r').unwrap_or(&s).to_string()
    }

    /// The manifest's variant, set to V
    pub fn set_variant(&self, v: &str) {
        let mp = self.get("PULSAR_MANIFEST");
        let mut m = json(&read(Path::new(&mp)));
        m["variant"] = serde_json::Value::String(v.to_string());
        fs::write(&mp, serde_json::to_string_pretty(&m).expect("json")).expect("manifest");
    }

    /// stub_gl <installed runtimes, space separated>: an nvidia-open image
    /// on driver 615.71.09, module loaded, flatpak's run and install folders
    pub fn stub_gl(&mut self, runtimes: &str) {
        let s = self.stub_dir();
        self.set_variant("nvidia-open");
        let vf = self.ps("nvidia-version");
        fs::write(&vf, "615.71.09\n").unwrap();
        self.set("PULSAR_NVIDIA_VERSION_FILE", &vf);
        let pm = self.ps("modules");
        fs::write(&pm, "nvidia 1 0 - Live 0x0\n").unwrap();
        self.set("PULSAR_PROC_MODULES", &pm);
        let run = self.ps("run");
        self.set("PULSAR_FLATPAK_RUN", &run);
        let roots = self.ps("flatpak");
        self.set("PULSAR_FLATPAK_ROOTS", &roots);
        self.set("GL_RUNTIMES", runtimes);
        fs::create_dir_all(&run).unwrap();
        fs::write(self.p("ps"), "").unwrap();
        write_exec(
            &s.join("flatpak"),
            &format!("#!/bin/sh\ncase \"$1\" in\n    list) printf '%s\\n' $GL_RUNTIMES ;;\n    ps)   cat \"{}\" ;;\nesac\nexit 0\n", self.ps("ps")),
        );
    }

    /// deploy <GL|GL32> <commit>: the commit exists on disk
    pub fn deploy(&self, gl: &str, commit: &str) {
        fs::create_dir_all(format!(
            "{}/runtime/org.freedesktop.Platform.{gl}.nvidia-615-71-09/x86_64/1.4/{commit}",
            self.get("PULSAR_FLATPAK_ROOTS")
        ))
        .unwrap();
    }

    /// instance <id> <app> <extensions...>: a running instance holding these
    /// name=commit extensions
    pub fn instance(&self, id: &str, app: &str, exts: &[&str]) {
        let d = format!("{}/{id}", self.get("PULSAR_FLATPAK_RUN"));
        fs::create_dir_all(&d).unwrap();
        fs::write(format!("{d}/info"), format!("[Application]\nname={app}\n\n[Instance]\nruntime-extensions={}\n", exts.join(";"))).unwrap();
        let mut ps = read(&self.p("ps"));
        ps.push_str(&format!("{id}\t{app}\n"));
        fs::write(self.p("ps"), ps).unwrap();
    }

    /// stub_bin <name> <script>: one stand-in, on PATH
    pub fn stub_bin(&mut self, name: &str, body: &str) {
        let s = self.stub_dir();
        write_exec(&s.join(name), body);
    }

    /// pci_fixture <"vendor class" lines>
    pub fn pci_fixture(&mut self, devs: &str) {
        let pci = self.ps("pci");
        self.set("PULSAR_SYS_PCI", &pci);
        let _ = fs::remove_dir_all(&pci);
        fs::create_dir_all(&pci).unwrap();
        let mut i = 0;
        for l in devs.split('\n') {
            let mut f = l.split_whitespace();
            let (Some(v), c) = (f.next(), f.next().unwrap_or("")) else { continue };
            let d = format!("{pci}/0000:00:0{i}.0");
            fs::create_dir_all(&d).unwrap();
            fs::write(format!("{d}/vendor"), format!("{v}\n")).unwrap();
            fs::write(format!("{d}/class"), format!("{c}\n")).unwrap();
            i += 1;
        }
    }

    /// no_module_nvidia_image: nvidia-open, no module loaded
    pub fn no_module_nvidia_image(&mut self) {
        self.set_variant("nvidia-open");
        let pm = self.ps("modules");
        fs::write(&pm, "").unwrap();
        self.set("PULSAR_PROC_MODULES", &pm);
    }

    /// stub_cdi <running driver> <spec driver, or "" for none> [sebool]
    pub fn stub_cdi(&mut self, running: &str, spec: &str, sebool: &str) {
        self.set_variant("nvidia-open");
        let ctk = self.ps("nvidia-ctk");
        write_exec(Path::new(&ctk), "#!/bin/sh\n");
        self.set("PULSAR_NVIDIA_CTK", &ctk);
        let vf = self.ps("nvidia-version");
        fs::write(&vf, format!("{running}\n")).unwrap();
        self.set("PULSAR_NVIDIA_VERSION_FILE", &vf);
        for d in ["etc-cdi", "run-cdi", "booleans"] {
            fs::create_dir_all(self.p(d)).unwrap();
        }
        let dirs = format!("{} {}", self.ps("etc-cdi"), self.ps("run-cdi"));
        self.set("PULSAR_CDI_DIRS", &dirs);
        let b = self.ps("booleans");
        self.set("PULSAR_SELINUX_BOOLEANS", &b);
        let sb = if sebool.is_empty() { "1" } else { sebool };
        fs::write(format!("{b}/container_use_xserver_devices"), format!("{sb} {sb}\n")).unwrap();
        if !spec.is_empty() {
            cdi_spec(&self.p("run-cdi/nvidia.yaml"), spec);
        }
    }
}

/// cdi_spec <file> <driver version>: the shape nvidia-ctk 1.20 writes
pub fn cdi_spec(p: &Path, v: &str) {
    fs::write(
        p,
        format!(
            "---\ncdiVersion: 0.7.0\nkind: nvidia.com/gpu\ndevices:\n    - name: all\ncontainerEdits:\n    hooks:\n        - hookName: createContainer\n          path: /usr/bin/nvidia-cdi-hook\n          args:\n            - nvidia-cdi-hook\n            - enable-cuda-compat\n            - --host-driver-version={v}\n    mounts:\n        - hostPath: /usr/lib64/libcuda.so.{v}\n          containerPath: /usr/lib64/libcuda.so.{v}\n"
        ),
    )
    .unwrap();
}

const REPORT_JOURNALCTL: &str = r#"#!/bin/sh
echo "$*" >> "$JOURNAL_LOG"
case " $* " in *" --user "*) unit=gamescale-reconcile.service; key=USER_UNIT ;; *) unit=broken.service; key=UNIT ;; esac
printf '{"__REALTIME_TIMESTAMP":"1790000000000000","%s":"%s","PRIORITY":"3","MESSAGE":"%s: failed for %s in %s/project token=hunter2 from 192.168.1.20 via aa:bb:cc:dd:ee:ff"}\n' \
    "$key" "$unit" "$R_HOST" "$R_USER" "$R_HOME"
"#;

const REPORT_SYSTEMCTL: &str = r#"#!/bin/sh
case " $* " in
    *" --failed "*)
        case " $* " in *" --user "*) echo "gamescale-reconcile.service loaded failed failed x" ;;
                       *) echo "broken.service loaded failed failed Broken" ;; esac ;;
    *" is-enabled "*) echo not-found; exit 1 ;;
    *) exit 0 ;;
esac
"#;

const MESSAGES_JOURNALCTL: &str = r#"#!/bin/sh
echo "$*" >> "$JOURNAL_LOG"
case " $* " in *" --user "*) exit 0 ;; esac
while IFS= read -r m; do
    jq -n -c --arg m "$m" '{__REALTIME_TIMESTAMP: "1790000000000000", UNIT: "broken.service", PRIORITY: "3", MESSAGE: $m}'
done < "$R_LINES"
"#;

impl T {
    /// report_env: a journal whose lines carry the machine's and the user's
    /// identity and secrets, logging every argv; failed units; rpm-ostree
    pub fn report_env(&mut self) {
        let s = self.stub_dir();
        let jl = self.ps("journal.log");
        fs::write(&jl, "").unwrap();
        self.set("JOURNAL_LOG", &jl);
        let host = fs::read_to_string("/proc/sys/kernel/hostname").map(|h| h.trim_end_matches('\n').to_string()).unwrap_or_else(|_| "somehost".into());
        let user = self.run_cmd(&[], &["id", "-un"]).output;
        let home = self.get("HOME");
        let home = if home.is_empty() { std::env::var("HOME").unwrap_or_default() } else { home };
        self.set("R_HOST", &host);
        self.set("R_USER", &user);
        self.set("R_HOME", &home);
        write_exec(&s.join("journalctl"), REPORT_JOURNALCTL);
        write_exec(&s.join("systemctl"), REPORT_SYSTEMCTL);
        self.stub_ostree(CHECK_STATUS);
    }

    /// report_messages <file>: report_env, with a journal of one message a
    /// line of the file
    pub fn report_messages(&mut self, lines: &Path) {
        self.report_env();
        self.set("R_LINES", &lines.to_string_lossy());
        write_exec(&self.p("stub/journalctl"), MESSAGES_JOURNALCTL);
    }

    /// agent_env: a home of the case's, toolbox playing the box, curl
    /// serving agy's release, flatpak-spawn passing through; PATH the
    /// stand-ins and the tools alone. None (a skip) as root.
    pub fn agent_env(&mut self) -> Option<()> {
        if uid() == 0 {
            pulsar_tests::skip("agent add refuses root; these run as a user");
            return None;
        }
        let home = self.ps("home");
        fs::create_dir_all(&home).unwrap();
        self.set("HOME", &home);
        for k in ["XDG_DATA_HOME", "XDG_CONFIG_HOME", "CODEX_HOME"] {
            self.unset(k);
        }
        let md = repo().join("system_files/usr/share/pulsar/AGENTS.md").to_string_lossy().into_owned();
        let sk = repo().join("system_files/usr/share/pulsar/skills").to_string_lossy().into_owned();
        self.set("PULSAR_AGENTS_MD", &md);
        self.set("PULSAR_SKILLS", &sk);
        let s = self.p("stub");
        fs::create_dir_all(&s).unwrap();
        for (k, f) in [("TOOLBOX_LOG", "toolbox.log"), ("BOX_FLAG", "box-exists"), ("RUNTIME_FLAG", "runtime-exists"), ("XDG_FLAG", "xdg-open-exists")] {
            let p = self.ps(f);
            self.set(k, &p);
        }
        fs::write(self.p("toolbox.log"), "").unwrap();
        write_exec(&s.join("toolbox"), AGENT_TOOLBOX);
        // agy's release: a manifest naming a tarball and its SHA-512
        let agy = self.ps("agy-release");
        self.set("AGY_DIR", &agy);
        self.set("PULSAR_AGY_MANIFESTS", "https://agy.test/manifests");
        write_exec(Path::new(&format!("{agy}/x/antigravity")), "#!/bin/sh\necho \"real agy $*\"\n");
        let o = self.run_cmd(&[], &["tar", "-czf", &format!("{agy}/cli.tar.gz"), "-C", &format!("{agy}/x"), "antigravity"]);
        assert_eq!(o.status, 0, "{}", o.output);
        write_exec(&s.join("curl"), AGENT_CURL);
        write_exec(&s.join("flatpak-spawn"), "#!/bin/sh\n[ \"$1\" = --host ] && shift\nexec \"$@\"\n");
        // a clean PATH, not the caller's: the stand-ins, then the tools
        self.path_front = vec![s];
        Some(())
    }

    /// mcp_stand_in: a pulsar-mcp that prints what it was given
    pub fn mcp_stand_in(&self) -> String {
        let f = self.ps("pulsar-mcp");
        write_exec(Path::new(&f), "#!/bin/sh\nprintf \"%s\\n\" \"args=$*\" \"cli=$PULSAR_CLI\" \"guide=$PULSAR_AGENTS_MD\"\n");
        f
    }

    /// the toolbox log
    pub fn toolbox_log(&self) -> String {
        read(&self.p("toolbox.log"))
    }
}

const AGENT_TOOLBOX: &str = r#"#!/bin/bash
echo "toolbox $*" >> "$TOOLBOX_LOG"
fake_bin() { mkdir -p "$1"; printf '#!/bin/sh\necho "real %s $*"\n' "$2" > "$1/$2"; chmod +x "$1/$2"; }
case "$1" in
    list)
        printf 'CONTAINER ID  CONTAINER NAME  CREATED  STATUS  IMAGE NAME\n'
        [ -e "$BOX_FLAG" ] && printf 'c0ffee  agents  now  running  fedora-toolbox:44\n'
        exit 0 ;;
    --assumeyes) touch "$BOX_FLAG"; exit 0 ;;
    run)
        shift 3   # run -c <box>
        case "$1" in
            sh)   case "$*" in *xdg-open*) [ -e "$XDG_FLAG" ] ;; *) [ -e "$RUNTIME_FLAG" ] ;; esac ;;
            sudo) case "$*" in *xdg-open*) touch "$XDG_FLAG" ;; *) touch "$RUNTIME_FLAG" ;; esac ;;
            npm)
                prefix=""; last=""
                while [ $# -gt 0 ]; do
                    if [ "$1" = --prefix ]; then prefix=$2; shift; fi
                    last=$1; shift
                done
                case "$last" in
                    @anthropic-ai/claude-code*) b=claude ;;
                    @openai/codex*) b=codex ;;
                    @google/gemini-cli*) b=gemini ;;
                    @opencode/cli*|opencode-ai*) b=opencode ;;
                    *) b=unknown ;;
                esac
                case "$*" in *uninstall*) exit 0 ;; esac
                fake_bin "$prefix/bin" "$b" ;;
            env)
                bindir=""
                for a in "$@"; do
                    case "$a" in UV_TOOL_BIN_DIR=*) bindir=${a#UV_TOOL_BIN_DIR=} ;; esac
                done
                if printf '%s\n' "$@" | grep -qx uv; then
                    [ -n "$bindir" ] && fake_bin "$bindir" aider
                    exit 0
                fi
                exec "$@" ;;
            *) exec "$@" ;;
        esac ;;
esac
"#;

const AGENT_CURL: &str = r#"#!/bin/bash
echo "curl $*" >> "$TOOLBOX_LOG"
out=""; url=""
while [ $# -gt 0 ]; do
    case "$1" in -o) out=$2; shift ;; -*) ;; *) url=$1 ;; esac
    shift
done
case "$url" in
    */manifests/linux_*.json)
        sum=${AGY_SUM:-$(sha512sum < "${AGY_DIR}/cli.tar.gz" | cut -d' ' -f1)}
        printf '{"version": "9.9.9", "url": "https://agy.test/cli_linux_x64.tar.gz", "sha512": "%s"}\n' "$sum" ;;
    *.tar.gz) cp "${AGY_DIR}/cli.tar.gz" "$out" ;;
    *) exit 22 ;;
esac
"#;

/// readlink p, or "" when it is no link
pub fn readlink(p: &str) -> String {
    fs::read_link(p).map(|l| l.to_string_lossy().into_owned()).unwrap_or_default()
}

/// the lines of a file
pub fn file_lines(p: &str) -> Vec<String> {
    read(Path::new(p)).split('\n').map(String::from).collect()
}

/// Field n (1-based) of a line, split at white space
pub fn field(line: &str, n: usize) -> String {
    line.split_whitespace().nth(n - 1).unwrap_or("").to_string()
}

/// whether `unshare -r` works here (or this is root already)
pub fn can_be_root(t: &T) -> bool {
    uid() == 0 || t.run_cmd(&[], &["unshare", "-r", "true"]).status == 0
}

impl T {
    /// checkpoint_stubs <status json>: rpm-ostree and ostree, every call
    /// but status logged to $OSTREE_LOG
    pub fn checkpoint_stubs(&mut self, status: &str) {
        let s = self.stub_dir();
        fs::write(self.p("status.json"), status).unwrap();
        let log = self.get("OSTREE_LOG");
        write_exec(
            &s.join("rpm-ostree"),
            &format!("#!/bin/sh\n[ \"$1\" = status ] && exec cat \"{}\"\necho \"rpm-ostree $*\" >> \"{log}\"\n", self.ps("status.json")),
        );
        write_exec(&s.join("ostree"), &format!("#!/bin/sh\necho \"ostree $*\" >> \"{log}\"\n"));
    }

    /// checkpoint_env: a fake /etc and checkpoint folder, an update staged
    /// at index 0 and the booted deployment at 1. None (a skip) with no
    /// user namespaces.
    pub fn checkpoint_env(&mut self) -> Option<()> {
        if !can_be_root(self) {
            pulsar_tests::skip("no unprivileged user namespaces");
            return None;
        }
        let etc = self.ps("etc");
        self.set("PULSAR_ETC", &etc);
        let cps = self.ps("checkpoints");
        self.set("PULSAR_CHECKPOINTS", &cps);
        fs::create_dir_all(format!("{etc}/ssh")).unwrap();
        fs::create_dir_all(format!("{etc}/sudoers.d")).unwrap();
        fs::write(format!("{etc}/ssh/sshd_config"), "PermitRootLogin no\n").unwrap();
        fs::write(format!("{etc}/hosts"), "keep me\n").unwrap();
        fs::write(format!("{etc}/motd"), "untouched\n").unwrap();
        let log = self.ps("ostree.log");
        fs::write(&log, "").unwrap();
        self.set("OSTREE_LOG", &log);
        self.checkpoint_stubs(
            r#"{"deployments":[
        {"staged":true,"version":"44.2","checksum":"bbb"},
        {"booted":true,"version":"44.1","checksum":"aaa","pinned":false}]}"#,
        );
        Some(())
    }

    /// cp_root <args>: `pulsar checkpoint` as root, with no sudo user
    /// unless CP_HOME is set (then that home, as root's)
    pub fn cp_root(&self, args: &[&str]) -> Out {
        self.cp_root_max("", args)
    }

    /// cp_root with CP_HOME_MAX
    pub fn cp_root_max(&self, max: &str, args: &[&str]) -> Out {
        let mut a: Vec<String> = Vec::new();
        if uid() != 0 {
            a.extend(["unshare".into(), "-r".into()]);
        }
        a.extend(["env", "-u", "SUDO_USER", "-u", "PKEXEC_UID"].iter().map(|s| s.to_string()));
        a.push(format!("PATH={}", self.path()));
        a.push(format!("PULSAR_ETC={}", self.get("PULSAR_ETC")));
        a.push(format!("PULSAR_CHECKPOINTS={}", self.get("PULSAR_CHECKPOINTS")));
        let home = self.get("CP_HOME");
        if !home.is_empty() {
            a.push(format!("PULSAR_CHECKPOINT_HOME={home}"));
            a.push("PULSAR_CHECKPOINT_USER=root".into());
        }
        if !max.is_empty() {
            a.push(format!("PULSAR_CHECKPOINT_HOME_MAX={max}"));
        }
        a.push(self.pulsar.clone());
        a.push("checkpoint".into());
        a.extend(args.iter().map(|s| s.to_string()));
        let r: Vec<&str> = a.iter().map(String::as_str).collect();
        self.run_cmd(&[], &r)
    }

    /// checkpoint_home_env: checkpoint_env, and a home with settings in
    /// every place a checkpoint keeps, and a cache, a document, a socket
    pub fn checkpoint_home_env(&mut self) -> Option<()> {
        self.checkpoint_env()?;
        let h = self.ps("home");
        self.set("CP_HOME", &h);
        for d in [".config/git", ".config/app/Cache", ".local/bin", ".ssh", "Documents", ".config/dconf"] {
            fs::create_dir_all(format!("{h}/{d}")).unwrap();
        }
        for (f, c) in [
            (".bashrc", "alias ll=\"ls -l\"\n"),
            (".config/git/config", "[user]\n\tname = me\n"),
            (".config/dconf/user", "dconf-db\n"),
            (".config/app/Cache/blob", "cached\n"),
            (".local/bin/tool", "#!/bin/sh\n"),
            (".ssh/config", "Host *\n"),
            ("Documents/novel.txt", "my novel\n"),
        ] {
            fs::write(format!("{h}/{f}"), c).unwrap();
        }
        let _ = std::os::unix::net::UnixListener::bind(format!("{h}/.config/app/sock"));
        Some(())
    }

    /// latest_checkpoint: the newest checkpoint's id, or ""
    pub fn latest_checkpoint(&self) -> String {
        let mut ids: Vec<String> = fs::read_dir(self.get("PULSAR_CHECKPOINTS"))
            .map(|d| d.filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned())).collect())
            .unwrap_or_default();
        ids.sort();
        ids.pop().unwrap_or_default()
    }

    /// crash_env: agent_env, coredumpctl with two wireplumber aborts and a
    /// foo segfault of ours and one crash of someone else's, notify-send and
    /// systemd-run logging, a boot id. None (a skip) as root.
    pub fn crash_env(&mut self) -> Option<()> {
        self.agent_env()?;
        let s = self.p("stub");
        let list = self.ps("crashes.json");
        self.set("CRASH_LIST", &list);
        let me = uid();
        fs::write(
            &list,
            format!(
                "[{{\"time\":1,\"pid\":101,\"uid\":{me},\"gid\":{me},\"sig\":6,\"corefile\":\"present\",\"exe\":\"/usr/bin/wireplumber\",\"size\":5}},\n{{\"time\":2,\"pid\":202,\"uid\":{me},\"gid\":{me},\"sig\":11,\"corefile\":\"present\",\"exe\":\"/usr/bin/foo\",\"size\":5}},\n{{\"time\":3,\"pid\":303,\"uid\":4242,\"gid\":4242,\"sig\":11,\"corefile\":\"present\",\"exe\":\"/usr/bin/theirs\",\"size\":5}},\n{{\"time\":4,\"pid\":404,\"uid\":{me},\"gid\":{me},\"sig\":6,\"corefile\":\"present\",\"exe\":\"/usr/bin/wireplumber\",\"size\":5}}]"
            ),
        )
        .unwrap();
        write_exec(&s.join("coredumpctl"), COREDUMPCTL);
        write_exec(&s.join("journalctl"), "#!/bin/sh\necho \"$*\" >> \"${JOURNAL_LOG:-/dev/null}\"\nexit 0\n");
        let nl = self.ps("notify.log");
        let rl = self.ps("run.log");
        self.set("NOTIFY_LOG", &nl);
        self.set("RUN_LOG", &rl);
        fs::write(&nl, "").unwrap();
        fs::write(&rl, "").unwrap();
        write_exec(&s.join("notify-send"), "#!/bin/sh\necho \"$*\" >> \"$NOTIFY_LOG\"\n");
        write_exec(&s.join("systemd-run"), "#!/bin/sh\necho \"$*\" >> \"$RUN_LOG\"\n");
        let st = self.ps("state");
        self.set("PULSAR_UPDATE_STATE", &st);
        let bid = self.ps("boot_id");
        fs::write(&bid, "boot-a\n").unwrap();
        self.set("PULSAR_BOOT_ID_FILE", &bid);
        let xr = self.ps("run");
        fs::create_dir_all(&xr).unwrap();
        self.set("XDG_RUNTIME_DIR", &xr);
        let aa = self.ps("agent.args");
        self.set("AGENT_ARGS", &aa);
        Some(())
    }

    /// fake_agent <name>: a native install that records its argv, a line each
    pub fn fake_agent(&self, name: &str) {
        write_exec(&self.p("stub").join(name), "#!/bin/sh\nfor a in \"$@\"; do printf \"%s\\n\" \"$a\"; done > \"$AGENT_ARGS\"\n");
    }

    /// gpu_env: crash_env on the nvidia image, a /proc with a Steam game,
    /// a Wine game, and a kernel log (journalctl) of the case's
    pub fn gpu_env(&mut self) -> Option<()> {
        self.crash_env()?;
        self.set_variant("nvidia");
        let pm = self.ps("modules");
        fs::write(&pm, "nvidia 1 0 - Live 0x0\n").unwrap();
        self.set("PULSAR_PROC_MODULES", &pm);
        let proc = self.ps("proc");
        let klog = self.ps("klog");
        self.set("PULSAR_PROC", &proc);
        self.set("KLOG", &klog);
        self.set("JOURNAL_ERR", "");
        fs::write(&klog, "").unwrap();
        let home = self.get("HOME");
        let steam = format!("{home}/.var/app/com.valvesoftware.Steam/.local/share/Steam");
        let lib = self.ps("games");
        fs::create_dir_all(format!("{steam}/steamapps")).unwrap();
        fs::create_dir_all(format!("{lib}/steamapps")).unwrap();
        fs::write(
            format!("{steam}/steamapps/libraryfolders.vdf"),
            format!("\"libraryfolders\"\n{{\n\t\"0\"\n\t{{\n\t\t\"path\"\t\t\"{steam}\"\n\t}}\n\t\"1\"\n\t{{\n\t\t\"path\"\t\t\"{lib}\"\n\t}}\n}}\n"),
        )
        .unwrap();
        fs::write(format!("{lib}/steamapps/appmanifest_1620730.acf"), "\"AppState\"\n{\n\t\"appid\"\t\t\"1620730\"\n\t\"name\"\t\t\"Hell Is Us\"\n}\n").unwrap();
        fs::create_dir_all(format!("{proc}/4242")).unwrap();
        fs::create_dir_all(format!("{proc}/5151")).unwrap();
        fs::write(format!("{proc}/4242/environ"), "SteamAppId=1620730\0STEAM_COMPAT_DATA_PATH=/x\0").unwrap();
        fs::write(format!("{proc}/4242/cmdline"), "Z:\\games\\HellIsUs\\HellIsUs-Win64-Shipping.exe\0").unwrap();
        fs::write(format!("{proc}/5151/environ"), "WINEPREFIX=/home/x/prefix\0").unwrap();
        fs::write(format!("{proc}/5151/cmdline"), "/home/x/Faugus/freelode/Freelode.exe\0-dx12\0").unwrap();
        write_exec(&self.p("stub/journalctl"), "#!/bin/sh\n[ -n \"$JOURNAL_ERR\" ] && echo \"$JOURNAL_ERR\" >&2\ncat \"$KLOG\"\n");
        Some(())
    }

    /// klog <line>...: what the kernel log holds
    pub fn klog(&self, lines: &[&str]) {
        let mut k = read(&self.p("klog"));
        for l in lines {
            k.push_str(l);
            k.push('\n');
        }
        fs::write(self.p("klog"), k).unwrap();
    }

    /// click_ignore_env: systemd-run runs the notification's script here,
    /// and notify-send clicks "Ignore this" whenever it is offered
    pub fn click_ignore_env(&mut self) {
        write_exec(
            &self.p("stub/systemd-run"),
            "#!/bin/sh\necho \"$*\" >> \"$RUN_LOG\"\nwhile [ $# -gt 0 ] && [ \"$1\" != -- ]; do shift; done\nshift\n\"$@\"\n",
        );
        write_exec(&self.p("stub/notify-send"), "#!/bin/sh\necho \"$*\" >> \"$NOTIFY_LOG\"\ncase \"$*\" in *--action=ignore=*) echo ignore ;; esac\n");
        let ci = self.ps("crash-ignore");
        self.set("PULSAR_CRASH_IGNORE", &ci);
    }
}

/// How many lines of a file pass
pub fn count(p: &Path, pred: impl Fn(&str) -> bool) -> usize {
    let s = read(p);
    s.strip_suffix('\n').unwrap_or(&s).split('\n').filter(|l| !s.is_empty() && pred(l)).count()
}

const COREDUMPCTL: &str = r#"#!/bin/sh
case "$*" in
    *list*) [ -s "$CRASH_LIST" ] || { echo "No coredumps found." >&2; exit 1; }; cat "$CRASH_LIST" ;;
    *info*) cat <<'INFO'
           PID: 404 (wireplumber)
           UID: 1000 (someone)
        Signal: 6 (ABRT)
     Timestamp: Sun 2026-09-27 13:16:10 MDT (2h 36min ago)
       Boot ID: 5c1f0e2ad9b44e7fa3c2b1d0e9f8a7b6
  Command Line: /usr/bin/wireplumber
    Executable: /usr/bin/wireplumber
     User Unit: wireplumber.service
       Package: wireplumber/0.5.17-1.fc44
       Message: Process 404 (wireplumber) of user 1000 dumped core.

                Module libdbus-1.so.3 from rpm dbus-1.16.0-1.fc44.x86_64
                Stack trace of thread 404:
                #0  0x00007f34cb7bfccc __pthread_kill_implementation (libc.so.6 + 0x74ccc)
                #1  0x00007f34bd360f37 dbus_bus_add_match (libdbus-1.so.3 + 0xff37)

                Stack trace of thread 405:
                #0  0x00007f34cb83f37d syscall (libc.so.6 + 0xf437d)
INFO
    ;;
esac
"#;
