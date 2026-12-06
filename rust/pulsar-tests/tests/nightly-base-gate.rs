//! tests/nightly-base-gate.bats, in Rust: the "is there anything to build
//! tonight" gate, which shipped broken.
//!
//! It went in on 2026-08-14 to stop a night where no package moved from
//! becoming a notification and a multi-gigabyte pull on every machine. It then
//! did that exact thing on 2026-08-15 and again on 2026-08-16: silverblue:44 is
//! a multi-arch index, build.sh records the per-arch manifest INSIDE it, and
//! the gate asked skopeo for the index ITSELF. Two different sha256s, never
//! equal. So these tests are about digest SHAPES above all else.
//!
//! THEN IT SHIPPED A NIGHT OF ZEROS AGAIN, on 2026-08-19: quay rebuilds
//! silverblue:44 nightly whether or not the compose resolved one different
//! package. rpmostree.inputhash, a hash of the compose inputs, tells those
//! apart, and the second half is about reading it off the right image and
//! failing open when it is not there.
//!
//! The harness is stubs on PATH: the gate's only facts are a few skopeo calls
//! and podman's arch.

#[path = "common/release.rs"]
mod release;
use release::*;
use serde_json::{json, Map, Value};
use std::path::Path;

const AMD64_NOW: &str = "sha256:1111111111111111111111111111111111111111111111111111111111111111";
const AMD64_NEW: &str = "sha256:2222222222222222222222222222222222222222222222222222222222222222";
const ARM64_NOW: &str = "sha256:3333333333333333333333333333333333333333333333333333333333333333";
const ARM64_NEW: &str = "sha256:4444444444444444444444444444444444444444444444444444444444444444";
// The compose inputs behind them. Not sha256-shaped on purpose: rpm-ostree
// writes a bare hex hash with no algorithm prefix.
const INPUT_NOW: &str = "325448aa939fc7105df48a13af691d63dbfc970360d09da5506061fb1f1395eb";
const INPUT_NEW: &str = "9cfda41f0554e83935b3e058ec8205d1d7b5af1fdd1c9e81f676ba66cab7925e";

/// What the add-on repos answer, as `name evr` lines. Every package the gate
/// asks for, because a missing one is itself a reason to build.
const ADDONS_LIST: &str = "akmod-nvidia-open 3:615.71.09-1.fc44
ffmpeg 8.1.3-1.fc44
mesa-va-drivers-freeworld 26.2.3-1.fc44
mise 2026.9.14-1
nvidia-container-toolkit-base 1.20.1-1
nvidia-settings 3:615.71.09-1.fc44
scx-scheds 1.1.3-3.fc44
xorg-x11-drv-nvidia 3:615.71.09-3.fc44";

struct S {
    t: T,
    nightly: String,
    manifest: String,
    refs: String,
    published_rev: String,
    published_addons: String,
    tree: Option<String>,
}

fn setup() -> Option<S> {
    if !need_release() {
        return None;
    }
    // every PULSAR_* but PULSAR_RUST_BIN, and REGISTRY_AUTH_FILE, are left out
    let mut t = T::new(&["git", "jq"]);
    for (k, v) in [
        ("IMAGE", "ghcr.io/arclight-digital/pulsar"),
        ("IMAGE_NVIDIA", "ghcr.io/arclight-digital/pulsar-nvidia"),
        ("BASE_IMAGE", "quay.io/fedora-ostree-desktops/silverblue"),
        ("FEDORA_VERSION", "44"),
        ("PULSAR_CHANNEL", "scheduled"),
    ] {
        t.setenv(k, v);
    }
    let refs = t.p("refs.log");
    write(&refs, "");
    let published_rev = t.sh(&format!("git -C '{}' rev-parse HEAD", repo().display()));
    let mut s = S {
        manifest: t.p("base.json"),
        refs,
        nightly: rp("scripts/nightly.sh"),
        published_rev,
        published_addons: String::new(),
        tree: None,
        t,
    };
    s.stub_podman("amd64");
    // The other two things the gate asks about, answered "unchanged" unless a
    // test says otherwise.
    s.stub_dnf5(ADDONS_LIST);
    s.published_addons = s.addons_hash(ADDONS_LIST);
    Some(s)
}

impl S {
    /// The hash the gate computes over that answer, computed the same way.
    fn addons_hash(&self, list: &str) -> String {
        write(&self.t.p("addons.list"), list);
        self.t.sh(&format!("sha256sum <<<\"$(sort -u < '{}')\" | cut -d' ' -f1", self.t.p("addons.list")))
    }

