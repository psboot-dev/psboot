#!/bin/sh
# For systemd-sysext alone (its drop-in).
# Modules a system extension has for this kernel (DKMS's, a kmod package's) are below the bundle's: a copy of them in
# the bundle's updates/below, and the link to the kernel's headers where a package has those.
r=/run/psboot-kernel v="$(uname -r)"
m="$r/modules/$v" new=
[ -d "$m" ] && [ ! -e /etc/initrd-release ] || exit 0
[ -e "$m/build" ] || [ ! -d "/usr/src/kernels/$v" ] || ln -sfn "/usr/src/kernels/$v" "$m/build"
# Bound alone, /usr is without what is mounted on it.
mkdir -p "$r/usr" && mount --bind /usr "$r/usr" || exit
[ ! -d "$m/updates/below" ] || { rm -rf "$m/updates/below" && new=1; }
for d in extra updates; do
	[ -d "$r/usr/lib/modules/$v/$d" ] || continue
	mkdir -p "$m/updates/below" && cp -a "$r/usr/lib/modules/$v/$d" "$m/updates/below/" && new=1
done
umount "$r/usr"
[ -n "$new" ] || exit 0
chcon -R --reference="$m/kernel" "$m/updates" 2>/dev/null || :
depmod "$v" || exit
# Both had their turn before the extensions were merged.
systemctl --no-block restart systemd-modules-load.service
udevadm trigger --action=add
