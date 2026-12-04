//! diff-chunk-metadata <source-image> <oci-layout-dir> <tag>: did the
//! rechunk change any file's mode or ownership on the way through?
//!
//! rpm-ostree compose build-chunked-oci re-slices a finished image through
//! an ostree commit, and a known upstream class of bug changes directory
//! modes and ownership on the way. On an image that carries an enrolled
//! Secure Boot key and signed kmods, a mode that drifts on /usr/lib/modules
//! or an owner that changes under /etc/pki is invisible until a machine
//! refuses to boot, so the build asks instead of trusting the tool.
//!
//! Both sides are listed by tar (`tar -tv --numeric-owner`): the source as
//! `podman export` streams it, the chunked side straight from the layout's
//! blobs, every layer in manifest order with later layers winning. Two
//! transformations are expected and are not drift: ostree keeps the
//! commit's /etc at /usr/etc, so chunked usr/etc/foo is compared with
//! source etc/foo; and only usr/ and etc/ are compared (bootc owns /var).
//!
//! Exit: 0 clean (or benign drift, reported), 1 drift that must not ship
//! (an owner changed, a setuid or setgid bit gained or lost, a path made
//! world-writable, or a path the chunked image does not have), 2 could not
//! determine: a gate that degrades to a guess is how the thing it guards
//! gets shipped.
//!
//! podman, skopeo, tar, nproc, sort, join, date and rm are run as the
//! script ran them (sort and join collate by the locale, and `sort -u`
//! decides which of two equal paths survives); the script's jq and awk programs,
//! tac, wc, head, cut and sed are done here, and xargs's parallel tar runs
//! are threads, each running its tar as the script's `bash -c` did. The
//! EXIT trap's cleanup runs on every signal bash runs it on, and waits for
//! the source listing's thread before it removes the work folder that
//! thread writes into. (Port of scripts/diff-chunk-metadata.sh.)

use crate::sh::{self, Cmd, Exit, Io, R};
use crate::tools;
use std::collections::HashMap;
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex};
use std::time::Duration;

const USAGE: &str = "usage: diff-chunk-metadata.sh <source-image> <layout-dir> <tag>";

/// What the EXIT trap's cleanup() acts on: the source listing's commands
/// still running, the container, the work folder.
struct Cleanup {
    kids: Vec<i32>,
    cid: String,
    work: Option<PathBuf>,
}

static CLEAN: Mutex<Cleanup> = Mutex::new(Cleanup { kids: Vec::new(), cid: String::new(), work: None });

fn clean() -> std::sync::MutexGuard<'static, Cleanup> {
    CLEAN.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether the source listing's thread is still writing source.raw and
/// source.wh into the work folder. In the script those files were opened
/// by the background subshell's redirections; here a thread writes them,
/// and the work folder must not be removed under it.
static LISTING: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());

fn set_listing(v: bool) {
    *LISTING.0.lock().unwrap_or_else(|e| e.into_inner()) = v;
    LISTING.1.notify_all();
}

/// Wait for the listing thread to finish, at most `limit`: once its
/// commands are stopped it finishes at once. (A command that ignores TERM,
/// because the script was started with it ignored, may keep it longer.)
fn wait_listing(limit: Duration) {
    let g = LISTING.0.lock().unwrap_or_else(|e| e.into_inner());
    let _ = LISTING.1.wait_timeout_while(g, limit, |busy| *busy);
}

/// The script's cleanup(): the source listing stopped, the container
/// removed, the work folder gone. Its status is never the script's.
fn cleanup() {
    let (kids, cid, work) = {
        let mut c = clean();
        (std::mem::take(&mut c.kids), std::mem::take(&mut c.cid), c.work.take())
    };
    for pid in kids {
        // SAFETY: kill(2) on a child that has not been reaped (see wait_kid).
        unsafe { libc::kill(pid, libc::SIGTERM) };
    }
    if !cid.is_empty() {
        Cmd::new("podman", 52).args(["rm", "-f", &cid]).stdout(Io::Null).stderr(Io::Null).status();
    }
    if let Some(w) = work {
        wait_listing(Duration::from_secs(10));
        Cmd::new("rm", 53).arg("-rf").arg(&w).status();
    }
}

