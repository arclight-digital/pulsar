// What tests/pulsar.bats gave each of its cases (its setup(), front_only,
// `run`, and the stand-in helpers the cases 301 on use), for the ones
// ported to tests/pulsar_2.rs.
//
// Each case gets a folder of its own (BATS_TEST_TMPDIR) and runs its
// programs with a PATH of its own: the case's stand-ins, then a folder of
// links to exactly the harmless tools the cases use (no systemctl, flatpak,
// rpm-ostree, podman or the like), never /usr/bin or /bin themselves. A
// program a case needs and the list lacks is "command not found", not the
// host's. Every child runs with RLIMIT_CORE 0.
#![allow(dead_code)]

use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

/// The tools a case's programs may run, linked from where the system keeps
/// them: the shell and text tools the CLI's bash and the cases use.
const TOOLS: &[&str] = &[
    "bash", "sh", "env", "cat", "sed", "awk", "gawk", "grep", "tr", "cut", "sort", "uniq", "head", "tail", "mkdir",
    "rm", "rmdir", "ln", "cp", "mv", "dirname", "basename", "readlink", "realpath", "printf", "echo", "date", "id",
    "stat", "timeout", "python3", "jq", "git", "sha256sum", "find", "wc", "mktemp", "chmod", "touch", "sleep",
    "uname", "hostname", "od", "paste", "cmp", "ls", "xargs", "flock", "test", "true", "false", "tee", "mkfifo", "tar", "gzip", "sha512sum", "pgrep", "tty", "logname", "nice", "ionice",
    "seq", "comm", "diff", "file", "nproc", "whoami", "getent", "kill", "ps", "base64", "md5sum", "tac", "fold",
    "expr", "du", "df", "sync", "nl", "column", "iconv", "numfmt", "setsid", "nohup",
];

static SEQ: AtomicUsize = AtomicUsize::new(0);

/// `run`'s result: the exit status and stdout and stderr together, with
/// trailing newlines dropped, as bats keeps them.
pub struct Out {
    pub status: i32,
    pub output: String,
}

pub struct Ctx {
    /// BATS_TEST_TMPDIR
    pub tmp: PathBuf,
    /// BATS_TEST_DIRNAME: the checkout's tests/
    pub dir: PathBuf,
    /// the checkout
    pub root: PathBuf,
    /// PULSAR_SRC: the bash entry, cli/pulsar
    pub src: PathBuf,
    /// PULSAR: the CLI the suite runs (PULSAR_CLI, else the bash)
    pub pulsar: PathBuf,
    /// FRONT: PULSAR_CLI when set
    pub front: Option<PathBuf>,
    /// PULSAR_TEXT: the CLI's whole text, entry and parts
    pub text: PathBuf,
    /// the links to the harmless tools
    pub tools: PathBuf,
    /// stand-ins a case puts first on its PATH
    pub stub: PathBuf,
    env: Vec<(String, String)>,
    unset: Vec<String>,
    /// the folder the case's programs start in (its `cd`)
    pub cwd: Option<PathBuf>,
    /// what the case's environment helpers set up, by the bats names
    pub v: std::collections::HashMap<&'static str, PathBuf>,
    /// a runtime folder outside the case's folder (a socket's path must
    /// fit in 108 bytes), removed with it
    runtime: Option<PathBuf>,
}

impl Drop for Ctx {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.tmp);
        if let Some(r) = &self.runtime {
            let _ = std::fs::remove_dir_all(r);
        }
    }
}

pub fn write(p: impl AsRef<Path>, s: &str) {
    let p = p.as_ref();
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).unwrap();
    }
    std::fs::write(p, s).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
}

pub fn write_exec(p: impl AsRef<Path>, s: &str) {
    write(&p, s);
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

pub fn read(p: impl AsRef<Path>) -> String {
    std::fs::read_to_string(p.as_ref()).unwrap_or_else(|e| panic!("{}: {e}", p.as_ref().display()))
}

pub fn exists(p: impl AsRef<Path>) -> bool {
    std::fs::symlink_metadata(p).is_ok()
}

pub fn is_link(p: impl AsRef<Path>) -> bool {
    std::fs::symlink_metadata(p).map(|m| m.file_type().is_symlink()).unwrap_or(false)
}

pub fn mkdir(p: impl AsRef<Path>) {
    std::fs::create_dir_all(p).unwrap();
}

pub fn symlink(target: impl AsRef<Path>, link: impl AsRef<Path>) {
    std::os::unix::fs::symlink(target, link).unwrap();
}

/// The files of a folder whose names end with `ext`, sorted, as a glob
/// gives them.
pub fn glob(dir: impl AsRef<Path>, ext: &str) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir.as_ref())
        .map(|r| r.filter_map(|e| e.ok()).map(|e| e.path()).collect())
        .unwrap_or_default();
    v.retain(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.ends_with(ext)));
    v.sort();
    v
}

/// A line of the file equal to `line` (grep -qx).
pub fn has_line(text: &str, line: &str) -> bool {
    text.lines().any(|l| l == line)
}

