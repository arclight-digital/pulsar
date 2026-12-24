//! pulsar-launch run as the entries run it, on fake checkouts, with a
//! stand-in podman. PATH holds only the stand-ins and links to the few
//! harmless tools they and the program need (sha256sum, mkdir, cp, chmod),
//! never /usr/bin; every child runs with no core dumps.

use std::os::unix::fs::{symlink, PermissionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_pulsar-launch");
const TOOLCHAIN: &str = "example.invalid/toolchain@sha256:1";

extern "C" {
    fn setrlimit(resource: i32, rlim: *const [u64; 2]) -> i32;
}
const RLIMIT_CORE: i32 = 4;

struct Tmp(PathBuf);
impl Drop for Tmp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn tmp(tag: &str) -> Tmp {
    let p = std::env::temp_dir().join(format!("pulsar-launch-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    Tmp(std::fs::canonicalize(&p).unwrap())
}

fn write_exe(p: &Path, text: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// A folder of links to exactly these tools.
fn tools(dir: &Path) -> PathBuf {
    let t = dir.join("tools");
    std::fs::create_dir_all(&t).unwrap();
    for name in ["sha256sum", "mkdir", "cp", "chmod"] {
        let real = ["/usr/bin", "/bin"].iter().map(|d| Path::new(d).join(name)).find(|p| p.exists()).unwrap();
        let _ = symlink(real, t.join(name));
    }
    t
}

fn run(entry: &Path, args: &[&str], path: &str, env: &[(&str, &str)]) -> Output {
    let mut c = Command::new(BIN);
    c.arg(entry).args(args).env_clear().env("PATH", path);
    for (k, v) in env {
        c.env(k, v);
    }
    unsafe {
        c.pre_exec(|| {
            setrlimit(RLIMIT_CORE, &[0, 0]);
            Ok(())
        });
    }
    c.output().unwrap()
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).trim_end().to_string()
}

/// A checkout with the gate's sources, as the gate's build test makes it.
fn gate_checkout(c: &Path) {
    for d in ["scripts", "rust/pulsar-gate/src", "rust/.cargo"] {
        std::fs::create_dir_all(c.join(d)).unwrap();
    }
    std::fs::write(c.join("Containerfile"), format!("FROM {TOOLCHAIN} AS rust\nFROM example.invalid/other AS rust2\n")).unwrap();
    std::fs::write(c.join("rust/Cargo.toml"), "[workspace]\n").unwrap();
    std::fs::write(c.join("rust/Cargo.lock"), "").unwrap();
    std::fs::write(c.join("rust/.cargo/config.toml"), "").unwrap();
    std::fs::write(c.join("rust/pulsar-gate/Cargo.toml"), "[package]\n").unwrap();
    std::fs::write(c.join("rust/pulsar-gate/src/main.rs"), "fn main() {}\n").unwrap();
}

// Port of gate-steps.bats' "pulsar-gate: a build is made with podman when
// its sources have none, found without podman after, and quiet on stdout".
#[test]
fn the_gate_is_built_once_found_without_podman_and_quiet_on_stdout() {
    let t = tmp("gate");
    let real = t.0.join("checkout");
    gate_checkout(&real);
    // the bash entries' checkout is their logical path: a link to it here
    let c = t.0.join("link");
    symlink(&real, &c).unwrap();
    let log = t.0.join("podman.log");
    let bin = t.0.join("bin");
    write_exe(
        &bin.join("podman"),
        r#"#!/bin/sh
echo "podman $*" >> "$PODMAN_LOG"
for a; do case "$a" in CARGO_TARGET_DIR=*) d=${a#*=} ;; esac; done
mkdir -p "$d/release"
printf '#!/bin/sh\necho "ran $*"; echo "in $PULSAR_GATE_REPO"\n' > "$d/release/pulsar-gate"
chmod +x "$d/release/pulsar-gate"
echo "cargo's own words"
"#,
    );
    let nopodman = t.0.join("nopodman");
    write_exe(&nopodman.join("podman"), "#!/bin/sh\necho \"podman: not here\" >&2\nexit 125\n");
    let tl = tools(&t.0);
    let with = format!("{}:{}", bin.display(), tl.display());
    let without = format!("{}:{}", nopodman.display(), tl.display());
    let logs = log.to_str().unwrap();
    let entry = c.join("scripts/pulsar-gate");

    let o = run(&entry, &["run-step", "--help"], &with, &[("PODMAN_LOG", logs)]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o.stderr));
    assert_eq!(text(&o.stdout), format!("ran run-step --help\nin {}", real.display()));
    assert!(text(&o.stderr).contains("cargo's own words"));
    let r = real.display();
    assert_eq!(
        std::fs::read_to_string(&log).unwrap(),
        format!(
            "podman run --rm --network none --ulimit core=0 --security-opt label=disable -v {r}:{r}:ro -v {r}/rust/target:{r}/rust/target -e CARGO_HOME=/tmp/cargo -e CARGO_TARGET_DIR={r}/rust/target/pulsar-gate/build -w {r}/rust {TOOLCHAIN} cargo build --offline --locked --release --quiet -p pulsar-gate\n"
        )
    );

    // found again, with a podman that refuses; check's checkout is logical
    let o = run(&c.join("scripts/check.sh"), &[], &without, &[("PODMAN_LOG", logs)]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o.stderr));
    assert_eq!(text(&o.stdout), format!("ran check\nin {}", c.display()));

    // a change to what it is built from: built again, and the old build gone
    let kept = |p: &Path| -> Vec<String> {
        let mut v: Vec<String> = std::fs::read_dir(p.join("rust/target/pulsar-gate"))
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n != "build")
            .collect();
        v.sort();
        v
    };
    let old = kept(&real);
    assert_eq!(old.len(), 1);
    std::fs::write(real.join("rust/pulsar-gate/src/main.rs"), "fn main() { }\n").unwrap();
    let o = run(&c.join("scripts/changed-steps"), &[], &with, &[("PODMAN_LOG", logs)]);
    assert_eq!(o.status.code(), Some(0));
    assert_eq!(text(&o.stdout).lines().next(), Some("ran changed-steps"));
    assert_eq!(std::fs::read_to_string(&log).unwrap().lines().count(), 2);
    let now = kept(&real);
    assert_eq!(now.len(), 1);
    assert_ne!(now, old);

    // a build failing stops there, with status 2
    write_exe(&bin.join("podman"), "#!/bin/sh\nexit 1\n");
    std::fs::write(real.join("rust/pulsar-gate/src/main.rs"), "fn main() {  }\n").unwrap();
    let o = run(&c.join("scripts/run-step"), &[], &with, &[]);
    assert_eq!(o.status.code(), Some(2));
    assert_eq!(text(&o.stderr), "pulsar-gate: rust/pulsar-gate did not build (above)");
    assert_eq!(text(&o.stdout), "");

    // and with no podman at all, says so
    let o = run(&c.join("scripts/run-step"), &[], tl.to_str().unwrap(), &[]);
    assert_eq!(o.status.code(), Some(2));
    assert!(text(&o.stderr).starts_with("pulsar-gate: no build of rust/pulsar-gate at "), "{}", text(&o.stderr));

    // PULSAR_GATE_BIN: that program, no build
    write_exe(&t.0.join("given"), "#!/bin/sh\necho \"given $* in $PULSAR_GATE_REPO\"\n");
    let given = t.0.join("given");
    let g = [("PULSAR_GATE_BIN", given.to_str().unwrap())];
    let o = run(&entry, &["assemble", "--no-boot"], &without, &g);
    assert_eq!(text(&o.stdout), format!("given assemble --no-boot in {}", real.display()));
}

