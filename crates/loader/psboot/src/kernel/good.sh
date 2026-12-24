#!/bin/sh
# This system came up on the kernel bundle in /var: psboot no longer counts its tries.
d=/var/lib/psboot/kernel
[ "$(cat /run/psboot-kernel/digests)" = "$(cat "$d/digests")" ] || exit 0
[ "$(cat "$d/tries" 2>/dev/null)" != good ] || exit 0
echo good > "$d/tries.new" && sync "$d/tries.new" && mv "$d/tries.new" "$d/tries" && sync "$d"
