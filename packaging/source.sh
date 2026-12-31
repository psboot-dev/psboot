#!/bin/sh
# psboot's source package from this checkout's HEAD, for a build without network: psboot.spec, Arch's PKGBUILD and
# Debian's psboot.dsc, filled in, and their sources in <outdir>, psboot_<version>.orig-<what>.tar.<gz|xz>. They are the
# tree, its crates vendored, build/sources.sh's downloads, the kernel, the OpenSSL and libnl that wpa_supplicant links
# statically, musl (for EL 9, which has no musl-gcc), and for Arch and Debian the Rust of rust-toolchain.toml.
# Usage: packaging/source.sh <outdir> [rpm]   (rpm: psboot.spec and its sources alone)
#   Needs git, cargo, rust-src, curl, xz.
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
# Debian's version: a commit after a release sorts after it and before the next.
[ "$tagged" = 0 ] || build=''
deb=$(echo "$release" | tr - '~')${build:++$build}
file=psboot_$deb
t=$(mktemp -d)
trap 'rm -rf "$t"' EXIT
# The same files give the same archive.
pack() { tar --sort=name --owner=0 --group=0 --numeric-owner --mtime="@$(git log -1 --format=%ct)" -C "$t" -c "$1"; }
git archive --prefix="psboot-$commit/" -o "$out/$file.orig.tar.gz" HEAD
manifests=$(git ls-files '*Cargo.lock' | sed 's/Cargo.lock$/Cargo.toml/' | grep -vx Cargo.toml | sed 's/^/--sync /')
global() { sed -n "s/^%global $1 //p" "$here/rpm/psboot.spec"; }
# std's own, for -Z build-std: this Rust's, those of std_rusts and rust-toolchain.toml's, which is Arch's (their rust-src
# from static.rust-lang.org, checked against the sha256 beside each, rust.sums').
rust=$(sed -n 's/^channel = "\(.*\)"$/\1/p' rust-toolchain.toml)
own=$(awk -v f="rust-src-$rust.tar.xz" '$3 == f { print $1 }' "$here/rust.sums")
[ -n "$own" ] || { echo "source.sh: packaging/rust.sums is not of Rust $rust" >&2; exit 1; }
std="--sync $(rustc --print sysroot)/lib/rustlib/src/rust/library/Cargo.toml"
for r in $(global std_rusts) "$rust:$own"; do
    v=${r%%:*}
    curl -sSfL "https://static.rust-lang.org/dist/rust-src-$v.tar.xz" -o "$t/rust-src-$v.tar.xz"
    echo "${r#*:}  $t/rust-src-$v.tar.xz" | sha256sum -c --quiet
    tar -xJf "$t/rust-src-$v.tar.xz" -C "$t"
    std="$std --sync $t/rust-src-$v/rust-src/lib/rustlib/src/rust/library/Cargo.toml"
done
# shellcheck disable=SC2086
RUSTC_BOOTSTRAP=1 cargo vendor -q --locked --versioned-dirs $manifests $std "$t/vendor" > /dev/null
pack vendor | xz -T0 > "$out/$file.orig-vendor.tar.xz"
sh build/sources.sh "$t/sources"
kernel=$(cat kernel/version)
mv "$t/sources/linux-$kernel.tar.xz" "$out/$file.orig-linux.tar.xz"
pack sources | gzip -n > "$out/$file.orig-sources.tar.gz"
o=$(global openssl) n=$(global libnl) m=$(global musl)
curl -sSfL "https://github.com/openssl/openssl/releases/download/openssl-$o/openssl-$o.tar.gz" -o "$out/$file.orig-openssl.tar.gz"
curl -sSfL "https://github.com/thom311/libnl/releases/download/libnl$(echo "$n" | tr . _)/libnl-$n.tar.gz" \
    -o "$out/$file.orig-libnl.tar.gz"
