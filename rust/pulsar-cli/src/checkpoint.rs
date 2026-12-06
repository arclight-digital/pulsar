//! pulsar checkpoint: "undo what just happened to the system" as one
//! command. The image half of that is already true (every system change
//! is a new deployment, the old one a reboot away); /etc is not: it is
//! writable, per deployment and merged forward into each new one, so
//! rollback is no way to take one edit back. A checkpoint keeps /etc
//! (etc.tar with owners, modes, ACLs and SELinux labels, etc.manifest to
//! diff against, meta.json with the booted deployment) under
//! /var/lib/pulsar/checkpoints, root only, 0700, and pins the booted
//! deployment so it can't be cleaned up from under it. It also keeps the
//! settings of whoever ran sudo (the top-level dotfiles, ~/.config less
//! its caches, ~/.local/bin and ~/.ssh) as home.tar and home.manifest,
//! every read and write of them run as that user, never as root.
//!
//! restore puts back what changed or was deleted since, lists what was
//! added and leaves it, and discards a deployment staged since; it never
//! reboots. diff shows the same, and drop unpins only a pin its
//! checkpoint made.
//!
//! The commands it runs are the ones that act on the system or answer
//! for it: find (what is in /etc, and which checkpoints there are), tar,
//! date (a checkpoint's id), id, getent, runuser, rpm-ostree and ostree.
//! The home's list and manifest come from find and sha256sum run as the
//! home's owner, so root never reads a user's file, and never looks up a
//! path in a folder the user can swap. The rest is done here: hashing
//! /etc's files, joining and sorting a manifest's lines, comparing
//! manifests, the lists handed to tar.
//! The changed paths stay bytes throughout, so a name that isn't UTF-8 is
//! restored as it is. A command the run can't go on without ends it with
//! that command's status; a file that can't be written ends it with one
//! line saying why.

use crate::common::{self, die, exit_unless_ok, exit, or_die, out, out_bytes};
use crate::front::Line;
use crate::run;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::fs::File;
use std::io::{Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};

/// tar's flags for /etc: numeric owners, xattrs, ACLs and SELinux labels.
const TAR_META: &[&str] = &["--numeric-owner", "--xattrs", "--xattrs-include=*", "--acls", "--selinux"];

/// The folders that are caches wherever they are in the settings: find
/// does not go into one, or list it.
const CACHES: &[&str] = &[
    "(", "-type", "d", "(", "-iname", "*cache*", "-o", "-name", "GPUCache", "-o", "-name", "CachedData", "-o", "-name",
    "Service Worker", "-o", "-name", "Crashpad", "-o", "-name", "blob_storage", ")", "-prune", ")",
];

/// A line of a manifest as find writes it: path, type, mode, uid:gid and
/// a link's target, tabs between.
const MANIFEST_LINE: &str = "%p\\t%y\\t%m\\t%U:%G\\t%l\\n";

/// What is read out of rpm-ostree's status and a checkpoint's meta.json
/// (crate::jv). A None is a value of the wrong shape.
mod prog {
    use crate::jv::{self, Value};

