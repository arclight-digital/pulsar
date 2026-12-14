//! build-installer-iso: build Pulsar's live installer ISO from
//! Containerfile.installer, booted live by image-builder's
//! bootc-generic-iso, with the image it installs embedded.
//!
//!   sudo build-installer-iso
//!   sudo build-installer-iso --variant nvidia --out /var/tmp/iso
//!
//! Options: --image REF (the image the live system is built FROM; default
//! ghcr.io/arclight-digital/pulsar[-nvidia]:latest), --payload REF (the
//! image embedded and installed; default --image), --target REF (what the
//! installed system follows for updates; default --payload), --variant
//! vanilla|nvidia (default vanilla; written to payload.json), --out DIR
//! (where the ISO lands; default ./output/installer under the repo).
//!
//! Root, because image-builder runs osbuild against the rootful
//! containers-storage. A host whose SELinux policy lacks a type the image
//! labels with can't label the live tree: the build is refused, naming the
//! types, unless PULSAR_ISO_PERMISSIVE=1 (a throwaway builder), which puts
//! the host in permissive mode for the image-builder run and back to
//! enforcing after, on every way out: the end, a failure, a TERM, HUP or
//! INT (`Host`).
//!
//! Exit 2 for arguments it doesn't know, 1 for everything else that stops
//! it, or the status of the command that failed.

use std::collections::BTreeSet;
use std::io::Write;
use std::path::PathBuf;

use crate::run::{self, Res, Runner, Stop};

const NAME: &str = "build-installer-iso";

/// What has to be put back whichever way the run ends.
struct Host<'a> {
    r: &'a Runner,
    /// the build context, removed with its folder
    ctx: Option<tempfile::TempDir>,
    /// this run put the host in permissive mode and has not yet put it back
    permissive: bool,
}

impl Host<'_> {
    /// Enforcing again if this run switched it off, then the context
    /// removed. The status of a `setenforce 1` that failed: the host is
    /// still permissive, and nothing may hide that.
    fn put_back(&mut self) -> Result<(), i32> {
        let mut result = Ok(());
        if self.permissive {
            match self.r.status_to_the_end(self.r.cmd_to_the_end("setenforce").arg("1")) {
                Ok(0) => self.permissive = false,
                Ok(s) => {
                    self.r.say(format_args!("setenforce 1 failed (status {s}): THIS HOST IS STILL IN PERMISSIVE MODE"));
                    result = Err(s);
                }
                Err(_) => {
                    self.r.say("setenforce 1 could not be run: THIS HOST IS STILL IN PERMISSIVE MODE");
                    result = Err(1);
                }
            }
            // asked once: a second try from Drop would say it twice
            self.permissive = false;
        }
        if let Some(ctx) = self.ctx.take() {
            let path = ctx.path().to_path_buf();
            if let Err(e) = ctx.close() {
                self.r.say(format_args!("cannot remove {}: {e}", path.display()));
            }
        }
        result
    }
}

impl Drop for Host<'_> {
    /// A panic's way out.
    fn drop(&mut self) {
        let _ = self.put_back();
    }
}

pub fn main() -> ! {
    let r = Runner::watching(NAME, 1);
    let mut host = Host { r: &r, ctx: None, permissive: false };
    let result = run(&r, &mut host);
    let put_back = host.put_back();
    match (result, put_back) {
        (Err(Stop::Signal(sig)), _) => run::die_of(sig),
        (_, Err(status)) => std::process::exit(status),
        (result, Ok(())) => run::finish(result),
    }
}