    /// dnf5 as the add-on repos: prints the list, or fails when it is "FAIL".
    fn stub_dnf5(&self, list: &str) {
        if list == "FAIL" {
            self.t.stub("dnf5", "#!/usr/bin/env bash\nexit 1\n");
        } else {
            self.t.stub("dnf5", &format!("#!/usr/bin/env bash\ncat <<\"LIST\"\n{list}\nLIST\n"));
        }
    }

    /// The base tag as quay actually serves it: an index naming one manifest
    /// per architecture.
    fn write_index(&self, amd: &str, arm: &str) {
        write(
            &self.manifest,
            &format!(
                "{{\"schemaVersion\":2,\"mediaType\":\"application/vnd.oci.image.index.v1+json\",\"manifests\":[
{{\"mediaType\":\"application/vnd.oci.image.manifest.v1+json\",\"size\":1234,\"digest\":\"{amd}\",\"platform\":{{\"architecture\":\"amd64\",\"os\":\"linux\"}}}},
{{\"mediaType\":\"application/vnd.oci.image.manifest.v1+json\",\"size\":1234,\"digest\":\"{arm}\",\"platform\":{{\"architecture\":\"arm64\",\"os\":\"linux\"}}}}]}}
"
            ),
        );
    }

    /// A tag that is a plain image manifest rather than an index.
    fn write_manifest(&self) {
        write(
            &self.manifest,
            "{\"schemaVersion\":2,\"mediaType\":\"application/vnd.oci.image.manifest.v1+json\",\"config\":{\"digest\":\"sha256:cafe\",\"size\":1},\"layers\":[]}\n",
        );
    }

    /// The sha256 of the document exactly as served.
    fn manifest_digest(&self) -> String {
        format!("sha256:{}", self.t.sh(&format!("sha256sum < '{}' | cut -d' ' -f1", self.manifest)))
    }

    /// The registry: the base-digest label, the base-inputhash label, the
    /// rpmostree.inputhash the base carries and the version label ("" for
    /// absent). The base TAG answers --raw and NOTHING else; the base BY
    /// DIGEST answers labels.
    fn stub_skopeo(&self, d: &str, h: &str, base_h: &str, v: &str) {
        let mut l = Map::new();
        for (k, val) in [
            ("digital.arclight.pulsar.base-digest", d),
            ("digital.arclight.pulsar.base-inputhash", h),
            ("org.opencontainers.image.version", v),
            ("org.opencontainers.image.revision", self.published_rev.as_str()),
            ("digital.arclight.pulsar.addons-hash", self.published_addons.as_str()),
        ] {
            if !val.is_empty() {
                l.insert(k.into(), Value::String(val.into()));
            }
        }
        let published = json!({"Labels": l}).to_string();
        let mut b = Map::new();
        if !base_h.is_empty() {
            b.insert("rpmostree.inputhash".into(), Value::String(base_h.into()));
        }
        let base = json!({"Labels": b}).to_string();
        let (refs, manifest) = (&self.refs, &self.manifest);
        self.t.stub(
            "skopeo",
            &format!(
                r#"#!/usr/bin/env bash
raw=no ref=
for a in "$@"; do
  case "${{a}}" in
    --raw)      raw=yes ;;
    docker://*) ref="${{a}}" ;;
  esac
done
printf '%s\n' "${{ref}}" >> '{refs}'
case "${{ref}}" in
  *pulsar:latest)
    printf '%s\n' '{published}'; exit 0 ;;
  *pulsar-nvidia:latest)
    [ -n "${{NV_LABELS:-}}" ] || exit 1
    printf '%s\n' "${{NV_LABELS}}"; exit 0 ;;
  *silverblue@sha256:*)
    printf '%s\n' '{base}'; exit 0 ;;
  *silverblue:44)
    [ "${{raw}}" = yes ] || {{ echo "asked the base tag for a digest, not a manifest" >&2; exit 1; }}
    exec cat '{manifest}' ;;
esac
exit 1
"#
            ),
        );
    }

    fn inspected(&self) -> String {
        read(&self.refs)
    }

    fn stub_podman(&self, arch: &str) {
        self.t.stub("podman", &format!("#!/usr/bin/env bash\nprintf %s\\\\n {arch}\n"));
    }

    fn check(&self) -> Out {
        self.t.run_sep(&self.nightly, &["--base-check"])
    }

    fn check_env(&self, env: &[(&str, &str)]) -> Out {
        self.t.run_env(&self.nightly, &["--base-check"], env, true)
    }

    fn refuse(&self, args: &[&str], env: &[(&str, &str)]) -> Out {
        self.t.run_env(&self.nightly, args, env, true)
    }

    /// A copy of the tree as a git repo of its own, one commit deep, so the
    /// gate's "what changed since the published commit" has a history to ask.
    fn make_tree(&mut self) {
        let tree = self.t.p("tree");
        for d in ["scripts", "system_files", "site"] {
            std::fs::create_dir_all(format!("{tree}/{d}")).unwrap();
        }
        std::fs::copy(&self.nightly, format!("{tree}/scripts/nightly.sh")).unwrap();
        write_exec(Path::new(&format!("{tree}/scripts/check.sh")), "#!/usr/bin/env bash\nexit 0\n");
        // A skipped night names the published digest; oras answers it here.
        self.t.stub("oras", &format!("#!/usr/bin/env bash\necho {AMD64_NOW}\n"));
        write(&format!("{tree}/system_files/motd"), "one\n");
        write(&format!("{tree}/site/index.html"), "one\n");
        self.t.sh(&format!("git -C '{tree}' init -q"));
        self.tree = Some(tree);
        self.tree_commit("the published build");
        self.published_rev = self.t.sh(&format!("git -C '{}' rev-parse HEAD", self.tree()));
    }

    fn tree(&self) -> String {
        self.tree.clone().unwrap()
    }

    fn tree_commit(&self, m: &str) {
        let tr = self.tree();
        self.t.sh(&format!("git -C '{tr}' add -A && git -C '{tr}' -c user.name=t -c user.email=t@t commit -qm '{m}'"));
    }

    fn night(&mut self, env: &[(&str, &str)]) -> Out {
        if self.tree.is_none() {
            self.make_tree();
        }
        self.t.run_env(&format!("{}/scripts/nightly.sh", self.tree()), &[], env, true)
    }

    fn tree_check(&self) -> Out {
        self.t.run_sep(&format!("{}/scripts/nightly.sh", self.tree()), &["--base-check"])
    }

    /// vanilla's version label, and nvidia's ("" = nvidia unreadable)
    fn stub_versions(&mut self, v: &str, nv: &str) {
        self.stub_skopeo(AMD64_NOW, "", "", v);
        if nv.is_empty() {
            self.t.env.retain(|(k, _)| k != "NV_LABELS");
        } else {
            let l = json!({"Labels": {"org.opencontainers.image.version": nv}}).to_string();
            self.t.setenv("NV_LABELS", &l);
        }
    }

    fn write_file(&self, rel: &str, body: &str) {
        write(&format!("{}/{rel}", self.tree()), body);
    }
}

