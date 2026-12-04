# jq 1.8.2 running each program pulsar-release's scripts ran, for
# tests/golden/sites.txt (src/json.rs: each_program_gives_what_jq_gave) and
# tests/golden/baseline.json. Run in a throwaway container of a Pulsar image,
# with this folder's docs/ at /s/docs and /s writable:
#   podman run --rm --network none -v DIR:/s IMAGE bash /s/sites.sh > sites.txt
exec 2>&1
J=/usr/bin/jq
$J -n --arg g G --arg to T '{
      generated: $g, baseline: true,
      from: {ref: "", digest: ""}, to: {ref: $to, digest: ""},
      summary: {added:0, removed:0, upgraded:0, downgraded:0, changed:0},
      added: [], removed: [], changed: []
    }' > /s/baseline.json; echo "rc=$?"
# the other programs, on awkward documents
cd /s/docs
for f in *.json; do
  echo "== $f"
  echo "-- layers-chunked"; $J -r '"chunked NAME: \(.Layers | length) layers"' "$f"; echo "rc=$?"
  echo "-- count"; $J '[.packages[] | select(.versionInfo)] | length' "$f"; echo "rc=$?"
  echo "-- plen"; $J '.packages | length' "$f"; echo "rc=$?"
  echo "-- held"; $J --arg r 'drv 1' '.held = {nvidia: $r}' "$f"; echo "rc=$?"
  echo "-- summary"; $J '.summary' "$f"; echo "rc=$?"
  echo "-- version"; $J -e '.version' "$f" >/dev/null; echo "rc=$?"
  echo "-- norm"; $J -S 'del(.generated, .from, .to)' "$f"; echo "rc=$?"
  echo "-- mnorm"; $J -S 'del(.version, .built)' "$f"; echo "rc=$?"
  echo "-- isindex"; $J -e '.manifests | type == "array"' "$f" >/dev/null; echo "rc=$?"
  echo "-- arch"; $J -r --arg a amd64 '
      .manifests[]
      | select(.platform.architecture == $a)
      | select((.platform.os // "linux") == "linux")
      | select((.platform.variant // "") == "")
      | .digest' "$f"; echo "rc=$?"
  echo "-- push"; $J -e '.permissions.push == true' "$f" >/dev/null; echo "rc=$?"
  echo "-- auth"; $J -r '.auths["ghcr.io"].auth // empty' "$f"; echo "rc=$?"
  echo "-- label"; $J -r --arg k my.label '.Labels[$k] // ""' < "$f"; echo "rc=$?"
  echo "-- layers"; $J -r '.layers[].digest' < "$f"; echo "rc=$?"
  echo "-- Layers"; $J -r '.Layers | length' < "$f"; echo "rc=$?"
done
