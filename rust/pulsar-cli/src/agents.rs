//! pulsar agent: the agents' own commands. The machine guide (`agent
//! guide`), installing a coding agent CLI in the agents toolbox and taking
//! it off again (`agent list | add | remove`), with the guide, the image's
//! skills and the pulsar MCP server registered where each agent reads them;
//! `agent guard`, bare `agent`, its help, `agent default` and `agent ask`;
//! the agents' tmux hooks (`agent hooks | sizes | seen`); and `pulsar mcp`.
//!
//! Each runs the same external commands, by the same names and with the
//! same arguments, as agents.sh did: toolbox (and npm, dnf, uv, sh and
//! sudo inside the box through it), curl, sha512sum, tar, uname, jq with
//! the same programs, mkdir, ln, rm, mktemp, chmod, mv, grep and awk on
//! files, cmp, install, restorecon, pkcheck, id, realpath, date, head,
//! coredumpctl, git, timeout, tmux and flock. What bash did to text in
//! memory (the agents table, the guard answers, a crash row's fields) is
//! done here. A file an agent can write is read through safe_fs.py, as
//! file_text did, from the bash CLI's own lib folder.
//!
//! (Port of cli/lib/agents.sh, with what it uses from sandbox.sh
//! (project_root, setting_resolve), report.sh (crash_resolve and the crash
//! rows it reads), sessions.sh (atmux, agent_tmux_hooks) and common.sh
//! (need_root, sq, tq, file_text).)

use crate::common::{self, die, env_or, env_str, errexit, exit, home, out};
use crate::run::{self, Input, Output, Stage};
use std::ffi::OsString;
use std::process::{Command, Stdio};

// ---------------------------------------------------------------------------
// Where things are: each read from its PULSAR_* override, as the globals of
// agents.sh, sandbox.sh, sessions.sh and report.sh were.
// ---------------------------------------------------------------------------

/// `${VAR:-$HOME/<rel>}`
fn xdg(var: &str, rel: &str) -> String {
    env_or(var, &format!("{}/{rel}", home()))
}

/// The machine's briefing for a coding agent, in the image.
pub fn agents_md() -> String {
    env_or("PULSAR_AGENTS_MD", "/usr/share/pulsar/AGENTS.md")
}

fn agent_box() -> String {
    env_or("PULSAR_AGENT_BOX", "agents")
}

fn agent_prefix() -> String {
    env_or("PULSAR_AGENT_PREFIX", &format!("{}/pulsar/agents", xdg("XDG_DATA_HOME", ".local/share")))
}

fn agent_shims() -> String {
    env_or("PULSAR_AGENT_SHIMS", &format!("{}/.local/bin", home()))
}

fn skills_dir() -> String {
    env_or("PULSAR_SKILLS", "/usr/share/pulsar/skills")
}

fn mcp_tool() -> String {
    env_or("PULSAR_MCP", "/usr/libexec/pulsar/pulsar-mcp")
}

fn config_home() -> String {
    xdg("XDG_CONFIG_HOME", ".config")
}

fn codex_home() -> String {
    xdg("CODEX_HOME", ".codex")
}

fn agy_manifests() -> String {
    env_or("PULSAR_AGY_MANIFESTS", "https://antigravity-cli-auto-updater-974169037036.us-central1.run.app/manifests")
}

fn guard_rule() -> String {
    env_or("PULSAR_GUARD_RULE", "/usr/share/pulsar/polkit/49-pulsar-guard.rules")
}

fn polkit_rules_dir() -> String {
    env_or("PULSAR_POLKIT_RULES_DIR", "/etc/polkit-1/rules.d")
}

fn agent_default_file() -> String {
    env_or("PULSAR_AGENT_DEFAULT", &format!("{}/pulsar/agent", config_home()))
}

fn agent_conf() -> String {
    env_or("PULSAR_AGENT_CONF", &format!("{}/pulsar/agent.conf", config_home()))
}

fn agent_projects() -> String {
    env_or("PULSAR_AGENT_PROJECTS", &format!("{}/pulsar/agent-projects", config_home()))
}

fn agent_sessions() -> String {
    env_or("PULSAR_AGENT_SESSIONS", &format!("{}/pulsar/agents", xdg("XDG_STATE_HOME", ".local/state")))
}

fn crash_ignore_file() -> String {
    env_or("PULSAR_CRASH_IGNORE", &format!("{}/pulsar/crash-ignore", config_home()))
}

const SHIM_MARK: &str = "# pulsar-agent-shim";
const GUARD_MARKER: &str = "pulsar agent guard";
const GUARD_ACTIONS: &[&str] = &[
    "org.projectatomic.rpmostree1.install-uninstall-packages",
    "org.projectatomic.rpmostree1.rollback",
    "org.projectatomic.rpmostree1.cleanup",
    "org.freedesktop.Flatpak.app-install",
    "org.freedesktop.Flatpak.app-uninstall",
];

// name <TAB> command <TAB> installer <TAB> package <TAB> prompt <TAB>
// description. installer: npm or uv (the package, inside the box), or
// download (the vendor's own release manifest; agy publishes no package).
// prompt is how `agent ask` hands it a first message and stays
// interactive: arg (a positional prompt), i (-i), prompt (--prompt, sent
// once a model is ready), read (none: the report goes in with --read).
// Deliberately nothing Microsoft-owned: a row here is a default suggestion.
const AGENTS_TABLE: &str = "claude\tclaude\tnpm\t@anthropic-ai/claude-code\targ\tClaude Code (Anthropic)
codex\tcodex\tnpm\t@openai/codex\targ\tCodex CLI (OpenAI)
agy\tagy\tdownload\tantigravity.google\ti\tAntigravity CLI (Google)
opencode\topencode\tnpm\t@opencode/cli\tprompt\topencode (open source, any provider)";

// Rows that are no longer suggested, kept so an install made from them
// still runs, links and comes off again. `agent list` shows one only once
// it is installed, and `agent add` still installs it, with retired_why
// said first.
//   gemini  Google moved free and AI Pro/Ultra accounts to Antigravity CLI
//           on 2026-06-18; Gemini CLI now signs in only Code Assist
//           Standard or Enterprise accounts and paid API or Vertex keys.
//   aider   no release since 0.86.2 (2026-02-12), no commit since 2026-05-22.
const AGENTS_RETIRED: &str = "gemini\tgemini\tnpm\t@google/gemini-cli\ti\tGemini CLI (Google)
aider\taider\tuv\taider-chat\tread\taider (open source, any provider)";

const HELP: &str = include_str!("agent_help.txt");

fn retired_why(name: &str) -> Option<&'static str> {
    match name {
        "gemini" => Some("Gemini CLI no longer signs in free or Google AI Pro/Ultra accounts; those moved to Antigravity CLI (pulsar agent add agy). It still works with a Code Assist Standard or Enterprise account or a paid API key."),
        "aider" => Some("aider has had no release since February 2026, and reads no MCP servers or skills."),
        _ => None,
    }
}

/// One row of the table: A_NAME A_BIN A_METHOD A_PKG A_PROMPT A_DESC.
#[derive(Clone, Debug)]
pub struct Row {
    pub name: String,
    pub bin: String,
    pub method: String,
    pub pkg: String,
    pub prompt: String,
    pub desc: String,
}

/// `IFS=$'\t' read -r` of a row's six fields.
fn parse_row(line: &str) -> Row {
    let f = read_fields(line, &['\t'], 6);
    let g = |i: usize| f.get(i).cloned().unwrap_or_default();
    Row { name: g(0), bin: g(1), method: g(2), pkg: g(3), prompt: g(4), desc: g(5) }
}

/// What `read -r v1 ... vN` leaves in its variables for one line, IFS
/// being only whitespace characters (`ws`): leading and trailing ones
/// gone, a run of them between fields one separator, the last variable
/// taking the rest of the line.
fn read_fields(line: &str, ws: &[char], n: usize) -> Vec<String> {
    let mut rest = line.trim_matches(|c| ws.contains(&c));
    let mut v = Vec::new();
    while v.len() + 1 < n && !rest.is_empty() {
        match rest.find(|c| ws.contains(&c)) {
            Some(i) => {
                v.push(rest[..i].to_string());
                rest = rest[i..].trim_start_matches(|c| ws.contains(&c));
            }
            None => {
                v.push(rest.to_string());
                rest = "";
            }
        }
    }
    if !rest.is_empty() {
        v.push(rest.to_string());
    }
    v
}

/// The row named `name`, suggested or retired; None for an unknown name.
pub fn agent_row(name: &str) -> Option<Row> {
    AGENTS_TABLE.lines().chain(AGENTS_RETIRED.lines()).map(parse_row).find(|r| r.name == name)
}

/// The suggested agents' names, one line, space-separated.
fn agent_names() -> String {
    AGENTS_TABLE.lines().map(|l| l.split('\t').next().unwrap_or("")).collect::<Vec<_>>().join(" ")
}

/// The rows to show and to look through for installs: every suggested one,
/// and a retired one only where it is installed, as Pulsar's or natively.
fn agent_rows() -> Vec<Row> {
    let mut v: Vec<Row> = AGENTS_TABLE.lines().map(parse_row).collect();
    for r in AGENTS_RETIRED.lines().map(parse_row) {
        if is_our_shim(&format!("{}/{}", agent_shims(), r.bin)) || native_launcher(&r.bin).is_some() {
            v.push(r);
        }
    }
    v
}

// ---------------------------------------------------------------------------
// Running things.
// ---------------------------------------------------------------------------

fn cmd(prog: &str, args: &[&str]) -> Command {
    let mut c = Command::new(prog);
    c.args(args);
    c
}

/// A command's status, stdio as the caller's.
fn status(prog: &str, args: &[&str]) -> i32 {
    run::status(&mut cmd(prog, args))
}

/// A command's status, its output thrown away (`>/dev/null 2>&1`).
fn quiet(prog: &str, args: &[&str]) -> i32 {
    run::status_quiet(cmd(prog, args).stdout(Stdio::null()))
}

/// `$(prog args)`: its status and its output.
fn subst(prog: &str, args: &[&str]) -> (i32, String) {
    run::subst(&mut cmd(prog, args), None, false)
}

/// `$(prog args 2>/dev/null)`
fn subst_q(prog: &str, args: &[&str]) -> (i32, String) {
    run::subst(&mut cmd(prog, args), None, true)
}

/// `mkdir -p <dir>`, set -e's exit when it fails.
fn mkdir_p(d: &str) {
    errexit(status("mkdir", &["-p", d]));
}

/// `$(mktemp <template>)`, set -e's exit when it fails.
fn mktemp(template: &str) -> String {
    let (st, t) = subst("mktemp", &[template]);
    errexit(st);
    t
}