fn st(o: &Out, want: i32) {
    assert_eq!(o.status, want, "{}\n{}", o.output, o.stderr);
}

#[test]
fn skips_when_the_recorded_arch_instance_still_is_what_the_tag_resolves_to() {
    let Some(s) = setup() else { return };
    s.write_index(AMD64_NOW, ARM64_NOW);
    s.stub_skopeo(AMD64_NOW, "", "", "");
    let o = s.check();
    st(&o, 3);
    assert!(o.has("would skip"), "{}", o.output);
}

#[test]
fn builds_when_the_arch_instance_moved() {
    let Some(s) = setup() else { return };
    s.write_index(AMD64_NEW, ARM64_NOW);
    s.stub_skopeo(AMD64_NOW, "", "", "");
    let o = s.check();
    st(&o, 0);
    assert!(o.has("would build"), "{}", o.output);
    // Both digests in the line, because the pair is what made this diagnosable.
    assert!(o.has(AMD64_NOW) && o.has(AMD64_NEW), "{}", o.output);
}

#[test]
fn an_arm64_only_respin_is_not_a_reason_to_build() {
    // The index digest moves because one of its entries did. Nothing this build
    // pulls changed, and comparing indexes rather than instances would ship it.
    let Some(s) = setup() else { return };
    s.write_index(AMD64_NOW, ARM64_NOW);
    let before = s.manifest_digest();
    s.write_index(AMD64_NOW, ARM64_NEW);
    assert_ne!(s.manifest_digest(), before);
    s.stub_skopeo(AMD64_NOW, "", "", "");
    st(&s.check(), 3);
}

