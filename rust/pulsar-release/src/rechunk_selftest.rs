//! rechunk-selftest [--no-build] [--quick] [--work DIR]: the whole rechunk
//! path exercised against a toy image, in minutes, anywhere.
//!
//! The toy is silverblue plus three marker files, named like production
//! (ghcr.io/arclight-digital/pulsar-selftest, never pushed): a reference
//! that falls back to a registry pull would pull a DIFFERENT image under a
//! registry-shaped name, which is the bug a safe local name can't
//! reproduce. Three questions about reference resolution (--from reads local
//! storage; an absent image falls back to a pull, silently; a graphroot that
//! resolves elsewhere is refused), then, unless --quick, a full chunk whose
//! layers must hold the marker, and scripts/diff-chunk-metadata.sh on it.
//!
//! Exit: 0 all questions answered and the answers are good, 1 a check
//! failed, 2 could not determine. podman, skopeo, tar, timeout and the
//! sibling script are run as the script ran them; jq, grep, tail, sed, cat and
//! mkdir -p are done here. --help prints the script's header, lines 2-30,
//! as its `sed -n '2,30p' "$0"` did. (Port of scripts/rechunk-selftest.sh.)

use crate::sh::{self, Cmd, Exit, Io, R};
use crate::tools;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

const HELP: &str = include_str!("help/rechunk-selftest.txt");

struct Selftest {
    repo: String,
    fv: String,
    toy: String,
    work: String,
    work_target: String,
    graphroot: String,
    mount_target: String,
    storage_conf: String,
}

/// Where a step's messages go: the terminal, or a log the caller opened.
enum Sink<'a> {
    Term,
    Log(&'a std::fs::File),
}

impl Sink<'_> {
    fn err(&self, m: &str) {
        match self {
            Sink::Term => {
                let _ = sh::err(m);
            }
            Sink::Log(mut f) => {
                let _ = f.write_all(m.as_bytes());
            }
        }
    }
}

/// `/mnt/x` is `/var/mnt/x` inside an ostree image, where /mnt is a link.
fn target(p: &str) -> String {
    if p.starts_with("/mnt/") {
        format!("/var{p}")
    } else {
        p.to_string()
    }
}

/// `printf ... > path` where a failure is bash's message and the script
/// carries on.
fn write_or_say(line: u32, p: &str, data: &[u8], sink: &Sink) -> bool {
    match std::fs::File::create(p).and_then(|mut f| f.write_all(data)) {
        Ok(()) => true,
        Err(e) => {
            sink.err(&sh::bash_msg(line, &format!("{p}: {}", sh::strerror(e.raw_os_error().unwrap_or(libc::EIO)))));
            false
        }
    }
}

/// A log's bytes, or grep's message (one per grep the script ran on it).
fn read_log(p: &str, greps: usize) -> Option<Vec<u8>> {
    match std::fs::read(p) {
        Ok(b) => Some(b),
        Err(e) => {
            let m = format!("grep: {p}: {}\n", sh::strerror(e.raw_os_error().unwrap_or(libc::EIO)));
            for _ in 0..greps {
                let _ = sh::err(&m);
            }
            None
        }
    }
}

/// `tail -N log | sed 's/^/PREFIX/'` to standard output, or `tail -N log >&2`.
fn tail_of(p: &str, n: usize, pre: &str, to_err: bool) -> R {
    match std::fs::read(p) {
        Ok(b) => {
            let t = tools::tail(&b, n);
            if to_err {
                sh::err(&String::from_utf8_lossy(&t))
            } else {
                sh::out_bytes(&tools::prefix(&t, pre))
            }
        }
        // tail opens a folder, then fails reading it
        Err(e) if e.raw_os_error() == Some(libc::EISDIR) => {
            sh::err(&format!("tail: error reading {}: {}\n", tools::quoteaf(p.as_bytes()), sh::strerror(libc::EISDIR)))
        }
        Err(e) => sh::err(&format!(
            "tail: cannot open {} for reading: {}\n",
            tools::quoteaf(p.as_bytes()),
            sh::strerror(e.raw_os_error().unwrap_or(libc::EIO))
        )),
    }
}

