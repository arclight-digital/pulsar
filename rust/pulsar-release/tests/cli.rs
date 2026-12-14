//! The bats cases of tests/next-version.bats, build-*.bats, weekly-iso.bats,
//! nightly-*.bats and publish*.bats, run against the binary under each
//! script's name, with stand-ins for every command it runs. PATH is the
//! stand-in folder and a folder of links to exactly the harmless tools the
//! stand-ins and the port need (bash, coreutils, awk, grep, sed, tar,
//! sort); no podman, no jq, nothing from the host. And no git: the
//! container these run in has none, so a case here either runs a program
//! that asks git nothing, or checks that it stops before it would. The
//! cases that need git's answers are rust/pulsar-tests/tests/release-git.rs,
//! on real git. Each test's files live in a temp folder removed at its end.

include!("support/mod.rs");

fn release_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_pulsar-release"))
}

// =========================================================== next-version

#[test]
fn scheduled_takes_max_plus_1_of_the_series() {
    let sb = nv();
    mixed(&sb);
    let o = sb.run("next-version", &["ghcr.io/example/pulsar"]);
    assert_eq!(o.status, 0);
    assert_eq!(o.out, format!("44.{}.8\n", day()));
    assert!(has(&sb.calls(), "oras [repo] [tags] [ghcr.io/example/pulsar]"));
}

#[test]
fn manual_draws_from_the_same_series() {
    let sb = nv();
    mixed(&sb);
    let o = sb.run("next-version", &["--channel", "manual", "ghcr.io/example/pulsar"]);
    assert_eq!((o.status, o.out), (0, format!("44.{}.8\n", day())));
}

#[test]
fn regression_a_manual_build_carries_no_dev() {
    let sb = nv();
    sb.ans("oras", &format!("printf '%s\\n' latest 44.{}.0\n", day()));
    let o = sb.run("next-version", &["--channel", "manual", "ghcr.io/example/pulsar"]);
    assert_eq!(o.out, format!("44.{}.1\n", day()));
}

#[test]
fn an_old_dev_tag_does_not_raise_the_number() {
    let sb = nv();
    sb.ans("oras", &format!("printf '%s\\n' 44.{d}.1 44.{d}.9-dev\n", d = day()));
    assert_eq!(sb.run("next-version", &["img"]).out, format!("44.{}.2\n", day()));
}

#[test]
fn a_lookup_that_fails_is_fatal_and_prints_no_version() {
    let sb = nv();
    sb.ans("oras", "echo 'Error: unexpected status: 500 Internal Server Error'; exit 1\n");
    let o = sb.run("next-version", &["ghcr.io/example/pulsar"]);
    assert_eq!(o.status, 3);
    assert_eq!(o.out, "");
    assert!(has(&o.err, "refusing to guess"));
    assert!(has(&o.err, "Error: unexpected status: 500 Internal Server Error"));
}

#[test]
fn no_image_is_a_usage_error_and_prints_no_version() {
    let mut sb = nv();
    mixed(&sb);
    sb.set("IMAGE", "ghcr.io/example/pulsar");
    let o = sb.run("next-version", &[]);
    assert_ne!(o.status, 0);
    assert_eq!(o.out, "");
    assert_eq!(o.status, 1);
    assert_eq!(o.err, "next-version: usage: next-version.sh [--fedora N] [--channel scheduled|manual] <image>\n");
    assert_eq!(sb.calls(), "");
}

#[test]
fn with_no_oras_it_stops_as_a_config_error() {
    let sb = nv();
    let o = sb.run_path("next-version", &["img"], &sb.only.to_string_lossy());
    assert_eq!((o.status, o.out.as_str(), o.err.as_str()), (2, "", "next-version: missing: oras\n"));
}

#[test]
fn a_repository_that_does_not_exist_yet_is_the_one_narrow_exception() {
    let sb = nv();
    sb.ans("oras", "echo 'Error: ghcr.io/example/pulsar: NAME_UNKNOWN: repository not found'; exit 1\n");
    let o = sb.run("next-version", &["ghcr.io/example/pulsar"]);
    assert_eq!((o.status, o.out), (0, format!("44.{}.0\n", day())));
    assert!(has(&o.err, "first build"));
}

#[test]
fn an_unknown_channel_is_a_config_error() {
    let sb = nv();
    let o = sb.run("next-version", &["--channel", "nightly", "img"]);
    assert_eq!(o.status, 2);
    assert!(has(&o.err, "unknown channel"));
}

#[test]
fn pulsar_channel_is_honoured_with_no_flag() {
    let mut sb = nv();
    mixed(&sb);
    sb.set("PULSAR_CHANNEL", "manual");
    let o = sb.run("next-version", &["img"]);
    assert_eq!(o.out, format!("44.{}.8\n", day()));
    assert!(has(&o.err, "channel manual"));
}

#[test]
fn fedora_selects_the_release_and_its_own_series() {
    let sb = nv();
    mixed(&sb);
    assert_eq!(sb.run("next-version", &["--fedora", "45", "img"]).out, format!("45.{}.5\n", day()));
}

#[test]
fn next_version_help_prints_the_whole_header() {
    let sb = nv();
    let o = sb.run("next-version", &["--help"]);
    assert_eq!(o.status, 0);
    assert!(has(&o.out, "--channel manual") && has(&o.out, "Uses Fedora's version shape"));
}

#[test]
fn next_version_option_with_no_value_is_a_usage_error() {
    let sb = nv();
    let o = sb.run("next-version", &["--fedora"]);
    assert_eq!((o.status, o.out.as_str(), o.err.as_str()), (1, "", "next-version: --fedora needs a value\n"));
    let o = sb.run("next-version", &["img", "--channel"]);
    assert_eq!((o.status, o.out.as_str(), o.err.as_str()), (1, "", "next-version: --channel needs a value\n"));
    assert_eq!(sb.calls(), "");
}

#[test]
fn a_tag_of_today_that_cannot_be_counted_is_refused_and_a_leading_zero_is_decimal() {
    let sb = nv();
    sb.ans("oras", &format!("printf '%s\\n' 44.{d}.1 44.{d}.99999999999999999999\n", d = day()));
    let o = sb.run("next-version", &["img"]);
    assert_eq!((o.status, o.out.as_str()), (3, ""));
    assert!(has(&o.err, &format!("cannot count the tag 44.{}.99999999999999999999", day())), "{}", o.err);
    sb.ans("oras", &format!("printf '%s\\n' 44.{d}.08 44.{d}.2\n", d = day()));
    assert_eq!(sb.run("next-version", &["img"]).out, format!("44.{}.9\n", day()));
}

// ================================================================== build

#[test]
fn push_refuses_to_move_the_floating_tags_onto_a_dev_version() {
    let sb = build_sb("tags1");
    let o = sb.run("build", &["--version", "44.20260808.0-dev", "--image", "localhost/pulsar", "--push"]);
    assert_eq!(o.status, 2);
    assert!(has(&o.err, "--no-floating-tags") && has(&o.err, "debugging build"));
    assert_eq!(sb.calls().lines().filter(|l| l.starts_with("podman")).count(), 0);
}

#[test]
fn push_accepts_a_dev_version_once_no_floating_tags_is_passed() {
    let sb = build_sb("tags2");
    sb.ans("podman", "echo 'stub podman: no store here' >&2; exit 1\n");
    let w = sb.p("work");
    let o = sb.run(
        "build",
        &["--version", "44.20260808.0-dev", "--image", "localhost/pulsar", "--work", &w, "--push", "--no-floating-tags"],
    );
    assert!(!has(&o.err, "refusing to move"));
    assert!(has(&o.err, "stub podman"));
    assert_eq!(o.status, 1);
}

#[test]
fn push_without_version_is_refused() {
    let sb = build_sb("tags3");
    let o = sb.run("build", &["--image", "localhost/pulsar", "--push"]);
    assert_eq!(o.status, 2);
    assert!(has(&o.err, "--push requires --version"));
}

#[test]
fn build_help_prints_the_whole_header() {
    let sb = build_sb("tags4");
    let o = sb.run("build", &["--help"]);
    assert_eq!(o.status, 0);
    assert!(has(&o.out, "--no-floating-tags") && has(&o.out, "--allow-existing-version"));
}

#[test]
fn a_missing_tool_is_named() {
    let sb = build_sb("tools");
    sb.unstand("skopeo");
    let o = sb.run("build", &["--work", &sb.p("work")]);
    assert_eq!((o.status, o.err.as_str()), (2, "build: missing: skopeo\n"));
}

#[test]
fn a_build_refuses_to_start_on_a_filesystem_that_cannot_hold_it() {
    let mut sb = build_sb("space1");
    sb.set("PULSAR_MIN_FREE_GB", "1000000000");
    let o = sb.run("build", &["--work", &sb.p("work")]);
    assert_eq!(o.status, 2);
    assert!(has(&o.err, "refusing to start a build"));
    assert!(has(&o.err, "PULSAR_MIN_FREE_GB") && has(&o.err, "podman image prune"));
    // the check runs before anything expensive
    assert!(!has(&o.out, "rendering wallpapers"));
    assert!(!has(&sb.calls(), "python3"));
}

#[test]
fn the_wallpapers_are_rendered_by_the_checkouts_programs_before_the_build() {
    // scripts/render-wallpapers, then scripts/render-theme-wallpapers (the
    // Rust renderers' entries), and no python3 at all: not on a .py, and no
    // probe for moderngl first (python3 is a stand-in here, so a call shows)
    let mut sb = build_sb("walls");
    sb.set("PULSAR_MIN_FREE_GB", "0");
    sb.set("BUILD_RC", "1");
    sb.sib(&["render-wallpapers", "render-theme-wallpapers"]);
    let o = sb.run("build", &["--work", &sb.p("work")]);
    assert_eq!(o.status, 1, "{}", o.err);
    let c = sb.calls();
    let order: Vec<&str> = c
        .lines()
        .filter(|l| l.starts_with("python3") || l.starts_with("render-") || l.starts_with("podman [build]"))
        .collect();
    assert!(order.len() >= 3, "{c}");
    assert!(order[0].starts_with("render-wallpapers @"), "{c}");
    assert!(order[1].starts_with("render-theme-wallpapers @"), "{c}");
    assert!(order[2].starts_with("podman [build]"), "{c}");
    assert!(!has(&c, "python3"), "{c}");
    assert!(!has(&c, ".py"), "{c}");
}

#[test]
fn a_theme_render_that_fails_stops_the_build_before_podman_build() {
    let mut sb = build_sb("walls2");
    sb.set("PULSAR_MIN_FREE_GB", "0");
    sb.sib(&["render-wallpapers", "render-theme-wallpapers"]);
    sb.ans("render-theme-wallpapers", "exit 3\n");
    let o = sb.run("build", &["--work", &sb.p("work")]);
    assert_eq!(o.status, 3, "{}", o.err);
    assert!(has(&o.out, "rendering theme wallpapers"), "{}", o.out);
    assert!(!has(&sb.calls(), "podman [build]"), "{}", sb.calls());
}

#[test]
fn the_free_space_is_in_the_log_and_the_build_goes_on() {
    let mut sb = build_sb("space2");
    sb.set("PULSAR_MIN_FREE_GB", "1");
    sb.set("BUILD_RC", "1");
    let o = sb.run("build", &["--work", &sb.p("work"), "--no-wallpapers"]);
    assert!(has(&o.out, "GB free") && has(&o.out, &sb.p("store")));
    assert_eq!(o.status, 1);
    assert!(has(&sb.calls(), "podman [build]"));
}

#[test]
fn min_free_gb_0_turns_the_check_off_and_says_so() {
    let mut sb = build_sb("space3");
    sb.set("PULSAR_MIN_FREE_GB", "0");
    sb.set("BUILD_RC", "1");
    let o = sb.run("build", &["--work", &sb.p("work"), "--no-wallpapers"]);
    assert!(has(&o.err, "not checking free space"));
    assert!(has(&sb.calls(), "podman [build]"));
}

