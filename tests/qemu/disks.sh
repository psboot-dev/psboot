# shellcheck shell=bash
# The disks and images that runs build for themselves.

# psboot's UKI as the default boot file on an ESP partition, a plugin in its psboot/; SB=1: signed, and two plugins.
uefi_disk() { # <kernel arguments>
    local sign=() esp="$W/boot.img@@1M"
    [ -z "${SB:-}" ] || [ "$SB" = setup ] || sign=(--secureboot-private-key "$W/db.key" --secureboot-certificate "$W/db.crt")
    ukify build --efi-arch "$EFI" ${STUB:+--stub "$STUB"} --linux "$PE" --uname "$KVER" --initrd "$W/psboot.img" --cmdline "$1" "${sign[@]}" --output "$W/psboot.efi" > /dev/null
    # The first in the file: an older bootctl reads that one.
    [ -z "${STUB:-}" ] || grep -a -m1 -o "#### LoaderInfo: [ -~]*" "$W/psboot.efi" | sed -n 1p |
        grep -q "^#### LoaderInfo: psboot-stub [0-9][^ ]* ####" ||
        { echo "uefi: no version for bootctl in psboot.efi"; exit 1; }
    fat_disk "$W/boot.img" 160 PSBOOT
    mmd -i "$esp" ::/EFI ::/EFI/BOOT ::/psboot ::/psboot/plugins
    mcopy -i "$esp" "$W/test.psb" ::/psboot/plugins/boot.psb
    [ -z "${SB:-}" ] || mcopy -i "$esp" "$W/signed.psb" "$W/unsigned.psb" ::/psboot/plugins/
    if [ -n "${STUB:-}" ]; then
        addon "$W/a.addon.efi" signed "${sign[@]}"
        addon "$W/b.addon.efi" unsigned
        mmd -i "$esp" ::/loader ::/loader/addons
        mcopy -i "$esp" "$W/a.addon.efi" "$W/b.addon.efi" ::/loader/addons/
    fi
    # CONSOLE_MODE: loader.conf's console-mode, which the stub sets before the kernel starts.
    if [ -n "${STUB:-}" ] && [ -n "${CONSOLE_MODE:-}" ]; then
        echo "console-mode $CONSOLE_MODE" > "$W/loader.conf"
        mcopy -i "$esp" "$W/loader.conf" ::/loader/loader.conf
    fi
    # EFI_SHELL=1: a file by the EFI shell's name at the top, which is all systemd-boot asks of one.
    [ -z "${EFI_SHELL:-}" ] || mcopy -i "$esp" "$W/test.psb" "::/shell$EFI.efi"
    # ESP_FILE: a file at the top (platforms' bundle/tests).
    [ -z "${ESP_FILE:-}" ] || mcopy -i "$esp" "$ESP_FILE" ::/
    # A drop-in driver, which the stub starts as the boot loader.
    if [ -n "${DRIVER:-}" ]; then
        mmd -i "$esp" ::/EFI/systemd ::/EFI/systemd/drivers
        mcopy -i "$esp" "$DRIVER" "::/EFI/systemd/drivers/test$EFI.efi"
    fi
    if [ "${SB:-}" = shim ]; then
        # Microsoft's keys start the distribution's shim, which starts psboot by the test's key in its MOK list.
        mcopy -i "$esp" "$SHIM" ::/EFI/BOOT/BOOTX64.EFI
        mcopy -i "$esp" "$W/psboot.efi" ::/EFI/BOOT/grubx64.efi
        virt-fw-vars -i "${OVMF%/*}/OVMF_VARS_4M.ms.fd" -o "$W/vars.fd" --add-mok "$KEY_OWNER" "$W/db.crt" > /dev/null 2>&1
        return
    fi
    mcopy -i "$esp" "$W/psboot.efi" "::/EFI/BOOT/$BOOTEFI"
    if [ -n "${SB:-}" ] && [ "$SB" != setup ]; then
        virt-fw-vars -i "$(vars_in)" -o "$W/vars.fd" --set-pk "$KEY_OWNER" "$W/db.crt" --add-kek "$KEY_OWNER" "$W/db.crt" \
            --add-db "$KEY_OWNER" "$W/db.crt" --sb > /dev/null 2>&1
    else
        vars
    fi
}

