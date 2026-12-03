#!/usr/bin/env bats
# What the installer app (scripts/pulsar-installer) makes of its backend's
# events: the notes its pages show, the method page's refusal, and what the
# failure page says about the disk.
#
# The backend is rust/pulsar-install-system, which runs only as root. The
# events here are its own, recorded in
# rust/pulsar-install-system/tests/fixtures/app-events/ from runs with every
# disk command stubbed (a Fedora-family Linux beside, Ubuntu and Windows on
# the ESP, a disk tool that refuses or fails, a clean-up that can't finish,
# bootc failing). The crate's test
# the_events_the_apps_pages_are_tested_on_are_the_ones_this_program_writes
# fails when the program's events stop matching them. Everything else this
# file tested of the backend is the crate's tests now, under the same names
# (rust/pulsar-install-system/src/tests.rs), and the disk tool's cases are
# rust/pulsar-install-disk/tests/install_disk.rs.

EVENTS="${BATS_TEST_DIRNAME}/../rust/pulsar-install-system/tests/fixtures/app-events"

# notes_say STAGE RUN: the app's startup notes from the backend's STAGE event
# in that run's events
notes_say() {
    python3 - "${BATS_TEST_DIRNAME}/../scripts/pulsar-installer" "$1" "${EVENTS}/$2.jsonl" <<'PY'
import importlib.machinery as M, importlib.util as U, json, sys
l = M.SourceFileLoader("a", sys.argv[1]); a = U.module_from_spec(U.spec_from_loader("a", l)); l.exec_module(a)
ev = next(e for e in map(json.loads, open(sys.argv[3]).read().splitlines()) if e.get("stage") == sys.argv[2])
print("\n".join(a.startup_notes(ev)))
PY
}

@test "the app's pages say what the backend found and made: a menu entry, no entry, or the computer's boot menu" {
    [ "$(notes_say plan fedora-plan)" = "To start Fedora Linux 42 (Workstation Edition), choose it in the startup menu." ]
    [ "$(notes_say "done" fedora-done)" = "To start Fedora Linux 42 (Workstation Edition), choose it in the startup menu." ]
    # refused: the method page's sentence, from the backend's own reason
    [ "$(python3 - "${BATS_TEST_DIRNAME}/../scripts/pulsar-installer" "${EVENTS}/fedora-no-grub-plan.jsonl" <<'PY'
import importlib.machinery as M, importlib.util as U, json, sys
l = M.SourceFileLoader("a", sys.argv[1]); a = U.module_from_spec(U.spec_from_loader("a", l)); l.exec_module(a)
print(a.alongside_refusal([json.loads(x) for x in open(sys.argv[2]).read().splitlines()]))
PY
)" = "The other Linux's startup files couldn't be found, so installing beside it would leave it unable to start." ]
    [ "$(notes_say "done" ubuntu-windows-done)" = "$(printf '%s\n' "To start Windows, choose it in the startup menu." \
        "To start Ubuntu, choose it in the computer's own boot menu. The key that opens it depends on the computer's maker.")" ]
}

# page_says MODE RUN: the failure page's sentence about the disk, as the
# installer app words it from that run's events
page_says() {
    python3 - "${BATS_TEST_DIRNAME}/../scripts/pulsar-installer" "$1" "${EVENTS}/$2.jsonl" <<'PY'
import importlib.machinery as M, importlib.util as U, json, sys
l = M.SourceFileLoader("a", sys.argv[1]); a = U.module_from_spec(U.spec_from_loader("a", l)); l.exec_module(a)
events = [json.loads(line) for line in open(sys.argv[3]).read().splitlines() if line.strip()]
print(a.failure_state(sys.argv[2], a.disk_state(events)))
PY
}

@test "the failure page says what the backend knows: nothing changed, unknown, erased, or what is left" {
    [ "$(page_says alongside alongside-refused)" = "Nothing on the disk was changed." ]
    [ "$(page_says erase erase-refused)" = "Nothing on the disk was changed." ]
    # the disk tool died (1) or failed while writing (3)
    for run in erase-disk-tool-died erase-disk-tool-failed; do
        [ "$(page_says erase "$run")" = "The disk may have been erased. What is on it now is unknown." ]
    done
    [ "$(page_says erase erase-left)" = "The disk was erased, and Pulsar's new partitions may still be on it." ]
    [ "$(page_says alongside alongside-left)" = "Pulsar's new partitions may still be on the disk. The disk's other partitions weren't changed." ]
    [ "$(page_says alongside alongside-bootc-failed)" = "Pulsar's new partitions were removed. The startup files (EFI) partition may still have Pulsar's boot files in it. The other partitions weren't changed." ]
}
