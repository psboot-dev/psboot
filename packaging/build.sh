#!/bin/bash
# psboot for a distribution's package, without network, in the tree that the package's recipe unpacked from
# packaging/source.sh's files: vendor/, sources/ (with the kernel's tarball, or linux/), openssl*/, libnl*/ and, where
# there is no musl-gcc, musl*/ are beside the tree's own files. The release's files are in work/release then.
# Usage: packaging/build.sh x86_64|aarch64 <jobs> <build id, '' for a release> [<directory>...]
#   <directory>  static.rust-lang.org's components, unpacked: the Rust to build with, in place of the distribution's
set -euo pipefail
cd "$(dirname "$0")/.."
arch="$1"
export CARGO_HOME="$PWD/.cargo-home" PSBOOT_SOURCES="$PWD/sources" PSBOOT_JOBS="$2" PSBOOT_BUILD_ID="$3"
shift 3
# No git above this tree names the build: a release has none.
export GIT_CEILING_DIRECTORIES="$PWD"
mkdir -p "$CARGO_HOME"
cat > "$CARGO_HOME/config.toml" <<E2
[source.crates-io]
replace-with = "vendored"
[source.vendored]
directory = "$PWD/vendor"
[net]
offline = true
E2
for c in "$@"; do "$c/install.sh" --prefix="$PWD/rust" --disable-ldconfig > /dev/null; done
[ $# = 0 ] || export PATH="$PWD/rust/bin:$PATH"
RUSTC_BOOTSTRAP=1 cargo metadata -q --locked --format-version 1 > /dev/null \
    --manifest-path "$(rustc --print sysroot)/lib/rustlib/src/rust/library/Cargo.toml" ||
    { echo "std's crates of $(rustc -V) are not vendored: add its version to psboot.spec's std_rusts" >&2; exit 1; }
if ! command -v musl-gcc > /dev/null; then
    (cd musl*/ && ./configure -q --prefix="$PWD/../static-musl" --disable-shared && make -s -j"$PSBOOT_JOBS" && make -s install)
    export PATH="$PWD/static-musl/bin:$PATH"
fi
# OpenSSL and libnl for the static wpa_supplicant: the distributions have not both as static libraries.
s="$PWD/static"
(cd openssl*/ && ./Configure --prefix="$s" --libdir=lib no-shared no-tests no-docs && make -s -j"$PSBOOT_JOBS" &&
    make -s install_sw)
(cd libnl*/ && ./configure -q --prefix="$s" --disable-shared --enable-static --disable-cli &&
    make -s -j"$PSBOOT_JOBS" && make -s install)
PKG_CONFIG_PATH="$s/lib/pkgconfig" CPATH="$s/include" LIBRARY_PATH="$s/lib" bash build/hostap.sh work/hostap
[ ! -d linux ] || export KERNEL_TREE="$PWD/linux"
bash build/kernel.sh work/kernel
PSBOOT_HOSTAP=work/hostap sh build/psboot.sh "$arch" work/kernel work/release
