//! psboot on a BIOS PC: uboot-shim on the disk its psboot.efi is on, started by the MBR (psboot_bios). Two ways
//! to psboot.efi, tried in this order: the MBR's code reads its blocks, on any controller but not from btrfs, and
//! U-Boot its path, from FAT, ext4 and btrfs on the controllers it has drivers for.
use crate::{OWN, Opts, REMOVABLE, Result, SYSTEM_EFI, bootvar, esp, given_esp, put, read, uboot, update};
use psboot_bios::{self as bios, App};
use psboot_blk::{gpt, root};
use psboot_chain::load::{self, Part};
use psboot_formats::gpt::crc32;
use std::fs::{self, File};
use std::os::fd::AsRawFd;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};

/// The boot sector before psboot's (psboot_bios::saved), in psboot's directory.
const BEFORE: &str = "psboot/boot-sector.old";
/// The drivers of the controllers U-Boot has one for too.
const DRIVERS: [&str; 8] = ["nvme", "ahci", "virtio_blk", "ata_piix", "ata_generic", "sdhci-pci", "usb-storage", "uas"];

/// Whether psboot.efi `data` starts from an MBR on this machine: no UEFI, or psboot's U-Boot in its place.
fn pc(data: &[u8]) -> bool {
    let uefi = Path::new("/sys/firmware/efi").exists();
    cfg!(target_arch = "x86_64") && (!uefi || uboot()) && update::machine_of(data).is_none()
}

/// The directory with EFI/psboot/psboot.efi, and what it is on.
pub struct Place {
    pub dir: PathBuf,
    disk: PathBuf,
    sector: u64,
    part: Part,
    partuuid: String,
    fs: String,
    /// `dir` on its file system, btrfs' from the top level: without the last `/`.
    on: String,
}

/// A line of mountinfo: the mount's root, its point, the file system's kind and device.
pub(crate) fn mount_of<'a>(mountinfo: &'a str, p: &str) -> Option<(String, String, &'a str, String)> {
    let plain = |s: &str| s.replace("\\040", " ").replace("\\011", "\t").replace("\\134", "\\");
    let lines = mountinfo.lines().filter_map(|l| {
        let (l, fs) = l.split_once(" - ")?;
        let (mut l, mut fs) = (l.split(' ').skip(3), fs.split(' '));
        Some((plain(l.next()?), plain(l.next()?), fs.next()?, plain(fs.next()?)))
    });
    // The longest, and of the same ones the last, which covers the others.
    lines.filter(|(_, at, ..)| Path::new(p).starts_with(at)).max_by_key(|(_, at, ..)| at.len())
}

/// `dir`'s place, on a partition of a disk.
fn place(dir: &Path) -> Result<Place> {
    let at = |e: std::io::Error| format!("{}: {e}", dir.display());
    let real = fs::canonicalize(dir).map_err(at)?;
    let name = real.to_str().ok_or("a path that is not UTF-8")?;
    let mountinfo = fs::read_to_string("/proc/self/mountinfo").map_err(at)?;
    let (top, point, fs, dev) = mount_of(&mountinfo, name).ok_or_else(|| format!("{name}: not in mountinfo"))?;
    let on = [top.trim_end_matches('/'), name[point.len()..].trim_matches('/')].join("/");
    let sys = fs::canonicalize(&dev).ok().and_then(|d| Some(Path::new("/sys/class/block").join(d.file_name()?)));
    let sys = sys.and_then(|s| fs::canonicalize(s).ok());
    let on_disk = sys.as_deref().and_then(bootvar::on_disk);
    let p = on_disk.ok_or_else(|| format!("{name} is on {dev}, not on a partition of a disk"))?;
    let gpt = gpt::table(&p.disk, p.sector).into_iter().find(|e| e.n == p.n).map(|e| e.uuid);
    let partuuid = match gpt {
        Some(uuid) => uuid,
        None => {
            let mut b = [0; 4];
            let r = File::open(&p.disk).and_then(|f| f.read_exact_at(&mut b, 0x1b8));
            r.map_err(|e| format!("{}: {e}", p.disk.display()))?;
            format!("{:08x}-{:02x}", u32::from_le_bytes(b), p.n)
        }
    };
    let part = Part::new(&partuuid, p.n, p.start, p.size).ok_or("a bad partition UUID")?;
    let on = on.trim_end_matches('/').to_string();
    Ok(Place { dir: dir.into(), disk: p.disk, sector: p.sector, part, partuuid, fs: fs.into(), on })
}

