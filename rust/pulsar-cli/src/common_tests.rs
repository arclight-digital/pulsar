//! The shared helpers' tests: every helper cli/lib/common.sh, git.sh and
//! safe_fs.py define, as the front has it (common.rs, and pulsar-core's sh,
//! git and safe_fs), each run as a program would run it: this test binary
//! started again as `child`, which calls the one helper and exits with its
//! status (src/common_tests.rs's dispatch).
//!
//! Two kinds of case:
//!
//! - The crate's own, always: each helper against what the original gives,
//!   written down here (tests/pulsar.bats's rm_tree case among them).
//! - The comparison, when PULSAR_ORIGINAL_LIB names a cli/lib (gone from
//!   the tree since the bash CLI was deleted: one checked out from before,
//!   ceb65688's; elsewhere they say "skipped" and pass): the same
//!   call made of the original too (bash sourcing common.sh and git.sh as
//!   cli/pulsar does, under set -euo pipefail; safe_fs.py through common.sh's
//!   safe_fs, python3 -I), with the same arguments, stdin, environment,
//!   working folder and fixture, and stdout, stderr, the exit status and the
//!   files left compared byte for byte.
//!
//! The PATH, for everything these tests start, is a folder of stand-ins
//! and a folder of links to exactly the tools the helpers and the
//! originals run, never /usr/bin or /bin. It is set on each command, not
//! on this process: the binary's other test modules (src/git.rs's cases)
//! set the process's PATH to stand-ins of their own, and a child started
//! while they did ran with theirs. `id` is a stand-in that
//! answers FAKE_UID when it is set; jq and git are stand-ins only where
//! there is no jq or git to link (the toolchain image), and the comparisons
//! that need the real one skip without it. Nothing runs with core dumps on.

use super::*;
use pulsar_core::TempDir;
use std::ffi::OsString;
use std::fs;
use std::io::Read;
use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

const TOOLS: &[&str] = &[
    "bash", "sh", "python3", "awk", "realpath", "head", "rm", "getent", "cut", "jq", "git", "timeout", "cat",
    "printf", "id", "false", "true", "dirname", "basename",
];

/// The original's side: common.sh and git.sh read as cli/pulsar reads them;
/// a helper's output taken as `$(...)` takes it (mode subst) or as it is.
const ORIGINAL: &str = r#"set -euo pipefail
PULSAR_LIB=$1; mode=$2; shift 2
. "$PULSAR_LIB/common.sh"
. "$PULSAR_LIB/git.sh"
ugit_dirs_show() { local UGIT_DIR UGIT_COMMON; ugit_dirs "$1" || return 1; printf '%s\t%s\n' "$UGIT_DIR" "$UGIT_COMMON"; }
show_var() { printf '%s\n' "${!1}"; }
if [ "$mode" = subst ]; then out=$("$@"); printf '%s' "$out"; else "$@"; fi
"#;

/// jq where there is none: the two programs common.sh runs, `-e .` and
/// mf's `-r --arg k K '.[$k] // empty' FILE`.
const JQ: &str = r#"import json, sys
a = sys.argv[1:]
def values(s):
    d, i, out = json.JSONDecoder(), 0, []
    while True:
        while i < len(s) and s[i] in " \t\r\n":
            i += 1
        if i >= len(s):
            return out
        v, i = d.raw_decode(s, i)
        out.append(v)
try:
    if a == ["-e", "."]:
        vs = values(sys.stdin.read())
        sys.exit(0 if vs and vs[-1] not in (None, False) else 1)
    if len(a) == 6 and a[:3] == ["-r", "--arg", "k"] and a[4] == ".[$k] // empty":
        with open(a[5]) as f:
            for doc in values(f.read()):
                v = doc.get(a[3]) if isinstance(doc, dict) else None
                if v is None or v is False:
                    continue
                print(v if isinstance(v, str) else json.dumps(v))
        sys.exit(0)
except (ValueError, OSError):
    sys.exit(2)
sys.exit(3)
"#;

struct Env {
    tools: PathBuf,
    /// the stand-ins, then the tools: every child's PATH
    path: String,
    /// which of jq and git are the real ones
    real: Vec<&'static str>,
}

