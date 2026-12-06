//! tests/publish.bats, in Rust: publish.sh, everything after the push that
//! tells people an update exists.
//!
//! It writes three things users and the next night read: the R2 pointers
//! (vanilla-latest.spdx.json is the baseline tomorrow's changelog diffs
//! against), the site commit (the page that says what changed), and the SBOMs
//! on the images. Each has failed quietly before: an all-zeros baseline
//! changelog was one missing credential away from blanking the published one,
//! the first site commit was skipped because `git diff` ignores untracked
//! files, a rebase silently reverted a renderer fix, and a hand-run build used
//! to define the baseline the next scheduled build diffed against.
//! publish-stage.rs covers --stage; this covers the rest.
//!
//! The real publish.sh runs against a local bare repository standing in for the
//! site. aws is a fake R2 backed by a directory, so a test can read back what
//! was uploaded and in what order. podman answers the three questions
//! publish.sh asks it: the SBOM generator the vanilla image ships, the image's
//! baked manifest and the changelog diff, which the stub runs for real -- the
//! sbom-changelog.sh publish copied into the stage, inside the stage directory
//! it was handed, with the environment it was handed.

#[path = "common/release.rs"]
mod release;
use release::*;
use serde_json::Value;

const VERSION: &str = "44.20261011.2";
const BUCKET: &str = "pulsar-artifacts";

const SBOM_GEN: &str = r#"#!/usr/bin/env bash
case "$1" in *nvidia*) n="${SBOM_N_NVIDIA:-151}" ;; *) n="${SBOM_N_VANILLA:-150}" ;; esac
jq -n --arg ref "$1" --argjson n "${n}" \
  '{spdxVersion: "SPDX-2.3", name: $ref, packages: [range($n) | {name: "p\(.)", versionInfo: "1-1.fc44"}]}'
"#;

/// `aws s3 cp SRC DST --endpoint-url URL`, against ${R2}/<bucket>/<key>. A
/// missing key fails the way the CLI does (a 404 on HeadObject, exit 1); a
/// missing local file is refused before any request.
const AWS: &str = r#"#!/usr/bin/env bash
echo "aws $*" >> "${CALLS}"
echo "${AWS_ACCESS_KEY_ID:-}|${AWS_SECRET_ACCESS_KEY:-}|${AWS_DEFAULT_REGION:-}|${AWS_REQUEST_CHECKSUM_CALCULATION:-}" >> "${AWS_ENV}"
[ "$1 $2" = "s3 cp" ] && [ "$5" = --endpoint-url ] && [ -n "$6" ] || { echo "aws stub: unexpected: $*" >&2; exit 252; }
case "$3" in
  s3://*)
    [ -f "${R2}/${3#s3://}" ] || { echo "fatal error: An error occurred (404) when calling the HeadObject operation: Not Found" >&2; exit 1; }
    cp "${R2}/${3#s3://}" "$4" ;;
  *)
    [ -f "$3" ] || { echo "The user-provided path $3 does not exist." >&2; exit 255; }
    mkdir -p "$(dirname "${R2}/${4#s3://}")"
    cp "$3" "${R2}/${4#s3://}" ;;
esac
"#;

/// podman run --rm --network=none <vanilla> cat rpm-sbom, podman run <image>
/// cat manifest.json, and the changelog diff:
/// podman run --rm -v <stage>:/w:z -w /w -e K=V... fedora:44 bash -c '<cmd>'
const PODMAN: &str = r#"#!/usr/bin/env bash
echo "podman $*" >> "${CALLS}"
[ "$1" = run ] || exit 125
shift
vol= net= envs=()
while [ $# -gt 0 ]; do
  case "$1" in
    --rm) ;;
    --network=none) net=none ;;
    -v) vol="${2%:/w:z}"; shift ;;
    -w) shift ;;
    -e) envs+=("$2"); shift ;;
    *) break ;;
  esac
  shift
done
image="$1"; shift
case "${image}" in
  *pulsar-nvidia:44)
    [ "$*" = "cat /usr/share/pulsar/manifest.json" ] || exit 1
    printf '{"image":"pulsar-nvidia","variant":"nvidia-open","release":"26.10.1","version":"%s","base":"fedora-silverblue:44","built":"%s","kernel":"7.2.8-200.fc44.x86_64","nvidia_driver":"615.71.09"}\n' \
      "${MANIFEST_VERSION}" "${MANIFEST_BUILT:-2026-10-11T02:19:33Z}" ;;
  *pulsar:44)
    if [ "$*" = "cat /usr/libexec/pulsar/rpm-sbom" ] && [ "${net}" = none ]; then
      cat "${SBOM_GEN}"; exit
    fi
    [ "$*" = "cat /usr/share/pulsar/manifest.json" ] || exit 1
    printf '{"image":"pulsar","variant":"vanilla","release":"26.10.1","version":"%s","base":"fedora-silverblue:44","built":"%s","kernel":"7.2.8-200.fc44.x86_64"}\n' \
      "${MANIFEST_VERSION}" "${MANIFEST_BUILT:-2026-10-11T02:19:33Z}" ;;
  registry.fedoraproject.org/fedora:44)
    [ -n "${vol}" ] || exit 1
    cd "${vol}" && env "${envs[@]}" "$@" ;;
  *) exit 125 ;;
esac
"#;

struct S {
    t: T,
    tree: String,
    site: String,
    calls: String,
    r2: String,
    work: String,
    main_before: String,
}

