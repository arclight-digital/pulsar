//! build-iso against stand-ins: the cases of tests/iso-kickstart.bats and
//! tests/iso-installer.bats that run the program (by the bats names), and
//! the paths no bats case reaches: the signer, Rekor (201, 409, refusals,
//! retries), the bundle, verification, publishing and -latest. id, podman,
//! skopeo, cosign, curl, aws, sleep and the installer build are stand-ins.

mod common;

use common::*;
use std::path::PathBuf;

const EXE: &str = env!("CARGO_BIN_EXE_build-iso");
const DIGEST: &str = "sha256:2222222222222222222222222222222222222222222222222222222222222222";
const VERSION: &str = "44.20261004.0";
/// sha256 of "live\n", what the installer stand-in leaves as the ISO.
const LIVE_SHA256: &str = "7a0c3ac0d35f7d3b985ef0e678fab3f36ef28c158cc62d095183e9589d084ae5";
const ENTRY: &str = r#"{"24296fb24b8ad77a1": {"body": "eyJhcGkiOjF9", "integratedTime": 1764756000,
 "logID": "c0d23d6ad406973f9559f3ba2d1ca01f84147d8ffc5b8445c224f98b9591801d", "logIndex": 731,
 "verification": {"inclusionProof": {"checkpoint": "rekor - 1\n732\n", "hashes": ["a1b2c3d4", "00ff"],
   "logIndex": 730, "rootHash": "deadbeef", "treeSize": 732}, "signedEntryTimestamp": "MEUC"}}}"#;
/// iso-config.toml as far as build-iso reads it: the placeholder line.
const ISO_CONFIG: &str = "[customizations.installer.kickstart]\ncontents = \"\"\"\n%post --erroronfail\nbootc switch --mutate-in-place --transport registry @PULSAR_TRACK_IMGREF@\n%end\n\"\"\"\n";

struct Iso {
    t: T,
    prog: PathBuf,
    work: PathBuf,
}

fn setup(name: &str) -> Iso {
    let t = T::new(name);
    let prog = t.program(EXE, "scripts/build-iso.sh");
    let work = t.dir.join("work");
    t.file("repo/iso-config.toml", ISO_CONFIG.as_bytes());
    t.file("repo/keys/cosign.pub", b"-----BEGIN PUBLIC KEY-----\nMFkw\n-----END PUBLIC KEY-----\n");
    t.file("entry.json", ENTRY.as_bytes());
    t.file("token", b"tok-123\n\n");
    // build-installer-iso.sh's stand-in: records its argv, leaves an ISO
    // named the way the real one names it
    let inst = t.file(
        "repo/scripts/build-installer-iso.sh",
        format!(
            "#!/bin/bash\nprintf 'installer %s\\n' \"$*\" >> \"$LOG\"\n[ -n \"${{INSTALLER_RC:-}}\" ] && exit $INSTALLER_RC\nout=\"\"; variant=\"\"\nwhile [ $# -gt 0 ]; do case \"$1\" in --out) out=$2 ;; --variant) variant=$2 ;; esac; shift; done\nmkdir -p \"$out\"\necho live > \"$out/pulsar-$variant-installer-{VERSION}.iso\"\n"
        )
        .as_bytes(),
    );
    chmod_x(&inst);
    t.standin("id", r#"[ "$1" = -u ] && { echo "${ID_U-0}"; exit 0; }; exit 1"#);
    t.standin(
        "podman",
        r#"case "$1" in
  info) echo "${GRAPHROOT:-/var/lib/containers/storage}" ;;
  run) mkdir -p "$T/work/iso/bootiso"; echo anaconda > "$T/work/iso/bootiso/install.iso" ;;
  pull) exit ${PULL_RC:-0} ;;
esac
exit 0"#,
    );
    t.standin(
        "skopeo",
        &format!(
            r#"if [ -n "${{SKOPEO_JSON+x}}" ]; then echo "$SKOPEO_JSON"; else echo '{{"Digest": "{DIGEST}", "Labels": {{"org.opencontainers.image.version": "{VERSION}"}}}}'; fi"#
        ),
    );
    t.standin(
        "cosign",
        r#"case "$1" in
  sign-blob) while [ $# -gt 0 ]; do case "$1" in --output-signature) echo ksig > "$2";; --output-certificate) echo kpem > "$2";; esac; shift; done ;;
  verify-blob) exit ${VERIFY_RC:-0} ;;
esac"#,
    );
    t.standin("image-builder", "exit 0");
    t.standin("sleep", "exit 0");
    t.standin("aws", r#"[ -n "${AWS_FAIL_ON:-}" ] && [[ "$*" == *"$AWS_FAIL_ON"* ]] && exit 1; exit 0"#);
    // the signer and Rekor; curl's config (the token) is logged from stdin
    t.standin(
        "curl",
        r#"if [[ " $* " == *" -K - "* ]]; then printf 'stdin: %s\n' "$(cat)" >> "$LOG"; fi
out=""; hdr=""; url="${@: -1}"
while [ $# -gt 0 ]; do case "$1" in -o) out="$2"; shift;; -D) hdr="$2"; shift;; esac; shift; done
case "$url" in
  */sign-blob)
    if [ -n "${SIGNER_BODY+x}" ]; then printf '%s' "$SIGNER_BODY"; else printf '%s' '{"signature": "TUVVQ0lRRHNpZw=="}'; fi
    exit ${SIGNER_RC:-0} ;;
  */api/v1/log/entries)
    k=$(cat "$T/rekor-n" 2>/dev/null || echo 0); k=$((k+1)); echo $k > "$T/rekor-n"
    code=$(echo "${REKOR_CODES:-201}" | cut -d, -f$k); [ -n "$code" ] || code=201
    printf 'HTTP/1.1 %s\r\nLocation: %s\r\n\r\n' "$code" "${REKOR_LOCATION-/api/v1/log/entries/abc}" > "$hdr"
    case "$code" in 201|409) cat "$T/entry.json" > "$out";; *) echo '{"message":"bad entry"}' > "$out";; esac
    printf '%s' "$code" ;;
  *) [ -n "${GET_RC:-}" ] && exit $GET_RC; cat "$T/entry.json" > "$out" ;;
