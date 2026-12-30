# Options

Options are read from its kernel command line, then `config` in its directory (the command line's `set`, `unset` and
`save` write it, and `psbootctl config`; a `#` starts a comment, which they do not keep), then the EFI variable
`PsbootOptionsOneShot`, removed once read (without EFI variables there is none); later ones win. Other words are
kernel arguments for every entry it boots, by design: its own command line's too (a loader's `cmdline.txt`, say), and
under Secure Boot only those; a signed UKI with a command line of its own takes none then, as with systemd-stub. Under
Secure Boot psboot-stub puts `lockdown=integrity` first on psboot's own kernel command line, and on an arm64 machine
whose CPUs wait on a spin table it adds `nr_cpus=1`; those words are not passed on, but the same words of your own are
(when the firmware cannot store which words it added, they are passed on too). Its directory is one, as GRUB's prefix:
`psboot/` at the top of the partition `psboot.efi` was started from, wherever on it the `.efi` is (`psboot.dir=` names
another); psboot reads its config, plugins, themes, `connection.json` and `authorized_keys` only there. Options for
the next boot only, from Linux:

```sh
sudo psbootctl once psboot.entry=fedora.conf quiet
```

The menu waits as long as `psboot.menu=`, then `bootctl set-timeout`, then loader.conf's `timeout` says. When
none does, or the last two say 0 (`menu-hidden`), there is no menu, as in systemd-boot, unless:

- a key is held as psboot starts (on a serial console, one typed before) or as psboot-stub starts it from the
  firmware, which has the keyboard sooner than Linux on some machines. Hold Space: where psboot-stub starts the OS
  itself (`psboot.direct`) it sees Shift, Ctrl or Alt alone only on firmware that tells their state. Without a key:
  `sudo bootctl set-timeout-oneshot 10` or `sudo psbootctl once psboot.menu=10`. A key that comes only while the
  entry loads brings the menu of psboot's Linux where the machine has a TPM, as the entry is measured by then
- a game pad's button is held (not its d-pad or stick). Where psboot-stub starts the OS itself it sees one of the first
  16 buttons of a USB pad or joystick (HID, or an Xbox 360 pad with its cable) that the firmware has set up; any other
  pad, over Bluetooth or a receiver of Xbox pads or an Xbox One's or later, needs `psboot.direct=0` or a timeout. A
  joystick's switch that stays on counts as held
- no root is found, or an entry did not start. Without a screen or a serial console the first root with entries boots,
  unless `psboot.root=` names another