#[test]
fn follows_the_build_host_s_architecture_not_amd64_by_assumption() {
    let Some(s) = setup() else { return };
    s.write_index(AMD64_NEW, ARM64_NOW);
    s.stub_podman("arm64");
    s.stub_skopeo(ARM64_NOW, "", "", "");
    st(&s.check(), 3);
}

#[test]
fn with_no_base_image_set_the_base_asked_about_is_the_one_build_sh_builds_on() {
    let Some(mut s) = setup() else { return };
    s.t.env.retain(|(k, _)| k != "BASE_IMAGE");
    s.write_index(AMD64_NOW, ARM64_NOW);
    s.stub_skopeo(AMD64_NOW, "", "", "");
    st(&s.check(), 3);
    assert!(s.inspected().lines().any(|l| l == "docker://quay.io/fedora-ostree-desktops/silverblue:44"), "{}", s.inspected());
}

#[test]
fn an_empty_answer_for_the_base_tag_is_no_answer_and_builds() {
    // A registry that answers 200 with no body. Hashing nothing yields a digest
    // like any other, and the input hash looked up by it must not get a vote.
    let Some(s) = setup() else { return };
    write(&s.manifest, "");
    s.stub_skopeo(AMD64_NOW, INPUT_NOW, INPUT_NOW, "");
    let o = s.check();
    st(&o, 0);
    assert!(o.err_has("could not resolve"), "{}", o.stderr);
}

#[test]
fn a_label_carrying_the_index_digest_is_still_a_match() {
    let Some(s) = setup() else { return };
    s.write_index(AMD64_NOW, ARM64_NOW);
    s.stub_skopeo(&s.manifest_digest(), "", "", "");
    st(&s.check(), 3);
}

#[test]
fn a_base_tag_that_is_a_plain_manifest_compares_whole() {
    let Some(s) = setup() else { return };
    s.write_manifest();
    s.stub_skopeo(&s.manifest_digest(), "", "", "");
    st(&s.check(), 3);
}

#[test]
fn builds_when_the_published_image_records_no_base_digest() {
    let Some(s) = setup() else { return };
    s.write_index(AMD64_NOW, ARM64_NOW);
    s.stub_skopeo("", "", "", "");
    let o = s.check();
    st(&o, 0);
    assert!(o.err_has("records no base digest"), "{}", o.stderr);
}

#[test]
fn builds_when_the_base_cannot_be_resolved() {
    let Some(s) = setup() else { return };
    let _ = std::fs::remove_file(&s.manifest);
    s.stub_skopeo(AMD64_NOW, "", "", "");
    let o = s.check();
    st(&o, 0);
    assert!(o.err_has("could not resolve"), "{}", o.stderr);
}

#[test]
fn an_index_that_omits_its_mediatype_is_still_an_index() {
    // OCI does not require it, and reading one as a plain manifest is exactly
    // the misidentification this whole file is about.
    let Some(s) = setup() else { return };
    write(
        &s.manifest,
        &format!("{{\"schemaVersion\":2,\"manifests\":[\n{{\"size\":1234,\"digest\":\"{AMD64_NOW}\",\"platform\":{{\"architecture\":\"amd64\",\"os\":\"linux\"}}}}]}}\n"),
    );
    s.stub_skopeo(AMD64_NOW, "", "", "");
    st(&s.check(), 3);
}

#[test]
fn builds_when_there_is_no_skopeo_to_ask_with() {
    let Some(s) = setup() else { return };
    s.write_index(AMD64_NOW, ARM64_NOW);
    s.stub_skopeo(AMD64_NOW, "", "", "");
    std::fs::remove_file(s.t.bin.join("skopeo")).unwrap();
    // A PATH with everything the gate needs except the one tool under test.
    // The stubs stay first, so podman is still answered.
    let sandbox = s.t.p("nosk");
    std::fs::create_dir_all(&sandbox).unwrap();
    for x in ["bash", "jq", "mktemp", "rm", "cat", "cut", "sha256sum"] {
        std::os::unix::fs::symlink(host_tool(x).unwrap(), format!("{sandbox}/{x}")).unwrap();
    }
    let path = format!("{}:{sandbox}", s.t.bin.display());
    let o = s.check_env(&[("PATH", &path)]);
    st(&o, 0);
    assert!(o.err_has("no skopeo"), "{}", o.stderr);
}

