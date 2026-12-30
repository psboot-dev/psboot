//! Unified kernel images as they are in a file: their sections, profiles, command line and os-release, what of them is
//! measured, where their kernel is entered; and the name an EFI program gives the boot loader it is (LoaderInfo).
use crate::io;
use crate::pe::Headers;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;

/// A file's bytes, read where they are asked for.
pub trait Source {
    /// Fills `buf` from byte `at` on; an error when the file ends before that.
    fn read_at(&mut self, at: u64, buf: &mut [u8]) -> io::Result<()>;
}

#[cfg(feature = "std")]
impl<T: std::io::Read + std::io::Seek> Source for T {
    fn read_at(&mut self, at: u64, buf: &mut [u8]) -> io::Result<()> {
        self.seek(std::io::SeekFrom::Start(at))?;
        self.read_exact(buf)
    }
}

pub struct Section {
    pub name: String,
    pub at: u64,
    pub len: u64,
    /// Its size in memory, zeros after `len`.
    pub virt: u64,
}

/// The most entries of a section table, as Windows' loader allows: a UKI with profiles has a few dozen.
pub const SECTIONS_MAX: usize = 96;
/// The largest text section read (.cmdline, .osrel, .profile): the kernel takes some 4 KiB of
/// command line, and a scan keeps these of every UKI.
const TEXT_MAX: u64 = 64 << 10;

pub(crate) fn u32_at(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(b[i..i + 4].try_into().unwrap())
}

pub fn bad(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("not a UKI: {what}"))
}

pub fn sections(f: &mut impl Source) -> io::Result<Vec<Section>> {
    let mut head = [0u8; 64];
    f.read_at(0, &mut head)?;
    if &head[..2] != b"MZ" {
        return Err(bad("no MZ"));
    }
    let pe = u32_at(&head, 0x3c) as u64;
    let mut coff = [0u8; 24];
    f.read_at(pe, &mut coff)?;
    if &coff[..4] != b"PE\0\0" {
        return Err(bad("no PE header"));
    }
    let h = Headers::at(pe as usize, &coff).ok_or_else(|| bad("no PE header"))?;
    if h.sections > SECTIONS_MAX {
        return Err(bad("too many sections"));
    }
    let mut table = vec![0u8; h.sections * 40];
    f.read_at(h.table as u64, &mut table)?;
    Ok(table
        .chunks_exact(40)
        .map(|s| {
            let name = String::from_utf8_lossy(&s[..8]).trim_end_matches('\0').to_string();
            // The data is padded to the file alignment; the virtual size is what counts.
            let (virt, raw) = (u32_at(s, 8), u32_at(s, 16));
            let len = if virt == 0 { raw } else { virt.min(raw) };
            Section { name, at: u32_at(s, 20) as u64, len: len as u64, virt: if virt == 0 { raw } else { virt } as u64 }
        })
        .collect())
}

pub fn find<'a>(s: &[&'a Section], name: &str) -> Option<&'a Section> {
    s.iter().find(|x| x.name == name).copied()
}

/// The sections of profile `n` of a multi-profile UKI, with its `.profile` first: its own, and the base ones
/// (those before the first `.profile`) it has none of by name. A UKI without profiles has the one, 0.
pub fn profile(s: &[Section], n: u32) -> io::Result<Vec<&Section>> {
    let marks: Vec<usize> = s.iter().enumerate().filter(|(_, x)| x.name == ".profile").map(|(i, _)| i).collect();
    let Some(&first) = marks.first() else {
        return if n == 0 { Ok(s.iter().collect()) } else { Err(bad("no profiles")) };
    };
    let at = *marks.get(n as usize).ok_or_else(|| bad("no such profile"))?;
    let own = &s[at..marks.get(n as usize + 1).copied().unwrap_or(s.len())];
    let base = s[..first].iter().filter(|b| !own.iter().any(|o| o.name == b.name));
    Ok(own.iter().chain(base).collect())
}

/// How many profiles a UKI has, from 1.
pub fn profiles(s: &[Section]) -> u32 {
    (s.iter().filter(|x| x.name == ".profile").count() as u32).max(1)
}

pub fn text(f: &mut impl Source, s: &Section) -> io::Result<String> {
    Ok(String::from_utf8_lossy(&bytes(f, s)?).trim_end_matches('\0').trim().to_string())
}

/// A .cmdline, as [`decoded`].
pub fn cmdline(f: &mut impl Source, s: &Section) -> io::Result<String> {
    Ok(decoded(&bytes(f, s)?).trim().to_string())
}

/// A text section's bytes.
fn bytes(f: &mut impl Source, s: &Section) -> io::Result<Vec<u8>> {
    if s.len > TEXT_MAX {
        return Err(bad("a text section that large"));
    }
    let mut b = vec![0u8; s.len as usize];
    f.read_at(s.at, &mut b)?;
    Ok(b)
}

/// Kernel arguments as systemd-stub decodes them, and so measures them.
pub fn decoded(b: &[u8]) -> String {
    String::from_utf16_lossy(&crate::ucs2::decode(b).collect::<Vec<_>>())
}

/// psboot's Linux where psboot.efi has none itself, on psboot's partition: a file for each architecture, as one drive can
/// start both.
pub const LINUX: &str =
    if cfg!(target_arch = "aarch64") { "psboot/linux-aarch64.efi" } else { "psboot/linux-x86_64.efi" };

/// Its command line and os-release, for the menu and the entry id, of one profile; how many it has, and that
/// profile's own `.profile` (ID=, TITLE=).
pub struct Info {
    pub cmdline: String,
    pub osrel: String,
    pub profiles: u32,
    pub profile: String,
}

impl Info {
    /// How many bytes of text it has.
    pub fn texts(&self) -> usize {
        self.cmdline.len() + self.osrel.len() + self.profile.len()
    }
}

/// [`Info`] of profile `n` of a UKI that is read already.
pub fn info_at(f: &mut impl Source, n: u32) -> io::Result<Info> {
    let all = sections(f)?;
    let s = profile(&all, n)?;
    if find(&s, ".linux").is_none() {
        return Err(bad("no .linux"));
    }
    let cmdline = find(&s, ".cmdline").map_or(Ok(String::new()), |x| cmdline(f, x))?;
    let mut get = |n| find(&s, n).map_or(Ok(String::new()), |x| text(f, x));
    let (osrel, profile) = (get(".osrel")?, get(".profile")?);
    Ok(Info { cmdline, osrel, profiles: profiles(&all), profile })
}

/// Whether it is an EFI program that is not Linux: a PE image without a `.linux`.
pub fn program(f: &mut impl Source) -> io::Result<bool> {
    Ok(sections(f)?.iter().all(|s| s.name != ".linux"))
}

/// What an EFI program's `#### LoaderInfo: … ####` says, as bootctl reads it: its name and version.
pub fn loader_info(b: &[u8]) -> Option<&str> {
    const MARK: &[u8] = b"#### LoaderInfo: ";
    let at = b.windows(MARK.len()).position(|w| w == MARK)? + MARK.len();
    let len = b[at..].windows(5).take(256).position(|w| w == b" ####")?;
    core::str::from_utf8(&b[at..at + len]).ok()
}

/// An os-release value, unquoted; the last, when a key is given twice.
pub fn osrel<'a>(osrel: &'a str, key: &str) -> Option<&'a str> {
    let v = osrel.lines().filter_map(|l| l.strip_prefix(key)?.strip_prefix('=')).next_back()?;
    Some(crate::bls::unquote(v.trim()))
}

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
