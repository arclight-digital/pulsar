//! root-check -- check.sh for one commit, in a container shaped like the
//! nightly's builder, before that commit goes to main.
//!
//!   pulsar-gate root-check            check HEAD
//!   pulsar-gate root-check <commit>   check that commit
//!
//! This is the gate scripts/hooks/pre-push reads. It used to be
//! builder-check.sh, which boots a real builder for every check; each one bills
//! a full hour of a dedicated 8-core instance however short the check, and in
//! November that came to 116 builders and $27.66 (2026-11-26). So the check
//! runs here, as close to the builder as a container gets:
//!
//!   - the commit itself, cloned into a fresh directory: never the working
//!   tree, whose uncommitted changes the record would not describe
//!   - root, on Fedora 44 with the tools the builder has
//!   - 8 CPUs and 16 GB, like the builder's plan, so bats runs as many jobs as
//!   it does there and runs out of memory where it would
//!   - /tmp in RAM, 7.7 GB of it, like the builder's tmpfs (2026-10-12 filled
//!   it, and nothing else showed that)
//!   - the steps check.sh runs in containers of their own (the driver check's
//!   tests, the network speaker tests, the node tests) run too, through this
//!   machine's podman, so a pass covers them
//!
//! What it still is not: a VM with real loop devices and the night's exported
//! environment (see builder-check for the failures only the builder found).
//! The nightly runs check.sh on a builder every night and still catches those.
//!
//! The container's image is built once and rebuilt when its Containerfile
//! changes or it is a week old (for Fedora's updates). A pass is recorded as
//! "<sha> passed <date> root-check" in the common git dir's local-checks.
//!
//! The gate's own tools (changed-steps, run-step, signer-check, assemble,
//! userland-fingerprint) are the commit's scripts/ copies where it still has
//! them, as the original runs them; otherwise this program's subcommands.
//! Text the original cut, grep, sed, awk, head, tail, wc and tr handled is
//! handled here; sha256sum is sha2.
//!
//! Exit 0 passed, 1 failed, 2 could not run the check at all.
//! (Port of scripts/root-check.sh.)

use sha2::{Digest, Sha256};
use std::process::Command;

use crate::sh::{self, capture, e, echo, here, run_io, warn, Io, Sh, Stop};

const NAME: &str = "root-check";
const IMAGE: &str = "localhost/pulsar-root-check:44";
const CPUS: &str = "8";
const MEMORY: &str = "16g";
const TMPFS: &str = "7700m";