/// Wait for a child of the source listing: noticed without reaping it,
/// struck from the cleanup's list, then reaped, so cleanup() never signals a
/// pid that could already belong to something else.
fn wait_kid(mut child: std::process::Child) -> i32 {
    let pid = child.id() as i32;
    loop {
        // SAFETY: waitid on our own child, leaving it waitable.
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let r = unsafe { libc::waitid(libc::P_PID, pid as libc::id_t, &mut info, libc::WEXITED | libc::WNOWAIT) };
        if r == 0 || std::io::Error::last_os_error().raw_os_error() != Some(libc::EINTR) {
            break;
        }
    }
    clean().kids.retain(|&k| k != pid);
    match child.wait() {
        Ok(s) => {
            use std::os::unix::process::ExitStatusExt;
            match (s.code(), s.signal()) {
                (Some(c), _) => c,
                (None, Some(sig)) => 128 + sig,
                _ => 1,
            }
        }
        Err(_) => 1,
    }
}

/// normalise.awk on one line of GNU tar -tv:
///   mode owner/group size date time name[ -> target | link to target]
/// The name is fields 6 on, joined by one space; a leading ./ or / and a
/// trailing / are a producer's habit, not a difference. A hardlink's mode is
/// recorded as @hardlink (tar prints the link's, not the target's) and
/// resolved later. Ok(line) is `name\tmode\tuid\tgid\tlink\n`, Err(line) a
/// whiteout's `WHITEOUT\tname\n` for standard error, None a line skipped.
fn normalise(rec: &[u8]) -> Option<Result<Vec<u8>, Vec<u8>>> {
    let f = tools::awk_fields(rec);
    let mut mode: Vec<u8> = f.first().map(|x| x.to_vec()).unwrap_or_default();
    let own = f.get(1).copied().unwrap_or(b"");
    let mut parts = own.split(|&c| c == b'/');
    let (uid, gid): (&[u8], &[u8]) =
        if own.is_empty() { (b"", b"") } else { (parts.next().unwrap_or(b""), parts.next().unwrap_or(b"")) };
    let mut name: Vec<u8> = f.iter().skip(5).copied().collect::<Vec<_>>().join(&b' ');
    let find = |h: &[u8], n: &[u8]| h.windows(n.len()).position(|w| w == n);
    let mut link: Vec<u8> = Vec::new();
    if let Some(i) = find(&name, b" -> ") {
        link = name[i + 4..].to_vec();
        name.truncate(i);
    } else if let Some(i) = find(&name, b" link to ") {
        link = name[i + 9..].to_vec();
        name.truncate(i);
        mode = b"@hardlink".to_vec();
    }
    let strip = |v: &mut Vec<u8>| {
        if v.starts_with(b"./") {
            v.drain(..2);
        }
        if v.starts_with(b"/") {
            v.remove(0);
        }
    };
    strip(&mut name);
    strip(&mut link);
    if name.is_empty() || name == b"." {
        return None;
    }
    if name != b"/" && name.ends_with(b"/") {
        name.pop();
    }
    // whiteouts are a layered-image concept; a freshly composed rootfs must
    // not contain any
    let last = name.rsplit(|&c| c == b'/').next().unwrap_or(&name[..]);
    if last.starts_with(b".wh.") {
        let mut w = b"WHITEOUT\t".to_vec();
        w.extend_from_slice(&name);
        w.push(b'\n');
        return Some(Err(w));
    }
    let mut o = name;
    for x in [&mode[..], uid, gid, &link[..]] {
        o.push(b'\t');
        o.extend_from_slice(x);
    }
    o.push(b'\n');
    Some(Ok(o))
}

/// awk's records: lines, the last without its newline too, none for "".
fn records(b: &[u8]) -> Vec<&[u8]> {
    let mut v: Vec<&[u8]> = b.split(|&c| c == b'\n').collect();
    if v.last().is_some_and(|l| l.is_empty()) {
        v.pop();
    }
    v
}

/// normalise.awk over a whole listing: (lines, whiteout lines).
fn normalise_all(listing: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let (mut raw, mut wh) = (Vec::new(), Vec::new());
    for r in records(listing) {
        match normalise(r) {
            Some(Ok(l)) => raw.extend_from_slice(&l),
            Some(Err(w)) => wh.extend_from_slice(&w),
            None => {}
        }
    }
    (raw, wh)
}

