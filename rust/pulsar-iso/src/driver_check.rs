//! driver-check: will tonight's nvidia image build? Asked in the morning,
//! on the base image the night will build on: it pulls the base and, inside
//! it, runs the inner half (driver-check-inner, the program beside this one,
//! handed over on stdin in a tar with patches/nvidia-open), which compiles
//! rpmfusion's nvidia-open with every carried patch against the base's own
//! kernel. --help says the rest.
//!
//! Exit 0 the modules build, 1 they do not, 2 could not tell. 1 is only
//! ever the inner half's answer: anything that goes wrong here is a 2.

use std::io::Write;
use std::path::Path;
use std::process::Stdio;

use crate::run::{self, Res, Runner, Stop};

const HELP: &str = include_str!("driver_check_help.txt");

pub fn main() -> ! {
    let r = Runner::watching("driver-check", 2);
    let mut stage: Option<tempfile::TempDir> = None;
    let result = run(&r, &mut stage);
    // process::exit and a signal's death run no destructors: remove it here
    if let Some(dir) = stage {
        let path = dir.path().to_path_buf();
        if let Err(e) = dir.close() {
            r.say(format_args!("cannot remove {}: {e}", path.display()));
        }
    }
    run::finish(result)
}

fn run(r: &Runner, stage: &mut Option<tempfile::TempDir>) -> Res<()> {
    let could_not_tell = |why: String| r.fail(2, format_args!("could not tell: {why}"));
    let repo = run::checkout().map_err(|e| could_not_tell(format!("cannot find the checkout: {e}")))?;
    let env = |name: &str, default: &str| std::env::var(name).ok().filter(|v| !v.is_empty()).unwrap_or_else(|| default.into());
    // Kept in step with Containerfile's ARG FEDORA_VERSION (unless overridden).
    let default_fv = std::fs::read_to_string(repo.join("Containerfile"))
        .ok()
        .and_then(|t| {
            t.lines()
                .find_map(|l| l.strip_prefix("ARG FEDORA_VERSION="))
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        })
        .unwrap_or_else(|| "45".into());
    let mut base = format!("{}:{}", env("BASE_IMAGE", "quay.io/fedora-ostree-desktops/silverblue"), env("FEDORA_VERSION", &default_fv));

    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--base" => match args.next() {
                Some(v) if !v.is_empty() => base = v,
                _ => return Err(r.fail(2, "--base needs an image reference")),
            },
            "-h" | "--help" => {
                let _ = std::io::stdout().write_all(HELP.as_bytes());
                return Ok(());
            }
            _ => return Err(r.fail(2, format_args!("unknown argument: {a}"))),
        }
    }

    if which::which("podman").is_err() {
        return Err(could_not_tell("podman is not installed".into()));
    }
    let patches = repo.join("patches/nvidia-open");
    if std::fs::File::open(patches.join("series")).is_err() {
        return Err(could_not_tell("no patches/nvidia-open/series".into()));
    }

    r.out(format_args!("driver-check: pulling {base}"))?;
    if r.status(r.cmd("podman").args(["pull", "-q", &base]).stdout(Stdio::null()))? != 0 {
        return Err(could_not_tell(format!("{base} would not pull")));
    }

    let dir = tempfile::Builder::new()
        .prefix("driver-check-")
        .tempdir()
        .map_err(|e| could_not_tell(format!("cannot make a scratch folder: {e}")))?;
    let dir = stage.insert(dir).path().to_path_buf();
    // cp -a: the series and its patches as they are, modes and all
    if r.status(r.cmd("cp").arg("-a").arg(patches.join(".")).arg(format!("{}/", dir.display())))? != 0 {
        return Err(could_not_tell("cannot copy patches/nvidia-open".into()));
    }
    // the inner half is the driver-check-inner beside this program (the
    // entry scripts run the build of this checkout, all of rust/pulsar-iso's
    // programs in one folder)
    let inner = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("driver-check-inner")))
        .ok_or_else(|| could_not_tell("cannot find driver-check-inner".into()))?;
    std::fs::copy(&inner, dir.join(".driver-check-inner"))
        .map_err(|e| could_not_tell(format!("cannot copy {}: {e}", inner.display())))?;

    let (tar, container) = r.pipe(
        r.cmd("tar").arg("-C").arg(&dir).args(["-cf", "-", "."]),
        r.cmd("podman").args(["run", "--rm", "-i", "--pull=never", &base]).args([
            "bash",
            "-c",
            "mkdir -p /patches && tar -C /patches -xf - && exec /patches/.driver-check-inner",
        ]),
    )?;
    match container {
        0 if tar != 0 => Err(could_not_tell(format!("tar could not pack {} (status {tar})", Path::new(&dir).display()))),
        0 => Ok(()),
        // the inner half said why
        1 | 2 => Err(Stop::Status(container)),
        _ => Err(could_not_tell(format!("the container exited {container}"))),
    }
}
