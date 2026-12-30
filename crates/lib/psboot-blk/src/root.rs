//! Finding a root: file systems by LABEL= and UUID=, GPT partitions by
//! PARTLABEL= and PARTUUID=, MBR ones by PARTUUID= as Linux makes theirs up,
//! then by partition type, on the disks a [`Disks`] names.
use crate::drives::mbr_sector;
use crate::gpt::{self, ESP, Entry, TYPES, XBOOTLDR};
use crate::probe::{Fs, probe};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

pub struct Part {
    pub dev: PathBuf,
    pub entry: Entry,
}

/// The most partitions of an MBR disk that are looked at: more than Linux's own SCSI disks had.
const MBR_MAX: u32 = 32;

/// Where the disks are.
pub trait Disks {
    /// Whole disks with their logical sector size, in the order to look at them.
    fn disks(&self) -> Vec<(PathBuf, u64)>;
    /// The device node of partition n.
    fn partition(&self, disk: &Path, n: u32) -> Option<PathBuf>;
    /// [`Disks::partition`] of `disk`, for many of its partitions.
    fn nodes<'a>(&'a self, disk: &'a Path) -> Box<dyn Fn(u32) -> Option<PathBuf> + 'a> {
        Box::new(move |n| self.partition(disk, n))
    }
    /// Every node that may hold a file system, in the order to look at them.
    fn devices(&self) -> Vec<PathBuf>;

    fn partitions(&self) -> Vec<Part> {
        self.disks().into_iter().flat_map(|(disk, sector)| self.partitions_of(&disk, sector)).collect()
    }

    /// Those of the whole disk `disk`.
    fn partitions_of(&self, disk: &Path, sector: u64) -> Vec<Part> {
        let node = self.nodes(disk);
        let part = |entry: Entry| Some(Part { dev: node(entry.n)?, entry });
        gpt::table(disk, sector).into_iter().filter_map(part).collect()
    }

    /// The partition of an MBR disk that Linux gives the PARTUUID `id`: the
    /// disk's signature and the partition's number, `xxxxxxxx-nn` in hex. No
    /// disk without a signature, none with a GPT.
    fn mbr(&self, id: &str) -> Option<PathBuf> {
        let (sig, n) = id.split_once('-').filter(|(s, n)| s.len() == 8 && n.len() == 2)?;
        let (sig, n) = (u32::from_str_radix(sig, 16).ok().filter(|&s| s != 0)?, u32::from_str_radix(n, 16).ok()?);
        let has = |(disk, sector): &(PathBuf, u64)| {
            // Its signature, and no partition of type ee: a GPT's.
            let mbr = fs::File::open(disk).ok().and_then(|f| mbr_sector(&f, 0, *sector));
            mbr.is_some_and(|(b, slots)| b[440..444] == sig.to_le_bytes() && slots.iter().all(|s| s.1 != 0xee))
        };
        self.disks().iter().find(|d| has(d)).and_then(|(disk, _)| self.partition(disk, n))
    }

    /// The partitions of an MBR disk by the types a GPT has for theirs: ef is an ESP, ea /boot on its own, and any
    /// other Linux data, the logical ones too.
    fn mbr_partitions(&self, disk: &Path, sector: u64) -> Vec<Part> {
        let mbr = fs::File::open(disk).ok().and_then(|f| mbr_sector(&f, 0, sector));
        let Some(kinds) = mbr.map(|(_, slots)| slots.map(|s| s.1)).filter(|k| !k.contains(&0xee)) else {
            return vec![];
        };
        let node = self.nodes(disk);
        let part = |n: u32| {
            let kind = match kinds.get(n as usize - 1) {
                Some(0) => return None,
                Some(0xef) => ESP,
                Some(0xea) => XBOOTLDR,
                _ => gpt::LINUX_DATA,
            };
            let entry = Entry {
                n,
                kind: kind.into(),
                uuid: String::new(),
                name: String::new(),
                first_lba: 0,
                last_lba: 0,
                attrs: 0,
            };
            Some(Part { dev: node(n)?, entry })
        };
        (1..=MBR_MAX).filter_map(part).collect()
    }

