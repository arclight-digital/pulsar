//! assemble -- a commit's Pulsar, built on the published base, and booted.
//!
//!   pulsar-gate assemble [--repo DIR] [--no-boot] [--keep-image]
//!
//! Everything below the Containerfile's "pulsar: the base ends here" line --
//! Pulsar's own files and the steps that finish the image with them -- built,
//! verbatim, FROM the published image (pinned by digest), so the base is not
//! rebuilt. Then boot-check boots the result the way the nightly's boot gate
//! does. This is the gate's L3: a change to Pulsar's software, units or boot
//! config seen booting before it merges.
//!
//! The published image already holds the files its own commit installed, and a
//! COPY can only add. So the build first removes every file the published
//! commit's COPYs put in the image: a file this commit deleted is gone, as
//! it would be from a fresh build. (A file of Pulsar's that replaced a
//! package's own copy of it comes back as nothing, not as the package's; such a
//! deletion is the one thing this can't show.)
//!
//! The boot also runs the boot probes (rust/pulsar-boot-probes, which the
//! Containerfile's boot-probes stage builds; boot-check --probe): what a
//! unit, rule or drop-in says it does, looked at on the booted machine.
//!
//! Exit 0 when the image builds, its first boot reports ok and every probe
//! passes. (Port of scripts/assemble.)

use std::collections::BTreeSet;

use crate::args::{opt, Parser};
use crate::containerfile::{self as cfile, re};
use crate::pyjson::{self, Py};
use crate::{proc, py, Fail, R};

const MARKER: &str = "# pulsar: the base ends here.";
const PUBLISHED: &str = "ghcr.io/arclight-digital/pulsar";

fn git(repo: &str, args: &[&str]) -> R<String> {
    let mut argv = vec!["git", "-C", repo];
    argv.extend_from_slice(args);
    proc::capture(&argv)
}

/// the instructions below the marker, and the text above it (its ARGs)
pub fn lower_half(text: &str) -> R<(String, String)> {
    let lines: Vec<&str> = text.split('\n').collect();
    let Some(at) = lines.iter().position(|l| py::strip(l) == MARKER) else {
        return Err(Fail::Crash("StopIteration".into()));
    };
    Ok((lines[..at].join("\n"), lines[at..].join("\n")))
}

/// every path a COPY in the Containerfile put in the image, at commit rev
/// (every COPY there is a file of Pulsar's; one into /tmp is build-time only)
pub fn installed_paths(repo: &str, rev: &str) -> R<Vec<String>> {
    let text = git(repo, &["show", &format!("{rev}:Containerfile")])?;
    let ins = cfile::instructions_text(&text);
    let files: Vec<String> =
        py::splitlines(&git(repo, &["ls-tree", "-r", "--name-only", rev])?).into_iter().map(str::to_string).collect();
    let mut out: BTreeSet<String> = BTreeSet::new();
    for (_, t) in &ins {
        if !t.starts_with("COPY") {
            continue;
        }
        let (flags, rest) = cfile::split_flags(py::from_char(t, 4))?;
        if flags.iter().any(|f| f.starts_with("--from")) {
            continue;
        }
        let parts = py::split(&rest).map_err(|e| Fail::Crash(format!("ValueError: {e}")))?;
        let Some((dst, srcs)) = parts.split_last() else {
            return Err(Fail::Crash("IndexError: list index out of range".into()));
        };
        for src in srcs {
            if src.ends_with('/') {
                for f in &files {
                    if let Some(rest) = f.strip_prefix(src.as_str()) {
                        out.insert(py::path_join(dst, rest));
                    }
                }
            } else if dst.ends_with('/') {
                out.insert(py::path_join(dst, py::basename(src)));
            } else {
                out.insert(dst.clone());
            }
        }
    }
    // never a path outside the image's own trees
    Ok(out.into_iter().filter(|p| (p.starts_with("/usr/") || p.starts_with("/etc/")) && !p.contains("..")).collect())
}

