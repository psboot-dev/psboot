#!/bin/bash
# psboot-stub booting an OS from the ESP or XBOOTLDR itself beside systemd-boot: each boots the same
# disk in QEMU, and what the OS finds must be the same: the entry, its arguments and initrds, the Boot Loader
# Interface's variables, and the files' names after it. And what the stub leaves to psboot's Linux, here a stand-in that
# says why.
# Without /dev/kvm: under a runner's nested KVM either loader hangs now and then, and it is no faster.
# Usage: tests/direct.sh <psboot-stub.efi> <vmlinuz, an EFI program> <out> [<case>...]
#   OVMF=<OVMF_CODE.fd>        default: Ubuntu's; its variables beside it
#   JOBS=<n>                   cases at once, two machines each, default 4
#   SYSTEMD_BOOT=<directory>   systemd-boot, its stub: default the distribution's
#   DRIVERS=<directory>        rEFInd's file system drivers, for the cases with ext4; without them those are left out,
#                              but where CI or this is set
#   LIMINE=<BOOTX64.EFI>       Limine 12, for the case with a kernel of its own; left out as those with ext4
#   PAD=<EFI driver>           tests/driver's stand-in for a USB pad, for the cases with one, and beside it the one that breaks the
#                              firmware; left out as those with ext4
# shellcheck disable=SC2317,SC2329 # the cases are called by name
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
STUB="$(realpath "$1")" LINUX="$(realpath "$2")" OUT="$(realpath -m "$3")"
shift 3
OVMF="${OVMF:-/usr/share/OVMF/OVMF_CODE_4M.fd}" SD="${SYSTEMD_BOOT:-/usr/lib/systemd/boot/efi}" JOBS="${JOBS:-4}"
WITH_DRIVERS="${CI:-}${DRIVERS:-}" DRIVERS="${DRIVERS:-/usr/share/refind/refind/drivers_x64}"
WITH_LIMINE="${CI:-}${LIMINE:-}" LIMINE="${LIMINE:-/usr/share/limine/BOOTX64.EFI}"
WITH_PAD="${CI:-}${PAD:-}" PAD="${PAD:-$HERE/driver/target/x86_64-unknown-uefi/release/psboot-test-pad.efi}"
BROKEN="$(dirname "$PAD")/psboot-test-broken.efi"
export SOURCE_DATE_EPOCH=0
ESP=C12A7328-F81F-11D2-BA4B-00A0C93EC93B
XBOOTLDR=BC13C2FF-59E6-4262-A352-B275FD6F7172
ROOT=4F68BCE3-E8CD-4DB1-96E7-FBCAF984B709 # x86-64's
DATA=0FC63DAF-8483-4772-8E79-3D69D8477DE4
PASS=psboot
ID=6b6f6f74-0000-4000-8000-00000000000 # and a digit
LOADER=4a67b082-0a4c-41cf-b6c7-440b29bb8c4f
GLOBAL=8be4df61-93ca-11d2-aa0d-00e098032b8c # the firmware's own variables
FWUPD=0abba7dc-e516-4167-bbf5-4d9d1c739416
SYSTEMD=8cf2644b-4b0b-428f-9387-6d876050dc67
PSBOOT="$(sed -n 's/^pub const GUID: &str = "\(.*\)";/\1/p' "$HERE/../crates/lib/psboot-chain/src/lib.rs")"
t() { cargo run -q --locked --manifest-path "$HERE/../Cargo.toml" -p psboot-test -- "$@"; }
b() { cargo run -q --locked --manifest-path "$HERE/../Cargo.toml" -p psboot-build -- "$@"; }
W="$(mktemp -d)"
trap 'rm -rf "$W"' EXIT
rm -rf "$OUT" && mkdir -p "$OUT"

# What the distribution's systemd-boot has: older ones measure no SMBIOS, do not restart for reboot-on-error and give the
# firmware no updates.
knows() { strings "$SD/systemd-bootx64.efi" "${@:2}" | grep "$1" > /dev/null; }
SMBIOS="" RESTARTS="" UPDATES=""
! knows LoaderPcrSMBIOS -el || SMBIOS=1
! knows reboot-on-error || RESTARTS=1
! knows BootloaderSupportsFwupd -el || UPDATES=1

# The OS of every entry, and psboot's Linux: an initrd that says what it finds.
cat > "$W/init" <<INIT
#!/bin/busybox sh
b=/bin/busybox
\$b mount -t proc proc /proc
\$b mount -t sysfs sys /sys
\$b mount -t efivarfs efivarfs /sys/firmware/efi/efivars
echo 1 > /proc/sys/kernel/printk
# A variable's UCS-2 text, of letters whose high byte is 0; a space between two strings.
var() { [ ! -e "/sys/firmware/efi/efivars/\$1" ] ||
    \$b tail -c +5 "/sys/firmware/efi/efivars/\$1" | \$b tr '\\000' '~' | \$b sed 's/~~~\$//; s/~~~/ /g; s/~//g'; }
\$b mount -t devtmpfs dev /dev
exec > /dev/ttyS0
\$b sleep 1
echo
if [ -e /psboot ]; then
    \$b grep -q psboot.menu= /proc/cmdline && menu=" with its menu"
    for w in \$(\$b cat /proc/cmdline); do case \$w in psboot.open=*) menu=" with \$w" ;; esac; done
    echo "FOUND psboot=\$(var StubNotDirect-$PSBOOT)\$menu"
    [ ! -e /sys/class/tpm/tpm0 ] || echo "FOUND of psboot PCR 11=\$(\$b cat /sys/class/tpm/tpm0/pcr-sha256/11)"
else
    echo "FOUND cmdline=\$(\$b cat /proc/cmdline)"
    echo "FOUND initrds=\$(cd / && echo initrd-*)"
    for f in /etc/cryptsetup-keys.d/*.key; do [ ! -e "\$f" ] || echo "FOUND keys=\${f##*/}=\$(\$b cat "\$f")"; done
    [ ! -e /.extra/credentials ] && [ ! -e /.extra/sysext ] || echo "FOUND extra=\$(cd /.extra && echo credentials/* sysext/*)"
    [ ! -e /usr/lib/psboot-mkdir/names ] || echo "FOUND mkdir=\$(\$b cat /usr/lib/psboot-mkdir/names)"
    for v in LoaderEntries LoaderEntrySelected LoaderBootCountPath LoaderEntryOneShot LoaderEntryLastBooted LoaderConfigTimeoutOneShot \
        LoaderConfigConsoleMode; do
        echo "FOUND \$v=\$(var \$v-$LOADER)"
    done
    echo "FOUND SecureBoot=\$(\$b tail -c 1 /sys/firmware/efi/efivars/SecureBoot-$GLOBAL | \$b tr '\\000\\001' 01)"
    echo "FOUND fwupd=\$(var BootloaderSupportsFwupd-$FWUPD | \$b tr '\\001' 1)"
    echo "FOUND systemd=\$(cd /sys/firmware/efi/efivars && echo *-$SYSTEMD)"
    echo "FOUND systemd-boot=\$(var LoaderInfo-$LOADER | \$b grep -c systemd-boot)"
    for v in LoaderTimeInitUSec LoaderTimeExecUSec; do echo "TIME \$v=\$(var \$v-$LOADER)"; done
    [ ! -e /sys/class/tpm/tpm0 ] || for p in 1 5 9 11 12 13; do echo "FOUND PCR \$p=\$(\$b cat /sys/class/tpm/tpm0/pcr-sha256/\$p)"; done
fi
echo END
\$b sleep 1
\$b poweroff -f
INIT
initrd() { # <file> <a file in it to tell it by>
    printf '%s\n' "dir /bin 755" "dir /dev 755" "dir /proc 755" "dir /sys 755" "dir /usr 755" "dir /usr/lib 755" "nod /dev/console 600 c 5 1" \
        "file /bin/busybox $(command -v busybox) 755" "file /init $W/init 755" "file /$2 $W/init 644" | t cpio > "$1"
}
initrd "$W/psboot.img" psboot
initrd "$W/initrd-1" initrd-1
printf '%s\n' "file /initrd-2 $W/init 644" | t cpio > "$W/initrd-2"
CMDLINE="$(b cmdline)"
psboot() { # <out> [<more of its command line>]
    ukify build --stub "$STUB" --linux "$LINUX" --initrd "$W/psboot.img" --cmdline "$CMDLINE psboot.quiet=0${2:+ $2}" \
        --output "$1" > /dev/null
}
psboot "$W/psboot.efi"
# As psboot-build signs one, and one with a menu of its own.
psboot "$W/psboot-locked.efi" lockdown=integrity
psboot "$W/psboot-menu.efi" psboot.menu=1
# As two files: psboot.efi, and its Linux.
SPLIT="$W/psboot-split.efi"
printf 'ID=psboot\n' > "$W/osrel"
printf %s "$CMDLINE psboot.quiet=0" > "$W/cmdline"
b uki "$STUB" "$SPLIT" ".osrel:@$W/osrel" ".cmdline:@$W/cmdline" > /dev/null
PSBOOT_ARCH=x86_64 b uki - "$W/linux.efi" ".osrel:@$W/osrel" ".initrd:@$W/psboot.img" ".linux:@$LINUX" > /dev/null

openssl req -x509 -newkey rsa:2048 -nodes -subj /CN=psboot-test -days 3650 -keyout "$W/db.key" -out "$W/db.crt" 2> /dev/null
cert-to-efi-sig-list -g "${ID}0" "$W/db.crt" "$W/db.esl"
uki() { # <out> <os-release's VERSION_ID> [<ukify's arguments>]
    ukify build --stub "$SD/linuxx64.efi.stub" --linux "$LINUX" --initrd "$W/initrd-1" --cmdline "console=ttyS0 uki=$2" \
        --os-release "$(printf '%s\n' ID=test 'PRETTY_NAME="Test OS"' "VERSION_ID=$2")" "${@:3}" --output "$1" > /dev/null
}
uki "$W/uki-1.efi" 1
uki "$W/uki-2.efi" 2
uki "$W/uki-locked.efi" 3 --cmdline "console=ttyS0 uki=3 lockdown=integrity"
# A plugin, as psboot-build ends one that only a menu needs.
{
    printf '%s\n' "dir /etc 755" | t cpio | zstd -q
    printf 'P*M\030\027\0\0\0psboot unmenued nothing'
} > "$W/plugin.psb"

