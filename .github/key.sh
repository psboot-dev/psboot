#!/bin/sh
# The keys of the build's caches, as <name>=<value> lines for $GITHUB_OUTPUT: tests.yml's build and qemu-arm jobs and
# release.yml's build job restore the same caches with them. Each key holds the files its build reads, what sets the
# CPU gcc builds for, and what hostap links into its static binaries, the rustc cargo's builds are of and dropbear's
# and busybox's musl; cargo-paths is the list the cargo cache saves, which is part of its key too.
# Usage: .github/key.sh x86_64|aarch64, after build.sh tools
set -eu
arch=$1
h() { sha256sum -- "$@" | sha256sum | cut -c1-64; }
case "$arch" in
x86_64) driver=tests/driver/target base=-$(h .github/baseline.sh | cut -c1-8) ;;
aarch64) driver='' base='' ;;
*) exit 2 ;;
esac
libs=$(dpkg-query -W -f '${Package} ${Version}\n' libc6-dev libssl-dev libnl-3-dev libnl-genl-3-dev libzstd-dev zlib1g-dev |
    sha256sum | cut -c1-12)
rustc=$(PATH="$HOME/.cargo/bin:$PATH" rustc -V | cut -d' ' -f2)
musl=$(dpkg-query -W -f '${Version}' musl-dev)
echo "kernel=kernel-$arch$base-$(h kernel/version "kernel/$arch.config" build/kernel.sh)"
echo "hostap=hostap-$arch$base-$(h build/hostap.sh build/versions)-$libs"
echo "busybox=busybox-$arch$base-$(h build/busybox.sh build/versions)-$musl"
echo "dropbear=dropbear-$arch$base-$(h build/dropbear.sh build/versions)-$musl"
echo "u-boot=u-boot-$arch-$(h tests/u-boot.sh tests/u-boot.rev)"
# shellcheck disable=SC2046 # file names without spaces
echo "cargo=cargo-$arch$base-$rustc-$(h $(git ls-files '*Cargo.lock'))"
echo "cargo-restore=cargo-$arch$base-$rustc-"
echo "cargo-paths<<EOF"
# shellcheck disable=SC2088 # actions/cache expands it
printf '%s\n' '~/.cargo/registry' '~/.cargo/git' target plugins/target stub/target winpe/target
[ -z "$driver" ] || echo "$driver"
echo EOF
