# shellcheck shell=bash
# run: one boot in QEMU and what its log must show, and the checks runs share.
# A run is set up by variables set before the call (FW=uefi run ...):
#   FW=uefi|uboot|bios      from a disk the firmware starts (SB=1|shim|setup: Secure Boot, disks.sh)
#   FW=pc|board             PSBOOT_OUT's files: on an NVMe disk with OVMF, as a kernel and initrd
#   no FW                   KERNEL and INITRD (default: psboot.img) started by QEMU
#   WIN=<disk>              that disk only; the machine may restart
#   EXTRA=<disk>            that one too, read-only; the machine may restart
#   WRITTEN=<disk>          that one too, read-only, not with FW=pc|board
#   DRIVE=<disk>            that one too, read-only, with FW=pc|board too
#   BOOTC_DISK=<disk>       that one too, written only with SNAPSHOT=off
#   RESTART=1               the machine may restart
#   NOMENU=1                psboot boots without a menu, though not by psboot.entry=
#   MENU=                   no psboot.menu=6; PROFILE=<text> goes before the command line
#   KEYS=<key>,...          keys at the menu, not with FW=pc; TYPE, POINT and STEPS as psboot-test's shots.rs takes them
#   SERIAL_KEYS=<keys>|...  with FW=board, keys on the serial console; SERIAL_EARLY=<keys> before them, as init starts
#   NET=<URL>               a NIC whose DHCP server gives that as the boot file, TFTP=<dir> its TFTP root
#   FWD=<port>              a NIC whose port 22 is the host's <port>
#   TPM=1                   a TPM 2.0 (swtpm), cleared each run
#   OLD=1                   on the oldest x86-64 CPU, emulated
#   SMBIOS=<table>          QEMU's -smbios
#   LOGO=1                  with psboot.entry=: the screen psboot leaves to the entry's kernel
#   CONSOLE_MODE, EFI_SHELL, ESP_FILE, BOOT_VARS (disks.sh's uefi_disk), TABLE (images.sh's fat_disk)
# Bash passes them on to psboot-test, which reads TYPE, POINT, STEPS and SERIAL_EARLY.

# A TPM without anything in it, and QEMU's arguments for it.
tpm() {
    rm -rf "$W/tpm" && mkdir "$W/tpm"
    swtpm socket --tpm2 --tpmstate "dir=$W/tpm" --ctrl "type=unixio,path=$W/tpm/sock" --terminate --daemon
    TPM_ARGS=(-chardev "socket,id=tpm,path=$W/tpm/sock" -tpmdev "emulator,id=tpm,chardev=tpm" -device "tpm-tis,tpmdev=tpm")
}

