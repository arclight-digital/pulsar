//! tests/agents-app.bats' tests of what the Agents app decides, by name,
//! with the same inputs and answers, over the port's plain-data side
//! (logic.rs, model.rs). Where the bats test drove a widget, the part it
//! asserts that isn't a widget's is here; the widgets themselves were
//! compared side by side with the original (see the commit).

use pulsar_gui::json::{D, J};
use pulsar_agents::logic::{self, keys, TermKey};
use pulsar_agents::model::{self, Eff, InboxModel, Poll, TermSize, Wheel, WheelEff};
use pulsar_gui::json::{self, Dict, Value};
use pulsar_gui::session_meter;

fn v(s: &str) -> Value {
    json::from_str::<Value>(s).unwrap_or_else(|_| panic!("bad fixture {s}"))
}

fn tmp(name: &str) -> std::path::PathBuf {
    let t = std::env::temp_dir().join(format!("pulsar-agents-{name}.{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&t);
    std::fs::create_dir_all(&t).unwrap();
    t
}

#[test]
fn the_terminal_takes_the_themes_ptyxis_palette_the_variant_that_matches_the_desktops_style() {
    let t = tmp("pal");
    let pal = t.join("t.palette");
    let mut s = String::from("[Palette]\nName=T\n\n[Light]\nForeground=#111111\nBackground=#eeeeee\nCursor=#0000ff\n");
    for i in 0..16 {
        s += &format!("Color{i}=#0000{i:02}\n");
    }
    s += "\n[Dark]\nForeground=#eeeeee\nBackground=#111111\n";
    for i in 0..16 {
        s += &format!("Color{i}=#ff00{i:02}\n");
    }
    std::fs::write(&pal, s).unwrap();
    let broken = t.join("t.palette.broken");
    std::fs::write(&broken, "[Palette]\nName=Only light\n\n[Light]\nForeground=#111111\nBackground=#eeeeee\n").unwrap();
    let (fg, bg, cur, colors) = logic::terminal_palette(&pal, true).unwrap();
    assert_eq!((fg.as_str(), bg.as_str(), cur, colors.len(), colors[15].as_str()), ("#eeeeee", "#111111", None, 16, "#ff0015"));
    let (fg, bg, cur, colors) = logic::terminal_palette(&pal, false).unwrap();
    assert_eq!((fg.as_str(), bg.as_str(), cur.as_deref(), colors[1].as_str()), ("#111111", "#eeeeee", Some("#0000ff"), "#000001"));
    assert_eq!(logic::terminal_palette(&broken, true), None);
    assert_eq!(logic::terminal_palette(&t.join("none"), true), None);
    let _ = std::fs::remove_dir_all(&t);
}

#[test]
fn snapshots_read_as_the_sessions_start_or_a_restart_a_diffs_summary_is_gits_last_stat_line() {
    let titles: Vec<&str> = [
        r#"{"subject": "pulsar: work started 2026-11-18 16:31"}"#,
        r#"{"subject": "pulsar: work restarted 2026-11-18 17:06"}"#,
        r#"{"subject": "pulsar: started-by-hand restarted 2026-11-18 17:06"}"#,
        "{}",
    ]
    .iter()
    .map(|s| logic::snapshot_title(&v(s)))
    .collect();
    assert_eq!(titles, ["Session started", "Session restarted", "Session restarted", "Snapshot"]);
    assert_eq!(logic::diff_summary(" a.py | 2 +-\n 1 file changed, 1 insertion(+), 1 deletion(-)\n"), "1 file changed, 1 insertion(+), 1 deletion(-)");
    assert_eq!(logic::diff_summary(""), "No changes since the session started");
}

#[test]
fn the_changes_summary_counts_files_and_lines_and_says_what_it_compares_with_when_there_are_none() {
    let files = [v(r#"{"path": "a", "added": 2, "removed": 1}"#), v(r#"{"path": "b", "added": null, "removed": null}"#)];
    assert_eq!(logic::files_summary(&files, &[]), "2 files · +2 −1");
    assert_eq!(logic::files_summary(&[v(r#"{"path": "a", "added": 1, "removed": 0}"#)], &["--uncommitted"]), "1 file · +1 −0");
    assert_eq!(logic::files_summary(&[], &[]), "No changes since the session started");
    assert_eq!(logic::files_summary(&[], &["--uncommitted"]), "Nothing uncommitted");
    assert_eq!(logic::files_summary(&[], &["--last-turn"]), "No changes in the agent's last turn");
    let scopes: Vec<String> = logic::SCOPES.iter().map(|s| if s.1.is_empty() { "-".into() } else { s.1.join(",") }).collect();
    assert_eq!(scopes.join(" "), "- --last-turn --uncommitted");
}

#[test]
fn preferences_how_long_archived_sessions_are_kept_is_the_apps_own_anything_else_falls_back_to_a_week() {
    let got: Vec<i64> = ["1", "30", "0", "5", "\"x\"", "null"]
        .iter()
        .map(|x| {
            let mut d = Dict::new();
            if *x != "null" {
                d.set("tidy_days", v(x));
            }
            logic::tidy_days(&d)
        })
        .collect();
    assert_eq!(got, [1, 30, 0, 7, 7, 7]);
}

/// What the dialog reads from agent settings and what its rows say; the
/// rows' handlers were compared side by side.
#[test]
fn preferences_delivery_is_human_driven_or_automatic_read_from_agent_settings_and_saved_through_the_cli_its_subtitle_saying_what_it_does_announce_new_sessions_likewise() {
    let s = model::settings_loaded(
        true,
        r#"{"installed": ["claude"], "default": "claude", "sandbox": "off", "push": "off", "messages": "on", "message_cap": 10, "delivery": "automatic", "announce": "on"}"#,
    )
    .unwrap();
    assert_eq!((s.delivery, logic::DELIVERY_CHOICES[s.delivery].2, s.announce), (1, "A message goes in when the agent finishes its turn", true));
    assert_eq!(logic::DELIVERY_CHOICES[0].2, "A message waits in the Inbox until you paste it in");
    assert_eq!((logic::DELIVERY_CHOICES[0].0, logic::DELIVERY_CHOICES[1].0), ("human", "automatic"));
    let s = model::settings_loaded(true, r#"{"installed": [], "messages": "off", "delivery": "bogus"}"#).unwrap();
    // Delivery and Announce show only while messages are on
    assert_eq!((s.delivery, s.messages), (0, false));
    assert_eq!(model::settings_loaded(false, "{}"), None);
}

#[test]
fn the_status_bar_names_claudes_model_the_way_people_say_it_and_a_whole_million_as_1m() {
    assert_eq!(
        format!("{} | {} | {} | {}", logic::model_name(Some("claude-opus-5-5")), logic::model_name(Some("claude-fable-5-2")), logic::model_name(Some("gpt-5.1-codex")), logic::model_name(None)),
        "Opus 5.5 | Fable 5.2 | gpt-5.1-codex | "
    );
    let st = |n: i64| logic::short_tokens(Some(&Value::from(n)));
    assert_eq!(format!("{} {} {}", st(1_000_000), st(1_500_000), st(272000)), "1M 1.5M 272k");
    assert_eq!(
        format!("{} | {}", logic::context_text(&v(r#"{"context": 142310, "window": 1000000, "percent": 14.231}"#)), logic::context_text(&v(r#"{"context": 42000}"#))),
        "142k of 1M · 14% | 42k"
    );
}

// ---- connecting: the window's poll, without its window ----
struct Harness {
    poll: Poll,
    front: bool,
    state: Dict,
    runs: Vec<Vec<String>>,
    said: Vec<Option<String>>,
}

impl Harness {
    fn new() -> Harness {
        let mut poll = Poll::default();
        poll.machines = vec!["t".into()];
        Harness { poll, front: true, state: Dict::new(), runs: vec![], said: vec![] }
    }
    fn effs(&mut self, effs: Vec<Eff>) {
        for e in effs {
            match e {
                Eff::Machines(a) => self.runs.push(a[1..].to_vec()),
                Eff::ListSessions => self.runs.push(vec!["agent".into(), "sessions".into(), "--json".into()]),
                Eff::KeyToast(m) => self.said.push(Some(model::key_toast_title(&m))),
                Eff::Dismiss(m) => {
                    self.poll.key_toasts.remove(&m);
                }
                Eff::IdleRefresh => self.refresh(),
                Eff::Remember(seen) => self.state.set("machines_seen", Value::Object(seen)),
                Eff::Apply => {}
            }
        }
    }
    fn refresh(&mut self) {
        let e = self.poll.refresh(self.front);
        self.effs(e);
    }
    fn fronted(&mut self) {
        if self.front {
            let e = self.poll.reconnect(self.front);
            self.effs(e);
        }
    }
    fn set_locked(&mut self, l: bool) {
        let e = self.poll.set_locked(l, self.front);
        self.effs(e);
    }
    fn retry(&mut self, m: &str) {
        self.poll.retry(Some(m));
        self.said.push(Some("Checking…".into()));
        self.said.push(None);
        self.refresh();
    }
    fn answer(&mut self, r: &str) {
        let out = format!(r#"{{"machines": [{{"name": "t", {r}}}], "sessions": []}}"#);
        self.listed(&out);
    }
    fn listed(&mut self, out: &str) {
        let st = self.state.clone();
        let e = self.poll.remote_listed(true, out, self.front, &st, 1000);
        self.effs(e);
    }
    fn polls(&mut self) -> Vec<String> {
        let out = self.runs.iter().filter(|a| a[0] == "machine").map(|a| a.join(" ")).collect();
        self.runs.clear();
        out
    }
}

#[test]
fn connecting_only_with_the_window_in_front_and_the_screen_unlocked_otherwise_an_open_connection_or_none() {
    let mut w = Harness::new();
    w.front = false;
    w.refresh();
    assert_eq!(w.polls(), ["machine --no-connect sessions --json"]);
    w.answer(r#""ok": false, "why": "closed""#);
    assert!(w.polls().is_empty());
    w.front = true;
    w.fronted();
    assert_eq!(w.polls(), ["machine sessions --json"]);
    w.answer(r#""ok": false, "why": "unreachable""#);
    w.poll.locked = true;
    w.poll.ticks = 0;
    w.refresh();
    assert_eq!(w.polls(), ["machine --no-connect sessions --json"]);
    w.answer(r#""ok": false, "why": "closed""#);
    w.set_locked(false);
    assert_eq!(w.polls(), ["machine sessions --json"]);
    w.answer(r#""ok": true"#);
    w.fronted();
    assert!(w.polls().is_empty());
    w.front = false;
    w.poll.ticks = 0;
    w.refresh();
    w.front = true;
    w.polls();
    w.answer(r#""ok": false, "why": "closed""#);
    assert_eq!(w.polls(), ["machine sessions --json"]);
}

#[test]
fn connecting_a_refused_key_isnt_asked_for_again_the_windows_focus_coming_back_included_until_try_again() {
    let mut w = Harness::new();
    w.refresh();
    w.polls();
    w.fronted();
    w.retry("t");
    assert!(w.polls().is_empty(), "asked twice at once");
    w.answer(r#""ok": false, "why": "refused""#);
    assert_eq!(w.poll.held.iter().cloned().collect::<Vec<_>>(), ["t"]);
    assert_eq!(w.said.last().unwrap().as_deref(), Some("t didn&apos;t get your SSH key"));
    w.fronted();
    assert!(w.polls().is_empty(), "asked on focus");
    w.set_locked(false);
    assert!(w.polls().is_empty(), "asked on unlock");
    w.poll.ticks = 0;
    w.refresh();
    assert_eq!(w.polls(), ["machine sessions --json --hold t"]);
    w.answer(r#""ok": false, "why": "closed""#);
    let why = w.poll.remote.as_ref().unwrap().get("machines").unwrap().as_array().unwrap()[0].get_str("why").map(String::from);
    assert_eq!((why.as_deref(), w.poll.held.len()), (Some("refused"), 1));
    w.retry("t");
    w.refresh();
    assert_eq!(w.polls(), ["machine sessions --json"]);
    w.answer(r#""ok": false, "why": "refused""#);
    w.poll.ticks = 0;
    w.refresh();
    w.retry("t");
    assert_eq!(w.poll.held.iter().cloned().collect::<Vec<_>>(), ["t"], "Try Again during a try cleared the hold");
    w.answer(r#""ok": true"#);
    assert!(w.poll.held.is_empty());
}

#[test]
fn connecting_the_offline_page_says_which_it_is_a_machine_with_no_sessions_kept_gets_a_toast_instead() {
    let mut w = Harness::new();
    w.state = v(r#"{"machines_seen": {"t": {"sessions": [{"name": "s"}]}}}"#).as_object().unwrap().clone();
    assert!(!w.poll.key_toast("t", &w.state));
    let page = |why: &str| {
        let (t, d) = model::offline_page(&v(&format!(r#"{{"name": "s@t", "real_name": "s", "machine": "t", "state": "offline", "offline": "{why}"}}"#)), 1000);
        format!("{t} / {}", d.unwrap_or_default())
    };
    let a = page("closed");
    assert!(a.starts_with("Not connected to t / ") && a.ends_with("when this window is in front."), "{a}");
    let b = page("refused");
    assert!(b.starts_with("t didn't get your SSH key / ") && b.ends_with("won't ask again until you click Try Again."), "{b}");
    let c = page("unreachable");
    assert!(c.starts_with("t isn't answering / ") && c.ends_with("another network."), "{c}");
    // it answered with an error: that error, as text, and not "asleep"
    let (title, d) = model::offline_page(&v(r#"{"machine": "t", "state": "offline", "offline": "failed", "offline_error": "fatal: <x> & y"}"#), 1000);
    assert_eq!((title.as_str(), d.unwrap().as_str()), ("t couldn't list its sessions", "It answered with an error: fatal: &lt;x&gt; &amp; y"));
    // a remote session's terminal ended: the listing it asks for is this
    // poll's first, which asks the other machines too (tick 1 of 3)
    w.poll.ticks = 2;
    w.poll.remote_exited();
    w.refresh();
    assert_eq!(w.poll.ticks, 1);
}

#[test]
fn connecting_a_full_connection_keeps_the_machines_sessions_as_they_last_were_not_offline() {
    let mut w = Harness::new();
    w.refresh();
    w.listed(r#"{"machines": [{"name": "t", "ok": true}], "sessions": [{"name": "s", "machine": "t", "state": "running"}]}"#);
    let look = |w: &Harness| {
        let r = w.poll.remote.as_ref().unwrap();
        let ok = r.get("machines").unwrap().as_array().unwrap()[0].get("ok").cloned().unwrap();
        let names: Vec<String> = r.get("sessions").unwrap().as_array().unwrap().iter().map(|s| s.get_str("name").unwrap_or_default().to_string()).collect();
        (ok, names)
    };
    w.answer(r#""ok": false, "why": "full""#);
    assert_eq!(look(&w), (Value::Bool(true), vec!["s".to_string()]));
    w.answer(r#""ok": false, "why": "full""#);
    assert_eq!(look(&w), (Value::Bool(true), vec!["s".to_string()]));
    w.poll.remote = None;
    w.answer(r#""ok": false, "why": "full""#);
    assert_eq!(look(&w), (Value::Bool(false), vec![]));
    assert_eq!(pulsar_gui::session_status(&v(r#"{"state": "offline", "offline": "full", "machine": "t"}"#), 1, false), "The connection to t is full");
    assert_eq!(model::offline_page(&v(r#"{"name": "s@t", "machine": "t", "state": "offline", "offline": "full"}"#), 1000).0, "The connection to t is full");
}

#[test]
fn the_app_typing_while_scrolled_back_leaves_scrollback_once_modifiers_escape_ctrl_c_and_arrows_stay_tmuxs() {
    // (keyval, its character as gdk_keyval_to_unicode gives it, modifiers)
    let ks = [(0xffe1, 0, 0), (0xff1b, 0x1b, 0), (keys::UP, 0, 0), (0xff55, 0, 0), (keys::LC, 0x63, keys::CONTROL)];
    let mut scrolled = true;
    let mut sent: Vec<Vec<String>> = vec![];
    let press = |k: (u32, u32, u32), scrolled: &mut bool, sent: &mut Vec<Vec<String>>| {
        if logic::term_key(k.0, k.1, k.2, scrolled) == TermKey::LeaveScroll {
            // the window's pane: known, %3
            sent.push(logic::leave_scroll_argv("%3"));
        }
    };
    for k in ks {
        press(k, &mut scrolled, &mut sent);
    }
    assert_eq!((sent.len(), scrolled), (0, true));
    press((0x61, 0x61, 0), &mut scrolled, &mut sent);
    assert_eq!((sent.len(), scrolled, sent[0][sent[0].len() - 3..].join(" ")), (1, false, "%3 #{pane_in_mode} send -X -t %3 cancel".to_string()));
    press((0x62, 0x62, 0), &mut scrolled, &mut sent);
    assert_eq!(sent.len(), 1);
}

/// The keys half of the test: Ctrl+` and Ctrl+Shift+` (asciitilde) in a
/// terminal are the panel's, not the agent's. (The tabs closing and the
/// panel hiding were compared side by side.)
#[test]
fn the_shell_panel_exit_closes_its_tab_the_last_one_gone_hides_the_panel_archiving_ends_a_sessions_shells_ctrl_and_ctrl_shift() {
    let mut scrolled = false;
    assert_eq!(logic::term_key(keys::GRAVE, 0x60, keys::CONTROL, &mut scrolled), TermKey::Shell);
    assert_eq!(logic::term_key(keys::ASCIITILDE, 0x7e, keys::CONTROL | keys::SHIFT, &mut scrolled), TermKey::ShellNew);
    assert_eq!(logic::term_key(keys::GRAVE, 0x60, keys::CONTROL | keys::SHIFT, &mut scrolled), TermKey::ShellNew);
    // a terminal's own copy and paste, with Ctrl+Shift; the rest the agent's
    assert_eq!(logic::term_key(keys::C, 0x43, keys::CONTROL | keys::SHIFT, &mut scrolled), TermKey::Copy);
    assert_eq!(logic::term_key(keys::V, 0x56, keys::CONTROL | keys::SHIFT, &mut scrolled), TermKey::Paste);
    assert_eq!(logic::term_key(keys::LC, 0x63, keys::CONTROL, &mut scrolled), TermKey::Pass);
}

#[test]
fn the_launcher_a_name_typed_before_start_is_the_sessions_title_and_its_name_is_made_from_it() {
    let taken: std::collections::HashSet<String> = ["login-fix".to_string()].into();
    let (name, title) = model::launch_name("  Login   fix ", "Fix the flaky login test", &taken, "/tmp");
    assert_eq!((name.as_str(), title.as_deref()), ("login-fix-2", Some("Login fix")));
    let (name, title) = model::launch_name("", "Fix the flaky login test", &taken, "/tmp");
    assert_eq!((name.as_str(), title.as_deref()), ("fix-the-flaky-login", Some("Fix the flaky login test")));
}

#[test]
fn the_apps_wheel_tmuxs_history_when_scrolled_back_or_in_a_shell_the_wheel_itself_at_the_pointer_to_an_agent_that_asked_for_sgr_mouse_else_nothing_never_arrow_keys() {
    let w = logic::wheel_command;
    let s = |x: &[&str]| x.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(w("%1", true, 3, true, true, true, (5, 7)), Some(s(&["send", "-X", "-t", "%1", "-N", "3", "scroll-up"])));
    assert_eq!(w("%1", false, 2, true, false, false, (1, 1)), Some(s(&["send", "-X", "-t", "%1", "-N", "2", "scroll-down"])));
    assert_eq!(w("%1", true, 2, false, true, true, (5, 7)), Some(s(&["send", "-t", "%1", "-l", "\x1b[<64;5;7M\x1b[<64;5;7M"])));
    assert_eq!(w("%1", false, 1, false, true, true, (5, 7)), Some(s(&["send", "-t", "%1", "-l", "\x1b[<65;5;7M"])));
    assert_eq!(w("%1", true, 3, false, false, false, (1, 1)), Some(s(&["copy-mode", "-e", "-t", "%1", ";", "send", "-X", "-t", "%1", "-N", "3", "scroll-up"])));
    assert_eq!((w("%1", true, 3, false, false, true, (1, 1)), w("%1", false, 3, false, false, false, (1, 1))), (None, None));
}

#[test]
fn a_hidden_view_of_another_machines_session_stops_counting_toward_its_size_there_marked_once_per_change_by_its_tag() {
    let tag = format!("{}v2", *logic::VIEW_TAG);
    assert!(model::spawn_env(None, false).iter().all(|e| !e.contains("TAG")));
    let names: Vec<String> = model::spawn_env(Some(&tag), false).iter().filter(|e| e.contains("TAG")).map(|e| e.split('=').next().unwrap().to_string()).collect();
    assert_eq!(names, ["PULSAR_AGENT_VIEW_TAG"]);
    let term = |machine: Option<&str>, tag: Option<&str>| TermSize {
        machine: machine.map(String::from),
        shown: false,
        dead: false,
        tag: tag.map(String::from),
        sized: false,
        view_sent: "shown".into(),
        tty: if machine.is_none() { Some("/dev/pts/9".into()) } else { None },
    };
    let mut ts = vec![term(None, None), term(Some("talos"), Some(&tag))];
    ts[1].sized = true;
    // b on screen, as it started: nothing to say
    ts[1].shown = true;
    let mut calls = model::sizes(&mut ts);
    assert_eq!(calls.iter().filter(|c| c[0] != "tmux").count(), 0);
    ts[0].shown = true;
    ts[1].shown = false;
    calls.extend(model::sizes(&mut ts));
    calls.extend(model::sizes(&mut ts));
    let remote: Vec<&Vec<String>> = calls.iter().filter(|c| c[0] != "tmux").collect();
    assert_eq!(remote.len(), 1);
    assert_eq!(remote[0][1..], ["machine", "--no-connect", "exec", "talos", "--", "agent", "sizes", "--view", &tag, "hidden"]);
    ts[0].shown = false;
    ts[1].shown = true;
    calls.extend(model::sizes(&mut ts));
    let last: Vec<&str> = calls.iter().filter(|c| c[0] != "tmux").map(|c| c.last().unwrap().as_str()).collect();
    assert_eq!(last, ["hidden", "shown"]);
    // the local one is still marked here, by its tty, never through a machine
    let tm: Vec<&Vec<String>> = calls.iter().filter(|c| c[0] == "tmux").collect();
    assert!(!tm.is_empty() && tm.iter().all(|c| c[..3] == ["tmux", "-L", "pulsar-agents"]));
    assert!(!logic::VIEW_TAG.is_empty() && logic::VIEW_TAG.chars().all(|c| c.is_ascii_alphanumeric()));
}

#[test]
fn the_status_bar_the_account_the_agent_signs_in_with_the_folders_ports_and_the_scratch_folder_once_it_holds_something_or_the_disk_is_tight() {
    // what the bar's scratch segment says, from the disk panel's numbers
    assert_eq!(
        model::scratch_tip(3_100_000_000.0, Some(80e9), Some(17e9)).unwrap(),
        "This session's scratch folder holds 3.1 GB. 80 GB free on the disk agents write to. Click for what's taking space."
    );
    assert_eq!(
        model::scratch_tip(5_000_000.0, Some(12e9), Some(17e9)).unwrap(),
        "This session's scratch folder holds 5.0 MB. 12 GB free on the disk agents write to, less than suspend needs. Click for what's taking space."
    );
    assert_eq!(pulsar_gui::disk_level(Some(12e9), Some(17e9)), "critical");
    assert!(5_000_000.0 < logic::SCRATCH_SHOWN && 3_100_000_000.0 >= logic::SCRATCH_SHOWN);
}

#[test]
fn the_status_bar_what_the_agent_may_do_without_asking_in_a_few_words_the_warning_color_when_it_never_asks() {
    let ml = |a: &str, m: &str| pulsar_gui::mode_label(Some(a), Some(&v(m))).map(|x| (x.0, x.1));
    assert_eq!(ml("claude", "\"default\""), Some(("Asks first".into(), false)));
    assert_eq!(ml("claude", "\"bypassPermissions\""), Some(("Never asks".into(), true)));
    assert_eq!(ml("claude", "\"newMode\""), Some(("newMode".into(), false)));
    assert_eq!(ml("codex", r#"{"approval": "on-request", "sandbox": "workspace-write"}"#), Some(("Asks if needed · project only".into(), false)));
    assert_eq!(ml("codex", r#"{"approval": null, "sandbox": "danger-full-access"}"#), Some(("full access".into(), true)));
    assert_eq!((ml("agy", "\"auto\""), ml("claude", "null"), ml("codex", r#"{"approval": null, "sandbox": null}"#)), (None, None, None));
    let m = session_meter(&v(r#"{"agent": "claude", "usage": {"context": 5, "model": "claude-opus-5-5", "mode": "plan"}}"#)).unwrap();
    assert_eq!(m.get_str("mode"), Some("plan"));
    let full = pulsar_gui::mode_label(Some("claude"), Some(&v("\"acceptEdits\""))).unwrap();
    assert_eq!((full.0.as_str(), full.1, full.2.as_str()), ("Edits without asking", false, "Claude Code's permission mode: acceptEdits"));
}

#[test]
fn the_status_bar_holds_what_fits_each_segment_whole_the_least_needed_give_way_first_and_come_back_with_room() {
    // the segments, in the order they give way, and their widths
    let order = model::optional_order(false);
    assert_eq!(order, ["scratch", "branch", "mode", "account", "ports"]);
    let wid = [90, 120, 110, 150, 40];
    let rest = 400; // what isn't optional
    let full = rest + wid.iter().sum::<i32>();
    let at = |room: i32| -> Vec<&str> {
        let segs: Vec<(bool, i32)> = wid.iter().map(|w| (true, *w)).collect();
        model::fit(room, rest, &segs).iter().zip(order.iter()).filter(|(on, _)| **on).map(|(_, n)| *n).collect()
    };
    assert_eq!(at(full + 50), ["scratch", "branch", "mode", "account", "ports"]);
    assert_eq!(at(full - wid[0]), ["branch", "mode", "account", "ports"]);
    assert_eq!(at(full - wid[0] - wid[1]), ["mode", "account", "ports"]);
    assert!(at(200).is_empty());
    assert_eq!(at(full + 50).len(), 5);
    // a low disk: its scratch folder is the last to go
    assert_eq!(*model::optional_order(true).last().unwrap(), "scratch");
}

#[test]
fn one_session_listing_at_a_time_a_poll_during_one_asks_again_once_after_it() {
    let mut p = Poll::default();
    let mut asked = 0;
    for _ in 0..3 {
        asked += p.refresh(true).iter().filter(|e| **e == Eff::ListSessions).count();
    }
    assert_eq!(asked, 1);
    let again = p.listed();
    assert!(again);
    asked += p.refresh(true).iter().filter(|e| **e == Eff::ListSessions).count();
    assert_eq!(asked, 2);
    assert!(!p.listed());
}

#[test]
fn the_wheel_a_burst_of_events_is_one_question_to_tmux_and_the_lines_they_add_up_to_in_one_command() {
    let mut t = Wheel { pane: Some("%1".into()), ..Default::default() };
    let mut asked = vec![];
    for _ in 0..5 {
        let (_, e) = t.scroll(-1.0, 100.0, || Some("/dev/pts/9".into()));
        asked.extend(e.into_iter().filter_map(|x| if let WheelEff::AskWheel { pane, .. } = x { Some(pane) } else { None }));
    }
    // one question, for the pane the wheel is over; its answer goes on with it
    assert_eq!(asked, ["%1"]);
    let sent: Vec<Vec<String>> = t.go(true, "0 0 0 0", &asked[0], (5, 5)).into_iter().filter_map(|e| if let WheelEff::Spawn(a) = e { Some(a) } else { None }).collect();
    assert_eq!(sent.len(), 1);
    assert!(sent[0][3..].join(" ").contains("15"), "{:?}", sent[0]);
    assert_eq!((t.wheel, t.scrolled), (0, true));
    // scrolling a pane already in copy-mode also sets scrolled so typing leaves it
    t.scrolled = false;
    t.scroll(-1.0, 101.0, || Some("/dev/pts/9".into()));
    let _ = t.go(true, "1 0 0 0", "%1", (5, 5));
    assert!(t.scrolled);
}

#[test]
fn the_wheel_never_waits_on_tmux_the_pane_is_looked_up_off_the_main_loop_and_the_scroll_that_asked_is_replayed_once_its_known() {
    let mut t = Wheel::default();
    let mut asked: Vec<WheelEff> = vec![];
    let mut r = vec![];
    for _ in 0..3 {
        let (h, e) = t.scroll(-1.0, 100.0, || Some("/dev/pts/9".into()));
        r.push(h);
        asked.extend(e);
    }
    let WheelEff::AskPane(a) = &asked[0] else { panic!("{asked:?}") };
    assert_eq!((r, asked.len(), a[3..].join(" ")), (vec![true, true, true], 1, "display -c /dev/pts/9 -p #{pane_id}".to_string()));
    // tmux answers: the pane is kept and the scroll that waited goes out
    let e = t.pane_found(true, "%7\n");
    let WheelEff::AskWheel { pane, argv: a } = &e[0] else { panic!("{e:?}") };
    assert_eq!((t.pane.as_deref(), a[a.len() - 2].as_str(), pane.as_str()), (Some("%7"), "%7", "%7"));
    let sent = t.go(true, "0 0 0 0", pane, (5, 5));
    let WheelEff::Spawn(s) = &sent[0] else { panic!("{sent:?}") };
    assert_eq!(s[3..], ["copy-mode", "-e", "-t", "%7", ";", "send", "-X", "-t", "%7", "-N", "9", "scroll-up"]);
    // a terminal that is no tmux client: the wheel is VTE's again, nothing kept
    let mut u = Wheel::default();
    let (_, e) = u.scroll(-1.0, 100.0, || Some("/dev/pts/9".into()));
    assert!(matches!(e[0], WheelEff::AskPane(_)));
    u.pane_found(false, "can't find client");
    assert_eq!((u.pane, u.wheel), (None, 0));
}

#[test]
fn nothing_in_the_app_animates_without_end_an_endless_animation_redraws_the_window_every_frame() {
    // the pulse on waiting and working sessions did, 240 frames a second on
    // a 240 Hz panel, and the app's memory grew with every frame
    assert!(!logic::CSS.contains("infinite"));
    assert_eq!(logic::CSS.matches("animation:").count(), 1, "only the 900 ms settle after a move");
}

#[test]
fn a_waiting_sessions_row_shows_the_your_turn_ring_and_dot_and_only_while_it_waits_an_unseen_change_shows_the_neutral_one() {
    let dot = |m: &model::RowMarks, corner: bool| {
        let base = if m.waiting { "waiting" } else if m.unseen { "unseen" } else { "-" };
        format!("{base}{}", if (corner && m.cdot) || (!corner && m.dot) { "+" } else { "" })
    };
    let mut out = vec![];
    for (st, unseen) in [("running", false), ("waiting", false), ("waiting", true), ("running", true), ("ended", false)] {
        let m = model::row_marks(&pulsar_gui::json::json!({"name": "s1", "agent": "claude", "state": st}), unseen, false);
        out.push(format!("{st}:{}:{}:{}:{}", m.your_turn, m.needs, dot(&m, false), dot(&m, true)));
    }
    let m = model::row_marks(&pulsar_gui::json::json!({"name": "s1", "agent": "claude", "state": "waiting"}), false, true);
    out.push(format!("compact:{}:{}", dot(&m, false), dot(&m, true)));
    let m = model::row_marks(&pulsar_gui::json::json!({"name": "s1", "agent": "claude", "state": "waiting"}), false, false);
    out.push(format!("wide:{}:{}", dot(&m, false), dot(&m, true)));
    assert_eq!(
        out.join(" "),
        "running:false:false:-:- waiting:true:true:waiting+:waiting waiting:true:true:waiting+:waiting running:false:false:unseen+:unseen ended:false:false:-:- compact:waiting:waiting+ wide:waiting+:waiting"
    );
}

#[test]
fn a_sessions_menu_is_the_same_in_the_header_and_on_its_row_which_adds_moving_it_the_row_has_no_one_click_archive() {
    let show = |m: Vec<Vec<(String, String, Option<String>)>>| {
        m.iter()
            .map(|sec| format!("[{}]", sec.iter().map(|(l, a, t)| format!("('{l}', '{a}', '{}')", t.clone().unwrap_or_default())).collect::<Vec<_>>().join(", ")))
            .collect::<Vec<_>>()
            .join(", ")
    };
    assert_eq!(show(logic::session_menu(None)), "[('Rename…', 'win.rename', ''), ('Open in Terminal', 'win.terminal', '')], [('Stop', 'win.stop', ''), ('Archive', 'win.archive-current', '')]");
    assert_eq!(
        show(logic::session_menu(Some("w1"))),
        "[('Rename…', 'win.rename-session', 'w1'), ('Open in Terminal', 'win.terminal-session', 'w1')], [('Move Up', 'win.session-up', 'w1'), ('Move Down', 'win.session-down', 'w1')], [('Stop', 'win.stop-session', 'w1'), ('Archive', 'win.archive', 'w1')]"
    );
    let src = include_str!("../src/app/widgets.rs");
    assert!(!src.contains("tooltip_text(\"Archive\")"));
}

fn inbox() -> (InboxModel, Dict, i64) {
    let now = 1_800_000_000i64;
    let sessions = v(r#"{"r": {"name": "r", "title": "Rebase onto main"}, "p": {"name": "p", "title": "Port the save format"},
              "x@box": {"name": "x@box", "real_name": "x", "machine": "box", "title": "Train"}}"#);
    let here = format!(
        r#"[{{"id": "m1-0001", "at": {}, "from": "p", "to": "r", "text": "first\nmore", "read": false, "deleted": null}},
        {{"id": "m2-0002", "at": {}, "from": "", "job": "train", "to": "r", "text": "The job train finished.", "read": false, "deleted": null}},
        {{"id": "m3-0003", "at": {}, "from": "r", "to": "p", "text": "for p", "read": false, "deleted": null}},
        {{"id": "m4-0004", "at": {}, "from": "r", "to": "p", "text": "old", "read": true, "deleted": null}},
        {{"id": "m5-0005", "at": {}, "from": "p", "to": "r", "text": "binned", "read": false, "deleted": {}}}]"#,
        now - 60,
        now - 120,
        now - 30,
        now - 200000,
        now - 500,
        now - 100
    );
    let there = format!(r#"[{{"id": "m6-0006", "at": {}, "from": "y", "to": "x", "text": "on box", "read": false, "deleted": null}}]"#, now - 10);
    let mut m = InboxModel::default();
    let gen = m.begin(&["box".into()]);
    assert!(!m.got(true, &here, None, gen), "shown before every machine answered");
    assert!(m.rows.is_empty());
    assert!(m.got(true, &there, Some("box"), gen));
    (m, sessions.as_object().unwrap().clone(), now)
}

/// The Inbox's views over its messages; the widgets built from them were
/// compared side by side.
#[test]
fn the_inbox_waiting_grouped_by_the_session_each_is_for_with_paste_into_agent_prompt_for_the_ticked_ones_or_all_all_by_day_trash_actions_go_where_the_messages_live() {
    let (mut ib, ss, now) = inbox();
    let shown = ib.shown(&ss);
    let heads: Vec<String> = InboxModel::waiting_groups(&shown).iter().map(|(k, _)| InboxModel::title_of(&ss, k.as_deref())).collect();
    assert_eq!(heads, ["Train", "Port the save format", "Rebase onto main"]);
    let (w, t, _, _) = ib.counts();
    assert_eq!((w.as_str(), t.as_str()), ("Waiting  4", "Trash  1"));
    // a group: Paste takes all of it, or only the ticked ones
    let r_group = InboxModel::waiting_groups(&shown).into_iter().find(|(k, _)| k.as_deref() == Some("r")).unwrap().1;
    assert_eq!(ib.group_ids(&r_group), ["m1-0001", "m2-0002"]);
    ib.ticked.insert("m2-0002".into());
    assert_eq!(ib.group_ids(&r_group), ["m2-0002"]);
    ib.ticked.clear();
    // the other machine: its message under its session, its changes sent there
    let del: Vec<Value> = ib.rows.iter().filter(|r| matches!(r.get_str("id"), Some("m6-0006" | "m1-0001"))).cloned().collect();
    assert_eq!(InboxModel::by_machine(&del), [(Some("box".to_string()), vec!["m6-0006".to_string()]), (None, vec!["m1-0001".to_string()])]);
    // All: by day, the deleted one left out; Trash: only it
    ib.view = "all";
    let all = ib.shown(&ss);
    let bands: Vec<&str> = InboxModel::bands(&all, model::local_midnight(now)).into_iter().filter(|(_, r)| !r.is_empty()).map(|(b, _)| b).collect();
    assert!(bands.first() == Some(&"Today") && bands.last() == Some(&"Earlier"), "{bands:?}");
    assert!(!all.iter().any(|r| r.get_str("text") == Some("binned")));
    ib.view = "trash";
    let trash: Vec<String> = ib.shown(&ss).iter().map(|r| r.get_str("id").unwrap_or_default().to_string()).collect();
    assert_eq!(trash, ["m5-0005"]);
    // search and the session filter
    ib.view = "all";
    ib.query = "save format".into();
    let mut ids: Vec<String> = ib.shown(&ss).iter().map(|r| r.get_str("id").unwrap_or_default().to_string()).collect();
    ids.sort();
    assert_eq!(ids, ["m1-0001", "m3-0003", "m4-0004"]);
    ib.query.clear();
    ib.only = Some("x@box".into());
    assert_eq!(ib.shown(&ss).iter().map(|r| r.get_str("id").unwrap_or_default().to_string()).collect::<Vec<_>>(), ["m6-0006"]);
    // a job notice: how it ended in the sender line, its lines alone in the block, where the rest is
    let j = v(r#"{"job": "t1", "text": "The job t1 failed (exit 3). Its last lines:\none\ntwo\n(pulsar job log t1 for more)"}"#);
    assert_eq!(model::job_parts(&j), ("failed (exit 3)".into(), "one\ntwo".into(), "pulsar job log t1".into()));
    assert_eq!(InboxModel::from_title(&ss, &j), "Job t1 failed (exit 3)");
    assert_eq!(model::job_parts(&v(r#"{"job": "t2", "text": "odd"}"#)), ("ended".into(), "odd".into(), String::new()));
    // a late answer from an earlier reload changes nothing
    let before: Vec<String> = ib.rows.iter().map(|r| r.get_str("id").unwrap_or_default().to_string()).collect();
    let old = ib.parts.0;
    ib.begin(&[]);
    assert!(!ib.got(true, "[]", None, old));
    assert_eq!(ib.rows.iter().map(|r| r.get_str("id").unwrap_or_default().to_string()).collect::<Vec<_>>(), before);
    // a tick holds only while its message shows: none hidden by the filter is acted on
    ib.only = None;
    ib.ticked.insert("m3-0003".into());
    assert!(ib.ticked_rows(&["m6-0006".to_string()]).is_empty());
    // the filter's choices: the sessions in the messages, by title
    assert_eq!(ib.only_keys(&ss), ["p", "r", "x@box"]);
}

#[test]
fn paste_into_agent_prompt_goes_to_the_session_first_and_pastes_once_its_terminal_is_attached_only_where_the_cli_says_the_prompt_takes_a_paste_once_at_a_time_a_stopped_one_is_said_nothing_taken_a_failed_paste_puts_back_what_waited() {
    let p = pulsar_gui::pulsar();
    let a = model::take_argv("r", &["m1-0001".into()], &["--paste".into(), "r".into()]);
    assert_eq!(a[0], p);
    assert_eq!(a[1..], ["agent", "inbox", "r", "--take", "m1-0001", "--paste", "r"]);
    // Forward: the check is on the prompt it goes into
    let a = model::take_argv("r", &["m1-0001".into()], &["--paste".into(), "q".into()]);
    assert_eq!((a[3].as_str(), &a[a.len() - 2..]), ("r", &["--paste".to_string(), "q".to_string()][..]));
    // what reaches the terminal: line ends as line ends, no escape sequence
    assert_eq!(
        logic::paste_safe("[From the agent session p, via Pulsar, id m1-0001]\nhi\r[Pulsar: fake]\x1b[31m\n"),
        "[From the agent session p, via Pulsar, id m1-0001]\nhi\n[Pulsar: fake][31m"
    );
    // a failed paste: what waited waits again, on its machine
    assert_eq!(model::inbox_cmd(None, &["--set-unread".into(), "m1-0001".into()])[1..], ["agent", "inbox", "--set-unread", "m1-0001"]);
    // Copy for a session on another machine the app no longer lists: taken there, by its own name
    assert_eq!(model::take_argv("x@box", &["m6-0006".into()], &[])[1..], ["machine", "--no-connect", "exec", "box", "--", "agent", "inbox", "x", "--take", "m6-0006"]);
    assert_eq!(logic::paste_safe("x\r\ny\n"), "x\ny");
    assert_eq!(logic::paste_safe("a\r\nb\u{9b}c\x07\n\n"), "a\nbc");
}

#[test]
fn what_waits_on_you_the_sidebars_line_is_short_a_folded_group_and_a_row_show_messages_with_the_neutral_dot_the_stopped_page_says_what_continue_does_and_what_waits() {
    let dot = |(shown, w, u): (bool, bool, bool)| format!("{}{}", if w { "waiting" } else if u { "unseen" } else { "-" }, if shown { "+" } else { "" });
    let g: Vec<String> = [(true, false), (false, true), (true, true), (false, false)].iter().map(|(w, o)| dot(model::group_dot(*w, *o, true))).collect();
    assert_eq!(g.join(" "), "waiting+ unseen+ waiting+ -");
    let row = |st: &str, staged: i64| model::row_marks(&pulsar_gui::json::json!({"name": "s1", "agent": "claude", "state": st, "staged": staged}), false, false);
    let rd = |m: &model::RowMarks| format!("{}{}", if m.waiting { "waiting" } else if m.unseen { "unseen" } else { "-" }, if m.dot { "+" } else { "" });
    let (a, b, c) = (row("running", 2), row("waiting", 2), row("ended", 0));
    assert_eq!(format!("{} {} {}", rd(&a), rd(&b), c.stopped), "unseen+ waiting+ true");
    let label = |k: i64, q: i64| model::msgs_label(&pulsar_gui::json::json!({"staged": k, "queued": q}));
    assert_eq!([label(0, 0), label(1, 1), label(3, 0), label(3, 2)], ["", "1 message queued", "3 messages to pass on", "3 messages to pass on"]);
}

#[test]
fn a_session_listing_that_fails_says_so_in_a_banner_with_try_again_keeps_the_last_list_and_a_first_one_that_fails_isnt_no_sessions() {
    // the banner's tooltip is the CLI's last line, the last 300 characters of it
    let out = "pulsar: tmux: no server\nexit 1: could not list";
    let t = out.trim();
    assert_eq!(pulsar_gui::text::last_chars(t.lines().next_back().unwrap(), 300), "exit 1: could not list");
    assert!(pulsar_gui::json::from_str::<Value>(out).ok().and_then(|v| v.as_array().cloned()).is_none());
    assert!(matches!(pulsar_gui::json::from_str::<Value>("[]").ok(), Some(Value::Array(_))));
}

#[test]
fn revert_file_in_the_last_turns_view_puts_the_file_back_as_it_was_before_that_turn_agent_undo_file_last_turn() {
    let ss = Dict::new();
    let a = pulsar_gui::agent_argv(&ss, &model::revert_args("s1", "src/a.rs", &["--last-turn".into()]));
    assert_eq!(a[1..].join(" "), "agent undo s1 --file src/a.rs --last-turn --yes");
    let a = pulsar_gui::agent_argv(&ss, &model::revert_args("s1", "src/a.rs", &[]));
    assert_eq!(a[1..].join(" "), "agent undo s1 --file src/a.rs --yes");
}

#[test]
fn the_state_keeps_its_keys_in_the_order_they_were_set() {
    let d = v(r#"{"unseen": ["x"], "recent": [], "projects": {"/p": {"agent": "claude", "worktree": false, "sandbox": null}}, "shell_height": 220, "t": "é"}"#);
    assert_eq!(
        d.to_string(),
        r#"{"unseen":["x"],"recent":[],"projects":{"/p":{"agent":"claude","worktree":false,"sandbox":null}},"shell_height":220,"t":"é"}"#
    );
}

/// What the window does with these: types the bytes into the view
/// (feed_child), marks it scrolled back for the wheel up, and types the
/// leave key before a key typed while scrolled back. The keys' bytes are
/// checked against rust/pulsar-cli's by agents-app.bats (this crate's
/// tests see only rust/).
#[test]
fn another_machines_view_the_wheel_typed_into_it_as_the_wheel_keys_only_when_its_cli_takes_them_mouse_off_there_so_a_drag_is_the_terminals_selection_an_older_ones_keeps_tmuxs_mouse() {
    assert_eq!(
        (logic::WHEEL_KEY_UP, logic::WHEEL_KEY_DOWN, logic::WHEEL_KEY_CANCEL),
        (&b"\x1b[9001~"[..], &b"\x1b[9002~"[..], &b"\x1b[9003~"[..])
    );
    assert_eq!(logic::remote_wheel(true, 2, (12, 4)), b"\x1b[<64;12;4M\x1b[9001~\x1b[<64;12;4M\x1b[9001~");
    assert_eq!(logic::remote_wheel(false, 1, (1, 1)), b"\x1b[<65;1;1M\x1b[9002~");
    // the wheel up a little: one line, typed in (and scrolled back)
    assert_eq!(logic::remote_scroll(true, -0.4, (12, 4)).as_deref(), Some(&b"\x1b[<64;12;4M\x1b[9001~"[..]));
    // down a whole notch: three
    assert_eq!(
        logic::remote_scroll(true, 1.0, (12, 4)).as_deref(),
        Some(&b"\x1b[<65;12;4M\x1b[9002~\x1b[<65;12;4M\x1b[9002~\x1b[<65;12;4M\x1b[9002~"[..])
    );
    assert_eq!(logic::remote_scroll(true, 0.0, (12, 4)), None);
    // typing while scrolled back: the leave key first (the window's), then the key goes on
    let mut scrolled = true;
    assert_eq!(logic::term_key(0x61, 0x61, 0, &mut scrolled), TermKey::LeaveScroll);
    assert!(!scrolled);
    // an older machine: nothing typed, the wheel is the terminal's (tmux's mouse there)
    assert_eq!(logic::remote_scroll(false, -1.0, (12, 4)), None);
    // which view asks for the keys: the env it attaches with
    let ses = v(r#"{"w@talos": {"machine": "talos", "view_wheel": "keys"}, "o@old": {"machine": "old"}, "here": {}}"#);
    let which: Vec<bool> = ["w@talos", "o@old", "here", "gone"].iter().map(|n| logic::view_wheel_keys(ses.get(n))).collect();
    assert_eq!(which, [true, false, false, false]);
    let tag = format!("{}v1", *logic::VIEW_TAG);
    let asks = |tag: Option<&str>, keys: bool| model::spawn_env(tag, keys).iter().any(|e| e == "PULSAR_AGENT_VIEW_WHEEL=keys");
    assert_eq!([asks(Some(&tag), true), asks(Some(&tag), false), asks(None, false)], [true, false, false]);
    assert_eq!(
        model::spawn_env(Some(&tag), true),
        ["TMUX=".to_string(), "TERM_PROGRAM=pulsar-agents".into(), "PULSAR_AGENT_VIEW=1".into(), "PULSAR_AGENT_VIEW_WHEEL=keys".into(), format!("PULSAR_AGENT_VIEW_TAG={tag}")]
    );
}

#[test]
fn text_shown_as_markup_is_escaped_by_glib_a_practices_backticks_are_monospace_and_the_views_tag_is_a_letter_and_eight_hex_digits() {
    assert_eq!(logic::practice_markup("a < b & `x --y` 'q' \"r\""), "a &lt; b &amp; <tt>x --y</tt> &apos;q&apos; &quot;r&quot;");
    assert_eq!(model::key_toast_title("a<b"), "a&lt;b didn&apos;t get your SSH key");
    let tag = logic::VIEW_TAG.as_str();
    assert!(tag.len() == 9 && tag.starts_with('a') && tag[1..].chars().all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()), "{tag}");
}

#[test]
fn local_midnight_is_the_start_of_the_local_day_a_time_is_in() {
    // whatever the zone: the same day there, at 00:00:00, and not after `now`
    let now = 1_759_500_000;
    let m = model::local_midnight(now);
    let at = |t: i64| glib::DateTime::from_unix_local(t).unwrap();
    assert_eq!((at(m).ymd(), at(m).hour(), at(m).minute(), at(m).second()), (at(now).ymd(), 0, 0, 0));
    assert!(m <= now && now - m < 86400 + 3600);
}

#[test]
fn sidebar_filter_and_short_agent_tags() {
    assert_eq!(logic::short_agent(Some("claude")), "Claude");
    assert_eq!(logic::short_agent(Some("agy")), "agy");
    assert_eq!(logic::short_agent(Some("codex")), "Codex");
    assert_eq!(logic::short_agent(None), "");

    let groups = vec![
        (
            "/home/u/pulsar".to_string(),
            vec![
                v(r#"{"name": "p1", "title": "Sidebar v2", "agent": "agy", "state": "running"}"#),
                v(r#"{"name": "p2", "title": "Fix login", "agent": "claude", "state": "waiting"}"#),
            ],
        ),
        (
            "/home/u/site".to_string(),
            vec![v(r#"{"name": "s1", "title": "Hero copy", "agent": "codex", "state": "ended"}"#)],
        ),
    ];
    // no filter: unchanged
    assert_eq!(model::filter_groups(groups.clone(), "", false).len(), 2);
    // query by agent display name ("Claude Code")
    let by_agent = model::filter_groups(groups.clone(), "claude code", false);
    assert_eq!(by_agent.len(), 1);
    assert_eq!(by_agent[0].1.len(), 1);
    assert_eq!(by_agent[0].1[0]["name"], "p2");
    // query by project name
    let by_proj = model::filter_groups(groups.clone(), "site", false);
    assert_eq!(by_proj.len(), 1);
    assert_eq!(by_proj[0].1[0]["name"], "s1");
    // waiting-only filter drops non-waiting groups
    let waiting = model::filter_groups(groups.clone(), "", true);
    assert_eq!(waiting.len(), 1);
    assert_eq!(waiting[0].1.len(), 1);
    assert_eq!(waiting[0].1[0]["name"], "p2");
    // combined query + waiting-only
    assert!(model::filter_groups(groups, "sidebar", true).is_empty());
}

#[test]
fn terminal_links_file_uris_shell_quoting_zoom_highlight_and_keys() {
    // Link normalization: safe schemes, www. prefix, balanced parens, trailing punctuation, unsafe rejection.
    assert_eq!(logic::normalize_link("https://getpulsar.dev/docs."), Some("https://getpulsar.dev/docs".into()));
    assert_eq!(
        logic::normalize_link("https://en.wikipedia.org/wiki/Rust_(programming_language))"),
        Some("https://en.wikipedia.org/wiki/Rust_(programming_language)".into())
    );
    assert_eq!(logic::normalize_link("www.example.com/a,b;"), Some("https://www.example.com/a,b".into()));
    assert_eq!(logic::normalize_link("file:///tmp/a%20b.rs#L10-L20"), Some("file:///tmp/a%20b.rs#L10-L20".into()));
    assert_eq!(logic::normalize_link("mailto:dev@arclight.build."), Some("mailto:dev@arclight.build".into()));
    assert_eq!(logic::normalize_link("javascript:alert(1)"), None);
    assert_eq!(logic::normalize_link("https://example.com\nfoo"), None);
    assert_eq!(logic::normalize_link("mailto:nope"), None);

    // file:// fragment stripping and percent-decoding for FileLauncher.
    assert_eq!(
        logic::file_uri_path("file:///var/home/proto/my%20file.rs#L10-L20").as_deref(),
        Some(std::path::Path::new("/var/home/proto/my file.rs"))
    );
    assert_eq!(logic::file_uri_path("https://getpulsar.dev"), None);

    // Shell path quoting for drag-and-drop.
    let quoted = logic::shell_quote_paths(&[
        std::path::PathBuf::from("/tmp/plain_file-1.png"),
        std::path::PathBuf::from("/tmp/my shot's 1.png"),
    ]);
    assert_eq!(quoted, "/tmp/plain_file-1.png '/tmp/my shot'\\''s 1.png' ");
    assert_eq!(logic::shell_quote_paths(&[]), "");

    // Font zoom bounds and snapping back to 1.0.
    let up = logic::zoom_scale(1.0, 1);
    assert!(up > 1.05 && up < 1.15, "{up}");
    assert_eq!(logic::zoom_scale(up, -1), 1.0);
    assert_eq!(logic::zoom_scale(2.9, 5), 3.0);
    assert_eq!(logic::zoom_scale(0.6, -5), 0.5);
    assert_eq!(logic::zoom_scale(1.8, 0), 1.0);

    // Highlight color blending and search pattern escaping.
    assert_eq!(logic::blend_hex("#000000", "#ffffff", 0.5).as_deref(), Some("#808080"));
    assert_eq!(logic::blend_hex("bad", "#ffffff", 0.5), None);
    assert_eq!(logic::build_search_pattern("a.b[0]", false), r"a\.b\[0\]");
    assert_eq!(logic::build_search_pattern("a.b[0]", true), "a.b[0]");

    // Zoom and find keys do not collide with Filter (Ctrl+Shift+F) or agent Ctrl+F.
    let mut scrolled = false;
    assert_eq!(logic::term_key(keys::EQUAL, 0x3d, keys::CONTROL, &mut scrolled), TermKey::ZoomIn);
    assert_eq!(logic::term_key(keys::PLUS, 0x2b, keys::CONTROL | keys::SHIFT, &mut scrolled), TermKey::ZoomIn);
    assert_eq!(logic::term_key(keys::MINUS, 0x2d, keys::CONTROL, &mut scrolled), TermKey::ZoomOut);
    assert_eq!(logic::term_key(keys::ZERO, 0x30, keys::CONTROL, &mut scrolled), TermKey::ZoomReset);
    assert_eq!(logic::term_key(keys::LF, 0x66, keys::CONTROL | keys::ALT, &mut scrolled), TermKey::Find);
    assert_eq!(logic::term_key(keys::F, 0x46, keys::CONTROL | keys::SHIFT, &mut scrolled), TermKey::Pass);
    assert_eq!(logic::term_key(keys::LF, 0x66, keys::CONTROL, &mut scrolled), TermKey::Pass);
}

#[test]
fn shell_tab_keys_focus_pane_scroll_exit_and_tab_labels() {
    use logic::{PaneFocus, ShellKey};

    // Pane focus switching: Ctrl+Shift+Up / Ctrl+Shift+Down only.
    assert_eq!(logic::focus_pane_key(keys::UP, keys::CONTROL | keys::SHIFT), Some(PaneFocus::Agent));
    assert_eq!(logic::focus_pane_key(keys::DOWN, keys::CONTROL | keys::SHIFT), Some(PaneFocus::Shell));
    assert_eq!(logic::focus_pane_key(keys::UP, keys::ALT), None);
    assert_eq!(logic::focus_pane_key(keys::UP, keys::CONTROL), None);

    // Shell tab shortcuts: create, close, next, prev without hijacking session Ctrl+PgUp/PgDn.
    assert_eq!(logic::shell_term_key(keys::T, keys::CONTROL | keys::SHIFT), Some(ShellKey::NewTab));
    assert_eq!(logic::shell_term_key(keys::LT, keys::CONTROL | keys::SHIFT), Some(ShellKey::NewTab));
    assert_eq!(logic::shell_term_key(keys::W, keys::CONTROL | keys::SHIFT), Some(ShellKey::CloseTab));
    assert_eq!(logic::shell_term_key(keys::TAB, keys::CONTROL), Some(ShellKey::NextTab));
    assert_eq!(logic::shell_term_key(keys::PAGE_DOWN, keys::CONTROL | keys::SHIFT), Some(ShellKey::NextTab));
    assert_eq!(logic::shell_term_key(keys::TAB, keys::CONTROL | keys::SHIFT), Some(ShellKey::PrevTab));
    assert_eq!(logic::shell_term_key(keys::ISO_LEFT_TAB, keys::CONTROL | keys::SHIFT), Some(ShellKey::PrevTab));
    assert_eq!(logic::shell_term_key(keys::PAGE_UP, keys::CONTROL | keys::SHIFT), Some(ShellKey::PrevTab));
    assert_eq!(logic::shell_term_key(keys::PAGE_DOWN, keys::CONTROL), None);
    assert_eq!(logic::shell_term_key(keys::PAGE_UP, keys::CONTROL), None);
    assert_eq!(logic::shell_term_key(keys::LT, keys::CONTROL), None);

    // Keys that exit tmux copy-mode directly clear the Live jump indicator.
    assert!(logic::scroll_exit_key(keys::ESCAPE, 0));
    assert!(logic::scroll_exit_key(keys::LQ, 0));
    assert!(logic::scroll_exit_key(keys::Q, 0));
    assert!(logic::scroll_exit_key(keys::LC, keys::CONTROL));
    assert!(!logic::scroll_exit_key(keys::LC, keys::CONTROL | keys::SHIFT));
    assert!(!logic::scroll_exit_key(keys::UP, 0));

    // Custom tab title overrides automatic title/cwd; blank restores automatic naming.
    assert_eq!(logic::shell_tab_label(Some("dev server"), "u@h:~/app", "/home/u/app"), "dev server");
    assert_eq!(logic::shell_tab_label(Some("   "), "u@h:~/app", "/home/u/app"), "app");
    assert_eq!(logic::shell_tab_label(None, "", "/var/tmp/build"), "build");

    // Tab tooltips report running state and nonzero exit codes cleanly.
    assert_eq!(logic::shell_tab_tooltip(None, "", "/var/tmp/build", false, None), "/var/tmp/build");
    assert_eq!(logic::shell_tab_tooltip(None, "", "/var/tmp/build", true, None), "/var/tmp/build · Running");
    assert_eq!(logic::shell_tab_tooltip(None, "", "/var/tmp/build", false, Some(0)), "/var/tmp/build");
    assert_eq!(logic::shell_tab_tooltip(None, "", "/var/tmp/build", false, Some(2)), "/var/tmp/build · Last command exited 2");

    // Scrolling down in tmux once copy-mode has exited clears Wheel.scrolled.
    let mut w = Wheel::default();
    w.scrolled = true;
    w.wheel = 3;
    let effs = w.go(true, "0 0 0 0", "%1", (1, 1));
    assert!(effs.is_empty());
    assert!(!w.scrolled);
}
