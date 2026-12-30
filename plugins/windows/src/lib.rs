//! A psboot plugin: WIMs, VHD(X)s and Windows' installer ISOs that the file browser hands it, started once by the
//! firmware after a restart. Real UEFI only. An installed Windows is psboot's own item.
#![cfg_attr(not(test), no_std)]
extern crate alloc;
use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;
pub mod bcd;

use psboot_efiboot::{self as efi, Part, Source, VARS, Vars, magic, within};
use psboot_plugin::{self as host, Item, Picked, Root};
use rustix::fs::Mode;

const BOOTMGR: &str = "EFI/Microsoft/Boot/bootmgfw.efi";
/// The file systems Windows starts a VHD from.
const NTFS: [u64; 2] = [magic::NTFS, magic::NTFS3];

#[derive(Clone)]
struct Found {
    dev: String,
    part: Part,
}

/// What it found, once asked.
struct Windows(efi::Cached<Vec<Found>>);

static WINDOWS: Windows = Windows(efi::Cached::new());

psboot_plugin::plugin!(WINDOWS);

impl Windows {
    fn found(&self) -> Vec<Found> {
        self.0.get(|| if efi::here() { look() } else { Vec::new() })
    }
}

impl host::Plugin for Windows {
    fn scanned(&self, _roots: &[Root]) {
        self.0.clear();
    }

    fn offers(&self, file: &str) -> Option<Item> {
        (efi::here() && target(file)? == Target::Setup).then(|| Item {
            title: "Install Windows".into(),
            sub: "Windows Setup".into(),
            icon: "windows".into(),
            ..Default::default()
        })
    }

    fn open(&self, file: &str) -> Option<Picked> {
        let target = target(file)?;
        let e =
            if efi::here() { start(&self.found(), file, target) } else { "needs the PC's own UEFI firmware".into() };
        host::tell("Cannot start Windows", &e);
        Some(Picked::Nothing)
    }
}

/// The FAT partitions with Windows' boot manager.
fn look() -> Vec<Found> {
    let mut found = Vec::new();
    for d in host::disks().into_iter().filter(|d| d.fs == "vfat") {
        let Some((part, _)) = efi::partition(&d.dev) else { continue };
        if host::mount(&d.dev).is_ok_and(|top| rustix::fs::stat(format!("{top}/{BOOTMGR}")).is_ok()) {
            host::log(&format!("windows: {BOOTMGR} on {}", d.dev));
            found.push(Found { dev: d.dev, part });
        }
    }
    found
}

/// What a file handed over starts as.
#[derive(Clone, Copy, PartialEq)]
enum Target {
    /// Windows PE, from RAM.
    Wim,
    Vhd,
    /// Windows' installer ISO.
    Setup,
}

const TARGETS: [(&str, Target); 4] =
    [("wim", Target::Wim), ("vhd", Target::Vhd), ("vhdx", Target::Vhd), ("iso", Target::Setup)];

/// What `file` starts as, by its name; an ISO is Windows' installer or not one of these.
fn target(file: &str) -> Option<Target> {
    let ext = file.rsplit_once('.')?.1;
    let target = TARGETS.iter().find(|(e, _)| e.eq_ignore_ascii_case(ext))?.1;
    (target != Target::Setup || host::mount(file).is_ok_and(|top| installer(&top))).then_some(target)
}

/// Whether the ISO mounted on `top` is Windows' installer.
fn installer(top: &str) -> bool {
    let has = |p: &str| efi::find_any_case(top, p).is_some();
    has(BOOT_WIM) && ["install.wim", "install.esd", "install.swm"].iter().any(|f| has(&format!("sources/{f}")))
}

