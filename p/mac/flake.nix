{
  inputs.aurora.url = "git+https://github.com/aurora-silicon/nixos-aurora?ref=refs/heads/channel-testing&shallow=1";
  inputs.isolated.url = "git+https://github.com/eseiker/isolated-template?ref=claude/nixos-host-sound&shallow=1";
  inputs.isolated.inputs.nixpkgs.follows = "aurora/nixpkgs";
  inputs.nixos-selinux.url = "git+https://github.com/WitteShadovv/nixos-selinux?ref=refs/tags/v0.3.0&shallow=1";
  inputs.nixos-selinux.inputs.nixpkgs.follows = "aurora/nixpkgs";
  outputs = { aurora, isolated, nixos-selinux, ... }: let
    mk = extra: aurora.inputs.nixpkgs.lib.nixosSystem {
      system = "aarch64-linux";
      modules = [
        aurora.inputs.apple-silicon.nixosModules.default
        aurora.nixosModules.default
        aurora.nixosModules.installed
        isolated.nixosModules.default
        {
          nixpkgs.overlays = [ aurora.inputs.apple-silicon.overlays.default aurora.overlays.default ];
          aurora.desktop = "minimal";
          system.stateVersion = "27.05";
          fileSystems."/" = { device = "/dev/disk/by-label/root"; fsType = "btrfs"; };
          fileSystems."/boot" = { device = "/dev/disk/by-label/boot"; fsType = "ext4"; };
        }
      ] ++ extra;
    };
  in {
    nixosConfigurations.plain = mk [ ];
    nixosConfigurations.selinux = mk [ nixos-selinux.nixosModules.default { security.selinux.enable = true; security.selinux.mode = "permissive"; } ];
  };
}
