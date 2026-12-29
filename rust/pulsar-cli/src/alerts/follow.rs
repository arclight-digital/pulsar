//! What agy and Codex say about themselves, followed while they run.
//!
//! Their turn-end hooks (agy_turn_hook, codex_turn_notify) say only that a
//! turn ended. Nothing says that a session just started sits at its prompt,
//! that a turn was cancelled, or that the agent asks for permission; and a
//! screen that stands still can be any of those, or a question whose first
//! answer Enter picks ("Trust this folder", "Yes, proceed"). Both agents
//! tell a terminal more than that:
//!   agy: OSC 7501 status reports (AGY_CLI_OSC7501=on): idle, working,
//!     blocked (a question, a permission, signing in), done, error
//!   Codex: its terminal title set to its status (tui.terminal_title):
//!     Ready, Working..., and OSC 9 when it asks for approval
//! tmux drops the first and the last, so the pane's output is piped here
//! (pipe-pane, from AGENT_TMUX_PANE, before the agent starts) and each
//! change goes to `agent notify --status`. The session's options:
//!   @pulsar-status  idle, working, blocked or done, as last said; it
//!     counts only while the pipe is there (sessions::status_now)
//!   @pulsar-prompt  the cursor's column at an empty prompt: further along,
//!     there's a draft of yours in it

use super::*;
use base64::Engine;
use std::io::Read;
use std::os::fd::AsRawFd;
use std::time::{Duration, Instant};

/// Longer than any status or notice either agent sends
const OSC_MAX: usize = 8192;
/// A state holds this long before it counts: an agent starting says
/// "blocked" (signing in) or "Ready" for a few milliseconds on its way, and
/// its prompt is drawn just after it says so.
const SETTLE: Duration = Duration::from_millis(700);

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Said {
    /// starting, idle (at its prompt, no turn yet), working, blocked or
    /// done (at its prompt after a turn)
    pub word: &'static str,
    /// what it asks, when blocked
    pub msg: String,
}

fn just(word: &'static str) -> Option<Said> {
    Some(Said { word, msg: String::new() })
}

/// What an OSC's text says of the agent; None for one that says nothing.
pub(super) fn said(agent: &str, osc: &[u8]) -> Option<Said> {
    let t = String::from_utf8_lossy(osc);
    match agent {
        "agy" => {
            let fields = t.strip_prefix("7501;")?;
            let field = |k: &str| fields.split(':').find_map(|f| f.strip_prefix(k)?.strip_prefix('='));
            match field("state")? {
                "idle" => just("idle"),
                "working" => just("working"),
                "done" | "error" => just("done"),
                "blocked" => {
                    let msg = field("msg").and_then(|m| base64::engine::general_purpose::STANDARD.decode(m).ok());
                    Some(Said { word: "blocked", msg: one_line(&String::from_utf8_lossy(&msg.unwrap_or_default())) })
                }
                _ => None,
            }
        }
        "codex" => {
            if let Some(title) = t.strip_prefix("0;").or_else(|| t.strip_prefix("2;")) {
                return match title.trim() {
                    "Ready" => just("done"),
                    "Starting" => just("starting"),
                    "Working" | "Thinking" | "Waiting" | "Undoing" => just("working"),
                    // a title of the user's own choosing
                    _ => None,
                };
            }
            // 9;4 is the progress bar
            let notice = t.strip_prefix("9;").filter(|n| !n.starts_with("4;"))?;
            Some(Said { word: "blocked", msg: one_line(notice) })
        }
        _ => None,
    }
}

/// Text for a notification: one line, no control characters, not endless.
fn one_line(s: &str) -> String {
    let s: String = s.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    s.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(200).collect()
}

/// The OSCs in a pane's output, which comes in pieces.
#[derive(Default)]
pub(super) struct Oscs {
    /// the last byte was an ESC
    esc: bool,
    /// the OSC being read
    text: Option<B>,
}

impl Oscs {
    pub fn feed(&mut self, bytes: &[u8]) -> Vec<B> {
        let mut out = Vec::new();
        for &b in bytes {
            if std::mem::take(&mut self.esc) {
                match b {
                    b'\\' => out.extend(self.text.take()),
                    b']' => self.text = Some(B::new()),
                    // any other sequence ends an OSC that never finished
                    _ => self.text = None,
                }
                self.esc = b == 0x1b;
                continue;
            }
            match b {
                0x1b => self.esc = true,
                0x07 => out.extend(self.text.take()),
                _ => {
                    if let Some(t) = &mut self.text {
                        t.push(b);
                        if t.len() > OSC_MAX {
                            self.text = None;
                        }
                    }
                }
            }
        }
        out
    }
}

/// The state the session is in, from what its agent says and when.
pub(super) struct Follow {
    codex: bool,
    /// it has worked: Codex says Ready before its first turn too
    worked: bool,
    /// the state last passed on
    now: Option<Said>,
    /// one that has yet to hold for SETTLE, and since when
    next: Option<(Said, Instant)>,
    /// Codex says when it asks, not when it was answered. Its question
    /// stands still, and once answered it draws again every moment: the
    /// seconds in a row since it asked in which it drew.
    drew: (u64, u32),
}