impl Ctx {
    /// setup(): the case's folder, the manifest, doctor's df stand-in, the
    /// CLI's text, and the variables the CLI must not see from the
    /// environment the suite runs in.
    pub fn setup() -> Ctx {
        let root = pulsar_tests::repo();
        let dir = root.join("tests");
        let n = SEQ.fetch_add(1, Ordering::SeqCst);
        let tmp = std::env::temp_dir().join(format!("pulsar-tests-2-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        mkdir(&tmp);
        let tmp = std::fs::canonicalize(tmp).unwrap();
        // PULSAR_CLI: the CLI these cases run, a build of rust/pulsar-cli.
        // There is no other (its bash, cli/pulsar, went in 2026-12), so
        // without one every case fails, saying so. (src and text are what
        // the bash era's cases read; nothing is there now.)
        let src = root.join("cli/pulsar");
        let front = std::env::var_os("PULSAR_CLI").filter(|v| !v.is_empty()).map(PathBuf::from);
        assert!(
            front.is_some(),
            "pulsar.bats runs the CLI: PULSAR_CLI=<a build of rust/pulsar-cli> (scripts/release-programs builds one)"
        );
        let pulsar = front.clone().unwrap_or_else(|| src.clone());
        let tools = tmp.join(".tools");
        mkdir(&tools);
        for t in TOOLS {
            for d in ["/usr/bin", "/bin", "/usr/sbin", "/sbin"] {
                let p = Path::new(d).join(t);
                if p.exists() {
                    symlink(&p, tools.join(t));
                    break;
                }
            }
        }
        let stub = tmp.join(".stub");
        mkdir(&stub);
        let text_p = tmp.join("pulsar-text");
        write(&text_p, "");
        let mut ctx = Ctx { tmp, dir, root, src, pulsar, front, text: text_p, tools, stub, env: Vec::new(), unset: Vec::new(), cwd: None, v: Default::default(), runtime: None };
        let manifest = ctx.tmp.join("manifest.json");
        write(
            &manifest,
            r#"{
  "image": "pulsar",
  "variant": "vanilla",
  "release": "26.9.1",
  "version": "44.20260805.0",
  "base": "fedora-silverblue:44",
  "built": "2026-08-05T19:44:00Z",
  "kernel": "7.1.5-201.fc44.x86_64",
  "components": { "scheduler": "scx_bpfland", "gamescope": "3.16.14-1.fc44" },
  "changelog_url": "https://example.invalid/changelog.json",
  "attestation": "gh attestation verify oci://ghcr.io/x --owner y"
}
"#,
        );
        ctx.set("PULSAR_MANIFEST", &manifest.display().to_string());
        ctx.stub_df(50, 100000000000);
        ctx
    }

    /// stub_df <percent used> <free bytes>: what doctor's disk check sees.
    pub fn stub_df(&mut self, pcent: u32, avail: u64) {
        let df = self.tmp.join("df");
        write_exec(
            &df,
            &format!(
                "#!/bin/sh\ncase \"$*\" in\n    *-B1*pcent,avail*) printf 'Use%%        Avail\\n %s%% %s\\n' \"{pcent}\" \"{avail}\" ;;\n    *) exit 1 ;;\nesac\n"
            ),
        );
        self.set("PULSAR_DF", &df.display().to_string());
    }

    /// A variable the case's programs get (export).
    pub fn set(&mut self, k: &str, v: &str) {
        self.env.retain(|(a, _)| a != k);
        self.unset.retain(|a| a != k);
        self.env.push((k.into(), v.into()));
    }

    pub fn setp(&mut self, k: &str, v: &Path) {
        self.set(k, v.to_str().unwrap());
    }

    /// A variable the case's programs don't get (unset).
    pub fn unset(&mut self, k: &str) {
        self.env.retain(|(a, _)| a != k);
        self.unset.push(k.into());
    }

    /// A variable as the case's programs get it.
    pub fn get(&self, k: &str) -> Option<String> {
        if let Some((_, v)) = self.env.iter().find(|(a, _)| a == k) {
            return Some(v.clone());
        }
        if self.unset.iter().any(|a| a == k) {
            return None;
        }
        std::env::var(k).ok()
    }

    /// A path the case's environment helpers set up (HOME, STUB, PROJ...).
    pub fn p(&self, k: &str) -> PathBuf {
        self.v.get(k).unwrap_or_else(|| panic!("no {k}")).clone()
    }

    /// `"$PULSAR" args...`, its status and output.
    pub fn pulsar(&self, args: &[&str]) -> Out {
        self.run(&self.pulsar, args)
    }

    /// Whether the case runs as root (id -u).
    pub fn is_root(&self) -> bool {
        self.run(self.tool("id"), &["-u"]).output == "0"
    }

    /// agent_env: a user's home of its own, the repo's AGENTS.md and skills,
    /// stand-ins for toolbox, curl (serving agy's release) and
    /// flatpak-spawn. False, with the skip said, as root.
    pub fn agent_env(&mut self) -> bool {
        // agent add refuses root by design, and the build host runs the suite
        // as root: these are user-session tests
        if self.is_root() {
            pulsar_tests::skip("agent add refuses root; these run as a user");
            return false;
        }
        let home = self.tmp.join("home");
        mkdir(&home);
        self.setp("HOME", &home);
        self.v.insert("HOME", home);
        for k in ["XDG_DATA_HOME", "XDG_CONFIG_HOME", "CODEX_HOME"] {
            self.unset(k);
        }
        let md = self.dir.join("../system_files/usr/share/pulsar/AGENTS.md");
        self.setp("PULSAR_AGENTS_MD", &md);
        let sk = self.dir.join("../system_files/usr/share/pulsar/skills");
        self.setp("PULSAR_SKILLS", &sk);
        let stub = self.tmp.join("stub");
        mkdir(&stub);
        self.stub = stub.clone();
        self.v.insert("STUB", stub.clone());
        let tl = self.tmp.join("toolbox.log");
        for (k, f) in [("BOX_FLAG", "box-exists"), ("RUNTIME_FLAG", "runtime-exists"), ("XDG_FLAG", "xdg-open-exists")] {
            let p = self.tmp.join(f);
            self.setp(k, &p);
        }
        write(&tl, "");
        self.setp("TOOLBOX_LOG", &tl);
        self.v.insert("TOOLBOX_LOG", tl);
        write_exec(stub.join("toolbox"), TOOLBOX);
        // agy's release: a manifest naming a tarball and its SHA-512, both
        // served from here. AGY_SUM overrides the sum, to play a bad download.
        let agy = self.tmp.join("agy-release");
        self.setp("AGY_DIR", &agy);
        self.set("PULSAR_AGY_MANIFESTS", "https://agy.test/manifests");
        write_exec(agy.join("x/antigravity"), "#!/bin/sh\necho \"real agy $*\"\n");
        let o = self.run(
            self.tool("tar"),
            &["-czf", agy.join("cli.tar.gz").to_str().unwrap(), "-C", agy.join("x").to_str().unwrap(), "antigravity"],
        );
        assert_eq!(o.status, 0, "{}", o.output);
        write_exec(stub.join("curl"), CURL);
        // The shim hops to the host with flatpak-spawn when it runs inside a
        // container other than the agents box. Pass straight through to the stub.
        write_exec(stub.join("flatpak-spawn"), "#!/bin/sh\n[ \"$1\" = --host ] && shift\nexec \"$@\"\n");
        // A clean PATH, not the caller's: the stand-ins, then the tools
        true
    }

    /// gate_stand_in: the push gate's stand-in, for sandboxed sessions.
    pub fn gate_stand_in(&self) -> PathBuf {
        let f = self.tmp.join("gate/pulsar-agent-gate");
        write_exec(&f, GATE);
        f
    }

    /// sandbox_env: agent_env, the push gate (PULSAR_AGENT_GATE's, else the
    /// stand-in), a runtime folder, stand-ins for podman and claude, and a
    /// project (PROJ) with an upstream (UPSTREAM).
    pub fn sandbox_env(&mut self) -> bool {
        if !self.agent_env() {
            return false;
        }
        match std::env::var("PULSAR_AGENT_GATE").ok().filter(|g| !g.is_empty()) {
            Some(g) => self.set("PULSAR_GATE", &g),
            None => {
                let g = self.gate_stand_in();
                self.setp("PULSAR_GATE", &g);
            }
        }
        // a socket path has to fit in 108 bytes
        let n = SEQ.fetch_add(1, Ordering::SeqCst);
        let run = PathBuf::from(format!("/tmp/pst.{}.{n}", std::process::id()));
        mkdir(&run);
        self.setp("XDG_RUNTIME_DIR", &run);
        self.runtime = Some(run);
        let pl = self.tmp.join("podman.args");
        self.setp("PODMAN_LOG", &pl);
        write_exec(self.stub.join("podman"), PODMAN);
        write_exec(self.stub.join("claude"), "#!/bin/sh\nexit 0\n");
        for (k, v) in [("GIT_AUTHOR_NAME", "t"), ("GIT_AUTHOR_EMAIL", "t@t"), ("GIT_COMMITTER_NAME", "t"), ("GIT_COMMITTER_EMAIL", "t@t")] {
            self.set(k, v);
        }
        let up = self.tmp.join("upstream.git");
        let proj = self.p("HOME").join("code/proj");
        let git = self.tool("git");
        let (u, p) = (up.to_str().unwrap(), proj.to_str().unwrap());
        for a in [&["init", "-q", "--bare", "-b", "main", u][..], &["init", "-q", "-b", "main", p], &["-C", p, "remote", "add", "origin", u]] {
            let o = self.run(&git, a);
            assert_eq!(o.status, 0, "{}", o.output);
        }
        self.v.insert("UPSTREAM", up);
        self.v.insert("PROJ", proj);
        true
    }

    /// tmux_env: sandbox_env, and tmux's stand-in: sessions as files in
    /// TMUX_LIVE, its calls in TMUX_CALLS; REC, the sessions' records.
    pub fn tmux_env(&mut self) -> bool {
        if !self.sandbox_env() {
            return false;
        }
        let live = self.tmp.join("tmux-live");
        let calls = self.tmp.join("tmux-calls");
        mkdir(&live);
        write(&calls, "");
        self.setp("TMUX_LIVE", &live);
        self.setp("TMUX_CALLS", &calls);
        self.v.insert("TMUX_LIVE", live);
        self.v.insert("TMUX_CALLS", calls);
        let conf = self.dir.join("../system_files/usr/share/pulsar/agents-tmux.conf");
        self.setp("PULSAR_AGENT_TMUX_CONF", &conf);
        self.unset("TMUX");
        self.unset("CLAUDE_CONFIG_DIR");
        write_exec(self.stub.join("tmux"), TMUX);
        let rec = self.p("HOME").join(".local/state/pulsar/agents");
        self.v.insert("REC", rec);
        true
    }

    /// pane: the pane command of a live session, one argument per line
    /// (its folder first)
    pub fn pane(&self, s: &str) -> String {
        read(self.p("TMUX_LIVE").join(s))
    }

    /// rec_id: a session's id, from its record
    pub fn rec_id(&self, s: &str) -> String {
        read(self.p("REC").join(format!("{s}.session")))
            .lines()
            .find_map(|l| l.strip_prefix("id=").map(String::from))
            .unwrap_or_default()
    }

    /// bats' front_only, from when the CLI was bash and the Rust front: the
    /// suite runs the front alone now, so it always holds
    pub fn front_only(&self) -> bool {
        true
    }

    /// the case's PATH: its stand-ins, then the tools
    pub fn path(&self) -> String {
        format!("{}:{}", self.stub.display(), self.tools.display())
    }

    /// A command with the case's environment: the suite's own, less what an
    /// agent session's pane or the CLI under test would read, and the
    /// case's variables and PATH.
    pub fn cmd(&self, prog: impl AsRef<std::ffi::OsStr>, args: &[&str]) -> Command {
        let mut c = Command::new(prog);
        c.args(args);
        for k in [
            "PULSAR_CLI",
            "PULSAR_SESSION_RECORD",
            "PULSAR_TTY",
            "PULSAR_SCRATCH",
            "PULSAR_AGENT_VIEW",
            "TMUX",
            "TMUX_PANE",
            "PULSAR_SH",
        ] {
            c.env_remove(k);
        }
        c.env("PATH", self.path());
        for k in &self.unset {
            c.env_remove(k);
        }
        for (k, v) in &self.env {
            c.env(k, v);
        }
        if let Some(d) = &self.cwd {
            c.current_dir(d);
        }
        c.stdin(Stdio::null());
        unsafe {
            c.pre_exec(|| {
                let lim = libc_rlimit { cur: 0, max: 0 };
                setrlimit(4, &lim); // RLIMIT_CORE
                Ok(())
            });
        }
        c
    }

    /// `run`: the status and the output, stdout and stderr together.
    pub fn run_cmd(&self, mut c: Command) -> Out {
        // stdout and stderr into one pipe, in the order written, as bats has it
        // close-on-exec both ends: a case's children in other threads hold
        // neither, so the read ends when this child's writers have gone
        let (r, w) = std::io::pipe().unwrap();
        let w2 = w.try_clone().unwrap();
        c.stdout(Stdio::from(w)).stderr(Stdio::from(w2));
        let mut child = c.spawn().unwrap_or_else(|e| panic!("{c:?}: {e}"));
        drop(c);
        let mut out = String::new();
        use std::io::Read;
        let mut r = r;
        let mut buf = Vec::new();
        r.read_to_end(&mut buf).unwrap();
        out.push_str(&String::from_utf8_lossy(&buf));
        let st = child.wait().unwrap();
        let status = st.code().unwrap_or_else(|| {
            use std::os::unix::process::ExitStatusExt;
            128 + st.signal().unwrap_or(0)
        });
        while out.ends_with('\n') {
            out.pop();
        }
        Out { status, output: out }
    }

    pub fn run(&self, prog: impl AsRef<std::ffi::OsStr>, args: &[&str]) -> Out {
        self.run_cmd(self.cmd(prog, args))
    }

    /// `run bash -c <script> _ <args>`
    pub fn bash(&self, script: &str, args: &[&str]) -> Out {
        let mut a = vec!["-c", script, "_"];
        a.extend_from_slice(args);
        self.run(self.tools.join("bash"), &a)
    }

    /// A tool from the case's PATH, by name.
    pub fn tool(&self, name: &str) -> PathBuf {
        self.tools.join(name)
    }
}

#[repr(C)]
struct libc_rlimit {
    cur: u64,
    max: u64,
}
extern "C" {
    fn setrlimit(resource: i32, rlim: *const libc_rlimit) -> i32;
}
// The stand-ins tests/pulsar.bats wrote, word for word.
pub const TOOLBOX: &str = r#"#!/bin/bash
echo "toolbox $*" >> "$TOOLBOX_LOG"
fake_bin() { mkdir -p "$1"; printf '#!/bin/sh\necho "real %s $*"\n' "$2" > "$1/$2"; chmod +x "$1/$2"; }
case "$1" in
    list)
        printf 'CONTAINER ID  CONTAINER NAME  CREATED  STATUS  IMAGE NAME\n'
        [ -e "$BOX_FLAG" ] && printf 'c0ffee  agents  now  running  fedora-toolbox:44\n'
        exit 0 ;;
    --assumeyes) touch "$BOX_FLAG"; exit 0 ;;
    run)
        shift 3   # run -c <box>
        case "$1" in
            sh)   case "$*" in *xdg-open*) [ -e "$XDG_FLAG" ] ;; *) [ -e "$RUNTIME_FLAG" ] ;; esac ;;
            sudo) case "$*" in *xdg-open*) touch "$XDG_FLAG" ;; *) touch "$RUNTIME_FLAG" ;; esac ;;
            npm)
                prefix=""; last=""
                while [ $# -gt 0 ]; do
                    if [ "$1" = --prefix ]; then prefix=$2; shift; fi
                    last=$1; shift
                done
                case "$last" in
                    @anthropic-ai/claude-code*) b=claude ;;
                    @openai/codex*) b=codex ;;
                    @google/gemini-cli*) b=gemini ;;
                    @opencode/cli*|opencode-ai*) b=opencode ;;
                    *) b=unknown ;;
                esac
                case "$*" in *uninstall*) exit 0 ;; esac
                fake_bin "$prefix/bin" "$b" ;;
            env)
                bindir=""
                for a in "$@"; do
                    case "$a" in UV_TOOL_BIN_DIR=*) bindir=${a#UV_TOOL_BIN_DIR=} ;; esac
                done
                if printf '%s\n' "$@" | grep -qx uv; then
                    [ -n "$bindir" ] && fake_bin "$bindir" aider
                    exit 0
                fi
                exec "$@" ;;
            *) exec "$@" ;;
        esac ;;
