//! Mechanical checks for `.claude/rules/prose.md` and `PRODUCT.md` positioning
//! over this repo's human-facing docs, shipped OS text, CLI help files, and
//! metadata.
//!
//! Passing these checks means the mechanical tells are absent; it does not
//! replace reading the copy as a user (see `.claude/rules/prose.md` section 5).

#[path = "common/slice7.rs"]
mod slice7;
use slice7::*;

use std::path::{Path, PathBuf};

/// Markdown docs and user-facing text files checked for prose rules.
fn prose_files() -> Vec<PathBuf> {
    let root = repo();
    let mut files = Vec::new();

    for rel in [
        "AGENTS.md",
        "DESIGN.md",
        "PRODUCT.md",
        "README.md",
        "assets/brand/README.md",
        "rust/PORTING.md",
        "ios/README.md",
        "mobile/README.md",
        "tests/installer-vm/README.md",
        "tests/theme-gate/README.md",
        "system_files/usr/share/pulsar/AGENTS.md",
        "system_files/usr/share/pulsar/distrobox.ini",
        "system_files/usr/share/pulsar/templates/example.container",
        "system_files/usr/share/pulsar/flatpaks.list",
        "system_files/etc/flatpak/remotes.d/fedora.flatpakrepo",
    ] {
        let p = root.join(rel);
        if p.is_file() {
            files.push(p);
        }
    }

    // docs/*.md
    if let Ok(rd) = std::fs::read_dir(root.join("docs")) {
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().and_then(|s| s.to_str()) == Some("md") {
                files.push(p);
            }
        }
    }

    // Shipped skills: system_files/usr/share/pulsar/skills/*/SKILL.md
    if let Ok(rd) = std::fs::read_dir(root.join("system_files/usr/share/pulsar/skills")) {
        for e in rd.flatten() {
            let p = e.path().join("SKILL.md");
            if p.is_file() {
                files.push(p);
            }
        }
    }

    // Embedded CLI help text files under rust/*/src/
    if let Ok(rd) = std::fs::read_dir(root.join("rust")) {
        for crate_dir in rd.flatten() {
            let src = crate_dir.path().join("src");
            if !src.is_dir() {
                continue;
            }
            for e in walkdir::WalkDir::new(&src).into_iter().flatten() {
                let p = e.path();
                if p.is_file() && p.extension().and_then(|s| s.to_str()) == Some("txt") {
                    files.push(p.to_path_buf());
                }
            }
        }
    }

    // Desktop entries and GNOME Shell extension metadata across system_files*
    if let Ok(rd) = std::fs::read_dir(&root) {
        for e in rd.flatten() {
            if !e.file_name().to_string_lossy().starts_with("system_files") {
                continue;
            }
            for entry in walkdir::WalkDir::new(e.path()).into_iter().flatten() {
                let p = entry.path();
                if !p.is_file() {
                    continue;
                }
                let name = p.file_name().and_then(|s| s.to_str()).unwrap_or("");
                if name.ends_with(".desktop") || name == "metadata.json" {
                    files.push(p.to_path_buf());
                }
            }
        }
    }

    files.sort();
    files.dedup();
    files
}

fn rel(p: &Path) -> String {
    p.strip_prefix(repo())
        .unwrap_or(p)
        .display()
        .to_string()
}

/// Yields (1-based line number, line text) outside fenced Markdown code blocks.
fn prose_lines(text: &str) -> Vec<(usize, &str)> {
    let mut out = Vec::new();
    let mut in_fence = false;
    for (idx, line) in text.lines().enumerate() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if !in_fence {
            out.push((idx + 1, line));
        }
    }
    out
}

#[test]
fn root_agents_md_wires_all_repo_rules() {
    let agents = read("AGENTS.md");
    for required in [
        ".claude/rules/prose.md",
        ".claude/rules/upstream-first.md",
        "DESIGN.md",
        "PRODUCT.md",
    ] {
        assert!(
            agents.contains(required),
            "root AGENTS.md must reference {required} so all agents discover it"
        );
    }
}

