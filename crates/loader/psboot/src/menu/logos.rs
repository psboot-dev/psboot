//! The systems' logos in the cache beside psboot ([`psboot_core::icon::keep`]), for psboot-stub's menu, which may not
//! read their roots: on a PC's own UEFI alone.
use crate::{Root, disk, log, scratch, uefi_stand_in};
use psboot_blk::root::{comes_and_goes, disk_of};
use psboot_core::{home, icon};
use psboot_rt::efivar;
use std::fs;
use std::path::Path;

/// The logos of `roots` kept, and those of the ones that are locked taken from there.
pub(super) fn cached(roots: &mut [Root]) {
    let entries = || roots.iter().flat_map(|r| &r.entries).filter(|e| e.kept.is_some());
    if entries().next().is_none() || !efivar::there() || uefi_stand_in() {
        return;
    }
    let Some(dev) = home::started_node() else { return };
    let at = Path::new(scratch::CACHE);
    if fs::create_dir_all(at).is_err() || disk::peek_at(&dev, scratch::CACHE, false).is_err() {
        return;
    }
    // Not of a drive that may not come again.
    let name = |d: &Path| d.file_name().and_then(|n| n.to_str()).map(String::from).unwrap_or_default();
    let own = disk_of(&name(&dev));
    let stays = |r: &&Root| !comes_and_goes(&name(&r.dev)) || disk_of(&name(&r.dev)) == own;
    // Of a system's entries the first has it.
    let mut new: Vec<(&str, &[u8])> = vec![];
    for e in roots.iter().filter(stays).flat_map(|r| &r.entries).filter(|e| !e.look.own) {
        if let (Some(name), Some(icon)) = (&e.kept, &e.look.icon)
            && !new.iter().any(|(n, _)| n == name)
        {
            new.push((name, icon));
        }
    }
    new.retain(|(n, i)| icon::kept(at, n).as_deref() != Some(*i) && icon::fits(at, i.len()).is_ok());
    let c = std::ffi::CString::new(scratch::CACHE).unwrap();
    if !new.is_empty() && disk::remount_rw_at(&c) {
        for (name, icon) in new {
            match icon::keep(at, name, Some(icon)) {
                Ok(_) => log!("{name}: its logo kept on {}", dev.display()),
                Err(e) => log!("{name}: its logo not kept on {}: {e}", dev.display()),
            }
        }
    }
    for e in roots.iter_mut().flat_map(|r| &mut r.entries).filter(|e| e.look.icon.is_none()) {
        e.look.icon = e.kept.as_ref().and_then(|n| icon::kept(at, n)).map(Into::into);
    }
    disk::umount(&c);
}
