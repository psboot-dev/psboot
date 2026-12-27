# Plugins

`*.psb` files in its directory or one below it (`psboot/plugins/`) bring drivers, firmware, themes, programs or code
([docs/plugin-abi.md](plugin-abi.md)); under Secure Boot an unsigned one brings only modules, features, themes,
icons, fonts and pads, the rest only when signed (`psboot-build sign`, RSA with SHA-256). With a TPM each one is
measured into PCR 12, also one that is then refused, but not when psboot-stub starts the OS itself.

A boot without a menu does not unpack those that say it needs nothing of them (`unmenued` in a set,
[contracts](contracts.md#psboot-builds-sets-1)), until a menu, the network or a shell is wanted after all, and
psboot-stub, when it starts the OS itself (`psboot.direct`), goes past them. All in the release say so; one that does
not is taken to be needed.

- `bt`: Bluetooth game pads
- `pad`: game pads' drivers and button profiles (`pads/<name>` in its directory adds one); a pad no profile fits goes
  by place with an Xbox pad's names, and a pad's left stick works as its d-pad
- `keymap`: keyboard layouts for `psboot.keymap=`
- `net`: network boot from `psboot.url=`, the DHCP boot file, or PXE; the network comes up only when asked for:
  `psboot.url=`, `psboot.root=net`, psboot itself started from the network, a PXE entry (`pxe-…`) to boot, Wi-Fi
  networks handed to psboot, "Boot from network" or Settings' wired network opened (before that its icon shows only
  the cable), or a download (an entry's `uki-url`, "Install from bootc", a container image); IPv4 only, and psboot does not renew
  a DHCP lease
- `wifi`: the same over Wi-Fi; not in `psboot.efi` itself, and under Secure Boot it has to be signed, as it has a
  program
- `remote`: dropbear for `psboot.remote=1`; files come and go through it as `ssh root@<address> cat <file> > <file>`
- `https`: `https://` URLs, checked against Mozilla's roots and `/etc/psboot/certs/*.pem`
- `files`: "Boot from file" in the Advanced menu, a file browser that boots a kernel, UKI, BLS entry file or ISO image
- `bootc`: a bootc container image from its registry, run in memory, its files labelled from its own SELinux policy
  (permissive by default; enforcing when picked); any other container image (no kernel of its own) runs on psboot's
  kernel, without kexec, with psboot's modules and firmware, its init or else its shell
- `windows`: Windows, WIMs, VHDs and installer ISOs, started by the firmware after a restart (real UEFI only);
  Windows by the boot option it made for itself where there is one (systemd-boot's `reboot-for-bitlocker`)
- `apple` (arm64): macOS and the other systems in an Apple Silicon Mac's boot picker, started by iBoot after a
  restart ([platforms](https://github.com/psboot-dev/platforms/blob/main/asahi/README.md#macos-in-the-menu))
- `uefi` (x86_64): U-Boot's UEFI for the entry when psboot was started without UEFI

Network boot, what is trusted: an entry whose files come from an `https://` server that `psboot.url=`, an address
typed in the menu, or the `uki-url` of an entry on a disk or in such a list names (the `https` plugin checks the
server; a redirect stays on https), one through `psboot.handoff=`, and under Secure Boot a signed UKI from anywhere.
Every other one (http, TFTP, PXE, a server only DHCP named) gets a warning badge and boots after a confirmation,
or unasked when the configuration picks it: `psboot.root=net` with the countdown, or `psboot.entry=`. A list's
line `sha256 <file> <hex>` pins a file its entries name (kernel, initrd, UKI, or an entry file): psboot refuses a
download that differs. Pins come with the list, so they leave its entries' trust as it is; a file an https list
names that is not on https must be pinned. Under Secure Boot `psboot.url=` counts only on the kernel's own command
line, every kernel must be signed and a plugin hands psboot nothing to boot (a container image); an entry's initrd
and arguments are not checked, on the network as on a disk.

Pairings and Wi-Fi networks come only from `/psboot/connection.json` in its initramfs (put there by a loader) or
`connection.json` in its directory; Wi-Fi PSKs and Bluetooth link keys in that file are plain text on the ESP:

```json
{"version": 2,
 "devices": [{"peer": "A0:5A:5E:01:02:03", "name": "Wireless Controller", "type": 4, "key": "<32 hex digits>"}],
 "networks": [{"ssid": "Home", "psk": "correct horse"}]}
```

A keymap is `/usr/share/psboot/keymaps/<name>` from the initramfs or a plugin, never a disk's other files; its format
is in `crates/tools/psboot-build/sets/keymap/set`.
