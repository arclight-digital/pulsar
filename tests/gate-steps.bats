#!/usr/bin/env bats
# scripts/changed-steps and scripts/run-step: which build steps the gate runs
# for real, and how. (Their real run is the gate itself: root-check.sh on a
# commit; these hold the choosing to what it should be.)

# the folder run-step, changed-steps and pulsar-gate run from: the
# checkout's entries, which run rust/pulsar-gate (scripts/pulsar-gate)
GATE="${PULSAR_GATE_SCRIPTS:-${BATS_TEST_DIRNAME}/../scripts}"

setup() {
    R="${BATS_TEST_TMPDIR}/repo"
    mkdir -p "$R/scripts" "$R/system_files/usr/lib/systemd/system" "$R/system_files/usr/share/pulsar/things"
    cd "$R"
    git init -q
    printf '#!/bin/sh\necho key\n' > scripts/key.sh
    printf '[Unit]\n' > system_files/usr/lib/systemd/system/pulsar-thing.service
    printf 'a\n' > system_files/usr/share/pulsar/things/one.toml
    cat > Containerfile <<'EOF'
ARG FEDORA_VERSION=45
FROM quay.io/example/base:${FEDORA_VERSION}
ARG TOOL_VERSION=v1
RUN echo one
RUN --mount=type=bind,source=scripts/key.sh,target=/run/key.sh \
    sh /run/key.sh
RUN curl https://example.com/${TOOL_VERSION}/tool
COPY system_files/ /
RUN systemctl enable pulsar-thing.service
RUN ls /usr/share/pulsar/things/
RUN --mount=type=secret,id=token,target=/run/secrets/token \
    cat /run/secrets/token
EOF
    git add -A
    git -c user.name=t -c user.email=t@t commit -qm base
    BASE=$(git rev-parse HEAD)
}

steps() { "${GATE}/changed-steps" --repo "$R" --base "$BASE"; }
commit() { git -C "$R" add -A; git -C "$R" -c user.name=t -c user.email=t@t commit -qm change; }

@test "changed-steps: nothing changed, nothing to run" {
    run steps
    [ "$status" -eq 0 ] && [ -z "$output" ]
}

@test "changed-steps: a step's own text, a file it mounts, an ARG it uses" {
    sed -i 's/echo one/echo two/' Containerfile
    echo 'echo changed' >> scripts/key.sh
    sed -i 's/TOOL_VERSION=v1/TOOL_VERSION=v2/' Containerfile
    commit
    run steps
    [ "$status" -eq 0 ]
    [[ "$output" == *$'Containerfile\t4\tits text changed'* ]] || false
    [[ "$output" == *$'Containerfile\t5\tit mounts scripts/key.sh, which changed'* ]] || false
    [[ "$output" == *$'Containerfile\t7\tit uses ARG TOOL_VERSION, which changed'* ]] || false
    [ "$(wc -l <<<"$output")" -eq 3 ] || { echo "$output"; false; }
}

@test "changed-steps: a COPY'd file a later step names, by its name or a folder of it" {
    echo 'Description=x' >> system_files/usr/lib/systemd/system/pulsar-thing.service
    echo b >> system_files/usr/share/pulsar/things/one.toml
    commit
    run steps
    [[ "$output" == *$'Containerfile\t9\tit reads /usr/lib/systemd/system/pulsar-thing.service'* ]] || { echo "$output"; false; }
    [[ "$output" == *$'Containerfile\t10\tit reads /usr/share/pulsar/things/one.toml'* ]] || { echo "$output"; false; }
    # the steps before the COPY can't read what it puts there
    ! grep -qE $'^Containerfile\t(4|5|7)\t' <<<"$output"
}

@test "changed-steps: a changed step that needs a secret says so first" {
    sed -i 's|cat /run/secrets/token|cat /run/secrets/token; echo done|' Containerfile
    commit
    run steps
    [[ "$output" == *$'Containerfile\t11\tsecret; its text changed'* ]] || { echo "$output"; false; }
}

