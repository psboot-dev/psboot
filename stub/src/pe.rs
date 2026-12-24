//! PE images as the firmware loaded them, and a UKI's profiles.
use crate::efi::{le16, le32};
use uefi_raw::protocol::loaded_image::LoadedImageProtocol;

/// The DOS header's e_lfanew; from the PE signature on, the COFF header and then the optional header.
const E_LFANEW: usize = 0x3c;
const NUMBER_OF_SECTIONS: usize = 6;
const SIZE_OF_OPTIONAL_HEADER: usize = 0x14;
const OPTIONAL_HEADER: usize = 0x18;
const SECTION_HEADER: usize = 40;
const VIRTUAL_SIZE: usize = 8;
const VIRTUAL_ADDRESS: usize = 12;

/// The image `li` is of, as the firmware loaded it.
pub unsafe fn loaded(li: &LoadedImageProtocol) -> &'static [u8] {
    unsafe { core::slice::from_raw_parts(li.image_base as *const u8, li.image_size as usize) }
}

/// The section table of the PE `image`: each section's name (without its NULs) and data, as loaded; none for one
/// that its headers put outside the image.
pub fn table(image: &[u8]) -> impl Iterator<Item = (&[u8], Option<&[u8]>)> {
    let pe = le32(image, E_LFANEW).map(|o| o as usize);
    let n = pe.and_then(|pe| le16(image, pe + NUMBER_OF_SECTIONS)).unwrap_or(0) as usize;
    let first = pe.and_then(|pe| Some(pe + OPTIONAL_HEADER + le16(image, pe + SIZE_OF_OPTIONAL_HEADER)? as usize));
    (0..n).map_while(move |i| {
        let s = first? + i * SECTION_HEADER;
        let id = image.get(s..s + 8)?;
        let id = &id[..id.iter().position(|&b| b == 0).unwrap_or(8)];
        let (at, len) = (le32(image, s + VIRTUAL_ADDRESS), le32(image, s + VIRTUAL_SIZE));
        Some((id, (|| image.get(at? as usize..)?.get(..len? as usize))()))
    })
}

/// A PE's sections as one of a UKI's profiles sees them: the profile's own (from its .profile up to the next), else
/// the base's (those before the first .profile).
#[derive(Clone, Copy)]
pub struct Pe<'a> {
    image: &'a [u8],
    base: usize,
    own: (usize, usize),
}

impl<'a> Pe<'a> {
    pub fn whole(image: &'a [u8]) -> Self {
        Pe { image, base: usize::MAX, own: (0, 0) }
    }

    /// Profile `n`; none when the image has no such profile (profile 0 is the whole image without any).
    pub fn profile(image: &'a [u8], n: usize) -> Option<Self> {
        let mut at = table(image).enumerate().filter(|(_, (id, _))| *id == b".profile").map(|(i, _)| i);
        let Some(base) = at.next() else { return (n == 0).then(|| Pe::whole(image)) };
        let start = if n == 0 { base } else { at.nth(n - 1)? };
        let end = table(image).enumerate().skip(start + 1).find(|(_, (id, _))| *id == b".profile").map(|(i, _)| i);
        Some(Pe { image, base, own: (start, end.unwrap_or(usize::MAX)) })
    }

    /// The first section `name` that `fits`, of the profile's own, else of the base's.
    pub fn find(self, name: &[u8], fits: impl Fn(&[u8]) -> bool) -> Option<&'a [u8]> {
        let first = |lo: usize, hi: usize| {
            let of = table(self.image).enumerate().filter(|&(i, (id, _))| id == name && lo <= i && i < hi);
            of.filter_map(|(_, (_, d))| d).find(|d| fits(d))
        };
        first(self.own.0, self.own.1).or_else(|| first(0, self.base))
    }

    pub fn section(self, name: &[u8]) -> Option<&'a [u8]> {
        self.find(name, |_| true)
    }
}

pub fn section<'a>(image: &'a [u8], name: &[u8]) -> Option<&'a [u8]> {
    Pe::whole(image).section(name)
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// An image as loaded, with these sections.
    pub fn image(sections: &[(&str, &[u8])]) -> Vec<u8> {
        let mut b = vec![0u8; 0x40 + OPTIONAL_HEADER + sections.len() * SECTION_HEADER];
        b[E_LFANEW] = 0x40;
        b[0x40 + NUMBER_OF_SECTIONS] = sections.len() as u8;
        for (i, (name, data)) in sections.iter().enumerate() {
            let (s, at) = (0x40 + OPTIONAL_HEADER + i * SECTION_HEADER, b.len() as u32);
            b[s..s + name.len()].copy_from_slice(name.as_bytes());
            b[s + VIRTUAL_SIZE..s + VIRTUAL_SIZE + 4].copy_from_slice(&(data.len() as u32).to_le_bytes());
            b[s + VIRTUAL_ADDRESS..s + VIRTUAL_ADDRESS + 4].copy_from_slice(&at.to_le_bytes());
            b.extend(*data);
        }
        b
    }

    #[test]
    fn a_profiles_sections() {
        let b = image(&[
            (".linux", b"K"),
            (".cmdline", b"base"),
            (".dtbauto", b"x"),
            (".profile", b"ID=a"),
            (".profile", b"ID=b"),
            (".cmdline", b"own"),
            (".dtbauto", b"y"),
        ]);
        let get = |n, name: &str| Pe::profile(&b, n).unwrap().section(name.as_bytes());
        assert_eq!((get(0, ".cmdline"), get(1, ".cmdline")), (Some(&b"base"[..]), Some(&b"own"[..])));
        assert_eq!((get(0, ".profile"), get(1, ".profile")), (Some(&b"ID=a"[..]), Some(&b"ID=b"[..])));
        assert_eq!((get(1, ".linux"), get(1, ".initrd")), (Some(&b"K"[..]), None));
        // The profile's own does not fit: the base's.
        assert_eq!(Pe::profile(&b, 1).unwrap().find(b".dtbauto", |d| d == b"x"), Some(&b"x"[..]));
        assert!(Pe::profile(&b, 2).is_none());
    }
}