esac
"#;
pub const CURL: &str = r#"#!/bin/bash
echo "curl $*" >> "$TOOLBOX_LOG"
out=""; url=""
while [ $# -gt 0 ]; do
    case "$1" in -o) out=$2; shift ;; -*) ;; *) url=$1 ;; esac
    shift
done
case "$url" in
    */manifests/linux_*.json)
        sum=${AGY_SUM:-$(sha512sum < "${AGY_DIR}/cli.tar.gz" | cut -d' ' -f1)}
        printf '{"version": "9.9.9", "url": "https://agy.test/cli_linux_x64.tar.gz", "sha512": "%s"}\n' "$sum" ;;
    *.tar.gz) cp "${AGY_DIR}/cli.tar.gz" "$out" ;;
    *) exit 22 ;;
esac
"#;
pub const GATE: &str = r#"#!/bin/sh
case "$1" in
setup)
    [ ! -d "$2/objects" ] || exit 0
    mkdir -p "${2%/*}" && git init -q --bare "$2" || exit 1
    git -C "$3" config --get-regexp '^remote\..*\.url$' | while read -r key url; do
        name=${key#remote.}; git -C "$2" config "remote.${name%.url}.url" "$url"
    done
    printf '#!/bin/sh\nexec %s hook\n' "$4" > "$2/hooks/pre-receive"
    chmod 0755 "$2/hooks/pre-receive" ;;
serve)
    exec python3 -c 'import socket, sys, time
