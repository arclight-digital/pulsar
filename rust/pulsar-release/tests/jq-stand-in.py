#!/usr/bin/env python3
# jq as the tests need it (the toolchain image has none): the programs
# pulsar-release runs, each evaluated here by its text, with -r, -e, -n, -S
# and --arg. Logs its arguments like the other stand-ins.
import json
import os
import re
import sys

args = sys.argv[1:]
with open(os.environ["CALLS"], "a") as log:
    log.write("jq" + "".join(" [%s]" % a for a in args) + " @%s\n" % os.getcwd())

raw = ex = null = sort = False
named = {}
prog = None
files = []
i = 0
while i < len(args):
    a = args[i]
    if a == "-r":
        raw = True
    elif a == "-e":
        ex = True
    elif a == "-n":
        null = True
    elif a == "-S":
        sort = True
    elif a == "--arg":
        named[args[i + 1]] = args[i + 2]
        i += 2
    elif prog is None:
        prog = a
    else:
        files.append(a)
    i += 1


def values():
    if null:
        return [None]
    text = open(files[0]).read() if files else sys.stdin.read()
    dec = json.JSONDecoder()
    out, pos = [], 0
    text = text.strip()
    while pos < len(text):
        v, end = dec.raw_decode(text, pos)
        out.append(v)
        pos = end
        while pos < len(text) and text[pos] in " \t\r\n":
            pos += 1
    return out


def alt(v):
    return None if v is None or v is False else v


def ev(p, v):
    q = " ".join(p.split())
    if q == '.Labels[$k] // ""':
        return [alt(((v or {}).get("Labels") or {}).get(named["k"])) or ""]
    if q == '.manifests | type == "array"':
        return [isinstance((v or {}).get("manifests"), list)]
    if q.startswith(".manifests[]"):
        return [m.get("digest") for m in v["manifests"]
                if (m.get("platform") or {}).get("architecture") == named["a"]
                and ((m.get("platform") or {}).get("os") or "linux") == "linux"
                and ((m.get("platform") or {}).get("variant") or "") == ""]
    m = re.fullmatch(r'"chunked (\w+): \\\(\.Layers \| length\) layers"', q)
    if m:
        return ["chunked %s: %d layers" % (m.group(1), len(v["Layers"]))]
    if q == ".permissions.push == true":
        return [((v or {}).get("permissions") or {}).get("push") is True]
    if q == '.auths["ghcr.io"].auth // empty':
        a = alt((((v or {}).get("auths") or {}).get("ghcr.io") or {}).get("auth"))
        return [] if a is None else [a]
    if q == "[.packages[] | select(.versionInfo)] | length":
        return [len([x for x in v["packages"] if alt(x.get("versionInfo")) is not None])]
    if q == ".packages | length":
        return [len(v["packages"])]
    if q == ".held = {nvidia: $r}":
        v = dict(v)
        v["held"] = {"nvidia": named["r"]}
        return [v]
    if q == ".summary":
        return [v.get("summary")]
    if q == ".version":
        return [(v or {}).get("version")]
    if q.startswith("del("):
        keys = re.findall(r"\.(\w+)", q)
        return [{k: x for k, x in v.items() if k not in keys}]
    if q.startswith("{ generated: $g, baseline: true"):
        return [{"generated": named["g"], "baseline": True, "from": {"ref": "", "digest": ""},
                 "to": {"ref": named["to"], "digest": ""},
                 "summary": {"added": 0, "removed": 0, "upgraded": 0, "downgraded": 0, "changed": 0},
                 "added": [], "removed": [], "changed": []}]
    sys.stderr.write("jq stand-in: no program %r\n" % p)
    sys.exit(3)


try:
    outs = [r for v in values() for r in ev(prog, v)]
except (ValueError, KeyError, TypeError) as e:
    sys.stderr.write("jq: error: %s\n" % e)
    sys.exit(5 if not isinstance(e, ValueError) else 2)
for o in outs:
    if raw and isinstance(o, str):
        print(o)
    else:
        print(json.dumps(o, indent=2, sort_keys=sort))
if ex:
    sys.exit(0 if outs and alt(outs[-1]) is not None else 1)
