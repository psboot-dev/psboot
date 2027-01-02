#!/bin/bash
# sudo bash install.sh DIRECTORY-FOR-THE-OLD-PARTITION-TABLE
# In Kitten: its partition takes the free space behind it, and NixOS goes into a subvolume of the same btrfs. Kitten's
# files and the ESP stay as they are. May be started again after an error.
set -euo pipefail
cd "$(dirname "$0")"
disk=${DISK:-/dev/nvme0n1}; part=${disk}p3; keep=$1; top=/run/mac-top; new=/run/mac-nixos
[ "$(blkid -p -s TYPE -o value "$part")" = btrfs ] || { echo "$part is not btrfs"; exit 1; }
[ -e "$keep/partitions.txt" ] || sfdisk -d "$disk" > "$keep/partitions.txt"
sync -f "$keep"; grep -q "^$part" "$keep/partitions.txt"
sfdisk -l "$disk"
[ -n "${YES:-}" ] || { read -rp "$part takes the free space behind it. Type yes: " a; [ "$a" = yes ]; }
echo ', +' | sfdisk --no-reread -N 3 "$disk"
partx -u --nr 3 "$disk"; udevadm settle

nix() {
    podman run --rm ${TTY--it} --privileged --net=host -v /dev:/dev -v $top:$top -v $new:$new -e NIX_CONFIG="experimental-features = nix-command flakes
extra-substituters = https://pkgs.aurorasilicon.org/nixos-aurora/cache https://nixos-selinux.cachix.org
extra-trusted-public-keys = aurora-nixos-1:ZxmPNEWsrzgXai+W+dlTE8cachb1xaatfXKK8X8go14= nixos-selinux.cachix.org-1:wWf/bzd9aI5cugC+gBQiiQVGjwT9FEQwBQdTUmIVLxA=" \
        docker.io/nixos/nix:latest nix shell nixpkgs#btrfs-progs nixpkgs#nixos-install-tools -c bash -euc "$1"
}
mkdir -p $top $new
mountpoint -q $top || mount -o subvolid=5 "$part" $top
nix "btrfs filesystem resize max $top; [ -d $top/nixos ] || { btrfs subvolume create $top/nixos; btrfs property set $top/nixos compression zstd; }"
mountpoint -q $new || mount -o subvol=nixos "$part" $new
mkdir -p $new/etc/nixos
cp -r nixos/. home.sh $new/etc/nixos/
sed -i "s/by-uuid\/UUID/by-uuid\/$(blkid -s UUID -o value "$part")/" $new/etc/nixos/configuration.nix
# The chroot has no PATH of its own
nix "export PATH=\$PATH:/run/current-system/sw/bin; nix flake lock $new/etc/nixos; nixos-install --root $new --flake $new/etc/nixos#mac --no-channel-copy --no-root-passwd ${INSTALL_ARGS:-}"
sync -f $new
cat $new/boot/loader/entries/nixos.conf
df -h $new
umount $new $top
echo "NixOS is there. Restart, and choose it in psboot's menu."