/// Where `psbootctl install` puts psboot for the MBR of `disk`, or of the disk that has psboot's MBR when none is
/// given; None where the firmware starts psboot without one.
pub fn target(o: &Opts, disk: Option<&str>, data: &[u8]) -> Result<Option<Place>> {
    if !pc(data) {
        let why = "psboot.efi starts by the firmware or its machine's loader here: psbootctl install, without a disk";
        return if disk.is_some() { Err(why.into()) } else { Ok(None) };
    }
    if o.removable && disk.is_none() {
        return Ok(None);
    }
    let boot = PathBuf::from("/boot");
    let mut dirs: Vec<PathBuf> = esp(o).into_iter().collect();
    if given_esp(o).is_none() && !dirs.contains(&boot) {
        dirs.push(boot);
    }
    let found: Vec<Result<Place>> = dirs.iter().map(|d| place(d)).collect();
    let Some(disk) = disk else {
        if let Some(p) = found.iter().position(|p| p.as_ref().is_ok_and(Place::is_installed)) {
            return found.into_iter().nth(p).unwrap().map(Some);
        }
        // An image's or another disk's ESP, or a U-Boot that finds psboot.efi itself.
        if given_esp(o).is_some() || uboot() {
            return Ok(None);
        }
        let p = found.into_iter().find_map(Result::ok);
        let d = p.map_or("<disk>".into(), |p| p.disk.display().to_string());
        return Err(format!(
            "no UEFI: psbootctl install {d}, to start psboot from that disk's MBR (--removable: none)"
        ));
    };
    let dev = fs::canonicalize(disk).map_err(|e| format!("{disk}: {e}"))?;
    let name = dev.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let whole = root::disk_of(&name);
    if whole != name {
        return Err(format!("{disk} is a partition; its disk is /dev/{whole}"));
    }
    let mut why = vec![];
    for p in found {
        match p {
            Ok(p) if p.disk == dev => return Ok(Some(p)),
            Ok(p) => why.push(format!("{} is on {}", p.dir.display(), p.disk.display())),
            Err(e) => why.push(e),
        }
    }
    Err(format!("{}: the boot code reads only its own disk", why.join(", ")))
}

/// The uboot-shim that comes with the psboot.efi `src`: beside it, in psboot/ of the zip it is in, or the package's.
fn shim(src: &Path) -> Result<Vec<u8>> {
    let zip = src.to_str().and_then(|s| s.strip_suffix(REMOVABLE)).map(|top| Path::new(top).join("psboot/uboot-shim"));
    let all = [Some(src.with_file_name("uboot-shim")), zip, Some(Path::new(SYSTEM_EFI).with_file_name("uboot-shim"))];
    match all.into_iter().flatten().find(|p| p.is_file()) {
        Some(p) => read(&p),
        None => Err(format!(
            "no uboot-shim beside {}: psboot-x86_64.zip has both (psbootctl install <unzipped>/{REMOVABLE} <disk>)",
            src.display()
        )),
    }
}

impl Place {
    fn open(&self, write: bool) -> Result<File> {
        File::options().read(true).write(write).open(&self.disk).map_err(|e| self.at(e))
    }

    fn at(&self, e: std::io::Error) -> String {
        format!("{}: {e}", self.disk.display())
    }

    fn file(&self) -> PathBuf {
        self.dir.join(OWN)
    }

    /// Of the command line in the boot code: this place.
    fn dir_option(&self) -> String {
        format!("psboot.dir=PARTUUID={}:{}/psboot", self.partuuid, self.on)
    }

    /// The boot code on its disk, where that is psboot's for this place.
    fn installed(&self) -> Option<Vec<u8>> {
        let b = bios::installed(&self.open(false).ok()?).ok()??;
        bios::line(&b).split_whitespace().any(|w| w == self.dir_option()).then_some(b)
    }

    fn is_installed(&self) -> bool {
        self.installed().is_some()
    }

    /// Before anything is written: whether the shim that comes with `src` has a place. Returns it.
    pub fn shim(&self, src: &Path) -> Result<Vec<u8>> {
        let s = shim(src)?;
        bios::fits(&self.open(false)?, self.sector, s.len()).map_err(|e| self.at(e))?;
        if !["vfat", "ext4", "xfs"].contains(&&*self.fs) {
            self.by_path()?;
        }
        Ok(s)
    }