fn setup() -> Option<S> {
    if !need_release() {
        return None;
    }
    // rpmdev-vercmp for the changelog diff the podman stub runs
    let mut t = T::new(&["git", "jq", "rpmdev-vercmp"]);
    t.setenv("FEDORA_VERSION", "44");
    // Nothing from the user's git config: a credential helper there must never
    // see a test's token (2026-09-27), and a signing setting would fail commits.
    for (k, v) in [
        ("GIT_CONFIG_GLOBAL", "/dev/null"),
        ("GIT_CONFIG_NOSYSTEM", "1"),
        ("GIT_AUTHOR_NAME", "t"),
        ("GIT_AUTHOR_EMAIL", "t@t"),
        ("GIT_COMMITTER_NAME", "t"),
        ("GIT_COMMITTER_EMAIL", "t@t"),
    ] {
        t.setenv(k, v);
    }
    let calls = t.p("calls");
    write(&calls, "");
    t.setenv("CALLS", &calls);

    let tree = t.p("tree");
    std::fs::create_dir_all(format!("{tree}/scripts")).unwrap();
    std::fs::create_dir_all(format!("{tree}/docs/guides")).unwrap();
    std::fs::copy(rp("scripts/publish.sh"), format!("{tree}/scripts/publish.sh")).unwrap();
    write(&format!("{tree}/README.md"), "the OS repo\n");
    write(&format!("{tree}/docs/agents.md"), "a doc\n");
    write(&format!("{tree}/docs/guides/steam.md"), "a nested doc\n");
    // The SBOM generator, which publish.sh copies out of the vanilla image
    let gen = t.p("rpm-sbom");
    write(&gen, SBOM_GEN);
    t.setenv("SBOM_GEN", &gen);
    // the checkout's render-theme-wallpapers entry: writes down its arguments
    // and exits 0 having written nothing
    write_exec(
        std::path::Path::new(&format!("{tree}/scripts/render-theme-wallpapers")),
        &format!("#!/usr/bin/env bash\necho \"$*\" >> \"{}\"\n", t.p("uniforms-calls")),
    );

    let r2 = t.p("r2");
    std::fs::create_dir_all(&r2).unwrap();
    t.setenv("R2", &r2);
    let aws_env = t.p("aws-env");
    write(&aws_env, "");
    t.setenv("AWS_ENV", &aws_env);
    t.stub("aws", AWS);
    t.stub("podman", PODMAN);
    // dnf5 inside that container: jq and rpmdevtools are already "installed"
    t.stub("dnf5", "#!/usr/bin/env bash\nexit 0\n");
    t.stub("oras", &format!("#!/usr/bin/env bash\necho \"oras $*\" >> \"{calls}\"\n"));
    // the retry backoff, minus the waiting
    t.stub("sleep", &format!("#!/usr/bin/env bash\necho \"sleep $*\" >> \"{calls}\"\n"));
    t.setenv("MANIFEST_VERSION", VERSION);

    // not exported: publish.sh's own WORK comes from --work or PULSAR_BUILD_WORK
    let work = t.p("work");
    std::fs::create_dir_all(&work).unwrap();
    write(&format!("{work}/digest-vanilla"), "sha256:aaaa\n");
    write(&format!("{work}/digest-nvidia"), "sha256:bbbb\n");
    for (k, v) in [
        ("R2_BUCKET", BUCKET),
        ("R2_ENDPOINT", "https://r2.example"),
        ("AWS_ACCESS_KEY_ID", "k"),
        ("AWS_SECRET_ACCESS_KEY", "s"),
    ] {
        t.setenv(k, v);
    }
    let site = t.p("site.git");
    let mut s = S { t, tree, site, calls, r2, work, main_before: String::new() };
    s.seed_site(Some("README.md"), &[]);
    Some(s)
}

impl S {
    /// A bare site repo whose main has the data files, an upstream.list
    /// naming `list` (None: no upstream.list), and the path=content pairs.
    fn seed_site(&mut self, list: Option<&str>, kv: &[(&str, &str)]) {
        let w = self.t.p("seed");
        let _ = std::fs::remove_dir_all(&self.site);
        let _ = std::fs::remove_dir_all(&w);
        self.t.sh(&format!("git init -q --bare -b main '{}' && git init -q -b main '{w}'", self.site));
        write(&format!("{w}/src/data/changelog.json"), "{}\n");
        write(&format!("{w}/src/data/manifest.json"), "{}\n");
        if let Some(l) = list {
            write(&format!("{w}/upstream.list"), &format!("{l}\n"));
        }
        for (k, v) in kv {
            write(&format!("{w}/{k}"), &format!("{v}\n"));
        }
        self.t.sh(&format!(
            "git -C '{w}' add -A && git -C '{w}' commit -q -m seed && git -C '{w}' push -q '{}' main",
            self.site
        ));
        self.main_before = self.main();
    }

    fn script(&self) -> String {
        format!("{}/scripts/publish.sh", self.tree)
    }

    fn publish_env(&self, env: &[(&str, &str)], extra: &[&str]) -> Out {
        let site = format!("file://{}", self.site);
        let mut a = vec![
            "--version",
            VERSION,
            "--image",
            "ghcr.io/arclight-digital/pulsar",
            "--image-nvidia",
            "ghcr.io/arclight-digital/pulsar-nvidia",
            "--work",
            &self.work,
            "--site-repo",
            &site,
            "--branch",
            "main",
        ];
        a.extend_from_slice(extra);
        self.t.run_env(&self.script(), &a, env, true)
    }

    fn publish(&self, extra: &[&str]) -> Out {
        self.publish_env(&[], extra)
    }

    fn git(&self, args: &str) -> (i32, String) {
        let o = self.t.run_env("bash", &["-c", &format!("git -C '{}' {args}", self.site)], &[], true);
        (o.status, o.output)
    }

    fn main(&self) -> String {
        self.git("rev-parse main").1
    }

    fn main_moved(&self) {
        assert_ne!(self.main(), self.main_before, "main did not move");
    }

    fn main_unmoved(&self) {
        assert_eq!(self.main(), self.main_before, "main moved");
    }

