# shellcheck shell=bash disable=SC2015 # A && B || C: the run fails when either check does
# BIOS, GRUB's entries, U-Boot, the TPM, LUKS and Secure Boot.
if [ "$ARCH" != aarch64 ] && group misc && have bios SYSLINUX; then
    FW=bios run bios "PSBOOT-QEMU-FINAL.*psboot-test=final" "psboot.root=LABEL=kroot"
fi
# A root without BLS entries, as Debian has it with GRUB: its grub.cfg's entries, by the ids psboot gives them.
# The first is the submenu's again, and another system's entry (os-prober's) is not this root's: recovery is @2.
if [ "$ARCH" != aarch64 ] && group misc; then
    D="$W/deb" U=5e0f7a1c-22d3-4a35-9c42-0d6a8f3b71e9 K=6.1.0-18-amd64
    mkdir -p "$D/boot/grub" "$D/etc"
    echo 'PRETTY_NAME="psboot test GNU/Linux"' > "$D/etc/os-release"
    cp "$VMLINUZ" "$D/boot/vmlinuz-$K"
    cp "$W/final.img" "$D/boot/initrd.img-$K"
    deb_entry() { # <title> <file system> <kernel arguments>
        printf "menuentry '%s' --class debian {\n\tsearch --no-floppy --fs-uuid --set=root %s\n" "$1" "$2"
        printf '\tlinux\t/boot/vmlinuz-%s root=UUID=%s ro %s\n\tinitrd\t/boot/initrd.img-%s\n}\n' "$K" "$2" "$3" "$K"
    }
    {
        deb_entry "Debian GNU/Linux" "$U" "console=$CON psboot-test=unlisted-1"
        echo "submenu 'Advanced options for Debian GNU/Linux' {"
        deb_entry "Debian GNU/Linux, with Linux $K" "$U" "console=$CON psboot-test=unlisted-1"
        deb_entry "Another system (on /dev/vdz1)" 00000000-0000-4000-8000-000000000000 "console=$CON psboot-test=other"
        deb_entry "Debian GNU/Linux, with Linux $K (recovery mode)" "$U" "console=$CON psboot-test=unlisted-2 single"
        echo "}"
    } > "$D/boot/grub/grub.cfg"
    truncate -s 64M "$W/deb.img"
    mkfs.ext4 -q -L kdeb -U "$U" -d "$D" "$W/deb.img"
    WRITTEN="$W/deb.img" run unlisted "PSBOOT-QEMU-FINAL.* root=UUID=$U ro .*psboot-test=unlisted-2 single" \
        "psboot.root=LABEL=kdeb psboot.entry=auto-linux-vmlinuz-$K@2"
    # Both are one item in the menu, of the first; the other is among its versions.
    WRITTEN="$W/deb.img" KEYS=m STEPS="psboot: Debian GNU/Linux: 2 versions:down,ret" \
        run versions "PSBOOT-QEMU-FINAL.* root=UUID=$U ro .*psboot-test=unlisted-2 single" "psboot.root=LABEL=kdeb"
    # A boot partition with Limine's configuration and the kernel, one file of it named by the partition's GUID.
    U=6b6f6f74-0000-4000-8000-000000000003
    fat_disk "$W/limine.img" 160 KLIMINE
    sfdisk -q --part-uuid "$W/limine.img" 1 "$U"
    limine_entry() { # <name> <psboot-test value>
        printf '//%s\nprotocol: linux\npath: boot():/vmlinuz\nmodule_path: guid(%s):/final.img\ncmdline: %s psboot-test=%s\n' \
            "$1" "$U" "console=$CON" "$2"
    }
    {
        printf '%s\n' "default_entry: Test OS/Snapshots/one" "/+Test OS"
        limine_entry linux limine-1
        printf '%s\n' "//Snapshots"
        limine_entry /one limine-2
    } > "$W/limine.conf"
    mcopy -i "$W/limine.img@@1M" "$VMLINUZ" ::/vmlinuz
    mcopy -i "$W/limine.img@@1M" "$W/final.img" "$W/limine.conf" ::/
    WRITTEN="$W/limine.img" run limine "PSBOOT-QEMU-FINAL.*psboot-test=limine-2" "psboot.root=LABEL=KLIMINE"
