#!/bin/sh
# Builds a program of the firmware that has psboot's menu. Rust's own UEFI target for x86_64 has no SSE: pictures
# take 6 times as long and png does not compile; the firmware has it on (UEFI 2.3.4.2), so this one's has too.
# Usage: build/uefi.sh x86_64|aarch64 <Cargo.toml> [<cargo's flags>]
#        -> <its target>/<arch>-psboot-uefi/release/*.efi
set -eu
arch=$1 manifest=$2
shift 2
! command -v rustup > /dev/null || rustup component add rust-src
export RUSTC_BOOTSTRAP=1
t=$(mktemp -d)
trap 'rm -rf "$t"' EXIT
rustc -Z unstable-options --print target-spec-json --target "$arch-unknown-uefi" |
    sed -e 's/-sse,+soft-float/+sse,+sse2/' -e '/"rustc-abi"/d' -e '/"is-builtin"/d' > "$t/$arch-psboot-uefi.json"
spec=
! cargo -Z help | grep -q json-target-spec || spec=1
# No locations in panics: they would bring the build's paths into the image.
cargo build --locked --release --manifest-path "$manifest" --target "$t/$arch-psboot-uefi.json" \
    --config "target.'cfg(target_os = \"uefi\")'.rustflags = [\"-Zlocation-detail=none\"]" \
    ${spec:+-Z json-target-spec} -Z build-std=std,panic_abort "$@"
