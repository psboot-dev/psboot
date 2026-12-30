//! For psboot's plugins: the firmware's variables in efivarfs, a restart into psboot-stub that has it start a
//! file's image ([`Chain`], [`Files`]), and that restart.
#![cfg_attr(not(test), no_std)]
extern crate alloc;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use psboot_chain as chain;
use psboot_plugin as host;
use rustix::fs::{self as fs, IFlags, Mode, OFlags};
use rustix::io::Errno;

mod file;
pub use file::{block, check_magic, device, extents, find_any_case, fs_type, magic, open, within};

/// The UEFI specification's own variables.
const GLOBAL: &str = "8be4df61-93ca-11d2-aa0d-00e098032b8c";
pub const VARS: &str = "/sys/firmware/efi/efivars";
/// Non-volatile, for boot and runtime services.
const NV_BS_RT: u32 = 7;

/// The loader firmware starts from removable media (UEFI 3.5.1.1).
#[cfg(target_arch = "x86_64")]
pub const REMOVABLE_LOADER: &str = "EFI/BOOT/BOOTX64.EFI";
#[cfg(target_arch = "aarch64")]
pub const REMOVABLE_LOADER: &str = "EFI/BOOT/BOOTAA64.EFI";
#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
compile_error!("psboot-efiboot: no removable media loader name for this architecture");

pub use chain::load::{Part, utf16};

/// EFI variables in `dir` (efivarfs).
pub struct Vars<'a>(pub &'a str);

impl Vars<'_> {
    fn path(&self, name: &str) -> String {
        let guid = if name == chain::NAME { chain::GUID } else { GLOBAL };
        format!("{}/{name}-{guid}", self.0)
    }

    /// Its data, after the attributes.
    pub fn get(&self, name: &str) -> Option<Vec<u8>> {
        psboot_plugin::read_file(&self.path(name), 1 << 16).ok()?.get(4..).map(<[u8]>::to_vec)
    }

    /// One write, as efivarfs wants it.
    pub fn set(&self, name: &str, data: &[u8]) -> Result<(), String> {
        let value = [&NV_BS_RT.to_le_bytes()[..], data].concat();
        let write = || {
            let flags = OFlags::WRONLY | OFlags::CREATE | OFlags::CLOEXEC;
            // A write replaces a variable; the tests' files are plain ones.
            #[cfg(test)]
            let flags = flags | OFlags::TRUNC;
            let fd = fs::open(self.path(name), flags, Mode::from_raw_mode(0o644))?;
            rustix::io::write(&fd, &value).map(|_| ())
        };
        self.mutable(name, write).map_err(|e| format!("{name}: {e}"))
    }

    pub fn unset(&self, name: &str) -> Result<(), String> {
        self.mutable(name, || fs::unlink(self.path(name))).map_err(|e| format!("{name}: {e}"))
    }

    /// `f`, again with the immutable flag efivarfs sets cleared.
    fn mutable(&self, name: &str, f: impl Fn() -> rustix::io::Result<()>) -> rustix::io::Result<()> {
        match f() {
            Err(Errno::PERM) => {
                let fd = fs::open(self.path(name), OFlags::RDONLY | OFlags::CLOEXEC, Mode::empty())?;
                fs::ioctl_setflags(&fd, fs::ioctl_getflags(&fd)? - IFlags::IMMUTABLE)?;
                f()
            }
            r => r,
        }
    }
}

/// An image in a file psboot-stub starts after a restart, through the boot option psboot was started by: a CD
/// (blocks of 2048 bytes) whose `file` (offset, length) it starts, else the CD's El Torito EFI image's.
pub struct Chain<'a> {
    pub part: &'a Part,
    pub size: u64,
    pub file: (u64, u64),
    /// Where the file is on `part`: (offset, length) in bytes, in its order.
    pub extents: &'a [(u64, u64)],
}

impl Chain<'_> {
    fn bytes(&self) -> Vec<u8> {
        chain::cd(&self.part.id(), self.size, self.file, self.extents)
    }

    /// Sets it, and BootNext to BootCurrent.
    pub fn set(&self, v: &Vars) -> Result<(), String> {
        request(v, &self.bytes())
    }
}

/// Where a file's bytes are: given, or on a partition, (offset, length) in bytes, in their order.
pub enum Source {
    Bytes(Vec<u8>),
    On(Part, Vec<(u64, u64)>),
    /// A WIM on a partition whose boot image's winpeshl.exe psboot-stub swaps for a program (psboot-stub's wim.rs).
    Wim(Part, Vec<(u64, u64)>, Vec<u8>),
}

