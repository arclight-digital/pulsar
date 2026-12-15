//! build-iso: build one installer ISO, the same way everywhere (the weekly
//! build host and a workstation), then name it, checksum it, describe it,
//! sign its checksum manifest, record that signature in Rekor and, with
//! --push, upload it all to R2. --help says why each step is the way it is.
//!
//! Exit 0 built (and published, with --push); 2 refused before anything was
//! built (arguments, not root, no signer, a missing tool or file); 1, or
//! the status of the command that failed, for everything after.
//!
//! The commands it runs: id, podman, skopeo, the installer build, cosign,
//! curl, sleep, aws, and bash to read the R2 credentials file, which is a
//! shell file. The checksum, the JSON it reads and writes, base64 and the
//! timestamp are done here.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;

use base64::Engine;
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::run::{self, Res, Runner, Stop};

const HELP: &str = include_str!("build_iso_help.txt");

/// Pinned by digest, not :latest (see --help).
const BIB_DEFAULT: &str =
    "quay.io/centos-bootc/bootc-image-builder@sha256:2b52843ea2bfda73b0a08d97e76b734393b1d3a804681b9fabb26723bd3a2f0b";

const VERSION_LABEL: &str = "org.opencontainers.image.version";

struct Settings {
    repo: PathBuf,
    bib: String,
    rootfs: String,
    kind: String,
    variant: String,
    image: String,
    tag: String,
    track: String,
    work: PathBuf,
    push: bool,
    signer_url: String,
    signer_token_file: String,
    signer_ca_file: String,
    rekor_url: String,
    rekor_trusted_root: String,
    keyless: bool,
    cosign_key: String,
    pubkey: PathBuf,
}

/// Where --push uploads.
struct R2 {
    endpoint: String,
    bucket: String,
}

/// The sidecar the site reads: `<name>.iso.json`.
#[derive(Serialize)]
struct Sidecar<'a> {
    variant: &'a str,
    version: &'a str,
    image: &'a str,
    digest: &'a str,
    tracks: &'a str,
    built: &'a str,
    iso_sha256: &'a str,
    installer: &'a str,
}

pub fn main() -> ! {
    let r = Runner::new("build-iso", 1);
    run::finish(run(&r))
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.is_empty())
}

/// A step's heading on stdout. The build host reads the version back out
/// of the 'building ... ISO for <version>' one.
fn say(r: &Runner, msg: &str) -> Res<()> {
    r.out(format_args!("\n==> {msg}"))
}

/// JSON as jq prints it: two-space indent and a newline at the end.
fn json_text<T: Serialize>(r: &Runner, value: &T) -> Res<String> {
    serde_json::to_string_pretty(value).map(|s| s + "\n").map_err(|e| r.fail(1, format_args!("cannot write JSON: {e}")))
}

fn sha256_of(r: &Runner, file: &Path) -> Res<[u8; 32]> {
    let cannot = |e: std::io::Error| r.fail(1, format_args!("cannot read {}: {e}", file.display()));
    let mut f = std::fs::File::open(file).map_err(cannot)?;
    let mut hash = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        match f.read(&mut buf).map_err(cannot)? {
            0 => return Ok(hash.finalize().into()),
            n => hash.update(&buf[..n]),
        }
    }
}

fn parse_args(r: &Runner, s: &mut Settings) -> Res<bool> {
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        let mut value = || match args.next() {
            Some(v) if !v.is_empty() => Ok(v),
            _ => Err(r.fail(1, format_args!("{a} needs a value"))),
        };
        match a.as_str() {
            "--kind" => s.kind = value()?,
            "--variant" => s.variant = value()?,
            "--image" => s.image = value()?,
            "--tag" => s.tag = value()?,
            "--track" => s.track = value()?,
            "--work" => s.work = PathBuf::from(value()?),
            "--push" => s.push = true,
            "--signer-url" => s.signer_url = value()?,
            "--signer-token-file" => s.signer_token_file = value()?,
            "--signer-ca-file" => s.signer_ca_file = value()?,
            "--cosign-key" => s.cosign_key = value()?,
            "--keyless" => s.keyless = true,
            "-h" | "--help" => {
                let _ = std::io::stdout().write_all(HELP.as_bytes());
                return Ok(false);
            }
            _ => return Err(r.fail(2, format_args!("unknown argument: {a}"))),
        }
    }
    Ok(true)
}

