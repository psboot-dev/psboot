#!/bin/sh
# The keys of the build's caches, as <name>=<value> lines for $GITHUB_OUTPUT: tests.yml's build and qemu-arm jobs and
# release.yml's build job restore the same caches with them. Each key holds the files its build reads, and what
# hostap links into its static binaries, the rustc cargo's builds are of and dropbear's and busybox's musl; cargo-paths is the list
# the cargo cache saves, which is part of its key too.
# Usage: .github/key.sh x86_64|aarch64, after build.sh tools
set -eu
arch=$1
h() { sha256sum -- "$@" | sha256sum | cut -c1-64; }
case "$arch" in
x86_64) uboot="uefi/psboot_defconfig uefi/bootcmd.cmd uefi/preboot.cmd uefi/src/slots.rs" driver=tests/driver/target ;;
aarch64) uboot=uefi/psboot_arm64_defconfig driver= ;;
*) exit 2 ;;
esac
libs=$(dpkg-query -W -f '${Package} ${Version}\n' libc6-dev libssl-dev libnl-3-dev libnl-genl-3-dev libzstd-dev zlib1g-dev |
    sha256sum | cut -c1-12)
rustc=$(PATH="$HOME/.cargo/bin:$PATH" rustc -V | cut -d' ' -f2)
musl=$(dpkg-query -W -f '${Version}' musl-dev)
echo "kernel=kernel-$arch-$(h kernel/version "kernel/$arch.config" build/kernel.sh)"
echo "hostap=hostap-$arch-$(h build/hostap.sh build/versions)-$libs"
echo "busybox=busybox-$arch-$(h build/busybox.sh build/versions)-$musl"
echo "dropbear=dropbear-$arch-$(h build/dropbear.sh build/versions)-$musl"
# shellcheck disable=SC2086 # a list of file names
echo "u-boot=u-boot-$arch-$(h uefi/build.sh uefi/u-boot.rev uefi/u-boot.patch $uboot)"
# shellcheck disable=SC2046 # file names without spaces
echo "cargo=cargo-$arch-$rustc-$(h $(git ls-files '*Cargo.lock'))"
echo "cargo-restore=cargo-$arch-$rustc-"
echo "cargo-paths<<EOF"
# shellcheck disable=SC2088 # actions/cache expands it
printf '%s\n' '~/.cargo/registry' '~/.cargo/git' target plugins/target stub/target winpe/target tests/menu/target
[ -z "$driver" ] || echo "$driver"
echo EOF