    /// git show main:<path>, or None
    fn on_main(&self, p: &str) -> Option<String> {
        let (c, o) = self.git(&format!("show 'main:{p}'"));
        (c == 0).then_some(o)
    }

    fn calls(&self) -> String {
        read(&self.calls)
    }

    /// R2 keys in upload order
    fn uploads(&self) -> Vec<String> {
        let pre = format!(" s3://{BUCKET}/");
        self.calls()
            .lines()
            .filter_map(|l| {
                let rest = l.strip_prefix("aws s3 cp /")?;
                let sp = rest.find(' ')?;
                let rest = rest[sp..].strip_prefix(&pre)?;
                let end = rest.find(' ')?;
                Some(rest[..end].to_string())
            })
            .collect()
    }

    fn nothing_uploaded(&self) {
        assert!(self.uploads().is_empty(), "uploaded: {:?}", self.uploads());
    }

    fn nothing_attached(&self) {
        assert!(!self.calls().lines().any(|l| l.starts_with("oras attach")), "{}", self.calls());
    }

    fn in_r2(&self, key: &str) -> String {
        read(&format!("{}/{BUCKET}/{key}", self.r2))
    }

    fn calls_empty(&self) {
        assert!(self.calls().is_empty(), "{}", self.calls());
    }

    /// A PATH with what publish.sh needs to reach its tool checks, the stubs,
    /// and not `tool`, which is also taken out of the stubs.
    fn without(&self, tool: &str) -> String {
        let sandbox = self.t.p("sandbox");
        std::fs::create_dir_all(&sandbox).unwrap();
        for x in ["bash", "dirname", "jq", "git"] {
            let _ = std::fs::remove_file(format!("{sandbox}/{x}"));
            std::os::unix::fs::symlink(host_tool(x).unwrap(), format!("{sandbox}/{x}")).unwrap();
        }
        let _ = std::fs::remove_file(self.t.bin.join(tool));
        let _ = std::fs::remove_file(format!("{sandbox}/{tool}"));
        format!("{}:{sandbox}", self.t.bin.display())
    }

    /// git, logging every call; on the first push (with `race`), somebody
    /// else's commit lands on main first, so that push is rejected the way a
    /// lost race really is.
    fn git_wrapper(&mut self, race: bool) {
        let real = host_tool("git").unwrap().to_string_lossy().into_owned();
        let gitlog = self.t.p("git.log");
        let credlog = self.t.p("cred.log");
        self.t.setenv("GITLOG", &gitlog);
        self.t.setenv("CREDLOG", &credlog);
        self.t.setenv("RACE", if race { "yes" } else { "no" });
        let d = self.t.d();
        let site = &self.site;
        self.t.stub(
            "git",
            &format!(
                r#"#!/usr/bin/env bash
printf '%s\n' "$*" >> "${{GITLOG}}"
for a in "$@"; do
  case "${{a}}" in "credential.helper=store --file="*) cat "${{a#credential.helper=store --file=}}" >> "${{CREDLOG}}" ;; esac
done
if [ "${{RACE}}" = yes ] && [[ " $* " == *" push "* ]] && [ ! -e "{d}/raced" ]; then
  touch "{d}/raced"
  w="{d}/other"
  "{real}" clone -q "{site}" "${{w}}"
  echo "a hand-written fix" > "${{w}}/NOTES"
  "{real}" -C "${{w}}" add NOTES
  "{real}" -C "${{w}}" commit -q -m "somebody else"
  "{real}" -C "${{w}}" push -q origin main
fi
exec "{real}" "$@"
"#
            ),
        );
    }
}

fn json(s: &str) -> Value {
    serde_json::from_str(s).unwrap_or_else(|e| panic!("not JSON ({e}): {s}"))
}

fn ok(o: &Out) {
    assert_eq!(o.status, 0, "status {}\n{}\n{}", o.status, o.output, o.stderr);
}

/// A value as text: a string as itself, null as "null", anything else as JSON
fn r(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        v => v.to_string(),
    }
}

// What it refuses, before anything is attached, uploaded or committed.

#[test]
fn an_ambient_version_is_not_a_version_version_is_still_required() {
    let Some(s) = setup() else { return };
    let site = format!("file://{}", s.site);
    let o = s.t.run_env(
        &s.script(),
        &["--image", "ghcr.io/arclight-digital/pulsar", "--image-nvidia", "ghcr.io/arclight-digital/pulsar-nvidia", "--work", &s.work, "--site-repo", &site],
        &[("VERSION", "44.20260101.0")],
        true,
    );
    assert_eq!(o.status, 1, "{}", o.stderr);
    assert_eq!(o.stderr, "publish: --version is required");
    s.calls_empty();
}

#[test]
fn no_image_names_is_refused_by_name_not_by_an_unbound_variable() {
    let Some(s) = setup() else { return };
    let o = s.t.run_sep(&s.script(), &["--version", VERSION, "--work", &s.work]);
    assert_eq!(o.status, 1, "{}", o.stderr);
    assert_eq!(o.stderr, "publish: --image (or $IMAGE) is required");
    let o = s.t.run_sep(&s.script(), &["--version", VERSION, "--work", &s.work, "--image", "ghcr.io/arclight-digital/pulsar"]);
    assert_eq!(o.status, 1, "{}", o.stderr);
    assert_eq!(o.stderr, "publish: --image-nvidia (or $IMAGE_NVIDIA) is required");
    s.calls_empty();
}

fn missing(tool: &str, want: &str) {
    let Some(s) = setup() else { return };
    let path = s.without(tool);
    let o = s.t.run_env(
        &s.script(),
        &["--version", VERSION, "--image", "ghcr.io/arclight-digital/pulsar", "--image-nvidia", "ghcr.io/arclight-digital/pulsar-nvidia", "--work", &s.work],
        &[("PATH", &path)],
        true,
    );
    assert_eq!(o.status, 1, "{}", o.stderr);
    assert_eq!(o.stderr, want);
    s.calls_empty();
}

