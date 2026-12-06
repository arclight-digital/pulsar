// The sandbox the release programs' cases run in, and their fixtures:
// included by tests/cli.rs here and by rust/pulsar-tests/tests/release-git.rs
// (the cases that need git's answers, on real git). The includer says where
// the program is: `fn release_bin() -> PathBuf`.

use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const HARMLESS: &[&str] = &[
    "bash", "cat", "mkdir", "mktemp", "tar", "cut", "sha256sum", "grep", "sed", "rm", "cp", "ln", "chmod",
    "touch", "head", "tail", "seq", "date", "sort", "tr", "wc", "dirname", "basename", "env", "ls", "df",
    "find", "awk", "id", "base64", "mv", "uname",
];

/// A stand-in: logs its words and folder in one line, written at once (a
/// background step's stand-in logs beside the foreground's, and lines
/// written piece by piece would interleave), then does what the test's
/// answer file says.
const STAND: &str = r#"#!/usr/bin/env bash
n="${0##*/}"
l=$( printf '%s' "${n}"; for a in "$@"; do printf ' [%s]' "${a}"; done; printf ' @%s' "${PWD}"; echo .)
printf '%s\n' "${l%.}" >> "${CALLS}"
[ -f "${ANS}/${n}" ] && . "${ANS}/${n}"
exit 0
"#;

struct Sb {
    dir: PathBuf,
    bin: PathBuf,
    only: PathBuf,
    ans: PathBuf,
    tree: PathBuf,
    calls: PathBuf,
    env: Vec<(String, String)>,
}

struct Out {
    status: i32,
    out: String,
    err: String,
}

impl Drop for Sb {
    fn drop(&mut self) {
        // every case: the logging jq and git on PATH never ran
        let calls = std::fs::read_to_string(&self.calls).unwrap_or_default();
        let ran = |tool: &str| calls.lines().any(|l| l == tool || l.starts_with(&format!("{tool} ")));
        // (release-git.rs puts real git there, and says so with this file)
        let (jq, git) = (ran("jq"), ran("git") && !self.dir.join("real-git").exists());
        let _ = std::fs::remove_dir_all(&self.dir);
        if !std::thread::panicking() {
            assert!(!jq, "the program ran jq");
            assert!(!git, "the program ran git, which has no answers here: this case belongs in rust/pulsar-tests");
        }
    }
}