    /// The partitions of a disk with their types, whichever table it has.
    fn typed(&self, disk: &Path, sector: u64) -> Vec<Part> {
        let parts = self.partitions_of(disk, sector);
        if parts.is_empty() { self.mbr_partitions(disk, sector) } else { parts }
    }

    /// LABEL= and UUID= name file systems, PARTLABEL= and PARTUUID= GPT
    /// partitions, PARTUUID= an MBR one too ([`Disks::mbr`]),
    /// anything else a block device node. LABEL= and PARTLABEL= stand in for each other
    /// where `boots` says yes.
    fn find(&self, spec: &str, boots: &dyn Fn(&Path) -> bool) -> Option<PathBuf> {
        let by_fs = |f: &dyn Fn(&Fs) -> bool| self.devices().into_iter().find(|d| probe(d).is_some_and(|fs| f(&fs)));
        // A partition's name or GUID needs no file system to be found by: one psboot cannot mount fails there.
        let by_part = |f: &dyn Fn(&Entry) -> bool| self.partitions().into_iter().find(|p| f(&p.entry)).map(|p| p.dev);
        match spec.split_once('=') {
            Some(("LABEL", v)) => by_fs(&|f| f.label == v).or_else(|| by_part(&|e| e.name == v).filter(|d| boots(d))),
            Some(("UUID", v)) => by_fs(&|f| f.uuid.eq_ignore_ascii_case(v)),
            Some(("PARTLABEL", v)) => {
                by_part(&|e| e.name == v).or_else(|| by_fs(&|f| f.label == v).filter(|d| boots(d)))
            }
            Some(("PARTUUID", v)) => by_part(&|e| e.uuid.eq_ignore_ascii_case(v)).or_else(|| self.mbr(v)),
            _ => Some(PathBuf::from(spec)).filter(|d| is_block(d)),
        }
    }

    /// The XBOOTLDR, else the ESP, that boots on the disk with dev on it:
    /// where the Boot Loader Specification puts the entries of the root on dev.
    fn colocated(&self, dev: &Path, boots: &dyn Fn(&Path) -> bool) -> Option<PathBuf> {
        self.disks().into_iter().find_map(|(disk, sector)| {
            let parts = self.typed(&disk, sector);
            if !parts.iter().any(|p| p.dev == dev) {
                return None;
            }
            [XBOOTLDR, ESP]
                .iter()
                .find_map(|t| parts.iter().filter(|p| p.entry.kind == *t).map(|p| p.dev.clone()).find(|d| boots(d)))
        })
    }

    /// On the first disk with one that boots, the first partition of [`TYPES`], in that order, that does.
    fn by_type(&self, boots: &dyn Fn(&Path) -> bool) -> Option<PathBuf> {
        self.disks().into_iter().find_map(|(disk, sector)| {
            let parts = self.typed(&disk, sector);
            TYPES.iter().find_map(|t| {
                let mut of = parts.iter().filter(|p| p.entry.kind == *t && probe(&p.dev).is_some());
                of.find(|p| boots(&p.dev)).map(|p| p.dev.clone())
            })
        })
    }
}

/// Whether `p` is a block device: a node named on a command line may be any file.
pub fn is_block(p: &Path) -> bool {
    use std::os::unix::fs::FileTypeExt;
    fs::metadata(p).is_ok_and(|m| m.file_type().is_block_device())
}

/// Linux: /sys/class/block and /dev, in the order of [`rank`].
pub struct Sysfs;

fn sys() -> PathBuf {
    "/sys/class/block".into()
}

/// A disk that comes and goes is looked at before one built in: what was plugged in to boot from.
pub const REMOVABLE: u8 = 1;
const FIXED: u8 = 2;

static RANK: OnceLock<fn(&str) -> Option<u8>> = OnceLock::new();

/// Has [`Sysfs`] ask `f` where a block device (`sda`, `nvme0n1p2`) comes in its order, lower first; None, and
/// without `f`: [`REMOVABLE`], then 2. Below 1 is for a disk to prefer. The first `f` given stays.
pub fn rank(f: fn(&str) -> Option<u8>) {
    let _ = RANK.set(f);
}

