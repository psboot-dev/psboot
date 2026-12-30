//! Mounting a root's file system, and how it is mounted.
use super::Kind;
use crate::{bls, modules};
use psboot_blk::probe::{PROBE, fs_in, probe};
use psboot_blk::root::{Disks, Sysfs, members};
use psboot_rt::{MNT_C, log, sys_mount, text};
use std::ffi::{CStr, CString};
use std::fs;
use std::io;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

/// On /mnt; read-only, a journal or log is replayed, unless the system [`hibernated`].
pub fn mount(dev: &Path, flags: libc::c_ulong) -> io::Result<()> {
    mount_as(dev, MNT_C, flags, false)
}

pub fn mount_at(dev: &Path, at: &str, flags: libc::c_ulong) -> io::Result<()> {
    mount_as(dev, &c(at)?, flags, false)
}

/// Read-only as [`mount_at`], but btrfs' top level, whatever its default subvolume.
pub fn mount_top_at(dev: &Path, at: &str) -> io::Result<()> {
    mount_as(dev, &c(at)?, libc::MS_RDONLY, true)
}

/// Read-only on /mnt without replaying a journal or log: looking at every
/// file system must not write to them (a system that hibernated, say). The
/// one that boots is mounted again with mount().
pub fn peek(dev: &Path) -> io::Result<()> {
    peek_as(dev, MNT_C, false, kind(dev))
}

/// `top`: btrfs' top level, whatever its default subvolume.
pub fn peek_at(dev: &Path, at: &str, top: bool) -> io::Result<()> {
    peek_as(dev, &c(at)?, top, kind(dev))
}

/// The directory of its file system mounted on `at`: `/`, or a btrfs subvolume's path from the top level. None
/// when nothing is mounted there.
pub fn fs_root(at: &Path) -> Option<String> {
    fs_root_in(&fs::read_to_string("/proc/self/mountinfo").ok()?, at)
}

/// The btrfs subvolume mounted on `at`, as its path from the top level; none for the top level itself, and for
/// any other file system.
pub fn subvolume(at: &Path) -> Option<String> {
    subvolume_in(&fs::read_to_string("/proc/self/mountinfo").ok()?, at)
}

/// A medium written once, an installer's: no system's root.
const MEDIA: [&str; 1] = ["iso9660"];

/// The file system mounted on `at`, whole or as a btrfs subvolume: its UUID, and that subvolume ([`subvolume`]).
/// None for another file system's directory bound there, for one of [`MEDIA`], and for nothing mounted.
pub fn whole(at: &Path) -> Option<(String, Option<String>)> {
    let info = fs::read_to_string("/proc/self/mountinfo").ok()?;
    let fs = probe(&device_in(&info, at)?).filter(|f| !MEDIA.contains(&f.kind))?;
    Some((fs.uuid, subvolume_in(&info, at)))
}

/// Whether the file system mounted on `at`, or its partition, has the UUID `id`.
pub fn is(at: &Path, id: &str) -> bool {
    let info = fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
    let Some(dev) = device_in(&info, at) else { return false };
    probe(&dev).is_some_and(|f| f.uuid.eq_ignore_ascii_case(id))
        || super::node(&format!("PARTUUID={id}")).is_some_and(|d| d == dev)
}

/// What `read` finds on an ESP, mounted for it, of the disk that the file system mounted on `at` is on: the first that has
/// it.
pub fn on_esp<T>(at: &Path, read: &dyn Fn(&Path) -> Option<T>) -> Option<T> {
    const ESP: &CStr = c"/tmp/psboot-esp";
    let dev = device_in(&fs::read_to_string("/proc/self/mountinfo").ok()?, at)?;
    fs::create_dir_all(text(ESP)).ok()?;
    let found = std::cell::RefCell::new(None);
    Sysfs.colocated(&dev, &|d| {
        if d == dev || peek_as(d, ESP, false, kind(d)).is_err() {
            return false;
        }
        *found.borrow_mut() = read(Path::new(text(ESP)));
        umount(ESP);
        found.borrow().is_some()
    });
    found.into_inner()
}

fn device_in(info: &str, at: &Path) -> Option<PathBuf> {
    let at = at.to_str()?;
    let line = info.lines().rfind(|l| l.split(' ').nth(4) == Some(at))?;
    let mut fs = line.split_once(" - ")?.1.split(' ');
    let (kind, dev) = (fs.next()?, fs.next()?);
    (line.split(' ').nth(3) == Some("/") || kind == BTRFS.name).then(|| dev.into())
}

