//! Unified kernel images as they are in a file: their sections, profiles, command line and os-release.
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
    String::from_utf16_lossy(&psboot_chain::ucs2::decode(b).collect::<Vec<_>>())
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

/// An os-release value, unquoted; the last, when a key is given twice.
pub fn osrel<'a>(osrel: &'a str, key: &str) -> Option<&'a str> {
    let v = osrel.lines().filter_map(|l| l.strip_prefix(key)?.strip_prefix('=')).next_back()?;
    Some(crate::bls::unquote(v.trim()))
}
