//! The passphrases that opened volumes, handed on to an entry's initrd.
use super::{NAME, Secret};
use crate::dm;
use psboot_blk::root::beneath;
use psboot_luks::{archive, named};
use psboot_rt::remove_wiped;
use std::fs::{self, File};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, Once};

/// A passphrase that opened a volume, with the volume's name and UUID and the device it is open as (its name in sysfs).
pub(super) struct Key {
    pub(super) name: String,
    pub(super) uuid: String,
    pub(super) mapped: String,
    pub(super) pass: Secret,
    pub(super) salt: Secret,
}

pub(super) static KEYS: Mutex<Vec<Key>> = Mutex::new(vec![]);

/// The initrd [`with_keys`] makes when it adds passphrases.
pub const KEYED: &str = "/tmp/psboot-initrd";

/// Whether something of a volume psboot opened is still there: its passphrase, the volume itself, whose key the kernel
/// has, or the initrd [`KEYED`]. The last two may be of a psboot that ran before this one, whose boot failed.
pub fn kept() -> bool {
    !KEYS.lock().unwrap_or_else(|e| e.into_inner()).is_empty()
        || fs::symlink_metadata(KEYED).is_ok()
        || dm::made().iter().any(|m| m.name.starts_with(NAME))
}

/// Keeps `k` until [`forget`], or until psboot ends, however it does: a process' memory is not wiped with it.
pub(super) fn keep(k: Key) {
    extern "C" fn at_exit() {
        // Not waited for: a thread that has the lock may not run any more.
        if let Ok(mut keys) = KEYS.try_lock() {
            keys.clear();
        }
    }
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        unsafe { libc::atexit(at_exit) };
    });
    KEYS.lock().unwrap_or_else(|e| e.into_inner()).push(k);
}

/// The passphrases go, wiped, and the initrd that had them ([`KEYED`]).
pub fn forget() -> io::Result<()> {
    KEYS.lock().unwrap_or_else(|e| e.into_inner()).clear();
    remove_wiped(Path::new(KEYED))
}

/// How deep a device mapper stack is looked into.
const DEEP: usize = 8;

/// Whether all of `dev` is on the devices `volumes`: it is one, or each device it is on is so.
fn all_on(dev: &str, volumes: &[&str], sys: &Path, deep: usize) -> bool {
    if volumes.contains(&dev) {
        return true;
    }
    let under = fs::read_dir(sys.join(dev).join("slaves")).into_iter().flatten().flatten();
    let under: Vec<String> = under.map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    deep > 0 && !under.is_empty() && under.iter().all(|d| all_on(d, volumes, sys, deep - 1))
}

/// Whether the file system on `dev` gets the passphrase of the volume `k`, one of the open ones `keys`: it is on `k`,
/// and all of it on volumes that passphrase opened. A device made in part of another drive's is not.
fn gets(k: &Key, keys: &[Key], dev: &str, sys: &Path) -> bool {
    let same: Vec<&str> = keys.iter().filter(|o| o.pass[..] == k.pass[..]).map(|o| o.mapped.as_str()).collect();
    beneath(dev, sys).contains(&k.mapped) && all_on(dev, &same, sys, DEEP)
}

/// The initrd with the passphrases of the volumes that hold the file system on `dev` (the entry's root) added as
/// [`archive`] has them, by the names the entry's kernel arguments `args` give the volumes ([`named`]); the same when
/// there are none. An entry from elsewhere (another file system on the disk, another disk, the network) gets none. For
/// one that gets some, the volumes psboot opened that it is not on close, and psboot forgets every passphrase.
pub fn with_keys(initrd: &Path, dev: &Path, args: &[String]) -> io::Result<PathBuf> {
    let sys = Path::new("/sys/class/block");
    let on = fs::canonicalize(dev).ok().and_then(|d| Some(d.file_name()?.to_string_lossy().into_owned()));
    let Some(on) = on else { return Ok(initrd.into()) };
    let mut kept = KEYS.lock().unwrap();
    let keys: Vec<_> = kept.iter().filter(|k| gets(k, &kept, &on, sys)).collect();
    if keys.is_empty() {
        return Ok(initrd.into());
    }
    let of = |k: &Key| named(args.iter().map(String::as_str), &k.uuid, &k.name).to_string();
    let names: Vec<String> = keys.iter().map(|k| of(k)).collect();
    let files: Vec<_> = names.iter().zip(&keys).map(|(n, k)| (&n[..], &k.pass, &k.salt)).collect();
    // It grows, which leaves a passphrase where it was.
    let _wiping = psboot_rt::Wiping::on();
    let archive = archive(&files).ok_or_else(|| io::Error::other("passphrases that no initrd holds"))?;
    // A file of psboot's alone: one there before, a link say, is replaced.
    let out = PathBuf::from(KEYED);
    fs::create_dir_all("/tmp")?;
    remove_wiped(&out)?;
    let mut o = File::options().write(true).create_new(true).mode(0o600).open(&out)?;
    let len = io::copy(&mut File::open(initrd)?, &mut o)?;
    // An archive starts at a multiple of 4.
    o.write_all(&[0; 3][..(len.next_multiple_of(4) - len) as usize])?;
    o.write_all(&archive)?;
    kept.clear();
    // Not by force: a btrfs root may be on another of them too, and its kernel is not read yet.
    for e in dm::remove_but(&beneath(&on, sys), false) {
        psboot_rt::log!("{e}: stays");
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// LVM in LUKS on sda2, /boot on sda1: the passphrase goes to the roots in the volume only.
    #[test]
    fn a_passphrase_goes_to_its_volume_s_roots() {
        let sys = std::env::temp_dir().join(format!("psboot-luks-sys-{}", std::process::id()));
        for (dev, under) in [("dm-1", "dm-0"), ("dm-0", "sda2")] {
            fs::create_dir_all(sys.join(dev).join("slaves").join(under)).unwrap();
        }
        fs::create_dir_all(sys.join("sda1")).unwrap();
        assert_eq!(beneath("dm-1", &sys), ["dm-1", "dm-0", "sda2"]);
        let key = |mapped: &str, pass: &str| Key {
            name: String::new(),
            uuid: String::new(),
            mapped: mapped.into(),
            pass: Secret::new(pass.into()),
            salt: Secret::new(vec![]),
        };
        let one = [key("dm-0", "a")];
        let gets_it = |dev: &str| gets(&one[0], &one, dev, &sys);
        assert!(gets_it("dm-1") && gets_it("dm-0"));
        assert!(!gets_it("sda1") && !gets_it("sda2") && !gets_it("sdb1"));

        // A logical volume partly on a USB drive; one on two volumes.
        for (dev, under) in [("dm-2", "dm-0"), ("dm-2", "sdb1"), ("dm-3", "dm-0"), ("dm-3", "dm-4"), ("dm-4", "sdc1")] {
            fs::create_dir_all(sys.join(dev).join("slaves").join(under)).unwrap();
        }
        assert!(!gets_it("dm-2") && !gets_it("dm-3"));
        let two = [key("dm-0", "a"), key("dm-4", "a")];
        assert!(gets(&two[0], &two, "dm-3", &sys) && gets(&two[1], &two, "dm-3", &sys));
        assert!(!gets(&two[1], &two, "dm-1", &sys));
        let two = [key("dm-0", "a"), key("dm-4", "b")];
        assert!(!gets(&two[0], &two, "dm-3", &sys) && !gets(&two[1], &two, "dm-3", &sys));
        fs::remove_dir_all(&sys).unwrap();
    }
}