fn subvolume_in(info: &str, at: &Path) -> Option<String> {
    let at = at.to_str()?;
    let line = info.lines().rfind(|l| l.split(' ').nth(4) == Some(at))?;
    let btrfs = line.split_once(" - ").is_some_and(|(_, fs)| fs.split(' ').next() == Some(BTRFS.name));
    let root = line.split(' ').nth(3).filter(|r| btrfs && *r != "/")?;
    unescaped(root)
}

fn fs_root_in(info: &str, at: &Path) -> Option<String> {
    let at = at.to_str()?;
    let root = info.lines().filter_map(|l| l.split(' ').nth(3).zip(l.split(' ').nth(4))).rfind(|(_, m)| *m == at)?.0;
    unescaped(root)
}

/// A field of mountinfo, whose white space and backslashes are octal: `\040`.
fn unescaped(field: &str) -> Option<String> {
    let mut parts = field.split('\\');
    let mut b = parts.next()?.as_bytes().to_vec();
    for p in parts {
        b.push(u8::from_str_radix(p.get(..3)?, 8).ok()?);
        b.extend(&p.as_bytes()[3..]);
    }
    String::from_utf8(b).ok()
}

/// The file system on `dev`, as [`probe`] names it.
pub(super) fn kind(dev: &Path) -> Option<&'static str> {
    probe(dev).map(|f| f.kind)
}

/// How a file system [`probe`] names is mounted.
#[derive(Clone, Copy)]
struct FsKind {
    /// Its name for mount(2).
    name: &'static str,
    /// The option that keeps it from replaying a journal or log, which writes.
    no_replay: Option<&'static str>,
    /// Subvolumes, of which the one with the entries is mounted (btrfs).
    subvolumes: bool,
}

/// The file systems [`probe`] names that are mounted with more than their name.
const BTRFS: FsKind = FsKind { name: "btrfs", no_replay: Some("rescue=nologreplay"), subvolumes: true };

const FS_KINDS: [(&str, FsKind); 4] = [
    ("ext4", FsKind { name: "ext4", no_replay: Some("noload"), subvolumes: false }),
    ("xfs", FsKind { name: "xfs", no_replay: Some("norecovery"), subvolumes: false }),
    (BTRFS.name, BTRFS),
    ("ntfs", FsKind { name: "ntfs3", no_replay: None, subvolumes: false }),
];

/// What a directory is bound as: its kind does not count.
const BIND: FsKind = FsKind { name: "", no_replay: None, subvolumes: false };

impl FsKind {
    /// How `dev`, of the file system `probed`, is mounted: a directory is bound; a file system that [`probe`]
    /// does not know is not mounted.
    fn of(dev: &Path, probed: Option<&'static str>) -> io::Result<FsKind> {
        if Kind::of(dev) == Kind::Dir {
            return Ok(BIND);
        }
        let Some(name) = probed else {
            psboot_rt::debug!("{}: no file system psboot knows; not mounted", dev.display());
            return Err(io::Error::new(io::ErrorKind::Unsupported, "no file system psboot knows"));
        };
        let plain = FsKind { name, no_replay: None, subvolumes: false };
        Ok(FS_KINDS.iter().find(|(p, _)| *p == name).map_or(plain, |(_, k)| *k))
    }

    /// `top`: btrfs' top level; else the subvolume with the entries, when its default one has none.
    fn subvolume(self, dev: &Path, top: bool) -> Option<String> {
        if !self.subvolumes || Kind::of(dev) == Kind::Dir {
            return None;
        }
        if top { Some("subvolid=5".into()) } else { boot_subvol(dev).map(|s| format!("subvol={s}")) }
    }
}

fn mount_as(dev: &Path, at: &CStr, flags: libc::c_ulong, top: bool) -> io::Result<()> {
    let fs = FsKind::of(dev, kind(dev))?;
    let subvolume = fs.subvolume(dev, top);
    let writes = || flags & libc::MS_RDONLY == 0 || fs.no_replay.is_some() && replays(dev);
    if Kind::of(dev) != Kind::Dir && held(fs.name, || hibernated_before(writes)) {
        if flags & libc::MS_RDONLY == 0 {
            return Err(io::Error::new(io::ErrorKind::ReadOnlyFilesystem, HIBERNATED));
        }
        return peek_raw(dev, at, fs, subvolume.as_deref());
    }
    mount_raw(dev, at, flags, fs, subvolume.as_deref())
}

/// Whether the file system `kind` is left as it is because the system `hibernated`: every one but FAT.
fn held(kind: &str, hibernated: impl FnOnce() -> bool) -> bool {
    !FAT.contains(&kind) && hibernated()
}