/// A read-only FAT disk psboot-stub makes of files after a restart, through the boot option psboot was started by;
/// it starts the first. Paths with `/`, of 8.3 names (or longer ones of letters).
pub struct Files<'a>(pub &'a [(&'a str, Source)]);

impl Files<'_> {
    fn bytes(&self) -> Vec<u8> {
        let files: Vec<_> = self
            .0
            .iter()
            .map(|(path, from)| match from {
                Source::Bytes(d) => (*path, chain::Content::Bytes(d)),
                Source::On(p, e) => (*path, chain::Content::On(p.id(), e)),
                Source::Wim(p, e, program) => (*path, chain::Content::Wim(p.id(), e, program)),
            })
            .collect();
        chain::files(&files)
    }

    /// Sets it, and BootNext to BootCurrent.
    pub fn set(&self, v: &Vars) -> Result<(), String> {
        request(v, &self.bytes())
    }
}

/// PsbootChain as `b`, and BootNext to BootCurrent.
fn request(v: &Vars, b: &[u8]) -> Result<(), String> {
    // Firmware takes variables of 32 KiB at least, most of the time. Every count and length in `b` is below that
    // too, so none of their 16- or 32-bit fields wrapped.
    if b.len() > 32 << 10 {
        return Err("the file is in too many pieces".into());
    }
    let current = v.get("BootCurrent").filter(|b| b.len() == 2).ok_or("psboot was not started by a boot option")?;
    v.set(chain::NAME, b)?;
    // Not left for the next ordinary start of psboot-stub to take.
    v.set("BootNext", &current).inspect_err(|_| drop(v.unset(chain::NAME)))
}

/// The firmware's variables, not U-Boot's, which it forgets.
pub fn here() -> bool {
    !list(VARS).is_empty() && fs::stat(format!("{VARS}/VarToFile-b2ac5fc9-92b7-4acd-aeac-11e818c3130c")).is_err()
}

/// The partition `dev` as Linux sees it.
pub fn partition(dev: &str) -> Option<Part> {
    let sys = format!("/sys/class/block/{}", dev.rsplit('/').next()?);
    let uevent = read(&format!("{sys}/uevent"))?;
    let key = |k: &str| uevent.lines().find_map(|l| l.strip_prefix(k)?.strip_prefix('='));
    let num = |f: &str| read(&format!("{sys}/{f}"))?.trim().parse::<u64>().ok();
    let (_, sector) = disk(dev)?;
    let at = |n: u64| n * 512 / sector;
    Part::new(key("PARTUUID")?, key("PARTN")?.parse().ok()?, at(num("start")?), at(num("size")?))
}

/// The disk partition `dev` is on ("/dev/sda"), and its logical block size.
pub fn disk(dev: &str) -> Option<(String, u64)> {
    let link =
        fs::readlink(format!("/sys/class/block/{}", dev.rsplit('/').next()?), Vec::new()).ok()?.into_string().ok()?;
    let disk = link.rsplit('/').nth(1)?;
    let sector = read(&format!("/sys/class/block/{disk}/queue/logical_block_size"))
        .and_then(|s| s.trim().parse::<u64>().ok())
        .filter(|&s| s >= 512)
        .unwrap_or(512);
    Some((format!("/dev/{disk}"), sector))
}

/// Runs `set`, which arms the firmware for the next start and says what it starts, then restarts; returns why
/// it did not.
pub fn restart_after(set: impl FnOnce() -> Result<String, String>) -> String {
    match set() {
        Ok(what) => {
            host::log(&format!("booting {what}, after a restart"));
            host::restart()
        }
        Err(e) => e,
    }
}

fn read(p: &str) -> Option<String> {
    String::from_utf8(psboot_plugin::read_file(p, usize::MAX).ok()?).ok()
}

/// Its entries' names, without . and ..
pub fn list(dir: &str) -> Vec<String> {
    let Ok(fd) = fs::open(dir, OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC, Mode::empty()) else {
        return Vec::new();
    };
    let Ok(mut d) = fs::Dir::read_from(&fd) else { return Vec::new() };
    let mut out = Vec::new();
    while let Some(Ok(e)) = d.read() {
        let n = e.file_name().to_string_lossy().into_owned();
        if n != "." && n != ".." {
            out.push(n);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gpt() -> Part {
        Part::new("0b7e2c7a-5d2f-4b9e-8c1a-6f3e2d1c0b9a", 1, 2048, 204800).unwrap()
    }

    #[test]
    fn signatures() {
        let p = gpt();
        assert!(p.gpt);
        assert_eq!(p.sig[..4], [0x7a, 0x2c, 0x7e, 0x0b]);
        assert_eq!(p.sig[4..8], [0x2f, 0x5d, 0x9e, 0x4b]);
        assert_eq!(p.sig[8..], [0x8c, 0x1a, 0x6f, 0x3e, 0x2d, 0x1c, 0x0b, 0x9a]);
        let m = Part::new("1234abcd-02", 2, 63, 1000).unwrap();
        assert!(!m.gpt);
        assert_eq!(m.sig[..4], [0xcd, 0xab, 0x34, 0x12]);
        assert_eq!(Part::new("nonsense", 1, 0, 0), None);
    }

    #[test]
    fn any_case() {
        let dir = std::env::temp_dir().join(format!("psboot-case-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("EFI/Boot")).unwrap();
        std::fs::write(dir.join("EFI/Boot/BOOTX64.efi"), b"MZ").unwrap();
        let d = dir.to_str().unwrap();
        assert_eq!(find_any_case(d, "efi/boot/bootx64.efi"), Some(format!("{d}/EFI/Boot/BOOTX64.efi")));
        assert_eq!(find_any_case(d, "efi/boot/bootaa64.efi"), None);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn variables() {
        let dir = std::env::temp_dir().join(format!("psboot-windows-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let v = Vars(dir.to_str().unwrap());
        let p = gpt();
        // Started by Boot0003: the chain, then that again; nothing without knowing by which.
        let c = Chain { part: &p, size: 4096, file: (2048, 100), extents: &[(1 << 20, 4096)] };
        assert!(c.set(&v).is_err());
        v.set("BootCurrent", &[3, 0]).unwrap();
        c.set(&v).unwrap();
        assert_eq!(v.get("BootNext"), Some(vec![3, 0]));
        let b = v.get("PsbootChain").unwrap();
        assert_eq!((&b[..8], b.len()), (&b"PSBCHAIN"[..], 64 + 16));
        assert_eq!((&b[36..44], &b[44..52]), (&4096u64.to_le_bytes()[..], &2048u64.to_le_bytes()[..]));
        let hive = [b"regf".to_vec(), vec![0; 4092], b"hbin".to_vec(), vec![0; 100]].concat();
        Files(&[
            ("EFI/BOOT/BOOTX64.EFI", Source::On(p.clone(), vec![(1 << 20, 4000), (3 << 20, 96)])),
            ("BCD", Source::Bytes(hive)),
        ])
        .set(&v)
        .unwrap();
        let b = v.get("PsbootChain").unwrap();
        assert_eq!(
            (&b[8..16], &b[16..18], &b[18..38]),
            (&[2, 0, 0, 0, 1 << 1, 0, 0, 0][..], &[20, 0][..], &b"EFI/BOOT/BOOTX64.EFI"[..])
        );
        let id = [&1u32.to_le_bytes()[..], &p.sig, &[1, 0, 0, 0]].concat();
        assert_eq!((&b[38..46], b[46], &b[47..71]), (&4096u64.to_le_bytes()[..], 1, &id[..]));
        let at = 71 + 4 + 32;
        assert_eq!((&b[at..at + 2], &b[at + 2..at + 5], b[at + 13]), (&[3, 0][..], &b"BCD"[..], 0));
        let runs = &b[at + 18..];
        assert_eq!(runs, [&[4, 0][..], b"regf", &[0xfc, 0x0f][..], &[4, 0][..], b"hbin", &[100, 0][..]].concat());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn chain_without_boot_next() {
        let dir = std::env::temp_dir().join(format!("psboot-chain-{}", std::process::id()));
        std::fs::create_dir_all(dir.join(format!("BootNext-{GLOBAL}"))).unwrap();
        let v = Vars(dir.to_str().unwrap());
        v.set("BootCurrent", &[3, 0]).unwrap();
        let p = gpt();
        let c = Chain { part: &p, size: 4096, file: (2048, 100), extents: &[(1 << 20, 4096)] };
        assert!(c.set(&v).is_err());
        assert_eq!(v.get(chain::NAME), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