# A case fills the ESP in $E and maybe an XBOOTLDR in $X, or a partition of the type $KIND, sets variables, and says
# what the stub is to do: "direct", as systemd-boot; "boots" where that has nothing like it, and what the OS is to find;
# or "psboot" and why.
entry() { # <file> <lines>
    mkdir -p "$(dirname "$1")"
    printf '%s\n' "${@:2}" > "$1"
}
kernel() { # <partition>
    cp "$LINUX" "$1/vmlinuz"
    cp "$W/initrd-1" "$W/initrd-2" "$1/"
}
os() { # <partition> <file> [<lines>]: an entry of the kernel there
    entry "$1/loader/entries/$2" "linux /vmlinuz" "initrd /initrd-1" "options console=ttyS0 entry=$2" "${@:3}"
}
setvar() { VARS+=("$1=$2"); }
hex() { od -An -v -tx1 | tr -d ' \n'; }
ucs2() { printf '%s\0' "$1" | iconv -t UTF-16LE | hex; }
le() { printf "%0$(($2 * 2))x" "$1" | fold -w2 | tac | tr -d '\n'; } # <number> <bytes>
path() { # <file on the ESP>: its device path
    local file u="${ID//-/}1"
    file="$(ucs2 "$1")"
    echo "04012a00$(le 1 4)$(le 2048 8)$(le 409600 8)$(guid "$u")0202""0404$(le $((${#file} / 2 + 4)) 2)${file}7fff0400"
}
guid() { # <its digits>
    echo "$(le "0x${1:0:8}" 4)$(le "0x${1:8:4}" 2)$(le "0x${1:12:4}" 2)${1:16}"
}
option() { # <number> <description> <file on the ESP>: a boot option of the firmware's, after those before it
    local path
    path="$(path "$3")"
    OPTIONS+=("Boot$1=$(le 1 4)$(le $((${#path} / 2)) 2)$(ucs2 "$2")$path")
    ORDER+="$(le "0x$1" 2)"
}
signed() { sbsign --key "$W/db.key" --cert "$W/db.crt" --output "$2" "$1" 2> /dev/null; } # <file> <out>