/// The stand-ins and tools, made once for every test here (and the folders
/// removed when the process exits).
fn env() -> &'static Env {
    static E: OnceLock<Env> = OnceLock::new();
    E.get_or_init(|| {
        let base = std::env::temp_dir().join(format!("pulsar-cli-common-path.{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let (stub, tools) = (base.join("stub"), base.join("tools"));
        fs::create_dir_all(&stub).unwrap();
        fs::create_dir_all(&tools).unwrap();
        let mut real = Vec::new();
        for t in TOOLS {
            if let Some(p) = ["/usr/bin", "/bin"].iter().map(|d| Path::new(d).join(t)).find(|p| p.exists()) {
                symlink(p, tools.join(t)).unwrap();
                if matches!(*t, "jq" | "git") {
                    real.push(*t);
                }
            }
        }
        let exe = |name: &str, body: String| {
            fs::write(stub.join(name), body).unwrap();
            fs::set_permissions(stub.join(name), fs::Permissions::from_mode(0o755)).unwrap();
        };
        exe(
            "id",
            format!(
                "#!{sh}\nif [ -n \"${{FAKE_UID:-}}\" ] && [ \"$1\" = -u ]; then echo \"$FAKE_UID\"; exit 0; fi\nexec {id} \"$@\"\n",
                sh = tools.join("sh").display(),
                id = tools.join("id").display()
            ),
        );
        if !real.contains(&"jq") {
            exe("jq", format!("#!{}\n{JQ}", tools.join("python3").display()));
        }
        let path = format!("{}:{}", stub.display(), tools.display());
        let none = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
        unsafe { libc::setrlimit(libc::RLIMIT_CORE, &none) };
        extern "C" fn gone() {
            let _ = fs::remove_dir_all(std::env::temp_dir().join(format!("pulsar-cli-common-path.{}", std::process::id())));
        }
        unsafe { libc::atexit(gone) };
        Env { tools, path, real }
    })
}

/// cli/lib, when the comparison runs
fn original() -> Option<PathBuf> {
    env();
    let p = std::env::var_os("PULSAR_ORIGINAL_LIB")?;
    let p = PathBuf::from(p);
    assert!(p.join("common.sh").is_file(), "PULSAR_ORIGINAL_LIB={} has no common.sh", p.display());
    Some(p)
}

fn skip(what: &str) {
    eprintln!("skipped ({what}): set PULSAR_ORIGINAL_LIB to cli/lib to compare with the original");
}

#[derive(Debug, PartialEq, Clone)]
struct Out {
    status: i32,
    out: Vec<u8>,
    err: String,
}

impl Out {
    fn out(&self) -> String {
        String::from_utf8_lossy(&self.out).into_owned()
    }
}

/// One call: its mode ("subst" or "raw"), the helper and its arguments,
/// what's on stdin, the environment set and unset, the working folder.
#[derive(Clone, Default)]
struct Call {
    mode: &'static str,
    name: String,
    args: Vec<String>,
    stdin: Vec<u8>,
    set: Vec<(String, String)>,
    unset: Vec<String>,
    cwd: Option<PathBuf>,
}

fn call(mode: &'static str, name: &str, args: &[&str]) -> Call {
    Call { mode, name: name.into(), args: args.iter().map(|a| a.to_string()).collect(), ..Default::default() }
}

impl Call {
    fn env(mut self, k: &str, v: &str) -> Call {
        self.set.push((k.into(), v.into()));
        self
    }
    fn unset(mut self, k: &str) -> Call {
        self.unset.push(k.into());
        self
    }
    fn stdin(mut self, b: &[u8]) -> Call {
        self.stdin = b.to_vec();
        self
    }
    fn cwd(mut self, d: &Path) -> Call {
        self.cwd = Some(d.to_path_buf());
        self
    }

    fn run(&self, mut c: Command, port: bool) -> Out {
        for (k, v) in &self.set {
            c.env(k, v);
        }
        for k in &self.unset {
            c.env_remove(k);
        }
        if let Some(d) = &self.cwd {
            c.current_dir(d);
        }
        c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut ch = c.spawn().unwrap();
        let mut si = ch.stdin.take().unwrap();
        let data = self.stdin.clone();
        let w = std::thread::spawn(move || {
            let _ = std::io::Write::write_all(&mut si, &data);
        });
        let o = ch.wait_with_output().unwrap();
        let _ = w.join();
        let mut out = o.stdout;
        if port {
            // libtest's own first lines, before the child's call ran
            let head = b"running 1 test\n";
            let at = out.windows(head.len()).position(|w| w == head).unwrap_or_else(|| {
                panic!("child: no libtest header in {:?} / {}", String::from_utf8_lossy(&out), String::from_utf8_lossy(&o.stderr))
            });
            out.drain(..at + head.len());
        }
        Out { status: crate::run::code(o.status), out, err: String::from_utf8_lossy(&o.stderr).into_owned() }
    }

    /// the port: this binary again, as `child`
    fn port(&self) -> Out {
        env();
        let mut c = Command::new(std::env::current_exe().unwrap());
        c.env("PATH", &env().path);
        c.args(["common::tests::child", "--exact", "--nocapture", "--test-threads=1", "-q"]);
        c.env("PULSAR_TEST_CALL", &self.name).env("PULSAR_TEST_MODE", self.mode);
        c.env("PULSAR_TEST_NARGS", self.args.len().to_string());
        for (i, a) in self.args.iter().enumerate() {
            c.env(format!("PULSAR_TEST_ARG{i}"), a);
        }
        self.run(c, true)
    }

    /// the original: bash with common.sh and git.sh (bash by its path, so a
    /// call can give the helper a PATH of its own)
    fn original(&self, lib: &Path) -> Out {
        let mut c = Command::new(env().tools.join("bash"));
        c.env("PATH", &env().path);
        c.args(["-c", ORIGINAL, "_"]).arg(lib).arg(self.mode).arg(&self.name).args(&self.args);
        self.run(c, false)
    }

    /// both, the same; what they gave
    fn same(&self, lib: &Path) -> Out {
        let (o, p) = (self.original(lib), self.port());
        assert_eq!(p, o, "{} {:?}: port (left) and original (right) differ", self.name, self.args);
        p
    }
}

/// The child: the helper a parent named, called once, with its exit status.
#[test]
fn child() {
    let Some(name) = std::env::var_os("PULSAR_TEST_CALL") else { return };
    let name = name.to_string_lossy().into_owned();
    let subst = env_str("PULSAR_TEST_MODE") == "subst";
    let n: usize = env_str("PULSAR_TEST_NARGS").parse().unwrap_or(0);
    let a: Vec<String> = (0..n).map(|i| env_str(&format!("PULSAR_TEST_ARG{i}"))).collect();
    let a0 = a.first().cloned().unwrap_or_default();
    let mut st = 0;
    let text: Option<String> = match name.as_str() {
        "sq" => Some(sq(&a0)),
        "tq" => Some(tq(&a0)),
        "human_age" => Some(human_age(a0.parse().expect("human_age takes a number here"))),
        "human_bytes" => Some(human_bytes(&a0)),
        "human_tokens" => {
            let mut b = Vec::new();
            std::io::stdin().read_to_end(&mut b).unwrap();
            Some(human_tokens(&b))
        }
        "mf" => Some(mf(&a0)),
        "json_or_null" => Some(json_or_null(Command::new(&a0).args(&a[1..]))),
        "show_var" => Some(match a0.as_str() {
            "VERSION" => version(),
            "MANIFEST" => manifest(),
            "SBOM_TOOL" => sbom_tool(),
            "HOME" => {
                home_fallback();
                home()
            }
            v => panic!("show_var {v}?"),
        }),
        "worktree_dirs" | "worktree_main" | "ugit_dirs_show" => {
            let f = match name.as_str() {
                "worktree_dirs" => pulsar_core::git::worktree_dirs,
                "worktree_main" => pulsar_core::git::worktree_main,
                _ => pulsar_core::git::ugit_dirs,
            };
            match f(&a0) {
                Some((x, y)) => Some(format!("{}\t{}", x.to_string_lossy(), y.to_string_lossy())),
                None => {
                    st = 1;
                    Some(String::new())
                }
            }
        }
        "undo_top" => {
            let (s, o) = pulsar_core::git::undo_top(&a0);
            st = s;
            Some(o.to_string_lossy().into_owned())
        }
        "have" => {
            st = if have(&a0) { 0 } else { 1 };
            None
        }
        "need" => {
            need(&a0);
            None
        }
        "need_root" => {
            need_root(&a0);
            None
        }
        "need_user" => {
            need_user(&a0);
            None
        }
        "die" => die(&a.join(" ")),
        "no_json" => {
            no_json(!matches!(env_str("JSON").as_str(), "" | "0"), &a0);
            None
        }
        "no_args" => {
            no_args(&a0, &a[1..]);
            None
        }
        "rm_tree" => {
            st = if rm_tree(&a0, a.get(1).map_or("", |s| s)) { 0 } else { 1 };
            None
        }
        "rm_tmp" => {
            st = if rm_tmp(&a0) { 0 } else { 1 };
            None
        }
        "file_text" => {
            let (s, o) = file_text(&a0, a.get(1).map_or("", |s| s));
            out_bytes(&o);
            st = s;
            None
        }
        "safe_fs" => {
            st = safe_fs(&a.iter().map(OsString::from).collect::<Vec<_>>());
            None
        }
        "ugit" => {
            st = match pulsar_core::git::ugit(&a0, &a[1..]) {
                Ok(mut c) => crate::run::status(&mut c),
                Err(c) => c,
            };
            None
        }
        other => panic!("child: no helper {other}"),
    };
    if let Some(t) = text {
        assert!(subst, "{name} runs in subst mode");
        out(&t);
    }
    exit(st)
}

fn fixture(name: &str) -> (TempDir, PathBuf) {
    env();
    let t = TempDir::new(name).unwrap();
    let p = fs::canonicalize(t.path()).unwrap();
    (t, p)
}

fn s(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// A script, run by the linked sh (`#!sh` is written as that link's path).
fn exe(p: &Path, body: &str) {
    let body = body.replacen("#!/bin/sh", &format!("#!{}", env().tools.join("sh").display()), 1);
    fs::write(p, body).unwrap();
    fs::set_permissions(p, fs::Permissions::from_mode(0o755)).unwrap();
}

/// Every file under a folder, with its type, mode and contents (links as
/// their targets, the folder's own path in them as <root>), relative to
/// it: what a comparison of two runs, each in a folder of its own,
/// compares.
fn tree(root: &Path) -> Vec<String> {
    fn walk(root: &Path, d: &Path, v: &mut Vec<String>) {
        let mut es: Vec<_> = fs::read_dir(d).map(|r| r.flatten().map(|e| e.path()).collect()).unwrap_or_default();
        es.sort();
        for p in es {
            let rel = p.strip_prefix(root).unwrap().to_string_lossy().into_owned();
            let m = fs::symlink_metadata(&p).unwrap();
            if m.file_type().is_symlink() {
                let to = fs::read_link(&p).unwrap().to_string_lossy().replace(&*root.to_string_lossy(), "<root>");
                v.push(format!("{rel} -> {to}"));
            } else if m.is_dir() {
                v.push(format!("{rel}/ {:o}", m.mode() & 0o7777));
                walk(root, &p, v);
            } else if m.file_type().is_file() {
                v.push(format!("{rel} {:o} {:?}", m.mode() & 0o7777, String::from_utf8_lossy(&fs::read(&p).unwrap())));
            } else {
                v.push(format!("{rel} special"));
            }
        }
    }
    let mut v = Vec::new();
    walk(root, root, &mut v);
    v
}

fn mkfifo(p: &Path) {
    let c = std::ffi::CString::new(p.as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o600) }, 0);
}

