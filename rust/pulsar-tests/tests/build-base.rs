//! tests/build-base.bats, in Rust: build.sh builds the Containerfile's base
//! stage first and, on a pushed build, publishes it as
//! <image>-base:<version>; the image is built on that local copy and records
//! the pushed digest as digital.arclight.pulsar.base-image, which is what
//! scripts/assemble builds a commit's half on. (The real path is the
//! builder's: a manual run of the branch.)

#[path = "common/release.rs"]
mod release;
use release::*;

fn setup() -> Option<(T, String, String)> {
    if !need_release() {
        return None;
    }
    let t = T::new(&[]);
    let log = t.p("calls");
    // podman: builds succeed and are logged; anything else ends the run here
    t.stub(
        "podman",
        &format!(
            "#!/usr/bin/env bash\necho \"podman $*\" >> \"{log}\"\n[ \"$1\" = build ] && exit 0\n[ \"$1\" = info ] && {{ echo \"{}\"; exit 0; }}\nexit 1\n",
            t.d()
        ),
    );
    // skopeo copy: logged, and writes the digest file it is asked for
    t.stub(
        "skopeo",
        &format!("#!/usr/bin/env bash\necho \"skopeo $*\" >> \"{log}\"\nwhile [ $# -gt 0 ]; do [ \"$1\" = --digestfile ] && echo sha256:feed > \"$2\"; shift; done\nexit 0\n"),
    );
    for s in ["jq", "tar"] {
        t.stub(s, "#!/usr/bin/env bash\nexit 0\n");
    }
    Some((t, rp("scripts/build.sh"), log))
}

/// grep -n PATTERN | cut -d: -f1 | head -1, for a fixed string
fn line_of(calls: &str, pred: impl Fn(&str) -> bool) -> Option<usize> {
    calls.lines().position(pred).map(|i| i + 1)
}

#[test]
fn a_pushed_build_the_base_stage_first_pushed_and_the_image_built_on_it_and_naming_its_digest() {
    let Some((t, build, log)) = setup() else { return };
    let _ = t.run(&build, &["--version", "45.20261201.7", "--image", "ghcr.io/example/pulsar", "--work", &t.p("work"), "--push", "--no-wallpapers"]);
    let calls = read(&log);
    let base = line_of(&calls, |l| l.contains("--target base"));
    let push = line_of(&calls, |l| {
        l.starts_with("skopeo copy ")
            && l.contains("containers-storage:localhost/pulsar-base-build:45.20261201.7 docker://ghcr.io/example/pulsar-base:45.20261201.7")
    });
    let fin = line_of(&calls, |l| l.contains("--build-arg BASE=localhost/pulsar-base-build:45.20261201.7"));
    let (Some(base), Some(push), Some(fin)) = (base, push, fin) else { panic!("{calls}") };
    assert!(base < push && push < fin, "{calls}");
    let line = |n: usize| calls.lines().nth(n - 1).unwrap().to_string();
    let re = |l: &str, a: &str, b: &str| l.find(a).is_some_and(|i| l[i..].contains(b));
    // the base says what it is, and that it is not a system to install
    assert!(re(&line(base), "org.opencontainers.image.description=Build input for Pulsar", "Not an operating system to install"), "{calls}");
    assert!(line(base).contains("org.opencontainers.image.source=https://github.com/arclight-digital/pulsar"), "{calls}");
    assert!(line(fin).contains("--label digital.arclight.pulsar.base-image=ghcr.io/example/pulsar-base@sha256:feed"), "{calls}");
    assert!(line(fin).contains("--pull=never"), "{calls}");
    // the image says what it is itself: labels carry through FROM, and the
    // base's description says "not an operating system to install"
    assert!(line(fin).contains("org.opencontainers.image.description=Pulsar: stylish"), "{calls}");
    let chunked: Vec<&str> = calls.lines().filter(|l| l.contains("build-chunked-oci")).collect();
    assert!(chunked.iter().any(|l| l.contains("org.opencontainers.image.description=Pulsar: stylish")), "{calls}");
    // and the rechunk sets it again, with the other labels the image keeps
    assert!(
        chunked.iter().any(|l| l.contains("--label digital.arclight.pulsar.base-image=ghcr.io/example/pulsar-base@sha256:feed")),
        "{calls}"
    );
}

#[test]
fn an_unpushed_build_builds_on_its_base_and_pushes_and_names_nothing() {
    let Some((t, build, log)) = setup() else { return };
    let _ = t.run(&build, &["--image", "localhost/pulsar", "--work", &t.p("work"), "--no-wallpapers"]);
    let calls = read(&log);
    assert!(calls.contains("--target base"), "{calls}");
    assert!(calls.contains("--build-arg BASE=localhost/pulsar-base-build:local"), "{calls}");
    assert!(!calls.contains("pulsar-base:"), "{calls}");
    assert!(!calls.contains("digital.arclight.pulsar.base-image"), "{calls}");
}
