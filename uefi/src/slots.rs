//! uboot-shim's slots, a page of RESV: what U-Boot's scripts (preboot.cmd, bootcmd.cmd; build.sh takes the values
//! from here), a platform's hook and psboot-stub (stub/src/uboot.rs includes this file) read.
/// [`MAGIC`], then the TSC as at STARTED, which every shim sets anew: without both the slots are an earlier boot's,
/// or nothing.
pub const STAMP: u64 = 0x84c000;
pub const MAGIC: [u8; 8] = *b"SHIMSLT1";
/// The platform's hook, which "go ${hook} <n>" and psboot-stub call, or 0.
pub const HOOK: u64 = 0x84c010;
/// 0.1's stubs and shims have HOOK here.
pub const OLD_HOOK: u64 = 0x4e0;
/// The platform's environment text, NUL-terminated, or 0.
pub const ENV: u64 = 0x84c020;
/// Its length.
pub const ENV_LEN: u64 = 0x84c028;
/// The platform's own 16 bytes, for what its hook needs.
pub const PLATFORM: u64 = 0x84c030;
/// "bootargs=...": address, length.
pub const CMDLINE: u64 = 0x84c040;
/// LoaderEntryOneShot: address, size.
pub const ONESHOT: u64 = 0x84c050;
/// An EFI application at the start of the initrd: address, size.
pub const EFI: u64 = 0x84c060;
/// What follows the ESP image or the EFI application, its initrd: address, size.
pub const MORE: u64 = 0x84c070;
/// The ESP image: address, size.
pub const ESP: u64 = 0x84c080;
