//! What psboot-stub reads of uboot-shim's RESV (stub/src/uboot.rs includes this file).

/// The block U-Boot keeps using and the OS never gets: page tables, GDT, saved e820, the platform's own, stack.
pub const RESV: u64 = 0x80_0000;
pub const RESV_SIZE: u64 = 0x10_0000;
/// PML5, PML4, 2 PDPTs, 66 PDs and more PDPTs.
pub const PT_SIZE: u64 = 0x46000;
/// The GDT's descriptor, then the GDT at +0x10.
pub const GDT_DESC: u64 = RESV + PT_SIZE;
/// Saved: by its magic here psboot-stub knows this shim.
pub const MAPSAVE: u64 = GDT_DESC + 0x1000;
pub const MAPSAVE_MAGIC: [u8; 8] = *b"SHIMMAP1";
/// In MAPSAVE's page, after the map: [`STARTED_MAGIC`] and the TSC when the shim started, from which psboot-stub
/// counts LoaderTimeInitUSec.
pub const STARTED: u64 = MAPSAVE + 0xff0;
pub const STARTED_MAGIC: [u8; 8] = *b"SHIMTSC1";
