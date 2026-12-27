# psboot

<p align="center"><img src=".github/logo-readme.svg" alt="" width="185"></p>

PSBoot is a Pluggable Substrate Bootloader: a Linux kernel and a small initramfs that find the BLS entries and
unified kernel images on every disk (LUKS and LVM included, all read-only), show a menu, and kexec the one picked.

- It aims to be compatible with systemd-boot: it boots what systemd-boot would, reads `loader.conf`, takes its keys,
  keeps the Boot Loader Interface for `bootctl` and `systemctl`, and gives a UKI what systemd-stub would. Where it
  does otherwise and [docs/systemd-boot.md](docs/systemd-boot.md) does not say so, that is a bug.
- It is inspired by BURG, and aims to take BURG's themes as they are:
  [docs/themes.md](docs/themes.md).

A machine that needs a kernel and firmware of its own has its repository:
[psboot-ps5](https://github.com/psboot-dev/psboot-ps5) for the PlayStation 5,
[psboot-asahi](https://github.com/psboot-dev/psboot-asahi) for Apple Silicon Macs.

## Install

To try it, unpack `psboot-x86_64.zip` of the [newest release](https://github.com/psboot-dev/psboot/releases/latest)
onto a FAT USB drive. Next to another boot loader, from Linux, the `.efi` installs itself:

```sh
curl -LO https://github.com/psboot-dev/psboot/releases/latest/download/psboot-x86_64.efi
curl -LO https://github.com/psboot-dev/psboot/releases/latest/download/SHA256SUMS
sha256sum --ignore-missing -c SHA256SUMS
sudo sh psboot-x86_64.efi install
```

Or from a package, on Fedora and EL 9 and 10:

```sh
sudo dnf copr enable eseiker/psboot
sudo dnf install psboot
sudo psbootctl install
```

Updates, the way back and the menu's keys: [docs/install.md](docs/install.md).

## Documentation

| | |
|---|---|
| [docs/install.md](docs/install.md) | installing, packages, updates, the menu's keys, what psboot writes to a disk |
| [docs/files.md](docs/files.md) | the files of a release, and its versions |
| [docs/options.md](docs/options.md) | `psboot.*` options, `loader.conf`, boot counting, `psbootctl` |
| [docs/systemd-boot.md](docs/systemd-boot.md) | where psboot is not as systemd-boot |
| [docs/themes.md](docs/themes.md) | themes, psboot's own and BURG's |
| [docs/plugins.md](docs/plugins.md) | the plugins, network boot and what is trusted there, `connection.json` |
| [docs/plugin-abi.md](docs/plugin-abi.md) | writing a plugin |
| [docs/kernel-bundle.md](docs/kernel-bundle.md) | another kernel for an image as it comes, on a machine that needs its own |
| [docs/installer.md](docs/installer.md) | the installer and live images of a platform's psboot |
| [docs/firmware.md](docs/firmware.md) | without UEFI (uboot-shim), and in a browser |
| [docs/contracts.md](docs/contracts.md) | what psboot shares with the platform repositories |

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
`plugins`, `remote`, `svg`, `uefi` and `wifi` are its built-in plugins; `install` and `live` are in
[docs/installer.md](docs/installer.md).

What psboot shares with psboot-ps5 and psboot-asahi is in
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
`kernel/version`, unmodified, with `kernel/<arch>.config`) and BusyBox (GPL-2.0-only: `build/versions`' commit, configured by `build/busybox.sh`); the
remote plugin Dropbear (MIT, parts BSD-2-Clause and public domain: its `LICENSE` at `build/versions`' commit).
unkernel's SDK is MIT and its kernel GPL-2.0. The logo's Tux is Larry Ewing's, drawn in vector by Garrett LeSage
([garrett/Tux](https://github.com/garrett/Tux), CC0) and flattened. The word psboot of uboot-shim's BGRT
(`crates/lib/psboot-logo/bgrt.svg`) is in Terminus Font Bold (OFL-1.1), psboot-ui's 10x18, its pixels as squares, "ps"
in the logo's amber. The Apple and Windows logos on macOS' and
Windows' icons (`crates/loader/psboot-ui/icons`) are [Simple Icons](https://simpleicons.org)' paths (CC0; Windows' from
12.0.0, the last that has it); they are Apple's and Microsoft's trademarks, there only to name what an entry starts.
