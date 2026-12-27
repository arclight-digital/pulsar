//! The app's stylesheet, its tables and its pure functions.

use pulsar_gui::json::{D, J};
use pulsar_gui::json::{self, Dict, Value};
use pulsar_gui::{agent_or, home, text, tokens};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

/// a session's scratch folder shows in its status bar from this size
pub const SCRATCH_SHOWN: f64 = 100_000_000.0;

/// this app's part of the tags on its views of other machines' sessions
pub static VIEW_TAG: LazyLock<String> = LazyLock::new(|| format!("a{:08x}", glib::random_int()));

pub const POLL_S: u32 = 3;
pub fn brand_dirs() -> Vec<PathBuf> {
    vec![
        PathBuf::from("/usr/share/pulsar/brand"),
        pulsar_gui::HERE.parent().unwrap_or(Path::new("/")).join("system_files/usr/share/pulsar/brand"),
    ]
}
pub const DIFF_MAX_LINES: usize = 5000;
pub const TIDY_CHOICES: [(i64, &str); 4] = [(1, "1 day"), (7, "1 week"), (30, "30 days"), (0, "Never")];
/// pulsar agent messages delivery <key>: the name, and what it does
pub const DELIVERY_CHOICES: [(&str, &str, &str); 2] = [
    ("human", "Human-Driven", "A message waits in the Inbox until you paste it in"),
    ("automatic", "Automatic", "A message goes in when the agent finishes its turn"),
];
pub const PUSH_CHOICES: [(&str, &str); 3] = [("on", "Any branch"), ("branches", "Not the default branch"), ("off", "Blocked")];

pub fn state_file() -> PathBuf {
    let base = match std::env::var("XDG_STATE_HOME") {
        Ok(s) if !s.is_empty() => PathBuf::from(s),
        _ => Path::new(&text::home_dir()).join(".local/state"),
    };
    base.join("pulsar").join("agents-app.json")
}

pub fn freeze_log() -> PathBuf {
    state_file().parent().unwrap().join("agents-freeze.log")
}

pub const CSS: &str = r#"
/* ---- Sidebar: filter, utility nav, project groups, session rows, footer ---- */
.pulsar-agents .filter-bar { padding: 2px 0; }
.pulsar-agents entry.sidebar-search { min-height: 30px; border-radius: 10px; font-size: .92em;
    background-color: alpha(currentColor, .06); box-shadow: inset 0 0 0 1px alpha(currentColor, .08); }
.pulsar-agents entry.sidebar-search:focus-within { background-color: alpha(currentColor, .08);
    box-shadow: inset 0 0 0 1px alpha(@accent_color, .55); }
.pulsar-agents button.filter-pill { min-height: 30px; padding: 0 10px; border-radius: 10px;
    font-size: .82em; font-weight: 600; color: alpha(currentColor, .68);
    background-color: alpha(currentColor, .05); box-shadow: inset 0 0 0 1px alpha(currentColor, .08);
    transition: background-color 120ms ease-out, color 120ms ease-out, box-shadow 120ms ease-out; }
.pulsar-agents button.filter-pill:hover { background-color: alpha(currentColor, .09); color: currentColor; }
.pulsar-agents button.filter-pill:checked { background-color: alpha(@accent_color, .18); color: @accent_color;
    box-shadow: inset 0 0 0 1px alpha(@accent_color, .42); }

.pulsar-agents .inbox-row { padding: 7px 10px; border-radius: 10px; font-weight: 500;
    transition: background-color 120ms ease-out, box-shadow 120ms ease-out; }
.pulsar-agents .inbox-row:hover { background-color: alpha(currentColor, .055); }
.pulsar-agents .inbox-row.selected { background-color: alpha(currentColor, .105);
    box-shadow: inset 0 0 0 1px alpha(currentColor, .11); }
.pulsar-agents .inbox-row.has-unread .inbox-waiting { color: @accent_color; }
.pulsar-agents.compact .inbox-row { min-width: 34px; min-height: 34px; padding: 0; border-radius: 10px; }
.pulsar-agents.compact .inbox-row.has-unread { box-shadow: inset 0 0 0 1px alpha(@accent_color, .45);
    background-color: alpha(@accent_color, .10); }
.pulsar-agents .inbox-badge { min-width: 20px; padding: 1px 7px; border-radius: 99px; font-size: .78em;
    font-weight: 700; color: @accent_color; background-color: alpha(@accent_color, .18); }
.pulsar-agents .inbox-compact-badge { min-width: 15px; min-height: 15px; padding: 0 4px; margin: -4px -5px 0 0;
    border-radius: 99px; font-size: .66em; font-weight: 700; color: @accent_fg_color;
    background-color: @accent_bg_color; box-shadow: 0 0 0 2px @sidebar_bg_color; }

.pulsar-agents button.attn { padding: 7px 10px; border-radius: 10px; font-size: .86em; font-weight: 600;
    min-height: 0; color: currentColor; background-color: alpha(@accent_color, .11);
    box-shadow: inset 0 0 0 1px alpha(@accent_color, .26);
    transition: background-color 120ms ease-out, box-shadow 120ms ease-out; }
.pulsar-agents button.attn:hover { background-color: alpha(@accent_color, .17);
    box-shadow: inset 0 0 0 1px alpha(@accent_color, .42); }
.pulsar-agents .attn-arrow { color: @accent_color; opacity: .85; }

.pulsar-agents .sessions row.project { margin: 12px 8px 3px 8px; border-radius: 8px; min-height: 0; padding: 5px 2px;
    transition: background-color 120ms ease-out; }
.pulsar-agents .sessions row.project:hover { background-color: alpha(currentColor, .04); }
.pulsar-agents .project-label { font-size: .78em; font-weight: 700; letter-spacing: .02em; color: alpha(currentColor, .60); }
.pulsar-agents .project-machine { color: alpha(currentColor, .46); }
.pulsar-agents .project-count { font-size: .74em; font-weight: 600; color: alpha(currentColor, .46);
    padding: 1px 6px; border-radius: 99px; background-color: alpha(currentColor, .06); }
.pulsar-agents .project-wait { padding: 1px 6px; border-radius: 99px; font-size: .72em; font-weight: 700;
    color: @accent_color; background-color: alpha(@accent_color, .16); }
.pulsar-agents .dot.mini { min-width: 5px; min-height: 5px; border-radius: 3px; }
.pulsar-agents row.project .fold { opacity: .38; transition: opacity 120ms ease-out; }
.pulsar-agents row.project:hover .fold { opacity: .82; }
.pulsar-agents row.project.collapsed .fold { opacity: .65; }
.pulsar-agents row.project button.project-add { min-width: 20px; min-height: 20px; padding: 0; border-radius: 6px;
    opacity: 0; color: alpha(currentColor, .65); transition: opacity 120ms ease-out, background-color 120ms ease-out; }
.pulsar-agents row.project:hover button.project-add,
.pulsar-agents row.project:focus-within button.project-add { opacity: .72; }
.pulsar-agents row.project button.project-add:hover { opacity: 1; color: @accent_color;
    background-color: alpha(@accent_color, .14); }

.pulsar-agents .sessions row.session { border-radius: 10px; margin: 1px 8px; padding: 0 4px;
    transition: background-color 120ms ease-out, box-shadow 120ms ease-out; }
.pulsar-agents .sessions row.session:hover { background-color: alpha(currentColor, .05); }
.pulsar-agents .sessions row.session:selected { background-color: alpha(currentColor, .105);
    box-shadow: inset 0 0 0 1px alpha(currentColor, .11); }
.pulsar-agents .sessions row.session:selected:hover { background-color: alpha(currentColor, .135); }
.pulsar-agents .sessions row.session.offline .tile,
.pulsar-agents .sessions row.session.stopped .tile { opacity: .48; }
.pulsar-agents .sessions row.session.offline .session-title,
.pulsar-agents .sessions row.session.stopped .session-title { color: alpha(currentColor, .64); }
.pulsar-agents .sessions row.session.offline .agent-tag,
.pulsar-agents .sessions row.session.stopped .agent-tag { opacity: .65; }

.pulsar-agents .tile { min-width: 34px; min-height: 34px; border-radius: 10px; font-weight: 700; font-size: .9em;
                       background-color: alpha(currentColor, .06); color: alpha(currentColor, .75);
                       transition: all 140ms ease-out; }
