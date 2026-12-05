# Upstream first

A core tenet of Pulsar, and the reason it is built on Fedora Silverblue:
inherit as many upstream enhancements and improvements as reasonably
possible, and own only what Pulsar necessarily needs to.

Before you add code, a package, a patch or a setting, check which of these
it is.

- **A tool or library that already exists** (jq, awk, sed, grep, a regex
  engine, a JSON parser, a date library). Use the real one: the program the
  image ships, or a crate Fedora packages (add it to
  `rust/toolchain/Containerfile`). Never write Pulsar's own version of it,
  in any language, whatever the reason (fewer processes, one binary, "all
  Rust"). If the work seems to need one, stop and ask the owner.
- **An upstream default.** Leave it unless there is a failure you can name.
  Where Pulsar depends on a default, write that down in a comment.
- **A fix upstream doesn't have yet.** Carry the smallest patch, name the
  upstream change it comes from, and say which release makes it go away.
- **Something only Pulsar has** (the theme engine, the glass, the `pulsar`
  command's own commands, the installer, the Agents app). This is what
  Pulsar owns. Keep it small.

"Rewrite it in Rust" applies to Pulsar's own programs. It is never a reason
to reimplement someone else's.

History: on 2026-12-04 an agent rewrote jq, awk, sed and grep as Rust
crates inside this repo. The jq copy had a quadratic bug that stalled the
Agents app's session list. The jq copy was removed the same day
(`serde_json` and `fancy-regex` replaced it).
