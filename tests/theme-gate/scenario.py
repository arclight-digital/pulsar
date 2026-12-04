#!/usr/bin/python3
"""The theme gate's scenarios. Runs inside the gate container (see
Containerfile and README.md), on a private session bus, with a headless
gnome-shell and HOME/XDG under a scratch dir. It never touches a host session.

  scenario.py gate [theme...]  per-release gate: selector drift, extension
                               health, contrast audit, every theme x variant
                               applied + screenshotted + pixel-checked, revert
                               fidelity. Writes shots/gate-report.json; exit 1
                               on any failure.
  scenario.py firstlogin       fresh account -> init -> shots;
                               revert -> stock GNOME; customised account ->
                               init leaves it alone.
  scenario.py restart          graceful restart: clean Text Editor restarts,
                               one with unsaved text keeps its dialog.
  scenario.py picker           screenshot the picker
  scenario.py glass            glass and light on, two monitors, scale 1 and
                               1.25: every surface's glass exists and sits
                               where its host does; nothing logged. Writes
                               glass-report.json; exit 1 on any failure.
  scenario.py desktops [theme...]
                               the site's desktop pictures: every theme x
                               variant with glass and light on
"""
import json
import os
import pathlib
import re
import shutil
import subprocess
import sys
import time

GATE = pathlib.Path("/gate")
SHOTS = pathlib.Path(os.environ.get("GATE_OUT", "/out"))
PT = ["/usr/libexec/pulsar/pulsar-theme"]
IMAGE = True   # always the engine as the image installed it
W, H = (int(x) for x in os.environ.get("SIZE", "2560x1600").split("x"))
ENV = dict(os.environ, WAYLAND_DISPLAY="wayland-0", GDK_BACKEND="wayland",
           PATH="/gate/bin:" + os.environ["PATH"])
ENV.pop("DISPLAY", None)
# (both paths movable, so tests/theme.bats can import this off the container)
LOG = open(os.environ.get("GATE_APPS_LOG", "/tmp/harness-apps.log"), "w")
# the Shell's own output, apart from the apps': shell_log_problems() reads it
SHELL_LOG = pathlib.Path(os.environ.get("GATE_SHELL_LOG", "/tmp/harness-shell.log"))
# glass.js's name for the cut it puts on each card of a notification stack
STACK_EFFECT = 'pulsar-stack-cut'
procs = []
EXT = "pulsar-theme@arclight.digital"


def sh(*a, check=True, env=None):
    return subprocess.run(a, check=check, text=True, capture_output=True, env=env)


def dconf(key, val):
    sh("dconf", "write", key, val)


def eval_js(js):
    r = sh("gdbus", "call", "--session", "--dest", "org.gnome.Shell", "--object-path", "/org/gnome/Shell",
           "--method", "org.gnome.Shell.Eval", js, check=False)
    m = re.match(r"\((true|false), '(.*)'\)$", r.stdout.strip(), re.S)
    return (m.group(1) == "true", m.group(2)) if m else (False, r.stdout + r.stderr)


def eval_json(js):
    """Eval of an expression that returns JSON.stringify(...): (value, "") or
    (None, why). The Shell JSON-encodes Eval's result, so a string comes back
    encoded twice."""
    from gi.repository import GLib
    r = sh("gdbus", "call", "--session", "--dest", "org.gnome.Shell", "--object-path", "/org/gnome/Shell",
           "--method", "org.gnome.Shell.Eval", js, check=False)
    try:
        ok, raw = GLib.Variant.parse(None, r.stdout.strip(), None, None).unpack()
    except Exception:
        return None, (r.stdout + r.stderr)[:300]
    if not ok:
        return None, raw[:300]
    try:
        v = json.loads(raw)
        return (json.loads(v) if isinstance(v, str) else v), ""
    except ValueError:
        return None, raw[:300]


def screenshot(name):
    SHOTS.mkdir(exist_ok=True)
    out = SHOTS / f"{name}.png"
    eval_js("Main.messageTray.getSources().forEach(s => s.destroy()); 1")
    time.sleep(0.7)
    sh("gdbus", "call", "--session", "--dest", "org.gnome.Shell.Screenshot", "--object-path",
       "/org/gnome/Shell/Screenshot", "--method", "org.gnome.Shell.Screenshot.Screenshot",
       "false", "false", str(out), check=False)
    return out


def pixel(png, x, y):
    import gi
    gi.require_version("GdkPixbuf", "2.0")
    from gi.repository import GdkPixbuf
    pb = GdkPixbuf.Pixbuf.new_from_file(str(png))
    px = pb.get_pixels()
    o = int(y) * pb.get_rowstride() + int(x) * pb.get_n_channels()
    return "#%02x%02x%02x" % (px[o], px[o + 1], px[o + 2])


def close(a, b, tol=10):
    a, b = [int(a[i:i + 2], 16) for i in (1, 3, 5)], [int(b[i:i + 2], 16) for i in (1, 3, 5)]
    return max(abs(x - y) for x, y in zip(a, b)) <= tol


def start_shell(extra_monitors=()):
    if not IMAGE:
        home = pathlib.Path(os.environ["HOME"])
        ext = home / ".local/share/gnome-shell/extensions"
        ext.mkdir(parents=True, exist_ok=True)
        for src in [GATE / "gate-harness@local"]:
            shutil.copytree(src, ext / src.name, dirs_exist_ok=True)
        dconf("/org/gnome/shell/enabled-extensions", f"['gamescale@arclight.digital', '{EXT}', 'gate-harness@local']")
        dconf("/org/gnome/shell/welcome-dialog-last-shown-version", "'999'")
        dconf("/org/gnome/desktop/interface/enable-animations", "false")
    out = open(SHELL_LOG, "a")
    mons = [a for m in [f"{W}x{H}", *extra_monitors] for a in ("--virtual-monitor", m)]
    p = subprocess.Popen(["gnome-shell", "--headless", "--wayland", "--no-x11", *mons],
                         stdout=out, stderr=out)
    procs.append(p)
    for _ in range(120):
        time.sleep(0.5)
        if eval_js("1")[0]:
            break
    else:
        raise SystemExit("gnome-shell did not come up")
    eval_js("Main.overview.hide()")
    # what gnome-session does in a real login: D-Bus-activated apps (and a
    # relaunched Text Editor is one) must know where the display is
    sh("dbus-update-activation-environment", "WAYLAND_DISPLAY=wayland-0", "GDK_BACKEND=wayland",
       "PATH=" + ENV["PATH"], check=False)


def stop_shell():
    kill_apps()
    for p in procs:
        p.terminate()
    for p in procs:
        try:
            p.wait(10)
        except Exception:
            p.kill()
    procs.clear()
    time.sleep(1)


# What in the Shell's log fails a run. glass.js catches its own errors and
# console.warn()s them ("pulsar-theme: glass: menu: ...") so that a broken
# glass never takes a Shell menu down with it -- which also means a glass
# that throws on every menu still draws every menu, and passes any pixel
# check. So the log is read: any of our warnings, and any JS error at all.
# And any extension of ours the Shell failed to load or enable: it logs that
# as "Extension pulsar-theme@arclight.digital: TypeError: ..." at CRITICAL,
# which neither pattern above matches. On the first GNOME 51 run the theme
# extension died at import (Shell.GLSLEffect was gone) and this check
# reported no errors while every theme failed.
SHELL_LOG_FAIL = re.compile(r"pulsar-theme:|JS ERROR|Extension [\w.-]+@arclight\.digital: ")
# Known harmless, each with why. Match the whole reason, never a bare
# "pulsar-theme:", or this list swallows the check.
SHELL_LOG_ALLOW = [
]


def shell_log_problems(name):
    """Lines in the Shell's log that fail the run. The log is kept beside the
    report as <name>-shell.log."""
    text = SHELL_LOG.read_text(errors="replace") if SHELL_LOG.exists() else ""
    SHOTS.mkdir(exist_ok=True)
    (SHOTS / f"{name}-shell.log").write_text(text)
    return [ln.strip() for ln in text.splitlines()
            if SHELL_LOG_FAIL.search(ln) and not any(re.search(pat, ln) for pat, _ in SHELL_LOG_ALLOW)]


SAMPLE = GATE / "sample.py"
TOP = 32
APPS = {
    "org.gnome.TextEditor": (["gnome-text-editor", "--standalone", str(SAMPLE)], (0, 0, .43, .5)),
    # btop starts once its window sits in its cell (BTOP_GO): it times its
    # redraw after a resize with the wall clock, which FAKE_CLOCK slows
    # twentyfold, so a btop resized after it started drew at the launch
    # size and caught up some 40 s later, after the picture. The wait polls
    # with a sleep outside libfaketime, which would slow it the same way;
    # the title is set by hand, or the window would read "sh". SIGUSR2 is
    # btop's "reload the theme", which pulsar-theme sends after setting one:
    # landing before btop's handler is in, it killed btop. Ignored here, it
    # stays ignored across exec until btop puts its own handler in.
    "org.gnome.Ptyxis": (["ptyxis", "--new-window", "--", "sh", "-c",
                          'trap "" USR2; printf "\\033]0;btop\\007"; while [ ! -e "$1" ]; do env -u LD_PRELOAD sleep 0.2; done; exec btop', "sh", "/tmp/gate-btop-go"],
                         (0, .5, .43, .5)),
    "org.gnome.Adwaita1.Demo": (["adwaita-1-demo"], (.43, 0, .57, .5)),
    "gtk3-widget-factory": (["gtk3-widget-factory"], (.43, .5, .57, .5)),
}


def cell(cls):
    # windows are placed in logical pixels: SIZE over SCALE (desktops)
    sc = float(os.environ.get("SCALE", "1"))
    lw, lh = round(W / sc), round(H / sc)
    x, y, w, h = APPS[cls][1]
    ah = lh - TOP
    return round(x * lw) + 5, TOP + round(y * ah) + 5, round(w * lw) - 10, round(h * ah) - 10


BTOP_GO = pathlib.Path("/tmp/gate-btop-go")


def launch_apps():
    kill_apps()
    BTOP_GO.unlink(missing_ok=True)
    for cls, (argv, _) in APPS.items():
        procs.append(subprocess.Popen(argv, env=ENV, stdout=LOG, stderr=LOG, cwd=str(GATE)))
    for _ in range(60):
        time.sleep(0.5)
        have = eval_js("global.get_window_actors().map(a => a.meta_window.get_wm_class()).join(',')")[1]
        if all(c.lower() in have.lower() for c in APPS):
            break
    time.sleep(1.5)
    cells = {c: list(cell(c)) for c in APPS}
    # windows map at their own pace: tile, then re-tile until every one sits
    # in its cell (an untiled late window covers the probe points)
    for _ in range(8):
        placed = eval_js("let c=" + json.dumps(cells) + "; let n=0; for (const a of global.get_window_actors()) { const w=a.meta_window; "
                "const k=Object.keys(c).find(k => (w.get_wm_class()||'').toLowerCase()===k.toLowerCase()); if(!k) continue; "
                "const r=w.get_frame_rect(); if (Math.abs(r.x-c[k][0])<4 && Math.abs(r.y-c[k][1])<4) { n++; continue; } "
                "w.move_resize_frame(false, c[k][0], c[k][1], c[k][2], c[k][3]); } n")[1]
        if placed == str(len(APPS)):
            break
        time.sleep(1.0)
    BTOP_GO.touch()
    time.sleep(1.0)


def kill_apps():
    for name in ("gnome-text-editor", "adwaita-1-demo", "ptyxis", "ptyxis-agent", "gtk3-widget-factory", "btop",
                 "pulsar-theme-picker"):
        # -x matches the kernel's process name, cut to 15 characters:
        # gnome-text-editor and gtk3-widget-factory never matched in full,
        # and every theme stacked a new copy of each over the last, their
        # shadows piling into near-black gutters in the desktop shots
        subprocess.run(["pkill", "-x", name[:15]], capture_output=True)
    time.sleep(0.8)
    # reap them: an app killed but never waited on stays a zombie, and btop
    # in the next desktop shot listed every one of them at 0B
    for p in procs[:]:
        if p.args and p.args[0] == "gnome-shell":
            continue
        if p.poll() is not None:
            procs.remove(p)


def pt(*args, check=True):
    r = subprocess.run(PT + list(args), text=True, capture_output=True, env=ENV)
    if check and r.returncode:
        print(r.stdout, r.stderr)
        raise SystemExit(f"pulsar-theme {' '.join(args)} failed")
    return r


def quick_settings(name, checked=False):
    """Screenshot Quick Settings; the checked toggles' boxes, or None when
    they could not be read. `checked`: Do Not Disturb on for the shot, so a
    toggle is checked whatever the scheme (Dark Style is the only other one
    this Shell has, and a light variant leaves it off). Only toggles that
    take a click count: a one-mode theme locks Dark Style checked and
    insensitive, and :insensitive:checked is the accent darkened on purpose."""
    eval_js("global.get_window_actors().forEach(a => a.meta_window.minimize()); 1")
    if checked:
        dconf("/org/gnome/desktop/notifications/show-banners", "false")
    time.sleep(0.8)
    eval_js("Main.panel.statusArea.quickSettings.menu.open(false)")
    time.sleep(1.0)
    boxes, _ = eval_json("(() => { const out = []; const walk = a => { if (a.has_style_class_name?.('quick-toggle') && a.checked && a.reactive && a.is_mapped()) "
                         "{ const [x, y] = a.get_transformed_position(); out.push([x, y, a.width, a.height]); } "
                         "a.get_children().forEach(walk); }; walk(Main.panel.statusArea.quickSettings.menu.actor); "
                         "return JSON.stringify(out); })()")
    png = screenshot(name)
    eval_js("Main.panel.statusArea.quickSettings.menu.close(false)")
    if checked:
        sh("dconf", "reset", "/org/gnome/desktop/notifications/show-banners")
    return png, boxes


def theme_list():
    out = {}
    for ln in pt("list").stdout.splitlines():
        slug = ln[2:].split()[0]
        m = re.search(r"\[([a-z+]+)\]\s*$", ln)
        out[slug] = m.group(1).split("+") if m else ["dark"]
    return out


def palette(slug, mode):
    """The colors the probes expect, as the image's engine resolves them:
    its library, through pulsar-theme-data (one JSON line a call)."""
    r = subprocess.run([PT[0] + "-data"], input=json.dumps(["load_theme", slug]) + "\n", text=True,
                       capture_output=True, env=ENV)
    got = json.loads(r.stdout or "{}")
    if r.returncode or "ok" not in got:
        raise SystemExit(f"pulsar-theme-data could not load {slug}: {got.get('error') or r.stderr.strip()}")
    p = got["ok"]["variants"][mode]["p"]
    return {k: p[k]["hex"] for k in ("background", "background_deep", "window", "view", "accent", "popover")}

# ------------------------------------------------------------------ gate --


def selector_drift():
    """Every class/id our Shell sheet targets must still exist in the stock
    Shell stylesheet of THIS GNOME. A missing one is a silent no-op today and
    a stock-grey surface after the next upgrade."""
    stock = sh("gresource", "extract", "/usr/share/gnome-shell/gnome-shell-theme.gresource",
               "/org/gnome/shell/theme/gnome-shell-dark.css").stdout
    tpl_path = pathlib.Path("/usr/share/pulsar/theme/templates/gnome-shell.css") if IMAGE \
        else GATE / "templates" / "gnome-shell.css"
    tpl = re.sub(r"/\*.*?\*/", "", tpl_path.read_text(), flags=re.S)
    missing = set()
    # Classes the extension itself puts on the Shell (glass.js: .pulsar-glass
    # on the UI group, .pulsar-overview-ground, ...) are looked for in the
    # extension's own code instead: one it no longer sets is drift too.
    ext = pathlib.Path("/usr/share/gnome-shell/extensions") / EXT
    ours = "\n".join(p.read_text() for p in ext.glob("*.js"))
    for sel in re.findall(r"([^{}]+)\{", tpl):
        for tok in re.findall(r"[.#][A-Za-z][\w-]*", sel):
            if tok.startswith(".pulsar-"):
                found = re.search(r"(?<![\w-])" + re.escape(tok[1:]) + r"(?![\w-])", ours)
            else:
                found = re.search(re.escape(tok) + r"(?![\w-])", stock)
            if not found:
                missing.add(tok)
    return sorted(missing)


