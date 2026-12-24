#!/bin/bash
# psboot-install in the free space of a stand-in for a Mac's disk, as psboot's "Install from bootc" runs it: a loop
# disk (4096-byte sectors; the iBoot system container, macOS's APFS container, psboot's ESP with its files, free
# space, the system recovery last) on which target=free makes the root's partition in the free space, the recovery one
# slot up, and installs ext4 on ostree there. The table, the kernel's partitions, every other byte of the disk and the
# ESP's files are checked; the root gets its file system and label, a boot entry in its /boot with root=UUID=, the ESP
# on /boot/efi and the image's kernel, and follows the registry's image.
# Then `psboot-install remove` takes the partition out again: the table and the kernel's are as before. composefs,
# which keeps its boot files on psboot's ESP, is refused with nothing written while the settings name no ESP; with
# esp= it makes the one partition, its entry and kernel go on that ESP beside psboot's files, which stay byte for
# byte, a second one is refused there, and `remove --esp` leaves the ESP's files and the table as they were.
# Usage: sudo tests/install.sh <psboot-install> <runtime, by digest> <image with systemd-boot>
set -euo pipefail
BIN="$(realpath "$1")"
RUNTIME="$2"
IMAGE="$3"
LABEL=testroot
NAME="psboot:$LABEL"
SIZE_GIB=16
ISC=69646961-6700-11AA-AA11-00306543ECAC
APFS=7C3457EF-0000-11AA-AA11-00306543ECAC
RECOVERY=52637672-7900-11AA-AA11-00306543ECAC
# The root's type: the Discoverable Partitions Specification's for the installer's architecture.
case "$(uname -m)" in
aarch64) ROOT=B921B045-1DF0-41C3-AF44-4C6F280D3FAE ;;
x86_64) ROOT=4F68BCE3-E8CD-4DB1-96E7-FBCAF984B709 ;;
*) echo "no root type for $(uname -m)"; exit 1 ;;
esac
W="$(mktemp -d)"
LOOP=
cleanup() {
    set +e
    mountpoint -q "$W/m" && umount "$W/m"
    [ -n "$LOOP" ] && losetup -d "$LOOP"
    rm -rf "$W"
}
trap cleanup EXIT
mkdir "$W/m"
CONF="$W/install.conf"
echo list=test >"$CONF"

