#!/bin/sh
# psboot for PCs and boards on a kernel build/kernel.sh made, built in this checkout on an <arch> machine: the
# release's files in <out>. psboot-<arch>.efi, .initrd and .linux with PSBOOT_WITH's sets in the initramfs; the minimal
# psboot-<arch>-minimal.efi and .initrd; the plugins, psboot-<arch>-<set>.psb; psboot-<arch>.zip (build/esp.sh);
# psboot-<arch>.config, the kernel's; psbootctl-<arch>; LICENSES (build/licenses.sh). psboot-build (static, musl)
# and psboot-stub.efi stay where cargo put them.
# Usage: build/psboot.sh x86_64|aarch64 <kernel-out> <out>
#   PSBOOT_WITH=<set>,...    the sets in psboot-<arch>.efi's initramfs, default bt,keymap,net,pad
#   PSBOOT_HOSTAP=<dir>      build/hostap.sh's wpa_supplicant and hostapd, built there unless both are; default: a scratch one
#   DROPBEAR_DIR=<dir>       build/dropbear.sh's dropbear, built there unless it is; default: a scratch one
#   BUSYBOX_DIR=<dir>        build/busybox.sh's busybox, built there unless it is or PSBOOT_BUSYBOX= names one; default: a
#                            scratch one
#   UBOOT_SHIM=<file>        uefi/build.sh's (KEPT= as it takes it), made there: on the ESP, and on x86_64 the uefi plugin's
#   PSBOOT_BUILD_ID=<build>  the UKIs' version, as psboot-build takes it, and psboot's own (its menu's v); default: the
#                            checkout's commit by its time, 202612140505g78a93b3, and none at the release's tag
#                            (v<version>) or outside git
#   PSBOOT_FEATURES=<feature>,...  as build/rust.sh takes them
#   PSBOOT_LICENSE_KERNEL=, PSBOOT_LICENSES=  a platform's own kernel and boot chain in LICENSES (build/licenses.sh)
# psboot-build's other inputs pass through; each short name without PSBOOT_ (build/names.sh) works until 0.3.
set -eu
# shellcheck source-path=SCRIPTDIR source=names.sh
. "$(dirname "$0")/names.sh"
long WITH HOSTAP BUILD FEATURES KVER BUSYBOX FIRMWARE INITRD_ONLY PLUGINS SETS SIGN_KEY SIGN_CERT UKIFY_ARGS
arch=$1
case "$arch" in
x86_64 | aarch64) ;;
*) echo "no $arch" >&2 && exit 1 ;;
esac
kernel=$(realpath "$2")
mkdir -p "$3"
out=$(realpath "$3")
t=$(mktemp -d)
trap 'rm -rf "$t"' EXIT
hostap=$(realpath -m "${PSBOOT_HOSTAP:-$t/hostap}") dropbear=$(realpath -m "${DROPBEAR_DIR:-$t/dropbear}")
busybox=$(realpath -m "${BUSYBOX_DIR:-$t/busybox}")
[ -z "${PSBOOT_BUSYBOX:-}" ] || PSBOOT_BUSYBOX=$(realpath "$PSBOOT_BUSYBOX")
shim=${UBOOT_SHIM:+$(realpath -m "$UBOOT_SHIM")}
[ -z "${KEPT:-}" ] || KEPT=$(realpath -m "$KEPT")
cd "$(dirname "$0")/.."
d=${CARGO_TARGET_DIR:-}
r=${d:-target}/$arch-unknown-linux-musl/release g=${d:-plugins/target}/$arch-unknown-linux-gnu/release

# The release's own tag (v<the workspace's version>) on HEAD makes it the release, with no build id.
release=$(sed -n '/^\[workspace.package\]/,/^version/s/^version = "\(.*\)"/\1/p' Cargo.toml)
if [ -z "${PSBOOT_BUILD_ID:-}" ] && ! git tag -l --points-at HEAD "v$release" 2>/dev/null | grep -q .; then
    PSBOOT_BUILD_ID=$(TZ=UTC git log -1 --abbrev=7 --date=format-local:%Y%m%d%H%M --format=%cdg%h 2>/dev/null) ||
        PSBOOT_BUILD_ID=''
