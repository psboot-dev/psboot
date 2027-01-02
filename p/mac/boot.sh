# The host for a Mac as it would be on her disk: on a btrfs subvolume, behind psboot, in an emulated machine with a device tree
sudo apt-get update -qq; sudo apt-get install -y -qq --no-install-recommends qemu-system-arm qemu-efi-aarch64 device-tree-compiler dosfstools unzip btrfs-progs cpio > /dev/null
W=/tmp/w; mkdir -p $W/m $W/fw/vendorfw; echo firmware > $W/fw/vendorfw/test.fw; echo test.fw > $W/fw/vendorfw/.vendorfw.manifest
curl -sSfL https://github.com/psboot-dev/psboot/releases/download/v0.2.0-pre.4/psboot-aarch64.zip -o $W/psboot.zip
n build --no-write-lock-file --out-link $W/tools .#nixosConfigurations.boot.config.system.build.nixos-install
truncate -s 30G $W/disk.img; printf 'label: gpt\nsize=1G, type=uefi\ntype=linux\n' | sfdisk -q $W/disk.img; l=$(sudo losetup -fP --show $W/disk.img); sleep 2
sudo mkfs.vfat -n PSBOOT ${l}p1; sudo mount ${l}p1 $W/m; sudo unzip -q $W/psboot.zip -d $W/m; sudo mkdir -p $W/m/vendorfw
(cd $W/fw; find vendorfw | cpio -o -H newc --quiet) | sudo tee $W/m/vendorfw/firmware.cpio > /dev/null; find $W/m -type f | head -20; sudo umount $W/m
esp=$(sudo blkid -p -s PART_ENTRY_UUID -o value ${l}p1)
sudo mkfs.btrfs -q -L nixos ${l}p2; sudo mount ${l}p2 $W/m; sudo btrfs subvolume create $W/m/nixos; sudo umount $W/m; sudo mount -o subvol=nixos,compress=zstd ${l}p2 $W/m
sudo env PATH=$PATH $W/tools/bin/nixos-install --root $W/m --system $(readlink -f /tmp/top) --no-root-passwd --no-channel-copy > $W/install.log 2>&1 || { tail -30 $W/install.log; exit 1; }
sudo mkdir -p $W/m/var/t; sudo cp t.sh $W/m/var/t/; cat $W/m/boot/loader/entries/*; df -h $W/m; sudo umount $W/m
q="qemu-system-aarch64 -cpu cortex-a76 -accel tcg,thread=multi -smp 4 -m 6144 -display none"
M=virt,acpi=off; $q -M $M,dumpdtb=$W/dtb; fdtput -t s $W/dtb /chosen asahi,efi-system-partition $esp
cp /usr/share/AAVMF/AAVMF_VARS.fd $W/vars.fd; time sudo timeout 2400 $q -M $M -dtb $W/dtb -no-reboot \
    -drive if=pflash,format=raw,unit=0,readonly=on,file=/usr/share/AAVMF/AAVMF_CODE.no-secboot.fd -drive if=pflash,format=raw,unit=1,file=$W/vars.fd \
    -drive file=${l},format=raw,if=virtio,cache=unsafe -device ramfb -device virtio-rng-pci -nic user,model=virtio-net-pci -serial file:$W/console.log || echo "FAIL: no power off"
sudo mount -o subvol=nixos ${l}p2 $W/m; set +x; cat $W/m/var/t/said; grep -q "all done" $W/m/var/t/said || { echo "=== console"; sudo tail -c 9000 $W/console.log; exit 1; }