fi
# The boot's times as systemd-analyze reads them where there is no ACPI FPDT: psboot-stub's start, then the entry's
# kernel's, which psboot sets.
loader_times() { # <name>
    local x y
    x=$(said "$1" | sed -n "s/.*PSBOOT-QEMU-VAR LoaderTimeInitUSec=\([0-9]*\).*/\1/p")
    y=$(said "$1" | sed -n "s/.*PSBOOT-QEMU-VAR LoaderTimeExecUSec=\([0-9]*\).*/\1/p")
    [ -n "$x" ] && [ -n "$y" ] && [ "$y" -gt "$x" ] ||
        { echo "$1: no LoaderTimeInitUSec and later LoaderTimeExecUSec"; grep -a "LoaderTime" "$OUT/$1.log"; exit 1; }
}
if [ -n "${UBOOT_SHIM:-}" ] && [ "$ARCH" != aarch64 ]; then
    # Without UEFI, with the uefi plugin: U-Boot gives the entry UEFI, its initrd the unit that keeps the variables.
    UEFI_FILES=("dir /usr 755" "dir /usr/lib 755" "dir /usr/lib/psboot 755" "file /usr/lib/psboot/uboot-shim $UBOOT_SHIM 644"
        "file /usr/lib/psboot/efivars $HERE/../crates/tools/psboot-build/sets/uefi/files/usr/lib/psboot/efivars 644")
    printf '%s\n' "${UEFI_FILES[@]}" | t cpio > "$W/uefi.cpio"
    cat "$W/psboot.img" "$W/uefi.cpio" > "$W/psboot-uefi.img"
