//! What is mounted where, and the partition under it.
use std::fs;
use std::path::{Path, PathBuf};

/// A line of mountinfo: the mount's root, its point, the file system's kind and device.
pub type Mount<'a> = (String, String, &'a str, String);

pub fn mounts(mountinfo: &str) -> impl Iterator<Item = Mount<'_>> {
    let plain = |s: &str| s.replace("\\040", " ").replace("\\011", "\t").replace("\\134", "\\");
    mountinfo.lines().filter_map(move |l| {
        let (l, fs) = l.split_once(" - ")?;
        let (mut l, mut fs) = (l.split(' ').skip(3), fs.split(' '));
        Some((plain(l.next()?), plain(l.next()?), fs.next()?, plain(fs.next()?)))
    })
}

/// The mount `p` is on.
pub fn mount_of<'a>(mountinfo: &'a str, p: &str) -> Option<Mount<'a>> {
    // The longest, and of the same ones the last, which covers the others.
    mounts(mountinfo).filter(|(_, at, ..)| Path::new(p).starts_with(at)).max_by_key(|(_, at, ..)| at.len())
}

/// A partition as sysfs has it, in its disk's sectors.
pub struct OnDisk {
    pub disk: PathBuf,
    pub sector: u64,
    pub n: u32,
    pub start: u64,
    pub size: u64,
}

/// The partition whose directory in sysfs is `sys`; None for what is none.
pub fn on_disk(sys: &Path) -> Option<OnDisk> {
    let num = |f: &Path| fs::read_to_string(f).ok()?.trim().parse::<u64>().ok();
    let disk = sys.parent()?;
    let sector = num(&disk.join("queue/logical_block_size")).unwrap_or(512);
    // sysfs counts in 512 bytes.
    let at = |f: &str| Some(num(&sys.join(f))? * 512 / sector);
    let n = num(&sys.join("partition"))? as u32;
    Some(OnDisk { disk: Path::new("/dev").join(disk.file_name()?), sector, n, start: at("start")?, size: at("size")? })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_directory_on_its_file_system() {
        let mounts = "\
22 1 0:20 /root / rw,relatime shared:1 - btrfs /dev/sda3 rw,subvol=/root
30 22 8:2 / /boot rw - ext4 /dev/sda2 rw
31 30 8:1 / /boot/efi rw shared:3 - vfat /dev/sda1 rw
40 22 0:20 /a\\040b /mnt rw - btrfs /dev/sda3 rw
41 40 8:17 / /mnt rw - xfs /dev/sdb1 rw";
        let of = |p: &str| mount_of(mounts, p).map(|(r, at, fs, dev)| [&r, &at, fs, &dev].join(" ")).unwrap();
        assert_eq!(of("/boot"), "/ /boot ext4 /dev/sda2");
        assert_eq!(of("/boot/efi"), "/ /boot/efi vfat /dev/sda1");
        assert_eq!(of("/bootx"), "/root / btrfs /dev/sda3");
        assert_eq!(of("/mnt/x"), "/ /mnt xfs /dev/sdb1");
    }
}
