//! A BIOS PC: uboot-shim on the disk, started by boot code in its MBR (the shim's first 0x1b8 bytes, uefi/setup.S).
//! That code reads psboot.efi too, from the blocks it is told ([`App`]); without them, or when they are not it any
//! more, U-Boot looks for it.
use psboot_blk::gpt::{self, BIOS_BOOT};
use std::fs::File;
use std::io;
use std::os::unix::fs::FileExt;

/// The sector the shim reads by, and the disk's must be.
pub const SECTOR: u64 = 512;
/// The MBR's boot code: before the disk's signature and the partitions.
const CODE: usize = 0x1b8;
/// Where the MBR and the shim keep the shim's first LBA.
const LBA: usize = 0x1b0;
/// What only psboot's boot code says.
const SAYS: &[u8] = b"psboot: cannot read the shim";
/// The shim's header: setup's sectors, the 32-bit part's size in 16 bytes, the initrd's address and size.
const SETUP_SECTS: usize = 0x1f1;
const SYSSIZE: usize = 0x1f4;
const RAMDISK: usize = 0x218;
/// psboot.efi's extents in the shim (setup.S, extents), 12 bytes each.
const EXTENTS: usize = 4 * 512;
const EXTENTS_MAX: usize = 42;
/// The command line's sector in the shim (setup.S, cmdline).
const CMDLINE: usize = 5 * 512;
/// Where psboot.efi is read to: above the shim and U-Boot (uefi/src/lib.rs).
const LOAD: u32 = 64 << 20;

fn bad(what: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, what)
}

/// psboot.efi on the shim's own disk.
#[derive(Clone, Debug, PartialEq)]
pub struct App {
    pub size: u32,
    /// Each one's first LBA and sectors, in the file's order.
    pub extents: Vec<(u64, u32)>,
}

impl App {
    /// The file whose blocks, `per` sectors each, are `blocks` on the partition that starts at the LBA `start`.
    pub fn new(size: usize, blocks: impl IntoIterator<Item = u64>, per: u32, start: u64) -> io::Result<App> {
        let mut extents: Vec<(u64, u32)> = vec![];
        for b in blocks {
            let at = start + b * per as u64;
            match extents.last_mut() {
                Some((first, n)) if *first + *n as u64 == at => *n += per,
                _ => extents.push((at, per)),
            }
        }
        if extents.len() > EXTENTS_MAX {
            return Err(bad(format!("in {} pieces on the disk; {EXTENTS_MAX} at most", extents.len())));
        }
        let size = u32::try_from(size).map_err(|_| bad("too big".into()))?;
        if extents.iter().map(|e| e.1 as u64 * SECTOR).sum::<u64>() < size as u64 {
            return Err(bad("shorter on the disk than it is".into()));
        }
        Ok(App { size, extents })
    }

    /// What the disk has there.
    pub fn read(&self, disk: &File) -> io::Result<Vec<u8>> {
        let mut b = vec![];
        for &(at, n) in &self.extents {
            let from = b.len();
            b.resize(from + n as usize * SECTOR as usize, 0);
            disk.read_exact_at(&mut b[from..], at * SECTOR)?;
        }
        b.truncate(self.size as usize);
        Ok(b)
    }
}

/// The boot code of the shim `shim`, a uefi/build.sh's, for `app`. `line` is its command line's sector: the kernel
/// arguments U-Boot gives psboot.efi, then on lines of their own what the shim (efi_crc=) and U-Boot (bootopt=) read.
pub fn code(shim: &[u8], line: &str, app: Option<&App>) -> io::Result<Vec<u8>> {
    if shim.len() < CMDLINE + 512 || shim[0x1fe..0x200] != [0x55, 0xaa] || shim[SETUP_SECTS] != 5 || !says(shim) {
        return Err(bad("not a uboot-shim with MBR boot code".into()));
    }
    if line.len() >= 512 {
        return Err(bad("the command line is longer than 511 bytes".into()));
    }
    let mut s = shim.to_vec();
    s[EXTENTS..CMDLINE + 512].fill(0);
    s[CMDLINE..CMDLINE + line.len()].copy_from_slice(line.as_bytes());
    s[RAMDISK..RAMDISK + 8].fill(0);
    if let Some(a) = app {
        s[RAMDISK..RAMDISK + 4].copy_from_slice(&LOAD.to_le_bytes());
        s[RAMDISK + 4..RAMDISK + 8].copy_from_slice(&a.size.to_le_bytes());
        for (to, (at, n)) in s[EXTENTS..CMDLINE].chunks_exact_mut(12).zip(&a.extents) {
            to[..8].copy_from_slice(&at.to_le_bytes());
            to[8..].copy_from_slice(&n.to_le_bytes());
        }
    }
    Ok(s)
}