#[test]
fn free_space_is_what_a_package_manager_may_use() {
    let mut sb = build_sb("space4");
    sb.stand(&["df"]);
    sb.ans(
        "df",
        "printf '%s\\n' 'Filesystem 1024-blocks      Used Available Capacity Mounted on'\n\
         printf '%s\\n' '/dev/sda     262144000 249036800         0     100% /var/mnt'\n",
    );
    sb.set("PULSAR_MIN_FREE_GB", "10");
    let o = sb.run("build", &["--work", &sb.p("work"), "--no-wallpapers"]);
    assert_eq!(o.status, 2);
    assert!(has(&o.out, "0 GB free (/var/mnt)"));
    assert!(has(&o.err, "refusing to start a build"));
}

#[test]
fn a_df_that_fails_ends_the_build_quietly() {
    let mut sb = build_sb("space5");
    sb.stand(&["df"]);
    sb.ans("df", "exit 1\n");
    sb.set("PULSAR_MIN_FREE_GB", "10");
    let o = sb.run("build", &["--work", &sb.p("work"), "--no-wallpapers"]);
    assert_eq!(o.status, 1);
    assert!(o.err.starts_with("build: df could not read the free space of "), "{}", o.err);
    assert!(!sb.calls().contains("podman [build]"));
}

#[test]
fn a_pushed_build_pushes_the_base_first_and_names_its_digest() {
    let mut sb = build_sb("base1");
    sb.set("PULSAR_MIN_FREE_GB", "0");
    sb.ans(
        "skopeo",
        r#"while [ $# -gt 0 ]; do [ "$1" = --digestfile ] && echo sha256:feed > "$2"; shift; done"#,
    );
    sb.ans(
        "podman",
        r#"case "$1" in info) echo "${S}/store" ;; build) exit 0 ;; *) exit 1 ;; esac"#,
    );
    let _ = sb.run(
        "build",
        &["--version", "45.20261201.7", "--image", "ghcr.io/example/pulsar", "--work", &sb.p("work"), "--push", "--no-wallpapers"],
    );
    let c = sb.calls();
    let base = c.find("[--target] [base]").unwrap();
    let push = c
        .find("skopeo [copy] [--digestfile]")
        .filter(|_| has(&c, "[containers-storage:localhost/pulsar-base-build:45.20261201.7] [docker://ghcr.io/example/pulsar-base:45.20261201.7]"))
        .unwrap();
    let fin = c.find("[BASE=localhost/pulsar-base-build:45.20261201.7]").unwrap();
    assert!(base < push && push < fin);
    let fin_line = c[..fin].rsplit('\n').next().unwrap().to_string() + &c[fin..].split('\n').next().unwrap();
    assert!(has(&fin_line, "[--label] [digital.arclight.pulsar.base-image=ghcr.io/example/pulsar-base@sha256:feed]"));
    assert!(has(&fin_line, "[--pull=never]"));
    assert!(has(&c, "org.opencontainers.image.description=Build input for Pulsar"));
    let rechunk = c.lines().find(|l| has(l, "build-chunked-oci")).unwrap();
    assert!(has(rechunk, "[digital.arclight.pulsar.base-image=ghcr.io/example/pulsar-base@sha256:feed]"));
    assert!(has(rechunk, "org.opencontainers.image.description=Pulsar: an image-based"));
}

#[test]
fn an_unpushed_build_builds_on_its_base_and_pushes_and_names_nothing() {
    let mut sb = build_sb("base2");
    sb.set("PULSAR_MIN_FREE_GB", "0");
    sb.ans("podman", r#"case "$1" in info) echo "${S}/store" ;; build) exit 0 ;; *) exit 1 ;; esac"#);
    let o = sb.run("build", &["--image", "localhost/pulsar", "--work", &sb.p("work"), "--no-wallpapers"]);
    let c = sb.calls();
    assert!(has(&c, "[--build-arg] [BASE=localhost/pulsar-base-build:local]"));
    assert!(!has(&c, "pulsar-base:") && !has(&c, "digital.arclight.pulsar.base-image"));
    // no signer: nvidia's config error. 2, or 1 when vanilla's ship had
    // already finished (the original's EXIT trap's kill then fails under
    // set -e): a race in the original, kept
    assert!(has(&o.err, "nvidia needs --signer-url"));
    assert!(o.status == 1 || o.status == 2);
}

/// The nvidia image is built on the vanilla image this run just built and
/// tagged, never on one podman pulls: with Containerfile.nvidia's rust stage
/// in front, podman pulled <image>:<fedora> from the registry (the last
/// vanilla published), and 45.20261204.0 and .1 built nvidia on yesterday's
/// userland and held it back.
#[test]
fn the_nvidia_image_is_built_on_the_vanilla_just_built_never_a_pulled_one() {
    let sb = release_sb("relpull");
    let o = release(&sb, &[]);
    assert_eq!(o.status, 0, "{}", o.err);
    let c = sb.calls();
    let nv = c.lines().find(|l| has(l, "Containerfile.nvidia") && has(l, "[build]")).unwrap_or_else(|| panic!("no nvidia build in {c}"));
    assert!(has(nv, "[--pull=never]"), "{nv}");
    assert!(has(nv, "[BASE_IMAGE=ghcr.io/arclight-digital/pulsar]"), "{nv}");
}

#[test]
fn both_version_tags_are_pushed_before_either_floating_tag_moves() {
    let sb = release_sb("rel1");
    let o = release(&sb, &[]);
    assert_eq!(o.status, 0, "{}", o.err);
    let ev = events(&sb);
    let v = line_of(&ev, "copy ghcr.io/arclight-digital/pulsar:44.20260927.0");
    let n = line_of(&ev, "copy ghcr.io/arclight-digital/pulsar-nvidia:44.20260927.0");
    let f = ev.iter().position(|l| l.ends_with(":latest") || l.ends_with(":44")).unwrap();
    assert!(f > v && f > n);
    for t in ["pulsar:latest", "pulsar-nvidia:latest", "pulsar:44", "pulsar-nvidia:44"] {
        line_of(&ev, &format!("copy ghcr.io/arclight-digital/{t}"));
    }
    // vanilla's log printed whole
    assert!(has(&o.out, "vanilla checks and push, which ran alongside the nvidia build:"));
    assert!(has(&o.out, "chunked vanilla content confirmed: 44.20260927.0"));
    assert!(has(&o.out, "chunked vanilla: 1 layers"));
    // the rechunks never overlap anything
    assert!(line_of(&ev, "rechunk vanilla") < line_of(&ev, "build nvidia start"));
    assert!(line_of(&ev, "copy ghcr.io/arclight-digital/pulsar:44.20260927.0") < line_of(&ev, "rechunk nvidia"));
}

#[test]
fn regression_an_nvidia_build_that_fails_holds_nvidia_back_alone() {
    let mut sb = release_sb("rel2");
    sb.set("FAIL_NVIDIA_BUILD", "yes");
    let o = release(&sb, &[]);
    assert_held(&sb, &o, "the nvidia image did not build");
    assert!(!events(&sb).iter().any(|l| l == "rechunk nvidia" || l == "build nvidia done"));
}

#[test]
fn an_nvidia_push_that_fails_holds_nvidia_back_too() {
    let mut sb = release_sb("rel3");
    sb.set("FAIL_NVIDIA_PUSH", "yes");
    let o = release(&sb, &[]);
    assert_held(&sb, &o, "the nvidia image failed its checks or its upload");
}

#[test]
fn an_earlier_runs_nvidia_digest_and_hold_are_gone_before_anything_is_built() {
    let sb = release_sb("rel4");
    std::fs::create_dir_all(sb.dir.join("work")).unwrap();
    std::fs::write(sb.dir.join("work/digest-nvidia"), "sha256:yesterday\n").unwrap();
    std::fs::write(sb.dir.join("work/nvidia-held"), "an old reason\n").unwrap();
    let o = release(&sb, &[]);
    assert_eq!(o.status, 0);
    assert!(!sb.dir.join("work/nvidia-held").exists());
}

#[test]
fn asked_for_nvidia_alone_its_failure_is_the_run_failing() {
    let mut sb = release_sb("rel5");
    sb.set("FAIL_NVIDIA_BUILD", "yes");
    let o = release(&sb, &["--variant", "nvidia"]);
    assert!(o.status != 0 && o.status != 4);
    assert!(!sb.dir.join("work/nvidia-held").exists());
    assert!(!events(&sb).iter().any(|l| l.ends_with(":latest")));
}

#[test]
fn a_vanilla_push_that_fails_moves_no_floating_tag_either() {
    let mut sb = release_sb("rel6");
    sb.set("FAIL_VANILLA_PUSH", "yes");
    let o = release(&sb, &[]);
    assert_ne!(o.status, 0);
    assert!(has(&o.err, "vanilla failed its checks or its push"));
    assert!(!events(&sb).iter().any(|l| l.ends_with(":latest") || l.ends_with(":44")));
}

#[test]
fn no_floating_tags_pushes_version_tags_and_moves_nothing() {
    let sb = release_sb("rel7");
    assert_eq!(release(&sb, &["--no-floating-tags"]).status, 0);
    let ev = events(&sb);
    line_of(&ev, "copy ghcr.io/arclight-digital/pulsar-nvidia:44.20260927.0");
    assert!(!ev.iter().any(|l| l.ends_with(":latest") || l.ends_with(":44")));
}

#[test]
fn promote_only_moves_both_floating_tags_and_builds_nothing() {
    let sb = release_sb("rel8");
    assert_eq!(release(&sb, &["--no-floating-tags"]).status, 0);
    std::fs::write(sb.dir.join("events"), "").unwrap();
    let o = promote_only(&sb, &["--version", "44.20260927.0"]);
    assert_eq!(o.status, 0, "{}", o.err);
    let ev = events(&sb);
    for t in ["pulsar:latest", "pulsar:44", "pulsar-nvidia:latest", "pulsar-nvidia:44"] {
        line_of(&ev, &format!("copy ghcr.io/arclight-digital/{t}"));
    }
    assert!(!ev.iter().any(|l| l.starts_with("build") || l.starts_with("rechunk") || l.ends_with("44.20260927.0")));
}

#[test]
fn promote_only_refuses_a_layout_that_is_not_the_version_asked_for() {
    let sb = release_sb("rel9");
    release(&sb, &["--no-floating-tags"]);
    std::fs::write(sb.dir.join("events"), "").unwrap();
    let o = promote_only(&sb, &["--version", "44.20260928.0"]);
    assert_ne!(o.status, 0);
    assert!(events(&sb).iter().all(|l| !l.starts_with("copy")));
}

#[test]
fn promote_only_refuses_a_layout_that_is_not_the_digest_that_was_gated() {
    let sb = release_sb("rel10");
    release(&sb, &["--no-floating-tags"]);
    std::fs::write(sb.dir.join("events"), "").unwrap();
    std::fs::write(sb.dir.join("work/digest-nvidia"), format!("sha256:{}\n", "0".repeat(64))).unwrap();
    let o = promote_only(&sb, &["--version", "44.20260927.0"]);
    assert_ne!(o.status, 0);
    assert!(has(&o.err, "what was pushed and gated"));
    assert!(events(&sb).iter().all(|l| !l.starts_with("copy")));
}

#[test]
fn promote_only_with_nothing_built_refuses() {
    let sb = release_sb("rel11");
    let o = promote_only(&sb, &["--version", "44.20260927.0"]);
    assert_ne!(o.status, 0);
    assert!(has(&o.err, "nothing was built here to promote"));
}

#[test]
fn promote_only_with_no_floating_tags_moves_nothing() {
    let sb = release_sb("rel12");
    release(&sb, &["--no-floating-tags"]);
    std::fs::write(sb.dir.join("events"), "").unwrap();
    assert_eq!(promote_only(&sb, &["--version", "44.20260927.0", "--no-floating-tags"]).status, 0);
    assert!(events(&sb).iter().all(|l| !l.starts_with("copy")));
}

#[test]
fn promote_only_after_a_held_back_nvidia_promotes_vanilla_alone() {
    let mut sb = release_sb("rel13");
    sb.set("FAIL_NVIDIA_BUILD", "yes");
    assert_eq!(release(&sb, &["--no-floating-tags"]).status, 4);
    std::fs::write(sb.dir.join("events"), "").unwrap();
    let o = promote_only(&sb, &["--version", "44.20260927.0"]);
    assert_eq!(o.status, 0);
    line_of(&events(&sb), "copy ghcr.io/arclight-digital/pulsar:latest");
    assert!(!events(&sb).iter().any(|l| has(l, "pulsar-nvidia:")));
    assert!(has(&o.out, "promoting vanilla alone"));
}

#[test]
fn promote_only_requires_version() {
    let sb = release_sb("rel14");
    assert_eq!(promote_only(&sb, &[]).status, 2);
}

#[test]
fn the_version_tag_that_exists_is_not_overwritten() {
    let sb = release_sb("rel15");
    sb.ans(
        "skopeo2",
        "",
    );
    // the registry answers for the version tag: it is taken
    let body = std::fs::read_to_string(sb.ans.join("skopeo")).unwrap().replace(
        r#"*--raw*) echo "manifest unknown"; exit 1 ;;"#,
        r#"*--raw*) echo '{"schemaVersion":2}'; exit 0 ;;"#,
    );
    sb.ans("skopeo", &body);
    let o = release(&sb, &["--variant", "vanilla"]);
    assert_eq!(o.status, 1);
    assert!(has(&o.err, "already exists in the registry"));
    assert!(has(&o.err, "refusing to publish ghcr.io/arclight-digital/pulsar:44.20260927.0"));
}

// ================================================================= weekly

#[test]
fn iso_kind_anaconda_is_the_fallback_and_installs_nothing() {
    let mut sb = weekly_sb("wk2");
    sb.set("PULSAR_ISO_KIND", "anaconda");
    assert_eq!(sb.run("weekly", &[]).status, 0);
    assert!(!has(&sb.calls(), "\ndnf"));
    assert_eq!(isos(&sb).iter().filter(|l| l.starts_with("build-iso.sh [--kind] [anaconda]")).count(), 2);
}

#[test]
fn an_unknown_iso_kind_builds_nothing() {
    let mut sb = weekly_sb("wk3");
    sb.set("PULSAR_ISO_KIND", "live");
    assert_eq!(sb.run("weekly", &[]).status, 2);
    assert!(isos(&sb).is_empty());
}

#[test]
fn a_manual_week_still_publishes_nothing() {
    let mut sb = weekly_sb("wk4");
    sb.set("PULSAR_CHANNEL", "manual");
    assert_eq!(sb.run("weekly", &[]).status, 0);
    assert_eq!(isos(&sb).len(), 2);
    assert!(!has(&sb.calls(), "--push"));
}

#[test]
fn the_disk_is_reclaimed_after_each_variant() {
    let sb = weekly_sb("wk5");
    sb.ans(
        "build-iso.sh",
        r#"for d in iso store; do [ ! -e "${PULSAR_ISO_WORK}/${d}" ] || echo "left behind: ${d}" >> "${CALLS}"; done
mkdir -p "${PULSAR_ISO_WORK}/iso" "${PULSAR_ISO_WORK}/store""#,
    );
    assert_eq!(sb.run("weekly", &[]).status, 0);
    let seq: Vec<String> = sb
        .calls()
        .lines()
        .filter(|l| l.starts_with("build-iso") || l.starts_with("podman") || l.starts_with("left"))
        .map(|l| l.split(" @").next().unwrap().split(" [--image]").next().unwrap().to_string())
        .collect();
    assert_eq!(
        seq,
        [
            "build-iso.sh [--kind] [installer] [--variant] [vanilla]",
            "podman [image] [prune] [--all] [--force]",
            "build-iso.sh [--kind] [installer] [--variant] [nvidia]",
            "podman [image] [prune] [--all] [--force]"
        ]
    );
    assert!(!sb.dir.join("work/iso").exists() && !sb.dir.join("work/store").exists());
}

#[test]
fn weekly_image_and_image_nvidia_are_required_before_anything_runs() {
    let mut sb = weekly_sb("wk6");
    sb.unset("IMAGE_NVIDIA");
    let o = sb.run("weekly", &[]);
    assert_ne!(o.status, 0);
    assert!(has(&o.err, "IMAGE_NVIDIA is not set"));
    sb.unset("IMAGE");
    let o = sb.run("weekly", &[]);
    assert!(has(&o.err, "IMAGE is not set"));
    assert_eq!(sb.calls(), "");
}

#[test]
fn weekly_an_unset_or_unknown_channel_builds_nothing() {
    let mut sb = weekly_sb("wk7");
    sb.unset("PULSAR_CHANNEL");
    let o = sb.run("weekly", &[]);
    assert_eq!(o.status, 2);
    assert!(has(&o.err, "set PULSAR_CHANNEL=scheduled|manual in /etc/pulsar/build.env."));
    sb.set("PULSAR_CHANNEL", "weekly");
    let o = sb.run("weekly", &[]);
    assert_eq!((o.status, o.err.as_str()), (2, "weekly: PULSAR_CHANNEL=weekly is not scheduled or manual\n"));
    assert_eq!(sb.calls(), "");
}

#[test]
fn with_no_home_and_no_passwd_entry_the_week_stops() {
    let sb = weekly_sb("wk8");
    sb.stand(&["getent"]);
    sb.ans("getent", "exit 2\n");
    let mut c = Command::new(sb.tree.join("scripts/weekly.sh"));
    c.env_clear().env("PATH", sb.path()).env("CALLS", &sb.calls).env("ANS", &sb.ans);
    let o = retry_busy(|| c.output());
    assert_eq!(o.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&o.stderr).contains("no $HOME and no passwd entry for uid"));
}