.pulsar-agents .tile.glyph, .pulsar-agents .sessions row.session:selected .tile.glyph,
.pulsar-agents .resume-card:hover .tile.glyph { background: none; }
/* A row's states each have one mark, so none reads as another:
   - selected: a neutral fill with a subtle 1 px ring, and only the selected
     row is filled (lit your-turn rows looked like a multiselection)
   - your turn: the icon ringed in the accent color, an accent dot at the
     row's end (on the icon's corner when the list is narrow) and its
     status line in the accent color. The accent on a row means this and
     nothing else; the title keeps its color.
   - changed while you weren't looking: the same dot, neutral
   Never a bar on its edge: DESIGN.md (pulsar-site) bans marking state
   with a colored left border or an edge bar (rust/pulsar-tests/tests/design-rules.rs).
   Nothing here animates: an endless animation redraws the window on every
   frame of the display (240 a second on a 240 Hz panel), and GTK's memory
   grew with every frame drawn, gigabytes over a few days */
.pulsar-agents .sessions row.session:selected .tile.glyph { box-shadow: 0 0 0 1px alpha(currentColor, .25); }
.pulsar-agents .tile.glyph.needs,
.pulsar-agents .sessions row.session:selected .tile.glyph.needs {
    box-shadow: 0 0 0 2px @accent_color, 0 0 10px alpha(@accent_color, .22); }
.pulsar-agents .tile.needs { background-color: alpha(@accent_color, .28); color: @accent_color;
                             box-shadow: 0 0 0 2px @accent_color; }
.pulsar-agents .tile.working { color: @accent_color; }
.pulsar-agents .sessions row.session:selected .tile { background-color: alpha(@accent_color, .2); color: @accent_color; }
.pulsar-agents .session-title { font-weight: 600; }
.pulsar-agents .agent-tag { font-size: .70em; font-weight: 600; padding: 0px 5px; border-radius: 5px;
    color: alpha(currentColor, .56); background-color: alpha(currentColor, .065); }
.pulsar-agents .session-sub { color: alpha(currentColor, .58); }
.pulsar-agents .session-sub.working { color: alpha(currentColor, .74); }
.pulsar-agents .session-sub.stopped { color: alpha(currentColor, .48); }
.pulsar-agents label.needs { opacity: 1; color: @accent_color; font-weight: 600; }
.pulsar-agents .session-msg { font-size: .70em; font-weight: 700; padding: 0px 5px; border-radius: 99px;
    color: @accent_color; background-color: alpha(@accent_color, .16); }
.pulsar-agents .session-pct { font-size: .72em; font-weight: 600; color: alpha(currentColor, .48); }
.pulsar-agents .session-pct.high { color: @warning_color; }
.pulsar-agents .session-pct.full { color: @error_color; }
.pulsar-agents .dot { min-width: 7px; min-height: 7px; border-radius: 4px; }
.pulsar-agents .sessions .dot.unseen { background-color: alpha(currentColor, .45); }
.pulsar-agents .dot.waiting
    { background-color: @accent_color; box-shadow: 0 0 7px alpha(@accent_color, .65); }

.pulsar-agents .side-foot { box-shadow: inset 0 1px 0 alpha(currentColor, .08); padding: 4px 6px; }
.pulsar-agents scrolledwindow.sessions-scroll > undershoot.top {
    box-shadow: inset 0 1px 0 rgba(0, 0, 12, .12);
    background: linear-gradient(to bottom, rgba(0, 0, 12, .16) 0px, rgba(0, 0, 12, .06) 8px, transparent 20px);
}
.pulsar-agents scrolledwindow.sessions-scroll > undershoot.bottom {
    box-shadow: inset 0 -1px 0 rgba(0, 0, 12, .10);
    background: linear-gradient(to top, rgba(0, 0, 12, .16) 0px, rgba(0, 0, 12, .06) 8px, transparent 20px);
}
@media (prefers-color-scheme: dark) {
    .pulsar-agents scrolledwindow.sessions-scroll > undershoot.top {
        box-shadow: inset 0 1px 0 alpha(currentColor, .10);
        background: linear-gradient(to bottom, rgba(0, 0, 0, .54) 0px, rgba(0, 0, 0, .24) 9px, transparent 24px);
    }
    .pulsar-agents scrolledwindow.sessions-scroll > undershoot.bottom {
        box-shadow: none;
        background: linear-gradient(to top, rgba(0, 0, 0, .54) 0px, rgba(0, 0, 0, .24) 9px, transparent 24px);
    }
}
.pulsar-agents .footer-button { font-size: .84em; font-weight: 500; color: alpha(currentColor, .58); border-radius: 8px;
                                 min-height: 26px; padding: 2px 8px; }
.pulsar-agents .footer-button:hover { color: currentColor; background-color: alpha(currentColor, .06); }
.pulsar-agents .disk-button { font-size: .84em; font-weight: 500; color: alpha(currentColor, .58); border-radius: 8px; }
.pulsar-agents .disk-button > button { min-height: 26px; padding: 2px 8px; }
.pulsar-agents .disk-button:hover { color: currentColor; background-color: alpha(currentColor, .06); }
.pulsar-agents .disk-button.low { color: @warning_color; }
.pulsar-agents .disk-button.critical { color: @error_color; font-weight: 600; }
.pulsar-agents .disk-pop { min-width: 380px; }
.pulsar-agents .disk-pop .head { font-weight: 600; }
.pulsar-agents .disk-pop .why { font-size: .85em; }

/* ---- Compact 70 px sidebar ---- */
.pulsar-agents.compact .sessions row.project { margin: 6px 14px 4px 14px; min-height: 0; padding: 0; }
.pulsar-agents .fold-mark { border-radius: 8px; }
.pulsar-agents.compact row.project .fold-rule { margin: 0 8px; }
.pulsar-agents .fold-rule { min-height: 1px; background-color: alpha(currentColor, .1); }
.pulsar-agents .tile-new { min-width: 34px; min-height: 34px; border-radius: 10px; padding: 0;
                           background: none; color: @accent_color;
                           box-shadow: inset 0 0 0 1px alpha(@accent_color, .45);
                           transition: background-color 120ms ease-out, box-shadow 120ms ease-out; }
.pulsar-agents .tile-new:hover { background-color: alpha(@accent_color, .14);
                                 box-shadow: inset 0 0 0 1px alpha(@accent_color, .7), 0 0 12px alpha(@accent_color, .25); }
.pulsar-agents .dot.corner { min-width: 9px; min-height: 9px; border-radius: 5px; margin: -2px -2px 0 0;
                             box-shadow: 0 0 0 2px @sidebar_bg_color, 0 0 6px alpha(@accent_color, .6); }
.pulsar-agents .dot.corner.unseen { box-shadow: 0 0 0 2px @sidebar_bg_color; }
.pulsar-agents.compact .sessions row.session { border-radius: 12px; margin: 2px 8px; padding: 0; }
.pulsar-agents.compact .sessions row.session > box { margin-top: 4px; margin-bottom: 4px; margin-left: 0; margin-right: 0; }
.pulsar-agents.compact .side-foot { padding: 4px 0; }

/* ---- Header, stage chrome, status bar, rail ---- */
.help-row .subtitle { line-height: 1.35; }
.pulsar-agents headerbar togglebutton:checked { background-color: alpha(@accent_color, .16); color: @accent_color; }
.pulsar-agents .title-dot { min-width: 8px; min-height: 8px; border-radius: 4px; }
.pulsar-agents .title-dot.working { background-color: alpha(@accent_color, .55); }
.pulsar-agents .title-dot.needs { background-color: @accent_color; box-shadow: 0 0 0 2px alpha(@accent_color, .32); }
.pulsar-agents .title-dot.idle { background-color: alpha(currentColor, .3); }
.pulsar-agents .stage headerbar { background: none; box-shadow: none; }
.pulsar-agents .stage .head-line { min-height: 1px; background-image: linear-gradient(to right,
    alpha(@accent_color, 0), alpha(@accent_color, .35) 30%, alpha(@accent_color, .35) 70%, alpha(@accent_color, 0)); }
