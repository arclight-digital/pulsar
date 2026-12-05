//! signer-check with stand-ins: openssl makes empty credentials, podman
//! plays signd (its audit log written where the check mounts its state) and
//! the build container (a bad token refused with a 401, the real one
//! signing two modules), run-step between them for real. No key, no signer,
//! no module is made.

mod common;
use common::T;

const CF: &str = "ARG FEDORA_VERSION=45
FROM quay.io/x/pulsar-nvidia:45
RUN echo prep
RUN --mount=type=secret,id=signer_token,target=/run/secrets/signer_token \\
    --mount=type=secret,id=signer_ca,target=/run/secrets/signer_ca \\
    echo sign
RUN echo between
RUN --mount=type=bind,source=scripts/v.sh,target=/run/v.sh \\
    modinfo -F sig_key /x.ko && echo verify
";

const OPENSSL: &str = r#"#!/bin/sh
echo "openssl $*" >> "$T/openssl-calls"
for a in "$@"; do case "$prev" in -keyout|-out) printf x > "$a" ;; esac; prev=$a; done
"#;

const PODMAN: &str = r#"#!/bin/sh
echo "podman $*" >> "$T/podman-calls"
case "$1 $2" in
  "run --rm")
    case "$*" in
      *" go build -o /out/signd "*) for a in "$@"; do case "$a" in *:/out) touch "${a%:/out}/signd" ;; esac; done ;;
      *"bad-token:/run/secrets/signer_token"*)
        [ -n "${NO_REFUSAL:-}" ] && exit 0
        echo '{"event": "cert", "status": 401, "detail": "bad token"}' >> "$(cat "$T/state-path")/audit.jsonl"
        [ -z "${AUDIT_JUNK:-}" ] || printf '%s\n' "$AUDIT_JUNK" >> "$(cat "$T/state-path")/audit.jsonl"
        echo "curl: (22) The requested URL returned error: 401" >&2; exit 1 ;;
      *"/token:/run/secrets/signer_token"*)
        for m in nvidia-drm nvidia; do echo '{"event": "sign-module", "status": 200, "name": "'$m'"}' >> "$(cat "$T/state-path")/audit.jsonl"; done
        echo "sign-file-oracle: signed 2"
        echo "signer-check: modules ${MODULES:-2}" >&2
        echo "signer-check: against the shipped MOK.der, phase 5 refuses: FATAL: neither" >&2
        exit "${STEP_RC:-0}" ;;
    esac ;;
  "run -d") for a in "$@"; do case "$a" in *:/state) printf '%s' "${a%:/state}" > "$T/state-path" ;; esac; done ;;
  "exec "*) exit "${HEALTH_RC:-0}" ;;
  "logs "*) echo "signd: listening" ;;
esac
exit 0
"#;

const SKOPEO: &str = "#!/bin/sh\necho \"skopeo $*\" >> \"$T/skopeo-calls\"\necho \"${SKOPEO_SAYS:-sha256:5555555555555555555555555555555555555555555555555555555555555555}\"\n";

fn setup(name: &str) -> T {
    let t = T::new(name);
    t.stub("openssl", OPENSSL);
    t.stub("podman", PODMAN);
    t.stub("skopeo", SKOPEO);
    t.write("repo/Containerfile.nvidia", CF);
    t.write("repo/scripts/v.sh", "#!/bin/sh\n");
    t.write("infra/services/halo/signd/main.go", "package main\n");
    t.write("infra/services/halo/signd/go.mod", "module signd\n");
    t.write("infra/services/halo/signd/README", "not hashed\n");
    // this checkout's release programs, where scripts/release-programs says
    exe(&t, "programs/sign-file-oracle", "#!/bin/sh\n");
    exe(&t, "repo/scripts/release-programs", "#!/bin/sh\necho \"release-programs $*\" >> \"$T/rp-calls\"\n[ -z \"${RP_FAIL:-}\" ] || exit 2\necho \"${T%/}/programs\"\n");
    std::fs::create_dir_all(t.p("scratch")).unwrap();
    t
}