#[test]
fn a_missing_podman_is_named_before_anything_is_described() {
    missing("podman", "publish: missing: podman");
}

#[test]
fn a_missing_oras_is_named_before_anything_is_described() {
    missing("oras", "publish: missing: oras (attaches the SBOMs to the images)");
}

#[test]
fn promoting_without_aws_is_refused_before_anything_is_described() {
    missing("aws", "publish: missing: aws (the R2 client; install awscli or pass --dry-run)");
}

#[test]
fn a_build_with_no_recorded_digest_is_refused_not_attached_to_an_empty_one() {
    let Some(s) = setup() else { return };
    std::fs::remove_file(format!("{}/digest-nvidia", s.work)).unwrap();
    let o = s.publish(&[]);
    assert_eq!(o.status, 1, "{}", o.stderr);
    assert!(o.err_has("no nvidia digest"), "{}", o.stderr);
    std::fs::remove_file(format!("{}/digest-vanilla", s.work)).unwrap();
    let o = s.publish(&[]);
    assert_eq!(o.status, 1, "{}", o.stderr);
    assert!(o.err_has("no vanilla digest"), "{}", o.stderr);
    s.nothing_attached();
    s.nothing_uploaded();
}

#[test]
fn an_unreadable_site_token_stops_the_night_before_anything_is_published() {
    let Some(s) = setup() else { return };
    let tok = s.t.p("no-such-token");
    let o = s.publish(&["--git-token-file", &tok]);
    assert_eq!(o.status, 1, "{}", o.stderr);
    assert!(o.err_has(&format!("cannot read {tok}")), "{}", o.stderr);
    s.nothing_attached();
    s.nothing_uploaded();
    s.main_unmoved();
}

#[test]
fn an_sbom_with_too_few_packages_is_refused_before_it_is_attached_anywhere() {
    let Some(s) = setup() else { return };
    let o = s.publish_env(&[("SBOM_N_VANILLA", "50")], &[]);
    assert_eq!(o.status, 1, "{}", o.stderr);
    assert!(o.err_has("sbom-vanilla has only 50 packages"), "{}", o.stderr);
    s.nothing_attached();
    s.nothing_uploaded();
}

#[test]
fn an_nvidia_sbom_smaller_than_vanilla_s_means_the_wrong_image_was_read() {
    // nvidia is built FROM vanilla, so it can only ever carry more
    let Some(s) = setup() else { return };
    let o = s.publish_env(&[("SBOM_N_NVIDIA", "140")], &[]);
    assert_eq!(o.status, 1, "{}", o.stderr);
    assert!(o.err_has("nvidia (140) has fewer packages than vanilla (150)"), "{}", o.stderr);
    s.nothing_attached();
    s.nothing_uploaded();
}

// R2: how it is reached, and what it is told.

fn aws_env_fields(s: &S, a: usize, b: usize) -> String {
    let mut v: Vec<String> = read(&s.t.p("aws-env"))
        .lines()
        .map(|l| {
            let f: Vec<&str> = l.split('|').collect();
            format!("{}|{}", f[a - 1], f[b - 1])
        })
        .collect();
    v.sort();
    v.dedup();
    v.join("\n")
}

#[test]
fn r2_credentials_come_from_the_build_host_s_file_in_its_r2_spelling() {
    // exactly what spawn-builder.sh writes to r2.env
    let Some(mut s) = setup() else { return };
    s.t.env.retain(|(k, _)| k != "AWS_ACCESS_KEY_ID" && k != "AWS_SECRET_ACCESS_KEY");
    let f = s.t.p("r2.env");
    s.t.setenv("R2_CREDENTIALS_FILE", &f);
    write(&f, "R2_ACCESS_KEY_ID=r2-key-id\nR2_SECRET_ACCESS_KEY=r2-secret\n");
    let o = s.publish(&[]);
    ok(&o);
    assert!(!s.uploads().is_empty());
    assert_eq!(aws_env_fields(&s, 1, 2), "r2-key-id|r2-secret");
}

#[test]
fn an_unreadable_r2_credentials_file_is_refused_before_anything_is_described() {
    let Some(mut s) = setup() else { return };
    s.t.env.retain(|(k, _)| k != "AWS_ACCESS_KEY_ID" && k != "AWS_SECRET_ACCESS_KEY");
    let f = s.t.p("no-such-r2.env");
    s.t.setenv("R2_CREDENTIALS_FILE", &f);
    let o = s.publish(&[]);
    assert_eq!(o.status, 1, "{}", o.stderr);
    assert_eq!(o.stderr, format!("publish: cannot read {f}"));
    s.calls_empty();
}

#[test]
fn r2_is_reached_at_the_account_s_endpoint_in_region_auto_with_the_checksums_it_accepts() {
    let Some(mut s) = setup() else { return };
    s.t.env.retain(|(k, _)| k != "R2_ENDPOINT");
    s.t.setenv("R2_ACCOUNT_ID", "0123abcd");
    let o = s.publish(&[]);
    ok(&o);
    // every call, the baseline download included
    let calls = s.calls();
    let aws: Vec<&str> = calls.lines().filter(|l| l.starts_with("aws ")).collect();
    assert!(!aws.is_empty());
    assert!(
        aws.iter().all(|l| l.ends_with("--endpoint-url https://0123abcd.r2.cloudflarestorage.com")),
        "{calls}"
    );
    assert_eq!(aws_env_fields(&s, 3, 4), "auto|when_required");
}

