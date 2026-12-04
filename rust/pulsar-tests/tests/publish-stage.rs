//! tests/publish-stage.bats, in Rust: publish.sh --stage, a gated build
//! describes itself before its boot gate without becoming the release. The
//! real publish.sh, against a local bare repository standing in for the site
//! and stubs for everything that talks to a registry or R2 -- which record
//! what they were asked to do.

#[path = "common/release.rs"]
mod release;
use release::*;

const VERSION: &str = "44.20261001.3";

struct S {
    t: T,
    tree: String,
    site: String,
    calls: String,
    main_before: String,
    work: String,
}

fn setup() -> Option<S> {
    if !need_release() {
        return None;
    }
    let mut t = T::new(&["git", "jq"]);
    let calls = t.p("calls");
    write(&calls, "");
    t.setenv("CALLS", &calls);

    let tree = t.p("tree");
    std::fs::create_dir_all(format!("{tree}/scripts")).unwrap();
    std::fs::copy(rp("scripts/publish.sh"), format!("{tree}/scripts/publish.sh")).unwrap();
    write(&format!("{tree}/README.md"), "the OS repo\n");
    // the SBOM generator the vanilla image ships (the checkout has none): an
    // SBOM with enough packages to pass the sanity check
    write(
        &t.p("rpm-sbom"),
        "#!/usr/bin/env bash\njq -n '{packages: [range(150) | {name: \"p\\(.)\", versionInfo: \"1\"}]}'\n",
    );
    // the checkout's render-theme-wallpapers entry: writes down its arguments
    write_exec(
        std::path::Path::new(&format!("{tree}/scripts/render-theme-wallpapers")),
        &format!("#!/usr/bin/env bash\necho \"$*\" >> \"{}\"\n", t.p("uniforms-calls")),
    );

    // podman: only copying the generator out of the vanilla image and `run ...
    // cat manifest.json` are reached on this path
    t.stub(
        "podman",
        &format!(
            "#!/usr/bin/env bash
echo \"podman $*\" >> \"{calls}\"
case \"$*\" in
  \"run --rm --network=none ghcr.io/arclight-digital/pulsar:\"*\" cat /usr/libexec/pulsar/rpm-sbom\")
    cat \"{sbom}\" ;;
  *) echo '{{\"version\": \"{VERSION}\"}}' ;;
esac
",
            sbom = t.p("rpm-sbom")
        ),
    );
    t.stub("oras", &format!("#!/usr/bin/env bash\necho \"oras $*\" >> \"{calls}\"\n"));
    // aws: downloads fail as the CLI does for a missing key (no baseline yet,
    // so a baseline changelog); uploads record
    t.stub(
        "aws",
        &format!(
            "#!/usr/bin/env bash
echo \"aws $*\" >> \"{calls}\"
case \"$3\" in s3://*) echo \"fatal error: An error occurred (404) when calling the HeadObject operation: Not Found\" >&2; exit 1 ;; esac
exit 0
"
        ),
    );

    // the site: main with what publish_site reads and writes
    let site = t.p("site.git");
    let w = t.p("seed");
    t.sh(&format!(
        "git init -q --bare -b main '{site}'
         git init -q -b main '{w}'
         mkdir -p '{w}/src/data'
         echo '{{}}' > '{w}/src/data/changelog.json'
         echo '{{}}' > '{w}/src/data/manifest.json'
         echo 'README.md' > '{w}/upstream.list'
         git -C '{w}' add -A
         git -C '{w}' -c user.name=t -c user.email=t@t commit -q -m seed
         git -C '{w}' push -q '{site}' main"
    ));
    let main_before = t.sh(&format!("git -C '{site}' rev-parse main"));

    let work = t.p("work");
    std::fs::create_dir_all(&work).unwrap();
    write(&format!("{work}/digest-vanilla"), "sha256:aaaa\n");
    write(&format!("{work}/digest-nvidia"), "sha256:bbbb\n");
    for (k, v) in [
        ("WORK", work.as_str()),
        ("R2_BUCKET", "pulsar-artifacts"),
        ("R2_ENDPOINT", "https://r2.example"),
        ("AWS_ACCESS_KEY_ID", "k"),
        ("AWS_SECRET_ACCESS_KEY", "s"),
        ("GIT_AUTHOR_NAME", "t"),
        ("GIT_AUTHOR_EMAIL", "t@t"),
        ("GIT_COMMITTER_NAME", "t"),
        ("GIT_COMMITTER_EMAIL", "t@t"),
    ] {
        t.setenv(k, v);
    }
    Some(S { t, tree, site, calls, main_before, work })
}

