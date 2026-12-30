//! The ciphers and hashes of a key slot, and the key material they guard.
use super::{Disk, Error, Result, STRIPES, within};
use aes::cipher::consts::U16 as N16;
use aes::cipher::{Array, BlockCipherDecrypt, BlockCipherEncrypt, KeyInit};
use aes::{Aes128, Aes256, Block};
use alloc::format;
use alloc::vec;
use alloc::vec::Vec;
use core::sync::atomic::{Ordering, compiler_fence};
use sha2::Digest;

#[derive(Clone, Copy)]
pub(super) enum Hash {
    Sha1,
    Sha256,
    Sha512,
}

impl Hash {
    pub(super) fn named(s: &str) -> Result<Hash> {
        match s.to_ascii_lowercase().as_str() {
            "sha1" => Ok(Hash::Sha1),
            "sha256" => Ok(Hash::Sha256),
            "sha512" => Ok(Hash::Sha512),
            _ => Err(Error::Other(format!("hash {s} is not supported"))),
        }
    }

    pub(super) fn pbkdf2(self, pass: &[u8], salt: &[u8], rounds: u32, out: &mut [u8]) {
        match self {
            Hash::Sha1 => pbkdf2::pbkdf2_hmac::<sha1::Sha1>(pass, salt, rounds, out),
            Hash::Sha256 => pbkdf2::pbkdf2_hmac::<sha2::Sha256>(pass, salt, rounds, out),
            Hash::Sha512 => pbkdf2::pbkdf2_hmac::<sha2::Sha512>(pass, salt, rounds, out),
        }
    }

    pub(super) fn digest(self, parts: &[&[u8]]) -> Vec<u8> {
        fn d<D: Digest>(parts: &[&[u8]]) -> Vec<u8> {
            let mut h = D::new();
            parts.iter().for_each(|p| h.update(p));
            h.finalize().to_vec()
        }
        match self {
            Hash::Sha1 => d::<sha1::Sha1>(parts),
            Hash::Sha256 => d::<sha2::Sha256>(parts),
            Hash::Sha512 => d::<sha2::Sha512>(parts),
        }
    }
}

/// Key material: a passphrase, a key. Zeroed when dropped.
pub struct Secret(pub(super) Vec<u8>);

impl Secret {
    pub fn new(b: Vec<u8>) -> Secret {
        Secret(b)
    }
}

impl core::ops::Deref for Secret {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        &self.0
    }
}

impl core::ops::DerefMut for Secret {
    fn deref_mut(&mut self) -> &mut [u8] {
        &mut self.0
    }
}

impl Drop for Secret {
    fn drop(&mut self) {
        self.0.iter_mut().for_each(|b| unsafe { core::ptr::write_volatile(b, 0) });
        compiler_fence(Ordering::SeqCst);
    }
}

/// The anti-forensic splitter's merge: `stripes` copies of the key, each
/// but the last hashed into the next.
fn af_merge(src: &[u8], len: usize, stripes: usize, h: Hash) -> Vec<u8> {
    let mut buf = vec![0u8; len];
    for s in 0..stripes {
        buf.iter_mut().zip(&src[s * len..(s + 1) * len]).for_each(|(b, x)| *b ^= x);
        if s + 1 < stripes {
            let size = h.digest(&[]).len();
            buf = buf
                .chunks(size)
                .enumerate()
                .flat_map(|(i, c)| h.digest(&[&(i as u32).to_be_bytes(), c])[..c.len()].to_vec())
                .collect();
        }
    }
    buf
}

/// aes-xts-plain64's two ciphers: the data's, and the sector numbers'.
enum Pair {
    Aes128(Aes128, Aes128),
    Aes256(Aes256, Aes256),
}

/// Data in aes-xts-plain64, in sectors of `size` bytes, each numbered by its first 512 bytes, from `first`.
pub struct Xts {
    pair: Pair,
    size: usize,
    first: u64,
}

impl Xts {
    pub(super) fn new(key: &[u8], size: usize, first: u64) -> Result<Xts> {
        let (data, tweak) = key.split_at(key.len() / 2);
        let bad = |_| Error::Other(format!("{}-byte XTS keys are not supported", key.len()));
        let pair = match key.len() {
            32 => Pair::Aes128(Aes128::new_from_slice(data).map_err(bad)?, Aes128::new_from_slice(tweak).map_err(bad)?),
            64 => Pair::Aes256(Aes256::new_from_slice(data).map_err(bad)?, Aes256::new_from_slice(tweak).map_err(bad)?),
            n => return Err(Error::Other(format!("{n}-byte XTS keys are not supported"))),
        };
        Ok(Xts { pair, size, first })
    }

    /// The bytes that are decrypted together.
    pub fn sector(&self) -> usize {
        self.size
    }

    /// Decrypts `data`, whole sectors from the `at`th byte on, which one starts at.
    pub fn decrypt(&self, at: u64, data: &mut [u8]) {
        match &self.pair {
            Pair::Aes128(d, t) => self.with(d, t, at, data),
            Pair::Aes256(d, t) => self.with(d, t, at, data),
        }
    }

    fn with<C: BlockCipherDecrypt<BlockSize = N16> + BlockCipherEncrypt<BlockSize = N16>>(
        &self,
        data: &C,
        tweak: &C,
        at: u64,
        to: &mut [u8],
    ) {
        let number = |i: usize| self.first.wrapping_add((at + (i * self.size) as u64) / 512);
        let mut tweaks: Vec<Block> =
            (0..to.len().div_ceil(self.size)).map(|i| Array::from((number(i) as u128).to_le_bytes())).collect();
        tweak.encrypt_blocks(&mut tweaks);
        // As many as are decrypted at once, and more.
        let mut masks = [0u128; 32];
        for (sector, tweak) in to.chunks_mut(self.size).zip(tweaks) {
            let mut t = u128::from_le_bytes(tweak.into());
            for blocks in Block::slice_as_chunks_mut(sector).0.chunks_mut(masks.len()) {
                let masked = |blocks: &mut [Block], masks: &[u128]| {
                    for (b, m) in blocks.iter_mut().zip(masks) {
                        *b = Array::from((u128::from_le_bytes((*b).into()) ^ m).to_le_bytes());
                    }
                };
                for m in &mut masks[..blocks.len()] {
                    *m = t;
                    // By x in GF(2^128).
                    t = t << 1 ^ if t >> 127 == 1 { 0x87 } else { 0 };
                }
                masked(blocks, &masks);
                data.decrypt_blocks(blocks);
                masked(blocks, &masks);
            }
        }
    }
}

/// A keyslot's key material, decrypted and merged into the volume key.
pub(super) fn material(
    f: &dyn Disk,
    at: u64,
    key: &[u8],
    cipher: &str,
    len: usize,
    stripes: u64,
    h: Hash,
) -> Result<Secret> {
    if cipher != "aes-xts-plain64" {
        return Err(Error::Other(format!("keyslot cipher {cipher} is not supported")));
    }
    let stripes = within(stripes, STRIPES..=STRIPES, "stripes")? as usize;
    let mut m = Secret(vec![0u8; (len * stripes).next_multiple_of(512)]);
    f.read_at(at, &mut m)?;
    Xts::new(key, 512, 0)?.decrypt(0, &mut m);
    Ok(Secret(af_merge(&m, len, stripes, h)))
}