loader.conf as systemd-boot reads it, with the keys in `loader/keys/` beside it, from the ESP psboot was started from;
where that has neither, from the root the menu starts on. Only the keys on that ESP are enrolled by themselves
(`secure-boot-enroll`), by psboot-stub; the others from the menu:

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
`systemctl reboot --boot-loader-entry=`; the last three only for one boot. [Other boot
loaders](systemd-boot.md#other-boot-loaders) have ids too. On a Mac `auto-osx` is there only with the plugin `apple`:
without it the default is as if none was named.

| Option | |
|---|---|
| `psboot.root=` | the root to boot: `LABEL=`, `UUID=`, `PARTUUID=`, a node, or `net`; not found, nothing boots by itself. Without it: the first root by its partition type, on the disk psboot was started from, then removable and USB disks, then the rest |
| `psboot.dir=` | its directory: `<file system>` for `psboot/` at its top, `<file system>:<directory>` for that directory (`UUID=` for one whose label has a `:`); else the EFI variables name the partition; psboot-stub, as the boot loader, adds `psboot.dir=PARTUUID=<its partition>` for a Linux that cannot read those; kernel command line only |
| `psboot.open=` | what the menu of psboot-stub leaves to psboot's Linux, which it adds: `advanced`, `boot:<partition's GUID>/<entry>` and the like; kernel command line only |
| `psboot.entry=` | the entry to boot, by its file name, not its place in the menu; or `auto-windows`. An entry asked for by name, by `bootctl`, `systemctl` and `loader.conf` too, is looked for on the root to boot, then on the other partitions of the disk psboot was started from, then on the other disks; only on the one `psboot.root=` names where that is given |
| `psboot.menu=` | seconds the menu waits, or `menu-force` (no countdown) or `menu-hidden` (a key held shows it), as in loader.conf; 0 or `menu-disabled` for no menu, whatever is held |
| `psboot.wait=` | seconds to wait for the root (30); with a menu to show, it comes once the devices settled (no device came or went and no driver loaded for a second, 3 s at most) and the root is looked for behind it: one that comes before anything is pressed there is the one to boot, as if found in time. A root without entries does once the devices settled, else after 5 s |
| `psboot.shell` | a shell on the console; not under Secure Boot |
| `psboot.theme=` | the theme `themes/<name>/` in its directory: psboot's own (`theme.toml`) or a BURG theme (`theme`), see [themes.md](themes.md); this repository's `themes/` has `classic` and `light`, the release has none |
| `psboot.text_theme=` | text mode's look: `systemd-boot` (default) or `grub`, as GRUB 2's; [when there is text mode](themes.md#text-mode) |
| `psboot.ui=` | `text` (text mode), `kms` or `fb` (KMS comes first where fb0 is simpledrm's or another firmware framebuffer's) |
| `psboot.rotate=` | `0`, `90`, `180` or `270`: the menu turned clockwise. Without it Linux knows how a handheld's panel is turned and the firmware does not: on a screen higher than wide the menu is that of psboot's Linux |
| `psboot.keymap=` | keyboard layout: `us` (default); `de`, `fr`, `gb`, `es`, `it`, `dvorak` from the `keymap` plugin |
| `psboot.url=` | a list of BLS entry files for network boot (without it, PXE) |
| `psboot.handoff=vsock:<port>` | a host boots the entry (psboot in a browser) |
| `psboot.remote=1` | an SSH server on the network into the command line's shell (the `remote` plugin): `ssh root@<address>` with a key in `authorized_keys` in its directory, no password; its host key is made in memory at each start, its fingerprint under Settings' Remote shell; every start then goes through psboot's Linux; not under Secure Boot or with `editor no` |
| `psboot.uefi=0` | U-Boot's EFI variables are neither restored nor saved (`psboot/ubootefi.var`) |
| `psboot.uefi.entry=` | the entry for this boot, as `psboot.entry=`, on `uboot-shim`'s command line: it sets LoaderEntryOneShot |
| `psboot.quiet=0` | its messages on the console and drivers' as the kernel's `loglevel` has them, and over the boot logo (`psboot.logo_log`) all of both. By default they are only in the kernel's log, so the boot logo stays alone until the menu and after it to the kexec; on the console again for a shell or a failure; kernel command line only |
| `psboot.logo_log=0` | no log over the boot logo, and the console as the kernel left it: by default, from psboot's start, the firmware's logo (psboot's, where uboot-shim drew it, when the BGRT is uboot-shim's word psboot for the next OS) stays as the background, scaled to the screen (without one the platform's, psboot-build's `logo` set, else black), the log (`psboot.quiet`; `psboot.logo_log=errors`: the kernel's errors even when quiet) drawn over it from the top left, until the menu, a shell or a failure has the screen; once the menu or a dialog is done, the log has the screen again, so a picture stays to the kexec, the icon of an entry picked in the menu in the logo's place on black when it has one; kernel command line only |
| `psboot.screen_top_offset=` | rows of the panel above the screen psboot is given, in decimal or `0x` hexadecimal, where the firmware left them out of it but drew its logo in the middle of the whole panel: the platform's logo and an entry's icon go where the firmware's logo was. (a notch). Without it, 0; kernel command line only |
| `psboot.count=always` | count boots (`+3`, systemd-boot's boot counting) without EFI variables too |
| `psboot.kexec_device_timeout=` | seconds the kexec waits at most for devices that are still coming (3), as a device half set up then (a USB-C port and the adapter behind it, a Mac's built-in keyboard) may not come up in the next kernel; 0 for no wait. The wait ends once no device came or went and no driver loaded for 0.3 s, or for 1 s where psboot drives the USB-C ports itself, on a machine without a UEFI of its own (a Mac, a PS5, a board) and when this option is set |
| `psboot.disk_first=0` | every device's driver from psboot's start. By default (psboot-stub adds `psboot.disk_first=1`, or `=nvme` when psboot is on an NVMe disk, whose drivers then load before the other disks') a boot without a menu loads the disks' drivers alone and leaves every other device as the firmware had it, when the firmware (not U-Boot) has a keyboard and saw no key, no timeout asks for the menu, and psboot is on an NVMe, SATA or SCSI disk; the others' load when a menu, the network, a shell or a root that is not on that disk needs them |
| `psboot.direct=0` | psboot's Linux for every boot. By default psboot-stub shows the menu and starts the OS itself, as systemd-boot does, without it, where the entry (a kernel and initrds, a UKI, an EFI program) is on a partition with FAT, ext4, btrfs or xfs, without a menu one of psboot's disk ([which](systemd-boot.md#without-psboots-linux)). U-Boot, no keyboard to ask for the menu with, a plugin that does not say a boot without a menu does without it ([plugins](plugins.md)) or a kernel bundle in psboot's directory, options of psboot's that ask for more, another disk's entry, Windows: psboot's Linux boots as ever, and its log says why. In `psboot/config` or on the kernel command line; [differences](systemd-boot.md#without-psboots-linux), also in what a TPM measures. An entry picked in the menu of psboot's Linux, asked for once or shown for a game pad or a drive that psboot-stub leaves to it, is started after a restart when the TPM opens a LUKS2 volume by PCR 4, 9 or 12 (7 under Secure Boot), so that they stay the same; where other boots through psboot's Linux must open a disk bound to one of them too, it needs `psboot.direct=0`, under Secure Boot perhaps also one bound to PCR 7 |
| `psboot.mkdir=` | `/nix`, or several with commas between: directories at the top of the entry's root, made at each boot where missing. For a root nothing can write to, as a bootc system's: psboot adds a unit to the entry's initramfs, which must start systemd, and the root stays read-only, the directory too, for a mount to go on. Not an ostree root without composefs, nor a read-only btrfs subvolume (openSUSE MicroOS). In the entry's own `options` for that system alone, where bootc keeps it over updates (`sudo rpm-ostree kargs --append=psboot.mkdir=/nix`): psboot-stub adds it too where it starts the OS itself, but not to a UKI, which then takes psboot's Linux. psboot's own is for every entry, and takes every boot through psboot's Linux. Another boot loader makes no directory, so a mount on one needs `nofail` in fstab; an image of your own has it from `RUN mkdir /nix` |

`shell`, `remote`, `uefi`, `quiet` and `logo_log` are on alone or with `1`, `yes`, `true` or `on`, and off with `0`,
`no`, `false` or `off`. `psbootctl config set` and `unset` take psboot's own options without `psboot.` too, as the menu's
command line does (`wait=5`) with a plugin's as well, and refuse the kernel command line's own.

With `psboot.count=always`, an entry whose boot psboot counts gets `psboot.counted=<file system UUID>:<path>`: the
entry file as renamed, its path from the top of the file system (a btrfs one's top level), for the system to rename
it once it is up, as systemd-bless-boot does with LoaderBootCountPath. Without EFI variables nothing else tells it, so psboot counts
only with `psboot.count=always`, and not a signed UKI whose own command line takes no argument. An entry out of
tries is shown "(failed)" and sorted last.

`psbootctl bless good|bad|status` does for `psboot.counted=` what systemd-bless-boot does, and `psbootctl health` runs
the programs in `/usr/lib/psboot/health.d` and `/etc/psboot/health.d` (`/etc`'s in place of one of the same name, each
within 90 s); one that fails keeps `boot-complete.target`, and so the bless, from happening. An OS image copies
[`crates/tools/psbootctl/rootfs/`](../crates/tools/psbootctl/rootfs/) to its `/`: `psboot-health.service` before
`boot-complete.target`, `psboot-bless.service` after it, and `psboot-update.service`, which runs
`psbootctl --graceful update` with `/usr/lib/psboot/psboot.efi` (and what lies beside it) at every boot; they
run `/usr/bin/psbootctl`. Two drop-ins take the default dependencies from Ubuntu's `grub2-common.service` and
`grub-initrd-fallback.service`, which wait for `boot-complete.target` as part of `multi-user.target` and would be dropped
from every boot as a cycle with `psboot-health.service`.

A UKI it boots gets what systemd-stub would give it: its microcode first in the initrd; on arm64 its `.dtbauto` for
the machine (by the compatible of the DeviceTree psboot's kernel has, else by hardware ID through its `.hwids`), else
its `.dtb`; the credentials, extensions and addons (`*.addon.efi`, under Secure Boot only signed ones) beside it and
in its partition's `loader/`; the SMBIOS command line; and its PCR signature and public key, os-release and profile in
`/.extra`.

## Settings

Advanced's Settings in the menu keeps what is picked where other tools find it:

| Setting | Kept in |
|---|---|
| Boot menu, how long it waits | LoaderConfigTimeout, as `bootctl set-timeout`; `psboot.menu=` without EFI variables or where the kernel command line has it |
| Default system | LoaderEntryDefault, as `bootctl set-default`; `<machine ID>-*` where the entry is named so, for its next versions too; not there without EFI variables |
| Remote shell, Theme, Rotation, Keyboard layout | `psboot.remote=`, `psboot.theme=` ([themes.md](themes.md#text-mode)), `psboot.rotate=`, `psboot.keymap=` in `psboot/config`; the last three under Secure Boot or with `editor no` for this boot only |
