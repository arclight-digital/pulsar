//! assemble with stand-ins for skopeo, git and podman: the Containerfile it
//! writes and the list of files it removes, byte for byte, and what it
//! prints and hands boot-check. Nothing is built or booted.

mod common;
use common::T;

const REV: &str = "1234567890abcdef1234567890abcdef12345678";
const DIGEST: &str = "sha256:111111111111aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

const CF: &str = "ARG FEDORA_VERSION=45
ARG BASE=base
FROM quay.io/x/rust:1 AS rust
RUN cargo build && install -D t /out/usr/libexec/pulsar/t
FROM scratch AS userland
COPY --from=rust /out/ /
FROM quay.io/x/base:${FEDORA_VERSION} AS base
ARG GAMESCALE_VERSION=v1
RUN echo base step, changed
RUN echo other base step
# pulsar: the base ends here.
FROM ${BASE}
COPY --from=userland / /
COPY system_files/ /
RUN echo lower
";

const GIT: &str = r#"#!/bin/sh
echo "git $*" >> "$T/git-calls"
shift 2
case "$1" in
  cat-file) exit 0 ;;
  show) cat "$T/old-cf" ;;
  ls-tree) printf 'scripts/x\nsystem_files/usr/lib/a.conf\nsystem_files/etc/b.conf\n' ;;
  rev-parse) echo abc1234 ;;
  diff) echo Containerfile ;;
  *) echo "unexpected: git $*" >&2; exit 1 ;;
esac
"#;

const SKOPEO: &str = r#"#!/bin/sh
echo "skopeo $*" >> "$T/skopeo-calls"
case "$3" in
  docker://ghcr.io/arclight-digital/pulsar:latest)
    if [ -n "${BASE_JSON:-}" ]; then base=', "digital.arclight.pulsar.base-image": '"$BASE_JSON"
    elif [ -n "${PULSAR_BASE:-}" ]; then base=', "digital.arclight.pulsar.base-image": "'"$PULSAR_BASE"'"'; else base=; fi
    echo '{"Digest": "'"$DIGEST"'", "Labels": {"org.opencontainers.image.revision": "'"$REV"'"'"$base"'}}' ;;
  *) exit "${BASE_RC:-0}" ;;
esac
"#;

const PODMAN: &str = r#"#!/bin/sh
echo "podman $*" >> "$T/podman-calls"
case "$1" in
  build)
    # the boot-probes stage; boot-check's probe layer; the image
    [ "$3" = --target ] && exit "${PROBES_RC:-0}"
    [ "$2" = -q ] && { cp -R "$5" "$T/layer"; exit 0; }
    cp "$3" "$T/assembled"; cp "$6/.assemble-remove" "$T/removed"; exit "${BUILD_RC:-0}" ;;
  create) echo cid1 ;;
  cp) printf 'x\n' > "$3/zz-last"; printf 'x\n' > "$3/a-probe"; chmod 755 "$3/zz-last" "$3/a-probe" ;;
  run) echo 45.20261203.0 ;;
esac
exit 0
"#;

fn setup(name: &str) -> T {
    let t = T::new(name);
    t.stub("git", GIT);
    t.stub("skopeo", SKOPEO);
    t.stub("podman", PODMAN);
    t.link("cp");
    t.write("repo/Containerfile", CF);
    t.write("old-cf", &CF.replace("base step, changed", "base step"));
    t
}

fn run(t: &T, args: &[&str], extra: &[(&str, &str)]) -> (i32, String, String) {
    let repo = t.s("repo");
    let tt = t.s("");
    let mut env = vec![("T", tt.as_str()), ("REV", REV), ("DIGEST", DIGEST)];
    env.extend_from_slice(extra);
    let mut a = vec!["assemble", "--repo", repo.as_str()];
    a.extend_from_slice(args);
    t.run(&a, ".", &env)
}

const ASSEMBLED: &str = "ARG FEDORA_VERSION=45
ARG BASE=base
ARG FEDORA_VERSION=45
ARG BASE=base
FROM quay.io/x/rust:1 AS rust
RUN cargo build && install -D t /out/usr/libexec/pulsar/t
FROM scratch AS userland
COPY --from=rust /out/ /
FROM ghcr.io/arclight-digital/pulsar@sha256:111111111111aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa
ARG FEDORA_VERSION=45
ARG BASE=base
ARG GAMESCALE_VERSION=v1
# a base step this commit changed
RUN echo base step, changed
# what the published image's own commit installed, gone
RUN --mount=type=bind,source=.assemble-remove,target=/run/assemble-remove xargs -r -d '\\n' rm -f -- < /run/assemble-remove
# pulsar: the base ends here.
COPY --from=userland / /
COPY system_files/ /
RUN echo lower

";