@test "changed-steps: a step run by pulsar-build changes with its own Rust file or the shared code, not another step's" {
    mkdir -p "$R/build/pulsar-build/src/steps"
    echo 'fn main() {}' > "$R/build/pulsar-build/src/main.rs"
    echo '// one' > "$R/build/pulsar-build/src/steps/os_release.rs"
    echo '// two' > "$R/build/pulsar-build/src/steps/other_step.rs"
    cat >> "$R/Containerfile" <<'EOF2'
RUN --mount=type=bind,from=pulsar-build,source=/out/pulsar-build,target=/run/pulsar-build \
    /run/pulsar-build step os-release
EOF2
    commit; BASE=$(git -C "$R" rev-parse HEAD)
    echo '// two, changed' > "$R/build/pulsar-build/src/steps/other_step.rs"; commit
    [ -z "$(steps)" ] || { steps; false; }
    BASE=$(git -C "$R" rev-parse HEAD)
    echo '// one, changed' > "$R/build/pulsar-build/src/steps/os_release.rs"; commit
    run steps
    [[ "$output" == *$'Containerfile\t13\t'*"pulsar-build step os-release, whose source changed"* ]] || { echo "$output"; false; }
    BASE=$(git -C "$R" rev-parse HEAD)
    echo 'fn main() { }' > "$R/build/pulsar-build/src/main.rs"; commit
    run steps
    [[ "$output" == *$'Containerfile\t13\t'*"build/pulsar-build/src/main.rs changed"* ]] || { echo "$output"; false; }
}

@test "changed-steps: a step run by pulsar-build changes with an ARG its source reads" {
    mkdir -p "$R/build/pulsar-build/src/steps"
    printf 'pub fn run() { let _ = arg("TOOL_VERSION"); }\n' > "$R/build/pulsar-build/src/steps/uses_tool.rs"
    printf 'pub fn run() {}\n' > "$R/build/pulsar-build/src/steps/no_args.rs"
    cat >> "$R/Containerfile" <<'EOF2'
RUN --mount=type=bind,from=pulsar-build,source=/out/pulsar-build,target=/run/pulsar-build \
    /run/pulsar-build step uses-tool
RUN --mount=type=bind,from=pulsar-build,source=/out/pulsar-build,target=/run/pulsar-build \
    /run/pulsar-build step no-args
EOF2
    commit; BASE=$(git -C "$R" rev-parse HEAD)
    sed -i 's/^ARG TOOL_VERSION=v1$/ARG TOOL_VERSION=v2/' "$R/Containerfile"; commit
    run steps
    [[ "$output" == *$'Containerfile\t13\t'*"reads ARG TOOL_VERSION, which changed"* ]] || { echo "$output"; false; }
    [[ "$output" != *$'Containerfile\t15\t'* ]] || { echo "$output"; false; }
}

@test "changed-steps: a build-tool stage's own RUN is never listed, only the image's steps" {
    { printf 'ARG FEDORA_VERSION=45\nFROM quay.io/example/base:${FEDORA_VERSION} AS tool\nRUN echo build the tool\n'; cat "$R/Containerfile"; } > "$R/Containerfile.new"
    mv "$R/Containerfile.new" "$R/Containerfile"; commit; BASE=$(git -C "$R" rev-parse HEAD)
    sed -i 's/^RUN echo build the tool$/RUN echo build the tool, changed/; s/^RUN echo one$/RUN echo one, changed/' "$R/Containerfile"; commit
    run steps
    [[ "$output" == *"its text changed"* ]] || { echo "$output"; false; }
    [[ "$output" != *$'Containerfile\t3\t'* ]] || { echo "$output"; false; }
    # a step mounting from the tool stage changes when the stage does
    cat >> "$R/Containerfile" <<'EOF2'
RUN --mount=type=bind,from=tool,source=/out/tool,target=/run/tool /run/tool
EOF2
    commit; BASE=$(git -C "$R" rev-parse HEAD)
    sed -i 's/^RUN echo build the tool, changed$/RUN echo build the tool, changed again/' "$R/Containerfile"; commit
    run steps
    [[ "$output" == *"mounts from stage tool, which changed"* ]] || { echo "$output"; false; }
}

@test "changed-steps: the base stage FROM \${BASE} resolves to is the image's too" {
    cat > "$R/Containerfile" <<'EOF2'
ARG FEDORA_VERSION=45
ARG BASE=base
FROM quay.io/example/tool:1 AS tool
RUN echo tool
FROM quay.io/example/base:${FEDORA_VERSION} AS base
RUN echo base step
FROM ${BASE}
RUN echo lower step
EOF2
    commit; BASE=$(git -C "$R" rev-parse HEAD)
    sed -i 's/^RUN echo base step$/RUN echo base step, changed/; s/^RUN echo tool$/RUN echo tool, changed/' "$R/Containerfile"; commit
    run steps
    [[ "$output" == *$'Containerfile\t6\t'* ]] || { echo "$output"; false; }
    [[ "$output" != *$'Containerfile\t4\t'* ]] || { echo "$output"; false; }
}

