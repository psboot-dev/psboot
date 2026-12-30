//! Which file system a device holds, from its superblock.
use alloc::format;
use alloc::string::{String, ToString};

pub struct Fs {
    pub kind: &'static str,
    pub label: String,
    pub uuid: String,
    /// How many devices it is on: more than one only for btrfs.
    pub devices: u64,
}

/// How many bytes [`fs_in`] looks at.
pub const PROBE: usize = 0x11000;
/// `n` little-endian bytes of `b` at `at`, when `b` has them.
pub fn le(b: &[u8], at: usize, n: usize) -> Option<u64> {
    Some(b.get(at..at.checked_add(n)?)?.iter().rev().fold(0, |v, &x| v << 8 | x as u64))
}

fn uuid(b: &[u8]) -> String {
    let h = |r: &[u8]| r.iter().map(|x| format!("{x:02x}")).collect::<String>();
    format!("{}-{}-{}-{}-{}", h(&b[0..4]), h(&b[4..6]), h(&b[6..8]), h(&b[8..10]), h(&b[10..16]))
}

/// An ISO 9660 date of digits alone: one not given is all zeros.
const ISO_DATE: usize = 16;
/// Where the volume's dates are: when it was made and when it was modified.
const ISO_CREATED: usize = 0x832d;
const ISO_MODIFIED: usize = 0x833e;

/// The UUID blkid makes of the volume's dates: the modification's, or the creation's where that is not given.
fn iso_uuid(created: &[u8], modified: &[u8]) -> String {
    let given = |d: &&[u8]| d.iter().any(|&c| c != b'0');
    [modified, created].into_iter().find(given).map(iso_date).unwrap_or_default()
}

/// A date's digits as blkid splits them; none when it is not all letters and digits, as it goes into UUID= on
/// command lines and in unit files.
fn iso_date(d: &[u8]) -> String {
    if !d.iter().all(u8::is_ascii_alphanumeric) {
        return String::new();
    }
    let t = |r: core::ops::Range<usize>| String::from_utf8_lossy(&d[r]).into_owned();
    format!("{}-{}-{}-{}-{}-{}-{}", t(0..4), t(4..6), t(6..8), t(8..10), t(10..12), t(12..14), t(14..16))
}

/// A serial number as FAT and exFAT write it: `XXXX-XXXX`.
fn serial(id: u64) -> String {
    format!("{:04X}-{:04X}", id >> 16 & 0xffff, id & 0xffff)
}

/// ext4, btrfs, xfs, vfat, exfat, ntfs or iso9660 from the first [`PROBE`] bytes; exfat's and ntfs' labels are
/// elsewhere, and vfat's is its boot sector's: psboot-blk's `probe_at` reads the root directory's.
pub fn fs_in(b: &[u8]) -> Option<Fs> {
    let text =
        |r: &[u8]| String::from_utf8_lossy(r.split(|&c| c == 0).next().unwrap_or_default()).trim_end().to_string();
    let b = b.get(..PROBE)?;
    let sb = &b[1024..];
    // The magic, and two fields a FAT with 0xef53 in that place seldom has as well: inodes, and blocks of 1 to
    // 64 KiB.
    if sb[0x38..0x3a] == [0x53, 0xef] && le(sb, 0, 4)? != 0 && le(sb, 0x18, 4)? <= 6 {
        return Some(Fs { kind: "ext4", label: text(&sb[0x78..0x88]), uuid: uuid(&sb[0x68..0x78]), devices: 1 });
    }
    if &b[0x10040..0x10048] == b"_BHRfS_M" {
        return Some(Fs {
            kind: "btrfs",
            label: text(&b[0x1012b..0x1022b]),
            uuid: uuid(&b[0x10020..0x10030]),
            devices: le(b, 0x10088, 8)?,
        });
    }
    if &b[..4] == b"XFSB" {
        return Some(Fs { kind: "xfs", label: text(&b[0x6c..0x78]), uuid: uuid(&b[0x20..0x30]), devices: 1 });
    }
    if &b[3..11] == b"EXFAT   " {
        return Some(Fs { kind: "exfat", label: String::new(), uuid: serial(le(b, 0x64, 4)?), devices: 1 });
    }
    if &b[3..11] == b"NTFS    " {
        return Some(Fs { kind: "ntfs", label: String::new(), uuid: format!("{:016X}", le(b, 0x48, 8)?), devices: 1 });
    }
    if &b[0x8000..0x8006] == b"\x01CD001" {
        return Some(Fs {
            kind: "iso9660",
            label: text(&b[0x8028..0x8048]),
            uuid: iso_uuid(&b[ISO_CREATED..][..ISO_DATE], &b[ISO_MODIFIED..][..ISO_DATE]),
            devices: 1,
        });
    }
    if b[0x1fe..0x200] == [0x55, 0xaa] {
        let at = if &b[0x52..0x57] == b"FAT32" {
            0x43
        } else if &b[0x36..0x39] == b"FAT" {
            0x27
        } else {
            return None;
        };
        let label = text(&b[at + 4..at + 15]);
        let label = if label == "NO NAME" { String::new() } else { label };
        return Some(Fs { kind: "vfat", label, uuid: serial(le(b, at, 4)?), devices: 1 });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    /// A FAT16 boot sector with 0xef53 where ext's magic is, in its first FAT: vfat, unless the fields around it are
    /// an ext superblock's.
    #[test]
    fn ext_magic_in_a_fat() {
        let mut b = vec![0; PROBE];
        b[0x36..0x39].copy_from_slice(b"FAT");
        b[0x1fe..0x200].copy_from_slice(&[0x55, 0xaa]);
        b[1024..1024 + 0x40].fill(0xff);
        b[1024 + 0x38..1024 + 0x3a].copy_from_slice(&[0x53, 0xef]);
        assert_eq!(fs_in(&b).unwrap().kind, "vfat");
        b[1024 + 0x18..1024 + 0x1c].copy_from_slice(&2u32.to_le_bytes());
        b[1024..1028].fill(0);
        assert_eq!(fs_in(&b).unwrap().kind, "vfat");
        b[1024] = 1;
        assert_eq!(fs_in(&b).unwrap().kind, "ext4");
    }

    #[test]
    fn iso_uuid_is_letters_and_digits() {
        assert_eq!(iso_date(b"2024042312345600"), "2024-04-23-12-34-56-00");
        assert_eq!(iso_date(b"2024042312345\n00"), "");
        assert_eq!(iso_date(b"20240423 ExecSt"), "");
        assert_eq!(iso_date(&[0; 16]), "");
    }

    /// As blkid has it for images with these dates.
    #[test]
    fn iso_uuid_of_the_dates_given() {
        let (made, changed, none) = (b"2001010101010101", b"2002020202020202", &[b'0'; ISO_DATE]);
        assert_eq!(iso_uuid(made, changed), "2002-02-02-02-02-02-02");
        assert_eq!(iso_uuid(made, none), "2001-01-01-01-01-01-01");
        assert_eq!(iso_uuid(made, &[0; ISO_DATE]), "");
        assert_eq!(iso_uuid(none, none), "");
        let mut b = vec![0; PROBE];
        b[0x8000..0x8006].copy_from_slice(b"\x01CD001");
        b[ISO_CREATED..][..ISO_DATE].copy_from_slice(made);
        b[ISO_MODIFIED..][..ISO_DATE].copy_from_slice(changed);
        assert_eq!(fs_in(&b).unwrap().uuid, "2002-02-02-02-02-02-02");
    }
}
