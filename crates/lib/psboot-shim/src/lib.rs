//! What psboot-stub reads of the memory a shim before U-Boot leaves, on machines whose platform starts psboot so
//! (platforms' uefi/, which has the rest of the layout). docs/contracts.md has the hook's steps.
#![no_std]

/// The block U-Boot keeps using and the OS never gets.
pub const RESV: u64 = 0x80_0000;
pub const RESV_SIZE: u64 = 0x10_0000;
/// The firmware's memory map, saved: by its magic here psboot-stub knows such a shim.
pub const MAPSAVE: u64 = 0x84_7000;
pub const MAPSAVE_MAGIC: [u8; 8] = *b"SHIMMAP1";
/// In MAPSAVE's page, after the map: [`STARTED_MAGIC`] and the TSC when the shim started, from which psboot-stub
/// counts LoaderTimeInitUSec.
pub const STARTED: u64 = MAPSAVE + 0xff0;
pub const STARTED_MAGIC: [u8; 8] = *b"SHIMTSC1";
/// [`STAMP_MAGIC`], then the TSC as at [`STARTED`], which every shim sets anew: without both, [`HOOK`] is an earlier
/// boot's, or nothing.
pub const STAMP: u64 = 0x84_c000;
pub const STAMP_MAGIC: [u8; 8] = *b"SHIMSLT1";
/// The address of the platform's hook, in RESV, or 0.
pub const HOOK: u64 = STAMP + 0x10;
