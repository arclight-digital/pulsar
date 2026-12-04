#!/usr/bin/env bash
# Syntax-check the shell inside every RUN instruction of a Containerfile.
#
# A Containerfile's line continuations are stripped by the image builder's
# parser, which knows nothing about shell quoting. So a RUN whose command
# spans lines inside a quoted string ends at the first line without a trailing
# backslash, and the shell receives a fragment with an unterminated quote:
#
#     RUN jq -n '{a:1,          <- instruction ends here
#         b:2}' > out.json      <- never reaches the shell
#
# That is not visible by reading the file -- the block looks well-formed --
# and it costs a full image build to discover. This joins continuations the
# same way the builder does and hands each RUN body to `bash -n`, which is
# a second rather than nine minutes.
#
# Usage: lint-containerfile.sh Containerfile [Containerfile.nvidia ...]
#
# rust/pulsar-gate's lint-containerfile (src/lint_containerfile.rs), which says the rest; scripts/pulsar-gate
# builds and runs it.
here=${BASH_SOURCE[0]%/*}
[ "${here}" != "${BASH_SOURCE[0]}" ] || here=.
exec "${here}/pulsar-gate" lint-containerfile "$@"