/// The script the container's bash runs, word for word.
pub const SHAPE: &str = r#"
    set -eu
    exec taskset -c "0-$((CPUS - 1))" bash -c "
      set -eu
      [ \"\$(nproc)\" -eq ${CPUS} ] || { echo \"shape: nproc is \$(nproc), not ${CPUS}\" >&2; exit 2; }
      [ \"\$(cat /sys/fs/cgroup/memory.max)\" != max ] || { echo \"shape: no memory limit\" >&2; exit 2; }
      [ \"\$(stat -f -c %T /tmp)\" = tmpfs ] || { echo \"shape: /tmp is not in RAM\" >&2; exit 2; }
      podman version --format \"{{.Server.Version}}\" >/dev/null || { echo \"shape: podman unreachable\" >&2; exit 2; }
      echo \"shape: nproc \$(nproc), memory.max \$(cat /sys/fs/cgroup/memory.max), /tmp \$(df -h --output=size /tmp | tail -n 1 | tr -d \" \"), podman reachable\"
      ./scripts/check.sh
    ""#;

/// Tests of Rust programs that need what the crates' own tests stand in
/// for (see the comment where they run). Each line: the file, the variable
/// that names the program, where this commit's userland has it, how the
/// result is judged, and a filter (. for all). A file is a bats file, run
/// by bats with the filter as its -f, or one of rust/pulsar-tests's,
/// tests/<name>.rs: its test program, this commit's build of it
/// (scripts/rust-tests), runs in bats' place, the filter a regex on its
/// cases' names (the last part, past any `module::`), the cases it picks
/// passed to libtest by their exact names (rust_rows). A file that runs
/// several programs names them all, the variables and the paths each
/// joined by commas, in the same order; each program goes in beside the
/// others, so one that runs another from its own folder finds this
/// commit's. A file that runs the CLI (`pulsar`, rust/pulsar-cli) names it
/// on every line it has: its setup fails without PULSAR_CLI, as there is no
/// other CLI to fall back on.
///
///   alone  every case passes; a skip fails it like a failure. (A Rust
///          test's skip is a line its pulsar_tests::skip() prints,
///          RUST_SKIP_MARK and the case's name: libtest counts it passed.)
///   gtk    as alone, under a headless display: the file loads GTK
///          (theme.bats parses gtk.css with it), or runs a program that
///          does (the welcome, which must stamp and leave before GTK
///          starts, and would crash there with no display).
///   cli    as gtk, but a case the published image fails whatever CLI runs
///          it, one of CLI_KNOWN_FAILS by its exact name, is listed rather
///          than failed, and so is one it skips whatever runs it, one of
///          CLI_KNOWN_SKIPS. Any other skip fails, and any other failure.
pub const REAL_TESTS: &str = "tests/agent-gate.bats PULSAR_AGENT_GATE usr/libexec/pulsar/pulsar-agent-gate alone .
tests/rpm-sbom.bats PULSAR_RPM_SBOM usr/libexec/pulsar/rpm-sbom alone .
tests/install-disk.bats PULSAR_INSTALL_DISK usr/libexec/pulsar/pulsar-install-disk alone .
tests/theme.bats PULSAR_THEME,PULSAR_CLI,PULSAR_STOCK_STATES,PULSAR_SHEET_FILTER_CHECK,PULSAR_GTK_CSS_PARSE usr/libexec/pulsar/pulsar-theme,usr/bin/pulsar,usr/libexec/pulsar-test/stock-states,usr/libexec/pulsar-test/sheet-filter-check,usr/libexec/pulsar-test/gtk-css-parse gtk .
tests/welcome.bats PULSAR_THEME,PULSAR_WELCOME,PULSAR_WHATS_NEW usr/libexec/pulsar/pulsar-theme,usr/libexec/pulsar/pulsar-welcome,usr/libexec/pulsar/pulsar_whats_new gtk .
tests/desktop-commands.bats PULSAR_SCREEN,PULSAR_MENU,PULSAR_CLI usr/libexec/pulsar/pulsar-screen,usr/libexec/pulsar/pulsar-menu,usr/bin/pulsar gtk .
tests/agents-app.bats PULSAR_AGENTS usr/libexec/pulsar/pulsar-agents gtk .
tests/installer-app.bats PULSAR_INSTALLER usr/libexec/pulsar/pulsar-installer gtk .
tests/gg.bats PULSAR_GG,PULSAR_GGM,PULSAR_CLI usr/bin/gg,usr/bin/ggm,usr/bin/pulsar alone ^ggm?:
tests/pulsar.bats PULSAR_CLI usr/bin/pulsar cli .
tests/greenboot.bats PULSAR_GREENBOOT_GRAPHICAL,PULSAR_GREENBOOT_NETWORK usr/lib/greenboot/check/required.d/10-graphical-target,usr/lib/greenboot/check/wanted.d/30-network alone .
tests/scheduler-default.bats PULSAR_GREENBOOT_SCX,PULSAR_CLI usr/lib/greenboot/check/wanted.d/20-scx-scheduler,usr/bin/pulsar alone ^greenboot:
rust/pulsar-tests/tests/agent-gate.rs PULSAR_AGENT_GATE usr/libexec/pulsar/pulsar-agent-gate alone .
rust/pulsar-tests/tests/rpm-sbom.rs PULSAR_RPM_SBOM usr/libexec/pulsar/rpm-sbom alone .
rust/pulsar-tests/tests/install-disk.rs PULSAR_INSTALL_DISK usr/libexec/pulsar/pulsar-install-disk alone .
rust/pulsar-tests/tests/theme.rs PULSAR_THEME,PULSAR_CLI,PULSAR_STOCK_STATES,PULSAR_SHEET_FILTER_CHECK,PULSAR_GTK_CSS_PARSE usr/libexec/pulsar/pulsar-theme,usr/bin/pulsar,usr/libexec/pulsar-test/stock-states,usr/libexec/pulsar-test/sheet-filter-check,usr/libexec/pulsar-test/gtk-css-parse gtk .
rust/pulsar-tests/tests/welcome.rs PULSAR_THEME,PULSAR_WELCOME,PULSAR_WHATS_NEW usr/libexec/pulsar/pulsar-theme,usr/libexec/pulsar/pulsar-welcome,usr/libexec/pulsar/pulsar_whats_new gtk .
rust/pulsar-tests/tests/desktop-commands.rs PULSAR_SCREEN,PULSAR_MENU,PULSAR_CLI usr/libexec/pulsar/pulsar-screen,usr/libexec/pulsar/pulsar-menu,usr/bin/pulsar gtk .
rust/pulsar-tests/tests/agents-app.rs PULSAR_AGENTS usr/libexec/pulsar/pulsar-agents gtk .
rust/pulsar-tests/tests/installer-app.rs PULSAR_INSTALLER usr/libexec/pulsar/pulsar-installer gtk .
rust/pulsar-tests/tests/gg.rs PULSAR_GG,PULSAR_GGM,PULSAR_CLI usr/bin/gg,usr/bin/ggm,usr/bin/pulsar alone ^ggm?_
rust/pulsar-tests/tests/pulsar.rs PULSAR_CLI usr/bin/pulsar cli .
rust/pulsar-tests/tests/greenboot.rs PULSAR_GREENBOOT_GRAPHICAL,PULSAR_GREENBOOT_NETWORK usr/lib/greenboot/check/required.d/10-graphical-target,usr/lib/greenboot/check/wanted.d/30-network alone .
rust/pulsar-tests/tests/scheduler-default.rs PULSAR_GREENBOOT_SCX,PULSAR_CLI usr/lib/greenboot/check/wanted.d/20-scx-scheduler,usr/bin/pulsar alone ^greenboot_";

/// The CLI's files load GTK here and there (Settings' Agents page, glass's
/// gtk.css parse), and GTK with no display crashes: on 2026-12-02 runs of
/// them in the published image left python segfaults in the host's crash
/// records. So a gtk or cli line's run gets a display: a private headless
/// mutter on buses of its own, in the container's own /tmp. Its socket is
/// named by its full path, which a test that moves XDG_RUNTIME_DIR doesn't
/// lose. The container's bash runs this, word for word, with the bats
/// command line as its arguments.
pub const REAL_HEADLESS: &str = r#"rt=/tmp/real-headless
mkdir -m 700 "${rt}" || exit 125
dbus-daemon --session --address="unix:path=${rt}/system_bus" --fork --nopidfile >/dev/null || exit 125
XDG_RUNTIME_DIR="${rt}" DBUS_SYSTEM_BUS_ADDRESS="unix:path=${rt}/system_bus" NO_AT_BRIDGE=1 \
  dbus-run-session -- mutter --headless --wayland --no-x11 --virtual-monitor 1280x800 > "${rt}/mutter.log" 2>&1 &
for _ in $(seq 100); do [ -S "${rt}/wayland-0" ] && break; sleep 0.1; done
[ -S "${rt}/wayland-0" ] || { echo "no headless display:"; cat "${rt}/mutter.log"; exit 125; }
WAYLAND_DISPLAY="${rt}/wayland-0" GDK_BACKEND=wayland GSK_RENDERER=cairo NO_AT_BRIDGE=1 "$@""#;

/// bash's word for a child a signal killed, where a failing case shows it
const CRASHED: &str = "[0-9]+ (Segmentation fault|Aborted|Bus error|Illegal instruction|Floating point exception)";

/// `$(awk ... {print $N})` read back a line at a time: the values one a
/// line, less the trailing empty lines $(...) strips (an empty one before
/// a value stays, as it does there)
fn sub_lines<S: AsRef<str>>(values: &[S]) -> Vec<String> {
    let joined = values.iter().map(|v| v.as_ref()).collect::<Vec<_>>().join("\n");
    let kept = joined.trim_end_matches('\n');
    if kept.is_empty() {
        Vec::new()
    } else {
        kept.split('\n').map(String::from).collect()
    }
}

/// The cases of a cli line (tests/pulsar.bats) the published image skips
/// whatever CLI runs them, by their exact names: listed, not failed. Each
/// skipped in ceb65688's run in the published image of 2026-12-02, front
/// and bash alike: a check only root can make (the gate runs as nobody),
/// shellcheck (not in the image), and the agents box's shim (inside a
/// container it runs the agent directly).
pub const CLI_KNOWN_SKIPS: &[&str] = &[
    "setup recipes refuse to run as root",
    "the generated shim is clean POSIX sh",
    "an agent run in the box gets its session's variables, which toolbox doesn't forward: the turn mark and the scratch folder; not the pane's tty, which isn't in the box",
];

/// The cases of a cli line (tests/pulsar.bats) the published image fails
/// whatever CLI runs them, by their exact names: listed, not failed. Each
/// failed in ceb65688's run of the front beside the bash it then handed to,
/// in the published image of 2026-12-02, and in the bash's alone before it.
/// Each runs a whole `pulsar doctor`, which in the image fails another of
/// its checks on the container itself. (The Agents app's attach view, which
/// failed there too, wanted a TERM the container lacks: its case now gives
/// its terminal the app's.)
pub const CLI_KNOWN_FAILS: &[&str] = &[
    "doctor: gamemode never fails the exit code, it only warns",
    "doctor: mangohud never fails the exit code, it only warns",
    "doctor: flatpak-gl never fails the exit code, it only warns",
];

/// CLI_KNOWN_SKIPS by the Rust names of pulsar.bats's cases
/// (rust/pulsar-tests/tests/pulsar.rs and its modules): the cases a cli
/// line of the Rust file lists, not fails, when they skip.
pub const RUST_CLI_KNOWN_SKIPS: &[&str] = &[
    "setup_recipes_refuse_to_run_as_root",
    "the_generated_shim_is_clean_posix_sh",
    "an_agent_run_in_the_box_gets_its_sessions_variables_which_toolbox_doesnt_forward_the_turn_mark_and_the_scratch_folder_not_the_panes_tty_which_isnt_in_the_box",
];

/// CLI_KNOWN_FAILS by their Rust names: listed, not failed, when they fail.
/// (The Rust cases give `pulsar doctor` stand-ins for every tool on their
/// PATH, so the container's own state doesn't reach them: they pass.)
pub const RUST_CLI_KNOWN_FAILS: &[&str] = &[
    "doctor_gamemode_never_fails_the_exit_code_it_only_warns",
    "doctor_mangohud_never_fails_the_exit_code_it_only_warns",
    "doctor_flatpak_gl_never_fails_the_exit_code_it_only_warns",
];

/// What a Rust test's skip prints, the case's name after it (rust/pulsar-
/// tests/src/lib.rs, SKIP_MARK).
pub const RUST_SKIP_MARK: &str = "pulsar-tests skip ";

/// Each Rust row runs its cases this many at a time.
pub const RUST_THREADS: &str = "4";

/// The node cases (the Shell's JS, the polkit rule's) are check's, where
/// its node container runs them: each Rust program names them node::<case>.
pub const RUST_NODE: &str = "node::";

/// A REAL_TESTS file that is one of rust/pulsar-tests's: its test
/// program's name.
pub fn rust_test(tfile: &str) -> Option<&str> {
    tfile.strip_prefix("rust/pulsar-tests/tests/")?.strip_suffix(".rs").filter(|n| !n.is_empty() && !n.contains('/'))
}

/// A case's name as a filter or a known list reads it: past any module.
pub fn case_name(full: &str) -> &str {
    full.rsplit("::").next().unwrap_or(full)
}

/// A libtest run, read from its output (--show-output): each case's result
/// by its full name, the cases that skipped, and its own counts.
#[derive(Debug, PartialEq, Default)]
pub struct Libtest {
    /// "running N tests"
    pub running: Option<usize>,
    /// "test result: ...": passed, failed, ignored
    pub summary: Option<(usize, usize, usize)>,
    /// "test <name> ... ok|FAILED|ignored", in order: (name, ok|fail|ignored)
    pub cases: Vec<(String, String)>,
    /// the names RUST_SKIP_MARK lines give
    pub skipped: Vec<String>,
}

/// The Libtest of a run's output.
pub fn libtest(out: &str) -> Libtest {
    let mut l = Libtest::default();
    for line in out.split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if let Some(n) = line.strip_prefix("running ").and_then(|r| r.strip_suffix(" tests").or_else(|| r.strip_suffix(" test"))) {
            if let Ok(n) = n.parse() {
                l.running = Some(n);
            }
        } else if let Some(r) = line.strip_prefix("test result: ") {
            let num = |what: &str| -> Option<usize> {
                let i = r.find(&format!(" {what}"))?;
                r[..i].rsplit(|c: char| !c.is_ascii_digit()).next()?.parse().ok()
            };
            if let (Some(p), Some(f), Some(i)) = (num("passed"), num("failed"), num("ignored")) {
                l.summary = Some((p, f, i));
            }
        } else if let Some(r) = line.strip_prefix("test ") {
            for (end, st) in [(" ... ok", "ok"), (" ... FAILED", "fail"), (" ... ignored", "ignored")] {
                if let Some(name) = r.strip_suffix(end) {
                    if !name.is_empty() && !name.contains(' ') {
                        l.cases.push((name.to_string(), st.to_string()));
                    }
                }
            }
        } else if let Some(r) = line.strip_prefix(RUST_SKIP_MARK) {
            if let Some((name, _)) = r.split_once(": ") {
                if !l.skipped.iter().any(|s| s == name) {
                    l.skipped.push(name.to_string());
                }
            }
        }
    }
    l
}

/// The cases a Rust row runs, from its program's --list: every test whose
/// name (case_name) the filter matches, but the node cases. None for a
/// filter that isn't a regex.
pub fn rust_pick(list: &str, filter: &str) -> Option<Vec<String>> {
    let re = regex::Regex::new(filter).ok()?;
    Some(
        list.split('\n')
            .filter_map(|l| l.strip_suffix(": test"))
            .filter(|n| !n.starts_with(RUST_NODE) && !n.contains(&format!("::{RUST_NODE}")) && re.is_match(case_name(n)))
            .map(String::from)
            .collect(),
    )
}

/// What an alone or gtk Rust row's run comes to: None when it passed (every
/// case it picked ran and passed, and none skipped), else why not.
pub fn rust_alone_judgement(rc: i32, l: &Libtest, picked: Option<usize>) -> Option<String> {
    let ran = l.cases.len();
    let ok = l.cases.iter().filter(|(_, s)| s == "ok").count();
    let want = picked.or(l.running);
    let mut why = Vec::new();
    if rc != 0 {
        why.push(format!("rc {rc}"));
    }
    match l.summary {
        None => why.push("no test result".into()),
        Some((p, f, i)) => {
            if f != 0 || i != 0 || p != ok {
                why.push(format!("{p} passed, {f} failed, {i} ignored"));
            }
        }
    }
    if want.is_none_or(|w| w == 0 || w != ran || Some(w) != l.running) {
        why.push(format!("{ran} of {} cases ran", want.map_or("?".into(), |w| w.to_string())));
    }
    if ok != ran {
        why.push(format!("{} failed", ran - ok));
    }
    if !l.skipped.is_empty() {
        why.push(format!("{} skipped: {}", l.skipped.len(), l.skipped.join(", ")));
    }
    (!why.is_empty()).then(|| why.join("; "))
}

/// A cli Rust row's run as a CliJudgement: each case by case_name, a
/// skipped case (it passed, and printed RUST_SKIP_MARK) a skip.
pub fn rust_cli_judgement(l: &Libtest) -> CliJudgement {
    let mut j = CliJudgement::default();
    for (name, st) in &l.cases {
        let n = case_name(name).to_string();
        let skipped = l.skipped.iter().any(|s| s == name || case_name(s) == n.as_str());
        match st.as_str() {
            "ok" if skipped && RUST_CLI_KNOWN_SKIPS.contains(&n.as_str()) => j.known_skips.push(n),
            "ok" if skipped => j.skipped.push(n),
            "ok" => j.ok += 1,
            "fail" if RUST_CLI_KNOWN_FAILS.contains(&n.as_str()) => j.known.push(n),
            "fail" => j.failed.push(n),
            _ => j.skipped.push(n),
        }
    }
    j
}

/// bats' TAP as one line per case, "<number> <name><TAB>ok|fail|skip", or
/// front for a case skipped for want of the CLI (its skip says "needs the
/// front", as the bash era's front_only did) (the original's tap_cases awk,
/// over a here-string of `out`, as $(...) keeps it)
pub fn tap_cases(out: &str) -> String {
    let mut cases = Vec::new();
    for line in out.split('\n') {
        let (rest, s) = if let Some(r) = line.strip_prefix("not ok ") {
            (r, "fail")
        } else if let Some(r) = line.strip_prefix("ok ") {
            (r, "ok")
        } else {
            continue;
        };
        // sub(/ # skip( .*)?$/, ""): the leftmost " # skip" that ends the
        // line or is followed by a space
        let skip = (s == "ok")
            .then(|| rest.match_indices(" # skip").map(|(i, _)| i).find(|&i| rest[i + 7..].is_empty() || rest[i + 7..].starts_with(' ')))
            .flatten();
        match skip {
            Some(i) => {
                let s = if rest[i..].contains("needs the front") { "front" } else { "skip" };
                cases.push(format!("{}\t{s}", &rest[..i]))
            }
            None => cases.push(format!("{rest}\t{s}")),
        }
    }
    cases.join("\n").trim_end_matches('\n').to_string()
}

/// What a cli line's run comes to, from its tap_cases: each case by its
/// name, without its number.
#[derive(Debug, PartialEq, Default)]
pub struct CliJudgement {
    /// passed
    pub ok: usize,
    /// failed, and one of CLI_KNOWN_FAILS: listed
    pub known: Vec<String>,
    /// skipped, and one of CLI_KNOWN_SKIPS: listed
    pub known_skips: Vec<String>,
    /// failed otherwise: the check fails
    pub failed: Vec<String>,
    /// skipped otherwise, for any reason: the check fails
    pub skipped: Vec<String>,
}

/// The judgement of a cli line's tap_cases.
pub fn cli_judgement(cases: &str) -> CliJudgement {
    let mut j = CliJudgement::default();
    for l in cases.split('\n').filter(|l| !l.is_empty()) {
        let (case, st) = l.rsplit_once('\t').unwrap_or((l, ""));
        // "<number> <name>"
        let name = case.split_once(' ').map_or(case, |(_, n)| n).to_string();
        match st {
            "ok" => j.ok += 1,
            "fail" if CLI_KNOWN_FAILS.contains(&name.as_str()) => j.known.push(name),
            "fail" => j.failed.push(name),
            _ if CLI_KNOWN_SKIPS.contains(&name.as_str()) => j.known_skips.push(name),
            _ => j.skipped.push(name),
        }
    }
    j
}

/// grep -c . <<<"$text": its lines that aren't empty
fn count_lines(text: &str) -> usize {
    text.split('\n').filter(|l| !l.is_empty()).count()
}

/// Where a gate tool comes from: the commit's scripts/ folder, or this
/// program.
#[derive(Clone)]
enum Tools {
    Dir(String),
    Own,
}

impl Tools {
    fn cmd(&self, tool: &str) -> Vec<String> {
        match self {
            Tools::Dir(d) => vec![format!("{d}/{tool}")],
            Tools::Own => vec![crate::me(), tool.to_string()],
        }
    }
    fn has(&self, tool: &str) -> bool {
        match self {
            Tools::Dir(d) => sh::executable(&format!("{d}/{tool}")),
            Tools::Own => true,
        }
    }
}

struct Ctx {
    work: Option<String>,
    service: Option<std::process::Child>,
}

impl Ctx {
    /// the EXIT trap
    fn cleanup(&mut self) {
        if let Some(mut s) = self.service.take() {
            // SAFETY: a signal to our own child
            unsafe {
                libc::kill(s.id() as i32, libc::SIGTERM);
            }
            let _ = s.try_wait();
        }
        if let Some(w) = self.work.take() {
            let _ = std::fs::remove_dir_all(w);
        }
    }
}

pub fn main(argv: &[String]) -> i32 {
    sh::catch_fatal();
    let mut ctx = Ctx { work: None, service: None };
    let r = body(argv, &mut ctx);
    ctx.cleanup();
    sh::end(r)
}

/// `git ...` from the checkout, its output less trailing newlines.
fn git(args: &[&str], err: Io) -> (i32, String) {
    let mut a = vec!["git"];
    a.extend_from_slice(args);
    capture(NAME, &a, err)
}

/// grep -q '^FROM scratch AS userland' FILE
fn has_userland(cf: &str) -> bool {
    std::fs::read(cf).is_ok_and(|b| String::from_utf8_lossy(&b).split('\n').any(|l| l.starts_with("FROM scratch AS userland")))
}

/// The Containerfile has a test-tools stage (the test tools REAL_TESTS
/// names under usr/libexec/pulsar-test, which nothing ships)
fn has_test_tools(cf: &str) -> bool {
    std::fs::read(cf).is_ok_and(|b| String::from_utf8_lossy(&b).split('\n').any(|l| l.starts_with("FROM scratch AS test-tools")))
}

/// a file's lines, each prefixed "  " (sed 's/^/  /', which ends each line)
fn indent(text: &str) -> String {
    text.split_inclusive('\n').map(|l| format!("  {}\n", l.strip_suffix('\n').unwrap_or(l))).collect()
}

fn body(argv: &[String], ctx: &mut Ctx) -> Sh<i32> {
    let repo = crate::default_repo();
    let arg1 = argv.first().cloned().unwrap_or_default();
    // the infra checkout (signer-check's signd, boot-check's gate scripts):
    // beside the main checkout, not this one; from a worktree (an agent
    // session's .worktrees/<name>) ${REPO}/.. is .worktrees
    let infra = match std::env::var("PULSAR_INFRA") {
        Ok(v) if !v.is_empty() => v,
        _ => {
            let (code, common) = capture(
                NAME,
                &["git", "-C", &repo, "rev-parse", "--path-format=absolute", "--git-common-dir"],
                Io::Inherit,
            );
            // the assignment's status is dirname's, not git's: a git that
            // fails leaves "." here, as bash does
            let _ = code;
            format!("{}/../infra", sh::dirname(&common))
        }
    };
    if std::env::set_current_dir(&repo).is_err() {
        warn(&format!("{NAME}: cd: {repo}: No such file or directory"));
        return Err(Stop::Exit(1));
    }

    let rev = format!("{}^{{commit}}", if arg1.is_empty() { "HEAD" } else { &arg1 });
    let (code, sha) = git(&["rev-parse", "--verify", &rev], Io::Inherit);
    sh::check()?;
    if code != 0 {
        return Err(Stop::Exit(2));
    }
    let (code, common) = git(&["rev-parse", "--git-common-dir"], Io::Inherit);
    e(code)?;
    let record = format!("{common}/local-checks");
    let short = |n: usize| sha.chars().take(n).collect::<String>();
    if arg1.is_empty() && sh::run(NAME, &["git", "diff", "--quiet", "HEAD"]) != 0 {
        warn(&format!("note: uncommitted changes are not part of this check; it checks {}", short(12)));
    }
    sh::check()?;

    let ctx_dir = format!("{repo}/tests/root-check");
    let want = match std::fs::read(format!("{ctx_dir}/Containerfile")) {
        Ok(b) => Sha256::digest(&b).iter().map(|x| format!("{x:02x}")).collect::<String>()[..16].to_string(),
        Err(_) => {
            warn(&format!("sha256sum: {ctx_dir}/Containerfile: No such file or directory"));
            return Err(Stop::Exit(1));
        }
    };
    let (_, have) = capture(
        NAME,
        &["podman", "image", "inspect", "--format", "{{index .Labels \"pulsar.containerfile\"}}", IMAGE],
        Io::Null,
    );
    let (c, mut created) = capture(NAME, &["podman", "image", "inspect", "--format", "{{.Created.Unix}}", IMAGE], Io::Null);
    if c != 0 {
        // `|| echo 0`: after whatever it printed
        created = if created.is_empty() { "0".into() } else { format!("{created}\n0") };
    }
    sh::check()?;
    let stale = have != want || {
        let (_, now) = capture(NAME, &["date", "+%s"], Io::Inherit);
        let now: i64 = now.trim().parse().unwrap_or(0);
        match created.trim().parse::<i64>() {
            Ok(c) => now - c > 7 * 86400,
            Err(_) => {
                warn(&format!("{NAME}: {created}: syntax error in expression"));
                return Err(Stop::Exit(1));
            }
        }
    };
    if stale {
        echo(&format!("building {IMAGE}"));
        let label = format!("pulsar.containerfile={want}");
        let (c, _) = run_io(
            NAME,
            &["podman", "build", "-q", "--pull=newer", "--label", &label, "-t", IMAGE, &ctx_dir],
            None,
            Io::Null,
            Io::Inherit,
            &[],
        );
        sh::check()?;
        if c != 0 {
            return Err(Stop::Exit(2));
        }
        let (c, _) = run_io(NAME, &["podman", "image", "prune", "-f"], None, Io::Null, Io::Inherit, &[]);
        e(c)?;
    }

    // On disk, never in /tmp (RAM). --no-hardlinks: the inner containers relabel
    // this copy (:Z), and a hardlinked object is the same file as the repo's own.
    let (c, work) = capture(NAME, &["mktemp", "-d", "-p", "/var/tmp", "pulsar-root-check.XXXXXX"], Io::Inherit);
    e(c)?;
    // check.sh runs the suite a second time as nobody, who has to read the copy
    {
        use std::os::unix::fs::PermissionsExt;
        if let Err(err) = std::fs::set_permissions(&work, std::fs::Permissions::from_mode(0o755)) {
            warn(&format!("chmod: changing permissions of '{work}': {}", crate::py::strerror(err.raw_os_error().unwrap_or(1))));
            return Err(Stop::Exit(1));
        }
    }
    ctx.work = Some(work.clone());
    let clone = format!("{work}/pulsar");
    if sh::run(NAME, &["git", "clone", "-q", "--no-hardlinks", "--no-checkout", &repo, &clone]) != 0 {
        sh::check()?;
        return Err(Stop::Exit(2));
    }
    sh::check()?;
    if sh::run(NAME, &["git", "-C", &clone, "checkout", "-q", "--detach", &sha]) != 0 {
        sh::check()?;
        return Err(Stop::Exit(2));
    }
    sh::check()?;

    // check.sh's own containers start on this machine's podman, through a socket
    // that lives as long as this check. The copy sits at the same path inside and
    // out, so the -v paths check.sh hands podman name it on both sides.
    let sock = format!("{work}/podman.sock");
    {
        let argv = sh::strings(&["podman", "system", "service", "--time=0", &format!("unix://{sock}")]);
        let mut c = Command::new(&argv[0]);
        c.args(&argv[1..]).stdin(std::process::Stdio::null());
        if let Ok(child) = sh::spawn(&argv, &mut c, NAME) {
            ctx.service = Some(child);
        }
    }
    let is_sock = || {
        use std::os::unix::fs::FileTypeExt;
        std::fs::metadata(&sock).is_ok_and(|m| m.file_type().is_socket())
    };
    for _ in 0..50 {
        if is_sock() {
            break;
        }
        sh::sleep(NAME, "0.1");
        sh::check()?;
    }
    if !is_sock() {
        warn("podman's service did not start");
        return Err(Stop::Exit(2));
    }

    echo(&format!("checking {} as root, {CPUS} CPUs, {MEMORY} memory, {TMPFS} /tmp in RAM", short(12)));
    // Rootless podman gets no cpuset controller, so the CPU count is an affinity
    // set inside (nproc follows it) plus a quota. Each limit is read back and the
    // check refuses to run without it, rather than pass on the wrong shape.
    let mut rc = sh::run(
        NAME,
        &[
            "podman",
            "run",
            "--rm",
            "--security-opt",
            "label=disable",
            "--cpus",
            CPUS,
            "--memory",
            MEMORY,
            "--memory-swap",
            MEMORY,
            "--tmpfs",
            &format!("/tmp:size={TMPFS}"),
            "-v",
            &format!("{work}:{work}"),
            "-w",
            &clone,
            "-e",
            &format!("CONTAINER_HOST=unix://{sock}"),
            "-e",
            &format!("CPUS={CPUS}"),
            IMAGE,
            "bash",
            "-c",
            SHAPE,
        ],
    );
    sh::check()?;

    let mut base = String::new();
    let mut tools = Tools::Own;
    let mut userland_built = false;
    // This commit's userland stage (its Rust programs among its files), built
    // once into ${work}/userland for whatever below runs them.
    let userland_tree = |built: &mut bool| -> Sh<bool> {
        if *built || std::path::Path::new(&format!("{work}/userland")).is_dir() {
            return Ok(true);
        }
        let tag = format!("localhost/root-check-userland:{}", std::process::id());
        let log = format!("{work}/userland-build.log");
        let ok = match std::fs::File::create(&log) {
            Ok(f) => {
                let f2 = f.try_clone().ok();
                let argv = sh::strings(&["podman", "build", "-q", "--target", "userland", "-t", &tag, "-f", &format!("{clone}/Containerfile"), &clone]);
                let mut c = Command::new(&argv[0]);
                c.args(&argv[1..]).stdout(f);
                if let Some(f2) = f2 {
                    c.stderr(f2);
                }
                match sh::spawn(&argv, &mut c, NAME) {
                    Ok(mut ch) => sh::wait(&mut ch) == 0,
                    Err(_) => false,
                }
            }
            Err(_) => false,
        };
        sh::check()?;
        if !ok {
            let b = std::fs::read(&log).unwrap_or_default();
            sh::put(true, &sh::tail(&b, 30));
            warn("FAIL: this commit's userland stage did not build");
            return Ok(false);
        }
        let (_, cid) = capture(NAME, &["podman", "create", &tag, "true"], Io::Inherit);
        let _ = std::fs::create_dir_all(format!("{work}/userland"));
        sh::run(NAME, &["podman", "cp", &format!("{cid}:/."), &format!("{work}/userland/")]);
        run_io(NAME, &["podman", "rm", "-f", &cid], None, Io::Null, Io::Inherit, &[]);
        let (c, _) = run_io(NAME, &["podman", "rmi", "-f", &tag], None, Io::Null, Io::Inherit, &[]);
        sh::check()?;
        // The test tools (the test-tools stage: rust/theme-gate's, which
        // tests/theme.bats runs), in ${work}/test-tools: a tree of their
        // own, since the userland tree is laid over the images the steps
        // below run in, and nothing ships these. The userland build above
        // made the rust stage they come from, so this reuses it. A commit
        // from before the stage has none, and its REAL_TESTS name none.
        if has_test_tools(&format!("{clone}/Containerfile")) {
            let ttag = format!("localhost/root-check-test-tools:{}", std::process::id());
            let ok = run_io(
                NAME,
                &["podman", "build", "-q", "--target", "test-tools", "-t", &ttag, "-f", &format!("{clone}/Containerfile"), &clone],
                None,
                Io::Null,
                Io::Inherit,
                &[],
            )
            .0 == 0;
            sh::check()?;
            if !ok {
                warn("FAIL: this commit's test-tools stage did not build");
                return Ok(false);
            }
            let (_, tcid) = capture(NAME, &["podman", "create", &ttag, "true"], Io::Inherit);
            let _ = std::fs::create_dir_all(format!("{work}/test-tools"));
            sh::run(NAME, &["podman", "cp", &format!("{tcid}:/."), &format!("{work}/test-tools/")]);
            run_io(NAME, &["podman", "rm", "-f", &tcid], None, Io::Null, Io::Inherit, &[]);
            run_io(NAME, &["podman", "rmi", "-f", &ttag], None, Io::Null, Io::Inherit, &[]);
            sh::check()?;
        }
        *built = true;
        Ok(c == 0)
    };

    if rc == 0 {
        // The build steps this commit changed, run for real. check.sh above never
        // runs a RUN step; on 2026-12-01 a key check that passed every test here
        // stopped the nightly, because the build's /root doesn't exist. Each step
        // that changed since the build the published image came from (its revision
        // label) runs in that image, pinned by digest, with this commit's files.
        // One container per Containerfile, the changed steps in file order, so a
        // step sees what an earlier changed step made. No image is built. A
        // changed step that needs a secret fails this check, except the NVIDIA
        // signing step: signer-check runs it and phase 5 against a signer with a
        // test key (halo's own signd).
        echo("build steps this commit changed, run in the published image");
        if sh::executable(&format!("{clone}/scripts/changed-steps")) {
            tools = Tools::Dir(format!("{clone}/scripts"));
        }
        let (c, inspect) = sh::capture_both(
            NAME,
            &sh::strings(&["skopeo", "inspect", "--no-tags", "docker://ghcr.io/arclight-digital/pulsar:latest"]),
            false,
        );
        let inspect = sh::chomp(&inspect);
        sh::check()?;
        if c != 0 {
            warn(&format!("could not read the published image: {inspect}"));
            rc = 2;
        }
        if rc == 0 {
            let (_, b) = sh::run_io(
                NAME,
                &["jq", "-r", ".Labels[\"org.opencontainers.image.revision\"] // empty"],
                Some(&here(&inspect)),
                Io::Piped,
                Io::Inherit,
                &[],
            );
            base = sh::chomp(&b);
            let (c, _) = run_io(NAME, &["git", "-C", &clone, "cat-file", "-e", &format!("{base}^{{commit}}")], None, Io::Inherit, Io::Null, &[]);
            sh::check()?;
            if c != 0 {
                warn(&format!(
                    "the published image's commit {} is not in this repository; fetch it",
                    if base.is_empty() { "?" } else { &base }
                ));
                rc = 2;
            }
        }
        let mut steps = String::new();
        if rc == 0 {
            let mut a = tools.cmd("changed-steps");
            a.extend(sh::strings(&["--repo", &clone, "--base", &base]));
            let (c, s) = capture(NAME, &a, Io::Inherit);
            sh::check()?;
            steps = s;
            if c != 0 {
                rc = 2;
            }
        }
        let mut secret_fail = false;
        if rc == 0 && !steps.is_empty() {
            sh::put(false, indent(&format!("{steps}\n")).as_bytes());
            let rows: Vec<Vec<&str>> = steps.split('\n').map(|l| l.split('\t').collect()).collect();
            for cf in ["Containerfile", "Containerfile.installer", "Containerfile.nvidia"] {
                let mut lines =
                    sub_lines(&rows.iter().filter(|r| r[0] == cf).map(|r| r.get(1).copied().unwrap_or("")).collect::<Vec<_>>());
                if lines.is_empty() {
                    continue;
                }
                // A changed secret step can't run here, and the steps after it build on
                // what it made: that Containerfile waits for the builder. The others
                // still run, so everything else they would catch is reported now.
                let secret = sub_lines(
                    &rows
                        .iter()
                        .filter(|r| r[0] == cf && r.get(2).is_some_and(|w| w.starts_with("secret")))
                        .map(|r| r.get(1).copied().unwrap_or(""))
                        .collect::<Vec<_>>(),
                );
                let signing_step = || -> bool {
                    if secret.len() != 1 {
                        return false;
                    }
                    let n: usize = secret[0].parse().unwrap_or(0);
                    std::fs::read(format!("{clone}/{cf}")).is_ok_and(|b| {
                        let t = String::from_utf8_lossy(&b).into_owned();
                        n > 0 && t.split('\n').nth(n - 1).is_some_and(|l| l.contains("id=signer_token"))
                    })
                };
                if !secret.is_empty() && cf == "Containerfile.nvidia" && tools.has("signer-check") && signing_step() {
                    let s = &secret[0];
                    // the signing step, with every changed step above it run first
                    let mut early: Vec<String> = Vec::new();
                    for l in &lines {
                        // [ "${l}" -lt "${secret}" ]: a value that isn't a
                        // number is test's error, and false
                        match (l.trim().parse::<i64>(), s.trim().parse::<i64>()) {
                            (Ok(a), Ok(b)) => {
                                if a < b {
                                    early.push("--after".into());
                                    early.push(l.clone());
                                }
                            }
                            (Err(_), _) => warn(&format!("{NAME}: [: {l}: integer expression expected")),
                            (_, Err(_)) => warn(&format!("{NAME}: [: {s}: integer expression expected")),
                        }
                    }
                    echo(&format!("running {cf}: the signing step ({s}) and phase 5, against a test signer"));
                    let log = format!("{work}/signer-check.log");
                    let mut a = sh::strings(&["timeout", "5400"]);
                    a.extend(tools.cmd("signer-check"));
                    a.extend(sh::strings(&["--repo", &clone, "--infra", &infra]));
                    a.extend(early);
                    let c = to_log(&a, &log);
                    sh::check()?;
                    if c != 0 {
                        sh::put(true, &sh::tail(&std::fs::read(&log).unwrap_or_default(), 40));
                        warn(&format!("FAIL: {cf}: the signing step did not pass against the test signer (above)"));
                        rc = 1;
                        break;
                    }
                    let text = String::from_utf8_lossy(&std::fs::read(&log).unwrap_or_default()).into_owned();
                    let hits: String = text.split_inclusive('\n').filter(|l| l.starts_with("==> ")).collect();
                    sh::put(false, indent(&hits).as_bytes());
                    lines.retain(|l| l != s);
                    lines = sub_lines(&lines);
                    if lines.is_empty() {
                        echo(&format!("  {cf}: passed"));
                        continue;
                    }
                } else if !secret.is_empty() {
                    warn(&format!("FAIL: {cf}: a changed step needs a secret, so {cf} can only be checked on the builder; verify it there before it merges"));
                    secret_fail = true;
                    continue;
                }
                let img = if cf == "Containerfile.nvidia" {
                    "ghcr.io/arclight-digital/pulsar-nvidia"
                } else {
                    "ghcr.io/arclight-digital/pulsar"
                };
                let (c, digest) = capture(
                    NAME,
                    &["skopeo", "inspect", "--no-tags", "--format", "{{.Digest}}", &format!("docker://{img}:latest")],
                    Io::Inherit,
                );
                sh::check()?;
                if c != 0 {
                    warn(&format!("could not read {img}:latest's digest"));
                    rc = 2;
                    break;
                }
                let last = lines.last().cloned().unwrap_or_default();
                let mut after: Vec<String> = Vec::new();
                for l in &lines {
                    if *l != last {
                        after.push("--after".into());
                        after.push(l.clone());
                    }
                }
                // The nightly builds nvidia on the vanilla image it has just built from
                // this commit, so an nvidia step sees this commit's own files (the Rust
                // programs it runs among them), not the published image's: this commit's
                // userland stage, built once, copied over before the steps run. The
                // installer takes its backend (rust/pulsar-install-system and -disk)
                // from the image it is built FROM, so its steps get the same.
                let mut extra: Vec<String> = Vec::new();
                if cf != "Containerfile" && has_userland(&format!("{clone}/Containerfile")) {
                    if !userland_tree(&mut userland_built)? {
                        rc = 1;
                        break;
                    }
                    extra = sh::strings(&[
                        "--volume",
                        &format!("{work}/userland:/run/pulsar-userland:ro"),
                        "--prep",
                        "cp -a /run/pulsar-userland/. /",
                    ]);
                    echo("  with this commit's userland over it, as the image it is built FROM");
                }
                let listed: String = lines.iter().map(|l| format!("{l} ")).collect();
                let d19: String = digest.chars().take(19).collect();
                echo(&format!("running {cf}: {listed}in {img}@{d19}"));
                let mut a = sh::strings(&["timeout", "3600"]);
                a.extend(tools.cmd("run-step"));
                a.extend(sh::strings(&["--repo", &clone, "--image", &format!("{img}@{digest}")]));
                a.extend(extra);
                a.push(cf.into());
                a.push(last.clone());
                a.extend(after);
                let log = format!("{work}/steps-{cf}.log");
                let src = to_log(&a, &log);
                sh::check()?;
                if src != 0 {
                    sh::put(true, &sh::tail(&std::fs::read(&log).unwrap_or_default(), 30));
                    warn(&format!("FAIL: {cf}: a changed build step failed (above)"));
                    rc = 1;
                    break;
                }
                echo(&format!("  {cf}: passed"));
            }
        }
        if secret_fail && rc == 0 {
            rc = 1;
        }

        // Tests of Rust programs that need what the crates' own tests stand in
        // for: the push gate with real git and a real socket, rpm-sbom with real
        // jq, the screen reader's commands, the installer's disk tool with real
        // systemd-repart, cryptsetup and mkfs on disk images, the theme engine on
        // the shipped themes and templates with GTK's own CSS parser, the
        // welcome's first-login stamp and its What's New, the command menu, the
        // Agents app and the live installer's app run as programs on a display
        // (their own PATH of stand-ins: the CLI, tmux, the installer's backend),
        // and the CLI (rust/pulsar-cli) with real tmux. check runs the CLI's
        // files against its own build of the CLI; their other programs' cases
        // skip there. Here each file runs against this commit's programs, in
        // the published image, as nobody, with no network (REAL_TESTS).
        if rc == 0 && has_userland(&format!("{clone}/Containerfile")) {
            echo("tests that need this commit's Rust programs, in the published image");
            let home = std::env::var("HOME").unwrap_or_default();
            let bats_dir = format!("{home}/.cache/pulsar-bats/usr");
            let mut digest_v = String::new();
            let mut ok = true;
            // bats only for a bats file this commit still has
            let bats_rows = REAL_TESTS.split('\n').any(|r| {
                let f = r.split(' ').next().unwrap_or("");
                f.ends_with(".bats") && std::path::Path::new(&format!("{clone}/{f}")).is_file()
            });
            if bats_rows && !sh::executable(&format!("{bats_dir}/bin/bats")) {
                warn(&format!("FAIL: no bats at {bats_dir}/bin/bats"));
                rc = 2;
                ok = false;
            } else {
                let (c, d) = capture(
                    NAME,
                    &["skopeo", "inspect", "--no-tags", "--format", "{{.Digest}}", "docker://ghcr.io/arclight-digital/pulsar:latest"],
                    Io::Inherit,
                );
                sh::check()?;
                digest_v = d;
                if c != 0 {
                    warn("FAIL: could not read the published image's digest");
                    rc = 2;
                    ok = false;
                } else if !userland_tree(&mut userland_built)? {
                    rc = 1;
                    ok = false;
                }
            }
            if ok {
                rc = real_tests(&work, &clone, &bats_dir, &digest_v)?;
            }
        }

        // L3: a commit that changes how the machine boots is booted. The image is
        // assembled the nightly's way on the published base (assemble: the
        // changed base steps, then everything below the Containerfile's base
        // marker, verbatim) and booted in a VM here through the nightly's own boot
        // gate (boot-check). A few minutes, and only for these paths: the
        // boot-time files, the build program whose steps now hold the unit enables,
        // presets and initramfs (build/pulsar-build), and the helpers units run at
        // boot.
        if rc == 0 && tools.has("assemble") {
            let (_, boot_paths) = capture(
                NAME,
                &[
                    "git",
                    "-C",
                    &clone,
                    "diff",
                    "--name-only",
                    &base,
                    "HEAD",
                    "--",
                    "Containerfile",
                    "system_files/etc",
                    "system_files/usr/lib/systemd",
                    "system_files/usr/lib/greenboot",
                    "system_files/usr/lib/udev",
                    "system_files/usr/lib/tmpfiles.d",
                    "system_files/usr/lib/sysctl.d",
                    "system_files/usr/lib/modules-load.d",
                    "system_files/usr/lib/dracut",
                    "system_files/usr/lib/bootc",
                    "system_files/usr/lib/modprobe.d",
                    "system_files/usr/lib/kernel",
                    "tests/boot-probes",
                    "scripts/boot-check",
                    "scripts/assemble",
                    // the two are entries now: their code is here, and
                    // scripts/launch and rust/pulsar-launch start it
                    "scripts/pulsar-gate",
                    "scripts/launch",
                    "rust/pulsar-gate",
                    "rust/pulsar-launch",
                    "build/pulsar-build",
                    "rust/gamemode-group",
                    "rust/steam-grants",
                    "rust/flatpak-defaults",
                    "rust/pulsar-esp-fallback",
                    "rust/pulsar-greenboot",
                ],
                Io::Null,
            );
            sh::check()?;
            if !boot_paths.is_empty() {
                echo("boot-time files changed; assembling on the published base and booting it:");
                for p in boot_paths.split('\n').take(12) {
                    echo(&format!("  {p}"));
                }
                let log = format!("{work}/assemble.log");
                let mut a = sh::strings(&["timeout", "5400"]);
                a.extend(tools.cmd("assemble"));
                a.extend(sh::strings(&["--repo", &clone, "--infra", &infra]));
                let arc = to_log(&a, &log);
                sh::check()?;
                let text = String::from_utf8_lossy(&std::fs::read(&log).unwrap_or_default()).into_owned();
                let hits: String = text
                    .split_inclusive('\n')
                    .filter(|l| l.starts_with("==> ") || l.starts_with("PASS ") || l.starts_with("FAIL "))
                    .collect();
                sh::put(false, indent(&hits).as_bytes());
                if arc != 0 {
                    sh::put(true, &sh::tail(text.as_bytes(), 40));
                    warn("FAIL: the assembled image did not build or did not boot clean (above)");
                    rc = 1;
                } else {
                    echo("  booted: every boot check and probe passed");
                }
            }
        }
    }

    if rc == 0 {
        // What the nightly must reproduce: the fingerprint of Pulsar's own files,
        // as a note on the commit (refs/notes/pulsar-userland, pushed with main).
        // nightly.sh builds nothing whose userland differs (userland-fingerprint).
        if has_userland(&format!("{clone}/Containerfile")) {
            let own = format!("{clone}/scripts/userland-fingerprint");
            let mut a = if sh::executable(&own) { vec![own] } else { vec![crate::me(), "userland-fingerprint".into()] };
            a.extend(sh::strings(&["--repo", &clone]));
            let (c, fp) = capture(NAME, &a, Io::Inherit);
            sh::check()?;
            if c != 0 {
                warn("root check: could not fingerprint the userland");
                return Err(Stop::Exit(2));
            }
            e(sh::run(NAME, &["git", "notes", "--ref=pulsar-userland", "add", "-f", "-m", &fp, &sha]))?;
            echo(&format!(
                "userland {} recorded on {}: push refs/notes/pulsar-userland with main",
                fp.chars().take(16).collect::<String>(),
                short(12)
            ));
        }
        let (_, date) = capture(NAME, &["date", "-u", "-Iseconds"], Io::Inherit);
        sh::check()?;
        let line = format!("{sha} passed {date} root-check\n");
        let wrote = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&record)
            .and_then(|mut f| std::io::Write::write_all(&mut f, line.as_bytes()));
        if let Err(err) = wrote {
            warn(&format!("{NAME}: {record}: {}", crate::py::strerror(err.raw_os_error().unwrap_or(libc::EIO))));
            return Err(Stop::Exit(1));
        }
        echo(&format!("root check: {} PASSED", short(12)));
        return Ok(0);
    }
    if rc == 2 {
        warn(&format!("root check: {} could not run", short(12)));
        return Err(Stop::Exit(2));
    }
    warn(&format!("root check: {} FAILED", short(12)));
    Err(Stop::Exit(1))
}

/// The REAL_TESTS lines, each file run against this commit's programs (in
/// `work`/userland) in the published image at `digest_v`: 0 when every line
/// passed, 1 at the first that didn't. (Public so the rows can be run alone, by
/// a harness that lays out `work` and the clone as root-check does.)
pub fn real_tests(work: &str, clone: &str, bats_dir: &str, digest_v: &str) -> Sh<i32> {
    let crashed = regex::Regex::new(CRASHED).expect("fixed");
    // this commit's test programs (rust/pulsar-tests), built once, for the
    // first Rust row: the folder scripts/rust-tests prints (check's build in
    // this clone, when check made one)
    let mut tests_dir: Option<String> = None;
    for row in REAL_TESTS.split('\n') {
        let mut f = row.splitn(5, ' ');
        let mut next = || f.next().unwrap_or("");
        let (tfile, tvar, tpath, tmode, tfilter) = (next(), next(), next(), next(), next());
        if !std::path::Path::new(&format!("{clone}/{tfile}")).is_file() {
            continue;
        }
        // each program: mounted at /usr/local/libexec/<name>, its variable set
        let tvars = comma_fields(tvar);
        let tpaths = comma_fields(tpath);
        if tvars.len() != tpaths.len() {
            warn(&format!("FAIL: {tfile}: {} variables for {} programs", tvars.len(), tpaths.len()));
            return Ok(1);
        }
        let mut tmounts: Vec<String> = Vec::new();
        let mut tenv: Vec<String> = Vec::new();
        for (i, p) in tpaths.iter().enumerate() {
            // a test tool (usr/libexec/pulsar-test) from the test-tools
            // stage's tree, every other program from the userland's
            let (tree, what) = if p.starts_with("usr/libexec/pulsar-test/") {
                ("test-tools", "test-tools stage")
            } else {
                ("userland", "userland")
            };
            let tbin = format!("{work}/{tree}/{p}");
            if !sh::executable(&tbin) {
                warn(&format!("FAIL: {tfile}: this commit's {what} has no /{p}"));
                return Ok(1);
            }
            let name = crate::py::basename(p);
            tmounts.push("-v".into());
            tmounts.push(format!("{tbin}:/usr/local/libexec/{name}:ro"));
            tenv.push("-e".into());
            tenv.push(format!("{}=/usr/local/libexec/{name}", tvars.get(i).map(String::as_str).unwrap_or("")));
        }
        // the first program: the one named below
        let first = tpaths.first().map(String::as_str).unwrap_or("");
        let tbin = format!("{work}/userland/{first}");
        let tprog = crate::py::basename(first).to_string();
        // /tmp of its own: the image's is 0755, and the push gate's socket
        // goes there. Started from a folder nobody owns: git refuses a
        // read-only checkout owned by another user ("dubious ownership"),
        // and the gate checks branch names with git in its working folder.
        // A gh case that fails can leave its fake GitHub running and the
        // run waiting, so each run has a limit, and running out fails it.
        // --init: timeout's TERM goes to podman, which passes it on to the
        // container's first process, and a bash or bats there as PID 1
        // ignores it, so the run went on to its end whatever the limit;
        // under an init it stops.
        // A UTF-8 locale, as a desktop session has: the screen reader's
        // notification is counted in characters. SHELL, as a session has:
        // tmux starts its panes with it, and nobody's own is nologin.
        let real_run = |limit: &str| -> Sh<(i32, String)> {
            let mut a = sh::strings(&[
                "timeout",
                limit,
                "podman",
                "run",
                "--rm",
                "--init",
                "--network",
                "none",
                "--ulimit",
                "core=0",
                "--security-opt",
                "label=disable",
                "--tmpfs",
                "/tmp:mode=1777",
                "--user",
                "65534:65534",
                "-e",
                "HOME=/tmp",
                "-e",
                "TMPDIR=/var/tmp",
                "-e",
                "LANG=C.UTF-8",
                "-e",
                "SHELL=/bin/bash",
                "-v",
                &format!("{clone}:/r:ro"),
                "-v",
                &format!("{bats_dir}:/b:ro"),
            ]);
            a.extend(tmounts.iter().cloned());
            a.extend(tenv.iter().cloned());
            a.extend(sh::strings(&["-w", "/tmp", &format!("ghcr.io/arclight-digital/pulsar@{digest_v}")]));
            if tmode != "alone" {
                a.extend(sh::strings(&["bash", "-c", REAL_HEADLESS, "real-headless"]));
            }
            a.push("/b/bin/bats".into());
            // node's cases (the Shell's JS) are check's: its node container
            // runs them, and the image has no node, so here they would skip
            a.extend(sh::strings(&["--filter-tags", "!node"]));
            a.extend(sh::strings(&["-f", tfilter, &format!("/r/{tfile}")]));
            let (c, out) = sh::capture_both(NAME, &a, true);
            sh::check()?;
            Ok((c, sh::chomp(&out)))
        };
        if let Some(prog) = rust_test(tfile) {
            if tests_dir.is_none() {
                match rust_tests_build(work, clone)? {
                    Some(d) => tests_dir = Some(d),
                    None => return Ok(1),
                }
            }
            let tdir = tests_dir.clone().unwrap_or_default();
            if !sh::executable(&format!("{tdir}/{prog}")) {
                warn(&format!("FAIL: {tfile}: this commit's rust-tests build has no {prog}"));
                return Ok(1);
            }
            let ok = rust_row(&RustRow {
                work,
                clone,
                digest_v,
                tests_dir: &tdir,
                prog,
                tfile,
                tmode,
                tfilter,
                mounts: &tmounts,
                env: &tenv,
                first: &tprog,
                gate: &crate::me(),
                others: tpaths.get(1).is_some_and(|p| !p.is_empty()),
                crashed: &crashed,
            })?;
            if !ok {
                return Ok(1);
            }
            continue;
        }
        let planned_of = |out: &str| out.split('\n').find_map(|l| l.strip_prefix("1..")).unwrap_or("").to_string();
        if tmode == "alone" || tmode == "gtk" {
            let (t_rc, t_out) = real_run("900")?;
            let planned = planned_of(&t_out);
            let passed = t_out.split('\n').filter(|l| l.starts_with("ok ")).count().to_string();
            let skipped = t_out.split('\n').any(|l| l.starts_with("ok ") && l[3..].contains(" # skip"));
            if t_rc != 0 || skipped || planned.is_empty() || planned == "0" || passed != planned {
                sh::put(true, &sh::tail(&here(&t_out), 30));
                warn(&format!(
                    "FAIL: {tfile} against this commit's {tprog}{} (rc {t_rc}, {passed}/{} ok, skips fail)",
                    if tpaths.get(1).is_some_and(|p| !p.is_empty()) { " and the others" } else { "" },
                    if planned.is_empty() { "?" } else { &planned }
                ));
                return Ok(1);
            }
            echo(&format!("  {tfile}: {passed}/{planned} passed"));
            continue;
        }
        // cli: the CLI, which must be the Rust build (rust/pulsar-cli)
        let mut magic = Vec::new();
        if let Ok(fh) = std::fs::File::open(&tbin) {
            use std::io::Read;
            let _ = fh.take(4).read_to_end(&mut magic);
        }
        if magic != b"\x7fELF" {
            warn(&format!("FAIL: {tfile}: this commit's /{first} is not the Rust CLI (no ELF header)"));
            return Ok(1);
        }
        let (t_rc, t_out) = real_run("1800")?;
        let cases = tap_cases(&t_out);
        let planned = planned_of(&t_out);
        let n = count_lines(&cases).to_string();
        let mut why = Vec::new();
        if t_rc == 124 || t_rc == 125 || planned.is_empty() || planned == "0" || n != planned {
            why.push(format!("the run was cut short (rc {t_rc}, {n}/{} cases)", if planned.is_empty() { "?" } else { &planned }));
            sh::put(true, &sh::tail(&here(&t_out), 30));
        }
        let hits: Vec<&str> = t_out.split('\n').filter(|l| crashed.is_match(l)).collect();
        if !hits.is_empty() {
            why.push("something crashed".into());
            for l in hits.iter().take(10) {
                warn(l);
            }
        }
        let judged = cli_judgement(&cases);
        if !judged.failed.is_empty() {
            sh::put(true, &sh::tail(&here(&t_out), 30));
            why.push(format!("{} failed", judged.failed.len()));
            for c in &judged.failed {
                warn(&format!("  failed:  {c}"));
            }
        }
        if !judged.skipped.is_empty() {
            why.push(format!("{} skipped", judged.skipped.len()));
            for c in &judged.skipped {
                warn(&format!("  skipped: {c}"));
            }
        }
        if !why.is_empty() {
            warn(&format!("FAIL: {tfile} against this commit's {tprog}: {}", why.join("; ")));
            return Ok(1);
        }
        echo(&format!(
            "  {tfile}: {n} cases: {} ok, {} failed and {} skipped (the published image's)",
            judged.ok,
            judged.known.len(),
            judged.known_skips.len()
        ));
        for c in &judged.known {
            echo(&format!("    {c}"));
        }
        for c in &judged.known_skips {
            echo(&format!("    {c}  (skipped)"));
        }
    }
    Ok(0)
}

/// One Rust row of REAL_TESTS, as real_tests has it.
pub struct RustRow<'a> {
    pub work: &'a str,
    pub clone: &'a str,
    pub digest_v: &'a str,
    /// this commit's build of rust/pulsar-tests
    pub tests_dir: &'a str,
    /// its program for the file
    pub prog: &'a str,
    pub tfile: &'a str,
    pub tmode: &'a str,
    pub tfilter: &'a str,
    /// -v and -e for each program the row names
    pub mounts: &'a [String],
    pub env: &'a [String],
    /// the first program's name, and whether there are others
    pub first: &'a str,
    /// this program: the gate the cases run (PULSAR_GATE_BIN)
    pub gate: &'a str,
    pub others: bool,
    pub crashed: &'a regex::Regex,
}

