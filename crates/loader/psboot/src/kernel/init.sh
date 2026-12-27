#!/bin/sh
# rdinit= where the system's init is not systemd: the bundle's files in /run before the initramfs' own /init, which
# keeps that /run for the system. Without the units: a /run/systemd/system says that systemd runs.
if [ -x /bin/busybox ]; then
	/bin/busybox mkdir -p /bin /sbin /usr/bin /usr/sbin
	/bin/busybox --install -s
fi
d=/usr/lib/psboot-kernel v="$(uname -r)"
rm -rf "$d/run/systemd"
# Alpine's /lib is not a link to /usr/lib.
[ -e "/lib/modules/$v" ] || { mkdir -p /lib/modules && ln -s "/usr/lib/modules/$v" /lib/modules/; }
# initramfs-tools mounts its own /run, and then runs initrd.sh itself (conf/conf.d).
if [ ! -e /scripts/init-top/ORDER ]; then
	mkdir -p /proc /dev /run
	mount -t proc proc /proc
	mount -t devtmpfs devtmpfs /dev
	mount -t tmpfs -o nosuid,nodev,mode=0755 tmpfs /run
	/bin/sh "$d/initrd.sh"
	umount /dev /proc
fi
exec /init "$@"
