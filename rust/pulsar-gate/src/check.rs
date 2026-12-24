//! check -- every cheap check in one place, run before anything expensive.
//!
//! This was .github/workflows/cli.yml until the repo left Actions. The checks
//! are the same; what changed is when they run. There is no on-push CI any
//! more, so the build host runs this at the top of every nightly and every
//! weekly ISO build -- a syntax error that reaches main becomes a loudly
//! failed build the same evening, not a latent surprise. Run it yourself
//! before pushing.
//!
//! One regression from the Actions era: cli.yml ran on Ubuntu deliberately,
//! because a jq object-value parse error once shipped to main when every
//! local test ran on Fedora, whose jq was new enough to accept it. The build
//! host is Fedora, so that older-toolchain canary is gone. If the CLI grows
//! another dependency with version-sensitive syntax, test it against the
//! oldest toolchain a user might run it on.
//!
//! Requires: jq, xmllint (libxml2), python3, and shellcheck (or podman to run
//! shellcheck in a Fedora container on hosts like Pulsar desktops that keep
//! dev tools out of /usr/bin).
//!
//! Exit status: 0 when every check passed; 2 when a required host tool is
//! missing; 1 for a check that failed with a FAIL line here; otherwise the
//! status of the command that failed (shellcheck's, xmllint's, jq's).

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime};

use crate::say_err as warn;
use crate::say_out as echo;
use crate::{proc, Fail, R};

const NAME: &str = "check";

/// This many tracked shell scripts (beside profile.d's) or Python files, or
/// fewer, and this is no checkout: floors, not how many there are. On
/// 2026-12-03 there were 50 and 17 when the bash CLI went, then 14 and 2
/// once the scripts/ entries became links to scripts/launch (a link is no
/// script here) and the test-side Python was ported to Rust: scripts/launch,
/// the boot probes, the installer VM's and the theme gate's scripts, and the
/// theme gate's scenario.py and sample.py. The installer VM's went the same
/// day (rust/pulsar-installer-vm), then the theme gate's scripts and its
/// scenario.py (rust/theme-gate, 2026-12-04). scripts/launch stays shell: it
/// is the one file a checkout runs with nothing built. sample.py stays: it
/// is the file the gate's Text Editor shows. So a checkout with no shell
/// script at all, or no Python file at all, is no checkout.
pub const SHELL_FLOOR: usize = 0;
pub const PY_FLOOR: usize = 0;

/// The repository's tests (rust/pulsar-tests, ported from tests/*.bats in
/// 2026-12): one program per file, tests/<name>.rs, each run here with the
/// suite's variables, and again as nobody. Every file is here: a
/// pulsar-gate test holds the list to the crate's.
pub const RUST_TESTS: &[&str] = &[
    "agent-gate",
    "agents-app",
    "alive-timeout",
    "build-base",
    "build-release",
    "build-space",
    "build-tags",
    "design-rules",
    "desktop-commands",
    "doc-portal-watch",
    "driver-check",
    "esp-fallback",
    "flatpak-defaults",
    "gamemode-group",
    "gaming-tuning",
    "gate-steps",
    "gg",
    "git-credential",
    "greenboot",
    "install-disk",
    "installer-app",
    "iso-installer",
    "iso-kickstart",
    "lint-containerfile",
    "network-sinks",
    "next-version",
    "nightly-base-gate",
    "nightly-boot-gate",
    "nightly-preflight",
    "presence",
    "prose-rules",
    "publish",
    "publish-stage",
    "pulsar",
    "release-git",
    "repo-key",
    "rpm-sbom",
    "sbom-changelog",
    "scheduler-default",
    "signer",
    "signing-policy",
    "steam-gl-profile",
    "steam-gpu-watch",
    "system-units",
    "theme",
    "weekly-iso",
    "welcome",
];

/// What a Rust test's skip prints (pulsar_tests::skip()): where the steps
/// below run a program to have no skip, a line that starts with it fails.
pub const RUST_SKIP_MARK: &str = "pulsar-tests skip ";

/// Each test program runs its cases this many at a time: one. Cases on
/// threads of one process share its file descriptors while each forks, so a
/// case that writes a program and runs it can find it "Text file busy"
/// (ETXTBSY) because another case's child briefly held it open for writing;
/// the bats files ran each case in a process of its own. Every program
/// takes about a minute in all, one case at a time (2026-12-03).
pub const RUST_THREADS: &str = "1";

/// The node cases (the Shell's JS, the polkit rule's) are check's, where
/// its node container runs them: each Rust program names them node::<case>.
pub const RUST_NODE: &str = "node::";

fn say(s: &str) {
    echo(&format!("\n==> {s}"));
}

/// A check's command: its failure ends check with its status.
fn must<S: AsRef<str>>(argv: &[S]) -> R<()> {
    match proc::call(NAME, argv)? {
        0 => Ok(()),
        c => Err(Fail::Code(c)),
    }
}

/// A FAIL line, and status 1.
fn fail<T>(msg: &str) -> R<T> {
    warn(msg);
    Err(Fail::Code(1))
}

/// Every script the repo tracks, found rather than listed: a .sh or .py, or
/// a file whose #! line names a shell or python. The lists this replaced
/// missed each new script until someone added it (2026-11-30: the installer
/// VM scripts, fourteen Python fixtures and tools, never checked). What is
/// in the image matters most: a syntax error in a greenboot check is a red
/// boot on every machine that pulls it, in the signer a nightly that cannot
/// sign, in the theme engine a desktop that stays stock.
/// `kind` is "sh" or "py"; the paths are relative to the checkout.
pub fn tracked(kind: &str) -> R<Vec<String>> {
    tracked_in(".", kind)
}

/// tracked() of the checkout at `dir` (git runs there; "." with no -C).
/// A git that fails is an error: an empty list would check nothing.
pub fn tracked_in(dir: &str, kind: &str) -> R<Vec<String>> {
    let mut argv = vec!["git"];
    if dir != "." {
        argv.extend_from_slice(&["-C", dir]);
    }
    argv.extend_from_slice(&[
        "ls-files",
        "-z",
        "--",
        "scripts",
        "system_files",
        "system_files.nvidia",
        "system_files.installer",
        "tests",
        "assets",
    ]);
    let mut c = proc::command(&argv);
    c.stdout(Stdio::piped());
    let d = proc::output(NAME, &mut c, None)?;
    if d.code != 0 {
        return Err(proc::failed(NAME, &argv, d.code));
    }
    let listing = d.out;
    let shell = regex::bytes::Regex::new(r"^#!.*[/[:space:]](ba|da)?sh([[:space:]]|$)").expect("fixed");
    let python = regex::bytes::Regex::new(r"^#!.*python").expect("fixed");
    let mut out = Vec::new();
    for f in listing.split(|&b| b == 0) {
        if f.is_empty() {
            continue;
        }
        let name = String::from_utf8_lossy(f).into_owned();
        let full = std::path::Path::new(dir).join(&name);
        let p = full.as_path();
        let is_file = std::fs::metadata(p).is_ok_and(|m| m.is_file());
        let is_link = std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_symlink());
        if !is_file || is_link {
            continue;
        }
        if name.ends_with(".sh") {
            if kind == "sh" {
                out.push(name);
            }
            continue;
        }
        if name.ends_with(".py") {
            if kind == "py" {
                out.push(name);
            }
            continue;
        }
        if [".bats", ".js", ".mjs", ".json", ".css", ".svg", ".png", ".jpg", ".xml", ".md", ".lua", ".conf"]
            .iter()
            .any(|x| name.ends_with(x))
        {
            continue;
        }
        // the first line, within the first 200 bytes, NULs dropped
        let mut head = vec![0u8; 200];
        let n = std::fs::File::open(p).and_then(|mut fh| read_up_to(&mut fh, &mut head)).unwrap_or(0);
        head.truncate(n);
        let first: Vec<u8> = match head.iter().position(|&b| b == b'\n') {
            Some(i) => head[..i].to_vec(),
            None => head,
        };
        let line: Vec<u8> = first.into_iter().filter(|&b| b != 0).collect();
        let hit = match kind {
            "sh" => shell.is_match(&line),
            "py" => python.is_match(&line),
            _ => false,
        };
        if hit {
            out.push(name);
        }
    }
    Ok(out)
}

