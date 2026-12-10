//! Rules from DESIGN.md (pulsar-site's; see ./DESIGN.md) that a grep can
//! hold, over every UI Pulsar ships: the apps in scripts/ and rust/ (their
//! stylesheets are in their sources) and the stylesheets and theme templates
//! in system_files*/.
//!
//! The bug: 594c9d98 (2026-11-26) marked the Agents app's "Your turn" row with
//! a 3 px accent bar down its left edge (box-shadow: inset 3px 0 0
//! @accent_color), though DESIGN.md already said: "Don't mark state with a
//! coloured left border, an active-edge bar or a side stripe on an alert." A
//! state is shown with a fill, a text color or a ring. A 1 px neutral line
//! where two panels meet is a divider, not a state, and stays allowed.
//! (Port of tests/design-rules.bats.)

#[path = "common/slice7.rs"]
mod slice7;
use slice7::*;

/// The lines that match a pattern under scripts, rust/*/src and system_files*: each as
/// path:line:text, binary files skipped
fn ui_lines_matching(re: &str) -> Vec<String> {
    let re = regex::Regex::new(re).expect("fixed");
    let root = repo();
    let mut stack = vec![root.join("scripts")];
    for d in std::fs::read_dir(root.join("rust")).expect("rust/").flatten() {
        let src = d.path().join("src");
        if src.is_dir() {
            stack.push(src);
        }
    }
    for d in std::fs::read_dir(&root).expect("the checkout").flatten() {
        if d.file_name().to_string_lossy().starts_with("system_files") {
            stack.push(d.path());
        }
    }
    for extra in ["ios/Sources", "mobile/lib"] {
        let p = root.join(extra);
        if p.is_dir() {
            stack.push(p);
        }
    }
    let mut hits = Vec::new();
    while let Some(p) = stack.pop() {
        let Ok(md) = std::fs::metadata(&p) else { continue };
        if md.is_dir() {
            for d in std::fs::read_dir(&p).into_iter().flatten().flatten() {
                stack.push(d.path());
            }
            continue;
        }
        if !md.is_file() {
            continue;
        }
        let Ok(bytes) = std::fs::read(&p) else { continue };
        // a file with a NUL in it is not text
        if bytes.contains(&0) {
            continue;
        }
        let text = String::from_utf8_lossy(&bytes);
        for (n, l) in text.lines().enumerate() {
            if re.is_match(l) {
                hits.push(format!("{}:{}:{l}", p.display(), n + 1));
            }
        }
    }
    hits
}

#[test]
fn no_ui_draws_a_bar_on_a_side_edge_an_inset_side_shadow_or_a_left_border_in_the_accent_color_or_2_px_and_wider() {
    let hits = ui_lines_matching(r"(inset -?[1-9][0-9.]*px 0 |border-(left|inline-start))[^;}]*accent");
    assert!(hits.is_empty(), "accent edge bars: {}", hits.join("\n"));
    let hits = ui_lines_matching(
        r"inset -?([2-9]|[1-9][0-9])(\.[0-9]+)?px 0 |border-(left|inline-start)(-width)?: *([2-9]|[1-9][0-9])(\.[0-9]+)?px",
    );
    assert!(hits.is_empty(), "edge bars 2 px and wider: {}", hits.join("\n"));
}
