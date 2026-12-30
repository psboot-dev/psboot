#!/bin/sh
# U-Boot for QEMU as upstream has it, for tests/qemu.sh's UBOOT=: no patch, and no more than its variables kept in RAM
# for the system to read and set.
# Usage: tests/u-boot.sh <out> x86_64|aarch64
#   needs swig, python3-dev, python3-setuptools, python3-pyelftools, libgnutls28-dev and uuid-dev, and
#   gcc-aarch64-linux-gnu for arm64 elsewhere
set -eu
out=$(realpath -m "$1") cross='' more=''
case "$2" in
x86_64) cfg=qemu-x86_64 bin=u-boot.rom more='CONFIG_BOOTSTD_FULL=y' ;;
aarch64) cfg=qemu_arm64 bin=u-boot.bin ;;
*) echo "no $2" >&2 && exit 1 ;;
esac
[ "$2" = "$(uname -m)" ] || cross=$2-linux-gnu-
rev=$(cat "$(dirname "$0")/u-boot.rev")
t=$(mktemp -d)
trap 'rm -rf "$t"' EXIT
git init -q "$t"
git -C "$t" fetch -q --depth 1 https://github.com/u-boot/u-boot "$rev"
git -C "$t" checkout -q FETCH_HEAD
make -s -C "$t" ${cross:+CROSS_COMPILE=$cross} "${cfg}_defconfig"
printf '%s\n' CONFIG_EFI_RT_VOLATILE_STORE=y CONFIG_BOOTDELAY=0 $more >> "$t/.config"
make -s -C "$t" ${cross:+CROSS_COMPILE=$cross} olddefconfig
make -s -C "$t" ${cross:+CROSS_COMPILE=$cross} -j"$(nproc)"
mkdir -p "$(dirname "$out")"
cp "$t/$bin" "$out"
