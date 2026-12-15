//! driver-check-inner: the half of driver-check that runs inside the Fedora
//! base image. What it does is what Containerfile.nvidia does up to the
//! module build, minus the signing: install kernel-devel for the base's own
//! kernel, take the akmod-nvidia-open rpmfusion ships today, apply
//! rpmfusion's own patch and then each patch in the series with fuzz 0
//! (rpm's %patch allows none), and compile the modules against that kernel.
//!
//! Prints what it checked and the answer, and exits 0 the modules build, 1
//! they do not (a carried patch no longer applies, or the compile fails), 2
//! could not tell (a package that would not install or download, a tool
//! that could not be run, a file that could not be read).
//!
//! DRIVER_CHECK_PATCHES   the series directory (default /patches)
//! DRIVER_CHECK_WORK      scratch (default /tmp/driver-check)
//!
//! driver-check copies this binary into the base image (as
//! /patches/.driver-check-inner) and runs it there, so it needs glibc 2.39
//! (Fedora 40 or later).

use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use crate::run::{self, Res, Runner, Stop};

pub fn main() -> ! {
    let r = Runner::new("driver-check-inner", 2);
    run::finish(run(&r))
}

/// The answers go to stdout under the outer program's name: they are what
/// the morning's log shows.
fn say(r: &Runner, msg: &str) -> Res<()> {
    r.out(format_args!("driver-check: {msg}"))
}

fn fails(r: &Runner, msg: &str) -> Stop {
    match say(r, msg) {
        Ok(()) => Stop::Status(1),
        Err(_) => Stop::Status(2),
    }
}

fn unknown(r: &Runner, msg: &str) -> Stop {
    let _ = say(r, &format!("could not tell: {msg}"));
    Stop::Status(2)
}

/// The one file a step left, by a glob pattern under `dir`.
fn the_file(dir: &Path, pattern: &str) -> Option<PathBuf> {
    let dir = glob::Pattern::escape(&dir.to_string_lossy());
    glob::glob(&format!("{dir}/{pattern}")).ok()?.filter_map(Result::ok).next()
}

