# Pulsar repository rules

Every coding agent working in this repository follows these four documents:

- Prose, docs, UI, and CLI copy rules: @[prose.md](.claude/rules/prose.md)
- Upstream-first engineering rule: @[upstream-first.md](.claude/rules/upstream-first.md)
- Design system and edge-bar rule: @[DESIGN.md](DESIGN.md)
- Positioning, brand commitments, and voice: @[PRODUCT.md](PRODUCT.md)

Note: the machine guide shipped inside the OS image is
`system_files/usr/share/pulsar/AGENTS.md` (distinct from this repo's
contributor rules). Run `./scripts/check.sh` (which runs `prose-rules` and
`design-rules` alongside the Rust test suite) before finishing changes.