#[test]
fn pulsar_force_build_yes_builds_a_night_that_would_have_been_skipped() {
    let Some(s) = setup() else { return };
    s.write_index(AMD64_NOW, ARM64_NOW);
    s.stub_skopeo(AMD64_NOW, "", "", "");
    st(&s.check_env(&[("PULSAR_FORCE_BUILD", "yes")]), 0);
}

#[test]
fn a_manual_build_is_not_gated_on_the_base_at_all() {
    let Some(s) = setup() else { return };
    s.write_index(AMD64_NOW, ARM64_NOW);
    s.stub_skopeo(AMD64_NOW, "", "", "");
    let o = s.check_env(&[("PULSAR_CHANNEL", "manual")]);
    st(&o, 0);
    assert!(o.has("not gated"), "{}", o.output);
}

// The second failure: the digest moved and it meant nothing. 2026-08-19.

#[test]
fn a_rebuilt_base_that_composed_the_same_packages_is_not_a_reason_to_build() {
    let Some(s) = setup() else { return };
    s.write_index(AMD64_NEW, ARM64_NOW);
    s.stub_skopeo(AMD64_NOW, INPUT_NOW, INPUT_NOW, "");
    let o = s.check();
    st(&o, 3);
    assert!(o.has("would skip") && o.has("same packages") && o.has(INPUT_NOW), "{}", o.output);
}

#[test]
fn a_rebuilt_base_that_resolved_different_packages_builds() {
    let Some(s) = setup() else { return };
    s.write_index(AMD64_NEW, ARM64_NOW);
    s.stub_skopeo(AMD64_NOW, INPUT_NOW, INPUT_NEW, "");
    let o = s.check();
    st(&o, 0);
    assert!(o.has("would build"), "{}", o.output);
    // The pair in the log, for the same reason the digests are in it.
    assert!(o.has(&format!("{INPUT_NOW} -> {INPUT_NEW}")), "{}", o.output);
}

#[test]
fn the_input_hash_is_read_off_the_arch_instance_not_off_the_tag() {
    let Some(s) = setup() else { return };
    s.write_index(AMD64_NEW, ARM64_NOW);
    s.stub_skopeo(AMD64_NOW, INPUT_NOW, INPUT_NOW, "");
    st(&s.check(), 3);
    assert!(s.inspected().contains(&format!("silverblue@{AMD64_NEW}")), "{}", s.inspected());
}

#[test]
fn the_input_hash_is_not_fetched_at_all_when_the_digest_already_matches() {
    let Some(s) = setup() else { return };
    s.write_index(AMD64_NOW, ARM64_NOW);
    s.stub_skopeo(AMD64_NOW, INPUT_NOW, INPUT_NOW, "");
    st(&s.check(), 3);
    assert!(!s.inspected().contains("silverblue@"), "{}", s.inspected());
}

#[test]
fn builds_when_the_published_image_records_no_input_hash() {
    let Some(s) = setup() else { return };
    s.write_index(AMD64_NEW, ARM64_NOW);
    s.stub_skopeo(AMD64_NOW, "", INPUT_NOW, "");
    let o = s.check();
    st(&o, 0);
    assert!(o.has("would build"), "{}", o.output);
}

#[test]
fn builds_when_the_base_carries_no_input_hash_to_compare_against() {
    let Some(s) = setup() else { return };
    s.write_index(AMD64_NEW, ARM64_NOW);
    s.stub_skopeo(AMD64_NOW, INPUT_NOW, "", "");
    let o = s.check();
    st(&o, 0);
    assert!(o.has("<unreadable>"), "{}", o.output);
}

#[test]
fn an_unchanged_input_hash_does_not_override_a_base_that_never_moved() {
    let Some(s) = setup() else { return };
    s.write_index(AMD64_NOW, ARM64_NOW);
    s.stub_skopeo(AMD64_NOW, INPUT_NOW, INPUT_NEW, "");
    let o = s.check();
    st(&o, 3);
    assert!(o.has(&format!("is still {AMD64_NOW}")), "{}", o.output);
}

#[test]
fn pulsar_force_build_yes_builds_through_a_matching_input_hash_too() {
    let Some(s) = setup() else { return };
    s.write_index(AMD64_NEW, ARM64_NOW);
    s.stub_skopeo(AMD64_NOW, INPUT_NOW, INPUT_NOW, "");
    st(&s.check_env(&[("PULSAR_FORCE_BUILD", "yes")]), 0);
}

// The argument surface, which until 2026-09-02 discarded anything it did not
// recognise and carried on as if nothing had been typed. Each must fail before
// the gate is ever consulted.

