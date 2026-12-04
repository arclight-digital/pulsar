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
      *"/b/bin/bats"*)
        # the file's TAP for this run ($T/tap/<file>.front through the
        # CLI's front, .plain otherwise), and its status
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
    assert!(calls.contains(&format!(" diff --name-only {BASE} HEAD -- Containerfile system_files/etc system_files/usr/lib/systemd system_files/usr/lib/greenboot system_files/usr/lib/udev system_files/usr/lib/tmpfiles.d system_files/usr/lib/sysctl.d system_files/usr/lib/modules-load.d system_files/usr/lib/dracut system_files/usr/lib/bootc system_files/usr/lib/modprobe.d system_files/usr/lib/kernel tests/boot-probes scripts/boot-check scripts/assemble scripts/pulsar-gate rust/pulsar-gate build/pulsar-build rust/gamemode-group rust/steam-grants rust/flatpak-defaults rust/pulsar-esp-fallback\n")), "{calls}");
}

// ---------------------------------------------------------------------------
// The tests that need this commit's Rust programs (REAL_TESTS): alone, gtk
// and bash lines, several programs to a file, and how each is judged.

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
         \x20 tests/desktop-commands.bats: 2/2 passed\n\
         \x20 tests/agents-app.bats: 2/2 passed\n\
         \x20 tests/installer-app.bats: 2/2 passed\n\
         \x20 tests/desktop-commands.bats: 2 cases, "
    ), "{out}");
    let (pre, work) = runs_prefix(&t);
    let h = pulsar_gate::root_check::REAL_HEADLESS;
    let ul = format!("{work}/userland/usr/libexec/pulsar");
    let img = format!("-w /tmp ghcr.io/arclight-digital/pulsar@{DIGEST}");
    let runs = bats_runs(&t);
    assert_eq!(runs.len(), 6, "{runs:?}");
    // the screen reader's line, then the three programs', each its own gtk
    // line, the menu's only the cases named menu:
    assert_eq!(
        runs[1..4],
        [
            format!("{pre} -v {ul}/pulsar-menu:/usr/local/libexec/pulsar-menu:ro -e PULSAR_MENU=/usr/local/libexec/pulsar-menu {img} bash -c {h} real-headless /b/bin/bats --filter-tags !node -f ^menu: /r/tests/desktop-commands.bats\n"),
            format!("{pre} -v {ul}/pulsar-agents:/usr/local/libexec/pulsar-agents:ro -e PULSAR_AGENTS=/usr/local/libexec/pulsar-agents {img} bash -c {h} real-headless /b/bin/bats --filter-tags !node -f . /r/tests/agents-app.bats\n"),
            format!("{pre} -v {ul}/pulsar-installer:/usr/local/libexec/pulsar-installer:ro -e PULSAR_INSTALLER=/usr/local/libexec/pulsar-installer {img} bash -c {h} real-headless /b/bin/bats --filter-tags !node -f . /r/tests/installer-app.bats\n"),
        ]
    );
    assert!(runs[0].contains(" -e PULSAR_SCREEN=") && runs[4].ends_with("/r/tests/desktop-commands.bats\n"), "{runs:?}");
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
            "{pre} -v {ul}/pulsar-theme:/usr/local/libexec/pulsar-theme:ro -v {tt}/stock-states:/usr/local/libexec/stock-states:ro -v {tt}/sheet-filter-check:/usr/local/libexec/sheet-filter-check:ro -v {tt}/gtk-css-parse:/usr/local/libexec/gtk-css-parse:ro -e PULSAR_THEME=/usr/local/libexec/pulsar-theme -e PULSAR_STOCK_STATES=/usr/local/libexec/stock-states -e PULSAR_SHEET_FILTER_CHECK=/usr/local/libexec/sheet-filter-check -e PULSAR_GTK_CSS_PARSE=/usr/local/libexec/gtk-css-parse -w /tmp ghcr.io/arclight-digital/pulsar@{DIGEST} bash -c {h} real-headless /b/bin/bats --filter-tags !node -f . /r/tests/theme.bats\n"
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

