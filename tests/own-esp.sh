#!/bin/bash
# `psboot-install method install` of an image as its maker ships it, without systemd-boot, on composefs with an ESP of
# its own, as on a PS5's drives. The method leaves the ESP without a loader, which is the platform's, so QEMU starts the
# kernel of the entry there with its initrd and options, up to a login prompt.
# Usage: sudo tests/own-esp.sh <psboot-install, whose own runtime is the one to test> <image>
set -euo pipefail
BIN="$(realpath "$1")"
IMAGE="$2"
W="$(mktemp -d)"
LOOP=
QEMU=
cleanup() {
    set +e
    [ -n "$QEMU" ] && kill "$QEMU" 2>/dev/null
    [ -n "$LOOP" ] && losetup -d "$LOOP"
    rm -rf "$W"
}
trap cleanup EXIT
echo list=test >"$W/install.conf"

truncate -s 16G "$W/disk.img"
sfdisk --quiet "$W/disk.img" <<<$'label: gpt\nsize=1GiB, type=uefi\ntype=linux'
LOOP="$(losetup -P --show -f "$W/disk.img")"
udevadm settle 2>/dev/null || sleep 1
"$BIN" --config "$W/install.conf" method install --image "$IMAGE" --part "${LOOP}p2" --esp "${LOOP}p1" \
    --filesystem ext4 --backend composefs --label testroot -- --karg console=ttyS0
udevadm settle 2>/dev/null || sleep 1

mkdir "$W/esp"
mcopy -s -i "${LOOP}p1" '::/*' "$W/esp/"
(cd "$W/esp" && find . -type f -printf '%s %P\n')
[ -z "$(find "$W/esp" -iname '*.efi')" ]
conf=("$W"/esp/loader/entries/*.conf)
[ ${#conf[@]} = 1 ] && [ -f "${conf[0]}" ]
cat "${conf[0]}"
of() { sed -nE "s/^$1 +//p" "${conf[0]}"; }
grep -qE '(^| )composefs(\.digest)?=' <<<"$(of options)"
sync
losetup -d "$LOOP"
LOOP=

timeout 600 qemu-system-x86_64 -machine q35 -enable-kvm -cpu host -m 4096 -smp 2 -display none -monitor none -no-reboot \
    -drive "file=$W/disk.img,format=raw,if=virtio" -nic none -serial "file:$W/serial.log" \
    -kernel "$W/esp/$(of linux)" -initrd "$W/esp/$(of initrd)" -append "$(of options)" &
QEMU=$!
until grep -aq ' login: ' "$W/serial.log" 2>/dev/null; do
    kill -0 "$QEMU" 2>/dev/null || { tail -n 80 "$W/serial.log"; echo "no login prompt"; exit 1; }
    sleep 2
done
echo "=== a stock image on composefs with an ESP of its own, started, ok ==="
