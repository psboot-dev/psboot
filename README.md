# psboot

<p align="center"><img src=".github/logo-readme.svg" alt="" width="185"></p>

PSBoot is a Pluggable Substrate Bootloader: a Linux kernel and a small initramfs that find the BLS entries and
unified kernel images on every disk (LUKS and LVM included, all read-only), show a menu, and kexec the one picked.

- It aims to be compatible with systemd-boot: it boots what systemd-boot would, reads `loader.conf`, takes its keys,
  keeps the Boot Loader Interface for `bootctl` and `systemctl`, and gives a UKI what systemd-stub would. Where it
  does otherwise and [docs/systemd-boot.md](docs/systemd-boot.md) does not say so, that is a bug.
- It is inspired by BURG, and aims to take BURG's themes as they are:
  [docs/themes.md](docs/themes.md).

The machines that need a kernel and firmware of their own, the PlayStation 5 and Apple Silicon Macs, are in
[platforms](https://github.com/psboot-dev/platforms).

## Install

To try it, unpack `psboot-x86_64.zip` of the [newest release](https://github.com/psboot-dev/psboot/releases/latest)
onto a FAT USB drive (arm64: `psboot-aarch64.zip`, with `BOOTAA64.EFI`). Hold Space at the start for
its menu. Next to another boot loader, from Linux, the `.efi` in it installs itself:

```sh
curl -LO https://github.com/psboot-dev/psboot/releases/latest/download/psboot-x86_64.zip
curl -LO https://github.com/psboot-dev/psboot/releases/latest/download/SHA256SUMS
sha256sum --ignore-missing -c SHA256SUMS
unzip psboot-x86_64.zip -d psboot
sudo sh psboot/EFI/BOOT/BOOTX64.EFI install
```

Or from a package, on Fedora and EL 9 and 10:

```sh
sudo dnf copr enable eseiker/psboot
sudo dnf install psboot
sudo psbootctl install
```

A BIOS PC, updates, the way back and the menu's keys: [docs/install.md](docs/install.md).

## Documentation

| | |
|---|---|
| [docs/install.md](docs/install.md) | installing, packages, updates, the menu's keys, what psboot writes to a disk |
| [docs/files.md](docs/files.md) | the files of a release and on ghcr.io, and the versions |
| [docs/options.md](docs/options.md) | `psboot.*` options, `loader.conf`, boot counting, `psbootctl` |
| [docs/systemd-boot.md](docs/systemd-boot.md) | where psboot is not as systemd-boot |
| [docs/themes.md](docs/themes.md) | themes, psboot's own and BURG's |
| [docs/plugins.md](docs/plugins.md) | the plugins, network boot and what is trusted there, `connection.json` |
| [docs/plugin-abi.md](docs/plugin-abi.md) | writing a plugin |
| [docs/installer.md](docs/installer.md) | the install menu and live images of a platform's psboot |
| [docs/firmware.md](docs/firmware.md) | without UEFI, and in a browser |
| [docs/contracts.md](docs/contracts.md) | what psboot shares with the platform repositories |

## Build

```sh
bash build/kernel.sh work/kernel
sh build/rust.sh x86_64
cargo run -p psboot-build -- target/x86_64-unknown-linux-musl/release/psboot work/kernel out
```

`build/psboot.sh x86_64 work/kernel out` builds what the release has, with the plugins' programs, as CI does
(its inputs at its top). The installer, the kernel bundle and the builds for the PS5 and Apple Silicon Macs are in
[platforms](https://github.com/psboot-dev/platforms), which has psboot as a component.

`psboot-build` without arguments prints its usage. What the initramfs and each plugin hold is a set in
`crates/tools/psboot-build/sets`: `<name>/files/` goes in as it is, with its modes (a `files/init` in the initramfs
replaces psboot's), and `<name>/set` lists its modules and programs (`Set::parse` in psboot-build).

`crates/loader/psboot`'s cargo features `bootc`, `bt`, `commands`, `handoff`, `install`, `live`, `luks`, `lvm`, `net`,
`plugins`, `remote`, `svg`, `uefi` and `wifi` are its built-in plugins; `install` and `live` are in
[docs/installer.md](docs/installer.md).

What psboot shares with platforms is in [docs/contracts.md](docs/contracts.md): the image store, the installer protocol,
`connection.json`, the sets, the build scripts' command lines, and the platform API (psboot's crates as platforms uses
them, changed at a pin bump).

## Test

`tests/qemu.sh` boots psboot in QEMU, `tests/direct.sh` psboot-stub beside systemd-boot, both in CI on every pull
request.

## License

[Apache-2.0](LICENSE). The release's and ghcr.io's `LICENSES` names every component their files carry, with its
licence and source. The menu's font is [Inter](https://rsms.me/inter/) (`crates/loader/psboot-ui/fonts`, OFL-1.1), the
log's over the boot logo [Terminus Font](https://terminus-font.sourceforge.net/) (`crates/loader/psboot-ui/fonts/terminus`,
OFL-1.1). The keymap plugin's layouts type what [xkeyboard-config](https://gitlab.freedesktop.org/xkeyboard-config/xkeyboard-config)'s
symbols of the same name do; its notices are `crates/tools/psboot-build/keymaps.COPYING`. The release's files and the images on ghcr.io also carry Linux (GPL-2.0-only: kernel.org's release in
`kernel/version`, unmodified, with `kernel/<arch>.config`) and BusyBox (GPL-2.0-only: `build/versions`' commit, configured by `build/busybox.sh`); the
remote plugin Dropbear (MIT, parts BSD-2-Clause and public domain: its `LICENSE` at `build/versions`' commit).
The logo's Tux is Larry Ewing's, drawn in vector by Garrett LeSage
([garrett/Tux](https://github.com/garrett/Tux), CC0) and flattened. The word psboot of the BGRT that platforms' uboot-shim makes
(`crates/lib/psboot-logo/bgrt.svg`) is in Terminus Font Bold (OFL-1.1), psboot-ui's 10x18, its pixels as squares, "ps"
in the logo's amber. The Apple and Windows logos on macOS' and
Windows' icons (`crates/loader/psboot-ui/icons`) are [Simple Icons](https://simpleicons.org)' paths (CC0; Windows' from
12.0.0, the last that has it); they are Apple's and Microsoft's trademarks, there only to name what an entry starts.
