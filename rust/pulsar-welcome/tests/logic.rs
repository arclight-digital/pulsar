//! tests/welcome.bats's cases that imported the welcome as a Python module
//! (agent_rows, added_status), as tests of the same functions, and
//! resolve_scheme, which the recolor after a pick reads gtk.css through.

use pulsar_welcome::logic::{added_status, agent_rows, home_from, resolve_scheme, shortcut_bound_in};
use std::ffi::OsString;

#[test]
fn the_agents_page_lists_agents_alphabetically_split_into_name_and_maker() {
    let rows = agent_rows(
        r#"[{"name": "codex", "command": "codex", "state": "available", "description": "Codex CLI (OpenAI)"},
            {"name": "aider", "command": "aider", "state": "installed", "description": "aider (open source, any provider)"}]"#,
    );
    let names: Vec<&str> = rows.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(names, ["aider", "codex"]);
    assert_eq!(format!("{}|{}", rows[1].title, rows[1].vendor), "Codex CLI|OpenAI");
    assert_eq!(format!("{}|{}", rows[0].title, rows[0].vendor), "aider|open source, any provider");
    assert_eq!(rows[0].state, "installed");
    assert_eq!(rows[1].command, "codex");
    assert!(agent_rows("not json").is_empty());
    // not a list: no rows
    assert!(agent_rows(r#"{"name": "x"}"#).is_empty());
}

#[test]
fn a_description_without_a_maker_is_the_title_and_no_description_is_the_name() {
    let rows = agent_rows(
        r#"[{"name": "b", "description": "Plain"}, {"name": "a", "description": ""}, {"description": "x (y)\n"}, {}]"#,
    );
    let got: Vec<(String, String, String)> =
        rows.iter().map(|r| (r.name.clone(), r.title.clone(), r.vendor.clone())).collect();
    // sorted by name: "" sorts first (twice, in list order), then a, b
    assert_eq!(
        got,
        [
            ("".into(), "x".into(), "y".into()),
            ("".into(), "?".into(), "".into()),
            ("a".into(), "a".into(), "".into()),
            ("b".into(), "Plain".into(), "".into()),
        ]
    );
}

fn with_home<T>(home: &str, f: impl FnOnce() -> T) -> T {
    // tests in this file that read HOME run one at a time
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _g = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let old = std::env::var_os("HOME");
    unsafe { std::env::set_var("HOME", home) };
    let r = f();
    match old {
        Some(o) => unsafe { std::env::set_var("HOME", o) },
        None => unsafe { std::env::remove_var("HOME") },
    }
    r
}

#[test]
fn after_install_the_agents_page_says_when_the_agent_didnt_get_the_guide_and_the_line_that_gives_it() {
    let guide = "/usr/share/pulsar/AGENTS.md";
    let listed = format!(
        r#"[{{"name": "claude", "command": "claude", "state": "installed", "description": "Claude Code (Anthropic)",
              "guide": {{"state": "linked", "file": "/h/.claude/rules/pulsar.md", "line": ""}}}},
            {{"name": "codex", "command": "codex", "state": "installed", "description": "Codex CLI (OpenAI)",
              "guide": {{"state": "add-line", "file": "/h/.codex/AGENTS.md",
                         "line": "Read {guide} before changing anything outside the project."}}}}]"#
    );
    let lines: Vec<String> = with_home("/h", || agent_rows(&listed).iter().map(|r| added_status(r).unwrap().replace('\n', "|")).collect());
    assert_eq!(lines[0], "Claude Code is ready. Sign in once, then run <tt>claude</tt> from any terminal.");
    assert_eq!(
        lines[1],
        format!("Codex CLI is ready. Sign in once, then run <tt>codex</tt> from any terminal.|It doesn't have Pulsar's guide for agents. Add this line to <tt>~/.codex/AGENTS.md</tt> to give it the guide:|<tt>Read {guide} before changing anything outside the project.</tt>")
    );
}

