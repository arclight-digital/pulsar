//! What agent notify does with messages between sessions: the delivery
//! setting, the mail a Claude or agy session's Stop hook takes (read, then
//! written again with what came since), and Automatic delivery's typing
//! into an agent at its prompt.
//!
//! (Port of the parts of cli/lib/messages.sh agent notify uses:
//! agent_conf_get, delivery_mode, mail_paths, msg_log_json, msg_trashed,
//! msg_pending, msg_lock, msg_mark_delivered, inbox_text,
//! agent_mail_render, agent_mail_taken, mail_cancel, mail_clear,
//! deliverable_agent, at_prompt and agent_deliver.)

use super::*;

const CONF_AWK: &str = r###"$1 == k { v = $2 } END { if (v == "") exit 1; print v }"###;

const LOG_JSON: &str = r###"fromjson? // empty | select(type == "object")"###;

/// The messages to $n that go in on their own (sent under Automatic, not
/// read, not deleted).
const PENDING: &str = r###"
        ($r | split("\n") | map(select(. != ""))) as $seen
        | select(.id and .to == $n and .auto == true)
        | select(.id as $i | ($seen | index($i)) == null and ($t | contains(" \($i) ") | not))"###;

/// Messages as the agent reads them: each labelled with who sent it and its
/// id, which a reply names.
const INBOX: &str = r###"map(
        (if .job then "[Pulsar: the job \(.job) has ended"
         elif .announce then "[Pulsar: a session started in this project, \(.from)"
         elif .from == "" or .from == "you" then "[A message via Pulsar, from a sender that gave no name"
         else "[From the agent session \(.from), via Pulsar" end)
        + (if .id then ", id \(.id)" else "" end)
        + (if .re then ", answering \(.re)" else "" end) + "]\n"
        + (.text | gsub("\r\n?"; "\n") | gsub("[\u0000-\u0008\u000b-\u001f\u007f-\u009f]"; "")
           | split("\n") | map(if startswith("[") then " " + . else . end) | join("\n"))) | join("\n\n")"###;

fn msg_log() -> B {
    cat(&[&agent_sessions(), b"/messages.log"])
}

fn msg_trash() -> B {
    cat(&[&agent_sessions(), b"/messages.trash"])
}

/// delivery_mode: human (the default) or automatic, from agent.conf's
/// `delivery = ...` (agent_conf_get).
pub(super) fn delivery_mode() -> &'static str {
    let conf = agent_conf();
    let d = if readable(&conf) {
        let mut c = crate::filters::program("awk");
        c.args([o("-F *= *"), o("-v"), o("k=delivery"), o(CONF_AWK), os(&conf)]);
        let (st, out) = run::capture(&mut c, None, false);
        if st == 0 {
            subst_b(&out)
        } else {
            b"human".to_vec()
        }
    } else {
        b"human".to_vec()
    };
    if d == b"automatic" {
        "automatic"
    } else {
        "human"
    }
}

/// at_prompt <event>: an agent at its own prompt after a turn: Claude's
/// Stop, or the turn-end hooks Pulsar gives the others (Waiting).
pub(super) fn at_prompt(event: &[u8]) -> bool {
    event == b"Stop" || event == b"Waiting"
}

fn deliverable_agent(a: &[u8]) -> bool {
    matches!(a, b"claude" | b"agy" | b"codex" | b"opencode")
}

/// mail_paths <session>, as `mapfile -t` reads what it prints: where a
/// session's Stop hook looks for its mail. Claude's in your home
/// (<conversation>.mail), agy's beside the session's record. Never in a
/// sandbox's home: every sandboxed session shares it and can write it.
fn mail_paths(n: &[u8]) -> Vec<B> {
    if session_val(n, "sandbox") == b"on" {
        return Vec::new();
    }
    let Some(agent) = session_get(n, "agent") else { return Vec::new() };
    let p = match agent.as_slice() {
        b"claude" => {
            let id = hook_id(n).unwrap_or_default();
            if id.is_empty() {
                return Vec::new();
            }
            cat(&[&env_b("HOME"), b"/", ALERTS_REL, b"/", &id, b".mail"])
        }
        b"agy" => cat(&[&agent_sessions(), b"/", n, b".mail"]),
        _ => return Vec::new(),
    };
    mapfile(&cat(&[&p, b"\n"]))
}

