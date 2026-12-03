//! build-iso: build one installer ISO, the same way everywhere (the weekly
//! build host and a workstation), then name it, checksum it, describe it,
//! sign its checksum manifest, record that signature in Rekor and, with
//! --push, upload it all to R2. The header of the original, which --help
//! prints, says why each step is the way it is.
//!
//! The commands it runs are the original's, with the same arguments, in the
//! same order: podman, skopeo, jq, sha256sum, sed, find, mv, mkdir, date,
//! base64, basenc, curl, cosign, sleep, rm, cat, aws and the installer
//! build. Only string handling is done here (cut, tr, the Location header,
//! basename). Numbers after `line` are the original's lines, for bash's own
//! error messages.

use std::ffi::OsString;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use crate::sh::{self, cmd, os, Cmd, Done, Exit, In, Out, Sh, R};

const HELP: &str = include_str!("build_iso_help.txt");

/// Pinned by digest, not :latest (see the original's comment).
const BIB_DEFAULT: &str =
    "quay.io/centos-bootc/bootc-image-builder@sha256:2b52843ea2bfda73b0a08d97e76b734393b1d3a804681b9fabb26723bd3a2f0b";

struct Run {
    sh: Sh,
    repo: PathBuf,
    bib: OsString,
    rootfs: OsString,
    kind: OsString,
    variant: OsString,
    artifact: &'static str,
    image: OsString,
    tag: OsString,
    track: OsString,
    work: PathBuf,
    push: bool,
    signer_url: OsString,
    signer_token_file: OsString,
    rekor_url: OsString,
    rekor_trusted_root: OsString,
    signer_ca_file: OsString,
    keyless: bool,
    pubkey: PathBuf,
    r2_endpoint: OsString,
    r2_bucket: OsString,
}

pub fn main() -> ! {
    let sh = Sh::new();
    let repo = sh.repo();
    let mut r = Run {
        repo,
        bib: sh::var_or("BIB", BIB_DEFAULT),
        rootfs: sh::var_or("ROOTFS", "btrfs"),
        kind: sh::var_or("PULSAR_ISO_KIND", "installer"),
        variant: OsString::new(),
        artifact: "",
        image: OsString::new(),
        tag: "latest".into(),
        track: "latest".into(),
        work: PathBuf::from(sh::var_or("PULSAR_ISO_WORK", "/var/tmp/pulsar-iso")),
        push: false,
        signer_url: sh::var("PULSAR_SIGNER_URL").unwrap_or_default(),
        signer_token_file: sh::var("PULSAR_SIGNER_TOKEN_FILE").unwrap_or_default(),
        rekor_url: sh::var_or("PULSAR_REKOR_URL", "https://rekor.sigstore.dev"),
        rekor_trusted_root: sh::var("PULSAR_REKOR_TRUSTED_ROOT").unwrap_or_default(),
        signer_ca_file: sh::var("PULSAR_SIGNER_CA_FILE").unwrap_or_default(),
        keyless: false,
        pubkey: PathBuf::new(),
        r2_endpoint: OsString::new(),
        r2_bucket: OsString::new(),
        sh,
    };
    let result = r.run();
    sh::finish(result, || Ok(()))
}

impl Run {
    /// The original's variables as they stand after its argument loop (no
    /// command runs before then): an inherited one is exported anew.
    fn export_settings(&self) {
        sh::setv("REPO", &self.repo);
        sh::setv("BIB", &self.bib);
        sh::setv("ROOTFS", &self.rootfs);
        sh::setv("KIND", &self.kind);
        sh::setv("VARIANT", &self.variant);
        sh::setv("IMAGE", &self.image);
        sh::setv("TAG", &self.tag);
        sh::setv("TRACK", &self.track);
        sh::setv("WORK", &self.work);
        sh::setv("DO_PUSH", if self.push { "yes" } else { "no" });
        sh::setv("SIGNER_URL", &self.signer_url);
        sh::setv("SIGNER_TOKEN_FILE", &self.signer_token_file);
        sh::setv("REKOR_URL", &self.rekor_url);
        sh::setv("REKOR_TRUSTED_ROOT", &self.rekor_trusted_root);
        sh::setv("SIGNER_CA_FILE", &self.signer_ca_file);
        sh::setv("KEYLESS", if self.keyless { "yes" } else { "no" });
    }

    fn say(&self, msg: &[u8]) -> R<()> {
        self.sh.out(sh::cat(&[b"\n==> ", msg, b"\n"]))
    }

    fn parse_args(&mut self) -> R<()> {
        let args: Vec<OsString> = std::env::args_os().skip(1).collect();
        let mut i = 0;
        while i < args.len() {
            let a = args[i].as_bytes();
            // `X="${2:?}"; shift`: a missing or empty value is bash's error
            let mut value = |line: u32| -> R<OsString> {
                match args.get(i + 1) {
                    Some(v) if !v.is_empty() => {
                        i += 1;
                        Ok(v.clone())
                    }
                    _ => {
                        self.sh.bash_err(line, "2: parameter null or not set");
                        Err(Exit::Code(1))
                    }
                }
            };
            match a {
                b"--kind" => self.kind = value(115)?,
                b"--variant" => self.variant = value(116)?,
                b"--image" => self.image = value(117)?,
                b"--tag" => self.tag = value(118)?,
                b"--track" => self.track = value(119)?,
                b"--work" => self.work = PathBuf::from(value(120)?),
                b"--push" => self.push = true,
                b"--signer-url" => self.signer_url = value(122)?,
                b"--signer-token-file" => self.signer_token_file = value(123)?,
                b"--signer-ca-file" => self.signer_ca_file = value(124)?,
                b"--keyless" => self.keyless = true,
                b"-h" | b"--help" => {
                    self.sh.out(HELP)?;
                    return Err(Exit::Code(0));
                }
                _ => {
                    return self.sh.die(2, sh::cat(&[b"unknown argument: ", a]));
                }
            }
            i += 1;
        }
        Ok(())
    }