esac"#,
    );
    Iso { t, prog, work }
}

fn chmod_x(p: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

impl Iso {
    fn build(&self, extra: &[&str], env: &[(&str, &str)]) -> std::process::Output {
        let w = self.work.display().to_string();
        let mut a = vec!["--image", "ghcr.io/arclight-digital/pulsar", "--work", &w];
        a.extend_from_slice(extra);
        self.t.run_with(&self.prog, &a, env)
    }
    fn signer(&self) -> Vec<String> {
        vec![
            "--signer-url".into(),
            "https://signer.test".into(),
            "--signer-token-file".into(),
            self.t.dir.join("token").display().to_string(),
        ]
    }
    fn iso(&self, name: &str) -> PathBuf {
        self.work.join("iso").join(name)
    }
    fn json(&self, name: &str) -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(self.iso(name)).unwrap()).unwrap()
    }
}

fn s(v: &[String]) -> Vec<&str> {
    v.iter().map(|x| x.as_str()).collect()
}

// --- tests/iso-kickstart.bats -------------------------------------------------

#[test]
fn the_bib_run_mounts_iso_config_toml_and_passes_it_as_config() {
    let i = setup("bib-config");
    let o = i.build(&["--kind", "anaconda", "--variant", "vanilla", "--keyless"], &[]);
    assert_eq!(code(&o), 0, "{}", both(&o));
    let run = i.t.log_lines().into_iter().find(|l| l.starts_with("podman [run]")).unwrap();
    assert!(run.contains("[--config] [/config.toml]"), "{run}");
    assert!(run.contains(&format!("[{}/iso-config.toml:/config.toml:ro]", i.work.display())), "{run}");
    assert!(run.contains("[--rootfs] [btrfs]"), "{run}");
}

#[test]
fn a_missing_iso_config_toml_stops_the_build_before_it_starts_one() {
    let i = setup("no-config");
    std::fs::remove_file(i.t.repo.join("iso-config.toml")).unwrap();
    let o = i.build(&["--kind", "anaconda", "--variant", "vanilla", "--keyless"], &[]);
    assert_eq!(code(&o), 2);
    assert!(err(&o).contains("erases every attached disk"));
    assert!(!i.t.log().contains("podman [run]"));
}

#[test]
fn regression_the_kickstart_bib_reads_points_installs_at_the_tag_not_the_digest() {
    let i = setup("track-tag");
    let o = i.build(&["--kind", "anaconda", "--variant", "vanilla", "--keyless"], &[]);
    assert_eq!(code(&o), 0, "{}", both(&o));
    let r = std::fs::read_to_string(i.work.join("iso-config.toml")).unwrap();
    assert!(r.lines().any(|l| l == "bootc switch --mutate-in-place --transport registry ghcr.io/arclight-digital/pulsar:latest"));
    assert!(!r.contains("@PULSAR_TRACK_IMGREF@"));
}

#[test]
fn track_changes_what_installs_follow_not_what_the_iso_installs() {
    let i = setup("track-testing");
    let o = i.build(&["--kind", "anaconda", "--variant", "vanilla", "--keyless", "--track", "testing"], &[]);
    assert_eq!(code(&o), 0, "{}", both(&o));
    let r = std::fs::read_to_string(i.work.join("iso-config.toml")).unwrap();
    assert!(r.contains("--transport registry ghcr.io/arclight-digital/pulsar:testing\n"));
    assert!(i.t.log().contains(&format!("[ghcr.io/arclight-digital/pulsar@{DIGEST}]\n")));
}

#[test]
fn track_refuses_a_reference_which_would_pin_installs_all_over_again() {
    let i = setup("track-ref");
    let tr = format!("latest@{DIGEST}");
    let o = i.build(&["--kind", "anaconda", "--variant", "vanilla", "--keyless", "--track", &tr], &[]);
    assert_eq!(code(&o), 2);
    assert!(err(&o).contains("bare tag"));
    assert!(!i.t.log().contains("podman [run]"));
}

#[test]
fn the_sidecar_records_the_ref_installs_will_follow() {
    let i = setup("sidecar");
    let o = i.build(&["--kind", "anaconda", "--variant", "vanilla", "--keyless"], &[]);
    assert_eq!(code(&o), 0, "{}", both(&o));
    let j = i.json(&format!("pulsar-{VERSION}-x86_64.iso.json"));
    assert_eq!(j["tracks"], "ghcr.io/arclight-digital/pulsar:latest");
    assert_eq!(j["digest"], DIGEST);
}

#[test]
fn an_iso_config_that_lost_the_switch_line_is_refused() {
    let i = setup("no-switch");
    i.t.file("repo/iso-config.toml", b"%post --erroronfail\n%end\n");
    let o = i.build(&["--kind", "anaconda", "--variant", "vanilla", "--keyless"], &[]);
    assert_eq!(code(&o), 1);
    assert!(err(&o).starts_with("build-iso: iso-config.toml no longer carries the %post that points installs at ghcr.io/arclight-digital/pulsar:latest: "));
    assert!(!i.t.log().contains("podman [run]"));
}

// --- tests/iso-installer.bats --------------------------------------------------

#[test]
fn the_live_installer_is_the_default_and_bib_never_runs() {
    let i = setup("default");
    let o = i.build(&["--keyless", "--variant", "vanilla"], &[]);
    assert_eq!(code(&o), 0, "{}", both(&o));
    assert!(i.t.log().contains("installer "));
    assert!(!i.t.log().contains("podman [run]"));
    assert!(out(&o).contains(&format!("\n==> building pulsar ISO for {VERSION} ({DIGEST}, installer)\n")));
}

