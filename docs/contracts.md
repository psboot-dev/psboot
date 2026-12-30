# Contracts between psboot and the other repositories

What psboot shares with [platforms](https://github.com/psboot-dev/platforms): the image store, the installer protocol,
`connection.json`, psboot-build's sets, the build scripts' command lines and the platform API. This file is the one
place that states them. The kernel bundle and the install method are platforms' own
([bundle.md](https://github.com/psboot-dev/platforms/blob/main/docs/bundle.md), [installer.md](https://github.com/psboot-dev/platforms/blob/main/docs/installer.md)).

## Versioning

- The numbers are here only.
- Only a breaking change raises a number: a key, option, step or file removed or renamed, a meaning or type
  changed, or something added that the other side must understand to work.

## Image store, 2

`psboot/images/` at the top of a FAT, exFAT or ext4 partition of a USB drive: OCI image layouts, one a directory. An
installer's `store` and the PS5's payload write it (`psboot_registry::store`); psboot's menu and the installers read
it (`psboot_images::store`).

| Directory | Holds |
|---|---|
| `<name>-<tag>-<12 hex>/`, or any other name | An image: one manifest, for one machine. `index.json` names it by the reference it was stored by (`org.opencontainers.image.ref.name`, with registry and tag), and gives its `platform` where it is known. `skopeo copy docker://IMAGE oci:DIR:IMAGE` writes the same. |
| `runtime-<12 hex>/` | An installer runtime by its index's digest: `index.json` names the index, then the index's manifest for each architecture stored there. |
| `kernel-<12 hex>/` | A platform's artifact: the kernel bundle. |

- The 12 hex digits are the first of the digest. A directory without `index.json` is a download cut short, which the
  next one goes on from.
- `live/` in an image's directory: its live files (`psboot_images::live`).
- An image is found by its reference, or by its digest when it is named by one. It is installed by the runtime its
  installer pins when a store has it, else by one stored for this machine: no network is needed.

## Installer protocol, 2

Between psboot's menu ("Install from bootc", "Partition") and an installer (psboot-install, the PS5's
ps5-install), and between `auto` and its progress page. The words are in `psboot_images::installer` and
`psboot_images::settings`.

| What | Form | From | To |
|---|---|---|---|
| Settings | A file of `key=value` lines (below), mode 0600: `/run/psboot-install.conf` (psboot), `/run/psboot-ps5-install.conf` (the PS5) | The menu, the PS5's payload | The installer, by `--settings` |
| Command | `auto LABEL=<label> --settings FILE [--net IFACE]`; `store --to DEV [--live] -- IMAGE`; `partitioner`, then `partition DRIVE` (ps5-install: `[--erase --yes]`); `clock`; psboot-install only: `remove DRIVE N --name NAME -y [--esp PART]`, `repair DRIVE -y` | The menu | The installer |
| Log | Lines on stdout and stderr, each `<program>: <text>` | The installer | The menu's screen |
| Step | `<program>: step: TEXT` | The installer | The menu's screen |
| Progress | `<program>: progress: N% DETAIL` (N of 100, a tenth at most), or `<program>: progress: DETAIL` | The installer | The menu's screen |
| Warning | `<program>: warning: TEXT`: what went wrong without stopping it, shown once it ended; a reader that does not know it keeps it as a line of the log | The installer | The menu's screen |
| Stopped | `<program>: stopped: TEXT`: it ended because Cancel asked it to; for `auto`, TEXT says what is on the drive now | The installer | The menu's screen |
| Exit status | 0 done; 2 `auto` found no network; 64 a usage error; any other failed | The installer | The menu |
| Cancel | The file `/run/psboot-install.cancel`: `auto`, `store` and `partitioner` stop at their next safe point; the others do not read it | The menu, the progress page | The installer |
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
`PSBOOT_INSTALLER_CONF`), has the same form. psboot reads its `image=REFERENCE SYSTEM / DESKTOP` lines, the images its menu names in
place of its own (`crates/lib/psboot-images/src/known`), and no other.

`psbootctl setup [ROOT]` runs `setup [ROOT] [--force]` of `usr/lib/psboot/psboot-install` in psboot.efi's initramfs, with
`--config` and `etc/psboot/install.conf` when that is there. A platform with an installer of its own has a link to it at
that path.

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

## psboot/kept-by, 1

On an ESP, by a platform's tool that boot code outside UEFI depends on: a BIOS PC's MBR knows where `psboot.efi` is on
the disk. Its first word is the tool's name, `psboot-bios`. Then `psbootctl install`, `update` and `remove` leave
`EFI/psboot/psboot.efi` and `psboot/linux-<arch>.efi` as they are and name the tool, which takes the same three
commands.

## psboot.efi in two files

A psboot.efi without a `.linux` section, whose `.osrel` starts with the line `ID=psboot`, reads
`psboot/linux-x86_64.efi` or `psboot/linux-aarch64.efi` (`psboot_formats::uki::LINUX`) on the partition it is on: a PE
image with `.osrel` of the same first line, `.linux` and `.initrd`, which the firmware or shim has to take under Secure
Boot. The command line and the kernel's release are psboot.efi's own. `psboot_formats::pe::join` makes one file of
the two, unsigned. A psboot.efi with a `.linux` never looks for the file: a platform's stays one.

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
| `wifi` | `WPA_SUPPLICANT`: `usr/sbin/wpa_supplicant` |
| `windows` | `PSBOOT_WINDOWS`: `usr/lib/psboot/plugins/windows.so`, `PSBOOT_WINPE`: `usr/lib/psboot/winpe.exe` |

## Build scripts

What the other repositories run of psboot's checkout, and the inputs they set. Each script's header, and
`psboot-build` without arguments, list the rest.

| Command | Inputs set by other repositories | Gives | Run by |
|---|---|---|---|
| `build/psboot.sh x86_64\|aarch64 <kernel-out> <out>` | `PSBOOT_WITH`, `PSBOOT_HOSTAP`, `PSBOOT_CRATE`, `PSBOOT_BUILD_ID`, `PSBOOT_RELEASE`, `PSBOOT_LICENSE_KERNEL`, `PSBOOT_LICENSES`, psboot-build's (`PSBOOT_INSTALLER`, `PSBOOT_INSTALLER_CONF`, `PSBOOT_LOGO`) | `<out>/psboot-<arch>.zip` and the release's files | platforms asahi/build.sh |
| `build/kernel.sh <out>` | `KERNEL_TREE`, `KERNEL_CONFIG` | `<out>/lib/modules/<kver>/` | platforms asahi/build.sh |
| `build/hostap.sh <out>` | | `<out>/wpa_supplicant`, `<out>/hostapd` | platforms asahi/build.sh |
| `sh .github/rust.sh`, in the checkout | | Rust as rust-toolchain.toml names it | platforms asahi.yml, bundle.yml, web/psboot.sh |
| `psboot-build <psboot> <tree> <out>` | `PSBOOT_SETS_DIR`, `PSBOOT_INITRD_ONLY`, `PSBOOT_WITH`, `PSBOOT_PLUGINS`, `PSBOOT_NAME`, `PSBOOT_BUSYBOX`, the sets' variables | `<out>/<NAME>.initrd`, and with `PSBOOT_SPLIT=1` the UKI as `<NAME>-stub.efi` and `linux-<arch>.efi` too | platforms ps5/stage1/mkinitramfs.sh |
| `psboot-build uki <stub> <out> <section>:<text>\|<section>:@<file>...` | `PSBOOT_BUILD_ID`, `PSBOOT_RELEASE`, `PSBOOT_MACHINE` | `<out>`, a UKI, psboot's own without an `.osrel`; with `-` for the stub, a PE image that starts nothing by itself, as psboot's Linux is | platforms bundle/tests/psboot.sh, bundle/tests/classic.sh, ps5/stage1/mkinitramfs.sh |
| `psboot-build cmdline` | | The kernel arguments psboot-build puts in a UKI | platforms asahi/build.sh |
| `tests/qemu/{setup,images,disks,run}.sh` (sourced), `tests/pull.sh`, `tests/bootc-install.sh`, `.github/apt.sh` | `PSBOOT`, `TREE`, `OUT`, `HERE`, `BUSYBOX`, `W`, the functions `t` and `b`, and what `run.sh`'s header lists | Test runs. All of it may change at a pin bump | platforms bundle/tests/, web/bootc.sh, its workflows |

`PSBOOT_MACHINE=<word>` (for psboot-build and what runs it) names the machine a platform's psboot.efi is for, such as
`ps5`: `psbootctl update` replaces it only with one of the same word. One without a word takes any newer one.
`psboot-build uki` gives a UKI that word, the version and an `.osrel`, which psbootctl asks for, unless it is given an
`.osrel`.

platforms' asahi/build.sh keys its kernel cache on `kernel/aarch64.config` and `build/kernel.sh`.

## The platform API

psboot's crates as Rust libraries. psboot owns them; they have no version and are not published.

| Repository | Manifest | psboot's crates it uses |
|---|---|---|
| platforms | `Cargo.toml` (its workspace) | `psboot`, `psboot-blk`, `psboot-bootc-layout`, `psboot-bt`, `psboot-build`, `psboot-chain`, `psboot-clock`, `psboot-core`, `psboot-formats`, `psboot-images`, `psboot-mklive`, `psboot-net`, `psboot-registry`, `psboot-rt`, `psboot-squashfs`; for its tests `psboot-shim` |
| platforms | `ps5/payload/Cargo.toml` | `psboot-bootc-layout`, `psboot-formats`, `psboot-images`, `psboot-logo`, `psboot-registry`, `psboot-shim` |
| platforms | `uefi/Cargo.toml` | `psboot-logo`, `psboot-shim` |

- A platform's plugin that boots another kernel for an entry (platforms' `bundle/boot`) says so by
  `Plugin::other_kernel`. A directory of its own in psboot's, `psboot/kernel/`, keeps psboot-stub, which has no plugins,
  from starting an entry itself.
