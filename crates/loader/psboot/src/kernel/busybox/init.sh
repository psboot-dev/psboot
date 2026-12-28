#!/bin/busybox sh
# shellcheck shell=dash
# rdinit= where the initramfs is busybox' and a script that loads its own kernel's modules by a list, with no udev
# (namiOS'): the bundle's in their place, then those of the devices there are, for as long as its /init runs.
/bin/busybox --install -s /bin
d=/usr/lib/psboot-kernel v="$(uname -r)"
mkdir -p "$d/bin" /proc /dev /run /lib/modules
[ -e "/lib/modules/$v" ] || ln -s "/usr/lib/modules/$v" /lib/modules/
printf '#!/bin/sh\n' > "$d/bin/insmod"
mv "$d/switch_root.sh" "$d/bin/switch_root"
chmod +x "$d/bin/insmod"
export PATH="$d/bin:/bin"
mount -t proc proc /proc
mount -t devtmpfs devtmpfs /dev
mount -t tmpfs -o nosuid,nodev,mode=0755 tmpfs /run
sh "$d/initrd.sh"
sed 's/\.ko$//' /modules.order | xargs -r modprobe -qa
umount /dev /proc
# The shell needs one for what runs beside it, before /init mounts /dev.
mknod /dev/null c 1 3
cd "$d" || exit
{
	until [ -d /sys/devices ]; do sleep 0.1; done
	: > seen
	until [ -e stop ]; do
		find /sys/devices -name modalias -exec cat {} + | sort -u > now
		sort seen seen now | uniq -u | xargs -r modprobe -qa
		mv now seen
		sleep 0.5
	done
	: > stopped
} > /dev/null 2>&1 &
cd /
exec /init "$@"
