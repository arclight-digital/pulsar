//! tests/nightly-preflight.bats, in Rust: the preflight, every credential a
//! night will need, tried in its first minute instead of when it is first
//! used.
//!
//! The site's git token expired on 2026-09-05 and nothing noticed for four
//! days: it is first used by the site commit, an hour in, after the images are
//! public. The signer is first called twenty-five minutes into the nvidia
//! build. These pin the checks that move both to the start, and the rule that
//! a token near its expiry is named while there is time to renew it.
//!
//! curl is a stub playing both the signer and api.github.com, driven by the
//! variables below, so no test touches a network.

#[path = "common/release.rs"]
mod release;
use release::*;

const CURL: &str = r#"#!/usr/bin/env bash
out=/dev/null hdr= url= auth= wfmt=
while [ $# -gt 0 ]; do
  case "$1" in
    -o) out="$2"; shift ;;
    -D) hdr="$2"; shift ;;
    -w) wfmt="$2"; shift ;;
    -H) case "$2" in @*) auth="$(cat "${2#@}")" ;; *) auth="ARG:$2" ;; esac; shift ;;
    --cacert|--max-time|--data-binary|--retry) shift ;;
    http*) url="$1" ;;
  esac
  shift
done
printf '%s %s\n' "${url}" "${auth}" >> "${CURL_LOG}"
case "${url}" in
  */cert)
    [ "${SIGNER_OK}" = yes ] || exit 22
    echo cert > "${out}"; exit 0 ;;
  https://api.github.com/*)
    {
      printf 'HTTP/2 %s\r\n' "${GH_CODE}"
      [ -z "${GH_SCOPES}" ] || printf 'x-oauth-scopes: %s\r\n' "${GH_SCOPES}"
      [ -z "${GH_EXPIRY}" ] || printf 'github-authentication-token-expiration: %s\r\n' "${GH_EXPIRY}"
    } > "${hdr:-/dev/null}"
    printf '{"permissions":{"push":%s}}' "${GH_PUSH}" > "${out}"
    [ -z "${wfmt}" ] || printf '%s' "${GH_CODE}"
    exit 0 ;;
esac
exit 7
"#;

/// REGISTRY_AUTH_FILE and every PULSAR_* but PULSAR_RUST_BIN are left out
/// (the runs' environment is only the suite's and the case's).
fn setup() -> Option<(T, String, String)> {
    if !need_release() {
        return None;
    }
    let mut t = T::new(&["jq"]);
    for (k, v) in [
        ("IMAGE", "ghcr.io/arclight-digital/pulsar"),
        ("IMAGE_NVIDIA", "ghcr.io/arclight-digital/pulsar-nvidia"),
        ("PULSAR_CHANNEL", "scheduled"),
        ("SIGNER_OK", "yes"),
        ("GH_CODE", "200"),
        ("GH_PUSH", "true"),
        ("GH_SCOPES", "repo, write:packages"),
        ("GH_EXPIRY", ""),
    ] {
        t.setenv(k, v);
    }
    // The requests the stub saw, one per line: URL and the auth header's file
    // contents, so a test can prove the token never rode in an argument.
    let log = t.p("curl.log");
    write(&log, "");
    t.setenv("CURL_LOG", &log);
    t.stub("curl", CURL);
    Some((t, rp("scripts/nightly.sh"), log))
}

fn signer(t: &mut T) {
    t.setenv("PULSAR_SIGNER_URL", "https://10.0.0.5:8443");
    let f = t.p("signer.token");
    t.setenv("PULSAR_SIGNER_TOKEN_FILE", &f);
    write(&f, "sekrit-signer\n");
}

fn git_token(t: &mut T) {
    let f = t.p("git.token");
    t.setenv("PULSAR_GIT_TOKEN_FILE", &f);
    write(&f, "sekrit-git\n");
}

fn ghcr_login(t: &mut T) {
    let f = t.p("auth.json");
    t.setenv("REGISTRY_AUTH_FILE", &f);
    let b = t.sh("printf 'bot:sekrit-ghcr' | base64 -w0");
    write(&f, &format!("{{\"auths\":{{\"ghcr.io\":{{\"auth\":\"{b}\"}}}}}}"));
}

