#!/bin/sh
# Once the system is up, in the background, for an init that has no use for the units: what psboot-kernel-good.service
# and, once enabled, psboot-kernel-update.timer do. Usage: up.sh [seconds before the first update]
r=/run/psboot-kernel
[ ! -e "$r/good.sh" ] || /bin/sh "$r/good.sh"
if [ ! -x "$r/update" ] || ! /bin/sh "$r/on-disk.sh"; then exit 0; fi
sleep "${1:-300}"
while :; do
	"$r/update" kernel
	sleep 86400
done