fi
if [ "$ARCH" != aarch64 ] && group misc && have "uboot, wrap, wrap-uki, wrap-more" UBOOT_SHIM; then
    INITRD="$W/psboot-uefi.img" run uboot "PSBOOT-QEMU-FINAL.*psboot-test=final" "psboot.root=LABEL=kroot"
    told uboot -E "PSBOOT-QEMU-EFIVARS ExecStart=/bin/sh /usr/lib/psboot/efivars setup boot/psboot UUID=[0-9a-f-]{36}" &&
        ! told uboot "PSBOOT-QEMU-FINAL.* init=" || { echo "uboot: no efivars unit in the initrd"; exit 1; }
    grep -aE "efi: EFI v.* by Das U-Boot" "$OUT/uboot.log" || { echo "uboot: no UEFI from U-Boot"; exit 1; }
    # The shim first, psboot (kernel and initramfs, then a UKI) as its initrd; the entry keeps U-Boot's UEFI.
    wrap() { # <name> <initrd>
        KERNEL="$UBOOT_SHIM" INITRD="$2" run "$1" "PSBOOT-QEMU-FINAL.*psboot-test=final" "psboot.root=LABEL=kroot"
        [ "$(grep -acE "efi: EFI v.* by Das U-Boot" "$OUT/$1.log")" -ge 2 ] && ! told "$1" "booting through UEFI" &&
            told "$1" "PSBOOT-QEMU-EFIVARS ExecStart=" || { echo "$1: not booted by psboot under U-Boot's UEFI"; exit 1; }
    }
    cat "$KERNEL" "$W/psboot-uefi.img" > "$W/wrap.rd"
    wrap wrap "$W/wrap.rd"
    if [ -n "${STUB:-}" ]; then
        # Two profiles: "@1" before U-Boot's arguments boots the second, as systemd-stub's.
        ukify build --efi-arch "$EFI" --profile "ID=second" --output "$W/second.efi" > /dev/null
        ukify build --efi-arch "$EFI" --stub "$STUB" --linux "$PE" --uname "$KVER" --initrd "$W/psboot.img" --profile "ID=first" \
            --join-profile "$W/second.efi" --output "$W/wrap.efi" > /dev/null
        cat "$W/uefi.cpio" "$W/wrap.efi" > "$W/wrap-uki.rd"
    else
        ukify build --efi-arch "$EFI" --linux "$PE" --uname "$KVER" --initrd "$W/psboot-uefi.img" --output "$W/wrap-uki.rd" > /dev/null
    fi
    PROFILE="${STUB:+@1 }" wrap wrap-uki "$W/wrap-uki.rd"
    [ -z "${STUB:-}" ] || told wrap-uki "PSBOOT-QEMU-VAR StubProfile=1" && ! grep -aq "Command line: @1" "$OUT/wrap-uki.log" ||
        { echo "wrap-uki: not its second profile"; grep -a "PSBOOT-QEMU-VAR\|Command line:" "$OUT/wrap-uki.log"; exit 1; }
    [ -z "${STUB:-}" ] || loader_times wrap-uki
    if [ -n "${STUB:-}" ] && told wrap-uki -E "efi: .*INITRD="; then
        echo "wrap-uki: psboot-stub did not start the kernel by its handover entry" && exit 1
    fi
    if have wrap-more STUB; then
        # An archive, the UKI, then a compressed archive with zeros to a multiple of 4: the shim moves the first
        # behind the rest, and the UKI's kernel unpacks both after its own initrd.
        ukify build --efi-arch "$EFI" --stub "$STUB" --linux "$PE" --uname "$KVER" --initrd "$W/psboot.img" --output "$W/more.efi" > /dev/null
        echo "file /psboot-test-more-cpio $W/init 644" | t cpio > "$W/more.cpio"
        printf '%s\n' "${UEFI_FILES[@]}" "file /psboot-test-more-zstd $W/init 644" | t cpio | zstd -q > "$W/more.zst"
        truncate -s $((($(stat -c %s "$W/more.zst") + 3) / 4 * 4)) "$W/more.zst"
        cat "$W/more.cpio" "$W/more.efi" "$W/more.zst" > "$W/wrap-more.rd"
        wrap wrap-more "$W/wrap-more.rd"
        told wrap-more "PSBOOT-QEMU-MORE cpio" && told wrap-more "PSBOOT-QEMU-MORE zstd" ||
            { echo "wrap-more: not both archives around the UKI"; grep -a "PSBOOT-QEMU-MORE\|Initramfs\|junk" "$OUT/wrap-more.log"; exit 1; }
    fi
fi
if [ "$ARCH" != aarch64 ] && group uefi && have tpm OVMF STUB; then
    # A TPM: psboot measures the UKI it boots as systemd-stub does, so PCR 11 is what systemd-measure predicts.
    TPM=1 FW=uefi run tpm "PSBOOT-QEMU-FINAL.*psboot-test=uki-type2" "psboot.root=LABEL=KESP psboot.entry=test.efi"
    want=$(pcr11 "$W/type2.efi")
    told tpm -i "PSBOOT-QEMU-PCR 11=$want" && told tpm "PSBOOT-QEMU-VAR StubPcrKernelImage=11" ||
        { echo "tpm: PCR 11 is not $want"; grep -a "PSBOOT-QEMU-PCR\|PSBOOT-QEMU-VAR\|TPM\|measure" "$OUT/tpm.log"; exit 1; }
    # A UKI whose boot is counted has a new name by then, and is measured the same.
    mcopy -i "$W/esp.img" "$W/type2.efi" "::/EFI/Linux/counted+3.efi"
    TPM=1 FW=uefi run tpm-counted "PSBOOT-QEMU-FINAL.*psboot-test=uki-type2" "psboot.root=LABEL=KESP psboot.entry=counted.efi"
    told tpm-counted -F 'counting this boot of counted+3.efi' && grep -aqi "PSBOOT-QEMU-PCR 11=$want" "$OUT/tpm-counted.log" ||
        { echo "tpm-counted: not counted, or PCR 11 is not $want"; grep -a "PSBOOT-QEMU-PCR\|count\|measure" "$OUT/tpm-counted.log"; exit 1; }
    mdel -i "$W/esp.img" "::/EFI/Linux/counted+2-1.efi"
    # Started by another boot loader, psboot-stub measures and passes on what systemd-stub does; with its .sbat.
    want=$(stub_pcrs stub-systemd "/usr/lib/systemd/boot/efi/linux$EFI.efi.stub")
    pcr11 "$W/stub-systemd.efi" > /dev/null
    got=$(stub_pcrs stub-psboot "$STUB" --sbat "@$W/sections/sbat")
    [ "$got" = "$want" ] && [ "$(wc -l <<<"$got")" = 3 ] ||
        { echo "stub-psboot: not as with systemd-stub:"; diff <(echo "$want") <(echo "$got") || :; exit 1; }
    echo "stub-psboot: $got"
