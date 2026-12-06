// Ported from tests/iso-kickstart.bats.
// The installer must ask before it erases a disk.
//
// The ISOs published on 2026-08-10 did not. Booted, they went straight to
// partitioning with no disk picker and no prompt, because bootc-image-builder
// writes a fully automated kickstart whenever nothing supplies one of its own.
// Read out of pulsar-latest-x86_64.iso, the shipped osbuild.ks and its included
// osbuild-base.ks contained:
//
//   clearpart --all
//   autopart --nohome --type=btrfs
//   reboot --eject
//
// clearpart --all with no --drives= is every attached disk. installer.unattended
// does NOT control this: for a bootc container payload, osbuild/images branches
// only on whether kickstart CONTENTS were supplied. So the only thing standing
// between this repo and that ISO is iso-config.toml existing and reaching bib,
// which is what these tests hold down.
//
// The harness is stubs on PATH: no podman, no skopeo, no registry, no ISO.
// Since 2026-10-04 the weekly builds Pulsar's own live installer instead
// (iso-installer); Anaconda stays behind --kind anaconda as the fallback, and
// these tests pin that path, so falling back cannot bring the erasing ISO
// back with it. build-iso.sh is the entry that runs this checkout's build of
// the release programs, named by PULSAR_RUST_BIN.

#[path = "common/slice6.rs"]
mod slice6;
use slice6::*;
use std::path::{Path, PathBuf};
use std::process::Command;

const DIGEST: &str = "sha256:1111111111111111111111111111111111111111111111111111111111111111";

struct Env {
    t: TmpDir,
    rust_bin: String,
    iso: PathBuf,
    work: PathBuf,
    argv: PathBuf,
    path: String,
}

fn setup() -> Option<Env> {
    let rust_bin = match var("PULSAR_RUST_BIN") {
        Some(b) if is_exec(&Path::new(&b).join("build-iso")) => b,
        _ => {
            skip("needs the release programs: PULSAR_RUST_BIN=$(scripts/release-programs)");
            return None;
        }
    };
    let t = TmpDir::new();
    let r = repo();
    let bin = t.join("bin");
    let tools = t.join("tools");
    let work = t.join("work");
    std::fs::create_dir_all(&work).expect("work");
    links(&tools, HARMLESS);
    let e = Env {
        iso: r.join("scripts/build-iso.sh"),
        argv: t.join("podman-run.argv"),
        path: format!("{}:{}", bin.display(), tools.display()),
        work,
        rust_bin,
        t,
    };
    stub_tools(&e, &bin);
    Some(e)
}

fn is_exec(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0).unwrap_or(false)
}

// Everything build-iso.sh probes for, stubbed as a set. jq and sha256sum
// are not stubbed: the script parses real JSON and checksums a real file.
fn stub_tools(e: &Env, bin: &Path) {
    // `id -u` must answer 0 or the script refuses before doing anything
    write_exec(&bin.join("id"), "#!/usr/bin/env bash\n[ \"$1\" = -u ] && { echo 0; exit 0; }\nexec /usr/bin/id \"$@\"\n");
    // podman answers the graphroot probe, swallows the pull, and records the
    // argv of the bib run, and leaves an ISO behind
    write_exec(
        &bin.join("podman"),
        &format!(
            "#!/usr/bin/env bash\ncase \"$1\" in\n  info) echo /var/lib/containers/storage ;;\n  pull) exit 0 ;;\n  run)\n    printf '%s\\n' \"$@\" > \"{argv}\"\n    mkdir -p \"{work}/iso\"\n    : > \"{work}/iso/install.iso\"\n    ;;\nesac\nexit 0\n",
            argv = e.argv.display(),
            work = e.work.display()
        ),
    );
    // the version label matters: build-iso.sh refuses an image without one
    write_exec(
        &bin.join("skopeo"),
        &format!(
            "#!/usr/bin/env bash\ncat <<JSON\n{{\"Digest\": \"{DIGEST}\",\n \"Labels\": {{\"org.opencontainers.image.version\": \"44.20260817.0\"}}}}\nJSON\n"
        ),
    );
    // --keyless: cosign only has to exist
    write_exec(&bin.join("cosign"), "#!/usr/bin/env bash\nexit 0\n");
    // curl is only probed for on the --keyless path (it reaches the signer
    // otherwise): a stand-in that reaches nothing
    write_exec(&bin.join("curl"), "#!/usr/bin/env bash\necho \"curl stand-in: $*\" >&2\nexit 1\n");
}

fn cmd(e: &Env, prog: &Path) -> Command {
    let mut c = clean(prog, &e.path, e.t.path());
    c.env("PULSAR_RUST_BIN", &e.rust_bin);
    c
}

fn build_iso(e: &Env, extra: &[&str]) -> Out {
    let mut c = cmd(e, &e.iso);
    c.args(["--kind", "anaconda", "--variant", "vanilla", "--image", "ghcr.io/arclight-digital/pulsar", "--work"])
        .arg(&e.work)
        .arg("--keyless")
        .args(extra);
    run(&mut c)
}

fn build(e: &Env) {
    let o = build_iso(e, &[]);
    assert_eq!(o.status, 0, "{}", o.output);
}

