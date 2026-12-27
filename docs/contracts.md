# Contracts between psboot and the other repositories

What psboot shares with [platforms](https://github.com/psboot-dev/platforms) (`ps5/` and `asahi/`): the image store,
the install method, the kernel bundle, the installer protocol, `connection.json`, psboot-build's sets, the build
scripts' command lines and the platform API. This file is the one place that states them.

## Versioning

- The method's `contract` is read at run time: a reader refuses a number it does not speak. The image store, the kernel
  bundle, the installer protocol, `connection.json` and the sets have their number here only.
- Only a breaking change raises a number: a key, option, step or file removed or renamed, a meaning or type
  changed, or something added that the other side must understand to work. The method refuses options it
  does not know, so a new option that the installer passes to the method is a breaking change.

## Image store, 2

`psboot/images/` at the top of a FAT, exFAT or ext4 partition of a USB drive: OCI image layouts, one a directory. An
installer's `store` and the PS5's payload write it (`psboot_registry::store`); psboot's menu and the installers read
it (`psboot_images::store`).

| Directory | Holds |
|---|---|
| `<name>-<tag>-<12 hex>/`, or any other name | An image: one manifest, for one machine. `index.json` names it by the reference it was stored by (`org.opencontainers.image.ref.name`, with registry and tag), and gives its `platform` where it is known. `skopeo copy docker://IMAGE oci:DIR:IMAGE` writes the same. |
| `runtime-<12 hex>/` | An installer runtime by its index's digest: `index.json` names the index, then the index's manifest for each architecture stored there. |
| `kernel-<12 hex>/` | A kernel bundle (below). |

- The 12 hex digits are the first of the digest. A directory without `index.json` is a download cut short, which the
  next one goes on from.
- `live/` in an image's directory: its live files (`psboot_images::live`).
- An image is found by its reference, or by its digest when it is named by one. It is installed by the runtime its
  installer pins when a store has it, else by one stored for this machine: no network is needed.

## Install method contract, 5

The installer (psboot-install, the PS5's ps5-install) unpacks its runtime and runs the runtime's method
chrooted into it. The method knows how the images install; the installer knows the platform and its drives.

The runtime is `ghcr.io/<owner>/psboot-install-runtime`, an OCI index for amd64 and arm64 of an artifact with one
layer, a `tar.zst` of its file system. `build/runtime.sh` builds it from `build/runtime` and the method,
`crates/install/psboot-method`; tests.yml pushes it (`.github/workflows/runtime.yml`). Its tag
`contract-<n>` is the newest build whose method speaks contract n, and `latest` the newest of all. A build is never
deleted, so a digest stays good. psboot-install, and with it every platform's installer, names its runtime by digest
(`crates/lib/psboot-images/src/pins/runtime.pin`): a pull request that raises the contract moves that pin too.

- The method is `/usr/libexec/psboot-install/method` in the runtime.
- `method contract` prints the number of the contract the method speaks and exits with 0. The installer runs it first
  and refuses a runtime whose method prints another than its own, or fails.
- The method runs as root with an empty environment but `PATH=/usr/sbin:/usr/bin`, `HOME=/root`, `TERM` (`dumb`, or
  `linux` at a terminal), `LANG=C.UTF-8`, `METHOD_CONTRACT` with the installer's contract, `METHOD_PLATFORM` and the
  installer's own variables for `METHOD_PLATFORM`. It refuses to run by another contract than its own.
- Mounted in the runtime: the host's `/dev`, a tmpfs on `/dev/shm`, `/proc`, `/sys`, cgroup2 on `/sys/fs/cgroup` and
  a tmpfs on `/tmp`. The runtime has a copy of the host's `/etc/resolv.conf`. The host has `/var/lib/containers`,
  `/var/tmp` and `/run/udev`. The installer takes these mounts away when the method is done.
- `backends` prints the backends the method installs on, the one to offer first at the top: a line `NAME` for one that
  takes any image, else a line `NAME PATH WHAT` for each file an image must have for it. PATH is
  from the image's root, with one `*` for any characters of a name; `initramfs:PATH` is a file in the initramfs beside
  the image's kernel (`usr/lib/modules/*/initramfs.img`). WHAT is the file's name for the user. The
  installer asks before it writes to a drive, and refuses a backend that is not there, or for an image in an image
  store that lacks one of the files. A registry's image it looks in once the method has installed it, before it sets
  the root's label.
- `install --image IMAGE [--source oci:DIR] --part PART [--esp ESP | --shared-esp ESP] [--home HOME]
  --filesystem ext4|btrfs|xfs --backend ostree|composefs --label LABEL [-- ARGS]` makes the root's file system
  on PART, installs IMAGE there with ARGS, leaves the root mounted writable on `/target`, and writes the path of the
  installed tree, in the runtime, to `/run/psboot-install/tree`. `--esp` is formatted (FAT) for the
  root's boot files; the method puts no loader there, which is the installer's to write, and needs none in the image.
  `--shared-esp` (composefs only) keeps the platform's loader: it is not formatted, every file on it before is there
  after, the same (what is too large to copy is compared by size and time), and the root's boot entry and kernel go
  beside them. The installer sets the root's label last, then
  writes the platform's boot files: a root without its label is an unfinished install.
- `--home HOME`: the partition HOME has an ext4, btrfs or xfs file system, which the installed system mounts as `/home`,
  read-write, in every later deployment too. The method writes nothing to HOME, and fails before it writes PART when it
  cannot do this. Without it, `/home` is in the root.
- `--source oci:DIR`: DIR is `/run/psboot-install/source`, a read-only OCI image layout that holds IMAGE's manifest and
  no other. The method installs from it and fetches nothing for the image. The installed root follows IMAGE on its
  registry all the same.
- `METHOD_PLATFORM` is a program that does the platform's steps. The method asks for these only:
  - `env`, before anything else in every command but `contract` and `backends`: it prints `KEY=value` lines, the
    environment the platform's drives need, which the method sets for itself and the tools it runs. None for
    psboot-install.
  - `devices DEV`, before anything reads udev's database (`bootc install`, lsblk): the database for DEV's disk where
    udev cannot write it.
  - `devices DEV ESP`, with `--shared-esp`: a database in which ESP is the only ESP of DEV's disk.

  A step the installer does not know fails.
- An installer may run the method with other arguments at a terminal (`ps5-install method ARGS`, `psboot-install
  method ARGS`), with `METHOD_COMMAND` naming that command for the method's hints. A command that installs an image
  takes it as `--image IMAGE`, as `install` does: the installer then looks for IMAGE in the image stores and adds
  `--source` where it finds it. `--target T` is the installer's: it stands for a drive, which the method gets as
  `--root DEV --esp DEV --label LABEL`, and `--format-esp` when nothing on that ESP is to be kept. After a
  command that wrote `/run/psboot-install/tree` the installer writes the platform's boot files from that tree.
  psboot-method's `convert` is such a command; a method may have none.
- Exit status 0 is done, 64 is a usage error, and anything else failed, with the reason in the output.

## Kernel bundle, 1

`/var/lib/psboot/kernel/` in an installed root (`psboot_formats::kernel_bundle`): the kernel psboot boots in place of
the entry's when the entry's kernel sets none of `native`'s symbols ([kernel-bundle.md](kernel-bundle.md)).

| File | Written by | Read by | Holds |
|---|---|---|---|
| `vmlinuz` | `psboot-build bundle` | psboot | The kernel. |
| `bundle.img` | `psboot-build bundle` | psboot | A zstd cpio archive the kernel unpacks after the entry's initramfs: the kernel's modules, firmware, `PSBOOT_BUNDLE_RUN=`'s files and the unit that copies them to `/run`. |
| `cmdline` | `psboot-build bundle` (`PSBOOT_BUNDLE_CMDLINE=` after its own `firmware_class.path=`) | psboot | Kernel arguments the entry gets where it names no such key. `#` starts a comment. |
| `release` | `psboot-build bundle` | psboot, psboot-install | The kernel's release. |
| `native` | `psboot-build bundle` (`PSBOOT_BUNDLE_NATIVE=`) | psboot, psboot-install | Configuration symbols of a kernel the machine runs (`CONFIG_X86_PS5`), one a line. |
| `esp` | `psboot-build bundle` (`PSBOOT_BUNDLE_ESP=`), optional | psboot | Files of the ESP psboot was started from to unpack after the archive, one path a line. |
| `units` | `psboot-build bundle` | psboot-bootc-layout | The systemd units the archive brings the OS, one a line; a bundle without the file brings none that are counted on. |
| `psboot.efi`, `uboot-shim` | `psboot-build bundle` (`PSBOOT_BUNDLE_EFI=`), optional | psboot-install, `psboot-update.service` | psboot for the ESP: an install takes it before the image's own, the unit puts it there when newer. |
| `*.psb`, `boot.bin` | the platform (`PSBOOT_BUNDLE_FILES=`), optional | `psboot-update.service` | What comes with that psboot where the ESP has it already: psboot's plugins, a Mac's `m1n1/boot.bin`. |
| `hook` | the platform (`PSBOOT_BUNDLE_FILES=`), optional | psboot-install | The platform's own program for what its machine wants of a system beside the kernel, below. psboot-install makes it executable. |
| `format` | `psboot-build bundle`, optional | psboot, psboot-install | The number of this contract; none is 1. |
| `digests` | psboot-install | psboot, psboot-install | The digests of the artifact's layers the files came from. |
| `image` | psboot-install | psboot-install | The artifact's reference. |
| `signed` | psboot-install | psboot-install | When the bundle was signed, in unix seconds, if its signature was checked. |
| `signer` | psboot-install | psboot-install | `<reference> <workflow>`: who signs the artifact `image` names, if that is known. |
| `tries` | psboot, the OS | psboot, psboot-install | How often psboot may still try the bundle, or `good` once a system came up on it. None: a new one. |

- psboot boots a bundle only where `vmlinuz` and `bundle.img` are files. One whose `format` is higher than it knows it
  leaves alone: `kernel.previous` boots, else the entry's own kernel. psboot-install does not take such a one.
- psboot-install writes a new bundle in `kernel.new` beside it, then swaps the two directories in one step: psboot
  finds the old bundle or the new one, whole. A second run waits up to 15 minutes, then fails:
  `/var/lib/psboot/kernel.lock` is locked (flock).
- `/var/lib/psboot/kernel.previous/`: the bundle before it that a system came up on, whole, with the same files.
  `psboot-install kernel` in the OS keeps the one the system runs on there before it swaps; one never booted is not
  kept, and one with the kernel of the new bundle only where there is none with another. psboot boots it when asked to
  (`psboot.kernel=previous`, "Previous kernel" among the entry's versions).
- `/run/psboot-kernel/digests` in the OS: the `digests` of the bundle psboot booted, which psboot adds to the archive's
  `usr/lib/psboot-kernel/run/`. Without it no bundle counts as the running one.
- While there is a `kernel.previous` with other `digests`, psboot tries a bundle not marked `good` twice, each boot
  counted in `tries` before it, then boots `kernel.previous` in its place until an update brings another. psboot adds
  `psboot-kernel-good.service` to the archive's `usr/lib/psboot-kernel/run/`, which writes `good` after
  `default.target`; a bundle needs nothing for it. A root psboot cannot write to (hibernated, say) is not counted.
- `hook <event> <root>`: `<root>` is where the system is that it is for, writable, with its /var in place; the bundle's
  other files are beside the program (`${0%/*}`). psboot knows nothing of what it does. `install`: a new root, never
  booted, once the bundle is in it; run by psboot-install in the installer's runtime (a shell and the usual tools are
  there, / is a mount, the machine's /dev, /proc and /sys, a /tmp and the install's /etc/resolv.conf), without a
  terminal. Nothing is mounted in `<root>`: a hook that chroots into it mounts what it needs there, and unmounts it. The
  network is the install's, and an install from a drive may have none. `setup`: the system that runs, its root `/`; run
  by `psbootctl setup` there, or whoever sets a bundle up, as root. `good`: the system that runs, its root `/`, once it
  came up on this bundle and `tries` is `good` (where psboot counts none, once it is up on this kernel); run at each
  such start, as root, by the bundle's `psboot-kernel-hook.service`, so only where the init is systemd. It may be run
  again, and does nothing and exits 0 for an event it does not know: a new event does not raise this contract's number.
  Its output goes to the log. Any exit status but 0 is a failure, which is logged and stops nothing: what a boot needs is
  not for the hook.
- The artifact: an OCI artifact, a layer a file, named by its `org.opencontainers.image.title`. `vmlinuz`,
  `bundle.img`, `cmdline`, `release` and `native` must be there, and no file may be over 256 MiB: psboot-install
  takes none, and `psboot-build bundle` fails. psboot-install puts every other file it has beside them too, also one it
  does not know, but names with a `/` or a dot in front and those it writes itself. The updater of the bundle that runs
  fetches the next one: a reader treats a new file as one that may be missing. `PSBOOT_BUNDLE_FILES=` of
  `psboot-build bundle` adds a platform's own. platforms pushes `ghcr.io/<owner>/psboot-ps5-platform:latest`
  and `ghcr.io/<owner>/psboot-asahi-platform:latest`.
- Signed, it has two more files: `SHA256SUMS` (`psboot-build bundle` with `PSBOOT_BUNDLE_IMAGE=`), `# psboot kernel bundle
  <reference>` and then sha256sum's line for each file, and `SHA256SUMS.sigstore.json`, a Sigstore bundle of it by a GitHub
  workflow: `cosign sign-blob --yes --bundle SHA256SUMS.sigstore.json SHA256SUMS`.
- Who signs it: `signer=` beside `kernel=` in psboot-install's config, `Platform::kernel_signer` in a platform's
  installer; in the OS, `/run/psboot-kernel/signer` from the running bundle (`PSBOOT_BUNDLE_SIGNER=`: the reference,
  a space, the workflow), else the bundle's own `signer`. The platform's variants (below) have its signer. The workflow
  is as its certificate names it:
  `https://github.com/<owner>/<repo>/.github/workflows/<file>@refs/heads/main`. psboot-install refuses a bundle of
  exactly such a reference that the workflow did not sign, or signed before the one there of that reference, or that has a
  file the list does not have or lacks one it has. An install checks this before it writes the disk. An artifact's
  channels, the tags `latest`, `beta` and `pre` and those with `-<variant>` after them, have one signer, and each its own
  list, which names it. psboot-install reads another reference (`PSBOOT_KERNEL_BUNDLE=`, `:pr-N`), and any without a
  signer, unchecked.
- Sigstore's roots are the ones built into psboot-install, so a check needs no network; an installer older than a
  change of those roots refuses what is signed after it.
- Which artifact: `PSBOOT_KERNEL_BUNDLE=`, else the bundle's own `image`, else the platform's: `kernel=` in
  psboot-install's config, `Platform::kernel_bundle` in a platform's installer. `native=` there gives the symbols
  without the registry. `variants=` and `Platform::kernel_variants` name others for some images, as pairs of a
  condition and an artifact, the first that fits: `CONFIG_X`, an image whose own kernel sets the symbol (OGC's on a PS5,
  an EL's on a Mac); `arch` or `fedora:45`, one with that `ID` or `ID_LIKE` in its os-release, and that `VERSION_ID` or a
  minor version of it; or several with commas between them, which all fit. In an OS, where the updater has no config,
  they are in `/run/psboot-kernel/variants` from the running bundle, in the form of `variants=`: the platform puts the
  file in `PSBOOT_BUNDLE_RUN=`'s `psboot-kernel/`. One that an install
  cannot have, or that a store lacks, is fetched after the first start, its signature checked as the platform's.
- `psboot-install kernel` keeps to the bundle's own `image`, with one exception: a variant for a distribution's version
  that the system no longer is, after its upgrade, gives way to the one with the same symbols for the version it is, if
  there is one.
- In an image store: `psboot/images/kernel-<12 hex>/`, an OCI image layout of the artifact, the 12 hex digits the
  first of its manifest digest, its `index.json` naming it by the artifact's reference. `psboot-install store` writes
  it; an install reads it before the registry.
- `kernel/` in psboot's own directory: a bundle for an entry whose /var has none, or one of a newer format, when its
  kernel is not one the machine runs. The kernel of an entry whose root psboot does not find or open, a live image's or
  one in LUKS, is not, unless `config-<release>` beside it says so. It also stands in for `kernel.previous` where there
  is none: another bundle in /var then has its tries counted, and this one boots after them. Of the
  files above it has `vmlinuz`, `bundle.img`, `cmdline`, `release`, `native`, `esp`, `format`, `digests`, `image` and
  `signed`. `psboot-install kernel --to DIR` writes it, by the way of `kernel.new`, and always the platform's usual one,
  not a variant. It has no tries of its own. Not read under Secure Boot.
- `/var` is a layout's (bootc's), else the root's own: in the subvolume `rootflags=subvol=` names, or where the root's
  `/etc/fstab` mounts it from.
- `/usr/lib/modules/<release>/` (`/lib/modules/<release>/` where only that is there), empty, in a root installed from
  packages: `psboot-install kernel` makes one for each
  bundle, the bundle's unit where it can, and that binds its modules to it. Without it, as in an image, the unit binds
  the modules over all of `/usr/lib/modules`.
- In the OS: `psboot-kernel-update.service` runs `/run/psboot-kernel/update kernel`, not where `/var/lib` is in memory
  (a live image). `psboot-kernel-staged.path` starts it when `/run/ostree/staged-deployment` or
  `/run/composefs/staged-deployment` changes, `psboot-kernel-due.timer` five minutes after a start with
  `/var/lib/psboot/kernel.due`, an empty file: made for each staged image, and by an install whose variant is still to
  come, and removed by an update that ends well with no image staged. A drop-in of `bootc-fetch-apply-updates.service`
  stages the image and waits for that update before the unit's own command restarts. `psboot-kernel-update.timer`, daily,
  and `bootc-fetch-updates.timer` are off until enabled. `update` is `PSBOOT_BUNDLE_UPDATER=`: psboot-install or
  ps5-install. Its service lets it write below `/var/lib/psboot`, in `/usr/lib/modules` and in a `/tmp` of its own,
  nowhere else; `psboot/kernel/` on psboot's partition it makes by a mount of its own.
- Modules of a system extension for the bundle's kernel, in `/usr/lib/modules/<release>/extra` and `updates`, are copied
  to `updates/below` of the bundle's whenever `systemd-sysext.service` starts or reloads, by a drop-in of that.
- systemd's files are in the archive's `usr/lib/psboot-kernel/run/systemd/` and nowhere else below `run/`: where the root's
  init is not systemd (`/sbin/init`, or the entry's `init=`), psboot adds `usr/lib/psboot-kernel/init` to the archive and
  `rdinit=` with it to the arguments, which takes that directory away, runs `usr/lib/psboot-kernel/initrd.sh` with an
  empty `/run` mounted, then the initramfs' `/init`. Such a system runs `/run/psboot-kernel/os.sh` before it loads modules
  and in the background, once it is up, `/run/psboot-kernel/good.sh`, or `up.sh` there for updates too; `psbootctl setup`
  writes OpenRC's services for the three, `up.sh`'s in no runlevel.
- What a platform does once a bundle came up good is its hook's, at `good`. What that has to wait for besides is an
  `After=` in a drop-in of `psboot-kernel-hook.service`, among `PSBOOT_BUNDLE_RUN=`'s files.
- Programs in the archive's `usr/lib/psboot-kernel/run/psboot-kernel/bin/` (`PSBOOT_BUNDLE_RUN=`'s, and psbootctl with
  `PSBOOT_BUNDLE_PSBOOTCTL=`) are in `/run/psboot-kernel/bin/` in the OS, with SELinux's label of `/usr/bin/true`.
- Boot counting: a deployment without its own `psboot-bless.service` is counted when it boots the bundle and `units`
  names one, in `kernel.previous` too where that is.
- `psbootctl setup [ROOT]` runs `update kernel [ROOT]` in a system on a bundle, else `kernel [ROOT]` of
  `usr/lib/psboot/psboot-install` in psboot.efi's initramfs, with `--config` and `etc/psboot/install.conf` when that is
  there. A platform with an installer of its own has a link to it at that path. Without ROOT it then runs the
  bundle's `hook setup /`, when there is one.

## Installer protocol, 2

Between psboot's menu ("Install from bootc", "Partition", "Update psboot") and an installer (psboot-install,
the PS5's ps5-install), and between `auto` and its progress page. The words are in `psboot_images::installer` and
`psboot_images::settings`.

| What | Form | From | To |
|---|---|---|---|
| Settings | A file of `key=value` lines (below), mode 0600: `/run/psboot-install.conf` (psboot), `/run/psboot-ps5-install.conf` (the PS5) | The menu, the PS5's payload | The installer, by `--settings` |
| Command | `auto LABEL=<label> --settings FILE [--net IFACE]`; `store --to DEV [--live] -- IMAGE`; psboot-install only: `remove DRIVE N --name NAME -y [--esp PART]`, `repair DRIVE -y`, `partitioner`, then `partition DRIVE`, `update --esp PART [--check] [--net IFACE]` | The menu | The installer |
| Log | Lines on stdout and stderr, each `<program>: <text>` | The installer | The menu's screen |
| Step | `<program>: step: TEXT` | The installer | The menu's screen |
| Progress | `<program>: progress: N% DETAIL` (N of 100, a tenth at most), or `<program>: progress: DETAIL` | The installer | The menu's screen |
| Warning | `<program>: warning: TEXT`: what went wrong without stopping it, shown once it ended; a reader that does not know it keeps it as a line of the log | The installer | The menu's screen |
| Stopped | `<program>: stopped: TEXT`: it ended because Cancel asked it to; for `auto`, TEXT says what is on the drive now | The installer | The menu's screen |
| Update | `<program>: update: now VERSION PATH`, `update: new BYTES PATH`, `update: changed BYTES PATH` (BYTES `?` when not known), `update: download BYTES`, `update: version OLD NEW PATH` (OLD `-` when not known) | psboot-install update | "Update psboot" |
| Exit status | 0 done; 2 `auto` found no network; 64 a usage error; any other failed | The installer | The menu |
| Cancel | The file `/run/psboot-install.cancel`: `auto`, `store` and `update` stop at their next safe point | The menu, the progress page | The installer |
| Whole log | `/tmp/psboot-install.log`, written by `auto` | psboot-install | The menu's failure page names it; the progress page |
| Progress page | `serve-log`: HTTP on port 8085, each request with `?token=` (`/run/psboot-install.token`); `/log.txt`, `/kernel.txt`, `/cancel`, `/reboot` | psboot-install, where the platform asks for it (the PS5) | A browser |

The settings' keys (`psboot_images::settings`). The first line of a key counts; an empty value is none.

| Key | Meaning |
|---|---|
| `image` | The image's reference. |
| `target` | The drive by the platform's name for it (ps5: `m2`, `usb`), or `free`: a new partition in a drive's free space, or `part`: `root_part` of a drive. |
| `drive`, `drive_size` | The drive by the kernel's name (`sda`) and its size in bytes; refused when they do not name one disk. |
| `usb_size` | The USB drive of this many bytes, partitioned when it is not yet. |
| `usb_data_gib` | A data partition of this many GiB at the end of a USB drive partitioned for the install. |
| `size_gib` | With `target=free`: the new partition's GiB; none, all of the free space. |
| `root_part`, `home_part` | With `target=part`: the GUID of the partition for the root, which is erased, and of one mounted as `/home` (ext4, btrfs, xfs), which is not; none, `/home` is in the root. |
| `label`, `filesystem`, `backend` | The root's label, file system (`ext4`, `btrfs`, `xfs`) and bootc backend (`ostree`, `composefs`); empty, the defaults. |
| `esp` | With `target=free` or `part` and a backend with boot files on an ESP: psboot's ESP (`/dev/nvme0n1p4`), never formatted. |
| `runtime` | Another installer runtime than the one the installer pins, `<repository>@sha256:<hex>`. |
| `dryrun` | Anything but `0`: look up the drive, image stores, the network and the registries only. |
| `time` | Unix seconds when the settings were written. |
| `wifi_ssid`, `wifi_psk` | The Wi-Fi to join. |

psboot-install's own config, `/etc/psboot/install.conf` in psboot's initramfs (the install set's
`PSBOOT_INSTALLER_CONF`), has the same form: `update=` (an https:// directory with psboot's ESP files and their
`SHA256SUMS`), `kernel=`, `native=`, `variants=` and `signer=` (the kernel bundle), and `image=REFERENCE NAME` lines,
the images psboot's menu names in place of its own (`crates/lib/psboot-images/src/known`). Every line is optional.

The partitioning tool, `ghcr.io/<owner>/psboot-partitioner` (`build/partitioner`, `partitioner.pin` beside
`runtime.pin`), is an artifact as the runtime is. psboot-install runs its `/usr/libexec/psboot-partitioner` chrooted,
with the machine's `/dev`, `/proc`, `/sys` and `/usr/lib/modules`, on the disk `PSBOOT_DISKS` names (`/dev/nbd0`),
until it exits, and keeps it unpacked in RAM until an install starts. `PSBOOT_OTHERS` has a line for each partition on
it that is not Linux's: its GUID, a space, and what to say before it is deleted; nothing for one that has to stay.
Until it is deleted, writes to it fail.

## connection.json, 1

Bluetooth pairings and Wi-Fi networks handed to psboot (`crates/loader/psboot/src/connection.rs`).

| Where | Put there by | Read by |
|---|---|---|
| `/psboot/connection.json` in psboot's initramfs | A loader: the PS5's payload (pairings and networks), its warm reboot (pairings only) | psboot; ps5-install (`auto` joins its first network) |
| `psboot/connection.json` in psboot's directory | The user | psboot, from its copy `/etc/psboot/connection.json` (at most 1 MiB, mode 0600) |

| Key | Type | Meaning |
|---|---|---|
| `version` | number | `2`, the file's own number, which psboot does not read; this contract's is 1. |
| `devices` | list | Pairings: `peer` (`AA:BB:CC:DD:EE:FF`), `key` (the link key, 32 hex digits), `type` (link key type, 0 to 8, default 4), `name` (optional). |
| `networks` | list | `ssid`, and `psk` (the passphrase; absent: an open network). |

- psboot reads both files, `networks` only where it has Wi-Fi: with its plugin (`psboot-<arch>-wifi.psb`), or built in.
  A peer or network in the initramfs's wins over the same one in the directory's. An entry it cannot read is left out.
- psboot never writes the file, makes no pairing, and never reads or writes the booted system's own Wi-Fi settings
  or Bluetooth pairings. Before it boots an OS on its own kernel it deletes `/psboot/connection.json`,
  `/etc/psboot/connection.json` and `/etc/psboot/authorized_keys`.

## psboot-build's sets, 1

What psboot's initramfs and each plugin hold: `crates/tools/psboot-build/sets/<name>/` (`Set::parse` in psboot-build).

- `<name>/set`: lines `dir <path>` (modules under `kernel/<path>` and below), `files <path>` (the modules right in
  it), `module <name>`, `always <module>` (loaded whatever the devices), `bin <VARIABLE> <path>` (a program, mode
  0755) and `conf <VARIABLE> <path>` (a file, 0644). `#` starts a comment.
- `unmenued nothing` in it: a boot without a menu needs nothing of the plugin; `unmenued linux`: only psboot's Linux
  does something with it then, which psboot-stub does without. psboot-build ends the plugin, before its signature, with
  that as a skippable zstd frame: `0x184d2a50`, the length (4 bytes each, little-endian) and `psboot unmenued <word>`.
  Without the line a boot may need it.
- `<name>/files/`: copied as they are, with their modes. `files/init` in the initramfs replaces psboot's `/init`.
- `base` and `base-<arch>` are always in the initramfs; `PSBOOT_WITH=` names the other sets in it. Each other set is a
  plugin, `psboot-<arch>-<set>.psb` (`PSBOOT_PLUGINS=` names the only ones to make). A set whose programs are not all
  given makes no plugin.
- `PSBOOT_SETS_DIR=<dir>`: each set there replaces the built-in one of its name, or is added (the PS5's stage-1
  replaces `base`).

| Set | Programs and files it takes (`VARIABLE`: path) |
|---|---|
| `apple` | `PSBOOT_APPLE`: `usr/lib/psboot/plugins/apple.so` |
| `base` | |
| `base-aarch64` | |
| `base-x86_64` | |
| `bootc` | `PSBOOT_BOOTC`: `usr/lib/psboot/plugins/bootc.so`, `PSBOOT_LIVE`: `usr/lib/psboot/live` |
| `bt` | |
| `files` | `PSBOOT_FILES`: `usr/lib/psboot/plugins/files.so` |
| `https` | `PSBOOT_HTTPS`: `usr/lib/psboot/plugins/https.so` |
| `install` | `PSBOOT_INSTALLER`: `usr/lib/psboot/psboot-install`, `PSBOOT_INSTALLER_CONF`: `etc/psboot/install.conf` |
| `keymap` | |
| `live` | `PSBOOT_LIVE`: `usr/lib/psboot/live` |
| `logo` | `PSBOOT_LOGO`: `usr/share/psboot/logo.png` |
| `net` | |
| `pad` | |
| `remote` | `DROPBEAR`: `usr/sbin/dropbear` |
| `uefi` | `UBOOT_SHIM`: `usr/lib/psboot/uboot-shim` |
| `wifi` | `WPA_SUPPLICANT`: `usr/sbin/wpa_supplicant` |
| `windows` | `PSBOOT_WINDOWS`: `usr/lib/psboot/plugins/windows.so`, `PSBOOT_WINPE`: `usr/lib/psboot/winpe.exe` |

## Build scripts

What the other repositories run of psboot's checkout, and the inputs they set. Each script's header, and
`psboot-build` without arguments, list the rest.

| Command | Inputs set by other repositories | Gives | Run by |
|---|---|---|---|
| `build/psboot.sh x86_64\|aarch64 <kernel-out> <out>` | `PSBOOT_WITH`, `PSBOOT_HOSTAP`, `PSBOOT_FEATURES`, psboot-build's (`PSBOOT_INSTALLER`, `PSBOOT_INSTALLER_CONF`, `PSBOOT_LOGO`) | `<out>/psboot-<arch>.zip` and the release's files | platforms asahi/build.sh |
| `build/kernel.sh <out>` | `KERNEL_TREE`, `KERNEL_CONFIG` | `<out>/lib/modules/<kver>/` | platforms asahi/build.sh |
| `build/hostap.sh <out>` | | `<out>/wpa_supplicant`, `<out>/hostapd` | platforms asahi/build.sh |
| `build/install.sh x86_64\|aarch64` | `PSBOOT_FEATURES` | `target/<arch>-unknown-linux-musl/release/psboot-install` | platforms asahi/build.sh |
| `uefi/build.sh <out> [x86_64\|aarch64]` | `SHIM`; `KEPT`, `UBOOT_REPO`, `UBOOT_REV`, `UBOOT_PATCH`, `UBOOT_DEFCONFIG`, `UBOOT_CONFIG`, `UBOOT_BOOTCMD`, `UBOOT_TARGET` | `<out>`: uboot-shim, or (aarch64) U-Boot | platforms ps5/stage1/build.sh, platforms asahi/build.sh |
| `sh .github/rust.sh`, in the checkout | | Rust as rust-toolchain.toml names it | platforms asahi.yml |
| `psboot-build <psboot> <tree> <out>` | `PSBOOT_SETS_DIR`, `PSBOOT_INITRD_ONLY`, `PSBOOT_WITH`, `PSBOOT_PLUGINS`, `PSBOOT_NAME`, `PSBOOT_BUSYBOX`, the sets' variables | `<out>/<NAME>.initrd` | platforms ps5/stage1/mkinitramfs.sh |
| `psboot-build bundle <modules> <out>` | `PSBOOT_BUNDLE_` and `NATIVE`, `CMDLINE`, `FIRMWARE`, `RUN`, `UPDATER`, `PSBOOTCTL`, `EFI`, `ESP`, `FILES`, `IMAGE`, `SIGNER` | The kernel bundle in `<out>` | platforms ps5/kernel/bundle.sh, platforms asahi/bundle.sh |
| `psboot-build cmdline` | | The kernel arguments psboot-build puts in a UKI | platforms asahi/build.sh |

`PSBOOT_MACHINE=<word>` (for psboot-build and what runs it; `.psbmach:<word>` for `psboot-build uki`) names the machine
a platform's psboot.efi is for, such as `ps5`: `psbootctl update` replaces it only with one of the same word. One
without a word takes any newer one.

platforms' asahi/build.sh keys its kernel cache on `kernel/aarch64.config` and `build/kernel.sh`.

## The platform API

psboot's crates as Rust libraries. psboot owns them; they have no version and are not published.

| Repository | Manifest | psboot's crates it uses |
|---|---|---|
| platforms | `ps5/Cargo.toml` (its workspace) | `psboot`, `psboot-blk`, `psboot-bootc-layout`, `psboot-formats`, `psboot-images`, `psboot-install`, `psboot-registry`; for its tests `psboot-test` |
| platforms | `ps5/payload/Cargo.toml` | `psboot-bootc-layout`, `psboot-formats`, `psboot-images`, `psboot-logo`, `psboot-registry`; for its tests `psboot-test` |
| platforms | `ps5/shim/Cargo.toml` | `uboot-shim` (`uefi/`) |

`asahi/` builds psboot's programs and uses none of its crates.

- A platform's loader takes psboot's items from the root of `psboot`, its installer from the root of
  `psboot-install`; both re-export what a platform needs of psboot's other crates.
- A platform's installer program is `psboot_install::main_with(platform, program)`: the command line, the commands
  every installer has, the words it runs its own program with and the copy in the runtime are psboot-install's.
- An image is a reference everywhere (`psboot_registry::Reference`): a platform keeps no list of images and asks for
  none. The names for some are `psboot_images::known::builtin()`'s, or those a platform gives (`known::read`), and any
  other image is called by its reference (`known::name`).
- The runtime and the partitioning tool are `psboot_images::pins`', in the program by digest. A platform that builds
  with others sets `PSBOOT_INSTALL_RUNTIME` and `PSBOOT_INSTALL_PARTITIONER`; one that pins artifacts of its own
  (the PS5's boot files) does it in its own build.
- What uboot-shim leaves in memory is in 1 MiB at 8 MiB that no OS gets (`uefi/src/layout.rs`). From the bottom: the page
  tables and the GDT U-Boot keeps, the firmware's memory map, the page of slots (`uefi/src/slots.rs`), the platform's
  hook (`FREE`, 64 KiB), `SCRATCH` (64 KiB, the platform's, for the OS to read) and U-Boot's first stack. A platform's
  shim crate and a U-Boot script (`UBOOT_BOOTCMD`, `@NAME@`) name a slot, never its address; `slots::PLATFORM`
  (16 bytes) is the platform's own.
- A platform's hook is `extern "C" fn(argc: i32, argv: *const *const u8) -> i64` (System V's ABI), called on the
  caller's stack at each step, a digit in `argv[1]`. All its code is in `.text.hook`, with no calls or `%rip` addressing:
  it runs copied. U-Boot (`preboot.cmd`, `bootcmd.cmd`) calls it, then psboot-stub, but not under Secure Boot:

  | Step | From U-Boot | From psboot-stub |
  |---|---|---|
  | 1 | Its devices are up | It starts |
  | 2 | The boot script starts | Drivers and addons are loaded |
  | 3 | An ESP image's block device exists | The initrd and the DeviceTree are ready |
  | 4 | The initrd is an ESP image | The kernel is loaded |
  | 5 | The ESP image is on its block device | The kernel starts |
  | 6 | Its `BOOTX64.EFI` is looked for | psboot-stub ends: the kernel returned, or did not start |
  | 7 | The EFI program starts | |
  | 0 | Nothing in the initrd started: the disks are searched | |

- The ACPI tables of `Platform.acpi` are in the memory map as runtime memory, so that Linux hands them on across kexec.
- platforms pins one psboot commit for both platforms, in `psboot.rev` and `ps5/`'s three `Cargo.lock` files; its
  `bump` workflow moves the pin to psboot's main.
- Any `pub` item may change at a pin bump. A psboot pull request that moves, renames or removes a `pub` path
  platforms uses lists, under "pin bump", each platforms file to change with the old and the new path.
- tests.yml's `platforms` job checks `ps5/`'s workspace on platforms' main with a pull request's crates. A failure is a
  warning on the pull request, not a failed check.
- The plugin ABI is not part of it: third-party plugins depend on it, and [plugin-abi.md](plugin-abi.md) says what they
  can count on.
