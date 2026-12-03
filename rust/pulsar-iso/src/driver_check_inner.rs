//! driver-check-inner: the half of driver-check that runs inside the Fedora
//! base image. What it does is what Containerfile.nvidia does up to the
//! module build, minus the signing: install kernel-devel for the base's own
//! kernel, take the akmod-nvidia-open rpmfusion ships today, apply
//! rpmfusion's own patch and then each patch in the series with fuzz 0
//! (rpm's %patch allows none), and compile the modules against that kernel.
//!
//! Prints what it checked and the answer, and exits 0 the modules build, 1
//! they do not (a carried patch no longer applies, or the compile fails), 2
//! could not tell (a package that would not install or download).
//!
//! DRIVER_CHECK_PATCHES   the series directory (default /patches)
//! DRIVER_CHECK_WORK      scratch (default /tmp/driver-check)
//!
//! The commands are the original's: rpm, rm, mkdir, dnf5, tail, curl,
//! rpmkeys, find, rpm2cpio, cpio, tar, patch, nproc, make and grep.

use std::ffi::OsString;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use crate::sh::{self, cmd, os, Cmd, Err2, Exit, In, Out, Sh, R};

pub fn main() -> ! {
    let sh = Sh::new();
    let result = run(&sh);
    sh::finish(result, || Ok(()))
}

fn say(sh: &Sh, msg: &[u8]) -> R<()> {
    sh.out(sh::cat(&[b"driver-check: ", msg, b"\n"]))
}

fn fail(sh: &Sh, msg: &[u8]) -> R<()> {
    say(sh, msg)?;
    Err(Exit::Code(1))
}

fn unknown(sh: &Sh, msg: &[u8]) -> R<()> {
    say(sh, &sh::cat(&[b"could not tell: ", msg]))?;
    Err(Exit::Code(2))
}

/// `grep -v '^[[:space:]]*\(#\|$\)'`: the series without its comments and
/// blank lines, the rest as written.
pub fn series_entries(text: &[u8]) -> Vec<Vec<u8>> {
    sh::lines(text)
        .into_iter()
        .filter(|l| {
            let rest: &[u8] = {
                let s = l.iter().position(|c| !matches!(c, b' ' | b'\t' | b'\n' | b'\x0b' | b'\x0c' | b'\r'));
                match s {
                    Some(i) => &l[i..],
                    None => &[],
                }
            };
            !(rest.is_empty() || rest[0] == b'#')
        })
        .collect()
}

/// `x="$(find ROOT -name PATTERN | head -n1)"`: the first match, and
/// errexit with find's status (a ROOT that isn't there).
fn find_first(sh: &Sh, line: u32, root: &[u8], extra: &[&str]) -> R<Vec<u8>> {
    let d = sh::run(sh, cmd(line, "find").arg(os(root.to_vec())).args(extra), In::Inherit, Out::Capture)?.check()?;
    Ok(sh::lines(&d.out).into_iter().next().unwrap_or_default())
}

/// `rpmkeys -K FILE | grep -q ': digests signatures OK$'` under pipefail
fn signed(sh: &Sh, line: u32, file: &[u8]) -> R<bool> {
    let d = sh::run(sh, cmd(line, "rpmkeys").arg("-K").arg(os(file.to_vec())), In::Inherit, Out::Capture)?;
    let ok = sh::lines(&d.out).iter().any(|l| l.ends_with(b": digests signatures OK"));
    Ok(d.ok() && ok)
}