#[test]
fn with_no_home_the_week_takes_it_from_the_passwd_entry() {
    let mut sb = weekly_sb("wk9");
    sb.stand(&["getent"]);
    sb.ans("getent", "echo 'u:x:1:1::/home/from-passwd:/bin/bash'\n");
    sb.ans("build-iso.sh", r#"echo "HOME=${HOME:-<unset>}" >> "${CALLS}""#);
    sb.set("PULSAR_ISO_KIND", "anaconda");
    let mut c = Command::new(sb.tree.join("scripts/weekly.sh"));
    c.env_clear().env("PATH", sb.path()).env("CALLS", &sb.calls).env("ANS", &sb.ans);
    for (k, v) in &sb.env {
        c.env(k, v);
    }
    let o = retry_busy(|| c.output());
    assert_eq!(o.status.code(), Some(0), "{}", String::from_utf8_lossy(&o.stderr));
    assert_eq!(sb.calls().lines().filter(|l| *l == "HOME=/home/from-passwd").count(), 2);
}

#[test]
fn the_weekly_lets_the_installer_build_go_permissive() {
    let sb = weekly_sb("wk10");
    sb.ans("build-iso.sh", r#"echo "permissive=${PULSAR_ISO_PERMISSIVE:-}" >> "${CALLS}""#);
    sb.stand(&["image-builder"]);
    assert_eq!(sb.run("weekly", &[]).status, 0);
    assert_eq!(sb.calls().lines().filter(|l| *l == "permissive=1").count(), 2);
}

#[test]
fn weekly_the_signer_is_required() {
    let mut sb = weekly_sb("wk11");
    sb.stand(&["image-builder"]);
    sb.unset("PULSAR_SIGNER_CA_FILE");
    let o = sb.run("weekly", &[]);
    assert_eq!(o.status, 1);
    assert!(o.err.ends_with("weekly: PULSAR_SIGNER_CA_FILE is not set\n"), "{}", o.err);
    assert!(isos(&sb).is_empty());
}

#[test]
fn a_disk_that_cannot_be_reclaimed_between_the_variants_stops_the_week() {
    // What cannot be removed ends the run before the second variant is
    // built and pushed. /proc/version cannot be removed by anybody, root
    // included.
    let mut sb = weekly_sb("wk12");
    sb.set("PULSAR_IMAGE_BUILDER_STORE", "/proc/version");
    sb.stand(&["image-builder"]);
    let o = sb.run("weekly", &[]);
    assert_eq!(o.status, 1, "{}", o.err);
    assert!(o.err.contains("weekly: could not remove /proc/version to reclaim the disk: "), "{}", o.err);
    assert_eq!(isos(&sb).len(), 1);
    assert_eq!(sb.calls().lines().filter(|l| l.starts_with("podman [image] [prune]")).count(), 1);
    assert!(!has(&o.out, "pulsar weekly ISO build finished"));
}

#[test]
fn the_week_says_when_it_started_and_how_long_it_took() {
    let sb = weekly_sb("wk14");
    let before = chrono::Utc::now().timestamp();
    let o = sb.run("weekly", &[]);
    let after = chrono::Utc::now().timestamp();
    assert_eq!(o.status, 0, "{}", o.err);
    let first = o.out.lines().next().unwrap();
    let stamp = first.strip_prefix("pulsar weekly ISO build starting ").and_then(|l| l.strip_suffix(" (scheduled)")).unwrap();
    assert!(stamp.ends_with("+00:00"), "{stamp}");
    let t = chrono::DateTime::parse_from_rfc3339(stamp).unwrap().timestamp();
    assert!((before..=after).contains(&t), "{stamp}");
    let took = o.out.lines().last().unwrap().strip_prefix("pulsar weekly ISO build finished in ").and_then(|l| l.strip_suffix('s')).unwrap();
    assert!(took.parse::<i64>().unwrap() <= after - before + 1, "{took}");
}

// ================================================================ nightly

#[test]
fn builds_when_the_arch_instance_moved() {
    let mut sb = gate_sb("g2");
    write_index(&sb, AMD64_NEW, ARM64_NOW);
    sb.set("PUB_DIGEST", AMD64_NOW);
    let o = check(&sb);
    assert_eq!(o.status, 0);
    assert!(has(&o.out, "would build") && has(&o.out, AMD64_NOW) && has(&o.out, AMD64_NEW));
}

#[test]
fn builds_when_the_base_cannot_be_resolved() {
    let mut sb = gate_sb("g5");
    sb.set("PUB_DIGEST", AMD64_NOW);
    let o = check(&sb);
    assert_eq!(o.status, 0);
    assert!(has(&o.err, "could not resolve"));
}

#[test]
fn builds_when_the_published_image_records_no_base_digest() {
    let sb = gate_sb("g6");
    write_index(&sb, AMD64_NOW, ARM64_NOW);
    let o = check(&sb);
    assert_eq!(o.status, 0);
    assert!(has(&o.err, "records no base digest"));
}

#[test]
fn builds_when_there_is_no_skopeo_to_ask_with() {
    let mut sb = gate_sb("g7");
    write_index(&sb, AMD64_NOW, ARM64_NOW);
    sb.set("PUB_DIGEST", AMD64_NOW);
    sb.unstand("skopeo");
    let o = check(&sb);
    assert_eq!(o.status, 0);
    assert!(has(&o.err, "no skopeo"));
}

#[test]
fn force_build_and_manual_are_not_gated() {
    let mut sb = gate_sb("g8");
    write_index(&sb, AMD64_NOW, ARM64_NOW);
    sb.set("PUB_DIGEST", AMD64_NOW);
    sb.set("PULSAR_FORCE_BUILD", "yes");
    assert_eq!(check(&sb).status, 0);
    sb.unset("PULSAR_FORCE_BUILD");
    sb.set("PULSAR_CHANNEL", "manual");
    let o = check(&sb);
    assert_eq!(o.status, 0);
    assert!(has(&o.out, "not gated"));
}

#[test]
fn a_rebuilt_base_that_resolved_different_packages_builds() {
    let mut sb = gate_sb("g10");
    write_index(&sb, AMD64_NEW, ARM64_NOW);
    sb.set("PUB_DIGEST", AMD64_NOW);
    sb.set("PUB_INPUT", INPUT_NOW);
    sb.set("BASE_INPUT", INPUT_NEW);
    let o = check(&sb);
    assert_eq!(o.status, 0);
    assert!(has(&o.out, &format!("{INPUT_NOW} -> {INPUT_NEW}")));
}

#[test]
fn builds_when_the_base_carries_no_input_hash() {
    let mut sb = gate_sb("g12");
    write_index(&sb, AMD64_NEW, ARM64_NOW);
    sb.set("PUB_DIGEST", AMD64_NOW);
    sb.set("PUB_INPUT", INPUT_NOW);
    let o = check(&sb);
    assert_eq!(o.status, 0);
    assert!(has(&o.out, "<unreadable>"));
}

#[test]
fn regression_nvidia_behind_vanilla_builds_even_when_the_base_is_unchanged() {
    let mut sb = gate_sb("g13");
    write_index(&sb, AMD64_NOW, ARM64_NOW);
    sb.set("PUB_DIGEST", AMD64_NOW);
    sb.set("PUB_VERSION", "44.20260927.0");
    sb.set("NV_VERSION", "44.20260926.0");
    let o = check(&sb);
    assert_eq!(o.status, 0);
    assert!(has(&o.err, "pulsar-nvidia:latest is 44.20260926.0"));
    sb.unset("NV_VERSION");
    let o = check(&sb);
    assert!(has(&o.err, "unreadable"));
}

#[test]
fn builds_when_there_is_no_git_to_say_the_published_commit_is_here() {
    let mut sb = gate_sb("g17");
    write_index(&sb, AMD64_NOW, ARM64_NOW);
    sb.set("PUB_DIGEST", AMD64_NOW);
    let o = check(&sb);
    assert_eq!(o.status, 0);
    assert!(has(&o.err, "the published commit abc is not in this checkout"));
}

#[test]
fn a_next_version_that_names_no_version_ends_the_night_before_anything_is_built() {
    for (i, answer) in ["", "echo", "echo '44.20260927.0 extra'", "printf '44.1\\n44.2\\n'"].into_iter().enumerate() {
        let sb = night_sb(&format!("nover{i}"));
        sb.ans("next-version.sh", &format!("{answer}\n"));
        let o = sb.run("nightly", &[]);
        assert_eq!(o.status, 1, "{answer}");
        assert!(has(&o.err, "nightly: next-version.sh gave no version"), "{answer}: {}", o.err);
        assert!(!has(&o.out, "this build is"), "{answer}");
        let c = sb.calls();
        assert!(called(&c, "build.sh").is_empty() && called(&c, "publish.sh").is_empty(), "{answer}: {c}");
    }
}

#[test]
fn manual_is_refused_rather_than_swallowed() {
    let sb = gate_sb("a1");
    let o = sb.run("nightly", &["--manual"]);
    assert_eq!(o.status, 2);
    assert!(has(&o.err, "there is no --manual flag") && has(&o.err, "PULSAR_CHANNEL=manual scripts/nightly.sh"));
    assert!(has(&o.err, "spawn-builder.sh --manual"));
    let o = sb.run("nightly", &["--base-heck"]);
    assert_eq!(o.status, 2);
    assert!(has(&o.err, "unknown argument: --base-heck"));
    let o = sb.run("nightly", &["--base-check", "--manual"]);
    assert!(has(&o.err, "at most one argument"));
    assert_eq!(sb.calls(), "");
}

#[test]
fn an_unset_or_unknown_channel_says_where_to_set_it() {
    let mut sb = gate_sb("a2");
    sb.unset("PULSAR_CHANNEL");
    let o = sb.run("nightly", &["--base-check"]);
    assert_eq!(o.status, 2);
    assert!(has(&o.err, "set PULSAR_CHANNEL=scheduled|manual in /etc/pulsar/build.env."));
    sb.set("PULSAR_CHANNEL", "nightly");
    let o = sb.run("nightly", &["--base-check"]);
    assert_eq!(o.err, "nightly: PULSAR_CHANNEL=nightly is not scheduled or manual\n");
}

#[test]
fn nothing_configured_checks_nothing_and_says_so() {
    let sb = preflight_sb("p1");
    let o = sb.run("nightly", &["--preflight"]);
    assert_eq!(o.status, 0);
    assert!(has(&o.out, "signer: not configured here"));
    assert!(has(&o.out, "ghcr.io token: no REGISTRY_AUTH_FILE login here; not checked"));
    assert!(has(&o.out, "site commit token: not configured here"));
    assert!(!has(&sb.calls(), "curl"));
}

#[test]
fn everything_usable_passes_and_no_token_rides_in_an_argument() {
    let mut sb = preflight_sb("p2");
    all_creds(&mut sb);
    let o = sb.run("nightly", &["--preflight"]);
    assert_eq!(o.status, 0, "{}", o.err);
    assert!(has(&o.out, "signer: answers") && has(&o.out, "ghcr.io push token: usable"));
    assert!(has(&o.out, "site commit token: usable, no expiry"));
    let c = sb.calls();
    assert!(!has(&c, "ARG:") && !has(&c, "sekrit-signer]"));
    assert!(has(&c, "REQ https://10.0.0.5:8443/cert Authorization: Bearer sekrit-signer"));
    assert!(has(&c, "REQ https://api.github.com/user Authorization: token sekrit-ghcr"));
    assert!(has(&c, "REQ https://api.github.com/repos/arclight-digital/pulsar-site Authorization: token sekrit-git"));
}

#[test]
fn regression_a_signer_that_does_not_answer_fails_the_night() {
    let mut sb = preflight_sb("p3");
    all_creds(&mut sb);
    sb.set("SIGNER_OK", "no");
    let o = sb.run("nightly", &["--preflight"]);
    assert_eq!(o.status, 1);
    assert!(has(&o.err, "did not answer /cert"));
}

#[test]
fn regression_an_expired_site_token_fails() {
    let mut sb = preflight_sb("p4");
    sb.set("PULSAR_GIT_TOKEN_FILE", &sb.p("git.token"));
    sb.set("GH_CODE", "401");
    let o = sb.run("nightly", &["--preflight"]);
    assert_eq!(o.status, 1);
    assert!(has(&o.err, "GitHub rejects the site commit token (401)"));
}

#[test]
fn a_site_token_that_cannot_push_is_refused() {
    let mut sb = preflight_sb("p5");
    sb.set("PULSAR_GIT_TOKEN_FILE", &sb.p("git.token"));
    sb.set("GH_PUSH", "false");
    let o = sb.run("nightly", &["--preflight"]);
    assert_eq!(o.status, 1);
    assert!(has(&o.err, "cannot push to arclight-digital/pulsar-site"));
}

#[test]
fn a_registry_token_without_write_packages_is_refused() {
    let mut sb = preflight_sb("p6");
    sb.set("REGISTRY_AUTH_FILE", &sb.p("auth.json"));
    sb.set("GH_SCOPES", "read:packages");
    let o = sb.run("nightly", &["--preflight"]);
    assert_eq!(o.status, 1);
    assert!(has(&o.err, "lacks write:packages"));
}

#[test]
fn a_token_near_its_expiry_is_named_and_still_passes() {
    let mut sb = preflight_sb("p7");
    sb.set("PULSAR_GIT_TOKEN_FILE", &sb.p("git.token"));
    sb.set("GH_EXPIRY", &(chrono::Utc::now() + chrono::TimeDelta::days(5)).format("%Y-%m-%d 23:59:59 UTC").to_string());
    let o = sb.run("nightly", &["--preflight"]);
    assert_eq!(o.status, 0);
    assert!(has(&o.err, "site commit token expires in") && has(&o.err, "renew it"));
    sb.set("GH_EXPIRY", &(chrono::Utc::now() + chrono::TimeDelta::days(200)).format("%Y-%m-%d 00:00:00 UTC").to_string());
    let o = sb.run("nightly", &["--preflight"]);
    assert!(!has(&o.err, "WARNING"));
}

#[test]
fn github_being_unreachable_is_a_warning() {
    let mut sb = preflight_sb("p8");
    sb.set("PULSAR_GIT_TOKEN_FILE", &sb.p("git.token"));
    sb.ans("curl", "exit 6\n");
    let o = sb.run("nightly", &["--preflight"]);
    assert_eq!(o.status, 0);
    assert!(has(&o.err, "could not reach api.github.com"));
}

#[test]
fn a_gated_night_pushes_version_tags_stages_and_says_it_is_pending() {
    let mut sb = night_sb("n1");
    sb.set("PULSAR_GATE", "1");
    sb.set("PULSAR_HEALTHCHECK_URL", "https://hc.example/x");
    let o = sb.run("nightly", &[]);
    assert_eq!(o.status, 0, "{}", o.err);
    assert!(o.out.lines().any(|l| l == "this build is 44.20260927.0"));
    let c = sb.calls();
    assert!(has(called(&c, "build.sh")[0], "[--no-floating-tags]"));
    let p = called(&c, "publish.sh")[0];
    assert!(has(p, "[--stage]") && has(p, "[--prev-digest] [sha256:1111]"));
    let last: Vec<&str> = o.out.lines().rev().take(2).collect();
    assert_eq!(last, ["gate: pending 44.20260927.0", "gate: handoff 44.20260927.0"]);
    assert!(called(&c, "curl").is_empty());
}

#[test]
fn an_ungated_night_hands_build_and_publish_exactly_what_they_need() {
    let mut sb = night_sb("n2");
    sb.set("PULSAR_HEALTHCHECK_URL", "https://hc.example/x");
    let o = sb.run("nightly", &[]);
    assert_eq!(o.status, 0, "{}", o.err);
    let c = sb.calls();
    let w = sb.p("work");
    let nt = sb.p("no-token");
    assert_eq!(
        called(&c, "build.sh")[0].split(" @").next().unwrap(),
        format!(
            "build.sh [--variant] [all] [--version] [44.20260927.0] [--image] [ghcr.io/arclight-digital/pulsar] \
[--image-nvidia] [ghcr.io/arclight-digital/pulsar-nvidia] [--signer-url] [http://10.0.0.5:8443] \
[--signer-token-file] [{nt}] [--signer-ca-file] [/dev/null] [--work] [{w}] [--push]"
        )
    );
    assert_eq!(
        called(&c, "publish.sh")[0].split(" @").next().unwrap(),
        format!(
            "publish.sh [--version] [44.20260927.0] [--image] [ghcr.io/arclight-digital/pulsar] \
[--image-nvidia] [ghcr.io/arclight-digital/pulsar-nvidia] [--prev-digest] [sha256:1111] [--work] [{w}] \
[--branch] [main] [--site-repo] [https://github.com/arclight-digital/pulsar-site.git]"
        )
    );
    let ping = called(&c, "curl").into_iter().find(|l| has(l, "--data-binary")).unwrap();
    assert!(has(ping, "[44.20260927.0 ok in "));
}

#[test]
fn an_ungated_manual_build_describes_itself_without_becoming_the_release() {
    let mut sb = night_sb("n3");
    sb.set("PULSAR_CHANNEL", "manual");
    sb.set("PULSAR_HEALTHCHECK_URL", "https://hc.example/x");
    let o = sb.run("nightly", &[]);
    assert_eq!(o.status, 0);
    let c = sb.calls();
    assert!(has(called(&c, "publish.sh")[0], "[--no-promote]"));
    assert!(has(called(&c, "build.sh")[0], "[--no-floating-tags]"));
    assert!(called(&c, "curl").is_empty());
    assert!(has(&o.out, "manual build 44.20260927.0:"));
}

#[test]
fn a_night_whose_nvidia_is_held_back_ships_vanilla_and_says_why() {
    let mut sb = night_sb("n4");
    std::fs::write(sb.dir.join("work/nvidia-held"), "kernel 7.3.3\n").unwrap();
    sb.ans("build.sh", "exit 4\n");
    sb.set("PULSAR_HEALTHCHECK_URL", "https://hc.example/x");
    let o = sb.run("nightly", &[]);
    assert_eq!(o.status, 0);
    assert!(o.out.lines().any(|l| l == "nvidia: held back: kernel 7.3.3"));
    assert!(has(&sb.calls(), "; nvidia held back: kernel 7.3.3]"));
}

#[test]
fn a_build_that_fails_any_other_way_ends_the_night_and_publishes_nothing() {
    let mut sb = night_sb("n5");
    sb.set("PULSAR_GATE", "1");
    sb.ans("build.sh", "exit 1\n");
    let o = sb.run("nightly", &[]);
    assert_eq!(o.status, 1);
    assert!(called(&sb.calls(), "publish.sh").is_empty());
    assert!(!has(&o.out, "gate: "));
}

#[test]
fn a_staged_publish_that_fails_is_not_pending() {
    let mut sb = night_sb("n6");
    sb.set("PULSAR_GATE", "1");
    sb.ans("publish.sh", "exit 1\n");
    let o = sb.run("nightly", &[]);
    assert_ne!(o.status, 0);
    assert!(!has(&o.out, "gate: "));
}

#[test]
fn no_latest_yet_is_a_first_build_and_a_registry_that_did_not_answer_stops_the_night() {
    let mut sb = night_sb("n7");
    sb.set("PULSAR_GATE", "1");
    sb.ans("oras", "echo 'Error: ghcr.io/x:latest: not found' >&2; exit 1\n");
    let o = sb.run("nightly", &[]);
    assert_eq!(o.status, 0);
    assert!(has(&o.out, "previous :latest digest: <none, first build>"));
    std::fs::write(&sb.calls, "").unwrap();
    sb.ans("oras", "echo 'Error: Get \"https://ghcr.io/v2/\": dial tcp: connection refused' >&2; exit 1\n");
    let o = sb.run("nightly", &[]);
    assert_ne!(o.status, 0);
    assert!(has(&o.err, "could not read ghcr.io/arclight-digital/pulsar:latest's digest"));
    assert!(called(&sb.calls(), "build.sh").is_empty());
}

#[test]
fn check_runs_check_sh_and_nothing_after_it() {
    let mut sb = night_sb("n8");
    std::fs::write(sb.dir.join("no-token"), "t\n").unwrap();
    sb.set("PULSAR_HEALTHCHECK_URL", "https://hc.example/x");
    let o = sb.run("nightly", &["--check"]);
    assert_eq!(o.status, 0);
    let c = sb.calls();
    assert_eq!(called(&c, "check.sh").len(), 1);
    assert!(called(&c, "curl").is_empty() && called(&c, "next-version").is_empty() && called(&c, "build.sh").is_empty());
    assert_eq!(o.out.lines().last(), Some("check: passed; --check builds nothing"));
    sb.ans("check.sh", "exit 1\n");
    let o = sb.run("nightly", &["--check"]);
    assert_ne!(o.status, 0);
    assert!(!has(&o.out, "check: passed"));
}

#[test]
fn a_credential_that_fails_the_preflight_builds_nothing() {
    let sb = night_sb("n9");
    std::fs::write(sb.dir.join("no-token"), "t\n").unwrap();
    sb.ans("curl", "exit 22\n");
    let o = sb.run("nightly", &[]);
    assert_eq!(o.status, 1);
    assert!(has(&o.err, "preflight failed"));
    let c = sb.calls();
    assert!(called(&c, "curl").iter().any(|l| has(l, "/cert]")));
    assert!(called(&c, "next-version").is_empty() && called(&c, "build.sh").is_empty());
}

#[test]
fn a_manual_build_from_a_dirty_tree_says_so() {
    let mut sb = night_sb("n13");
    sb.set("PULSAR_CHANNEL", "manual");
    sb.set("DIRTY", "1");
    let o = sb.run("nightly", &[]);
    assert_eq!(o.status, 0);
    assert!(has(&o.err, "WARNING: the worktree is dirty, so the commit above does not describe"));
}

#[test]
fn build_is_handed_the_add_on_hash_the_gate_compared() {
    let sb = night_sb("n14");
    sb.ans("build.sh", "echo \"HASH=${PULSAR_ADDONS_HASH:-}\" >> \"${CALLS}\"\n");
    assert_eq!(sb.run("nightly", &[]).status, 0);
    assert!(sb.calls().lines().any(|l| l == format!("HASH={}", addons_hash(ADDONS))));
}

#[test]
fn the_nights_tokens_are_off_the_disk_before_the_build_and_its_scratch_after() {
    let mut sb = night_sb("n15");
    // no dnf5, as the bats file has none: the add-on list is a file in the
    // scratch folder, which is not a token
    sb.unstand("dnf5");
    std::fs::create_dir_all(sb.dir.join("tmp")).unwrap();
    sb.set("TMPDIR", &sb.p("tmp"));
    sb.set("PULSAR_GIT_TOKEN_FILE", &sb.p("git.token"));
    std::fs::write(sb.dir.join("git.token"), "sekrit-git\n").unwrap();
    sb.ans("curl", "while [ $# -gt 0 ]; do case \"$1\" in -o) printf '{\"permissions\":{\"push\":true}}' > \"$2\"; shift ;; -D) : > \"$2\"; shift ;; esac; shift; done; printf 200\n");
    sb.ans("build.sh", "find \"${TMPDIR}\" -type f >> \"${S}/during-build\"; touch \"${S}/during-build\"\n");
    // find, for the stand-in
    for d in ["/usr/bin", "/bin"] {
        if Path::new(d).join("find").exists() {
            let _ = symlink(Path::new(d).join("find"), sb.only.join("find"));
            break;
        }
    }
    let o = sb.run("nightly", &[]);
    assert_eq!(o.status, 0, "{}", o.err);
    assert_eq!(std::fs::read_to_string(sb.dir.join("during-build")).unwrap(), "");
    assert_eq!(std::fs::read_dir(sb.dir.join("tmp")).unwrap().count(), 0);
}

#[test]
fn image_and_image_nvidia_are_required_before_anything_runs() {
    let mut sb = night_sb("n16");
    sb.unset("IMAGE_NVIDIA");
    let o = sb.run("nightly", &[]);
    assert_eq!(o.status, 1);
    assert_eq!(o.err, "nightly: IMAGE_NVIDIA is not set\n");
    assert_eq!(sb.calls(), "");
}

#[test]
fn promote_is_gone() {
    let sb = night_sb("n18");
    assert_eq!(sb.run("nightly", &["--promote"]).status, 2);
    assert_eq!(sb.calls(), "");
}

#[test]
fn driver_check_is_the_driver_check_with_its_exit() {
    let sb = night_sb("n19");
    sb.ans("driver-check.sh", "exit 1\n");
    let o = sb.run("nightly", &["--driver-check"]);
    assert_eq!(o.status, 1);
    assert!(called(&sb.calls(), "driver-check.sh").len() == 1);
}

// ================================================================ publish

#[test]
fn an_ambient_version_is_not_a_version() {
    let mut sb = pub_sb("pb1");
    sb.set("VERSION", "44.20260101.0");
    let w = sb.p("work");
    let o = sb.run("publish", &["--image", "a", "--image-nvidia", "b", "--work", &w]);
    assert_eq!((o.status, o.err.as_str()), (1, "publish: --version is required\n"));
    assert_eq!(sb.calls(), "");
}

#[test]
fn no_image_names_is_refused_by_name() {
    let sb = pub_sb("pb2");
    let o = sb.run("publish", &["--version", "1"]);
    assert_eq!(o.err, "publish: --image (or $IMAGE) is required\n");
    let o = sb.run("publish", &["--version", "1", "--image", "a"]);
    assert_eq!(o.err, "publish: --image-nvidia (or $IMAGE_NVIDIA) is required\n");
}

#[test]
fn missing_tools_are_named_before_anything_is_described() {
    let sb = pub_sb("pb3");
    for (t, msg) in [
        ("podman", "publish: missing: podman\n"),
        ("oras", "publish: missing: oras (attaches the SBOMs to the images)\n"),
        ("aws", "publish: missing: aws (the R2 client; install awscli or pass --dry-run)\n"),
    ] {
        sb.unstand(t);
        let o = publish(&sb, &[]);
        assert_eq!((o.status, o.err.as_str()), (1, msg));
        sb.stand(&[t]);
    }
    assert_eq!(sb.calls(), "");
}

#[test]
fn a_build_with_no_recorded_digest_is_refused() {
    let sb = pub_sb("pb4");
    std::fs::remove_file(sb.dir.join("work/digest-nvidia")).unwrap();
    assert!(has(&publish(&sb, &[]).err, "no nvidia digest"));
    std::fs::remove_file(sb.dir.join("work/digest-vanilla")).unwrap();
    assert!(has(&publish(&sb, &[]).err, "no vanilla digest"));
    assert!(uploads(&sb).is_empty());
}

#[test]
fn an_unreadable_site_token_stops_the_night_before_anything_is_published() {
    let sb = pub_sb("pb5");
    let t = sb.p("no-such-token");
    let o = publish(&sb, &["--git-token-file", &t]);
    assert_eq!(o.status, 1);
    assert!(has(&o.err, &format!("cannot read {t}")));
    assert!(!has(&sb.calls(), "oras"));
}

#[test]
fn sbom_sanity_checks_refuse_before_anything_is_attached() {
    let mut sb = pub_sb("pb6");
    sb.set("SBOM_N_VANILLA", "50");
    assert!(has(&publish(&sb, &[]).err, "sbom-vanilla has only 50 packages"));
    sb.unset("SBOM_N_VANILLA");
    sb.set("SBOM_N_NVIDIA", "140");
    assert!(has(&publish(&sb, &[]).err, "nvidia (140) has fewer packages than vanilla (150)"));
    assert!(!has(&sb.calls(), "oras [attach]"));
}

#[test]
fn an_sbom_without_packages_stops_publish_with_status_5() {
    // the count of an SBOM's versioned packages is a statement under
    // set -e: a document with no package list ends it, with the status jq
    // gave
    let sb = pub_sb("pb6b");
    write_exec(&sb.dir.join("gen"), "#!/usr/bin/env bash\nprintf '{\"name\":\"x\"}\\n'\n");
    let o = publish(&sb, &[]);
    assert_eq!(o.status, 5, "{}", o.err);
    let f = sb.dir.join("work/publish/sbom-vanilla.spdx.json");
    assert_eq!(o.err, format!("publish: {} is not an SBOM: missing field `packages`\n", f.display()));
    // and one that is not JSON at all is status 2
    write_exec(&sb.dir.join("gen"), "#!/usr/bin/env bash\necho nope\n");
    let o = publish(&sb, &[]);
    assert_eq!(o.status, 2, "{}", o.err);
    assert!(o.err.starts_with(&format!("publish: {} is not JSON: ", f.display())), "{}", o.err);
    assert!(!has(&sb.calls(), "oras [attach]"));
    assert!(!has(&o.out, "sbom-vanilla: "));
    assert!(!has(&sb.calls(), "oras [attach]"));
}

#[test]
fn promoting_with_no_r2_is_refused_and_says_what_to_set() {
    let mut sb = pub_sb("pb9");
    sb.unset("R2_BUCKET");
    let o = publish(&sb, &[]);
    assert_eq!(o.status, 1);
    assert!(has(&o.err, "R2 is not configured") && has(&o.err, "R2_CREDENTIALS_FILE pointing at a file that sets them"));
    assert!(has(&o.err, "PULSAR_PUBLISH"));
    assert!(uploads(&sb).is_empty());
}

#[test]
fn stage_and_no_promote_together_are_refused() {
    let sb = pub_sb("pb13");
    let o = publish(&sb, &["--stage", "--no-promote"]);
    assert_ne!(o.status, 0);
    assert!(has(&o.err, "pass one"));
}

#[test]
fn no_promote_writes_its_own_keys_and_never_a_pointer_or_the_site() {
    let sb = pub_sb("pb14");
    let o = publish(&sb, &["--no-promote"]);
    assert_eq!(o.status, 0);
    assert_eq!(uploads(&sb).len(), 3);
    assert!(!has(&sb.calls(), " [clone] "));
    assert!(has(&o.out, "it is not the published build"));
}

#[test]
fn no_promote_with_no_r2_still_describes_the_build() {
    let mut sb = pub_sb("pb15");
    for k in ["R2_BUCKET", "R2_ENDPOINT", "AWS_ACCESS_KEY_ID", "AWS_SECRET_ACCESS_KEY"] {
        sb.unset(k);
    }
    let o = publish(&sb, &["--no-promote"]);
    assert_eq!(o.status, 0, "{}", o.err);
    assert!(!has(&sb.calls(), "aws "));
    let cl = std::fs::read_to_string(sb.dir.join("work/publish/changelog.json")).unwrap();
    assert!(has(&cl, "\"baseline\": true"));
    // byte for byte the document jq 1.8.2 made (tests/golden/baseline.json),
    // stamped with this run's time and digest
    let g = cl.lines().find_map(|l| l.strip_prefix("  \"generated\": \"")).unwrap().trim_end_matches("\",");
    let want = std::fs::read_to_string(format!("{}/tests/golden/baseline.json", env!("CARGO_MANIFEST_DIR")))
        .unwrap()
        .replace("\"G\"", &format!("\"{g}\""))
        .replace("\"T\"", "\"ghcr.io/arclight-digital/pulsar@sha256:aaaa\"");
    assert_eq!(cl, want);
}

#[test]
fn a_dry_run_attaches_uploads_and_commits_nothing() {
    let sb = pub_sb("pb16");
    let t = sb.p("no-such-token");
    let o = publish(&sb, &["--dry-run", "--git-token-file", &t]);
    assert_eq!(o.status, 0, "{}", o.err);
    let c = sb.calls();
    assert!(!has(&c, "oras [attach]") && uploads(&sb).is_empty() && !has(&c, "[clone]"));
    assert!(sb.dir.join("work/publish/manifest.json").exists());
}

#[test]
fn r2_failing_to_answer_for_last_nights_sbom_stops_the_night() {
    let sb = pub_sb("pb17");
    sb.ans("aws", "echo 'Could not connect to the endpoint URL' >&2; exit 255\n");
    let o = publish(&sb, &[]);
    assert_ne!(o.status, 0);
    assert!(has(&o.err, "could not read last night's SBOM from R2: Could not connect to the endpoint URL"));
    let c = sb.calls();
    assert_eq!(c.lines().filter(|l| l.starts_with("aws [s3] [cp] [s3://b/pulsar/sbom/vanilla-latest.spdx.json]")).count(), 5);
    let sleeps: Vec<&str> = called(&c, "sleep").iter().map(|l| l.split(" @").next().unwrap()).collect();
    assert_eq!(sleeps, ["sleep [15]", "sleep [30]", "sleep [45]", "sleep [60]"]);
}

#[test]
fn an_option_with_no_value_is_a_usage_error() {
    let sb = pub_sb("pb26");
    let o = publish(&sb, &["--prev-digest"]);
    assert_eq!((o.status, o.err.as_str()), (1, "publish: --prev-digest needs a value\n"));
    let o = publish(&sb, &["--version", ""]);
    assert_eq!((o.status, o.err.as_str()), (1, "publish: --version needs a value\n"));
    assert_eq!(sb.calls(), "");
}

// ======================================== the rest of the bats cases, one each

#[test]
fn a_plain_version_still_pushes_the_floating_tags_without_a_flag() {
    let sb = build_sb("tags5");
    sb.ans("podman", "echo 'stub podman: no store here' >&2; exit 1\n");
    let w = sb.p("work");
    let o = sb.run("build", &["--version", "44.20260808.0", "--image", "localhost/pulsar", "--work", &w, "--push"]);
    assert!(!has(&o.err, "refusing to move") && has(&o.err, "stub podman"));
}

#[test]
fn the_refusal_names_the_escape_hatch_rather_than_just_the_number() {
    let mut sb = build_sb("space6");
    sb.set("PULSAR_MIN_FREE_GB", "1000000000");
    let o = sb.run("build", &["--work", &sb.p("work"), "--no-wallpapers"]);
    assert!(has(&o.err, "PULSAR_MIN_FREE_GB") && has(&o.err, "podman image prune"));
}

#[test]
fn the_check_runs_before_anything_expensive() {
    let mut sb = build_sb("space7");
    sb.set("PULSAR_MIN_FREE_GB", "1000000000");
    let o = sb.run("build", &["--work", &sb.p("work")]);
    assert_eq!(o.status, 2);
    assert!(has(&o.err, "refusing to start a build") && !has(&o.out, "rendering wallpapers"));
}

#[test]
fn a_passing_check_hands_the_build_on_rather_than_ending_it() {
    let mut sb = build_sb("space8");
    sb.set("PULSAR_MIN_FREE_GB", "1");
    sb.ans("podman", r#"case "$1" in info) echo "${S}/store" ;; *) echo "stub podman: reached $1, which this test never wants to run" >&2; exit 1 ;; esac"#);
    let o = sb.run("build", &["--work", &sb.p("work"), "--no-wallpapers"]);
    assert_ne!(o.status, 0);
    assert!(has(&o.err, "reached build"));
}

#[test]
fn vanilla_ships_while_nvidia_builds_and_is_done_before_the_nvidia_rechunk() {
    let sb = release_sb("rel16");
    assert_eq!(release(&sb, &[]).status, 0);
    let ev = events(&sb);
    assert!(line_of(&ev, "copy ghcr.io/arclight-digital/pulsar:44.20260927.0") < line_of(&ev, "rechunk nvidia"));
    assert!(line_of(&ev, "rechunk vanilla") < line_of(&ev, "build nvidia start"));
}

#[test]
fn vanillas_log_is_printed_whole_not_interleaved_with_nvidias() {
    let sb = release_sb("rel17");
    let o = release(&sb, &[]);
    assert_eq!(o.status, 0);
    let at = o.out.find("vanilla checks and push, which ran alongside the nvidia build:").unwrap();
    assert!(o.out[at..].contains("chunked vanilla content confirmed: 44.20260927.0"));
}

#[test]
fn an_empty_answer_for_the_base_tag_is_no_answer_and_builds() {
    let mut sb = gate_sb("g20");
    std::fs::write(sb.dir.join("base.json"), "").unwrap();
    sb.set("PUB_DIGEST", AMD64_NOW);
    sb.set("PUB_INPUT", INPUT_NOW);
    sb.set("BASE_INPUT", INPUT_NOW);
    let o = check(&sb);
    assert_eq!(o.status, 0);
    assert!(has(&o.err, "could not resolve"));
}

#[test]
fn pulsar_force_build_yes_builds_a_night_that_would_have_been_skipped() {
    let mut sb = gate_sb("g23");
    write_index(&sb, AMD64_NOW, ARM64_NOW);
    sb.set("PUB_DIGEST", AMD64_NOW);
    sb.set("PULSAR_FORCE_BUILD", "yes");
    assert_eq!(check(&sb).status, 0);
}

#[test]
fn a_manual_build_is_not_gated_on_the_base_at_all() {
    let mut sb = gate_sb("g24");
    write_index(&sb, AMD64_NOW, ARM64_NOW);
    sb.set("PUB_DIGEST", AMD64_NOW);
    sb.set("PULSAR_CHANNEL", "manual");
    let o = check(&sb);
    assert_eq!(o.status, 0);
    assert!(has(&o.out, "not gated"));
}

#[test]
fn builds_when_the_published_image_records_no_input_hash() {
    let mut sb = gate_sb("g26");
    write_index(&sb, AMD64_NEW, ARM64_NOW);
    sb.set("PUB_DIGEST", AMD64_NOW);
    sb.set("BASE_INPUT", INPUT_NOW);
    let o = check(&sb);
    assert_eq!(o.status, 0);
    assert!(has(&o.out, "would build"));
}

#[test]
fn pulsar_force_build_yes_builds_through_a_matching_input_hash_too() {
    let mut sb = gate_sb("g28");
    write_index(&sb, AMD64_NEW, ARM64_NOW);
    sb.set("PUB_DIGEST", AMD64_NOW);
    sb.set("PUB_INPUT", INPUT_NOW);
    sb.set("BASE_INPUT", INPUT_NOW);
    sb.set("PULSAR_FORCE_BUILD", "yes");
    assert_eq!(check(&sb).status, 0);
}

#[test]
fn the_refusal_says_where_the_channel_actually_comes_from() {
    let sb = gate_sb("a3");
    let o = sb.run("nightly", &["--manual"]);
    assert!(has(&o.err, "PULSAR_CHANNEL=manual") && has(&o.err, "spawn-builder.sh --manual"));
}

#[test]
fn a_typo_of_base_check_does_not_become_a_full_build() {
    let sb = gate_sb("a4");
    let o = sb.run("nightly", &["--base-heck"]);
    assert_eq!(o.status, 2);
    assert!(has(&o.err, "unknown argument: --base-heck") && has(&o.err, "--base-check"));
    assert_eq!(sb.calls(), "");
}

#[test]
fn a_second_argument_is_refused_even_when_the_first_one_is_good() {
    let sb = gate_sb("a5");
    let o = sb.run("nightly", &["--base-check", "--manual"]);
    assert_eq!(o.status, 2);
    assert!(has(&o.err, "at most one argument"));
}

#[test]
fn an_unset_channel_says_where_to_set_it() {
    let mut sb = gate_sb("a7");
    sb.unset("PULSAR_CHANNEL");
    let o = sb.run("nightly", &["--base-check"]);
    assert_eq!(o.status, 2);
    assert!(has(&o.err, "set PULSAR_CHANNEL=scheduled|manual in /etc/pulsar/build.env."));
}

#[test]
fn a_channel_that_is_neither_scheduled_nor_manual_is_named_and_refused() {
    let mut sb = gate_sb("a8");
    sb.set("PULSAR_CHANNEL", "nightly");
    let o = sb.run("nightly", &["--base-check"]);
    assert_eq!((o.status, o.err.as_str()), (2, "nightly: PULSAR_CHANNEL=nightly is not scheduled or manual\n"));
}

#[test]
fn no_argument_at_all_is_not_an_error() {
    let mut sb = gate_sb("a9");
    sb.unset("PULSAR_CHANNEL");
    let o = sb.run("nightly", &[]);
    assert_eq!(o.status, 2);
    assert!(has(&o.err, "PULSAR_CHANNEL") && !has(&o.err, "unknown argument"));
}

#[test]
fn an_unreadable_nvidia_tag_fails_open_and_builds() {
    let mut sb = gate_sb("g30");
    write_index(&sb, AMD64_NOW, ARM64_NOW);
    sb.set("PUB_DIGEST", AMD64_NOW);
    sb.set("PUB_VERSION", "44.20260926.0");
    let o = check(&sb);
    assert_eq!(o.status, 0);
    assert!(has(&o.err, "unreadable"));
}

#[test]
fn builds_when_the_published_image_records_no_commit() {
    let mut sb = gate_sb("t6");
    write_index(&sb, AMD64_NOW, ARM64_NOW);
    sb.set("PUB_DIGEST", AMD64_NOW);
    sb.unset("PUB_REV");
    let o = check(&sb);
    assert_eq!(o.status, 0);
    assert!(has(&o.err, "records no commit"));
}

#[test]
fn the_site_token_is_checked_against_the_sites_repo_by_the_name_githubs_api_knows() {
    let mut sb = preflight_sb("p9");
    sb.set("PULSAR_GIT_TOKEN_FILE", &sb.p("git.token"));
    assert_eq!(sb.run("nightly", &["--preflight"]).status, 0);
    assert!(sb.calls().lines().any(|l| l == "REQ https://api.github.com/repos/arclight-digital/pulsar-site Authorization: token sekrit-git"));
}

#[test]
fn a_token_with_no_expiry_is_usable_and_not_a_warning() {
    let mut sb = preflight_sb("p10");
    sb.set("PULSAR_GIT_TOKEN_FILE", &sb.p("git.token"));
    let o = sb.run("nightly", &["--preflight"]);
    assert_eq!(o.status, 0);
    assert!(has(&o.out, "site commit token: usable, no expiry") && !has(&o.err, "WARNING"));
}

#[test]
fn a_token_far_from_expiry_is_not_a_warning() {
    let mut sb = preflight_sb("p11");
    sb.set("PULSAR_GIT_TOKEN_FILE", &sb.p("git.token"));
    sb.set("GH_EXPIRY", &(chrono::Utc::now() + chrono::TimeDelta::days(200)).format("%Y-%m-%d 00:00:00 UTC").to_string());
    let o = sb.run("nightly", &["--preflight"]);
    assert_eq!(o.status, 0);
    assert!(!has(&o.err, "WARNING") && has(&o.out, "site commit token: usable, expires "));
}

#[test]
fn no_token_ever_rides_in_an_argument() {
    let mut sb = preflight_sb("p12");
    all_creds(&mut sb);
    assert_eq!(sb.run("nightly", &["--preflight"]).status, 0);
    let c = sb.calls();
    assert!(!has(&c, "ARG:"));
    for t in ["Bearer sekrit-signer", "token sekrit-git", "token sekrit-ghcr"] {
        assert!(has(&c, t));
    }
    assert!(!c.lines().filter(|l| l.starts_with("curl")).any(|l| has(l, "sekrit")));
}

#[test]
fn a_gated_manual_build_stages_too_so_it_can_be_promoted_later() {
    let mut sb = night_sb("n21");
    sb.set("PULSAR_CHANNEL", "manual");
    sb.set("PULSAR_GATE", "1");
    let o = sb.run("nightly", &[]);
    assert_eq!(o.status, 0);
    let c = sb.calls();
    assert!(has(called(&c, "build.sh")[0], "[--no-floating-tags]"));
    let p = called(&c, "publish.sh")[0];
    assert!(has(p, "[--stage]") && !has(p, "[--no-promote]"));
    assert_eq!(o.out.lines().last(), Some("gate: pending 44.20260927.0"));
}

#[test]
fn ungated_a_held_back_night_pings_the_healthcheck_with_the_reason() {
    let mut sb = night_sb("n22");
    std::fs::write(sb.dir.join("work/nvidia-held"), "kernel 7.3.3\n").unwrap();
    sb.ans("build.sh", "exit 4\n");
    sb.set("PULSAR_HEALTHCHECK_URL", "https://hc.example/x");
    assert_eq!(sb.run("nightly", &[]).status, 0);
    assert!(called(&sb.calls(), "curl").iter().any(|l| has(l, "nvidia held back: kernel 7.3.3")));
}

#[test]
fn an_ungated_night_is_what_it_always_was() {
    let mut sb = night_sb("n23");
    sb.set("PULSAR_HEALTHCHECK_URL", "https://hc.example/x");
    let o = sb.run("nightly", &[]);
    assert_eq!(o.status, 0);
    assert!(!has(&o.out, "gate: pending"));
    let c = sb.calls();
    assert!(!has(called(&c, "build.sh")[0], "--no-floating-tags"));
    assert!(!has(called(&c, "publish.sh")[0], "--stage"));
    assert!(!called(&c, "curl").is_empty());
}

#[test]
fn a_failing_check_sh_builds_nothing() {
    let sb = night_sb("n24");
    sb.ans("check.sh", "exit 1\n");
    let o = sb.run("nightly", &[]);
    assert_ne!(o.status, 0);
    let c = sb.calls();
    assert!(!called(&c, "check.sh").is_empty() && called(&c, "build.sh").is_empty() && called(&c, "publish.sh").is_empty());
    assert!(!has(&o.out, "this build is"));
}

#[test]
fn check_fails_when_check_sh_does_and_still_goes_no_further() {
    let sb = night_sb("n25");
    sb.ans("check.sh", "exit 1\n");
    let o = sb.run("nightly", &["--check"]);
    assert_ne!(o.status, 0);
    let c = sb.calls();
    assert!(called(&c, "curl").is_empty() && called(&c, "next-version").is_empty() && called(&c, "build.sh").is_empty());
    assert!(!has(&o.out, "check: passed"));
}

#[test]
fn with_no_home_the_night_takes_it_from_the_passwd_entry_and_hands_it_on() {
    let sb = night_sb("n26");
    sb.stand(&["getent"]);
    sb.ans("getent", "echo 'u:x:1:1::/home/from-passwd:/bin/bash'\n");
    sb.ans("next-version.sh", "echo \"HOME=${HOME:-<unset>}\" >> \"${CALLS}\"; echo 44.20260927.0\n");
    let mut c = Command::new(sb.tree.join("scripts/nightly.sh"));
    c.env_clear().env("PATH", sb.path()).env("CALLS", &sb.calls).env("ANS", &sb.ans).env("S", &sb.dir).env("TMPDIR", &sb.dir);
    for (k, v) in &sb.env {
        c.env(k, v);
    }
    let o = retry_busy(|| c.output());
    assert_eq!(o.status.code(), Some(0), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(sb.calls().lines().any(|l| l == "HOME=/home/from-passwd"));
}

#[test]
fn with_no_home_and_no_passwd_entry_the_night_stops_before_anything_runs() {
    let sb = night_sb("n27");
    sb.stand(&["getent"]);
    sb.ans("getent", "exit 2\n");
    let mut c = Command::new(sb.tree.join("scripts/nightly.sh"));
    c.env_clear().env("PATH", sb.path()).env("CALLS", &sb.calls).env("ANS", &sb.ans);
    for (k, v) in &sb.env {
        c.env(k, v);
    }
    let o = retry_busy(|| c.output());
    assert_eq!(o.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&o.stderr).contains("no $HOME and no passwd entry for uid"));
    assert!(sb.calls().lines().all(|l| l.starts_with("getent")));
}

#[test]
fn a_credential_near_its_expiry_rides_along_on_the_healthcheck_ping() {
    let mut sb = night_sb("n29");
    sb.set("PULSAR_GIT_TOKEN_FILE", &sb.p("git.token"));
    sb.set("PULSAR_HEALTHCHECK_URL", "https://hc.example/x");
    std::fs::write(sb.dir.join("git.token"), "sekrit-git\n").unwrap();
    let exp = (chrono::Utc::now() + chrono::TimeDelta::days(5)).format("%Y-%m-%d 23:00:00 UTC").to_string();
    sb.set("GH_EXPIRY", &exp);
    sb.ans(
        "curl",
        r#"o=; h=; data=
while [ $# -gt 0 ]; do case "$1" in -o) o="$2"; shift ;; -D) h="$2"; shift ;; --data-binary) data="$2"; shift ;; esac; shift; done
case "${o}" in "") printf 'ping %s\n' "${data}" >> "${CALLS}" ;;
  *) printf 'HTTP/2 200\r\ngithub-authentication-token-expiration: %s\r\n' "${GH_EXPIRY}" > "$h"; printf '{"permissions":{"push":true}}' > "$o"; printf 200 ;; esac"#,
    );
    assert_eq!(sb.run("nightly", &[]).status, 0);
    let c = sb.calls();
    let ping = c.lines().find(|l| l.starts_with("ping ")).unwrap();
    assert!(ping.starts_with("ping 44.20260927.0 ok in "));
    assert!(ping.ends_with(&format!("days ({exp}); renew it")) && has(ping, "s; WARNING: the site commit token expires in "));
}

#[test]
fn a_missing_podman_is_named_before_anything_is_described() {
    let sb = pub_sb("pb27");
    sb.unstand("podman");
    let o = publish(&sb, &[]);
    assert_eq!((o.status, o.err.as_str()), (1, "publish: missing: podman\n"));
}

#[test]
fn a_missing_oras_is_named_before_anything_is_described() {
    let sb = pub_sb("pb28");
    sb.unstand("oras");
    let o = publish(&sb, &[]);
    assert_eq!((o.status, o.err.as_str()), (1, "publish: missing: oras (attaches the SBOMs to the images)\n"));
}

#[test]
fn promoting_without_aws_is_refused_before_anything_is_described() {
    let sb = pub_sb("pb29");
    sb.unstand("aws");
    let o = publish(&sb, &[]);
    assert_eq!((o.status, o.err.as_str()), (1, "publish: missing: aws (the R2 client; install awscli or pass --dry-run)\n"));
    assert_eq!(sb.calls(), "");
}

#[test]
fn an_unreadable_r2_credentials_file_is_refused_before_anything_is_described() {
    let mut sb = pub_sb("pb30");
    sb.unset("AWS_ACCESS_KEY_ID");
    sb.set("R2_CREDENTIALS_FILE", &sb.p("no-such-r2.env"));
    let o = publish(&sb, &[]);
    assert_eq!((o.status, o.err), (1, format!("publish: cannot read {}\n", sb.p("no-such-r2.env"))));
    assert_eq!(sb.calls(), "");
}

#[test]
fn an_image_without_the_generator_stops_the_run_before_anything_is_described() {
    let sb = pub_sb("pb34");
    std::fs::remove_file(sb.dir.join("gen")).unwrap();
    let o = publish(&sb, &[]);
    assert_eq!(o.status, 1);
    assert!(has(&o.err, "publish: could not copy /usr/libexec/pulsar/rpm-sbom out of ghcr.io/arclight-digital/pulsar:44"));
    assert!(!has(&sb.calls(), "oras [attach]") && uploads(&sb).is_empty());
}

// ============================================================ entry forms

#[test]
fn pulsar_release_runs_a_script_as_a_subcommand() {
    let sb = nv();
    mixed(&sb);
    let mut c = Command::new(sb.tree.join("scripts/pulsar-release"));
    c.args(["next-version", "ghcr.io/example/pulsar"]).env_clear().env("PATH", sb.path()).env("CALLS", &sb.calls).env("ANS", &sb.ans).env("FEDORA_VERSION", "44");
    let o = retry_busy(|| c.output());
    assert_eq!(String::from_utf8_lossy(&o.stdout), format!("44.{}.8\n", day()));
    // the program is named by what it was asked to be
    let mut c = Command::new(sb.tree.join("scripts/pulsar-release"));
    c.args(["nightly", "--manual"]).env_clear().env("PATH", sb.path()).env("IMAGE", "a").env("IMAGE_NVIDIA", "b")
        .env("PULSAR_CHANNEL", "scheduled").env("HOME", &sb.dir).env("TMPDIR", &sb.dir);
    let o = retry_busy(|| c.output());
    assert_eq!(o.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&o.stderr).starts_with("nightly: there is no --manual flag"), "{}", String::from_utf8_lossy(&o.stderr));
}

// ======================================================= signals, as bash had

#[test]
fn commands_start_with_no_signal_blocked() {
    // a plain command, from nightly, which has the trap's thread
    let sb = night_sb("s1");
    sb.ans("check.sh", &format!("n=check; {SIGBLK}\nexit 1\n"));
    sb.run("nightly", &["--check"]);
    // and after --driver-check's exec
    sb.ans("driver-check.sh", &format!("n=driver; {SIGBLK}\n"));
    sb.run("nightly", &["--driver-check"]);
    let c = sb.calls();
    for n in ["check", "driver"] {
        let l = c.lines().find(|l| l.starts_with(&format!("{n} SigBlk:"))).unwrap_or_else(|| panic!("{n}: {c}"));
        assert!(l.ends_with("0000000000000000"), "{l}");
    }
}

#[test]
fn the_ship_and_the_nvidia_step_start_their_commands_with_no_signal_blocked() {
    let sb = release_sb("s2");
    sb.ans("diff-chunk-metadata.sh", &format!("n=ship; {SIGBLK}\n"));
    let pod = std::fs::read_to_string(sb.ans.join("podman")).unwrap();
    sb.ans("podman", &format!("case \"$*\" in *Containerfile.nvidia*) n=nvidia; {SIGBLK} ;; esac\n{pod}"));
    assert_eq!(release(&sb, &[]).status, 0);
    let c = sb.calls();
    for n in ["ship", "nvidia"] {
        let l = c.lines().find(|l| l.starts_with(&format!("{n} SigBlk:"))).unwrap_or_else(|| panic!("{n}: {c}"));
        assert!(l.ends_with("0000000000000000"), "{l}");
    }
}

#[test]
fn neither_the_ships_commands_nor_the_nvidia_builds_ignore_int_or_quit() {
    let sb = release_sb("s3");
    let ign = r#"grep '^SigIgn:' /proc/self/status | sed "s/^/${n} /" >> "${CALLS}""#;
    sb.ans("diff-chunk-metadata.sh", &format!("n=ship; {ign}\n"));
    let pod = std::fs::read_to_string(sb.ans.join("podman")).unwrap();
    sb.ans("podman", &format!("case \"$*\" in *Containerfile.nvidia*) n=nvidia; {ign} ;; esac\n{pod}"));
    assert_eq!(release(&sb, &[]).status, 0);
    let c = sb.calls();
    let mask = |n: &str| {
        let l = c.lines().find(|l| l.starts_with(&format!("{n} SigIgn:"))).unwrap_or_else(|| panic!("{n}: {c}"));
        u64::from_str_radix(l.rsplit('\t').next().unwrap().trim(), 16).unwrap()
    };
    // INT is signal 2, QUIT 3: bits 1 and 2. The ship is a thread of the
    // build, not a background job: a ^C reaches its commands too.
    assert_eq!(mask("ship") & 0x6, 0);
    assert_eq!(mask("nvidia") & 0x6, 0);
}

// ================================== the R2 credentials file, as bash reads it

#[test]
fn an_r2_credentials_file_bash_refuses_stops_publish_before_anything_runs() {
    // an unset name under set -u: bash's message, naming the file's line
    let (sb, o) = with_creds(pub_sb("cr10"), b"R2_ACCESS_KEY_ID=$NOPE_UNSET\n", &["--no-promote"]);
    assert_eq!((o.status, o.err.clone()), (1, format!("{}: line 1: NOPE_UNSET: unbound variable\n", sb.p("r2.env"))));
    assert_eq!(sb.calls(), "");
    // a folder: the `.` on publish.sh's line 193 refuses it
    let mut sb = pub_sb("cr11");
    sb.unset("AWS_ACCESS_KEY_ID");
    sb.set("R2_CREDENTIALS_FILE", &sb.p("work"));
    let o = publish(&sb, &["--no-promote"]);
    assert_eq!(o.status, 1);
    assert!(o.err.ends_with(&format!(": .: {}: is a directory\n", sb.p("work"))) && o.err.lines().count() == 1, "{}", o.err);
    assert_eq!(sb.calls(), "");
    // a command that fails, under set -e
    let (sb, o) = with_creds(pub_sb("cr12"), b"R2_ACCESS_KEY_ID=x\nfalse\n", &[]);
    assert_eq!((o.status, sb.calls()), (1, String::new()));
    // exit, from the file, ends publish with its status; an exit 0 is a
    // file that was not read through, and nothing is published on it
    let (sb, o) = with_creds(pub_sb("cr13"), b"exit 3\n", &[]);
    assert_eq!((o.status, sb.calls()), (3, String::new()));
    let (sb, o) = with_creds(pub_sb("cr14"), b"echo said; exit 0\n", &[]);
    assert_eq!((o.status, o.out.as_str(), sb.calls()), (1, "", String::new()));
    assert_eq!(o.err, format!("said\npublish: {} ended before it was read through\n", sb.p("r2.env")));
}

// ============================ signals the program was started with ignored

#[test]
fn signals_ignored_at_the_start_stay_ignored_for_every_command() {
    let bit = |s: i32| 1u64 << (s - 1);
    for (i, ign) in [vec![libc::SIGHUP], vec![libc::SIGPIPE], vec![libc::SIGINT, libc::SIGTERM], vec![]].into_iter().enumerate() {
        let sb = night_sb(&format!("sig{i}"));
        sb.ans("check.sh", &format!("n=check; {SIGIGN}\n"));
        let o = spawn(&sb, "nightly", &["--check"], &ign).wait_with_output().unwrap();
        assert_eq!(o.status.code(), Some(0), "{}", String::from_utf8_lossy(&o.stderr));
        let m = ign_mask(&sb.calls(), "check");
        for s in [libc::SIGHUP, libc::SIGINT, libc::SIGTERM, libc::SIGPIPE] {
            assert_eq!(m & bit(s) != 0, ign.contains(&s), "signal {s}, mask {m:x}");
        }
    }
}

#[test]
fn a_hup_to_a_night_started_with_hup_ignored_does_not_end_it() {
    let sb = night_sb("sig10");
    sb.ans("check.sh", WAITING_CHECK);
    let child = spawn(&sb, "nightly", &["--check"], &[libc::SIGHUP]);
    wait_for(&sb.dir.join("started"));
    // SAFETY: a signal to the child this test started.
    unsafe { libc::kill(child.id() as i32, libc::SIGHUP) };
    std::thread::sleep(std::time::Duration::from_millis(100));
    std::fs::write(sb.dir.join("go"), "").unwrap();
    let o = child.wait_with_output().unwrap();
    assert_eq!(o.status.code(), Some(0), "{:?}", o.status);
    assert!(String::from_utf8_lossy(&o.stdout).contains("check: passed"));
}

#[test]
fn a_term_still_ends_the_night_through_its_exit_trap() {
    use std::os::unix::process::ExitStatusExt;
    let sb = night_sb("sig11");
    sb.ans("check.sh", WAITING_CHECK);
    let child = spawn(&sb, "nightly", &["--check"], &[]);
    wait_for(&sb.dir.join("started"));
    let scratch = || {
        std::fs::read_dir(&sb.dir)
            .unwrap()
            .filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().starts_with("pulsar-nightly-"))
            .count()
    };
    assert_eq!(scratch(), 1);
    // SAFETY: a signal to the child this test started.
    unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
    let o = child.wait_with_output().unwrap();
    std::fs::write(sb.dir.join("go"), "").unwrap();
    assert_eq!(o.status.signal(), Some(libc::SIGTERM));
    assert_eq!(scratch(), 0, "the trap removes the scratch folder");
}

