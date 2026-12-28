# shellcheck shell=bash disable=SC2015 # A && B || C: the run fails when either check does
# A PC, a board and the network by psboot-build's files, a bootc image from a registry and from a drive; bootc's
# composefs disk.
if group pc && have "pc, disk-first, psbootctl, bios-pc, bios-installs, board, board-locked, net, net-menu, pxe, https, bootc, bootc-own, live, live-split" PSBOOT_OUT; then
    MINIMAL=psboot-$ARCH-minimal
    [ -e "$PSBOOT_OUT/$MINIMAL.initrd" ] || MINIMAL=psboot-$ARCH
    pc_disk
    if have pc OVMF; then
        FW=pc run pc "PSBOOT-QEMU-FINAL.*psboot-test=pc-1" ""
        # d on the menu's first entry, as in systemd-boot.
        told pc "psboot: Preferred boot entry selected: pc-2.conf" ||
            { echo "pc: d kept no entry"; grep -a "psboot: .*boot entry\|Cannot keep" "$OUT/pc.log"; exit 1; }
        if [ -e "$PSBOOT_OUT/psbootctl-$ARCH" ] || skipped psbootctl "no psbootctl-$ARCH in PSBOOT_OUT"; then
            psbootctl_runs
        fi
        # Started by the firmware from an NVMe disk, no key and no menu: the disks' drivers alone, no USB keyboard's. With
        # a menu in loader.conf or psboot's config, which psboot-stub sees, all of them from the start; with one that
        # only its command line asks for, once psboot sees it. The files plugin says that a boot without a menu needs
        # nothing of it: it is unpacked only for a menu, the test's own always.
        fat_disk "$W/first.img" 200 ESP
        mmd -i "$W/first.img@@1M" ::/EFI ::/EFI/BOOT "::/EFI/BOOT/$BOOTEFI.extra.d" ::/loader ::/loader/entries ::/psboot ::/psboot/plugins
        mcopy -i "$W/first.img@@1M" "$W/test.psb" "$PSBOOT_OUT/psboot-$ARCH-files.psb" ::/psboot/plugins/
        addon "$W/first.addon.efi" "1 console=$CON ignore_loglevel printk.time=1 psboot.quiet=0"
        mcopy -i "$W/first.img@@1M" "$W/first.addon.efi" "::/EFI/BOOT/$BOOTEFI.extra.d/"
        mcopy -i "$W/first.img@@1M" "$PSBOOT_OUT/psboot-$ARCH.efi" "::/EFI/BOOT/$BOOTEFI"
        mcopy -i "$W/first.img@@1M" "$VMLINUZ" ::/vmlinuz
        mcopy -i "$W/first.img@@1M" "$W/final.img" ::/final.img
        printf '%s\n' "title Disk first" "linux /vmlinuz" "initrd /final.img" "options console=$CON psboot-test=first" \
            > "$W/first.conf"
        mcopy -i "$W/first.img@@1M" "$W/first.conf" ::/loader/entries/
        for v in none conf config cmdline; do
            [ $v = conf ] && echo "timeout 1" > "$W/loader.conf" || echo "timeout 0" > "$W/loader.conf"
            case $v in
                config) echo psboot.menu=1 > "$W/config" && mcopy -i "$W/first.img@@1M" "$W/config" ::/psboot/config ;;
                cmdline)
                    mdel -i "$W/first.img@@1M" ::/psboot/config
                    addon "$W/first.menu.efi" "1 psboot.menu=1"
                    mcopy -i "$W/first.img@@1M" "$W/first.menu.efi" "::/EFI/BOOT/$BOOTEFI.extra.d/first2.addon.efi"
                    ;;
            esac
            mcopy -o -i "$W/first.img@@1M" "$W/loader.conf" ::/loader/loader.conf
            vars
            timeout 300 "${QEMU[@]}" -m 2048 -smp 2 -no-reboot -display none -device qemu-xhci -device usb-kbd \
                -drive "file=$W/first.img,format=raw,if=none,id=first" -device "nvme,drive=first,serial=psboot" \
                -drive "if=pflash,format=raw,unit=0,readonly=on,file=$OVMF" -drive "if=pflash,format=raw,unit=1,file=$W/vars.fd" \
                -serial "file:$OUT/first-$v.log" || :
            sed '/Starting new kernel/,$d' "$OUT/first-$v.log" > "$W/first-own.log"
            stub=no late=no usb=no files=no
            ! grep -aq "ommand line: .*psboot.disk_first=nvme" "$W/first-own.log" || stub=yes
            ! told "first-$v" "psboot: the drivers of all devices" || late=yes
            ! grep -aq "input: .*USB Keyboard" "$W/first-own.log" || usb=yes
            ! told "first-$v" "psboot: plugin files.so" || files=yes
            case $v in none) want="yes no no no" ;; conf | config) want="no no yes yes" ;; cmdline) want="yes yes yes yes" ;; esac
            told "first-$v" "PSBOOT-QEMU-FINAL.*psboot-test=first" && told "first-$v" "psboot: plugin test.psb" &&
                [ "$stub $late $usb $files" = "$want" ] ||
                { echo "first-$v: not booted, or disks first, all later, USB, files plugin: $stub $late $usb $files, not $want"; tail -c 4000 "$OUT/first-$v.log"; exit 1; }
        done
    fi
    if [ "$ARCH" != aarch64 ] && have bios-pc UBOOT_SHIM; then
        # A BIOS PC: the MBR starts the shim, whose U-Boot boots the ESP's psboot.efi, which keeps its UEFI.
        FW=bios-pc run bios-pc "PSBOOT-QEMU-FINAL.*psboot-test=pc-1" "psboot.entry=pc-1"
        grep -aq "Booting /\\\\EFI\\\\BOOT\\\\$BOOTEFI" "$OUT/bios-pc.log" &&
            [ "$(grep -acE "efi: EFI v.* by Das U-Boot" "$OUT/bios-pc.log")" -ge 2 ] || { echo "bios-pc: not booted through U-Boot from the ESP"; exit 1; }
        ! grep -aq "ommand line: .*psboot.disk_first=" "$OUT/bios-pc.log" || { echo "bios-pc: disks first under U-Boot"; exit 1; }
        # The archive's plugins are its own: in psboot/plugins of the partition it was started from.
        [ ! -e "$W/zip" ] || told bios-pc "psboot: plugin psboot-$ARCH-files.psb" ||
            { echo "bios-pc: not the archive's plugins"; grep -aE "psboot: (plugin|its directory|no )" "$OUT/bios-pc.log"; exit 1; }
        if [ -e "$PSBOOT_OUT/psbootctl-$ARCH" ] || skipped bios-installs "no psbootctl-$ARCH in PSBOOT_OUT"; then
            bios_installs
        fi
    fi
    # The serial console's editor and command line: sh, set and save (for the net run), then GRUB's commands boot.
    # SERIAL_KEYS: keys, then the text to wait for and the keys, and so on. First systemd-boot's d, with no EFI
    # variables to keep it in, and its 2 for the second entry; Ctrl-c once the editor is up and reads the keys.
    SERIAL_KEYS="d|No EFI variables|2e|Ctrl-x: boot|\\x03|Command|exit\\n|: discard|\\x1b|Arrows:|"
    SERIAL_KEYS+="c|Command|echo psboot \$((6 * 7))\\n|psboot 42|sh\\n|dropping|exit\\n|Arrows:|c|Command|"
    SERIAL_KEYS+="set wait=1 psboot-test.config=1\\n|psboot: \$ set|sav\\x09\\n|psboot: \$ save|"
    SERIAL_KEYS+="root LABEL=pcroot\\n|psboot: \$ root|\\x1b[A\\x01\\x0bls\\n|the root, on /mnt|"
    SERIAL_KEYS+="linux /boot/vmlinuz console=$CON psboot-test=typed\\n|"
    SERIAL_KEYS+="psboot: \$ linux|initrd /boot/final.img\\n|psboot: \$ initrd|boot\\n"
    FW=board run board "PSBOOT-QEMU-FINAL console=$CON psboot-test=typed" "psboot.dir=LABEL=pcroot:psboot"
    unset SERIAL_KEYS
    told board "psboot: dropping to a shell" || { echo "board: no shell"; exit 1; }
    told board "psboot: editing psboot PC entry 1" || { echo "board: 2 is not the second entry"; exit 1; }
    told board "psboot/config on .*: psboot.wait=1 psboot-test.config=1" ||
        { echo "board: not saved"; grep -a "psboot/config\|psboot: \\$ save" "$OUT/board.log"; exit 1; }
    told board "psboot: plugin psboot-$ARCH-bt.psb" ||
        { echo "board: no Bluetooth plugin"; grep -a "psboot: plugin" "$OUT/board.log"; exit 1; }
    # Locked down: no shell from the menu, no command line, c not offered; O shuts down. And systemd-boot's hidden menu
    # (nothing sets a timeout): a key typed as the kernel starts its init brings it, here w, Windows' own, as there
    # is no Windows; it waits; after the entry that did not start it is there again.
    SERIAL_KEYS="|Arrows:|\\r|no shell; the menu again||Arrows:|cO"
    MENU="" SERIAL_EARLY="w" FW=board run board-locked "Secure Boot: no shell; the menu again" "lockdown=integrity psboot.dir=LABEL=pcroot:psboot"
    unset SERIAL_KEYS
    told board-locked "psboot: an entry's own key is held: that entry, else the boot menu" ||
        { echo "board-locked: no hidden menu for a key"; grep -a "psboot: " "$OUT/board-locked.log" | head -20; exit 1; }
    told board-locked "psboot: Secure Boot: no shell; the menu again" &&
        ! told board-locked "psboot: dropping to a shell" && ! told board-locked "psboot: Command?" &&
        ! told board-locked "c: commands" ||
        { echo "board-locked: a shell or a command line"; exit 1; }
    # Network boot: the wired drivers from the plugin on the disk, entries, kernel and initrd over HTTP.
    mkdir -p "$W/http/loader/entries"
    cp "$VMLINUZ" "$W/http/vmlinuz"
    cp "$W/final.img" "$W/http/final.img"
    for v in 1 2 3; do
        printf '%s\n' "title Network entry $v" "linux /vmlinuz" "initrd /final.img" "options console=$CON psboot-test=net-$v" \
            > "$W/http/loader/entries/net-$v.conf"
    done
    printf '%s\n' loader/entries/net-1.conf loader/entries/net-2.conf > "$W/http/entries.txt"
    echo loader/entries/net-3.conf > "$W/http/other.txt"
    "$BUSYBOX" httpd -f -p 127.0.0.1:8088 -h "$W/http" &
    BG+=("$!")
    NET=http://10.0.2.2:8088/entries.txt FW=board run net "PSBOOT-QEMU-FINAL.*psboot-test=net-2.* psboot-test.config=1" \
        "psboot.root=net psboot.entry=net-2 psboot.dir=LABEL=pcroot:psboot"
    # In the menu: an http:// entry asks first (Back is picked); Esc, Advanced, Boot from network, Address takes
    # another list's address.
    SERIAL_KEYS="\\x1b[B\\r|Boot Network entry 1?|\\x1b|Arrows:|\\r|psboot: Advanced|\\x1b[H\\r|Boot from network: 2 entries|"
    SERIAL_KEYS+="\\x1b[F\\r|Address:|"
    SERIAL_KEYS+="http://10.0.2.2:8088/other.txt\\n|Boot from network: 3 entries|\\x1b[B\\x1b[B\\r|Boot Network entry 3?|\\x1b[C\\r"
    NET=http://10.0.2.2:8088/entries.txt FW=board run net-menu "PSBOOT-QEMU-FINAL.*psboot-test=net-3" \
        "psboot.root=net psboot.dir=LABEL=pcroot:psboot"
    unset SERIAL_KEYS
    kill $!
    told net "psboot: network: entries from http://10.0.2.2:8088/entries.txt" ||
        { echo "net: no entries from the network"; grep -a "psboot: \(plugin\|network\)" "$OUT/net.log"; exit 1; }
    # PXE: PXELINUX's configuration beside the boot file, the default entry's files by TFTP from QEMU's server.
    mkdir -p "$W/tftp/pxe/pxelinux.cfg"
    cp "$VMLINUZ" "$W/tftp/pxe/vmlinuz"
    cp "$W/final.img" "$W/tftp/final.img"
    printf '%s\n' "DEFAULT vesamenu.c32" "LABEL other" "  KERNEL vmlinuz" "  APPEND console=$CON psboot-test=pxe-other" \
        "LABEL linux" "  MENU LABEL PXE entry" "  MENU DEFAULT" "  KERNEL vmlinuz" \
        "  APPEND initrd=/final.img console=$CON psboot-test=pxe-linux" "  IPAPPEND 2" > "$W/tftp/pxe/pxelinux.cfg/default"
    TFTP="$W/tftp" NET=pxe/pxelinux.0 FW=board run pxe "PSBOOT-QEMU-FINAL.*psboot-test=pxe-linux.*BOOTIF=01-52-54-00" \
        "psboot.root=net psboot.entry=pxe-linux psboot.dir=LABEL=pcroot:psboot"
    told pxe "psboot: network: entries from tftp://10.0.2.2/pxe/pxelinux.cfg/default" ||
        { echo "pxe: no entries by PXE"; grep -a "psboot: \(plugin\|network\)" "$OUT/pxe.log"; exit 1; }
    # The same over HTTPS, by the plugin.
    if [ -e "$W/https.crt" ] || skipped https "no psboot-$ARCH-https.psb in PSBOOT_OUT"; then
        (cd "$W/http" && exec timeout 600 openssl s_server -quiet -WWW -accept 8443 -cert "$W/https.crt" -key "$W/https.key") &
        BG+=("$!")
        NET=https://10.0.2.2:8443/entries.txt FW=board run https "PSBOOT-QEMU-FINAL.*psboot-test=net-1" \
            "psboot.root=net psboot.entry=net-1 psboot.dir=LABEL=pcroot:psboot"
        kill $!
        told https "psboot: network: entries from https://10.0.2.2:8443/entries.txt" ||
            { echo "https: no entries"; grep -a "psboot: \(plugin\|network\|https\)" "$OUT/https.log"; exit 1; }
    fi
    # A bootc image from a registry, run in memory: Advanced, Container image, its name, its kernel arguments.
    if [ -e "$PSBOOT_OUT/psboot-$ARCH-bootc.psb" ] || skipped "bootc, bootc-own, live, live-split" "no psboot-$ARCH-bootc.psb in PSBOOT_OUT"; then
        # Advanced, Boot from network (opening it brings the network up; no entries), Container image, then a user with a
        # password and SELinux as the image has it.
        registry "$W/registry"
        "$BUSYBOX" httpd -f -p 127.0.0.1:8089 -h "$W/registry" &
        BG+=("$!")
        SERIAL_KEYS="\x1b[H|cable in|\x1b[H\x1b[B\x1b[B\r|psboot: Advanced|\x1b[H\r|Boot from network: 0 entries|"
        SERIAL_KEYS+="\x1b[H\r|Container image?|"
        SERIAL_KEYS+="http://10.0.2.2:8089/test:latest\r|psboot: Log in|\x1b[B\r|User name?|psboot\r|"
        SERIAL_KEYS+="Password for psboot?|psboot 42\r|again?|psboot 42\r|psboot: SELinux|\r|Kernel arguments for|\r"
        NET=http://10.0.2.2:8089/none FW=board run bootc \
            "PSBOOT-QEMU-BOOTC overlay -gone-opaque-new-rw-user psboot-test=bootc console=$CON" \
            "psboot.dir=LABEL=pcroot:psboot"
        ! told bootc "PSBOOT-QEMU-BOOTC .*enforcing=" || { echo "bootc: enforcing= for an image without SELinux"; exit 1; }
        # The same with no kernel: on psboot's own, no kexec, no SELinux or kernel arguments asked; its modules.
        SERIAL_KEYS="${SERIAL_KEYS%%http:*}http://10.0.2.2:8089/plain:latest\r|psboot: Log in|\x1b[B\r|User name?|psboot\r|"
        SERIAL_KEYS+="Password for psboot?|psboot 42\r|again?|psboot 42\r"
        NET=http://10.0.2.2:8089/none FW=board run bootc-own "PSBOOT-QEMU-KERNEL [^ ]*-psboot [1-9]" "psboot.dir=LABEL=pcroot:psboot"
        for w in "psboot: booting .*plain:latest on psboot's kernel" "PSBOOT-QEMU-BOOTC overlay -gone-opaque-new-rw-user "; do
            told bootc-own "$w" || { echo "bootc-own: no '$w'"; grep -aE "PSBOOT-QEMU|psboot-live|psboot: (booting|Cannot)" "$OUT/bootc-own.log"; exit 1; }
        done
        unset SERIAL_KEYS
        # The same image stored on a drive with live files, tried: Advanced, "Try Linux", the image. Its root is
        # the overlay over the squashfs files on the drive's FAT, through loop devices; the kernel read through them
        # is the one stored. Then split, the root in every part, each file in one: overlayfs stacks them.
        md5="$(md5sum "$VMLINUZ" | cut -c1-32)"
        SERIAL_KEYS="\x1b[H\x1b[B\x1b[B\r|psboot: Advanced|\x1b[H\x1b[B\r|1 with live files|\r"
        live_disk "$W/live.img" http://127.0.0.1:8089
        DRIVE="$W/live.img" FW=board run live \
            "PSBOOT-QEMU-LIVE lowerdir=/lower/0 $md5 [^ ]*psboot/images/test-[^ ]*/live/root\.0\.squashfs" \
            "psboot.dir=LABEL=pcroot:psboot"
        # Not the bootc plugin's: no user asked for, no login made.
        for w in "PSBOOT-QEMU-BOOTC overlay -gone-opaque-new-rw psboot-test=bootc console=$CON" \
            "psboot-live: psboot/images/test-.*/live/root\.0\.squashfs from /dev/vd"; do
            told live "$w" || { echo "live: no '$w'"; grep -aE "PSBOOT-QEMU|psboot-live|psboot: (Try|an image|.*live)" "$OUT/live.log"; exit 1; }
        done
        # Busybox and the kernel cannot share a part: a part holds the kernel and half a MiB. Not on arm64, whose
        # runs are emulated.
        if [ "$ARCH" != aarch64 ]; then
            live_disk "$W/live.img" http://127.0.0.1:8089 $(($(stat -c %s "$VMLINUZ") + (3 << 19)))
            DRIVE="$W/live.img" FW=board run live-split \
                "PSBOOT-QEMU-LIVE lowerdir=/lower/0:/lower/1[:/a-z0-9]* $md5 [^ ]*/live/root\.0\.squashfs [^ ]*/live/root\.1\.squashfs" \
                "psboot.dir=LABEL=pcroot:psboot"
            told live-split "PSBOOT-QEMU-BOOTC overlay -gone-opaque-new-rw psboot-test=bootc" ||
                { echo "live-split: not the image's files"; grep -a "PSBOOT-QEMU" "$OUT/live-split.log"; exit 1; }
        fi
        unset SERIAL_KEYS
        rm -f "$W/live.img"
        kill $!
    fi
