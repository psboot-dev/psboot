//! What follows psboot's installer helper (winpe/) as boot.wim's winpeshl.exe: its parameters (the ISO's size, then
//! its path on its partition in UTF-16) and their length, which the windows plugin adds, then the real winpeshl.exe,
//! its length and [`MAGIC`], which psboot-stub adds. Lengths are 32-bit, all little-endian.

const MAGIC: [u8; 8] = *b"PSBOOTPE";
/// The bytes of [`end`].
pub const END: usize = 12;

/// The parameters of the ISO `size` bytes long at `path`, and their length.
pub fn params(size: u64, path: &str) -> impl Iterator<Item = u8> + '_ {
    let len = 8 + 2 * path.encode_utf16().count() as u32;
    size.to_le_bytes().into_iter().chain(path.encode_utf16().flat_map(u16::to_le_bytes)).chain(len.to_le_bytes())
}

/// What goes after a winpeshl.exe of `len` bytes.
pub fn end(len: u32) -> [u8; END] {
    let mut b = [0; END];
    b[..4].copy_from_slice(&len.to_le_bytes());
    b[4..].copy_from_slice(&MAGIC);
    b
}

#[derive(Debug, PartialEq)]
pub struct Trailer<'a> {
    pub size: u64,
    /// UTF-16.
    pub path: &'a [u8],
    pub winpeshl: &'a [u8],
}

/// Of the helper's whole file.
pub fn split(file: &[u8]) -> Option<Trailer<'_>> {
    // What is before a length and as long as it says.
    let before = |b| -> Option<(&[u8], &[u8])> {
        let (b, len) = <[u8]>::split_last_chunk::<4>(b)?;
        b.split_at_checked(b.len().checked_sub(u32::from_le_bytes(*len) as usize)?)
    };
    let (rest, winpeshl) = before(file.strip_suffix(&MAGIC)?)?;
    let (size, path) = before(rest)?.1.split_first_chunk::<8>()?;
    Some(Trailer { size: u64::from_le_bytes(*size), path, winpeshl })
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::*;
    use std::vec::Vec;

    #[test]
    fn split_what_was_joined() {
        let mut f = b"MZ helper".to_vec();
        f.extend(params(5 << 30, "\\é.iso"));
        assert_eq!(split(&f), None);
        f.extend(b"MZ real");
        f.extend(end(7));
        let path: Vec<u8> = "\\é.iso".encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert_eq!(split(&f), Some(Trailer { size: 5 << 30, path: &path, winpeshl: b"MZ real" }));
        // Cut anywhere, or with lengths past its start.
        assert!((0..f.len()).all(|n| split(&f[..n]).is_none()));
        assert_eq!(split(&f[14..]), None);
        let long = |n: u32| [&[0; 8][..], &8u32.to_le_bytes(), &end(n)].concat();
        assert!(split(&long(0)).is_some() && split(&long(1)).is_none() && split(&long(u32::MAX)).is_none());
        // Parameters too short for a size.
        assert_eq!(split(&[&[0; 7][..], &7u32.to_le_bytes(), &end(0)].concat()), None);
    }
}
