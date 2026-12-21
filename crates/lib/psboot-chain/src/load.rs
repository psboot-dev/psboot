//! The firmware's boot options (EFI_LOAD_OPTION) that start a file on a partition: psboot's plugins and psboot
//! make and read them.
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

const ACTIVE: u32 = 1;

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

    /// Whether a hard drive node (its bytes after the header) names it.
    fn is(&self, d: &[u8]) -> bool {
        let Some(d) = d.get(..38) else { return false };
        match d[37] {
            2 => self.gpt && d[20..36] == self.sig,
            1 => !self.gpt && d[20..24] == self.sig[..4] && d[..4] == self.n.to_le_bytes(),
            _ => false,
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
    let mut path = part.node();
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

/// A load option's description, and whether it starts `file` on `part`: an active one, which BootNext takes, by
/// the first of its device paths, which the firmware starts.
pub fn parse(b: &[u8], part: &Part, file: &str) -> Option<(String, bool)> {
    let active = b.first()? & ACTIVE as u8 != 0;
    let len = u16::from_le_bytes([*b.get(4)?, *b.get(5)?]) as usize;
    let (desc, rest) = text(b.get(6..)?);
    let (mut on, mut named) = (false, String::new());
    for node in nodes(rest.get(..len)?) {
        match node {
            None | Some((0x7f, _, _)) => break,
            Some((4, 1, data)) => on |= part.is(data),
            Some((4, 4, data)) => named.push_str(&text(data).0),
            _ => {}
        }
    }
    let same = |a: &str, b: &str| a.trim_start_matches('\\').eq_ignore_ascii_case(b.trim_start_matches('\\'));
    Some((desc, active && on && same(&named.replace('/', "\\"), file)))
}
