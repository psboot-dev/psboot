extern crate std;
use super::*;
use std::vec;
use std::vec::Vec;

/// wimlib's: image 1 a readme, image 2 (boot) Windows/System32/{winpeshl.exe (/usr/bin/true), count.txt (seq 1
/// 9000)} and sources/same.exe, a copy of winpeshl.exe.
const WIM: &[u8] = include_bytes!("test.wim");

struct Mem<'a>(&'a [u8]);

impl Read for Mem<'_> {
    fn read(&mut self, at: u64, buf: &mut [u8]) -> bool {
        match self.0.get(at as usize..).and_then(|b| b.get(..buf.len())) {
            Some(b) => {
                buf.copy_from_slice(b);
                true
            }
            None => false,
        }
    }
}

fn read(wim: &[u8], h: &Header, res: &Res) -> Vec<u8> {
    let mut out = vec![0; res.raw as usize];
    h.resource(&mut Mem(wim), res, &mut out, &mut [0; CHUNK]).unwrap();
    out
}

/// The file at `path` in the boot image, checked against its hash.
fn file(wim: &[u8], path: &[&str]) -> Vec<u8> {
    let h = Header::read(&mut Mem(wim)).unwrap();
    let meta = read(wim, &h, &h.boot());
    let lookup = read(wim, &h, &h.lookup());
    let hash = hash(&meta, find(&meta, path).unwrap()).unwrap();
    let data = read(wim, &h, &entry(&lookup, &hash).unwrap());
    assert_eq!(sha1(&data), hash);
    data
}

#[test]
fn sha1_known() {
    let hex = |h: [u8; 20]| h.iter().map(|b| std::format!("{b:02x}")).collect::<std::string::String>();
    assert_eq!(hex(sha1(b"abc")), "a9993e364706816aba3e25717850c26c9cd0d89d");
    assert_eq!(hex(sha1(&[b'a'; 1000])), "291e9a6c66994949b57ba5e650361e98fc36b1ba");
}

#[test]
fn reads_files() {
    let count: Vec<u8> = (1..=9000).flat_map(|n| std::format!("{n}\n").into_bytes()).collect();
    assert_eq!(file(WIM, &["windows", "SYSTEM32", "count.txt"]), count);
    assert_eq!(file(WIM, &["Windows", "System32", "winpeshl.exe"]).len(), 26936);
    let h = Header::read(&mut Mem(WIM)).unwrap();
    let meta = read(WIM, &h, &h.boot());
    assert_eq!(find(&meta, &["Windows", "nothing"]), None);
    assert_eq!(find(&meta, &["Windows", "System32", "count.txt", "x"]), None);
}

/// The WIM with winpeshl.exe made `program`, after `edit` had the tail's metadata.
fn patched(program: &[u8], edit: impl FnOnce(&mut [u8])) -> Vec<u8> {
    let h = Header::read(&mut Mem(WIM)).unwrap();
    let (boot, lookup) = (h.boot(), h.lookup());
    let (lookup_at, program_at) = layout(boot.raw as usize, lookup.raw as usize);
    let mut tail = vec![0; program_at + program.len()];
    h.resource(&mut Mem(WIM), &boot, &mut tail[..boot.raw as usize], &mut [0; CHUNK]).unwrap();
    h.resource(&mut Mem(WIM), &lookup, &mut tail[lookup_at..lookup_at + lookup.raw as usize], &mut [0; CHUNK]).unwrap();
    tail[program_at..].copy_from_slice(program);
    edit(&mut tail[..boot.raw as usize]);
    // The lookup table has the edited metadata's hash.
    let hash = sha1(&tail[..boot.raw as usize]);
    for e in tail[lookup_at..lookup_at + lookup.raw as usize].chunks_exact_mut(ENTRY) {
        if Res::parse(e).at == boot.at {
            e[30..50].copy_from_slice(&hash);
        }
    }
    let at = find(&tail[..boot.raw as usize], &["Windows", "System32", "winpeshl.exe"]).unwrap();
    let p = patch(&h, WIM.len() as u64, &mut tail, at).unwrap();
    let mut out = WIM.to_vec();
    out[..HEADER].copy_from_slice(&p.header);
    out.resize(p.tail as usize, 0);
    out.extend(&tail);
    out
}

#[test]
fn patches() {
    let program = b"MZ the helper".to_vec();
    let out = patched(&program, |_| {});
    assert_eq!(file(&out, &["Windows", "System32", "winpeshl.exe"]), program);
    assert_eq!(file(&out, &["sources", "same.exe"]), program);
    assert_eq!(file(&out, &["Windows", "System32", "count.txt"]), file(WIM, &["Windows", "System32", "count.txt"]));
    // wimlib agrees, where it is.
    let path = std::env::temp_dir().join(std::format!("psboot-wim-patched-{}.wim", std::process::id()));
    std::fs::write(&path, &out).unwrap();
    let verified = std::process::Command::new("wimlib-imagex").arg("verify").arg(&path).output();
    let _ = std::fs::remove_file(&path);
    if let Ok(o) = verified {
        assert!(o.status.success(), "{}", std::string::String::from_utf8_lossy(&o.stderr));
    }
}

/// The old hash's bytes where they are no hash (here a file's times) stay as they are.
#[test]
fn patches_only_hashes() {
    let program = b"MZ the helper";
    let mut times = [0; 20];
    let out = patched(program, |meta| {
        let old = hash(meta, find(meta, &["Windows", "System32", "winpeshl.exe"]).unwrap()).unwrap();
        let count = find(meta, &["Windows", "System32", "count.txt"]).unwrap();
        meta[count + 40..count + 60].copy_from_slice(&old);
        times = old;
    });
    let h = Header::read(&mut Mem(&out)).unwrap();
    let meta = read(&out, &h, &h.boot());
    let count = find(&meta, &["Windows", "System32", "count.txt"]).unwrap();
    assert_eq!(meta[count + 40..count + 60], times);
    assert_eq!(file(&out, &["Windows", "System32", "winpeshl.exe"]), program);
}

