//! Where files are on their devices, for psboot-stub to read them before Linux.
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use rustix::fd::{AsRawFd, OwnedFd};
use rustix::fs::{self as fs, FileType, Mode, OFlags};
use rustix::ioctl::{Getter, Updater, ioctl};

/// A regular file opened to read, and its size. What it is is looked at before it is opened: it may be a FIFO, which
/// waits, or a device, which opening starts (a watchdog).
pub fn open(p: &str) -> Result<(OwnedFd, u64), String> {
    let err = |e| format!("{p}: {e}");
    let at = fs::open(p, OFlags::PATH | OFlags::CLOEXEC, Mode::empty()).map_err(err)?;
    let st = fs::fstat(&at).map_err(err)?;
    if FileType::from_raw_mode(st.st_mode) != FileType::RegularFile {
        return Err(format!("{p}: not a regular file"));
    }
    let flags = OFlags::RDONLY | OFlags::NOCTTY | OFlags::CLOEXEC;
    let fd = fs::open(format!("/proc/self/fd/{}", at.as_raw_fd()), flags, Mode::empty()).map_err(err)?;
    Ok((fd, st.st_size as u64))
}

/// Where the file is on its file system's device: (offset, length) in bytes, in its order.
pub fn extents(p: &str) -> Result<Vec<(u64, u64)>, String> {
    let (fd, size) = open(p)?;
    let st = fs::fstatfs(&fd).map_err(|e| e.to_string())?;
    // btrfs' addresses are its own, not the device's.
    if st.f_type as u64 == magic::BTRFS {
        return Err("on btrfs: copy it to another file system".into());
    }
    let mut out: Vec<(u64, u64)> = vec![];
    let mut at = 0;
    while at < size {
        let mut m =
            Fiemap { start: at, length: size - at, flags: 1, mapped: 0, count: 64, reserved: 0, extents: [[0; 7]; 64] };
        // FS_IOC_FIEMAP.
        if unsafe { ioctl(&fd, Updater::<0xc020_660b, Fiemap>::new(&mut m)) }.is_err() {
            return bmap(&fd, size, st.f_bsize as u64);
        }
        if m.mapped == 0 {
            return Err(format!("{p}: has a hole"));
        }
        for e in &m.extents[..m.mapped as usize] {
            let [logical, physical, len, _, _, flags, _] = *e;
            // Unknown, delayed, encoded, encrypted, not aligned, inline, tail, unwritten.
            if flags & 0xf8e != 0 || logical != at {
                return Err(format!("{p}: not plain blocks on the disk"));
            }
            push(&mut out, physical, len.min(size - at));
            at += len;
        }
        if out.len() > 2000 {
            return Err(format!("{p}: in too many pieces"));
        }
    }
    Ok(out)
}

#[repr(C)]
struct Fiemap {
    start: u64,
    length: u64,
    flags: u32,
    mapped: u32,
    count: u32,
    reserved: u32,
    /// logical, physical, length, 2 reserved, flags (and 4 bytes reserved), reserved.
    extents: [[u64; 7]; 64],
}

/// linux/fiemap.h: a head of 32 bytes, then 56 an extent.
const _: () = assert!(size_of::<Fiemap>() == 32 + 64 * 56);

fn push(out: &mut Vec<(u64, u64)>, at: u64, len: u64) {
    match out.last_mut() {
        Some(l) if l.0 + l.1 == at => l.1 += len,
        _ => out.push((at, len)),
    }
}

/// [`extents`] by FIBMAP where there is no FIEMAP (FAT, exFAT), a cluster (statfs' block size) at a time.
fn bmap(fd: &OwnedFd, len: u64, cluster: u64) -> Result<Vec<(u64, u64)>, String> {
    let size = block_size(fd)?;
    let step = if cluster > size && cluster.is_multiple_of(size) { cluster } else { size };
    let mut out = vec![];
    for i in 0..len.div_ceil(step) {
        let mut b = (i * step / size) as i32;
        unsafe { ioctl(fd, Updater::<1, i32>::new(&mut b)) }.map_err(|e| format!("FIBMAP: {e}"))?;
        if b <= 0 {
            return Err("a block not on the disk".into());
        }
        push(&mut out, b as u64 * size, step.min(len - i * step));
        if out.len() > 2000 {
            return Err("in too many pieces".into());
        }
    }
    Ok(out)
}