fn write_exec(p: &Path, body: &str) {
    std::fs::write(p, body).unwrap();
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

impl Sb {
    fn new(name: &str) -> Sb {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let k = N.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!("pulsar-release-test-{name}-{}-{k}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let sb = Sb {
            bin: dir.join("bin"),
            only: dir.join("only"),
            ans: dir.join("ans"),
            tree: dir.join("tree"),
            calls: dir.join("calls"),
            dir,
            env: Vec::new(),
        };
        for d in [&sb.bin, &sb.only, &sb.ans, &sb.tree.join("scripts")] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(&sb.calls, "").unwrap();
        for t in HARMLESS {
            for d in ["/usr/bin", "/bin"] {
                let p = Path::new(d).join(t);
                if p.exists() {
                    let _ = symlink(&p, sb.only.join(t));
                    break;
                }
            }
        }
        // the scripts under test: the binary, under each one's name
        // A copy of the binary per tree, where the switch-over puts it
        // (scripts/pulsar-release), and the scripts' names as links to it:
        // nothing a test writes can reach the build's artifact.
        std::fs::copy(release_bin(), sb.tree.join("scripts/pulsar-release")).unwrap();
        for s in ["build", "nightly", "publish", "next-version", "weekly"] {
            symlink("pulsar-release", sb.tree.join(format!("scripts/{s}.sh"))).unwrap();
        }
        // a jq that only logs: the port must never run it
        write_exec(&sb.bin.join("jq"), STAND);
        sb
    }

    fn stand(&self, names: &[&str]) {
        for n in names {
            write_exec(&self.bin.join(n), STAND);
        }
    }

    fn unstand(&self, n: &str) {
        let _ = std::fs::remove_file(self.bin.join(n));
    }

    /// A stand-in under scripts/ in the tree (check.sh, build-iso.sh, ...).
    fn sib(&self, names: &[&str]) {
        for n in names {
            // a link to the binary goes first: writing through it would
            // write over the program under test
            let p = self.tree.join("scripts").join(n);
            let _ = std::fs::remove_file(&p);
            write_exec(&p, STAND);
        }
    }

    fn ans(&self, name: &str, body: &str) {
        std::fs::write(self.ans.join(name), body).unwrap();
    }

    fn set(&mut self, k: &str, v: &str) {
        self.env.retain(|(x, _)| x != k);
        self.env.push((k.into(), v.into()));
    }

    fn unset(&mut self, k: &str) {
        self.env.retain(|(x, _)| x != k);
    }

    fn path(&self) -> String {
        format!("{}:{}", self.bin.display(), self.only.display())
    }

    fn run(&self, script: &str, args: &[&str]) -> Out {
        self.run_path(script, args, &self.path())
    }

    fn run_path(&self, script: &str, args: &[&str], path: &str) -> Out {
        let mut c = Command::new(self.tree.join(format!("scripts/{script}.sh")));
        c.args(args)
            .env_clear()
            .env("PATH", path)
            .env("HOME", self.dir.join("home"))
            .env("TMPDIR", &self.dir)
            .env("CALLS", &self.calls)
            .env("ANS", &self.ans)
            .env("S", &self.dir)
            .env("LC_ALL", "C")
            .current_dir(&self.dir)
            .stdin(Stdio::null());
        for (k, v) in &self.env {
            c.env(k, v);
        }
        let o = retry_busy(|| c.output());
        Out {
            status: o.status.code().unwrap_or(128),
            out: String::from_utf8_lossy(&o.stdout).into_owned(),
            err: String::from_utf8_lossy(&o.stderr).into_owned(),
        }
    }

    fn calls(&self) -> String {
        std::fs::read_to_string(&self.calls).unwrap_or_default()
    }

    fn p(&self, rel: &str) -> String {
        self.dir.join(rel).to_string_lossy().into_owned()
    }
}

/// A start that met ETXTBSY tried again: another test's fork can hold a
/// copy of the binary open for writing for a moment (each tree gets its
/// own copy).
fn retry_busy<T>(mut f: impl FnMut() -> std::io::Result<T>) -> T {
    for _ in 0..100 {
        match f() {
            Err(e) if e.raw_os_error() == Some(libc::ETXTBSY) => std::thread::sleep(std::time::Duration::from_millis(20)),
            r => return r.unwrap(),
        }
    }
    f().unwrap()
}

fn day() -> String {
    chrono::Utc::now().format("%Y%m%d").to_string()
}

fn has(o: &str, s: &str) -> bool {
    o.contains(s)
}

fn nv() -> Sb {
    let mut sb = Sb::new("nv");
    sb.set("FEDORA_VERSION", "44");
    sb.stand(&["oras"]);
    sb
}

fn mixed(sb: &Sb) {
    let d = day();
    sb.ans(
        "oras",
        &format!("printf '%s\\n' latest 44 44.{d}.0 44.{d}.7 44.{d}.9-dev 44.20260101.9 45.{d}.4\n"),
    );
}

fn build_sb(name: &str) -> Sb {
    let mut sb = Sb::new(name);
    sb.set("FEDORA_VERSION", "44");
    sb.stand(&["podman", "skopeo", "tar", "mokutil", "python3"]);
    std::fs::write(sb.tree.join("Containerfile"), "").unwrap();
    std::fs::write(sb.tree.join("Containerfile.nvidia"), "").unwrap();
    sb.sib(&["diff-chunk-metadata.sh"]);
    std::fs::create_dir_all(sb.dir.join("store")).unwrap();
    sb.ans(
        "podman",
        r#"case "$1" in
  info) case "$*" in *GraphRoot*) echo "${S}/store" ;; *RunRoot*) echo "${S}/store/run" ;; *Driver*) echo overlay ;; esac ;;
  build) exit "${BUILD_RC:-0}" ;;
esac
"#,
    );
    sb
}

