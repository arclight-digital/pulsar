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
//! Every step runs the external commands the bash ran, by the same names
//! with the same arguments: find, sort, xargs and sha256sum for the
//! manifests and the original's awk programs over them, tar, head, stat,
//! wc, sed, cut, grep, mktemp, mkdir, chmod, mv, rm, date, id, getent,
//! runuser, rpm-ostree, ostree, and jq with the same programs word for
//! word. The home's list and manifest are the same scripts, run as the
//! user by bash -c. The changed paths stay bytes from one command to the
//! next, so a name that isn't UTF-8 is restored as it is. Where the bash
//! ran with set -e, a failing step ends the run with its status at the
//! same point; inside a command substitution, where bash clears -e, it
//! goes on.
//!
//! (Port of cli/lib/checkpoint.sh, with common.sh's rm_tmp.)

use crate::common::{self, die, errexit, exit, out};
use crate::front::Line;
use crate::run::{self, Input, Output, Stage};
use std::fs::File;
use std::process::{Command, Stdio};

/// tar's flags for /etc: numeric owners, xattrs, ACLs and SELinux labels.
const TAR_META: &[&str] = &["--numeric-owner", "--xattrs", "--xattrs-include=*", "--acls", "--selinux"];

/// path <TAB> type <TAB> mode <TAB> uid:gid <TAB> sha256 or link target,
/// from find's lines and the sums file (mtime left out on purpose: a file
/// touched but unchanged is not a change).
const ETC_AWK: &str = r#"
            BEGIN { RS = "\0"; while ((getline l < sums) > 0) { h = substr(l, 1, 64); p = substr(l, 67); s[p] = h }; RS = "\n" }
            { print $1, $2, $3, $4, ($2 == "f" ? s[$1] : $5) }"#;

/// changed|added|removed <TAB> path, between two manifests.
const DIFF_AWK: &str = r#"
        NR == FNR { old[$1] = $0; next }
        { seen[$1] = 1
          if (!($1 in old)) print "added", $1
          else if (old[$1] != $0) print "changed", $1 }
        END { for (p in old) if (!(p in seen)) print "removed", p }"#;