s = socket.socket(socket.AF_UNIX); s.bind(sys.argv[1]); s.listen()
time.sleep(3600)' "$2" "$0" serve "$2" "$3" ;;
*) echo "gate stand-in: no $1" >&2; exit 2 ;;
esac
"#;
pub const PODMAN: &str = r#"#!/bin/sh
case "$1" in
    image) exit 0 ;;
    run) shift; for a in "$@"; do printf '%s\n' "$a"; done > "$PODMAN_LOG"; exit 0 ;;
esac
"#;
pub const TMUX: &str = r#"#!/bin/bash
{ printf '%s\n' "$@"; echo ---; } >> "$TMUX_CALLS"
[ "$1" = -L ] && [ "$2" = pulsar-agents ] || { echo "wrong server: $1 $2" >&2; exit 9; }
shift 2
[ "$1" != -f ] || shift 2
cmd=$1; shift
target() { while [ $# -gt 0 ]; do [ "$1" != -t ] || { printf '%s' "${2#=}"; return; }; shift; done; }
case "$cmd" in
    has-session) [ -e "${TMUX_LIVE}/$(target "$@")" ] ;;
    new-session)   # TMUX_NEW_FAIL: refuse it; TMUX_NEW_DELAY: take that long
        [ -z "${TMUX_NEW_FAIL:-}" ] || exit 1
        [ -z "${TMUX_NEW_DELAY:-}" ] || sleep "$TMUX_NEW_DELAY"
        argvf=""
        while [ "$1" != -- ]; do
            [ "$1" != -s ] || s=$2; [ "$1" != -c ] || c=$2
            case "$1:${2:-}" in -e:PULSAR_PANE_ARGV=*) argvf=${2#PULSAR_PANE_ARGV=} ;; esac
            shift
        done; shift
        # the pane's own command comes in a file, as the real pane reads it
        if [ -n "$argvf" ]; then mapfile -d '' -t more < "$argvf"; rm -f "$argvf"; set -- "$@" "${more[@]}"; fi
        # a name already running is refused, as tmux does
        ( set -C; : > "${TMUX_LIVE}/${s}" ) 2>/dev/null || { echo "duplicate session: ${s}" >&2; exit 1; }
        printf '%s\n' "$c" "$@" > "${TMUX_LIVE}/${s}"
        printf '%s\0' "$@" > "${TMUX_LIVE}/.${s}.argv" ;;
    kill-session) rm "${TMUX_LIVE}/$(target "$@")" ;;
    list-sessions)   # the glob skips the dot files
        fmt=; while [ $# -gt 0 ]; do [ "$1" != -F ] || fmt=$2; shift; done
        for f in "$TMUX_LIVE"/*; do
            [ -e "$f" ] || continue; n=${f##*/}
            case "$fmt" in
                '#{session_name}') printf '%s\n' "$n" ;;
                *session_last_attached*)   # when last attached (0: never), created, name
                    printf '%s\t%s\t%s\n' "$(cat "${TMUX_LIVE}/.${n}.attached" 2>/dev/null || echo 0)" \
                        "$(stat -c %Y "$f")" "$n" ;;
                *session_activity*)   # name, created, last activity (TMUX_ACTIVITY, else created),
                                      # @pulsar-alert, @pulsar-exited; - for no value, as the format asks
                    a=$(sed -n 2p "${TMUX_LIVE}/.${n}.opt" 2>/dev/null)
                    printf '%s\t%s\t%s\t%s\t%s\n' "$n" "$(stat -c %Y "$f")" "${TMUX_ACTIVITY:-$(stat -c %Y "$f")}" \
                        "${a:--}" "$(cat "${TMUX_LIVE}/.${n}.exited" 2>/dev/null || echo -)" ;;
                *)  # name, created, @pulsar-alert
                    printf '%s\t%s\t%s\n' "$n" "$(stat -c %Y "$f")" "$(sed -n 2p "${TMUX_LIVE}/.${n}.opt" 2>/dev/null)" ;;
            esac
        done ;;
    attach-session|switch-client)
        echo "tmux-env=${TMUX-unset}" >> "$TMUX_CALLS"; t=$(target "$@")
        # a clock that only moves forward, so "last attached" has an order
        c=$(( $(cat "${TMUX_LIVE}/.clock" 2>/dev/null || echo 1000) + 1 ))
        echo "$c" > "${TMUX_LIVE}/.clock"; echo "$c" > "${TMUX_LIVE}/.${t}.attached"
        echo "attached ${t}" ;;
    set-hook) ;;
    set-option)   # @pulsar-alert only (its screen, sizes: not kept here)
        case "$*" in *@pulsar-alert-screen*|*window-size*) exit 0 ;; esac
        t=$(target "$@"); t=${t%:}; [ -e "${TMUX_LIVE}/${t}" ] || exit 1; printf '%s\n' "${@: -2}" > "${TMUX_LIVE}/.${t}.opt" ;;
    show-options)   # -v -t <session> @pulsar-alert: what set-option kept
        t=$(target "$@"); t=${t#=}; t=${t%:}
        [ "${*: -1}" = @pulsar-alert ] && [ "$(sed -n 1p "${TMUX_LIVE}/.${t}.opt" 2>/dev/null)" = @pulsar-alert ] \
            && sed -n 2p "${TMUX_LIVE}/.${t}.opt"
        true ;;
    list-clients)   # every client: its session (a view's group) and flags
        for f in "$TMUX_LIVE"/.*.clients; do
            [ -e "$f" ] || continue; n=${f##*/.}; n=${n%.clients}
            while IFS= read -r l; do printf '%s\t%s\n' "$n" "$l"; done < "$f"
        done; true ;;
    *) exit 9 ;;