#[test]
fn a_chunked_layout_whose_layers_cannot_be_counted_stops_the_build_before_anything_is_pushed() {
    for (says, status) in [("not json", 2), ("", 2), ("{\"Layers\":3}", 5), ("{}", 5)] {
        let mut sb = release_sb("layers");
        let skopeo = std::fs::read_to_string(sb.ans.join("skopeo")).unwrap();
        sb.ans("skopeo", &format!("case \"$1 $2\" in \"inspect oci:\"*) printf '%s\\n' \"${{INSPECT_SAYS}}\"; exit 0 ;; esac\n{skopeo}"));
        sb.set("INSPECT_SAYS", says);
        let o = release(&sb, &[]);
        assert_eq!(o.status, status, "{says}: {}", o.err);
        assert!(has(&o.err, "build: cannot count the layers of the chunked vanilla"), "{says}: {}", o.err);
        // the base stage's image is all that was pushed
        let pushed: Vec<String> = events(&sb).into_iter().filter(|l| l.starts_with("copy ")).collect();
        assert!(pushed.iter().all(|l| l.contains("pulsar-base:")), "{says}: {pushed:?}");
    }
}

#[test]
fn a_base_push_that_records_no_digest_stops_the_build_before_the_image_is_built_on_it() {
    let sb = release_sb("nodigest");
    let skopeo = std::fs::read_to_string(sb.ans.join("skopeo")).unwrap();
    sb.ans("skopeo", &format!("case \"$*\" in copy*pulsar-base:*) exit 0 ;; esac\n{skopeo}"));
    let o = release(&sb, &[]);
    assert_eq!(o.status, 1, "{}", o.err);
    assert!(has(&o.err, "build: skopeo wrote no digest to "), "{}", o.err);
    assert!(!has(&sb.calls(), "[--pull=never]"), "{}", sb.calls());
}

