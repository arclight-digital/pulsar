//! builder-check -- check.sh on a real builder, for a commit, before it
//! reaches main.
//!
//! Not the routine any more: each check bills a full hour of a dedicated
//! 8-core instance, however short (116 of them cost $27.66 in November 2026).
//! root-check is the gate now; run this only when Nick asks for a builder.
//!
//! Four nightlies in a row (2026-10-11/12) failed on tests that passed at a
//! desk and in root-check's container. Each fix was checked against one of
//! those stand-ins, and each night found the next thing only the builder has:
//! the nightly's exported environment, real root and loop devices, /tmp in
//! RAM on a 16 GB VM. So the answer that counts comes from the machine: the
//! build host boots a builder from the nightly's own image, plan and scripts,
//! runs nightly.sh --check there (everything up to and including check.sh,
//! exactly as the night does it), and reports back. See infra's
//! spawn-builder.sh --kind check.
//!
//!   pulsar-gate builder-check            check HEAD
//!   pulsar-gate builder-check <commit>   check that commit
//!
//! The commit goes to GitHub on a throwaway branch, check/<sha>, because the
//! builder clones from there; the branch is deleted when the check ends. Only
//! committed work is checked. A pass is recorded in .git/builder-checks, which
//! scripts/hooks/pre-push accepts beside root-check's local-checks.
//!
//! Exit 0 passed, 1 failed, 2 could not run the check at all.
//! (Port of scripts/builder-check.sh.)

use crate::sh::{self, capture, e, echo, run_io, warn, Io, Sh, Stop};

const NAME: &str = "builder-check";

struct Trap {
    runlog: Option<String>,
    branch: String,
}

impl Trap {
    /// the EXIT trap
    fn run(&mut self) {
        let Some(runlog) = self.runlog.take() else { return };
        let _ = std::fs::remove_file(&runlog);
        let (c, _) = run_io(
            NAME,
            &["git", "push", "-q", "origin", &format!(":refs/heads/{}", self.branch)],
            None,
            Io::Inherit,
            Io::Null,
            &[],
        );
        if c != 0 {
            warn(&format!("note: could not delete {}; delete it by hand", self.branch));
        }
    }
}

pub fn main(argv: &[String]) -> i32 {
    sh::catch_fatal();
    let mut trap = Trap { runlog: None, branch: String::new() };
    let r = body(argv, &mut trap);
    trap.run();
    sh::end(r)
}

struct Host {
    host: String,
}

impl Host {
    /// ssh -o BatchMode=yes -o ConnectTimeout=15 HOST "$@", its status and
    /// output
    fn capture(&self, cmd: &str) -> (i32, String) {
        capture(NAME, &["ssh", "-o", "BatchMode=yes", "-o", "ConnectTimeout=15", &self.host, cmd], Io::Inherit)
    }
    fn run(&self, cmd: &str) -> i32 {
        sh::run(NAME, &["ssh", "-o", "BatchMode=yes", "-o", "ConnectTimeout=15", &self.host, cmd])
    }
    /// x="$(on_host ...)" under set -e
    fn value(&self, cmd: &str) -> Sh<String> {
        let (c, out) = self.capture(cmd);
        e(c)?;
        Ok(out)
    }
}

/// One run of the check: start the unit, follow this run's journal until it's
/// done, leave the run's log in `runlog`.
fn run_check(h: &Host, unit: &str, runlog: &str) -> Sh<()> {
    // A unit that ran before keeps its last invocation id until the new run
    // starts, so this run is the first id that is not that one.
    let show_id = format!("systemctl show -p InvocationID --value {unit}");
    let previous = h.value(&show_id)?;
    let start = format!("sudo -n systemctl reset-failed {unit} 2>/dev/null; sudo -n systemctl start --no-block {unit}");
    if h.run(&start) != 0 {
        sh::check()?;
        warn(&format!("could not start {unit} on {}", h.host));
        return Err(Stop::Exit(2));
    }
    let mut invocation = String::new();
    for _ in 0..20 {
        invocation = h.value(&show_id)?;
        if !invocation.is_empty() && invocation != previous {
            break;
        }
        invocation.clear();
        sh::sleep(NAME, "1");
        sh::check()?;
    }
    if invocation.is_empty() {
        warn(&format!("{unit} did not start on {}", h.host));
        return Err(Stop::Exit(2));
    }
    echo(&format!("started {unit} on {}; a builder takes about five minutes to boot", h.host));
    if std::fs::write(runlog, b"").is_err() {
        warn(&format!("{NAME}: {runlog}: No such file or directory"));
        return Err(Stop::Exit(1));
    }
    let mut shown = 0usize;
    loop {
        let state = h.value(&format!("systemctl show -p ActiveState --value {unit}"))?;
        let (_, lines) = h.capture(&format!("sudo -n journalctl -q -o cat _SYSTEMD_INVOCATION_ID={invocation}"));
        sh::check()?;
        // printf '%s\n' "${lines}" | wc -l: one line at least
        let text = format!("{lines}\n");
        let total = text.matches('\n').count();
        if total > shown {
            let new: String = text.split_inclusive('\n').skip(shown).collect();
            sh::put(false, new.as_bytes());
            use std::io::Write;
            if let Ok(mut f) = std::fs::OpenOptions::new().append(true).create(true).open(runlog) {
                let _ = f.write_all(new.as_bytes());
            }
            shown = total;
        }
        match state.as_str() {
            "activating" | "active" | "reloading" => {
                sh::sleep(NAME, "15");
                sh::check()?;
            }
            _ => break,
        }
    }
    Ok(())
}