@test "changed-steps: a build stage's sources changing changes the steps that read what it installs, in their RUN or their pulsar-build source" {
    mkdir -p "$R/rust/tool/src" "$R/build/pulsar-build/src/steps"
    echo 'fn main() {}' > "$R/rust/tool/src/main.rs"
    printf 'const CHECK: &str = "/usr/libexec/pulsar/the-tool";\n' > "$R/build/pulsar-build/src/steps/uses_tool.rs"
    printf 'pub fn run() {}\n' > "$R/build/pulsar-build/src/steps/other.rs"
    cat > "$R/Containerfile" <<'EOF2'
ARG FEDORA_VERSION=45
FROM quay.io/example/rust@sha256:abc AS rust
COPY rust/ /src/
RUN cd /src && cargo build && install -D target/release/tool /out/usr/libexec/pulsar/the-tool
FROM scratch AS userland
COPY --from=rust /out/ /
FROM quay.io/example/base:${FEDORA_VERSION}
COPY --from=userland / /
RUN /usr/libexec/pulsar/the-tool --check
RUN --mount=type=bind,from=pulsar-build,source=/out/pulsar-build,target=/run/pulsar-build \
    /run/pulsar-build step uses-tool
RUN --mount=type=bind,from=pulsar-build,source=/out/pulsar-build,target=/run/pulsar-build \
    /run/pulsar-build step other
EOF2
    commit; BASE=$(git -C "$R" rev-parse HEAD)
    echo 'fn main() { }' > "$R/rust/tool/src/main.rs"; commit
    run steps
    [[ "$output" == *$'Containerfile\t9\t'*"reads /usr/libexec/pulsar/the-tool (the rust stage's sources changed)"* ]] || { echo "$output"; false; }
    [[ "$output" == *$'Containerfile\t10\t'*"reads /usr/libexec/pulsar/the-tool"* ]] || { echo "$output"; false; }
    [[ "$output" != *$'Containerfile\t12\t'* ]] || { echo "$output"; false; }
}

@test "changed-steps: a step that mounts a build-time tool from a stage reruns when the stage's sources change; pulsar-build's own sources don't rerun every step" {
    mkdir -p "$R/rust/tool/src" "$R/build/pulsar-build/src/steps"
    echo 'fn main() {}' > "$R/rust/tool/src/main.rs"
    printf 'pub fn run() {}\n' > "$R/build/pulsar-build/src/steps/other.rs"
    printf 'pub fn shared() {}\n' > "$R/build/pulsar-build/src/lib.rs"
    cat > "$R/Containerfile" <<'EOF2'
ARG FEDORA_VERSION=45
FROM quay.io/example/fedora:45 AS pulsar-build
COPY build/pulsar-build/ /src/
RUN cd /src && cargo build && install -D target/release/pulsar-build /out/pulsar-build
FROM quay.io/example/rust@sha256:abc AS rust
COPY rust/ /src/
RUN cd /src && cargo build && install -D target/release/tool /tools/tool
FROM quay.io/example/base:${FEDORA_VERSION}
RUN --mount=type=bind,from=rust,source=/tools/tool,target=/run/tool /run/tool
RUN --mount=type=bind,from=pulsar-build,source=/out/pulsar-build,target=/run/pulsar-build \
    /run/pulsar-build step other
EOF2
    commit; BASE=$(git -C "$R" rev-parse HEAD)
    echo 'fn main() { }' > "$R/rust/tool/src/main.rs"; commit
    run steps
    [[ "$output" == *$'Containerfile\t9\t'*"mounts from stage rust, whose sources changed"* ]] || { echo "$output"; false; }
    [[ "$output" != *$'Containerfile\t10\t'* ]] || { echo "$output"; false; }
    BASE=$(git -C "$R" rev-parse HEAD)
    printf 'pub fn shared() { }\n' > "$R/build/pulsar-build/src/main.rs"; commit
    run steps
    [[ "$output" != *"mounts from stage pulsar-build"* ]] || { echo "$output"; false; }
}

@test "run-step: a step that needs a secret is refused, and an --after that isn't an earlier RUN" {
    run "${GATE}/run-step" --repo "$R" Containerfile 11
    [ "$status" -ne 0 ] && [[ "$output" == *"needs the secret token"* ]] || { echo "$output"; false; }
    run "${GATE}/run-step" --repo "$R" Containerfile 10 --after 11
    [ "$status" -ne 0 ] && [[ "$output" == *"--after 11 is not a RUN instruction before line 10"* ]] || { echo "$output"; false; }
    run "${GATE}/run-step" --repo "$R" Containerfile 2
    [ "$status" -ne 0 ] && [[ "$output" == *"no RUN instruction"* ]] || { echo "$output"; false; }
}

