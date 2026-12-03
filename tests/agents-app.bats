#!/usr/bin/env bats
# The Agents app (pulsar-agents) and its helpers (pulsar_gui.py; Pulsar
# Settings has its own Rust copy of the ones it used). The window itself,
# its terminals and the diff view need a desktop; what is tested here is
# what it decides: the session name and the command a new session starts
# with, the terminal's colors,
# and how snapshots and diffs read. The window was checked by hand under a
# headless mutter with a stand-in CLI (see the commit).

setup() {
    REPO="${BATS_TEST_DIRNAME}/.."
    APP="${REPO}/scripts/pulsar-agents"
    export HOME="${BATS_TEST_TMPDIR}/home"
    mkdir -p "$HOME"
}

fail() { echo "$*" >&2; return 1; }

# skip where the app can't load (the builder has no GTK); called in the
# test itself, since skip inside `run` or `bash -c` does not skip
need_gtk() {
    python3 -c 'import gi; gi.require_version("Gtk", "4.0"); gi.require_version("Adw", "1"); gi.require_version("Vte", "3.91"); gi.require_version("GtkSource", "5"); from gi.repository import Adw, Vte, GtkSource' 2>/dev/null \
        || skip "no PyGObject GTK 4 / libadwaita / VTE / GtkSourceView here"
}

# python with the app loaded as m
app() {
    python3 - "$APP" <<PY
import importlib.machinery, importlib.util, sys
path = sys.argv[1]; sys.argv = [path]
loader = importlib.machinery.SourceFileLoader("pa", path)
spec = importlib.util.spec_from_loader("pa", loader); m = importlib.util.module_from_spec(spec); loader.exec_module(m)
$1
PY
}

@test "a new session's name comes from its folder, made a valid session name, and never one that is taken" {
    need_gtk
    run app '
print(m.session_name_for("/home/u/code/my app", set()))
print(m.session_name_for("/home/u/code/my app/", {"my-app"}))
print(m.session_name_for("/home/u/code/my app", {"my-app", "my-app-2"}))
print(m.session_name_for("/home/u/-x.y", set()))
print(m.session_name_for("/", set()))
print(bool(m.NAME_OK.match("ok_1-a")), bool(m.NAME_OK.match("-no")), bool(m.NAME_OK.match("a b")), bool(m.NAME_OK.match("")))'
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[0]}" = my-app ]
    [ "${lines[1]}" = my-app-2 ]
    [ "${lines[2]}" = my-app-3 ]
    [ "${lines[3]}" = x-y ]
    [ "${lines[4]}" = session ]
    [ "${lines[5]}" = "True False False False" ]
}

