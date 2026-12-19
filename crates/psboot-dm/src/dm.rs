//! Device mapper: read-only devices from a table, as dmsetup makes them.
use psboot_core::disk::mapped;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::path::PathBuf;

/// struct dm_ioctl and struct dm_target_spec.
const HEAD: usize = 312;
const SPEC: usize = 40;
const READONLY: u32 = 1;
const CREATE: u64 = 3;
const REMOVE: u64 = 4;
const RESUME: u64 = 6;
const LOAD: u64 = 9;

/// The kernel wipes its copy of the ioctl's buffer when done: a table may hold a key.
const SECURE_DATA: u32 = 1 << 15;

pub struct Target {
    pub start: u64,
    pub len: u64,
    pub kind: &'static str,
    pub params: String,
}

/// Zeroes `b`, in writes the compiler keeps.
pub fn wipe(b: &mut [u8]) {
    for x in b.iter_mut() {
        unsafe { std::ptr::write_volatile(x, 0) };
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}

/// The ioctl `nr` on the device `name`; what the kernel answers in struct dm_ioctl. The buffer, which holds the
/// targets' tables, is made as big as it needs to be first and wiped after.
fn ioctl(ctl: &File, nr: u64, name: &str, flags: u32, targets: &[Target]) -> io::Result<Vec<u8>> {
    let padded = |t: &Target| (SPEC + t.params.len() + 1).next_multiple_of(8);
    let mut b = Vec::with_capacity(HEAD + targets.iter().map(padded).sum::<usize>());
    b.resize(HEAD, 0);
    for t in targets {
        b.extend(t.start.to_ne_bytes());
        b.extend(t.len.to_ne_bytes());
        b.extend(0i32.to_ne_bytes());
        b.extend((padded(t) as u32).to_ne_bytes());
        let mut kind = [0u8; 16];
        kind[..t.kind.len()].copy_from_slice(t.kind.as_bytes());
        b.extend(kind);
        b.extend_from_slice(t.params.as_bytes());
        b.resize(b.len() + padded(t) - SPEC - t.params.len(), 0);
    }
    let put = |b: &mut [u8], at: usize, v: u32| b[at..at + 4].copy_from_slice(&v.to_ne_bytes());
    let size = b.len() as u32;
    put(&mut b, 0, 4);
    put(&mut b, 12, size);
    put(&mut b, 16, HEAD as u32);
    put(&mut b, 20, targets.len() as u32);
    put(&mut b, 28, flags);
    b[48..48 + name.len()].copy_from_slice(name.as_bytes());
    let req = (0xc000_0000 | (HEAD as u64) << 16 | 0xfd << 8 | nr) as libc::Ioctl;
    let failed = (unsafe { libc::ioctl(ctl.as_raw_fd(), req, b.as_mut_ptr()) } != 0).then(io::Error::last_os_error);
    let head = b[..HEAD].to_vec();
    wipe(&mut b);
    if let Some(e) = failed {
        return Err(e);
    }
    Ok(head)
}

/// A read-only device `name` made of `targets`; its node. One of that name already there is an error: its
/// table may be another.
pub fn create(name: &str, targets: &[Target]) -> io::Result<PathBuf> {
    if let Some(p) = mapped(name) {
        return Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("{name} is {} already", p.display())));
    }
    if name.len() >= 128 {
        return Err(io::Error::other(format!("{name}: name too long")));
    }
    let ctl = OpenOptions::new().read(true).write(true).open("/dev/mapper/control")?;
    ioctl(&ctl, CREATE, name, READONLY, &[])?;
    let made = ioctl(&ctl, LOAD, name, READONLY | SECURE_DATA, targets).and_then(|_| ioctl(&ctl, RESUME, name, 0, &[]));
    let b = made.inspect_err(|_| {
        let _ = ioctl(&ctl, REMOVE, name, 0, &[]);
    })?;
    let dev = u64::from_ne_bytes(b[40..48].try_into().unwrap());
    let uevent = fs::read_to_string(format!("/sys/dev/block/{}:{}/uevent", libc::major(dev), libc::minor(dev)))?;
    let node = uevent.lines().find_map(|l| l.strip_prefix("DEVNAME=")).ok_or_else(|| io::Error::other("no DEVNAME"))?;
    Ok(PathBuf::from("/dev").join(node))
}

/// Size in 512-byte sectors.
pub fn sectors(dev: &std::path::Path) -> io::Result<u64> {
    let name = dev.file_name().ok_or_else(|| io::Error::other("no device name"))?;
    let s = fs::read_to_string(PathBuf::from("/sys/class/block").join(name).join("size"))?;
    s.trim().parse().map_err(io::Error::other)
}
