#!/usr/bin/env bash
# check.sh for one commit, in a container shaped like the nightly's builder,
# before that commit goes to main. This is the gate scripts/hooks/pre-push
# reads: a pass is "<sha> passed <date> root-check" in the common git dir's
# local-checks, and the commit's userland fingerprint a note on it
# (refs/notes/pulsar-userland).
#
#   scripts/root-check.sh            check HEAD
#   scripts/root-check.sh <commit>   check that commit
#
# Exit 0 passed, 1 failed, 2 could not run the check at all.
#
# rust/pulsar-gate's root-check (src/root_check.rs), which says the rest; scripts/pulsar-gate
# builds and runs it.
here=${BASH_SOURCE[0]%/*}
[ "${here}" != "${BASH_SOURCE[0]}" ] || here=.
exec "${here}/pulsar-gate" root-check "$@"
