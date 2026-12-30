# psboot and systemd-boot

psboot aims to be compatible with systemd-boot: it boots what systemd-boot would, reads `loader.conf`, takes its keys,
keeps the Boot Loader Interface for `bootctl` and `systemctl`, loads its drivers (`EFI/systemd/drivers/`), and
gives a UKI what systemd-stub would. Where it does otherwise without this file saying so, that is a bug. This file
says so of these:

- an EFI program that is not Linux (an entry's `efi`, `auto-efi-shell`, `auto-efi-default`, `auto-osx`) starts
  after a restart, which only real UEFI firmware can do, unless psboot-stub starts it
  ([below](#without-psboots-linux))
- Windows starts after a restart, as if `reboot-for-bitlocker` were `yes`, but an entry file's
  [without psboot's Linux](#without-psboots-linux), as do the [other boot loaders](#other-boot-loaders) that psboot's
  menu has and systemd-boot's has not
- `console-mode` is set at every boot, not only when the menu shows
- the `beep` of psboot's Linux is silent under Secure Boot
- the EFI variables that a factory reset asks to erase (`LoaderFactoryResetVariables`) are psboot's own too; under
  U-Boot, and without a keyboard to confirm it with, none are
- Secure Boot keys whose `PK.auth` has no signature are enrolled by psboot-stub alone; the menu of psboot's Linux refuses
  them: Linux cannot turn on the firmware's custom mode
- a UKI's profile with `CONFIRM=` asks for an arrow key and Enter, not for `YES` to be typed
- `r` and `R` are keys of psboot-stub's menu only: that of psboot's Linux keeps the mode the kernel got. With the menu a
  picture, most firmwares' console modes look the same
- `Q` does not leave for the firmware's next boot option; F2, F10, Del and Esc do not ask for the firmware's setup
  (`f` does); → moves the choice and does not boot the entry; PageUp and PageDown go to the first and the last entry,
  not a page; in the editor Enter ends the line, and Ctrl-X or F10 boots, as in GRUB. Restart and Shut down
  (`auto-reboot`, `auto-poweroff`) are there unless loader.conf says `no`
- an entry asked for by name for one boot (`systemctl reboot --boot-loader-entry=`) starts without the menu, also where
  a timeout or `--boot-loader-menu=` asks for one
- the settings and entries of a VM's SMBIOS (`io.systemd.boot.*`) are taken only
  [without psboot's Linux](#without-psboots-linux); with it every boot there is that of psboot's Linux, which takes the
  log level alone
- `LoaderInfo` is `psboot (systemd-boot compatible)`, and only `psboot` where GRUB is on psboot's ESP and the firmware
  finds no entries for systemd-boot: bootc's composefs backend goes by it for whose entries it is to write
- `LoaderTimeExecUSec`, set from Linux when the entry's kernel starts, is there only under U-Boot, which has its variables
  in memory (behind [platforms' uboot-shim](firmware.md) the times count from the shim's start); on real UEFI it would be
  a write to NVRAM at every boot, and the loader time `systemd-analyze` shows there, from an ACPI FPDT, ends when
  psboot's kernel starts
- `LoaderTimeMenuUSec`, read by nothing, is not set
- `LoaderEntries`, `LoaderEntrySelected` and `LoaderBootCountPath`, which systemd-boot sets for one boot, are set
  from Linux and stay until psboot sets them again or another loader starts psboot-stub, so a boot without psboot
  sees an earlier one's
- a UKI's `.dtbauto` is chosen by the DeviceTree psboot's kernel has, and a panel in its hardware IDs is the one
  Linux finds connected, not the firmware's EDID; psboot's own UKI's `.dtbauto` is chosen by the DeviceTree alone
- an entry's `$name`s, which GRUB fills in and systemd-boot keeps as they are (Fedora's `$tuned_initrd`), are
  filled in from the `grub2/grubenv` of its file system, or of the disk's ESP where that is a link to it (EL 8), as GRUB
  does: one it does not set is empty
- where nothing of systemd-boot's names a default entry, it is the one GRUB or Limine would start from the same file system
  ([The menu](install.md#the-menu)), not the first
- without one asked for by name, the entry that boots is of the first partition that has any, an XBOOTLDR before the ESP,
  where systemd-boot sorts the entries of both as one list: `bootctl set-default` names one of the other
- `loader/random-seed` is made on a boot partition with a `loader` directory and no seed, which systemd-boot leaves
  to `bootctl`, so that every boot after the first has a seed; psboot's Linux makes it, not psboot-stub
- as the stub of a UKI, psboot-stub takes a command line from the host in a confidential VM (SEV, TDX) too, where
  systemd-stub does not for a UKI that has none: use systemd-stub there
- under psboot's U-Boot only the ACPI block of the platform is runtime memory

## Other boot loaders

On real UEFI the menu also has the boot loaders that psboot has no entries of, on every disk's FAT partitions: Windows,
those the firmware's own boot menu lists (`efibootmgr`), and the one a USB drive starts (`EFI/BOOT/BOOTX64.EFI`). Not
psboot, systemd-boot, GRUB and shim before one, nor Limine beside a `limine.conf`, whose entries are in the menu, nor
fwupd's. `auto-entries no` in loader.conf hides them.

The firmware starts one after a restart (BootNext), by its own boot option where there is one, and checks it as its Secure
Boot has it. One that it refuses gets psboot again: if that is the default, hold a key for the menu.

Their ids are `auto-windows` and `auto-<path>` (`auto-efi-refind-refind_x64.efi`), with `-2` and so on for more of one.

## Without psboot's Linux

Before any boot psboot-stub gives the firmware the updates that fwupd left for it on psboot's disk, and restarts; asks
about the EFI variables that a factory reset is to erase; and enrolls the Secure Boot keys that `secure-boot-enroll` has it.

psboot-stub starts the entry itself (`direct` in [Options](options.md)), and does what systemd-boot does: the same
entry, command line, initrds, DeviceTree, counted boot, random seed and variables. `tests/direct.sh` boots one disk
with both and compares them.

The menu is psboot-stub's too, the same as that of psboot's Linux and by the same code, with the entries of every disk:
psboot's own first, then USB and other removable drives, then the rest. Advanced, an entry's editor, the command line, a
LUKS volume to unlock and an entry that it does not start open in psboot's Linux, which starts then behind this menu's
picture; of the keys pressed meanwhile the arrows count, once it has the keyboard. That shows its own menu instead of
this one with a game pad, a plugin (`.psb`) or `connection.json` in psboot's directory, no graphics or no keyboard from
the firmware (a tablet: touch alone does not do), a screen higher than wide without `psboot.rotate=` (a handheld's
panel, which Linux knows how to turn), U-Boot, macOS on a volume that the firmware reads, or where only it can tell
whether there is more to boot: LVM or a RAID that no entry's `root=` is on, a file system that the firmware does not
read and no entry's `root=` names (a `/home` of its own, unless its partition has the type for that), two disks with the
same GUIDs, a live image. psboot's log says why. An OS's logo is on its root: where the firmware does not read that, the
menu here has the one kept in `psboot/cache/icons/` ([what psboot writes](install.md#what-psboot-writes)), else the OS's
letter, or an icon pack's icon ([themes](themes.md)).

Without `psboot/linux-<arch>.efi` (`psbootctl install --no-linux`, or one that the firmware refuses) all of that is left
to psboot-stub: it shows its own menu, and starts what it reads, as systemd-boot does. That is with the entry's editor,
a menu in text without graphics, Secure Boot keys from `loader/keys/` in it, `efi-next-boot`, `uki-url`, macOS, and the
settings and entries of a VM's SMBIOS (`io.systemd.boot.*`), which a confidential VM takes none of. Other than in
systemd-boot, there is no editor under Secure Boot. There is no shell, plugin, theme, pad, LVM or RAID then, and
Advanced has only the firmware's setup, restart and shut down. Nor is there a drive that is an ISO image with a GPT, as
most live images and installers are: start one from the firmware's boot menu.

It opens LUKS volumes itself then, for a menu of what is in them: from the menu, or before it where no disk has anything
else to boot. The passphrase (key files and TPMs are the OS's) is typed on the firmware's keyboard, so mostly in the US
layout, and takes longer than in Linux, as it computes with one processor and without its AES and SHA instructions. The
cipher has to be `aes-xts-plain64`, cryptsetup's default, and what is in the volume a file system: LVM in LUKS needs
psboot's Linux. The OS gets the passphrase as psboot's Linux gives it, in an initrd with
`/etc/cryptsetup-keys.d/<name>.key`, and does not ask again. That initrd is in PCR 9, which anybody in the OS may read,
so it has a salt beside it that only the volume's key gives.

Without a menu it looks where psboot's Linux does on psboot's disk, of whatever kind: every XBOOTLDR, ESP, root and
Linux data partition, in that order, at the top and in `/boot`, of a btrfs in its default subvolume, then in the others at
its top. Where none has entries it is the first partition with a `grub.cfg` or kernels in `/boot` instead
([what is in the menu](install.md#the-menu)), once no other disk has entries either.

The firmware reads FAT, psboot-stub ext4 (ext2 and ext3 too), btrfs on one disk and xfs, without writing to them: an
entry there whose boots are counted (`+3` in its name) goes through psboot's Linux until it is no more (without psboot's
Linux it boots uncounted), as does everything after a partition that neither reads (f2fs, a btrfs on several disks),
which may have entries: give a `/boot` of its own the XBOOTLDR type and it comes first. What an ext4's or xfs' journal
still holds after a crash is read too; of a btrfs, and an ext4 with fast commits, it is the last whole commit, half a
minute old at most, without what was synced to the disk since. Encrypted partitions are passed over until opened. A
driver in `EFI/systemd/drivers/` of psboot's ESP goes before psboot-stub's own.

What differs then:

- PCR 4, 9 and, of a `linux` entry, 12, as psboot.efi is measured in systemd-boot's place and psboot-stub hands the
  initrds over, which systemd-boot names in the arguments too; and PCR 11, into which the stub measures such an entry's
  kernel and initrds
- under Secure Boot a `linux` entry gets a signed psboot.efi's `lockdown=integrity`; a UKI with a command line of its
  own gets that line alone, as from psboot's Linux. With Secure Boot off psboot's Linux boots everything that such a
  psboot.efi boots: it takes only signed kernels then, the firmware any. Without psboot's Linux psboot-stub boots it
  then, the word also after a UKI's own line
- an entry that does not start, or an EFI program that ends, gets psboot's menu, where systemd-boot shows its own
- psboot.efi started by another boot loader measures the sections of both its files into PCR 11, its own first
- an entry file for Windows and one with `efi-next-boot` start after a restart, from psboot's Linux where that is
  there: without it Windows starts at once
- the firmware's logo stays, where psboot's Linux shows the entry's icon
- of all disks together 1024 entries at most, with 16 MiB of text: the rest is left out, and with psboot's Linux the
  log says so
- Windows and other boot loaders are in `bootctl list` only when they are on the ESP psboot is on, as with
  systemd-boot; macOS (`auto-osx`) is in it only without psboot's Linux
- a plugin that does not say a boot without a menu does without it takes psboot's Linux; those in the release say so

The same entry differs with the way it boots. psboot-stub starts it without a menu and from its own menu; psboot's Linux
does from its menu, with options for one boot and where the firmware finds no keyboard (with `psboot.menu=0` or
`timeout menu-disabled` none is needed):

- PCR 1, 5 and 11 are the same both ways. PCR 4, 9 and 12 are not (the firmware measures the OS's kernel, psboot's Linux
  each plugin), nor under Secure Boot PCR 7 when another key signed the OS's kernel than psboot.efi. When the menu of
  psboot's Linux was asked for by a held key or for one boot, or opened from psboot-stub's, or has a menu that always
  shows for what is attached (a game pad, a drive with LVM or a live image), and the TPM opens a LUKS2 volume by one of
  these PCRs (`systemd-cryptenroll`; a signed or pcrlock policy counts), it restarts for psboot-stub to start the entry
  picked, with the PCRs of a boot without a menu. That is one restart more at every boot with a pad or such a drive that
  stays. It does not restart for an entry that was edited or that psboot-stub does not start, options for one boot, or
  an entry picked after an EFI program or another entry came back to psboot-stub's menu, nor where every menu is that of
  psboot's Linux: a plugin or `connection.json`, no graphics, a screen higher than wide, no keyboard. Where one of these
  must not ask some of the time, or the restarts are too many, a disk bound to one of these PCRs needs
  `psboot.direct=0`, so that every boot goes one way
- what psboot's Linux measures is not in the firmware's event log, as Linux cannot add to it: a replay of the log
  (`systemd-pcrlock`, `tpm2_eventlog`) does not give the PCRs' values
- an entry without `root=` gets one from psboot's Linux, by the partition's type, and none from psboot-stub: its
  initramfs has to find the root, as systemd's does
