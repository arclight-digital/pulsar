//! run-step -- one RUN step of a Containerfile, run for real, without a build.
//!
//! ```text
//! pulsar-gate run-step <Containerfile> <line> [--after LINE]... [--image IMAGE]
//!                      [--repo DIR] [--build-arg K=V]... [--shell]
//!                      [--secret ID=FILE]... [--pod POD] [--volume SPEC]...
//!                      [--prep CMD] [--check CMD]
//! ```
//!
//! The step at <line> runs in a container of IMAGE (by default the published
//! image whose earlier steps already ran: ghcr.io/arclight-digital/pulsar:latest),
//! as the build runs it:
//!
//!   - every COPY before the step is replayed from this checkout (the files the
//!   step reads are this commit's, not the published image's);
//!   - the step's own --mount=type=bind sources are mounted where it says; a
//!   mount from a named stage (from=flatpak-fix) mounts what that stage
//!   makes, built for real with podman build --target;
//!   - a step inside a named stage is not run in IMAGE: the stage is built,
//!   which runs it where the build does (2026-12-01: flatpak-fix's build
//!   step, replayed in the published image, left its build dependencies
//!   there, and the step that mounts its output found nothing);
//!   - ARG values (defaults, then --build-arg) are in its environment;
//!   - the body runs verbatim under /bin/sh -c, as podman build does;
//!   - --repo DIR is the checkout whose Containerfile and files are used (by
//!   default this checkout; the gate passes a commit's clone);
//!   - --after LINE runs an earlier RUN step first, in the same container and in
//!   file order with the COPYs, for a step that needs what that one made (the
//!   final enable step needs the broker units the gamescale step installs).
//!
//! A step that needs a secret (--mount=type=secret) is refused unless the
//! caller hands one over with --secret ID=FILE: the file is mounted read-only
//! where the step's mount says, as the build mounts it. That is for a harness
//! that stands up a stand-in for what the secret opens (signer-check: a
//! signer with a test key); nothing here invents a secret. --pod runs the
//! container in a pod (to reach such a stand-in on its loopback), --volume
//! adds a mount, --prep runs a command before everything else and --check one
//! after the step passes, in the same container. Exit status is the step's,
//! or the check's when there is one.
//!
//! --no-copies replays no COPY: a base step, which a build runs before any of
//! Pulsar's files are in.

use indexmap::{IndexMap, IndexSet};
use std::collections::{HashMap, HashSet};

use crate::containerfile::{self as cfile, re};
use crate::{proc, Fail, R};

const NAME: &str = "run-step";

/// One RUN step of a Containerfile, run for real, without a build.
#[derive(clap::Parser, Debug)]
#[command(name = "run-step")]
pub struct Args {
    /// the Containerfile, in the checkout
    pub containerfile: String,
    /// the line the RUN step starts at (or a line inside it)
    pub line: usize,
    /// the image to run in (default: the published one)
    #[arg(long)]
    pub image: Option<String>,
    #[arg(long = "build-arg", value_name = "K=V")]
    pub build_arg: Vec<String>,
    /// an earlier RUN step to run first, by its line
    #[arg(long, value_name = "LINE")]
    pub after: Vec<usize>,
    /// the checkout (default: this one)
    #[arg(long)]
    pub repo: Option<String>,
    /// a shell in the prepared container instead
    #[arg(long)]
    pub shell: bool,
    /// the file a secret mount gets
    #[arg(long, value_name = "ID=FILE")]
    pub secret: Vec<String>,
    #[arg(long)]
    pub pod: Option<String>,
    #[arg(long)]
    pub volume: Vec<String>,
    /// a command run first, in the container
    #[arg(long)]
    pub prep: Option<String>,
    /// a command run after the step passes, in the container
    #[arg(long)]
    pub check: Option<String>,
    /// replay no COPY (a base step, which a build runs before any)
    #[arg(long)]
    pub no_copies: bool,
}

/// A word quoted for the shell.
fn q(s: &str) -> R<String> {
    match shlex::try_quote(s) {
        Ok(w) => Ok(w.into_owned()),
        Err(e) => Err(Fail::Msg(format!("{NAME}: {} can't be quoted for a shell: {e}", s.escape_debug()))),
    }
}

/// A path's last part.
fn last_part(p: &str) -> &str {
    p.rsplit('/').next().unwrap_or(p)
}

/// What to remove at the end, last made first.
enum Made {
    Image(String),
    Container(String),
    Dir(String),
}

