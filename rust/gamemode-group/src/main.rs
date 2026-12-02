//! gamemode-group: every human account in the gamemode group, once.
//!
//! gamemode's renice only works for members (its limits.d grant is
//! @gamemode). The group ships image-only, so it is copied into /etc/group
//! first; then each human account (uid 1000 and up, not nobody, with a login
//! shell) is added. The stamp is written only when every one of them is in,
//! so pulsar-gamemode-group.service runs again until then (first boot has
//! no accounts yet). Renice takes effect at an account's next login.
//!
//! Why it can't help the first session: PAM resolves supplementary groups
//! at login and the session keeps them. On a fresh install the account
//! exists only once gnome-initial-setup is done, well after
//! multi-user.target, so the unit's first pass finds nobody and retries; by
//! the time it succeeds the user's session predates the group. So the unit
//! does not try to time itself after a login.
//!
//! What it does not do: an account made after the stamp is not enrolled.
//! `pulsar setup gamemode` runs this again, and running it again is
//! harmless.
//! (Port of scripts/gamemode-group.sh; same checks, same lines.)

use std::process::{Command, ExitCode};

const GROUP: &str = "gamemode";

fn env_or(var: &str, default: &str) -> String {
    std::env::var(var).unwrap_or_else(|_| default.to_string())
}

fn fail(msg: &str) -> ExitCode {
    eprintln!("gamemode-group: {msg}");
    ExitCode::FAILURE
}

fn stdout(cmd: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(cmd).args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).to_string())
}

/// grep -rqs "@gamemode" over a folder (recursively) and a file.
fn granted(dir: &str, file: &str) -> bool {
    fn walk(p: &std::path::Path) -> bool {
        if p.is_dir() {
            std::fs::read_dir(p).map_or(false, |rd| rd.filter_map(|e| e.ok()).any(|e| walk(&e.path())))
        } else {
            std::fs::read(p).map_or(false, |b| String::from_utf8_lossy(&b).contains("@gamemode"))
        }
    }
    walk(std::path::Path::new(dir)) || walk(std::path::Path::new(file))
}

fn in_group(user: &str) -> bool {
    stdout("id", &["-nG", user]).map_or(false, |g| g.split_whitespace().any(|x| x == GROUP))
}

/// The human accounts: uid >= 1000, not 65534, a shell that isn't nologin or
/// false; from the files database, sorted, each once.
fn humans() -> Vec<String> {
    let passwd = stdout("getent", &["-s", "files", "passwd"]).unwrap_or_default();
    let mut v: Vec<String> = passwd
        .lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.split(':').collect();
            let uid: u32 = f.get(2)?.parse().ok()?;
            let shell = f.get(6).copied().unwrap_or("");
            (uid >= 1000 && uid != 65534 && !shell.ends_with("nologin") && !shell.ends_with("/false"))
                .then(|| f[0].to_string())
        })
        .collect();
    v.sort();
    v.dedup();
    v
}

fn main() -> ExitCode {
    let stamp_dir = env_or("PULSAR_STATE_DIR", "/var/lib/pulsar");
    let stamp = format!("{stamp_dir}/gamemode-group-enrolled");
    let limits_dir = env_or("PULSAR_LIMITS_DIR", "/etc/security/limits.d");
    let limits_conf = env_or("PULSAR_LIMITS_CONF", "/etc/security/limits.conf");
    let etc_group = env_or("PULSAR_ETC_GROUP", "/etc/group");

    if stdout("id", &["-u"]).map(|s| s.trim().to_string()).as_deref() != Some("0") {
        return fail("must run as root");
    }
    let Some(entry) = stdout("getent", &["group", GROUP]) else {
        return fail(&format!("no '{GROUP}' group; the gamemode package no longer creates it"));
    };
    if !granted(&limits_dir, &limits_conf) {
        return fail(&format!("no '@{GROUP}' nice grant in limits.d; renice=10 would be inert"));
    }
    let listed = std::fs::read_to_string(&etc_group)
        .map_or(false, |t| t.lines().any(|l| l.starts_with(&format!("{GROUP}:"))));
    if !listed {
        let appended = std::fs::OpenOptions::new()
            .append(true)
            .open(&etc_group)
            .and_then(|mut f| std::io::Write::write_all(&mut f, entry.as_bytes()));
        if appended.is_err() {
            return fail(&format!("could not write {GROUP} into {etc_group}"));
        }
        println!("gamemode-group: copied {GROUP} into {etc_group} (it was image-only)");
    }
    let humans = humans();
    if humans.is_empty() {
        return fail("no human accounts yet; nothing to enrol");
    }
    for user in &humans {
        if in_group(user) {
            println!("gamemode-group: {user} already in {GROUP}");
            continue;
        }
        if Command::new("usermod").args(["-aG", GROUP, user]).status().map_or(false, |s| s.success()) {
            println!("gamemode-group: enrolled {user} in {GROUP}");
        } else {
            eprintln!("gamemode-group: failed to enrol {user}");
        }
    }
    let missing: Vec<&String> = humans.iter().filter(|u| !in_group(u)).collect();
    if !missing.is_empty() {
        eprintln!("gamemode-group: {} of {} accounts are still not in {GROUP}:", missing.len(), humans.len());
        for u in &missing {
            eprintln!("  {u}");
        }
        return fail("no stamp written, so the service will try again");
    }
    if std::fs::create_dir_all(&stamp_dir).is_err() || std::fs::write(&stamp, b"").is_err() {
        return fail(&format!("could not write {stamp}"));
    }
    println!("gamemode-group: {} account(s) in {GROUP}; stamped {stamp}", humans.len());
    println!("gamemode-group: renice takes effect at each account's NEXT login");
    ExitCode::SUCCESS
}