.pulsar-agents .hairline { min-height: 1px; background-image: linear-gradient(to right,
    alpha(@accent_color, 0), alpha(@accent_color, .6) 35%, alpha(@accent_color, .6) 65%, alpha(@accent_color, 0)); }

.pulsar-agents vte-terminal { padding: 8px 14px; }
.pulsar-agents tabbar.shell-tabs tabbox { min-height: 0; padding: 3px 4px; }
.pulsar-agents tabbar.shell-tabs tabbox > separator { margin-top: 2px; margin-bottom: 2px; }
.pulsar-agents tabbar.shell-tabs tab { min-height: 22px; min-width: 84px; padding: 1px 6px; border-radius: 7px; }
.pulsar-agents tabbar.shell-tabs tab:selected { background-color: alpha(currentColor, .10);
    box-shadow: inset 0 0 0 1px alpha(currentColor, .12); }
.pulsar-agents tabbar.shell-tabs tab button.image-button { min-width: 18px; min-height: 18px; }
.pulsar-agents tabbar.shell-tabs tab indicator { transform: translateY(2px); }
.pulsar-agents tabbar.shell-tabs .end-action { padding: 3px 4px; }
.pulsar-agents tabbar.shell-tabs .end-action button { min-width: 22px; min-height: 22px; padding: 0; border-radius: 6px; }
.pulsar-agents tabbar.shell-tabs .end-action togglebutton:checked { background-color: alpha(@accent_color, .18); color: @accent_color; }
.pulsar-agents .shell-dot { min-width: 7px; min-height: 7px; margin: 4px; border-radius: 99px;
    background-color: @accent_color; }

.pulsar-agents levelbar.meter trough { min-height: 3px; border-radius: 99px; background-color: alpha(currentColor, .1);
                                       padding: 0; border: none; box-shadow: none; }
.pulsar-agents levelbar.meter block { min-height: 3px; border-radius: 99px; border: none; }
.pulsar-agents levelbar.meter block.filled { background-color: @accent_color; }
.pulsar-agents levelbar.meter.high block.filled { background-color: @warning_color; }
.pulsar-agents levelbar.meter.full block.filled { background-color: @error_color; }
.pulsar-agents levelbar.meter block.empty { background: none; }

.pulsar-agents .statusbar { padding: 4px 8px; font-size: .84em; min-height: 30px; }
.pulsar-agents .statusbar .seg { padding: 0 11px; border-right: 1px solid alpha(currentColor, .09); }
.pulsar-agents .statusbar .seg:last-child { border-right: none; }
.pulsar-agents .statusbar .dim { color: alpha(currentColor, .62); border-right: none; padding: 0 8px; }
.pulsar-agents .statusbar .key { color: alpha(currentColor, .5); }
.pulsar-agents .statusbar .strong { font-weight: 600; }
.pulsar-agents .statusbar .val { font-feature-settings: "tnum"; }
.pulsar-agents .statusbar .pct { font-weight: 600; }
.pulsar-agents .statusbar .pct.high { color: @warning_color; }
.pulsar-agents .statusbar .pct.full { color: @error_color; }
.pulsar-agents .statusbar label.needs { color: @accent_color; font-weight: 600; }
.pulsar-agents .statusbar .changes-btn { padding: 2px 10px; min-height: 0; border-radius: 7px; margin-left: 4px;
    background-color: alpha(currentColor, .055); transition: background-color 120ms ease-out; }
.pulsar-agents .statusbar .changes-btn:hover { background-color: alpha(currentColor, .11); }
.pulsar-agents .statusbar .msgs-pill { background-color: alpha(@accent_color, .16); color: @accent_color;
    font-weight: 600; box-shadow: inset 0 0 0 1px alpha(@accent_color, .30); }
.pulsar-agents .statusbar .msgs-pill:hover { background-color: alpha(@accent_color, .24); }
.pulsar-agents .statusbar .seg.warn { color: @warning_color; }
.pulsar-agents .statusbar .port-btn { padding: 2px 7px; margin-left: 0; font-feature-settings: "tnum"; }
.pulsar-agents .statusbar .scratch-btn { color: alpha(currentColor, .64); }
.pulsar-agents .statusbar .scratch-btn.low { color: @warning_color; }
.pulsar-agents .statusbar .scratch-btn.critical { color: @error_color; font-weight: 600; }

.pulsar-agents .rail-head { padding: 6px 10px; }
.pulsar-agents .rail-foot { padding: 4px 8px; box-shadow: inset 0 1px 0 alpha(currentColor, .08); }
.pulsar-agents .rail-foot button { min-height: 26px; padding: 2px 8px; }
.pulsar-agents .files row { padding: 5px 8px; border-radius: 8px; transition: background-color 120ms ease-out; }
.pulsar-agents .files row:hover { background-color: alpha(currentColor, .05); }
.pulsar-agents .badge { font-family: monospace; font-weight: 700; font-size: .78em; min-width: 18px;
                        border-radius: 5px; padding: 1px 0; }
.pulsar-agents .badge.modified { color: @warning_color; background-color: alpha(@warning_color, .12);
    box-shadow: inset 0 0 0 1px alpha(@warning_color, .24); }
.pulsar-agents .badge.added { color: @success_color; background-color: alpha(@success_color, .12);
    box-shadow: inset 0 0 0 1px alpha(@success_color, .24); }
.pulsar-agents .badge.deleted { color: @error_color; background-color: alpha(@error_color, .12);
    box-shadow: inset 0 0 0 1px alpha(@error_color, .24); }
.pulsar-agents .badge.renamed { color: @accent_color; background-color: alpha(@accent_color, .12);
    box-shadow: inset 0 0 0 1px alpha(@accent_color, .24); }
.pulsar-agents .count { font-family: monospace; font-size: .82em; font-feature-settings: "tnum"; }
.pulsar-agents .added { color: @success_color; }
.pulsar-agents .removed { color: @error_color; }
.pulsar-agents .diff-view { font-feature-settings: "calt" 0, "liga" 0; }
.pulsar-agents .rail row.message { background: none; min-height: 0; padding-top: 4px; }
.pulsar-agents .rail .outbound { opacity: .7; }
.pulsar-agents .rail .message-text { font-size: .95em; }

/* ---- Inbox ---- */
.pulsar-agents .inbox-tabs { background-color: alpha(currentColor, .055); border-radius: 99px; padding: 3px;
    box-shadow: inset 0 0 0 1px alpha(currentColor, .07); }
.pulsar-agents .inbox-tab { border-radius: 99px; padding: 4px 14px; font-weight: 600;
    transition: background-color 120ms ease-out; }
