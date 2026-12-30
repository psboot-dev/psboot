//! What a shim before U-Boot and psboot-stub agree on of the memory it leaves, and how the shim takes what U-Boot
//! loaded apart, on machines whose platform starts psboot so (platforms' uefi/, which has the rest of the layout).
//! docs/contracts.md has the hook's steps.
#![no_std]

/// The block U-Boot keeps using and the OS never gets.
pub const RESV: u64 = 0x80_0000;
pub const RESV_SIZE: u64 = 0x10_0000;
/// The firmware's memory map, saved: by its magic here psboot-stub knows such a shim.
pub const MAPSAVE: u64 = 0x84_7000;
pub const MAPSAVE_MAGIC: [u8; 8] = *b"SHIMMAP1";
/// In MAPSAVE's page, after the map: [`STARTED_MAGIC`] and the TSC when the shim started, from which psboot-stub
/// counts LoaderTimeInitUSec.
pub const STARTED: u64 = MAPSAVE + 0xff0;
pub const STARTED_MAGIC: [u8; 8] = *b"SHIMTSC1";
/// [`STAMP_MAGIC`], then the TSC as at [`STARTED`], which every shim sets anew: without both, [`HOOK`] is an earlier
/// boot's, or nothing.
pub const STAMP: u64 = 0x84_c000;
pub const STAMP_MAGIC: [u8; 8] = *b"SHIMSLT1";
/// The address of the platform's hook, in RESV, or 0.
pub const HOOK: u64 = STAMP + 0x10;

/// The end of the PE32+ file `b` starts with, by which the shim takes what U-Boot loaded apart: its last section or
/// its signature. None for another file, one cut short, or one whose headers are not in its first page.
pub fn pe_end(b: &[u8]) -> Option<usize> {
    let head = &b[..b.len().min(0x1000)];
    let le16 = |at: usize| Some(u16::from_le_bytes(head.get(at..at + 2)?.try_into().ok()?) as usize);
    let le32 = |at: usize| Some(u32::from_le_bytes(head.get(at..at + 4)?.try_into().ok()?) as usize);
    let pe = le32(0x3c)?;
    if !head.starts_with(b"MZ") || le32(pe)? != 0x4550 || le16(pe + 0x18)? != 0x20b {
        return None;
    }
    let (n, opt) = (le16(pe + 6)?, le16(pe + 0x14)?);
    // The certificate table, a file offset, is data directory 4.
    let mut end = match opt >= 0x98 {
        true => le32(pe + 0x18 + 0x90)? + le32(pe + 0x18 + 0x94)?,
        false => 0,
    };
    for s in (0..n).map(|i| pe + 0x18 + opt + i * 40) {
        head.get(s..s + 40)?;
        end = end.max(le32(s + 20)? + le32(s + 16)?);
    }
    (end != 0 && end <= b.len()).then_some(end)
}

#[cfg(test)]
mod tests {
    extern crate std;
    use super::pe_end;
    use std::vec;
    use std::vec::Vec;

    /// A PE32+ with these sections (file offset, size) and a certificate table, `len` bytes long.
    fn pe(sections: &[(u32, u32)], cert: (u32, u32), len: usize) -> Vec<u8> {
        let mut b = vec![0u8; len];
        let mut put = |at: usize, v: &[u8]| b[at..at + v.len()].copy_from_slice(v);
        put(0, b"MZ");
        put(0x3c, &0x80u32.to_le_bytes());
        put(0x80, b"PE\0\0");
        put(0x86, &(sections.len() as u16).to_le_bytes());
        put(0x94, &0xa0u16.to_le_bytes());
        put(0x98, &0x20bu16.to_le_bytes());
        put(0x98 + 0x90, &cert.0.to_le_bytes());
        put(0x98 + 0x94, &cert.1.to_le_bytes());
        for (i, (at, size)) in sections.iter().enumerate() {
            put(0x138 + i * 40 + 16, &size.to_le_bytes());
            put(0x138 + i * 40 + 20, &at.to_le_bytes());
        }
        b
    }

    #[test]
    fn a_pe_ends_with_its_last_section_or_signature() {
        let two = [(0x600, 0x200), (0x400, 0x200)];
        assert_eq!(pe_end(&pe(&two, (0, 0), 0x2000)), Some(0x800));
        assert_eq!(pe_end(&pe(&two, (0x800, 0x100), 0x2000)), Some(0x900));
        assert_eq!(pe_end(&pe(&two, (0, 0), 0x800)), Some(0x800));
        // Cut short, no section, headers past the first page, and no PE.
        assert_eq!(pe_end(&pe(&two, (0, 0), 0x7ff)), None);
        assert_eq!(pe_end(&pe(&[], (0, 0), 0x800)), None);
        assert_eq!(pe_end(&pe(&[(0x2000, 1); 94], (0, 0), 0x3000)), Some(0x2001));
        let mut many = pe(&two, (0, 0), 0x3000);
        many[0x86] = 95;
        assert_eq!(pe_end(&many), None);
        assert_eq!((pe_end(b""), pe_end(&[0; 512]), pe_end(b"MZ")), (None, None, None));
        let mut far = pe(&two, (0, 0), 0x2000);
        far[0x3c..0x40].fill(0xff);
        assert_eq!(pe_end(&far), None);
    }
}
