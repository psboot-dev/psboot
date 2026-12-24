#!/bin/bash
# A distribution's own disk image, installed from packages, booted by psboot on a kernel bundle of another's kernel.
# Usage: tests/classic.sh <distribution> <psboot-build's out> <modules, <version>/vmlinuz and its modules> <out>
# Needs /dev/kvm, sudo (loop devices), qemu-img, OVMF=<OVMF_CODE.fd> and PSBOOT_BUILD=<psboot-build>.
set -euo pipefail
NAME=$1 PSBOOT_OUT=$(realpath "$2") MODULES=$(realpath "$3") OUT=$(realpath -m "$4")
W="$(mktemp -d -p "${TMPDIR:-/var/tmp}")"
loop=
trap '[ -z "$loop" ] || { sudo umount -R "$W/m" 2>/dev/null || :; sudo losetup -d "$loop"; }; sudo rm -rf "$W"' EXIT
mkdir -p "$OUT" "$W/m"

newest() { # <directory's URL> <pattern>: its last file by that name
    local f
    f="$(curl -fsSL --retry 3 "$1/" | grep -oE "href=\"(\./)?$2\"" | sed 's/^href="\(\.\/\)\{0,1\}//; s/"$//' | sort -V | tail -1)"
    [ -n "$f" ] || { echo "$1: no $2" >&2; return 1; }
    echo "$1/$f"
}
case "$NAME" in
fedora) url="$(newest https://dl.fedoraproject.org/pub/fedora/linux/releases/45/Cloud/x86_64/images 'Fedora-Cloud-Base-Generic-[^"]*\.qcow2')" ;;
debian) url=https://cloud.debian.org/images/cloud/trixie/latest/debian-13-nocloud-amd64.qcow2 ;;
ubuntu) url=https://cloud-images.ubuntu.com/releases/resolute/release/ubuntu-26.04-server-cloudimg-amd64.img ;;
ubuntu-24.04) url=https://cloud-images.ubuntu.com/releases/noble/release/ubuntu-24.04-server-cloudimg-amd64.img ;;
arch) url=https://geo.mirror.pkgbuild.com/images/latest/Arch-Linux-x86_64-cloudimg.qcow2 ;;
opensuse) url=https://download.opensuse.org/tumbleweed/appliances/openSUSE-Tumbleweed-Minimal-VM.x86_64-Cloud.qcow2 ;;
almalinux) url=https://repo.almalinux.org/almalinux/10/cloud/x86_64/images/AlmaLinux-10-GenericCloud-latest.x86_64.qcow2 ;;
*) echo "$NAME: not a distribution known here" >&2; exit 2 ;;
esac
echo "$NAME: $url"
curl -fsSL --retry 3 -o "$W/disk.qcow2" "$url"
qemu-img convert -O raw "$W/disk.qcow2" "$W/disk.img"
rm "$W/disk.qcow2"

# What the system says of itself once it is up, then its end.
mkdir -p "$W/run/systemd/system/multi-user.target.wants"
cat > "$W/run/psboot-test.sh" <<'CHECKS'
# The kernel's own lines would be in the middle of these.
dmesg -n 1
exec >/dev/ttyS0 2>&1
k="$(uname -r)"
say() { echo "PSBOOT-TEST $*"; }
say uname "$k"
say modules "$(findmnt -n -o TARGET,SOURCE,OPTIONS -T "/usr/lib/modules/$k")"
say kernels "$(cd /usr/lib/modules && echo *)"
say run "$(findmnt -n -o OPTIONS,SIZE,AVAIL /run)"
say root "$(findmnt -n -o SOURCE,FSTYPE,OPTIONS /) var $(findmnt -n -o SOURCE -T /var) boot $(findmnt -n -o SOURCE -T /boot)"
for m in dummy tun veth; do
    [ -n "$(find "/usr/lib/modules/$k/" -name "$m.ko*")" ] || continue
    modprobe "$m" && grep -q "^$m " /proc/modules && say modprobe "$m"
    break
done
[ ! -e /run/systemd/generator/dev-zram0.swap ] || say zram "$(swapon --noheadings --show=NAME | grep -c zram)"
say selinux "$(getenforce 2>/dev/null)"
systemctl list-timers --all --no-legend | grep -q psboot-kernel-update && say timer
systemctl start --job-mode=ignore-dependencies psboot-kernel-update.service
say update "$(cat /var/lib/psboot/test-update 2>/dev/null)"
journalctl -b -o cat | grep 'avc:  denied' | grep -v 'permissive=1' | sed 's/^/PSBOOT-TEST avc /'
systemctl list-units --failed --no-legend --plain | sed 's/^/PSBOOT-TEST failed /'
say done
systemctl --no-block poweroff
CHECKS
printf '%s\n' '[Unit]' After=multi-user.target '[Service]' Type=oneshot 'ExecStart=/bin/bash /run/psboot-test.sh' \
    > "$W/run/systemd/system/psboot-test.service"
