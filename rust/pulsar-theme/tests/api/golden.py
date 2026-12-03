#!/usr/bin/python3
"""The Python engine's answers to the library's test cases.

cases.json lists calls of the items the GTK apps and the build's theme
scripts take from the engine (pt.ordered_themes, pt.current_state,
pt.conf_put, ...), each case in a scratch home of its own. This runs them
against the Python engine (scripts/pulsar-theme, loaded as the apps load
it) and writes what each returned, or the exception it raised, to
golden.json, in the form pulsar-theme-data answers them. tests/api.rs runs
the same cases against the Rust library through pulsar-theme-data and
expects the same answers; tests/theme.bats runs this with --check, so the
file has to be what the Python engine says today.

  golden.py [--engine scripts/pulsar-theme]           rewrite golden.json
  golden.py --check [--engine scripts/pulsar-theme]   exit 1 if it differs

Every external command the engine runs comes from the case's stand-in
folder: PATH is that folder and nothing else. Paths in the answers are
written with $ROOT (the case's scratch folder), $THEMES and $TEMPLATES.
"""
import json
import os
import pathlib
import shutil
import stat
import sys
import tempfile
import traceback

HERE = pathlib.Path(__file__).resolve().parent
CRATE = HERE.parent.parent
REPO = CRATE.parent.parent
THEMES = CRATE / "tests" / "fixtures" / "themes"
TEMPLATES = CRATE / "tests" / "fixtures" / "templates"
GOLDEN = HERE / "golden.json"


def subst(v, root):
    if isinstance(v, str):
        return v.replace("$ROOT", str(root)).replace("$THEMES", str(THEMES)).replace("$TEMPLATES", str(TEMPLATES))
    if isinstance(v, list):
        return [subst(x, root) for x in v]
    if isinstance(v, dict):
        return {k: subst(x, root) for k, x in v.items()}
    return v


def norm(v, root):
    if isinstance(v, str):
        return v.replace(str(root), "$ROOT").replace(str(THEMES), "$THEMES").replace(str(TEMPLATES), "$TEMPLATES")
    if isinstance(v, list):
        return [norm(x, root) for x in v]
    if isinstance(v, dict):
        return {k: norm(x, root) for k, x in v.items()}
    return v


def setup(case, root):
    """The case's files, links and stand-ins under root; its environment."""
    for d in ("home", "stub", "share"):
        (root / d).mkdir(parents=True, exist_ok=True)
    for rel, text in case.get("files", {}).items():
        p = root / rel
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(text)
        p.chmod(case.get("modes", {}).get(rel, 0o644))
    for rel, target in case.get("links", {}).items():
        p = root / rel
        p.parent.mkdir(parents=True, exist_ok=True)
        os.symlink(target, p)
    for name, body in case.get("stubs", {}).items():
        p = root / "stub" / name
        p.write_text(body)
        p.chmod(0o755)
    env = {"HOME": str(root / "home"), "PATH": str(root / "stub"), "LANG": "C.UTF-8",
           "PULSAR_THEME_PATH": str(THEMES), "PULSAR_THEME_TEMPLATES": str(TEMPLATES),
           "XDG_DATA_DIRS": str(root / "share")}
    if "dconf" in case:
        (root / "dconf.json").write_text(json.dumps(case["dconf"]))
        env["PULSAR_THEME_FAKE_DCONF"] = str(root / "dconf.json")
    for k, v in case.get("env", {}).items():
        env[k] = subst(v, root)
    return env


def after(root, rel):
    """A file as the case left it."""
    p = root / rel
    out = {"path": rel, "link": p.is_symlink()}
    if p.is_symlink():
        out["target"] = os.readlink(p)
    out["content"] = p.read_text() if p.exists() else None
    out["mode"] = stat.S_IMODE(os.stat(p).st_mode) if p.exists() else None
    return out


# ------------------------------------------------- pulsar-theme-data's form --

def color(c):
    return {"r": c.r, "g": c.g, "b": c.b, "hex": c.hex}


def variant(v):
    return {"mode": v.mode, "gnome_accent": v.gnome_accent, "shell_glow": v.shell_glow,
            "p": {k: color(c) for k, c in v.p.items()}}


def theme(t):
    return {"slug": t.slug, "name": t.name, "author": t.author, "prefer": t.prefer, "dir": str(t.dir),
            "file": str(t.file), "both": t.both, "variants": {m: variant(v) for m, v in t.variants.items()},
            "wallpapers": {m: [str(p) for p in t.wallpapers[m]] for m in ("dark", "light")}}