    /// `[.deployments[]? | select(.<k> == true)][0]`
    fn deployment<'a>(v: &'a Value, k: &str) -> Option<Option<&'a Value>> {
        let mut first = None;
        for d in jv::items_opt(jv::key(v, "deployments")?) {
            if jv::key(d, k)? == &Value::Bool(true) && first.is_none() {
                first = Some(d);
            }
        }
        Some(first)
    }

    /// `[.deployments[]? | select(.booted == true)][0].<k> // <or>`
    pub fn booted(v: &Value, k: &str, or: Value) -> Option<Value> {
        Some(match deployment(v, "booted")? {
            Some(d) => jv::alt(jv::key(d, k)?, or),
            None => or,
        })
    }

    /// `[.deployments[]?.checksum] | index($c) // empty`
    pub fn index(v: &Value, c: &str) -> Option<Option<usize>> {
        let mut at = None;
        for (i, d) in jv::items_opt(jv::key(v, "deployments")?).into_iter().enumerate() {
            if jv::key(d, "checksum")?.as_str() == Some(c) && at.is_none() {
                at = Some(i);
            }
        }
        Some(at)
    }

    /// `.home // empty | "\(.user)\t\(.path)"`
    pub fn home(v: &Value) -> Option<Vec<String>> {
        let h = jv::key(v, "home")?;
        if !jv::truthy(h) {
            return Some(Vec::new());
        }
        Some(vec![format!("{}\t{}", jv::raw(jv::key(h, "user")?), jv::raw(jv::key(h, "path")?))])
    }

    /// A checkpoint's line in `checkpoint list`.
    pub fn listed(v: &Value) -> Option<Vec<String>> {
        Some(vec![format!(
            "{}  {}  {}  {}",
            jv::raw(jv::key(v, "id")?),
            jv::raw(&jv::alt(jv::path(v, &["deployment", "version"])?, Value::from("?"))),
            if jv::truthy(jv::key(v, "pinned_by_checkpoint")?) { "pinned" } else { "-" },
            jv::raw(jv::key(v, "note")?)
        )])
    }

    /// What happened to the OS since the checkpoint of deployment `c`, a
    /// line for each.
    pub fn state(v: &Value, c: &str) -> Option<Vec<String>> {
        let want = Value::from(c);
        let b = booted(v, "checksum", Value::from(""))?;
        let s = deployment(v, "staged")?.filter(|s| jv::truthy(s));
        let mut out = Vec::new();
        if let Some(s) = s {
            if jv::key(s, "checksum")? != &want {
                out.push(format!(
                    "staged\ta new deployment ({}) is staged since the checkpoint",
                    jv::raw(&jv::alt(jv::key(s, "version")?, Value::from("?")))
                ));
            }
        }
        if b != want {
            let mut there = false;
            for d in jv::items_opt(jv::key(v, "deployments")?) {
                if jv::key(d, "checksum")? == &want {
                    there = true;
                    break;
                }
            }
            out.push(
                if there {
                    "booted\tthe booted deployment is not the checkpoint's; that one is still present"
                } else {
                    "gone\tthe checkpoint's deployment is no longer on disk"
                }
                .to_string(),
            );
        }
        Some(out)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// What jq 1.8.2 printed for the programs these replaced.
        #[test]
        fn the_deployment_programs_are_as_jq_had_them() {
            let v = jv::value(br#"{"deployments":[{"checksum":"s","staged":true,"version":"45.2"},{"checksum":"b","booted":true,"version":"45.1","pinned":true},{"checksum":"c"},null]}"#).unwrap();
            assert_eq!(booted(&v, "checksum", Value::from("")), Some(Value::from("b")));
            assert_eq!(booted(&v, "pinned", Value::Bool(false)), Some(Value::Bool(true)));
            assert_eq!(index(&v, "b"), Some(Some(1)));
            assert_eq!(index(&v, "x"), Some(None));
            assert_eq!(
                state(&v, "c").unwrap(),
                ["staged\ta new deployment (45.2) is staged since the checkpoint", "booted\tthe booted deployment is not the checkpoint's; that one is still present"]
            );
            assert_eq!(state(&v, "x").unwrap()[1], "gone\tthe checkpoint's deployment is no longer on disk");
            assert_eq!(state(&v, "b").unwrap(), ["staged\ta new deployment (45.2) is staged since the checkpoint"]);
            assert_eq!(state(&v, "s").unwrap(), ["booted\tthe booted deployment is not the checkpoint's; that one is still present"]);
            let empty = jv::value(b"{}").unwrap();
            assert_eq!(booted(&empty, "checksum", Value::from("")), Some(Value::from("")));
            assert_eq!(state(&empty, "c").unwrap(), ["gone\tthe checkpoint's deployment is no longer on disk"]);
            assert_eq!(booted(&jv::value(br#"{"deployments":["x"]}"#).unwrap(), "checksum", Value::Null), None);
            let m = jv::value(br#"{"id":"i","deployment":{"version":null},"pinned_by_checkpoint":true,"note":"","home":{"user":"u","path":"/h"}}"#).unwrap();
            assert_eq!(listed(&m).unwrap(), ["i  ?  pinned  "]);
            assert_eq!(home(&m).unwrap(), ["u\t/h"]);
            assert_eq!(home(&empty).unwrap(), Vec::<String>::new());
        }
    }
}

const HELP: &str = r#"usage: sudo pulsar checkpoint [--no-home] [note]
                                           snapshot /etc and your settings, and pin
                                           the booted deployment. --no-home, first
                                           on the line: /etc only
       sudo pulsar checkpoint list         id, build, whether it pinned, note
       sudo pulsar checkpoint diff [id]    what changed in /etc, your settings and
                                           the deployment since (default: the newest)
       sudo pulsar checkpoint restore <id> put back changed and deleted files,
                                           discard a deployment staged since
       sudo pulsar checkpoint drop <id>    delete it, unpinning what it pinned

"Your settings" are the dotfiles in your home folder, ~/.config (minus
folders with "cache" in the name, Service Worker, Crashpad and blob_storage),
~/.local/bin and ~/.ssh, for whoever ran sudo. Settings over 512 MB are
skipped. Documents, projects, ~/.local/share, /var and Flatpak data are not
included. restore does not reboot and does not delete files added since (it
lists them). Why to take one before an agent runs:
https://getpulsar.dev/docs/agents#guard
"#;

fn checkpoints() -> String {
    common::env_or("PULSAR_CHECKPOINTS", "/var/lib/pulsar/checkpoints")
}

fn etc_root() -> String {
    common::env_or("PULSAR_ETC", "/etc")
}

/// A snapshot of the home over this is skipped with a note rather than
/// filling the disk: settings are megabytes, and a gigabyte of them is an
/// app keeping a cache where it should not. The limit as it is set.
fn home_max() -> String {
    common::env_or("PULSAR_CHECKPOINT_HOME_MAX", "536870912")
}

/// The limit as a number; the default for a value that isn't one.
fn home_limit(max: &str) -> i64 {
    common::int(max).unwrap_or(536870912)
}

// ---- small things -----------------------------------------------------------

/// One change since a checkpoint: changed, added or removed, and the path
/// as find named it (./ssh/sshd_config), in bytes.
type Change = (&'static str, Vec<u8>);

/// The lines of a manifest or of a command's output.
fn lines(b: &[u8]) -> impl Iterator<Item = &[u8]> {
    b.split_inclusive(|&c| c == b'\n').map(|l| l.strip_suffix(b"\n").unwrap_or(l))
}

/// A line's nth field between tabs; empty when it has fewer.
fn field(line: &[u8], n: usize) -> &[u8] {
    line.split(|&c| c == b'\t').nth(n).unwrap_or(b"")
}

/// A change's path as it is shown: under /etc/ or ~/ where find said "./".
fn rooted(path: &[u8], root: &str) -> Vec<u8> {
    match path.strip_prefix(b"./") {
        Some(rest) => [root.as_bytes(), rest].concat(),
        None => path.to_vec(),
    }
}

/// Runs `f` with a umask of 077: what it makes is root's alone.
fn with_umask<R>(f: impl FnOnce() -> R) -> R {
    let old = unsafe { libc::umask(0o077) };
    let r = f();
    unsafe { libc::umask(old) };
    r
}

/// A file to write, made new or emptied; a line saying why, and None,
/// when it can't be.
fn created(path: &str) -> Option<File> {
    match File::create(path) {
        Ok(f) => Some(f),
        Err(e) => {
            eprintln!("pulsar: {path}: {e}");
            None
        }
    }
}

/// A saved manifest's bytes. One that can't be read, or has nothing in it,
/// ends the run: compared with it, every path would read as changed.
fn saved(path: &str) -> Vec<u8> {
    match std::fs::read(path) {
        Ok(b) if !b.is_empty() => b,
        Ok(_) => die(&format!("{path} is empty: this checkpoint can't be compared; nothing changed")),
        Err(e) => die(&format!("{path}: {e}: this checkpoint can't be compared; nothing changed")),
    }
}

/// The SHA-256 of a file's bytes, in hex.
fn sha256_of(path: &Path) -> std::io::Result<String> {
    let mut f = File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = [0u8; 65536];
    loop {
        match f.read(&mut buf)? {
            0 => break,
            n => h.update(&buf[..n]),
        }
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// The lines a value of a JSON file gives, joined, and 0; or 5 where the
/// file doesn't read as JSON or `f` has no answer (said unless `quiet`).
fn of_file<F: FnMut(&crate::jv::Value) -> Option<Vec<String>>>(file: &str, quiet: bool, f: F) -> (i32, String) {
    let (st, o) = crate::jv::each(crate::jv::file_values(file), f);
    if st != 0 && !quiet {
        eprintln!("pulsar: {file}: not read as the JSON it should be");
    }
    (st, o.trim_end_matches('\n').to_string())
}

/// of_file for JSON text in hand, and never a line about it.
fn of_js<F: FnMut(&crate::jv::Value) -> Option<Vec<String>>>(js: &[u8], f: F) -> (i32, String) {
    let (st, o) = crate::jv::each(crate::jv::values(js), f);
    (st, o.trim_end_matches('\n').to_string())
}

/// `rpm-ostree status --json`, or {} when it fails.
fn ostree_status() -> Vec<u8> {
    let (st, o) = run::capture(Command::new("rpm-ostree").args(["status", "--json"]), None, true);
    if st == 0 {
        o
    } else {
        b"{}".to_vec()
    }
}

/// A command run as the home's owner. When that is who we already are
/// (the tests, in a user namespace where the tmpdir maps to root), it
/// runs directly. The user's own UID, not the home's owner: a home owned
/// by root must not make this run as root.
fn as_owner(user: &str, prog: &str, args: &[&str]) -> Command {
    let (_, theirs) = run::text(Command::new("id").args(["-u", "--", user]), None, true);
    let (_, mine) = run::text(Command::new("id").arg("-u"), None, false);
    if theirs == mine {
        let mut c = Command::new(prog);
        c.args(args);
        c
    } else {
        let mut c = Command::new("runuser");
        c.args(["-u", user, "--", prog]).args(args);
        c
    }
}

// ---- manifests --------------------------------------------------------------

/// The /etc manifest: for each path under it, a line of path <TAB> type
/// <TAB> mode <TAB> uid:gid <TAB> the SHA-256 of a file's bytes, or a
/// link's target (mtime left out on purpose: a file touched but unchanged
/// is not a change), sorted by bytes. find names the paths and stays on
/// /etc's filesystem; its status comes back with the lines, 1 when /etc
/// can't be listed at all.
fn etc_manifest() -> (i32, Vec<u8>) {
    let etc = etc_root();
    if let Err(e) = std::fs::read_dir(&etc) {
        eprintln!("pulsar: {etc}: {e}");
        return (1, Vec::new());
    }
    // The files to hash, a NUL after each: a name is taken as it is (one
    // with a backslash, as systemd escapes a unit's "-", or a newline).
    let (_, files) =
        run::capture(Command::new("find").args([".", "-xdev", "-type", "f", "-print0"]).current_dir(&etc), None, false);
    let mut sums: HashMap<&[u8], String> = HashMap::new();
    for name in files.split(|&c| c == 0).filter(|n| !n.is_empty()) {
        // one that can't be read has no hash, and is not a failure
        if let Ok(h) = sha256_of(&Path::new(&etc).join(OsStr::from_bytes(name))) {
            sums.insert(name, h);
        }
    }
    let (st, listed) = run::capture(
        Command::new("find").args([".", "-xdev", "-printf", MANIFEST_LINE]).current_dir(&etc),
        None,
        true,
    );
    (st, manifest_lines(&listed, &sums))
}

/// A manifest from what find listed (MANIFEST_LINE): a file's last field
/// is its hash, nothing for one that has none; the lines sorted by bytes.
fn manifest_lines(listed: &[u8], sums: &HashMap<&[u8], String>) -> Vec<u8> {
    let mut rows: Vec<Vec<u8>> = lines(listed)
        .map(|l| {
            let last = if field(l, 1) == b"f" { sums.get(field(l, 0)).map_or(&b""[..], |h| h.as_bytes()) } else { field(l, 4) };
            [field(l, 0), field(l, 1), field(l, 2), field(l, 3), last].join(&b'\t')
        })
        .collect();
    rows.sort();
    rows.iter().flat_map(|r| r.iter().copied().chain([b'\n'])).collect()
}

/// What changed between two manifests, sorted by path: a path whose line
/// differs is changed, one only in `now` added, one only in `old` removed.
/// A path listed twice counts by its last line.
fn manifest_diff(old: &[u8], now: &[u8]) -> Vec<Change> {
    let was: HashMap<&[u8], &[u8]> = lines(old).map(|l| (field(l, 0), l)).collect();
    let mut seen: HashSet<&[u8]> = HashSet::new();
    let mut out: Vec<Change> = Vec::new();
    for l in lines(now) {
        let p = field(l, 0);
        seen.insert(p);
        match was.get(p) {
            None => out.push(("added", p.to_vec())),
            Some(o) if *o != l => out.push(("changed", p.to_vec())),
            Some(_) => {}
        }
    }
    out.extend(was.keys().filter(|p| !seen.contains(*p)).map(|p| ("removed", p.to_vec())));
    out.sort_by(|a, b| a.1.cmp(&b.1).then(a.0.cmp(b.0)));
    out
}

/// What changed in /etc since the checkpoint in `dir`.
fn etc_changes(dir: &str) -> Vec<Change> {
    manifest_diff(&saved(&format!("{dir}/etc.manifest")), &etc_manifest().1)
}

/// The paths tar puts back, a NUL after each: the changed and the removed.
fn to_restore(changes: &[Change]) -> Vec<u8> {
    changes.iter().filter(|c| c.0 != "added").flat_map(|c| c.1.iter().copied().chain([0])).collect()
}

/// The changes as `checkpoint diff` lists them.
fn show_changes(changes: &[Change], root: &str) {
    for (kind, path) in changes {
        // /etc or the home itself has no "./" to stand for
        let gap = if path.starts_with(b"./") { "  " } else { "\t" };
        out_bytes(&[format!("  {kind}{gap}").as_bytes(), &rooted(path, root)[..], &b"\n"[..]].concat());
    }
}

/// What restore put back, and (with `added`) what it left in place.
fn show_restored(changes: &[Change], root: &str, added: bool) {
    for (kind, path) in changes.iter().filter(|c| (c.0 == "added") == added) {
        let lead = if added { "  ".to_string() } else { format!("  {kind}  ") };
        out_bytes(&[lead.as_bytes(), &rooted(path, root)[..], &b"\n"[..]].concat());
    }
}

// ---- the home half ----------------------------------------------------------

/// Whoever ran sudo (or pkexec), and a status; empty when there is none
/// (root logged in as itself has no one to protect).
fn home_user() -> (i32, String) {
    let u = common::env_str("PULSAR_CHECKPOINT_USER");
    if !u.is_empty() {
        return (0, u.trim_end_matches('\n').to_string());
    }
    let s = common::env_str("SUDO_USER");
    if !s.is_empty() && s != "root" {
        return (0, s.trim_end_matches('\n').to_string());
    }
    let p = common::env_str("PKEXEC_UID");
    if !p.is_empty() && p != "0" {
        return run::text(Command::new("id").args(["-nu", &p]), None, true);
    }
    (0, String::new())
}

/// A user's home folder, from PULSAR_CHECKPOINT_HOME or the passwd
/// database, and getent's status.
fn home_dir_of(user: &str) -> (i32, String) {
    let h = common::env_str("PULSAR_CHECKPOINT_HOME");
    if !h.is_empty() {
        return (0, h.trim_end_matches('\n').to_string());
    }
    let (st, o) = run::text(Command::new("getent").args(["passwd", user]), None, true);
    (st, o.split('\n').next().and_then(|l| l.split(':').nth(5)).unwrap_or("").to_string())
}

/// find, started in the home by its owner (env -C: the owner is who
/// enters the home, and find comes back to where it started).
fn find_as_owner(user: &str, hdir: &str, args: &[&str]) -> Command {
    as_owner(user, "env", &[&["-C", hdir, "find"], args].concat())
}

/// What counts as settings, a NUL after each path, relative to the home:
/// the top-level dotfiles, and ~/.config (less anything that is a cache),
/// ~/.local/bin and ~/.ssh. Folders are listed too, so their modes come
/// back; sockets and pipes are not files to keep. find, run as the user,
/// says what each name is: a link is listed as a link and never followed,
/// and ~/.local itself is listed, so a link put in its place shows as a
/// change. `quiet`: what find says on stderr is dropped.
fn home_list(user: &str, hdir: &str, quiet: bool) -> Vec<u8> {
    let find = |args: &[&str]| -> Vec<u8> {
        let mut c = find_as_owner(user, hdir, args);
        if quiet {
            c.stderr(Stdio::null());
        }
        run::capture(&mut c, None, false).1
    };
    // each dot name at the top: its type, its type through a link, its path
    let top = find(&[".", "-mindepth", "1", "-maxdepth", "1", "-name", ".?*", "-printf", "%y%Y%p\\0"]);
    let top: Vec<(u8, u8, &[u8])> = top.split(|&c| c == 0).filter(|r| r.len() > 2).map(|r| (r[0], r[1], &r[2..])).collect();
    let is = |path: &[u8], kind: fn(&(u8, u8, &[u8])) -> u8| top.iter().any(|r| r.2 == path && kind(r) == b'd');
    let mut list: Vec<u8> = Vec::new();
    for (_, _, path) in top.iter().filter(|r| matches!(r.0, b'f' | b'l')) {
        list.extend_from_slice(path);
        list.push(0);
    }
    // ~/.local when it is a folder itself
    let local = is(b"./.local", |r| r.0);
    if local {
        list.extend_from_slice(b"./.local\0");
    }
    // the folders walked: each when it is a folder, a link to one counted;
    // ~/.local/bin only under a ~/.local that is no link
    let mut walked: Vec<&str> = Vec::new();
    if is(b"./.config", |r| r.1) {
        walked.push("./.config");
    }
    if local && find(&["./.local", "-mindepth", "1", "-maxdepth", "1", "-name", "bin", "-printf", "%Y"]) == b"d" {
        walked.push("./.local/bin");
    }
    if is(b"./.ssh", |r| r.1) {
        walked.push("./.ssh");
    }
    if !walked.is_empty() {
        list.extend(find(&[&walked[..], &["-xdev"], CACHES, &["-o", "(", "!", "-type", "s", "!", "-type", "p", "-print0", ")"]].concat()));
    }
    list
}

/// The same lines as the /etc manifest for the paths of a list (a NUL
/// after each), measured as the user: find says what each is, and
/// sha256sum, started by find for the plain files, hashes them. A path
/// that is gone since, or a file the user can't read, is passed over.
/// The status is 1 when find could not be started in the home.
fn home_manifest(user: &str, hdir: &str, list: &[u8]) -> (i32, Vec<u8>) {
    if list.is_empty() {
        return (0, Vec::new());
    }
    let mut c = find_as_owner(user, hdir, &["-files0-from", "-", "-maxdepth", "0", "-printf", MANIFEST_LINE]);
    let (st, listed) = run::capture(c.stderr(Stdio::null()), Some(list), false);
    if st >= 125 {
        return (1, Vec::new());
    }
    let mut c = find_as_owner(user, hdir, &["-files0-from", "-", "-maxdepth", "0", "-type", "f", "-exec", "sha256sum", "-z", "{}", "+"]);
    let (_, hashed) = run::capture(c.stderr(Stdio::null()), Some(list), false);
    // sha256sum -z: 64 hex digits, two blanks, the path, a NUL
    let sums: HashMap<&[u8], String> = hashed
        .split(|&c| c == 0)
        .filter(|r| r.len() > 66)
        .map(|r| (&r[66..], String::from_utf8_lossy(&r[..64]).into_owned()))
        .collect();
    (0, manifest_lines(&listed, &sums))
}

/// The home's manifest as it is now.
fn home_manifest_now(user: &str, hdir: &str) -> Vec<u8> {
    home_manifest(user, hdir, &home_list(user, hdir, false)).1
}

/// A scratch folder the home's owner can READ: the lists handed to its
/// tar. Owned by root, never by the user: root writes and chmods files in
/// it, and in a folder the user owned, something running as the user
/// could plant list -> /etc/shadow between its making and the write. Made
/// 0700 and opened up to 0755; common::remove_tmp deletes it.
fn owner_tmp() -> String {
    let base = common::env_or("TMPDIR", "/tmp");
    let made = tempfile::Builder::new()
        .prefix("tmp.")
        .rand_bytes(10)
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir_in(&base);
    let t = or_die(made, &base).keep().to_string_lossy().into_owned();
    or_die(std::fs::set_permissions(&t, std::fs::Permissions::from_mode(0o755)), &t);
    t
}

/// The saved home's owner and path, from meta.json, and a status; None
/// for a checkpoint with no home half.
fn checkpoint_home(dir: &str) -> (i32, Option<(String, String)>) {
    if !common::readable(&format!("{dir}/home.tar")) {
        return (0, None);
    }
    let (st, h) = of_file(&format!("{dir}/meta.json"), true, prog::home);
    (st, h.split_once('\t').map(|(u, p)| (u.to_string(), p.to_string())))
}

/// What changed in the home since the checkpoint in `dir`.
fn home_changes(dir: &str, hdir: &str, user: &str) -> Vec<Change> {
    manifest_diff(&saved(&format!("{dir}/home.manifest")), &home_manifest_now(user, hdir))
}

/// The owner's tar run with its output into `file`, at most `limit` bytes
/// of it: one byte over the limit is known without filling /var with the
/// rest. tar's status, whatever became of the file (a tar cut off there
/// ends by SIGPIPE); its messages are not shown.
fn archive_capped(mut tar: Command, limit: u64, file: &str) -> i32 {
    common::flush();
    tar.stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = match tar.spawn() {
        Ok(c) => c,
        Err(e) => return run::not_started(tar.get_program(), &e, true),
    };
    if let (Some(pipe), Ok(mut f)) = (child.stdout.take(), File::create(file)) {
        // the pipe closes with this block, so a tar with more to say stops
        let _ = std::io::copy(&mut pipe.take(limit), &mut f);
    }
    child.wait().map(run::code).unwrap_or(1)
}

// ---- checkpoints --------------------------------------------------------------

/// The checkpoint's folder and id: the one named, else the newest.
fn checkpoint_dir(id: &str) -> (String, String) {
    let cp = checkpoints();
    let mut id = id.to_string();
    if id.is_empty() {
        // the folders there are the checkpoints; ids are times, so the
        // newest is the last in byte order
        id = std::fs::read_dir(&cp)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .max()
            .unwrap_or_default();
        if id.is_empty() {
            die("no checkpoints yet (create one: sudo pulsar checkpoint)");
        }
    }
    if id.contains('/') || id.starts_with('.') {
        die(&format!("not a checkpoint id: {id}"));
    }
    if !common::readable(&format!("{cp}/{id}/meta.json")) {
        die(&format!("no checkpoint {id} (see: sudo pulsar checkpoint list)"));
    }
    (format!("{cp}/{id}"), id)
}

/// The index `ostree admin pin` wants for the deployment with that
/// checksum, in the order rpm-ostree reports (the order ostree numbers
/// them in, staged first), and a status; empty when it isn't there. Not a
/// hardcoded 0: with an update staged, 0 is the staged deployment.
fn deployment_index(js: &[u8], c: &str) -> (i32, String) {
    of_js(js, |v| Some(prog::index(v, c)?.map(|i| i.to_string()).into_iter().collect()))
}

/// What happened to the OS since the checkpoint: a line of kind <TAB>
/// what for each thing, and a status.
fn deployment_state(dir: &str) -> (i32, Vec<String>) {
    let (_, want) = of_file(&format!("{dir}/meta.json"), false, |v| {
        Some(vec![crate::jv::raw(&crate::jv::alt(crate::jv::path(v, &["deployment", "checksum"])?, crate::jv::Value::from("")))])
    });
    if want.is_empty() || !common::have("rpm-ostree") {
        return (0, Vec::new());
    }
    let (st, js) = run::capture(Command::new("rpm-ostree").args(["status", "--json"]), None, true);
    if st != 0 {
        return (0, Vec::new());
    }
    let (st, o) = crate::jv::each(crate::jv::values(&js), |v| prog::state(v, &want));
    if st != 0 {
        eprintln!("pulsar: rpm-ostree status --json: not read as the JSON it should be");
    }
    (st, o.lines().map(String::from).collect())
}

fn checkpoint_create(args: &[String], no_home: bool) -> ! {
    let note = args.first().cloned().unwrap_or_default();
    if args.len() > 1 {
        die("usage: sudo pulsar checkpoint [--no-home] [note]");
    }
    let cp = checkpoints();
    let etc = etc_root();
    let mut js = b"{}".to_vec();
    if common::have("rpm-ostree") {
        js = ostree_status();
    }
    let field = |k: &str, or: crate::jv::Value, dflt: &str| {
        let (st, v) = of_js(&js, |v| Some(vec![crate::jv::raw(&prog::booted(v, k, or.clone())?)]));
        if st == 0 { v } else { dflt.to_string() }
    };
    let checksum = field("checksum", crate::jv::Value::from(""), "");
    let version = field("version", crate::jv::Value::from(""), "");
    let already = field("pinned", crate::jv::Value::Bool(false), "false");

    // the id is the time, from date: a sandbox and the tests answer for it
    let (st, id) = run::text(Command::new("date").args(["-u", "+%Y%m%dT%H%M%SZ"]), None, false);
    exit_unless_ok(st);
    let dir = format!("{cp}/{id}");
    if common::exists(&dir) {
        die(&format!("checkpoint {id} already exists; wait a second and retry"));
    }
    if let Err(e) = with_umask(|| std::fs::create_dir_all(&dir)) {
        die(&format!("could not create {dir}: {e}"));
    }
    for d in [&cp, &dir] {
        let _ = std::fs::set_permissions(d, std::fs::Permissions::from_mode(0o700));
    }

    // tar exits 1 for "file changed as we read it", which on a live /etc
    // is expected and harmless; 2 is a real failure.
    let rc = with_umask(|| {
        let mut tar = Command::new("tar");
        tar.args(["--create", "--file", &format!("{dir}/etc.tar")]).args(TAR_META).args(["-C", &etc, "."]);
        run::status_quiet(&mut tar)
    });
    if rc > 1 {
        if !common::remove_inside(&dir, &cp) {
            exit(1);
        }
        die(&format!("could not archive {etc} (tar exit {rc})"));
    }
    let file = format!("{dir}/etc.manifest");
    let mut to = with_umask(|| or_die(File::create(&file), &file));
    let (st, manifest) = etc_manifest();
    or_die(to.write_all(&manifest), &file);
    exit_unless_ok(st);
    if common::have("ostree") {
        if let Some(f) = with_umask(|| created(&format!("{dir}/config-diff.txt"))) {
            run::status(Command::new("ostree").args(["admin", "config-diff"]).stdout(f).stderr(Stdio::null()));
        }
    }

    // The home half: read as its owner, written into this root-only folder.
    let (st, huser) = home_user();
    exit_unless_ok(st);
    let mut hjson = crate::jv::Value::Null;
    let mut hnote = String::new();
    let mut hdir = String::new();
    if no_home {
        hnote = "skipped (--no-home)".into();
    } else if huser.is_empty() {
        hnote = "skipped: no user ran sudo, so there is no home to keep".into();
    } else {
        let (st, h) = home_dir_of(&huser);
        exit_unless_ok(st);
        hdir = h;
        if hdir.is_empty() || !common::is_dir(&hdir) {
            hnote = format!("skipped: no home folder for {huser}");
        } else {
            let t = owner_tmp();
            let list = format!("{t}/list");
            let listed = home_list(&huser, &hdir, true);
            if let Some(mut f) = created(&list) {
                or_die(f.write_all(&listed), &list);
            }
            let _ = std::fs::set_permissions(&list, std::fs::Permissions::from_mode(0o644));
            // -C before the list: tar applies it only to the names after
            // it. At most the limit + 1 bytes are written: one over the
            // limit is known without filling /var with the rest.
            let max = home_max();
            let max_n = home_limit(&max);
            let tar_file = format!("{dir}/home.tar");
            let rc = with_umask(|| {
                let tar = as_owner(
                    &huser,
                    "tar",
                    &["--create", "--file", "-", "-C", &hdir, "--no-recursion", "--null", "--files-from", &list],
                );
                archive_capped(tar, u64::try_from(max_n.saturating_add(1)).unwrap_or(0), &tar_file)
            });
            let size = std::fs::metadata(&tar_file).map_or(0, |m| m.len() as i64);
            // a limit that isn't a number is said, and nothing is over it
            let over = common::int_or_say(&max).is_some_and(|m| size > m);
            if over {
                or_die(common::gone(&tar_file), &tar_file);
                hnote = format!(
                    "skipped: {huser}'s settings came to over {} MB, the limit (PULSAR_CHECKPOINT_HOME_MAX)",
                    max_n / 1048576
                );
            } else if rc > 1 {
                or_die(common::gone(&tar_file), &tar_file);
                hnote = format!("skipped: could not archive {hdir} (tar exit {rc})");
            } else {
                let (st, lines) = home_manifest(&huser, &hdir, &listed);
                exit_unless_ok(st);
                let file = format!("{dir}/home.manifest");
                with_umask(|| or_die(std::fs::write(&file, &lines), &file));
                hjson = crate::jv::json!({"user": huser, "path": hdir});
            }
            if !common::remove_tmp(&t) {
                exit(1);
            }
        }
    }

    let mut pinned = "false";
    if !checksum.is_empty() && already != "true" && common::have("ostree") {
        let (st, idx) = deployment_index(&js, &checksum);
        exit_unless_ok(st);
        if !idx.is_empty() && run::status(common::silent(Command::new("ostree").args(["admin", "pin", &idx]))) == 0 {
            pinned = "true";
        }
    }

    let meta = crate::jv::json!({"id": id, "created": crate::jv::utc_date(chrono::Utc::now().timestamp()), "note": note,
        "deployment": {"checksum": checksum, "version": version}, "pinned_by_checkpoint": pinned == "true", "home": hjson});
    let file = format!("{dir}/meta.json");
    with_umask(|| or_die(std::fs::write(&file, format!("{}\n", crate::jv::pretty(&meta))), &file));

    let paths = |manifest: &[u8]| manifest.iter().filter(|&&c| c == b'\n').count();
    out(&format!("checkpoint {id}\n"));
    out(&format!("  /etc      {} paths saved\n", paths(&manifest)));
    if !hjson.is_null() {
        let file = format!("{dir}/home.manifest");
        let hn = paths(&or_die(std::fs::read(&file), &file));
        out(&format!(
            "  home      {hn} paths saved from {hdir} (dotfiles, ~/.config, ~/.local/bin, ~/.ssh)\n"
        ));
    } else {
        out(&format!("  home      {hnote}\n"));
    }
    if !checksum.is_empty() {
        let v = if version.is_empty() { "?" } else { &version };
        if pinned == "true" {
            out(&format!("  deployment {v} pinned\n"));
        } else if already == "true" {
            out(&format!("  deployment {v} was already pinned\n"));
        } else {
            out(&format!(
                "  deployment {v} not pinned (ostree refused); it can be deleted when old deployments are cleaned up\n"
            ));
        }
    }
    out(&format!("see what changed: sudo pulsar checkpoint diff {id}\n"));
    out(&format!("undo it:          sudo pulsar checkpoint restore {id}\n"));
    exit(0)
}

fn checkpoint_list(json: bool) -> ! {
    let cp = checkpoints();
    if json {
        let mut all = Vec::new();
        if common::is_dir(&cp) {
            let (_, o) = run::text(
                Command::new("find").args([cp.as_str(), "-mindepth", "2", "-maxdepth", "2", "-name", "meta.json"]),
                None,
                false,
            );
            let mut metas: Vec<&str> = o.split('\n').filter(|m| !m.is_empty()).collect();
            metas.sort();
            // one list of every value in them
            for m in metas {
                match crate::jv::file_values(m) {
                    Some(v) => all.extend(v),
                    None => {
                        eprintln!("pulsar: {m}: not read as the JSON it should be");
                        exit(2)
                    }
                }
            }
        }
        out(&format!("{}\n", crate::jv::compact(&crate::jv::Value::Array(all))));
        exit(0)
    }
    if !common::is_dir(&cp) {
        out("no checkpoints\n");
        exit(0)
    }
    let mut any = false;
    for m in common::matches(&cp, "*/meta.json") {
        if !common::readable(&m) {
            continue;
        }
        any = true;
        let (st, o) = crate::jv::each(crate::jv::file_values(&m), prog::listed);
        out(&o);
        if st != 0 {
            eprintln!("pulsar: {m}: not read as the JSON it should be");
        }
        exit_unless_ok(st);
    }
    if !any {
        out("no checkpoints\n");
    }
    exit(0)
}

fn checkpoint_diff(id: &str) -> ! {
    let (dir, name) = checkpoint_dir(id);
    let changes = etc_changes(&dir);
    if changes.is_empty() {
        out(&format!("/etc: unchanged since {name}\n"));
    } else {
        out(&format!("/etc since {name}:\n"));
        show_changes(&changes, "/etc/");
    }
    let (st, h) = checkpoint_home(&dir);
    exit_unless_ok(st);
    if let Some((huser, hdir)) = h {
        let hchanges = home_changes(&dir, &hdir, &huser);
        if hchanges.is_empty() {
            out(&format!("{hdir}: settings unchanged since {name}\n"));
        } else {
            out(&format!("{hdir} since {name}:\n"));
            show_changes(&hchanges, "~/");
        }
    }
    let (st, dep) = deployment_state(&dir);
    exit_unless_ok(st);
    if !dep.is_empty() {
        out("deployment:\n");
        for l in &dep {
            out(&format!("  {}\n", l.split('\t').nth(1).unwrap_or(l)));
        }
    }
    exit(0)
}

fn checkpoint_restore(args: &[String]) -> ! {
    if args.len() != 1 {
        die("usage: sudo pulsar checkpoint restore <id>  (ids: sudo pulsar checkpoint list)");
    }
    let (dir, name) = checkpoint_dir(&args[0]);
    let changes = etc_changes(&dir);

    // Changed and removed paths come back from the archive, and ONLY
    // those: --no-recursion, so restoring a directory's mode does not also
    // rewrite everything under it.
    let back = to_restore(&changes);
    if back.is_empty() {
        out(&format!("/etc: nothing changed or deleted since {name}\n"));
    } else {
        // tar reads the list from a file of root's own (0600), kept until
        // tar is done
        let base = common::env_or("TMPDIR", "/tmp");
        let made = tempfile::Builder::new().prefix("tmp.").rand_bytes(10).tempfile_in(&base);
        let (mut f, list) = or_die(made.and_then(|t| t.keep().map_err(|e| e.error)), &base);
        let list = list.to_string_lossy().into_owned();
        or_die(f.write_all(&back), &list);
        let mut tar = Command::new("tar");
        tar.args(["--extract", "--file", &format!("{dir}/etc.tar")]).args(TAR_META).args([
            "-C",
            &etc_root(),
            "--no-recursion",
            "--null",
            "--files-from",
            &list,
        ]);
        let rc = run::status_quiet(&mut tar);
        or_die(common::gone(&list), &list);
        if rc != 0 {
            die(&format!("restoring /etc failed part way (tar exit {rc}); run: sudo pulsar checkpoint diff {name}"));
        }
        out("restored in /etc:\n");
        show_restored(&changes, "/etc/", false);
    }
    if changes.iter().any(|c| c.0 == "added") {
        out("added since the checkpoint, left in place (delete by hand if unwanted):\n");
        show_restored(&changes, "/etc/", true);
    }

    restore_home(&dir, &name);

    let (st, dep) = deployment_state(&dir);
    exit_unless_ok(st);
    let happened = |kind: &str| dep.iter().any(|l| l.starts_with(kind));
    if happened("staged") {
        // The one OS-side undo that needs no reboot and cannot lose
        // anything the checkpoint had: the staged deployment was made
        // after it.
        if run::status(common::silent(Command::new("rpm-ostree").args(["cleanup", "--pending"]))) == 0 {
            out("discarded the deployment staged since the checkpoint\n");
        } else {
            out("could not discard the staged deployment; run: sudo rpm-ostree cleanup --pending\n");
        }
    }
    if happened("booted") {
        out("a different deployment has booted since; to go back: sudo pulsar rollback, then restart\n");
    } else if happened("gone") {
        out("the checkpoint's deployment is gone; only /etc could be restored\n");
    }
    out("services read /etc when they start: restart the ones whose files changed, or restart the computer\n");
    exit(0)
}

/// The home half of restore: the same rule as /etc (changed and deleted
/// settings come back, added ones are listed and left), with every file
/// written by the home's owner, from the archive on stdin.
fn restore_home(dir: &str, name: &str) {
    let (st, h) = checkpoint_home(dir);
    exit_unless_ok(st);
    let Some((huser, hdir)) = h else { return };
    if !common::is_dir(&hdir) {
        out(&format!("{hdir} is gone; its settings were not restored\n"));
        return;
    }
    let changes = home_changes(dir, &hdir, &huser);
    let back = to_restore(&changes);
    if back.is_empty() {
        out(&format!("{hdir}: no settings changed or deleted since {name}\n"));
    } else {
        let t = owner_tmp();
        let list = format!("{t}/list");
        or_die(std::fs::write(&list, &back), &list);
        or_die(std::fs::set_permissions(&list, std::fs::Permissions::from_mode(0o644)), &list);
        let rc = match common::open_input(&format!("{dir}/home.tar")) {
            Some(input) => {
                let mut tar = as_owner(
                    &huser,
                    "tar",
                    &["--extract", "--file", "-", "-C", &hdir, "--no-recursion", "--null", "--files-from", &list],
                );
                run::status_quiet(tar.stdin(input))
            }
            None => 1,
        };
        if !common::remove_tmp(&t) {
            exit(1);
        }
        if rc != 0 {
            die(&format!("restoring {hdir} failed part way (tar exit {rc}); run: sudo pulsar checkpoint diff {name}"));
        }
        out(&format!("restored in {hdir}:\n"));
        show_restored(&changes, "~/", false);
        out("log out and back in so every app reads the restored settings\n");
    }
    if changes.iter().any(|c| c.0 == "added") {
        out(&format!("added to {hdir} since the checkpoint, left in place:\n"));
        show_restored(&changes, "~/", true);
    }
}

fn checkpoint_drop(args: &[String]) -> ! {
    if args.len() != 1 {
        die("usage: sudo pulsar checkpoint drop <id>");
    }
    let cp = checkpoints();
    let (dir, name) = checkpoint_dir(&args[0]);
    let meta = format!("{dir}/meta.json");
    // Unpin only a pin this checkpoint made. One the user set by hand, or
    // one an older checkpoint made, is not this checkpoint's to take away.
    let field = |keys: &[&str]| of_file(&meta, false, |v| Some(vec![crate::jv::raw(crate::jv::path(v, keys)?)]));
    if field(&["pinned_by_checkpoint"]).1 == "true" && common::have("ostree") && common::have("rpm-ostree") {
        let (st, c) = field(&["deployment", "checksum"]);
        exit_unless_ok(st);
        // the other checkpoints of this deployment: a meta.json that holds
        // its checksum in quotes, in a folder that is not this one
        let quoted = format!("\"{c}\"");
        let others: Vec<String> = common::matches(&cp, "*/meta.json")
            .into_iter()
            .filter(|m| Path::new(m).parent().and_then(Path::file_name) != Some(OsStr::new(&name)))
            .filter(|m| common::read_text(m).is_some_and(|t| t.contains(&quoted)))
            .collect();
        if let Some(heir) = others.last() {
            // another checkpoint of this deployment still wants it pinned:
            // the pin is the newest one's now, so dropping that one unpins
            // (dropped first, the pin was nobody's, and stayed for good)
            let pin = |v: &mut crate::jv::Value| crate::jv::set_path(v, &["pinned_by_checkpoint"], crate::jv::Value::Bool(true));
            if let Some(text) = crate::jv::edited(heir, pin) {
                or_die(common::replace_file(heir, text.as_bytes()), heir);
            }
        } else {
            let js = ostree_status();
            let (st, idx) = deployment_index(&js, &c);
            exit_unless_ok(st);
            if !idx.is_empty()
                && run::status(common::silent(Command::new("ostree").args(["admin", "pin", "--unpin", &idx]))) == 0
            {
                out("unpinned the deployment this checkpoint pinned\n");
            }
        }
    }
    if !common::remove_inside(&dir, &cp) {
        die(&format!("{dir} is not a checkpoint in {cp}; nothing deleted"));
    }
    out(&format!("dropped {name}\n"));
    exit(0)
}

pub fn cmd_checkpoint(line: &Line) -> ! {
    let a = line.strs();
    if matches!(a.first().map(String::as_str), Some("-h" | "--help" | "help")) {
        common::out(HELP);
        exit(0);
    }
    let mut args: &[String] = &a;
    let mut no_home = common::env_str("PULSAR_CHECKPOINT_NO_HOME") == "1";
    if args.first().map(String::as_str) == Some("--no-home") {
        no_home = true;
        // where the variable is in the environment, what this runs sees it set
        if std::env::var_os("PULSAR_CHECKPOINT_NO_HOME").is_some() {
            std::env::set_var("PULSAR_CHECKPOINT_NO_HOME", "1");
        }
        args = &args[1..];
    }
    // no first word, or an empty one, is `create`, and an empty one is
    // taken off the line like the word
    let sub = args.first().filter(|a| !a.is_empty()).cloned().unwrap_or_else(|| "create".into());
    if sub != "list" {
        common::no_json(line.json, &format!("checkpoint {sub}"));
    }
    match sub.as_str() {
        "list" | "diff" | "restore" | "drop" => common::need_root(&format!("checkpoint {sub}")),
        _ => common::need_root("checkpoint"),
    }
    let rest = if args.is_empty() { args } else { &args[1..] };
    match sub.as_str() {
        "create" => checkpoint_create(rest, no_home),
        "list" => {
            if !rest.is_empty() {
                die("'checkpoint list' takes no arguments");
            }
            checkpoint_list(line.json)
        }
        "diff" => {
            if rest.len() > 1 {
                die("usage: sudo pulsar checkpoint diff [id]");
            }
            checkpoint_diff(rest.first().map_or("", String::as_str))
        }
        "restore" => checkpoint_restore(rest),
        "drop" => checkpoint_drop(rest),
        s if s.starts_with('-') => die(&format!("unknown option: {s} (see: pulsar checkpoint --help)")),
        // Anything else is a note for a new checkpoint, so the common case
        // is `sudo pulsar checkpoint "before the agent"`.
        _ => checkpoint_create(args, no_home),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairs(c: &[Change]) -> Vec<(&str, &str)> {
        c.iter().map(|(k, p)| (*k, std::str::from_utf8(p).unwrap())).collect()
    }

    #[test]
    fn a_manifest_diff_names_what_changed_appeared_and_vanished_by_path() {
        let old = b"./b\tf\t644\t0:0\taa\n./a\tf\t644\t0:0\tbb\n./gone\tl\t777\t0:0\tx\n.\td\t755\t0:0\t\n";
        let now = b".\td\t700\t0:0\t\n./a\tf\t644\t0:0\tbb\n./b\tf\t600\t0:0\taa\n./new one\tf\t644\t0:0\tcc\n./Z\tf\t644\t0:0\tdd\n";
        let d = manifest_diff(old, now);
        // by path, in byte order: an upper-case name before the lower-case ones
        assert_eq!(pairs(&d), [("changed", "."), ("added", "./Z"), ("changed", "./b"), ("removed", "./gone"), ("added", "./new one")]);
        assert_eq!(to_restore(&d), b".\0./b\0./gone\0");
        assert!(manifest_diff(old, old).is_empty());
        // a path listed twice counts by its last line
        assert!(manifest_diff(b"./a\tf\t1\n./a\tf\t2\n", b"./a\tf\t2\n").is_empty());
        assert_eq!(pairs(&manifest_diff(b"./a\tf\t2\n./a\tf\t1\n", b"./a\tf\t2\n")), [("changed", "./a")]);
        // a last line with no newline is a line
        assert_eq!(pairs(&manifest_diff(b"./a\tf\t1", b"./a\tf\t1\n./b\tf\t1")), [("added", "./b")]);
        // nothing now there: all of it removed
        assert_eq!(pairs(&manifest_diff(b"./a\tf\t1\n", b"")), [("removed", "./a")]);
        // nothing saved: all of it added (`saved` refuses an empty file
        // before this is asked)
        assert_eq!(pairs(&manifest_diff(b"", b"./a\tf\t1\n./b\tf\t1\n")), [("added", "./a"), ("added", "./b")]);
    }

    #[test]
    fn a_changes_path_is_shown_under_its_root_and_stays_bytes() {
        assert_eq!(rooted(b"./ssh/sshd_config", "/etc/"), b"/etc/ssh/sshd_config");
        assert_eq!(rooted(b"./.bashrc", "~/"), b"~/.bashrc");
        assert_eq!(rooted(b".", "/etc/"), b".");
        assert_eq!(rooted(b"./caf\xe9/./x", "/etc/"), b"/etc/caf\xe9/./x");
        assert_eq!(field(b"a\t\tc", 1), b"");
        assert_eq!(field(b"a\t\tc", 2), b"c");
        assert_eq!(field(b"a", 4), b"");
        assert_eq!(lines(b"a\n\nb").collect::<Vec<_>>(), [&b"a"[..], b"", b"b"]);
        assert_eq!(lines(b"").count(), 0);
    }

    #[test]
    fn the_home_limit_is_a_decimal_number_or_the_default() {
        assert_eq!(home_limit("10"), 10);
        assert_eq!(home_limit(" 10\n"), 10);
        assert_eq!(home_limit("-5"), -5);
        for v in ["0x10", "", "10\u{a0}", "1e3"] {
            assert_eq!(home_limit(v), 536870912, "{v:?}");
        }
    }
}
