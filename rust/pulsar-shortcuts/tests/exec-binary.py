#!/usr/bin/python3
"""Runs the Rust pulsar-shortcuts where tests/desktop-commands.bats runs the
original as `python3 "$SHORTCUTS"`: PULSAR_SHORTCUTS=<this file> bats
tests/desktop-commands.bats. It execs the binary in place, so the pid, the
environment and the standard streams are the binary's own.
PULSAR_SHORTCUTS_BIN names another build; the default is
rust/target/release/pulsar-shortcuts."""
import os
import sys

here = os.path.dirname(os.path.abspath(__file__))
binary = os.environ.get("PULSAR_SHORTCUTS_BIN") or os.path.join(here, "..", "..", "target", "release", "pulsar-shortcuts")
os.execv(binary, [binary, *sys.argv[1:]])
