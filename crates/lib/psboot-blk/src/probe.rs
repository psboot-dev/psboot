//! Which file system a device holds, read from it.
use psboot_formats::fs::le;
pub use psboot_formats::fs::{Fs, PROBE, fs_in};
use std::fs::File;
use std::io::Read;
use std::os::unix::fs::FileExt;
use std::path::Path;

/// The most read past them for a label.
const LABEL_READ: u64 = 64 << 10;

fn utf16(b: &[u8]) -> String {
    let u: Vec<u16> = b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    String::from_utf16_lossy(&u)
}

pub fn probe(dev: &Path) -> Option<Fs> {
    probe_at(&File::open(dev).ok()?, 0)
}

/// [`probe`] for the file system at byte `at` of `f`: a partition of a whole disk.
pub(crate) fn probe_at(f: &File, at: u64) -> Option<Fs> {
    let mut b = vec![0; PROBE];
    f.read_exact_at(&mut b, at).ok()?;
    let mut fs = fs_in(&b)?;
    let label = match fs.kind {
        "exfat" => exfat_label(f, &b, at),
        "ntfs" => ntfs_label(f, &b, at),
        "vfat" => vfat_label(f, &b, at),
        _ => None,
    };
    if let Some(l) = label {
        fs.label = l;
    }
    Some(fs)
}

/// Where a swap area's signature ends: its first page, of 4 to 64 KiB as the kernel that wrote it had.
const SWAP_PAGES: [usize; 5] = [4 << 10, 8 << 10, 16 << 10, 32 << 10, 64 << 10];
/// What the kernel or uswsusp puts there in place of SWAPSPACE2 as it hibernates, as blkid knows them.
const HIBERNATED: [&[u8; 9]; 3] = [b"S1SUSPEND", b"S2SUSPEND", b"ULSUSPEND"];

/// Whether `b`, the start of a device, is a swap area a system hibernated to.
fn hibernated_in(b: &[u8]) -> bool {
    SWAP_PAGES.iter().filter_map(|&page| b.get(page - 10..page - 1)).any(|sig| HIBERNATED.iter().any(|h| sig == *h))
}

/// [`hibernated_in`] for the device `dev`.
pub fn hibernated(dev: &Path) -> bool {
    let mut b = Vec::with_capacity(SWAP_PAGES[4]);
    File::open(dev).and_then(|f| f.take(SWAP_PAGES[4] as u64).read_to_end(&mut b)).is_ok() && hibernated_in(&b)
}

/// The volume label among the directory entries `dir`, and whether the directory ends in them.
fn fat_label_in(dir: &[u8]) -> (Option<String>, bool) {
    for e in dir.as_chunks::<32>().0 {
        match (e[0], e[11]) {
            (0, _) => return (None, true),
            (0xe5, _) => {}
            // A volume label, and no part of a long name, which has that bit too.
            (first, attr) if attr & 0x3f != 0x0f && attr & 0x18 == 0x08 => {
                let mut name = e[..11].to_vec();
                name[0] = if first == 0x05 { 0xe5 } else { first };
                return (Some(String::from_utf8_lossy(&name).trim_end().to_string()), true);
            }
            _ => {}
        }
    }
    (None, false)
}