/// `pulsar-gate tracked sh|py [DIR]`: tracked() of the checkout at DIR
/// (else here), each path NUL-terminated (rust/pulsar-tests' gate-steps
/// runs it on a checkout of its own).
pub fn tracked_main(argv: &[String]) -> R<i32> {
    let (kind, dir) = match argv {
        [k] => (k.as_str(), "."),
        [k, d] => (k.as_str(), d.as_str()),
        _ => ("", "."),
    };
    if kind != "sh" && kind != "py" {
        crate::say_err("usage: pulsar-gate tracked sh|py [DIR]");
        return Ok(2);
    }
    let mut out = Vec::new();
    for f in tracked_in(dir, kind)? {
        out.extend_from_slice(f.as_bytes());
        out.push(0);
    }
    use std::io::Write;
    let mut o = std::io::stdout().lock();
    let _ = o.write_all(&out);
    let _ = o.flush();
    Ok(0)
}

fn read_up_to(f: &mut std::fs::File, buf: &mut [u8]) -> std::io::Result<usize> {
    use std::io::Read;
    let mut got = 0;
    while got < buf.len() {
        match f.read(&mut buf[got..]) {
            Ok(0) => break,
            Ok(k) => got += k,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(got)
}

pub fn main(_argv: &[String]) -> R<i32> {
    for sig in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
        proc::catch(sig);
    }
    let mut homes: Vec<String> = Vec::new();
    let r = body(&mut homes);
    // however it ends, the tests' homes go
    for h in &homes {
        let _ = std::fs::remove_dir_all(h);
    }
    r
}

/// The Containerfile's first `ARG FEDORA_VERSION=` value.
fn fedora_version() -> String {
    let t = std::fs::read("Containerfile").unwrap_or_default();
    String::from_utf8_lossy(&t)
        .split('\n')
        .find_map(|l| l.strip_prefix("ARG FEDORA_VERSION=").map(str::to_string))
        .unwrap_or_default()
}

/// The image the Containerfile's rust stage is built FROM: the first
/// `FROM <image> AS rust` line.
fn rust_toolchain() -> Option<String> {
    let t = std::fs::read("Containerfile").ok()?;
    for line in t.split(|&b| b == b'\n') {
        let l = String::from_utf8_lossy(line);
        if let Some(img) = l.strip_prefix("FROM ").and_then(|r| r.strip_suffix(" AS rust")) {
            if !img.is_empty() && !img.contains(' ') {
                return Some(img.to_string());
            }
        }
    }
    None
}

/// A skip line from `RUST_TESTS` that means a required suite variable was
/// missing or broken (`PULSAR_RUST_BIN`, `PULSAR_CLI`, `PULSAR_GATE_BIN`),
/// rather than a legitimate host/privilege skip.
fn required_skip(out: &str) -> Option<&str> {
    out.lines().find(|l| {
        l.starts_with(RUST_SKIP_MARK)
            && ["PULSAR_RUST_BIN", "PULSAR_CLI", "PULSAR_GATE_BIN"].iter().any(|v| l.contains(v))
    })
}

/// Record the verified tree SHA in `<git-dir>/pulsar-check-passed` when the
/// checkout is clean, so `scripts/hooks/pre-push` can skip re-running check.sh
/// on a tree that just passed. Best-effort: ignored on a repo with no commit
/// yet or a read-only `.git`.
fn record_checked_tree(repo: &str) {
    let git_ok = |args: &[&str]| -> bool {
        let mut c = Command::new("git");
        c.args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        proc::output(NAME, &mut c, None).is_ok_and(|d| d.code == 0)
    };
    let git_out = |args: &[&str]| -> Option<String> {
        let mut c = Command::new("git");
        c.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
        let d = proc::output(NAME, &mut c, None).ok()?;
        (d.code == 0).then(|| String::from_utf8_lossy(&d.out).trim().to_string()).filter(|s| !s.is_empty())
    };
    let Some(tree) = git_out(&["rev-parse", "--verify", "-q", "HEAD^{tree}"]) else {
        return;
    };
    if !git_ok(&["diff", "--quiet", "HEAD"]) || !git_ok(&["diff", "--cached", "--quiet"]) {
        return;
    }
    // Untracked files under inputs that cargo or the tests read mean the
    // working tree is not identical to HEAD^{tree}.
    let untracked = git_out(&[
        "ls-files",
        "--others",
        "--exclude-standard",
        "--",
        "rust",
        "build",
        "mobile",
        "system_files",
        "system_files.nvidia",
        "system_files.installer",
        "system_files.rpi",
        "scripts",
        "assets",
        "docs",
    ]);
    if untracked.is_some() {
        return;
    }
    let Some(git_dir) = git_out(&["rev-parse", "--git-dir"]) else {
        return;
    };
    let stamp = std::path::Path::new(repo).join(git_dir).join("pulsar-check-passed");
    let _ = std::fs::write(stamp, format!("{tree}\n"));
}

/// Ensure a container image is present locally, pulling with retries when
/// absent so transient registry errors do not fail a check or nightly.
fn ensure_image(image: &str) -> R<()> {
    let mut exists = proc::command(&["podman", "image", "exists", image]);
    exists.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    if proc::output(NAME, &mut exists, None)?.code != 0 {
        echo(&format!("pulling {image}"));
        must(&["podman", "pull", "-q", "--retry", "5", "--retry-delay", "10s", image])?;
    }
    Ok(())
}

/// Rust tests run in the image's own Fedora, with the packages they need:
/// each of `progs` from this checkout's build of rust/pulsar-tests (at
/// /opt/rust-tests) with `args` after it (--show-output first, so a
/// passing case's skip line is printed), the checkout at /opt/pulsar; its
/// output, or the failure.
/// `extra`: podman options before the image (the release programs).
fn in_fedora(packages: &str, progs: &[&str], args: &str, repo: &str, tests: &str, extra: &[String], failed: &str) -> R<String> {
    let fedora = fedora_version();
    let image = format!("registry.fedoraproject.org/fedora:{fedora}");
    ensure_image(&image)?;
    let progs = progs.join(" ");
    let script = format!(
        "\n    dnf5 install -y -q --setopt=install_weak_deps=False --setopt=timeout=30 {packages} >/dev/null &&\n    cd /opt/pulsar && rc=0 &&\n    for p in {progs}; do\n      TMPDIR=/var/tmp PULSAR_TESTS_REPO=/opt/pulsar \"/opt/rust-tests/${{p}}\" --show-output --test-threads=1 {args} || rc=1\n    done &&\n    exit \"${{rc}}\""
    );
    let mut a = strings(&[
        "podman",
        "run",
        "--rm",
        "--pull=never",
        "--ulimit",
        "core=0",
        "--security-opt",
        "label=disable",
        "-v",
        &format!("{repo}:/opt/pulsar:ro"),
        "-v",
        &format!("{tests}:/opt/rust-tests:ro"),
    ]);
    a.extend(extra.iter().cloned());
    a.extend(strings(&[&image, "bash", "-c", &script]));
    let (c, out) = proc::merged(NAME, &a)?;
    let out = String::from_utf8_lossy(&out).trim_end_matches('\n').to_string();
    if c != 0 {
        echo(&out);
        return fail(failed);
    }
    Ok(out)
}

fn strings(argv: &[&str]) -> Vec<String> {
    argv.iter().map(|s| s.to_string()).collect()
}

/// A line of a Rust test's output that says a case skipped.
fn skipped(out: &str) -> bool {
    out.split('\n').any(|l| l.starts_with(RUST_SKIP_MARK))
}

fn body(homes: &mut Vec<String>) -> R<i32> {
    let repo = crate::default_repo();
    std::env::set_current_dir(&repo).map_err(|e| crate::io_fail(NAME, &repo, &e))?;

    for tool in ["jq", "xmllint", "python3"] {
        if which::which(tool).is_err() {
            warn(&format!("missing: {tool}"));
            return Err(Fail::Code(2));
        }
    }
    let has_shellcheck = which::which("shellcheck").is_ok();
    if !has_shellcheck && which::which("podman").is_err() {
        warn("missing: shellcheck");
        return Err(Fail::Code(2));
    }

    say("shellcheck");
    // profile.d's is checked as bash below. (The CLI is Rust: rust/pulsar-cli,
    // since its bash, cli/pulsar and cli/lib, went in 2026-12.)
    let shells: Vec<String> =
        tracked("sh")?.into_iter().filter(|f| f != "system_files/etc/profile.d/pulsar-agents.sh").collect();
    if shells.len() <= SHELL_FLOOR {
        return fail(&format!("FAIL: found only {} shell scripts; is this a checkout?", shells.len()));
    }
    if has_shellcheck {
        let mut a = vec!["shellcheck".to_string()];
        a.extend(shells.iter().cloned());
        must(&a)?;
        // Login shells source this one; its bash-only half runs only after its own
        // BASH_VERSION check, so it is checked as bash.
        must(&["shellcheck", "-s", "bash", "system_files/etc/profile.d/pulsar-agents.sh"])?;
    } else {
        echo("missing here: shellcheck; running it in a container");
        let fedora = fedora_version();
        let image = format!("registry.fedoraproject.org/fedora:{fedora}");
        ensure_image(&image)?;
        let mut a = strings(&[
            "podman",
            "run",
            "--rm",
            "--pull=never",
            "--ulimit",
            "core=0",
            "--security-opt",
            "label=disable",
            "-v",
            &format!("{repo}:/opt/pulsar:ro"),
            &image,
            "bash",
            "-c",
            "dnf5 install -y -q --setopt=install_weak_deps=False --setopt=timeout=30 ShellCheck >/dev/null && cd /opt/pulsar && shellcheck \"$@\" && shellcheck -s bash system_files/etc/profile.d/pulsar-agents.sh",
            "shellcheck",
        ]);
        a.extend(shells.iter().cloned());
        must(&a)?;
    }
    echo(&format!("shellcheck: {} scripts, clean", shells.len()));

    say("compile-check the Python");
    let pys = tracked("py")?;
    // a floor that says "this is no checkout", not how many there are: the
    // Python is going as it is ported (on 2026-12-03 the signer, the art
    // and theme tools, the bash CLI's safe_fs.py and the test-side Python
    // went)
    if pys.len() <= PY_FLOOR {
        return fail(&format!("FAIL: found only {} Python files; is this a checkout?", pys.len()));
    }
    let script = "import sys\nfor f in sys.argv[1:]:\n    compile(open(f, encoding=\"utf-8\").read(), f, \"exec\")\n";
    let mut a = vec!["python3".to_string(), "-".to_string()];
    a.extend(pys.iter().cloned());
    match proc::output(NAME, &mut proc::command(&a), Some(script.as_bytes()))?.code {
        0 => {}
        c => return Err(Fail::Code(c)),
    }
    echo(&format!("python: {} files compile", pys.len()));

    // The shell inside RUN instructions is shell too, and it is the most
    // expensive place to have a syntax error: a quote left open by a missing
    // line continuation costs a full image build to discover, which is exactly
    // how it reached main once.
    say("shellcheck the Containerfile RUN bodies");
    must(&[
        "./scripts/lint-containerfile.sh",
        "Containerfile",
        "Containerfile.nvidia",
        "Containerfile.installer",
        "Containerfile.rpi",
        "rust/toolchain/Containerfile",
        "scripts/shader-render.Containerfile",
        "tests/theme-gate/Containerfile",
    ])?;

    // Under pipefail, `printf '%s\n' "$x" | grep -q` can answer "no" when the
    // answer is yes: grep -q exits on its first match, bash's printf writes a line
    // at a time, and a printf still writing dies of SIGPIPE, which pipefail
    // reports. It takes printf being preempted mid-list, which is why it failed
    // one nightly (2026-10-07) and not every one. Text already in a variable is
    // searched with a here-string; this keeps it that way.
    say("no printf or echo piped into grep -q");
    let hit = proc::call(
        NAME,
        &[
            "git",
            "grep",
            "-nE",
            r"^[^#]*(printf|echo)[^|]*\|[[:space:]]*grep[[:space:]]([^|]*[[:space:]])?-[a-zA-Z]*q",
            "--",
            "scripts",
            "system_files",
        ],
    )?;
    if hit == 0 {
        return fail("FAIL: search the text with a here-string instead: grep -q ... <<<\"$x\"");
    }
    // 1 is git grep's "nothing found"; anything else is a search that did
    // not run, which is no "none"
    if hit != 1 {
        return fail(&format!("FAIL: git grep could not search (exit status {hit})"));
    }
    echo("printf into grep -q: none");

    // A malformed XML file fails SILENTLY at the consumer. A stray double hyphen
    // inside a comment in pulsar.xml made gnome-control-center drop the file
    // whole, so the Appearance panel showed no Pulsar wallpapers while all eight
    // PNGs sat correctly installed -- and nothing anywhere logged a reason. SVGs
    // are XML too, and a broken mark is just a missing icon.
    say("XML and SVG are well-formed");
    let mut find = proc::command(
        &[
            "find",
            "system_files",
            "system_files.nvidia",
            "system_files.installer",
            "system_files.rpi",
            "assets",
            "-type",
            "f",
            "(",
            "-name",
            "*.xml",
            "-o",
            "-name",
            "*.svg",
            "-o",
            "-name",
            "*.policy",
            ")",
        ],
    );
    // a folder this checkout doesn't have is find's error, and not ours
    find.stdout(Stdio::piped()).stderr(Stdio::null());
    let found = proc::output(NAME, &mut find, None)?.out;
    let mut n = 0;
    let found = String::from_utf8_lossy(&found).into_owned();
    for f in found.split_inclusive('\n') {
        let f = f.strip_suffix('\n').unwrap_or(f).trim_matches(|c| c == ' ' || c == '\t');
        must(&["xmllint", "--noout", f])?;
        n += 1;
    }
    echo(&format!("xmllint: {n} file(s) well-formed"));

    // The build, release, ISO and driver-check scripts are entries for
    // rust/pulsar-release and rust/pulsar-iso, and their tests run this
    // checkout's build of them (PULSAR_RUST_BIN). The CLI is in the same
    // build (rust/pulsar-cli's pulsar): the suite's files that run it
    // (pulsar, theme, desktop-commands, gg and scheduler-default) are
    // handed it as PULSAR_CLI, and fail without
    // it. Had once, here, before the suite: its parallel jobs would race to
    // build it, and its pass as nobody can't write the cache. On a builder it
    // is the build the nightly's own entry made, so nothing compiles.
    say("the release programs, for their tests");
    let mut rust_bin = std::env::var("PULSAR_RUST_BIN").unwrap_or_default();
    if rust_bin.is_empty() {
        let (c, b) = capture(&["scripts/release-programs"])?;
        if c != 0 {
            return fail("FAIL: the release scripts' tests need this checkout's programs (above)");
        }
        rust_bin = b;
    }
    echo(&format!("release programs: {rust_bin}"));
    let cli = format!("{rust_bin}/pulsar");

    let target_root = crate::target_root(Path::new(&repo));

    // Crate-level tests across rust/ and build/pulsar-build/, run in the same
    // pinned toolchain container that Containerfile's rust and pulsar-build
    // stages run, with persistent incremental caches under the shared target root.
    if std::path::Path::new("rust/Cargo.toml").is_file() {
        say("workspace Rust tests (rust/ and build/pulsar-build)");
        let Some(toolchain) = rust_toolchain() else {
            return fail("FAIL: workspace cargo test needs a rust stage in Containerfile");
        };
        if which::which("podman").is_err() {
            return fail("FAIL: workspace cargo test needs podman");
        }
        ensure_image(&toolchain)?;
        let cargo_target = target_root.join("check-cargo").to_string_lossy().into_owned();
        std::fs::create_dir_all(&cargo_target).map_err(|e| crate::io_fail(NAME, &cargo_target, &e))?;
        let mut c = proc::command(&[
            "podman",
            "run",
            "--rm",
            "--pull=never",
            "--network",
            "none",
            "--ulimit",
            "core=0",
            "--security-opt",
            "label=disable",
            "-v",
            &format!("{repo}/rust:/src:ro"),
            "-v",
            &format!("{cargo_target}:/target"),
            "-e",
            "CARGO_HOME=/tmp/cargo",
            "-e",
            "CARGO_TARGET_DIR=/target",
            "-e",
            "CARGO_PROFILE_DEV_DEBUG=0",
            "-e",
            "RUST_TEST_THREADS=1",
            "-w",
            "/src",
            &toolchain,
            "timeout",
            "1200",
            "cargo",
            "test",
            "--offline",
            "--locked",
        ]);
        c.stdin(Stdio::null());
        if proc::output(NAME, &mut c, None)?.code != 0 {
            return fail("FAIL: workspace cargo test (rust/)");
        }
        if std::path::Path::new("build/pulsar-build/Cargo.toml").is_file() {
            let pb_target = target_root.join("check-pulsar-build").to_string_lossy().into_owned();
            std::fs::create_dir_all(&pb_target).map_err(|e| crate::io_fail(NAME, &pb_target, &e))?;
            let mut c = proc::command(&[
                "podman",
                "run",
                "--rm",
                "--pull=never",
                "--network",
                "none",
                "--ulimit",
                "core=0",
                "--security-opt",
                "label=disable",
                "-v",
                &format!("{repo}/build/pulsar-build:/src:ro"),
                "-v",
                &format!("{pb_target}:/target"),
                "-e",
                "CARGO_HOME=/tmp/cargo",
                "-e",
                "CARGO_TARGET_DIR=/target",
                "-e",
                "CARGO_PROFILE_DEV_DEBUG=0",
                "-e",
                "RUST_TEST_THREADS=1",
                "-w",
                "/src",
                &toolchain,
                "cargo",
                "test",
                "--offline",
                "--locked",
            ]);
            c.stdin(Stdio::null());
            if proc::output(NAME, &mut c, None)?.code != 0 {
                return fail("FAIL: pulsar-build cargo test (build/pulsar-build/)");
            }
        }
    }

    // The repository's tests (rust/pulsar-tests), built the same way and
    // kept under the same key: scripts/rust-tests prints the
    // folder, built first in the toolchain if it isn't there. root-check
    // runs its Rust rows from the build this makes in its clone.
    // PULSAR_RUST_TESTS names a build the caller made instead.
    say("the Rust tests");
    let mut tests = std::env::var("PULSAR_RUST_TESTS").unwrap_or_default();
    if tests.is_empty() {
        let (c, b) = capture(&["scripts/rust-tests"])?;
        if c != 0 {
            return fail("FAIL: the Rust tests (rust/pulsar-tests) did not build (above)");
        }
        tests = b;
    }
    for p in RUST_TESTS {
        if !proc::executable(&format!("{tests}/{p}")) {
            return fail(&format!("FAIL: the Rust tests' build has no {p} ({tests})"));
        }
    }
    echo(&format!("rust tests: {tests}"));

    say("the tests");
    // The suite never sees the caller's environment. On the build host this runs
    // inside nightly.sh, which has by then exported IMAGE, the registry login
    // (REGISTRY_AUTH_FILE) and build.env's PULSAR_*; at a desk none of them are
    // set, and a desk's own HOME has a git credential helper in it. So a test could
    // pass at every desk and fail every night: on 2026-10-12 next-version.sh took
    // the night's IMAGE for its missing argument, and the preflight checked the
    // real ghcr token through a test's stub curl. Here every pass gets the same few
    // variables and a fresh home, wherever it runs.
    //
    // On disk, in /var/tmp, never in /tmp: the builder's /tmp is tmpfs, 7.7 GB of
    // its 16 GB of RAM, and the installer's disk tests alone wrote about 8 GB of
    // images in parallel (with no loop devices, every block of each encrypted
    // image is written). On 2026-10-12 the second pass filled it, GNU parallel
    // could not write its buffers ("Is the disk full?"), and the run ended after
    // 208 of 785 tests -- passing at every desk, whose /tmp is a disk.
    let suite = |homes: &mut Vec<String>, under: &[&str]| -> R<()> {
        let (c, home) = capture(&["mktemp", "-d", "-p", "/var/tmp"])?;
        if c != 0 {
            return Err(Fail::Code(c));
        }
        homes.push(home.clone());
        // run under setpriv, it is nobody's home
        if !under.is_empty() {
            must(&["chown", "65534:65534", &home])?;
        }
        let path = std::env::var("PATH").unwrap_or_default();
        let lang = std::env::var("LANG").ok().filter(|l| !l.is_empty()).unwrap_or_else(|| "C.UTF-8".into());
        let mut a: Vec<String> = strings(under);
        a.extend(strings(&[
            "env",
            "-i",
            &format!("HOME={home}"),
            &format!("TMPDIR={home}"),
            &format!("PATH={path}"),
            &format!("LANG={lang}"),
            "GIT_CONFIG_COUNT=1",
            "GIT_CONFIG_KEY_0=safe.directory",
            "GIT_CONFIG_VALUE_0=*",
            &format!("PULSAR_RUST_BIN={rust_bin}"),
            &format!("PULSAR_CLI={cli}"),
        ]));
        // each program with these variables, the checkout it tests (a build
        // knows only the folder it was built in), and this program as the
        // gate the cases run (scripts/pulsar-gate would build one); its
        // cases one at a time (RUST_THREADS says why), but the node cases,
        // which the node step below runs. A skip here is the case's own (a tool this
        // host lacks, a check only root or only a user can make), as it was
        // in bats. Every program runs; any that failed fail the pass.
        a.push(format!("PULSAR_TESTS_REPO={repo}"));
        a.push(format!("PULSAR_GATE_BIN={}", crate::me()));
        let mut failed = Vec::new();
        for p in RUST_TESTS {
            let mut b = a.clone();
            b.extend(strings(&[
                &format!("{tests}/{p}"),
                "--show-output",
                &format!("--test-threads={}", RUST_THREADS),
                "--skip",
                RUST_NODE,
            ]));
            let (c, raw) = proc::merged(NAME, &b)?;
            let out = String::from_utf8_lossy(&raw).trim_end_matches('\n').to_string();
            if !out.is_empty() {
                echo(&out);
            }
            if c != 0 {
                failed.push(*p);
            } else if let Some(line) = required_skip(&out) {
                warn(&format!("FAIL: {p} skipped a required suite test: {line}"));
                failed.push(*p);
            }
        }
        if !failed.is_empty() {
            return fail(&format!("FAIL: Rust tests: {}", failed.join(" ")));
        }
        Ok(())
    };
    suite(homes, &[])?;

    // The build host runs this as root, and a test of a user session skips as
    // root: agent add refuses root, and a refusal only a normal user meets can't
    // be seen by one who isn't. That was 59 tests skipping every night, the
    // whole agent sandbox among them, guarding nothing. So as root the suite
    // runs again as nobody.
    // an id that fails is an error: "not root" would skip the second pass
    let (c, uid) = capture(&["id", "-u"])?;
    if c != 0 {
        return Err(proc::failed(NAME, &["id", "-u"], c));
    }
    if uid.trim() == "0" {
        say("the tests, as a normal user");
        suite(homes, &["setpriv", "--reuid=65534", "--regid=65534", "--clear-groups"])?;
    }

    // The driver check's tests skip where patch and cpio are missing -- which a
    // bare build host may be, every night, and a test that skips every night
    // guards nothing. So where either is missing they run again here, in a
    // Fedora container that has them; with neither the tools nor podman, this
    // fails rather than pass on skips. (The installer's disk tests, real
    // systemd-repart and LUKS on disk images, test the Rust pulsar-install-disk,
    // which this checkout has no build of: root-check runs them against each
    // commit's, in the published image, before it reaches main.) The
    // container gets the release programs too, for the driver check's tests.
    say("driver check tests, with their tools");
    let mut tools_missing = String::new();
    for t in ["patch", "cpio"] {
        if which::which(t).is_err() {
            tools_missing.push(' ');
            tools_missing.push_str(t);
        }
    }
    if tools_missing.is_empty() {
        echo("this host has them: run above");
    } else if which::which("podman").is_ok() {
        echo(&format!("missing here:{tools_missing}; running them in a container"));
        // the image's own Fedora; and the checkout as it is, not relabelled (:Z gave
        // the whole working tree a private SELinux label)
        let programs = strings(&[
            "-v",
            &format!("{rust_bin}:/opt/release-programs:ro"),
            "-e",
            "PULSAR_RUST_BIN=/opt/release-programs",
        ]);
        let out = in_fedora("python3 patch cpio", &["driver-check"], "", &repo, &tests, &programs, "FAIL: driver check tests")?;
        echo(&out);
        if skipped(&out) {
            return fail("FAIL: driver check tests skipped even with the tools installed");
        }
    } else {
        return fail(&format!("FAIL: the driver check tests need{tools_missing}, or podman to run them in a container"));
    }

    // The network speaker tests start a real PipeWire and WirePlumber, and skip
    // where those are missing, as on the build host and in the dev toolbox. They
    // always run here, in the image's own Fedora, so the WirePlumber running the
    // hooks is the one that ships. The container has no sound card and no mDNS.
    say("network speaker tests, with PipeWire and WirePlumber");
    if which::which("podman").is_ok() {
        let out = in_fedora(
            "python3 pipewire wireplumber pipewire-utils",
            &["network-sinks"],
            "",
            &repo,
            &tests,
            &[],
            "FAIL: network speaker tests",
        )?;
        echo(&out);
        if skipped(&out) {
            return fail("FAIL: network speaker tests skipped even with PipeWire installed");
        }
    } else {
        return fail("FAIL: the network speaker tests need podman to run them in a container");
    }

    // The tests that run glass.js and extension.js under node (through
    // tests/fixtures/shell-js.mjs), and the polkit rule's, skip where node is
    // missing: on the build host and in the gate's container, so until
    // 2026-11-30 they ran in no check at all, and f91bd69e shipped one failing.
    // Each program names them node::<case>, and they always run here, in the
    // image's own Fedora with its nodejs (every program, the node cases
    // alone); a skip there fails. The CLI goes in too: the files that run
    // it fail without it, their node cases with them.
    say("glass, theme extension and polkit rule tests, with node");
    if which::which("podman").is_ok() {
        let programs = strings(&[
            "-v",
            &format!("{rust_bin}:/opt/release-programs:ro"),
            "-e",
            "PULSAR_CLI=/opt/release-programs/pulsar",
        ]);
        let out = in_fedora("nodejs jq git python3", RUST_TESTS, RUST_NODE, &repo, &tests, &programs, "FAIL: node tests")?;
        echo(&out);
        let any_ran = out.split('\n').any(|l| l.starts_with("test ") && l.ends_with(" ... ok"));
        if skipped(&out) || !any_ran {
            return fail("FAIL: node tests skipped, or none ran, even with node installed");
        }
    } else {
        return fail("FAIL: the node tests need podman to run them in a container");
    }

    // On hosts without shellcheck (such as a stock Pulsar desktop), pulsar's
    // generated-shim shellcheck case skipped above; run it as nobody in the
    // image's own Fedora with ShellCheck installed.
    if !has_shellcheck {
        say("generated shim shellcheck test, with shellcheck");
        let fedora = fedora_version();
        let image = format!("registry.fedoraproject.org/fedora:{fedora}");
        ensure_image(&image)?;
        let script = "\n    dnf5 install -y -q --setopt=install_weak_deps=False --setopt=timeout=30 ShellCheck jq git-core util-linux >/dev/null &&\n    home=$(mktemp -d -p /var/tmp) && chown 65534:65534 \"$home\" &&\n    cd /opt/pulsar && setpriv --reuid=65534 --regid=65534 --clear-groups env HOME=\"$home\" TMPDIR=\"$home\" PULSAR_CLI=/opt/release-programs/pulsar PULSAR_TESTS_REPO=/opt/pulsar /opt/rust-tests/pulsar --show-output --test-threads=1 the_generated_shim_is_clean_posix_sh";
        let a = strings(&[
            "podman",
            "run",
            "--rm",
            "--pull=never",
            "--ulimit",
            "core=0",
            "--security-opt",
            "label=disable",
            "-v",
            &format!("{repo}:/opt/pulsar:ro"),
            "-v",
            &format!("{tests}:/opt/rust-tests:ro"),
            "-v",
            &format!("{rust_bin}:/opt/release-programs:ro"),
            &image,
            "bash",
            "-c",
            script,
        ]);
        let (c, raw) = proc::merged(NAME, &a)?;
        let out = String::from_utf8_lossy(&raw).trim_end_matches('\n').to_string();
        echo(&out);
        let any_ran = out.split('\n').any(|l| l.starts_with("test ") && l.ends_with(" ... ok"));
        if c != 0 || skipped(&out) || !any_ran {
            return fail("FAIL: shellcheck shim test failed, skipped, or did not run");
        }
    }

    // The CLI must behave on a machine that is not a Pulsar system: no bootc, no
    // rpm-ostree, no sched_ext. Asserted rather than assumed, because "works on
    // my laptop" is how the jq bug reached main. The CLI is this checkout's
    // build (the release programs').
    say("handle a non-Pulsar host without failing");
    must(&[cli.as_str(), "--version"])?;
    // each `pulsar ... | jq -e ...`: jq's failure, else pulsar's, ends check
    let piped = |a: &[&str], filter: &str| -> R<()> {
        match proc::pipe(NAME, a, &["jq", "-e", filter])? {
            0 => Ok(()),
            c => Err(Fail::Code(c)),
        }
    };
    piped(&[cli.as_str(), "doctor", "--json"], ".checks | length > 0")?;
    piped(&[cli.as_str(), "doctor", "--json"], "all(.checks[]; .summary | length > 0)")?;
    // report is what gets pasted from a machine that is misbehaving, so it has to
    // assemble whatever sources are missing -- here, most of them.
    piped(&[cli.as_str(), "report"], ".report.schema == 1 and (.units | type == \"object\")")?;
    echo("no manifest here, so this must exit nonzero without crashing:");
    // Pointed at a path that exists nowhere, because "here" is not always a
    // non-Pulsar host: run on an actual Pulsar machine, the bare command finds
    // the real /usr/share/pulsar/manifest.json and this check fails backwards.
    let mut manifest = Command::new(&cli);
    manifest.arg("manifest").env("PULSAR_MANIFEST", "/proc/no-such-manifest").stderr(Stdio::null());
    if proc::output(NAME, &mut manifest, None)?.code == 0 {
        return fail("pulsar manifest succeeded on a host with no manifest");
    }
    echo("ok");

    check_mobile(&repo)?;

    record_checked_tree(&repo);
    prune_target_caches(&target_root);

    say("all checks passed");
    Ok(0)
}

const DEFAULT_TARGET_MAX_GB: u64 = 8;
const CACHE_MAX_AGE: Duration = Duration::from_secs(7 * 24 * 3600);
const CACHE_RECENT_GRACE: Duration = Duration::from_secs(10 * 60);
const KEEP_PER_CRATE: usize = 2;

const MANAGED_CARGO_DIRS: &[&str] = &[
    "check-cargo",
    "check-pulsar-build",
    "release-programs/cargo",
    "rust-tests/cargo",
    "pulsar-gate/build",
    "pulsar-launch/build",
];

const MANAGED_BUILD_KEY_DIRS: &[&str] = &[
    "pulsar-launch",
    "pulsar-gate",
    "release-programs/builds",
    "rust-tests/builds",
];

/// Best-effort cache cleanup after a passing check run so Cargo's hashed
/// outputs under `rust/target/` cannot grow unbounded across weeks of edits.
/// Override the size cap in GiB with `PULSAR_TARGET_MAX_GB` (`0` disables).
fn prune_target_caches(target_root: &Path) {
    let max_gb = std::env::var("PULSAR_TARGET_MAX_GB")
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_TARGET_MAX_GB);
    let max_bytes = (max_gb > 0).then(|| max_gb.saturating_mul(1024 * 1024 * 1024));
    prune_target_caches_with(target_root, SystemTime::now(), CACHE_MAX_AGE, CACHE_RECENT_GRACE, KEEP_PER_CRATE, max_bytes);
}

