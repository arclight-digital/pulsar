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
//! It runs podman, skopeo and tar. The listings are held and compared in
//! memory, paths in byte order. However it ends, the source listing's
//! commands are stopped and the container it made is removed.

use crate::run::{self, fail, R};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::Mutex;

const USAGE: &str = "usage: diff-chunk-metadata.sh <source-image> <layout-dir> <tag>";

/// What must not outlive the program: the source listing's commands, and
/// the container they read.
struct Leftovers {
    listing: Vec<Child>,
    container: String,
}

static LEFT: Mutex<Leftovers> = Mutex::new(Leftovers { listing: Vec::new(), container: String::new() });

fn left() -> std::sync::MutexGuard<'static, Leftovers> {
    LEFT.lock().unwrap_or_else(|e| e.into_inner())
}

/// The source listing stopped and the container removed.
fn cleanup() {
    let (listing, container) = {
        let mut l = left();
        (std::mem::take(&mut l.listing), std::mem::take(&mut l.container))
    };
    for child in &listing {
        // not yet waited for (that happens with LEFT held), so the pid is
        // still this child's
        let _ = nix::sys::signal::kill(nix::unistd::Pid::from_raw(child.id() as i32), nix::sys::signal::Signal::SIGTERM);
    }
    if !container.is_empty() {
        run::status(run::cmd("podman").args(["rm", "-f", &container]).stdout(Stdio::null()).stderr(Stdio::null()));
    }
}

/// One path of a listing.
#[derive(Debug, Clone, PartialEq)]
struct Entry {
    /// tar's ten characters (`-rwsr-xr-x`); a hardlink has its target's,
    /// once resolved
    mode: String,
    uid: String,
    gid: String,
    /// what a hardlink links to, until resolved
    hardlink: Option<String>,
}

/// What one line of `tar -tv --numeric-owner` says.
#[derive(Debug, PartialEq)]
enum Line {
    Entry(String, Entry),
    /// `.wh.` names are a layered image's deletions; a freshly composed
    /// rootfs must not contain any
    Whiteout(String),
    /// the root itself
    Skip,
}

/// A path as both sides spell it: a leading ./ or / and a trailing / are a
/// producer's habit, not a difference.
fn tidy(path: &str) -> &str {
    let path = path.strip_prefix("./").unwrap_or(path);
    let path = path.strip_prefix('/').unwrap_or(path);
    path.strip_suffix('/').unwrap_or(path)
}

/// One line of GNU tar -tv:
///   mode owner/group size date time name[ -> target | link to target]
/// None for a line that is not that.
fn parse(line: &str) -> Option<Line> {
    let fields: Vec<&str> = line.split_whitespace().collect();
    if fields.len() < 6 {
        return None;
    }
    let (uid, gid) = fields[1].split_once('/')?;
    let rest = fields[5..].join(" ");
    let (name, hardlink) = match (rest.split_once(" -> "), rest.split_once(" link to ")) {
        (Some((name, _)), _) => (name, None),
        (None, Some((name, target))) => (name, Some(tidy(target).to_string())),
        (None, None) => (rest.as_str(), None),
    };
    let name = tidy(name);
    if name.is_empty() || name == "." {
        return Some(Line::Skip);
    }
    if name.rsplit('/').next().is_some_and(|last| last.starts_with(".wh.")) {
        return Some(Line::Whiteout(name.to_string()));
    }
    let entry = Entry { mode: fields[0].to_string(), uid: uid.to_string(), gid: gid.to_string(), hardlink };
    Some(Line::Entry(name.to_string(), entry))
}

/// A listing read: its paths (a later line for a path replaces an earlier
/// one) and its whiteouts.
#[derive(Default)]
struct Listing {
    paths: BTreeMap<String, Entry>,
    whiteouts: BTreeSet<String>,
}

impl Listing {
    /// Takes tar's lines in; false at the first that cannot be read.
    fn read(&mut self, tar: impl BufRead) -> bool {
        for line in tar.lines() {
            match line.ok().as_deref().map(parse) {
                Some(Some(Line::Entry(path, e))) => {
                    self.paths.insert(path, e);
                }
                Some(Some(Line::Whiteout(path))) => {
                    self.whiteouts.insert(path);
                }
                Some(Some(Line::Skip)) => {}
                _ => return false,
            }
        }
        true
    }