#[test]
fn promoting_with_no_r2_is_refused_and_says_what_to_set() {
    // An all-zeros changelog would otherwise be committed over the real one.
    let Some(mut s) = setup() else { return };
    s.t.env.retain(|(k, _)| k != "R2_BUCKET");
    let o = s.publish(&[]);
    assert_eq!(o.status, 1, "{}", o.stderr);
    for w in [
        "R2 is not configured",
        "R2_ENDPOINT), and either AWS_ACCESS_KEY_ID/AWS_SECRET_ACCESS_KEY or",
        "R2_CREDENTIALS_FILE pointing at a file that sets them",
        "PULSAR_PUBLISH",
    ] {
        assert!(o.err_has(w), "{w}\n{}", o.stderr);
    }
    s.nothing_uploaded();
    s.main_unmoved();
}

// The pointers. A promoted build moves them; nothing else ever does.

/// build.sh's exit 4: vanilla shipped, nvidia held back, the reason in --work.
fn hold_nvidia(s: &S) {
    let _ = std::fs::remove_file(format!("{}/digest-nvidia", s.work));
    write(&format!("{}/nvidia-held", s.work), "the nvidia image did not build\n");
}

#[test]
fn nvidia_held_back_vanilla_alone_is_described_and_promoted_and_nvidia_latest_stays_put() {
    let Some(s) = setup() else { return };
    hold_nvidia(&s);
    write(&format!("{}/{BUCKET}/pulsar/sbom/nvidia-latest.spdx.json", s.r2), "{\"name\":\"last good nvidia\"}\n");
    let o = s.publish(&[]);
    ok(&o);
    assert_eq!(
        s.uploads().join("\n"),
        format!(
            "pulsar/sbom/{VERSION}-vanilla.spdx.json\npulsar/changelog/{VERSION}.json\npulsar/changelog/latest.json\npulsar/sbom/vanilla-latest.spdx.json"
        )
    );
    assert_eq!(r(&json(&s.in_r2("pulsar/sbom/nvidia-latest.spdx.json"))["name"]), "last good nvidia");
    assert!(!exists(&format!("{}/publish/sbom-nvidia.spdx.json", s.work)));
    // one SBOM attached, to vanilla
    let calls = s.calls();
    assert_eq!(calls.lines().filter(|l| l.starts_with("oras attach")).count(), 1, "{calls}");
    assert!(
        calls.lines().any(|l| l.starts_with("oras attach ") && l.contains("ghcr.io/arclight-digital/pulsar@sha256:aaaa ")),
        "{calls}"
    );
    // why, where a reader looks: the published changelog and the page
    assert_eq!(r(&json(&s.in_r2("pulsar/changelog/latest.json"))["held"]["nvidia"]), "the nvidia image did not build");
    assert_eq!(r(&json(&s.on_main("src/data/changelog.json").unwrap())["held"]["nvidia"]), "the nvidia image did not build");
    // the card is vanilla's own manifest, not a stale local nvidia image's
    assert_eq!(r(&json(&s.on_main("src/data/manifest.json").unwrap())["variant"]), "vanilla");
}

#[test]
fn nvidia_held_back_and_staged_vanilla_s_per_build_keys_only() {
    let Some(s) = setup() else { return };
    hold_nvidia(&s);
    let o = s.publish(&["--stage"]);
    ok(&o);
    assert_eq!(
        s.uploads().join("\n"),
        format!("pulsar/sbom/{VERSION}-vanilla.spdx.json\npulsar/changelog/{VERSION}.json")
    );
    let held = json(&s.in_r2(&format!("pulsar/changelog/{VERSION}.json")))["held"]["nvidia"].clone();
    assert!(held.as_str().is_some_and(|h| !h.is_empty()), "{held}");
}

#[test]
fn a_hold_file_beside_a_recorded_nvidia_digest_is_not_a_hold_the_digest_wins() {
    let Some(s) = setup() else { return };
    write(&format!("{}/nvidia-held", s.work), "an old reason\n");
    let o = s.publish(&[]);
    ok(&o);
    assert!(s.uploads().iter().any(|u| u == "pulsar/sbom/nvidia-latest.spdx.json"), "{:?}", s.uploads());
    assert_eq!(r(&json(&s.in_r2("pulsar/changelog/latest.json"))["held"]), "null");
    assert_eq!(r(&json(&s.on_main("src/data/manifest.json").unwrap())["variant"]), "nvidia-open");
}

#[test]
fn the_sboms_are_made_by_the_generator_the_vanilla_image_ships_with_no_network() {
    let Some(s) = setup() else { return };
    let o = s.publish(&[]);
    ok(&o);
    let calls = s.calls();
    assert_eq!(calls.lines().filter(|l| l.contains("/usr/libexec/pulsar/rpm-sbom")).count(), 1, "{calls}");
    assert!(
        calls.lines().any(|l| l == "podman run --rm --network=none ghcr.io/arclight-digital/pulsar:44 cat /usr/libexec/pulsar/rpm-sbom"),
        "{calls}"
    );
    assert!(executable(&format!("{}/publish/rpm-sbom", s.work)));
}

#[test]
fn an_image_without_the_generator_stops_the_run_before_anything_is_described() {
    let Some(s) = setup() else { return };
    std::fs::remove_file(s.t.p("rpm-sbom")).unwrap();
    let o = s.publish(&[]);
    assert_eq!(o.status, 1, "{}", o.stderr);
    assert!(
        o.err_has("publish: could not copy /usr/libexec/pulsar/rpm-sbom out of ghcr.io/arclight-digital/pulsar:44"),
        "{}",
        o.stderr
    );
    s.nothing_attached();
    s.nothing_uploaded();
    s.main_unmoved();
}

