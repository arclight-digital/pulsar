//! assemble, as far as it gets before it asks git anything: what the
//! published image says of itself, read from a stand-in skopeo. There is
//! no git on the PATH here, and no podman: neither may be reached.
//!
//! The rest (the Containerfile it writes, the files it removes, what it
//! hands podman and boot-check) needs the commits of a checkout, so it is
//! in rust/pulsar-tests/tests/gate-steps.rs, on checkouts the real git made.

mod common;
use common::T;

const REV: &str = "1234567890abcdef1234567890abcdef12345678";
const DIGEST: &str = "sha256:111111111111aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

const SKOPEO: &str = r#"#!/bin/sh
echo "skopeo $*" >> "$T/skopeo-calls"
case "$3" in
  docker://ghcr.io/arclight-digital/pulsar:latest)
    if [ -n "${BASE_JSON:-}" ]; then base=', "digital.arclight.pulsar.base-image": '"$BASE_JSON"; else base=; fi
    echo '{"Digest": "'"$DIGEST"'", "Labels": {"org.opencontainers.image.revision": "'"$REV"'"'"$base"'}}' ;;
  *) exit 0 ;;
esac
"#;

fn setup(name: &str) -> T {
    let t = T::new(name);
    t.stub("skopeo", SKOPEO);
    // podman, which must not be reached: it would say so
    t.stub("podman", "#!/bin/sh\necho \"podman $*\" >> \"$T/reached\"\nexit 1\n");
    t.write("repo/Containerfile", "FROM x\n# pulsar: the base ends here.\nRUN echo lower\n");
    t
}

fn run(t: &T, args: &[&str], extra: &[(&str, &str)]) -> (i32, String, String) {
    let repo = t.s("repo");
    let tt = t.s("");
    let mut env = vec![("T", tt.as_str()), ("REV", REV), ("DIGEST", DIGEST)];
    env.extend_from_slice(extra);
    let mut a = vec!["assemble", "--repo", repo.as_str()];
    a.extend_from_slice(args);
    t.run(&a, ".", &env)
}

#[test]
fn a_base_label_that_is_no_text_is_an_error() {
    // a label that is no text can't be read: nothing is assembled on a guess
    for (i, (v, why)) in [("0", "invalid type: integer `0`, expected a string"), ("false", "invalid type: boolean `false`, expected a string")].iter().enumerate() {
        let t = setup(&format!("as-bad{i}"));
        let (rc, out, err) = run(&t, &["--no-boot"], &[("BASE_JSON", v)]);
        assert_eq!((rc, out.as_str()), (1, ""), "{v}: {err}");
        assert!(err.starts_with(&format!("assemble: what skopeo inspect printed can't be used: {why} at line 1 column ")), "{v}: {err}");
        assert_eq!(err.lines().count(), 1, "{err}");
        assert!(!t.p("reached").exists(), "{v}: {}", t.read("reached"));
    }
}

#[test]
fn an_answer_with_no_digest_or_no_revision_is_an_error() {
    // skopeo's answer without the fields read
    let t = setup("as-no-digest");
    t.stub("skopeo", "#!/bin/sh\necho '{\"Labels\": {\"org.opencontainers.image.revision\": \"abc\"}}'\n");
    let (rc, out, err) = run(&t, &["--no-boot"], &[]);
    assert_eq!((rc, out.as_str()), (1, ""), "{err}");
    assert!(err.starts_with("assemble: what skopeo inspect printed can't be used: missing field `Digest`"), "{err}");
    assert!(!t.p("reached").exists(), "{}", t.read("reached"));
    let t = setup("as-no-rev");
    t.stub("skopeo", "#!/bin/sh\necho '{\"Digest\": \"sha256:1\", \"Labels\": {}}'\n");
    let (rc, _, err) = run(&t, &["--no-boot"], &[]);
    assert_eq!(rc, 1);
    assert!(err.starts_with("assemble: what skopeo inspect printed can't be used: missing field `org.opencontainers.image.revision`"), "{err}");
    assert!(!t.p("reached").exists(), "{}", t.read("reached"));
}

#[test]
fn with_no_git_nothing_is_built() {
    // the published image read, its commit is asked of git: with none to
    // ask, that is the end, and podman is not reached
    let t = setup("as-no-git");
    let (rc, out, err) = run(&t, &["--no-boot"], &[]);
    assert_eq!((rc, out.as_str()), (1, ""), "{err}");
    assert!(err.starts_with("assemble: git"), "{err}");
    assert_eq!(t.read("skopeo-calls"), "skopeo inspect --no-tags docker://ghcr.io/arclight-digital/pulsar:latest\n");
    assert!(!t.p("reached").exists(), "{}", t.read("reached"));
}