/// The build host's credentials file is a shell file (`set -a; . FILE`), so
/// bash reads it, and what it leaves exported becomes this program's
/// environment: added, changed and removed names. A file bash refuses stops
/// the run with bash's own message and status.
fn read_credentials(r: &Runner, file: &str) -> Res<()> {
    let script = r#"set -euo pipefail; set -a; . "$1" >&2; set +a; exec env -0"#;
    let (status, exported) = r.output(r.cmd("bash").args(["-c", script, r.name, file]).env_remove("BASH_ENV"))?;
    if status != 0 {
        return Err(r.fail(status, format_args!("cannot read credentials from {file} (bash exited {status})")));
    }
    // what bash sets for itself is not the file's
    let bashs_own = |name: &str| matches!(name, "SHLVL" | "_" | "PWD" | "OLDPWD");
    let exported = String::from_utf8_lossy(&exported);
    let now: Vec<(&str, &str)> = exported.split('\0').filter_map(|entry| entry.split_once('=')).collect();
    for (name, _) in std::env::vars_os() {
        let name = name.to_string_lossy();
        if !bashs_own(&name) && !now.iter().any(|(n, _)| *n == name) {
            std::env::remove_var(&*name);
        }
    }
    for (name, value) in now {
        if !bashs_own(name) {
            std::env::set_var(name, value);
        }
    }
    Ok(())
}

