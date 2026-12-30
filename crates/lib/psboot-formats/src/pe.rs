//! PE files (EFI programs, unified kernel images) as their headers lay them out.
use crate::io;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

/// Where a PE file's headers are, as its DOS header and COFF header say. Nothing is checked but that those two
/// fields are there: not the signatures, not the optional header's magic.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Headers {
    /// The PE signature's offset (the DOS header's e_lfanew).
    pub pe: usize,
    /// How many sections the table has.
    pub sections: usize,
    /// The optional header's offset and size.
    pub opt: usize,
    pub opt_size: usize,
    /// The section table's offset.
    pub table: usize,
}

impl Headers {
    /// From the file, or as much of its start as has the headers.
    pub fn read(b: &[u8]) -> Option<Headers> {
        let pe = u32::from_le_bytes(b.get(0x3c..0x40)?.try_into().ok()?) as usize;
        Headers::at(pe, b.get(pe..)?)
    }

    /// From the PE signature's offset and the bytes from there: the signature and the COFF header.
    pub fn at(pe: usize, coff: &[u8]) -> Option<Headers> {
        let u16 = |at: usize| Some(u16::from_le_bytes(coff.get(at..at + 2)?.try_into().ok()?) as usize);
        let (sections, opt_size, opt) = (u16(6)?, u16(20)?, pe.checked_add(24)?);
        Some(Headers { pe, sections, opt, opt_size, table: opt.checked_add(opt_size)? })
    }

    /// Where section `i`'s header is.
    pub fn section(&self, i: usize) -> usize {
        self.table + i * 40
    }
}

/// Where the PE32+ file `b` ends, as platforms' uboot-shim finds it (its uefi/, pe_end): its last section or its
/// signature, the headers in its first page. None for another file, or one whose headers are not there.
pub fn end(b: &[u8]) -> Option<usize> {
    let u16 = |at: usize| Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?) as usize);
    let u32 = |at: usize| Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?) as usize);
    let h = Headers::read(b)?;
    let pe = h.pe;
    if u16(0)? != 0x5a4d || pe + 0x108 > 0x1000 || u32(pe)? != 0x4550 || u16(pe + 0x18)? != 0x20b {
        return None;
    }
    let (n, sections) = (h.sections, h.table);
    if sections + n * 40 > 0x1000 {
        return None;
    }
    let signature = if h.opt_size >= 0x98 { u32(pe + 0x18 + 0x90)? + u32(pe + 0x18 + 0x94)? } else { 0 };
    (0..n).try_fold(signature, |end, i| {
        let s = h.section(i);
        Some(end.max(u32(s + 20)? + u32(s + 16)?))
    })
}

fn u16_at(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([b[i], b[i + 1]])
}

fn u32_at(b: &[u8], i: usize) -> u32 {
    u32::from_le_bytes(b[i..i + 4].try_into().unwrap())
}

fn bad(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("not a UKI: {what}"))
}

/// The section that holds psbootctl, gzipped. A UKI [`build`] makes with it is a shell script too, which puts
/// psbootctl in /usr/local/bin (as root, else ~/.local/bin, or PSBOOTCTL_DIR) and runs it.
pub const CTL: &str = ".psbctl";

/// How such a UKI starts: a shell sees an assignment whose quote takes in the DOS header.
const SH: &[u8] = b"MZqFpD='\n";

/// What follows the DOS header of such a UKI: the quote closed, and a line that runs the script at `at`, `len`
/// bytes, which is after the section table. U-Boot copies only as much of the headers as there is with the PE
/// header at 0x40, so that cannot move far.
fn boot(at: usize, len: usize) -> String {
    format!("'\neval \"$(head -c{:<5} \"$0\"|tail -c{len:<4})\";exit 1\n", at + len)
}

