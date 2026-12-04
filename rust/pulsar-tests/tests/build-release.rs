//! tests/build-release.bats, in Rust: the release order, every variant that
//! ships is built, checked and pushed under its version before any floating
//! tag moves.
//!
//! build.sh used to move vanilla's :latest before nvidia had even started
//! building, so a night whose nvidia half failed left every vanilla machine a
//! build ahead of every nvidia one, with nothing saying so. It now pushes
//! version tags only, and promotes at the end. And vanilla's checks and upload
//! run while nvidia builds, instead of before it.
//!
//! Since 2026-11-11 an nvidia failure holds back nvidia ALONE, out loud: exit
//! 4, the reason in nvidia-held, vanilla promoted, nvidia's tags where they
//! were. A kernel the driver cannot build on used to hold every machine back.
//!
//! The harness is build.sh from a copy of the tree, with podman and skopeo as
//! stubs that write down what they were asked to do. The rechunk stub writes a
//! real OCI layout carrying the version in os-release, so the content check
//! runs for real rather than being stubbed past.

#[path = "common/release.rs"]
mod release;
use release::*;

const VERSION: &str = "44.20260927.0";

const PODMAN: &str = r#"#!/usr/bin/env bash
case "$1" in
  info)
    case "$*" in
      *GraphRoot*) echo "${STORE}" ;;
      *RunRoot*)   echo "${STORE}/run" ;;
      *Driver*)    echo overlay ;;
    esac ;;
  build)
    file=; for a in "$@"; do case "${prev}" in --file) file="${a}" ;; esac; prev="${a}"; done
    case "${file}" in
      *nvidia) echo "build nvidia start" >> "${EVENTS}"
               sleep 1
               [ "${FAIL_NVIDIA_BUILD}" = no ] || { echo "build nvidia FAILED" >> "${EVENTS}"; exit 1; }
               echo "build nvidia done" >> "${EVENTS}" ;;
      *)       echo "build vanilla" >> "${EVENTS}" ;;
    esac ;;
  image)
    case "$2" in exists) exit 0 ;; inspect) echo "sha256:base" ;; esac ;;
  run)
    out=; ver=
    for a in "$@"; do
      case "${a}" in
        oci:*) out="${a#oci:}"; out="${out%:build}" ;;
        org.opencontainers.image.version=*) ver="${a#*=}" ;;
      esac
    done
    echo "rechunk ${out##*/}" >> "${EVENTS}"
    d="$(mktemp -d)"; mkdir -p "${d}/usr/lib"
    printf 'NAME="Pulsar"\nVERSION="%s"\n' "${ver}" > "${d}/usr/lib/os-release"
    tar -C "${d}" -cf "${out}/blobs/sha256/layer" usr ;;
  images) ;;
esac
exit 0
"#;