/// build-release.bats's stand-ins: a rechunk that writes a real layout
/// carrying the version, a skopeo that records copies and their digests.
fn release_sb(name: &str) -> Sb {
    let mut sb = build_sb(name);
    sb.unstand("tar");
    sb.set("PULSAR_MIN_FREE_GB", "0");
    sb.set("FEDORA_VERSION", "44");
    std::fs::write(sb.dir.join("token"), "t\n").unwrap();
    std::fs::write(sb.dir.join("events"), "").unwrap();
    sb.set("EVENTS", &sb.p("events"));
    sb.ans("mokutil", "exit 1\n");
    sb.ans(
        "diff-chunk-metadata.sh",
        r#"echo "diff ${3##*/}" >> "${EVENTS}""#,
    );
    sb.ans(
        "podman",
        r#"case "$1" in
  info) case "$*" in *GraphRoot*) echo "${S}/store" ;; *RunRoot*) echo "${S}/store/run" ;; *Driver*) echo overlay ;; esac ;;
  build)
    case "$*" in
      *Containerfile.nvidia*) echo "build nvidia start" >> "${EVENTS}"
        [ "${FAIL_NVIDIA_BUILD:-no}" = no ] || { echo "build nvidia FAILED" >> "${EVENTS}"; exit 1; }
        echo "build nvidia done" >> "${EVENTS}" ;;
      *) echo "build vanilla" >> "${EVENTS}" ;;
    esac ;;
  image) case "$2" in exists) exit 0 ;; inspect) echo "sha256:base" ;; esac ;;
  run)
    out=; ver=
    for a in "$@"; do case "${a}" in oci:*) out="${a#oci:}"; out="${out%:build}" ;; org.opencontainers.image.version=*) ver="${a#*=}" ;; esac; done
    echo "rechunk ${out##*/}" >> "${EVENTS}"
    d="$(mktemp -d)"; mkdir -p "${d}/usr/lib"
    printf 'NAME="Pulsar"\nVERSION="%s"\n' "${ver}" > "${d}/usr/lib/os-release"
    tar -C "${d}" -cf "${out}/blobs/sha256/layer" usr ;;
esac
"#,
    );
    sb.ans(
        "skopeo",
        r#"case "$1" in
  inspect)
    case "$*" in
      *--raw*oci:*) l="${*##*oci:}"; l="${l%:build}"; printf 'manifest-%s\n' "${l##*/}" ;;
      *--raw*) echo "manifest unknown"; exit 1 ;;
      *oci:*) echo '{"Layers":["a"]}' ;;
    esac ;;
  copy)
    df=; dst=; src=
    while [ $# -gt 0 ]; do case "$1" in --digestfile) df="$2"; shift ;; docker://*) dst="${1#docker://}" ;; oci:*) src="${1#oci:}" ;; esac; shift; done
    case "${dst}" in
      *pulsar:44.20260927.0) [ "${FAIL_VANILLA_PUSH:-no}" = no ] || { echo "copy ${dst} FAILED" >> "${EVENTS}"; exit 1; } ;;
      *pulsar-nvidia:44.20260927.0) [ "${FAIL_NVIDIA_PUSH:-no}" = no ] || { echo "copy ${dst} FAILED" >> "${EVENTS}"; exit 1; } ;;
    esac
    echo "copy ${dst}" >> "${EVENTS}"
    src="${src%:build}"
    echo "sha256:$(printf 'manifest-%s\n' "${src##*/}" | sha256sum | cut -d' ' -f1)" > "${df}" ;;
esac
"#,
    );
    sb
}

fn release(sb: &Sb, extra: &[&str]) -> Out {
    let w = sb.p("work");
    let t = sb.p("token");
    let mut a = vec![
        "--variant", "all", "--version", "44.20260927.0", "--push", "--no-wallpapers",
        "--image", "ghcr.io/arclight-digital/pulsar", "--image-nvidia", "ghcr.io/arclight-digital/pulsar-nvidia",
        "--signer-url", "http://10.0.0.5:8443", "--signer-token-file", &t, "--work", &w,
    ];
    a.extend_from_slice(extra);
    sb.run("build", &a)
}

fn events(sb: &Sb) -> Vec<String> {
    std::fs::read_to_string(sb.dir.join("events")).unwrap().lines().map(String::from).collect()
}

fn line_of(ev: &[String], s: &str) -> usize {
    ev.iter().position(|l| l == s).unwrap_or_else(|| panic!("no {s} in {ev:?}"))
}