/// A checkout with something under rust/ and a podman that "builds" the
/// release programs where cargo would put them.
fn release_checkout(t: &Path) -> (PathBuf, PathBuf) {
    let c = t.join("checkout");
    std::fs::create_dir_all(c.join("scripts")).unwrap();
    std::fs::create_dir_all(c.join("rust/x")).unwrap();
    std::fs::write(c.join("Containerfile"), format!("FROM {TOOLCHAIN} AS rust\n")).unwrap();
    std::fs::write(c.join("rust/x/a.rs"), "one\n").unwrap();
    let bin = t.join("bin");
    write_exe(
        &bin.join("podman"),
        r#"#!/bin/sh
echo "podman $*" >> "$PODMAN_LOG"
[ "$1" = image ] && exit 0
for a; do case "$a" in *:/target) d=${a%:/target} ;; esac; done
mkdir -p "$d/release"
for p in pulsar-release build-iso build-installer-iso driver-check driver-check-inner sign-file-oracle pulsar-signer render-wallpapers render-ascii-logo shader-preview render-theme-wallpapers build-themes pulsar-launch pulsar; do
  printf '#!/bin/sh\necho "%s $*"\n' "$p" > "$d/release/$p"; chmod +x "$d/release/$p"
done
echo "cargo's own words"
"#,
    );
    (c, bin)
}

