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
//! Requires: shellcheck, jq, xmllint (libxml2), python3. Text the
//! original's head, tr, sed and grep handled is handled here.
//! (Port of scripts/check.sh.)

use crate::sh::{self, capture, e, echo, here, run_io, warn, Io, Sh, Stop};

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
    "publish",
    "publish-stage",
    "pulsar",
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
    sh::put(false, format!("\n==> {s}\n").as_bytes());
}

/// Every script the repo tracks, found rather than listed: a .sh or .py, or
/// a file whose #! line names a shell or python. The lists this replaced
/// missed each new script until someone added it (2026-11-30: the installer
/// VM scripts, fourteen Python fixtures and tools, never checked). What is
/// in the image matters most: a syntax error in a greenboot check is a red
/// boot on every machine that pulls it, in the signer a nightly that cannot
/// sign, in the theme engine a desktop that stays stock.
/// `kind` is "sh" or "py"; the paths are relative to the checkout.
pub fn tracked(kind: &str) -> Vec<String> {
    tracked_in(".", kind)
}

/// tracked() of the checkout at `dir` (git runs there; "." is where the
/// script runs it, with no -C).
pub fn tracked_in(dir: &str, kind: &str) -> Vec<String> {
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
    let (_, listing) = run_io(NAME, &argv, None, Io::Piped, Io::Inherit, &[]);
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
        // head -c 200 | head -n 1 | tr -d '\0', less trailing newlines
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
    out
}

