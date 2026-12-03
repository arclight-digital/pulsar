//! The command line, read as cli/pulsar's main() reads it, and where each
//! command goes: a group ported to Rust runs here; every other command is
//! handed, with the same arguments and environment, to the bash CLI.

use crate::common::{self, die, exit, out};
use std::ffi::OsString;
use std::os::unix::process::CommandExt;
use std::process::Command;

pub const USAGE: &str = "pulsar: manage a Pulsar system

Health
  pulsar doctor [check]    health checks; exit 1 if one fails. the default
                           command. see: pulsar doctor --help
  pulsar status            every deployment, marked booted, staged or pinned
  pulsar report            a diagnosis bundle to paste: doctor, status,
                           manifest, failed units, recent warnings, graphics,
                           Flatpak. JSON; --text for people. redacted
  pulsar crashes           this boot's crashes. ignore list | add | remove:
                           programs whose crashes and GPU faults are not
                           announced

This image
  pulsar manifest          what is in this image, and what it runs on
  pulsar changelog         packages upgraded, added and removed in the latest
                           published image
  pulsar sbom              this system's packages as SPDX 2.3
  pulsar verify            check the running image's signature and its Rekor entry

Updates and undo
  pulsar update            download and stage the newest image    (root)
  pulsar update --check    is a newer image published? exit 10 if so
  pulsar rollback          boot the previous deployment next      (root)
  pulsar pin [on|off]      keep the booted deployment when old ones
                           are cleaned up (on and off need root)
  pulsar checkpoint        snapshot /etc and your settings and pin the
                           booted deployment, to diff or restore later:
                           list | diff | restore | drop           (root)

Desktop
  pulsar theme <command>   recolor the desktop: list | set <theme> |
                           revert | ...
  pulsar setup <recipe>    apps | devbox | gamemode | quadlet | gamescale
  pulsar screen text|qr    the text or QR code in an area of the screen,
                           onto the clipboard (Super+Print: text, if the
                           shortcut was free)

Agents
  pulsar agent             the guide, installed agents, guard state:
                           guide | list | add | remove | default | run |
                           attach | sessions | diff | undo | usage | disk |
                           read | send | inbox | messages | whoami |
                           settings | sandbox [on|off] | guard [on|off]
  pulsar agent model on    a local model server for agents, on the GPU
                           when there is one
  pulsar agent ask         start your agent on a redacted report of this
                           machine; --crash latest for the last crash
  pulsar mcp               this machine's facts as MCP tools, for any agent
                           (agent add registers it)
  pulsar job               long commands (a training run, a build) in their own
                           tmux, with a log and a notification when they end:
                           run | list | log | wait | stop | rm | attach
  pulsar machine           your other Pulsar machines, over SSH: add | remove |
                           list | check | sessions | run | job | fetch |
                           shell | discover | announce [on|off] | exec

Options
  --json                   JSON output, anywhere on the line. A command
                           without it says so instead of printing text.
                           `manifest --json` puts host facts under \"host\", so
                           `jq 'del(.host)'` is the baked manifest
  --logo, --no-logo        force or suppress the mark in `manifest`
  --version, --help        pulsar help <command> for one command
";

/// The line `pulsar doctor`'s cli check looks for in /usr/bin/pulsar (and
/// in a `pulsar` earlier on PATH), to tell this CLI from the Pulsar code
/// editor's command of the same name. It was the bash entry's second line;
/// the binary carries it as a line of its own.
#[used]
static SELF_MARK: [u8; 48] = *b"\n# pulsar -- the front door to a Pulsar system.\n";

/// Keeps the mark in the binary: read once, so no linker drops it.
pub fn keep_mark() {
    std::hint::black_box(&SELF_MARK);
}

