{
  inputs.aurora.url = "git+https://github.com/aurora-silicon/nixos-aurora?ref=channel-testing&shallow=1";
  inputs.isolated.url = "git+https://github.com/eseiker/isolated-template?shallow=1";
  inputs.isolated.inputs.nixpkgs.follows = "aurora/nixpkgs";
  inputs.nixos-selinux.url = "git+https://github.com/WitteShadovv/nixos-selinux?ref=refs/tags/v0.3.0&shallow=1";
  inputs.nixos-selinux.inputs.nixpkgs.follows = "aurora/nixpkgs";

  outputs = { aurora, isolated, nixos-selinux, ... }: {
    nixosConfigurations.mac = aurora.inputs.nixpkgs.lib.nixosSystem {
      system = "aarch64-linux";
      modules = [
        aurora.inputs.apple-silicon.nixosModules.default
        aurora.nixosModules.default
        { nixpkgs.overlays = [ aurora.inputs.apple-silicon.overlays.default aurora.overlays.default ]; }
        isolated.nixosModules.default
        ./psboot.nix
        ./configuration.nix
        nixos-selinux.nixosModules.default
        ./selinux.nix
      ];
    };
  };
}
