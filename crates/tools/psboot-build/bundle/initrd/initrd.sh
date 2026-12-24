#!/bin/sh
# The bundle's files from the initramfs to /run, which the OS keeps: the files under run/ (its units), its modules
# (the initramfs uses them where they are), its firmware and the ESP's /vendorfw (a Mac's; firmware_class.path=).
# /run is a part of RAM: firmware that does not fit there is left out, modules that do not all fit are left out whole,
# each with a line in the kernel's log.
set -e
r=/run/psboot-kernel
# A kernel built for another distribution may name a modprobe this one has elsewhere (/usr/bin, /usr/sbin).
m="$(command -v modprobe || :)"
[ -z "$m" ] || [ -x "$(cat /proc/sys/kernel/modprobe)" ] || echo "$m" > /proc/sys/kernel/modprobe
mkdir -p "$r/modules.new" "$r/firmware"
cp -a /usr/lib/psboot-kernel/run/. /run/
# The OS binds modules/ over its own where it is there: only a whole copy gets that name.
if ! { cp -a "/usr/lib/modules/$(uname -r)" "$r/modules.new/" && mv "$r/modules.new" "$r/modules"; }; then
	rm -rf "$r/modules.new"
	echo "psboot-kernel: the modules are not in $r: not all could be copied" > /dev/kmsg || :
fi
# A file of the second in place of a link of the first, not written through it.
for f in /usr/lib/psboot-kernel/firmware /vendorfw; do
	[ ! -d "$f" ] || cp -a --remove-destination "$f/." "$r/firmware/" ||
		echo "psboot-kernel: $f not all in $r/firmware" > /dev/kmsg || :
done
