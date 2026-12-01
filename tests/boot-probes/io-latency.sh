#!/bin/bash
# user.slice.d/10-pulsar-io-latency.conf: user.slice gets an io.latency
# target on the system drive. PID 1 resolves the path it names to a block
# device; on a path with none behind it, it logs "is not a block device" and
# sets nothing.
for _ in $(seq 60); do
    [ -s /sys/fs/cgroup/user.slice/io.latency ] && break
    sleep 5
done
v=$(cat /sys/fs/cgroup/user.slice/io.latency 2>/dev/null)
echo "user.slice io.latency: ${v:-empty}"
if journalctl -b -o cat _PID=1 | grep -m3 "not a block device"; then
    exit 1
fi
grep -q "target=50000" <<<"$v"