const SKOPEO: &str = r#"#!/usr/bin/env bash
case "$1" in
  inspect)
    case "$*" in
      # a layout's manifest: one text per slot, so its digest is predictable
      *--raw*oci:*) l="${*##*oci:}"; l="${l%:build}"; printf 'manifest-%s\n' "${l##*/}" ;;
      *--raw*) echo "manifest unknown"; exit 1 ;;   # the version tag is free
      *oci:*)  echo '{"Layers":["a"]}' ;;
    esac ;;
  copy)
    df=; dst=; src=
    while [ $# -gt 0 ]; do
      case "$1" in --digestfile) df="$2"; shift ;; docker://*) dst="${1#docker://}" ;; oci:*) src="${1#oci:}" ;; esac
      shift
    done
    tag="${dst##*:}"
    case "${dst}" in *pulsar:"${VERSION_UNDER_TEST}")
      # Vanilla's upload. Does it overlap the nvidia build? Wait a little for
      # the build to have started; a serial flow never starts it first.
      for _ in $(seq 1 40); do grep -q 'build nvidia start' "${EVENTS}" && break; sleep 0.1; done
      grep -q 'build nvidia start' "${EVENTS}" || echo "vanilla push without overlap" >> "${EVENTS}"
      [ "${FAIL_VANILLA_PUSH}" = no ] || { echo "copy ${dst} FAILED" >> "${EVENTS}"; exit 1; } ;;
      *pulsar-nvidia:"${VERSION_UNDER_TEST}")
      [ "${FAIL_NVIDIA_PUSH}" = no ] || { echo "copy ${dst} FAILED" >> "${EVENTS}"; exit 1; } ;;
    esac
    echo "copy ${dst}" >> "${EVENTS}"
    # what a registry reports: the digest of the manifest it was given
    src="${src%:build}"
    echo "sha256:$(printf 'manifest-%s\n' "${src##*/}" | sha256sum | cut -d' ' -f1)" > "${df}" ;;
esac
exit 0
"#;

struct S {
    t: T,
    build_sh: String,
    events: String,
    work: String,
    token: String,
}

fn setup() -> Option<S> {
    if !need_release() {
        return None;
    }
    let mut t = T::new(&["tar", "jq"]);
    // a Fedora 44 version series, so the release is stated here
    t.setenv("FEDORA_VERSION", "44");
    let tree = t.p("tree");
    std::fs::create_dir_all(format!("{tree}/scripts")).unwrap();
    std::fs::copy(rp("scripts/build.sh"), format!("{tree}/scripts/build.sh")).unwrap();
    write(&format!("{tree}/Containerfile"), "");
    write(&format!("{tree}/Containerfile.nvidia"), "");
    let events = t.p("events");
    write(&events, "");
    t.setenv("EVENTS", &events);
    write_exec(
        std::path::Path::new(&format!("{tree}/scripts/diff-chunk-metadata.sh")),
        &format!("#!/usr/bin/env bash\necho \"diff ${{3##*/}}\" >> \"{events}\"\n"),
    );
    let store = t.p("store");
    std::fs::create_dir_all(&store).unwrap();
    t.setenv("STORE", &store);
    let work = t.p("work");
    t.setenv("WORKDIR", &work);
    let token = t.p("token");
    write(&token, "t\n");
    t.setenv("TOKEN", &token);
    for k in ["FAIL_NVIDIA_BUILD", "FAIL_VANILLA_PUSH", "FAIL_NVIDIA_PUSH"] {
        t.setenv(k, "no");
    }
    t.setenv("VERSION_UNDER_TEST", VERSION);
    t.stub("mokutil", "#!/usr/bin/env bash\nexit 1\n");
    t.stub("podman", PODMAN);
    t.stub("skopeo", SKOPEO);
    Some(S { t, build_sh: format!("{tree}/scripts/build.sh"), events, work, token })
}

impl S {
    fn build(&self, env: &[(&str, &str)], extra: &[&str]) -> Out {
        let mut a = vec![
            "--variant",
            "all",
            "--version",
            VERSION,
            "--push",
            "--no-wallpapers",
            "--image",
            "ghcr.io/arclight-digital/pulsar",
            "--image-nvidia",
            "ghcr.io/arclight-digital/pulsar-nvidia",
            "--signer-url",
            "http://10.0.0.5:8443",
            "--signer-token-file",
            &self.token,
            "--work",
            &self.work,
        ];
        a.extend_from_slice(extra);
        let mut e = vec![("PULSAR_MIN_FREE_GB", "0")];
        e.extend_from_slice(env);
        self.t.run_env(&self.build_sh, &a, &e, true)
    }

    fn promote_only(&self, extra: &[&str]) -> Out {
        let mut a = vec![
            "--promote-only",
            "--variant",
            "all",
            "--image",
            "ghcr.io/arclight-digital/pulsar",
            "--image-nvidia",
            "ghcr.io/arclight-digital/pulsar-nvidia",
            "--work",
            &self.work,
        ];
        a.extend_from_slice(extra);
        self.t.run_env(&self.build_sh, &a, &[("PULSAR_MIN_FREE_GB", "0")], true)
    }

    fn events(&self) -> String {
        read(&self.events)
    }

    /// grep -n -m1 -F: the first line holding it
    fn line_of(&self, s: &str) -> usize {
        self.events().lines().position(|l| l.contains(s)).map(|i| i + 1).unwrap_or_else(|| panic!("no {s} in\n{}", self.events()))
    }

    fn has_line(&self, s: &str) -> bool {
        self.events().lines().any(|l| l == s)
    }

    /// no event matching: each alternative a predicate on the line
    fn no_event(&self, what: &str, m: impl Fn(&str) -> bool) {
        let ev = self.events();
        assert!(!ev.lines().any(m), "unexpected event matching: {what}\n{ev}");
    }

    fn gated_build(&self) {
        let o = self.build(&[], &["--no-floating-tags"]);
        assert_eq!(o.status, 0, "{}\n{}", self.events(), o.stderr);
        write(&self.events, "");
    }
}

/// copy .*:(latest|44)$
fn floating(l: &str) -> bool {
    l.starts_with("copy ") && (l.ends_with(":latest") || l.ends_with(":44"))
}

#[test]
fn both_version_tags_are_pushed_before_either_floating_tag_moves() {
    let Some(s) = setup() else { return };
    let o = s.build(&[], &[]);
    assert_eq!(o.status, 0, "{}\n{}", s.events(), o.stderr);
    let v = s.line_of(&format!("copy ghcr.io/arclight-digital/pulsar:{VERSION}"));
    let n = s.line_of(&format!("copy ghcr.io/arclight-digital/pulsar-nvidia:{VERSION}"));
    let first_float = s.events().lines().position(floating).map(|i| i + 1).expect("no floating tag moved");
    assert!(first_float > v && first_float > n, "{}", s.events());
    for l in [
        "copy ghcr.io/arclight-digital/pulsar:latest",
        "copy ghcr.io/arclight-digital/pulsar-nvidia:latest",
        "copy ghcr.io/arclight-digital/pulsar:44",
        "copy ghcr.io/arclight-digital/pulsar-nvidia:44",
    ] {
        assert!(s.has_line(l), "{l}\n{}", s.events());
    }
}

/// What a held-back nvidia night leaves: exit 4, the reason, no nvidia digest,
/// vanilla pushed and promoted, nvidia's floating tags untouched.
fn assert_nvidia_held(s: &S, o: &Out) {
    assert_eq!(o.status, 4, "{}\n{}", s.events(), o.stderr);
    assert!(!read(&format!("{}/nvidia-held", s.work)).is_empty());
    assert!(!exists(&format!("{}/digest-nvidia", s.work)));
    assert!(o.has("nvidia: held back: "), "{}", o.output);
    for l in [
        format!("copy ghcr.io/arclight-digital/pulsar:{VERSION}"),
        "copy ghcr.io/arclight-digital/pulsar:latest".into(),
        "copy ghcr.io/arclight-digital/pulsar:44".into(),
    ] {
        assert!(s.has_line(&l), "{l}\n{}", s.events());
    }
    s.no_event("copy ghcr.io/arclight-digital/pulsar-nvidia:(latest|44)$", |l| {
        l.starts_with("copy ghcr.io/arclight-digital/pulsar-nvidia:") && floating(l)
    });
}

fn held(s: &S) -> String {
    read(&format!("{}/nvidia-held", s.work))
}

#[test]
fn regression_an_nvidia_build_that_fails_holds_nvidia_back_alone_vanilla_ships() {
    // 2026-11-11: kernel 7.3.3 broke the nvidia build and held vanilla back too.
    let Some(s) = setup() else { return };
    let o = s.build(&[("FAIL_NVIDIA_BUILD", "yes")], &[]);
    assert_nvidia_held(&s, &o);
    assert!(held(&s).lines().any(|l| l == "the nvidia image did not build"), "{}", held(&s));
    // the failed build stopped where it failed: nothing nvidia after it ran
    s.no_event("build nvidia done|rechunk nvidia", |l| l.contains("build nvidia done") || l.contains("rechunk nvidia"));
    s.no_event("copy nvidia version", |l| l.contains(&format!("copy ghcr.io/arclight-digital/pulsar-nvidia:{VERSION}")));
}

#[test]
fn an_nvidia_push_that_fails_holds_nvidia_back_too_with_its_half_pushed_digest_gone() {
    let Some(s) = setup() else { return };
    let o = s.build(&[("FAIL_NVIDIA_PUSH", "yes")], &[]);
    assert_nvidia_held(&s, &o);
    assert!(held(&s).lines().any(|l| l == "the nvidia image failed its checks or its upload"), "{}", held(&s));
}

#[test]
fn an_earlier_run_s_nvidia_digest_and_hold_are_gone_before_anything_is_built() {
    let Some(s) = setup() else { return };
    std::fs::create_dir_all(&s.work).unwrap();
    write(&format!("{}/digest-nvidia", s.work), "sha256:yesterday\n");
    write(&format!("{}/nvidia-held", s.work), "an old reason\n");
    let o = s.build(&[("FAIL_NVIDIA_BUILD", "yes")], &[]);
    assert_nvidia_held(&s, &o);
    assert!(!held(&s).contains("an old reason"));
    write(&s.events, "");
    std::fs::remove_dir_all(&s.work).unwrap();
    std::fs::create_dir_all(&s.work).unwrap();
    write(&format!("{}/nvidia-held", s.work), "an old reason\n");
    let o = s.build(&[], &[]);
    assert_eq!(o.status, 0, "{}", o.stderr);
    assert!(!exists(&format!("{}/nvidia-held", s.work)));
}

#[test]
fn asked_for_nvidia_alone_its_failure_is_the_run_failing_not_a_hold() {
    let Some(s) = setup() else { return };
    let o = s.build(&[("FAIL_NVIDIA_BUILD", "yes")], &["--variant", "nvidia"]);
    assert_ne!(o.status, 0);
    assert_ne!(o.status, 4);
    assert!(!exists(&format!("{}/nvidia-held", s.work)));
    s.no_event("copy .*:(latest|44)$", floating);
}

#[test]
fn a_vanilla_push_that_fails_moves_no_floating_tag_either() {
    let Some(s) = setup() else { return };
    let o = s.build(&[("FAIL_VANILLA_PUSH", "yes")], &[]);
    assert_ne!(o.status, 0);
    assert!(o.err_has("vanilla failed its checks or its push"), "{}", o.stderr);
    s.no_event("copy .*:(latest|44)$", floating);
}

#[test]
fn vanilla_ships_while_nvidia_builds_and_is_done_before_the_nvidia_rechunk() {
    let Some(s) = setup() else { return };
    let o = s.build(&[], &[]);
    assert_eq!(o.status, 0, "{}", o.stderr);
    s.no_event("vanilla push without overlap", |l| l.contains("vanilla push without overlap"));
    assert!(s.line_of(&format!("copy ghcr.io/arclight-digital/pulsar:{VERSION}")) < s.line_of("rechunk nvidia"));
    // and the rechunks themselves never overlap anything: vanilla's precedes
    // the nvidia build it would otherwise share the store with
    assert!(s.line_of("rechunk vanilla") < s.line_of("build nvidia start"));
}

#[test]
fn vanilla_s_log_is_printed_whole_not_interleaved_with_nvidia_s() {
    let Some(s) = setup() else { return };
    let o = s.build(&[], &[]);
    assert_eq!(o.status, 0, "{}", o.stderr);
    assert!(o.has("vanilla checks and push, which ran alongside the nvidia build:"), "{}", o.output);
    assert!(o.has(&format!("chunked vanilla content confirmed: {VERSION}")), "{}", o.output);
}

#[test]
fn no_floating_tags_pushes_version_tags_and_moves_nothing() {
    let Some(s) = setup() else { return };
    let o = s.build(&[], &["--no-floating-tags"]);
    assert_eq!(o.status, 0, "{}", o.stderr);
    assert!(s.has_line(&format!("copy ghcr.io/arclight-digital/pulsar:{VERSION}")));
    assert!(s.has_line(&format!("copy ghcr.io/arclight-digital/pulsar-nvidia:{VERSION}")));
    s.no_event("copy .*:(latest|44)$", floating);
}

// --promote-only: the second half of a gated night. The first half pushed
// version tags and stopped; a VM booted them; this moves the floating tags
// onto exactly what was booted, and builds nothing.

#[test]
fn promote_only_moves_both_floating_tags_and_builds_nothing() {
    let Some(s) = setup() else { return };
    s.gated_build();
    let o = s.promote_only(&["--version", VERSION]);
    assert_eq!(o.status, 0, "{}", o.stderr);
    for t in ["latest", "44"] {
        assert!(s.has_line(&format!("copy ghcr.io/arclight-digital/pulsar:{t}")), "{}", s.events());
        assert!(s.has_line(&format!("copy ghcr.io/arclight-digital/pulsar-nvidia:{t}")), "{}", s.events());
    }
    s.no_event("^(build|rechunk)", |l| l.starts_with("build") || l.starts_with("rechunk"));
    s.no_event("copy .*:VERSION$", |l| l.starts_with("copy ") && l.ends_with(&format!(":{VERSION}")));
}

#[test]
fn promote_only_refuses_a_layout_that_is_not_the_version_it_was_asked_for() {
    let Some(s) = setup() else { return };
    s.gated_build();
    let o = s.promote_only(&["--version", "44.20260928.0"]);
    assert_ne!(o.status, 0);
    s.no_event("copy ", |l| l.contains("copy "));
}

#[test]
fn promote_only_refuses_a_layout_that_is_not_the_digest_that_was_gated() {
    let Some(s) = setup() else { return };
    s.gated_build();
    write(
        &format!("{}/digest-nvidia", s.work),
        "sha256:0000000000000000000000000000000000000000000000000000000000000000\n",
    );
    let o = s.promote_only(&["--version", VERSION]);
    assert_ne!(o.status, 0);
    assert!(o.err_has("what was pushed and gated"), "{}", o.stderr);
    // nothing at all: checking nvidia after promoting vanilla would be the
    // split release again
    s.no_event("copy ", |l| l.contains("copy "));
}

#[test]
fn promote_only_with_nothing_built_refuses() {
    let Some(s) = setup() else { return };
    let o = s.promote_only(&["--version", VERSION]);
    assert_ne!(o.status, 0);
    assert!(o.err_has("nothing was built here to promote"), "{}", o.stderr);
}

#[test]
fn promote_only_with_no_floating_tags_moves_nothing() {
    let Some(s) = setup() else { return };
    s.gated_build();
    let o = s.promote_only(&["--version", VERSION, "--no-floating-tags"]);
    assert_eq!(o.status, 0, "{}", o.stderr);
    s.no_event("copy ", |l| l.contains("copy "));
}

#[test]
fn promote_only_after_a_held_back_nvidia_promotes_vanilla_alone() {
    let Some(s) = setup() else { return };
    let o = s.build(&[("FAIL_NVIDIA_BUILD", "yes")], &["--no-floating-tags"]);
    assert_eq!(o.status, 4, "{}", o.stderr);
    write(&s.events, "");
    let o = s.promote_only(&["--version", VERSION]);
    assert_eq!(o.status, 0, "{}", o.stderr);
    assert!(s.has_line("copy ghcr.io/arclight-digital/pulsar:latest"), "{}", s.events());
    s.no_event("copy ghcr.io/arclight-digital/pulsar-nvidia:", |l| l.contains("copy ghcr.io/arclight-digital/pulsar-nvidia:"));
    assert!(o.has("promoting vanilla alone"), "{}", o.output);
}

#[test]
fn promote_only_requires_version() {
    let Some(s) = setup() else { return };
    let o = s.promote_only(&[]);
    assert_eq!(o.status, 2, "{}", o.stderr);
}

#[test]
fn the_release_programs_hold_the_cli_for_checks_bats_suite_and_it_loads_on_a_fedora_44_builder() {
    // check hands it to the suite as PULSAR_CLI (the bash CLI is gone); it
    // links only the C library
    if !need_release() {
        return;
    }
    let bin = rust_bin().unwrap();
    let f = format!("{bin}/pulsar");
    assert!(executable(&f), "no pulsar in {bin}");
    let b = std::fs::read(&f).unwrap();
    let has = |n: &[u8]| b.windows(n.len()).any(|w| w == n);
    assert!(!has(b"libssl.so"), "pulsar needs libssl");
    assert!(!has(b"libglib-2.0.so"), "pulsar needs GLib");
    let t = T::new(&[]);
    let o = t.run(&f, &["--version"]);
    assert!(o.status == 0 && o.output.starts_with("pulsar "), "{}", o.output);
}

#[test]
fn the_release_programs_art_and_theme_tools_load_on_a_fedora_44_builder_no_openssl_no_glib() {
    // build.sh runs render-wallpapers and render-theme-wallpapers on the
    // builder, a Fedora 44 VM, and publish.sh the latter. A plain build links
    // the theme engine's OpenSSL and GLib, the toolchain's Fedora 45
    // libssl.so.4 among them, which doesn't load there; release-programs links
    // the art and theme tools with LTO, which drops both.
    if !need_release() {
        return;
    }
    let bin = rust_bin().unwrap();
    for p in ["render-wallpapers", "render-ascii-logo", "shader-preview", "render-theme-wallpapers", "build-themes"] {
        let f = format!("{bin}/{p}");
        assert!(executable(&f), "no {p} in {bin}");
        let b = std::fs::read(&f).unwrap();
        let has = |n: &[u8]| b.windows(n.len()).any(|w| w == n);
        assert!(!has(b"libssl.so"), "{p} needs libssl");
        assert!(!has(b"libglib-2.0.so"), "{p} needs GLib");
    }
}
