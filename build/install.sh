#!/bin/sh
# psboot-install, psboot's own installer, static on musl as build/rust.sh builds psboot's programs. Apart from
# them: the psboot-blk feature it adds partitions with, write, would otherwise reach psboot, which writes no
# partition table. Its TLS has C in it: musl-gcc (Debian's and Ubuntu's musl-tools) compiles it.
# Usage: build/install.sh x86_64|aarch64 -> target/<arch>-unknown-linux-musl/release/psboot-install
#   PSBOOT_FEATURES=<feature>,...  psboot's, as build/rust.sh takes them: checked with them
#   PSBOOT_SOURCES=<dir>    build/sources.sh's downloads, no network (a Rust without musl's std: build/musl.sh)
set -eu
# shellcheck source-path=SCRIPTDIR source=names.sh
. "$(dirname "$0")/names.sh"
long FEATURES
m=$1-unknown-linux-musl
if command -v rustup > /dev/null; then
    rustup component add rust-src
    rustup target add "$m"
fi
export RUSTC_BOOTSTRAP=1
# shellcheck source-path=SCRIPTDIR source=musl.sh
. "$(dirname "$0")/musl.sh"
tree=$(cargo tree --locked -p psboot -p psboot-live -p psbootctl -p psboot-build -e features -i psboot-blk \
    ${PSBOOT_FEATURES:+--features "$(echo "$PSBOOT_FEATURES" | sed 's/[^,]*/psboot\/&/g')"})
case "$tree" in
*'psboot-blk feature "write"'*) echo "psboot-blk's write feature reaches psboot" >&2 && exit 1 ;;
esac
# The time built into it is the commit's: the same commit gives the same psboot-install, and the kernel bundle with it
# stays the same.
: "${SOURCE_DATE_EPOCH:=$(git log -1 --format=%ct 2> /dev/null)}"
export SOURCE_DATE_EPOCH
env "CC_$1_unknown_linux_musl=musl-gcc" RUSTFLAGS="-C force-unwind-tables=no -C relocation-model=static $musl" \
    cargo build --locked --release -p psboot-install --target "$m" \
    -Z build-std=std,panic_abort -Z build-std-features=optimize_for_size