#[test]
fn the_installer_is_built_from_the_resolved_digest_tagged_and_installs_follow_the_tag() {
    let i = setup("tagged");
    let o = i.build(&["--keyless", "--variant", "vanilla"], &[]);
    assert_eq!(code(&o), 0, "{}", both(&o));
    let log = i.t.log_lines();
    let pull = log.iter().position(|l| l == &format!("podman [pull] [--retry] [5] [ghcr.io/arclight-digital/pulsar@{DIGEST}]"));
    let tag = log.iter().position(|l| {
        l == &format!("podman [tag] [ghcr.io/arclight-digital/pulsar@{DIGEST}] [ghcr.io/arclight-digital/pulsar:latest]")
    });
    let inst = log.iter().position(|l| l.starts_with("installer "));
    assert!(pull.is_some() && tag.is_some() && inst.is_some(), "{log:?}");
    assert!(tag < inst, "the tag before the build");
    assert_eq!(
        log[inst.unwrap()],
        format!(
            "installer --variant vanilla --image ghcr.io/arclight-digital/pulsar:latest --target ghcr.io/arclight-digital/pulsar:latest --out {}/iso",
            i.work.display()
        )
    );
}

#[test]
fn track_sets_what_installs_follow() {
    let i = setup("track-installer");
    let o = i.build(&["--keyless", "--variant", "vanilla", "--track", "testing"], &[]);
    assert_eq!(code(&o), 0, "{}", both(&o));
    assert!(i.t.log().contains("--target ghcr.io/arclight-digital/pulsar:testing"));
}

#[test]
fn the_iso_lands_under_the_name_the_site_links_to_with_its_sidecars() {
    let i = setup("names");
    let o = i.build(&["--keyless", "--variant", "vanilla"], &[]);
    assert_eq!(code(&o), 0, "{}", both(&o));
    let name = format!("pulsar-{VERSION}-x86_64.iso");
    assert_eq!(std::fs::read_to_string(i.iso(&name)).unwrap(), "live\n");
    assert!(!i.iso(&format!("pulsar-vanilla-installer-{VERSION}.iso")).exists());
    let sum = std::fs::read_to_string(i.iso(&format!("{name}.sha256"))).unwrap();
    assert!(sum.ends_with(&format!("  {name}\n")), "{sum}");
    let j = i.json(&format!("{name}.json"));
    assert_eq!(j["installer"], "installer");
    assert_eq!(j["digest"], DIGEST);
    assert_eq!(j["tracks"], "ghcr.io/arclight-digital/pulsar:latest");
    assert_eq!(j["iso_sha256"], sum.split(' ').next().unwrap());
    // when it was built: now, in UTC, to the second, as `date -u -Iseconds` wrote it
    let built = j["built"].as_str().unwrap();
    assert_eq!(built.len(), "2026-12-03T10:00:00+00:00".len(), "{built}");
    assert!(built.ends_with("+00:00"), "{built}");
    let age = chrono::Utc::now().signed_duration_since(chrono::DateTime::parse_from_rfc3339(built).unwrap());
    assert!((0..120).contains(&age.num_seconds()), "{built}");
    // the sidecar's bytes: jq's layout, these keys in this order
    let text = std::fs::read_to_string(i.iso(&format!("{name}.json"))).unwrap();
    assert_eq!(
        text,
        format!(
            "{{\n  \"variant\": \"pulsar\",\n  \"version\": \"{VERSION}\",\n  \"image\": \"ghcr.io/arclight-digital/pulsar\",\n  \"digest\": \"{DIGEST}\",\n  \"tracks\": \"ghcr.io/arclight-digital/pulsar:latest\",\n  \"built\": \"{built}\",\n  \"iso_sha256\": \"{}\",\n  \"installer\": \"installer\"\n}}\n",
            sum.split(' ').next().unwrap()
        )
    );
    // the checksum is the ISO's ("live\n")
    assert_eq!(sum, format!("{LIVE_SHA256}  {name}\n"));
    assert_eq!(j["variant"], "pulsar");
    assert_eq!(j["version"], VERSION);
    // keyless: cosign's signature and certificate beside it
    assert!(i.iso(&format!("{name}.sha256.sig")).exists() && i.iso(&format!("{name}.sha256.pem")).exists());
}

#[test]
fn nvidia_keeps_its_own_name() {
    let i = setup("nvidia");
    let w = i.work.display().to_string();
    let o = i.t.run(&i.prog, &["--image", "ghcr.io/arclight-digital/pulsar-nvidia", "--work", &w, "--keyless", "--variant", "nvidia"]);
    assert_eq!(code(&o), 0, "{}", both(&o));
    assert!(i.t.log().contains("installer --variant nvidia --image ghcr.io/arclight-digital/pulsar-nvidia:latest"));
    assert!(i.iso(&format!("pulsar-nvidia-{VERSION}-x86_64.iso")).exists());
}

#[test]
fn pulsar_iso_kind_anaconda_falls_back_to_bib_and_the_installer_never_runs() {
    let i = setup("kind-env");
    let o = i.build(&["--keyless", "--variant", "vanilla"], &[("PULSAR_ISO_KIND", "anaconda")]);
    assert_eq!(code(&o), 0, "{}", both(&o));
    assert!(i.t.log().contains("[--type] [anaconda-iso]"));
    assert!(!i.t.log().contains("installer "));
    assert_eq!(i.json(&format!("pulsar-{VERSION}-x86_64.iso.json"))["installer"], "anaconda");
}

#[test]
fn an_iso_an_earlier_run_left_is_never_taken_for_this_ones() {
    let i = setup("stale");
    i.t.file("work/iso/aaa/old.iso", b"stale\n");
    let o = i.build(&["--keyless", "--variant", "vanilla", "--kind", "anaconda"], &[]);
    assert_eq!(code(&o), 0, "{}", both(&o));
    assert_eq!(std::fs::read_to_string(i.iso(&format!("pulsar-{VERSION}-x86_64.iso"))).unwrap(), "anaconda\n");
    assert!(!i.iso("aaa/old.iso").exists());
}