struct State {
    cf: String,
    repo: String,
    args: IndexMap<String, String>,
    stages: IndexMap<String, (usize, usize)>,
    secrets: HashMap<String, String>,
    /// stage -> image tag, built once
    made: HashMap<String, String>,
    cleanup: Vec<Made>,
    /// (stage, source) -> temp folder
    copies: HashMap<(String, String), String>,
}

impl State {
    fn build_stage(&mut self, name: &str) -> R<String> {
        if let Some(t) = self.made.get(name) {
            return Ok(t.clone());
        }
        let tag = format!("localhost/run-step-{name}:{}", std::process::id());
        let mut cmd: Vec<String> =
            ["podman", "build", "--target", name, "-t", &tag, "-f", &self.cf].iter().map(|s| s.to_string()).collect();
        for (k, v) in &self.args {
            cmd.push("--build-arg".into());
            cmd.push(format!("{k}={v}"));
        }
        crate::say_err(&format!("run-step: building stage {name} (podman build --target {name})"));
        cmd.push(self.repo.clone());
        let rc = proc::call_to(NAME, &cmd, proc::Sink::Stderr)?;
        if rc != 0 {
            return Err(Fail::Msg(format!("run-step: stage {name} did not build")));
        }
        self.made.insert(name.to_string(), tag.clone());
        self.cleanup.push(Made::Image(tag.clone()));
        Ok(tag)
    }

    /// a copy of SOURCE from what stage NAME makes, in a temp folder
    fn stage_output(&mut self, name: &str, source: &str) -> R<String> {
        let key = (name.to_string(), source.to_string());
        if let Some(d) = self.copies.get(&key) {
            return Ok(d.clone());
        }
        let tag = self.build_stage(name)?;
        let ctr = proc::capture(NAME, &["podman", "create", &tag, "true"])?.trim().to_string();
        self.cleanup.push(Made::Container(ctr.clone()));
        let d = proc::private_temp_dir(NAME, &format!("run-step-{name}-"), "/var/tmp")?;
        self.cleanup.push(Made::Dir(d.clone()));
        // a folder or a single file (pulsar-build's binary), at a path named
        // for it, which is what gets mounted
        let b = last_part(source.trim_end_matches('/'));
        let dest = crate::join(&d, if b.is_empty() { "root" } else { b });
        proc::run(NAME, &["podman", "cp", &format!("{ctr}:{source}"), &dest], proc::Sink::Inherit)?;
        self.copies.insert(key, dest.clone());
        Ok(dest)
    }

    fn tidy(&mut self) {
        for m in self.cleanup.drain(..).rev() {
            match m {
                Made::Dir(d) => {
                    let _ = std::fs::remove_dir_all(d);
                }
                Made::Container(c) => proc::quiet(&["podman", "rm", "-f", &c]),
                Made::Image(i) => proc::quiet(&["podman", "rmi", "-f", &i]),
            }
        }
    }

    /// The -v mounts a RUN's flags ask for, and its body.
    fn run_body(&mut self, text: &str, at: usize) -> R<(Vec<String>, String)> {
        let (flags, body) = cfile::split_flags(text.get(3..).unwrap_or_default())?;
        let mut mounts = Vec::new();
        for f in &flags {
            if !f.starts_with("--mount=") {
                continue;
            }
            let opts = cfile::mount_opts(f);
            if opts.get("type").map(String::as_str) == Some("secret") {
                let Some(sid) = opts.get("id").cloned() else {
                    return Err(Fail::Msg(format!("run-step: line {at} has a secret mount with no id")));
                };
                let Some(file) = self.secrets.get(&sid).cloned() else {
                    return Err(Fail::Msg(format!(
                        "run-step: line {at} needs the secret {sid}; it can only run where that is"
                    )));
                };
                let target = match opts.get("target") {
                    Some(t) if !t.is_empty() => t.clone(),
                    _ => format!("/run/secrets/{sid}"),
                };
                mounts.push("-v".into());
                mounts.push(format!("{file}:{target}:ro"));
                continue;
            }
            if opts.get("type").map_or("bind", String::as_str) != "bind" {
                continue;
            }
            let target = || {
                opts.get("target").cloned().ok_or_else(|| Fail::Msg(format!("run-step: line {at} has a bind mount with no target")))
            };
            if let Some(frm) = opts.get("from") {
                if !self.stages.contains_key(frm) {
                    return Err(Fail::Msg(format!(
                        "run-step: line {at} mounts from {frm}, which is not a stage of {}",
                        self.cf
                    )));
                }
                let src = opts.get("source").cloned().unwrap_or_else(|| "/".into());
                let host = self.stage_output(frm, &src)?;
                mounts.push("-v".into());
                mounts.push(format!("{host}:{}:ro", target()?));
            } else {
                let Some(src) = opts.get("source") else {
                    return Err(Fail::Msg(format!("run-step: line {at} has a bind mount with no source")));
                };
                mounts.push("-v".into());
                mounts.push(format!("{}:{}:ro", crate::join(&self.repo, src), target()?));
            }
        }
        Ok((mounts, body))
    }
}