const HIBERNATED: &str = "the system hibernated";

/// systemd's EFI variable naming where it hibernated to, a swap file too, until the system resumes.
const HIBERNATE_LOCATION: &str = "HibernateLocation-8cf2644b-4b0b-428f-9387-6d876050dc67";

/// Whether the system hibernated: as systemd's HibernateLocation says, or to a swap partition psboot sees. A swap
/// file without that variable, and swap in LUKS or LVM that is not open, are not seen. Its file systems, which it
/// resumes to as it left them, are then mounted without replaying a journal and not written but for FAT ones. A no is
/// asked again each time: the disk with the swap may come late.
pub fn hibernated() -> bool {
    static TO: OnceLock<PathBuf> = OnceLock::new();
    hibernated_to(&TO, || {
        let var = psboot_rt::efivar::path(HIBERNATE_LOCATION);
        let var = psboot_rt::efivar::there().then_some(var).filter(|v| v.exists());
        var.or_else(|| Sysfs.devices().into_iter().find(|d| psboot_blk::probe::hibernated(d)))
    })
}

/// [`hibernated`], with every disk's swap seen when what is to come `writes`.
fn hibernated_before(writes: impl FnOnce() -> bool) -> bool {
    hibernated() || writes() && modules::every_disk() && hibernated()
}

/// [`hibernated`] as [`mount`] asks it for the file system on `dev`.
pub fn hibernated_for(dev: &Path) -> bool {
    hibernated_before(|| replays(dev))
}

/// Whether mounting the file system on `dev` read-only may write to it: it was not unmounted, as a hibernated
/// system's were not.
fn replays(dev: &Path) -> bool {
    let mut b = vec![0; PROBE];
    let read = fs::File::open(dev).and_then(|f| f.read_exact_at(&mut b, 0));
    read.is_err() || replays_in(&b)
}

/// [`replays`] for the start of a device: ext4's journal and orphans, btrfs' log tree. Other file systems do not say.
fn replays_in(b: &[u8]) -> bool {
    const NEEDS_RECOVERY: u32 = 0x4;
    const ORPHAN_PRESENT: u32 = 0x10000;
    let le = |at: usize| u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]);
    match fs_in(b).map(|f| f.kind) {
        Some("ext4") => {
            let (incompat, ro_compat, last_orphan) = (le(0x460), le(0x464), le(0x4e8));
            incompat & NEEDS_RECOVERY != 0 || ro_compat & ORPHAN_PRESENT != 0 || last_orphan != 0
        }
        Some("btrfs") => (le(0x10060), le(0x10064)) != (0, 0),
        _ => true,
    }
}

/// Whether `to` is known, or `look` finds it now.
fn hibernated_to(to: &OnceLock<PathBuf>, look: impl FnOnce() -> Option<PathBuf>) -> bool {
    if to.get().is_some() {
        return true;
    }
    let Some(found) = look() else { return false };
    log!("the system hibernated ({}): its file systems are left as they are, but for FAT", found.display());
    let _ = to.set(found);
    true
}

/// [`peek_at`] of a device that is probed already: `kind` is its file system.
pub(crate) fn peek_as(dev: &Path, at: &CStr, top: bool, kind: Option<&'static str>) -> io::Result<()> {
    let fs = FsKind::of(dev, kind)?;
    peek_raw(dev, at, fs, fs.subvolume(dev, top).as_deref())
}

/// [`peek_as`] of the btrfs subvolume with the id `id`.
pub(super) fn peek_subvolid(dev: &Path, at: &CStr, id: &str, kind: Option<&'static str>) -> io::Result<()> {
    let fs = FsKind::of(dev, kind)?;
    peek_raw(dev, at, fs, fs.subvolumes.then(|| format!("subvolid={id}")).as_deref())
}

/// Read-only without replaying a journal or log. A file system that does not mount so is not mounted: a replay
/// writes to the disk.
fn peek_raw(dev: &Path, at: &CStr, fs: FsKind, data: Option<&str>) -> io::Result<()> {
    if Kind::of(dev) == Kind::Dir {
        return mount_raw(dev, at, libc::MS_RDONLY, BIND, None);
    }
    let Some(keep) = fs.no_replay else { return mount_raw(dev, at, libc::MS_RDONLY, fs, data) };
    let with = data.map_or_else(|| keep.to_string(), |d| format!("{keep},{d}"));
    mount_raw(dev, at, libc::MS_RDONLY, fs, Some(&with))
        .inspect_err(|e| log!("{}: does not mount with {keep} ({e}); left out", dev.display()))
}