def gate(only):
    report = {"gnome_shell": sh("gnome-shell", "--version").stdout.strip(), "checks": [], "themes": {}}
    add = lambda name, ok, detail="": report["checks"].append({"check": name, "ok": bool(ok), "detail": detail})

    drift = selector_drift()
    add("shell selectors exist in this GNOME's stock stylesheet", not drift, ", ".join(drift))
    r = pt("audit", *only, check=False)
    add("contrast audit (WCAG AA) on every theme", r.returncode == 0, "" if r.returncode == 0 else r.stdout[-400:])

    start_shell()
    state = eval_js(f"Main.extensionManager.lookup('{EXT}')?.state")[1]
    add("pulsar-theme extension ACTIVE", state == "1", f"state={state}")

    ok, detail = extension_stress()
    add("extension survives Dark Style flips, a switch and a revert, sheets bounded", ok, detail)
    if not ok:
        stop_shell()
        report["ok"] = False
        (SHOTS / "gate-report.json").write_text(json.dumps(report, indent=1))
        print("\n".join(f"{'PASS' if c['ok'] else 'FAIL'}  {c['check']}" + (f"  -- {c['detail']}" if c["detail"] else "")
                        for c in report["checks"]))
        print(f"GATE FAIL on {report['gnome_shell']}")
        return 1

    for slug, modes in theme_list().items():
        if only and slug not in only:
            continue
        for mode in modes:
            pt("set", slug, "--no-restart")
            if len(modes) == 2:
                dconf("/org/gnome/desktop/interface/color-scheme", "'prefer-dark'" if mode == "dark" else "'default'")
                time.sleep(0.8)
            pal = palette(slug, mode)
            launch_apps()
            desk = screenshot(f"{slug}-{mode}-desktop")
            qs, boxes = quick_settings(f"{slug}-{mode}-quicksettings", checked=True)
            ex, ey, ew, eh = cell("org.gnome.TextEditor")
            ax, ay, aw, ah = cell("org.gnome.Adwaita1.Demo")
            probes = {"top bar = background_deep": (pixel(qs, W * 0.30, 6), [pal["background_deep"]]),
                      "Text Editor view = background": (pixel(desk, ex + ew * 0.85, ey + eh * 0.9), [pal["background"]]),
                      "libadwaita content = window|view": (pixel(desk, ax + aw * 0.95, ay + ah * 0.93),
                                                            [pal["window"], pal["view"]])}
            found = [b for b in boxes or [] if all(isinstance(x, (int, float)) for x in b) and b[2] > 20]
            if found:
                bx, by, bw, bh = found[0]
                probes["checked quick toggle = accent"] = (pixel(qs, bx + bw * 0.93, by + bh / 2), [pal["accent"]])
            res = {k: {"ok": any(close(seen, w) for w in want), "seen": seen, "want": want}
                   for k, (seen, want) in probes.items()}
            if not found:
                # no toggle to sample is a failure, never a skipped check
                res["checked quick toggle = accent"] = {
                    "ok": False, "want": [pal["accent"]],
                    "seen": "no checked quick toggle could be read" if boxes is None else "no checked quick toggle"}
            res["Ptyxis palette applied"] = {"ok": f"pulsar-{slug}" in sh("dconf", "dump", "/org/gnome/Ptyxis/").stdout}
            report["themes"][f"{slug}/{mode}"] = res
            bad = [k for k, v in res.items() if not v["ok"]]
            print(f"  {slug:12} {mode:5} " + ("PASS" if not bad else "FAIL " + "; ".join(
                f"{k} (saw {res[k].get('seen')}, want {res[k].get('want')})" for k in bad)), flush=True)
            for k in bad:
                add(f"{slug}/{mode}: {k}", False, f"saw {res[k].get('seen')} want {res[k].get('want')}")
    kill_apps()
    ok, detail = revert_check()
    add("revert is byte-exact and dconf-exact", ok, detail)
    stop_shell()
    bad = shell_log_problems("gate")
    add("Shell log has no pulsar-theme warnings and no JS errors", not bad,
        f"{len(bad)} lines, first: " + " | ".join(bad[:5]) if bad else "")

    report["ok"] = all(c["ok"] for c in report["checks"])
    (SHOTS / "gate-report.json").write_text(json.dumps(report, indent=1))
    print("\n".join(f"{'PASS' if c['ok'] else 'FAIL'}  {c['check']}" + (f"  -- {c['detail']}" if c["detail"] else "")
                    for c in report["checks"]))
    print(f"GATE {'PASS' if report['ok'] else 'FAIL'} on {report['gnome_shell']}")
    return 0 if report["ok"] else 1


# ours, plus any null entry (an orphan the Shell could no longer unload):
# both count against the bound
SHEETS = ("(() => { const t = imports.gi.St.ThemeContext.get_for_stage(global.stage).get_theme();"
          " return t.get_custom_stylesheets().filter(f => !f || (f?.get_path?.() || '').includes('/pulsar-theme/shell/')).length; })()")


def extension_stress():
    """The extension's reload paths, hammered: a theme swap on every Dark
    Style flip, a switch, a revert. The Shell must keep answering, and at no
    point may more than one of our sheets be loaded."""
    counts = []
    steps = [("set pulsar", lambda: pt("set", "pulsar", "--no-restart"))]
    for i in range(6):
        v = "'default'" if i % 2 == 0 else "'prefer-dark'"
        steps.append((f"Dark Style -> {v}", lambda v=v: dconf("/org/gnome/desktop/interface/color-scheme", v)))
    steps += [("set gruvbox", lambda: pt("set", "gruvbox", "--no-restart")),
              ("revert", lambda: pt("revert", "--to", "image"))]
    for label, fn in steps:
        fn()
        time.sleep(1.2)
        ok, n = eval_js(SHEETS)
        if not ok:
            if not eval_js("1")[0]:
                return False, f"Shell stopped answering after: {label}"
            return False, f"could not count stylesheets after {label}: {n[:300]}"
        try:
            n = int(n.strip('"'))
        except ValueError:
            return False, f"could not count stylesheets after {label}: {n}"
        counts.append(n)
        if n > 1:
            return False, f"{n} of our stylesheets loaded after: {label} (counts so far {counts})"
    if counts[-1] != 0:
        return False, f"a stylesheet is still loaded after revert (counts {counts})"
    # revert disabled the extension for stock; the theme runs need it back
    shutil.rmtree(pathlib.Path(os.environ["XDG_STATE_HOME"]) / "pulsar-theme", ignore_errors=True)
    sh("dconf", "reset", "/org/gnome/shell/enabled-extensions")
    sh("dconf", "reset", "/org/gnome/desktop/interface/color-scheme")
    time.sleep(1.5)
    return True, f"stylesheet counts per step: {counts}"


FOLDER_OPEN = ("Main.overview.showApps(); const ad = Main.overview._overview.controls._appDisplay; "
               "const f = (ad._orderedItems ?? []).find(i => i._folder); f._ensureFolderDialog(); f._dialog.popup(); 1")
FOLDER_ACTORS = ("const ad = Main.overview._overview.controls._appDisplay; "
                 "const f = (ad._orderedItems ?? []).find(i => i._folder); "
                 "const walk = a => 1 + a.get_children().reduce((n, c) => n + walk(c), 0); "
                 "JSON.stringify(f?._dialog ? walk(f._dialog) : null)")


def folders():
    """One app folder opened again and again, glass on: as many actors in it
    each time (glass.js once wrapped its own glass in more glass on every
    open), and the extension turned off after (what the lock screen's
    teardown does) with no JS error and the Shell still answering."""
    for k in ("glass", "window-glass", "lighting"):
        dconf(f"/org/gnome/shell/extensions/pulsar-theme/{k}", "true")
    dconf("/org/gnome/desktop/interface/enable-animations", "false")
    start_shell()
    counts = []
    for _ in range(3):
        eval_js(FOLDER_OPEN)
        time.sleep(1.5)
        n, why = eval_json(FOLDER_ACTORS)
        counts.append(n if n is not None else why)
        eval_js("Main.overview.hide(); 1")
        time.sleep(1.5)
    dconf("/org/gnome/shell/enabled-extensions", "['gamescale@arclight.digital', 'gate-harness@local']")
    time.sleep(2)
    alive = eval_js("1")[0]
    problems = shell_log_problems("folders")
    stop_shell()
    ok = isinstance(counts[0], int) and len(set(map(str, counts))) == 1 and alive and not problems
    print(f"actors in the folder, open after open: {counts}; Shell answering after the extension went off: {alive}")
    for ln in problems[:10]:
        print(f"  shell log: {ln}")
    print("FOLDERS PASS" if ok else "FOLDERS FAIL")
    return 0 if ok else 1


def snapshot_tree():
    home = pathlib.Path(os.environ["HOME"])
    files = {}
    for p in home.rglob("*"):
        rel = str(p.relative_to(home))
        if p.is_file() and not any(x in p.parts for x in (".cache", "dconf", "extensions", "gvfs-metadata")) \
                and not rel.startswith(".local/state/pulsar-theme"):
            files[rel] = p.read_bytes()
    return files, sh("dconf", "dump", "/").stdout


def revert_check():
    pt("revert", "--to", "image")
    shutil.rmtree(pathlib.Path(os.environ["XDG_STATE_HOME"]) / "pulsar-theme", ignore_errors=True)
    cfg = pathlib.Path(os.environ["XDG_CONFIG_HOME"])
    (cfg / "gtk-4.0").mkdir(parents=True, exist_ok=True)
    (cfg / "gtk-4.0" / "gtk.css").write_text("/* the user's own tweak */\nwindow { border-radius: 0; }\n")
    (cfg / "btop").mkdir(parents=True, exist_ok=True)
    (cfg / "btop" / "btop.conf").write_text('color_theme = "Default"\nupdate_ms = 1500\n')
    dconf("/org/gnome/desktop/interface/accent-color", "'green'")
    before_f, before_k = snapshot_tree()
    for t in ("pulsar", "tokyo-night", "gruvbox"):
        pt("set", t, "--no-restart")
    pt("revert", "--to", "image")
    after_f, after_k = snapshot_tree()
    df = sorted(k for k in set(before_f) | set(after_f) if before_f.get(k) != after_f.get(k))
    return (not df and before_k == after_k), (f"files differ: {df}" if df else "") + \
        ("" if before_k == after_k else " dconf differs")

# ------------------------------------------------------------ firstlogin --


def firstlogin():
    home = pathlib.Path(os.environ["HOME"])
    print("== 1. fresh account: pulsar-theme-init.service's ExecStart, before the Shell")
    print(pt("init").stdout.strip())
    print("   stamp:", (home / ".local/state/pulsar-theme/init.json").read_text().replace("\n", " "))
    start_shell()
    print("   extension state:", eval_js(f"Main.extensionManager.lookup('{EXT}')?.state")[1])
    launch_apps()
    screenshot("firstlogin-1-fresh-desktop")
    quick_settings("firstlogin-1-fresh-quicksettings")
    print("== 2. pulsar theme revert -> stock GNOME")
    print(pt("revert").stdout.strip())
    stop_shell()
    start_shell()
    launch_apps()
    screenshot("firstlogin-2-after-revert-desktop")
    quick_settings("firstlogin-2-after-revert-quicksettings")
    print("   next login's init:", pt("init").stdout.strip())
    stop_shell()
    print("== 3. an existing account with its own gtk.css and accent")
    for p in home.iterdir():
        shutil.rmtree(p) if p.is_dir() else p.unlink()
    sh("dconf", "reset", "-f", "/")
    (home / ".config/gtk-4.0").mkdir(parents=True)
    (home / ".config/gtk-4.0/gtk.css").write_text("/* mine */\n:root { --window-bg-color: #202020; }\n")
    dconf("/org/gnome/desktop/interface/accent-color", "'red'")
    print(pt("init").stdout.strip())
    print("   stamp:", (home / ".local/state/pulsar-theme/init.json").read_text().replace("\n", " "))
    print("   gtk.css untouched:", (home / ".config/gtk-4.0/gtk.css").read_text().startswith("/* mine */"))
    start_shell()
    launch_apps()
    screenshot("firstlogin-3-customised-desktop")
    stop_shell()

# --------------------------------------------------------------- restart --


def te_pids():
    return sh("pgrep", "-f", "gnome-text-editor", check=False).stdout.split()


def type_into_text_editor(text):
    eval_js("(() => { const w = global.get_window_actors().map(a => a.meta_window)"
            ".find(w => (w.get_wm_class()||'') === 'org.gnome.TextEditor'); w.activate(global.get_current_time()); })()")
    time.sleep(0.8)
    keys = ", ".join(str(ord(c)) for c in text)
    print("   typing:", eval_js(
        "(() => { const C = imports.gi.Clutter; const seat = global.stage.context.get_backend().get_default_seat();"
        " const kb = seat.create_virtual_device(C.InputDeviceType.KEYBOARD_DEVICE); let t = imports.gi.GLib.get_monotonic_time();"
        f" for (const u of [{keys}]) {{ const kv = C.unicode_to_keysym(u); kb.notify_keyval(t++, kv, C.KeyState.PRESSED);"
        " kb.notify_keyval(t++, kv, C.KeyState.RELEASED); } return 'typed'; })()"))
    time.sleep(1.0)


def notes_pids():
    return sh("pgrep", "-f", "theme-gate/gate-notes", check=False).stdout.split()


def restart():
    apps = pathlib.Path(os.environ["XDG_DATA_HOME"]) / "applications"
    apps.mkdir(parents=True, exist_ok=True)
    (apps / "digital.arclight.GateNotes.desktop").write_text(
        "[Desktop Entry]\nType=Application\nName=Notes (fixture)\n"
        "Exec=/usr/libexec/theme-gate/gate-notes\n")
    start_shell()
    pt("set", "pulsar", "--no-restart")
    procs.append(subprocess.Popen(["gnome-text-editor", str(SAMPLE)], env=ENV, stdout=LOG, stderr=LOG))
    procs.append(subprocess.Popen(["/usr/libexec/theme-gate/gate-notes"], env=ENV, stdout=LOG, stderr=LOG))
    procs.append(subprocess.Popen(["ptyxis", "--new-window"], env=ENV, stdout=LOG, stderr=LOG))
    time.sleep(5)
    print("== restart-apps sees:\n" + pt("restart-apps").stdout.rstrip())
    te0, n0 = te_pids(), notes_pids()
    print("== set gruvbox --restart (nothing unsaved)\n" + pt("set", "gruvbox", "--restart").stdout.rstrip())
    for i in range(12):
        time.sleep(1)
        wins = eval_js("global.get_window_actors().map(a => a.meta_window.get_title()).join(' | ')")[1]
        if "Text Editor" in wins:
            break
    print(f"   Text Editor window after {i + 1}s:", "Text Editor" in wins)
    te1, n1 = te_pids(), notes_pids()
    print(f"   Text Editor pid {te0} -> {te1}: {'RESTARTED' if te1 and te1 != te0 else 'NOT restarted'}")
    print(f"   Notes       pid {n0} -> {n1}: {'RESTARTED' if n1 and n1 != n0 else 'NOT restarted'}")
    print("   windows:", eval_js("global.get_window_actors().map(a => a.meta_window.get_title()).join(' | ')")[1])
    screenshot("restart-1-clean-restarted")
    # now Notes holds unsaved text
    subprocess.run(["pkill", "-f", "theme-gate/gate-notes"])
    time.sleep(1)
    procs.append(subprocess.Popen(["/usr/libexec/theme-gate/gate-notes", "--dirty"], env=ENV, stdout=LOG, stderr=LOG))
    time.sleep(3)
    n0 = notes_pids()
    print("== set tokyo-night --restart (Notes has unsaved text)\n" + pt("set", "tokyo-night", "--restart").stdout.rstrip())
    time.sleep(1)
    n1 = notes_pids()
    print(f"   Notes pid {n0} -> {n1}: {'KEPT OPEN -- its own Save Changes? dialog is up' if n1 == n0 else 'EXITED'}")
    print("   windows:", eval_js("global.get_window_actors().map(a => a.meta_window.get_title()).join(' | ')")[1])
    eval_js("global.get_window_actors().map(a => a.meta_window).filter(w => w.get_title() === 'Notes')"
            ".forEach(w => w.activate(global.get_current_time())); 1")
    time.sleep(1)
    screenshot("restart-2-unsaved-dialog")
    print("== no TTY: never prompts\n" + pt("set", "nord").stdout.rstrip())
    print("== don't ask again\n" + pt("config", "restart-prompt", "off").stdout.rstrip())
    stop_shell()


def picker():
    start_shell()
    pt("set", "pulsar", "--no-restart")
    procs.append(subprocess.Popen(["gnome-text-editor", str(SAMPLE)], env=ENV, stdout=LOG, stderr=LOG))
    time.sleep(3)
    procs.append(subprocess.Popen([PT[0] + "-picker"], env=ENV, stdout=LOG, stderr=LOG))
    time.sleep(5)
    place = ("for (const a of global.get_window_actors()) { const w=a.meta_window; if (w.get_title() !== 'Themes') continue;"
             f" w.move_resize_frame(false, {W // 2 - 800}, {H // 2 - 600}, 1600, 1200); w.activate(global.get_current_time()); }} 1")
    eval_js(place)
    time.sleep(1.5)
    screenshot("picker")
    subprocess.run(["pkill", "-f", "pulsar-theme-picker"])
    time.sleep(1)
    procs.append(subprocess.Popen([PT[0] + "-picker"], env=dict(ENV, PULSAR_PICKER_AUTOPICK="tokyo-night"),
                                  stdout=LOG, stderr=LOG))
    time.sleep(3)
    eval_js(place)
    time.sleep(4)
    screenshot("picker-restart-dialog")
    stop_shell()