/// Partition `n` of the disk `disk` (a name or a path): the kernel puts a p between a name ending in a digit and n.
pub fn part_path(disk: &str, n: u32) -> String {
    match disk.ends_with(|c: char| c.is_ascii_digit()) {
        true => format!("{disk}p{n}"),
        false => format!("{disk}{n}"),
    }
}

/// The whole disk the block device `name` is, or is a partition of.
pub fn disk_of(name: &str) -> String {
    disk_in(&sys(), name)
}

/// Whether a disk that the block device `name` is on comes and goes ([`REMOVABLE`]).
pub fn comes_and_goes(name: &str) -> bool {
    goes(&sys(), name)
}

fn goes(sys: &Path, name: &str) -> bool {
    beneath(name, sys).iter().any(|n| removable(sys, n))
}

/// Whether the block device `name` is on the whole disk `disk`.
pub fn is_on(name: &str, disk: &str) -> bool {
    beneath(name, &sys()).iter().any(|n| disk_of(n) == disk)
}

/// The block device `name` and those it is on, through mapped devices' "slaves" in `sys`, down to the disks.
pub fn beneath(name: &str, sys: &Path) -> Vec<String> {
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

fn disk_in(sys: &Path, name: &str) -> String {
    let dir = sys.join(name);
    let disk = dir
        .join("partition")
        .exists()
        .then(|| fs::canonicalize(&dir).ok()?.parent()?.file_name()?.to_str().map(String::from));
    disk.flatten().unwrap_or_else(|| name.into())
}

/// Whether the disk of `name` comes and goes: sysfs says removable, or it is on a USB bus (a drive in a USB
/// enclosure says it is not removable).
fn removable(sys: &Path, name: &str) -> bool {
    let disk = sys.join(disk_in(sys, name));
    fs::read_to_string(disk.join("removable")).is_ok_and(|r| r.trim() == "1") || on_usb(&disk)
}

/// Whether the device whose sysfs directory is `dir` is on a USB bus.
pub fn on_usb(dir: &Path) -> bool {
    let usb = |c: std::path::Component| {
        c.as_os_str().to_str().and_then(|c| c.strip_prefix("usb")).is_some_and(|n| n.parse::<u32>().is_ok())
    };
    fs::canonicalize(dir).is_ok_and(|d| d.components().any(usb))
}

fn ordered(v: Vec<String>) -> Vec<String> {
    let sys = sys();
    ordered_by(v, &|n| {
        let asked = RANK.get().and_then(|f| f(n));
        asked.unwrap_or_else(|| if removable(&sys, n) { REMOVABLE } else { FIXED })
    })
}

/// By rank, then by name.
fn ordered_by(mut v: Vec<String>, rank: &dyn Fn(&str) -> u8) -> Vec<String> {
    v.sort_by_cached_key(|n| (rank(n), n.clone()));
    v
}

/// The whole disks in the sysfs class directory `sys`, by name: not a partition, with a medium (a card reader without
/// a card has none), and not an optical drive. A loop device, an MD array or a network block device is one too: a
/// partition table on it is read as on any other disk.
pub(crate) fn whole_disks(sys: &Path) -> Vec<String> {
    let disk = |d: &Path| {
        let text = |f: &str| fs::read_to_string(d.join(f)).map(|s| s.trim().to_string()).unwrap_or_default();
        !d.join("partition").exists()
            && text("size").parse::<u64>().is_ok_and(|n| n > 0)
            && text("device/type") != SCSI_ROM
    };
    let mut names: Vec<String> = fs::read_dir(sys)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| disk(&e.path()))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// The SCSI peripheral type of a CD or DVD drive, which every optical drive Linux names sr has.
const SCSI_ROM: &str = "5";

/// The names of a disk's partitions by their numbers, `dir` being its sysfs directory.
fn numbered(dir: &Path) -> BTreeMap<u32, String> {
    let number = |c: &fs::DirEntry| fs::read_to_string(c.path().join("partition")).ok()?.trim().parse().ok();
    let children = fs::read_dir(dir).into_iter().flatten().flatten();
    children.filter_map(|c| Some((number(&c)?, c.file_name().into_string().ok()?))).collect()
}

impl Disks for Sysfs {
    fn disks(&self) -> Vec<(PathBuf, u64)> {
        let names = ordered(whole_disks(&sys()));
        names
            .into_iter()
            .map(|d| {
                let sector = fs::read_to_string(sys().join(&d).join("queue/logical_block_size"))
                    .ok()
                    .and_then(|s| s.trim().parse().ok())
                    .filter(|&s| gpt::sector_ok(s));
                (Path::new("/dev").join(d), sector.unwrap_or(512))
            })
            .collect()
    }

    fn partition(&self, disk: &Path, n: u32) -> Option<PathBuf> {
        self.nodes(disk)(n)
    }

    fn nodes<'a>(&'a self, disk: &'a Path) -> Box<dyn Fn(u32) -> Option<PathBuf> + 'a> {
        let names = disk.file_name().map(|d| numbered(&sys().join(d))).unwrap_or_default();
        Box::new(move |n| names.get(&n).map(|c| Path::new("/dev").join(c)))
    }

    fn devices(&self) -> Vec<PathBuf> {
        let names =
            fs::read_dir(sys()).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned());
        ordered(names.collect()).into_iter().map(|d| Path::new("/dev").join(d)).collect()
    }
}

