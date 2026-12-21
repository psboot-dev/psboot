# shellcheck shell=sh disable=SC2154,SC2034 # m is set by the script that sources this, which reads musl
# Sourced by build/rust.sh and build/install.sh, with m=<arch>-unknown-linux-musl: leaves in $musl the rustc flags a
# static program for $m links with. None with a Rust that has musl's std (rustup's).
#   PSBOOT_SOURCES=<dir: build/sources.sh's downloads, no network>
musl=
if ! ls "$(rustc --print target-libdir --target "$m")"/libstd-*.rlib > /dev/null 2>&1; then
    # A Rust without musl's std (a distribution's): std from rust-src, its libunwind too, linked by musl-gcc.
    u=$(realpath -m "${CARGO_TARGET_DIR:-target}/$m-unwind") src=$(rustc --print sysroot)/lib/rustlib/src/rust/src/llvm-project/libunwind
    mkdir -p "$u"
    if [ ! -d "$src" ]; then
        # Fedora's rust-src leaves LLVM out: libunwind's last release of its own.
        l=$(dirname "$0")/versions t=$u/libunwind.tar.xz
        v=$(awk '$1 == "libunwind" { print $2 }' "$l") sum=$(awk '$1 == "libunwind" { print $3 }' "$l")
        if [ -n "${PSBOOT_SOURCES:-}" ]; then
            cp "$PSBOOT_SOURCES/libunwind-$v.src.tar.xz" "$t"
        else
            curl -sSfL "https://github.com/llvm/llvm-project/releases/download/llvmorg-$v/libunwind-$v.src.tar.xz" -o "$t"
        fi
        echo "$sum  $t" | sha256sum -c --quiet
        tar -xJf "$t" -C "$u" && src=$u/libunwind-$v.src
    fi
    f="-O2 -fno-exceptions -funwind-tables -fvisibility=hidden -D_LIBUNWIND_IS_NATIVE_ONLY -DNDEBUG -I$src/include"
    # shellcheck disable=SC2086 # $f is a list of flags
    for c in UnwindLevel1.c UnwindLevel1-gcc-ext.c Unwind-sjlj.c UnwindRegistersRestore.S UnwindRegistersSave.S; do
        musl-gcc $f -std=c99 -c "$src/src/$c" -o "$u/$c.o"
    done
    # shellcheck disable=SC2086 # $f is a list of flags
    musl-gcc -x c++ $f -std=c++17 -fno-rtti -nostdinc++ -c "$src/src/libunwind.cpp" -o "$u/libunwind.cpp.o"
    rm -f "$u/libunwind.a" && ar rcs "$u/libunwind.a" "$u"/*.o
    musl="-C linker=musl-gcc -C link-self-contained=no -L $u"
    export "CC_$(echo "$m" | tr - _)=musl-gcc"
fi