#[test]
fn release_programs_builds_once_prints_only_the_path_and_is_found_without_podman() {
    let t = tmp("release");
    let (c, bin) = release_checkout(&t.0);
    let log = t.0.join("podman.log");
    let tl = tools(&t.0);
    let with = format!("{}:{}", bin.display(), tl.display());
    let logs = log.to_str().unwrap();

    let o = run(&c.join("scripts/release-programs"), &[], &with, &[("PODMAN_LOG", logs)]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o.stderr));
    let out = text(&o.stdout);
    let builds = c.join("rust/target/release-programs/builds");
    assert!(out.starts_with(&format!("{}/", builds.display())) && !out.contains('\n'), "{out}");
    assert!(Path::new(&out).join(".complete").is_file());
    assert!(Path::new(&out).join("pulsar-launch").is_file());
    let cr = c.display();
    let common = format!(
        "podman run --rm --pull=never --network none --ulimit core=0 --security-opt label=disable -v {cr}/rust:/src:ro -v {cr}/rust/target/release-programs/cargo:/target -e CARGO_HOME=/tmp/cargo -e CARGO_TARGET_DIR=/target"
    );
    assert_eq!(
        std::fs::read_to_string(&log).unwrap(),
        format!(
            "podman image exists {TOOLCHAIN}\n\
             {common} -w /src {TOOLCHAIN} cargo build --offline --locked --release --quiet -p pulsar-release -p pulsar-iso -p pulsar-signer -p pulsar-launch -p pulsar-cli\n\
             {common} -e CARGO_PROFILE_RELEASE_LTO=fat -w /src {TOOLCHAIN} cargo build --offline --locked --release --quiet -p pulsar-theme --bin render-wallpapers --bin render-ascii-logo --bin shader-preview --bin render-theme-wallpapers --bin build-themes\n"
        )
    );

    // found again: a podman that refuses is never asked
    let refuse = t.0.join("refuse");
    write_exe(&refuse.join("podman"), "#!/bin/sh\necho refused >> \"$PODMAN_LOG\"\nexit 125\n");
    let without = format!("{}:{}", refuse.display(), tl.display());
    let o = run(&c.join("scripts/release-programs"), &[], &without, &[("PODMAN_LOG", logs)]);
    assert_eq!((o.status.code(), text(&o.stdout)), (Some(0), out.clone()));
    // and an entry runs its program from there, with its arguments
    let o = run(&c.join("scripts/build-iso.sh"), &["a", "b c"], &without, &[("PODMAN_LOG", logs)]);
    assert_eq!(text(&o.stdout), "build-iso a b c");
    assert_eq!(std::fs::read_to_string(&log).unwrap().lines().count(), 3);

    // a change under rust/: a new build, and the old one gone
    std::fs::write(c.join("rust/x/a.rs"), "two\n").unwrap();
    let o = run(&c.join("scripts/release-programs"), &[], &with, &[("PODMAN_LOG", logs)]);
    let second = text(&o.stdout);
    assert_ne!(second, out);
    assert!(!Path::new(&out).exists());
    assert_eq!(std::fs::read_dir(&builds).unwrap().count(), 1);
}

#[test]
fn release_programs_that_cannot_be_had_exit_2_and_leave_no_half_build() {
    let t = tmp("release-fail");
    let (c, bin) = release_checkout(&t.0);
    let tl = tools(&t.0);
    write_exe(&bin.join("podman"), "#!/bin/sh\n[ \"$1\" = image ] && exit 0\nexit 1\n");
    let o = run(&c.join("scripts/nightly.sh"), &["--check"], &format!("{}:{}", bin.display(), tl.display()), &[]);
    assert_eq!(o.status.code(), Some(2));
    assert!(text(&o.stderr).ends_with("release-programs: the build failed (above)"), "{}", text(&o.stderr));
    assert_eq!(text(&o.stdout), "");
    assert_eq!(std::fs::read_dir(c.join("rust/target/release-programs/builds")).unwrap().count(), 0);

    let o = run(&c.join("scripts/release-programs"), &[], tl.to_str().unwrap(), &[]);
    assert_eq!(o.status.code(), Some(2));
    assert_eq!(text(&o.stderr), "release-programs: podman is not installed, and it builds the programs (or set PULSAR_RUST_BIN)");
    assert_eq!(text(&o.stdout), "");
}

