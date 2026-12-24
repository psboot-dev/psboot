//! A UKI's sections, and its x86 kernel's EFI handover entry.

/// The sections systemd-stub measures into PCR 11, in its order: its unified sections but .pcrsig; of the .dtbauto,
/// the one it picks; no .efifw, which it measures only once one is for the machine's hardware ID, as none is up to
/// its v261.
pub const MEASURED: [&str; 13] = [
    ".linux", ".osrel", ".cmdline", ".initrd", ".ucode", ".splash", ".dtb", ".uname", ".sbat", ".pcrpkey", ".profile",
    ".dtbauto", ".hwids",
];

/// Where the 64-bit EFI handover entry of the x86 kernel `linux` is from its start, by its setup header
/// (arch/x86/include/uapi/asm/bootparam.h). None for one built without CONFIG_EFI_HANDOVER_PROTOCOL.
pub fn handover(linux: &[u8]) -> Option<usize> {
    const SETUP_SECTS: usize = 0x1f1;
    const HEADER: usize = 0x202;
    const VERSION: usize = 0x206;
    const XLOADFLAGS: usize = 0x236;
    const HANDOVER_OFFSET: usize = 0x264;
    /// 2.11, which has handover_offset.
    const VERSION_HANDOVER: u16 = 0x20b;
    const XLF_EFI_HANDOVER_64: u16 = 1 << 3;
    /// The 64-bit entry is this far past the 32-bit one, at handover_offset.
    const HANDOVER_64: usize = 0x200;

    let le16 = |at| Some(u16::from_le_bytes(*linux.get(at..)?.first_chunk()?));
    let off = u32::from_le_bytes(*linux.get(HANDOVER_OFFSET..)?.first_chunk()?);
    let ok = linux[HEADER..].starts_with(b"HdrS")
        && le16(VERSION)? >= VERSION_HANDOVER
        && le16(XLOADFLAGS)? & XLF_EFI_HANDOVER_64 != 0
        && off != 0;
    ok.then_some((linux[SETUP_SECTS] as usize + 1) * 512 + off as usize + HANDOVER_64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handover_entry() {
        let mut k = [0u8; 0x268];
        k[0x1f1] = 39;
        k[0x202..0x208].copy_from_slice(b"HdrS\x0f\x02");
        k[0x236] = 0x3f;
        k[0x264..].copy_from_slice(&0x1000u32.to_le_bytes());
        assert_eq!(handover(&k), Some(40 * 512 + 0x1000 + 0x200));
        for (at, b) in [(0x202, b'h'), (0x206, 0x0a), (0x236, 0x37), (0x265, 0)] {
            let mut k = k;
            k[at] = b;
            assert_eq!(handover(&k), None, "{at:#x}");
        }
        assert_eq!((handover(&k[..0x267]), handover(b"MZ")), (None, None));
    }
}