/// The unit of FIBMAP's block numbers (FIGETBSZ): FAT's sector, not the cluster size statfs gives.
fn block_size(fd: &OwnedFd) -> Result<u64, String> {
    match unsafe { ioctl(fd, Getter::<2, i32>::new()) } {
        Ok(n) if n > 0 => Ok(n as u64),
        _ => Err("FIGETBSZ failed".into()),
    }
}

/// Where a file of a mounted image is in it: offset and length. An error unless its first and last blocks say it is
/// in one piece (ISO 9660 keeps a file so; UDF does most of the time).
pub fn block(p: &str) -> Result<(u64, u64), String> {
    let (fd, len) = open(p)?;
    let size = block_size(&fd)?;
    let on_image = |i: u64| -> Result<u64, String> {
        let mut b = i32::try_from(i).map_err(|_| format!("{p}: too large"))?;
        unsafe { ioctl(&fd, Updater::<1, i32>::new(&mut b)) }.map_err(|e| format!("FIBMAP: {e}"))?;
        u64::try_from(b).ok().filter(|b| *b > 0).ok_or_else(|| format!("{p}: a block not on the image"))
    };
    let (first, last) = (on_image(0)?, len.saturating_sub(1) / size);
    if last > 0 && on_image(last)? != first + last {
        return Err(format!("{p}: not in one piece on the image"));
    }
    Ok((first * size, len))
}

/// The block device the file `p` is on ("/dev/sda2"), and where that is mounted.
pub fn device(p: &str) -> Option<(String, String)> {
    let st = fs::stat(p).ok()?;
    let (major, minor) = (fs::major(st.st_dev), fs::minor(st.st_dev));
    let link = fs::readlink(format!("/sys/dev/block/{major}:{minor}"), Vec::new()).ok()?.into_string().ok()?;
    let mounts = super::read("/proc/self/mountinfo")?;
    let at = mounts.lines().find_map(|l| {
        let f: Vec<&str> = l.split(' ').collect();
        (f.get(2) == Some(&format!("{major}:{minor}").as_str()) && f.get(3) == Some(&"/")).then(|| f[4].to_string())
    })?;
    Some((format!("/dev/{}", link.rsplit('/').next()?), at))
}

/// statfs' magic numbers (linux/magic.h) of the file systems plugins tell apart.
pub mod magic {
    pub const BTRFS: u64 = 0x9123_683e;
    pub const MSDOS: u64 = 0x4d44;
    pub const EXFAT: u64 = 0x2011_bab0;
    /// The old ntfs driver's.
    pub const NTFS: u64 = 0x5346_544e;
    pub const NTFS3: u64 = 0x7366_746e;
}

/// The magic number of the file system `p` is on; 0 when unknown.
pub fn fs_type(p: &str) -> u64 {
    fs::statfs(p).map_or(0, |s| s.f_type as u64)
}

/// `path` (names between `/`) under `dir`, each name in whatever case it has there, as FAT and ISO 9660 readers do.
pub fn find_any_case(dir: &str, path: &str) -> Option<String> {
    path.split('/').filter(|n| !n.is_empty()).try_fold(dir.trim_end_matches('/').to_string(), |at, n| {
        let e = psboot_plugin::list(&at).into_iter().find(|f| f.eq_ignore_ascii_case(n))?;
        Some(format!("{at}/{e}"))
    })
}

/// The device's pieces of `len` bytes at `off` in a file that is `extents` there.
pub fn within(extents: &[(u64, u64)], mut off: u64, mut len: u64) -> Option<Vec<(u64, u64)>> {
    let mut out = Vec::new();
    for &(at, n) in extents {
        if len == 0 {
            break;
        }
        if off >= n {
            off -= n;
            continue;
        }
        let k = (n - off).min(len);
        out.push((at + off, k));
        (off, len) = (0, len - k);
    }
    (len == 0).then_some(out)
}

/// Whether `dev` has `magic` at byte `off` of a file that is `extents` there, as its file system says.
pub fn check_magic(dev: &str, extents: &[(u64, u64)], off: u64, magic: &[u8]) -> Result<(), String> {
    let at = within(extents, off, magic.len() as u64).and_then(|p| p.first().map(|p| p.0));
    let at = at.ok_or("past the image's end")?;
    let fd = fs::open(dev, OFlags::RDONLY | OFlags::CLOEXEC, Mode::empty()).map_err(|e| format!("{dev}: {e}"))?;
    let mut b = vec![0; magic.len()];
    match rustix::io::pread(&fd, &mut b, at) {
        Ok(n) if n == magic.len() && b == magic => Ok(()),
        _ => Err(format!("{dev}: the image is not where its file system says ({at})")),
    }
}