/// The podman run of a Rust row's program, with `args` after it: the bats
/// rows' container (the published image, nobody, no network, its own /tmp,
/// started from it, under --init and a time limit), the checkout at /r
/// (PULSAR_TESTS_REPO), the test programs at /t, this program as the gate
/// the cases run (PULSAR_GATE_BIN: through scripts/ it would build one),
/// each program the row names at /usr/local/libexec/<name>, and on a gtk or
/// cli row the headless display around it.
pub fn rust_run_argv(r: &RustRow, limit: &str, display: bool, args: &[String]) -> Vec<String> {
    let mut a = sh::strings(&[
        "timeout",
        limit,
        "podman",
        "run",
        "--rm",
        "--init",
        "--network",
        "none",
        "--ulimit",
        "core=0",
        "--security-opt",
        "label=disable",
        "--tmpfs",
        "/tmp:mode=1777",
        "--user",
        "65534:65534",
        "-e",
        "HOME=/tmp",
        "-e",
        "TMPDIR=/var/tmp",
        "-e",
        "LANG=C.UTF-8",
        "-e",
        "SHELL=/bin/bash",
        "-v",
        &format!("{}:/r:ro", r.clone),
        "-v",
        &format!("{}:/t:ro", r.tests_dir),
        "-e",
        "PULSAR_TESTS_REPO=/r",
        "-v",
        &format!("{}:/usr/local/libexec/pulsar-gate:ro", r.gate),
        "-e",
        "PULSAR_GATE_BIN=/usr/local/libexec/pulsar-gate",
    ]);
    a.extend(r.mounts.iter().cloned());
    a.extend(r.env.iter().cloned());
    a.extend(sh::strings(&["-w", "/tmp", &format!("ghcr.io/arclight-digital/pulsar@{}", r.digest_v)]));
    if display {
        a.extend(sh::strings(&["bash", "-c", REAL_HEADLESS, "real-headless"]));
    }
    a.push(format!("/t/{}", r.prog));
    a.extend(args.iter().cloned());
    a
}