fn publish(s: &S, extra: &[&str]) -> Out {
    let site = format!("file://{}", s.site);
    let mut a = vec![
        "--version",
        VERSION,
        "--image",
        "ghcr.io/arclight-digital/pulsar",
        "--image-nvidia",
        "ghcr.io/arclight-digital/pulsar-nvidia",
        "--work",
        &s.work,
        "--site-repo",
        &site,
        "--branch",
        "main",
    ];
    a.extend_from_slice(extra);
    s.t.run_sep(&format!("{}/scripts/publish.sh", s.tree), &a)
}

/// git ... in the site, its exit status and output
fn git(s: &S, args: &str) -> (i32, String) {
    let o = s.t.run_env("bash", &["-c", &format!("git -C '{}' {args}", s.site)], &[], true);
    (o.status, o.output)
}

#[test]
fn stage_commits_the_site_to_release_version_and_leaves_main_alone() {
    let Some(s) = setup() else { return };
    let o = publish(&s, &["--stage"]);
    assert_eq!(o.status, 0, "{}\n{}", o.output, o.stderr);
    assert_eq!(git(&s, "rev-parse main").1, s.main_before);
    // the site's theme uniforms, by the checkout's entry, exported
    let u = read(&s.t.p("uniforms-calls"));
    assert!(
        u.lines().any(|l| l.starts_with("--uniforms ") && l.ends_with("/upstream/theme-uniforms.json")),
        "{u}"
    );
    assert!(!o.err_has("could not export the theme uniforms"), "{}", o.stderr);
    assert_eq!(git(&s, &format!("rev-parse -q --verify refs/heads/release/{VERSION}")).0, 0);
    assert_eq!(git(&s, &format!("rev-parse release/{VERSION}^")).1, s.main_before);
    assert!(git(&s, &format!("show release/{VERSION}:src/data/manifest.json")).1.contains(VERSION));
    assert!(o.has(&format!("staged {VERSION}")), "{}", o.output);
}

#[test]
fn stage_writes_the_per_build_r2_keys_and_none_of_the_pointers() {
    let Some(s) = setup() else { return };
    let o = publish(&s, &["--stage"]);
    assert_eq!(o.status, 0, "{}", o.stderr);
    let calls = read(&s.calls);
    assert!(calls.contains(&format!("s3://pulsar-artifacts/pulsar/sbom/{VERSION}-vanilla.spdx.json")), "{calls}");
    assert!(calls.contains(&format!("s3://pulsar-artifacts/pulsar/changelog/{VERSION}.json")), "{calls}");
    let moved: Vec<&str> = calls
        .lines()
        .filter(|l| l.starts_with("aws s3 cp /"))
        .filter(|l| l.contains("-latest.spdx.json") || l.contains("changelog/latest.json"))
        .collect();
    assert!(moved.is_empty(), "a moving pointer was written: {moved:?}");
    // and the SBOMs are attached to the pushed digests, as for any build
    assert!(
        calls.lines().any(|l| l.starts_with("oras attach ") && l.contains("pulsar@sha256:aaaa")),
        "{calls}"
    );
}

#[test]
fn without_stage_the_site_commit_lands_on_main_and_the_pointers_move() {
    let Some(s) = setup() else { return };
    let o = publish(&s, &[]);
    assert_eq!(o.status, 0, "{}", o.stderr);
    assert_ne!(git(&s, "rev-parse main").1, s.main_before);
    assert_ne!(git(&s, &format!("rev-parse -q --verify refs/heads/release/{VERSION}")).0, 0);
    // an upload, from the stage: the baseline download names the same key
    let calls = read(&s.calls);
    assert!(
        calls.lines().any(|l| l.starts_with("aws s3 cp /")
            && l.contains(" s3://pulsar-artifacts/pulsar/sbom/vanilla-latest.spdx.json ")),
        "{calls}"
    );
}

#[test]
fn stage_and_no_promote_together_are_refused() {
    let Some(s) = setup() else { return };
    let o = publish(&s, &["--stage", "--no-promote"]);
    assert_ne!(o.status, 0);
    assert!(o.err_has("pass one"), "{}", o.stderr);
}