/// `tac`: the lines in reverse order, each as it was.
fn tac(b: &[u8]) -> Vec<u8> {
    let mut l = tools::lines(b);
    l.reverse();
    l.concat()
}

/// resolve_links | the scope awk: hardlinks take their target's mode and
/// owner (resolved within the same side), usr/etc/ is etc/ again, and only
/// usr/ and etc/ are kept. `name\tmode\tuid\tgid\n` per path.
fn scope(all: &[u8]) -> Vec<u8> {
    let recs = records(all);
    let field = |f: &[&[u8]], i: usize| f.get(i).copied().unwrap_or(b"").to_vec();
    let mut meta: HashMap<Vec<u8>, (Vec<u8>, Vec<u8>, Vec<u8>)> = HashMap::new();
    for r in &recs {
        let f = tools::awk_split(r, b'\t');
        meta.insert(field(&f, 0), (field(&f, 1), field(&f, 2), field(&f, 3)));
    }
    let mut out = Vec::new();
    for r in &recs {
        let f = tools::awk_split(r, b'\t');
        let (mut m, mut u, mut g) = (field(&f, 1), field(&f, 2), field(&f, 3));
        if m == b"@hardlink" {
            if let Some((tm, tu, tg)) = meta.get(&field(&f, 4)) {
                (m, u, g) = (tm.clone(), tu.clone(), tg.clone());
            }
        }
        let mut p = field(&f, 0);
        if p.starts_with(b"usr/etc/") {
            p.drain(..4);
        }
        if !(p.starts_with(b"usr/") || p.starts_with(b"etc/")) {
            continue;
        }
        for (i, x) in [p, m, u, g].into_iter().enumerate() {
            if i > 0 {
                out.push(b'\t');
            }
            out.extend_from_slice(&x);
        }
        out.push(b'\n');
    }
    out
}

/// The classify awk on join's lines (path, source mode uid gid, chunked
/// mode uid gid): (benign, critical) report lines. Ownership changes,
/// setuid/setgid gained or lost and new world-writability are critical.
fn classify(both: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let (mut benign, mut critical) = (Vec::new(), Vec::new());
    // substr(m, i, 1): a character, as gawk counts them
    let bit = |m: &[u8], i: usize| -> String { String::from_utf8_lossy(m).chars().nth(i - 1).map(String::from).unwrap_or_default() };
    let s_bit = |m: &[u8], i: usize| matches!(bit(m, i).as_str(), "s" | "S");
    for r in records(both) {
        let f = tools::awk_split(r, b'\t');
        let g = |i: usize| f.get(i).copied().unwrap_or(b"");
        let (path, smode, suid, sgid, cmode, cuid, cgid) = (g(0), g(1), g(2), g(3), g(4), g(5), g(6));
        if tools::awk_eq(smode, cmode) && tools::awk_eq(suid, cuid) && tools::awk_eq(sgid, cgid) {
            continue;
        }
        let mut crit = !tools::awk_eq(suid, cuid) || !tools::awk_eq(sgid, cgid);
        crit |= s_bit(smode, 4) != s_bit(cmode, 4);
        crit |= s_bit(smode, 7) != s_bit(cmode, 7);
        crit |= bit(smode, 9) != "w" && bit(cmode, 9) == "w";
        let mut line = Vec::new();
        for (sep, x) in [(&b""[..], path), (b"  ", smode), (b" ", suid), (b":", sgid), (b"  ->  ", cmode), (b" ", cuid), (b":", cgid)] {
            line.extend_from_slice(sep);
            line.extend_from_slice(x);
        }
        line.push(b'\n');
        if crit {
            critical.extend_from_slice(&line);
        } else {
            benign.extend_from_slice(&line);
        }
    }
    (benign, critical)
}

/// `$(date +%s)`, as arithmetic takes it: "" (no date to run) is 0.
fn date_s(line: u32) -> i64 {
    let (_, s) = Cmd::new("date", line).arg("+%s").output();
    s.trim().parse().unwrap_or(0)
}

/// `$(nproc 2>/dev/null || echo 4)`.
fn nproc() -> String {
    let (st, mut out) = Cmd::new("nproc", 171).stderr(Io::Null).output_raw();
    if st != 0 {
        out.extend_from_slice(b"4\n");
    }
    sh::subst(&out)
}

