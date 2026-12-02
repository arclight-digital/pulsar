# What the image build does, for tests that check it, read from where it is
# done: build/pulsar-build's steps (finish.rs enables the units, cli.rs makes
# Pulsar's helpers executable and writes the manifest). Load with
# `load image-steps`.
PB_STEPS="${BATS_TEST_DIRNAME}/../build/pulsar-build/src/steps"

# the units the finish step enables: system-wide, and --global for every user
image_system_units() { awk '/^const SYSTEM: /,/^\];/' "${PB_STEPS}/finish.rs" | grep -oE 'u\("[^"]+"' | cut -d'"' -f2; }
image_global_units() { awk '/^const USER: /,/^\];/' "${PB_STEPS}/finish.rs" | grep -oE 'u\("[^"]+"' | cut -d'"' -f2; }
image_enables_system() { image_system_units | grep -qx -- "$1"; }
image_enables_global() { image_global_units | grep -qx -- "$1"; }
# a file a step chmods 0755: the cli step's helpers, the theme step's apps
image_makes_executable() {
    { awk '/^const EXECUTABLES: /,/^\];/' "${PB_STEPS}/cli.rs"; awk '/^const APPS: /,/^\];/' "${PB_STEPS}/theme.rs"; } \
        | grep -qF "\"$1\","
}
# a program of rust/ the image ships: the rust stage's loop installs it at
# /usr/libexec/pulsar/<name> (0755), and userland takes the rust stage's /out
# shellcheck disable=SC2016 # the Containerfile's own ${p}, literally
image_installs_rust() {
    local cf="${BATS_TEST_DIRNAME}/../Containerfile"
    grep -qE "^    for p in (.* )?$1( .*)?; do" "$cf" &&
        grep -qF 'install -D -m 0755 "target/release/${p}" "/out/usr/libexec/pulsar/${p}"' "$cf" &&
        grep -qx 'COPY --from=rust /out/ /' "$cf"
}
# a unit the finish step requires to be in its preset (`true` beside it)
image_preset_checked() { awk '/^const (SYSTEM|USER): /,/^\];/' "${PB_STEPS}/finish.rs" | grep -qF "u(\"$1\", true)"; }
