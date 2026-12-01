#!/bin/bash
# udev rules.d/70-ntsync.rules: /dev/ntsync is the seat's alone: root's, no
# access for its group or anyone else, and the seat's user through the
# uaccess ACL. The kernel registers it world-writable. (stat's group digit
# is the ACL mask once uaccess adds an entry, so the ACL is read instead.)
modprobe ntsync 2>/dev/null || true
udevadm settle
[ -e /dev/ntsync ] || { echo "no /dev/ntsync on this kernel"; exit 1; }
acl=$(getfacl -cp /dev/ntsync 2>/dev/null)
echo "/dev/ntsync: $(stat -c '%a %U' /dev/ntsync); acl: $(tr '\n' ' ' <<<"$acl")"
[ "$(stat -c %U /dev/ntsync)" = root ] \
    && grep -qx 'group::---' <<<"$acl" && grep -qx 'other::---' <<<"$acl"