fn exe(t: &T, rel: &str, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    t.write(rel, body);
    std::fs::set_permissions(t.p(rel), std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn run(t: &T, args: &[&str], extra: &[(&str, &str)]) -> (i32, String, String) {
    let tt = t.s("");
    let cache = t.s("cache");
    let scratch = t.s("scratch");
    let repo = t.s("repo");
    let infra = t.s("infra");
    let mut env = vec![("T", tt.as_str()), ("XDG_CACHE_HOME", cache.as_str()), ("PULSAR_SCRATCH", scratch.as_str())];
    env.extend_from_slice(extra);
    let mut a = vec!["signer-check", "--repo", repo.as_str(), "--infra", infra.as_str()];
    a.extend_from_slice(args);
    t.run(&a, ".", &env)
}

fn untimed(s: &str) -> String {
    s.lines()
        .map(|l| match l.strip_prefix("==> [") {
            Some(rest) if rest.len() > 10 && &rest[8..10] == "] " => format!("==> [T] {}", &rest[10..]),
            _ => l.to_string(),
        })
        .map(|l| l + "\n")
        .collect()
}

const IMAGE: &str = "ghcr.io/arclight-digital/pulsar-nvidia@sha256:5555555555555555555555555555555555555555555555555555555555555555";

#[test]
fn the_signing_step_and_phase_5_against_a_test_signer() {
    let t = setup("sg-pass");
    let (rc, out, err) = run(&t, &[], &[]);
    assert_eq!(rc, 0, "{out}{err}");
    let signd = t.s("infra/services/halo/signd");
    assert_eq!(
        untimed(&out),
        format!(
            "==> [T] building signd from {signd}\n\
             ==> [T] signd with a test key and CA, in a pod, from {}\n\
             ==> [T] control: a token signd didn't mint\n\
             ==> [T] refused: phase 3 exit 1, signd logged cert 401 (bad token)\n\
             ==> [T] phase 3 (line 4) then phase 5 (line 8), at idle priority\n\
             sign-file-oracle: signed 2\n\
             run-step: Containerfile.nvidia:8 in {IMAGE}\n\
             signer-check: modules 2\n\
             signer-check: against the shipped MOK.der, phase 5 refuses: FATAL: neither\n\
             ==> [T] passed: 2 modules built and signed by the test key through signd (2 signatures logged for nvidia, nvidia-drm); the token was on no command line; the shipped MOK.der is refused\n",
            &IMAGE[..70]
        )
    );
    // the work folder is gone; signd is cached by its source
    assert_eq!(std::fs::read_dir(t.p("scratch")).unwrap().count(), 0);
    let cached: Vec<String> = std::fs::read_dir(t.p("cache/pulsar/signer-check")).unwrap().flatten().map(|d| d.file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(cached.len(), 1, "{cached:?}");
    assert!(cached[0].starts_with("signd-") && cached[0].len() == 6 + 16, "{cached:?}");
    let pc = t.read("podman-calls");
    // the step ran with the signing step first and both secrets, in the pod
    let step = pc.lines().filter(|l| l.starts_with("podman run --rm --security-opt label=disable -v ")).last().unwrap();
    assert!(step.contains(" --pod pulsar-signer-check-"), "{step}");
    assert!(step.contains(":/signer-check/module.der:ro -v "), "{step}");
    // with this checkout's sign-file-oracle where the image would have it
    let programs = t.s("programs");
    assert!(step.contains(&format!(" -v {programs}/sign-file-oracle:/usr/libexec/pulsar/sign-file-oracle:ro -v ")), "{step}");
    assert_eq!(t.read("rp-calls"), "release-programs \n");
    assert!(step.contains("/creds/ca.pem:/run/secrets/signer_ca:ro"), "{step}");
    assert!(step.contains(" -e FEDORA_VERSION=45 -e PULSAR_SIGNER_URL=https://127.0.0.1:8443 "), "{step}");
    assert!(pc.lines().last().unwrap().starts_with("podman pod rm -f pulsar-signer-check-"), "{pc}");
    // the build container's set-up and check, word for word, around the steps
    let q = |s: &str| shlex::try_quote(s).unwrap().into_owned();
    assert!(pc.contains(&format!("echo \"run-step: prep\" >&2; /bin/sh -c {}\n", q(pulsar_gate::signer_check::PREP))), "{pc}");
    assert!(pc.contains(&format!("echo \"run-step: the step passed; checking\" >&2; exec /bin/sh -c {} run-step  ", q(pulsar_gate::signer_check::CHECK))), "{pc}");
    assert!(pulsar_gate::signer_check::PREP.contains("      case \"$a\" in *\"$tok\"*) echo \"${a%%\"$tok\"*}<token>\" >> /tmp/argv-hits ;; esac\n"));
    assert!(pulsar_gate::signer_check::CHECK.ends_with("phase 5 refuses: $(grep -m1 FATAL /tmp/control)\" >&2\n"));
    assert_eq!(t.read("openssl-calls").lines().count(), 4);
    assert_eq!(t.read("skopeo-calls"), "skopeo inspect --no-tags --format {{.Digest}} docker://ghcr.io/arclight-digital/pulsar-nvidia:latest\n");
    // a second run takes signd from the cache
    let (rc, out, _) = run(&t, &["--after", "3", "--after", "7", "--after", "3"], &[]);
    assert_eq!(rc, 0);
    assert!(!out.contains("building signd"), "{out}");
    let step = t.read("podman-calls").lines().filter(|l| l.contains("echo \"run-step: running line 3 first\"")).count();
    assert!(step >= 1);
}

#[test]
fn an_unminted_token_that_isnt_refused_fails_and_keeps_its_work() {
    let t = setup("sg-norefuse");
    let (rc, out, _) = run(&t, &["--image", "img:1"], &[("NO_REFUSAL", "1")]);
    assert_eq!(rc, 1);
    let o = untimed(&out);
    assert!(o.contains("==> [T] FAILED: an unminted token was not refused (exit 0, 0 refusals logged)\nkept "), "{o}");
    assert!(!t.p("skopeo-calls").exists(), "--image needs no lookup");
}

#[test]
fn too_few_modules_signed_fails() {
    let t = setup("sg-few");
    let (rc, out, _) = run(&t, &[], &[("MODULES", "3")]);
    assert_eq!(rc, 1);
    assert!(untimed(&out).contains("==> [T] FAILED: 3 modules, 2 signed by signd\nkept "), "{out}");
    let t = setup("sg-steprc");
    let (rc, out, _) = run(&t, &[], &[("STEP_RC", "4")]);
    assert_eq!(rc, 1);
    assert!(untimed(&out).contains("==> [T] FAILED: exit 4 (step log: "), "{out}");
}

/// signd's log decides the verdict: a line of it that can't be read stops
/// the check, where it once read as no refusal or no signature.
#[test]
fn a_line_of_signds_log_that_cant_be_read_is_an_error() {
    for (junk, why) in [
        ("not json", "expected ident at line 1 column 2"),
        ("[401]", "not a JSON object"),
        ("{\"event\": \"cert\", \"status\": \"401\"}", "invalid type: string \"401\", expected i64"),
        ("{\"event\": 7, \"status\": 401}", "invalid type: integer `7`, expected a string"),
    ] {
        let t = setup("sg-junk");
        let (rc, out, err) = run(&t, &["--image", "img:1"], &[("AUDIT_JUNK", junk)]);
        assert_eq!(rc, 1, "{junk}: {out}{err}");
        assert_eq!(err, format!("signer-check: signd's audit log, line 2: {why}\n"), "{junk}");
        assert!(!out.contains("refused:") && !out.contains("passed"), "{junk}: {out}");
    }
}

/// The image is named by the digest skopeo gives: an answer that is no
/// digest is an error, and nothing is run on it.
#[test]
fn an_answer_from_skopeo_that_is_no_digest_is_an_error() {
    let t = setup("sg-digest");
    let (rc, out, err) = run(&t, &[], &[("SKOPEO_SAYS", "<no value>")]);
    assert_eq!((rc, out.as_str()), (1, ""), "{err}");
    assert_eq!(err, "signer-check: skopeo gave no digest for ghcr.io/arclight-digital/pulsar-nvidia:latest: <no value>\n");
    assert!(!t.p("podman-calls").exists());
}

/// The module count comes from the step's log: a line that names no number
/// is an error.
#[test]
fn a_module_count_that_is_no_number_is_an_error() {
    let t = setup("sg-count");
    let (rc, out, err) = run(&t, &["--image", "img:1"], &[("MODULES", "many")]);
    assert_eq!(rc, 1, "{out}{err}");
    assert_eq!(err, "signer-check: the step's log gives no module count: signer-check: modules many\n");
    assert!(!out.contains("passed"), "{out}");
}

#[test]
fn refusals_before_anything_runs() {
    let t = setup("sg-refuse");
    t.write("repo/Containerfile.nvidia", "FROM x\nRUN modinfo -F sig_key a\n");
    let repo = t.s("repo");
    let (rc, _, err) = run(&t, &["--image", "x"], &[]);
    assert_eq!((rc, err), (1, format!("signer-check: expected one signing step and one verify step in {repo}/Containerfile.nvidia, found [] and [2]\n")));
    let (rc, _, err) = t.run(&["signer-check", "--infra", "/nowhere"], ".", &[]);
    assert_eq!((rc, err.as_str()), (1, "signer-check: no signd source under /nowhere/services/halo/signd; pass the infra checkout with --infra\n"));
    assert!(!t.p("podman-calls").exists());
}

#[test]
fn the_sign_file_oracle_is_this_checkouts() {
    // PULSAR_RUST_BIN names the build: taken as it is
    let t = setup("sg-rp-given");
    exe(&t, "given/sign-file-oracle", "#!/bin/sh\n");
    let given = t.s("given");
    let (rc, out, err) = run(&t, &[], &[("PULSAR_RUST_BIN", given.as_str())]);
    assert_eq!(rc, 0, "{out}{err}");
    assert!(!t.p("rp-calls").exists());
    assert!(t.read("podman-calls").contains(&format!(" -v {given}/sign-file-oracle:/usr/libexec/pulsar/sign-file-oracle:ro -v ")));

    // a build without one: refused before anything runs
    let t = setup("sg-rp-none");
    let none = t.s("none");
    std::fs::create_dir_all(&none).unwrap();
    let (rc, _, err) = run(&t, &["--image", "x"], &[("PULSAR_RUST_BIN", none.as_str())]);
    assert_eq!((rc, err), (1, format!("signer-check: no sign-file-oracle in {none}\n")));
    assert!(!t.p("podman-calls").exists() && !t.p("openssl-calls").exists());

    // no build to be had: release-programs' failure ends it
    let t = setup("sg-rp-fail");
    let (rc, _, err) = run(&t, &["--image", "x"], &[("RP_FAIL", "1")]);
    assert_eq!(rc, 1);
    let repo = t.s("repo");
    assert_eq!(err, format!("signer-check: {repo}/scripts/release-programs: exit status 2\n"));
    assert!(!t.p("podman-calls").exists());
}
