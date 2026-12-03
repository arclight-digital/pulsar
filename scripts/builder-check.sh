#!/usr/bin/env bash
# check.sh on a real builder, for a commit, before it reaches main. Not the
# routine: each check bills a full hour of a dedicated 8-core instance;
# scripts/root-check.sh is the gate. Run this only when Nick asks for a
# builder. A pass is recorded in .git/builder-checks.
#
#   scripts/builder-check.sh            check HEAD
#   scripts/builder-check.sh <commit>   check that commit
#
# Exit 0 passed, 1 failed, 2 could not run the check at all.
#
# rust/pulsar-gate's builder-check (src/builder_check.rs), which says the rest; scripts/pulsar-gate
# builds and runs it.
here=${BASH_SOURCE[0]%/*}
[ "${here}" != "${BASH_SOURCE[0]}" ] || here=.
exec "${here}/pulsar-gate" builder-check "$@"