    /// psboot.efi's blocks for the MBR's code, as the disk has them.
    fn blocks(&self, data: &[u8]) -> Result<App> {
        if self.fs == "btrfs" {
            return Err("btrfs moves its blocks".into());
        }
        let f = File::open(self.file()).map_err(|e| e.to_string())?;
        f.sync_all().map_err(|e| e.to_string())?;
        let (size, blocks) = fibmap(&f, data.len()).map_err(|e| format!("its blocks: {e}"))?;
        let app = App::new(data.len(), blocks, size / bios::SECTOR as u32, self.part.start);
        let app = app.map_err(|e| e.to_string())?;
        let disk = self.open(false)?;
        // Not what was read of the disk before.
        unsafe { libc::posix_fadvise(disk.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED) };
        match app.read(&disk) {
            Ok(b) if b == data => Ok(app),
            Ok(_) => Err("its blocks are not where the file system says".into()),
            Err(e) => Err(self.at(e)),
        }
    }

    /// Whether U-Boot can read psboot.efi.
    fn by_path(&self) -> Result {
        if !["vfat", "ext4", "btrfs"].contains(&&*self.fs) {
            return Err(format!("U-Boot reads no {}", self.fs));
        }
        let sys = Path::new("/sys/class/block").join(self.disk.file_name().unwrap_or_default());
        let sys = fs::canonicalize(&sys).map_err(|e| format!("{}: {e}", sys.display()))?;
        if self.fs == "btrfs" && devices(&self.disk, self.part.n) > 1 {
            return Err("U-Boot reads no btrfs over several devices".into());
        }
        let name = sys.file_name().unwrap_or_default().to_string_lossy();
        let drivers = sys.ancestors().filter_map(|d| fs::read_link(d.join("driver")).ok());
        let drivers: Vec<String> = drivers.filter_map(|d| Some(d.file_name()?.to_str()?.into())).collect();
        // An NVMe drive's namespace may be on no device (native multipath), a loop device's is a test's.
        let known =
            name.starts_with("nvme") || name.starts_with("loop") || drivers.iter().any(|d| DRIVERS.contains(&&**d));
        if !known || drivers.iter().any(|d| d == "vmd") {
            return Err(format!("U-Boot has no driver for the disk's controller ({})", drivers.join(", ")));
        }
        Ok(())
    }

    /// `shim` made the boot code for the psboot.efi here, and how that is read.
    fn code(&self, shim: &[u8]) -> Result<(Vec<u8>, String)> {
        let data = read(&self.file())?;
        let file = format!("{}/{OWN}", self.on).replace('/', "\\");
        let option = load::option("psboot", &self.part, &file, &[]);
        let option = option.iter().map(|b| format!("{b:02x}")).collect::<String>();
        let (blocks, path) = (self.blocks(&data), self.by_path());
        let mut line = self.dir_option();
        if blocks.is_ok() {
            line.push_str(&format!("\nefi_crc={:x}", crc32(&data)));
        }
        if path.is_ok() {
            line.push_str(&format!("\nbootopt={option}"));
        }
        let how = match (&blocks, &path) {
            (Ok(_), Ok(())) => "by its blocks, else by U-Boot".into(),
            (Ok(_), Err(e)) => format!("by its blocks only: {e}"),
            (Err(e), Ok(())) => format!("by U-Boot only: {e}"),
            (Err(a), Err(b)) => return Err(format!("{}: a BIOS cannot start it: {a}; {b}", self.file().display())),
        };
        let code = bios::code(shim, &line, blocks.ok().as_ref()).map_err(|e| e.to_string())?;
        Ok((code, how))
    }

    /// The boot code for the psboot.efi that is here now, on the disk; what was there before is kept for `remove`.
    pub fn write(&self, shim: &[u8]) -> Result {
        let _ = File::open(&self.dir).map(|f| unsafe { libc::syncfs(f.as_raw_fd()) });
        let (code, how) = self.code(shim)?;
        let disk = self.open(true)?;
        if bios::installed(&disk).map_err(|e| self.at(e))?.is_none() {
            let old = bios::saved(&disk, self.sector, code.len()).map_err(|e| self.at(e))?;
            put(&self.dir.join(BEFORE), &old)?;
        }
        bios::write(&disk, self.sector, &code).map_err(|e| self.at(e))?;
        pin(&self.file(), true);
        println!("{}: its MBR starts {}, {how}", self.disk.display(), self.file().display());
        Ok(())
    }
}

/// After an update of the psboot on `dir`: the boot code of its disk, where psboot.efi's blocks or the shim changed.
/// `src`: where the psboot.efi there comes from.
pub fn refresh(dir: &Path, src: Option<&Path>) -> Result {
    let Ok(p) = place(dir) else { return Ok(()) };
    let Some(have) = p.installed().filter(|_| p.file().is_file()) else { return Ok(()) };
    let shim = src.and_then(|s| shim(s).ok()).unwrap_or_else(|| have.clone());
    let (code, _) = p.code(&shim)?;
    if same(&have, &code) {
        pin(&p.file(), true);
        return Ok(());
    }
    p.write(&shim)
}