/// What a Rust row runs its program with: every case at once
/// (--show-output keeps a passing case's output, its skip line among it),
/// RUST_THREADS at a time, never the node cases; a row with a filter, the
/// cases it picked by their exact names.
pub fn rust_case_args(picked: Option<&[String]>) -> Vec<String> {
    let mut a = sh::strings(&["--show-output", &format!("--test-threads={RUST_THREADS}"), "--skip", RUST_NODE]);
    if let Some(p) = picked {
        a.push("--exact".into());
        a.extend(p.iter().cloned());
    }
    a
}

/// This commit's build of rust/pulsar-tests: the folder its
/// scripts/rust-tests prints (built in the toolchain, with no network, or
/// the build check already made in this clone). None, said, when there is
/// none.
fn rust_tests_build(work: &str, clone: &str) -> Sh<Option<String>> {
    let entry = format!("{clone}/scripts/rust-tests");
    if !sh::executable(&entry) {
        warn("FAIL: this commit has Rust tests to run and no scripts/rust-tests to build them");
        return Ok(None);
    }
    let log = format!("{work}/rust-tests.log");
    let Ok(f) = std::fs::File::create(&log) else {
        warn(&format!("{NAME}: {log}: No such file or directory"));
        return Ok(None);
    };
    let mut c = Command::new(&entry);
    c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(f);
    let out = match c.output() {
        Ok(o) if o.status.success() => sh::chomp(&o.stdout),
        _ => String::new(),
    };
    sh::check()?;
    if out.is_empty() || !std::path::Path::new(&format!("{out}/.complete")).is_file() {
        sh::put(true, &sh::tail(&std::fs::read(&log).unwrap_or_default(), 30));
        warn("FAIL: this commit's Rust tests (rust/pulsar-tests) did not build");
        return Ok(None);
    }
    echo(&format!("  the Rust tests: {out}"));
    Ok(Some(out))
}

