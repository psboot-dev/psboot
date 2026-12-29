#!/bin/bash
# psboot's menu as a program of the firmware, in QEMU: its pictures in some themes are the ones psboot-ui draws on Linux,
# the firmware's keyboard picks an entry, and the key that brought the menu does not.
# Usage: tests/menu.sh <psboot-test-menu.efi, of build/uefi.sh> <out>
#   OVMF=<CODE.fd>   default: Ubuntu's of the program's machine, x86_64 or aarch64; its variables beside it
set -euo pipefail
mkdir -p "$2"
efi="$(realpath "$1")" out="$(realpath "$2")"
w="$(mktemp -d)" pid=
trap 'kill "$pid" 2> /dev/null || :; rm -rf "$w"' EXIT
case "$(od -An -tx2 -j $(($(od -An -tu4 -j 60 -N 4 "$efi") + 4)) -N 2 "$efi")" in
*8664)
    qemu=(qemu-system-x86_64 -M q35 -device "VGA,xres=1280,yres=800")
    OVMF="${OVMF:-/usr/share/OVMF/OVMF_CODE_4M.fd}" boot=BOOTX64.EFI
    ;;
*)
    # As in qemu/setup.sh: AAVMF 2025.11 hangs on an emulated -cpu max.
    qemu=(qemu-system-aarch64 -M virt -cpu cortex-a72 -device "virtio-gpu-pci,xres=1280,yres=800"
        -device qemu-xhci -device usb-kbd)
    OVMF="${OVMF:-/usr/share/AAVMF/AAVMF_CODE.fd}" boot=BOOTAA64.EFI
    ;;
esac
mkdir -p "$w/esp/EFI/BOOT"
cp "$efi" "$w/esp/EFI/BOOT/$boot"
cp "${OVMF/CODE/VARS}" "$w/vars"
top="$(dirname "$(realpath "$0")")/.."
mkdir -p "$w/esp/psboot"
cp -r "$top/crates/loader/psboot-ui/tests/burg/themes" "$w/esp/psboot/themes"
cp -r "$top/crates/loader/psboot-ui/tests/native/themes/paint" "$top/themes/classic" "$w/esp/psboot/themes/"
mkfifo "$w/keys"
: > "$out/serial"
# No random numbers, of the firmware or the CPU.
timeout 300 "${qemu[@]}" -smp 2 -m 1024 -nodefaults -display none -no-reboot -net none \
    -drive "if=pflash,format=raw,readonly=on,file=$OVMF" -drive "if=pflash,format=raw,file=$w/vars" \
    -drive "if=none,id=d,format=raw,file=fat:rw:$w/esp" -device virtio-blk-pci,drive=d,bootindex=0 \
    -serial "file:$out/serial" -monitor stdio < "$w/keys" > "$out/monitor" &
pid=$!
exec 3> "$w/keys"
# Waits for a line the program says.
found() {
    until tr -d '\r' < "$out/serial" | grep -a "FOUND $1"; do
        kill -0 "$pid" 2> /dev/null || { echo "no \"$1\"" >&2 && tail -c 2000 "$out/serial" >&2 && return 1; }
        sleep 0.2
    done
}
found "a key held"
for _ in 1 2 3 4 5 6 7 8 9 10; do echo "sendkey ret" >&3 && sleep 0.1; done
got="$(found "the menu")" && echo "$got" && [[ "$got" = *stays* ]]
found ready
echo "screendump $out/screen.png -f png" >&3
echo "sendkey right" >&3
sleep 1
echo "sendkey ret" >&3
found "picked Windows 11"
for theme in default classic paint plain disks; do
    got="$(found "1280x800 $theme")" && echo "$got" && [[ "$got" = *"as on Linux"* ]]
done
echo quit >&3