vars_in() {
    echo "${OVMF_VARS:-$(first "${OVMF%/*}"/OVMF_VARS_4M.fd "${OVMF%/*}"/AAVMF_VARS.fd)}"
}

vars() {
    cp "$(vars_in)" "$W/vars.fd"
    # BOOT_VARS=<virt-fw-vars' JSON>: with those.
    [ -z "${BOOT_VARS:-}" ] || virt-fw-vars -i "$(vars_in)" -o "$W/vars.fd" --set-json "$BOOT_VARS" > /dev/null 2>&1
}

# Windows as the windows plugin finds it: an ESP with EFI/Microsoft/Boot/bootmgfw.efi, here a UKI of the test's, and
# win.json, the boot option Windows makes for it in the firmware's variables (outside BootOrder, where OVMF leaves it be).
win_disk() {
    local esp="$W/win.img@@1M" guid=a1a1a1a1-b2b2-c3c3-d4d4-e5e5e5e5e5e5 file path
    utf16() { printf '%s\0' "$1" | iconv -t UTF-16LE | od -An -v -tx1 | tr -d ' \n'; }
    test_uki "$W/bootmgfw.efi" windows
    fat_disk "$W/win.img" 64 WIN
    mmd -i "$esp" ::/EFI ::/EFI/Microsoft ::/EFI/Microsoft/Boot
    mcopy -i "$esp" "$W/bootmgfw.efi" ::/EFI/Microsoft/Boot/bootmgfw.efi
    sfdisk -q --part-uuid "$W/win.img" 1 $guid
    # A hard drive node (partition 1 at 2048, of 64 MiB, by its GUID), the file's, the end.
    file="$(utf16 '\EFI\Microsoft\Boot\bootmgfw.efi')"
    path="04012a000100000000080000000000000000020000000000${guid//-/}0202"
    path+="0404$(printf '%02x00' $((${#file} / 2 + 4)))${file}7fff0400"
    printf '{"version":2,"variables":[{"name":"Boot0077","guid":"8be4df61-93ca-11d2-aa0d-00e098032b8c","attr":7,"data":"%s"}]}\n' \
        "01000000$(printf '%02x00' $((${#path} / 2)))$(utf16 'Windows Boot Manager')$path" > "$W/win.json"
}

# An EFI image psboot cannot boot itself in isos/ on FAT: its EFI/BOOT loader, and El Torito's that is not to start.
efi_iso_disk() {
    local esp="$W/isodisk.img@@1M" e
    rm -rf "$W/efiiso" "$W/eltorito.img"
    mkdir -p "$W/efiiso/EFI/BOOT"
    for e in chain eltorito; do test_uki "$W/$e.efi" $e; done
    mv "$W/chain.efi" "$W/efiiso/EFI/BOOT/$BOOTEFI"
    mformat -i "$W/eltorito.img" -C -T $(($(stat -c %s "$W/eltorito.efi") / 512 + 2048)) ::
    mmd -i "$W/eltorito.img" ::/EFI ::/EFI/BOOT
    mcopy -i "$W/eltorito.img" "$W/eltorito.efi" "::/EFI/BOOT/$BOOTEFI"
    cp "$W/eltorito.img" "$W/efiiso/efiboot.img"
    xorriso -as mkisofs -quiet -R -V PSBOOT_EFI -e efiboot.img -no-emul-boot -o "$W/win.iso" "$W/efiiso"
    fat_disk "$W/isodisk.img" 158 ISOS "$MS_DATA_TYPE"
    mmd -i "$esp" ::/isos
    mcopy -i "$esp" "$W/win.iso" ::/isos/win.iso
}

# Windows' installer ISO in isos/ on FAT: boot.wim (LZX), install.wim, boot.sdi; its boot manager a UKI of the test's.
setup_iso_disk() {
    local esp="$W/setupdisk.img@@1M"
    rm -rf "$W/setupiso" "$W/winpe"
    mkdir -p "$W/setupiso/EFI/BOOT" "$W/setupiso/sources" "$W/setupiso/boot" "$W/winpe/Windows/System32"
    test_uki "$W/setupiso/EFI/BOOT/$BOOTEFI" setup
    head -c 200000 "$PE" > "$W/winpe/Windows/System32/winpeshl.exe"
    seq 1 20000 > "$W/winpe/Windows/System32/setup.txt"
    wimlib-imagex capture "$W/winpe" "$W/setupiso/sources/boot.wim" "Windows Setup" --compress=LZX --boot > /dev/null
    head -c 1048576 /dev/urandom > "$W/setupiso/sources/install.wim"
    head -c 3170304 /dev/zero > "$W/setupiso/boot/boot.sdi"
    xorriso -as mkisofs -quiet -R -V PSBOOT_SETUP -o "$W/setup.iso" "$W/setupiso"
    fat_disk "$W/setupdisk.img" 94 SETUP "$MS_DATA_TYPE"
    mmd -i "$esp" ::/isos
    mcopy -i "$esp" "$W/setup.iso" ::/isos/setup.iso
}

# psboot on a FAT partition of an MBR disk, started by SYSLINUX.
bios_disk() { # <kernel arguments>
    rm -f "$W/fat.img" "$W/boot.img"
    truncate -s 127M "$W/fat.img"
    mkfs.vfat -n PSBOOT -h 2048 "$W/fat.img" > /dev/null
    syslinux --install "$W/fat.img"
    printf '%s\n' "DEFAULT psboot" "LABEL psboot" "  LINUX /vmlinuz" "  INITRD /psboot.img" "  APPEND $1" > "$W/syslinux.cfg"
    mcopy -i "$W/fat.img" "$VMLINUZ" ::/vmlinuz
    mcopy -i "$W/fat.img" "$W/psboot.img" "$W/syslinux.cfg" ::/
    truncate -s 128M "$W/boot.img"
    printf 'label: dos\nstart=2048, type=c, bootable\n' | sfdisk -q "$W/boot.img"
    dd if="$W/fat.img" of="$W/boot.img" bs=512 seek=2048 conv=notrunc status=none
    dd if="$SYSLINUX/mbr/mbr.bin" of="$W/boot.img" bs=440 count=1 conv=notrunc status=none
}

# A PC's disk: a btrfs root partition, its entries and plugins in subvolume root (Fedora's layout).
pc_disk() {
    local P="$W/pc/root"
    mkdir -p "$P/boot/loader/entries" "$P/psboot/plugins"
    cp "$PSBOOT_OUT/psboot-$ARCH-bt.psb" "$PSBOOT_OUT/psboot-$ARCH-net.psb" "$P/psboot/plugins/"
    [ ! -e "$PSBOOT_OUT/psboot-$ARCH-bootc.psb" ] || cp "$PSBOOT_OUT/psboot-$ARCH-bootc.psb" "$P/psboot/plugins/"
    # With the https plugin, a certificate of the test's own for its server.
    if [ -e "$PSBOOT_OUT/psboot-$ARCH-https.psb" ]; then
        cp "$PSBOOT_OUT/psboot-$ARCH-https.psb" "$P/psboot/plugins/"
        openssl req -x509 -newkey rsa:2048 -nodes -days 7 -subj /CN=psboot-test-ca -keyout "$W/ca.key" -out "$W/ca.crt" 2> /dev/null
        openssl req -newkey rsa:2048 -nodes -subj /CN=psboot-test -keyout "$W/https.key" 2> /dev/null |
            openssl x509 -req -CA "$W/ca.crt" -CAkey "$W/ca.key" -days 7 -out "$W/https.crt" \
                -extfile <(printf 'subjectAltName=IP:10.0.2.2\nextendedKeyUsage=serverAuth\n') 2> /dev/null
        printf '%s\n' "dir etc 755" "dir etc/psboot 755" "dir etc/psboot/certs 755" "file etc/psboot/certs/test.pem $W/ca.crt 644" |
            t cpio > "$P/psboot/plugins/certs.psb"
    fi
    cp "$VMLINUZ" "$P/boot/vmlinuz"
    cp "$W/final.img" "$P/boot/final.img"
    for v in 1 2; do
        printf '%s\n' "title psboot PC entry $v" "version $v" "linux /boot/vmlinuz" "initrd /boot/final.img" \
            "options console=$CON psboot-test=pc-$v" > "$P/boot/loader/entries/pc-$v.conf"
    done
    # No timeout: the run without psboot.menu= (board-locked) has systemd-boot's hidden menu.
    printf '%s\n' "beep yes" > "$P/boot/loader/loader.conf"
    truncate -s 200M "$W/pcroot.img"
    mkfs.btrfs -q -L pcroot --rootdir "$W/pc" --subvol root "$W/pcroot.img"
    truncate -s 256M "$W/pc.img"
    printf 'label: gpt\nstart=2048, size=409600, type=%s\n' "$ROOT_TYPE" | sfdisk -q "$W/pc.img"
    dd if="$W/pcroot.img" of="$W/pc.img" bs=512 seek=2048 conv=notrunc status=none
}

# An OCI image as files at <dir>/v2/test/: a gzip layer with kernel and busybox, a zstd one with whiteouts and kargs.d.
# Its modules: what the bootc plugin's live /init loads, and what a stored image's live files take.
registry() { # <dir>
    local r="$1/v2/test" i="$W/image" a=amd64 l=() d m
    [ "$ARCH" = aarch64 ] && a=arm64
    mkdir -p "$r/manifests" "$r/blobs" "$i/1/bin" "$i/1/etc/opaque" "$i/1/usr/lib/modules/$KVER" "$i/2/sbin" \
        "$i/2/etc/opaque" "$i/2/usr/lib/bootc/kargs.d"
    cp "$BUSYBOX" "$i/1/bin/busybox"
    ln -s busybox "$i/1/bin/sh"
    cp "$VMLINUZ" "$i/1/usr/lib/modules/$KVER/vmlinuz"
    cp "$MODS/lib/modules/$KVER/modules.dep" "$i/1/usr/lib/modules/$KVER/"
    for m in loop squashfs overlay $(t live-modules); do modprobe -S "$KVER" -d "$MODS" --show-depends "$m" 2>/dev/null || true; done |
        awk '$1 == "insmod" {print $2}' | while read -r m; do
        d="$i/1/usr/lib/modules/$KVER/${m#*/lib/modules/"$KVER"/}"
        mkdir -p "${d%/*}"
        cp "$m" "$d"
    done
    touch "$i/1/etc/gone" "$i/1/etc/opaque/old" "$i/2/etc/.wh.gone" "$i/2/etc/opaque/.wh..wh..opq" "$i/2/etc/opaque/new"
    mkdir -p "$i/1/etc/skel"
    echo root:x:0:0::/root:/bin/sh > "$i/1/etc/passwd"
    printf '%s\n' root:x:0: wheel:x:10: > "$i/1/etc/group"
    echo 'root:!::0:99999:7:::' > "$i/1/etc/shadow"
    touch "$i/1/etc/skel/.profile"
    echo 'kargs = ["psboot-test=bootc"]' > "$i/2/usr/lib/bootc/kargs.d/10-test.toml"
    cat > "$i/2/sbin/init" <<'INIT'
#!/bin/sh
echo 1 > /proc/sys/kernel/printk
w=
[ -e /etc/gone ] || w=$w-gone
[ -e /etc/opaque/old ] || w=$w-opaque
[ -e /etc/opaque/new ] && w=$w-new
touch /written && w=$w-rw
grep -q "^psboot:x:1000:1000::/home/psboot:/bin/sh$" /etc/passwd && grep -q "^wheel:x:10:psboot$" /etc/group &&
    grep -q '^psboot:\$6\$' /etc/shadow && [ "$(stat -c %u /home/psboot/.profile)" = 1000 ] && w=$w-user
# The layers under the root, the kernel's checksum through them, and the files the loop devices read.
l="$(grep " / " /proc/mounts | grep -o "lowerdir=[^,]*")"
echo "PSBOOT-QEMU-LIVE $l $(md5sum /usr/lib/modules/*/vmlinuz | cut -c1-32) $(cat /sys/block/loop*/loop/backing_file 2>/dev/null | tr "\n" " ")"
echo "PSBOOT-QEMU-BOOTC $(grep " / " /proc/mounts | cut -d" " -f3) $w $(cat /proc/cmdline)"
# The modules of the kernel it runs on: the image's, or psboot's for one with none.
echo "PSBOOT-QEMU-KERNEL $(uname -r) $(grep -c . "/lib/modules/$(uname -r)/modules.dep")"
sleep 1
poweroff -f
INIT
    chmod 755 "$i/2/sbin/init"
    tar -C "$i/1" --owner=0 --group=0 --format=gnu -cf - . | gzip -n > "$W/layer1"
    tar -C "$i/2" --owner=0 --group=0 --format=pax -cf - . | zstd -q > "$W/layer2"
    blob() { # <file> <media type>: its descriptor
        local d
        d="sha256:$(sha256sum "$1" | cut -d" " -f1)"
        cp "$1" "$r/blobs/$d"
        printf '{"mediaType": "%s", "digest": "%s", "size": %s%s}' "$2" "$d" "$(stat -c %s "$1")" "${3:-}"
    }
    l+=("$(blob "$W/layer1" application/vnd.oci.image.layer.v1.tar+gzip)")
    l+=("$(blob "$W/layer2" application/vnd.oci.image.layer.v1.tar+zstd)")
    echo "{\"architecture\": \"$a\", \"os\": \"linux\"}" > "$W/config"
    d="$(blob "$W/config" application/vnd.oci.image.config.v1+json)"
    m=application/vnd.oci.image.manifest.v1+json
    echo "{\"schemaVersion\": 2, \"mediaType\": \"$m\", \"config\": $d, \"layers\": [${l[0]}, ${l[1]}]}" > "$W/manifest"
    d="$(blob "$W/manifest" "$m" ", \"platform\": {\"architecture\": \"$a\", \"os\": \"linux\"}")"
    mv "$r/blobs/$(echo "$d" | grep -o "sha256:[0-9a-f]*")" "$r/manifests/"
    echo "{\"schemaVersion\": 2, \"mediaType\": \"application/vnd.oci.image.index.v1+json\", \"manifests\": [$d]}" \
        > "$W/index"
    cp "$W/index" "$r/manifests/latest"
    cp "$W/index" "$r/manifests/sha256:$(sha256sum "$W/index" | cut -d" " -f1)"
    # plain: the same with no kernel and no index.
    r="$1/v2/plain"
    mkdir -p "$r/manifests" "$r/blobs"
    rm -rf "$i/p" && cp -a "$i/1" "$i/p" && rm -r "$i/p/usr/lib/modules"
    tar -C "$i/p" --owner=0 --group=0 --format=gnu -cf - . | gzip -n > "$W/plain1"
    l=("$(blob "$W/plain1" application/vnd.oci.image.layer.v1.tar+gzip)" "$(blob "$W/layer2" application/vnd.oci.image.layer.v1.tar+zstd)")
    d="$(blob "$W/config" application/vnd.oci.image.config.v1+json)"
    echo "{\"schemaVersion\": 2, \"mediaType\": \"$m\", \"config\": $d, \"layers\": [${l[0]}, ${l[1]}]}" > "$r/manifests/latest"
}