    /// What is compared: hardlinks with their target's mode and owner,
    /// usr/etc/ as etc/ again, and only usr/ and etc/. A path listed both
    /// as etc/x and usr/etc/x is etc/x's.
    fn compared(&self) -> BTreeMap<String, Entry> {
        let mut out = BTreeMap::new();
        for (path, e) in &self.paths {
            let e = e.hardlink.as_ref().and_then(|target| self.paths.get(target)).unwrap_or(e);
            let path = match path.strip_prefix("usr/etc/") {
                Some(rest) => format!("etc/{rest}"),
                None => path.clone(),
            };
            if path.starts_with("usr/") || path.starts_with("etc/") {
                out.entry(path).or_insert_with(|| e.clone());
            }
        }
        out
    }
}

/// How the two sides differ.
#[derive(Default, Debug, PartialEq)]
struct Drift {
    /// a mode moved, with nothing security-relevant in it
    benign: Vec<String>,
    /// an owner changed, a setuid or setgid bit was gained or lost, or the
    /// path became world-writable
    critical: Vec<String>,
    /// in the source and not in the chunked image
    missing: Vec<String>,
}

fn drift(source: &BTreeMap<String, Entry>, chunked: &BTreeMap<String, Entry>) -> Drift {
    let mut d = Drift::default();
    let set_id = |mode: &str, at: usize| matches!(mode.chars().nth(at), Some('s' | 'S'));
    let world_writable = |mode: &str| mode.chars().nth(8) == Some('w');
    for (path, s) in source {
        let Some(c) = chunked.get(path) else {
            d.missing.push(path.clone());
            continue;
        };
        if (&s.mode, &s.uid, &s.gid) == (&c.mode, &c.uid, &c.gid) {
            continue;
        }
        let critical = s.uid != c.uid
            || s.gid != c.gid
            || set_id(&s.mode, 3) != set_id(&c.mode, 3)
            || set_id(&s.mode, 6) != set_id(&c.mode, 6)
            || (!world_writable(&s.mode) && world_writable(&c.mode));
        let line = format!("{path}  {} {}:{}  ->  {} {}:{}", s.mode, s.uid, s.gid, c.mode, c.uid, c.gid);
        if critical {
            d.critical.push(line);
        } else {
            d.benign.push(line);
        }
    }
    d
}

#[derive(Deserialize)]
struct Manifest {
    layers: Vec<Layer>,
}

#[derive(Deserialize)]
struct Layer {
    digest: String,
}

/// `podman export CID | tar -tv --numeric-owner -f -`, read to its end: the
/// source's listing, or None when either command failed or a line could
/// not be read.
fn list_source(container: &str) -> Option<Listing> {
    let mut export = run::cmd("podman").args(["export", container]).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let exported = export.stdout.take();
    let mut l = left();
    l.listing.push(export);
    let mut tar = run::cmd("tar");
    tar.args(["-tv", "--numeric-owner", "-f", "-"]).stdin(exported?).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut tar = tar.spawn().ok()?;
    let lines = tar.stdout.take();
    l.listing.push(tar);
    drop(l);

    let mut listing = Listing::default();
    let read = listing.read(BufReader::new(lines?));
    // waited for with LEFT held: cleanup never signals a pid that was reaped
    let mut l = left();
    let ended: Vec<bool> = l.listing.iter_mut().map(|c| c.wait().is_ok_and(|s| s.success())).collect();
    l.listing.clear();
    (read && ended == [true, true]).then_some(listing)
}