fi
[ "$ARCH" != aarch64 ] && group bootc && have "bootc, uefi-bootc, uboot-bootc" BOOTC_DISK || finish
# Arguments psboot does not know go on to the entry; with no root= in it, psboot adds the one gpt-auto would find.
bootc() { # <name> [<kernel arguments>]
    run "$1" "Welcome to .*Fedora" "psboot.root=LABEL=EFI-SYSTEM ${2:-systemd.unit=poweroff.target}"
    local log
    log="$(sed 's/\x1b\[[0-9;]*[a-zA-Z]//g' "$OUT/$1.log")"
    grep -aE "psboot: extra|Command line:|bootc-root-setup|EXT4-fs|erofs|Power down" <<<"$log" | sed 's/digest=[^ ]*/digest=.../' | tail -12
    grep -aqE "Command line:.*root=PARTUUID=.*composefs.digest=|Command line:.*composefs.digest=.*root=PARTUUID=" <<<"$log" ||
        { echo "$1: no composefs.digest= and root= after the kexec"; return 1; }
    grep -aq "Finished bootc-root-setup" <<<"$log" || { echo "$1: bootc-root-setup did not finish"; return 1; }
}
bootc bootc
! have uefi-bootc OVMF || FW=uefi bootc uefi-bootc
if have uboot-bootc UBOOT_SHIM; then
    # Through U-Boot's UEFI: at shutdown the system saves U-Boot's variables in psboot/ on its ESP.
    cp --sparse=always "$BOOTC_DISK" "$W/bootc.img"
    BOOTC_DISK="$W/bootc.img" SNAPSHOT=off INITRD="$W/psboot-uefi.img" bootc uboot-bootc psboot-test.poweroff
    grep -aE "efi: EFI v.* by Das U-Boot" "$OUT/uboot-bootc.log" || { echo "uboot-bootc: no UEFI from U-Boot"; exit 1; }
    esp_field() { sfdisk -d "$W/bootc.img" | awk -F'[ ,=]+' -v t="$ESP_TYPE" -v k="$1" \
        '$0 ~ t {for (i = 1; i < NF; i++) if ($i == k) print $(i + 1)}'; }
    esp=$(esp_field start)
    mdir -i "$W/bootc.img@@$((esp * 512))" ::/psboot/ubootefi.var ||
        { echo "uboot-bootc: no ubootefi.var on the ESP"; grep -a "psboot-efivars\|efivars" "$OUT/uboot-bootc.log"; exit 1; }
    # LoaderDevicePartUUID names the partition psboot was started from: QEMU's -kernel started it from none.
    mcopy -i "$W/bootc.img@@$((esp * 512))" ::/psboot/ubootefi.var "$W/vars"
    ! tr -d '\0' < "$W/vars" | grep -aq LoaderDevicePartUUID ||
        { echo "uboot-bootc: a LoaderDevicePartUUID, though psboot was started from no partition"; exit 1; }
    rm -f "$W/bootc.img" "$W/vars"
