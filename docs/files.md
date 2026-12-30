# Files

The [newest release](https://github.com/psboot-dev/psboot/releases/latest) and the
[nightly release](https://github.com/psboot-dev/psboot/releases/tag/nightly), built from each push to main, have one
archive for x86_64 and one for arm64, `psboot-<arch>.zip`, unsigned, and their sha256s in `SHA256SUMS` (which the nightly
release replaces after them: one that does not match it is newer). It is what an ESP of psboot's own needs, to
unpack at its top ([beside another loader](install.md)):

| In `psboot-<arch>.zip` | |
|---|---|
| `EFI/BOOT/BOOT<X64\|AA64>.EFI` | `psboot-<arch>-stub.efi`, below: psboot.efi |
| `psboot/linux-<arch>.efi` | psboot's Linux, below, which psboot.efi starts when it needs it; without it psboot.efi is a [boot loader by itself](systemd-boot.md#without-psboots-linux) |
| `psboot/plugins/` | the [plugins](plugins.md) that are not in it |
| `psboot/LICENSES` | below |

The single files are in `ghcr.io/psboot-dev/psboot:latest` (`podman artifact pull`), also tagged with the commit's first
12 digits (a pull request's from this repository: its head commit's, and `pr-<n>`), for x86_64 and arm64, unsigned:

| File | |
|---|---|
| `psboot-<arch>.efi` | a unified kernel image, for UEFI: psboot in one file, as network boot takes it, with the `bt`, `keymap`, `net` and `pad` plugins in it; its command line `quiet loglevel=3` (which psboot does not pass on to what it boots), so the screen stays the firmware's until psboot draws on it |
| `psboot-<arch>-stub.efi`, `linux-<arch>.efi` | the same as two files: psboot-stub, which the firmware loads at every boot, and the kernel and initramfs, which it reads from `psboot/` of the partition it is on. Under Secure Boot both are to be signed (`psboot-build` does with `PSBOOT_SIGN_KEY`) |
| `psboot-<arch>.linux`, `.initrd` | for what starts a kernel itself (SYSLINUX, U-Boot's extlinux.conf) |
| `psboot-<arch>-minimal.efi`, `-minimal.initrd` | disks, USB, input and file systems only |
| `psboot-<arch>-<name>.psb` | [plugins](plugins.md) |
| `psbootctl-<arch>` | installs and manages psboot from Linux ([Install](install.md)); each `psboot.efi` has it too |
| `psboot-<arch>.config` | the kernel's whole configuration |
| `LICENSES` | what the files carry, a line each with its version, licence and source, then the licence texts ([License](../README.md#license)) |
| `psboot-build-<arch>`, `psboot-stub-<arch>.efi`, `psboot-https-<arch>.so`, `psboot-live-<arch>` | static psboot-build, the UKIs' bare stub, the https plugin's program (`PSBOOT_HTTPS`) and the live /init (`PSBOOT_LIVE`, the live set's), for platform repositories |
| `psboot-rootfs.tar` | the units an OS image unpacks at its `/` ([`crates/tools/psbootctl/rootfs/`](../crates/tools/psbootctl/rootfs/)) |

A release is tagged `v<version>`, and its [release page](https://github.com/psboot-dev/psboot/releases) has the
same two archives. A build between releases has the version `<release>^<time>g<hash>` (its commit's),
which `psbootctl update` takes as newer than that release and older than the next. Before a release come
`v<version>-pre.<n>` and `v<version>-rc.<n>`, prereleases there; psboot writes them with a `~` for the `-`
(`0.2.0~pre.0`), which is older than the release.

RPMs of them: [Install, from a package](install.md#from-a-package).
