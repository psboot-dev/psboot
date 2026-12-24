#!/bin/bash
# Static wpa_supplicant (the Wi-Fi plugin's) and hostapd (its test's access
# point) from hostap's releases: nl80211 through libnl, OpenSSL for WPA2 and
# WPA3 (SAE). Needs a compiler, pkg-config, and static libnl and OpenSSL
# (Debian and Ubuntu: libnl-3-dev libnl-genl-3-dev libssl-dev, and libzstd-dev
# zlib1g-dev where OpenSSL compresses).
# Usage: build/hostap.sh <out> [<source tarball with hostapd/ and wpa_supplicant/>]
#   PSBOOT_SOURCES=<dir: build/sources.sh's downloads, no network>, PSBOOT_JOBS=<make jobs, default nproc>
set -euo pipefail

VERSIONS="$(dirname "$0")/versions"
OUT="$(realpath -m "$1")"
W="$(mktemp -d)"
trap 'rm -rf "$W"' EXIT
mkdir -p "$OUT" "$W/src"
if [ -n "${2:-}" ]; then
    tar -xf "$2" -C "$W/src" --strip-components=1
else
    for p in wpa_supplicant hostapd; do
        read -r _ v sum < <(grep "^$p " "$VERSIONS")
        if [ -n "${PSBOOT_SOURCES:-}" ]; then
            cp "$PSBOOT_SOURCES/$p-$v.tar.gz" "$W/$p.tar.gz"
        else
            curl -sSfL "https://w1.fi/releases/$p-$v.tar.gz" -o "$W/$p.tar.gz"
        fi
        sha256sum -c --quiet <<<"$sum  $W/$p.tar.gz"
        tar -xzf "$W/$p.tar.gz" -C "$W/src" --strip-components=1
    done
fi
common=(CONFIG_DRIVER_NL80211=y CONFIG_LIBNL32=y CONFIG_TLS=openssl CONFIG_SAE=y CONFIG_IEEE80211W=y CONFIG_CTRL_IFACE=y)
printf '%s\n' "${common[@]}" CONFIG_SME=y CONFIG_NO_CONFIG_WRITE=y > "$W/src/wpa_supplicant/.config"
printf '%s\n' "${common[@]}" > "$W/src/hostapd/.config"
# A compiler that links with what OpenSSL itself needs, last.
printf '#!/bin/sh\ncase " $* " in *" -c "*) exec cc "$@" ;; esac\nexec cc "$@" %s -lpthread -lm -ldl\n' \
    "$(pkg-config --static --libs libcrypto)" > "$W/cc"
chmod +x "$W/cc"
for p in wpa_supplicant hostapd; do
    # glibc warns of getaddrinfo and dlopen in a static binary; neither is used.
    LDFLAGS=-static make -s -C "$W/src/$p" -j"${PSBOOT_JOBS:-$(nproc)}" CC="$W/cc" "$p" > "$W/$p.log" 2>&1 ||
        { tail -30 "$W/$p.log"; exit 1; }
    strip -o "$OUT/$p" "$W/src/$p/$p"
done
# For build/licenses.sh: wpa_supplicant's licence, and what it links statically, a name and version a line.
cp "$W/src/COPYING" "$OUT/"
{
    echo "OpenSSL $(pkg-config --modversion libcrypto)"
    echo "libnl $(pkg-config --modversion libnl-3.0)"
    echo "glibc $(getconf GNU_LIBC_VERSION | cut -d" " -f2)"
    for l in $(pkg-config --static --libs libcrypto); do
        case "$l" in
        -lz) echo "zlib $(pkg-config --modversion zlib)" ;;
        -lzstd) echo "zstd $(pkg-config --modversion libzstd)" ;;
        esac
    done
} > "$OUT/linked"
ls -l "$OUT"