# A Mac's disk as the Asahi installer leaves it with psboot's ESP: the partitions back to back from LBA 6, the ESP
# ending off a MiB, the recovery's container in the last 64 MiB, the free space between them.
truncate -s 24G "$W/disk.img"
LOOP="$(losetup -P -b 4096 --show -f "$W/disk.img")"
S="$(blockdev --getss "$LOOP")"
[ "$S" = 4096 ]
last=$(($(blockdev --getsize64 "$LOOP") / S - 2 - 16384 / S))
sfdisk --quiet "$LOOP" <<EOF
label: gpt
first-lba: 6
start=6, size=2048, type=$ISC, name="iBootSystemContainer"
start=2054, size=16384, type=$APFS, name="Container"
start=18438, size=131072, type=uefi, name="EFI - PSBOOT"
start=$((last - 16383)), size=16384, type=$RECOVERY, name="RecoveryOSContainer", attrs="RequiredPartition GUID:50"
EOF
# Where the kernel does not read the table again itself.
partx -u "$LOOP"
udevadm settle 2>/dev/null || sleep 1
head -c 8M /dev/urandom >"${LOOP}p1"
head -c 64M /dev/urandom >"${LOOP}p2"
head -c 64M /dev/urandom >"${LOOP}p4"
# The ESP's files with mtools, which read and write it without the kernel's vfat.
mkfs.vfat -F 32 -n PSBOOT "${LOOP}p3" >/dev/null
mkdir -p "$W/esp/EFI/BOOT" "$W/esp/m1n1" "$W/esp/psboot"
head -c 1M /dev/urandom >"$W/esp/EFI/BOOT/BOOTAA64.EFI"
head -c 1M /dev/urandom >"$W/esp/m1n1/boot.bin"
echo "psboot's" >"$W/esp/psboot/config"
mcopy -s -i "${LOOP}p3" "$W"/esp/* ::/
sync
# The disk as it was, for every byte the install leaves alone.
cp --sparse=always "$W/disk.img" "$W/before.img"

# The table's header, and its partitions in slot order: "N start=..., size=..., type=..., uuid=..., name=...".
header() { sfdisk --dump "$LOOP" | sed -n '/^$/q;p'; }
entries() { sfdisk --dump "$LOOP" | sed -nE "s/= +/=/g; s#^${LOOP}p([0-9]+) : #\1 #p"; }
field() { sed -nE "s/.*[ ,]$1=\"?([^,\"]*).*/\1/p" <<<" $2"; }
# The kernel's partitions are the table's: the same numbers, starts and sizes (sysfs counts 512 bytes).
kernel_view() {
    local d="/sys/block/${LOOP#/dev/}" e n
    entries | while read -r n e; do
        if [ "$(cat "$d/${LOOP#/dev/}p$n/start")" != $(($(field start "$e") * S / 512)) ] ||
            [ "$(cat "$d/${LOOP#/dev/}p$n/size")" != $(($(field size "$e") * S / 512)) ]; then
            echo "the kernel's partition $n is not the table's: $e"
            exit 1
        fi
    done
    diff <(entries | cut -d' ' -f1) <(find "$d/" -maxdepth 1 -name "${LOOP#/dev/}p*" -printf '%f\n' |
        sed "s/^${LOOP#/dev/}p//" | sort -n)
}
# The bytes of partitions $@, read through the kernel's devices.
contents() {
    local n
    for n in "$@"; do
        blockdev --flushbufs "${LOOP}p$n"
        sha256sum <"${LOOP}p$n"
    done
}
# disk.img as before.img has it from byte $1 up to byte $2, or to its end.
same() {
    sync
    cmp -i "$1" ${2:+-n $(($2 - $1))} "$W/before.img" "$W/disk.img"
}
verify() {
    sfdisk --verify "$LOOP"
    if command -v sgdisk >/dev/null; then
        sgdisk -v "$LOOP" | tee "$W/sgdisk"
        grep -q '^No problems found' "$W/sgdisk"
    fi
}
header >"$W/header"
entries >"$W/entries"
contents 1 2 3 4 >"$W/contents"
cat "$W/header" "$W/entries"
verify
kernel_view
[ "$(wc -l <"$W/entries")" = 4 ]

# The settings psboot's "Install from bootc" writes for this disk; the network is up already.
net="$(awk '$2 == "00000000" { print $1; exit }' /proc/net/route)"
# install BACKEND [SETTING...]: the label and size are $label and $gib.
label=$LABEL
gib=$SIZE_GIB
install() {
    printf '%s\n' "image=$IMAGE" target=free "drive=${LOOP#/dev/}" "drive_size=$(blockdev --getsize64 "$LOOP")" \
        "size_gib=$gib" "label=$label" filesystem=ext4 "backend=$1" "runtime=$RUNTIME" "${@:2}" >"$W/settings"
    "$BIN" --config "$CONF" auto "LABEL=$label" --settings "$W/settings" --net "${net:-lo}" </dev/null 2>&1 |
        tee "$W/install.log"
}

# The control: composefs is refused before anything is written while the settings name no ESP.
if install composefs; then exit 1; fi
grep -q 'and the settings name none (esp=)' "$W/install.log"
cmp "$W/before.img" "$W/disk.img"
kernel_view

install ostree
# Where it said it goes, and what moves.
grep -qF "partition 4 ($NAME), $((SIZE_GIB << 10)) MiB in the free space between partition 3 (EFI system) and partition 4 (Apple recovery); partition 4 (Apple recovery) becomes partition 5" "$W/install.log"
[ ! -e /run/psboot-install-runtime ]
udevadm settle 2>/dev/null || sleep 1
PART="${LOOP}p4"

# The table: the header as it was; the root's entry in slot 4, the first whole MiB after the ESP, size_gib= of it,
# a new GUID; the recovery's entry byte for byte in slot 5; the others as they were.
entries | tee "$W/now"
header | diff "$W/header" -
[ "$(wc -l <"$W/now")" = 5 ]
diff <(sed -n '1,3p' "$W/entries") <(sed -n '1,3p' "$W/now")
diff <(sed -n '4s/^4 /5 /p' "$W/entries") <(sed -n '5p' "$W/now")
root="$(sed -n '4p' "$W/now")"
esp_end=$(($(field start "$(sed -n 3p "$W/now")") + $(field size "$(sed -n 3p "$W/now")")))
mib=$((1048576 / S))
first="$(field start "$root")"
size="$(field size "$root")"
[ "$first" = $(((esp_end + mib - 1) / mib * mib)) ]
[ "$size" = $(((SIZE_GIB << 30) / S)) ]
[ $((first + size)) -le "$(field start "$(sed -n 5p "$W/now")")" ]
[ "$(field type "$root")" = "$ROOT" ]
[ "$(field name "$root")" = "$NAME" ]
uuid="$(field uuid "$root")"
[ "$(grep -ci "$uuid" <(cat "$W/header" "$W/now"))" = 1 ]
verify
kernel_view
# Every byte but the GPT's two copies (after the protective MBR, and after the last usable LBA) and the root's, and
# the other partitions through the kernel's devices.
lba() { sed -nE "s/^$1: *//p" "$W/header"; }
same 0 "$S"
same $(($(lba first-lba) * S)) $((first * S))
same $(((first + size) * S)) $(($(lba last-lba) * S + S))
contents 1 2 3 5 | diff "$W/contents" -
# psboot's ESP: neither formatted nor written.
[ "$(blkid -p -o value -s LABEL "${LOOP}p3")" = PSBOOT ]
mkdir "$W/esp-now"
mcopy -s -i "${LOOP}p3" '::/*' "$W/esp-now/"
diff -r "$W/esp" "$W/esp-now"

# The root.
[ "$(blkid -p -o value -s TYPE "$PART")" = ext4 ]
[ "$(blkid -p -o value -s LABEL "$PART")" = "$LABEL" ]
[ "$(blkid -p -o value -s PART_ENTRY_NAME "$PART")" = "$NAME" ]
mount "$PART" "$W/m"
entries=("$W"/m/boot/loader/entries/*.conf)
[ ${#entries[@]} = 1 ] && [ -f "${entries[0]}" ]
entry="$(cat "${entries[0]}")"
echo "$entry"
fs_uuid="$(blkid -p -o value -s UUID "$PART")"
[ -n "$fs_uuid" ]
grep -q "^options .*root=UUID=$fs_uuid " <<<"$entry"
# The booted system mounts its disk's ESP, psboot's, on /boot/efi.
grep -qF " systemd.mount-extra=UUID=$(blkid -p -o value -s UUID "${LOOP}p3"):/boot/efi:vfat:" <<<"$entry"
# The image's kernel and initramfs, found as psboot finds an entry's files: in the root's /boot, else the root.
at() {
    local p="${1#/}"
    if [ -f "$W/m/boot/$p" ]; then echo "$W/m/boot/$p"; else echo "$W/m/$p"; fi
}
deploy="$(echo "$W"/m/ostree/deploy/*/deploy/*.0)"
modules=("$deploy"/usr/lib/modules/*/vmlinuz)
[ ${#modules[@]} = 1 ]
echo "kernel ${modules[0]#"$deploy"}"
cmp "$(at "$(sed -n 's/^linux  *//p' <<<"$entry")")" "${modules[0]}"
cmp "$(at "$(sed -n 's/^initrd  *//p' <<<"$entry")")" "${modules[0]%/vmlinuz}/initramfs.img"
# What the root follows: the registry's image.
cat "$deploy.origin"
ref="$(sed -nE 's/^container-image-reference *= *//p' "$deploy.origin")"
case "$ref" in
ostree-unverified-registry:"$IMAGE" | ostree-unverified-image:docker://"$IMAGE" | ostree-unverified-image:registry:"$IMAGE") ;;
*) echo "the root follows $ref, not $IMAGE"; exit 1 ;;
esac
umount "$W/m"

# Removed again: the table, both copies byte for byte, and the kernel's as before the install.
"$BIN" --config "$CONF" remove "${LOOP#/dev/}" 4 --name "$NAME" -y </dev/null
udevadm settle 2>/dev/null || sleep 1
entries | diff "$W/entries" -
header | diff "$W/header" -
verify
kernel_view
same 0 $((first * S))
same $(((first + size) * S))
contents 1 2 3 4 | diff "$W/contents" -
echo "=== ext4 on ostree in a Mac's free space by psboot-install, and removed again, ok ==="

# composefs, its boot files on psboot's ESP. The ESP's files: "SHA-256  path" of each, sorted by path.
esp_files() {
    local d="$W/esp-$1.d"
    mkdir "$d"
    mcopy -s -i "${LOOP}p3" '::/*' "$d/"
    (cd "$d" && find . -type f -printf '%P\n' | LC_ALL=C sort | while read -r f; do sha256sum -- "$f"; done)
}
(cd "$W/esp" && find . -type f -printf '%P\n' | LC_ALL=C sort | while read -r f; do sha256sum -- "$f"; done) \
    >"$W/esp-files"
esp_start="$(field start "$(sed -n 3p "$W/entries")")"
install composefs "esp=${LOOP}p3"
[ ! -e /run/psboot-install-runtime ]
udevadm settle 2>/dev/null || sleep 1
# One new partition, where the ostree root was; nothing else on the disk changes but the ESP's files.
entries | tee "$W/now"
header | diff "$W/header" -
[ "$(wc -l <"$W/now")" = 5 ]
diff <(sed -n '1,3p' "$W/entries") <(sed -n '1,3p' "$W/now")
diff <(sed -n '4s/^4 /5 /p' "$W/entries") <(sed -n '5p' "$W/now")
root="$(sed -n '4p' "$W/now")"
[ "$(field start "$root")" = "$first" ] && [ "$(field size "$root")" = "$size" ]
[ "$(field name "$root")" = "$NAME" ]
verify
kernel_view
same 0 "$S"
same $(($(lba first-lba) * S)) $((esp_start * S))
same $((esp_end * S)) $((first * S))
same $(((first + size) * S)) $(($(lba last-lba) * S + S))
contents 1 2 5 | diff <(sed -n '1,2p;4p' "$W/contents") -
[ "$(blkid -p -o value -s LABEL "${LOOP}p3")" = PSBOOT ]
# psboot's files byte for byte; the new ones only the entry and its kernel's, no loader.conf and no loader.
esp_files composefs >"$W/esp-composefs"
cat "$W/esp-composefs"
diff "$W/esp-files" <(grep -vE '  (loader/entries/[^/]*\.conf|EFI/Linux/.*)$' "$W/esp-composefs")
conf=("$W"/esp-composefs.d/loader/entries/*.conf)
[ ${#conf[@]} = 1 ] && [ -f "${conf[0]}" ]
entry="$(cat "${conf[0]}")"
echo "$entry"
fs_uuid="$(blkid -p -o value -s UUID "$PART")"
[ "$(blkid -p -o value -s TYPE "$PART")" = ext4 ]
grep -qiE "^options .*root=UUID=$fs_uuid( |$)" <<<"$entry"
grep -qE '^options .*composefs(\.digest)?=' <<<"$entry"
# The booted system mounts the ESP on /boot.
grep -qF " systemd.mount-extra=UUID=$(blkid -p -o value -s UUID "${LOOP}p3"):/boot:vfat:" <<<"$entry"
for k in linux initrd; do
    f="$(sed -nE "s#^$k +/?##p" <<<"$entry")"
    case "$f" in EFI/Linux/*) ;; *) echo "$k $f: not under EFI/Linux"; exit 1 ;; esac
    [ -s "$W/esp-composefs.d/$f" ]
done
grep -qF "${LOOP}p3: composefs on its ESP beside psboot's files" "$W/install.log"

# A second composefs system on the same ESP is refused, nothing written.
sync
cp --sparse=always "$W/disk.img" "$W/one.img"
(
    label=second gib=4
    if install composefs "esp=${LOOP}p3"; then exit 1; fi
)
grep -q 'one composefs system per ESP' "$W/install.log"
sync
cmp "$W/one.img" "$W/disk.img"
rm -f "$W/one.img"
entries | diff "$W/now" -
kernel_view

# Removed with its entry and kernel: the ESP's files, the table and the kernel's as before.
"$BIN" --config "$CONF" remove "${LOOP#/dev/}" 4 --name "$NAME" --esp "${LOOP}p3" -y </dev/null
udevadm settle 2>/dev/null || sleep 1
esp_files removed | diff "$W/esp-files" -
find "$W/esp-removed.d" -mindepth 1 -type d -empty -printf 'left empty on the ESP: %P\n'
entries | diff "$W/entries" -
header | diff "$W/header" -
verify
kernel_view
same 0 $((esp_start * S))
same $((esp_end * S)) $((first * S))
same $(((first + size) * S))
contents 1 2 4 | diff <(sed -n '1,2p;4p' "$W/contents") -
echo "=== ext4 on composefs beside psboot on its ESP, and removed again, ok ==="