esac
"#;

impl Ctx {
    /// notify_env: tmux_env, stand-ins for systemd-run (its arguments in
    /// SD_ARGS), systemctl, notify-send and the session bus (gdbus; the app
    /// is running only with APP_RUNNING=1), a Claude session "work" started
    /// in PROJ, its id (ID) and its alerts' folder (ALERTS).
    pub fn notify_env(&mut self) -> bool {
        if !self.tmux_env() {
            return false;
        }
        let sd = self.tmp.join("systemd-run.args");
        self.setp("SD_ARGS", &sd);
        self.v.insert("SD_ARGS", sd);
        write_exec(self.stub.join("systemd-run"), "#!/bin/sh\nprintf \"%s\\0\" \"$@\" > \"$SD_ARGS\"\n");
        write_exec(self.stub.join("systemctl"), "#!/bin/sh\nexit 0\n");
        write_exec(self.stub.join("notify-send"), "#!/bin/sh\necho \"plain notify-send $*\" >> \"$SD_ARGS.plain\"\n");
        self.cwd = Some(self.p("PROJ"));
        let o = self.pulsar(&["agent", "run", "claude", "--tmux", "work"]);
        assert_eq!(o.status, 0, "{}", o.output);
        let id = self.rec_id("work");
        self.v.insert("ID", PathBuf::from(id));
        let alerts = self.p("HOME").join(".local/state/pulsar/agent-alerts");
        self.v.insert("ALERTS", alerts);
        // no agents app unless a test puts one there
        let app = self.tmp.join("pulsar-agents");
        self.setp("PULSAR_AGENTS_APP", &app);
        self.v.insert("PULSAR_AGENTS_APP", app);
        // the session bus: the app is running only when a test says so
        // (APP_RUNNING=1); never the desktop's own bus, where a real app is
        write_exec(
            self.stub.join("gdbus"),
            &format!(
                "#!/bin/sh\ncase \"$*\" in\n*NameHasOwner*) [ \"${{APP_RUNNING:-0}}\" = 1 ] && echo \"(true,)\" || echo \"(false,)\" ;;\n*org.gtk.Actions.Activate*) [ \"${{APP_RUNNING:-0}}\" = 1 ] || exit 1; printf \"%s\\n\" \"$@\" > \"{}/gdbus.activate\" ;;\nesac\n",
                self.tmp.display()
            ),
        );
        true
    }