run() { # <name> <what the serial log must show at the end> <extra kernel arguments>
    local name="$1" want="$2" args="$3" ok=0 ui=fb n=0 boot keys="${KEYS:-}" gpu=(-device "$GPU") serial=(-serial "file:$W/serial")
    # printk.time=1: psboot's kernel has no timestamps, and said() knows the kernel's lines by theirs. psboot.quiet=0:
    # psboot's lines on the serial console, which the checks read; a run's own psboot.quiet=1 comes after it.
    local cmdline="${PROFILE:-}console=$CON panic=-1 printk.time=1 psboot.quiet=0 ${MENU-psboot.menu=6} $args"
    local disks=(-drive "file=$W/root.img,format=raw,if=virtio" -drive "file=$W/esp.img,format=raw,if=virtio"
        ${BOOTC_DISK:+-drive "file=$BOOTC_DISK,format=raw,if=virtio,snapshot=${SNAPSHOT:-on}"}
        ${CRYPT:+-drive "file=$W/crypt.img,format=raw,if=virtio,snapshot=on"}
        ${WRITTEN:+-drive "file=$WRITTEN,format=raw,if=virtio,readonly=on"})
    local reboot=(-no-reboot)
    [ -z "${WIN:-}" ] || { disks=(-drive "file=$WIN,format=raw,if=virtio"); reboot=(); }
    [ -z "${EXTRA:-}" ] || { disks+=(-drive "file=$EXTRA,format=raw,if=virtio,readonly=on"); reboot=(); }
    [ -z "${RESTART:-}" ] || reboot=()
    [[ "$args" == *psboot.ui=kms* ]] && ui=kms
    [[ "$args" == *psboot.ui=text* ]] && ui=text
    rm -f "$W/serial" "$W/qmp" "$W/console"
    if [[ "${FW:-}" = pc || "${FW:-}" = board ]]; then
        disks=(-drive "file=$W/pc.img,format=raw,if=none,id=pc" -device "nvme,drive=pc,serial=psboot")
    fi
    [ -z "${DRIVE:-}" ] || disks+=(-drive "file=$DRIVE,format=raw,if=virtio,readonly=on")
    if [ "${FW:-}" = pc ]; then
        vars
        boot=(-kernel "$PSBOOT_OUT/psboot-$ARCH.efi" -append "$cmdline"
            -drive "if=pflash,format=raw,unit=0,readonly=on,file=$OVMF" -drive "if=pflash,format=raw,unit=1,file=$W/vars.fd")
        # No PS/2 keyboard: the keys go to the USB one. AAVMF's virtio-gpu has no framebuffer for the OS; ramfb has.
        if [ "$ARCH" = aarch64 ]; then gpu=(-device ramfb); else disks+=(-machine i8042=off); fi
        disks+=(-device qemu-xhci -device usb-kbd)
        keys=d,right,ret
    elif [ "${FW:-}" = board ]; then
        boot=(-kernel "$PSBOOT_OUT/psboot-$ARCH.linux" -initrd "$PSBOOT_OUT/$MINIMAL.initrd" -append "$cmdline")
        gpu=() ui=serial
        serial=(-chardev "socket,id=con,path=$W/console,server=on,wait=off,logfile=$W/serial" -serial chardev:con)
    elif [ -n "${FW:-}" ]; then
        boot=(-drive "file=$W/boot.img,format=raw,if=none,id=boot" -device "virtio-blk-pci,drive=boot,bootindex=0")
        if [ "$FW" = uefi ]; then
            uefi_disk "$cmdline"
            # Secure Boot's firmware keeps its variables in SMM.
            [ -z "${SB:-}" ] || boot+=(-machine "q35,smm=on" -global "driver=cfi.pflash01,property=secure,value=on")
            local code="$OVMF"
            [ -z "${SB:-}" ] || code="$OVMF_SB"
            boot+=(-drive "if=pflash,format=raw,unit=0,readonly=on,file=$code" -drive "if=pflash,format=raw,unit=1,file=$W/vars.fd")
        elif [ "$FW" = uboot ]; then
            uefi_disk "$cmdline"
            # U-Boot takes the first disk with a boot loader.
            disks=("${boot[@]}" "${disks[@]}")
            boot=(-bios "$UBOOT")
            # The x86 one has a driver for no other card, and does not start without.
            [ "$ARCH" = aarch64 ] || gpu=(-device VGA)
        else
            bios_disk "$cmdline"
        fi
    else
        boot=(-kernel "$KERNEL" -initrd "${INITRD:-$W/psboot.img}" -append "$cmdline")
    fi
    # The wifi run has no NIC.
    [ -z "${NET:-}${FWD:-}" ] ||
        disks+=(-nic "user,model=virtio-net-pci${NET:+,bootfile=$NET}${TFTP:+,tftp=$TFTP}${FWD:+,hostfwd=tcp:127.0.0.1:$FWD-:22}")
    [[ "$args" != *psboot-test.wifi* ]] || disks+=(-nic none)
    [ -z "${TPM:-}" ] || { tpm; disks+=("${TPM_ARGS[@]}"); }
    # Emulated: KVM lets a guest run what its CPU does not name.
    local vm=("${QEMU[@]}")
    [ -z "${OLD:-}" ] || vm=("${QEMU[0]}" -cpu qemu64)
    "${vm[@]}" -m 2048 -smp 2 "${reboot[@]}" -display none "${gpu[@]}" -device virtio-tablet-pci "${disks[@]}" "${boot[@]}" \
        ${SMBIOS:+-smbios "$SMBIOS"} "${serial[@]}" -qmp "unix:$W/qmp,server,nowait" -pidfile "$W/pid" -daemonize
    # An entry given on the command line skips the menu, though not a question of its own.
    if [[ ("$args" == *psboot.entry=* && -z "${STEPS:-}") || -n "${NOMENU:-}" ]]; then
        [ -z "${LOGO:-}" ] || t qemu-logo "$W/qmp" "$W/serial" "$OUT/$name" || ok=$?
    elif [ "$ui" = serial ]; then
        local sk
        IFS='|' read -ra sk <<<"${SERIAL_KEYS:-\x1b[B\r}"
        t serial-keys "$W/console" "${sk[@]}" || { ok=$?; kill "$(cat "$W/pid")"; }
    else
        # shellcheck disable=SC2086 # no argument when there are no keys
        TYPE="${TYPE:-}" POINT="${POINT:-}" STEPS="${STEPS:-}" t qemu-shots "$W/qmp" "$W/serial" "$OUT/$name" $keys || ok=$?
    fi
    while kill -0 "$(cat "$W/pid" 2>/dev/null)" 2>/dev/null; do
        [ $((n += 1)) -lt 300 ] || { kill "$(cat "$W/pid")"; ok=timeout; }
        sleep 1
    done
    cp "$W/serial" "$OUT/$name.log"
    [ $ok = 0 ] || { echo "$name: $ok"; grep -a "psboot: " "$W/serial" | tail -30 || :; echo "--- the serial port's end:"; tail -c 3000 "$W/serial" | tr -cd "\11\12\40-\176" || :; echo; sed "s/\x1b\[[0-9;]*[a-zA-Z]//g" "$W/serial" | grep -aE "psboot|Command line|EFI|Bds|panic|Failed|Timed out|root|composefs|drm|fb" | tail -40 || :; return 1; }
    local menu="psboot: menu through $ui"
    [ "$ui" = text ] && menu="psboot: menu in text"
    [ "$ui" = serial ] && menu="psboot: no screen; the boot menu on the serial console"
    # Kernels without FB_DEVICE (Fedora's) have no /dev/fb0.
    told "$name" "psboot: no fb menu: No such file" && [ "$ui" = fb ] && menu="psboot: menu through kms"
    # simpledrm and the like: through KMS, at once.
    told "$name" "KMS first" && [ "$ui" = fb ] && menu="psboot: menu through kms"
    [[ "$args" == *psboot.entry=* || -n "${NOMENU:-}" ]] || told "$name" "$menu" ||
        { echo "$name: the menu did not use $ui"; grep -a "psboot: \(no \|menu\)" "$W/serial"; return 1; }
    told "$name" -E "$want" || { echo "$name: no '$want'"; grep -aE "psboot(-stub)?:|PSBOOT-TEST|BdsDxe" "$W/serial"; tail -40 "$W/serial"; return 1; }
    echo "$name: $(said "$name" | grep -aoE "$want" | tail -1)"
}