fn run(r: &Runner) -> Res<()> {
    let repo = run::checkout().map_err(|e| r.fail(2, format_args!("cannot find the checkout: {e}")))?;
    let mut s = Settings {
        bib: env("BIB").unwrap_or_else(|| BIB_DEFAULT.into()),
        rootfs: env("ROOTFS").unwrap_or_else(|| "btrfs".into()),
        kind: env("PULSAR_ISO_KIND").unwrap_or_else(|| "installer".into()),
        variant: String::new(),
        image: String::new(),
        tag: "latest".into(),
        track: "latest".into(),
        work: PathBuf::from(env("PULSAR_ISO_WORK").unwrap_or_else(|| "/var/tmp/pulsar-iso".into())),
        push: false,
        signer_url: env("PULSAR_SIGNER_URL").unwrap_or_default(),
        signer_token_file: env("PULSAR_SIGNER_TOKEN_FILE").unwrap_or_default(),
        signer_ca_file: env("PULSAR_SIGNER_CA_FILE").unwrap_or_default(),
        rekor_url: env("PULSAR_REKOR_URL").unwrap_or_else(|| "https://rekor.sigstore.dev".into()),
        rekor_trusted_root: env("PULSAR_REKOR_TRUSTED_ROOT").unwrap_or_default(),
        keyless: false,
        cosign_key: env("PULSAR_COSIGN_KEY").unwrap_or_default(),
        pubkey: repo.join("keys/cosign.pub"),
        repo,
    };
    if !parse_args(r, &mut s)? {
        return Ok(());
    }

    if !matches!(s.kind.as_str(), "installer" | "anaconda") {
        return Err(r.fail(2, format_args!("--kind (or PULSAR_ISO_KIND) must be installer or anaconda, not '{}'", s.kind)));
    }
    let artifact = match s.variant.as_str() {
        "vanilla" => "pulsar",
        "nvidia" => "pulsar-nvidia",
        _ => return Err(r.fail(2, "--variant must be vanilla or nvidia")),
    };
    if s.image.is_empty() {
        return Err(r.fail(2, "--image is required"));
    }
    if s.track.is_empty() || s.track.contains(['@', ':', '/']) {
        return Err(r.fail(2, format_args!("--track takes a bare tag, not a reference: {}", s.track)));
    }
    // `id -u`, not geteuid: the tests stand in for id to get past this as
    // an ordinary user.
    let (_, uid) = r.output(r.cmd("id").arg("-u"))?;
    if String::from_utf8_lossy(&uid).trim() != "0" {
        return Err(r.fail(2, "run as root: bib and image-builder need the rootful store"));
    }

    if s.keyless && !s.cosign_key.is_empty() {
        return Err(r.fail(2, "cannot combine --keyless and --cosign-key"));
    }
    if !s.cosign_key.is_empty() && (!s.signer_url.is_empty() || !s.signer_token_file.is_empty()) {
        return Err(r.fail(2, "cannot combine --cosign-key with --signer-url or --signer-token-file"));
    }
    if !s.keyless && s.cosign_key.is_empty() && (s.signer_url.is_empty() || s.signer_token_file.is_empty()) {
        return Err(r.fail(
            2,
            "no signer configured: pass --signer-url and --signer-token-file, --cosign-key, or --keyless (this pipeline always signs ISOs)",
        ));
    }
    if !s.cosign_key.is_empty() && std::fs::File::open(&s.cosign_key).is_err() {
        return Err(r.fail(2, format_args!("cannot read --cosign-key {}", s.cosign_key)));
    }

    let installer = s.kind == "installer";
    let tools = ["podman", "skopeo", "cosign", "curl"].into_iter().chain(installer.then_some("image-builder"));
    for tool in tools {
        if which::which(tool).is_err() {
            return Err(r.fail(2, format_args!("missing: {tool}")));
        }
    }
    // Where it publishes, checked before anything is built.
    let r2 = if s.push {
        if let (Some(file), None) = (env("R2_CREDENTIALS_FILE"), env("AWS_ACCESS_KEY_ID")) {
            if std::fs::File::open(&file).is_err() {
                return Err(r.fail(2, format_args!("cannot read {file}")));
            }
            read_credentials(r, &file)?;
            std::env::set_var("AWS_ACCESS_KEY_ID", env("AWS_ACCESS_KEY_ID").or_else(|| env("R2_ACCESS_KEY_ID")).unwrap_or_default());
            std::env::set_var(
                "AWS_SECRET_ACCESS_KEY",
                env("AWS_SECRET_ACCESS_KEY").or_else(|| env("R2_SECRET_ACCESS_KEY")).unwrap_or_default(),
            );
        }
        let endpoint =
            env("R2_ENDPOINT").or_else(|| env("R2_ACCOUNT_ID").map(|a| format!("https://{a}.r2.cloudflarestorage.com")));
        let (Some(endpoint), Some(bucket), Some(_)) = (endpoint, env("R2_BUCKET"), env("AWS_ACCESS_KEY_ID")) else {
            return Err(r.fail(2, "--push needs R2_BUCKET, R2_ENDPOINT (or R2_ACCOUNT_ID), and credentials"));
        };
        if which::which("aws").is_err() {
            return Err(r.fail(2, "missing: aws"));
        }
        Some(R2 { endpoint, bucket })
    } else {
        None
    };
    let installer_build = s.repo.join("scripts/build-installer-iso.sh");
    if installer && nix::unistd::access(&installer_build, nix::unistd::AccessFlags::X_OK).is_err() {
        return Err(r.fail(2, format_args!("missing {}: cannot build the live installer", installer_build.display())));
    }
    if !s.keyless && std::fs::File::open(&s.pubkey).is_err() {
        return Err(r.fail(2, format_args!("missing {}: cannot verify what the signer returns", s.pubkey.display())));
    }

    // Not optional: without it bib's kickstart erases every disk.
    let iso_config = s.repo.join("iso-config.toml");
    if !installer && std::fs::File::open(&iso_config).is_err() {
        return Err(r.fail(
            2,
            format_args!(
                "missing {}: without it bib builds an installer that erases every attached disk without asking. refusing to build.",
                iso_config.display()
            ),
        ));
    }

    // a relocated graphroot is the one storage layout bib cannot use
    let graphroot = r.text(r.cmd("podman").args(["info", "--format", "{{.Store.GraphRoot}}"]))?;
    let graphroot = graphroot.trim_end();
    if graphroot != "/var/lib/containers/storage" {
        return Err(r.fail(
            2,
            format_args!(
                "graphroot is {graphroot}, not /var/lib/containers/storage: bib's nested podman refuses a relocated store; bind-mount instead"
            ),
        ));
    }

    let iso_dir = s.work.join("iso");
    for d in ["iso", "store", "rpmmd"] {
        std::fs::create_dir_all(s.work.join(d))
            .map_err(|e| r.fail(1, format_args!("cannot make {}/{d}: {e}", s.work.display())))?;
    }

    // Resolve, then forget the tag existed
    let by_tag = format!("{}:{}", s.image, s.tag);
    say(r, &format!("resolving {by_tag}"))?;
    let inspect = r.text(r.cmd("skopeo").arg("inspect").arg(format!("docker://{by_tag}")))?;
    let inspect: Value =
        serde_json::from_str(&inspect).map_err(|e| r.fail(1, format_args!("cannot resolve {by_tag}: skopeo's answer is not JSON: {e}")))?;
    let Some(digest) = inspect["Digest"].as_str().filter(|d| !d.is_empty()) else {
        return Err(r.fail(1, format_args!("cannot resolve {by_tag}")));
    };
    let Some(version) = inspect["Labels"][VERSION_LABEL].as_str().filter(|v| !v.is_empty()) else {
        return Err(r.fail(
            1,
            format_args!("{by_tag} carries no {VERSION_LABEL} label: an ISO with no version cannot be named; build.sh stamps this on push"),
        ));
    };
    // The build host reads the version back out of this line ('ISO for
    // <version>') for its sentinel. Keep that shape.
    say(r, &format!("building {artifact} ISO for {version} ({digest}, {})", s.kind))?;

    let by_digest = format!("{}@{digest}", s.image);
    r.must(r.cmd("podman").args(["pull", "--retry", "5", &by_digest]))?;

    // The ref the installed system follows, for both kinds.
    let track_ref = format!("{}:{}", s.image, s.track);

    // an ISO a run before this one left must not be taken for this one's
    let isos = || -> Res<Vec<PathBuf>> {
        let pattern = format!("{}/**/*.iso", glob::Pattern::escape(&iso_dir.to_string_lossy()));
        let found = glob::glob(&pattern).map_err(|e| r.fail(1, format_args!("cannot look for ISOs in {}: {e}", iso_dir.display())))?;
        found.collect::<Result<_, _>>().map_err(|e| r.fail(1, format_args!("cannot look for ISOs in {}: {e}", iso_dir.display())))
    };
    for old in isos()? {
        std::fs::remove_file(&old).map_err(|e| r.fail(1, format_args!("cannot remove {}: {e}", old.display())))?;
    }
    if installer {
        // The resolved digest tagged as IMAGE:TAG, so the build and its
        // payload are that digest, and installs follow --track.
        r.must(r.cmd("podman").args(["tag", &by_digest, &by_tag]))?;
        say(r, &format!("running build-installer-iso.sh; installed systems will track {track_ref}"))?;
        r.must(
            r.cmd(&installer_build)
                .args(["--variant", &s.variant, "--image", &by_tag, "--target", &track_ref, "--out"])
                .arg(&iso_dir),
        )?;
    } else {
        build_anaconda(r, &s, &iso_config, &track_ref, digest, &by_digest)?;
    }

    let built = isos()?;
    let [src] = built.as_slice() else {
        return Err(r.fail(1, format_args!("expected one ISO from the build, found {}", built.len())));
    };

    // Name, checksum, describe. From here in the ISO's folder, so the
    // checksum manifest, the signer and the uploads see bare file names.
    let name = format!("{artifact}-{version}-x86_64.iso");
    std::fs::rename(src, iso_dir.join(&name))
        .and_then(|()| std::env::set_current_dir(&iso_dir))
        .map_err(|e| r.fail(1, format_args!("cannot name {} {name}: {e}", src.display())))?;
    let write = |file: &str, text: &str| {
        std::fs::write(file, text).map_err(|e| r.fail(1, format_args!("cannot write {}/{file}: {e}", iso_dir.display())))
    };

    // the manifest sha256sum -c reads: "<hash>  <name>"
    let iso_sha256 = hex::encode(sha256_of(r, Path::new(&name))?);
    let manifest = format!("{name}.sha256");
    write(&manifest, &format!("{iso_sha256}  {name}\n"))?;

    let built = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S+00:00").to_string();
    let sidecar = Sidecar {
        variant: artifact,
        version,
        image: &s.image,
        digest,
        tracks: &track_ref,
        built: &built,
        iso_sha256: &iso_sha256,
        installer: &s.kind,
    };
    write(&format!("{name}.json"), &json_text(r, &sidecar)?)?;

    // Sign the manifest
    say(r, &format!("signing {manifest}"))?;
    sign_manifest(r, &s, &manifest)?;
    r.out(format_args!("{iso_sha256}  {name}"))?;

    // Publish
    let Some(r2) = r2 else {
        return say(r, &format!("built {}/{name} (no --push)", iso_dir.display()));
    };
    // AWS CLI v2 sends checksum headers R2 has historically rejected. Set
    // for the rest of the run, so the commands after the first upload see
    // them as they always have.
    std::env::set_var("AWS_REQUEST_CHECKSUM_CALCULATION", "when_required");
    std::env::set_var("AWS_DEFAULT_REGION", env("AWS_DEFAULT_REGION").unwrap_or_else(|| "auto".into()));
    let aws = || r.cmd("aws");
    let put = |src: &str, key: &str| {
        r.must(aws().args(["s3", "cp", src, &format!("s3://{}/pulsar/iso/{key}", r2.bucket), "--endpoint-url", &r2.endpoint]))
    };

    say(r, "uploading dated artifacts")?;
    put(&name, &name)?;
    put(&manifest, &manifest)?;
    for suffix in [".sig", ".sigstore.json", ".pem"] {
        let file = format!("{manifest}{suffix}");
        // .sig always; the bundle from the signer, the certificate keyless
        if suffix == ".sig" || Path::new(&file).is_file() {
            put(&file, &file)?;
        }
    }
    put(&format!("{name}.json"), &format!("{name}.json"))?;

    // The stable keys the site links to come after the immutable copies;
    // keyless runs stop here.
    if s.keyless {
        return say(r, "keyless build: dated keys only, -latest untouched");
    }

    // The -latest manifest names the -latest file, and so is signed again.
    let latest = format!("{artifact}-latest-x86_64.iso");
    let latest_manifest = format!("{latest}.sha256");
    write(&latest_manifest, &format!("{iso_sha256}  {latest}\n"))?;
    say(r, &format!("signing {latest_manifest}"))?;
    sign_manifest(r, &s, &latest_manifest)?;

    say(r, "uploading -latest artifacts")?;
    put(&name, &latest)?;
    for suffix in ["", ".sig", ".sigstore.json"] {
        let file = format!("{latest_manifest}{suffix}");
        put(&file, &file)?;
    }
    put(&format!("{name}.json"), &format!("{latest}.json"))?;

    // The public half of the release key, next to what it verifies.
    put(&s.pubkey.to_string_lossy(), "cosign.pub")?;

    // The keyless era's <latest>.sig/.pem: removed, best-effort.
    for suffix in [".sig", ".pem"] {
        let key = format!("s3://{}/pulsar/iso/{latest}{suffix}", r2.bucket);
        let _ = r.status(aws().args(["s3", "rm", &key, "--endpoint-url", &r2.endpoint]).stderr(Stdio::null()))?;
    }

    say(r, &format!("published {name} and {latest}"))
}