#[test]
fn an_unknown_kind_stops_before_anything_is_pulled() {
    let i = setup("kind-live");
    let o = i.build(&["--keyless", "--variant", "vanilla", "--kind", "live"], &[]);
    assert_eq!(code(&o), 2);
    assert_eq!(err(&o), "build-iso: --kind (or PULSAR_ISO_KIND) must be installer or anaconda, not 'live'\n");
    assert_eq!(i.t.log(), "");
}

#[test]
fn the_installer_kind_refuses_to_start_without_image_builder() {
    let i = setup("no-ib");
    std::fs::remove_file(i.t.bin.join("image-builder")).unwrap();
    let o = i.build(&["--keyless", "--variant", "vanilla"], &[]);
    assert_eq!(code(&o), 2);
    assert_eq!(err(&o), "build-iso: missing: image-builder\n");
    assert!(!i.t.log().contains("podman"));
}

// --- arguments and the checks before anything is built -------------------------

#[test]
fn arguments() {
    let i = setup("args");
    let o = i.t.run(&i.prog, &["--kind"]);
    assert_eq!((code(&o), err(&o)), (1, "build-iso: --kind needs a value\n".to_string()));
    let o = i.t.run(&i.prog, &["--work", ""]);
    assert_eq!((code(&o), err(&o)), (1, "build-iso: --work needs a value\n".to_string()));
    let o = i.t.run(&i.prog, &["--variant", "vanilla", "--bogus"]);
    assert_eq!((code(&o), err(&o)), (2, "build-iso: unknown argument: --bogus\n".to_string()));
    let o = i.t.run(&i.prog, &["--variant", "x", "--help", "--bogus"]);
    assert_eq!(code(&o), 0);
    assert!(out(&o).starts_with("Build one installer ISO the same way everywhere.\n"));
    assert!(out(&o).ends_with("does not reuse the nightly's /var/mnt/podman relocation.\n"));
    let o = i.t.run(&i.prog, &["--variant", "arm", "--image", "x", "--keyless"]);
    assert_eq!((code(&o), err(&o)), (2, "build-iso: --variant must be vanilla or nvidia\n".to_string()));
    let o = i.t.run(&i.prog, &["--variant", "vanilla", "--keyless"]);
    assert_eq!((code(&o), err(&o)), (2, "build-iso: --image is required\n".to_string()));
    assert_eq!(i.t.log(), "");
}

#[test]
fn not_root_and_no_signer_are_refused_before_anything_runs() {
    let i = setup("refusals");
    let o = i.build(&["--keyless", "--variant", "vanilla"], &[("ID_U", "1000")]);
    assert_eq!((code(&o), err(&o)), (2, "build-iso: run as root: bib and image-builder need the rootful store\n".into()));
    let o = i.build(&["--variant", "vanilla", "--signer-url", "https://s"], &[]);
    assert_eq!(code(&o), 2);
    assert_eq!(
        err(&o),
        "build-iso: no signer configured: pass --signer-url and --signer-token-file, --cosign-key, or --keyless (this pipeline always signs ISOs)\n"
    );
    let o = i.build(&["--keyless", "--variant", "vanilla"], &[("GRAPHROOT", "/var/mnt/podman")]);
    assert_eq!(code(&o), 2);
    assert!(err(&o).starts_with("build-iso: graphroot is /var/mnt/podman, not /var/lib/containers/storage: "));
    assert!(!i.t.log().contains("skopeo"));
}