/// `( cd DIR && rpm2cpio FILE | cpio -idm --quiet )`: both run in DIR; a
/// DIR cd can't enter is cd's error and a failure.
fn unpack(sh: &Sh, line: u32, dir: &[u8], file: &[u8]) -> R<bool> {
    let dirp = PathBuf::from(os(dir.to_vec()));
    let errno = match std::fs::metadata(&dirp) {
        Err(e) => e.raw_os_error(),
        Ok(m) if !m.is_dir() => Some(libc::ENOTDIR),
        Ok(_) if !sh::executable(&dirp) => Some(libc::EACCES),
        Ok(_) => None,
    };
    if let Some(e) = errno {
        sh.bash_err(line, sh::cat(&[b"cd: ", dir, b": ", sh::strerror(e).as_bytes()]));
        return Ok(false);
    }
    let d = sh::pipeline(
        sh,
        vec![
            cmd(line, "rpm2cpio").arg(os(file.to_vec())).cwd(&dirp),
            cmd(line, "cpio").args(["-idm", "--quiet"]).cwd(&dirp),
        ],
        In::Inherit,
        Out::Inherit,
    )?;
    Ok(d.ok())
}

fn run(sh: &Sh) -> R<()> {
    let patch_dir = sh::var_or("DRIVER_CHECK_PATCHES", "/patches").as_bytes().to_vec();
    let w = sh::var_or("DRIVER_CHECK_WORK", "/tmp/driver-check").as_bytes().to_vec();
    let wp = |s: &str| sh::cat(&[&w, s.as_bytes()]);
    let pp = |s: &[u8]| sh::cat(&[&patch_dir, b"/", s]);
    // the original's variables, exported anew where it inherited them
    sh::setv("PATCH_DIR", os(patch_dir.clone()));
    sh::setv("W", os(w.clone()));

    if !sh::readable(Path::new(&os(pp(b"series")))) {
        return unknown(sh, &sh::cat(&[b"no series file in ", &patch_dir]));
    }
    let series = std::fs::read(os(pp(b"series"))).unwrap_or_default();
    let patches = series_entries(&series);
    sh::seta("PATCHES");
    for p in &patches {
        sh::setv("p", os(p.clone()));
        if !sh::readable(Path::new(&os(pp(p)))) {
            return unknown(sh, &sh::cat(&[b"series lists ", p, b", which is not in ", &patch_dir]));
        }
    }

    let kv = sh::run(
        sh,
        cmd(34, "rpm").args(["-q", "--qf", "%{VERSION}-%{RELEASE}.%{ARCH}", "kernel-core"]).whole_subst(),
        In::Inherit,
        Out::Capture,
    )?;
    sh::setv("KV", os(kv.text()));
    if !kv.ok() {
        return unknown(sh, b"the base image has no kernel-core");
    }
    let kv = kv.text();
    let fv = sh::assign(sh, cmd(36, "rpm").args(["-E", "%fedora"]), In::Inherit)?;
    sh::setv("FV", os(fv.clone()));
    say(sh, &sh::cat(&[b"base kernel ", &kv, b", Fedora ", &fv]))?;

    sh::must(sh, cmd(39, "rm").arg("-rf").arg(os(w.clone())))?;
    sh::must(sh, cmd(40, "mkdir").arg("-p").arg(os(wp("/rpm"))).arg(os(wp("/akmod"))).arg(os(wp("/src"))))?;
    let log = PathBuf::from(os(wp("/dnf.log")));
    // dnf's progress goes to a log; its last lines are printed when it fails.
    let dnf = |line: u32, args: Vec<OsString>| -> R<bool> {
        let d = sh::run(
            sh,
            cmd(43, "dnf5").args(args).stderr(Err2::Stdout),
            In::Inherit,
            Out::File(log.clone(), true),
        )?;
        let _ = line;
        if d.ok() {
            return Ok(true);
        }
        sh::run0(sh, cmd(43, "tail").args(["-n", "15"]).arg(&log))?;
        Ok(false)
    };
    let a = |v: &[&[u8]]| -> Vec<OsString> { v.iter().map(|x| os(x.to_vec())).collect() };

    if !dnf(
        45,
        a(&[
            b"-y",
            b"-q",
            b"install",
            b"--enablerepo=updates-archive",
            &sh::cat(&[b"kernel-devel-", &kv]),
            b"gcc",
            b"gcc-c++",
            b"elfutils-libelf-devel",
            b"make",
            b"patch",
            b"cpio",
        ]),
    )? {
        return unknown(sh, &sh::cat(&[b"kernel-devel-", &kv, b" or the compilers would not install"]));
    }
    // rpmfusion's release package from its mirror, checked against
    // rpmfusion's key from Fedora's own distribution-gpg-keys
    if !dnf(52, a(&[b"-y", b"-q", b"install", b"distribution-gpg-keys"]))? {
        return unknown(sh, b"distribution-gpg-keys would not install");
    }
    let key = sh::cat(&[b"/usr/share/distribution-gpg-keys/rpmfusion/RPM-GPG-KEY-rpmfusion-nonfree-fedora-", &fv]);
    if sh::run0(sh, cmd(54, "rpm").arg("--import").arg(os(key)))? != 0 {
        return unknown(sh, &sh::cat(&[b"no rpmfusion nonfree key for Fedora ", &fv, b" in distribution-gpg-keys"]));
    }
    let release = wp("/rpm/rpmfusion-nonfree-release.rpm");
    let got = sh::run0(
        sh,
        cmd(56, "curl")
            .args(["-fsSL", "--retry", "3", "-o"])
            .arg(os(release.clone()))
            .arg(os(sh::cat(&[
                b"https://mirrors.rpmfusion.org/nonfree/fedora/rpmfusion-nonfree-release-",
                &fv,
                b".noarch.rpm",
            ]))),
    )?;
    if got != 0 {
        return unknown(sh, &sh::cat(&[b"rpmfusion-nonfree-release-", &fv, b" would not download"]));
    }
    if !signed(sh, 59, &release)? {
        return unknown(sh, &sh::cat(&[b"rpmfusion-nonfree-release-", &fv, b" is not signed by rpmfusion's key"]));
    }
    if !dnf(61, a(&[b"-y", b"-q", b"install", &release]))? {
        return unknown(sh, &sh::cat(&[b"rpmfusion-nonfree-release-", &fv, b" would not install"]));
    }
    if !dnf(
        63,
        a(&[
            b"-q",
            b"download",
            b"--enablerepo=rpmfusion-nonfree-nvidia-driver",
            b"--destdir",
            &wp("/rpm"),
            b"akmod-nvidia-open",
        ]),
    )? {
        return unknown(sh, b"akmod-nvidia-open would not download from rpmfusion");
    }
    let akmod = find_first(sh, 65, &wp("/rpm"), &["-name", "akmod-nvidia-open-*.rpm"])?;
    sh::setv("akmod", os(akmod.clone()));
    if akmod.is_empty() {
        return unknown(sh, b"the akmod-nvidia-open download left no rpm");
    }
    let akmod_name = sh::basename(&akmod, b"");
    // dnf5 download checks no signature, and what's unpacked here is built
    if !signed(sh, 68, &akmod)? {
        return unknown(sh, &sh::cat(&[&akmod_name, b" is not signed by rpmfusion's key"]));
    }

    if !unpack(sh, 71, &wp("/akmod"), &akmod)? {
        return unknown(sh, &sh::cat(&[b"could not unpack ", &akmod_name]));
    }
    let srpm = find_first(sh, 73, &wp("/akmod/usr/src/akmods"), &["-name", "nvidia-open-kmod-*.src.rpm"])?;
    sh::setv("srpm", os(srpm.clone()));
    if srpm.is_empty() {
        return unknown(sh, &sh::cat(&[&akmod_name, b" carries no nvidia-open-kmod src.rpm"]));
    }
    let srpm_name = sh::basename(&srpm, b"");
    if !unpack(sh, 75, &wp("/src"), &srpm)? {
        return unknown(sh, &sh::cat(&[b"could not unpack ", &srpm_name]));
    }

    let tarball = find_first(sh, 78, &wp("/src"), &["-maxdepth", "1", "-name", "open-gpu-kernel-modules-*.tar.gz"])?;
    sh::setv("tarball", os(tarball.clone()));
    if tarball.is_empty() {
        return unknown(sh, &sh::cat(&[&srpm_name, b" has no open-gpu-kernel-modules tarball"]));
    }
    let base = sh::basename(&tarball, b".tar.gz");
    let v = base.strip_prefix(b"open-gpu-kernel-modules-".as_slice()).unwrap_or(&base).to_vec();
    sh::setv("V", os(v.clone()));
    say(sh, &sh::cat(&[b"nvidia-open ", &v, b" from ", &akmod_name]))?;
    sh::must(sh, cmd(83, "tar").arg("-C").arg(os(wp("/src"))).arg("-xzf").arg(os(tarball.clone())))?;
    let tree = sh::cat(&[&w, b"/src/open-gpu-kernel-modules-", &v]);
    sh::setv("TREE", os(tree.clone()));
    if !sh::is_dir(Path::new(&os(tree.clone()))) {
        return unknown(sh, &sh::cat(&[b"the tarball did not unpack to open-gpu-kernel-modules-", &v]));
    }

    let patch = |line: u32, file: Vec<u8>| -> R<bool> {
        let c: Cmd = cmd(line, "patch").args(["-s", "-F0", "-p1", "-d"]).arg(os(tree.clone()));
        Ok(sh::run(sh, c, In::File(PathBuf::from(os(file))), Out::Inherit)?.ok())
    };
    let rpmfusion = wp("/src/set_driver_defaults.patch");
    if sh::readable(Path::new(&os(rpmfusion.clone()))) && !patch(88, rpmfusion)? {
        return fail(
            sh,
            &sh::cat(&[b"rpmfusion's own set_driver_defaults.patch does not apply to ", &v, b"; the build will fail the same way"]),
        );
    }
    for p in &patches {
        sh::setv("p", os(p.clone()));
        if !patch(92, pp(p))? {
            return fail(
                sh,
                &sh::cat(&[
                    p,
                    b" no longer applies to nvidia-open ",
                    &v,
                    b". The comment above phase 2b in Containerfile.nvidia says when to drop it and when to rebase it.",
                ]),
            );
        }
    }
    say(sh, &sh::cat(&[format!("{} carried patch(es) apply: ", patches.len()).as_bytes(), &patches.join(&b' ')]))?;

    let jobs = sh::subst(sh, cmd(97, "nproc"))?;
    let built = sh::run(
        sh,
        cmd(97, "make")
            .arg("-C")
            .arg(os(tree.clone()))
            .arg("modules")
            .arg(os(sh::cat(&[b"-j", &jobs])))
            .arg(os(sh::cat(&[b"SYSSRC=/usr/src/kernels/", &kv])))
            .stderr(Err2::Stdout),
        In::Inherit,
        Out::File(PathBuf::from(os(wp("/build.log"))), false),
    )?;
    if !built.ok() {
        say(sh, b"the first errors:")?;
        let g = sh::run0(sh, cmd(99, "grep").args(["-E", "-m", "20", "-A", "3", "error:"]).arg(os(wp("/build.log"))))?;
        if g != 0 {
            // the command after the final ||: errexit applies to it
            sh::must(sh, cmd(99, "tail").args(["-n", "30"]).arg(os(wp("/build.log"))))?;
        }
        return fail(sh, &sh::cat(&[b"nvidia-open ", &v, b" does NOT build against kernel ", &kv]));
    }
    if !sh::nonempty(Path::new(&os(sh::cat(&[&tree, b"/kernel-open/nvidia.ko"])))) {
        return fail(sh, &sh::cat(&[b"make exited 0 against kernel ", &kv, b" but left no kernel-open/nvidia.ko"]));
    }
    say(sh, &sh::cat(&[b"nvidia-open ", &v, b" builds against kernel ", &kv]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_series_without_comments_and_blank_lines() {
        let got = series_entries(b"# carried\n\n a.diff\n   \n\t# x\nb.diff\r\nc.diff");
        assert_eq!(got, [b" a.diff".to_vec(), b"b.diff\r".to_vec(), b"c.diff".to_vec()]);
    }
}
