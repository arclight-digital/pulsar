//! agent undo and agent diff, run as a program, each case named after the
//! tests/pulsar.bats case it stands for. The PATH is a folder of stand-ins
//! and a folder of links to exactly the harmless tools the commands use,
//! never /usr/bin or /bin. git, tmux and jq are stand-ins (tests/stand-in:
//! the toolchain image has none of them): git keeps a repository of its
//! own making in the project's .git and knows only the calls the CLI
//! makes; tmux keeps running sessions as files, as tests/pulsar.bats's
//! does; jq knows only undo's three programs. safe_fs is the front's own
//! (pulsar_core::safe_fs, in process). The snapshots that agent run and agent
//! notify take (still bash's) are made here with the stand-in, as they
//! make them. Every child runs with no core dumps, and as nobody (65534)
//! when the tests run as root: undo and diff refuse root.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};

const BIN: &str = env!("CARGO_BIN_EXE_pulsar");
const GIT: &str = include_str!("stand-in/git");
const TMUX: &str = include_str!("stand-in/tmux-agents");
const JQ: &str = include_str!("stand-in/jq-undo");

/// The harmless tools the commands and the stand-ins run.
const TOOLS: &[&str] = &[
    "sh", "cat", "mkdir", "mktemp", "realpath", "date", "find", "md5sum", "cut", "rm", "env", "id",
    "getent", "true", "false", "head", "basename", "dirname",
];

static N: AtomicU32 = AtomicU32::new(0);
static REF: AtomicU32 = AtomicU32::new(0);

fn root() -> bool {
    unsafe { libc::geteuid() == 0 }
}

struct T {
    dir: PathBuf,
    as_user: bool,
    env: Vec<(String, String)>,
}

struct R {
    status: i32,
    out: String,
    err: String,
}

impl R {
    /// what bats' `run` puts in $output (stdout, then stderr)
    fn all(&self) -> String {
        format!("{}{}", self.out, self.err)
    }
}

fn write_exe(p: &Path, body: &str) {
    fs::write(p, body).unwrap();
    fs::set_permissions(p, fs::Permissions::from_mode(0o755)).unwrap();
}

fn find_tool(name: &str) -> Option<PathBuf> {
    ["/usr/bin", "/bin", "/usr/sbin", "/sbin"].iter().map(|d| Path::new(d).join(name)).find(|p| p.exists())
}

