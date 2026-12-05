//! The CLI and the two services that read a manifest start no jq and no
//! text tool by name: JSON is read with serde_json, and awk, sed, grep and
//! the small tools are rust/pulsar-filters, run by the program itself
//! (crate::filters::program, run::Stage::new). A
//! `Command::new("awk")` in their sources starts the command instead, on a
//! PATH that may not have it, so this reads the sources for one.
//! Not covered, on purpose: a tool named inside a shell snippet handed to
//! sh, sudo, ssh, systemd-run or tmux, which another program runs.

use std::path::Path;

const TOOLS: &[&str] = &["jq", "awk", "grep", "sed", "tr", "cut", "sort", "uniq", "head", "tail", "wc", "tac", "paste", "od"];

fn sources(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            sources(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

#[test]
fn no_source_starts_jq_or_a_text_tool_by_name() {
    let rust = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut files = Vec::new();
    for c in ["pulsar-cli", "pulsar-core", "steam-grants", "gl-nvidia"] {
        sources(&rust.join(c).join("src"), &mut files);
    }
    assert!(files.len() > 20, "found only {} sources under {}", files.len(), rust.display());
    let mut found = Vec::new();
    for f in &files {
        let text = std::fs::read_to_string(f).unwrap();
        for (n, line) in text.lines().enumerate() {
            if line.trim_start().starts_with("//") {
                continue;
            }
            for t in TOOLS {
                if line.contains(&format!("Command::new(\"{t}\")")) {
                    found.push(format!("{}:{}: {}", f.strip_prefix(rust).unwrap().display(), n + 1, line.trim()));
                }
            }
        }
    }
    assert!(found.is_empty(), "these start the command; read JSON with crate::jv, and use crate::filters::program for a text tool:\n{}", found.join("\n"));
}
