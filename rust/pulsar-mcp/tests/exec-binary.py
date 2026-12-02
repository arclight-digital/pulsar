#!/usr/bin/python3
"""Runs the Rust pulsar-mcp where tests/mcp.bats starts the server as
`python3 "$MCP"`: PULSAR_MCP=<this file> bats tests/mcp.bats. It execs the
binary in place, so the pid, the parent, stdin and the signal dispositions
the test set up are the binary's own. PULSAR_MCP_BIN names another build;
the default is rust/target/release/pulsar-mcp."""
import os
import sys

here = os.path.dirname(os.path.abspath(__file__))
binary = os.environ.get("PULSAR_MCP_BIN") or os.path.join(here, "..", "..", "target", "release", "pulsar-mcp")
os.execv(binary, [binary, *sys.argv[1:]])