/// msg_pending <session>: the messages to it that go in on their own, as
/// JSON lines, oldest first; the pipeline's status (pipefail) and output.
fn msg_pending(n: &[u8]) -> (i32, B) {
    let log = msg_log();
    if !is_file(&log) {
        return (0, B::new());
    }
    let needle = cat(&[b"\"to\":\"", n, b"\""]);
    if run::status(crate::filters::program("grep").arg("-qF").arg(os(&needle)).arg(os(&log))) != 0 {
        return (0, B::new());
    }
    // <(cat "${AGENT_SESSIONS}/${n}.read" 2>/dev/null || true)
    let read = cat(&[&agent_sessions(), b"/", n, b".read"]);
    let mut rc = Command::new("cat");
    rc.arg(os(&read)).stdout(Stdio::piped()).stderr(Stdio::null());
    common::flush();
    let (rfd, mut reader) = match rc.spawn() {
        Ok(mut ch) => {
            let so = ch.stdout.take().map(OwnedFd::from);
            match so {
                Some(fd) => (fd, Some(ch)),
                None => (feed(B::new()).0, Some(ch)),
            }
        }
        Err(_) => (feed(B::new()).0, None),
    };
    // " $(msg_trashed | tr '\n' ' ') "
    let trash = msg_trash();
    let tr = Stage::new("tr", &["\\n", " "]);
    let (_, t) = if is_file(&trash) {
        let mut awk = crate::filters::program("awk");
        awk.arg("NF >= 1 { print $1 }").arg(os(&trash));
        run::pipeline(vec![Stage { cmd: awk, quiet: false }, tr], Input::Inherit, Output::Capture)
    } else {
        run::pipeline(vec![tr], Input::Bytes(B::new()), Output::Capture)
    };
    let t = cat(&[b" ", &subst_b(&t), b" "]);
    let mut jq = crate::jq::command();
    jq.args([o("-c"), o("--arg"), o("n"), os(n), o("--rawfile"), o("r"), o("/dev/fd/63"), o("--arg"), o("t"), os(&t), o(PENDING)]);
    at_fd63(&mut jq, &rfd);
    // msg_log_json: nothing when the log has gone since
    let res = if is_file(&log) {
        let mut first = crate::jq::command();
        first.args([o("-c"), o("-R"), o(LOG_JSON), os(&log)]);
        run::pipeline(vec![Stage { cmd: first, quiet: false }, Stage { cmd: jq, quiet: false }], Input::Inherit, Output::Capture)
    } else {
        run::pipeline(vec![Stage { cmd: jq, quiet: false }], Input::Bytes(B::new()), Output::Capture)
    };
    drop(rfd);
    if let Some(ch) = reader.as_mut() {
        let _ = ch.wait();
    }
    (res.0, subst_b(&res.1))
}

/// inbox_text <(printf '%s\n' "$pending"): the messages as the agent reads
/// them; jq's status and output.
fn inbox_text(pending: &[u8]) -> (i32, B) {
    let (r, h) = feed(cat(&[pending, b"\n"]));
    let mut c = crate::jq::command();
    c.args(["-r", "-s", INBOX, "/dev/fd/63"]);
    at_fd63(&mut c, &r);
    let (st, out) = run::capture(&mut c, None, false);
    drop(c);
    drop(r);
    let _ = h.join();
    (st, subst_b(&out))
}

/// msg_lock, then what's in between, then the lock let go: one rewrite of
/// the log or the trash at a time, and no append during one.
fn with_msg_lock(f: impl FnOnce()) {
    let sessions = agent_sessions();
    mkdir_p(&sessions);
    let lock = cat(&[&sessions, b"/messages.lock"]);
    let fd = match open_fd(&lock) {
        Ok(fd) => fd,
        Err(e) => {
            // the redirection fails, and the variable it was to set never is
            common::flush();
            eprintln!("pulsar: {}: {}", lossy(&lock), common::strerror(&e));
            eprintln!("pulsar: msglockfd: unbound variable");
            common::exit(1)
        }
    };
    if flock(fd) != 0 {
        die("the message log is busy; try again");
    }
    f();
    unsafe { libc::close(fd) };
}