pub fn parser() -> Parser {
    Parser {
        prog: "assemble",
        specs: vec![
            opt("--repo"),
            opt("--no-boot").flag(),
            opt("--keep-image").flag(),
            opt("--tag").help("name for the built image (kept with --keep-image)"),
            opt("--infra").help("the infra checkout boot-check takes the gate scripts from"),
            opt("--published").help("the published image to start from (default: :latest)"),
        ],
    }
}

fn key<'a>(v: &'a Py, k: &str) -> R<&'a Py> {
    match v {
        Py::Dict(d) => d.get(k).ok_or_else(|| Fail::Crash(format!("KeyError: {}", py::repr(k)))),
        other => Err(Fail::Crash(format!("TypeError: '{}' object is not subscriptable", pyjson::type_name(other)))),
    }
}

pub fn main(argv: &[String]) -> R<i32> {
    proc::catch(libc::SIGINT);
    let a = crate::args::parse_or_exit(&parser(), argv);
    let repo = py::realpath_str(&a.get("repo").map(str::to_string).unwrap_or_else(crate::default_repo));
    let published = a.get("published").map(str::to_string).unwrap_or_else(|| format!("{PUBLISHED}:latest"));

    let inspect = proc::capture(&["skopeo", "inspect", "--no-tags", &format!("docker://{published}")])?;
    let info = pyjson::loads_str(&inspect).map_err(|e| Fail::Crash(format!("json.decoder.JSONDecodeError: {}", e.text())))?;
    let digest = pyjson::py_str(key(&info, "Digest")?);
    let labels = key(&info, "Labels")?;
    let base_rev = pyjson::py_str(key(labels, "org.opencontainers.image.revision")?);
    // the pulsar-base the published image was built on, when it says (a
    // nightly since the split): the lower half goes on that, as the nightly
    // builds it; before that, on the published image less its own files
    let mut pulsar_base = match labels {
        // `if pulsar_base`: a label that is null (or "", or any value Python
        // calls false) is no base, as an absent one is
        Py::Dict(d) => d
            .get("digital.arclight.pulsar.base-image")
            .filter(|v| pyjson::truthy(v))
            .map(pyjson::py_str)
            .unwrap_or_default(),
        other => return Err(Fail::Crash(format!("AttributeError: '{}' object has no attribute 'get'", pyjson::type_name(other)))),
    };
    if !pulsar_base.is_empty()
        && proc::capture_any(&["skopeo", "inspect", "--no-tags", &format!("docker://{pulsar_base}")])?.code != 0
    {
        crate::say_out(&format!(
            "==> {pulsar_base} can't be read from here (private, or gone); assembling on the published image instead"
        ));
        pulsar_base.clear();
    }
    git(&repo, &["cat-file", "-e", &format!("{base_rev}^{{commit}}")])?;

    let cf_path = py::path_join(&repo, "Containerfile");
    let cf_text = cfile::read_text(&cf_path)?;
    let (above, below) = lower_half(&cf_text)?;
    // the lower half's own FROM ${BASE}: the FROM is assemble's to write
    let below: String = below
        .split('\n')
        .filter(|l| !re!(r"^FROM{s}+\$\{?BASE\}?{s}*$").is_match(l))
        .collect::<Vec<_>>()
        .join("\n");
    // ARG defaults from above the marker, which a FROM resets
    let args: Vec<String> =
        cfile::instructions_text(&above).into_iter().filter(|(_, t)| t.starts_with("ARG ")).map(|(_, t)| t).collect();
    // Base steps (above the marker) that changed since the published image:
    // run first, verbatim, so the lower half sees what they make now (the
    // gamescale step's broker units, which the final step enables).
    let marker_line = cf_text.split('\n').position(|l| py::strip(l) == MARKER).map(|i| i + 1).unwrap_or(0);
    let changed = proc::capture(&[crate::me().as_str(), "changed-steps", "--repo", &repo, "--base", &base_rev])?;
    let mut early: BTreeSet<usize> = BTreeSet::new();
    for l in py::splitlines(&changed) {
        let f: Vec<&str> = l.split('\t').collect();
        if f[0] != "Containerfile" {
            continue;
        }
        let Some(n) = f.get(1).and_then(|s| py::int(s)).and_then(|s| s.parse::<usize>().ok()) else {
            return Err(Fail::Crash(format!(
                "ValueError: invalid literal for int() with base 10: {}",
                py::repr(f.get(1).copied().unwrap_or(""))
            )));
        };
        if n < marker_line {
            early.insert(n);
        }
    }
    // a step inside a build tool's stage (flatpak-fix) is not one of them: the
    // stage is copied in whole below and built as itself. The base stage's are:
    // they are what this half is built on (FROM ${BASE}), and since the split
    // every base step is inside it (a filter on any named stage ran none).
    let stages = cfile::named_stages(&cf_path)?;
    let early: Vec<usize> = early.into_iter().filter(|&ln| cfile::in_image_chain(&stages, ln)).collect();
    let early_steps: Vec<String> =
        cfile::instructions(&cf_path)?.into_iter().filter(|(ln, _)| early.contains(ln)).map(|(_, t)| t).collect();
    let old = installed_paths(&repo, &base_rev)?;
    let listf = py::path_join(&repo, ".assemble-remove");
    let cf = py::path_join(&repo, ".assemble.Containerfile");
    let probe_dir = py::path_join(&repo, ".assemble-probes");
    let tag = a.set("tag").map(str::to_string).unwrap_or_else(|| format!("localhost/pulsar-assembled:{}", proc::pid()));
    write(&listf, &format!("{}\n", old.join("\n")))?;
    {
        // the named stages above the base (userland: Pulsar's own files, which
        // the lower half copies in; pulsar-build: the build program its steps
        // mount; flatpak-fix, which a base step mounts from and an early step
        // below may need), and the ARGs before the first FROM that their FROMs use
        let ab: Vec<&str> = above.split('\n').collect();
        let first = ab.iter().position(|l| l.starts_with("FROM ")).unwrap_or(ab.len());
        let mut stage: Vec<&str> = ab[..first].iter().filter(|l| l.starts_with("ARG ")).copied().collect();
        for (i, l) in ab.iter().enumerate() {
            // every named stage but the base itself, which assemble replaces
            if l.starts_with("FROM ") && l.to_uppercase().contains(" AS ") && !re!(r"(?i){s}AS{s}+base{s}*$").is_match(l) {
                let j = (i + 1..ab.len()).find(|&k| ab[k].starts_with("FROM ")).unwrap_or(ab.len());
                stage.extend_from_slice(&ab[i..j]);
            }
        }
        let mut text = String::new();
        if !stage.is_empty() {
            // the ARGs before the first FROM, which a stage's FROM line may use
            let first = ab.iter().position(|l| l.starts_with("FROM ")).unwrap_or(0);
            for l in ab[..first].iter().filter(|l| l.starts_with("ARG ")) {
                text.push_str(l);
                text.push('\n');
            }
            text.push_str(&stage.join("\n"));
            text.push('\n');
        }
        let from = if pulsar_base.is_empty() { format!("{PUBLISHED}@{digest}") } else { pulsar_base.clone() };
        text.push_str(&format!("FROM {from}\n"));
        for t in &args {
            text.push_str(t);
            text.push('\n');
        }
        for t in &early_steps {
            text.push_str("# a base step this commit changed\n");
            text.push_str(t);
            text.push('\n');
        }
        if pulsar_base.is_empty() {
            text.push_str("# what the published image's own commit installed, gone\n");
            text.push_str("RUN --mount=type=bind,source=.assemble-remove,target=/run/assemble-remove xargs -r -d '\\n' rm -f -- < /run/assemble-remove\n");
        }
        text.push_str(&below);
        text.push('\n');
        write(&cf, &text)?;
        let on = if !pulsar_base.is_empty() {
            format!("{} (the published image's base)", pulsar_base.chars().take(60).collect::<String>())
        } else {
            format!(
                "{PUBLISHED}@{} (built from {}), {} published files removed",
                digest.chars().take(19).collect::<String>(),
                base_rev.chars().take(12).collect::<String>(),
                old.len()
            )
        };
        let head = py::strip(&git(&repo, &["rev-parse", "--short", "HEAD"])?).to_string();
        let early_text = if early.is_empty() { "none".to_string() } else { py::repr_ints(&early) };
        crate::say_out(&format!("==> assembling {head} on {on}; changed base steps first: {early_text}"));
    }
    // try: ... finally: the files and the image go
    let r = (|| -> R<i32> {
        let rc = proc::call(&["podman", "build", "--file", &cf, "-t", &tag, &repo])?;
        if rc != 0 {
            crate::say_out("==> assembly FAILED");
            return Ok(1);
        }
        if a.flag("no_boot") {
            return Ok(0);
        }
        let version = py::strip(&proc::capture(&["podman", "run", "--rm", &tag, "sh", "-c", ". /usr/lib/os-release; echo $VERSION"])?)
            .to_string();
        let mut cmd = vec![crate::me(), "boot-check".into(), tag.clone(), "--version".into(), version];
        if let Some(p) = boot_probes(&repo, &cf_text, &cf, &probe_dir)? {
            cmd.push("--probe".into());
            cmd.push(p);
        }
        if let Some(i) = a.set("infra") {
            cmd.push("--infra".into());
            cmd.push(i.into());
        }
        proc::call(&cmd)
    })();
    for p in [&cf, &listf] {
        let _ = std::fs::remove_file(p);
    }
    let _ = std::fs::remove_dir_all(&probe_dir);
    if !a.flag("keep_image") {
        proc::quiet(&["podman", "rmi", "-f", &tag]);
    }
    r
}