/// mount(2) of the device `dev`, or a bind mount of the directory, which takes its flags only when it is remounted.
fn mount_raw(dev: &Path, at: &CStr, flags: libc::c_ulong, fs: FsKind, data: Option<&str>) -> io::Result<()> {
    let node = c(dev.to_str().ok_or_else(|| io::Error::other("a name that is not text"))?)?;
    if Kind::of(dev) == Kind::Dir {
        sys_mount(Some(&node), at, None, libc::MS_BIND, None)?;
        let flags = libc::MS_BIND | libc::MS_REMOUNT | flags | KEPT;
        return sys_mount(None, at, None, flags, None).inspect_err(|_| umount(at));
    }
    let members = if fs.subvolumes { members(&Sysfs, dev) } else { vec![] };
    let data: Vec<&str> = data.into_iter().chain(members.iter().map(String::as_str)).collect();
    let (kind, data) = (c(fs.name)?, (!data.is_empty()).then(|| c(&data.join(","))).transpose()?);
    sys_mount(Some(&node), at, Some(&kind), flags | KEPT, data.as_deref())
}

/// Mounts the file system `kind` from `src` on `at` read-only, with nothing on it run ([`KEPT`]). A [`bls::Layout`]
/// uses it to mount an entry's tree.
pub fn mount_ro(src: &str, at: &CStr, kind: &CStr, data: Option<&str>) -> io::Result<()> {
    let data = data.map(c).transpose()?;
    sys_mount(Some(&c(src)?), at, Some(kind), libc::MS_RDONLY | KEPT, data.as_deref())
}

/// On every file system of a disk: nothing on it is run, and its device nodes are not psboot's.
const KEPT: libc::c_ulong = libc::MS_NODEV | libc::MS_NOSUID | libc::MS_NOEXEC;

/// An entry's options are a disk's text: a NUL in them is an error, not psboot's end.
fn c(s: &str) -> io::Result<CString> {
    CString::new(s).map_err(io::Error::other)
}

/// Where [`boot_subvol`] looks.
const TOP: &CStr = c"/tmp/psboot-top";

/// What [`boot_subvol`] found on each node, for the file system with that UUID.
type Subvols = Vec<(PathBuf, String, Option<String>)>;

/// The btrfs subvolume on `dev` that has the entries when its default one has none: the first below the
/// top level that does, by name, found once for the file system on that node; when none has, and the default one
/// boots nothing without them either ([`bls::Mounted::unlisted`]), the first that does. Its entries may name their
/// files from the top level ([`crate::fslayout`]).
fn boot_subvol(dev: &Path) -> Option<String> {
    static SEEN: Mutex<Subvols> = Mutex::new(Vec::new());
    let uuid = probe(dev).map(|f| f.uuid).unwrap_or_default();
    seen_or(&SEEN, dev, &uuid, || look_for_subvol(dev, &uuid))
}

/// What `seen` has of `dev`, else what `look` finds, kept unless it could not look (None): a file system on several
/// disks mounts only once all are there.
fn seen_or(
    seen: &Mutex<Subvols>,
    dev: &Path,
    uuid: &str,
    look: impl FnOnce() -> Option<Option<String>>,
) -> Option<String> {
    if let Some((_, _, s)) = seen.lock().unwrap().iter().find(|(d, u, _)| d == dev && u == uuid) {
        return s.clone();
    }
    let found = look()?;
    seen.lock().unwrap().push((dev.into(), uuid.into(), found.clone()));
    found
}

/// [`boot_subvol`] of the file system `uuid`; None when it does not mount.
fn look_for_subvol(dev: &Path, uuid: &str) -> Option<Option<String>> {
    let at = Path::new(text(TOP));
    let peek = |data| fs::create_dir_all(at).is_ok() && peek_raw(dev, TOP, BTRFS, data).is_ok();
    if !peek(None) {
        return None;
    }
    let (listed, any) = (bls::Mounted(at).found(), !bls::Mounted(at).entries().is_empty());
    umount(TOP);
    if listed {
        return Some(None);
    }
    if !peek(Some("subvolid=5")) {
        return None;
    }
    let unlisted = |r: bls::Mounted, name: &str| !r.unlisted(uuid, Some(name)).is_empty();
    let mut found = subvol_with(at, &|r, _| r.found());
    if found.is_none() && !any {
        found = subvol_with(at, &unlisted);
    }
    umount(TOP);
    if let Some(s) = &found {
        log!("{}: entries in the btrfs subvolume {s}", dev.display());
    }
    Some(found)
}