pub fn main(argv: &[String]) -> R<i32> {
    let a: Args = crate::parse(NAME, argv);
    proc::catch(libc::SIGINT);
    let repo = crate::repo_dir(NAME, a.repo.as_deref())?;
    let mut secrets = HashMap::new();
    for kv in &a.secret {
        let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
        if k.is_empty() || !std::path::Path::new(v).is_file() {
            return Err(Fail::Msg(format!("run-step: --secret {kv}: give ID=FILE, an existing file")));
        }
        let file = std::fs::canonicalize(v).map_err(|e| crate::io_fail(NAME, v, &e))?;
        secrets.insert(k.to_string(), file.to_string_lossy().into_owned());
    }
    let cf = crate::join(&repo, &a.containerfile);
    let ins = cfile::instructions(&cf)?;
    let line = a.line;
    let target: Vec<&(usize, String)> = ins.iter().filter(|i| i.0 <= line).collect();
    let Some(&(step_line, ref step)) = target.last().copied().filter(|t| t.1.trim_start().starts_with("RUN")) else {
        return Err(Fail::Msg(format!("run-step: no RUN instruction starts at or above line {line} of {cf}")));
    };
    let step = step.clone();
    let before: Vec<(usize, String)> = ins.iter().filter(|i| i.0 < step_line).cloned().collect();
    let stages = cfile::named_stages(&cf)?;

    let mut args: IndexMap<String, String> = IndexMap::new();
    for (_, text) in before.iter().chain(std::iter::once(&(0, "ARG FEDORA_VERSION".to_string()))) {
        if let Some(m) = re!(r"^ARG\s+(\w+)(?:=(.*))?$").captures(text.trim()) {
            if let Some(v) = m.get(2) {
                args.insert(m[1].to_string(), v.as_str().trim().trim_matches('"').to_string());
            }
        }
    }
    for kv in &a.build_arg {
        let (k, v) = kv.split_once('=').unwrap_or((kv, ""));
        args.insert(k.to_string(), v.to_string());
    }

    let mut st = State {
        cf: cf.clone(),
        repo: repo.clone(),
        args,
        stages,
        secrets,
        made: HashMap::new(),
        cleanup: Vec::new(),
        copies: HashMap::new(),
    };
    // the clean-up runs however this ends
    let r = steps(&mut st, &a, &ins, step_line, &step, &before);
    st.tidy();
    r
}

