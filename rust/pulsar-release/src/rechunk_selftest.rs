//! rechunk-selftest [--no-build] [--quick] [--work DIR]: the whole rechunk
//! path exercised against a toy image, in minutes, anywhere.
//!
//! The toy is silverblue plus three marker files, named like production
//! (ghcr.io/arclight-digital/pulsar-selftest, never pushed): a reference
//! that falls back to a registry pull would pull a DIFFERENT image under a
//! registry-shaped name, which is the bug a safe local name can't
//! reproduce. Three questions about reference resolution (--from reads local
//! storage; an absent image falls back to a pull, silently; a graphroot that
//! resolves elsewhere is refused), then, unless --quick, a full chunk whose
//! layers must hold the marker, and scripts/diff-chunk-metadata.sh on it.
//!
//! Exit: 0 all questions answered and the answers are good, 1 a check
//! failed, 2 could not determine (a tool is missing, the store cannot be
//! read, a file in the work folder cannot be written or read). It runs
//! podman, skopeo, tar, timeout and scripts/diff-chunk-metadata.sh.

use crate::run::{self, fail, R};
use serde::Deserialize;
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::Stdio;

const HELP: &str = include_str!("help/rechunk-selftest.txt");
const MARKER: &str = "usr/lib/pulsar-selftest-unowned";

struct Selftest {
    fv: String,
    toy: String,
    work: String,
    work_target: String,
    graphroot: String,
    mount_target: String,
    storage_conf: String,
}

/// `/mnt/x` is `/var/mnt/x` inside an ostree image, where /mnt is a link.
fn target(p: &str) -> String {
    if p.starts_with("/mnt/") {
        format!("/var{p}")
    } else {
        p.to_string()
    }
}

fn write(path: &str, text: &str) -> R {
    std::fs::write(path, text).or_else(|e| fail(2, &format!("cannot write {path}: {e}")))
}

/// What a run said, from its log.
fn said(log: &str) -> R<String> {
    match std::fs::read(log) {
        Ok(b) => Ok(String::from_utf8_lossy(&b).into_owned()),
        Err(e) => fail(2, &format!("cannot read {log}: {e}")),
    }
}

/// The last `most` lines of what a run said.
fn end_of(said: &str, most: usize) -> impl Iterator<Item = &str> {
    let lines: Vec<&str> = said.lines().collect();
    let from = lines.len().saturating_sub(most);
    lines.into_iter().skip(from)
}