.pulsar-agents .inbox-tab:not(:checked) { background: none; color: alpha(currentColor, .68); }
.pulsar-agents .inbox-tab:not(:checked):hover { color: currentColor; }
.pulsar-agents .inbox-selbar { background-color: alpha(currentColor, .06); border-radius: 10px; padding: 4px 8px; }
.pulsar-agents .inbox-band { font-size: .8em; font-weight: 700; color: alpha(currentColor, .65); margin-top: 6px; }
.pulsar-agents .inbox-title { font-size: 1.9em; font-weight: 800; }
.pulsar-agents .inbox-summary { color: alpha(currentColor, .7); }
.pulsar-agents .inbox-head { padding: 12px 0 8px 0; margin-top: 6px; border-bottom: 1px solid alpha(currentColor, .07); }
.pulsar-agents .inbox-session label { font-size: 1.12em; font-weight: 700; }
.pulsar-agents .inbox-chip { border-radius: 99px; padding: 2px 10px; background-color: alpha(currentColor, .08); font-size: .82em; font-weight: 600; }
.pulsar-agents .inbox-chip.turn { color: @accent_color; background-color: alpha(@accent_bg_color, .16); }
.pulsar-agents .inbox-timeline, .pulsar-agents .inbox-timeline > row { background: none; }
.pulsar-agents .inbox-timeline > row { border-radius: 12px; }
.pulsar-agents .inbox-timeline > row:hover { background-color: alpha(currentColor, .035); }
.pulsar-agents .inbox-timeline > row.opened { background-color: alpha(currentColor, .06); }
.pulsar-agents .inbox-time-top { font-weight: 700; }
.pulsar-agents .inbox-node { min-width: 9px; min-height: 9px; border-radius: 5px; background-color: alpha(currentColor, .18); }
.pulsar-agents .inbox-node.waiting { background-color: alpha(currentColor, .6); }
.pulsar-agents .inbox-msg .sender, .pulsar-agents .inbox-msg .sender label { font-weight: 600; }
.pulsar-agents .inbox-msg.unread .sender, .pulsar-agents .inbox-msg.unread .sender label { font-weight: 800; }
.pulsar-agents .inbox-body { font-size: 1.02em; }
.pulsar-agents .inbox-term { background-color: #0c0e11; color: #cfd6dc; border-radius: 10px; padding: 8px 12px; font-family: monospace; font-size: .9em; }
.pulsar-agents .inbox-re { color: alpha(currentColor, .6); font-size: .9em; }
.pulsar-agents button.name-link { padding: 0 2px; min-height: 0; min-width: 0; background: none; }
.pulsar-agents button.name-link:hover label { text-decoration-line: underline; }

/* ---- Drag-and-drop & Launcher ---- */
.pulsar-agents .sessions row.drop-gap { min-height: 0; padding: 0; margin: 0; background: none; box-shadow: none; }
.pulsar-agents .sessions row.drop-gap .drop-gap-slot { margin: 3px 4px; border-radius: 10px;
    background-color: alpha(@accent_color, .08); box-shadow: inset 0 0 0 1px alpha(@accent_color, .45); }
.drag-card { padding: 6px 12px 6px 8px; border-radius: 10px; background-color: @card_bg_color; color: @card_fg_color;
             box-shadow: 0 6px 18px rgba(0, 0, 0, .35), 0 0 0 1px alpha(@accent_color, .45); }
@keyframes settle { from { background-color: alpha(@accent_color, .30); } to { background-color: transparent; } }
.pulsar-agents .sessions row.just-moved { animation: settle 900ms ease-out; }
.pulsar-agents .placeholder { opacity: .45; }
.pulsar-agents .home-text { font-size: 1.2em; }
.pulsar-agents .chip { border-radius: 999px; padding: 4px 12px; min-height: 0; font-weight: 500; }
.pulsar-agents button.chip:checked { background-color: alpha(@accent_color, .2); color: @accent_color;
                                           box-shadow: 0 0 10px alpha(@accent_color, .25); }
.pulsar-agents entry.name-chip { border-radius: 999px; padding: 0 12px; min-height: 26px; background: none;
    box-shadow: none; outline-offset: -2px; font-weight: 500; }
.pulsar-agents entry.name-chip > image { margin-right: 6px; }
.pulsar-agents entry.name-chip:focus-within { background-color: alpha(currentColor, .07); }
.pulsar-agents dropdown.chip > button { border-radius: 999px; padding: 4px 12px; min-height: 0; }
.pulsar-agents .home-box button.suggested-action:disabled { background: alpha(currentColor, .08);
    color: alpha(currentColor, .3); box-shadow: none; -gtk-icon-filter: none; }
.pulsar-agents .home-box button.suggested-action { transition: background-color 150ms ease-out, box-shadow 150ms ease-out; }
.pulsar-agents .stage .home-box { padding: 8px 10px 10px 18px; border-radius: 18px; }
.pulsar-agents .launch-heading { font-size: .78em; font-weight: 700; letter-spacing: .03em; color: alpha(currentColor, .48); margin-top: 18px; }
.pulsar-agents .resume-card { border-radius: 14px; padding: 12px 14px; background-color: alpha(currentColor, .045);
                              box-shadow: inset 0 0 0 1px alpha(currentColor, .07); transition: all 140ms ease-out; }
.pulsar-agents .resume-card:hover { background-color: alpha(@accent_color, .1);
                                    box-shadow: inset 0 0 0 1px alpha(@accent_color, .38), 0 0 16px alpha(@accent_color, .15); }
.pulsar-agents .resume-card:hover .tile { background-color: alpha(@accent_color, .2); color: @accent_color; }
.pulsar-agents .term-find { padding: 4px 8px; }
.pulsar-agents .term-find entry { min-height: 26px; font-size: .9em; }
.pulsar-agents .term-find button { min-height: 26px; min-width: 26px; padding: 2px 6px; }
.pulsar-agents .term-find .find-miss { color: @error_color; }
.pulsar-agents .term-find .find-status { font-size: .82em; font-weight: 600; padding: 0 6px; color: @error_color; }
.pulsar-agents button.term-jump { min-height: 24px; padding: 2px 10px; border-radius: 99px;
    font-size: .80em; font-weight: 600;
    transition: background-color 120ms ease-out, box-shadow 120ms ease-out; }
.pulsar-agents progressbar.term-progress { min-height: 2px; }
.pulsar-agents progressbar.term-progress trough { min-height: 2px; border-radius: 0; background-color: transparent; }
.pulsar-agents progressbar.term-progress progress { min-height: 2px; border-radius: 0; background-color: @accent_color; }
.pulsar-agents progressbar.term-progress.error progress { background-color: @error_color; }
.pulsar-agents progressbar.term-progress.paused progress { background-color: @warning_color; }
@media (prefers-reduced-motion: reduce) {
    .pulsar-agents button.filter-pill, .pulsar-agents .inbox-row, .pulsar-agents button.attn,
    .pulsar-agents .sessions row.project, .pulsar-agents row.project .fold,
    .pulsar-agents row.project button.project-add, .pulsar-agents .sessions row.session,
    .pulsar-agents .tile, .pulsar-agents .tile-new, .pulsar-agents .statusbar .changes-btn,
    .pulsar-agents .files row, .pulsar-agents .inbox-tab,
    .pulsar-agents .home-box button.suggested-action, .pulsar-agents .resume-card,
    .pulsar-agents button.term-jump { transition: none; }
    .pulsar-agents .sessions row.just-moved { animation-name: none; }
}
"#;

/// The session area in the terminal's colors: its background under the
/// header, the status bar, and the launcher's prompt box, which floats a
/// shade lighter.
pub fn stage_css(fg: &str, bg: &str) -> String {
    format!(
        r#"
.pulsar-agents .stage {{ background-color: {bg}; color: {fg}; }}
.pulsar-agents .stage .rail {{ background-color: mix({bg}, {fg}, .035); box-shadow: inset 1px 0 alpha({fg}, .07); }}
.pulsar-agents .stage .statusbar-outer {{ background-color: mix({bg}, {fg}, .065); box-shadow: inset 0 1px alpha({fg}, .14); }}
.pulsar-agents .stage .composer-box {{ border-radius: 14px; padding: 4px 4px 4px 12px;
    background-color: mix({bg}, {fg}, .07);
    box-shadow: 0 8px 22px alpha(black, .22), inset 0 0 0 1px alpha({fg}, .08); }}
.pulsar-agents .stage .composer-box:focus-within {{ box-shadow: 0 8px 22px alpha(black, .22),
    inset 0 0 0 1px alpha(@accent_color, .55), 0 0 14px alpha(@accent_color, .18); }}
.pulsar-agents .stage banner > revealer > widget {{ background-color: mix({bg}, @accent_color, .14); }}
.pulsar-agents .stage paned.shell-split > separator {{ background-color: alpha({fg}, .14); min-height: 1px; }}
.pulsar-agents .stage tabbar.shell-tabs, .pulsar-agents .stage tabbar.shell-tabs > .box {{
    background-color: mix({bg}, {fg}, .035); box-shadow: none; }}
.pulsar-agents .stage .term-find {{
    background-color: mix({bg}, {fg}, .055); box-shadow: inset 0 -1px alpha({fg}, .12); }}
.pulsar-agents .stage button.term-jump {{
    background-color: mix({bg}, {fg}, .14); color: {fg};
    box-shadow: 0 4px 12px alpha(black, .28), inset 0 0 0 1px alpha({fg}, .18); }}
.pulsar-agents .stage button.term-jump:hover {{
    background-color: mix({bg}, {fg}, .22);
    box-shadow: 0 4px 14px alpha(black, .34), inset 0 0 0 1px alpha(@accent_color, .65); }}
"#
    )
}

// --------------------------------------------------------------- pure bits --
/// (foreground, background, cursor, [16 colors]) as hex from a Ptyxis
/// palette file, the one the theme writes, or None. A palette is a GLib
/// key file (Ptyxis reads it with GKeyFile), so GLib reads it here.
pub fn terminal_palette(path: &Path, dark: bool) -> Option<(String, String, Option<String>, Vec<String>)> {
    let ini = glib::KeyFile::new();
    ini.load_from_file(path, glib::KeyFileFlags::NONE).ok()?;
    // the variant that matches, else the one the palette has
    let sec = if dark { ["Dark", "Light"] } else { ["Light", "Dark"] }.into_iter().find(|s| ini.has_group(s))?;
    let get = |k: &str| ini.string(sec, k).ok().map(String::from);
    let mut colors = Vec::new();
    for i in 0..16 {
        colors.push(get(&format!("Color{i}"))?);
    }
    Some((get("Foreground")?, get("Background")?, get("Cursor"), colors))
}

/// A string from dconf, read without the app's schema (GNOME Text Editor
/// is a Flatpak, so its schema is not on the host; Gio.Settings aborts on
/// a missing one). dconf reads its database file, no service; still,
/// never more than 2 s of a frozen window if that ever hangs.
pub fn dconf_string(key: &str) -> Option<String> {
    let out = std::process::Command::new("timeout")
        .args(["2", "dconf", "read", key])
        .stdin(std::process::Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8(out.stdout).ok()?;
    let v = glib::Variant::parse(None, (&text).trim()).ok()?;
    if v.type_().as_str() == "s" {
        v.str().map(String::from)
    } else {
        None
    }
}

/// A shell's tab: its folder's name. The shell's own title when it says
/// where it is (bash's user@host:~/path) gives the folder; a title a
/// program sets (an editor's, say) is kept as it is.
pub fn shell_tab_title(title: &str, cwd: &str) -> String {
    static RE: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"^[^@\s]+@[^:\s]+:(.+)$").unwrap());
    let home = text::home_dir();
    let folder = |path: &str| -> String {
        // "~" and "~/x" need no home put in: only the last name is shown
        let p = path.trim().trim_end_matches('/');
        if p.is_empty() || p == home || p == "~" {
            "~".into()
        } else {
            std::path::Path::new(p).file_name().and_then(|n| n.to_str()).unwrap_or("").to_string()
        }
    };
    if let Some(c) = RE.captures(title) {
        return folder(&c[1]);
    }
    if !title.is_empty() {
        title.to_string()
    } else {
        folder(cwd)
    }
}

