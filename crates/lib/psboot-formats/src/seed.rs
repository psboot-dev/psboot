//! What replaces systemd-boot's `loader/random-seed` at a boot, and what the kernel gets of it.
use sha2::{Digest, Sha256};

/// The size of the seed written, and the least one used: systemd-boot's.
pub const SIZE: usize = 32;
/// The largest seed file systemd-boot reads.
pub const MAX: u64 = 32 << 10;

/// The seed that replaces the seed `old`: SHA-256 of `old`, the system `token` and `random` bytes.
pub fn next(old: &[u8], token: &[u8], random: &[u8]) -> [u8; SIZE] {
    hash(b"psboot random seed", old, token, random)
}

/// The kernel's, of the same; neither tells the other.
pub fn kernel(old: &[u8], token: &[u8], random: &[u8]) -> [u8; SIZE] {
    hash(b"psboot random seed for the kernel", old, token, random)
}

fn hash(what: &[u8], old: &[u8], token: &[u8], random: &[u8]) -> [u8; SIZE] {
    let mut h = Sha256::new();
    for part in [what, old, token, random] {
        h.update((part.len() as u64).to_le_bytes());
        h.update(part);
    }
    h.finalize().into()
}
