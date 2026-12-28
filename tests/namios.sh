#!/bin/bash
# namiOS' ISO on a USB drive, booted by psboot on the kernel bundle in its own directory (docs/kernel-bundle.md, "An
# initramfs of busybox and a script").
# Usage: tests/namios.sh <psboot-build's out> <modules, <version>/vmlinuz and its modules> <root | namiOS' ISO> <out>
# <root>, a directory with systemd, bash and coreutils: an ISO of namiOS' shape is made of it, with another kernel's
# modules. Needs sudo, OVMF=<OVMF_CODE.fd>, PSBOOT_BUILD=<psboot-build>; ACCEL=tcg where there is no /dev/kvm.
set -euo pipefail
PSBOOT_OUT=$(realpath "$1") MODULES=$(realpath "$2") OUT=$(realpath -m "$4")
# An image's root podman mounted is root's alone.
FROM="$(sudo realpath "$3")"
W="$(mktemp -d -p "${TMPDIR:-/var/tmp}")"
trap 'sudo rm -rf "$W"' EXIT
mkdir -p "$OUT"

if sudo test -d "$FROM"; then
    i="$W/initrd" r="$W/root" e="$W/esp"
    # Its layout: everything in the store, which links lead to.
    sudo cp -a "$FROM" "$r"
    sudo rm -rf "$r/usr/lib/modules"
    sudo ln -s /run/booted-system/kernel-modules/lib/modules "$r/usr/lib/modules"
    sudo mkdir -p "$r/nami/live" "$r/nami/os" "$r/nix/store/system/kernel-modules/lib/modules/0-none"
    sudo ln -s ../../nix/store/system "$r/nami/os/system-1"
    sudo tee "$r/nix/store/system/init" > /dev/null <<'INIT'
#!/usr/bin/bash
export PATH=/usr/bin:/usr/sbin
mount -t tmpfs -o mode=755,nosuid,nodev,size=25% tmpfs /run
ln -sfn /nix/store/system /run/booted-system
exec /usr/lib/systemd/systemd
INIT
    sudo chmod +x "$r/nix/store/system/init"
    # As nami's, which then makes it read-only.
    sudo mkdir -p "$r/etc/systemd/system/sysinit.target.wants"
    printf '%s\n' '[Unit]' DefaultDependencies=no After=psboot-kernel.service '[Service]' Type=oneshot \
        "ExecStart=/bin/sh -c 'mountpoint -q /nix/store || mount --bind /nix/store /nix/store'" \
        | sudo tee "$r/etc/systemd/system/nami-store.service" > /dev/null
    sudo ln -s ../nami-store.service "$r/etc/systemd/system/sysinit.target.wants/"
    mkdir -p "$i"/{bin,dev,proc,sys,run,lib/modules,newroot,nix/store} "$W/iso/nami" "$e/loader/entries" "$e/nami/1"
    cp "$(command -v busybox)" "$i/bin/busybox"
    # Not the USB drive's, as its list has not all of a Mac's: those come by the devices.
    printf '%s\n' isofs squashfs loop overlay | sed 's/$/.ko/' > "$i/modules.order"
    while read -r m; do echo "another kernel's" > "$i/lib/modules/$m"; done < "$i/modules.order"
    cat > "$i/init" <<'INIT'
