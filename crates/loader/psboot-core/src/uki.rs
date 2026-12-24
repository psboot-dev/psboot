//! Unified kernel images: the kernel, initrd and text sections kexec_file_load needs apart. psboot-formats builds one.
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use crate::chid::{self, Machine};
use psboot_chain::uki::MEASURED;
use psboot_formats::pe::Headers;

struct Section {
    name: String,
    at: u64,
    len: u64,
    /// Its size in memory, zeros after `len`.
    virt: u64,
}

/// The most entries of a section table, as Windows' loader allows: a UKI with profiles has a few dozen.
const SECTIONS_MAX: usize = 96;
/// The largest text section read (.cmdline, .osrel, .profile): one of a megabyte is no command line.
const TEXT_MAX: u64 = 1 << 20;
/// The largest .dtb read.
pub const DTB_MAX: u64 = 8 << 20;

fn u32_at(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(b[i..i + 4].try_into().unwrap())
}

fn bad(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("not a UKI: {what}"))
}

fn sections(f: &mut (impl Read + Seek)) -> io::Result<Vec<Section>> {
    let mut head = [0u8; 64];
    f.seek(SeekFrom::Start(0))?;
    f.read_exact(&mut head)?;
    if &head[..2] != b"MZ" {
        return Err(bad("no MZ"));
    }
    let pe = u32_at(&head, 0x3c) as u64;
    let mut coff = [0u8; 24];
    f.seek(SeekFrom::Start(pe))?;
    f.read_exact(&mut coff)?;
    if &coff[..4] != b"PE\0\0" {
        return Err(bad("no PE header"));
    }
    let h = Headers::at(pe as usize, &coff).ok_or_else(|| bad("no PE header"))?;
    if h.sections > SECTIONS_MAX {
        return Err(bad("too many sections"));
    }
    let mut table = vec![0u8; h.sections * 40];
    f.seek(SeekFrom::Start(h.table as u64))?;
    f.read_exact(&mut table)?;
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

fn find<'a>(s: &[&'a Section], name: &str) -> Option<&'a Section> {
    s.iter().find(|x| x.name == name).copied()
}

/// The sections of profile `n` of a multi-profile UKI, with its `.profile` first: its own, and the base ones
/// (those before the first `.profile`) it has none of by name. A UKI without profiles has the one, 0.
fn profile(s: &[Section], n: u32) -> io::Result<Vec<&Section>> {
    let marks: Vec<usize> = s.iter().enumerate().filter(|(_, x)| x.name == ".profile").map(|(i, _)| i).collect();
    let Some(&first) = marks.first() else {
        return if n == 0 { Ok(s.iter().collect()) } else { Err(bad("no profiles")) };
    };
    let at = *marks.get(n as usize).ok_or_else(|| bad("no such profile"))?;
    let own = &s[at..marks.get(n as usize + 1).copied().unwrap_or(s.len())];
    let base = s[..first].iter().filter(|b| !own.iter().any(|o| o.name == b.name));
    Ok(own.iter().chain(base).collect())
}

/// The base sections (those before the first `.profile`) and profile `n`'s own, apart.
fn groups(s: &[Section], n: u32) -> [&[Section]; 2] {
    let marks: Vec<usize> = s.iter().enumerate().filter(|(_, x)| x.name == ".profile").map(|(i, _)| i).collect();
    let end = |i: usize| marks.get(i).copied().unwrap_or(s.len());
    let own = marks.get(n as usize).map_or(&s[..0], |&at| &s[at..end(n as usize + 1)]);
    [&s[..end(0)], own]
}

/// The `.dtbauto` systemd-stub picks for `machine` in these groups of sections: in each, the first whose
/// DeviceTree's first compatible is the one wanted, given the group's `.hwids`; a later group's pick wins.
fn dtbauto<'a>(f: &mut (impl Read + Seek), groups: &[&'a [Section]], machine: &Machine) -> Option<&'a Section> {
    let mut picked = None;
    for g in groups.iter().filter(|g| g.iter().any(|x| x.name == ".dtbauto")) {
        let hwids = g.iter().find(|x| x.name == ".hwids").and_then(|x| data(f, x, DTB_MAX).ok());
        let Some(want) = machine.wanted(hwids.as_deref()) else { continue };
        let mut fits = |x: &&Section| data(f, x, DTB_MAX).ok().and_then(|d| chid::compatible(&d)) == Some(want.clone());
        picked = g.iter().filter(|x| x.name == ".dtbauto").find(&mut fits).or(picked);
    }
    picked
}