    fn run(&mut self) -> R<()> {
        self.parse_args()?;
        self.export_settings();
        let sh = &self.sh;

        match self.kind.as_bytes() {
            b"installer" | b"anaconda" => {}
            k => {
                return sh.die(
                    2,
                    sh::cat(&[b"--kind (or PULSAR_ISO_KIND) must be installer or anaconda, not '", k, b"'"]),
                )
            }
        }
        self.artifact = match self.variant.as_bytes() {
            b"vanilla" => "pulsar",
            b"nvidia" => "pulsar-nvidia",
            _ => return sh.die(2, "--variant must be vanilla or nvidia"),
        };
        sh::setv("ARTIFACT", self.artifact);
        if self.image.is_empty() {
            return sh.die(2, "--image is required");
        }
        let t = self.track.as_bytes();
        if t.is_empty() || t.iter().any(|c| matches!(c, b'@' | b':' | b'/')) {
            return sh.die(2, sh::cat(&[b"--track takes a bare tag, not a reference: ", t]));
        }
        if sh::subst(sh, cmd(145, "id").arg("-u"))? != b"0" {
            return sh.die(2, "run as root: bib and image-builder need the rootful store");
        }

        if !self.keyless && (self.signer_url.is_empty() || self.signer_token_file.is_empty()) {
            sh.err("no signer configured: pass --signer-url/--signer-token-file, or --keyless\n")?;
            sh.err("an unsigned ISO is not a thing this pipeline produces\n")?;
            return Err(Exit::Code(2));
        }

        let mut tools = vec!["podman", "skopeo", "jq", "sha256sum", "cosign", "curl", "basenc"];
        if self.kind == "installer" {
            tools.extend(["image-builder", "python3"]);
        }
        sh::seta("tools");
        for tool in tools {
            sh::setv("tool", tool);
            if !sh::command_v(tool) {
                return sh.die(2, format!("missing: {tool}"));
            }
        }
        // Where it publishes, checked before anything is built.
        if self.push {
            if sh::var("R2_CREDENTIALS_FILE").is_some() && sh::var("AWS_ACCESS_KEY_ID").is_none() {
                let f = PathBuf::from(sh::var("R2_CREDENTIALS_FILE").unwrap());
                if !sh::readable(&f) {
                    return sh.die(2, sh::cat(&[b"cannot read ", sh::bytes(&f)]));
                }
                // set -a; . "${R2_CREDENTIALS_FILE}"; set +a
                source_exported(&f);
                let id = sh::var("AWS_ACCESS_KEY_ID").or_else(|| sh::var("R2_ACCESS_KEY_ID")).unwrap_or_default();
                std::env::set_var("AWS_ACCESS_KEY_ID", id);
                let secret =
                    sh::var("AWS_SECRET_ACCESS_KEY").or_else(|| sh::var("R2_SECRET_ACCESS_KEY")).unwrap_or_default();
                std::env::set_var("AWS_SECRET_ACCESS_KEY", secret);
            }
            self.r2_endpoint = match sh::var("R2_ENDPOINT") {
                Some(e) => e,
                None => match sh::var("R2_ACCOUNT_ID") {
                    Some(a) => {
                        let mut e = OsString::from("https://");
                        e.push(a);
                        e.push(".r2.cloudflarestorage.com");
                        e
                    }
                    None => OsString::new(),
                },
            };
            sh::setv("R2_ENDPOINT", &self.r2_endpoint);
            self.r2_bucket = sh::var("R2_BUCKET").unwrap_or_default();
            if self.r2_endpoint.is_empty() || self.r2_bucket.is_empty() || sh::var("AWS_ACCESS_KEY_ID").is_none() {
                return sh.die(2, "--push needs R2_BUCKET, R2_ENDPOINT (or R2_ACCOUNT_ID), and credentials");
            }
            if !sh::command_v("aws") {
                return sh.die(2, "missing: aws");
            }
        }
        let installer_build = self.repo.join("scripts/build-installer-iso.sh");
        sh::setv("INSTALLER_BUILD", &installer_build);
        if self.kind == "installer" && !sh::executable(&installer_build) {
            return sh.die(
                2,
                sh::cat(&[b"missing ", sh::bytes(&installer_build), b": cannot build the live installer"]),
            );
        }

        self.pubkey = self.repo.join("keys/cosign.pub");
        sh::setv("PUBKEY", &self.pubkey);
        if !self.keyless && !sh::readable(&self.pubkey) {
            return sh.die(
                2,
                sh::cat(&[b"missing ", sh::bytes(&self.pubkey), b": cannot verify what the signer returns"]),
            );
        }

        // Not optional: without it bib's kickstart erases every disk.
        let iso_config = self.repo.join("iso-config.toml");
        sh::setv("ISO_CONFIG", &iso_config);
        if self.kind == "anaconda" && !sh::readable(&iso_config) {
            sh.err(sh::cat(&[b"missing ", sh::bytes(&iso_config), b": without it bib builds an installer that\n"]))?;
            sh.err("erases every attached disk without asking. refusing to build.\n")?;
            return Err(Exit::Code(2));
        }

        // a relocated graphroot is the one storage layout bib cannot use
        let graphroot =
            sh::assign(sh, cmd(208, "podman").args(["info", "--format", "{{.Store.GraphRoot}}"]), In::Inherit)?;
        sh::setv("GRAPHROOT", os(graphroot.clone()));
        if graphroot != b"/var/lib/containers/storage" {
            sh.err(sh::cat(&[b"graphroot is ", &graphroot, b", not /var/lib/containers/storage\n"]))?;
            sh.err("bib's nested podman refuses a relocated store; bind-mount instead\n")?;
            return Err(Exit::Code(2));
        }

        let work = self.work.clone();
        let w = |s: &str| -> PathBuf { PathBuf::from(os(sh::cat(&[sh::bytes(&work), b"/", s.as_bytes()]))) };
        sh::must(sh, cmd(215, "mkdir").arg("-p").arg(w("iso")).arg(w("store")).arg(w("rpmmd")))?;

        // Resolve, then forget the tag existed
        let image = self.image.as_bytes().to_vec();
        let tag = self.tag.as_bytes().to_vec();
        self.say(&sh::cat(&[b"resolving ", &image, b":", &tag]))?;
        let inspect = sh::assign(
            sh,
            cmd(223, "skopeo").arg("inspect").arg(os(sh::cat(&[b"docker://", &image, b":", &tag]))),
            In::Inherit,
        )?;
        sh::setv("inspect", os(inspect.clone()));
        let here = sh::cat(&[&inspect, b"\n"]);
        let digest = sh::assign(sh, cmd(224, "jq").args(["-r", ".Digest"]), In::Bytes(here.clone()))?;
        sh::setv("DIGEST", os(digest.clone()));
        let version = sh::assign(
            sh,
            cmd(225, "jq").args(["-r", ".Labels[\"org.opencontainers.image.version\"] // empty"]),
            In::Bytes(here),
        )?;
        sh::setv("VERSION", os(version.clone()));
        if digest.is_empty() {
            return sh.die(1, sh::cat(&[b"cannot resolve ", &image, b":", &tag]));
        }
        if version.is_empty() {
            sh.err(sh::cat(&[&image, b":", &tag, b" carries no org.opencontainers.image.version label\n"]))?;
            sh.err("an ISO with no version cannot be named; build.sh stamps this on push\n")?;
            return Err(Exit::Code(1));
        }
        // run-iso.sh on the build host reads the version back out of this
        // line ('ISO for <version>') for its sentinel. Keep that shape.
        self.say(&sh::cat(&[
            b"building ",
            self.artifact.as_bytes(),
            b" ISO for ",
            &version,
            b" (",
            &digest,
            b", ",
            self.kind.as_bytes(),
            b")",
        ]))?;

        let by_digest = os(sh::cat(&[&image, b"@", &digest]));
        sh::must(sh, cmd(236, "podman").args(["pull", "--retry", "5"]).arg(&by_digest))?;

        // The ref the installed system follows, for both kinds.
        let track_ref = sh::cat(&[&image, b":", self.track.as_bytes()]);
        sh::setv("TRACK_REF", os(track_ref.clone()));

        // an ISO a run before this one left must not be taken for this one's
        sh::must(sh, cmd(311, "mkdir").arg("-p").arg(w("iso")))?;
        sh::must(sh, cmd(312, "find").arg(w("iso")).args(["-name", "*.iso", "-delete"]))?;
        if self.kind == "anaconda" {
            self.build_anaconda(&iso_config, &track_ref, &digest, &by_digest)?;
        } else {
            self.build_installer(&installer_build, &track_ref, &by_digest)?;
        }
        let sh = &self.sh;

        let found = sh::run(sh, cmd(315, "find").arg(w("iso")).args(["-name", "*.iso"]), In::Inherit, Out::Capture)?;
        let isos = sh::lines(&found.out);
        sh::seta("isos");
        if isos.len() != 1 {
            return sh.die(1, format!("expected one ISO from the build, found {}", isos.len()));
        }
        let src = os(isos[0].clone());
        sh::setv("src", &src);

        // Name, checksum, describe
        let name = sh::cat(&[self.artifact.as_bytes(), b"-", &version, b"-x86_64.iso"]);
        sh::setv("NAME", os(name.clone()));
        let name_s = |suffix: &str| os(sh::cat(&[&name, suffix.as_bytes()]));
        sh::must(sh, cmd(323, "mv").arg(&src).arg(os(sh::cat(&[sh::bytes(&w("iso")), b"/", &name]))))?;
        sh.cd(324, &w("iso"))?;

        sh::run(sh, cmd(330, "sha256sum").arg(os(name.clone())), In::Inherit, Out::File(name_s(".sha256").into(), false))?
            .check()?;
        let iso_sha256 = sh::subst_text(&cut_f1(&read_or_cut_err(sh, 331, &PathBuf::from(name_s(".sha256")))?));
        sh::setv("ISO_SHA256", os(iso_sha256.clone()));

        let built = sh::subst(sh, cmd(342, "date").args(["-u", "-Iseconds"]))?;
        sh::run(
            sh,
            cmd(336, "jq")
                .arg("-n")
                .args([OsString::from("--arg"), "variant".into(), self.artifact.into()])
                .args([OsString::from("--arg"), "version".into(), os(version.clone())])
                .args([OsString::from("--arg"), "image".into(), self.image.clone()])
                .args([OsString::from("--arg"), "digest".into(), os(digest.clone())])
                .args([OsString::from("--arg"), "tracks".into(), os(track_ref.clone())])
                .args([OsString::from("--arg"), "built".into(), os(built)])
                .args([OsString::from("--arg"), "iso_sha256".into(), os(iso_sha256)])
                .args([OsString::from("--arg"), "installer".into(), self.kind.clone()])
                .arg(
                    "{variant: $variant, version: $version, image: $image, digest: $digest,\n    tracks: $tracks, built: $built, iso_sha256: $iso_sha256,\n    installer: $installer}",
                ),
            In::Inherit,
            Out::File(name_s(".json").into(), false),
        )?
        .check()?;

        // Sign the manifest
        self.say(&sh::cat(&[b"signing ", &name, b".sha256"]))?;
        self.sign_manifest(&sh::cat(&[&name, b".sha256"]))?;
        let sh = &self.sh;
        sh::must(sh, cmd(469, "cat").arg(name_s(".sha256")))?;

        // Publish
        if !self.push {
            self.say(&sh::cat(&[b"built ", sh::bytes(&w("iso")), b"/", &name, b" (no --push)"]))?;
            return Err(Exit::Code(0));
        }

        // AWS CLI v2 sends checksum headers R2 has historically rejected.
        std::env::set_var("AWS_REQUEST_CHECKSUM_CALCULATION", "when_required");
        std::env::set_var("AWS_DEFAULT_REGION", sh::var_or("AWS_DEFAULT_REGION", "auto"));

        self.say(b"uploading dated artifacts")?;
        self.put(483, &name, &name)?;
        self.put(484, &sh::cat(&[&name, b".sha256"]), &sh::cat(&[&name, b".sha256"]))?;
        self.put(485, &sh::cat(&[&name, b".sha256.sig"]), &sh::cat(&[&name, b".sha256.sig"]))?;
        let sigstore = sh::cat(&[&name, b".sha256.sigstore.json"]);
        if sh::is_file(Path::new(&os(sigstore.clone()))) {
            self.put(486, &sigstore, &sigstore)?;
        }
        let pem = sh::cat(&[&name, b".sha256.pem"]);
        if sh::is_file(Path::new(&os(pem.clone()))) {
            self.put(487, &pem, &pem)?;
        }
        self.put(488, &sh::cat(&[&name, b".json"]), &sh::cat(&[&name, b".json"]))?;

        // The stable keys the site links to come after the immutable copies;
        // keyless runs stop here.
        if self.keyless {
            self.say(b"keyless build: dated keys only, -latest untouched")?;
            return Err(Exit::Code(0));
        }

        let latest = sh::cat(&[self.artifact.as_bytes(), b"-latest-x86_64.iso"]);
        sh::setv("LATEST", os(latest.clone()));
        // The -latest manifest is regenerated with the latest filename, and
        // so signed again.
        let expr = sh::cat(&[b"s|  ", &name, b"$|  ", &latest, b"|"]);
        sh::run(
            &self.sh,
            cmd(505, "sed").arg(os(expr)).arg(name_s(".sha256")),
            In::Inherit,
            Out::File(os(sh::cat(&[&latest, b".sha256"])).into(), false),
        )?
        .check()?;
        self.say(&sh::cat(&[b"signing ", &latest, b".sha256"]))?;
        self.sign_manifest(&sh::cat(&[&latest, b".sha256"]))?;

        self.say(b"uploading -latest artifacts")?;
        self.put(510, &name, &latest)?;
        self.put(511, &sh::cat(&[&latest, b".sha256"]), &sh::cat(&[&latest, b".sha256"]))?;
        self.put(512, &sh::cat(&[&latest, b".sha256.sig"]), &sh::cat(&[&latest, b".sha256.sig"]))?;
        self.put(513, &sh::cat(&[&latest, b".sha256.sigstore.json"]), &sh::cat(&[&latest, b".sha256.sigstore.json"]))?;
        self.put(514, &sh::cat(&[&name, b".json"]), &sh::cat(&[&latest, b".json"]))?;

        // The public half of the release key, next to what it verifies.
        let pubkey = self.pubkey.as_os_str().as_bytes().to_vec();
        self.put(519, &pubkey, b"cosign.pub")?;

        // The keyless era's <latest>.sig/.pem: removed, best-effort.
        let sh = &self.sh;
        for (line, ext) in [(525, ".sig"), (526, ".pem")] {
            let dest = sh::cat(&[b"s3://", self.r2_bucket.as_bytes(), b"/pulsar/iso/", &latest, ext.as_bytes()]);
            sh::run(
                sh,
                cmd(line, "aws")
                    .args(["s3", "rm"])
                    .arg(os(dest))
                    .arg("--endpoint-url")
                    .arg(&self.r2_endpoint)
                    .stderr(sh::Err2::Null),
                In::Inherit,
                Out::Inherit,
            )?;
        }

        self.say(&sh::cat(&[b"published ", &name, b" and ", &latest]))?;
        Ok(())
    }

