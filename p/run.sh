#!/bin/bash
# sudo p/run.sh <image> <composefs|ostree> <directory> [mode] [luks|subvolume: how homes are stored; subvolume with a disk of btrfs]
set -ex
cd "$(dirname "$0")"
W=/mnt/w; mkdir -p $W
podman run -d --name reg --net host docker.io/library/registry:2
for i in 1 2 3 4; do podman pull -q "$1" && break; sleep 10; done
[ "$5" = shared ] || [ "$4" = pool ] && printf 'FROM %s\nRUN dnf -y --enablerepo=updates-testing upgrade "systemd*" && rpm -q systemd && dnf clean all\n' "$1" | podman build --security-opt label=disable -t localhost/newer - && set -- localhost/newer "${@:2}" # 262.3
podman tag "$1" localhost:5000/t:1; podman push -q --tls-verify=false localhost:5000/t:1
# the containers of the host, from the repository, as its workflow makes them
export PATH=$PATH:/home/runner/.cargo/bin RUSTUP_HOME=/home/runner/.rustup CARGO_HOME=/tmp/cargo
if [ "$5" = ours ]; then # homed with our step before its own
    git clone -q --depth 1 -b claude/update-from-before https://github.com/eseiker/isolated-template /tmp/repo
    (cd /tmp/repo; git log --oneline -1; rustup target add x86_64-unknown-linux-musl; cargo build -q --release --target x86_64-unknown-linux-musl)
    mkdir uh/ours; cp $(find /tmp/repo/target/x86_64-unknown-linux-musl/release -maxdepth 1 -name desktop -type f) uh/ours/; cp /tmp/repo/etc/systemd/system/systemd-homed.service.d/desktop.conf uh/ours/;  sed -n 's/^const \(PROGRAM_LABEL\|HOMED\): .str = "\(.*\)\\n";$/\2/p; /^const HOMED/{n;s/^ *"\(.*\)\\n";$/\1/p}' /tmp/repo/src/host.rs | sed 's/\\"/"/g' > uh/ours/desktop.cil; cat uh/ours/desktop.cil; [ $(wc -l < uh/ours/desktop.cil) = 2 ]; ls -l uh/ours
fi
if [ "$4" != pool ]; then
git clone -q --depth 1 -b claude/update-from-before https://github.com/eseiker/isolated-template /tmp/repo
(cd /tmp/repo; rustup target add $(uname -m)-unknown-linux-musl); [ -e /usr/bin/musl-gcc ] || echo 'no musl-gcc'
[[ $4 = t[89] || $4 = w1 ]] || sed -i 's/^\[ "$(uname -m)" != x86_64 \]/true/' /tmp/repo/containers/labels # 40 GB
usb=; if [ "$4" = w2 ]; then # a USB drive with a small live ISO
    podman build -t live - <<< 'FROM docker.io/library/debian:trixie
RUN apt-get update -qq && apt-get install -y -qq --no-install-recommends cage foot systemd-sysv sudo > /dev/null && mkdir -p /usr/share/wayland-sessions && printf "[Desktop Entry]\nExec=cage -s -- foot\n" > /usr/share/wayland-sessions/foot.desktop && useradd -m live && echo live > /etc/from-iso'
    podman export $(podman create live true) -o $W/live.tar; mkdir $W/iso $W/live; tar -C $W/live -xf $W/live.tar; mkdir $W/iso/live; mksquashfs $W/live $W/iso/live/filesystem.squashfs -quiet -no-progress; xorriso -as mkisofs -quiet -o "$W/My Live 1.iso" $W/iso
    truncate -s 2G $W/usb.img; mkfs.vfat -n STICK $W/usb.img; mcopy -i $W/usb.img "$W/My Live 1.iso" ::; rm -rf $W/live* $W/iso; ls -l $W
    usb="-device qemu-xhci -drive if=none,id=usb,format=raw,file=$W/usb.img -device usb-storage,drive=usb"
