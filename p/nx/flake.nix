{
  inputs.nixos-selinux.url = "git+https://github.com/WitteShadovv/nixos-selinux?ref=refs/tags/v0.3.0&shallow=1";
  inputs.nixpkgs.follows = "nixos-selinux/nixpkgs";
  inputs.template.url = "git+https://github.com/eseiker/isolated-template?ref=claude/update-from-before&shallow=1";
  inputs.template.inputs.nixpkgs.follows = "nixpkgs";
  outputs = { nixpkgs, nixos-selinux, template, ... }: {
    nixosConfigurations.host = nixpkgs.lib.nixosSystem {
      modules = [
        nixos-selinux.nixosModules.default
        template.nixosModules.default
        "${nixpkgs}/nixos/modules/virtualisation/disk-image.nix"
        "${nixpkgs}/nixos/modules/profiles/qemu-guest.nix"
        ({ pkgs, config, lib, ... }: {
          nixpkgs.hostPlatform = "x86_64-linux";
          system.stateVersion = "27.05";
          networking.hostName = "nx";
          security.selinux.enable = true;
          security.selinux.mode = "permissive";
          image.format = "raw";
          boot.kernelParams = [ "console=ttyS0" ];
          users.users.root.password = "pass1";
          environment.etc."containers/registries.conf.d/t.conf".text = "[[registry]]\nlocation=\"10.0.2.2:5000\"\ninsecure=true\n";
          # No GPU here, and what the login screen says goes to the journal
          environment.variables = { WLR_RENDERER = "pixman"; GSK_RENDERER = "cairo"; };
          environment.etc."desktop/session.service".source = lib.mkForce (pkgs.runCommand "session.service" { } ''
            sed 's|^ExecStart=|Environment=WLR_RENDERER=pixman\n&|' ${template}/etc/desktop/session.service > $out
          '');
          services.greetd.settings.default_session.command = lib.mkForce "systemd-cat -t greeter ${lib.getExe pkgs.cage} -s -- desktop screen desktop-greeter login";
          environment.systemPackages = with pkgs; [ skopeo sox procps psmisc attr gawk file ];
          systemd.services.t = {
            after = [ "multi-user.target" ];
            wantedBy = [ "multi-user.target" ];
            environment.PATH = pkgs.lib.mkForce "/run/wrappers/bin:/run/current-system/sw/bin";
            serviceConfig = { Type = "exec"; ExecStart = "${pkgs.bash}/bin/bash /var/t/desk/nx.sh"; };
          };
        })
      ];
    };
  };
}
