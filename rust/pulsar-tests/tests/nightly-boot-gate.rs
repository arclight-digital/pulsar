//! tests/nightly-boot-gate.bats, in Rust: the boot gate, nightly.sh's half.
//!
//! With PULSAR_GATE=1 a night pushes its version tags, describes itself STAGED
//! (publish.sh --stage: SBOMs, changelog, the site commit on release/<version>,
//! none of the moving pointers), prints `gate: pending <version>` and stops.
//! The builder is deleted then. The build host boots each image on a throwaway
//! VM and, when both pass, moves the floating tags, the R2 pointers and the
//! site itself -- so none of those ever describe a build that was held back.
//!
//! The harness is nightly.sh from a copy of the tree, with build.sh,
//! publish.sh, next-version.sh and check.sh as stubs that write down how they
//! were called. Stubs of the real thing are what is being asserted against: the
//! order and the arguments are the contract.

#[path = "common/release.rs"]
mod release;
use release::*;
use std::path::Path;

const VERSION: &str = "44.20260927.0";
const PREV: &str = "sha256:1111111111111111111111111111111111111111111111111111111111111111";

struct S {
    t: T,
    tree: String,
    calls: String,
    work: String,
    token: String,
}

fn setup() -> Option<S> {
    if !need_release() {
        return None;
    }
    // REGISTRY_AUTH_FILE and every PULSAR_* but PULSAR_RUST_BIN are left out
    let mut t = T::new(&["git", "jq"]);
    let tree = t.p("tree");
    std::fs::create_dir_all(format!("{tree}/scripts")).unwrap();
    std::fs::copy(rp("scripts/nightly.sh"), format!("{tree}/scripts/nightly.sh")).unwrap();
    let calls = t.p("calls");
    write(&calls, "");
    t.setenv("CALLS", &calls);
    for s in ["build", "publish", "check"] {
        write_exec(
            Path::new(&format!("{tree}/scripts/{s}.sh")),
            &format!("#!/usr/bin/env bash\necho \"{s} $*\" >> \"{calls}\"\nexit \"${{FAIL_{}:-0}}\"\n", s.to_uppercase()),
        );
    }
    write_exec(Path::new(&format!("{tree}/scripts/next-version.sh")), &format!("#!/usr/bin/env bash\necho {VERSION}\n"));
    // (the signer token deliberately does not exist, so preflight skips the
    // signer rather than dialling one; build.sh is a stub and never needs it)
    // the outgoing :latest, as oras resolves it: the changelog's baseline
    t.setenv("PREV", PREV);
    // ORAS_RESOLVE=missing: no such tag yet; =down: the registry didn't answer
    t.stub(
        "oras",
        r#"#!/usr/bin/env bash
case "${ORAS_RESOLVE:-ok}" in
  missing) echo "Error: ghcr.io/x:latest: not found" >&2; exit 1 ;;
  down) echo "Error: Get \"https://ghcr.io/v2/\": dial tcp: connection refused" >&2; exit 1 ;;
esac
echo "${PREV}"
"#,
    );
    // the healthcheck: a stub curl that records the ping
    t.stub("curl", &format!("#!/usr/bin/env bash\necho \"curl $*\" >> \"{calls}\"\n"));
    let work = t.p("work");
    std::fs::create_dir_all(&work).unwrap();
    let token = t.p("no-token");
    for (k, v) in [
        ("IMAGE", "ghcr.io/arclight-digital/pulsar"),
        ("IMAGE_NVIDIA", "ghcr.io/arclight-digital/pulsar-nvidia"),
        ("PULSAR_CHANNEL", "scheduled"),
        ("PULSAR_FORCE_BUILD", "yes"),
        ("PULSAR_SIGNER_URL", "http://10.0.0.5:8443"),
        ("PULSAR_SIGNER_TOKEN_FILE", &token),
        ("PULSAR_SIGNER_CA_FILE", "/dev/null"),
        ("PULSAR_BUILD_WORK", &work),
        // The gate's records are fetched from the tree itself.
        ("PULSAR_GATE_RECORDS", &tree),
    ] {
        t.setenv(k, v);
    }
    // The gate's record of the tree's userland, as root-check.sh leaves it (a
    // note on the commit), and tonight's fingerprint of it: the same unless a
    // test says otherwise.
    write_exec(
        Path::new(&format!("{tree}/scripts/userland-fingerprint")),
        "#!/usr/bin/env bash\necho \"${TONIGHT_FP:-checked}\"\n",
    );
    let s = S { t, tree, calls, work, token };
    s.tree_repo();
    Some(s)
}