fn assert_held(sb: &Sb, o: &Out, reason: &str) {
    assert_eq!(o.status, 4, "{}", o.err);
    let w = sb.dir.join("work");
    assert_eq!(std::fs::read_to_string(w.join("nvidia-held")).unwrap(), format!("{reason}\n"));
    assert!(!w.join("digest-nvidia").exists());
    assert!(has(&o.out, &format!("nvidia: held back: {reason}")));
    let ev = events(sb);
    line_of(&ev, "copy ghcr.io/arclight-digital/pulsar:latest");
    assert!(!ev.iter().any(|l| l == "copy ghcr.io/arclight-digital/pulsar-nvidia:latest"));
}

fn promote_only(sb: &Sb, extra: &[&str]) -> Out {
    let w = sb.p("work");
    let mut a = vec![
        "--promote-only", "--variant", "all", "--image", "ghcr.io/arclight-digital/pulsar",
        "--image-nvidia", "ghcr.io/arclight-digital/pulsar-nvidia", "--work", &w,
    ];
    a.extend_from_slice(extra);
    sb.run("build", &a)
}

fn weekly_sb(name: &str) -> Sb {
    let mut sb = Sb::new(name);
    sb.sib(&["check.sh", "build-iso.sh"]);
    sb.stand(&["podman", "dnf", "curl"]);
    sb.ans("dnf", r#"printf '#!/usr/bin/env bash\nexit 0\n' > "${BINDIR}/image-builder"; chmod +x "${BINDIR}/image-builder""#);
    let bindir = sb.bin.to_string_lossy().into_owned();
    sb.set("BINDIR", &bindir);
    for (k, v) in [
        ("IMAGE", "ghcr.io/arclight-digital/pulsar"),
        ("IMAGE_NVIDIA", "ghcr.io/arclight-digital/pulsar-nvidia"),
        ("PULSAR_SIGNER_URL", "https://signer.invalid"),
        ("PULSAR_SIGNER_TOKEN_FILE", "/dev/null"),
        ("PULSAR_SIGNER_CA_FILE", "/dev/null"),
        ("PULSAR_CHANNEL", "scheduled"),
    ] {
        sb.set(k, v);
    }
    sb.set("PULSAR_ISO_WORK", &sb.p("work"));
    sb.set("PULSAR_IMAGE_BUILDER_STORE", &sb.p("ib-store"));
    sb
}

fn isos(sb: &Sb) -> Vec<String> {
    sb.calls().lines().filter(|l| l.starts_with("build-iso.sh")).map(String::from).collect()
}

const AMD64_NOW: &str = "sha256:1111111111111111111111111111111111111111111111111111111111111111";
const AMD64_NEW: &str = "sha256:2222222222222222222222222222222222222222222222222222222222222222";
const ARM64_NOW: &str = "sha256:3333333333333333333333333333333333333333333333333333333333333333";
const INPUT_NOW: &str = "325448aa939fc7105df48a13af691d63dbfc970360d09da5506061fb1f1395eb";
const INPUT_NEW: &str = "9cfda41f0554e83935b3e058ec8205d1d7b5af1fdd1c9e81f676ba66cab7925e";
const ADDONS: &str = "akmod-nvidia-open 3:615.71.09-1.fc44
ffmpeg 8.1.3-1.fc44
mesa-va-drivers-freeworld 26.2.3-1.fc44
mise 2026.9.14-1
nvidia-container-toolkit-base 1.20.1-1
nvidia-settings 3:615.71.09-1.fc44
scx-scheds 1.1.3-3.fc44
xorg-x11-drv-nvidia 3:615.71.09-3.fc44";

fn addons_hash(list: &str) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(format!("{list}\n")).iter().map(|b| format!("{b:02x}")).collect()
}