@test "run-step: a secret the caller hands over is mounted where the step says, read-only; prep and check run around the step" {
    mkdir -p "${BATS_TEST_TMPDIR}/bin"
    printf '#!/bin/sh\nprintf "%%s\\n" "$@" > "%s/podman-args"\n' "${BATS_TEST_TMPDIR}" > "${BATS_TEST_TMPDIR}/bin/podman"
    chmod +x "${BATS_TEST_TMPDIR}/bin/podman"
    echo tok > "${BATS_TEST_TMPDIR}/tok"
    run "${GATE}/run-step" --repo "$R" Containerfile 11 --secret "token=/nonexistent"
    [ "$status" -ne 0 ] && [[ "$output" == *"give ID=FILE, an existing file"* ]] || { echo "$output"; false; }
    run "${GATE}/run-step" --repo "$R" Containerfile 11 --secret "other=${BATS_TEST_TMPDIR}/tok"
    [ "$status" -ne 0 ] && [[ "$output" == *"needs the secret token"* ]] || { echo "$output"; false; }
    PATH="${BATS_TEST_TMPDIR}/bin:$PATH" run "${GATE}/run-step" --repo "$R" Containerfile 11 \
        --secret "token=${BATS_TEST_TMPDIR}/tok" --pod p1 --volume /a:/b:ro --prep 'echo PREP' --check 'echo CHECK'
    [ "$status" -eq 0 ] || { echo "$output"; false; }
    args=$(cat "${BATS_TEST_TMPDIR}/podman-args")
    grep -qx -- "${BATS_TEST_TMPDIR}/tok:/run/secrets/token:ro" <<<"$args" || { echo "$args"; false; }
    grep -qx -- "p1" <<<"$args" && grep -qx -- "/a:/b:ro" <<<"$args" || { echo "$args"; false; }
    script=$(grep -A40 -x -- "-c" <<<"$args")
    [[ "$script" == *"echo PREP"*'/bin/sh -c "$2"'*"echo CHECK"* ]] || { echo "$script"; false; }
}

@test "run-step: a COPY --from a build stage, in a stage copied in whole, puts that stage's output, built from this commit, where the COPY says" {
    cat > "$R/Containerfile" <<'EOF2'
ARG FEDORA_VERSION=45
FROM quay.io/example/rust@sha256:abc AS rust
RUN install -D /dev/null /out/usr/libexec/pulsar/the-tool
FROM scratch AS userland
COPY --from=rust /out/ /
FROM quay.io/example/base:${FEDORA_VERSION}
COPY --from=userland / /
RUN /usr/libexec/pulsar/the-tool --check
EOF2
    mkdir -p "${BATS_TEST_TMPDIR}/bin"
    cat > "${BATS_TEST_TMPDIR}/bin/podman" <<EOF2
#!/bin/sh
echo "\$*" >> "${BATS_TEST_TMPDIR}/podman-calls"
case "\$1" in
    build) echo stage-image ;;
    create) echo stage-cid ;;
    cp) mkdir -p "\$3/usr/libexec/pulsar" && echo built > "\$3/usr/libexec/pulsar/the-tool" ;;
    run) printf '%s\\n' "\$@" > "${BATS_TEST_TMPDIR}/podman-run" ;;
esac
exit 0
EOF2
    chmod +x "${BATS_TEST_TMPDIR}/bin/podman"
    PATH="${BATS_TEST_TMPDIR}/bin:$PATH" run "${GATE}/run-step" --repo "$R" Containerfile 8
    [ "$status" -eq 0 ] || { echo "$output"; false; }
    calls=$(cat "${BATS_TEST_TMPDIR}/podman-calls")
    grep -q -- 'build --target rust ' <<<"$calls" || { echo "$calls"; false; }
    grep -q -- 'cp stage-cid:/out/ ' <<<"$calls" || { echo "$calls"; false; }
    args=$(cat "${BATS_TEST_TMPDIR}/podman-run")
    mount=$(grep -E ':/run-step-stage/[0-9]+:ro$' <<<"$args") || { echo "$args"; false; }
    [ "$(wc -l <<<"$mount")" = 1 ] || { echo "$args"; false; }
    # the folder mounted is the one the stage's /out/ was copied to
    host=${mount%%:*}
    grep -qxF "cp stage-cid:/out/ ${host}" <<<"$calls" || { echo "$calls / $mount"; false; }
    inside=${mount#*:}; inside=${inside%:ro}
    grep -qF "cp -a ${inside}/. /" <<<"$args" || { echo "$args"; false; }
}

