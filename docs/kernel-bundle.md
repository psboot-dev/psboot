# Another kernel

A machine that needs its own kernel (a PS5, a Mac) can still boot an image as it comes, Fedora's or a plain bootc one:
the root's `/var/lib/psboot/kernel` has a kernel bundle, which psboot boots in place of the entry's kernel when that
kernel sets none of the bundle's `native` configuration symbols, with the entry's own initramfs and the bundle's archive
after it. The archive has the kernel's modules, its firmware and a unit that, before udev, copies them and the bundle's
run files to `/run`; in the OS the modules are bound over an image's `/usr/lib/modules`, firmware is looked up there
first (`firmware_class.path=`), and `<updater> kernel` fetches the bundle again, when its artifact changed, as "Updates"
below has it. The bundle the system runs on then stays as `kernel.previous`, whatever number of updates come before the
next start: when a new kernel does not start, "Previous kernel" among an entry's versions in the menu boots on that one,
once, and `psboot.kernel=previous` always.

psboot does so by itself after two boots on a new kernel that did not get to the OS's `default.target`: it counts them
in the bundle's `tries`, on the root's disk, and such a boot restarts on a panic (`panic=30`) and in place of dracut's
emergency shell. That one is then "Newest kernel" among the versions, and an update that brings another is tried
again.

On a UEFI machine psboot-stub starts an entry on psboot's disk itself where it can and sees no bundle in `/var`: in a
system that psboot started, `psbootctl setup` and `psboot-install kernel` make an empty `psboot/kernel/` on its ESP,
which has psboot's Linux boot every entry (PCR 4, 9 and 12 change once). `psbootctl setup ROOT` for another system
does not: that one starts without the bundle until `psbootctl setup` ran in it once.

A bundle that cannot be read, or has no room in memory, brings the menu back with the reason when the entry's own
kernel does not run on the machine or another was picked, and counts as a boot that failed; any other entry then boots
its own kernel.

The bind hides the image's own kernel folders while the OS runs: a tool that looks at the image's kernel there (kdump,
`dracut`, `rpm -V`) sees the bundle's. Modules a system extension has for the bundle's kernel (DKMS's, a kmod package's)
are used too. Nothing in the image changes, so the image updates and rolls back as it always does; the kernel is the
bundle's whatever deployment boots. With a TPM the bundle's kernel and the initramfs as it boots are measured into PCR
11, for a UKI too: what is sealed to that UKI does not open.

A distribution installed from its packages boots on a bundle too: `tests/classic.sh` boots Fedora 45, Debian 13, Ubuntu
24.04 and 26.04, Arch, openSUSE Tumbleweed and AlmaLinux 10 so. `psbootctl setup [ROOT]`, from the platform's psboot.efi
(`sh psboot.efi setup /mnt`), puts the bundle there; run in the system itself, it also runs the platform's `hook`
([contracts.md](contracts.md)). The modules are bound beside the distribution's own there, whose package manager goes on
updating its kernels: psboot boots the bundle in their place, with their initramfs. Its initramfs must start systemd
(dracut's; mkinitcpio's with the `systemd` hook, Arch's default) or be initramfs-tools' with busybox (Debian's and
Ubuntu's default); `psbootctl setup` refuses others it knows; "Without systemd" has the rest. `/var`
may be a btrfs subvolume or a file system of its own that `/etc/fstab` names, but not in LUKS when `/boot` is not:
psboot then opens nothing, and boots the entry's kernel. "Previous kernel" is in the menu only where `/var` is with the
root psboot lists; the return after two failed starts works everywhere.

## Updates

The bundle is updated with the OS: once bootc or rpm-ostree has staged a new image, whoever asked for it (a person,
`uupd`, a timer), `psboot-kernel-staged.path` starts `psboot-kernel-update.service`, and one restart brings both.
`bootc-fetch-apply-updates.service`, which restarts by itself, waits up to half an hour for the bundle; `bootc upgrade
--apply` by hand does not, and the bundle comes one restart later. Five minutes after a restart it looks once more, for
an update the restart came before, or the bundle for the distribution's new version. One that fails is tried again every
15 minutes, six times in all. Nothing else fetches one; `sudo systemctl mask --now psboot-kernel-staged.path
psboot-kernel-due.timer` turns this off too.

They do not go back together: after `bootc rollback`, or on a pinned deployment, the old image runs on the new bundle.
The kernel before it is "Previous kernel" in the menu, or `sudo psbootctl config set kernel=previous` until a bundle that
works is out (`config unset kernel`).

- `sudo systemctl enable --now bootc-fetch-updates.timer` looks for the image's next version every four hours and stages
  it, without the restart of `bootc-fetch-apply-updates.timer`; not on battery, nor on a network NetworkManager has as
  metered. An image that updates itself (Bazzite, Bluefin and Aurora by `uupd`) needs none, and one with packages layered
  by rpm-ostree has `rpm-ostreed-automatic.timer` instead, with `AutomaticUpdatePolicy=stage` in
  `/etc/rpm-ostreed.conf`.
- A system installed from packages stages nothing: `sudo systemctl enable --now psboot-kernel-update.timer` updates its
  bundle a few minutes after each boot and daily.
- `sudo systemctl restart psboot-kernel-update.service` updates it now.

The bundle enables neither timer; one that is enabled stays so over updates and restarts. Their units are the bundle's:
on the entry's own kernel neither runs, and the image needs `bootc-fetch-apply-updates.timer` or another way to update.
Disable them before "Off again".

## Without systemd

What a bundle does for a system is in scripts for any init, in `/run/psboot-kernel`; systemd's units only say when they
run:

| Script | When | systemd | OpenRC |
|---|---|---|---|
| `initrd.sh`, in the archive | in the initramfs, before udev | `psboot-kernel-initrd.service` | psboot's `rdinit=` |
| `os.sh` | in the OS, before anything loads a module | `psboot-kernel.service` | `psboot-kernel`, in `sysinit` |
| `good.sh`: marks the bundle as good | once the system is up | `psboot-kernel-good.service` | `psboot-kernel-good`, in `default` |
| `up.sh`: `good.sh`, and an update 5 minutes later and daily | in the background, once the system is up, if enabled | `psboot-kernel-update.timer` | `psboot-kernel-up`, once added to `default` |

psboot looks at the root's `/sbin/init`, or what `init=` names. Where that is neither systemd nor a script that starts
it, and the entry has an initramfs, it adds a first program for that, which puts the bundle's files in `/run` but the
units, then runs the initramfs' own `/init`. OpenRC takes no services from `/run`: `psbootctl setup` writes the three to
`/etc/init.d`, where they do nothing on the system's own kernel (`rc-update add psboot-kernel-up default` turns on daily
updates). An entry without an initramfs gets none of the bundle's modules. `tests/classic.sh` boots Alpine so. Busybox'
mdev, Alpine's default, sees what is plugged in later only on a kernel with `CONFIG_UEVENT_HELPER`: on another, use udev
(`setup-devd udev`). With another init `psbootctl setup --force` puts the bundle there, and two services of your own run
`os.sh` and `good.sh`, or `up.sh` for updates too.

Only with systemd: boot counting (`psboot.counted=`), psboot's own updates on the ESP (`psbootctl update` by hand does
one), the first user, a system extension's modules, and the units a platform adds.

