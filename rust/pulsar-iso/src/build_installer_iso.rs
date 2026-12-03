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
//! enforcing after, on every way out.
//!
//! The commands are the original's: id, mktemp, mkdir, cp, podman, cat,
//! grep, sort, cut, setenforce, image-builder, skopeo, python3, find, head,
//! mv, ls and rm, so one that can't run changes the outcome as it did there
//! (no grep reads no contexts and refuses; no head stops the run).

use std::ffi::OsString;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use crate::sh::{self, cmd, os, Err2, Exit, In, Out, Sh, R};

/// What the EXIT trap removes and puts back.
#[derive(Default)]
struct Trap {
    ctx: Option<OsString>,
    /// the second trap, set once the host went permissive
    permissive_trap: bool,
    permissive: bool,
}

pub fn main() -> ! {
    let sh = Sh::new();
    let mut trap = Trap::default();
    let result = run(&sh, &mut trap);
    sh::finish(result, || {
        let Some(ctx) = &trap.ctx else { return Ok(()) };
        if trap.permissive_trap && trap.permissive {
            // `[ -z "$permissive" ] || setenforce 1; rm -rf "$ctx"`: errexit
            // applies in the trap, so a failing setenforce leaves ctx
            sh::must(&sh, cmd(106, "setenforce").arg("1"))?;
        }
        sh::must(&sh, cmd(if trap.permissive_trap { 106 } else { 55 }, "rm").arg("-rf").arg(ctx))
    })
}