def dispatch(pt, name, a):
    def col(x):
        return pt.Color.parse(x) if isinstance(x, str) else pt.Color(x["r"], x["g"], x["b"])
    calls = {
        "Color.parse": lambda: color(col(a[0])),
        "Color.mix": lambda: color(col(a[0]).mix(col(a[1]), a[2])),
        "Color.lum": lambda: col(a[0]).lum(),
        "Color.contrast": lambda: col(a[0]).contrast(col(a[1])),
        "Color.oklab": lambda: list(col(a[0]).oklab()),
        "Color.rgb": lambda: col(a[0]).rgb,
        "from_oklab": lambda: color(pt.from_oklab(*a[:3])),
        "fit_contrast": lambda: color(pt.fit_contrast(col(a[0]), col(a[1]), a[2])),
        "BLACK": lambda: color(pt.BLACK),
        "WHITE": lambda: color(pt.WHITE),
        "PALETTE_KEYS": lambda: list(pt.PALETTE_KEYS),
        "SURFACE_KEYS": lambda: list(pt.SURFACE_KEYS),
        "Theme": lambda: theme(pt.Theme(pathlib.Path(a[0]))),
        "Variant": lambda: variant(pt.Variant(a[0], {k: v for k, v in a[1].items() if isinstance(v, str)})),
        "find_themes": lambda: {k: str(v) for k, v in pt.find_themes().items()},
        "ordered_themes": lambda: [[s, theme(t) if t is not None else None] for s, t in pt.ordered_themes()],
        "load_theme": lambda: theme(pt.load_theme(a[0])),
        "current_state": lambda: pt.current_state(),
        "current_scheme": lambda: pt.current_scheme(),
        "conf_get": lambda: pt.conf_get(a[0]),
        "conf_put": lambda: pt.conf_put(a[0], a[1]),
        "open_gtk_apps": lambda: list(pt.open_gtk_apps(a[0] if a else None)),
        "NOTE": lambda: pt.NOTE,
        "WELCOME_PENDING": lambda: pt.WELCOME_PENDING,
        "xdg": lambda: str(pt.xdg(a[0], a[1])),
        "HOME": lambda: str(pt.HOME),
        "CONFIG": lambda: str(pt.CONFIG),
        "DATA": lambda: str(pt.DATA),
        "STATE": lambda: str(pt.STATE),
        "atomic_write": lambda: pt.atomic_write(a[0], a[1].encode()),
        "parse_flat_yaml": lambda: pt.parse_flat_yaml(a[0]),
        "base16_to_palette": lambda: pt.base16_to_palette(a[0]),
    }
    try:
        return {"ok": calls[name]()}
    except KeyboardInterrupt:
        raise
    except BaseException as e:
        return {"error": traceback.format_exception_only(e)[-1].strip()}


def run(engine):
    sys.path.insert(0, str(REPO / "scripts"))
    import pulsar_theme_engine
    cases = json.loads((HERE / "cases.json").read_text())
    saved = dict(os.environ)
    mask = os.umask(0o022)
    out = []
    try:
        for case in cases:
            root = pathlib.Path(tempfile.mkdtemp(prefix="pulsar-theme-golden."))
            try:
                env = setup(case, root)
                os.environ.clear()
                os.environ.update(env)
                # the module reads its paths on import: a fresh one per case
                pt = pulsar_theme_engine.load(engine)
                answers = [dispatch(pt, c[0], subst(c[1:], root)) for c in case["calls"]]
                files = [after(root, rel) for rel in case.get("after", [])]
                out.append(norm({"name": case["name"], "answers": answers, "after": files}, root))
            finally:
                os.environ.clear()
                os.environ.update(saved)
                shutil.rmtree(root, ignore_errors=True)
    finally:
        os.umask(mask)
    return out


def first_difference(a, b, where="cases"):
    if type(a) is not type(b):
        return f"{where}: {a!r:.200} != {b!r:.200}"
    if isinstance(a, dict):
        for k in sorted(set(a) | set(b)):
            if k not in a or k not in b:
                return f"{where}: key {k!r} only on one side"
            d = first_difference(a[k], b[k], f"{where}.{k}")
            if d:
                return d
        return None
    if isinstance(a, list):
        if len(a) != len(b):
            return f"{where}: {len(a)} items != {len(b)}"
        for i, (x, y) in enumerate(zip(a, b)):
            d = first_difference(x, y, f"{where}[{i}]")
            if d:
                return d
        return None
    return None if a == b else f"{where}: {a!r:.200} != {b!r:.200}"


def main():
    args = sys.argv[1:]
    check = "--check" in args
    engine = REPO / "scripts" / "pulsar-theme"
    if "--engine" in args:
        engine = pathlib.Path(args[args.index("--engine") + 1])
    got = run(engine)
    if check:
        want = json.loads(GOLDEN.read_text())
        d = first_difference(got, want)
        if d:
            sys.exit(f"golden.json is not what {engine} answers now ({d}); rerun {sys.argv[0]}")
        print(f"golden.json is what {engine} answers ({len(got)} cases)")
        return
    # a case to a line: a change to the engine is a change to the lines it touches
    GOLDEN.write_text("[\n" + ",\n".join(json.dumps(c) for c in got) + "\n]\n")
    print(f"wrote {GOLDEN} ({len(got)} cases)")


if __name__ == "__main__":
    main()