#[test]
fn a_promoted_build_writes_its_own_keys_then_the_pointers_vanilla_latest_last() {
    let Some(s) = setup() else { return };
    let o = s.publish(&[]);
    ok(&o);
    // the site's theme uniforms, by the checkout's entry, exported
    assert_eq!(
        chomp(&read(&s.t.p("uniforms-calls"))),
        format!("--uniforms {}/publish/site/upstream/theme-uniforms.json", s.work)
    );
    assert!(!o.err_has("could not export the theme uniforms"), "{}", o.stderr);
    // The per-build key names are what the build host copies onto the pointers
    // when it releases a staged build (spawn-builder.sh r2_pointers).
    assert_eq!(
        s.uploads().join("\n"),
        format!(
            "pulsar/sbom/{VERSION}-vanilla.spdx.json\npulsar/sbom/{VERSION}-nvidia.spdx.json\npulsar/changelog/{VERSION}.json\npulsar/changelog/latest.json\npulsar/sbom/nvidia-latest.spdx.json\npulsar/sbom/vanilla-latest.spdx.json"
        )
    );
    // and each describes the image it is named for
    assert_eq!(r(&json(&s.in_r2(&format!("pulsar/sbom/{VERSION}-vanilla.spdx.json")))["name"]), "ghcr.io/arclight-digital/pulsar:44");
    assert_eq!(r(&json(&s.in_r2(&format!("pulsar/sbom/{VERSION}-nvidia.spdx.json")))["name"]), "ghcr.io/arclight-digital/pulsar-nvidia:44");
    assert_eq!(r(&json(&s.in_r2("pulsar/sbom/vanilla-latest.spdx.json"))["name"]), "ghcr.io/arclight-digital/pulsar:44");
    assert_eq!(json(&s.in_r2("pulsar/sbom/nvidia-latest.spdx.json"))["packages"].as_array().map(|a| a.len()), Some(151));
    assert_eq!(r(&json(&s.in_r2("pulsar/changelog/latest.json"))["to"]["ref"]), "ghcr.io/arclight-digital/pulsar@sha256:aaaa");
    assert!(o.has(&format!("published {VERSION}")), "{}", o.output);
}

#[test]
fn no_promote_writes_its_own_keys_and_never_a_pointer_or_the_site() {
    let Some(s) = setup() else { return };
    let o = s.publish(&["--no-promote"]);
    ok(&o);
    assert_eq!(
        s.uploads().join("\n"),
        format!("pulsar/sbom/{VERSION}-vanilla.spdx.json\npulsar/sbom/{VERSION}-nvidia.spdx.json\npulsar/changelog/{VERSION}.json")
    );
    assert!(!exists(&format!("{}/{BUCKET}/pulsar/sbom/vanilla-latest.spdx.json", s.r2)));
    s.main_unmoved();
    assert!(o.has("it is not the published build"), "{}", o.output);
}

#[test]
fn no_promote_with_no_r2_still_describes_the_build_and_uploads_nothing() {
    // A manual build an hour in, image pushed: failing here would be the
    // unrecoverable half of the split. The changelog has no baseline to diff
    // against, so it is the baseline kind, and no diff container is started.
    let Some(mut s) = setup() else { return };
    s.t.env.retain(|(k, _)| !["R2_BUCKET", "R2_ENDPOINT", "AWS_ACCESS_KEY_ID", "AWS_SECRET_ACCESS_KEY"].contains(&k.as_str()));
    let o = s.publish(&["--no-promote"]);
    ok(&o);
    let calls = s.calls();
    assert!(!calls.lines().any(|l| l.starts_with("aws")), "{calls}");
    assert!(!calls.contains("fedora:44"), "{calls}");
    assert_eq!(json(&read(&format!("{}/publish/changelog.json", s.work)))["baseline"], Value::Bool(true));
    assert!(!read(&format!("{}/publish/sbom-vanilla.spdx.json", s.work)).is_empty());
    s.main_unmoved();
}

#[test]
fn a_dry_run_attaches_uploads_and_commits_nothing_and_needs_no_token_to_do_it() {
    let Some(s) = setup() else { return };
    let o = s.publish(&["--dry-run", "--git-token-file", &s.t.p("no-such-token")]);
    ok(&o);
    s.nothing_attached();
    // (reading last night's baseline is fine; writing anything is not)
    s.nothing_uploaded();
    s.main_unmoved();
    assert_eq!(s.git("for-each-ref refs/heads/release").1, "");
    // and still produces what it would have published
    assert_eq!(r(&json(&read(&format!("{}/publish/manifest.json", s.work)))["version"]), VERSION);
    let summary = json(&read(&format!("{}/publish/changelog.json", s.work)))["summary"].clone();
    assert!(!summary.is_null() && summary != Value::Bool(false), "{summary}");
}

// The changelog.

/// Last night's vanilla SBOM, as the pointer in R2 holds it: n packages
/// (149 by default, one fewer than tonight's).
fn seed_baseline(s: &S, n: usize) {
    let pk: Vec<Value> = (0..n).map(|i| serde_json::json!({"name": format!("p{i}"), "versionInfo": "1-1.fc44"})).collect();
    write(
        &format!("{}/{BUCKET}/pulsar/sbom/vanilla-latest.spdx.json", s.r2),
        &(serde_json::json!({"spdxVersion": "SPDX-2.3", "packages": pk}).to_string() + "\n"),
    );
}

#[test]
fn with_a_baseline_in_r2_the_changelog_is_the_diff_against_it_run_inside_fedora() {
    let Some(s) = setup() else { return };
    seed_baseline(&s, 149);
    let o = s.publish(&["--prev-digest", "sha256:9999"]);
    ok(&o);
    let calls = s.calls();
    assert!(
        calls.lines().any(|l| l.starts_with("podman run --rm -v ")
            && l.contains(":/w:z -w /w ")
            && l.contains(" registry.fedoraproject.org/fedora:44 bash -c ")),
        "{calls}"
    );
    // what users see on the page
    let page = json(&s.on_main("src/data/changelog.json").unwrap());
    // compact JSON, the document's keys in their order
    write(&s.t.p("page.json"), &s.on_main("src/data/changelog.json").unwrap());
    assert_eq!(
        s.t.sh(&format!("jq -c .summary '{}'", s.t.p("page.json"))),
        r#"{"added":1,"removed":0,"upgraded":0,"downgraded":0,"changed":0}"#
    );
    assert_eq!(r(&page["added"][0]["name"]), "p149");
    assert_eq!(r(&page["from"]["ref"]), "ghcr.io/arclight-digital/pulsar@sha256:9999");
    assert_eq!(r(&page["to"]["digest"]), "sha256:aaaa");
    assert_eq!(r(&page["baseline"]), "null");
    // and the same document in R2
    assert_eq!(json(&s.in_r2(&format!("pulsar/changelog/{VERSION}.json")))["summary"], page["summary"]);
}