#[test]
fn an_image_with_no_version_label_is_not_built() {
    let i = setup("no-version");
    let o = i.build(&["--keyless", "--variant", "vanilla"], &[("SKOPEO_JSON", r#"{"Digest": "sha256:1", "Labels": {}}"#)]);
    assert_eq!(code(&o), 1);
    assert_eq!(
        err(&o),
        "build-iso: ghcr.io/arclight-digital/pulsar:latest carries no org.opencontainers.image.version label: an ISO with no version cannot be named; build.sh stamps this on push\n"
    );
    assert!(!i.t.log().contains("podman [pull]"));
}

#[test]
fn an_image_that_resolves_to_no_digest_is_not_built() {
    // a null Digest, a missing one, an answer that is not JSON
    for answer in [r#"{"Digest": null, "Labels": {"org.opencontainers.image.version": "1"}}"#, r#"{"Labels": {}}"#, "<html>"] {
        let i = setup("no-digest");
        let o = i.build(&["--keyless", "--variant", "vanilla"], &[("SKOPEO_JSON", answer)]);
        assert_eq!(code(&o), 1, "{answer}");
        assert!(err(&o).starts_with("build-iso: cannot resolve ghcr.io/arclight-digital/pulsar:latest"), "{}", err(&o));
        assert!(!i.t.log().contains("podman [pull]"), "{answer}");
    }
}

#[test]
fn a_failing_pull_or_build_ends_the_run_with_its_status() {
    let i = setup("pull-fails");
    let o = i.build(&["--keyless", "--variant", "vanilla"], &[("PULL_RC", "125")]);
    assert_eq!(code(&o), 125);
    let o = i.build(&["--keyless", "--variant", "vanilla"], &[("INSTALLER_RC", "3")]);
    assert_eq!(code(&o), 3);
}

// --- the signer, Rekor, verification --------------------------------------------

#[test]
fn the_signer_gets_the_token_on_stdin_and_the_signature_is_logged_bundled_and_verified() {
    let i = setup("signer");
    let sg = i.signer();
    let mut a = vec!["--variant", "vanilla"];
    a.extend(s(&sg));
    let o = i.build(&a, &[]);
    assert_eq!(code(&o), 0, "{}", both(&o));
    let log = i.t.log();
    let name = format!("pulsar-{VERSION}-x86_64.iso.sha256");
    assert!(log.contains(&format!(
        "curl [-sS] [--fail-with-body] [-X] [POST] [--data-binary] [@{name}] [-K] [-] [-H] [X-Pulsar-Name: {name}] [https://signer.test/sign-blob]\nstdin: header = \"Authorization: Bearer tok-123\"\n"
    )), "{log}");
    // the token never on a command line
    assert!(!log.lines().filter(|l| !l.starts_with("stdin:")).any(|l| l.contains("tok-123")));
    assert!(log.contains("[https://rekor.sigstore.dev/api/v1/log/entries]"));
    assert!(log.contains(&format!(
        "cosign [verify-blob] [--key] [{}] [--bundle] [{name}.sigstore.json] [{name}]",
        i.t.repo.join("keys/cosign.pub").display()
    )));
    assert_eq!(std::fs::read_to_string(i.iso(&format!("{name}.sig"))).unwrap(), "TUVVQ0lRRHNpZw==\n");
    let b = i.json(&format!("{name}.sigstore.json"));
    let e = &b["verificationMaterial"]["tlogEntries"][0];
    assert_eq!(e["logIndex"], "731");
    assert_eq!(e["logId"]["keyId"], "wNI9atQGlz+VWfO6LRygH4QUfY/8W4RFwiT5i5WRgB0=");
    assert_eq!(e["inclusionProof"]["rootHash"], "3q2+7w==");
    assert_eq!(e["inclusionProof"]["hashes"], serde_json::json!(["obLD1A==", "AP8="]));
    assert_eq!(b["messageSignature"]["signature"], "TUVVQ0lRRHNpZw==");
    // the scratch files go; the manifest is printed
    assert!(!i.iso(&format!("{name}.sig.raw")).exists() && !i.iso(&format!("{name}.rekor.json")).exists());
    assert!(out(&o).contains(&format!("  pulsar-{VERSION}-x86_64.iso\n")));
    assert!(out(&o).ends_with(&format!("\n==> built {}/iso/pulsar-{VERSION}-x86_64.iso (no --push)\n", i.work.display())));
}

#[test]
fn the_hashedrekord_names_the_files_hash_the_signature_and_the_key() {
    let i = setup("rekord");
    // keep the request: Rekor answers 400 so it is left behind
    let sg = i.signer();
    let mut a = vec!["--variant", "vanilla"];
    a.extend(s(&sg));
    let o = i.build(&a, &[("REKOR_CODES", "400")]);
    assert_eq!(code(&o), 1);
    let name = format!("pulsar-{VERSION}-x86_64.iso.sha256");
    let req = i.json(&format!("{name}.rekor.json.req"));
    assert_eq!(req["kind"], "hashedrekord");
    assert_eq!(req["spec"]["signature"]["content"], "TUVVQ0lRRHNpZw==");
    assert_eq!(
        req["spec"]["signature"]["publicKey"]["content"],
        "LS0tLS1CRUdJTiBQVUJMSUMgS0VZLS0tLS0KTUZrdwotLS0tLUVORCBQVUJMSUMgS0VZLS0tLS0K"
    );
    assert_eq!(req["spec"]["data"]["hash"]["value"].as_str().unwrap().len(), 64);
    assert_eq!(
        err(&o),
        format!("build-iso: rekor refused the entry (HTTP 400): {{\"message\":\"bad entry\"}}\nbuild-iso: could not record the signature on {name} in Rekor (https://rekor.sigstore.dev)\n")
    );
    assert!(!i.t.log().contains("cosign [verify-blob]"));
}

#[test]
fn a_409_is_the_entry_an_earlier_try_landed_fetched_from_its_location() {
    let i = setup("rekor-409");
    let sg = i.signer();
    let mut a = vec!["--variant", "vanilla"];
    a.extend(s(&sg));
    let o = i.build(&a, &[("REKOR_CODES", "409"), ("PULSAR_REKOR_URL", "https://rekor.test")]);
    assert_eq!(code(&o), 0, "{}", both(&o));
    assert!(i.t.log().contains("curl [-fsS] [--max-time] [30] [-o] ["));
    assert!(i.t.log().contains("[https://rekor.test/api/v1/log/entries/abc]\n"));
}

#[test]
fn rekor_is_retried_five_times_then_the_build_fails() {
    let i = setup("rekor-retries");
    let sg = i.signer();
    let mut a = vec!["--variant", "vanilla"];
    a.extend(s(&sg));
    let o = i.build(&a, &[("REKOR_CODES", "500,502,503,504,500")]);
    assert_eq!(code(&o), 1);
    let sleeps: Vec<String> = i.t.log_lines().into_iter().filter(|l| l.starts_with("sleep")).collect();
    assert_eq!(sleeps, ["sleep [15]", "sleep [30]", "sleep [45]", "sleep [60]"]);
    assert!(err(&o).contains("build-iso: rekor upload attempt 5 failed (HTTP 500)\n"));
    assert!(err(&o).ends_with("in Rekor (https://rekor.sigstore.dev)\n"));
}

#[test]
fn a_signature_that_does_not_verify_fails_the_build() {
    let i = setup("verify-fails");
    let sg = i.signer();
    let mut a = vec!["--variant", "vanilla"];
    a.extend(s(&sg));
    let o = i.build(&a, &[("VERIFY_RC", "1")]);
    assert_eq!(code(&o), 1);
    assert!(err(&o).ends_with(
        "does not verify against keys/cosign.pub and its Rekor entry (halo signed with an unknown key, or the Rekor response is invalid)\n"
    ));
}

#[test]
fn a_rekor_entry_that_is_not_one_entry_with_hex_hashes_is_not_bundled() {
    let name = format!("pulsar-{VERSION}-x86_64.iso.sha256");
    let two = format!(r#"{{"a": {}, "b": {{}}}}"#, &ENTRY[ENTRY.find(": ").unwrap() + 2..ENTRY.len() - 1]);
    let not_hex = ENTRY.replace("deadbeef", "not-hex!");
    for (entry, why) in [(two.as_str(), "is not one log entry"), (not_hex.as_str(), "has no hex rootHash"), ("{", "is not JSON")] {
        let i = setup("bad-entry");
        i.t.file("entry.json", entry.as_bytes());
        let sg = i.signer();
        let mut a = vec!["--variant", "vanilla"];
        a.extend(s(&sg));
        let o = i.build(&a, &[]);
        assert_eq!(code(&o), 1, "{why}: {}", both(&o));
        assert!(err(&o).contains(why), "{why}: {}", err(&o));
        assert!(!i.iso(&format!("{name}.sigstore.json")).exists(), "{why}");
        assert!(!i.t.log().contains("cosign [verify-blob]"), "{why}");
    }
}

#[test]
fn a_signer_that_returns_no_signature_fails_the_build() {
    let i = setup("no-sig");
    let sg = i.signer();
    let mut a = vec!["--variant", "vanilla"];
    a.extend(s(&sg));
    let o = i.build(&a, &[("SIGNER_BODY", "{}")]);
    assert_eq!(code(&o), 1);
    assert_eq!(err(&o), format!("build-iso: signer returned no signature for pulsar-{VERSION}-x86_64.iso.sha256\n"));
    // an answer that is not JSON, and a signature that is not text
    for body in ["<html>busy</html>", r#"{"signature": 7}"#, r#"{"signature": ""}"#] {
        let o = i.build(&a, &[("SIGNER_BODY", body)]);
        assert_eq!(code(&o), 1, "{body}");
        assert_eq!(err(&o), format!("build-iso: signer returned no signature for pulsar-{VERSION}-x86_64.iso.sha256\n"), "{body}");
    }
    assert!(!i.t.log().contains("log/entries"));
    // a signer that refuses: curl's status
    let o = i.build(&a, &[("SIGNER_RC", "22")]);
    assert_eq!(code(&o), 22);
    assert!(!i.t.log().contains("log/entries"));
}

// --- publishing ---------------------------------------------------------------

#[test]
fn push_uploads_the_dated_files_then_latest_re_signed_then_the_key() {
    let i = setup("push");
    let sg = i.signer();
    let mut a = vec!["--variant", "vanilla", "--push"];
    a.extend(s(&sg));
    let o = i.build(&a, &[("R2_BUCKET", "bkt"), ("R2_ACCOUNT_ID", "acct"), ("AWS_ACCESS_KEY_ID", "K")]);
    assert_eq!(code(&o), 0, "{}", both(&o));
    let n = format!("pulsar-{VERSION}-x86_64.iso");
    let l = "pulsar-latest-x86_64.iso";
    let ep = "[--endpoint-url] [https://acct.r2.cloudflarestorage.com]";
    let cp = |src: &str, key: &str| format!("aws [s3] [cp] [{src}] [s3://bkt/pulsar/iso/{key}] {ep}");
    let pubkey = i.t.repo.join("keys/cosign.pub").display().to_string();
    let want = vec![
        cp(&n, &n),
        cp(&format!("{n}.sha256"), &format!("{n}.sha256")),
        cp(&format!("{n}.sha256.sig"), &format!("{n}.sha256.sig")),
        cp(&format!("{n}.sha256.sigstore.json"), &format!("{n}.sha256.sigstore.json")),
        cp(&format!("{n}.json"), &format!("{n}.json")),
        cp(&n, l),
        cp(&format!("{l}.sha256"), &format!("{l}.sha256")),
        cp(&format!("{l}.sha256.sig"), &format!("{l}.sha256.sig")),
        cp(&format!("{l}.sha256.sigstore.json"), &format!("{l}.sha256.sigstore.json")),
        cp(&format!("{n}.json"), &format!("{l}.json")),
        cp(&pubkey, "cosign.pub"),
        format!("aws [s3] [rm] [s3://bkt/pulsar/iso/{l}.sig] {ep}"),
        format!("aws [s3] [rm] [s3://bkt/pulsar/iso/{l}.pem] {ep}"),
    ];
    let got: Vec<String> = i.t.log_lines().into_iter().filter(|x| x.starts_with("aws")).collect();
    assert_eq!(got, want);
    // the -latest manifest names the -latest file, and went to the signer
    let latest = std::fs::read_to_string(i.iso(&format!("{l}.sha256"))).unwrap();
    assert!(latest.ends_with(&format!("  {l}\n")), "{latest}");
    assert!(i.t.log().contains(&format!("[X-Pulsar-Name: {l}.sha256]")));
    assert!(out(&o).ends_with(&format!("\n==> published {n} and {l}\n")));
}

#[test]
fn a_keyless_push_publishes_dated_files_only() {
    let i = setup("keyless-push");
    let o = i.build(&["--variant", "vanilla", "--keyless", "--push"], &[("R2_BUCKET", "b"), ("R2_ENDPOINT", "https://e"), ("AWS_ACCESS_KEY_ID", "K")]);
    assert_eq!(code(&o), 0, "{}", both(&o));
    let log = i.t.log();
    assert!(log.contains(".sha256.pem] [s3://b/pulsar/iso/"));
    assert!(!log.lines().any(|l| l.starts_with("aws") && l.contains("latest")));
    assert!(out(&o).ends_with("\n==> keyless build: dated keys only, -latest untouched\n"));
}

#[test]
fn push_takes_credentials_from_the_build_hosts_file() {
    let i = setup("credfile");
    let f = i.t.file("r2.env", b"R2_ACCESS_KEY_ID=id1\nR2_SECRET_ACCESS_KEY='s e c'\nR2_BUCKET=fromfile\n");
    i.t.standin("aws", r#"echo "creds ${AWS_ACCESS_KEY_ID}/${AWS_SECRET_ACCESS_KEY} ${AWS_REQUEST_CHECKSUM_CALCULATION} ${AWS_DEFAULT_REGION}" >> "$LOG""#);
    let fs = f.display().to_string();
    let o = i.build(&["--variant", "vanilla", "--keyless", "--push"], &[("R2_CREDENTIALS_FILE", &fs), ("R2_ACCOUNT_ID", "a")]);
    assert_eq!(code(&o), 0, "{}", both(&o));
    assert!(i.t.log().contains("creds id1/s e c when_required auto\n"));
    assert!(i.t.log().contains("[s3://fromfile/pulsar/iso/"));
    let o = i.build(&["--variant", "vanilla", "--keyless", "--push"], &[("R2_ACCOUNT_ID", "a"), ("AWS_ACCESS_KEY_ID", "K")]);
    assert_eq!((code(&o), err(&o)), (2, "build-iso: --push needs R2_BUCKET, R2_ENDPOINT (or R2_ACCOUNT_ID), and credentials\n".into()));
}

#[test]
fn the_credentials_file_is_a_shell_file_and_bash_reads_it() {
    // every shape bash accepts, as bash reads it: export with a tab, a CR
    // kept from a CRLF line, ~ expanded, a name unset
    let i = setup("credfile-bash");
    let f = i.t.file("r2.env", b"export\tR2_ACCESS_KEY_ID=t1\nR2_SECRET_ACCESS_KEY=v\r\nR2_X=~/k\nunset R2_GONE\n");
    i.t.standin("aws", r#"printf 'creds %q %q %q %q\n' "$AWS_ACCESS_KEY_ID" "$AWS_SECRET_ACCESS_KEY" "$R2_X" "${R2_GONE-unset}" >> "$LOG""#);
    let fs = f.display().to_string();
    let env = [("R2_CREDENTIALS_FILE", fs.as_str()), ("R2_BUCKET", "b"), ("R2_ACCOUNT_ID", "a"), ("R2_GONE", "was")];
    let o = i.build(&["--variant", "vanilla", "--keyless", "--push"], &env);
    assert_eq!(code(&o), 0, "{}", both(&o));
    assert!(i.t.log().contains(&format!("creds t1 $'v\\r' {}/k unset\n", i.t.dir.display())), "{}", i.t.log());

    // a file bash refuses stops the run with bash's status, bash's own
    // words first, before anything else runs
    let dir = i.t.dir.join("r2dir");
    std::fs::create_dir_all(&dir).unwrap();
    let unbound = i.t.file("unbound.env", b"R2_ACCESS_KEY_ID=$NOPE_UNSET\n");
    let exit3 = i.t.file("exit3.env", b"R2_ACCESS_KEY_ID=a\nexit 3\n");
    let fails = i.t.file("false.env", b"R2_ACCESS_KEY_ID=a\nfalse\nR2_SECRET_ACCESS_KEY=b\n");
    for (file, rc, bashs) in [
        (dir.clone(), 1, "is a directory\n"),
        (unbound.clone(), 1, "NOPE_UNSET: unbound variable\n"),
        (exit3, 3, ""),
        (fails, 1, ""),
    ] {
        std::fs::write(&i.t.log, "").unwrap();
        let fs = file.display().to_string();
        let o = i.build(&["--variant", "vanilla", "--keyless", "--push"], &[("R2_CREDENTIALS_FILE", &fs), ("R2_BUCKET", "b"), ("R2_ACCOUNT_ID", "a")]);
        assert_eq!(code(&o), rc, "{fs}");
        let ours = format!("build-iso: cannot read credentials from {fs} (bash exited {rc})\n");
        assert!(err(&o).ends_with(&format!("{bashs}{ours}")), "{fs}: {}", err(&o));
        assert_eq!(err(&o).lines().count(), if bashs.is_empty() { 1 } else { 2 }, "{fs}: {}", err(&o));
        assert_eq!(i.t.log(), "id [-u]\n", "{fs}");
    }
}

#[test]
fn a_failed_upload_ends_the_run_with_its_status() {
    let i = setup("aws-fails");
    let sg = i.signer();
    let mut a = vec!["--variant", "vanilla", "--push"];
    a.extend(s(&sg));
    let o = i.build(&a, &[("R2_BUCKET", "b"), ("R2_ACCOUNT_ID", "a"), ("AWS_ACCESS_KEY_ID", "K"), ("AWS_FAIL_ON", ".sha256.sig")]);
    assert_eq!(code(&o), 1);
    assert!(i.t.log().contains(".sha256.sig] [s3://b/pulsar/iso/"));
    assert!(!i.t.log().lines().any(|l| l.starts_with("aws") && l.contains(".json")));
}

// --- the text tools the original ran are not run ------------------------------

#[test]
fn without_the_text_tools_the_iso_is_signed_and_published_the_same() {
    // (cat, cut and mkdir stay: the stand-ins use them)
    let i = setup("no-text-tools");
    for tool in ["tr", "grep", "basename", "sed", "find", "mv", "tail", "head", "sha256sum", "base64", "basenc", "rm", "python3"] {
        i.t.without(tool);
    }
    let sg = i.signer();
    let mut a = vec!["--variant", "vanilla", "--push"];
    a.extend(s(&sg));
    let o = i.build(&a, &[("R2_BUCKET", "b"), ("R2_ACCOUNT_ID", "a"), ("AWS_ACCESS_KEY_ID", "K")]);
    assert_eq!(code(&o), 0, "{}", both(&o));
    assert_eq!(err(&o), "");
    let n = format!("pulsar-{VERSION}-x86_64.iso");
    assert_eq!(std::fs::read_to_string(i.iso(&format!("{n}.sha256"))).unwrap(), format!("{LIVE_SHA256}  {n}\n"));
    assert_eq!(
        std::fs::read_to_string(i.iso("pulsar-latest-x86_64.iso.sha256")).unwrap(),
        format!("{LIVE_SHA256}  pulsar-latest-x86_64.iso\n")
    );
    assert!(i.t.log().contains(&format!("[X-Pulsar-Name: {n}.sha256]")));
    let b = i.json(&format!("{n}.sha256.sigstore.json"));
    assert_eq!(b["verificationMaterial"]["tlogEntries"][0]["inclusionProof"]["hashes"], serde_json::json!(["obLD1A==", "AP8="]));
    assert_eq!(i.t.log_lines().iter().filter(|l| l.starts_with("aws [s3] [cp]")).count(), 11);
    assert!(out(&o).ends_with(&format!("\n==> published {n} and pulsar-latest-x86_64.iso\n")));
}

#[test]
fn an_anaconda_kickstart_is_checked_without_grep_or_sed() {
    let i = setup("no-grep");
    i.t.without("grep");
    i.t.without("sed");
    let o = i.build(&["--kind", "anaconda", "--variant", "vanilla", "--keyless"], &[]);
    assert_eq!(code(&o), 0, "{}", both(&o));
    assert!(i.t.log().contains("podman [run]"));
}

#[test]
fn a_term_ends_the_run_at_once() {
    let i = setup("term");
    // the installer build signals the program; nothing after it runs
    let inst = i.t.repo.join("scripts/build-installer-iso.sh");
    std::fs::write(&inst, "#!/bin/bash\nprintf 'installer\\n' >> \"$LOG\"\nkill -TERM $PPID\n").unwrap();
    let o = i.build(&["--keyless", "--variant", "vanilla"], &[]);
    assert_eq!(code(&o), 128 + 15);
    assert_eq!(err(&o), "");
    assert!(!i.t.log().contains("cosign"));
}

#[test]
fn a_build_that_leaves_no_iso_or_two_is_not_named_or_signed() {
    for (made, count) in [("", 0), ("echo a > \"$out/a.iso\"; mkdir -p \"$out/deep\"; echo b > \"$out/deep/b.iso\"", 2)] {
        let i = setup("iso-count");
        let inst = i.t.repo.join("scripts/build-installer-iso.sh");
        let body = format!(
            "#!/bin/bash\nout=\"\"\nwhile [ $# -gt 0 ]; do case \"$1\" in --out) out=$2 ;; esac; shift; done\nmkdir -p \"$out\"\n{made}\n"
        );
        std::fs::write(&inst, body).unwrap();
        let o = i.build(&["--keyless", "--variant", "vanilla"], &[]);
        assert_eq!(code(&o), 1, "{count}");
        assert_eq!(err(&o), format!("build-iso: expected one ISO from the build, found {count}\n"));
        assert!(!i.t.log().contains("cosign"), "{count}");
        assert!(!i.iso(&format!("pulsar-{VERSION}-x86_64.iso")).exists(), "{count}");
    }
}

#[test]
fn the_upload_settings_are_set_for_the_commands_after_the_first_upload_too() {
    // as they always were: the -latest manifest's verification runs after
    // the dated uploads, with the settings those were given
    let i = setup("aws-env");
    i.t.standin("cosign", r#"echo "cosign sees ${AWS_REQUEST_CHECKSUM_CALCULATION:-none} ${AWS_DEFAULT_REGION:-none}" >> "$LOG""#);
    let sg = i.signer();
    let mut a = vec!["--variant", "vanilla", "--push"];
    a.extend(s(&sg));
    let o = i.build(&a, &[("R2_BUCKET", "b"), ("R2_ACCOUNT_ID", "a"), ("AWS_ACCESS_KEY_ID", "K")]);
    assert_eq!(code(&o), 0, "{}", both(&o));
    let seen: Vec<String> = i.t.log_lines().into_iter().filter(|l| l.starts_with("cosign sees")).collect();
    assert_eq!(seen, ["cosign sees none none", "cosign sees when_required auto"]);
}

#[test]
fn cosign_key_signs_locally_logs_to_rekor_verifies_and_publishes_latest() {
    let i = setup("cosign-key");
    let key = i.t.file("cosign.key", b"-----BEGIN ENCRYPTED COSIGN PRIVATE KEY-----\n");
    let ks = key.display().to_string();
    // Invalid combinations and missing key fail upfront before skopeo/podman.
    let o = i.build(&["--variant", "vanilla", "--cosign-key", &ks, "--keyless"], &[]);
    assert_eq!(code(&o), 2);
    assert!(err(&o).contains("cannot combine --keyless and --cosign-key"), "{}", err(&o));
    let o = i.build(&["--variant", "vanilla", "--cosign-key", "/no/such/key"], &[]);
    assert_eq!(code(&o), 2);
    assert!(err(&o).contains("cannot read --cosign-key /no/such/key"), "{}", err(&o));
    assert!(!i.t.log().contains("skopeo"));

    // Valid --cosign-key with --push signs dated and -latest via cosign sign-blob,
    // logs both to Rekor, verifies both against keys/cosign.pub, and updates -latest.
    i.t.standin(
        "cosign",
        r#"case "$1" in
  sign-blob) while [ $# -gt 0 ]; do case "$1" in --output-signature) echo TUVVQ0lRRHNpZw== > "$2";; esac; shift; done ;;
  verify-blob) exit ${VERIFY_RC:-0} ;;
esac"#,
    );
    let o = i.build(
        &["--variant", "vanilla", "--cosign-key", &ks, "--push"],
        &[("R2_BUCKET", "bkt"), ("R2_ACCOUNT_ID", "acct"), ("AWS_ACCESS_KEY_ID", "K")],
    );
    assert_eq!(code(&o), 0, "{}", both(&o));
    let log = i.t.log();
    assert!(!log.contains("/sign-blob"), "{log}");
    assert_eq!(
        i.t.log_lines().iter().filter(|l| l.starts_with("cosign [sign-blob]") && l.contains("[--tlog-upload=false]")).count(),
        2,
        "{log}"
    );
    assert_eq!(i.t.log_lines().iter().filter(|l| l.starts_with("cosign [verify-blob]")).count(), 2, "{log}");
    assert!(out(&o).ends_with(&format!("\n==> published pulsar-{VERSION}-x86_64.iso and pulsar-latest-x86_64.iso\n")));
}