impl S {
    /// The tree as a git repository, one commit deep, for what the night says
    /// about the commit it builds.
    fn tree_repo(&self) {
        let tr = &self.tree;
        self.t.sh(&format!(
            "git -C '{tr}' init -q
             git -C '{tr}' add -A
             git -C '{tr}' -c user.name=t -c user.email=t@t -c commit.gpgsign=false commit -q --allow-empty -m 'the tree under test'
             git -C '{tr}' -c user.name=t -c user.email=t@t notes --ref=pulsar-userland add -f -m checked HEAD"
        ));
    }

    fn night(&self, env: &[(&str, &str)]) -> Out {
        self.t.run_env(&format!("{}/scripts/nightly.sh", self.tree), &[], env, true)
    }

    fn night_args(&self, args: &[&str], env: &[(&str, &str)]) -> Out {
        self.t.run_env(&format!("{}/scripts/nightly.sh", self.tree), args, env, true)
    }

    fn calls(&self) -> String {
        read(&self.calls)
    }

    /// The calls that start with `prefix` and hold `has`.
    fn called(&self, prefix: &str, has: &str) -> Vec<String> {
        self.calls().lines().filter(|l| l.starts_with(prefix) && l.contains(has)).map(str::to_string).collect()
    }

    fn not_called(&self, prefixes: &[&str]) {
        let c = self.calls();
        let bad: Vec<&str> = c.lines().filter(|l| prefixes.iter().any(|p| l.starts_with(p))).collect();
        assert!(bad.is_empty(), "unexpected call: {bad:?}");
    }

    fn stub_script(&self, name: &str, body: &str) {
        write_exec(Path::new(&format!("{}/scripts/{name}", self.tree)), body);
    }
}

fn ok(o: &Out) {
    assert_eq!(o.status, 0, "{}\n{}", o.output, o.stderr);
}

fn last(o: &Out, n: usize) -> &str {
    let l = o.lines();
    l[l.len().saturating_sub(n)]
}

fn has_line(o: &Out, s: &str) -> bool {
    o.lines().iter().any(|l| *l == s)
}

#[test]
fn no_latest_yet_is_a_first_build_a_registry_that_didn_t_answer_stops_the_night_before_it_builds() {
    let Some(s) = setup() else { return };
    let o = s.night(&[("ORAS_RESOLVE", "missing"), ("PULSAR_GATE", "1")]);
    ok(&o);
    assert!(o.has("previous :latest digest: <none, first build>"), "{}", o.output);
    write(&s.calls, "");
    let o = s.night(&[("ORAS_RESOLVE", "down"), ("PULSAR_GATE", "1")]);
    assert_ne!(o.status, 0, "{}", o.output);
    assert!(o.err_has("could not read ghcr.io/arclight-digital/pulsar:latest's digest"), "{}", o.stderr);
    s.not_called(&["build "]);
}