/// How many profiles a UKI has, from 1.
fn profiles(s: &[Section]) -> u32 {
    (s.iter().filter(|x| x.name == ".profile").count() as u32).max(1)
}

fn text(f: &mut (impl Read + Seek), s: &Section) -> io::Result<String> {
    Ok(String::from_utf8_lossy(&bytes(f, s)?).trim_end_matches('\0').trim().to_string())
}

/// A .cmdline, as [`decoded`].
fn cmdline(f: &mut (impl Read + Seek), s: &Section) -> io::Result<String> {
    Ok(decoded(&bytes(f, s)?).trim().to_string())
}

/// A text section's bytes.
fn bytes(f: &mut (impl Read + Seek), s: &Section) -> io::Result<Vec<u8>> {
    if s.len > TEXT_MAX {
        return Err(bad("a text section that large"));
    }
    let mut b = vec![0u8; s.len as usize];
    f.seek(SeekFrom::Start(s.at))?;
    f.read_exact(&mut b)?;
    Ok(b)
}

/// Kernel arguments as systemd-stub decodes them, and so measures them.
pub(crate) fn decoded(b: &[u8]) -> String {
    String::from_utf16_lossy(&psboot_chain::ucs2::decode(b).collect::<Vec<_>>())
}

/// Its command line and os-release, for the menu and the entry id, of one profile; how many it has, and that
/// profile's own `.profile` (ID=, TITLE=).
pub struct Info {
    pub cmdline: String,
    pub osrel: String,
    pub profiles: u32,
    pub profile: String,
}

/// [`info_at`] profile 0, as a firmware boots it.
pub fn info(path: &Path) -> io::Result<Info> {
    info_at(&mut psboot_rt::open_file(path, 0)?, 0)
}

/// Whether `path` is an EFI program that is not Linux: a PE image without a `.linux`.
pub fn program(path: &Path) -> bool {
    let s = psboot_rt::open_file(path, 0).and_then(|mut f| sections(&mut f));
    s.is_ok_and(|s| s.iter().all(|x| x.name != ".linux"))
}

/// [`info`] of profile `n` of a UKI that is read already.
pub fn info_at(f: &mut (impl Read + Seek), n: u32) -> io::Result<Info> {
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

/// An os-release value, unquoted; the last, when a key is given twice.
pub fn osrel<'a>(osrel: &'a str, key: &str) -> Option<&'a str> {
    let v = osrel.lines().filter_map(|l| l.strip_prefix(key)?.strip_prefix('=')).next_back()?;
    Some(v.trim().trim_matches(['"', '\'']))
}

/// What systemd-stub measures of profile `n` on `machine`, to `each`: each section's name and its data as it
/// has it in memory.
pub fn measured(
    f: &mut (impl Read + Seek),
    n: u32,
    machine: &Machine,
    mut each: impl FnMut(&str, &mut dyn Read) -> io::Result<()>,
) -> io::Result<()> {
    let all = sections(f)?;
    let s = profile(&all, n)?;
    let auto = dtbauto(f, &groups(&all, n), machine);
    for name in MEASURED {
        let x = if name == ".dtbauto" { auto } else { find(&s, name) };
        let Some(x) = x.filter(|x| x.virt > 0) else { continue };
        f.seek(SeekFrom::Start(x.at))?;
        let exact = Exact { inner: f.by_ref(), left: x.len };
        each(name, &mut exact.chain(io::repeat(0).take(x.virt.saturating_sub(x.len))))?;
    }
    Ok(())
}

/// `left` bytes of `inner`: an error where it ends before them.
struct Exact<R> {
    inner: R,
    left: u64,
}

impl<R: Read> Read for Exact<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.left == 0 || buf.is_empty() {
            return Ok(0);
        }
        let want = self.left.min(buf.len() as u64) as usize;
        let n = self.inner.read(&mut buf[..want])?;
        if n == 0 {
            return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "section past the end of the file"));
        }
        self.left -= n as u64;
        Ok(n)
    }
}

/// A section whole, as systemd-stub has it in memory: zeros after its data to its virtual size.
fn data(f: &mut (impl Read + Seek), x: &Section, max: u64) -> io::Result<Vec<u8>> {
    if x.virt > max {
        return Err(bad(&format!("a {} that large", x.name)));
    }
    let mut b = vec![0; x.len as usize];
    f.seek(SeekFrom::Start(x.at))?;
    f.read_exact(&mut b)?;
    b.resize(x.virt as usize, 0);
    Ok(b)
}

