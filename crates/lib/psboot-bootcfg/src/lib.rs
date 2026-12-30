//! Other boot loaders' configurations, their entries: SYSLINUX's (PXELINUX's, ISOLINUX's), GRUB's and
//! Limine's.
#![no_std]
extern crate alloc;

pub mod grub;
pub mod limine;
pub mod syslinux;
