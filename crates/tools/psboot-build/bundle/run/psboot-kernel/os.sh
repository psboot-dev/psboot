#!/bin/sh
# For any init, before anything loads a module: the modules, firmware and programs labeled as the image's own (SELinux;
# a no-op without it), the kernel's modprobe where this system has it, then the modules over the image's
# /usr/lib/modules, a directory of its read-only /usr (/lib/modules where /lib is a directory of its own, Alpine's). A
# system of packages, which writes its own kernels' there, has a directory for the bundle's: only that one is bound.
# psboot-install makes it, and this on a live image or where one was just installed. Once, though it runs again after a
# system extension's failed merge took them off.
r=/run/psboot-kernel l=/usr/lib/modules
[ -d "$l" ] || l=/lib/modules
chcon -R --reference="$l" "$r/modules" 2>/dev/null || :
chcon -R --reference=/usr/lib/firmware "$r/firmware" 2>/dev/null || :
chcon --reference=/usr/bin/true "$r/update" 2>/dev/null || :
chcon -R --reference=/usr/bin/true "$r/bin" 2>/dev/null || :
m="$(command -v modprobe || :)"
[ -z "$m" ] || [ -x "$(cat /proc/sys/kernel/modprobe)" ] || echo "$m" > /proc/sys/kernel/modprobe
d="$(uname -r)"
[ -d "$l/$d" ] || mkdir "$l/$d" 2>/dev/null || d=.
[ "$r/modules/$d" -ef "$l/$d" ] || mount --bind "$r/modules/$d" "$l/$d"
