#!/bin/sh
# psboot's source RPM from this checkout's HEAD, for COPR or rpmbuild --rebuild without network: the tree, its crates
# vendored, build/sources.sh's downloads, the OpenSSL and libnl that wpa_supplicant links statically, and musl
# (for EL9, which has no musl-gcc).
# Usage: packaging/rpm/srpm.sh <outdir>   (needs git, cargo, rust-src, curl, rpmbuild)
set -eu
here=$(cd "$(dirname "$0")" && pwd)
cd "$here/../.."
mkdir -p "$1"
out=$(realpath "$1")
commit=$(git rev-parse HEAD)
# build/psboot.sh's PSBOOT_BUILD_ID, made the same way: the spec's snapshot is needed before the build.
build=$(TZ=UTC git log -1 --abbrev=7 --date=format-local:%Y%m%d%H%M --format=%cdg%h)
# The last release is the workspace's version; at that release's own tag (v<version>) the package is the release.
release=$(sed -n '/^\[workspace.package\]/,/^version/s/^version = "\(.*\)"/\1/p' Cargo.toml)
tagged=0
for tag in $(git tag -l --points-at HEAD 'v[0-9]*'); do
    [ "$tag" = "v$release" ] || { echo "srpm.sh: $tag is here, but the workspace is $release" >&2; exit 1; }
    tagged=1
done
t=$(mktemp -d)
trap 'rm -rf "$t"' EXIT
git archive --prefix="psboot-$commit/" -o "$t/psboot-$commit.tar.gz" HEAD
manifests=$(git ls-files '*Cargo.lock' | sed 's/Cargo.lock$/Cargo.toml/' | grep -vx Cargo.toml | sed 's/^/--sync /')
global() { sed -n "s/^%global $1 //p" "$here/psboot.spec"; }
# std's own, for -Z build-std: this Rust's and those of std_rusts (their rust-src from static.rust-lang.org, checked
# against the sha256 beside each).
std="--sync $(rustc --print sysroot)/lib/rustlib/src/rust/library/Cargo.toml"
for r in $(global std_rusts); do
    v=${r%%:*}
    curl -sSfL "https://static.rust-lang.org/dist/rust-src-$v.tar.xz" -o "$t/rust-src.tar.xz"
    echo "${r#*:}  $t/rust-src.tar.xz" | sha256sum -c --quiet
    tar -xJf "$t/rust-src.tar.xz" -C "$t" && rm "$t/rust-src.tar.xz"
    std="$std --sync $t/rust-src-$v/rust-src/lib/rustlib/src/rust/library/Cargo.toml"
done
# shellcheck disable=SC2086
RUSTC_BOOTSTRAP=1 cargo vendor -q --locked --versioned-dirs $manifests $std "$t/vendor" > /dev/null
tar -C "$t" -czf "$t/psboot-$commit-vendor.tar.gz" vendor
sh build/sources.sh "$t/sources"
tar -C "$t" -cf "$t/psboot-$commit-sources.tar" sources
o=$(global openssl) n=$(global libnl) m=$(global musl)
curl -sSfL "https://github.com/openssl/openssl/releases/download/openssl-$o/openssl-$o.tar.gz" -o "$t/openssl-$o.tar.gz"
curl -sSfL "https://github.com/thom311/libnl/releases/download/libnl$(echo "$n" | tr . _)/libnl-$n.tar.gz" \
    -o "$t/libnl-$n.tar.gz"
# Fedora's copy: musl.libc.org is often out of reach from CI runners.
curl -sSfL "https://src.fedoraproject.org/repo/pkgs/musl/musl-$m.tar.gz/sha512/$(global musl_sha512)/musl-$m.tar.gz" \
    -o "$t/musl-$m.tar.gz"
# A package's crates as bundled(crate(<name>)) = <version>, for both arches; RPM's versions have ~ for -.
crates() {
    cargo tree -q --locked -e normal,no-proc-macro --prefix none -f '{p}' "$@" | sed 's/ (\*)$//' |
        grep -v -e '^$' -e ' (/' | LC_ALL=C sort -u | while read -r name v; do
        printf 'Provides:       bundled(crate(%s)) = %s\n' "$name" "$(echo "${v#v}" | tr - '~')"
    done
}
targets="--target x86_64-unknown-linux-musl --target aarch64-unknown-linux-musl"
# shellcheck disable=SC2086
crates -p psbootctl -p psboot-build $targets > "$t/crates-main"
{
    # shellcheck disable=SC2086
    crates -p psboot -p psboot-live -p psbootctl --all-features $targets
    crates --manifest-path plugins/Cargo.toml --target x86_64-unknown-linux-gnu --target aarch64-unknown-linux-gnu
    crates --manifest-path stub/Cargo.toml --target x86_64-unknown-uefi --target aarch64-unknown-uefi
    crates --manifest-path winpe/Cargo.toml --target x86_64-pc-windows-msvc --target aarch64-pc-windows-msvc
    crates --manifest-path uefi/Cargo.toml --target x86_64-unknown-none
} | LC_ALL=C sort -u > "$t/crates-images"
ver() { awk -v n="$1" '$1 == n { print $2 }' build/versions; }
sed -e "s/^%global commit .*/%global commit $commit/" -e "s/^%global snapshot .*/%global snapshot $build/" \
    -e "s/^%global base .*/%global base $(echo "$release" | tr - '~')/" -e "s/^%global tagged .*/%global tagged $tagged/" \
    -e "s/^%global kernel .*/%global kernel $(cat kernel/version)/" \
    -e "s/^%global wpa_supplicant .*/%global wpa_supplicant $(ver wpa_supplicant)/" \
    -e "s/^%global busybox .*/%global busybox $(ver busybox)/" \
    -e "s/^%global dropbear .*/%global dropbear $(ver dropbear)/" -e "s/^%global uboot .*/%global uboot $(cat uefi/u-boot.rev)/" \
    -e "/^# srpm.sh: the crates of psbootctl and psboot-build$/r $t/crates-main" \
    -e "/^# srpm.sh: the crates of psboot, its plugins, stub, winpe and uboot-shim$/r $t/crates-images" \
    "$here/psboot.spec" > "$t/psboot.spec"
rpmbuild -bs --define "_sourcedir $t" --define "_srcrpmdir $out" "$t/psboot.spec"
