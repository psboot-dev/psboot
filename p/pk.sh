set +e
I=https://images.linuxcontainers.org; curl -sS $I/streams/v1/images.json > /tmp/i.json; ls -l /tmp/i.json
jq -r '.products|keys[]' /tmp/i.json | grep -E "^(archlinux|kali|gentoo|opensuse:tumb)" ; jq '.products["archlinux:current:arm64:default"]|{aliases,os,arch,release_title, v:(.versions|to_entries|last)}' /tmp/i.json
if [ "$(uname -m)" = aarch64 ]; then
    p=$(jq -r '.products["archlinux:current:arm64:default"].versions|to_entries|last|.value.items|to_entries[]|.value|select(.ftype=="root.tar.xz" or .ftype=="squashfs")|"\(.ftype) \(.path) \(.size) \(.sha256)"' /tmp/i.json); echo "$p"
    u=$(jq -r '.products["archlinux:current:arm64:default"].versions|to_entries|last|.value.path // empty' /tmp/i.json)
    t=$(echo "$p" | awk '$1=="root.tar.xz"{print $2}'); [ "$t" ] || t=$(echo "$p" | awk '{print $2}' | head -1 | xargs dirname)/rootfs.tar.xz
    echo "FROM $I/$t"; time podman import -q "$I/$t" localhost/arch:lxc; podman images
    podman run --rm localhost/arch:lxc bash -c 'cat /etc/os-release; cat /etc/pacman.d/mirrorlist | grep -v "^#" | head; grep -vE "^#|^$" /etc/pacman.conf; pacman -Q | grep -iE "linux|systemd|keyring"; ls /boot /usr/lib/modules; pacman -Syu --noconfirm polkit sudo cage foot noto-fonts 2>&1 | tail -5; for g in "gnome" "plasma-meta konsole dolphin" "sway foot xdg-desktop-portal-wlr" flatpak; do echo "== $g: $(pacman -Sp --print-format %n $g 2>&1 | wc -l) packages, $(pacman -Sp --print-format %n $g 2>&1 | grep -E "^error|^linux(-aarch64)?$" | head -3 | xargs)"; done'
    exit
fi
k() { local o; o=$(podman run --rm "$1" sh -c "$2" 2>&1); echo "KERNEL $1 | ${2##*sudo } | $(wc -l <<< "$o") lines | $(grep -oE '(^Inst |^ *)(linux-(image|headers|generic|modules|firmware|lts)[^ ]*|linux|kernel[a-z-]*)( |$)' <<< "$o" | sort -u | head -8 | xargs)"; }
a() { echo "apt-get update -qq; apt-get -s install systemd-sysv dbus-user-session libpam-systemd systemd-homed polkitd sudo $*"; }
k docker.io/library/debian:trixie "$(a task-gnome-desktop)" &
k docker.io/library/debian:trixie "$(a task-kde-desktop)" &
k docker.io/library/ubuntu:26.04 "$(a ubuntu-desktop-minimal)" &
k docker.io/library/ubuntu:26.04 "$(a kde-plasma-desktop)" &
k docker.io/linuxmintd/mint27-amd64:latest "$(a mint-meta-cinnamon)" &
k docker.io/kalilinux/kali-rolling:latest "$(a kali-desktop-xfce labwc)" &
k docker.io/library/archlinux:latest "pacman -Sy >/dev/null; pacman -Sp --print-format %n gnome" &
k docker.io/library/archlinux:latest "pacman -Sy >/dev/null; pacman -Sp --print-format %n plasma-meta konsole dolphin" &
k docker.io/cachyos/cachyos:latest "pacman -Sy >/dev/null; pacman -Sp --print-format %n plasma-meta konsole dolphin cachyos-kde-settings" &
k quay.io/fedora/fedora:45 "dnf -y --downloadonly install @gnome-desktop" &
k docker.io/library/almalinux:10 "dnf -y --downloadonly install @gnome-desktop" &
k registry.opensuse.org/opensuse/tumbleweed:latest "zypper -n --gpg-auto-import-keys install --dry-run --no-recommends patterns-kde-kde_plasma" &
wait