def set_scale(scale):
    """Every virtual monitor's scale, through Mutter's DisplayConfig: the
    nearest one each one's current mode supports. The first is primary; the
    others stand in a row to its right, along the top edge."""
    from gi.repository import Gio, GLib
    bus = Gio.bus_get_sync(Gio.BusType.SESSION)
    def call(method, args=None):
        return bus.call_sync("org.gnome.Mutter.DisplayConfig", "/org/gnome/Mutter/DisplayConfig",
                             "org.gnome.Mutter.DisplayConfig", method, args, None, 0, -1, None).unpack()
    serial, monitors, _logical, props = call("GetCurrentState")
    # 1: logical (framebuffer scaling), where positions are in logical pixels
    logical_layout = props.get("layout-mode", 1) == 1
    config, x, got = [], 0, []
    for i, mon in enumerate(monitors):
        mode = [m for m in mon[1] if m[6].get("is-current")][0]
        sc = min(mode[5], key=lambda s: abs(s - scale))
        config.append((x, 0, sc, 0, i == 0, [(mon[0][0], mode[0], {})]))
        x += round(mode[1] / sc) if logical_layout else mode[1]
        got.append(sc)
    call("ApplyMonitorsConfig", GLib.Variant("(uua(iiduba(ssa{sv}))a{sv})", (serial, 1, config, {})))
    time.sleep(2)
    print(f"  scale {' + '.join(f'{sc:g}' for sc in got)}", flush=True)
    return got


# A full Quick Settings panel for the site's pictures, as a laptop has it.
# The gate's Shell has no NetworkManager, Bluetooth, UPower, audio or
# backlight, so the stock items for them stay hidden; these are the Shell's
# own QuickToggle / QuickMenuToggle / QuickSlider classes, in the stock
# order, beside the stock Dark Style and Do Not Disturb toggles. Idempotent.
QS_FULL = r"""(() => {
  if (global._pulsarQS) return 'already';
  global._pulsarQS = true;
  const qs = Main.panel.statusArea.quickSettings, menu = qs.menu;
  const {Gio, GObject, St} = imports.gi;
  // the top bar as a laptop's: network and volume beside the battery, and
  // not the gate's own unsafe-mode lock (it drives the Shell over Eval)
  qs._unsafeMode.hide();
  for (const n of ['audio-volume-medium-symbolic', 'network-wireless-signal-excellent-symbolic'])
    qs._indicators.insert_child_at_index(new St.Icon({icon_name: n, style_class: 'system-status-icon'}), 0);
  import('resource:///org/gnome/shell/ui/quickSettings.js').then(m => {
    // the battery, and the lock button the gate's session hides
    const sys = qs._system.quickSettingsItems[0];
    sys._powerToggle.set({title: '79%', gicon: new Gio.ThemedIcon({name: 'battery-level-80-symbolic'})});
    sys._powerToggle.visible = true;
    for (const c of sys.child.get_children())
      if (GObject.type_name(c.constructor.$gtype).includes('LockItem')) c.visible = true;
    const dark = qs._darkMode.quickSettingsItems[0];
    const dnd = qs._doNotDisturb.quickSettingsItems[0];
    const slider = (icon, v) => { const s = new m.QuickSlider({iconName: icon}); s.slider.value = v; return s; };
    menu.insertItemBefore(slider('audio-volume-medium-symbolic', 0.6), dark, 2);
    menu.insertItemBefore(slider('display-brightness-symbolic', 0.5), dark, 2);
    for (const t of [
      new m.QuickMenuToggle({title: 'Wi-Fi', subtitle: 'Home', iconName: 'network-wireless-signal-excellent-symbolic', toggleMode: true, checked: true, menuEnabled: true}),
      new m.QuickMenuToggle({title: 'Bluetooth', iconName: 'bluetooth-disabled-symbolic', toggleMode: true, menuEnabled: true}),
      new m.QuickMenuToggle({title: 'Power Mode', subtitle: 'Balanced', iconName: 'power-profile-balanced-symbolic', menuEnabled: true}),
      new m.QuickToggle({title: 'Night Light', iconName: 'night-light-symbolic', toggleMode: true}),
    ])
      menu.insertItemBefore(t, dark);
    const air = new m.QuickToggle({title: 'Airplane Mode', iconName: 'airplane-mode-symbolic', toggleMode: true});
    const next = dnd.get_next_sibling();
    if (next) menu.insertItemBefore(air, next); else menu.addItem(air);
  }).catch(e => logError(e, 'pulsar QS_FULL'));
  return 'ok';
})()"""


def full_quick_settings():
    print("  quick settings:", eval_js(QS_FULL)[1], flush=True)
    time.sleep(1)


def desktops(only):
    """The site's desktop pictures: every theme x variant with the effects on,
    as a new account has them (the gate's own account has them off). Apps
    start after each theme is set, since GTK takes the glass half at launch."""
    for k in ("glass", "window-glass", "lighting", "power-on", "glow"):
        dconf(f"/org/gnome/shell/extensions/pulsar-theme/{k}", "true")
    # SCALE (1.25 with SIZE=3200x2000): the desktop laid out at SIZE/SCALE
    # -- the 2560x1600 the four apps' cells need -- and drawn at every pixel
    # of SIZE, so the picture is sharper than the layout. A fractional scale
    # needs Mutter's framebuffer scaling, set before the Shell starts.
    if os.environ.get("SCALE") and float(os.environ["SCALE"]) % 1:
        dconf("/org/gnome/mutter/experimental-features", "['scale-monitor-framebuffer']")
    start_shell()
    if os.environ.get("SCALE"):
        set_scale(float(os.environ["SCALE"]))
    full_quick_settings()
    for slug, modes in theme_list().items():
        if only and slug not in only:
            continue
        for mode in modes:
            kill_apps()
            pt("set", slug, "--no-restart")
            if len(modes) == 2:
                dconf("/org/gnome/desktop/interface/color-scheme", "'prefer-dark'" if mode == "dark" else "'default'")
            # the theme's wallpaper, when the builder's render is not in
            # this image (WALLS: a directory of <slug>-<mode>.png)
            wall = pathlib.Path(os.environ.get("WALLS", "/nonexistent")) / f"{slug}-{mode}.png"
            if wall.exists():
                for k in ("picture-uri", "picture-uri-dark"):
                    dconf(f"/org/gnome/desktop/background/{k}", f"'file://{wall}'")
            time.sleep(1.5)
            launch_apps()
            time.sleep(2)
            # Quick Settings open over the apps: glass, light and Glow in
            # one frame (its checked toggles and slider are accent-filled)
            eval_js("Main.panel.statusArea.quickSettings.menu.open(); 1")
            time.sleep(1.5)
            screenshot(f"{slug}-{mode}-desktop")
            eval_js("Main.panel.statusArea.quickSettings.menu.close(); 1")
            print(f"  {slug:12} {mode:5} shot", flush=True)
    kill_apps()
    stop_shell()


# ----------------------------------------------------------------- glass --

# The glass on each surface, as glass.js keeps it: a Surface per offscreen-
# painted host (a menu's BoxPointer, an OSD, the banner bin, the dash) with a
# mirror under it (the blur) and one over it (the light), and a WindowGlass
# per GTK window with its blur inside the window actor. It reads glass.js's
# own bookkeeping (Glass._surfaces, Glass._windows, Surface._under/_over/
# _backdrop/_lightActor/_box, WindowGlass._backdrop): if glass.js renames
# them, this fails loudly with "update GLASS_PROBE", never passes silently.
# Every rectangle is in stage pixels, off the actors' transforms.
GLASS_PROBE = r"""(() => {
  const g = Main.extensionManager.lookup('EXT')?.stateObj?._glass;
  if (!(g?._surfaces instanceof Map) || !(g?._windows instanceof Map))
    return JSON.stringify([{name: 'glass', error: 'no Glass with _surfaces and _windows: the extension is off, or ' +
      'glass.js renamed its internals (update GLASS_PROBE in scenario.py)'}]);
  const r = a => { const [x, y] = a.get_transformed_position(); const [w, h] = a.get_transformed_size();
    return [x, y, w, h].map(v => Math.round(v * 100) / 100); };
  const layer = a => a ? {rect: r(a), visible: a.visible, mapped: a.is_mapped()} : null;
  // key: what glass.js files the surface under when it isn't the host;
  // follow: the actor whose fade the glass copies when it isn't the host
  const surf = (name, host, key, follow) => {
    if (!host) return {name, error: 'the Shell has no such actor'};
    const f = follow ?? host;
    const o = {name, kind: 'surface', host: r(host), shown: host.visible && host.is_mapped() && f.visible && f.is_mapped(),
               opacity: f.opacity};
    const s = g._surfaces.get(key ?? host);
    if (!s) return Object.assign(o, {error: 'no glass surface for it'});
    o.box = s._box ? r(s._box) : null;
    // beside: next to the host, or with only other glass between (two
    // surfaces on one host: Alt+Tab's apps and its thumbnails)
    const glassOnly = (m, next) => { let a = m[next](); while (a && a !== host && a.toString().includes('PulsarGlassMirror')) a = a[next](); return a === host; };
    for (const [k, m, next] of [['under', s._under, 'get_next_sibling'], ['over', s._over, 'get_previous_sibling']])
      o[k] = m ? Object.assign(layer(m), {opacity: m.opacity, parent: m.get_parent() === host.get_parent(),
                                          beside: glassOnly(m, next)}) : null;
    o.blur = layer(s._backdrop);
    o.light = layer(s._lightActor);
    return o;
  };
  const win = w => {
    const a = w.get_compositor_private(), f = w.get_frame_rect();
    const o = {name: 'window ' + (w.get_gtk_application_id?.() || w.get_wm_class()) + (w.get_transient_for() ? ' popup' : ''),
               kind: 'window', frame: [f.x, f.y, f.width, f.height], monitor: w.get_monitor(), shown: !!a?.is_mapped()};
    const wg = a && g._windows.get(a);
    if (!wg) return Object.assign(o, {error: 'no window glass for it'});
    o.blur = wg._backdrop ? Object.assign(layer(wg._backdrop), {inWindow: wg._backdrop.get_parent() === a}) : null;
    return o;
  };
  const out = [];
  WHAT
  return JSON.stringify(out); })()""".replace("EXT", EXT)


def near(a, b, tol):
    return abs(a - b) <= tol


def finite(*rects):
    return all(r and all(isinstance(v, (int, float)) for v in r) for r in rects)


def glass_faults(rec, tol=1.5):
    """What is wrong with one probed surface or window, as readable lines."""
    if rec.get("error"):
        return [rec["error"]]
    # a NaN in the Shell comes back as null: an actor placed at NaN never draws
    rects = [rec.get("host") or rec.get("frame"), rec.get("box")] + \
        [(rec.get(k) or {}).get("rect") for k in ("under", "over", "blur", "light")]
    if not finite(*[r for r in rects if r is not None]):
        return [f"a rectangle is not a number: {rects}"]
    f = []
    if not rec.get("shown"):
        f.append("not on screen (the fixture did not show it)")
    if rec["kind"] == "surface":
        host = rec["host"]
        for k in ("under", "over"):
            m = rec.get(k)
            if not m:
                f.append(f"no {k} mirror")
                continue
            if not m["parent"]:
                f.append(f"{k} mirror is not in the host's parent")
            elif not m["beside"]:
                f.append(f"{k} mirror is not stacked right {'below' if k == 'under' else 'above'} the host")
            if not (m["visible"] and m["mapped"]):
                f.append(f"{k} mirror hidden while the host shows")
            if m["opacity"] != rec["opacity"]:
                f.append(f"{k} mirror opacity {m['opacity']}, host {rec['opacity']}")
            if not all(near(a, b, tol) for a, b in zip(m["rect"], host)):
                f.append(f"{k} mirror at {m['rect']}, host at {host}")
        box = rec.get("box")
        if not box:
            f.append("no styled box to shape the glass to")
        # the blur and the light reach past the box by a pad on every side
        # (a shadow, a glow): centered on it and covering it, whatever the pad
        for k in ("blur", "light"):
            lay = rec.get(k)
            if not lay:
                f.append(f"no {k} layer")
            elif not (lay["visible"] and lay["mapped"]):
                f.append(f"{k} layer hidden with the effect on")
            elif box:
                f += covers(k, lay["rect"], box, tol)
    else:
        lay = rec.get("blur")
        if not lay:
            f.append("no blur layer")
        elif not (lay["visible"] and lay["mapped"] and lay["inWindow"]):
            f.append(f"blur layer not shown in the window (visible={lay['visible']} mapped={lay['mapped']} "
                     f"inWindow={lay['inWindow']})")
        else:
            f += covers("blur", lay["rect"], rec["frame"], tol)
    return f


def covers(k, outer, inner, tol):
    ox, oy, ow, oh = outer
    ix, iy, iw, ih = inner
    f = []
    if not (near(ox + ow / 2, ix + iw / 2, tol) and near(oy + oh / 2, iy + ih / 2, tol)):
        f.append(f"{k} layer {outer} is not centered on {inner}")
    if ow < iw - tol or oh < ih - tol:
        f.append(f"{k} layer {outer} is smaller than {inner}")
    return f


def probe_glass(what, settle=6.0):
    """Probe until every surface in `what` (JS pushing onto `out`) is right,
    or `settle` seconds have gone: glass lays out a frame after its host."""
    js = GLASS_PROBE.replace("WHAT", what)
    t0, recs, faults = time.monotonic(), [], {"probe": ["no answer"]}
    while True:
        recs, why = eval_json(js)
        if recs is None:
            faults = {"probe": [f"Eval failed: {why}"]}
        else:
            faults = {r["name"]: glass_faults(r) for r in recs}
            if not any(faults.values()):
                break
        if time.monotonic() - t0 > settle:
            break
        time.sleep(0.3)
    return recs, faults


def wait_for(js, want="true", secs=10.0):
    """Poll a Shell expression until it is `want` (as Eval prints it)."""
    t0 = time.monotonic()
    while time.monotonic() - t0 < secs:
        if eval_js(js)[1] == want:
            return True
        time.sleep(0.25)
    return False


# The second monitor the glass scenario adds, right of the first: past glass
# bugs lived there (e0b025a: blur reaching into a neighbor was never redrawn).
GLASS_SECOND = "1920x1200"
GLASS_SCALES = (1.0, 1.25)
POPOVER_APP = "digital.arclight.GatePopover"


def popover_action(name):
    sh("gdbus", "call", "--session", "--dest", POPOVER_APP, "--object-path", "/digital/arclight/GatePopover",
       "--method", "org.gtk.Actions.Activate", name, "[]", "{}", check=False)


# A game covering its monitor (glass.js Glass._watchCover): window glass
# beneath it is off, and every blur on that monitor holds still instead of
# blurring again on each frame the game draws. The game is
# gate-game (rust/theme-gate), redrawing every frame; a blur's work is counted by
# wrapping that LiveBlur's own _blur (the pyramid, run once per fresh blur).
GAME_JS = r"""(() => {
  const g = Main.extensionManager.lookup('EXT')?.stateObj?._glass;
  globalThis.__gate ??= {frames: 0};
  if (!__gate.paintId) __gate.paintId = global.stage.connect('before-paint', () => __gate.frames++);
  const game = () => global.get_window_actors().find(a => a.meta_window.get_title() === 'GateGame');
  const app = id => global.get_window_actors().find(a => a.meta_window.get_gtk_application_id?.() === id &&
    !a.meta_window.get_transient_for());
  const count = e => { if (!e) return null; if (!e.__gateBlur) { const f = e._blur; e.__gateBlur = 0;
    e._blur = function (...a) { this.__gateBlur++; return f.apply(this, a); }; } return e; };
  const backdrop = id => g?._windows.get(app(id))?._backdrop;
  WHAT
})()""".replace("EXT", EXT)