/// The gate's registry: skopeo answers the published labels, the base tag
/// (raw only) and the base instance's input hash; git knows the published
/// commit and says nothing changed; dnf5 lists the add-ons.
fn gate_sb(name: &str) -> Sb {
    let mut sb = Sb::new(name);
    sb.stand(&["skopeo", "podman", "dnf5", "curl", "oras"]);
    for (k, v) in [
        ("IMAGE", "ghcr.io/arclight-digital/pulsar"),
        ("IMAGE_NVIDIA", "ghcr.io/arclight-digital/pulsar-nvidia"),
        ("BASE_IMAGE", "quay.io/fedora-ostree-desktops/silverblue"),
        ("FEDORA_VERSION", "44"),
        ("PULSAR_CHANNEL", "scheduled"),
    ] {
        sb.set(k, v);
    }
    sb.ans("podman", "printf '%s\\n' \"${ARCH:-amd64}\"\n");
    sb.ans("dnf5", &format!("cat <<'LIST'\n{ADDONS}\nLIST\n"));
    sb.set("PUB_REV", "abc");
    sb.set("PUB_ADDONS", &addons_hash(ADDONS));
    sb.set("MANIFEST", &sb.p("base.json"));
    sb.ans(
        "skopeo",
        r#"ref=; raw=no
for a in "$@"; do case "$a" in --raw) raw=yes ;; docker://*) ref="$a" ;; esac; done
case "$ref" in
  *pulsar:latest)
    printf '{"Labels":{'
    sep=
    for kv in "digital.arclight.pulsar.base-digest=${PUB_DIGEST:-}" "digital.arclight.pulsar.base-inputhash=${PUB_INPUT:-}" \
              "org.opencontainers.image.version=${PUB_VERSION:-}" "org.opencontainers.image.revision=${PUB_REV:-}" \
              "digital.arclight.pulsar.addons-hash=${PUB_ADDONS:-}"; do
      [ -n "${kv#*=}" ] || continue
      printf '%s"%s":"%s"' "$sep" "${kv%%=*}" "${kv#*=}"; sep=,
    done
    printf '}}\n'; exit 0 ;;
  *pulsar-nvidia:latest) [ -n "${NV_VERSION:-}" ] || exit 1; printf '{"Labels":{"org.opencontainers.image.version":"%s"}}\n' "$NV_VERSION"; exit 0 ;;
  *silverblue@sha256:*) [ -n "${BASE_INPUT:-}" ] && printf '{"Labels":{"rpmostree.inputhash":"%s"}}\n' "$BASE_INPUT" || echo '{"Labels":{}}'; exit 0 ;;
  *silverblue:44) [ "$raw" = yes ] || exit 1; exec cat "${MANIFEST}" ;;
esac
exit 1
"#,
    );
    sb
}

fn write_index(sb: &Sb, amd: &str, arm: &str) {
    std::fs::write(
        sb.dir.join("base.json"),
        format!(
            r#"{{"schemaVersion":2,"mediaType":"application/vnd.oci.image.index.v1+json","manifests":[
{{"mediaType":"application/vnd.oci.image.manifest.v1+json","size":1234,"digest":"{amd}","platform":{{"architecture":"amd64","os":"linux"}}}},
{{"mediaType":"application/vnd.oci.image.manifest.v1+json","size":1234,"digest":"{arm}","platform":{{"architecture":"arm64","os":"linux"}}}}]}}
"#
        ),
    )
    .unwrap();
}

#[allow(dead_code)] // release-git.rs
fn manifest_digest(sb: &Sb) -> String {
    use sha2::Digest;
    let digest = sha2::Sha256::digest(std::fs::read(sb.dir.join("base.json")).unwrap());
    format!("sha256:{}", digest.iter().map(|b| format!("{b:02x}")).collect::<String>())
}

fn check(sb: &Sb) -> Out {
    sb.run("nightly", &["--base-check"])
}

// ------------------------------------------------------------- preflight

fn preflight_sb(name: &str) -> Sb {
    let mut sb = gate_sb(name);
    sb.set("GH_CODE", "200");
    sb.set("GH_PUSH", "true");
    sb.set("GH_SCOPES", "repo, write:packages");
    sb.ans(
        "curl",
        r#"out=/dev/null hdr= url= auth= wfmt=
while [ $# -gt 0 ]; do
  case "$1" in -o) out="$2"; shift ;; -D) hdr="$2"; shift ;; -w) wfmt="$2"; shift ;;
    -H) case "$2" in @*) auth="$(cat "${2#@}")" ;; *) auth="ARG:$2" ;; esac; shift ;;
    --cacert|--max-time|--data-binary|--retry) shift ;; http*) url="$1" ;; esac; shift