/// `tar -tv --numeric-owner -f BLOB` for every layer, as many at a time as
/// there are CPUs, taken into one listing in manifest order. None when a
/// layer could not be read.
fn list_layers(blobs: &[PathBuf], at_once: usize) -> Option<Listing> {
    let next = std::sync::atomic::AtomicUsize::new(0);
    let read: Mutex<Vec<Option<Vec<u8>>>> = Mutex::new(vec![None; blobs.len()]);
    std::thread::scope(|s| {
        for _ in 0..at_once.clamp(1, blobs.len().max(1)) {
            s.spawn(|| loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let Some(blob) = blobs.get(i) else { break };
                let mut tar = run::cmd("tar");
                tar.args(["-tv", "--numeric-owner", "-f"]).arg(blob).stdin(Stdio::null()).stderr(Stdio::null());
                if let (0, lines) = run::stdout_bytes(&mut tar) {
                    read.lock().unwrap_or_else(|e| e.into_inner())[i] = Some(lines);
                }
            });
        }
    });
    let mut listing = Listing::default();
    for lines in read.into_inner().unwrap_or_else(|e| e.into_inner()) {
        if !listing.read(lines?.as_slice()) {
            return None;
        }
    }
    Some(listing)
}

/// Up to `most` lines on standard error, each indented, and how many more
/// there are.
fn report(lines: &[String], most: usize) {
    for l in lines.iter().take(most) {
        run::note(&format!("  {l}"));
    }
    if lines.len() > most {
        run::note(&format!("  ... and {} more", lines.len() - most));
    }
}

