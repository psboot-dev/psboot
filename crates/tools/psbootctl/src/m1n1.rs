//! A Mac's m1n1/boot.bin: m1n1, the Macs' device trees, U-Boot gzipped, and lines of settings (Asahi's
//! /etc/m1n1.conf), one after another as m1n1's src/payload.c reads them.
use crate::Result;
use psboot_core::version;
use std::io::Read;

const VERSION: &[u8] = b"##m1n1_ver##";
const TREE: &[u8] = &[0xd0, 0x0d, 0xfe, 0xed];
const GZIP: &[u8] = &[0x1f, 0x8b];
/// What m1n1's settings begin with.
const SETTINGS: [&str; 5] = ["chosen.", "chainload=", "display=", "mitigations=", "tso="];
/// How far m1n1 looks for a setting's `=`, and from there for its end.
const MAX_NAME: usize = 65;
const MAX_VALUE: usize = 1025;

/// `new` with the settings `old` has and it has not, and those; an error where `old` had better stay: what either
/// holds is not known for certain, or `old` has a newer m1n1.
pub fn merged(new: &[u8], old: &[u8]) -> Result<(Vec<u8>, Vec<String>)> {
    let of = |what: &'static str| move |e: String| format!("{what}: {e}");
    let to = payloads(new).map_err(of("the new one"))?;
    if !to.uboot {
        return Err("the new one: no U-Boot in it".into());
    }
    let from = payloads(old).map_err(of("the one there"))?;
    let (v, had) = (release(new).map_err(of("the new one"))?, release(old).map_err(of("the one there"))?);
    if version::newer(&had, &v) {
        return Err(format!("its m1n1 is {had}, newer than {v}"));
    }
    let more: Vec<&[u8]> = from.settings.into_iter().filter(|s| !to.settings.contains(s)).collect();
    if more.is_empty() {
        return Ok((new.to_vec(), vec![]));
    }
    // m1n1 reads nothing after padding.
    let b = [&new[..to.end], &more.concat()].concat();
    Ok((b, more.iter().map(|s| String::from_utf8_lossy(s).trim_end().escape_debug().to_string()).collect()))
}

/// m1n1's version without its `v`: a tag, or git describe's words after one.
fn release(b: &[u8]) -> Result<String> {
    let at = b.windows(VERSION.len()).position(|w| w == VERSION).ok_or("not m1n1")?;
    let text = b[at + VERSION.len()..].iter().take(64).take_while(|c| c.is_ascii_graphic());
    let text: String = text.map(|&c| c as char).collect();
    let v = text.strip_prefix('v').unwrap_or(&text);
    if !v.starts_with(|c: char| c.is_ascii_digit()) || !v.contains('.') {
        return Err(format!("its m1n1's version is not known ({text})"));
    }
    Ok(v.into())
}

struct Payloads<'a> {
    /// Each with its newline.
    settings: Vec<&'a [u8]>,
    uboot: bool,
    /// Where the last one ends.
    end: usize,
}

/// What follows m1n1 in `b`, from the first device tree on: nothing in m1n1 itself says where it ends.
fn payloads(b: &[u8]) -> Result<Payloads<'_>> {
    let mut at = (0..b.len()).find(|&i| tree(&b[i..]).is_some()).ok_or("no device tree in it")?;
    if at > 0 && b[at - 1] == b'\n' {
        return Err("there may be settings before its device trees".into());
    }
    let mut p = Payloads { settings: vec![], uboot: false, end: 0 };
    loop {
        let rest = &b[at..];
        if rest.iter().all(|&c| c == 0) {
            p.end = at;
            return Ok(p);
        }
        at += if let Some(n) = tree(rest) {
            n
        } else if rest.starts_with(GZIP) {
            p.uboot = true;
            gzip(rest).ok_or_else(|| format!("what is gzipped at {at:#x} is damaged"))?
        } else if let Some(n) = setting(rest) {
            p.settings.push(&rest[..n]);
            n
        } else {
            return Err(format!("what it has at {at:#x} is not known"));
        };
    }
}

/// The length of the device tree `b` starts with.
fn tree(b: &[u8]) -> Option<usize> {
    if !b.starts_with(TREE) {
        return None;
    }
    let u32 = |at: usize| Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?));
    let size = u32(4)? as usize;
    (u32(20)? == 17 && u32(24)? == 16 && (40..=b.len()).contains(&size)).then_some(size)
}

/// The length of the gzip file `b` starts with, its checksum right.
fn gzip(b: &[u8]) -> Option<usize> {
    let mut z = flate2::bufread::GzDecoder::new(b);
    let mut buf = [0; 16 << 10];
    while z.read(&mut buf).ok()? > 0 {}
    Some(b.len() - z.into_inner().len())
}