    /// `put SRC KEY`: `aws s3 cp SRC s3://BUCKET/pulsar/iso/KEY --endpoint-url E`
    /// (`_caller` is the line of the call; bash names the function's own,
    /// 480, in its messages)
    fn put(&self, _caller: u32, src: &[u8], key: &[u8]) -> R<()> {
        let dest = sh::cat(&[b"s3://", self.r2_bucket.as_bytes(), b"/pulsar/iso/", key]);
        sh::must(
            &self.sh,
            cmd(480, "aws")
                .args(["s3", "cp"])
                .arg(os(src.to_vec()))
                .arg(os(dest))
                .arg("--endpoint-url")
                .arg(&self.r2_endpoint),
        )
    }

    /// bootc-image-builder's Anaconda ISO, with iso-config.toml as its
    /// kickstart, the ref installs follow filled in and checked.
    fn build_anaconda(&self, iso_config: &Path, track_ref: &[u8], digest: &[u8], by_digest: &OsString) -> R<()> {
        let sh = &self.sh;
        let rendered = PathBuf::from(os(sh::cat(&[sh::bytes(&self.work), b"/iso-config.toml"])));
        let _l = sh::local("rendered", Some(rendered.as_os_str()));
        let expr = sh::cat(&[b"s|@PULSAR_TRACK_IMGREF@|", track_ref, b"|g"]);
        sh::run(sh, cmd(254, "sed").arg(os(expr)).arg(iso_config), In::Inherit, Out::File(rendered.clone(), false))?
            .check()?;
        let text = std::fs::read(&rendered).unwrap_or_default();
        let want = sh::cat(&[b"bootc switch --mutate-in-place --transport registry ", track_ref]);
        let placeholder = contains(&text, b"@PULSAR_TRACK_IMGREF@");
        let has_line = text.split(|&c| c == b'\n').any(|l| l == want.as_slice());
        if placeholder || !has_line {
            sh.err(sh::cat(&[
                b"iso-config.toml no longer carries the %post that points installs at ",
                track_ref,
                b"\n",
            ]))?;
            sh.err(sh::cat(&[b"without it every install stays on ", digest, b" and never updates. refusing to build.\n"]))?;
            return Err(Exit::Code(1));
        }
        self.say(&sh::cat(&[b"installed systems will track ", track_ref]))?;

        self.say(b"running bootc-image-builder")?;
        let work = sh::bytes(&self.work);
        sh::must(
            sh,
            cmd(278, "podman")
                .args(["run", "--rm", "--privileged", "--security-opt", "label=type:unconfined_t", "-v"])
                .arg(os(sh::cat(&[work, b"/iso:/output"])))
                .arg("-v")
                .arg(os(sh::cat(&[sh::bytes(&rendered), b":/config.toml:ro"])))
                .arg("-v")
                .arg("/var/lib/containers/storage:/var/lib/containers/storage")
                .arg("-v")
                .arg(os(sh::cat(&[work, b"/store:/store"])))
                .arg("-v")
                .arg(os(sh::cat(&[work, b"/rpmmd:/rpmmd"])))
                .arg(&self.bib)
                .args(["build", "--type", "anaconda-iso", "--config", "/config.toml", "--rootfs"])
                .arg(&self.rootfs)
                .args(["--progress", "verbose"])
                .arg(by_digest),
        )
    }