/// Profile `n`'s section `name`, if it has one.
pub fn section(f: &mut (impl Read + Seek), n: u32, name: &str, max: u64) -> io::Result<Option<Vec<u8>>> {
    let all = sections(f)?;
    find(&profile(&all, n)?, name).map(|x| data(f, x, max)).transpose()
}

/// Profile `n`'s DeviceTree as systemd-stub installs it, if it has one: its .dtbauto for `machine`, else its .dtb.
pub fn dtb(path: &Path, n: u32, machine: &Machine) -> io::Result<Option<Vec<u8>>> {
    let f = &mut psboot_rt::open_file(path, 0)?;
    let all = sections(f)?;
    match dtbauto(f, &groups(&all, n), machine) {
        Some(x) => data(f, x, DTB_MAX).map(Some),
        None => find(&profile(&all, n)?, ".dtb").map(|x| data(f, x, DTB_MAX)).transpose(),
    }
}

/// What a systemd-stub addon (`*.addon.efi`) brings: a PE with some of a UKI's sections and no kernel.
#[derive(Default, PartialEq, Debug)]
pub struct Addon {
    pub cmdline: Option<String>,
    pub dtb: Option<Vec<u8>>,
    pub ucode: Option<Vec<u8>>,
    pub initrd: Option<Vec<u8>>,
    /// The kernel release it is for, when it names one.
    pub uname: Option<String>,
}

/// The addon in `b`, its DeviceTree its .dtbauto for `machine` else its .dtb; an error for a UKI (it has a
/// .linux), which is none.
pub fn addon(b: &[u8], machine: &Machine) -> io::Result<Addon> {
    let f = &mut io::Cursor::new(b);
    let all = sections(f)?;
    let s: Vec<&Section> = all.iter().collect();
    if find(&s, ".linux").is_some() {
        return Err(bad("a UKI, not an addon"));
    }
    let max = b.len() as u64;
    let mut blob = |name| find(&s, name).map(|x| data(f, x, max)).transpose();
    let (dtb, ucode, initrd) = (blob(".dtb")?, blob(".ucode")?, blob(".initrd")?);
    let dtb = match dtbauto(f, &[&all[..]], machine) {
        Some(x) => Some(data(f, x, max)?),
        None => dtb,
    };
    let cmdline = find(&s, ".cmdline").map(|x| cmdline(f, x)).transpose()?;
    let uname = find(&s, ".uname").map(|x| text(f, x)).transpose()?;
    Ok(Addon { cmdline, uname, dtb, ucode, initrd })
}

/// An error when what [`split_at`] copies into memory is more than `room`.
fn fits(s: &[&Section], room: u64) -> io::Result<()> {
    let size: u64 = [".linux", ".ucode", ".initrd"].iter().filter_map(|n| find(s, n)).map(|x| x.len).sum();
    if size > room {
        return Err(io::Error::other(format!("{} MiB, more than the memory free for it", size >> 20)));
    }
    Ok(())
}

/// The kernel and initrd as files in `dir`: its microcode (.ucode) first in the initrd, as systemd-stub puts
/// it. A UKI with neither gets an empty cpio archive: kexec_file_load wants one.
pub fn split(path: &Path, dir: &Path) -> io::Result<(PathBuf, PathBuf)> {
    split_at(&mut psboot_rt::open_file(path, 0)?, dir, 0)
}