/// bootc-image-builder's Anaconda ISO, with iso-config.toml as its
/// kickstart, the ref installs follow filled in and checked.
fn build_anaconda(r: &Runner, s: &Settings, iso_config: &Path, track_ref: &str, digest: &str, by_digest: &str) -> Res<()> {
    const PLACEHOLDER: &str = "@PULSAR_TRACK_IMGREF@";
    let rendered = s.work.join("iso-config.toml");
    let text = std::fs::read_to_string(iso_config)
        .map_err(|e| r.fail(1, format_args!("cannot read {}: {e}", iso_config.display())))?
        .replace(PLACEHOLDER, track_ref);
    std::fs::write(&rendered, &text).map_err(|e| r.fail(1, format_args!("cannot write {}: {e}", rendered.display())))?;
    let switch = format!("bootc switch --mutate-in-place --transport registry {track_ref}");
    if text.contains(PLACEHOLDER) || !text.lines().any(|l| l == switch) {
        return Err(r.fail(
            1,
            format_args!(
                "iso-config.toml no longer carries the %post that points installs at {track_ref}: without it every install stays on {digest} and never updates. refusing to build."
            ),
        ));
    }
    say(r, &format!("installed systems will track {track_ref}"))?;

    say(r, "running bootc-image-builder")?;
    let work = s.work.display();
    r.must(
        r.cmd("podman")
            .args(["run", "--rm", "--privileged", "--security-opt", "label=type:unconfined_t"])
            .args(["-v", &format!("{work}/iso:/output")])
            .args(["-v", &format!("{}:/config.toml:ro", rendered.display())])
            .args(["-v", "/var/lib/containers/storage:/var/lib/containers/storage"])
            .args(["-v", &format!("{work}/store:/store")])
            .args(["-v", &format!("{work}/rpmmd:/rpmmd")])
            .arg(&s.bib)
            .args(["build", "--type", "anaconda-iso", "--config", "/config.toml", "--rootfs", &s.rootfs])
            .args(["--progress", "verbose", by_digest]),
    )
}

