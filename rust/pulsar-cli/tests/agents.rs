//! The front's tests of `pulsar agent`'s own subcommands and `pulsar mcp`
//! (agents.rs), each named after the tests/pulsar.bats case it stands for.
//! The binary runs as a program with a PATH of stand-ins (toolbox, curl,
//! pkcheck, coredumpctl, flatpak-spawn, and the jq and tmux stand-ins of
//! tests/stand-in, which know only what the CLI asks of them) and links to
//! exactly the harmless tools the commands use; never /usr/bin or /bin.
//! Every child runs with no core dumps, and the commands that refuse root
//! run as nobody (65534) when the tests run as root.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};

const BIN: &str = env!("CARGO_BIN_EXE_pulsar");
const JQ: &str = include_str!("stand-in/jq");
/// jq for the report agent ask writes, which is pulsar report run again
/// (src/report.rs): the report's stand-in, handing what it doesn't know
/// (this file's programs) to JQ
const JQ_REPORT: &str = include_str!("stand-in/jq-report");
const JQ_REPORT_REDACT: &str = include_str!("stand-in/jq-report.redact");
const TMUX: &str = include_str!("stand-in/tmux");

const TOOLS: &[&str] = &[
    "sh", "bash", "cat", "sed", "tail", "head", "mkdir", "mv", "rm", "chmod", "mktemp", "basename", "dirname",
    "date", "env", "id", "getent", "stat", "realpath", "awk", "tr", "cut", "grep", "wc", "ln", "touch", "true",
    "false", "readlink", "cmp", "install", "flock", "timeout", "python3", "sha512sum", "tar", "gzip", "uname", "cp",
];

// toolbox plays the box: its runtime, the agents' packages (a script that
// says it is the real one), and a log of every call.
const TOOLBOX: &str = r#"#!/bin/bash
echo "toolbox $*" >> "$TOOLBOX_LOG"
fake_bin() { mkdir -p "$1"; printf '#!/bin/sh\necho "real %s $*"\n' "$2" > "$1/$2"; chmod +x "$1/$2"; }
case "$1" in
  list) printf 'CONTAINER ID  CONTAINER NAME  CREATED  STATUS  IMAGE NAME\n'
        [ -e "$BOX_FLAG" ] && printf 'abc123  agents  1 hour ago  running  fedora-toolbox:44\n'; exit 0 ;;
  --assumeyes) touch "$BOX_FLAG"; exit 0 ;;
  run) shift 3
       case "$1" in
         sh) case "$*" in *xdg-open*) [ -e "$XDG_FLAG" ] ;; *) [ -e "$RUNTIME_FLAG" ] ;; esac; exit $? ;;
         sudo) case "$*" in *xdg-open*) touch "$XDG_FLAG" ;; *) touch "$RUNTIME_FLAG" ;; esac ;;
         npm) prefix=""; last=""
              while [ $# -gt 0 ]; do [ "$1" = --prefix ] && { prefix=$2; shift; }; last=$1; shift; done
              case "$last" in @anthropic-ai/claude-code*) b=claude ;; @openai/codex*) b=codex ;; @google/gemini-cli*) b=gemini ;; @opencode/cli*|opencode-ai*) b=opencode ;; *) b=unknown ;; esac
              case "$*" in *uninstall*) exit 0 ;; esac
              fake_bin "$prefix/bin" "$b" ;;
         env) bindir=""; for a in "$@"; do case "$a" in UV_TOOL_BIN_DIR=*) bindir=${a#UV_TOOL_BIN_DIR=} ;; esac; done
              case "$*" in *" install "*) [ -n "$bindir" ] && fake_bin "$bindir" aider ;; esac ;;
       esac ;;
esac
exit 0
"#;

// agy's release: a manifest naming a tarball and its SHA-512, both served
// from the test's folder. AGY_SUM overrides the sum, to play a bad download.
const CURL: &str = r#"#!/bin/bash
echo "curl $*" >> "$TOOLBOX_LOG"
out=""; url=""
while [ $# -gt 0 ]; do case "$1" in -o) out=$2; shift ;; -*) ;; *) url=$1 ;; esac; shift; done
case "$url" in
  */manifests/linux_*.json)
     sum=${AGY_SUM:-$(sha512sum < "$AGY_TAR" | cut -d' ' -f1)}
     printf '{"version": "9.9.9", "url": "https://agy.test/cli_linux_x64.tar.gz", "sha512": "%s"}\n' "$sum" ;;
  *.tar.gz) cp "$AGY_TAR" "$out" ;;
  *) exit 22 ;;
esac
"#;


