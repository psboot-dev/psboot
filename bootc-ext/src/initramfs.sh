#!/bin/sh
# Run by the image's initramfs once the root is on /sysroot; see src/bootc.rs in bootc-ext.
for script in "${0%/*}"/initramfs.d/*; do
    [ ! -f "$script" ] || /bin/sh "$script" /sysroot || echo "bootc-ext: $script failed" >&2
done