@test "a new session starts with agent run --tmux --new in its folder; worktree, sandbox, title and prompt only when asked" {
    need_gtk
    run env PULSAR_CLI=/usr/bin/pulsar bash -c "$(declare -f app); APP='$APP' app '
print(\" \".join(m.run_argv(\"claude\", \"fix\", \"/home/u/p\")))
print(\" \".join(m.run_argv(\"agy\", \"fix\", \"/home/u/p\", worktree=True, sandbox=True)))
print(\" \".join(m.run_argv(\"codex\", \"fix\", \"/home/u/p\", sandbox=False)))
print(m.run_argv(\"claude\", \"fix\", \"/p\", title=\"Fix it\", prompt=\"fix the tests\")[-4:])'"
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[0]}" = "/usr/bin/pulsar agent run claude --tmux fix --new --dir /home/u/p" ]
    [ "${lines[1]}" = "/usr/bin/pulsar agent run agy --sandbox --tmux fix --new --dir /home/u/p --worktree" ]
    [ "${lines[2]}" = "/usr/bin/pulsar agent run codex --no-sandbox --tmux fix --new --dir /home/u/p" ]
    [ "${lines[3]}" = "['--title', 'Fix it', '--prompt', 'fix the tests']" ]
}

@test "the terminal takes the theme's Ptyxis palette, the variant that matches the desktop's style" {
    need_gtk
    local pal="${BATS_TEST_TMPDIR}/t.palette"
    { printf '[Palette]\nName=T\n\n[Light]\nForeground=#111111\nBackground=#eeeeee\nCursor=#0000ff\n'
      for i in $(seq 0 15); do printf 'Color%d=#0000%02d\n' "$i" "$i"; done
      printf '\n[Dark]\nForeground=#eeeeee\nBackground=#111111\n'
      for i in $(seq 0 15); do printf 'Color%d=#ff00%02d\n' "$i" "$i"; done; } > "$pal"
    printf '[Palette]\nName=Only light\n\n[Light]\nForeground=#111111\nBackground=#eeeeee\n' > "${pal}.broken"
    run app "
fg, bg, cur, colors = m.terminal_palette('$pal', True)
print(fg, bg, cur, len(colors), colors[15])
fg, bg, cur, colors = m.terminal_palette('$pal', False)
print(fg, bg, cur, colors[1])
print(m.terminal_palette('${pal}.broken', True))
print(m.terminal_palette('${BATS_TEST_TMPDIR}/none', True))"
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[0]}" = "#eeeeee #111111 None 16 #ff0015" ]
    [ "${lines[1]}" = "#111111 #eeeeee #0000ff #000001" ]
    [ "${lines[2]}" = None ]
    [ "${lines[3]}" = None ]
}

@test "snapshots read as the session's start or a restart; a diff's summary is git's last --stat line" {
    need_gtk
    run app '
print(m.snapshot_title({"subject": "pulsar: work started 2026-11-18 16:31"}))
print(m.snapshot_title({"subject": "pulsar: work restarted 2026-11-18 17:06"}))
print(m.snapshot_title({"subject": "pulsar: started-by-hand restarted 2026-11-18 17:06"}))
print(m.snapshot_title({}))
print(m.diff_summary(" a.py | 2 +-\n 1 file changed, 1 insertion(+), 1 deletion(-)\n"))
print(m.diff_summary(""))'
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[0]}" = "Session started" ]
    [ "${lines[1]}" = "Session restarted" ]
    [ "${lines[2]}" = "Session restarted" ]
    [ "${lines[3]}" = "Snapshot" ]
    [ "${lines[4]}" = "1 file changed, 1 insertion(+), 1 deletion(-)" ]
    [ "${lines[5]}" = "No changes since the session started" ]
}

@test "the header says where the session works; what it is doing is the dot's and the status bar's" {
    need_gtk
    run env HOME=/home/u bash -c "$(declare -f app); APP='$APP' app '
now = 1_000_000
print(m.header_subtitle({\"agent\": \"claude\", \"state\": \"waiting\", \"waiting_for\": \"Notification\",
                         \"dir\": \"/home/u/p\", \"usage\": {\"context\": 142310}}, now))
print(m.header_subtitle({\"agent\": \"agy\", \"state\": \"running\", \"started\": now - 600, \"dir\": \"/srv/x\", \"usage\": None}, now))
print(m.header_subtitle({\"agent\": None, \"state\": \"ended\"}, now))
print(m.header_subtitle({\"agent\": \"claude\", \"dir\": \"/home/n/rl\", \"machine\": \"talos\"}, now))'"
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[0]}" = "~/p" ] || fail "$output"
    [ "${lines[1]}" = "/srv/x" ] || fail "$output"
    [ "${lines[2]}" = "Started by hand" ] || fail "$output"
    [ "${lines[3]}" = "/home/n/rl on talos" ] || fail "$output"
}

@test "the desktop entry starts the app from the image, under its own icon" {
    local d="${REPO}/system_files/usr/share/applications/digital.arclight.Pulsar.Agents.desktop"
    grep -qx 'Exec=/usr/libexec/pulsar/pulsar-agents' "$d"
    grep -qx 'Icon=digital.arclight.Pulsar.Agents' "$d"
    local i="${REPO}/system_files/usr/share/icons/hicolor"
    [ -f "${i}/scalable/apps/digital.arclight.Pulsar.Agents.svg" ]
    [ -f "${i}/symbolic/apps/digital.arclight.Pulsar.Agents-symbolic.svg" ]
    [ -f "${i}/16x16/apps/digital.arclight.Pulsar.Agents.svg" ]
    [ -f "${i}/32x32/apps/digital.arclight.Pulsar.Agents.svg" ]
    grep -q 'scripts/pulsar-agents ' "${REPO}/Containerfile"
    grep -q 'scripts/pulsar_gui.py ' "${REPO}/Containerfile"
    if command -v desktop-file-validate >/dev/null; then desktop-file-validate "$d"; fi
}

@test "a session started with a prompt is named and titled from it; without one, from its folder" {
    need_gtk
    run app '
print(m.slug_name("Fix the flaky login test!", set()))
print(m.slug_name("Fix the flaky login test", {"fix-the-flaky-login"}))
print(repr(m.slug_name("!!", set())))
print(m.title_from_prompt("Fix the flaky login test in auth so that it passes on CI every single time"))
print(m.title_from_prompt("  short one\nsecond line"))
print(m.session_title({"name": "n", "title": None}), m.session_title({"name": "n", "title": "T"}))'
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[0]}" = fix-the-flaky-login ]
    [ "${lines[1]}" = fix-the-flaky-login-2 ]
    [ "${lines[2]}" = "''" ]
    [ "${lines[3]}" = "Fix the flaky login test in auth so that it…" ]
    [ "${lines[4]}" = "short one" ]
    [ "${lines[5]}" = "n T" ]
}

@test "the sidebar groups sessions by project, newest started first, archived ones left out; a turn moves nothing" {
    need_gtk
    run app '
now = 1_000_000
ss = [{"name": "b", "project": "/p/two", "state": "running", "started": now - 100, "last_active": now - 5},
      {"name": "a", "project": "/p/one", "state": "ended", "last_active": now - 50},
      {"name": "c", "project": "/p/one", "state": "waiting", "started": now - 300, "last_active": now - 2},
      {"name": "d", "worktree_of": "/p/two", "dir": "/p/two/.worktrees/d", "state": "ended", "last_active": now - 9},
      {"name": "e", "project": "/p/three", "state": "ended", "archived": now - 10, "last_active": now}]
def show():
    return " | ".join(p + " " + ",".join(s["name"] for s in g) for p, g in m.project_groups(ss))
print(show())
# turns end and start, activity ticks: the same order
before = show()
ss[0].update(state="waiting", last_active=now + 50); ss[2].update(state="running", last_active=now + 60)
print(show() == before)
# a session started again goes to the top of its project, and takes its project up
ss[2]["started"] = now + 70
print(show())
print(m.project_label("/a/x/app", ["/a/x/app", "/b/y/app"]), m.project_label("/a/x/web", ["/a/x/web"]))'
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[0]}" = "/p/two d,b | /p/one a,c" ] || fail "$output"
    [ "${lines[1]}" = "True" ] || fail "$output"
    [ "${lines[2]}" = "/p/one c,a | /p/two d,b" ] || fail "$output"
    [ "${lines[3]}" = "app (x) web" ] || fail "$output"
}

@test "a row says what a session is doing and since when; a stopped one says so only when it may come back on another conversation" {
    need_gtk
    run env TZ=UTC bash -c "$(declare -f app); APP='$APP' app '
now = 1_000_000
print(m.session_status({\"state\": \"waiting\", \"waiting_for\": \"Notification\", \"last_active\": now - 120}, now))
print(m.session_status({\"state\": \"waiting\", \"waiting_for\": \"Stop\", \"last_active\": now - 10}, now))
print(m.session_status({\"state\": \"running\", \"started\": now - 840}, now))
print(m.session_status({\"state\": \"ended\", \"last_active\": now - 90000}, now))
print(m.session_status({\"state\": \"ended\"}, now))
for s in ({\"agent\": \"claude\"}, {\"agent\": \"opencode\"}, {\"agent\": \"agy\", \"conversation\": \"u\"}, {\"agent\": \"agy\"},
          {\"agent\": \"codex\", \"worktree_of\": \"/r\"}, {\"agent\": \"codex\"}, {\"agent\": None}):
    print(m.resume_note(s))'"
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[0]}" = "Needs you · 2 min ago" ]
    [ "${lines[1]}" = "Your turn" ]
    [ "${lines[2]}" = "Working · 14 min" ]
    [ "${lines[3]}" = "Stopped · yesterday" ]
    [ "${lines[4]}" = "Stopped" ]
    [ "${lines[5]}" = "Resuming" ]
    [ "${lines[6]}" = "Resuming" ]
    [ "${lines[7]}" = "Resuming" ]
    [ "${lines[8]}" = "Resuming this folder's latest conversation" ]
    [ "${lines[9]}" = "Resuming" ]
    [ "${lines[10]}" = "Resuming this folder's latest conversation" ]
    [ "${lines[11]}" = "Starting" ]
}

@test "a session lights up when it stops or waits while another one is on screen" {
    need_gtk
    run app '
before = {"a": {"state": "running"}, "b": {"state": "running"}, "c": {"state": "waiting"}, "d": {"state": "running"},
          "g": {"state": "waiting"}}
after = {"a": {"state": "waiting"}, "b": {"state": "running"}, "c": {"state": "waiting"}, "d": {"state": "ended"},
         "e": {"state": "waiting"}, "g": {"state": "running"}}
print(sorted(m.newly_unseen(before, after, None)))
print(sorted(m.newly_unseen(before, after, "a")))'
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[0]}" = "['a', 'd']" ]
    [ "${lines[1]}" = "['d']" ]
}

@test "a comment on a diff line names the file and the line on its side, for the agent's own prompt" {
    need_gtk
    local d="${BATS_TEST_TMPDIR}/d.diff"
    printf '%s\n' 'diff --git a/x.py b/x.py' 'index 1..2 100644' '--- a/x.py' '+++ b/x.py' '@@ -3,4 +5,5 @@ def f():' \
        ' a' '-b' '+c' '+d' ' e' 'diff --git a/n.txt b/n.txt' 'new file mode 100644' '--- /dev/null' '+++ b/n.txt' \
        '@@ -0,0 +1,2 @@' '+one' '+two' > "$d"
    printf '%s\n' '--- /dev/null' '+++ b/z.txt' '@@ -0,0 +1 @@' '+z' > "${d}2"
    run app "
d = open('$d').read()
print([m.diff_line_ref(d, i) for i in range(17)])
print(m.diff_line_ref(d, 99), m.diff_line_ref(open('${d}2').read(), 3))
print(repr(m.comment_line('x.py', 4, '  why\n not  this? ')))"
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[0]}" = "[None, None, None, None, ('x.py', 5), ('x.py', 5), ('x.py', 4), ('x.py', 6), ('x.py', 7), ('x.py', 8), None, None, None, None, ('n.txt', 1), ('n.txt', 1), ('n.txt', 2)]" ]
    [ "${lines[1]}" = "None ('z.txt', 1)" ]
    [ "${lines[2]}" = "'x.py:4: why not this? '" ]
}

@test "the changes summary counts files and lines, and says what it compares with when there are none" {
    need_gtk
    run app '
print(m.files_summary([{"path": "a", "added": 2, "removed": 1}, {"path": "b", "added": None, "removed": None}], False))
print(m.files_summary([{"path": "a", "added": 1, "removed": 0}], True))
print(m.files_summary([], False))
print(m.files_summary([], True))
print(m.files_summary([], ["--last-turn"]))
print(m.files_summary([], ["--uncommitted"]))
print(" ".join(",".join(x[1]) or "-" for x in m.Rail.SCOPES))'
    [ "$status" -eq 0 ] || fail "$output"
    [[ "${lines[4]}" == "No changes in the agent"*"s last turn" ]] || fail "$output"
    [ "${lines[5]}" = "Nothing uncommitted" ]
    [ "${lines[6]}" = "- --last-turn --uncommitted" ] || fail "$output"
    [ "${lines[0]}" = "2 files · +2 −1" ]
    [ "${lines[1]}" = "1 file · +1 −0" ]
    [ "${lines[2]}" = "No changes since the session started" ]
    [ "${lines[3]}" = "Nothing uncommitted" ]
}

@test "the app remembers what it saw in its own state file, and starts clean from a bad one" {
    need_gtk
    run env XDG_STATE_HOME="${BATS_TEST_TMPDIR}/st" bash -c "$(declare -f app); APP='$APP' app '
d = m.load_state(); print(sorted(d))
d[\"unseen\"] = [\"x\"]; d[\"last\"] = \"x\"; m.save_state(d)
print(m.load_state()[\"last\"], m.load_state()[\"unseen\"])
open(m.STATE_FILE, \"w\").write(\"[1]\"); print(sorted(m.load_state()))
open(m.STATE_FILE, \"w\").write(\"{\\\"shell_open\\\": 5}\"); print(m.load_state()[\"shell_open\"])
open(m.STATE_FILE, \"w\").write(\"{\\\"order\\\": [1]}\"); print(m.load_state()[\"order\"])'"
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[0]}" = "['order', 'projects', 'recent', 'shell_open', 'unseen']" ] || fail "$output"
    [ "${lines[1]}" = "x ['x']" ]
    [ "${lines[2]}" = "['order', 'projects', 'recent', 'shell_open', 'unseen']" ] || fail "$output"
    # which sessions had their shell panel open: a list, or none
    [ "${lines[3]}" = "[]" ] || fail "$output"
    # the sidebar's order: a mapping, or none
    [ "${lines[4]}" = "{}" ] || fail "$output"
    [ -f "${BATS_TEST_TMPDIR}/st/pulsar/agents-app.json" ]
}

@test "an archived session says when it will be deleted" {
    need_gtk
    run app '
now = 10 * 86400
for a in (now, now - 86400, now - 5 * 86400 - 10, now - 6 * 86400, now - 7 * 86400, now - 30 * 86400):
    print(m.deleted_in(a, now, 7))'
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[0]}" = "deleted in 7 days" ]
    [ "${lines[1]}" = "deleted in 6 days" ]
    [ "${lines[2]}" = "deleted in 2 days" ]
    [ "${lines[3]}" = "deleted tomorrow" ]
    [ "${lines[4]}" = "deleted today" ]
    [ "${lines[5]}" = "deleted today" ]
    # kept for good: nothing to say
    run app 'print(repr(m.deleted_in(0, 10 * 86400, 0)))'
    [ "$output" = "''" ] || fail "$output"
}

@test "Preferences: how long archived sessions are kept is the app's own; anything else falls back to a week" {
    need_gtk
    run app '
class W: pass
w = W()
for v in (1, 30, 0, 5, "x", None):
    w.state = {"tidy_days": v} if v is not None else {}
    print(m.Agents.tidy_days(w))'
    [ "$status" -eq 0 ] || fail "$output"
    [ "$(echo "$output" | paste -sd' ')" = "1 30 0 7 7 7" ] || fail "$output"
}

@test "Preferences: Delivery is Human-Driven or Automatic, read from agent settings and saved through the CLI, its subtitle saying what it does; Announce New Sessions likewise" {
    need_gtk
    run app '
m.Adw.init()
calls = []
m.run = lambda argv, cb=None, *a, **k: calls.append(argv[1:])
class W:
    def tidy_days(self): return 7
p = m.Preferences(W())
calls.clear()
p._loaded(True, "{\"installed\": [\"claude\"], \"default\": \"claude\", \"sandbox\": \"off\", \"push\": \"off\", \"messages\": \"on\", \"message_cap\": 10, \"delivery\": \"automatic\", \"announce\": \"on\"}")
print(p.delivery.get_selected(), p.delivery.get_subtitle(), p.introduce.get_active(), calls)
p.delivery.set_selected(0)
p.introduce.set_active(False)
print(p.delivery.get_subtitle())
print(calls)
p._loaded(True, "{\"installed\": [], \"messages\": \"off\", \"delivery\": \"bogus\"}")
print(p.delivery.get_selected(), p.delivery.get_visible(), p.introduce.get_visible())'
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[0]}" = "1 A message goes in when the agent finishes its turn True []" ] || fail "$output"
    [ "${lines[1]}" = "A message waits in the Inbox until you paste it in" ] || fail "$output"
    [ "${lines[2]}" = "[['agent', 'messages', 'delivery', 'human'], ['agent', 'messages', 'announce', 'off']]" ] || fail "$output"
    [ "${lines[3]}" = "0 False False" ] || fail "$output"
}

# python with pulsar_gui loaded as g (Gio only: runs where GTK isn't)
gui() {
    python3 -c 'import gi; from gi.repository import Gio' 2>/dev/null || skip "no PyGObject here"
    python3 - "${REPO}/scripts" <<PY
import sys; sys.path.insert(0, sys.argv[1]); import pulsar_gui as g
$1
PY
}

@test "meters: Claude's context against its model's window; a whole million reads 1M" {
    run gui '
print(g.context_window("claude-opus-5-5"), g.context_window("claude-fable-5-2"), g.context_window("claude-sonnet-4-6"),
      g.context_window("claude-sonnet-4-6[1m]"), g.context_window("gpt-5"))
m = g.session_meter({"agent": "claude", "usage": {"context": 142310, "model": "claude-opus-5-5"}})
print(m["context"], m["window"], round(m["percent"], 1))
print(g.session_meter({"agent": "claude", "usage": None}), g.session_meter({"agent": "claude", "usage": {"context": 0}}))'
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[0]}" = "1000000 1000000 200000 1000000 None" ]
    [ "${lines[1]}" = "142310 1000000 14.2" ]
    [ "${lines[2]}" = "None None" ]
}

@test "meters: Codex's last token_count gives the context, its window, and both limits by their length" {
    local h="${BATS_TEST_TMPDIR}/h" d="${BATS_TEST_TMPDIR}/proj"
    mkdir -p "${h}/.codex/sessions/2026/11/18" "${h}/.codex/sessions/2026/11/17" "$d"
    { printf '{"type":"session_meta","payload":{"cwd":"%s"}}\n' "$d"
      printf '{"type":"turn_context","payload":{"approval_policy":"untrusted","sandbox_policy":{"type":"read-only"}}}\n'
      printf '{"type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"total_tokens":10},"model_context_window":100},"rate_limits":null}}\n'
      printf '{"type":"turn_context","payload":{"approval_policy":"never","sandbox_policy":{"type":"danger-full-access"}}}\n'
      printf '{"type":"event_msg","payload":{"type":"agent_message"}}\n'
      printf '{"type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"total_tokens":96000},"model_context_window":272000},"rate_limits":{"primary":{"used_percent":23.5,"window_minutes":300,"resets_at":5},"secondary":{"used_percent":41,"window_minutes":10080,"resets_at":9}}}}\n'
      printf '{"type":"event_msg","payload":{"type":"token_count","info":null,"rate_limits":null}}\n'
      printf '{"type":"event_msg","payload":{"type":"agent_message","message":"token_count","info":{"last_token_usage":{"total_tokens":1}}}}\n'
      # a new turn under way, its settings changed twice, nothing counted yet: the newest settings
      printf '{"type":"turn_context","payload":{"approval_policy":"untrusted","sandbox_policy":{"type":"read-only"}}}\n'
      printf '{"type":"turn_context","payload":{"approval_policy":"on-request","sandbox_policy":{"type":"workspace-write"}}}\n'; } \
        > "${h}/.codex/sessions/2026/11/18/rollout-a.jsonl"
    mkdir -p "${h}/zero/.codex/sessions/2026/11/18"
    { printf '{"type":"session_meta","payload":{"cwd":"%s"}}\n' "$d"
      printf '{"type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"total_tokens":0},"model_context_window":9},"rate_limits":null}}\n'; } \
        > "${h}/zero/.codex/sessions/2026/11/18/rollout-z.jsonl"
    printf '{"type":"session_meta","payload":{"cwd":"/elsewhere"}}\n{"type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"total_tokens":1},"model_context_window":2}}}\n' \
        > "${h}/.codex/sessions/2026/11/17/rollout-b.jsonl"
    touch "${h}/.codex/sessions/2026/11/17/rollout-b.jsonl"
    # the usual order: a turn's settings, then its count
    local d2="${BATS_TEST_TMPDIR}/proj2"; mkdir -p "$d2"
    { printf '{"type":"session_meta","payload":{"cwd":"%s"}}\n' "$d2"
      printf '{"type":"turn_context","payload":{"approval_policy":"never","sandbox_policy":{"type":"danger-full-access"}}}\n'
      printf '{"type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"total_tokens":7},"model_context_window":70},"rate_limits":null}}\n'; } \
        > "${h}/.codex/sessions/2026/11/17/rollout-c.jsonl"
    run env HOME="$h" bash -c "$(declare -f gui); REPO='$REPO' gui '
m = g.session_meter({\"agent\": \"codex\", \"dir\": \"$d\", \"sandbox\": \"off\"})
print(m[\"context\"], m[\"window\"], round(m[\"percent\"]))
print([(l[\"label\"], l[\"percent\"], l[\"resets_at\"]) for l in m[\"limits\"]], m[\"mode\"])
print(g._window_label(60), g._window_label(2880), g.session_meter({\"agent\": \"codex\", \"dir\": \"$d2\", \"sandbox\": \"off\"})[\"mode\"])
print(g.session_meter({\"agent\": \"codex\", \"dir\": \"/nowhere\", \"sandbox\": \"off\"}))
import os; os.environ[\"CODEX_HOME\"] = \"$h/zero/.codex\"
print(g.session_meter({\"agent\": \"codex\", \"dir\": \"$d\", \"sandbox\": \"off\"}))'"
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[0]}" = "96000 272000 35" ]
    [ "${lines[1]}" = "[('5-hour', 23.5, 5), ('Weekly', 41.0, 9)] {'approval': 'on-request', 'sandbox': 'workspace-write'}" ] || fail "$output"
    [ "${lines[2]}" = "1-hour 2-day {'approval': 'never', 'sandbox': 'danger-full-access'}" ] || fail "$output"
    [ "${lines[3]}" = None ]
    [ "${lines[4]}" = None ]
}

@test "meters: Antigravity's conversation database holds the tokens in context and the window, as protobuf" {
    local h="${BATS_TEST_TMPDIR}/h"
    mkdir -p "${h}/.gemini/antigravity-cli/conversations"
    run env HOME="$h" bash -c "$(declare -f gui); REPO='$REPO' gui '
import sqlite3, os
def vi(n):
    b = b\"\"
    while True:
        c = n & 0x7f; n >>= 7
        b += bytes([c | (0x80 if n else 0)])
        if not n: return b
def ld(f, b): return vi(f << 3 | 2) + vi(len(b)) + b
def iv(f, n): return vi(f << 3) + vi(n)
cw = iv(1, 402012) + iv(4, 512000)
blob = ld(1, iv(2, 7) + ld(9, iv(3, 1) + ld(10, cw)))
db = os.path.expanduser(\"~/.gemini/antigravity-cli/conversations/c1.db\")
c = sqlite3.connect(db); c.execute(\"create table gen_metadata (idx integer primary key, data blob)\")
c.execute(\"insert into gen_metadata values (1, ?)\", (ld(1, ld(9, ld(10, iv(1, 5) + iv(4, 10)))),))
c.execute(\"insert into gen_metadata values (2, ?)\", (blob,)); c.commit(); c.close()
print(g.pb_get(blob, 1, 9, 10) == cw, g.pb_fields(iv(1, 300) + ld(2, b\"hi\")))
m = g.session_meter({\"agent\": \"agy\", \"conversation\": \"c1\", \"sandbox\": \"off\"})
print(m[\"context\"], m[\"window\"], round(m[\"percent\"]))
print(g.session_meter({\"agent\": \"agy\", \"conversation\": \"nope\", \"sandbox\": \"off\"}), g.session_meter({\"agent\": \"agy\"}))'"
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[0]}" = "True [(1, 300), (2, b'hi')]" ]
    [ "${lines[1]}" = "402012 512000 79" ]
    [ "${lines[2]}" = "None None" ]
}

@test "meters: opencode's last assistant message with tokens: input plus the cache, read and written" {
    local h="${BATS_TEST_TMPDIR}/h"
    mkdir -p "${h}/.local/share/opencode"
    run env HOME="$h" bash -c "$(declare -f gui); REPO='$REPO' gui '
import sqlite3, os, json
db = os.path.expanduser(\"~/.local/share/opencode/opencode.db\")
c = sqlite3.connect(db); c.execute(\"create table session_message (id text, session_id text, type text, data text)\")
rows = [(\"m1\", \"ses_a\", \"assistant\", {\"tokens\": {\"input\": 5, \"output\": 1, \"cache\": {\"read\": 0, \"write\": 0}}}),
        (\"m2\", \"ses_b\", \"assistant\", {\"tokens\": {\"input\": 999, \"output\": 1}}),
        (\"m3\", \"ses_a\", \"assistant\", {\"tokens\": {\"input\": 1200, \"output\": 300, \"cache\": {\"read\": 40000, \"write\": 800}}}),
        (\"m4\", \"ses_a\", \"user\", {\"text\": \"hi\"})]
c.executemany(\"insert into session_message values (?, ?, ?, ?)\", [(a, b, t, json.dumps(d)) for a, b, t, d in rows]); c.commit(); c.close()
m = g.session_meter({\"agent\": \"opencode\", \"conversation\": \"ses_a\", \"sandbox\": \"off\"})
print(m[\"context\"], m[\"window\"], m[\"percent\"])'"
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[0]}" = "42000 None None" ]
}

@test "meters: a sandboxed session's agent files are read from its sandbox home first" {
    run env PULSAR_SANDBOX_HOMES=/box HOME=/home/u bash -c "$(declare -f gui); REPO='$REPO' gui '
print([str(p) for p in g.agent_homes({\"agent\": \"codex\", \"sandbox\": \"on\"})])
print([str(p) for p in g.agent_homes({\"agent\": \"codex\", \"sandbox\": \"off\"})])
print(g.resets_in(1000 + 7500, 1000), g.resets_in(10, 1000))'"
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[0]}" = "['/box/codex', '/home/u']" ]
    [ "${lines[1]}" = "['/home/u', '/box/codex']" ]
    [ "${lines[2]}" = "resets in 2 h 5 min resets now" ]
}

@test "the status bar names Claude's model the way people say it, and a whole million as 1M" {
    need_gtk
    run app '
print(m.model_name("claude-opus-5-5"), "|", m.model_name("claude-fable-5-2"), "|", m.model_name("gpt-5.1-codex"), "|", m.model_name(None))
print(m.short_tokens(1_000_000), m.short_tokens(1_500_000), m.short_tokens(272000))
print(m.context_text({"context": 142310, "window": 1_000_000, "percent": 14.231}), "|", m.context_text({"context": 42000}))'
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[0]}" = "Opus 5.5 | Fable 5.2 | gpt-5.1-codex | " ]
    [ "${lines[1]}" = "1M 1.5M 272k" ]
    [ "${lines[2]}" = "142k of 1M · 14% | 42k" ]
}

@test "a session's icon comes from its name alone, and only from the reviewed list of shapes" {
    run gui '
a = g.session_icon("fix-the-flaky-login"); print(a == g.session_icon("fix-the-flaky-login"), a != g.session_icon("gui"))
seen = set()
for k in range(4000):
    o, i, t, h1, h2 = g.session_icon(f"s{k}")
    assert (o, i) in g.ICON_PAIRS, (o, i)
    assert 0 <= t < g.ICON_TURNS.get(i, 1), (i, t)
    assert 0 <= h1 < 360 and 60 <= (h2 - h1) % 360 <= 150, (h1, h2)
    seen.add((o, i))
print(len(seen) == len(g.ICON_PAIRS), len(g.ICON_PAIRS))
print(sorted(g.ICON_OUTLINES), sorted(g.ICON_INSIDES))
print([p for p in g.ICON_PAIRS if p[0] == "circle"])
print(g.session_icon("gui"))'
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[0]}" = "True True" ]
    [ "${lines[1]}" = "True 22" ]
    # the reviewed list: no triangle or octagon, nothing long and round-ended, no pair of dots
    [ "${lines[2]}" = "['circle', 'diamond', 'hexagon', 'squircle'] ['dot', 'grid', 'half', 'orbit', 'quarter', 'ring']" ]
    [ "${lines[3]}" = "[('circle', 'half'), ('circle', 'quarter'), ('circle', 'orbit'), ('circle', 'grid')]" ]
    # pinned: the same name keeps its icon across versions
    [ "${lines[4]}" = "('hexagon', 'orbit', 7, 108, 184)" ]
}

@test "disk: sizes read as Files says them; amber when tight, red when suspend won't fit" {
    run gui '
print([g.human_bytes(b) for b in (0, 999, 1536, 43459411968, 85094682624, 1_200_000_000_000, None)])
need = 17_094_934_528
print(g.disk_level(85e9, need), g.disk_level(30e9, need), g.disk_level(17e9, need), g.disk_level(4e9, None),
      g.disk_level(19e9, None), g.disk_level(21e9, None), g.disk_level(None, need))'
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[0]}" = "['0 B', '999 B', '1.5 KB', '43 GB', '85 GB', '1.2 TB', '0 B']" ]
    [ "${lines[1]}" = "ok low critical critical low ok ok" ]
}

@test "other machines' sessions join the list renamed name@machine; their commands go through pulsar machine exec there" {
    run gui '
local = [{"name": "fix", "dir": "/p"}]
remote = {"machines": [{"name": "mag", "ok": True}],
          "sessions": [{"name": "fix", "machine": "mag", "dir": "/p", "title": None}, {"name": "x"}]}
m = g.merge_machine_sessions(local, remote)
print([(s["name"], s.get("real_name"), s.get("machine")) for s in m])
S = {s["name"]: s for s in m}
print(" ".join(g.agent_argv(S, "attach", "fix@mag")[1:]))
print(" ".join(g.agent_argv(S, "sessions", "--title", "fix@mag", "t")[1:]))
print(" ".join(g.agent_argv(S, "attach", "fix")[1:]))
print(g.session_title(S["fix@mag"]), g.merge_machine_sessions(local, None) == local)
# a session here named like a subcommand: the subcommand is never taken for it
S["diff"] = {"name": "diff"}
print(" ".join(g.agent_argv(S, "diff", "fix@mag", "--files")[1:]))'
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[5]}" = "machine --no-connect exec mag -- agent diff fix --files" ] || fail "$output"
    [ "${lines[0]}" = "[('fix', None, None), ('fix@mag', 'fix', 'mag')]" ]
    [ "${lines[1]}" = "machine --no-connect exec mag -- agent attach fix" ]
    [ "${lines[2]}" = "machine --no-connect exec mag -- agent sessions --title fix t" ]
    [ "${lines[3]}" = "agent attach fix" ]
    [ "${lines[4]}" = "fix True" ]
}

@test "a project on another machine is its own group, headed with the machine's name" {
    run gui '
a = {"project": "/home/n/rl", "machine": "mag"}; b = {"project": "/home/n/rl"}
print(g.session_project(a), g.session_project(b), g.split_project("mag:/home/n/rl"), g.split_project("/x"), g.split_project("/srv/a:b"))
ps = ["mag:/home/n/rl", "/home/n/rl", "box:/srv/a/app", "box:/srv/b/app"]
print([g.project_label(p, ps) for p in ps])
print([p for p, _ in g.project_groups([a, b])])'
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[0]}" = "mag:/home/n/rl /home/n/rl ('mag', '/home/n/rl') (None, '/x') (None, '/srv/a:b')" ]
    [ "${lines[1]}" = "['rl · mag', 'rl', 'app (a) · box', 'app (b) · box']" ]
    [ "${lines[2]}" = "['/home/n/rl', 'mag:/home/n/rl']" ] || [ "${lines[2]}" = "['mag:/home/n/rl', '/home/n/rl']" ]
}

@test "another machine's sessions are remembered as it last listed them, and shown, dimmed, while it doesn't answer" {
    run gui '
import json
remote = {"machines": [{"name": "talos", "ok": True}, {"name": "mag", "ok": False, "error": "No route to host"}],
          "sessions": [{"name": "train", "machine": "talos", "agent": "claude", "state": "running", "dir": "/h/rl",
                        "usage": {"context": 5}, "account": "n@work.example"}, {"name": "old", "machine": "talos", "archived": 7}]}
seen = g.remember_machines({"mag": {"at": 50, "sessions": [{"name": "fix", "agent": "codex", "dir": "/h/p"}]}}, remote, 100)
print(json.dumps(seen, sort_keys=True))
# talos answers again without its session: what it says now is what is kept
print(json.dumps(g.remember_machines(seen, {"machines": [{"name": "talos", "ok": True}], "sessions": []}, 200)["talos"]))
# a failed answer changes nothing
print(g.remember_machines(seen, None, 300) == seen)
out = g.merge_machine_sessions([{"name": "here"}], remote, seen, ["talos", "mag"])
print(json.dumps([[s["name"], s.get("state"), s.get("offline"), s.get("seen_at")] for s in out]))
# before the first answer: checking; a machine no longer set up: gone
out = g.merge_machine_sessions([], None, seen, ["mag"])
print(json.dumps([[s["name"], s.get("offline")] for s in out]))
print(g.session_status(out[0], 50 + 7200 + 10))
print(g.session_status(dict(out[0], offline="unreachable"), 50 + 7200 + 10))'
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[0]}" = '{"mag": {"at": 50, "sessions": [{"agent": "codex", "dir": "/h/p", "name": "fix"}]}, "talos": {"at": 100, "sessions": [{"account": "n@work.example", "agent": "claude", "dir": "/h/rl", "last_active": null, "name": "train", "project": null, "sandbox": null, "started": null, "title": null, "usage": {"context": 5}, "worktree_of": null}]}}' ] || fail "${lines[0]}"
    [ "${lines[1]}" = '{"at": 200, "sessions": []}' ] || fail "${lines[1]}"
    [ "${lines[2]}" = True ]
    [ "${lines[3]}" = '[["here", null, null, null], ["train@talos", "running", null, null], ["old@talos", null, null, null], ["fix@mag", "offline", "unreachable", 50]]' ] || fail "${lines[3]}"
    [ "${lines[4]}" = '[["fix@mag", "checking"]]' ] || fail "${lines[4]}"
    [ "${lines[5]}" = "Checking mag…" ] || fail "${lines[5]}"
    [ "${lines[6]}" = "mag isn't answering · seen 2 h ago" ] || fail "${lines[6]}"
}

@test "a machine that didn't answer says why: no connection, or the key" {
    run gui '
seen = {"t": {"at": 50, "sessions": [{"name": "s"}]}}
for why in ("closed", "refused", "unreachable", None):
    s = g.merge_machine_sessions([], {"machines": [{"name": "t", "ok": False, "why": why}], "sessions": []}, seen, ["t"])[0]
    print(s["offline"] + ": " + g.session_status(s, 60))'
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[0]}" = "closed: Not connected to t" ] || fail "$output"
    [ "${lines[1]}" = "refused: t didn't get your SSH key" ] || fail "$output"
    [[ "${lines[2]}" == "unreachable: t isn't answering"* ]] || fail "$output"
    [[ "${lines[3]}" == "unreachable: t isn't answering"* ]] || fail "$output"
}

# the app's connecting, without its window: RUNS is what it would run
connecting() {
    app '
import types, json
m.Adw.init()
RUNS, REFRESHED, SAID = [], [], []
m.run = lambda argv, *a: RUNS.append(argv[1:])
m.GLib.idle_add = lambda f, *a: f()
names = ("refresh", "_ask_machines", "_may_connect", "_reconnect", "_fronted", "_set_locked", "_remote_listed",
         "_key_toast", "retry_machines", "_show_offline", "_exited")
W = type("W", (), {n: getattr(m.Agents, n) for n in names})
w = W()
w.front, w.locked, w.held, w.machines, w.remote, w._remote_busy, w._ticks = True, False, set(), ["t"], None, None, 0
w.key_toasts, w.state, w._local, w.sessions, w.current = {}, {}, [], {}, None
w.is_active = lambda: w.front
w._seen = lambda *a: None
w._apply = lambda *a: None
w._listed = lambda *a: None
w.remember = lambda **k: w.state.update(k)
w._now = lambda: 1000
w.offline_page = types.SimpleNamespace(set_title=lambda t: SAID.append(t), set_description=lambda t: SAID.append(t))
w.toasts = types.SimpleNamespace(add_toast=lambda t: SAID.append(t.get_title()))
def answer(**r):
    w._remote_listed(True, json.dumps({"machines": [dict({"name": "t"}, **r)], "sessions": []}))
def polls():
    out = [" ".join(a) for a in RUNS if a[0] == "machine"]
    del RUNS[:]
    return out
'"$1"
}

@test "connecting: only with the window in front and the screen unlocked; otherwise an open connection or none" {
    need_gtk
    run connecting '
w.front = False; w.refresh(); print(polls()); answer(ok=False, why="closed")
print(polls())
w.front = True; w._fronted(); print(polls()); answer(ok=False, why="unreachable")
w.locked = True; w._ticks = 0; w.refresh(); print(polls()); answer(ok=False, why="closed")
w._set_locked(False); print(polls()); answer(ok=True)
w._fronted(); print(polls())
w.front = False; w._ticks = 0; w.refresh(); w.front = True; polls(); answer(ok=False, why="closed"); print(polls())'
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[0]}" = "['machine --no-connect sessions --json']" ] || fail "$output"
    [ "${lines[1]}" = "[]" ] || fail "$output"
    [ "${lines[2]}" = "['machine sessions --json']" ] || fail "$output"
    [ "${lines[3]}" = "['machine --no-connect sessions --json']" ] || fail "$output"
    [ "${lines[4]}" = "['machine sessions --json']" ] || fail "$output"
    [ "${lines[5]}" = "[]" ] || fail "$output"
    [ "${lines[6]}" = "['machine sessions --json']" ] || fail "$output"
}

@test "connecting: a refused key isn't asked for again, the window's focus coming back included, until Try Again" {
    need_gtk
    run connecting '
w.refresh(); polls()
w._fronted(); w.retry_machines("t"); print(polls())
answer(ok=False, why="refused"); print(sorted(w.held), SAID[-1])
w._fronted(); print(polls())
w._set_locked(False); print(polls())
w._ticks = 0; w.refresh(); print(polls()); answer(ok=False, why="closed")
print(w.remote["machines"][0]["why"], sorted(w.held))
w.retry_machines("t"); w.refresh(); print(polls()); answer(ok=False, why="refused")
w._ticks = 0; w.refresh(); w.retry_machines("t"); print(sorted(w.held)); answer(ok=True); print(sorted(w.held))'
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[0]}" = "[]" ] || fail "asked twice at once: $output"
    [ "${lines[1]}" = "['t'] t didn&apos;t get your SSH key" ] || fail "$output"
    [ "${lines[2]}" = "[]" ] || fail "asked on focus: $output"
    [ "${lines[3]}" = "[]" ] || fail "asked on unlock: $output"
    [ "${lines[4]}" = "['machine sessions --json --hold t']" ] || fail "$output"
    [ "${lines[5]}" = "refused ['t']" ] || fail "$output"
    [ "${lines[6]}" = "['machine sessions --json']" ] || fail "$output"
    [ "${lines[7]}" = "['t']" ] || fail "Try Again during a try cleared the hold: $output"
    [ "${lines[8]}" = "[]" ] || fail "$output"
}

@test "connecting: the offline page says which it is; a machine with no sessions kept gets a toast instead" {
    need_gtk
    run connecting '
w.state = {"machines_seen": {"t": {"sessions": [{"name": "s"}]}}}
w._key_toast("t"); print(SAID)
w.rows, w.title = {}, types.SimpleNamespace(set_title=lambda t: None, set_subtitle=lambda t: None)
w.list = w.banner = w.overlay = w.rail = w.status = w.split = w.term_stack = types.SimpleNamespace(
    set_revealed=lambda *a: None, set_show_sidebar=lambda *a: None, set_session=lambda *a: None,
    update=lambda *a: None, set_show_content=lambda *a: None, set_visible_child_name=lambda *a: None)
w._actions_for = lambda s: None
for why in ("closed", "refused", "unreachable"):
    del SAID[:]
    w._show_offline("s@t", {"name": "s@t", "real_name": "s", "machine": "t", "state": "offline", "offline": why})
    print(" / ".join(SAID))
term = types.SimpleNamespace(name="s@t")
w.sessions, w._ticks = {"s@t": {"machine": "t"}}, 2
w._exited(term, 0); print(w._ticks)'
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[0]}" = "[]" ] || fail "$output"
    [[ "${lines[1]}" == "Not connected to t / "*"when this window is in front." ]] || fail "$output"
    [[ "${lines[2]}" == "t didn't get your SSH key / "*"won't ask again until you click Try Again." ]] || fail "$output"
    [[ "${lines[3]}" == "t isn't answering / "*"another network." ]] || fail "$output"
    # a remote session's terminal ended: the listing it asks for is this
    # poll's first, which asks the other machines too (tick 1 of 3)
    [ "${lines[4]}" = 1 ] || fail "$output"
}

@test "connecting: a full connection keeps the machine's sessions as they last were, not offline" {
    need_gtk
    run connecting '
w.refresh()
w._remote_listed(True, json.dumps({"machines": [{"name": "t", "ok": True}], "sessions": [{"name": "s", "machine": "t", "state": "running"}]}))
answer(ok=False, why="full")
print(w.remote["machines"][0]["ok"], [s["name"] for s in w.remote["sessions"]])
answer(ok=False, why="full")
print(w.remote["machines"][0]["ok"], [s["name"] for s in w.remote["sessions"]])
w.remote = None
answer(ok=False, why="full")
print(w.remote["machines"][0]["ok"], w.remote["sessions"])
print(m.session_status({"state": "offline", "offline": "full", "machine": "t"}, 1))
w.rows, w.title = {}, types.SimpleNamespace(set_title=lambda t: None, set_subtitle=lambda t: None)
w.list = w.banner = w.overlay = w.rail = w.status = w.split = w.term_stack = types.SimpleNamespace(
    set_revealed=lambda *a: None, set_show_sidebar=lambda *a: None, set_session=lambda *a: None,
    update=lambda *a: None, set_show_content=lambda *a: None, set_visible_child_name=lambda *a: None)
w._actions_for = lambda s: None
del SAID[:]
w._show_offline("s@t", {"name": "s@t", "machine": "t", "state": "offline", "offline": "full"})
print(SAID[0])'
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[0]}" = "True ['s']" ] || fail "$output"
    [ "${lines[1]}" = "True ['s']" ] || fail "$output"
    [ "${lines[2]}" = "False []" ] || fail "$output"
    [ "${lines[3]}" = "The connection to t is full" ] || fail "$output"
    [ "${lines[4]}" = "The connection to t is full" ] || fail "$output"
}

@test "a machine answering again isn't news: no unseen dot for what its sessions were doing meanwhile" {
    run gui '
before = {"a@m": {"state": "offline"}, "b": {"state": "running"}}
after = {"a@m": {"state": "waiting"}, "b": {"state": "waiting"}}
print(sorted(g.newly_unseen(before, after, None)))'
    [ "$output" = "['b']" ] || fail "$output"
}

@test "agent_argv: the first session named decides where a command runs; a title after it can't move it" {
    run gui '
ss = {"here": {"name": "here"}, "bar@m": {"name": "bar@m", "machine": "m", "real_name": "bar"}}
print(g.agent_argv(ss, "sessions", "--title", "here", "bar@m")[1:])
print(g.agent_argv(ss, "sessions", "--title", "bar@m", "here")[1:])
print(g.agent_argv(ss, "diff", "nobody")[1:])'
    [ "${lines[0]}" = "['agent', 'sessions', '--title', 'here', 'bar@m']" ] || fail "$output"
    [ "${lines[1]}" = "['machine', '--no-connect', 'exec', 'm', '--', 'agent', 'sessions', '--title', 'bar', 'here']" ] || fail "$output"
    [ "${lines[2]}" = "['agent', 'diff', 'nobody']" ] || fail "$output"
}

@test "a new session's name avoids the repository's branches and worktrees, which --worktree would reuse" {
    local r="${BATS_TEST_TMPDIR}/repo"
    mkdir -p "$r" && git -C "$r" init -q && git -C "$r" -c user.name=t -c user.email=t@t commit -q --allow-empty -m x
    git -C "$r" branch fix-the-login; git -C "$r" branch other; mkdir -p "$r/.worktrees/old-one"
    mkdir -p "$r/sub"
    run gui "
r = '$r'
print(sorted(g.repo_names(r)))
print(sorted(g.repo_names(r + '/sub')))
print(g.slug_name('Fix the login', g.repo_names(r)))
print(sorted(g.repo_names('${BATS_TEST_TMPDIR}')))"
    [ "$status" -eq 0 ] || fail "$output"
    [[ "${lines[0]}" == "['fix-the-login', "*"'old-one', 'other']" ]] || fail "$output"
    [ "${lines[1]}" = "${lines[0]}" ] || fail "$output"
    [ "${lines[2]}" = fix-the-login-2 ] || fail "$output"
    [ "${lines[3]}" = "[]" ] || fail "$output"
}

@test "the app: typing while scrolled back leaves scrollback once; modifiers, Escape, Ctrl+C and arrows stay tmux's" {
    need_gtk
    run app '
sent = []
# not waited for (spawn_async): the window never waits on tmux
m.GLib.spawn_sync = lambda *a, **k: (_ for _ in ()).throw(AssertionError("waited on tmux"))
m.GLib.spawn_async = lambda argv, **k: sent.append(argv)
class T: scrolled = True
class W:
    def _pane(self, t): return "%3"
w, t = W(), T()
m.Agents._term_key(w, None, m.Gdk.KEY_Shift_L, 0, m.Gdk.ModifierType(0), t)
m.Agents._term_key(w, None, m.Gdk.KEY_Escape, 0, m.Gdk.ModifierType(0), t)
m.Agents._term_key(w, None, m.Gdk.KEY_Up, 0, m.Gdk.ModifierType(0), t)
m.Agents._term_key(w, None, m.Gdk.KEY_Page_Up, 0, m.Gdk.ModifierType(0), t)
m.Agents._term_key(w, None, m.Gdk.KEY_c, 0, m.Gdk.ModifierType.CONTROL_MASK, t)
print(len(sent), t.scrolled)
m.Agents._term_key(w, None, m.Gdk.KEY_a, 0, m.Gdk.ModifierType(0), t)
print(len(sent), t.scrolled, " ".join(sent[0][-3:]))
m.Agents._term_key(w, None, m.Gdk.KEY_b, 0, m.Gdk.ModifierType(0), t)
print(len(sent))'
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[0]}" = "0 True" ] || fail "$output"
    [ "${lines[1]}" = "1 False %3 #{pane_in_mode} send -X -t %3 cancel" ] || fail "$output"
    [ "${lines[2]}" = 1 ] || fail "$output"
}

@test "the launcher: a name typed before Start is the session's title, and its name is made from it" {
    need_gtk
    run app '
import os
m.Gtk.init()
m.run = lambda *a, **k: None
started = []
class W:
    sessions = {"login-fix": {}}
    state = {"projects": {}, "recent": []}
    def started(self, *a): started.append(a)
L = m.Launcher(W())
L.agents, L.default_agent = ["claude"], "claude"
L.agent.set_model(m.Gtk.StringList.new(["Claude Code"]))
L._set(os.environ["BATS_TEST_TMPDIR"])
L.buffer.set_text("Fix the flaky login test")
L.name.set_text("  Login   fix ")
L._go()
name, agent, title, argv = started[-1]
print(name, "|", title, "|", L.name.get_text() == "")
L.buffer.set_text("Fix the flaky login test")
L._go()
print(started[-1][0], "|", started[-1][2])'
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[0]}" = "login-fix-2 | Login fix | True" ] || fail "$output"
    [ "${lines[1]}" = "fix-the-flaky-login | Fix the flaky login test" ] || fail "$output"
}

@test "the app: a renamed session's icon comes from its icon seed, else its name" {
    need_gtk
    run app '
m.Gtk.init()
i = m.SessionIcon("work", 34); a = i.icon
i.set_glyph("work:1a2b3c4d"); b = i.icon
print(a == m.session_icon("work"), b == m.session_icon("work:1a2b3c4d"), a != b)'
    [ "$status" -eq 0 ] || fail "$output"
    [ "$output" = "True True True" ] || fail "$output"
}


@test "the app's wheel: tmux's history when scrolled back or in a shell; the wheel itself, at the pointer, to an agent that asked for SGR mouse; else nothing; never arrow keys" {
    need_gtk
    run app '
w = m.wheel_command
print(w("%1", True, 3, True, True, True, (5, 7)))
print(w("%1", False, 2, True, False, False, (1, 1)))
print(repr(w("%1", True, 2, False, True, True, (5, 7))))
print(repr(w("%1", False, 1, False, True, True, (5, 7))))
print(w("%1", True, 3, False, False, False, (1, 1)))
print(w("%1", True, 3, False, False, True, (1, 1)), w("%1", False, 3, False, False, False, (1, 1)))'
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[0]}" = "['send', '-X', '-t', '%1', '-N', '3', 'scroll-up']" ] || fail "$output"
    [ "${lines[1]}" = "['send', '-X', '-t', '%1', '-N', '2', 'scroll-down']" ] || fail "$output"
    [ "${lines[2]}" = "['send', '-t', '%1', '-l', '\x1b[<64;5;7M\x1b[<64;5;7M']" ] || fail "$output"
    [ "${lines[3]}" = "['send', '-t', '%1', '-l', '\x1b[<65;5;7M']" ] || fail "$output"
    [ "${lines[4]}" = "['copy-mode', '-e', '-t', '%1', ';', 'send', '-X', '-t', '%1', '-N', '3', 'scroll-up']" ] || fail "$output"
    [ "${lines[5]}" = "None None" ] || fail "$output"
}

@test "the app's wheel, on real tmux: a shell's history scrolls; an agent tracking the mouse gets SGR wheel reports at the pointer" {
    need_gtk
    command -v tmux >/dev/null || skip "needs tmux"
    export TMUX_TMPDIR="$BATS_TEST_TMPDIR"
    local S="wheel-$$" got="${BATS_TEST_TMPDIR}/got"
    tmux -L "$S" -f /dev/null new-session -d -s sh -x 80 -y 20 "seq 1 300; sleep 60"
    # an agent that turns on mouse reports (1000 + SGR 1006) and keeps what it reads
    tmux -L "$S" new-session -d -s ag -x 80 -y 20 "python3 -c 'import os,sys,tty; tty.setraw(0); os.write(1, b\"\x1b[?1000h\x1b[?1006h\"); f=open(\"$got\",\"wb\")
while True:
    b=os.read(0,64)
    if not b: break
    f.write(b); f.flush()'"
    sleep 0.5
    run app '
import subprocess
S = "'"$S"'"
def tm(*a): return subprocess.run(["tmux", "-L", S, *a], capture_output=True, text=True).stdout.strip()
for target in ("=sh:", "=ag:"):
    pane = tm("display", "-p", "-t", target, "#{pane_id}")
    mode, mouse, sgr, alt = tm("display", "-p", "-t", pane, "#{pane_in_mode} #{mouse_any_flag} #{mouse_sgr_flag} #{alternate_on}").split()
    cmd = m.wheel_command(pane, True, 2, mode == "1", mouse == "1" and sgr == "1", alt == "1", (12, 4))
    subprocess.run(["tmux", "-L", S, *cmd])
import time; time.sleep(0.5)
print(tm("display", "-p", "-t", "=sh:", "#{pane_in_mode} #{scroll_position}"))'
    local got_bytes; got_bytes=$(cat -v "$got" 2>/dev/null)
    tmux -L "$S" kill-server
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[-1]}" = "1 2" ] || fail "the shell didn't scroll: $output"
    [ "$got_bytes" = '^[[<64;12;4M^[[<64;12;4M' ] || fail "the agent got '$got_bytes'"
}

# a stand-in window with the app's own shell panel methods
shell_win='
import os
m.Gtk.init()
spawned = []
m.Vte.Terminal.spawn_async = lambda self, flags, cwd, argv, env, *a: spawned.append((cwd, argv, env))
names = [n for n in vars(m.Agents) if n.startswith("_shell") or n in ("new_shell", "_all_shells", "_term_key", "_show_shell")]
W = type("W", (), {n: vars(m.Agents)[n] for n in names})
w = W()
w.shells, w.current, w.state, w.terms = {}, "a", {}, {}
w.shell_stack, w.shell_box, w.shell_dot = m.Gtk.Stack(), m.Gtk.Box(visible=False), m.Gtk.Box(visible=False)
w.shell_tabs = m.Adw.TabBar()
w.shell_toggle = m.Gtk.ToggleButton()
w._color = lambda t: None
d = os.environ["BATS_TEST_TMPDIR"]
os.environ["SHELL"] = "/bin/zsh"
'

@test "the shell panel: a login shell in the session's folder, or on its machine through pulsar machine shell, in tabs; outside the agents' tmux" {
    need_gtk
    run app "$shell_win"'
a = w._shell_start({"name": "a", "dir": d})
w._shell_start({"name": "a", "dir": d})
w._shell_start({"name": "b@talos", "machine": "talos", "dir": "/home/n/proj"})
w._shell_start({"name": "c", "dir": "/no/such/dir"})
for cwd, argv, env in spawned:
    print(cwd == d, cwd == os.path.expanduser("~"), argv[1:] if argv[0] == m.PULSAR else argv, "TMUX=" in env)
print({k: v.get_n_pages() for k, v in sorted(w.shells.items())}, a.page.get_title() == os.path.basename(d))'
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[0]}" = "True False ['/bin/zsh', '-l'] True" ] || fail "$output"
    [ "${lines[1]}" = "True False ['/bin/zsh', '-l'] True" ] || fail "$output"
    [ "${lines[2]}" = "False True ['machine', '--no-connect', 'shell', 'talos', '--dir', '/home/n/proj'] True" ] || fail "$output"
    [ "${lines[3]}" = "False True ['/bin/zsh', '-l'] True" ] || fail "$output"
    [ "${lines[4]}" = "{'a': 2, 'b@talos': 1, 'c': 1} True" ] || fail "$output"
}

@test "the shell panel: a hidden shell that finishes a command or rings marks its tab and the button; looking clears it" {
    need_gtk
    run app "$shell_win"'
one = w._shell_start({"name": "a", "dir": d})
two = w._shell_start({"name": "a", "dir": d})
# panel hidden: a command finished in the first
w._shell_attention(one)
print(one.page.get_needs_attention(), w.shell_dot.get_visible())
# the panel shown, on the second tab: the first still marked, no dot on the button
w.shell_box.set_visible(True); w._shell_dot()
print(one.page.get_needs_attention(), w.shell_dot.get_visible())
# the tab you are looking at is never marked
w._shell_attention(two)
print(two.page.get_needs_attention())
# selecting the first clears it
w.shells["a"].set_selected_page(one.page)
print(one.page.get_needs_attention())'
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[0]}" = "True True" ] || fail "$output"
    [ "${lines[1]}" = "True False" ] || fail "$output"
    [ "${lines[2]}" = "False" ] || fail "$output"
    [ "${lines[3]}" = "False" ] || fail "$output"
}

@test "the shell panel: exit closes its tab; the last one gone hides the panel; archiving ends a session's shells; Ctrl+\` and Ctrl+Shift+\`" {
    need_gtk
    run app "$shell_win"'
one = w._shell_start({"name": "a", "dir": d})
two = w._shell_start({"name": "a", "dir": d})
w.shell_toggle.set_active(True)
w._shell_exited(two)
print(w.shells["a"].get_n_pages(), two.dead, w.shell_toggle.get_active())
w._shell_exited(one)
print(w.shells["a"].get_n_pages(), w.shell_toggle.get_active())
w._shell_start({"name": "b", "dir": d})
w._shell_close("b"); w._shell_close("nope")
print(sorted(w.shells))
acts = []
w.activate_action = lambda name, p: acts.append(name)
class T: scrolled = False
for key, mods in ((m.Gdk.KEY_grave, m.Gdk.ModifierType.CONTROL_MASK),
                  (m.Gdk.KEY_asciitilde, m.Gdk.ModifierType.CONTROL_MASK | m.Gdk.ModifierType.SHIFT_MASK)):
    print(w._term_key(None, key, 0, mods, T()))
print(acts)'
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[0]}" = "1 True True" ] || fail "$output"
    [ "${lines[1]}" = "0 False" ] || fail "$output"
    [ "${lines[2]}" = "['a']" ] || fail "$output"
    [ "${lines[3]}" = "True" ] && [ "${lines[4]}" = "True" ] || fail "$output"
    [ "${lines[5]}" = "['win.shell', 'win.shell-new']" ] || fail "$output"
}

@test "a shell's tab is named for its folder: from bash's user@host:path title, else its folder; a program's own title as it is" {
    need_gtk
    run app '
import os
h = os.path.expanduser("~")
for title, cwd in (("proto@cherenkov:~/projects/arclight/pulsar", ""), ("proto@cherenkov:~", ""),
                   ("me@box:/tmp/x y/", ""), ("", h + "/code/site"), ("", h), ("", ""), ("vim notes.md", h + "/a")):
    print(repr(m.shell_tab_title(title, cwd)))'
    [ "$status" -eq 0 ] || fail "$output"
    [ "$output" = "'pulsar'
'~'
'x y'
'site'
'~'
'~'
'vim notes.md'" ] || fail "$output"
}

@test "the shell panel is shown or hidden per session, as you left it there; the session's own focus stands on switching" {
    need_gtk
    run app "$shell_win"'
w.sessions = {"a": {"name": "a", "dir": d}, "b": {"name": "b", "dir": d}}
w.shell_toggle.connect("toggled", lambda b: w._show_shell(b.get_active()))
# open in a
w.current = "a"; w._shell_sync(w.sessions["a"]); w.shell_toggle.set_active(True)
print(w.state["shell_open"], w.shell_box.get_visible())
# to b: hidden there
w.current = "b"; w._shell_sync(w.sessions["b"])
print(w.shell_toggle.get_active(), w.shell_box.get_visible(), w.state["shell_open"])
# back to a: shown again, its shell as it was
w.current = "a"; w._shell_sync(w.sessions["a"])
print(w.shell_toggle.get_active(), w.shell_box.get_visible(), w.shells["a"].get_n_pages())
# hidden in a: remembered
w.shell_toggle.set_active(False)
print(w.state["shell_open"])
# archiving forgets it
w.shell_toggle.set_active(True); w._shell_close("a")
print(w.state["shell_open"])'
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[0]}" = "['a'] True" ] || fail "$output"
    [ "${lines[1]}" = "False False ['a']" ] || fail "$output"
    [ "${lines[2]}" = "True True 1" ] || fail "$output"
    [ "${lines[3]}" = "[]" ] || fail "$output"
    [ "${lines[4]}" = "[]" ] || fail "$output"
}

@test "a hidden view of another machine's session stops counting toward its size there, marked once per change by its tag" {
    need_gtk
    run app '
m.Gtk.init()
calls = []
m.GLib.spawn_async = lambda argv, **k: calls.append(list(argv))
W = type("W", (), {"_sizes": m.Agents._sizes, "spawn": m.Agents.spawn, "_spawned": None})
w = W()
w.sessions = {"a": {"name": "a"}, "b@talos": {"name": "b@talos", "machine": "talos"}}
w.term_stack, w.terms = m.Gtk.Stack(), {}
w._client_tty = lambda t: "/dev/pts/9"
envs = {}
def term(name):
    t = m.Gtk.Box(); t.dead = False; t.name = name
    t.spawn_async = lambda flags, cwd, argv, env, *a: envs.__setitem__(name, env)
    t.grab_focus = lambda: None
    w.terms[name] = t; w.term_stack.add_child(t); w.term_stack.set_visible_child(t)
    return t
w._terminal = term
a = w.spawn("a", ["x"]); b = w.spawn("b@talos", ["y"])
print([e for e in envs["a"] if "TAG" in e], [e.split("=")[0] for e in envs["b@talos"] if "TAG" in e])
tag = b.view_tag
b.sized = True
w._sizes()                       # b on screen, as it started: nothing to say
print(len([c for c in calls if c[0] != "tmux"]))
w.term_stack.set_visible_child(a); w._sizes(); w._sizes()
remote = [c for c in calls if c[0] != "tmux"]
print(remote == [[m.PULSAR, "machine", "--no-connect", "exec", "talos", "--", "agent", "sizes", "--view", tag, "hidden"]])
w.term_stack.set_visible_child(b); w._sizes()
print([c[-1] for c in calls if c[0] != "tmux"])
# the local one is still marked here, by its tty, never through a machine
print(all(c[:3] == ["tmux", "-L", m.TMUX_SOCKET] for c in calls if c[0] == "tmux"), len([c for c in calls if c[0] == "tmux"]) > 0)
c = m.VIEW_TAG; print(c != "" and all(ch.isalnum() for ch in c))'
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[0]}" = "[] ['PULSAR_AGENT_VIEW_TAG']" ] || fail "$output"
    [ "${lines[1]}" = "0" ] || fail "$output"
    [ "${lines[2]}" = "True" ] || fail "$output"
    [ "${lines[3]}" = "['hidden', 'shown']" ] || fail "$output"
    [ "${lines[4]}" = "True True" ] || fail "$output"
    [ "${lines[5]}" = "True" ] || fail "$output"
}

@test "a terminal's right-click menu: Copy once something is selected, Paste; Select All only in a shell, which keeps its own scrollback" {
    need_gtk
    run app '
m.Gtk.init()
ctx = m.GLib.MainContext.default()
def items(t):
    mm = t.get_context_menu_model()
    return [mm.get_item_attribute_value(i, "action").get_string() for i in range(mm.get_n_items())]
agent, shell = m.Vte.Terminal(), m.Vte.Terminal()
m.term_menu(agent); m.term_menu(shell, select_all=True)
win = m.Gtk.Window(child=shell); win.present()
while ctx.pending(): ctx.iteration(False)
print(items(agent), items(shell))
copy = shell.menu_actions.lookup_action("copy")
print(copy.get_enabled())
shell.feed(b"hello there\r\n")
while ctx.pending(): ctx.iteration(False)
shell.select_all()
while ctx.pending(): ctx.iteration(False)
print(copy.get_enabled())
seen = []
shell.copy_clipboard_format = lambda f: seen.append(f)
shell.paste_clipboard = lambda: seen.append("paste")
copy.activate(None); shell.menu_actions.lookup_action("paste").activate(None)
print(seen == [m.Vte.Format.TEXT, "paste"])
shell.unselect_all()
while ctx.pending(): ctx.iteration(False)
print(copy.get_enabled())
# the app'"'"'s own terminals have it: an agent'"'"'s, and a shell tab'"'"'s
W = type("W", (), {"_terminal": m.Agents._terminal, "_shell_start": m.Agents._shell_start, "_shell_view": m.Agents._shell_view,
                   "_shell_spawned": lambda *a: None})
w = W()
w.term_stack, w.terms, w.shells, w.shell_stack = m.Gtk.Stack(), {}, {}, m.Gtk.Stack()
for n in ("_now", "_color", "_exited", "_drew", "_term_key", "_term_scroll", "_shell_exited", "_shell_prop", "_shell_attention",
          "_shell_selected", "_shell_closing", "_shell_emptied", "_shell_moved"):
    setattr(w, n, lambda *a: None)
m.Vte.Terminal.spawn_async = lambda *a: None
print(items(w._terminal("a")), items(w._shell_start({"name": "a", "dir": "/"})))'
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[0]}" = "['term.copy', 'term.paste'] ['term.copy', 'term.paste', 'term.select-all']" ] || fail "$output"
    [ "${lines[1]}" = "False" ] || fail "$output"
    [ "${lines[2]}" = "True" ] || fail "$output"
    [ "${lines[3]}" = "True" ] || fail "$output"
    [ "${lines[4]}" = "False" ] || fail "$output"
    [ "${lines[5]}" = "['term.copy', 'term.paste'] ['term.copy', 'term.paste', 'term.select-all']" ] || fail "$output"
}

@test "ports: the servers working in a folder, by their socket's port; not the agents' own, not elsewhere, not a worktree's in the project's" {
    local P="${BATS_TEST_TMPDIR}/proc"
    mkdir -p "${P}/net"
    # listening (0A) on 5173 (v4) and 4321 (v6), a connection (01) on 9999
    printf '  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n' > "${P}/net/tcp"
    printf '   0: 0100007F:1435 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 111 1\n' >> "${P}/net/tcp"
    printf '   1: 0100007F:270F 0100007F:9999 01 00000000:00000000 00:00000000 00000000  1000        0 333 1\n' >> "${P}/net/tcp"
    printf '   2: 0100007F:A7B3 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 444 1\n' >> "${P}/net/tcp"
    printf '   3: 0100007F:0050 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 555 1\n' >> "${P}/net/tcp"
    printf '   4: 0100007F:1F90 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 666 1\n' >> "${P}/net/tcp"
    printf '  sl  local_address                         remote_address                        st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n' > "${P}/net/tcp6"
    printf '   0: 00000000000000000000000001000000:10E1 00000000000000000000000000000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 222 1\n' >> "${P}/net/tcp6"
    local F="${BATS_TEST_TMPDIR}/proj"
    mkdir -p "${F}/web" "${F}/.worktrees/fix" "${BATS_TEST_TMPDIR}/elsewhere"
    # proc <pid> <comm> <cwd> <socket inode>...
    proc() {
        local d="${P}/$1"; mkdir -p "${d}/fd"; printf '%s\n' "$2" > "${d}/comm"; ln -s "$3" "${d}/cwd"
        local i=3 n; shift 3
        for n in "$@"; do ln -s "socket:[${n}]" "${d}/fd/${i}"; i=$((i + 1)); done
        ln -s /dev/null "${d}/fd/0"
    }
    proc 10 node "${F}/web" 111 333             # a dev server below the folder, and a connection
    proc 11 MainThread "$F" 222                 # another, in the folder itself, on v6
    proc 12 agy "$F" 444                        # the agent's own port
    proc 13 python3 "${F}/.worktrees/fix" 555   # a worktree session's server
    proc 14 node "${BATS_TEST_TMPDIR}/elsewhere" 555
    mkdir -p "${F}-two"
    proc 15 node "${F}-two" 666                 # a folder whose name only starts the same
    run gui "
P, F = '${P}', '${F}'
print(g.folder_ports(F, skip=[F + '/.worktrees'], proc=P))
print([p for p, _, _ in g.folder_ports(F, proc=P)])
print([p for p, _, _ in g.folder_ports(F + '/.worktrees/fix', proc=P)])
print(g.folder_ports(F + '-other', proc=P), g.folder_ports('', proc=P))"
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[0]}" = "[(4321, 11, 'MainThread'), (5173, 10, 'node')]" ] || fail "$output"
    [ "${lines[1]}" = "[80, 4321, 5173]" ] || fail "$output"
    [ "${lines[2]}" = "[80]" ] || fail "$output"
    [ "${lines[3]}" = "[] []" ] || fail "$output"
}

@test "the status bar: the account the agent signs in with, the folder's ports, and the scratch folder once it holds something or the disk is tight" {
    need_gtk
    run app '
import types
m.Gtk.init()
m.run = lambda *a, **k: None
asked = []
m.folder_ports = lambda d, skip=(), proc="/proc": asked.append((d, list(skip))) or [(5173, 42, "node"), (4321, 43, "MainThread"), (8000, 44, "python3"), (9000, 45, "x")]
disk = types.SimpleNamespace(data={"free": 80_000_000_000, "suspend_need": 17_000_000_000},
                             session_bytes=lambda n: {"big": 3_100_000_000, "small": 5_000_000}.get(n, 0),
                             widget=m.Gtk.MenuButton())
win = types.SimpleNamespace(disk=disk, rail_toggle=m.Gtk.ToggleButton(), agent_argv=lambda *a: ["true"])
sb = m.StatusBar(win)
def kids(box):
    out, c = [], box.get_first_child()
    while c is not None:
        out.append(c); c = c.get_next_sibling()
    return out
now = 1_000_000
base = {"agent": "claude", "state": "running", "started": now - 60, "dir": "/p/app"}
sb.update(dict(base, name="big", account="me@work.example"), now)
print(sb.want[sb.account], sb.account_label.get_label(), sb.account.get_tooltip_text())
print([b.get_label() if isinstance(b, m.Gtk.Button) else b.get_label() for b in kids(sb.port_btns)], asked)
print(sb.want[sb.scratch], sb.scratch_label.get_label(), sb.scratch.has_css_class("low"))
# a little scratch, no account, a worktree session: hidden, and its own folder only
asked.clear()
sb.update(dict(base, name="small", worktree_of="/p/app", dir="/p/app/.worktrees/w"), now + 10)
print(sb.want[sb.account], sb.want[sb.scratch], asked)
# the disk gets tight: shown anyway, with what is free, in the warning color
disk.data = {"free": 12_000_000_000, "suspend_need": 17_000_000_000}
sb.update(dict(base, name="small"), now + 20)
print(sb.want[sb.scratch], sb.scratch_label.get_label(), sb.scratch.has_css_class("critical"))
# another machine: its account, said where; no ports or scratch from here
asked.clear(); disk.data = {"free": 80_000_000_000, "suspend_need": 0}
sb.update(dict(base, name="t@talos", machine="talos", account="n@work.example"), now + 30)
print(sb.account.get_tooltip_text(), sb.want[sb.ports], sb.want[sb.scratch], asked)
# sandboxed: its network is its own
sb.update(dict(base, name="sb", sandbox="on"), now + 40)
print(sb.want[sb.ports], asked)'
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[0]}" = "True me@work.example Claude Code is signed in as me@work.example" ] || fail "$output"
    [ "${lines[1]}" = "[':5173', ':4321', ':8000', '+1'] [('/p/app', ['/p/app/.worktrees'])]" ] || fail "$output"
    [ "${lines[2]}" = "True Scratch 3.1 GB False" ] || fail "$output"
    [ "${lines[3]}" = "False False [('/p/app/.worktrees/w', [])]" ] || fail "$output"
    [ "${lines[4]}" = "True Scratch 5.0 MB True" ] || fail "$output"
    [ "${lines[5]}" = "Claude Code is signed in as n@work.example on talos False False []" ] || fail "$output"
    [ "${lines[6]}" = "False []" ] || fail "$output"
}

@test "the status bar: what the agent may do without asking, in a few words; the warning color when it never asks" {
    need_gtk
    run app '
import types
m.Gtk.init()
m.run = lambda *a, **k: None
m.folder_ports = lambda *a, **k: []
print(m.mode_label("claude", "default")[:2], m.mode_label("claude", "bypassPermissions")[:2], m.mode_label("claude", "newMode")[:2])
print(m.mode_label("codex", {"approval": "on-request", "sandbox": "workspace-write"})[:2],
      m.mode_label("codex", {"approval": None, "sandbox": "danger-full-access"})[:2])
print(m.mode_label("agy", "auto"), m.mode_label("claude", None), m.mode_label("codex", {"approval": None, "sandbox": None}))
print(m.session_meter({"agent": "claude", "usage": {"context": 5, "model": "claude-opus-5-5", "mode": "plan"}})["mode"])
disk = types.SimpleNamespace(data={}, session_bytes=lambda n: 0, widget=m.Gtk.MenuButton())
sb = m.StatusBar(types.SimpleNamespace(disk=disk, rail_toggle=m.Gtk.ToggleButton(), agent_argv=lambda *a: ["true"]))
base = {"name": "a", "agent": "claude", "state": "running", "started": 1, "dir": "/p"}
sb.update(dict(base, meter={"context": 5, "window": 10, "mode": "acceptEdits"}), 100)
print(sb.want[sb.mode], sb.mode_label.get_label(), sb.mode.has_css_class("warn"), sb.mode.get_tooltip_text())
sb.update(dict(base, meter={"context": 5, "window": 10, "mode": "bypassPermissions"}), 200)
print(sb.mode_label.get_label(), sb.mode.has_css_class("warn"))
sb.update(dict(base, meter={"context": 5, "window": 10, "mode": "plan"}), 300)
print(sb.mode.has_css_class("warn"))
sb.update(dict(base, agent="agy", meter={"context": 5, "window": 10}), 400)
print(sb.want[sb.mode], sb.mode.get_visible())'
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[0]}" = "('Asks first', False) ('Never asks', True) ('newMode', False)" ] || fail "$output"
    [ "${lines[1]}" = "('Asks if needed · project only', False) ('full access', True)" ] || fail "$output"
    [ "${lines[2]}" = "None None None" ] || fail "$output"
    [ "${lines[3]}" = "plan" ] || fail "$output"
    [ "${lines[4]}" = "True Edits without asking False Claude Code's permission mode: acceptEdits" ] || fail "$output"
    [ "${lines[5]}" = "Never asks True" ] || fail "$output"
    [ "${lines[6]}" = "False" ] || fail "$output"
    [ "${lines[7]}" = "False False" ] || fail "$output"
}

@test "the sidebar's order: groups and sessions where you put them; new ones on top; a session stays in its own group" {
    run gui '
now = 1000
ss = [{"name": "a1", "project": "/a", "started": now - 1}, {"name": "a2", "project": "/a", "started": now - 2},
      {"name": "a3", "project": "/a", "started": now - 3}, {"name": "b1", "project": "/b", "started": now - 10},
      {"name": "c1", "project": "/c", "started": now - 20}]
show = lambda order=None: " | ".join(p + " " + ",".join(s["name"] for s in g) for p, g in g.project_groups([dict(x) for x in ss], order))
print(show())
order = {"projects": ["/c", "/a", "/gone"], "sessions": {"/a": ["a3", "a1", "a2"]}}
print(show(order))
# a new session and a new project, not in the order yet: on top
ss.append({"name": "a4", "project": "/a", "started": now}); ss.append({"name": "d1", "project": "/d", "started": now})
print(show(order))
print(show({"projects": "junk", "sessions": ["junk"]}) == show())
print(g.moved(["x", "y", "z"], "z", step=-1), g.moved(["x", "y", "z"], "x", step=-1), g.moved(["x", "y", "z"], "x", step=9),
      g.moved(["x", "y", "z"], "z", before="x"), g.moved(["x", "y", "z"], "x", after="z"), g.moved(["x", "y"], "q", step=1))'
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[0]}" = "/a a1,a2,a3 | /b b1 | /c c1" ] || fail "$output"
    [ "${lines[1]}" = "/b b1 | /c c1 | /a a3,a1,a2" ] || fail "$output"
    [ "${lines[2]}" = "/d d1 | /b b1 | /c c1 | /a a4,a3,a1,a2" ] || fail "$output"
    [ "${lines[3]}" = "True" ] || fail "$output"
    [ "${lines[4]}" = "['x', 'z', 'y'] ['x', 'y', 'z'] ['y', 'z', 'x'] ['z', 'x', 'y'] ['y', 'z', 'x'] ['x', 'y']" ] || fail "$output"
}

@test "moving in the sidebar: up and down within its group, a group among groups; Alt+arrows in the list move it; the order is kept" {
    need_gtk
    run app '
import types
m.Gtk.init()
proj = {"a1": "/a", "a2": "/a", "a3": "/a", "b1": "/b"}
W = type("W", (), {n: vars(m.Agents)[n] for n in ("move_session", "move_group", "_groups", "_list_key")})
w = W()
w.sessions = {n: {"name": n, "project": p, "started": 100 - i} for i, (n, p) in enumerate(proj.items())}
w.state = {"order": {}}
saved = []
w._order_changed = lambda name=None, project=None: saved.append((name, project))
m.save_state = lambda d: None
w.move_session("a3", before="a1")
w.move_group("/b", step=-1)
w.move_session("b1", step=-1)                      # alone in its group: nothing to do
print(w.state["order"], saved)
print([(p, [s["name"] for s in g]) for p, g in w._groups()])
# the keys, on the row the keyboard is on
class S:
    def __init__(self, n): self.name = n
class P:
    def __init__(self, p): self.project = p
m.SessionRow, m.ProjectRow = S, P
focus = [S("a1")]
w.list = types.SimpleNamespace(get_focus_child=lambda: focus[0])
A, SH = m.Gdk.ModifierType.ALT_MASK, m.Gdk.ModifierType.SHIFT_MASK
print(w._list_key(None, m.Gdk.KEY_Up, 0, A), w._list_key(None, m.Gdk.KEY_Up, 0, 0), w._list_key(None, m.Gdk.KEY_Left, 0, A))
print([s["name"] for s in dict(w._groups())["/a"]])
w._list_key(None, m.Gdk.KEY_Up, 0, A | SH)             # its group, up
print(w.state["order"]["projects"], [s["name"] for s in dict(w._groups())["/a"]])
focus[0] = P("/a"); w._list_key(None, m.Gdk.KEY_Down, 0, A)  # a heading: its group, down again
print(w.state["order"]["projects"])'
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[0]}" = "{'sessions': {'/a': ['a3', 'a1', 'a2']}, 'projects': ['/b', '/a']} [('a3', None), (None, '/b')]" ] || fail "$output"
    [ "${lines[1]}" = "[('/b', ['b1']), ('/a', ['a3', 'a1', 'a2'])]" ] || fail "$output"
    [ "${lines[2]}" = "True False False" ] || fail "$output"
    [ "${lines[3]}" = "['a1', 'a3', 'a2']" ] || fail "$output"
    [ "${lines[4]}" = "['/a', '/b'] ['a1', 'a3', 'a2']" ] || fail "$output"
    [ "${lines[5]}" = "['/b', '/a']" ] || fail "$output"
}

@test "a dragged row leaves the list and a placeholder its size holds its place; the drop puts it where the placeholder is" {
    need_gtk
    run app '
m.Gtk.init()
R = [("project", "/a"), ("session", "a1", "/a"), ("gap",), ("session", "a2", "/a"), ("session", "a3", "/a"),
     ("project", "/b"), ("session", "b1", "/b")]
print(m.order_from_rows(R, "session", "a3"), m.order_from_rows(R, "session", "a1"))
G = [("gap",), ("project", "/a"), ("session", "a1", "/a"), ("project", "/b"), ("session", "b1", "/b"), ("project", "/c")]
print(m.order_from_rows(G, "project", "/b"))
class S(m.Gtk.ListBoxRow):
    def __init__(self, n): super().__init__(); self.name = n
m.SessionRow = S
names = vars(m.Agents)
W = type("W", (), {n: names[n] for n in ("_drag_begin", "_drag_end", "_drag_drop", "_gap_to", "_next_shown", "_prev_shown",
                                         "_rows_in_list", "_project_of", "_groups")})
w = W()
proj = {"a1": "/a", "a2": "/a", "a3": "/a", "b1": "/b"}
w.sessions = {n: {"name": n, "project": p, "started": 100 - i} for i, (n, p) in enumerate(proj.items())}
w.state, w.gap, w._drag, w._hidden, w._shape = {"order": {}}, None, None, [], None
w.list = m.Gtk.ListBox()
rows = {}
for r in (m.ProjectRow("/a", "a", False), S("a1"), S("a2"), S("a3"), m.ProjectRow("/b", "b", False), S("b1")):
    w.list.append(r); rows[getattr(r, "name", None) or r.project] = r
rebuilt, moved = [], []
w._rebuild = lambda: rebuilt.append(1)
w._order_changed = lambda name=None, project=None: moved.append((name, project))
m.save_state = lambda d: None
show = lambda: " ".join("[ ]" if isinstance(r, m.DropGap) else ("-" if not r.get_visible() else "") + (getattr(r, "name", None) or "#" + r.project[1:]) for r in w._rows_in_list())
w._drag_begin("session", "a3"); print(show())
w._gap_to(rows["a1"]); print(show())
w._gap_to(rows["a1"]); print(show())                     # already there: nothing moves
w._gap_to(rows["a1"], after=True); print(show())
print(w._drag_drop(), w.state["order"], moved, show(), len(rebuilt))
# a group: its heading and sessions leave together
w._drag_begin("project", "/b"); print(show())
w._gap_to(rows["/a"]); w._drag_drop(); print(w.state["order"]["projects"], show())
# a drag that ends without a drop puts everything back
w._drag_begin("session", "a2"); w._gap_to(rows["a1"]); w._drag_end(); print(show())'
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[0]}" = "['a1', 'a3', 'a2'] ['a1', 'a2', 'a3']" ] || fail "$output"
    [ "${lines[1]}" = "['/b', '/a', '/c']" ] || fail "$output"
    [ "${lines[2]}" = "#a a1 a2 [ ] -a3 #b b1" ] || fail "$output"
    [ "${lines[3]}" = "#a [ ] a1 a2 -a3 #b b1" ] || fail "$output"
    [ "${lines[4]}" = "#a [ ] a1 a2 -a3 #b b1" ] || fail "$output"
    [ "${lines[5]}" = "#a a1 [ ] a2 -a3 #b b1" ] || fail "$output"
    [ "${lines[6]}" = "True {'sessions': {'/a': ['a1', 'a3', 'a2']}} [('a3', None)] #a a1 a2 a3 #b b1 1" ] || fail "$output"
    [ "${lines[7]}" = "#a a1 a2 a3 [ ] -#b -b1" ] || fail "$output"
    [ "${lines[8]}" = "['/b', '/a'] #a a1 a2 a3 #b b1" ] || fail "$output"
    [ "${lines[9]}" = "#a a1 a2 a3 #b b1" ] || fail "$output"
}

@test "the status bar holds what fits, each segment whole: the least needed give way first, and come back with room" {
    need_gtk
    run app '
import types
m.Gtk.init()
m.run = lambda *a, **k: None
m.folder_ports = lambda *a, **k: [(5173, 1, "node")]
disk = types.SimpleNamespace(data={"free": 80_000_000_000, "suspend_need": 0},
                             session_bytes=lambda n: 3_100_000_000, widget=m.Gtk.MenuButton())
sb = m.StatusBar(types.SimpleNamespace(disk=disk, rail_toggle=m.Gtk.ToggleButton(), agent_argv=lambda *a: ["true"]))
sb.update({"name": "a", "agent": "claude", "state": "running", "started": 1, "dir": "/p", "account": "someone@work.example",
           "meter": {"context": 5, "window": 10, "mode": "acceptEdits"}}, 100)
sb._branch(True, "fix-login-redirect\n", "a")
H = m.Gtk.Orientation.HORIZONTAL
segs = {"scratch": sb.scratch, "branch": sb.branch, "mode": sb.mode, "account": sb.account, "ports": sb.ports}
for g in segs.values(): g.set_visible(True)
full = sb.widget.measure(H, -1)[1]
wid = {n: g.measure(H, -1)[1] for n, g in segs.items()}
def at(width):
    sb.outer.get_width = lambda: width
    sb.widget.get_width = lambda: 0
    sb._slack = 0
    sb._fit_key = None
    sb._fit()
    return [n for n, g in segs.items() if g.get_visible()]
print(at(full + 50))
print(at(full - wid["scratch"]))
print(at(full - wid["scratch"] - wid["branch"]))
print(at(200))
print(at(full + 50))
# no ellipsis on what may be cut: whole or not at all
print(sb.account_label.get_ellipsize() == m.Pango.EllipsizeMode.NONE, sb.branch_label.get_ellipsize() == m.Pango.EllipsizeMode.NONE)
# a low disk: its scratch folder is the last to go
disk.data = {"free": 2_000_000_000, "suspend_need": 17_000_000_000}
sb.update({"name": "a", "agent": "claude", "state": "running", "started": 1, "dir": "/p", "account": "someone@work.example",
           "meter": {"context": 5, "window": 10, "mode": "acceptEdits"}}, 200)
print([g is sb.scratch for g in sb._optional()][-1], sb.scratch_label.get_label())'
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[0]}" = "['scratch', 'branch', 'mode', 'account', 'ports']" ] || fail "$output"
    [ "${lines[1]}" = "['branch', 'mode', 'account', 'ports']" ] || fail "$output"
    [ "${lines[2]}" = "['mode', 'account', 'ports']" ] || fail "$output"
    [ "${lines[3]}" = "[]" ] || fail "$output"
    [ "${lines[4]}" = "['scratch', 'branch', 'mode', 'account', 'ports']" ] || fail "$output"
    [ "${lines[5]}" = "True True" ] || fail "$output"
    [ "${lines[6]}" = "True Scratch 3.1 GB" ] || fail "$output"
}

@test "a row's classes are touched only when its state changes, so a poll doesn't restyle every row" {
    need_gtk
    run app '
m.Gtk.init()
b = m.Gtk.Box(); changes = []
b.connect("notify::css-classes", lambda *a: changes.append(1))
for on in (True, True, True, False, False, True):
    m.set_class(b, "needs", on)
print(len(changes), b.has_css_class("needs"))'
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[0]}" = "3 True" ] || fail "$output"
}

@test "one session listing at a time: a poll during one asks again once, after it" {
    need_gtk
    run app '
asked = []
m.run = lambda argv, done, *d: asked.append(argv)
class F: pass
f = F(); f.machines = []; f._remote_busy = None; f.listed_once = True
class Quiet:
    def __getattr__(self, _n): return lambda *a, **k: None
f.list_error, f.empty = Quiet(), Quiet()
f.refresh = lambda: m.Agents.refresh(f)
f._listed = lambda ok, out: m.Agents._listed(f, ok, out)
f._apply = lambda found: None
f.refresh(); f.refresh(); f.refresh()
print(len(asked))
idle = []
m.GLib.idle_add = lambda fn, *a, **k: idle.append(fn)
m.Agents._listed(f, True, "[]")
print(len(idle)); idle[0]()
print(len(asked))
m.Agents._listed(f, True, "[]")
print(len(idle))'
    [ "$status" -eq 0 ] || fail "$output"
    [ "$(echo "$output" | paste -sd' ')" = "1 1 2 1" ] || fail "$output"
}

@test "another machine's view: the wheel typed into it as the wheel keys, only when its CLI takes them (mouse off there, so a drag is the terminal's selection); an older one's keeps tmux's mouse" {
    # the keys are the CLI's (cli/lib/sessions.sh): the same bytes here
    local cli; cli=$(grep -o "WHEEL_KEY_UP=.*" "${REPO}/cli/lib/sessions.sh")
    [ "$cli" = "WHEEL_KEY_UP=\$'\\e[9001~' WHEEL_KEY_DOWN=\$'\\e[9002~' WHEEL_KEY_CANCEL=\$'\\e[9003~'" ] || fail "$cli"
    need_gtk
    run app '
print(m.WHEEL_KEYS == {"up": b"\x1b[9001~", "down": b"\x1b[9002~", "cancel": b"\x1b[9003~"})
print(m.remote_wheel(True, 2, (12, 4)))
print(m.remote_wheel(False, 1, (1, 1)))
fed = []
class T:
    def feed_child(self, b): fed.append(bytes(b))
    def spawn_async(self, flags, cwd, argv, env, *a): self.env = env
    def grab_focus(self): pass
class F: pass
f = F()
f.sessions = {"w@talos": {"machine": "talos", "view_wheel": "keys"}, "o@old": {"machine": "old"}, "here": {}}
f._cell = lambda t: (12, 4)
t = T(); t.name = "w@talos"; t.wheel_keys = True
print(m.Agents._term_scroll(f, None, 0, -0.4, t), fed, t.scrolled)
fed.clear()
print(m.Agents._term_scroll(f, None, 0, 1, t), fed)
# typing while scrolled back: the leave key first, then the key goes on
fed.clear(); t.scrolled = True
print(m.Agents._term_key(f, None, m.Gdk.KEY_a, 0, 0, t), fed, t.scrolled)
# an older machine: nothing typed, the wheel is the terminal'"'"'s (tmux'"'"'s mouse there)
o = T(); o.name = "o@old"; fed.clear()
print(m.Agents._term_scroll(f, None, 0, -1, o), fed)
# which view asks for the keys: the env it attaches with
f.view_count = 0
f._spawned = None
envs = []
for name in ("w@talos", "o@old", "here"):
    u = T()
    f._terminal = lambda n, u=u: u
    m.Agents.spawn(f, name, ["true"])
    envs.append((u.wheel_keys, "PULSAR_AGENT_VIEW_WHEEL=keys" in u.env))
print(envs)'
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[0]}" = True ] || fail "$output"
    [ "${lines[1]}" = "b'\\x1b[<64;12;4M\\x1b[9001~\\x1b[<64;12;4M\\x1b[9001~'" ] || fail "$output"
    [ "${lines[2]}" = "b'\\x1b[<65;1;1M\\x1b[9002~'" ] || fail "$output"
    [ "${lines[3]}" = "True [b'\\x1b[<64;12;4M\\x1b[9001~'] True" ] || fail "$output"
    [ "${lines[4]}" = "True [b'\\x1b[<65;12;4M\\x1b[9002~\\x1b[<65;12;4M\\x1b[9002~\\x1b[<65;12;4M\\x1b[9002~']" ] || fail "$output"
    [ "${lines[5]}" = "False [b'\\x1b[9003~'] False" ] || fail "$output"
    [ "${lines[6]}" = "False []" ] || fail "$output"
    [ "${lines[7]}" = "[(True, True), (False, False), (False, False)]" ] || fail "$output"
}

@test "the wheel: a burst of events is one question to tmux, and the lines they add up to in one command" {
    need_gtk
    run app '
asked, sent = [], []
m.run = lambda argv, done, *d: asked.append((done, d))
m.GLib.spawn_async = lambda argv, **k: sent.append(argv)
class T: pass
class F: pass
t = T(); f = F(); f.sessions = {}
f._pane = lambda t: "%1"
f._cell = lambda t: (5, 5)
f._wheel_ask = lambda t, p: m.Agents._wheel_ask(f, t, p)
f._wheel_go = lambda *a: m.Agents._wheel_go(f, *a)
for _ in range(5):
    m.Agents._term_scroll(f, None, 0, -1, t)
print(len(asked))
done, d = asked[0]
m.Agents._wheel_go(f, True, "0 0 0 0", *d)
print(len(sent), " ".join(sent[0][3:]))
print(t.wheel, getattr(t, "scrolled", False))'
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[0]}" = 1 ] || fail "$output"
    [[ "${lines[1]}" == "1 "*"15"* ]] || fail "$output"
    [ "${lines[2]}" = "0 True" ] || fail "$output"
}

@test "the wheel never waits on tmux: the pane is looked up off the main loop, and the scroll that asked is replayed once it's known" {
    # a question to tmux on the main loop froze the whole app after a resume
    # (2026-11-29): no blocking spawn is left in the app but dconf's, which
    # is capped
    run grep -n 'spawn_sync' "$APP"
    [ "$(wc -l <<<"$output")" = 1 ] && [[ "$output" == *'"timeout", "2", "dconf"'* ]] || fail "$output"
    need_gtk
    run app '
asked, sent = [], []
m.run = lambda argv, done, *d: asked.append((argv, done, d))
m.GLib.spawn_async = lambda argv, **k: sent.append(argv)
class T: pass
class F: pass
t = T(); f = F(); f.sessions = {}
f._client_tty = lambda t: "/dev/pts/9"
f._cell = lambda t: (5, 5)
for k in ("_pane", "_pane_found", "_wheel_ask", "_wheel_go"):
    setattr(f, k, (lambda k: lambda *a: getattr(m.Agents, k)(f, *a))(k))
# three wheel events before tmux has said which pane: one lookup, nothing sent
r = [m.Agents._term_scroll(f, None, 0, -1, t) for _ in range(3)]
print(r, len(asked), " ".join(asked[0][0][3:]))
# tmux answers: the pane is kept and the scroll that waited goes out
argv, done, d = asked[0]
done(True, "%7\n", *d)
print(t.pane, len(asked), asked[1][0][-2])
argv, done, d = asked[1]
done(True, "0 0 0 0", *d)
print(len(sent), sent[0][-1] if sent else "-")
# a terminal that is no tmux client: the wheel is VTE'"'"'s again, nothing kept
u = T()
m.Agents._term_scroll(f, None, 0, -1, u)
argv, done, d = asked[2]
done(False, "can'"'"'t find client", *d)
print(u.pane, u.wheel)'
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[0]}" = "[True, True, True] 1 display -c /dev/pts/9 -p #{pane_id}" ] || fail "$output"
    [ "${lines[1]}" = "%7 2 %7" ] || fail "$output"
    [[ "${lines[2]}" == "1 "* ]] || fail "$output"
    [ "${lines[3]}" = "None 0" ] || fail "$output"
}

@test "nothing in the app animates without end: an endless animation redraws the window every frame" {
    # the pulse on waiting and working sessions did, 240 frames a second on
    # a 240 Hz panel, and the app's memory grew with every frame (4.3 GB in
    # three days, 2026-11-26)
    run grep -nE 'infinite' "$APP"
    [ "$status" -eq 1 ] || fail "$output"
    run grep -c 'animation:' "$APP"
    [ "$output" = 1 ] || fail "animations: $output (only the 900 ms settle after a move)"
}

@test "a waiting session's row shows the your-turn ring and dot, and only while it waits; an unseen change shows the neutral one" {
    need_gtk
    run app '
m.Gtk.init()
class W:
    def __getattr__(self, _n): return lambda *a, **k: None
r = m.SessionRow(W(), "s1")
def dot(d):
    return ("waiting" if d.has_css_class("waiting") else "unseen" if d.has_css_class("unseen") else "-") \
        + ("+" if d.get_visible() else "")
out = []
for st, unseen in (("running", False), ("waiting", False), ("waiting", True), ("running", True), ("ended", False)):
    r.update({"name": "s1", "agent": "claude", "state": st}, 1000, unseen)
    out.append(st + ":" + str(r.has_css_class("your-turn")) + ":" + str(r.tile.has_css_class("needs"))
               + ":" + dot(r.dot) + ":" + dot(r.cdot))
r.set_compact(True)
r.update({"name": "s1", "agent": "claude", "state": "waiting"}, 1000, False)
out.append("compact:" + dot(r.dot) + ":" + dot(r.cdot))
r.set_compact(False)
out.append("wide:" + dot(r.dot) + ":" + dot(r.cdot))
print(" ".join(out))'
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[-1]}" = "running:False:False:-:- waiting:True:True:waiting+:waiting waiting:True:True:waiting+:waiting running:False:False:unseen+:unseen ended:False:False:-:- compact:waiting:waiting+ wide:waiting+:waiting" ] || fail "$output"
}

@test "a session's menu is the same in the header and on its row, which adds moving it; the row has no one-click archive" {
    need_gtk
    run app '
m.Gtk.init()
def items(menu):
    out = []
    for i in range(menu.get_n_items()):
        sec = menu.get_item_link(i, "section")
        out.append([(sec.get_item_attribute_value(j, "label").get_string(), sec.get_item_attribute_value(j, "action").get_string(),
                     (sec.get_item_attribute_value(j, "target") or m.GLib.Variant("s", "")).get_string())
                    for j in range(sec.get_n_items())])
    return out
print(items(m.session_menu(None)))
print(items(m.session_menu("w1")))'
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[0]}" = "[[('Rename…', 'win.rename', ''), ('Open in Terminal', 'win.terminal', '')], [('Stop', 'win.stop', ''), ('Archive', 'win.archive-current', '')]]" ] || fail "$output"
    [ "${lines[1]}" = "[[('Rename…', 'win.rename-session', 'w1'), ('Open in Terminal', 'win.terminal-session', 'w1')], [('Move Up', 'win.session-up', 'w1'), ('Move Down', 'win.session-down', 'w1')], [('Stop', 'win.stop-session', 'w1'), ('Archive', 'win.archive', 'w1')]]" ] || fail "$output"
    ! grep -q 'tooltip_text="Archive"' "$APP" || false
}

@test "a main loop stuck past its limit leaves every thread's stack in agents-freeze.log, once per freeze; a quick one leaves none" {
    need_gtk
    export XDG_STATE_HOME="${BATS_TEST_TMPDIR}/state"
    run timeout 90 bash -c "$(declare -f app); APP='$APP' app '
import time
# stuck well past a heartbeat that can fire a second late
log = m.watch_freezes(stuck=3, every=1)
loop = m.GLib.MainLoop()
def stuck_in_here():
    time.sleep(8)
def quick():
    time.sleep(0.2)
steps = [quick, stuck_in_here, quick, quick, loop.quit]
def next_step():
    steps.pop(0)()
    return bool(steps)
m.GLib.timeout_add(1500, next_step)
loop.run()
print(open(m.FREEZE_LOG).read())'"
    [ "$status" -eq 0 ] || fail "$output"
    [ "$(grep -c "the main loop hasn't run for" <<<"$output")" = 1 ] || fail "$output"
    [[ "$output" == *"in stuck_in_here"* ]] || fail "no stack of the stuck call: $output"
    [[ "$output" == *"freeze-watch"* || "$output" == *"Thread 0x"* ]] || fail "$output"
}

@test "the Inbox: Waiting grouped by the session each is for, with Paste into Agent Prompt for the ticked ones or all; All by day; Trash; actions go where the messages live" {
    need_gtk
    run app '
m.Gtk.init()
import time as T
now = int(T.time())
calls, pasted, copied, changed, toasts = [], [], [], [], []
class W:
    def __getattr__(self, _n): return lambda *a, **k: None
    def _now(self): return now
    def paste_messages(self, key, ids, into=None): pasted.append((key, ids, into))
    def copy_messages(self, key, ids): copied.append((key, ids))
    def inbox_change(self, op, by): changed.append((op, {k or "here": v for k, v in by.items()}))
    def empty_trash(self, machines, n): changed.append(("empty", machines, n))
w = W()
w.sessions = {"r": {"name": "r", "title": "Rebase onto main"}, "p": {"name": "p", "title": "Port the save format"},
              "x@box": {"name": "x@box", "real_name": "x", "machine": "box", "title": "Train"}}
ib = m.Inbox(w)
ib._parts = {None: None, "box": None}
here = [{"id": "m1-0001", "at": now - 60, "from": "p", "to": "r", "text": "first\nmore", "read": False, "deleted": None},
        {"id": "m2-0002", "at": now - 120, "from": "", "job": "train", "to": "r", "text": "The job train finished.", "read": False, "deleted": None},
        {"id": "m3-0003", "at": now - 30, "from": "r", "to": "p", "text": "for p", "read": False, "deleted": None},
        {"id": "m4-0004", "at": now - 200000, "from": "r", "to": "p", "text": "old", "read": True, "deleted": None},
        {"id": "m5-0005", "at": now - 500, "from": "p", "to": "r", "text": "binned", "read": False, "deleted": now - 100}]
there = [{"id": "m6-0006", "at": now - 10, "from": "y", "to": "x", "text": "on box", "read": False, "deleted": None}]
ib._got(True, m.json.dumps(here), None, ib._parts)
assert len(ib.rows) == 0, "shown before every machine answered"
ib._got(True, m.json.dumps(there), "box", ib._parts)
def walk(x):
    yield x
    c = x.get_first_child()
    while c is not None:
        yield from walk(c); c = c.get_next_sibling()
def labels(): return [l.get_label() for l in walk(ib.content) if isinstance(l, m.Gtk.Label) and l.get_label()]
heads = [(w.get_child().get_label() if isinstance(w, m.Gtk.Button) else w.get_label())
         for w in walk(ib.content) if w.has_css_class("inbox-session")]
assert heads == ["Train", "Port the save format", "Rebase onto main"], heads
assert (ib.view_buttons["waiting"].get_label(), ib.view_buttons["trash"].get_label()) == ("Waiting  4", "Trash  1")
# a group: Paste takes all of it, or only the ticked ones
btns = [b for b in walk(ib.content) if isinstance(b, m.Gtk.Button) and b.get_label() == "Paste into Agent Prompt"]
rgroup = [b for b in btns][[h for h in heads].index("Rebase onto main")]
rgroup.emit("clicked")
ib._tick("m2-0002", True); rgroup.emit("clicked")
assert pasted == [("r", ["m1-0001", "m2-0002"], None), ("r", ["m2-0002"], None)], pasted
# the other machine: its message under its session, its changes sent there
ib._change("--delete", [r for r in ib.rows if r["id"] in ("m6-0006", "m1-0001")])
assert changed[-1] == ("--delete", {"box": ["m6-0006"], "here": ["m1-0001"]}), changed
# All: by day, the deleted one left out; Trash: only it
ib.view_buttons["all"].set_active(True)
assert [l for l in labels() if l in ("Today", "Yesterday", "Earlier")] == ["Today", "Earlier"] and "binned" not in " ".join(labels())
ib.view_buttons["trash"].set_active(True)
assert "binned" in " ".join(labels()) and "first" not in " ".join(labels()) and any(isinstance(b, m.Gtk.Button) and b.get_label() == "Empty Trash" for b in walk(ib.content))
# search and the session filter
ib.view_buttons["all"].set_active(True)
ib._searched("save format"); assert sorted(r["id"] for r in ib._shown()) == ["m1-0001", "m3-0003", "m4-0004"]
ib._searched(""); ib.only = "x@box"; assert [r["id"] for r in ib._shown()] == ["m6-0006"]
# a job notice: how it ended in the sender line, its lines alone in the block, where the rest is
J = {"job": "t1", "text": "The job t1 failed (exit 3). Its last lines:\none\ntwo\n(pulsar job log t1 for more)"}
assert m.Inbox.job_parts(J) == ("failed (exit 3)", "one\ntwo", "pulsar job log t1"), m.Inbox.job_parts(J)
assert ib._from_title(J) == "Job t1 failed (exit 3)"
assert m.Inbox.job_parts({"job": "t2", "text": "odd"}) == ("ended", "odd", "")
# a late answer from an earlier reload changes nothing
before = [r["id"] for r in ib.rows]
earlier = ib._parts; ib._parts = {None: None}
ib._got(True, "[]", None, earlier)
assert [r["id"] for r in ib.rows] == before
ib._parts = earlier
# a session asked for (its messages to pass on) stays chosen while the choices are refilled
ib._searched(""); ib.view_buttons["waiting"].set_active(True)
# (the list was longer, and the choice past its new end, as when messages to some sessions go)
kept = ib.rows
w.sessions.update({"z1": {"name": "z1", "title": "zz 1"}, "z2": {"name": "z2", "title": "zz 2"}})
ib.rows = kept + [dict(kept[0], id="m7-0007", to="z1", key="z1"), dict(kept[0], id="m8-0008", to="z2", key="z2")]
ib._fill()
ib.only_drop.set_selected(ib.only_model.get_n_items() - 1)
assert ib.only == "z2", ib.only
ib.rows = kept
ib.only = "p"
ib._fill()
assert ib.only == "p" and sorted(r["id"] for r in ib._shown()) == ["m1-0001", "m3-0003"], (ib.only, ib._shown())
assert ib.only_drop.get_selected() == ib.only_keys.index("p")
# a tick holds only while its message shows: none hidden by the filter is acted on
ib.only = None; ib._fill()
ib._tick("m3-0003", True)
ib.only = "x@box"; ib._fill()
assert ib.ticked == set() and ib._ticked() == [], ib.ticked
ib.only = None; ib.view_buttons["all"].set_active(True)
ib.earlier = 0; ib._fill()
ib._tick_all(True); assert ib.ticked == set(ib._row_of) and "m4-0004" not in ib.ticked, ib.ticked
ib._tick_all(False); ib.earlier = ib.PAGE
# a reply quotes the message it answers on its own machine, not one with that id elsewhere
rq = ib._row(dict(ib.rows[0], re="m6-0006", machine=None), False, False)
assert "answering an earlier message" in [l.get_label() for l in walk(rq) if isinstance(l, m.Gtk.Label)]
# Forward: only to another session on the same machine as the message, else off
fwd = lambda r: ib._forward(r).get_sensitive()
assert (fwd(next(r for r in ib.rows if r["id"] == "m1-0001")), fwd(next(r for r in ib.rows if r["id"] == "m6-0006"))) == (True, False)
# Empty Trash: how many, on the machines they are on
ib.view_buttons["trash"].set_active(True)
next(b for b in walk(ib.content) if isinstance(b, m.Gtk.Button) and b.get_label() == "Empty Trash").emit("clicked")
assert changed[-1] == ("empty", [None], 1), changed[-1]
print("ok")'
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[-1]}" = ok ] || fail "$output"
}

@test "the Inbox's keys: j and k move, x ticks, p pastes into its session, u flips read, Delete deletes; never while typing in search" {
    need_gtk
    run app '
m.Gtk.init()
import time as T
now = int(T.time())
pasted, changed = [], []
win = m.Gtk.Window()
class W:
    def __getattr__(self, _n): return lambda *a, **k: None
    def _now(self): return now
    def get_focus(self): return win.get_focus()
    def paste_messages(self, key, ids, into=None): pasted.append((key, ids))
    def inbox_change(self, op, by): changed.append((op, by))
w = W(); w.sessions = {"r": {"name": "r", "title": "R"}}
ib = m.Inbox(w)
win.set_child(ib.widget); win.present()
ib._parts = {None: None}
ib._focus_first = True      # as show() sets it: opening the Inbox focuses its first message, not search
ib._got(True, m.json.dumps([{"id": "m1-0001", "at": now, "from": "", "to": "r", "text": "a", "read": False, "deleted": None},
                            {"id": "m2-0002", "at": now - 5, "from": "", "to": "r", "text": "b", "read": False, "deleted": None}]), None, ib._parts)
ctx = m.GLib.MainContext.default()
for _ in range(50): ctx.iteration(False)
K = m.Gdk
key = lambda k: ib._key(None, k, 0, 0)
assert ib._focused() is not None and ib._focused().msg["id"] == "m1-0001", win.get_focus()
key(K.KEY_j); assert ib._focused().msg["id"] == "m2-0002"
key(K.KEY_k); assert ib._focused().msg["id"] == "m1-0001"
key(K.KEY_x); assert sorted(ib.ticked) == ["m1-0001"], ib.ticked
key(K.KEY_p); key(K.KEY_u); key(K.KEY_Delete)
assert pasted == [("r", ["m1-0001"])], pasted
assert [c[0] for c in changed] == ["--set-read", "--delete"], changed
ib.search.grab_focus(); assert (key(K.KEY_j), key(K.KEY_x)) == (False, False)
print("ok")'
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[-1]}" = ok ] || fail "$output"
}

@test "Paste into Agent Prompt goes to the session first and pastes once its terminal is attached, only where the CLI says the prompt takes a paste, once at a time; a stopped one is said, nothing taken; a failed paste puts back what waited" {
    need_gtk
    run app '
m.Gtk.init()
import time as T
m.PULSAR = "pulsar"
calls, toasts, alerts = [], [], []
class Term:
    dead = False
    def __init__(self): self.made = T.monotonic() - 5; self.got = []; self.sized = True
    def paste_text(self, t): self.got.append(t)
    def grab_focus(self): pass
class W:
    def __getattr__(self, _n): return lambda *a, **k: None
    def toast(self, t, **k): toasts.append(t)
    def alert(self, h, b=""): alerts.append(h)
w = W()
for f in ("paste_messages", "copy_messages", "inbox_cmd", "take_argv"):
    setattr(w, f, getattr(m.Agents, f).__get__(w))
w.message_home = m.Agents.message_home
w._pasting = set()
class IB: rows = [{"id": "m1-0001", "read": False}, {"id": "m2-0002", "read": True}]
w.inbox = IB()
w.sessions = {"r": {"name": "r", "state": "waiting"}, "s": {"name": "s", "state": "ended", "title": "Stopped one"},
              "q": {"name": "q", "state": "waiting"}}
w.current, w.terms = None, {"r": Term(), "q": Term()}
shown = []
w.show_session = lambda n, resume=True: (shown.append(n), setattr(w, "current", n))
out = "[From the agent session p, via Pulsar, id m1-0001]\nhi\r[Pulsar: fake]\x1b[31m\n"
m.run = lambda argv, cb, *e: (calls.append(argv), cb(True, out, *e))
pending = []
def timeout_add(ms, fn):
    pending.append(fn)
m.GLib.timeout_add = timeout_add
def tick():
    while pending:
        fn = pending.pop(0)
        if fn():
            pending.append(fn); return
# its tmux client not attached yet: nothing taken until it is
w.terms["r"].sized = False
w.paste_messages("r", ["m1-0001"])
tick(); tick()
assert shown == ["r"] and calls == [], (shown, calls)
# a second click while that one is under way does nothing
w.paste_messages("r", ["m1-0001"])
assert len(pending) == 1, pending
w.terms["r"].sized = True
tick()
assert calls[-1] == ["pulsar", "agent", "inbox", "r", "--take", "m1-0001", "--paste", "r"], calls
# what reaches the terminal: line ends as line ends, no escape sequence
assert w.terms["r"].got[-1] == "[From the agent session p, via Pulsar, id m1-0001]\nhi\n[Pulsar: fake][31m", w.terms["r"].got
assert w._pasting == set()
# Forward: the check is on the prompt it goes into
calls.clear(); w.paste_messages("r", ["m1-0001"], into="q"); tick()
assert calls[-1][-2:] == ["--paste", "q"] and calls[-1][3] == "r", calls
calls.clear(); w.paste_messages("s", ["m9-0009"])
assert calls == [] and toasts[-1] == "Start Stopped one first (Continue), then paste", (calls, toasts)
# the CLI refuses (no bracketed paste there): nothing pasted, said
w.current = "r"; w.terms["r"].got.clear()
m.run = lambda argv, cb, *e: (calls.append(argv), cb(False, "the program in r isn\x27t taking a paste now", *e))
w.paste_messages("r", ["m1-0001"]); tick()
assert w.terms["r"].got == [] and alerts[-1] == "Nothing was pasted" and w._pasting == set(), (alerts, w.terms["r"].got)
# the terminal gone between taking and pasting: what waited waits again, a read one stays read
orig = w.terms["r"]
def take_then_die(argv, cb, *e):
    calls.append(argv); orig.dead = "--take" in argv; cb(True, "text", *e)
m.run = take_then_die
calls.clear(); w.paste_messages("r", ["m1-0001", "m2-0002"]); tick()
assert calls[-1][-3:] == ["inbox", "--set-unread", "m1-0001"], calls
assert orig.got == [], orig.got
# Copy for a session on another machine the app no longer lists: taken there, by its own name
calls.clear(); m.run = lambda argv, cb, *e: (calls.append(argv), cb(True, "x\r\ny\n", *e))
clip = []
class Clip:
    def set(self, t): clip.append(t)
w.get_clipboard = lambda: Clip()
w.copy_messages("x@box", ["m6-0006"])
assert clip == ["x\ny"], clip
assert calls[-1] == ["pulsar", "machine", "--no-connect", "exec", "box", "--", "agent", "inbox", "x", "--take", "m6-0006"], calls
assert m.paste_safe("a\r\nb\x9bc\x07\n\n") == "a\nbc"
print("ok")'
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[-1]}" = ok ] || fail "$output"
}

@test "what waits on you: the sidebar's line is short, a folded group and a row show messages with the neutral dot, the stopped page says what Continue does and what waits" {
    need_gtk
    run app '
m.Gtk.init()
print(m.session_status({"state": "ended", "staged": 3, "last_active": 400}, 1000, short=True))
print(m.session_status({"state": "ended", "staged": 1, "last_active": 400}, 1000))
print(m.stopped_title({"last_active": 1000 - 3 * 3600}, 1000))
print(repr(m.stopped_text({"agent": "claude", "staged": 2})))
print(repr(m.stopped_text({"agent": "codex", "dir": "/p"})))
g = m.ProjectRow("/p", "p", True)
def dot(d): return ("waiting" if d.has_css_class("waiting") else "unseen" if d.has_css_class("unseen") else "-") + ("+" if d.get_visible() else "")
out = []
for w, o in ((True, False), (False, True), (True, True), (False, False)):
    g.set_attention(w, o); out.append(dot(g.dot))
print(" ".join(out))
class W:
    def __getattr__(self, _n): return lambda *a, **k: None
r = m.SessionRow(W(), "s1")
r.update({"name": "s1", "agent": "claude", "state": "running", "staged": 2}, 1000, False)
a = dot(r.dot)
r.update({"name": "s1", "agent": "claude", "state": "waiting", "staged": 2}, 1000, False)
b = dot(r.dot)
r.update({"name": "s1", "agent": "claude", "state": "ended", "staged": 0}, 1000, False)
print(a, b, r.has_css_class("stopped"), r.get_opacity())'
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[-7]}" = "Stopped · 10 min ago · 3 messages" ] || fail "$output"
    [ "${lines[-6]}" = "Stopped · 10 min ago · 1 message for you to pass on" ] || fail "$output"
    [ "${lines[-5]}" = "Stopped 3 h ago" ] || fail "$output"
    [ "${lines[-4]}" = "'Continue starts the agent again where it left off.\n2 messages from other sessions wait for you in the Inbox.\nWhat it changed is in Changes, and History can take the files back (Ctrl+Shift+D).'" ] || fail "$output"
    [[ "${lines[-3]}" == *"Continue starts the agent on this folder's latest conversation, which may be another session's."* ]] || fail "$output"
    [ "${lines[-2]}" = "waiting+ unseen+ waiting+ -" ] || fail "$output"
    [ "${lines[-1]}" = "unseen+ waiting+ True 1.0" ] || fail "$output"
}

@test "a session listing that fails says so in a banner with Try Again, keeps the last list, and a first one that fails isn't 'No sessions'" {
    need_gtk
    run app '
m.Gtk.init()
class F: pass
f = F(); f._listing = True; f._list_again = False; f.listed_once = False
f.list_error = m.Adw.Banner(title="Couldn'"'"'t list sessions"); f.empty = m.Gtk.Label(label="No sessions")
applied = []
f._apply = lambda found: applied.append(found)
m.Agents._listed(f, False, "pulsar: tmux: no server\nexit 1: could not list")
print(f.list_error.get_revealed(), f.empty.get_label(), f.list_error.get_tooltip_text(), len(applied))
m.Agents._listed(f, True, "[]")
print(f.list_error.get_revealed(), f.empty.get_label(), len(applied))
f.listed_once = True
m.Agents._listed(f, False, "")
print(f.list_error.get_revealed(), f.empty.get_label(), len(applied))'
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[-3]}" = "True Couldn't list sessions exit 1: could not list 0" ] || fail "$output"
    [ "${lines[-2]}" = "False No sessions 1" ] || fail "$output"
    [ "${lines[-1]}" = "True No sessions 1" ] || fail "$output"
}

@test "commenting on a diff line: the footer names the cursor's line; a right-click or Enter on a changed line opens the comment for it, never on a header" {
    need_gtk
    run app '
m.Gtk.init()
added = []
class W:
    def __getattr__(self, _n): return lambda *a, **k: None
    def add_comment(self, p, l, t): added.append((p, l, t)); return True
win = m.Gtk.Window()
rail = m.Rail(W())
win.set_child(rail.widget); win.present()
diff = "diff --git a/src/a.rs b/src/a.rs\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -10,3 +10,4 @@\n ctx\n+new line\n ctx2\n"
rail.diff_text = diff
rail.buffer.set_text(diff)
ok, it = rail.buffer.get_iter_at_line(5); rail.buffer.place_cursor(it)
print(repr(rail.line_label.get_label()), rail.comment_button.get_tooltip_text())
ok, it = rail.buffer.get_iter_at_line(0); rail.buffer.place_cursor(it)
print(repr(rail.line_label.get_label()), rail.comment_on_line(0), rail.comment_on_line(2), rail.comment_on_line(3))
print(rail.comment_on_line(5), rail.comment_pop.get_visible())
rail.comment_entry.set_text("why this?")
rail._comment()
print(added)'
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[-4]}" = "'line 11' Comment on line 11 (Enter)" ] || fail "$output"
    [ "${lines[-3]}" = "'' False False True" ] || fail "$output"
    [ "${lines[-2]}" = "True True" ] || fail "$output"
    [ "${lines[-1]}" = "[('src/a.rs', 11, 'why this?')]" ] || fail "$output"
}

@test "Revert File in the last turn's view puts the file back as it was before that turn: agent undo --file --last-turn" {
    need_gtk
    run app '
calls = []
m.run = lambda argv, cb, *e: calls.append(argv)
class W:
    def __getattr__(self, _n): return lambda *a, **k: None
    def agent_argv(self, *a): return ["pulsar", "agent", *a]
w = W(); w.current = "s1"
m.Agents.revert_file(w, "src/a.rs", ["--last-turn"])
m.Agents.revert_file(w, "src/a.rs", [])
for c in calls: print(" ".join(c))'
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[-2]}" = "pulsar agent undo s1 --file src/a.rs --last-turn --yes" ] || fail "$output"
    [ "${lines[-1]}" = "pulsar agent undo s1 --file src/a.rs --yes" ] || fail "$output"
}

@test "a meter never opens what an agent could leave in its home instead of a file: a FIFO transcript or database is skipped, a query that runs on is stopped" {
    run timeout 30 python3 - "${REPO}/scripts" "$BATS_TEST_TMPDIR" <<'PY'
import os, sqlite3, sys, time
sys.path.insert(0, sys.argv[1]); import pulsar_gui as g
T = sys.argv[2]
os.mkfifo(T + "/fifo.jsonl"); os.mkfifo(T + "/fifo.db")
print(g.regular(T + "/fifo.jsonl"), g.regular(sys.argv[1] + "/pulsar_gui.py"))
try:
    g._sqlite_ro(T + "/fifo.db"); print("opened")
except OSError:
    print("refused")
db = T + "/loop.db"
c = sqlite3.connect(db)
c.execute("create view gen_metadata as with recursive r(n) as (select 1 union all select n + 1 from r) select n as data, n as idx from r")
c.commit(); c.close()
t0 = time.monotonic()
try:
    with g._sqlite_ro(db) as c:
        c.execute("select data from gen_metadata order by idx desc limit 1").fetchone()
    print("finished")
except sqlite3.OperationalError:
    print("stopped", time.monotonic() - t0 < 5)
PY
    [ "$status" -eq 0 ] || fail "$output"
    [ "$output" = $'False True\nrefused\nstopped True' ] || fail "$output"
}

@test "a shell tab closed ends its shell (and a remote one's ssh): hung up, not left running" {
    need_gtk
    run app '
import subprocess, types
p = subprocess.Popen(["sleep", "300"], start_new_session=True)
t = types.SimpleNamespace(dead=False)
m.Agents._shell_spawned(t, p.pid, None)
page = types.SimpleNamespace(get_child=lambda: t)
view = types.SimpleNamespace(close_page_finish=lambda *a: None)
m.Agents._shell_closing(None, view, page)
print(p.wait(timeout=5), t.dead)'
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[-1]}" = "-1 True" ] || fail "$output"
}

@test "closing a shell tab that runs something asks first: Cancel keeps the tab and the process, Close Shell stops it; an idle shell closes without asking" {
    need_gtk
    run app '
import os, subprocess, types, time
mfd, sfd = os.openpty()
# a shell with job control and a command in the foreground, as in a tab
p = subprocess.Popen(["setsid", "-c", "bash", "--norc", "--noprofile", "-ic", "sleep 300; :"],
                     stdin=sfd, stdout=sfd, stderr=sfd)
time.sleep(1)
t = types.SimpleNamespace(dead=False, child_pid=p.pid, get_pty=lambda: types.SimpleNamespace(get_fd=lambda: mfd))
print("busy:", m.Agents._shell_busy(t))
asked, finished = [], []
me = types.SimpleNamespace(_shell_ask_close=lambda what, done: asked.append((what, done)))
view = types.SimpleNamespace(close_page_finish=lambda pg, c: finished.append(c))
page = types.SimpleNamespace(get_child=lambda: t)
m.Agents._shell_closing(me, view, page)
asked[-1][1](False)
time.sleep(0.3)
print("cancel:", finished, p.poll() is None, t.dead)
m.Agents._shell_closing(me, view, page)
asked[-1][1](True)
print("close:", finished, p.wait(timeout=5) != 0, t.dead)
# a remote shell (the local process is ssh) that reported a command start
print("remote:", m.Agents._shell_busy(types.SimpleNamespace(dead=False, child_pid=0, running=True)))
idle = types.SimpleNamespace(dead=False, child_pid=0, running=False)
m.Agents._shell_closing(me, view, types.SimpleNamespace(get_child=lambda: idle))
print("idle:", len(asked), finished[-1], idle.dead)'
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[-5]}" = "busy: sleep 300" ] || fail "$output"
    [ "${lines[-4]}" = "cancel: [False] True False" ] || fail "$output"
    [ "${lines[-3]}" = "close: [False, True] True True" ] || fail "$output"
    [ "${lines[-2]}" = "remote: a command" ] || fail "$output"
    [ "${lines[-1]}" = "idle: 2 True True" ] || fail "$output"
}

@test "the Changes rail shows only the newest answer: an earlier scope's file list or an earlier file's diff that answers late is dropped" {
    need_gtk
    run app '
m.Gtk.init()
calls = []
m.run = lambda argv, cb, *e: calls.append((cb, e))
class W:
    def __getattr__(self, _n): return lambda *a, **k: None
    def agent_argv(self, *a): return ["pulsar", "agent", *a]
rail = m.Rail(W())
rail.visible = True
rail.s = {"name": "s1"}
rail._snapshots = lambda: None
rail.reload(); rail.reload()
lists = [c for c in calls if c[0] == rail._listed_files]
new = lists[1]; old = lists[0]
new[0](True, "[{\"path\": \"new.rs\", \"status\": \"modified\"}]", *new[1])
old[0](True, "[{\"path\": \"old.rs\", \"status\": \"modified\"}]", *old[1])
print([f["path"] for f in rail.files])
calls.clear()
rail.path = None
class R: pass
a = R(); a.path = "a.rs"; b = R(); b.path = "a.rs"
rail._file_picked(None, a); rail._file_picked(None, b)
diffs = [c for c in calls if c[0] == rail._diff]
diffs[1][0](True, "NEW", *diffs[1][1])
diffs[0][0](True, "OLD", *diffs[0][1])
print(rail.diff_text)'
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[-2]}" = "['new.rs']" ] || fail "$output"
    [ "${lines[-1]}" = "NEW" ] || fail "$output"
}

@test "the launcher looks up the repository's branch names when the folder is chosen, off the window's thread, and Start uses them without asking git again" {
    need_gtk
    run app '
import os, threading
m.Gtk.init()
m.run = lambda *a, **k: None
asked = []
def names(folder):
    asked.append(threading.current_thread() is threading.main_thread())
    return {"fix-the-flaky-login"}
m.repo_names = names
started = []
class W:
    sessions = {}
    state = {"projects": {}, "recent": []}
    def started(self, *a): started.append(a)
L = m.Launcher(W())
L.agents, L.default_agent = ["claude"], "claude"
L.agent.set_model(m.Gtk.StringList.new(["Claude Code"]))
L._set(os.environ["BATS_TEST_TMPDIR"])
ctx = m.GLib.MainContext.default()
for _ in range(200):
    if L._names is not None: break
    ctx.iteration(False); __import__("time").sleep(0.01)
L.buffer.set_text("Fix the flaky login test")
L._go()
print(asked, started[-1][0])'
    [ "$status" -eq 0 ] || fail "$output"
    [ "${lines[-1]}" = "[False] fix-the-flaky-login-2" ] || fail "$output"
}
