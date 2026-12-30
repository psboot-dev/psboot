//! UTF-8 as systemd-stub reads it, which psboot and psboot-stub must do alike: the TPM measures the result.

/// `s` up to its NUL (xstrn8_to_16): what is not a character of the BMP is left out. At most a unit for each byte.
pub fn decode(mut s: &[u8]) -> impl Iterator<Item = u16> + '_ {
    core::iter::from_fn(move || {
        while let Some(&b) = s.first().filter(|&&b| b != 0) {
            let (len, bits) = match b {
                0..0x80 => (1, b as u32),
                _ if b & 0xe0 == 0xc0 => (2, b as u32 & 0x1f),
                _ if b & 0xf0 == 0xe0 => (3, b as u32 & 0x0f),
                _ if b & 0xf8 == 0xf0 => (4, b as u32 & 0x07),
                _ if b & 0xfc == 0xf8 => (5, b as u32 & 0x03),
                _ if b & 0xfe == 0xfc => (6, b as u32 & 0x01),
                _ => (1, u32::MAX),
            };
            let rest = s.get(1..len).filter(|r| r.iter().all(|&c| c & 0xc0 == 0x80));
            let c = rest.map_or(u32::MAX, |r| r.iter().fold(bits, |c, &r| c << 6 | (r & 0x3f) as u32));
            s = s.get(len..).unwrap_or_default();
            if c < 0xd800 || (0xe000..0x10000).contains(&c) {
                return Some(c as u16);
            }
        }
        None
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::String;
    use alloc::vec::Vec;

    #[test]
    fn as_systemd_stub_decodes() {
        let text = |s: &[u8]| String::from_utf16(&decode(s).collect::<Vec<_>>()).unwrap();
        assert_eq!(text(b"root=LABEL=os rw\0x"), "root=LABEL=os rw");
        // systemd's test-efi-string.c.
        assert_eq!(text("ÿⱿ𝇉 😺".as_bytes()), "ÿⱿ ");
        assert_eq!(text(&"¶¶".as_bytes()[..3]), "¶", "cut short");
        assert_eq!(text("한글 \u{ffff}".as_bytes()), "한글 \u{ffff}");
        // A sequence that breaks off takes its whole length with it, a NUL too.
        assert_eq!(text(b"a\xe9bcd"), "ad");
        assert_eq!(text(b"a\xc3\0b"), "ab");
        assert_eq!(text(b"\x80a\xffb"), "ab");
        assert_eq!(text(b"a\xed\xa0\x80b"), "ab", "a surrogate");
        assert_eq!(text(b"a\xf0\x9f"), "a");
        assert_eq!(text(b"\xc1\x81"), "A", "overlong");
        assert_eq!(text(b""), "");
    }
}