case_order() { # systemd-boot's order, and an entry without its kernel, a hidden one, one for another machine
    kernel "$E"
    os "$E" old.conf "sort-key os" "version 6.9"
    os "$E" new.conf "sort-key os" "version 6.10"
    os "$E" zz.conf "version 9"
    os "$E" .hidden.conf "sort-key a"
    os "$E" other.conf "sort-key a" "architecture mips"
    entry "$E/loader/entries/gone.conf" "linux /gone" "sort-key a"
}
case_usb() { # psboot on a USB drive
    case_order
    DISK="qemu-xhci -device usb-storage"
}
case_virtio() { # and in a virtual machine
    case_order
    DISK="virtio-blk-pci"
}
case_text() { # its lines as systemd-boot reads them: CR LF, quotes, several initrds and options, no newline at the end
    kernel "$E"
    mkdir -p "$E/loader/entries"
    printf 'title "A title"\r\nlinux\t/vmlinuz\r\ninitrd /initrd-1\ninitrd  /initrd-2\n# options no=1\noptions console=ttyS0 "a b"\noptions  "c  d"' \
        > "$E/loader/entries/Text.CONF"
}
case_default() { # loader.conf's glob, and its boot counted
    kernel "$E"
    entry "$E/loader/loader.conf" "default b*" "timeout 0"
    os "$E" a.conf "sort-key a"
    os "$E" b+3.conf "sort-key b"
}
case_default_latin1() { # a loader.conf that is no UTF-8, and its measurement
    case_default
    printf '# \351\n' >> "$E/loader/loader.conf"
    TPM=1
}
case_plugins() { # psboot's own, one signed, which only its menu needs
    case_default
    mkdir -p "$E/psboot/plugins"
    cp "$W/plugin.psb" "$E/psboot/plugins/a.psb"
    cp "$W/plugin.psb" "$E/psboot/b.psb"
    b sign "$W/db.key" "$E/psboot/b.psb" > /dev/null
}
case_tries() { # one out of tries goes last; the next has tried once
    kernel "$E"
    os "$E" a+0-3.conf "sort-key a"
    os "$E" b+2-1.conf "sort-key b"
    os "$E" c.conf "sort-key c"
}
case_dead() { # nothing but entries out of tries
    kernel "$E"
    os "$E" a+0-3.conf
}
case_readonly() { # a file nobody may write is not renamed
    kernel "$E"
    os "$E" a+3.conf
    READONLY=/loader/entries/a+3.conf
}
case_every() { # arguments for every entry, which systemd-boot is told as the entry's, and options that say nothing here
    kernel "$E"
    entry "$E/psboot/config" "mitigations=off console=ttyS0 rw # one" "psboot.theme=x psboot.uefi=0"
    os "$E" a+3.conf "options x -- y"
    THEIRS="sed -i 's/ -- y/ mitigations=off -- y/' loader/entries/a+3.conf"
}
case_every_uki() { # after a UKI's own
    mkdir -p "$E/EFI/os"
    cp "$W/uki-1.efi" "$E/EFI/os/1.efi"
    entry "$E/psboot/config" "mitigations=off"
    entry "$E/loader/entries/a.conf" "efi /EFI/os/1.efi"
    THEIRS="echo options console=ttyS0 uki=1 mitigations=off >> loader/entries/a.conf"
}
case_uki() { # UKIs found on their own, the newest counted, beside an entry file
    mkdir -p "$E/EFI/Linux"
    cp "$W/uki-1.efi" "$E/EFI/Linux/test-1.efi"
    cp "$W/uki-2.efi" "$E/EFI/Linux/Test-2+2-1.efi"
    kernel "$E"
    os "$E" z.conf
}
case_uki_entry() { # an entry file's UKI, with arguments of the entry's and without
    mkdir -p "$E/EFI/os"
    cp "$W/uki-1.efi" "$E/EFI/os/1.efi"
    entry "$E/loader/entries/a.conf" "efi /EFI/os/1.efi" "options console=ttyS0 entry=a"
    entry "$E/loader/entries/b.conf" "efi /EFI/os/1.efi" "sort-key b"
    entry "$E/loader/loader.conf" "default a.conf"
}
case_uki_implied() { case_uki_entry; rm "$E/loader/loader.conf"; }
case_xbootldr() { # the entries on their own boot partition, loader.conf on the ESP
    kernel "$X"
    os "$X" a.conf "sort-key a"
    os "$X" b+1.conf "sort-key b"
    entry "$E/loader/loader.conf" "default b*"
}
ext4() { # <the directory of $X that is /boot>: `loader` and `boot` links, as ostree makes them
    mv "$1/loader" "$1/loader.1"
    ln -s loader.1 "$1/loader"
    ln -s . "$1/boot"
    mkdir -p "$E/EFI/systemd/drivers"
    cp "$DRIVERS/ext4_x64.efi" "$E/EFI/systemd/drivers/"
    FS=ext4
}
case_ext4() { # a boot partition that a driver reads, its UKI there once
    entry "$E/loader/loader.conf" "default a.conf"
    kernel "$X"
    os "$X" a.conf
    mkdir -p "$X/EFI/Linux"
    cp "$W/uki-1.efi" "$X/EFI/Linux/test.efi"
    ext4 "$X"
}
case_ext4_root() { # in a root's /boot
    mkdir "$X/boot"
    kernel "$X/boot"
    os "$X/boot" a.conf
    ext4 "$X/boot"
    boots a.conf "$ROOT"
}
# shellcheck disable=SC2016 # GRUB's variable
case_ext4_grubenv() { # a grubenv that is a link to the ESP, as EL 8 makes it: its variables and the saved default
    kernel "$X"
    entry "$X/loader/entries/a.conf" "linux /vmlinuz" "initrd /initrd-1" 'options $kernelopts entry=a'
    os "$X" b.conf
    mkdir -p "$X/grub2" "$X/efi"
    ln -s ../efi/EFI/redhat/grubenv "$X/grub2/grubenv"
    entry "$E/EFI/redhat/grubenv" "# GRUB Environment Block" "saved_entry=a" "kernelopts=console=ttyS0 ro" "################"
    ext4 "$X"
    WANT=boots FOUND=("cmdline=console=ttyS0 ro entry=a" "LoaderEntrySelected=a.conf")
}
case_ext4_grubenvs() { # of two the stub cannot tell which
    case_ext4_grubenv
    entry "$E/EFI/centos/grubenv" "# GRUB Environment Block"
    WANT="psboot GRUB's variables are on an ESP, where is not clear"
}
case_ext4_grubenvs_own() { # which the stub's own driver can
    case_ext4_grubenvs
    rm -r "$E/EFI/systemd/drivers"
    split
    WANT=boots
}
case_ext4_unsigned() { # a driver that Secure Boot refuses: the stub's own
    case_ext4
    signed "$LINUX" "$X/vmlinuz"
    boots a.conf
    SECURE=1 PSBOOT_EFI="$W/psboot-locked.efi" FOUND[0]="cmdline=console=ttyS0 entry=a.conf lockdown=integrity"
}
case_ext4_signed() {
    case_ext4
    signed "$DRIVERS/ext4_x64.efi" "$E/EFI/systemd/drivers/ext4_x64.efi"
    signed "$LINUX" "$X/vmlinuz"
    SECURE=1 PSBOOT_EFI="$W/psboot-locked.efi" ADDED=lockdown=integrity
}
case_ext4_journal() { # one that is still to be replayed, for a driver that does not
    case_ext4
    JOURNAL=1 WANT="psboot an ext4 that was not unmounted, whose journal the firmware does not read"
}
btrfs() { # <directory> <image>: a subvolume for each directory of the names an installer gives them
    local v subvolumes=()
    for v in @ @home; do [ ! -e "$1/$v" ] || subvolumes+=(--subvol "$v"); done
    truncate -s 128M "$2"
    # With its metadata twice they need more, and it makes the image larger.
    mkfs.btrfs -q -m single -U "${ID}6" --rootdir "$1" "${subvolumes[@]}" "$2" > /dev/null
}
xfs() { # <directory> <image>: of plain files
    tree() {
        local f
        for f in "$1"/*; do
            if [ -d "$f" ]; then echo "${f##*/} d--755 0 0" && tree "$f" && echo "\$"; else echo "${f##*/} ---644 0 0 $f"; fi
        done
    }
    { printf '%s\n' / "0 0" "d--755 0 0" && tree "$1" && echo "\$"; } > "$2.proto"
    # Smaller than one for use.
    truncate -s 128M "$2"
    mkfs.xfs -q --unsupported -m "uuid=${ID}6" -p "$2.proto" "$2" 2> /dev/null
}
luks() { # <directory> <image>: an ext4 in LUKS1, or with $LUKS 2 in LUKS2 with Argon2id
    local at key="$2.key" secret="secret,id=pass,file=$2.pass"
    printf %s "$PASS" > "$2.pass"
    truncate -s 64M "$2.plain"
    mke2fs -q -t ext4 -U "${ID}6" -d "$1" "$2.plain"
    qemu-img convert -O luks --object "$secret" -o key-secret=pass,iter-time=100 "$2.plain" "$2"
    if [ "$LUKS" = 2 ]; then
        # With no device mapper: what QEMU encrypted, behind a header with the same key.
        cryptsetup luksDump -q --dump-volume-key --volume-key-file "$key" --key-file "$2.pass" "$2" > /dev/null
        at="$(cryptsetup luksDump "$2" | awk '/^Payload offset:/ {print $3}')"
        mv "$2" "$2.1"
        truncate -s 128M "$2"
        cryptsetup luksFormat -q --type luks2 --pbkdf argon2id --pbkdf-memory 65536 --iter-time 100 --sector-size 512 \
            --cipher aes-xts-plain64 --key-size "$(($(stat -c %s "$key") * 8))" --volume-key-file "$key" --offset 32768 "$2" "$2.pass"
        dd if="$2.1" of="$2" bs=1M iflag=skip_bytes skip=$((at * 512)) seek=16 conv=notrunc,sparse status=none
    fi
    cryptsetup luksUUID -q --uuid "${ID}7" "$2"
    rm -f "$2".*
}
own() { # <file system> [<the directory of $X that is /boot>]: read by the stub itself
    FS="$1"
    kernel "${2:-$X}"
    os "${2:-$X}" a.conf "sort-key b"
    os "${2:-$X}" b.conf "sort-key a"
    boots b.conf
}
case_own_ext4() {
    own ext4
    FOUND+=("LoaderEntries=b.conf a.conf auto-reboot-to-firmware-setup")
}
case_own_ext4_tries() { # which it does not write to
    own ext4
    mv "$X/loader/entries/b.conf" "$X/loader/entries/b+3.conf"
    WANT="psboot the boot could not be counted"
}
case_own_ext4_journal() { own ext4; JOURNAL=1; }
case_own_xfs() { own xfs; }
case_own_btrfs() { # in a subvolume that is not the default one, after one without entries
    mkdir -p "$X/@/boot" "$X/@home/a"
    own btrfs "$X/@/boot"
    entry "$X/@/etc/fstab"
    boots b.conf "$ROOT"
}
bare() { # <the directory of $X that is /boot> <how GRUB calls it>: a root without entries, but a configuration of GRUB's
    local n
    kernel "$1"
    mkdir "$1/grub"
    {
        # shellcheck disable=SC2016 # GRUB's variables
        printf '%s\n' 'if [ "${next_entry}" ] ; then' '  set default="${next_entry}"' else '  set default="${saved_entry}"' 'fi'
        for n in 6.9 6.1 5.0; do
            [ "$n" = 5.0 ] || cp "$1/vmlinuz" "$1/vmlinuz-$n"
            printf '%s\n' "menuentry 'OS, with Linux $n' {" "  search --no-floppy --fs-uuid --set=root ${ID}6" \
                "  linux $2/vmlinuz-$n console=ttyS0 entry=$n" "  initrd $2/initrd-1 $2/initrd-2" "}"
        done
    } > "$1/grub/grub.cfg"
    rm "$1/vmlinuz"
    WANT=boots KIND="$ROOT"
    FOUND=("cmdline=console=ttyS0 entry=6.9" "initrds=initrd-1 initrd-2" "LoaderEntrySelected=auto-linux-vmlinuz-6.9"
        "LoaderEntries=auto-linux-vmlinuz-6.9 auto-linux-vmlinuz-6.1 auto-reboot-to-firmware-setup")
}
case_bare() { # the entry it has saved
    FS=ext4
    mkdir "$X/boot"
    bare "$X/boot" /boot
    entry "$X/boot/grub/grubenv" "# GRUB Environment Block" "saved_entry=OS, with Linux 6.1"
    FOUND[0]="cmdline=console=ttyS0 entry=6.1" FOUND[2]="LoaderEntrySelected=auto-linux-vmlinuz-6.1"
}
case_bare_btrfs() { # its files from the top of the file system
    FS=btrfs
    mkdir -p "$X/@/boot"
    bare "$X/@/boot" /@/boot
}
case_bare_other() { # beside a partition with entries
    case_bare
    kernel "$E"
    os "$E" a.conf
    boots a.conf "$ROOT"
}
case_bare_kernels() { # no configuration either
    FS=xfs
    mkdir -p "$X/boot"
    cp "$LINUX" "$X/boot/vmlinuz-6.9"
    cp "$W/initrd-1" "$X/boot/initramfs-6.9.img"
    WANT=boots KIND="$ROOT" FOUND=("cmdline=root=UUID=${ID}6 ro" "LoaderEntrySelected=auto-linux-vmlinuz-6.9")
}
boots() { # <entry> [<the type of $X's partition>]
    WANT=boots KIND="${2:-$KIND}"
    FOUND=("cmdline=console=ttyS0 entry=$1" "LoaderEntrySelected=${1/+3}")
}
case_root() { # a root's /boot, on a partition of its own without a type for it as bootc makes one, after a locked one
    mkdir "$X/boot"
    kernel "$X/boot"
    os "$X/boot" a.conf "linux /boot/vmlinuz"
    os "$X/boot" b+3.conf
    entry "$E/loader/loader.conf" "default b.conf"
    printf 'LUKS\272\276' > "$W/$1/before"
    boots b+3.conf "$DATA"
    FOUND+=("LoaderBootCountPath=\\loader\\entries\\b+2-1.conf")
}
case_root_grub() { # GRUB's root, as bootc installs one, whose bootc then looks in /boot and not on the ESP
    case_root "$1"
    entry "$E/EFI/os/grub.cfg" "configfile /boot/grub2/grub.cfg"
    FOUND+=("systemd-boot=0")
}
case_limine() { # Limine's: the default one, in a directory, with a macro and a file's hash
    kernel "$E"
    entry "$E/limine.conf" "default_entry: 3" "\${CONSOLE}=console=ttyS0" "/+OS" \
        "    //old" "    protocol: linux" "    path: boot():/vmlinuz" "    cmdline: \${CONSOLE} old" \
        "    //new" "    protocol: linux" "    path: boot():/vmlinuz#$(b2sum "$E/vmlinuz" | cut -c1-128)" \
        "    cmdline: \${CONSOLE} new" "    module_path: boot():/initrd-1" "    module_path: boot():/initrd-2"
    WANT=boots FOUND=("cmdline=console=ttyS0 new" "initrds=initrd-1 initrd-2" "LoaderEntries=os.old os.new auto-reboot-to-firmware-setup" "LoaderEntrySelected=os.new")
}
case_with_limine() { # a kernel that only Limine boots, by the Limine there, which is told which and shows no menu
    mkdir -p "$E/EFI/limine"
    cp "$LIMINE" "$E/EFI/limine/limine_x64.efi"
    as --32 -o "$E/kernel.o" "$HERE/multiboot.S"
    ld -m elf_i386 -Ttext=0x200000 -o "$E/kernel" "$E/kernel.o"
    entry "$E/limine.conf" "timeout: 30" "/Another" "protocol: multiboot" "path: boot():/kernel" "cmdline: another" \
        "/OS" "//A/B" "protocol: multiboot" "path: boot():/kernel" "cmdline: a kernel"
    setvar LoaderEntryOneShot os.a--b
    WANT=boots FOUND=("cmdline=a kernel")
}
case_limine_uki() { # a UKI in systemd-boot's directory, with the arguments Limine has for it
    mkdir -p "$E/EFI/Linux"
    cp "$W/uki-1.efi" "$W/uki-2.efi" "$E/EFI/Linux/"
    entry "$E/limine.conf" "/OS" "protocol: efi" "path: boot():/EFI/Linux/uki-1.efi" "cmdline: console=ttyS0 limine"
    WANT=boots FOUND=("cmdline=console=ttyS0 limine" "LoaderEntries=os uki-2.efi auto-reboot-to-firmware-setup" "LoaderEntrySelected=os")
}
case_root_grub_usb() { # beside another disk, whose entries are systemd-boot's
    case_root_grub "$1"
    CLONE="$W/$1/clone"
    mkdir "$CLONE"
    os "$CLONE" a.conf
}
case_beside_grub() { # systemd-boot's entries where GRUB is too
    case_xbootldr
    entry "$E/EFI/os/grub.cfg" "configfile /boot/grub2/grub.cfg"
}
case_clone() { # beside a disk with the same GUIDs, which the firmware finds first, and another entry
    kernel "$X"
    os "$X" b.conf
    CLONE="$W/$1/clone"
    mkdir "$CLONE"
    kernel "$CLONE"
    os "$CLONE" a.conf "sort-key a"
}
case_two() { # the XBOOTLDR's go before the ESP's
    kernel "$E"
    os "$E" a.conf
    kernel "$X"
    os "$X" z.conf
    boots z.conf
}
case_two_named() { # one asked for on the ESP
    case_two
    entry "$E/loader/loader.conf" "default a.conf"
    boots a.conf
}
case_two_esps() { # none on the one psboot is on
    kernel "$X"
    os "$X" a.conf
    entry "$E/loader/loader.conf" "timeout 0"
    boots a.conf "$ESP"
}
case_oneshot() { # LoaderEntryOneShot goes before the default, and is gone after
    kernel "$E"
    os "$E" a.conf
    os "$E" b.conf
    os "$E" c.conf
    setvar LoaderEntryOneShot a.conf
    setvar LoaderEntryDefault b.conf
}
case_oneshot_menu() { # the menu for this boot too, which none shows then: gone as well
    case_oneshot
    setvar LoaderConfigTimeoutOneShot 1
}
case_variable() { # LoaderEntryDefault goes before loader.conf's
    kernel "$E"
    os "$E" a.conf
    os "$E" b.conf
    entry "$E/loader/loader.conf" "default a.conf"
    setvar LoaderEntryDefault b.conf
}
case_saved() { # @saved: the one booted last
    kernel "$E"
    os "$E" a.conf
    os "$E" b.conf
    entry "$E/loader/loader.conf" "default @saved"
    setvar LoaderEntryLastBooted a.conf
}
case_grub() { # GRUB's saved default, which systemd-boot is told of
    local f
    kernel "$E"
    entry "$E/loader/loader.conf" "timeout 0"
    for f in a b c; do os "$E" "$f.conf" "sort-key $f"; done
    # shellcheck disable=SC2016 # GRUB's variable
    entry "$E/grub2/grub.cfg" "load_env" 'set default="${saved_entry}"' "blscfg"
    entry "$E/grub2/grubenv" "# GRUB Environment Block" "saved_entry=b" "################"
    THEIRS="echo default b.conf >> loader/loader.conf"
}
# shellcheck disable=SC2016 # GRUB's variables
case_grub_vars() { # those of its environment block in an entry
    kernel "$E"
    os "$E" a.conf 'options $tuned_params ro$none' 'initrd $tuned_initrd'
    entry "$E/grub2/grubenv" "# GRUB Environment Block" "tuned_params=skew_tick=1" "tuned_initrd=/initrd-2" "################"
    THEIRS="sed -i 's/\$tuned_params ro\$none/skew_tick=1 ro/; s/\$tuned_initrd/\/initrd-2/' loader/entries/a.conf"
}
case_saved_first() { # @saved with none yet: it is written
    case_saved
    VARS=()
}
case_seed() { # the random seed is another one after
    case_default
    printf 'psboot-test-seed%016d' 0 > "$E/loader/random-seed"
}
case_tpm() { # loader.conf, a UKI and the arguments its entry gives
    case_uki_entry
    TPM=1
}
case_tpm_linux() { # a kernel and its initrd
    case_default
    TPM=1
}
case_shell() { # the EFI shell beside the entries
    case_default
    cp "$STUB" "$E/shellx64.efi"
}
case_shell_once() { # started, here a UKI's stub, and gone for the next boot
    case_default
    cp "$W/uki-1.efi" "$E/shellx64.efi"
    setvar LoaderEntryOneShot auto-efi-shell
}
case_program() { # an EFI program that is no UKI, here a kernel, with its options and not those for every entry
    kernel "$E"
    entry "$E/psboot/config" "mitigations=off"
    entry "$E/loader/entries/a.conf" "efi /vmlinuz" 'options console=ttyS0 entry=a.conf  initrd=\initrd-1'
}
case_devicetree() { # not for an x86-64 kernel
    kernel "$E"
    os "$E" a.conf "devicetree /x.dtb"
    THEIRS="sed -i /devicetree/d loader/entries/a.conf"
}
case_secure() { # Secure Boot: a kernel signed with a key of the firmware's, and the lockdown of a signed psboot.efi
    case_order
    signed "$LINUX" "$E/vmlinuz"
    SECURE=1 PSBOOT_EFI="$W/psboot-locked.efi" ADDED=lockdown=integrity
}
case_secure_uki() { # the UKI's own command line has the lockdown
    mkdir -p "$E/EFI/Linux"
    signed "$W/uki-locked.efi" "$E/EFI/Linux/test.efi"
    SECURE=1 PSBOOT_EFI="$W/psboot-locked.efi"
}
case_secure_own_line() { # the UKI's own command line without the lockdown: all it gets, as from psboot's Linux
    mkdir -p "$E/EFI/Linux"
    signed "$W/uki-1.efi" "$E/EFI/Linux/test.efi"
    SECURE=1 PSBOOT_EFI="$W/psboot-locked.efi"
}
case_mkdir() { # psboot.mkdir='s archive after the initrds
    kernel "$E"
    entry "$E/loader/entries/a.conf" "linux /vmlinuz" "initrd /initrd-1" "initrd /initrd-2" \
        "options console=ttyS0 entry=a psboot.mkdir=/nix,/snap"
    MADE="nix snap"
}
case_restart() { # an entry with tries left that comes back: the machine restarts
    returns "$E" a+3.conf
    [ -n "$RESTARTS" ] || WANT="restart"
}