type Started = (Result<std::process::Child, i32>, Result<(std::process::Child, std::fs::File), i32>);

/// `( set -o pipefail; podman export CID 2>/dev/null | tar -tv
/// --numeric-owner -f - 2>/dev/null | ...` started: export and tar.
fn start_source(cid: &str) -> Option<Started> {
    let (r, w) = sh::pipe().ok()?;
    let export = Cmd::new("podman", 133).args(["export", cid]).stderr(Io::Null).stdout_fd(w).background().spawn();
    if let Ok(c) = &export {
        clean().kids.push(c.id() as i32);
    }
    let tar = Cmd::new("tar", 134).args(["-tv", "--numeric-owner", "-f", "-"]).stderr(Io::Null).stdin_fd(r).background().spawn_reader();
    if let Ok((c, _)) = &tar {
        clean().kids.push(c.id() as i32);
    }
    Some((export, tar))
}

/// `... | normalise > source.raw 2> source.wh )`, read and waited for: the
/// subshell's status.
fn list_source(started: Option<Started>, raw: &Path, wh: &Path) -> i32 {
    let st = list_source_files(started, raw, wh);
    set_listing(false);
    st
}

fn list_source_files(started: Option<Started>, raw: &Path, wh: &Path) -> i32 {
    let Some((export, tar)) = started else { return 1 };
    let (Ok(rawf), Ok(whf)) = (std::fs::File::create(raw), std::fs::File::create(wh)) else { return 1 };
    let mut awk_status = 0;
    let tar_status = match tar {
        Ok((child, mut out)) => {
            let (mut rawf, mut whf) = (BufWriter::new(rawf), BufWriter::new(whf));
            let mut buf = vec![0u8; 1 << 16];
            let mut pending: Vec<u8> = Vec::new();
            let mut emit = |rec: &[u8], rawf: &mut BufWriter<std::fs::File>, whf: &mut BufWriter<std::fs::File>| {
                let ok = match normalise(rec) {
                    Some(Ok(l)) => rawf.write_all(&l).is_ok(),
                    Some(Err(x)) => whf.write_all(&x).is_ok(),
                    None => true,
                };
                if !ok {
                    awk_status = 2;
                }
            };
            loop {
                let n = match out.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                pending.extend_from_slice(&buf[..n]);
                let mut start = 0;
                while let Some(i) = pending[start..].iter().position(|&c| c == b'\n') {
                    emit(&pending[start..start + i], &mut rawf, &mut whf);
                    start += i + 1;
                }
                pending.drain(..start);
            }
            if !pending.is_empty() {
                emit(&pending, &mut rawf, &mut whf);
            }
            if rawf.flush().is_err() || whf.flush().is_err() {
                awk_status = 2;
            }
            drop(out);
            wait_kid(child)
        }
        Err(s) => s,
    };
    let export_status = match export {
        Ok(c) => wait_kid(c),
        Err(s) => s,
    };
    [export_status, tar_status, awk_status].into_iter().rev().find(|&s| s != 0).unwrap_or(0)
}

/// One of xargs's commands: `tar -tv --numeric-owner -f "$3" 2>/dev/null |
/// awk -f normalise.awk`, under pipefail. (ok, lines, whiteout lines).
fn list_layer(blob: &[u8]) -> (bool, Vec<u8>, Vec<u8>) {
    let (st, out) = Cmd::new("tar", 177)
        .args(["-tv", "--numeric-owner", "-f"])
        .arg(tools::path_of(blob).as_os_str())
        .stderr(Io::Null)
        .stdin_null()
        .output_raw();
    let (raw, wh) = normalise_all(&out);
    (st == 0, raw, wh)
}