#[test]
fn a_term_stops_the_command_the_vanilla_ship_is_running_and_ends_the_build_by_it() {
    use std::os::unix::process::ExitStatusExt;
    let sb = release_sb("sig12");
    // the ship's check says which process it is, then waits
    sb.ans("diff-chunk-metadata.sh", "echo $$ > \"${S}/ship.pid\"\nexec /usr/bin/sleep 600\n");
    let (w, t) = (sb.p("work"), sb.p("token"));
    let child = spawn(
        &sb,
        "build",
        &[
            "--variant", "all", "--version", "44.20260927.0", "--push", "--no-wallpapers",
            "--signer-url", "http://10.0.0.5:8443", "--signer-token-file", &t, "--work", &w,
        ],
        &[],
    );
    wait_for(&sb.dir.join("ship.pid"));
    let ship: i32 = std::fs::read_to_string(sb.dir.join("ship.pid")).unwrap().trim().parse().unwrap();
    // the nvidia build is done: the build now waits for the ship
    for _ in 0..400 {
        if events(&sb).iter().any(|l| l == "build nvidia done") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    std::thread::sleep(std::time::Duration::from_millis(100));
    // SAFETY: a signal to the child this test started.
    unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
    let o = child.wait_with_output().unwrap();
    assert_eq!(o.status.signal(), Some(libc::SIGTERM), "{}", String::from_utf8_lossy(&o.stderr));
    assert!(!String::from_utf8_lossy(&o.stderr).contains("failed"), "{}", String::from_utf8_lossy(&o.stderr));
    // SAFETY: signal 0 only asks whether the process is there. Inside a
    // container whose PID 1 (timeout or /bin/sh) does not reap orphaned
    // children until it exits, a terminated child stays as a zombie (State: Z)
    // and kill(pid, 0) still answers 0.
    let gone = (0..200).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(10));
        if (unsafe { libc::kill(ship, 0) }) != 0 {
            return true;
        }
        std::fs::read_to_string(format!("/proc/{ship}/status"))
            .is_ok_and(|s| s.lines().any(|l| l.starts_with("State:\tZ")))
    });
    if !gone {
        // SAFETY: the sleep this test's stand-in started.
        unsafe { libc::kill(ship, libc::SIGKILL) };
    }
    assert!(gone, "the ship's command outlived the build");
    assert!(!events(&sb).iter().any(|l| l.starts_with("push ") && l.contains("latest")), "{:?}", events(&sb));
}

