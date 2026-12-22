//! `target=part`: the root in a partition of the drive that a person chose, by its GUID, and /home, when they chose
//! one, in another, which is mounted and not formatted. Made by [`crate::partition`]'s tool, or there before. The
//! drive's table keeps its partitions; the root's gets the name an install in free space gives its own, so that
//! `remove` knows it. Boot files as [`crate::free`] has them.
use crate::auto::Step;
use crate::free::{clean_after, open_rw, sector_of, shared_with_psboot};
use crate::partition::Divided;
use crate::root::Root;
use crate::target::{Target, named_disk, none_writable};
use crate::{Dev, Res, blkpg, log, mounts, open, part_path, with_mounted_as};
use psboot_blk::gpt::{self, Entry};
use psboot_blk::probe::probe;
use psboot_blk::root::{Sysfs, members};
use psboot_blk::view;
use psboot_images::settings::{self, Filesystem};
use std::fs::File;
use std::io::{self, Seek, SeekFrom};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

/// What every SELinux policy of Fedora's calls the directory that has the homes.
const HOME_LABEL: &str = "system_u:object_r:home_root_t:s0";

pub struct Chosen {
    on: &'static dyn Divided,
    name: String,
    bytes: u64,
    /// The partitions' GUIDs.
    root: String,
    home: Option<String>,
    esp: Option<String>,
    at: Option<At>,
}

struct At {
    disk: String,
    sector: u64,
    was: Vec<Entry>,
    /// The root's, as it is to be.
    entry: Entry,
    /// The kernel argument that mounts /home, and its partition.
    home: Option<(String, String)>,
    /// psboot's ESP, where the backend keeps its boot files on it.
    esp: Option<String>,
}

/// The partition with the GUID `uuid`, when a system may go on it.
fn chosen<'a>(table: &'a [Entry], uuid: &str) -> Res<&'a Entry> {
    let e = table.iter().find(|e| e.uuid.eq_ignore_ascii_case(uuid)).ok_or_else(|| format!("no partition {uuid}"))?;
    match view::linux(&e.kind) {
        true => Ok(e),
        false => Err(format!("partition {} ({}) is not a Linux partition", e.n, e.name)),
    }
}

/// The kernel argument that mounts the file system of `kind` with `uuid` on /var/home, which /home is in every
/// bootc image: read from the command line, it is carried into every later deployment.
fn home_karg(kind: &str, uuid: &str) -> Res<String> {
    let fs = Filesystem::named(kind)?;
    Ok(format!("systemd.mount-extra=UUID={uuid}:/var/home:{}:{}", fs.name, fs.mount_options))
}