/// The boot code read from a disk and one to write: the first may end up to 15 bytes later.
fn same(have: &[u8], code: &[u8]) -> bool {
    have.len().abs_diff(code.len()) < 16 && have.iter().zip(code).all(|(a, b)| a == b)
}

/// Before psboot.efi goes from `dir`: the boot code that was there before psboot's.
pub fn undo(dir: &Path, force: bool) -> Result {
    let Ok(p) = place(dir) else { return Ok(()) };
    if p.is_installed() {
        let old = p.dir.join(BEFORE);
        let disk = p.disk.display();
        match fs::read(&old) {
            Ok(b) => bios::restore(&p.open(true)?, p.sector, &b).map_err(|e| p.at(e))?,
            Err(_) if force => println!("warning: {disk}'s MBR still starts psboot"),
            Err(e) => {
                let old = old.display();
                return Err(format!(
                    "{old}: {e}: install another boot loader on {disk} first (--force: remove anyway)"
                ));
            }
        }
        if fs::remove_file(&old).is_ok() {
            println!("{disk}: the boot code from before psboot");
        }
    }
    pin(&p.file(), false);
    Ok(())
}

/// What `status` says of the disk `dir` is on.
pub fn status(dir: &Path) -> Option<String> {
    let p = place(dir).ok()?;
    let have = p.installed()?;
    let how = match p.code(&have) {
        Ok((code, how)) if same(&have, &code) => how,
        Ok(_) => "but not as it is there now: psbootctl update".into(),
        Err(e) => e,
    };
    Some(format!("{}: its MBR starts {}, {how}", p.disk.display(), p.file().display()))
}

/// The devices of the btrfs on the partition `n` of `disk`.
fn devices(disk: &Path, n: u32) -> usize {
    let name = root::part_path(&disk.to_string_lossy(), n);
    let name = Path::new(&name).file_name().unwrap_or_default().to_owned();
    let all = fs::read_dir("/sys/fs/btrfs").into_iter().flatten().flatten().map(|d| d.path().join("devices"));
    let mine = all.filter(|d| d.join(&name).exists()).find_map(|d| fs::read_dir(d).ok());
    mine.map_or(1, |d| d.count())
}

/// A file's blocks on its partition: their size, and each one's number.
fn fibmap(f: &File, len: usize) -> std::io::Result<(u32, Vec<u64>)> {
    const FIBMAP: u32 = 1;
    const FIGETBSZ: u32 = 2;
    let ask = |what: u32, n: &mut libc::c_int| match unsafe { libc::ioctl(f.as_raw_fd(), what as _, n) } {
        0 => Ok(()),
        _ => Err(std::io::Error::last_os_error()),
    };
    let mut size = 0;
    ask(FIGETBSZ, &mut size)?;
    if size < bios::SECTOR as i32 {
        return Err(std::io::Error::other(format!("{size} bytes each")));
    }
    let blocks = (0..len.div_ceil(size as usize)).map(|i| {
        let mut n = i as libc::c_int;
        ask(FIBMAP, &mut n)?;
        // None: a hole, or one shared with another file.
        if n == 0 { Err(std::io::Error::other("one is nowhere")) } else { Ok(n as u32 as u64) }
    });
    Ok((size as u32, blocks.collect::<std::io::Result<_>>()?))
}

/// The immutable flag on psboot.efi, so that neither a defragmenter nor a copy over it moves or changes the blocks
/// the MBR knows; as extlinux does with ldlinux.sys. Not all file systems have it.
pub fn pin(p: &Path, on: bool) {
    const GET: u32 = 0x8008_6601;
    const SET: u32 = 0x4008_6602;
    const IMMUTABLE: libc::c_int = 0x10;
    let Ok(f) = File::open(p) else { return };
    let mut flags: libc::c_int = 0;
    unsafe {
        if libc::ioctl(f.as_raw_fd(), GET as _, &mut flags) != 0 || (flags & IMMUTABLE != 0) == on {
            return;
        }
        flags ^= IMMUTABLE;
        libc::ioctl(f.as_raw_fd(), SET as _, &flags);
    }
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

    #[test]
    fn boot_code_read_back_is_the_same() {
        let code = vec![1; 100];
        assert!(same(&[&code[..], &[0; 12]].concat(), &code));
        assert!(!same(&[&code[..], &[0; 16]].concat(), &code));
        assert!(!same(&[&code[..99], &[2]].concat(), &code));
    }
}
