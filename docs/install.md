# Install

To try it, unpack `psboot-x86_64.zip` of the newest release onto a FAT USB drive (arm64: `psboot-aarch64.zip`, with
`BOOTAA64.EFI`), and hold Space at the start for its menu. Next to another boot loader, from Linux, the `.efi` in it
installs itself:

```sh
curl -LO https://github.com/psboot-dev/psboot/releases/latest/download/psboot-x86_64.zip
curl -LO https://github.com/psboot-dev/psboot/releases/latest/download/SHA256SUMS
sha256sum --ignore-missing -c SHA256SUMS
unzip psboot-x86_64.zip -d psboot
sudo sh psboot/EFI/BOOT/BOOTX64.EFI install
```

As a shell script it puts `psbootctl` in `/usr/local/bin` (a user's: `~/.local/bin`; `PSBOOTCTL_DIR=` elsewhere; it
takes `gzip`) and runs it, which puts psboot on the ESP as `EFI/psboot/psboot.efi`, first in the firmware's boot order,
and its Linux as `psboot/linux-<arch>.efi` (`--no-linux`: not, for a small psboot [without what needs
it](systemd-boot.md#without-psboots-linux)); without EFI variables or under U-Boot as `EFI/BOOT/BOOTX64.EFI`. A BIOS PC
needs more: [platforms' `pc/`](https://github.com/psboot-dev/platforms/tree/HEAD/pc). [Plugins](plugins.md) come with
`--plugins <file or directory>`: Wi-Fi's above with `--plugins psboot/psboot/plugins/psboot-x86_64-wifi.psb`. `psbootctl
--help` lists the rest. It does not make `loader/entries` and `loader/entries.srel`, by which `kernel-install` knows to
write BLS entries: on an ESP without them, `layout=bls` in `/etc/kernel/install.conf`.

Without Linux: copy the `.efi` to `EFI/psboot/psboot.efi` and the zip's `psboot/` to the top of the ESP, and add a boot
option for the file in the firmware's setup; the zip's `EFI/BOOT` would replace another loader's.

## From a package

Fedora and EL 9 and 10, x86_64 and arm64, from [COPR](https://copr.fedorainfracloud.org/coprs/eseiker/psboot/):

```sh
sudo dnf copr enable eseiker/psboot
sudo dnf install psboot
sudo psbootctl install --plugins /usr/lib/psboot/psboot-$(uname -m)-wifi.psb # without --plugins: no Wi-Fi in psboot
sudo systemctl enable psboot-update.service
```

With any plugin on the ESP the menu is psboot's Linux's, which comes later than psboot-stub's.

`psboot` is `psbootctl`, `psboot-build` and the units of [`crates/tools/psbootctl/rootfs/`](../crates/tools/psbootctl/rootfs/),
disabled; it brings `psboot-images`, the release's files in `/usr/lib/psboot`, unsigned. Nothing is on the ESP until
`psbootctl install`, which takes `/usr/lib/psboot/psboot.efi`; psboot-update.service, once enabled, copies a newer
package's files to the ESP psboot is installed on at the next start. [`packaging/rpm/`](../packaging/rpm/) makes the
RPMs, by COPR too ([`.copr/Makefile`](../.copr/Makefile)). Other distributions have no package yet: the `.efi` above
installs itself there.

## Updates

`psbootctl --graceful update <psboot.efi>` works as `bootctl --graceful update` does in systemd-boot-update.service: an
OS image that ships psboot.efi runs it every boot, and it replaces the copies on the ESP only with a newer one (by the
UKI's `.psbver` section, else psboot-stub's version), never an older one after a rollback, and one with a `.psbmach`
section (the machine it is for) only with one for the same machine, and one signed for Secure Boot only with a signed
one. What lies beside it comes along: psboot's Linux (`psboot/linux-<arch>.efi`, but not where it was left out), a
platform's `psboot/uboot-shim`, each plugin (`*.psb`) that is on the ESP already (these also from the release's unpacked
zip it is in), and on an Apple Silicon Mac `m1n1/boot.bin`
([platforms](https://github.com/psboot-dev/platforms/tree/main/asahi)). The ESP is the one psboot was started from
(`LoaderDevicePartUUID`), unless that is on a USB drive or has no psboot, else the one that is mounted, else the one on
the disk of the system's root. Nothing is written without room for all of it, nor to a psboot.efi that another tool
keeps (`psboot/kept-by`: [platforms' `psboot-bios`](https://github.com/psboot-dev/platforms/tree/HEAD/pc)).

The way back: the files before stay beside the new ones as `psboot.efi.old` and `psboot/linux-<arch>.efi.old` where the
ESP has room. Copy each over the new one, from another system where psboot does not start, and `systemctl mask
psboot-update` before the system puts the newer one there again.

`bootctl status` shows it under "Boot Loaders Listed in EFI Variables"; under "Available Boot Loaders on ESP", with
its version, only from `EFI/BOOT`.

## The menu

Under Secure Boot psboot boots only signed kernels, and with a TPM it measures what it boots as systemd-boot and
systemd-stub do; when a measurement fails, nothing sealed to those PCRs opens. A kernel enrolled by its hash (in `db` or
with MokManager) starts only from psboot-stub, without a menu or from its own: psboot's Linux needs a signature.

A file system without BLS entries is offered too:

- one with a `limine.conf`: its `linux` and `efi` entries whose files are on the same partition, snapshots among them,
  by the ids Limine gives them, in lower case (`arch-linux.linux`). A unified kernel image gets its `cmdline`. The hashes
  after its paths are not checked: under Secure Boot the signatures are. Remove the file with Limine
- its `limine` and, on x86_64, `multiboot1` and `multiboot2` entries, where the Limine beside it is 12 or later (in
  `EFI/limine` or `EFI/BOOT`, as `limine_x64.efi` or `BOOTX64.EFI`): psboot starts that Limine, on a UEFI PC, which boots
  the entry without its menu. Xen does not start so with UEFI: give it an entry file with `efi /xen.efi`, and a `xen.cfg`
- one without unified kernel images either: the Linux entries of its `grub.cfg`, else the kernels in its `/boot` beside
  their initrds (`auto-linux-<kernel file>`, the same kernel again `…@2`)

Entries that boot one system, its root the same, are one in the menu: its images to go back to and its other kernels.
It boots the one that is the default, else the first; `m`, R1 on a pad or, where the entries are one row, down opens
the others. Where `bootctl set-default`, loader.conf and `psboot.entry=` name none, the default is `limine.conf`'s
`default_entry` (`remember_last_entry` does not count: `default @saved` in loader.conf is psboot's) or GRUB's: what its
`grub.cfg` sets, mostly what `grubby --set-default` or `grub2-set-default` saved; one it sets under a condition
(greenboot's rollback) does not count. For one boot use `systemctl reboot --boot-loader-entry=` or
`psbootctl once psboot.entry=`: `grub-reboot` does not count. Systems in subvolumes or ostree
stateroots of their own on one partition stay apart.

For who comes from GRUB:

- Fedora's GRUB shows its menu after a start of the system that failed. psboot does not: hold Space for an older kernel.
- psboot reads `grubenv` and never writes it. With `GRUB_SAVEDEFAULT=true` the default stays the entry GRUB booted last:
  `default @saved` in loader.conf is psboot's form of it, and `sudo grub2-editenv - unset saved_entry` (Debian:
  `grub-editenv`) takes the old one away.
- greenboot's countdown, which GRUB counts in `grubenv`, never ends, so a system that fails its checks restarts for ever:
  `sudo systemctl mask greenboot-healthcheck.service`, and count boots by the entry's name (`+3`) with
  [`psbootctl health`](options.md).

In the menu `e` edits an entry for one boot and `c` opens a command line (`help`); under Secure Boot there is no
editor, command line or shell. systemd-boot's keys work too (`h` lists them): `d`/`D` keep the entry as the default and `t`/`T` the
countdown in EFI variables.

## What psboot writes

To a disk, apart from its installer, psboot writes only these, and nothing to a hibernated system's but its FAT ones:

- `psboot/config`, on `save` and when something is picked in [Settings](options.md#settings)
- boot counters: an entry's, in its file name
- `loader/random-seed`
- `psboot/ubootefi.var` of the root it boots by default, where U-Boot's UEFI runs the machine (`psboot.uefi=0`: not):
  the one-shot values it took from it are taken out, so that a boot that dies does not repeat them. What it boots saves
  the variables there at shutdown, from another drive or an ISO file too: nothing is left on that drive.
  Where that root is in LUKS or LVM and what boots does not open it, they are not saved
- `psboot/cache/icons/` on the ESP, where a PC's own UEFI runs it: the systems' logos, for psboot-stub's menu,
  which may not read their roots: `psbootctl install` and `update` keep that of the system they run on, the menu of
  psboot's Linux those it finds, of an unlocked volume too, but none of a USB drive it was not started from. 32 at most.
  It may be deleted: they make it again