fi
# psboot-stub's menu: an entry picked in it has the PCRs of a boot without a menu, and psboot's Linux goes on from it. With
# a plugin the menu is psboot's Linux': asked for once, with a disk the TPM opens, psboot restarts, and psboot-stub starts
# the entry picked, with these PCRs too.
if [ "$ARCH" != aarch64 ] && group uefi && have "tpm-direct, tpm-menu, stub-advanced, stub-boot, tpm-given, tpm-restart, tpm-kexec, tpm-settled" OVMF STUB CRYPT; then
    D="$W/restart" esp="$W/restart.img@@1M"
    mkdir "$D"
    mods "$D/mods" nvme
    # console= on psboot's own command line would leave no boot to the stub.
    sed 's|^exec /bin/psboot$|exec /bin/psboot > /dev/ttyS0 2>\&1|' "$W/init" > "$D/init"
    {
        echo "file /init $D/init 755"
        for m in "$D"/mods/*.ko; do [ ! -e "$m" ] || echo "file /lib/nvme-${m##*/} $m 644"; done
    } | t cpio > "$D/init.cpio"
    ukify build --efi-arch "$EFI" --stub "$STUB" --linux "$PE" --uname "$KVER" --initrd "$W/psboot.img" --initrd "$D/init.cpio" \
        --cmdline "$(b cmdline) psboot.quiet=0" --output "$D/psboot.efi" > /dev/null
    fat_disk "$W/restart.img" 254 ESP
    mmd -i "$esp" ::/EFI ::/EFI/BOOT ::/loader ::/loader/entries
    mcopy -i "$esp" "$D/psboot.efi" "::/EFI/BOOT/$BOOTEFI"
    mcopy -i "$esp" "$PE" ::/vmlinuz
    mcopy -i "$esp" "$W/final.img" ::/
    # MajorImageVersion 0: a kernel that takes no initrd from the stub.
    pe=$(od -An -tu4 -j60 -N4 "$PE" | tr -d ' ')
    cp "$PE" "$D/vmlinuz-c"
    printf '\0\0' | dd of="$D/vmlinuz-c" bs=1 seek=$((pe + 24 + 44)) conv=notrunc status=none
    mcopy -i "$esp" "$D/vmlinuz-c" ::/
    for e in a b c; do
        printf '%s\n' "title Entry $e" "sort-key $e" "linux /vmlinuz$([ $e != c ] || echo -c)" "initrd /final.img" "options console=$CON psboot-test=$e$([ $e != a ] || echo " root=UUID=logo")" > "$D/$e.conf"
        mcopy -i "$esp" "$D/$e.conf" ::/loader/entries/
    done
    # The entries' system, with a logo.
    echo LOGO=test > "$D/os-release"
    echo '<svg xmlns="http://www.w3.org/2000/svg" width="8" height="8"/>' > "$D/test.svg"
    mmd -i "$esp" ::/etc ::/usr ::/usr/share ::/usr/share/pixmaps
    mcopy -i "$esp" "$D/os-release" ::/etc/
    mcopy -i "$esp" "$D/test.svg" ::/usr/share/pixmaps/
    truncate -s 32M "$D/plain.img"
    printf %s "$PASS" | cryptsetup luksFormat -q --type luks2 --pbkdf pbkdf2 --iter-time 100 --key-file - "$D/plain.img"
    cp "$D/plain.img" "$D/token.img"
    printf '{"type":"systemd-tpm2","keyslots":["0"],"tpm2-blob":"AAAA","tpm2-pcrs":[4],"tpm2-pcr-bank":"sha256","tpm2-primary-alg":"ecc","tpm2-policy-hash":"%064d"}' 0 |
        cryptsetup token import --json-file - "$D/token.img"
    restart_run() { # <name> <LUKS disk> <variable> <its text> [<the menu's keys>]; DRIVE=<another disk>
        local n=0 ok=0
        printf '{"version":2,"variables":[{"name":"%s","guid":"4a67b082-0a4c-41cf-b6c7-440b29bb8c4f","attr":7,"data":"%s"}]}\n' "$3" \
            "$(printf '%s\0' "$4" | iconv -t UTF-16LE | od -An -v -tx1 | tr -d ' \n')" > "$D/vars.json"
        BOOT_VARS="$D/vars.json" vars
        tpm
        rm -f "$W/serial" "$W/qmp"
        cp "$W/restart.img" "$D/disk.img"
        "${QEMU[@]}" -machine q35 -m 2048 -smp 2 -display none -device "$GPU" "${TPM_ARGS[@]}" \
            -drive "file=$D/disk.img,format=raw,if=none,id=esp" -device "nvme,drive=esp,serial=psboot" \
            -drive "file=$2,format=raw,if=virtio,readonly=on" ${DRIVE:+-drive "file=$DRIVE,format=raw,if=virtio,readonly=on"} \
            -drive "if=pflash,format=raw,unit=0,readonly=on,file=$OVMF" -drive "if=pflash,format=raw,unit=1,file=$W/vars.fd" \
            -serial "file:$W/serial" -qmp "unix:$W/qmp,server,nowait" -pidfile "$W/pid" -daemonize
        [ -z "${5:-}" ] || STEPS="psboot: menu through:$5" t qemu-shots "$W/qmp" "$W/serial" "$OUT/$1" || ok=$?
        while kill -0 "$(cat "$W/pid" 2> /dev/null)" 2> /dev/null; do
            [ $((n += 1)) -lt 300 ] || { kill "$(cat "$W/pid")"; ok=timeout; }
            sleep 1
        done
        cp "$W/serial" "$OUT/$1.log"
        [ $ok = 0 ] && told "$1" "PSBOOT-QEMU-FINAL.*psboot-test=${WANT:-b}" && [ "$(pcrs "$1" | wc -l)" = 3 ] ||
            { echo "$1: $ok, or not entry ${WANT:-b} with its PCRs"; said "$1" | tail -40; exit 1; }
    }
    pcrs() { said "$1" | grep -aoE "PSBOOT-QEMU-PCR (4|9|12)=[0-9A-F]+"; }
    restart_run tpm-direct "$D/token.img" LoaderEntryOneShot b.conf
    ! told tpm-direct "psboot: " || { echo "tpm-direct: not started by psboot-stub"; said tpm-direct | tail -40; exit 1; }
    restart_run tpm-menu "$D/token.img" LoaderConfigTimeoutOneShot 60 right,ret
    told tpm-menu "psboot: menu through the firmware" && ! told tpm-menu "psboot: Restarting" &&
        diff <(pcrs tpm-direct) <(pcrs tpm-menu) || { echo "tpm-menu: not as without the menu"; exit 1; }
    restart_run stub-advanced "$D/plain.img" LoaderConfigTimeoutOneShot 60 "left,ret;psboot: the menu goes on from psboot-stub's:esc,left,left,left,ret"
    told stub-advanced "psboot: booting Entry b" || { echo "stub-advanced: not from the menu of psboot's Linux"; exit 1; }
    mtype -i "$D/disk.img@@1M" "::/psboot/cache/icons/uuid=logo-b0155dd1.svg" | cmp - "$D/test.svg" ||
        { echo "stub-advanced: the menu kept no logo"; exit 1; }
    WANT=c restart_run stub-boot "$D/plain.img" LoaderConfigTimeoutOneShot 60 right,right,ret
    told stub-boot "psboot: booting Entry c" && ! told stub-boot "psboot: menu through [^t]" ||
        { echo "stub-boot: a second menu, or not by psboot's Linux"; exit 1; }
    # A menu that always shows, with a drive that the firmware does not read: a restart too, but for a plugin none.
    echo "timeout 60" > "$D/loader.conf"
    mcopy -i "$esp" "$D/loader.conf" ::/loader/
    truncate -s 32M "$D/drive.img"
    mkfs.ext4 -q "$D/drive.img"
    restarted() {
        [ "$(said "$1" | grep -ac "psboot: Restarting to boot Entry b")" = 1 ] && ! told "$1" "psboot: booting" &&
            diff <(pcrs tpm-direct) <(pcrs "$1") || { echo "$1: not as without the menu"; exit 1; }
    }
    DRIVE="$D/drive.img" restart_run tpm-given "$D/token.img" LoaderEntryDefault a.conf right,ret
    restarted tpm-given
    {
        echo "dir /etc 755" | t cpio | zstd -q
        printf 'P*M\030\027\0\0\0psboot unmenued nothing'
    } > "$D/none.psb"
    mmd -i "$esp" ::/psboot ::/psboot/plugins
    mcopy -i "$esp" "$D/none.psb" ::/psboot/plugins/
    DRIVE="$D/drive.img" restart_run tpm-settled "$D/token.img" LoaderEntryDefault a.conf right,ret
    told tpm-settled "psboot: booting" && ! told tpm-settled "psboot: Restarting" || { echo "tpm-settled: a restart"; exit 1; }
    mdel -i "$esp" ::/loader/loader.conf
    restart_run tpm-restart "$D/token.img" LoaderConfigTimeoutOneShot 60 right,ret
    restarted tpm-restart
    restart_run tpm-kexec "$D/plain.img" LoaderConfigTimeoutOneShot 60 right,ret
    told tpm-kexec "psboot: booting" && ! told tpm-kexec "psboot: Restarting" &&
        [ "$(pcrs tpm-direct | head -1)" != "$(pcrs tpm-kexec | head -1)" ] || { echo "tpm-kexec: not by a kexec"; exit 1; }
    echo "tpm-restart: $(pcrs tpm-restart | tr '\n' ' ')"
