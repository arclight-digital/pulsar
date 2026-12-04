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
/// result is judged, and a bats -f filter (. for all). A file that runs
/// several programs names them all, the variables and the paths each
/// joined by commas, in the same order; each program goes in beside the
/// others, so one that runs another from its own folder finds this
/// commit's.
///
///   alone  every case passes; a skip fails it like a failure.
///   gtk    as alone, under the headless display the bash lines get: the
///          file loads GTK (theme.bats parses gtk.css with it), or runs a
///          program that does (the welcome, which must stamp and leave
///          before GTK starts, and would crash there with no display).
///   bash   the CLI's front (rust/pulsar-cli), which hands the commands it
///          hasn't ported to the checkout's bash (the file's setup sets
///          PULSAR_SH when the variable is set). The file runs twice, the
///          bash alone (no variable) and through the front, and fails on
///          any case whose result differs (ok, failed, skipped) and on a
///          run cut short. A case of a command whose bash went when the
///          front took it over skips in the bash run ("needs the front",
///          the file's front_only), and the front's run must pass it or
///          skip it for a reason of its own; its skip for want of the
///          front, or a failure, fails the check, but for the published
///          image's own failure in FRONT_ALONE_FAILS, which is listed. A
///          case that fails in both is the published image's, not the
///          front's, and is listed, not failed (on
///          2026-12-03 six: doctor's warn-only gamemode, mangohud and
///          flatpak-gl checks, Settings' Agents page, the Agents app's
///          attach view, and the theme render's real-home check; the
///          Settings case is a crate test now, and the render case runs
///          on the fake dconf, whose real client wrote ~/.cache/dconf).
pub const REAL_TESTS: &str = "tests/agent-gate.bats PULSAR_AGENT_GATE usr/libexec/pulsar/pulsar-agent-gate alone .
tests/rpm-sbom.bats PULSAR_RPM_SBOM usr/libexec/pulsar/rpm-sbom alone .
tests/desktop-commands.bats PULSAR_SCREEN usr/libexec/pulsar/pulsar-screen alone ^(REGRESSION: )?screen[ :]
tests/install-disk.bats PULSAR_INSTALL_DISK usr/libexec/pulsar/pulsar-install-disk alone .
tests/theme.bats PULSAR_THEME,PULSAR_STOCK_STATES,PULSAR_SHEET_FILTER_CHECK,PULSAR_GTK_CSS_PARSE usr/libexec/pulsar/pulsar-theme,usr/libexec/pulsar-test/stock-states,usr/libexec/pulsar-test/sheet-filter-check,usr/libexec/pulsar-test/gtk-css-parse gtk .
tests/welcome.bats PULSAR_THEME,PULSAR_WELCOME,PULSAR_WHATS_NEW usr/libexec/pulsar/pulsar-theme,usr/libexec/pulsar/pulsar-welcome,usr/libexec/pulsar/pulsar_whats_new gtk .
tests/desktop-commands.bats PULSAR_MENU usr/libexec/pulsar/pulsar-menu gtk ^menu:
tests/agents-app.bats PULSAR_AGENTS usr/libexec/pulsar/pulsar-agents gtk .
tests/installer-app.bats PULSAR_INSTALLER usr/libexec/pulsar/pulsar-installer gtk .
tests/pulsar.bats PULSAR_CLI usr/bin/pulsar bash .
tests/theme.bats PULSAR_CLI usr/bin/pulsar bash .
tests/desktop-commands.bats PULSAR_CLI usr/bin/pulsar bash .";

/// The CLI's files load GTK here and there (Settings' Agents page, glass's
/// gtk.css parse), and GTK with no display crashes: on 2026-12-02 runs of
/// them in the published image left python segfaults in the host's crash
/// records. So a bash or gtk line's runs get a display: a private headless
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

/// A case only the front runs that the published image fails whatever runs
/// it (the Agents app's attach view: tmux there asks the private bus for
/// systemd): listed, not failed, when the front's run fails it.
pub const FRONT_ALONE_FAILS: &str = "agent attach from the Agents app: a view of its own";

/// bats' TAP as one line per case, "<number> <name><TAB>ok|fail|skip", or
/// front for a case skipped for want of the front (the file's front_only:
/// its skip says "needs the front") (the original's tap_cases awk, over a
/// here-string of `out`, as $(...) keeps it)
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