done
printf 'REQ %s %s\n' "$url" "$auth" >> "${CALLS}"
case "$url" in
  */cert) [ "${SIGNER_OK:-yes}" = yes ] || exit 22; exit 0 ;;
  https://api.github.com/*)
    { printf 'HTTP/2 %s\r\n' "$GH_CODE"; [ -z "${GH_SCOPES:-}" ] || printf 'x-oauth-scopes: %s\r\n' "$GH_SCOPES"
      [ -z "${GH_EXPIRY:-}" ] || printf 'github-authentication-token-expiration: %s\r\n' "$GH_EXPIRY"; } > "${hdr:-/dev/null}"
    printf '{"permissions":{"push":%s}}' "$GH_PUSH" > "$out"; printf '%s' "$GH_CODE"; exit 0 ;;
esac
exit 7"#,
    );
    std::fs::write(sb.dir.join("signer.token"), "sekrit-signer\n").unwrap();
    std::fs::write(sb.dir.join("git.token"), "sekrit-git\n").unwrap();
    std::fs::write(sb.dir.join("auth.json"), r#"{"auths":{"ghcr.io":{"auth":"Ym90OnNla3JpdC1naGNy"}}}"#).unwrap();
    sb
}

fn all_creds(sb: &mut Sb) {
    sb.set("PULSAR_SIGNER_URL", "https://10.0.0.5:8443");
    sb.set("PULSAR_SIGNER_TOKEN_FILE", &sb.p("signer.token"));
    sb.set("PULSAR_GIT_TOKEN_FILE", &sb.p("git.token"));
    sb.set("REGISTRY_AUTH_FILE", &sb.p("auth.json"));
}

// ------------------------------------------------------- the night itself

fn night_sb(name: &str) -> Sb {
    let mut sb = gate_sb(name);
    sb.sib(&["build.sh", "publish.sh", "check.sh", "driver-check.sh"]);
    std::fs::remove_file(sb.tree.join("scripts/next-version.sh")).unwrap();
    sb.sib(&["next-version.sh"]);
    sb.ans("next-version.sh", "echo 44.20260927.0\n");
    sb.ans("oras", "echo sha256:1111\n");
    sb.set("PULSAR_FORCE_BUILD", "yes");
    sb.set("PULSAR_SIGNER_URL", "http://10.0.0.5:8443");
    sb.set("PULSAR_SIGNER_TOKEN_FILE", &sb.p("no-token"));
    sb.set("PULSAR_SIGNER_CA_FILE", "/dev/null");
    sb.set("PULSAR_BUILD_WORK", &sb.p("work"));
    std::fs::create_dir_all(sb.dir.join("work")).unwrap();
    sb
}

fn called<'a>(c: &'a str, prefix: &str) -> Vec<&'a str> {
    c.lines().filter(|l| l.starts_with(prefix)).collect()
}

/// A site repo the git stand-in plays: `clone` copies ${S}/site-src into
/// the stage (a .git folder and the files), `show HEAD:<path>` reads it,
/// `push` is logged and answers ${PUSH_RC:-0}.
fn pub_sb(name: &str) -> Sb {
    let mut sb = Sb::new(name);
    sb.stand(&["podman", "oras", "aws", "git", "python3", "sleep"]);
    sb.set("FEDORA_VERSION", "44");
    std::fs::create_dir_all(sb.dir.join("work")).unwrap();
    std::fs::write(sb.dir.join("work/digest-vanilla"), "sha256:aaaa\n").unwrap();
    std::fs::write(sb.dir.join("work/digest-nvidia"), "sha256:bbbb\n").unwrap();
    std::fs::write(sb.tree.join("README.md"), "the OS repo\n").unwrap();
    write_exec(&sb.tree.join("scripts/sbom-changelog.sh"), "#!/usr/bin/env bash\n");
    // the checkout's render-theme-wallpapers entry (--uniforms), a stand-in
    sb.sib(&["render-theme-wallpapers"]);
    std::fs::write(
        sb.dir.join("gen"),
        "#!/usr/bin/env bash\ncase \"$1\" in *nvidia*) n=${SBOM_N_NVIDIA:-151} ;; *) n=${SBOM_N_VANILLA:-150} ;; esac\n\
         printf '{\"name\":\"%s\",\"packages\":[' \"$1\"; s=; for i in $(seq 1 \"$n\"); do printf '%s{\"name\":\"p%s\",\"versionInfo\":\"1\"}' \"$s\" \"$i\"; s=,; done; printf ']}\\n'\n",
    )
    .unwrap();
    sb.ans(
        "podman",
        r#"case "$*" in
  *"cat /usr/libexec/pulsar/rpm-sbom") [ -f "${S}/gen" ] || exit 1; cat "${S}/gen" ;;
  *pulsar-nvidia:44*manifest.json) echo '{"variant":"nvidia-open","version":"44.20261011.2","built":"t"}' ;;
  *pulsar:44*manifest.json) echo '{"variant":"vanilla","version":"44.20261011.2","built":"t"}' ;;
  *fedora:44*) echo '{"generated":"g","from":{"ref":"f","digest":""},"to":{"ref":"t","digest":""},"summary":{"added":1,"removed":0,"upgraded":0,"downgraded":0,"changed":0},"added":[{"name":"a","version":"1"}],"removed":[],"changed":[]}' ;;
  *) exit 125 ;;