/// msg_mark_delivered <session> <id>...: those messages marked read: they
/// reached the agent.
fn msg_mark_delivered(n: &[u8], ids: &[B]) {
    if ids.is_empty() {
        return;
    }
    let sessions = agent_sessions();
    mkdir_p(&sessions);
    with_msg_lock(|| {
        let f = cat(&[&sessions, b"/", n, b".read"]);
        let mut data = B::new();
        for i in ids {
            data.extend_from_slice(i);
            data.push(b'\n');
        }
        let r = std::fs::OpenOptions::new().append(true).create(true).open(path(&f)).and_then(|mut h| h.write_all(&data));
        if let Err(e) = r {
            common::flush();
            eprintln!("pulsar: {}: {}", lossy(&f), common::strerror(&e));
        }
    });
}

/// agent_mail_render <session>: what waits for it, as the answer its Stop
/// hook gives: line 1 the hook's JSON (Claude's "block", agy's "continue",
/// the messages as the reason), line 2 the ids it carries, then the
/// messages. No file when nothing waits or delivery is Human-Driven.
fn agent_mail_render(n: &[u8]) {
    let paths = mail_paths(n);
    if paths.is_empty() {
        return;
    }
    let mut pending = B::new();
    if delivery_mode() == "automatic" {
        let (st, p) = msg_pending(n);
        if st == 0 {
            pending = p;
        }
    }
    let (mut json, mut idline, mut text) = (B::new(), B::new(), B::new());
    if !pending.is_empty() {
        let (st, tx) = inbox_text(&pending);
        if st != 0 {
            return;
        }
        text = tx;
        let word = if session_val(n, "agent") == b"agy" { "continue" } else { "block" };
        let mut c = crate::jq::command();
        c.args([o("-n"), o("-c"), o("--arg"), o("r"), os(&text), o("--arg"), o("d"), o(word), o("{decision: $d, reason: $r}")]);
        let (st, j) = run::capture(&mut c, None, false);
        if st != 0 {
            return;
        }
        json = subst_b(&j);
        // $(jq -r '.id' <<<"$pending" | tr '\n' ' ')
        let (r, h) = feed(cat(&[&pending, b"\n"]));
        let mut first = crate::jq::command();
        first.args(["-r", ".id"]).stdin(Stdio::from(r));
        let (_, ids) = run::pipeline(
            vec![Stage { cmd: first, quiet: false }, Stage::new("tr", &["\\n", " "])],
            Input::Inherit,
            Output::Capture,
        );
        let _ = h.join();
        idline = subst_b(&ids);
    }
    for m in &paths {
        if !pending.is_empty() {
            // the folder's bytes, as the path's (a HOME that isn't UTF-8)
            let (_, d) = run::capture(Command::new("dirname").arg(os(m)), None, false);
            mkdir_p(&subst_b(&d));
            let tmp = cat(&[m, b".tmp"]);
            let data = cat(&[&json, b"\n", &idline, b"\n", &text, b"\n"]);
            let w = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .open(path(&tmp))
                .and_then(|mut f| f.write_all(&data));
            match w {
                Ok(()) => {
                    run::status(Command::new("mv").arg("-f").arg(os(&tmp)).arg(os(m)));
                }
                Err(e) => {
                    common::flush();
                    eprintln!("pulsar: {}: {}", lossy(&tmp), common::strerror(&e));
                }
            }
        } else {
            rm_f(&[m]);
        }
    }
}

