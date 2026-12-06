//! What every test here shares: a folder of its own with a repo laid out as
//! the originals expect (the program under test linked in at the original's
//! path, so it finds the repo from its own location as they did), a bin/ of
//! stand-ins, and a PATH of those plus links to exactly the harmless tools
//! the programs and stand-ins use. Never /usr/bin or /bin: a stand-in a test
//! removes is "command not found", not the host's program. Every run has
//! core dumps off and a clean environment.

#![allow(dead_code)]

use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

/// The tools the programs run that touch nothing outside the test's folder.
const TOOLS: &[&str] = &[
    "bash", "sh", "cat", "cp", "mv", "rm", "mkdir", "ln", "chmod", "find", "grep", "sed", "sort", "head", "tail", "tr",
    "cut", "wc", "mktemp", "sha256sum", "base64", "basenc", "tar", "gzip", "ls", "env", "printf", "dirname", "basename",
    "touch", "od", "seq", "python3", "awk", "gawk", "sleep",
];

pub struct T {
    pub dir: PathBuf,
    pub bin: PathBuf,
    pub repo: PathBuf,
    pub log: PathBuf,
    pub env: Vec<(String, String)>,
    pub name: String,
    pub calls: std::cell::Cell<u32>,
}

fn find_tool(t: &str) -> Option<PathBuf> {
    for d in ["/usr/bin", "/bin", "/usr/sbin"] {
        let p = Path::new(d).join(t);
        if p.exists() {
            return Some(p);
        }
    }
    None
}