@test "run-step reads a continued instruction the way the build does: joined, comments dropped" {
    cat > "$R/Containerfile.t" <<'EOF'
FROM x
RUN printf '%s\n' \
    # a comment inside
    one two | wc -l
EOF
    run "${GATE}/pulsar-gate" containerfile instructions "$R/Containerfile.t"
    [ "$status" -eq 0 ] && [ "${lines[1]}" = $'2\t'"RUN printf '%s\n'     one two | wc -l" ] || { echo "$output"; false; }
}

# A named stage (flatpak-fix) is built as itself; its output reaches the image
# only through a from= mount. 2026-12-01: the gate replayed the stage's build
# step in the published image and ran the step that mounts its output with
# nothing mounted.
stage_file() {
    cat > "$R/Containerfile.s" <<'EOF2'
ARG FEDORA_VERSION=45
FROM scratch AS userland
COPY scripts/key.sh /usr/bin/key
FROM quay.io/example/base:${FEDORA_VERSION} AS fix
RUN mkdir /out && echo built > /out/thing
FROM quay.io/example/base:${FEDORA_VERSION}
RUN --mount=type=bind,from=fix,source=/out,target=/run/fix \
    cat /run/fix/thing
EOF2
    mkdir -p "$R/bin"
    cat > "$R/bin/podman" <<'EOF2'
#!/bin/sh
echo "podman $*" >> "${PODMAN_LOG}"
[ "$1" = create ] && echo ctr1
exit 0
EOF2
    chmod +x "$R/bin/podman"
    export PODMAN_LOG="${BATS_TEST_TMPDIR}/podman.log"
}

@test "containerfile: named stages and the lines they hold" {
    stage_file
    run "${GATE}/pulsar-gate" containerfile named-stages "$R/Containerfile.s"
    [ "$status" -eq 0 ] && [ "$output" = "$(printf 'userland 2 3\nfix 4 5')" ] || { echo "$output"; false; }
    run "${GATE}/pulsar-gate" containerfile stage-at "$R/Containerfile.s" 5 7
    [ "$status" -eq 0 ] && [ "$output" = "$(printf 'fix\n-')" ] || { echo "$output"; false; }
}

@test "run-step: a from= mount gets what the stage builds, not nothing" {
    stage_file
    PATH="$R/bin:$PATH" run "${GATE}/run-step" --repo "$R" Containerfile.s 7
    [ "$status" -eq 0 ] || { echo "$output"; cat "$PODMAN_LOG"; false; }
    grep -q -- "^podman build --target fix " "$PODMAN_LOG" || { cat "$PODMAN_LOG"; false; }
    # copied to a path named for it (a folder or, for pulsar-build, one
    # file), and that path is what's mounted
    grep -qE -- "^podman cp ctr1:/out [^ ]*run-step-fix-[^ ]*/out$" "$PODMAN_LOG" || { cat "$PODMAN_LOG"; false; }
    grep -qE -- "^podman run .* -v [^ ]*run-step-fix-[^ ]*/out:/run/fix:ro " "$PODMAN_LOG" || { cat "$PODMAN_LOG"; false; }
}

@test "run-step: a step inside a named stage builds the stage and never runs in the image" {
    stage_file
    PATH="$R/bin:$PATH" run "${GATE}/run-step" --repo "$R" Containerfile.s 5
    [ "$status" -eq 0 ] && [[ "$output" == *"is in stage fix, which built"* ]] || { echo "$output"; false; }
    grep -q -- "^podman build --target fix " "$PODMAN_LOG" || { cat "$PODMAN_LOG"; false; }
    ! grep -q -- "^podman run " "$PODMAN_LOG" || { cat "$PODMAN_LOG"; false; }
    # and as an --after of a later step it is built, not replayed in the image
    : > "$PODMAN_LOG"
    PATH="$R/bin:$PATH" run "${GATE}/run-step" --repo "$R" Containerfile.s 7 --after 5
    [ "$status" -eq 0 ] || { echo "$output"; false; }
    run grep -c -- "mkdir /out" "$PODMAN_LOG"
    [ "$output" = 0 ] || { cat "$PODMAN_LOG"; false; }
}

