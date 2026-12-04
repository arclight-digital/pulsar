//! root-check with stand-ins for git, podman, skopeo, jq and date: what it
//! runs, what it prints, the record it appends and the userland note it
//! asks git for, byte for byte. Nothing real is built, run or booted.

mod common;
use common::T;
use sha2::{Digest, Sha256};

const SHA: &str = "0123456789abcdef0123456789abcdef01234567";
const BASE: &str = "fedcba9876543210fedcba9876543210fedcba98";
const FP_FIX: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/podman-export");

/// git: answers for the checkout and the clone, every call written down
const GIT: &str = r#"#!/bin/sh
echo "git $*" >> "$T/git-calls"
[ "$1" = -C ] && { dir=$2; shift 2; }
case "$1 $2" in
  "rev-parse --verify") [ "$3" = "${GOOD_REV:-HEAD}^{commit}" ] || { echo "fatal: Needed a single revision" >&2; exit 128; }
                        echo "$SHA" ;;
  "rev-parse --git-common-dir") echo .git ;;
  "rev-parse --path-format=absolute") echo "$T/repo/.git" ;;
  "diff --quiet") exit "${DIRTY:-0}" ;;
  "clone -q") mkdir -p "$6" && cp -R "$T/commit/." "$6/" ;;
  "checkout -q") exit 0 ;;
  "cat-file -e") exit 0 ;;
  "diff --name-only") if [ "$5" = "--" ]; then cat "$T/boot-paths" 2>/dev/null; else cat "$T/changed" 2>/dev/null; fi; exit 0 ;;
  "show $BASE:"*) f=${2#*:}
                  if [ -f "$T/old/$f" ]; then cat "$T/old/$f"; elif [ -f "$dir/$f" ]; then cat "$dir/$f"; else exit 128; fi ;;
  "show "*) exit 128 ;;
  "rev-parse --short") echo abc1234 ;;
  "ls-tree -r") exit 0 ;;
  "ls-files --others") exit 0 ;;
  "notes --ref=pulsar-userland") exit 0 ;;
  *) echo "unexpected: git $*" >&2; exit 1 ;;
esac
"#;

const PODMAN: &str = r#"#!/bin/sh
echo "podman $*" >> "$T/podman-calls"
case "$1 $2" in
  "image inspect") case "$4" in *Labels*) cat "$T/want" ;; *) echo 1764800000 ;; esac ;;
  "system service") exec python3 -c 'import socket, sys, time
s = socket.socket(socket.AF_UNIX); s.bind(sys.argv[1]); time.sleep(600)' "${4#unix://}" ;;
  "build -q") echo built ;;
  "build --file") exit "${ASSEMBLE_RC:-1}" ;;
  "create "*) echo cid1 ;;
  "cp "*) if [ "${3%test-tools/}" != "$3" ]; then cp -R "$T/test-tools-tree/." "$3"
          elif [ -d "$T/userland-tree" ]; then cp -R "$T/userland-tree/." "$3"
          else mkdir -p "$3usr/libexec/pulsar" && printf '#!/bin/sh\n' > "$3usr/libexec/pulsar/pulsar-agent-gate" && chmod 755 "$3usr/libexec/pulsar/pulsar-agent-gate"; fi ;;
  "export "*) cat "$T/export.tar" ;;
  "run --rm")
    case "$*" in
      *" /t/"*)
        # a Rust test program: its --list ($T/rt-list/<prog>), or its run's
        # output and status ($T/rt-out/<prog>, .rc), else every case passing
        all="$*"; p=${all#* /t/}; p=${p%% *}
        case "$*" in
          *" --list"*) if [ -f "$T/rt-list/$p" ]; then cat "$T/rt-list/$p"; else printf 'a: test\nb: test\nnode::n: test\n'; fi ;;
          *) if [ -f "$T/rt-out/$p" ]; then cat "$T/rt-out/$p"; exit "$(cat "$T/rt-out/$p.rc" 2>/dev/null || echo 0)"; fi
             printf '\nrunning 2 tests\ntest a ... ok\ntest b ... ok\n\nsuccesses:\n\ntest result: ok. 2 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s\n' ;;
        esac ;;
      *"/b/bin/bats"*)
        # the file's TAP for this run ($T/tap/<file>.front with the CLI
        # given, .plain otherwise), and its status
        all="$*"; f=${all##*/}
        case "$*" in *" -e PULSAR_CLI="*) r=front ;; *) r=plain ;; esac
        if [ -f "$T/tap/$f.$r" ]; then cat "$T/tap/$f.$r"; exit "$(cat "$T/tap/$f.$r.rc" 2>/dev/null || echo 0)"; fi
        printf '1..2\nok 1 one\nok 2 two\n' ;;
      *":/repo:ro"*) echo "the step ran"; exit "${STEP_RC:-0}" ;;
      *"/usr/lib/os-release"*) echo 45.1 ;;
      *) echo "shape: nproc 8, memory.max 17179869184, /tmp 7.6G, podman reachable"; exit "${RUN_RC:-0}" ;;
    esac ;;
esac
exit 0
"#;

const SKOPEO: &str = r#"#!/bin/sh
echo "skopeo $*" >> "$T/skopeo-calls"
[ -n "${SKOPEO_RC:-}" ] && { echo "skopeo: unauthorized" >&2; exit "$SKOPEO_RC"; }
case "$*" in
  *"{{.Digest}}"*) echo sha256:aaaabbbbccccddddeeeeffff00001111aaaabbbbccccddddeeeeffff00001111 ;;
  *) echo '{"Digest": "sha256:aaaabbbbccccddddeeeeffff00001111aaaabbbbccccddddeeeeffff00001111", "Labels": {"org.opencontainers.image.revision": "'"$BASE"'"}}' ;;
esac
"#;

