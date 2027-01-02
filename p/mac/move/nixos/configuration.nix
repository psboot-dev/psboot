{ pkgs, ... }:
{
  aurora.desktop = "minimal";
  networking.hostName = "mac";
  networking.networkmanager.enable = true;
  time.timeZone = "Asia/Seoul";
  hardware.bluetooth.enable = true;
  services.upower.enable = true;
  zramSwap.enable = true;
  environment.systemPackages = [ pkgs.btrfs-progs pkgs.rsync ];
  # install.sh writes the UUID
  fileSystems."/" = { device = "/dev/disk/by-uuid/UUID"; fsType = "btrfs"; options = [ "subvol=nixos" "compress=zstd" ]; };
  system.stateVersion = "27.05";
}
