# Without UEFI, in a browser

`uefi/build.sh` builds `uboot-shim`, U-Boot behind a Linux kernel's header, which starts its initrd `psboot.efi`
through UEFI: on a BIOS PC (`psboot-build bios <disk> <uboot-shim>`), a board whose firmware boots a kernel (a
Raspberry Pi, untested: `kernel=psboot/uboot-shim`, `initramfs psboot.efi followkernel`), or with a machine's own
crate (`SHIM=`), which may draw psboot's logo (`crates/lib/psboot-logo`) and, where the firmware has no BGRT, add one
with the word psboot (`uboot_shim::bgrt`, its OEM ID psboot), which the next OS's Plymouth shows.
The release's archives have it as `psboot/uboot-shim`; a root's own `psboot/uboot-shim` is used only where there is no
UEFI firmware: under a PC's UEFI the entry boots as it is.

In a browser psboot runs in [unkernel](https://github.com/pithings/unkernel) and hands the entry to the page
(`web/`, on this repository's GitHub Pages: [psboot.dev/try](https://psboot.dev/try/); [psboot.dev](https://psboot.dev) itself is `web/home.html`) with `psboot.handoff=`. Only that build has
the cargo feature `handoff`.
