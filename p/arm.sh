# p/arm.sh IMAGE PACKAGES: on an arm64 computer, the installation alone, as a user
set -ex; uname -rm; getconf PAGESIZE; podman --version
git clone -q --depth 1 -b claude/many-systems https://github.com/eseiker/isolated-template /tmp/repo; cd /tmp/repo
rustup target add aarch64-unknown-linux-musl; cargo build -q --release --target aarch64-unknown-linux-musl
sudo cp -r etc/desktop /etc/; sudo cp target/aarch64-unknown-linux-musl/release/desktop /etc/desktop/; sudo mkdir -p /var/lib/desktop/names/$(id -u); sudo chown $(id -u) /var/lib/desktop/names/$(id -u)
time /etc/desktop/desktop install "$1" test > /tmp/log 2>&1 || { tail -40 /tmp/log; echo "FAIL: $1"; exit 1; }
grep -iE "landlock|sandbox|warning: could not|error" /tmp/log | head; l=$(readlink -f ~/system)/linux; cat "$l/image"; /etc/desktop/desktop systems; podman unshare sh -c "cat $l/usr/lib/os-release" | grep ^ID
podman unshare ls $l/usr/share/wayland-sessions; podman unshare sh -c "ls $l/root/boot $l/usr/lib/modules; du -sh $l; ls -ln $l/usr/bin/sudo"; echo "PASS: $1"