/// The files on psboot-stub's FAT disk, the boot manager first.
type Disk = Vec<(&'static str, Source)>;

const BCD: &str = "EFI/Microsoft/Boot/BCD";
const SDI: &str = "boot/boot.sdi";
const BOOT_WIM: &str = "sources/boot.wim";
/// The BCD's device for [`BOOT_WIM`].
const RAMDISK: bcd::Dev = bcd::Dev::Ramdisk(&bcd::Dev::Boot, "\\sources\\boot.wim");
/// Where Windows keeps a boot.sdi, for a WIM without one next to it.
const SDI_ON_WINDOWS: [&str; 3] =
    ["Windows/Boot/DVD/EFI/boot.sdi", "Recovery/WindowsRE/boot.sdi", "Windows/Boot/PXE/boot.sdi"];

/// Starts `file` as `target` after a restart, from a read-only FAT disk psboot-stub makes: returns why it did not.
fn start(found: &[Found], file: &str, target: Target) -> String {
    let disk = match target {
        Target::Wim => wim(found, file),
        Target::Vhd => vhd(found, file),
        Target::Setup => setup(file),
    };
    efi::restart_after(|| {
        disk.and_then(|d| efi::Files(&d).set(&Vars(VARS)))?;
        let through = if target == Target::Setup { "its Windows Setup" } else { "Windows' boot manager" };
        Ok(format!("{file} through {through}"))
    })
}

/// The boot manager of the PC's Windows, and a BCD that starts `dev` as `title`.
fn manager(found: &[Found], title: &str, dev: &bcd::Dev) -> Result<Disk, String> {
    let w = found.first().ok_or("no Windows on this PC to take its boot manager from")?;
    let top = host::mount(&w.dev)?;
    let mgr = efi::extents(&format!("{top}/{BOOTMGR}"))?;
    Ok(vec![(BOOTMGR, Source::On(w.part.clone(), mgr)), (BCD, Source::Bytes(bcd::store(title, dev)?))])
}

/// The file's name without its extension.
fn title(file: &str) -> &str {
    let name = file.rsplit('/').next().unwrap_or(file);
    name.rsplit_once('.').map_or(name, |n| n.0)
}

fn wim(found: &[Found], file: &str) -> Result<Disk, String> {
    let mut disk = manager(found, title(file), &RAMDISK)?;
    let sdi = sdi(file).ok_or("no boot.sdi next to it or on Windows' partitions")?;
    let (sdi_part, sdi) = on_partition(&sdi)?;
    let (part, wim) = on_partition(file)?;
    disk.extend([(SDI, Source::On(sdi_part, sdi)), (BOOT_WIM, Source::On(part, wim))]);
    Ok(disk)
}

fn vhd(found: &[Found], file: &str) -> Result<Disk, String> {
    let (dev, mnt) = efi::device(file).ok_or("not on a disk partition")?;
    if !NTFS.contains(&efi::fs_type(file)) {
        return Err("Windows starts VHDs only from NTFS".into());
    }
    let path = file.strip_prefix(&mnt).ok_or("not under its mount point")?.replace('/', "\\");
    manager(found, title(file), &bcd::Dev::Vhd(&partition(&dev)?, &path))
}

/// The partition a file is on and where the file is there.
fn on_partition(file: &str) -> Result<(Part, Vec<(u64, u64)>), String> {
    let (dev, _) = efi::device(file).ok_or(format!("{file}: not on a disk partition"))?;
    let (part, _) = efi::partition(&dev).ok_or(format!("{dev}: not a partition the firmware knows"))?;
    Ok((part, efi::extents(file)?))
}

/// A partition as the BCD names it: GPT by its and its disk's GUIDs, MBR by its offset and the disk's signature.
fn partition(dev: &str) -> Result<bcd::Dev<'static>, String> {
    let (part, _) = efi::partition(dev).ok_or(format!("{dev}: not a partition the firmware knows"))?;
    let (disk, sector, _) = efi::disk(dev).ok_or(format!("{dev}: no disk"))?;
    named(&part, &disk, sector)
}

/// [`partition`] of `part`, on `disk` with blocks of `sector` bytes.
fn named(part: &Part, disk: &str, sector: u64) -> Result<bcd::Dev<'static>, String> {
    let mut id = [0; 16];
    if part.gpt {
        // The GPT header's disk GUID, at 56 in LBA 1.
        let fd = rustix::fs::open(disk, rustix::fs::OFlags::RDONLY | rustix::fs::OFlags::CLOEXEC, Mode::empty())
            .map_err(|e| format!("{disk}: {e}"))?;
        if rustix::io::pread(&fd, &mut id, sector + 56).ok() != Some(16) {
            return Err(format!("{disk}: cannot read its GPT"));
        }
        Ok(bcd::Dev::Part { gpt: true, part: part.sig, disk: id })
    } else {
        let mut at = [0; 16];
        at[..8].copy_from_slice(&(part.start * sector).to_le_bytes());
        id[..4].copy_from_slice(&part.sig[..4]);
        Ok(bcd::Dev::Part { gpt: false, part: at, disk: id })
    }
}

/// boot.sdi, which a WIM boots with: next to it, else from Windows' own partitions.
fn sdi(file: &str) -> Option<String> {
    let dir = file.rsplit_once('/').map_or(".", |d| d.0);
    efi::find_any_case(dir, "boot.sdi").or_else(|| {
        host::disks().into_iter().filter(|d| d.fs == "ntfs" || d.fs == "ntfs3").find_map(|d| {
            let top = host::mount(&d.dev).ok()?;
            SDI_ON_WINDOWS.into_iter().find_map(|p| efi::find_any_case(&top, p))
        })
    })
}

/// psboot's installer helper (winpe/): psboot-stub makes it boot.wim's winpeshl.exe, which mounts the ISO.
const HELPER: &str = "/usr/lib/psboot/winpe.exe";
/// The longest ISO path the helper takes: its buffer of 1024 UTF-16 units holds a drive (`D:`) and a NUL too.
const HELPER_PATH: usize = 1021;

