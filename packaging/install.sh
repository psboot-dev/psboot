#!/bin/sh
# What packaging/build.sh built, as the package psboot (tools) or psboot-images (images) has it under <root>; and in
# licenses/ the licence texts of what the images bundle, a directory each.
# Usage: packaging/install.sh x86_64|aarch64 tools|images <root>
set -eu
cd "$(dirname "$0")/.."
arch=$1 what=$2 root=$3
r=target/$arch-unknown-linux-musl/release p=$root/usr/lib/psboot
case "$what" in
tools)
    install -Dm755 -t "$root/usr/bin" "$r/psbootctl" "$r/psboot-build"
    install -Dm644 -t "$root/usr/lib/systemd/system" crates/tools/psbootctl/rootfs/usr/lib/systemd/system/*.service
    ;;
images)
    install -d "$p"
    # The two files, not the one of both; and psbootctl is in /usr/bin.
    for f in work/release/*; do
        case "${f##*/}" in "psbootctl-$arch" | "psboot-$arch.efi") ;; *) cp -a "$f" "$p/" ;; esac
    done
    ln -s "psboot-$arch-stub.efi" "$p/psboot.efi"
    ;;
*) exit 2 ;;
esac
l=licenses
ver() { awk -v n="$1" '$1 == n { print $2 }' build/versions; }
text() { # <name> <archive in sources/> <files in it>
    mkdir -p "$l/$1"
    a=$2 n=$1 && shift 2
    tar -xf "sources/$a" -C "$l/$n" --strip-components=1 "$@"
}
k=linux-$(cat kernel/version) w=wpa_supplicant-$(ver wpa_supplicant) d=dropbear-$(ver dropbear) b=busybox-$(ver busybox)
if [ -d linux ]; then
    install -Dm644 -t "$l/linux" linux/COPYING linux/LICENSES/preferred/GPL-2.0 linux/LICENSES/exceptions/Linux-syscall-note
else
    text linux "$k.tar.xz" "$k/COPYING" "$k/LICENSES/preferred/GPL-2.0" "$k/LICENSES/exceptions/Linux-syscall-note"
fi
text wpa_supplicant "$w.tar.gz" "$w/COPYING"
text dropbear "$d.tar.gz" "$d/LICENSE"
text busybox "$b.tar.gz" "$b/LICENSE"
install -Dm644 -t "$l/openssl" openssl*/LICENSE.txt
install -Dm644 -t "$l/libnl" libnl*/COPYING
install -Dm644 -t "$l/musl" musl*/COPYRIGHT
install -Dm644 -t "$l/inter" crates/loader/psboot-ui/fonts/OFL.txt
install -Dm644 -t "$l/terminus" crates/loader/psboot-ui/fonts/terminus/OFL.txt
