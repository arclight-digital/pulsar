//! changed-steps -- the RUN steps a commit changed since a build that shipped.
//!
//!   pulsar-gate changed-steps --base REV [--repo DIR]
//!
//! Prints one line per RUN step to run for real (run-step) before the
//! commit in DIR (default: this checkout) can merge, against REV, the commit
//! the published image was built from (its org.opencontainers.image.revision):
//!
//!   <Containerfile> <TAB> <line> <TAB> <why>
//!
//! A step is changed when:
//!   - its own text is not one the base had (a new or edited step);
//!   - a file it bind-mounts changed (the NVIDIA patches);
//!   - a build stage it mounts from changed, or what that stage copies in
//!   (the rust stage's pulsar-release, which the key steps run as
//!   /run/repo-key.sh: anything under rust/);
//!   - an ARG it uses changed (GAMESCALE_VERSION);
//!   - a file an earlier COPY puts in the image changed, and the step names
//!   that file, a folder of it four or more levels deep, or the file's name
//!   (a unit the step enables, a script it runs).
//!
//! A step that needs a secret is printed with "secret" in <why>: it can only
//! run where the secret is, so the gate refuses it rather than pass it unrun.
//!
//! Where the original walked a Python set (the ARGs that changed, the paths
//! a build stage installs), whose order changes from run to run, this walks
//! them sorted. (Port of scripts/changed-steps.)

use indexmap::{IndexMap, IndexSet};
use std::collections::{BTreeSet, HashMap, HashSet};

use crate::args::{opt, Parser};
use crate::containerfile::{self as cfile, re};
use crate::{proc, py, Fail, R};

const CONTAINERFILES: [&str; 3] = ["Containerfile", "Containerfile.nvidia", "Containerfile.installer"];
const PB: &str = "build/pulsar-build/";

fn git(repo: &str, args: &[&str]) -> R<String> {
    let mut argv = vec!["git", "-C", repo];
    argv.extend_from_slice(args);
    proc::capture(&argv)
}

/// a src.rstrip("/") + "/" prefix test, as the original writes it
fn under(f: &str, src: &str) -> bool {
    f == src || f.starts_with(&format!("{}/", src.trim_end_matches('/')))
}

fn is_step_source(f: &str) -> bool {
    f.starts_with(&format!("{PB}src/steps/")) && f.ends_with(".rs") && f != format!("{PB}src/steps/mod.rs")
}

/// A step's Rust source, or None where it can't be read.
fn step_source(repo: &str, name: &str) -> Option<String> {
    let p = py::path_join(&py::path_join(&py::path_join(&py::path_join(repo, PB), "src"), "steps"), &format!("{}.rs", name.replace('-', "_")));
    std::fs::read(p).ok().map(|b| py::newlines(&String::from_utf8_lossy(&b)))
}

/// Whether `base` stands in `seen` as a word of its own: not after or
/// before a word character, a dot or a dash.
fn names_file(seen: &str, base: &str) -> bool {
    let edge = |c: Option<char>| !matches!(c, Some(c) if py::is_word(c) || c == '.' || c == '-');
    let mut from = 0;
    while let Some(i) = seen[from..].find(base) {
        let at = from + i;
        let end = at + base.len();
        if edge(seen[..at].chars().next_back()) && edge(seen[end..].chars().next()) {
            return true;
        }
        from = at + seen[at..].chars().next().map_or(1, char::len_utf8);
    }
    false
}

pub fn parser() -> Parser {
    Parser { prog: "changed-steps", specs: vec![opt("--base").required(), opt("--repo")] }
}

pub fn main(argv: &[String]) -> R<i32> {
    proc::catch(libc::SIGINT);
    let a = crate::args::parse_or_exit(&parser(), argv);
    let repo = py::realpath_str(a.get("repo").map(str::to_string).unwrap_or_else(crate::default_repo).as_str());
    let base = a.get("base").unwrap_or_default().to_string();
    for line in run(&repo, &base)? {
        crate::say_out(&line);
    }
    Ok(0)
}