/// agent_mail_taken <session>: after a Stop hook (or Claude's waiter) took
/// mail, those messages reached the agent, so they're read; what came since
/// goes in the next mail. False when nothing was taken.
pub(super) fn agent_mail_taken(n: &[u8]) -> bool {
    let mut took = false;
    for m in mail_paths(n) {
        let taken = cat(&[&m, b".taken"]);
        if !is_file(&taken) {
            continue;
        }
        took = true;
        // read -r -a ids < <(sed -n 2p "${m}.taken")
        let (_, l) = run::capture(crate::filters::program("sed").args([o("-n"), o("2p"), os(&taken)]), None, false);
        let line: &[u8] = l.split(|&b| b == b'\n').next().unwrap_or(&[]);
        let ids: Vec<B> = line
            .split(|&b| b == b' ' || b == b'\t')
            .filter(|w| !w.is_empty())
            .map(|w| w.iter().copied().filter(|&b| b != 0).collect())
            .collect();
        rm_f(&[&taken]);
        msg_mark_delivered(n, &ids);
    }
    if !took {
        return false;
    }
    agent_mail_render(n);
    atmux_quiet(&[o("set-option"), o("-u"), o("-t"), os(&win(n)), o("@pulsar-alert")]);
    true
}

/// mail_cancel <session>: mail taken back before typing, renamed away, so a
/// hook can't take it too.
fn mail_cancel(n: &[u8]) {
    for m in mail_paths(n) {
        let c = cat(&[&m, b".cancel"]);
        if run::status_quiet(Command::new("mv").arg("-f").arg(os(&m)).arg(os(&c))) == 0 {
            rm_f(&[&c]);
        }
    }
}

/// mail_clear <session>: nothing left for a session's hooks to hand over
/// (Human-Driven delivery): its mail (<id>.mail for Claude, beside the
/// record for agy) and the queue an older Pulsar typed in (<session>.inbox).
/// Run where a failure ends the run.
pub(super) fn mail_clear(n: &[u8]) {
    let s = agent_sessions();
    errexit(rm_f(&[&cat(&[&s, b"/", n, b".inbox"]), &cat(&[&s, b"/", n, b".mail"])]));
    let id = hook_id(n).unwrap_or_default();
    if !id.is_empty() {
        errexit(rm_f(&[&cat(&[&env_b("HOME"), b"/", ALERTS_REL, b"/", &id, b".mail"])]));
    }
}

/// agent_deliver <session>: what waits for it, into its prompt as one
/// message, then Enter. Only under Automatic, outside a sandbox, into an
/// agent still running in its pane that asked for bracketed paste (an
/// agent's prompt: a line end stays in the text instead of running a
/// line). The one place the CLI types into a pane.
pub(super) fn agent_deliver(to: &[u8]) -> bool {
    if delivery_mode() != "automatic" {
        return false;
    }
    if session_val(to, "sandbox") == b"on" {
        return false;
    }
    if !deliverable_agent(&session_val(to, "agent")) {
        return false;
    }
    let t = win(to);
    // its agent exited: the pane is a shell now, where the text would run
    if !atmux_out(&[o("display"), o("-p"), o("-t"), os(&t), o("#{@pulsar-exited}")]).1.is_empty() {
        return false;
    }
    if atmux_out(&[o("display-message"), o("-p"), o("-t"), os(&t), o("#{pane_in_mode} #{bracket_paste_flag}")]).1 != b"0 1" {
        return false;
    }
    let (st, pending) = msg_pending(to);
    if st != 0 || pending.is_empty() {
        return false;
    }
    // typed: the mail is taken back first, so a hook can't give it again
    mail_cancel(to);
    let (st, text) = inbox_text(&pending);
    if st != 0 {
        return false;
    }
    let (r, h) = feed(text);
    let mut lb = atmux(&[o("load-buffer"), o("-b"), o("pulsar-message"), o("-")]);
    lb.stdin(Stdio::from(r));
    let st = run::status(&mut lb);
    drop(lb);
    let _ = h.join();
    if st != 0 {
        return false;
    }
    if run::status(&mut atmux(&[o("paste-buffer"), o("-p"), o("-d"), o("-b"), o("pulsar-message"), o("-t"), os(&t)])) != 0 {
        return false;
    }
    run::status(Command::new("sleep").arg("0.2"));
    run::status(&mut atmux(&[o("send-keys"), o("-t"), os(&t), o("Enter")]));
    let mut c = crate::jq::command();
    c.args(["-r", ".id"]);
    let (_, ids) = here(c, &pending, false);
    msg_mark_delivered(to, &mapfile(&ids));
    // it has something to do now: not waiting any more
    atmux_quiet(&[o("set-option"), o("-u"), o("-t"), os(&t), o("@pulsar-alert")]);
    true
}