fi
if [ "$ARCH" = aarch64 ] && group misc && have uboot-board UBOOT_SHIM; then
    # A board that boots a Linux kernel: the shim's U-Boot boots its initrd, psboot's UKI, and the entry keeps UEFI.
    ukify build --efi-arch "$EFI" ${STUB:+--stub "$STUB"} --linux "$PE" --uname "$KVER" --initrd "$W/psboot.img" --output "$W/board.efi" > /dev/null
    KERNEL="$UBOOT_SHIM" INITRD="$W/board.efi" run uboot-board "PSBOOT-QEMU-FINAL.*psboot-test=final" "psboot.root=LABEL=kroot"
    [ "$(grep -acE "efi: EFI v.* by Das U-Boot" "$OUT/uboot-board.log")" -ge 2 ] ||
        { echo "uboot-board: not booted by psboot under U-Boot's UEFI"; exit 1; }
    [ -z "${STUB:-}" ] || loader_times uboot-board
fi
if [ "$ARCH" != aarch64 ] && group uefi && have logo OVMF; then
    # By default the firmware's logo stays as OVMF drew it, the log over it from the top left, for the entry's kernel.
    LOGO=1 FW=uefi run logo "PSBOOT-QEMU-FINAL.*psboot-test=final" "psboot.root=LABEL=kroot psboot.entry=test"