/// What a bash line's two runs come to, from their tap_cases.
#[derive(Debug, PartialEq)]
pub struct FrontJudgement {
    /// what the front's run must give: the bash's results, and for a case
    /// only the front runs (front in the bash's), ok, or its own skip, or
    /// a failure of FRONT_ALONE_FAILS; the check fails unless this is the
    /// front's results
    pub want: String,
    /// the cases only the front ran
    pub alone: Vec<String>,
    /// the cases the front's run failed, each marked when the bash's had no
    /// run of it: listed
    pub failed: Vec<String>,
}

/// The original's judgement of a bash line, its awk word for word: `b` and
/// `f` the bash's and the front's tap_cases.
pub fn front_judgement(b: &str, f: &str) -> FrontJudgement {
    let field = |l: &str| -> (String, String) {
        let mut c = l.split('\t');
        (c.next().unwrap_or("").to_string(), c.next().unwrap_or("").to_string())
    };
    // awk -F'\t' 'NR == FNR { f[$1] = $2; next } ...' <(printf '%s\n' "$f") - <<<"$b"
    let mut fr: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    for l in f.split('\n') {
        let (n, st) = field(l);
        fr.insert(n, st);
    }
    let mut want = Vec::new();
    let mut alone = Vec::new();
    for l in b.split('\n') {
        let (n, mut st) = field(l);
        if st == "front" {
            alone.push(n.clone());
            let r = fr.get(&n).cloned().unwrap_or_default();
            st = if r == "skip" || (r == "fail" && n.contains(FRONT_ALONE_FAILS)) { r } else { "ok".into() };
        }
        want.push(format!("{n}\t{st}"));
    }
    let failed: Vec<String> = f
        .split('\n')
        .filter_map(|l| {
            let (n, st) = field(l);
            (st == "fail").then(|| {
                let mark = if alone.contains(&n) { "  (run by the front alone: no bash run to compare)" } else { "" };
                format!("{n}{mark}")
            })
        })
        .collect();
    FrontJudgement { want: want.join("\n"), alone: sub_lines(&alone), failed: sub_lines(&failed) }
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
        // and the CLI's Rust front beside the bash it hands to, with real tmux.
        // In check's container, which has no Rust binaries, these cases skip or
        // run the bash alone. Here each file runs against this commit's
        // program, in the published image, as nobody, with no network
        // (REAL_TESTS).
        if rc == 0 && has_userland(&format!("{clone}/Containerfile")) {
            echo("tests that need this commit's Rust programs, in the published image");
            let home = std::env::var("HOME").unwrap_or_default();
            let bats_dir = format!("{home}/.cache/pulsar-bats/usr");
            let mut digest_v = String::new();
            let mut ok = true;
            if !sh::executable(&format!("{bats_dir}/bin/bats")) {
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
                    // the two are entries now: their code is here
                    "scripts/pulsar-gate",
                    "rust/pulsar-gate",
                    "build/pulsar-build",
                    "rust/gamemode-group",
                    "rust/steam-grants",
                    "rust/flatpak-defaults",
                    "rust/pulsar-esp-fallback",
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
/// passed, 1 at the first that didn't.
fn real_tests(work: &str, clone: &str, bats_dir: &str, digest_v: &str) -> Sh<i32> {
    let crashed = regex::Regex::new(CRASHED).expect("fixed");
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
        // the first program: the bash lines' front, and the one named below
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
        // `vars`: the program's variable (-e), or nothing for the bash alone
        let real_run = |limit: &str, vars: &[String]| -> Sh<(i32, String)> {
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
            a.extend(vars.iter().cloned());
            a.extend(sh::strings(&["-w", "/tmp", &format!("ghcr.io/arclight-digital/pulsar@{digest_v}")]));
            if tmode != "alone" {
                a.extend(sh::strings(&["bash", "-c", REAL_HEADLESS, "real-headless"]));
            }
            a.push("/b/bin/bats".into());
            // node's cases (the Shell's JS) are check's: its node container
            // runs them, and the image has no node, so here they would skip
            if tmode != "bash" {
                a.extend(sh::strings(&["--filter-tags", "!node"]));
            }
            a.extend(sh::strings(&["-f", tfilter, &format!("/r/{tfile}")]));
            let (c, out) = sh::capture_both(NAME, &a, true);
            sh::check()?;
            Ok((c, sh::chomp(&out)))
        };
        let planned_of = |out: &str| out.split('\n').find_map(|l| l.strip_prefix("1..")).unwrap_or("").to_string();
        if tmode == "alone" || tmode == "gtk" {
            let (t_rc, t_out) = real_run("900", &tenv)?;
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
        // bash: the front, which must be the Rust build (a script there
        // would make both runs the bash, and the comparison pass on nothing)
        let mut magic = Vec::new();
        if let Ok(fh) = std::fs::File::open(&tbin) {
            use std::io::Read;
            let _ = fh.take(4).read_to_end(&mut magic);
        }
        if magic != b"\x7fELF" {
            warn(&format!("FAIL: {tfile}: this commit's /{tpath} is not the Rust front (no ELF header)"));
            return Ok(1);
        }
        let (b_rc, b_out) = real_run("1800", &[])?;
        let (f_rc, f_out) = real_run("1800", &sh::strings(&["-e", &format!("{tvar}=/usr/local/libexec/{tprog}")]))?;
        let b_cases = tap_cases(&b_out);
        let f_cases = tap_cases(&f_out);
        let mut why = String::new();
        let mut because = |w: String| {
            if !why.is_empty() {
                why.push_str("; ");
            }
            why.push_str(&w);
        };
        for (run, out, t_rc, cases) in [("bash", &b_out, b_rc, &b_cases), ("front", &f_out, f_rc, &f_cases)] {
            let planned = planned_of(out);
            let n = count_lines(cases).to_string();
            if t_rc == 124 || t_rc == 125 || planned.is_empty() || planned == "0" || n != planned {
                because(format!(
                    "the {run} run was cut short (rc {t_rc}, {n}/{} cases)",
                    if planned.is_empty() { "?" } else { &planned }
                ));
                sh::put(true, &sh::tail(&here(out), 30));
            }
            let hits: Vec<&str> = out.split('\n').filter(|l| crashed.is_match(l)).collect();
            if !hits.is_empty() {
                because(format!("something crashed in the {run} run"));
                for l in hits.iter().take(10) {
                    warn(l);
                }
            }
        }
        let judged = front_judgement(&b_cases, &f_cases);
        if judged.want != f_cases {
            because("the front's results differ from the bash's".into());
            // diff, by name, of the two lists: its < and > lines
            let (a, b) = (format!("{work}/real-cases.bash"), format!("{work}/real-cases.front"));
            let _ = std::fs::write(&a, here(&judged.want));
            let _ = std::fs::write(&b, here(&f_cases));
            let (_, d) = run_io(NAME, &["diff", &a, &b], None, Io::Piped, Io::Inherit, &[]);
            let _ = std::fs::remove_file(&a);
            let _ = std::fs::remove_file(&b);
            for l in String::from_utf8_lossy(&d).split_inclusive('\n') {
                if let Some(r) = l.strip_prefix('<') {
                    sh::put(true, format!("  bash: {r}").as_bytes());
                } else if let Some(r) = l.strip_prefix('>') {
                    sh::put(true, format!("  front:{r}").as_bytes());
                }
            }
        }
        if !why.is_empty() {
            warn(&format!("FAIL: {tfile}, the bash and this commit's front: {why}"));
            return Ok(1);
        }
        // failed in both runs, or failed in the front's where the bash's had
        // no run of it: listed, with which
        let both = &judged.failed;
        let ends = |s: &str| f_cases.split('\n').filter(|l| l.ends_with(s)).count();
        echo(&format!(
            "  {tfile}: {} cases, the front's as the bash's: {} ok, {} skipped, {} run by the front alone, {} failed (the published image's)",
            count_lines(&f_cases),
            ends("\tok"),
            ends("\tskip"),
            judged.alone.iter().filter(|l| !l.is_empty()).count(),
            both.iter().filter(|l| !l.is_empty()).count()
        ));
        for c in both {
            echo(&format!("    {c}"));
        }
    }
    Ok(0)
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
