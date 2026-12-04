#!/usr/bin/env bash
# Runs shellcheck on the pulsar CLI as the one program it is.
#
# cli/pulsar reads its parts from cli/lib. shellcheck reports only on the
# files it is given (a file it follows with -x is read for its definitions,
# never checked), and a part checked alone has every other part's globals
# "unassigned" and its own "unused". So the entry and its parts are joined in
# the order the entry reads them, checked as one file, and each finding is
# printed against the file and line it came from.
#
#   scripts/shellcheck-cli.sh [shellcheck options]
#
# Exit status is shellcheck's.
#
# rust/pulsar-gate's shellcheck-cli (src/shellcheck_cli.rs), which says the rest; scripts/pulsar-gate
# builds and runs it.
here=${BASH_SOURCE[0]%/*}
[ "${here}" != "${BASH_SOURCE[0]}" ] || here=.
exec "${here}/pulsar-gate" shellcheck-cli "$@"