/// The lines changed-steps prints.
pub fn run(repo: &str, base: &str) -> R<Vec<String>> {
    let mut printed = Vec::new();
    let changed: Vec<String> = py::splitlines(&git(repo, &["diff", "--name-only", base, "HEAD"])?)
        .into_iter()
        .filter(|f| !f.is_empty())
        .map(str::to_string)
        .collect();
    // pulsar-build (build/pulsar-build): a RUN that calls `pulsar-build step
    // <name>` reads src/steps/<name>.rs and everything the steps share; its
    // text never changes when the Rust does, so the files decide.
    let pb_steps: HashSet<String> = changed
        .iter()
        .filter(|f| is_step_source(f))
        .map(|f| {
            let b = py::basename(f);
            b[..b.len() - 3].replace('_', "-")
        })
        .collect();
    let pb_shared: Vec<&String> = changed.iter().filter(|f| f.starts_with(PB) && !is_step_source(f)).collect();

    for cf in CONTAINERFILES {
        let path = py::path_join(repo, cf);
        if std::fs::metadata(&path).is_err() {
            continue;
        }
        let now = cfile::instructions(&path)?;
        let old = match proc::capture_any(&["git", "-C", repo, "show", &format!("{base}:{cf}")])? {
            o if o.code == 0 => cfile::instructions_text(&o.stdout),
            _ => Vec::new(),
        };
        let old_texts: HashSet<String> = old.iter().map(|(_, t)| py::norm(t)).collect();
        let text_of: HashMap<usize, &str> = now.iter().map(|(ln, t)| (*ln, t.as_str())).collect();

        let mut changed_args: BTreeSet<String> = BTreeSet::new();
        for (_, t) in &now {
            if let Some(m) = re!(r"^ARG{s}+(\w+)").captures(py::strip(t)) {
                if !old_texts.contains(&py::norm(t)) {
                    changed_args.insert(m[1].to_string());
                }
            }
        }

        // only the image's own stages: the last one and the stages its FROM
        // comes from (FROM ${BASE}, BASE=base). A build-tool stage's RUN
        // (pulsar-build's cargo build) is checked by building that stage,
        // which run-step does for a step that mounts from it.
        let froms: Vec<(usize, &str)> =
            now.iter().filter(|(_, t)| re!(r"(?i)^FROM{s}").is_match(t)).map(|(ln, t)| (*ln, t.as_str())).collect();
        let last_from = froms.last().map_or(0, |f| f.0);
        let mut globals: HashMap<String, String> = HashMap::new();
        for (ln, t) in &now {
            if !froms.is_empty() && *ln >= froms[0].0 {
                break;
            }
            if let Some(m) = re!(r"^ARG{s}+(\w+)=(.*)$").captures(py::strip(t)) {
                globals.insert(m[1].to_string(), py::strip(&m[2]).trim_matches('"').to_string());
            }
        }
        let mut named: HashMap<String, usize> = HashMap::new();
        for (ln, t) in &froms {
            let Some(m) = re!(r"(?i)^FROM{s}+({S}+)(?:{s}+AS{s}+({S}+))?").captures(t) else {
                return Err(Fail::Crash("AttributeError: 'NoneType' object has no attribute 'group'".into()));
            };
            if let Some(n) = m.get(2) {
                named.insert(n.as_str().to_string(), *ln);
            }
        }
        let mut image_from: HashSet<usize> = HashSet::new();
        let mut ln = last_from;
        while ln != 0 {
            image_from.insert(ln);
            let Some(m) = re!(r"(?i)^FROM{s}+({S}+)").captures(text_of[&ln]) else {
                return Err(Fail::Crash("AttributeError: 'NoneType' object has no attribute 'group'".into()));
            };
            let r = substitute(&m[1], &globals);
            ln = match named.get(&r) {
                Some(n) if !image_from.contains(n) => *n,
                _ => 0,
            };
        }

        // ... but a stage whose own instructions changed changes every step
        // that mounts from it
        let mut stage_now: HashMap<usize, Option<String>> = HashMap::new();
        let mut stage_from: HashMap<usize, usize> = HashMap::new();
        let (mut cur, mut cur_from): (Option<String>, usize) = (None, 0);
        for (ln, t) in &now {
            if let Some(m) = re!(r"(?i)^FROM{s}+{S}+(?:{s}+AS{s}+({S}+))?").captures(t) {
                cur = m.get(1).map(|g| g.as_str().to_string());
                cur_from = *ln;
            }
            stage_now.insert(*ln, cur.clone());
            stage_from.insert(*ln, cur_from);
        }
        let changed_stages: HashSet<String> = now
            .iter()
            .filter(|(ln, t)| !image_from.contains(&stage_from[ln]) && !old_texts.contains(&py::norm(t)))
            .filter_map(|(ln, _)| stage_now[ln].clone())
            .filter(|s| !s.is_empty())
            .collect();

        // A build stage's output (pulsar's Rust programs, built under /out):
        // changed when the stage's own instructions or the files it copies in
        // changed. What it installs: the /out paths its RUNs name.
        let mut stage_inputs_changed: HashSet<String> = HashSet::new();
        let mut stage_outputs: HashMap<String, BTreeSet<String>> = HashMap::new();
        let mut stage_copies_pb: HashSet<String> = HashSet::new();
        for (ln, t) in &now {
            let Some(st) = stage_now.get(ln).cloned().flatten().filter(|s| !s.is_empty()) else { continue };
            if image_from.contains(&stage_from[ln]) {
                continue;
            }
            if t.starts_with("COPY") {
                let (fl, rest) = cfile::split_flags(py::from_char(t, 4))?;
                if !fl.iter().any(|f| f.starts_with("--from")) {
                    let parts = py::split_ws(&rest);
                    let srcs = &parts[..parts.len().saturating_sub(1)];
                    for src in srcs {
                        if src.starts_with(PB) || PB.starts_with(&format!("{}/", src.trim_end_matches('/'))) {
                            stage_copies_pb.insert(st.clone());
                        }
                        if changed.iter().any(|f| under(f, src)) {
                            stage_inputs_changed.insert(st.clone());
                        }
                    }
                }
            } else if py::lstrip(t).starts_with("RUN") {
                let outs = stage_outputs.entry(st.clone()).or_default();
                for m in re!(r"/out(/[A-Za-z0-9_./@+-]+)").captures_iter(t) {
                    outs.insert(m[1].to_string());
                }
            }
        }
        for st in &changed_stages {
            stage_inputs_changed.insert(st.clone());
        }

        // path in the image -> repo file, for changed files only. A COPY in
        // a build stage (one that runs anything: the rust and pulsar-build
        // stages) puts sources where that stage compiles them, never in the
        // image; what reaches the image from it is its /out (above). Only
        // the image's own stages and a FROM-scratch one like userland count.
        let build_stages: HashSet<usize> = now
            .iter()
            .filter(|(ln, t)| py::lstrip(t).starts_with("RUN") && !image_from.contains(&stage_from[ln]))
            .map(|(ln, _)| stage_from[ln])
            .collect();
        let mut installed: IndexMap<(usize, String), String> = IndexMap::new();
        for (ln, t) in &now {
            if t.starts_with("COPY") && !t.contains("--from") && build_stages.contains(&stage_from[ln]) {
                continue;
            }
            if t.starts_with("COPY") {
                let (flags, rest) = cfile::split_flags(py::from_char(t, 4))?;
                let frm = flags.iter().find(|f| f.starts_with("--from=")).map(|f| f.split_once('=').unwrap().1.to_string());
                let parts = py::split_ws(&rest);
                if let Some(frm) = frm {
                    let n = parts.len();
                    if stage_inputs_changed.contains(&frm) && n >= 1 && parts[..n - 1] == ["/out/"] && parts[n - 1] == "/" {
                        for p in stage_outputs.get(&frm).into_iter().flatten() {
                            installed.insert((*ln, p.clone()), format!("the {frm} stage's sources"));
                        }
                    }
                    continue;
                }
                let Some((dst, srcs)) = parts.split_last() else {
                    return Err(Fail::Crash("IndexError: list index out of range".into()));
                };
                for src in srcs {
                    for f in &changed {
                        if src.ends_with('/') && f.starts_with(src) {
                            installed.insert((*ln, py::path_join(dst, &f[src.len()..])), f.clone());
                        } else if f == src {
                            let p = if dst.ends_with('/') { py::path_join(dst, py::basename(f)) } else { dst.to_string() };
                            installed.insert((*ln, p), f.clone());
                        }
                    }
                }
            }
            if !py::lstrip(t).starts_with("RUN") || !stage_from.get(ln).is_some_and(|f| image_from.contains(f)) {
                continue;
            }
            let mut why: Vec<String> = Vec::new();
            if !old_texts.contains(&py::norm(t)) {
                why.push("its text changed".into());
            }
            let (flags, body) = cfile::split_flags(py::from_char(t, 3))?;
            let mut secret = false;
            for fl in &flags {
                if !fl.starts_with("--mount=") {
                    continue;
                }
                let opts = cfile::mount_opts(fl);
                if opts.get("type").map(String::as_str) == Some("secret") {
                    secret = true;
                }
                let frm = opts.get("from");
                match frm {
                    Some(frm) if changed_stages.contains(frm) => {
                        why.push(format!("it mounts from stage {frm}, which changed"))
                    }
                    // what a stage built from changed sources (a build-time
                    // tool from rust/); pulsar-build itself, which every step
                    // mounts, changes a step by that step's own source above
                    Some(frm) if !frm.is_empty() && stage_inputs_changed.contains(frm) && !stage_copies_pb.contains(frm) => {
                        why.push(format!("it mounts from stage {frm}, whose sources changed"))
                    }
                    _ => {}
                }
                let src = opts.get("source").map(String::as_str).unwrap_or("");
                // a stage's file (from=), not one of the repo's
                if !src.is_empty() && frm.is_none() && changed.iter().any(|f| under(f, src)) {
                    why.push(format!("it mounts {src}, which changed"));
                }
            }
            let step_names: Vec<String> =
                re!(r"pulsar-build step ([a-z0-9-]+)").captures_iter(&body).map(|m| m[1].to_string()).collect();
            for name in &step_names {
                // the ARGs it reads: arg("NAME") in its source
                let used: BTreeSet<String> = step_source(repo, name)
                    .map(|s| re!(r#"\barg\("(\w+)"\)"#).captures_iter(&s).map(|m| m[1].to_string()).collect())
                    .unwrap_or_default();
                for v in used.intersection(&changed_args) {
                    why.push(format!("it runs pulsar-build step {name}, which reads ARG {v}, which changed"));
                }
                if pb_steps.contains(name) {
                    why.push(format!("it runs pulsar-build step {name}, whose source changed"));
                }
                if let Some(first) = pb_shared.first() {
                    why.push(format!("it runs pulsar-build step {name}, and {first} changed"));
                }
            }
            for v in &changed_args {
                let r = crate::containerfile::pattern(&format!(r"\$\{{?{}\b", regex::escape(v)));
                if r.is_match(&body) {
                    why.push(format!("it uses ARG {v}, which changed"));
                }
            }
            // what a pulsar-build step reads is in its source, not the RUN text
            let mut seen = body.clone();
            for name in &step_names {
                if let Some(s) = step_source(repo, name) {
                    seen.push('\n');
                    seen.push_str(&s);
                }
            }
            for ((cl, p), f) in &installed {
                if cl > ln {
                    continue;
                }
                let parts: Vec<&str> = p.trim_matches('/').split('/').collect();
                let mut names = vec![p.clone()];
                let mut k = parts.len() as i64 - 1;
                while k > 3 {
                    names.push(format!("/{}", parts[..k as usize].join("/")));
                    k -= 1;
                }
                let base = py::basename(p);
                if names.iter().any(|n| seen.contains(n.as_str())) || (base.chars().count() >= 6 && names_file(&seen, base)) {
                    why.push(format!("it reads {p} ({f} changed)"));
                }
            }
            if !why.is_empty() {
                if secret {
                    why.insert(0, "secret".into());
                }
                let unique: IndexSet<String> = why.into_iter().collect();
                printed.push(format!("{cf}\t{ln}\t{}", unique.into_iter().collect::<Vec<_>>().join("; ")));
            }
        }
    }
    Ok(printed)
}

/// re.sub(r"\$\{?(\w+)\}?", globals.get(name, as written), ref)
pub fn substitute(r: &str, globals: &HashMap<String, String>) -> String {
    re!(r"\$\{?(\w+)\}?")
        .replace_all(r, |m: &regex::Captures| globals.get(&m[1]).cloned().unwrap_or_else(|| m[0].to_string()))
        .into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_named_on_its_own() {
        assert!(names_file("systemctl enable pulsar-thing.service", "pulsar-thing.service"));
        assert!(!names_file("systemctl enable xpulsar-thing.service", "pulsar-thing.service"));
        assert!(!names_file("a pulsar-thing.service.d", "pulsar-thing.service"));
        assert!(names_file("x.a-b one.toml one.toml", "one.toml"));
        assert!(!names_file("one.tomlx", "one.toml"));
    }

    #[test]
    fn substitute_as_re_sub() {
        let g: HashMap<String, String> = [("BASE".to_string(), "base".to_string())].into();
        assert_eq!(substitute("${BASE}", &g), "base");
        assert_eq!(substitute("$BASE", &g), "base");
        assert_eq!(substitute("x:${OTHER}", &g), "x:${OTHER}");
    }
}
