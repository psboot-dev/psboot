//! A GPT's bytes: its header, its entries, the partition types psboot knows. Reading a disk's and writing one are
//! psboot-blk's.
use crate::bls::vercmp;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// Discoverable Partitions Specification.
pub const XBOOTLDR: &str = "bc13c2ff-59e6-4262-a352-b275fd6f7172";
pub const ESP: &str = "c12a7328-f81f-11d2-ba4b-00a0c93ec93b";
pub const ROOT_X86_64: &str = "4f68bce3-e8cd-4db1-96e7-fbcaf984b709";
pub const ROOT_AARCH64: &str = "b921b045-1df0-41c3-af44-4c6f280d3fae";
/// This machine's root.
pub const ROOT: &str = if cfg!(target_arch = "aarch64") { ROOT_AARCH64 } else { ROOT_X86_64 };
/// The BIOS boot partition's type, where a BIOS PC's boot code finds the rest of itself.
pub const BIOS_BOOT: &str = "21686148-6449-6e6f-744e-656564454649";
pub const LINUX_DATA: &str = "0fc63daf-8483-4772-8e79-3d69d8477de4";
pub const HOME: &str = "933ac7e1-2eb4-4f13-b844-0e14e2aef915";
pub const SRV: &str = "3b8f8425-20e0-4f3b-907f-1a25a76f98e8";
pub const VAR: &str = "4d21b016-b534-45c2-a9fb-5c16e091fd2d";
pub const VAR_TMP: &str = "7ec6f557-3bc5-4aca-b293-16ef5df639d1";
pub const SWAP: &str = "0657fd6d-a4ab-43c4-84e5-0933c84b4f4f";
pub const MICROSOFT_RESERVED: &str = "e3c9e316-0b5c-4db8-817d-f92df00215ae";
pub const WINDOWS_RECOVERY: &str = "de94bba4-06d1-4d40-a16a-bfd50179d6ac";
/// Where Boot Loader Specification entries may be, in the order a disk's partitions are looked at: /boot on its own
/// first, then a root.
pub const TYPES: [&str; 4] = [XBOOTLDR, ESP, ROOT, LINUX_DATA];
/// The specification's no-auto attribute: systemd-gpt-auto-generator leaves the partition alone.
pub const NO_AUTO: u64 = 1 << 63;

pub const SIGNATURE: &[u8] = b"EFI PART";

pub fn le(b: &[u8], at: usize, n: usize) -> u64 {
    b[at..at + n].iter().rev().fold(0, |v, &x| v << 8 | x as u64)
}

pub fn put(b: &mut [u8], at: usize, v: u64, n: usize) {
    b[at..at + n].copy_from_slice(&v.to_le_bytes()[..n]);
}

pub fn crc32(b: &[u8]) -> u32 {
    !b.iter()
        .fold(!0u32, |c, &x| (0..8).fold(c ^ x as u32, |c, _| if c & 1 != 0 { c >> 1 ^ 0xedb8_8320 } else { c >> 1 }))
}

/// The bytes of a GUID as they are on disk.
pub fn guid_bytes(g: &str) -> [u8; 16] {
    let hex = g.replace('-', "");
    let h: Vec<u8> =
        (0..16).map(|i| hex.get(i * 2..i * 2 + 2).and_then(|x| u8::from_str_radix(x, 16).ok()).unwrap_or(0)).collect();
    let mut b = [0; 16];
    for (i, &j) in [3, 2, 1, 0, 5, 4, 7, 6].iter().enumerate() {
        b[i] = h[j];
    }
    b[8..].copy_from_slice(&h[8..]);
    b
}

/// A GUID as it is written: its first three fields little-endian.
pub fn guid(b: &[u8]) -> String {
    let h = |r: &[u8]| r.iter().map(|x| format!("{x:02x}")).collect::<String>();
    let le = |r: &[u8]| h(&r.iter().rev().copied().collect::<Vec<_>>());
    format!("{}-{}-{}-{}-{}", le(&b[0..4]), le(&b[4..6]), le(&b[6..8]), h(&b[8..10]), h(&b[10..16]))
}

/// A partition: a used slot of the table.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    /// Its slot, from 1: the partition's number.
    pub n: u32,
    pub kind: String,
    pub uuid: String,
    pub name: String,
    pub first_lba: u64,
    pub last_lba: u64,
    /// Its attribute bits (0: required, 1: no block I/O protocol, 2: legacy BIOS bootable, 48-63: the type's).
    pub attrs: u64,
}

/// The most bytes of entries read: 8192 of the usual 128 bytes.
pub const ENTRIES_MAX: usize = 1 << 20;