#!/bin/busybox sh
/bin/busybox --install -s /bin
mount -t proc proc /proc
mount -t sysfs sys /sys
mount -t devtmpfs dev /dev
mkdir -p /run
for m in $(cat /modules.order); do insmod /lib/modules/$m; done
for a in $(cat /proc/cmdline); do case $a in tray.system=*) system=${a#*=} ;; tray.live=*) live=${a#*=} ;; esac; done
mkdir -p /run/live/iso /run/live/root /run/live/rw
until dev=$(findfs "$live" 2>/dev/null); do sleep 0.2; done
mount -t iso9660 -o ro "$dev" /run/live/iso
mount -t squashfs -o ro,loop /run/live/iso/nami/root.squashfs /run/live/root
mount -t tmpfs -o mode=755,size=75% tmpfs /run/live/rw
mkdir -p /run/live/rw/upper /run/live/rw/work
mount -t overlay -o lowerdir=/run/live/root,upperdir=/run/live/rw/upper,workdir=/run/live/rw/work overlay /newroot
l=/newroot/nami/live
mkdir -p $l/iso $l/root $l/rw
for m in iso root rw; do mount --move /run/live/$m $l/$m; done
[ -x "/newroot$system/init" ] || sh
for m in dev proc sys; do mount --move /$m /newroot/$m; done
exec switch_root /newroot $system/init
INIT
    chmod +x "$i/init"
    (cd "$i" && find . -mindepth 1 | cpio -o -H newc --quiet | zstd -q > "$e/nami/1/initrd")
    # No kernel at all: the bundle's boots.
    echo none > "$e/nami/1/kernel"
    # namiOS has no SELinux, and nothing here has a label.
    printf '%s\n' 'title namiOS (stand-in)' 'linux /nami/1/kernel' 'initrd /nami/1/initrd' \
        'options tray.system=/nami/os/system-1 tray.live=LABEL=NAMIOS_TEST systemd.gpt_auto=0 console=ttyS0,115200 quiet splash selinux=0' \
        > "$e/loader/entries/nami-1.conf"
    sudo mksquashfs "$r" "$W/iso/nami/root.squashfs" -quiet -no-progress -comp lz4
    truncate -s 64M "$W/esp.img"
    mformat -i "$W/esp.img" -F ::
    mcopy -s -i "$W/esp.img" "$e/loader" "$e/nami" ::
    xorriso -as mkisofs -quiet -iso-level 3 -R -V NAMIOS_TEST -partition_offset 16 -appended_part_as_gpt -no-pad \
        -append_partition 2 C12A7328-F81F-11D2-BA4B-00A0C93EC93B "$W/esp.img" -o "$W/disk.iso" "$W/iso"
    FROM="$W/disk.iso"
fi

# What the system says of itself once it is up, then its end.
mkdir -p "$W/run/systemd/system/"{multi-user,sysinit}.target.wants
cat > "$W/run/psboot-test.sh" <<'CHECKS'
exec > /dev/ttyS1 2>&1
timeout 90 systemctl is-system-running --wait
k="$(uname -r)"
say() { echo "PSBOOT-TEST $*"; }
say uname "$k"
say modules "$(systemctl is-active psboot-kernel.service)" "$(grep -c "psboot-kernel/modules\|/modules.*lib/modules" /proc/self/mountinfo)"
say own "$([ -e /run/booted-system ] && echo there)"
say modprobe "$(systemctl is-active psboot-early.service)" "$(modprobe ifb && echo late)"
say network "$(cd /sys/class/net && echo *)"
say left "$([ -e /dev/psboot-run ] && echo /dev/psboot-run)"
systemctl list-units --failed --no-legend --plain | sed 's/^/PSBOOT-TEST failed /'
systemctl list-units --type=service --state=running --no-legend --plain | sed 's/^/PSBOOT-TEST running /'
say done
systemctl --no-block poweroff
CHECKS
printf '%s\n' '[Unit]' After=basic.target '[Service]' Type=exec 'ExecStart=/bin/sh /run/psboot-test.sh' \
    > "$W/run/systemd/system/psboot-test.service"
ln -s ../psboot-test.service "$W/run/systemd/system/multi-user.target.wants/"
# As namiOS' zram: after nothing at all.
printf '%s\n' '[Unit]' DefaultDependencies=no '[Service]' Type=oneshot RemainAfterExit=yes \
    "ExecStart=/bin/sh -c 'modprobe dummy && grep -q \"^dummy \" /proc/modules'" > "$W/run/systemd/system/psboot-early.service"
ln -s ../psboot-early.service "$W/run/systemd/system/sysinit.target.wants/"
echo systemd.firstboot=no > "$W/cmdline"
PSBOOT_BUNDLE_NATIVE=CONFIG_PSBOOT_TEST_NATIVE PSBOOT_BUNDLE_RUN="$W/run" PSBOOT_BUNDLE_CMDLINE="$W/cmdline" \
    "$PSBOOT_BUILD" bundle "$MODULES" "$W/bundle"
echo sha256:kernel > "$W/bundle/digests"
want="$(cat "$W/bundle/release")"

# psboot's own disk, the bundle in its directory.
mib=$(($(du -sm "$W/bundle" | cut -f1) + 128))
truncate -s "$((mib + 2))M" "$W/psboot.img"
printf 'label: gpt\nstart=2048, size=%s, type=uefi\n' $((mib * 2048)) | sfdisk -q "$W/psboot.img"
mkdir -p "$W/home/EFI/BOOT" "$W/home/psboot"
cp "$PSBOOT_OUT/psboot-x86_64.efi" "$W/home/EFI/BOOT/BOOTX64.EFI"
mv "$W/bundle" "$W/home/psboot/kernel"
mformat -i "$W/psboot.img@@1M" -T $((mib * 2048)) -F ::
mcopy -s -i "$W/psboot.img@@1M" "$W/home/EFI" "$W/home/psboot" ::

cp "${OVMF/CODE/VARS}" "$W/vars.fd"
accel=(-accel kvm -cpu host)
[ "${ACCEL:-kvm}" = kvm ] || accel=(-accel "$ACCEL" -cpu max)
timeout "${LIMIT:-300}" qemu-system-x86_64 "${accel[@]}" -machine q35 -m 6144 -smp 2 -no-reboot -display none -device virtio-vga \
    -drive "if=pflash,format=raw,unit=0,readonly=on,file=$OVMF" -drive "if=pflash,format=raw,unit=1,file=$W/vars.fd" \
    -drive "file=$W/psboot.img,format=raw,if=none,id=psboot" -device nvme,drive=psboot,serial=psboot,bootindex=0 \
    -drive "file=$FROM,format=raw,if=none,id=iso,readonly=on" -device qemu-xhci -device usb-storage,drive=iso \
    -nic user,model=e1000e -serial "file:$OUT/namios.log" -serial "file:$OUT/namios.said" || :
log="$(cat "$OUT/namios.log" "$OUT/namios.said" | sed 's/\x1b\[[0-9;?]*[a-zA-Z]//g' | tr -d '\r')"
grep -a "PSBOOT-TEST\|psboot: \|psboot-kernel\|nami-initrd" <<<"$log" || :
bad=0
check() { grep -aq "$1" <<<"$log" || { echo "$2"; bad=1; }; }
check "PSBOOT-TEST uname $want" "not booted on $want"
check "PSBOOT-TEST modules active [1-9]" "the bundle's modules are not bound"
check "PSBOOT-TEST own there" "the system's own /run is hidden"
check "PSBOOT-TEST modprobe active late" "no module loaded from the bundle, before udev or after"
check "PSBOOT-TEST network .*en" "no driver loaded for the network's device"
check "PSBOOT-TEST left *$" "the bundle's /run is still below /dev"
check "PSBOOT-TEST done" "not up"
[ $bad = 0 ] || { echo "--- the log's end"; tail -c 6000 <<<"$log"; }
exit $bad
