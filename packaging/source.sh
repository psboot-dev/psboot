#!/bin/sh
# psboot's source package from this checkout's HEAD, for a build without network: psboot.spec, filled in, and its
# sources in <outdir>. They are the tree, its crates vendored, build/sources.sh's downloads, the OpenSSL and libnl that
# wpa_supplicant links statically, and musl (for EL 9, which has no musl-gcc).
# Usage: packaging/source.sh <outdir>   (needs git, cargo, rust-src, curl, xz)
set -eu
here=$(cd "$(dirname "$0")" && pwd)
cd "$here/.."
mkdir -p "$1"
out=$(realpath "$1")
commit=$(git rev-parse HEAD)
# The build id, as build/psboot.sh has it: the spec's snapshot is needed before the build. At the release's own tag
# (v<version>) the package is the release.
version=$(sh build/version.sh)
release=${version% *} build=${version#* }
tagged=0
for tag in $(git tag -l --points-at HEAD 'v[0-9]*'); do
    [ "$tag" = "v$release" ] || { echo "source.sh: $tag is here, but the workspace is $release" >&2; exit 1; }
    tagged=1
done
t=$(mktemp -d)
trap 'rm -rf "$t"' EXIT
# The same files give the same archive.
pack() { tar --sort=name --owner=0 --group=0 --numeric-owner --mtime="@$(git log -1 --format=%ct)" -C "$t" -c "$1"; }
git archive --prefix="psboot-$commit/" -o "$out/psboot-$commit.tar.gz" HEAD
manifests=$(git ls-files '*Cargo.lock' | sed 's/Cargo.lock$/Cargo.toml/' | grep -vx Cargo.toml | sed 's/^/--sync /')
global() { sed -n "s/^%global $1 //p" "$here/rpm/psboot.spec"; }
# std's own, for -Z build-std: this Rust's and those of std_rusts (their rust-src from static.rust-lang.org, checked
# against the sha256 beside each).
std="--sync $(rustc --print sysroot)/lib/rustlib/src/rust/library/Cargo.toml"
for r in $(global std_rusts); do
    v=${r%%:*}
    curl -sSfL "https://static.rust-lang.org/dist/rust-src-$v.tar.xz" -o "$t/rust-src-$v.tar.xz"
    echo "${r#*:}  $t/rust-src-$v.tar.xz" | sha256sum -c --quiet
    tar -xJf "$t/rust-src-$v.tar.xz" -C "$t"
    std="$std --sync $t/rust-src-$v/rust-src/lib/rustlib/src/rust/library/Cargo.toml"
done
# shellcheck disable=SC2086
RUSTC_BOOTSTRAP=1 cargo vendor -q --locked --versioned-dirs $manifests $std "$t/vendor" > /dev/null
pack vendor | xz -T0 > "$out/psboot-$commit-vendor.tar.xz"
sh build/sources.sh "$t/sources"
kernel=$(cat kernel/version)
mv "$t/sources/linux-$kernel.tar.xz" "$out/"
pack sources > "$out/psboot-$commit-sources.tar"
o=$(global openssl) n=$(global libnl) m=$(global musl)
curl -sSfL "https://github.com/openssl/openssl/releases/download/openssl-$o/openssl-$o.tar.gz" -o "$out/openssl-$o.tar.gz"
curl -sSfL "https://github.com/thom311/libnl/releases/download/libnl$(echo "$n" | tr . _)/libnl-$n.tar.gz" \
    -o "$out/libnl-$n.tar.gz"
# Fedora's copy: musl.libc.org is often out of reach from CI runners.
curl -sSfL "https://src.fedoraproject.org/repo/pkgs/musl/musl-$m.tar.gz/sha512/$(global musl_sha512)/musl-$m.tar.gz" \
    -o "$out/musl-$m.tar.gz"
# A package's crates as bundled(crate(<name>)) = <version>, for both arches; RPM's versions have ~ for -.
provides() {
    LC_ALL=C sort -u | while read -r name v _; do
        printf 'Provides:       bundled(crate(%s)) = %s\n' "$name" "$(echo "${v#v}" | tr - '~')"
    done
}
targets="--target x86_64-unknown-linux-musl --target aarch64-unknown-linux-musl"
# shellcheck disable=SC2086
crates=$(sh build/crates.sh -p psbootctl -p psboot-build $targets)
echo "$crates" | provides > "$t/crates-main"
# shellcheck disable=SC2086
crates=$(sh build/crates.sh -p psboot -p psboot-live -p psbootctl --all-features $targets && sh build/crates.sh images)
echo "$crates" | provides > "$t/crates-images"
ver() { awk -v n="$1" '$1 == n { print $2 }' build/versions; }
sed -e "s/^%global commit .*/%global commit $commit/" -e "s/^%global snapshot .*/%global snapshot $build/" \
    -e "s/^%global base .*/%global base $(echo "$release" | tr - '~')/" -e "s/^%global tagged .*/%global tagged $tagged/" \
    -e "s/^%global kernel .*/%global kernel $kernel/" -e "s/^%global kernel_major .*/%global kernel_major ${kernel%%.*}/" \
    -e "s/^%global wpa_supplicant .*/%global wpa_supplicant $(ver wpa_supplicant)/" \
    -e "s/^%global busybox .*/%global busybox $(ver busybox)/" \
    -e "s/^%global dropbear .*/%global dropbear $(ver dropbear)/" \
    -e "/^# source.sh: the crates of psbootctl and psboot-build$/r $t/crates-main" \
    -e "/^# source.sh: the crates of psboot, its plugins, stub and winpe$/r $t/crates-images" \
    "$here/rpm/psboot.spec" > "$out/psboot.spec"
