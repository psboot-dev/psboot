# Without UEFI, in a browser

psboot starts from UEFI. For machines without one, U-Boot has it: psboot takes
[platforms' `uefi/`](https://github.com/psboot-dev/platforms/tree/HEAD/uefi), U-Boot behind a Linux kernel's header,
on [a BIOS PC](https://github.com/psboot-dev/platforms/tree/HEAD/pc), a PS5 or a board whose firmware boots a kernel.

U-Boot keeps EFI variables in memory only, so psboot has the system it boots save them at shutdown, in
`psboot/ubootefi.var` on the default root, and sets them again at the next boot. That needs a U-Boot built with
`CONFIG_EFI_RT_VOLATILE_STORE=y`, of any origin, and systemd in the entry's initramfs.

In a browser psboot runs in [unkernel](https://github.com/pithings/unkernel) and hands the entry to the page
([psboot.dev/try](https://psboot.dev/try), [platforms' `web/`](https://github.com/psboot-dev/platforms/tree/HEAD/web))
with `psboot.handoff=`. Only that build has the cargo feature `handoff`.