#[test]
fn a_gated_night_pushes_version_tags_stages_its_description_says_it_is_pending_and_stops() {
    let Some(s) = setup() else { return };
    let o = s.night(&[("PULSAR_GATE", "1"), ("PULSAR_HEALTHCHECK_URL", "https://hc.example/x")]);
    ok(&o);
    assert!(has_line(&o, &format!("this build is {VERSION}")), "{}", o.output);
    assert!(s.called("build ", "--push").iter().any(|l| l.contains("--no-floating-tags")), "{}", s.calls());
    assert!(s.called("publish ", "").iter().any(|l| l.contains("--stage")), "{}", s.calls());
    assert!(s.called("publish ", "").iter().any(|l| l.contains(&format!("--prev-digest {PREV}"))), "{}", s.calls());
    assert!(s.called("publish ", "--no-promote").is_empty(), "{}", s.calls());
    // pending is the LAST thing said: the builder is deleted when it appears
    assert_eq!(last(&o, 1), format!("gate: pending {VERSION}"));
    // and the handoff, which tells the builder it may leave, comes just before
    assert_eq!(last(&o, 2), format!("gate: handoff {VERSION}"));
    // the night is not done until the host releases it, and the host pings then
    s.not_called(&["curl"]);
}

#[test]
fn a_gated_manual_build_stages_too_so_it_can_be_promoted_later() {
    let Some(s) = setup() else { return };
    let o = s.night(&[("PULSAR_CHANNEL", "manual"), ("PULSAR_GATE", "1")]);
    ok(&o);
    assert!(s.called("build ", "--push").iter().any(|l| l.contains("--no-floating-tags")), "{}", s.calls());
    assert!(s.called("publish ", "").iter().any(|l| l.contains("--stage")), "{}", s.calls());
    assert!(s.called("publish ", "--no-promote").is_empty(), "{}", s.calls());
    assert_eq!(last(&o, 1), format!("gate: pending {VERSION}"));
}

#[test]
fn a_night_whose_nvidia_is_held_back_ships_vanilla_publishes_hands_off_and_says_why() {
    // build.sh's exit 4, and the reason it leaves in --work
    let Some(s) = setup() else { return };
    write(&format!("{}/nvidia-held", s.work), "the nvidia image did not build\n");
    let o = s.night(&[("FAIL_BUILD", "4"), ("PULSAR_GATE", "1")]);
    ok(&o);
    // the line the build host scrapes for the gate and the alert
    assert!(has_line(&o, "nvidia: held back: the nvidia image did not build"), "{}", o.output);
    assert!(s.called("publish ", "").iter().any(|l| l.contains("--stage")), "{}", s.calls());
    assert_eq!(last(&o, 1), format!("gate: pending {VERSION}"));
}

#[test]
fn ungated_a_held_back_night_pings_the_healthcheck_with_the_reason() {
    let Some(s) = setup() else { return };
    write(&format!("{}/nvidia-held", s.work), "kernel 7.3.3\n");
    let o = s.night(&[("FAIL_BUILD", "4"), ("PULSAR_HEALTHCHECK_URL", "https://hc.example/x")]);
    ok(&o);
    assert!(!s.called("curl ", "nvidia held back: kernel 7.3.3").is_empty(), "{}", s.calls());
}

#[test]
fn a_build_that_fails_any_other_way_ends_the_night_and_publishes_nothing() {
    let Some(s) = setup() else { return };
    let o = s.night(&[("FAIL_BUILD", "1"), ("PULSAR_GATE", "1")]);
    assert_eq!(o.status, 1, "{}", o.stderr);
    s.not_called(&["publish "]);
    assert!(!o.lines().iter().any(|l| l.starts_with("gate: ") || l.starts_with("nvidia: held back")), "{}", o.output);
}

#[test]
fn a_staged_publish_that_fails_is_not_pending_and_hands_nothing_off() {
    let Some(s) = setup() else { return };
    let o = s.night(&[("FAIL_PUBLISH", "1"), ("PULSAR_GATE", "1")]);
    assert_ne!(o.status, 0);
    assert!(
        !o.lines().iter().any(|l| l.starts_with("gate: pending") || l.starts_with("gate: handoff")),
        "{}",
        o.output
    );
}

