//! pulsar agent: the agents' own commands. The machine guide (`agent
//! guide`), installing a coding agent CLI in the agents toolbox and taking
//! it off again (`agent list | add | remove`), with the guide, the image's
//! skills and the pulsar MCP server registered where each agent reads them;
//! `agent guard`, bare `agent`, its help, `agent default` and `agent ask`;
//! the agents' tmux hooks (`agent hooks | sizes | seen`); and `pulsar mcp`.
//!
//! External commands run by name through PATH, so the tests' stand-ins
//! see each call: toolbox (and npm, dnf, uv, sh and sudo inside the box
//! through it), curl, sha512sum, tar, restorecon, pkcheck, id, realpath,
//! coredumpctl, tmux and flock among them. A file an agent can write is
//! read through common::file_text, which reads regular files only.

use crate::sessions::{atmux, sessions_dir};
use crate::common::{self, die, env_or, env_str, exit_unless_ok, exit, home, need_root, out};

/// One word for sh, whatever the text holds (shlex's quoting). For a file
/// other shells will parse long after this has exited.
pub fn sh_word(s: &str) -> String {
    match shlex::try_quote(s) {
        Ok(w) => w.into_owned(),
        Err(e) => crate::common::die(&format!("{s}: {e}")),
    }
}

/// One word for tmux's command parser: single-quoted, and a ' inside as
/// '"'"'. Only for a hook's text: set-hook takes the hook's command as one
/// string that tmux parses when the hook fires, so the shell line run-shell
/// gets, and the run-shell command if-shell gets, are each a word inside
/// that string and can't be passed as arguments of their own. Every other
/// tmux call here passes its arguments apart, with no quoting.
pub fn tq(s: &str) -> String {
    format!("'{}'", s.replace('\'', r#"'"'"'"#))
}
use crate::run;
use std::ffi::OsString;
use std::process::{Command, Stdio};

// ---------------------------------------------------------------------------
// Where things are: each read from its PULSAR_* override.
// ---------------------------------------------------------------------------

/// The variable's value, or <home>/<rel> where it is unset or empty.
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

pub fn agent_shims() -> String {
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

/// A row of the agents table: six tab-separated fields.
fn parse_row(line: &str) -> Row {
    let f = fields(line, &['\t'], 6);
    let g = |i: usize| f.get(i).cloned().unwrap_or_default();
    Row { name: g(0), bin: g(1), method: g(2), pkg: g(3), prompt: g(4), desc: g(5) }
}

/// One line as at most `n` fields, split at the separator characters
/// `ws`: leading and trailing ones gone, a run of them between fields one
/// separator, the last field taking the rest of the line.
fn fields(line: &str, ws: &[char], n: usize) -> Vec<String> {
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
pub fn agent_names() -> String {
    AGENTS_TABLE.lines().map(|l| l.split('\t').next().unwrap_or("")).collect::<Vec<_>>().join(" ")
}

/// The rows to show and to look through for installs: every suggested one,
/// and a retired one only where it is installed, as Pulsar's or natively.
pub fn agent_rows() -> Vec<Row> {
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
    let mut c = std::process::Command::new(prog);
    c.args(args);
    c
}

/// A command's status, stdio as the caller's.
fn status(prog: &str, args: &[&str]) -> i32 {
    run::status(&mut cmd(prog, args))
}

/// A command's status, its output thrown away.
fn quiet(prog: &str, args: &[&str]) -> i32 {
    run::status_quiet(cmd(prog, args).stdout(Stdio::null()))
}

/// A command's status and what it printed.
fn text(prog: &str, args: &[&str]) -> (i32, String) {
    run::text(&mut cmd(prog, args), None, false)
}

/// A file opened for writing, made or emptied; the reason on stderr and
/// None when it can't be.
fn open_out(path: &str) -> Option<std::fs::File> {
    match std::fs::File::create(path) {
        Ok(f) => Some(f),
        Err(e) => {
            eprintln!("pulsar: {path}: {e}");
            None
        }
    }
}

/// An error with the path it is about in front, as it is shown.
fn at(path: &str) -> impl Fn(std::io::Error) -> std::io::Error + '_ {
    move |e| std::io::Error::new(e.kind(), format!("{path}: {e}"))
}

/// What a change to an agent's config said, printed; the reason it could
/// not be made ends the run.
fn say(r: std::io::Result<Option<String>>) {
    match r {
        Ok(Some(line)) => out(&line),
        Ok(None) => {}
        Err(e) => die(&e.to_string()),
    }
}

/// A file made with that text if it is missing or empty.
fn seed(file: &str, text: &str) -> std::io::Result<()> {
    if let Some(d) = std::path::Path::new(file).parent() {
        std::fs::create_dir_all(d).map_err(at(&d.to_string_lossy()))?;
    }
    if !common::nonempty(file) {
        std::fs::write(file, text).map_err(at(file))?;
    }
    Ok(())
}

/// The folder a file goes in, made if it is missing.
fn make_parent(file: &str) {
    if let Some(d) = std::path::Path::new(file).parent() {
        common::or_die(std::fs::create_dir_all(d), &d.to_string_lossy());
    }
}

/// A config file's new text put in its place (common::replace_file); None
/// is an edit that could not be made, and the file stays as it was.
fn put(file: &str, text: Option<String>) {
    if let Some(t) = text {
        common::or_die(common::replace_file(file, t.as_bytes()), file);
    }
}

/// This program's own path, resolved by realpath, and realpath's status.
fn self_real_st() -> (i32, String) {
    let s = crate::front::self_path();
    run::text(Command::new("realpath").arg(&s), None, false)
}

/// That path where realpath's status goes unread.
fn self_real() -> String {
    self_real_st().1
}

/// A plain file's text, read through safe_fs (no link followed, a FIFO
/// not waited on, at most `max` bytes); None when it isn't one.
fn file_text(path: &str, max: u64) -> Option<String> {
    common::file_text(path, max).map(|t| run::trimmed(&t))
}

// ---------------------------------------------------------------------------
// The toolbox, shims and native installs.
// ---------------------------------------------------------------------------

fn box_exists() -> bool {
    let b = agent_box();
    // the second column of each row under the header is a container's name
    let (st, list) = run::text(&mut cmd("toolbox", &["list", "--containers"]), None, true);
    st == 0 && list.lines().skip(1).any(|l| l.split_whitespace().nth(1) == Some(b.as_str()))
}

fn in_box(args: &[&str]) -> Command {
    let mut c = Command::new("toolbox");
    c.args(["run", "-c", &agent_box()]).args(args);
    c
}

/// Ours means it carries the marker. Anything else at that path -- a
/// native installer's launcher, a user's own wrapper -- is not ours to
/// replace.
///
/// Read a line at a time: the file at that path is often the agent's own
/// program (claude is 400 MB), and reading all of it as text took seconds.
pub fn is_our_shim(p: &str) -> bool {
    use std::io::BufRead;
    common::is_file(p)
        && std::fs::File::open(p).is_ok_and(|f| {
            std::io::BufReader::new(f)
                .split(b'\n')
                .map_while(Result::ok)
                .any(|l| l.strip_suffix(b"\r").unwrap_or(&l) == SHIM_MARK.as_bytes())
        })
}

/// An install this recipe did not make: the vendor's own installer, npm -g
/// in some other prefix, a distro package. Supported, not refused: it gets
/// the guide, and is never installed over or removed. Its path.
pub fn native_launcher(b: &str) -> Option<String> {
    let shim = format!("{}/{b}", agent_shims());
    if (common::exists(&shim) || common::is_link(&shim)) && !is_our_shim(&shim) {
        return Some(shim);
    }
    let found = which::which(b).ok()?.to_string_lossy().into_owned();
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
        match file_text(p, 4096) {
            Some(t) => t == run::trimmed(agy_rule_text().as_bytes()),
            None => false,
        }
    } else {
        common::is_link(p) && std::fs::read_link(p).is_ok_and(|to| to.as_os_str() == agents_md().as_str())
    }
}

/// What an agent has of the guide: state, file, line.
///   linked    it reads the guide
///   add-line  Pulsar can't link it: adding <line> to <file> gives it the guide
///   unlinked  nothing there yet; pulsar agent add <name> links it
///   missing   this image has no guide
fn agent_guide_state(r: &Row) -> (String, String, String) {
    let md = agents_md();
    let t = |s: &str, f: &str, l: &str| -> (String, String, String) {
        // each without the spaces and tabs at its ends
        let tr = |x: &str| x.trim_matches(|c| c == ' ' || c == '\t').to_string();
        (tr(s), tr(f), tr(l))
    };
    if !common::readable(&md) {
        return t("missing", "", "");
    }
    match r.name.as_str() {
        "gemini" => {
            let conf = format!("{}/.gemini/GEMINI.md", home());
            if common::is_file(&conf) && common::read_text(&conf).is_some_and(|t| t.contains(&format!("@{md}"))) {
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
            if common::is_file(&conf) && common::read_text(&conf).is_some_and(|t| t.contains(&md)) {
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
        if let Some(d) = std::path::Path::new(&file).parent() {
            common::or_die(std::fs::create_dir_all(d), &d.to_string_lossy());
        }
        if r.name == "agy" {
            common::write_file(&file, agy_rule_text().as_bytes(), None);
        } else {
            common::or_die(std::os::unix::fs::symlink(&md, &file), &file);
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
        common::or_die(common::gone(&target), &target);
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

fn link_agent_skills(r: &Row) {
    let Some(dir) = agent_skills_path(&r.name) else { return };
    let sk = skills_dir();
    if !common::is_dir(&sk) {
        return;
    }
    let mut linked = String::new();
    for s in common::matches(&sk, "*") {
        if !common::readable(&format!("{s}/SKILL.md")) {
            continue;
        }
        let name = std::path::Path::new(&s).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let target = format!("{dir}/{name}");
        if common::is_link(&target) && std::fs::read_link(&target).is_ok_and(|to| to.as_os_str() == s.as_str()) {
            continue;
        } else if common::exists(&target) || common::is_link(&target) {
            out(&format!("{target} already exists; left alone\n"));
            continue;
        }
        common::or_die(std::fs::create_dir_all(&dir), &dir);
        common::or_die(std::os::unix::fs::symlink(&s, &target), &target);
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
        for l in common::matches(&dir, "*") {
            // only links into the image's skills, never the user's own
            if !common::is_link(&l) {
                continue;
            }
            if std::fs::read_link(&l).is_ok_and(|to| to.to_string_lossy().starts_with(&pre)) {
                common::or_die(common::gone(&l), &l);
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

const MCP_HELP: &str = "usage: pulsar mcp   an MCP server on stdio: system diagnostics (doctor, status,
                    manifest, report, crashes, update_check), agents and sessions
                    (agent_status, sessions, session_read, session_message, inbox),
                    jobs (job_start, jobs, job_log, job_stop), remote machines
                    (machines, machine_job, machine_run, machine_fetch), themes
                    (theme_list, theme_current, theme_set), and the guide.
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

/// The command an agent's MCP entry runs: host or box.
fn mcp_argv(box_: bool) -> Vec<String> {
    let cli = self_real();
    if box_ {
        vec!["flatpak-spawn".into(), "--host".into(), cli, "mcp".into()]
    } else {
        vec![cli, "mcp".into()]
    }
}

/// A JSON config's .<path> gets our entry, only if it has none. Atomic.
fn json_add_entry(file: &str, path: &[&str], entry: &crate::jv::Value) -> std::io::Result<Option<String>> {
    use crate::jv;
    seed(file, "{}\n")?;
    if !jv::file_holds(file) {
        return Ok(Some(format!("{file} is not JSON; add the pulsar MCP server to it yourself\n")));
    }
    // getpath(path) != null, of the file's last value
    let have = jv::file_values(file).and_then(|v| v.last().and_then(|v| jv::path(v, path).map(|x| !x.is_null())));
    if have == Some(true) {
        return Ok(Some(format!("{file} already has an MCP server named pulsar; left alone\n")));
    }
    if let Some(t) = jv::edited(file, |v| jv::set_path(v, path, entry.clone())) {
        common::replace_file(file, t.as_bytes()).map_err(at(file))?;
    }
    Ok(Some(format!("registered the pulsar MCP server in {file}\n")))
}

/// ...and loses it, only if it is still the one we wrote.
fn json_remove_entry(file: &str, path: &[&str]) {
    use crate::jv;
    if !(common::is_file(file) && jv::file_holds(file)) {
        return;
    }
    // ours: it runs pulsar with the argument "mcp" (in whichever shape the
    // agent's config spells a command)
    let ours = jv::file_values(file).and_then(|v| {
        v.last().and_then(|v| jv::path(v, path).map(|x| {
            let t = jv::raw(x);
            t.contains("pulsar") && t.contains("\"mcp\"")
        }))
    });
    if ours != Some(true) {
        return;
    }
    put(file, jv::edited(file, |v| jv::del_path(v, path)));
    out(&format!("removed the pulsar MCP server from {file}\n"));
}

/// The pulsar MCP server put in an agent's own config: the line that says
/// what was done, if anything was.
pub fn register_mcp(box_: bool, r: &Row) -> std::io::Result<Option<String>> {
    if !common::executable(&mcp_tool()) {
        return Ok(None);
    }
    use crate::jv::json;
    let argv = mcp_argv(box_);
    let h = home();
    match r.name.as_str() {
        "claude" => json_add_entry(
            &format!("{h}/.claude.json"),
            &["mcpServers", "pulsar"],
            &json!({"type": "stdio", "command": argv[0], "args": argv[1..]}),
        ),
        "gemini" => json_add_entry(
            &format!("{h}/.gemini/settings.json"),
            &["mcpServers", "pulsar"],
            &json!({"command": argv[0], "args": argv[1..]}),
        ),
        // agy reads its servers from here, not from ~/.gemini/settings.json
        "agy" => json_add_entry(
            &format!("{h}/.gemini/config/mcp_config.json"),
            &["mcpServers", "pulsar"],
            &json!({"command": argv[0], "args": argv[1..]}),
        ),
        "opencode" => json_add_entry(
            &format!("{}/opencode/opencode.json", config_home()),
            &["mcp", "pulsar"],
            &json!({"type": "local", "command": argv, "enabled": true}),
        ),
        "codex" => {
            let f = format!("{}/config.toml", codex_home());
            if common::is_file(&f) && common::read_text(&f).is_some_and(|t| t.lines().any(|l| l.starts_with("[mcp_servers.pulsar]"))) {
                return Ok(Some(format!("{f} already has an MCP server named pulsar; left alone\n")));
            }
            if let Some(d) = std::path::Path::new(&f).parent() {
                std::fs::create_dir_all(d).map_err(at(&d.to_string_lossy()))?;
            }
            let c = crate::jv::compact(&json!(argv[0]));
            let gap = if common::nonempty(&f) { "\n" } else { "" };
            let rest = crate::jv::compact(&json!(argv[1..]));
            let entry = format!(
                "{gap}# pulsar-mcp: written by pulsar agent add codex\n[mcp_servers.pulsar]\ncommand = {c}\nargs = {rest}\n"
            );
            use std::io::Write;
            std::fs::OpenOptions::new()
                .append(true)
                .create(true)
                .open(&f)
                .and_then(|mut o| o.write_all(entry.as_bytes()))
                .map_err(at(&f))?;
            Ok(Some(format!("registered the pulsar MCP server in {f}\n")))
        }
        _ => Ok(None),
    }
}

fn unregister_mcp(r: &Row) {
    // and the turn-end hook kept beside it in agy's own config
    if r.name == "agy" {
        agy_turn_hook_remove();
    }
    let h = home();
    match r.name.as_str() {
        "claude" => json_remove_entry(&format!("{h}/.claude.json"), &["mcpServers", "pulsar"]),
        "gemini" => json_remove_entry(&format!("{h}/.gemini/settings.json"), &["mcpServers", "pulsar"]),
        "agy" => json_remove_entry(&format!("{h}/.gemini/config/mcp_config.json"), &["mcpServers", "pulsar"]),
        "opencode" => json_remove_entry(&format!("{}/opencode/opencode.json", config_home()), &["mcp", "pulsar"]),
        "codex" => {
            let f = format!("{}/config.toml", codex_home());
            // the file's own bytes, each line kept as it is written
            let text = if common::is_file(&f) { std::fs::read(&f).ok() } else { None };
            let Some(text) = text.filter(|t| t.split(|b| *b == b'\n').any(|l| l.starts_with(b"# pulsar-mcp: written by"))) else {
                return;
            };
            // our comment line, the table header, and its keys up to the next table
            let mut skip = false;
            let mut kept: Vec<u8> = Vec::new();
            for l in text.split_inclusive(|b| *b == b'\n') {
                if l.starts_with(b"# pulsar-mcp: written by") {
                    skip = true;
                    continue;
                }
                if skip && l.starts_with(b"[") && !l.starts_with(b"[mcp_servers.pulsar]") {
                    skip = false;
                }
                if !skip {
                    kept.extend_from_slice(l);
                    if !l.ends_with(b"\n") {
                        kept.push(b'\n');
                    }
                }
            }
            common::or_die(common::replace_file(&f, &kept), &f);
            out(&format!("removed the pulsar MCP server from {f}\n"));
        }
        _ => {}
    }
}

// ---------------------------------------------------------------------------
// Turn-end bells for the agents that don't take Claude's hooks: each rings
// the bell of the pane it runs in, and tmux's alert-bell hook does the
// rest. agent run gives them to Codex and agy.
// ---------------------------------------------------------------------------

/// Rings the pane's bell (PULSAR_TTY, which the pane sets).
pub const AGENT_BELL: &str = r#"printf "\a" > "${PULSAR_TTY:-/dev/tty}" 2>/dev/null; exit 0"#;
/// A turn's real end, told apart from any bell an agent's output rings:
/// <session>.turn beside the session's record, then the bell.
pub const AGENT_TURN: &str =
    r#"[ -z "${PULSAR_SESSION_RECORD:-}" ] || : > "${PULSAR_SESSION_RECORD%.session}.turn" 2>/dev/null; "#;

/// Whether the user's config.toml has a line that sets one of those keys,
/// at any depth of the file.
fn codex_sets(keys: &[&str]) -> bool {
    let f = format!("{}/config.toml", codex_home());
    let sets = |l: &str| {
        let l = l.trim_start().trim_start_matches("tui.");
        keys.iter().any(|k| l.strip_prefix(k).is_some_and(|r| r.trim_start().starts_with('=')))
    };
    common::is_file(&f) && common::read_text(&f).is_some_and(|t| t.lines().any(sets))
}

/// Has Codex say what it's doing where agent follow reads it: its status as
/// the terminal's title, and a notice when it asks for approval. For this
/// session only, and not when the user set any of these themselves: then a
/// still screen and its turn-end program tell, as before.
pub fn codex_says() -> Vec<String> {
    if codex_sets(&["terminal_title", "notifications", "notification_method", "notification_condition"]) {
        return Vec::new();
    }
    [
        r#"tui.terminal_title=["status"]"#,
        r#"tui.notifications=["approval-requested","plan-mode-prompt"]"#,
        r#"tui.notification_method="osc9""#,
        r#"tui.notification_condition="always""#,
    ]
    .iter()
    .flat_map(|c| ["-c".into(), c.to_string()])
    .collect()
}

/// Codex runs its `notify` program after every turn: given on its command
/// line (-c, this session only), and only when the user has no notify of
/// their own. The arguments, or none.
pub fn codex_turn_notify() -> Vec<String> {
    if codex_sets(&["notify"]) {
        return Vec::new();
    }
    vec!["-c".into(), format!("notify=['sh','-c','{AGENT_TURN}{AGENT_BELL}']")]
}

/// agy's Stop hook: at a turn end in a Pulsar session, deliver queued mail
/// as agy's own "keep going" (even while background tasks keep fullyIdle
/// false). When nothing waits and fullyIdle is false, mark the session idle
/// at its prompt for Automatic delivery without ringing the waiting bell;
/// when fullyIdle is true, write the turn mark and ring.
const AGY_STOP: &str = r#"p=$(cat); [ -n "${PULSAR_TTY}${PULSAR_SANDBOX}" ] || { printf '{"decision":"stop"}\n'; exit 0; }; m="${PULSAR_SESSION_RECORD%.session}.mail"; if [ -n "${PULSAR_SESSION_RECORD:-}" ] && [ -f "$m" ] && mv -f "$m" "$m.taken" 2>/dev/null; then head -n 1 "$m.taken"; printf "\a" > "${PULSAR_TTY:-/dev/tty}" 2>/dev/null; exit 0; fi; case "$p" in *"\"fullyIdle\":false"*|*"\"fullyIdle\": false"*) if [ -n "${TMUX:-}" ] && [ -n "${PULSAR_SESSION_RECORD:-}" ]; then n=${PULSAR_SESSION_RECORD##*/}; tmux set-option -t "=${n%.session}:" @pulsar-agy-idle 1 2>/dev/null; fi; printf '{"decision":"stop"}\n'; exit 0 ;; esac; printf '{"decision":"stop"}\n'; "#;
/// agy's PreInvocation hook: a turn is under way, so the session no longer
/// waits for you or sits idle between turns.
const AGY_START: &str = r#"cat > /dev/null; printf '{}\n'; [ -n "${TMUX:-}" ] && [ -n "${PULSAR_SESSION_RECORD:-}" ] || exit 0; n=${PULSAR_SESSION_RECORD##*/}; tmux set-option -u -t "=${n%.session}:" @pulsar-alert 2>/dev/null; tmux set-option -u -t "=${n%.session}:" @pulsar-agy-idle 2>/dev/null; exit 0"#;

/// Pulsar's entry in agy's hooks.json (its --settings can't add one),
/// beside the user's, named pulsar. Added when an agy session starts.
pub fn agy_turn_hook() -> std::io::Result<Option<String>> {
    let f = format!("{}/.gemini/config/hooks.json", home());
    let c = format!("{AGY_STOP}{AGENT_TURN}{AGENT_BELL}");
    seed(&f, "{}\n")?;
    use crate::jv::{self, json};
    let last = jv::file_values(&f).and_then(|v| v.into_iter().last());
    if !last.as_ref().is_some_and(|v| v.is_object()) {
        return Ok(Some(format!("{f} is not JSON; left alone\n")));
    }
    let last = last.unwrap_or(jv::NULL);
    // ours as this version writes it: nothing to do. An older one of ours
    // (it rings $PULSAR_TTY) is replaced; a "pulsar" entry the user wrote stays.
    // The command of our first entry for <what>. Empty where there is
    // none, or where the file has another shape.
    let first_command = |what: &str| -> String {
        jv::path(&last, &["pulsar", what])
            .and_then(|a| jv::at(a, 0))
            .and_then(|h| jv::key(h, "command"))
            .filter(|c| jv::truthy(c))
            .map(|c| jv::joined(&[jv::raw(c)]))
            .unwrap_or_default()
    };
    let have = first_command("Stop");
    let had = first_command("PreInvocation");
    if have == c && had == AGY_START {
        return Ok(None);
    }
    if jv::key(&last, "pulsar").is_some_and(jv::truthy) && !have.contains("PULSAR_TTY") {
        return Ok(None);
    }
    let ours = json!({"Stop": [{"type": "command", "command": c, "timeout": 5}],
                      "PreInvocation": [{"type": "command", "command": AGY_START, "timeout": 5}]});
    if let Some(t) = jv::edited(&f, |v| jv::set_path(v, &["pulsar"], ours.clone())) {
        common::replace_file(&f, t.as_bytes()).map_err(at(&f))?;
    }
    Ok(Some(format!("added the pulsar turn-end hook to {f}\n")))
}

fn agy_turn_hook_remove() {
    let f = format!("{}/.gemini/config/hooks.json", home());
    if !common::is_file(&f) {
        return;
    }
    // ours only: a "pulsar" entry the user wrote is theirs
    use crate::jv;
    // .pulsar.Stop[0].command // "" | contains("PULSAR_TTY"), of the last value
    let ours = jv::file_values(&f).and_then(|v| v.into_iter().last()).and_then(|v| {
        let c = jv::path(&v, &["pulsar", "Stop"]).and_then(|a| jv::at(a, 0)).and_then(|h| jv::key(h, "command"))?;
        let c = jv::alt(c, jv::Value::from(""));
        c.as_str().map(|s| s.contains("PULSAR_TTY"))
    });
    if ours != Some(true) {
        return;
    }
    put(&f, jv::edited(&f, |v| jv::del_path(v, &["pulsar"])));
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
        format!("[ -r {} ] && set -- --read {} \"$@\"", sh_word(&md), sh_word(&md))
    } else {
        String::new()
    };
    common::or_die(std::fs::create_dir_all(&shims), &shims);
    // NPM_CONFIG_PREFIX travels on the command line because toolbox
    // forwards only a fixed list of variables. A program whose own path
    // can't be resolved ends the add here, before any shim.
    let (st, cli) = self_real_st();
    exit_unless_ok(st);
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
        real = sh_word(&real),
        prefix = sh_word(&prefix),
        cli = sh_word(&cli),
        qname = sh_word(&r.name),
    );
    common::write_file(&shim, text.as_bytes(), None);
    common::or_die(std::fs::set_permissions(&shim, std::os::unix::fs::PermissionsExt::from_mode(0o755)), &shim);
    out(&format!("wrote {shim}\n"));
}

fn agent_list(json: bool) -> ! {
    let shims = agent_shims();
    if json {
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
            rows.push(crate::jv::json!({"name": r.name, "command": r.bin, "installer": r.method, "package": r.pkg,
                "description": r.desc, "state": state, "guide": {"state": gs, "file": gf, "line": gl}}));
        }
        out(&format!("{}\n", crate::jv::pretty(&crate::jv::Value::Array(rows))));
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
    for t in ["curl", "sha512sum", "tar"] {
        common::need(t);
    }
    let arch = match std::env::consts::ARCH {
        "x86_64" => "amd64",
        "aarch64" => "arm64",
        m => die(&format!("Antigravity CLI has no Linux build for {m}")),
    };
    let (st, manifest) = text("curl", &["-fsSL", &format!("{}/linux_{arch}.json", agy_manifests())]);
    if st != 0 {
        die("could not fetch the Antigravity CLI release manifest");
    }
    // One key of the manifest, as text. Empty where it is missing, null
    // or false, and where the manifest is not the JSON it should be.
    let vals = crate::jv::values(manifest.as_bytes());
    let field = |k: &str| -> String {
        let Some(vals) = &vals else { return String::new() };
        let mut lines = Vec::new();
        for v in vals {
            match crate::jv::key(v, k) {
                Some(x) if crate::jv::truthy(x) => lines.push(crate::jv::raw(x)),
                Some(_) => {}
                None => return String::new(),
            }
        }
        crate::jv::joined(&lines)
    };
    let url = field("url");
    let sum = field("sha512");
    if url.is_empty() || sum.is_empty() {
        die("the Antigravity CLI release manifest has no url or sha512");
    }
    let parent = std::path::Path::new(dest).parent().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
    common::or_die(std::fs::create_dir_all(&parent), &parent);
    let name = std::path::Path::new(dest).file_name().unwrap_or_default().to_string_lossy().into_owned();
    let tmp = common::or_die(tempfile::Builder::new().prefix(&format!("{name}.")).tempdir_in(&parent), &parent)
        .keep()
        .to_string_lossy()
        .into_owned();
    let payload = format!("{tmp}/payload");
    if status("curl", &["-fsSL", "-o", &payload, &url]) != 0 {
        common::remove_inside(&tmp, &parent);
        die(&format!("could not download {url}"));
    }
    let got = match common::open_input(&payload) {
        // the download's SHA-512 in hex (the sha2 crate); a download that
        // can't be read has no sum, and matches nothing
        Some(mut f) => {
            use std::io::Read;
            let mut data = Vec::new();
            match f.read_to_end(&mut data) {
                Ok(_) => <sha2::Sha512 as sha2::Digest>::digest(&data).iter().map(|b| format!("{b:02x}")).collect(),
                Err(_) => String::new(),
            }
        }
        None => String::new(),
    };
    if got != sum {
        common::remove_inside(&tmp, &parent);
        die("the Antigravity CLI download does not match the manifest's SHA-512; nothing was installed");
    }
    if url.contains(".tar.gz") {
        if status("tar", &["-xzf", &payload, "-C", &tmp, "antigravity"]) != 0 {
            common::remove_inside(&tmp, &parent);
            die("the Antigravity CLI archive has no antigravity binary");
        }
        common::or_die(std::fs::rename(format!("{tmp}/antigravity"), &payload), &payload);
    }
    common::or_die(std::fs::set_permissions(&payload, std::os::unix::fs::PermissionsExt::from_mode(0o755)), &payload);
    common::or_die(std::fs::rename(&payload, dest), dest);
    if !common::remove_inside(&tmp, &parent) {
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
        say(register_mcp(false, r));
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

    common::or_die(std::fs::create_dir_all(&prefix), &prefix);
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
    say(register_mcp(true, r));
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
        common::or_die(common::gone(&shim), &shim);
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
        common::or_die(common::gone(&one), &one);
        // and the ones an update set aside
        for old in common::matches(&format!("{prefix}/bin"), &format!("{}.*.old", glob::Pattern::escape(&r.bin))) {
            common::or_die(common::gone(&old), &old);
        }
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
    let dest = format!("{}/{}", polkit_rules_dir(), std::path::Path::new(&rule).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
    match sub.as_str() {
        "-h" | "--help" => out(GUARD_HELP),
        "status" => {
            if common::uid().map_or(true, |u| u == 0) {
                die("'agent guard' checks your session; drop the sudo");
            }
            common::need("pkcheck");
            if json {
                let actions: Vec<crate::jv::Value> =
                    guard_answers().iter().map(|(a, v)| crate::jv::json!({"id": a, "answer": v})).collect();
                out(&format!("{}\n", crate::jv::pretty(&crate::jv::json!({"state": guard_state(), "actions": actions}))));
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
            if !holds_marker(&dest) {
                die(&format!("{dest} is not the rule 'agent guard' installs; leaving it alone"));
            }
            if let Err(e) = common::gone(&dest) {
                die(&format!("could not remove {dest}: {e}"));
            }
            out(&format!("guard off: removed {dest}\n"));
        }
        "on" => {
            common::no_json(json, "agent guard on");
            need_root("agent guard on");
            if !common::readable(&rule) {
                die(&format!("the guard rule is not staged in this image ({rule})"));
            }
            if common::exists(&dest) && std::fs::read(&rule).is_ok_and(|a| std::fs::read(&dest).is_ok_and(|b| a == b)) {
                out(&format!("guard is already on ({dest})\n"));
                exit(0);
            }
            if common::exists(&dest) && !holds_marker(&dest) {
                die(&format!("{dest} exists and is not ours; leaving it alone"));
            }
            // a new file (never written through an old one's link), mode 0644
            let put = || -> std::io::Result<()> {
                if let Some(d) = std::path::Path::new(&dest).parent() {
                    std::fs::create_dir_all(d)?;
                }
                common::gone(&dest)?;
                std::fs::copy(&rule, &dest)?;
                std::fs::set_permissions(&dest, std::os::unix::fs::PermissionsExt::from_mode(0o644))
            };
            if let Err(e) = put() {
                die(&format!("could not write {dest}: {e}"));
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

/// Whether the file at that path holds the guard rule's marker.
fn holds_marker(path: &str) -> bool {
    match std::fs::read(path) {
        Ok(b) => String::from_utf8_lossy(&b).contains(GUARD_MARKER),
        Err(e) => {
            eprintln!("pulsar: {path}: {e}");
            false
        }
    }
}

// ---------------------------------------------------------------------------
// The project's sandbox setting, for bare `agent`.
// ---------------------------------------------------------------------------

/// The folder this runs in, as the user reached it: PWD from the
/// environment when it names this folder, else the folder's path.
fn reached_cwd() -> String {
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

// ---------------------------------------------------------------------------
// agent, bare -- the one-screen answer to "what does this machine give an
// agent": the guide, the agents installed, and whether guard is on.
// ---------------------------------------------------------------------------

fn agent_status(json: bool) -> ! {
    let md = agents_md();
    let guide = common::readable(&md);
    let guard = if common::uid() == Some(0) { "unknown" } else { guard_state() };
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
    let (sb, sbsrc) = crate::sandbox::setting_resolve("sandbox", &crate::sandbox::project_root(&reached_cwd()).1);
    if json {
        use crate::jv::{json, Value};
        let agents: Vec<Value> = rows
            .split('\n')
            .filter(|l| !l.is_empty())
            .map(|l| {
                let f: Vec<&str> = l.split('\t').collect();
                let g = |i: usize| f.get(i).map(|x| Value::from(*x)).unwrap_or(Value::Null);
                json!({"name": g(0), "command": g(1), "install": g(2)})
            })
            .collect();
        out(&format!(
            "{}\n",
            crate::jv::pretty(&json!({"guide": {"path": md, "present": guide}, "agents": agents,
                "guard": guard, "sandbox": {"here": sb, "from": sbsrc}}))
        ));
        exit(0);
    }
    if guide {
        out(&format!("guide    {md}  (pulsar agent guide)\n"));
    } else {
        out("guide    none in this image\n");
    }
    if !rows.is_empty() {
        for l in rows.lines() {
            let f = fields(l, &['\t'], 3);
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

pub fn agent_help() -> ! {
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
pub fn agent_command(name: &str) -> Option<String> {
    let r = agent_row(name)?;
    let shim = format!("{}/{}", agent_shims(), r.bin);
    if is_our_shim(&shim) {
        Some(shim)
    } else {
        native_launcher(&r.bin)
    }
}

/// The one set with `agent default`, else the only agent installed.
pub fn agent_default_name() -> Option<String> {
    let f = agent_default_file();
    if common::readable(&f) {
        let n = common::read_text(&f).and_then(|t| t.lines().next().map(str::to_string)).unwrap_or_default();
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
    make_parent(&f);
    common::write_file(&f, format!("{n}\n").as_bytes(), None);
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
        } else if std::path::Path::new(exe).file_name().is_some_and(|n| n.to_string_lossy() == *pat) {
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
        // the boot's time: the `btime <seconds>` line of /proc/stat
        let btime = common::read_text(&stat).and_then(|t| {
            t.lines().find_map(|l| l.strip_prefix("btime ").map(|v| v.trim().to_string()))
        });
        if let Some(btime) = btime.filter(|b| !b.is_empty()) {
            args.push(format!("--since=@{btime}"));
        }
    }
    let uid = text("id", &["-u"]).1;
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    // This user's crashes, a row each: pid, time, signal and executable,
    // tab-separated. An entry of the wrong shape ends the reading of the
    // list it is in, and text that is not JSON gives no rows.
    let (_, js) = run::capture(&mut cmd("coredumpctl", &a), None, true);
    let me = crate::jv::value(uid.as_bytes());
    let mut raw = String::new();
    'vals: for v in crate::jv::values(&js).unwrap_or_default() {
        let items: Vec<&crate::jv::Value> = match &v {
            crate::jv::Value::Array(a) => a.iter().collect(),
            crate::jv::Value::Object(o) => o.values().collect(),
            _ => Vec::new(),
        };
        for it in items {
            let Some(u) = crate::jv::key(it, "uid") else { continue 'vals };
            if me.as_ref().is_none_or(|m| crate::jv::cmp(u, m) != std::cmp::Ordering::Equal) {
                continue;
            }
            let row: Vec<crate::jv::Value> =
                ["pid", "time", "sig", "exe"].iter().map(|k| crate::jv::key(it, k).cloned().unwrap_or(crate::jv::NULL)).collect();
            let Some(line) = crate::jv::tsv(&row) else { continue 'vals };
            raw.push_str(&line);
            raw.push('\n');
        }
    }

    if all {
        return run::trimmed(raw.as_bytes());
    }
    let mut kept = String::new();
    for l in raw.lines() {
        let f = fields(l, &['\t'], 4);
        let g = |i: usize| f.get(i).cloned().unwrap_or_default();
        if g(0).is_empty() {
            continue;
        }
        if !crash_ignored(&g(3)) {
            kept.push_str(&format!("{}\t{}\t{}\t{}\n", g(0), g(1), g(2), g(3)));
        }
    }
    run::trimmed(kept.as_bytes())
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
    if let Err(e) = std::os::unix::fs::DirBuilderExt::mode(std::fs::DirBuilder::new().recursive(true), 0o700).create(&dir) {
        die(&format!("could not create {dir}: {e}"));
    }
    let stamp = chrono::Local::now().format("%Y%m%dT%H%M%S").to_string();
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
        // the crashed program, or "a program" where the report names none
        let exe = crate::jv::file_values(&file)
            .and_then(|vals| {
                let mut lines = Vec::new();
                for v in &vals {
                    let e = crate::jv::path(v, &["crash", "executable"])?;
                    lines.push(crate::jv::raw(&crate::jv::alt(e, crate::jv::Value::from("a program"))));
                }
                Some(crate::jv::joined(&lines))
            })
            .unwrap_or_else(|| "a program".into());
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

/// Runs `f` under the umask `m`, and puts the old umask back after.
fn with_umask<T>(m: u32, f: impl FnOnce() -> T) -> T {
    let old = unsafe { libc::umask(m as libc::mode_t) };
    let r = f();
    unsafe { libc::umask(old) };
    r
}

// ---------------------------------------------------------------------------
// The agents' tmux server: its hooks, window sizes
// while the Agents app has a view on a session, and a session's waiting.
// ---------------------------------------------------------------------------

/// tmux on the agents' server, its stderr thrown away. The callers
/// ignore its status.
fn atmux_quiet(args: &[&str]) -> i32 {
    run::status_quiet(&mut atmux(args))
}

/// The agents' server's hooks, as `agent run` sets them.
fn agent_tmux_hooks(cli: &str) {
    agent_tmux_hooks_as(cli, true, false);
}

/// The agents' server's hooks. `must`: a set-hook that fails ends the
/// run with its status (agent run); without it a failure goes on to the
/// next hook (agent attach). `quiet`: tmux's stderr is thrown away.
pub fn agent_tmux_hooks_as(cli: &str, must: bool, quiet: bool) {
    let st = |c: &mut Command| {
        let s = if quiet { run::status_quiet(c) } else { run::status(c) };
        if must {
            exit_unless_ok(s);
        }
    };
    // A bell in any agent's session is the agent asking for you. Quoted
    // twice: for the shell run-shell starts, then for tmux; ## is a # its
    // formats leave alone. Only the real session acts, not the Agents
    // app's views (<name>~app<pid>).
    let hook = format!("{} agent notify", sh_word(cli));
    let inner = tq(&format!("{} #{{session_name}}", hook.replace('#', "##")));
    let bell = format!("if-shell -F '#{{!:#{{m:*~*,#{{session_name}}}}}}' {}", tq(&format!("run-shell -b {inner}")));
    st(&mut atmux(&["set-hook", "-g", "alert-bell", &bell]));
    // An older Pulsar's hooks that cleared waiting on attach and focus go
    // (only those: hooks of your own stay).
    for h in ["client-focus-in", "client-attached", "client-session-changed"] {
        let i0 = format!("{h}[0]");
        let (_, o) = run::text(&mut atmux(&["show-hooks", "-g", &i0]), None, true);
        if o.contains(" agent seen ") {
            atmux_quiet(&["set-hook", "-gu", &i0]);
        }
    }
    // You looked away from a session: what came for it meanwhile may go in
    // now (agent settle).
    for h in ["client-focus-out", "client-detached", "client-session-changed"] {
        let run_shell = format!("run-shell -b {}", tq(&format!("{} agent settle", sh_word(cli)).replace('#', "##")));
        st(&mut atmux(&["set-hook", "-g", &format!("{h}[42]"), &run_shell]));
    }
    // Window sizes while the app has a view on a session (agent sizes), at
    // an index of their own: a plain set-hook replaces every hook of that name.
    let sizes = format!("{} agent sizes", sh_word(cli));
    for h in ["client-attached", "client-session-changed", "session-closed"] {
        let run_shell = format!("run-shell -b {}", tq(&sizes.replace('#', "##")));
        st(&mut atmux(&["set-hook", "-g", &format!("{h}[41]"), &run_shell]));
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
            let f = fields(&l, &['\t'], 2);
            let g = |i: usize| f.get(i).cloned().unwrap_or_default();
            let (sess, tty) = (g(0), g(1));
            let (_, v) = run::text(&mut atmux(&["show-options", "-qv", "-t", &format!("={sess}:"), "@pulsar-view"]), None, true);
            if v != tag {
                continue;
            }
            atmux_quiet(&["refresh-client", "-t", &tty, "-f", flag]);
        }
        exit(0);
    }
    let sessions = sessions_dir();
    common::or_die(std::fs::create_dir_all(&sessions), &sessions);
    // One run at a time, each reading the sessions as they are once it has
    // the lock. flock is handed the lock file's descriptor: the lowest
    // free from 10, kept open here.
    let lock = format!("{sessions}/.sizes.lock");
    let Some(f) = open_out(&lock) else { exit(1) };
    use std::os::fd::AsRawFd;
    let fd = unsafe { libc::fcntl(f.as_raw_fd(), libc::F_DUPFD, 10) };
    if fd < 0 {
        eprintln!("pulsar: {lock}: {}", std::io::Error::last_os_error());
        exit(1);
    }
    drop(f);
    if status("flock", &["-w", "10", &fd.to_string()]) != 0 {
        exit(0);
    }
    let (st, all) = run::text(&mut atmux(&["list-sessions", "-F", "#{session_name}"]), None, true);
    if st != 0 {
        exit(0);
    }
    let listed = format!("{all}\n");
    for base in lines_of(&listed) {
        if base.is_empty() || base.contains('~') {
            continue;
        }
        // A window follows tmux's default: the size of the client typed in
        // last, so the one in use is always filled. It used to follow the
        // smallest client while the app had a view, which left the app's
        // view dotted around whenever the terminal the agent was started
        // from was smaller (kestrel2 on talos, 2026-12-04); this clears
        // that setting from windows that still have it.
        // every window of it, should an agent's session have several
        let (_, ws) = run::capture(&mut atmux(&["list-windows", "-t", &format!("={base}:"), "-F", "#{window_id}"]), None, true);
        for w in lines_of(&String::from_utf8_lossy(&ws)) {
            if w.is_empty() {
                continue;
            }
            atmux_quiet(&["set-option", "-wu", "-t", &w, "window-size"]);
        }
    }
    exit(0)
}

/// The lines of a text: each one that ends in a newline. A last line
/// without one is left out.
fn lines_of(text: &str) -> Vec<String> {
    text.split_inclusive('\n').filter(|l| l.ends_with('\n')).map(|l| l[..l.len() - 1].to_string()).collect()
}

// ---------------------------------------------------------------------------
// cmd_agent's own subcommands.
// ---------------------------------------------------------------------------

/// The subcommands this file answers; the rest are other files'.
pub const SUBCOMMANDS: &[&str] = &["", "-h", "--help", "help", "guide", "list", "add", "remove", "guard", "hooks", "sizes", "seen", "ask", "default"];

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
            common::out_bytes(&common::or_die(std::fs::read(&md), &md));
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
                atmux_quiet(&["set-option", "-u", "-t", &format!("={n}:"), "@pulsar-alert"]);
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
        assert_eq!(fields("\ta\t\tb\tc d\t", &['\t'], 2), vec!["a", "b\tc d"]);
        assert_eq!(fields("a", &['\t'], 3), vec!["a"]);
        assert_eq!(fields("", &['\t'], 3), Vec::<String>::new());
    }

    #[test]
    fn the_table_names_the_agents_and_their_rows() {
        assert_eq!(agent_names(), "claude codex agy opencode");
        let r = agent_row("aider").unwrap();
        assert_eq!((r.bin.as_str(), r.method.as_str(), r.pkg.as_str(), r.prompt.as_str()), ("aider", "uv", "aider-chat", "read"));
        assert_eq!(r.desc, "aider (open source, any provider)");
        assert!(agent_row("copilot").is_none());
        assert!(agent_row("").is_none());
    }

    #[test]
    fn quoting() {
        assert_eq!(sh_word("it's"), "\"it's\"");
        assert_eq!(sh_word("/usr/bin/pulsar"), "/usr/bin/pulsar");
        assert_eq!(sh_word("a b"), "'a b'");
        assert_eq!(tq("it's"), "'it'\"'\"'s'");
    }

    /// The hook texts agent run will hand Codex and agy, written to the file
    /// PULSAR_DUMP_HOOKS names (when it does), for a comparison outside
    /// this test: Codex's -c argument, agy's Stop and PreInvocation
    /// commands.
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
        // the hook text Codex and agy are given, word for word
        assert_eq!(
            format!("{AGENT_TURN}{AGENT_BELL}"),
            r#"[ -z "${PULSAR_SESSION_RECORD:-}" ] || : > "${PULSAR_SESSION_RECORD%.session}.turn" 2>/dev/null; printf "\a" > "${PULSAR_TTY:-/dev/tty}" 2>/dev/null; exit 0"#
        );
    }
}