fn preflight(t: &T, nightly: &str, env: &[(&str, &str)]) -> Out {
    t.run_env(nightly, &["--preflight"], env, true)
}

#[test]
fn nothing_configured_checks_nothing_and_says_so() {
    let Some((t, n, log)) = setup() else { return };
    let o = preflight(&t, &n, &[]);
    assert_eq!(o.status, 0, "{}", o.stderr);
    assert!(o.has("signer: not configured here"), "{}", o.output);
    assert!(o.has("ghcr.io token: no REGISTRY_AUTH_FILE login here; not checked"), "{}", o.output);
    assert!(o.has("site commit token: not configured here"), "{}", o.output);
    assert!(o.has("r2: not configured here; not checked"), "{}", o.output);
    assert!(read(&log).is_empty());
}

#[test]
fn the_site_token_is_checked_against_the_site_s_repo_by_the_name_github_s_api_knows() {
    // PULSAR_SITE_REPO is a clone URL; api.github.com/repos/<owner>/<repo>.git
    // is not a repository.
    let Some((mut t, n, log)) = setup() else { return };
    git_token(&mut t);
    let o = preflight(&t, &n, &[]);
    assert_eq!(o.status, 0, "{}", o.stderr);
    let want = "https://api.github.com/repos/arclight-digital/pulsar-site Authorization: token sekrit-git";
    assert!(read(&log).lines().any(|l| l == want), "{}", read(&log));
}

#[test]
fn a_token_with_no_expiry_is_usable_and_not_a_warning() {
    // fine-grained tokens can be issued without one; GitHub then sends no header
    let Some((mut t, n, _)) = setup() else { return };
    git_token(&mut t);
    let o = preflight(&t, &n, &[("GH_EXPIRY", "")]);
    assert_eq!(o.status, 0, "{}", o.stderr);
    assert!(o.has("site commit token: usable, no expiry"), "{}", o.output);
    assert!(!o.err_has("WARNING"), "{}", o.stderr);
}

#[test]
fn everything_usable_passes() {
    let Some((mut t, n, _)) = setup() else { return };
    signer(&mut t);
    git_token(&mut t);
    ghcr_login(&mut t);
    let o = preflight(&t, &n, &[]);
    assert_eq!(o.status, 0, "{}", o.stderr);
    assert!(o.has("signer: answers"), "{}", o.output);
    assert!(o.has("ghcr.io push token: usable"), "{}", o.output);
    assert!(o.has("site commit token: usable"), "{}", o.output);
}

#[test]
fn regression_a_signer_that_does_not_answer_fails_the_night_in_its_first_minute() {
    let Some((mut t, n, _)) = setup() else { return };
    signer(&mut t);
    let o = preflight(&t, &n, &[("SIGNER_OK", "no")]);
    assert_eq!(o.status, 1, "{}", o.stderr);
    assert!(o.err_has("did not answer /cert"), "{}", o.stderr);
}

#[test]
fn regression_an_expired_site_token_fails_before_anything_is_built() {
    // 2026-09-05: the token expired, and the site learned nothing for four days.
    let Some((mut t, n, _)) = setup() else { return };
    git_token(&mut t);
    let o = preflight(&t, &n, &[("GH_CODE", "401")]);
    assert_eq!(o.status, 1, "{}", o.stderr);
    assert!(o.err_has("GitHub rejects the site commit token (401)"), "{}", o.stderr);
}

#[test]
fn a_site_token_that_cannot_push_is_refused() {
    let Some((mut t, n, _)) = setup() else { return };
    git_token(&mut t);
    let o = preflight(&t, &n, &[("GH_PUSH", "false")]);
    assert_eq!(o.status, 1, "{}", o.stderr);
    // the site's own repo, where the commit goes -- not the OS repo
    assert!(o.err_has("cannot push to arclight-digital/pulsar-site"), "{}", o.stderr);
}

