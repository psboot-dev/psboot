//! The end of a `.psb` plugin: what a boot without a menu needs of it ([`Unmenued`]), and of a signed one, after the
//! signed bytes, the signature, its length (4 bytes, big-endian) and [`MAGIC`]. What the signature signs, and who
//! checks it, is psboot-sig's.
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

/// The most that has to be read of a plugin's end for [`unmenued`]: more than any RSA key's signature.
pub const TAIL: usize = 4096;

/// What a boot without a menu needs of a plugin. The last frame of a zstd archive says it, a skippable one, which
/// every reader of the archive passes over; without it, all of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Unmenued {
    /// Nothing: it is for a menu, the network, a shell.
    Nothing,
    /// Something of psboot's Linux alone, such as its items' names in LoaderEntries: psboot-stub does without it.
    Linux,
}

impl Unmenued {
    const ALL: [Unmenued; 2] = [Unmenued::Nothing, Unmenued::Linux];

    /// As a set's file says it.
    pub fn named(name: &str) -> Option<Unmenued> {
        Unmenued::ALL.into_iter().find(|u| u.name() == name)
    }

    fn name(self) -> &'static str {
        match self {
            Unmenued::Nothing => "nothing",
            Unmenued::Linux => "linux",
        }
    }

    /// The frame.
    pub fn frame(self) -> Vec<u8> {
        let text = [b"psboot unmenued ", self.name().as_bytes()].concat();
        [&0x184d_2a50u32.to_le_bytes()[..], &(text.len() as u32).to_le_bytes(), &text].concat()
    }
}

/// What the plugin that ends with `b` says, `b` its last [`TAIL`] bytes or more.
pub fn unmenued(b: &[u8]) -> Option<Unmenued> {
    let data = split(b).0;
    Unmenued::ALL.into_iter().find(|u| data.ends_with(&u.frame()))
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

    #[test]
    fn what_a_boot_without_a_menu_needs() {
        for (name, u) in [("nothing", Unmenued::Nothing), ("linux", Unmenued::Linux)] {
            assert_eq!(Unmenued::named(name), Some(u));
            let b = [&[1; 100][..], &u.frame()[..]].concat();
            let signed = append(&b, &[7; 512]);
            assert_eq!((unmenued(&b), unmenued(&signed)), (Some(u), Some(u)));
            assert_eq!(unmenued(&signed[signed.len() - 600..]), Some(u));
            // Cut short within the signature, or not at the end.
            assert_eq!(unmenued(&signed[signed.len() - 100..]), None);
            assert_eq!(unmenued(&[&b[..], b"more"].concat()), None);
        }
        assert_eq!((Unmenued::named("all"), unmenued(b""), unmenued(b"zstd")), (None, None, None));
    }
}
