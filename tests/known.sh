#!/bin/bash
# An image psboot's menu names, installed on composefs beside psboot on its ESP, as in a drive's free space: bootc
# refuses some images there that it installs on ostree.
# Usage: sudo tests/known.sh <psboot-install> <image>
set -euo pipefail
BIN="$(realpath "$1")"
IMAGE="$2"
W="$(mktemp -d)"
LOOP=
trap '! mountpoint -q "$W/m" || umount "$W/m"; [ -z "$LOOP" ] || losetup -d "$LOOP"; rm -rf "$W"' EXIT
mkdir "$W/m"
: > "$W/install.conf"

truncate -s 80G "$W/disk.img"
sfdisk --quiet "$W/disk.img" <<< $'label: gpt\nsize=1GiB, type=uefi\ntype=linux'
LOOP="$(losetup -P --show -f "$W/disk.img")"
udevadm settle
mkfs.vfat -F 32 "${LOOP}p1" > /dev/null
"$BIN" --config "$W/install.conf" method install --image "$IMAGE" --part "${LOOP}p2" --shared-esp "${LOOP}p1" \
    --filesystem ext4 --backend composefs --label known < /dev/null
mount -o ro "${LOOP}p1" "$W/m"
echo "=== $IMAGE: on the ESP ==="
(cd "$W/m" && find . -type f -printf '%s %P\n')
entry="$(cat "$W"/m/loader/entries/*.conf)"
echo "$entry"
files="$(sed -nE 's#^(linux|initrd|efi|uki) +/?##p' <<< "$entry")"
[ -n "$files" ]
for f in $files; do
    [ -s "$W/m/$f" ] || { echo "::error::$f is not on the ESP"; exit 1; }
done