/// The script that puts psbootctl (gzipped, at `at`, `len` bytes) in place and runs it.
fn script(at: usize, len: usize) -> String {
    format!(
        "d=${{PSBOOTCTL_DIR:-/usr/local/bin}};[ \"$(id -u)\" = 0 ]||d=${{PSBOOTCTL_DIR:-$HOME/.local/bin}};t=$d/.psbootctl.$$\n\
         mkdir -p \"$d\"&&tail -c+{:<10} \"$0\"|head -c{len:<10}|gzip -dc>\"$t\"&&chmod 755 \"$t\"&&\
         mv -f \"$t\" \"$d/psbootctl\"&&PSBOOT_EFI=$0 exec \"$d/psbootctl\" \"$@\"\n\
         rm -f \"$t\";echo \"psboot: psbootctl was not put in $d\" >&2;exit 1\n",
        at + 1
    )
}

/// `stub` with its PE header after room for [`boot`], room in its headers for `more` sections and then for
/// [`script`], and where that goes.
fn rehead(stub: &[u8], more: usize) -> io::Result<(Vec<u8>, usize)> {
    let field = |i: usize| stub.get(i..i + 4).map(|_| u32_at(stub, i) as usize).ok_or_else(|| bad("short stub"));
    let pe = field(0x3c)?;
    if stub.get(pe..pe + 24).is_none_or(|h| &h[..4] != b"PE\0\0") {
        return Err(bad("stub is not a PE32+ file"));
    }
    let h = Headers::read(stub).ok_or_else(|| bad("stub is not a PE32+ file"))?;
    let (count, opt, optsz, end) = (h.sections, h.opt, h.opt_size, h.section(h.sections));
    let (falign, headers) = (field(opt + 36)?, field(opt + 60)?);
    let to = (0x40 + boot(0, 0).len()).next_multiple_of(8);
    let sh = to + end - pe + more * 40;
    let size = (sh + script(0, 0).len()).next_multiple_of(falign.max(1)).max(headers);
    let first =
        (0..count).map(|i| field(end - (count - i) * 40 + 12)).try_fold(usize::MAX, |m, v| v.map(|v| m.min(v)))?;
    // U-Boot copies the DOS header, NT headers and section table from where they are with the PE header at 0x40;
    // the uboot-shim looks for the end of a PE file in its first page.
    if to + 24 > 0x40 + 264 || end > headers || size > first || size > 0x1000 || stub.len() < headers {
        return Err(bad("no room for psbootctl's script in the stub's headers"));
    }
    let shift = (size - headers) as u32;
    let mut out = vec![0; size];
    out[..SH.len()].copy_from_slice(SH);
    out[0x3c..0x40].copy_from_slice(&(to as u32).to_le_bytes());
    out[to..to + end - pe].copy_from_slice(&stub[pe..end]);
    let (opt, table) = (to + 24, to + end - pe - count * 40);
    out[opt + 60..opt + 64].copy_from_slice(&(size as u32).to_le_bytes());
    let moved = |at: usize, out: &mut Vec<u8>| {
        let v = u32_at(out, at);
        if v != 0 {
            out[at..at + 4].copy_from_slice(&(v + shift).to_le_bytes());
        }
    };
    for s in (0..count).map(|i| table + i * 40) {
        moved(s + 20, &mut out);
    }
    out.extend_from_slice(&stub[headers..]);
    // The debug directory's entries name their data by file offset too.
    let (rva, len) = match optsz >= 168 {
        true => (u32_at(&out, opt + 160) as usize, u32_at(&out, opt + 164) as usize),
        false => (0, 0),
    };
    let sect = (0..count).map(|i| table + i * 40).find(|&s| {
        let va = u32_at(&out, s + 12) as usize;
        rva >= va && rva + len <= va + u32_at(&out, s + 16) as usize
    });
    if let Some(s) = sect.filter(|_| len > 0) {
        let at = rva - u32_at(&out, s + 12) as usize + u32_at(&out, s + 20) as usize;
        for e in (at..(at + len).min(out.len().saturating_sub(27))).step_by(28) {
            moved(e + 24, &mut out);
        }
    }
    Ok((out, sh))
}