ln -s ../psboot-test.service "$W/run/systemd/system/multi-user.target.wants/"
# As psboot-install does: below /var/lib/psboot, and a directory for the next kernel's modules.
printf '#!/bin/sh\nmkdir -p /usr/lib/modules/psboot-test && echo "$*" > /var/lib/psboot/test-update\n' > "$W/update"
NATIVE=CONFIG_PSBOOT_TEST_NATIVE RUN="$W/run" UPDATER="$W/update" "$PSBOOT_BUILD" bundle "$MODULES" "$W/bundle"

# The bundle in the root's /var, which may be a subvolume of its own, as psboot-install puts it there. The root is a
# partition's default subvolume, else the one a distribution names root or @.
loop="$(sudo losetup -P --show -f "$W/disk.img")"
sudo lsblk -o NAME,FSTYPE,LABEL,PARTTYPENAME,SIZE "$loop"
for p in "$loop"p*; do
    for o in rw rw,subvol=root rw,subvol=@; do
        sudo mount -o "$o" "$p" "$W/m" 2>/dev/null || continue
        [ ! -e "$W/m/etc/fstab" ] || [ ! -e "$W/m/usr/lib/os-release" ] || break 2
        sudo umount "$W/m"
    done
done
mountpoint -q "$W/m" || { echo "$NAME: no root found on its disk"; exit 1; }
cat "$W/m/etc/fstab"
subvol="$(awk '$2 == "/var" && $4 ~ /subvol=/ { sub(/.*subvol=/, "", $4); sub(/,.*/, "", $4); print $4 }' "$W/m/etc/fstab")"
[ -z "$subvol" ] || sudo mount -o "subvol=$subvol" "$p" "$W/m/var"
sudo mkdir -p "$W/m/var/lib/psboot/kernel" "$W/m/usr/lib/modules/$(cat "$W/bundle/release")"
sudo cp "$W/bundle"/* "$W/m/var/lib/psboot/kernel/"
echo sha256:kernel | sudo tee "$W/m/var/lib/psboot/kernel/digests" >/dev/null
own="$(sudo ls "$W/m/usr/lib/modules" | grep -vxF "$(cat "$W/bundle/release")" | head -1)"
sudo umount -R "$W/m"
sudo losetup -d "$loop"
loop=

cp "${OVMF/CODE/VARS}" "$W/vars.fd"
timeout 240 qemu-system-x86_64 -enable-kvm -cpu host -m 4096 -smp 2 -no-reboot -display none -device virtio-vga \
    -drive "if=pflash,format=raw,unit=0,readonly=on,file=$OVMF" -drive "if=pflash,format=raw,unit=1,file=$W/vars.fd" \
    -drive "file=$W/disk.img,format=raw,if=none,id=disk" -device nvme,drive=disk,serial=psboot -nic user,model=virtio-net-pci \
    -kernel "$PSBOOT_OUT/psboot-x86_64.efi" -serial "file:$OUT/$NAME.log" \
    -append "console=ttyS0 panic=-1 printk.time=1 psboot.quiet=0 cloud-init=disabled systemd.show_status=1 ${ARGS:-}" || :
log="$(sed 's/\x1b\[[0-9;?]*[a-zA-Z]//g' "$OUT/$NAME.log" | tr -d '\r')"
grep -a "PSBOOT-TEST\|psboot: \|Command line:" <<<"$log" || :
want="$(cat "$W/bundle/release")" bad=0
check() { grep -aq "$1" <<<"$log" || { echo "$NAME: $2"; bad=1; }; }
check "psboot: .*: booting the kernel in its /var/lib/psboot/kernel" "psboot did not boot the bundle"
check "PSBOOT-TEST uname $want" "not booted on $want"
check "PSBOOT-TEST modules .*psboot-kernel/modules" "/usr/lib/modules is not the bundle's"
check "PSBOOT-TEST kernels .*$own" "the distribution's own kernel $own is hidden"
check "PSBOOT-TEST modprobe " "no module loaded from the bundle"
! grep -aq "PSBOOT-TEST zram 0" <<<"$log" || { echo "$NAME: no swap on zram"; bad=1; }
check "PSBOOT-TEST timer" "the update timer is not loaded"
check "PSBOOT-TEST update kernel" "the update service did not run the updater"
check "PSBOOT-TEST done" "not up"
! grep -a "PSBOOT-TEST avc " <<<"$log" || { echo "$NAME: SELinux denials"; bad=1; }
[ $bad = 0 ] || { echo "--- the log's end"; tail -c 6000 <<<"$log"; }
exit $bad
