//! containerfile -- a Containerfile read the way the build reads it.
//!
//! Shared by run-step, changed-steps, assemble and signer-check.
//! (Port of scripts/containerfile.py.)

use indexmap::IndexMap;
use regex::Regex;


use crate::{py, Fail, R};

/// Python's \s for a str pattern: Unicode whitespace and \x1c-\x1f.
pub const S: &str = r"[\s\x1c-\x1f]";
/// Python's \S
pub const NS: &str = r"[^\s\x1c-\x1f]";

/// A pattern with \s and \S as Python has them (written here as {s} and
/// {S}), compiled once per call site.
pub fn pattern(p: &str) -> Regex {
    Regex::new(&p.replace("{s}", S).replace("{S}", NS)).expect("a fixed pattern")
}

macro_rules! re {
    ($p:expr) => {{
        static R: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
        R.get_or_init(|| $crate::containerfile::pattern($p))
    }};
}
pub(crate) use re;

/// A file's text as open() reads it: \r\n and \r as \n.
pub fn read_text(path: &str) -> R<String> {
    match std::fs::read(path) {
        Ok(b) => Ok(py::newlines(&String::from_utf8_lossy(&b))),
        Err(e) => Err(Fail::Crash(py::os_line(&e, Some(std::path::Path::new(path))))),
    }
}

/// (first line number, text) per instruction, continuations joined.
pub fn instructions(path: &str) -> R<Vec<(usize, String)>> {
    Ok(instructions_text(&read_text(path)?))
}

/// instructions() of text already read.
pub fn instructions_text(text: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    let mut cur: Vec<&str> = Vec::new();
    let mut start = 0;
    // iterating a file: each line up to and with its \n
    let mut lines: Vec<&str> = text.split('\n').collect();
    if text.ends_with('\n') || text.is_empty() {
        lines.pop();
    }
    for (i, line) in lines.into_iter().enumerate() {
        let n = i + 1;
        let lead = py::lstrip(line);
        if cur.is_empty() && (py::strip(line).is_empty() || lead.starts_with('#')) {
            continue;
        }
        if !cur.is_empty() && lead.starts_with('#') {
            continue; // a comment inside a continued instruction
        }
        if cur.is_empty() {
            start = n;
        }
        if let Some(body) = line.strip_suffix('\\') {
            cur.push(body);
            continue;
        }
        cur.push(line);
        // the build removes the backslash and the newline and joins the
        // lines as they are (a newline there would split a command)
        out.push((start, cur.concat()));
        cur.clear();
    }
    out
}

/// {name: (first line, last line)} for every `FROM ... AS name` stage, in
/// the order the file names them.
///
/// A named stage is built on its own (podman build --target name) and only
/// its output reaches the image, through COPY --from or a RUN's
/// --mount=...,from=name. The last line is the one before the next FROM,
/// or the file's last line.
pub fn named_stages(path: &str) -> R<IndexMap<String, (usize, usize)>> {
    Ok(named_stages_text(&read_text(path)?))
}

pub fn named_stages_text(text: &str) -> IndexMap<String, (usize, usize)> {
    let lines: Vec<&str> = text.split('\n').collect();
    let froms: Vec<usize> =
        lines.iter().enumerate().filter(|(_, l)| re!(r"^FROM{s}").is_match(l)).map(|(i, _)| i + 1).collect();
    let mut out = IndexMap::new();
    for (k, &n) in froms.iter().enumerate() {
        if let Some(m) = re!(r"(?i)^FROM{s}+{S}+{s}+AS{s}+({S}+){s}*$").captures(lines[n - 1]) {
            let last = if k + 1 < froms.len() { froms[k + 1] - 1 } else { lines.len() };
            out.insert(m[1].to_string(), (n, last));
        }
    }
    out
}

/// whether a step at line is built into the image: in the final stage
/// (no name) or in the base stage it is built FROM (${BASE}, BASE=base);
/// a build tool's named stage (flatpak-fix, pulsar-build) is not
pub fn in_image_chain(stages: &IndexMap<String, (usize, usize)>, line: usize) -> bool {
    matches!(stage_at(stages, line), None | Some("base"))
}

/// the named stage line is in, or None (the final image's stage)
pub fn stage_at(stages: &IndexMap<String, (usize, usize)>, line: usize) -> Option<&str> {
    stages.iter().find(|(_, (a, b))| *a <= line && line <= *b).map(|(n, _)| n.as_str())
}

/// --flags at the front of an instruction, and what follows them. A lone
/// `--` with nothing after it is the AttributeError the original raises.
pub fn split_flags(rest: &str) -> R<(Vec<String>, String)> {
    let mut flags = Vec::new();
    let mut s = py::lstrip(rest);
    while s.starts_with("--") {
        let Some(m) = re!(r"^(--{S}+){s}*").captures(s) else {
            return Err(Fail::Crash("AttributeError: 'NoneType' object has no attribute 'group'".into()));
        };
        flags.push(m[1].to_string());
        s = &s[m.get(0).map_or(0, |g| g.end())..];
    }
    Ok((flags, s.to_string()))
}

/// The options of a --mount=a=b,c=d flag, as dict(o.partition("=")[::2]).
pub fn mount_opts(flag: &str) -> IndexMap<String, String> {
    let mut opts = IndexMap::new();
    for o in flag["--mount=".len()..].split(',') {
        let (k, v) = o.split_once('=').unwrap_or((o, ""));
        opts.insert(k.to_string(), v.to_string());
    }
    opts
}