/// `grep <args> <file> 2>/dev/null` as a test.
fn grep_q(args: &[&str]) -> bool {
    quiet("grep", args) == 0
}

/// `$(realpath "$SELF")`: this program's own path, resolved.
fn self_real() -> String {
    let s = crate::front::self_path();
    run::subst(Command::new("realpath").arg(&s), None, false).1
}

/// `$(id -u)` as a number; None where it printed something else.
fn uid() -> Option<i64> {
    subst("id", &["-u"]).1.trim().parse().ok()
}

fn need_root(what: &str) {
    if uid() == Some(0) {
        return;
    }
    die(&format!("'{what}' needs root. Run: sudo pulsar {what}"));
}

/// One word for sh: single-quoted, and a ' inside as '\''.
pub fn sq(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// One word for tmux's command parser: single-quoted, and a ' inside as "'".
pub fn tq(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\"'\"'"))
}

/// The folder the bash CLI reads its parts from: beside it (a checkout),
/// else the image's. safe_fs.py is there.
fn pulsar_lib() -> String {
    let sh = crate::front::bash_cli();
    let real = std::fs::canonicalize(&sh).map(|p| p.into_os_string()).unwrap_or(sh);
    let d = format!("{}/lib", common::dirname(&real.to_string_lossy()));
    if common::is_dir(&d) {
        d
    } else {
        "/usr/lib/pulsar/cli".into()
    }
}

/// A plain file's text, read through safe_fs.py (no link followed, a FIFO
/// not waited on, at most `max` bytes); None when it isn't one.
fn file_text(path: &str, max: &str) -> Option<String> {
    let lib = format!("{}/safe_fs.py", pulsar_lib());
    let (st, t) = subst_q("timeout", &["2", "python3", "-I", &lib, "cat", "--max", max, "--", path]);
    (st == 0).then_some(t)
}

/// `command -v name`: the first executable file of that name on PATH, else
/// the first file of that name that isn't a folder; as bash prints it.
fn command_v(name: &str) -> Option<String> {
    let path = env_str("PATH");
    let mut lose = None;
    for d in path.split(':') {
        let d = if d.is_empty() { "." } else { d };
        let p = if d.ends_with('/') { format!("{d}{name}") } else { format!("{d}/{name}") };
        match std::fs::metadata(&p) {
            Ok(m) if m.is_dir() => continue,
            Ok(_) => {
                if common::executable(&p) {
                    return Some(p);
                }
                if lose.is_none() {
                    lose = Some(p);
                }
            }
            Err(_) => continue,
        }
    }
    lose
}

/// An output file opened as `> path` opens it; bash's complaint and None
/// when it can't be.
fn open_out(path: &str) -> Option<std::fs::File> {
    match std::fs::OpenOptions::new().write(true).create(true).truncate(true).open(path) {
        Ok(f) => Some(f),
        Err(e) => {
            eprintln!("pulsar: {path}: {}", common::strerror(&e));
            None
        }
    }
}

/// `prog args > "$tmp" && chmod --reference="$file" "$tmp" && mv "$tmp"
/// "$file"`: a file rewritten in place, atomically. set -e ends the run
/// only when the last of them, mv, fails.
fn rewrite(mut c: Command, tmp: &str, file: &str) {
    let Some(f) = open_out(tmp) else { return };
    c.stdout(f);
    if run::status(&mut c) != 0 {
        return;
    }
    if status("chmod", &[&format!("--reference={file}"), tmp]) != 0 {
        return;
    }
    errexit(status("mv", &[tmp, file]));
}

/// `printf ... >> file`: appended, the file made if it is missing.
fn append(path: &str, data: &str) {
    use std::io::Write;
    let r = std::fs::OpenOptions::new().append(true).create(true).open(path).and_then(|mut f| f.write_all(data.as_bytes()));
    if let Err(e) = r {
        eprintln!("pulsar: {path}: {}", common::strerror(&e));
        exit(1);
    }
}

// ---------------------------------------------------------------------------
// The toolbox, shims and native installs.
// ---------------------------------------------------------------------------

fn box_exists() -> bool {
    let b = agent_box();
    let stages = vec![
        Stage::new("toolbox", &["list", "--containers"]).quiet(),
        Stage::new("awk", &["NR > 1 { print $2 }"]),
        Stage::new("grep", &["-Fxq", &b]),
    ];
    run::pipeline(stages, Input::Inherit, Output::Inherit).0 == 0
}

fn in_box(args: &[&str]) -> Command {
    let mut c = Command::new("toolbox");
    c.args(["run", "-c", &agent_box()]).args(args);
    c
}

/// Ours means it carries the marker. Anything else at that path -- a
/// native installer's launcher, a user's own wrapper -- is not ours to
/// replace.
fn is_our_shim(p: &str) -> bool {
    common::is_file(p) && grep_q(&["-qxF", SHIM_MARK, p])
}

/// An install this recipe did not make: the vendor's own installer, npm -g
/// in some other prefix, a distro package. Supported, not refused: it gets
/// the guide, and is never installed over or removed. Its path.
fn native_launcher(b: &str) -> Option<String> {
    let shim = format!("{}/{b}", agent_shims());
    if (common::exists(&shim) || common::is_link(&shim)) && !is_our_shim(&shim) {
        return Some(shim);
    }
    let found = command_v(b)?;
    if found == shim {
        return None;
    }
    Some(found)
}

// ---------------------------------------------------------------------------
// The guide: where each agent looks for machine-wide guidance of its own
// accord, linked there (a link, so it follows the image), or agy's
// five-line rules file that pulls it in.
// ---------------------------------------------------------------------------

fn agent_context_path(name: &str) -> Option<String> {
    match name {
        "claude" => Some(format!("{}/.claude/rules/pulsar.md", home())),
        "codex" => Some(format!("{}/AGENTS.md", codex_home())),
        "opencode" => Some(format!("{}/opencode/AGENTS.md", config_home())),
        "agy" => Some(format!("{}/.gemini/config/rules/pulsar.md", home())),
        _ => None,
    }
}

/// agy's rules file: exactly this text is ours, anything else is the user's.
fn agy_rule_text() -> String {
    format!("---\ntrigger: always_on\n---\n\n@[Pulsar machine guide]({})\n", agents_md())
}

/// Whether `p` is the guide as Pulsar put it there: a link, or agy's file.
fn is_our_context(r: &Row, p: &str) -> bool {
    if r.name == "agy" {
        match file_text(p, "4096") {
            Some(t) => t == run::subst_text(agy_rule_text().as_bytes()),
            None => false,
        }
    } else {
        common::is_link(p) && readlink(p) == agents_md()
    }
}

/// `$(readlink path)`
fn readlink(p: &str) -> String {
    run::subst(Command::new("readlink").arg(p), None, false).1
}

/// What an agent has of the guide: state, file, line.
///   linked    it reads the guide
///   add-line  Pulsar can't link it: adding <line> to <file> gives it the guide
///   unlinked  nothing there yet; pulsar agent add <name> links it
///   missing   this image has no guide
fn agent_guide_state(r: &Row) -> (String, String, String) {
    let md = agents_md();
    let t = |s: &str, f: &str, l: &str| -> (String, String, String) {
        // as `read -r` takes each line back: no edge whitespace
        let tr = |x: &str| x.trim_matches(|c| c == ' ' || c == '\t').to_string();
        (tr(s), tr(f), tr(l))
    };
    if !common::readable(&md) {
        return t("missing", "", "");
    }
    match r.name.as_str() {
        "gemini" => {
            let conf = format!("{}/.gemini/GEMINI.md", home());
            if common::is_file(&conf) && status("grep", &["-qF", &format!("@{md}"), &conf]) == 0 {
                return t("linked", &conf, "");
            }
            return t("add-line", &conf, &format!("@{md}"));
        }
        "aider" => {
            let conf = format!("{}/.aider.conf.yml", home());
            let shim = format!("{}/{}", agent_shims(), r.bin);
            if is_our_shim(&shim) {
                return t("linked", &shim, "");
            }
            if native_launcher(&r.bin).is_none() {
                return t("unlinked", "", "");
            }
            if common::is_file(&conf) && status("grep", &["-qF", &md, &conf]) == 0 {
                return t("linked", &conf, "");
            }
            return t("add-line", &conf, &format!("read: {md}"));
        }
        _ => {}
    }
    let Some(target) = agent_context_path(&r.name) else { return t("", "", "") };
    if is_our_context(r, &target) {
        t("linked", &target, "")
    } else if common::exists(&target) || common::is_link(&target) {
        // Never overwritten: it is the user's file, and a guide is not
        // worth losing someone's instructions over.
        t("add-line", &target, &format!("Read {md} before changing anything outside the project."))
    } else {
        t("unlinked", &target, "")
    }
}

fn link_agent_context(r: &Row) {
    let (state, file, line) = agent_guide_state(r);
    let md = agents_md();
    if state == "unlinked" && !file.is_empty() {
        mkdir_p(&common::dirname(&file));
        if r.name == "agy" {
            common::write_redirect(&file, agy_rule_text().as_bytes(), None);
        } else {
            errexit(status("ln", &["-s", &md, &file]));
        }
        out(&format!("linked the guide at {file}\n"));
        return;
    }
    match state.as_str() {
        "linked" => {
            if r.name == "aider" && is_our_shim(&file) {
                out(&format!(
                    "the shim passes --read {md} whenever the image has it, so aider starts with the guide\n"
                ));
            } else if is_our_context(r, &file) {
                out(&format!("the guide is already linked at {file}\n"));
            } else {
                out(&format!("the guide is already in {file}\n"));
            }
        }
        "add-line" => {
            if Some(&file) == agent_context_path(&r.name).as_ref() {
                out(&format!(
                    "{file} already exists; left alone. The guide was not linked. To give it the guide, add this line to it:\n  {line}\n"
                ));
            } else {
                out(&format!(
                    "the guide was not linked: {} has no file Pulsar can link it into. To give it the guide, add this line to {file}:\n  {line}\n",
                    r.desc
                ));
            }
        }
        "missing" => out(&format!(
            "this image has no {md} yet; after the next update, rerun this to link the guide\n"
        )),
        _ => {}
    }
}

fn unlink_agent_context(r: &Row) {
    let Some(target) = agent_context_path(&r.name) else { return };
    // Only the link this recipe made. A file the user wrote there stays.
    if is_our_context(r, &target) {
        errexit(status("rm", &["-f", &target]));
        out(&format!("removed the guide link at {target}\n"));
    }
}

// ---------------------------------------------------------------------------
// Skills: /usr/share/pulsar/skills/<name>/SKILL.md, linked one at a time
// into the folder each agent reads skills from, so a user's own skills
// beside them are never touched.
// ---------------------------------------------------------------------------