#[test]
fn the_lower_half_on_the_published_image_less_its_files() {
    let t = setup("as-nb");
    let (rc, out, err) = run(&t, &["--no-boot"], &[]);
    assert_eq!(rc, 0, "{out}{err}");
    assert_eq!(
        out,
        "==> assembling abc1234 on ghcr.io/arclight-digital/pulsar@sha256:111111111111 (built from 1234567890ab), 2 published files removed; changed base steps first: [9]\n"
    );
    assert_eq!(t.read("assembled"), ASSEMBLED);
    assert_eq!(t.read("removed"), "/etc/b.conf\n/usr/lib/a.conf\n");
    let repo = t.s("repo");
    let pc = t.read("podman-calls");
    let tag = pc.lines().next().unwrap().split(" -t ").nth(1).unwrap().split(' ').next().unwrap().to_string();
    assert!(tag.starts_with("localhost/pulsar-assembled:"), "{tag}");
    assert_eq!(pc, format!("podman build --file {repo}/.assemble.Containerfile -t {tag} {repo}\npodman rmi -f {tag}\n"));
    // its own files are gone
    assert!(!t.p("repo/.assemble.Containerfile").exists() && !t.p("repo/.assemble-remove").exists());
    assert_eq!(t.read("skopeo-calls"), "skopeo inspect --no-tags docker://ghcr.io/arclight-digital/pulsar:latest\n");
}

#[test]
fn the_published_images_base_when_it_names_one() {
    let t = setup("as-base");
    let base = "ghcr.io/arclight-digital/pulsar-base@sha256:2222222222222222222222222222222222222222222222222222222222222222";
    let (rc, out, err) = run(&t, &["--no-boot", "--tag", "localhost/mine:1", "--keep-image"], &[("PULSAR_BASE", base)]);
    assert_eq!(rc, 0, "{out}{err}");
    assert_eq!(
        out,
        "==> assembling abc1234 on ghcr.io/arclight-digital/pulsar-base@sha256:2222222222222222 (the published image's base); changed base steps first: [9]\n"
    );
    let assembled = t.read("assembled");
    assert!(assembled.contains(&format!("\nFROM {base}\n")), "{assembled}");
    assert!(!assembled.contains("assemble-remove"), "{assembled}");
    assert!(!t.read("podman-calls").contains("rmi"), "--keep-image keeps it");
    // a base it can't read: the published image instead
    let t = setup("as-base-gone");
    let (rc, out, _) = run(&t, &["--no-boot"], &[("PULSAR_BASE", base), ("BASE_RC", "1")]);
    assert_eq!(rc, 0);
    assert!(out.starts_with(&format!(
        "==> {base} can't be read from here (private, or gone); assembling on the published image instead\n==> assembling abc1234 on ghcr.io/arclight-digital/pulsar@sha256:111111111111 (built from"
    )), "{out}");
}

#[test]
fn an_empty_base_label_is_no_base_and_one_that_is_no_text_is_an_error() {
    // a label that is no text can't be read: nothing is assembled on a guess
    for (i, (v, why)) in [("0", "invalid type: integer `0`, expected a string"), ("false", "invalid type: boolean `false`, expected a string")].iter().enumerate() {
        let t = setup(&format!("as-bad{i}"));
        let (rc, out, err) = run(&t, &["--no-boot"], &[("BASE_JSON", v)]);
        assert_eq!((rc, out.as_str()), (1, ""), "{v}: {err}");
        assert!(err.starts_with(&format!("assemble: what skopeo inspect printed can't be used: {why} at line 1 column ")), "{v}: {err}");
        assert_eq!(err.lines().count(), 1, "{err}");
        assert!(!t.p("podman-calls").exists(), "{v}");
    }
    // null and "" are the published image, as an absent label is, and
    // nothing else is asked of skopeo
    for (i, v) in ["null", "\"\""].iter().enumerate() {
        let t = setup(&format!("as-null{i}"));
        let (rc, out, err) = run(&t, &["--no-boot"], &[("BASE_JSON", v)]);
        assert_eq!(rc, 0, "{v}: {out}{err}");
        assert_eq!(
            out,
            "==> assembling abc1234 on ghcr.io/arclight-digital/pulsar@sha256:111111111111 (built from 1234567890ab), 2 published files removed; changed base steps first: [9]\n",
            "{v}"
        );
        assert_eq!(t.read("assembled"), ASSEMBLED, "{v}");
        assert_eq!(t.read("skopeo-calls"), "skopeo inspect --no-tags docker://ghcr.io/arclight-digital/pulsar:latest\n", "{v}");
    }
}

#[test]
fn a_containerfile_with_no_marker_or_an_answer_with_no_digest_is_an_error() {
    let t = setup("as-no-marker");
    t.write("repo/Containerfile", &CF.replace("# pulsar: the base ends here.\n", ""));
    let (rc, out, err) = run(&t, &["--no-boot"], &[]);
    assert_eq!((rc, out.as_str()), (1, ""), "{err}");
    assert_eq!(err, "assemble: the Containerfile has no \"# pulsar: the base ends here.\" line\n");
    assert!(!t.p("podman-calls").exists());
    // skopeo's answer without the fields read
    let t = setup("as-no-digest");
    t.stub("skopeo", "#!/bin/sh\necho '{\"Labels\": {\"org.opencontainers.image.revision\": \"abc\"}}'\n");
    let (rc, out, err) = run(&t, &["--no-boot"], &[]);
    assert_eq!((rc, out.as_str()), (1, ""), "{err}");
    assert!(err.starts_with("assemble: what skopeo inspect printed can't be used: missing field `Digest`"), "{err}");
    let t = setup("as-no-rev");
    t.stub("skopeo", "#!/bin/sh\necho '{\"Digest\": \"sha256:1\", \"Labels\": {}}'\n");
    let (rc, _, err) = run(&t, &["--no-boot"], &[]);
    assert_eq!(rc, 1);
    assert!(err.starts_with("assemble: what skopeo inspect printed can't be used: missing field `org.opencontainers.image.revision`"), "{err}");
    assert!(!t.p("podman-calls").exists());
}

