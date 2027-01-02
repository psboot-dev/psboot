#!/bin/bash
# sudo p/nx/run.sh: a NixOS host in a VM
set -ex
cd "$(dirname "$0")"
W=/mnt/w; mkdir -p $W; chmod 666 /dev/kvm
podman run -d --name reg --net host docker.io/library/registry:2
images() {
    R=localhost:5000/sway I=quay.io/fedora-ostree-desktops/sway-atomic:45
    for i in 1 2 3 4; do podman pull -q $I && break; sleep 10; done
    podman tag $I $R:v1; podman push -q --tls-verify=false $R:v1; skopeo copy -q --src-tls-verify=false --dest-tls-verify=false docker://$R:v1 docker://$R:latest
    printf "FROM $R:v1\nRUN echo 2 > /usr/share/version; echo 2 > /etc/new\n" | podman build -q -t $R:v2 - && podman push -q --tls-verify=false $R:v2
    podman run --rm $I sh -c 'cat /etc/selinux/*/contexts/files/file_contexts' | grep -o 'object_r:[a-zA-Z0-9_]*' | cut -d: -f2 | sort -u > $W/labels; wc -l $W/labels
    podman rmi -f $I $R:v1 $R:v2 > /dev/null || :
}
images > $W/images.log 2>&1 & im=$!
curl -sSfL https://nixos.org/nix/install -o $W/install; sh $W/install --daemon --yes > $W/nix.log 2>&1 || { tail -30 $W/nix.log; exit 1; }
export PATH=$PATH:/nix/var/nix/profiles/default/bin
nix() { command nix --extra-experimental-features 'nix-command flakes' --option extra-substituters https://nixos-selinux.cachix.org --option extra-trusted-public-keys nixos-selinux.cachix.org-1:wWf/bzd9aI5cugC+gBQiiQVGjwT9FEQwBQdTUmIVLxA= --option extra-system-features kvm "$@"; }
cp -r . /tmp/nxflake; cd /tmp/nxflake
time nix build -L --no-write-lock-file --out-link $W/image .#nixosConfigurations.host.config.system.build.image > $W/build.log 2>&1 || { grep -v '^copying\|unpacking' $W/build.log | tail -80 | cut -c1-400; exit 1; }
grep -E '^building|will be built' $W/build.log | head -40; cd - > /dev/null
wait $im || { cat $W/images.log; exit 1; }; tail -3 $W/images.log
ls -lL $W/image; cp --sparse=always $(find -L $W/image -name '*.img' -o -name '*.raw' | head -1) $W/disk.img; chmod 644 $W/disk.img; truncate -s 100G $W/disk.img; df -h / /mnt
l=$(losetup -fP --show $W/disk.img); sleep 2; lsblk -f $l; mkdir -p $W/m; mount ${l}p2 $W/m
mkdir -p $W/m/var/t; cp -r ../uh $W/m/var/t/desk; cp nx.sh $W/m/var/t/desk/; cp $W/labels $W/m/var/t/; echo luks > $W/m/var/t/home; echo fast > $W/m/var/t/mode
sox -n -r 48000 -b 16 -c 2 $W/m/var/t/tone1000.wav synth 6 sine 1000; umount $W/m; losetup -d $l
cp /usr/share/OVMF/OVMF_VARS_4M.fd $W/vars.fd
timeout 5400 qemu-system-x86_64 -enable-kvm -cpu host -m 8192 -smp 4 -display none -vga virtio -monitor unix:$W/mon,server,nowait -device virtio-rng-pci \
    -drive if=pflash,format=raw,unit=0,readonly=on,file=/usr/share/OVMF/OVMF_CODE_4M.fd -drive if=pflash,format=raw,unit=1,file=$W/vars.fd \
    -drive file=$W/disk.img,format=raw,if=virtio,cache=unsafe,discard=unmap -nic user,model=virtio-net-pci -audiodev wav,id=a,path=$W/heard.wav -device intel-hda -device hda-duplex,audiodev=a \
    -serial file:$W/console.log -serial file:$W/said.log &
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
    [ $(($(date +%s) - $(stat -c %Y $W/said.log))) -lt 900 ] || { echo "nothing said in 15 minutes"; kill $q; pkill qemu; break; }
done
set +x
cat $W/said.log
ls -l $W/heard.wav; soxi $W/heard.wav; for f in 1000; do echo "heard at $f Hz: $(sox --ignore-length $W/heard.wav -n sinc $((f - 40))-$((f + 40)) stat 2>&1 | grep -E 'RMS +amp' | xargs)"; done
for i in $W/*.ppm; do [ -e "$i" ] || continue; convert $i -resize 1024x -quality 60 $i.jpg; echo "@jpg $(basename $i .ppm) $(base64 -w0 $i.jpg)"; done
if ! grep -aq "all done" $W/said.log; then echo "=== console"; tail -c 9000 $W/console.log; exit 1; fi