fi
# Another kernel: the install's /var has a bundle (psboot-build bundle) of BUNDLE_MODULES' kernel, whose symbol
# the image's own kernel does not set. psboot boots it with the image's initramfs, the bundle's archive and a file of
# the ESP it was started from (as a Mac's vendorfw); the OS comes up on it with the bundle's modules on
# /usr/lib/modules, its firmware, its run files and its units, SELinux enforcing without denials. Its psbootctl
# takes the entry's boot counter off, bootupd is skipped, and its first user is made. Then on the one kept before it, by
# "Previous kernel" among the entry's versions, and by itself when the new one fails twice. Last, bootc switch.
if have bundle BUNDLE_MODULES OVMF PSBOOT_OUT; then
    b="$W/bundle"
    rm -rf "$b" && mkdir -p "$b/run/systemd/system/multi-user.target.wants" "$b/esp/vendorfw"
    cat > "$b/run/psboot-test.sh" <<'CHECKS'
exec >/dev/ttyS0 2>&1
k="$(uname -r)"
to=/var/lib/psboot/test-switch
if [ -e "$to" ]; then
    image="$(cat "$to")"
    if [ "$(bootc status --format json | jq -r .status.booted.image.image.image)" = "$image" ]; then
        echo "PSBOOT-TEST due $(systemctl is-active psboot-kernel-due.timer)"
        systemctl start psboot-kernel-update.service
        [ -e /var/lib/psboot/kernel.due ] || echo "PSBOOT-TEST due no more"
        systemctl start bootc-fetch-updates.service
        # systemd forgets a unit that is done and gives defaults for it: the journal has how it ended.
        journalctl --sync
        journalctl -b -o cat -u bootc-fetch-updates.service | tail -n 3 | sed "s/^/PSBOOT-TEST fetch-log /"
        echo "PSBOOT-TEST fetch $(journalctl -b -o cat -u bootc-fetch-updates.service | grep -c "^Finished ")"
        echo "PSBOOT-TEST switched to $image on $k"
        systemctl --no-block poweroff
    else
        nm-online -q -t 60
        rm -f /var/lib/psboot/test-update
        bootc switch --quiet "$image" || { systemctl --no-block poweroff; exit; }
        for _ in $(seq 30); do [ ! -e /var/lib/psboot/test-update ] || break; sleep 1; done
        echo "PSBOOT-TEST staged update $(cat /var/lib/psboot/test-update) due $(ls /var/lib/psboot/kernel.due)"
        systemctl --no-block reboot
    fi
    exit
