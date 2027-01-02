#!/bin/bash
# bash /etc/nixos/home.sh NAME SIZE, in the root shell of a start with systemd.debug_shell=1 (Ctrl+Alt+F9), before the first login on the login screen:
# an encrypted home, and in it what Kitten's home has, without caches and the containers' storage
set -euo pipefail
name=$1 size=$2; top=/run/mac-top
mkdir -p $top; mountpoint -q $top || mount -o ro,subvolid=5 "$(findmnt -no SOURCE / | sed 's/\[.*//')" $top
for old in $top/state/os/*/var/home/"$name" $top/ostree/deploy/*/var/home/"$name"; do [ ! -d "$old" ] || break; done
[ -d "$old" ] || { echo "no home of $name in the old system"; exit 1; }
echo "from $old"
nix-collect-garbage 2>&1 | tail -1 # what only the build of the system needed
df -h /
id "$name" > /dev/null 2>&1 || desktop user "$name" --disk-size="$size" --fs-type=ext4 --rebalance-weight=off --member-of=wheel
homectl activate "$name"
mkdir -p "/home/$name.host/home"
rsync -aHA --info=progress2 --chown="$name:$name" --exclude=/.cache --exclude=/.local/share/containers "$old/" "/home/$name.host/home/"
chown "$name:$name" "/home/$name.host/home"
df -h "/home/$name.host"
homectl deactivate "$name"
umount $top
echo "Done: log in as $name on the login screen (Ctrl+Alt+F1)."