    /// The session's alert file: ALERTS/ID.json
    pub fn alert(&self) -> PathBuf {
        self.p("ALERTS").join(format!("{}.json", self.p("ID").display()))
    }

    /// sd_arg: what systemd-run was asked to run: title (1), body (2), cli
    /// (3), agent (4), session (5), the id file (6), the app (7), its reach
    /// (8); -1 the script itself
    pub fn sd_arg(&self, n: i64) -> String {
        let raw = std::fs::read(self.p("SD_ARGS")).unwrap_or_default();
        let mut a: Vec<String> = raw.split(|b| *b == 0).map(|s| String::from_utf8_lossy(s).into_owned()).collect();
        // mapfile -d '': the NUL after the last one ends it, it begins nothing
        if a.last().is_some_and(|l| l.is_empty()) {
            a.pop();
        }
        for i in 0..a.len() {
            let prev = if i == 0 { a.last().cloned().unwrap_or_default() } else { a[i - 1].clone() };
            if a[i] == "sh" && prev != "--" {
                let j = i as i64 + n;
                return if j >= 0 && (j as usize) < a.len() { a[j as usize].clone() } else { String::new() };
            }
        }
        String::new()
    }

    /// `sh -c "$(sd_arg -1)" sh "$(sd_arg 1)" ... "$(sd_arg <upto>)"`: the
    /// notification's script, as systemd-run would run it; must succeed
    pub fn sd_script(&self, upto: i64) -> Out {
        self.sd_script_with(&(1..=upto).map(|i| self.sd_arg(i)).collect::<Vec<_>>())
    }

    pub fn sd_script_with(&self, args: &[String]) -> Out {
        let script = self.sd_arg(-1);
        let mut a: Vec<&str> = vec!["-c", &script, "sh"];
        a.extend(args.iter().map(String::as_str));
        let o = self.run(self.tool("sh"), &a);
        assert_eq!(o.status, 0, "the notification's script: {}", o.output);
        o
    }

    /// notify_stub: notify-send as GNOME answers it: the id, then the action
    /// clicked (empty: dismissed), and the click's activation token on fd 3.
    /// ptyxis records its arguments and the token it was started with.
    pub fn notify_stub(&self, id: &str, action: &str, token: &str) {
        let d = self.tmp.display();
        // the token comes a moment after the action's name, as it can from the
        // real one: the script must not read it before notify-send is done
        write_exec(
            self.stub.join("notify-send"),
            &format!("#!/bin/sh\nprintf \"%s\\0\" \"$@\" > \"{d}/notify.args\"\nprintf \"%s\\n\" \"{id}\" \"{action}\"\nsleep 0.3\n[ -n \"{token}\" ] && printf \"%s\" \"{token}\" >&3\nexit 0\n"),
        );
        write_exec(
            self.stub.join("ptyxis"),
            &format!("#!/bin/sh\nprintf \"%s\\n\" \"$@\" > \"{d}/ptyxis.args\"\nprintf \"%s\" \"$XDG_ACTIVATION_TOKEN\" > \"{d}/ptyxis.token\"\n"),
        );
    }

    /// notify_args: notify-send's arguments, one per line
    pub fn notify_args(&self) -> Vec<String> {
        let raw = std::fs::read(self.tmp.join("notify.args")).unwrap_or_default();
        let mut v: Vec<String> = String::from_utf8_lossy(&raw).split('\0').map(String::from).collect();
        if v.last().is_some_and(|l| l.is_empty()) {
            v.pop();
        }
        v
    }

    /// `paste -sd' ' <file>`: its lines joined by spaces
    pub fn pasted(&self, f: &str) -> String {
        read(self.tmp.join(f)).lines().collect::<Vec<_>>().join(" ")
    }
}

impl Ctx {
    /// `git args...` from the case's folder, with its environment
    pub fn git(&self, args: &[&str]) -> Out {
        self.run(self.tool("git"), args)
    }

    /// A bare command of a bats case, which fails the case when it fails.
    pub fn ok(&self, o: Out) -> Out {
        assert_eq!(o.status, 0, "{}", o.output);
        o
    }

    /// `cd`
    pub fn cd(&mut self, d: impl AsRef<Path>) {
        self.cwd = Some(d.as_ref().to_path_buf());
    }