/// [`split`] of profile `n` of a UKI that is read already.
pub fn split_at(f: &mut (impl Read + Seek), dir: &Path, n: u32) -> io::Result<(PathBuf, PathBuf)> {
    let all = sections(f)?;
    let s = profile(&all, n)?;
    fits(&s, psboot_rt::room())?;
    fs::create_dir_all(dir)?;
    let (kernel, initrd) = (dir.join("linux"), dir.join("initrd"));
    let mut copy = |name: &str, to: &mut File| -> io::Result<bool> {
        let Some(x) = find(&s, name) else { return Ok(false) };
        f.seek(SeekFrom::Start(x.at))?;
        let n = io::copy(&mut f.by_ref().take(x.len), to)?;
        if n == x.len { Ok(true) } else { Err(bad("section past the end of the file")) }
    };
    if !copy(".linux", &mut File::create(&kernel)?)? {
        return Err(bad("no .linux"));
    }
    let out = &mut File::create(&initrd)?;
    let ucode = copy(".ucode", out)?;
    let at = out.stream_position()?;
    out.write_all(&[0; 3][..(at.next_multiple_of(4) - at) as usize])?;
    if !copy(".initrd", out)? && !ucode {
        out.write_all(psboot_formats::cpio::EMPTY)?;
    }
    Ok((kernel, initrd))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A PE with the sections of a UKI, as ukify lays them out.
    pub fn fake(dir: &Path, parts: &[(&str, &[u8])]) -> PathBuf {
        let mut pe = vec![0u8; 0x80];
        pe[..2].copy_from_slice(b"MZ");
        pe[0x3c..0x40].copy_from_slice(&0x40u32.to_le_bytes());
        pe[0x40..0x44].copy_from_slice(b"PE\0\0");
        pe[0x46..0x48].copy_from_slice(&(parts.len() as u16).to_le_bytes());
        pe[0x54..0x56].copy_from_slice(&0x20u16.to_le_bytes());
        let table = 0x40 + 24 + 0x20;
        pe.resize(table + parts.len() * 40, 0);
        let mut at = (pe.len() as u32).div_ceil(0x200) * 0x200;
        let mut data = vec![];
        for (i, (name, d)) in parts.iter().enumerate() {
            let e = table + i * 40;
            pe[e..e + name.len()].copy_from_slice(name.as_bytes());
            pe[e + 8..e + 12].copy_from_slice(&(d.len() as u32).to_le_bytes());
            let raw = (d.len() as u32).div_ceil(0x200) * 0x200;
            pe[e + 16..e + 20].copy_from_slice(&raw.to_le_bytes());
            pe[e + 20..e + 24].copy_from_slice(&at.to_le_bytes());
            data.push((at as usize, *d));
            at += raw;
        }
        pe.resize(at as usize, 0);
        for (o, d) in data {
            pe[o..o + d.len()].copy_from_slice(d);
        }
        let p = dir.join("test.efi");
        fs::write(&p, pe).unwrap();
        p
    }

    #[test]
    fn a_section_table_past_the_most_is_refused() {
        let dir = std::env::temp_dir().join(format!("psboot-uki-sections-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let count = |n| sections(&mut File::open(fake(&dir, &vec![(".x", &b"x"[..]); n])).unwrap()).map(|s| s.len());
        assert_eq!(count(SECTIONS_MAX).unwrap(), SECTIONS_MAX);
        assert!(count(SECTIONS_MAX + 1).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_section_cut_short_is_not_measured() {
        let dir = std::env::temp_dir().join(format!("psboot-uki-short-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let b = fs::read(fake(&dir, &[(".linux", b"KERNEL")])).unwrap();
        let at = b.windows(6).position(|w| w == b"KERNEL").unwrap();
        let measure = |b: &[u8]| {
            let each = |_: &str, d: &mut dyn Read| io::copy(d, &mut io::sink()).map(drop);
            measured(&mut io::Cursor::new(b), 0, &Machine::Ids(vec![]), each)
        };
        assert!(measure(&b).is_ok());
        assert_eq!(measure(&b[..at + 3]).unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
        fs::remove_dir_all(dir).unwrap();
    }

    /// As systemd-stub: UTF-8 without what UCS-2 cannot hold, and in PCR 11 neither an empty section, .efifw nor one of
    /// psboot's own.
    #[test]
    fn decoded_and_measured() {
        let dir = std::env::temp_dir().join(format!("psboot-uki-decoded-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let line = b" a=\xc3\xa9\xed\x95\x9c b=\xff\xf0\x9f\x98\xba! \0past";
        let parts: [(&str, &[u8]); 5] = [
            (".linux", b"K"),
            (".cmdline", line),
            (".ucode", b""),
            (".efifw", b"F"),
            (crate::version::MACHINE, b"ps5"),
        ];
        let p = fake(&dir, &parts);
        let mut f = File::open(&p).unwrap();
        assert_eq!(info_at(&mut f, 0).unwrap().cmdline, "a=\u{e9}\u{d55c} b=!");
        let mut names = vec![];
        measured(&mut f, 0, &Machine::Ids(vec![]), |n, _| {
            names.push(n.to_string());
            Ok(())
        })
        .unwrap();
        assert_eq!(names, [".linux", ".cmdline"]);
        let p = fake(&dir, &[(".cmdline", line)]);
        assert_eq!(
            addon(&fs::read(p).unwrap(), &Machine::Ids(vec![])).unwrap().cmdline.as_deref(),
            Some("a=\u{e9}\u{d55c} b=!")
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn split_and_info() {
        let dir = std::env::temp_dir().join(format!("psboot-uki-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let rel = b"NAME=Fedora\nPRETTY_NAME=\"Fedora Linux 44\"\nVERSION_ID=44\n";
        let p = fake(&dir, &[(".osrel", rel), (".cmdline", b"root=LABEL=os rw\n\0"), (".linux", b"KERNEL")]);
        let i = info(&p).unwrap();
        assert_eq!(i.cmdline, "root=LABEL=os rw");
        assert_eq!(osrel(&i.osrel, "PRETTY_NAME"), Some("Fedora Linux 44"));
        assert_eq!(osrel(&i.osrel, "NAME"), Some("Fedora"));
        let (k, r) = split(&p, &dir.join("out")).unwrap();
        assert_eq!(fs::read(k).unwrap(), b"KERNEL");
        assert_eq!(fs::read(r).unwrap(), psboot_formats::cpio::EMPTY);
        assert_eq!(psboot_formats::cpio::EMPTY.len() % 4, 0);
        assert!(info(&dir.join("out/linux")).is_err());
        // A command line of 4 GiB in a file with holes.
        let mut pe = fs::read(&p).unwrap();
        let e = 0x40 + 24 + 0x20 + 40;
        pe[e + 8..e + 12].fill(0xff);
        pe[e + 16..e + 20].fill(0xff);
        fs::write(&p, pe).unwrap();
        File::options().write(true).open(&p).unwrap().set_len(5 << 30).unwrap();
        assert!(info(&p).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn microcode_and_addons() {
        let dir = std::env::temp_dir().join(format!("psboot-uki-more-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        // Microcode goes first, the initrd at the next multiple of 4 after it.
        let p = fake(&dir, &[(".ucode", b"UCODE"), (".linux", b"KERNEL"), (".initrd", b"CPIO"), (".pcrsig", b"{}")]);
        let (k, r) = split(&p, &dir.join("out")).unwrap();
        assert_eq!((fs::read(k).unwrap(), fs::read(r).unwrap()), (b"KERNEL".to_vec(), b"UCODE\0\0\0CPIO".to_vec()));
        let f = &mut File::open(&p).unwrap();
        assert_eq!(section(f, 0, ".pcrsig", 2).unwrap(), Some(b"{}".to_vec()));
        assert!(section(f, 0, ".pcrpkey", 2).unwrap().is_none() && section(f, 0, ".pcrsig", 1).is_err());
        let p = fake(&dir, &[(".ucode", b"UCODE"), (".linux", b"KERNEL")]);
        assert_eq!(fs::read(split(&p, &dir.join("out")).unwrap().1).unwrap(), b"UCODE\0\0\0");
        let all = sections(&mut File::open(&p).unwrap()).unwrap();
        let s: Vec<_> = all.iter().collect();
        assert!(fits(&s, 11).is_ok() && fits(&s, 10).is_err());
        // An addon has some of the sections, and no kernel.
        let none = &Machine::Ids(vec![]);
        assert!(addon(&fs::read(p).unwrap(), none).is_err() && addon(b"MZ", none).is_err());
        let auto = tree("vendor,a");
        let a = fake(&dir, &[(".cmdline", b" a=1\tb\n\0"), (".uname", b"6.1\0"), (".dtb", b"DT"), (".dtbauto", &auto)]);
        let mut want = Addon {
            cmdline: Some("a=1\tb".into()),
            uname: Some("6.1".into()),
            dtb: Some(b"DT".to_vec()),
            ..Default::default()
        };
        let a = fs::read(a).unwrap();
        assert_eq!(addon(&a, none).unwrap(), want);
        want.dtb = Some(auto);
        assert_eq!(addon(&a, &Machine::Tree(b"vendor,a".to_vec())).unwrap(), want);
        fs::remove_dir_all(dir).unwrap();
    }

    /// A DeviceTree with a root and its compatible.
    fn tree(compatible: &str) -> Vec<u8> {
        let props = vec![("compatible".to_string(), [compatible.as_bytes(), b"\0vendor,soc\0"].concat())];
        psboot_formats::fdt::Fdt {
            reserved: vec![],
            boot_cpu: 0,
            root: psboot_formats::fdt::Node { props, ..Default::default() },
        }
        .write()
    }

    #[test]
    fn dtbauto_as_systemd_stub() {
        let dir = std::env::temp_dir().join(format!("psboot-uki-auto-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let (a, b, c) = (tree("vendor,a"), tree("test,device-2"), tree("vendor,c"));
        // systemd's test .hwids: on "Second Vendor"'s machine, Device 2.
        let hwids = crate::chid::tests::hwids(&[
            (chid::DEVICETREE, "Device 1", "test,device-1", &["75caebc1-5b41-5d33-a262-154720304180"]),
            (chid::DEVICETREE, "Device 2", "test,device-2", &["6ff16153-a32f-548a-9cd7-3574a5d0caa4"]),
        ]);
        let second = ["Second Vendor", "Laptop 2", "Device 2", "KD02", "Second ODM", "SODM2"];
        let ids = Machine::Ids(crate::chid::tests::fields(second, None).chids());
        let tree_of = |c: &str| Machine::Tree(c.as_bytes().to_vec());
        let parts: [(&str, &[u8]); 6] = [
            (".linux", b"K"),
            (".dtb", b"PLAIN"),
            (".dtbauto", &a),
            (".dtbauto", &b),
            (".dtbauto", &c),
            (".hwids", &hwids),
        ];
        let p = fake(&dir, &parts);
        // By the tree's compatible, else by hardware ID, else the .dtb.
        assert_eq!(dtb(&p, 0, &tree_of("vendor,c")).unwrap(), Some(c.clone()));
        assert_eq!(dtb(&p, 0, &ids).unwrap(), Some(b.clone()));
        assert_eq!(dtb(&p, 0, &tree_of("vendor,x")).unwrap(), Some(b"PLAIN".to_vec()));
        assert_eq!(dtb(&p, 0, &Machine::Ids(vec![])).unwrap(), Some(b"PLAIN".to_vec()));
        // Measured: the one picked, after .profile and before .hwids.
        let measure = |p: &Path, n, m: &Machine| {
            let mut v = vec![];
            measured(&mut File::open(p).unwrap(), n, m, |name, d| {
                let mut b = vec![];
                d.read_to_end(&mut b)?;
                v.push((name.to_string(), b));
                Ok(())
            })
            .unwrap();
            v
        };
        let names = |v: Vec<(String, Vec<u8>)>| v.into_iter().map(|x| x.0).collect::<Vec<_>>();
        assert_eq!(names(measure(&p, 0, &tree_of("vendor,x"))), [".linux", ".dtb", ".hwids"]);
        let v = measure(&p, 0, &ids);
        assert_eq!(v[2], (".dtbauto".to_string(), b.clone()));
        assert_eq!(names(v), [".linux", ".dtb", ".dtbauto", ".hwids"]);
        // A .hwids that is not one: no match, and no panic.
        for bad in [&hwids[..30], &hwids[..hwids.len() - 1], &[0xff; 64][..]] {
            let p = fake(&dir, &[(".linux", b"K"), (".dtbauto", &b), (".hwids", bad)]);
            assert_eq!(dtb(&p, 0, &ids).unwrap(), None);
        }
        // Profiles: the base sections' .hwids is for the base's .dtbauto, the profile's own for its own,
        // and a profile's own that fits wins.
        let parts: [(&str, &[u8]); 7] = [
            (".linux", b"K"),
            (".dtbauto", &a),
            (".hwids", &hwids),
            (".dtbauto", &b),
            (".profile", b"ID=one"),
            (".profile", b"ID=two"),
            (".dtbauto", &c),
        ];
        let p = fake(&dir, &parts);
        assert_eq!(dtb(&p, 0, &tree_of("vendor,c")).unwrap(), None);
        assert_eq!(dtb(&p, 1, &tree_of("vendor,c")).unwrap(), Some(c.clone()));
        assert_eq!(dtb(&p, 1, &tree_of("vendor,a")).unwrap(), Some(a));
        assert_eq!(dtb(&p, 1, &ids).unwrap(), Some(b));
        assert_eq!(names(measure(&p, 1, &tree_of("vendor,c"))), [".linux", ".profile", ".dtbauto", ".hwids"]);
        fs::remove_dir_all(dir).unwrap();
    }
}
