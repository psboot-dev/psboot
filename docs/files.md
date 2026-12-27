# Files

The [newest release](https://github.com/psboot-dev/psboot/releases/latest), the
[nightly release](https://github.com/psboot-dev/psboot/releases/tag/nightly), built from each push to main (their
sha256s in `SHA256SUMS`, which the nightly release replaces after its files: a file that does not match it is newer),
and `ghcr.io/psboot-dev/psboot:latest`, also tagged with the commit's first 12 digits (`podman artifact pull`; a pull
request's from this repository: its head commit's, and `pr-<n>`), hold, for x86_64 and arm64, unsigned:

| File | |
|---|---|
| `psboot-<arch>.zip` | what an ESP needs, to unpack at its top (the release only): the `.efi` as `EFI/BOOT/BOOT<X64\|AA64>.EFI`, the plugins that are not in it in `psboot/plugins/`, `psboot/uboot-shim`, `psboot/LICENSES` |
| `psboot-<arch>.efi` | a unified kernel image, for UEFI, with the `bt`, `keymap`, `net` and `pad` plugins in it; its command line `quiet loglevel=3` (which psboot does not pass on to what it boots), so the screen stays the firmware's until psboot draws on it |
| `psboot-<arch>.linux`, `.initrd` | for what starts a kernel itself (SYSLINUX, U-Boot's extlinux.conf) |
| `psboot-<arch>-minimal.efi`, `-minimal.initrd` | disks, USB, input and file systems only |
| `psboot-<arch>-<name>.psb` | [plugins](plugins.md) |
| `psbootctl-<arch>` | installs and manages psboot from Linux ([Install](install.md)); each `.efi` has it too |
| `LICENSES` | what the files carry, a line each with its version, licence and source, then the licence texts ([License](../README.md#license)) |
| `psboot-build-<arch>`, `psboot-stub-<arch>.efi`, `psboot-https-<arch>.so`, `psboot-live-<arch>` | static psboot-build, the UKIs' stub, the https plugin's program (`PSBOOT_HTTPS`) and the live /init (`PSBOOT_LIVE`, the live set's), for platform repositories (ghcr.io only) |
| `psboot-install-<arch>` | static psboot-install, psboot's own installer, which puts a system in a drive's free space (`PSBOOT_INSTALLER`, the install set's, beside the platform's config, `PSBOOT_INSTALLER_CONF`), for platform repositories (ghcr.io only) |
| `psboot-rootfs.tar` | the units an OS image unpacks at its `/` ([`crates/tools/psbootctl/rootfs/`](../crates/tools/psbootctl/rootfs/); ghcr.io only) |

A release is tagged `v<version>`, and its [release page](https://github.com/psboot-dev/psboot/releases) has the
nightly release's files. A build between releases has the version `<release>+<time>g<hash>` (its commit's),
which `psbootctl update` takes as newer than that release and older than the next. Before a release come
`v<version>-pre.<n>` and `v<version>-rc.<n>`, prereleases there; psboot writes them with a `~` for the `-`
(`0.2.0~pre.0`), which is older than the release.

RPMs of them: [Install, from a package](install.md#from-a-package).