#[test]
fn an_ungated_night_is_what_it_always_was() {
    let Some(s) = setup() else { return };
    let o = s.night(&[("PULSAR_HEALTHCHECK_URL", "https://hc.example/x")]);
    ok(&o);
    assert!(!o.lines().iter().any(|l| l.starts_with("gate: pending")), "{}", o.output);
    assert!(s.called("build ", "--no-floating-tags").is_empty(), "{}", s.calls());
    assert!(!s.called("publish ", "").is_empty(), "{}", s.calls());
    assert!(s.called("publish ", "--stage").is_empty(), "{}", s.calls());
    assert!(!s.called("curl", "").is_empty(), "{}", s.calls());
}

#[test]
fn an_ungated_manual_build_describes_itself_without_becoming_the_release() {
    let Some(s) = setup() else { return };
    let o = s.night(&[("PULSAR_CHANNEL", "manual"), ("PULSAR_HEALTHCHECK_URL", "https://hc.example/x")]);
    ok(&o);
    assert!(!s.called("publish ", "--no-promote").is_empty(), "{}", s.calls());
    assert!(s.called("publish ", "--stage").is_empty(), "{}", s.calls());
    // the dead-man's switch watches the timer, not people
    s.not_called(&["curl"]);
}

#[test]
fn an_ungated_night_hands_build_sh_and_publish_sh_exactly_what_they_need() {
    // Every argument, in order. A dropped --version builds an image that does
    // not know what it is; a dropped --work publishes from the wrong layouts.
    let Some(s) = setup() else { return };
    let o = s.night(&[]);
    ok(&o);
    assert_eq!(
        s.called("build ", "").join("\n"),
        format!(
            "build --variant all --version {VERSION} --image ghcr.io/arclight-digital/pulsar --image-nvidia ghcr.io/arclight-digital/pulsar-nvidia --signer-url http://10.0.0.5:8443 --signer-token-file {} --signer-ca-file /dev/null --work {} --push",
            s.token, s.work
        )
    );
    assert_eq!(
        s.called("publish ", "").join("\n"),
        format!(
            "publish --version {VERSION} --image ghcr.io/arclight-digital/pulsar --image-nvidia ghcr.io/arclight-digital/pulsar-nvidia --prev-digest {PREV} --work {} --branch main --site-repo https://github.com/arclight-digital/pulsar-site.git",
            s.work
        )
    );
}

#[test]
fn a_failing_check_sh_builds_nothing() {
    // Lint and tests are the only gate left since the repo left hosted CI.
    let Some(s) = setup() else { return };
    let o = s.night(&[("FAIL_CHECK", "1")]);
    assert_ne!(o.status, 0);
    assert!(!s.called("check", "").is_empty(), "{}", s.calls());
    s.not_called(&["build ", "publish "]);
    assert!(!o.has("this build is"), "{}", o.output);
}

// --check is how the build host runs the suite on a builder before a commit
// reaches main. Everything after check.sh is the night's to do, not the
// check's: a check that went on would take a number, build and publish.
fn record_next_version(s: &S) {
    s.stub_script("next-version.sh", &format!("#!/usr/bin/env bash\necho next-version >> \"{}\"\necho {VERSION}\n", s.calls));
}

#[test]
fn check_runs_check_sh_and_nothing_after_it() {
    let Some(s) = setup() else { return };
    record_next_version(&s);
    write(&s.token, "sekrit-signer\n");
    let o = s.night_args(&["--check"], &[("PULSAR_HEALTHCHECK_URL", "https://hc.example/x")]);
    ok(&o);
    assert!(!s.called("check", "").is_empty(), "{}", s.calls());
    // no preflight (which would dial the signer), no number, no build, no ping
    s.not_called(&["curl", "next-version", "build ", "publish "]);
    assert_eq!(last(&o, 1), "check: passed; --check builds nothing");
}