/// What counts as settings, NUL-separated and relative to the home: the
/// top-level dotfiles, and ~/.config (less anything that is a cache),
/// ~/.local/bin and ~/.ssh. Directories are listed too, so their modes
/// come back; sockets and pipes are not files to keep. A script for the
/// user's own bash, run as the user.
const HOME_LIST: &str = r##"cd "$1" || exit 1
find . -mindepth 1 -maxdepth 1 -name ".?*" \( -type f -o -type l \) -print0
# ~/.local itself, so a link put in its place shows as a change, and is not
# followed into wherever it points
[ ! -d .local ] || [ -L .local ] || find ./.local -maxdepth 0 -print0
for d in .config .local/bin .ssh; do
    [ -d "$d" ] || continue
    case "$d" in .local/*) [ ! -L .local ] || continue ;; esac
    find "./$d" -xdev \( -type d \( -iname "*cache*" -o -name GPUCache -o -name CachedData \
            -o -name "Service Worker" -o -name Crashpad -o -name "blob_storage" \) -prune \) \
        -o \( ! -type s ! -type p -print0 \)
done"##;

/// The same line format as the /etc manifest, for the paths in the NUL
/// list on stdin, measured as the user.
const HOME_MANIFEST: &str = r##"cd "$1" || exit 1
list=$(mktemp); cat > "$list"
sums=$(mktemp)
tr "\0" "\n" < "$list" | while IFS= read -r p; do [ -f "$p" ] && [ ! -L "$p" ] && printf "%s\0" "$p"; done \
    | xargs -0 -r sha256sum -z 2>/dev/null > "$sums" || true
[ -s "$list" ] && find -files0-from "$list" -maxdepth 0 -printf "%p\t%y\t%m\t%U:%G\t%l\n" 2>/dev/null \
    | awk -F"\t" -v OFS="\t" -v sums="$sums" '
        BEGIN { RS = "\0"; while ((getline l < sums) > 0) { h = substr(l, 1, 64); p = substr(l, 67); s[p] = h }; RS = "\n" }
        { print $1, $2, $3, $4, ($2 == "f" ? s[$1] : $5) }' | sort
rm -f "$list" "$sums""##;

/// What the jq programs here did, as Rust on JSON (crate::jv). A None is
/// jq's error.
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
        Some(vec![format!("{}\t{}", jv::tostring(jv::key(h, "user")?), jv::tostring(jv::key(h, "path")?))])
    }

    /// A checkpoint's line in `checkpoint list`.
    pub fn listed(v: &Value) -> Option<Vec<String>> {
        Some(vec![format!(
            "{}  {}  {}  {}",
            jv::tostring(jv::key(v, "id")?),
            jv::tostring(&jv::alt(jv::path(v, &["deployment", "version"])?, Value::from("?"))),
            if jv::truthy(jv::key(v, "pinned_by_checkpoint")?) { "pinned" } else { "-" },
            jv::tostring(jv::key(v, "note")?)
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
                    jv::tostring(&jv::alt(jv::key(s, "version")?, Value::from("?")))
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
/// app keeping a cache where it should not. HOME_MAX as it is set.
fn home_max() -> String {
    common::env_or("PULSAR_CHECKPOINT_HOME_MAX", "536870912")
}

/// HOME_MAX in bash's arithmetic, as `$((HOME_MAX + 1))` reads it: 010 is
/// octal 8 there (and decimal 10 to test's -gt), 0x10 is 16, past 64 bits
/// wraps around. A value bash's arithmetic stops at, or would evaluate as
/// an expression, is read as the default here.
fn home_max_arith(max: &str) -> i64 {
    match crate::arith::arith(max.as_bytes(), &[]) {
        crate::arith::Arith::Num(n) => n,
        _ => 536870912,
    }
}

// ---- running things as the bash did ---------------------------------------

/// What `$(...)` keeps of output, as bytes: NULs dropped, trailing
/// newlines gone.
fn trim(mut v: Vec<u8>) -> Vec<u8> {
    v.retain(|&b| b != 0);
    while v.last() == Some(&b'\n') {
        v.pop();
    }
    v
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

/// `printf '%s\n' "$x"`: the text and a newline, as a pipe's input.
fn line(b: &[u8]) -> Input {
    let mut v = b.to_vec();
    v.push(b'\n');
    Input::Bytes(v)
}

/// `${dir##*/}`
fn tail_name(p: &str) -> String {
    p.rsplit('/').next().unwrap_or(p).to_string()
}

/// `${h%%$'\t'*}` and `${h#*$'\t'}`: the user and the path.
fn split_tab(h: &str) -> (String, String) {
    match h.split_once('\t') {
        Some((u, p)) => (u.to_string(), p.to_string()),
        None => (h.to_string(), h.to_string()),
    }
}

/// `( umask 077; ... )`
fn with_umask<R>(f: impl FnOnce() -> R) -> R {
    let old = unsafe { libc::umask(0o077) };
    let r = f();
    unsafe { libc::umask(old) };
    r
}

/// `> path`: the file opened for writing, created or truncated; bash's
/// complaint and None when it can't be.
fn redirect(path: &str) -> Option<File> {
    match std::fs::OpenOptions::new().write(true).create(true).truncate(true).open(path) {
        Ok(f) => Some(f),
        Err(e) => {
            eprintln!("pulsar: {path}: {}", common::strerror(&e));
            None
        }
    }
}

/// `cd "$dir"` at the start of a subshell; bash's complaint when it can't.
fn cd_ok(dir: &str) -> bool {
    let why = match std::fs::metadata(dir) {
        Err(e) => common::strerror(&e),
        Ok(m) if !m.is_dir() => "Not a directory".into(),
        Ok(_) if !common::executable(dir) => "Permission denied".into(),
        Ok(_) => return true,
    };
    eprintln!("pulsar: cd: {dir}: {why}");
    false
}

/// `x=$(mktemp ...)`, which ends the run where the bash had set -e.
fn mktemp(args: &[&str]) -> String {
    let (st, p) = run::subst(Command::new("mktemp").args(args), None, false);
    errexit(st);
    p
}

/// `rm -f paths...`: its status.
fn rm_f(paths: &[&str]) -> i32 {
    run::status(Command::new("rm").arg("-f").args(paths))
}

/// `grep -q <re> <<<"$x"`
fn grep_q(re: &str, x: &[u8]) -> bool {
    let mut v = x.to_vec();
    v.push(b'\n');
    run::capture(std::process::Command::new("grep").args(["-q", re]), Some(&v), false).0 == 0
}

/// `$(jq -r <program> <file>)`: its status and what it printed.
fn of_file<F: FnMut(&crate::jv::Value) -> Option<Vec<String>>>(file: &str, quiet: bool, f: F) -> (i32, String) {
    let (st, o) = crate::jv::each(crate::jv::file_values(file), f);
    if st != 0 && !quiet {
        eprintln!("pulsar: {file}: not read as the JSON it should be");
    }
    (st, o.trim_end_matches('\n').to_string())
}

/// `$(printf '%s' "$js" | jq -r <program> 2>/dev/null)`
fn of_js<F: FnMut(&crate::jv::Value) -> Option<Vec<String>>>(js: &[u8], f: F) -> (i32, String) {
    let (st, o) = crate::jv::each(crate::jv::values(js), f);
    (st, o.trim_end_matches('\n').to_string())
}

/// `rpm-ostree status --json`, or {} when it fails.
fn ostree_status() -> Vec<u8> {
    let (st, o) = run::capture(Command::new("rpm-ostree").args(["status", "--json"]), None, true);
    if st == 0 {
        trim(o)
    } else {
        b"{}".to_vec()
    }
}

/// `rm_tmp <folder made by mktemp -d>`
fn rm_tmp(t: &str) -> bool {
    common::rm_tree(t, &common::env_or("TMPDIR", "/tmp"))
}

/// A command run as the home's owner. When that is who we already are
/// (the tests, in a user namespace where the tmpdir maps to root), it
/// runs directly. The user's own UID, not the home's owner: a home owned
/// by root must not make this run as root.
fn as_owner(user: &str, prog: &str, args: &[&str]) -> Command {
    let (_, theirs) = run::subst(Command::new("id").args(["-u", "--", user]), None, true);
    let (_, mine) = run::subst(&mut Command::new("id").arg("-u"), None, false);
    if theirs == mine {
        let mut c = std::process::Command::new(prog);
        c.args(args);
        c
    } else {
        let mut c = Command::new("runuser");
        c.args(["-u", user, "--", prog]).args(args);
        c
    }
}

// ---- manifests --------------------------------------------------------------

/// The /etc manifest into `to`. With `errexit` (the bash's set -e was on)
/// a failing find, awk or sort ends the run with its status, the sums
/// file left; without, it goes on.
fn etc_manifest(to: File, errexit_on: bool) {
    let etc = etc_root();
    let sums = mktemp(&[]);
    // -z: NUL after each record and the name as it is (without it, a name
    // with a backslash, as systemd escapes a unit's "-", got a "\" before
    // its line and was never matched: its edits were invisible)
    if let Some(f) = redirect(&sums) {
        if cd_ok(&etc) {
            let mut find = Stage::new("find", &[".", "-xdev", "-type", "f", "-print0"]);
            let mut sort = Stage::new("sort", &["-z"]);
            let mut xargs = Stage::new("xargs", &["-0", "-r", "sha256sum", "-z"]).quiet();
            for s in [&mut find, &mut sort, &mut xargs] {
                s.cmd.current_dir(&etc);
            }
            run::pipeline(vec![find, sort, xargs], Input::Inherit, Output::File(f));
        }
    }
    let awk = Stage::new("awk", &["-F\\t", "-v", "OFS=\\t", "-v", &format!("sums={sums}"), ETC_AWK]);
    let sort = Stage::new("sort", &[]);
    let st = if cd_ok(&etc) {
        let mut find = Stage::new("find", &[".", "-xdev", "-printf", "%p\\t%y\\t%m\\t%U:%G\\t%l\\n"]).quiet();
        find.cmd.current_dir(&etc);
        run::pipeline(vec![find, awk, sort], Input::Inherit, Output::File(to)).0
    } else {
        // the subshell that failed its cd is the pipeline's first stage
        let st = run::pipeline(vec![awk, sort], Input::Bytes(Vec::new()), Output::File(to)).0;
        if st != 0 { st } else { 1 }
    };
    if errexit_on {
        errexit(st);
        errexit(rm_f(&[&sums]));
    } else {
        rm_f(&[&sums]);
    }
}

/// changed|added|removed <TAB> path, between two manifests, sorted by path.
fn manifest_diff(old: &str, now: &str) -> Vec<u8> {
    let awk = Stage::new("awk", &["-F\\t", "-v", "OFS=\\t", DIFF_AWK, old, now]);
    let sort = Stage::new("sort", &["-k2"]);
    run::pipeline(vec![awk, sort], Input::Inherit, Output::Capture).1
}

/// `$(etc_changes <manifest>)`: the changes since a saved manifest, and
/// the status of its last step.
fn etc_changes(manifest: &str) -> (i32, Vec<u8>) {
    let now = mktemp(&[]);
    if let Some(f) = redirect(&now) {
        etc_manifest(f, false);
    }
    let d = manifest_diff(manifest, &now);
    (rm_f(&[&now]), trim(d))
}

// ---- the home half ----------------------------------------------------------

/// `$(home_user)`: whoever ran sudo (or pkexec); empty when there is none
/// (root logged in as itself has no one to protect).
fn home_user() -> (i32, String) {
    let u = common::env_str("PULSAR_CHECKPOINT_USER");
    if !u.is_empty() {
        return (0, run::subst_text(u.as_bytes()));
    }
    let s = common::env_str("SUDO_USER");
    if !s.is_empty() && s != "root" {
        return (0, run::subst_text(s.as_bytes()));
    }
    let p = common::env_str("PKEXEC_UID");
    if !p.is_empty() && p != "0" {
        return run::subst(Command::new("id").args(["-nu", &p]), None, true);
    }
    (0, String::new())
}

/// `$(home_dir_of <user>)`
fn home_dir_of(user: &str) -> (i32, String) {
    let h = common::env_str("PULSAR_CHECKPOINT_HOME");
    if !h.is_empty() {
        return (0, run::subst_text(h.as_bytes()));
    }
    let getent = Stage::new("getent", &["passwd", user]).quiet();
    let cut = Stage::new("cut", &["-d:", "-f6"]);
    let (st, o) = run::pipeline(vec![getent, cut], Input::Inherit, Output::Capture);
    (st, run::subst_text(&o))
}

/// The home's manifest into `to`, measured as the user.
fn home_manifest(hdir: &str, user: &str, to: File) {
    let a = Stage { cmd: as_owner(user, "bash", &["-c", HOME_LIST, "_", hdir]), quiet: false };
    let b = Stage { cmd: as_owner(user, "bash", &["-c", HOME_MANIFEST, "_", hdir]), quiet: false };
    run::pipeline(vec![a, b], Input::Inherit, Output::File(to));
}

/// A scratch directory the home's owner can READ: the lists handed to its
/// tar. Owned by root, never by the user: root writes and chmods files in
/// it, and in a directory the user owned, something running as the user
/// could plant list -> /etc/shadow between mktemp and the write.
fn owner_tmp() -> String {
    let t = mktemp(&["-d"]);
    run::status(Command::new("chmod").args(["0755", &t]));
    t
}

/// `$(checkpoint_home <dir>)`: the saved home's owner <TAB> path, from
/// meta.json; empty for a checkpoint with no home half.
fn checkpoint_home(dir: &str) -> (i32, String) {
    if !common::readable(&format!("{dir}/home.tar")) {
        return (0, String::new());
    }
    of_file(&format!("{dir}/meta.json"), true, prog::home)
}

/// `$(home_changes <dir> <home> <user>)`: changed|added|removed <TAB>
/// ./path in the home since the checkpoint.
fn home_changes(dir: &str, hdir: &str, user: &str) -> (i32, Vec<u8>) {
    let now = mktemp(&[]);
    if let Some(f) = redirect(&now) {
        home_manifest(hdir, user, f);
    }
    let d = manifest_diff(&format!("{dir}/home.manifest"), &now);
    (rm_f(&[&now]), trim(d))
}

// ---- checkpoints --------------------------------------------------------------

/// The checkpoint's folder: the one named, else the newest.
fn checkpoint_dir(id: &str) -> String {
    let cp = checkpoints();
    let mut id = id.to_string();
    if id.is_empty() {
        let find = Stage::new("find", &[&cp, "-mindepth", "1", "-maxdepth", "1", "-type", "d", "-printf", "%f\\n"]).quiet();
        let (_, o) = run::pipeline(vec![find, Stage::new("sort", &[]), Stage::new("tail", &["-1"])], Input::Inherit, Output::Capture);
        id = run::subst_text(&o);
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
    run::subst_text(format!("{cp}/{id}").as_bytes())
}

/// `$(deployment_index "$js" <checksum>)`: the index `ostree admin pin`
/// wants for that deployment, in the order rpm-ostree reports (the order
/// ostree numbers them in, staged first). Not a hardcoded 0: with an
/// update staged, 0 is the staged deployment.
fn deployment_index(js: &[u8], c: &str) -> (i32, String) {
    of_js(js, |v| Some(prog::index(v, c)?.map(|i| i.to_string()).into_iter().collect()))
}

/// `"$CHECKPOINTS"/*/meta.json`: the matches in bash's glob order, or the
/// pattern itself when nothing matches.
fn metas_glob(cp: &str) -> Vec<String> {
    let mut v: Vec<String> = match std::fs::read_dir(cp) {
        Ok(rd) => rd
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| !n.starts_with('.'))
            .filter(|n| common::is_dir(&format!("{cp}/{n}")))
            .map(|n| format!("{cp}/{n}/meta.json"))
            .filter(|m| std::fs::symlink_metadata(m).is_ok())
            .collect(),
        Err(_) => Vec::new(),
    };
    v.sort_by(|a, b| crate::disk::collate(a, b));
    if v.is_empty() {
        v.push(format!("{cp}/*/meta.json"));
    }
    v
}

/// `$(checkpoint_deployment_state <dir>)`: kind <TAB> what, a line for
/// each thing that happened to the OS since the checkpoint.
fn deployment_state(dir: &str) -> (i32, Vec<u8>) {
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
    (st, trim(o.into_bytes()))
}

/// `printf '%s\n' "$x" | <stages>` to stdout; set -e's exit on a failure.
fn show(x: &[u8], stages: Vec<Stage>) {
    errexit(run::pipeline(stages, line(x), Output::Inherit).0);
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

    let (st, id) = run::subst(Command::new("date").args(["-u", "+%Y%m%dT%H%M%SZ"]), None, false);
    errexit(st);
    let dir = format!("{cp}/{id}");
    if common::exists(&dir) {
        die(&format!("checkpoint {id} already exists; wait a second and retry"));
    }
    if with_umask(|| run::status(Command::new("mkdir").args(["-p", &dir]))) != 0 {
        die(&format!("could not create {dir}"));
    }
    run::status_quiet(Command::new("chmod").args(["0700", &cp, &dir]));

    // tar exits 1 for "file changed as we read it", which on a live /etc
    // is expected and harmless; 2 is a real failure.
    let rc = with_umask(|| {
        let mut tar = Command::new("tar");
        tar.args(["--create", "--file", &format!("{dir}/etc.tar")]).args(TAR_META).args(["-C", &etc, "."]);
        run::status_quiet(&mut tar)
    });
    if rc > 1 {
        if !common::rm_tree(&dir, &cp) {
            exit(1);
        }
        die(&format!("could not archive {etc} (tar exit {rc})"));
    }
    with_umask(|| match redirect(&format!("{dir}/etc.manifest")) {
        Some(f) => etc_manifest(f, true),
        None => exit(1),
    });
    if common::have("ostree") {
        with_umask(|| {
            if let Some(f) = redirect(&format!("{dir}/config-diff.txt")) {
                run::status(Command::new("ostree").args(["admin", "config-diff"]).stdout(f).stderr(Stdio::null()));
            }
        });
    }

    // The home half: read as its owner, written into this root-only folder.
    let (st, huser) = home_user();
    errexit(st);
    let mut hjson = crate::jv::Value::Null;
    let mut hnote = String::new();
    let mut hdir = String::new();
    if no_home {
        hnote = "skipped (--no-home)".into();
    } else if huser.is_empty() {
        hnote = "skipped: no user ran sudo, so there is no home to keep".into();
    } else {
        let (st, h) = home_dir_of(&huser);
        errexit(st);
        hdir = h;
        if hdir.is_empty() || !common::is_dir(&hdir) {
            hnote = format!("skipped: no home folder for {huser}");
        } else {
            let t = owner_tmp();
            let list = format!("{t}/list");
            if let Some(f) = redirect(&list) {
                let mut c = as_owner(&huser, "bash", &["-c", HOME_LIST, "_", &hdir]);
                run::status(c.stdout(f).stderr(Stdio::null()));
            }
            run::status_quiet(Command::new("chmod").args(["0644", &list]));
            // -C before the list: tar applies it only to the names after
            // it. At most HOME_MAX + 1 bytes are written: one over the
            // limit is known without filling /var with the rest.
            let max = home_max();
            let max_n = home_max_arith(&max);
            let rc = with_umask(|| {
                let tar = as_owner(
                    &huser,
                    "tar",
                    &["--create", "--file", "-", "-C", &hdir, "--no-recursion", "--null", "--files-from", &list],
                );
                tar_into_head(tar, &max_n.wrapping_add(1).to_string(), &format!("{dir}/home.tar"))
            });
            // size=$(stat -c %s home.tar 2>/dev/null || echo 0)
            let (st, size) = run::subst(Command::new("stat").args(["-c", "%s", &format!("{dir}/home.tar")]), None, true);
            let size = if st == 0 { size } else { "0".to_string() };
            // [ "$size" -gt "$HOME_MAX" ]: test reads HOME_MAX as decimal,
            // and one that isn't a number makes the test false, said so
            let over = common::test_int(&size).zip(common::test_int(&max)).map_or(false, |(a, b)| a > b);
            if over {
                errexit(rm_f(&[&format!("{dir}/home.tar")]));
                hnote = format!(
                    "skipped: {huser}'s settings came to over {} MB, the limit (PULSAR_CHECKPOINT_HOME_MAX)",
                    max_n / 1048576
                );
            } else if rc > 1 {
                errexit(rm_f(&[&format!("{dir}/home.tar")]));
                hnote = format!("skipped: could not archive {hdir} (tar exit {rc})");
            } else {
                let st = with_umask(|| {
                    let Some(input) = common::open_input(&list) else { return 1 };
                    let Some(to) = redirect(&format!("{dir}/home.manifest")) else { return 1 };
                    let mut c = as_owner(&huser, "bash", &["-c", HOME_MANIFEST, "_", &hdir]);
                    run::status(c.stdin(input).stdout(to))
                });
                errexit(st);
                hjson = crate::jv::json!({"user": huser, "path": hdir});
            }
            if !rm_tmp(&t) {
                exit(1);
            }
        }
    }

    let mut pinned = "false";
    if !checksum.is_empty() && already != "true" && common::have("ostree") {
        let (st, idx) = deployment_index(&js, &checksum);
        errexit(st);
        if !idx.is_empty() && run::status(common::silent(Command::new("ostree").args(["admin", "pin", &idx]))) == 0 {
            pinned = "true";
        }
    }

    let st = with_umask(|| {
        let Some(mut to) = redirect(&format!("{dir}/meta.json")) else { return 1 };
        let meta = crate::jv::json!({"id": id, "created": crate::jv::todate(crate::jv::now_secs()), "note": note,
            "deployment": {"checksum": checksum, "version": version}, "pinned_by_checkpoint": pinned == "true", "home": hjson});
        use std::io::Write;
        if to.write_all(format!("{}\n", crate::jv::pretty(&meta)).as_bytes()).is_ok() { 0 } else { 2 }
    });
    errexit(st);

    let n = wc_l(&format!("{dir}/etc.manifest"), true);
    out(&format!("checkpoint {id}\n"));
    out(&format!("  /etc      {n} paths saved\n"));
    if !hjson.is_null() {
        let hn = wc_l(&format!("{dir}/home.manifest"), false);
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

/// `$(wc -l < file)`; with `errexit` a failure ends the run.
fn wc_l(file: &str, errexit_on: bool) -> String {
    let (st, n) = match common::open_input(file) {
        Some(f) => run::subst(std::process::Command::new("wc").arg("-l").stdin(f), None, false),
        None => (1, String::new()),
    };
    if errexit_on {
        errexit(st);
    }
    n
}

/// `( umask 077; as_owner ... tar ... | head -c N > file; exit
/// "${PIPESTATUS[0]}" ) 2>/dev/null`: tar's status, whatever head's.
fn tar_into_head(mut tar: Command, n: &str, file: &str) -> i32 {
    common::flush();
    tar.stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = match tar.spawn() {
        Ok(c) => c,
        Err(e) => return run::not_started(tar.get_program(), &e, true),
    };
    let pipe = child.stdout.take();
    if let (Some(p), Ok(f)) = (pipe, std::fs::OpenOptions::new().write(true).create(true).truncate(true).open(file)) {
        let _ = std::process::Command::new("head").args(["-c", n]).stdin(Stdio::from(p)).stdout(f).stderr(Stdio::null()).status();
    }
    child.wait().map(run::code).unwrap_or(1)
}

fn checkpoint_list(json: bool) -> ! {
    let cp = checkpoints();
    if json {
        let mut metas: Vec<String> = Vec::new();
        if common::is_dir(&cp) {
            let find = Stage::new("find", &[&cp, "-mindepth", "2", "-maxdepth", "2", "-name", "meta.json"]);
            let (_, o) = run::pipeline(vec![find, Stage::new("sort", &[])], Input::Inherit, Output::Capture);
            // mapfile -t
            let mut o = text(&o);
            if o.ends_with('\n') {
                o.pop();
            }
            if !o.is_empty() {
                metas = o.split('\n').map(String::from).collect();
            }
        }
        if metas.is_empty() {
            out("[]\n");
        } else {
            // jq -s -c . <files>: one list of every value in them
            let mut all = Vec::new();
            for m in &metas {
                match crate::jv::file_values(m) {
                    Some(v) => all.extend(v),
                    None => {
                        eprintln!("pulsar: {m}: not read as the JSON it should be");
                        exit(2)
                    }
                }
            }
            out(&format!("{}\n", crate::jv::compact(&crate::jv::Value::Array(all))));
        }
        exit(0)
    }
    if !common::is_dir(&cp) {
        out("no checkpoints\n");
        exit(0)
    }
    let mut any = false;
    for m in metas_glob(&cp) {
        if !common::readable(&m) {
            continue;
        }
        any = true;
        let (st, o) = crate::jv::each(crate::jv::file_values(&m), prog::listed);
        out(&o);
        if st != 0 {
            eprintln!("pulsar: {m}: not read as the JSON it should be");
        }
        errexit(st);
    }
    if !any {
        out("no checkpoints\n");
    }
    exit(0)
}

fn checkpoint_diff(id: &str) -> ! {
    let dir = checkpoint_dir(id);
    let name = tail_name(&dir);
    let (st, changes) = etc_changes(&format!("{dir}/etc.manifest"));
    errexit(st);
    if changes.is_empty() {
        out(&format!("/etc: unchanged since {name}\n"));
    } else {
        out(&format!("/etc since {name}:\n"));
        show(&changes, vec![Stage::new("sed", &[r"s|\t\./|  /etc/|; s|^|  |"])]);
    }
    let (st, h) = checkpoint_home(&dir);
    errexit(st);
    if !h.is_empty() {
        let (huser, hdir) = split_tab(&h);
        let (st, hchanges) = home_changes(&dir, &hdir, &huser);
        errexit(st);
        if hchanges.is_empty() {
            out(&format!("{hdir}: settings unchanged since {name}\n"));
        } else {
            out(&format!("{hdir} since {name}:\n"));
            show(&hchanges, vec![Stage::new("sed", &[r"s|\t\./|  ~/|; s|^|  |"])]);
        }
    }
    let (st, dep) = deployment_state(&dir);
    errexit(st);
    if !dep.is_empty() {
        out("deployment:\n");
        show(&dep, vec![Stage::new("cut", &["-f2"]), Stage::new("sed", &["s/^/  /"])]);
    }
    exit(0)
}

/// `printf '%s\n' "$changes" | awk ... | tr '\n' '\0' > list`: the
/// changed and removed paths, NUL-separated.
fn write_list(changes: &[u8], list: &str) {
    let st = match redirect(list) {
        Some(f) => {
            let awk = Stage::new("awk", &["-F\\t", r#"$1 == "changed" || $1 == "removed" { print $2 }"#]);
            let tr = Stage::new("tr", &["\\n", "\\0"]);
            run::pipeline(vec![awk, tr], line(changes), Output::File(f)).0
        }
        None => 1,
    };
    errexit(st);
}

fn checkpoint_restore(args: &[String]) -> ! {
    if args.len() != 1 {
        die("usage: sudo pulsar checkpoint restore <id>  (ids: sudo pulsar checkpoint list)");
    }
    let dir = checkpoint_dir(&args[0]);
    let name = tail_name(&dir);
    let (st, changes) = etc_changes(&format!("{dir}/etc.manifest"));
    errexit(st);

    // Changed and removed paths come back from the archive, and ONLY
    // those: --no-recursion, so restoring a directory's mode does not also
    // rewrite everything under it.
    let list = mktemp(&[]);
    write_list(&changes, &list);
    if common::nonempty(&list) {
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
        errexit(rm_f(&[&list]));
        if rc != 0 {
            die(&format!("restoring /etc failed part way (tar exit {rc}); run: sudo pulsar checkpoint diff {name}"));
        }
        out("restored in /etc:\n");
        show(
            &changes,
            vec![Stage::new("awk", &["-F\\t", r#"$1 != "added" { sub(/^\.\//, "/etc/", $2); print "  " $1 "  " $2 }"#])],
        );
    } else {
        errexit(rm_f(&[&list]));
        out(&format!("/etc: nothing changed or deleted since {name}\n"));
    }
    if grep_q("^added", &changes) {
        out("added since the checkpoint, left in place (delete by hand if unwanted):\n");
        show(&changes, vec![Stage::new("awk", &["-F\\t", r#"$1 == "added" { sub(/^\.\//, "/etc/", $2); print "  " $2 }"#])]);
    }

    restore_home(&dir);

    let (st, dep) = deployment_state(&dir);
    errexit(st);
    if grep_q("^staged", &dep) {
        // The one OS-side undo that needs no reboot and cannot lose
        // anything the checkpoint had: the staged deployment was made
        // after it.
        if run::status(common::silent(Command::new("rpm-ostree").args(["cleanup", "--pending"]))) == 0 {
            out("discarded the deployment staged since the checkpoint\n");
        } else {
            out("could not discard the staged deployment; run: sudo rpm-ostree cleanup --pending\n");
        }
    }
    if grep_q("^booted", &dep) {
        out("a different deployment has booted since; to go back: sudo pulsar rollback, then restart\n");
    } else if grep_q("^gone", &dep) {
        out("the checkpoint's deployment is gone; only /etc could be restored\n");
    }
    out("services read /etc when they start: restart the ones whose files changed, or restart the computer\n");
    exit(0)
}

/// The home half of restore: the same rule as /etc (changed and deleted
/// settings come back, added ones are listed and left), with every file
/// written by the home's owner, from the archive on stdin.
fn restore_home(dir: &str) {
    let (st, h) = checkpoint_home(dir);
    errexit(st);
    if h.is_empty() {
        return;
    }
    let (huser, hdir) = split_tab(&h);
    if !common::is_dir(&hdir) {
        out(&format!("{hdir} is gone; its settings were not restored\n"));
        return;
    }
    let name = tail_name(dir);
    let (st, changes) = home_changes(dir, &hdir, &huser);
    errexit(st);
    let t = owner_tmp();
    let list = format!("{t}/list");
    write_list(&changes, &list);
    run::status_quiet(Command::new("chmod").args(["0644", &list]));
    if common::nonempty(&list) {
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
        if !rm_tmp(&t) {
            exit(1);
        }
        if rc != 0 {
            die(&format!("restoring {hdir} failed part way (tar exit {rc}); run: sudo pulsar checkpoint diff {name}"));
        }
        out(&format!("restored in {hdir}:\n"));
        show(
            &changes,
            vec![Stage::new("awk", &["-F\\t", r#"$1 != "added" { sub(/^\.\//, "~/", $2); print "  " $1 "  " $2 }"#])],
        );
        out("log out and back in so every app reads the restored settings\n");
    } else {
        if !rm_tmp(&t) {
            exit(1);
        }
        out(&format!("{hdir}: no settings changed or deleted since {name}\n"));
    }
    if grep_q("^added", &changes) {
        out(&format!("added to {hdir} since the checkpoint, left in place:\n"));
        show(&changes, vec![Stage::new("awk", &["-F\\t", r#"$1 == "added" { sub(/^\.\//, "~/", $2); print "  " $2 }"#])]);
    }
}

fn checkpoint_drop(args: &[String]) -> ! {
    if args.len() != 1 {
        die("usage: sudo pulsar checkpoint drop <id>");
    }
    let cp = checkpoints();
    let dir = checkpoint_dir(&args[0]);
    let meta = format!("{dir}/meta.json");
    // Unpin only a pin this checkpoint made. One the user set by hand, or
    // one an older checkpoint made, is not this checkpoint's to take away.
    let field = |keys: &[&str]| of_file(&meta, false, |v| Some(vec![crate::jv::raw(crate::jv::path(v, keys)?)]));
    if field(&["pinned_by_checkpoint"]).1 == "true" && common::have("ostree") && common::have("rpm-ostree") {
        let (st, c) = field(&["deployment", "checksum"]);
        errexit(st);
        let quoted = format!("\"{c}\"");
        let mine = format!("^{dir}/meta.json$");
        let grep_l = || {
            let mut g = Stage::new("grep", &["-l", &quoted]).quiet();
            g.cmd.args(metas_glob(&cp));
            g
        };
        // `|| true`: what grep -vc printed, whatever its status
        let (_, o) = run::pipeline(vec![grep_l(), Stage::new("grep", &["-vc", &mine])], Input::Inherit, Output::Capture);
        let others = run::subst_text(&o);
        // [ "${others:-0}" -gt 0 ]
        if common::test_int(if others.is_empty() { "0" } else { &others }).map_or(false, |n| n > 0) {
            // another checkpoint of this deployment still wants it pinned:
            // the pin is that one's now, so dropping it unpins (dropped
            // first, the pin was nobody's, and stayed for good)
            let (st, o) = run::pipeline(
                vec![grep_l(), Stage::new("grep", &["-v", &mine]), Stage::new("sort", &[]), Stage::new("tail", &["-n", "1"])],
                Input::Inherit,
                Output::Capture,
            );
            errexit(st);
            let heir = run::subst_text(&o);
            if !heir.is_empty() {
                let (st, tmpm) = run::subst(Command::new("mktemp").arg(format!("{heir}.XXXXXX")), None, false);
                if st == 0 {
                    let ok = match redirect(&tmpm) {
                        Some(mut f) => {
                            use std::io::Write;
                            crate::jv::edited(&heir, |v| crate::jv::set_path(v, &["pinned_by_checkpoint"], crate::jv::Value::Bool(true)))
                                .is_some_and(|t| f.write_all(t.as_bytes()).is_ok())
                        }
                        None => false,
                    };
                    if ok {
                        if run::status(Command::new("chmod").args([&format!("--reference={heir}"), &tmpm])) == 0 {
                            errexit(run::status(Command::new("mv").args([&tmpm, &heir])));
                        }
                    } else {
                        errexit(rm_f(&[&tmpm]));
                    }
                }
            }
        } else {
            let js = ostree_status();
            let (st, idx) = deployment_index(&js, &c);
            errexit(st);
            if !idx.is_empty()
                && run::status(common::silent(Command::new("ostree").args(["admin", "pin", "--unpin", &idx]))) == 0
            {
                out("unpinned the deployment this checkpoint pinned\n");
            }
        }
    }
    if !common::rm_tree(&dir, &cp) {
        die(&format!("{dir} is not a checkpoint in {cp}; nothing deleted"));
    }
    out(&format!("dropped {}\n", tail_name(&dir)));
    exit(0)
}

pub fn cmd_checkpoint(line: &Line) -> ! {
    let a = line.strs();
    if matches!(a.first().map(String::as_str), Some("-h" | "--help" | "help")) {
        common::out_cat(HELP);
        exit(0);
    }
    let mut args: &[String] = &a;
    let mut no_home = common::env_str("PULSAR_CHECKPOINT_NO_HOME") == "1";
    if args.first().map(String::as_str) == Some("--no-home") {
        no_home = true;
        // the shell variable bash set, which an exported one takes
        if std::env::var_os("PULSAR_CHECKPOINT_NO_HOME").is_some() {
            std::env::set_var("PULSAR_CHECKPOINT_NO_HOME", "1");
        }
        args = &args[1..];
    }
    // ${1:-create}: an empty first word is `create` too, and is shifted
    // off like it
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