impl Follow {
    pub fn new(agent: &str) -> Follow {
        Follow { codex: agent == "codex", worked: false, now: None, next: None, drew: (0, 0) }
    }

    /// The agent said something: the state to pass on at once, if any.
    pub fn hear(&mut self, mut s: Said, at: Instant) -> Option<Said> {
        self.worked |= s.word == "working";
        if s.word == "done" && !self.worked {
            s.word = "idle";
        }
        let current = self.next.as_ref().map(|(s, _)| s).or(self.now.as_ref());
        if current == Some(&s) {
            return None;
        }
        if self.now.as_ref() == Some(&s) {
            // back to where it was before the other one held
            self.next = None;
            return None;
        }
        if s.word == "working" {
            self.next = None;
            self.now = Some(s.clone());
            return Some(s);
        }
        self.next = Some((s, at));
        None
    }

    /// The pane drew something, `secs` seconds on some clock.
    pub fn drawn(&mut self, secs: u64, at: Instant) -> Option<Said> {
        if !self.codex || self.next.is_some() || self.now.as_ref().is_none_or(|n| n.word != "blocked") {
            self.drew = (secs, 0);
            return None;
        }
        self.drew = match self.drew {
            (s, n) if secs == s => (s, n),
            (s, n) if secs == s + 1 => (secs, n + 1),
            _ => (secs, 0),
        };
        if self.drew.1 < 3 {
            return None;
        }
        self.hear(Said { word: "working", msg: String::new() }, at)
    }

    /// How long until the state on its way counts.
    pub fn wait(&self, at: Instant) -> Option<Duration> {
        self.next.as_ref().map(|(_, since)| (*since + SETTLE).saturating_duration_since(at))
    }

    /// The state on its way, once it held.
    pub fn settled(&mut self, at: Instant) -> Option<Said> {
        if self.wait(at)? > Duration::ZERO {
            return None;
        }
        let (s, _) = self.next.take()?;
        self.now = Some(s.clone());
        Some(s)
    }
}

