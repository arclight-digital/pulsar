#!/usr/bin/env bats
# scripts/changed-steps and scripts/run-step: which build steps the gate runs
# for real, and how. (Their real run is the gate itself: root-check.sh on a
# commit; these hold the choosing to what it should be.)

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

steps() { "${BATS_TEST_DIRNAME}/../scripts/changed-steps" --repo "$R" --base "$BASE"; }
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

@test "run-step: a step that needs a secret is refused, and an --after that isn't an earlier RUN" {
    run "${BATS_TEST_DIRNAME}/../scripts/run-step" --repo "$R" Containerfile 11
    [ "$status" -ne 0 ] && [[ "$output" == *"needs the secret token"* ]] || { echo "$output"; false; }
    run "${BATS_TEST_DIRNAME}/../scripts/run-step" --repo "$R" Containerfile 10 --after 11
    [ "$status" -ne 0 ] && [[ "$output" == *"--after 11 is not a RUN instruction before line 10"* ]] || { echo "$output"; false; }
    run "${BATS_TEST_DIRNAME}/../scripts/run-step" --repo "$R" Containerfile 2
    [ "$status" -ne 0 ] && [[ "$output" == *"no RUN instruction"* ]] || { echo "$output"; false; }
}

@test "run-step reads a continued instruction the way the build does: joined, comments dropped" {
    cat > "$R/Containerfile.t" <<'EOF'
FROM x
RUN printf '%s\n' \
    # a comment inside
    one two | wc -l
EOF
    run python3 - "$R/Containerfile.t" "${BATS_TEST_DIRNAME}/../scripts" <<'PY'
import sys
sys.path.insert(0, sys.argv[2])
import containerfile
print([t for _, t in containerfile.instructions(sys.argv[1])][1])
PY
    [ "$output" = "RUN printf '%s\n'     one two | wc -l" ] || { echo "$output"; false; }
}

# Tests leave Python bytecode in the tree (cli/lib/__pycache__); the build
# must never copy it, or every machine's image differs and the nightly's
# userland is not the gate's.
@test "the build context leaves out Python bytecode" {
    grep -qx '\*\*/__pycache__' "${BATS_TEST_DIRNAME}/../.containerignore"
    grep -qx '\*\*/\*.pyc' "${BATS_TEST_DIRNAME}/../.containerignore"
}