/// `xargs -P N -L1 bash -c '...' _ WORK < blobs.list`: each line's words
/// after WORK are $2 (the index) and $3 (the blob); N at a time, every one
/// run, and whether all of them succeeded.
fn list_layers(list: &[Vec<u8>], p: &str) -> (bool, Vec<u8>, Vec<u8>) {
    let par: usize = match p.parse::<usize>() {
        Ok(0) => list.len().max(1),
        Ok(n) => n,
        Err(_) => {
            let _ = sh::err(&format!("xargs: invalid number \"{p}\" for -P option\nTry 'xargs --help' for more information.\n"));
            return (false, Vec::new(), Vec::new());
        }
    };
    let mut jobs: Vec<Vec<u8>> = Vec::new();
    let mut ok = true;
    for l in list {
        match tools::xargs_words(l) {
            Ok(w) if w.is_empty() => {}
            Ok(w) => jobs.push(w.get(1).cloned().unwrap_or_default()),
            Err(m) => {
                let _ = sh::err(&m);
                ok = false;
                break;
            }
        }
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let results: Mutex<Vec<Option<(bool, Vec<u8>, Vec<u8>)>>> = Mutex::new(vec![None; jobs.len()]);
    std::thread::scope(|s| {
        for _ in 0..par.min(jobs.len()).max(1) {
            s.spawn(|| loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                if i >= jobs.len() {
                    break;
                }
                let r = list_layer(&jobs[i]);
                results.lock().unwrap_or_else(|e| e.into_inner())[i] = Some(r);
            });
        }
    });
    let (mut raw, mut wh) = (Vec::new(), Vec::new());
    for r in results.into_inner().unwrap_or_else(|e| e.into_inner()).into_iter().flatten() {
        ok &= r.0;
        raw.extend_from_slice(&r.1);
        wh.extend_from_slice(&r.2);
    }
    (ok, raw, wh)
}

/// `... | sort -u -t<TAB> -k1,1 > out`: the last writer for each path, as
/// the input order and sort's collation decide.
fn sort_unique(input: Vec<u8>, out: &Path, line: u32) {
    Cmd::new("sort", line).args(["-u", "-t\t", "-k1,1"]).stdin_bytes(input).stdout(Io::File(out.to_path_buf())).status();
}

fn arg(args: &[String], n: usize, line: u32) -> R<String> {
    match args.get(n - 1).filter(|a| !a.is_empty()) {
        Some(a) => Ok(a.clone()),
        None => Err(sh::param_unset(line, &n.to_string(), USAGE)),
    }
}