impl T {
    /// undo_env: a project with a commit, the user's staged change and
    /// untracked work, build output git ignores
    fn new() -> T {
        let dir = std::env::temp_dir()
            .join(format!("pulsar-undo-test.{}.{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        let _ = fs::remove_dir_all(&dir);
        for d in ["stub/lib", "tools", "home/code/proj", "live", "tmp"] {
            fs::create_dir_all(dir.join(d)).unwrap();
        }
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        for t in TOOLS {
            if let Some(p) = find_tool(t) {
                std::os::unix::fs::symlink(p, dir.join("tools").join(t)).unwrap();
            }
        }
        let t = T { dir, as_user: root(), env: Vec::new() };
        write_exe(&t.p("stub/git"), GIT);
        write_exe(&t.p("stub/tmux"), TMUX);
        write_exe(&t.p("stub/jq"), JQ);
        write_exe(&t.p("stub/pulsar-sh"), "#!/bin/sh\necho handed\n");
        t.git(&["init", "-q"]);
        t.w(".gitignore", "build/\n");
        t.w("kept.txt", "one\n");
        t.w("edited.txt", "two\n");
        t.w("gone.txt", "three\n");
        t.w("[a]", "x\n");
        t.w("a", "y\n");
        t.git(&["add", "-A"]);
        t.git(&["commit", "-q", "-m", "base"]);
        t.w("kept.txt", "one\nstaged\n");
        t.git(&["add", "-A"]); // the user's own staged change
        t.w("untracked.txt", "mine\n"); // and untracked work
        t
    }

    fn p(&self, rel: &str) -> PathBuf {
        self.dir.join(rel)
    }

    fn s(&self, rel: &str) -> String {
        self.p(rel).to_string_lossy().into_owned()
    }

    fn proj(&self) -> String {
        self.s("home/code/proj")
    }

    /// a file in the project
    fn w(&self, rel: &str, body: &str) {
        let p = self.p("home/code/proj").join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, body).unwrap();
    }

    fn r(&self, rel: &str) -> String {
        fs::read_to_string(self.p("home/code/proj").join(rel)).unwrap_or_else(|_| "<none>".into())
    }

    fn there(&self, rel: &str) -> bool {
        self.p("home/code/proj").join(rel).symlink_metadata().is_ok()
    }

    fn set(&mut self, k: &str, v: &str) {
        self.env.retain(|(a, _)| a != k);
        self.env.push((k.into(), v.into()));
    }

    /// the git stand-in, as the tests' own hand (not logged)
    fn git_in(&self, dir: &str, args: &[&str], env: &[(&str, &str)]) -> String {
        let mut c = Command::new(self.p("stub/git"));
        c.args(args).current_dir(dir).env_clear();
        c.env("PATH", self.s("tools")).env("GIT_STANDIN_QUIET", "1");
        for (k, v) in env {
            c.env(k, v);
        }
        c.stderr(Stdio::inherit());
        // A stand-in written a moment ago can still be open for writing in
        // a child another test's thread forked meanwhile (until that child
        // execs): its exec then fails with ETXTBSY. Once one exec of it
        // works, none is left open, and the binary's own execs of it are safe.
        let mut tries = 0;
        let o = loop {
            match c.output() {
                Err(e) if e.raw_os_error() == Some(libc::ETXTBSY) && tries < 100 => {
                    tries += 1;
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                r => break r.unwrap(),
            }
        };
        assert!(o.status.success(), "git {args:?}");
        String::from_utf8_lossy(&o.stdout).trim_end().to_string()
    }

    fn git(&self, args: &[&str]) -> String {
        self.git_in(&self.proj(), args, &[])
    }

    /// a snapshot as agent run (undo) and agent notify (turn) take one: the
    /// files, tracked and untracked, on a copy of the index
    fn snap(&self, kind: &str, s: &str, msg: &str) -> String {
        let idx = self.s("tmp/harness-index");
        let _ = fs::copy(self.p("home/code/proj/.git/index"), &idx);
        let e = [("GIT_INDEX_FILE", idx.as_str())];
        self.git_in(&self.proj(), &["add", "-A", "--", "."], &e);
        let tree = self.git_in(&self.proj(), &["write-tree"], &e);
        let head = self.git(&["rev-parse", "HEAD"]);
        let c = self.git(&["commit-tree", &tree, "-p", &head, "-m", &format!("pulsar: {s} {msg} 2026-12-03 10:00")]);
        let _ = fs::remove_file(&idx);
        let r = format!("refs/pulsar/{kind}/{s}/{}", 1_800_000_000_000_000_000u64 + REF.fetch_add(1, Ordering::SeqCst) as u64);
        self.git(&["update-ref", &r, &c]);
        r
    }

    /// a session's record
    fn record(&self, s: &str, dir: &str, base: Option<&str>, top: Option<&str>) {
        let d = self.p("home/.local/state/pulsar/agents");
        fs::create_dir_all(&d).unwrap();
        let mut b = format!("agent=claude\ndir={dir}\nid=x-{s}\nsandbox=off\n");
        if let Some(r) = base {
            b.push_str(&format!("base={r}\n"));
        }
        if let Some(t) = top {
            b.push_str(&format!("top={t}\n"));
        }
        fs::write(d.join(format!("{s}.session")), b).unwrap();
    }

    /// agent run --tmux <s> in the project: its start's snapshot, its
    /// record, and it running
    fn start(&self, s: &str) -> String {
        let r = self.snap("undo", s, "started");
        let p = self.proj();
        self.record(s, &p, Some(&r), Some(&p));
        self.live(s, true);
        r
    }

    fn live(&self, s: &str, on: bool) {
        let p = self.p("live").join(s);
        if on {
            fs::write(p, "").unwrap();
        } else {
            let _ = fs::remove_file(p);
        }
    }

    /// the session's @pulsar-alert (None: working)
    fn alert(&self, s: &str, a: Option<&str>) {
        let p = self.p("live").join(format!(".{s}.alert"));
        match a {
            Some(v) => fs::write(p, format!("{v}\n")).unwrap(),
            None => {
                let _ = fs::remove_file(p);
            }
        }
    }

    /// the agent's turn: edits, deletes, adds, and build output git ignores
    fn agent_works(&self) {
        fs::write(self.p("home/code/proj/edited.txt"), "two\nagent\n").unwrap();
        fs::remove_file(self.p("home/code/proj/gone.txt")).unwrap();
        fs::remove_file(self.p("home/code/proj/[a]")).unwrap();
        self.w("added.txt", "new\n");
        self.w("deep/er/new.txt", "n\n");
        self.w("untracked.txt", "z\n");
        self.w("build/out.o", "o\n");
    }

    /// nobody owns the test's folder, when the commands run as nobody
    fn own(&self) {
        if !self.as_user {
            return;
        }
        fn walk(p: &Path) {
            let c = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()).unwrap();
            unsafe { libc::lchown(c.as_ptr(), 65534, 65534) };
            if p.is_dir() && !p.is_symlink() {
                for e in fs::read_dir(p).unwrap().flatten() {
                    if e.file_name() != "tools" {
                        walk(&e.path());
                    }
                }
            }
        }
        walk(&self.dir);
    }

    fn cmd(&self, args: &[&str]) -> Command {
        self.own();
        let mut c = Command::new(BIN);
        c.args(args).env_clear();
        c.env("PATH", format!("{}:{}", self.s("stub"), self.s("tools")));
        c.env("HOME", self.s("home"));
        c.env("LANG", "C.UTF-8");
        c.env("TMPDIR", self.s("tmp"));
        c.env("PULSAR_SH", self.s("stub/pulsar-sh"));
        c.env("PULSAR_AGENT_TMUX_CONF", self.s("no-conf"));
        c.env("GIT_LOG", self.s("git.log"));
        c.env("JQ_LOG", self.s("jq.log"));
        c.env("TMUX_LIVE", self.s("live"));
        c.env("TMUX_CALLS", self.s("tmux.calls"));
        for (k, v) in &self.env {
            c.env(k, v);
        }
        c.current_dir(self.proj());
        let user = self.as_user;
        unsafe {
            c.pre_exec(move || {
                let none = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
                libc::setrlimit(libc::RLIMIT_CORE, &none);
                if user && (libc::setgroups(0, std::ptr::null()) != 0 || libc::setgid(65534) != 0 || libc::setuid(65534) != 0)
                {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        c
    }

    fn run(&self, args: &[&str]) -> R {
        let o = self.cmd(args).stdin(Stdio::null()).output().unwrap();
        R {
            status: o.status.code().unwrap_or(128 + std::os::unix::process::ExitStatusExt::signal(&o.status).unwrap_or(0)),
            out: String::from_utf8_lossy(&o.stdout).into_owned(),
            err: String::from_utf8_lossy(&o.stderr).into_owned(),
        }
    }

    /// a log the stand-ins wrote, "" if none
    fn read_log(&self, rel: &str) -> String {
        fs::read_to_string(self.p(rel)).unwrap_or_default()
    }

    fn refs(&self, prefix: &str) -> Vec<String> {
        let o = self.git(&["for-each-ref", "--format=%(refname)", prefix]);
        o.lines().map(String::from).collect()
    }
}

impl Drop for T {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn json(s: &str) -> serde_like::V {
    serde_like::parse(s.trim())
}

/// Just enough JSON to read the rows back (no serde in the dev crates).
mod serde_like {
    #[derive(Debug, PartialEq, Clone)]
    pub enum V {
        Null,
        Bool(bool),
        Num(f64),
        Str(String),
        Arr(Vec<V>),
        Obj(Vec<(String, V)>),
    }
    impl V {
        pub fn get(&self, k: &str) -> &V {
            match self {
                V::Obj(m) => m.iter().find(|(a, _)| a == k).map(|(_, v)| v).unwrap_or(&V::Null),
                _ => &V::Null,
            }
        }
        pub fn arr(&self) -> &[V] {
            match self {
                V::Arr(a) => a,
                _ => &[],
            }
        }
        pub fn s(&self) -> String {
            match self {
                V::Str(s) => s.clone(),
                V::Num(n) => format!("{n}"),
                V::Bool(b) => b.to_string(),
                V::Null => "null".into(),
                _ => "?".into(),
            }
        }
    }
    pub fn parse(s: &str) -> V {
        let b: Vec<char> = s.chars().collect();
        let mut i = 0;
        let v = val(&b, &mut i);
        v
    }
    fn ws(b: &[char], i: &mut usize) {
        while *i < b.len() && b[*i].is_whitespace() {
            *i += 1;
        }
    }
    fn val(b: &[char], i: &mut usize) -> V {
        ws(b, i);
        match b[*i] {
            '[' => {
                *i += 1;
                let mut a = Vec::new();
                ws(b, i);
                if b[*i] == ']' {
                    *i += 1;
                    return V::Arr(a);
                }
                loop {
                    a.push(val(b, i));
                    ws(b, i);
                    let c = b[*i];
                    *i += 1;
                    if c == ']' {
                        return V::Arr(a);
                    }
                }
            }
            '{' => {
                *i += 1;
                let mut m = Vec::new();
                ws(b, i);
                if b[*i] == '}' {
                    *i += 1;
                    return V::Obj(m);
                }
                loop {
                    ws(b, i);
                    let k = match val(b, i) {
                        V::Str(s) => s,
                        _ => panic!("key"),
                    };
                    ws(b, i);
                    *i += 1; // :
                    m.push((k, val(b, i)));
                    ws(b, i);
                    let c = b[*i];
                    *i += 1;
                    if c == '}' {
                        return V::Obj(m);
                    }
                }
            }
            '"' => {
                *i += 1;
                let mut s = String::new();
                while b[*i] != '"' {
                    if b[*i] == '\\' {
                        *i += 1;
                        s.push(match b[*i] {
                            'n' => '\n',
                            't' => '\t',
                            'u' => {
                                let h: String = b[*i + 1..*i + 5].iter().collect();
                                *i += 4;
                                char::from_u32(u32::from_str_radix(&h, 16).unwrap()).unwrap()
                            }
                            c => c,
                        });
                    } else {
                        s.push(b[*i]);
                    }
                    *i += 1;
                }
                *i += 1;
                V::Str(s)
            }
            't' => {
                *i += 4;
                V::Bool(true)
            }
            'f' => {
                *i += 5;
                V::Bool(false)
            }
            'n' => {
                *i += 4;
                V::Null
            }
            _ => {
                let st = *i;
                while *i < b.len() && (b[*i].is_ascii_digit() || "+-.eE".contains(b[*i])) {
                    *i += 1;
                }
                V::Num(b[st..*i].iter().collect::<String>().parse().unwrap())
            }
        }
    }
}

/// path -> "status added removed" of a --files --json row
fn row(v: &serde_like::V, p: &str) -> String {
    v.arr()
        .iter()
        .find(|r| r.get("path").s() == p)
        .map(|r| format!("{} {} {}", r.get("status").s(), r.get("added").s(), r.get("removed").s()))
        .unwrap_or_else(|| "absent".into())
}

// ---------------------------------------------------------------------------

#[test]
fn agent_diff_uncommitted_files_json_and_one_path_agent_undo_file_puts_one_file_back_while_it_runs_and_redo_takes_it_back()
{
    let t = T::new();
    t.start("work");
    t.agent_works();
    fs::rename(t.p("home/code/proj/kept.txt"), t.p("home/code/proj/moved.txt")).unwrap();
    let r = t.run(&["agent", "diff", "work", "--files", "--json"]);
    assert_eq!(r.status, 0, "{}", r.all());
    let v = json(&r.out);
    assert_eq!(row(&v, "edited.txt"), "modified 1 0", "{}", r.out);
    assert_eq!(row(&v, "added.txt"), "added 1 0");
    assert_eq!(row(&v, "gone.txt"), "deleted 0 1");
    assert!(row(&v, "moved.txt").starts_with("renamed "), "{}", r.out);
    assert_eq!(row(&v, "build/out.o"), "absent");
    fs::write(t.p("home/code/proj/bin.dat"), b"\0\x01\x02").unwrap();
    let r = t.run(&["agent", "diff", "work", "--files", "--json", "--", "bin.dat"]);
    assert_eq!(r.out, "[{\"path\":\"bin.dat\",\"status\":\"added\",\"added\":null,\"removed\":null}]\n", "{}", r.all());
    let r = t.run(&["agent", "diff", "work", "--", "edited.txt"]);
    assert!(r.out.contains("+agent") && !r.out.contains("added.txt"), "{}", r.all());
    // against the last commit: the user's own uncommitted work shows too
    let r = t.run(&["agent", "diff", "work", "--uncommitted", "--", "untracked.txt"]);
    assert!(r.out.contains("+z") && r.out.contains("new file mode"), "{}", r.all());
    let r = t.run(&["agent", "diff", "work", "--uncommitted", "--", "edited.txt"]);
    assert!(r.out.contains("+agent") && !r.out.contains("new file mode"), "{}", r.all());
    let r = t.run(&["agent", "diff", "work", "--json"]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: 'agent diff' has --json output only with --files\n"));
    let r = t.run(&["agent", "diff", "work", "--files"]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: --files is for the Agents app; add --json\n"));
    // one file back, while the session runs
    let r = t.run(&["agent", "undo", "work", "--file", "edited.txt", "--dry-run"]);
    assert_eq!((r.status, r.out.as_str()), (0, "Puts back edited.txt as it was when the session started\n"), "{}", r.all());
    assert_eq!(t.r("edited.txt"), "two\nagent\n");
    let r = t.run(&["agent", "undo", "work", "--file", "edited.txt", "--yes"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert!(r.out.ends_with("done. pulsar agent undo work --redo takes it back\n"));
    assert_eq!((t.r("edited.txt").as_str(), t.r("added.txt").as_str()), ("two\n", "new\n"));
    let r = t.run(&["agent", "undo", "work", "--file", "deep/er/new.txt", "--yes"]);
    assert!(r.out.contains("Deletes deep/er/new.txt, made since"), "{}", r.all());
    assert!(!t.there("deep"));
    let r = t.run(&["agent", "undo", "work", "--file", "edited.txt", "--yes"]);
    assert_eq!(r.out, "nothing to do: edited.txt is as it was\n", "{}", r.all());
    let r = t.run(&["agent", "undo", "work", "--file", "untracked.txt", "--uncommitted", "--yes"]);
    assert!(r.out.starts_with("Deletes untracked.txt, made since at the last commit\n"), "{}", r.all());
    assert!(!t.there("untracked.txt"), "untracked.txt is no commit's");
    // --redo takes back the last of them
    t.live("work", false);
    let r = t.run(&["agent", "undo", "work", "--redo", "--yes"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert_eq!(t.r("untracked.txt"), "z\n");
    for f in ["/etc/passwd", "../x", "a/../../x", "build/out.o"] {
        let r = t.run(&["agent", "undo", "work", "--file", f, "--yes"]);
        assert_eq!(r.status, 1, "{f} accepted: {}", r.all());
    }
    assert!(t.there("build/out.o"));
    let r = t.run(&["agent", "undo", "work", "--uncommitted", "--yes"]);
    assert_eq!(r.err, "pulsar: --uncommitted and --last-turn go with --file <path>\n");
}

#[test]
fn agent_diff_undo_and_turn_snapshots_run_nothing_the_agent_could_plant_a_git_commondir_a_repository_inside_the_project_one_made_in_the_sessions_folder(
) {
    let mut t = T::new();
    let p = t.proj();
    // a repository inside the project, in the index (a gitlink)
    let emb = format!("{p}/emb");
    fs::create_dir_all(&emb).unwrap();
    t.git_in(&emb, &["init", "-q"], &[]);
    t.w("emb/e", "e\n");
    t.git_in(&emb, &["add", "-A"], &[]);
    t.git_in(&emb, &["commit", "-q", "-m", "e"], &[]);
    t.git(&["add", "-A"]);
    let start = t.start("work");
    t.record("insub", &format!("{p}/sub"), Some(&start), Some(&p));
    t.live("insub", true);
    // a .git/commondir pointing at a repository of the agent's
    fs::create_dir_all(t.p("theirs")).unwrap();
    fs::write(t.p("home/code/proj/.git/commondir"), format!("{}\n", t.s("theirs"))).unwrap();
    // and a repository the agent made in the session's folder, no commit yet
    fs::create_dir_all(format!("{p}/sub")).unwrap();
    t.git_in(&format!("{p}/sub"), &["init", "-q"], &[]);
    t.w("sub/s", "s\n");
    t.agent_works();
    t.w("emb/e", "f\n");
    // every call the front makes carries ugit's options, or the stand-in refuses it
    t.set("GIT_STANDIN_SAFE", "1");
    let r = t.run(&["agent", "diff", "work", "--files", "--json"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert_eq!(row(&json(&r.out), "sub/s"), "absent", "{}", r.out);
    let r = t.run(&["agent", "diff", "insub"]);
    assert_eq!(r.status, 0, "{}", r.all());
    t.live("work", false);
    t.live("insub", false);
    let r = t.run(&["agent", "undo", "work", "--dry-run"]);
    assert_eq!(r.status, 0, "{}", r.all());
    let r = t.run(&["agent", "undo", "work", "--file", "added.txt", "--yes"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert!(!t.there("added.txt"));
    // the repository named from the files, every time: the project's .git,
    // not sub's, not the commondir's
    let gd = format!("{p}/.git");
    let log = fs::read_to_string(t.p("git.log")).unwrap();
    let mut n = 0;
    for l in log.lines() {
        if l.contains("\"--show-toplevel\"") {
            continue;
        }
        n += 1;
        if l.contains("\"check-ignore\", \"--no-index\", \"-z\"") {
            // undo_ignored_then: a scratch tree, the repository by name
            assert!(l.contains(&format!("\"--git-dir={gd}\"")) && l.contains(&format!("\"GIT_COMMON_DIR\": \"{gd}\"")), "{l}");
            continue;
        }
        assert!(
            l.contains(&format!("\"GIT_DIR\": \"{gd}\""))
                && l.contains(&format!("\"GIT_COMMON_DIR\": \"{gd}\""))
                && l.contains(&format!("\"GIT_WORK_TREE\": \"{p}\""))
                && l.contains(&format!("\"args\": [\"-C\", \"{p}\", \"-c\", \"core.fsmonitor=false\"")),
            "{l}"
        );
    }
    assert!(n > 20, "{log}");
}

#[test]
fn agent_undo_file_never_a_folder_never_what_the_copy_taken_now_doesnt_hold_never_one_git_ignored_then_a_symlinked_folder_takes_nothing_outside(
) {
    let mut t = T::new();
    t.w(".gitignore", "build/\n.env\n");
    t.git(&["add", "-A"]);
    t.git(&["commit", "-q", "-m", "ign"]);
    t.w(".env", "secret\n");
    t.start("work");
    // edited.txt made a folder, with the user's ignored file in it
    fs::remove_file(t.p("home/code/proj/edited.txt")).unwrap();
    t.w("edited.txt/new", "n\n");
    t.w("edited.txt/.env", "k\n");
    let r = t.run(&["agent", "undo", "work", "--file", "edited.txt", "--yes"]);
    assert_eq!(
        (r.status, r.err.as_str()),
        (1, "pulsar: edited.txt is a folder now; undo it with pulsar agent undo work, not --file\n")
    );
    assert!(t.there("edited.txt/.env"));
    // the agent takes .env out of .gitignore: not "made since", not deleted
    t.w(".gitignore", "build/\n");
    let r = t.run(&["agent", "undo", "work", "--file", ".env", "--yes"]);
    assert_eq!(r.status, 1, "{}", r.all());
    assert_eq!(
        r.err,
        "pulsar: warning: command substitution: ignored null byte in input\npulsar: git ignored .env then, so it is not the snapshot's to delete; nothing changed\n"
    );
    assert_eq!(t.r(".env"), "secret\n");
    // too big for the copy taken now: left, not lost
    t.w("big.bin", &"\0".repeat(2048));
    t.set("PULSAR_UNDO_MAX_BYTES", "1024");
    let r = t.run(&["agent", "undo", "work", "--file", "big.bin", "--yes"]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: big.bin is there now, but too big for a copy to take back; nothing changed\n"));
    assert!(t.there("big.bin"));
    // a folder swapped for a link: what's through it is no file of the
    // project's (the copy holds the link), and stays
    t.set("PULSAR_UNDO_MAX_BYTES", "52428800");
    fs::create_dir_all(t.p("outside")).unwrap();
    fs::write(t.p("outside/x"), "keep").unwrap();
    std::os::unix::fs::symlink(t.p("outside"), t.p("home/code/proj/lnk")).unwrap();
    let r = t.run(&["agent", "undo", "work", "--file", "lnk/x", "--yes"]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: lnk/x is there now, but too big for a copy to take back; nothing changed\n"));
    assert_eq!(fs::read_to_string(t.p("outside/x")).unwrap(), "keep");
}

#[test]
fn agent_undo_a_file_the_agent_made_a_folder_of_comes_back_once_the_folders_contents_all_made_since_go() {
    let t = T::new();
    t.start("work");
    fs::remove_file(t.p("home/code/proj/edited.txt")).unwrap();
    t.w("edited.txt/in/new", "n\n");
    t.live("work", false);
    let r = t.run(&["agent", "undo", "work", "--yes"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert_eq!(t.r("edited.txt"), "two\n", "{}", r.all());
    assert!(r.out.contains("  ~ edited.txt\n  - edited.txt/in/new\n"), "{}", r.out);
}

#[test]
fn agent_undo_restores_recreates_and_deletes_what_the_agent_did_ignored_files_and_commits_stay_redo_takes_it_back() {
    let t = T::new();
    t.start("work");
    t.agent_works();
    t.git(&["commit", "-q", "--allow-empty", "-m", "the agent's"]);
    let r = t.run(&["agent", "undo", "work"]);
    assert_eq!(
        (r.status, r.err.as_str()),
        (1, "pulsar: work is running, and its agent could write again mid-undo; end it first (pulsar agent sessions --kill work)\n")
    );
    t.live("work", false);
    let r = t.run(&["agent", "undo", "work"]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: add --yes to do it without a terminal to ask on\n"), "{}", r.all());
    assert!(t.there("added.txt"));
    let r = t.run(&["agent", "undo", "work", "--dry-run"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert!(r.out.starts_with("Puts ~/code/proj back, as of 2026-") || r.out.starts_with("Puts ~/code/proj back, as of "), "{}", r.out);
    assert!(r.out.contains("  deletes 2 file(s) made since\n"), "{}", r.out);
    assert!(t.there("added.txt"));
    assert!(t.refs("refs/pulsar/undone/").is_empty());
    let r = t.run(&["agent", "undo", "work", "--yes"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert!(r.out.contains("  restores 4 file(s)\n"), "{}", r.out);
    assert!(r.out.contains("  deletes 2 file(s) made since\n"));
    assert!(r.out.contains("  commits made since stay on the branch (1; git log "), "{}", r.out);
    assert!(r.out.ends_with("  files git ignores are left as they are\ndone. pulsar agent undo work --redo takes it back\n"));
    assert_eq!(t.r("edited.txt"), "two\n");
    assert_eq!(t.r("gone.txt"), "three\n");
    assert_eq!(t.r("[a]"), "x\n");
    assert_eq!(t.r("untracked.txt"), "mine\n");
    assert!(!t.there("added.txt") && !t.there("deep"));
    assert!(t.there("build/out.o"));
    assert_eq!(t.refs("refs/pulsar/undone/work/").len(), 1);
    let r = t.run(&["agent", "undo", "work", "--redo", "--yes"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert!(r.out.ends_with("done: the undo is taken back\n"), "{}", r.out);
    assert_eq!(t.r("edited.txt"), "two\nagent\n");
    assert!(!t.there("gone.txt"));
    assert!(t.there("added.txt") && t.there("deep/er/new.txt"));
    assert_eq!(t.r("untracked.txt"), "z\n");
    let r = t.run(&["agent", "undo", "work", "--redo", "--yes"]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: there is no undo of work to take back\n"));
}

#[test]
fn agent_undo_redo_dry_run_lists_what_redo_does_files_it_leaves_included_and_changes_nothing() {
    let t = T::new();
    t.w("notes.txt", "v1\n");
    t.start("work");
    t.live("work", false);
    t.agent_works();
    let r = t.run(&["agent", "undo", "work", "--yes"]);
    assert_eq!(r.status, 0, "{}", r.all());
    t.w(".gitignore", "build/\nnotes.txt\n");
    t.w("notes.txt", "v3\n");
    let r = t.run(&["agent", "undo", "work", "--redo", "--dry-run"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert!(r.out.starts_with("Takes back the undo, as of "), "{}", r.out);
    assert!(r.out.contains("  ! notes.txt  (git ignores it now)\n"), "{}", r.out);
    assert!(!t.there("added.txt"));
    assert_eq!(t.r("notes.txt"), "v3\n");
    assert_eq!(t.refs("refs/pulsar/undone/work/").len(), 1);
}

#[test]
fn agent_undo_names_with_glob_or_pathspec_characters_are_restored_as_themselves() {
    let t = T::new();
    t.w(":(top)odd", "odd\n");
    t.start("work");
    fs::remove_file(t.p("home/code/proj/[a]")).unwrap();
    fs::remove_file(t.p("home/code/proj/:(top)odd")).unwrap();
    t.w("a", "agent\n");
    t.live("work", false);
    let r = t.run(&["agent", "undo", "work", "--yes"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert_eq!((t.r("[a]").as_str(), t.r("a").as_str(), t.r(":(top)odd").as_str()), ("x\n", "y\n", "odd\n"));
    let log = fs::read_to_string(t.p("git.log")).unwrap();
    assert!(log.lines().any(|l| l.contains("\"restore\"") && l.contains("\"GIT_LITERAL_PATHSPECS\": \"1\"")), "{log}");
}

#[test]
fn agent_undo_back_to_the_sessions_start_however_often_it_restarted_the_start_is_never_pruned_new_starts_over() {
    let t = T::new();
    t.w("counter.txt", "0\n");
    t.start("work");
    t.live("work", false);
    for i in 1..=2 {
        t.w("counter.txt", &format!("{i}\n"));
        t.snap("undo", "work", "restarted");
    }
    let r = t.run(&["agent", "undo", "work", "--list"]);
    let l: Vec<&str> = r.out.lines().collect();
    assert_eq!(l.len(), 3, "{}", r.all());
    assert!(l[0].starts_with("  1  ") && l[0].contains("  pulsar: work restarted "), "{}", r.out);
    assert!(l[1].starts_with("  2  ") && l[1].contains("  pulsar: work restarted "), "{}", r.out);
    assert!(l[2].starts_with("  3  ") && l[2].ends_with("  pulsar: work started 2026-12-03 10:00  <- the session's start, where undo goes"), "{}", r.out);
    assert!(!l[0].contains("<-") && !l[1].contains("<-"));
    t.w("counter.txt", "later\n");
    let r = t.run(&["agent", "undo", "work", "--to", "2", "--yes"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert_eq!(t.r("counter.txt"), "1\n");
    let r = t.run(&["agent", "undo", "work", "--yes"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert_eq!(t.r("counter.txt"), "0\n");
    let r = t.run(&["agent", "undo", "work", "--to", "4"]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: there are 3 snapshots of work (pulsar agent undo work --list)\n"));
    // --to as bash reads it: a number past 64 bits is no number; 00 is the last
    let r = t.run(&["agent", "undo", "work", "--to", "99999999999999999999"]);
    assert_eq!(
        r.err,
        "pulsar: [: 99999999999999999999: integer expected\npulsar: there are 3 snapshots of work (pulsar agent undo work --list)\n"
    );
    t.w("counter.txt", "x\n");
    let r = t.run(&["agent", "undo", "work", "--to", "00", "--yes"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert_eq!(t.r("counter.txt"), "0\n");
    for bad in ["0", "x", "-1", "1a"] {
        let r = t.run(&["agent", "undo", "work", "--to", bad]);
        assert_eq!(r.err, "pulsar: --to wants a number from --list\n", "{bad}");
    }
}

#[test]
fn agent_undo_list_json_newest_first_numbered_as_to_takes_them_the_start_marked_json_only_with_list() {
    let t = T::new();
    t.start("work");
    t.live("work", false);
    t.snap("undo", "work", "restarted");
    let r = t.run(&["agent", "undo", "work", "--list", "--json"]);
    assert_eq!(r.status, 0, "{}", r.all());
    let v = json(&r.out);
    let a = v.arr();
    assert_eq!(a.len(), 2, "{}", r.out);
    assert_eq!((a[0].get("n").s(), a[1].get("n").s()), ("1".into(), "2".into()));
    assert_eq!((a[0].get("start").s(), a[1].get("start").s()), ("false".into(), "true".into()));
    assert!(a[0].get("subject").s().starts_with("pulsar: work restarted "));
    assert!(a[1].get("subject").s().starts_with("pulsar: work started "));
    assert!(matches!(a[1].get("time"), serde_like::V::Num(_)));
    let r = t.run(&["agent", "undo", "work", "--json", "--dry-run"]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: 'agent undo' has --json output only with --list\n"));
}

#[test]
fn agent_diff_last_turn_the_turn_that_ended_last_while_it_waits_the_one_under_way_while_it_works_undo_file_goes_back_to_before_it(
) {
    let t = T::new();
    t.start("work");
    t.agent_works();
    t.snap("turn", "work", "turn ended");
    t.alert("work", Some("Stop"));
    // only one turn: the last turn is everything since the session started
    let r = t.run(&["agent", "diff", "work", "--last-turn", "--files", "--json"]);
    assert_eq!(r.status, 0, "{}", r.all());
    let mut ps: Vec<String> = json(&r.out).arr().iter().map(|x| x.get("path").s()).collect();
    ps.sort();
    assert_eq!(ps.join(" "), "[a] added.txt deep/er/new.txt edited.txt gone.txt untracked.txt", "{}", r.out);
    // the second turn
    t.w("edited.txt", "two\nagent\nturn two\n");
    t.w("two.txt", "t\n");
    t.snap("turn", "work", "turn ended");
    let r = t.run(&["agent", "diff", "work", "--last-turn", "--files", "--json"]);
    assert_eq!(
        r.out,
        "[{\"path\":\"edited.txt\",\"status\":\"modified\",\"added\":1,\"removed\":0},{\"path\":\"two.txt\",\"status\":\"added\",\"added\":1,\"removed\":0}]\n",
        "{}",
        r.all()
    );
    // working again (a prompt sent): the turn under way, nothing yet, then its first change
    t.alert("work", None);
    let _ = fs::remove_file(t.p("tmux.calls"));
    let r = t.run(&["agent", "diff", "work", "--last-turn", "--files", "--json"]);
    assert_eq!(r.out, "[]\n", "working, before any change: {}", r.all());
    // the tmux calls bash makes: has-session, its alert, has-session again
    let calls = fs::read_to_string(t.p("tmux.calls")).unwrap();
    assert_eq!(
        calls,
        "-L\npulsar-agents\nhas-session\n-t\n=work\n---\n-L\npulsar-agents\nshow-options\n-v\n-t\n=work:\n@pulsar-alert\n---\n-L\npulsar-agents\nhas-session\n-t\n=work\n---\n"
    );
    t.w("three.txt", "three\n");
    let r = t.run(&["agent", "diff", "work", "--last-turn", "--files", "--json"]);
    assert_eq!(json(&r.out).arr().iter().map(|x| x.get("path").s()).collect::<Vec<_>>(), vec!["three.txt"], "{}", r.out);
    // back at its prompt: a file back as it was before the last turn
    t.alert("work", Some("Stop"));
    let r = t.run(&["agent", "undo", "work", "--file", "edited.txt", "--last-turn", "--yes"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert!(r.out.contains("as it was before the agent's last turn"), "{}", r.out);
    assert_eq!(t.r("edited.txt"), "two\nagent\n");
    let r = t.run(&["agent", "diff", "work", "--last-turn", "--uncommitted"]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: --uncommitted or --last-turn, not both\n"));
    let r = t.run(&["agent", "undo", "work", "--last-turn", "--yes"]);
    assert_eq!(r.status, 1);
}

#[test]
fn agent_diff_what_changed_since_the_session_started_untracked_files_too_while_it_runs_without_touching_the_index() {
    let t = T::new();
    t.start("work");
    let index = fs::read(t.p("home/code/proj/.git/index")).unwrap();
    let r = t.run(&["agent", "diff", "work"]);
    assert_eq!((r.status, r.out.as_str()), (0, ""), "{}", r.all());
    t.agent_works();
    let r = t.run(&["agent", "diff", "work"]);
    assert_eq!(r.status, 0, "{}", r.all());
    for want in ["diff --git a/edited.txt b/edited.txt", "+agent", "diff --git a/added.txt b/added.txt", "deleted file mode"] {
        assert!(r.out.contains(want), "{want}: {}", r.out);
    }
    assert!(r.out.contains("-mine") && r.out.contains("+z"));
    assert!(!r.out.contains("build/out.o"), "{}", r.out);
    let r = t.run(&["agent", "diff", "work", "--stat"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert!(r.out.lines().last().unwrap().contains("files changed"), "{}", r.out);
    assert_eq!(fs::read(t.p("home/code/proj/.git/index")).unwrap(), index);
    assert_eq!(fs::read_dir(t.p("tmp")).unwrap().count(), 0, "left in TMPDIR");
    // against the start, not a later restart
    t.snap("undo", "work", "restarted");
    let r = t.run(&["agent", "diff", "work"]);
    assert!(r.out.contains("+agent"), "{}", r.out);
    let r = t.run(&["agent", "diff", "nope"]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: no session called nope (pulsar agent sessions)\n"));
}

#[test]
fn agent_undo_a_session_from_before_its_start_was_named_keeps_its_oldest_snapshot_as_the_start() {
    let t = T::new();
    t.w("counter.txt", "0\n");
    t.start("work");
    t.live("work", false);
    t.w("counter.txt", "1\n");
    t.snap("undo", "work", "restarted");
    let p = t.proj();
    t.record("work", &p, None, Some(&p));
    t.w("counter.txt", "2\n");
    let r = t.run(&["agent", "undo", "work", "--dry-run"]);
    assert!(
        r.err.contains("note: the snapshot of when work started is not kept; this goes back to the oldest one there is\n"),
        "{}",
        r.all()
    );
    let r = t.run(&["agent", "undo", "work", "--yes"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert_eq!(t.r("counter.txt"), "0\n");
}

#[test]
fn agent_undo_a_file_git_ignored_at_the_start_stays_even_once_the_agent_un_ignores_it() {
    let t = T::new();
    t.w(".gitignore", "build/\n.env\n");
    t.git(&["add", "-A"]);
    t.git(&["commit", "-q", "-m", "ignore .env"]);
    t.w(".env", "SECRET=1\n");
    t.start("work");
    t.live("work", false);
    t.w(".gitignore", "build/\n"); // the agent un-ignores it
    t.w("edited.txt", "two\nagent\n");
    let r = t.run(&["agent", "undo", "work", "--yes"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert_eq!(t.r(".env"), "SECRET=1\n");
    assert_eq!(t.r(".gitignore"), "build/\n.env\n");
    assert_eq!(t.r("edited.txt"), "two\n");
    assert!(r.out.contains("restores 2 file(s)") && !r.out.contains("deletes"), "{}", r.out);
    assert!(
        r.out.contains("\n  leaves 1 file(s) as they are:\n  ! .env  (git ignored it then, and it is not the snapshot's to delete)\n"),
        "{}",
        r.out
    );
    let r = t.run(&["agent", "undo", "work", "--redo", "--yes"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert_eq!((t.r(".env").as_str(), t.r(".gitignore").as_str()), ("SECRET=1\n", "build/\n"));
}

#[test]
fn agent_undo_a_file_git_ignores_now_is_never_written_over_or_made_again_and_redo_cannot_lose_it() {
    let t = T::new();
    t.w("notes.txt", "v1\n");
    t.w("dropped.txt", "old\n");
    t.start("work");
    t.live("work", false);
    t.w(".gitignore", "build/\nnotes.txt\ndropped.txt\n");
    t.w("notes.txt", "v2\n");
    fs::remove_file(t.p("home/code/proj/dropped.txt")).unwrap();
    let r = t.run(&["agent", "undo", "work", "--yes"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert_eq!(t.r("notes.txt"), "v2\n");
    assert!(!t.there("dropped.txt"));
    assert_eq!(t.r(".gitignore"), "build/\n");
    assert!(
        r.out.contains("\n  leaves 2 file(s) as they are:\n  ! dropped.txt  (git ignores it now)\n  ! notes.txt  (git ignores it now)\n"),
        "{}",
        r.out
    );
    let r = t.run(&["agent", "undo", "work", "--redo", "--yes"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert_eq!(t.r("notes.txt"), "v2\n");
    assert_eq!(t.r(".gitignore"), "build/\nnotes.txt\ndropped.txt\n");
}

#[test]
fn agent_undo_a_file_grown_over_the_size_limit_since_is_left_as_it_is_and_redo_cannot_lose_it() {
    let mut t = T::new();
    t.w("grows.bin", "small\n");
    t.start("work");
    t.live("work", false);
    t.set("PULSAR_UNDO_MAX_BYTES", "10");
    t.w("grows.bin", &"\0".repeat(100));
    t.w("edited.txt", "two\nagent\n");
    let r = t.run(&["agent", "undo", "work", "--yes"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert_eq!(t.r("grows.bin").len(), 100);
    assert_eq!(t.r("edited.txt"), "two\n");
    assert!(r.out.contains("\n  ! grows.bin  (over 0 MB now, too big to keep a copy of to take back)\n"), "{}", r.out);
    let r = t.run(&["agent", "undo", "work", "--redo", "--yes"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert_eq!(t.r("grows.bin").len(), 100);
    assert_eq!(t.r("edited.txt"), "two\nagent\n");
}

#[test]
fn agent_undo_refused_while_another_session_runs_in_the_same_checkout_one_in_its_own_worktree_is_no_bar() {
    let t = T::new();
    t.start("work");
    t.live("work", false);
    t.agent_works();
    let p = t.proj();
    fs::create_dir_all(format!("{p}/sub")).unwrap();
    t.record("other", &format!("{p}/sub"), None, Some(&p));
    t.live("other", true);
    t.live("mine", true); // one started by hand, with no record
    t.live("other~app1", true); // the Agents app's view of one
    let r = t.run(&["agent", "undo", "work", "--yes"]);
    assert_eq!(r.status, 1);
    assert_eq!(
        r.err,
        "pulsar: other is running in this checkout (~/code/proj), and its agent could write here mid-undo; end it first (pulsar agent sessions --kill other)\n"
    );
    assert!(t.there("added.txt"));
    assert!(t.refs("refs/pulsar/undone/").is_empty());
    t.live("other", false);
    let wt = format!("{p}/.worktrees/wt");
    fs::create_dir_all(&wt).unwrap();
    t.record("wt", &wt, None, Some(&wt));
    t.live("wt", true);
    let r = t.run(&["agent", "undo", "work", "--yes"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert!(!t.there("added.txt"));
}

#[test]
fn agent_undo_an_untracked_file_over_the_size_limit_is_left_out_and_named() {
    let mut t = T::new();
    t.start("work");
    t.live("work", false);
    t.set("PULSAR_UNDO_MAX_BYTES", "10");
    t.w("big.bin", &"\0".repeat(100));
    t.w("edited.txt", "two\nagent\n");
    let r = t.run(&["agent", "undo", "work", "--yes"]);
    assert_eq!(r.status, 0, "{}", r.all());
    let undone = &t.refs("refs/pulsar/undone/work/")[0];
    let msg = t.git(&["log", "-1", "--format=%B", undone]);
    assert!(msg.ends_with("\n\nNot in it (untracked, over 0 MB):\nbig.bin"), "{msg}");
    let mut c = Command::new(t.p("stub/git"));
    c.args(["cat-file", "-t", &format!("{undone}:big.bin")]).current_dir(t.proj()).env_clear();
    c.env("PATH", t.s("tools")).env("GIT_STANDIN_QUIET", "1").stderr(Stdio::null());
    assert!(!c.status().unwrap().success(), "big.bin is in the snapshot");
    assert_eq!(t.git(&["cat-file", "-t", &format!("{undone}:untracked.txt")]), "blob");
    assert!(t.there("big.bin"));
}

#[test]
fn agent_undo_nothing_to_go_back_to_outside_git() {
    let t = T::new();
    fs::create_dir_all(t.p("home/plain")).unwrap();
    t.record("plain", &t.s("home/plain"), None, None);
    let r = t.run(&["agent", "undo", "plain"]);
    assert_eq!(
        (r.status, r.err.clone()),
        (1, format!("pulsar: {} is not in a git repository; there is nothing to undo to\n", t.s("home/plain")))
    );
    let r = t.run(&["agent", "diff", "plain"]);
    assert_eq!(r.err, format!("pulsar: {} is not in a git repository; there is nothing to compare with\n", t.s("home/plain")));
    // a record that names a folder since gone
    t.record("gone", &t.s("home/nowhere"), None, None);
    let r = t.run(&["agent", "undo", "gone"]);
    assert_eq!(r.err, format!("pulsar: gone ran in {}, which is gone\n", t.s("home/nowhere")));
    // a session that has no snapshot yet
    let p = t.proj();
    t.record("fresh", &p, None, Some(&p));
    let r = t.run(&["agent", "undo", "fresh"]);
    assert_eq!(r.err, "pulsar: no snapshot of fresh yet: one is taken each time the session starts\n");
    let r = t.run(&["agent", "diff", "fresh"]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: no snapshot of fresh yet: one is taken each time the session starts\n"));
}

#[test]
fn agent_undo_and_diff_usage_and_the_words_they_refuse() {
    let t = T::new();
    let r = t.run(&["agent", "undo", "--help"]);
    assert_eq!(
        (r.status, r.out.as_str()),
        (0, "usage: pulsar agent undo <session> [--list | --to <n> | --redo | --file <path> [--uncommitted | --last-turn]] [--yes | --dry-run]\n")
    );
    let r = t.run(&["agent", "diff", "-h"]);
    assert_eq!(r.out, "usage: pulsar agent diff <session> [--uncommitted | --last-turn] [--stat | --files --json] [-- <path>]\n");
    let usage = "pulsar: usage: pulsar agent undo <session> [--list | --to <n> | --redo] [--yes | --dry-run]\n";
    for (a, e) in [
        (vec![], usage.to_string()),
        (vec!["a/b"], usage.to_string()),
        (vec!["a", "b"], "pulsar: one session at a time\n".to_string()),
        (vec!["a", "--nope"], "pulsar: unknown option: --nope (pulsar agent undo <session> [--list | --to <n> | --redo] [--yes | --dry-run])\n".into()),
        (vec!["a", "--to"], "pulsar: --to wants a number from --list\n".into()),
        (vec!["a", "--file"], "pulsar: --file wants a path in the project\n".into()),
        (vec!["a", "--uncommitted", "--last-turn"], "pulsar: --uncommitted or --last-turn, not both\n".into()),
        (vec!["nope"], "pulsar: no session called nope (pulsar agent sessions)\n".into()),
    ] {
        let mut args = vec!["agent", "undo"];
        args.extend(a.iter());
        let r = t.run(&args);
        assert_eq!((r.status, r.err.clone()), (1, e), "{a:?}");
    }
    t.start("work");
    let r = t.run(&["agent", "undo", "work", "--file", "x", "--list"]);
    assert_eq!(r.err, "pulsar: --file goes alone (with --uncommitted or --last-turn, --yes or --dry-run)\n");
    let r = t.run(&["agent", "undo", "work", "--file", "/x"]);
    assert_eq!(r.err, "pulsar: --file wants a path inside the project, as agent diff names it\n");
    let r = t.run(&["agent", "diff", "work", "--", "a", "b"]);
    assert_eq!(r.err, "pulsar: one path after --\n");
    let r = t.run(&["agent", "diff", "work", "--bogus"]);
    assert_eq!(
        r.err,
        "pulsar: unknown option: --bogus (usage: pulsar agent diff <session> [--uncommitted | --last-turn] [--stat | --files --json] [-- <path>])\n"
    );
    let r = t.run(&["agent", "diff", "w/x"]);
    assert_eq!(r.err, "pulsar: usage: pulsar agent diff <session> [--uncommitted | --last-turn] [--stat | --files --json] [-- <path>]\n");
    // --json is read anywhere on the line, a --file's value is the file's
    let r = t.run(&["--json", "agent", "undo", "work", "--list"]);
    assert_eq!(r.status, 0, "{}", r.all());
    // nothing to do
    t.live("work", false);
    let r = t.run(&["agent", "undo", "work", "--dry-run"]);
    assert!(r.out.starts_with("nothing to do: the files are as they were "), "{}", r.all());
    // undo and diff refuse root
    if root() {
        let mut t2 = T::new();
        t2.as_user = false;
        for (c, w) in [("undo", "agent undo"), ("diff", "agent diff")] {
            let r = t2.run(&["agent", c, "x"]);
            assert_eq!((r.status, r.err.clone()), (1, format!("pulsar: '{w}' configures your session, so run it without sudo\n")));
        }
    }
}

// ---------------------------------------------------------------------------
// the bash's own reading of numbers, and what it blames (checked against
// bash 5.3)
// ---------------------------------------------------------------------------

#[test]
fn agent_undo_a_commit_count_git_could_not_give_stops_the_run_before_anything_changes() {
    let t = T::new();
    t.start("work");
    t.agent_works();
    t.git(&["commit", "-q", "--allow-empty", "-m", "the agent's"]);
    t.live("work", false);
    // git fails at rev-list --count: printf's %d of nothing prints 0, says
    // "invalid number" and returns 1, which ends bash's run (errexit)
    let real = t.p("stub/git-real");
    fs::rename(t.p("stub/git"), &real).unwrap();
    write_exe(
        &t.p("stub/git"),
        &format!("#!/bin/sh\nfor a in \"$@\"; do [ \"$a\" = rev-list ] && exit 128; done\nexec {} \"$@\"\n", real.display()),
    );
    t.git(&["rev-parse", "HEAD"]); // its first exec (see git_in)
    for args in [&["agent", "undo", "work", "--yes"][..], &["agent", "undo", "work", "--dry-run"]] {
        let r = t.run(args);
        assert_eq!(r.status, 1, "{args:?}: {}", r.all());
        assert_eq!(r.err, "pulsar: printf: : invalid number\n", "{args:?}");
        assert!(r.out.contains("  deletes 2 file(s) made since\n"), "{}", r.out);
        assert!(r.out.ends_with("..HEAD)\n") && r.out.contains("  commits made since stay on the branch (0; git log "), "{}", r.out);
    }
    // nothing was touched: no undo recorded, nothing deleted or put back
    assert!(t.refs("refs/pulsar/undone/").is_empty());
    assert!(t.there("added.txt") && t.there("deep/er/new.txt"));
    assert_eq!(t.r("edited.txt"), "two\nagent\n");
    assert!(!t.there("gone.txt"));
    assert!(!t.read_log("git.log").contains("\"restore\""));
}

#[test]
fn agent_undo_a_size_limit_padded_with_any_space_tests_skip_is_still_a_number() {
    for v in ["52428800\r", "\x0b52428800", "52428800\x0c"] {
        let mut t = T::new();
        t.start("work");
        t.live("work", false);
        t.w("edited.txt", "two\nagent\n");
        t.set("PULSAR_UNDO_MAX_BYTES", v);
        let r = t.run(&["agent", "undo", "work", "--yes"]);
        assert_eq!((r.status, r.err.as_str()), (0, ""), "{v:?}: {}", r.all());
        // the untracked file is in the copy taken before the undo
        let undone = &t.refs("refs/pulsar/undone/work/")[0];
        assert_eq!(t.git(&["cat-file", "-t", &format!("{undone}:untracked.txt")]), "blob", "{v:?}");
    }
}

#[test]
fn agent_undo_a_size_limit_past_64_bits_is_bash_arithmetic_in_the_snapshots_note() {
    let mut t = T::new();
    t.start("work");
    t.live("work", false);
    t.w("edited.txt", "two\nagent\n");
    // too big for test, which says so for each untracked file and keeps none;
    // the note's $((... / 1048576)) wraps it around 64 bits
    t.set("PULSAR_UNDO_MAX_BYTES", "99999999999999999999");
    let r = t.run(&["agent", "undo", "work", "--yes"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert!(r.err.contains("pulsar: [: 99999999999999999999: integer expected\n"), "{}", r.err);
    let undone = &t.refs("refs/pulsar/undone/work/")[0];
    let msg = t.git(&["log", "-1", "--format=%B", undone]);
    assert!(msg.contains("\n\nNot in it (untracked, over 7406501418544 MB):\n"), "{msg}");
}

#[test]
fn agent_undo_a_missing_find_is_finds_to_report_not_cds() {
    let t = T::new();
    t.start("work");
    fs::remove_file(t.p("home/code/proj/edited.txt")).unwrap();
    t.w("edited.txt/in/new", "n\n");
    t.live("work", false);
    let _ = fs::remove_file(t.p("tools/find"));
    let r = t.run(&["agent", "undo", "work", "--dry-run"]);
    assert_eq!(r.status, 0, "{}", r.all());
    assert_eq!(r.err, "pulsar: find: command not found\n");
}

#[test]
fn agent_diff_a_path_that_isnt_utf_8_reaches_git_as_its_bytes() {
    use std::os::unix::ffi::OsStrExt;
    let t = T::new();
    t.start("work");
    let mut c = t.cmd(&["agent", "diff", "work", "--"]);
    c.arg(std::ffi::OsStr::from_bytes(b"bad\xff"));
    let o = c.stdin(Stdio::null()).output().unwrap();
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    // the stand-in logs its arguments as Python reads them: the byte \xff
    // is \udcff, where U+FFFD would be �
    let log = t.read_log("git.log");
    assert!(log.contains("\"bad\\udcff\""), "{log}");
    assert!(!log.contains("\\ufffd"), "{log}");
}

#[test]
fn agent_undo_a_size_limit_bash_cannot_divide_stops_the_undo_before_anything_changes() {
    let mut t = T::new();
    t.start("work");
    t.live("work", false);
    t.agent_works();
    t.w("big.bin", &"x".repeat(100));
    // [ 100 -le 08 ] reads eight, so big.bin is left out and named; the
    // note's $((08 / 1048576)) is no number, which ends `$(undo_tree ...)`
    t.set("PULSAR_UNDO_MAX_BYTES", "08");
    let r = t.run(&["agent", "undo", "work", "--yes"]);
    assert_eq!(
        (r.status, r.err.as_str()),
        (1, "pulsar: 08: value too great for base (error token is \"08\")\npulsar: git could not read the files as they are now\n"),
        "{}",
        r.all()
    );
    assert!(t.refs("refs/pulsar/undone/").is_empty());
    assert!(t.there("added.txt") && t.there("big.bin"));
    assert_eq!(t.r("edited.txt"), "two\nagent\n");
}

#[test]
fn agent_undo_a_file_it_cannot_delete_is_named_and_the_undo_says_it_did_not_finish() {
    // undo_unlink (safe_fs unlink) says which file and why, and its failure
    // is the undo's: the state before it is named, never "done"
    let t = T::new();
    t.start("work");
    t.agent_works();
    t.live("work", false);
    t.own();
    let locked = t.p("home/code/proj/deep/er");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();
    let r = t.run(&["agent", "undo", "work", "--yes"]);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(r.status, 1, "{}", r.all());
    assert!(
        r.err.starts_with(
            "could not delete deep/er/new.txt: Permission denied\npulsar: git could not restore every file; the state before this is "
        ),
        "{}",
        r.err
    );
    assert!(!r.out.contains("done."), "{}", r.out);
    assert!(t.there("deep/er/new.txt"));
    // the rest was done: the agent's other new file is gone
    assert!(!t.there("added.txt"));
}
