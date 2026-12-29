//! The systems' logos in the cache beside psboot ([`psboot_core::icon::keep`]), for psboot-stub's menu, which may not
//! read their roots: on a PC's own UEFI alone.
use crate::{Root, disk, log, scratch, uefi_stand_in};
use psboot_blk::root::{comes_and_goes, disk_of, is_on};
use psboot_core::{home, icon};
use psboot_formats::look::{Look, Looks};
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
    let stays = |r: &&Root| !comes_and_goes(&name(&r.dev)) || is_on(&name(&r.dev), &own);
    // Of a system's entries the first has it.
    let mut new: Vec<(&str, &[u8])> = vec![];
    for e in roots.iter().filter(stays).flat_map(|r| &r.entries).filter(|e| !e.look.own) {
        if let (Some(name), Some(icon)) = (&e.kept, &e.look.icon)
            && !new.iter().any(|(n, _)| n == name)
        {
            new.push((name, icon));
        }
    }
    let (there, mut new): (Vec<_>, _) = new.into_iter().partition(|(n, i)| icon::kept(at, n).as_deref() == Some(*i));
    new.retain(|(_, i)| icon::fits(at, i.len()).is_ok());
    let c = std::ffi::CString::new(scratch::CACHE).unwrap();
    if !new.is_empty() && disk::remount_rw_at(&c) {
        // The oldest go: first those there are, for a new time.
        for (name, icon) in there.into_iter().chain(new) {
            match icon::keep(at, name, Some(icon)) {
                Ok(false) => {}
                Ok(true) => log!("{name}: its logo kept on {}", dev.display()),
                Err(e) => log!("{name}: its logo not kept on {}: {e}", dev.display()),
            }
        }
    }
    from(at, roots);
    disk::umount(&c);
}

/// The entries of `roots` without a picture get their system's from the cache on `top`.
fn from(top: &Path, roots: &mut [Root]) {
    let mut looks = Looks::default();
    for e in roots.iter_mut().flat_map(|r| &mut r.entries).filter(|e| e.look.icon.is_none()) {
        let Some(name) = &e.kept else { continue };
        let kept = || Look { icon: icon::kept(top, name).map(Into::into), ..Default::default() };
        e.look.icon = looks.look(name, kept).icon;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use psboot_core::disk::Choice;
    use std::sync::Arc;

    #[test]
    fn one_picture_a_locked_system() {
        let top = std::env::temp_dir().join(format!("psboot-menu-logos-{}", std::process::id()));
        fs::create_dir_all(&top).unwrap();
        icon::keep(&top, "uuid=a", Some(b"<svg/>")).unwrap();
        let entry = |kept: &str| Choice { kept: Some(kept.into()), ..Default::default() };
        let entries = vec![entry("uuid=a"), entry("uuid=a"), entry("uuid=b")];
        let mut roots = [Root { dev: "/dev/null".into(), spec: "".into(), name: "".into(), entries, default: 0 }];
        from(&top, &mut roots);
        let icon = |n: usize| roots[0].entries[n].look.icon.as_ref();
        assert!(Arc::ptr_eq(icon(0).unwrap(), icon(1).unwrap()) && icon(2).is_none());
        fs::remove_dir_all(&top).unwrap();
    }
}
