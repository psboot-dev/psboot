#!/bin/bash
# `psboot-install method convert` on a loop disk with an ESP and a root bootc installed on ext4 on ostree: to btrfs on
# composefs, back, to ext4 again, to btrfs on composefs for good, then to ostree there, back, and for good. What the
# old install has of its own comes along each time: a home, a user, a file added to /etc and one deleted. It also goes
# back and finishes from the directory where 0.1's method kept the old install.
# Usage: sudo tests/convert.sh <psboot-install, whose own runtime is the one to test> <image>
set -euo pipefail
BIN="$(realpath "$1")"
IMAGE="$2"
W="$(mktemp -d)"
LOOP=
cleanup() {
    set +e
    mountpoint -q "$W/m" && umount "$W/m"
    [ -n "$LOOP" ] && losetup -d "$LOOP"
    rm -rf "$W"
}
trap cleanup EXIT
mkdir "$W/m"
: >"$W/install.conf"

truncate -s 40G "$W/disk.img"
sfdisk --quiet "$W/disk.img" <<<$'label: gpt\nsize=1GiB, type=uefi\ntype=linux'
LOOP="$(losetup -P --show -f "$W/disk.img")"
udevadm settle 2>/dev/null || sleep 1
ESP="${LOOP}p1" ROOT="${LOOP}p2"
mkfs.vfat -F 32 "$ESP" >/dev/null
mkfs.ext4 -q -L testroot "$ROOT"
# btrfs-convert and back keep it: the entries that stay name the root by it.
uuid="$(blkid -p -o value -s UUID "$ROOT")"
mount "$ROOT" "$W/m"
podman run --rm --privileged --pid=host -v /dev:/dev -v /var/lib/containers:/var/lib/containers \
    --security-opt label=type:unconfined_t -v "$W/m":/target "$IMAGE" \
    bootc install to-filesystem --bootloader=none --skip-fetch-check "--root-mount-spec=UUID=$uuid" /target
# bootc leaves it read-only.
mount -o remount,rw "$W/m"
deploy="$(echo "$W"/m/ostree/deploy/default/deploy/*.0)"
mkdir -p "$W/m/ostree/deploy/default/var/home/test"
echo kept >"$W/m/ostree/deploy/default/var/home/test/file"
echo 'test:x:1500:1500::/var/home/test:/bin/bash' >>"$deploy/etc/passwd"
echo added >"$deploy/etc/convert-added"
rm "$deploy/etc/shells"
umount "$W/m"

convert() {
    "$BIN" --config "$W/install.conf" method convert --root "$ROOT" --esp "$ESP" --label testroot --format-esp --yes "$@" || return
    udevadm settle 2>/dev/null || sleep 1
}
is() {
    [ "$(blkid -p -o value -s TYPE "$ROOT")" = "$1" ]
    [ "$(blkid -p -o value -s UUID "$ROOT")" = "$uuid" ]
}
# entry DIR ESP-MOUNTPOINT: the one boot entry in DIR names the root, and mounts the ESP there and nowhere else.
entry() {
    entry="$(cat "$1"/loader/entries/*.conf)"
    echo "$entry"
    [ "$(grep -c '^options ' <<<"$entry")" = 1 ]
    grep -qE "^options .*root=UUID=$uuid( |$)" <<<"$entry"
    [ -n "${2:-}" ] || return 0
    [ "$(grep -o 'systemd.mount-extra=[^ ]*:/boot[/a-z]*:' <<<"$entry")" = \
        "systemd.mount-extra=UUID=$(blkid -p -o value -s UUID "$ESP"):$2:" ]
}
# aside BACKEND: the old install, of BACKEND, waits at the top of the root; none does without BACKEND.
aside() {
    mount "$ROOT" "$W/m"
    [ "$(find "$W/m" -maxdepth 1 '(' -name '.convert-*' -o -name 'ps5-*' ')' -printf '%P\n')" = "${1:+.convert-old-$1}" ]
    umount "$W/m"
}
# from_0_1 BACKEND: the old install, of BACKEND, waits where 0.1's method put it.
from_0_1() {
    mount "$ROOT" "$W/m"
    mv "$W/m/.convert-old-$1" "$W/m/ps5-$1"
    umount "$W/m"
}
on_composefs() {
    mount "$ROOT" "$W/m"
    ls -A "$W/m"
    [ -d "$W/m/composefs" ]
    [ ! -e "$W/m/ostree/deploy" ]
    [ "$(cat "$W/m/state/os/default/var/home/test/file")" = kept ]
    etc="$(echo "$W"/m/state/deploy/*/etc)"
    grep -q '^test:' "$etc/passwd"
    grep -q added "$etc/convert-added"
    [ ! -e "$etc/shells" ]
    umount "$W/m"
    mount -o ro "$ESP" "$W/m"
    entry "$W/m" /boot
    grep -Eq '^options .*composefs(\.digest)?=' <<<"$entry"
    umount "$W/m"
}
on_ostree() {
    mount "$ROOT" "$W/m"
    [ ! -e "$W/m/composefs" ]
    [ ! -e "$W/m/state" ]
    [ "$(cat "$W/m/ostree/deploy/default/var/home/test/file")" = kept ]
    grep -q '^test:' "$W"/m/ostree/deploy/default/deploy/*.0/etc/passwd
    entry "$W/m/boot" "${1:-}"
    umount "$W/m"
}
no_composefs_entry() {
    mount -o ro "$ESP" "$W/m"
    if grep -qs composefs "$W"/m/loader/entries/*.conf; then exit 1; fi
    umount "$W/m"
}

echo "=== no ESP that bootc would take: refused before anything is written"
sfdisk --quiet --part-type "$LOOP" 1 linux
udevadm settle 2>/dev/null || sleep 1
if convert --filesystem btrfs --backend composefs --image "$IMAGE"; then exit 1; fi
is ext4
on_ostree
aside
sfdisk --quiet --part-type "$LOOP" 1 uefi
udevadm settle 2>/dev/null || sleep 1
echo "=== to btrfs on composefs"
convert --filesystem btrfs --backend composefs --image "$IMAGE"
is btrfs
on_composefs
aside ostree
echo "=== again: the install there stays, and no other image is taken"
if convert --backend composefs --image "$IMAGE-other"; then exit 1; fi
convert --backend composefs --image "$IMAGE"
on_composefs
aside ostree
echo "=== back to ostree, then to ext4"
convert --rollback
on_ostree
aside
no_composefs_entry
convert --filesystem ext4
is ext4
on_ostree
echo "=== to btrfs on composefs, for good"
convert --filesystem btrfs --backend composefs
on_composefs
from_0_1 ostree
convert --finish
is btrfs
on_composefs
aside
# No ext4 to go back to now.
if convert --filesystem ext4; then exit 1; fi
echo "=== to ostree on btrfs, and back"
convert --backend ostree
on_ostree /boot/efi
aside composefs
from_0_1 composefs
# ostree's deployments are immutable: rollback has to unlock them.
convert --rollback
on_composefs
aside
echo "=== to ostree on btrfs, for good"
convert --backend ostree
convert --finish
on_ostree /boot/efi
aside
no_composefs_entry
[ ! -e /run/psboot-install-runtime ]
echo "=== conversions ok ==="
