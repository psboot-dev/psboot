#!/bin/bash
# sudo p/ps/run.sh: NixOS on a btrfs subvolume beside psboot's ESP, installed as on a Mac, and started by psboot
set -ex; cd "$(dirname "$0")"; W=/mnt/w; mkdir -p $W/m; chmod 666 /dev/kvm
curl -sSfL https://github.com/psboot-dev/psboot/releases/download/v0.2.0-pre.4/psboot-x86_64.zip -o $W/psboot.zip
curl -sSfL https://nixos.org/nix/install -o $W/install; sh $W/install --daemon --yes > $W/nix.log 2>&1 || { tail -30 $W/nix.log; exit 1; }
export PATH=$PATH:/nix/var/nix/profiles/default/bin
nix() { command nix --extra-experimental-features 'nix-command flakes' "$@"; }
cp -r . /tmp/f; for c in one; do nix build --no-write-lock-file --out-link $W/$c /tmp/f#nixosConfigurations.$c.config.system.build.toplevel > $W/build.log 2>&1 || { tail -40 $W/build.log; exit 1; }; done
nix build --no-write-lock-file --out-link $W/tools /tmp/f#nixosConfigurations.one.config.system.build.nixos-install
truncate -s 30G $W/disk.img; printf 'label: gpt\nsize=1G, type=uefi\ntype=linux\n' | sfdisk -q $W/disk.img; l=$(losetup -fP --show $W/disk.img); sleep 2
mkfs.vfat -n PSBOOT ${l}p1; mount ${l}p1 $W/m; unzip -q $W/psboot.zip -d $W/m; find $W/m -type f | head -30; umount $W/m
mkfs.btrfs -q -L nixos ${l}p2; mount ${l}p2 $W/m; btrfs subvolume create $W/m/nixos; umount $W/m; mount -o subvol=nixos,compress=zstd ${l}p2 $W/m
$W/tools/bin/nixos-install --root $W/m --system $(readlink -f $W/one) --no-root-passwd --no-channel-copy
mkdir -p $W/m/var/t $W/m/etc/nixos; cp t.sh $W/m/var/t/; cp ../mac/move/home.sh $W/m/etc/nixos/
umount $W/m; mount ${l}p2 $W/m; h=$W/m/state/os/default/var/home/alice; mkdir -p $h/.cache $h/.local/share/containers $h/Documents
echo hello > $h/Documents/a; echo no > $h/.cache/b; echo no > $h/.local/share/containers/c; chmod 700 $h; chown -R 1000:1000 $h; umount $W/m; mount -o subvol=nixos ${l}p2 $W/m
ls -la $W/m $W/m/boot; cat $W/m/boot/loader/entries/*; umount $W/m; losetup -d $l
cp /usr/share/OVMF/OVMF_VARS_4M.fd $W/vars.fd
timeout 900 qemu-system-x86_64 -enable-kvm -cpu host -m 4096 -smp 4 -display none -vga virtio -device virtio-rng-pci \
    -drive if=pflash,format=raw,unit=0,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd -drive if=pflash,format=raw,unit=1,file=$W/vars.fd \
    -drive file=$W/disk.img,format=raw,if=virtio,cache=unsafe -nic user,model=virtio-net-pci -serial file:$W/console.log -serial file:$W/said.log || echo "FAIL: no power off"
set +x; cat $W/said.log; grep -aq "all done" $W/said.log || { echo "=== console"; tail -c 9000 $W/console.log; exit 1; }