/// Mount options that name the other devices of the btrfs on `dev`, when it is on several: the kernel does not look for
/// them. Empty for any other file system.
pub fn members(disks: &dyn Disks, dev: &Path) -> Vec<String> {
    let Some(fs) = probe(dev).filter(|f| f.devices > 1) else { return vec![] };
    let same = |d: &PathBuf| d != dev && probe(d).is_some_and(|f| f.kind == fs.kind && f.uuid == fs.uuid);
    disks.devices().into_iter().filter(same).map(|d| format!("device={}", d.display())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gpt::ROOT;
    use std::io::Write;
    use std::os::unix::fs::FileExt;
    use std::process::{Command, Stdio};

    #[test]
    fn partitions_of_a_disk() {
        assert_eq!(part_path("/dev/nvme0n1", 2), "/dev/nvme0n1p2");
        assert_eq!(part_path("mmcblk0", 1), "mmcblk0p1");
        assert_eq!(part_path("sda", 1), "sda1");
    }

    struct Image(PathBuf);

    impl Disks for Image {
        fn disks(&self) -> Vec<(PathBuf, u64)> {
            vec![(self.0.clone(), 512)]
        }
        fn partition(&self, _: &Path, n: u32) -> Option<PathBuf> {
            Some(PathBuf::from(format!("/fake/p{n}")))
        }
        fn devices(&self) -> Vec<PathBuf> {
            vec![]
        }
    }

    /// sysfs as Linux has it: a USB drive that says it is not removable, a card that says it is, an NVMe disk.
    #[test]
    fn removable_and_usb_disks_first() {
        let t = std::env::temp_dir().join(format!("psboot-rank-{}", std::process::id()));
        let (sys, dev) = (t.join("class/block"), t.join("devices/pci0000:00"));
        fs::create_dir_all(&sys).unwrap();
        let block = |at: &str, name: &str, removable: &str, parts: &[&str]| {
            let d = dev.join(at).join("block").join(name);
            fs::create_dir_all(&d).unwrap();
            fs::write(d.join("removable"), removable).unwrap();
            std::os::unix::fs::symlink(&d, sys.join(name)).unwrap();
            for p in parts {
                fs::create_dir_all(d.join(p)).unwrap();
                fs::write(d.join(p).join("partition"), "1\n").unwrap();
                std::os::unix::fs::symlink(d.join(p), sys.join(p)).unwrap();
            }
        };
        block("0000:00:14.0/usb2/2-1/2-1:1.0/host6/target6:0:0/6:0:0:0", "sdb", "0\n", &["sdb1"]);
        block("0000:00:17.0/ata1/host0/target0:0:0/0:0:0:0", "sda", "0\n", &["sda1"]);
        block("0000:00:1c.0/0000:01:00.0/nvme/nvme0", "nvme0n1", "0\n", &["nvme0n1p1"]);
        block("0000:00:1d.0/mmc_host/mmc0/mmc0:aaaa", "mmcblk0", "1\n", &[]);
        assert_eq!(
            (disk_in(&sys, "sdb1"), disk_in(&sys, "nvme0n1p1"), disk_in(&sys, "sda")),
            ("sdb".into(), "nvme0n1".into(), "sda".into())
        );
        let numbers = |d: &str| numbered(&sys.join(d));
        assert_eq!(numbers("nvme0n1"), BTreeMap::from([(1, "nvme0n1p1".to_string())]));
        assert!(numbers("mmcblk0").is_empty() && numbers("gone").is_empty());
        let names = || ["nvme0n1", "sda", "sda1", "sdb", "sdb1", "nvme0n1p1", "mmcblk0"].map(String::from).to_vec();
        let own = |n: &str| if removable(&sys, n) { REMOVABLE } else { FIXED };
        assert_eq!(ordered_by(names(), &own), ["mmcblk0", "sdb", "sdb1", "nvme0n1", "nvme0n1p1", "sda", "sda1"]);
        // What is asked wins: a disk to prefer, and a platform's own order.
        let prefer = |n: &str| if disk_in(&sys, n) == "sda" { 0 } else { own(n) };
        assert_eq!(ordered_by(names(), &prefer)[..3], ["sda", "sda1", "mmcblk0"]);
        let nvme_last = |n: &str| n.starts_with("nvme") as u8;
        assert_eq!(ordered_by(names(), &nvme_last), ["mmcblk0", "sda", "sda1", "sdb", "sdb1", "nvme0n1", "nvme0n1p1"]);
        // LVM in LUKS on the USB drive.
        for (dm, under) in [("dm-0", "sdb1"), ("dm-1", "dm-0"), ("dm-2", "sda1")] {
            fs::create_dir_all(sys.join(dm).join("slaves").join(under)).unwrap();
        }
        assert_eq!(["dm-1", "sdb1", "dm-2", "sda1"].map(|n| goes(&sys, n)), [true, true, false, false]);
        fs::remove_dir_all(t).unwrap();
    }

    #[test]
    fn colocated() {
        let img = std::env::temp_dir().join(format!("psboot-colocated-{}", std::process::id()));
        fs::File::create(&img).unwrap().set_len(64 << 20).unwrap();
        let mut c = Command::new("sfdisk").arg("--quiet").arg(&img).stdin(Stdio::piped()).spawn().unwrap();
        let table = format!("label: gpt\nsize=8MiB, type={ROOT}\nsize=8MiB, type={ESP}\nsize=8MiB, type={ESP}\n");
        c.stdin.take().unwrap().write_all(table.as_bytes()).unwrap();
        assert!(c.wait().unwrap().success());
        let d = Image(img.clone());
        let p = |n: u32| PathBuf::from(format!("/fake/p{n}"));
        assert_eq!(d.colocated(&p(1), &|_| true), Some(p(2)));
        assert_eq!(d.colocated(&p(1), &|x| x == p(3)), Some(p(3)));
        assert_eq!(d.colocated(&p(1), &|_| false), None);
        assert_eq!(d.colocated(Path::new("/fake/other"), &|_| true), None);
        fs::remove_file(img).unwrap();
    }

    /// Two disks: the first one's ESP comes before the second one's XBOOTLDR, on each XBOOTLDR before the ESP.
    #[test]
    fn by_type_goes_disk_by_disk() {
        struct Two(Vec<PathBuf>);
        impl Disks for Two {
            fn disks(&self) -> Vec<(PathBuf, u64)> {
                self.0.iter().map(|d| (d.clone(), 512)).collect()
            }
            fn partition(&self, disk: &Path, n: u32) -> Option<PathBuf> {
                Some(PathBuf::from(format!("{}-p{n}", disk.display())))
            }
            fn devices(&self) -> Vec<PathBuf> {
                vec![]
            }
        }
        let dir = std::env::temp_dir().join(format!("psboot-by-type-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        // What probe() takes for an exFAT.
        let mut fs_on = vec![0; crate::probe::PROBE];
        fs_on[3..11].copy_from_slice(b"EXFAT   ");
        let disk = |name: &str, kinds: [&str; 2]| {
            let img = dir.join(name);
            fs::File::create(&img).unwrap().set_len(16 << 20).unwrap();
            let mut c = Command::new("sfdisk").arg("--quiet").arg(&img).stdin(Stdio::piped()).spawn().unwrap();
            let [a, b] = kinds;
            let table = format!("label: gpt\nsize=4MiB, type={a}\nsize=4MiB, type={b}\n");
            c.stdin.take().unwrap().write_all(table.as_bytes()).unwrap();
            assert!(c.wait().unwrap().success());
            [1, 2].iter().for_each(|n| fs::write(dir.join(format!("{name}-p{n}")), &fs_on).unwrap());
            img
        };
        let d = Two(vec![disk("own", [ESP, ROOT]), disk("other", [ESP, XBOOTLDR])]);
        let found = |boots: &[&str]| {
            let at = d.by_type(&|p| boots.contains(&p.file_name().unwrap().to_str().unwrap()));
            at.map(|p| p.file_name().unwrap().to_str().unwrap().to_string())
        };
        assert_eq!(found(&["own-p1", "own-p2", "other-p1", "other-p2"]).as_deref(), Some("own-p1"));
        assert_eq!(found(&["own-p2", "other-p1", "other-p2"]).as_deref(), Some("own-p2"));
        assert_eq!(found(&["other-p1", "other-p2"]).as_deref(), Some("other-p2"));
        assert_eq!(found(&["other-p1"]).as_deref(), Some("other-p1"));
        assert_eq!(found(&[]), None);
        fs::remove_dir_all(dir).unwrap();
    }

    /// An MBR disk's partitions go as a GPT disk's do: ea, ef, then the others, logical ones too; the root of a
    /// logical one has its /boot there.
    #[test]
    fn by_type_on_an_mbr_disk() {
        struct Mbr(PathBuf);
        impl Disks for Mbr {
            fn disks(&self) -> Vec<(PathBuf, u64)> {
                vec![(self.0.clone(), 512)]
            }
            fn partition(&self, _: &Path, n: u32) -> Option<PathBuf> {
                Some(PathBuf::from(format!("{}-p{n}", self.0.display()))).filter(|p| p.exists())
            }
            fn devices(&self) -> Vec<PathBuf> {
                vec![]
            }
        }
        let dir = std::env::temp_dir().join(format!("psboot-by-type-mbr-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let mut fs_on = vec![0; crate::probe::PROBE];
        fs_on[3..11].copy_from_slice(b"EXFAT   ");
        let img = dir.join("disk");
        fs::File::create(&img).unwrap().set_len(32 << 20).unwrap();
        let mut c = Command::new("sfdisk").arg("--quiet").arg(&img).stdin(Stdio::piped()).spawn().unwrap();
        let table =
            "label: dos\nsize=4MiB, type=83\nsize=4MiB, type=ef\nsize=4MiB, type=ea\ntype=5\nsize=4MiB, type=83\n";
        c.stdin.take().unwrap().write_all(table.as_bytes()).unwrap();
        assert!(c.wait().unwrap().success());
        for n in [1, 2, 3, 5] {
            fs::write(dir.join(format!("disk-p{n}")), &fs_on).unwrap();
        }
        let d = Mbr(img);
        let found = |boots: &[u32]| {
            let at = d.by_type(&|p| boots.iter().any(|n| p.ends_with(format!("disk-p{n}"))));
            at.and_then(|p| p.to_str()?.rsplit_once('p')?.1.parse::<u32>().ok())
        };
        assert_eq!(found(&[1, 2, 3, 5]), Some(3));
        assert_eq!(found(&[1, 2, 5]), Some(2));
        assert_eq!((found(&[1, 5]), found(&[5]), found(&[])), (Some(1), Some(5), None));
        let p = |n: u32| dir.join(format!("disk-p{n}"));
        assert_eq!([1, 5].map(|n| d.colocated(&p(n), &|_| true)), [Some(p(3)), Some(p(3))]);
        assert_eq!(d.colocated(&p(5), &|b| b == p(2)), Some(p(2)));
        assert_eq!(d.colocated(&p(1), &|b| b == p(5)), None);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn mbr() {
        let img = std::env::temp_dir().join(format!("psboot-mbr-{}", std::process::id()));
        let disk = |table: &str| {
            fs::File::create(&img).unwrap().set_len(64 << 20).unwrap();
            let mut c = Command::new("sfdisk").arg("--quiet").arg(&img).stdin(Stdio::piped()).spawn().unwrap();
            c.stdin.take().unwrap().write_all(table.as_bytes()).unwrap();
            assert!(c.wait().unwrap().success());
            Image(img.clone())
        };
        let d = disk("label: dos\nlabel-id: 0x1a2b3c4d\nsize=8MiB, type=83\nsize=8MiB, type=ef\n");
        assert_eq!(d.mbr("1a2b3c4d-02"), Some(PathBuf::from("/fake/p2")));
        assert_eq!(d.mbr("1A2B3C4D-0a"), Some(PathBuf::from("/fake/p10")));
        for no in ["1a2b3c4e-02", "1a2b3c4d", "1a2b3c4d-2", "1a2b3c4d-0002-4000-8000-000000000001"] {
            assert_eq!(d.mbr(no), None, "{no}");
        }
        // No signature.
        fs::File::options().write(true).open(&img).unwrap().write_all_at(&[0; 4], 440).unwrap();
        assert_eq!(d.mbr("00000000-02"), None);
        // A GPT's protective MBR.
        let d = disk("label: gpt\nsize=8MiB\n");
        fs::File::options().write(true).open(&img).unwrap().write_all_at(&[0x4d, 0x3c, 0x2b, 0x1a], 440).unwrap();
        assert_eq!(d.mbr("1a2b3c4d-01"), None);
        // A status byte that is neither 00 nor 80: no MBR for Linux.
        let d = disk("label: dos\nlabel-id: 0x1a2b3c4d\nsize=8MiB, type=83\n");
        assert!(d.mbr("1a2b3c4d-01").is_some());
        fs::File::options().write(true).open(&img).unwrap().write_all_at(&[0x7f], 446).unwrap();
        assert_eq!(d.mbr("1a2b3c4d-01"), None);
        fs::remove_file(img).unwrap();
    }

    /// PARTUUID= and PARTLABEL= find a partition with no file system psboot knows (LUKS, f2fs): mounting it fails.
    #[test]
    fn by_partition_without_a_file_system() {
        let img = std::env::temp_dir().join(format!("psboot-partuuid-{}", std::process::id()));
        fs::File::create(&img).unwrap().set_len(16 << 20).unwrap();
        let mut c = Command::new("sfdisk").arg("--quiet").arg(&img).stdin(Stdio::piped()).spawn().unwrap();
        let table = "label: gpt\nsize=4MiB, name=luks, uuid=01234567-89ab-cdef-0123-456789abcdef\nsize=4MiB, name=b\n";
        c.stdin.take().unwrap().write_all(table.as_bytes()).unwrap();
        assert!(c.wait().unwrap().success());
        let d = Image(img.clone());
        let p = |n: u32| Some(PathBuf::from(format!("/fake/p{n}")));
        assert_eq!(d.find("PARTUUID=01234567-89AB-cdef-0123-456789abcdef", &|_| false), p(1));
        assert_eq!(d.find("PARTLABEL=b", &|_| false), p(2));
        assert_eq!(d.find("PARTLABEL=c", &|_| true), None);
        fs::remove_file(img).unwrap();
    }

    #[test]
    fn a_node_is_a_block_device() {
        let d = Image(PathBuf::from("/nonexistent"));
        let file = std::env::temp_dir().join(format!("psboot-node-{}", std::process::id()));
        fs::write(&file, "").unwrap();
        for not in ["/dev/null", "/tmp", file.to_str().unwrap(), "/nonexistent"] {
            assert_eq!(d.find(not, &|_| true), None, "{not}");
        }
        if Path::new("/dev/loop0").exists() {
            assert_eq!(d.find("/dev/loop0", &|_| true), Some(PathBuf::from("/dev/loop0")));
        }
        fs::remove_file(file).unwrap();
    }
}