pub fn prune_target_caches_with(
    target_root: &Path,
    now: SystemTime,
    max_age: Duration,
    recent_grace: Duration,
    keep_per_crate: usize,
    max_bytes: Option<u64>,
) {
    let age_of = |t: SystemTime| now.duration_since(t).unwrap_or(Duration::ZERO);

    // 1. Per-crate hash retention + age sweep in each managed Cargo target dir.
    for rel in MANAGED_CARGO_DIRS {
        let cdir = target_root.join(rel);
        if !cdir.is_dir() {
            continue;
        }
        for prof in ["debug", "release"] {
            let pdir = cdir.join(prof);
            if !pdir.is_dir() {
                continue;
            }
            // Cargo build-dir layout: build/<crate>/<hash>/
            if let Ok(crates) = std::fs::read_dir(pdir.join("build")) {
                for crate_e in crates.flatten() {
                    if !crate_e.file_type().is_ok_and(|t| t.is_dir()) {
                        continue;
                    }
                    let mut hashes: Vec<(PathBuf, SystemTime)> = std::fs::read_dir(crate_e.path())
                        .ok()
                        .into_iter()
                        .flatten()
                        .flatten()
                        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                        .map(|e| {
                            let p = e.path();
                            let m = shallow_newest_mtime(&p);
                            (p, m)
                        })
                        .collect();
                    hashes.sort_by(|a, b| b.1.cmp(&a.1));
                    for (idx, (path, mtime)) in hashes.into_iter().enumerate() {
                        let age = age_of(mtime);
                        if age < recent_grace {
                            continue;
                        }
                        if idx >= keep_per_crate || (idx > 0 && age > max_age) {
                            let _ = std::fs::remove_dir_all(path);
                        }
                    }
                }
            }
            // Incremental sessions: incremental/<crate-hash>/s-*
            if let Ok(inc) = std::fs::read_dir(pdir.join("incremental")) {
                for crate_e in inc.flatten() {
                    if !crate_e.file_type().is_ok_and(|t| t.is_dir()) {
                        continue;
                    }
                    let cpath = crate_e.path();
                    let cmtime = shallow_newest_mtime(&cpath);
                    let cage = age_of(cmtime);
                    if cage >= recent_grace && cage > max_age {
                        let _ = std::fs::remove_dir_all(&cpath);
                        continue;
                    }
                    let mut sessions: Vec<(PathBuf, SystemTime)> = std::fs::read_dir(&cpath)
                        .ok()
                        .into_iter()
                        .flatten()
                        .flatten()
                        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()) && e.file_name().to_string_lossy().starts_with("s-"))
                        .map(|e| {
                            let p = e.path();
                            let m = shallow_newest_mtime(&p);
                            (p, m)
                        })
                        .collect();
                    sessions.sort_by(|a, b| b.1.cmp(&a.1));
                    for (idx, (path, mtime)) in sessions.into_iter().enumerate() {
                        if idx >= keep_per_crate && age_of(mtime) >= recent_grace {
                            let _ = std::fs::remove_dir_all(path);
                        }
                    }
                }
            }
            // Stale hashed deps files and fingerprint entries older than max_age.
            if let Ok(deps) = std::fs::read_dir(pdir.join("deps")) {
                for e in deps.flatten() {
                    if let Ok(m) = e.metadata() {
                        if m.is_file() {
                            let mt = m.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                            let age = age_of(mt);
                            if age >= recent_grace && age > max_age {
                                let _ = std::fs::remove_file(e.path());
                            }
                        }
                    }
                }
            }
            if let Ok(fp) = std::fs::read_dir(pdir.join(".fingerprint")) {
                for e in fp.flatten() {
                    if e.file_type().is_ok_and(|t| t.is_dir()) {
                        let p = e.path();
                        let age = age_of(shallow_newest_mtime(&p));
                        if age >= recent_grace && age > max_age {
                            let _ = std::fs::remove_dir_all(p);
                        }
                    }
                }
            }
        }
    }

    // 2. Sweep old 16-hex hash-keyed binary dirs kept around from worktree runs.
    for rel in MANAGED_BUILD_KEY_DIRS {
        let dir = target_root.join(rel);
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        let mut keys: Vec<(PathBuf, SystemTime)> = rd
            .flatten()
            .filter(|e| {
                let name = e.file_name();
                let s = name.to_string_lossy();
                e.file_type().is_ok_and(|t| t.is_dir()) && s.len() == 16 && s.bytes().all(|b| b.is_ascii_hexdigit())
            })
            .map(|e| {
                let p = e.path();
                let m = shallow_newest_mtime(&p);
                (p, m)
            })
            .collect();
        keys.sort_by(|a, b| b.1.cmp(&a.1));
        for (idx, (path, mtime)) in keys.into_iter().enumerate() {
            let age = age_of(mtime);
            if idx == 0 || age < recent_grace {
                continue;
            }
            if age > max_age {
                let _ = std::fs::remove_dir_all(path);
            }
        }
    }

    // 3. Enforce hard size cap across managed Cargo caches.
    let Some(cap) = max_bytes else { return };
    let mut total: u64 = MANAGED_CARGO_DIRS.iter().map(|rel| dir_size(&target_root.join(rel))).sum();
    if total <= cap {
        return;
    }

    // First drop check incremental dirs (fastest to regenerate, often multi-GB).
    for rel in ["check-cargo", "check-pulsar-build"] {
        for prof in ["debug", "release"] {
            let inc = target_root.join(rel).join(prof).join("incremental");
            if inc.is_dir() {
                let sz = dir_size(&inc);
                if std::fs::remove_dir_all(&inc).is_ok() {
                    total = total.saturating_sub(sz);
                }
            }
        }
        if total <= cap {
            return;
        }
    }

    // Next evict oldest per-crate hash dirs older than recent_grace.
    let mut victims: Vec<(PathBuf, SystemTime, u64)> = Vec::new();
    for rel in MANAGED_CARGO_DIRS {
        for prof in ["debug", "release"] {
            let bdir = target_root.join(rel).join(prof).join("build");
            let Ok(crates) = std::fs::read_dir(&bdir) else { continue };
            for ce in crates.flatten() {
                if !ce.file_type().is_ok_and(|t| t.is_dir()) {
                    continue;
                }
                let Ok(hashes) = std::fs::read_dir(ce.path()) else { continue };
                for he in hashes.flatten() {
                    if !he.file_type().is_ok_and(|t| t.is_dir()) {
                        continue;
                    }
                    let p = he.path();
                    let mt = shallow_newest_mtime(&p);
                    if age_of(mt) >= recent_grace {
                        victims.push((p.clone(), mt, dir_size(&p)));
                    }
                }
            }
        }
    }
    victims.sort_by(|a, b| a.1.cmp(&b.1));
    for (path, _, sz) in victims {
        if total <= cap {
            return;
        }
        if std::fs::remove_dir_all(&path).is_ok() {
            total = total.saturating_sub(sz);
        }
    }

    // Last resort: clear check-cargo/check-pulsar-build test dirs (rebuilt next check).
    if total > cap {
        for rel in ["check-cargo", "check-pulsar-build"] {
            let d = target_root.join(rel).join("debug");
            if d.is_dir() {
                let sz = dir_size(&d);
                if std::fs::remove_dir_all(&d).is_ok() {
                    total = total.saturating_sub(sz);
                }
            }
            if total <= cap {
                return;
            }
        }
    }
}