#[test]
fn the_bib_run_mounts_iso_config_toml_and_passes_it_as_config() {
    let Some(e) = setup() else { return };
    build(&e);
    let argv = read(&e.argv);
    // both halves: the flag without the mount is a bib error, and the mount
    // without the flag is the unattended kickstart again
    assert!(has_line(&argv, "--config"), "{argv}");
    assert!(has_line(&argv, "/config.toml"), "{argv}");
    // the rendered copy, not the repo file
    assert!(argv.contains(&format!("{}/iso-config.toml:/config.toml:ro", e.work.display())), "{argv}");
    // the mount target's extension is load-bearing: bib picks its decoder from it
    assert!(argv.contains(":/config.toml:"), "{argv}");
    // --rootfs satisfies bib's "no default root filesystem type" check
    assert!(has_line(&argv, "--rootfs"), "{argv}");
}

/// Whether a line of the text is the directive, alone or with arguments
fn bare_directive(text: &str, d: &str) -> bool {
    text.lines().any(|l| {
        let l = l.trim_start_matches(|c: char| c.is_ascii_whitespace());
        l.strip_prefix(d).map(|r| r.is_empty() || r.starts_with(|c: char| c.is_ascii_whitespace())).unwrap_or(false)
    })
}

#[test]
fn the_supplied_kickstart_carries_no_clearpart_autopart_or_reboot() {
    let config = read(&repo().join("iso-config.toml"));
    for d in ["clearpart", "autopart", "reboot", "rootpw"] {
        assert!(
            !bare_directive(&config, d),
            "iso-config.toml supplies a bare '{d}' directive; that is the behaviour this file exists to remove"
        );
    }
    // and the converse, so an empty or truncated file cannot pass
    assert!(config.lines().any(|l| l.trim_start_matches(|c: char| c.is_ascii_whitespace()).starts_with("network --device=link")));
    assert!(config.lines().any(|l| l.starts_with("volume_id = ")));
}

#[test]
fn a_missing_iso_config_toml_stops_the_build_before_it_starts_one() {
    let Some(e) = setup() else { return };
    // build-iso.sh derives REPO from its own location, so a copy under a bare
    // directory is a repo with no config in it
    let fake = e.t.join("fakerepo");
    std::fs::create_dir_all(fake.join("scripts")).expect("fake");
    let copy = fake.join("scripts/build-iso.sh");
    std::fs::copy(&e.iso, &copy).expect("copy");
    let mut c = cmd(&e, &copy);
    c.args(["--kind", "anaconda", "--variant", "vanilla", "--image", "ghcr.io/arclight-digital/pulsar", "--work"])
        .arg(&e.work)
        .arg("--keyless");
    let o = run(&mut c);
    assert_eq!(o.status, 2, "{}", o.output);
    assert!(o.has("erases every attached disk"), "{}", o.output);
    // the guard has to fire before bib runs
    assert!(!e.argv.is_file());
}

// The installed system has to FOLLOW the image: iso-config.toml carries a
// second %post that points it back at a tag, with a placeholder only
// build-iso.sh fills.

#[test]
fn regression_the_kickstart_bib_reads_points_installs_at_the_tag_not_the_digest() {
    let Some(e) = setup() else { return };
    build(&e);
    let rendered = read(&e.work.join("iso-config.toml"));
    assert!(has_line(
        &rendered,
        "bootc switch --mutate-in-place --transport registry ghcr.io/arclight-digital/pulsar:latest"
    ));
    assert!(!rendered.contains("@PULSAR_TRACK_IMGREF@"));
    // only the command lines: the prose above them quotes the old digest origin
    assert!(!rendered.lines().any(|l| l.starts_with("bootc switch ") && l.contains("@sha256")));
}

#[test]
fn the_tracking_post_is_after_bib_s_switch_and_fails_the_install_loudly() {
    assert!(file_has_line(&repo().join("iso-config.toml"), "%post --erroronfail"));
}

#[test]
fn track_changes_what_installs_follow_not_what_the_iso_installs() {
    let Some(e) = setup() else { return };
    let o = build_iso(&e, &["--track", "testing"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(file_has_line(
        &e.work.join("iso-config.toml"),
        "bootc switch --mutate-in-place --transport registry ghcr.io/arclight-digital/pulsar:testing"
    ));
    assert!(file_has_line(&e.argv, &format!("ghcr.io/arclight-digital/pulsar@{DIGEST}")));
}

#[test]
fn track_refuses_a_reference_which_would_pin_installs_all_over_again() {
    let Some(e) = setup() else { return };
    let o = build_iso(&e, &["--track", &format!("latest@{DIGEST}")]);
    assert_eq!(o.status, 2, "{}", o.output);
    assert!(o.has("bare tag"), "{}", o.output);
    assert!(!e.argv.exists());
}

#[test]
fn the_sidecar_records_the_ref_installs_will_follow() {
    let Some(e) = setup() else { return };
    build(&e);
    let mut found: Vec<PathBuf> = Vec::new();
    fn walk(d: &Path, out: &mut Vec<PathBuf>) {
        for x in std::fs::read_dir(d).into_iter().flatten().flatten() {
            let p = x.path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().map(|x| x == "json").unwrap_or(false) {
                out.push(p);
            }
        }
    }
    walk(&e.work.join("iso"), &mut found);
    let sidecar = found.first().expect("a sidecar");
    let jq = |key: &str| run(cmd(&e, Path::new("jq")).args(["-r", key]).arg(sidecar)).output;
    assert_eq!(jq(".tracks"), "ghcr.io/arclight-digital/pulsar:latest");
    assert_eq!(jq(".digest"), DIGEST);
}