impl T {
    pub fn new(name: &str) -> T {
        let base = std::env::temp_dir().join(format!("pulsar-iso-test.{}.{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let bin = base.join("bin");
        let tools = base.join("tools");
        let repo = base.join("repo");
        for d in [&bin, &tools, &repo.join("scripts"), &base.join("tmp")] {
            std::fs::create_dir_all(d).unwrap();
        }
        for t in TOOLS {
            if let Some(p) = find_tool(t) {
                std::os::unix::fs::symlink(p, tools.join(t)).unwrap();
            }
        }
        let log = base.join("log");
        std::fs::write(&log, b"").unwrap();
        let env = vec![
            ("PATH".into(), format!("{}:{}", bin.display(), tools.display())),
            ("HOME".into(), base.display().to_string()),
            ("TMPDIR".into(), base.join("tmp").display().to_string()),
            ("LANG".into(), "C.UTF-8".into()),
            ("LOG".into(), log.display().to_string()),
            ("T".into(), base.display().to_string()),
        ];
        T { dir: base, bin, repo, log, env, name: name.to_string(), calls: std::cell::Cell::new(0) }
    }

    /// Link the binary in at the original's path in the repo.
    pub fn program(&self, exe: &str, at: &str) -> PathBuf {
        let p = self.repo.join(at);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        let _ = std::fs::remove_file(&p);
        // DRIVER: the kept old build in place of this one
        let exe = match std::env::var("ISO_OLD_BINS") {
            Ok(d) => format!("{d}/{}", Path::new(exe).file_name().unwrap().to_str().unwrap()),
            Err(_) => exe.to_string(),
        };
        std::os::unix::fs::symlink(exe, &p).unwrap();
        p
    }

    /// A stand-in: logs its name and arguments, one `[arg]` each, then runs
    /// `body` (bash).
    pub fn standin(&self, name: &str, body: &str) {
        let p = self.bin.join(name);
        let script = format!(
            "#!/bin/bash\n{{ printf '%s' '{name}'; printf ' [%s]' \"$@\"; echo; }} >> \"$LOG\"\n[ -z \"${{ISO_DRIVER_ENV:-}}\" ] || {{ echo '== {name}'; /usr/bin/env | /usr/bin/sort; }} >> \"$LOG.env\"\n{body}\n"
        );
        std::fs::write(&p, script).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    pub fn file(&self, rel: &str, content: &[u8]) -> PathBuf {
        let p = self.dir.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, content).unwrap();
        p
    }

    pub fn set(&mut self, k: &str, v: &str) {
        self.env.retain(|(a, _)| a != k);
        self.env.push((k.into(), v.into()));
    }

    pub fn run(&self, prog: &Path, args: &[&str]) -> Output {
        self.run_with(prog, args, &[])
    }

    pub fn run_with(&self, prog: &Path, args: &[&str], extra: &[(&str, &str)]) -> Output {
        self.run_ignoring(prog, args, extra, &[])
    }

    /// The program started with `ignored` signals ignored, as nohup, a
    /// script's `&` or a service would start it.
    pub fn run_ignoring(&self, prog: &Path, args: &[&str], extra: &[(&str, &str)], ignored: &[i32]) -> Output {
        let ignored = ignored.to_vec();
        let mut c = Command::new(prog);
        c.args(args).env_clear().current_dir(&self.dir).stdin(Stdio::null());
        for (k, v) in &self.env {
            c.env(k, v);
        }
        for (k, v) in extra {
            c.env(k, v);
        }
        if std::env::var_os("ISO_DRIVER_DIR").is_some() {
            c.env("ISO_DRIVER_ENV", "1");
        }
        unsafe {
            c.pre_exec(move || {
                let r = libc_rlimit_core_zero();
                if r != 0 {
                    return Err(std::io::Error::last_os_error());
                }
                for &s in &ignored {
                    libc::signal(s, libc::SIG_IGN);
                }
                Ok(())
            });
        }
        // Again while the program is "text file busy": a case that writes
        // the program it runs (a copy, a stand-in) can have its file held
        // open for writing for an instant by another case's fork, which
        // inherited the descriptor; exec(2) refuses it with ETXTBSY until
        // that child has exec'd too (2026-12-03, in an image build).
        for _ in 0..200 {
            match c.output() {
                Err(e) if e.raw_os_error() == Some(libc::ETXTBSY) => std::thread::sleep(std::time::Duration::from_millis(10)),
                r => {
                    let o = r.unwrap();
                    self.record(prog, args, extra, &o);
                    return o;
                }
            }
        }
        c.output().unwrap()
    }

    /// DRIVER: what a run did, for the old-against-new comparison.
    fn record(&self, prog: &Path, args: &[&str], extra: &[(&str, &str)], o: &Output) {
        let Ok(dir) = std::env::var("ISO_DRIVER_DIR") else { return };
        let n = self.calls.get();
        self.calls.set(n + 1);
        let tree = Command::new("/bin/sh")
            .arg("-c")
            .arg("find . -path ./tools -prune -o -path ./bin -prune -o \\( -type f -o -type l \\) -print | LC_ALL=C sort | while read -r f; do if [ -f \"$f\" ]; then sha256sum \"$f\"; else echo \"link $f\"; fi; done")
            .current_dir(&self.dir)
            .output()
            .unwrap();
        let base = self.dir.display().to_string();
        let text = format!(
            "args: {args:?}\nenv: {extra:?}\nstatus: {}\n--- stdout\n{}--- stderr\n{}--- log\n{}--- tree\n{}",
            code(o),
            out(o),
            err(o),
            self.log(),
            String::from_utf8_lossy(&tree.stdout)
        )
        .replace(&base, "$T");
        std::fs::create_dir_all(&dir).unwrap();
        // a name a test uses for several folders in turn: one record each
        let mut stem = format!("{dir}/{}.{}.{n}", prog.file_name().unwrap().to_str().unwrap(), self.name);
        while Path::new(&stem).exists() {
            stem.push('+');
        }
        std::fs::write(&stem, text).unwrap();
        if let Ok(e) = std::fs::read(self.dir.join("log.env")) {
            std::fs::write(format!("{stem}.env"), String::from_utf8_lossy(&e).replace(&base, "$T")).unwrap();
        }
    }

    /// A harmless tool taken off PATH: the programs get bash's "command not
    /// found" for it, as the originals did.
    pub fn without(&self, tool: &str) {
        std::fs::remove_file(self.dir.join("tools").join(tool)).unwrap();
    }

    /// The ignored-signal masks stand-ins logged with SIGIGN, in order.
    pub fn sig_ign(&self) -> Vec<u64> {
        self.log_lines()
            .iter()
            .filter_map(|l| l.strip_prefix("SigIgn:"))
            .map(|m| u64::from_str_radix(m.trim(), 16).unwrap())
            .collect()
    }

    pub fn log(&self) -> String {
        String::from_utf8_lossy(&std::fs::read(&self.log).unwrap()).into_owned()
    }

    pub fn log_lines(&self) -> Vec<String> {
        self.log().lines().map(String::from).collect()
    }
}

impl Drop for T {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// setrlimit(RLIMIT_CORE, 0) without a libc dependency in the tests
fn libc_rlimit_core_zero() -> i32 {
    #[repr(C)]
    struct Rlimit {
        cur: u64,
        max: u64,
    }
    extern "C" {
        fn setrlimit(resource: i32, rlim: *const Rlimit) -> i32;
    }
    const RLIMIT_CORE: i32 = 4;
    let r = Rlimit { cur: 0, max: 0 };
    unsafe { setrlimit(RLIMIT_CORE, &r) }
}

/// A stand-in body line that logs the signals it started with ignored.
pub const SIGIGN: &str = r#"grep '^SigIgn' /proc/self/status >> "$LOG""#;

/// HUP, INT and PIPE in a SigIgn mask.
pub const HUP_INT_PIPE: u64 = (1 << (libc::SIGHUP - 1)) | (1 << (libc::SIGINT - 1)) | (1 << (libc::SIGPIPE - 1));

pub fn out(o: &Output) -> String {
    String::from_utf8_lossy(&o.stdout).into_owned()
}

pub fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

pub fn code(o: &Output) -> i32 {
    use std::os::unix::process::ExitStatusExt;
    o.status.code().unwrap_or_else(|| 128 + o.status.signal().unwrap_or(0))
}

pub fn both(o: &Output) -> String {
    format!("{}{}", out(o), err(o))
}

/// A jq stand-in for the toolchain image, which has no jq: the queries the
/// programs ask, answered by Python, and anything else exit 64. The tests
/// read the JSON it writes; they don't compare jq's formatting.
pub const JQ: &str = r#"#!/usr/bin/python3
import json, sys
a = sys.argv[1:]
named, raw, null_in, slurp, compact, rawin, files = {}, False, False, False, False, False, []
i = 0
prog = None
while i < len(a):
    x = a[i]
    if x == "-r": raw = True
    elif x == "-n": null_in = True
    elif x == "-s": slurp = True
    elif x == "-c": compact = True
    elif x == "-R": rawin = True
    elif x == "--arg": named[a[i+1]] = a[i+2]; i += 2
    elif x == "--argjson": named[a[i+1]] = json.loads(a[i+2]); i += 2
    elif x == "--rawfile": named[a[i+1]] = open(a[i+2]).read(); i += 2
    elif prog is None: prog = x
    else: files.append(x)
    i += 1
def emit(v):
    if raw and isinstance(v, str): print(v)
    else: print(json.dumps(v, separators=(",", ":")) if compact else json.dumps(v, indent=2))
text = "" if null_in else (open(files[0]).read() if files else sys.stdin.read())
if rawin:
    for l in text.splitlines(): emit(l)
    sys.exit(0)
def values(s):
    d, i, out = json.JSONDecoder(), 0, []
    while True:
        while i < len(s) and s[i].isspace(): i += 1
        if i >= len(s): return out
        v, i = d.raw_decode(s, i); out.append(v)
try:
    vals = [] if null_in else values(text)
    doc = vals[0] if vals else None
except ValueError:
    print("jq: error: cannot parse", file=sys.stderr); sys.exit(2)
p = prog.strip()
try:
    if slurp: emit(vals)
    elif p == ".Digest": emit(doc.get("Digest"))
    elif p.startswith(".Labels["):
        v = (doc.get("Labels") or {}).get("org.opencontainers.image.version")
        if v not in (None, False): emit(v)
    elif p == ".signature // empty":
        v = doc.get("signature") if isinstance(doc, dict) else None
        if v not in (None, False): emit(v)
    elif p.startswith("{variant:"):
        emit({k: named[k] for k in ["variant","version","image","digest","tracks","built","iso_sha256","installer"]})
    elif p.startswith("{apiVersion:"):
        emit({"apiVersion": "0.0.1", "kind": "hashedrekord", "spec": {"signature": {"content": named["sig"], "publicKey": {"content": named["pub"]}}, "data": {"hash": {"algorithm": "sha256", "value": named["h"]}}}})
    elif p == "to_entries[0].value": emit(list(doc.values())[0])
    elif p == ".verification.inclusionProof.hashes[]":
        for h in doc["verification"]["inclusionProof"]["hashes"]: emit(h)
    elif p == ".logID": emit(doc["logID"])
    elif p == ".verification.inclusionProof.rootHash": emit(doc["verification"]["inclusionProof"]["rootHash"])
    elif p == ".": emit(doc)
    elif p.startswith("{\n    mediaType:"):
        e = named["e"]; pr = e["verification"]["inclusionProof"]
        emit({"mediaType": "application/vnd.dev.sigstore.bundle.v0.3+json",
              "verificationMaterial": {"publicKey": {"hint": ""}, "tlogEntries": [{
                  "logIndex": str(e["logIndex"]), "logId": {"keyId": named["logid"]},
                  "kindVersion": {"kind": "hashedrekord", "version": "0.0.1"},
                  "integratedTime": str(e["integratedTime"]),
                  "inclusionPromise": {"signedEntryTimestamp": e["verification"]["signedEntryTimestamp"]},
                  "inclusionProof": {"logIndex": str(pr["logIndex"]), "rootHash": named["root"], "treeSize": str(pr["treeSize"]),
                                     "hashes": named["hashes"], "checkpoint": {"envelope": pr["checkpoint"]}},
                  "canonicalizedBody": e["body"]}]},
              "messageSignature": {"messageDigest": {"algorithm": "SHA2_256", "digest": named["dig"]}, "signature": named["sig"]}})
    else:
        print("jq stand-in: unknown program " + repr(p), file=sys.stderr); sys.exit(64)
except (KeyError, TypeError, AttributeError, IndexError) as ex:
    print("jq: error: " + repr(ex), file=sys.stderr); sys.exit(5)
"#;