/// Sign a checksum manifest (a file in the current folder): keyless with
/// cosign, or by the signer, then recorded in Rekor and verified against
/// keys/cosign.pub and the log.
fn sign_manifest(r: &Runner, s: &Settings, f: &str) -> Res<()> {
    if s.keyless {
        return r.must(r.cmd("cosign").args([
            "sign-blob",
            "--yes",
            "--output-signature",
            &format!("{f}.sig"),
            "--output-certificate",
            &format!("{f}.pem"),
            f,
        ]));
    }

    let sig = if !s.cosign_key.is_empty() {
        // Emergency local signing with a local copy of the release key: sign
        // with cosign locally (no tlog upload here) so the exact same Rekor +
        // v0.3 bundle + verify-blob pipeline runs below as with halo.
        r.must(r.cmd("cosign").args([
            "sign-blob",
            "--yes",
            "--key",
            &s.cosign_key,
            "--tlog-upload=false",
            "--output-signature",
            &format!("{f}.sig"),
            f,
        ]))?;
        let raw = std::fs::read_to_string(format!("{f}.sig"))
            .map_err(|e| r.fail(1, format_args!("cannot read {f}.sig written by cosign: {e}")))?;
        let sig = raw.trim().to_string();
        if sig.is_empty() {
            return Err(r.fail(1, format_args!("cosign wrote an empty signature for {f}")));
        }
        sig
    } else {
        // the release key lives on halo: this sends manifest bytes and gets
        // base64 back, the token on curl's stdin, never its command line
        let token = std::fs::read_to_string(&s.signer_token_file)
            .map_err(|e| r.fail(1, format_args!("cannot read the signer token from {}: {e}", s.signer_token_file)))?;
        let config = format!("header = \"Authorization: Bearer {}\"\n", token.trim_end_matches('\n'));
        let mut curl = r.cmd("curl");
        curl.args(["-sS", "--fail-with-body", "-X", "POST", "--data-binary", &format!("@{f}"), "-K", "-", "-H"]);
        curl.arg(format!("X-Pulsar-Name: {f}"));
        if !s.signer_ca_file.is_empty() {
            curl.args(["--cacert", &s.signer_ca_file]);
        }
        curl.arg(format!("{}/sign-blob", s.signer_url));
        let (status, answer) = r.output_given(&mut curl, Some(config.as_bytes()))?;
        if status != 0 {
            return Err(r.fail(status, format_args!("the signer did not sign {f} (curl status {status})")));
        }
        let answer: Option<Value> = serde_json::from_slice(&answer).ok();
        let Some(sig) = answer.as_ref().and_then(|a| a["signature"].as_str()).filter(|sig| !sig.is_empty()) else {
            return Err(r.fail(1, format_args!("signer returned no signature for {f}")));
        };
        std::fs::write(format!("{f}.sig"), format!("{sig}\n"))
            .map_err(|e| r.fail(1, format_args!("cannot write {f}.sig: {e}")))?;
        sig.to_string()
    };

    // Recorded in Rekor from here, then checked the way the site tells
    // users to: the committed key and the log's proof.
    let entry = format!("{f}.rekor.json");
    if !rekor_log(r, s, f, &sig, &entry)? {
        return Err(r.fail(1, format_args!("could not record the signature on {f} in Rekor ({})", s.rekor_url)));
    }
    rekor_bundle(r, f, &sig, &entry, &format!("{f}.sigstore.json"))?;
    let _ = std::fs::remove_file(&entry);

    let mut verify = r.cmd("cosign");
    verify.args(["verify-blob", "--key"]).arg(&s.pubkey).args(["--bundle", &format!("{f}.sigstore.json")]);
    if !s.rekor_trusted_root.is_empty() {
        verify.args(["--trusted-root", &s.rekor_trusted_root]);
    }
    if r.status(verify.arg(f))? != 0 {
        return Err(r.fail(
            1,
            format_args!(
                "signature on {f} does not verify against keys/cosign.pub and its Rekor entry (halo signed with an unknown key, or the Rekor response is invalid)"
            ),
        ));
    }
    Ok(())
}