/// The commands still bash's, handed over whole: none now. What is left of
/// the bash is reached from inside the ported groups (`agent run --tmux`,
/// `doctor crashes --notify` and `doctor gpu-faults --watch`, handed over
/// once their line has been read) and `agent attach` (below).
const BASH: &[&str] = &[];
/// `agent` subcommands ported (with agents.rs's own, agents::PORTED); the
/// rest of `agent` is bash's (attach, and `agent run --tmux`, which
/// agent_run hands over once it has read the line).
const AGENT_PORTED: &[&str] = &[
    "disk", "model", "undo", "diff", "notify", "sessions", "usage", "read", "send", "stage", "whoami", "messages",
    "inbox", "settings", "sandbox", "run",
];

/// An option whose next word is its value, whatever it reads like, once a
/// command has been seen.
const VALUE_OPTS: &[&str] = &[
    "--prompt", "--name", "--dir", "--title", "--from", "--reply-to", "--job", "--file", "--lines", "--take",
    "--paste", "--cap", "--icon", "--crash",
];

/// The lines of the usage for one command, for its --help when it has no
/// help of its own. A command whose lines are missing gets the whole usage.
pub fn usage_for(c: &str) {
    let mut lines = Vec::new();
    let mut f = false;
    for l in USAGE.lines() {
        if l.starts_with("  pulsar ") {
            f = l.split_whitespace().nth(1) == Some(c);
        }
        if (!l.is_empty() && !l.starts_with(' ')) || l.is_empty() {
            f = false;
        }
        if f {
            lines.push(l);
        }
    }
    if lines.is_empty() {
        common::out_cat(USAGE);
    } else {
        out(&format!("{}\n", lines.join("\n")));
    }
}

/// Where the bash CLI is: PULSAR_SH, else beside the image's other programs.
pub fn bash_cli() -> OsString {
    match std::env::var_os("PULSAR_SH") {
        Some(p) if !p.is_empty() => p,
        _ => "/usr/libexec/pulsar/pulsar-sh".into(),
    }
}

/// This program's own path, for what runs pulsar again. By its name, as
/// the bash's "$SELF" was: a file replaced while this one runs (an
/// update, a rebuild) is read by the kernel as "<path> (deleted)", and
/// what runs pulsar later wants the file at the path.
pub fn self_path() -> OsString {
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    let p = std::env::current_exe().map(OsString::from).unwrap_or_else(|_| "/usr/bin/pulsar".into());
    match p.as_bytes().strip_suffix(b" (deleted)") {
        Some(b) => OsString::from_vec(b.to_vec()),
        None => p,
    }
}

/// Hands the whole command line to the bash CLI. PULSAR_FRONT tells it
/// that pulsar, run again, is this program.
pub fn handoff(argv: &[OsString]) -> ! {
    common::flush();
    let sh = bash_cli();
    let e = Command::new(&sh).args(argv).env("PULSAR_FRONT", self_path()).exec();
    if e.kind() == std::io::ErrorKind::NotFound {
        eprintln!("pulsar: missing {}", sh.to_string_lossy());
    } else {
        eprintln!("pulsar: could not run {}: {}", sh.to_string_lossy(), common::strerror(&e));
    }
    std::process::exit(1)
}

/// The parsed line: the global flags, and the words left.
pub struct Line {
    pub json: bool,
    pub args: Vec<OsString>,
}

impl Line {
    pub fn strs(&self) -> Vec<String> {
        self.args.iter().map(|a| a.to_string_lossy().into_owned()).collect()
    }
}