esac"#,
    );
    sb.ans(
        "aws",
        r#"case "$3" in
  s3://*) [ -f "${S}/r2/${3#s3://}" ] || { echo "fatal error: An error occurred (404) when calling the HeadObject operation: Not Found" >&2; exit 1; }
          cp "${S}/r2/${3#s3://}" "$4" ;;
  *) mkdir -p "$(dirname "${S}/r2/${4#s3://}")"; cp "$3" "${S}/r2/${4#s3://}" ;;
esac"#,
    );
    std::fs::create_dir_all(sb.dir.join("site-src/src/data")).unwrap();
    std::fs::write(sb.dir.join("site-src/upstream.list"), "README.md\n").unwrap();
    // publish wants a git to be there before it starts; here it must never
    // run (Sb's drop checks), and one that did would fail what ran it
    sb.ans("git", "echo 'git has no answers in this test' >&2; exit 97\n");
    for (k, v) in [("R2_BUCKET", "b"), ("R2_ENDPOINT", "https://r2.example"), ("AWS_ACCESS_KEY_ID", "k"), ("AWS_SECRET_ACCESS_KEY", "s")] {
        sb.set(k, v);
    }
    sb
}

fn publish(sb: &Sb, extra: &[&str]) -> Out {
    let (w, site) = (sb.p("work"), site_url(sb));
    let mut a = vec![
        "--version", "44.20261011.2", "--image", "ghcr.io/arclight-digital/pulsar", "--image-nvidia",
        "ghcr.io/arclight-digital/pulsar-nvidia", "--work", &w, "--site-repo", &site, "--branch", "main",
    ];
    a.extend_from_slice(extra);
    sb.run("publish", &a)
}

/// The site repository publish is pointed at: the sandbox's own bare
/// repository when the case made one (release-git.rs), else a name nothing
/// reads.
fn site_url(sb: &Sb) -> String {
    match sb.dir.join("site.git").exists() {
        true => format!("file://{}", sb.p("site.git")),
        false => "file:///site.git".to_string(),
    }
}

fn uploads(sb: &Sb) -> Vec<String> {
    sb.calls()
        .lines()
        .filter(|l| l.starts_with("aws [s3] [cp] [/"))
        .map(|l| l.split("] [s3://b/").nth(1).unwrap().split(']').next().unwrap().to_string())
        .collect()
}

#[allow(dead_code)] // release-git.rs
fn shell_run(sb: &Sb, script: &str, path: &str) -> std::process::Output {
    let mut c = Command::new(sb.only.join("bash"));
    c.args(["-c", script])
        .env_clear()
        .env("PATH", path)
        .env("CALLS", &sb.calls)
        .env("ANS", &sb.ans)
        .env("S", &sb.dir)
        .env("HOME", &sb.dir)
        .env("TMPDIR", &sb.dir)
        .current_dir(&sb.dir);
    for (k, v) in &sb.env {
        c.env(k, v);
    }
    retry_busy(|| c.output())
}

/// What a command started from here has blocked: nothing, as under bash.
/// (TERM, HUP and INT are blocked in this program's own threads, for the
/// thread that runs the EXIT trap on them.)
const SIGBLK: &str = r#"grep '^SigBlk:' /proc/self/status | sed "s/^/${n} /" >> "${CALLS}""#;