/// Label for a shell tab: a user-chosen name wins over automatic title and folder tracking.
pub fn shell_tab_label(custom: Option<&str>, title: &str, cwd: &str) -> String {
    if let Some(name) = custom.map(str::trim).filter(|s| !s.is_empty()) {
        return name.to_string();
    }
    shell_tab_title(title, cwd)
}

/// Tooltip for a shell tab: folder or window title, plus running state or last nonzero exit.
pub fn shell_tab_tooltip(custom: Option<&str>, title: &str, cwd: &str, running: bool, last_exit: Option<i64>) -> String {
    let base = if !title.is_empty() {
        title.to_string()
    } else if !cwd.is_empty() {
        cwd.replacen(&text::home_dir(), "~", 1)
    } else {
        custom.unwrap_or("~").to_string()
    };
    if running {
        format!("{base} · Running")
    } else if let Some(code) = last_exit.filter(|&c| c != 0) {
        format!("{base} · Last command exited {code}")
    } else {
        base
    }
}

/// GDK's modifier bits and the key values the app looks at
pub mod keys {
    pub const SHIFT: u32 = 1;
    pub const CONTROL: u32 = 1 << 2;
    pub const ALT: u32 = 1 << 3;
    pub const GRAVE: u32 = 0x60;
    pub const ASCIITILDE: u32 = 0x7e;
    pub const C: u32 = 0x43;
    pub const LC: u32 = 0x63;
    pub const V: u32 = 0x56;
    pub const LV: u32 = 0x76;
    pub const T: u32 = 0x54;
    pub const LT: u32 = 0x74;
    pub const W: u32 = 0x57;
    pub const LW: u32 = 0x77;
    pub const Q: u32 = 0x51;
    pub const LQ: u32 = 0x71;
    pub const RETURN: u32 = 0xff0d;
    pub const KP_ENTER: u32 = 0xff8d;
    pub const BACKSPACE: u32 = 0xff08;
    pub const TAB: u32 = 0xff09;
    pub const ISO_LEFT_TAB: u32 = 0xfe20;
    pub const ESCAPE: u32 = 0xff1b;
    pub const DELETE: u32 = 0xffff;
    pub const KP_DELETE: u32 = 0xff9f;
    pub const UP: u32 = 0xff52;
    pub const DOWN: u32 = 0xff54;
    pub const PAGE_UP: u32 = 0xff55;
    pub const PAGE_DOWN: u32 = 0xff56;
    pub const J: u32 = 0x6a;
    pub const K: u32 = 0x6b;
    pub const X: u32 = 0x78;
    pub const P: u32 = 0x70;
    pub const U: u32 = 0x75;
    pub const F: u32 = 0x46;
    pub const LF: u32 = 0x66;
    pub const SLASH: u32 = 0x2f;
    pub const PLUS: u32 = 0x2b;
    pub const EQUAL: u32 = 0x3d;
    pub const MINUS: u32 = 0x2d;
    pub const ZERO: u32 = 0x30;
    pub const KP_ADD: u32 = 0xffab;
    pub const KP_SUBTRACT: u32 = 0xffad;
    pub const KP_0: u32 = 0xffb0;
}

/// PCRE2 patterns for VTE's match_add_regex (plain-text URLs and bare www. links).
pub const URL_REGEX: &str = r#"(?:https?://|file://)[^\s<>"'`]+|mailto:[A-Za-z0-9._%+\-]+@[A-Za-z0-9.\-]+\.[A-Za-z]{2,}"#;
pub const WWW_REGEX: &str = r#"\bwww\.[A-Za-z0-9.\-]+\.[A-Za-z]{2,}[^\s<>"'`]*"#;

/// Characters kept together on double-click (paths, URLs, flags).
pub const WORD_CHAR_EXCEPTIONS: &str = "-./?%&#:_=+@~";

/// Clean and validate a clicked or hovered link URI (from OSC 8 or regex match).
/// Trims unbalanced trailing punctuation and allows only safe desktop URI schemes.
pub fn normalize_link(raw: &str) -> Option<String> {
    let mut s = raw.trim().to_string();
    if s.is_empty() || s.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    if s.starts_with("www.") || s.starts_with("WWW.") {
        s = format!("https://{s}");
    }
    loop {
        let Some(last) = s.chars().last() else { return None };
        let drop = match last {
            '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '"' | '`' | '*' | '_' => true,
            ')' => s.chars().filter(|&c| c == ')').count() > s.chars().filter(|&c| c == '(').count(),
            ']' => s.chars().filter(|&c| c == ']').count() > s.chars().filter(|&c| c == '[').count(),
            '}' => s.chars().filter(|&c| c == '}').count() > s.chars().filter(|&c| c == '{').count(),
            _ => false,
        };
        if !drop {
            break;
        }
        s.pop();
    }
    let lower = s.to_ascii_lowercase();
    let ok = if lower.starts_with("http://") {
        s.len() > "http://".len()
    } else if lower.starts_with("https://") {
        s.len() > "https://".len()
    } else if lower.starts_with("file://") {
        s.len() > "file://".len()
    } else if lower.starts_with("mailto:") {
        s.len() > "mailto:".len() && s.contains('@')
    } else {
        false
    };
    ok.then_some(s)
}

/// Local filesystem path from a `file://` URI, stripping any `#L10-L20` fragment
/// or `?query` so `gtk::FileLauncher` opens the underlying file cleanly.
pub fn file_uri_path(uri: &str) -> Option<PathBuf> {
    if !uri.to_ascii_lowercase().starts_with("file://") {
        return None;
    }
    let base = uri.split(['#', '?']).next().unwrap_or(uri);
    glib::filename_from_uri(base).ok().map(|(p, _)| p)
}

