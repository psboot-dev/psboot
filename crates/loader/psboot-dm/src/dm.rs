//! Device mapper: read-only devices from a table, as dmsetup makes them.
use psboot_rt::{mapped, wipe};
use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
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

/// What the UUID of a device psboot made starts with, its name after it: a psboot started again finds by it what the
/// one before made.
const MADE: &str = "psboot-";
/// The most bytes the kernel takes of a name and of a UUID.
const NAME_MAX: usize = 127;
const UUID_MAX: usize = 128;
/// A device just unmounted may be held a moment (udev reads it): REMOVE is tried again so often, this far apart.
const REMOVE_TRIES: u32 = 10;
const REMOVE_WAIT: Duration = Duration::from_millis(100);

pub struct Target {
    pub start: u64,
    pub len: u64,
    pub kind: &'static str,
    pub params: String,
}

/// The ioctl `nr` on the device `name`; what the kernel answers in struct dm_ioctl. `uuid` is for CREATE alone: the
/// others take a name or a UUID, not both. The buffer, which holds the targets' tables, is made as big as it needs to
/// be first and wiped after.
fn ioctl(ctl: &File, nr: u64, name: &str, uuid: &str, flags: u32, targets: &[Target]) -> io::Result<Vec<u8>> {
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
    b[176..176 + uuid.len()].copy_from_slice(uuid.as_bytes());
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
    make(name, targets)
}

/// [`create`] of a name that is known to be free; the kernel refuses another.
pub(crate) fn make(name: &str, targets: &[Target]) -> io::Result<PathBuf> {
    let uuid = format!("{MADE}{name}");
    if name.len() > NAME_MAX || uuid.len() > UUID_MAX {
        return Err(io::Error::other(format!("{name}: name too long")));
    }
    if !Path::new(CONTROL).exists() {
        // Its node is devtmpfs's, there once the module is.
        Command::new("modprobe").args(["-q", "dm-mod"]).stderr(Stdio::null()).status().ok();
    }
    let ctl = OpenOptions::new().read(true).write(true).open(CONTROL)?;
    ioctl(&ctl, CREATE, name, &uuid, READONLY, &[])?;
    let made = ioctl(&ctl, LOAD, name, "", READONLY | SECURE_DATA, targets);
    let b = made.and_then(|_| ioctl(&ctl, RESUME, name, "", 0, &[])).inspect_err(|_| {
        let _ = ioctl(&ctl, REMOVE, name, "", 0, &[]);
    })?;
    let dev = u64::from_ne_bytes(b[40..48].try_into().unwrap());
    let uevent = fs::read_to_string(format!("/sys/dev/block/{}:{}/uevent", libc::major(dev), libc::minor(dev)))?;
    let node = uevent.lines().find_map(|l| l.strip_prefix("DEVNAME=")).ok_or_else(|| io::Error::other("no DEVNAME"))?;
    Ok(PathBuf::from("/dev").join(node))
}

/// Removes the device `name`. A dm-crypt device's key goes with it.
pub fn remove(name: &str) -> io::Result<()> {
    let ctl = OpenOptions::new().read(true).write(true).open(CONTROL)?;
    let mut tries = REMOVE_TRIES;
    loop {
        match ioctl(&ctl, REMOVE, name, "", 0, &[]) {
            Err(e) if e.raw_os_error() == Some(libc::EBUSY) && tries > 1 => tries -= 1,
            r => return r.map(drop),
        }
        sleep(REMOVE_WAIT);
    }
}

/// Gives the device `m` a table of errors in place of its own, which goes with the key in it, as `dmsetup remove
/// --force` does: what still holds the device does not hold that.
fn empty(m: &Made) -> io::Result<()> {
    let ctl = OpenOptions::new().read(true).write(true).open("/dev/mapper/control")?;
    let errors = Target { start: 0, len: sectors(Path::new(&m.node))?, kind: "error", params: String::new() };
    ioctl(&ctl, LOAD, &m.name, "", READONLY, &[errors])?;
    ioctl(&ctl, RESUME, &m.name, "", 0, &[]).map(drop)
}

/// A device psboot made.
#[derive(Debug, PartialEq)]
pub(crate) struct Made {
    /// Its name in sysfs.
    node: String,
    pub(crate) name: String,
    dev: u64,
}

/// The devices psboot made, this process or an earlier one, each before those it is on (a logical volume before its
/// LUKS volume).
pub(crate) fn made() -> Vec<Made> {
    made_in(Path::new("/sys/class/block"))
}

