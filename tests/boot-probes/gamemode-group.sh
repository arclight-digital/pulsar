#!/bin/bash
# pulsar-gamemode-group.service: every human account in the gamemode group
# (gamemode's renice needs it), the group copied into /etc/group first (it
# ships image-only), the stamp written only once all are in. On the gate's
# first boot there is no human account yet, so it says so and retries; then
# an account is added and the unit run again.
journalctl -b -u pulsar-gamemode-group.service -o cat | grep -m2 -E "^gamemode-group:"
grep -q '^gamemode:' /etc/group || { echo "gamemode is not in /etc/group"; exit 1; }
useradd -m -u 1500 -s /bin/bash pulsarprobe || exit 1
systemctl restart pulsar-gamemode-group.service
journalctl -b -u pulsar-gamemode-group.service -o cat | grep -E "^gamemode-group:" | tail -3
id -nG pulsarprobe | tr ' ' '\n' | grep -qx gamemode && [ -e /var/lib/pulsar/gamemode-group-enrolled ]
