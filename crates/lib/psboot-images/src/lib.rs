//! OS images as psboot's installers and plugins know them, as bytes and text only: bootc's files in one, the images
//! their menus name, OCI manifests and image layouts, the image store on a drive (`psboot/images/`) and an image's
//! live files in it, what a registry is asked, the installer's settings, and where the installer is. No I/O, so that
//! psboot's plugins, the installers and the PS5's payload read them the same.
#![no_std]
extern crate alloc;
#[cfg(feature = "test-hooks")]
extern crate std;

pub mod bootc;
#[cfg(feature = "test-hooks")]
pub mod fixture;
pub mod installer;
pub mod known;
pub mod live;
pub mod oci;
pub mod registry;
pub mod settings;
pub mod store;