/// An EFI program that only returns an error, to [`build`] a file on whose sections are read and never started: what is
/// signed and checked as an EFI program's.
pub fn hollow(arch: &str) -> Option<Vec<u8>> {
    const TEXT: usize = 0x400;
    // return EFI_UNSUPPORTED
    let (machine, code): (u16, &[u8]) = match arch {
        "x86_64" => (0x8664, &[0x48, 0xb8, 3, 0, 0, 0, 0, 0, 0, 0x80, 0xc3]),
        "aarch64" => (0xaa64, &[0x60, 0, 0x80, 0xd2, 0, 0, 0xf0, 0xf2, 0xc0, 3, 0x5f, 0xd6]),
        _ => return None,
    };
    let mut b = vec![0; TEXT + 0x200];
    b[..2].copy_from_slice(b"MZ");
    b[0x3c] = 0x40;
    b[0x40..0x44].copy_from_slice(b"PE\0\0");
    let mut put16 = |at: usize, v: u16| b[at..at + 2].copy_from_slice(&v.to_le_bytes());
    // The COFF header: one section, the optional header's size, an executable of large addresses.
    let _ = [(0x44, machine), (0x46, 1), (0x54, 0xf0), (0x56, 0x22)].map(|(at, v)| put16(at, v));
    // The optional header: PE32+, an EFI application that is NX compatible and goes anywhere.
    let _ = [(0x58, 0x20b), (0x58 + 68, 10), (0x58 + 70, 0x140)].map(|(at, v)| put16(at, v));
    let mut put32 = |at: usize, v: usize| b[at..at + 4].copy_from_slice(&(v as u32).to_le_bytes());
    // Its code's size, entry and base; the alignments, the sizes of image and headers, how many directories.
    let opt = [(4, 0x200), (16, 0x1000), (20, 0x1000), (32, 0x1000), (36, 0x200), (56, 0x2000), (60, TEXT), (108, 16)];
    let _ = opt.map(|(at, v)| put32(0x58 + at, v));
    let _ =
        [(8, code.len()), (12, 0x1000), (16, 0x200), (20, TEXT), (36, 0x6000_0020)].map(|(at, v)| put32(0x148 + at, v));
    b[0x148..0x14d].copy_from_slice(b".text");
    b[TEXT..TEXT + code.len()].copy_from_slice(code);
    Some(b)
}

/// Room for sections that a UKI with [`CTL`] keeps in its headers, before the script there.
const SPARE: usize = 4;

/// The one UKI that `front`, psboot-stub without a .linux, and `linux`, the file it reads psboot's Linux from, make: for
/// a firmware or a boot code that loads one file. Neither may be signed.
pub fn join(front: &[u8], linux: &[u8]) -> io::Result<Vec<u8>> {
    const OF_LINUX: [&str; 6] = [".ucode", ".dtb", ".dtbauto", ".hwids", ".initrd", ".linux"];
    let h = Headers::read(linux).ok_or_else(|| bad("no PE32+ file"))?;
    let mut parts = vec![];
    for s in (0..h.sections).map(|i| h.section(i)) {
        let head = linux.get(s..s + 40).ok_or_else(|| bad("a short section table"))?;
        let Some(name) = OF_LINUX.into_iter().find(|n| head.starts_with(&[n.as_bytes(), &[0; 8][n.len()..]].concat()))
        else {
            continue;
        };
        let (at, len) = (u32_at(head, 20) as usize, u32_at(head, 8) as usize);
        parts.push((name, linux.get(at..).and_then(|b| b.get(..len)).ok_or_else(|| bad("a section cut short"))?));
    }
    if !parts.iter().any(|(n, _)| *n == ".linux") {
        return Err(bad("no .linux"));
    }
    build(front, &parts)
}