static N: AtomicU32 = AtomicU32::new(0);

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
    fn new() -> T {
        let dir = std::env::temp_dir().join(format!("pulsar-agents-test.{}.{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst)));
        let _ = fs::remove_dir_all(&dir);
        for d in ["stub", "stub/lib", "tools", "home", "tmux", "run", "skills/pulsar-theme", "skills/notaskill", "agy"] {
            fs::create_dir_all(dir.join(d)).unwrap();
        }
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        fs::set_permissions(dir.join("run"), fs::Permissions::from_mode(0o700)).unwrap();
        for t in TOOLS {
            if let Some(p) = find_tool(t) {
                std::os::unix::fs::symlink(p, dir.join("tools").join(t)).unwrap();
            }
        }
        let t = T { dir, as_user: false, env: Vec::new() };
        t.stub("jq", JQ);
        t.stub("tmux", TMUX);
        t.stub("toolbox", TOOLBOX);
        t.stub("curl", CURL);
        t.stub("flatpak-spawn", "#!/bin/sh\n[ \"$1\" = --host ] && shift\nexec \"$@\"\n");
        // the bash CLI, for what agents.rs hands on (attach): what it was given
        t.stub("pulsar-sh", "#!/bin/sh\nfor a in \"$@\"; do printf 'arg=%s\\n' \"$a\"; done >> \"$SH_LOG\"\necho handed\n");
        fs::write(t.p("AGENTS.md"), "# the guide\nrun pulsar doctor --json\n").unwrap();
        fs::write(t.p("skills/pulsar-theme/SKILL.md"), "---\nname: pulsar-theme\n---\n").unwrap();
        // agy's tarball
        write_exe(&t.p("agy/antigravity"), "#!/bin/sh\necho \"real agy $*\"\n");
        let st = Command::new(find_tool("tar").unwrap())
            .args(["-czf", &t.s("agy.tar.gz"), "-C", &t.s("agy"), "antigravity"])
            .env("PATH", t.s("tools"))
            .status()
            .unwrap();
        assert!(st.success());
        t
    }

    fn user(mut self) -> T {
        self.as_user = root();
        self
    }

    fn p(&self, rel: &str) -> PathBuf {
        self.dir.join(rel)
    }

    fn s(&self, rel: &str) -> String {
        self.p(rel).to_string_lossy().into_owned()
    }

    fn h(&self, rel: &str) -> String {
        self.s(&format!("home/{rel}"))
    }

    fn stub(&self, name: &str, body: &str) {
        write_exe(&self.p("stub").join(name), body);
    }

    fn set(&mut self, k: &str, v: &str) {
        self.env.retain(|(a, _)| a != k);
        self.env.push((k.into(), v.into()));
    }

    fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.p(rel)).unwrap_or_default()
    }

    fn log(&self) -> String {
        self.read("toolbox.log")
    }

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

    fn run(&self, args: &[&str]) -> R {
        self.own();
        let mut c = Command::new(BIN);
        c.args(args).env_clear();
        c.env("PATH", format!("{}:{}", self.s("stub"), self.s("tools")));
        c.env("HOME", self.s("home"));
        c.env("LANG", "C.UTF-8");
        c.env("XDG_RUNTIME_DIR", self.s("run"));
        c.env("PULSAR_SH", self.s("stub/pulsar-sh"));
        c.env("SH_LOG", self.s("sh.log"));
        c.env("JQ_LOG", self.s("jq.log"));
        c.env("TMUX_STUB", self.s("tmux"));
        c.env("TOOLBOX_LOG", self.s("toolbox.log"));
        c.env("BOX_FLAG", self.s("box"));
        c.env("RUNTIME_FLAG", self.s("runtime"));
        c.env("XDG_FLAG", self.s("xdg"));
        c.env("AGY_TAR", self.s("agy.tar.gz"));
        c.env("PULSAR_AGY_MANIFESTS", "https://agy.test/manifests");
        c.env("PULSAR_AGENTS_MD", self.s("AGENTS.md"));
        c.env("PULSAR_SKILLS", self.s("skills"));
        c.env("PULSAR_MCP", self.s("nowhere/pulsar-mcp"));
        c.env("PULSAR_AGENT_TMUX_CONF", self.s("nowhere/tmux.conf"));
        c.env("PULSAR_MANIFEST", self.s("nowhere/manifest.json"));
        c.env("PULSAR_RELEASE_FILE", self.s("nowhere/release"));
        for (k, v) in &self.env {
            c.env(k, v);
        }
        c.current_dir(self.p("home"));
        let user = self.as_user;
        unsafe {
            c.pre_exec(move || {
                let none = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
                libc::setrlimit(libc::RLIMIT_CORE, &none);
                if user && (libc::setgroups(0, std::ptr::null()) != 0 || libc::setgid(65534) != 0 || libc::setuid(65534) != 0) {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let o = c.stdin(Stdio::null()).output().unwrap();
        R {
            status: o.status.code().unwrap_or(128 + std::os::unix::process::ExitStatusExt::signal(&o.status).unwrap_or(0)),
            out: String::from_utf8_lossy(&o.stdout).into_owned(),
            err: String::from_utf8_lossy(&o.stderr).into_owned(),
        }
    }

    /// what `realpath` makes of the binary: the path the shims and MCP
    /// entries run
    fn cli(&self) -> String {
        fs::canonicalize(BIN).unwrap().to_string_lossy().into_owned()
    }

    fn ok(&self, args: &[&str]) -> R {
        let r = self.run(args);
        assert_eq!(r.status, 0, "{args:?}: {}", r.all());
        r
    }
}

impl Drop for T {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn link(p: &str) -> String {
    fs::read_link(p).map(|x| x.to_string_lossy().into_owned()).unwrap_or_default()
}

// ---------------------------------------------------------------------------
// guide, help, list, bare
// ---------------------------------------------------------------------------

#[test]
fn agent_guide_prints_the_guide_the_image_ships() {
    let t = T::new();
    let r = t.ok(&["agent", "guide"]);
    assert_eq!(r.out, "# the guide\nrun pulsar doctor --json\n");
    // nothing goes to bash for it
    assert!(t.read("sh.log").is_empty());
}

#[test]
fn agent_guide_fails_honestly_on_an_image_without_the_guide() {
    let mut t = T::new();
    t.set("PULSAR_AGENTS_MD", &t.s("nope.md"));
    let r = t.run(&["agent", "guide"]);
    assert_eq!((r.status, r.err), (1, format!("pulsar: no agent guide at {} (this image predates it)\n", t.s("nope.md"))));
    let r = t.run(&["agent", "guide", "x"]);
    assert_eq!(r.err, "pulsar: 'agent guide' takes no arguments (got: x)\n");
    let r = t.run(&["--json", "agent", "guide"]);
    assert_eq!(r.err, "pulsar: 'agent guide' has no --json output\n");
}

#[test]
fn agent_help_names_the_agents_box_prefix_and_shims() {
    // as nobody: ask refuses root before its -h
    let t = T::new().user();
    let r = t.ok(&["agent", "--help"]);
    assert!(r.out.starts_with("usage: pulsar agent                  the guide, installed agents, guard state\n"));
    assert!(r.out.contains("\nAgents: claude codex agy opencode. None is installed by default.\n"));
    assert!(r.out.contains(&format!("agent add installs an agent with npm in the 'agents' toolbox\n(created on first use), or for agy from Google's release manifest, into\n{}, and puts its command in\n{}. The command",
        t.h(".local/share/pulsar/agents"), t.h(".local/bin"))));
    assert!(r.out.ends_with(&format!("{} there, and never overwrites a file that exists.\n", t.s("AGENTS.md"))));
    assert_eq!(t.ok(&["agent", "help"]).out, r.out);
    assert_eq!(t.ok(&["agent", "ask", "-h"]).out, r.out);
}

#[test]
fn agent_list_shows_every_agent_and_installs_nothing() {
    let t = T::new().user();
    let r = t.ok(&["agent", "list"]);
    assert_eq!(
        r.out,
        format!(
            "NAME      COMMAND   INSTALL                            STATE      DESCRIPTION
claude    claude    npm @anthropic-ai/claude-code      -          Claude Code (Anthropic)
codex     codex     npm @openai/codex                  -          Codex CLI (OpenAI)
agy       agy       download antigravity.google        -          Antigravity CLI (Google)
opencode  opencode  npm @opencode/cli                  -          opencode (open source, any provider)

none is installed by default. toolbox: agents  prefix: {}
",
            t.h(".local/share/pulsar/agents")
        )
    );
    assert!(t.log().is_empty());
    let r = t.run(&["agent", "list", "x"]);
    assert_eq!(r.err, "pulsar: 'agent list' takes no arguments (got: x)\n");
}

#[test]
fn agent_bare_says_what_the_machine_gives_an_agent_in_text_and_json() {
    let t = T::new().user();
    // every gated action still silent: guard is off
    t.stub("pkcheck", "#!/bin/sh\nexit 0\n");
    let r = t.ok(&["agent"]);
    assert_eq!(
        r.out,
        format!(
            "guide    {}  (pulsar agent guide)
agents   none installed  (pulsar agent list, pulsar agent add <name>)
sandbox  off here (default)  (pulsar agent sandbox)
guard    off: layering, rollback, cleanup and system Flatpak installs and removals need no password  (sudo pulsar agent guard on)
",
            t.s("AGENTS.md")
        )
    );
    t.ok(&["agent", "add", "claude"]);
    t.stub("pkcheck", "#!/bin/sh\nexit 2\n");
    let r = t.ok(&["--json", "agent"]);
    let want = format!(
        "{{\n  \"guide\": {{\n    \"path\": \"{}\",\n    \"present\": true\n  }},\n  \"agents\": [\n    {{\n      \"name\": \"claude\",\n      \"command\": \"claude\",\n      \"install\": \"installed\"\n    }}\n  ],\n  \"guard\": \"on\",\n  \"sandbox\": {{\n    \"here\": \"off\",\n    \"from\": \"default\"\n  }}\n}}\n",
        t.s("AGENTS.md")
    );
    assert_eq!(r.out, want);
    let r = t.ok(&["agent"]);
    assert!(r.out.contains("\nagent    claude    installed\n"), "{}", r.out);
    // a project that asks for the sandbox: named as the source
    fs::create_dir_all(t.p("home/.pulsar")).unwrap();
    fs::write(t.p("home/.pulsar/agent.toml"), "sandbox = \"on\" # yes\n").unwrap();
    let r = t.ok(&["agent"]);
    assert!(r.out.contains("\nsandbox  on here (this project: .pulsar/agent.toml)  (pulsar agent sandbox)\n"), "{}", r.out);
    // a tab in agent.conf's value ends the value there, as bash cuts
    // setting_resolve's "value<TAB>source" at its first tab
    fs::remove_file(t.p("home/.pulsar/agent.toml")).unwrap();
    fs::create_dir_all(t.p("home/.config/pulsar")).unwrap();
    fs::write(t.p("home/.config/pulsar/agent.conf"), "sandbox = on\tx\n").unwrap();
    let r = t.ok(&["agent"]);
    assert!(r.out.contains("\nsandbox  on here (x\tglobal)  (pulsar agent sandbox)\n"), "{}", r.out);
    let r = t.ok(&["--json", "agent"]);
    assert!(r.out.contains("\"sandbox\": {\n    \"here\": \"on\",\n    \"from\": \"x\\tglobal\"\n  }"), "{}", r.out);
}

// ---------------------------------------------------------------------------
// add and remove
// ---------------------------------------------------------------------------

#[test]
fn agent_add_rejects_an_unknown_agent_and_names_the_known_ones() {
    let t = T::new().user();
    let r = t.run(&["agent", "add", "definitely-not-an-agent"]);
    assert_eq!(r.status, 1);
    assert_eq!(r.err, "pulsar: unknown agent: definitely-not-an-agent (known: claude codex agy opencode)\n");
    let r = t.run(&["agent", "add"]);
    assert_eq!(r.err, "pulsar: usage: pulsar agent add <name>  (one of: claude codex agy opencode)\n");
    let r = t.run(&["agent", "remove", "a", "b"]);
    assert_eq!(r.err, "pulsar: usage: pulsar agent remove <name>  (one of: claude codex agy opencode)\n");
    assert!(t.log().is_empty());
}

#[test]
fn agent_add_refuses_to_run_as_root() {
    if !root() {
        return; // only root meets the refusal
    }
    let t = T::new();
    let r = t.run(&["agent", "add", "claude"]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: 'agent add' configures your session, so run it without sudo\n"));
    assert!(t.log().is_empty());
}

#[test]
fn agent_add_creates_the_box_the_runtime_the_package_and_a_shim() {
    let t = T::new().user();
    let r = t.ok(&["agent", "add", "claude"]);
    let prefix = t.h(".local/share/pulsar/agents");
    assert_eq!(
        t.log(),
        format!(
            "toolbox list --containers
toolbox --assumeyes create agents
toolbox run -c agents sh -c command -v npm
toolbox run -c agents sudo dnf install -y nodejs npm
toolbox run -c agents npm install -g --prefix {prefix} --allow-scripts=@anthropic-ai/claude-code @anthropic-ai/claude-code@latest
toolbox run -c agents sh -c command -v xdg-open
toolbox run -c agents sudo sh -c printf \"#!/bin/sh\\n# pulsar: open links on the host\\nexec flatpak-spawn --host xdg-open \\\"\\$@\\\"\\n\" > /usr/local/bin/xdg-open && chmod 0755 /usr/local/bin/xdg-open
"
        )
    );
    assert_eq!(
        r.out,
        format!(
            "creating toolbox agents
installing npm inside agents
installing Claude Code (Anthropic) (npm @anthropic-ai/claude-code) into {prefix}
wrote {shim}
linked the guide at {guide}
linked skills into {skills}: pulsar-theme
note: {bin} is not on PATH in this shell; Fedora's ~/.bashrc adds it in a new bash shell
done: run `claude` from any terminal
",
            shim = t.h(".local/bin/claude"),
            guide = t.h(".claude/rules/pulsar.md"),
            skills = t.h(".claude/skills"),
            bin = t.h(".local/bin"),
        )
    );
    let shim = t.h(".local/bin/claude");
    assert_eq!(fs::metadata(&shim).unwrap().permissions().mode() & 0o7777, 0o755);
    let cli = t.cli();
    assert_eq!(
        fs::read_to_string(&shim).unwrap(),
        format!(
            "#!/bin/sh
# pulsar-agent-shim
# Claude Code (Anthropic).
# Written by `pulsar agent add claude`; remove with
# `pulsar agent remove claude`. Edits here are overwritten by a rerun.
#
# `pulsar agent run` decides how it starts: in the 'agents' toolbox,
# or sandboxed (pulsar agent sandbox). toolbox forwards only a fixed set of
# environment variables, so an API key exported in this shell does not reach
# the agent there. Log in through the agent instead.
real='{prefix}/bin/claude'
prefix='{prefix}'

# Inside the agents box itself: run the real thing directly, since toolbox
# cannot nest. Inside ANY OTHER container that shares this $HOME (a dev box
# with no node or uv), hop back to the host and start it from there.
if [ -e /run/.containerenv ]; then
    if grep -qx 'name=\"agents\"' /run/.containerenv 2>/dev/null; then
        NPM_CONFIG_PREFIX=\"$prefix\" exec \"$real\" \"$@\"
    fi
    exec flatpak-spawn --host '{cli}' agent run 'claude' -- \"$@\"
fi
exec '{cli}' agent run 'claude' -- \"$@\"
"
        )
    );
    // a second agent reuses the box and the runtime
    fs::write(t.p("toolbox.log"), "").unwrap();
    let r = t.ok(&["agent", "add", "codex"]);
    assert!(r.out.starts_with("using toolbox agents\ninstalling Codex CLI (OpenAI) (npm @openai/codex) into "), "{}", r.out);
    assert!(!t.log().contains("create") && !t.log().contains("dnf install"), "{}", t.log());
    // a rerun is Pulsar's own install again (the package @latest, the shim
    // rewritten), never taken for a native one
    fs::write(t.p("toolbox.log"), "").unwrap();
    let r = t.ok(&["agent", "add", "claude"]);
    assert!(r.out.starts_with("using toolbox agents\ninstalling Claude Code (Anthropic) (npm @anthropic-ai/claude-code) into "), "{}", r.out);
    assert!(t.log().contains("npm install -g --prefix "), "{}", t.log());
}

#[test]
fn a_native_install_is_supported_kept_not_reinstalled_and_given_the_guide() {
    let t = T::new().user();
    fs::create_dir_all(t.p("home/.local/bin")).unwrap();
    write_exe(&t.p("home/.local/bin/claude"), "#!/bin/sh\necho mine\n");
    let r = t.ok(&["agent", "add", "claude"]);
    assert_eq!(
        r.out,
        format!(
            "Claude Code (Anthropic) is already installed by its own installer at {n}
leaving it as it is: it runs on the host, not in the agents toolbox
linked the guide at {g}
linked skills into {s}: pulsar-theme
done; nothing was installed in the toolbox
",
            n = t.h(".local/bin/claude"),
            g = t.h(".claude/rules/pulsar.md"),
            s = t.h(".claude/skills")
        )
    );
    assert_eq!(fs::read_to_string(t.h(".local/bin/claude")).unwrap(), "#!/bin/sh\necho mine\n");
    assert_eq!(link(&t.h(".claude/rules/pulsar.md")), t.s("AGENTS.md"));
    assert!(t.log().is_empty());
    // --list marks it native, with its path
    let r = t.ok(&["agent", "list"]);
    assert!(r.out.contains("\nclaude    claude    npm @anthropic-ai/claude-code      native     Claude Code (Anthropic)\n"), "{}", r.out);
    assert!(r.out.contains(&format!("\nnative installs:\n  claude: {} (its own installer; Pulsar leaves it alone)\n", t.h(".local/bin/claude"))));
    // remove takes back only the guide link
    let r = t.ok(&["agent", "remove", "claude"]);
    assert!(r.out.starts_with(&format!("{} was installed by its own installer; remove it with that installer\n", t.h(".local/bin/claude"))));
    assert_eq!(fs::read_to_string(t.h(".local/bin/claude")).unwrap(), "#!/bin/sh\necho mine\n");
    assert!(fs::symlink_metadata(t.h(".claude/rules/pulsar.md")).is_err());
    assert!(t.log().is_empty());
}

// bash's command -v reads a PATH element that starts with ~ as the home
// folder (PATH="~/x:$PATH" in a profile, environment.d): an install found
// there is native, never installed over.
#[test]
fn a_native_install_on_a_tilde_path_element_is_found_as_bash_finds_it() {
    let mut t = T::new().user();
    fs::create_dir_all(t.p("home/nat")).unwrap();
    write_exe(&t.p("home/nat/claude"), "#!/bin/sh\necho mine\n");
    t.set("PATH", &format!("{}:{}:~/nat", t.s("stub"), t.s("tools")));
    let r = t.ok(&["agent", "add", "claude"]);
    assert!(
        r.out.starts_with(&format!("Claude Code (Anthropic) is already installed by its own installer at {}\n", t.h("nat/claude"))),
        "{}",
        r.all()
    );
    assert!(r.out.ends_with("done; nothing was installed in the toolbox\n"), "{}", r.out);
    assert!(t.log().is_empty(), "{}", t.log());
    assert!(!t.p("home/.local/bin/claude").exists());
    let r = t.ok(&["agent", "list"]);
    assert!(r.out.contains(&format!("  claude: {} (its own installer; Pulsar leaves it alone)\n", t.h("nat/claude"))), "{}", r.out);
}

// write_agent_shim's cli=$(realpath "$SELF") is under set -e: where it
// fails, the add ends there, before a shim that runs '' and before the
// box's xdg-open, the guide, the skills and the MCP entry.
#[test]
fn agent_add_ends_where_realpath_of_the_cli_fails_before_the_shim() {
    let mut t = T::new().user();
    let real = t.s("tools/realpath");
    t.stub("realpath", &format!("#!/bin/sh\n[ \"$1\" = \"$FAIL_REALPATH\" ] && exit 1\nexec {real} \"$@\"\n"));
    let cli = t.cli();
    t.set("FAIL_REALPATH", &cli);
    let r = t.run(&["agent", "add", "claude"]);
    assert_eq!(r.status, 1, "{}", r.all());
    let last = r.out.lines().last().unwrap_or("");
    assert!(last.starts_with("installing Claude Code (Anthropic) (npm @anthropic-ai/claude-code) into "), "{}", r.out);
    assert!(fs::symlink_metadata(t.h(".local/bin/claude")).is_err());
    assert!(!t.log().contains("xdg-open"), "{}", t.log());
    assert!(fs::symlink_metadata(t.h(".claude/rules/pulsar.md")).is_err());
    assert!(!t.p("home/.claude.json").exists());
}

#[test]
fn agent_remove_takes_back_what_it_made_and_nothing_else() {
    let t = T::new().user();
    t.ok(&["agent", "add", "codex"]);
    // the user's own skill beside ours survives
    fs::create_dir_all(t.p("home/.agents/skills/mine")).unwrap();
    fs::write(t.p("toolbox.log"), "").unwrap();
    let r = t.ok(&["agent", "remove", "codex"]);
    let prefix = t.h(".local/share/pulsar/agents");
    assert_eq!(
        r.out,
        format!(
            "removed {}
removed the guide link at {}
removed the skill link {}
left in place: the agent's own config and credentials in $HOME, and the agents toolbox (toolbox rm -f agents)
",
            t.h(".local/bin/codex"),
            t.h(".codex/AGENTS.md"),
            t.h(".agents/skills/pulsar-theme")
        )
    );
    assert!(t.log().contains(&format!("toolbox run -c agents npm uninstall -g --prefix {prefix} @openai/codex\n")));
    assert!(t.p("home/.agents/skills/mine").is_dir());
    // a foreign command at the shim path is not ours to remove
    fs::create_dir_all(t.p("home/.local/bin")).unwrap();
    write_exe(&t.p("home/.local/bin/codex"), "#!/bin/sh\necho theirs\n");
    t.ok(&["agent", "remove", "codex"]);
    assert_eq!(fs::read_to_string(t.h(".local/bin/codex")).unwrap(), "#!/bin/sh\necho theirs\n");
}

#[test]
fn agent_add_leaves_an_existing_instructions_file_alone() {
    let t = T::new().user();
    fs::create_dir_all(t.p("home/.codex")).unwrap();
    fs::write(t.p("home/.codex/AGENTS.md"), "mine\n").unwrap();
    let r = t.ok(&["agent", "add", "codex"]);
    assert!(r.out.contains(&format!(
        "{} already exists; left alone. The guide was not linked. To give it the guide, add this line to it:\n  Read {} before changing anything outside the project.\n",
        t.h(".codex/AGENTS.md"),
        t.s("AGENTS.md")
    )), "{}", r.out);
    assert_eq!(fs::read_to_string(t.h(".codex/AGENTS.md")).unwrap(), "mine\n");
    t.ok(&["agent", "remove", "codex"]);
    assert_eq!(fs::read_to_string(t.h(".codex/AGENTS.md")).unwrap(), "mine\n");
}

#[test]
fn agent_add_aider_installs_through_uv_and_reads_the_guide_from_its_shim() {
    let t = T::new().user();
    let r = t.ok(&["agent", "add", "aider"]);
    let prefix = t.h(".local/share/pulsar/agents");
    assert!(r.out.starts_with("note: aider has had no release since February 2026, and reads no MCP servers or skills.\n"));
    assert!(r.out.contains(&format!("the shim passes --read {} whenever the image has it, so aider starts with the guide\n", t.s("AGENTS.md"))));
    assert!(t.log().contains(&format!(
        "toolbox run -c agents env UV_TOOL_DIR={prefix}/uv-tools UV_TOOL_BIN_DIR={prefix}/bin UV_PYTHON_INSTALL_DIR={prefix}/python uv tool install --force --python python3.12 --with pip aider-chat@latest\n"
    )), "{}", t.log());
    let shim = fs::read_to_string(t.h(".local/bin/aider")).unwrap();
    let md = t.s("AGENTS.md");
    assert!(shim.contains(&format!("\nprefix='{prefix}'\n[ -r '{md}' ] && set -- --read '{md}' \"$@\"\n# Inside")), "{shim}");
    // retired, it shows in the list once installed
    let r = t.ok(&["agent", "list"]);
    assert!(r.out.contains("\naider     aider     uv aider-chat                      installed  aider (open source, any provider)\n"), "{}", r.out);
}

#[test]
fn agent_add_links_each_skill_where_that_agent_reads_skills_and_remove_takes_back_only_those() {
    let t = T::new().user();
    for a in ["claude", "codex", "gemini", "agy", "opencode"] {
        t.ok(&["agent", "add", a]);
    }
    let sk = t.s("skills/pulsar-theme");
    for d in [".claude/skills", ".agents/skills", ".gemini/skills", ".gemini/config/skills", ".config/opencode/skills"] {
        assert_eq!(link(&t.h(&format!("{d}/pulsar-theme"))), sk, "{d}");
        // a folder with no SKILL.md is not a skill
        assert!(fs::symlink_metadata(t.h(&format!("{d}/notaskill"))).is_err());
    }
    assert!(fs::symlink_metadata(t.h(".codex/skills/pulsar-theme")).is_err());
    fs::create_dir_all(t.p("home/.claude/skills/mine")).unwrap();
    t.ok(&["agent", "remove", "claude"]);
    assert!(fs::symlink_metadata(t.h(".claude/skills/pulsar-theme")).is_err());
    assert!(t.p("home/.claude/skills/mine").is_dir());
}

#[test]
fn agent_add_never_replaces_a_skill_of_the_users_with_the_same_name() {
    let t = T::new().user();
    fs::create_dir_all(t.p("home/.agents/skills/pulsar-theme")).unwrap();
    fs::write(t.p("home/.agents/skills/pulsar-theme/SKILL.md"), "mine\n").unwrap();
    let r = t.ok(&["agent", "add", "codex"]);
    assert!(r.out.contains(&format!("{} already exists; left alone\n", t.h(".agents/skills/pulsar-theme"))), "{}", r.out);
    assert_eq!(fs::read_to_string(t.h(".agents/skills/pulsar-theme/SKILL.md")).unwrap(), "mine\n");
}

#[test]
fn agent_add_agy_installs_googles_release_checked_against_its_manifest_with_no_runtime() {
    let t = T::new().user();
    let r = t.ok(&["agent", "add", "agy"]);
    let prefix = t.h(".local/share/pulsar/agents");
    let bin = format!("{prefix}/bin/agy");
    assert!(!t.log().contains("dnf install"), "{}", t.log());
    assert!(t.log().contains("curl -fsSL https://agy.test/manifests/linux_"), "{}", t.log());
    let o = Command::new(&bin).arg("x").env("PATH", t.s("tools")).output().unwrap();
    assert_eq!(String::from_utf8_lossy(&o.stdout), "real agy x\n");
    assert_eq!(fs::metadata(&bin).unwrap().permissions().mode() & 0o777, 0o755);
    // no leftovers beside it
    let left: Vec<String> = fs::read_dir(format!("{prefix}/bin")).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(left, vec!["agy".to_string()]);
    assert!(r.out.contains(&format!("linked the guide at {}\n", t.h(".gemini/config/rules/pulsar.md"))));
    // remove takes the binary and its old copies
    fs::write(format!("{bin}.1.old"), "").unwrap();
    t.ok(&["agent", "remove", "agy"]);
    assert!(!Path::new(&bin).exists() && !Path::new(&format!("{bin}.1.old")).exists());
}

#[test]
fn agent_add_agy_refuses_a_download_whose_sha_512_does_not_match() {
    let mut t = T::new().user();
    t.set("AGY_SUM", "00bad");
    let r = t.run(&["agent", "add", "agy"]);
    assert_eq!(r.status, 1);
    assert!(r.err.ends_with("pulsar: the Antigravity CLI download does not match the manifest's SHA-512; nothing was installed\n"), "{}", r.err);
    let prefix = t.h(".local/share/pulsar/agents");
    assert_eq!(fs::read_dir(format!("{prefix}/bin")).unwrap().count(), 0);
    assert!(!t.p("home/.local/bin/agy").exists());
}

#[test]
fn agy_gets_the_guide_from_a_rules_file_it_loads_and_loses_only_that_file() {
    let t = T::new().user();
    t.ok(&["agent", "add", "agy"]);
    let f = t.h(".gemini/config/rules/pulsar.md");
    assert_eq!(fs::read_to_string(&f).unwrap(), format!("---\ntrigger: always_on\n---\n\n@[Pulsar machine guide]({})\n", t.s("AGENTS.md")));
    let r = t.ok(&["agent", "add", "agy"]);
    assert!(r.out.contains(&format!("the guide is already linked at {f}\n")), "{}", r.out);
    t.ok(&["agent", "remove", "agy"]);
    assert!(!Path::new(&f).exists());
    // the user's own file there stays
    fs::write(&f, "my rules\n").unwrap();
    t.ok(&["agent", "add", "agy"]);
    t.ok(&["agent", "remove", "agy"]);
    assert_eq!(fs::read_to_string(&f).unwrap(), "my rules\n");
}

#[test]
fn agent_list_json_says_which_agents_read_the_guide_and_the_line_that_gives_it_to_the_rest() {
    let t = T::new().user();
    fs::create_dir_all(t.p("home/.codex")).unwrap();
    fs::write(t.p("home/.codex/AGENTS.md"), "mine\n").unwrap();
    t.ok(&["agent", "add", "claude"]);
    let r = t.ok(&["--json", "agent", "list"]);
    assert!(r.out.contains(&format!(
        "\"name\": \"claude\",\n    \"command\": \"claude\",\n    \"installer\": \"npm\",\n    \"package\": \"@anthropic-ai/claude-code\",\n    \"description\": \"Claude Code (Anthropic)\",\n    \"state\": \"installed\",\n    \"guide\": {{\n      \"state\": \"linked\",\n      \"file\": \"{}\",\n      \"line\": \"\"\n    }}",
        t.h(".claude/rules/pulsar.md")
    )), "{}", r.out);
    assert!(r.out.contains(&format!(
        "\"state\": \"available\",\n    \"guide\": {{\n      \"state\": \"add-line\",\n      \"file\": \"{}\",\n      \"line\": \"Read {} before changing anything outside the project.\"\n    }}",
        t.h(".codex/AGENTS.md"),
        t.s("AGENTS.md")
    )), "{}", r.out);
    assert!(r.out.contains(&format!("\"guide\": {{\n      \"state\": \"unlinked\",\n      \"file\": \"{}\",", t.h(".gemini/config/rules/pulsar.md"))));
}

// ---------------------------------------------------------------------------
// the pulsar MCP server
// ---------------------------------------------------------------------------

fn mcp_stand_in(t: &mut T) {
    write_exe(&t.p("mcp"), "#!/bin/sh\nprintf 'args=%s\\ncli=%s\\nguide=%s\\n' \"$*\" \"$PULSAR_CLI\" \"$PULSAR_AGENTS_MD\"\n");
    let p = t.s("mcp");
    t.set("PULSAR_MCP", &p);
}

#[test]
fn pulsar_mcp_runs_the_server_the_image_installs_as_a_program_with_the_cli_and_the_guide_named() {
    let mut t = T::new();
    mcp_stand_in(&mut t);
    t.set("PULSAR_AGENTS_MD", "/x/AGENTS.md");
    let r = t.ok(&["mcp"]);
    assert_eq!(r.out, format!("args=\ncli={}\nguide=/x/AGENTS.md\n", t.cli()));
    let r = t.run(&["mcp", "x"]);
    assert_eq!(r.err, "pulsar: 'mcp' takes no arguments (it speaks MCP on stdin/stdout)\n");
    let r = t.ok(&["mcp", "--help"]);
    assert!(r.out.starts_with("usage: pulsar mcp   an MCP server on stdio: doctor, status, manifest, report, crashes,\n"));
    let r = t.run(&["--json", "mcp"]);
    assert_eq!(r.err, "pulsar: 'mcp' has no --json output\n");
    // one that is there but can't be run is not staged
    fs::set_permissions(t.p("mcp"), fs::Permissions::from_mode(0o644)).unwrap();
    let r = t.run(&["mcp"]);
    assert_eq!((r.status, r.err), (1, format!("pulsar: the MCP server is not staged in this image ({})\n", t.s("mcp"))));
}

#[test]
fn agent_add_registers_the_pulsar_mcp_server_with_each_agent_through_the_host_from_the_box() {
    let mut t = T::new().user();
    mcp_stand_in(&mut t);
    fs::write(t.p("home/.claude.json"), "{\"numStartups\": 2}\n").unwrap();
    for a in ["claude", "gemini", "agy", "opencode", "codex"] {
        t.ok(&["agent", "add", a]);
    }
    let cli = t.cli();
    let entry = format!("\"command\": \"flatpak-spawn\",\n      \"args\": [\n        \"--host\",\n        \"{cli}\",\n        \"mcp\"\n      ]");
    let claude = fs::read_to_string(t.h(".claude.json")).unwrap();
    assert!(claude.contains("\"numStartups\": 2") && claude.contains("\"type\": \"stdio\"") && claude.contains(&entry), "{claude}");
    assert!(fs::read_to_string(t.h(".gemini/settings.json")).unwrap().contains(&entry));
    assert!(fs::read_to_string(t.h(".gemini/config/mcp_config.json")).unwrap().contains(&entry));
    let oc = fs::read_to_string(t.h(".config/opencode/opencode.json")).unwrap();
    assert!(oc.contains("\"type\": \"local\"") && oc.contains("\"enabled\": true"), "{oc}");
    assert_eq!(
        fs::read_to_string(t.h(".codex/config.toml")).unwrap(),
        format!("# pulsar-mcp: written by pulsar agent add codex\n[mcp_servers.pulsar]\ncommand = \"flatpak-spawn\"\nargs = [\"--host\",\"{cli}\",\"mcp\"]\n")
    );
    // and back out, leaving everything else
    let mut toml = fs::OpenOptions::new().append(true).open(t.h(".codex/config.toml")).unwrap();
    std::io::Write::write_all(&mut toml, b"\n[profile.mine]\nmodel = \"x\"\n").unwrap();
    let r = t.ok(&["agent", "remove", "claude"]);
    assert!(r.out.contains(&format!("removed the pulsar MCP server from {}\n", t.h(".claude.json"))));
    t.ok(&["agent", "remove", "codex"]);
    assert_eq!(fs::read_to_string(t.h(".claude.json")).unwrap(), "{\n  \"numStartups\": 2,\n  \"mcpServers\": {}\n}\n");
    assert_eq!(fs::read_to_string(t.h(".codex/config.toml")).unwrap(), "[profile.mine]\nmodel = \"x\"\n");
}

#[test]
fn a_pulsar_mcp_entry_the_user_wrote_is_theirs_not_replaced_not_removed() {
    let mut t = T::new().user();
    mcp_stand_in(&mut t);
    let mine = "{\"mcpServers\":{\"pulsar\":{\"command\":\"my-own-thing\"}}}\n";
    fs::write(t.p("home/.claude.json"), mine).unwrap();
    let r = t.ok(&["agent", "add", "claude"]);
    assert!(r.out.contains(&format!("{} already has an MCP server named pulsar; left alone\n", t.h(".claude.json"))), "{}", r.out);
    t.ok(&["agent", "remove", "claude"]);
    assert_eq!(fs::read_to_string(t.h(".claude.json")).unwrap(), mine);
    // one that isn't JSON is said so, and left
    fs::write(t.p("home/.claude.json"), "nope\n").unwrap();
    let r = t.ok(&["agent", "add", "claude"]);
    assert!(r.out.contains(&format!("{} is not JSON; add the pulsar MCP server to it yourself\n", t.h(".claude.json"))), "{}", r.out);
}

#[test]
fn a_native_installs_mcp_entry_runs_pulsar_on_the_host_directly() {
    let mut t = T::new().user();
    mcp_stand_in(&mut t);
    t.stub("claude", "#!/bin/sh\n");
    t.ok(&["agent", "add", "claude"]);
    let c = fs::read_to_string(t.h(".claude.json")).unwrap();
    assert!(c.contains(&format!("\"command\": \"{}\",\n      \"args\": [\n        \"mcp\"\n      ]", t.cli())), "{c}");
}

// ---------------------------------------------------------------------------
// guard
// ---------------------------------------------------------------------------

fn guard_env(t: &mut T) {
    fs::write(t.p("guard.rules"), "// pulsar agent guard\npolkit.addRule(function () {});\n").unwrap();
    let (r, d) = (t.s("guard.rules"), t.s("rules.d"));
    t.set("PULSAR_GUARD_RULE", &r);
    t.set("PULSAR_POLKIT_RULES_DIR", &d);
}

#[test]
fn agent_guard_on_and_off_refuse_a_normal_user_its_status_and_help_need_no_root() {
    let mut t = T::new().user();
    guard_env(&mut t);
    let r = t.run(&["agent", "guard", "on"]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: 'agent guard on' needs root. Run: sudo pulsar agent guard on\n"));
    let r = t.run(&["agent", "guard", "off"]);
    assert_eq!(r.err, "pulsar: 'agent guard off' needs root. Run: sudo pulsar agent guard off\n");
    let r = t.ok(&["agent", "guard", "--help"]);
    assert!(r.out.contains("sudo pulsar agent guard off  remove the rule"), "{}", r.out);
    let r = t.run(&["agent", "guard", "on", "off"]);
    assert_eq!(r.err, "pulsar: usage: pulsar agent guard [on | off]\n");
    let r = t.run(&["agent", "guard", "maybe"]);
    assert_eq!(r.err, "pulsar: unknown guard command: maybe (see: pulsar agent guard --help)\n");
}

#[test]
fn agent_guard_on_installs_the_rule_once_and_off_takes_it_back() {
    if !root() {
        return; // on and off need root
    }
    let mut t = T::new();
    guard_env(&mut t);
    let dest = t.s("rules.d/guard.rules");
    let r = t.ok(&["agent", "guard", "on"]);
    assert_eq!(
        r.out,
        format!("guard on: installed {dest}\nthese now ask for the admin password:\n  rpm-ostree install/uninstall, rollback, cleanup\n  flatpak install/uninstall (system; --user is unaffected)\nupdates are not gated. check: pulsar agent guard\n")
    );
    assert_eq!(fs::read(&dest).unwrap(), fs::read(t.p("guard.rules")).unwrap());
    assert_eq!(fs::metadata(&dest).unwrap().permissions().mode() & 0o777, 0o644);
    assert_eq!(t.ok(&["agent", "guard", "on"]).out, format!("guard is already on ({dest})\n"));
    assert_eq!(t.ok(&["agent", "guard", "off"]).out, format!("guard off: removed {dest}\n"));
    assert!(!Path::new(&dest).exists());
    assert_eq!(t.ok(&["agent", "guard", "off"]).out, format!("guard is already off (no {dest})\n"));
    // never overwrites or removes a rule it did not write
    fs::write(&dest, "// the admin's own\n").unwrap();
    let r = t.run(&["agent", "guard", "on"]);
    assert_eq!(r.err, format!("pulsar: {dest} exists and is not ours; leaving it alone\n"));
    let r = t.run(&["agent", "guard", "off"]);
    assert_eq!(r.err, format!("pulsar: {dest} is not the rule 'agent guard' installs; leaving it alone\n"));
    assert_eq!(fs::read_to_string(&dest).unwrap(), "// the admin's own\n");
    // and checking needs your own session
    let r = t.run(&["agent", "guard"]);
    assert_eq!(r.err, "pulsar: 'agent guard' checks your session; drop the sudo\n");
}

#[test]
fn agent_guard_bare_reports_what_polkit_answers() {
    let t = T::new().user();
    // layering is still silent, Flatpak installs already ask
    t.stub("pkcheck", "#!/bin/sh\ncase \"$2\" in *Flatpak*) exit 2 ;; *) exit 0 ;; esac\n");
    let r = t.ok(&["agent", "guard"]);
    assert_eq!(
        r.out,
        "guard: partial

  org.projectatomic.rpmostree1.install-uninstall-packages    no prompt
  org.projectatomic.rpmostree1.rollback                      no prompt
  org.projectatomic.rpmostree1.cleanup                       no prompt
  org.freedesktop.Flatpak.app-install                        asks for a password
  org.freedesktop.Flatpak.app-uninstall                      asks for a password
"
    );
    let r = t.ok(&["--json", "agent", "guard"]);
    assert!(r.out.starts_with("{\n  \"state\": \"partial\",\n  \"actions\": [\n    {\n      \"id\": \"org.projectatomic.rpmostree1.install-uninstall-packages\",\n      \"answer\": \"yes\"\n    },"), "{}", r.out);
    t.stub("pkcheck", "#!/bin/sh\nexit 1\n");
    assert!(t.ok(&["agent"]).out.ends_with("guard    on: layering, rollback, cleanup and system Flatpak installs and removals ask for a password\n"));
}

// ---------------------------------------------------------------------------
// default and ask
// ---------------------------------------------------------------------------

/// a native agent that writes down how it was started, one argument a line
fn fake_agent(t: &T, name: &str) {
    fs::create_dir_all(t.p("home/.local/bin")).unwrap();
    write_exe(
        &t.p(&format!("home/.local/bin/{name}")),
        &format!("#!/bin/sh\nfor x in \"$@\"; do printf '%s\\n' \"$x\"; done > {}\n", t.s("agent.args")),
    );
}

/// agent ask's report is pulsar report run again, with its own jq programs:
/// jq is the report's stand-in, which hands this file's programs on.
fn report_jq(t: &mut T) {
    t.stub("agents-jq", JQ);
    t.stub("jq", JQ_REPORT);
    fs::write(t.p("stub/jq-report.redact"), JQ_REPORT_REDACT).unwrap();
    let next = t.s("stub/agents-jq");
    t.set("JQ_NEXT", &next);
}

fn crash_env(t: &T) {
    let uid = if t.as_user { 65534 } else { unsafe { libc::geteuid() } };
    fs::write(
        t.p("cores.json"),
        format!(
            "[{{\"pid\": 404, \"uid\": {uid}, \"time\": 1700000001000000, \"sig\": 11, \"exe\": \"/usr/bin/wireplumber\"}},
 {{\"pid\": 505, \"uid\": {uid}, \"time\": 1700000002000000, \"sig\": 6, \"exe\": \"/opt/x/ignored-thing\"}},
 {{\"pid\": 606, \"uid\": 4321, \"time\": 1700000003000000, \"sig\": 6, \"exe\": \"/usr/bin/theirs\"}}]\n"
        ),
    )
    .unwrap();
    t.stub("coredumpctl", &format!("#!/bin/sh\necho \"coredumpctl $*\" >> {}\ncat {}\n", t.s("toolbox.log"), t.s("cores.json")));
    fs::create_dir_all(t.p("home/.config/pulsar")).unwrap();
    fs::write(t.p("home/.config/pulsar/crash-ignore"), "# programs\n  ignored-thing  # noisy\n").unwrap();
    fs::write(t.p("stat"), "cpu 1 2 3\nbtime 1700000000\n").unwrap();
}

#[test]
fn agent_ask_starts_the_agent_on_a_private_report_with_the_crash_and_the_rule() {
    let mut t = T::new().user();
    let stat = t.s("stat");
    t.set("PULSAR_PROC_STAT", &stat);
    crash_env(&t);
    report_jq(&mut t);
    fake_agent(&t, "claude");
    let r = t.ok(&["agent", "ask", "--crash", "latest"]);
    let args = t.read("agent.args");
    assert_eq!(args.lines().count(), 1, "{args}");
    // the latest not ignored, this boot's (the stand-in coredumpctl gives
    // the report no executable: "a program")
    assert!(args.contains(" Its crash section is a program crashing (PID 404): "), "{args}");
    assert!(args.ends_with(" Do not change the system without asking me first.\n"));
    let file = t.s("run/pulsar/report-");
    assert!(args.starts_with(&format!("Read {file}")), "{args}");
    let f = args["Read ".len()..].split(':').next().unwrap().to_string();
    assert_eq!(r.err, format!("writing a redacted report to {f}\n"));
    assert_eq!(fs::metadata(&f).unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(fs::metadata(t.p("run/pulsar")).unwrap().permissions().mode() & 0o777, 0o700);
    // the report is the CLI's own (pulsar report, run again), with the crash
    // named: its crash section asked coredumpctl for 404
    let rep = fs::read_to_string(&f).unwrap();
    assert!(rep.starts_with("{\n  \"report\": {\n    \"schema\": 1,\n"), "{rep}");
    assert!(rep.contains("\n  \"crash\": {\n    \"executable\": null,\n"), "{rep}");
    assert!(t.log().contains("coredumpctl -1 info --no-pager 404\n"), "{}", t.log());
    assert!(!t.p("sh.log").exists(), "nothing went to the bash");
    assert!(t.log().contains("coredumpctl list --json=short --no-pager --since=@1700000000\n"), "{}", t.log());
    // a question replaces the default ask, and no crash means no crash section
    t.ok(&["agent", "ask", "why", "is", "my", "fan", "loud"]);
    let args = t.read("agent.args");
    assert!(args.ends_with(" why is my fan loud Do not change the system without asking me first.\n"), "{args}");
    assert!(!args.contains("crash"));
    // a PID: any boot's, this user's, ignored or not
    t.ok(&["agent", "ask", "--crash=505", "why"]);
    assert!(t.read("agent.args").contains("(PID 505)"));
    let r = t.run(&["agent", "ask", "--crash", "606"]);
    assert_eq!(r.err, "pulsar: no crash of yours with PID 606 (see: coredumpctl list)\n");
    let r = t.run(&["agent", "ask", "--crash", "abc"]);
    assert_eq!(r.err, "pulsar: --crash wants a PID or 'latest' (got: abc)\n");
}

#[test]
fn agent_ask_hands_each_agent_its_prompt_the_way_that_agent_takes_one() {
    let mut t = T::new().user();
    report_jq(&mut t);
    for a in ["agy", "opencode", "aider"] {
        fake_agent(&t, a);
    }
    t.ok(&["agent", "ask", "--with", "agy", "hello"]);
    assert_eq!(t.read("agent.args").lines().next(), Some("-i"));
    t.ok(&["agent", "ask", "--with=opencode", "hello"]);
    let a = t.read("agent.args");
    let l: Vec<&str> = a.lines().collect();
    assert_eq!(l[0], "--prompt");
    assert!(l[1].ends_with(" hello Do not change the system without asking me first."));
    let r = t.ok(&["agent", "ask", "--with", "aider", "hello"]);
    let a = t.read("agent.args");
    assert_eq!(a.lines().next(), Some("--read"));
    assert!(r.err.contains("paste this into aider:\n\nRead ") && r.err.ends_with(" hello Do not change the system without asking me first.\n\n"), "{}", r.err);
    let r = t.run(&["agent", "ask", "--frob"]);
    assert_eq!(r.err, "pulsar: unknown option: --frob (see: pulsar agent --help)\n");
    let r = t.run(&["agent", "ask", "--with", "copilot"]);
    assert_eq!(r.err, "pulsar: copilot is not installed (pulsar agent add copilot)\n");
    let r = t.run(&["--json", "agent", "ask"]);
    assert_eq!(r.err, "pulsar: 'agent ask' has no --json output\n");
}

#[test]
fn agent_default_the_only_one_installed_else_the_one_chosen_else_it_asks() {
    let t = T::new().user();
    let r = t.run(&["agent", "default"]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: no default agent: pulsar agent default <name> (or install exactly one)\n"));
    fake_agent(&t, "claude");
    assert_eq!(t.ok(&["agent", "default"]).out, "claude\n");
    fake_agent(&t, "codex");
    let r = t.run(&["agent", "ask", "hello"]);
    assert_eq!(r.err, "pulsar: no agent chosen: pulsar agent default <name>, or --with <name> (installed: claude codex)\n");
    assert_eq!(t.ok(&["agent", "default", "codex"]).out, "default agent: codex\n");
    assert_eq!(t.read("home/.config/pulsar/agent"), "codex\n");
    assert_eq!(t.ok(&["agent", "default"]).out, "codex\n");
    let r = t.run(&["agent", "default", "agy"]);
    assert_eq!(r.err, "pulsar: agy is not installed (pulsar agent add agy)\n");
    let r = t.run(&["agent", "default", "copilot"]);
    assert_eq!(r.err, "pulsar: unknown agent: copilot (known: claude codex agy opencode)\n");
    let r = t.run(&["agent", "default", "a", "b"]);
    assert_eq!(r.err, "pulsar: usage: pulsar agent default [name]\n");
}

// ---------------------------------------------------------------------------
// the agents' tmux: hooks, sizes, seen
// ---------------------------------------------------------------------------

fn tmux_calls(t: &T) -> Vec<String> {
    t.read("tmux/calls")
        .lines()
        .filter_map(|l| {
            let a = l.split("\"args\": ").nth(1)?.split(", \"env\"").next()?.to_string();
            Some(a)
        })
        .collect()
}

fn tmux_state(t: &T, file: &str, text: &str) {
    fs::create_dir_all(t.p("tmux/pulsar-agents")).unwrap();
    fs::write(t.p(&format!("tmux/pulsar-agents/{file}")), text).unwrap();
}

#[test]
fn agent_hooks_pulsars_own_at_an_index_of_their_own_your_hooks_stay_an_older_pulsars_agent_seen_ones_go() {
    let t = T::new().user();
    let r = t.run(&["agent", "hooks"]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: no agents' tmux server is running\n"));
    tmux_state(&t, "up", "");
    tmux_state(
        &t,
        "hooks.json",
        r#"{"client-attached[3]": "display mine", "client-focus-in[0]": "run-shell -b \"'/usr/bin/pulsar' agent seen #{session_name}\"", "client-session-changed[0]": "display 'also mine'"}"#,
    );
    t.ok(&["agent", "hooks"]);
    let h = t.read("tmux/pulsar-agents/hooks.json");
    let cli = t.cli();
    assert!(h.contains("\"client-attached[3]\": \"display mine\""), "{h}");
    assert!(h.contains("\"client-session-changed[0]\": \"display 'also mine'\""), "{h}");
    assert!(!h.contains("agent seen"), "{h}");
    for x in ["client-attached", "client-session-changed", "session-closed"] {
        assert!(h.contains(&format!("\"{x}[41]\": \"run-shell -b ''\\\"'\\\"'{cli}'\\\"'\\\"' agent sizes'\"")), "{x}: {h}");
    }
    // the bell: only the real session acts, not the app's views; the
    // command quoted for the shell, then for tmux
    assert!(h.contains("\"alert-bell\": \"if-shell -F '#{!:#{m:*~*,#{session_name}}}' 'run-shell -b "), "{h}");
    assert!(h.contains(&format!("{cli}'")) && h.contains(" agent notify #{session_name}'"), "{h}");
    // the agents' own server, by its socket
    assert!(tmux_calls(&t).iter().all(|a| a.starts_with("[\"-L\", \"pulsar-agents\", ")));
}

#[test]
fn agent_seen_a_sessions_waiting_cleared_by_name_nothing_else_names_only() {
    let t = T::new();
    t.ok(&["agent", "seen", "a"]);
    assert_eq!(tmux_calls(&t), vec!["[\"-L\", \"pulsar-agents\", \"set-option\", \"-u\", \"-t\", \"=a:\", \"@pulsar-alert\"]"]);
    for bad in ["-t", "a;b", ""] {
        let r = t.run(&["agent", "seen", bad]);
        assert_eq!((r.status, r.err.as_str()), (1, "pulsar: usage: pulsar agent seen <session> (tmux runs this)\n"), "{bad}");
    }
}

#[test]
fn agent_sizes_a_window_follows_its_smallest_client_while_the_app_has_a_view_on_it_tmuxs_default_otherwise() {
    let mut t = T::new();
    let s = t.s("sessions");
    t.set("PULSAR_AGENT_SESSIONS", &s);
    tmux_state(&t, "sessions", "a\nba\nba~app1\n");
    t.ok(&["agent", "sizes"]);
    let c = tmux_calls(&t);
    assert!(c.contains(&"[\"-L\", \"pulsar-agents\", \"set-option\", \"-wu\", \"-t\", \"@a\", \"window-size\"]".to_string()), "{c:?}");
    assert!(c.contains(&"[\"-L\", \"pulsar-agents\", \"set-option\", \"-w\", \"-t\", \"@ba\", \"window-size\", \"smallest\"]".to_string()), "{c:?}");
    // a view is never sized itself
    assert!(!c.iter().any(|x| x.contains("ba~app1:")), "{c:?}");
    assert!(t.p("sessions/.sizes.lock").exists());
}

#[test]
fn agent_sizes_view_another_machines_app_marks_its_hidden_view_found_by_its_tag_ignore_size_there_and_shown_again() {
    let t = T::new();
    tmux_state(&t, "clients", "a~app1\t/dev/pts/1\nb~app2\t/dev/pts/2\n");
    tmux_state(&t, "view-a~app1", "t1\n");
    tmux_state(&t, "view-b~app2", "t2\n");
    t.ok(&["agent", "sizes", "--view", "t1", "hidden"]);
    let c = tmux_calls(&t);
    let refresh: Vec<&String> = c.iter().filter(|x| x.contains("refresh-client")).collect();
    assert_eq!(refresh, vec!["[\"-L\", \"pulsar-agents\", \"refresh-client\", \"-t\", \"/dev/pts/1\", \"-f\", \"ignore-size\"]"]);
    fs::remove_file(t.p("tmux/calls")).unwrap();
    t.ok(&["agent", "sizes", "--view", "t2", "shown"]);
    assert!(tmux_calls(&t).contains(&"[\"-L\", \"pulsar-agents\", \"refresh-client\", \"-t\", \"/dev/pts/2\", \"-f\", \"!ignore-size\"]".to_string()));
    for bad in [vec!["--view", "t 1", "hidden"], vec!["--view", "t1", "maybe"], vec!["--view"]] {
        let mut a = vec!["agent", "sizes"];
        a.extend(bad.iter());
        let r = t.run(&a);
        assert_eq!((r.status, r.err.as_str()), (1, "pulsar: usage: pulsar agent sizes [--view <tag> shown|hidden]\n"), "{bad:?}");
    }
}

#[test]
fn what_agents_sh_does_not_answer_is_the_fronts_own_error() {
    let t = T::new().user();
    // an agent subcommand nobody knows: cli/lib/agents.sh's words
    let r = t.run(&["agent", "frob"]);
    assert_eq!((r.status, r.out.as_str(), r.err.as_str()), (1, "", "pulsar: unknown agent command: frob (see: pulsar agent --help)\n"));
    // attach is the front's (tmux.rs): its own refusals
    let r = t.run(&["agent", "attach", "--json"]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: 'agent attach' has no --json output\n"));
    let r = t.run(&["agent", "attach", "a/b"]);
    assert_eq!((r.status, r.err.as_str()), (1, "pulsar: not a session name: 'a/b'\n"));
    assert!(!t.p("sh.log").exists());
}