#[test]
fn no_em_dashes_or_ascii_double_hyphen_prose_dashes() {
    let mut hits = Vec::new();
    // Matches ` -- ` used as a prose dash, ignoring CLI `--` argument
    // separators preceded by a command flag or inside backticks (`pulsar job run -- <cmd>`).
    let ascii_dash = regex::Regex::new(r"[A-Za-z0-9\)\]\.,]\s--\s+[A-Za-z0-9\(]").expect("fixed");

    for p in prose_files() {
        let r = rel(&p);
        let text = std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{r}: {e}"));
        for (n, line) in prose_lines(&text) {
            if line.contains('\u{2014}') {
                hits.push(format!("{r}:{n}: em dash: {line}"));
            }
            // Strip inline backtick code spans before testing for ASCII ` -- ` prose dashes
            // so documented commands like `pulsar job run -- <cmd>` never false-positive.
            let stripped = strip_backticks(line);
            if !stripped.contains("-- <")
                && !stripped.contains(" -- ")
            {
                continue;
            }
            if ascii_dash.is_match(&stripped)
                && !stripped.trim_start().starts_with("pulsar ")
                && !stripped.contains("exec ")
                && !stripped.contains("run ")
                && !stripped.contains("job ")
            {
                hits.push(format!("{r}:{n}: ASCII -- prose dash: {line}"));
            }
        }
    }
    assert!(hits.is_empty(), "dash violations:\n{}", hits.join("\n"));
}

fn strip_backticks(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut inside = false;
    for ch in line.chars() {
        if ch == '`' {
            inside = !inside;
        } else if !inside {
            out.push(ch);
        }
    }
    out
}

#[test]
fn no_retired_brand_chrome_or_product_slop_words() {
    let retired = regex::Regex::new(r"(?i)stylish.{0,4}atomic.{0,4}(modern|agentic)").expect("fixed");
    let slop = regex::Regex::new(
        r"(?i)\b(seamless(?:ly)?|delve|tapestry|game[- ]changer|cutting[- ]edge|effortless(?:ly)?|holistic|synergy|vibrant|tactile|groundbreaking|state[- ]of[- ]the[- ]art)\b",
    )
    .expect("fixed");

    let mut hits = Vec::new();
    for p in prose_files() {
        let r = rel(&p);
        let text = std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{r}: {e}"));
        for (n, line) in prose_lines(&text) {
            // PRODUCT.md documents the history of retired slogans.
            if r != "PRODUCT.md" && retired.is_match(line) {
                hits.push(format!("{r}:{n}: retired brand triad: {line}"));
            }
            if slop.is_match(line) {
                hits.push(format!("{r}:{n}: banned product-slop word: {line}"));
            }
        }
    }

    // Also guard the OCI image description in rust/pulsar-release/src/build.rs.
    let build_rs = read("rust/pulsar-release/src/build.rs");
    for (i, line) in build_rs.lines().enumerate() {
        if retired.is_match(line) {
            hits.push(format!(
                "rust/pulsar-release/src/build.rs:{}: retired brand triad: {line}",
                i + 1
            ));
        }
    }

    assert!(hits.is_empty(), "slop/brand violations:\n{}", hits.join("\n"));
}

#[test]
fn no_raw_markdown_or_shell_comment_prefixes_in_plain_ui_and_cli_help() {
    let mut hits = Vec::new();

    // GNOME Shell extension metadata.json descriptions render as plain text.
    for p in prose_files() {
        if p.file_name().and_then(|s| s.to_str()) == Some("metadata.json") {
            let r = rel(&p);
            let text = std::fs::read_to_string(&p).unwrap();
            for (i, line) in text.lines().enumerate() {
                if line.contains("\"description\"") && line.contains('`') {
                    hits.push(format!("{r}:{}: raw backtick in plain-text description: {line}", i + 1));
                }
            }
        }
        // Embedded CLI help files under rust/*/src/ must not start with shell `# ` comments.
        let r = rel(&p);
        if r.starts_with("rust/") && r.ends_with(".txt") {
            let text = std::fs::read_to_string(&p).unwrap();
            if let Some(first) = text.lines().next() {
                if first.starts_with("# ") {
                    hits.push(format!("{r}:1: raw shell comment prefix in --help text: {first}"));
                }
            }
        }
    }

    assert!(hits.is_empty(), "plain-text UI/CLI help violations:\n{}", hits.join("\n"));
}