#[test]
fn an_entry_hands_its_program_the_checkout_as_the_script_found_it() {
    let t = tmp("checkout");
    let real = t.0.join("real");
    std::fs::create_dir_all(real.join("scripts")).unwrap();
    let link = t.0.join("link");
    symlink(&real, &link).unwrap();
    let progs = t.0.join("programs");
    for p in ["render-wallpapers", "shader-preview", "pulsar-release"] {
        write_exe(&progs.join(p), &format!("#!/bin/sh\necho \"{p} $* in ${{PULSAR_CHECKOUT:-none}}\"\n"));
    }
    let tl = tools(&t.0);
    let env = [("PULSAR_RUST_BIN", progs.to_str().unwrap())];
    let o = run(&link.join("scripts/render-wallpapers"), &["x"], tl.to_str().unwrap(), &env);
    assert_eq!(text(&o.stdout), format!("render-wallpapers x in {}", real.display()));
    let o = run(&link.join("scripts/shader-preview.sh"), &["y"], tl.to_str().unwrap(), &env);
    assert_eq!(text(&o.stdout), format!("shader-preview y in {}", link.display()));
    let o = run(&link.join("scripts/weekly.sh"), &[], tl.to_str().unwrap(), &env);
    assert_eq!(text(&o.stdout), "pulsar-release  in none");

    // a program that isn't there: bash's status for it
    std::fs::remove_file(progs.join("pulsar-release")).unwrap();
    let o = run(&link.join("scripts/weekly.sh"), &[], tl.to_str().unwrap(), &env);
    assert_eq!(o.status.code(), Some(127));

    // a name it has no entry for
    let o = run(&link.join("scripts/gg"), &[], tl.to_str().unwrap(), &env);
    assert_eq!(o.status.code(), Some(2));
}

#[test]
fn rust_tests_builds_every_test_program_once_and_prints_only_the_path() {
    let t = tmp("rust-tests");
    let c = t.0.join("checkout");
    std::fs::create_dir_all(c.join("scripts")).unwrap();
    std::fs::create_dir_all(c.join("rust/pulsar-tests/tests/pulsar")).unwrap();
    std::fs::write(c.join("Containerfile"), format!("FROM {TOOLCHAIN} AS rust\n")).unwrap();
    for f in ["gg.rs", "gate-steps.rs", "pulsar.rs", "pulsar/agents.rs"] {
        std::fs::write(c.join("rust/pulsar-tests/tests").join(f), "// a test\n").unwrap();
    }
    // cargo's JSON on stdout: each test target's executable, under /target
    let bin = t.0.join("bin");
    write_exe(
        &bin.join("podman"),
        r#"#!/bin/sh
echo "podman $*" >> "$PODMAN_LOG"
[ "$1" = image ] && exit 0
for a; do case "$a" in *:/target) d=${a%:/target} ;; esac; done
mkdir -p "$d/debug/deps"
for n in gg gate-steps pulsar; do
  f="$n-0123"
  printf '#!/bin/sh\necho "%s $*"\n' "$n" > "$d/debug/deps/$f"; chmod +x "$d/debug/deps/$f"
  printf '{"reason":"compiler-artifact","package_id":"x","target":{"kind":["test"],"crate_types":["bin"],"name":"%s","src_path":"/src/pulsar-tests/tests/%s.rs","test":false},"executable":"/target/debug/deps/%s","fresh":false}\n' "$n" "$n" "$f"
done
printf '{"reason":"compiler-artifact","package_id":"x","target":{"kind":["lib"],"crate_types":["lib"],"name":"pulsar_tests","src_path":"/src/pulsar-tests/src/lib.rs","test":true},"executable":null,"fresh":false}\n'
printf '{"reason":"build-finished","success":true}\n'
echo "cargo's own words" >&2
"#,
    );
    let tl = tools(&t.0);
    let with = format!("{}:{}", bin.display(), tl.display());
    let log = t.0.join("podman.log");
    let logs = log.to_str().unwrap();
    let o = run(&c.join("scripts/rust-tests"), &[], &with, &[("PODMAN_LOG", logs)]);
    assert_eq!(o.status.code(), Some(0), "{}", text(&o.stderr));
    let out = text(&o.stdout);
    let builds = c.join("rust/target/rust-tests/builds");
    assert!(out.starts_with(&format!("{}/", builds.display())) && !out.contains('\n'), "{out}");
    assert!(Path::new(&out).join(".complete").is_file());
    for n in ["gg", "gate-steps", "pulsar"] {
        let p = Path::new(&out).join(n);
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o755, "{n}");
    }
    assert!(!Path::new(&out).join("agents").exists() && !Path::new(&out).join("pulsar_tests").exists());
    assert_eq!(std::fs::metadata(&out).unwrap().permissions().mode() & 0o777, 0o755);
    let cr = c.display();
    assert_eq!(
        std::fs::read_to_string(&log).unwrap(),
        format!(
            "podman image exists {TOOLCHAIN}\n\
             podman run --rm --pull=never --network none --ulimit core=0 --security-opt label=disable -v {cr}/rust:/src:ro -v {cr}/rust/target/rust-tests/cargo:/target -e CARGO_HOME=/tmp/cargo -e CARGO_TARGET_DIR=/target -e CARGO_PROFILE_DEV_DEBUG=0 -w /src {TOOLCHAIN} cargo test --offline --locked --quiet -p pulsar-tests --no-run --message-format=json-render-diagnostics --test gate-steps --test gg --test pulsar\n"
        )
    );
    // found again: a podman that refuses is never asked
    let refuse = t.0.join("refuse");
    write_exe(&refuse.join("podman"), "#!/bin/sh\necho refused >> \"$PODMAN_LOG\"\nexit 125\n");
    let o = run(&c.join("scripts/rust-tests"), &[], &format!("{}:{}", refuse.display(), tl.display()), &[("PODMAN_LOG", logs)]);
    assert_eq!((o.status.code(), text(&o.stdout)), (Some(0), out.clone()));
    assert_eq!(std::fs::read_to_string(&log).unwrap().lines().count(), 2);
    // a build that makes no program for a file fails, and keeps nothing
    std::fs::write(c.join("rust/pulsar-tests/tests/new.rs"), "// a test\n").unwrap();
    let o = run(&c.join("scripts/rust-tests"), &[], &with, &[("PODMAN_LOG", logs)]);
    assert_eq!(o.status.code(), Some(2));
    assert_eq!(text(&o.stderr).lines().last(), Some("rust-tests: the build made no test new"));
    assert_eq!(text(&o.stdout), "");
}