struct Zeros;

impl Read for Zeros {
    fn read(&mut self, _: u64, buf: &mut [u8]) -> bool {
        buf.fill(0);
        true
    }
}

/// Lengths and offsets near the top of a u64, in metadata and in a resource: refused, and nothing wraps.
#[test]
fn numbers_that_overflow() {
    let h = Header::read(&mut Mem(WIM)).unwrap();
    let mut meta = read(WIM, &h, &h.boot());
    assert_eq!(hash(&meta, usize::MAX - 70), None);
    let windows = find(&meta, &["Windows"]).unwrap();
    let mut sub = meta.clone();
    sub[windows + 16..windows + 24].copy_from_slice(&(u64::MAX - 4).to_le_bytes());
    assert_eq!(find(&sub, &["Windows", "System32"]), None);
    let first = u64_at(&meta, root(&meta).unwrap() + 16).unwrap() as usize;
    meta[first..first + 8].copy_from_slice(&(u64::MAX - 2).to_le_bytes());
    assert_eq!(find(&meta, &["no such name"]), None);
    let res = Res { size: 16, flags: COMPRESSED, at: u64::MAX - 1, raw: 2 * CHUNK as u64 };
    let mut out = vec![0; res.raw as usize];
    assert_eq!(h.resource(&mut Zeros, &res, &mut out, &mut [0; CHUNK]), Err(Error::Corrupt));
    assert_eq!(h.resource(&mut Zeros, &Res { raw: 0, ..res }, &mut [], &mut [0; CHUNK]), Ok(()));
}

/// Every resource of `wim` read back to its hash; PSBOOT_WIM=<file> checks another.
#[test]
fn all_resources() {
    let other = std::env::var("PSBOOT_WIM").ok().map(|p| std::fs::read(p).unwrap());
    for wim in [Some(WIM.to_vec()), other].into_iter().flatten() {
        let h = Header::read(&mut Mem(&wim)).unwrap();
        let lookup = read(&wim, &h, &h.lookup());
        for e in lookup.chunks_exact(ENTRY) {
            let data = read(&wim, &h, &Res::parse(e));
            assert_eq!(sha1(&data), e[30..50]);
        }
    }
}

/// Metadata read otherwise than it was written: refused by its hash.
#[test]
fn damaged_metadata() {
    let h = Header::read(&mut Mem(WIM)).unwrap();
    let (mut meta, lookup) = (read(WIM, &h, &h.boot()), read(WIM, &h, &h.lookup()));
    let at = find(&meta, &["Windows", "System32", "winpeshl.exe"]).unwrap();
    // One of its times.
    meta[at + 40] ^= 1;
    let (lookup_at, program_at) = layout(meta.len(), lookup.len());
    let mut tail = vec![0; program_at + 1];
    tail[..meta.len()].copy_from_slice(&meta);
    tail[lookup_at..lookup_at + lookup.len()].copy_from_slice(&lookup);
    assert_eq!(patch(&h, WIM.len() as u64, &mut tail, at).err(), Some(Error::Corrupt));
}

/// A tail shorter than the header's lengths say: refused, nothing indexed past it.
#[test]
fn a_short_tail() {
    let h = Header::read(&mut Mem(WIM)).unwrap();
    let (_, program_at) = layout(h.boot().raw as usize, h.lookup().raw as usize);
    for len in [0, 100, program_at - 1] {
        assert_eq!(patch(&h, WIM.len() as u64, &mut vec![0; len], 0).err(), Some(Error::Corrupt), "{len}");
    }
    let mut huge = Header(h.0);
    Res { raw: u64::MAX, ..h.boot() }.put(&mut huge.0[96..120]);
    assert_eq!(patch(&huge, WIM.len() as u64, &mut vec![0; program_at], 0).err(), Some(Error::Corrupt));
}

/// Each compressed resource of the test WIM with a byte changed, and cut short: read to an end, Ok
/// or an error, never a panic.
#[test]
fn damaged_chunks() {
    let h = Header::read(&mut Mem(WIM)).unwrap();
    let lookup = read(WIM, &h, &h.lookup());
    let mut chunk = [0; CHUNK];
    let mut tried = 0;
    for res in lookup.chunks_exact(ENTRY).map(Res::parse).filter(|r| r.flags & COMPRESSED != 0) {
        let mut out = vec![0; res.raw as usize];
        let mut wim = WIM.to_vec();
        // Every 11th byte, one bit of it: reading the whole resource each time, all would take a minute.
        for i in (res.at as usize..(res.at + res.size) as usize).step_by(11) {
            wim[i] ^= 1 << (i % 8);
            let _ = h.resource(&mut Mem(&wim), &res, &mut out, &mut chunk);
            wim[i] ^= 1 << (i % 8);
            tried += 1;
        }
        for size in (0..res.size).step_by(11) {
            let _ = h.resource(&mut Mem(WIM), &Res { size, ..res }, &mut out, &mut chunk);
        }
    }
    assert!(tried > 0);
    // Noise as a chunk, and a chunk's bytes cut short, given to the decoder alone.
    let mut seed = 0x9e37_79b9u32;
    for _ in 0..200 {
        let noise: Vec<u8> = (0..CHUNK / 4)
            .map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                seed as u8
            })
            .collect();
        for cut in [0, 1, 7, 100, noise.len()] {
            let _ = lzx::decompress(&noise[..cut], &mut [0; CHUNK]);
        }
    }
}