/// The volume label entry in the root directory, which Windows sets and blkid reads; None when there is none.
fn vfat_label(f: &File, b: &[u8], base: u64) -> Option<String> {
    let sector = le(b, 0x0b, 2).filter(|s| s.is_power_of_two() && (512..=4096).contains(s))?;
    let cluster = le(b, 0x0d, 1)?.checked_mul(sector).filter(|&c| c > 0)?;
    let (fat, fats) = (le(b, 0x0e, 2)? * sector, le(b, 0x10, 1)?);
    let read = |dir: &mut [u8], at: u64| f.read_exact_at(dir, base.checked_add(at)?).ok();
    let found = |l: Option<String>| l.filter(|l| !l.is_empty());
    let fat_sectors = le(b, 0x16, 2)?;
    if fat_sectors != 0 {
        // FAT12 and FAT16: the root directory follows the FATs.
        let mut dir = vec![0; (le(b, 0x11, 2)? * 32).min(LABEL_READ) as usize];
        read(&mut dir, fat + fats * fat_sectors * sector)?;
        return found(fat_label_in(&dir).0);
    }
    let data = fat.checked_add(fats.checked_mul(le(b, 0x24, 4)?)?.checked_mul(sector)?)?;
    let (mut n, mut dir) = (le(b, 0x2c, 4)?, vec![0; cluster.min(LABEL_READ) as usize]);
    // As blkid: the root directory's first 100 clusters.
    for _ in 0..100 {
        if !(2..0x0fff_fff8).contains(&n) {
            break;
        }
        read(&mut dir, data.checked_add((n - 2).checked_mul(cluster)?)?)?;
        match fat_label_in(&dir) {
            (None, false) => {}
            (label, _) => return found(label),
        }
        let mut next = [0u8; 4];
        read(&mut next, fat + n * 4)?;
        n = u64::from(u32::from_le_bytes(next) & 0x0fff_ffff);
    }
    None
}

/// The volume label entry in the root directory's first cluster.
fn exfat_label(f: &File, b: &[u8], base: u64) -> Option<String> {
    let (sector, cluster) = (u32::from(*b.get(0x6c)?), u32::from(*b.get(0x6d)?));
    // As the spec has them: 512-byte to 4 KiB sectors, clusters of up to 32 MiB.
    if !(9..=12).contains(&sector) || sector + cluster > 25 {
        return None;
    }
    let (heap, root) = (le(b, 0x58, 4)?, le(b, 0x60, 4)?.checked_sub(2)?);
    let at = (heap.checked_add(root << cluster)? << sector).checked_add(base)?;
    let mut dir = vec![0; (1u64 << (sector + cluster)).min(LABEL_READ) as usize];
    f.read_exact_at(&mut dir, at).ok()?;
    let e = dir.chunks_exact(32).take_while(|e| e[0] != 0).find(|e| e[0] == 0x83)?;
    let n = (e[1] as usize).min(11);
    Some(utf16(&e[2..2 + 2 * n]))
}