/// The top of a file system made just now labelled as /home is, for an image with SELinux; one that has a label
/// keeps it.
fn label_home(top: &Path) -> Res {
    let path = std::ffi::CString::new(top.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
    let (name, v) = (c"security.selinux".as_ptr(), format!("{HOME_LABEL}\0"));
    let set = unsafe { libc::setxattr(path.as_ptr(), name, v.as_ptr().cast(), v.len(), libc::XATTR_CREATE) };
    match io::Error::last_os_error() {
        _ if set == 0 => Ok(()),
        e if matches!(e.raw_os_error(), Some(libc::EEXIST | libc::ENOTSUP)) => Ok(()),
        e => Err(format!("the label of {}: {e}", top.display())),
    }
}

impl Chosen {
    /// As the settings `conf` name them, on a drive that keeps its table as `on` has it.
    pub fn new(on: &'static dyn Divided, conf: &str) -> Res<Chosen> {
        let (name, bytes) = settings::drive(conf)?.ok_or("target=part without drive= and drive_size=")?;
        let own = |k| settings::checked(conf, k).map(|v| v.map(String::from));
        let root = own(settings::ROOT_PART)?.ok_or("target=part without root_part=")?;
        let (home, esp) = (own(settings::HOME_PART)?, own(settings::ESP)?);
        Ok(Chosen { on, name: name.into(), bytes, root, home, esp, at: None })
    }

    fn at(&self) -> Res<&At> {
        self.at.as_ref().ok_or_else(|| "no partition found yet".into())
    }

    /// Where the settings' partitions are on `disk`. Writes nothing.
    fn on(&self, disk: String, root: &Root) -> Res<At> {
        let sector = sector_of(&disk);
        let f = File::open(&disk).map_err(|e| format!("{disk}: {e}"))?;
        let (_, was) = self.on.read(&f, sector)?;
        let e = chosen(&was, &self.root)?;
        let part = part_path(&disk, e.n);
        let unmounted = |p: &str| match mounts::of(p).first() {
            Some(m) => Err(format!("{p} is mounted on {}", m.display())),
            None => Ok(()),
        };
        unmounted(&part)?;
        if probe(Path::new(&part)).is_some_and(|fs| fs.devices > 1) {
            return Err(format!("the file system of {part} is on other partitions too, and would be lost"));
        }
        let home = match &self.home {
            None => None,
            Some(h) if h.eq_ignore_ascii_case(&self.root) => return Err("/home and the root are one partition".into()),
            Some(h) => {
                let p = part_path(&disk, chosen(&was, h)?.n);
                unmounted(&p)?;
                let fs = probe(Path::new(&p)).ok_or_else(|| format!("{p}, for /home, has no file system"))?;
                Some((home_karg(fs.kind, &fs.uuid).map_err(|e| format!("{p}, for /home: {e}"))?, p))
            }
        };
        let kind = if gpt::ROOT.is_empty() { gpt::LINUX_DATA } else { gpt::ROOT };
        let entry =
            Entry { kind: kind.into(), name: self.on.name(&root.label)?, attrs: e.attrs | gpt::NO_AUTO, ..e.clone() };
        let esp = self.on.esp(&disk, &was, self.esp.as_deref());
        let esp = shared_with_psboot(root, esp.as_deref(), &disk, &was)?.map(|n| part_path(&disk, n));
        Ok(At { disk, sector, was, entry, home, esp })
    }
}

impl Target for Chosen {
    fn name(&self) -> &'static str {
        crate::free::LABEL
    }

    fn find(&mut self, _image: &str, root: &Root) -> Res {
        let disk = named_disk(&self.name, self.bytes)?;
        let a = self.on(disk.clone(), root).map_err(|e| format!("{disk}: {e}; not changing it"))?;
        let mib = ((a.entry.last_lba + 1 - a.entry.first_lba) * a.sector) >> 20;
        log(&format!("{}: the root, {mib} MiB: all on it is erased", part_path(&disk, a.entry.n)));
        if let Some((_, p)) = &a.home {
            log(&format!("{p}: /home, as it is"));
        }
        self.at = Some(a);
        none_writable(&self.keep()).map_err(|e| format!("{e}; not changing {disk}"))
    }

    fn prepare(&mut self, _image: &str, _root: &Root) -> Res {
        let a = self.at()?;
        let disk = &a.disk;
        let _step = Step::start("naming the partition")?;
        let _lock = blkpg::lock(disk)?;
        let mut f = open_rw(disk)?;
        if f.seek(SeekFrom::End(0)).map_err(|e| format!("{disk}: {e}"))? != self.bytes {
            return Err(format!("{disk} is another drive now; not changing it"));
        }
        let now: Vec<Entry> = a.was.iter().map(|e| if e.n == a.entry.n { &a.entry } else { e }).cloned().collect();
        self.on.write(&f, a.sector, &a.was, &now).map_err(|e| format!("{disk}: {e}"))?;
        if let Some((_, home)) = &a.home {
            let opts = members(&Sysfs, Path::new(home)).join(",");
            let opts: &[&str] = if opts.is_empty() { &[] } else { &["-o", &opts] };
            with_mounted_as(home, opts, label_home)?;
        }
        log(&format!("installing to {}", part_path(disk, a.entry.n)));
        Ok(())
    }

    /// The partition stays; what the method put on psboot's ESP goes.
    fn undo(&mut self, _root: &Root) -> Res<Option<String>> {
        let a = self.at()?;
        let part = part_path(&a.disk, a.entry.n);
        if let Some(esp) = &a.esp {
            clean_after(esp, &part)?;
        }
        Ok(Some(format!("{part} has no system now")))
    }

    fn open_root(&self, _root: &Root) -> Res<(String, Dev, Option<String>)> {
        let a = self.at()?;
        let part = part_path(&a.disk, a.entry.n);
        Ok((part.clone(), open(&part, "was the drive unplugged?", true)?, None))
    }

    fn boot_files(&mut self, dir: &Path, root: &Root) -> Res {
        self.on.boot_files(&self.at()?.disk, dir, root)
    }

    fn shared_esp(&self) -> Option<String> {
        self.at().ok()?.esp.clone()
    }

    fn method_args(&self) -> Vec<String> {
        let home = self.at.as_ref().and_then(|a| a.home.as_ref());
        home.map_or(vec![], |(karg, _)| vec!["--karg".into(), karg.clone()])
    }

    fn keep(&self) -> Vec<String> {
        let Ok(a) = self.at() else { return vec![] };
        let Some(esp) = &a.esp else { return vec![] };
        let others = a.was.iter().filter(|e| e.n != a.entry.n).map(|e| part_path(&a.disk, e.n));
        others.filter(|p| p != esp).collect()
    }

    fn parts(&self) -> Vec<String> {
        self.at().map(|a| part_path(&a.disk, a.entry.n)).into_iter().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn homes_argument() {
        let karg = "systemd.mount-extra=UUID=ab:/var/home:btrfs:compress=zstd:1";
        assert_eq!(home_karg("btrfs", "ab").as_deref(), Ok(karg));
        assert_eq!(home_karg("ext4", "ab").as_deref(), Ok("systemd.mount-extra=UUID=ab:/var/home:ext4:defaults"));
        assert!(home_karg("vfat", "ab").is_err());
    }
}
