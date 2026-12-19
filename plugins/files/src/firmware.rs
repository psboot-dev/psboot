//! An ISO image the firmware starts after a restart, as a CD, through psboot-stub ([`Chain`]); real UEFI only.
use super::*;
use psboot_efiboot::{self as efi, Chain, VARS, Vars, block, extents};

/// The image's EFI boot loader, mounted on `mnt`, in whatever case its names are.
fn loader(mnt: &str) -> Option<String> {
    efi::find_any_case(mnt, efi::REMOVABLE_LOADER).and_then(|p| inside(mnt, &p)).filter(|p| is_file(p))
}

/// The windows plugin's file, which psboot loads from [`host::DIR`].
const WINDOWS_PLUGIN: &str = "windows.so";

/// Whether the image mounted on `mnt` is Windows' installer, and the windows plugin is there to start it here.
pub fn windows_setup(mnt: &str) -> bool {
    let has = |p: &str| efi::find_any_case(mnt, p).is_some();
    efi::here()
        && is_file(&format!("/{}/{WINDOWS_PLUGIN}", host::DIR))
        && has("sources/boot.wim")
        && ["install.wim", "install.esd", "install.swm"].iter().any(|f| has(&format!("sources/{f}")))
}

/// Whether the image mounted on `mnt` boots that way here.
pub fn can(mnt: &str) -> bool {
    efi::here() && loader(mnt).is_some()
}

/// Starts `iso` on `d`, mounted on `mnt`: returns why it did not.
pub fn boot(d: &Disk, iso: &str, mnt: &str) -> String {
    host::busy(&format!("Finding {} on {}", name(iso), d.dev));
    let set = || {
        let (part, _) = efi::partition(&d.dev).ok_or("not on a partition")?;
        let extents = extents(iso)?;
        let file = block(&loader(mnt).ok_or("no EFI boot loader")?)?;
        check(&d.dev, iso, &extents, file.0)?;
        Chain { part: &part, size: size_of(iso), file, extents: &extents }.set(&Vars(VARS))
    };
    efi::restart_after(|| {
        set().inspect_err(|e| host::log(&format!("cannot start {} through the firmware: {e}", name(iso))))?;
        Ok(format!("{} through the firmware", name(iso)))
    })
}

/// Whether the boot loader starts at `file` in `iso`, and there on `dev` through `extents`.
fn check(dev: &str, iso: &str, extents: &[(u64, u64)], file: u64) -> Result<(), String> {
    let mz = || {
        let fd = fs::open(iso, OFlags::RDONLY | OFlags::CLOEXEC, Mode::empty()).ok()?;
        let mut b = [0; 2];
        (rustix::io::pread(&fd, &mut b, file).ok()? == 2 && b == *b"MZ").then_some(())
    };
    mz().ok_or(format!("{}: no EFI program at {file}", name(iso)))?;
    efi::check_magic(dev, extents, file, b"MZ")
}