#[cfg(test)]
#[test]
fn pieces() {
    let iso = [(1000, 4096), (9000, 4096)];
    assert_eq!(within(&iso, 4000, 200), Some(vec![(5000, 96), (9000, 104)]));
    assert_eq!(within(&iso, 0, 10), Some(vec![(1000, 10)]));
    assert_eq!(within(&iso, 8000, 200), None);
}

/// Found in the second of two pieces, not at the first's start, and not in a file with none.
#[cfg(test)]
#[test]
fn magic_in_place() {
    let dev = std::env::temp_dir().join(format!("psboot-efiboot-{}", std::process::id()));
    let mut b = vec![0u8; 400];
    b[302..304].copy_from_slice(b"MZ");
    std::fs::write(&dev, &b).unwrap();
    let d = dev.to_str().unwrap();
    let extents = [(100, 10), (300, 10)];
    assert_eq!(check_magic(d, &extents, 12, b"MZ"), Ok(()));
    assert_eq!(
        check_magic(d, &extents, 0, b"MZ"),
        Err(format!("{d}: the image is not where its file system says (100)"))
    );
    assert_eq!(check_magic(d, &[], 0, b"MZ"), Err("past the image's end".into()));
    std::fs::remove_file(&dev).unwrap();
    assert!(check_magic(d, &extents, 12, b"MZ").unwrap_err().starts_with(&format!("{d}: ")));
}

/// A FIFO is refused, not waited for; a file's pieces are all of it, each once, and a hole is none.
#[cfg(test)]
#[test]
fn pieces_on_the_disk() {
    let dir = std::env::temp_dir().join(format!("psboot-efiboot-extents-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let path = |n: &str| dir.join(n).to_str().unwrap().to_string();
    let (fifo, file, hole) = (path("fifo"), path("file"), path("hole"));
    fs::mknodat(fs::CWD, fifo.as_str(), FileType::Fifo, Mode::RUSR, 0).unwrap();
    assert_eq!(extents(&fifo), Err(format!("{fifo}: not a regular file")));
    assert_eq!(block(&fifo), Err(format!("{fifo}: not a regular file")));
    const LEN: u64 = (3 << 20) + 5;
    std::fs::write(&file, vec![1; LEN as usize]).unwrap();
    std::fs::File::create(&hole).unwrap().set_len(1 << 20).unwrap();
    // tmpfs is on no disk, btrfs' addresses are not the disk's.
    const TMPFS: u64 = 0x0102_1994;
    if ![TMPFS, magic::BTRFS].contains(&fs_type(&file)) {
        let mut found = extents(&file).unwrap();
        assert_eq!(found.iter().map(|e| e.1).sum::<u64>(), LEN);
        found.sort();
        assert!(found[0].0 > 0 && found.windows(2).all(|w| w[0].0 + w[0].1 <= w[1].0), "{found:?}");
        assert!(extents(&hole).is_err());
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// FIBMAP needs root and a file system that has it (not tmpfs).
#[cfg(test)]
#[test]
#[ignore = "root"]
fn one_piece() {
    use std::io::{Seek, SeekFrom, Write};
    let dir = std::env::temp_dir();
    let p = dir.join(format!("psboot-efiboot-block-{}", std::process::id()));
    let name = p.to_str().unwrap();
    let mut f = std::fs::File::create(&p).unwrap();
    f.write_all(&[1; 12288]).unwrap();
    f.sync_all().unwrap();
    let (at, len) = block(name).unwrap();
    assert!(at > 0 && len == 12288);
    assert_eq!(extents(name), Ok(vec![(at, len)]));
    // A hole where it starts, then an empty file.
    f.set_len(0).unwrap();
    f.seek(SeekFrom::Start(8192)).unwrap();
    f.write_all(&[1; 4096]).unwrap();
    f.sync_all().unwrap();
    assert_eq!(block(name), Err(format!("{name}: a block not on the image")));
    f.set_len(0).unwrap();
    assert_eq!(block(name), Err(format!("{name}: a block not on the image")));
    std::fs::remove_file(&p).unwrap();
}