/// What Rekor is asked to record: a hashedrekord.
#[derive(Serialize)]
struct Hashedrekord<'a> {
    #[serde(rename = "apiVersion")]
    api_version: &'a str,
    kind: &'a str,
    spec: RekordSpec<'a>,
}

#[derive(Serialize)]
struct RekordSpec<'a> {
    signature: RekordSignature<'a>,
    data: RekordData<'a>,
}

#[derive(Serialize)]
struct RekordSignature<'a> {
    content: &'a str,
    #[serde(rename = "publicKey")]
    public_key: Content<'a>,
}

#[derive(Serialize)]
struct Content<'a> {
    content: &'a str,
}

#[derive(Serialize)]
struct RekordData<'a> {
    hash: Hash<'a>,
}

#[derive(Serialize)]
struct Hash<'a> {
    algorithm: &'a str,
    value: &'a str,
}

/// Record a signature halo made offline as a hashedrekord and write the
/// log's entry to `out`. Retried, then false; a 409 means an earlier try
/// landed, and Rekor names that entry.
fn rekor_log(r: &Runner, s: &Settings, file: &str, sig: &str, out: &str) -> Res<bool> {
    let pubkey = std::fs::read(&s.pubkey).map_err(|e| r.fail(1, format_args!("cannot read {}: {e}", s.pubkey.display())))?;
    let request = Hashedrekord {
        api_version: "0.0.1",
        kind: "hashedrekord",
        spec: RekordSpec {
            signature: RekordSignature { content: sig, public_key: Content { content: &base64::engine::general_purpose::STANDARD.encode(&pubkey) } },
            data: RekordData { hash: Hash { algorithm: "sha256", value: &hex::encode(sha256_of(r, Path::new(file))?) } },
        },
    };
    let (req, headers) = (format!("{out}.req"), format!("{out}.headers"));
    std::fs::write(&req, json_text(r, &request)?).map_err(|e| r.fail(1, format_args!("cannot write {req}: {e}")))?;
    let forget_scratch = || {
        let _ = std::fs::remove_file(&req);
        let _ = std::fs::remove_file(&headers);
    };
    let rekor = &s.rekor_url;
    for attempt in 1..=5 {
        let (status, code) = r.output(
            r.cmd("curl")
                .args(["-sS", "--max-time", "30", "-o", out, "-D", &headers, "-w", "%{http_code}"])
                .args(["-H", "Content-Type: application/json", "--data-binary", &format!("@{req}")])
                .arg(format!("{rekor}/api/v1/log/entries")),
        )?;
        let code = if status == 0 { String::from_utf8_lossy(&code).trim().to_string() } else { "000".into() };
        match code.as_str() {
            "201" => {
                forget_scratch();
                return Ok(true);
            }
            "409" => {
                // the entry an earlier try landed, at the last Location
                let answered = std::fs::read_to_string(&headers).unwrap_or_default();
                let location = answered
                    .lines()
                    .filter_map(|l| l.split_once(':'))
                    .filter(|(header, _)| header.eq_ignore_ascii_case("location"))
                    .map(|(_, value)| value.trim())
                    .last()
                    .unwrap_or_default();
                if !location.is_empty() {
                    let path = location.strip_prefix(rekor.as_str()).unwrap_or(location);
                    let fetched = r.status(r.cmd("curl").args(["-fsS", "--max-time", "30", "-o", out, &format!("{rekor}{path}")]))?;
                    if fetched == 0 {
                        forget_scratch();
                        return Ok(true);
                    }
                }
            }
            refused if refused.len() == 3 && refused.starts_with('4') => {
                let body = std::fs::read(out).unwrap_or_default();
                let body = String::from_utf8_lossy(&body[..body.len().min(300)]);
                r.say(format_args!("rekor refused the entry (HTTP {refused}): {}", body.trim_end()));
                return Ok(false);
            }
            _ => {}
        }
        r.say(format_args!("rekor upload attempt {attempt} failed (HTTP {code})"));
        if attempt != 5 {
            // the sleep command, so the tests can stand in for the wait
            let _ = r.status(r.cmd("sleep").arg((attempt * 15).to_string()))?;
        }
    }
    Ok(false)
}

