# Render environment for assets/shaders/pulsar.frag (scripts/shader-preview.sh).
#
# The Rust toolchain the Containerfile's rust stage pins, by the same digest
# (tests/lint-containerfile.bats holds the two equal). It has Mesa's llvmpipe
# (mesa-libEGL, mesa-dri-drivers), so the render needs no GPU and comes out
# the same on a laptop and on a builder, and it has cargo and the crates,
# which build this checkout's render-wallpapers (rust/pulsar-theme) into
# rust/target/shader-render on the first run, offline, and again only when
# its source changes. So an edit to the shader or to the renderer shows on
# the next run; --rebuild is for a move of the toolchain pin.
FROM ghcr.io/arclight-digital/pulsar-rust@sha256:86488e1c1a3ccb738b9ae0149ccf2faa5ca336d74f2deff3f2de0c1b093e4b4a
ENV PULSAR_CHECKOUT=/repo CARGO_HOME=/tmp/cargo CARGO_TARGET_DIR=/repo/rust/target/shader-render
# in rust/, where cargo finds rust/.cargo/config.toml (the toolchain's crates)
WORKDIR /repo/rust
ENTRYPOINT ["cargo", "run", "--offline", "--locked", "--release", "-p", "pulsar-theme", "--bin", "render-wallpapers", "--"]