pub fn main(argv: Vec<OsString>) -> ! {
    let s: Vec<String> = argv.iter().map(|a| a.to_string_lossy().into_owned()).collect();
    // `theme` is found before the global flag loop, which would otherwise
    // eat --json and --help that belong to the engine. Global flags BEFORE
    // it are this CLI's, and theme ignores them; --help/--version there
    // still mean what they always did.
    let mut pre_json = false;
    for (i, a) in s.iter().enumerate() {
        match a.as_str() {
            "-h" | "--help" | "-V" | "--version" => break,
            "--json" => pre_json = true,
            x if x.starts_with('-') => continue,
            "theme" => {
                let mut rest: Vec<OsString> = argv[i + 1..].to_vec();
                // the engine owns --json; one given before `theme` is passed on
                if pre_json {
                    rest.push("--json".into());
                }
                common::home_fallback();
                crate::desktop::cmd_theme(rest)
            }
            _ => break,
        }
    }
    let mut json = false;
    let mut logo: Option<&str> = None;
    let mut kept: Vec<usize> = Vec::new();
    let (mut seen_cmd, mut verbatim, mut value) = (false, false, false);
    for (i, a) in s.iter().enumerate() {
        // After a command's `--`, everything belongs to whatever it runs.
        if verbatim {
            kept.push(i);
            continue;
        }
        // an option's value is that option's, whatever it reads like
        if value {
            value = false;
            kept.push(i);
            continue;
        }
        if seen_cmd && VALUE_OPTS.contains(&a.as_str()) {
            value = true;
            kept.push(i);
            continue;
        }
        match a.as_str() {
            "--" => {
                if seen_cmd {
                    verbatim = true;
                }
                kept.push(i);
            }
            "--json" => json = true,
            "--logo" => logo = Some("always"),
            "--no-logo" => logo = Some("never"),
            // Once a subcommand has been seen, --help belongs to IT.
            "-h" | "--help" => {
                if seen_cmd {
                    kept.push(i)
                } else {
                    common::out_cat(USAGE);
                    exit(0)
                }
            }
            // likewise --version: after a command it may be a prompt's text
            "-V" | "--version" => {
                if seen_cmd {
                    kept.push(i)
                } else {
                    out(&format!("pulsar {}\n", common::version()));
                    exit(0)
                }
            }
            x if x.starts_with('-') => kept.push(i),
            _ => {
                seen_cmd = true;
                kept.push(i)
            }
        }
    }
    // ${1:-doctor}: an empty first word is doctor too, and shifted off
    let cmd = kept.first().map(|&i| s[i].clone()).filter(|c| !c.is_empty()).unwrap_or_else(|| "doctor".into());
    let rest: Vec<OsString> = kept.iter().skip(1).map(|&i| argv[i].clone()).collect();
    let rest_s: Vec<String> = kept.iter().skip(1).map(|&i| s[i].clone()).collect();

    // Not ported: the bash CLI, with the line as it was given.
    let ported = match cmd.as_str() {
        c if BASH.contains(&c) => false,
        "agent" => {
            let a = rest_s.first().map_or("", String::as_str);
            AGENT_PORTED.contains(&a) || crate::agents::PORTED.contains(&a)
        }
        _ => true,
    };
    if !ported {
        handoff(&argv);
    }

    common::home_fallback();
    // a JSON or LOGO in the environment is the shell variable bash set
    // here, and what it runs sees the value it set
    if std::env::var_os("JSON").is_some() {
        std::env::set_var("JSON", if json { "1" } else { "0" });
    }
    if let (Some(l), true) = (logo, std::env::var_os("LOGO").is_some()) {
        std::env::set_var("LOGO", l);
    }
    // jq is needed by nearly everything -- but not by help, which is how
    // you find out what this is on a box that lacks jq.
    let joined = format!(" {} ", rest_s.join(" "));
    if !joined.contains(" -h ") && !joined.contains(" --help ") && cmd != "help" && cmd != "agent" {
        common::need("jq");
    }
    // Commands with JSON output handle --json themselves; the rest refuse it.
    if !matches!(
        cmd.as_str(),
        "doctor" | "status" | "manifest" | "changelog" | "report" | "update" | "pin" | "checkpoint" | "agent"
            | "machine" | "job" | "help"
    ) {
        common::no_json(json, &cmd);
    }
    let line = Line { json, args: rest };
    match cmd.as_str() {
        "changelog" => {
            common::no_args("changelog", &rest_s);
            crate::image::cmd_changelog(&line)
        }
        "sbom" => {
            common::no_args("sbom", &rest_s);
            crate::image::cmd_sbom(&line)
        }
        "verify" => crate::image::cmd_verify(&rest_s),
        "update" => crate::update::cmd_update(&line),
        "rollback" => crate::update::cmd_rollback(&line),
        "pin" => crate::update::cmd_pin(&line),
        "checkpoint" => crate::checkpoint::cmd_checkpoint(&line),
        "report" => crate::report::cmd_report(&line.args),
        // bare `crashes` (or an empty first word) is doctor's crashes check
        "crashes" if line.args.first().map_or(true, |a| a.is_empty()) => {
            crate::doctor::cmd_doctor(&Line { json, args: vec!["crashes".into()] }, &argv)
        }
        "crashes" => crate::report::cmd_crashes(&line.args),
        "screen" => crate::desktop::cmd_screen(&rest_s),
        "setup" => crate::setup::cmd_setup(&line.args),
        "agent" => cmd_agent(&line),
        "doctor" => crate::doctor::cmd_doctor(&line, &argv),
        "mcp" => crate::agents::cmd_mcp(&rest_s),
        "job" => crate::job::cmd_job(&line),
        "machine" => crate::machine::cmd_machine(&line),
        "help" => cmd_help(&line.args),
        "status" | "manifest" => crate::system::cmd(&cmd, &rest_s, json, logo),
        _ => {
            common::flush();
            eprint!("{USAGE}");
            die(&format!("unknown command: {cmd}"))
        }
    }
}