# The test image from registry's files served at <registry>, stored as an installer's store --live stores it, on
# a drive's FAT partition, with itself by its index's digest as the runtime; with <bytes>, its squashfs split into
# files of at most that.
live_disk() { # <disk> <registry> [<bytes>]
    local d="$W/livefs"
    rm -rf "$d" && mkdir "$d"
    PSBOOT_REGISTRY="$2" tl live-store "$d" registry.test/test:latest \
        "sha256:$(sha256sum "$W/index" | cut -d" " -f1)" ${3:+"$3"} > "$W/live-store.log" ||
        { echo "live: not stored"; tail -20 "$W/live-store.log"; exit 1; }
    grep -a "modules for the live /init\|squashfs: [0-9]* MiB" "$W/live-store.log"
    fat_disk "$1" 160 LIVE "$MS_DATA_TYPE"
    mcopy -s -i "$1@@1M" "$d/psboot" ::/
}

# A BIOS PC's disk: the MBR starts the shim in the BIOS boot partition, whose U-Boot boots the ESP's psboot.efi.
bios_pc_disk() { # <kernel arguments>
    rm -f "$W/pcesp.img" "$W/biospc.img"
    truncate -s 64M "$W/pcesp.img"
    mkfs.vfat -n PCESP "$W/pcesp.img" > /dev/null
    if [ -e "$PSBOOT_OUT/psboot-$ARCH.zip" ] || skipped "bios-pc: from the release's archive" "no psboot-$ARCH.zip in PSBOOT_OUT"; then
        # As the release says: the archive (build/esp.sh) unpacked at the ESP's top.
        rm -rf "$W/zip"
        unzip -q "$PSBOOT_OUT/psboot-$ARCH.zip" -d "$W/zip"
        cmp "$W/zip/EFI/BOOT/$BOOTEFI" "$PSBOOT_OUT/psboot-$ARCH.efi"
        mcopy -s -i "$W/pcesp.img" "$W/zip"/* ::/
    else
        mmd -i "$W/pcesp.img" ::/EFI ::/EFI/BOOT
        mcopy -i "$W/pcesp.img" "$PSBOOT_OUT/psboot-$ARCH.efi" "::/EFI/BOOT/$BOOTEFI"
    fi
    truncate -s 336M "$W/biospc.img"
    printf 'label: gpt\nstart=2048, size=4096, type=%s\nstart=6144, size=131072, type=uefi\nstart=137216, size=409600, type=%s\n' \
        "$BIOS_BOOT_TYPE" "$ROOT_TYPE" | sfdisk -q "$W/biospc.img"
    dd if="$W/pcesp.img" of="$W/biospc.img" bs=512 seek=6144 conv=notrunc status=none
    dd if="$W/pcroot.img" of="$W/biospc.img" bs=512 seek=137216 conv=notrunc status=none
    b bios "$W/biospc.img" "$UBOOT_SHIM" "$1"
}

# psbootctl as the UKI's shell script puts it in place: here, then in Linux under UEFI (psboot's kernel and minimal
# initramfs, another /init), where it installs psboot on an ESP with a boot entry, which the firmware then boots.
psbootctl_runs() {
    local d="$W/ctl" n=0
    rm -rf "$d" && mkdir -p "$d"
    PSBOOTCTL_DIR="$d/bin" sh "$PSBOOT_OUT/psboot-$ARCH.efi" --help > /dev/null
    cmp "$d/bin/psbootctl" "$PSBOOT_OUT/psbootctl-$ARCH" || { echo "psbootctl: not the UKI's"; exit 1; }
    truncate -s 64M "$d/disk.img" && truncate -s 48M "$d/esp.img"
    local part=6b6f6f74-0000-4000-8000-000000000001
    printf 'label: gpt\nstart=2048, size=98304, type=uefi, uuid=%s\nstart=100352, size=16384\n' "$part" | sfdisk -q "$d/disk.img"
    # Non-volatile: the firmware takes no other new variable from a running system.
    { printf '\7\0\0\0' && printf %s "${part^^}" | iconv -t UTF-16LE && printf '\0\0'; } > "$d/part"
    mkfs.vfat "$d/esp.img" > /dev/null && mmd -i "$d/esp.img" ::/EFI
    dd if="$d/esp.img" of="$d/disk.img" bs=512 seek=2048 conv=notrunc status=none
    truncate -s 8M "$d/root.img" && mkfs.vfat "$d/root.img" > /dev/null
    dd if="$d/root.img" of="$d/disk.img" bs=512 seek=100352 conv=notrunc status=none
    cat > "$d/init" <<'EOF'
#!/bin/busybox sh
/bin/busybox --install -s /bin
mount -t proc proc /proc && mount -t sysfs sys /sys && mount -t devtmpfs dev /dev
for m in virtio_pci virtio_blk vfat nls_cp437 nls_iso8859_1 efivarfs; do modprobe $m 2> /dev/null; done
mount -t efivarfs efivarfs /sys/firmware/efi/efivars
mkdir /efi && mount -t vfat /dev/vda1 /efi && sh /psboot.efi install && /usr/local/bin/psbootctl status && echo PSBOOTCTL-INSTALLED
cmp /efi/psboot/cache/icons/uuid=logo,@-e5c2767b.png /usr/share/pixmaps/ctl.png && echo PSBOOTCTL-LOGO
umount /efi
# No ESP mounted: the one on the root's disk.
mkdir /sysroot && mount -t vfat /dev/vda2 /sysroot
/usr/local/bin/psbootctl update /psboot.efi | sed 's/^/PSBOOTCTL-ROOT /'
umount /sysroot
# Else the one psboot was started from, by its variable.
mkdir -p /dev/disk/by-partuuid && ln -s /dev/vda1 /dev/disk/by-partuuid/6b6f6f74-0000-4000-8000-000000000001
cat /part > /sys/firmware/efi/efivars/LoaderDevicePartUUID-4a67b082-0a4c-41cf-b6c7-440b29bb8c4f
/usr/local/bin/psbootctl update /psboot.efi | sed 's/^/PSBOOTCTL-UPDATE /'
poweroff -f
EOF
    echo LOGO=ctl > "$d/os-release" && printf '\211PNG' > "$d/logo.png"
    printf '%s\n' "dir usr 755" "dir usr/share 755" "dir usr/share/pixmaps 755" "file usr/share/pixmaps/ctl.png $d/logo.png 644" \
        "dir etc 755" "file etc/os-release $d/os-release 644" "file init $d/init 755" "file part $d/part 644" "file psboot.efi $PSBOOT_OUT/psboot-$ARCH.efi 644" | t cpio > "$d/ctl.cpio"
    # The kernel takes a cpio after a compressed one only at a multiple of 4.
    cp "$PSBOOT_OUT/$MINIMAL.initrd" "$d/initrd" && truncate -s %4 "$d/initrd" && cat "$d/ctl.cpio" >> "$d/initrd"
    vars
    local fw=(-drive "if=pflash,format=raw,unit=0,readonly=on,file=$OVMF" -drive "if=pflash,format=raw,unit=1,file=$W/vars.fd")
    timeout 300 "${QEMU[@]}" -m 2048 -smp 2 -no-reboot -display none -drive "file=$d/disk.img,format=raw,if=virtio" "${fw[@]}" \
        -kernel "$PSBOOT_OUT/psboot-$ARCH.linux" -initrd "$d/initrd" -append "console=$CON root=UUID=logo rootflags=subvol=@" \
        -serial "file:$OUT/psbootctl.log" || :
    grep -aq PSBOOTCTL-INSTALLED "$OUT/psbootctl.log" || { echo "psbootctl: not installed"; tail -30 "$OUT/psbootctl.log"; exit 1; }
    grep -aE "^(Boot[0-9A-F]{4}|  /efi|PSBOOTCTL-UPDATE|PSBOOTCTL-ROOT)" "$OUT/psbootctl.log" | tr -d '\r'
    grep -aq "PSBOOTCTL-UPDATE .*/EFI/psboot/psboot.efi: the same" "$OUT/psbootctl.log" ||
        { echo "psbootctl: the ESP psboot was started from not found"; tail -30 "$OUT/psbootctl.log"; exit 1; }
    grep -aq "PSBOOTCTL-ROOT .*/EFI/psboot/psboot.efi: the same" "$OUT/psbootctl.log" ||
        { echo "psbootctl: the ESP on the root's disk not found"; tail -30 "$OUT/psbootctl.log"; exit 1; }
    grep -aq PSBOOTCTL-LOGO "$OUT/psbootctl.log" || { echo "psbootctl: the system's logo not kept"; tail -30 "$OUT/psbootctl.log"; exit 1; }
    "${QEMU[@]}" -m 2048 -smp 2 -display none -drive "file=$d/disk.img,format=raw,if=virtio" "${fw[@]}" \
        -serial "file:$OUT/psbootctl-boot.log" -pidfile "$d/pid" -daemonize
    until grep -aq 'starting Boot[0-9A-F]* "psboot" from HD(1,GPT,' "$OUT/psbootctl-boot.log"; do
        [ $((n += 1)) -lt 60 ] || { kill "$(cat "$d/pid")"; echo "psbootctl: the firmware did not start it"; grep -a BdsDxe "$OUT/psbootctl-boot.log"; exit 1; }
        sleep 1
    done
    kill "$(cat "$d/pid")"
    echo "psbootctl: $(grep -ao 'starting Boot[0-9A-F]* "psboot" from [^ ]*' "$OUT/psbootctl-boot.log" | head -1)"
}