/// `pulsar-gate containerfile WHAT FILE [LINE...]`: the parser's answers,
/// for tests/gate-steps.bats (which imported scripts/containerfile.py
/// before this replaced it).
///
///   instructions FILE          "<first line>\t<text>" per instruction
///   named-stages FILE          "<name> <first line> <last line>" per stage
///   stage-at FILE LINE...      the named stage each line is in, or "-"
///   in-image-chain FILE LINE...  "true" or "false" per line
pub fn main(argv: &[String]) -> R<i32> {
    let usage = || Fail::Msg("usage: pulsar-gate containerfile {instructions,named-stages,stage-at,in-image-chain} FILE [LINE...]".into());
    let (what, file) = match argv {
        [w, f, ..] => (w.as_str(), f.as_str()),
        _ => return Err(usage()),
    };
    let mut lines = Vec::new();
    for l in &argv[2..] {
        lines.push(l.parse::<usize>().map_err(|_| Fail::Msg(format!("pulsar-gate containerfile: not a line number: {l}")))?);
    }
    let mut out = String::new();
    match what {
        "instructions" => {
            for (n, t) in instructions(file)? {
                out.push_str(&format!("{n}\t{t}\n"));
            }
        }
        "named-stages" => {
            for (name, (a, b)) in named_stages(file)? {
                out.push_str(&format!("{name} {a} {b}\n"));
            }
        }
        "stage-at" => {
            let st = named_stages(file)?;
            for l in lines {
                out.push_str(stage_at(&st, l).unwrap_or("-"));
                out.push('\n');
            }
        }
        "in-image-chain" => {
            let st = named_stages(file)?;
            for l in lines {
                out.push_str(if in_image_chain(&st, l) { "true\n" } else { "false\n" });
            }
        }
        _ => return Err(usage()),
    }
    crate::say_out(out.trim_end_matches('\n'));
    Ok(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// gate-steps.bats "run-step reads a continued instruction the way the
    /// build does: joined, comments dropped"
    #[test]
    fn instructions() {
        let t = "FROM x\nRUN printf '%s\\n' \\\n    # a comment inside\n    one two | wc -l\n";
        let ins = instructions_text(t);
        assert_eq!(ins[1].1, "RUN printf '%s\\n'     one two | wc -l");
        assert_eq!(ins[1].0, 2);
        assert_eq!(instructions_text("\n# c\n  \nRUN a\r\n".replace("\r\n", "\n").as_str()), [(4, "RUN a".to_string())]);
        // an instruction still open at the end of the file is dropped
        assert_eq!(instructions_text("RUN a \\\n"), []);
    }

    fn stage_file() -> &'static str {
        "ARG FEDORA_VERSION=45\nFROM scratch AS userland\nCOPY scripts/key.sh /usr/bin/key\nFROM quay.io/example/base:${FEDORA_VERSION} AS fix\nRUN mkdir /out && echo built > /out/thing\nFROM quay.io/example/base:${FEDORA_VERSION}\nRUN --mount=type=bind,from=fix,source=/out,target=/run/fix \\\n    cat /run/fix/thing\n"
    }

    /// gate-steps.bats "containerfile: named stages and the lines they hold"
    #[test]
    fn named_stages() {
        let st = named_stages_text(stage_file());
        let mut items: Vec<(String, (usize, usize))> = st.iter().map(|(k, v)| (k.clone(), *v)).collect();
        items.sort();
        assert_eq!(items, [("fix".to_string(), (4, 5)), ("userland".to_string(), (2, 3))]);
        assert_eq!(stage_at(&st, 5), Some("fix"));
        assert_eq!(stage_at(&st, 7), None);
        // the last stage runs to the file's last line: the empty one after
        // the final newline counts
        let st = named_stages_text("FROM a AS one\nRUN x\n");
        assert_eq!(st["one"], (1, 3));
        // AS in any case, FROM only as written
        assert!(named_stages_text("FROM a as low\n").contains_key("low"));
        assert!(named_stages_text("from a AS low\n").is_empty());
    }

    /// gate-steps.bats "containerfile: the base stage's steps are the
    /// image's (assemble runs them first); a build tool stage's are not"
    #[test]
    fn in_image_chain() {
        let t = "ARG BASE=base\nFROM quay.io/example/tool:1 AS flatpak-fix\nRUN echo tool\nFROM quay.io/example/base:45 AS base\nRUN echo base step\nFROM ${BASE}\nRUN echo lower step\n";
        let st = named_stages_text(t);
        let got: Vec<bool> = [3, 5, 7].iter().map(|&ln| super::in_image_chain(&st, ln)).collect();
        assert_eq!(got, [false, true, true]);
    }

    #[test]
    fn split_flags() {
        let (f, rest) = super::split_flags(" --mount=type=bind,source=a,target=/b  --network=none  echo hi").unwrap();
        assert_eq!(f, ["--mount=type=bind,source=a,target=/b", "--network=none"]);
        assert_eq!(rest, "echo hi");
        assert!(super::split_flags(" -- x").is_err());
        let o = mount_opts("--mount=type=secret,id=token,target=/run/secrets/token,x");
        assert_eq!(o["type"], "secret");
        assert_eq!(o["x"], "");
    }
}
