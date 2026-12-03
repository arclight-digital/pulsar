"""The side-by-side run's Python half: the original's functions on the same
JSON lines as examples/menu-logic.rs, written the same way. Run with the
image's Python (python3 -I menu-logic.py scripts/pulsar-menu < queries)."""
import datetime
import importlib.machinery
import importlib.util
import json
import sys

path = sys.argv[1]
sys.argv = [path]
loader = importlib.machinery.SourceFileLoader("pm", path)
spec = importlib.util.spec_from_loader("pm", loader)
m = importlib.util.module_from_spec(spec)
loader.exec_module(m)
RATES = json.loads('{"date": "2026-11-05", "rates": {"USD": 1.1497, "GBP": 0.83393, "JPY": 177.85, '
                   '"ISK": 150.3, "HUF": 385, "CHF": 0.9312}}')
real_date_calc = m.date_calc


def answer(f):
    try:
        r = f()
    except Exception as e:
        return ["raise", type(e).__name__]
    return ["none"] if r is None else ["ok", r[0], r[1]]


def num_repr(v):
    if isinstance(v, int):
        return f"int {hex(v)}"
    return f"float {v!r}"


for line in sys.stdin:
    d = json.loads(line)
    f, q = d["f"], d["q"]
    today = datetime.date.fromisoformat(d.get("today", "2026-11-05"))
    if f == "calc":
        r = answer(lambda: m.calc(q))
    elif f == "date":
        r = answer(lambda: m.date_calc(q, today))
    elif f == "cur":
        try:
            p = m.currency_parse(q)
            r = ["none"] if p is None else ["ok", num_repr(p[0]), p[1], p[2]]
        except Exception as e:
            r = ["raise", type(e).__name__]
    elif f == "item":
        it = m.CalcItem()
        it.rates = json.loads(json.dumps(RATES))
        m.date_calc = lambda q, t=None: real_date_calc(q, today)
        try:
            ok = it.matches(q)
        finally:
            m.date_calc = real_date_calc
        r = [ok, it.title, it.subtitle, list(it.argv), it.group, it.icon]
    elif f == "egg":
        r = m.egg(q)
    elif f == "terms":
        r = m.file_terms(q)
    elif f == "accel":
        r = m.accel_label(q)
    elif f == "base":
        r = [it.key for it in m.base_items() if it.matches(q)]
    elif f == "nothing":
        r = m.nothing_found(q)[0]
    elif f == "sessions":
        try:
            r = [[it.key, it.title, it.subtitle, it.argv if all(isinstance(a, str) for a in it.argv) else repr(it.argv),
                  it.haystack, it.group] for it in m.session_items(json.loads(q))]
        except Exception as e:
            r = ["raise", type(e).__name__]
    elif f == "rank":
        a = json.loads(q)
        rows = [tuple(x) for x in a["rows"]]
        r = [m.rank_files(rows, a["query"], a["home"], a["own"], a.get("limit", 6)),
             [m.where(x[0], a["home"]) for x in rows]]
    elif f == "rates":
        import base64
        import os
        import tempfile
        a = json.loads(q)
        d = tempfile.mkdtemp()
        os.environ["XDG_CACHE_HOME"] = d
        cache = os.path.join(d, "pulsar", "currency.json")
        os.makedirs(os.path.dirname(cache))
        if a.get("cache") is not None:
            open(cache, "wb").write(base64.b64decode(a["cache"]))
        feed = os.path.join(d, "feed.json")
        if a.get("feed") is not None:
            open(feed, "wb").write(base64.b64decode(a["feed"]))
        m.RATES_URL = "file://" + feed
        try:
            got = m.load_rates(now=a["now"])
            r = ["ok", json.dumps(got) if got is None or isinstance(got, dict) else repr(got)]
        except Exception as e:
            r = ["raise", repr(e)]
        r.append(open(cache, "rb").read().decode("latin-1") if os.path.exists(cache) else None)
        r.append(sorted(os.listdir(os.path.dirname(cache))))
    else:
        r = None
    print(json.dumps(r))
