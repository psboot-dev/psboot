#!/bin/busybox sh
# shellcheck shell=dash
# In place of busybox' for the initramfs' /init, <root> <init>: the bundle's /run goes along below /dev, as the system's
# init, a bash script, mounts a new one; start.sh runs that script.
d=/usr/lib/psboot-kernel run=/dev/psboot-run
# A driver looks for its firmware in the /run that goes: until the last ones are loaded, 10 s at most.
: > "$d/stop"
i=0
until [ -e "$d/stopped" ] || [ $i = 100 ]; do sleep 0.1; i=$((i + 1)); done
IFS= read -r sh < "$1$2"
case "$sh" in
'#!'*/bash)
	cp "$d/start.sh" /run/psboot-kernel/
	mkdir "$1$run"
	mount --move /run "$1$run"
	exec busybox switch_root "$1" "${sh#??}" "$run/psboot-kernel/start.sh" "$2"
	;;
esac
echo "psboot-kernel: $2 is no bash script: the system gets no files of the kernel bundle" > "$1/dev/kmsg"
exec busybox switch_root "$@"