// ---------------------------------------------------------------------------
// The crate's own: each helper against the original's answers, written down.
// ---------------------------------------------------------------------------

/// A PATH of: an executable, a plain file, a folder and a link, for have.
fn have_path(t: &Path) -> String {
    let p = t.join("p");
    fs::create_dir_all(p.join("dir")).unwrap();
    exe(&p.join("exe"), "#!/bin/sh\n");
    fs::write(p.join("plain"), "x\n").unwrap();
    symlink(p.join("exe"), p.join("lnk")).unwrap();
    s(&p)
}

#[test]
fn have_answers_as_bash_command_v_does() {
    let (_t, t) = fixture("have");
    let path = have_path(&t);
    let p = |x: &str| format!("{path}/{x}");
    let cases: Vec<(String, i32)> = vec![
        ("printf".into(), 0),
        ("cd".into(), 0),
        ("if".into(), 0),
        ("[[".into(), 0),
        ("exe".into(), 0),
        ("plain".into(), 0),
        ("dir".into(), 1),
        ("lnk".into(), 0),
        ("missing".into(), 1),
        ("".into(), 1),
        (p("exe"), 0),
        (p("plain"), 1),
        (p("dir"), 1),
        (p("nope"), 1),
        ("./x".into(), 1),
    ];
    for (n, want) in cases {
        let r = call("raw", "have", &[&n]).env("PATH", &path).port();
        assert_eq!((r.status, r.out(), r.err.as_str()), (want, String::new(), ""), "have {n:?}");
    }
    // an empty PATH, or an empty entry in one, is the working folder
    for path in ["", &format!(":{}", s(&t.join("none")))] {
        let r = call("raw", "have", &["plain"]).env("PATH", path).cwd(&t.join("p")).port();
        assert_eq!(r.status, 0, "PATH={path:?}");
    }
}

#[test]
fn need_root_need_user_need_die_no_json_no_args_say_what_the_original_says() {
    let r = call("raw", "need_root", &["update"]).env("FAKE_UID", "1000").port();
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: 'update' needs root. Run: sudo pulsar update\n"));
    let r = call("raw", "need_root", &["update"]).env("FAKE_UID", "0").port();
    assert_eq!((r.status, r.err.as_str()), (0, ""));
    let r = call("raw", "need_user", &["setup"]).env("FAKE_UID", "0").port();
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: 'setup' configures your session, so run it without sudo\n"));
    let r = call("raw", "need_user", &["setup"]).env("FAKE_UID", "1000").port();
    assert_eq!((r.status, r.err.as_str()), (0, ""));
    let r = call("raw", "need", &["no-such-tool"]).port();
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: required tool not found: no-such-tool\n"));
    assert_eq!(call("raw", "need", &["cat"]).port().status, 0);
    let r = call("raw", "die", &["it's", "two words"]).port();
    assert_eq!((r.status, r.out(), r.err.as_str()), (1, String::new(), "pulsar: it's two words\n"));
    let r = call("raw", "no_json", &["update"]).env("JSON", "1").port();
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: 'update' has no --json output\n"));
    assert_eq!(call("raw", "no_json", &["update"]).env("JSON", "0").port().status, 0);
    let r = call("raw", "no_args", &["doctor", "tomorrow", "now"]).port();
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: 'doctor' takes no arguments (got: tomorrow now)\n"));
    assert_eq!(call("raw", "no_args", &["doctor"]).port().status, 0);
}