pub fn main(args: &[String]) -> R {
    let [source, layout, tag] = args else { return fail(1, USAGE) };
    if source.is_empty() || layout.is_empty() || tag.is_empty() {
        return fail(1, USAGE);
    }
    run::at_exit(cleanup);

    // Elapsed seconds on every phase: minutes of silence on a network
    // volume read as hung.
    let start = std::time::Instant::now();
    let say = |m: &str| run::line(&format!("  [{:>4}s] {m}", start.elapsed().as_secs()));

    // Source side: a created container (never started), its rootfs
    // streamed by export, listed in the background while the layers are
    // read.
    let (_, container) = run::stdout(run::cmd("podman").args(["create", source, "/bin/true"]).stderr(Stdio::null()));
    if container.is_empty() {
        return fail(2, &format!("cannot create a container from {source}"));
    }
    left().container = container.clone();
    say(&format!("listing the source image ({source})"))?;
    let lister = {
        let container = container.clone();
        std::thread::spawn(move || list_source(&container))
    };

    // Chunked side: every layer in manifest order, read from the blobs.
    let from = format!("oci:{layout}:{tag}");
    let (_, manifest) = run::stdout(run::cmd("skopeo").args(["inspect", "--raw", &from]).stderr(Stdio::null()));
    if manifest.is_empty() {
        return fail(2, &format!("cannot read a manifest from {from}"));
    }
    let manifest: Manifest = match serde_json::from_str(&manifest) {
        Ok(m) => m,
        Err(e) => return fail(2, &format!("cannot read the layers in the manifest of {from}: {e}")),
    };
    if manifest.layers.is_empty() {
        return fail(2, "manifest lists no layers");
    }
    let mut blobs = Vec::new();
    for Layer { digest } in &manifest.layers {
        let blob = digest.strip_prefix("sha256:").map(|hex| Path::new(layout).join("blobs/sha256").join(hex));
        match blob {
            Some(b) if b.is_file() => blobs.push(b),
            _ => return fail(2, &format!("missing blob for {digest}")),
        }
    }
    let count = blobs.len();

    // Read in parallel, taken in manifest order: the last writer for each
    // path wins, so order is not cosmetic.
    let cpus = std::thread::available_parallelism().map_or(4, usize::from);
    say(&format!("reading {count} chunked layers on {cpus} cpus"))?;
    let Some(chunked) = list_layers(&blobs, cpus) else {
        return fail(2, "could not read every chunked layer");
    };
    say(&format!("read {count} chunked layers"))?;

    // A cut-short source listing is a failure, not a smaller source.
    let Some(listed) = lister.join().ok().flatten() else {
        return fail(2, &format!("listing {source} failed"));
    };
    run::status(run::cmd("podman").args(["rm", "-f", &container]).stdout(Stdio::null()).stderr(Stdio::null()));
    if listed.paths.is_empty() {
        return fail(2, &format!("listed nothing from {source}"));
    }
    say("source image listed")?;
    run::line(&format!("compared {count} chunked layers against {source}"))?;

    if !chunked.whiteouts.is_empty() {
        report(&chunked.whiteouts.iter().cloned().collect::<Vec<_>>(), 20);
        return fail(2, "whiteout entries in a freshly composed rootfs");
    }

    let d = drift(&listed.compared(), &chunked.compared());
    if !d.benign.is_empty() {
        run::line(&format!("mode drift on {} path(s), none security-relevant:", d.benign.len()))?;
        for l in d.benign.iter().take(40) {
            run::line(&format!("  {l}"))?;
        }
        if d.benign.len() > 40 {
            run::line(&format!("  ... and {} more", d.benign.len() - 40))?;
        }
    }
    if !d.missing.is_empty() {
        run::note("paths in the source image that the chunked image does not have:");
        report(&d.missing, 40);
    }
    if !d.critical.is_empty() {
        run::note("ownership or privilege-bit changes across the rechunk:");
        report(&d.critical, 40);
    }
    if !d.critical.is_empty() || !d.missing.is_empty() {
        return fail(
            1,
            &format!("the rechunk changed owner or privilege bits on {} path(s) and lost {}", d.critical.len(), d.missing.len()),
        );
    }
    run::line("no ownership, setuid/setgid, or world-writable changes across the rechunk")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(mode: &str, uid: &str, gid: &str) -> Entry {
        Entry { mode: mode.into(), uid: uid.into(), gid: gid.into(), hardlink: None }
    }

    #[test]
    fn tar_lines() {
        let e = |l: &str| match parse(l) {
            Some(Line::Entry(p, e)) => (p, e),
            other => panic!("{l}: {other:?}"),
        };
        assert_eq!(e("-rwxr-xr-x 0/0    1234 2026-08-06 12:00 usr/bin/foo"), ("usr/bin/foo".into(), entry("-rwxr-xr-x", "0", "0")));
        assert_eq!(e("lrwxrwxrwx 0/7 0 2026-08-06 12:00 ./usr/bin/bar -> baz"), ("usr/bin/bar".into(), entry("lrwxrwxrwx", "0", "7")));
        let (p, link) = e("hrw-r--r-- 0/0 0 2026-08-06 12:00 usr/bin/qux link to /usr/bin/foo");
        assert_eq!((p.as_str(), link.hardlink.as_deref()), ("usr/bin/qux", Some("usr/bin/foo")));
        assert_eq!(e("drwxr-xr-x 0/0 0 2026-08-06 12:00 ./usr/").0, "usr");
        assert_eq!(e("-rw-r--r-- 0/0 0 2026-08-06 12:00 a   b  c").0, "a b c");
        assert_eq!(parse("-rw-r--r-- 0/0 0 2026-08-06 12:00 usr/.wh.gone"), Some(Line::Whiteout("usr/.wh.gone".into())));
        assert_eq!(parse("drwxr-xr-x 0/0 0 2026-08-06 12:00 ./"), Some(Line::Skip));
        // not a line of tar's: the listing cannot be trusted
        assert_eq!(parse(""), None);
        assert_eq!(parse("tar: Unexpected EOF in archive"), None);
        assert_eq!(parse("-rw-r--r-- root 0 2026-08-06 12:00 usr/x"), None);
    }

    fn listing(lines: &str) -> Listing {
        let mut l = Listing::default();
        assert!(l.read(lines.as_bytes()));
        l
    }

    #[test]
    fn the_last_line_for_a_path_wins_and_a_bad_line_stops_the_read() {
        let l = listing("-rw-r--r-- 0/0 0 d t usr/a\n-rwxr-xr-x 1/2 0 d t usr/a\n-rw-r--r-- 0/0 0 d t usr/.wh.b\n");
        assert_eq!(l.paths["usr/a"], entry("-rwxr-xr-x", "1", "2"));
        assert_eq!(l.whiteouts.iter().collect::<Vec<_>>(), ["usr/.wh.b"]);
        assert!(!Listing::default().read("-rw-r--r-- 0/0 0 d t usr/a\nwhat\n".as_bytes()));
    }

    #[test]
    fn what_is_compared() {
        let l = listing(
            "-rw-r--r-- 0/0 0 d t etc/x\n-rw------- 0/0 0 d t usr/etc/y\nhrw-r--r-- 0/0 0 d t usr/h link to usr/t\n-rwsr-xr-x 0/5 0 d t usr/t\n-rw-r--r-- 0/0 0 d t var/z\n-rw-rw-rw- 9/9 0 d t usr/etc/x\nhrw-r--r-- 3/4 0 d t usr/dangling link to usr/nowhere\n",
        );
        let c = l.compared();
        assert_eq!(c.keys().collect::<Vec<_>>(), ["etc/x", "etc/y", "usr/dangling", "usr/h", "usr/t"]);
        assert_eq!(c["etc/x"], entry("-rw-r--r--", "0", "0"));
        assert_eq!(c["etc/y"], entry("-rw-------", "0", "0"));
        assert_eq!(c["usr/h"], entry("-rwsr-xr-x", "0", "5"));
        assert_eq!((c["usr/dangling"].mode.as_str(), c["usr/dangling"].uid.as_str()), ("hrw-r--r--", "3"));
    }

    #[test]
    fn classes() {
        let side = |v: &[(&str, &str, &str)]| -> BTreeMap<String, Entry> {
            v.iter().map(|(p, m, u)| (p.to_string(), entry(m, u, "0"))).collect()
        };
        let source = side(&[
            ("usr/a", "-rw-r--r--", "0"),
            ("usr/b", "-rw-r--r--", "0"),
            ("usr/c", "-rwsr-xr-x", "0"),
            ("usr/d", "-rw-r--r--", "0"),
            ("usr/e", "-rw-r--r--", "0"),
            ("usr/f", "-rwxr-sr-x", "0"),
            ("usr/g", "-rw-r--rw-", "0"),
            ("usr/gone", "-rw-r--r--", "0"),
        ]);
        let chunked = side(&[
            ("usr/a", "-rw-r--r--", "0"),
            ("usr/b", "-rw-rw-r--", "0"),
            ("usr/c", "-rwxr-xr-x", "0"),
            ("usr/d", "-rw-r--r--", "1"),
            ("usr/e", "-rw-r--rw-", "0"),
            ("usr/f", "-rwxr-xr-x", "0"),
            ("usr/g", "-rw-r--r--", "0"),
            ("usr/new", "-rw-r--r--", "0"),
        ]);
        let d = drift(&source, &chunked);
        assert_eq!(d.benign, ["usr/b  -rw-r--r-- 0:0  ->  -rw-rw-r-- 0:0", "usr/g  -rw-r--rw- 0:0  ->  -rw-r--r-- 0:0"]);
        assert_eq!(
            d.critical,
            [
                "usr/c  -rwsr-xr-x 0:0  ->  -rwxr-xr-x 0:0",
                "usr/d  -rw-r--r-- 0:0  ->  -rw-r--r-- 1:0",
                "usr/e  -rw-r--r-- 0:0  ->  -rw-r--rw- 0:0",
                "usr/f  -rwxr-sr-x 0:0  ->  -rwxr-xr-x 0:0",
            ]
        );
        assert_eq!(d.missing, ["usr/gone"]);
        let mut gid = chunked.clone();
        gid.get_mut("usr/a").unwrap().gid = "7".into();
        assert_eq!(drift(&source, &gid).critical[0], "usr/a  -rw-r--r-- 0:0  ->  -rw-r--r-- 0:7");
    }

    #[test]
    fn a_manifest_names_its_layers() {
        let m: Manifest = serde_json::from_str(r#"{"schemaVersion":2,"layers":[{"digest":"sha256:aa","size":1},{"digest":"sha256:bb"}]}"#).unwrap();
        assert_eq!(m.layers.iter().map(|l| l.digest.as_str()).collect::<Vec<_>>(), ["sha256:aa", "sha256:bb"]);
        for bad in ["{}", r#"{"layers":null}"#, r#"{"layers":[{"size":1}]}"#, r#"{"layers":[{"digest":7}]}"#, "[]", ""] {
            assert!(serde_json::from_str::<Manifest>(bad).is_err(), "{bad}");
        }
    }
}