/// A UKI: `stub` (a PE32+ EFI application, unsigned) with `parts` as sections after its own, as ukify lays them out;
/// with [`CTL`] a shell script too. A section name is at most 8 bytes.
pub fn build(stub: &[u8], parts: &[(&str, &[u8])]) -> io::Result<Vec<u8>> {
    if let Some((n, _)) = parts.iter().find(|(n, _)| n.len() > 8) {
        return Err(bad(&format!("section name {n} is longer than 8 bytes")));
    }
    let ctl = parts.iter().any(|(n, _)| *n == CTL);
    let (moved, sh) = if ctl { rehead(stub, parts.len() + SPARE)? } else { (vec![], 0) };
    let stub = if ctl { &moved[..] } else { stub };
    let field = |i: usize| stub.get(i..i + 4).map(|_| u32_at(stub, i) as usize).ok_or_else(|| bad("short stub"));
    let pe = field(0x3c)?;
    if stub.get(pe..pe + 4) != Some(b"PE\0\0") || stub.get(pe + 24..pe + 26) != Some(&[0x0b, 2]) {
        return Err(bad("stub is not a PE32+ file"));
    }
    let (count, opt) = (u16_at(stub, pe + 6) as usize, pe + 24);
    let table = opt + u16_at(stub, pe + 20) as usize;
    let (salign, falign, headers) = (field(opt + 32)?, field(opt + 36)?, field(opt + 60)?);
    // Up to the security directory (its certificates), which must be empty.
    if table < opt + 152 || salign == 0 || falign == 0 {
        return Err(bad("stub's optional header is short, or has no alignment"));
    }
    let new = table + count * 40..table + (count + parts.len()) * 40;
    if new.end > headers || stub.get(new).is_none_or(|b| b.iter().any(|&b| b != 0)) || field(opt + 144)? != 0 {
        return Err(bad("no room in the stub's headers, or the stub is signed"));
    }
    let sections = u16::try_from(count + parts.len()).map_err(|_| bad("too many sections"))?;
    let (mut va, mut raw) = (0, 0);
    for s in (0..count).map(|i| table + i * 40) {
        va = va.max(field(s + 12)? + field(s + 8)?);
        raw = raw.max(field(s + 20)? + field(s + 16)?);
    }
    let mut out = stub.get(..raw.max(headers)).ok_or_else(|| bad("stub shorter than its headers say"))?.to_vec();
    let mut ctl_at = None;
    for (i, (name, data)) in parts.iter().enumerate() {
        let s = table + (count + i) * 40;
        va = va.next_multiple_of(salign);
        let at = out.len().next_multiple_of(falign);
        let size = data.len().next_multiple_of(falign);
        out[s..s + 40].fill(0);
        out[s..s + name.len()].copy_from_slice(name.as_bytes());
        for (o, v) in [(8, data.len()), (12, va), (16, size), (20, at), (36, 0x4000_0040)] {
            out[s + o..s + o + 4].copy_from_slice(&u32::try_from(v).map_err(|_| bad("too big"))?.to_le_bytes());
        }
        out.resize(at, 0);
        out.extend_from_slice(data);
        out.resize(at + size, 0);
        if *name == CTL {
            ctl_at = Some((at, data.len()));
        }
        va += data.len();
    }
    out[pe + 6..pe + 8].copy_from_slice(&sections.to_le_bytes());
    let image = u32::try_from(va.next_multiple_of(salign)).map_err(|_| bad("too big"))?;
    out[opt + 56..opt + 60].copy_from_slice(&image.to_le_bytes());
    out[opt + 64..opt + 68].fill(0);
    if let Some((at, len)) = ctl_at {
        let s = script(at, len);
        out[sh..sh + s.len()].copy_from_slice(s.as_bytes());
        let b = boot(sh, s.len());
        out[0x40..0x40 + b.len()].copy_from_slice(b.as_bytes());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::string::ToString;

    #[test]
    fn the_end_of_a_pe_file() {
        // An EFI binary whose one section ends it.
        let mut uki = vec![9; 0x1235];
        uki[..0x200].fill(0);
        uki[..2].copy_from_slice(b"MZ");
        uki[0x3c] = 0x40;
        uki[0x40..0x44].copy_from_slice(b"PE\0\0");
        (uki[0x46], uki[0x54]) = (1, 0xf0);
        uki[0x58..0x5a].copy_from_slice(&[0x0b, 2]);
        uki[0x158..0x160].copy_from_slice(&[0x35, 0x10, 0, 0, 0, 2, 0, 0]);
        assert_eq!(end(&uki), Some(uki.len()));
        assert_eq!(end(&[&uki[..], b"more"].concat()), Some(uki.len()), "what follows is not its own");
        assert_eq!(end(&uki[..0x150]), None);
        assert_eq!(end(b"MZ"), None);
        // Its signature, when that is further.
        uki[0x58 + 0x90..0x58 + 0x98].copy_from_slice(&[0x40, 0x12, 0, 0, 0x10, 0, 0, 0]);
        assert_eq!(end(&uki), Some(0x1250));
        // A PE32 file, and a section table past the first page.
        uki[0x58] = 0x0b;
        uki[0x59] = 1;
        assert_eq!(end(&uki), None);
        uki[0x59] = 2;
        uki[0x46] = 99;
        assert_eq!(end(&uki), None);
    }

    #[test]
    fn a_section_name_longer_than_8_bytes_is_refused() {
        let e = build(&[], &[(".cmdline", b"x"), (".cmdline2", b"y")]).unwrap_err();
        assert!(e.to_string().contains(".cmdline2"), "{e}");
    }

    /// A PE32+ with one section and headers with room for three more.
    fn test_stub() -> Vec<u8> {
        let mut stub = vec![0u8; 0x400];
        stub[..2].copy_from_slice(b"MZ");
        stub[0x3c..0x40].copy_from_slice(&0x40u32.to_le_bytes());
        stub[0x40..0x44].copy_from_slice(b"PE\0\0");
        stub[0x46] = 1;
        stub[0x54] = 0xf0;
        stub[0x58..0x5a].copy_from_slice(&[0x0b, 2]);
        for (o, v) in [(32, 0x1000u32), (36, 0x200), (56, 0x2000), (60, 0x200)] {
            stub[0x58 + o..0x5c + o].copy_from_slice(&v.to_le_bytes());
        }
        let s = 0x58 + 0xf0;
        stub[s..s + 5].copy_from_slice(b".text");
        for (o, v) in [(8, 0x10u32), (12, 0x1000), (16, 0x200), (20, 0x400)] {
            stub[s + o..s + o + 4].copy_from_slice(&v.to_le_bytes());
        }
        stub.resize(0x600, 0xcc);
        stub
    }

    /// Section `name`'s bytes, as its header in the table says.
    fn section<'a>(pe: &'a [u8], name: &str) -> &'a [u8] {
        let h = Headers::read(pe).unwrap();
        let s = (0..h.sections)
            .map(|i| h.section(i))
            .find(|&s| pe[s..s + 8].split(|&b| b == 0).next() == Some(name.as_bytes()));
        let s = s.unwrap_or_else(|| panic!("no {name}"));
        let (len, at) = (u32_at(pe, s + 8) as usize, u32_at(pe, s + 20) as usize);
        &pe[at..at + len]
    }

    #[test]
    fn build_on_a_stub() {
        let stub = test_stub();
        let parts: [(&str, &[u8]); 3] = [(".cmdline", b"quiet\0"), (".initrd", b"CPIO"), (".linux", b"KERNEL")];
        let uki = build(&stub, &parts).unwrap();
        assert_eq!((&uki[0x400..0x600], u16_at(&uki, 0x46)), (&stub[0x400..0x600], 4));
        assert_eq!(u32_at(&uki, 0x58 + 56), 0x5000);
        for (name, data) in parts {
            assert_eq!(section(&uki, name), data);
        }
        assert!(build(&uki, &parts).is_err(), "no room for three more");
        // Cut short: in its headers, where the new sections' entries go, and in its own section.
        assert!(build(&stub[..0x1c0], &parts).is_err() && build(&stub[..0x5ff], &parts).is_err());
        let mut odd = stub.clone();
        odd[0x58 + 36..0x58 + 40].fill(0);
        assert!(build(&odd, &parts).is_err(), "no file alignment");
        odd = stub.clone();
        odd[0x54] = 0x40;
        assert!(build(&odd, &parts).is_err(), "an optional header without a security directory");
    }

    #[test]
    fn sections_on_no_stub() {
        for arch in ["x86_64", "aarch64"] {
            let b = build(&hollow(arch).unwrap(), &[(".osrel", b"ID=psboot\n"), (".linux", b"KERNEL")]).unwrap();
            assert_eq!((section(&b, ".linux"), end(&b)), (&b"KERNEL"[..], Some(b.len())));
            assert_eq!(section(&b, ".text").len(), if arch == "x86_64" { 11 } else { 12 });
        }
        assert_eq!(hollow("riscv64"), None);
    }

    #[test]
    fn one_file_of_two() {
        let front = build(&test_stub(), &[(".osrel", b"ID=psboot\n"), (CTL, b"\x1f\x8b")]).unwrap();
        let linux = build(&hollow("x86_64").unwrap(), &[(".osrel", b"x"), (".initrd", b"CPIO"), (".linux", b"KERNEL")]);
        let one = join(&front, &linux.unwrap()).unwrap();
        for (name, data) in [(".osrel", &b"ID=psboot\n"[..]), (".initrd", b"CPIO"), (".linux", b"KERNEL")] {
            assert_eq!(section(&one, name), data);
        }
        // The script that puts psbootctl in place is whole, after the section table.
        let text = String::from_utf8_lossy(&one[..0x600]).into_owned();
        assert!(text.starts_with("MZqFpD='\n") && text.contains("PSBOOT_EFI=$0 exec"));
        assert_eq!((end(&one), join(&front, &front).is_err()), (Some(one.len()), true));
    }

    #[test]
    fn uboot_shim_finds_its_end() {
        let gz: &[u8] = b"\x1f\x8b";
        for parts in [[(".initrd", &b"CPIO"[..]), (".linux", b"KERNEL")], [(CTL, gz), (".linux", b"KERNEL")]] {
            let uki = build(&test_stub(), &parts).unwrap();
            assert_eq!(end(&uki), Some(uki.len()));
        }
    }

    #[test]
    fn a_shell_script_with_psbootctl() {
        use flate2::{Compression, write::GzEncoder};
        use std::io::Write;
        use std::{fs, process};
        let mut gz = GzEncoder::new(vec![], Compression::best());
        gz.write_all(b"#!/bin/sh\necho \"$PSBOOT_EFI:$*\"\n").unwrap();
        let gz = gz.finish().unwrap();
        let parts: [(&str, &[u8]); 3] = [(".initrd", b"CPIO"), (CTL, &gz), (".linux", b"KERNEL")];
        let uki = build(&test_stub(), &parts).unwrap();
        const SH: &[u8] = b"MZqFpD='\n";
        assert!(uki.starts_with(SH) && uki[0x40] == b'\'');
        assert!(!uki[SH.len()..0x40].iter().any(|&b| b == b'\'' || b == b'\n'));
        // U-Boot reads the section table from its copy of 0x40 + 264 + optional header + table bytes.
        assert!(u32_at(&uki, 0x3c) as usize + 24 <= 0x40 + 264);
        for (name, data) in parts {
            assert_eq!(section(&uki, name), data);
        }
        let dir = std::env::temp_dir().join(format!("psboot-pe-ctl-{}", process::id()));
        fs::create_dir_all(&dir).unwrap();
        let efi = dir.join("u.efi");
        fs::write(&efi, &uki).unwrap();
        let o = process::Command::new("sh").arg(&efi).args(["a", "b c"]).env("PSBOOTCTL_DIR", dir.join("bin")).output();
        let o = o.unwrap();
        assert_eq!(String::from_utf8_lossy(&o.stdout), format!("{}:a b c\n", efi.display()), "{o:?}");
        assert!(dir.join("bin/psbootctl").is_file());
        fs::remove_dir_all(dir).unwrap();
    }
}
