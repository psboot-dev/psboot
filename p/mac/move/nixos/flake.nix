{
  inputs.nixpkgs.url = "https://channels.nixos.org/nixos-26.11/nixexprs.tar.xz";
  # Its kernel, Mesa and firmware tools come from its cache, built with its own nixpkgs
  inputs.aurora.url = "git+https://github.com/aurora-silicon/nixos-aurora?ref=channel-testing&shallow=1";
  inputs.isolated.url = "git+https://github.com/eseiker/isolated-template?shallow=1";
  inputs.isolated.inputs.nixpkgs.follows = "nixpkgs";
  inputs.nixos-selinux.url = "git+https://github.com/WitteShadovv/nixos-selinux?ref=refs/tags/v0.3.0&shallow=1";
  inputs.nixos-selinux.inputs.nixpkgs.follows = "nixpkgs";

  outputs = { nixpkgs, aurora, isolated, nixos-selinux, ... }: {
    nixosConfigurations.mac = nixpkgs.lib.nixosSystem {
      system = "aarch64-linux";
      specialArgs = { inherit aurora; };
      modules = [
        aurora.nixosModules.hardware
        isolated.nixosModules.default
        ./psboot.nix
        nixos-selinux.nixosModules.default
        ./selinux.nix
        ./touchid.nix
        ./configuration.nix
      ];
    };
  };
}