fi
if [[ $4 = t[89] || $4 = v7 || $4 = w1 ]]; then for i in 1 2 3; do /tmp/repo/containers/labels > /tmp/repo/etc/desktop/labels && break; sleep 15; done; else # those of the released one: 15 minutes less
    c=$(podman create ghcr.io/eseiker/isolated-template:host); podman cp $c:/files/desktop/labels /tmp/repo/etc/desktop/labels || podman export $c | tar -t | grep labels; fi; wc -l /tmp/repo/etc/desktop/labels
time /tmp/repo/containers/build 10.0.2.2:5000/isolated > $W/build.log 2>&1 || { tail -60 $W/build.log; exit 1; }
for i in host base cockpit gdm mesa; do
    podman push -q --tls-verify=false 10.0.2.2:5000/isolated:$i-x86_64 docker://localhost:5000/isolated:$i
    mkdir -p $W/2; echo 10.0.2.2:5000/isolated-2 > $W/2/from; printf 'FROM 10.0.2.2:5000/isolated:%s-x86_64\nLABEL second=yes\n' $i > $W/2/Containerfile
    [ $i != host ] || echo 'COPY from /files/desktop/from' >> $W/2/Containerfile; podman build -q -t localhost:5000/isolated-2:$i $W/2 && podman push -q --tls-verify=false localhost:5000/isolated-2:$i
done
if [ "$4" = old ]; then # the version before `base`, as a host that is to be updated has it
    git clone -q https://github.com/eseiker/isolated-template /tmp/old; git -C /tmp/old checkout -q 46264ac; cp /tmp/repo/etc/desktop/labels /tmp/old/etc/desktop/
    /tmp/old/containers/build 10.0.2.2:5000/old > $W/old.log 2>&1 || { tail -60 $W/old.log; exit 1; }
    for i in host greetd sound cockpit gdm mesa; do podman push -q --tls-verify=false 10.0.2.2:5000/old:$i-x86_64 docker://localhost:5000/old:$i; done
    # one address for both, as on GHCR: the old tags stay there
    for i in greetd sound; do podman push -q --tls-verify=false 10.0.2.2:5000/old:$i-x86_64 docker://localhost:5000/isolated:$i; done; rm -rf /tmp/old
fi
podman images; rm -rf /tmp/repo/target /tmp/repo/.git; mv /tmp/repo uh/repo
fi
df -h; truncate -s 120G $W/disk.img
fs=ext4; [ "$5" != subvolume ] || fs=btrfs
b=; [ "$2" = ostree ] || b=--composefs-backend
podman run --rm --privileged --pid=host --net host --security-opt label=type:unconfined_t -v /dev:/dev -v /var/lib/containers:/var/lib/containers -v $W:/out \
    "$1" bootc install to-disk --generic-image --via-loopback $b --filesystem $fs --wipe \
    --target-imgref 10.0.2.2:5000/t:1 --karg console=ttyS0 --karg systemd.journald.forward_to_console=0 /out/disk.img
