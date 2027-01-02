{
  inputs.nixpkgs.url = "https://github.com/NixOS/nixpkgs/archive/23bf3288d87fd6d46b0f2ef6e7050b770839f5d6.tar.gz";
  inputs.isolated.url = "git+https://github.com/eseiker/isolated-template?shallow=1";
  inputs.isolated.inputs.nixpkgs.follows = "nixpkgs";
  outputs = { nixpkgs, isolated, ... }: let
    mk = name: nixpkgs.lib.nixosSystem {
      modules = [ isolated.nixosModules.default ./psboot.nix "${nixpkgs}/nixos/modules/profiles/qemu-guest.nix" ({ pkgs, ... }: {
        nixpkgs.hostPlatform = "x86_64-linux";
        system.stateVersion = "27.05";
        networking.hostName = name;
        boot.kernelParams = [ "console=ttyS0" ];
        fileSystems."/" = { device = "/dev/disk/by-label/nixos"; fsType = "btrfs"; options = [ "subvol=nixos" "compress=zstd" ]; };
        documentation.enable = false;
        environment.systemPackages = [ pkgs.btrfs-progs pkgs.rsync ];
        systemd.services.t = {
          after = [ "multi-user.target" ]; wantedBy = [ "multi-user.target" ];
          environment.PATH = pkgs.lib.mkForce "/run/wrappers/bin:/run/current-system/sw/bin";
          serviceConfig = { Type = "exec"; ExecStart = "${pkgs.bash}/bin/bash /var/t/t.sh"; StandardOutput = "file:/dev/ttyS1"; StandardError = "inherit"; };
        };
      }) ];
    };
  in { nixosConfigurations = { one = mk "one"; two = mk "two"; }; };
}