impl Selftest {
    /// An OCI layout the tool can open: it opens the destination before it
    /// resolves --from, so an unseeded one masks the answer.
    fn seed(&self, slot: &str, sink: &Sink) -> bool {
        let d = format!("{}/{slot}", self.work);
        if let Err(e) = sh::rm_rf(Path::new(&d)) {
            sink.err(&format!(
                "rm: cannot remove {}: {}\n",
                tools::quoteaf(d.as_bytes()),
                sh::strerror(e.raw_os_error().unwrap_or(libc::EIO))
            ));
        }
        if let Err(m) = tools::mkdir_p_msg(Path::new(&format!("{d}/blobs/sha256"))) {
            sink.err(&m);
            return false;
        }
        write_or_say(125, &format!("{d}/oci-layout"), br#"{"imageLayoutVersion":"1.0.0"}"#, sink);
        write_or_say(126, &format!("{d}/index.json"), br#"{"schemaVersion":2,"manifests":[]}"#, sink)
    }

    /// `[CHUNK_TIMEOUT=120] chunk SLOT ARGS... > LOG 2>&1`: the chunk tool
    /// in the toy image, writing to WORK/SLOT, everything it says in LOG.
    fn chunk(&self, line: u32, slot: &str, args: &[&str], log: &str, timeout_env: Option<&str>) -> i32 {
        let f = match std::fs::File::create(log) {
            Ok(f) => f,
            Err(e) => {
                let _ = sh::err(&sh::bash_msg(
                    line,
                    &format!("{log}: {}", sh::strerror(e.raw_os_error().unwrap_or(libc::EIO))),
                ));
                return 1;
            }
        };
        if !self.seed(slot, &Sink::Log(&f)) {
            return 2;
        }
        // the assignment before a function call is in its environment, and
        // so in every command's it runs
        let ct = match timeout_env {
            Some(v) => v.to_string(),
            None => sh::var("CHUNK_TIMEOUT"),
        };
        let mut words: Vec<String> = Vec::new();
        if !ct.is_empty() {
            words.push("timeout".into());
            words.push(ct.clone());
        }
        words.extend(["podman", "run", "--rm", "--privileged"].map(String::from));
        words.push("-v".into());
        words.push(format!("{}:{}", self.graphroot, self.mount_target));
        words.push("-v".into());
        words.push(format!("{}:{}", self.work, self.work_target));
        words.push("-v".into());
        words.push(format!("{}:/etc/containers/storage.conf:ro", self.storage_conf));
        words.push(format!("{}:{}", self.toy, self.fv));
        words.extend(
            ["rpm-ostree", "compose", "build-chunked-oci", "--bootc", "--format-version", "1", "--max-layers", "200"]
                .map(String::from),
        );
        words.extend(args.iter().map(|a| a.to_string()));
        words.push("--output".into());
        words.push(format!("oci:{}/{slot}:build", self.work));
        let mut c = Cmd::new(&words[0], 137).args(&words[1..]).stderr(Io::ToStdout);
        if let Some(v) = timeout_env {
            c = c.env("CHUNK_TIMEOUT", v);
        }
        match f.try_clone() {
            Ok(fd) => c.stdout_fd(fd.into()).status(),
            Err(_) => 1,
        }
    }

    /// "Generating commit" means it resolved from storage, which is the
    /// whole question. "Trying to pull" is the silent fallback.
    fn verdict(&self, name: &str, log: &str) -> R<i32> {
        if let Some(b) = read_log(log, 2) {
            if tools::contains(&b, b"Trying to pull") {
                sh::echo(&format!("  {name}: FELL BACK TO REGISTRY PULL"))?;
                return Ok(1);
            }
            if [&b"Generating commit"[..], b"Building package mapping", b"Committing"].iter().any(|p| tools::contains(&b, p)) {
                sh::echo(&format!("  {name}: RESOLVED FROM LOCAL STORAGE"))?;
                return Ok(0);
            }
        }
        sh::echo(&format!("  {name}: inconclusive"))?;
        tail_of(log, 6, "      ", false)?;
        Ok(2)
    }
}

/// `grep -q 'usr/lib/pulsar-selftest-unowned' < <(tar -tf BLOB 2>/dev/null)`:
/// read until the marker, then let tar go (as grep -q closing the pipe does).
fn blob_has_marker(blob: &Path) -> bool {
    let Ok((mut child, mut r)) = Cmd::new("tar", 255).arg("-tf").arg(blob).stderr(Io::Null).spawn_reader() else {
        return false;
    };
    const M: &[u8] = b"usr/lib/pulsar-selftest-unowned";
    let mut buf = vec![0u8; 1 << 16];
    let mut line: Vec<u8> = Vec::new();
    let mut found = false;
    'read: loop {
        let n = match r.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        for &c in &buf[..n] {
            if c == b'\n' {
                if tools::contains(&line, M) {
                    found = true;
                    break 'read;
                }
                line.clear();
            } else {
                line.push(c);
            }
        }
    }
    if !found && tools::contains(&line, M) {
        found = true;
    }
    drop(r);
    let _ = child.wait();
    found
}

pub fn main(args: &[String]) -> R {
    let repo = sh::repo_of(sh::argv0(), 35).to_string_lossy().into_owned();
    let fv = sh::var_or("FEDORA_VERSION", "45");
    // registry-shaped on purpose, and never pushed
    let toy = sh::var_or("TOY", "ghcr.io/arclight-digital/pulsar-selftest");
    let base_image = format!("quay.io/fedora-ostree-desktops/silverblue:{fv}");

    // Not /tmp: it is tmpfs on a Fedora desktop, and these layouts are
    // gigabytes.
    let mut work = sh::var("PULSAR_SELFTEST_DIR");
    if work.is_empty() {
        let mut cache = sh::var("XDG_CACHE_HOME");
        if cache.is_empty() {
            let Some(home) = std::env::var_os("HOME") else {
                sh::err(&sh::bash_msg(42, "HOME: unbound variable"))?;
                return Err(Exit(1));
            };
            cache = format!("{}/.cache", home.to_string_lossy());
        }
        work = format!("{cache}/pulsar-selftest");
    }
    let mut do_build = true;
    let mut quick = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--no-build" => do_build = false,
            "--quick" => quick = true,
            "--work" => {
                match args.get(i + 1).filter(|a| !a.is_empty()) {
                    Some(w) => work = w.clone(),
                    None => return Err(sh::param_unset(50, "2", "--work needs a directory")),
                }
                i += 1;
            }
            "-h" | "--help" => {
                sh::out(HELP)?;
                return Ok(());
            }
            a => {
                sh::eecho(&format!("unknown argument: {a}"))?;
                return Err(Exit(2));
            }
        }
        i += 1;
    }

    for tool in ["podman", "skopeo", "tar", "timeout"] {
        if !sh::command_v(tool) {
            sh::eecho(&format!("missing: {tool}"))?;
            return Err(Exit(2));
        }
    }
    sh::mkdir_p(Path::new(&work)).map_err(|_| Exit(2))?;

    // The store, as podman has it: the tool must see the same absolute
    // path the build wrote to (the storage database records them).
    let info = |f: &str, line: u32| Cmd::new("podman", line).args(["info", "--format", f]).stderr(Io::Null).output().1;
    let graphroot = info("{{.Store.GraphRoot}}", 74);
    let runroot = info("{{.Store.RunRoot}}", 75);
    let driver = info("{{.Store.GraphDriverName}}", 76);
    if graphroot.is_empty() || driver.is_empty() {
        sh::eecho("cannot read podman store info")?;
        return Err(Exit(2));
    }
    let mount_target = target(&graphroot);
    let storage_conf = format!("{work}/storage.conf");
    write_or_say(
        88,
        &storage_conf,
        format!("[storage]\ndriver = \"{driver}\"\ngraphroot = \"{graphroot}\"\nrunroot = \"{runroot}\"\n").as_bytes(),
        &Sink::Term,
    );
    let work_target = target(&work);

    sh::echo(&format!("store:  {graphroot} ({driver}) mounted at {mount_target}"))?;
    sh::echo(&format!("work:   {work} mounted at {work_target}"))?;
    sh::echo("")?;

    let t = Selftest {
        repo,
        fv: fv.clone(),
        toy: toy.clone(),
        work: work.clone(),
        work_target: work_target.clone(),
        graphroot: graphroot.clone(),
        mount_target,
        storage_conf,
    };
    let toy_ref = format!("{toy}:{fv}");

    // The toy: a packaged file modified after install, an unpackaged file,
    // and a generated file in a package-owned directory.
    if do_build {
        let cf = format!(
            "FROM {base_image}\nRUN sed -i 's|^VERSION=.*|VERSION=\"SELFTEST\"|' /usr/lib/os-release \\\n \
             && echo SELFTEST > /usr/lib/pulsar-selftest-unowned \\\n \
             && echo SELFTEST > /usr/share/pixmaps/pulsar-selftest-generated\n"
        );
        write_or_say(106, &format!("{work}/Containerfile.toy"), cf.as_bytes(), &Sink::Term);
        sh::echo("==> building the toy image")?;
        let st = Cmd::new("podman", 113)
            .args(["build", "--pull=newer", "-f", &format!("{work}/Containerfile.toy"), "-t", &toy_ref, &work])
            .status();
        if st != 0 {
            return Err(Exit(2));
        }
        sh::echo("")?;
    }
    if Cmd::new("podman", 117).args(["image", "exists", &toy_ref]).status() != 0 {
        sh::eecho("no toy image; drop --no-build")?;
        return Err(Exit(2));
    }

    let mut failures = 0;

    // Does --from read the image just built? A verdict arrives in seconds.
    sh::echo("==> does --from read local storage?")?;
    let resolve_log = format!("{work}/resolve.log");
    t.chunk(178, "resolve", &["--from", &toy_ref], &resolve_log, Some("120"));
    if t.verdict(&toy_ref, &resolve_log)? != 0 {
        failures += 1;
    }

    // The silent fallback itself: an image that is not in the store is
    // quietly fetched, which is why the build asserts on content after.
    sh::echo("")?;
    sh::echo("==> what happens when the image is NOT in the store?")?;
    let absent_log = format!("{work}/absent.log");
    let absent = format!("{toy}-does-not-exist:{fv}");
    t.chunk(186, "absent", &["--from", &absent], &absent_log, Some("120"));
    if read_log(&absent_log, 1).is_some_and(|b| tools::contains(&b, b"Trying to pull")) {
        sh::echo("  falls back to a registry pull, silently -- as expected, and why")?;
        sh::echo("  build.sh asserts on os-release content after every rechunk")?;
    } else {
        sh::echo("  no registry fallback observed; the build's content assertion may")?;
        sh::echo("  now be guarding a failure mode that no longer exists")?;
        tail_of(&absent_log, 4, "      ", false)?;
    }

    // A graphroot that resolves, through a link, to something other than
    // what the store's database recorded must fail, not fall back.
    sh::echo("")?;
    sh::echo("==> and when the graphroot resolves somewhere else?")?;
    let mismatch_conf = format!("{work}/mismatch.conf");
    write_or_say(
        204,
        &mismatch_conf,
        format!("[storage]\ndriver = \"{driver}\"\ngraphroot = \"/mnt/podman\"\nrunroot = \"{runroot}\"\n").as_bytes(),
        &Sink::Term,
    );
    t.seed("mismatch", &Sink::Term);
    let mismatch_log = format!("{work}/mismatch.log");
    Cmd::new("podman", 207)
        .args(["run", "--rm", "--privileged", "-v", &format!("{graphroot}:/var/mnt/podman")])
        .args(["-v", &format!("{work}:{work_target}")])
        .args(["-v", &format!("{mismatch_conf}:/etc/containers/storage.conf:ro")])
        .arg(&toy_ref)
        .args(["rpm-ostree", "compose", "build-chunked-oci", "--bootc", "--format-version", "1"])
        .args(["--from", &toy_ref, "--output", &format!("oci:{work_target}/mismatch:build")])
        .env("CHUNK_TIMEOUT", "120")
        .stdout(Io::File(PathBuf::from(&mismatch_log)))
        .stderr(Io::ToStdout)
        .status();
    let m = read_log(&mismatch_log, 1);
    if m.as_ref().is_some_and(|b| tools::contains(b, b"configuration mismatch")) {
        sh::echo("  refused with a database configuration mismatch, loudly")?;
    } else if read_log(&mismatch_log, if m.is_some() { 0 } else { 1 }).is_some_and(|b| tools::contains(&b, b"Trying to pull")) {
        sh::echo("  SILENTLY PULLED instead of refusing -- this is the shipped-stale bug")?;
        failures += 1;
    } else {
        sh::echo("  inconclusive")?;
        tail_of(&mismatch_log, 4, "      ", false)?;
    }

    sh::echo("")?;
    if failures > 0 {
        sh::eecho(&format!("reference resolution is not behaving; logs in {work}"))?;
        return Err(Exit(1));
    }
    let winner = toy_ref.clone();
    if quick {
        return Ok(());
    }

    // Resolving locally is an inference until the bytes are read back: the
    // marker can only be in the output if the tool read this build's image.
    sh::echo("")?;
    sh::echo("==> chunking for real with the winning reference")?;
    let proof_log = format!("{work}/proof.log");
    if t.chunk(239, "proof", &["--from", &winner], &proof_log, None) != 0 {
        sh::eecho(&format!("the winning reference failed a full chunk; see {proof_log}"))?;
        tail_of(&proof_log, 20, "", true)?;
        return Err(Exit(1));
    }
    let _ = read_log(&proof_log, 1);

    // $(skopeo inspect oci:WORK/proof:build 2>/dev/null | jq -r '.Layers | length'),
    // the jq done here over what skopeo printed
    let (_, doc) =
        Cmd::new("skopeo", 248).args(["inspect", &format!("oci:{work}/proof:build")]).stderr(Io::Null).output_raw();
    let r = crate::json::run(&doc, "<stdin>", true, false, false, &crate::json::prog::layer_count);
    r.show_err();
    let layers = sh::subst(&r.out);
    sh::echo(&format!("chunked into {} layers", if layers.is_empty() { "?" } else { &layers }))?;

    let sha = format!("{work}/proof/blobs/sha256");
    let mut blobs: Vec<PathBuf> =
        crate::publish::glob(Path::new(&sha), "*").into_iter().map(|n| PathBuf::from(format!("{sha}/{n}"))).collect();
    if blobs.is_empty() {
        blobs.push(PathBuf::from(format!("{sha}/*")));
    }
    let found = blobs.iter().any(|b| blob_has_marker(b));
    if !found {
        sh::eecho("the chunked output does NOT contain this build's marker")?;
        return Err(Exit(1));
    }
    sh::echo("marker present: the chunked output holds the image this script built")?;

    // The same script the build runs before it pushes, so the baseline
    // learned here is the one that gates there.
    sh::echo("")?;
    sh::echo("==> what did the rechunk do to modes and ownership?")?;
    let rc = Cmd::new(format!("{}/scripts/diff-chunk-metadata.sh", t.repo), 268)
        .args([toy_ref.as_str(), &format!("{work}/proof"), "build"])
        .status();
    sh::echo("")?;
    sh::echo(&format!("artifacts kept in {work} (rm -rf to reclaim the space)"))?;
    if rc == 0 {
        Ok(())
    } else {
        Err(Exit(rc))
    }
}
