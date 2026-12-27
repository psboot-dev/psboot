# psboot and systemd-boot

psboot aims to be compatible with systemd-boot: it boots what systemd-boot would, reads `loader.conf`, takes its keys,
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

## Without psboot's Linux

With `psboot.direct=1`, psboot-stub starts a plain entry itself (`direct` in [Options](options.md)), and does what
systemd-boot does: the same entry, command line, initrds, counted boot, random seed and variables. `tests/direct.sh`
boots one ESP with both and compares them. What differs then:

- PCR 4 and 9, as psboot.efi is measured in systemd-boot's place and psboot-stub hands the initrds over
- a kernel bundle in the /var of the entry's root is not seen, as the stub reads no other file system
- an entry that does not start gets psboot's menu, where systemd-boot shows its own
- the firmware's logo stays, where psboot's Linux shows the entry's icon
- Windows is in `bootctl list` only when it is on the ESP psboot is on, as with systemd-boot; the `windows` plugin
  finds it on every disk
- a plugin that does not say a boot without a menu does without it takes psboot's Linux; those in the release say so