fi
echo "PSBOOT-TEST uname $k"
echo "PSBOOT-TEST modules $(findmnt -n -o SOURCE /usr/lib/modules)"
systemctl restart psboot-kernel.service
echo "PSBOOT-TEST binds $(grep -c ' /usr/lib/modules ' /proc/self/mountinfo)"
for m in dummy tun veth; do
    [ -n "$(find "/usr/lib/modules/$k" -name "$m.ko*")" ] || continue
    modprobe "$m" && grep -q "^$m " /proc/modules && echo "PSBOOT-TEST modprobe $m"
    break
done
# A system extension with that module, merged and taken off again.
x=/run/extensions/psboot-test
mkdir -p "$x/usr/lib/extension-release.d" "$x/usr/lib/modules/$k/extra"
echo ID=_any > "$x/usr/lib/extension-release.d/extension-release.psboot-test"
cp "$(modinfo -n "$m")" "$x/usr/lib/modules/$k/extra/"
chcon -R --reference=/usr "$x/usr"
systemctl reload-or-restart systemd-sysext.service
echo "PSBOOT-TEST extension on $(stat -c '%n %C' "$(modinfo -n "$m")")"
rm -r "$x"
systemctl reload-or-restart systemd-sysext.service
echo "PSBOOT-TEST extension off $(modinfo -n "$m")"
echo "PSBOOT-TEST selinux $(getenforce 2>/dev/null)"
echo "PSBOOT-TEST label $(stat -c %C "$(modinfo -n "$m")" 2>/dev/null)"
echo "PSBOOT-TEST digests $(cat /run/psboot-kernel/digests)"
echo "PSBOOT-TEST tries $(cat /var/lib/psboot/kernel/tries)"
systemctl start psboot-kernel-hook.service
echo "PSBOOT-TEST hook $(systemctl is-active psboot-kernel-hook.service) $(cat /var/lib/psboot/test-hook)"
[ -s /run/psboot-kernel/firmware/psboot-test.fw ] && echo "PSBOOT-TEST esp file"
mkdir -p /var/nix && mount --bind /var/nix /nix && touch /nix/x
echo "PSBOOT-TEST mkdir $(ls /var/nix) $(ls -d /psboot-test) $(touch /psboot-test/x 2>/dev/null || echo read-only)"
echo "PSBOOT-TEST units $(systemctl is-active psboot-kernel-staged.path) $(systemctl is-active psboot-kernel-due.timer)" \
    "$(systemctl is-enabled psboot-kernel-update.timer bootc-fetch-updates.timer | xargs)"