fn steps(
    st: &mut State,
    a: &Args,
    ins: &[(usize, String)],
    step_line: usize,
    step: &str,
    before: &[(usize, String)],
) -> R<i32> {
    let image = a.image.as_deref().unwrap_or("ghcr.io/arclight-digital/pulsar:latest").to_string();
    let after = &a.after;
    let starts: HashSet<usize> = ins.iter().map(|i| i.0).collect();
    let text_of: HashMap<usize, &str> = ins.iter().map(|(ln, t)| (*ln, t.as_str())).collect();
    for &ln in after {
        let ok = starts.contains(&ln) && text_of[&ln].trim_start().starts_with("RUN") && ln < step_line;
        if !ok {
            return Err(Fail::Msg(format!("run-step: --after {ln} is not a RUN instruction before line {step_line}")));
        }
    }
    let in_after = |ln: usize| after.contains(&ln);

    // The stages the image is built from: the last, and the stages its FROM
    // comes from (FROM ${BASE}, BASE=base). Their steps run in IMAGE; a step
    // in any other named stage (a build tool's: flatpak-fix, pulsar-build) is
    // checked by building that stage.
    let froms: Vec<(usize, &str)> =
        ins.iter().filter(|(_, t)| re!(r"(?i)^FROM\s").is_match(t)).map(|(ln, t)| (*ln, t.as_str())).collect();
    let mut globals: HashMap<String, String> = HashMap::new();
    for (ln, t) in ins {
        if !froms.is_empty() && *ln >= froms[0].0 {
            break;
        }
        if let Some(m) = re!(r"^ARG\s+(\w+)=(.*)$").captures(t.trim()) {
            globals.insert(m[1].to_string(), m[2].trim().trim_matches('"').to_string());
        }
    }
    let mut image_stages: HashSet<String> = HashSet::new();
    let mut r#ref: String = froms.last().map_or(String::new(), |f| f.1.to_string());
    loop {
        let Some(m) = re!(r"(?i)^FROM\s+(\S+)(?:\s+AS\s+(\S+))?").captures(&r#ref) else { break };
        if let Some(n) = m.get(2) {
            image_stages.insert(n.as_str().to_string());
        }
        let name = crate::changed_steps::substitute(&m[1], &globals);
        let want = regex::Regex::new(&format!(r"(?i)^FROM\s+\S+\s+AS\s+{}\s*$", regex::escape(&name))).expect("an escaped name");
        let nxt = froms.iter().find(|(_, t)| want.is_match(t)).map(|(_, t)| t.to_string());
        match nxt {
            Some(n) if !image_stages.contains(&name) => r#ref = n,
            _ => break,
        }
    }
    let tool_stage = |stages: &IndexMap<String, (usize, usize)>, line: usize| -> Option<String> {
        cfile::stage_at(stages, line).filter(|s| !image_stages.contains(*s)).map(str::to_string)
    };

    // Which stage each instruction is in, and which stages the step's own
    // stage copies in whole (COPY --from=userland / /): only those COPYs are
    // replayed, not a build-tool stage's (pulsar-build's COPY of its source).
    let mut stage_of: HashMap<usize, Option<String>> = HashMap::new();
    let mut cur: Option<String> = None;
    for (ln, text) in ins {
        if let Some(m) = re!(r"(?i)^FROM\s+\S+(?:\s+AS\s+(\S+))?").captures(text) {
            cur = Some(m.get(1).map_or(format!("@{ln}"), |g| g.as_str().to_string()));
        }
        stage_of.insert(*ln, cur.clone());
    }
    let mut whole: IndexSet<Option<String>> = IndexSet::new();
    whole.insert(stage_of[&step_line].clone());
    for (ln, text) in ins {
        if stage_of[ln] == stage_of[&step_line] && text.starts_with("COPY") {
            let (fl, rest) = cfile::split_flags(text.get(4..).unwrap_or_default())?;
            let src: Vec<String> =
                fl.iter().filter(|f| f.starts_with("--from=")).map(|f| f.split_once('=').unwrap().1.to_string()).collect();
            if !src.is_empty() && rest.split_whitespace().next() == Some("/") {
                whole.insert(Some(src[0].clone()));
            }
        }
    }

    // a step inside a build tool's stage: the stage's own build is the real run
    if let Some(own) = tool_stage(&st.stages, step_line) {
        st.build_stage(&own)?;
        crate::say_err(&format!("run-step: line {step_line} is in stage {own}, which built"));
        return Ok(0);
    }

    // COPYs and the chosen RUNs, in file order, then the step itself
    let mut prep: Vec<String> = vec!["set -e".into()];
    let mut mounts: Vec<String> = Vec::new();
    let mut bodies: Vec<String> = Vec::new();
    let mut ncopy = 0;
    if let Some(p) = a.prep.as_deref().filter(|p| !p.is_empty()) {
        prep.push(format!("echo \"run-step: prep\" >&2; /bin/sh -c {}", q(p)?));
    }
    for (ln, text) in before {
        if text.starts_with("COPY") {
            let (flags, rest) = cfile::split_flags(text.get(4..).unwrap_or_default())?;
            if !whole.contains(&stage_of[ln]) || a.no_copies {
                continue;
            }
            let frm = flags.iter().find(|f| f.starts_with("--from=")).map(|f| f.split_once('=').unwrap().1.to_string());
            if let Some(f) = &frm {
                if !st.stages.contains_key(f) || whole.contains(&Some(f.clone())) {
                    // an outside image's files (not this commit's), or a stage
                    // copied in whole, whose own COPYs are replayed instead
                    continue;
                }
            }
            // a COPY's words that don't read as shell words are an error,
            // never an empty list
            let Some(parts) = shlex::split(&rest) else {
                return Err(Fail::Msg(format!("{NAME}: line {ln}: the COPY's quotes don't close")));
            };
            let Some((dst, srcs)) = parts.split_last() else {
                return Err(Fail::Msg(format!("{NAME}: line {ln}: COPY names nothing")));
            };
            for src in srcs {
                if let Some(frm) = &frm {
                    // a build stage's output (pulsar's Rust programs): built
                    // here from this commit, copied in where the COPY says
                    let host = st.stage_output(frm, src)?;
                    let n = mounts.len();
                    mounts.push("-v".into());
                    mounts.push(format!("{host}:/run-step-stage/{n}:ro"));
                    let inside = format!("/run-step-stage/{n}");
                    if src.ends_with('/') {
                        prep.push(format!("mkdir -p {} && cp -a {}/. {}", q(dst)?, q(&inside)?, q(dst)?));
                    } else if dst.ends_with('/') {
                        prep.push(format!("mkdir -p {} && cp -a {} {}", q(dst)?, q(&inside)?, q(&format!("{dst}{}", last_part(src)))?));
                    } else {
                        prep.push(format!("mkdir -p {} && cp -a {} {}", q(&parent(dst))?, q(&inside)?, q(dst)?));
                    }
                    continue;
                }
                let from = format!("/repo/{src}");
                if src.ends_with('/') {
                    prep.push(format!("mkdir -p {} && cp -a {}. {}", q(dst)?, q(&from)?, q(dst)?));
                } else if dst.ends_with('/') {
                    prep.push(format!("mkdir -p {} && cp -a {} {}", q(dst)?, q(&from)?, q(dst)?));
                } else {
                    prep.push(format!("mkdir -p {} && cp -a {} {}", q(&parent(dst))?, q(&from)?, q(dst)?));
                }
            }
            ncopy += 1;
        } else if in_after(*ln) && tool_stage(&st.stages, *ln).is_some() {
            // built as its stage (by a from= mount below, or here), not in IMAGE
            let s = tool_stage(&st.stages, *ln).unwrap();
            st.build_stage(&s)?;
        } else if in_after(*ln) {
            let (m, body) = st.run_body(text, *ln)?;
            mounts.extend(m);
            bodies.push(body);
            prep.push(format!("echo \"run-step: running line {ln} first\" >&2"));
            prep.push(format!("/bin/sh -c \"${{{}}}\"", bodies.len() + 2));
        }
    }
    let (m, body) = st.run_body(step, step_line)?;
    mounts.extend(m);
    prep.push(format!(
        "echo \"run-step: {ncopy} COPY instruction(s) before line {step_line} replayed; running the step\" >&2"
    ));
    if a.shell {
        prep.push("exec bash".into());
    } else if let Some(c) = a.check.as_deref().filter(|c| !c.is_empty()) {
        prep.push("/bin/sh -c \"$2\"".into());
        prep.push(format!("echo \"run-step: the step passed; checking\" >&2; exec /bin/sh -c {}", q(c)?));
    } else {
        prep.push("exec /bin/sh -c \"$2\"".into());
    }

    // one mount per target: chained steps that mount the same thing at the same
    // place (two steps mounting the rust stage's repo-key, two reading
    // flatpak-fix's RPMs) share it; podman refuses a destination twice
    let mut seen: HashMap<String, String> = HashMap::new();
    let mut vols: Vec<String> = Vec::new();
    for pair in mounts.chunks(2) {
        let (host, rest) = pair[1].split_once(':').unwrap_or((&pair[1], ""));
        let target = rest.rsplit_once(':').map_or(rest, |(t, _)| t).to_string();
        if let Some(h) = seen.get(&target) {
            if h != host {
                return Err(Fail::Msg(format!("run-step: two chained steps mount different things at {target}")));
            }
            continue;
        }
        seen.insert(target, host.to_string());
        vols.extend_from_slice(pair);
    }

    let mut cmd: Vec<String> = ["podman", "run", "--rm", "--security-opt", "label=disable", "-v"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    cmd.push(format!("{}:/repo:ro", st.repo));
    if let Some(p) = a.pod.as_deref().filter(|p| !p.is_empty()) {
        cmd.push("--pod".into());
        cmd.push(p.into());
    }
    for v in &a.volume {
        cmd.push("-v".into());
        cmd.push(v.clone());
    }
    cmd.extend(vols);
    for (k, v) in &st.args {
        cmd.push("-e".into());
        cmd.push(format!("{k}={v}"));
    }
    if a.shell {
        cmd.push("-it".into());
    }
    cmd.push(image.clone());
    cmd.extend(["bash".into(), "-c".into(), prep.join("\n"), "run-step".into(), String::new(), body]);
    cmd.extend(bodies);
    crate::say_err(&format!("run-step: {}:{step_line} in {image}", last_part(&st.cf)));
    proc::call(NAME, &cmd)
}

/// The folder a path is in ("" for a bare name).
fn parent(p: &str) -> String {
    std::path::Path::new(p).parent().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default()
}