#[test]
fn check_fails_when_check_sh_does_and_still_goes_no_further() {
    let Some(s) = setup() else { return };
    record_next_version(&s);
    let o = s.night_args(&["--check"], &[("FAIL_CHECK", "1")]);
    assert_ne!(o.status, 0);
    assert!(!s.called("check", "").is_empty(), "{}", s.calls());
    s.not_called(&["curl", "next-version", "build ", "publish "]);
    assert!(!o.has("check: passed"), "{}", o.output);
}

#[test]
fn a_credential_that_fails_the_preflight_builds_nothing_and_takes_no_number() {
    // The signer, configured and not answering: the nvidia build would have
    // died on it twenty-five minutes in, after the vanilla half was pushed.
    let Some(s) = setup() else { return };
    write(&s.token, "sekrit-signer\n");
    s.t.stub("curl", &format!("#!/usr/bin/env bash\necho \"curl $*\" >> \"{}\"\nexit 22\n", s.calls));
    record_next_version(&s);
    let o = s.night(&[]);
    assert_eq!(o.status, 1, "{}", o.stderr);
    assert!(o.err_has("preflight failed"), "{}", o.stderr);
    assert!(!s.called("curl ", "/cert").is_empty(), "{}", s.calls());
    s.not_called(&["next-version", "build ", "publish "]);
}

#[test]
fn image_and_image_nvidia_are_required_before_anything_runs() {
    let Some(s) = setup() else { return };
    let o = s.night(&[("IMAGE_NVIDIA", UNSET)]);
    assert_ne!(o.status, 0);
    assert!(o.err_has("IMAGE_NVIDIA is not set"), "{}", o.stderr);
    let o = s.night(&[("IMAGE_NVIDIA", UNSET), ("IMAGE", UNSET)]);
    assert_ne!(o.status, 0);
    assert!(o.err_has("IMAGE is not set"), "{}", o.stderr);
    assert!(s.calls().is_empty(), "{}", s.calls());
}

#[test]
fn with_no_home_the_night_takes_it_from_the_passwd_entry_and_hands_it_on() {
    // cloud-init runs this as root with no $HOME, and oras -- which answers the
    // version lookup -- hard-fails without one.
    let Some(s) = setup() else { return };
    s.stub_script(
        "next-version.sh",
        &format!("#!/usr/bin/env bash\necho \"next-version HOME=${{HOME:-<unset>}}\" >> \"{}\"\necho {VERSION}\n", s.calls),
    );
    let o = s.night(&[("HOME", UNSET)]);
    ok(&o);
    let home = s.t.sh("getent passwd \"$(id -u)\" | cut -d: -f6");
    assert!(s.called("next-version ", "").iter().any(|l| *l == format!("next-version HOME={home}")), "{}", s.calls());
}

#[test]
fn with_no_home_and_no_passwd_entry_the_night_stops_before_anything_runs_and_says_why() {
    // getent's answer for a key it does not have: nothing, and exit 2. Under
    // pipefail that exit used to end the night on the assignment itself.
    let Some(s) = setup() else { return };
    s.t.stub("getent", "#!/usr/bin/env bash\nexit 2\n");
    let o = s.night(&[("HOME", UNSET)]);
    assert_eq!(o.status, 2, "{}", o.stderr);
    let uid = s.t.sh("id -u");
    assert!(o.err_has(&format!("no $HOME and no passwd entry for uid {uid}")), "{}", o.stderr);
    assert!(s.calls().is_empty(), "{}", s.calls());
}

// What ships is what the gate checked: no record, or a different userland,
// builds nothing and takes no version number.

#[test]
fn a_commit_the_gate_never_passed_is_not_built() {
    let Some(s) = setup() else { return };
    s.t.sh(&format!("git -C '{}' -c user.name=t -c user.email=t@t notes --ref=pulsar-userland remove HEAD", s.tree));
    let o = s.night(&[]);
    assert_ne!(o.status, 0, "{}", o.output);
    assert!(o.err_has("has no gate record: it never passed scripts/root-check.sh"), "{}", o.stderr);
    s.not_called(&["build "]);
    assert!(!o.has("this build is"), "{}", o.output);
}