#[test]
fn a_git_worktree_shares_the_main_checkouts_rust_target() {
    let t = tmp("worktree-target");
    let (main, bin) = release_checkout(&t.0);
    gate_checkout(&main);
    std::fs::create_dir_all(main.join(".git/worktrees/feat")).unwrap();
    std::fs::write(main.join(".git/worktrees/feat/commondir"), "../..\n").unwrap();

    let wt = t.0.join("wt-feat");
    gate_checkout(&wt);
    std::fs::create_dir_all(wt.join("rust/x")).unwrap();
    std::fs::write(wt.join("rust/x/a.rs"), "worktree-branch\n").unwrap();
    std::fs::write(wt.join(".git"), format!("gitdir: {}\n", main.join(".git/worktrees/feat").display())).unwrap();

    let log = t.0.join("podman.log");
    let tl = tools(&t.0);
    let with = format!("{}:{}", bin.display(), tl.display());
    let logs = log.to_str().unwrap();

    // First build from the main checkout lands under main/rust/target.
    let o1 = run(&main.join("scripts/release-programs"), &[], &with, &[("PODMAN_LOG", logs)]);
    assert_eq!(o1.status.code(), Some(0), "{}", text(&o1.stderr));
    let out1 = text(&o1.stdout);
    let shared_builds = main.join("rust/target/release-programs/builds");
    assert!(out1.starts_with(&format!("{}/", shared_builds.display())), "{out1}");

    // Second build from the worktree uses main/rust/target (never wt/rust/target)
    // and keeps the main checkout's recent build alive for concurrent runs.
    let o2 = run(&wt.join("scripts/release-programs"), &[], &with, &[("PODMAN_LOG", logs)]);
    assert_eq!(o2.status.code(), Some(0), "{}", text(&o2.stderr));
    let out2 = text(&o2.stdout);
    assert!(out2.starts_with(&format!("{}/", shared_builds.display())), "{out2}");
    assert_ne!(out2, out1);
    assert!(!wt.join("rust/target").exists(), "worktree created its own rust/target");
    assert!(Path::new(&out1).exists(), "shared worktree build clobbered active sibling build");
    assert!(Path::new(&out2).exists());
}