/// A Sigstore v0.3 bundle: what `cosign verify-blob --bundle` reads without
/// --insecure-ignore-tlog.
#[derive(Serialize)]
struct Bundle<'a> {
    #[serde(rename = "mediaType")]
    media_type: &'a str,
    #[serde(rename = "verificationMaterial")]
    verification_material: VerificationMaterial<'a>,
    #[serde(rename = "messageSignature")]
    message_signature: MessageSignature<'a>,
}

#[derive(Serialize)]
struct VerificationMaterial<'a> {
    #[serde(rename = "publicKey")]
    public_key: Hint<'a>,
    #[serde(rename = "tlogEntries")]
    tlog_entries: [TlogEntry<'a>; 1],
}

#[derive(Serialize)]
struct Hint<'a> {
    hint: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TlogEntry<'a> {
    log_index: String,
    log_id: KeyId,
    kind_version: KindVersion<'a>,
    integrated_time: String,
    inclusion_promise: InclusionPromise<'a>,
    inclusion_proof: InclusionProof<'a>,
    canonicalized_body: &'a Value,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct KeyId {
    key_id: String,
}

#[derive(Serialize)]
struct KindVersion<'a> {
    kind: &'a str,
    version: &'a str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct InclusionPromise<'a> {
    signed_entry_timestamp: &'a Value,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct InclusionProof<'a> {
    log_index: String,
    root_hash: String,
    tree_size: String,
    hashes: Vec<String>,
    checkpoint: Envelope<'a>,
}

#[derive(Serialize)]
struct Envelope<'a> {
    envelope: &'a Value,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MessageSignature<'a> {
    message_digest: MessageDigest<'a>,
    signature: &'a str,
}

#[derive(Serialize)]
struct MessageDigest<'a> {
    algorithm: &'a str,
    digest: String,
}