def glass_stack(add):
    """A collapsed notification group in the date menu stacks its older cards
    behind the newest, and on glass each card behind is cut wherever a card
    over it lies (glass.js StackCut), or its text reads through. Nothing else
    in the gate builds a stack, so nothing else draws that shader; on GNOME
    51 it is a different shader API from 50's (Shell.GLSLEffect is gone).
    Three identical cards against one: where the newest card lies, a working
    cut leaves the two screenshots the same."""
    set_scale(1.0)
    menu = "Main.panel.statusArea.dateMenu.menu"
    # Main.notify's notifications all come from the one system source, so they
    # land in one group, as the calendar-notification surface's does
    notify = "for (let i = 0; i < N; i++) Main.notify('Stacked card', 'the same words on every card'); 1"
    group = (f"(() => {{ const walk = a => a.constructor.name === 'NotificationMessageGroup' ? a : "
             f"a.get_children().map(walk).find(Boolean); return walk({menu}.actor); }})()")
    # the newest card: the group paints its children last to first
    top = (f"(() => {{ const g = {group}; const b = g?.get_children().find(c => c.visible && c.child?.get_theme_node); "
           "if (!b) return JSON.stringify(null); const a = b.child; const [x, y] = a.get_transformed_position(); "
           "const [w, h] = a.get_transformed_size(); return JSON.stringify([x, y, w, h]); })()")

    def stacked(n, name):
        eval_js("Main.messageTray.getSources().forEach(s => s.destroy()); 1")
        time.sleep(1.0)
        eval_js(notify.replace("N", str(n)))
        time.sleep(1.5)
        eval_js(f"{menu}.open(false); 1")
        time.sleep(2.5)
        rect, _ = eval_json(top)
        cut = eval_json(f"(() => {{ const g = {group}; if (!g) return JSON.stringify(null); "
                        "return JSON.stringify(g.get_children().map(c => c.child ?? c)"
                        f".map(a => a.get_effect?.('{STACK_EFFECT}')).filter(Boolean)"
                        ".map(e => ({enabled: e.enabled, over: e._lay?.() ?? -1}))); })()")[0]
        out = SHOTS / f"stack-{name}.png"
        SHOTS.mkdir(exist_ok=True)
        sh("gdbus", "call", "--session", "--dest", "org.gnome.Shell.Screenshot", "--object-path",
           "/org/gnome/Shell/Screenshot", "--method", "org.gnome.Shell.Screenshot.Screenshot",
           "false", "false", str(out), check=False)
        eval_js(f"{menu}.close(false); Main.messageTray.getSources().forEach(s => s.destroy()); 1")
        time.sleep(1.0)
        return rect, cut, out

    one_rect, _, one = stacked(1, "one")
    three_rect, cuts, three = stacked(3, "three")
    # back to the scale the scale loop left, which the game checks expect
    set_scale(GLASS_SCALES[-1])
    run = {"one": one_rect, "three": three_rect, "effects": cuts}
    behind = [c for c in (cuts or []) if c["over"] > 0]
    add("stack: the cards behind the newest carry the cut, and something lies over them",
        len(behind) >= 2, f"{cuts}")
    if not (one_rect and three_rect):
        add("stack: the newest card reads the same over two cards as over none", False,
            f"no card found: {one_rect} / {three_rect}")
        return run
    import gi
    gi.require_version("GdkPixbuf", "2.0")
    from gi.repository import GdkPixbuf
    a, b = GdkPixbuf.Pixbuf.new_from_file(str(one)), GdkPixbuf.Pixbuf.new_from_file(str(three))
    # inside the newest card, clear of its rounded edge; it sits in the same
    # place either way, so the rect from the three-card run is used for both
    x, y, w, h = (int(v) for v in three_rect)
    diffs = []
    for img_a, img_b in ((a, b),):
        n, stride = img_a.get_n_channels(), img_a.get_rowstride()
        pa, pb = img_a.get_pixels(), img_b.get_pixels()
        for yy in range(y + 6, y + h - 6, 2):
            for xx in range(x + 12, x + w - 12, 2):
                o = yy * stride + xx * n
                diffs.append(max(abs(pa[o + k] - pb[o + k]) for k in range(3)))
    moved = sum(1 for d in diffs if d > 24) / max(len(diffs), 1)
    run["moved"] = moved
    add("stack: the newest card reads the same over two cards as over none",
        bool(diffs) and moved < 0.01 and abs(one_rect[1] - three_rect[1]) < 2,
        f"{moved:.2%} of its pixels moved; card at {one_rect} then {three_rect}")
    return run


def glass_game(add):
    js = lambda what: eval_js(GAME_JS.replace("WHAT", what))[1]
    jsj = lambda what: eval_json(GAME_JS.replace("WHAT", what))[0]
    run = {}
    game = []

    def start(*args):
        game.append(subprocess.Popen(["/usr/libexec/theme-gate/gate-game", *map(str, args)], env=ENV,
                                     stdout=LOG, stderr=LOG))
        up = wait_for(GAME_JS.replace("WHAT", "return !!game()?.is_mapped();"), secs=15)
        time.sleep(1.0)
        return up

    def stop():
        for p in game:
            p.terminate()
            p.wait(5)
        game.clear()
        wait_for(GAME_JS.replace("WHAT", "return !!game();"), want="false", secs=5)
        time.sleep(1.0)

    def work(effect, secs=2.0):
        """(frames drawn, fresh blurs of `effect`) over `secs`."""
        js(f"const e = count({effect}); if (e) e.__gateBlur = 0; __gate.frames = 0; return 1;")
        time.sleep(secs)
        return jsj(f"return JSON.stringify([__gate.frames, ({effect})?.__gateBlur ?? null]);") or [0, None]

    mons, _ = eval_json("JSON.stringify(Main.layoutManager.monitors.map(m => [m.x, m.y, m.width, m.height]))")
    demo, pop = "'org.gnome.Adwaita1.Demo'", f"'{POPOVER_APP}'"

    # a fullscreen game over the demo, on the first monitor
    start("fullscreen", 0)
    off = js(f"return backdrop({demo})?.visible;")
    add("game: window glass beneath a fullscreen game is off", off == "false", f"visible={off}")
    js("Main.panel.statusArea.quickSettings.menu.open(false); return 1;")
    time.sleep(1.0)
    qs = "g._surfaces.get(Main.panel.statusArea.quickSettings.menu._boxPointer)?._blur"
    frames, blurs = work(qs)
    run["quick settings over a fullscreen game"] = {"frames": frames, "blurs": blurs}
    add("game: Quick Settings over a fullscreen game blurs once and holds",
        frames >= 20 and blurs is not None and blurs <= 2, f"{blurs} blurs in {frames} frames")
    js("Main.panel.statusArea.quickSettings.menu.close(false); return 1;")
    stop()
    back = js(f"return backdrop({demo})?.visible;")
    add("game: window glass is back when the fullscreen game quits", back == "true", f"visible={back}")

    # a borderless game exactly the size of the second monitor, over the
    # popover fixture's window there
    if mons and len(mons) > 1:
        x, y, w, h = mons[1]
        start("borderless", w, h)
        js(f"game().meta_window.move_resize_frame(false, {x}, {y}, {w}, {h}); return 1;")
        time.sleep(1.0)
        rect = js("const r = game().meta_window.get_frame_rect(); return [r.x, r.y, r.width, r.height].join(' ');")
        off = js(f"return backdrop({pop})?.visible;")
        add("game: window glass beneath a borderless monitor-sized game is off", off == "false",
            f"visible={off}, game at {rect}, monitor {mons[1]}")
        stop()
        back = js(f"return backdrop({pop})?.visible;")
        add("game: window glass is back when the borderless game quits", back == "true", f"visible={back}")

    # Glass off while a game runs (GameMode has a client) or in Power Saver,
    # each by its own switch: the Shell as with Glass and Lighting off, and
    # GTK windows' glass, which they keep, held still. Read back as glass.js
    # keeps it: the uiGroup classes the sheet keys off, the top bar's glass,
    # the open Quick Settings' blur and light.
    state = ("const ui = Main.layoutManager.uiGroup; const s = g._surfaces.get("
             "Main.panel.statusArea.quickSettings.menu._boxPointer); return [ui.has_style_class_name('pulsar-glass'), "
             "ui.has_style_class_name('pulsar-lit'), !!g._panel, !!s?._backdrop.visible, !!s?._lightActor.visible]"
             ".join(' ');")
    on, off = "true true true true true", "false false false false false"
    actors = ("let n = 0; const walk = a => { n++; a.get_children().forEach(walk); }; walk(global.stage); return n;")
    blur = f"g._windows.get(app({demo}))?._blur"

    def glass_now(want):
        # (Eval answers a string JSON-encoded)
        return wait_for(GAME_JS.replace("WHAT", state), want=json.dumps(want), secs=5)

    js("Main.panel.statusArea.quickSettings.menu.open(false); return 1;")
    time.sleep(1.0)
    if shutil.which("gamemoded"):
        gm = subprocess.Popen(["gamemoded"], stdout=LOG, stderr=LOG)
        time.sleep(1.0)
        start("borderless", 800, 600)
        js(f"game().meta_window.move_resize_frame(false, {mons[0][0] + 300}, {mons[0][1] + 200}, 800, 600); return 1;")
        js("Main.panel.statusArea.quickSettings.menu.open(false); return 1;")
        time.sleep(1.0)
        gamemode = lambda m: sh("gdbus", "call", "--session", "--dest", "com.feralinteractive.GameMode",
                                "--object-path", "/com/feralinteractive/GameMode", "--method",
                                f"com.feralinteractive.GameMode.{m}", str(game[0].pid), check=False)
        gamemode("RegisterGame")
        time.sleep(1.0)
        add("gaming: glass stays on by default while a game runs", glass_now(on), js(state))
        dconf(f"/org/gnome/shell/extensions/pulsar-theme/glass-off-gaming", "true")
        add("gaming: switched on, the glass is off while a game runs", glass_now(off), js(state))
        held = work(blur)
        run["gaming, GTK window glass"] = held
        add("gaming: a GTK window's glass holds still while the glass is off",
            held[0] >= 20 and held[1] is not None and held[1] <= 2, f"{held[1]} blurs in {held[0]} frames")
        gamemode("UnregisterGame")
        add("gaming: the glass is back when the game leaves GameMode", glass_now(on), js(state))
        gamemode("RegisterGame")
        glass_now(off)
        stop()
        gm.terminate()
        gm.wait(5)
        add("gaming: the glass is back when gamemoded goes", glass_now(on), js(state))
        sh("dconf", "reset", "/org/gnome/shell/extensions/pulsar-theme/glass-off-gaming")
    else:
        add("gaming: gamemoded is in the image", False, "no gamemoded")

    ppd = subprocess.Popen(["/usr/libexec/theme-gate/gate-fakeppd"], stdout=LOG, stderr=LOG)
    time.sleep(1.5)
    profile = lambda p: sh("gdbus", "call", "--system", "--dest", "org.freedesktop.UPower.PowerProfiles",
                           "--object-path", "/org/freedesktop/UPower/PowerProfiles", "--method",
                           "org.freedesktop.DBus.Properties.Set", "org.freedesktop.UPower.PowerProfiles",
                           "ActiveProfile", f"<'{p}'>", check=False)
    profile("power-saver")
    add("power saver: the glass is off in Power Saver", glass_now(off), js(state))
    profile("balanced")
    add("power saver: the glass is back when Power Saver ends", glass_now(on), js(state))
    dconf("/org/gnome/shell/extensions/pulsar-theme/glass-off-power-saver", "false")
    profile("power-saver")
    time.sleep(1.0)
    add("power saver: switched off, the glass stays on in Power Saver", glass_now(on), js(state))
    sh("dconf", "reset", "/org/gnome/shell/extensions/pulsar-theme/glass-off-power-saver")
    add("power saver: switched back on, the glass goes at once", glass_now(off), js(state))
    profile("balanced")
    glass_now(on)
    # twenty times off and on with Quick Settings open: nothing left behind
    before = js(actors)
    for i in range(20):
        profile("power-saver")
        glass_now(off)
        profile("balanced")
        glass_now(on)
    after = js(actors)
    run["actors after 20 flips"] = [before, after]
    add("power saver: twenty flips leave no actors behind", before == after, f"{before} actors before, {after} after")
    js("Main.panel.statusArea.quickSettings.menu.close(false); return 1;")
    ppd.terminate()
    ppd.wait(5)
    return run


def glass():
    """Glass and light on, two monitors, at 1.0 and 1.25: for each surface
    (Quick Settings, a desktop menu on the second monitor, the OSD on each
    monitor, a banner, the dash, a GTK4 window, a GTK popover) the glass
    exists, sits exactly where its host does, shows while it shows, and
    nothing in the Shell's log says glass.js caught an error. Writes
    glass-report.json; exit 1 on any failure."""
    for k in ("glass", "window-glass", "lighting", "power-on", "glow", "focus-brackets"):
        dconf(f"/org/gnome/shell/extensions/pulsar-theme/{k}", "true")
    # (Mutter 50 lays out in logical pixels and takes 1.25 as it is: no
    # scale-monitor-framebuffer, which it logs as an unknown feature)
    start_shell(extra_monitors=[GLASS_SECOND])
    # the theme after the switches, before the apps: GTK takes its glass half
    # (translucent grounds) from gtk.css at launch
    pt("set", "pulsar", "--no-restart")
    kill_apps()
    procs.append(subprocess.Popen(["adwaita-1-demo"], env=ENV, stdout=LOG, stderr=LOG))
    procs.append(subprocess.Popen(["/usr/libexec/theme-gate/gate-popover"], env=ENV, stdout=LOG, stderr=LOG))
    report = {"gnome_shell": sh("gnome-shell", "--version").stdout.strip(), "runs": {}, "checks": []}
    add = lambda name, ok, detail="": report["checks"].append({"check": name, "ok": bool(ok), "detail": detail})
    apps = ("org.gnome.Adwaita1.Demo", POPOVER_APP)
    up = wait_for("['" + "','".join(apps) + "'].every(id => global.get_window_actors()"
                  ".some(a => a.meta_window.get_gtk_application_id?.() === id))", secs=30)
    add("the GTK4 windows came up", up)
    for scale in GLASS_SCALES:
        got = set_scale(scale)
        tag = f"scale {scale:g}"
        mons, _ = eval_json("JSON.stringify(Main.layoutManager.monitors.map(m => [m.x, m.y, m.width, m.height]))")
        if not mons or len(mons) < 2:
            add(f"{tag}: two monitors", False, f"monitors: {mons}")
            continue
        (px, py, _pw, _ph), (sx, sy, _sw, _sh) = mons[0], mons[1]
        # the demo on the first monitor, the popover's window on the second
        place = {"org.gnome.Adwaita1.Demo": [px + 60, py + 80, 1000, 700], POPOVER_APP: [sx + 60, sy + 80, 700, 500]}
        placed = wait_for("(() => { const c = " + json.dumps(place) + "; let n = 0; for (const a of global.get_window_actors()) { "
                          "const w = a.meta_window, k = w.get_gtk_application_id?.(); if (!c[k] || w.get_transient_for()) continue; "
                          "const r = w.get_frame_rect(); if (Math.abs(r.x - c[k][0]) < 4 && Math.abs(r.y - c[k][1]) < 4) n++; "
                          "else w.move_resize_frame(false, ...c[k]); } return n; })()", want=str(len(place)))
        add(f"{tag}: windows placed on both monitors", placed)
        run = {}

        def check(label, what, before="", after="", settle=6.0):
            if before:
                eval_js(f"try {{ {before}; }} catch (e) {{ log('gate: ' + e); }} 1")
            recs, faults = probe_glass(what, settle)
            if after:
                eval_js(f"try {{ {after}; }} catch (e) {{ log('gate: ' + e); }} 1")
            run[label] = recs
            bad = {k: v for k, v in faults.items() if v}
            add(f"{tag}: {label}", not bad and bool(recs),
                "; ".join(f"{k}: {', '.join(v)}" for k, v in bad.items()) if bad else
                ("" if recs else "nothing probed"))

        qs = "Main.panel.statusArea.quickSettings.menu"
        check("Quick Settings", f"out.push(surf('quick settings', {qs}._boxPointer))",
              before=f"{qs}.open(false)", after=f"{qs}.close(false)")
        # a desktop menu on the second monitor, opened where a click would
        bg = "Main.layoutManager._bgManagers[1].backgroundActor._backgroundMenu"
        check("desktop menu on the second monitor", f"out.push(surf('desktop menu', {bg}._boxPointer))",
              before=f"Main.layoutManager.setDummyCursorGeometry({sx + 300}, {sy + 300}, 0, 0); {bg}.open(false)",
              after=f"{bg}.close(false)")
        # the OSD on each monitor, held up: it hides itself after 1.5s
        check("OSD on each monitor",
              "Main.osdWindowManager._osdWindows.forEach((o, i) => out.push(surf('osd ' + i, o)))",
              before="Main.osdWindowManager.showAll(new imports.gi.Gio.ThemedIcon({name: 'audio-volume-medium-symbolic'}), "
                     "'Volume', 0.5, 1); for (const o of Main.osdWindowManager._osdWindows) if (o._hideTimeoutId) { "
                     "imports.gi.GLib.source_remove(o._hideTimeoutId); o._hideTimeoutId = 0; }",
              after="Main.osdWindowManager.hideAll()")
        # a critical banner: it stays until it is dismissed
        check("notification banner", "out.push(surf('banner', Main.messageTray._bannerBin))",
              before="import('resource:///org/gnome/shell/ui/messageTray.js').then(m => { "
                     "const src = new m.Source({title: 'Pulsar glass'}); Main.messageTray.add(src); "
                     "src.addNotification(new m.Notification({source: src, title: 'Glass', body: 'a banner', "
                     "urgency: m.Urgency.CRITICAL})); })",
              after="Main.messageTray.getSources().forEach(s => s.destroy())")
        check("dash", "out.push(surf('dash', Main.overview.dash))",
              before="Main.overview.show()", after="Main.overview.hide()")
        wait_for("Main.overview.visible", want="false", secs=5)
        wins = ("global.get_window_actors().map(a => a.meta_window).filter(w => ['" + "','".join(apps) +
                "'].includes(w.get_gtk_application_id?.()) && !w.get_transient_for()).forEach(w => out.push(win(w)))")
        check("GTK4 windows", wins)
        popped = ("global.get_window_actors().map(a => a.meta_window).filter(w => w.get_transient_for() && "
                  "w.get_transient_for().get_gtk_application_id?.() === '" + POPOVER_APP + "')")
        popover_action("popup")
        opened = wait_for(popped + ".length > 0", secs=8)
        if opened:
            check("GTK popover on the second monitor", popped + ".forEach(w => out.push(win(w)))")
        else:
            add(f"{tag}: GTK popover on the second monitor", False, "the fixture's popover never opened a window")
        popover_action("popdown")
        wait_for(popped + ".length", want="0", secs=5)
        report["runs"][tag] = {"scales": got, "monitors": mons, "probed": run}
    report["runs"]["game"] = glass_game(add)
    # last: it changes the scale and leaves the system source's notifications
    # in its wake, neither of which the game checks expect
    report["runs"]["stack"] = glass_stack(add)
    kill_apps()
    stop_shell()
    bad = shell_log_problems("glass")
    add("Shell log has no pulsar-theme warnings and no JS errors", not bad,
        f"{len(bad)} lines, first: " + " | ".join(bad[:5]) if bad else "")
    report["ok"] = all(c["ok"] for c in report["checks"])
    SHOTS.mkdir(exist_ok=True)
    (SHOTS / "glass-report.json").write_text(json.dumps(report, indent=1))
    print("\n".join(f"{'PASS' if c['ok'] else 'FAIL'}  {c['check']}" + (f"  -- {c['detail']}" if c["detail"] else "")
                    for c in report["checks"]))
    print(f"GLASS {'PASS' if report['ok'] else 'FAIL'} on {report['gnome_shell']}")
    return 0 if report["ok"] else 1


