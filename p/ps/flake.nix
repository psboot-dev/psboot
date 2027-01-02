{
  inputs.nixpkgs.url = "https://github.com/NixOS/nixpkgs/archive/23bf3288d87fd6d46b0f2ef6e7050b770839f5d6.tar.gz";
  outputs = { nixpkgs, ... }: let
    mk = name: nixpkgs.lib.nixosSystem {
      modules = [ ./psboot.nix "${nixpkgs}/nixos/modules/profiles/qemu-guest.nix" ({ pkgs, ... }: {
        nixpkgs.hostPlatform = "x86_64-linux";
        system.stateVersion = "27.05";
        networking.hostName = name;
        boot.kernelParams = [ "console=ttyS0" "systemd.gpt_auto=no" ];
        fileSystems."/" = { device = "/dev/disk/by-label/nixos"; fsType = "btrfs"; options = [ "subvol=nixos" "compress=zstd" ]; };
        documentation.enable = false;
        nix.enable = true;
        systemd.services.t = {
          after = [ "multi-user.target" ]; wantedBy = [ "multi-user.target" ];
          environment.PATH = pkgs.lib.mkForce "/run/current-system/sw/bin";
          serviceConfig = { Type = "exec"; ExecStart = "${pkgs.bash}/bin/bash /var/t/t.sh"; StandardOutput = "file:/dev/ttyS1"; StandardError = "inherit"; };
        };
      }) ];
    };
  in { nixosConfigurations = { one = mk "one"; two = mk "two"; }; };
}