- An image is a reference everywhere (`psboot_registry::Reference`): a platform keeps no list of images and asks for
  none. The names for some are `psboot_images::known::builtin()`'s, or those a platform gives (`known::read`), and any
  other image is called by its reference (`known::named`).
- What platforms' uboot-shim leaves in memory for psboot-stub is in 1 MiB at 8 MiB that no OS gets: `psboot-shim` has the
  addresses and magics both sides use, and the shim checks its own layout against them when it is built.
- A platform's hook is `extern "C" fn(argc: i32, argv: *const *const u8) -> i64` (System V's ABI), called on the
  caller's stack at each step, a digit in `argv[1]`. All its code is in `.text.hook`, with no calls or `%rip` addressing:
  it runs copied. U-Boot calls it, then psboot-stub, but not under Secure Boot:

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
- platforms pins one psboot commit for all of it, in `psboot.rev` and its three `Cargo.lock` files; its
  `bump` workflow moves the pin to psboot's main.
- Any `pub` item may change at a pin bump. A psboot pull request that moves, renames or removes a `pub` path
  platforms uses lists, under "pin bump", each platforms file to change with the old and the new path.
- tests.yml's `platforms` job checks platforms' three workspaces, on its main, with a pull request's crates. A failure is
  a warning on the pull request, not a failed check.
- The plugin ABI is not part of it: third-party plugins depend on it, and [plugin-abi.md](plugin-abi.md) says what they
  can count on.