#[test]
fn a_bash_line_runs_the_bash_and_the_front_and_lists_what_fails_in_both() {
    let t = real("rc-bash", &["pulsar.bats"]);
    let both = "1..4\nok 1 a\nnot ok 2 b\n# (from function `x')\nok 3 c # skip no tmux\nnot ok 4 d # with a reason\n";
    tap(&t, "pulsar.bats", "plain", both, 1);
    tap(&t, "pulsar.bats", "front", both, 1);
    let (rc, out, err) = run(&t, &[], &[]);
    assert_eq!(rc, 0, "{out}\n{err}");
    assert!(out.contains(
        "tests that need this commit's Rust programs, in the published image\n  tests/pulsar.bats: 4 cases, the front's as the bash's: 1 ok, 1 skipped, 0 run by the front alone, 2 failed (the published image's)\n    2 b\n    4 d # with a reason\nuserland "
    ), "{out}");
    let (pre, work) = runs_prefix(&t);
    let h = pulsar_gate::root_check::REAL_HEADLESS;
    let mount = format!("-v {work}/userland/usr/bin/pulsar:/usr/local/libexec/pulsar:ro");
    let tail = format!("-w /tmp ghcr.io/arclight-digital/pulsar@{DIGEST} bash -c {h} real-headless /b/bin/bats -f . /r/tests/pulsar.bats\n");
    assert_eq!(
        bats_runs(&t),
        vec![format!("{pre} {mount} {tail}"), format!("{pre} {mount} -e PULSAR_CLI=/usr/local/libexec/pulsar {tail}")]
    );
}

#[test]
fn a_bash_line_whose_front_differs_fails_with_the_cases_that_differ() {
    let t = real("rc-bashdiff", &["pulsar.bats"]);
    tap(&t, "pulsar.bats", "plain", "1..3\nok 1 a\nok 2 b\nok 3 c # skip\n", 0);
    tap(&t, "pulsar.bats", "front", "1..3\nnot ok 1 a\nok 2 b\nok 3 c\n", 1);
    let (rc, _, err) = run(&t, &[], &[]);
    assert_eq!(rc, 1, "{err}");
    assert_eq!(
        err,
        "  bash:  1 a\tok\n  front: 1 a\tfail\n  bash:  3 c\tskip\n  front: 3 c\tok\nFAIL: tests/pulsar.bats, the bash and this commit's front: the front's results differ from the bash's\nroot check: 0123456789ab FAILED\n"
    );
}

#[test]
fn a_bash_line_cut_short_or_crashing_fails() {
    let t = real("rc-bashcut", &["pulsar.bats"]);
    tap(&t, "pulsar.bats", "plain", "1..3\nok 1 a\nok 2 b\nok 3 c\n", 0);
    tap(&t, "pulsar.bats", "front", "1..3\nok 1 a\n# bash: line 1:  4242 Segmentation fault      (core dumped) pulsar x\n", 124);
    let (rc, _, err) = run(&t, &[], &[]);
    assert_eq!(rc, 1, "{err}");
    assert_eq!(
        err,
        "1..3\nok 1 a\n# bash: line 1:  4242 Segmentation fault      (core dumped) pulsar x\n\
         # bash: line 1:  4242 Segmentation fault      (core dumped) pulsar x\n\
         \x20 bash:  2 b\tok\n  bash:  3 c\tok\n\
         FAIL: tests/pulsar.bats, the bash and this commit's front: the front run was cut short (rc 124, 1/3 cases); something crashed in the front run; the front's results differ from the bash's\n\
         root check: 0123456789ab FAILED\n"
    );
}

const NEEDS: &str = " # skip needs the front: PULSAR_CLI=<the built pulsar>";

#[test]
fn a_skip_for_want_of_the_front_is_its_own_result() {
    use pulsar_gate::root_check::tap_cases;
    assert_eq!(
        tap_cases(&format!("1..4\nok 1 a{NEEDS}\nok 2 b # skip no tmux\nok 3 c # skip as root: needs the front's tmux\nnot ok 4 d{NEEDS}\n")),
        "1 a\tfront\n2 b\tskip\n3 c\tfront\n4 d # skip needs the front: PULSAR_CLI=<the built pulsar>\tfail"
    );
}

#[test]
fn a_case_only_the_front_runs_passes_when_the_front_passes_it_or_skips_it_for_its_own_reason() {
    let t = real("rc-front-only", &["pulsar.bats"]);
    tap(&t, "pulsar.bats", "plain", &format!("1..3\nok 1 a\nok 2 b{NEEDS}\nok 3 c{NEEDS}\n"), 0);
    tap(&t, "pulsar.bats", "front", "1..3\nok 1 a\nok 2 b\nok 3 c # skip as root\n", 0);
    let (rc, out, err) = run(&t, &[], &[]);
    assert_eq!(rc, 0, "{out}\n{err}");
    assert!(out.contains(
        "  tests/pulsar.bats: 3 cases, the front's as the bash's: 2 ok, 1 skipped, 2 run by the front alone, 0 failed (the published image's)\nuserland "
    ), "{out}");
    assert_eq!(err.matches("FAIL").count(), 0, "{err}");
}

