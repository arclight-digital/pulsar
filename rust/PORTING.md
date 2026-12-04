# Porting a program to Rust

Pulsar's own programs are being rewritten in Rust, one at a time. Each port
replaces a shell or Python original and has to behave exactly as it does.
This file is the contract for a port. The first two finished ports,
`check-scx-btf` and `gamemode-group`, are the worked examples.

## What a port is

- One crate per program, `rust/<name>/`, already listed in the workspace.
  The binary keeps the original's name, without `.sh`.
- Identical behavior: the same arguments and flags, exit codes, stdout and
  stderr lines, files read and written (paths, modes, contents), external
  commands run by the same names with the same arguments, and the same
  `PULSAR_*` and other environment overrides. The tests swap in stand-ins
  for external commands through `PATH`, so a port that calls a library
  instead of the command a test stubs is a different program.
- The original's user-facing text, unchanged, word for word.
- Comments say what the code does and why, like the original's, and the
  crate's top comment ends `(Port of <original path>; ...)`.

## Crates

The standard library and the crates Fedora packages, from the pinned
toolchain image (`rust/toolchain/Containerfile`, about 90 crates in
`/usr/share/cargo/registry`, including gtk4, libadwaita, vte4, glib, gio,
serde, serde_json, toml, regex, libc, nix, rustix and clap). Nothing from
crates.io: builds are offline. If a port needs a crate the image lacks, say
so in the report rather than working around it.

## Building and testing

Build in the pinned toolchain, from `rust/`:

    podman run --rm --security-opt label=disable -e CARGO_HOME=/tmp/cargo \
      -v "$PWD/rust:/src" -w /src ghcr.io/arclight-digital/pulsar-rust@<digest in the Containerfile> \
      sh -c 'cargo build --offline --release && cargo test --offline'

The binary is then at `rust/target/release/<name>`.

1. **Parity:** the repository's tests of the original pass against the
   binary. They are Rust now, in `rust/pulsar-tests/tests/<file>.rs` (ported
   from the bats files in 2026-12), and each names the program it runs by a
   variable, `PULSAR_<NAME>`, as the bats files did. Build them with
   `scripts/rust-tests`, which prints the folder of test programs, and run
   one against the binary:
   `PULSAR_TESTS_REPO=$PWD PULSAR_<NAME>=$PWD/rust/target/release/<name> <folder>/<file>`.
   Every case passes. The exceptions are cases that grep the original's
   source text: list each one and say what it checks.
2. **The crate's own tests:** port the cases into `rust/<name>/tests/`
   (integration tests that run the binary, with stand-in commands in a temp
   PATH folder). They run in every image build. The pulsar-tests programs
   can't: they read the whole checkout, and the image build has `rust/`
   alone, so check and root-check run them instead.
3. **Mutants:** break three things the tests should catch (an exit code, a
   check, a written path) one at a time. The crate's tests must fail each
   time.

A pulsar-tests case that can't run where it is (a tool the host lacks, a
check only root can make) calls `pulsar_tests::skip(why)` and returns. libtest
counts it passed, so `skip()` also prints a line the gates read
(`pulsar-tests skip <case>: <why>`): root-check fails a row that skips, as it
failed a bats file that did.

Tests touch nothing outside their temp folders: no real systemd, no real
flatpak, no host services, no network.

**A test or probe can never reach a real system tool.** Its PATH is the
stand-in folder and, if it needs harmless tools, a folder of links to
exactly those, never `/usr/bin` or `/bin`. A
case that removes a stand-in must then get "command not found", not the
host's program. On 2026-12-02 a probe that left `/usr/bin` on the PATH ran
gl-nvidia.sh against the host's real system Flatpak installation and
replaced the NVIDIA GL extensions of the machine it ran on. An original
that manages flatpak, rpm-ostree, systemctl, usermod or the like is only
ever run with stand-ins, or inside a throwaway container.

**Nothing a test or probe runs may dump core.** A rootless container shares
the host's `core_pattern`, so a crash inside it lands in the host's
systemd-coredump and the user's crash notices. Run every child with
`RLIMIT_CORE` at 0 (`ulimit -c 0` in a shell, `setrlimit` in a `pre_exec`),
and test that a signal is ignored by checking the run finishes, not by
sending a core-dumping signal (QUIT, SEGV, ABRT) to a build that might not
ignore it.
`RLIMIT_CORE` 0 stops the core file, not the record: systemd-coredump
still logs every crash and the user's crash watcher still reports it. So a
test or fixture that can crash without its environment (anything that
loads GTK, needs a display or a bus) runs only with that environment
(a private headless mutter and bus, as the GTK tests do), never bare in a
container. On 2026-12-02 a fixture that loads GTK, run with no display,
crashed 15 times.

## What a port does not do

- Edit anything outside `rust/<name>/` and the one override line in the
  original's test file. The Containerfile, units, the workspace `Cargo.toml`,
  `Cargo.lock` and the switch-over (removing the original, pointing callers
  at the binary) are done separately, after review.
- Push, or touch main.