fn agent_skills_path(name: &str) -> Option<String> {
    match name {
        "claude" => Some(format!("{}/.claude/skills", home())),
        "codex" => Some(format!("{}/.agents/skills", home())),
        "agy" => Some(format!("{}/.gemini/config/skills", home())),
        "gemini" => Some(format!("{}/.gemini/skills", home())),
        "opencode" => Some(format!("{}/opencode/skills", config_home())),
        _ => None,
    }
}

/// Where an older Pulsar linked them, cleaned up on remove.
fn agent_old_skills_path(name: &str) -> Option<String> {
    match name {
        "codex" => Some(format!("{}/skills", codex_home())),
        _ => None,
    }
}

/// `"$dir"/*` (dirs_only: `"$dir"/*/`, each without its last slash), as
/// bash expands it: sorted as bash sorts, no dot files, and the pattern
/// itself when nothing matches.
fn glob(dir: &str, dirs_only: bool) -> Vec<String> {
    let mut v: Vec<String> = match std::fs::read_dir(dir) {
        Ok(rd) => rd
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| !n.starts_with('.'))
            .map(|n| format!("{dir}/{n}"))
            .filter(|p| !dirs_only || common::is_dir(p))
            .collect(),
        Err(_) => Vec::new(),
    };
    v.sort_by(|a, b| crate::disk::collate(a, b));
    if v.is_empty() {
        v.push(format!("{dir}/*"));
    }
    v
}

fn link_agent_skills(r: &Row) {
    let Some(dir) = agent_skills_path(&r.name) else { return };
    let sk = skills_dir();
    if !common::is_dir(&sk) {
        return;
    }
    let mut linked = String::new();
    for s in glob(&sk, true) {
        if !common::readable(&format!("{s}/SKILL.md")) {
            continue;
        }
        let name = common::basename(&s);
        let target = format!("{dir}/{name}");
        if common::is_link(&target) && readlink(&target) == s {
            continue;
        } else if common::exists(&target) || common::is_link(&target) {
            out(&format!("{target} already exists; left alone\n"));
            continue;
        }
        mkdir_p(&dir);
        errexit(status("ln", &["-s", &s, &target]));
        if !linked.is_empty() {
            linked.push_str(", ");
        }
        linked.push_str(&name);
    }
    if !linked.is_empty() {
        out(&format!("linked skills into {dir}: {linked}\n"));
    }
}

fn unlink_agent_skills(r: &Row) {
    let pre = format!("{}/", skills_dir());
    for dir in [agent_skills_path(&r.name), agent_old_skills_path(&r.name)].into_iter().flatten() {
        if !common::is_dir(&dir) {
            continue;
        }
        for l in glob(&dir, false) {
            // only links into the image's skills, never the user's own
            if !common::is_link(&l) {
                continue;
            }
            if readlink(&l).starts_with(&pre) {
                errexit(status("rm", &["-f", &l]));
                out(&format!("removed the skill link {l}\n"));
            }
        }
    }
}

// ---------------------------------------------------------------------------
// mcp -- this machine's facts as MCP tools (rust/pulsar-mcp). `agent add`
// registers it in each agent's own MCP config, as an entry named "pulsar"
// that is written only if none exists and removed only if it is ours. An
// agent in the agents toolbox cannot see /usr/bin/pulsar, so its entry
// starts the server on the host through flatpak-spawn.
// ---------------------------------------------------------------------------

const MCP_HELP: &str = "usage: pulsar mcp   an MCP server on stdio: doctor, status, manifest, report, crashes,
                    update_check, agent_status, theme_list/current/set, and the guide.
                    pulsar agent add registers it with each agent. Nothing in it needs root.
";

pub fn cmd_mcp(args: &[String]) -> ! {
    if matches!(args.first().map(String::as_str), Some("-h" | "--help")) {
        out(MCP_HELP);
        exit(0);
    }
    if !args.is_empty() {
        die("'mcp' takes no arguments (it speaks MCP on stdin/stdout)");
    }
    let tool = mcp_tool();
    if !common::executable(&tool) {
        die(&format!("the MCP server is not staged in this image ({tool})"));
    }
    let cli = self_real();
    std::env::set_var("PULSAR_CLI", cli);
    std::env::set_var("PULSAR_AGENTS_MD", agents_md());
    common::exec(std::ffi::OsStr::new(&tool), &[])
}