    /// `sed -i '/^<prefix>/d' <file>`
    pub fn drop_lines(&self, f: impl AsRef<Path>, prefix: &str) {
        let kept: String = read(&f).lines().filter(|l| !l.starts_with(prefix)).map(|l| format!("{l}\n")).collect();
        write(f, &kept);
    }

    /// `rm` of each (must be there)
    pub fn rm(&self, fs: &[PathBuf]) {
        for f in fs {
            std::fs::remove_file(f).unwrap_or_else(|e| panic!("rm {}: {e}", f.display()));
        }
    }

    /// wt_env: tmux_env, a first commit in PROJ, the case in PROJ, and
    /// WT, the worktree a session "fix" gets
    pub fn wt_env(&mut self) -> bool {
        if !self.tmux_env() {
            return false;
        }
        let proj = self.p("PROJ");
        self.ok(self.git(&["-C", proj.to_str().unwrap(), "commit", "-q", "--allow-empty", "-m", "one"]));
        self.cd(&proj);
        self.v.insert("WT", proj.join(".worktrees/fix"));
        true
    }

    /// A live session's file in TMUX_LIVE
    pub fn live(&self, s: &str) -> PathBuf {
        self.p("TMUX_LIVE").join(s)
    }
}

impl Ctx {
    /// A file under the case's folder (its `cd`)
    pub fn f(&self, rel: &str) -> PathBuf {
        self.cwd.clone().unwrap_or_else(|| self.tmp.clone()).join(rel)
    }

    /// `cat <file>`: its text, the trailing newlines dropped
    pub fn cat(&self, rel: &str) -> String {
        read(self.f(rel)).trim_end_matches('\n').to_string()
    }

    /// `printf ... >> <file>`
    pub fn append(&self, rel: &str, s: &str) {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new().append(true).create(true).open(self.f(rel)).unwrap();
        f.write_all(s.as_bytes()).unwrap();
    }

    /// bats' `lines`: the output's lines, the empty ones left out
    pub fn lines(o: &Out) -> Vec<String> {
        o.output.lines().filter(|l| !l.is_empty()).map(String::from).collect()
    }

    /// undo_env: tmux_env, and PROJ (the case in it) with a base commit of
    /// kept.txt, edited.txt, gone.txt, [a] and a (build/ ignored), the
    /// user's own staged change to kept.txt and untracked work
    pub fn undo_env(&mut self) -> bool {
        if !self.tmux_env() {
            return false;
        }
        self.cd(self.p("PROJ"));
        write(self.f(".gitignore"), "build/\n");
        for (f, s) in [("kept.txt", "one\n"), ("edited.txt", "two\n"), ("gone.txt", "three\n"), ("[a]", "x\n"), ("a", "y\n")] {
            write(self.f(f), s);
        }
        self.ok(self.git(&["add", "-A"]));
        self.ok(self.git(&["commit", "-q", "-m", "base"]));
        self.append("kept.txt", "staged\n");
        self.ok(self.git(&["add", "kept.txt"])); // the user's own staged change
        write(self.f("untracked.txt"), "mine\n"); // and untracked work
        true
    }

    /// agent_works: the agent's turn: edits, deletes, adds, and build
    /// output git ignores
    pub fn agent_works(&self) {
        self.append("edited.txt", "agent\n");
        std::fs::remove_file(self.f("gone.txt")).unwrap();
        std::fs::remove_file(self.f("[a]")).unwrap();
        write(self.f("added.txt"), "new\n");
        write(self.f("deep/er/new.txt"), "n\n");
        write(self.f("untracked.txt"), "z\n");
        write(self.f("build/out.o"), "o\n");
    }

    /// `"$PULSAR" args... </dev/null`, with a variable more
    pub fn pulsar_with(&self, k: &str, v: &str, args: &[&str]) -> Out {
        let mut c = self.cmd(&self.pulsar, args);
        c.env(k, v);
        self.run_cmd(c)
    }
}