fn run(r: &Runner, host: &mut Host) -> Res<()> {
    let repo = run::checkout().map_err(|e| r.fail(1, format_args!("cannot find the checkout: {e}")))?;
    let mut variant = String::from("vanilla");
    let (mut image, mut payload, mut target) = (None, None, None);
    let mut out = repo.join("output/installer");
    let mut seed_flatpaks = true;

    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        if a == "--no-flatpak-seed" {
            seed_flatpaks = false;
            continue;
        }
        if !matches!(a.as_str(), "--image" | "--payload" | "--target" | "--variant" | "--out") {
            return Err(r.fail(2, format_args!("unknown option: {a}")));
        }
        let Some(v) = args.next() else {
            return Err(r.fail(1, format_args!("{a} needs a value")));
        };
        match a.as_str() {
            "--image" => image = Some(v),
            "--payload" => payload = Some(v),
            "--target" => target = Some(v),
            "--variant" => variant = v,
            _ => out = PathBuf::from(v),
        }
    }
    let given = |v: Option<String>| v.filter(|s| !s.is_empty());
    let image = match (given(image), variant.as_str()) {
        (Some(i), "vanilla" | "nvidia") => i,
        (None, "vanilla") => "ghcr.io/arclight-digital/pulsar:latest".into(),
        (None, "nvidia") => "ghcr.io/arclight-digital/pulsar-nvidia:latest".into(),
        _ => return Err(r.fail(2, "--variant is vanilla or nvidia")),
    };
    let payload = given(payload).unwrap_or_else(|| image.clone());
    let target = given(target).unwrap_or_else(|| payload.clone());

    // The live session opens the installer app; an ISO without it can't
    // install. The app and the backend it runs are the image's own (rust/),
    // and Containerfile.installer checks the image has them.
    //
    // `id -u`, not geteuid: the tests stand in for id to get past this as
    // an ordinary user.
    let uid = r.text(r.cmd("id").arg("-u"))?;
    if uid.trim() != "0" {
        return Err(r.fail(1, "run as root (image-builder needs the rootful storage)"));
    }
    if which::which("image-builder").is_err() {
        return Err(r.fail(1, "image-builder not found"));
    }

    // A context holding only what Containerfile.installer copies. On disk,
    // in /var/tmp: /tmp is memory.
    let ctx = tempfile::Builder::new()
        .prefix("pulsar-installer-ctx.")
        .tempdir_in("/var/tmp")
        .map_err(|e| r.fail(1, format_args!("cannot make a build context in /var/tmp: {e}")))?;
    let ctx = host.ctx.insert(ctx).path().to_path_buf();
    let installer = "system_files/usr/share/pulsar/installer";
    std::fs::create_dir_all(ctx.join(installer))
        .and_then(|()| std::fs::copy(repo.join("Containerfile.installer"), ctx.join("Containerfile.installer")))
        .map_err(|e| r.fail(1, format_args!("cannot fill the build context from {}: {e}", repo.display())))?;
    let into = |dir: &str| format!("{}/{dir}", ctx.display());
    r.must(r.cmd("cp").arg("-r").arg(repo.join("system_files.installer")).arg(into("")))?;
    r.must(r.cmd("cp").arg("-r").arg(repo.join(installer).join("repart")).arg(into(&format!("{installer}/"))))?;

    for img in [&payload, &image] {
        if r.status(r.cmd("podman").args(["image", "exists", img]))? != 0 {
            r.must(r.cmd("podman").args(["pull", img]))?;
        }
    }
    // Pre-bundle the core desktop Flatpaks (`core` in flatpaks.list) as a
    // single hardlink-preserving tarball so offline installs still boot with
    // a complete desktop and osbuild labels one file instead of tens of
    // thousands. Kept outside the OCI image so nightly updates stay small,
    // and placed under system_files.installer/ in the temp build context so
    // Containerfile.installer needs no extra COPY that breaks repo-root builds.
    if seed_flatpaks {
        use std::os::unix::fs::PermissionsExt;
        let seed_dir = ctx.join("system_files.installer/usr/share/pulsar/installer/flatpak-seed");
        std::fs::create_dir_all(&seed_dir)
            .map_err(|e| r.fail(1, format_args!("cannot make {}: {e}", seed_dir.display())))?;
        let stage = tempfile::Builder::new()
            .prefix("pulsar-flatpak-seed.")
            .tempdir_in("/var/tmp")
            .map_err(|e| r.fail(1, format_args!("cannot make flatpak seed dir in /var/tmp: {e}")))?;
        // mkdtemp creates 0700; tar -C <stage> . records `.`'s mode, which
        // would leave /var/lib/flatpak unreadable by non-root users on extract.
        std::fs::set_permissions(stage.path(), std::fs::Permissions::from_mode(0o755))
            .map_err(|e| r.fail(1, format_args!("cannot chmod {}: {e}", stage.path().display())))?;
        let mount = format!("{}:/var/lib/flatpak", stage.path().display());
        // cleanup.rs empties /var in the published image so /root -> /var/roothome
        // is a dangling symlink; hand dbus-run-session and flatpak a real HOME.
        r.must(r.cmd("podman").args([
            "run",
            "--rm",
            "--privileged",
            "--pull=never",
            "--security-opt",
            "label=disable",
            "-e",
            "HOME=/tmp",
            "--entrypoint",
            "/usr/libexec/pulsar/flatpak-defaults",
            "-v",
            &mount,
            &payload,
            "--only",
            "core",
        ]))?;
        let tar_path = seed_dir.join("flatpak-seed.tar");
        r.must(
            r.cmd("tar")
                .args(["--numeric-owner", "-cf"])
                .arg(&tar_path)
                .arg("-C")
                .arg(stage.path())
                .arg("."),
        )?;
        let _ = stage.close();
    }
    let size = r.text(r.cmd("podman").args(["image", "inspect", "--format", "{{.Size}}", &payload]))?;
    r.must(
        r.cmd("podman")
            .args(["build", "--pull=never", "-t", "localhost/pulsar-installer:build", "-f"])
            .arg(ctx.join("Containerfile.installer"))
            .args(["--build-arg", &format!("IMAGE={image}")])
            .args(["--build-arg", &format!("PAYLOAD_SOURCE=containers-storage:{payload}")])
            .args(["--build-arg", &format!("PAYLOAD_TARGET={target}")])
            .args(["--build-arg", &format!("VARIANT={variant}")])
            .args(["--build-arg", &format!("PAYLOAD_SIZE={}", size.trim_end())])
            .arg(&ctx),
    )?;

    // osbuild labels the live tree from the image's own file_contexts, and
    // the kernel takes a label only when the host's loaded policy defines
    // its type. Each context is written to selinuxfs's context file, the
    // kernel's own check.
    let selinuxfs = PathBuf::from(
        std::env::var("PULSAR_SELINUXFS").ok().filter(|v| !v.is_empty()).unwrap_or_else(|| "/sys/fs/selinux".into()),
    );
    let enforcing = match std::fs::read_to_string(selinuxfs.join("enforce")) {
        Ok(mode) => mode.trim() == "1",
        // no SELinux on this host
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(e) => return Err(r.fail(1, format_args!("cannot read {}/enforce: {e}", selinuxfs.display()))),
    };
    let mut unknown: Vec<String> = Vec::new();
    if enforcing {
        // The status is not asked: cat fails for whichever of the three
        // files the image doesn't have. No context at all is the failure.
        let (_, contexts) = r.output(r.cmd("podman").args([
            "run",
            "--rm",
            "--pull=never",
            "--entrypoint",
            "/bin/sh",
            "localhost/pulsar-installer:build",
            "-c",
            "cd /etc/selinux/targeted/contexts/files && cat file_contexts file_contexts.homedirs file_contexts.local 2>/dev/null",
        ]))?;
        let contexts = String::from_utf8_lossy(&contexts);
        let context = regex::Regex::new("[a-z_]+:object_r:([A-Za-z0-9_]+):s0").expect("a fixed pattern");
        let found: BTreeSet<(&str, &str)> =
            context.captures_iter(&contexts).map(|c| c.extract()).map(|(whole, [kind])| (whole, kind)).collect();
        if found.is_empty() {
            return Err(r.fail(1, "could not read the installer image's file_contexts"));
        }
        for (whole, kind) in found {
            // opened and written once: any error is the kernel's refusal
            let taken = std::fs::File::create(selinuxfs.join("context"))
                .and_then(|mut f| f.write(whole.as_bytes()))
                .is_ok_and(|n| n == whole.len());
            if !taken {
                unknown.push(kind.to_string());
            }
        }
    }
    if !unknown.is_empty() {
        let lacks = format!(
            "this host's SELinux policy lacks {} type(s) the image labels with: {}",
            unknown.len(),
            unknown.join(" ")
        );
        if std::env::var("PULSAR_ISO_PERMISSIVE").as_deref() != Ok("1") {
            return Err(r.fail(
                1,
                format_args!(
                    "{lacks}. osbuild cannot label the live tree here: build on a host whose policy has them (the image's Fedora release, with the image's policy modules), or, on a throwaway host, set PULSAR_ISO_PERMISSIVE=1"
                ),
            ));
        }
        r.say(lacks);
        r.out("permissive while image-builder runs (PULSAR_ISO_PERMISSIVE=1); enforcing again after")?;
        match r.status_to_the_end(r.cmd_to_the_end("setenforce").arg("0"))? {
            0 => host.permissive = true,
            s => return Err(r.fail(s, format_args!("setenforce 0 failed (status {s})"))),
        }
    }

    std::fs::create_dir_all(&out).map_err(|e| r.fail(1, format_args!("cannot make {}: {e}", out.display())))?;
    r.must(
        r.cmd("image-builder")
            .args(["build", "--bootc-ref", "localhost/pulsar-installer:build", "--bootc-installer-payload-ref", &payload])
            .args(["--bootc-default-fs", "btrfs", "--output-dir"])
            .arg(&out)
            .arg("bootc-generic-iso"),
    )?;
    if host.permissive {
        match r.status_to_the_end(r.cmd_to_the_end("setenforce").arg("1"))? {
            0 => host.permissive = false,
            // still set: the way out tries once more and says where it stands
            s => return Err(r.fail(s, format_args!("setenforce 1 failed (status {s})"))),
        }
    }
    // image-builder names it bootc-fedora-44-bootc-generic-iso-x86_64.iso:
    // the name people see on their download is Pulsar's, with the image's
    // version
    let inspect = r.text(r.cmd("skopeo").arg("inspect").arg(format!("containers-storage:{payload}")))?;
    let ver = version_label(&inspect).map_err(|why| r.fail(1, format_args!("skopeo inspect {payload}: {why}")))?;
    let pattern = format!("{}/**/*.iso", glob::Pattern::escape(&out.to_string_lossy()));
    let Some(iso) = glob::glob(&pattern).ok().and_then(|mut found| found.find_map(Result::ok)) else {
        return Err(r.fail(1, "image-builder made no ISO"));
    };
    let dest = out.join(format!("pulsar-{variant}-installer-{ver}.iso"));
    std::fs::rename(&iso, &dest)
        .map_err(|e| r.fail(1, format_args!("cannot rename {} to {}: {e}", iso.display(), dest.display())))?;
    r.must(r.cmd("ls").arg("-l").arg(&dest))
}

