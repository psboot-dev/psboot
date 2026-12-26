# psboot

<p align="center"><img src=".github/logo-readme.svg" alt="" width="185"></p>

PSBoot is a Pluggable Substrate Bootloader: a Linux kernel and a small initramfs that find the BLS entries and
unified kernel images on every disk (LUKS and LVM included, all read-only), show a menu, and kexec the one picked.
Under Secure Boot it boots only signed kernels, and with a TPM it measures what it boots as systemd-boot and
systemd-stub do; when a measurement fails, nothing sealed to those PCRs opens. A file system without either is
offered too: the Linux entries of its `grub.cfg`, else the kernels in its `/boot` beside their initrds
(`auto-linux-<kernel file>`, the same kernel again `…@2`).

It aims to be compatible with systemd-boot: it boots what systemd-boot would, reads `loader.conf`, takes its keys,
keeps the Boot Loader Interface for `bootctl` and `systemctl`, loads its drivers (`EFI/systemd/drivers/`), and
gives a UKI what systemd-stub would. Where it does otherwise without this file saying so, that is a bug. This file
says so of these:

- an EFI program that is not Linux (an entry's `efi`, `auto-efi-shell`, `auto-efi-default`, `auto-osx`) starts
  after a restart, which only real UEFI firmware can do
- Windows always starts after a restart, as if `reboot-for-bitlocker` were `yes`
- `console-mode` is set at every boot, not only when the menu shows
- `beep` is silent under Secure Boot
- `r` and `R` change no resolution, as the menu keeps the mode the kernel got
- `LoaderTimeExecUSec`, set from Linux when the entry's kernel starts, is there only under uboot-shim, where the
  times count from the shim's start; on real UEFI it would be a write to NVRAM at every boot, and the loader time
  `systemd-analyze` shows there, from an ACPI FPDT, ends when psboot's kernel starts
- `LoaderTimeMenuUSec`, read by nothing, is not set
- `LoaderEntries`, `LoaderEntrySelected` and `LoaderBootCountPath`, which systemd-boot sets for one boot, are set
  from Linux and stay until psboot sets them again or another loader starts psboot-stub, so a boot without psboot
  sees an earlier one's
- a UKI's `.dtbauto` is chosen by the DeviceTree psboot's kernel has, and a panel in its hardware IDs is the one
  Linux finds connected, not the firmware's EDID; psboot's own UKI's `.dtbauto` is chosen by the DeviceTree alone
- an entry's `$name`s, which GRUB fills in and systemd-boot keeps as they are (Fedora's `$tuned_initrd`), are
  filled in from the `grub2/grubenv` of its file system, as GRUB does: one it does not set is empty
- `loader/random-seed` is made on a boot partition with a `loader` directory and no seed, which systemd-boot leaves
  to `bootctl`, so that every boot after the first has a seed
- psboot-stub does not know confidential VMs (SEV, TDX), where systemd-stub takes no command line from the host for a UKI
  that has none: use systemd-stub there
- under psboot's U-Boot only the ACPI block of the platform is runtime memory

To a disk, apart from its installer, psboot writes only these, and nothing to a hibernated system's but its FAT ones:

- `psboot/config`, on `save` and when a theme is picked
- boot counters: an entry's, in its file name, and a kernel bundle's `tries`
- `loader/random-seed`
- `psboot/ubootefi.var` of the root it boots by default, where U-Boot's UEFI runs the machine (`psboot.uefi=0`: not):
  the one-shot values it took from it are taken out, so that a boot that dies does not repeat them

## Files

The [newest release](https://github.com/psboot-dev/psboot/releases/latest), the
[nightly release](https://github.com/psboot-dev/psboot/releases/tag/nightly), built from each push to main (their
sha256s in `SHA256SUMS`, which the nightly release replaces after its files: a file that does not match it is newer),
and `ghcr.io/psboot-dev/psboot:latest`, also tagged with the commit's first 12 digits (`podman artifact pull`; a pull
request's from this repository: its head commit's, and `pr-<n>`), hold, for x86_64 and arm64, unsigned:

