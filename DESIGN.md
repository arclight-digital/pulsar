# Design

Pulsar's design system is `DESIGN.md` in the site's repo,
[arclight-digital/pulsar-site](https://github.com/arclight-digital/pulsar-site/blob/main/DESIGN.md):
the brand palette, the typefaces and the Do's and Don'ts. It moved there on
2026-11-28, since it describes the site.

The Pulsar and Pulsar Holo desktop themes take their palette from it, and
its hardest rule holds for the OS's own apps too: never mark a state with a
bar on an edge (a colored left border, an inset side shadow, a side stripe).
Show it with a fill, a text color or a ring. `rust/pulsar-tests/tests/design-rules.rs`
checks the apps and stylesheets in this repo for it.