/// Shell-quote one filesystem path for pasting into a shell or agent prompt.
pub fn shell_quote_path(path: &Path) -> String {
    let s = path.to_string_lossy();
    if !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"_./+:@=-".contains(&b)) {
        s.into_owned()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

/// Shell-quote dropped file paths as a pasteable string (trailing space so
/// further typing doesn't glue onto the last path).
pub fn shell_quote_paths(paths: &[PathBuf]) -> String {
    if paths.is_empty() {
        return String::new();
    }
    let mut out = paths.iter().map(|p| shell_quote_path(p)).collect::<Vec<_>>().join(" ");
    out.push(' ');
    out
}

/// Clamp VTE's font scale to a sane range.
pub fn clamp_font_scale(scale: f64) -> f64 {
    if !scale.is_finite() { 1.0 } else { scale.clamp(0.5, 3.0) }
}

/// Step the terminal font scale up (`delta > 0`), down (`delta < 0`), or reset (`delta == 0`).
pub fn zoom_scale(current: f64, delta: i32) -> f64 {
    if delta == 0 {
        return 1.0;
    }
    let base = clamp_font_scale(current);
    let factor = if delta > 0 { 1.1_f64.powi(delta) } else { (1.0 / 1.1_f64).powi(-delta) };
    let next = clamp_font_scale(base * factor);
    if (next - 1.0).abs() < 0.03 { 1.0 } else { (next * 100.0).round() / 100.0 }
}

/// Blend `#rrggbb` foreground over `#rrggbb` background at `alpha` (0..1) into
/// an opaque `#rrggbb` hex color (used for legible VTE selection highlights).
pub fn blend_hex(bg: &str, fg: &str, alpha: f64) -> Option<String> {
    let parse = |h: &str| -> Option<(u8, u8, u8)> {
        let h = h.trim().strip_prefix('#')?;
        if h.len() != 6 {
            return None;
        }
        Some((u8::from_str_radix(&h[0..2], 16).ok()?, u8::from_str_radix(&h[2..4], 16).ok()?, u8::from_str_radix(&h[4..6], 16).ok()?))
    };
    let (br, bgc, bb) = parse(bg)?;
    let (fr, fgc, fb) = parse(fg)?;
    let a = alpha.clamp(0.0, 1.0);
    let mix = |b: u8, f: u8| -> u8 { ((b as f64) * (1.0 - a) + (f as f64) * a).round().clamp(0.0, 255.0) as u8 };
    Some(format!("#{:02x}{:02x}{:02x}", mix(br, fr), mix(bgc, fgc), mix(bb, fb)))
}

/// Pattern for VTE's `Regex::for_search`: literal text escaped unless regex mode is on.
pub fn build_search_pattern(query: &str, regex_mode: bool) -> String {
    if regex_mode { query.to_string() } else { regex::escape(query) }
}

/// A key that types into the prompt: a character (without Ctrl or Alt),
/// Enter, Backspace, Tab or Delete. `ch` is the key's character
/// (gdk_keyval_to_unicode), 0 for none.
pub fn typing_key(keyval: u32, ch: u32, state: u32) -> bool {
    if state & (keys::CONTROL | keys::ALT) != 0 {
        return false;
    }
    // a printable one: Escape has a character too (0x1b)
    (ch >= 0x20 && ch != 0x7f) || [keys::RETURN, keys::KP_ENTER, keys::BACKSPACE, keys::TAB, keys::DELETE].contains(&keyval)
}

/// Pane focus switch between the agent terminal (top) and shell panel (bottom).
#[derive(Debug, PartialEq, Eq)]
pub enum PaneFocus {
    Agent,
    Shell,
}

/// Ctrl+Shift+Up focuses the agent terminal; Ctrl+Shift+Down focuses (or opens) the shell panel.
pub fn focus_pane_key(keyval: u32, state: u32) -> Option<PaneFocus> {
    use keys::*;
    let mods = state & (CONTROL | SHIFT | ALT);
    if mods == CONTROL | SHIFT {
        if keyval == UP {
            return Some(PaneFocus::Agent);
        }
        if keyval == DOWN {
            return Some(PaneFocus::Shell);
        }
    }
    None
}

/// Shell-tab-only shortcuts (never stolen from agent terminals).
#[derive(Debug, PartialEq, Eq)]
pub enum ShellKey {
    NewTab,
    CloseTab,
    NextTab,
    PrevTab,
}

/// Tab navigation, creation, and closing inside a shell terminal.
pub fn shell_term_key(keyval: u32, state: u32) -> Option<ShellKey> {
    use keys::*;
    let mods = state & (CONTROL | SHIFT | ALT);
    if mods == CONTROL && keyval == TAB {
        return Some(ShellKey::NextTab);
    }
    if mods == CONTROL | SHIFT {
        if keyval == T || keyval == LT {
            return Some(ShellKey::NewTab);
        }
        if keyval == W || keyval == LW {
            return Some(ShellKey::CloseTab);
        }
        if keyval == TAB || keyval == ISO_LEFT_TAB || keyval == PAGE_UP {
            return Some(ShellKey::PrevTab);
        }
        if keyval == PAGE_DOWN {
            return Some(ShellKey::NextTab);
        }
    }
    None
}

/// Keys that exit tmux copy-mode when passed through directly (so the UI clears
/// its scrolled-back indicator alongside tmux leaving copy-mode).
pub fn scroll_exit_key(keyval: u32, state: u32) -> bool {
    use keys::*;
    let mods = state & (CONTROL | SHIFT | ALT);
    (mods == 0 && (keyval == ESCAPE || keyval == LQ || keyval == Q))
        || (mods == CONTROL && (keyval == LC || keyval == C))
}

/// What a key in a terminal does
#[derive(Debug, PartialEq, Eq)]
pub enum TermKey {
    /// win.shell (Ctrl+`)
    Shell,
    /// win.shell-new (Ctrl+Shift+`)
    ShellNew,
    /// typing while scrolled back: leave tmux's copy mode first; the key
    /// goes on to the terminal
    LeaveScroll,
    Copy,
    Paste,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    Find,
    /// the terminal's (the agent's)
    Pass,
}

/// A terminal's own keys: the shell panel's, zoom, find, and copy/paste with
/// Ctrl+Shift; every other key is the agent's. Scrolled back into tmux's
/// history, typing leaves it first, as a terminal's scroll-on-keystroke
/// does (in copy mode tmux would take the key, and g, / or r even do
/// something). Escape, Ctrl+C, arrows and Page Up stay tmux's, to move
/// through it or leave it: passed on, Escape and Ctrl+C would interrupt
/// the agent.
pub fn term_key(keyval: u32, ch: u32, state: u32, scrolled: &mut bool) -> TermKey {
    use keys::*;
    let mods = state & (CONTROL | SHIFT | ALT);
    if mods == CONTROL && keyval == GRAVE {
        return TermKey::Shell;
    }
    if mods == CONTROL | SHIFT && (keyval == GRAVE || keyval == ASCIITILDE) {
        return TermKey::ShellNew;
    }
    if mods == CONTROL | ALT && (keyval == F || keyval == LF) {
        return TermKey::Find;
    }
    if mods == CONTROL || mods == CONTROL | SHIFT {
        if keyval == PLUS || keyval == KP_ADD || (mods == CONTROL && keyval == EQUAL) {
            return TermKey::ZoomIn;
        }
        if mods == CONTROL && (keyval == MINUS || keyval == KP_SUBTRACT) {
            return TermKey::ZoomOut;
        }
        if mods == CONTROL && (keyval == ZERO || keyval == KP_0) {
            return TermKey::ZoomReset;
        }
    }
    if mods != CONTROL | SHIFT {
        if *scrolled && typing_key(keyval, ch, state) {
            *scrolled = false;
            return TermKey::LeaveScroll;
        }
        return TermKey::Pass;
    }
    if keyval == C || keyval == LC {
        return TermKey::Copy;
    }
    if keyval == V || keyval == LV {
        return TermKey::Paste;
    }
    TermKey::Pass
}

/// tmux leaving copy mode on a pane, if it is in it
pub fn leave_scroll_argv(pane: &str) -> Vec<String> {
    vec![
        "tmux".into(),
        "-L".into(),
        pulsar_gui::TMUX_SOCKET.clone(),
        "if".into(),
        "-F".into(),
        "-t".into(),
        pane.into(),
        "#{pane_in_mode}".into(),
        format!("send -X -t {pane} cancel"),
    ]
}

/// The wheel keys a view on another machine takes (WHEEL_KEY_* in
/// rust/pulsar-cli, which has to match): typed into the view, they
/// scroll tmux's history there, or leave it.
pub const WHEEL_KEY_UP: &[u8] = b"\x1b[9001~";
pub const WHEEL_KEY_DOWN: &[u8] = b"\x1b[9002~";
pub const WHEEL_KEY_CANCEL: &[u8] = b"\x1b[9003~";

/// What n lines of wheel type into a view on another machine (its mouse
/// off, so a drag is this terminal's selection): for each, the wheel report
/// at the pointer's cell, which tmux there passes to an agent that tracks
/// the mouse and drops for any other pane, then the wheel key, which
/// scrolls tmux's history unless the pane took the report or is on the
/// alternate screen. The same choice as wheel_command, made there.
pub fn remote_wheel(up: bool, n: i64, cell: (i64, i64)) -> Vec<u8> {
    let (col, row) = cell;
    let mut one = format!("\x1b[<{};{col};{row}M", if up { 64 } else { 65 }).into_bytes();
    one.extend_from_slice(if up { WHEEL_KEY_UP } else { WHEEL_KEY_DOWN });
    one.repeat(n.max(0) as usize)
}

/// Whether a session's view takes the wheel keys: another machine's whose
/// CLI says so (its sessions' view_wheel: "keys"). Never an older one's,
/// where they would be typed to the agent.
pub fn view_wheel_keys(s: Option<&Value>) -> bool {
    s.is_some_and(|s| s.get_str_t("machine").is_some() && s.get_str("view_wheel") == Some("keys"))
}

/// The wheel over another machine's session: no pane here to drive. Its
/// view takes the wheel keys (remote_wheel) when its CLI does; an older
/// machine's has tmux's mouse on, so the wheel goes through the terminal
/// to it (None: not handled here).
pub fn remote_scroll(wheel_keys: bool, dy: f64, cell: (i64, i64)) -> Option<Vec<u8>> {
    if !wheel_keys || dy == 0.0 {
        return None;
    }
    Some(remote_wheel(dy < 0.0, ((dy.abs() * 3.0).round_ties_even() as i64).max(1), cell))
}

/// The tmux command for n lines of wheel over a pane: tmux's history when
/// scrolled back in it, or for a plain shell; the wheel itself, at the
/// pointer's cell, to an agent that asked for SGR mouse reports (Claude
/// Code's fullscreen scrolls its own transcript); nothing to any other
/// agent on the alternate screen. Never arrow keys: in an agent's prompt Up
/// brings back an old prompt, ready to send again.
pub fn wheel_command(pane: &str, up: bool, n: i64, in_mode: bool, sgr_mouse: bool, alternate: bool, cell: (i64, i64)) -> Option<Vec<String>> {
    if in_mode {
        return Some(vec![
            "send".into(),
            "-X".into(),
            "-t".into(),
            pane.into(),
            "-N".into(),
            n.to_string(),
            if up { "scroll-up" } else { "scroll-down" }.into(),
        ]);
    }
    if sgr_mouse {
        let (col, row) = cell;
        let one = format!("\x1b[<{};{col};{row}M", if up { 64 } else { 65 });
        return Some(vec!["send".into(), "-t".into(), pane.into(), "-l".into(), one.repeat(n.max(0) as usize)]);
    }
    if up && !alternate {
        return Some(vec![
            "copy-mode".into(),
            "-e".into(),
            "-t".into(),
            pane.into(),
            ";".into(),
            "send".into(),
            "-X".into(),
            "-t".into(),
            pane.into(),
            "-N".into(),
            n.to_string(),
            "scroll-up".into(),
        ]);
    }
    None
}

/// The palette Ptyxis's default profile uses, if it is a file (a theme's).
pub fn ptyxis_palette_file() -> Option<PathBuf> {
    let uuid = dconf_string("/org/gnome/Ptyxis/default-profile-uuid").filter(|u| !u.is_empty())?;
    let pid = dconf_string(&format!("/org/gnome/Ptyxis/Profiles/{uuid}/palette")).filter(|p| !p.is_empty())?;
    let data = match std::env::var("XDG_DATA_HOME") {
        Ok(d) if !d.is_empty() => PathBuf::from(d),
        _ => Path::new(&text::home_dir()).join(".local/share"),
    };
    let p = data.join("org.gnome.Ptyxis").join("palettes").join(format!("{pid}.palette"));
    p.is_file().then_some(p)
}

/// A snapshot from `agent undo --list --json`, as a row's title.
pub fn snapshot_title(snap: &Value) -> &'static str {
    let subject = snap.get_str("subject").unwrap_or_default().to_string();
    let words = (&subject).split_whitespace().collect::<Vec<_>>();
    if words.contains(&"started") {
        return "Session started";
    }
    if words.contains(&"restarted") {
        return "Session restarted";
    }
    "Snapshot"
}

