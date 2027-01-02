{ lib, ... }:
{
  security.selinux.enable = true;
  security.selinux.mode = "permissive";
  # Aurora's kernel has SELinux. nixos-selinux turns it on for arm64 by building the kernel anew, which fails in Aurora's apfs module
  boot.kernelPatches = lib.mkForce [ ];
}