/// The command an agent's MCP entry runs, as a JSON array: host or box.
fn mcp_argv_json(box_: bool) -> String {
    let cli = self_real();
    let prog = if box_ { r#"["flatpak-spawn", "--host", $c, "mcp"]"# } else { r#"[$c, "mcp"]"# };
    subst("jq", &["-n", "-c", "--arg", "c", &cli, prog]).1
}

/// `$(jq -n -c --argjson a "$argv" '<program>')`
fn jq_entry(argv: &str, prog: &str) -> String {
    subst("jq", &["-n", "-c", "--argjson", "a", argv, prog]).1
}

/// A JSON config's .<path> gets our entry, only if it has none. Atomic.
fn json_add_entry(file: &str, path: &str, entry: &str) {
    mkdir_p(&common::dirname(file));
    if !common::nonempty(file) {
        common::write_redirect(file, b"{}\n", None);
    }
    if quiet("jq", &["-e", ".", file]) != 0 {
        out(&format!("{file} is not JSON; add the pulsar MCP server to it yourself\n"));
        return;
    }
    let have = run::status(cmd("jq", &["-e", &format!("getpath({path}) != null"), file]).stdout(Stdio::null()));
    if have == 0 {
        out(&format!("{file} already has an MCP server named pulsar; left alone\n"));
        return;
    }
    let tmp = mktemp(&format!("{file}.XXXXXX"));
    rewrite(cmd("jq", &["--argjson", "e", entry, &format!("setpath({path}; $e)"), file]), &tmp, file);
    out(&format!("registered the pulsar MCP server in {file}\n"));
}

/// ...and loses it, only if it is still the one we wrote.
fn json_remove_entry(file: &str, path: &str) {
    if !(common::is_file(file) && quiet("jq", &["-e", ".", file]) == 0) {
        return;
    }
    // ours: it runs pulsar with the argument "mcp" (in whichever shape the
    // agent's config spells a command)
    let ours = format!("getpath({path}) | tostring | (contains(\"pulsar\") and contains(\"\\\"mcp\\\"\"))");
    if quiet("jq", &["-e", &ours, file]) != 0 {
        return;
    }
    let tmp = mktemp(&format!("{file}.XXXXXX"));
    rewrite(cmd("jq", &[&format!("delpaths([{path}])"), file]), &tmp, file);
    out(&format!("removed the pulsar MCP server from {file}\n"));
}

fn register_mcp(box_: bool, r: &Row) {
    if !common::executable(&mcp_tool()) || !common::have("jq") {
        return;
    }
    let argv = mcp_argv_json(box_);
    let h = home();
    match r.name.as_str() {
        "claude" => json_add_entry(
            &format!("{h}/.claude.json"),
            r#"["mcpServers","pulsar"]"#,
            &jq_entry(&argv, r#"{type: "stdio", command: $a[0], args: $a[1:]}"#),
        ),
        "gemini" => json_add_entry(
            &format!("{h}/.gemini/settings.json"),
            r#"["mcpServers","pulsar"]"#,
            &jq_entry(&argv, r#"{command: $a[0], args: $a[1:]}"#),
        ),
        // agy reads its servers from here, not from ~/.gemini/settings.json
        "agy" => json_add_entry(
            &format!("{h}/.gemini/config/mcp_config.json"),
            r#"["mcpServers","pulsar"]"#,
            &jq_entry(&argv, r#"{command: $a[0], args: $a[1:]}"#),
        ),
        "opencode" => json_add_entry(
            &format!("{}/opencode/opencode.json", config_home()),
            r#"["mcp","pulsar"]"#,
            &jq_entry(&argv, r#"{type: "local", command: $a, enabled: true}"#),
        ),
        "codex" => {
            let f = format!("{}/config.toml", codex_home());
            if common::is_file(&f) && quiet("grep", &["-q", r"^\[mcp_servers\.pulsar\]", &f]) == 0 {
                out(&format!("{f} already has an MCP server named pulsar; left alone\n"));
                return;
            }
            mkdir_p(&common::dirname(&f));
            let (st, c) = run::subst(&mut cmd("jq", &["-r", ".[0] | tojson"]), Some(argv.as_bytes()), false);
            errexit(st);
            let gap = if common::nonempty(&f) { "\n" } else { "" };
            let (st, rest) = run::subst(&mut cmd("jq", &["-c", ".[1:]"]), Some(argv.as_bytes()), false);
            errexit(st);
            append(
                &f,
                &format!(
                    "{gap}# pulsar-mcp: written by pulsar agent add codex\n[mcp_servers.pulsar]\ncommand = {c}\nargs = {rest}\n"
                ),
            );
            out(&format!("registered the pulsar MCP server in {f}\n"));
        }
        _ => {}
    }
}

fn unregister_mcp(r: &Row) {
    // and the turn-end hook kept beside it in agy's own config
    if r.name == "agy" {
        agy_turn_hook_remove();
    }
    let h = home();
    match r.name.as_str() {
        "claude" => json_remove_entry(&format!("{h}/.claude.json"), r#"["mcpServers","pulsar"]"#),
        "gemini" => json_remove_entry(&format!("{h}/.gemini/settings.json"), r#"["mcpServers","pulsar"]"#),
        "agy" => json_remove_entry(&format!("{h}/.gemini/config/mcp_config.json"), r#"["mcpServers","pulsar"]"#),
        "opencode" => json_remove_entry(&format!("{}/opencode/opencode.json", config_home()), r#"["mcp","pulsar"]"#),
        "codex" => {
            let f = format!("{}/config.toml", codex_home());
            if !(common::is_file(&f) && quiet("grep", &["-q", "^# pulsar-mcp: written by", &f]) == 0) {
                return;
            }
            let tmp = mktemp(&format!("{f}.XXXXXX"));
            // our comment line, the table header, and its keys up to the next table
            rewrite(
                cmd(
                    "awk",
                    &[
                        "/^# pulsar-mcp: written by/ { skip = 1; next }
                 skip && /^\\[/ && !/^\\[mcp_servers\\.pulsar\\]/ { skip = 0 }
                 !skip",
                        &f,
                    ],
                ),
                &tmp,
                &f,
            );
            out(&format!("removed the pulsar MCP server from {f}\n"));
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// Turn-end bells for the agents that don't take Claude's hooks: each rings
// the bell of the pane it runs in, and tmux's alert-bell hook does the
// rest. agent run (sessions.sh, sandbox.sh) gives them to Codex and agy.
// ---------------------------------------------------------------------------

/// Rings the pane's bell (PULSAR_TTY, which the pane sets).
pub const AGENT_BELL: &str = r#"printf "\a" > "${PULSAR_TTY:-/dev/tty}" 2>/dev/null; exit 0"#;
/// A turn's real end, told apart from any bell an agent's output rings:
/// <session>.turn beside the session's record, then the bell.
pub const AGENT_TURN: &str =
    r#"[ -z "${PULSAR_SESSION_RECORD:-}" ] || : > "${PULSAR_SESSION_RECORD%.session}.turn" 2>/dev/null; "#;

/// Codex runs its `notify` program after every turn: given on its command
/// line (-c, this session only), and only when the user has no notify of
/// their own. The arguments, or none.
#[allow(dead_code)]
pub fn codex_turn_notify() -> Vec<String> {
    let f = format!("{}/config.toml", codex_home());
    if common::is_file(&f) && quiet("grep", &["-qE", "^[[:space:]]*notify[[:space:]]*=", &f]) == 0 {
        return Vec::new();
    }
    vec!["-c".into(), format!("notify=['sh','-c','{AGENT_TURN}{AGENT_BELL}']")]
}

/// agy's Stop hook: at a real turn end in a Pulsar session, mail from other
/// sessions as agy's own "keep going", then the turn's mark and the bell.
const AGY_STOP: &str = r#"p=$(cat); case "$p" in *"\"fullyIdle\":false"*|*"\"fullyIdle\": false"*) exit 0 ;; esac; [ -n "${PULSAR_TTY}${PULSAR_SANDBOX}" ] || exit 0; m="${PULSAR_SESSION_RECORD%.session}.mail"; [ -n "${PULSAR_SESSION_RECORD:-}" ] && [ -f "$m" ] && mv -f "$m" "$m.taken" 2>/dev/null && head -n 1 "$m.taken"; "#;
/// agy's PreInvocation hook: a turn is under way, so the session no longer
/// waits for you.
const AGY_START: &str = r#"cat > /dev/null; [ -n "${TMUX:-}" ] && [ -n "${PULSAR_SESSION_RECORD:-}" ] || exit 0; n=${PULSAR_SESSION_RECORD##*/}; tmux set-option -u -t "=${n%.session}:" @pulsar-alert 2>/dev/null; exit 0"#;

/// Pulsar's entry in agy's hooks.json (its --settings can't add one),
/// beside the user's, named pulsar. Added when an agy session starts.
#[allow(dead_code)]
pub fn agy_turn_hook() {
    if !common::have("jq") {
        return;
    }
    let f = format!("{}/.gemini/config/hooks.json", home());
    let c = format!("{AGY_STOP}{AGENT_TURN}{AGENT_BELL}");
    mkdir_p(&common::dirname(&f));
    if !common::nonempty(&f) {
        common::write_redirect(&f, b"{}\n", None);
    }
    if quiet("jq", &["-e", "type == \"object\"", &f]) != 0 {
        out(&format!("{f} is not JSON; left alone\n"));
        return;
    }
    // ours as this version writes it: nothing to do. An older one of ours
    // (it rings $PULSAR_TTY) is replaced; a "pulsar" entry the user wrote stays.
    let (st, have) = subst_q("jq", &["-r", ".pulsar.Stop[0].command // empty", &f]);
    let have = if st == 0 { have } else { String::new() };
    let (st, had) = subst_q("jq", &["-r", ".pulsar.PreInvocation[0].command // empty", &f]);
    let had = if st == 0 { had } else { String::new() };
    if have == c && had == AGY_START {
        return;
    }
    if quiet("jq", &["-e", ".pulsar", &f]) == 0 && !have.contains("PULSAR_TTY") {
        return;
    }
    let tmp = mktemp(&format!("{f}.XXXXXX"));
    rewrite(
        cmd(
            "jq",
            &[
                "--arg",
                "c",
                &c,
                "--arg",
                "s",
                AGY_START,
                ".pulsar = {Stop: [{type: \"command\", command: $c, timeout: 5}],\n            PreInvocation: [{type: \"command\", command: $s, timeout: 5}]}",
                &f,
            ],
        ),
        &tmp,
        &f,
    );
    out(&format!("added the pulsar turn-end hook to {f}\n"));
}

fn agy_turn_hook_remove() {
    let f = format!("{}/.gemini/config/hooks.json", home());
    if !(common::have("jq") && common::is_file(&f)) {
        return;
    }
    // ours only: a "pulsar" entry the user wrote is theirs
    if quiet("jq", &["-e", ".pulsar.Stop[0].command // \"\" | contains(\"PULSAR_TTY\")", &f]) != 0 {
        return;
    }
    let tmp = mktemp(&format!("{f}.XXXXXX"));
    rewrite(cmd("jq", &["del(.pulsar)", &f]), &tmp, &f);
    out(&format!("removed the pulsar turn-end hook from {f}\n"));
}

// ---------------------------------------------------------------------------
// agent add / remove / list
// ---------------------------------------------------------------------------

fn write_agent_shim(r: &Row) {
    let shims = agent_shims();
    let prefix = agent_prefix();
    let md = agents_md();
    let bx = agent_box();
    let shim = format!("{shims}/{}", r.bin);
    let real = format!("{prefix}/bin/{}", r.bin);
    // aider reads nothing unless told. Decided each time the shim runs, not
    // when it is written.
    let guide = if r.name == "aider" {
        format!("[ -r {} ] && set -- --read {} \"$@\"", sq(&md), sq(&md))
    } else {
        String::new()
    };
    mkdir_p(&shims);
    // NPM_CONFIG_PREFIX travels on the command line because toolbox
    // forwards only a fixed list of variables.
    let cli = self_real();
    let text = format!(
        "#!/bin/sh
{SHIM_MARK}
# {desc}.
# Written by `pulsar agent add {name}`; remove with
# `pulsar agent remove {name}`. Edits here are overwritten by a rerun.
#
# `pulsar agent run` decides how it starts: in the '{bx}' toolbox,
# or sandboxed (pulsar agent sandbox). toolbox forwards only a fixed set of
# environment variables, so an API key exported in this shell does not reach
# the agent there. Log in through the agent instead.
real={real}
prefix={prefix}
{guide}
# Inside the agents box itself: run the real thing directly, since toolbox
# cannot nest. Inside ANY OTHER container that shares this $HOME (a dev box
# with no node or uv), hop back to the host and start it from there.
if [ -e /run/.containerenv ]; then
    if grep -qx 'name=\"{bx}\"' /run/.containerenv 2>/dev/null; then
        NPM_CONFIG_PREFIX=\"$prefix\" exec \"$real\" \"$@\"
    fi
    exec flatpak-spawn --host {cli} agent run {qname} -- \"$@\"
fi
exec {cli} agent run {qname} -- \"$@\"
",
        desc = r.desc,
        name = r.name,
        real = sq(&real),
        prefix = sq(&prefix),
        cli = sq(&cli),
        qname = sq(&r.name),
    );
    common::write_redirect(&shim, text.as_bytes(), None);
    errexit(status("chmod", &["0755", &shim]));
    out(&format!("wrote {shim}\n"));
}

fn agent_list(json: bool) -> ! {
    let shims = agent_shims();
    if json {
        common::need("jq");
        let mut rows = Vec::new();
        for r in agent_rows() {
            let state = if is_our_shim(&format!("{shims}/{}", r.bin)) {
                "installed"
            } else if native_launcher(&r.bin).is_some() {
                "native"
            } else {
                "available"
            };
            // guide: what agent_guide_state says, for the welcome to report
            // after an add without reading add's prose
            let (gs, gf, gl) = agent_guide_state(&r);
            let (_, o) = run::capture(
                &mut cmd(
                    "jq",
                    &[
                        "-n", "-c", "--arg", "n", &r.name, "--arg", "b", &r.bin, "--arg", "m", &r.method, "--arg", "p",
                        &r.pkg, "--arg", "d", &r.desc, "--arg", "s", state, "--arg", "gs", &gs, "--arg", "gf", &gf,
                        "--arg", "gl", &gl,
                        "{name: $n, command: $b, installer: $m, package: $p, description: $d, state: $s,\n                  guide: {state: $gs, file: $gf, line: $gl}}",
                    ],
                ),
                None,
                false,
            );
            rows.extend_from_slice(&o);
        }
        let (st, _) = run::pipeline(vec![Stage::new("jq", &["-s", "."])], Input::Bytes(rows), Output::Inherit);
        errexit(st);
        exit(0);
    }
    out(&format!("{:<9} {:<9} {:<34} {:<10} {}\n", "NAME", "COMMAND", "INSTALL", "STATE", "DESCRIPTION"));
    let mut notes = String::new();
    for r in agent_rows() {
        let mut state = "-";
        if is_our_shim(&format!("{shims}/{}", r.bin)) {
            state = "installed";
        } else if let Some(native) = native_launcher(&r.bin) {
            state = "native";
            notes.push_str(&format!("  {}: {native} (its own installer; Pulsar leaves it alone)\n", r.name));
        }
        out(&format!(
            "{:<9} {:<9} {:<34} {:<10} {}\n",
            r.name,
            r.bin,
            format!("{} {}", r.method, r.pkg),
            state,
            r.desc
        ));
    }
    if !notes.is_empty() {
        out(&format!("\nnative installs:\n{notes}"));
    }
    out(&format!("\nnone is installed by default. toolbox: {}  prefix: {}\n", agent_box(), agent_prefix()));
    exit(0)
}

/// agy publishes no package: its release manifest names a tarball and its
/// SHA-512. Pulsar fetches it into the prefix, checks it and unpacks the
/// one binary; the shim is what goes on PATH.
fn agy_download(dest: &str) {
    for t in ["curl", "jq", "sha512sum", "tar"] {
        common::need(t);
    }
    let (_, m) = subst("uname", &["-m"]);
    let arch = match m.as_str() {
        "x86_64" | "amd64" => "amd64",
        "aarch64" | "arm64" => "arm64",
        _ => {
            let (_, m) = subst("uname", &["-m"]);
            die(&format!("Antigravity CLI has no Linux build for {m}"))
        }
    };
    let (st, manifest) = subst("curl", &["-fsSL", &format!("{}/linux_{arch}.json", agy_manifests())]);
    if st != 0 {
        die("could not fetch the Antigravity CLI release manifest");
    }
    let input = format!("{manifest}\n");
    let field = |prog: &str| -> String {
        let (st, v) = run::subst(&mut cmd("jq", &["-r", prog]), Some(input.as_bytes()), true);
        if st == 0 {
            v
        } else {
            String::new()
        }
    };
    let url = field(".url // empty");
    let sum = field(".sha512 // empty");
    if url.is_empty() || sum.is_empty() {
        die("the Antigravity CLI release manifest has no url or sha512");
    }
    let parent = common::dirname(dest);
    mkdir_p(&parent);
    let (st, tmp) = subst("mktemp", &["-d", &format!("{dest}.XXXXXX")]);
    errexit(st);
    let payload = format!("{tmp}/payload");
    if status("curl", &["-fsSL", "-o", &payload, &url]) != 0 {
        common::rm_tree(&tmp, &parent);
        die(&format!("could not download {url}"));
    }
    let got = match common::open_input(&payload) {
        Some(f) => {
            let (_, o) = run::pipeline(
                vec![Stage::new("sha512sum", &[]), Stage::new("cut", &["-d ", "-f1"])],
                Input::File(f),
                Output::Capture,
            );
            run::subst_text(&o)
        }
        None => String::new(),
    };
    if got != sum {
        common::rm_tree(&tmp, &parent);
        die("the Antigravity CLI download does not match the manifest's SHA-512; nothing was installed");
    }
    if url.contains(".tar.gz") {
        if status("tar", &["-xzf", &payload, "-C", &tmp, "antigravity"]) != 0 {
            common::rm_tree(&tmp, &parent);
            die("the Antigravity CLI archive has no antigravity binary");
        }
        errexit(status("mv", &[&format!("{tmp}/antigravity"), &payload]));
    }
    errexit(status("chmod", &["0755", &payload]));
    errexit(status("mv", &["-f", &payload, dest]));
    if !common::rm_tree(&tmp, &parent) {
        exit(1);
    }
}

/// A program in the box that opens a link opens it on the host: the box
/// has no browser, and an agent's sign-in opens one with xdg-open.
fn box_xdg_open() {
    if run::status(in_box(&["sh", "-c", "command -v xdg-open"]).stdout(Stdio::null()).stderr(Stdio::null())) == 0 {
        return;
    }
    let st = run::status(&mut in_box(&[
        "sudo",
        "sh",
        "-c",
        "printf \"#!/bin/sh\\n# pulsar: open links on the host\\nexec flatpak-spawn --host xdg-open \\\"\\$@\\\"\\n\" > /usr/local/bin/xdg-open && chmod 0755 /usr/local/bin/xdg-open",
    ]));
    if st != 0 {
        out(&format!(
            "note: could not add xdg-open to {}; a sign-in that opens a browser prints its link instead\n",
            agent_box()
        ));
    }
}

/// A package an agent used to come as, in Pulsar's prefix; it holds the
/// same command name, so it goes before the new one can install.
fn agent_old_pkg(name: &str) -> Option<&'static str> {
    match name {
        "opencode" => Some("opencode-ai"), // opencode 1; 2 is @opencode/cli
        _ => None,
    }
}

fn agent_install(r: &Row) -> ! {
    let bx = agent_box();
    let prefix = agent_prefix();
    if let Some(why) = retired_why(&r.name) {
        out(&format!("note: {why}\n"));
    }
    // Checked BEFORE anything is created or downloaded. A native install
    // is the agent the user already chose to run: it gets the guide and
    // nothing else.
    if let Some(native) = native_launcher(&r.bin) {
        out(&format!("{} is already installed by its own installer at {native}\n", r.desc));
        out(&format!("leaving it as it is: it runs on the host, not in the {bx} toolbox\n"));
        link_agent_context(r);
        link_agent_skills(r);
        register_mcp(false, r);
        out("done; nothing was installed in the toolbox\n");
        exit(0);
    }
    common::need("toolbox");

    if box_exists() {
        out(&format!("using toolbox {bx}\n"));
    } else {
        // No --image: toolbox picks fedora-toolbox for the host's own release.
        out(&format!("creating toolbox {bx}\n"));
        if status("toolbox", &["--assumeyes", "create", &bx]) != 0 {
            die(&format!("could not create toolbox {bx}"));
        }
    }

    // The runtime is installed lazily and once: the second agent in the
    // box finds npm already there.
    let tool = match r.method.as_str() {
        "npm" => "npm",
        "uv" => "uv",
        "download" => "",
        m => die(&format!("internal error: unknown installer '{m}'")),
    };
    if !tool.is_empty()
        && run::status(in_box(&["sh", "-c", &format!("command -v {tool}")]).stdout(Stdio::null()).stderr(Stdio::null())) != 0
    {
        out(&format!("installing {tool} inside {bx}\n"));
        let st = match tool {
            "npm" => run::status(&mut in_box(&["sudo", "dnf", "install", "-y", "nodejs", "npm"])),
            _ => run::status(&mut in_box(&["sudo", "dnf", "install", "-y", "uv"])),
        };
        if st != 0 {
            die(&format!("could not install {tool} inside {bx}"));
        }
    }

    mkdir_p(&prefix);
    out(&format!("installing {} ({} {}) into {prefix}\n", r.desc, r.method, r.pkg));
    match r.method.as_str() {
        "npm" => {
            if let Some(old) = agent_old_pkg(&r.name) {
                if common::is_dir(&format!("{prefix}/lib/node_modules/{old}")) {
                    out(&format!("removing {old}, which {} replaces\n", r.pkg));
                    if run::status(&mut in_box(&["npm", "uninstall", "-g", "--prefix", &prefix, old])) != 0 {
                        die(&format!("npm could not remove {old}"));
                    }
                }
            }
            // Claude Code and opencode 2 fetch their native binary in a
            // postinstall script, which npm 12 skips unless allowed.
            let st = run::status(&mut in_box(&[
                "npm",
                "install",
                "-g",
                "--prefix",
                &prefix,
                &format!("--allow-scripts={}", r.pkg),
                &format!("{}@latest", r.pkg),
            ]));
            if st != 0 {
                die(&format!("npm could not install {}", r.pkg));
            }
        }
        "download" => agy_download(&format!("{prefix}/bin/{}", r.bin)),
        "uv" => {
            // aider's documented uv line, with every directory uv would
            // write pointed into the prefix.
            let st = run::status(&mut in_box(&[
                "env",
                &format!("UV_TOOL_DIR={prefix}/uv-tools"),
                &format!("UV_TOOL_BIN_DIR={prefix}/bin"),
                &format!("UV_PYTHON_INSTALL_DIR={prefix}/python"),
                "uv",
                "tool",
                "install",
                "--force",
                "--python",
                "python3.12",
                "--with",
                "pip",
                &format!("{}@latest", r.pkg),
            ]));
            if st != 0 {
                die(&format!("uv could not install {}", r.pkg));
            }
        }
        _ => {}
    }
    let bin = format!("{prefix}/bin/{}", r.bin);
    if !common::executable(&bin) {
        die(&format!("the installer reported success, but {bin} is not there"));
    }

    write_agent_shim(r);
    box_xdg_open();
    link_agent_context(r);
    link_agent_skills(r);
    register_mcp(true, r);
    let shims = agent_shims();
    if !format!(":{}:", env_str("PATH")).contains(&format!(":{shims}:")) {
        out(&format!(
            "note: {shims} is not on PATH in this shell; Fedora's ~/.bashrc adds it in a new bash shell\n"
        ));
    }
    out(&format!("done: run `{}` from any terminal\n", r.bin));
    exit(0)
}

fn agent_remove(r: &Row) -> ! {
    let shim = format!("{}/{}", agent_shims(), r.bin);
    let prefix = agent_prefix();
    let bx = agent_box();
    if is_our_shim(&shim) {
        errexit(status("rm", &["-f", &shim]));
        out(&format!("removed {shim}\n"));
    } else if let Some(native) = native_launcher(&r.bin) {
        out(&format!("{native} was installed by its own installer; remove it with that installer\n"));
        unlink_agent_context(r);
        unlink_agent_skills(r);
        unregister_mcp(r);
        exit(0);
    }
    unlink_agent_context(r);
    unlink_agent_skills(r);
    unregister_mcp(r);
    let mut boxed = String::new();
    // a downloaded binary is one file, and needs no box to come off
    if r.method == "download" {
        let one = format!("{prefix}/bin/{}", r.bin);
        let mut args = vec!["-f".to_string(), one.clone()];
        let olds = glob_old(&format!("{prefix}/bin"), &format!("{}.", r.bin));
        if olds.is_empty() {
            args.push(format!("{one}.*.old"));
        } else {
            args.extend(olds);
        }
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        errexit(status("rm", &a));
    }
    if common::have("toolbox") && box_exists() {
        boxed = format!(", and the {bx} toolbox (toolbox rm -f {bx})");
        match r.method.as_str() {
            "npm" => {
                run::status(&mut in_box(&["npm", "uninstall", "-g", "--prefix", &prefix, &r.pkg]));
                if let Some(old) = agent_old_pkg(&r.name) {
                    if common::is_dir(&format!("{prefix}/lib/node_modules/{old}")) {
                        run::status(&mut in_box(&["npm", "uninstall", "-g", "--prefix", &prefix, old]));
                    }
                }
            }
            "uv" => {
                run::status(&mut in_box(&[
                    "env",
                    &format!("UV_TOOL_DIR={prefix}/uv-tools"),
                    &format!("UV_TOOL_BIN_DIR={prefix}/bin"),
                    "uv",
                    "tool",
                    "uninstall",
                    &r.pkg,
                ]));
            }
            _ => {}
        }
    } else {
        out(&format!("no {bx} toolbox here; the package files, if any, are under {prefix}\n"));
    }
    // Said out loud, because "removed" would otherwise read as "gone": the
    // agent's logins, history and settings are the user's data, not ours.
    out(&format!("left in place: the agent's own config and credentials in $HOME{boxed}\n"));
    exit(0)
}

/// `"$dir/$pre"*.old` as bash expands it: the matches, sorted (dot files
/// too when the pattern starts with a dot); none when nothing matches.
fn glob_old(dir: &str, pre: &str) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut v: Vec<String> = rd
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with(pre) && n.ends_with(".old") && n.len() >= pre.len() + 4)
        .filter(|n| !n.starts_with('.') || pre.starts_with('.'))
        .map(|n| format!("{dir}/{n}"))
        .collect();
    v.sort_by(|a, b| crate::disk::collate(a, b));
    v
}

// ---------------------------------------------------------------------------
// agent guard -- make the silent system changes ask for a password. The
// state is read from polkit, not from the file: /etc/polkit-1/rules.d is
// not readable by users, and what matters is what polkit answers anyway.
// ---------------------------------------------------------------------------

const GUARD_HELP: &str = "usage: pulsar agent guard           what polkit answers for your session
       sudo pulsar agent guard on   layering, rollback, cleanup and system
                                    Flatpak installs and removals ask for
                                    a password
       sudo pulsar agent guard off  remove the rule: Fedora's default, where an
                                    administrator in an active local session
                                    is not asked

The rule matches the action, not the program, so a coding agent you run gets
the prompt too. Updates are not gated, and root (sudo) is not affected.
";

/// action, yes|auth|no, for this process's session.
fn guard_answers() -> Vec<(&'static str, &'static str)> {
    let pid = std::process::id().to_string();
    GUARD_ACTIONS
        .iter()
        .map(|a| {
            let rc = quiet("pkcheck", &["--action-id", a, "--process", &pid]);
            (*a, if rc == 0 { "yes" } else if rc == 2 { "auth" } else { "no" })
        })
        .collect()
}

/// on: nothing gated goes through silently. off: all of it does. partial:
/// a mix, which a hand-edited rule or a newer stock rule could produce.
fn guard_state() -> &'static str {
    if !common::have("pkcheck") {
        return "unknown";
    }
    let mut v: Vec<&str> = guard_answers().iter().map(|(_, x)| *x).collect();
    v.sort();
    v.dedup();
    let answers = v.join(" ");
    if answers == "yes" {
        "off"
    } else if answers.contains("yes") {
        "partial"
    } else {
        "on"
    }
}

fn agent_guard(json: bool, args: &[String]) -> ! {
    let sub = args.first().filter(|s| !s.is_empty()).cloned().unwrap_or_else(|| "status".into());
    if args.len() > 1 {
        die("usage: pulsar agent guard [on | off]");
    }
    let rule = guard_rule();
    let dest = format!("{}/{}", polkit_rules_dir(), common::basename(&rule));
    match sub.as_str() {
        "-h" | "--help" => out(GUARD_HELP),
        "status" => {
            if uid().map_or(true, |u| u == 0) {
                die("'agent guard' checks your session; drop the sudo");
            }
            common::need("pkcheck");
            if json {
                common::need("jq");
                let ans: String = guard_answers().iter().map(|(a, v)| format!("{a}\t{v}\n")).collect();
                let st = guard_state();
                let (rc, _) = run::pipeline(
                    vec![Stage::new(
                        "jq",
                        &[
                            "-R",
                            "-s",
                            "--arg",
                            "st",
                            st,
                            "{state: $st, actions: [split(\"\\n\")[] | select(length > 0) | split(\"\\t\") | {id: .[0], answer: .[1]}]}",
                        ],
                    )],
                    Input::Bytes(ans.into_bytes()),
                    Output::Inherit,
                );
                errexit(rc);
                exit(0);
            }
            out(&format!("guard: {}\n\n", guard_state()));
            for (a, v) in guard_answers() {
                let label = match v {
                    "yes" => "no prompt",
                    "auth" => "asks for a password",
                    _ => "denied",
                };
                out(&format!("  {a:<58} {label}\n"));
            }
        }
        "off" => {
            common::no_json(json, "agent guard off");
            need_root("agent guard off");
            if !common::exists(&dest) {
                out(&format!("guard is already off (no {dest})\n"));
                exit(0);
            }
            if !grep_plain(&["-qF", GUARD_MARKER, &dest]) {
                die(&format!("{dest} is not the rule 'agent guard' installs; leaving it alone"));
            }
            if status("rm", &["-f", &dest]) != 0 {
                die(&format!("could not remove {dest}"));
            }
            out(&format!("guard off: removed {dest}\n"));
        }
        "on" => {
            common::no_json(json, "agent guard on");
            need_root("agent guard on");
            if !common::readable(&rule) {
                die(&format!("the guard rule is not staged in this image ({rule})"));
            }
            if common::exists(&dest) && status("cmp", &["-s", &rule, &dest]) == 0 {
                out(&format!("guard is already on ({dest})\n"));
                exit(0);
            }
            if common::exists(&dest) && !grep_plain(&["-qF", GUARD_MARKER, &dest]) {
                die(&format!("{dest} exists and is not ours; leaving it alone"));
            }
            if status("install", &["-D", "-m", "0644", &rule, &dest]) != 0 {
                die(&format!("could not write {dest}"));
            }
            // A new file in /etc gets its label from the directory, but
            // make sure: polkitd cannot read a mislabeled rule.
            if common::have("restorecon") {
                run::status_quiet(&mut cmd("restorecon", &[&dest]));
            }
            out(&format!("guard on: installed {dest}\n"));
            out("these now ask for the admin password:\n");
            out("  rpm-ostree install/uninstall, rollback, cleanup\n");
            out("  flatpak install/uninstall (system; --user is unaffected)\n");
            out("updates are not gated. check: pulsar agent guard\n");
        }
        _ => die(&format!("unknown guard command: {sub} (see: pulsar agent guard --help)")),
    }
    exit(0)
}

/// grep as a test, its complaints shown (no 2>/dev/null in the original).
fn grep_plain(args: &[&str]) -> bool {
    status("grep", args) == 0
}

// ---------------------------------------------------------------------------
// The project's sandbox setting (sandbox.sh's), for bare `agent`.
// ---------------------------------------------------------------------------

/// bash's $PWD: the environment's when it names this folder, else the
/// folder's path.
fn pwd() -> String {
    use std::os::unix::fs::MetadataExt;
    let cwd = std::env::current_dir().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    let env = env_str("PWD");
    if env.starts_with('/') {
        if let (Ok(a), Ok(b)) = (std::fs::metadata(&env), std::fs::metadata(".")) {
            if a.dev() == b.dev() && a.ino() == b.ino() {
                return env;
            }
        }
    }
    cwd
}

/// The checkout's top folder, else the folder itself (physical path).
fn project_root() -> String {
    let d = pwd();
    let (st, top) = subst_q("git", &["-C", &d, "rev-parse", "--show-toplevel"]);
    if st == 0 {
        return top;
    }
    std::fs::canonicalize(&d).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default()
}

/// A setting's value here, and where it came from: this project (yours),
/// global, or the default; a project's own .pulsar/agent.toml can only
/// tighten it.
fn setting_resolve(key: &str, root: &str) -> (String, String) {
    let (mut base, mut src) = (String::new(), String::new());
    let projects = agent_projects();
    if common::readable(&projects) {
        base = subst(
            "awk",
            &["-F\\t", "-v", &format!("k={key}"), "-v", &format!("p={root}"), "$1 == k && $2 == p { v = $3 } END { print v }", &projects],
        )
        .1;
        if !base.is_empty() {
            src = "this project, yours".into();
        }
    }
    let conf = agent_conf();
    if base.is_empty() && common::readable(&conf) {
        base = subst("awk", &["-F *= *", "-v", &format!("k={key}"), "$1 == k { v = $2 } END { print v }", &conf]).1;
        if !base.is_empty() {
            src = "global".into();
        }
    }
    if base.is_empty() {
        match key {
            "sandbox" => base = "off".into(),
            "push" | "wrap" => base = "on".into(),
            _ => {}
        }
        src = "default".into();
    }
    // The repo file can only tighten: sandbox on; push off or branches.
    let mut repo = String::new();
    let toml = format!("{root}/.pulsar/agent.toml");
    if common::readable(&toml) {
        let (st, v) = subst_q(
            "timeout",
            &[
                "5",
                "awk",
                "-F *= *",
                "-v",
                &format!("k={key}"),
                r#"/^[[:space:]]*\[/ { exit } $1 == k { sub(/[[:space:]]*#.*/, "", $2); gsub(/["\047[:space:]]/, "", $2); v = $2 } END { print v }"#,
                &toml,
            ],
        );
        repo = if st == 0 { v } else { String::new() };
    }
    match (key, repo.as_str()) {
        ("sandbox", "on") => {
            base = "on".into();
            src = "this project: .pulsar/agent.toml".into();
        }
        ("push", "off") => {
            if base != "off" {
                base = "off".into();
                src = "this project: .pulsar/agent.toml".into();
            }
        }
        ("push", "branches") => {
            if base == "on" {
                base = "branches".into();
                src = "this project: .pulsar/agent.toml".into();
            }
        }
        _ => {}
    }
    (base, src)
}

// ---------------------------------------------------------------------------
// agent, bare -- the one-screen answer to "what does this machine give an
// agent": the guide, the agents installed, and whether guard is on.
// ---------------------------------------------------------------------------

fn agent_status(json: bool) -> ! {
    let md = agents_md();
    let guide = common::readable(&md);
    let guard = if uid() == Some(0) { "unknown" } else { guard_state() };
    let shims = agent_shims();
    let mut rows = String::new();
    for r in agent_rows() {
        let state = if is_our_shim(&format!("{shims}/{}", r.bin)) {
            "installed"
        } else if native_launcher(&r.bin).is_some() {
            "native"
        } else {
            ""
        };
        if !state.is_empty() {
            rows.push_str(&format!("{}\t{}\t{state}\n", r.name, r.bin));
        }
    }
    let (sb, sbsrc) = setting_resolve("sandbox", &project_root());
    if json {
        common::need("jq");
        let (rc, _) = run::pipeline(
            vec![Stage::new(
                "jq",
                &[
                    "-R",
                    "-s",
                    "--arg",
                    "g",
                    &md,
                    "--argjson",
                    "gp",
                    if guide { "true" } else { "false" },
                    "--arg",
                    "guard",
                    guard,
                    "--arg",
                    "sb",
                    &sb,
                    "--arg",
                    "sbsrc",
                    &sbsrc,
                    "
            {guide: {path: $g, present: $gp},
             agents: [split(\"\\n\")[] | select(length > 0) | split(\"\\t\")
                      | {name: .[0], command: .[1], install: .[2]}],
             guard: $guard, sandbox: {here: $sb, from: $sbsrc}}",
                ],
            )],
            Input::Bytes(rows.into_bytes()),
            Output::Inherit,
        );
        errexit(rc);
        exit(0);
    }
    if guide {
        out(&format!("guide    {md}  (pulsar agent guide)\n"));
    } else {
        out("guide    none in this image\n");
    }
    if !rows.is_empty() {
        for l in rows.lines() {
            let f = read_fields(l, &['\t'], 3);
            let n = f.first().cloned().unwrap_or_default();
            if n.is_empty() {
                continue;
            }
            out(&format!("agent    {:<9} {}\n", n, f.get(2).cloned().unwrap_or_default()));
        }
    } else {
        out("agents   none installed  (pulsar agent list, pulsar agent add <name>)\n");
    }
    out(&format!("sandbox  {sb} here ({sbsrc})  (pulsar agent sandbox)\n"));
    out(match guard {
        "on" => "guard    on: layering, rollback, cleanup and system Flatpak installs and removals ask for a password\n",
        "off" => "guard    off: layering, rollback, cleanup and system Flatpak installs and removals need no password  (sudo pulsar agent guard on)\n",
        "partial" => "guard    partial  (see: pulsar agent guard)\n",
        _ => "guard    unknown  (run pulsar agent guard as yourself)\n",
    });
    exit(0)
}

fn agent_help() -> ! {
    let text = HELP
        .replace("$(agent_names)", &agent_names())
        .replace("${AGENT_BOX}", &agent_box())
        .replace("${AGENT_PREFIX}", &agent_prefix())
        .replace("${AGENT_SHIMS}", &agent_shims())
        .replace("${AGENTS_MD}", &agents_md());
    out(&text);
    exit(0)
}

// ---------------------------------------------------------------------------
// agent default / agent ask -- start the user's agent on a question about
// this machine, with the report (and a crash) already in front of it.
// ---------------------------------------------------------------------------

/// The path that runs agent `name` here; None if it is not installed.
fn agent_command(name: &str) -> Option<String> {
    let r = agent_row(name)?;
    let shim = format!("{}/{}", agent_shims(), r.bin);
    if is_our_shim(&shim) {
        Some(shim)
    } else {
        native_launcher(&r.bin)
    }
}

/// The one set with `agent default`, else the only agent installed.
fn agent_default_name() -> Option<String> {
    let f = agent_default_file();
    if common::readable(&f) {
        let n = subst("head", &["-1", &f]).1;
        if agent_command(&n).is_some() {
            return Some(n);
        }
    }
    let found: Vec<String> = agent_rows().into_iter().map(|r| r.name).filter(|n| agent_command(n).is_some()).collect();
    if found.len() != 1 {
        return None;
    }
    found.into_iter().next()
}

fn agent_installed_names() -> String {
    let v: Vec<String> = agent_rows().into_iter().map(|r| r.name).filter(|n| agent_command(n).is_some()).collect();
    if v.is_empty() {
        "none".into()
    } else {
        v.join(" ")
    }
}

fn agent_default(args: &[String]) -> ! {
    if args.len() > 1 {
        die("usage: pulsar agent default [name]");
    }
    let Some(n) = args.first() else {
        match agent_default_name() {
            Some(n) => {
                out(&format!("{n}\n"));
                exit(0)
            }
            None => die("no default agent: pulsar agent default <name> (or install exactly one)"),
        }
    };
    if agent_row(n).is_none() {
        die(&format!("unknown agent: {n} (known: {})", agent_names()));
    }
    if agent_command(n).is_none() {
        die(&format!("{n} is not installed (pulsar agent add {n})"));
    }
    let f = agent_default_file();
    mkdir_p(&common::dirname(&f));
    common::write_redirect(&f, format!("{n}\n").as_bytes(), None);
    out(&format!("default agent: {n}\n"));
    exit(0)
}

/// Whether a crash of `exe` is on the ignore list: a pattern with a '/'
/// matches the end of its path, any other its name.
fn crash_ignored(exe: &str) -> bool {
    let f = crash_ignore_file();
    if !common::readable(&f) {
        return false;
    }
    let Ok(b) = std::fs::read(&f) else { return false };
    let text = String::from_utf8_lossy(&b);
    for line in text.split('\n') {
        let pat = line.split('#').next().unwrap_or("");
        let pat = pat.trim_matches(|c: char| c.is_ascii_whitespace() || c == '\x0b');
        if pat.is_empty() {
            continue;
        }
        if pat.contains('/') {
            if exe.ends_with(&format!("/{pat}")) || exe == pat {
                return true;
            }
        } else if common::basename(exe) == pat {
            return true;
        }
    }
    false
}

/// pid <TAB> time <TAB> signal <TAB> exe of this user's crashes, oldest
/// first: this boot's (all: any boot's), the ignored ones left out unless
/// `all`.
fn crash_rows(all: bool) -> String {
    if !common::have("coredumpctl") {
        return String::new();
    }
    let mut args: Vec<String> = vec!["list".into(), "--json=short".into(), "--no-pager".into()];
    if !all {
        let stat = env_or("PULSAR_PROC_STAT", "/proc/stat");
        let (st, btime) = subst_q("awk", &["$1 == \"btime\" { print $2 }", &stat]);
        if st == 0 && !btime.is_empty() {
            args.push(format!("--since=@{btime}"));
        }
    }
    let uid = subst("id", &["-u"]).1;
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    let (_, o) = run::pipeline(
        vec![
            Stage::new("coredumpctl", &a).quiet(),
            Stage::new(
                "jq",
                &["-r", "--argjson", "u", &uid, ".[]? | select(.uid == $u) | [.pid, .time, .sig, .exe] | @tsv"],
            )
            .quiet(),
        ],
        Input::Inherit,
        Output::Capture,
    );
    let raw = String::from_utf8_lossy(&o).into_owned();
    if all {
        return run::subst_text(raw.as_bytes());
    }
    let mut kept = String::new();
    for l in raw.lines() {
        let f = read_fields(l, &['\t'], 4);
        let g = |i: usize| f.get(i).cloned().unwrap_or_default();
        if g(0).is_empty() {
            continue;
        }
        if !crash_ignored(&g(3)) {
            kept.push_str(&format!("{}\t{}\t{}\t{}\n", g(0), g(1), g(2), g(3)));
        }
    }
    run::subst_text(kept.as_bytes())
}

/// --crash's PID: `latest` is this boot's last; a number must be a crash
/// of this user's.
fn crash_resolve(want: &str) -> String {
    if want == "latest" {
        let rows = crash_rows(false);
        let last = rows.rsplit('\n').next().unwrap_or("");
        let pid = last.split('\t').next().unwrap_or("").to_string();
        if pid.is_empty() {
            die("no crashes this boot (older ones: coredumpctl list, then --crash <pid>)");
        }
        return pid;
    }
    if want.is_empty() || !want.bytes().all(|b| b.is_ascii_digit()) {
        die(&format!("--crash wants a PID or 'latest' (got: {want})"));
    }
    let rows = crash_rows(true);
    if !rows.split('\n').any(|l| l.split('\t').next() == Some(want)) {
        die(&format!("no crash of yours with PID {want} (see: coredumpctl list)"));
    }
    want.to_string()
}

fn agent_ask(args: &[String]) -> ! {
    let (mut crash, mut with) = (String::new(), String::new());
    let mut q: Vec<String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        match a {
            "--crash" => {
                if i + 1 >= args.len() {
                    die("--crash wants a PID or 'latest'");
                }
                crash = args[i + 1].clone();
                i += 1;
            }
            "--with" => {
                if i + 1 >= args.len() {
                    die("--with wants an agent name");
                }
                with = args[i + 1].clone();
                i += 1;
            }
            "-h" | "--help" => agent_help(),
            _ if a.starts_with("--crash=") => crash = a["--crash=".len()..].to_string(),
            _ if a.starts_with("--with=") => with = a["--with=".len()..].to_string(),
            _ if a.starts_with('-') => die(&format!("unknown option: {a} (see: pulsar agent --help)")),
            _ => q.push(a.to_string()),
        }
        i += 1;
    }
    let name = if with.is_empty() {
        match agent_default_name() {
            Some(n) => n,
            None => die(&format!(
                "no agent chosen: pulsar agent default <name>, or --with <name> (installed: {})",
                agent_installed_names()
            )),
        }
    } else {
        with
    };
    let Some(cmd_path) = agent_command(&name) else {
        die(&format!("{name} is not installed (pulsar agent add {name})"))
    };
    let r = agent_row(&name).unwrap_or_else(|| exit(1));
    if !crash.is_empty() {
        crash = crash_resolve(&crash);
    }

    // $XDG_RUNTIME_DIR: private to this user, gone at logout, and shared
    // with the agents toolbox, so an agent in the box reads the same file.
    let dir = format!("{}/pulsar", env_or("XDG_RUNTIME_DIR", "/tmp"));
    if with_umask(0o077, || status("mkdir", &["-p", &dir])) != 0 {
        die(&format!("could not create {dir}"));
    }
    let (st, stamp) = subst("date", &["+%Y%m%dT%H%M%S"]);
    errexit(st);
    let file = format!("{dir}/report-{stamp}.json");
    common::flush();
    eprintln!("writing a redacted report to {file}");
    let rc = with_umask(0o077, || {
        let Some(f) = open_out(&file) else { return 1 };
        let mut c = Command::new(crate::front::self_path());
        c.arg("report");
        if !crash.is_empty() {
            c.args(["--crash", &crash]);
        }
        c.stdout(f);
        run::status(&mut c)
    });
    if rc != 0 {
        die("could not write the report");
    }

    let mut prompt = format!(
        "Read {file}: a redacted diagnosis report from this Pulsar machine. Run `pulsar agent guide` first if you have not read how this system works."
    );
    if !crash.is_empty() {
        let (st, exe) = subst_q("jq", &["-r", ".crash.executable // \"a program\"", &file]);
        let exe = if st == 0 { exe } else { "a program".into() };
        prompt.push_str(&format!(
            " Its crash section is {exe} crashing (PID {crash}): the signal, the crashing thread's stack trace and that process's log lines."
        ));
        if q.is_empty() {
            prompt.push_str(" Explain what crashed and why, say whether it looks like a known bug (search for it), tell me what I can do about it now, and if it is a bug, help me report it upstream.");
        }
    } else if q.is_empty() {
        prompt.push_str(" Tell me what, if anything, looks wrong, most important first.");
    }
    if !q.is_empty() {
        prompt.push_str(&format!(" {}", q.join(" ")));
    }
    prompt.push_str(" Do not change the system without asking me first.");

    let p = std::ffi::OsStr::new(&cmd_path);
    let s = |x: &str| OsString::from(x);
    match r.prompt.as_str() {
        "arg" => common::exec(p, &[s(&prompt)]),
        "i" => common::exec(p, &[s("-i"), s(&prompt)]),
        // opencode sends --prompt once a model is ready; with none set up,
        // it waits in the box
        "prompt" => common::exec(p, &[s("--prompt"), s(&prompt)]),
        // aider has no interactive first message: it gets the report as a
        // read-only file, and the question to paste
        "read" => {
            common::flush();
            eprint!("paste this into aider:\n\n{prompt}\n\n");
            common::exec(p, &[s("--read"), s(&file)])
        }
        _ => die(&format!("internal error: no prompt style for {name}")),
    }
}

/// `( umask <m>; ... )`: what runs in it, under that umask.
fn with_umask<T>(m: u32, f: impl FnOnce() -> T) -> T {
    let old = unsafe { libc::umask(m as libc::mode_t) };
    let r = f();
    unsafe { libc::umask(old) };
    r
}

// ---------------------------------------------------------------------------
// The agents' tmux server (sessions.sh's atmux): its hooks, window sizes
// while the Agents app has a view on a session, and a session's waiting.
// ---------------------------------------------------------------------------

fn atmux(args: &[&str]) -> Command {
    let mut c = Command::new("tmux");
    c.args(["-L", &env_or("PULSAR_AGENT_TMUX_SOCKET", "pulsar-agents")]);
    let conf = env_or("PULSAR_AGENT_TMUX_CONF", "/usr/share/pulsar/agents-tmux.conf");
    if common::readable(&conf) {
        c.args(["-f", &conf]);
    }
    c.args(args);
    c
}

/// `atmux <args> 2>/dev/null || true`
fn atmux_q(args: &[&str]) -> i32 {
    run::status_quiet(&mut atmux(args))
}

/// The agents' server's hooks, as `agent run` sets them.
fn agent_tmux_hooks(cli: &str) {
    // A bell in any agent's session is the agent asking for you. Quoted
    // twice: for the shell run-shell starts, then for tmux; ## is a # its
    // formats leave alone. Only the real session acts, not the Agents
    // app's views (<name>~app<pid>).
    let hook = format!("{} agent notify", sq(cli));
    let inner = tq(&format!("{} #{{session_name}}", hook.replace('#', "##")));
    let bell = format!("if-shell -F '#{{!:#{{m:*~*,#{{session_name}}}}}}' {}", tq(&format!("run-shell -b {inner}")));
    errexit(run::status(&mut atmux(&["set-hook", "-g", "alert-bell", &bell])));
    // An older Pulsar's hooks that cleared waiting on attach and focus go
    // (only those: hooks of your own stay).
    for h in ["client-focus-in", "client-attached", "client-session-changed"] {
        let i0 = format!("{h}[0]");
        let (_, o) = run::subst(&mut atmux(&["show-hooks", "-g", &i0]), None, true);
        if o.contains(" agent seen ") {
            atmux_q(&["set-hook", "-gu", &i0]);
        }
    }
    // Window sizes while the app has a view on a session (agent sizes), at
    // an index of their own: a plain set-hook replaces every hook of that name.
    let sizes = format!("{} agent sizes", sq(cli));
    for h in ["client-attached", "client-session-changed", "session-closed"] {
        let run_shell = format!("run-shell -b {}", tq(&sizes.replace('#', "##")));
        errexit(run::status(&mut atmux(&["set-hook", "-g", &format!("{h}[41]"), &run_shell])));
    }
}

fn agent_sizes(args: &[String]) -> ! {
    if !common::have("tmux") {
        exit(0);
    }
    if args.first().map(String::as_str) == Some("--view") {
        // --view <tag> shown|hidden: another machine's app showed or hid its
        // terminal on a view here; a hidden one stops counting toward the
        // window's size
        let mut tag = args.get(1).cloned().unwrap_or_default();
        let flag = match args.get(2).map(String::as_str) {
            Some("shown") => "!ignore-size",
            Some("hidden") => "ignore-size",
            _ => {
                tag.clear();
                ""
            }
        };
        if tag.is_empty() || !tag.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
            die("usage: pulsar agent sizes [--view <tag> shown|hidden]");
        }
        let (_, o) = run::capture(&mut atmux(&["list-clients", "-F", "#{session_name}\t#{client_tty}"]), None, true);
        for l in lines_of(&String::from_utf8_lossy(&o)) {
            let f = read_fields(&l, &['\t'], 2);
            let g = |i: usize| f.get(i).cloned().unwrap_or_default();
            let (sess, tty) = (g(0), g(1));
            let (_, v) = run::subst(&mut atmux(&["show-options", "-qv", "-t", &format!("={sess}:"), "@pulsar-view"]), None, true);
            if v != tag {
                continue;
            }
            atmux_q(&["refresh-client", "-t", &tty, "-f", flag]);
        }
        exit(0);
    }
    let sessions = agent_sessions();
    mkdir_p(&sessions);
    // One run at a time, each reading the sessions as they are once it has
    // the lock. flock is handed the lock file's descriptor, as bash's
    // `exec {lockfd}>` made it: the lowest free from 10, kept open here.
    let lock = format!("{sessions}/.sizes.lock");
    let Some(f) = open_out(&lock) else { exit(1) };
    use std::os::fd::AsRawFd;
    let fd = unsafe { libc::fcntl(f.as_raw_fd(), libc::F_DUPFD, 10) };
    if fd < 0 {
        eprintln!("pulsar: {lock}: {}", common::strerror(&std::io::Error::last_os_error()));
        exit(1);
    }
    drop(f);
    if status("flock", &["-w", "10", &fd.to_string()]) != 0 {
        exit(0);
    }
    let (st, all) = run::subst(&mut atmux(&["list-sessions", "-F", "#{session_name}"]), None, true);
    if st != 0 {
        exit(0);
    }
    let herestring = format!("{all}\n");
    for base in lines_of(&herestring) {
        if base.is_empty() || base.contains('~') {
            continue;
        }
        let viewed = awk_viewed(&base, &herestring);
        // every window of it, should an agent's session have several
        let (_, ws) = run::capture(&mut atmux(&["list-windows", "-t", &format!("={base}:"), "-F", "#{window_id}"]), None, true);
        for w in lines_of(&String::from_utf8_lossy(&ws)) {
            if w.is_empty() {
                continue;
            }
            if viewed {
                atmux_q(&["set-option", "-w", "-t", &w, "window-size", "smallest"]);
            } else {
                atmux_q(&["set-option", "-wu", "-t", &w, "window-size"]);
            }
        }
    }
    exit(0)
}

/// Whether the Agents app has a view on `base`: a session <base>~...
fn awk_viewed(base: &str, all: &str) -> bool {
    let (st, _) = run::pipeline(
        vec![Stage::new("awk", &["-v", &format!("b={base}~"), "index($0, b) == 1 { f = 1 } END { exit !f }"])],
        Input::Bytes(all.as_bytes().to_vec()),
        Output::Capture,
    );
    st == 0
}

/// The lines `while read` takes from text: each ended by a newline (an
/// unended last one is not read).
fn lines_of(text: &str) -> Vec<String> {
    text.split_inclusive('\n').filter(|l| l.ends_with('\n')).map(|l| l[..l.len() - 1].to_string()).collect()
}

// ---------------------------------------------------------------------------
// cmd_agent's own subcommands.
// ---------------------------------------------------------------------------

/// The subcommands agents.sh itself answers; the rest are other parts'.
pub const PORTED: &[&str] = &["", "-h", "--help", "help", "guide", "list", "add", "remove", "guard", "hooks", "sizes", "seen", "ask", "default"];

pub fn cmd_agent(json: bool, sub: &str, rest: &[String]) -> ! {
    match sub {
        "" => agent_status(json),
        "-h" | "--help" | "help" => agent_help(),
        "guide" => {
            common::no_args("agent guide", rest);
            common::no_json(json, "agent guide");
            let md = agents_md();
            if !common::readable(&md) {
                die(&format!("no agent guide at {md} (this image predates it)"));
            }
            errexit(status("cat", &[&md]));
            exit(0)
        }
        "list" => {
            common::no_args("agent list", rest);
            common::need_user("agent list");
            agent_list(json)
        }
        "add" | "remove" => {
            common::no_json(json, &format!("agent {sub}"));
            if rest.len() != 1 {
                die(&format!("usage: pulsar agent {sub} <name>  (one of: {})", agent_names()));
            }
            common::need_user(&format!("agent {sub}"));
            let Some(r) = agent_row(&rest[0]) else {
                die(&format!("unknown agent: {} (known: {})", rest[0], agent_names()))
            };
            if sub == "add" {
                agent_install(&r)
            } else {
                agent_remove(&r)
            }
        }
        "guard" => agent_guard(json, rest),
        "hooks" => {
            // the agents' server's hooks, as `agent run` sets them (tests, repair)
            common::need_user("agent hooks");
            if !(common::have("tmux") && run::status_quiet(&mut atmux(&["has-session"])) == 0) {
                die("no agents' tmux server is running");
            }
            agent_tmux_hooks(&self_real());
            exit(0)
        }
        "sizes" => agent_sizes(rest),
        "seen" => {
            // clears a session's waiting by hand; an older Pulsar's tmux hooks call it
            let n = rest.first().cloned().unwrap_or_default();
            if n.is_empty() || n.starts_with('-') || !n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-') {
                die("usage: pulsar agent seen <session> (tmux runs this)");
            }
            if common::have("tmux") {
                atmux_q(&["set-option", "-u", "-t", &format!("={n}:"), "@pulsar-alert"]);
            }
            exit(0)
        }
        "ask" => {
            common::no_json(json, "agent ask");
            common::need_user("agent ask");
            agent_ask(rest)
        }
        "default" => {
            common::no_json(json, "agent default");
            common::need_user("agent default");
            agent_default(rest)
        }
        _ => unreachable!(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn read_fields_is_reads() {
        assert_eq!(read_fields("\ta\t\tb\tc d\t", &['\t'], 2), vec!["a", "b\tc d"]);
        assert_eq!(read_fields("a", &['\t'], 3), vec!["a"]);
        assert_eq!(read_fields("", &['\t'], 3), Vec::<String>::new());
    }

    #[test]
    fn the_table_reads_as_bash_reads_it() {
        assert_eq!(agent_names(), "claude codex agy opencode");
        let r = agent_row("aider").unwrap();
        assert_eq!((r.bin.as_str(), r.method.as_str(), r.pkg.as_str(), r.prompt.as_str()), ("aider", "uv", "aider-chat", "read"));
        assert_eq!(r.desc, "aider (open source, any provider)");
        assert!(agent_row("copilot").is_none());
        assert!(agent_row("").is_none());
    }

    #[test]
    fn quoting() {
        assert_eq!(sq("it's"), "'it'\\''s'");
        assert_eq!(tq("it's"), "'it'\"'\"'s'");
    }

    /// The hook texts agent run will hand Codex and agy, written to the file
    /// PULSAR_DUMP_HOOKS names (when it does), to hold against what
    /// agents.sh's own functions make: Codex's -c argument, agy's Stop and
    /// PreInvocation commands.
    #[test]
    fn dump_hook_texts() {
        let Some(p) = std::env::var_os("PULSAR_DUMP_HOOKS") else { return };
        std::env::set_var("HOME", "/nonexistent");
        std::env::remove_var("CODEX_HOME");
        let n = codex_turn_notify().join("\n");
        std::fs::write(p, format!("{n}\n---\n{AGY_STOP}{AGENT_TURN}{AGENT_BELL}\n---\n{AGY_START}\n")).unwrap();
    }

    #[test]
    fn turn_end_texts() {
        // the hook text agents.sh gives Codex and agy, word for word
        assert_eq!(
            format!("{AGENT_TURN}{AGENT_BELL}"),
            r#"[ -z "${PULSAR_SESSION_RECORD:-}" ] || : > "${PULSAR_SESSION_RECORD%.session}.turn" 2>/dev/null; printf "\a" > "${PULSAR_TTY:-/dev/tty}" 2>/dev/null; exit 0"#
        );
    }
}