#[test]
fn a_userland_other_than_the_one_the_gate_checked_is_not_built() {
    let Some(s) = setup() else { return };
    let o = s.night(&[("TONIGHT_FP", "something-else")]);
    assert_ne!(o.status, 0, "{}", o.output);
    assert!(o.err_has("this build's userland is not the one the gate checked"), "{}", o.stderr);
    assert!(o.err_has("gate     checked") && o.err_has("tonight  something-else"), "{}", o.stderr);
    s.not_called(&["build "]);
}

#[test]
fn the_userland_the_gate_checked_is_built_and_the_night_says_so() {
    let Some(s) = setup() else { return };
    let o = s.night(&[]);
    ok(&o);
    assert!(has_line(&o, "userland: checked, the files the gate checked"), "{}", o.output);
    assert!(!s.called("build ", "").is_empty(), "{}", s.calls());
}

#[test]
fn the_night_names_the_commit_it_builds_wherever_it_was_started_from() {
    let Some(mut s) = setup() else { return };
    s.tree_repo();
    s.t.cwd = Some(s.t.d());
    let o = s.night(&[]);
    ok(&o);
    let head = s.t.sh(&format!("git -C '{}' rev-parse --short HEAD", s.tree));
    assert!(has_line(&o, &format!("building {head}: the tree under test")), "{}", o.output);
}

#[test]
fn a_manual_build_from_a_dirty_tree_says_the_commit_does_not_describe_the_image() {
    let Some(mut s) = setup() else { return };
    s.tree_repo();
    let o = s.night(&[("PULSAR_CHANNEL", "manual")]);
    assert!(!o.err_has("worktree is dirty"), "{}", o.stderr);
    let f = format!("{}/scripts/check.sh", s.tree);
    let body = read(&f) + "# an edit\n";
    write(&f, &body);
    s.t.cwd = Some(s.t.d());
    let o = s.night(&[("PULSAR_CHANNEL", "manual")]);
    assert_eq!(o.status, 0, "{}", o.stderr);
    assert!(o.err_has("WARNING: the worktree is dirty, so the commit above does not describe"), "{}", o.stderr);
}

#[test]
fn build_sh_is_handed_the_add_on_hash_the_gate_compared_to_record_on_the_image() {
    // dnf5 as the add-on repos, every package answering
    let Some(s) = setup() else { return };
    s.t.stub(
        "dnf5",
        "#!/usr/bin/env bash
printf '%s\\n' 'akmod-nvidia-open 3:615.71.09-1.fc44' 'ffmpeg 8.1.3-1.fc44' \\
  'mesa-va-drivers-freeworld 26.2.3-1.fc44' 'mise 2026.9.14-1' 'nvidia-container-toolkit-base 1.20.1-1' \\
  'nvidia-settings 3:615.71.09-1.fc44' 'scx-scheds 1.1.3-3.fc44' 'xorg-x11-drv-nvidia 3:615.71.09-3.fc44'
",
    );
    s.stub_script(
        "build.sh",
        &format!("#!/usr/bin/env bash\necho \"build PULSAR_ADDONS_HASH=${{PULSAR_ADDONS_HASH:-}}\" >> \"{}\"\n", s.calls),
    );
    let want = s.t.sh(&format!("sha256sum <<<\"$('{}/dnf5' | sort -u)\" | cut -d' ' -f1", s.t.bin.display()));
    let o = s.night(&[]);
    ok(&o);
    assert_eq!(s.called("build ", "").join("\n"), format!("build PULSAR_ADDONS_HASH={want}"));
}