/// A number or a string from Rekor's entry as the string the bundle wants.
fn as_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// The bundle for `file` from its signature and the Rekor entry in `entry`.
fn rekor_bundle(r: &Runner, file: &str, sig: &str, entry: &str, out: &str) -> Res<()> {
    let bad = |why: &str| r.fail(1, format_args!("Rekor's entry for {file} ({entry}) {why}"));
    let text = std::fs::read(entry).map_err(|e| bad(&format!("cannot be read: {e}")))?;
    let doc: Value = serde_json::from_slice(&text).map_err(|e| bad(&format!("is not JSON: {e}")))?;
    // {"<uuid>": {entry}}: one entry, the one just recorded
    let e = match doc.as_object().map(|o| o.values().collect::<Vec<_>>()).as_deref() {
        Some([e]) => *e,
        _ => return Err(bad("is not one log entry")),
    };
    let proof = &e["verification"]["inclusionProof"];
    // Rekor answers in hex; Sigstore bundles want base64
    let from_hex = |v: &Value, what: &str| -> Result<String, Stop> {
        v.as_str().and_then(|h| hex::decode(h).ok()).map(|b| base64::engine::general_purpose::STANDARD.encode(&b)).ok_or_else(|| bad(&format!("has no hex {what}")))
    };
    let Some(hashes) = proof["hashes"].as_array() else {
        return Err(bad("has no inclusion proof hashes"));
    };
    let hashes = hashes.iter().map(|h| from_hex(h, "proof hash")).collect::<Result<Vec<_>, _>>()?;
    let bundle = Bundle {
        media_type: "application/vnd.dev.sigstore.bundle.v0.3+json",
        verification_material: VerificationMaterial {
            public_key: Hint { hint: "" },
            tlog_entries: [TlogEntry {
                log_index: as_text(&e["logIndex"]),
                log_id: KeyId { key_id: from_hex(&e["logID"], "logID")? },
                kind_version: KindVersion { kind: "hashedrekord", version: "0.0.1" },
                integrated_time: as_text(&e["integratedTime"]),
                inclusion_promise: InclusionPromise { signed_entry_timestamp: &e["verification"]["signedEntryTimestamp"] },
                inclusion_proof: InclusionProof {
                    log_index: as_text(&proof["logIndex"]),
                    root_hash: from_hex(&proof["rootHash"], "rootHash")?,
                    tree_size: as_text(&proof["treeSize"]),
                    hashes,
                    checkpoint: Envelope { envelope: &proof["checkpoint"] },
                },
                canonicalized_body: &e["body"],
            }],
        },
        message_signature: MessageSignature {
            message_digest: MessageDigest { algorithm: "SHA2_256", digest: base64::engine::general_purpose::STANDARD.encode(&sha256_of(r, Path::new(file))?) },
            signature: sig,
        },
    };
    std::fs::write(out, json_text(r, &bundle)?).map_err(|e| r.fail(1, format_args!("cannot write {out}: {e}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_number_from_rekor_is_its_digits_and_a_string_is_itself() {
        assert_eq!(as_text(&serde_json::json!(1764756000u64)), "1764756000");
        assert_eq!(as_text(&serde_json::json!("731")), "731");
    }
}