# With STUB, psboot's command line ends with what the stub's addons add.
addons() { # <name> <the end>
    [ -z "${STUB:-}" ] || grep -aqE "Command line: .*$2[[:space:]]*\$" "$OUT/$1.log" ||
        { echo "$1: not '$2' from the addons"; grep -a "Command line:" "$OUT/$1.log"; exit 1; }
}

# Nothing from the root's psboot/: a plugin, a theme, config.
other() { # <name>
    ! told "$1" -E "psboot: plugin old\.psb|psboot: themes: old|psboot-test\.old" ||
        { echo "$1: read what is not psboot's own"; grep -aE "psboot: (plugin|themes)|psboot-test\.old" "$OUT/$1.log"; exit 1; }
}

# The PCR 11 (SHA-256) systemd-stub makes of a UKI's sections, as systemd-measure has it.
pcr11() { # <UKI>
    local f="$1" d="$W/sections" pe n opt at name virt raw args=()
    u32() { od -An -tu4 -j "$1" -N4 "$f" | tr -d ' '; }
    u16() { od -An -tu2 -j "$1" -N2 "$f" | tr -d ' '; }
    rm -rf "$d" && mkdir "$d"
    pe=$(u32 60) && n=$(u16 $((pe + 6))) && opt=$(u16 $((pe + 20)))
    for ((i = 0; i < n; i++)); do
        at=$((pe + 24 + opt + i * 40))
        name=$(dd if="$f" bs=1 skip=$at count=8 status=none | tr -d '\0')
        case "$name" in .linux | .osrel | .cmdline | .initrd | .splash | .dtb | .uname | .sbat | .pcrpkey) ;; *) continue ;; esac
        virt=$(u32 $((at + 8))) && raw=$(u32 $((at + 16)))
        dd if="$f" of="$d/${name#.}" bs=1M iflag=skip_bytes,count_bytes skip="$(u32 $((at + 20)))" \
            count=$((virt < raw ? virt : raw)) status=none
        truncate -s "$virt" "$d/${name#.}"
        args+=("--${name#.}=$d/${name#.}")
    done
    /usr/lib/systemd/systemd-measure calculate --bank=sha256 --phase= "${args[@]}" | sed -n 's/^11:sha256=//p'
}