    /// Pulsar's live installer: the resolved digest tagged as IMAGE:TAG, so
    /// the build and its payload are that digest, and installs follow
    /// --track.
    fn build_installer(&self, installer_build: &Path, track_ref: &[u8], by_digest: &OsString) -> R<()> {
        let sh = &self.sh;
        let by_tag = os(sh::cat(&[self.image.as_bytes(), b":", self.tag.as_bytes()]));
        sh::must(sh, cmd(300, "podman").arg("tag").arg(by_digest).arg(&by_tag))?;
        self.say(&sh::cat(&[b"running build-installer-iso.sh; installed systems will track ", track_ref]))?;
        sh::must(
            sh,
            cmd(302, installer_build)
                .arg("--variant")
                .arg(&self.variant)
                .arg("--image")
                .arg(&by_tag)
                .arg("--target")
                .arg(os(track_ref.to_vec()))
                .arg("--out")
                .arg(os(sh::cat(&[sh::bytes(&self.work), b"/iso"]))),
        )
    }

    /// Sign a checksum manifest: keyless with cosign, or by the signer, then
    /// recorded in Rekor and verified against keys/cosign.pub and the log.
    fn sign_manifest(&self, f: &[u8]) -> R<()> {
        let sh = &self.sh;
        let _l = sh::local("f", Some(&os(f.to_vec())));
        let fs = |suffix: &str| os(sh::cat(&[f, suffix.as_bytes()]));
        if self.keyless {
            return sh::must(
                sh,
                cmd(423, "cosign")
                    .args(["sign-blob", "--yes", "--output-signature"])
                    .arg(fs(".sig"))
                    .arg("--output-certificate")
                    .arg(fs(".pem"))
                    .arg(os(f.to_vec())),
            );
        }

        // the release key lives on halo: this sends manifest bytes and gets
        // base64 back, the token on curl's stdin, never its command line
        let _c = sh::local("curl_args", None);
        let mut curl = cmd(441, "curl")
            .args(["-sS", "--fail-with-body", "-X", "POST", "--data-binary"])
            .arg(os(sh::cat(&[b"@", f])))
            .args(["-K", "-", "-H"])
            .arg(os(sh::cat(&[b"X-Pulsar-Name: ", &sh::basename(f, b"")])));
        if !self.signer_ca_file.is_empty() {
            curl = curl.arg("--cacert").arg(&self.signer_ca_file);
        }
        let token = sh::subst(sh, cmd(440, "cat").arg(&self.signer_token_file))?;
        let config = sh::cat(&[b"header = \"Authorization: Bearer ", &token, b"\"\n"]);
        let curl = curl.arg(os(sh::cat(&[self.signer_url.as_bytes(), b"/sign-blob"])));
        let jq = cmd(442, "jq").args(["-r", ".signature // empty"]);
        sh::pipeline(sh, vec![curl, jq], In::Bytes(config), Out::File(fs(".sig").into(), false))?.check()?;
        if !sh::nonempty(Path::new(&fs(".sig"))) {
            return sh.die(1, sh::cat(&[b"signer returned no signature for ", f]));
        }

        // Recorded in Rekor from here, then checked the way the site tells
        // users to: the committed key and the log's proof.
        let sig = std::fs::read(fs(".sig")).unwrap_or_default();
        let raw: Vec<u8> = sig.into_iter().filter(|&c| c != b'\n').collect();
        if let Err(e) = std::fs::write(fs(".sig.raw"), raw) {
            sh.bash_err(
                449,
                sh::cat(&[f, b".sig.raw: ", sh::strerror(e.raw_os_error().unwrap_or(0)).as_bytes()]),
            );
            return Err(Exit::Code(1));
        }
        let entry = sh::cat(&[f, b".rekor.json"]);
        if !self.rekor_log(f, &sh::cat(&[f, b".sig.raw"]), &entry)? {
            return sh.die(
                1,
                sh::cat(&[b"could not record the signature on ", f, b" in Rekor (", self.rekor_url.as_bytes(), b")"]),
            );
        }
        self.rekor_bundle(f, &sh::cat(&[f, b".sig.raw"]), &entry, &sh::cat(&[f, b".sigstore.json"]))?;
        sh::must(sh, cmd(453, "rm").arg("-f").arg(fs(".sig.raw")).arg(fs(".rekor.json")))?;

        let _r = sh::local("root", None);
        let mut verify = cmd(457, "cosign")
            .args(["verify-blob", "--key"])
            .arg(&self.pubkey)
            .arg("--bundle")
            .arg(fs(".sigstore.json"));
        if !self.rekor_trusted_root.is_empty() {
            verify = verify.arg("--trusted-root").arg(&self.rekor_trusted_root);
        }
        if sh::run0(sh, verify.arg(os(f.to_vec())))? != 0 {
            sh.err(sh::cat(&[b"signature on ", f, b" does not verify against keys/cosign.pub and its Rekor entry\n"]))?;
            sh.err("halo is signing with a key this repo has never heard of, or the log answer is bad\n")?;
            return Err(Exit::Code(1));
        }
        Ok(())
    }