#[test]
fn a_registry_token_without_write_packages_is_refused() {
    let Some((mut t, n, _)) = setup() else { return };
    ghcr_login(&mut t);
    let o = preflight(&t, &n, &[("GH_SCOPES", "read:packages")]);
    assert_eq!(o.status, 1, "{}", o.stderr);
    assert!(o.err_has("lacks write:packages"), "{}", o.stderr);
}

#[test]
fn a_token_near_its_expiry_is_named_and_still_passes() {
    let Some((mut t, n, _)) = setup() else { return };
    git_token(&mut t);
    let exp = t.sh("date -u -d '+5 days' '+%Y-%m-%d %H:%M:%S UTC'");
    let o = preflight(&t, &n, &[("GH_EXPIRY", &exp)]);
    assert_eq!(o.status, 0, "{}", o.stderr);
    assert!(o.err_has("site commit token expires in"), "{}", o.stderr);
    assert!(o.err_has("renew it"), "{}", o.stderr);
}

#[test]
fn a_token_far_from_expiry_is_not_a_warning() {
    let Some((mut t, n, _)) = setup() else { return };
    git_token(&mut t);
    let exp = t.sh("date -u -d '+200 days' '+%Y-%m-%d %H:%M:%S UTC'");
    let o = preflight(&t, &n, &[("GH_EXPIRY", &exp)]);
    assert_eq!(o.status, 0, "{}", o.stderr);
    assert!(!o.err_has("WARNING"), "{}", o.stderr);
}

#[test]
fn github_being_unreachable_is_a_warning_not_a_failed_night() {
    let Some((mut t, n, _)) = setup() else { return };
    git_token(&mut t);
    t.stub("curl", "#!/usr/bin/env bash\nexit 6\n");
    let o = preflight(&t, &n, &[]);
    assert_eq!(o.status, 0, "{}", o.stderr);
    assert!(o.err_has("could not reach api.github.com"), "{}", o.stderr);
}

#[test]
fn no_token_ever_rides_in_an_argument() {
    let Some((mut t, n, log)) = setup() else { return };
    signer(&mut t);
    git_token(&mut t);
    ghcr_login(&mut t);
    let o = preflight(&t, &n, &[]);
    assert_eq!(o.status, 0, "{}", o.stderr);
    let l = read(&log);
    assert!(!l.contains("ARG:"), "{l}");
    assert!(l.contains("Bearer sekrit-signer"), "{l}");
    assert!(l.contains("token sekrit-git"), "{l}");
    assert!(l.contains("token sekrit-ghcr"), "{l}");
}

#[test]
fn r2_preflight_checks_bucket_and_fails_on_bad_credentials() {
    let Some((mut t, n, _)) = setup() else { return };
    let aws_log = t.p("aws.log");
    write(&aws_log, "");
    t.setenv("AWS_LOG", &aws_log);
    t.stub(
        "aws",
        "#!/usr/bin/env bash\nprintf '%s key=%s\n' \"$*\" \"${AWS_ACCESS_KEY_ID:-}\" >> \"${AWS_LOG}\"\nexit \"${AWS_RC:-0}\"\n",
    );
    let r2_env = t.p("r2.env");
    write(&r2_env, "R2_BUCKET=pulsar-artifacts\nR2_ACCOUNT_ID=acct123\nR2_ACCESS_KEY_ID=r2key\nR2_SECRET_ACCESS_KEY=r2sec\n");

    let o = preflight(&t, &n, &[("R2_CREDENTIALS_FILE", &r2_env)]);
    assert_eq!(o.status, 0, "{}", o.stderr);
    assert!(o.has("r2: bucket pulsar-artifacts reachable"), "{}", o.output);
    let logged = read(&aws_log);
    assert!(
        logged.contains("s3api head-bucket --bucket pulsar-artifacts --endpoint-url https://acct123.r2.cloudflarestorage.com key=r2key"),
        "{logged}"
    );

    let o = preflight(&t, &n, &[("R2_CREDENTIALS_FILE", &r2_env), ("AWS_RC", "255")]);
    assert_eq!(o.status, 1, "{}", o.stderr);
    assert!(o.err_has("R2 bucket pulsar-artifacts at https://acct123.r2.cloudflarestorage.com is not reachable"), "{}", o.stderr);
}
