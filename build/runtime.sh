#!/bin/bash
# What psboot's installers unpack into RAM, a file system each in a tar.zst: runtime (build/runtime, with the install
# method, crates/install/psboot-method) and partitioner (build/partitioner).
# Usage: build/runtime.sh key runtime|partitioner -> "<base image, by digest> <key>": the key changes with the base
#   image and with what is built here, and is the same on every arch
# Usage: build/runtime.sh build runtime|partitioner <base image> <out.tar.zst>, for the arch it runs on
#   PODMAN="sudo podman"   how to run podman
set -euo pipefail
cd "$(dirname "$0")/.."
what=$2
case "$what" in
runtime) sources=(crates/install/psboot-method rust-toolchain.toml) ;;
partitioner) sources=() ;;
*) exit 2 ;;
esac
case "$1" in
key)
    base="$(sed -n 's/^FROM //p' "build/$what/Containerfile")"
    index="$(skopeo inspect --raw --retry-times 3 "docker://$base" | sha256sum | cut -d' ' -f1)"
    # The method's one crate that is not here; the rest of Cargo.lock is other programs'.
    libc="$(grep -A 2 '^name = "libc"$' Cargo.lock)"
    files="$(git ls-files "build/$what" build/runtime.sh "${sources[@]}" | LC_ALL=C sort | xargs sha256sum)"
    echo "${base%:*}@sha256:$index $(printf '%s\n' "$index" "$libc" "$files" | sha256sum | cut -c1-12)"
    ;;
build)
    read -ra podman <<<"${PODMAN:-podman}"
    dir="$(mktemp -d)"
    trap 'rm -rf "$dir"' EXIT
    cp "build/$what"/* "$dir/"
    if [ "$what" = runtime ]; then
        m="$(uname -m)-unknown-linux-musl"
        rustup target add "$m"
        cargo build --locked --release -p psboot-method --target "$m"
        cp "${CARGO_TARGET_DIR:-target}/$m/release/psboot-method" "$dir/method"
    fi
    "${podman[@]}" build -q --from "$3" -t "localhost/psboot-$what" "$dir"
    id="$("${podman[@]}" create "localhost/psboot-$what")"
    "${podman[@]}" export "$id" | zstd -q -T0 -19 -f -o "$4"
    "${podman[@]}" rm -f "$id" > /dev/null
    ls -l "$4"
    ;;
*) exit 2 ;;
esac