    /// `$(sha256sum FILE | cut -d' ' -f1)`
    fn sha256_of(&self, line: u32, file: &[u8]) -> R<Vec<u8>> {
        let d = sh::run(&self.sh, cmd(line, "sha256sum").arg(os(file.to_vec())), In::Inherit, Out::Capture)?;
        Ok(sh::subst_text(&cut_f1(&d.out)))
    }

    /// Record a signature halo made offline as a hashedrekord and write the
    /// log's entry to `out`. Retried, then false; a 409 means an earlier try
    /// landed, and Rekor names that entry. Called after `||` in the
    /// original, so a failing command in here does not end the run.
    fn rekor_log(&self, file: &[u8], sig: &[u8], out: &[u8]) -> R<bool> {
        let sh = &self.sh;
        let _locals = [
            sh::local("file", Some(&os(file.to_vec()))),
            sh::local("sig", Some(&os(sig.to_vec()))),
            sh::local("out", Some(&os(out.to_vec()))),
            sh::local("code", None),
            sh::local("location", None),
            sh::local("attempt", None),
        ];
        let o = |suffix: &str| os(sh::cat(&[out, suffix.as_bytes()]));
        let pubkey = sh::subst(sh, cmd(362, "base64").arg("-w0").arg(&self.pubkey))?;
        let h = self.sha256_of(363, file)?;
        sh::run(
            sh,
            cmd(362, "jq")
                .arg("-n")
                .args([OsString::from("--rawfile"), "sig".into(), os(sig.to_vec())])
                .args([OsString::from("--arg"), "pub".into(), os(pubkey)])
                .args([OsString::from("--arg"), "h".into(), os(h)])
                .arg("{apiVersion: \"0.0.1\", kind: \"hashedrekord\", spec: {\n        signature: {content: $sig, publicKey: {content: $pub}},\n        data: {hash: {algorithm: \"sha256\", value: $h}}}}"),
            In::Inherit,
            Out::File(o(".req").into(), false),
        )?;
        let rekor = self.rekor_url.as_bytes();
        for attempt in 1..=5 {
            sh::setv("attempt", attempt.to_string());
            let d = sh::run(
                sh,
                // a $(...) names the line it closes on
                cmd(370, "curl")
                    .args(["-sS", "--max-time", "30", "-o"])
                    .arg(os(out.to_vec()))
                    .arg("-D")
                    .arg(o(".headers"))
                    .args(["-w", "%{http_code}", "-H", "Content-Type: application/json", "--data-binary"])
                    .arg(os(sh::cat(&[b"@", out, b".req"])))
                    .arg(os(sh::cat(&[rekor, b"/api/v1/log/entries"])))
                    .whole_subst(),
                In::Inherit,
                Out::Capture,
            )?;
            let code = if d.ok() { d.text() } else { b"000".to_vec() };
            sh::setv("code", os(code.clone()));
            let rm = || cmd(372, "rm").arg("-f").arg(o(".req")).arg(o(".headers"));
            match code.as_slice() {
                b"201" => {
                    sh::run0(sh, rm())?;
                    return Ok(true);
                }
                b"409" => {
                    let location = match std::fs::read(o(".headers")) {
                        Ok(h) => location_of(&h),
                        Err(e) => {
                            sh.bash_err(
                                374,
                                sh::cat(&[out, b".headers: ", sh::strerror(e.raw_os_error().unwrap_or(0)).as_bytes()]),
                            );
                            Vec::new()
                        }
                    };
                    sh::setv("location", os(location.clone()));
                    if !location.is_empty() {
                        let rest = location.strip_prefix(rekor).unwrap_or(&location);
                        let got = sh::run0(
                            sh,
                            cmd(375, "curl")
                                .args(["-fsS", "--max-time", "30", "-o"])
                                .arg(os(out.to_vec()))
                                .arg(os(sh::cat(&[rekor, rest]))),
                        )?;
                        if got == 0 {
                            sh::run0(sh, rm().line_at(376))?;
                            return Ok(true);
                        }
                    }
                }
                c if c.len() == 3 && c[0] == b'4' => {
                    let body = std::fs::read(os(out.to_vec())).map(|b| sh::subst_text(&b[..b.len().min(300)])).unwrap_or_default();
                    sh.err(sh::cat(&[b"rekor refused the entry (HTTP ", c, b"): ", &body, b"\n"]))?;
                    return Ok(false);
                }
                _ => {}
            }
            sh.err(sh::cat(&[format!("rekor upload attempt {attempt} failed (HTTP ").as_bytes(), &code, b")\n"]))?;
            if attempt != 5 {
                sh::run0(sh, cmd(383, "sleep").arg((attempt * 15).to_string()))?;
            }
        }
        Ok(false)
    }

