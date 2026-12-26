#!/bin/sh
# Whether this system runs on the kernel bundle in /var, marked as good where psboot counts its tries.
r="${1:-/run/psboot-kernel}" d="${2:-/var/lib/psboot/kernel}"
if [ -e "$r/digests" ]; then
	[ "$(cat "$r/digests")" = "$(cat "$d/digests")" ] && [ "$(cat "$d/tries")" = good ]
else
	[ "$(uname -r)" = "$(cat "$d/release")" ]
fi
