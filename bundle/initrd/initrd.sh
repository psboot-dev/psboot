#!/bin/sh
# The bundle's files from the initramfs to /run, which the OS keeps: its modules (the initramfs uses them where they
# are), its firmware and the ESP's /vendorfw (a Mac's; firmware_class.path=), and the files under run/.
set -e
r=/run/psboot-kernel
mkdir -p "$r/modules" "$r/firmware"
cp -a "/usr/lib/modules/$(uname -r)" "$r/modules/"
cp -a /usr/lib/psboot-kernel/firmware/. "$r/firmware/"
[ ! -d /vendorfw ] || cp -a /vendorfw/. "$r/firmware/"
cp -a /usr/lib/psboot-kernel/run/. /run/