l=$(losetup -fP --show $W/disk.img); sleep 2; lsblk $l; mkdir -p $W/m
for p in ${l}p*; do
    mount $p $W/m || continue
    v=$(ls -d $W/m/state/os/default/var $W/m/ostree/deploy/default/var 2>/dev/null | head -1)
    if [ "$v" ]; then
        mkdir -p $v/t; cp mkdir.cpio "$3/guest.sh" $v/t/; for f in 500 1000 1500 2000 2500; do sox -n -r 48000 -b 16 -c 2 $v/t/tone$f.wav synth 6 sine $f; done; cp -r "$3" $v/t/desk; echo IMG=10.0.2.2:5000/t:1 > $v/t/image
        echo "$3" > $v/t/installer; echo "$4" > $v/t/mode; echo "${5:-luks}" > $v/t/home
        find $v/t -exec setfattr -h -n security.selinux -v system_u:object_r:var_t:s0 {} +
        for e in $W/m/state/deploy/*/etc $W/m/ostree/deploy/default/deploy/*.0/etc; do
            [ -d $e ] || continue
            mkdir -p $e/containers/registries.conf.d; printf '[[registry]]\nlocation="10.0.2.2:5000"\ninsecure=true\n' > $e/containers/registries.conf.d/t.conf
            mkdir -p $e/systemd/system/multi-user.target.wants
            printf '[Unit]\nAfter=multi-user.target\n[Service]\nType=exec\nExecStart=/bin/bash /var/t/guest.sh\n' > $e/systemd/system/t.service
            ln -s ../t.service $e/systemd/system/multi-user.target.wants/t.service
            setfattr -h -n security.selinux -v system_u:object_r:systemd_unit_file_t:s0 $e/systemd/system/t.service $e/systemd/system/multi-user.target.wants{,/t.service}
            echo "put in $e"
        done
    fi
    umount $W/m
done
losetup -d $l
[ "$4" != update ] || { printf 'FROM %s\nRUN touch /usr/share/host-2\n' "$1" | podman build --security-opt label=disable -t localhost:5000/t:1 - && podman push -q --tls-verify=false localhost:5000/t:1; }
cp /usr/share/OVMF/OVMF_VARS_4M.fd $W/vars.fd
timeout 6900 qemu-system-x86_64 -enable-kvm -cpu host -m 8192 -smp 4 -display none -vga virtio -monitor unix:$W/mon,server,nowait -device virtio-rng-pci \
    -drive if=pflash,format=raw,unit=0,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd -drive if=pflash,format=raw,unit=1,file=$W/vars.fd \
    -drive file=$W/disk.img,format=raw,if=virtio,cache=unsafe,discard=unmap -nic user,model=virtio-net-pci -audiodev wav,id=a,path=$W/heard.wav -device intel-hda -device hda-duplex,audiodev=a \
    $usb -serial file:$W/console.log -serial file:$W/said.log &
q=$!
set +x
mon() { echo "$*" | socat - unix-connect:$W/mon > /dev/null; }
n=0
( while sleep 0.5; do
    while read -r _ what arg; do
        n=$((n + 1))
        case $what in
        key) mon sendkey $arg ;;
        type) arg=${arg//_SPC_/ }; for ((k = 0; k < ${#arg}; k++)); do c=${arg:k:1}; case $c in ' ') c=spc ;; @) c=shift-2 ;; _) c=shift-minus ;; [A-Z]) c=shift-${c,} ;; /) c=slash ;; :) c=shift-semicolon ;; .) c=dot ;; -) c=minus ;; esac; mon sendkey $c; sleep 0.15; done ;;
        shot) mon screendump $W/$arg.ppm ;;
        esac
    done < <(tr -d '\r' < $W/said.log | grep -a '^@@ ' | tail -n +$((n + 1)) || :)
done ) &
while sleep 5 && kill -0 $q 2>/dev/null; do
    [ $(($(date +%s) - $(stat -c %Y $W/said.log))) -lt 1200 ] || { echo "nothing said in 20 minutes"; kill $q; pkill qemu; break; }
done
set +x
cat $W/said.log
ls -l $W/heard.wav; soxi $W/heard.wav; for f in 500 1000 1500 2000 2500 3300; do echo "heard at $f Hz: $(sox --ignore-length $W/heard.wav -n sinc $((f - 40))-$((f + 40)) stat 2>&1 | grep -E 'RMS +amp' | xargs)"; done
for i in $W/*.ppm; do [ -e "$i" ] || continue; convert $i -resize 1024x -quality 60 $i.jpg; echo "@jpg $(basename $i .ppm) $(base64 -w0 $i.jpg)"; done
if ! grep -aq "all done" $W/said.log; then echo "=== console"; tail -c 9000 $W/console.log; exit 1; fi