# ----------------------------------------------------------------- leaks --

# Every visible Shell widget under ROOT, in every state it can take, as the
# Shell itself resolves it: background, text and border color off its theme
# node. Keys are a path of style classes and child indices, so the same
# widget has the same key under any theme.
WALK = r"""(() => { const St = imports.gi.St; const out = {};
  const nm = a => { const id = a.get_name?.() || ''; const c = (a.get_style_class_name?.() || '').trim();
    return (id ? '#' + id : '') + (c ? '.' + c.split(' ').filter(Boolean).join('.') : '') || a.constructor.$gtype?.name || 'actor'; };
  const col = c => (c && c.alpha) ? [c.red, c.green, c.blue, c.alpha].join(',') : null;
  const shadow = n => col(n.get_box_shadow()?.color);
  // only labels, icons and entries draw in their text color; a container's
  // is only what its children inherit
  const leaf = a => a instanceof St.Label || a instanceof St.Icon || a instanceof St.Entry;
  const leaves = (a, path, fn) => a.get_children().forEach((c, i) => {
    if (!c.visible) return;
    const p = path + ' > ' + nm(c) + '[' + i + ']';
    if (c instanceof St.Widget && leaf(c)) fn(c, p);
    leaves(c, p, fn);
  });
  const walk = (a, path, d) => {
    if (!a.visible || d > 60) return;
    if (a instanceof St.Widget && a.is_mapped()) {
      a.ensure_style();
      const n = a.get_theme_node();
      out[path + '|'] = [col(n.get_background_color()), leaf(a) ? col(n.get_foreground_color()) : null,
                         col(n.get_border_color(St.Side.TOP)), shadow(n)];
      if (a.reactive || a.can_focus || a.track_hover) {
        for (const st of ['hover', 'focus', 'active', 'checked', 'selected', 'insensitive']) {
          if (a.has_style_pseudo_class(st)) continue;
          a.add_style_pseudo_class(st);
          a.ensure_style();
          const m = a.get_theme_node();
          out[path + '|' + st] = [col(m.get_background_color()), leaf(a) ? col(m.get_foreground_color()) : null,
                                  col(m.get_border_color(St.Side.TOP)), shadow(m)];
          // what the widget's own text inherits in that state
          leaves(a, path, (c, p) => { c.ensure_style(); out[p + '|' + st + ' (on ' + nm(a) + ')'] =
            [null, col(c.get_theme_node().get_foreground_color()), null, null]; });
          a.remove_style_pseudo_class(st);
          a.ensure_style();
          leaves(a, path, c => c.ensure_style());
        }
      }
    }
    a.get_children().forEach((c, i) => walk(c, path + ' > ' + nm(c) + '[' + i + ']', d + 1));
  };
  walk(ROOT, nm(ROOT), 0); return JSON.stringify(out); })()"""

# Each surface: how to open it, the actor to walk, how to close it. A
# surface that cannot be read fails the scan (its colors went unchecked),
# unless LEAKS_UNREADABLE names it with the reason.
SURFACES = [
    ("desktop-menu", "Main.layoutManager._bgManagers[0].backgroundActor._backgroundMenu.open(false)",
     "Main.layoutManager._bgManagers[0].backgroundActor._backgroundMenu.actor",
     "Main.layoutManager._bgManagers[0].backgroundActor._backgroundMenu.close(false)"),
    ("date-menu", "Main.panel.statusArea.dateMenu.menu.open(false)",
     "Main.panel.statusArea.dateMenu.menu.actor", "Main.panel.statusArea.dateMenu.menu.close(false)"),
    ("quick-settings", "Main.panel.statusArea.quickSettings.menu.open(false)",
     "Main.panel.statusArea.quickSettings.menu.actor", "Main.panel.statusArea.quickSettings.menu.close(false)"),
    ("quick-settings-submenu",
     "Main.panel.statusArea.quickSettings.menu.open(false); "
     "Main.panel.statusArea.quickSettings.menu._grid.get_children().find(c => c.menu && c.menuEnabled !== false)?.menu.open(false)",
     "Main.panel.statusArea.quickSettings.menu.actor", "Main.panel.statusArea.quickSettings.menu.close(false)"),
    ("app-grid", "Main.overview.showApps()", "Main.layoutManager.overviewGroup", "Main.overview.hide()"),
    ("app-icon-menu",
     "Main.overview.showApps(); const ad = Main.overview._overview.controls._appDisplay; "
     "(ad._orderedItems ?? []).find(i => i.popupMenu)?.popupMenu()",
     "Main.layoutManager.uiGroup", "Main.overview.hide()"),
    ("run-dialog", "Main.openRunDialog()", "Main.layoutManager.modalDialogGroup",
     "Main.layoutManager.modalDialogGroup.get_children().forEach(c => c.close?.() ?? c._dialog?.close?.())"),
    ("osd", "Main.osdWindowManager.showAll(new imports.gi.Gio.ThemedIcon({name: 'audio-volume-medium-symbolic'}), 'Volume', 0.5, 1)",
     "Main.layoutManager.uiGroup", "Main.osdWindowManager.hideAll()"),
    ("banner", "Main.notify('Pulsar leaks', 'a banner, to read its colors')", "Main.messageTray",
     "Main.messageTray.getSources().forEach(s => s.destroy())"),
    ("screenshot-ui", "Main.screenshotUI.open()", "Main.screenshotUI", "Main.screenshotUI.close(true)"),
    # needs the a11y screen-keyboard key on (leaks() sets it)
    ("keyboard", "Main.keyboard.open(Main.layoutManager.primaryIndex)", "Main.layoutManager.keyboardBox",
     "Main.keyboard.close(true)"),
    # a key's long-press popup (its extended keys). GNOME 50 keeps it as the
    # key's own BoxPointer (_boxPointer); GNOME 51 made it a popup menu
    # (_menu, a NoGrabPopup) whose actor is that BoxPointer.
    ("keyboard-subkeys",
     "Main.keyboard.open(Main.layoutManager.primaryIndex); imports.gi.GLib.timeout_add(0, 800, () => { "
     "const find = a => a._extendedKeys?.length ? a : a.get_children().map(find).find(Boolean); "
     "const k = find(Main.layoutManager.keyboardBox); if (k) { k._ensureExtendedKeysPopup(); k._showSubkeys(); "
     "globalThis.__sk = k; } return false; })",
     "(globalThis.__sk._menu?.actor ?? globalThis.__sk._boxPointer)",
     "globalThis.__sk?._hideSubkeys?.(); Main.keyboard.close(true)", 2.5),
    ("end-session",
     "const d = Main.layoutManager.modalDialogGroup.get_children().find(c => c.constructor.name === 'EndSessionDialog'); "
     "globalThis.__es = d; d.OpenAsync([2, 0, 60, []], {return_error_literal() {}, return_value() {}})",
     "Main.layoutManager.modalDialogGroup", "globalThis.__es?.close()", 2),
    ("polkit",
     "const c = Main.componentManager._allComponents.polkitAgent; "
     "c._onInitiate(null, 'org.pulsar.leaks', 'Authentication is required to read colors', '', 'leaks', "
     "[imports.gi.GLib.get_user_name()]); c._currentDialog._ensureOpen()",
     "Main.layoutManager.modalDialogGroup",
     "Main.componentManager._allComponents.polkitAgent._currentDialog?.close()", 2),
    ("keyring",
     "const k = Main.componentManager._allComponents.keyring; k._enabled = true; k.emit('new-prompt'); "
     "k._currentPrompt.message = 'Unlock the keyring'; k._currentPrompt.emit('show-password')",
     "Main.layoutManager.modalDialogGroup",
     "Main.layoutManager.modalDialogGroup.get_children().forEach(c => c.constructor.name === 'KeyringDialog' && c.close())"),
    ("run-dialog-error",
     "Main.openRunDialog(); Main.layoutManager.modalDialogGroup.get_children()"
     ".find(c => c.constructor.name === 'RunDialog')._showError('Command not found')",
     "Main.layoutManager.modalDialogGroup",
     "Main.layoutManager.modalDialogGroup.get_children().forEach(c => c.constructor.name === 'RunDialog' && c.close())"),
    ("app-folder",
     "Main.overview.showApps(); const ad = Main.overview._overview.controls._appDisplay; "
     "const f = (ad._orderedItems ?? []).find(i => i._folder); f._ensureFolderDialog(); f._dialog.popup()",
     "Main.layoutManager.overviewGroup", "Main.overview.hide()", 2),
    # the same folder again: glass.js wraps a folder's child once and must
    # find it again, not the glass it put beside it (which it once wrapped in
    # more glass on every open, until the lock screen's teardown hit one)
    ("app-folder-again",
     "Main.overview.showApps(); const ad = Main.overview._overview.controls._appDisplay; "
     "const f = (ad._orderedItems ?? []).find(i => i._folder); f._ensureFolderDialog(); f._dialog.popup()",
     "Main.layoutManager.overviewGroup", "Main.overview.hide()", 2),
    ("search-apps", "Main.overview.show(); Main.overview.searchEntry.set_text('settings')",
     "Main.layoutManager.overviewGroup", "Main.overview.searchEntry.set_text(''); Main.overview.hide()", 3),
    ("search-system",
     "import('resource:///org/gnome/shell/misc/systemActions.js').then(m => { "
     "for (const a of m.getDefault()._actions.values()) a.available = true; "
     "Main.overview.show(); Main.overview.searchEntry.set_text('power'); })",
     "Main.layoutManager.overviewGroup", "Main.overview.searchEntry.set_text(''); Main.overview.hide()", 3),
    # the window picker with every preview's caption and close button up,
    # the workspace thumbnails, and the dash with a label
    ("window-picker",
     "Main.overview.show(); imports.gi.GLib.timeout_add(0, 700, () => { const walk = a => { "
     "if (a.showOverlay && a.constructor.name === 'WindowPreview') a.showOverlay(false); "
     "a.get_children().forEach(walk); }; walk(Main.layoutManager.overviewGroup); "
     "Main.overview.dash._box.get_children().find(c => c.showLabel)?.showLabel(); return false; })",
     "Main.layoutManager.uiGroup", "Main.overview.hide()", 2.5),
    ("calendar-notification", "Main.notify('Pulsar leaks', 'a notification in the list'); "
     "Main.panel.statusArea.dateMenu.menu.open(false)",
     "Main.panel.statusArea.dateMenu.menu.actor",
     "Main.panel.statusArea.dateMenu.menu.close(false); Main.messageTray.getSources().forEach(s => s.destroy())", 2),
    ("panel-indicators",
     "for (const k of ['screenRecording', 'screenSharing', 'dwellClick', 'a11y', 'keyboard']) "
     "Main.panel.statusArea[k]?.show?.(); "
     "Main.panel.statusArea.quickSettings._indicators?.get_children().forEach(c => c.show())",
     "Main.panel", ""),
    ("input-source-menu", "Main.panel.statusArea.keyboard?.menu.open(false)",
     "Main.panel.statusArea.keyboard.menu.actor", "Main.panel.statusArea.keyboard?.menu.close(false)"),
    ("alt-tab",
     "import('resource:///org/gnome/shell/ui/altTab.js').then(m => { const p = new m.AppSwitcherPopup(); "
     "p._resetNoModsTimeout = () => {}; p.show(false, 'switch-applications', 0); p._showImmediately(); "
     "globalThis.__sw = p; })",
     "globalThis.__sw", "globalThis.__sw?.destroy()"),
    ("workspace-switcher",
     "import('resource:///org/gnome/shell/ui/workspaceSwitcherPopup.js').then(m => { "
     "const p = new m.WorkspaceSwitcherPopup(); p.display(1); "
     "if (p._timeoutId) { imports.gi.GLib.source_remove(p._timeoutId); p._timeoutId = 0; } globalThis.__ws = p; })",
     "globalThis.__ws", "globalThis.__ws?.destroy()"),
    ("window-menu",
     "import('resource:///org/gnome/shell/ui/windowMenu.js').then(m => { "
     "const w = global.get_window_actors().map(a => a.meta_window).find(w => w.get_window_type() === 0); "
     "const src = new imports.gi.St.Widget({width: 1, height: 1}); Main.layoutManager.uiGroup.add_child(src); "
     "src.set_position(400, 300); const menu = new m.WindowMenu(w, src); "
     "Main.layoutManager.uiGroup.add_child(menu.actor); menu.open(false); globalThis.__wm = menu; })",
     "globalThis.__wm.actor", "globalThis.__wm?.close(false); globalThis.__wm?.destroy()"),
    # GNOME 50 adds the popup to the UI group as top chrome; GNOME 51 puts it
    # in the compositor's input panel group (a child of the UI group, beside
    # the keyboard box), so it is looked for in both
    ("ibus-candidates",
     "const p = [global.compositor?.get_input_panel_group?.(), Main.layoutManager.uiGroup]"
     ".filter(Boolean).flatMap(g => g.get_children()).find(c => c.constructor.name === 'IbusCandidatePopup'); "
     "globalThis.__cp = p; p._dummyCursor.set_position(500, 400); p._dummyCursor.set_size(1, 20); "
     "p._preeditText.text = 'pinyin'; p._preeditText.show(); p._auxText.text = 'aux'; p._auxText.show(); "
     "p._candidateArea.setCandidates(['1', '2', '3'], ['alpha', 'beta', 'gamma'], 1, true); "
     "p._candidateArea.show(); p._updateVisibility()",
     "globalThis.__cp", "globalThis.__cp?.close(0)"),
    ("osd-overdrive",
     "Main.osdWindowManager.showAll(new imports.gi.Gio.ThemedIcon({name: 'audio-volume-overamplified-symbolic'}), "
     "'Volume', 1.3, 1.5)", "Main.layoutManager.uiGroup", "Main.osdWindowManager.hideAll()"),
    ("resize-popup",
     "Main.wm._showResizePopup(global.display, true, new imports.gi.Mtk.Rectangle({x: 200, y: 200, width: 600, "
     "height: 400}), 80, 24)", "Main.wm._resizePopup", "Main.wm._showResizePopup(global.display, false)"),
] + [
    # every quick settings submenu (network, bluetooth, power, audio output...)
    (f"quick-settings-menu-{i}",
     "const qs = Main.panel.statusArea.quickSettings.menu; qs.open(false); "
     f"qs._grid.get_children().filter(c => c.menu && c.menuEnabled !== false)[{i}]?.menu.open(false)",
     "Main.panel.statusArea.quickSettings.menu.actor", "Main.panel.statusArea.quickSettings.menu.close(false)")
    for i in range(8)
] + [
    # a banner of each urgency that shows one (a low one never does; a
    # critical one is lit in the theme's red)
    (f"banner-{u.lower()}",
     "import('resource:///org/gnome/shell/ui/messageTray.js').then(m => { "
     "const src = new m.Source({title: 'Pulsar leaks'}); Main.messageTray.add(src); "
     f"src.addNotification(new m.Notification({{source: src, title: '{u}', body: 'a banner', "
     f"urgency: m.Urgency.{u}}})); }})",
     "Main.messageTray", "Main.messageTray.getSources().forEach(s => s.destroy())", 2)
    for u in ("NORMAL", "HIGH", "CRITICAL")
]


# Surfaces a scan may fail to read, each with why: nothing else may.
LEAKS_UNREADABLE = [
]


def scan(tag):
    """Every surface's widget states under the current theme, and the
    surfaces that could not be read: (states, notes, unread)."""
    got, notes, unread = {}, [], []
    for name, opener, root, closer, *wait in SURFACES:
        eval_js(f"try {{ {opener}; }} catch (e) {{}} 1")
        time.sleep(wait[0] if wait else 1.2)
        ok, raw = eval_js(WALK.replace("ROOT", root))
        eval_js(f"try {{ {closer}; }} catch (e) {{}} 1")
        time.sleep(0.6)
        try:
            data = json.loads(raw.encode().decode("unicode_escape").replace('\\"', '"').strip('"')) if ok else None
        except Exception:
            data = None
        if not data:
            allowed = [why for pat, why in LEAKS_UNREADABLE if re.fullmatch(pat, name)]
            line = f"{tag}: {name} could not be read ({raw[:120]})"
            (notes if allowed else unread).append(line + (f" -- allowed: {allowed[0]}" if allowed else ""))
            continue
        for k, v in data.items():
            got[f"{name}: {k}"] = v
    return got, notes, unread