pub fn main(args: &[String]) -> R {
    let source = arg(args, 1, 37)?;
    let layout = arg(args, 2, 38)?;
    let tag = arg(args, 3, 39)?;

    let work = tools::mktemp(true)?;
    clean().work = Some(work.clone());
    sh::trap_fn(Some(cleanup));

    // Elapsed seconds on every phase: minutes of silence on a network
    // volume read as hung.
    let start = date_s(62);
    let say = |m: &str| {
        let now = date_s(63);
        sh::out(&format!("  [{:>4}s] {m}\n", now - start))
    };

    // Source side: a created container (never started), its rootfs
    // streamed by export, listed in the background while the layers are
    // read.
    let (_, cid) = Cmd::new("podman", 125).args(["create", &source, "/bin/true"]).stderr(Io::Null).output();
    if cid.is_empty() {
        sh::eecho(&format!("cannot create a container from {source}"))?;
        return Err(Exit(2));
    }
    clean().cid = cid.clone();
    say(&format!("listing the source image ({source})"))?;
    let (sraw, swh) = (work.join("source.raw"), work.join("source.wh"));
    let lister = {
        let started = start_source(&cid);
        let (sraw, swh) = (sraw.clone(), swh.clone());
        set_listing(true);
        std::thread::spawn(move || list_source(started, &sraw, &swh))
    };

    // Chunked side: every layer in manifest order, read from the blobs.
    let (_, manifest) =
        Cmd::new("skopeo", 144).args(["inspect", "--raw", &format!("oci:{layout}:{tag}")]).stderr(Io::Null).output();
    if manifest.is_empty() {
        sh::eecho(&format!("cannot read a manifest from oci:{layout}:{tag}"))?;
        return Err(Exit(2));
    }
    // $(jq -r '.layers[].digest'), fed the manifest, the jq done here
    let r = crate::json::run_each(manifest.as_bytes(), "<stdin>", true, false, false, &crate::json::prog::layer_digests);
    r.show_err();
    let layers = sh::subst_at(150, &r.out);
    if layers.is_empty() {
        sh::eecho("manifest lists no layers")?;
        return Err(Exit(2));
    }
    let mut list: Vec<Vec<u8>> = Vec::new();
    for l in layers.split('\n') {
        // read -r: blanks at either end go
        let digest = l.trim_matches(|c| c == ' ' || c == '\t');
        let blob = format!("{layout}/blobs/sha256/{}", digest.strip_prefix("sha256:").unwrap_or(digest));
        if !tools::is_file(Path::new(&blob)) {
            sh::eecho(&format!("missing blob for {digest}"))?;
            return Err(Exit(2));
        }
        list.push(format!("{:05} {blob}", list.len()).into_bytes());
    }
    let count = list.len();

    // Read in parallel, concatenated in manifest order: the union keeps the
    // last writer for each path, so order is not cosmetic.
    say(&format!("reading {count} chunked layers on {} cpus", nproc()))?;
    // xargs runs in the foreground, as a command bash waits for
    let fg = sh::Fg::begin();
    let (ok, craw, cwh) = list_layers(&list, &nproc());
    fg.end();
    if !ok {
        sh::eecho("could not read every chunked layer")?;
        return Err(Exit(2));
    }
    let (chunked_raw, chunked_wh) = (work.join("chunked.raw"), work.join("chunked.wh"));
    let _ = std::fs::write(&chunked_raw, &craw);
    let _ = std::fs::write(&chunked_wh, &cwh);
    say(&format!("read {count} chunked layers"))?;

    // A cut-short source listing is a failure, not a smaller source.
    let st = lister.join().unwrap_or(1);
    if st != 0 {
        sh::eecho(&format!("listing {source} failed"))?;
        return Err(Exit(2));
    }
    Cmd::new("podman", 190).args(["rm", "-f", &cid]).stdout(Io::Null).stderr(Io::Null).status();
    if !sh::nonempty_file(&sraw) {
        sh::eecho(&format!("listed nothing from {source}"))?;
        return Err(Exit(2));
    }
    say("source image listed")?;
    sh::echo(&format!("compared {count} chunked layers against {source}"))?;

    if sh::nonempty_file(&chunked_wh) {
        sh::eecho("whiteout entries in a freshly composed rootfs:")?;
        let (_, sorted) = Cmd::new("sort", 200).arg("-u").arg(&chunked_wh).output_raw();
        sh::err(&String::from_utf8_lossy(&tools::head(&sorted, 20)))?;
        return Err(Exit(2));
    }

    // Union (last writer wins), hardlinks resolved, expected transforms,
    // scope.
    let read = |p: &Path| std::fs::read(p).unwrap_or_default();
    let (sall, call) = (work.join("source.all"), work.join("chunked.all"));
    sort_unique(tac(&read(&sraw)), &sall, 210);
    sort_unique(tac(&craw), &call, 210);
    let (scmp, ccmp) = (work.join("source.cmp"), work.join("chunked.cmp"));
    sort_unique(scope(&read(&sall)), &scmp, 236);
    sort_unique(scope(&read(&call)), &ccmp, 236);

    let both = work.join("both");
    let only = work.join("only-source");
    Cmd::new("join", 241)
        .args(["-t\t", "-j1", "-o", "0,1.2,1.3,1.4,2.2,2.3,2.4"])
        .arg(&scmp)
        .arg(&ccmp)
        .stdout(Io::File(both.clone()))
        .status();
    Cmd::new("join", 243).args(["-t\t", "-j1", "-v1"]).arg(&scmp).arg(&ccmp).stdout(Io::File(only.clone())).status();

    let (benign_l, critical_l) = classify(&read(&both));
    let only_l = read(&only);
    let (benign, critical, missing) = (tools::wc_l(&benign_l), tools::wc_l(&critical_l), tools::wc_l(&only_l));

    if benign > 0 {
        sh::echo(&format!("mode drift on {benign} path(s), none security-relevant:"))?;
        sh::out_bytes(&tools::prefix(&tools::head(&benign_l, 40), "  "))?;
        if benign > 40 {
            sh::echo(&format!("  ... and {} more", benign - 40))?;
        }
    }
    if missing > 0 {
        sh::eecho("paths in the source image that the chunked image does not have:")?;
        sh::err(&String::from_utf8_lossy(&tools::prefix(&tools::cut_f1(&tools::head(&only_l, 40)), "  ")))?;
        if missing > 40 {
            sh::eecho(&format!("  ... and {} more", missing - 40))?;
        }
    }
    if critical > 0 {
        sh::eecho("ownership or privilege-bit changes across the rechunk:")?;
        sh::err(&String::from_utf8_lossy(&tools::prefix(&tools::head(&critical_l, 40), "  ")))?;
        if critical > 40 {
            sh::eecho(&format!("  ... and {} more", critical - 40))?;
        }
    }
    if critical > 0 || missing > 0 {
        return Err(Exit(1));
    }
    sh::echo("no ownership, setuid/setgid, or world-writable changes across the rechunk")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn n(s: &str) -> Option<Result<String, String>> {
        normalise(s.as_bytes()).map(|r| match r {
            Ok(v) => Ok(String::from_utf8(v).unwrap()),
            Err(v) => Err(String::from_utf8(v).unwrap()),
        })
    }

    #[test]
    fn tar_lines() {
        assert_eq!(n("-rwxr-xr-x 0/0    1234 2026-08-06 12:00 usr/bin/foo"), Some(Ok("usr/bin/foo\t-rwxr-xr-x\t0\t0\t\n".into())));
        assert_eq!(n("lrwxrwxrwx 0/0 0 2026-08-06 12:00 ./usr/bin/bar -> baz"), Some(Ok("usr/bin/bar\tlrwxrwxrwx\t0\t0\tbaz\n".into())));
        assert_eq!(
            n("hrw-r--r-- 0/0 0 2026-08-06 12:00 usr/bin/qux link to /usr/bin/foo"),
            Some(Ok("usr/bin/qux\t@hardlink\t0\t0\tusr/bin/foo\n".into()))
        );
        assert_eq!(n("drwxr-xr-x 0/0 0 2026-08-06 12:00 ./usr/"), Some(Ok("usr\tdrwxr-xr-x\t0\t0\t\n".into())));
        assert_eq!(n("-rw-r--r-- 0/0 0 2026-08-06 12:00 a   b  c"), Some(Ok("a b c\t-rw-r--r--\t0\t0\t\n".into())));
        assert_eq!(n("-rw-r--r-- 0/0 0 2026-08-06 12:00 usr/.wh.gone"), Some(Err("WHITEOUT\tusr/.wh.gone\n".into())));
        assert_eq!(n("drwxr-xr-x 0/0 0 2026-08-06 12:00 ./"), None);
        assert_eq!(n(""), None);
    }

    #[test]
    fn scoping() {
        let all = b"etc/x\t-rw-r--r--\t0\t0\t\nusr/etc/y\t-rw-------\t0\t0\t\nusr/h\t@hardlink\t0\t0\tusr/t\nusr/t\t-rwsr-xr-x\t0\t5\t\nvar/z\t-rw-r--r--\t0\t0\t\n";
        assert_eq!(
            String::from_utf8(scope(all)).unwrap(),
            "etc/x\t-rw-r--r--\t0\t0\netc/y\t-rw-------\t0\t0\nusr/h\t-rwsr-xr-x\t0\t5\nusr/t\t-rwsr-xr-x\t0\t5\n"
        );
    }

    #[test]
    fn classes() {
        let both = b"usr/a\t-rw-r--r--\t0\t0\t-rw-r--r--\t0\t0\nusr/b\t-rw-r--r--\t0\t0\t-rw-rw-r--\t0\t0\nusr/c\t-rwsr-xr-x\t0\t0\t-rwxr-xr-x\t0\t0\nusr/d\t-rw-r--r--\t0\t0\t-rw-r--r--\t1\t0\nusr/e\t-rw-r--r--\t0\t0\t-rw-r--rw-\t0\t0\nusr/f\t-rwxr-sr-x\t0\t0\t-rwxr-xr-x\t0\t0\n";
        let (b, c) = classify(both);
        assert_eq!(String::from_utf8(b).unwrap(), "usr/b  -rw-r--r-- 0:0  ->  -rw-rw-r-- 0:0\n");
        assert_eq!(
            String::from_utf8(c).unwrap(),
            "usr/c  -rwsr-xr-x 0:0  ->  -rwxr-xr-x 0:0\nusr/d  -rw-r--r-- 0:0  ->  -rw-r--r-- 1:0\nusr/e  -rw-r--r-- 0:0  ->  -rw-r--rw- 0:0\nusr/f  -rwxr-sr-x 0:0  ->  -rwxr-xr-x 0:0\n"
        );
    }

    #[test]
    fn tac_reverses() {
        assert_eq!(tac(b"a\nb\nc\n"), b"c\nb\na\n");
    }
}
