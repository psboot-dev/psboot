#!/bin/sh
# psboot's programs small, as they go in every UKI and plugin: std (or core and alloc) built with them for size,
# no unwind tables (a panic aborts); psboot, psboot-live and psbootctl static on musl, not PIE, and so psboot-build,
# which then runs on any Linux of its machine's (in Alpine, on glibc).
# Usage: build/rust.sh x86_64|aarch64
#        -> target/<arch>-unknown-linux-musl/release/{psboot,psboot-live,psbootctl,psboot-build},
#           plugins/target/<arch>-unknown-linux-gnu/release/*.so
#   PSBOOT_FEATURES=<feature>,...  psboot's cargo features besides its default ones (install: a platform's that ships psboot-install)
#   PSBOOT_CRATE=<Cargo.toml>  a platform's own psboot, whose program is named psboot too, built in place of psboot's with the
#                         features it names itself
set -eu
m=$1-unknown-linux-musl g=$1-unknown-linux-gnu
if command -v rustup > /dev/null; then
    rustup component add rust-src
    rustup target add "$m" "$g"
fi
export RUSTC_BOOTSTRAP=1
# shellcheck source-path=SCRIPTDIR source=musl.sh
. "$(dirname "$0")/musl.sh"
build() {
    RUSTFLAGS="-C force-unwind-tables=no -C relocation-model=static $musl" \
        cargo build --locked --release --target "$m" "$@" \
        -Z build-std=std,panic_abort -Z build-std-features=optimize_for_size
}
if [ -n "${PSBOOT_CRATE:-}" ]; then
    build -p psboot-live -p psbootctl -p psboot-build
    build --manifest-path "$PSBOOT_CRATE" --bin psboot --target-dir "${CARGO_TARGET_DIR:-target}"
else
    build -p psboot -p psboot-live -p psbootctl -p psboot-build \
        ${PSBOOT_FEATURES:+--features "$(echo "$PSBOOT_FEATURES" | sed 's/[^,]*/psboot\/&/g')"}
fi
RUSTFLAGS="-C force-unwind-tables=no" cargo build --locked --release --manifest-path plugins/Cargo.toml --target "$g" \
    -Z build-std=core,alloc -Z build-std-features=optimize_for_size