/// `pulsar-gate tracked sh|py [DIR]`: tracked() of the checkout at DIR
/// (else here), each path NUL-terminated, as check.sh's function printed
/// them (rust/pulsar-tests's pulsar.rs runs it on a checkout of its own).
pub fn tracked_main(argv: &[String]) -> i32 {
    let (kind, dir) = match argv {
        [k] => (k.as_str(), "."),
        [k, d] => (k.as_str(), d.as_str()),
        _ => ("", "."),
    };
    if kind != "sh" && kind != "py" {
        crate::say_err("usage: pulsar-gate tracked sh|py [DIR]");
        return 2;
    }
    let mut out = Vec::new();
    for f in tracked_in(dir, kind) {
        out.extend_from_slice(f.as_bytes());
        out.push(0);
    }
    sh::put(false, &out);
    0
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

pub fn main(_argv: &[String]) -> i32 {
    sh::catch_fatal();
    let mut homes: Vec<String> = Vec::new();
    let r = body(&mut homes);
    // trap 'rm -rf "${homes[@]}"' EXIT
    for h in &homes {
        let _ = std::fs::remove_dir_all(h);
    }
    sh::end(r)
}

/// sed -n 's/^ARG FEDORA_VERSION=//p' Containerfile | head -n 1
fn fedora_version() -> String {
    let t = std::fs::read("Containerfile").unwrap_or_default();
    String::from_utf8_lossy(&t)
        .split('\n')
        .find_map(|l| l.strip_prefix("ARG FEDORA_VERSION=").map(str::to_string))
        .unwrap_or_default()
}

/// Rust tests run in the image's own Fedora, with the packages they need:
/// each of `progs` from this checkout's build of rust/pulsar-tests (at
/// /opt/rust-tests) with `args` after it (--show-output first, so a
/// passing case's skip line is printed), the checkout at /opt/pulsar; its
/// output, or the failure.
/// `extra`: podman options before the image (the release programs).
fn in_fedora(packages: &str, progs: &[&str], args: &str, repo: &str, tests: &str, extra: &[String], fail: &str) -> Sh<String> {
    let fedora = fedora_version();
    let progs = progs.join(" ");
    let script = format!(
        "\n    dnf5 install -y -q {packages} >/dev/null &&\n    cd /opt/pulsar && rc=0 &&\n    for p in {progs}; do\n      TMPDIR=/var/tmp PULSAR_TESTS_REPO=/opt/pulsar \"/opt/rust-tests/${{p}}\" --show-output --test-threads=1 {args} || rc=1\n    done &&\n    exit \"${{rc}}\""
    );
    let mut a = sh::strings(&[
        "podman",
        "run",
        "--rm",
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
    a.extend(sh::strings(&[&format!("registry.fedoraproject.org/fedora:{fedora}"), "bash", "-c", &script]));
    let (c, out) = sh::capture_both(NAME, &a, false);
    sh::check()?;
    let out = sh::chomp(&out);
    if c != 0 {
        sh::put(false, &here(&out));
        warn(fail);
        return Err(Stop::Exit(1));
    }
    Ok(out)
}

/// A line of a Rust test's output that says a case skipped.
fn skipped(out: &str) -> bool {
    out.split('\n').any(|l| l.starts_with(RUST_SKIP_MARK))
}

fn body(homes: &mut Vec<String>) -> Sh<i32> {
    let repo = crate::default_repo();
    if std::env::set_current_dir(&repo).is_err() {
        warn(&format!("{NAME}: cd: {repo}: No such file or directory"));
        return Err(Stop::Exit(1));
    }

    for tool in ["shellcheck", "jq", "xmllint", "python3"] {
        if !sh::command_v(tool) {
            warn(&format!("missing: {tool}"));
            return Err(Stop::Exit(2));
        }
    }

    say("shellcheck");
    // profile.d's is checked as bash below. (The CLI is Rust: rust/pulsar-cli,
    // since its bash, cli/pulsar and cli/lib, went in 2026-12.)
    let shells: Vec<String> =
        tracked("sh").into_iter().filter(|f| f != "system_files/etc/profile.d/pulsar-agents.sh").collect();
    sh::check()?;
    if shells.len() <= SHELL_FLOOR {
        warn(&format!("FAIL: found only {} shell scripts; is this a checkout?", shells.len()));
        return Err(Stop::Exit(1));
    }
    let mut a = vec!["shellcheck".to_string()];
    a.extend(shells.iter().cloned());
    e(sh::run(NAME, &a))?;
    // Login shells source this one; its bash-only half runs only after its own
    // BASH_VERSION check, so it is checked as bash.
    e(sh::run(NAME, &["shellcheck", "-s", "bash", "system_files/etc/profile.d/pulsar-agents.sh"]))?;
    echo(&format!("shellcheck: {} scripts, clean", shells.len()));

    say("compile-check the Python");
    let pys = tracked("py");
    sh::check()?;
    // a floor that says "this is no checkout", not how many there are: the
    // Python is going as it is ported (on 2026-12-03 the signer, the art
    // and theme tools, the bash CLI's safe_fs.py and the test-side Python
    // went)
    if pys.len() <= PY_FLOOR {
        warn(&format!("FAIL: found only {} Python files; is this a checkout?", pys.len()));
        return Err(Stop::Exit(1));
    }
    let script = "import sys\nfor f in sys.argv[1:]:\n    compile(open(f, encoding=\"utf-8\").read(), f, \"exec\")\n";
    let mut a = vec!["python3".to_string(), "-".to_string()];
    a.extend(pys.iter().cloned());
    e(run_io(NAME, &a, Some(script.as_bytes()), Io::Inherit, Io::Inherit, &[]).0)?;
    echo(&format!("python: {} files compile", pys.len()));

    // The shell inside RUN instructions is shell too, and it is the most
    // expensive place to have a syntax error: a quote left open by a missing
    // line continuation costs a full image build to discover, which is exactly
    // how it reached main once.
    say("shellcheck the Containerfile RUN bodies");
    e(sh::run(
        NAME,
        &["./scripts/lint-containerfile.sh", "Containerfile", "Containerfile.nvidia", "Containerfile.installer"],
    ))?;

    // Under pipefail, `printf '%s\n' "$x" | grep -q` can answer "no" when the
    // answer is yes: grep -q exits on its first match, bash's printf writes a line
    // at a time, and a printf still writing dies of SIGPIPE, which pipefail
    // reports. It takes printf being preempted mid-list, which is why it failed
    // one nightly (2026-10-07) and not every one. Text already in a variable is
    // searched with a here-string; this keeps it that way.
    say("no printf or echo piped into grep -q");
    let hit = sh::run(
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
    );
    sh::check()?;
    if hit == 0 {
        warn("FAIL: search the text with a here-string instead: grep -q ... <<<\"$x\"");
        return Err(Stop::Exit(1));
    }
    echo("printf into grep -q: none");

    // A malformed XML file fails SILENTLY at the consumer. A stray double hyphen
    // inside a comment in pulsar.xml made gnome-control-center drop the file
    // whole, so the Appearance panel showed no Pulsar wallpapers while all eight
    // PNGs sat correctly installed -- and nothing anywhere logged a reason. SVGs
    // are XML too, and a broken mark is just a missing icon.
    say("XML and SVG are well-formed");
    let (_, found) = run_io(
        NAME,
        &[
            "find",
            "system_files",
            "system_files.nvidia",
            "system_files.installer",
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
        None,
        Io::Piped,
        Io::Null,
        &[],
    );
    sh::check()?;
    let mut n = 0;
    let found = String::from_utf8_lossy(&found).into_owned();
    for f in found.split_inclusive('\n') {
        let f = f.strip_suffix('\n').unwrap_or(f).trim_matches(|c| c == ' ' || c == '\t');
        e(sh::run(NAME, &["xmllint", "--noout", f]))?;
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
        let (c, b) = capture(NAME, &["scripts/release-programs"], Io::Inherit);
        sh::check()?;
        if c != 0 {
            warn("FAIL: the release scripts' tests need this checkout's programs (above)");
            return Err(Stop::Exit(1));
        }
        rust_bin = b;
    }
    echo(&format!("release programs: {rust_bin}"));
    let cli = format!("{rust_bin}/pulsar");

    // The repository's tests (rust/pulsar-tests), built the same way and
    // kept under the same key: scripts/rust-tests prints the
    // folder, built first in the toolchain if it isn't there. root-check
    // runs its Rust rows from the build this makes in its clone.
    // PULSAR_RUST_TESTS names a build the caller made instead.
    say("the Rust tests");
    let mut tests = std::env::var("PULSAR_RUST_TESTS").unwrap_or_default();
    if tests.is_empty() {
        let (c, b) = capture(NAME, &["scripts/rust-tests"], Io::Inherit);
        sh::check()?;
        if c != 0 {
            warn("FAIL: the Rust tests (rust/pulsar-tests) did not build (above)");
            return Err(Stop::Exit(1));
        }
        tests = b;
    }
    for p in RUST_TESTS {
        if !sh::executable(&format!("{tests}/{p}")) {
            warn(&format!("FAIL: the Rust tests' build has no {p} ({tests})"));
            return Err(Stop::Exit(1));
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
    let suite = |homes: &mut Vec<String>, under: &[&str]| -> Sh<i32> {
        let (c, home) = capture(NAME, &["mktemp", "-d", "-p", "/var/tmp"], Io::Inherit);
        e(c)?;
        homes.push(home.clone());
        // run under setpriv, it is nobody's home
        if !under.is_empty() {
            e(sh::run(NAME, &["chown", "65534:65534", &home]))?;
        }
        let path = std::env::var("PATH").unwrap_or_default();
        let lang = std::env::var("LANG").ok().filter(|l| !l.is_empty()).unwrap_or_else(|| "C.UTF-8".into());
        let mut a: Vec<String> = sh::strings(under);
        a.extend(sh::strings(&[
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
            b.extend(sh::strings(&[
                &format!("{tests}/{p}"),
                &format!("--test-threads={}", RUST_THREADS),
                "--skip",
                RUST_NODE,
            ]));
            let c = sh::run(NAME, &b);
            sh::check()?;
            if c != 0 {
                failed.push(*p);
            }
        }
        if !failed.is_empty() {
            warn(&format!("FAIL: Rust tests: {}", failed.join(" ")));
            return Err(Stop::Exit(1));
        }
        Ok(0)
    };
    suite(homes, &[])?;

    // The build host runs this as root, and a test of a user session skips as
    // root: agent add refuses root, and a refusal only a normal user meets can't
    // be seen by one who isn't. That was 59 tests skipping every night, the
    // whole agent sandbox among them, guarding nothing. So as root the suite
    // runs again as nobody.
    let (_, uid) = capture(NAME, &["id", "-u"], Io::Inherit);
    sh::check()?;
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
        if !sh::command_v(t) {
            tools_missing.push(' ');
            tools_missing.push_str(t);
        }
    }
    if tools_missing.is_empty() {
        echo("this host has them: run above");
    } else if sh::command_v("podman") {
        echo(&format!("missing here:{tools_missing}; running them in a container"));
        // the image's own Fedora; and the checkout as it is, not relabelled (:Z gave
        // the whole working tree a private SELinux label)
        let programs = sh::strings(&[
            "-v",
            &format!("{rust_bin}:/opt/release-programs:ro"),
            "-e",
            "PULSAR_RUST_BIN=/opt/release-programs",
        ]);
        let out = in_fedora("python3 patch cpio", &["driver-check"], "", &repo, &tests, &programs, "FAIL: driver check tests")?;
        sh::put(false, &here(&out));
        if skipped(&out) {
            warn("FAIL: driver check tests skipped even with the tools installed");
            return Err(Stop::Exit(1));
        }
    } else {
        warn(&format!("FAIL: the driver check tests need{tools_missing}, or podman to run them in a container"));
        return Err(Stop::Exit(1));
    }

    // The network speaker tests start a real PipeWire and WirePlumber, and skip
    // where those are missing, as on the build host and in the dev toolbox. They
    // always run here, in the image's own Fedora, so the WirePlumber running the
    // hooks is the one that ships. The container has no sound card and no mDNS.
    say("network speaker tests, with PipeWire and WirePlumber");
    if sh::command_v("podman") {
        let out = in_fedora(
            "python3 pipewire wireplumber pipewire-utils",
            &["network-sinks"],
            "",
            &repo,
            &tests,
            &[],
            "FAIL: network speaker tests",
        )?;
        sh::put(false, &here(&out));
        if skipped(&out) {
            warn("FAIL: network speaker tests skipped even with PipeWire installed");
            return Err(Stop::Exit(1));
        }
    } else {
        warn("FAIL: the network speaker tests need podman to run them in a container");
        return Err(Stop::Exit(1));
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
    if sh::command_v("podman") {
        let programs = sh::strings(&[
            "-v",
            &format!("{rust_bin}:/opt/release-programs:ro"),
            "-e",
            "PULSAR_CLI=/opt/release-programs/pulsar",
        ]);
        let out = in_fedora("nodejs jq git python3", RUST_TESTS, RUST_NODE, &repo, &tests, &programs, "FAIL: node tests")?;
        sh::put(false, &here(&out));
        let any_ran = out.split('\n').any(|l| l.starts_with("test ") && l.ends_with(" ... ok"));
        if skipped(&out) || !any_ran {
            warn("FAIL: node tests skipped, or none ran, even with node installed");
            return Err(Stop::Exit(1));
        }
    } else {
        warn("FAIL: the node tests need podman to run them in a container");
        return Err(Stop::Exit(1));
    }

    // The CLI must behave on a machine that is not a Pulsar system: no bootc, no
    // rpm-ostree, no sched_ext. Asserted rather than assumed, because "works on
    // my laptop" is how the jq bug reached main. The CLI is this checkout's
    // build (the release programs').
    say("degrade honestly on a non-Pulsar host");
    e(sh::run(NAME, &[cli.as_str(), "--version"]))?;
    e(sh::pipe(NAME, &[cli.as_str(), "doctor", "--json"], &["jq", "-e", ".checks | length > 0"], Io::Null, Io::Inherit).0)?;
    e(sh::pipe(
        NAME,
        &[cli.as_str(), "doctor", "--json"],
        &["jq", "-e", "all(.checks[]; .summary | length > 0)"],
        Io::Null,
        Io::Inherit,
    )
    .0)?;
    // report is what gets pasted from a machine that is misbehaving, so it has to
    // assemble whatever sources are missing -- here, most of them.
    e(sh::pipe(
        NAME,
        &[cli.as_str(), "report"],
        &["jq", "-e", ".report.schema == 1 and (.units | type == \"object\")"],
        Io::Null,
        Io::Inherit,
    )
    .0)?;
    echo("no manifest here, so this must fail cleanly rather than crash:");
    // Pointed at a path that exists nowhere, because "here" is not always a
    // non-Pulsar host: run on an actual Pulsar machine, the bare command finds
    // the real /usr/share/pulsar/manifest.json and this check fails backwards.
    let (c, _) = run_io(
        NAME,
        &[cli.as_str(), "manifest"],
        None,
        Io::Inherit,
        Io::Null,
        &[("PULSAR_MANIFEST", "/proc/no-such-manifest")],
    );
    sh::check()?;
    if c == 0 {
        warn("pulsar manifest succeeded on a host with no manifest");
        return Err(Stop::Exit(1));
    }
    echo("ok");

    say("all checks passed");
    Ok(0)
}

#[cfg(test)]
mod tests {
    /// pulsar.bats "check.sh finds every script a checkout tracks: by .sh
    /// and .py, by a #! naming a shell or python, and nothing else", against
    /// tracked() itself (the bats case cuts the function out of check.sh's
    /// text, which the port has none of)
    #[test]
    fn tracked_finds_every_script() {
        if !crate::sh::command_v("git") {
            eprintln!("skip: no git");
            return;
        }
        let t = std::env::temp_dir().join(format!("pulsar-gate-tracked.{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&t);
        for d in ["scripts", "tests", "system_files/usr/libexec"] {
            std::fs::create_dir_all(t.join(d)).unwrap();
        }
        let w = |p: &str, s: &str| std::fs::write(t.join(p), s).unwrap();
        w("scripts/new-tool", "#!/usr/bin/env bash\necho\n");
        w("system_files/usr/libexec/helper", "#!/bin/sh\necho\n");
        w("tests/frag.sh", "echo\n");
        w("scripts/pulsar-thing", "#!/usr/bin/python3\n");
        w("scripts/mod.py", "x = 1\n");
        w("scripts/tool.mjs", "#!/usr/bin/env node\n");
        w("tests/a.bats", "#!/usr/bin/env bats\n");
        w("scripts/README", "plain text\n");
        std::os::unix::fs::symlink("new-tool", t.join("scripts/link")).unwrap();
        let git = |args: &[&str]| {
            std::process::Command::new("git").arg("-C").arg(&t).args(args).env("GIT_CONFIG_GLOBAL", "/dev/null").output().unwrap()
        };
        git(&["init", "-q"]);
        git(&["add", "-A"]);
        let dir = t.to_string_lossy().into_owned();
        let mut sh = super::tracked_in(&dir, "sh");
        let mut py = super::tracked_in(&dir, "py");
        sh.sort();
        py.sort();
        let _ = std::fs::remove_dir_all(&t);
        assert_eq!(sh, ["scripts/new-tool", "system_files/usr/libexec/helper", "tests/frag.sh"]);
        assert_eq!(py, ["scripts/mod.py", "scripts/pulsar-thing"]);
    }
}
