# The installer and live images

`install` and `live` are two of psboot's built-in plugins (cargo features of `crates/loader/psboot`). `install` is
"Install from bootc" and "Partition" in the Advanced menu, for a platform whose psboot build hands over an installer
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