fn name(p: &Path) -> String {
    p.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

fn run(r: &Runner) -> Res<()> {
    let env = |name: &str, default: &str| std::env::var(name).ok().filter(|v| !v.is_empty()).unwrap_or_else(|| default.into());
    let patch_dir = PathBuf::from(env("DRIVER_CHECK_PATCHES", "/patches"));
    let w = PathBuf::from(env("DRIVER_CHECK_WORK", "/tmp/driver-check"));

    let Ok(series) = std::fs::read_to_string(patch_dir.join("series")) else {
        return Err(unknown(r, &format!("no series file in {}", patch_dir.display())));
    };
    // the series without its comments and blank lines
    let patches: Vec<&str> =
        series.lines().filter(|l| !l.trim_start().is_empty() && !l.trim_start().starts_with('#')).collect();
    for p in &patches {
        if File::open(patch_dir.join(p)).is_err() {
            return Err(unknown(r, &format!("series lists {p}, which is not in {}", patch_dir.display())));
        }
    }

    let (status, kv) = r.output(r.cmd("rpm").args(["-q", "--qf", "%{VERSION}-%{RELEASE}.%{ARCH}", "kernel-core"]))?;
    if status != 0 {
        return Err(unknown(r, "the base image has no kernel-core"));
    }
    let kv = String::from_utf8_lossy(&kv).trim_end().to_string();
    let (status, fv) = r.output(r.cmd("rpm").args(["-E", "%fedora"]))?;
    if status != 0 {
        return Err(unknown(r, "rpm would not say which Fedora this is"));
    }
    let fv = String::from_utf8_lossy(&fv).trim_end().to_string();
    say(r, &format!("base kernel {kv}, Fedora {fv}"))?;

    match std::fs::remove_dir_all(&w) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            return Err(unknown(r, &format!("cannot clear {}: {e}", w.display())))
        }
        _ => {}
    }
    for d in ["rpm", "akmod", "src"] {
        std::fs::create_dir_all(w.join(d)).map_err(|e| unknown(r, &format!("cannot make {}/{d}: {e}", w.display())))?;
    }
    let log = w.join("dnf.log");
    // dnf's progress goes to a log; its last lines are printed when it fails.
    let dnf = |args: &[&str]| -> Res<bool> {
        let out = std::fs::OpenOptions::new().create(true).append(true).open(&log);
        let (out, err) = match out.and_then(|o| Ok((o.try_clone()?, o))) {
            Ok(both) => both,
            Err(e) => return Err(unknown(r, &format!("cannot write {}: {e}", log.display()))),
        };
        if r.status(r.cmd("dnf5").args(args).stdout(out).stderr(err))? == 0 {
            return Ok(true);
        }
        let text = std::fs::read(&log).unwrap_or_default();
        let text = String::from_utf8_lossy(&text);
        let lines: Vec<&str> = text.lines().collect();
        for l in &lines[lines.len().saturating_sub(15)..] {
            r.out(l)?;
        }
        Ok(false)
    };
    // rpmkeys -K says "<file>: digests signatures OK" and exits 0 for a
    // package signed by a key rpm has imported: both are asked for.
    let signed = |file: &Path| -> Res<bool> {
        let (status, out) = r.output(r.cmd("rpmkeys").arg("-K").arg(file))?;
        Ok(status == 0 && String::from_utf8_lossy(&out).lines().any(|l| l.ends_with(": digests signatures OK")))
    };
    // rpm2cpio FILE | cpio -idm --quiet, both in DIR
    let unpack = |dir: &Path, file: &Path| -> Res<bool> {
        let statuses = r.pipe(
            r.cmd("rpm2cpio").arg(file).current_dir(dir),
            r.cmd("cpio").args(["-idm", "--quiet"]).current_dir(dir),
        )?;
        Ok(statuses == (0, 0))
    };

    let kernel_devel = format!("kernel-devel-{kv}");
    if !dnf(&[
        "-y",
        "-q",
        "install",
        "--enablerepo=updates-archive",
        &kernel_devel,
        "gcc",
        "gcc-c++",
        "elfutils-libelf-devel",
        "make",
        "patch",
        "cpio",
    ])? {
        // Mirrors sometimes lag Silverblue's compose by hours; fall back to
        // signed Fedora Koji packages the same way Containerfile.nvidia phase 1 does.
        let installed_via_koji = (|| -> Res<bool> {
            let (s_ver, ver_out) = r.output(r.cmd("rpm").args(["-q", "--qf", "%{VERSION}", "kernel-core"]))?;
            let (s_rel, rel_out) = r.output(r.cmd("rpm").args(["-q", "--qf", "%{RELEASE}", "kernel-core"]))?;
            let (s_arch, arch_out) = r.output(r.cmd("rpm").args(["-q", "--qf", "%{ARCH}", "kernel-core"]))?;
            let ver = String::from_utf8_lossy(&ver_out).trim().to_string();
            let rel = String::from_utf8_lossy(&rel_out).trim().to_string();
            let arch = String::from_utf8_lossy(&arch_out).trim().to_string();
            if s_ver != 0 || s_rel != 0 || s_arch != 0 || ver.is_empty() || rel.is_empty() || arch.is_empty() {
                return Ok(false);
            }
            let (s_ql, ql_out) = r.output(r.cmd("rpm").args(["-ql", "fedora-gpg-keys"]))?;
            let suffix = format!("/RPM-GPG-KEY-fedora-{fv}-primary");
            let Some(fkey) = (s_ql == 0)
                .then(|| String::from_utf8_lossy(&ql_out).lines().find(|l| l.ends_with(&suffix)).map(str::to_string))
                .flatten()
            else {
                return Ok(false);
            };
            if !Path::new(&fkey).is_file() || r.status(r.cmd("rpm").args(["--import", &fkey]))? != 0 {
                return Ok(false);
            }
            let gnupg = w.join("gnupg");
            let _ = std::fs::create_dir_all(&gnupg);
            let (s_gpg, gpg_out) = r.output(
                r.cmd("gpg").args(["--show-keys", "--with-colons", &fkey]).env("GNUPGHOME", &gnupg),
            )?;
            let kid = (s_gpg == 0)
                .then(|| {
                    String::from_utf8_lossy(&gpg_out).lines().find_map(|l| {
                        let mut parts = l.split(':');
                        if parts.next() == Some("pub") {
                            let id = parts.nth(3)?;
                            (id.len() > 8).then(|| id[8..].to_ascii_lowercase())
                        } else {
                            None
                        }
                    })
                })
                .flatten();
            let Some(kid) = kid else { return Ok(false) };
            let koji = format!("https://kojipkgs.fedoraproject.org/packages/kernel/{ver}/{rel}/data/signed/{kid}/{arch}");
            let kd = w.join("rpm/kernel-devel.rpm");
            let kdm = w.join("rpm/kernel-devel-matched.rpm");
            for (dst, name) in [(&kd, format!("kernel-devel-{kv}.rpm")), (&kdm, format!("kernel-devel-matched-{kv}.rpm"))] {
                let url = format!("{koji}/{name}");
                if r.status(r.cmd("curl").args(["-fL", "--retry", "5", "--retry-delay", "3", "--retry-all-errors", "-o"]).arg(dst).arg(&url))? != 0 {
                    return Ok(false);
                }
                if !signed(dst)? {
                    return Ok(false);
                }
            }
            say(r, &format!("kernel-devel {kv} fetched from koji (signed by Fedora {fv} key)"))?;
            dnf(&[
                "-y",
                "-q",
                "install",
                &kd.to_string_lossy(),
                &kdm.to_string_lossy(),
                "gcc",
                "gcc-c++",
                "elfutils-libelf-devel",
                "make",
                "patch",
                "cpio",
            ])
        })()?;
        if !installed_via_koji {
            return Err(unknown(r, &format!("kernel-devel-{kv} or the compilers would not install")));
        }
    }
    // rpmfusion's release package from its mirror, checked against
    // rpmfusion's key from Fedora's own distribution-gpg-keys
    if !dnf(&["-y", "-q", "install", "distribution-gpg-keys"])? {
        return Err(unknown(r, "distribution-gpg-keys would not install"));
    }
    let key = format!("/usr/share/distribution-gpg-keys/rpmfusion/RPM-GPG-KEY-rpmfusion-nonfree-fedora-{fv}");
    if r.status(r.cmd("rpm").arg("--import").arg(key))? != 0 {
        return Err(unknown(r, &format!("no rpmfusion nonfree key for Fedora {fv} in distribution-gpg-keys")));
    }
    let release = w.join("rpm/rpmfusion-nonfree-release.rpm");
    let mut fetched = false;
    for host in ["mirrors.rpmfusion.org", "download1.rpmfusion.org"] {
        let url = format!("https://{host}/nonfree/fedora/rpmfusion-nonfree-release-{fv}.noarch.rpm");
        if r.status(r.cmd("curl").args(["-fsSL", "--retry", "3", "-o"]).arg(&release).arg(url))? == 0 {
            fetched = true;
            break;
        }
    }
    if !fetched {
        return Err(unknown(r, &format!("rpmfusion-nonfree-release-{fv} would not download")));
    }
    if !signed(&release)? {
        return Err(unknown(r, &format!("rpmfusion-nonfree-release-{fv} is not signed by rpmfusion's key")));
    }
    if !dnf(&["-y", "-q", "install", &release.to_string_lossy()])? {
        return Err(unknown(r, &format!("rpmfusion-nonfree-release-{fv} would not install")));
    }
    let rpms = w.join("rpm");
    if !dnf(&[
        "-q",
        "download",
        "--enablerepo=rpmfusion-nonfree-nvidia-driver",
        "--destdir",
        &rpms.to_string_lossy(),
        "akmod-nvidia-open",
    ])? {
        return Err(unknown(r, "akmod-nvidia-open would not download from rpmfusion"));
    }
    let Some(akmod) = the_file(&rpms, "**/akmod-nvidia-open-*.rpm") else {
        return Err(unknown(r, "the akmod-nvidia-open download left no rpm"));
    };
    // dnf5 download checks no signature, and what's unpacked here is built
    if !signed(&akmod)? {
        return Err(unknown(r, &format!("{} is not signed by rpmfusion's key", name(&akmod))));
    }

    if !unpack(&w.join("akmod"), &akmod)? {
        return Err(unknown(r, &format!("could not unpack {}", name(&akmod))));
    }
    let Some(srpm) = the_file(&w.join("akmod/usr/src/akmods"), "**/nvidia-open-kmod-*.src.rpm") else {
        return Err(unknown(r, &format!("{} carries no nvidia-open-kmod src.rpm", name(&akmod))));
    };
    let src = w.join("src");
    if !unpack(&src, &srpm)? {
        return Err(unknown(r, &format!("could not unpack {}", name(&srpm))));
    }

    let Some(tarball) = the_file(&src, "open-gpu-kernel-modules-*.tar.gz") else {
        return Err(unknown(r, &format!("{} has no open-gpu-kernel-modules tarball", name(&srpm))));
    };
    let tar_name = name(&tarball);
    let Some(v) = tar_name.strip_prefix("open-gpu-kernel-modules-").and_then(|n| n.strip_suffix(".tar.gz")) else {
        return Err(unknown(r, &format!("{tar_name} names no version")));
    };
    say(r, &format!("nvidia-open {v} from {}", name(&akmod)))?;
    if r.status(r.cmd("tar").arg("-C").arg(&src).arg("-xzf").arg(&tarball))? != 0 {
        return Err(unknown(r, &format!("could not unpack {tar_name}")));
    }
    let tree = src.join(format!("open-gpu-kernel-modules-{v}"));
    if !tree.is_dir() {
        return Err(unknown(r, &format!("the tarball did not unpack to open-gpu-kernel-modules-{v}")));
    }

    // patch -s -F0 -p1 -d TREE < FILE: whether it applies
    let applies = |file: File| -> Res<bool> {
        Ok(r.status(r.cmd("patch").args(["-s", "-F0", "-p1", "-d"]).arg(&tree).stdin(file))? == 0)
    };
    if let Ok(rpmfusion) = File::open(src.join("set_driver_defaults.patch")) {
        if !applies(rpmfusion)? {
            return Err(fails(
                r,
                &format!("rpmfusion's own set_driver_defaults.patch does not apply to {v}; the build will fail the same way"),
            ));
        }
    }
    for p in &patches {
        let file = File::open(patch_dir.join(p))
            .map_err(|e| unknown(r, &format!("cannot read {p} in {}: {e}", patch_dir.display())))?;
        if !applies(file)? {
            return Err(fails(
                r,
                &format!(
                    "{p} no longer applies to nvidia-open {v}. The comment above phase 2b in Containerfile.nvidia says when to drop it and when to rebase it."
                ),
            ));
        }
    }
    say(r, &format!("{} carried patch(es) apply: {}", patches.len(), patches.join(" ")))?;

    let jobs = std::thread::available_parallelism().map_or(1, |n| n.get());
    let build_log = w.join("build.log");
    let (out, err) = match File::create(&build_log).and_then(|o| Ok((o.try_clone()?, o))) {
        Ok(both) => both,
        Err(e) => return Err(unknown(r, &format!("cannot write {}: {e}", build_log.display()))),
    };
    let built = r.status(
        r.cmd("make")
            .arg("-C")
            .arg(&tree)
            .arg("modules")
            .arg(format!("-j{jobs}"))
            .arg(format!("SYSSRC=/usr/src/kernels/{kv}"))
            .stdout(out)
            .stderr(err),
    )?;
    if built != 0 {
        say(r, "the first errors:")?;
        // grep's own job (the first 20 errors, three lines after each);
        // when it finds none, or isn't there, the log's last lines
        let shown = r.cmd("grep").args(["-E", "-m", "20", "-A", "3", "error:"]).arg(&build_log).stderr(Stdio::null()).status();
        if !shown.is_ok_and(|s| s.success()) {
            let text = std::fs::read(&build_log).unwrap_or_default();
            let text = String::from_utf8_lossy(&text);
            let lines: Vec<&str> = text.lines().collect();
            for l in &lines[lines.len().saturating_sub(30)..] {
                r.out(l)?;
            }
        }
        return Err(fails(r, &format!("nvidia-open {v} does NOT build against kernel {kv}")));
    }
    if !std::fs::metadata(tree.join("kernel-open/nvidia.ko")).is_ok_and(|m| m.len() > 0) {
        return Err(fails(r, &format!("make exited 0 against kernel {kv} but left no kernel-open/nvidia.ko")));
    }
    say(r, &format!("nvidia-open {v} builds against kernel {kv}"))
}
