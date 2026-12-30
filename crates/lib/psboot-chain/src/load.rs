//! The firmware's boot options (EFI_LOAD_OPTION) that start a file on a partition: psboot's plugins and psboot
//! make and read them.
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

const ACTIVE: u32 = 1;
const HIDDEN: u32 = 8;
/// LOAD_OPTION_CATEGORY: 0 is a boot option's, others are the firmware's applications.
const CATEGORY: u32 = 0x1f00;

/// The description of the one boot option psboot makes, for a file that none starts: psboot's Linux deletes it.
pub const MINE: &str = "EFI program (psboot)";

/// A partition as a hard drive media device path names it.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub n: u32,
    /// In logical blocks.
    pub start: u64,
    pub size: u64,
    /// GPT: the partition's GUID; MBR: the disk's signature in the first four bytes.
    pub sig: [u8; 16],
    pub gpt: bool,
}

impl Part {
    /// From its PARTUUID as Linux gives it: a GUID, or `<disk signature>-<number>` in hex for MBR.
    pub fn new(partuuid: &str, n: u32, start: u64, size: u64) -> Option<Part> {
        let hex: Vec<u8> = partuuid.bytes().filter(|&c| c != b'-').collect();
        let byte = |i: usize| u8::from_str_radix(core::str::from_utf8(hex.get(2 * i..2 * i + 2)?).ok()?, 16).ok();
        let mut sig = [0; 16];
        let gpt = match hex.len() {
            32 => {
                // Its first three fields little-endian.
                for (to, from) in [3, 2, 1, 0, 5, 4, 7, 6, 8, 9, 10, 11, 12, 13, 14, 15].into_iter().enumerate() {
                    sig[to] = byte(from)?;
                }
                true
            }
            10 => {
                for (to, from) in [3, 2, 1, 0].into_iter().enumerate() {
                    sig[to] = byte(from)?;
                }
                false
            }
            _ => return None,
        };
        Some(Part { n, start, size, sig, gpt })
    }

    pub fn id(&self) -> crate::Part {
        crate::Part { n: self.n, sig: self.sig, gpt: self.gpt }
    }

    pub fn node(&self) -> Vec<u8> {
        let mut b = vec![4, 1, 42, 0];
        b.extend(self.n.to_le_bytes());
        b.extend(self.start.to_le_bytes());
        b.extend(self.size.to_le_bytes());
        b.extend(self.sig);
        b.extend(if self.gpt { [2, 2] } else { [1, 1] });
        b
    }
}

impl crate::Part {
    /// As a hard drive node, its bytes after the header, names one.
    pub fn of(d: &[u8]) -> Option<crate::Part> {
        let d = d.get(..38)?;
        let (n, mut sig) = (u32::from_le_bytes(d[..4].try_into().ok()?), [0; 16]);
        match d[37] {
            2 => sig.copy_from_slice(&d[20..36]),
            1 => sig[..4].copy_from_slice(&d[20..24]),
            _ => return None,
        }
        Some(crate::Part { n, sig, gpt: d[37] == 2 })
    }

    /// Whether `other` is the same: a GPT's by its GUID alone.
    pub fn is(&self, other: &crate::Part) -> bool {
        match self.gpt {
            true => other.gpt && self.sig == other.sig,
            false => !other.gpt && self.sig[..4] == other.sig[..4] && self.n == other.n,
        }
    }
}

pub fn utf16(s: &str) -> Vec<u8> {
    s.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
}

/// UTF-16 up to its NUL, and the bytes after it; None without a NUL.
pub fn text_ended(b: &[u8]) -> Option<(String, &[u8])> {
    let i = b.chunks_exact(2).position(|c| c == [0, 0])?;
    Some((words(&b[..2 * i]), &b[2 * i + 2..]))
}

/// UTF-16 up to its NUL, else all of it; the rest after it.
pub fn text(b: &[u8]) -> (String, &[u8]) {
    text_ended(b).unwrap_or_else(|| (words(b), &b[b.len()..]))
}

fn words(b: &[u8]) -> String {
    let w: Vec<u16> = b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    String::from_utf16_lossy(&w)
}

/// A device path to `file` on `part`.
pub fn path(part: &Part, file: &str) -> Vec<u8> {
    path_from(part.node(), file)
}

/// The device path `path`, without its end, to `file` there.
pub fn path_from(mut path: Vec<u8>, file: &str) -> Vec<u8> {
    let f = utf16(file);
    path.extend([4, 4]);
    path.extend(((f.len() + 4) as u16).to_le_bytes());
    path.extend(f);
    path.extend([0x7f, 0xff, 4, 0]);
    path
}

/// An active load option named `desc` that starts the device path `path`, with `data` for the image.
pub fn with_path(desc: &str, path: &[u8], data: &[u8]) -> Vec<u8> {
    let mut b = ACTIVE.to_le_bytes().to_vec();
    b.extend((path.len() as u16).to_le_bytes());
    b.extend(utf16(desc));
    b.extend(path);
    b.extend(data);
    b
}

/// A load option that starts `file` on `part`, with `data` for the image (its load options).
pub fn option(desc: &str, part: &Part, file: &str, data: &[u8]) -> Vec<u8> {
    with_path(desc, &path(part, file), data)
}

/// A device path's nodes, end nodes too: type, subtype and data. None for a node longer than what is left, which
/// is the last.
pub fn nodes(mut path: &[u8]) -> impl Iterator<Item = Option<(u8, u8, &[u8])>> {
    core::iter::from_fn(move || {
        let [kind, sub, l0, l1, ..] = *path else { return None };
        let n = (u16::from_le_bytes([l0, l1]) as usize).max(4);
        let Some(data) = path.get(4..n) else {
            path = &[];
            return Some(None);
        };
        path = &path[n..];
        Some(Some((kind, sub, data)))
    })
}