/// The probes boot-check runs in the booted image: this commit's, from the
/// Containerfile's boot-probes stage (rust/pulsar-boot-probes), built from
/// the assembled Containerfile, whose rust stage the image build just made,
/// and copied out to `dir`. A checkout from before the stage has its
/// tests/boot-probes scripts instead, and one with neither has none.
fn boot_probes(repo: &str, cf_text: &str, cf: &str, dir: &str) -> R<Option<String>> {
    if !cf_text.split('\n').any(|l| py::strip(l) == "FROM scratch AS boot-probes") {
        let old = py::path_join(&py::path_join(repo, "tests"), "boot-probes");
        return Ok(std::path::Path::new(&old).is_dir().then_some(old));
    }
    let ptag = format!("localhost/pulsar-assemble-probes:{}", proc::pid());
    let built = proc::call_to(&["podman", "build", "-q", "--target", "boot-probes", "-t", &ptag, "--file", cf, repo], proc::Sink::Null)?;
    if built != 0 {
        return Err(Fail::Msg("assemble: the boot-probes stage did not build".into()));
    }
    // try: ... finally: the container and the image go
    let r = (|| -> R<()> {
        let cid = py::strip(&proc::capture(&["podman", "create", &ptag, "true"])?).to_string();
        let _ = std::fs::remove_dir_all(dir);
        let copied = std::fs::create_dir_all(dir)
            .map_err(|e| Fail::Crash(py::os_line(&e, Some(std::path::Path::new(dir)))))
            .and_then(|_| proc::run(&["podman", "cp", &format!("{cid}:/."), &format!("{dir}/")], proc::Sink::Null));
        proc::quiet(&["podman", "rm", "-f", &cid]);
        copied
    })();
    proc::quiet(&["podman", "rmi", "-f", &ptag]);
    r.map(|_| Some(dir.to_string()))
}

fn write(path: &str, text: &str) -> R<()> {
    std::fs::write(path, text).map_err(|e| Fail::Crash(py::os_line(&e, Some(std::path::Path::new(path)))))
}
