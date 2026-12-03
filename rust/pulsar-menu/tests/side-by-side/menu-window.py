"""The side-by-side window run's Python half: the original's main(), with
the same probe the port's "probe" feature has (src/probe.rs): the same
script steps and the same dump. Run under a private headless compositor:
    python3 -I menu-window.py scripts/pulsar-menu
with PULSAR_MENU_PROBE (the script) and PULSAR_MENU_PROBE_OUT (where the
dumps go)."""
import importlib.machinery
import importlib.util
import json
import os
import sys

path = sys.argv[1]
sys.argv = [path]
loader = importlib.machinery.SourceFileLoader("pm", path)
spec = importlib.util.spec_from_loader("pm", loader)
m = importlib.util.module_from_spec(spec)
loader.exec_module(m)
Menu = m.window_class()
from gi.repository import Adw, Gdk, GLib, Gtk  # noqa: E402


def out(name):
    return os.path.join(os.environ.get("PULSAR_MENU_PROBE_OUT", "."), name)


def type_name(w):
    t = w.__gtype__.name
    return "Scrub" if t.endswith("Scrub") else t


def dump(w, root, depth, lines):
    ok, r = w.compute_bounds(root)
    bounds = [round(r.get_x()), round(r.get_y()), round(r.get_width()), round(r.get_height())] if ok else None
    v = [depth, type_name(w), list(w.get_css_classes()), w.get_visible(), w.get_mapped(),
         f"{w.get_opacity():.2f}", bounds]
    if isinstance(w, Gtk.Label):
        v += [w.get_label(), int(w.get_ellipsize())]
    if isinstance(w, Gtk.Text):
        v += [w.get_text(), w.get_placeholder_text()]
    if isinstance(w, Gtk.Image):
        g = w.get_gicon()
        v += [w.get_icon_name(), g.to_string() if g is not None else None, w.get_pixel_size()]
    if isinstance(w, Gtk.ListBoxRow):
        v += [w.is_selected()]
    lines.append(json.dumps(v))
    c = w.get_first_child()
    while c is not None:
        dump(c, root, depth + 1, lines)
        c = c.get_next_sibling()


def shot(w, p):
    paintable = Gtk.WidgetPaintable.new(w)
    snap = Gtk.Snapshot()
    paintable.snapshot(snap, w.get_width(), w.get_height())
    node = snap.to_node()
    if node is None:
        return
    r = w.get_native().get_renderer()
    r.render_texture(node, None).save_to_png(p)


def attach(w):
    script = os.environ.get("PULSAR_MENU_PROBE")
    if not script:
        return
    steps = open(script).read().splitlines()

    def step(i):
        if i >= len(steps):
            return False
        cmd, _, arg = steps[i].partition(" ")
        delay = 0
        if cmd == "wait":
            delay = int(arg or 0)
        elif cmd == "type":
            w.entry.set_text(arg)
        elif cmd == "key":
            ctrl = arg.endswith(" ctrl")
            name = arg[:-5] if ctrl else arg
            key = Gdk.keyval_from_name(name)
            w._key(None, key, 0, Gdk.ModifierType.CONTROL_MASK if ctrl else Gdk.ModifierType(0))
        elif cmd == "dump":
            dw, dh = w.get_default_size()
            head = [w.get_title() or "", dw, dh, w.get_resizable(), list(w.get_css_classes()), w.get_visible()]
            lines = [json.dumps(head)]
            content = w.get_content()
            if content is not None:
                dump(content, w, 0, lines)
            with open(out(arg), "w") as f:
                f.write("\n".join(lines) + "\n")
        elif cmd == "shot":
            shot(w, out(arg))
        elif cmd == "quit":
            app = w.get_application()
            if app is not None:
                app.quit()
            return False
        GLib.timeout_add(delay, lambda: step(i + 1) and False)
        return False
    GLib.timeout_add(300, lambda: step(0) and False)


# the original's main(), with the probe attached to the window it makes
def main(argv):
    app = Adw.Application(application_id="digital.arclight.Pulsar.Menu")

    def activate(a):
        win = a.get_active_window()
        if win is not None:
            win.close()
            return
        win = Menu(a)
        attach(win)
        win.present()
    app.connect("activate", activate)
    return app.run(argv[:1])


sys.exit(main(sys.argv))