@test "run-step: a step in the stage the image is built FROM (\${BASE} = base) runs in the image, never as a stage build" {
    stage_file
    cat > "$R/Containerfile.b" <<'EOF2'
ARG FEDORA_VERSION=45
ARG BASE=base
FROM quay.io/example/base:${FEDORA_VERSION} AS base
RUN echo base step
FROM ${BASE}
RUN echo lower step
EOF2
    PATH="$R/bin:$PATH" run "${GATE}/run-step" --repo "$R" Containerfile.b 4
    [ "$status" -eq 0 ] || { echo "$output"; cat "$PODMAN_LOG"; false; }
    ! grep -q -- "^podman build " "$PODMAN_LOG" || { cat "$PODMAN_LOG"; false; }
    grep -q -- "^podman run " "$PODMAN_LOG" || { cat "$PODMAN_LOG"; false; }
    : > "$PODMAN_LOG"
    PATH="$R/bin:$PATH" run "${GATE}/run-step" --repo "$R" Containerfile.b 6 --after 4
    [ "$status" -eq 0 ] || { echo "$output"; false; }
    ! grep -q -- "^podman build " "$PODMAN_LOG" || { cat "$PODMAN_LOG"; false; }
}

@test "run-step: two chained steps that mount the same stage output share one mount" {
    stage_file
    printf '%s\n' 'RUN --mount=type=bind,from=fix,source=/out,target=/run/fix \' '    test -s /run/fix/thing' >> "$R/Containerfile.s"
    PATH="$R/bin:$PATH" run "${GATE}/run-step" --repo "$R" Containerfile.s 9 --after 7
    [ "$status" -eq 0 ] || { echo "$output"; false; }
    run sh -c "grep '^podman run ' '$PODMAN_LOG' | grep -o ':/run/fix:ro' | wc -l"
    [ "$output" = 1 ] || { cat "$PODMAN_LOG"; false; }
    run grep -c -- "^podman cp " "$PODMAN_LOG"
    [ "$output" = 1 ] || { cat "$PODMAN_LOG"; false; }
}

@test "containerfile: the base stage's steps are the image's (assemble runs them first); a build tool stage's are not" {
    cat > "$R/Containerfile.c" <<'EOF2'
ARG BASE=base
FROM quay.io/example/tool:1 AS flatpak-fix
RUN echo tool
FROM quay.io/example/base:45 AS base
RUN echo base step
FROM ${BASE}
RUN echo lower step
EOF2
    run "${GATE}/pulsar-gate" containerfile in-image-chain "$R/Containerfile.c" 3 5 7
    [ "$status" -eq 0 ] && [ "$output" = "$(printf 'false\ntrue\ntrue')" ] || { echo "$output"; false; }
}

# Tests leave Python bytecode in the tree (a script's __pycache__); the build
# must never copy it, or every machine's image differs and the nightly's
# userland is not the gate's.
@test "the build context leaves out Python bytecode" {
    grep -qx '\*\*/__pycache__' "${BATS_TEST_DIRNAME}/../.containerignore"
    grep -qx '\*\*/\*.pyc' "${BATS_TEST_DIRNAME}/../.containerignore"
}

