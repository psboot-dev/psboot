//! Networking for a boot loader: links up, DHCP, and files by HTTP or TFTP. What is trusted: docs/plugins.md,
//! "Network boot, what is trusted". Without the std feature, only [`http1`] and [`url`].
#![cfg_attr(not(feature = "std"), no_std)]
extern crate alloc;

#[cfg(feature = "std")]
mod dhcp;
#[cfg(feature = "std")]
pub mod dns;
#[cfg(feature = "std")]
pub mod http;
pub mod http1;
#[cfg(feature = "std")]
mod link;
#[cfg(feature = "std")]
pub mod tftp;
pub mod url;
#[cfg(feature = "std")]
pub mod wpa;

#[cfg(feature = "std")]
pub use dhcp::Lease;
#[cfg(feature = "std")]
pub use link::*;

/// A text file, such as a list of entries: its most bytes, and how long it may take.
#[cfg(feature = "std")]
const TEXT_MAX: u64 = 1 << 20;
#[cfg(feature = "std")]
const TEXT_WAIT: std::time::Duration = std::time::Duration::from_secs(30);
/// How long a file may take.
pub const FILE_WAIT: core::time::Duration = core::time::Duration::from_secs(1800);
