{
  inputs.aurora.url = "git+https://github.com/aurora-silicon/nixos-aurora?ref=channel-testing&shallow=1";
  inputs.isolated.url = "git+https://github.com/eseiker/isolated-template?shallow=1";
  inputs.isolated.inputs.nixpkgs.follows = "aurora/nixpkgs";

  outputs = { aurora, isolated, ... }: {
    nixosConfigurations.mac = aurora.inputs.nixpkgs.lib.nixosSystem {
      system = "aarch64-linux";
      modules = [
        aurora.inputs.apple-silicon.nixosModules.default
        aurora.nixosModules.default
        { nixpkgs.overlays = [ aurora.inputs.apple-silicon.overlays.default aurora.overlays.default ]; }
        isolated.nixosModules.default
        ./psboot.nix
        ./configuration.nix
      ];
    };
  };
}