/// The first subvolume right below `top`, by name, that `boots`.
fn subvol_with(top: &Path, boots: &dyn Fn(bls::Mounted, &str) -> bool) -> Option<String> {
    use std::os::unix::fs::MetadataExt;
    // A subvolume's own directory is inode 256 (BTRFS_FIRST_FREE_OBJECTID).
    let mut subs: Vec<_> = fs::read_dir(top)
        .ok()?
        .flatten()
        .filter(|e| fs::symlink_metadata(e.path()).is_ok_and(|m| m.is_dir() && m.ino() == 256))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| !n.contains(','))
        .collect();
    subs.sort();
    subs.into_iter().find(|n| boots(bls::Mounted(&top.join(n)), n))
}

/// `file` as a read-only block device, /dev/loopN, that goes once nothing has it open or mounted: to keep until
/// mounted.
pub fn loop_device(file: &Path) -> io::Result<(PathBuf, fs::File)> {
    use std::os::fd::AsRawFd;
    const SET_FD: libc::Ioctl = 0x4c00;
    const CLR_FD: libc::Ioctl = 0x4c01;
    const SET_STATUS64: libc::Ioctl = 0x4c04;
    const GET_FREE: libc::Ioctl = 0x4c82;
    if !Path::new("/dev/loop-control").exists() {
        crate::modules::modprobe(&["loop"]);
    }
    let ctl = fs::File::open("/dev/loop-control")?;
    let n = unsafe { libc::ioctl(ctl.as_raw_fd(), GET_FREE) };
    if n < 0 {
        return Err(io::Error::last_os_error());
    }
    let dev = PathBuf::from(format!("/dev/loop{n}"));
    // devtmpfs makes its node.
    let mut l = fs::File::open(&dev);
    for _ in 0..50 {
        if l.is_ok() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        l = fs::File::open(&dev);
    }
    let (l, f) = (l?, fs::File::open(file)?);
    if unsafe { libc::ioctl(l.as_raw_fd(), SET_FD, f.as_raw_fd()) } < 0 {
        return Err(io::Error::last_os_error());
    }
    // struct loop_info64, its lo_flags LO_FLAGS_AUTOCLEAR.
    let mut info = [0u8; 232];
    info[52..56].copy_from_slice(&4u32.to_ne_bytes());
    if unsafe { libc::ioctl(l.as_raw_fd(), SET_STATUS64, info.as_ptr()) } < 0 {
        let e = io::Error::last_os_error();
        unsafe { libc::ioctl(l.as_raw_fd(), CLR_FD) };
        return Err(e);
    }
    Ok((dev, l))
}

/// Unmounts what is on `at`. A program another thread starts has a copy of psboot's open files until it runs
/// (modprobe, as devices come), and with them the mount: still busy then, it is detached, to go once they close.
/// Left there, it would refuse the next mount of the same file system on `at` (EBUSY).
pub fn umount(at: &CStr) {
    if unsafe { libc::umount(at.as_ptr()) } != 0 && io::Error::last_os_error().raw_os_error() == Some(libc::EBUSY) {
        psboot_rt::debug!("{}: busy; detached", at.to_string_lossy());
        unsafe { libc::umount2(at.as_ptr(), libc::MNT_DETACH) };
    }
}

/// Read-write, unless [`unwritable`].
pub fn remount_rw_at(at: &CStr) -> bool {
    if let Some(why) = unwritable(at) {
        log!("{} stays read-only: {why}", at.to_string_lossy());
        return false;
    }
    sys_mount(None, at, None, libc::MS_REMOUNT | KEPT, None).is_ok()
}

/// Why the file system on `at` is not to be made writable.
pub fn unwritable(at: &CStr) -> Option<&'static str> {
    let info = fs::read_to_string("/proc/self/mountinfo").ok()?;
    unwritable_in(&info, at.to_str().ok()?, || hibernated_before(|| true))
}

const FAT: [&str; 2] = ["vfat", "msdos"];

/// [`unwritable`] in `info`, mountinfo: one not FAT when the system `hibernated`, and one mounted without
/// replaying its journal, which ext4 would then write without.
fn unwritable_in(info: &str, at: &str, hibernated: impl FnOnce() -> bool) -> Option<&'static str> {
    let line = info.lines().rfind(|l| l.split(' ').nth(4) == Some(at))?;
    let mut fs = line.split_once(" - ")?.1.split(' ');
    let (kind, options) = (fs.next()?, fs.nth(1)?);
    if held(kind, hibernated) {
        return Some(HIBERNATED);
    }
    let rescue = |o: &str| o.strip_prefix("rescue=").is_some_and(|r| r.split(':').any(|r| r == "nologreplay"));
    let replayed = !options.split(',').any(|o| o == "noload" || o == "norecovery" || rescue(o));
    (!replayed).then_some("it is mounted without replaying its journal")
}