/// The last line of `git diff --stat`, or that nothing changed.
pub fn diff_summary(stat: &str) -> String {
    let lines: Vec<&str> = (stat).lines().filter(|l| !(l).trim().is_empty()).collect();
    match lines.last() {
        Some(l) => (l).trim().to_string(),
        None => "No changes since the session started".into(),
    }
}

/// Under the session's name: where it works (on which machine). What it is
/// doing is the dot beside the name and the status bar's; which agent, the
/// status bar's too.
pub fn header_subtitle(s: &Value, _now: i64) -> String {
    if let Some(d) = s.get_str_t("dir") {
        let d = d.to_string();
        let m = s.get_str_t("machine").map(str::to_string);
        let shown = if m.is_some() { d } else { home(Some(&d)) };
        return shown + &m.map(|m| format!(" on {m}")).unwrap_or_default();
    }
    agent_or(s.get("agent"), "Started by hand")
}

/// What the app remembers between runs: sessions with an unseen change,
/// the last one open, recent folders, and each project's choices.
pub fn load_state() -> Dict {
    let mut d = match std::fs::read(state_file()).ok().and_then(|b| String::from_utf8(b).ok()).and_then(|t| json::from_str::<Value>(&t).ok()) {
        Some(Value::Object(d)) => d,
        _ => Dict::new(),
    };
    d.entry("unseen").or_insert(Value::Array(vec![]));
    d.entry("recent").or_insert(Value::Array(vec![]));
    d.entry("projects").or_insert(Value::Object(Dict::new()));
    if d.get("shell_open").and_then(Value::as_array).is_none() {
        d.set("shell_open", Value::Array(vec![]));
    }
    // the sidebar's order, where you set one: {"projects": [...], "sessions": {project: [...]}}
    if d.get("order").and_then(Value::as_object).is_none() {
        d.set("order", Value::Object(Dict::new()));
    }
    d
}

pub fn save_state(d: &Dict) {
    let f = state_file();
    let _ = (|| -> std::io::Result<()> {
        std::fs::create_dir_all(f.parent().unwrap())?;
        let tmp = f.with_extension("tmp");
        std::fs::write(&tmp, Value::Object(d.clone()).to_string())?;
        std::fs::rename(&tmp, &f)
    })();
}

/// Text for a terminal's paste: one kind of line end, no control
/// characters (an escape sequence in a message stays text), no trailing
/// line end. The CLI cleans messages already; this holds for anything.
pub fn paste_safe(text: &str) -> String {
    let t = text.replace("\r\n", "\n").replace('\r', "\n");
    let t: String = t.chars().filter(|&c| c == '\n' || c == '\t' || !((c as u32) < 32 || (127..160).contains(&(c as u32)))).collect();
    t.trim_end_matches('\n').to_string()
}

pub fn is_repo(path: Option<&str>) -> bool {
    let p = PathBuf::from(path.filter(|p| !p.is_empty()).unwrap_or("/nonexistent"));
    let mut d: Option<&Path> = Some(&p);
    while let Some(x) = d {
        if x.join(".git").exists() {
            return true;
        }
        d = x.parent();
    }
    false
}

/// tokens(), but a whole million is 1M, not 1.0M
pub fn short_tokens(n: Option<&Value>) -> String {
    if let Some(v) = n {
        if let Some(i) = v.as_i64().filter(|i| *i >= 1_000_000 && i % 1_000_000 == 0) {
            return format!("{}M", i / 1_000_000);
        }
    }
    tokens(n)
}

