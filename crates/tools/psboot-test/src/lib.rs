//! What the tests of several crates and repositories share.
use psboot_formats::pe;

/// An EFI program of a stub whose LoaderInfo is `info`, and `parts`.
pub fn stub_efi(info: &str, parts: &[(&str, &[u8])]) -> Vec<u8> {
    let info = format!("#### LoaderInfo: {info} ####");
    let mut stub = vec![0u8; 0x400];
    for (at, b) in [
        (0, &b"MZ"[..]),
        (0x3c, &[0x40]),
        (0x40, b"PE\0\0"),
        (0x54, &[0xf0]),
        (0x58, &[0x0b, 2]),
        (0x58 + 32, &[0, 0x10]),
        (0x58 + 36, &[0, 2]),
        (0x58 + 60, &[0, 4]),
        (0x3c0, info.as_bytes()),
    ] {
        stub[at..at + b.len()].copy_from_slice(b);
    }
    pe::build(&stub, parts).unwrap()
}