// =========================== the scripts' tools, run as the scripts ran them

#[test]
fn the_night_makes_hashes_and_removes_its_own_files_itself() {
    let scratch = |sb: &Sb| {
        std::fs::read_dir(&sb.dir).unwrap().filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().starts_with("pulsar-nightly-")).count()
    };
    for tool in ["mktemp", "rm", "date", "cat", "sed", "head"] {
        let sb = night_sb("tool1");
        let o = sb.run_path("nightly", &["--check"], &sb.path_without(tool));
        assert_eq!(o.status, 0, "{tool}: {}", o.err);
        assert!(has(&o.out, "check: passed"), "{tool}");
        assert_eq!(scratch(&sb), 0, "{tool}");
    }
    for tool in ["sha256sum", "cut", "sort", "grep", "uname"] {
        let sb = gate_sb("tool2");
        let with = sb.run("nightly", &["--base-check"]);
        let without = sb.run_path("nightly", &["--base-check"], &sb.path_without(tool));
        assert_eq!((without.status, &without.out, &without.err), (with.status, &with.out, &with.err), "{tool}");
        assert!(sb.calls().contains("skopeo"), "{tool}");
        assert_eq!(scratch(&sb), 0, "{tool}");
    }
}

#[test]
fn build_reads_dfs_answer_itself_and_stops_without_df() {
    let mut sb = build_sb("tool5");
    sb.set("PULSAR_MIN_FREE_GB", "10");
    let o = sb.run_path("build", &["--work", &sb.p("work"), "--no-wallpapers", "vanilla"], &sb.path_without("awk"));
    assert_eq!(o.status, 0, "{}", o.err);
    assert!(sb.calls().contains("podman [build]"));
    let o = sb.run_path("build", &["--work", &sb.p("work"), "--no-wallpapers", "vanilla"], &sb.path_without("df"));
    assert_eq!(o.status, 127);
    assert!(o.err.starts_with("build: cannot run df: "), "{}", o.err);
}