# Fedora's copy: musl.libc.org is often out of reach from CI runners.
curl -sSfL "https://src.fedoraproject.org/repo/pkgs/musl/musl-$m.tar.gz/sha512/$(global musl_sha512)/musl-$m.tar.gz" \
    -o "$out/$file.orig-musl.tar.gz"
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
sed -e "s/^%global commit .*/%global commit $commit/" -e "s/^%global snapshot .*/%global snapshot ${build:-0}/" \
    -e "s/^%global base .*/%global base $(echo "$release" | tr - '~')/" -e "s/^%global tagged .*/%global tagged $tagged/" \
    -e "s/^%global kernel .*/%global kernel $kernel/" -e "s/^%global kernel_major .*/%global kernel_major ${kernel%%.*}/" \
    -e "s/^%global file .*/%global file $file/" \
    -e "s/^%global wpa_supplicant .*/%global wpa_supplicant $(ver wpa_supplicant)/" \
    -e "s/^%global busybox .*/%global busybox $(ver busybox)/" \
    -e "s/^%global dropbear .*/%global dropbear $(ver dropbear)/" \
    -e "/^# source.sh: the crates of psbootctl and psboot-build$/r $t/crates-main" \
    -e "/^# source.sh: the crates of psboot, its plugins, stub and winpe$/r $t/crates-images" \
    "$here/rpm/psboot.spec" > "$out/psboot.spec"
[ "${2:-}" != rpm ] || exit 0

# Rust, of the two architectures. rust.spec is only their addresses: the Open Build Service's download_files reads every
# spec file, but no PKGBUILD that another service made, and builds the one with the package's name.
printf 'Name: rust\nVersion: %s\nRelease: 0\nSummary: Rust\nLicense: MIT\n' "$rust" > "$out/rust.spec"
i=0
while read -r sum what n; do
    curl -sSfL "https://static.rust-lang.org/dist/$n" -o "$out/$file.orig-$what.tar.xz"
    echo "$sum  $out/$file.orig-$what.tar.xz" | sha256sum -c --quiet
    echo "Source$i: https://static.rust-lang.org/dist/$n#/$file.orig-$what.tar.xz" >> "$out/rust.spec"
    i=$((i + 1))
done < "$here/rust.sums"

# Arch's: a prerelease is 0.2.0pre.4, a commit after it 0.2.0pre.4.r<build id>, as vercmp sorts them.
sources='' sums=''
for f in "$out/$file".orig*; do
    case "$f" in *-arm64.tar.xz) continue ;; esac
    sources="$sources${sources:+ }${f##*/}" sums="$sums${sums:+ }$(sha256sum < "$f" | cut -d' ' -f1)"
done
sed -e "s/@PKGVER@/$(echo "$release" | tr -d -)${build:+.r$build}/" -e "s/@COMMIT@/$commit/" -e "s/@BUILD@/$build/" \
    -e "s/@KERNEL@/linux-$kernel.tar.xz/" -e "s/@FILE@/$file/" -e "s/@SOURCES@/$sources/" -e "s/@SUMS@/$sums/" \
    "$here/arch/PKGBUILD" > "$out/PKGBUILD"

# Debian's and Ubuntu's: dpkg-source would unpack all of it to say the same.
mkdir -p "$t/debian/source"
echo '3.0 (quilt)' > "$t/debian/source/format"
cp "$here/debian/control" "$here/debian/copyright" "$t/debian/"
sed "s/@BUILD@/$build/" "$here/debian/rules" > "$t/debian/rules"
chmod 755 "$t/debian/rules"
field() { sed -n "s/^$1: //p" "$here/debian/control"; }
printf 'psboot (%s-1) unstable; urgency=medium\n\n  * https://github.com/psboot-dev/psboot/commits/%s\n\n -- %s  %s\n' \
    "$deb" "$commit" "$(field Maintainer)" "$(TZ=UTC git log -1 --date='format-local:%a, %d %b %Y %H:%M:%S +0000' --format=%cd)" \
    > "$t/debian/changelog"
pack debian | xz > "$out/$file-1.debian.tar.xz"
{
    echo 'Format: 3.0 (quilt)'
    echo 'Source: psboot'
    echo 'Binary: psboot, psboot-images'
    echo 'Architecture: amd64 arm64'
    echo "Version: $deb-1"
    sed -n '/^Maintainer:/p; /^Homepage:/p; /^Standards-Version:/p; /^Build-Depends:/,/^[^ B]/{/^[ B]/p;}' "$here/debian/control"
    cd "$out"
    for sum in Checksums-Sha256:sha256sum Files:md5sum; do
        echo "${sum%%:*}:"
        for f in "$file".orig* "$file-1.debian.tar.xz"; do
            echo " $("${sum#*:}" < "$f" | cut -d' ' -f1) $(wc -c < "$f") $f"
        done
    done
} > "$out/psboot.dsc"