fn body(argv: &[String], trap: &mut Trap) -> Sh<i32> {
    let host = match std::env::var("HELIOS_HOST") {
        Ok(h) if !h.is_empty() => h,
        _ => "vhelios".into(),
    };
    let repo = crate::default_repo();
    if std::env::set_current_dir(&repo).is_err() {
        warn(&format!("{NAME}: cd: {repo}: No such file or directory"));
        return Err(Stop::Exit(1));
    }
    let arg1 = argv.first().cloned().unwrap_or_default();
    let rev = format!("{}^{{commit}}", if arg1.is_empty() { "HEAD" } else { &arg1 });
    let (c, sha) = capture(NAME, &["git", "rev-parse", "--verify", &rev], Io::Inherit);
    sh::check()?;
    if c != 0 {
        return Err(Stop::Exit(2));
    }
    let short: String = sha.chars().take(12).collect();
    let branch = format!("check/{short}");
    let unit = format!("pulsar-check@{sha}.service");
    let (c, common) = capture(NAME, &["git", "rev-parse", "--git-common-dir"], Io::Inherit);
    e(c)?;
    let record = format!("{common}/builder-checks");

    if arg1.is_empty() && sh::run(NAME, &["git", "diff", "--quiet", "HEAD"]) != 0 {
        warn(&format!("note: uncommitted changes are not part of this check; it checks {short}"));
    }
    sh::check()?;
    let h = Host { host };

    echo(&format!("pushing {short} to {branch}, where the builder clones it from"));
    let (c, _) = run_io(NAME, &["git", "push", "-q", "origin", &format!("{sha}:refs/heads/{branch}")], None, Io::Inherit, Io::Inherit, &[]);
    sh::check()?;
    if c != 0 {
        warn(&format!("could not push {branch}"));
        return Err(Stop::Exit(2));
    }

    let (c, runlog) = capture(NAME, &["mktemp"], Io::Inherit);
    e(c)?;
    trap.runlog = Some(runlog.clone());
    trap.branch = branch;

    let result_cmd = format!("systemctl show -p Result --value {unit}");
    run_check(&h, &unit, &runlog)?;
    // A builder whose network never came up ("secrets not delivered": helios
    // could not reach it over the VPC; 2026-10-16, -17, 11-18 twice, 11-19) says
    // nothing about the commit, and a fresh instance has cured it every time. So
    // once more, on a new one, before calling the check failed.
    let (_, first) = h.capture(&result_cmd);
    sh::check()?;
    if first != "success" {
        let log = std::fs::read(&runlog).unwrap_or_default();
        if String::from_utf8_lossy(&log).contains("secrets not delivered") {
            echo("the builder never came up on the network; trying once more on a fresh one");
            run_check(&h, &unit, &runlog)?;
        }
    }

    let result = h.value(&result_cmd)?;
    if result == "success" {
        let (_, date) = capture(NAME, &["date", "-u", "-Iseconds"], Io::Inherit);
        let line = format!("{sha} passed {date}\n");
        let wrote = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&record)
            .and_then(|mut f| std::io::Write::write_all(&mut f, line.as_bytes()));
        if wrote.is_err() {
            warn(&format!("{NAME}: {record}: No such file or directory"));
            return Err(Stop::Exit(1));
        }
        echo(&format!("builder check: {short} PASSED"));
        return Ok(0);
    }
    warn(&format!("builder check: {short} FAILED ({result})"));
    Err(Stop::Exit(1))
}