# PCRs 11 and 12, and the command line, of the second profile of a UKI on <stub> that systemd-boot starts with
# arguments, an addon on the partition and one beside it.
stub_pcrs() { # <name> <stub> [<ukify arguments>]
    local d="$W/$1" esp="$W/$1.img@@1M" n
    mkdir "$d"
    ukify build --efi-arch "$EFI" --profile "ID=second" --output "$d/second.efi" > /dev/null
    test_uki "$W/$1.efi" stub --stub "$2" --profile "ID=first" --join-profile "$d/second.efi" "${@:3}"
    for n in 1 2; do
        echo "file /psboot-test-$n $W/osrel 644" | t cpio > "$d/$n.cpio"
        addon "$d/$n.addon.efi" "$n한글 " --section ".initrd:@$d/$n.cpio" --section ".ucode:@$d/$n.cpio" --section ".dtb:$n"
    done
    printf '%s\n' "title $1" "uki /uki.efi" "profile 1" "options console=$CON psboot-test=é" > "$d/test.conf"
    fat_disk "$W/$1.img" 254 ESP
    mmd -i "$esp" ::/EFI ::/EFI/BOOT ::/uki.efi.extra.d ::/loader ::/loader/addons ::/loader/entries
    mcopy -i "$esp" "/usr/lib/systemd/boot/efi/systemd-boot$EFI.efi" "::/EFI/BOOT/$BOOTEFI"
    mcopy -i "$esp" "$W/$1.efi" ::/uki.efi
    mcopy -i "$esp" "$d/1.addon.efi" ::/loader/addons/
    mcopy -i "$esp" "$d/2.addon.efi" ::/uki.efi.extra.d/
    mcopy -i "$esp" "$d/test.conf" ::/loader/entries/
    vars
    tpm
    timeout 300 "${QEMU[@]}" -m 2048 -smp 2 -no-reboot -display none -drive "file=$W/$1.img,format=raw,if=virtio" "${TPM_ARGS[@]}" \
        -drive "if=pflash,format=raw,unit=0,readonly=on,file=$OVMF" -drive "if=pflash,format=raw,unit=1,file=$W/vars.fd" \
        -serial "file:$OUT/$1.log" || :
    said "$1" | grep -aoE "PSBOOT-QEMU-(PCR 1[12]=[0-9A-F]+|FINAL.*)"
}

signed() { # <name>
    # shellcheck disable=SC2015 # fails when either check does
    told "$1" -E "psboot: plugin signed\.psb.?$" && told "$1" "psboot: plugin unsigned.psb left out" ||
        { echo "$1: not only the signed plugin"; grep -a "psboot: plugin" "$OUT/$1.log"; exit 1; }
}