# Every quick toggle, forced checked: what its ground resolves to. A leak fix
# must never cost an accent-filled state (1a704c7 briefly made every checked
# toggle an 18% grey wash: a generated `.button:checked` came after
# `.quick-toggle:checked` at the same specificity).
CHECKED = r"""(() => { const out = []; const walk = a => {
  if (a.has_style_class_name?.('quick-toggle') && a.is_mapped()) {
    const had = a.has_style_pseudo_class('checked');
    if (!had) a.add_style_pseudo_class('checked');
    a.ensure_style();
    const c = a.get_theme_node().get_background_color();
    out.push('#' + [c.red, c.green, c.blue].map(v => v.toString(16).padStart(2, '0')).join(''));
    if (!had) { a.remove_style_pseudo_class('checked'); a.ensure_style(); }
  }
  a.get_children().forEach(walk); };
  walk(Main.panel.statusArea.quickSettings.menu.actor); return JSON.stringify(out); })()"""


def checked_toggles(slug, mode):
    """Quick toggles that do not resolve to the theme's accent when checked."""
    eval_js("Main.panel.statusArea.quickSettings.menu.open(false)")
    time.sleep(1.2)
    ok, raw = eval_js(CHECKED)
    eval_js("Main.panel.statusArea.quickSettings.menu.close(false)")
    got = json.loads(raw.encode().decode("unicode_escape").replace('\\"', '"').strip('"')) if ok else []
    want = palette(slug, mode)["accent"].lower()
    if not got:
        return [f"{slug}/{mode}: no quick toggles found to check"]
    return [f"{slug}/{mode}: checked quick toggle is {g}, want the accent {want}"
            for g in got if not close(g, want, 3)]


def neutral(prop, color):
    """Not the theme's to set: no color at all, a translucent white or black
    wash (reads as a neutral tint on any theme, as the sheet's own washes do;
    stock-states draws the same line), any black or white shadow, and an
    opaque white or black ground (a knob, a scrim). Opaque white text or
    edges are NOT neutral: that is stock's text on its own dark grounds."""
    if color is None:
        return True
    r, g, b, a = (int(x) for x in color.split(","))
    bw = (r, g, b) in ((0, 0, 0), (255, 255, 255))
    return bw and (a < 255 or prop in ("shadow", "background"))


# Stock left as stock on purpose, by the widget path it shows up under.
LEAKS_ALLOW = [
    (r"screenshot-ui-area-indicator", "the screenshot selection's white frame and black shade, over any capture"),
    (r"screen-recording-indicator|screen-sharing-indicator",
     "the recording and screen-sharing pills: GNOME's own alarm red and orange"),
]


def rgba(color):
    return tuple(int(x) for x in color.split(","))


def over(top, ground):
    """`top` (r, g, b, a) laid over an opaque (r, g, b) ground."""
    a = top[3] / 255
    return tuple(round(t * a + g * (1 - a)) for t, g in zip(top[:3], ground))


def contrast(a, b):
    def lum(c):
        c = [v / 255 for v in c]
        c = [v / 12.92 if v <= 0.04045 else ((v + 0.055) / 1.055) ** 2.4 for v in c]
        return 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
    hi, lo = sorted((lum(a), lum(b)), reverse=True)
    return (hi + 0.05) / (lo + 0.05)


def low_contrast(run, minimum=4.5):
    """Text at rest against the ground it sits on, from a scan: each label,
    icon or entry's text color over its own background and every ancestor's,
    down to the first opaque one. Text whose grounds are all translucent sits
    on glass or the wallpaper and cannot be judged here: counted, not
    checked. Returns (failures, judged, unjudged)."""
    bad, judged, unjudged = [], 0, 0
    for k, v in run.items():
        if not k.endswith("|") or v[1] is None:
            continue
        surface, path = k[:-1].split(": ", 1)
        parts = path.split(" > ")
        layers = []
        for i in range(len(parts), 0, -1):
            bg = (run.get(f"{surface}: {' > '.join(parts[:i])}|") or [None])[0]
            if bg:
                layers.append(rgba(bg))
                if layers[-1][3] == 255:
                    break
        if not layers or layers[-1][3] != 255:
            unjudged += 1
            continue
        ground = layers[-1][:3]
        for c in reversed(layers[:-1]):
            ground = over(c, ground)
        text = over(rgba(v[1]), ground)
        r = contrast(text, ground)
        judged += 1
        if r < minimum:
            bad.append({"surface": surface, "path": path, "text": "#%02x%02x%02x" % text,
                        "ground": "#%02x%02x%02x" % ground, "ratio": round(r, 2)})
    return bad, judged, unjudged


def leaks(args=()):
    """Colors that stay the same under two unrelated themes did not come from
    the theme: stock showing through. Walk each surface in every state and
    report what does not move, two ways:

      Gruvbox light vs Nord dark: stock's own fixed colors.
      Alucard (a light-only theme) with the system scheme dark vs Nord dark:
        the same stock sheet under both, so a color stock takes from its
        scheme (and which the first pair sees move with the sheet) stays put
        here, and would be stock's dark value on a light theme.

    `leaks --contrast` also judges text at rest against its ground, WCAG AA
    (4.5:1), in each of the three looks (low_contrast), and fails on it. Off
    by default: the templates' known contrast bugs are their own work, and
    the gate stays about leaks until they are fixed."""
    want_contrast = "--contrast" in args
    for k in ("glass", "window-glass", "lighting"):
        dconf(f"/org/gnome/shell/extensions/pulsar-theme/{k}", "true")
    dconf("/org/gnome/desktop/interface/enable-animations", "false")
    dconf("/org/gnome/desktop/a11y/applications/screen-keyboard-enabled", "true")
    # two input sources, so the keyboard indicator and its menu exist
    dconf("/org/gnome/desktop/input-sources/sources", "[('xkb', 'us'), ('xkb', 'de')]")
    start_shell()
    # windows for Alt+Tab, the window picker and the window menu
    launch_apps()
    time.sleep(3)
    runs, notes, accent, unread = {}, [], [], []
    for slug, mode, scheme in (("gruvbox", "light", "default"), ("nord", "dark", "prefer-dark"),
                               ("alucard", "light", "prefer-dark")):
        pt("set", slug, "--no-restart")
        dconf("/org/gnome/desktop/interface/color-scheme", f"'{scheme}'")
        time.sleep(2)
        got, n, u = scan(f"{slug}-{scheme}")
        runs[slug] = got
        notes += n
        unread += u
        accent += checked_toggles(slug, mode)
    found = []
    for pair, (x, y) in (("fixed", ("gruvbox", "nord")), ("scheme", ("alucard", "nord"))):
        a, b = runs[x], runs[y]
        for k in sorted(set(a) & set(b)):
            for i, prop in enumerate(("background", "color", "border", "shadow")):
                va, vb = (a[k] + [None])[i], (b[k] + [None])[i]
                if va == vb and not neutral(prop, va):
                    surface, rest = k.split(": ", 1)
                    path, state = rest.rsplit("|", 1)
                    if any(re.search(pat, path) for pat, _ in LEAKS_ALLOW):
                        continue
                    found.append({"pair": pair, "surface": surface, "path": path, "state": state or "rest",
                                  "property": prop, "color": va})
    compared = len(set(runs["gruvbox"]) & set(runs["nord"])) + len(set(runs["alucard"]) & set(runs["nord"]))
    stop_shell()
    logged = shell_log_problems("leaks")
    low = {}
    if want_contrast:
        for slug, got in runs.items():
            bad, judged, unjudged = low_contrast(got)
            low[slug] = {"below": bad, "judged": judged, "unjudged": unjudged}
            print(f"contrast {slug}: {len(bad)} of {judged} texts below 4.5:1 ({unjudged} on glass, not judged)",
                  flush=True)
            for x in bad[:15]:
                print(f"   {x['ratio']:5}  {x['text']} on {x['ground']}  {x['surface']}: {x['path'][-110:]}")
    ok = not (found or accent or unread or logged or any(v["below"] for v in low.values()))
    report = {"ok": ok, "compared": compared, "leaks": found, "accent": accent, "unreadable": unread,
              "shell_log": logged, "notes": notes, "contrast": low}
    SHOTS.mkdir(exist_ok=True)
    (SHOTS / "leaks-report.json").write_text(json.dumps(report, indent=1))
    print(f"compared {compared} widget states; {len(found)} colors did not move", flush=True)
    for n in notes:
        print("  note:", n)
    print(f"surfaces that could not be read: {len(unread)}", flush=True)
    for x in unread:
        print("  ", x)
    print(f"checked quick toggles off the accent: {len(accent)}", flush=True)
    for x in accent:
        print("  ", x)
    print(f"pulsar-theme warnings and JS errors in the Shell log: {len(logged)}", flush=True)
    for x in logged[:10]:
        print("  ", x)
    print(f"LEAKS {'PASS' if ok else 'FAIL'}", flush=True)
    return 0 if ok else 1


def switchers():
    """Glass on the switchers' second surfaces, which come and go while
    the popup stays: Alt+Tab's window thumbnails (an app with two windows)
    and the "not responding" dialog, a Dialog of its own that is not a
    ModalDialog. Each is probed like glass's surfaces and screenshotted;
    the thumbnails' glass must also go when the list does. Writes
    switchers-report.json; exit 1 on any failure."""
    for k in ("glass", "lighting", "power-on"):
        dconf(f"/org/gnome/shell/extensions/pulsar-theme/{k}", "true")
    start_shell()
    pt("set", "pulsar", "--no-restart")
    kill_apps()
    report = {"gnome_shell": sh("gnome-shell", "--version").stdout.strip(), "checks": [], "probed": {}}
    add = lambda name, ok, detail="": report["checks"].append({"check": name, "ok": bool(ok), "detail": detail})
    for _ in range(2):
        procs.append(subprocess.Popen(["ptyxis", "--new-window"], env=ENV, stdout=LOG, stderr=LOG))
        time.sleep(2)
    two = wait_for("global.get_window_actors().filter(a => a.meta_window.get_wm_class() === 'org.gnome.Ptyxis').length",
                   want="2", secs=30)
    add("two windows of one app (Ptyxis)", two)
    eval_js("Promise.all([import('resource:///org/gnome/shell/ui/altTab.js'), "
            "import('resource:///org/gnome/shell/ui/closeDialog.js')])"
            ".then(([a, c]) => { globalThis._gateAltTab = a; globalThis._gateClose = c; }); 1")
    add("the Shell's switcher modules loaded", wait_for("!!globalThis._gateAltTab && !!globalThis._gateClose"))

    def check(label, what, before, settle=6.0):
        eval_js(f"try {{ {before}; }} catch (e) {{ log('gate: ' + e); }} 1")
        recs, faults = probe_glass(what, settle)
        report["probed"][label] = recs
        for name, fl in faults.items():
            add(f"{label}: {name}", not fl, "; ".join(fl))

    # Alt+Tab, Ptyxis selected with its first window: the thumbnails open
    check("Alt+Tab", "{ const p = globalThis._gateSwitch; out.push(surf('apps list', p)); "
          "out.push(surf('window thumbnails', p, p._thumbnails, p._thumbnails)); }",
          # (no key is held here, and a popup shown without one finishes
          # itself after a moment: as if Alt were still down)
          "const p = globalThis._gateSwitch = new globalThis._gateAltTab.AppSwitcherPopup(); "
          "p._resetNoModsTimeout = () => {}; "
          "p.show(false, 'switch-applications', 0); "
          "p._select(p._items.findIndex(i => i.app?.get_id() === 'org.gnome.Ptyxis.desktop'), 0)")
    screenshot("switchers-alt-tab")
    # back to the app alone: the list fades and is destroyed, its glass with it
    had = eval_js("(() => { const g = Main.extensionManager.lookup('" + EXT + "')?.stateObj?._glass; "
                  "return g._surfaces.has(globalThis._gateSwitch._thumbnails); })()")[1] == "true"
    eval_js("globalThis._gateThumbs = globalThis._gateSwitch._thumbnails; "
            "globalThis._gateSwitch._select(globalThis._gateSwitch._selectedIndex, null, true); 1")
    gone = wait_for("(() => { const g = Main.extensionManager.lookup('" + EXT + "')?.stateObj?._glass; "
                    "return !!globalThis._gateThumbs && !g._surfaces.has(globalThis._gateThumbs); })()", secs=5)
    add("Alt+Tab: the thumbnails' glass goes when the list does", had and gone,
        "" if had else "there was no glass to go")
    eval_js("globalThis._gateSwitch.destroy(); 1")

    # "not responding" over the first Ptyxis window
    check("not responding", "{ const d = globalThis._gateCloseDialog._dialog; "
          "out.push(surf('dialog', d, null, d?._dialog)); }",
          "const w = global.get_window_actors().filter(a => a.meta_window.get_wm_class() === 'org.gnome.Ptyxis').at(-1).meta_window; "
          "(globalThis._gateCloseDialog = new globalThis._gateClose.CloseDialog(w)).show()")
    screenshot("switchers-not-responding")
    eval_js("globalThis._gateCloseDialog.hide(); 1")

    kill_apps()
    stop_shell()
    bad = shell_log_problems("switchers")
    add("Shell log has no pulsar-theme warnings and no JS errors", not bad,
        f"{len(bad)} lines, first: " + " | ".join(bad[:5]) if bad else "")
    report["ok"] = all(c["ok"] for c in report["checks"])
    SHOTS.mkdir(exist_ok=True)
    (SHOTS / "switchers-report.json").write_text(json.dumps(report, indent=1))
    print("\n".join(f"{'PASS' if c['ok'] else 'FAIL'}  {c['check']}" + (f"  -- {c['detail']}" if c["detail"] else "")
                    for c in report["checks"]))
    print(f"SWITCHERS {'PASS' if report['ok'] else 'FAIL'} on {report['gnome_shell']}")
    return 0 if report["ok"] else 1