#[test]
fn r2_failing_to_answer_for_last_night_s_sbom_stops_the_night_only_a_missing_one_makes_a_baseline() {
    let Some(s) = setup() else { return };
    seed_baseline(&s, 149);
    s.t.stub("sleep", "#!/bin/sh\nexit 0\n");
    // R2 out for this one key: every try fails, and not as a 404
    std::fs::rename(s.t.bin.join("aws"), s.t.bin.join("aws.real")).unwrap();
    s.t.stub(
        "aws",
        &format!(
            "#!/usr/bin/env bash\ncase \"$3\" in *vanilla-latest.spdx.json) echo \"aws $*\" >> \"{}\"; echo \"Could not connect to the endpoint URL\" >&2; exit 255 ;; esac\nexec \"{}\" \"$@\"\n",
            s.calls,
            s.t.bin.join("aws.real").display()
        ),
    );
    let o = s.publish(&["--prev-digest", "sha256:9999"]);
    assert_ne!(o.status, 0, "{}", o.output);
    assert!(o.err_has("could not read last night's SBOM from R2"), "{}", o.stderr);
    let calls = s.calls();
    assert_eq!(calls.lines().filter(|l| l.contains("vanilla-latest.spdx.json /")).count(), 5, "{calls}");
}

// The site commit.

#[test]
fn a_promoted_build_commits_its_changelog_manifest_and_upstream_files_to_main() {
    let Some(s) = setup() else { return };
    let o = s.publish(&[]);
    ok(&o);
    s.main_moved();
    assert_eq!(s.git("log -1 --format=%s main").1, format!("site: package changelog for {VERSION}"));
    assert_eq!(r(&json(&s.on_main("src/data/changelog.json").unwrap())["to"]["ref"]), "ghcr.io/arclight-digital/pulsar@sha256:aaaa");
    assert_eq!(r(&json(&s.on_main("src/data/manifest.json").unwrap())["version"]), VERSION);
    assert_eq!(s.on_main("upstream/README.md").as_deref(), Some("the OS repo"));
}

#[test]
fn a_night_that_changed_nothing_commits_nothing() {
    // Every build stamps a new version, build time and changelog timestamp. A
    // byte comparison would commit every night. Both nights diff against the
    // same package set.
    let Some(mut s) = setup() else { return };
    seed_baseline(&s, 150);
    let o = s.publish(&[]);
    ok(&o);
    s.main_moved();
    s.main_before = s.main();
    let site = format!("file://{}", s.site);
    let o = s.t.run_env(
        &s.script(),
        &[
            "--version",
            "44.20261012.0",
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
        ],
        &[("MANIFEST_VERSION", "44.20261012.0"), ("MANIFEST_BUILT", "2026-10-12T02:20:01Z")],
        true,
    );
    ok(&o);
    s.main_unmoved();
    assert!(o.has("nothing to commit"), "{}", o.output);
}

#[test]
fn a_file_dropped_from_upstream_list_leaves_the_site() {
    let Some(mut s) = setup() else { return };
    s.seed_site(Some("README.md"), &[("upstream/old-guide.md", "gone")]);
    let o = s.publish(&[]);
    ok(&o);
    assert_eq!(s.on_main("upstream/README.md").as_deref(), Some("the OS repo"));
    assert!(s.on_main("upstream/old-guide.md").is_none());
}

#[test]
fn a_glob_in_upstream_list_copies_the_files_it_matches_and_skips_directories() {
    let Some(mut s) = setup() else { return };
    s.seed_site(Some("docs/*"), &[]);
    let o = s.publish(&[]);
    ok(&o);
    assert_eq!(s.on_main("upstream/docs/agents.md").as_deref(), Some("a doc"));
    assert!(s.on_main("upstream/docs/guides/steam.md").is_none());
}

#[test]
fn an_upstream_list_that_matches_nothing_fails_the_commit_rather_than_emptying_upstream() {
    let Some(mut s) = setup() else { return };
    s.seed_site(Some("# only a comment\nnothing/*"), &[]);
    let o = s.publish(&[]);
    assert_eq!(o.status, 1, "{}", o.stderr);
    assert!(o.err_has("upstream.list matched nothing"), "{}", o.stderr);
    s.main_unmoved();
}

#[test]
fn a_site_repo_with_no_upstream_list_is_named_as_the_problem() {
    let Some(mut s) = setup() else { return };
    s.seed_site(None, &[]);
    let o = s.publish(&[]);
    assert_eq!(o.status, 1, "{}", o.stderr);
    assert!(o.err_has("the site repo has no upstream.list"), "{}", o.stderr);
    s.main_unmoved();
}