/// The ported part of `pulsar agent`: its prelude for each, as cmd_agent
/// has it.
fn cmd_agent(line: &Line) -> ! {
    let a = line.strs();
    // Pulsar's own "a session started here" notices are agent_announce's
    // alone, never from the environment of whoever runs agent send
    std::env::remove_var("AGENT_SEND_ANNOUNCE");
    let sub = a.first().map_or("", String::as_str);
    let rest = a.get(1..).unwrap_or(&[]);
    match sub {
        "disk" => {
            common::need_user("agent disk");
            crate::disk::agent_disk(line.json, rest)
        }
        "model" => {
            common::no_json(line.json, "agent model");
            common::need_user("agent model");
            crate::model::agent_model(rest)
        }
        "undo" => {
            common::need_user("agent undo");
            crate::undo::agent_undo(line.json, rest)
        }
        "diff" => {
            common::need_user("agent diff");
            crate::undo::agent_diff(line.json, rest, &line.args[1..])
        }
        "notify" => {
            common::need_user("agent notify");
            crate::alerts::agent_notify(rest)
        }
        "sessions" => {
            common::need_user("agent sessions");
            crate::sessions::agent_sessions(line.json, rest)
        }
        "usage" => {
            common::need_user("agent usage");
            crate::sessions::agent_usage(line.json, rest)
        }
        "read" => {
            common::need_user("agent read");
            crate::messages::agent_read(line.json, rest)
        }
        // stage is what another machine's agent send calls: only a
        // message's text and who it's from
        "send" | "stage" => {
            common::no_json(line.json, "agent send");
            common::need_user("agent send");
            crate::messages::agent_send(sub == "stage", rest)
        }
        "whoami" => {
            common::need_user("agent whoami");
            crate::messages::agent_whoami(line.json)
        }
        "messages" => {
            common::need_user("agent messages");
            crate::messages::agent_messages(line.json, rest)
        }
        "inbox" => {
            common::need_user("agent inbox");
            crate::messages::agent_inbox(line.json, rest)
        }
        "settings" => {
            common::need_user("agent settings");
            crate::messages::agent_settings(line.json, rest)
        }
        "sandbox" => {
            common::no_json(line.json, "agent sandbox");
            common::need_user("agent sandbox");
            crate::sandbox::agent_sandbox(rest)
        }
        "run" => {
            common::no_json(line.json, "agent run");
            common::need_user("agent run");
            crate::sandbox::agent_run(&line.args[1..])
        }
        _ => crate::agents::cmd_agent(line.json, sub, rest),
    }
}

fn cmd_help(args: &[OsString]) -> ! {
    if args.len() > 1 {
        die("usage: pulsar help [command]");
    }
    let c = args.first().cloned().unwrap_or_default();
    if c.is_empty() {
        common::out_cat(USAGE);
        exit(0);
    }
    common::exec(&self_path(), &[c, "--help".into()])
}