#[test]
fn the_night_s_tokens_are_off_the_disk_before_the_build_starts_and_its_scratch_after_it_ends() {
    let Some(mut s) = setup() else { return };
    let tmp = s.t.p("tmp");
    std::fs::create_dir_all(&tmp).unwrap();
    let tok = s.t.p("git.token");
    write(&tok, "sekrit-git\n");
    s.t.setenv("PULSAR_GIT_TOKEN_FILE", &tok);
    let during = s.t.p("during-build");
    // build.sh runs for an hour; nothing holding a token may sit in /tmp for it
    s.stub_script(
        "build.sh",
        &format!("#!/usr/bin/env bash\necho \"build $*\" >> \"{}\"\nfind \"{tmp}\" -type f >> \"{during}\"\n", s.calls),
    );
    let o = s.night(&[("TMPDIR", &tmp)]);
    ok(&o);
    assert!(!s.called("curl ", "api.github.com").is_empty(), "{}", s.calls());
    assert!(exists(&during));
    assert!(read(&during).is_empty(), "{}", read(&during));
    assert_eq!(std::fs::read_dir(&tmp).unwrap().count(), 0);
}

#[test]
fn a_credential_near_its_expiry_rides_along_on_the_healthcheck_ping() {
    // The ping that says tonight was fine also says what will stop being fine.
    let Some(mut s) = setup() else { return };
    let tok = s.t.p("git.token");
    write(&tok, "sekrit-git\n");
    s.t.setenv("PULSAR_GIT_TOKEN_FILE", &tok);
    s.t.setenv("PULSAR_HEALTHCHECK_URL", "https://hc.example/x");
    let exp = s.t.sh("date -u -d '+5 days' '+%Y-%m-%d %H:%M:%S UTC'");
    s.t.setenv("GH_EXPIRY", &exp);
    // curl as api.github.com (headers as preflight's tests serve them) and as
    // the healthcheck, whose request body is written down
    s.t.stub(
        "curl",
        r#"#!/usr/bin/env bash
out=/dev/null hdr=/dev/null url= data=
while [ $# -gt 0 ]; do
  case "$1" in
    -o) out="$2"; shift ;;
    -D) hdr="$2"; shift ;;
    --data-binary) data="$2"; shift ;;
    -w|-H|--max-time|--retry|--cacert) shift ;;
    http*) url="$1" ;;
  esac
  shift
done
case "${url}" in
  https://api.github.com/*)
    printf 'HTTP/2 200\r\ngithub-authentication-token-expiration: %s\r\n' "${GH_EXPIRY}" > "${hdr}"
    printf '{"permissions":{"push":true}}' > "${out}"
    printf 200 ;;
  *) printf 'ping %s %s\n' "${url}" "${data}" >> "${CALLS}" ;;
esac
"#,
    );
    let o = s.night(&[]);
    ok(&o);
    // ^ping https://hc.example/x VERSION ok in [0-9]+s -- WARNING: the site
    // commit token expires in [0-9]+ days \(GH_EXPIRY\); renew it$
    let pre = format!("ping https://hc.example/x {VERSION} ok in ");
    let matches = |l: &str| -> bool {
        let Some(r) = l.strip_prefix(&pre) else { return false };
        let n = r.bytes().take_while(u8::is_ascii_digit).count();
        if n == 0 {
            return false;
        }
        let Some(r) = r[n..].strip_prefix("s -- WARNING: the site commit token expires in ") else { return false };
        let n = r.bytes().take_while(u8::is_ascii_digit).count();
        n > 0 && r[n..] == format!(" days ({exp}); renew it")
    };
    assert!(s.called("ping ", "").iter().any(|l| matches(l)), "{}", s.calls());
}

#[test]
fn promote_is_gone_the_build_host_releases_a_gated_night() {
    let Some(s) = setup() else { return };
    let o = s.night_args(&["--promote"], &[]);
    assert_eq!(o.status, 2, "{}", o.stderr);
    assert!(s.calls().is_empty(), "{}", s.calls());
}