# Left to psboot's Linux.
returns() { # <partition> <file>: an entry whose program ends at once: psboot's stub without a kernel
    cp "$STUB" "$1/none.efi"
    entry "$1/loader/entries/$2" "linux /none.efi"
}
case_returns() { # without a counter
    returns "$E" a.conf
    WANT="psboot a.conf did not start (0x8000000000000001) with its menu"
}
case_returns_initrds() { # with initrds, which the stub had read
    kernel "$E"
    returns "$E" a.conf
    # MajorImageVersion: a program that takes initrds
    pe=$(od -An -tu4 -j60 -N4 "$E/none.efi" | tr -d ' ')
    printf '\001\000' | dd of="$E/none.efi" bs=1 seek=$((pe + 24 + 44)) conv=notrunc status=none
    printf '%s\n' "initrd /initrd-1" "initrd /initrd-2" >> "$E/loader/entries/a.conf"
    WANT="psboot a.conf did not start (0x8000000000000001) with its menu"
}
case_own_menu() { # psboot.menu= on psboot's own command line
    case_order
    PSBOOT_EFI="$W/psboot-menu.efi"
}
ASKED="the menu was asked for, for this boot only" GIVEN="the menu is that of psboot's Linux this time" LEFT="opened from psboot-stub's menu"
PART="${ID}1"
case_shift() { # Shift held alone, as GRUB's hidden menu has it: the menu without a countdown; what macOS leaves is no plugin
    case_default
    mkdir -p "$E/psboot/plugins"
    echo > "$E/psboot/plugins/._a.psb"
    HOLD=shift STEPS="menu through:ret"
}
case_shift_unread() { # psboot's Linux has its menu then too
    case_unread "$1"
    mke2fs -q -t ext4 -O ^has_journal,^resize_inode,meta_bg "$W/$1/before" 4M
    echo "options root=/dev/x" >> "$X/loader/entries/a.conf"
    HOLD=shift WANT="psboot $ASKED: ${WANT#psboot } with its menu"
}
case_shift_plugin() { # one that may have an item in the menu
    case_shift
    mkdir -p "$E/psboot/plugins"
    cp "$W/plugin.psb" "$E/psboot/plugins/"
    WANT="psboot $ASKED: a menu with plugins, or with Bluetooth or Wi-Fi set up with its menu"
}
case_key() { # an entry's own key held boots it
    kernel "$E"
    for e in a b c; do os "$E" "$e.conf" "sort-key $e"; done
    boots b.conf
    HOLD=2
}
broken() { # <what of the firmware is>
    mkdir -p "$E/EFI/systemd/drivers"
    cp "$BROKEN" "$E/EFI/systemd/drivers/brokenx64.efi"
    setvar PsbootTestBroken "$1"
}
case_broken_screen() { # one without a mode, though it names a size
    menu ret
    broken gop
    STEPS="" WANT="psboot the menu always shows: the firmware has no screen"
}
case_broken_reads() { # files that read in small pieces only
    case_default
    broken reads
    boots b+3.conf
}
capsule() { # <name> <its GUID, or that of a picture> <flags of fwupd's> <last four bytes>: one that fwupd left on the ESP
    local g="${2//-/}"
    mkdir -p "$E/EFI/fw"
    # Its header with 4 bytes more, then what may be a picture's header.
    echo "$(guid "$g")$(le 32 4)$(le 0 4)$(le 52 4)00000000$(printf '%032x' 0)$4" | tr a-f A-F | basenc -d --base16 > "$E/EFI/fw/$1.cap"
    json+=("{\"name\":\"fwupd-$1\",\"guid\":\"$FWUPD\",\"attr\":7,\"data\":\"$(le 7 4)$(guid "$g")$(le "$3" 4)$(printf '%048d' 0)$(le 1 4)$(path "\\EFI\\fw\\$1.cap")\"}")
}
case_capsules() { # given to the firmware once, but one whose file is gone; here a firmware that says what it gets
    kernel "$E"
    os "$E" a.conf
    capsule a 11223344-0000-4000-8000-000000000000 0x50000 A1A2A3A4
    capsule b 3b8c8162-188c-46a4-aec9-be43f1d65697 0x50000 B1B2B3B4
    capsule c 55667788-0000-4000-8000-000000000000 0 C1C2C3C4
    rm "$E/EFI/fw/c.cap"
    broken capsules
    option 0001 broken "\\EFI\\systemd\\drivers\\brokenx64.efi"
    OPTIONS[0]="Driver${OPTIONS[0]#Boot}"
    OPTIONS+=("DriverOrder=0100") ORDER=""
    RESTART=1
    boots a.conf
    FOUND+=("fwupd=1" "capsules=11223344 00050000 00000034 a1a2a3a4 3b8c8162 00000000 00000034 b1b2b3b4")
}
case_capsules_refused() { # by the firmware: the boot goes on
    kernel "$E"
    os "$E" a.conf
    capsule a 11223344-0000-4000-8000-000000000000 0x50000 A1A2A3A4
    boots a.conf
}
case_factory_reset() { # the variables of the boot loader's and systemd's go, but the OS's own request, once that is confirmed
    local v
    case_order
    for v in FactoryResetRequest Other; do json+=("{\"name\":\"$v\",\"guid\":\"$SYSTEMD\",\"attr\":7,\"data\":\"$(ucs2 yes)\"}"); done
    VARS=(LoaderFactoryResetVariables=yes LoaderEntryDefault=old.conf)
    STEPS="Factory reset:right,ret" RESTART=1
    boots new.conf
    FOUND+=("systemd=FactoryResetRequest-$SYSTEMD")
}
case_factory_reset_not() {
    case_factory_reset
    STEPS="Factory reset:esc" RESTART=""
    boots old.conf
    FOUND+=("systemd=FactoryResetRequest-$SYSTEMD Other-$SYSTEMD")
}
pad() { # <what the stand-in does>
    case_default
    mkdir -p "$E/EFI/systemd/drivers"
    cp "$PAD" "$E/EFI/systemd/drivers/pad_x64.efi"
    setvar PsbootTestPad "$1"
}
case_pad() { # a USB pad's button held
    pad held
    WANT="psboot $ASKED: a menu for a game pad with its menu"
}
case_pad_late() { # seen once the kernel is loaded, which a TPM has measured then: its driver comes after the first look
    pad held
    TPM=1 WANT="psboot $ASKED with its menu"
}
case_pad_quiet() { # one that says so only when asked
    pad quiet
    WANT="psboot $ASKED: a menu for a game pad with its menu"
}
case_pad_xinput() { # an Xbox 360 pad's
    pad xinput
    WANT="psboot $ASKED: a menu for a game pad with its menu"
}
case_pad_idle() { pad idle; } # none held
case_pad_taken() { pad taken; } # one that a driver of the firmware's has is left to it
case_locked() { # a signed psboot.efi without Secure Boot
    case_order
    PSBOOT_EFI="$W/psboot-locked.efi" WANT="psboot a lockdown without Secure Boot"
}
case_unsigned() {
    case_order
    SECURE=1
    WANT="psboot the firmware does not take the kernel"
}
case_next_boot() {
    kernel "$E"
    entry "$E/loader/entries/a.conf" "efi-next-boot /vmlinuz"
    WANT="psboot the entry asks for a restart"
}
case_windows() { # an entry file for it
    kernel "$E"
    mkdir -p "$E/EFI/Microsoft/Boot"
    mv "$E/vmlinuz" "$E/EFI/Microsoft/Boot/bootmgfw.efi"
    entry "$E/loader/entries/a.conf" "efi /EFI/Microsoft/Boot/bootmgfw.efi"
    WANT="psboot the entry starts Windows"
}
case_windows_copy() { # by another name, as its setup makes it EFI/BOOT/BOOTX64.EFI
    case_windows
    cp "$E/EFI/Microsoft/Boot/bootmgfw.efi" "$E/tool.efi"
    entry "$E/loader/entries/a.conf" "efi /tool.efi"
}
case_plugin() { # one that does not say a boot without a menu does without it
    case_plugins
    echo > "$E/psboot/plugins/x.psb"
    WANT="psboot a plugin it may need, or a kernel, in psboot's directory"
}
case_platform() { # a directory of a platform's in psboot's own
    case_default
    mkdir -p "$E/psboot/kernel"
    WANT="psboot a plugin it may need, or a kernel, in psboot's directory"
}
case_unread() { # a root before the entries, of which the firmware cannot tell whether it has some
    case_two_esps
    echo > "$W/$1/before"
    KIND=$DATA WANT="psboot a partition that may have entries, which the firmware does not read"
}
case_loader_conf() { # where the entries are, none on the ESP
    case_xbootldr
    mv "$E/loader/loader.conf" "$X/loader/"
    WANT="psboot a loader.conf beside the entries and none beside psboot"
}
case_elsewhere() {
    case_order
    entry "$E/loader/loader.conf" "default auto-windows"
    WANT="psboot the entry asked for is not on psboot's disk"
}
case_none() { WANT="psboot no entries on psboot's disk"; }
case_menu() { # its countdown
    case_order
    entry "$E/loader/loader.conf" "timeout 1"
}
case_menu_once() {
    case_order
    setvar LoaderConfigTimeoutOneShot 2
}
case_menu_tpm() { # the PCRs of an entry picked in it
    case_tpm
    echo "timeout 1" >> "$E/loader/loader.conf"
}
menu() { # <steps>: entries for a menu that waits
    kernel "$E"
    for e in a b; do os "$E" "$e.conf" "title $e" "sort-key $e"; done
    entry "$E/loader/loader.conf" "timeout menu-force"
    STEPS="menu through:$1"
}
case_menu_picked() {
    menu right,ret
    boots b.conf
}
LOGO=iVBORw0KGgoAAAANSUhEUgAAAEAAAABACAIAAAAlC+aJAAAATElEQVR42u3PMQkAAAwDsPo33UnoPQjEQNL0tQgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgILAdBp+HSRtACMAAAAABJRU5ErkJggg== # one colour
case_menu_logo() { # psbootctl's, of a root that the firmware does not read
    menu logo,ret
    entry "$E/loader/entries/a.conf" "title a" "sort-key a" "linux /vmlinuz" "initrd /initrd-1" \
        "options console=ttyS0 root=UUID=1-a rootflags=ro,subvol=@/root"
    mkdir -p "$E/psboot/cache/icons"
    base64 -d <<< "$LOGO" > "$E/psboot/cache/icons/uuid=1-a,@_root-c8cc1afa.png"
    WANT=boots FOUND=("a logo" "LoaderEntrySelected=a.conf")
}
case_menu_versions() { # the older version of a system
    menu down,down,ret
    os "$E" a-0.conf "title a" "sort-key a" "version 1"
    boots a-0.conf
}
case_menu_disks() { # an entry of another disk
    case_clone "$1"
    entry "$E/loader/loader.conf" "timeout menu-force"
    CLONED="${ID}4" STEPS="menu through:right,ret"
    boots a.conf
}
case_menu_bare() { # a system without entries
    menu right,right,ret
    FS=ext4
    mkdir "$X/boot"
    bare "$X/boot" /boot
    KIND="$DATA"
    unset "FOUND[3]"
}
case_menu_bare_booted() { # one that an entry boots, whose own is not shown
    case_menu_bare
    echo "options root=UUID=${ID}6" >> "$E/loader/entries/a.conf"
    WANT="psboot $LEFT with psboot.open=advanced"
}
case_menu_clone() { # two with the same GUIDs, which root= does not tell apart
    case_menu_disks "$1"
    CLONED="" STEPS=""
    WANT="psboot $GIVEN: two partitions with one GUID"
}
case_menu_returns() { # what ends at once: the menu again
    menu ret
    returns "$E" a.conf
    echo "sort-key a" >> "$E/loader/entries/a.conf"
    STEPS+=";ended with an error:ret,right,ret"
    boots b.conf
}
case_menu_pad() { # one plugged in, on a machine whose menu always shows
    pad idle
    entry "$E/loader/loader.conf" "timeout 1"
    WANT="psboot $GIVEN: a menu for a game pad"
}
case_menu_loader_conf() { # nothing starts from here without a menu either
    case_loader_conf "$1"
    entry "$E/psboot/config" "psboot.menu=1"
    WANT="psboot the menu always shows: a loader.conf beside the entries and none beside psboot"
}
case_menu_missing() { # an entry that does not start from here
    menu ret
    returns "$E" a.conf
    echo "sort-key a" >> "$E/loader/entries/a.conf"
    truncate -s 100 "$E/none.efi"
    WANT="psboot the kernel is no EFI program with psboot.open=boot:$PART/a.conf"
}
case_menu_advanced() {
    menu left,ret
    WANT="psboot $LEFT with psboot.open=advanced"
}
case_menu_edit() {
    menu right,e
    WANT="psboot $LEFT with psboot.open=edit:$PART/b.conf"
}
case_menu_commands() {
    menu c
    WANT="psboot $LEFT with psboot.open=shell:$PART/a.conf"
}
case_menu_locked() { # a LUKS volume
    menu right,right,ret
    printf 'LUKS\272\276' > "$W/$1/before"
    WANT="psboot $LEFT with psboot.open=unlock"
}
loader() { # <partition> <file> <what the firmware calls it>: a boot loader, here a UKI, that starts after a restart
    mkdir -p "$1/${2%/*}"
    cp "$W/uki-1.efi" "$1/$2"
    RESTART=1 WANT=boots FOUND=("cmdline=console=ttyS0 uki=1" "started=$3")
}
case_menu_windows() { # without a boot option of its own
    menu right,right,ret
    loader "$E" EFI/Microsoft/Boot/bootmgfw.efi "EFI program (psboot)"
}
case_menu_loader() { # the firmware's option for one; none for those psboot stands for
    menu right,right,ret
    option 0000 psboot '\EFI\BOOT\BOOTX64.EFI'
    option 0001 systemd-boot '\EFI\systemd\systemd-bootx64.efi'
    option 0002 "psboot too" '\EFI\psboot\psboot.efi'
    option 0003 "An entry's" '\VMLINUZ'
    option 0004 Gone '\EFI\gone.efi'
    option 0005 "Some OS" '\EFI\some\Loader.efi'
    mkdir -p "$E/EFI/systemd" "$E/EFI/psboot"
    cp "$SD/systemd-bootx64.efi" "$E/EFI/systemd/"
    cp "$STUB" "$E/EFI/psboot/psboot.efi"
    loader "$E" EFI/some/loader.efi "Some OS"
}
case_menu_loader_limine() { # not on the ESP, whose limine.conf psboot reads
    menu right,right,ret
    mkdir -p "$E/EFI/limine"
    cp "$LIMINE" "$E/EFI/limine/limine_x64.efi"
    option 0000 psboot '\EFI\BOOT\BOOTX64.EFI'
    option 0001 Limine '\EFI\limine\limine_x64.efi'
    rm -r "$E/loader/entries"
    entry "$E/limine.conf" "/One" "protocol: linux" "path: boot():/vmlinuz" "/Two" "protocol: linux" "path: boot():/vmlinuz"
    loader "$E" EFI/some/loader.efi "Some OS"
    option 0002 "Some OS" '\EFI\some\Loader.efi'
}
case_menu_loader_usb() { # the one a USB drive starts
    menu right,right,ret
    USB="$W/$1/usb"
    loader "$USB" EFI/BOOT/BOOTX64.EFI "EFI program (psboot)"
}
case_menu_loader_default() { # the countdown's
    menu ""
    STEPS=""
    entry "$E/loader/loader.conf" "timeout 1" "default auto-windows"
    loader "$E" EFI/Microsoft/Boot/bootmgfw.efi "EFI program (psboot)"
}
case_menu_no_loader() { # auto-entries hides them
    menu right,right,ret
    loader "$E" EFI/Microsoft/Boot/bootmgfw.efi ""
    echo "auto-entries no" >> "$E/loader/loader.conf"
    WANT="psboot $LEFT with psboot.open=advanced"
}
case_loader() { # without a menu
    case_order
    entry "$E/loader/loader.conf" "default auto-windows"
    loader "$E" EFI/Microsoft/Boot/bootmgfw.efi "EFI program (psboot)"
}
case_loader_once() {
    case_order
    loader "$E" EFI/Microsoft/Boot/bootmgfw.efi "EFI program (psboot)"
    setvar LoaderEntryOneShot auto-windows
    FOUND+=("LoaderEntryOneShot=")
}
case_menu_plugged() { # a drive that only psboot's Linux boots from, while the menu asked for once is up
    menu plug
    rm "$E/loader/loader.conf"
    setvar LoaderConfigTimeoutOneShot menu-force
    USB="$W/$1/usb" TABLE=""
    mkdir "$USB"
    kernel "$USB"
    os "$USB" u.conf
    WANT="psboot $ASKED: entries on a disk without a GPT with psboot.open=menu:$PART/a.conf"
}
case_menu_plugged_entry() { # one whose entry comes before the item picked
    menu left,plug,ret
    USB="$W/$1/usb"
    mkdir "$USB"
    kernel "$USB"
    os "$USB" u.conf
    WANT="psboot $LEFT with psboot.open=advanced"
}
case_menu_plugged_page() { # one that comes once a page was read: the item picked stays
    menu "right,p,esc,plug,ret"
    USB="$W/$1/usb"
    mkdir "$USB"
    kernel "$USB"
    os "$USB" u.conf
    boots b.conf
}
case_menu_usb() { # none on psboot's disk: a USB drive's before those of another, which the firmware finds first
    CLONE="$W/$1/clone"
    kernel "$X"
    mkdir "$CLONE"
    kernel "$CLONE"
    os "$CLONE" a.conf
    entry "$E/loader/loader.conf" "timeout 1"
    CLONED="${ID}4" USB="$W/$1/usb"
    mkdir "$USB"
    kernel "$USB"
    os "$USB" u.conf
    boots u.conf
}
case_menu_macos() {
    menu ret
    CLONE="$W/$1/clone" CLONED="${ID}4"
    entry "$CLONE/System/Library/CoreServices/boot.efi" x
    os "$X" c.conf
    WANT="psboot $GIVEN: macOS, which psboot's Linux starts"
}
case_menu_name() { # one that the kernel's command line does not take as it is
    menu ret
    entry "$E/loader/entries/é.conf" "title 0" "sort-key 0" "linux /none.efi"
    truncate -s 100 "$E/none.efi"
    WANT="psboot the kernel is no EFI program with psboot.open=menu"
}
split() { # [<psboot's Linux>]: a psboot.efi without it, and where it looks for it
    PSBOOT_EFI="$SPLIT"
    [ $# = 0 ] || { mkdir -p "$E/psboot" && cp "$1" "$E/psboot/linux-x86_64.efi"; }
}
case_split() { # an entry without a menu, with the PCRs of systemd-boot
    case_tpm
    split "$W/linux.efi"
}
case_split_menu() {
    menu left,ret
    split "$W/linux.efi"
    WANT="psboot $LEFT with psboot.open=advanced"
}
case_split_under() { # started by another boot loader, as a UKI: the sections of both files are measured
    local sums=() x
    for x in .osrel:osrel .cmdline:cmdline .linux: .osrel:osrel .initrd:psboot.img; do
        sums+=("$(printf '%s\0' "${x%:*}" | sum)" "$(sum < "$([ "$x" = .linux: ] && echo "$LINUX" || echo "$W/${x#*:}")")")
    done
    split "$W/linux.efi"
    cp "$SPLIT" "$E/psboot/psboot.efi"
    entry "$E/loader/entries/psboot.conf" "efi /psboot/psboot.efi"
    PSBOOT_EFI="$SD/systemd-bootx64.efi"
    TPM=1 WANT=boots FOUND=("of psboot PCR 11=$(pcr "${sums[@]}" | tr a-f A-F)")
}
case_split_secure() { # signed as psboot.efi is
    menu left,ret
    signed "$W/linux.efi" "$W/$1/linux.efi"
    split "$W/$1/linux.efi"
    SECURE=1 WANT="psboot $LEFT with psboot.open=advanced"
}
case_split_unsigned() { # psboot-stub's own menu, for what psboot's Linux was to do
    case_split_other
    split "$W/linux.efi"
    signed "$LINUX" "$E/vmlinuz"
    SECURE=1 FOUND=("LoaderEntrySelected=b.conf")
}
case_split_other() { # another's file by the name
    menu right,ret
    entry "$E/loader/loader.conf" "timeout menu-force" "beep yes"
    split "$W/uki-1.efi"
    boots b.conf
}
# Without its Linux psboot.efi is a boot loader still, as systemd-boot is one.
case_split_alone() {
    case_order
    split
}
case_split_alone_unread() { # what psboot's Linux would look into, and systemd-boot does not
    case_unread "$1"
    split
    boots a.conf "$KIND"
}
case_split_alone_menu() {
    menu right,ret
    split
    boots b.conf
}
case_split_alone_edit() { # its arguments, and an initrd more by Tab
    menu right,e,spc,z,pgdn,spc,slash,i,n,tab,2,f10
    split
    boots b.conf
    FOUND[0]+=" z"
    FOUND+=("initrds=initrd-1 initrd-2")
}
case_split_alone_text() { # on a serial line, without a screen
    menu right,e,spc,z,f10
    entry "$E/loader/loader.conf" "timeout menu-force" "beep yes"
    split
    SCREEN=none
    boots b.conf
    FOUND[0]+=" z"
}
case_sysfail() { # and with it
    case_split_alone_sysfail
    PSBOOT_EFI="$W/psboot.efi"
}
enrolls() { # <name> [<line of loader.conf>...]: keys of this name, in setup mode
    local v
    mkdir -p "$E/loader/keys/$1"
    for v in PK KEK db; do sign-efi-sig-list -k "$W/db.key" -c "$W/db.crt" "$v" "$W/db.esl" "$E/loader/keys/$1/$v.auth" > /dev/null; done
    signed "$LINUX" "$E/vmlinuz"
    split
    SECURE=setup RESTART=1
}
case_split_alone_enroll() { # before anything boots, in a virtual machine
    case_order
    enrolls auto
}
case_enroll() { # and with it
    case_split_alone_enroll
    PSBOOT_EFI="$W/psboot.efi"
}
case_split_alone_enroll_menu() { # from the menu
    menu right,ret,right,ret
    enrolls mine
    entry "$E/loader/loader.conf" "default b.conf"
    VARS=(LoaderConfigTimeoutOneShot=menu-force)
    boots b.conf
    FOUND+=("SecureBoot=1")
}
case_split_alone_next() { # after a restart, with its options
    kernel "$E"
    cp "$W/uki-1.efi" "$E/next.efi"
    entry "$E/loader/entries/a.conf" "efi-next-boot /next.efi" "options console=ttyS0 uki=next"
    split
    RESTART=1 WANT=boots FOUND=("cmdline=console=ttyS0 uki=next" "started=EFI program (psboot)")
}
case_split_alone_luks() { # all but the ESP in LUKS: asked for before the menu, and the OS does not ask again
    mkdir "$X/boot"
    own luks "$X/boot"
    KIND=$ROOT
    boots b.conf
    FOUND+=("initrds=initrd-1" "keys=luks-${ID}7.key=$PASS")
    split
    STEPS="Passphrase for:p,s,b,o,o,t,ret"
}
case_split_alone_luks_menu() { # from the menu, after a wrong one
    menu "right,right,ret;Passphrase for:n,o,ret;wrong passphrase:p,s,b,o,o,t,ret;is open:ret"
    kernel "$X"
    FS=luks LUKS=2
    entry "$X/loader/entries/b.conf" "linux /vmlinuz" "initrd /initrd-1" "options console=ttyS0 entry=in rd.luks.name=${ID}7=root"
    boots b.conf
    FOUND=("cmdline=console=ttyS0 entry=in rd.luks.name=${ID}7=root" "keys=root.key=$PASS")
    split
}
case_split_alone_luks_returns() { # an entry elsewhere starts without the volume, which opens again
    menu "right,ret;Passphrase for:p,s,b,o,o,t,ret;is open:ret;did not start:ret,right,ret,p,s,b,o,o,t,ret,right,right,ret"
    mkdir "$X/loader"
    mv "$E/loader/entries" "$X/loader/"
    returns "$E" c.conf
    entry "$E/loader/loader.conf" "timeout menu-force" "default c.conf"
    kernel "$X"
    FS=luks
    boots b.conf
    FOUND+=("keys=luks-${ID}7.key=$PASS")
    split
}
case_split_alone_macos() {
    case_order
    mkdir -p "$E/System/Library/CoreServices"
    cp "$W/uki-1.efi" "$E/System/Library/CoreServices/boot.efi"
    split
}
case_split_alone_macos_once() {
    case_split_alone_macos
    VARS=(LoaderEntryOneShot=auto-osx)
}
case_split_alone_sysfail() { # an update of the firmware that failed: this entry, before the one asked for once
    case_order
    split
    VARS=(LoaderSysFailReason=firmware-update-failure LoaderEntrySysFail=old.conf LoaderEntryOneShot=zz.conf)
    boots old.conf
}
case_split_alone_smbios() { # settings that the machine gives, an entry among them
    menu right,right,ret
    rm "$E/loader/loader.conf"
    split
    MORE=(-smbios "type=11,value=io.systemd.boot.timeout=menu-force,value=io.systemd.boot.kernel-cmdline-extra=more"
        -smbios "type=11,value=io.systemd.boot.entries-extra:vm.conf=linux /vmlinuz
initrd /initrd-1
options console=ttyS0 entry=vm.conf,value=io.systemd.boot.entries-extra:gone.conf=linux /gone")
    boots vm.conf
    FOUND[0]+=" more"
    FOUND+=("LoaderEntries=a.conf b.conf vm.conf auto-reboot-to-firmware-setup")
}
case_split_alone_extra() { # a UKI's credential, extension and addon, in the files' order but the addons'
    mkdir -p "$E/x"
    printf 'ID=test\n' > "$W/$1/osrel"
    printf 'console=ttyS0 uki=own' > "$W/$1/cmdline"
    b uki "$STUB" "$E/uki.efi" ".osrel:@$W/$1/osrel" ".cmdline:@$W/$1/cmdline" ".linux:@$LINUX" ".initrd:@$W/initrd-1" > /dev/null
    echo secret > "$E/x/A.cred"
    echo none > "$E/x/b.sysext.raw"
    ukify build --cmdline "addon=b" --output "$E/x/b.addon.efi" > /dev/null
    ukify build --cmdline "addon=a" --output "$E/x/a.addon.efi" > /dev/null
    entry "$E/loader/entries/a.conf" "uki /uki.efi" "extra /x/b.addon.efi" "extra /x/a.cred" "extra /x/gone.cred" \
        "extra /x/b.sysext.raw" "extra /x/a.addon.efi" "extra /x"
    split
    TPM=1 WANT=boots FOUND=("cmdline=console=ttyS0 uki=own addon=a addon=b" "extra=credentials/A.cred sysext/b.sysext.raw" "initrds=initrd-1")
}
confirms() { # a UKI whose second profile, the default here, asks first
    menu ret,right,ret
    local d="$W/$1"
    printf 'ID=test\nNAME=Test\n' > "$d/osrel"
    printf 'ID=main\n' > "$d/main"
    printf 'ID=reset\nCONFIRM="Erase it all?"\n' > "$d/reset"
    printf 'console=ttyS0 uki=main' > "$d/cmdline"
    printf 'console=ttyS0 uki=reset' > "$d/cmdline-reset"
    mkdir -p "$E/EFI/Linux"
    b uki "$STUB" "$E/EFI/Linux/os.efi" ".osrel:@$d/osrel" ".linux:@$LINUX" ".initrd:@$W/initrd-1" \
        ".profile:@$d/main" ".cmdline:@$d/cmdline" ".profile:@$d/reset" ".cmdline:@$d/cmdline-reset" > /dev/null
    entry "$E/loader/loader.conf" "default os.efi@reset"
    WANT=boots FOUND=("cmdline=console=ttyS0 uki=reset" "LoaderEntrySelected=os.efi@reset")
}
case_confirm() {
    confirms "$1"
    STEPS="" WANT="psboot the entry asks before it boots"
}
case_split_alone_confirm() {
    confirms "$1"
    split
}
case_split_alone_url() { # a UKI of the network's
    # busybox's httpd answers HEAD with the file too, which OVMF then has twice.
    cat > "$W/$1/http" <<'HTTP'
read -r method _
while read -r l && [ "$l" != $'\r' ]; do :; done
printf 'HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: %s\r\n\r\n' "$(stat -c %s "$1")"
[ "$method" = HEAD ] || cat "$1"
HTTP
    signed "$W/uki-locked.efi" "$W/$1/net.efi"
    entry "$E/loader/entries/a.conf" "title Net" "uki-url http://10.0.2.100/a.efi"
    split
    MORE=(-nic "user,model=virtio-net-pci,guestfwd=tcp:10.0.2.100:80-cmd:bash $W/$1/http $W/$1/net.efi")
    SECURE=1 WANT=boots FOUND=("cmdline=console=ttyS0 uki=3 lockdown=integrity" "LoaderEntrySelected=a.conf" "initrds=initrd-1")
}
case_split_alone_returns() { # what ends at once: its menu
    menu left,ret
    returns "$E" c.conf
    entry "$E/loader/loader.conf" "default c.conf"
    split
    boots b.conf
}
case_split_alone_loader() { # Windows, without a boot option of its own
    case_menu_windows
    split
}
case_split_alone_loader_usb() { # by its id, on another disk
    case_order
    entry "$E/loader/loader.conf" "default auto-windows"
    USB="$W/$1/usb"
    loader "$USB" EFI/Microsoft/Boot/bootmgfw.efi "EFI program (psboot)"
    split
}
case_menu_text() {
    menu right,ret
    entry "$E/psboot/config" "psboot.ui=text"
    entry "$E/loader/loader.conf" "timeout menu-force" "beep yes"
    TEXT=1
    boots b.conf
}
case_menu_mode() { # the next mode of the console after its last, the one it starts in, which stays
    menu r,right,ret
    boots b.conf
    FOUND+=("LoaderConfigConsoleMode=0")
}
case_menu_mode_first() { # its default one again
    menu shift-r,ret
    setvar LoaderConfigConsoleMode 1
    boots a.conf
    FOUND+=("LoaderConfigConsoleMode=")
}
case_menu_upright() { # a handheld's panel: the firmware does not say how it is turned
    menu ret
    SCREEN=xres=800,yres=1280
    WANT="psboot the menu always shows: a screen higher than wide, which Linux knows how to turn"
}
case_menu_turned() {
    menu right,ret
    SCREEN=xres=800,yres=1280
    entry "$E/psboot/config" "psboot.rotate=90"
    boots b.conf
}
case_count_always() { # psboot.counted= in the arguments
    case_tries
    entry "$E/psboot/config" "psboot.count=always"
    WANT="psboot psboot.count=always, which names the entry counted in its arguments"
}
case_config_unread() { # one that is no UTF-8 may turn it off
    case_order
    entry "$E/psboot/config" $'# \351' "psboot.direct=0"
    WANT="psboot psboot's config does not read"
}
case_config() { # psboot's config turns it off
    case_order
    entry "$E/psboot/config" "psboot.direct=0"
    WANT="psboot "
}

part() { # <image> <offset in MiB> <MiB> <directory>
    mformat -i "$1@@$2M" -T $(($3 * 2048)) ::
    [ -z "$(ls -A "$4")" ] || (cd "$4" && find . -mindepth 1 -maxdepth 1 -print0 | xargs -0 -I{} mcopy -s -i "$1@@$2M" {} ::)
}

# Whether QEMU <pid> comes to the boot loader, as <serial> says: OVMF now and then hangs before it.
started() {
    local _
    for _ in $(seq 90); do
        ! grep -qa "BdsDxe: loading" "$2" 2> /dev/null || return 0
        kill -0 "$1" 2> /dev/null || return 0
        sleep 0.5
    done
    return 1
}

machine() { # <directory> <loader, an EFI program>: boots the disk of the case's directories, says what was found
    local d="$1" n=0 limit="${LIMIT:-120}" firmware="$OVMF" machine=(-machine q35) keys=() tpm=() qmp=() vga=() once=(-no-reboot) disk
    read -ra disk <<< "-device $DISK,drive=d"
    [ -z "$HOLD$STEPS" ] || qmp=(-qmp stdio)
    [ -z "$RESTART" ] || once=()
    # Each key waits for psboot's screen.
    [ -z "$STEPS" ] || [ "${d##*/}" != stub ] || limit="${LIMIT:-300}"
    mkdir -p "$d/esp"
    cp -R "$d/../esp" "$d/"
    # What systemd-boot is told otherwise.
    [ -z "$THEIRS" ] || [ "${d##*/}" = stub ] || (cd "$d/esp" && eval "$THEIRS")
    mkdir -p "$d/esp/EFI/BOOT"
    cp "$2" "$d/esp/EFI/BOOT/BOOTX64.EFI"
    truncate -s 332M "$d/disk"
    # Its GUIDs always the same: the firmware measures them.
    {
        printf '%s\n' "label: gpt" "label-id: ${ID}0" "start=1MiB, size=200M, type=$ESP, uuid=${ID}1"
        [ ! -e "$d/../before" ] || echo "start=302MiB, size=4M, type=$ROOT, uuid=${ID}3"
        [ -z "$(ls -A "$d/../xbootldr")" ] || echo "start=201MiB, size=$([[ "${FS:-ext4}" = ext4 ]] && echo 100M || echo 128M), type=$KIND, uuid=${ID}2"
    } | sfdisk -q "$d/disk"
    part "$d/disk" 1 200 "$d/esp"
    [ ! -e "$d/../before" ] || dd if="$d/../before" of="$d/disk" bs=1M seek=302 conv=notrunc status=none
    if [ "$FS" = ext4 ]; then
        mke2fs -q -t ext4 -U "${ID}6" -E offset=$((201 << 20)) -d "$d/../xbootldr" "$d/disk" 100M
        [ -z "$JOURNAL" ] || debugfs -w -R "feature needs_recovery" "$d/disk?offset=$((201 << 20))" > /dev/null 2>&1
    elif [ -n "$FS" ]; then
        "$FS" "$d/../xbootldr" "$d/fs"
        dd if="$d/fs" of="$d/disk" bs=1M seek=201 conv=notrunc,sparse status=none && rm "$d/fs"
    elif [ -n "$(ls -A "$d/../xbootldr")" ]; then
        part "$d/disk" 201 100 "$d/../xbootldr"
    fi
    if [ -n "$CLONE" ]; then
        cp "$d/disk" "$d/clone"
        part "$d/clone" 1 200 "$(mktemp -d -p "$W")"
        part "$d/clone" 201 100 "$CLONE"
        [ -z "$CLONED" ] || sfdisk -q --part-uuid "$d/clone" 2 "$CLONED"
        disk=(-drive "if=none,id=clone,format=raw,file=$d/clone" -device "virtio-blk-pci,drive=clone" "${disk[@]}")
    fi
    if [ -n "$USB" ]; then
        truncate -s 102M "$d/usb"
        [ -z "$TABLE" ] || printf '%s\n' "label: gpt" "start=1MiB, size=100M, type=$XBOOTLDR, uuid=${ID}5" | sfdisk -q "$d/usb"
        part "$d/usb" "${TABLE:-0}" 100 "$USB"
        disk+=(-device qemu-xhci -drive "if=none,id=usb,format=raw,file=$d/usb")
        [[ "$STEPS" = *plug* ]] || disk+=(-device "usb-storage,drive=usb")
    fi
    [ -z "$READONLY" ] || mattrib -i "$d/disk@@1M" +r "::$READONLY"
    if [ -n "$SECURE" ]; then
        firmware="${OVMF%.fd}.secboot.fd"
        # shellcheck disable=SC2054 # QEMU's commas
        machine=(-machine q35,smm=on -global driver=cfi.pflash01,property=secure,value=on)
        [ "$SECURE" = setup ] ||
            keys=(--set-pk "${ID}0" "$W/db.crt" --add-kek "${ID}0" "$W/db.crt" --add-db "${ID}0" "$W/db.crt" --sb)
        sbsign --key "$W/db.key" --cert "$W/db.crt" --output "$d/signed" "$2" 2> /dev/null
        mcopy -o -i "$d/disk@@1M" "$d/signed" ::/EFI/BOOT/BOOTX64.EFI
    fi
    virt-fw-vars -i "$(dirname "$OVMF")/OVMF_VARS_4M.fd" -o "$d/vars.new" --set-json "$d/../vars.json" "${keys[@]}" > /dev/null 2>&1
    [ "$SCREEN" = none ] || vga=(-device "VGA${SCREEN:+,$SCREEN}")
    for _ in 1 2 3 4 5 6; do
        cp "$d/vars.new" "$d/vars"
        tpm=()
        if [ -n "$TPM" ]; then
            rm -rf "$d/tpm" && mkdir "$d/tpm"
            swtpm socket --tpm2 --tpmstate "dir=$d/tpm" --ctrl "type=unixio,path=$d/tpm/sock" --terminate --daemon
            tpm=(-chardev "socket,id=tpm,path=$d/tpm/sock" -tpmdev "emulator,id=tpm,chardev=tpm" -device "tpm-tis,tpmdev=tpm")
        fi
        n=0
        rm -f "$d/serial"
        # $HOLD goes down again and again and never up, as a keyboard repeats it: the firmware's driver starts without it.
        timeout "$limit" qemu-system-x86_64 "${machine[@]}" "${tpm[@]}" -m 1024 -cpu max \
            -nodefaults "${vga[@]}" -display none "${once[@]}" -serial "file:$d/serial" -device virtio-rng-pci \
            -drive "if=pflash,format=raw,readonly=on,file=$firmware" -drive "if=pflash,format=raw,file=$d/vars" \
            -drive "if=none,id=d,format=raw,file=$d/disk" "${disk[@]}" \
            "${MORE[@]}" "${qmp[@]}" < <([ -z "$HOLD$STEPS" ] || typed "$d/serial") > /dev/null &
        started $! "$d/serial" || { kill $! || :; wait $! || :; continue; }
        wait $! || n=$?
        break
    done
    tr -d '\r' < "$d/serial" | sed -n 's/^FOUND //p' > "$d/found"
    [ -z "$RESTART" ] || tr -d '\r' < "$d/serial" | sed -n 's/^.*BdsDxe: starting Boot.... "\(.*\)" from.*/started=\1/p' | tail -n 1 >> "$d/found"
    ! drawn "$d/shot" || echo "a logo" >> "$d/found"
    grep -q '^END' <(tr -d '\r' < "$d/serial") || echo "no end (QEMU: $n)" >> "$d/found"
    # What systemd-boot adds for kernels before LoadFile2, and the entries it shows only when asked to.
    sed -i -E '/^cmdline=/{s/initrd=[^ ]* ?//g; s/= +/=/}; /^LoaderEntries=/{s/ auto-poweroff\>//; s/ auto-reboot( |$)/ /}; s/ +$//' "$d/found"
    [ -n "$SMBIOS" ] || sed -i '/^PCR 1=/d' "$d/found"
    [ -n "$UPDATES" ] || [ "$WANT" != direct ] || sed -i '/^fwupd=/d' "$d/found"
    # A kernel and its first initrd, whose measurement systemd-boot has nothing to compare with.
    if [ "${d##*/}" = stub ] && [ -n "$TPM" ] && [ -e "$d/../esp/vmlinuz" ]; then
        grep -qxi "PCR 11=$(pcr "$(printf '.linux\0' | sum)" "$(sum < "$LINUX")" "$(printf '.initrd\0' | sum)" "$(sum < "$W/initrd-1")")" \
            "$d/found" || echo "PCR 11 is not of the kernel and the initrd" >> "$d/found"
    fi
    # Of a kernel's entry systemd-boot measures initrd= with the arguments (12, and the kernel into 9), and no kernel or
    # initrd (11).
    ! grep -q '^cmdline=.*entry=' "$d/found" || [ ! -e "$d/../esp/vmlinuz" ] || sed -i -E '/^PCR (9|11|12)=/d' "$d/found"
    # Before 257 an entry's id had its boot counter.
    sed -i -E '/^LoaderEntr/s/\+[0-9]+(-[0-9]+)?(\.(conf|efi))/\2/g' "$d/found"
    # 259 keeps the case of a counted UKI's name in its id, where those before and after it do not.
    [ "${d##*/}" = stub ] || sed -i '/^LoaderEntr/s/=.*/\L&/' "$d/found"
    { mdir -/ -b -i "$d/disk@@1M" ::/loader ::/EFI/Linux 2> /dev/null || :; } | sort | sed 's/^/file /' >> "$d/found"
    [ ! -e "$d/../xbootldr/loader" ] || [ -n "$FS" ] ||
        mdir -/ -b -i "$d/disk@@201M" ::/loader | sort | sed 's/^/XBOOTLDR file /' >> "$d/found"
    if [ -e "$d/esp/loader/random-seed" ]; then
        mtype -i "$d/disk@@1M" ::/loader/random-seed | cmp -s - "$d/esp/loader/random-seed" && echo "seed kept" || echo "seed replaced"
    fi >> "$d/found"
    rm -f "$d/disk" "$d/clone" "$d/usb" "$d/vars" "$d/signed"
    rm -rf "$d/esp"
}

sum() { sha256sum | cut -d" " -f1; }
pcr() { # <SHA-256>...: the value of a PCR extended with these
    local v s
    v="$(printf '%064d' 0)"
    for s in "$@"; do v="$(printf '%s%s' "$v" "$s" | tr a-f A-F | basenc -d --base16 | sum)"; done
    echo "$v"
}

send() { # <key> <whether it goes down>
    echo "{\"execute\":\"input-send-event\",\"arguments\":{\"events\":[{\"type\":\"key\",\"data\":{\"down\":$2,\"key\":{\"type\":\"qcode\",\"data\":\"$1\"}}}]}}"
}
drawn() { LC_ALL=C grep -qsaP '(\xff\x00\xff){32}' "$1"; } # <screendump>: 32 pixels of $LOGO's colour on end
look() { echo "{\"execute\":\"screendump\",\"arguments\":{\"filename\":\"$SHOTS/$1\"}}"; } # <file>: the screen, in $SHOTS
# <looks>: waits, half a second a look, until a screen of psboot's, which is not black at its top as the firmware's is,
# or without a screen the serial line, is another than at the last call and stands still. Its pages read the keys from
# then on, however slow the machine.
still() {
    local n=0 d="$SHOTS"
    while [ $((n += 1)) -le "$1" ]; do
        if [ "$SCREEN" = none ]; then cp "$d/serial" "$d/look"; else look look; fi
        sleep 0.5
        { [ -n "$TEXT" ] || [ "$SCREEN" = none ] || [ "$(tail -c +6017 "$d/look" 2> /dev/null | head -c 3 | od -An -tx1 | tr -d " ")" != 000000 ]; } &&
            ! cmp -s "$d/look" "$d/still" && cmp -s "$d/look" "$d/last" && break
        cp "$d/look" "$d/last" 2> /dev/null || :
    done
    cp "$d/look" "$d/still" 2> /dev/null || :
}
typed() { # <serial>: QMP's commands that keep $HOLD down, to the menu with $STEPS: <what psboot says>:<key>,...;...
    # The key "logo" waits for $LOGO on the screen, "plug" plugs the drive of $USB in.
    local steps keys s k n=0 looks=180 SHOTS="${1%/*}"
    echo '{"execute":"qmp_capabilities"}'
    if [ -n "$HOLD" ]; then
        # As often as a keyboard repeats it: the firmware drops what came before psboot, which looks for 100 ms.
        until [ $((n += 1)) -gt 1300 ] || { [ -n "$STEPS" ] && grep -qas "menu through" "$1"; }; do send "$HOLD" true && sleep 0.09; done
        send "$HOLD" false
        n=0
    fi
    IFS=';' read -ra steps <<< "$STEPS"
    for s in "${steps[@]}"; do
        until [ $((n += 1)) -gt 400 ] || grep -qas "${s%:*}" "$1"; do sleep 0.3; done
        # Once it reads the keyboard: the menu, or after it what the screen shows once psboot said so.
        [ "$looks" = 180 ] || { look still && sleep 0.5; }
        still "$looks"
        looks=12
        IFS=, read -ra keys <<< "${s##*:}"
        for k in "${keys[@]}"; do
            if [ "$k" = logo ]; then
                until [ $((n += 1)) -gt 400 ] || drawn "$SHOTS/shot"; do look shot && sleep 1; done
                continue
            fi
            if [ "$k" = plug ]; then
                echo '{"execute":"device_add","arguments":{"driver":"usb-storage","drive":"usb"}}' && still 180
                continue
            fi
            [[ "$k" != shift-* ]] || send shift true
            send "${k#shift-}" true && send "${k#shift-}" false
            [[ "$k" != shift-* ]] || send shift false
            still 40
        done
    done
}

try() { # <case>
    local E="$W/$1/esp" X="$W/$1/xbootldr" VARS=() READONLY="" TPM="" SECURE="" HOLD="" STEPS="" WANT=direct PSBOOT_EFI="$W/psboot.efi" ADDED="" MADE="" THEIRS="" LUKS=1 JOURNAL="" CLONE="" CLONED="" USB="" TABLE=1 SCREEN="" TEXT="" RESTART=""
    local DISK=nvme,serial=1 KIND=$XBOOTLDR FS="" FOUND=() MORE=() OPTIONS=() ORDER="" json=() v
    mkdir -p "$E" "$X"
    "case_$1" "$1"
    for v in "${VARS[@]}"; do
        json+=("{\"name\":\"${v%%=*}\",\"guid\":\"$LOADER\",\"attr\":7,\"data\":\"$(ucs2 "${v#*=}")\"}")
    done
    for v in "${OPTIONS[@]}" ${ORDER:+"BootOrder=$ORDER"}; do
        json+=("{\"name\":\"${v%%=*}\",\"guid\":\"$GLOBAL\",\"attr\":7,\"data\":\"${v#*=}\"}")
    done
    (IFS=, && echo "{\"version\":2,\"variables\":[${json[*]}]}") > "$W/$1/vars.json"
    machine "$W/$1/stub" "$PSBOOT_EFI" &
    [ "$WANT" != direct ] || machine "$W/$1/sdboot" "$SD/systemd-bootx64.efi"
    wait
    for v in stub sdboot; do [ ! -e "$W/$1/$v" ] || for f in found serial; do cp "$W/$1/$v/$f" "$OUT/$1.$v.$f"; done; done
    rm -rf "${W:?}/$1"
    if [ "$WANT" = direct ]; then
        # What psboot gives beside the entry's arguments, last.
        [ -z "$ADDED" ] || sed -i -E "/^cmdline=/{s/ $ADDED\$//; t; s/\$/ (without $ADDED)/}" "$OUT/$1.stub.found"
        [ -z "$MADE" ] || ! grep -qxF "mkdir=$MADE" "$OUT/$1.stub.found" || sed -i "/^mkdir=/d; \$ a made" "$OUT/$1.stub.found"
        [ -z "$MADE" ] || echo made >> "$OUT/$1.sdboot.found"
        ! grep -qF "QEMU: 124" "$OUT/$1.stub.found" &&
            diff -u --label systemd-boot --label psboot-stub "$OUT/$1.sdboot.found" "$OUT/$1.stub.found" > "$OUT/$1.diff" &&
            grep -qE "^cmdline=|^no end" "$OUT/$1.stub.found" && echo "$1: as systemd-boot" && return
    elif [ "$WANT" = boots ]; then
        printf '%s\n' "${FOUND[@]}" | grep -vxFf "$OUT/$1.stub.found" > "$OUT/$1.diff" || { echo "$1: boots, ${FOUND[0]}" && return; }
    elif [ "$WANT" = restart ]; then
        grep -qF "no end (QEMU: 0)" "$OUT/$1.stub.found" && grep -q "a+2-1.conf" "$OUT/$1.stub.found" && echo "$1: restarted" && return
    else
        grep -qxF "psboot=${WANT#psboot }" "$OUT/$1.stub.found" && echo "$1: psboot's Linux, ${WANT#psboot }" && return
    fi
    echo "$1: FAILED, wanted $WANT"
    cat "$OUT/$1.diff" "$OUT/$1.stub.found" 2> /dev/null || :
    for v in "$OUT/$1".*.serial; do echo "$v:" && tr -cd '\11\12\40-\176' < "$v" | tail -n 5; done
    return 1
}

if [ ! -d "$DRIVERS" ]; then
    echo "no $DRIVERS: without the cases with ext4"
    [ -z "$WITH_DRIVERS" ] || exit 1
    # shellcheck disable=SC2046 # names, a word each
    unset -f $(declare -F | sed -n 's/^declare -f \(case_ext4\)/\1/p')
fi
if [ ! -e "$LIMINE" ]; then
    echo "no $LIMINE: without the cases with it"
    [ -z "$WITH_LIMINE" ] || exit 1
    unset -f case_with_limine case_menu_loader_limine
fi
if [ ! -e "$PAD" ]; then
    echo "no $PAD: without the cases with a pad or a broken firmware"
    [ -z "$WITH_PAD" ] || exit 1
    # shellcheck disable=SC2046 # names, a word each
    unset -f $(declare -F | sed -n 's/^declare -f \(case_\(menu_\)\?pad\|case_broken\)/\1/p')
fi
# shellcheck disable=SC2046 # names, a word each
[ $# -gt 0 ] || set -- $(declare -F | sed -n 's/^declare -f case_//p')
bad=0
for c in "$@"; do
    while [ "$(jobs -rp | wc -l)" -ge "$JOBS" ]; do wait -n || bad=1; done
    try "$c" &
done
while [ -n "$(jobs -p)" ]; do wait -n || bad=1; done
exit $bad
