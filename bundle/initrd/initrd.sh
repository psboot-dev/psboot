#!/bin/sh
# The bundle's files from the initramfs to /run, which the OS keeps: the files under run/ (its units), its modules
# (the initramfs uses them where they are), its firmware and the ESP's /vendorfw (a Mac's; firmware_class.path=).
# /run is a part of RAM: firmware that does not fit there is left out, with a line in the kernel's log.
set -e
r=/run/psboot-kernel
# A kernel built for another distribution may name a modprobe this one has elsewhere (/usr/bin, /usr/sbin).
m="$(command -v modprobe || :)"
[ -z "$m" ] || [ -x "$(cat /proc/sys/kernel/modprobe)" ] || echo "$m" > /proc/sys/kernel/modprobe
mkdir -p "$r/modules" "$r/firmware"
cp -a /usr/lib/psboot-kernel/run/. /run/
cp -a "/usr/lib/modules/$(uname -r)" "$r/modules/"
for f in /usr/lib/psboot-kernel/firmware /vendorfw; do
	[ ! -d "$f" ] || cp -a "$f/." "$r/firmware/" || echo "psboot-kernel: $f not all in $r/firmware" > /dev/kmsg || :
done
