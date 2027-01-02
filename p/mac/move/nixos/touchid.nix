{ aurora, pkgs, ... }:
{
  imports = [ "${aurora}/modules/sep.nix" ];
  # Aurora's packages for it, from its cache
  nixpkgs.overlays = [
    (final: prev: {
      inherit (import aurora.inputs.nixpkgs {
        inherit (final.stdenv.hostPlatform) system;
        overlays = [ aurora.inputs.apple-silicon.overlays.default aurora.overlays.default ];
      }) aurora-sep aurora-sep-sk aurora-sep-host-state aurora-touchid-rearm aurora-xart fprintd libfprint;
    })
  ];
  services.fprintd.package = pkgs.fprintd;
  # It would wait for a password that pam_unix knows, and homed's users have none there
  aurora.sep.requirePasswordAfterBoot = false;
}
