#!/bin/sh
# psboot's build in CI, one recipe for tests.yml's build and qemu-arm jobs and release.yml's build job.
# Usage: .github/build.sh tools <arch> [<package>...]
#   busybox, what the kernel, hostap and U-Boot build with, the packages the job adds, and Rust; the caches' keys
#   (.github/key.sh) to $GITHUB_OUTPUT
# Usage: .github/build.sh psboot <arch>
#   build/psboot.sh into work/psboot, on work/psboot-kernel, with the caches' hostap, busybox, dropbear and U-Boot
# Usage: .github/build.sh platform <arch>
#   psboot-install, and in work/platform what platform repositories take besides the release's files
set -eu
what=$1 arch=$2
shift 2
case "$what" in
tools)
    sh .github/apt.sh install busybox-static zstd zip kmod libnl-3-dev libnl-genl-3-dev libssl-dev libzstd-dev \
        zlib1g-dev pkg-config bison flex bc libelf-dev libgnutls28-dev uuid-dev musl-tools "$@"
    sh .github/rust.sh
    sh .github/key.sh "$arch" >> "${GITHUB_OUTPUT:-/dev/stdout}"
    ;;
psboot)
    PSBOOT_HOSTAP=work/hostap BUSYBOX_DIR=work/busybox DROPBEAR_DIR=work/dropbear UBOOT_SHIM=work/uboot-shim \
        KEPT=work/u-boot sh build/psboot.sh "$arch" work/psboot-kernel work/psboot
    ;;
platform)
    sh build/install.sh "$arch"
    mkdir -p work/platform
    cp "target/$arch-unknown-linux-musl/release/psboot-build" "work/platform/psboot-build-$arch"
    cp "stub/target/$arch-unknown-uefi/release/psboot-stub.efi" "work/platform/psboot-stub-$arch.efi"
    cp "plugins/target/$arch-unknown-linux-gnu/release/libpsboot_https.so" "work/platform/psboot-https-$arch.so"
    cp "target/$arch-unknown-linux-musl/release/psboot-live" "work/platform/psboot-live-$arch"
    cp "target/$arch-unknown-linux-musl/release/psboot-install" "work/platform/psboot-install-$arch"
    ;;
*) exit 2 ;;
esac