#[test]
fn added_status_names_the_fix_for_an_unlinked_or_missing_guide_and_escapes_markup() {
    let listed = r#"[{"name": "a&b", "command": "run <x>", "description": "A & B (Maker)", "guide": {"state": "unlinked"}},
                     {"name": "m", "command": "m", "description": "M", "guide": {"state": "missing"}},
                     {"name": "o", "command": "o", "description": "O", "guide": {"state": "add-line", "file": "/elsewhere/f", "line": ""}}]"#;
    let got: Vec<String> = with_home("/h", || agent_rows(listed).iter().map(|r| added_status(r).unwrap()).collect());
    assert_eq!(
        got[0],
        "A &amp; B is ready. Sign in once, then run <tt>run &lt;x&gt;</tt> from any terminal.\nIt doesn't have Pulsar's guide for agents. Run <tt>pulsar agent add a&amp;b</tt> again to link it."
    );
    assert_eq!(
        got[1],
        "M is ready. Sign in once, then run <tt>m</tt> from any terminal.\nThis image has no guide for agents yet. After the next update, run <tt>pulsar agent add m</tt> again to link it."
    );
    // add-line with no line to give: only the ready line
    assert_eq!(got[2], "O is ready. Sign in once, then run <tt>o</tt> from any terminal.");
    // a file outside home keeps its path; a home that is a prefix of another folder is not home
    let other = r#"[{"name": "c", "command": "c", "description": "C", "guide": {"state": "add-line", "file": "/hx/f", "line": "L"}}]"#;
    let s = with_home("/h", || added_status(&agent_rows(other)[0]).unwrap());
    assert!(s.ends_with("Add this line to <tt>/hx/f</tt> to give it the guide:\n<tt>L</tt>"), "{s}");
}

#[test]
fn home_is_path_home_trailing_slashes_gone_and_the_path_normalised() {
    // Path.home() in the image's Python 3.15.2, for each HOME
    let want = [
        ("", "/"),
        ("/", "/"),
        ("//", "/"),
        ("///", "/"),
        ("/fx/home", "/fx/home"),
        ("/fx/home/", "/fx/home"),
        ("/fx//home", "/fx/home"),
        ("//fx/home", "//fx/home"),
        ("///fx/home", "/fx/home"),
        ("/a/./b/", "/a/b"),
        ("/a/../b", "/a/../b"),
        ("/a/b/.", "/a/b"),
        ("~x", "~x"),
        ("~/x", "~/x"),
        ("rel/x", "rel/x"),
        ("./a", "a"),
    ];
    for (h, p) in want {
        assert_eq!(home_from(Some(OsString::from(h))).unwrap().to_str(), Some(p), "HOME={h:?}");
    }
    // "~", and nothing to look up, are pathlib's RuntimeError
    for h in [Some(OsString::from("~")), None] {
        assert_eq!(home_from(h).unwrap_err().line(), "RuntimeError: Could not determine home directory.");
    }
    // the agents page shortens a guide under it to ~/..., as the original did
    let listed = r#"[{"name": "c", "command": "c", "description": "C", "guide": {"state": "add-line", "file": "/fx/home/.codex/AGENTS.md", "line": "L"}}]"#;
    let s = with_home("/fx/home/", || added_status(&agent_rows(listed)[0]).unwrap());
    assert!(s.contains("Add this line to <tt>~/.codex/AGENTS.md</tt>"), "{s}");
    let e = with_home("~", || added_status(&agent_rows(listed)[0]).unwrap_err());
    assert_eq!(e.line(), "RuntimeError: Could not determine home directory.");
}

#[test]
fn init_json_that_is_not_utf8_leaves_the_shortcut_unbound_as_read_text_raised() {
    assert!(shortcut_bound_in(br#"{"shortcut": "x"}"#));
    assert!(shortcut_bound_in(br#"{"shortcut": true}"#));
    assert!(!shortcut_bound_in(br#"{"shortcut": ""}"#));
    assert!(!shortcut_bound_in(br#"{}"#));
    assert!(!shortcut_bound_in(b"not json"));
    // a truthy value with a byte that isn't UTF-8: read_text()'s
    // UnicodeDecodeError, a ValueError, so unbound
    assert!(!shortcut_bound_in(b"{\"shortcut\": \"\xff\"}"));
}

#[test]
fn resolve_scheme_keeps_the_block_for_the_scheme_shown_and_drops_the_other() {
    let css = "a { x: 1; }\n@media (prefers-color-scheme: dark) {\n  b { c: d; }\n  @media (x) { e { f: g; } }\n}\n@media(prefers-color-scheme:light){ h { i: j; } }\nk { l: m; }\n";
    assert_eq!(
        resolve_scheme(css, true),
        "a { x: 1; }\n\n  b { c: d; }\n  @media (x) { e { f: g; } }\n\n\nk { l: m; }\n"
    );
    assert_eq!(resolve_scheme(css, false), "a { x: 1; }\n\n h { i: j; } \nk { l: m; }\n");
    // no blocks: as it is
    assert_eq!(resolve_scheme("p { q: r; }", true), "p { q: r; }");
    // a block that never closes keeps what follows, less the text's last character
    assert_eq!(resolve_scheme("x @media (prefers-color-scheme: dark) { y é", true), "x  y ");
    assert_eq!(resolve_scheme("x @media (prefers-color-scheme: light) { y é", true), "x ");
}