#[test]
fn a_case_only_the_front_runs_fails_the_check_when_the_front_skips_it_for_want_of_itself_or_fails_it() {
    let t = real("rc-front-wants", &["pulsar.bats"]);
    tap(&t, "pulsar.bats", "plain", &format!("1..3\nok 1 a\nok 2 b{NEEDS}\nok 3 c{NEEDS}\n"), 0);
    tap(&t, "pulsar.bats", "front", &format!("1..3\nok 1 a\nok 2 b{NEEDS}\nnot ok 3 c\n"), 1);
    let (rc, _, err) = run(&t, &[], &[]);
    assert_eq!(rc, 1, "{err}");
    assert_eq!(
        err,
        "  bash:  2 b\tok\n  bash:  3 c\tok\n  front: 2 b\tfront\n  front: 3 c\tfail\nFAIL: tests/pulsar.bats, the bash and this commit's front: the front's results differ from the bash's\nroot check: 0123456789ab FAILED\n"
    );
}

#[test]
fn the_published_images_own_failure_of_a_front_only_case_is_listed_not_failed() {
    let t = real("rc-front-alone", &["pulsar.bats"]);
    let attach = "agent attach from the Agents app: a view of its own with no tmux keys, menus or status line; unlisted, and ended with its session";
    tap(&t, "pulsar.bats", "plain", &format!("1..3\nok 1 a\nnot ok 2 b\nok 3 {attach}{NEEDS}\n"), 1);
    tap(&t, "pulsar.bats", "front", &format!("1..3\nok 1 a\nnot ok 2 b\nnot ok 3 {attach}\n"), 1);
    let (rc, out, err) = run(&t, &[], &[]);
    assert_eq!(rc, 0, "{out}\n{err}");
    assert!(out.contains(&format!(
        "  tests/pulsar.bats: 3 cases, the front's as the bash's: 1 ok, 0 skipped, 1 run by the front alone, 2 failed (the published image's)\n    2 b\n    3 {attach}  (run by the front alone: no bash run to compare)\nuserland "
    )), "{out}");
    // any other case only the front runs may not fail
    let t = real("rc-front-alone2", &["pulsar.bats"]);
    tap(&t, "pulsar.bats", "plain", &format!("1..1\nok 1 agent attach from the CLI{NEEDS}\n"), 0);
    tap(&t, "pulsar.bats", "front", "1..1\nnot ok 1 agent attach from the CLI\n", 1);
    let (rc, _, err) = run(&t, &[], &[]);
    assert_eq!(rc, 1, "{err}");
    assert!(err.starts_with("  bash:  1 agent attach from the CLI\tok\n  front: 1 agent attach from the CLI\tfail\n"), "{err}");
}

#[test]
fn front_judgement_reads_both_runs_as_the_original_awk_did() {
    use pulsar_gate::root_check::{front_judgement, FrontJudgement, FRONT_ALONE_FAILS};
    let a = format!("9 {FRONT_ALONE_FAILS} x");
    let j = front_judgement(
        &format!("1 a\tok\n2 b\tfront\n3 c\tfront\n4 d\tfront\n5 e\tfail\n{a}\tfront"),
        &format!("1 a\tok\n2 b\tskip\n3 c\tfail\n5 e\tfail\n{a}\tfail"),
    );
    assert_eq!(
        j,
        FrontJudgement {
            // a front-only case the front skipped is its skip; failed, ok
            // (so it differs); missing from the front's run, ok
            want: format!("1 a\tok\n2 b\tskip\n3 c\tok\n4 d\tok\n5 e\tfail\n{a}\tfail"),
            alone: vec!["2 b".into(), "3 c".into(), "4 d".into(), a.clone()],
            failed: vec![
                "3 c  (run by the front alone: no bash run to compare)".into(),
                "5 e".into(),
                format!("{a}  (run by the front alone: no bash run to compare)"),
            ],
        }
    );
    // no cases at all: the here-string's one empty line
    assert_eq!(front_judgement("", "").want, "\t");
}

#[test]
fn a_bash_line_needs_the_rust_front() {
    let t = real("rc-noelf", &["pulsar.bats"]);
    exe(&t, "userland-tree/usr/bin/pulsar", b"#!/bin/bash\n");
    let (rc, _, err) = run(&t, &[], &[]);
    assert_eq!(rc, 1, "{err}");
    assert_eq!(err, "FAIL: tests/pulsar.bats: this commit's /usr/bin/pulsar is not the Rust front (no ELF header)\nroot check: 0123456789ab FAILED\n");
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
