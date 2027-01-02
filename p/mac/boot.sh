# mac-migration's scripts on a disk as hers (4K sectors, the system's partition, free space, then the ESP), and psboot starting
# the NixOS from it in an emulated machine with a device tree
set -ex; cd "$(dirname "$0")"
apt-get update -qq; apt-get install -y -qq --no-install-recommends qemu-system-arm ipxe-qemu qemu-efi-aarch64 device-tree-compiler dosfstools unzip btrfs-progs cpio podman > /dev/null
W=/mnt/w; mkdir -p $W/m $W/keep $W/fw/vendorfw; echo firmware > $W/fw/vendorfw/test.fw; echo test.fw > $W/fw/vendorfw/.vendorfw.manifest
curl -sSfL https://github.com/psboot-dev/psboot/releases/download/v0.2.0-pre.4/psboot-aarch64.zip -o $W/psboot.zip
truncate -s 500277792768 $W/disk.img; l=$(losetup -b 4096 -fP --show $W/disk.img)
sfdisk -q $l <<T
label: gpt
first-lba: 6
start=6, size=128000, type=69646961-6700-11AA-AA11-00306543ECAC, name="iBootSystemContainer"
start=128006, size=97656320, type=7C3457EF-0000-11AA-AA11-00306543ECAC, name="Container"
start=97784576, size=11010048, type=B921B045-1DF0-41C3-AF44-4C6F280D3FAE
start=120095003, size=122112, type=C12A7328-F81F-11D2-BA4B-00A0C93EC93B
start=120217115, size=610304, type=7C3457EF-0000-11AA-AA11-00306543ECAC
start=120827419, size=1310709, type=52637672-7900-11AA-AA11-00306543ECAC, name="RecoveryOSContainer"
T
udevadm settle; mkfs.vfat -n PSBOOT ${l}p4; mount ${l}p4 $W/m; unzip -q $W/psboot.zip -d $W/m; mkdir -p $W/m/vendorfw
(cd $W/fw; find vendorfw | cpio -o -H newc --quiet) > $W/m/vendorfw/firmware.cpio; umount $W/m
for p in 1 2 5 6; do echo "partition $p" | dd of=${l}p$p bs=4096 conv=sync,notrunc status=none; done
mkfs.btrfs -q ${l}p3; mount ${l}p3 $W/m; h=$W/m/state/os/default/var/home/alice; mkdir -p $h/.cache $h/.local/share/containers $h/Documents
echo hello > $h/Documents/a; echo no > $h/.cache/b; echo no > $h/.local/share/containers/c; chmod 700 $h; chown -R 1000:1000 $h; dd if=/dev/urandom of=$W/m/kitten bs=1M count=300 status=none
sums() { for p in 1 2 5 6; do dd if=${l}p$p bs=1M count=64 status=none | sha256sum; done; sha256sum < ${l}p4; sha256sum < $W/m/kitten; }
sums > $W/before; sfdisk -d $l > $W/table
[ $1 = selinux ] || sed -i '/^ *nixos-selinux.nixosModules/d; /selinux.nix/d' move/nixos/flake.nix
# In the test: its own unit, a console, and no questions
cp test.nix move/nixos/; sed -i 's#./configuration.nix#./configuration.nix ./test.nix#' move/nixos/flake.nix
time DISK=$l YES=1 TTY= INSTALL_ARGS=--no-root-passwd bash move/install.sh $W/keep > $W/install.log 2>&1 || { tail -60 $W/install.log | cut -c1-300; exit 1; }
grep -v "^copying path\|^building" $W/install.log | tail -60 | cut -c1-250
cmp $W/table $W/keep/partitions.txt; sfdisk -d $l | diff $W/table - || :
sums | diff $W/before - && echo "PASS: everything else on the disk is as before"
cp $W/m/nixos/etc/nixos/flake.lock $W/; echo "@lock $(gzip < $W/flake.lock | base64 -w0)"; grep "^building" $W/install.log | sed "s#.*/nix/store/[a-z0-9]*-##" | grep -v "unit-\|X-Re" | head -200 | xargs
btrfs filesystem usage $W/m | head -12; mkdir -p $W/m/nixos/var/t; cp t.sh $W/m/nixos/var/t/; umount $W/m
esp=$(blkid -p -s PART_ENTRY_UUID -o value ${l}p4)
q="qemu-system-aarch64 -cpu cortex-a76 -accel tcg,thread=multi -smp 4 -m 6144 -display none"
M=virt,acpi=off; $q -M $M,dumpdtb=$W/dtb; fdtput -t s $W/dtb /chosen asahi,efi-system-partition $esp
cp /usr/share/AAVMF/AAVMF_VARS.fd $W/vars.fd; time timeout 2400 $q -M $M -dtb $W/dtb -no-reboot \
    -drive if=pflash,format=raw,unit=0,readonly=on,file=/usr/share/AAVMF/AAVMF_CODE.no-secboot.fd -drive if=pflash,format=raw,unit=1,file=$W/vars.fd \
    -drive file=$W/disk.img,format=raw,if=none,id=d,cache=unsafe -device virtio-blk-pci,drive=d,logical_block_size=4096,physical_block_size=4096 \
    -device ramfb -device virtio-rng-pci -nic user,model=virtio-net-pci -serial file:$W/console.log || echo "FAIL: no power off"
mount ${l}p3 $W/m; set +x; cat $W/m/nixos/var/t/said; grep -q "all done" $W/m/nixos/var/t/said || { echo "=== console"; tail -c 9000 $W/console.log; exit 1; }