/// publish with R2_CREDENTIALS_FILE holding `text` and no AWS_* of its own;
/// aws logs the two keys it was handed.
fn with_creds(mut sb: Sb, text: &[u8], extra: &[&str]) -> (Sb, Out) {
    sb.unset("AWS_ACCESS_KEY_ID");
    sb.unset("AWS_SECRET_ACCESS_KEY");
    std::fs::write(sb.dir.join("r2.env"), text).unwrap();
    sb.set("R2_CREDENTIALS_FILE", &sb.p("r2.env"));
    let aws = std::fs::read_to_string(sb.ans.join("aws")).unwrap();
    sb.ans("aws", &format!("echo \"ENV ${{AWS_ACCESS_KEY_ID-<unset>}}|${{AWS_SECRET_ACCESS_KEY-<unset>}}\" >> \"${{CALLS}}\"\n{aws}"));
    let o = publish(&sb, extra);
    (sb, o)
}

#[allow(dead_code)] // release-git.rs
fn envs(sb: &Sb) -> Vec<String> {
    let mut v: Vec<String> = sb.calls().split('\n').filter(|l| l.starts_with("ENV ")).map(String::from).collect();
    v.dedup();
    v
}

fn spawn(sb: &Sb, script: &str, args: &[&str], ignore: &[i32]) -> std::process::Child {
    use std::os::unix::process::CommandExt;
    let mut c = Command::new(sb.tree.join(format!("scripts/{script}.sh")));
    c.args(args)
        .env_clear()
        .env("PATH", sb.path())
        .env("HOME", sb.dir.join("home"))
        .env("TMPDIR", &sb.dir)
        .env("CALLS", &sb.calls)
        .env("ANS", &sb.ans)
        .env("S", &sb.dir)
        .env("LC_ALL", "C")
        .current_dir(&sb.dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in &sb.env {
        c.env(k, v);
    }
    let ignore = ignore.to_vec();
    // SAFETY: setrlimit and signal(2) between fork and exec.
    unsafe {
        c.pre_exec(move || {
            let lim = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
            libc::setrlimit(libc::RLIMIT_CORE, &lim);
            for &s in &ignore {
                libc::signal(s, libc::SIG_IGN);
            }
            Ok(())
        });
    }
    retry_busy(|| c.spawn())
}

const SIGIGN: &str = r#"grep '^SigIgn:' /proc/self/status | sed "s/^/${n} /" >> "${CALLS}""#;

fn ign_mask(c: &str, n: &str) -> u64 {
    let l = c.lines().find(|l| l.starts_with(&format!("{n} SigIgn:"))).unwrap_or_else(|| panic!("{n}: {c}"));
    u64::from_str_radix(l.rsplit('\t').next().unwrap().trim(), 16).unwrap()
}

/// Waits for `file` to appear (a stand-in saying it is running).
fn wait_for(file: &Path) {
    for _ in 0..400 {
        if file.exists() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    panic!("{} never appeared", file.display());
}

/// check.sh that says it has started, then waits (up to ~4 s) for "go".
const WAITING_CHECK: &str =
    "touch \"${S}/started\"; for i in $(seq 1 80); do [ -e \"${S}/go\" ] && break; read -rt 0.05 <> <(:) || :; done\n";

impl Sb {
    /// PATH with the stand-ins and every harmless tool but `tool`.
    fn path_without(&self, tool: &str) -> String {
        let d = self.dir.join(format!("only-no-{tool}"));
        let _ = std::fs::create_dir(&d);
        for e in std::fs::read_dir(&self.only).unwrap() {
            let e = e.unwrap();
            if e.file_name() != tool {
                let _ = symlink(std::fs::read_link(e.path()).unwrap(), d.join(e.file_name()));
            }
        }
        format!("{}:{}", self.bin.display(), d.display())
    }
}

#[allow(dead_code)] // release-git.rs
fn publish_path(sb: &Sb, path: &str) -> Out {
    let (w, site) = (sb.p("work"), site_url(sb));
    sb.run_path(
        "publish",
        &[
            "--version", "44.20261011.2", "--image", "ghcr.io/arclight-digital/pulsar", "--image-nvidia",
            "ghcr.io/arclight-digital/pulsar-nvidia", "--work", &w, "--site-repo", &site, "--branch", "main",
        ],
        path,
    )
}
