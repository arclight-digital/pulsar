#!/bin/bash
# pulsar-flatpaks.service: a start returns while it is still installing
# (Type=exec), rather than once every app has downloaded (Type=oneshot),
# which held multi-user.target and everything after it on a first boot with
# a network. The boot gate masks it in /etc; this unmasks it, starts it,
# looks, and stops it. Last, because it changes the machine.
rm -f /etc/systemd/system/pulsar-flatpaks.service
systemctl daemon-reload
t0=$(date +%s)
timeout 60 systemctl start pulsar-flatpaks.service
rc=$?
took=$(( $(date +%s) - t0 ))
pid=$(systemctl show -p MainPID --value pulsar-flatpaks.service)
st=$(systemctl show -p ActiveState --value pulsar-flatpaks.service)
running=no
[ "${pid:-0}" != 0 ] && kill -0 "$pid" 2>/dev/null && running=yes
systemctl stop pulsar-flatpaks.service
echo "start returned ${rc} after ${took}s; then ${st}, installer still running: ${running}"
[ "$rc" = 0 ] && [ "$took" -lt 10 ] && [ "$running" = yes ]