| File | |
|---|---|
| `psboot-<arch>.zip` | what an ESP needs, to unpack at its top (the release only): the `.efi` as `EFI/BOOT/BOOT<X64\|AA64>.EFI`, the plugins that are not in it in `psboot/plugins/`, `psboot/uboot-shim`, `psboot/LICENSES` |
| `psboot-<arch>.efi` | a unified kernel image, for UEFI; its command line `quiet loglevel=3` (which psboot does not pass on to what it boots), so the screen stays the firmware's until psboot draws on it |
| `psboot-<arch>.linux`, `.initrd` | for what starts a kernel itself (SYSLINUX, U-Boot's extlinux.conf) |
| `psboot-<arch>-minimal.efi`, `-minimal.initrd` | disks, USB, input and file systems only |
| `psboot-<arch>-<name>.psb` | plugins (below) |
| `psbootctl-<arch>` | installs and manages psboot from Linux (below); each `.efi` has it too |
| `LICENSES` | what the files carry, a line each with its version, licence and source, then the licence texts (below) |
| `psboot-build-<arch>`, `psboot-stub-<arch>.efi`, `psboot-https-<arch>.so`, `psboot-live-<arch>` | static psboot-build, the UKIs' stub, the https plugin's program (`PSBOOT_HTTPS`) and the live /init (`PSBOOT_LIVE`, the live set's), for platform repositories (ghcr.io only) |
| `psboot-install-<arch>` | static psboot-install, psboot's own installer, which puts a system in a drive's free space (`PSBOOT_INSTALLER`, the install set's, beside the platform's config, `PSBOOT_INSTALLER_CONF`), for platform repositories (ghcr.io only) |
| `psboot-rootfs.tar` | the units an OS image unpacks at its `/` ([`crates/tools/psbootctl/rootfs/`](crates/tools/psbootctl/rootfs/); ghcr.io only) |

A release is tagged `v<version>`, and its [release page](https://github.com/psboot-dev/psboot/releases) has the
nightly release's files. A build between releases has the version `<release>+<time>g<hash>` (its commit's),
which `psbootctl update` takes as newer than that release and older than the next. Before a release come
`v<version>-pre.<n>` and `v<version>-rc.<n>`, prereleases there; psboot writes them with a `~` for the `-`
(`0.2.0~pre.0`), which is older than the release.

[`packaging/rpm/`](packaging/rpm/) makes RPMs, by COPR too ([`.copr/Makefile`](.copr/Makefile)): `psboot` is
`psbootctl`, `psboot-build` and the units of `crates/tools/psbootctl/rootfs/`, disabled; `psboot-images` is the
release's files in `/usr/lib/psboot`, unsigned, which psboot-update.service, once enabled, copies to the ESP psboot
is installed on.

## Install

To try it, unpack `psboot-x86_64.zip` of the newest release onto a FAT USB drive, or copy `psboot-x86_64.efi` there
as `EFI/BOOT/BOOTX64.EFI` (arm64: `BOOTAA64.EFI`). Next to another boot loader, from Linux, the `.efi` installs itself:

```sh
curl -LO https://github.com/psboot-dev/psboot/releases/latest/download/psboot-x86_64.efi
curl -LO https://github.com/psboot-dev/psboot/releases/latest/download/SHA256SUMS
sha256sum --ignore-missing -c SHA256SUMS
sudo sh psboot-x86_64.efi install
```

As a shell script it puts `psbootctl` in `/usr/local/bin` (a user's: `~/.local/bin`; `PSBOOTCTL_DIR=` elsewhere; it
takes `gzip`) and runs it, which puts psboot on the ESP as `EFI/psboot/psboot.efi`, first in the firmware's boot
order; without EFI variables or under U-Boot as `EFI/BOOT/BOOTX64.EFI`. `psbootctl --help` lists the rest.
`psbootctl-<arch>` in the release is the same program.

`psbootctl --graceful update <psboot.efi>` works as `bootctl --graceful update` does in systemd-boot-update.service:
an OS image that ships psboot.efi runs it every boot, and it replaces the copies on the ESP only with a newer one (by
the UKI's `.psbver` section, else psboot-stub's version), never an older one after a rollback, and one with a
`.psbmach` section (the machine it is for) only with one for the same machine, and one signed for Secure Boot only
with a signed one; `psboot/uboot-shim` comes along from beside it, and so does each plugin (`*.psb`) that is on the ESP
already, from the file of the same name beside it. With a newer psboot a Mac's `m1n1/boot.bin` does too, from
`boot.bin` beside it, with the settings at its end (`display=`, `chosen.*=` and m1n1's others); one with a newer m1n1,
or whose parts are not all known, stays. The ESP is the one psboot was started from (`LoaderDevicePartUUID`), unless
that is on a USB drive or has no psboot, else the one that is mounted. Nothing is written without room for all of it.

The way back: the psboot.efi before stays beside the new one as `psboot.efi.old` where the ESP has room, a Mac's
boot.bin always as `m1n1/boot.bin.old`. Copy it over the new one, from another system where psboot does not start (a
Mac's macOS: `diskutil list`, `sudo diskutil mount <the ESP>`), and `systemctl mask psboot-update` before the system
puts the newer one there again. A kernel bundle's psboot goes on the ESP only once a system came up on that bundle.

`bootctl status` shows it under "Boot Loaders Listed in EFI Variables"; under "Available Boot Loaders on ESP", with
its version, only from `EFI/BOOT`.

Entries that boot one system, its root the same, are one in the menu: its images to go back to and its other kernels.
It boots the one that is the default, else the first; `m`, R1 on a pad or, where the entries are one row, down opens
the others. Systems in subvolumes or ostree stateroots of their own on one partition stay apart.

In the menu `e` edits an entry for one boot and `c` opens a command line (`help`); under Secure Boot there is no
editor, command line or shell. systemd-boot's keys work too (`h` lists them): `d`/`D` keep the entry as the default and `t`/`T` the
countdown in EFI variables.

## Options

Options are read from its kernel command line, then `config` in its directory (the command line's `set`, `unset`
and `save` write it, and `psbootctl config`), then the EFI variable `PsbootOptionsOneShot`, removed once read (without EFI variables
there is none); later ones win. Other words are kernel arguments for every entry it boots, by design: its own
command line's too (a loader's `cmdline.txt`, say), and under Secure Boot only those; a signed UKI with a command
line of its own takes none then, as with systemd-stub. Under Secure Boot psboot-stub adds `lockdown=integrity` to
psboot's own kernel command line when nothing there locks the kernel down, and on an arm64 machine whose CPUs wait on
a spin table it adds `nr_cpus=1`; those words are not passed on, but the same words of your own are (when the firmware
cannot store which words it added, they are passed on too). Its directory is one, as GRUB's prefix: `psboot/` at the
top of the partition `psboot.efi` was started from, wherever on it the `.efi` is (`psboot.dir=` names another);
psboot reads its config, plugins, themes, `connection.json` and `authorized_keys` only there. Options for the next
boot only, from Linux:

```sh
sudo psbootctl once psboot.entry=fedora.conf quiet
```

The menu waits as long as `psboot.menu=`, then `bootctl set-timeout`, then loader.conf's `timeout` says. When
none does, or the last two say 0 (`menu-hidden`), there is no menu, as in systemd-boot, unless:

- a key is held as psboot starts (on a serial console, one typed before) or as psboot-stub starts it from the
  firmware, which has the keyboard sooner than Linux on some machines
- no root is found, or an entry did not start

loader.conf as systemd-boot reads it, with the keys in `loader/keys/` beside it, from the ESP psboot was started from;
where that has neither, from the root the menu starts on:

- `preferred`, `default`, `editor`, `auto-entries`, `auto-firmware`, `auto-reboot`, `auto-poweroff`
- `beep`: a PC's speaker; not under Secure Boot
- `log-level`: below `info`, psboot's lines are in the kernel's log only; `debug` shows what it passed over
- `reboot-on-error`: without it `auto`, as in systemd-boot (a restart while a counted entry had tries left); `no`
  goes back to the menu
- `console-mode` (and `LoaderConfigConsoleMode` before it): set by psboot's stub, when the firmware started it,
  before the kernel takes the screen over; the menu shows it where the firmware's text modes differ in resolution
  and no graphics driver takes the screen

Windows, macOS, the firmware's setup, Restart and Shut down have systemd-boot's ids (`auto-windows`, `auto-osx`,
`auto-reboot-to-firmware-setup`, `auto-reboot`, `auto-poweroff`) for `bootctl` and
`systemctl reboot --boot-loader-entry=`; the last three only for one boot.

| Option | |
|---|---|
| `psboot.root=` | the root to boot: `LABEL=`, `UUID=`, `PARTUUID=`, a node, or `net`; not found, nothing boots by itself. Without it: the first root by its partition type, on the disk psboot was started from, then removable and USB disks, then the rest |
| `psboot.dir=` | its directory: `<file system>` for `psboot/` at its top, `<file system>:<directory>` for that directory (`UUID=` for one whose label has a `:`); else the EFI variables name the partition; psboot-stub, as the boot loader, adds `psboot.dir=PARTUUID=<its partition>` for a Linux that cannot read those; kernel command line only |
| `psboot.entry=` | the entry to boot, by its file name, not its place in the menu; or `auto-windows` |
| `psboot.menu=` | seconds the menu waits; 0 for no menu, whatever is held |
| `psboot.wait=` | seconds to wait for the root (30); with a menu to show, it comes once the devices settled (no device came or went and no driver loaded for a second, 3 s at most) and the root is looked for behind it: one that comes before anything is pressed there is the one to boot, as if found in time. A root without entries does once the devices settled, else after 5 s |
| `psboot.shell` | a shell on the console; not under Secure Boot |
| `psboot.theme=` | the theme `themes/<name>/` in its directory: psboot's own (`theme.toml`) or a BURG theme (`theme`), see Themes below; this repository's `themes/` has `classic` and `light`, the release has none |
| `psboot.ui=` | `text`, `kms` or `fb` (KMS comes first where fb0 is simpledrm's or another firmware framebuffer's) |
| `psboot.rotate=` | `0`, `90`, `180` or `270`: the menu turned clockwise |
| `psboot.keymap=` | keyboard layout: `us` (default); `de`, `fr`, `gb`, `es`, `it`, `dvorak` from the `keymap` plugin |
| `psboot.url=` | a list of BLS entry files for network boot (without it, PXE) |
| `psboot.handoff=vsock:<port>` | a host boots the entry (psboot in a browser) |
| `psboot.remote=1` | an SSH server on the network into the command line's shell (the `remote` plugin): `ssh root@<address>` with a key in `authorized_keys` in its directory, no password; its host key is made in memory at each start, its fingerprint under Settings' Remote shell; not under Secure Boot or with `editor no` |
| `psboot.uefi=0` | boot without U-Boot's UEFI |
| `psboot.uefi.entry=` | the entry for this boot, as `psboot.entry=`, on `uboot-shim`'s command line: it sets LoaderEntryOneShot |
| `psboot.quiet=0` | its messages on the console and drivers' as the kernel's `loglevel` has them, and over the boot logo (`psboot.logo_log`) all of both. By default they are only in the kernel's log, so the boot logo stays alone until the menu and after it to the kexec; on the console again for a shell or a failure; kernel command line only |
| `psboot.logo_log=0` | no log over the boot logo, and the console as the kernel left it: by default, from psboot's start, the firmware's logo (psboot's, where uboot-shim drew it, when the BGRT is uboot-shim's word psboot for the next OS) stays as the background, scaled to the screen (without one the platform's, psboot-build's `logo` set, else black), the log (`psboot.quiet`; `psboot.logo_log=errors`: the kernel's errors even when quiet) drawn over it from the top left, until the menu, a shell or a failure has the screen; once the menu or a dialog is done, the log has the screen again, so a picture stays to the kexec, the icon of an entry picked in the menu in the logo's place on black when it has one; kernel command line only |
| `psboot.screen_top_offset=` | rows of the panel above the screen psboot is given, in decimal or `0x` hexadecimal, where the firmware left them out of it but drew its logo in the middle of the whole panel: the platform's logo and an entry's icon go where the firmware's logo was. Without it, 0. psboot-asahi's U-Boot passes it for a Mac's notch; kernel command line only |
| `psboot.count=always` | count boots (`+3`, systemd-boot's boot counting) without EFI variables too |
| `psboot.kexec_device_timeout=` | seconds the kexec waits at most for devices that are still coming (3), as a device half set up then (a USB-C port and the adapter behind it, a Mac's built-in keyboard) may not come up in the next kernel; 0 for no wait |
| `psboot.kernel=` | `auto` (default): an entry whose image's kernel the machine does not run boots the kernel bundle in its /var ([Another kernel](#another-kernel)); `previous`: the same with the bundle before it, where one is kept; `bundle`: any entry with one; `entry`: never |

`shell`, `remote`, `uefi`, `quiet` and `logo_log` are on alone or with `1`, `yes`, `true` or `on`, and off with `0`,
`no`, `false` or `off`. `psbootctl config set` and `unset` take the options without `psboot.` too, as the menu's
command line does (`wait=5`), and refuse the kernel command line's own.

With `psboot.count=always`, an entry whose boot psboot counts gets `psboot.counted=<file system UUID>:<path>`: the
entry file as renamed, its path from the top of the file system (a btrfs one's top level), for the system to rename
it once it is up, as systemd-bless-boot does with LoaderBootCountPath. Without EFI variables nothing else tells it, so psboot counts
only with `psboot.count=always`, and not a signed UKI whose own command line takes no argument. An entry out of
tries is shown "(failed)" and sorted last.

`psbootctl bless good|bad|status` does for `psboot.counted=` what systemd-bless-boot does, and `psbootctl health` runs
the programs in `/usr/lib/psboot/health.d` and `/etc/psboot/health.d` (`/etc`'s in place of one of the same name, each
within 90 s); one that fails keeps `boot-complete.target`, and so the bless, from happening. An OS image copies
[`crates/tools/psbootctl/rootfs/`](crates/tools/psbootctl/rootfs/) to its `/`: `psboot-health.service` before
`boot-complete.target`, `psboot-bless.service` after it, and `psboot-update.service`, which runs
`psbootctl --graceful update` with `/usr/lib/psboot/psboot.efi` (and `uboot-shim` beside it) at every boot; they
run `/usr/bin/psbootctl`. Two drop-ins take the default dependencies from Ubuntu's `grub2-common.service` and
`grub-initrd-fallback.service`, which wait for `boot-complete.target` as part of `multi-user.target` and would be dropped
from every boot as a cycle with `psboot-health.service`.

A UKI it boots gets what systemd-stub would give it: its microcode first in the initrd; on arm64 its `.dtbauto` for
the machine (by the compatible of the DeviceTree psboot's kernel has, else by hardware ID through its `.hwids`), else
its `.dtb`; the credentials, extensions and addons (`*.addon.efi`, under Secure Boot only signed ones) beside it and
in its partition's `loader/`; the SMBIOS command line; and its PCR signature and public key, os-release and profile in
`/.extra`.

## Themes

A theme is a directory `themes/<name>/` in its directory, in psboot's own format (`theme.toml`, such as
[`themes/light/`](themes/light/) and [`themes/classic/`](themes/classic/)) or BURG's. Where themes go, how one is
picked, and every key, node and binding: [docs/themes.md](docs/themes.md).

## Plugins

`*.psb` files in its directory or one below it (`psboot/plugins/`) bring drivers, firmware, themes, programs or code
([docs/plugin-abi.md](docs/plugin-abi.md)); under Secure Boot an unsigned one brings only modules, features, themes,
icons, fonts and pads, the rest only when signed (`psboot-build sign`, RSA with SHA-256). With a TPM each one is
measured into PCR 12, also one that is then refused.

- `bt`: Bluetooth game pads
- `pad`: game pads' drivers and button profiles (`pads/<name>` in its directory adds one); a pad no profile fits goes
  by place with an Xbox pad's names, and a pad's left stick works as its d-pad
- `keymap`: keyboard layouts for `psboot.keymap=`
- `net`: network boot from `psboot.url=`, the DHCP boot file, or PXE; the network comes up only when asked for:
  `psboot.url=`, `psboot.root=net`, psboot itself started from the network, a PXE entry (`pxe-…`) to boot, Wi-Fi
  networks handed to psboot, "Boot from network" or Settings' wired network opened (before that its icon shows only
  the cable), or a download (an entry's `uki-url`, "Install from bootc", a container image); IPv4 only, and psboot does not renew
  a DHCP lease
- `wifi`: the same over Wi-Fi
- `remote`: dropbear for `psboot.remote=1`; files come and go through it as `ssh root@<address> cat <file> > <file>`
- `https`: `https://` URLs, checked against Mozilla's roots and `/etc/psboot/certs/*.pem`
- `files`: "Boot from file" in the Advanced menu, a file browser that boots a kernel, UKI, BLS entry file or ISO image
- `bootc`: a bootc container image from its registry, run in memory, its files labelled from its own SELinux policy
  (permissive by default; enforcing when picked); any other container image (no kernel of its own) runs on psboot's
  kernel, without kexec, with psboot's modules and firmware, its init or else its shell
- `windows`: Windows, WIMs, VHDs and installer ISOs, started by the firmware after a restart (real UEFI only);
  Windows by the boot option it made for itself where there is one (systemd-boot's `reboot-for-bitlocker`)
- `apple` (arm64): macOS and the other systems in an Apple Silicon Mac's boot picker, started by iBoot after a
  restart (asahi-bless's `--next`), when psboot came from m1n1; not psboot's own stub, which m1n1's
  `/chosen/apfs-preboot-uuid` names (aurora-silicon's m1n1 passes it on; Asahi's does not), else the small APFS
  container next to the ESP; last before a kexec, it unbinds the Mac's USB-C ports for the next kernel to start them
  anew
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

## Another kernel

A machine that needs its own kernel (a PS5, a Mac) can still boot an image as it comes, Fedora's or a plain bootc one:
the root's `/var/lib/psboot/kernel` has a kernel bundle, which psboot boots in place of the entry's kernel when that
kernel sets none of the bundle's `native` configuration symbols, with the entry's own initramfs and the bundle's
archive after it. The archive has the kernel's modules, its firmware and a unit that, before udev, copies them and the
bundle's run files to `/run`; in the OS the modules are bound over an image's `/usr/lib/modules`, firmware is looked up
there first (`firmware_class.path=`), and a timer runs `<updater> kernel` a few minutes after each boot and daily, which
fetches the bundle again when its artifact changed (`systemctl mask psboot-kernel-update.timer` turns it off). The
bundle the system runs on then stays as `kernel.previous`, whatever number of updates come before the next start: when
a new kernel does not start, "Previous kernel" among an entry's versions in the menu boots on that one, once, and
`psboot.kernel=previous` always.

psboot does so by itself after two boots on a new kernel that did not get to the OS's `default.target`: it counts them
in the bundle's `tries`, on the root's disk, and such a boot restarts on a panic (`panic=30`) and in place of dracut's
emergency shell. That one is then "Newest kernel" among the versions, and an update that brings another is tried
again.

A bundle that cannot be read, or has no room in memory, brings the menu back with the reason when the entry's own
kernel does not run on the machine or another was picked, and counts as a boot that failed; any other entry then boots
its own kernel.

The bind hides the image's own kernel folders while the OS runs: a tool that looks at the image's kernel there (kdump,
`dracut`, `rpm -V`) sees the bundle's. Modules a system extension has for the bundle's kernel (DKMS's, a kmod package's)
are used too. Nothing in the image changes, so the image updates and rolls back as it always does; the kernel is the
bundle's whatever deployment boots. With a TPM the bundle's kernel and the initramfs as it boots are measured into PCR
11, for a UKI too: what is sealed to that UKI does not open.

A distribution installed from its packages boots on a bundle too: `tests/classic.sh` boots Fedora 45, Debian 13, Ubuntu
24.04 and 26.04, Arch, openSUSE Tumbleweed and AlmaLinux 10 so. `psbootctl setup [ROOT]`, from the platform's
psboot.efi (`sh psboot.efi setup /mnt`), puts the bundle there and turns its daily update on with it; run in
the system itself, it also runs the platform's `hook` ([docs/contracts.md](docs/contracts.md)). The modules are
bound beside the distribution's own there, whose package manager goes on updating its kernels: psboot boots the bundle
in their place, with their initramfs. Its initramfs must start systemd (dracut's; mkinitcpio's with the `systemd` hook,
Arch's default) or be initramfs-tools' with busybox (Debian's and Ubuntu's default); `psbootctl setup`
refuses others it knows. `/var` may be a btrfs subvolume or a file system of its own that `/etc/fstab` names, but not
in LUKS when `/boot` is not: psboot then opens nothing, and boots the entry's kernel. "Previous kernel" is in the menu
only where `/var` is with the root psboot lists; the return after two failed starts works everywhere.

A live image, and what its own installer puts on a disk, has no bundle yet: psboot boots both on the one in `kernel/` in
its own directory (`psboot/` on its ESP), when there is one. `psboot-install kernel --to <that directory>` puts the
platform's there, its signature checked as for a root; psboot itself checks none, as for any bundle, and under Secure
Boot takes nothing from there. The bundle's timer then gives the installed system its own in its /var, and psboot boots
that from the next start, or its own directory's again once that one failed twice; `psbootctl setup` in that system does
it at once. A live image's kernel is taken as one the
machine does not run (`psboot.kernel=entry` boots it all the same).

The bundle also brings what an image not made for psboot lacks: conditions that skip bootupd's and greenboot's GRUB
units where there is no `/boot/grub2/grubenv`; a first user, asked for on the console, where nobody can log in and the
image has no setup of its own (`systemd.firstboot=no` turns that off); with `PSBOOT_BUNDLE_PSBOOTCTL=`, psbootctl in
`/run/psboot-kernel/bin` and its units, so that boot counting (`psboot.counted=`) works; and with `PSBOOT_BUNDLE_EFI=`,
psboot itself, for installs and updates of the ESP. `PSBOOT_BUNDLE_RUN=` puts a platform's own units, udev rules and, in
`psboot-kernel/bin`, programs beside them.

What the machine wants and is not the kernel's (a Mac's speakers need a daemon) is the platform's own affair: a program
`hook` among `PSBOOT_BUNDLE_FILES=`, which an install runs for the new root once the bundle is in it, and
`psbootctl setup` for the system it runs in, as `sudo /var/lib/psboot/kernel/hook setup /` does (docs/contracts.md,
"Kernel bundle"). psboot-asahi's has packages added in a layer over the image.

`psboot-build bundle <modules> <out>` makes one (`psboot-build` says what it takes): `vmlinuz`, `bundle.img`, `cmdline`
(arguments the entry gets where it names no such key), `release`, `native`, and `esp`, files of the ESP psboot was
started from to unpack after the archive (a Mac's `vendorfw/firmware.cpio`), `units`, and with `PSBOOT_BUNDLE_EFI=`
`psboot.efi` and `uboot-shim`. A platform pushes them as an OCI artifact, a layer a file by its
`org.opencontainers.image.title`; `psboot-install kernel [ROOT]` puts that in a root's /var, and an install puts it in
the new root's when the image needs it and the installer's config names it with `kernel=` (a platform's own installer:
`Platform::kernel_bundle`). With its `native` symbols beside it (`native=`), an install without the network knows an
image's kernel the machine runs; without them, such an install stops before it writes anything. `psboot-install store`
keeps the bundle beside an image that needs it, in the image
store's `psboot/images/kernel-<12 hex digits of its digest>`, where an install takes it from first.

A platform's workflow can sign its bundle with cosign, without a key (`PSBOOT_BUNDLE_IMAGE=` and
`PSBOOT_BUNDLE_SIGNER=` of `psboot-build bundle`, `signer=` of the config; [docs/contracts.md](docs/contracts.md) has
the files): psboot-install then takes nothing else under that name, and nothing signed before the bundle there. `psboot-install signed` checks one before it is pushed.

## Without UEFI, in a browser

`uefi/build.sh` builds `uboot-shim`, U-Boot behind a Linux kernel's header, which starts its initrd `psboot.efi`
through UEFI: on a BIOS PC (`psboot-build bios <disk> <uboot-shim>`), a board whose firmware boots a kernel (a
Raspberry Pi, untested: `kernel=psboot/uboot-shim`, `initramfs psboot.efi followkernel`), or with a machine's own
crate (`SHIM=`), which may draw psboot's logo (`crates/lib/psboot-logo`) and, where the firmware has no BGRT, add one
with the word psboot (`uboot_shim::bgrt`, its OEM ID psboot), which the next OS's Plymouth shows.
The release's archives have it as `psboot/uboot-shim`; a root's own `psboot/uboot-shim` is used only where there is no
UEFI firmware: under a PC's UEFI the entry boots as it is.
Apple Silicon Macs start psboot through m1n1 and Asahi's U-Boot: [psboot-asahi](https://github.com/psboot-dev/psboot-asahi)
builds both and an installer.

In a browser psboot runs in [unkernel](https://github.com/pithings/unkernel) and hands the entry to the page
(`web/`, on this repository's GitHub Pages: [psboot.dev/try](https://psboot.dev/try/); [psboot.dev](https://psboot.dev) itself is `web/home.html`) with `psboot.handoff=`. Only that build has
the cargo feature `handoff`.

## Build

```sh
bash build/kernel.sh work/kernel
sh build/rust.sh x86_64
cargo run -p psboot-build -- target/x86_64-unknown-linux-musl/release/psboot work/kernel out
```

`build/psboot.sh x86_64 work/kernel out` builds what the release has, with the plugins' programs, as CI does
(its inputs at its top). `build/install.sh x86_64` builds psboot-install; the C in its TLS needs musl-gcc (Debian's
and Ubuntu's `musl-tools`). `build/runtime.sh` builds the runtime an installer makes a root in (`build/runtime`, with
the install method, `crates/install/psboot-method`) and the partitioning tool "Partition" runs (`build/partitioner`).
The installers name both by digest (`crates/lib/psboot-images/src/pins`), and `.github/workflows/installer-bump.yml`
keeps them current; `PSBOOT_INSTALL_RUNTIME=` and `PSBOOT_INSTALL_PARTITIONER=` name others at build time.

`psboot-build` without arguments prints its usage. What the initramfs and each plugin hold is a set in
`crates/tools/psboot-build/sets`: `<name>/files/` goes in as it is, with its modes (a `files/init` in the initramfs
replaces psboot's), and `<name>/set` lists its modules and programs (`Set::parse` in psboot-build).

`crates/loader/psboot`'s cargo features `bootc`, `bt`, `commands`, `handoff`, `install`, `live`, `luks`, `lvm`, `net`,
`plugins`, `remote`, `svg`, `uefi` and `wifi` are its built-in plugins. `install` is "Install from bootc" and
"Partition" in the Advanced menu, for a platform whose psboot build hands over an installer
(`psboot::install::Installer`, psboot-ps5's ps5-install). `live` is its "Try without installing", or "Try Linux" in
the Advanced menu without an installer: an image in an image store with the live files `store --live` made beside it,
its root read from the drive by the live /init (the bootc set's, or the live set's alone); when the live /init fails,
it says why and restarts the machine after 30 seconds, or stays on the message with `psboot.debug` on its kernel's
command line. With an installer that has a store command, both save images in `psboot/images/` on a USB drive's FAT or
exFAT partition picked in the menu, after a screen that says so: "Download to a USB drive" an image from the network,
"Try without installing" a stored image's live files or an image from the network with them, then boots it.
The images it offers by name are those of `crates/lib/psboot-images/src/known`, or `image=REFERENCE NAME` lines in
psboot-install's config (`etc/psboot/install.conf`); any other bootc image's reference can be typed. The config may
name `update=`, an https:// directory with psboot's ESP files and their `SHA256SUMS`: then "Update psboot" in Settings,
in the Advanced menu, downloads and checks the files that differ and, after a screen that lists them, puts them on the
partition psboot was started from, nothing else on it changed. What else the installer may write to a drive, each after
a screen that says what changes:

- "Install": a new partition in free space with nothing erased, or the whole drive or the partition picked erased;
  with some layouts the boot entries on psboot's ESP too.
- "Partition": the partitions changed in the partitioning tool, or a system psboot installed removed with its
  partition and boot entries.
- Before either, a partition table whose second copy is damaged written again from the whole one.

What psboot shares with the images repository, psboot-ps5 and psboot-asahi is in
[docs/contracts.md](docs/contracts.md): the image store, the method contract, the kernel bundle, the installer
protocol, `connection.json`, the sets, the build scripts' command lines, and the platform API (psboot's crates as
psboot-ps5 uses them, changed at a pin bump).

## Test

`tests/qemu.sh` boots psboot in QEMU and `web/test.mjs` in unkernel; CI runs the first on every pull request and the
second on those that change `web/`, `crates/`, `Cargo.toml`, `Cargo.lock` or CI itself.

## License

[Apache-2.0](LICENSE). The release's and ghcr.io's `LICENSES` names every component their files carry, with its
licence and source. The menu's font is [Inter](https://rsms.me/inter/) (`crates/loader/psboot-ui/fonts`, OFL-1.1), the
log's over the boot logo [Terminus Font](https://terminus-font.sourceforge.net/) (`crates/loader/psboot-ui/fonts/terminus`,
OFL-1.1). The keymap plugin's layouts type what [xkeyboard-config](https://gitlab.freedesktop.org/xkeyboard-config/xkeyboard-config)'s
symbols of the same name do; its notices are `crates/tools/psboot-build/keymaps.COPYING`. The release's files and the images on ghcr.io also carry Linux (GPL-2.0-only: kernel.org's release in
`kernel/version`, unmodified, with `kernel/<arch>.config`) and BusyBox (GPL-2.0, Ubuntu's source package); the
remote plugin Dropbear (MIT, parts BSD-2-Clause and public domain: its `LICENSE` at `build/versions`' commit).
unkernel's SDK is MIT and its kernel GPL-2.0. The logo's Tux is Larry Ewing's, drawn in vector by Garrett LeSage
([garrett/Tux](https://github.com/garrett/Tux), CC0) and flattened. The word psboot of uboot-shim's BGRT
(`crates/lib/psboot-logo/bgrt.svg`) is in Terminus Font Bold (OFL-1.1), psboot-ui's 10x18, its pixels as squares, "ps"
in the logo's amber. The Apple and Windows logos on macOS' and
Windows' icons (`crates/loader/psboot-ui/icons`) are [Simple Icons](https://simpleicons.org)' paths (CC0; Windows' from
12.0.0, the last that has it); they are Apple's and Microsoft's trademarks, there only to name what an entry starts.