#[test]
fn manual_is_refused_rather_than_swallowed_into_a_scheduled_build() {
    let Some(s) = setup() else { return };
    let o = s.refuse(&["--manual"], &[("PULSAR_CHANNEL", "scheduled")]);
    st(&o, 2);
    assert!(o.err_has("there is no --manual flag") && o.err_has("PULSAR_CHANNEL"), "{}", o.stderr);
}

#[test]
fn the_refusal_says_where_the_channel_actually_comes_from() {
    let Some(s) = setup() else { return };
    let o = s.refuse(&["--manual"], &[("PULSAR_CHANNEL", "scheduled")]);
    assert!(o.err_has("PULSAR_CHANNEL=manual") && o.err_has("spawn-builder.sh --manual"), "{}", o.stderr);
}

#[test]
fn a_typo_of_base_check_does_not_become_a_full_build() {
    let Some(s) = setup() else { return };
    let o = s.refuse(&["--base-heck"], &[("PULSAR_CHANNEL", "scheduled")]);
    st(&o, 2);
    assert!(o.err_has("unknown argument: --base-heck") && o.err_has("--base-check"), "{}", o.stderr);
}

#[test]
fn a_second_argument_is_refused_even_when_the_first_one_is_good() {
    let Some(s) = setup() else { return };
    let o = s.refuse(&["--base-check", "--manual"], &[("PULSAR_CHANNEL", "scheduled")]);
    st(&o, 2);
    assert!(o.err_has("at most one argument"), "{}", o.stderr);
}

#[test]
fn the_argument_it_does_take_still_works() {
    let Some(s) = setup() else { return };
    s.write_index(AMD64_NOW, ARM64_NOW);
    s.stub_skopeo(AMD64_NOW, INPUT_NOW, INPUT_NOW, "");
    let o = s.check();
    st(&o, 3);
    assert!(o.has("would skip"), "{}", o.output);
}

#[test]
fn an_unset_channel_says_where_to_set_it() {
    let Some(s) = setup() else { return };
    let o = s.refuse(&["--base-check"], &[("PULSAR_CHANNEL", UNSET)]);
    st(&o, 2);
    assert!(o.err_has("set PULSAR_CHANNEL=scheduled|manual in /etc/pulsar/build.env."), "{}", o.stderr);
}

#[test]
fn a_channel_that_is_neither_scheduled_nor_manual_is_named_and_refused() {
    let Some(s) = setup() else { return };
    let o = s.refuse(&["--base-check"], &[("PULSAR_CHANNEL", "nightly")]);
    st(&o, 2);
    assert_eq!(o.stderr, "nightly: PULSAR_CHANNEL=nightly is not scheduled or manual");
}

#[test]
fn no_argument_at_all_is_not_an_error() {
    // It must reach the channel guard rather than the argument one.
    let Some(s) = setup() else { return };
    let o = s.refuse(&[], &[("PULSAR_CHANNEL", UNSET)]);
    st(&o, 2);
    assert!(o.err_has("PULSAR_CHANNEL") && !o.err_has("unknown argument"), "{}", o.stderr);
}

// What a skipped night says, as the build host reads it: run-build.sh greps
// the log for "no build tonight:". This runs the real script from a copy of
// the tree whose check.sh is a stub.

#[test]
fn a_skipped_night_prints_the_line_the_build_host_scrapes() {
    let Some(mut s) = setup() else { return };
    s.make_tree();
    s.write_index(AMD64_NOW, ARM64_NOW);
    s.stub_skopeo(AMD64_NOW, INPUT_NOW, INPUT_NOW, "");
    let o = s.night(&[("PULSAR_GATE", "1")]);
    st(&o, 0);
    // Anchored exactly the way run-build.sh anchors it.
    assert!(o.lines().iter().any(|l| l.starts_with("no build tonight: ")), "{}", o.output);
    // a skip is not a build waiting on the boot gate
    assert!(!o.lines().iter().any(|l| l.starts_with("gate: pending")), "{}", o.output);
    // And no version.
    assert!(!o.has("this build is "), "{}", o.output);
}

