# psboot starts this NixOS: an entry file for each generation in /boot, which is a directory of the root, and the kernels
# stay in the store. The ESP is psboot's, and nothing here writes to it.
{ lib, pkgs, ... }:
{
  boot.loader.grub.enable = lib.mkForce false;
  boot.loader.systemd-boot.enable = lib.mkForce false;
  # /boot is no partition here; without this systemd may mount psboot's ESP by itself
  boot.kernelParams = [ "systemd.gpt_auto=no" ];
  boot.loader.external = {
    enable = true;
    installHook = pkgs.writeShellScript "psboot-entries" ''
      set -euo pipefail
      PATH=${lib.makeBinPath [ pkgs.coreutils pkgs.jq ]}
      entries=/boot/loader/entries
      mkdir -p $entries
      new=$(mktemp -d $entries/.new.XXXXXX)
      trap 'rm -rf "$new"' EXIT
      # entry SYSTEM FILE SORT-KEY VERSION
      entry() {
        jq -r --arg key "$3" --arg version "$4" '."org.nixos.bootspec.v1"
          | "title \(.label)", "sort-key \($key)", "version \($version)", "linux \(.kernel)", "initrd \(.initrd)",
            "options init=\(.init) \(.kernelParams | join(" "))"' "$1/boot.json" > "$new/$2"
      }
      default=$(readlink -f "$1")
      # The default before the others, also after going back to an older one
      entry "$default" nixos.conf nixos default
      for link in /nix/var/nix/profiles/system-*-link; do
        system=$(readlink -f "$link")
        [ "$system" != "$default" ] && [ -e "$system/boot.json" ] || continue
        number=''${link#*/system-}
        number=''${number%-link}
        entry "$system" "nixos-generation-$number.conf" nixos-generation "$number"
      done
      for old in $entries/nixos-generation-*.conf; do
        [ -e "$new/''${old##*/}" ] || rm -f "$old"
      done
      sync -f "$new"
      mv -f "$new"/* $entries/
      sync -f $entries
    '';
  };
}