/// A load option as it is read.
#[derive(Clone, Debug, PartialEq)]
pub struct Starts {
    pub desc: String,
    attributes: u32,
    /// The partition the first of its device paths, which the firmware starts, names, and the file there, with `\\`.
    pub on: Option<crate::Part>,
    pub file: String,
}

impl Starts {
    /// Whether the firmware's own boot menu has it.
    pub fn listed(&self) -> bool {
        self.attributes & (ACTIVE | HIDDEN | CATEGORY) == ACTIVE
    }

    /// Whether it starts `file` on `part`: an active one, which BootNext takes.
    pub fn starts(&self, part: &crate::Part, file: &str) -> bool {
        let same = |a: &str, b: &str| a.trim_start_matches('\\').eq_ignore_ascii_case(b.trim_start_matches('\\'));
        self.attributes & ACTIVE != 0 && self.on.is_some_and(|on| part.is(&on)) && same(&self.file, file)
    }
}

/// What the load option `b` has for the image.
pub fn data(b: &[u8]) -> Option<&[u8]> {
    let len = u16::from_le_bytes([*b.get(4)?, *b.get(5)?]) as usize;
    text(b.get(6..)?).1.get(len..)
}

pub fn read(b: &[u8]) -> Option<Starts> {
    let attributes = u32::from_le_bytes(b.get(..4)?.try_into().ok()?);
    let len = u16::from_le_bytes([*b.get(4)?, *b.get(5)?]) as usize;
    let (desc, rest) = text(b.get(6..)?);
    let (mut on, mut file) = (None, String::new());
    for node in nodes(rest.get(..len)?) {
        match node {
            None | Some((0x7f, _, _)) => break,
            Some((4, 1, data)) => on = crate::Part::of(data).or(on),
            Some((4, 4, data)) => file.push_str(&text(data).0),
            _ => {}
        }
    }
    Some(Starts { desc, attributes, on, file: file.replace('/', "\\") })
}

/// A load option's description, and whether it [`starts`](Starts::starts) `file` on `part`.
pub fn parse(b: &[u8], part: &Part, file: &str) -> Option<(String, bool)> {
    let o = read(b)?;
    let starts = o.starts(&part.id(), file);
    Some((o.desc, starts))
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str = "\\EFI\\Microsoft\\Boot\\bootmgfw.efi";

    fn gpt() -> Part {
        Part::new("0b7e2c7a-5d2f-4b9e-8c1a-6f3e2d1c0b9a", 1, 2048, 204800).unwrap()
    }

    #[test]
    fn options() {
        let (p, m) = (gpt(), Part::new("1234abcd-02", 2, 63, 1000).unwrap());
        let b = option("Windows", &p, FILE, &[]);
        assert_eq!(parse(&b, &p, FILE), Some(("Windows".into(), true)));
        assert_eq!(parse(&b, &p, "\\EFI\\BOOT\\BOOTX64.EFI").map(|p| p.1), Some(false));
        assert_eq!(parse(&b, &m, FILE).map(|p| p.1), Some(false));
        let other = Part { n: 2, ..m.clone() };
        assert_eq!(parse(&option("x", &m, FILE, &[]), &other, FILE).map(|p| p.1), Some(true));
        assert_eq!(parse(&option("x", &m, FILE, &[]), &Part { n: 3, ..m }, FILE).map(|p| p.1), Some(false));
        assert_eq!(parse(&b[..20], &p, FILE).map(|p| p.1), None);
        // Inactive: BootNext would not start it.
        let mut off = b.clone();
        off[0] = 0;
        assert_eq!(parse(&off, &p, FILE), Some(("Windows".into(), false)));
        // Two device paths: the firmware starts the first.
        let (first, second) = (option("x", &p, "\\a.efi", &[]), option("x", &p, FILE, &[]));
        let mut two = ACTIVE.to_le_bytes().to_vec();
        two.extend(((first.len() + second.len() - 20) as u16).to_le_bytes());
        two.extend([&utf16("x")[..], &first[10..], &second[10..]].concat());
        assert_eq!(parse(&two, &p, "\\a.efi").map(|p| p.1), Some(true));
        assert_eq!(parse(&two, &p, FILE).map(|p| p.1), Some(false));
    }

    /// As Windows makes its own: a whole device path, its file in other case, and data after it.
    #[test]
    fn windows_own() {
        let p = gpt();
        let path = |hd: Vec<u8>| {
            let mut d = vec![2, 1, 12, 0, 0xd0, 0x41, 0x03, 0x0a, 0, 0, 0, 0]; // PciRoot(0)
            d.extend([3, 0x17, 16, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]); // NVMe
            d.extend(hd);
            let f = utf16("\\EFI\\MICROSOFT\\BOOT\\BOOTMGFW.EFI");
            d.extend([4, 4]);
            d.extend(((f.len() + 4) as u16).to_le_bytes());
            d.extend(f);
            d.extend([0x7f, 0xff, 4, 0]);
            d
        };
        let d = path(p.node());
        let mut b = ACTIVE.to_le_bytes().to_vec();
        b.extend((d.len() as u16).to_le_bytes());
        b.extend(utf16("Windows Boot Manager"));
        b.extend(d);
        b.extend(b"WINDOWS\0\x01\0\0\0");
        assert_eq!(parse(&b, &p, FILE), Some(("Windows Boot Manager".into(), true)));
    }
}