fn setup(name: &str, userland: bool) -> T {
    let t = T::new(name);
    t.stub("git", GIT);
    t.stub("podman", PODMAN);
    t.stub("skopeo", SKOPEO);
    t.stub("jq", "#!/bin/sh\ncat > /dev/null\necho \"$BASE\"\n");
    t.stub("date", "#!/bin/sh\ncase \"$1\" in +%s) echo 1764800100 ;; *) echo 2026-12-03T00:00:00+00:00 ;; esac\n");
    for tool in ["mktemp", "timeout", "python3", "cp"] {
        t.link(tool);
    }
    let cf = "# the gate's container\nFROM registry.fedoraproject.org/fedora:44\n";
    t.write("repo/tests/root-check/Containerfile", cf);
    std::fs::create_dir_all(t.p("repo/.git")).unwrap();
    let want: String = Sha256::digest(cf.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
    t.write("want", &want[..16]);
    let commit_cf = if userland {
        "ARG FEDORA_VERSION=45\nFROM scratch AS userland\nCOPY a /a\nFROM quay.io/x/base:45\nRUN echo hi\n"
    } else {
        "ARG FEDORA_VERSION=45\nFROM quay.io/x/base:45\nRUN echo hi\n"
    };
    t.write("commit/Containerfile", commit_cf);
    if userland {
        t.write("commit/tests/agent-gate.bats", "#!/usr/bin/env bats\n");
        t.write("home/.cache/pulsar-bats/usr/bin/bats", "#!/bin/sh\n");
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(t.p("home/.cache/pulsar-bats/usr/bin/bats"), std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::copy(format!("{FP_FIX}.tar"), t.p("export.tar")).unwrap();
    }
    t
}

fn run(t: &T, args: &[&str], extra: &[(&str, &str)]) -> (i32, String, String) {
    let repo = t.s("repo");
    let tt = t.s("");
    let mut env = vec![("PULSAR_GATE_REPO", repo.as_str()), ("PULSAR_INFRA", "/infra"), ("SHA", SHA), ("BASE", BASE), ("T", tt.as_str())];
    env.extend_from_slice(extra);
    let mut a = vec!["root-check"];
    a.extend_from_slice(args);
    t.run(&a, "repo", &env)
}

fn clone_dir(t: &T) -> String {
    let calls = t.read("git-calls");
    let line = calls.lines().find(|l| l.starts_with("git clone ")).expect("cloned").to_string();
    line.rsplit(' ').next().unwrap().to_string()
}

#[test]
fn a_passing_check_is_recorded() {
    let t = setup("rc-pass", false);
    let (rc, out, err) = run(&t, &[], &[]);
    assert_eq!(rc, 0, "{out}\n{err}");
    assert_eq!(
        out,
        "checking 0123456789ab as root, 8 CPUs, 16g memory, 7700m /tmp in RAM\n\
         shape: nproc 8, memory.max 17179869184, /tmp 7.6G, podman reachable\n\
         build steps this commit changed, run in the published image\n\
         root check: 0123456789ab PASSED\n"
    );
    assert_eq!(err, "");
    assert_eq!(t.read("repo/.git/local-checks"), format!("{SHA} passed 2026-12-03T00:00:00+00:00 root-check\n"));
    // the clone and its socket are gone; nothing was rebuilt or pruned
    let clone = clone_dir(&t);
    assert!(clone.starts_with("/var/tmp/pulsar-root-check.") && clone.ends_with("/pulsar"), "{clone}");
    assert!(!std::path::Path::new(&clone).parent().unwrap().exists());
    let pc = t.read("podman-calls");
    assert!(!pc.contains("podman build") && !pc.contains("prune"), "{pc}");
    let work = clone.trim_end_matches("/pulsar");
    // the container's script, word for word
    assert!(pc.contains(&format!(
        "podman run --rm --security-opt label=disable --cpus 8 --memory 16g --memory-swap 16g --tmpfs /tmp:size=7700m -v {work}:{work} -w {clone} -e CONTAINER_HOST=unix://{work}/podman.sock -e CPUS=8 localhost/pulsar-root-check:44 bash -c {}\n",
        pulsar_gate::root_check::SHAPE
    )), "{pc}");
    assert!(pulsar_gate::root_check::SHAPE.ends_with("      ./scripts/check.sh\n    \""));
    // the port ran its own changed-steps on the clone
    assert!(t.read("git-calls").contains(&format!("git -C {clone} diff --name-only {BASE} HEAD\n")));
}

#[test]
fn a_userland_commit_runs_its_rust_tests_and_gets_its_fingerprint_noted() {
    let t = setup("rc-userland", true);
    let (rc, out, err) = run(&t, &["abc"], &[("GOOD_REV", "abc")]);
    assert_eq!(rc, 0, "{out}\n{err}");
    let fp = std::fs::read_to_string(format!("{FP_FIX}.fp")).unwrap();
    let fp = fp.split(' ').next().unwrap();
    // podman's own export of a tree with no ignored outputs: the hash isn't
    // the fixture's (wall.png counts here), so take it from the note
    let calls = t.read("git-calls");
    let note = calls.lines().find(|l| l.starts_with("git notes ")).expect("noted").to_string();
    let noted = note.split(' ').nth(6).unwrap().to_string();
    assert_eq!(note, format!("git notes --ref=pulsar-userland add -f -m {noted} {SHA}"));
    assert_eq!(noted.len(), 64);
    assert_ne!(noted, fp);
    assert_eq!(
        out,
        format!(
            "checking 0123456789ab as root, 8 CPUs, 16g memory, 7700m /tmp in RAM\n\
             shape: nproc 8, memory.max 17179869184, /tmp 7.6G, podman reachable\n\
             build steps this commit changed, run in the published image\n\
             tests that need this commit's Rust programs, in the published image\n\
             \x20 tests/agent-gate.bats: 2/2 passed\n\
             userland {} recorded on 0123456789ab: push refs/notes/pulsar-userland with main\n\
             root check: 0123456789ab PASSED\n",
            &noted[..16]
        )
    );
    assert!(err.ends_with("userland-fingerprint: 20 entries (0 ignored build outputs left out)\n"), "{err}");
    let pc = t.read("podman-calls");
    let clone = clone_dir(&t);
    let work = clone.trim_end_matches("/pulsar");
    let home = t.s("home");
    assert!(pc.contains(&format!(
        "podman run --rm --init --network none --ulimit core=0 --security-opt label=disable --tmpfs /tmp:mode=1777 --user 65534:65534 -e HOME=/tmp -e TMPDIR=/var/tmp -e LANG=C.UTF-8 -e SHELL=/bin/bash -v {clone}:/r:ro -v {home}/.cache/pulsar-bats/usr:/b:ro -v {work}/userland/usr/libexec/pulsar/pulsar-agent-gate:/usr/local/libexec/pulsar-agent-gate:ro -e PULSAR_AGENT_GATE=/usr/local/libexec/pulsar-agent-gate -w /tmp ghcr.io/arclight-digital/pulsar@{DIGEST} /b/bin/bats --filter-tags !node -f . /r/tests/agent-gate.bats\n"
    )), "{pc}");
    assert_eq!(t.read("repo/.git/local-checks"), format!("{SHA} passed 2026-12-03T00:00:00+00:00 root-check\n"));
}

#[test]
fn a_failing_check_fails_and_records_nothing() {
    let t = setup("rc-fail", false);
    let (rc, out, err) = run(&t, &[], &[("RUN_RC", "1"), ("DIRTY", "1")]);
    assert_eq!(rc, 1);
    assert!(out.starts_with("checking 0123456789ab as root"), "{out}");
    assert!(!out.contains("build steps"));
    assert_eq!(
        err,
        "note: uncommitted changes are not part of this check; it checks 0123456789ab\nroot check: 0123456789ab FAILED\n"
    );
    assert_eq!(t.read("repo/.git/local-checks"), "");
}

#[test]
fn an_unreadable_published_image_could_not_run() {
    let t = setup("rc-skopeo", false);
    let (rc, _, err) = run(&t, &[], &[("SKOPEO_RC", "1")]);
    assert_eq!(rc, 2);
    assert_eq!(
        err,
        "could not read the published image: skopeo: unauthorized\nroot check: 0123456789ab could not run\n"
    );
    assert_eq!(t.read("repo/.git/local-checks"), "");
}

#[test]
fn a_commit_that_isnt_one_is_status_2() {
    let t = setup("rc-badrev", false);
    let (rc, out, err) = run(&t, &["nope"], &[]);
    assert_eq!((rc, out.as_str(), err.as_str()), (2, "", "fatal: Needed a single revision\n"));
}

#[test]
fn a_stale_gate_image_is_rebuilt_and_pruned() {
    let t = setup("rc-stale", false);
    t.write("want", "something-else");
    let (rc, out, err) = run(&t, &[], &[]);
    assert_eq!(rc, 0, "{err}");
    assert!(out.starts_with("building localhost/pulsar-root-check:44\n"), "{out}");
    let pc = t.read("podman-calls");
    let repo = t.s("repo");
    assert!(pc.contains(&format!("podman build -q --pull=newer --label pulsar.containerfile=")), "{pc}");
    assert!(pc.contains(&format!(" -t localhost/pulsar-root-check:44 {repo}/tests/root-check\npodman image prune -f\n")), "{pc}");
}

/// A commit whose Containerfiles changed since the published image: what
/// changed-steps answers (through the stand-in git) and what runs.
fn changed(t: &T, files: &[(&str, &str, &str)]) {
    let mut names = String::new();
    for (f, old, new) in files {
        t.write(&format!("old/{f}"), old);
        t.write(&format!("commit/{f}"), new);
        names.push_str(&format!("{f}\n"));
    }
    t.write("changed", &names);
}

const CF_OLD: &str = "ARG FEDORA_VERSION=45\nFROM quay.io/x/base:45\nRUN echo old\nRUN echo old two\n";
const CF_NEW: &str = "ARG FEDORA_VERSION=45\nFROM quay.io/x/base:45\nRUN echo hi\nRUN echo two\n";
const DIGEST: &str = "sha256:aaaabbbbccccddddeeeeffff00001111aaaabbbbccccddddeeeeffff00001111";

#[test]
fn changed_build_steps_run_in_the_published_image_in_file_order() {
    let t = setup("rc-steps", false);
    changed(&t, &[("Containerfile", CF_OLD, CF_NEW)]);
    let (rc, out, err) = run(&t, &[], &[]);
    assert_eq!(rc, 0, "{out}{err}");
    assert_eq!(
        out,
        format!(
            "checking 0123456789ab as root, 8 CPUs, 16g memory, 7700m /tmp in RAM\n\
             shape: nproc 8, memory.max 17179869184, /tmp 7.6G, podman reachable\n\
             build steps this commit changed, run in the published image\n\
             \x20 Containerfile\t3\tits text changed\n\
             \x20 Containerfile\t4\tits text changed\n\
             running Containerfile: 3 4 in ghcr.io/arclight-digital/pulsar@sha256:aaaabbbbcccc\n\
             \x20 Containerfile: passed\n\
             root check: 0123456789ab PASSED\n"
        )
    );
    let clone = clone_dir(&t);
    let pc = t.read("podman-calls");
    assert!(pc.contains(&format!(
        "podman run --rm --security-opt label=disable -v {clone}:/repo:ro -e FEDORA_VERSION=45 ghcr.io/arclight-digital/pulsar@{DIGEST} bash -c set -e\necho \"run-step: running line 3 first\" >&2\n/bin/sh -c \"${{3}}\"\n"
    )), "{pc}");
    assert_eq!(t.read("skopeo-calls").lines().nth(1), Some("skopeo inspect --no-tags --format {{.Digest}} docker://ghcr.io/arclight-digital/pulsar:latest"));
}

#[test]
fn a_failing_step_fails_the_check_with_its_log() {
    let t = setup("rc-stepfail", false);
    changed(&t, &[("Containerfile", CF_OLD, CF_NEW)]);
    let (rc, out, err) = run(&t, &[], &[("STEP_RC", "1")]);
    assert_eq!(rc, 1);
    assert!(out.ends_with("running Containerfile: 3 4 in ghcr.io/arclight-digital/pulsar@sha256:aaaabbbbcccc\n"), "{out}");
    assert_eq!(
        err,
        format!(
            "run-step: Containerfile:4 in ghcr.io/arclight-digital/pulsar@{DIGEST}\nthe step ran\nFAIL: Containerfile: a changed build step failed (above)\nroot check: 0123456789ab FAILED\n"
        )
    );
    assert_eq!(t.read("repo/.git/local-checks"), "");
}

#[test]
fn a_changed_step_that_needs_a_secret_waits_for_the_builder() {
    let t = setup("rc-secret", false);
    let new = CF_NEW.replace("RUN echo hi", "RUN --mount=type=secret,id=tok,target=/t cat /t");
    changed(&t, &[("Containerfile", CF_OLD, &new)]);
    let (rc, out, err) = run(&t, &[], &[]);
    assert_eq!(rc, 1);
    assert!(out.ends_with("  Containerfile\t3\tsecret; its text changed\n  Containerfile\t4\tits text changed\n"), "{out}");
    assert_eq!(
        err,
        "FAIL: Containerfile: a changed step needs a secret, so Containerfile can only be checked on the builder; verify it there before it merges\nroot check: 0123456789ab FAILED\n"
    );
}

#[test]
fn nvidia_steps_run_over_this_commits_userland() {
    let t = setup("rc-nvidia", true);
    changed(&t, &[("Containerfile.nvidia", "FROM ghcr.io/x/pulsar:latest\nRUN echo old nv\n", "FROM ghcr.io/x/pulsar:latest\nRUN echo nv\n")]);
    let (rc, out, err) = run(&t, &[], &[]);
    assert_eq!(rc, 0, "{out}{err}");
    assert!(out.contains(
        "  Containerfile.nvidia\t2\tits text changed\n  with this commit's userland over it, as the image it is built FROM\nrunning Containerfile.nvidia: 2 in ghcr.io/arclight-digital/pulsar-nvidia@sha256:aaaabbbbcccc\n  Containerfile.nvidia: passed\ntests that need"
    ), "{out}");
    let clone = clone_dir(&t);
    let work = clone.trim_end_matches("/pulsar");
    let pc = t.read("podman-calls");
    assert!(pc.contains(&format!(" -v {work}/userland:/run/pulsar-userland:ro ghcr.io/arclight-digital/pulsar-nvidia@{DIGEST} bash -c set -e\necho \"run-step: prep\" >&2; /bin/sh -c 'cp -a /run/pulsar-userland/. /'\n")), "{pc}");
    // the userland stage is built once, for the step and the tests both
    assert_eq!(pc.matches("podman build -q --target userland -t localhost/root-check-userland:").count(), 1, "{pc}");
}

#[test]
fn the_nvidia_signing_step_goes_to_signer_check() {
    let t = setup("rc-signer", false);
    changed(
        &t,
        &[(
            "Containerfile.nvidia",
            "FROM x\nRUN echo old pre\nRUN --mount=type=secret,id=signer_token,target=/run/secrets/signer_token old sign\n",
            "FROM x\nRUN echo pre\nRUN --mount=type=secret,id=signer_token,target=/run/secrets/signer_token sign\n",
        )],
    );
    let (rc, out, err) = run(&t, &[], &[]);
    assert_eq!(rc, 1, "{out}{err}");
    assert!(out.ends_with(
        "  Containerfile.nvidia\t2\tits text changed\n  Containerfile.nvidia\t3\tsecret; its text changed\nrunning Containerfile.nvidia: the signing step (3) and phase 5, against a test signer\n"
    ), "{out}");
    assert_eq!(
        err,
        "signer-check: no signd source under /infra/services/halo/signd; pass the infra checkout with --infra\nFAIL: Containerfile.nvidia: the signing step did not pass against the test signer (above)\nroot check: 0123456789ab FAILED\n"
    );
}

#[test]
fn boot_time_changes_are_assembled_and_booted() {
    let t = setup("rc-l3", false);
    t.write(
        "commit/Containerfile",
        "ARG FEDORA_VERSION=45\nFROM quay.io/x/base:45 AS base\nRUN echo hi\n# pulsar: the base ends here.\nFROM ${BASE}\nRUN echo lower\n",
    );
    t.write("boot-paths", "Containerfile\nsystem_files/usr/lib/systemd/system/x.service\n");
    let (rc, out, err) = run(&t, &[], &[]);
    assert_eq!(rc, 1, "{out}{err}");
    assert!(out.ends_with(
        "build steps this commit changed, run in the published image\n\
         boot-time files changed; assembling on the published base and booting it:\n\
         \x20 Containerfile\n\
         \x20 system_files/usr/lib/systemd/system/x.service\n\
         \x20 ==> assembling abc1234 on ghcr.io/arclight-digital/pulsar@sha256:aaaabbbbcccc (built from fedcba987654), 0 published files removed; changed base steps first: none\n\
         \x20 ==> assembly FAILED\n"
    ), "{out}");
    assert!(err.ends_with(
        "==> assembly FAILED\nFAIL: the assembled image did not build or did not boot clean (above)\nroot check: 0123456789ab FAILED\n"
    ), "{err}");
    let calls = t.read("git-calls");
    assert!(calls.contains(&format!(" diff --name-only {BASE} HEAD -- Containerfile system_files/etc system_files/usr/lib/systemd system_files/usr/lib/greenboot system_files/usr/lib/udev system_files/usr/lib/tmpfiles.d system_files/usr/lib/sysctl.d system_files/usr/lib/modules-load.d system_files/usr/lib/dracut system_files/usr/lib/bootc system_files/usr/lib/modprobe.d system_files/usr/lib/kernel tests/boot-probes scripts/boot-check scripts/assemble scripts/pulsar-gate scripts/launch rust/pulsar-gate rust/pulsar-launch build/pulsar-build rust/gamemode-group rust/steam-grants rust/flatpak-defaults rust/pulsar-esp-fallback rust/pulsar-greenboot\n")), "{calls}");
}

// ---------------------------------------------------------------------------
// The tests that need this commit's Rust programs (REAL_TESTS): alone, gtk
// and cli lines, several programs to a file, and how each is judged.

/// An executable file, its folders made.
fn exe(t: &T, rel: &str, body: &[u8]) {
    use std::os::unix::fs::PermissionsExt;
    let p = t.p(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(&p, body).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

const ELF: &[u8] = b"\x7fELF\x02\x01\x01\x00rest of a binary";

/// A userland commit whose userland holds every program REAL_TESTS names
/// (the front an ELF), and the test files named.
fn real(name: &str, files: &[&str]) -> T {
    let t = setup(name, true);
    t.link("diff");
    let _ = std::fs::remove_file(t.p("commit/tests/agent-gate.bats"));
    for f in files {
        t.write(&format!("commit/tests/{f}"), "#!/usr/bin/env bats\n");
    }
    for p in [
        "pulsar-agent-gate",
        "rpm-sbom",
        "pulsar-screen",
        "pulsar-install-disk",
        "pulsar-theme",
        "pulsar-welcome",
        "pulsar_whats_new",
        "pulsar-menu",
        "pulsar-agents",
        "pulsar-installer",
    ] {
        exe(&t, &format!("userland-tree/usr/libexec/pulsar/{p}"), ELF);
    }
    exe(&t, "userland-tree/usr/bin/pulsar", ELF);
    t
}

/// One bats run's TAP and status, for <file> through the front (front) or
/// not (plain).
fn tap(t: &T, file: &str, run: &str, text: &str, rc: i32) {
    t.write(&format!("tap/{file}.{run}"), text);
    t.write(&format!("tap/{file}.{run}.rc"), &rc.to_string());
}

/// The podman runs of bats, each as the stand-in wrote it down.
fn bats_runs(t: &T) -> Vec<String> {
    let pc = t.read("podman-calls");
    let mut runs = Vec::new();
    let mut cur: Option<String> = None;
    for l in pc.split_inclusive('\n') {
        if l.starts_with("podman ") {
            if let Some(c) = cur.take() {
                runs.push(c);
            }
            if l.starts_with("podman run --rm --init ") {
                cur = Some(String::new());
            }
        }
        if let Some(c) = cur.as_mut() {
            c.push_str(l);
        }
    }
    runs.extend(cur);
    runs
}

/// What every bats run starts with, and the check's folder.
fn runs_prefix(t: &T) -> (String, String) {
    let clone = clone_dir(t);
    let work = clone.trim_end_matches("/pulsar").to_string();
    let home = t.s("home");
    (
        format!(
            "podman run --rm --init --network none --ulimit core=0 --security-opt label=disable --tmpfs /tmp:mode=1777 --user 65534:65534 -e HOME=/tmp -e TMPDIR=/var/tmp -e LANG=C.UTF-8 -e SHELL=/bin/bash -v {clone}:/r:ro -v {home}/.cache/pulsar-bats/usr:/b:ro"
        ),
        work,
    )
}

#[test]
fn a_gtk_line_runs_under_the_headless_display_with_each_of_its_programs() {
    let t = real("rc-gtk", &["welcome.bats"]);
    let (rc, out, err) = run(&t, &[], &[]);
    assert_eq!(rc, 0, "{out}\n{err}");
    assert!(out.contains("tests that need this commit's Rust programs, in the published image\n  tests/welcome.bats: 2/2 passed\nuserland "), "{out}");
    let (pre, work) = runs_prefix(&t);
    let h = pulsar_gate::root_check::REAL_HEADLESS;
    assert_eq!(
        bats_runs(&t),
        vec![format!(
            "{pre} -v {work}/userland/usr/libexec/pulsar/pulsar-theme:/usr/local/libexec/pulsar-theme:ro -v {work}/userland/usr/libexec/pulsar/pulsar-welcome:/usr/local/libexec/pulsar-welcome:ro -v {work}/userland/usr/libexec/pulsar/pulsar_whats_new:/usr/local/libexec/pulsar_whats_new:ro -e PULSAR_THEME=/usr/local/libexec/pulsar-theme -e PULSAR_WELCOME=/usr/local/libexec/pulsar-welcome -e PULSAR_WHATS_NEW=/usr/local/libexec/pulsar_whats_new -w /tmp ghcr.io/arclight-digital/pulsar@{DIGEST} bash -c {h} real-headless /b/bin/bats --filter-tags !node -f . /r/tests/welcome.bats\n"
        )]
    );
    assert!(h.starts_with("rt=/tmp/real-headless\nmkdir -m 700 \"${rt}\" || exit 125\n") && h.ends_with(" NO_AT_BRIDGE=1 \"$@\""), "{h}");
}

#[test]
fn the_menu_the_agents_app_and_the_installer_run_on_the_headless_display() {
    let t = real("rc-apps", &["desktop-commands.bats", "agents-app.bats", "installer-app.bats"]);
    let (rc, out, err) = run(&t, &[], &[]);
    assert_eq!(rc, 0, "{out}\n{err}");
    assert!(out.contains(
        "tests that need this commit's Rust programs, in the published image\n\
         \x20 tests/desktop-commands.bats: 2/2 passed\n\
         \x20 tests/agents-app.bats: 2/2 passed\n\
         \x20 tests/installer-app.bats: 2/2 passed\nuserland "
    ), "{out}");
    let (pre, work) = runs_prefix(&t);
    let h = pulsar_gate::root_check::REAL_HEADLESS;
    let ul = format!("{work}/userland/usr/libexec/pulsar");
    let img = format!("-w /tmp ghcr.io/arclight-digital/pulsar@{DIGEST}");
    // desktop-commands.bats once, with the screen reader, the menu and the
    // CLI it runs; then the two apps, each its own gtk line
    assert_eq!(
        bats_runs(&t),
        [
            format!("{pre} -v {ul}/pulsar-screen:/usr/local/libexec/pulsar-screen:ro -v {ul}/pulsar-menu:/usr/local/libexec/pulsar-menu:ro -v {work}/userland/usr/bin/pulsar:/usr/local/libexec/pulsar:ro -e PULSAR_SCREEN=/usr/local/libexec/pulsar-screen -e PULSAR_MENU=/usr/local/libexec/pulsar-menu -e PULSAR_CLI=/usr/local/libexec/pulsar {img} bash -c {h} real-headless /b/bin/bats --filter-tags !node -f . /r/tests/desktop-commands.bats\n"),
            format!("{pre} -v {ul}/pulsar-agents:/usr/local/libexec/pulsar-agents:ro -e PULSAR_AGENTS=/usr/local/libexec/pulsar-agents {img} bash -c {h} real-headless /b/bin/bats --filter-tags !node -f . /r/tests/agents-app.bats\n"),
            format!("{pre} -v {ul}/pulsar-installer:/usr/local/libexec/pulsar-installer:ro -e PULSAR_INSTALLER=/usr/local/libexec/pulsar-installer {img} bash -c {h} real-headless /b/bin/bats --filter-tags !node -f . /r/tests/installer-app.bats\n"),
        ]
    );
}

#[test]
fn every_file_that_runs_the_cli_is_given_it_on_every_line() {
    // their setups fail without PULSAR_CLI: there is no bash CLI to fall
    // back on any more
    let rows: Vec<&str> = pulsar_gate::root_check::REAL_TESTS.split('\n').collect();
    for f in [
        "tests/pulsar.bats",
        "tests/theme.bats",
        "tests/desktop-commands.bats",
        "tests/gg.bats",
        "tests/scheduler-default.bats",
        "rust/pulsar-tests/tests/pulsar.rs",
        "rust/pulsar-tests/tests/theme.rs",
        "rust/pulsar-tests/tests/desktop-commands.rs",
        "rust/pulsar-tests/tests/gg.rs",
        "rust/pulsar-tests/tests/scheduler-default.rs",
    ] {
        let lines: Vec<&&str> = rows.iter().filter(|r| r.starts_with(&format!("{f} "))).collect();
        assert!(!lines.is_empty(), "{f}");
        for l in lines {
            let w: Vec<&str> = l.split(' ').collect();
            let vars: Vec<&str> = w[1].split(',').collect();
            let paths: Vec<&str> = w[2].split(',').collect();
            let i = vars.iter().position(|v| *v == "PULSAR_CLI").unwrap_or_else(|| panic!("{l}"));
            assert_eq!(paths[i], "usr/bin/pulsar", "{l}");
        }
    }
    // and no line is the bash era's comparison of the front with the bash
    assert!(rows.iter().all(|r| ["alone", "gtk", "cli"].contains(&r.split(' ').nth(3).unwrap_or(""))), "{rows:?}");
}

/// A commit whose Containerfile has the test-tools stage, its tree holding
/// rust/theme-gate's three tools, and theme.bats.
fn real_tools(name: &str) -> T {
    let t = real(name, &["theme.bats"]);
    t.write(
        "commit/Containerfile",
        "ARG FEDORA_VERSION=45\nFROM scratch AS userland\nCOPY a /a\nFROM scratch AS test-tools\nCOPY b /b\nFROM quay.io/x/base:45\nRUN echo hi\n",
    );
    for p in ["stock-states", "sheet-filter-check", "gtk-css-parse"] {
        exe(&t, &format!("test-tools-tree/usr/libexec/pulsar-test/{p}"), ELF);
    }
    t
}

#[test]
fn theme_bats_gets_the_test_tools_from_a_tree_of_their_own() {
    let t = real_tools("rc-tools");
    let (rc, out, err) = run(&t, &[], &[]);
    assert_eq!(rc, 0, "{out}\n{err}");
    let (pre, work) = runs_prefix(&t);
    // the stage built and copied out on its own, not over the userland
    // tree the other images' steps get
    let calls = t.read("podman-calls");
    assert!(calls.contains("podman build -q --target test-tools -t localhost/root-check-test-tools:"), "{calls}");
    assert!(calls.contains(&format!("podman cp cid1:/. {work}/test-tools/\n")), "{calls}");
    assert!(!calls.contains(&format!("{work}/userland/usr/libexec/pulsar-test")), "{calls}");
    let h = pulsar_gate::root_check::REAL_HEADLESS;
    let ul = format!("{work}/userland/usr/libexec/pulsar");
    let tt = format!("{work}/test-tools/usr/libexec/pulsar-test");
    let runs = bats_runs(&t);
    assert_eq!(
        runs[0],
        format!(
            "{pre} -v {ul}/pulsar-theme:/usr/local/libexec/pulsar-theme:ro -v {work}/userland/usr/bin/pulsar:/usr/local/libexec/pulsar:ro -v {tt}/stock-states:/usr/local/libexec/stock-states:ro -v {tt}/sheet-filter-check:/usr/local/libexec/sheet-filter-check:ro -v {tt}/gtk-css-parse:/usr/local/libexec/gtk-css-parse:ro -e PULSAR_THEME=/usr/local/libexec/pulsar-theme -e PULSAR_CLI=/usr/local/libexec/pulsar -e PULSAR_STOCK_STATES=/usr/local/libexec/stock-states -e PULSAR_SHEET_FILTER_CHECK=/usr/local/libexec/sheet-filter-check -e PULSAR_GTK_CSS_PARSE=/usr/local/libexec/gtk-css-parse -w /tmp ghcr.io/arclight-digital/pulsar@{DIGEST} bash -c {h} real-headless /b/bin/bats --filter-tags !node -f . /r/tests/theme.bats\n"
        )
    );
}

#[test]
fn a_test_tool_the_stage_lacks_fails_theme_bats() {
    let t = real_tools("rc-notool");
    std::fs::remove_file(t.p("test-tools-tree/usr/libexec/pulsar-test/sheet-filter-check")).unwrap();
    let (rc, _, err) = run(&t, &[], &[]);
    assert_eq!(rc, 1, "{err}");
    assert_eq!(
        err,
        "FAIL: tests/theme.bats: this commit's test-tools stage has no /usr/libexec/pulsar-test/sheet-filter-check\nroot check: 0123456789ab FAILED\n"
    );
    assert!(bats_runs(&t).is_empty());
}

#[test]
fn a_userland_without_the_agents_app_fails_its_file() {
    let t = real("rc-noagents", &["agents-app.bats"]);
    std::fs::remove_file(t.p("userland-tree/usr/libexec/pulsar/pulsar-agents")).unwrap();
    let (rc, _, err) = run(&t, &[], &[]);
    assert_eq!(rc, 1, "{err}");
    assert_eq!(err, "FAIL: tests/agents-app.bats: this commit's userland has no /usr/libexec/pulsar/pulsar-agents\nroot check: 0123456789ab FAILED\n");
    assert!(bats_runs(&t).is_empty());
}

#[test]
fn a_failing_file_of_several_programs_names_the_first_and_the_others() {
    let t = real("rc-gtkfail", &["welcome.bats"]);
    tap(&t, "welcome.bats", "plain", "1..2\nok 1 one\nnot ok 2 two\n# (in test file)\n", 1);
    let (rc, out, err) = run(&t, &[], &[]);
    assert_eq!(rc, 1, "{out}\n{err}");
    assert!(out.ends_with("tests that need this commit's Rust programs, in the published image\n"), "{out}");
    assert_eq!(
        err,
        "1..2\nok 1 one\nnot ok 2 two\n# (in test file)\nFAIL: tests/welcome.bats against this commit's pulsar-theme and the others (rc 1, 1/2 ok, skips fail)\nroot check: 0123456789ab FAILED\n"
    );
}

#[test]
fn a_skip_in_an_alone_line_fails_it() {
    let t = real("rc-skip", &["agent-gate.bats"]);
    tap(&t, "agent-gate.bats", "plain", "1..2\nok 1 one\nok 2 two # skip no socket\n", 0);
    let (rc, _, err) = run(&t, &[], &[]);
    assert_eq!(rc, 1, "{err}");
    assert!(err.ends_with("FAIL: tests/agent-gate.bats against this commit's pulsar-agent-gate (rc 0, 2/2 ok, skips fail)\nroot check: 0123456789ab FAILED\n"), "{err}");
}

#[test]
fn a_program_this_commits_userland_lacks_fails_the_file() {
    let t = real("rc-noprog", &["welcome.bats"]);
    std::fs::remove_file(t.p("userland-tree/usr/libexec/pulsar/pulsar_whats_new")).unwrap();
    let (rc, _, err) = run(&t, &[], &[]);
    assert_eq!(rc, 1, "{err}");
    assert_eq!(err, "FAIL: tests/welcome.bats: this commit's userland has no /usr/libexec/pulsar/pulsar_whats_new\nroot check: 0123456789ab FAILED\n");
    assert!(bats_runs(&t).is_empty());
}

const NEEDS: &str = " # skip needs the front: PULSAR_CLI=<the built pulsar>";

#[test]
fn a_cli_line_runs_the_cli_once_and_lists_the_published_images_own_failures() {
    use pulsar_gate::root_check::CLI_KNOWN_FAILS;
    let t = real("rc-cli", &["pulsar.bats"]);
    let (k0, k2) = (CLI_KNOWN_FAILS[0], CLI_KNOWN_FAILS[2]);
    let s1 = pulsar_gate::root_check::CLI_KNOWN_SKIPS[1];
    tap(&t, "pulsar.bats", "front", &format!("1..5\nok 1 a\nnot ok 2 {k0}\n# (in test file)\nnot ok 3 {k2}\nok 4 b\nok 5 {s1} # skip shellcheck not installed\n"), 1);
    let (rc, out, err) = run(&t, &[], &[]);
    assert_eq!(rc, 0, "{out}\n{err}");
    assert!(out.contains(&format!(
        "tests that need this commit's Rust programs, in the published image\n  tests/pulsar.bats: 5 cases: 2 ok, 2 failed and 1 skipped (the published image's)\n    {k0}\n    {k2}\n    {s1}  (skipped)\nuserland "
    )), "{out}");
    let (pre, work) = runs_prefix(&t);
    let h = pulsar_gate::root_check::REAL_HEADLESS;
    assert_eq!(
        bats_runs(&t),
        vec![format!(
            "{pre} -v {work}/userland/usr/bin/pulsar:/usr/local/libexec/pulsar:ro -e PULSAR_CLI=/usr/local/libexec/pulsar -w /tmp ghcr.io/arclight-digital/pulsar@{DIGEST} bash -c {h} real-headless /b/bin/bats --filter-tags !node -f . /r/tests/pulsar.bats\n"
        )]
    );
}

#[test]
fn a_cli_line_fails_on_any_other_failure_and_on_any_skip() {
    let t = real("rc-cli-fail", &["pulsar.bats"]);
    tap(&t, "pulsar.bats", "front", &format!("1..4\nok 1 a\nnot ok 2 b\nok 3 c # skip no tmux\nok 4 d{NEEDS}\n"), 1);
    let (rc, out, err) = run(&t, &[], &[]);
    assert_eq!(rc, 1, "{out}\n{err}");
    assert!(
        err.ends_with("  failed:  b\n  skipped: c\n  skipped: d\nFAIL: tests/pulsar.bats against this commit's pulsar: 1 failed; 2 skipped\nroot check: 0123456789ab FAILED\n"),
        "{err}"
    );
    // a skip alone fails it too
    let t = real("rc-cli-skip", &["pulsar.bats"]);
    tap(&t, "pulsar.bats", "front", "1..2\nok 1 a\nok 2 b # skip as root\n", 0);
    let (rc, _, err) = run(&t, &[], &[]);
    assert_eq!(rc, 1, "{err}");
    assert!(err.ends_with("  skipped: b\nFAIL: tests/pulsar.bats against this commit's pulsar: 1 skipped\nroot check: 0123456789ab FAILED\n"), "{err}");
}

#[test]
fn a_cli_line_cut_short_or_crashing_fails() {
    let t = real("rc-cli-cut", &["pulsar.bats"]);
    tap(&t, "pulsar.bats", "front", "1..3\nok 1 a\n# bash: line 1:  4242 Segmentation fault      (core dumped) pulsar x\n", 124);
    let (rc, _, err) = run(&t, &[], &[]);
    assert_eq!(rc, 1, "{err}");
    assert_eq!(
        err,
        "1..3\nok 1 a\n# bash: line 1:  4242 Segmentation fault      (core dumped) pulsar x\n\
         # bash: line 1:  4242 Segmentation fault      (core dumped) pulsar x\n\
         FAIL: tests/pulsar.bats against this commit's pulsar: the run was cut short (rc 124, 1/3 cases); something crashed\n\
         root check: 0123456789ab FAILED\n"
    );
}

#[test]
fn a_skip_for_want_of_the_cli_is_its_own_result() {
    use pulsar_gate::root_check::tap_cases;
    assert_eq!(
        tap_cases(&format!("1..4\nok 1 a{NEEDS}\nok 2 b # skip no tmux\nok 3 c # skip as root: needs the front's tmux\nnot ok 4 d{NEEDS}\n")),
        "1 a\tfront\n2 b\tskip\n3 c\tfront\n4 d # skip needs the front: PULSAR_CLI=<the built pulsar>\tfail"
    );
}

#[test]
fn cli_judgement_knows_the_images_failures_by_their_exact_names_only() {
    use pulsar_gate::root_check::{cli_judgement, CliJudgement, CLI_KNOWN_FAILS, CLI_KNOWN_SKIPS};
    let k = CLI_KNOWN_FAILS[2];
    let s = CLI_KNOWN_SKIPS[0];
    let j = cli_judgement(&format!(
        "1 a\tok\n2 {k}\tfail\n3 {k} again\tfail\n4 x {k}\tfail\n5 b\tskip\n6 c\tfront\n7 d\tok\n12 {}\tok\n13 {s}\tskip\n14 {s}!\tskip\n15 {k}\tskip\n16 {s}\tfail",
        CLI_KNOWN_FAILS[1]
    ));
    assert_eq!(
        j,
        CliJudgement {
            ok: 3,
            known: vec![k.to_string()],
            known_skips: vec![s.to_string()],
            failed: vec![format!("{k} again"), format!("x {k}"), s.to_string()],
            skipped: vec!["b".into(), "c".into(), format!("{s}!"), k.to_string()],
        }
    );
    assert_eq!(cli_judgement(""), CliJudgement::default());
    // the list is the three the published image fails, no more
    assert_eq!(CLI_KNOWN_FAILS.len(), 3);
    assert!(!CLI_KNOWN_FAILS.iter().any(|k| k.starts_with("agent attach")));
    assert_eq!(CLI_KNOWN_SKIPS.len(), 3);
}

#[test]
fn a_cli_line_needs_the_rust_cli() {
    let t = real("rc-noelf", &["pulsar.bats"]);
    exe(&t, "userland-tree/usr/bin/pulsar", b"#!/bin/bash\n");
    let (rc, _, err) = run(&t, &[], &[]);
    assert_eq!(rc, 1, "{err}");
    assert_eq!(err, "FAIL: tests/pulsar.bats: this commit's /usr/bin/pulsar is not the Rust CLI (no ELF header)\nroot check: 0123456789ab FAILED\n");
    assert!(bats_runs(&t).is_empty());
}

// ---------------------------------------------------------------------------
// The commit's own gate tools, where it has them: what root-check hands
// them, from changed-steps' answer.

const RECORD: &str = "#!/bin/sh\nn=${0##*/}\nprintf '%s' \"$n\" >> \"$T/tool-calls\"\nfor a; do printf ' [%s]' \"$a\" >> \"$T/tool-calls\"; done\necho >> \"$T/tool-calls\"\n";

/// changed-steps answering `steps`, and run-step and signer-check that
/// write down their arguments, in the commit's scripts/
fn own_tools(t: &T, steps: &str) {
    t.write("steps", steps);
    exe(t, "commit/scripts/changed-steps", b"#!/bin/sh\ncat \"$T/steps\"\n");
    exe(t, "commit/scripts/run-step", RECORD.as_bytes());
    exe(t, "commit/scripts/signer-check", RECORD.as_bytes());
}

#[test]
fn a_row_with_no_line_is_dropped_at_the_end_as_bash_drops_it() {
    let t = setup("rc-emptyline", false);
    own_tools(&t, "Containerfile\t3\tits text changed\nContainerfile\t\tsomething\n");
    let (rc, out, err) = run(&t, &[], &[]);
    assert_eq!(rc, 0, "{out}\n{err}");
    assert!(out.contains("running Containerfile: 3 in ghcr.io/arclight-digital/pulsar@sha256:aaaabbbbcccc\n"), "{out}");
    let clone = clone_dir(&t);
    assert_eq!(t.read("tool-calls"), format!("run-step [--repo] [{clone}] [--image] [ghcr.io/arclight-digital/pulsar@{DIGEST}] [Containerfile] [3]\n"));
}

#[test]
fn a_row_with_no_line_before_another_stays_as_bash_keeps_it() {
    let t = setup("rc-emptyfirst", false);
    own_tools(&t, "Containerfile\t\tsomething\nContainerfile\t3\tits text changed\n");
    let (rc, out, err) = run(&t, &[], &[]);
    assert_eq!(rc, 0, "{out}\n{err}");
    assert!(out.contains("running Containerfile:  3 in ghcr.io/arclight-digital/pulsar@sha256:aaaabbbbcccc\n"), "{out}");
    let clone = clone_dir(&t);
    assert_eq!(t.read("tool-calls"), format!("run-step [--repo] [{clone}] [--image] [ghcr.io/arclight-digital/pulsar@{DIGEST}] [Containerfile] [3] [--after] []\n"));
}

#[test]
fn the_signing_step_gets_the_changed_steps_above_it_and_the_rest_run_after() {
    let t = setup("rc-signafter", false);
    t.write(
        "commit/Containerfile.nvidia",
        "FROM x\nRUN echo pre\nRUN --mount=type=secret,id=signer_token,target=/run/secrets/signer_token sign\nRUN echo between\nRUN echo post\n",
    );
    own_tools(&t, "Containerfile.nvidia\t2\tits text changed\nContainerfile.nvidia\t3\tsecret; its text changed\nContainerfile.nvidia\t5\tits text changed\n");
    let (rc, out, err) = run(&t, &[], &[]);
    assert_eq!(rc, 0, "{out}\n{err}");
    assert!(out.contains(
        "running Containerfile.nvidia: the signing step (3) and phase 5, against a test signer\nrunning Containerfile.nvidia: 2 5 in ghcr.io/arclight-digital/pulsar-nvidia@sha256:aaaabbbbcccc\n  Containerfile.nvidia: passed\n"
    ), "{out}");
    let clone = clone_dir(&t);
    assert_eq!(
        t.read("tool-calls"),
        format!(
            "signer-check [--repo] [{clone}] [--infra] [/infra] [--after] [2]\n\
             run-step [--repo] [{clone}] [--image] [ghcr.io/arclight-digital/pulsar-nvidia@{DIGEST}] [Containerfile.nvidia] [5] [--after] [2]\n"
        )
    );
}

// ---------------------------------------------------------------------------
// Rust rows: rust/pulsar-tests's programs in bats' place, built once by the
// commit's scripts/rust-tests, judged from libtest's output.

/// A userland commit whose userland holds every program REAL_TESTS names
/// (the front an ELF), the Rust test files named, and its scripts/rust-tests
/// (a stand-in that names $T/rt, the build, its programs in it).
fn real_rust(name: &str, files: &[&str]) -> T {
    let t = real(name, &[]);
    for p in ["usr/bin/gg", "usr/bin/ggm", "usr/lib/greenboot/check/required.d/10-graphical-target", "usr/lib/greenboot/check/wanted.d/30-network", "usr/lib/greenboot/check/wanted.d/20-scx-scheduler"] {
        exe(&t, &format!("userland-tree/{p}"), ELF);
    }
    for f in files {
        t.write(&format!("commit/rust/pulsar-tests/tests/{f}.rs"), "// a test\n");
        exe(&t, &format!("rt/{f}"), b"#!/bin/sh\n");
    }
    t.write("rt/.complete", "");
    exe(&t, "commit/scripts/rust-tests", b"#!/bin/sh\necho \"rust-tests $*\" >> \"$T/rt-calls\"\n[ -z \"${RT_FAIL:-}\" ] || { echo 'rust-tests: no toolchain' >&2; exit 2; }\necho \"${T%/}/rt\"\n");
    t
}

/// The podman runs of a Rust test program, each as the stand-in wrote it.
fn rust_runs(t: &T) -> Vec<String> {
    bats_runs(t).into_iter().filter(|r| r.contains(" /t/")).collect()
}

fn rust_out(t: &T, prog: &str, text: &str, rc: i32) {
    t.write(&format!("rt-out/{prog}"), text);
    t.write(&format!("rt-out/{prog}.rc"), &rc.to_string());
}

const RUST_OK3: &str = "\nrunning 3 tests\ntest a ... ok\ntest m::b ... ok\ntest c ... ok\n\nsuccesses:\n\n---- a stdout ----\nsome output\n\ntest result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.01s\n";

#[test]
fn a_rust_row_runs_its_program_in_bats_place_built_once() {
    let t = real_rust("rc-rust", &["agent-gate", "welcome"]);
    let (rc, out, err) = run(&t, &[], &[]);
    assert_eq!(rc, 0, "{out}\n{err}");
    let rt = t.s("rt");
    assert!(out.contains(&format!(
        "tests that need this commit's Rust programs, in the published image\n  the Rust tests: {rt}\n  rust/pulsar-tests/tests/agent-gate.rs: 2/2 passed\n  rust/pulsar-tests/tests/welcome.rs: 2/2 passed\nuserland "
    )), "{out}");
    // built once, by the commit's own entry
    assert_eq!(t.read("rt-calls"), "rust-tests \n");
    let (pre, work) = runs_prefix(&t);
    let pre = pre.replace(&format!(" -v {}/.cache/pulsar-bats/usr:/b:ro", t.s("home")), "");
    let ul = format!("{work}/userland/usr/libexec/pulsar");
    let h = pulsar_gate::root_check::REAL_HEADLESS;
    let img = format!("-w /tmp ghcr.io/arclight-digital/pulsar@{DIGEST}");
    let args = "--show-output --test-threads=4 --skip node::";
    // the gate the cases run is the program running root-check
    let gate = pulsar_gate_bin();
    assert_eq!(
        rust_runs(&t),
        [
            format!("{pre} -v {rt}:/t:ro -e PULSAR_TESTS_REPO=/r -v {gate}:/usr/local/libexec/pulsar-gate:ro -e PULSAR_GATE_BIN=/usr/local/libexec/pulsar-gate -v {ul}/pulsar-agent-gate:/usr/local/libexec/pulsar-agent-gate:ro -e PULSAR_AGENT_GATE=/usr/local/libexec/pulsar-agent-gate {img} /t/agent-gate {args}\n"),
            format!("{pre} -v {rt}:/t:ro -e PULSAR_TESTS_REPO=/r -v {gate}:/usr/local/libexec/pulsar-gate:ro -e PULSAR_GATE_BIN=/usr/local/libexec/pulsar-gate -v {ul}/pulsar-theme:/usr/local/libexec/pulsar-theme:ro -v {ul}/pulsar-welcome:/usr/local/libexec/pulsar-welcome:ro -v {ul}/pulsar_whats_new:/usr/local/libexec/pulsar_whats_new:ro -e PULSAR_THEME=/usr/local/libexec/pulsar-theme -e PULSAR_WELCOME=/usr/local/libexec/pulsar-welcome -e PULSAR_WHATS_NEW=/usr/local/libexec/pulsar_whats_new {img} bash -c {h} real-headless /t/welcome {args}\n"),
        ]
    );
    // no bats file left: no bats needed
    assert!(!t.read("podman-calls").contains("/b/bin/bats"));
}

#[test]
fn a_rust_rows_filter_picks_its_cases_by_name_and_never_the_node_ones() {
    let t = real_rust("rc-rust-filter", &["gg"]);
    t.write("rt-list/gg", "gg_one: test\nggm_two: test\nsetup_gamescale_x: test\nnode::gg_node: test\nm::gg_three: test\n");
    rust_out(&t, "gg", RUST_OK3, 0);
    let (rc, out, err) = run(&t, &[], &[]);
    assert_eq!(rc, 0, "{out}\n{err}");
    let runs = rust_runs(&t);
    assert_eq!(runs.len(), 2, "{runs:?}");
    assert!(runs[0].ends_with(" /t/gg --list\n"), "{}", runs[0]);
    assert!(runs[1].ends_with(" /t/gg --show-output --test-threads=4 --skip node:: --exact gg_one ggm_two m::gg_three\n"), "{}", runs[1]);
    // a filter that picks nothing fails
    let t = real_rust("rc-rust-none", &["gg"]);
    t.write("rt-list/gg", "setup_gamescale_x: test\nnode::gg_node: test\n");
    let (rc, _, err) = run(&t, &[], &[]);
    assert_eq!(rc, 1);
    assert!(err.contains("FAIL: rust/pulsar-tests/tests/gg.rs: no case matches ^ggm?_\n"), "{err}");
}

#[test]
fn a_skip_in_a_rust_alone_or_gtk_row_fails_it() {
    let t = real_rust("rc-rust-skip", &["agent-gate"]);
    rust_out(&t, "agent-gate", &RUST_OK3.replace("some output\n", "skip: needs the gate\n\npulsar-tests skip a: needs the gate\n"), 0);
    let (rc, out, err) = run(&t, &[], &[]);
    assert_eq!(rc, 1, "{out}\n{err}");
    assert!(err.contains("FAIL: rust/pulsar-tests/tests/agent-gate.rs against this commit's pulsar-agent-gate (1 skipped: a; skips fail)\n"), "{err}");
}

#[test]
fn a_rust_row_fails_on_a_failure_a_short_run_or_a_crash() {
    for (n, text, rc, why) in [
        ("rc-rust-fail", "running 2 tests\ntest a ... ok\ntest b ... FAILED\n\ntest result: FAILED. 1 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out\n", 101, "rc 101; 1 passed, 1 failed, 0 ignored; 1 failed"),
        ("rc-rust-short", "running 3 tests\ntest a ... ok\n", 124, "rc 124; no test result; 1 of 3 cases ran"),
        ("rc-rust-none", "running 0 tests\n\ntest result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out\n", 0, "0 of 0 cases ran"),
        ("rc-rust-crash", "running 1 test\nline 3: 77 Segmentation fault (core dumped) prog\ntest a ... ok\n\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out\n", 0, "something crashed"),
    ] {
        let t = real_rust(n, &["rpm-sbom"]);
        rust_out(&t, "rpm-sbom", text, rc);
        let (rc, out, err) = run(&t, &[], &[]);
        assert_eq!(rc, 1, "{n}: {out}\n{err}");
        assert!(err.contains(&format!("FAIL: rust/pulsar-tests/tests/rpm-sbom.rs against this commit's rpm-sbom ({why}; skips fail)\n")), "{n}: {err}");
    }
}

#[test]
fn a_rust_cli_row_lists_the_published_images_own_cases_and_fails_any_other() {
    let t = real_rust("rc-rust-cli", &["pulsar"]);
    let out_ok = "running 4 tests\ntest a ... ok\ntest agents::setup_recipes_refuse_to_run_as_root ... ok\ntest doctor_gamemode_never_fails_the_exit_code_it_only_warns ... FAILED\ntest doctor_mangohud_never_fails_the_exit_code_it_only_warns ... ok\n\nsuccesses:\n\n---- agents::setup_recipes_refuse_to_run_as_root stdout ----\nskip: running as root\n\npulsar-tests skip agents::setup_recipes_refuse_to_run_as_root: running as root\n\ntest result: FAILED. 3 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out\n";
    rust_out(&t, "pulsar", out_ok, 101);
    let (rc, out, err) = run(&t, &[], &[]);
    assert_eq!(rc, 0, "{out}\n{err}");
    assert!(out.contains("  rust/pulsar-tests/tests/pulsar.rs: 4 cases: 2 ok, 1 failed and 1 skipped (the published image's)\n    doctor_gamemode_never_fails_the_exit_code_it_only_warns\n    setup_recipes_refuse_to_run_as_root  (skipped)\n"), "{out}");
    let runs = rust_runs(&t);
    assert!(runs[0].contains(" bash -c ") && runs[0].ends_with(" real-headless /t/pulsar --show-output --test-threads=4 --skip node::\n"), "{runs:?}");
    // any other failure or skip fails it
    let t = real_rust("rc-rust-cli-bad", &["pulsar"]);
    rust_out(&t, "pulsar", &out_ok.replace("setup_recipes_refuse_to_run_as_root", "agent_add_works").replace("test a ... ok", "test a ... FAILED"), 101);
    let (rc, _, err) = run(&t, &[], &[]);
    assert_eq!(rc, 1);
    assert!(err.contains("  failed:  a\n") && err.contains("  skipped: agent_add_works\n"), "{err}");
    assert!(err.contains("FAIL: rust/pulsar-tests/tests/pulsar.rs against this commit's pulsar: 1 failed; 1 skipped\n"), "{err}");
}

#[test]
fn a_rust_cli_row_needs_the_rust_cli() {
    let t = real_rust("rc-rust-cli-sh", &["pulsar"]);
    exe(&t, "userland-tree/usr/bin/pulsar", b"#!/bin/sh\n");
    let (rc, _, err) = run(&t, &[], &[]);
    assert_eq!(rc, 1);
    assert!(err.contains("FAIL: rust/pulsar-tests/tests/pulsar.rs: this commit's pulsar is not the Rust CLI (no ELF header)\n"), "{err}");
}

#[test]
fn no_rust_tests_build_fails_the_rows() {
    let t = real_rust("rc-rust-nobuild", &["agent-gate"]);
    let (rc, _, err) = run(&t, &[], &[("RT_FAIL", "1")]);
    assert_eq!(rc, 1);
    assert!(err.contains("rust-tests: no toolchain\nFAIL: this commit's Rust tests (rust/pulsar-tests) did not build\n"), "{err}");
    assert!(rust_runs(&t).is_empty());
    // a build without the row's program
    let t = real_rust("rc-rust-noprog", &["agent-gate"]);
    std::fs::remove_file(t.p("rt/agent-gate")).unwrap();
    let (rc, _, err) = run(&t, &[], &[]);
    assert_eq!(rc, 1);
    assert!(err.contains("FAIL: rust/pulsar-tests/tests/agent-gate.rs: this commit's rust-tests build has no agent-gate\n"), "{err}");
}

#[test]
fn libtest_output_is_read_case_by_case() {
    use pulsar_gate::root_check::{libtest, Libtest};
    let l = libtest("\nrunning 3 tests\ntest a ... ok\ntest m::b ... FAILED\ntest c ... ignored\nnoise test x ... ok\n\nsuccesses:\n\n---- a stdout ----\nskip: no\n\npulsar-tests skip a: no tool\npulsar-tests skip a: again\n\ntest result: FAILED. 1 passed; 1 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.01s\n");
    assert_eq!(
        l,
        Libtest {
            running: Some(3),
            summary: Some((1, 1, 1)),
            cases: vec![("a".into(), "ok".into()), ("m::b".into(), "fail".into()), ("c".into(), "ignored".into())],
            skipped: vec!["a".into()],
        }
    );
    assert_eq!(libtest("running 1 test\n").running, Some(1));
}

#[test]
fn the_gates_skip_mark_is_the_tests_own() {
    let lib = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../pulsar-tests/src/lib.rs")).unwrap();
    assert!(lib.contains(&format!("pub const SKIP_MARK: &str = \"{}\";", pulsar_gate::root_check::RUST_SKIP_MARK)), "{lib}");
}

/// every #[test] fn name in rust/pulsar-tests/tests/<file>.rs and its modules
fn rust_case_names(file: &str) -> Vec<String> {
    let dir = std::path::PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../pulsar-tests/tests"));
    let mut texts = vec![std::fs::read_to_string(dir.join(format!("{file}.rs"))).unwrap_or_default()];
    if let Ok(d) = std::fs::read_dir(dir.join(file)) {
        for e in d.flatten() {
            texts.push(std::fs::read_to_string(e.path()).unwrap_or_default());
        }
    }
    let re = regex::Regex::new(r"(?m)^\s*fn ([a-z0-9_]+)\(").unwrap();
    texts.iter().flat_map(|t| re.captures_iter(t).map(|c| c[1].to_string()).collect::<Vec<_>>()).collect()
}

#[test]
fn the_rust_known_lists_name_cases_that_exist() {
    let names = rust_case_names("pulsar");
    for n in pulsar_gate::root_check::RUST_CLI_KNOWN_SKIPS.iter().chain(pulsar_gate::root_check::RUST_CLI_KNOWN_FAILS) {
        assert!(names.iter().any(|x| x == n), "{n}");
    }
}

#[test]
fn every_rust_row_names_a_test_of_the_crate_and_a_bats_rows_programs() {
    // each Rust row's file is one of the crate's, its programs those its
    // bats row named, and its filter picks a case
    let rows: Vec<&str> = pulsar_gate::root_check::REAL_TESTS.split('\n').collect();
    let rust: Vec<&&str> = rows.iter().filter(|r| r.starts_with("rust/")).collect();
    assert_eq!(rust.len(), 12, "{rust:?}");
    for r in rust {
        let w: Vec<&str> = r.split(' ').collect();
        let prog = pulsar_gate::root_check::rust_test(w[0]).unwrap_or_else(|| panic!("{r}"));
        assert!(std::path::Path::new(&format!("{}/../pulsar-tests/tests/{prog}.rs", env!("CARGO_MANIFEST_DIR"))).is_file(), "{r}");
        if w[4] != "." {
            let names = rust_case_names(prog);
            let re = regex::Regex::new(w[4]).unwrap();
            assert!(names.iter().any(|n| re.is_match(n)), "{r}");
        }
    }
}

/// the pulsar-gate binary the tests run (root-check's own program)
fn pulsar_gate_bin() -> String {
    env!("CARGO_BIN_EXE_pulsar-gate").to_string()
}
