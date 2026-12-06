//! The shared helpers' tests: each helper of common.rs run as a program
//! would run it: this test binary started again as `child`, which calls
//! the one helper and exits with its status.
//!
//! The PATH, for everything these tests start, is a folder of stand-ins
//! and a folder of links to exactly the tools the helpers run, never
//! /usr/bin or /bin. It is set on each command, not on this process. `id`
//! is a stand-in that answers FAKE_UID when it is set. Nothing runs with
//! core dumps on.

use super::*;
use pulsar_core::TempDir;
use std::fs;
use std::io::Read;
use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

const TOOLS: &[&str] = &[
    "bash", "sh", "awk", "realpath", "head", "rm", "getent", "cut", "git", "timeout", "cat",
    "printf", "id", "false", "true", "dirname", "basename",
];

struct Env {
    tools: PathBuf,
    /// the stand-ins, then the tools: every child's PATH
    path: String,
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
        for t in TOOLS {
            if let Some(p) = ["/usr/bin", "/bin"].iter().map(|d| Path::new(d).join(t)).find(|p| p.exists()) {
                symlink(p, tools.join(t)).unwrap();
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
        let path = format!("{}:{}", stub.display(), tools.display());
        let none = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
        unsafe { libc::setrlimit(libc::RLIMIT_CORE, &none) };
        extern "C" fn gone() {
            let _ = fs::remove_dir_all(std::env::temp_dir().join(format!("pulsar-cli-common-path.{}", std::process::id())));
        }
        unsafe { libc::atexit(gone) };
        Env { tools, path }
    })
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

/// One call: its mode ("trimmed" or "raw"), the helper and its arguments,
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

}