fn says(b: &[u8]) -> bool {
    b[..LBA].windows(SAYS.len()).any(|w| w == SAYS)
}

fn mbr(disk: &File) -> io::Result<[u8; 512]> {
    let mut b = [0; 512];
    disk.read_exact_at(&mut b, 0)?;
    Ok(b)
}

/// Where the shim goes on a disk with sectors of `sector` bytes: the BIOS boot partition of a GPT disk (one partition
/// of the MBR is GPT's, a hybrid MBR's too), else the gap between an MBR and its first partition. Its first LBA and
/// sectors.
pub fn place(disk: &File, sector: u64) -> io::Result<(u64, u64)> {
    if sector != SECTOR {
        return Err(bad(format!("sectors of {sector} bytes: the shim reads 512-byte ones")));
    }
    let mbr = mbr(disk)?;
    if (0..4).any(|i| mbr[0x1c2 + 16 * i] == 0xee) {
        let e = gpt::read(disk, SECTOR).ok_or_else(|| bad("no GPT".into()))?;
        let p = e.iter().find(|e| e.kind == BIOS_BOOT).ok_or_else(|| bad("no BIOS boot partition".into()))?;
        return Ok((p.first_lba, p.last_lba + 1 - p.first_lba));
    }
    let first = (0..4)
        .map(|i| &mbr[0x1be + 16 * i..0x1ce + 16 * i])
        .filter(|p| p[4] != 0)
        .map(|p| u32::from_le_bytes([p[8], p[9], p[10], p[11]]) as u64)
        .min()
        .ok_or_else(|| bad("no partitions".into()))?;
    Ok((1, first.saturating_sub(1)))
}

/// Whether `len` bytes of boot code have room on the disk.
pub fn fits(disk: &File, sector: u64, len: usize) -> io::Result<()> {
    match place(disk, sector)?.1 * SECTOR {
        room if len as u64 > room => Err(bad(format!("{room} bytes of room for the shim's {len}"))),
        _ => Ok(()),
    }
}

/// [`code`]'s on the disk: of the shim in its place the sectors that change, its first one before the rest
/// ([`cut_short`]), then the MBR's, which starts it. Returns the shim's first LBA.
pub fn write(disk: &File, sector: u64, code: &[u8]) -> io::Result<u64> {
    fits(disk, sector, code.len())?;
    let (lba, _) = place(disk, sector)?;
    let mut s = code.to_vec();
    s[LBA..LBA + 8].copy_from_slice(&lba.to_le_bytes());
    let mut there = vec![0; s.len()];
    disk.read_exact_at(&mut there, lba * SECTOR)?;
    let n = SECTOR as usize;
    for (i, (new, _)) in s.chunks(n).zip(there.chunks(n)).enumerate().filter(|(_, (new, old))| new != old) {
        disk.write_all_at(new, (lba + i as u64) * SECTOR)?;
        if i == 0 {
            disk.sync_all()?;
        }
    }
    disk.sync_all()?;
    start(disk, &s)?;
    Ok(lba)
}

/// The boot code of `sector` in the MBR, whose signature and partitions stay.
fn start(disk: &File, sector: &[u8]) -> io::Result<()> {
    let mut b = mbr(disk)?;
    b[..CODE].copy_from_slice(&sector[..CODE]);
    b[0x1fe..].copy_from_slice(&[0x55, 0xaa]);
    disk.write_all_at(&b, 0)?;
    disk.sync_all()
}

/// psboot's boot code as it is on the disk, as [`code`] made it; None where the MBR's is another's.
pub fn installed(disk: &File) -> io::Result<Option<Vec<u8>>> {
    let b = mbr(disk)?;
    if !says(&b) {
        return Ok(None);
    }
    let at = u64::from_le_bytes(b[LBA..LBA + 8].try_into().unwrap()) * SECTOR;
    let mut s = vec![0; CMDLINE + 512];
    disk.read_exact_at(&mut s, at)?;
    if s[..LBA + 8] != b[..LBA + 8] || s[SETUP_SECTS] != 5 {
        return Ok(None);
    }
    let size = u32::from_le_bytes(s[SYSSIZE..SYSSIZE + 4].try_into().unwrap()) as usize * 16;
    if size > 16 << 20 {
        return Ok(None);
    }
    let head = s.len();
    s.resize(head + size, 0);
    // The last of syssize's 16 bytes may be past what was written.
    disk.read_exact_at(&mut s[head..], at + head as u64)?;
    s[LBA..LBA + 8].fill(0);
    Ok(Some(s))
}