#[test]
fn a_skipped_night_still_pings_the_healthcheck_and_says_it_built_nothing() {
    let Some(mut s) = setup() else { return };
    s.make_tree();
    s.write_index(AMD64_NOW, ARM64_NOW);
    s.stub_skopeo(AMD64_NOW, INPUT_NOW, INPUT_NOW, "");
    let pings = s.t.p("pings");
    s.t.stub("curl", &format!("#!/usr/bin/env bash\necho \"$*\" >> \"{pings}\"\n"));
    let o = s.night(&[("PULSAR_HEALTHCHECK_URL", "https://hc.example/x")]);
    st(&o, 0);
    assert!(o.lines().iter().any(|l| l.starts_with("no build tonight: ")), "{}", o.output);
    // --data-binary no build in [0-9]+s: base, repo and add-ons unchanged https://hc.example/x$
    let ok = read(&pings).lines().any(|l| {
        let Some(i) = l.find("--data-binary no build in ") else { return false };
        let r = &l[i + 26..];
        let n = r.bytes().take_while(u8::is_ascii_digit).count();
        n > 0 && r[n..] == *"s: base, repo and add-ons unchanged https://hc.example/x"
    });
    assert!(ok, "{}", read(&pings));
}

// A split release: every label the gate reads is off vanilla, so a night whose
// nvidia half failed looked like a base that was already built.

#[test]
fn regression_nvidia_behind_vanilla_builds_even_when_the_base_is_unchanged() {
    let Some(mut s) = setup() else { return };
    s.write_index(AMD64_NOW, ARM64_NOW);
    s.stub_versions("44.20260927.0", "44.20260926.0");
    let o = s.check();
    st(&o, 0);
    assert!(o.err_has("pulsar-nvidia:latest is 44.20260926.0"), "{}", o.stderr);
}

#[test]
fn matching_versions_and_an_unchanged_base_still_skip() {
    let Some(mut s) = setup() else { return };
    s.write_index(AMD64_NOW, ARM64_NOW);
    s.stub_versions("44.20260926.0", "44.20260926.0");
    st(&s.check(), 3);
}

#[test]
fn an_unreadable_nvidia_tag_fails_open_and_builds() {
    let Some(mut s) = setup() else { return };
    s.write_index(AMD64_NOW, ARM64_NOW);
    s.stub_versions("44.20260926.0", "");
    let o = s.check();
    st(&o, 0);
    assert!(o.err_has("unreadable"), "{}", o.stderr);
}

// The repo: the published image records its commit; any change since to a
// path that goes into the image builds.

#[test]
fn regression_a_change_to_the_image_since_the_published_commit_builds() {
    let Some(mut s) = setup() else { return };
    s.make_tree();
    s.write_index(AMD64_NOW, ARM64_NOW);
    s.stub_skopeo(AMD64_NOW, INPUT_NOW, INPUT_NOW, "");
    s.write_file("system_files/motd", "two\n");
    s.tree_commit("a fix");
    let o = s.tree_check();
    st(&o, 0);
    assert!(o.has("image inputs changed since") && o.has("system_files/motd"), "{}", o.output);
}

#[test]
fn a_change_to_the_site_alone_is_not_a_reason_to_build() {
    let Some(mut s) = setup() else { return };
    s.make_tree();
    s.write_index(AMD64_NOW, ARM64_NOW);
    s.stub_skopeo(AMD64_NOW, INPUT_NOW, INPUT_NOW, "");
    s.write_file("site/index.html", "two\n");
    s.write_file("README.md", "notes\n");
    s.tree_commit("site: package changelog");
    let o = s.tree_check();
    st(&o, 3);
    assert!(o.has("no image input changed"), "{}", o.output);
}

#[test]
fn paths_the_image_never_sees_are_not_a_reason_to_build() {
    let Some(mut s) = setup() else { return };
    s.make_tree();
    s.write_index(AMD64_NOW, ARM64_NOW);
    s.stub_skopeo(AMD64_NOW, INPUT_NOW, INPUT_NOW, "");
    s.write_file(".impeccable/notes", "note\n");
    s.write_file(".preview/index.html", "<p>\n");
    s.write_file("docs/guide.md", "doc\n");
    s.write_file("tests/x.bats", "@test\n");
    s.write_file("iso-config.toml", "[iso]\n");
    s.tree_commit("everything but the image");
    let o = s.tree_check();
    st(&o, 3);
    assert!(o.has("no image input changed"), "{}", o.output);
}

#[test]
fn the_release_notes_count_though_the_rest_of_docs_doesn_t_the_image_ships_them() {
    let Some(mut s) = setup() else { return };
    s.make_tree();
    s.write_index(AMD64_NOW, ARM64_NOW);
    s.stub_skopeo(AMD64_NOW, INPUT_NOW, INPUT_NOW, "");
    s.write_file("docs/releases.md", "notes\n");
    s.tree_commit("release notes");
    let o = s.tree_check();
    st(&o, 0);
    assert!(o.has("docs/releases.md"), "{}", o.output);
}