def glass_picks():
    """Glass never comes first under the pointer. Not being reactive keeps
    clicks off it, but the Shell also asks for the topmost actor at any
    reactivity (Clutter.PickMode.ALL) and walks up from it: a drag's drop
    target (the dash, which takes an icon to reorder the favorites or a new
    one from the app grid), Alt+Tab's hovered item, the panel button under
    the pointer while a panel menu is open. With glass, light, power-on and
    the focus brackets in place, each of those points must still reach its
    own actor. Writes glass-picks-report.json; exit 1 on failure."""
    for k in ("glass", "lighting", "power-on", "focus-brackets"):
        dconf(f"/org/gnome/shell/extensions/pulsar-theme/{k}", "true")
    dconf("/org/gnome/shell/favorite-apps",
          "['org.gnome.Ptyxis.desktop', 'org.gnome.TextEditor.desktop', 'org.gnome.Nautilus.desktop']")
    start_shell()
    pt("set", "pulsar", "--no-restart")
    kill_apps()
    report = {"gnome_shell": sh("gnome-shell", "--version").stdout.strip(), "checks": []}
    add = lambda name, ok, detail="": report["checks"].append({"check": name, "ok": bool(ok), "detail": detail})
    # a banner up (Pulsar's theme notice, here) puts the whole-screen message
    # tray over everything, glass or none, as it does in stock GNOME
    add("no notification banner is up", wait_for("!Main.messageTray.visible", secs=30))
    # what the Shell's drag does: the topmost actor at the point, any
    # reactivity; null when nothing is there
    eval_js("globalThis._gatePick = (x, y) => global.stage.get_actor_at_pos(imports.gi.Clutter.PickMode.ALL, x, y); "
            "globalThis._gateMid = a => { const [x, y] = a.get_transformed_position(); "
            "const [w, h] = a.get_transformed_size(); return [x + w / 2, y + h / 2]; }; "
            "globalThis._gateGlassOver = a => { const p = a.get_parent(); const k = p?.get_children() ?? []; "
            "return k.slice(k.indexOf(a) + 1).some(c => c.constructor.name === 'PulsarGlassMirror'); }; 1")

    # the dash, in the overview
    eval_js("Main.overview.show(); 1")
    add("the overview came up", wait_for("Main.overview.visible && !Main.overview.animationInProgress", secs=10))
    time.sleep(2.5)
    add("the dash has its glass over it", wait_for("_gateGlassOver(Main.overview.dash)", secs=10))
    hits, why = eval_json(
        "(() => { const dash = Main.overview.dash; "
        "const icons = dash._box.get_children().filter(a => a.child?._delegate?.app); "
        "return JSON.stringify(icons.map(a => { let t = _gatePick(..._gateMid(a)); const picked = t; "
        "while (t && !t._delegate?.handleDragOver) t = t.get_parent(); "
        "return [a.child._delegate.app.get_id(), !!t && dash.contains(t), picked?.constructor.name ?? null]; })); })()")
    add("the dash shows the three favorites", hits and len(hits) == 3, f"{hits or why}")
    for app, ok, picked in hits or []:
        add(f"a drag over {app} in the dash reaches the dash", ok, f"topmost actor there: {picked}")

    # the focus brackets, drawn over everything while they show: placed over
    # the first dash icon, then picked once laid out, at that icon's middle
    brackets = "Main.extensionManager.lookup('" + EXT + "')?.stateObj?._glass?._brackets?._area"
    placed, why = eval_json(
        f"(() => {{ const b = {brackets}; if (!b) return JSON.stringify(null); "
        "const icon = Main.overview.dash._box.get_children()[0]; "
        "const [x, y] = icon.get_transformed_position(); const [w, h] = icon.get_transformed_size(); "
        "Main.layoutManager.uiGroup.set_child_above_sibling(b, null); "
        "b.remove_all_transitions(); b.set({x, y, width: w, height: h, opacity: 255}); b.show(); "
        "return JSON.stringify(b.constructor.name); })()")
    add("the focus brackets are there to place", placed, placed or why or "no brackets")
    laid = wait_for(f"(() => {{ const b = {brackets}; const icon = Main.overview.dash._box.get_children()[0]; "
                    "const [bx, by] = b.get_transformed_position(); const [ix, iy] = icon.get_transformed_position(); "
                    "return b.is_mapped() && b.has_allocation() && Math.abs(bx - ix) < 1 && Math.abs(by - iy) < 1; })()",
                    secs=5)
    add("the focus brackets lie over the dash icon", laid)
    got, why = eval_json(
        f"(() => {{ const b = {brackets}; const icon = Main.overview.dash._box.get_children()[0]; "
        "const t = _gatePick(..._gateMid(icon)); const r = [icon.contains(t), t?.constructor.name ?? null]; "
        "b.hide(); return JSON.stringify(r); })()")
    add("the focus brackets over a dash icon leave the icon under the pointer", got and got[0],
        f"topmost actor there: {got[1]}" if got else (why or "no brackets"))

    # focus that comes back while the brackets fade out keeps them: the
    # fade's end used to hide them anyway, over the control still focused
    fb = "Main.extensionManager.lookup('" + EXT + "')?.stateObj?._glass?._brackets"
    # with animations on: off, the fade ends at once and there is no race
    was = sh("dconf", "read", "/org/gnome/desktop/interface/enable-animations", check=False).stdout.strip()
    dconf("/org/gnome/desktop/interface/enable-animations", "true")
    # the Shell also inhibits them when it draws in software, as here: lifted
    # for this check, by as many as it took, and put back after
    lifted = eval_js("(() => { const s = imports.gi.St.Settings.get(); let n = 0; "
                     "while (!s.enable_animations && n < 4) { s.uninhibit_animations(); n++; } "
                     "globalThis._gateLifted = n; return s.enable_animations; })()")
    animated = wait_for("imports.gi.St.Settings.get().enable_animations", secs=5)
    eval_js(f"(() => {{ const fb = {fb}; if (!fb) return 0; fb._wanted = () => true; "
            "global.stage.set_key_focus(Main.overview.dash._box.get_children()[0]); fb._update(); return 1; })()")
    time.sleep(0.6)
    eval_js(f"(() => {{ const fb = {fb}; if (!fb) return 0; fb._hide(); fb._update(); return 1; }})()")
    time.sleep(0.6)
    got, why = eval_json(
        f"(() => {{ const fb = {fb}; if (!fb) return JSON.stringify(null); "
        "const r = [fb._area.visible, fb._area.opacity]; delete fb._wanted; "
        "global.stage.set_key_focus(null); fb._area.remove_all_transitions(); fb._area.hide(); "
        "return JSON.stringify(r); })()")
    eval_js("(() => { const s = imports.gi.St.Settings.get(); "
            "for (let i = 0; i < (globalThis._gateLifted ?? 0); i++) s.inhibit_animations(); return 1; })()")
    if was:
        dconf("/org/gnome/desktop/interface/enable-animations", was)
    else:
        sh("dconf", "reset", "/org/gnome/desktop/interface/enable-animations", check=False)
    add("focus back inside the brackets' fade-out keeps them shown", animated and got == [True, 255],
        f"animations on: {animated}; visible, opacity: {got}" if got else (why or "no brackets"))
    eval_js("Main.overview.hide(); 1")
    wait_for("!Main.overview.visible", secs=10)
    time.sleep(1)

    # the panel's buttons, under the lit hairline over its last rows
    got, why = eval_json(
        "(() => { const m = Main.panel.statusArea.dateMenu; const [x, y] = m.get_transformed_position(); "
        "const [w, h] = m.get_transformed_size(); const t = _gatePick(x + w / 2, y + h - 1); "
        "return JSON.stringify([m.contains(t), t?.constructor.name ?? null]); })()")
    add("the clock's last row is the clock, under the panel's hairline", got and got[0],
        f"topmost actor there: {got[1] if got else why}")

    # Alt+Tab's items, which follow the pointer only when it is over them
    procs.append(subprocess.Popen(["ptyxis", "--new-window"], env=ENV, stdout=LOG, stderr=LOG))
    add("a Ptyxis window came up", wait_for(
        "global.get_window_actors().some(a => a.meta_window.get_wm_class() === 'org.gnome.Ptyxis')", secs=30))
    eval_js("import('resource:///org/gnome/shell/ui/altTab.js').then(a => { "
            "const p = globalThis._gateSwitch = new a.AppSwitcherPopup(); p._resetNoModsTimeout = () => {}; "
            "p.show(false, 'switch-applications', 0); }); 1")
    add("Alt+Tab came up", wait_for("!!globalThis._gateSwitch?._switcherList?.get_stage()", secs=10))
    time.sleep(2)
    list_ = "globalThis._gateSwitch._switcherList"
    add("Alt+Tab's list has its glass", wait_for(
        "Main.extensionManager.lookup('" + EXT + "').stateObj._glass._surfaces.has(globalThis._gateSwitch)", secs=5))
    got, why = eval_json(f"(() => JSON.stringify({list_}._items.map(i => {{ const t = _gatePick(..._gateMid(i)); "
                         "return [i.contains(t), t?.constructor.name ?? null]; })))()")
    add("Alt+Tab shows an item", got and len(got) >= 1, f"{got or why}")
    for n, (ok, picked) in enumerate(got or []):
        add(f"Alt+Tab item {n} is under the pointer over it", ok, f"topmost actor there: {picked}")
    eval_js("globalThis._gateSwitch.destroy(); 1")

    kill_apps()
    stop_shell()
    bad = shell_log_problems("glass-picks")
    add("Shell log has no pulsar-theme warnings and no JS errors", not bad,
        f"{len(bad)} lines, first: " + " | ".join(bad[:5]) if bad else "")
    report["ok"] = all(c["ok"] for c in report["checks"])
    SHOTS.mkdir(exist_ok=True)
    (SHOTS / "glass-picks-report.json").write_text(json.dumps(report, indent=1))
    print("\n".join(f"{'PASS' if c['ok'] else 'FAIL'}  {c['check']}" + (f"  -- {c['detail']}" if c["detail"] else "")
                    for c in report["checks"]))
    print(f"GLASS-PICKS {'PASS' if report['ok'] else 'FAIL'} on {report['gnome_shell']}")
    return 0 if report["ok"] else 1


