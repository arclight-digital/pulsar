#!/usr/bin/python3
"""Runs the Rust pulsar-screen where tests/desktop-commands.bats runs the
original as `python3 "$SCREEN"`: PULSAR_SCREEN=<this file> bats
tests/desktop-commands.bats. It execs the binary in place, so the pid, the
environment and the standard streams are the binary's own.
PULSAR_SCREEN_BIN names another build; the default is
rust/target/release/pulsar-screen."""
import os
import sys

here = os.path.dirname(os.path.abspath(__file__))
binary = os.environ.get("PULSAR_SCREEN_BIN") or os.path.join(here, "..", "..", "target", "release", "pulsar-screen")
os.execv(binary, [binary, *sys.argv[1:]])
