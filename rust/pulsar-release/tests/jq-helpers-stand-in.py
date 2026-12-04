#!/usr/bin/env python3
# jq as tests/helpers.rs needs it (the toolchain image has none): the six
# programs sbom-changelog, diff-chunk-metadata and rechunk-selftest run,
# each recognised by its text and checked against the text the test expects
# ($JQ_PROGS/<name>, written from the crate's own copies), with -n, -r, -R,
# -s, -c, --slurpfile and --arg. Logs its arguments' sizes like the other
# stand-ins log their words.
import json
import os
import sys

args = sys.argv[1:]
with open(os.environ["CALLS"], "a") as log:
    log.write("jq" + "".join(" [%s]" % (a if len(a) < 200 else "<%d bytes>" % len(a)) for a in args) + "\n")
    log.write("jq-longest-arg %d\n" % max(len(a.encode()) for a in args))

flags = set()
slurp = {}
named = {}
prog = None
files = []
i = 0
while i < len(args):
    a = args[i]
    if a in ("-n", "-r", "-R", "-s", "-c"):
        flags.add(a)
    elif a == "--slurpfile":
        with open(args[i + 2]) as f:
            text = f.read()
        dec, vals, pos = json.JSONDecoder(), [], 0
        text = text.strip()
        while pos < len(text):
            v, pos = dec.raw_decode(text, pos)
            vals.append(v)
            while pos < len(text) and text[pos] in " \t\r\n":
                pos += 1
        slurp[args[i + 1]] = vals
        i += 2
    elif a == "--arg":
        named[args[i + 1]] = args[i + 2]
        i += 2
    elif prog is None:
        prog = a
    else:
        files.append(a)
    i += 1


def expect(name):
    with open(os.path.join(os.environ["JQ_PROGS"], name)) as f:
        if f.read() != prog:
            sys.stderr.write("jq stand-in: the %s program is not the script's\n" % name)
            sys.exit(3)


def read_input():
    text = open(files[0]).read() if files else sys.stdin.read()
    return json.loads(text)


def out(v):
    if "-r" in flags and isinstance(v, str):
        sys.stdout.write(v + "\n")
    elif "-c" in flags:
        sys.stdout.write(json.dumps(v, separators=(",", ":"), ensure_ascii=False) + "\n")
    else:
        sys.stdout.write(json.dumps(v, indent=2, ensure_ascii=False) + "\n")


def pkgmap(doc):
    m = {}
    for p in (doc.get("packages") or []) if isinstance(doc, dict) else []:
        if p.get("versionInfo") is not None and p.get("name") is not None:
            m[p["name"]] = p["versionInfo"]
    return m


def s(v):
    return v if isinstance(v, str) else json.dumps(v)


if "def pkgmap" in prog:
    expect("sbom-raw.jq")
    o, n = pkgmap(slurp["old"][0]), pkgmap(slurp["new"][0])
    out({
        "added": sorted([{"name": k, "version": v} for k, v in n.items() if o.get(k) is None], key=lambda x: x["name"]),
        "removed": sorted([{"name": k, "version": v} for k, v in o.items() if n.get(k) is None], key=lambda x: x["name"]),
        "changed": sorted([{"name": k, "from": o[k], "to": v} for k, v in n.items() if o.get(k) is not None and o[k] != v],
                          key=lambda x: x["name"]),
    })
elif prog.startswith(".changed[]"):
    expect("sbom-lines.jq")
    for c in read_input()["changed"]:
        sys.stdout.write("%s\t%s\t%s\n" % (s(c["name"]), s(c["from"]), s(c["to"])))
elif prog.startswith('split("\\n")'):
    expect("sbom-dir.jq")
    d = {}
    for line in sys.stdin.read().split("\n"):
        if line:
            f = line.split("\t")
            d[f[0]] = f[1] if len(f) > 1 else None
    out(d)
elif "$raws[0] as $raw" in prog:
    expect("sbom-out.jq")
    raw, dirs = slurp["raws"][0], slurp["dirs"][0]
    changed = [dict(c, direction=dirs.get(c["name"]) or "changed") for c in raw["changed"]]
    out({
        "generated": named["generated"],
        "from": {"ref": named["from_ref"], "digest": named["from_digest"]},
        "to": {"ref": named["to_ref"], "digest": named["to_digest"]},
        "summary": {
            "added": len(raw["added"]),
            "removed": len(raw["removed"]),
            "upgraded": len([c for c in changed if c["direction"] == "upgraded"]),
            "downgraded": len([c for c in changed if c["direction"] == "downgraded"]),
            "changed": len([c for c in changed if c["direction"] == "changed"]),
        },
        "added": raw["added"],
        "removed": raw["removed"],
        "changed": changed,
    })
elif prog == ".layers[].digest":
    for l in read_input()["layers"]:
        out(l["digest"])
elif prog == ".Layers | length":
    out(len(read_input()["Layers"]))
else:
    sys.stderr.write("jq stand-in: unknown program %r\n" % prog)
    sys.exit(3)