/// The length of the setting `b` starts with.
fn setting(b: &[u8]) -> Option<usize> {
    SETTINGS.iter().find(|s| b.starts_with(s.as_bytes()))?;
    let value = b.iter().take(MAX_NAME).position(|&c| c == b'=')? + 1;
    let n = b[value..].iter().take(MAX_VALUE).position(|&c| c == b'\n' || c == 0)?;
    (b[value + n] == b'\n' && !b[..value].contains(&b'\n')).then_some(value + n + 1)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::io::Write;

    /// A boot.bin of m1n1 `version`, two device trees, `uboot` gzipped, and `tail`.
    pub fn boot_bin(version: &str, uboot: &str, tail: &str) -> Vec<u8> {
        let mut b = [b"m1n1\xd0\x0d\xfe\xeddisplay=\0", VERSION, version.as_bytes(), &[0; 64]].concat();
        for size in [48u32, 64] {
            let mut t = [TREE, &size.to_be_bytes()].concat();
            t.resize(size as usize, 0);
            t[20..28].copy_from_slice(&[0, 0, 0, 17, 0, 0, 0, 16]);
            b.extend(t);
        }
        let mut z = flate2::write::GzEncoder::new(b, flate2::Compression::best());
        z.write_all(uboot.as_bytes()).unwrap();
        [z.finish().unwrap(), tail.into()].concat()
    }

    #[test]
    fn settings_are_carried_over() {
        let new = boot_bin("v2.0.1", "new", "");
        let with = |old: &str| merged(&new, &boot_bin("v1.5.2", "old", old));
        assert_eq!(with(""), Ok((new.clone(), vec![])));
        assert_eq!(with("\0\0\0\0\0\0"), Ok((new.clone(), vec![])));
        let lines = "display=3840x2160@60,no\nchosen.asahi,x=a = b\nmitigations=off\ntso=1\nchainload=1;m1n1/b\n";
        for tail in [lines.to_string(), format!("{lines}\0\0\0\0")] {
            let (b, said) = with(&tail).unwrap();
            assert_eq!(b, boot_bin("v2.0.1", "new", lines));
            assert_eq!(said.join("\n") + "\n", lines);
        }
        // After the new one's own and before its padding, each once.
        let new = boot_bin("v2.0.1", "new", "tso=1\n\0\0\0\0");
        let (b, said) = merged(&new, &boot_bin("v2.0.1", "old", "tso=1\ndisplay=x\n")).unwrap();
        assert_eq!((b, said), (boot_bin("v2.0.1", "new", "tso=1\ndisplay=x\n"), vec!["display=x".into()]));
        assert_eq!(merged(&new, &new), Ok((new.clone(), vec![])));
    }

    #[test]
    fn a_boot_bin_not_read_to_its_end_stays() {
        let new = boot_bin("v2.0.1", "new", "");
        let long = format!("display={}\n", "x".repeat(MAX_VALUE));
        for tail in ["display=x", "# mine\ndisplay=x\n", "other=1\n", "chosen.a\nb=c\n", "display=\0\n", "\0\0x", &long]
        {
            let e = merged(&new, &boot_bin("v2.0.1", "old", tail)).unwrap_err();
            assert!(e.starts_with("the one there: what it has at 0x"), "{tail:?}: {e}");
        }
        let old = boot_bin("v2.0.1", "old", "");
        let trees = old.windows(4).rposition(|w| w == TREE).unwrap() - 48;
        let before = [&old[..trees], b"display=x\n", &old[trees..]].concat();
        assert!(merged(&new, &before).unwrap_err().contains("before its device trees"));
        assert!(merged(&new, &old[..trees]).unwrap_err().contains("no device tree"));
    }

    #[test]
    fn only_a_whole_new_boot_bin_goes_in() {
        let (new, old) = (boot_bin("v2.0.1", "new", ""), boot_bin("v2.0.0", "old", ""));
        let e = |b: &[u8]| merged(b, &old).unwrap_err();
        assert_eq!(e(b""), "the new one: no device tree in it");
        assert!(e(&new[..new.len() - 1]).contains("is damaged"));
        let z = new.windows(2).rposition(|w| w == GZIP).unwrap();
        assert_eq!(e(&new[..z]), "the new one: no U-Boot in it");
        let unnamed: Vec<u8> = new.iter().map(|&c| if c == b'#' { b' ' } else { c }).collect();
        assert_eq!(e(&unnamed), "the new one: not m1n1");
    }

    #[test]
    fn a_newer_m1n1_stays() {
        let to = |new: &str, old: &str| merged(&boot_bin(new, "new", ""), &boot_bin(old, "old", "")).map(drop);
        for old in ["v2.0.1", "2.0.1", "v2.0.0-12-gabcdef0", "v1.10.0"] {
            assert_eq!(to("v2.0.1", old), Ok(()), "{old}");
        }
        for old in ["v2.0.2", "v2.0.1-3-gabcdef0", "v2.10.0"] {
            assert!(to("v2.0.1", old).unwrap_err().contains("newer than 2.0.1"), "{old}");
        }
        for v in ["unknown", "5e3a756", ""] {
            assert!(to("v2.0.1", v).unwrap_err().starts_with("the one there: its m1n1's version is not known"));
            assert!(to(v, "v2.0.1").unwrap_err().starts_with("the new one: its m1n1's version is not known"));
        }
    }
}