    /// Rekor answers in hex; Sigstore bundles want base64:
    /// `printf '%s' H | tr a-f A-F | basenc --base16 -d | base64 -w0`
    /// (`_caller` is the line of the call; bash names the function's own,
    /// 353, in its messages)
    fn hex_b64(&self, _caller: u32, hex: &[u8]) -> R<Vec<u8>> {
        let line = 353;
        let upper: Vec<u8> = hex.iter().map(|c| if (b'a'..=b'f').contains(c) { c - 32 } else { *c }).collect();
        let d = sh::pipeline(
            &self.sh,
            vec![cmd(line, "basenc").args(["--base16", "-d"]), cmd(line, "base64").arg("-w0")],
            In::Bytes(upper),
            Out::Capture,
        )?;
        Ok(d.out)
    }

    /// A Sigstore v0.3 bundle for `file` from its signature and Rekor entry:
    /// what `cosign verify-blob --bundle` reads without
    /// --insecure-ignore-tlog. errexit applies in here.
    fn rekor_bundle(&self, file: &[u8], sig: &[u8], entry: &[u8], out: &[u8]) -> R<()> {
        let sh = &self.sh;
        let _locals = [
            sh::local("file", Some(&os(file.to_vec()))),
            sh::local("sig", Some(&os(sig.to_vec()))),
            sh::local("entry", Some(&os(entry.to_vec()))),
            sh::local("out", Some(&os(out.to_vec()))),
            sh::local("e", None),
            sh::local("hashes", None),
        ];
        let e = sh::assign(sh, cmd(394, "jq").args(["-c", "to_entries[0].value"]).arg(os(entry.to_vec())), In::Inherit)?;
        sh::setv("e", os(e.clone()));
        let here = sh::cat(&[&e, b"\n"]);

        // hashes="$(jq -r '...hashes[]' <<<"${e}" | while read -r h; do
        //   hex_b64 "${h}"; echo; done | jq -R . | jq -s -c .)"
        let first = sh::run(
            sh,
            cmd(396, "jq").args(["-r", ".verification.inclusionProof.hashes[]"]),
            In::Bytes(here.clone()),
            Out::Capture,
        )?;
        let mut looped = Vec::new();
        {
            // the loop runs in a subshell: its h never reaches the function
            let _h = sh::local("h", None);
            for h in read_r_lines(&first.out) {
                sh::setv("h", os(h.clone()));
                looped.extend(self.hex_b64(396, &h)?);
                looped.push(b'\n');
            }
        }
        let rest = sh::pipeline(
            sh,
            vec![cmd(396, "jq").args(["-R", "."]), cmd(396, "jq").args(["-s", "-c", "."])],
            In::Bytes(looped),
            Out::Capture,
        )?;
        let mut statuses = first.statuses.clone();
        statuses.push(0);
        statuses.extend(rest.statuses.iter().skip(1));
        let all = Done { statuses, out: rest.out };
        let all = all.check()?;
        let hashes = all.text();
        sh::setv("hashes", os(hashes.clone()));

        let logid_hex = sh::subst_text(
            &sh::run(sh, cmd(398, "jq").args(["-r", ".logID"]), In::Bytes(here.clone()), Out::Capture)?.out,
        );
        let logid = sh::subst_text(&self.hex_b64(398, &logid_hex)?);
        let root_hex = sh::subst_text(
            &sh::run(
                sh,
                cmd(399, "jq").args(["-r", ".verification.inclusionProof.rootHash"]),
                In::Bytes(here),
                Out::Capture,
            )?
            .out,
        );
        let root = sh::subst_text(&self.hex_b64(399, &root_hex)?);
        let dig_hex = self.sha256_of(400, file)?;
        let dig = sh::subst_text(&self.hex_b64(400, &dig_hex)?);
        sh::run(
            sh,
            cmd(397, "jq")
                .arg("-n")
                .args([OsString::from("--argjson"), "e".into(), os(e)])
                .args([OsString::from("--argjson"), "hashes".into(), os(hashes)])
                .args([OsString::from("--rawfile"), "sig".into(), os(sig.to_vec())])
                .args([OsString::from("--arg"), "logid".into(), os(logid)])
                .args([OsString::from("--arg"), "root".into(), os(root)])
                .args([OsString::from("--arg"), "dig".into(), os(dig)])
                .arg(BUNDLE),
            In::Inherit,
            Out::File(os(out.to_vec()).into(), false),
        )?
        .check()?;
        Ok(())
    }
}

