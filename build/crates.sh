#!/bin/sh
# The crates from crates.io in what cargo builds, a line each: "<name> v<version> <licence>", some more than once.
# Usage: build/crates.sh <cargo tree's packages, features and targets> | images
#   images  those of plugins/, stub/ and winpe/, for both arches
set -eu
cd "$(dirname "$0")/.."
crates() {
    all=$(cargo tree -q --locked -e normal,no-proc-macro --prefix none -f '{p} {l}' "$@")
    echo "$all" | sed -e 's/ (\*)$//' -e '/^$/d' -e '/ (\//d'
}
if [ "$1" != images ]; then
    crates "$@"
    exit
fi
crates --manifest-path plugins/Cargo.toml --target x86_64-unknown-linux-gnu --target aarch64-unknown-linux-gnu
crates --manifest-path stub/Cargo.toml --target x86_64-unknown-uefi --target aarch64-unknown-uefi
crates --manifest-path winpe/Cargo.toml --target x86_64-pc-windows-msvc --target aarch64-pc-windows-msvc
