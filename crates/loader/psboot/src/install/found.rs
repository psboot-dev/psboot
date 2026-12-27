//! The drives of this machine, as the screens are made of them.
use super::model::Found;
use crate::stores::{part_node, stores_on};
use psboot_blk::drives::Drive;
use psboot_core::home;

/// The drives and their image stores.
pub(crate) fn found() -> Found {
    let f = drives();
    let layouts = f.drives.iter().flat_map(stores_on).collect();
    Found { layouts, ..f }
}

/// The same with no image store read.
pub(super) fn drives() -> Found {
    let drives = psboot_blk::drives::list();
    let esp = esp();
    let running = running(&drives, home::holds_own_dir, esp.as_deref());
    let home = drives.iter().flat_map(nodes).filter(|n| home::is(std::path::Path::new(n))).collect();
    Found { drives, running, home, esp, ..Found::default() }
}

/// The partition psboot was started from, as a device.
pub(super) fn esp() -> Option<String> {
    let spec = psboot_core::home::started_on()?;
    Some(psboot_core::disk::node(&spec)?.display().to_string())
}

/// The nodes of drive `d` and of its partitions.
fn nodes(d: &Drive) -> impl Iterator<Item = String> {
    let parts: Vec<String> = d.parts.iter().map(|p| part_node(&d.name, p.n)).collect();
    std::iter::once(format!("/dev/{}", d.name)).chain(parts)
}

/// Of `drives`, the ones psboot's directory is on (`dir_on`) and the one with `esp`, the partition psboot was
/// loaded from.
pub(super) fn running(drives: &[Drive], dir_on: impl Fn(&str) -> bool, esp: Option<&str>) -> Vec<String> {
    let loaded = |d: &Drive| esp.is_some_and(|e| nodes(d).any(|n| n == e));
    drives.iter().filter(|d| dir_on(&d.name) || loaded(d)).map(|d| d.name.clone()).collect()
}
