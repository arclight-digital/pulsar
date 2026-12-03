//! driver-check: will tonight's nvidia image build? Asked in the morning,
//! on the base image the night will build on: it pulls the base and, inside
//! it, runs the inner half (driver-check-inner, the program beside this one,
//! handed over on stdin in a tar with patches/nvidia-open), which compiles
//! rpmfusion's nvidia-open with every carried patch against the base's own
//! kernel. --help prints the original's header, which says the rest.
//!
//! Exit 0 the modules build, 1 they do not, 2 could not tell. The commands
//! are the original's: podman, cp and tar. (Port of scripts/driver-check.sh,
//! which ran scripts/driver-check-inner.sh in the base with bash.)

use std::ffi::OsString;
use std::os::unix::ffi::OsStrExt;

use crate::sh::{self, cmd, os, Exit, In, Out, Sh, R};

const HELP: &str = include_str!("driver_check_help.txt");

pub fn main() -> ! {
    let sh = Sh::new();
    let mut stage: Option<std::path::PathBuf> = None;
    let result = run(&sh, &mut stage);
    sh::finish(result, || match &stage {
        Some(s) => sh::must(&sh, cmd(53, "rm").arg("-rf").arg(s)),
        None => Ok(()),
    })
}

fn run(sh: &Sh, stage: &mut Option<std::path::PathBuf>) -> R<()> {
    let repo = sh.repo();
    let fedora = sh::var_or("FEDORA_VERSION", "45");
    // Kept in step with build.sh and nightly.sh, which name the same base.
    let mut base = sh::var_or("BASE_IMAGE", "quay.io/fedora-ostree-desktops/silverblue");
    base.push(":");
    base.push(&fedora);

    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_bytes() {
            b"--base" => match args.get(i + 1) {
                Some(v) if !v.is_empty() => {
                    base = v.clone();
                    i += 1;
                }
                _ => {
                    sh.bash_err(37, "2: --base needs an image reference");
                    return Err(Exit::Code(1));
                }
            },
            b"-h" | b"--help" => {
                sh.out(HELP)?;
                return Err(Exit::Code(0));
            }
            a => return sh.die(2, sh::cat(&[b"unknown argument: ", a])),
        }
        i += 1;
    }

    // the original's variables, exported anew where it inherited them
    sh::setv("REPO", &repo);
    sh::setv("FEDORA_VERSION", &fedora);
    sh::setv("BASE", &base);

    if !sh::command_v("podman") {
        return sh.die(2, "driver-check: could not tell: podman is not installed");
    }
    if !sh::readable(&repo.join("patches/nvidia-open/series")) {
        return sh.die(2, "driver-check: could not tell: no patches/nvidia-open/series");
    }

    sh.out(sh::cat(&[b"driver-check: pulling ", base.as_bytes(), b"\n"]))?;
    let pulled = sh::run(sh, cmd(49, "podman").args(["pull", "-q"]).arg(&base), In::Inherit, Out::Null)?;
    if !pulled.ok() {
        return sh.die(2, sh::cat(&[b"driver-check: could not tell: ", base.as_bytes(), b" would not pull"]));
    }

    let dir = sh::assign(sh, cmd(52, "mktemp").args(["-d", "-t", "driver-check-XXXXXX"]), In::Inherit)?;
    let dir = std::path::PathBuf::from(os(dir));
    sh::setv("stage", &dir);
    *stage = Some(dir.clone());
    let d = |s: &str| os(sh::cat(&[sh::bytes(&dir), s.as_bytes()]));
    let r = |s: &str| os(sh::cat(&[sh::bytes(&repo), s.as_bytes()]));
    sh::must(sh, cmd(54, "cp").arg("-a").arg(r("/patches/nvidia-open/.")).arg(d("/")))?;
    // the inner half is a program now: the driver-check-inner beside this
    // one (the entry scripts run the build of this checkout, all of
    // rust/pulsar-iso's programs in one folder)
    let inner = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("driver-check-inner")))
        .unwrap_or_else(|| std::path::PathBuf::from("driver-check-inner"));
    sh::must(sh, cmd(55, "cp").arg(inner).arg(d("/.driver-check-inner")))?;

    sh::setv("rc", "0");
    let done = sh::pipeline(
        sh,
        vec![
            cmd(58, "tar").arg("-C").arg(&dir).args(["-cf", "-", "."]),
            cmd(59, "podman").args(["run", "--rm", "-i", "--pull=never"]).arg(&base).args([
                "bash",
                "-c",
                "mkdir -p /patches && tar -C /patches -xf - && exec /patches/.driver-check-inner",
            ]),
        ],
        In::Inherit,
        Out::Inherit,
    )?;
    sh::setv("rc", done.status().to_string());
    match done.status() {
        rc @ (0 | 1 | 2) => Err(Exit::Code(rc)),
        rc => sh.die(2, format!("driver-check: could not tell: the container exited {rc}")),
    }
}