def overview_glass():
    """A window's glass in the overview frosts what is beneath its preview,
    not what was beneath the window on the desktop. The wallpaper is red at
    the sides and green in a middle band; the window sits on the red, its
    preview lands on the green. Read through the window's glass, the
    desktop must come out red (else the check can tell nothing) and the
    preview green. Writes overview-glass-report.json; exit 1 on failure."""
    import gi
    gi.require_version("GdkPixbuf", "2.0")
    from gi.repository import GdkPixbuf
    for k in ("glass", "window-glass"):
        dconf(f"/org/gnome/shell/extensions/pulsar-theme/{k}", "true")
    start_shell()
    pt("set", "pulsar", "--no-restart")
    w, h = (int(v) for v in os.environ.get("SIZE", "2560x1600").split("x"))
    wall = pathlib.Path(os.environ["HOME"]) / "split.png"
    pb = GdkPixbuf.Pixbuf.new(GdkPixbuf.Colorspace.RGB, False, 8, w, h)
    pb.fill(0xff0000ff)
    band = GdkPixbuf.Pixbuf.new(GdkPixbuf.Colorspace.RGB, False, 8, int(w * 0.4), h)
    band.fill(0x00ff00ff)
    band.copy_area(0, 0, int(w * 0.4), h, pb, int(w * 0.3), 0)
    pb.savev(str(wall), "png", [], [])
    for k in ("picture-uri", "picture-uri-dark"):
        dconf(f"/org/gnome/desktop/background/{k}", f"'file://{wall}'")
    kill_apps()
    procs.append(subprocess.Popen(["ptyxis", "--new-window"], env=ENV, stdout=LOG, stderr=LOG))
    report = {"gnome_shell": sh("gnome-shell", "--version").stdout.strip(), "checks": []}
    add = lambda name, ok, detail="": report["checks"].append({"check": name, "ok": bool(ok), "detail": detail})
    find = "global.get_window_actors().find(a => a.meta_window.get_wm_class() === 'org.gnome.Ptyxis')"
    add("a Ptyxis window came up", wait_for(f"!!{find}", secs=30))
    # on the red, well clear of the green band
    eval_js(f"{find}.meta_window.move_resize_frame(false, 40, 120, {int(w * 0.24)}, {int(h * 0.45)}); 1")
    time.sleep(2.5)

    def mean(png, rect, fx=(1 / 3, 2 / 3)):
        """Mean R and G over the middle third of rect, away from text and
        edges; fx, the part of its width (default the middle third)."""
        img = GdkPixbuf.Pixbuf.new_from_file(str(png))
        x, y, rw, rh = (int(v) for v in rect)
        px, n, stride = img.get_pixels(), img.get_n_channels(), img.get_rowstride()
        r = g = c = 0
        for yy in range(y + rh // 3, y + 2 * rh // 3, 6):
            for xx in range(x + int(rw * fx[0]), x + int(rw * fx[1]), 6):
                o = yy * stride + xx * n
                r += px[o]; g += px[o + 1]; c += 1
        return round(r / c, 1), round(g / c, 1)

    rect, _ = eval_json(f"(() => {{ const r = {find}.meta_window.get_frame_rect(); "
                        "return JSON.stringify([r.x, r.y, r.width, r.height]); })()")
    desk = mean(screenshot("overview-glass-desktop"), rect)
    add("on the desktop the window's glass shows the red behind it", desk[0] > desk[1] + 8, f"R,G = {desk}")
    eval_js("Main.overview.show(); 1")
    wait_for("Main.overview.visible && !Main.overview.animationInProgress", secs=10)
    time.sleep(2.5)
    def preview():
        """The big preview's place on the screen: the largest clone (the
        workspace thumbnail's is tiny)."""
        return eval_json(f"(() => {{ const src = {find}; let hit = null; "
                         "const walk = a => { if (a instanceof imports.gi.Clutter.Clone && a.source === src && "
                         "(!hit || a.get_transformed_size()[0] > hit.get_transformed_size()[0])) hit = a; "
                         "a.get_children().forEach(walk); }; walk(Main.layoutManager.overviewGroup); "
                         "if (!hit) return JSON.stringify(null); const [x, y] = hit.get_transformed_position(); "
                         "const [w, h] = hit.get_transformed_size(); return JSON.stringify([x, y, w, h]); })()")

    def overview(show):
        eval_js(f"Main.overview.{'show' if show else 'hide'}(); 1")
        wait_for("Main.overview.visible && !Main.overview.animationInProgress" if show else "!Main.overview.visible",
                 secs=10)
        time.sleep(2.5 if show else 1.5)

    prev, why = preview()
    add("the window has a preview in the overview", bool(prev), f"{prev or why}")
    if prev:
        ov = mean(screenshot("overview-glass-overview"), prev)
        centre = prev[0] + prev[2] / 2
        add("the preview sits over the green band", w * 0.3 < centre < w * 0.7, f"preview {prev}")
        add("in the overview the preview's glass shows what is beneath the preview, not the red it left",
            ov[1] > ov[0] + 8, f"R,G = {ov}")
    overview(False)
    # A window shrunk to under half its size: its preview's glass is blurred
    # afresh, not the big window's old blur squeezed into it (it was taken
    # for the workspace thumbnail, by its size against the big preview's).
    # Big, its preview runs out over the red sides; small, it sits wholly on
    # the green, so a squeezed old blur shows red at the preview's sides.
    eval_js(f"{find}.meta_window.move_resize_frame(false, 40, 80, {int(w * 0.8)}, {int(h * 0.8)}); 1")
    time.sleep(2)
    overview(True)
    big = preview()[0]
    overview(False)
    eval_js(f"{find}.meta_window.move_resize_frame(false, 40, 120, {int(w * 0.2)}, {int(h * 0.25)}); 1")
    time.sleep(2)
    overview(True)
    small, why = preview()
    if big and small:
        shot = screenshot("overview-glass-shrunk")
        sides = [mean(shot, small, fx) for fx in ((0.08, 0.2), (0.8, 0.92))]
        add("the preview is under half the size it had", small[2] < big[2] / 2, f"{big[2]:.0f} then {small[2]:.0f}")
        add("a shrunk window's preview is frosted afresh, green out to its sides",
            all(g > r + 8 for r, g in sides), f"R,G at its sides = {sides}")
    else:
        add("the shrunk window has a preview in the overview", False, f"{small or why}")
    overview(False)
    kill_apps()
    stop_shell()
    bad = shell_log_problems("overview-glass")
    add("Shell log has no pulsar-theme warnings and no JS errors", not bad,
        f"{len(bad)} lines, first: " + " | ".join(bad[:5]) if bad else "")
    report["ok"] = all(c["ok"] for c in report["checks"])
    SHOTS.mkdir(exist_ok=True)
    (SHOTS / "overview-glass-report.json").write_text(json.dumps(report, indent=1))
    print("\n".join(f"{'PASS' if c['ok'] else 'FAIL'}  {c['check']}" + (f"  -- {c['detail']}" if c["detail"] else "")
                    for c in report["checks"]))
    print(f"OVERVIEW-GLASS {'PASS' if report['ok'] else 'FAIL'} on {report['gnome_shell']}")
    return 0 if report["ok"] else 1


# The lock screen's glass (glass.js LockGlass), as glass.js keeps it: the
# unlock dialog's wallpapers with their stock blur off, the dialog marked
# for the sheet's text rules, and the ground (LockGlass._ground) over every
# screen, the only glass on it (no panel behind the prompt: Nick,
# 2026-11-08). Reads glass.js's own bookkeeping: if it renames them, this
# fails loudly.
LOCK_PROBE = r"""(() => {
  const ext = Main.extensionManager.lookup('EXT')?.stateObj;
  const d = Main.screenShield?._dialog;
  const r = a => { const [x, y] = a.get_transformed_position(); const [w, h] = a.get_transformed_size();
    return [x, y, w, h].map(v => Math.round(v)); };
  const o = {locked: Main.sessionMode.isLocked, glass: !!ext?._glass, lock: !!ext?._lock, dialog: !!d};
  if (d) {
    o.marked = d.has_style_class_name('pulsar-lock-glass');
    o.blurs = [...d._backgroundGroup].map(w => w.get_effect('blur')?.enabled ?? null);
    o.stack = r(d._stack);
    o.screen = r(d._stack.get_parent());
    const g = ext?._lock?._ground;
    o.ground = g && g.get_parent() ? r(g) : null;
    o.dialogSize = r(d);
    o.glasses = d.get_children().filter(a => a.get_effect('pulsar-blur')).length;
  }
  return JSON.stringify(o); })()""".replace("EXT", EXT)

# Every visible label with text under the lock screen's ROOT (the clock, or
# the prompt): where it is on screen, and the color it is lettered in.
LOCK_LABELS = r"""(() => {
  const d = Main.screenShield._dialog;
  const out = [];
  // what LOCK_HIDE takes away for the bare shot: the measured things only,
  // so each is measured against what is really behind it (a field's fill,
  // a notification's ground), not against the wallpaper
  const keep = global._pulsarGateHide = [];
  const rect = a => { const [x, y] = a.get_transformed_position(); const [w, h] = a.get_transformed_size();
    return [x, y, w, h].map(Math.round); };
  const rgba = c => [c.red, c.green, c.blue, c.alpha / 255];
  const walk = a => {
    if (!a.visible || a.get_paint_opacity() === 0) return;
    const node = a.get_theme_node?.();
    // an St.Label (St itself is not in Eval's scope)
    if (a.clutter_text !== undefined && a.text) {
      out.push({name: a.style_class || a.text, text: a.text, rect: rect(a),
                color: rgba(node.get_foreground_color()), size: node.get_font().get_size() / 1024});
      keep.push([a, 'opacity']);
    }
    // an St.Icon: a graphic the user needs (WCAG 1.4.11, 3:1)
    if (a.gicon !== undefined && a.icon_size !== undefined && (a.gicon || a.icon_name)) {
      out.push({name: 'icon ' + (a.get_parent()?.style_class || a.style_class || ''), text: '', rect: rect(a),
                color: rgba(node.get_foreground_color()), size: 0, graphic: true});
      keep.push([a, 'opacity']);
    }
    // the focused field's ring, the only thing that marks it out (1.4.11)
    const sh = node?.get_box_shadow?.();
    if (sh && sh.inset && a.has_style_pseudo_class?.('focus')) {
      out.push({name: 'focus ring ' + (a.style_class || ''), text: '', rect: rect(a),
                color: rgba(sh.color), size: 0, graphic: true, ring: Math.max(1, Math.round(sh.spread))});
      keep.push([a, 'shadow']);
    }
    for (const c of a.get_children()) walk(c);
  };
  walk(ROOT);
  return JSON.stringify(out); })()"""
LOCK_HIDE = r"""(() => { for (const [a, how] of global._pulsarGateHide ?? [])
  how === 'shadow' ? a.set_style(SHOWN ? null : 'box-shadow: none;') : (a.opacity = SHOWN ? 255 : 0); return 1; })()"""

# WCAG: large text (the clock) needs 3:1, everything else 4.5:1. Measured
# against the screen with the text hidden, at each label's worst pixels:
# the LOCK_PERCENTILE lowest contrast inside its box, so a few stray pixels
# do not decide it, and a small bright patch behind a word still does.
LOCK_LARGE_PT = 18
LOCK_PERCENTILE = 0.02


def label_contrast(png, label):
    """The LOCK_PERCENTILE-lowest contrast between the label's color and the
    pixels inside its box in `png` (the screen with it hidden): a
    translucent color laid over each pixel first, as it is drawn; a ring
    measured on its band along the box's edge only."""
    import gi
    gi.require_version("GdkPixbuf", "2.0")
    from gi.repository import GdkPixbuf
    pb = GdkPixbuf.Pixbuf.new_from_file(str(png))
    px, rs, n = pb.get_pixels(), pb.get_rowstride(), pb.get_n_channels()
    x, y, w, h = label["rect"]
    x0, y0 = max(0, x), max(0, y)
    x1, y1 = min(pb.get_width(), x + w), min(pb.get_height(), y + h)
    lin = [v / 12.92 if v <= 0.04045 else ((v + 0.055) / 1.055) ** 2.4 for v in (i / 255 for i in range(256))]
    lum = lambda r, g, b: 0.2126 * lin[r] + 0.7152 * lin[g] + 0.0722 * lin[b]
    fr, fg, fb = label["color"][:3]
    al = label["color"][3] if len(label["color"]) > 3 else 1.0
    ring = label.get("ring")
    cs = []
    for yy in range(y0, y1, 1 if ring else 2):
        o = yy * rs
        for xx in range(x0, x1, 1 if ring else 2):
            if ring and x + ring <= xx < x + w - ring and y + ring <= yy < y + h - ring:
                continue
            i = o + xx * n
            r_, g_, b_ = px[i], px[i + 1], px[i + 2]
            b = lum(r_, g_, b_)
            t = lum(round(fr * al + r_ * (1 - al)), round(fg * al + g_ * (1 - al)), round(fb * al + b_ * (1 - al)))
            hi, lo = (t, b) if t > b else (b, t)
            cs.append((hi + 0.05) / (lo + 0.05))
    if not cs:
        return None
    cs.sort()
    return round(cs[int(len(cs) * LOCK_PERCENTILE)], 2)


def lock_corpus(themes):
    """(slug, mode, wallpaper or None for the theme's own) for every theme x
    mode on its own wallpaper, and every GNOME stock wallpaper under the
    Pulsar theme in the mode it is made for (-d dark, -l light; one with no
    pair in both)."""
    out = [(slug, mode, None) for slug, modes in themes.items() for mode in modes]
    gnome = pathlib.Path("/usr/share/backgrounds/gnome")
    files = sorted(f for f in gnome.iterdir() if f.suffix in (".jxl", ".png", ".jpg", ".svg", ".webp")) \
        if gnome.is_dir() else []
    for f in files:
        stem = f.stem
        if stem.endswith("-d"):
            out.append(("pulsar", "dark", str(f)))
        elif stem.endswith("-l"):
            out.append(("pulsar", "light", str(f)))
        else:
            out += [("pulsar", "dark", str(f)), ("pulsar", "light", str(f))]
    return out


def lockscreen(only):
    """The lock screen: the wallpaper under one glass, and every word on it
    legible on any wallpaper. Locks once per theme x mode and, while locked,
    goes through that theme's own wallpaper and (for Pulsar) every GNOME
    stock one, measuring each label of the clock and the prompt against the
    screen with the text hidden (label_contrast). Also: the desktop's glass
    down while locked and back after, no panel behind the prompt,
    stock with glass off. Shots: lock/<slug>-<mode>-<wallpaper>-clock.png
    (and -prompt), the measured ones scaled down. Writes
    lockscreen-report.json, worst first; exit 1 on failure."""
    for k in ("glass", "window-glass"):
        dconf(f"/org/gnome/shell/extensions/pulsar-theme/{k}", "true")
    # the Shell has a lock screen only where GDM answers (gate-fakegdm, rust/theme-gate)
    procs.append(subprocess.Popen(["/usr/libexec/theme-gate/gate-fakegdm"], stdout=LOG, stderr=LOG))
    time.sleep(1.5)
    start_shell()
    import gi
    gi.require_version("GdkPixbuf", "2.0")
    from gi.repository import GdkPixbuf
    report = {"gnome_shell": sh("gnome-shell", "--version").stdout.strip(), "checks": [], "contrast": []}
    add = lambda name, ok, detail="": report["checks"].append({"check": name, "ok": bool(ok), "detail": detail})
    if not os.path.isdir("/run/systemd/seats"):
        add("/run/systemd/seats is there (run.sh mounts it for lockscreen)", False)
    shots = SHOTS / "lock"
    shots.mkdir(parents=True, exist_ok=True)

    def probe():
        v, why = eval_json(LOCK_PROBE)
        return v or {"error": why}

    def lock():
        ok, out = eval_js("Main.screenShield ? (Main.screenShield.lock(false), 'asked') : 'no screen shield'")
        if wait_for("Main.sessionMode.isLocked && !!Main.screenShield._dialog", secs=10):
            # the screen fades to black as it locks, and comes back when the
            # user moves (_onUserBecameActive): as if they had
            eval_js("Main.screenShield._shortLightbox.lightOff(); Main.screenShield._longLightbox.lightOff(); 1")
            return True, ""
        return False, f"{ok} {out}"

    def unlock():
        eval_js("Main.screenShield.deactivate(false); 1")
        return wait_for("!Main.sessionMode.isLocked && !Main.screenShield._dialog", secs=10)

    def measure(tag, page, root):
        """Shoot the screen as it is, then with every label, icon and focus
        ring under `root` hidden (LOCK_HIDE), and measure each against the
        second."""
        labels, why = eval_json(LOCK_LABELS.replace("ROOT", root))
        if not labels:
            time.sleep(1.5)
            labels, why = eval_json(LOCK_LABELS.replace("ROOT", root))
        if not labels:
            add(f"{tag} {page}: labels to measure", False, why)
            return
        full = screenshot(f"lock/{tag}-{page}-full")
        eval_js(LOCK_HIDE.replace("SHOWN", "false"))
        time.sleep(0.8)
        bare = screenshot(f"lock/{tag}-{page}-bare")
        eval_js(LOCK_HIDE.replace("SHOWN", "true"))
        for lb in labels:
            c = label_contrast(bare, lb)
            # WCAG 1.4.3: large text 3:1, other text 4.5:1; 1.4.11: graphics 3:1
            need = 3.0 if lb["size"] >= LOCK_LARGE_PT or lb.get("graphic") else 4.5
            report["contrast"].append({"shot": f"{tag}-{page}", "label": lb["name"], "text": lb["text"],
                                       "contrast": c, "need": need, "ok": c is not None and c >= need})
        # kept small: the measured screen, for the contact sheet (PNG: the
        # image's JPEG writer saves a screenshot grey)
        pb = GdkPixbuf.Pixbuf.new_from_file(str(full))
        pb.scale_simple(pb.get_width() // 2, pb.get_height() // 2, GdkPixbuf.InterpType.BILINEAR) \
          .savev(str(shots / f"{tag}-{page}.png"), "png", [], [])
        full.unlink()
        bare.unlink()

    themes = {k: v for k, v in theme_list().items() if not only or k in only}
    corpus = lock_corpus(themes)
    first = True
    for slug, modes in themes.items():
        for mode in modes:
            pt("set", slug, "--no-restart")
            if len(modes) == 2:
                dconf("/org/gnome/desktop/interface/color-scheme", "'prefer-dark'" if mode == "dark" else "'default'")
            time.sleep(1.5)
            tag = f"{slug}-{mode}"
            add(f"{tag}: locked", *lock())
            time.sleep(1.5)
            v = probe()
            if first:
                add("the desktop's glass is down while locked", v.get("lock") and not v.get("glass"), json.dumps(v))
                add("the dialog is marked for the sheet's text", v.get("marked"), json.dumps(v))
                add("the stock blur is off", v.get("blurs") and not any(v["blurs"]), json.dumps(v))
                add("the ground covers the screen", v.get("ground") == v.get("dialogSize"), json.dumps(v))
                add("the ground is the only glass under the clock", v.get("glasses") == 1, json.dumps(v))
            walls = [w for (s_, m_, w) in corpus if s_ == slug and m_ == mode]

            # the theme's own, to come back to for the prompt's pass
            own = {k: sh("gsettings", "get", "org.gnome.desktop.background", k, check=False).stdout.strip()
                   for k in ("picture-uri", "picture-uri-dark")}

            def wallpaper(wall):
                for k in ("picture-uri", "picture-uri-dark"):
                    dconf(f"/org/gnome/desktop/background/{k}", f"'file://{wall}'" if wall else own[k])
                time.sleep(1.5)
                return pathlib.Path(wall).stem if wall else "own"
            # the clock on every wallpaper, then the prompt on every one
            # (it sits on the same glass, with no panel behind it)
            for wall in walls:
                name = wallpaper(wall)
                eval_js("Main.screenShield._dialog._clock._hint.opacity = 255; 1")
                measure(f"{tag}-{name}", "clock", "Main.screenShield._dialog._clock")
            eval_js("Main.screenShield._dialog._showPrompt(); 1")
            add(f"{tag}: the prompt came up", wait_for(
                "Main.screenShield._dialog._promptBox.visible && Main.screenShield._dialog._promptBox.opacity === 255"))
            # no login service answers here: ask for the password as a real
            # one does, so the field, its hint and its focus ring are there
            eval_js("Main.screenShield._dialog._authPrompt.setQuestion('Password'); 1")
            time.sleep(1.5)
            if first:
                v = probe()
                add("no panel behind the prompt: the ground is the only glass", v.get("glasses") == 1, json.dumps(v))
            for wall in reversed(walls):
                name = wallpaper(wall)
                measure(f"{tag}-{name}", "prompt", "Main.screenShield._dialog._promptBox")
            add(f"{tag}: unlocked", unlock())
            time.sleep(1)
            if first:
                v = probe()
                add("the desktop's glass is back after unlock", v.get("glass") and not v.get("lock"), json.dumps(v))
            first = False
            print(f"  {slug:12} {mode:5} {len(walls)} wallpaper(s)", flush=True)

    dconf("/org/gnome/shell/extensions/pulsar-theme/glass", "false")
    time.sleep(1)
    add("glass off: locked", *lock())
    time.sleep(1.5)
    v = probe()
    add("glass off: the stock lock screen (blurred, no glass, no marks)",
        v.get("blurs") and all(v["blurs"]) and not v.get("marked") and not v.get("ground"), json.dumps(v))
    add("glass off: unlocked", unlock())

    problems = shell_log_problems("lockscreen")
    add("no glass warnings or JS errors in the Shell's log", not problems, "\n".join(problems[:20]))
    stop_shell()
    report["contrast"].sort(key=lambda c: (c["contrast"] or 0) / c["need"])
    bad = [c for c in report["contrast"] if not c["ok"]]
    add(f"every label legible on every wallpaper ({len(report['contrast'])} measured)", not bad,
        "\n".join(f"{c['shot']} {c['label']}: {c['contrast']} < {c['need']}" for c in bad[:30]))
    (SHOTS / "lockscreen-report.json").write_text(json.dumps(report, indent=2))
    for c in report["contrast"][:12]:
        print(f"  {c['contrast']:>6} / {c['need']}  {c['shot']:40} {c['label']}", flush=True)
    failed = [c for c in report["checks"] if not c["ok"]]
    for c in failed:
        print(f"FAIL {c['check']}: {c['detail'][:600]}", flush=True)
    print(f"lockscreen: {len(report['checks']) - len(failed)}/{len(report['checks'])} passed", flush=True)
    return 1 if failed else 0


# In-window sheets and floating dialogs, beside an editor's view: pictures
# for judging their glass (gate-sheets, rust/theme-gate). SHEETS_GSK picks the GTK
# renderer for the fixture (default: the gate's cairo).
SHEETS_APP = "digital.arclight.GateSheets"


def sheets(only):
    for k in ("glass", "window-glass", "lighting", "power-on"):
        dconf(f"/org/gnome/shell/extensions/pulsar-theme/{k}", "true")
    start_shell()
    env = dict(ENV, GSK_RENDERER=os.environ.get("SHEETS_GSK") or ENV.get("GSK_RENDERER", "cairo"))
    for slug, modes in theme_list().items():
        if slug not in (only or ["pulsar"]):
            continue
        for mode in modes:
            kill_apps()
            subprocess.run(["pkill", "-f", "theme-gate/gate-sheets"], capture_output=True)
            pt("set", slug, "--no-restart")
            if len(modes) == 2:
                dconf("/org/gnome/desktop/interface/color-scheme", "'prefer-dark'" if mode == "dark" else "'default'")
            time.sleep(1.5)
            procs.append(subprocess.Popen(APPS["org.gnome.TextEditor"][0], env=ENV, stdout=LOG, stderr=LOG, cwd=str(GATE)))
            procs.append(subprocess.Popen(["/usr/libexec/theme-gate/gate-sheets", "--float"], env=env, stdout=LOG, stderr=LOG))
            wait_for("['org.gnome.TextEditor','" + SHEETS_APP + "'].every(id => global.get_window_actors()"
                     ".some(a => a.meta_window.get_gtk_application_id?.() === id))", secs=30)
            time.sleep(1.0)
            cells = {"org.gnome.TextEditor": [40, 80, W // 2 - 60, H - 160],
                     SHEETS_APP: [W // 2 + 20, 80, W // 2 - 60, H - 160]}
            eval_js("let c=" + json.dumps(cells) + "; for (const a of global.get_window_actors()) { const w=a.meta_window; "
                    "const id=w.get_gtk_application_id?.(), r=c[id]; "
                    # the fixture's other windows share its app id: its main one is titled Sheets
                    "if (r && !w.get_transient_for() && (id !== '" + SHEETS_APP + "' || w.get_title() === 'Sheets')) "
                    "w.move_resize_frame(false, ...r); } 1")
            # the alert's parent over the editor's code, the alert centered on it
            eval_js("const ws=global.get_window_actors().map(a => a.meta_window); "
                    "const tool=ws.find(w => w.get_title() === 'Tool'); "
                    "if (tool) { const f=tool.get_frame_rect(); tool.move_frame(false, " + str(W // 4) + " - f.width / 2, " + str(H // 10) + "); "
                    "for (const w of ws) if (w.get_transient_for() === tool) { const p=tool.get_frame_rect(), r=w.get_frame_rect(); "
                    "w.move_frame(false, p.x + (p.width - r.width) / 2, p.y + (p.height - r.height) / 2); w.raise(); } } 1")
            time.sleep(2.5)
            screenshot(f"{slug}-{mode}-sheets")
            types = eval_js("global.get_window_actors().map(a => a.meta_window).filter(w => w.get_transient_for())"
                            ".map(w => w.get_title() + ':' + w.get_window_type()).join(',')")[1]
            print(f"  {slug:12} {mode:5} shot (transient windows: {types})", flush=True)
    kill_apps()
    subprocess.run(["pkill", "-f", "theme-gate/gate-sheets"], capture_output=True)
    stop_shell()


def main():
    mode = sys.argv[1] if len(sys.argv) > 1 else "gate"
    rc = 0
    try:
        rc = {"gate": lambda: gate(sys.argv[2:]), "firstlogin": firstlogin, "restart": restart,
              "picker": picker, "desktops": lambda: desktops(sys.argv[2:]), "glass": glass, "switchers": switchers, "overview-glass": overview_glass, "glass-picks": glass_picks,
              "lockscreen": lambda: lockscreen(sys.argv[2:]), "sheets": lambda: sheets(sys.argv[2:]),
              "leaks": lambda: leaks(sys.argv[2:]), "folders": folders}[mode]() or 0
    finally:
        kill_apps()
        for p in procs:
            p.terminate()
        LOG.flush()
    sys.exit(rc)


if __name__ == "__main__":
    main()