/// The command line's sector of boot code.
pub fn line(code: &[u8]) -> String {
    let b = code.get(CMDLINE..CMDLINE + 512).unwrap_or_default();
    String::from_utf8_lossy(b).trim_end_matches('\0').into()
}

/// The most of the shim's place [`saved`] keeps: what other boot loaders have there is smaller.
const KEEP: u64 = 1 << 20;

/// The boot code of whoever's the disk is, for [`restore`]: its MBR, then what is where a shim of `len` bytes goes.
pub fn saved(disk: &File, sector: u64, len: usize) -> io::Result<Vec<u8>> {
    let (lba, n) = place(disk, sector)?;
    let mut b = mbr(disk)?.to_vec();
    b.resize(512 + (n * SECTOR).min(KEEP.max(len as u64)) as usize, 0);
    disk.read_exact_at(&mut b[512..], lba * SECTOR)?;
    Ok(b)
}

/// Whether `now`, just [`saved`], is what an install that had kept `before` left when it was cut short: that MBR, and
/// psboot's shim in place of what it started.
pub fn cut_short(now: &[u8], before: &[u8]) -> bool {
    now.get(512..1024).is_some_and(says) && before.get(..CODE) == now.get(..CODE)
}

/// The boot code [`saved`] kept back on the disk.
pub fn restore(disk: &File, sector: u64, saved: &[u8]) -> io::Result<()> {
    if saved.len() <= 512 {
        return Err(bad("no boot code to put back".into()));
    }
    fits(disk, sector, saved.len() - 512)?;
    disk.write_all_at(&saved[512..], place(disk, sector)?.0 * SECTOR)?;
    disk.sync_all()?;
    start(disk, saved)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::process::{Command, Stdio};

    fn disk(script: &str) -> (std::path::PathBuf, File) {
        let img = std::env::temp_dir().join(format!("psboot-bios-{}-{}.img", std::process::id(), script.len()));
        File::create(&img).unwrap().set_len(8 << 20).unwrap();
        let mut c = Command::new("sfdisk").args(["--quiet"]).arg(&img).stdin(Stdio::piped()).spawn().unwrap();
        c.stdin.take().unwrap().write_all(script.as_bytes()).unwrap();
        assert!(c.wait().unwrap().success());
        let f = File::options().read(true).write(true).open(&img).unwrap();
        (img, f)
    }

    fn install(d: &File, shim: &[u8], line: &str) -> io::Result<u64> {
        write(d, SECTOR, &code(shim, line, None)?)
    }

    fn shim(len: usize) -> Vec<u8> {
        let mut s: Vec<u8> = (0..len).map(|i| (i % 251) as u8 | 1).collect();
        s[SETUP_SECTS] = 5;
        s[SYSSIZE..SYSSIZE + 4].copy_from_slice(&((len - 6 * 512).div_ceil(16) as u32).to_le_bytes());
        s[0x100..0x100 + SAYS.len()].copy_from_slice(SAYS);
        s[LBA..LBA + 8].fill(0);
        s[0x1fe..0x200].copy_from_slice(&[0x55, 0xaa]);
        s
    }

    #[test]
    fn gpt_bios_boot() {
        let (img, f) = disk(&format!("label: gpt\nstart=2048, size=2048, type={BIOS_BOOT}\nstart=4096, type=uefi\n"));
        let s = shim(600 * 1024);
        assert_eq!(install(&f, &s, "console=ttyS0").unwrap(), 2048);
        let d = std::fs::read(&img).unwrap();
        let at = 2048 * 512;
        assert_eq!(d[..0x1b0], s[..0x1b0]);
        assert_eq!(d[LBA..LBA + 8], 2048u64.to_le_bytes());
        assert_eq!(d[0x1c2], 0xee, "the protective MBR's partition stays");
        assert_eq!(d[at + LBA..at + LBA + 8], 2048u64.to_le_bytes());
        assert_eq!(&d[at + CMDLINE..at + CMDLINE + 14], b"console=ttyS0\0");
        assert_eq!(d[at + CMDLINE + 512..at + s.len()], s[CMDLINE + 512..]);
        assert!(install(&f, &shim(2 << 20), "").is_err(), "bigger than the partition");
        std::fs::remove_file(img).unwrap();
    }

    #[test]
    fn mbr_gap() {
        let (img, f) = disk("label: dos\nstart=4096, type=c\n");
        assert_eq!(place(&f, SECTOR).unwrap(), (1, 4095));
        install(&f, &shim(100 * 1024), "").unwrap();
        let d = std::fs::read(&img).unwrap();
        assert_eq!(u32::from_le_bytes(d[0x1c6..0x1ca].try_into().unwrap()), 4096, "the partition table stays");
        assert_eq!(d[512 + CMDLINE], 0);
        std::fs::remove_file(img).unwrap();
    }

    #[test]
    fn hybrid_mbr() {
        // Another length of script than gpt_bios_boot's: the image is named by it.
        let (img, f) =
            disk(&format!("label: gpt\nstart=2048, size=2048, type={BIOS_BOOT}\nstart=4096, size=8192, type=uefi\n"));
        // GPT's partition in the MBR's second slot, the ESP in its first, as gdisk makes a hybrid MBR.
        let mut mbr = [0; 512];
        f.read_exact_at(&mut mbr, 0).unwrap();
        mbr.copy_within(0x1be..0x1ce, 0x1ce);
        mbr[0x1be..0x1ce].copy_from_slice(&[0, 0, 0, 0, 0xef, 0, 0, 0, 0, 0x10, 0, 0, 0, 0x30, 0, 0]);
        f.write_all_at(&mbr, 0).unwrap();
        assert_eq!(place(&f, SECTOR).unwrap(), (2048, 2048));
        std::fs::remove_file(img).unwrap();
    }

    #[test]
    fn psboot_efi_by_its_blocks() {
        let a = App::new(9 * 512, [10, 11, 20], 8, 2048).unwrap();
        assert_eq!(a, App { size: 9 * 512, extents: vec![(2128, 16), (2208, 8)] });
        assert!(App::new(25 * 512, [10, 11, 20], 8, 2048).is_err(), "shorter");
        assert!(App::new(512, (0..43).map(|b| 2 * b), 8, 0).is_err(), "too many pieces");
        let (img, f) = disk("label: dos\nstart=2048, type=83 \n");
        f.write_all_at(&[7; 512], 2128 * 512).unwrap();
        assert_eq!(a.read(&f).unwrap()[..513], [&[7; 512][..], &[0]].concat());
        let c = code(&shim(100 * 1024), "quiet\nefi_crc=1", Some(&a)).unwrap();
        assert_eq!(c[RAMDISK..RAMDISK + 8], [LOAD.to_le_bytes(), (9 * 512u32).to_le_bytes()].concat());
        assert_eq!(c[EXTENTS..EXTENTS + 12], [&2128u64.to_le_bytes()[..], &16u32.to_le_bytes()].concat());
        assert_eq!(c[EXTENTS + 20..EXTENTS + 40], [&8u32.to_le_bytes()[..], &[0; 16]].concat());
        std::fs::remove_file(img).unwrap();
    }

    #[test]
    fn what_was_there_comes_back() {
        let (img, f) = disk("label: dos\nlabel-id: 0x1234\nstart=2048, type=83\n");
        f.write_all_at(&[0xeb; CODE], 0).unwrap();
        f.write_all_at(&[0xaa; 300 * 1024], 512).unwrap();
        let before = std::fs::read(&img).unwrap();
        assert_eq!(installed(&f).unwrap(), None);
        let c = code(&shim(600 * 1024), "quiet", None).unwrap();
        let old = saved(&f, SECTOR, c.len()).unwrap();
        write(&f, SECTOR, &c).unwrap();
        assert_eq!(line(&c), "quiet");
        assert_eq!(installed(&f).unwrap(), Some(c));
        restore(&f, SECTOR, &old).unwrap();
        assert!(std::fs::read(&img).unwrap() == before && installed(&f).unwrap().is_none());
        // An install that ended before the MBR; then one over another boot loader's MBR since.
        assert!(!cut_short(&old, &old));
        f.write_all_at(&shim(600 * 1024)[..512], 512).unwrap();
        assert!(cut_short(&saved(&f, SECTOR, 600 * 1024).unwrap(), &old));
        f.write_all_at(&[0xcc; CODE], 0).unwrap();
        assert!(!cut_short(&saved(&f, SECTOR, 600 * 1024).unwrap(), &old));
        std::fs::remove_file(img).unwrap();
    }

    #[test]
    fn no_place() {
        let (img, f) = disk(&format!("label: gpt\nstart=2048, type={}\n", gpt::ESP));
        assert!(install(&f, &shim(100 * 1024), "").is_err());
        assert_eq!(place(&f, 4096).unwrap_err().to_string(), "sectors of 4096 bytes: the shim reads 512-byte ones");
        std::fs::remove_file(img).unwrap();
    }
}
