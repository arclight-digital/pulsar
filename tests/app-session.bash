# What a test needs to run one of Pulsar's GTK apps as a program: a session
# bus of its own, with nothing on it started on demand (no portal, no
# service of the image's), and the environment the app gets, which holds the
# display the test has and nothing else of the caller's. Load with
# `load app-session`; call app_bus_end in teardown.
#
# root-check.sh's gtk lines give bats a headless display but no session bus
# (the compositor has its own), and an app with none can't find the copy of
# itself already running.

# app_bus: start the bus; its address in APP_BUS, its pid in APP_BUS_PID
app_bus() {
    local conf="${BATS_TEST_TMPDIR}/bus.conf" out
    cat > "$conf" <<EOF
<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:dir=${BATS_TEST_TMPDIR}</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
EOF
    out=$(dbus-daemon --config-file="$conf" --fork --print-address=1 --print-pid=1) || return 1
    APP_BUS=$(sed -n 1p <<<"$out")
    APP_BUS_PID=$(sed -n 2p <<<"$out")
}

app_bus_end() {
    if [ -n "${APP_BUS_PID:-}" ]; then kill "$APP_BUS_PID" 2>/dev/null || true; fi
}

# app_env_vars: the display, the bus and the renderer, as env(1) arguments,
# in APP_ENV for the caller
# shellcheck disable=SC2034 # the caller's
app_env_vars() {
    APP_ENV=(WAYLAND_DISPLAY="${WAYLAND_DISPLAY:-}" DISPLAY="${DISPLAY:-}" XDG_RUNTIME_DIR="${XDG_RUNTIME_DIR:-}"
             DBUS_SESSION_BUS_ADDRESS="${APP_BUS}" GDK_BACKEND="${GDK_BACKEND:-}" GSK_RENDERER="${GSK_RENDERER:-cairo}"
             LD_PRELOAD="${LD_PRELOAD:-}" NO_AT_BRIDGE=1 GTK_A11Y=none LANG=C.UTF-8)
}