# scripts/pulsar-gate: the build each script runs is made once per set of
# sources, in the toolchain the Containerfile pins, and found after that
# with no podman at all (these tests run the scripts with podman stand-ins).
# A build says nothing on stdout: root-check reads changed-steps' answer
# there, and the nightly the fingerprint.
@test "pulsar-gate: a build is made with podman when its sources have none, found without podman after, and quiet on stdout" {
    # scripts/pulsar-gate is a link to scripts/launch, which starts
    # rust/pulsar-launch: the release programs' build of it here, so the
    # only podman run is the gate's own build
    [ -x "${PULSAR_RUST_BIN:-}/pulsar-launch" ] \
        || skip "needs the release programs: PULSAR_RUST_BIN=\$(scripts/release-programs)"
    local c="${BATS_TEST_TMPDIR}/checkout" real
    mkdir -p "$c/scripts" "$c/rust/pulsar-gate/src" "$c/rust/.cargo" "$c/bin" "$c/nopodman"
    cp "${BATS_TEST_DIRNAME}/../scripts/pulsar-gate" "$c/scripts/"
    printf 'FROM example.invalid/toolchain@sha256:1 AS rust\nFROM example.invalid/other AS rust2\n' > "$c/Containerfile"
    printf '[workspace]\n' > "$c/rust/Cargo.toml"
    : > "$c/rust/Cargo.lock"
    : > "$c/rust/.cargo/config.toml"
    printf '[package]\n' > "$c/rust/pulsar-gate/Cargo.toml"
    printf 'fn main() {}\n' > "$c/rust/pulsar-gate/src/main.rs"
    # podman: the build, written down; what it builds prints how it was run
    cat > "$c/bin/podman" <<'EOF2'
#!/bin/sh
echo "podman $*" >> "${PODMAN_LOG}"
for a; do case "$a" in CARGO_TARGET_DIR=*) d=${a#*=} ;; esac; done
mkdir -p "$d/release"
printf '#!/bin/sh\necho "ran $*"; echo "in $PULSAR_GATE_REPO"\n' > "$d/release/pulsar-gate"
chmod +x "$d/release/pulsar-gate"
echo "cargo's own words"
EOF2
    printf '#!/bin/sh\necho "podman: not here" >&2\nexit 125\n' > "$c/nopodman/podman"
    chmod +x "$c/bin/podman" "$c/nopodman/podman"
    export PODMAN_LOG="${BATS_TEST_TMPDIR}/podman.log"
    real=$(cd -P "$c" && pwd)

    PATH="$c/bin:$PATH" run bash -c '"$1" run-step --help 2>/dev/null' _ "$c/scripts/pulsar-gate"
    [ "$status" -eq 0 ] && [ "$output" = "$(printf 'ran run-step --help\nin %s' "$real")" ] || { echo "$output"; false; }
    [ "$(grep -c . "$PODMAN_LOG")" = 1 ] || { cat "$PODMAN_LOG"; false; }
    grep -qxF "podman run --rm --network none --ulimit core=0 --security-opt label=disable -v $real:$real:ro -v $real/rust/target:$real/rust/target -e CARGO_HOME=/tmp/cargo -e CARGO_TARGET_DIR=$real/rust/target/pulsar-gate/build -w $real/rust example.invalid/toolchain@sha256:1 cargo build --offline --locked --release --quiet -p pulsar-gate" "$PODMAN_LOG" \
        || { cat "$PODMAN_LOG"; false; }

    # found again, with a podman that refuses; the bash scripts' checkout is
    # their logical path, as `cd .. && pwd` gave it
    PATH="$c/nopodman:$PATH" run "$c/scripts/pulsar-gate" check
    [ "$status" -eq 0 ] && [ "$output" = "$(printf 'ran check\nin %s' "$c")" ] || { echo "$output"; false; }

    # a change to what it is built from: built again, and the old build gone
    local old
    old=$(ls "$c/rust/target/pulsar-gate" | grep -v '^build$')
    printf 'fn main() { }\n' > "$c/rust/pulsar-gate/src/main.rs"
    PATH="$c/bin:$PATH" run bash -c '"$1" changed-steps 2>/dev/null' _ "$c/scripts/pulsar-gate"
    [ "$status" -eq 0 ] && [ "${lines[0]}" = "ran changed-steps" ] || { echo "$output"; false; }
    [ "$(grep -c . "$PODMAN_LOG")" = 2 ] || { cat "$PODMAN_LOG"; false; }
    [ ! -e "$c/rust/target/pulsar-gate/$old" ] && [ "$(ls "$c/rust/target/pulsar-gate" | grep -vc '^build$')" = 1 ] \
        || { ls "$c/rust/target/pulsar-gate"; false; }

    # a build failing stops there, with status 2
    printf '#!/bin/sh\nexit 1\n' > "$c/bin/podman"
    printf 'fn main() {  }\n' > "$c/rust/pulsar-gate/src/main.rs"
    PATH="$c/bin:$PATH" run "$c/scripts/pulsar-gate" run-step
    [ "$status" -eq 2 ] && [ "$output" = "pulsar-gate: rust/pulsar-gate did not build (above)" ] || { echo "$output"; false; }

    # PULSAR_GATE_BIN: that program, no build
    printf '#!/bin/sh\necho "given $*"\n' > "$c/given"
    chmod +x "$c/given"
    PULSAR_GATE_BIN="$c/given" PATH="$c/nopodman:$PATH" run "$c/scripts/pulsar-gate" assemble --no-boot
    [ "$status" -eq 0 ] && [ "$output" = "given assemble --no-boot" ] || { echo "$output"; false; }
}