/// tests/pulsar.bats's rm_tree case, its assertions as the bats file has
/// them, on a fixture of its own; what each call gave, and the files left.
fn rm_tree_case(run: &dyn Fn(Call) -> Out) -> (Vec<Out>, Vec<String>) {
    let (_t, t) = fixture("rm-tree");
    let (rt, out) = (t.join("rt"), t.join("outside"));
    fs::create_dir_all(rt.join("a/b")).unwrap();
    fs::create_dir_all(out.join("keep")).unwrap();
    fs::write(rt.join("a/b/f"), "x\n").unwrap();
    fs::write(out.join("keep/f"), "y\n").unwrap();
    symlink(&out, rt.join("via")).unwrap();
    symlink(&out, rt.join("link")).unwrap();
    let h = s(&t.join("h"));
    let outs = std::cell::RefCell::new(Vec::new());
    let st = |p: &str, inside: &str| {
        let o = run(call("raw", "rm_tree", &[p, inside]).env("HOME", &h));
        outs.borrow_mut().push(Out { err: o.err.replace(&*s(&t), "<root>"), ..o.clone() });
        o.status
    };
    let r = s(&rt);
    assert_eq!(st(&format!("{r}/a"), &r), 0);
    assert!(!rt.join("a").exists());
    assert_eq!(st(&r, &r), 1, "took the folder itself");
    assert_eq!(st(&format!("{r}/via/keep"), &r), 1, "followed a link above");
    assert!(out.join("keep/f").is_file());
    assert_eq!(st(&format!("{r}/../outside"), &r), 1, "took .. out");
    assert_eq!(st("", &r), 1, "took an empty path");
    assert_eq!(st(&format!("{r}/x"), ""), 1, "took no folder");
    assert_eq!(st(&format!("{r}/link"), &r), 0);
    assert!(!rt.join("link").is_symlink() && out.join("keep/f").is_file());
    fs::create_dir_all(t.join("h")).unwrap();
    assert_eq!(st(&h, &s(&t)), 1, "took home");
    assert!(t.join("h").is_dir());
    // and past the bats case: a path given with a trailing slash, a
    // relative one, one through .. that lands inside
    fs::create_dir_all(rt.join("c/d")).unwrap();
    st(&format!("{r}/c/d/"), &r);
    st(&format!("{r}/c/../c"), &r);
    st(&format!("{r}/.."), &r);
    st(&format!("{r}/."), &r);
    st(&format!("{r}/missing/x"), &r);
    st(&format!("{r}/x"), &format!("{r}/nope"));
    let outs = outs.into_inner();
    (outs, tree(&t))
}

#[test]
fn rm_tree_deletes_only_strictly_inside_the_folder_its_given_never_it_slash_home_or_where_a_link_above_leads_a_link_itself_goes_as_a_link() {
    let port = rm_tree_case(&|c| c.port());
    match original() {
        Some(lib) => assert_eq!(port, rm_tree_case(&|c| c.original(&lib)), "rm_tree: port (left) and original (right) differ"),
        None => skip("rm_tree"),
    }
}

#[test]
fn rm_tmp_deletes_only_inside_tmpdir() {
    let (_t, t) = fixture("rm-tmp");
    fs::create_dir_all(t.join("tmp/x.1/sub")).unwrap();
    fs::create_dir_all(t.join("other/y")).unwrap();
    let tmp = s(&t.join("tmp"));
    assert_eq!(call("raw", "rm_tmp", &[&s(&t.join("tmp/x.1"))]).env("TMPDIR", &tmp).port().status, 0);
    assert!(!t.join("tmp/x.1").exists());
    assert_eq!(call("raw", "rm_tmp", &[&tmp]).env("TMPDIR", &tmp).port().status, 1);
    assert_eq!(call("raw", "rm_tmp", &[&s(&t.join("other/y"))]).env("TMPDIR", &tmp).port().status, 1);
    assert!(t.join("other/y").is_dir() && t.join("tmp").is_dir());
    // no TMPDIR: /tmp, which a path elsewhere is not in
    assert_eq!(call("raw", "rm_tmp", &["/nonexistent/x"]).unset("TMPDIR").env("HOME", "/nonexistent").port().status, 1);
    assert!(t.join("other/y").is_dir());
}

