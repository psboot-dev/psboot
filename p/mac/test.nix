{ pkgs, lib, ... }: {
  boot.kernelParams = [ "console=ttyAMA0" "systemd.debug_shell=1" "systemd.default_timeout_start_sec=600" ];
  systemd.services.t = {
    wantedBy = [ "multi-user.target" ];
    environment.PATH = lib.mkForce "/run/wrappers/bin:/run/current-system/sw/bin";
    serviceConfig = { Type = "exec"; ExecStart = "${pkgs.bash}/bin/bash /var/t/t.sh"; StandardOutput = "file:/var/t/said"; StandardError = "inherit"; };
  };
}
