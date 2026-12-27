#!/bin/sh
# What the build downloads, into <dir>, for builds without network (PSBOOT_SOURCES=<dir>): the kernel and its signed
# checksums; at build/versions' versions, hostap's wpa_supplicant and hostapd, dropbear, busybox, and the libunwind
# build/musl.sh builds when rust-src has none; U-Boot at uefi/u-boot.rev. The kernel, hostap and libunwind are checked where they
# are used; the dropbear, busybox and U-Boot archives are what the fetch by commit gave.
# Usage: build/sources.sh <dir>
set -eu
here=$(cd "$(dirname "$0")/.." && pwd)
mkdir -p "$1"
out=$(realpath "$1")
v=$(cat "$here/kernel/version")
url=https://cdn.kernel.org/pub/linux/kernel/v${v%%.*}.x
curl -sSfL "$url/linux-$v.tar.xz" -o "$out/linux-$v.tar.xz"
curl -sSfL "$url/sha256sums.asc" -o "$out/sha256sums.asc"
ver() { awk -v n="$1" '$1 == n { print $2 }' "$here/build/versions"; }
for p in wpa_supplicant hostapd; do
    h=$(ver $p)
    curl -sSfL "https://w1.fi/releases/$p-$h.tar.gz" -o "$out/$p-$h.tar.gz"
done
u=$(ver libunwind)
curl -sSfL "https://github.com/llvm/llvm-project/releases/download/llvmorg-$u/libunwind-$u.src.tar.xz" \
    -o "$out/libunwind-$u.src.tar.xz"
rev=$(cat "$here/uefi/u-boot.rev")
t=$(mktemp -d)
trap 'rm -rf "$t"' EXIT
git init -q "$t"
git -C "$t" fetch -q --depth 1 https://github.com/u-boot/u-boot "$rev"
git -C "$t" archive --prefix="u-boot-$rev/" -o "$out/u-boot-$rev.tar.gz" "$rev"
d=$(ver dropbear)
git -C "$t" fetch -q --depth 1 https://github.com/mkj/dropbear "$d"
git -C "$t" archive --prefix="dropbear-$d/" -o "$out/dropbear-$d.tar.gz" "$d"
b=$(ver busybox)
git -C "$t" fetch -q --depth 1 https://github.com/vda-linux/busybox_mirror "$b"
git -C "$t" archive --prefix="busybox-$b/" -o "$out/busybox-$b.tar.gz" "$b"
