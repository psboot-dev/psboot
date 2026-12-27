#!/bin/sh
# <out>/LICENSES (build/psboot.sh's): what the release's files carry, a line each with its version or commit, licence
# and source, then the licence texts in the tree and those build/hostap.sh and build/dropbear.sh put beside their
# programs. The same for x86_64 and arm64: the crates are those of both. Run in the checkout, after the build.
# Usage: build/licenses.sh <out> <hostap: build/hostap.sh's out> [<uboot-shim, or empty> [<build/dropbear.sh's out>]]
#   PSBOOT_LICENSE_KERNEL=<line>  a platform's own kernel's line, in place of kernel.org's Linux
#   PSBOOT_LICENSES=<file>        a platform's lines (its boot chain's), after psboot's own components
set -eu
# shellcheck source-path=SCRIPTDIR source=names.sh
. "$(dirname "$0")/names.sh"
long BUILD BUSYBOX
out=$1 hostap=$2 shim=${3:-} dropbear_out=${4:-}
ver() { awk -v n="$1" '$1 == n { print $2 }' build/versions; }
release=$(sed -n '/^\[workspace.package\]/,/^version/s/^version = "\(.*\)"/\1/p' Cargo.toml)
kernel=$(cat kernel/version) uboot=$(cat uefi/u-boot.rev) dropbear=$(ver dropbear) wpa=$(ver wpa_supplicant)
rust=$(rustc -V | cut -d' ' -f2)
bb=${PSBOOT_BUSYBOX:-$(command -v busybox || true)}
busybox=$([ -z "$bb" ] || "$bb" 2>&1 | sed -n '1s/^BusyBox \(.*\) multi-call binary.*/\1/p')
# A build of build/busybox.sh's says where it is from.
distro="its version's source package of the build machine's distribution"
# The version build/hostap.sh linked wpa_supplicant with.
linked() { [ ! -f "$hostap/linked" ] || awk -v n="$1" '$1 == n { print $2 }' "$hostap/linked"; }
crates() {
    cargo tree -q --locked -e normal,no-proc-macro --prefix none -f '{p} {l}' "$@" | sed 's/ (\*)$//' |
        grep -v -e '^$' -e ' (/'
}

{
    echo "psboot $release${PSBOOT_BUILD_ID:+ ($PSBOOT_BUILD_ID)}: what its files carry, the licence of each and where its source is."
    echo
    row() { printf '%s%s: %s; %s\n' "$1" "${2:+ $2}" "$3" "$4"; }
    row psboot "$release${PSBOOT_BUILD_ID:+ $PSBOOT_BUILD_ID}" Apache-2.0 "https://github.com/psboot-dev/psboot (the text below)"
    if [ -n "${PSBOOT_LICENSE_KERNEL:-}" ]; then
        echo "$PSBOOT_LICENSE_KERNEL"
    else
        row Linux "$kernel" GPL-2.0-only \
            "https://cdn.kernel.org/pub/linux/kernel/v${kernel%%.*}.x/linux-$kernel.tar.xz, unmodified, configured by psboot-<arch>.config"
    fi
    if [ -f "$bb.source" ]; then
        row BusyBox "$(ver busybox)" GPL-2.0-only "$(cat "$bb.source")"
    else
        row BusyBox "${busybox:-?}" GPL-2.0-only "$distro"
    fi
    row wpa_supplicant "$wpa" BSD-3-Clause "https://w1.fi/releases/wpa_supplicant-$wpa.tar.gz (the wifi set)"
    row OpenSSL "$(linked OpenSSL)" Apache-2.0 "in wpa_supplicant: $distro"
    row libnl "$(linked libnl)" LGPL-2.1-only "in wpa_supplicant: $distro"
    row glibc "$(linked glibc)" LGPL-2.1-or-later "in wpa_supplicant: $distro"
    [ -z "$(linked zlib)" ] || row zlib "$(linked zlib)" Zlib "in wpa_supplicant: $distro"
    [ -z "$(linked zstd)" ] || row zstd "$(linked zstd)" "BSD-3-Clause OR GPL-2.0-only" "in wpa_supplicant: $distro"
    row Dropbear "$dropbear" "MIT, parts BSD-2-Clause and public domain" \
        "https://github.com/mkj/dropbear/tree/$dropbear (the remote plugin)"
    [ -z "$shim" ] || row U-Boot "$uboot" GPL-2.0-or-later \
        "https://github.com/u-boot/u-boot/tree/$uboot with psboot's uefi/u-boot.patch (uboot-shim)"
    row musl "" MIT "https://musl.libc.org: the static programs' (rustc $rust's musl targets, or the build machine's musl-gcc), Dropbear's and BusyBox's"
    row libunwind "" "Apache-2.0 WITH LLVM-exception" \
        "https://github.com/llvm/llvm-project: rustc $rust's musl targets, or its release $(ver libunwind)"
    row "Rust's core, alloc and std" "$rust" "MIT OR Apache-2.0" "https://github.com/rust-lang/rust/tree/$rust"
    row Inter "" OFL-1.1 "crates/loader/psboot-ui/fonts, a Latin subset (the text below)"
    row "Terminus Font" "" OFL-1.1 "crates/loader/psboot-ui/fonts/terminus, ter-u18b's glyphs (the text below)"
    row "Keyboard layouts" "" "HPND, HPND-sell-variant, X11, MIT and their kin (the text below)" \
        "crates/tools/psboot-build/sets/keymap, as the symbols of xkeyboard-config (the keymap set)"
    row Tux "" CC0-1.0 "https://github.com/garrett/Tux, flattened (crates/lib/psboot-logo)"
    row "Simple Icons" "" CC0-1.0 "https://simpleicons.org, the Apple and Windows logos' paths (crates/loader/psboot-ui/icons)"
    [ -z "${PSBOOT_LICENSES:-}" ] || cat "$PSBOOT_LICENSES"
    {
        crates -p psboot -p psboot-live -p psbootctl -p psboot-build -p psboot-install --all-features \
            --target x86_64-unknown-linux-musl --target aarch64-unknown-linux-musl
        crates --manifest-path plugins/Cargo.toml --target x86_64-unknown-linux-gnu --target aarch64-unknown-linux-gnu
        crates --manifest-path stub/Cargo.toml --target x86_64-unknown-uefi --target aarch64-unknown-uefi
        crates --manifest-path winpe/Cargo.toml --target x86_64-pc-windows-msvc --target aarch64-pc-windows-msvc
        [ -z "$shim" ] || crates --manifest-path uefi/Cargo.toml --target x86_64-unknown-none
    } | LC_ALL=C sort -u | while read -r name v licence; do
        row "$name" "${v#v}" "$licence" "https://crates.io/crates/$name/${v#v}"
    done
    text() { printf '\n==> %s <==\n\n' "$1" && cat "${2:-$1}"; }
    for f in LICENSE build/GPL-2.0.txt crates/loader/psboot-ui/fonts/OFL.txt \
        crates/loader/psboot-ui/fonts/terminus/OFL.txt crates/tools/psboot-build/keymaps.COPYING; do
        text "$f"
    done
    [ ! -f "$hostap/COPYING" ] || text "wpa_supplicant's COPYING" "$hostap/COPYING"
    [ ! -f "$dropbear_out/LICENSE" ] || text "Dropbear's LICENSE" "$dropbear_out/LICENSE"
} > "$out/LICENSES"
