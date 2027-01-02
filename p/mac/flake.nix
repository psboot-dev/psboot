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
        isolated.nixosModules.default
        ./psboot.nix
        {
          nixpkgs.overlays = [ aurora.inputs.apple-silicon.overlays.default aurora.overlays.default ];
          aurora.desktop = "minimal";
          system.stateVersion = "27.05";
          fileSystems."/" = { device = "/dev/disk/by-label/nixos"; fsType = "btrfs"; options = [ "subvol=nixos" ]; };
        }
      ] ++ extra;
    };
  in {
    nixosConfigurations.plain = mk [ ];
    nixosConfigurations.boot = mk [ ({ pkgs, lib, ... }: {
      boot.kernelParams = [ "console=ttyAMA0" "systemd.default_timeout_start_sec=600" ];
      systemd.services.t = {
        wantedBy = [ "multi-user.target" ];
        environment.PATH = lib.mkForce "/run/current-system/sw/bin";
        serviceConfig = { Type = "exec"; ExecStart = "${pkgs.bash}/bin/bash /var/t/t.sh"; StandardOutput = "file:/var/t/said"; StandardError = "inherit"; };
      };
    }) ];
    nixosConfigurations.selinux = mk [ nixos-selinux.nixosModules.default { security.selinux.enable = true; security.selinux.mode = "permissive"; } ];
  };
}
