# Another kernel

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

On a UEFI machine psboot-stub starts a plain entry on the ESP or XBOOTLDR itself and sees no bundle in `/var`:
`psbootctl config set direct=0` ([options](options.md)) has psboot look for one.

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
the system itself, it also runs the platform's `hook` ([contracts.md](contracts.md)). The modules are
bound beside the distribution's own there, whose package manager goes on updating its kernels: psboot boots the bundle
in their place, with their initramfs. Its initramfs must start systemd (dracut's; mkinitcpio's with the `systemd` hook,
Arch's default) or be initramfs-tools' with busybox (Debian's and Ubuntu's default); `psbootctl setup`
refuses others it knows; the next section has the systems without systemd. `/var` may be a btrfs subvolume or a file system of its own that `/etc/fstab` names, but not
in LUKS when `/boot` is not: psboot then opens nothing, and boots the entry's kernel. "Previous kernel" is in the menu
only where `/var` is with the root psboot lists; the return after two failed starts works everywhere.

## Without systemd

What a bundle does for a system is in scripts for any init, in `/run/psboot-kernel`; systemd's units only say when they
run:

| Script | When | systemd | OpenRC |
|---|---|---|---|
| `initrd.sh`, in the archive | in the initramfs, before udev | `psboot-kernel-initrd.service` | psboot's `rdinit=` |
| `os.sh` | in the OS, before anything loads a module | `psboot-kernel.service` | `psboot-kernel`, in `sysinit` |
| `good.sh`: marks the bundle as good | once the system is up | `psboot-kernel-good.service` | `psboot-kernel-good`, in `default` |
| `up.sh`: `good.sh`, and an update 5 minutes later and daily | in the background, once the system is up | `psboot-kernel-update.timer` | `psboot-kernel-up`, in `default` |

psboot looks at the root's `/sbin/init`, or what `init=` names. Where that is neither systemd nor a script
that starts it, and the entry has an initramfs, it adds a first program for that, which puts the bundle's files in `/run`
but the units, then runs the initramfs' own `/init`. OpenRC takes no services from
`/run`: `psbootctl setup` writes the three to `/etc/init.d`, where they do nothing on the system's own kernel
(`rc-update del psboot-kernel-up default` turns off updates). An entry without an initramfs gets none of the bundle's
modules. `tests/classic.sh` boots Alpine so.
Busybox' mdev, Alpine's default, sees what is plugged in later only on a kernel with `CONFIG_UEVENT_HELPER`: on another,
use udev (`setup-devd udev`).
With another init `psbootctl setup --force` puts the bundle there, and two services of your own run `os.sh` and `up.sh`.

Only with systemd: boot counting (`psboot.counted=`), psboot's own updates on the ESP (`psbootctl update` by hand does
one), the first user, a system extension's modules, and the units a platform adds.

## Off again

`rm -r /var/lib/psboot/kernel*`, then a restart: psboot boots the entries' own kernels. Under OpenRC also
`rc-update del psboot-kernel sysinit`, `rc-update del psboot-kernel-good default`,
`rc-update del psboot-kernel-up default` and `rm /etc/init.d/psboot-kernel*`.

## Live images

A live image, and what its own installer puts on a disk, has no bundle yet: psboot boots both on the one in `kernel/` in
its own directory (`psboot/` on its ESP), when there is one. `psboot-install kernel --to <that directory>` puts the
platform's there, its signature checked as for a root; psboot itself checks none, as for any bundle, and under Secure
Boot takes nothing from there. The bundle's timer then gives the installed system its own in its /var, and psboot boots
that from the next start, or its own directory's again once that one failed twice; `psbootctl setup` in that system does
it at once. A live image's kernel is taken as one the
machine does not run (`psboot.kernel=entry` boots it all the same).

## What else it brings

The bundle also brings what an image not made for psboot lacks: conditions that skip bootupd's and greenboot's GRUB
units where there is no `/boot/grub2/grubenv`; a first user, asked for on tty1 (not on a serial console),
where nobody can log in and the image has no setup of its own (`systemd.firstboot=no` turns that off), in the `sudo` or `wheel` group, or root's password
where neither sudo nor polkit makes such a group administrators; with `PSBOOT_BUNDLE_PSBOOTCTL=`, psbootctl in
`/run/psboot-kernel/bin` and its units, so that boot counting (`psboot.counted=`) works; and with `PSBOOT_BUNDLE_EFI=`,
psboot itself, for installs and updates of the ESP. `PSBOOT_BUNDLE_RUN=` puts a platform's own units, udev rules and, in
`psboot-kernel/bin`, programs beside them.

What the machine wants and is not the kernel's (a Mac's speakers need a daemon) is the platform's own affair: a program
`hook` among `PSBOOT_BUNDLE_FILES=`, which an install runs for the new root once the bundle is in it, and
`psbootctl setup` for the system it runs in, as `sudo /var/lib/psboot/kernel/hook setup /` does ([contracts.md](contracts.md),
"Kernel bundle").

## Making one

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
`PSBOOT_BUNDLE_SIGNER=` of `psboot-build bundle`, `signer=` of the config; [contracts.md](contracts.md) has
the files): psboot-install then takes nothing else under that name, and nothing signed before the bundle there. `psboot-install signed` checks one
before it is pushed.

A platform can push its bundle in three channels, the tags `latest` (releases; each commit of main until 0.2.0 is out),
`beta` (a prerelease for testers) and `pre` (every prerelease; a platform may push each commit there), each with
`-<variant>` after it for a variant. `sudo /run/psboot-kernel/update kernel --channel beta` moves a system there, and its later updates follow; `--channel latest` goes back, to an older kernel
too, while psboot on the ESP stays until a newer one comes.
