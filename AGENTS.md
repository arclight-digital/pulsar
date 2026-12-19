# Pulsar repository rules

Every coding agent working in this repository follows these four documents:

- Prose, docs, UI, and CLI copy rules: @[prose.md](.claude/rules/prose.md)
- Upstream-first engineering rule: @[upstream-first.md](.claude/rules/upstream-first.md)
- Design system and edge-bar rule: @[DESIGN.md](DESIGN.md)
- Positioning, brand commitments, and voice: @[PRODUCT.md](PRODUCT.md)

Note: the machine guide shipped inside the OS image is
`system_files/usr/share/pulsar/AGENTS.md` (distinct from this repo's
contributor rules).

## Verification before pushing or merging to main

- Run `./scripts/check.sh` before finishing changes and before merging or
  pushing to `main`. It runs shellcheck (using a Fedora container when
  `shellcheck` is not on the host), Python compile checks, Containerfile lint,
  XML/SVG validation, `cargo test --offline --locked` for `rust/` and
  `build/pulsar-build/`, all `rust/pulsar-tests` targets (including
  `prose-rules` and `design-rules`), the container tests (`driver-check`,
  `network-sinks`, `node::`), the CLI smoke check, and the `mobile/` Flutter
  checks (`mobile/.flutter-version` lockstep with
  `.github/workflows/mobile-release.yml`, `flutter pub get`,
  `dart analyze --fatal-infos --fatal-warnings`, and `flutter test --no-pub`).
- Never rely on bare `cargo test -p pulsar-tests --test <name>` without
  `PULSAR_RUST_BIN` and `PULSAR_CLI`: tests that need release binaries print
  `ok` while skipping their cases.
- Enable the local `main` push guard once per clone:
  `git config core.hooksPath scripts/hooks`. Feature branches push without
  waiting; pushes to `main` reuse `.git/pulsar-check-passed` when the tree SHA
  already passed `./scripts/check.sh`.
