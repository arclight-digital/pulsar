"""The theme engine's palettes and color math for the build's theme scripts.

scripts/render-theme-wallpapers.py and scripts/build-themes.py import this
in place of the engine: `import pulsar_theme_data as pt`, then pt.Theme(path),
pt.Variant(mode, raw), pt.Color.parse(s), pt.from_oklab(L, a, b),
pt.fit_contrast(c, bg, target), pt.parse_flat_yaml(text),
pt.base16_to_palette(pal), pt.WHITE, pt.BLACK, pt.PALETTE_KEYS and
pt.SURFACE_KEYS, as the engine had them. Every value comes from the Rust
engine's library (rust/pulsar-theme) through pulsar-theme-data, which
answers one JSON line a call: a color is the engine's own floats, so a
render's uniforms are exactly the engine's.

Which pulsar-theme-data: the command in PULSAR_THEME_DATA when it is set (a
build of rust/ this machine can run, say); otherwise this checkout's,
compiled and run inside the toolchain image the Containerfile pins (its
rust stage), with podman. That is how build.sh runs it on the builder, a
Fedora VM with podman and no cargo; the binary is built for that image's
Fedora and never runs on the host. The checkout is mounted read-only, the
build goes to a folder under $TMPDIR (else /var/tmp) removed on exit, and
the container has no network.
"""
import atexit
import json
import os
import pathlib
import re
import shlex
import shutil
import subprocess
import tempfile
import tomllib

REPO = pathlib.Path(__file__).resolve().parent.parent


class EngineError(Exception):
    """An exception the engine raised: str() is its traceback line."""


def toolchain():
    """The toolchain image the Containerfile's rust stage is built FROM."""
    m = re.search(r"^FROM (\S+) AS rust$", (REPO / "Containerfile").read_text(), re.M)
    if not m:
        raise EngineError(f"no rust stage in {REPO / 'Containerfile'}")
    return m.group(1)


def command(target):
    """The checkout's pulsar-theme-data, built into `target` and run, in the toolchain image."""
    build = ("cargo build --offline --locked --quiet -p pulsar-theme --bin pulsar-theme-data >&2 && "
             "exec /target/debug/pulsar-theme-data")
    return ["podman", "run", "--rm", "-i", "--network", "none", "--ulimit", "core=0",
            "--security-opt", "label=disable", "-v", f"{REPO}:{REPO}:ro", "-v", f"{target}:/target",
            "-e", "CARGO_HOME=/tmp/cargo", "-e", "CARGO_TARGET_DIR=/target", "-w", str(REPO / "rust"),
            toolchain(), "sh", "-c", build]


class _Engine:
    def __init__(self):
        self.target = None
        if os.environ.get("PULSAR_THEME_DATA"):
            argv = shlex.split(os.environ["PULSAR_THEME_DATA"])
        else:
            self.target = tempfile.mkdtemp(prefix="pulsar-theme-data.", dir=os.environ.get("TMPDIR") or "/var/tmp")
            argv = command(self.target)
        self.proc = subprocess.Popen(argv, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True,
                                     encoding="utf-8")

    def __call__(self, name, *args):
        self.proc.stdin.write(json.dumps([name, *args]) + "\n")
        self.proc.stdin.flush()
        line = self.proc.stdout.readline()
        if not line:
            raise EngineError(f"pulsar-theme-data ended (status {self.proc.wait()}) on {name}")
        got = json.loads(line)
        if "error" in got:
            raise EngineError(got["error"])
        return got["ok"]

    def close(self):
        self.proc.stdin.close()
        self.proc.wait()
        if self.target:
            shutil.rmtree(self.target, ignore_errors=True)


_engine = None


def call(name, *args):
    """One call of the engine's library (pulsar-theme-data's names), started on first use."""
    global _engine
    if _engine is None:
        _engine = _Engine()
        atexit.register(_engine.close)
    return _engine(name, *args)


class Color:
    """One of the engine's colors: r, g, b (0..1, its floats) and hex."""
    __slots__ = ("r", "g", "b", "hex")

    def __init__(self, d):
        self.r, self.g, self.b, self.hex = d["r"], d["g"], d["b"], d["hex"]

    @classmethod
    def parse(cls, s):
        return cls(call("Color.parse", str(s)))

    def _wire(self):
        return {"r": self.r, "g": self.g, "b": self.b}

    @property
    def rgb(self):
        return call("Color.rgb", self._wire())

    def mix(self, other, t):
        return Color(call("Color.mix", self._wire(), other._wire(), t))

    def lum(self):
        return call("Color.lum", self._wire())

    def contrast(self, other):
        return call("Color.contrast", self._wire(), other._wire())

    def oklab(self):
        return tuple(call("Color.oklab", self._wire()))

    def __str__(self):
        return self.hex


def from_oklab(L, a, b):
    return Color(call("from_oklab", L, a, b))


def fit_contrast(c, bg, target):
    return Color(call("fit_contrast", c._wire(), bg._wire(), target))


class Variant:
    """One resolved palette: v["accent"], v.p, v.mode, v.gnome_accent."""

    def __init__(self, mode, raw=None, _wire=None):
        w = _wire if _wire is not None else call("Variant", mode, raw)
        self.mode = w["mode"]
        self.gnome_accent = w["gnome_accent"]
        self.shell_glow = w["shell_glow"]
        self.p = {k: Color(c) for k, c in w["p"].items()}

    def __getitem__(self, k):
        return self.p[k]


class Theme:
    """A theme.toml as the engine reads it; raw is the file as tomllib reads it."""

    def __init__(self, path):
        w = call("Theme", str(path))
        self.file = pathlib.Path(w["file"])
        self.dir = pathlib.Path(w["dir"])
        with open(self.file, "rb") as f:
            self.raw = tomllib.load(f)
        self.slug, self.name, self.author, self.prefer = w["slug"], w["name"], w["author"], w["prefer"]
        self.variants = {m: Variant(m, _wire=v) for m, v in w["variants"].items()}
        self.wallpapers = {m: [pathlib.Path(p) for p in ps] for m, ps in w["wallpapers"].items()}

    @property
    def both(self):
        return len(self.variants) == 2


def parse_flat_yaml(text):
    return call("parse_flat_yaml", text)


def base16_to_palette(pal):
    return call("base16_to_palette", pal)


def __getattr__(name):
    """The engine's constants, asked for on first use."""
    if name in ("WHITE", "BLACK"):
        return Color(call(name))
    if name in ("PALETTE_KEYS", "SURFACE_KEYS"):
        return call(name)
    raise AttributeError(f"module {__name__!r} has no attribute {name!r}")
