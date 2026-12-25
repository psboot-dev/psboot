//! Device mapper: read-only devices from a table, as dmsetup makes them.
use psboot_rt::mapped;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::thread::sleep;
use std::time::Duration;

const CONTROL: &str = "/dev/mapper/control";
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

/// The devices psboot made, by name and number, in the order made.
static MADE: Mutex<Vec<(String, u64)>> = Mutex::new(vec![]);
/// A device just unmounted may be held a moment (udev reads it): REMOVE is tried again so often, this far apart.
const REMOVE_TRIES: u32 = 10;
const REMOVE_WAIT: Duration = Duration::from_millis(100);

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
    if !Path::new(CONTROL).exists() {
        // Its node is devtmpfs's, there once the module is.
        Command::new("modprobe").args(["-q", "dm-mod"]).stderr(Stdio::null()).status().ok();
    }
    let ctl = OpenOptions::new().read(true).write(true).open(CONTROL)?;
    ioctl(&ctl, CREATE, name, READONLY, &[])?;
    let made = ioctl(&ctl, LOAD, name, READONLY | SECURE_DATA, targets).and_then(|_| ioctl(&ctl, RESUME, name, 0, &[]));
    let b = made.inspect_err(|_| {
        let _ = ioctl(&ctl, REMOVE, name, 0, &[]);
    })?;
    let dev = u64::from_ne_bytes(b[40..48].try_into().unwrap());
    MADE.lock().unwrap_or_else(|e| e.into_inner()).push((name.into(), dev));
    let uevent = fs::read_to_string(format!("/sys/dev/block/{}:{}/uevent", libc::major(dev), libc::minor(dev)))?;
    let node = uevent.lines().find_map(|l| l.strip_prefix("DEVNAME=")).ok_or_else(|| io::Error::other("no DEVNAME"))?;
    Ok(PathBuf::from("/dev").join(node))
}

/// Removes the device `name`. A dm-crypt device's key goes with it.
pub fn remove(name: &str) -> io::Result<()> {
    let ctl = OpenOptions::new().read(true).write(true).open(CONTROL)?;
    let mut tries = REMOVE_TRIES;
    loop {
        match ioctl(&ctl, REMOVE, name, 0, &[]) {
            Err(e) if e.raw_os_error() == Some(libc::EBUSY) && tries > 1 => tries -= 1,
            r => return r.map(drop),
        }
        sleep(REMOVE_WAIT);
    }
}

/// Removes every device psboot made, the last made first (a logical volume before the LUKS volume it is on), after
/// unmounting what is mounted from them; what could not be unmounted or removed, said each.
pub fn remove_made() -> Vec<String> {
    let made = std::mem::take(&mut *MADE.lock().unwrap_or_else(|e| e.into_inner()));
    let devs: Vec<u64> = made.iter().map(|(_, d)| *d).collect();
    let mut failed = vec![];
    let mounts = fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
    for at in mounted_from(&mounts, &devs).iter().rev() {
        let c = std::ffi::CString::new(at.as_os_str().as_encoded_bytes()).unwrap_or_default();
        if unsafe { libc::umount(c.as_ptr()) } != 0 {
            failed.push(format!("{}: {}", at.display(), io::Error::last_os_error()));
        }
    }
    for (name, _) in made.iter().rev() {
        if let Err(e) = remove(name) {
            failed.push(format!("{name}: {e}"));
        }
    }
    failed
}

/// The mount points in `mountinfo` (/proc/self/mountinfo's lines) of the devices numbered `devs`, in its order, as
/// it writes them (a space in one as \040: psboot makes none).
fn mounted_from(mountinfo: &str, devs: &[u64]) -> Vec<PathBuf> {
    let num = |mm: &str| {
        let (ma, mi) = mm.split_once(':')?;
        Some(libc::makedev(ma.parse().ok()?, mi.parse().ok()?))
    };
    let at = mountinfo.lines().filter_map(|l| {
        let mut f = l.split(' ').skip(2);
        let dev = num(f.next()?)?;
        let at = f.nth(1)?;
        devs.contains(&dev).then(|| PathBuf::from(at))
    });
    at.collect()
}

/// Size in 512-byte sectors.
pub fn sectors(dev: &std::path::Path) -> io::Result<u64> {
    let name = dev.file_name().ok_or_else(|| io::Error::other("no device name"))?;
    let s = fs::read_to_string(PathBuf::from("/sys/class/block").join(name).join("size"))?;
    s.trim().parse().map_err(io::Error::other)
}

#[cfg(test)]
mod tests {
    #[test]
    fn mount_points_of_the_devices_made() {
        let info = "22 1 0:21 / /proc rw - proc proc rw\n\
                    40 1 253:0 / /mnt ro - ext4 /dev/dm-0 ro\n\
                    41 40 8:1 / /mnt/boot ro - vfat /dev/sda1 ro\n\
                    42 1 253:1 /home /run/psboot/x ro - btrfs /dev/dm-1 ro\n\
                    bad line\n";
        let devs = [libc::makedev(253, 1), libc::makedev(253, 0)];
        let at = super::mounted_from(info, &devs);
        assert_eq!(at, ["/mnt", "/run/psboot/x"].map(std::path::PathBuf::from));
    }
}