// ===================================================== the smaller answers

#[test]
fn a_min_free_gb_that_is_no_number_of_gb_stops_the_build_before_it_starts() {
    for floor in ["99999999999999999999", "ten", "-1", "+5"] {
        let mut sb = build_sb("minor1");
        sb.set("PULSAR_MIN_FREE_GB", floor);
        let o = sb.run("build", &["--work", &sb.p("work"), "--no-wallpapers"]);
        assert_eq!(o.status, 2, "{floor}");
        assert_eq!(o.err, format!("build: PULSAR_MIN_FREE_GB is not a whole number of GB: {floor}\n"));
        assert!(!has(&sb.calls(), "podman [build]"));
    }
}

#[test]
fn next_versions_fedora_prefix_is_text_not_a_pattern() {
    let sb = nv();
    sb.ans("oras", &format!("printf '%s\\n' 44.{}.1\n", day()));
    let o = sb.run("next-version", &["--fedora", "4.", "img"]);
    assert_eq!((o.status, o.out), (0, format!("4..{}.0\n", day())));
    let o = sb.run("next-version", &["--fedora", "4[", "img"]);
    assert_eq!((o.status, o.out), (0, format!("4[.{}.0\n", day())));
}

#[test]
fn a_work_folder_under_a_file_gets_mkdirs_own_message() {
    let sb = build_sb("minor3");
    std::fs::write(sb.dir.join("wf"), "").unwrap();
    let o = sb.run("build", &["--work", &sb.p("wf/sub")]);
    assert_eq!(o.status, 1);
    assert!(o.err.starts_with(&format!("build: cannot make {}: ", sb.p("wf/sub"))), "{}", o.err);
}

#[test]
fn a_digest_file_that_holds_anything_but_a_digest_is_refused() {
    for (i, bad) in [&b"sha256:aa\0aa\n"[..], b"sha256:aa\nsha256:bb\n", b"\n", b"sha256:aa bb\n"].iter().enumerate() {
        let sb = pub_sb(&format!("minor4{i}"));
        std::fs::write(sb.dir.join("work/digest-vanilla"), bad).unwrap();
        let o = publish(&sb, &[]);
        assert_eq!((o.status, o.err.clone()), (1, format!("publish: {} does not hold a digest\n", sb.p("work/digest-vanilla"))), "{i}");
        assert_eq!(sb.calls(), "", "{i}");
    }
}