fn shallow_newest_mtime(dir: &Path) -> SystemTime {
    let mut best = std::fs::metadata(dir).and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH);
    let bump = |best: &mut SystemTime, p: &Path| {
        if let Ok(mt) = std::fs::metadata(p).and_then(|m| m.modified()) {
            if mt > *best {
                *best = mt;
            }
        }
    };
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            bump(&mut best, &p);
            if e.file_name() == "out" && e.file_type().is_ok_and(|t| t.is_dir()) {
                if let Ok(ord) = std::fs::read_dir(&p) {
                    for oe in ord.flatten() {
                        bump(&mut best, &oe.path());
                    }
                }
            }
        }
    }
    best
}

fn dir_size(path: &Path) -> u64 {
    let Ok(meta) = std::fs::symlink_metadata(path) else { return 0 };
    if meta.file_type().is_symlink() {
        return 0;
    }
    if meta.is_file() {
        return meta.len();
    }
    let mut sum = 0u64;
    if let Ok(rd) = std::fs::read_dir(path) {
        for e in rd.flatten() {
            sum = sum.saturating_add(dir_size(&e.path()));
        }
    }
    sum
}

/// Mobile app static analysis and tests, pinned to the exact Flutter version in
/// `mobile/.flutter-version` (kept in lockstep with `.github/workflows/mobile-release.yml`).
/// Runs `dart analyze --fatal-infos --fatal-warnings` (same analyzer and
/// `analysis_options.yaml` as `flutter analyze`, without spawning the inotify-heavy
/// analysis server) and `flutter test --no-pub`.
fn check_mobile(repo: &str) -> R<()> {
    let mobile_dir = std::path::Path::new(repo).join("mobile");
    if !mobile_dir.join("pubspec.yaml").is_file() {
        return Ok(());
    }
    say("mobile app (dart analyze and flutter test)");
    let ver_path = mobile_dir.join(".flutter-version");
    let ver = std::fs::read_to_string(&ver_path)
        .map_err(|e| {
            warn(&format!("FAIL: cannot read {}: {e}", ver_path.display()));
            Fail::Code(1)
        })?
        .trim()
        .to_string();
    if ver.is_empty() {
        return fail("FAIL: mobile/.flutter-version is empty");
    }

    let workflow_path = std::path::Path::new(repo).join(".github/workflows/mobile-release.yml");
    if workflow_path.is_file() {
        let wf = std::fs::read_to_string(&workflow_path).unwrap_or_default();
        let needle = format!("FLUTTER_VERSION: \"{ver}\"");
        if !wf.contains(&needle) {
            return fail(&format!(
                "FAIL: .github/workflows/mobile-release.yml does not pin {needle} (must match mobile/.flutter-version)"
            ));
        }
    }

    let cache_root = std::env::var("XDG_CACHE_HOME")
        .ok()
        .filter(|s| !s.is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::var("HOME").ok().filter(|s| !s.is_empty()).map(|h| std::path::PathBuf::from(h).join(".cache")))
        .unwrap_or_else(|| std::path::PathBuf::from("/var/tmp"))
        .join("pulsar/flutter");
    let sdk_dir = cache_root.join(&ver);
    let pub_cache = cache_root.join("pub-cache");
    let flutter_bin = sdk_dir.join("bin/flutter");
    let dart_bin = sdk_dir.join("bin/cache/dart-sdk/bin/dart");

    if !flutter_bin.is_file() || !dart_bin.is_file() {
        echo(&format!("caching pinned Flutter {ver} SDK in {}", sdk_dir.display()));
        std::fs::create_dir_all(&cache_root).map_err(|e| {
            warn(&format!("FAIL: cannot create {}: {e}", cache_root.display()));
            Fail::Code(1)
        })?;
        let pid = std::process::id();
        let tmp_tar = cache_root.join(format!("{ver}.tar.xz.{pid}"));
        let tmp_dir = cache_root.join(format!("{ver}.tmp.{pid}"));
        let _ = std::fs::remove_file(&tmp_tar);
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir).map_err(|e| {
            warn(&format!("FAIL: cannot create {}: {e}", tmp_dir.display()));
            Fail::Code(1)
        })?;
        let url = format!("https://storage.googleapis.com/flutter_infra_release/releases/stable/linux/flutter_linux_{ver}-stable.tar.xz");
        let tmp_tar_s = tmp_tar.to_string_lossy().into_owned();
        let tmp_dir_s = tmp_dir.to_string_lossy().into_owned();
        // Download to a file first so curl retries never corrupt tar's stdin,
        // and extract with --no-same-owner so root builders do not leave
        // non-root UIDs that trip git's safe.directory check inside flutter.
        let rc = proc::call(
            NAME,
            &["curl", "-fsSL", "--retry", "5", "--retry-delay", "5", "-o", &tmp_tar_s, &url],
        )?;
        if rc != 0 {
            let _ = std::fs::remove_file(&tmp_tar);
            let _ = std::fs::remove_dir_all(&tmp_dir);
            return fail(&format!("FAIL: failed to download Flutter {ver} SDK from {url}"));
        }
        let rc = proc::call(
            NAME,
            &["tar", "-xJ", "--no-same-owner", "--strip-components=1", "-C", &tmp_dir_s, "-f", &tmp_tar_s],
        )?;
        let _ = std::fs::remove_file(&tmp_tar);
        if rc != 0 {
            let _ = std::fs::remove_dir_all(&tmp_dir);
            return fail(&format!("FAIL: failed to extract Flutter {ver} SDK from {url}"));
        }
        let _ = std::fs::remove_dir_all(&sdk_dir);
        std::fs::rename(&tmp_dir, &sdk_dir).map_err(|e| {
            let _ = std::fs::remove_dir_all(&tmp_dir);
            warn(&format!("FAIL: cannot place Flutter SDK at {}: {e}", sdk_dir.display()));
            Fail::Code(1)
        })?;
    }
    let _ = std::fs::create_dir_all(&pub_cache);

    let run_mobile = |bin: &std::path::Path, args: &[&str]| -> R<()> {
        let mut c = Command::new(bin);
        c.args(args)
            .current_dir(&mobile_dir)
            // Strip git hook vars (GIT_DIR etc. from pre-push) so flutter's
            // internal git calls inspect its own SDK repo, not this checkout.
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("GIT_PREFIX")
            .env("PUB_CACHE", &pub_cache)
            .env("FLUTTER_SUPPRESS_ANALYTICS", "true")
            .env("CI", "true")
            .env("BOT", "true")
            .env("GIT_CONFIG_COUNT", "1")
            .env("GIT_CONFIG_KEY_0", "safe.directory")
            .env("GIT_CONFIG_VALUE_0", "*")
            .stdin(Stdio::null());
        let status = c.status().map_err(|e| {
            warn(&format!("FAIL: failed to run {}: {e}", bin.display()));
            Fail::Code(1)
        })?;
        if !status.success() {
            return Err(Fail::Code(status.code().unwrap_or(1)));
        }
        Ok(())
    };

    run_mobile(&flutter_bin, &["pub", "get"])?;
    run_mobile(&dart_bin, &["analyze", "--fatal-infos", "--fatal-warnings"])?;
    run_mobile(&flutter_bin, &["test", "--no-pub"])?;
    Ok(())
}

/// A command's status and its output less trailing newlines (its errors go
/// where ours do).
fn capture(argv: &[&str]) -> R<(i32, String)> {
    let mut c = proc::command(argv);
    c.stdout(Stdio::piped());
    let d = proc::output(NAME, &mut c, None)?;
    Ok((d.code, String::from_utf8_lossy(&d.out).trim_end_matches('\n').to_string()))
}