/// agent follow <session> <agent>: the pane's output on stdin, until it ends.
pub fn agent_follow(args: &[String]) -> ! {
    let [name, agent] = args else { die("usage: pulsar agent follow <session> <agent> (tmux runs this)") };
    let me = common::or_die(std::env::current_exe(), "pulsar");
    let tell = |s: Said| {
        run::status_quiet(Command::new(&me).args(["agent", "notify", name, "--status", s.word, &s.msg]).stdin(Stdio::null()));
    };
    let start = Instant::now();
    let (mut oscs, mut follow) = (Oscs::default(), Follow::new(agent));
    let mut input = std::io::stdin();
    let mut buf = [0u8; 65536];
    loop {
        // rounded up: a poll of 0 ms would spin until the state counts
        let ms = follow.wait(Instant::now()).map_or(-1, |d| d.as_millis() as i32 + 1);
        let mut p = libc::pollfd { fd: input.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        let ready = unsafe { libc::poll(&mut p, 1, ms) };
        if ready < 0 && std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
            common::exit(1);
        }
        if ready > 0 {
            match input.read(&mut buf) {
                Ok(0) => common::exit(0),
                Ok(n) => {
                    let at = Instant::now();
                    if let Some(s) = follow.drawn(at.duration_since(start).as_secs(), at) {
                        tell(s);
                    }
                    for osc in oscs.feed(&buf[..n]) {
                        if let Some(s) = said(agent, &osc).and_then(|s| follow.hear(s, Instant::now())) {
                            tell(s);
                        }
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => common::exit(1),
            }
        }
        if let Some(s) = follow.settled(Instant::now()) {
            tell(s);
        }
    }
}

/// agent settle: you looked away from a session (tmux's hooks). What came
/// for one while you were looking goes in now, if its agent is at its
/// prompt with nothing of yours in it.
pub fn agent_settle() -> ! {
    if mail::delivery_mode() != "automatic" || !common::have("tmux") {
        common::exit(0);
    }
    // one at a time, and one is enough: focus moves in bursts
    let sessions = agent_sessions();
    common::or_die(std::fs::create_dir_all(path(&sessions)), &lossy(&sessions));
    let lock = join(&[&sessions, b"/.settle.lock"]);
    let fd = common::or_die(open_fd(&lock), &lossy(&lock));
    if run::status(Command::new("flock").args(["-n", &fd.to_string()])) != 0 {
        common::exit(0);
    }
    // looking away for a moment, from one window to the next, isn't leaving
    std::thread::sleep(Duration::from_secs(2));
    let (_, live) = atmux_out(&[o("list-sessions"), o("-F"), o("#{session_name}")]);
    for s in live.split(|&b| b == b'\n').filter(|s| !s.is_empty() && !s.contains(&b'~')) {
        if atmux_watched(s) || !mail::waits(s) {
            continue;
        }
        let lock = join(&[&sessions, b"/", s, b".lock"]);
        let Ok(q) = open_fd(&lock) else { continue };
        if run::status(Command::new("flock").args(["-w", "10", &q.to_string()])) == 0
            && crate::sessions::prompt_now(&lossy(s)) == crate::sessions::Prompt::Free
        {
            quietly(|| mail::agent_deliver(s));
        }
        unsafe { libc::close(q) };
    }
    common::exit(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(word: &'static str) -> Said {
        Said { word, msg: String::new() }
    }

    #[test]
    fn oscs_come_whole_out_of_output_cut_anywhere() {
        let out = b"\x1b[2Jhi\x1b]7501;state=idle\x07\x1b]0;Ready\x1b\\ \x1b]9;half\x1b[31m no\x07 \x1b]2;x\x07";
        for cut in 0..out.len() {
            let mut p = Oscs::default();
            let mut got = p.feed(&out[..cut]);
            got.extend(p.feed(&out[cut..]));
            assert_eq!(got, [&b"7501;state=idle"[..], b"0;Ready", b"2;x"], "cut at {cut}");
        }
        // one that never ends isn't kept
        let mut p = Oscs::default();
        p.feed(b"\x1b]0;");
        p.feed(&vec![b'x'; OSC_MAX + 1]);
        assert!(p.feed(b"\x07").is_empty());
    }

    #[test]
    fn what_each_agent_says() {
        assert_eq!(said("agy", b"7501;state=idle:app=antigravity"), Some(s("idle")));
        assert_eq!(said("agy", b"7501;state=working:app=antigravity:title=eA=="), Some(s("working")));
        assert_eq!(said("agy", b"7501;state=done:app=antigravity:msg=UmVk"), Some(s("done")));
        assert_eq!(said("agy", b"7501;state=error:app=antigravity"), Some(s("done")));
        let q = Said { word: "blocked", msg: "Trust this folder?".into() };
        assert_eq!(said("agy", b"7501;state=blocked:kind=permission:app=antigravity:msg=VHJ1c3QgdGhpcyBmb2xkZXI/"), Some(q));
        assert_eq!(said("agy", b"0;Ready"), None);
        assert_eq!(said("codex", b"0;Ready"), Some(s("done")));
        assert_eq!(said("codex", b"0;Working"), Some(s("working")));
        assert_eq!(said("codex", b"0;my own title"), None);
        assert_eq!(said("codex", b"9;4;1;50"), None);
        let q = Said { word: "blocked", msg: "Approval requested: touch x".into() };
        assert_eq!(said("codex", b"9;Approval requested:\ttouch x"), Some(q));
        assert_eq!(said("claude", b"0;Ready"), None);
    }

    #[test]
    fn a_state_counts_once_it_held_and_a_turn_at_once() {
        let t = Instant::now();
        let ms = |n| t + Duration::from_millis(n);
        let mut f = Follow::new("agy");
        // signing in, for a moment, on the way to the prompt
        assert_eq!(f.hear(s("blocked"), ms(0)), None);
        assert_eq!(f.hear(s("idle"), ms(10)), None);
        assert_eq!(f.settled(ms(705)), None);
        assert_eq!(f.settled(ms(711)), Some(s("idle")));
        assert_eq!(f.settled(ms(9000)), None);
        assert_eq!(f.hear(s("idle"), ms(9000)), None, "said again");
        // a turn starts: at once, and what was on its way is dropped
        assert_eq!(f.hear(s("blocked"), ms(9100)), None);
        assert_eq!(f.hear(s("working"), ms(9200)), Some(s("working")));
        assert_eq!(f.settled(ms(20000)), None);
        // done, then straight back to work: it never was done
        assert_eq!(f.hear(s("done"), ms(20000)), None);
        assert_eq!(f.hear(s("working"), ms(20100)), None);
        assert_eq!(f.settled(ms(30000)), None);
        // Codex: Ready, Starting, Ready as it starts is no turn's end
        let mut f = Follow::new("codex");
        assert_eq!(f.hear(s("done"), ms(0)), None);
        assert_eq!(f.hear(s("starting"), ms(5)), None);
        assert_eq!(f.hear(s("done"), ms(20)), None);
        assert_eq!(f.settled(ms(800)), Some(s("idle")));
        assert_eq!(f.hear(s("working"), ms(900)), Some(s("working")));
        assert_eq!(f.hear(s("done"), ms(2000)), None);
        assert_eq!(f.settled(ms(2800)), Some(s("done")));
    }

    #[test]
    fn codex_answered_is_a_screen_that_moves_again() {
        let t = Instant::now();
        let blocked = |agent| {
            let mut f = Follow::new(agent);
            f.hear(s("blocked"), t);
            assert!(f.settled(t + SETTLE).is_some());
            f
        };
        let mut f = blocked("codex");
        // a key in the question now and then is not an answer
        assert!([1, 2, 5, 6, 9].iter().all(|&n| f.drawn(n, t).is_none()));
        assert!([10, 10, 11].iter().all(|&n| f.drawn(n, t).is_none()));
        assert_eq!(f.drawn(12, t), Some(s("working")));
        // agy says so itself
        let mut f = blocked("agy");
        assert!((1..9).all(|n| f.drawn(n, t).is_none()));
    }
}
