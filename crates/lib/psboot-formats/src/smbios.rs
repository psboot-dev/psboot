//! The structures of an SMBIOS table.
use alloc::vec::Vec;

/// The structures systemd-boot measures into PCR 1: types 1 (its wake-up type zeroed, which changes with how the
/// machine started), 2 and 11, each whole, with its strings.
pub fn measured(t: &[u8]) -> Vec<Vec<u8>> {
    let kept = structures(t).filter(|(f, _)| matches!(f[0], 1 | 2 | 11));
    kept.map(|(f, s)| {
        let mut b = [f, s, &[0, 0]].concat();
        if f[0] == 1 && f.len() > 0x18 {
            b[0x18] = 0;
        }
        b
    })
    .collect()
}

/// Whether the BIOS information says that this is a virtual machine: its second characteristics extension byte, bit 4.
pub fn virtual_machine(t: &[u8]) -> bool {
    structures(t).any(|(f, _)| f[0] == 0 && f.get(0x13).is_some_and(|b| b & 1 << 4 != 0))
}

/// The OEM strings (type 11) that begin with `prefix`, after it.
pub fn oem_strings<'a>(t: &'a [u8], prefix: &str) -> impl Iterator<Item = &'a [u8]> {
    let strings = structures(t).filter(|(f, _)| f[0] == 11).flat_map(|(_, s)| s.split(|&b| b == 0));
    strings.filter_map(move |s| s.strip_prefix(prefix.as_bytes()))
}

/// The structures of an SMBIOS table: each one's formatted part and its strings.
pub fn structures(mut t: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    core::iter::from_fn(move || {
        let (kind, len) = (*t.first()?, *t.get(1)? as usize);
        if kind == 127 || len < 4 || len > t.len() {
            return None;
        }
        // The strings: NUL-terminated, after the formatted part, to a double NUL.
        let rest = &t[len..];
        let end = rest.windows(2).position(|w| w == [0, 0])?;
        let s = (&t[..len], &rest[..end]);
        t = &rest[end + 2..];
        Some(s)
    })
}