## An initramfs of busybox and a script

namiOS' initramfs loads its own kernel's modules by a list, without udev, and its system mounts a new `/run` before it
starts systemd: neither the archive's units nor its files would get there. Where an entry names no `root=` and its
initramfs' `/init` begins with `#!/bin/busybox sh`, psboot adds a first program here too:

- in the initramfs it loads the bundle's modules in place of the list's, then those for the devices there are, until the
  system starts
- the bundle's `/run` goes along to the system below `/dev`. The system's init, a bash script, runs as it is, and right
  before it starts systemd the files go into the new `/run`: from there on the units do what they do elsewhere

`tests/namios.sh` boots an ISO of that shape made of a Fedora image, or namiOS' own. Installed, namiOS boots by its own
entries on the bundle in psboot's directory, as a live image does; never let its installer have a Mac's internal disk,
which it only takes whole.

## Off again

`rm -r /var/lib/psboot/kernel*`, and `rmdir` of the empty `psboot/kernel` on psboot's ESP (`/boot/efi/psboot/kernel`),
then a restart: psboot boots the entries' own kernels. Under OpenRC also
`rc-update del psboot-kernel sysinit`, `rc-update del psboot-kernel-good default`,
`rc-update del psboot-kernel-up default` and `rm /etc/init.d/psboot-kernel*`.

## Live images

A live image, and what its own installer puts on a disk, has no bundle yet: psboot boots both on the one in `kernel/` in
its own directory (`psboot/` on its ESP), when there is one. `psboot-install kernel --to <that directory>` puts the
platform's there, its signature checked as for a root; psboot itself checks none, as for any bundle, and under Secure
Boot takes nothing from there. `psbootctl setup` in the installed system, or its bundle's first update, gives it its own
in its /var, and psboot boots that from the next start, or its own directory's again once that one failed twice. A live
image's kernel is taken as one the machine does not run (`psboot.kernel=entry` boots it all the same).

## What else it brings

The bundle also brings what an image not made for psboot lacks: conditions that skip bootupd's and greenboot's GRUB
units where there is no `/boot/grub2/grubenv`; a first user, asked for on tty1 (not on a serial console), where nobody
can log in and the image has no setup of its own (`systemd.firstboot=no` turns that off), in the `sudo` or `wheel`
group, or root's password where neither sudo nor polkit makes such a group administrators; with
`PSBOOT_BUNDLE_PSBOOTCTL=`, psbootctl in `/run/psboot-kernel/bin` and its units, so that boot counting
(`psboot.counted=`) works; and with `PSBOOT_BUNDLE_EFI=`, psboot itself, for installs and updates of the ESP.
`PSBOOT_BUNDLE_RUN=` puts a platform's own units, udev rules and, in `psboot-kernel/bin`, programs beside them.

What the machine wants and is not the kernel's (a Mac's speakers need a daemon) is the platform's own affair: a program
`hook` among `PSBOOT_BUNDLE_FILES=`, which an install runs for the new root once the bundle is in it, `psbootctl setup`
for the system it runs in, as `sudo /var/lib/psboot/kernel/hook setup /` does, and with systemd the bundle itself, each
time a system came up on it ([contracts.md](contracts.md), "Kernel bundle").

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

A platform's workflow can sign its bundle with cosign, without a key (`PSBOOT_BUNDLE_IMAGE=` and `PSBOOT_BUNDLE_SIGNER=`
of `psboot-build bundle`, `signer=` of the config; [contracts.md](contracts.md) has the files): psboot-install then
takes nothing else under that name, and nothing signed before the bundle there. `psboot-install signed` checks one
before it is pushed.

A platform can push its bundle in three channels, the tags `latest` (releases; each commit of main until 0.2.0 is out),
`beta` (a prerelease for testers) and `pre` (every prerelease; a platform may push each commit there), each with
`-<variant>` after it for a variant. `sudo /run/psboot-kernel/update kernel --channel beta` moves a system there, and
its later updates follow; `--channel latest` goes back, to an older kernel too, while psboot on the ESP stays until a
newer one comes.