# p/er.sh: why does the erofs of Fedora's live ISO not unpack?
mkdir -p ~/o ~/w; cd ~/w; df -h . | tail -1; curl -sSfL -o iso https://dl.fedoraproject.org/pub/fedora/linux/releases/45/Workstation/aarch64/iso/Fedora-Workstation-Live-45-1.4.aarch64.iso
podman run --rm --network=host --cap-add=all --security-opt=unmask=all --security-opt=label=disable -v ~/w:/w -v ~/o:/mnt docker.io/library/alpine sh -c 'apk add -q libarchive-tools erofs-utils; fsck.erofs --version | head -1; cd /w; bsdtar -xOf iso LiveOS/squashfs.img > live; rm iso; dump.erofs live | head -30
fsck.erofs -d7 --extract=/mnt --overwrite live > log 2>&1; echo "exit $?"; grep -vE "^<[D]>|^<I>" log | head -20; tail -15 log | cut -c1-300; du -sh /mnt; df -h /mnt | tail -1'
