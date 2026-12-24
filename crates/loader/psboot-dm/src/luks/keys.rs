//! The passphrases that opened volumes, handed on to an entry's initrd.
use super::crypto::Secret;
use super::{NAME, word};
use crate::dm;
use psboot_formats::cpio::{self, Entry};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, Once};

/// A passphrase that opened a volume, with the volume's name and UUID and the device it is open as (its name in sysfs).
pub(super) struct Key {
    pub(super) name: String,
    pub(super) uuid: String,
    pub(super) mapped: String,
    pub(super) pass: Secret,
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

/// Removes `file`, if it is there, zeros written over it first: in memory, its pages are freed as they are.
fn remove_wiped(file: &Path) -> io::Result<()> {
    let open = File::options().write(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(file);
    let wiped = match open.and_then(|f| Ok((f.metadata()?, f))) {
        Ok((m, mut f)) if m.is_file() => io::copy(&mut io::repeat(0).take(m.len()), &mut f).map(drop),
        _ => Ok(()),
    };
    match fs::remove_file(file) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => wiped,
    }
}

/// The block device `name` and those it is on, through mapped devices' "slaves" in `sys`, down to the disks.
fn beneath(name: &str, sys: &Path) -> Vec<String> {
    let mut all = vec![name.to_string()];
    let mut at = 0;
    // A device mapper stack is a few deep; the bound is for a sysfs that is not one.
    while at < all.len() && all.len() < 64 {
        let under = fs::read_dir(sys.join(&all[at]).join("slaves")).into_iter().flatten().flatten();
        all.extend(under.map(|e| e.file_name().to_string_lossy().into_owned()));
        at += 1;
    }
    all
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

/// The name the kernel arguments `args` give the volume `uuid` by rd.luks.name=<uuid>=<name>, the last such; else
/// `name`, which rd.luks.uuid= gives it.
fn named<'a>(args: &'a [String], uuid: &str, name: &'a str) -> &'a str {
    let given = args.iter().filter_map(|a| {
        let v = a.strip_prefix("rd.luks.name=")?;
        v.strip_prefix("UUID=").unwrap_or(v).split_once('=')
    });
    let ours = given.filter(|(u, n)| u.strip_prefix("luks-").unwrap_or(u).eq_ignore_ascii_case(uuid) && word(n));
    ours.last().map_or(name, |(_, n)| n)
}

/// The initrd with the passphrases of the volumes that hold the file system on `dev` (the entry's root) added as
/// /etc/cryptsetup-keys.d/<name>.key, where systemd-cryptsetup looks before it asks, the name the one the entry's
/// kernel arguments `args` give it ([`named`]); the same when there are none. An entry from elsewhere (another file
/// system on the disk, another disk, the network) gets none. For one that gets some, the volumes psboot opened that
/// it is not on close, and psboot forgets every passphrase.
pub fn with_keys(initrd: &Path, dev: &Path, args: &[String]) -> io::Result<PathBuf> {
    let sys = Path::new("/sys/class/block");
    let on = fs::canonicalize(dev).ok().and_then(|d| Some(d.file_name()?.to_string_lossy().into_owned()));
    let Some(on) = on else { return Ok(initrd.into()) };
    let mut kept = KEYS.lock().unwrap();
    let keys: Vec<_> = kept.iter().filter(|k| gets(k, &kept, &on, sys)).collect();
    if keys.is_empty() {
        return Ok(initrd.into());
    }
    let names: Vec<String> =
        keys.iter().map(|k| format!("etc/cryptsetup-keys.d/{}.key", named(args, &k.uuid, &k.name))).collect();
    let dirs = [Entry::new("etc", cpio::DIR | 0o755, &[]), Entry::new("etc/cryptsetup-keys.d", cpio::DIR | 0o700, &[])];
    let files = names.iter().zip(&keys).map(|(n, k)| Entry::new(n, cpio::FILE | 0o400, &k.pass));
    let archive = Secret(cpio::write(dirs.into_iter().chain(files))?);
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
    use psboot_rt::wipe;

    #[test]
    fn named_by_the_kernel_arguments() {
        let args = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let (uuid, name) = ("1b4e28ba-2fa1-11d2-883f-0016d3cca427", "luks-1b4e28ba-2fa1-11d2-883f-0016d3cca427");
        assert_eq!(named(&args(&["quiet", "rd.luks.uuid=1b4e28ba"]), uuid, name), name);
        let a = args(&["rd.luks.name=1B4E28BA-2FA1-11D2-883F-0016D3CCA427=cryptroot", "root=/dev/mapper/cryptroot"]);
        assert_eq!(named(&a, uuid, name), "cryptroot");
        let a = args(&[
            "rd.luks.name=luks-1b4e28ba-2fa1-11d2-883f-0016d3cca427=a",
            "rd.luks.name=UUID=1b4e28ba-2fa1-11d2-883f-0016d3cca427=b",
        ]);
        assert_eq!(named(&a, uuid, name), "b");
        // Another volume's, and a name that would leave the directory.
        let a = args(&[
            "rd.luks.name=00000000-2fa1-11d2-883f-0016d3cca427=other",
            "rd.luks.name=1b4e28ba-2fa1-11d2-883f-0016d3cca427=../x",
        ]);
        assert_eq!(named(&a, uuid, name), name);
    }

    #[test]
    fn a_file_removed_is_zeroed() {
        let file = std::env::temp_dir().join(format!("psboot-luks-wiped-{}", std::process::id()));
        fs::write(&file, b"initrd, passphrase").unwrap();
        let mut held = File::open(&file).unwrap();
        remove_wiped(&file).unwrap();
        let mut left = vec![];
        held.read_to_end(&mut left).unwrap();
        assert_eq!(left, [0; 18]);
        assert!(!file.exists() && remove_wiped(&file).is_ok());
        // A link goes, what it leads to stays.
        let other = file.with_extension("other");
        fs::write(&other, "x").unwrap();
        std::os::unix::fs::symlink(&other, &file).unwrap();
        remove_wiped(&file).unwrap();
        assert!(fs::symlink_metadata(&file).is_err() && fs::read(&other).unwrap() == b"x");
        fs::remove_file(other).unwrap();
    }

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
        let mut s = Secret::new(b"psboot test".to_vec());
        wipe(&mut s);
        assert!(s.iter().all(|&b| b == 0));
    }
}