#[test]
fn a_failed_build_says_so() {
    let t = setup("as-fail");
    let (rc, out, _) = run(&t, &[], &[("BUILD_RC", "1")]);
    assert_eq!(rc, 1);
    assert!(out.ends_with("\n==> assembly FAILED\n"), "{out}");
}

#[test]
fn the_built_image_goes_to_boot_check_with_its_version() {
    let t = setup("as-boot");
    t.write("repo/tests/boot-probes/a.sh", "#!/bin/sh\n");
    let (rc, out, err) = run(&t, &["--infra", "/nonexistent-infra"], &[]);
    // boot-check itself stops at the missing infra checkout
    assert_eq!(rc, 1, "{out}{err}");
    assert!(err.ends_with("boot-check: no run-gate.sh under /nonexistent-infra/services/builder; pass the infra checkout with --infra\n"), "{err}");
    let pc = t.read("podman-calls");
    assert!(pc.contains(" sh -c . /usr/lib/os-release; echo $VERSION\n"), "{pc}");
}

#[test]
fn the_boot_probes_stage_is_what_boot_check_runs() {
    let t = setup("as-probes");
    let cf = CF.replace("FROM quay.io/x/base:", "FROM scratch AS boot-probes\nCOPY --from=rust /tools/boot-probes/ /\nFROM quay.io/x/base:");
    t.write("repo/Containerfile", &cf);
    t.write("old-cf", &cf);
    // a probe script the stage replaced is not what runs
    t.write("repo/tests/boot-probes/old.sh", "#!/bin/sh\n");
    t.write("infra/services/builder/run-gate.sh", "echo gate\n");
    t.write("infra/services/builder/gate-check.sh", "check\n");
    let infra = t.s("infra");
    let (rc, out, err) = run(&t, &["--infra", &infra], &[]);
    // boot-check stops at fetching the cloud image (no curl here)
    assert_eq!(rc, 1, "{out}{err}");
    let repo = t.s("repo");
    let pc = t.read("podman-calls");
    let ptag = pc.split(" --target boot-probes -t ").nth(1).unwrap().split(' ').next().unwrap().to_string();
    assert!(ptag.starts_with("localhost/pulsar-assemble-probes:"), "{ptag}");
    assert!(
        pc.contains(&format!(
            "podman build -q --target boot-probes -t {ptag} --file {repo}/.assemble.Containerfile {repo}\npodman create {ptag} true\npodman cp cid1:/. {repo}/.assemble-probes/\npodman rm -f cid1\npodman rmi -f {ptag}\n"
        )),
        "{pc}"
    );
    // the stage's files went into boot-check's probe layer, and only they
    assert!(out.contains(": a-probe, zz-last\n"), "{out}");
    assert!(t.p("layer/probes/zz-last").exists() && !t.p("layer/probes/old.sh").exists());
    // its copy goes with the rest of assemble's files
    assert!(!t.p("repo/.assemble-probes").exists());
}

#[test]
fn a_boot_probes_stage_that_fails_to_build_fails() {
    let t = setup("as-probes-fail");
    let cf = CF.replace("FROM quay.io/x/base:", "FROM scratch AS boot-probes\nCOPY --from=rust /tools/boot-probes/ /\nFROM quay.io/x/base:");
    t.write("repo/Containerfile", &cf);
    t.write("old-cf", &cf);
    let (rc, out, err) = run(&t, &["--infra", "/nonexistent-infra"], &[("PROBES_RC", "1")]);
    assert_eq!((rc, err.as_str()), (1, "assemble: the boot-probes stage did not build\n"), "{out}");
    let pc = t.read("podman-calls");
    assert!(!pc.contains("podman create"), "{pc}");
    assert!(pc.lines().last().unwrap().starts_with("podman rmi -f localhost/pulsar-assembled:"), "{pc}");
}

#[test]
fn an_empty_tag_or_infra_is_none() {
    // `a.tag or ...` and `if a.infra`: empty is the default
    let t = setup("as-empty");
    let (rc, out, err) = run(&t, &["--tag", "", "--infra", ""], &[]);
    assert_eq!(rc, 1, "{out}{err}");
    let pc = t.read("podman-calls");
    assert!(pc.contains(" -t localhost/pulsar-assembled:"), "{pc}");
    // boot-check got no --infra, so it looked beside the checkout it runs from
    assert!(err.contains("/infra/services/builder; pass the infra checkout with --infra"), "{err}");
}
