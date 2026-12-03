#!/usr/bin/env bats
# What the image ships for flatpak-defaults (rust/flatpak-defaults): the list
# it installs from, and the program the first-boot unit and `pulsar setup
# apps` run. Its behavior (an app already present is skipped, one app failing
# does not stop the others, the stamp only when every listed app is present,
# the private session bus for the fedora remote) is tested by the crate's own
# tests (rust/flatpak-defaults/tests), which run in every build.

@test "the first-boot unit and setup apps run the program the image installs" {
    local repo="${BATS_TEST_DIRNAME}/.."
    grep -qx 'ExecStart=/usr/libexec/pulsar/flatpak-defaults' \
        "${repo}/system_files/usr/lib/systemd/system/pulsar-flatpaks.service"
    grep -qxF '            let script = "/usr/libexec/pulsar/flatpak-defaults";' "${repo}/rust/pulsar-cli/src/setup.rs"
    load image-steps
    image_installs_rust flatpak-defaults
}

@test "the shipped list names only remotes the image actually configures" {
    remotes=$(sed -e 's/#.*//' -e '/^[[:space:]]*$/d' \
        "${BATS_TEST_DIRNAME}/../system_files/usr/share/pulsar/flatpaks.list" \
        | awk '{print ($2 == "" ? "flathub" : $2)}' | sort -u)
    for r in $remotes; do
        # A remote that is not shipped as a remotes.d file cannot resolve on a
        # fresh install, and the service would then retry every 120s forever.
        [ -f "${BATS_TEST_DIRNAME}/../system_files/etc/flatpak/remotes.d/${r}.flatpakrepo" ]
    done
}

@test "the shipped list pins a branch on every runtime extension it names" {
    # A bare extension id is ambiguous on flathub, which carries 21.08 through
    # 26.08. Both resolutions are wrong: erroring stalls the first-boot
    # service, and silently taking the newest installs a layer no app can see,
    # with no symptom but a missing overlay.
    local list="${BATS_TEST_DIRNAME}/../system_files/usr/share/pulsar/flatpaks.list"
    while read -r app _; do
        case "$app" in
            org.freedesktop.Platform.*|org.kde.Platform.*|*.VulkanLayer.*)
                [[ "$app" == *//* ]] || {
                    echo "unpinned runtime extension in flatpaks.list: $app" >&2
                    return 1
                } ;;
        esac
    done < <(sed -e 's/#.*//' -e '/^[[:space:]]*$/d' "$list")
}
