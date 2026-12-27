//! The file formats psboot reads and writes, as bytes and text only: Boot Loader Specification entries,
//! loader.conf, newc cpio, flattened DeviceTrees, PE headers, the kernel bundle's files and a signed plugin's end. No
//! I/O and no dependencies, so that a program for another system (psboot-ps5's payload) reads them as psboot does;
//! without the `std` feature, a plugin and psboot-stub too.
#![no_std]
extern crate alloc;
#[cfg(feature = "std")]
extern crate std;

pub mod bls;
pub mod cpio;
pub mod fdt;
pub mod io;
pub mod kernel_bundle;
pub mod loader;
pub mod pe;
pub mod psb;
