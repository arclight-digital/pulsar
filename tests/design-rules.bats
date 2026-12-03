#!/usr/bin/env bats
# Rules from DESIGN.md (pulsar-site's; see ./DESIGN.md) that a grep can
# hold, over every UI Pulsar ships: the apps in scripts/ and rust/ (their
# stylesheets are in their sources) and the stylesheets and theme templates
# in system_files*/.
#
# The bug: 594c9d98 (2026-11-26) marked the Agents app's "Your turn" row with
# a 3 px accent bar down its left edge (box-shadow: inset 3px 0 0
# @accent_color), though DESIGN.md already said: "Don't mark state with a
# coloured left border, an active-edge bar or a side stripe on an alert." A
# state is shown with a fill, a text color or a ring. A 1 px neutral line
# where two panels meet is a divider, not a state, and stays allowed.

setup() {
    REPO="${BATS_TEST_DIRNAME}/.."
}

fail() { echo "$*" >&2; return 1; }

@test "no UI draws a bar on a side edge: an inset side shadow or a left border, in the accent color or 2 px and wider" {
    cd "$REPO"
    run grep -rnIE '(inset -?[1-9][0-9.]*px 0 |border-(left|inline-start))[^;}]*accent' scripts rust/*/src system_files*
    [ "$status" -eq 1 ] || fail "accent edge bars: $output"
    run grep -rnIE 'inset -?([2-9]|[1-9][0-9])(\.[0-9]+)?px 0 |border-(left|inline-start)(-width)?: *([2-9]|[1-9][0-9])(\.[0-9]+)?px' scripts rust/*/src system_files*
    [ "$status" -eq 1 ] || fail "edge bars 2 px and wider: $output"
}