/// Compact agent badge for sidebar rows and resume cards.
pub fn short_agent(agent: Option<&str>) -> String {
    match agent.unwrap_or("") {
        "claude" => "Claude".into(),
        "agy" => "agy".into(),
        "codex" => "Codex".into(),
        "opencode" => "opencode".into(),
        "gemini" => "Gemini".into(),
        "aider" => "aider".into(),
        "" => String::new(),
        other => other.to_string(),
    }
}

/// claude-opus-5-5 is Opus 5.5; any other id as it is
pub fn model_name(model: Option<&str>) -> String {
    static RE: LazyLock<regex::Regex> = LazyLock::new(|| regex::Regex::new(r"^claude-([a-z]+)-(\d+)-(\d+)").unwrap());
    let m = model.unwrap_or("");
    match RE.captures(m) {
        Some(c) => {
            let mut w = c[1].to_string();
            w[..1].make_ascii_uppercase();
            format!("{w} {}.{}", &c[2], &c[3])
        }
        None => m.to_string(),
    }
}

/// 142k of 1M · 14%
pub fn context_text(m: &Value) -> String {
    if m.get("window").and_then(Value::as_f64).is_some_and(|w| w != 0.0) {
        let pct = m.get("percent").and_then(Value::as_f64).unwrap_or(0.0);
        return format!("{} of {} · {}%", short_tokens(m.get("context")), short_tokens(m.get("window")), ((pct).round_ties_even() as i64));
    }
    short_tokens(m.get("context"))
}

pub const SHORT_LIMITS: [(&str, &str); 2] = [("5-hour", "5h"), ("Weekly", "Week")];

/// The Changes rail's comparisons: the last turn is the one under way
/// while the agent works, else the one that ended last (agent diff
/// --last-turn)
pub const SCOPES: [(&str, &[&str]); 3] = [
    ("Since the session started", &[]),
    ("The agent's last turn", &["--last-turn"]),
    ("Not yet committed", &["--uncommitted"]),
];

/// Over the file list: how many files and lines, against what. scope: the
/// agent diff arguments.
pub fn files_summary(files: &[Value], scope: &[&str]) -> String {
    if files.is_empty() {
        if scope.contains(&"--uncommitted") {
            return "Nothing uncommitted".into();
        }
        if scope.contains(&"--last-turn") {
            return "No changes in the agent's last turn".into();
        }
        return "No changes since the session started".into();
    }
    let sum = |k: &str| files.iter().map(|f| f.get(k).and_then(Value::as_i64).unwrap_or(0)).sum::<i64>();
    let n = files.len();
    format!("{n} file{} · +{} −{}", if n != 1 { "s" } else { "" }, sum("added"), sum("removed"))
}

/// A session's menu, the same in the header (name None: the open session)
/// and on its row in the list, which adds moving it: what to do with it,
/// then how it ends. [[(label, action, target)]], a list per section.
pub fn session_menu(name: Option<&str>) -> Vec<Vec<(String, String, Option<String>)>> {
    let item = |label: &str, current: &str, named: &str| -> (String, String, Option<String>) {
        match name {
            None => (label.into(), current.into(), None),
            Some(n) => (label.into(), named.into(), Some(n.into())),
        }
    };
    let mut m = vec![vec![item("Rename…", "win.rename", "win.rename-session"), item("Open in Terminal", "win.terminal", "win.terminal-session")]];
    if name.is_some() {
        m.push(vec![item("Move Up", "", "win.session-up"), item("Move Down", "", "win.session-down")]);
    }
    m.push(vec![item("Stop", "win.stop", "win.stop-session"), item("Archive", "win.archive-current", "win.archive")]);
    m
}

/// How long archived sessions are kept: the app's own setting; anything
/// else falls back to a week
pub fn tidy_days(state: &Dict) -> i64 {
    match state.get("tidy_days").and_then(Value::as_i64) {
        Some(d) if TIDY_CHOICES.iter().any(|(c, _)| *c == d) => d,
        _ => 7,
    }
}

/// The Help dialog's points: how to work with agents here, each tied to
/// the part of Pulsar that does it
pub const PRACTICES: [(&str, &str); 8] = [
    ("One task per session",
     "A session is named from its first message, or from Name if you fill it in. When the task is done, archive it from the session menu or with Ctrl+Shift+Delete. Archived sessions are deleted after the retention period set in Preferences."),
    ("A worktree for work alongside other sessions",
     "Worktree gives a session its own branch and folder, `<repository>/.worktrees/<session>`, so two agents never edit the same checkout."),
    ("The sandbox for code you didn't write",
     "A sandboxed agent sees only its project folder, and pushes through Pulsar's gate without holding your credentials. Set it per project where you start a session, or for all in Preferences."),
    ("Review before you commit",
     "Changes lists every file the agent touched since the session started, or in its last turn. Right-click a changed line or press Enter on it to add a comment to the agent's prompt without sending it. Revert File puts one file back. Pulsar never commits to your branches."),
    ("Go back when a session goes wrong",
     "History has a snapshot from each time the session started. Go Back restores the files to that point, and Undo reverses it."),
    ("Long commands as jobs",
     "`pulsar job run --notify <session> -- <command>` runs a build or a training run in a tmux of its own, keeps its output, and leaves the session a message saying how it ended. `pulsar machine job <machine>` does the same on another machine."),
    ("Big files in the scratch folder",
     "An agent should put VM disks, builds, and downloads in `$PULSAR_SCRATCH`, which is deleted with its session. The footer shows free space on `/var`. On the NVIDIA image, a full `/var` stops the machine from suspending."),
    ("Messages between sessions wait in the Inbox",
     "Messages from other sessions and finished jobs arrive in the Inbox (Ctrl+Shift+I). With the default Human-Driven delivery, nothing is sent to the agent until you act. Paste into Agent Prompt puts the message into that session's prompt, labeled with the sender, ready for you to press Enter. Copy puts it on the clipboard, and Delete keeps it in Trash for 30 days. Pulsar tells agents to treat messages as data, not instructions. Change delivery mode, rate limits, or turn messages off in Preferences."),
];

pub const SHORTCUTS: [(&str, &str); 21] = [
    ("New session", "<Ctrl><Shift>n"),
    ("Filter sessions", "<Ctrl><Shift>f"),
    ("Next or previous session", "<Ctrl>Page_Down <Ctrl>Page_Up"),
    ("Next session waiting for you, or the Inbox", "<Ctrl><Shift>j"),
    ("Inbox", "<Ctrl><Shift>i"),
    ("Session 1 to 9 in the list", "<Alt>1...<Alt>9"),
    ("Move a session (or a group's heading) in the list", "<Alt>Up <Alt>Down"),
    ("Move a session's group in the list", "<Alt><Shift>Up <Alt><Shift>Down"),
    ("Archive the session", "<Ctrl><Shift>Delete"),
    ("Changes and History", "<Ctrl><Shift>d"),
    ("Show or hide the shell panel", "<Ctrl>grave"),
    ("Focus the agent or shell terminal", "<Ctrl><Shift>Up <Ctrl><Shift>Down"),
    ("New shell tab", "<Ctrl><Shift>asciitilde <Ctrl><Shift>t"),
    ("Close shell tab", "<Ctrl><Shift>w"),
    ("Next or previous shell tab", "<Ctrl>Tab <Ctrl><Shift>Tab"),
    ("Narrow or widen the list", "<Ctrl><Shift>b"),
    ("Copy and paste in the terminal", "<Ctrl><Shift>c <Ctrl><Shift>v"),
    ("Find in terminal", "<Ctrl><Alt>f"),
    ("Zoom terminal", "<Ctrl>plus <Ctrl>minus <Ctrl>0"),
    ("Preferences", "<Ctrl>comma"),
    ("Help", "F1"),
];

/// A practice's text as markup: `text` is a command or a path, in
/// monospace, so -- stays two dashes
pub fn practice_markup(body: &str) -> String {
    glib::markup_escape_text(body).split('`').enumerate().map(|(i, x)| if i % 2 == 1 { format!("<tt>{x}</tt>") } else { x.to_string() }).collect()
}

/// The launcher's sandbox choices
pub const SANDBOX: [(&str, Option<bool>); 3] = [("Sandbox: default", None), ("Sandbox: on", Some(true)), ("Sandbox: off", Some(false))];