fn run(sh: &Sh, trap: &mut Trap) -> R<()> {
    let repo = sh.repo();
    let rb = sh::bytes(&repo).to_vec();
    let mut variant = OsString::from("vanilla");
    let mut image = OsString::new();
    let mut payload = OsString::new();
    let mut target = OsString::new();
    let mut out = os(sh::cat(&[&rb, b"/output/installer"]));

    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let mut i = 0;
    while i < args.len() {
        // `X=$2; shift 2` under set -u
        let line = match args[i].as_bytes() {
            b"--image" => 28,
            b"--payload" => 29,
            b"--target" => 30,
            b"--variant" => 31,
            b"--out" => 32,
            a => {
                return sh.die(2, sh::cat(&[b"unknown option: ", a]));
            }
        };
        let Some(v) = args.get(i + 1).cloned() else {
            sh.bash_err(line, "$2: unbound variable");
            return Err(Exit::Code(1));
        };
        match line {
            28 => image = v,
            29 => payload = v,
            30 => target = v,
            31 => variant = v,
            _ => out = v,
        }
        i += 2;
    }
    match variant.as_bytes() {
        b"vanilla" => {
            if image.is_empty() {
                image = "ghcr.io/arclight-digital/pulsar:latest".into();
            }
        }
        b"nvidia" => {
            if image.is_empty() {
                image = "ghcr.io/arclight-digital/pulsar-nvidia:latest".into();
            }
        }
        _ => return sh.die(2, "--variant is vanilla or nvidia"),
    }
    if payload.is_empty() {
        payload = image.clone();
    }
    if target.is_empty() {
        target = payload.clone();
    }
    // the original's variables, exported anew where it inherited them
    sh::setv("REPO", &repo);
    sh::setv("VARIANT", &variant);
    sh::setv("IMAGE", &image);
    sh::setv("PAYLOAD", &payload);
    sh::setv("TARGET", &target);
    sh::setv("OUT", &out);
    // The live session opens the installer app; an ISO without it can't
    // install.
    if !sh::is_file(&repo.join("scripts/pulsar-installer")) {
        return sh.die(1, "scripts/pulsar-installer is missing: an ISO without it can't install Pulsar");
    }
    // `[ "$(id -u)" -eq 0 ]`
    let uid = sh::subst(sh, cmd(50, "id").arg("-u"))?;
    let root = match int_of(&uid) {
        Some(n) => n == 0,
        None => {
            // bash 5.3's wording (Fedora 44 and 45)
            sh.bash_err(50, sh::cat(&[b"[: ", &uid, b": integer expected"]));
            false
        }
    };
    if !root {
        return sh.die(1, "run as root (image-builder needs the rootful storage)");
    }
    if !sh::command_v("image-builder") {
        return sh.die(1, "image-builder not found");
    }

    // A context holding only what Containerfile.installer copies.
    let ctx = sh::assign(sh, cmd(54, "mktemp").args(["-d", "/var/tmp/pulsar-installer-ctx.XXXXXX"]), In::Inherit)?;
    sh::setv("ctx", os(ctx.clone()));
    trap.ctx = Some(os(ctx.clone()));
    let c = |s: &str| os(sh::cat(&[&ctx, s.as_bytes()]));
    let r = |s: &str| os(sh::cat(&[&rb, s.as_bytes()]));
    sh::must(sh, cmd(56, "mkdir").arg("-p").arg(c("/scripts")).arg(c("/system_files/usr/share/pulsar/installer")))?;
    sh::must(sh, cmd(57, "cp").arg(r("/Containerfile.installer")).arg(c("/")))?;
    sh::must(sh, cmd(58, "cp").arg("-r").arg(r("/system_files.installer")).arg(c("/")))?;
    sh::must(
        sh,
        cmd(59, "cp")
            .arg("-r")
            .arg(r("/system_files/usr/share/pulsar/installer/repart"))
            .arg(c("/system_files/usr/share/pulsar/installer/")),
    )?;
    sh::must(sh, cmd(60, "cp").arg(r("/scripts/pulsar-installer")).arg(c("/scripts/")))?;

    for (line, img) in [(62, &payload), (63, &image)] {
        if sh::run0(sh, cmd(line, "podman").args(["image", "exists"]).arg(img))? != 0 {
            sh::must(sh, cmd(line, "podman").arg("pull").arg(img))?;
        }
    }
    let size = sh::subst(sh, cmd(67, "podman").args(["image", "inspect", "--format", "{{.Size}}"]).arg(&payload))?;
    sh::must(
        sh,
        cmd(64, "podman")
            .args(["build", "--pull=never", "-t", "localhost/pulsar-installer:build", "-f"])
            .arg(c("/Containerfile.installer"))
            .arg("--build-arg")
            .arg(os(sh::cat(&[b"IMAGE=", image.as_bytes()])))
            .arg("--build-arg")
            .arg(os(sh::cat(&[b"PAYLOAD_SOURCE=containers-storage:", payload.as_bytes()])))
            .arg("--build-arg")
            .arg(os(sh::cat(&[b"PAYLOAD_TARGET=", target.as_bytes()])))
            .arg("--build-arg")
            .arg(os(sh::cat(&[b"VARIANT=", variant.as_bytes()])))
            .arg("--build-arg")
            .arg(os(sh::cat(&[b"PAYLOAD_SIZE=", &size])))
            .arg(os(ctx.clone())),
    )?;

    // osbuild labels the live tree from the image's own file_contexts, and
    // the kernel takes a label only when the host's loaded policy defines
    // its type. Each context is written to selinuxfs's context file, the
    // kernel's own check.
    let selinuxfs = PathBuf::from(sh::var_or("PULSAR_SELINUXFS", "/sys/fs/selinux"));
    sh::setv("SELINUXFS", &selinuxfs);
    let mut unknown: Vec<Vec<u8>> = Vec::new();
    sh::seta("unknown");
    // `[ "$(cat "$SELINUXFS/enforce" 2>/dev/null)" = 1 ]`
    let enforce = sh::subst(sh, cmd(84, "cat").arg(selinuxfs.join("enforce")).stderr(Err2::Null))?;
    if enforce == b"1" {
        // contexts=$(podman run ... | grep -oE '...' | sort -u) || true
        let contexts = sh::subst_pipe(
            sh,
            // a $(...) names the line it closes on
            87,
            vec![
                cmd(87, "podman").args([
                    "run",
                    "--rm",
                    "--pull=never",
                    "--entrypoint",
                    "/bin/sh",
                    "localhost/pulsar-installer:build",
                    "-c",
                    "cd /etc/selinux/targeted/contexts/files && cat file_contexts file_contexts.homedirs file_contexts.local 2>/dev/null",
                ]),
                cmd(87, "grep").args(["-oE", "[a-z_]+:object_r:[A-Za-z0-9_]+:s0"]),
                cmd(87, "sort").arg("-u"),
            ],
            In::Inherit,
        )?;
        sh::setv("contexts", os(contexts.clone()));
        if contexts.is_empty() {
            return sh.die(1, "could not read the installer image's file_contexts");
        }
        for c in contexts.split(|&b| b == b'\n') {
            sh::setv("c", os(c.to_vec()));
            if !write_context(&selinuxfs.join("context"), c) {
                // unknown+=("$(cut -d: -f3 <<<"$c")"): the last command of
                // the || list, so errexit applies to the assignment
                let here = sh::cat(&[c, b"\n"]);
                unknown.push(sh::assign_pipe(sh, 91, vec![cmd(91, "cut").args(["-d:", "-f3"])], In::Bytes(here))?);
            }
        }
        // the read that ends the loop empties c
        sh::setv("c", "");
    }
    sh::setv("permissive", "");
    if !unknown.is_empty() {
        sh.err(sh::cat(&[
            format!("this host's SELinux policy lacks {} type(s) the image labels with: ", unknown.len()).as_bytes(),
            &unknown.join(&b' '),
            b"\n",
        ]))?;
        if sh::var("PULSAR_ISO_PERMISSIVE").as_deref() != Some("1".as_ref()) {
            sh.err("osbuild cannot label the live tree here. build on a host whose policy has them\n")?;
            sh.err("(the image's Fedora release, with the image's policy modules), or, on a\n")?;
            sh.err("throwaway host, set PULSAR_ISO_PERMISSIVE=1\n")?;
            return Err(Exit::Code(1));
        }
        sh.out("permissive while image-builder runs (PULSAR_ISO_PERMISSIVE=1); enforcing again after\n")?;
        sh::must(sh, cmd(104, "setenforce").arg("0"))?;
        sh::setv("permissive", "1");
        trap.permissive = true;
        trap.permissive_trap = true;
    }

    sh::must(sh, cmd(109, "mkdir").arg("-p").arg(&out))?;
    sh::must(
        sh,
        cmd(110, "image-builder")
            .args(["build", "--bootc-ref", "localhost/pulsar-installer:build", "--bootc-installer-payload-ref"])
            .arg(&payload)
            .args(["--bootc-default-fs", "btrfs", "--output-dir"])
            .arg(&out)
            .arg("bootc-generic-iso"),
    )?;
    if trap.permissive {
        sh::must(sh, cmd(113, "setenforce").arg("1"))?;
        sh::setv("permissive", "");
        trap.permissive = false;
    }
    // image-builder names it bootc-fedora-44-bootc-generic-iso-x86_64.iso:
    // the name people see on their download is Pulsar's, with the image's
    // version
    let ver = sh::pipeline(
        sh,
        vec![
            cmd(116, "skopeo").arg("inspect").arg(os(sh::cat(&[b"containers-storage:", payload.as_bytes()]))),
            cmd(116, "python3").args([
                "-c",
                "import json,sys; print(json.load(sys.stdin)[\"Labels\"].get(\"org.opencontainers.image.version\") or \"dev\")",
            ]),
        ],
        In::Inherit,
        Out::Capture,
    )?
    .check()?
    .text();
    sh::setv("ver", os(ver.clone()));
    // iso=$(find "$OUT" -name '*.iso' | head -1), under pipefail and errexit
    let iso = sh::assign_pipe(
        sh,
        117,
        vec![cmd(117, "find").arg(&out).args(["-name", "*.iso"]), cmd(117, "head").arg("-1")],
        In::Inherit,
    )?;
    sh::setv("iso", os(iso.clone()));
    if iso.is_empty() {
        return sh.die(1, "image-builder made no ISO");
    }
    let name = sh::cat(&[b"pulsar-", variant.as_bytes(), b"-installer-", &ver, b".iso"]);
    sh::setv("name", os(name.clone()));
    let dest = os(sh::cat(&[out.as_bytes(), b"/", &name]));
    sh::must(sh, cmd(120, "mv").arg("-f").arg(os(iso)).arg(&dest))?;
    sh::must(sh, cmd(121, "ls").arg("-l").arg(&dest))?;
    Ok(())
}

/// `( printf '%s' "$c" > "$SELINUXFS/context" ) 2>/dev/null`: opened,
/// truncated and written once; any error means the kernel refused it.
fn write_context(p: &Path, c: &[u8]) -> bool {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o666).open(p);
    match f {
        Ok(mut f) => {
            if c.is_empty() {
                return true;
            }
            match f.write(c) {
                Ok(n) => n == c.len(),
                Err(_) => false,
            }
        }
        Err(_) => false,
    }
}

/// An integer as test's -eq reads one: blanks either side, an optional
/// sign, decimal digits.
fn int_of(b: &[u8]) -> Option<i64> {
    let s = std::str::from_utf8(b).ok()?;
    let t = s.trim_matches(|c: char| c == ' ' || c == '\t' || c == '\n');
    if t.is_empty() {
        return None;
    }
    let digits = t.strip_prefix(['+', '-']).unwrap_or(t);
    if digits.is_empty() || !digits.bytes().all(|c| c.is_ascii_digit()) {
        return None;
    }
    t.parse().ok()
}
