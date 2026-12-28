//! What the shim reads of the loader's and the firmware's bytes.

fn le16(b: &[u8], at: usize) -> Option<usize> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?) as usize)
}

fn le32(b: &[u8], at: usize) -> Option<usize> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?) as usize)
}

/// The end of the PE file `b` starts with: its last section or its signature. None for another file, one cut
/// short, or one whose headers are not in its first page.
pub fn pe_end(b: &[u8]) -> Option<usize> {
    let head = &b[..b.len().min(0x1000)];
    let pe = le32(head, 0x3c)?;
    if !head.starts_with(b"MZ") || le32(head, pe)? != 0x4550 || le16(head, pe + 0x18)? != 0x20b {
        return None;
    }
    let (n, opt) = (le16(head, pe + 6)?, le16(head, pe + 0x14)?);
    // PE32+: the certificate table, a file offset, is data directory 4.
    let mut end = match opt >= 0x98 {
        true => le32(head, pe + 0x18 + 0x90)? + le32(head, pe + 0x18 + 0x94)?,
        false => 0,
    };
    for s in (0..n).map(|i| pe + 0x18 + opt + i * 40) {
        head.get(s..s + 40)?;
        end = end.max(le32(head, s + 20)? + le32(head, s + 16)?);
    }
    (end != 0 && end <= b.len()).then_some(end)
}

/// The length of the cpio archives (newc) `b` starts with, up to their last trailer, or 0.
pub fn cpio_len(b: &[u8]) -> usize {
    let hex =
        |at: usize| b.get(at..at + 8)?.iter().try_fold(0, |v, &c| Some(v << 4 | (c as char).to_digit(16)? as usize));
    let (mut off, mut end) = (0, 0);
    while b.get(off..off + 5) == Some(b"07070") {
        let (Some(len), Some(name)) = (hex(off + 54), hex(off + 94)) else { break };
        let trailer = name == 11 && b.get(off + 110..off + 121) == Some(b"TRAILER!!!\0");
        off = ((off + 110 + name).next_multiple_of(4) + len).next_multiple_of(4);
        if trailer && off <= b.len() {
            end = off;
        }
    }
    end
}

/// The end of the ESP image (an MBR, partition 1 of type 0xef) `b` starts with.
pub fn esp_end(b: &[u8]) -> Option<usize> {
    if le16(b, 510)? != 0xaa55 || b[450] != 0xef {
        return None;
    }
    Some((le32(b, 454)? + le32(b, 458)?) * 512)
}

/// The last psboot.uefi.entry= on the kernel command line `line`.
pub fn one_shot(line: &[u8]) -> Option<&[u8]> {
    line.split(u8::is_ascii_whitespace).filter_map(|a| a.strip_prefix(b"psboot.uefi.entry=")).next_back()
}

/// The CRC-32 the EFI application in the initrd must have, `efi_crc=<hex>` on a line of its own after the kernel
/// arguments: psboot_blk::bios says which blocks of the disk it is.
pub fn efi_crc(line: &[u8]) -> Option<u32> {
    let v = line.split(|&c| c == b'\n').skip(1).find_map(|l| l.strip_prefix(b"efi_crc="))?;
    u32::from_str_radix(core::str::from_utf8(v).ok()?, 16).ok()
}

const CRC: [u32; 256] = {
    let mut t = [0; 256];
    let mut i = 0;
    while i < 256 {
        let (mut c, mut k) = (i as u32, 0);
        while k < 8 {
            c = if c & 1 != 0 { c >> 1 ^ 0xedb8_8320 } else { c >> 1 };
            k += 1;
        }
        t[i] = c;
        i += 1;
    }
    t
};

/// As GPT's, zlib's.
pub fn crc32(b: &[u8]) -> u32 {
    !b.iter().fold(!0, |c, &x| c >> 8 ^ CRC[(c as u8 ^ x) as usize])
}

/// The SMBIOS entry point in the BIOS's `segment`, its checksum right: a 64-bit one (_SM3_), else a 32-bit one
/// (_SM_). Its offset and length.
pub fn smbios(segment: &[u8]) -> Option<(usize, usize)> {
    let find = |anchor: &[u8], len: usize| {
        (0..segment.len()).step_by(16).find_map(|at| {
            let b = &segment[at..];
            let n = *b.get(len)? as usize;
            let whole = n >= 16 && b.get(..n)?.iter().fold(0u8, |s, &v| s.wrapping_add(v)) == 0;
            (b.starts_with(anchor) && whole).then_some((at, n))
        })
    };
    find(b"_SM3_", 6).or_else(|| find(b"_SM_", 5))
}