/// The image's version from `skopeo inspect`'s JSON: its
/// org.opencontainers.image.version label, or "dev" for an image without
/// one.
fn version_label(inspect: &str) -> Result<String, String> {
    let doc: serde_json::Value = serde_json::from_str(inspect).map_err(|e| format!("not JSON: {e}"))?;
    let Some(labels) = doc.get("Labels").and_then(|l| l.as_object()) else {
        return Err("no Labels".into());
    };
    match labels.get("org.opencontainers.image.version") {
        None | Some(serde_json::Value::Null) => Ok("dev".into()),
        Some(serde_json::Value::String(v)) if v.is_empty() => Ok("dev".into()),
        Some(serde_json::Value::String(v)) => Ok(v.clone()),
        Some(other) => Err(format!("a version label that is not text: {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::version_label;

    #[test]
    fn the_version_is_the_label_or_dev_and_an_answer_without_labels_is_refused() {
        assert_eq!(version_label(r#"{"Labels": {"org.opencontainers.image.version": "45.1"}}"#), Ok("45.1".into()));
        assert_eq!(version_label(r#"{"Labels": {}}"#), Ok("dev".into()));
        assert_eq!(version_label(r#"{"Labels": {"org.opencontainers.image.version": ""}}"#), Ok("dev".into()));
        assert!(version_label(r#"{"Labels": null}"#).is_err());
        assert!(version_label("not json").is_err());
    }
}