impl Ctx {
    /// `jq -r <filter> <<<"$input"`
    pub fn jq(&self, filter: &str, input: &str) -> String {
        self.bash(r#"jq -r "$1" <<<"$2""#, &[filter, input]).output
    }

    /// `jq -c <filter> <<<"$input"`
    pub fn jqc(&self, filter: &str, input: &str) -> String {
        self.bash(r#"jq -c "$1" <<<"$2""#, &[filter, input]).output
    }

    /// usage_env: tmux_env, a Claude session "work" in PROJ (its id ID), and
    /// its transcript: m1 written twice (one line per content block, the
    /// second with the full output), m2 the latest, a user line and a
    /// summary with no usage, and a subagent's
    pub fn usage_env(&mut self) -> bool {
        if !self.tmux_env() {
            return false;
        }
        self.cd(self.p("PROJ"));
        self.ok(self.pulsar(&["agent", "run", "claude", "--tmux", "work"]));
        let id = self.rec_id("work");
        self.v.insert("ID", PathBuf::from(&id));
        let d = self.p("HOME").join(".claude/projects/-code-proj");
        mkdir(d.join(&id).join("subagents"));
        write(
            d.join(format!("{id}.jsonl")),
            concat!(
                "{\"type\":\"user\",\"message\":{\"content\":\"hi\"}}\n",
                "{\"type\":\"assistant\",\"timestamp\":\"2026-11-05T10:00:00Z\",\"message\":{\"id\":\"m1\",\"model\":\"claude-opus-5-5\",\"usage\":{\"input_tokens\":10,\"cache_creation_input_tokens\":1000,\"cache_read_input_tokens\":0,\"output_tokens\":5}}}\n",
                "{\"type\":\"assistant\",\"timestamp\":\"2026-11-05T10:00:01Z\",\"message\":{\"id\":\"m1\",\"model\":\"claude-opus-5-5\",\"usage\":{\"input_tokens\":10,\"cache_creation_input_tokens\":1000,\"cache_read_input_tokens\":0,\"output_tokens\":400}}}\n",
                "{\"type\":\"assistant\",\"timestamp\":\"2026-11-05T10:01:00Z\",\"message\":{\"id\":\"m2\",\"model\":\"claude-opus-5-5\",\"usage\":{\"input_tokens\":2,\"cache_creation_input_tokens\":500,\"cache_read_input_tokens\":272000,\"output_tokens\":1600}}}\n",
                "{\"type\":\"summary\",\"summary\":\"x\"}\n",
            ),
        );
        write(
            d.join(&id).join("subagents/agent-1.jsonl"),
            "{\"type\":\"assistant\",\"isSidechain\":true,\"timestamp\":\"2026-11-05T10:02:00Z\",\"message\":{\"id\":\"s1\",\"model\":\"claude-haiku-5-5\",\"usage\":{\"input_tokens\":3000000,\"cache_creation_input_tokens\":0,\"cache_read_input_tokens\":0,\"output_tokens\":100}}}\n",
        );
        self.v.insert("TRANSCRIPTS", d);
        true
    }

    /// The session's transcript
    pub fn transcript(&self) -> PathBuf {
        self.p("TRANSCRIPTS").join(format!("{}.jsonl", self.p("ID").display()))
    }

    /// `touch -d <when> <file>`
    pub fn touch_d(&self, when: &str, f: &Path) {
        self.ok(self.run(self.tool("touch"), &["-d", when, f.to_str().unwrap()]));
    }
}

impl Ctx {
    /// `run cmd 2>/dev/null`: the status and stdout alone
    pub fn run_stdout(&self, mut c: Command) -> Out {
        c.stderr(Stdio::null());
        let o = c.output().unwrap_or_else(|e| panic!("{c:?}: {e}"));
        let mut out = String::from_utf8_lossy(&o.stdout).into_owned();
        while out.ends_with('\n') {
            out.pop();
        }
        Out { status: o.status.code().unwrap_or(128), output: out }
    }

    /// model_env: agent_env, the quadlet and model folders, stand-ins for
    /// systemctl (its calls in SYSTEMCTL_LOG; is-active says active) and
    /// podman; UNIT, the quadlet agent model writes
    pub fn model_env(&mut self) -> bool {
        if !self.agent_env() {
            return false;
        }
        let q = self.tmp.join("quadlets");
        self.setp("PULSAR_QUADLET_DIR", &q);
        let m = self.tmp.join("models");
        self.setp("PULSAR_MODEL_DIR", &m);
        self.v.insert("PULSAR_MODEL_DIR", m);
        let log = self.tmp.join("systemctl.log");
        self.setp("SYSTEMCTL_LOG", &log);
        self.v.insert("SYSTEMCTL_LOG", log);
        write_exec(
            self.stub.join("systemctl"),
            "#!/bin/sh\necho \"$*\" >> \"$SYSTEMCTL_LOG\"\ncase \"$*\" in *is-active*) echo active ;; esac\n",
        );
        write_exec(self.stub.join("podman"), "#!/bin/sh\nexit 0\n");
        self.v.insert("UNIT", q.join("pulsar-model.container"));
        true
    }

    /// The manifest with `.variant` set: jq '.variant = "<v>"'
    pub fn manifest_variant(&self, v: &str) {
        self.ok(self.bash(
            r#"jq ".variant = \"$1\"" "$PULSAR_MANIFEST" > "${PULSAR_MANIFEST}.n" && mv "${PULSAR_MANIFEST}.n" "$PULSAR_MANIFEST""#,
            &[v],
        ));
    }
}

impl Ctx {
    /// `K=V ... "$PULSAR" args...`
    pub fn pulsar_envs(&self, vars: &[(&str, &str)], args: &[&str]) -> Out {
        let mut c = self.cmd(&self.pulsar, args);
        for (k, v) in vars {
            c.env(k, v);
        }
        self.run_cmd(c)
    }

    /// `head -c <n> /dev/zero > <file>`
    pub fn zeros(&self, f: impl AsRef<Path>, n: usize) {
        if let Some(d) = f.as_ref().parent() {
            mkdir(d);
        }
        std::fs::write(f, vec![0u8; n]).unwrap();
    }

    /// disk_env: a user's home, /var/tmp, ~/.cache and the sessions'
    /// scratch of the case's own, with things of known sizes in them and a
    /// link to one outside. False, with the skip said, as root.
    pub fn disk_env(&mut self) -> bool {
        // agent disk is the user's, like the other agent commands; the build host runs as root
        if self.is_root() {
            pulsar_tests::skip("agent disk refuses root; these run as a user");
            return false;
        }
        let home = self.tmp.join("home");
        let vt = self.tmp.join("vartmp");
        let cache = home.join(".cache");
        let scratch = vt.join("pulsar-agents");
        self.setp("HOME", &home);
        self.set("PULSAR_DISK_MIN", "1000");
        self.setp("PULSAR_DISK_TMP", &vt);
        self.setp("XDG_CACHE_HOME", &cache);
        self.setp("PULSAR_AGENT_SCRATCH", &scratch);
        self.set("PULSAR_NVIDIA_PARAMS", "/nonexistent");
        self.unset("PULSAR_DF");
        for d in [vt.join("vm"), cache.join("browsers"), cache.join("tiny"), scratch.join("s1"), scratch.join("s2")] {
            mkdir(d);
        }
        self.zeros(vt.join("vm/disk.qcow2"), 5000);
        self.zeros(cache.join("browsers/chrome"), 3000);
        self.zeros(cache.join("tiny/x"), 10);
        self.zeros(scratch.join("s1/build.tar"), 2000);
        self.zeros(self.tmp.join("elsewhere"), 4000);
        symlink(self.tmp.join("elsewhere"), vt.join("link"));
        self.v.insert("HOME", home);
        self.v.insert("PULSAR_DISK_TMP", vt);
        self.v.insert("XDG_CACHE_HOME", cache);
        self.v.insert("PULSAR_AGENT_SCRATCH", scratch);
        true
    }
}