/// The volume name attribute of $Volume, the MFT's fourth record.
fn ntfs_label(f: &File, b: &[u8], base: u64) -> Option<String> {
    // Sectors per cluster, or from 0xf4 up a negative n for 2^-n of them.
    let sectors = match le(b, 0xd, 1)? {
        n @ ..=0x80 => n,
        n @ 0xf4.. => 1 << (256 - n),
        _ => return None,
    };
    let cluster = le(b, 0xb, 2)?.checked_mul(sectors)?;
    // Clusters per record, or a negative n for 2^-n bytes.
    let size = match *b.get(0x40)? as i8 {
        n @ -31..=-1 => 1u64 << -n,
        n @ 1.. => n as u64 * cluster,
        _ => return None,
    };
    let mut r = vec![0; size.min(LABEL_READ) as usize];
    let at = le(b, 0x30, 8)?.checked_mul(cluster)?.checked_add(size.checked_mul(3)?)?.checked_add(base)?;
    f.read_exact_at(&mut r, at).ok()?;
    if r.get(..4)? != b"FILE" {
        return None;
    }
    let mut at = le(&r, 0x14, 2)? as usize;
    while at + 0x18 <= r.len() {
        let (kind, len) = (le(&r, at, 4)?, le(&r, at + 4, 4)? as usize);
        if kind == 0xffff_ffff || len == 0 {
            return None;
        }
        if kind == 0x60 {
            let (n, from) = (le(&r, at + 0x10, 4)? as usize, at + le(&r, at + 0x14, 2)? as usize);
            return Some(utf16(r.get(from..from.checked_add(n)?)?));
        }
        at = at.checked_add(len)?;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn file_systems() {
        let dir = std::env::temp_dir().join(format!("psboot-probe-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (kind, mkfs, size, label, uuid) in [
            (
                "ext4",
                &["mke2fs", "-q", "-F", "-t", "ext4", "-L", "r1", "-U", "11111111-2222-3333-4444-555555555555"][..],
                "8M",
                "r1",
                "11111111-2222-3333-4444-555555555555",
            ),
            ("vfat", &["mkfs.vfat", "-n", "BOOT", "-i", "1234ABCD", "-C"][..], "8192", "BOOT", "1234-ABCD"),
            // Its serial is random.
            ("exfat", &["mkfs.exfat", "-L", "Sticks"][..], "", "Sticks", ""),
            ("ntfs", &["mkntfs", "-q", "-F", "-f", "-L", "Windows"][..], "", "Windows", ""),
            (
                "iso9660",
                &["xorriso", "-volid", "LIVE", "-volume_date", "m", "2024042312345600", "-outdev"][..],
                "",
                "LIVE",
                "2024-04-23-12-34-56-00",
            ),
        ] {
            let f = dir.join(kind);
            if kind == "exfat" || kind == "ntfs" {
                std::fs::File::create(&f).unwrap().set_len(8 << 20).unwrap();
            }
            let size = if size.is_empty() { None } else { Some(size) };
            let mut c = Command::new(mkfs[0]);
            c.args(&mkfs[1..]).arg(&f).args(size).stderr(std::process::Stdio::null());
            if kind == "iso9660" {
                // xorriso takes SOURCE_DATE_EPOCH (a package build's) over -volume_date uuid.
                c.env_remove("SOURCE_DATE_EPOCH");
                c.args(["-map", env!("CARGO_MANIFEST_DIR"), "/"]);
            }
            assert!(c.stdout(std::process::Stdio::null()).status().unwrap().success(), "{kind}");
            let fs = probe(&f).unwrap();
            let got = if uuid.is_empty() { "" } else { fs.uuid.as_str() };
            assert_eq!((fs.kind, fs.label.as_str(), got), (kind, label, uuid));
            // The same as a partition 1 MiB into a disk.
            let disk = dir.join(format!("{kind}.disk"));
            std::fs::write(&disk, [vec![0; 1 << 20], std::fs::read(&f).unwrap()].concat()).unwrap();
            let part = probe_at(&File::open(&disk).unwrap(), 1 << 20).unwrap();
            assert_eq!((part.kind, part.label, part.uuid), (fs.kind, fs.label.clone(), fs.uuid.clone()));
            assert_eq!(
                fs.uuid.len(),
                [("exfat", 9), ("ntfs", 16)].iter().find(|k| k.0 == kind).map_or(uuid.len(), |k| k.1)
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Clusters of 128 KiB, as mkntfs and Windows write their size from 64 KiB up.
    #[test]
    fn ntfs_large_clusters() {
        let path = std::env::temp_dir().join(format!("psboot-probe-ntfs-{}", std::process::id()));
        let f = File::options().read(true).write(true).create(true).truncate(true).open(&path).unwrap();
        let mut b = vec![0; PROBE];
        b[0xb..0xd].copy_from_slice(&512u16.to_le_bytes());
        b[0xd] = 0xf8;
        b[0x30] = 1;
        b[0x40] = 0xf6;
        let mut r = vec![0; 1024];
        r[..4].copy_from_slice(b"FILE");
        r[0x14] = 0x38;
        r[0x38] = 0x60;
        r[0x3c] = 0x20;
        r[0x48] = 4;
        r[0x4c] = 0x18;
        r[0x50..0x54].copy_from_slice(b"W\0n\0");
        f.write_all_at(&r, (128 << 10) + 3 * 1024).unwrap();
        assert_eq!(ntfs_label(&f, &b, 0).as_deref(), Some("Wn"));
        let _ = std::fs::remove_file(&path);
    }

    /// A FAT's label is its root directory's, as Windows sets it and blkid reads it; without one there, the
    /// boot sector's.
    #[test]
    fn vfat_root_label() {
        let dir = std::env::temp_dir().join(format!("psboot-probe-fat-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (bits, kib) in [("12", "4096"), ("16", "16384"), ("32", "66000")] {
            let f = dir.join(bits);
            let mut c = Command::new("mkfs.vfat");
            c.args(["-n", "BOOT", "-F", bits, "-C"]).arg(&f).arg(kib).stdout(std::process::Stdio::null());
            assert!(c.status().unwrap().success(), "FAT{bits}");
            assert_eq!(probe(&f).unwrap().label, "BOOT");
            let mut b = std::fs::read(&f).unwrap();
            let at = b.windows(12).position(|w| w == b"BOOT       \x08").unwrap();
            b[at..at + 11].copy_from_slice(b"WINDOWS 10 ");
            std::fs::write(&f, &b).unwrap();
            assert_eq!(probe(&f).unwrap().label, "WINDOWS 10", "FAT{bits}");
            b[at] = 0xe5;
            std::fs::write(&f, &b).unwrap();
            assert_eq!(probe(&f).unwrap().label, "BOOT", "FAT{bits}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Superblocks of every kind with garbage around their magic, whole or cut short: no panic.
    #[test]
    fn garbage() {
        let path = std::env::temp_dir().join(format!("psboot-probe-garbage-{}", std::process::id()));
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut noise = |n: usize| {
            (0..n)
                .map(|_| {
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    seed as u8
                })
                .collect::<Vec<u8>>()
        };
        let magics: [&[(usize, &[u8])]; 8] = [
            &[(1024 + 0x38, b"\x53\xef")],
            &[(0x10040, b"_BHRfS_M")],
            &[(0, b"XFSB")],
            &[(3, b"EXFAT   ")],
            &[(3, b"NTFS    ")],
            &[(0x8000, b"\x01CD001")],
            &[(0x52, b"FAT32"), (0x1fe, b"\x55\xaa")],
            &[(0x36, b"FAT"), (0x1fe, b"\x55\xaa")],
        ];
        for magic in magics {
            for round in 0..8 {
                let mut b = noise(PROBE + 4096);
                for (at, m) in magic {
                    b[*at..at + m.len()].copy_from_slice(m);
                }
                if round % 2 == 1 {
                    // Zeros where sizes and offsets are.
                    b[0x0b..0x70].fill(0);
                }
                for cut in [0, 1, 512, 0x6d, 0x8000, PROBE - 1, PROBE, b.len()] {
                    let _ = fs_in(&b[..cut]);
                    std::fs::write(&path, &b[..cut]).unwrap();
                    let _ = probe(&path);
                }
                let f = File::open(&path).unwrap();
                for x in 0..=255u8 {
                    for y in [0, 1, 4, 12, 16, 25, 63, 64, 128, 255] {
                        let (mut e, mut n) = (b.clone(), b.clone());
                        (e[0x6c], e[0x6d]) = (x, y);
                        (n[0x40], n[0x0d]) = (x, y);
                        let _ = (exfat_label(&f, &e, 0), ntfs_label(&f, &n, 1 << 20), vfat_label(&f, &n, 1 << 20));
                    }
                }
            }
        }
        let _ = std::fs::remove_file(&path);
    }

    /// A swap area's last ten bytes of its first page: SWAPSPACE2 as mkswap writes it, S1SUSPEND as Linux
    /// hibernates to it, at each page size; cut short; elsewhere.
    #[test]
    fn hibernated_swap() {
        let swap = |page: usize, sig: &[u8]| {
            let mut b = vec![0; 64 << 10];
            b[page - 10..page - 10 + sig.len()].copy_from_slice(sig);
            b
        };
        for page in SWAP_PAGES {
            assert!(!hibernated_in(&swap(page, b"SWAPSPACE2")));
            assert!(hibernated_in(&swap(page, b"S1SUSPEND\0")));
            assert!(hibernated_in(&swap(page, b"ULSUSPEND")));
            assert!(!hibernated_in(&swap(page, b"S1SUSPEND\0")[..page - 2]));
        }
        assert!(!hibernated_in(&swap(4096 + 512, b"S1SUSPEND\0")));
        assert!(!hibernated_in(&[]));
    }
}