fi
if [ "$ARCH" != aarch64 ] && group misc && have luks CRYPT; then
    # The root in LUKS: the passphrase typed in the menu goes on to the entry's initrd.
    TYPE="$PASS" run luks "PSBOOT-QEMU-FINAL.*psboot-test=crypt" "psboot.root=LABEL=croot"
    # shellcheck disable=SC2154 # uuid is set by images.sh
    told luks "PSBOOT-QEMU-KEY luks-$uuid.key=$PASS" || { echo "luks: no passphrase in the entry's initrd"; exit 1; }
fi
if [ "$ARCH" != aarch64 ] && group uefi && have "sb-own, sb-unsigned, sb-uki, sb-uki-changed, sb-enroll" OVMF_SB OVMF; then
    # Locked down: kexec takes a kernel signed with a key in db and refuses an unsigned one.
    SB=1 FW=uefi run sb-own "PSBOOT-QEMU-FINAL.*psboot-test=own" "psboot.root=LABEL=kroot psboot.entry=old-own"
    addons sb-own psboot-test.addon=signed
    signed sb-own
    told sb-own "psboot: locked down" || { echo "sb-own: not locked down"; exit 1; }
    # Kernel messages printed from their own thread would split psboot's line.
    SB=1 FW=uefi run sb-unsigned "kexec refused [^ ]*vmlinuz-unsigned" \
        "psboot.root=LABEL=kroot psboot.entry=old-unsigned loglevel=1"
    # A UKI is checked as the firmware checks one: all of it, by its own signature.
    SB=1 FW=uefi run sb-uki "PSBOOT-QEMU-FINAL.*psboot-test=uki-own psboot-test.addon=signed" "psboot.root=LABEL=KESP psboot.entry=uki-own"
    told sb-uki -F 'counting this boot of uki-own+3.conf: \loader\entries\uki-own+2-1.conf' ||
        { echo "sb-uki: boot not counted"; grep -a "count" "$OUT/sb-uki.log"; exit 1; }
    told sb-uki -E "psboot: Secure Boot refused [^ ]*unsigned.addon.efi" && ! told sb-uki "PSBOOT-QEMU-FINAL.*psboot-test.addon=unsigned" ||
        { echo "sb-uki: the unsigned addon was not refused"; grep -a "addon" "$OUT/sb-uki.log"; exit 1; }
    SB=1 FW=uefi run sb-uki-changed "Secure Boot refused [^ ]*bad.efi: it is not what was signed" \
        "psboot.root=LABEL=KESP psboot.entry=uki-bad loglevel=1"
    # Through shim, psboot boots the distribution's kernel, whose CA shim hands on.
    if have sb-shim SHIM; then
        SB=shim FW=uefi run sb-shim "PSBOOT-QEMU-FINAL.*psboot-test=final" "psboot.root=LABEL=kroot"
        addons sb-shim psboot-test.addon=signed
        signed sb-shim
    fi
    # In setup mode the keys in loader/keys/auto are enrolled (by efitools: OVMF refuses a PK sbvarsign signed).
    cert-to-efi-sig-list -g "$KEY_OWNER" "$W/db.crt" "$W/db.esl"
    mmd -i "$W/esp.img" ::/loader/keys ::/loader/keys/auto
    for v in PK KEK db; do
        sign-efi-sig-list -k "$W/db.key" -c "$W/db.crt" $v "$W/db.esl" "$W/$v.auth" > /dev/null
        mcopy -i "$W/esp.img" "$W/$v.auth" ::/loader/keys/auto/
    done
    SB=setup FW=uefi run sb-enroll "psboot: Secure Boot keys of auto enrolled; restarting" "psboot.root=LABEL=KESP psboot.entry=test.efi"
fi