#[test]
fn sizes_ages_and_quotes_read_as_the_original_prints_them() {
    let v = |name: &str, a: &str| call("subst", name, &[a]).port().out();
    for (b, want) in [("", "0 B"), ("999", "999 B"), ("1000", "1.0 KB"), ("1536", "1.5 KB"), ("43459411968", "43 GB"), ("12345678", "12 MB")] {
        assert_eq!(v("human_bytes", b), want, "human_bytes {b:?}");
    }
    for (n, want) in [("950", "950"), ("12000", "12k"), ("273400", "273k"), ("999499", "999k"), ("25100000", "25.1M"), ("abc", "0")] {
        let r = call("subst", "human_tokens", &[]).stdin(format!("{n}\n").as_bytes()).port();
        assert_eq!(r.out(), want, "human_tokens {n}");
    }
    assert_eq!(call("subst", "human_tokens", &[]).stdin(b"1\n2000\n").port().out(), "1\n2k");
    assert_eq!(call("subst", "human_tokens", &[]).port().out(), "");
    assert_eq!(v("human_age", "7300"), "2h 1m");
    assert_eq!(v("sq", "it's"), r"'it'\''s'");
    assert_eq!(v("tq", "it's"), r#"'it'"'"'s'"#);
}

#[test]
fn json_or_null_passes_json_and_turns_anything_else_into_null() {
    let (_t, t) = fixture("json-or-null");
    exe(&t.join("emit"), "#!/bin/sh\nprintf '%s' \"$1\"; echo oops >&2; exit \"${2:-0}\"\n");
    let e = s(&t.join("emit"));
    for (out, code, want) in [
        (r#"{"a":1}"#, "0", r#"{"a":1}"#),
        ("[1]", "3", "[1]"),
        ("not json", "0", "null"),
        ("", "0", "null"),
        ("false", "0", "null"),
        ("null", "0", "null"),
        ("1 2", "0", "1 2"),
    ] {
        let r = call("subst", "json_or_null", &[&e, out, code]).port();
        assert_eq!((r.status, r.out(), r.err.as_str()), (0, want.to_string(), ""), "{out:?}");
    }
    let r = call("subst", "json_or_null", &["no-such-command"]).port();
    assert_eq!((r.status, r.out(), r.err.as_str()), (0, "null".to_string(), ""));
}

#[test]
fn file_text_reads_a_plain_file_and_nothing_else_at_once() {
    let (_t, t) = fixture("file-text");
    fs::write(t.join("f"), "hello world").unwrap();
    fs::write(t.join("secret"), "secret").unwrap();
    symlink(t.join("secret"), t.join("l")).unwrap();
    mkfifo(&t.join("fifo"));
    let ft = |p: &str, max: &[&str]| {
        let mut a = vec![p];
        a.extend_from_slice(max);
        call("raw", "file_text", &a).port()
    };
    let r = ft(&s(&t.join("f")), &[]);
    assert_eq!((r.status, r.out(), r.err.as_str()), (0, "hello world".to_string(), ""));
    assert_eq!(ft(&s(&t.join("f")), &["5"]).out(), "hello");
    assert_eq!(ft(&s(&t.join("f")), &[""]).out(), "hello world");
    let r = ft(&s(&t.join("l")), &[]);
    assert_eq!((r.status, r.out(), r.err.as_str()), (1, String::new(), ""), "a link");
    let started = std::time::Instant::now();
    let r = ft(&s(&t.join("fifo")), &[]);
    assert_eq!((r.status, r.out()), (1, String::new()), "a FIFO");
    assert!(started.elapsed() < std::time::Duration::from_secs(2), "a FIFO waited on");
    assert_eq!(ft(&s(&t.join("missing")), &[]).status, 1);
    assert_eq!(ft(&s(&t), &[]).status, 1, "a folder");
    assert_eq!(ft(&s(&t.join("f")), &["x"]).status, 2, "a max that isn't a number");
}

#[test]
fn version_manifest_sbom_tool_and_home_from_the_environment() {
    let (_t, t) = fixture("vars");
    fs::write(t.join("release"), "26.9.1\n\n").unwrap();
    fs::write(t.join("empty"), "").unwrap();
    let v = |c: Call| c.port().out();
    assert_eq!(v(call("subst", "show_var", &["VERSION"]).env("PULSAR_RELEASE_FILE", &s(&t.join("release")))), "26.9.1");
    assert_eq!(v(call("subst", "show_var", &["VERSION"]).env("PULSAR_RELEASE_FILE", &s(&t.join("empty")))), "dev");
    assert_eq!(v(call("subst", "show_var", &["VERSION"]).env("PULSAR_RELEASE_FILE", &s(&t.join("missing")))), "dev");
    assert_eq!(v(call("subst", "show_var", &["MANIFEST"]).unset("PULSAR_MANIFEST")), "/usr/share/pulsar/manifest.json");
    assert_eq!(v(call("subst", "show_var", &["MANIFEST"]).env("PULSAR_MANIFEST", "/m.json")), "/m.json");
    assert_eq!(v(call("subst", "show_var", &["SBOM_TOOL"]).env("PULSAR_SBOM_TOOL", "")), "/usr/libexec/pulsar/rpm-sbom");
    assert_eq!(v(call("subst", "show_var", &["SBOM_TOOL"]).env("PULSAR_SBOM_TOOL", "/x")), "/x");
    assert_eq!(v(call("subst", "show_var", &["HOME"]).env("HOME", "/somewhere")), "/somewhere");
    // no HOME: the account's own, from passwd, else /
    let h = v(call("subst", "show_var", &["HOME"]).unset("HOME"));
    assert!(h.starts_with('/'), "{h:?}");
}

#[test]
fn mf_reads_a_top_level_value_and_nothing_without_a_manifest() {
    let (_t, t) = fixture("mf");
    fs::write(t.join("m.json"), r#"{"release":"26.9.1","n":3,"no":false,"nil":null}"#).unwrap();
    let m = s(&t.join("m.json"));
    let v = |k: &str, m: &str| call("subst", "mf", &[k]).env("PULSAR_MANIFEST", m).port();
    assert_eq!(v("release", &m).out(), "26.9.1");
    assert_eq!(v("n", &m).out(), "3");
    for k in ["no", "nil", "absent"] {
        assert_eq!(v(k, &m).out(), "", "{k}");
    }
    let r = v("release", &s(&t.join("missing")));
    assert_eq!((r.status, r.out(), r.err.as_str()), (0, String::new(), ""));
    fs::write(t.join("bad.json"), "not json").unwrap();
    let r = v("release", &s(&t.join("bad.json")));
    assert_eq!((r.status, r.out(), r.err.as_str()), (0, String::new(), ""));
}

#[test]
fn safe_fs_runs_in_process_with_the_programs_words_and_status() {
    let (_t, t) = fixture("safe-fs-cli");
    fs::create_dir_all(t.join("r/d")).unwrap();
    fs::write(t.join("r/d/f"), "abc").unwrap();
    let r = call("raw", "safe_fs", &["read", "r", "d/f", "9"]).cwd(&t).port();
    assert_eq!((r.status, r.out(), r.err.as_str()), (0, "abc".to_string(), ""));
    let r = call("raw", "safe_fs", &["read", "r", "d/f", "2"]).cwd(&t).port();
    assert_eq!((r.status, r.err.as_str()), (1, "safe_fs: d/f: larger than 2 bytes\n"));
    let r = call("raw", "safe_fs", &["bogus"]).port();
    assert_eq!((r.status, r.err.as_str()), (2, pulsar_core::safe_fs::USAGE));
}

// ---------------------------------------------------------------------------
// The comparison: the original and the port on the same inputs.
// ---------------------------------------------------------------------------

#[test]
fn matches_the_original_quoting_sizes_and_ages() {
    let Some(lib) = original() else { return skip("sq, tq, human_*") };
    for x in ["", "a", "it's", "''", "a b", "$x `y`", "\\", "line\nbreak", "é'", "\"", "-n"] {
        call("subst", "sq", &[x]).same(&lib);
        call("subst", "tq", &[x]).same(&lib);
    }
    for n in ["0", "59", "60", "75", "3599", "3600", "7300", "86399", "86400", "200000", "-100", "-4000", "9223372036854775807"] {
        call("subst", "human_age", &[n]).same(&lib);
    }
    for b in ["", "0", "1", "999", "1000", "1536", "999999", "43459411968", "1e15", "abc", "-5", "9999999999999999", "1000000000000000000"] {
        call("subst", "human_bytes", &[b]).same(&lib);
    }
    for i in ["950\n", "12000\n", "273400\n", "999499\n", "999500\n", "25100000\n", "", "\n", "abc\n", "1\n2\n3\n", "1500 x\n", "12.7\n"] {
        call("subst", "human_tokens", &[]).stdin(i.as_bytes()).same(&lib);
    }
}

#[test]
fn matches_the_original_have_need_and_the_refusals() {
    let Some(lib) = original() else { return skip("have, need, need_root, need_user, die, no_json, no_args") };
    let (_t, t) = fixture("cmp-have");
    let path = have_path(&t);
    let p = |x: &str| format!("{path}/{x}");
    for n in ["printf", "cd", "if", "[[", "]]", "{", "exe", "plain", "dir", "lnk", "missing", "", &p("exe"), &p("plain"), &p("dir"), &p("nope"), "./x", "p/exe"] {
        // the PATH the fixture's alone: bash and the child are started by path
        call("raw", "have", &[n]).env("PATH", &path).cwd(&t).same(&lib);
        call("raw", "need", &[n]).env("PATH", &path).cwd(&t).same(&lib);
    }
    for path in ["", ":/nonexistent"] {
        call("raw", "have", &["plain"]).env("PATH", path).cwd(&t.join("p")).same(&lib);
        call("raw", "have", &["exe"]).env("PATH", path).cwd(&t.join("p")).same(&lib);
    }
    for uid in ["0", "1000", "65534"] {
        call("raw", "need_root", &["update"]).env("FAKE_UID", uid).same(&lib);
        call("raw", "need_user", &["setup"]).env("FAKE_UID", uid).same(&lib);
    }
    call("raw", "die", &["it's", "two  words", "\"q\""]).same(&lib);
    call("raw", "die", &[]).same(&lib);
    for j in ["", "0", "1", "yes"] {
        call("raw", "no_json", &["update"]).env("JSON", j).same(&lib);
    }
    call("raw", "no_json", &["update"]).unset("JSON").same(&lib);
    call("raw", "no_args", &["doctor"]).same(&lib);
    call("raw", "no_args", &["doctor", "tomorrow", "and  more"]).same(&lib);
}

#[test]
fn matches_the_original_rm_tmp_and_the_variables() {
    let Some(lib) = original() else { return skip("rm_tmp, VERSION, MANIFEST, SBOM_TOOL, HOME") };
    let mut sides = Vec::new();
    for port in [true, false] {
        let (_t, t) = fixture("cmp-rm-tmp");
        fs::create_dir_all(t.join("tmp/x.1/sub")).unwrap();
        fs::create_dir_all(t.join("other/y")).unwrap();
        symlink(t.join("other"), t.join("tmp/via")).unwrap();
        let tmp = s(&t.join("tmp"));
        let run = |c: Call| if port { c.port() } else { c.original(&lib) };
        let mut sts = Vec::new();
        for p in ["tmp/x.1", "tmp", "other/y", "tmp/via/y", "tmp/via", "tmp/nope", "tmp/x.1/../.."] {
            sts.push(run(call("raw", "rm_tmp", &[&format!("{}/{p}", s(&t))]).env("TMPDIR", &tmp).env("HOME", "/nonexistent")));
        }
        sts.push(run(call("raw", "rm_tmp", &["/nonexistent/x"]).unset("TMPDIR").env("HOME", "/nonexistent")));
        sides.push((sts, tree(&t)));
    }
    assert_eq!(sides[0], sides[1], "rm_tmp: port (left) and original (right) differ");
    let (_t, t) = fixture("cmp-vars");
    fs::write(t.join("release"), "26.9.1\n\n").unwrap();
    fs::write(t.join("empty"), "").unwrap();
    fs::write(t.join("nul"), b"26\x00.9\n").unwrap();
    for f in ["release", "empty", "missing"] {
        call("subst", "show_var", &["VERSION"]).env("PULSAR_RELEASE_FILE", &s(&t.join(f))).same(&lib);
    }
    // a NUL in the release file: the same version, but bash also warns, in
    // its own words, of the byte its substitution dropped (a known difference)
    let c = call("subst", "show_var", &["VERSION"]).env("PULSAR_RELEASE_FILE", &s(&t.join("nul")));
    let (o, p) = (c.original(&lib), c.port());
    assert_eq!((p.status, p.out(), p.err.as_str()), (o.status, o.out(), ""));
    assert!(o.err.ends_with("warning: command substitution: ignored null byte in input\n"), "{}", o.err);
    call("subst", "show_var", &["VERSION"]).env("PULSAR_RELEASE_FILE", "").same(&lib);
    for (k, var) in [("MANIFEST", "PULSAR_MANIFEST"), ("SBOM_TOOL", "PULSAR_SBOM_TOOL")] {
        call("subst", "show_var", &[k]).unset(var).same(&lib);
        call("subst", "show_var", &[k]).env(var, "").same(&lib);
        call("subst", "show_var", &[k]).env(var, "/x y").same(&lib);
    }
    call("subst", "show_var", &["HOME"]).env("HOME", "/somewhere").same(&lib);
    call("subst", "show_var", &["HOME"]).unset("HOME").same(&lib);
    call("subst", "show_var", &["HOME"]).env("HOME", "").same(&lib);
    call("subst", "show_var", &["HOME"]).unset("HOME").env("FAKE_UID", "4242").same(&lib);
}

#[test]
fn matches_the_original_mf_and_json_or_null() {
    let Some(lib) = original() else { return skip("mf, json_or_null") };
    if !env().real.contains(&"jq") {
        return eprintln!("skipped (mf, json_or_null): no jq to compare with");
    }
    let (_t, t) = fixture("cmp-jq");
    fs::write(t.join("m.json"), r#"{"release":"26.9.1","n":3,"f":1.5,"no":false,"nil":null,"e":"","o":{"a":1},"multi":"a\nb"}"#).unwrap();
    fs::write(t.join("bad.json"), "not json").unwrap();
    fs::write(t.join("two.json"), "{\"release\":\"a\"}\n{\"release\":\"b\"}\n").unwrap();
    for m in ["m.json", "bad.json", "two.json", "missing"] {
        for k in ["release", "n", "f", "no", "nil", "e", "o", "multi", "absent", ""] {
            call("subst", "mf", &[k]).env("PULSAR_MANIFEST", &s(&t.join(m))).same(&lib);
        }
    }
    exe(&t.join("emit"), "#!/bin/sh\nprintf '%s' \"$1\"; echo oops >&2; exit \"${2:-0}\"\n");
    let e = s(&t.join("emit"));
    for (out, code) in [
        (r#"{"a":1}"#, "0"),
        ("[1]", "3"),
        ("not json", "0"),
        ("", "0"),
        ("", "1"),
        ("false", "0"),
        ("null", "0"),
        ("1 2", "0"),
        ("{\"a\":1}\n\n", "0"),
        ("\"s\"", "0"),
        ("{", "0"),
    ] {
        call("subst", "json_or_null", &[&e, out, code]).same(&lib);
    }
    call("subst", "json_or_null", &["no-such-command"]).same(&lib);
}

#[test]
fn matches_the_original_file_text_and_safe_fs() {
    let Some(lib) = original() else { return skip("file_text, safe_fs") };
    let (_t, t) = fixture("cmp-safe-fs");
    // one fixture, the calls that change nothing: both sides see the same files
    fs::create_dir_all(t.join("home/.cfg")).unwrap();
    fs::create_dir_all(t.join("outside")).unwrap();
    fs::write(t.join("home/.cfg/login.json"), r#"{"token":"in"}"#).unwrap();
    fs::write(t.join("outside/login.json"), r#"{"token":"the host's"}"#).unwrap();
    fs::write(t.join("a"), "one\n").unwrap();
    fs::write(t.join("b"), "two\n").unwrap();
    fs::write(t.join("empty"), "").unwrap();
    let big: Vec<u8> = (0..(2 << 20) + 7).map(|i| (i % 253) as u8).collect();
    fs::write(t.join("big"), &big).unwrap();
    mkfifo(&t.join("fifo"));
    symlink(t.join("outside"), t.join("home/.lnk")).unwrap();
    symlink(t.join("outside/login.json"), t.join("home/.cfg/ln.json")).unwrap();
    mkfifo(&t.join("home/.cfg/fifo"));
    symlink(t.join("home"), t.join("home-link")).unwrap();
    symlink(t.join("a"), t.join("link")).unwrap();
    symlink(t.join("nowhere"), t.join("dangling")).unwrap();
    fs::write(t.join("ro"), "ro\n").unwrap();
    fs::set_permissions(t.join("ro"), fs::Permissions::from_mode(0o000)).unwrap();
    let sf = |a: &[&str]| call("raw", "safe_fs", a).cwd(&t).same(&lib);
    for (rel, lim) in [
        (".cfg/login.json", "1024"),
        (".cfg/login.json", "14"),
        (".cfg/login.json", "13"),
        (".cfg/login.json", "0"),
        (".cfg/login.json", "-1"),
        (".cfg/login.json", " 20 "),
        (".cfg/login.json", "1_0"),
        (".cfg/login.json", "x"),
        (".cfg/login.json", ""),
        (".cfg/ln.json", "1024"),
        (".cfg/fifo", "1024"),
        (".lnk/login.json", "1024"),
        ("../outside/login.json", "1024"),
        ("./.cfg/login.json", "1024"),
        ("", "1024"),
        ("/", "1024"),
        (".cfg", "1024"),
        (".cfg/missing", "1024"),
        ("nope/missing", "1024"),
        ("it's/x", "1024"),
        ("a\tb/..", "x"),
        // repr() of what isn't printable, and of both quotes
        ("\u{a0}/..", "1"),
        ("\u{200b}/..", "1"),
        ("\u{ad}/..", "1"),
        ("\u{e000}/..", "1"),
        ("\u{1f600}/..", "1"),
        ("\u{85}\u{7f}\u{1b}/..", "1"),
        ("\u{2028}\u{2029}/..", "1"),
        ("\u{feff}\u{3000}\u{202e}/..", "1"),
        ("\u{10fffd}/..", "1"),
        ("'\"/..", "1"),
        ("'/..", "1\u{a0}"),
    ] {
        sf(&["read", "home", rel, lim]);
    }
    sf(&["read", "home-link", ".cfg/login.json", "1024"]);
    sf(&["read", "missing-root", "x", "1024"]);
    sf(&["read", "a", "x", "1024"]);
    for a in [
        &["cat", "a", "b"][..],
        &["cat", "--max", "2", "--", "a"],
        &["cat", "--max", "0", "a"],
        &["cat", "--max", "-3", "a"],
        &["cat", "a", "fifo", "link", "b"],
        &["cat", "--skip", "fifo", "link", "a"],
        &["cat", "--skip", "--max", "1", "a", "b"],
        &["cat", "--max"],
        &["cat", "--max", "x", "a"],
        &["cat", "--bogus", "a"],
        &["cat", "--", "--skip"],
        &["cat", "-x"],
        &["cat"],
        &["cat", "big"],
        &["cat", "--max", "1048577", "big"],
        &["cat", "empty", ".", "missing", "dangling", "ro"],
        &["ident", "a"],
        &["ident", "big"],
        &["ident", "empty"],
        &["ident", "fifo"],
        &["ident", "link"],
        &["ident", "dangling"],
        &["ident", "home"],
        &["ident", "missing"],
        &["ident", "ro"],
        &[],
        &["bogus"],
        &["read", "home"],
        &["copy", "a"],
        &["ident"],
        &["ident", "a", "b"],
        &["unlink"],
        &["unlink", "nowhere-root"],
        &["unlink", "home", "..", ".", ""],
    ] {
        sf(a);
    }
    for (p, max) in [("a", None), ("a", Some("2")), ("a", Some("")), ("a", Some("x")), ("big", None), ("big", Some("3000000")), ("fifo", None), ("link", None), ("missing", None), ("home", None)] {
        let mut a = vec![p];
        a.extend(max);
        call("raw", "file_text", &a).cwd(&t).same(&lib);
    }

    // the calls that change files: each side on its own copy, run from it
    let unlink_fixture = |t: &Path| {
        for d in ["p/a/b", "p/keep", "outside/b", "p/deep/x/y"] {
            fs::create_dir_all(t.join(d)).unwrap();
        }
        for f in ["p/a/b/f", "p/keep/f", "p/keep/g", "outside/b/f", "p/deep/x/y/z"] {
            fs::write(t.join(f), "").unwrap();
        }
        symlink(t.join("outside"), t.join("p/via")).unwrap();
        symlink(t.join("outside/b/f"), t.join("p/fl")).unwrap();
        fs::write(t.join("src"), "content\n").unwrap();
        mkfifo(&t.join("fifo"));
        symlink(t.join("src"), t.join("srclink")).unwrap();
        fs::create_dir(t.join("destdir")).unwrap();
        symlink(t.join("outside/b/f"), t.join("destlink")).unwrap();
    };
    let steps: &[&[&str]] = &[
        &["unlink", "p", "a/b/f", "keep/f", "gone/f"],
        &["unlink", "p", "via/b/f"],
        &["unlink", "p", "fl"],
        &["unlink", "p", "via"],
        &["unlink", "p", "keep"],
        &["unlink", "p", "deep/x/y/z", "deep/x/y/z"],
        &["copy", "src", "copy"],
        &["copy", "src", "copy"],
        &["copy", "fifo", "copy2"],
        &["copy", "srclink", "copy3"],
        &["copy", "missing", "copy4"],
        &["copy", "src", "destdir"],
        &["copy", "src", "nodir/x"],
        &["copy", "src", "destlink"],
    ];
    let mut sides = Vec::new();
    for port in [true, false] {
        let (_g, t) = fixture("cmp-safe-fs-w");
        unlink_fixture(&t);
        let outs: Vec<Out> = steps
            .iter()
            .map(|a| {
                let c = call("raw", "safe_fs", a).cwd(&t);
                if port { c.port() } else { c.original(&lib) }
            })
            .collect();
        sides.push((outs, tree(&t)));
    }
    assert_eq!(sides[0], sides[1], "safe_fs unlink and copy: port (left) and original (right) differ");
}

/// A checkout made by git, a worktree inside it and one outside, a
/// submodule-style .git file, and the C1 attack's planted commondir.
fn repos(t: &Path) {
    let git = |args: &[&str]| {
        let st = Command::new(env().tools.join("git"))
            .args(args)
            .env("PATH", &env().path)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "x")
            .env("GIT_AUTHOR_EMAIL", "x@x")
            .env("GIT_COMMITTER_NAME", "x")
            .env("GIT_COMMITTER_EMAIL", "x@x")
            .stdout(Stdio::null())
            .status()
            .unwrap();
        assert!(st.success(), "git {args:?}");
    };
    let r = s(&t.join("r"));
    git(&["init", "-q", "-b", "main", &r]);
    fs::write(t.join("r/f"), "a\n").unwrap();
    git(&["-C", &r, "add", "f"]);
    git(&["-C", &r, "commit", "-qm", "i"]);
    git(&["-C", &r, "worktree", "add", "-q", &s(&t.join("r/.worktrees/in")), "-b", "in"]);
    git(&["-C", &r, "worktree", "add", "-q", &s(&t.join("x")), "-b", "x"]);
    fs::write(t.join("x/f"), "b\n").unwrap();
    // the C1 attack: a repository whose config runs a command, named by a
    // .git/commondir the agent planted in another checkout
    let e = s(&t.join("e"));
    git(&["init", "-q", "-b", "main", &e]);
    fs::write(t.join("e/f"), "a\n").unwrap();
    git(&["-C", &e, "add", "f"]);
    git(&["-C", &e, "commit", "-qm", "i"]);
    git(&["clone", "-q", "--bare", &e, &s(&t.join("evil.git"))]);
    exe(&t.join("mon"), &format!("#!/bin/sh\ntouch {}\nexit 1\n", s(&t.join("fired"))));
    git(&["-C", &s(&t.join("evil.git")), "config", "core.fsmonitor", &s(&t.join("mon"))]);
    fs::write(t.join("e/.git/commondir"), format!("{}\n", s(&t.join("evil.git")))).unwrap();
    fs::write(t.join("e/f"), "changed\n").unwrap();
    // a submodule's .git file, and one that points nowhere
    fs::create_dir_all(t.join("sub")).unwrap();
    fs::write(t.join("sub/.git"), "gitdir: ../r/.git\n").unwrap();
    fs::create_dir_all(t.join("bad")).unwrap();
    fs::write(t.join("bad/.git"), "gitdir: ../nowhere\n").unwrap();
    fs::create_dir_all(t.join("plain/inner")).unwrap();
}

#[test]
fn matches_the_original_worktrees_ugit_and_undo_top() {
    let Some(lib) = original() else { return skip("worktree_dirs, worktree_main, ugit_dirs, ugit, undo_top") };
    if !env().real.contains(&"git") {
        return eprintln!("skipped (git.sh): no git to compare with");
    }
    let (_t, t) = fixture("cmp-git");
    repos(&t);
    let tops: Vec<String> = ["r", "r/.worktrees/in", "x", "e", "sub", "bad", "plain", "plain/inner", "missing", "r/", "x/"]
        .iter()
        .map(|p| s(&t.join(p)))
        .chain(["", "relative"].iter().map(|x| x.to_string()))
        .collect();
    let calm = |c: Call| c.env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_CONFIG_NOSYSTEM", "1").cwd(&t);
    for top in &tops {
        for f in ["worktree_dirs", "worktree_main", "ugit_dirs_show", "undo_top"] {
            calm(call("subst", f, &[top])).same(&lib);
        }
        for args in [&["rev-parse", "--git-dir", "--git-common-dir", "--show-toplevel"][..], &["status", "--porcelain"], &["diff", "--stat"]] {
            let mut a = vec![top.as_str()];
            a.extend_from_slice(args);
            calm(call("raw", "ugit", &a)).same(&lib);
        }
    }
    assert!(!t.join("fired").exists(), "the planted core.fsmonitor ran");
    // a worktree whose back pointer is bent, then one whose commondir is
    let gd = t.join("r/.git/worktrees/x");
    fs::write(gd.join("gitdir"), format!("{}\n", s(&t.join("elsewhere/.git")))).unwrap();
    for f in ["worktree_dirs", "ugit_dirs_show"] {
        calm(call("subst", f, &[&s(&t.join("x"))])).same(&lib);
    }
    fs::write(gd.join("gitdir"), "").unwrap();
    calm(call("subst", "worktree_dirs", &[&s(&t.join("x"))])).same(&lib);
    fs::write(gd.join("gitdir"), format!("{}\n", s(&t.join("x/.git")))).unwrap();
    fs::write(gd.join("commondir"), format!("{}\n", s(&t.join("evil.git")))).unwrap();
    calm(call("subst", "worktree_dirs", &[&s(&t.join("x"))])).same(&lib);
    calm(call("raw", "ugit", &[&s(&t.join("x")), "status", "--porcelain"])).same(&lib);
    assert!(!t.join("fired").exists(), "the planted core.fsmonitor ran");
}

#[test]
fn dirname_and_basename_are_std_paths_parent_and_file_name() {
    for (p, d, b) in [
        ("/a/b", "/a", "b"),
        ("/a/b/", "/a", "b"),
        ("a", ".", "a"),
        ("/", "/", ""),
        ("//", "/", ""),
        ("", ".", ""),
        ("a//b//", "a", "b"),
        ("/a", "/", "a"),
        ("x/.git", "x", ".git"),
        ("x/..", "x", ""),
    ] {
        assert_eq!(dirname(p), d, "dirname {p:?}");
        assert_eq!(basename(p), b, "basename {p:?}");
    }
}

#[test]
fn basename_cmd_is_file_name_with_the_suffix_off() {
    let b = |args: &[&str]| basename_cmd_s(args, true);
    assert_eq!(b(&["/a/b.job", ".job"]), (0, "b".to_string()));
    assert_eq!(b(&["--", "a//b//"]), (0, "b".to_string()));
    assert_eq!(b(&[".job", ".job"]), (0, ".job".to_string()));
}

#[test]
fn rm_tree_takes_no_path_that_ends_in_dot_or_dot_dot() {
    let t = TempDir::new("rm-tree-dots").unwrap();
    let inside = t.path().join("in");
    let d = inside.join("x");
    fs::create_dir_all(&d).unwrap();
    for p in [d.join("."), d.join(".."), inside.join("x/../x/."), inside.join("x/y/..")] {
        let p = p.to_string_lossy().into_owned();
        assert!(!rm_tree(&p, &inside.to_string_lossy()), "{p}");
        assert!(!rm_tree(&format!("{p}/"), &inside.to_string_lossy()), "{p}/");
    }
    assert!(d.is_dir());
}