# Without network-online.target: QEMU's NetworkManager starts hostnamed, whose socket Fedora's policy denies.
systemctl start --job-mode=ignore-dependencies psboot-kernel-update.service
echo "PSBOOT-TEST update $(cat /var/lib/psboot/test-update 2>/dev/null)"
systemctl start psboot-bless.service
echo "PSBOOT-TEST bless $(/run/psboot-kernel/bin/psbootctl bless status) health $(systemctl is-active psboot-health.service)"
echo "PSBOOT-TEST bootupd $(systemctl show -P ConditionResult bootloader-update.service)"
# What the console asks for, here by hand: the unit is off (PSBOOT_BUNDLE_CMDLINE=).
printf '%s\n' 'no name' x x tester 'psboot 42' other tester 'psboot 42' 'psboot 42' | sh /run/psboot-kernel/first-user.sh
echo "PSBOOT-TEST user $(id -Gn tester) $(ls -Zd /home/tester/) $(grep -c '^tester:\$' /etc/shadow)"
sh /run/psboot-kernel/first-user.sh </dev/null && echo "PSBOOT-TEST user not asked again"
# Denials that stood: Fedora's permissive domains (bootupd_t) only log theirs.
journalctl -b -o cat | grep 'avc:  denied' | grep -v 'permissive=1' | sed 's/^/PSBOOT-TEST avc /'
# After the denials: bootc tries a label that is none with chcon, which logs one.
echo "PSBOOT-TEST bootc $(bootc status --format json | jq -r '.status.booted != null')"
systemctl list-units --failed --no-legend --plain | sed 's/^/PSBOOT-TEST failed /'
echo "PSBOOT-TEST done"
sleep 1
systemctl --no-block poweroff
CHECKS
    printf '%s\n' '[Unit]' 'After=multi-user.target psboot-kernel-good.service' '[Service]' Type=oneshot 'ExecStart=/bin/bash /run/psboot-test.sh' \
        > "$b/run/systemd/system/psboot-test.service"
    ln -s ../psboot-test.service "$b/run/systemd/system/multi-user.target.wants/"
    # Empty, so masked: a getty that starts hangs the console up under the checks' lines.
    : > "$b/run/systemd/system/serial-getty@ttyS0.service"
    printf '#!/bin/sh\necho "$*" > /var/lib/psboot/test-update\n' > "$b/update"
    printf '#!/bin/sh\necho "$*" >> /var/lib/psboot/test-hook\n' > "$b/hook"
    echo firmware > "$b/esp/vendorfw/psboot-test.fw"
    (cd "$b/esp" && find vendorfw | cpio -o -H newc -R 0:0 --quiet) > "$W/psboot-test.cpio"
    echo systemd.firstboot=no > "$b/cmdline"
    PSBOOT_BUNDLE_NATIVE=CONFIG_PSBOOT_TEST_NATIVE PSBOOT_BUNDLE_RUN="$b/run" PSBOOT_BUNDLE_UPDATER="$b/update" \
        PSBOOT_BUNDLE_ESP=psboot-test.cpio PSBOOT_BUNDLE_CMDLINE="$b/cmdline" PSBOOT_BUNDLE_FILES="$b/hook" \
        PSBOOT_BUNDLE_PSBOOTCTL="$PSBOOT_OUT/psbootctl-$ARCH" \
        b bundle "$BUNDLE_MODULES" "$b/out"
    cp --sparse=always "$BOOTC_DISK" "$W/bundle.img"
    # In a subshell, whose trap leaves no mount and no loop device when a step fails.
    on_each() ( # <shell commands, in each file system of the install>
        loop="$(sudo losetup -P --show -f "$W/bundle.img")"
        trap 'sudo umount "$b/m" 2>/dev/null || :; sudo losetup -d "$loop"' EXIT
        mkdir -p "$b/m"
        for p in "$loop"p*; do
            sudo mount "$p" "$b/m" 2>/dev/null || continue
            (cd "$b/m" && sudo sh -ec "$1")
            sudo umount "$b/m"
        done
    )
    in_var() { # <shell commands, in the install's /var/lib/psboot>
        on_each "[ -d composefs ] || exit 0; mkdir -p state/os/default/var/lib/psboot; cd state/os/default/var/lib/psboot; $1"
    }
    in_var "for k in kernel kernel.previous; do mkdir \$k; cp '$b/out'/* \$k/; chmod +x \$k/hook; echo sha256:\$k > \$k/digests; done"
    # The entry with a counter, which the bundle's psbootctl takes off.
    # Its composefs root gets directories.
    # shellcheck disable=SC2016
    on_each 'for f in loader/entries/*.conf; do [ ! -f "$f" ] ||
        { sed -i "/^options /s|$| psboot.mkdir=/nix,/usr,/psboot-test|" "$f"; mv "$f" "${f%.conf}+3.conf"; }; done'
    want="$(cat "$b/out/release")"
    BOOTC_DISK="$W/bundle.img" SNAPSHOT=off ESP_FILE="$W/psboot-test.cpio" FW=uefi \
        run bundle "PSBOOT-TEST done" "psboot.root=LABEL=EFI-SYSTEM psboot.count=always"
    log="$(said bundle)"
    grep -a "PSBOOT-TEST\|psboot: .*kernel" <<<"$log"
    check() { grep -aq "$1" <<<"$log" || { echo "bundle: $2"; exit 1; }; }
    check "psboot: .*: booting the kernel in its /var/lib/psboot/kernel[[:space:]]*$" "psboot did not boot the bundle"
    check "PSBOOT-TEST digests sha256:kernel[[:space:]]*$" "the system does not know its bundle"
    check "psboot: the kernel $want is new: try 1 of 2" "the new bundle's boot was not counted"
    check "PSBOOT-TEST tries good" "the bundle was not marked good"
    check "PSBOOT-TEST hook active good /[[:space:]]*$" "the platform's hook was not told once"
    check "PSBOOT-TEST uname $want" "not booted on $want"
    check "PSBOOT-TEST modules .*psboot-kernel/modules" "/usr/lib/modules is not the bundle's"
    check "PSBOOT-TEST binds 1[[:space:]]*$" "the modules are bound again when psboot-kernel.service runs again"
    check "PSBOOT-TEST extension on .*/updates/below/extra/.*modules_object_t" "a system extension's module is not among the bundle's"
    check "PSBOOT-TEST extension off .*/kernel/" "a system extension's module stays when the extension goes"
    check "PSBOOT-TEST modprobe " "no module loaded from the bundle"
    check "PSBOOT-TEST esp file" "the ESP's file is not in the bundle's firmware"
    check "PSBOOT-TEST units active inactive disabled disabled" "no look for a staged image, or a timer that is not off"
    check "PSBOOT-TEST mkdir x /psboot-test read-only" "no directories of psboot.mkdir= on the read-only root"
    check "PSBOOT-TEST bootc true" "bootc does not know the image it runs under them"
    check "PSBOOT-TEST update kernel" "the update service did not run the updater"
    check "PSBOOT-TEST bless good health active" "the counted boot was not marked good"
    check "PSBOOT-TEST bootupd no" "bootupd's update was not skipped"
    check "PSBOOT-TEST user tester wheel .*:user_home_dir_t:.* 1[[:space:]]*$" "no first user"
    check "PSBOOT-TEST user not asked again" "a first user asked for again"
    if grep -aq "PSBOOT-TEST selinux Enforcing" <<<"$log"; then
        check "PSBOOT-TEST label .*modules_object_t" "the modules are not labeled as modules"
        ! grep -aq "PSBOOT-TEST avc " <<<"$log" || { echo "bundle: SELinux denials"; exit 1; }
    fi
    BOOTC_DISK="$W/bundle.img" ESP_FILE="$W/psboot-test.cpio" FW=uefi KEYS=m STEPS=" versions:end,ret" \
        run bundle-previous "PSBOOT-TEST digests sha256:kernel.previous" "psboot.root=LABEL=EFI-SYSTEM"
    told bundle-previous "booting the kernel in its /var/lib/psboot/kernel.previous" ||
        { echo "bundle-previous: psboot did not boot the bundle kept"; exit 1; }
    # A new kernel that panics: it has no init to run, and no root it can mount.
    in_var "rm kernel/tries; echo rdinit=/psboot-test-none >> kernel/cmdline"
    BOOTC_DISK="$W/bundle.img" SNAPSHOT=off RESTART=1 ESP_FILE="$W/psboot-test.cpio" FW=uefi \
        run bundle-fallback "PSBOOT-TEST digests sha256:kernel.previous" "psboot.root=LABEL=EFI-SYSTEM"
    told bundle-fallback "the kernel $want is new: try 2 of 2" ||
        { echo "bundle-fallback: the new kernel was not tried twice"; exit 1; }
    # The installed system's own bootc switches to another stock image, which comes up on the bundle still in /var.
    image=quay.io/centos-bootc/centos-bootc:stream10
    in_var "rm -r kernel; mv kernel.previous kernel; echo $image > test-switch"
    BOOTC_DISK="$W/bundle.img" SNAPSHOT=off RESTART=1 FWD=8022 ESP_FILE="$W/psboot-test.cpio" FW=uefi \
        run bundle-switch "PSBOOT-TEST switched to $image on $want" "psboot.root=LABEL=EFI-SYSTEM"
    for w in "staged update kernel due /var" "due active" "due no more" "fetch 1"; do
        told bundle-switch "PSBOOT-TEST $w" ||
            { echo "bundle-switch: no '$w'"; grep -a "PSBOOT-TEST" "$OUT/bundle-switch.log"; exit 1; }
    done
    rm -rf "$W/bundle.img" "$b"
fi