# scripts/launch: the one file a fresh clone runs with nothing built. Every
# entry is a link to it; it builds rust/pulsar-launch with podman when there
# is no build for its sources, finds it after that with no podman, and runs
# it with the entry's path first.
@test "launch: pulsar-launch is built with podman once, found without podman after, and given the entry's path" {
    local c="${BATS_TEST_TMPDIR}/fresh" real
    mkdir -p "$c/scripts" "$c/rust/pulsar-launch/src" "$c/rust/.cargo" "$c/bin" "$c/nopodman"
    cp "${BATS_TEST_DIRNAME}/../scripts/launch" "$c/scripts/"
    ln -s launch "$c/scripts/nightly.sh"
    printf 'FROM example.invalid/toolchain@sha256:1 AS rust\n' > "$c/Containerfile"
    printf '[workspace]\n' > "$c/rust/Cargo.toml"
    : > "$c/rust/Cargo.lock"
    printf 'fn main() {}\n' > "$c/rust/pulsar-launch/src/main.rs"
    cat > "$c/bin/podman" <<'EOF2'
#!/bin/sh
echo "podman $*" >> "${PODMAN_LOG}"
for a; do case "$a" in CARGO_TARGET_DIR=*) d=${a#*=} ;; esac; done
mkdir -p "$d/release"
printf '#!/bin/sh\necho "launched $*"\n' > "$d/release/pulsar-launch"
chmod +x "$d/release/pulsar-launch"
echo "cargo's own words"
EOF2
    printf '#!/bin/sh\necho "podman: not here" >&2\nexit 125\n' > "$c/nopodman/podman"
    chmod +x "$c/bin/podman" "$c/nopodman/podman"
    export PODMAN_LOG="${BATS_TEST_TMPDIR}/podman.log"
    real=$(cd -P "$c" && pwd)

    PATH="$c/bin:$PATH" run env -u PULSAR_RUST_BIN -u PULSAR_LAUNCH_BIN bash -c '"$1" --check "a b" 2>/dev/null' _ "$c/scripts/nightly.sh"
    [ "$status" -eq 0 ] && [ "$output" = "launched $c/scripts/nightly.sh --check a b" ] || { echo "$output"; false; }
    [ "$(grep -c . "$PODMAN_LOG")" = 1 ] || { cat "$PODMAN_LOG"; false; }
    grep -qxF "podman run --rm --network none --ulimit core=0 --security-opt label=disable -v $real:$real:ro -v $real/rust/target:$real/rust/target -e CARGO_HOME=/tmp/cargo -e CARGO_TARGET_DIR=$real/rust/target/pulsar-launch/build -w $real/rust example.invalid/toolchain@sha256:1 cargo build --offline --locked --release --quiet -p pulsar-launch" "$PODMAN_LOG" \
        || { cat "$PODMAN_LOG"; false; }

    # found again, with a podman that refuses
    PATH="$c/nopodman:$PATH" run env -u PULSAR_RUST_BIN -u PULSAR_LAUNCH_BIN "$c/scripts/nightly.sh" --promote
    [ "$status" -eq 0 ] && [ "$output" = "launched $c/scripts/nightly.sh --promote" ] || { echo "$output"; false; }

    # a failed build: status 2, and why
    printf 'fn main() { }\n' > "$c/rust/pulsar-launch/src/main.rs"
    printf '#!/bin/sh\nexit 1\n' > "$c/bin/podman"
    PATH="$c/bin:$PATH" run env -u PULSAR_RUST_BIN -u PULSAR_LAUNCH_BIN "$c/scripts/nightly.sh"
    [ "$status" -eq 2 ] && [ "$output" = "launch: rust/pulsar-launch did not build (above)" ] || { echo "$output"; false; }

    # PULSAR_LAUNCH_BIN, then the release programs' own: those, no build
    printf '#!/bin/sh\necho "given $*"\n' > "$c/given"
    mkdir -p "$c/programs"
    printf '#!/bin/sh\necho "from the programs $*"\n' > "$c/programs/pulsar-launch"
    chmod +x "$c/given" "$c/programs/pulsar-launch"
    PULSAR_LAUNCH_BIN="$c/given" PATH="$c/nopodman:$PATH" run "$c/scripts/nightly.sh" x
    [ "$status" -eq 0 ] && [ "$output" = "given $c/scripts/nightly.sh x" ] || { echo "$output"; false; }
    PULSAR_RUST_BIN="$c/programs" PATH="$c/nopodman:$PATH" run env -u PULSAR_LAUNCH_BIN "$c/scripts/nightly.sh" y
    [ "$status" -eq 0 ] && [ "$output" = "from the programs $c/scripts/nightly.sh y" ] || { echo "$output"; false; }
}