/// The child: the helper a parent named, called once, with its exit status.
#[test]
fn child() {
    let Some(name) = std::env::var_os("PULSAR_TEST_CALL") else { return };
    let name = name.to_string_lossy().into_owned();
    let trimmed = env_str("PULSAR_TEST_MODE") == "trimmed";
    let n: usize = env_str("PULSAR_TEST_NARGS").parse().unwrap_or(0);
    let a: Vec<String> = (0..n).map(|i| env_str(&format!("PULSAR_TEST_ARG{i}"))).collect();
    let a0 = a.first().cloned().unwrap_or_default();
    let mut st = 0;
    let text: Option<String> = match name.as_str() {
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
        "remove_inside" => {
            st = if remove_inside(&a0, a.get(1).map_or("", |s| s)) { 0 } else { 1 };
            None
        }
        "remove_tmp" => {
            st = if remove_tmp(&a0) { 0 } else { 1 };
            None
        }
        "file_text" => {
            match file_text(&a0, a.get(1).map_or(1 << 20, |s| s.parse().unwrap())) {
                Some(o) => out_bytes(&o),
                None => st = 1,
            }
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
        assert!(trimmed, "{name} runs in trimmed mode");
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
fn have_is_what_a_command_of_that_name_would_run() {
    let (_t, t) = fixture("have");
    let path = have_path(&t);
    let p = |x: &str| format!("{path}/{x}");
    let cases: Vec<(String, i32)> = vec![
        ("printf".into(), 1),
        ("cd".into(), 1),
        ("exe".into(), 0),
        ("plain".into(), 1),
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
        let r = call("raw", "have", &["exe"]).env("PATH", path).cwd(&t.join("p")).port();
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

/// remove_inside's guards, on a fixture of its own; what each call gave, and the files left.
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
        let o = run(call("raw", "remove_inside", &[p, inside]).env("HOME", &h));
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
    rm_tree_case(&|c| c.port());
}

#[test]
fn rm_tmp_deletes_only_inside_tmpdir() {
    let (_t, t) = fixture("rm-tmp");
    fs::create_dir_all(t.join("tmp/x.1/sub")).unwrap();
    fs::create_dir_all(t.join("other/y")).unwrap();
    let tmp = s(&t.join("tmp"));
    assert_eq!(call("raw", "remove_tmp", &[&s(&t.join("tmp/x.1"))]).env("TMPDIR", &tmp).port().status, 0);
    assert!(!t.join("tmp/x.1").exists());
    assert_eq!(call("raw", "remove_tmp", &[&tmp]).env("TMPDIR", &tmp).port().status, 1);
    assert_eq!(call("raw", "remove_tmp", &[&s(&t.join("other/y"))]).env("TMPDIR", &tmp).port().status, 1);
    assert!(t.join("other/y").is_dir() && t.join("tmp").is_dir());
    // no TMPDIR: /tmp, which a path elsewhere is not in
    assert_eq!(call("raw", "remove_tmp", &["/nonexistent/x"]).unset("TMPDIR").env("HOME", "/nonexistent").port().status, 1);
    assert!(t.join("other/y").is_dir());
}

#[test]
fn sizes_ages_and_quotes_read_as_the_original_prints_them() {
    let v = |name: &str, a: &str| call("trimmed", name, &[a]).port().out();
    for (b, want) in [("", "0 B"), ("999", "999 B"), ("1000", "1.0 KB"), ("1536", "1.5 KB"), ("43459411968", "43 GB"), ("12345678", "12 MB")] {
        assert_eq!(v("human_bytes", b), want, "human_bytes {b:?}");
    }
    for (n, want) in [("950", "950"), ("12000", "12k"), ("273400", "273k"), ("999499", "999k"), ("25100000", "25.1M"), ("abc", "0")] {
        let r = call("trimmed", "human_tokens", &[]).stdin(format!("{n}\n").as_bytes()).port();
        assert_eq!(r.out(), want, "human_tokens {n}");
    }
    assert_eq!(call("trimmed", "human_tokens", &[]).stdin(b"1\n2000\n").port().out(), "1\n2k");
    assert_eq!(call("trimmed", "human_tokens", &[]).port().out(), "");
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
        let r = call("trimmed", "json_or_null", &[&e, out, code]).port();
        assert_eq!((r.status, r.out(), r.err.as_str()), (0, want.to_string(), ""), "{out:?}");
    }
    let r = call("trimmed", "json_or_null", &["no-such-command"]).port();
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
    let r = ft(&s(&t.join("l")), &[]);
    assert_eq!((r.status, r.out(), r.err.as_str()), (1, String::new(), ""), "a link");
    let started = std::time::Instant::now();
    let r = ft(&s(&t.join("fifo")), &[]);
    assert_eq!((r.status, r.out()), (1, String::new()), "a FIFO");
    assert!(started.elapsed() < std::time::Duration::from_secs(2), "a FIFO waited on");
    assert_eq!(ft(&s(&t.join("missing")), &[]).status, 1);
    assert_eq!(ft(&s(&t), &[]).status, 1, "a folder");
}

#[test]
fn version_manifest_sbom_tool_and_home_from_the_environment() {
    let (_t, t) = fixture("vars");
    fs::write(t.join("release"), "26.9.1\n\n").unwrap();
    fs::write(t.join("empty"), "").unwrap();
    let v = |c: Call| c.port().out();
    assert_eq!(v(call("trimmed", "show_var", &["VERSION"]).env("PULSAR_RELEASE_FILE", &s(&t.join("release")))), "26.9.1");
    assert_eq!(v(call("trimmed", "show_var", &["VERSION"]).env("PULSAR_RELEASE_FILE", &s(&t.join("empty")))), "dev");
    assert_eq!(v(call("trimmed", "show_var", &["VERSION"]).env("PULSAR_RELEASE_FILE", &s(&t.join("missing")))), "dev");
    assert_eq!(v(call("trimmed", "show_var", &["MANIFEST"]).unset("PULSAR_MANIFEST")), "/usr/share/pulsar/manifest.json");
    assert_eq!(v(call("trimmed", "show_var", &["MANIFEST"]).env("PULSAR_MANIFEST", "/m.json")), "/m.json");
    assert_eq!(v(call("trimmed", "show_var", &["SBOM_TOOL"]).env("PULSAR_SBOM_TOOL", "")), "/usr/libexec/pulsar/rpm-sbom");
    assert_eq!(v(call("trimmed", "show_var", &["SBOM_TOOL"]).env("PULSAR_SBOM_TOOL", "/x")), "/x");
    assert_eq!(v(call("trimmed", "show_var", &["HOME"]).env("HOME", "/somewhere")), "/somewhere");
    // no HOME: the account's own, from passwd, else /
    let h = v(call("trimmed", "show_var", &["HOME"]).unset("HOME"));
    assert!(h.starts_with('/'), "{h:?}");
}

#[test]
fn mf_reads_a_top_level_value_and_nothing_without_a_manifest() {
    let (_t, t) = fixture("mf");
    fs::write(t.join("m.json"), r#"{"release":"26.9.1","n":3,"no":false,"nil":null}"#).unwrap();
    let m = s(&t.join("m.json"));
    let v = |k: &str, m: &str| call("trimmed", "mf", &[k]).env("PULSAR_MANIFEST", m).port();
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
fn remove_inside_takes_no_path_that_ends_in_dot_or_dot_dot() {
    let t = TempDir::new("rm-tree-dots").unwrap();
    let inside = t.path().join("in");
    let d = inside.join("x");
    fs::create_dir_all(&d).unwrap();
    for p in [d.join("."), d.join(".."), inside.join("x/../x/."), inside.join("x/y/..")] {
        let p = p.to_string_lossy().into_owned();
        assert!(!remove_inside(&p, &inside.to_string_lossy()), "{p}");
        assert!(!remove_inside(&format!("{p}/"), &inside.to_string_lossy()), "{p}/");
    }
    assert!(d.is_dir());
}