#[cfg(test)]
mod tests {
    use super::*;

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

    fn entry(name: &str, data: &[u8]) -> Vec<u8> {
        let mut b = format!("070701{:08x}{:040x}{:08x}{:032x}{:08x}{:08x}", 1, 0, data.len(), 0, name.len() + 1, 0);
        b += name;
        let mut b = b.into_bytes();
        b.push(0);
        b.resize(b.len().next_multiple_of(4), 0);
        b.extend(data);
        b.resize(b.len().next_multiple_of(4), 0);
        b
    }

    #[test]
    fn cpio_archives_end_at_their_last_trailer() {
        let one = [entry("etc/a", b"12345"), entry("TRAILER!!!", b"")].concat();
        assert_eq!(cpio_len(&one), one.len());
        let two = [&one[..], &one].concat();
        assert_eq!(cpio_len(&[&two[..], b"MZ"].concat()), two.len());
        // One without a trailer after it does not count, nor does a trailer cut short.
        assert_eq!(cpio_len(&[&one[..], &entry("b", b"x")].concat()), one.len());
        assert_eq!(cpio_len(&one[..one.len() - 1]), 0);
        assert_eq!((cpio_len(b""), cpio_len(b"MZ"), cpio_len(b"070701zz")), (0, 0, 0));
        // A size past the end, and one that is no number.
        let mut bad = one.clone();
        bad[54..62].fill(b'f');
        assert_eq!(cpio_len(&bad), 0);
        bad[54] = b'x';
        assert_eq!(cpio_len(&bad), 0);
    }

    #[test]
    fn an_esp_image_ends_with_its_partition() {
        let mut b = vec![0u8; 512];
        b[450] = 0xef;
        b[454..458].copy_from_slice(&2048u32.to_le_bytes());
        b[458..462].copy_from_slice(&100u32.to_le_bytes());
        assert_eq!(esp_end(&b), None);
        b[510..].copy_from_slice(&[0x55, 0xaa]);
        assert_eq!(esp_end(&b), Some(2148 * 512));
        assert_eq!(esp_end(&b[..511]), None);
        b[450] = 0x0c;
        assert_eq!(esp_end(&b), None);
    }

    #[test]
    fn the_last_entry_named() {
        assert_eq!(one_shot(b"quiet psboot.uefi.entry=a.efi psboot.uefi.entry=b.efi rw"), Some(&b"b.efi"[..]));
        assert_eq!(one_shot(b"psboot.uefi.entry= x"), Some(&b""[..]));
        assert_eq!((one_shot(b""), one_shot(b"xpsboot.uefi.entry=a psboot.uefi=0")), (None, None));
    }

    #[test]
    fn the_applications_crc_after_the_arguments() {
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
        assert_eq!(efi_crc(b"quiet a=b\nefi_crc=cbf43926\nbootopt=01"), Some(0xcbf4_3926));
        assert_eq!((efi_crc(b"efi_crc=1"), efi_crc(b"quiet\nefi_crc=x"), efi_crc(b"")), (None, None, None));
        assert_eq!(one_shot(b"psboot.uefi.entry=a.efi\nefi_crc=1"), Some(&b"a.efi"[..]));
    }

    #[test]
    fn an_smbios_entry_point_with_its_checksum() {
        let mut b = vec![0u8; 0x200];
        let mut put = |at: usize, anchor: &[u8], len_at: usize, len: u8| {
            b[at..at + anchor.len()].copy_from_slice(anchor);
            b[at + len_at] = len;
            let sum = b[at..at + len as usize].iter().fold(0u8, |s, &v| s.wrapping_add(v));
            b[at + 15] = 0u8.wrapping_sub(sum);
        };
        put(0x40, b"_SM_", 5, 31);
        put(0x100, b"_SM3_", 6, 24);
        assert_eq!(smbios(&b), Some((0x100, 24)));
        b[0x110] ^= 1;
        assert_eq!(smbios(&b), Some((0x40, 31)));
        b[0x40] = 0;
        assert_eq!(smbios(&b), None);
        // Its length past the segment's end.
        b[0x1f0..0x1f8].copy_from_slice(b"_SM3_\0\x18\0");
        assert_eq!(smbios(&b), None);
    }
}
