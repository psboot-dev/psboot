//! The logo of the system psbootctl runs on, kept beside psboot for psboot-stub's menu: the firmware may have no driver
//! for the root it is on.
use crate::uboot;
use psboot_blk::{mounts::mount_of, root::Disks, root::Sysfs};
use psboot_core::icon;
use psboot_formats::bls::kept_as;
use psboot_rt::efivar;
use std::fs;
use std::path::Path;

/// Keeps it on `esp`. Only where psboot-stub shows a menu: under a PC's UEFI.
pub fn keep(esp: &Path) {
    if !efivar::there() || uboot() {
        return;
    }
    let options: Vec<String> = psboot_rt::kernel_cmdline().split_whitespace().map(String::from).collect();
    let Some(name) = kept_as(&options, root_part) else { return };
    let look = icon::look(Path::new("/"), Path::new("/"), None);
    match icon::keep(esp, &name, look.icon.as_deref().filter(|_| !look.own)) {
        Ok(true) => println!("{}: the system's logo kept for the menu", esp.display()),
        Ok(false) => {}
        Err(e) => println!("{}: the system's logo not kept for the menu: {e}", esp.display()),
    }
}

/// The partition of the system's root, as an entry without a root= has it.
fn root_part() -> Option<String> {
    let mountinfo = fs::read_to_string("/proc/self/mountinfo").ok()?;
    let dev = fs::canonicalize(mount_of(&mountinfo, "/sysroot")?.dev).ok()?;
    Sysfs.partitions().into_iter().find(|p| p.dev == dev).map(|p| format!("PARTUUID={}", p.entry.uuid))
}