#[test]
fn a_theme_uniforms_export_that_fails_keeps_the_site_s_last_copy() {
    let Some(mut s) = setup() else { return };
    s.seed_site(Some("README.md"), &[("upstream/theme-uniforms.json", r#"{"themes":["nebula"]}"#)]);
    write_exec(
        std::path::Path::new(&format!("{}/scripts/render-theme-wallpapers", s.tree)),
        "#!/usr/bin/env bash\nexit 1\n",
    );
    let o = s.publish(&[]);
    ok(&o);
    assert_eq!(s.on_main("upstream/theme-uniforms.json").as_deref(), Some(r#"{"themes":["nebula"]}"#));
    assert!(o.err_has("keeping the site's last copy"), "{}", o.stderr);
}

#[test]
fn a_push_that_loses_a_race_is_redone_on_top_of_the_commit_that_won_it() {
    let Some(mut s) = setup() else { return };
    s.git_wrapper(true);
    let o = s.publish(&[]);
    ok(&o);
    assert!(exists(&s.t.p("raced")));
    assert!(o.has("site commit published (attempt 2)"), "{}", o.output);
    // both survive: the other commit, and this build's on top of it
    assert_eq!(s.git("log -1 --format=%s main^").1, "somebody else");
    assert_eq!(s.on_main("NOTES").as_deref(), Some("a hand-written fix"));
    assert_eq!(r(&json(&s.on_main("src/data/manifest.json").unwrap())["version"]), VERSION);
    assert!(s.calls().lines().any(|l| l == "sleep 5"), "{}", s.calls());
}

#[test]
fn a_site_push_that_never_lands_fails_the_night_after_three_attempts() {
    let Some(s) = setup() else { return };
    write_exec(
        std::path::Path::new(&format!("{}/hooks/pre-receive", s.site)),
        "#!/usr/bin/env bash\necho \"pre-receive: declined\" >&2\nexit 1\n",
    );
    let o = s.publish(&[]);
    assert_eq!(o.status, 1, "{}", o.stderr);
    assert!(o.err_has("gave up publishing the site commit after 3 attempts"), "{}", o.stderr);
    let calls = s.calls();
    let sleeps: Vec<&str> = calls.lines().filter(|l| l.starts_with("sleep")).collect();
    assert_eq!(sleeps.join(" ") + " ", "sleep 5 sleep 10 sleep 15 ");
    s.main_unmoved();
}

#[test]
fn the_site_token_reaches_git_in_a_credentials_file_never_an_argument_and_is_gone_afterwards() {
    let Some(mut s) = setup() else { return };
    let tok = s.t.p("git.token");
    write(&tok, "sekrit-site\n");
    s.git_wrapper(false);
    let o = s.publish(&["--git-token-file", &tok]);
    ok(&o);
    s.main_moved();
    let gitlog = read(&s.t.p("git.log"));
    assert!(!gitlog.contains("sekrit-site"), "{gitlog}");
    let cred = format!("{}/publish/git-credentials", s.work);
    assert!(gitlog.lines().any(|l| l.starts_with(&format!("-c credential.helper=store --file={cred} clone "))), "{gitlog}");
    assert!(gitlog.contains(&format!("credential.helper=store --file={cred} push ")), "{gitlog}");
    // git-credential-store's format: one URL per line, user and password in it
    let mut c: Vec<String> = read(&s.t.p("cred.log")).lines().map(str::to_string).collect();
    c.sort();
    c.dedup();
    assert_eq!(c.join("\n"), "https://x-access-token:sekrit-site@github.com");
    assert!(!exists(&cred));
}

fn publish_no_branch(s: &S, env: &[(&str, &str)]) -> Out {
    let site = format!("file://{}", s.site);
    s.t.run_env(
        &s.script(),
        &["--version", VERSION, "--image", "ghcr.io/arclight-digital/pulsar", "--image-nvidia", "ghcr.io/arclight-digital/pulsar-nvidia", "--work", &s.work, "--site-repo", &site],
        env,
        true,
    )
}

#[test]
fn with_no_branch_and_no_github_ref_name_the_site_commit_lands_on_main() {
    let Some(s) = setup() else { return };
    let o = publish_no_branch(&s, &[]);
    ok(&o);
    s.main_moved();
}

#[test]
fn github_ref_name_names_the_site_branch_when_branch_does_not() {
    let Some(s) = setup() else { return };
    assert_eq!(s.git("branch next main").0, 0);
    let o = publish_no_branch(&s, &[("GITHUB_REF_NAME", "next")]);
    ok(&o);
    s.main_unmoved();
    assert_eq!(s.git("log -1 --format=%s next").1, format!("site: package changelog for {VERSION}"));
}

#[test]
fn pulsar_build_work_and_pulsar_site_repo_stand_in_for_work_and_site_repo() {
    let Some(s) = setup() else { return };
    let site = format!("file://{}", s.site);
    let o = s.t.run_env(
        &s.script(),
        &["--version", VERSION, "--image", "ghcr.io/arclight-digital/pulsar", "--image-nvidia", "ghcr.io/arclight-digital/pulsar-nvidia", "--branch", "main"],
        &[("PULSAR_BUILD_WORK", &s.work), ("PULSAR_SITE_REPO", &site)],
        true,
    );
    ok(&o);
    s.main_moved();
    assert!(
        s.calls().lines().any(|l| l.starts_with("oras attach ") && l.contains("pulsar@sha256:aaaa")),
        "{}",
        s.calls()
    );
}

#[test]
fn a_stage_left_by_an_earlier_run_is_not_reused() {
    // A clone from a run against another site repo, still in the work dir.
    // Reusing it would fetch from, and push to, that repo instead.
    let Some(s) = setup() else { return };
    let decoy = s.t.p("decoy.git");
    s.t.sh(&format!(
        "git clone -q --bare '{}' '{decoy}' && mkdir -p '{w}/publish' && git clone -q '{decoy}' '{w}/publish/site'",
        s.site,
        w = s.work
    ));
    let before = s.t.sh(&format!("git -C '{decoy}' rev-parse main"));
    let o = s.publish(&[]);
    ok(&o);
    s.main_moved();
    assert_eq!(s.t.sh(&format!("git -C '{decoy}' rev-parse main")), before);
}