/// The bytes free on the file system of `dir`.
pub fn free(dir: &Path) -> io::Result<u64> {
    let c = c(&dir.to_string_lossy())?;
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    match unsafe { libc::statvfs(c.as_ptr(), &mut s) } {
        0 => Ok(s.f_bavail as u64 * s.f_frsize as u64),
        _ => Err(io::Error::last_os_error()),
    }
}

/// Back to read-only, what was written on its disk.
pub fn remount_ro_at(at: &CStr) -> bool {
    sys_mount(None, at, None, libc::MS_REMOUNT | libc::MS_RDONLY | KEPT, None).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use psboot_formats::bls::{loader_id, options};

    #[test]
    fn the_subvolume_mounted() {
        let info = "22 1 0:21 / /sys rw - sysfs sysfs rw\n40 1 0:33 /@ /mnt ro - btrfs /dev/vda2 ro\n";
        assert_eq!(fs_root_in(info, Path::new("/mnt")).as_deref(), Some("/@"));
        assert_eq!(fs_root_in(info, Path::new("/sys")).as_deref(), Some("/"));
        assert_eq!(fs_root_in(info, Path::new("/run")), None);
        let named = |r: &str| fs_root_in(&format!("41 1 0:33 {r} /mnt ro - btrfs x ro\n"), Path::new("/mnt"));
        assert_eq!(named("/a\\040b\\134\\011é").as_deref(), Some("/a b\\\té"));
        assert_eq!([named("/a\\04"), named("/a\\999")], [None, None]);
        assert_eq!(subvolume_in(info, Path::new("/mnt")).as_deref(), Some("/@"));
        let spaced = "41 1 0:33 /my\\040root /mnt ro - btrfs x ro\n";
        assert_eq!(subvolume_in(spaced, Path::new("/mnt")).as_deref(), Some("/my root"));
        // The top level, another file system's directory (a bind mount), nothing mounted.
        let other = "40 1 0:33 / /mnt ro - btrfs /dev/vda2 ro\n41 1 8:1 /dir /srv ro - ext4 /dev/sda1 ro\n";
        let none = [("/mnt", other), ("/srv", other), ("/run", info), ("/sys", info)];
        assert!(none.iter().all(|(at, info)| subvolume_in(info, Path::new(at)).is_none()));
        // The device of a file system mounted whole, or as a btrfs subvolume; not of a bound directory.
        let dev = |at, info| device_in(info, Path::new(at));
        assert_eq!([dev("/mnt", info), dev("/mnt", other)], [Some("/dev/vda2".into()), Some("/dev/vda2".into())]);
        assert_eq!([dev("/srv", other), dev("/run", info)], [None, None]);
    }

    #[test]
    fn hibernated_to_a_swap_that_comes_late() {
        let to = OnceLock::new();
        assert!(!hibernated_to(&to, || None));
        assert!(hibernated_to(&to, || Some("/dev/sdb2".into())));
        assert!(hibernated_to(&to, || None), "a yes stays");
    }

    #[test]
    fn a_subvolume_looked_for_until_its_disks_are_there() {
        let (seen, dev) = (Mutex::new(vec![]), Path::new("/dev/sda2"));
        assert_eq!(seen_or(&seen, dev, "a", || None), None);
        assert_eq!(seen_or(&seen, dev, "a", || Some(Some("@".into()))).as_deref(), Some("@"));
        assert_eq!(seen_or(&seen, dev, "a", || panic!("looked again")).as_deref(), Some("@"));
        // Another file system on that node; that none has entries is an answer too.
        assert_eq!(seen_or(&seen, dev, "b", || Some(None)), None);
        assert_eq!(seen_or(&seen, dev, "b", || panic!("looked again")), None);
    }

    #[test]
    fn a_mount_that_writes() {
        let with = |set: &[(usize, &[u8])]| {
            let mut b = vec![0; PROBE];
            set.iter().for_each(|(at, v)| b[*at..][..v.len()].copy_from_slice(v));
            replays_in(&b)
        };
        // Magic, inodes; then has_journal and extents, metadata_csum, as every ext4 has them.
        let ext4: [(usize, &[u8]); 4] = [(0x438, &[0x53, 0xef]), (0x400, &[1]), (0x460, &[0x40]), (0x464, &[0, 4])];
        assert!(!with(&ext4));
        for dirty in [(0x460, &[0x44][..]), (0x464, &[0, 4, 1]), (0x4e8, &[12])] {
            assert!(with(&[&ext4[..], &[dirty]].concat()), "{dirty:x?}");
        }
        let btrfs = (0x10040, &b"_BHRfS_M"[..]);
        assert!(!with(&[btrfs]) && with(&[btrfs, (0x10062, &[1])]));
        assert!(with(&[(0, b"XFSB")]) && with(&[]));
    }

    /// Mountinfo as Linux shows the options: ext4's noload as norecovery, btrfs' as rescue=.
    #[test]
    fn written_only_replayed_and_fat_when_hibernated() {
        let line = |kind, options| format!("40 1 8:2 / /mnt ro,nodev - {kind} /dev/sda2 {options}\n");
        let why = |kind, options, hibernated| unwritable_in(&line(kind, options), "/mnt", || hibernated);
        for kind in ["ext4", "xfs", "btrfs", "exfat", "ntfs3", "f2fs"] {
            assert_eq!(why(kind, "ro,relatime", false), None);
            assert_eq!(why(kind, "ro,relatime", true), Some(HIBERNATED));
        }
        assert_eq!(why("vfat", "ro,fmask=0022,codepage=437", true), None);
        let not_replayed = Some("it is mounted without replaying its journal");
        for options in [
            "ro,norecovery",
            "ro,noload",
            "ro,space_cache=v2,rescue=nologreplay",
            "ro,rescue=usebackuproot:nologreplay",
        ] {
            assert_eq!(why("ext4", options, false), not_replayed, "{options}");
        }
        assert_eq!(why("btrfs", "ro,rescue=usebackuproot", false), None);
        assert_eq!(unwritable_in(&line("ext4", "ro"), "/srv", || true), None);
    }

    #[test]
    fn what_is_mounted_as_what() {
        let f = std::env::temp_dir().join(format!("psboot-kinds-{}", std::process::id()));
        fs::write(&f, "").unwrap();
        let name = |k| FsKind::of(&f, k).map(|k| k.name);
        // Every kind probe() names, as mount(2) takes it.
        let kinds = ["ext4", "btrfs", "xfs", "exfat", "ntfs", "iso9660", "vfat"];
        let names = kinds.map(|k| name(Some(k)).unwrap());
        assert_eq!(names, ["ext4", "btrfs", "xfs", "exfat", "ntfs3", "iso9660", "vfat"]);
        assert_eq!(name(None).unwrap_err().kind(), io::ErrorKind::Unsupported, "not ext4");
        fs::remove_file(&f).unwrap();
        assert!(FsKind::of(&std::env::temp_dir(), None).is_ok(), "a directory is bound");
    }

    #[test]
    #[ignore = "needs root and losetup"]
    fn peeked_read_only_then_mounted() {
        let sh = |c: &str| {
            let o = std::process::Command::new("sh").arg("-c").arg(c).output().unwrap();
            assert!(o.status.success(), "{c}: {}", String::from_utf8_lossy(&o.stderr));
            String::from_utf8_lossy(&o.stdout).trim().to_string()
        };
        let d = std::env::temp_dir().join(format!("psboot-peek-{}", std::process::id()));
        let (tree, img, at) = (d.join("tree"), d.join("img"), d.join("at"));
        fs::create_dir_all(tree.join("loader/entries")).unwrap();
        fs::create_dir_all(&at).unwrap();
        fs::write(tree.join("loader/entries/a.conf"), "linux /k\n").unwrap();
        sh(&format!("mke2fs -q -F -t ext4 -d {} {} 8M", tree.display(), img.display()));
        let dev = PathBuf::from(sh(&format!("losetup -f --show {}", img.display())));
        let at_c = c(at.to_str().unwrap()).unwrap();
        for (dir, top) in [(&dev, false), (&tree, true)] {
            peek_at(dir, at.to_str().unwrap(), top).unwrap();
            assert!(bls::Mounted(&at).found());
            // A directory too is bound read-only.
            assert_eq!(fs::write(at.join("x"), "").unwrap_err().raw_os_error(), Some(libc::EROFS), "{top}");
            umount(&at_c);
        }
        for dir in [&dev, &tree] {
            mount_at(dir, at.to_str().unwrap(), libc::MS_RDONLY).unwrap();
            assert_eq!(fs::write(at.join("x"), "").unwrap_err().raw_os_error(), Some(libc::EROFS));
            umount(&at_c);
            mount_at(dir, at.to_str().unwrap(), 0).unwrap();
            let info = fs::read_to_string("/proc/self/mountinfo").unwrap();
            let line = info.lines().rfind(|l| l.split(' ').nth(4) == at.to_str()).unwrap();
            assert!(line.contains("nosuid,nodev,noexec"), "{line}");
            fs::write(at.join("x"), "").unwrap();
            umount(&at_c);
        }
        // A file still open there, as in a program a thread is starting: the file system goes from `at` all the
        // same, and comes there again.
        peek_at(&dev, at.to_str().unwrap(), false).unwrap();
        let open = fs::File::open(at.join("loader/entries/a.conf")).unwrap();
        umount(&at_c);
        peek_at(&dev, at.to_str().unwrap(), false).unwrap();
        umount(&at_c);
        drop(open);
        assert!(fs_root(&at).is_none(), "nothing left on it");
        sh(&format!("losetup -d {}", dev.display()));
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    #[ignore = "needs root and losetup"]
    fn a_btrfs_on_two_devices() {
        let sh = |c: &str| {
            let o = std::process::Command::new("sh").arg("-ec").arg(c).output().unwrap();
            assert!(o.status.success(), "{c}: {}", String::from_utf8_lossy(&o.stderr));
            String::from_utf8_lossy(&o.stdout).trim().to_string()
        };
        let d = std::env::temp_dir().join(format!("psboot-two-{}", std::process::id()));
        let at = d.join("at");
        fs::create_dir_all(&at).unwrap();
        let devs = ["a", "b"].map(|n| {
            let img = d.join(n);
            fs::File::create(&img).unwrap().set_len(256 << 20).unwrap();
            sh(&format!("losetup -f --show {}", img.display()))
        });
        let (a, b, dir) = (&devs[0], &devs[1], at.display());
        sh(&format!("mkfs.btrfs -q {a} {b}; mount -o device={b} {a} {dir}; mkdir -p {dir}/loader/entries"));
        sh(&format!("echo 'linux /k' > {dir}/loader/entries/a.conf; umount {dir}; btrfs device scan --forget"));
        for dev in &devs {
            peek_at(Path::new(dev), at.to_str().unwrap(), false).unwrap();
            assert!(bls::Mounted(&at).found());
            umount(&c(at.to_str().unwrap()).unwrap());
            sh("btrfs device scan --forget");
        }
        sh(&format!("losetup -d {a} {b}"));
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    #[ignore = "needs root and losetup"]
    fn a_root_without_entries() {
        let sh = |c: &str| {
            let o = std::process::Command::new("sh").arg("-c").arg(c).output().unwrap();
            assert!(o.status.success(), "{c}: {}", String::from_utf8_lossy(&o.stderr));
            String::from_utf8_lossy(&o.stdout).trim().to_string()
        };
        let d = std::env::temp_dir().join(format!("psboot-unlisted-root-{}", std::process::id()));
        let (tree, img, at) = (d.join("tree"), d.join("img"), d.join("at"));
        fs::create_dir_all(tree.join("boot")).unwrap();
        fs::create_dir_all(&at).unwrap();
        fs::write(tree.join("boot/vmlinuz-6.1"), "K").unwrap();
        fs::write(tree.join("boot/initrd.img-6.1"), "I").unwrap();
        let uuid = "01234567-89ab-cdef-0123-456789abcdef";
        sh(&format!("mke2fs -q -F -t ext4 -U {uuid} -d {} {} 8M", tree.display(), img.display()));
        let dev = PathBuf::from(sh(&format!("losetup -f --show {}", img.display())));
        let at_c = c(at.to_str().unwrap()).unwrap();
        // The file system itself boots its kernel as its root; its tree bound somewhere is no root to name.
        for (from, want) in [(&dev, vec![format!("root=UUID={uuid}"), "ro".to_string()]), (&tree, vec![])] {
            peek_at(from, at.to_str().unwrap(), false).unwrap();
            let list = bls::Mounted(&at).entries();
            assert!(!bls::Mounted(&at).found());
            assert_eq!(list.iter().flat_map(|(_, e)| options(e)).collect::<Vec<_>>(), want);
            assert!(list.iter().all(|(c, e)| loader_id(c, e) == "auto-linux-vmlinuz-6.1"));
            umount(&at_c);
        }
        sh(&format!("losetup -d {}", dev.display()));
        fs::remove_dir_all(d).unwrap();
    }
}
