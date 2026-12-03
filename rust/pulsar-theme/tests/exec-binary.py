#!/usr/bin/python3
"""Runs the Rust pulsar-theme where tests/theme.bats (and tests/welcome.bats)
run the original as `python3 "$ENGINE"`: PULSAR_THEME=<this file> bats
tests/theme.bats. It execs the binary in place, so the pid, the environment
and the standard streams are the binary's own. PULSAR_THEME_BIN names another
build; the default is rust/target/release/pulsar-theme."""
import os
import sys

here = os.path.dirname(os.path.abspath(__file__))
binary = os.environ.get("PULSAR_THEME_BIN") or os.path.join(here, "..", "..", "target", "release", "pulsar-theme")
os.execv(binary, [binary, *sys.argv[1:]])