/// What a header says of its entries.
pub struct Header {
    /// The LBA it says it is at, and the other header's.
    pub lba: u64,
    pub alt: u64,
    /// The first and last LBA partitions may use.
    pub usable: (u64, u64),
    pub disk_guid: String,
    /// Its entries' LBA, how many, the size of one.
    pub at: u64,
    pub n: usize,
    pub size: usize,
    /// The entries' CRC32, when the header's own is right.
    pub crc: Option<u32>,
}

pub fn header(h: &[u8]) -> Option<Header> {
    if h.len() < 92 || &h[..8] != SIGNATURE {
        return None;
    }
    let len = le(h, 12, 4) as usize;
    let crc = h.get(..len).filter(|_| len >= 92).is_some_and(|own| {
        let mut own = own.to_vec();
        own[16..20].fill(0);
        crc32(&own) as u64 == le(h, 16, 4)
    });
    let (n, size) = (le(h, 80, 4) as usize, le(h, 84, 4) as usize);
    (128..=4096).contains(&size).then(|| Header {
        lba: le(h, 24, 8),
        alt: le(h, 32, 8),
        usable: (le(h, 40, 8), le(h, 48, 8)),
        disk_guid: guid(&h[56..72]),
        at: le(h, 72, 8),
        n: n.min(ENTRIES_MAX / size),
        size,
        crc: crc.then(|| le(h, 88, 4) as u32).filter(|_| n * size <= ENTRIES_MAX),
    })
}

pub fn used(entries: &[u8], size: usize) -> Vec<Entry> {
    entries
        .chunks_exact(size)
        .enumerate()
        .filter(|(_, e)| e[..16].iter().any(|&b| b != 0))
        .map(|(i, e)| {
            let name: Vec<u16> =
                e[56..128].chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|&c| c != 0).collect();
            Entry {
                n: i as u32 + 1,
                kind: guid(&e[..16]),
                uuid: guid(&e[16..32]),
                name: String::from_utf16_lossy(&name),
                first_lba: le(e, 32, 8),
                last_lba: le(e, 40, 8),
                attrs: le(e, 48, 8),
            }
        })
        .collect()
}

/// Of the root partitions of this architecture, as systemd's dissect-image.c picks: none marked no-auto, none that
/// systemd-sysupdate labelled empty, and the one with the newest version in its label, the first of equals.
pub fn newest_root(table: &[Entry]) -> Option<&Entry> {
    let usable = |e: &&Entry| e.kind == ROOT && e.attrs & NO_AUTO == 0 && e.name != "_empty";
    table.iter().filter(usable).reduce(|a, b| if vercmp(&b.name, &a.name).is_gt() { b } else { a })
}

/// A logical sector size psboot reads a table with: a power of two from 512 to 4096.
pub fn sector_ok(sector: u64) -> bool {
    sector.is_power_of_two() && (512..=4096).contains(&sector)
}

/// The used entries of the GPT in `start`, the first bytes of a disk with sectors of `sector` bytes. None: no GPT, or
/// its entries are not within `start`.
pub fn at_start(start: &[u8], sector: u64) -> Option<Vec<Entry>> {
    let sector = usize::try_from(sector).ok().filter(|&s| sector_ok(s as u64))?;
    let h = header(start.get(sector..2 * sector)?).filter(|h| h.lba == 1)?;
    let at = usize::try_from(h.at).ok()?.checked_mul(sector)?;
    let e = start.get(at..at.checked_add(h.n * h.size)?)?;
    (h.crc? == crc32(e)).then(|| used(e, h.size))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_root_systemd_would_mount() {
        let part = |n: u32, kind: &str, name: &str, attrs| Entry {
            n,
            kind: kind.into(),
            uuid: format!("{n}"),
            name: name.into(),
            first_lba: 0,
            last_lba: 0,
            attrs,
        };
        let picked = |t: &[Entry]| newest_root(t).map(|e| e.n);
        let (esp, a, b) = (part(1, ESP, "z", 0), part(2, ROOT, "os_9", 0), part(3, ROOT, "os_10", 0));
        assert_eq!(picked(&[esp.clone(), a.clone(), b.clone()]), Some(3));
        assert_eq!(picked(&[b.clone(), a.clone()]), Some(3));
        assert_eq!(picked(&[a.clone(), part(4, ROOT, "os_9", 0)]), Some(2), "the first of equals");
        assert_eq!(picked(&[a, part(5, ROOT, "os_11", NO_AUTO), part(6, ROOT, "_empty", 0)]), Some(2));
        assert_eq!(picked(&[esp, part(7, ROOT, "os", NO_AUTO)]), None);
    }
}
