//! The file formats psboot reads and writes, as bytes and text only: Boot Loader Specification entries,
//! loader.conf, unified kernel images, GPTs, SMBIOS tables, newc cpio, flattened DeviceTrees, PE headers and a signed
//! plugin's end; and what the menus of psboot-stub and of psboot's Linux say and read alike. No I/O and no
//! dependencies outside this repository but SHA-256 with `seed`, so that a program for another system (the PS5's
//! payload) reads them as psboot does; without the `std` feature, a plugin and psboot-stub too.
#![no_std]
extern crate alloc;
#[cfg(feature = "std")]
extern crate std;

pub mod bls;
pub mod cpio;
pub mod editor;
pub mod enroll;
pub mod extra;
pub mod fdt;
pub mod fs;
pub mod gpt;
pub mod io;
pub mod loader;
pub mod look;
pub mod mkdir;
pub mod pe;
pub mod programs;
pub mod psb;
#[cfg(feature = "seed")]
pub mod seed;
pub mod smbios;
pub mod ucs2;
pub mod uki;