# psbootctl on BIOS PCs: Linux without UEFI installs psboot on four disks, whose MBRs then start it and it an entry on
# them, with its config, each on another controller:
#   esp   GPT, an ESP; psboot.efi copied anew since, and the boot code updated
#   xfs   GPT, /boot, on a controller U-Boot has no driver for; installed, removed, and installed again
#   btrfs GPT, /boot in the subvolume root, which only U-Boot reads
#   ext4  MBR, /boot a directory; psboot.efi copied anew, and what was in its blocks overwritten: U-Boot reads it
bios_installs() {
    local d="$W/installs" n by want at dev=() drives=() pids=()
    mkdir -p "$d/tree/root/boot"
    cat > "$d/init" <<'EOF'
#!/bin/busybox sh
/bin/busybox --install -s /bin
mount -t proc proc /proc && mount -t sysfs sys /sys && mount -t devtmpfs dev /dev
for m in virtio_pci virtio_blk vfat nls_cp437 nls_iso8859_1 xfs btrfs ext4; do modprobe $m 2> /dev/null; done
mkdir -p /boot/efi /m
failed() { echo "BIOS-INSTALLS failed: $*"; poweroff -f; }
entry() { # <directory> <name> [<the directory on its file system>]
    mkdir -p $1/loader/entries && cp /vmlinuz /final.img $1/
    printf '%s\n' "title $2" "linux $3/vmlinuz" "initrd $3/final.img" "options console=ttyS0 psboot-test=$2" > $1/loader/entries/$2.conf
}
again() { # <directory>: psboot.efi in other blocks
    mv $1/EFI/psboot $1/EFI/was && mkdir $1/EFI/psboot && cp $1/EFI/was/psboot.efi $1/EFI/psboot/ && sync
}
start() { dd if=$1 bs=1M count=2 2> /dev/null | md5sum; }
installed() { # <disk> <how>
    psbootctl status | tee /dev/console | grep -q "$1: its MBR starts .*/EFI/psboot/psboot.efi, $2" || failed "$1: not $2"
}

mount -t vfat /dev/vda2 /boot/efi && mkdir /boot/efi/EFI && entry /boot/efi esp || failed esp
psbootctl install /psboot/psboot.efi && failed "esp: without a disk"
psbootctl install /psboot/psboot.efi /dev/vda2 && failed "esp: on a partition"
psbootctl install /psboot/psboot.efi /dev/vdb && failed "esp: on another disk"
psbootctl install /psboot/psboot.efi /dev/vda || failed "esp: install"
again /boot/efi
installed /dev/vda "but not as it is there now"
psbootctl update /psboot/psboot.efi || failed "esp: update"
installed /dev/vda "by its blocks, else by U-Boot"
psbootctl config set psboot-test.config=1
umount /boot/efi && rmdir /boot/efi

mount -t xfs /dev/vdb2 /boot && entry /boot xfs || failed xfs
before=$(start /dev/vdb)
psbootctl install /dev/vdb /psboot/psboot.efi || failed "xfs: install"
[ "$before" != "$(start /dev/vdb)" ] && psbootctl remove && [ ! -e /boot/EFI/psboot ] || failed "xfs: remove"
[ "$before" = "$(start /dev/vdb)" ] || failed "xfs: not the boot code from before"
psbootctl install /psboot/psboot.efi /dev/vdb && psbootctl install /psboot/psboot.efi || failed "xfs: again"
installed /dev/vdb "by its blocks only"
psbootctl config set psboot-test.config=1
umount /boot

mount -t btrfs -o subvol=root /dev/vdc2 /m && mount --bind /m/boot /boot && entry /boot btrfs /boot || failed btrfs
psbootctl install /psboot/psboot.efi /dev/vdc || failed "btrfs: install"
installed /dev/vdc "by U-Boot only"
psbootctl config set psboot-test.config=1
umount /boot && umount /m

mount -t ext4 /dev/vdd1 /m && mkdir /m/boot && mount --bind /m/boot /boot && entry /boot ext4 /boot || failed ext4
psbootctl install /psboot/psboot.efi /dev/vdd || failed "ext4: install"
installed /dev/vdd "by its blocks, else by U-Boot"
psbootctl config set psboot-test.config=1
again /boot
umount /boot && umount /m
echo BIOS-INSTALLS-DONE
sleep 1
poweroff -f
EOF
    printf '%s\n' "file init $d/init 755" "dir usr 755" "dir usr/bin 755" "file usr/bin/psbootctl $PSBOOT_OUT/psbootctl-$ARCH 755" "dir psboot 755" \
        "file psboot/psboot.efi $PSBOOT_OUT/psboot-$ARCH.efi 644" "file psboot/uboot-shim $UBOOT_SHIM 644" \
        "file vmlinuz $VMLINUZ 644" "file final.img $W/final.img 644" | t cpio > "$d/ctl.cpio"
    cp "$PSBOOT_OUT/$MINIMAL.initrd" "$d/initrd" && truncate -s %4 "$d/initrd" && cat "$d/ctl.cpio" >> "$d/initrd"
    for n in esp xfs btrfs ext4; do
        truncate -s 324M "$d/$n.img" && truncate -s 320M "$d/$n.part"
        case $n in
            esp) mkfs.vfat -F 32 "$d/$n.part" ;;
            xfs) mkfs.xfs -q "$d/$n.part" ;;
            btrfs) mkfs.btrfs -q --rootdir "$d/tree" --subvol root "$d/$n.part" ;;
            ext4) mkfs.ext4 -q "$d/$n.part" ;;
        esac > /dev/null
        if [ $n = ext4 ]; then
            printf 'label: dos\nstart=4096, size=655360, type=83\n'
        else
            printf 'label: gpt\nstart=2048, size=2048, type=%s\nstart=4096, size=655360, type=%s\n' "$BIOS_BOOT_TYPE" \
                "$([ $n = esp ] && echo "$ESP_TYPE" || echo "$LINUX_TYPE")"
        fi | sfdisk -q "$d/$n.img"
        dd if="$d/$n.part" of="$d/$n.img" bs=2M seek=1 conv=notrunc,sparse status=none
        drives+=(-drive "file=$d/$n.img,format=raw,if=virtio")
    done
    timeout 300 "${QEMU[@]}" -m 2048 -smp 2 -no-reboot -display none "${drives[@]}" -kernel "$PSBOOT_OUT/psboot-$ARCH.linux" \
        -initrd "$d/initrd" -append "console=$CON" -serial "file:$OUT/bios-installs.log" || :
    grep -aq BIOS-INSTALLS-DONE "$OUT/bios-installs.log" ||
        { echo "bios-installs:"; tail -40 "$OUT/bios-installs.log"; exit 1; }
    # The first of psboot.efi's blocks in the boot code after the MBR (setup.S, extents); 1 MiB into them.
    at=$(od -An -tu8 -j $((512 + 4 * 512)) -N8 "$d/ext4.img")
    head -c 4096 /dev/urandom | dd of="$d/ext4.img" bs=512 seek=$((at + 2048)) conv=notrunc status=none
    for n in esp xfs btrfs ext4; do
        case $n in
            esp) dev=(-M q35 -device "ide-hd,drive=d") ;;
            xfs) dev=(-vga none -device virtio-scsi-pci -device "scsi-hd,drive=d") ;;
            btrfs) dev=(-device "nvme,drive=d,serial=psboot") ;;
            # RAM above 4 GiB: SeaBIOS puts another NVMe disk's BAR at the top of the CPU's addresses.
            ext4) dev=(-M q35 -m 3072 -device "ide-hd,drive=d" -drive "if=none,id=n,format=raw,file=null-co://,file.read-zeroes=on"
                -device "nvme,drive=n,serial=other") ;;
        esac
        timeout 300 "${QEMU[@]}" -m 2048 "${dev[@]}" -no-reboot -display none -serial "file:$OUT/bios-installs-$n.log" \
            -drive "file=$d/$n.img,format=raw,if=none,id=d" &
        pids+=($!)
    done
    wait "${pids[@]}" || :
    for n in esp xfs btrfs ext4; do
        by=blocks want=blocks
        ! grep -aq "Booting: Label: psboot Device path" "$OUT/bios-installs-$n.log" || by=U-Boot
        [ $n = esp ] || [ $n = xfs ] || want=U-Boot
        grep -aqE "PSBOOT-QEMU-FINAL.*psboot-test=$n .*psboot-test.config=1" "$OUT/bios-installs-$n.log" && [ $by = $want ] ||
            { echo "bios-installs-$n: by $by, not by $want, or not its entry with psboot's config"; tail -c 3000 "$OUT/bios-installs-$n.log"; exit 1; }
        echo "bios-installs-$n: psboot.efi by $by, then the disk's entry"
    done
}