/// One Rust row run and judged: true when it passed.
fn rust_row(r: &RustRow) -> Sh<bool> {
    let (tfile, tmode) = (r.tfile, r.tmode);
    let picked = if r.tfilter == "." {
        None
    } else {
        // the cases the filter picks, from the program's own list
        let (c, list) = sh::capture_both(NAME, &rust_run_argv(r, "300", false, &sh::strings(&["--list"])), true);
        sh::check()?;
        let list = sh::chomp(&list);
        let Some(p) = rust_pick(&list, r.tfilter).filter(|_| c == 0) else {
            sh::put(true, &sh::tail(&here(&list), 30));
            warn(&format!("FAIL: {tfile}: could not list its cases for {} (rc {c})", r.tfilter));
            return Ok(false);
        };
        if p.is_empty() {
            warn(&format!("FAIL: {tfile}: no case matches {}", r.tfilter));
            return Ok(false);
        }
        Some(p)
    };
    let limit = if tmode == "cli" { "1800" } else { "900" };
    let argv = rust_run_argv(r, limit, tmode != "alone", &rust_case_args(picked.as_deref()));
    let (t_rc, t_out) = sh::capture_both(NAME, &argv, true);
    sh::check()?;
    let t_out = sh::chomp(&t_out);
    let l = libtest(&t_out);
    let hits: Vec<&str> = t_out.split('\n').filter(|x| r.crashed.is_match(x)).collect();
    if tmode == "alone" || tmode == "gtk" {
        let mut why = rust_alone_judgement(t_rc, &l, picked.as_ref().map(|p| p.len()));
        if !hits.is_empty() {
            for x in hits.iter().take(10) {
                warn(x);
            }
            why = Some(why.map_or("something crashed".into(), |w| format!("{w}; something crashed")));
        }
        if let Some(why) = why {
            sh::put(true, &sh::tail(&here(&t_out), 30));
            warn(&format!(
                "FAIL: {tfile} against this commit's {}{} ({why}; skips fail)",
                r.first,
                if r.others { " and the others" } else { "" }
            ));
            return Ok(false);
        }
        echo(&format!("  {tfile}: {}/{} passed", l.cases.len(), l.cases.len()));
        return Ok(true);
    }
    // cli: the CLI, which must be the Rust build (rust/pulsar-cli)
    let first = r.mounts.get(1).and_then(|m| m.split(':').next()).unwrap_or("");
    let mut magic = Vec::new();
    if let Ok(fh) = std::fs::File::open(first) {
        use std::io::Read;
        let _ = fh.take(4).read_to_end(&mut magic);
    }
    if magic != b"\x7fELF" {
        warn(&format!("FAIL: {tfile}: this commit's {} is not the Rust CLI (no ELF header)", r.first));
        return Ok(false);
    }
    let n = l.cases.len();
    let mut why = Vec::new();
    if t_rc == 124 || t_rc == 125 || l.summary.is_none() || l.running.is_none_or(|w| w == 0 || w != n) {
        why.push(format!("the run was cut short (rc {t_rc}, {n}/{} cases)", l.running.map_or("?".into(), |w| w.to_string())));
        sh::put(true, &sh::tail(&here(&t_out), 30));
    }
    if !hits.is_empty() {
        why.push("something crashed".into());
        for x in hits.iter().take(10) {
            warn(x);
        }
    }
    let judged = rust_cli_judgement(&l);
    if !judged.failed.is_empty() {
        sh::put(true, &sh::tail(&here(&t_out), 30));
        why.push(format!("{} failed", judged.failed.len()));
        for c in &judged.failed {
            warn(&format!("  failed:  {c}"));
        }
    }
    if !judged.skipped.is_empty() {
        why.push(format!("{} skipped", judged.skipped.len()));
        for c in &judged.skipped {
            warn(&format!("  skipped: {c}"));
        }
    }
    if !why.is_empty() {
        warn(&format!("FAIL: {tfile} against this commit's {}: {}", r.first, why.join("; ")));
        return Ok(false);
    }
    echo(&format!(
        "  {tfile}: {n} cases: {} ok, {} failed and {} skipped (the published image's)",
        judged.ok,
        judged.known.len(),
        judged.known_skips.len()
    ));
    for c in &judged.known {
        echo(&format!("    {c}"));
    }
    for c in &judged.known_skips {
        echo(&format!("    {c}  (skipped)"));
    }
    Ok(true)
}

/// `IFS=, read -r -a` of a field: its comma-separated parts (a last empty
/// one dropped, as read does)
fn comma_fields(s: &str) -> Vec<String> {
    if s.is_empty() {
        return Vec::new();
    }
    let mut v: Vec<String> = s.split(',').map(String::from).collect();
    if v.last().is_some_and(|l| l.is_empty()) {
        v.pop();
    }
    v
}

/// `cmd > log 2>&1`: its status.
fn to_log(argv: &[String], log: &str) -> i32 {
    let Ok(f) = std::fs::File::create(log) else {
        warn(&format!("{NAME}: {log}: No such file or directory"));
        return 1;
    };
    let f2 = f.try_clone().ok();
    let mut c = Command::new(&argv[0]);
    c.args(&argv[1..]).stdout(f);
    if let Some(f2) = f2 {
        c.stderr(f2);
    }
    match sh::spawn(argv, &mut c, NAME) {
        Ok(mut ch) => sh::wait(&mut ch),
        Err(code) => code,
    }
}
