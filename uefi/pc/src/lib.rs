//! uboot-shim for a PC: where its PCI devices are. A machine's own crate is like this
//! one, with its platform function (build.sh: SHIM=<crate>).
#![no_std]

uboot_shim::shim!(|_| uboot_shim::Platform { far: uboot_shim::pci::far(), ..Default::default() });