impl Selftest {
    /// An OCI layout the tool can open: it opens the destination before it
    /// resolves --from, so an unseeded one masks the answer.
    fn seed(&self, slot: &str) -> R {
        let d = format!("{}/{slot}", self.work);
        match std::fs::remove_dir_all(&d) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return fail(2, &format!("cannot remove {d}: {e}")),
            _ => {}
        }
        std::fs::create_dir_all(format!("{d}/blobs/sha256")).or_else(|e| fail(2, &format!("cannot make {d}: {e}")))?;
        write(&format!("{d}/oci-layout"), r#"{"imageLayoutVersion":"1.0.0"}"#)?;
        write(&format!("{d}/index.json"), r#"{"schemaVersion":2,"manifests":[]}"#)
    }

    /// The chunk tool in the toy image, writing to WORK/SLOT, everything it
    /// says in LOG; under `timeout LIMIT` when there is a limit.
    fn chunk(&self, slot: &str, args: &[&str], log: &str, limit: Option<&str>) -> R<i32> {
        let to = std::fs::File::create(log).or_else(|e| fail(2, &format!("cannot write {log}: {e}")))?;
        let too = to.try_clone().or_else(|e| fail(2, &format!("cannot write {log}: {e}")))?;
        self.seed(slot)?;
        let limit = limit.map_or_else(|| run::var("CHUNK_TIMEOUT"), str::to_string);
        let mut c = if limit.is_empty() {
            run::cmd("podman")
        } else {
            let mut c = run::cmd("timeout");
            c.args([&limit, "podman"]).env("CHUNK_TIMEOUT", &limit);
            c
        };
        c.args(["run", "--rm", "--privileged"])
            .args(["-v", &format!("{}:{}", self.graphroot, self.mount_target)])
            .args(["-v", &format!("{}:{}", self.work, self.work_target)])
            .args(["-v", &format!("{}:/etc/containers/storage.conf:ro", self.storage_conf)])
            .arg(format!("{}:{}", self.toy, self.fv))
            .args(["rpm-ostree", "compose", "build-chunked-oci", "--bootc", "--format-version", "1", "--max-layers", "200"])
            .args(args)
            .args(["--output", &format!("oci:{}/{slot}:build", self.work)])
            .stdout(to)
            .stderr(too);
        Ok(run::status(&mut c))
    }
}

#[derive(Deserialize)]
struct Inspected {
    #[serde(rename = "Layers")]
    layers: Vec<serde_json::Value>,
}

/// Whether `tar -tf BLOB` lists the marker. tar is let go at the first line
/// that does.
fn blob_has_marker(blob: &Path) -> bool {
    let mut tar = run::cmd("tar");
    tar.arg("-tf").arg(blob).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    let Ok(mut tar) = tar.spawn() else { return false };
    let found = tar.stdout.take().is_some_and(|listed| {
        BufReader::new(listed).split(b'\n').map_while(Result::ok).any(|l| String::from_utf8_lossy(&l).contains(MARKER))
    });
    let _ = tar.wait();
    found
}

pub fn main(args: &[String]) -> R {
    let repo = run::repo()?;
    let fv = crate::default_fedora_version(&repo);
    // registry-shaped on purpose, and never pushed
    let toy = run::var_or("TOY", "ghcr.io/arclight-digital/pulsar-selftest");
    let base_image = format!("quay.io/fedora-ostree-desktops/silverblue:{fv}");

    let mut work = run::var("PULSAR_SELFTEST_DIR");
    let mut do_build = true;
    let mut quick = false;
    let mut args = args.iter();
    while let Some(a) = args.next() {
        match a.as_str() {
            "--no-build" => do_build = false,
            "--quick" => quick = true,
            "--work" => match args.next().filter(|w| !w.is_empty()) {
                Some(w) => work = w.clone(),
                None => return fail(1, "--work needs a directory"),
            },
            "-h" | "--help" => return run::out(HELP),
            a => return fail(2, &format!("unknown argument: {a}")),
        }
    }
    // Not /tmp: it is tmpfs on a Fedora desktop, and these layouts are
    // gigabytes.
    if work.is_empty() {
        let cache = match run::var("XDG_CACHE_HOME") {
            c if c.is_empty() => format!("{}/.cache", run::need("HOME")?),
            c => c,
        };
        work = format!("{cache}/pulsar-selftest");
    }

    for tool in ["podman", "skopeo", "tar", "timeout"] {
        if which::which(tool).is_err() {
            return fail(2, &format!("missing: {tool}"));
        }
    }
    std::fs::create_dir_all(&work).or_else(|e| fail(2, &format!("cannot make {work}: {e}")))?;

    // The store, as podman has it: the tool must see the same absolute
    // path the build wrote to (the storage database records them).
    let info = |f: &str| run::stdout(run::cmd("podman").args(["info", "--format", f]).stderr(Stdio::null())).1;
    let graphroot = info("{{.Store.GraphRoot}}");
    let runroot = info("{{.Store.RunRoot}}");
    let driver = info("{{.Store.GraphDriverName}}");
    if graphroot.is_empty() || driver.is_empty() {
        return fail(2, "cannot read podman store info");
    }
    let mount_target = target(&graphroot);
    let storage_conf = format!("{work}/storage.conf");
    write(&storage_conf, &format!("[storage]\ndriver = \"{driver}\"\ngraphroot = \"{graphroot}\"\nrunroot = \"{runroot}\"\n"))?;
    let work_target = target(&work);

    run::line(&format!("store:  {graphroot} ({driver}) mounted at {mount_target}"))?;
    run::line(&format!("work:   {work} mounted at {work_target}"))?;
    run::line("")?;

    let t = Selftest {
        fv: fv.clone(),
        toy: toy.clone(),
        work: work.clone(),
        work_target: work_target.clone(),
        graphroot: graphroot.clone(),
        mount_target,
        storage_conf,
    };
    let toy_ref = format!("{toy}:{fv}");

    // The toy: a packaged file modified after install, an unpackaged file,
    // and a generated file in a package-owned directory.
    if do_build {
        let containerfile = format!("{work}/Containerfile.toy");
        write(
            &containerfile,
            &format!(
                "FROM {base_image}\nRUN sed -i 's|^VERSION=.*|VERSION=\"SELFTEST\"|' /usr/lib/os-release \\\n \
                 && echo SELFTEST > /usr/lib/pulsar-selftest-unowned \\\n \
                 && echo SELFTEST > /usr/share/pixmaps/pulsar-selftest-generated\n"
            ),
        )?;
        run::line("==> building the toy image")?;
        if run::status(run::cmd("podman").args(["build", "--pull=newer", "-f", &containerfile, "-t", &toy_ref, &work])) != 0 {
            return fail(2, "the toy image did not build");
        }
        run::line("")?;
    }
    if run::status(run::cmd("podman").args(["image", "exists", &toy_ref])) != 0 {
        return fail(2, "no toy image; drop --no-build");
    }
    let show_end = |said: &str, most: usize| end_of(said, most).try_for_each(|l| run::line(&format!("      {l}")));

    // Does --from read the image just built? A verdict arrives in seconds.
    // "Generating commit" means it resolved from storage, which is the
    // whole question. "Trying to pull" is the silent fallback.
    run::line("==> checking whether --from reads local storage")?;
    let resolve_log = format!("{work}/resolve.log");
    t.chunk("resolve", &["--from", &toy_ref], &resolve_log, Some("120"))?;
    let resolve = said(&resolve_log)?;
    let resolved = if resolve.contains("Trying to pull") {
        run::line(&format!("  {toy_ref}: FELL BACK TO REGISTRY PULL"))?;
        false
    } else if ["Generating commit", "Building package mapping", "Committing"].iter().any(|p| resolve.contains(p)) {
        run::line(&format!("  {toy_ref}: RESOLVED FROM LOCAL STORAGE"))?;
        true
    } else {
        run::line(&format!("  {toy_ref}: inconclusive"))?;
        show_end(&resolve, 6)?;
        false
    };

    // The silent fallback itself: an image that is not in the store is
    // quietly fetched, which is why the build asserts on content after.
    run::line("")?;
    run::line("==> checking behavior when the image is NOT in the store")?;
    let absent_log = format!("{work}/absent.log");
    t.chunk("absent", &["--from", &format!("{toy}-does-not-exist:{fv}")], &absent_log, Some("120"))?;
    let absent = said(&absent_log)?;
    if absent.contains("Trying to pull") {
        run::line("  falls back to a registry pull silently (expected; this is why")?;
        run::line("  build.sh asserts on os-release content after every rechunk)")?;
    } else {
        run::line("  no registry fallback observed; the build's content assertion may")?;
        run::line("  now be guarding a failure mode that no longer exists")?;
        show_end(&absent, 4)?;
    }

    // A graphroot that resolves, through a link, to something other than
    // what the store's database recorded must fail, not fall back.
    run::line("")?;
    run::line("==> checking behavior when the graphroot resolves elsewhere")?;
    let mismatch_conf = format!("{work}/mismatch.conf");
    write(&mismatch_conf, &format!("[storage]\ndriver = \"{driver}\"\ngraphroot = \"/mnt/podman\"\nrunroot = \"{runroot}\"\n"))?;
    t.seed("mismatch")?;
    let mismatch_log = format!("{work}/mismatch.log");
    let to = std::fs::File::create(&mismatch_log).or_else(|e| fail(2, &format!("cannot write {mismatch_log}: {e}")))?;
    let too = to.try_clone().or_else(|e| fail(2, &format!("cannot write {mismatch_log}: {e}")))?;
    run::status(
        run::cmd("podman")
            .args(["run", "--rm", "--privileged", "-v", &format!("{graphroot}:/var/mnt/podman")])
            .args(["-v", &format!("{work}:{work_target}")])
            .args(["-v", &format!("{mismatch_conf}:/etc/containers/storage.conf:ro")])
            .arg(&toy_ref)
            .args(["rpm-ostree", "compose", "build-chunked-oci", "--bootc", "--format-version", "1"])
            .args(["--from", &toy_ref, "--output", &format!("oci:{work_target}/mismatch:build")])
            .env("CHUNK_TIMEOUT", "120")
            .stdout(to)
            .stderr(too),
    );
    let mismatch = said(&mismatch_log)?;
    let mut pulled = false;
    if mismatch.contains("configuration mismatch") {
        run::line("  refused with a database configuration mismatch, loudly")?;
    } else if mismatch.contains("Trying to pull") {
        run::line("  SILENTLY PULLED instead of refusing (this is the shipped-stale bug)")?;
        pulled = true;
    } else {
        run::line("  inconclusive")?;
        show_end(&mismatch, 4)?;
    }

    run::line("")?;
    if !resolved || pulled {
        return fail(1, &format!("reference resolution is not behaving; logs in {work}"));
    }
    if quick {
        return Ok(());
    }

    // Resolving locally is an inference until the bytes are read back: the
    // marker can only be in the output if the tool read this build's image.
    run::line("")?;
    run::line("==> chunking for real with the winning reference")?;
    let proof_log = format!("{work}/proof.log");
    if t.chunk("proof", &["--from", &toy_ref], &proof_log, None)? != 0 {
        end_of(&said(&proof_log)?, 20).for_each(run::note);
        return fail(1, &format!("the winning reference failed a full chunk; see {proof_log}"));
    }

    let (_, inspected) = run::stdout(run::cmd("skopeo").args(["inspect", &format!("oci:{work}/proof:build")]).stderr(Stdio::null()));
    let layers = serde_json::from_str::<Inspected>(&inspected).map_or("?".to_string(), |i| i.layers.len().to_string());
    run::line(&format!("chunked into {layers} layers"))?;

    let sha = format!("{work}/proof/blobs/sha256");
    let mut blobs: Vec<_> = match std::fs::read_dir(&sha) {
        Ok(d) => d.filter_map(|e| e.ok().map(|e| e.path())).collect(),
        Err(e) => return fail(2, &format!("cannot read {sha}: {e}")),
    };
    blobs.sort();
    if !blobs.iter().any(|b| blob_has_marker(b)) {
        return fail(1, "the chunked output does NOT contain this build's marker");
    }
    run::line("marker present: the chunked output holds the image this script built")?;

    // The same script the build runs before it pushes, so the baseline
    // learned here is the one that gates there.
    run::line("")?;
    run::line("==> checking rechunk effect on modes and ownership")?;
    let rc = run::status(run::cmd(repo.join("scripts/diff-chunk-metadata.sh")).args([toy_ref.as_str(), &format!("{work}/proof"), "build"]));
    run::line("")?;
    run::line(&format!("artifacts kept in {work} (rm -rf to reclaim the space)"))?;
    if rc == 0 {
        Ok(())
    } else {
        Err(run::Exit(rc))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mnt_is_var_mnt_in_the_image() {
        assert_eq!(target("/mnt/podman/storage"), "/var/mnt/podman/storage");
        assert_eq!(target("/var/lib/containers"), "/var/lib/containers");
        assert_eq!(target("/mnt"), "/mnt");
    }

    #[test]
    fn the_end_of_a_log() {
        assert_eq!(end_of("a\nb\nc\n", 2).collect::<Vec<_>>(), ["b", "c"]);
        assert_eq!(end_of("a\nb", 5).collect::<Vec<_>>(), ["a", "b"]);
        assert_eq!(end_of("", 5).count(), 0);
    }

    #[test]
    fn layers_are_counted_from_what_skopeo_printed() {
        assert_eq!(serde_json::from_str::<Inspected>(r#"{"Name":"x","Layers":["a","b"]}"#).unwrap().layers.len(), 2);
        assert!(serde_json::from_str::<Inspected>("{}").is_err());
        assert!(serde_json::from_str::<Inspected>("").is_err());
    }
}