/// The bundle's jq program, as the original wrote it.
const BUNDLE: &str = r#"{
    mediaType: "application/vnd.dev.sigstore.bundle.v0.3+json",
    verificationMaterial: {
      publicKey: {hint: ""},
      tlogEntries: [{
        logIndex: ($e.logIndex | tostring), logId: {keyId: $logid},
        kindVersion: {kind: "hashedrekord", version: "0.0.1"},
        integratedTime: ($e.integratedTime | tostring),
        inclusionPromise: {signedEntryTimestamp: $e.verification.signedEntryTimestamp},
        inclusionProof: {
          logIndex: ($e.verification.inclusionProof.logIndex | tostring),
          rootHash: $root, treeSize: ($e.verification.inclusionProof.treeSize | tostring),
          hashes: $hashes, checkpoint: {envelope: $e.verification.inclusionProof.checkpoint}},
        canonicalizedBody: $e.body}]},
    messageSignature: {messageDigest: {algorithm: "SHA2_256", digest: $dig}, signature: $sig}}"#;

trait LineAt {
    fn line_at(self, line: u32) -> Self;
}

impl LineAt for Cmd {
    fn line_at(mut self, line: u32) -> Cmd {
        self.line = line;
        self
    }
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

/// `cut -d' ' -f1`: each line's text up to its first space (a line without
/// one whole).
pub fn cut_f1(b: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for l in sh::lines(b) {
        let f = l.split(|&c| c == b' ').next().unwrap_or(&[]);
        out.extend_from_slice(f);
        out.push(b'\n');
    }
    out
}

/// `$(cut -d' ' -f1 FILE)` in an assignment: cut's own error if the file
/// can't be read, and errexit.
fn read_or_cut_err(sh: &Sh, _line: u32, p: &Path) -> R<Vec<u8>> {
    match std::fs::read(p) {
        Ok(b) => Ok(b),
        Err(e) => {
            sh.err(sh::cat(&[b"cut: ", sh::bytes(p), b": ", sh::strerror(e.raw_os_error().unwrap_or(0)).as_bytes(), b"\n"]))?;
            Err(Exit::Code(1))
        }
    }
}

/// `tr -d '\r' < HEADERS | sed -n 's/^[Ll]ocation: *//p' | tail -1`
pub fn location_of(headers: &[u8]) -> Vec<u8> {
    let clean: Vec<u8> = headers.iter().copied().filter(|&c| c != b'\r').collect();
    let mut found = None;
    for l in sh::lines(&clean) {
        if l.len() >= 9 && (l[0] == b'L' || l[0] == b'l') && &l[1..9] == b"ocation:" {
            let mut v = &l[9..];
            while v.first() == Some(&b' ') {
                v = &v[1..];
            }
            found = Some(v.to_vec());
        }
    }
    found.unwrap_or_default()
}

/// The lines `while read -r h` sees: whitespace at either end taken off, a
/// last line without a newline not read.
pub fn read_r_lines(b: &[u8]) -> Vec<Vec<u8>> {
    let mut v = Vec::new();
    let mut rest = b;
    while let Some(i) = rest.iter().position(|&c| c == b'\n') {
        let l = &rest[..i];
        let s = l.iter().position(|c| !matches!(c, b' ' | b'\t')).unwrap_or(l.len());
        let e = l.iter().rposition(|c| !matches!(c, b' ' | b'\t')).map_or(s, |x| x + 1);
        v.push(l[s..e.max(s)].to_vec());
        rest = &rest[i + 1..];
    }
    v
}

/// `set -a; . FILE; set +a` for the file the build host writes
/// (`NAME=value` lines): every assignment set and exported. Quotes, a
/// leading `export` and comments are read as the shell would; anything
/// else a shell could do in that file is not run.
pub fn source_exported(p: &Path) {
    let text = std::fs::read(p).unwrap_or_default();
    for (k, v) in parse_assignments(&text) {
        std::env::set_var(os(k), os(v));
    }
}

pub fn parse_assignments(text: &[u8]) -> Vec<(Vec<u8>, Vec<u8>)> {
    let mut out = Vec::new();
    for line in text.split(|&c| c == b'\n') {
        let mut l = line;
        while matches!(l.first(), Some(b' ' | b'\t')) {
            l = &l[1..];
        }
        if l.starts_with(b"export ") {
            l = &l[7..];
            while matches!(l.first(), Some(b' ' | b'\t')) {
                l = &l[1..];
            }
        }
        let Some(eq) = l.iter().position(|&c| c == b'=') else { continue };
        let name = &l[..eq];
        if name.is_empty()
            || !(name[0].is_ascii_alphabetic() || name[0] == b'_')
            || !name.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'_')
        {
            continue;
        }
        let mut value = Vec::new();
        let mut rest = &l[eq + 1..];
        while let Some(&c) = rest.first() {
            match c {
                b'\'' => {
                    let end = rest[1..].iter().position(|&x| x == b'\'').map_or(rest.len(), |i| i + 1);
                    value.extend_from_slice(&rest[1..end.min(rest.len())]);
                    rest = rest.get(end + 1..).unwrap_or(&[]);
                }
                b'"' => {
                    let mut i = 1;
                    while i < rest.len() && rest[i] != b'"' {
                        if rest[i] == b'\\' && i + 1 < rest.len() && matches!(rest[i + 1], b'"' | b'\\' | b'$' | b'`') {
                            i += 1;
                        }
                        value.push(rest[i]);
                        i += 1;
                    }
                    rest = rest.get(i + 1..).unwrap_or(&[]);
                }
                b'\\' if rest.len() > 1 => {
                    value.push(rest[1]);
                    rest = &rest[2..];
                }
                b' ' | b'\t' | b';' | b'#' => break,
                _ => {
                    value.push(c);
                    rest = &rest[1..];
                }
            }
        }
        out.push((name.to_vec(), value));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_build_hosts_credentials_file_is_read_as_the_shell_would() {
        let got = parse_assignments(
            b"# r2\nexport R2_ACCESS_KEY_ID=\"quoted id\"\nR2_SECRET_ACCESS_KEY='single q' # c\nR2_BUCKET=b\\ c\n1BAD=x\nnot an assignment\n",
        );
        let got: Vec<(String, String)> =
            got.into_iter().map(|(k, v)| (String::from_utf8(k).unwrap(), String::from_utf8(v).unwrap())).collect();
        assert_eq!(
            got,
            [
                ("R2_ACCESS_KEY_ID".to_string(), "quoted id".to_string()),
                ("R2_SECRET_ACCESS_KEY".into(), "single q".into()),
                ("R2_BUCKET".into(), "b c".into()),
            ]
        );
    }

    #[test]
    fn the_location_rekor_names_is_the_last_one_crs_and_case_aside() {
        assert_eq!(location_of(b"HTTP/1.1 409\r\nLocation: /a\r\nlocation:   /b\r\n\r\n"), b"/b");
        assert_eq!(location_of(b"HTTP/1.1 409\r\n\r\n"), b"");
    }

    #[test]
    fn read_r_takes_the_blanks_off_and_skips_an_unfinished_last_line() {
        assert_eq!(read_r_lines(b"  ab \t\ncd\nef"), [b"ab".to_vec(), b"cd".to_vec()]);
    }

    #[test]
    fn cut_keeps_each_lines_first_field() {
        assert_eq!(cut_f1(b"abc  name\nxyz\n"), b"abc\nxyz\n");
    }
}
