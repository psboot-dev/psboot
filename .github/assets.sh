#!/bin/sh
# What a GitHub release lists: psboot-<arch>.zip of the builds' files in <dir>, and their SHA256SUMS, in <out>. The
# other files are in the build's artifact and on ghcr.io (docs/files.md).
# Usage: .github/assets.sh <dir> <out>
set -eu
mkdir -p "$2"
for arch in x86_64 aarch64; do
    cp "$1/psboot-$arch.zip" "$2/"
done
cd "$2"
sha256sum -- *.zip > SHA256SUMS
ls -l