fi
export PSBOOT_BUILD_ID
sh build/rust.sh "$arch"
if [ ! -e "$hostap/wpa_supplicant" ] || [ ! -e "$hostap/hostapd" ]; then
    bash build/hostap.sh "$hostap"
fi
[ -e "$dropbear/dropbear" ] || bash build/dropbear.sh "$dropbear"
if [ -z "${PSBOOT_BUSYBOX:-}" ]; then
    [ -e "$busybox/busybox" ] || bash build/busybox.sh "$busybox"
    PSBOOT_BUSYBOX=$busybox/busybox
fi
# A target's std: rustup's, else (a distribution's Rust without it) core and alloc built from rust-src.
std() {
    ! command -v rustup > /dev/null || rustup target add "$1" >&2
    ls "$(rustc --print target-libdir --target "$1")"/libcore-*.rlib > /dev/null 2>&1 ||
        echo "-Z build-std=core,alloc"
}
# shellcheck disable=SC2046 # std prints its flags as words, or none
RUSTC_BOOTSTRAP=1 cargo build -q --locked --release --manifest-path stub/Cargo.toml --target "$arch-unknown-uefi" \
    $(std "$arch-unknown-uefi")
# A Rust without rust-lld (Fedora's) links it with lld's lld-link.
w=$arch-pc-windows-msvc lld=$(rustc --print sysroot)/lib/rustlib/$(rustc -vV | sed -n 's/^host: //p')/bin/rust-lld
[ -e "$lld" ] || export "CARGO_TARGET_$(echo "$w" | tr a-z- A-Z_)_LINKER=lld-link"
# shellcheck disable=SC2046 # as above
RUSTC_BOOTSTRAP=1 cargo build -q --locked --release --manifest-path winpe/Cargo.toml --target "$w" $(std "$w")
unset UBOOT_SHIM
if [ -n "$shim" ]; then
    [ "$arch" != x86_64 ] || std x86_64-unknown-none > /dev/null
    PSBOOT_BUILD=$(realpath "$r/psboot-build") sh uefi/build.sh "$shim" "$arch"
    # arm64's is U-Boot itself, for the ESP alone.
    [ "$arch" != x86_64 ] || export UBOOT_SHIM="$shim"
fi

export PSBOOT_ARCH="$arch" PSBOOT_BUSYBOX PSBOOT_WITH="${PSBOOT_WITH-bt,keymap,net,pad}"
export PSBOOT_FILES="$g/libpsboot_files.so" PSBOOT_BOOTC="$g/libpsboot_bootc.so" PSBOOT_HTTPS="$g/libpsboot_https.so" \
    PSBOOT_WINDOWS="$g/libpsboot_windows.so" PSBOOT_LIVE="$r/psboot-live" PSBOOTCTL="$r/psbootctl" \
    PSBOOT_WINPE="${d:-winpe/target}/$arch-pc-windows-msvc/release/psboot-winpe.exe" \
    PSBOOT_STUB="${d:-stub/target}/$arch-unknown-uefi/release/psboot-stub.efi" WPA_SUPPLICANT="$hostap/wpa_supplicant" \
    DROPBEAR="$dropbear/dropbear"
if [ "$arch" = aarch64 ]; then
    export PSBOOT_APPLE="$g/libpsboot_apple.so"
else
    unset PSBOOT_APPLE
fi
# Minimal (the base, and every feature as a plugin), then the default with PSBOOT_WITH's in it.
PSBOOT_WITH='' PSBOOT_NAME="psboot-$arch-minimal" "$r/psboot-build" "$r/psboot" "$kernel" "$out"
PSBOOT_NAME='' "$r/psboot-build" "$r/psboot" "$kernel" "$out"
# What the files carry and their licences, before the zip, which has it too.
sh build/licenses.sh "$out" "$hostap" "$shim" "$dropbear"
# The default with the plugins that are not in it, and the shim, as they go on an ESP.
sh build/esp.sh "$out" "$arch" ${shim:+"$shim"}
cp "$kernel"/lib/modules/*/config "$out/psboot-$arch.config"
cp "$PSBOOTCTL" "$out/psbootctl-$arch"