#[test]
fn markdown_inside_the_image_still_counts() {
    let Some(mut s) = setup() else { return };
    s.make_tree();
    s.write_index(AMD64_NOW, ARM64_NOW);
    s.stub_skopeo(AMD64_NOW, INPUT_NOW, INPUT_NOW, "");
    s.write_file("system_files/AGENTS.md", "guide\n");
    s.tree_commit("agents guide");
    let o = s.tree_check();
    st(&o, 0);
    assert!(o.has("system_files/AGENTS.md"), "{}", o.output);
}

#[test]
fn builds_when_the_published_image_records_no_commit() {
    let Some(mut s) = setup() else { return };
    s.make_tree();
    s.write_index(AMD64_NOW, ARM64_NOW);
    s.published_rev = String::new();
    s.stub_skopeo(AMD64_NOW, INPUT_NOW, INPUT_NOW, "");
    let o = s.tree_check();
    st(&o, 0);
    assert!(o.err_has("records no commit"), "{}", o.stderr);
}

#[test]
fn builds_when_the_published_commit_is_not_in_this_checkout() {
    // Also what a manual build from a dirty tree records: <sha>-dirty.
    let Some(mut s) = setup() else { return };
    s.make_tree();
    s.write_index(AMD64_NOW, ARM64_NOW);
    s.published_rev = format!("{}-dirty", s.published_rev);
    s.stub_skopeo(AMD64_NOW, INPUT_NOW, INPUT_NOW, "");
    let o = s.tree_check();
    st(&o, 0);
    assert!(o.err_has("is not in this checkout"), "{}", o.stderr);
}

// The add-ons: what the image installs from outside Fedora.

#[test]
fn regression_an_add_on_that_moved_builds_and_says_which() {
    let Some(s) = setup() else { return };
    s.write_index(AMD64_NOW, ARM64_NOW);
    s.stub_skopeo(AMD64_NOW, INPUT_NOW, INPUT_NOW, "");
    s.stub_dnf5(&ADDONS_LIST.replacen("615.71.09-3", "615.71.10-1", 1));
    let o = s.check();
    st(&o, 0);
    assert!(o.has("add-ons moved") && o.has("xorg-x11-drv-nvidia 3:615.71.10-1.fc44"), "{}", o.output);
}

#[test]
fn unchanged_add_ons_repo_and_base_skip() {
    let Some(s) = setup() else { return };
    s.write_index(AMD64_NOW, ARM64_NOW);
    s.stub_skopeo(AMD64_NOW, INPUT_NOW, INPUT_NOW, "");
    st(&s.check(), 3);
}

#[test]
fn builds_when_the_add_on_repos_cannot_be_read() {
    let Some(s) = setup() else { return };
    s.write_index(AMD64_NOW, ARM64_NOW);
    s.stub_skopeo(AMD64_NOW, INPUT_NOW, INPUT_NOW, "");
    s.stub_dnf5("FAIL");
    let o = s.check();
    st(&o, 0);
    assert!(o.err_has("could not read the add-on repos"), "{}", o.stderr);
}

#[test]
fn a_repo_that_failed_to_load_is_not_an_add_on_update() {
    // dnf drops the packages of a repo it could not load and answers for the
    // rest; hashing the survivors would read as every one of them moving.
    let Some(s) = setup() else { return };
    s.write_index(AMD64_NOW, ARM64_NOW);
    s.stub_skopeo(AMD64_NOW, INPUT_NOW, INPUT_NOW, "");
    let list: Vec<&str> = ADDONS_LIST.lines().filter(|l| !l.starts_with("mise ")).collect();
    s.stub_dnf5(&list.join("\n"));
    let o = s.check();
    st(&o, 0);
    assert!(o.err_has("could not read the add-on repos"), "{}", o.stderr);
}

#[test]
fn builds_when_the_published_image_records_no_add_on_versions() {
    let Some(mut s) = setup() else { return };
    s.write_index(AMD64_NOW, ARM64_NOW);
    s.published_addons = String::new();
    s.stub_skopeo(AMD64_NOW, INPUT_NOW, INPUT_NOW, "");
    let o = s.check();
    st(&o, 0);
    assert!(o.err_has("records no add-on versions"), "{}", o.stderr);
}