/// Windows Setup from the installer ISO `file`: its boot manager, a BCD of the plugin's, boot.sdi and its boot.wim
/// with the helper in it.
fn setup(file: &str) -> Result<Disk, String> {
    let top = host::mount(file)?;
    let at = |p: &str| efi::find_any_case(&top, p).ok_or(format!("not Windows' installer: no {p}"));
    let wim = at(BOOT_WIM)?;
    let (sdi, loader) = (at(SDI)?, at(efi::REMOVABLE_LOADER)?);
    let (dev, mnt) = efi::device(file).ok_or("not on a disk partition")?;
    if ![magic::MSDOS, magic::EXFAT, magic::NTFS, magic::NTFS3].contains(&efi::fs_type(file)) {
        return Err("Windows Setup reads the ISO only from FAT, exFAT or NTFS".into());
    }
    let (part, iso) = on_partition(file)?;
    let piece = |p: &str| -> Result<Vec<(u64, u64)>, String> {
        let (off, len) = efi::block(p)?;
        within(&iso, off, len).ok_or(format!("{p}: not in the ISO"))
    };
    let (wim, sdi, loader) = (piece(&wim)?, piece(&sdi)?, piece(&loader)?);
    efi::check_magic(&dev, &loader, 0, b"MZ")?;
    efi::check_magic(&dev, &wim, 0, b"MSWIM")?;
    let helper = host::read_file(HELPER, usize::MAX).map_err(|_| "psboot has no installer helper (winpe.exe)")?;
    let path = file.strip_prefix(&mnt).ok_or("not under its mount point")?.replace('/', "\\");
    if path.encode_utf16().count() > HELPER_PATH {
        return Err("the ISO's path is too long for Windows Setup's helper".into());
    }
    let mut program = helper;
    program.extend(psboot_wim::trailer::params(file_size(file), &path));
    Ok(vec![
        (BOOTMGR, Source::On(part.clone(), loader)),
        (BCD, Source::Bytes(bcd::store("Windows Setup", &RAMDISK)?)),
        (SDI, Source::On(part.clone(), sdi)),
        (BOOT_WIM, Source::Wim(part, wim, program)),
    ])
}

fn file_size(p: &str) -> u64 {
    rustix::fs::stat(p).map_or(0, |s| s.st_size as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partitions() {
        let disk = std::env::temp_dir().join(format!("psboot-windows-disk-{}", std::process::id()));
        let d = disk.to_str().unwrap();
        for sector in [512, 4096] {
            let mut b = vec![0; 2 * sector];
            b[sector + 56..sector + 72].copy_from_slice(b"the disk's GUID.");
            std::fs::write(&disk, &b).unwrap();
            let part = Part::new("0b7e2c7a-5d2f-4b9e-8c1a-6f3e2d1c0b9a", 1, 2048, 204800).unwrap();
            let Ok(bcd::Dev::Part { gpt: true, part, disk: id }) = named(&part, d, sector as u64) else { panic!() };
            assert_eq!((&part[..4], &id), (&[0x7a, 0x2c, 0x7e, 0x0b][..], b"the disk's GUID."));
        }
        std::fs::write(&disk, [0; 100]).unwrap();
        let part = Part::new("0b7e2c7a-5d2f-4b9e-8c1a-6f3e2d1c0b9a", 1, 2048, 204800).unwrap();
        assert!(named(&part, d, 512).is_err());
        std::fs::remove_file(&disk).unwrap();
        // MBR: the byte offset, above 4 GiB here, and the disk's signature.
        let part = Part::new("a1b2c3d4-01", 1, 0x0100_0800, 204800).unwrap();
        let Ok(bcd::Dev::Part { gpt: false, part, disk }) = named(&part, d, 512) else { panic!() };
        assert_eq!(u128::from_le_bytes(part), 0x2_0010_0000);
        assert_eq!(u128::from_le_bytes(disk), 0xa1b2_c3d4);
    }

    #[test]
    fn what_windows_installer_looks_like() {
        let dir = std::env::temp_dir().join(format!("psboot-windows-iso-{}", std::process::id()));
        let top = dir.to_str().unwrap();
        std::fs::create_dir_all(dir.join("SOURCES")).unwrap();
        std::fs::write(dir.join("SOURCES/BOOT.WIM"), "").unwrap();
        assert!(!installer(top), "Windows PE alone installs nothing");
        std::fs::write(dir.join("SOURCES/Install.esd"), "").unwrap();
        assert!(installer(top));
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(target("/a/b.VHDX") == Some(Target::Vhd) && target("/a/b.txt").is_none());
    }

    /// Windows' boot manager finds what the BCD names on psboot-stub's disk only by these paths.
    #[test]
    fn the_ramdisk_s_files_are_where_the_bcd_says() {
        let bcd = bcd::store("Windows Setup", &RAMDISK).unwrap();
        for file in [SDI, BOOT_WIM] {
            let path: Vec<u8> =
                format!("\\{}\0", file.replace('/', "\\")).encode_utf16().flat_map(u16::to_le_bytes).collect();
            assert!(bcd.windows(path.len()).any(|w| w == path), "{file}");
        }
    }
}
