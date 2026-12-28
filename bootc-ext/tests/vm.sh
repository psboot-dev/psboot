#!/bin/bash
# Installs a stock image to a disk and boots it a few times, with what guest.sh does each time.
#
#   sudo tests/vm.sh IMAGE ostree|composefs grub|systemd BOOTC-EXT RPM-SYSEXT
set -ex
cd "$(dirname "$0")"
image=$1 backend=$2 loader=$3 W=/mnt/w
podman run -d --name reg --net host docker.io/library/registry:2
for _ in 1 2 3 4; do podman pull -q "$image" && break; sleep 10; done
{
    echo "FROM $image"
    [[ $loader = grub ]] || echo "RUN dnf -y install systemd-boot-unsigned && dnf clean all"
} | podman build -q -t localhost:5000/t:1 -
for t in 2 3; do printf 'FROM localhost:5000/t:1\nRUN echo %s > /usr/share/t\n' $t | podman build -q -t localhost:5000/t:$t -; done
for t in 1 2 3; do podman push -q --tls-verify=false localhost:5000/t:$t; done
args=(--generic-image --via-loopback --filesystem ext4 --wipe --target-imgref 10.0.2.2:5000/t:1 --karg console=ttyS0)
[[ $backend = ostree ]] || args+=(--composefs-backend --bootloader "$loader")
truncate -s 30G $W/disk.img
podman run --rm --privileged --pid=host --net host --security-opt label=type:unconfined_t -v /dev:/dev -v /var/lib/containers:/var/lib/containers \
    -v $W:/out localhost:5000/t:1 bootc install to-disk "${args[@]}" /out/disk.img
l=$(losetup -fP --show $W/disk.img); sleep 2; mkdir -p $W/m
for p in "$l"p*; do
    mount "$p" $W/m || continue
    for v in $W/m/state/os/default/var $W/m/ostree/deploy/default/var; do
        [ -d $v ] || continue
        mkdir -p $v/t; cp guest.sh ../plugins/rpm-sysext gate $v/t/; install "$4" $v/t/bootc-ext; install "$5" $v/t/rpm-sysext-bin
        find $v/t -exec setfattr -h -n security.selinux -v system_u:object_r:var_t:s0 {} +
        for e in $W/m/state/deploy/*/etc $W/m/ostree/deploy/default/deploy/*/etc; do
            [ -d "$e" ] || continue
            mkdir -p "$e"/containers/registries.conf.d "$e"/systemd/system/multi-user.target.wants
            printf '[[registry]]\nlocation="10.0.2.2:5000"\ninsecure=true\n' > "$e"/containers/registries.conf.d/t.conf
            printf '[Unit]\nAfter=multi-user.target\n[Service]\nType=exec\nExecStart=/bin/bash /var/t/guest.sh\n' > "$e"/systemd/system/t.service
            ln -s ../t.service "$e"/systemd/system/multi-user.target.wants/t.service
            setfattr -h -n security.selinux -v system_u:object_r:systemd_unit_file_t:s0 "$e"/systemd/system/t.service \
                "$e"/systemd/system/multi-user.target.wants{,/t.service}
        done
    done
    umount $W/m
done
losetup -d "$l"
cp /usr/share/OVMF/OVMF_VARS_4M.fd $W/vars.fd
set +x
timeout 1500 qemu-system-x86_64 -enable-kvm -cpu host -m 6144 -smp 4 -display none -vga virtio -device virtio-rng-pci \
    -drive if=pflash,format=raw,unit=0,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd -drive if=pflash,format=raw,unit=1,file=$W/vars.fd \
    -drive file=$W/disk.img,format=raw,if=virtio,cache=unsafe -nic user,model=virtio-net-pci \
    -serial file:$W/console.log -serial file:$W/said.log || :
echo "=== said"; tr -d '\r' < $W/said.log
grep -aq "all done: works" $W/said.log || { echo "=== console"; tail -c 6000 $W/console.log | tr -d '\r'; exit 1; }
