//! The end of a signed `.psb` plugin: the signed bytes, then the signature, its length (4 bytes, big-endian) and
//! [`MAGIC`]. What the signature signs, and who checks it, is psboot-sig's.
use alloc::vec::Vec;

const MAGIC: &[u8] = b"~psboot signature appended~\n";

/// The signed bytes, and the signature when `b` ends with one.
pub fn split(b: &[u8]) -> (&[u8], Option<&[u8]>) {
    let Some((rest, n)) = b.strip_suffix(MAGIC).and_then(|r| r.split_last_chunk::<4>()) else { return (b, None) };
    let n = u32::from_be_bytes(*n) as usize;
    if n == 0 || n > rest.len() {
        return (b, None);
    }
    let (data, s) = rest.split_at(rest.len() - n);
    (data, Some(s))
}

/// `data` with `sig` after it.
pub fn append(data: &[u8], sig: &[u8]) -> Vec<u8> {
    [data, sig, &(sig.len() as u32).to_be_bytes(), MAGIC].concat()
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn trailer() {
        let b = append(b"cpio", b"sig");
        assert_eq!(split(&b), (&b"cpio"[..], Some(&b"sig"[..])));
        assert_eq!(split(b"cpio"), (&b"cpio"[..], None));
        let mut long = vec![b'x'];
        long.extend(9u32.to_be_bytes());
        long.extend(MAGIC);
        assert_eq!(split(&long).1, None);
    }
}