fn made_in(sys: &Path) -> Vec<Made> {
    let one = |node: String| {
        let text = |f: &str| fs::read_to_string(sys.join(&node).join(f)).ok().map(|s| s.trim().to_string());
        text("dm/uuid")?.strip_prefix(MADE)?;
        Some(Made { name: text("dm/name")?, dev: number(&text("dev")?)?, node })
    };
    let nodes = fs::read_dir(sys).into_iter().flatten().flatten();
    let mut left: Vec<Made> = nodes.filter_map(|e| one(e.file_name().to_string_lossy().into_owned())).collect();
    left.sort_by(|a, b| a.node.cmp(&b.node));
    let mut all = vec![];
    while !left.is_empty() {
        let under = |a: &Made, b: &Made| sys.join(&b.node).join("slaves").join(&a.node).exists();
        let top = left.iter().position(|a| !left.iter().any(|b| under(a, b)));
        all.push(left.remove(top.unwrap_or(0)));
    }
    all
}

/// A device number as sysfs and mountinfo write one, `major:minor`.
fn number(mm: &str) -> Option<u64> {
    let (major, minor) = mm.split_once(':')?;
    Some(libc::makedev(major.parse().ok()?, minor.parse().ok()?))
}

/// Removes every device psboot made ([`made`]), after unmounting what is mounted from them; what could not be
/// unmounted or removed, said each. A device that is held loses its table at least ([`empty`]).
pub fn remove_made() -> Vec<String> {
    remove_but(&[], true)
}

/// [`remove_made`] but for the devices `keep`, by their names in sysfs; one that is held stays as it is unless `force`.
pub(crate) fn remove_but(keep: &[String], force: bool) -> Vec<String> {
    let made: Vec<Made> = made().into_iter().filter(|m| !keep.contains(&m.node)).collect();
    let devs: Vec<u64> = made.iter().map(|m| m.dev).collect();
    let mut failed = vec![];
    let mounts = fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
    for at in mounted_from(&mounts, &devs).iter().rev() {
        let c = std::ffi::CString::new(at.as_os_str().as_encoded_bytes()).unwrap_or_default();
        if unsafe { libc::umount(c.as_ptr()) } != 0 {
            failed.push(format!("{}: {}", at.display(), io::Error::last_os_error()));
        }
    }
    for m in &made {
        let Err(e) = remove(&m.name) else { continue };
        let table = match force.then(|| empty(m)) {
            None => String::new(),
            Some(Ok(())) => ", without its table".into(),
            Some(Err(e)) => format!(", with its table ({e})"),
        };
        failed.push(format!("{}{table}: {e}", m.name));
    }
    failed
}

/// The mount points in `mountinfo` (/proc/self/mountinfo's lines) of the devices numbered `devs`, in its order, as
/// it writes them (a space in one as \040: psboot makes none).
fn mounted_from(mountinfo: &str, devs: &[u64]) -> Vec<PathBuf> {
    let at = mountinfo.lines().filter_map(|l| {
        let mut f = l.split(' ').skip(2);
        let dev = number(f.next()?)?;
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
    use super::*;

    /// Two logical volumes on a LUKS volume with a number after theirs, and a device that is not psboot's.
    #[test]
    fn what_psboot_made_from_the_top_down() {
        let sys = std::env::temp_dir().join(format!("psboot-dm-made-{}", std::process::id()));
        for (node, name, uuid, under) in [
            ("dm-0", "vg-root", "psboot-vg-root", "dm-2"),
            ("dm-1", "other", "LVM-other", "sdb1"),
            ("dm-2", "luks-x", "psboot-luks-x", "sda2"),
            ("dm-3", "vg-home", "psboot-vg-home", "dm-2"),
        ] {
            let dir = sys.join(node);
            fs::create_dir_all(dir.join("dm")).unwrap();
            fs::create_dir_all(dir.join("slaves").join(under)).unwrap();
            fs::write(dir.join("dm/name"), format!("{name}\n")).unwrap();
            fs::write(dir.join("dm/uuid"), format!("{uuid}\n")).unwrap();
            fs::write(dir.join("dev"), format!("253:{}\n", &node[3..])).unwrap();
        }
        fs::create_dir_all(sys.join("sda2")).unwrap();
        let made = made_in(&sys);
        let made: Vec<_> = made.iter().map(|m| (m.name.as_str(), m.dev)).collect();
        let dev = |minor| libc::makedev(253, minor);
        assert_eq!(made, [("vg-root", dev(0)), ("vg-home", dev(3)), ("luks-x", dev(2))]);
        assert!(made_in(Path::new("/nonexistent")).is_empty());
        fs::remove_dir_all(sys).unwrap();
    }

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
