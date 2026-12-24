//! The drives of this machine and the catalog, as the screens are made of them.
use super::model::Found;
#[cfg(feature = "net")]
use super::net;
use super::update;
use crate::stores::{part_node, stores_on};
use psboot_blk::drives::Drive;
use psboot_core::home;
#[cfg(feature = "net")]
use psboot_images::catalog;

/// The most the catalog may have.
#[cfg(feature = "net")]
const JSON_MAX: u64 = 4 << 20;

/// The drives, their image stores and, with a network and `catalog`, the catalog.
pub(crate) fn found(catalog: bool) -> Found {
    let f = drives(catalog);
    let layouts = f.drives.iter().flat_map(stores_on).collect();
    Found { layouts, ..f }
}

/// The same with no image store read.
pub(super) fn drives(catalog: bool) -> Found {
    let catalog = if catalog { catalog_now() } else { None };
    let drives = psboot_blk::drives::list();
    let esp = update::esp();
    let running = running(&drives, home::holds_own_dir, esp.as_deref());
    let home = drives.iter().flat_map(nodes).filter(|n| home::is(std::path::Path::new(n))).collect();
    Found { drives, running, home, esp, catalog, ..Found::default() }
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

#[cfg(feature = "net")]
fn catalog_now() -> Option<Result<Vec<u8>, String>> {
    use std::fs;
    net()?;
    let to = std::path::Path::new(crate::scratch::CATALOG);
    let got =
        crate::network::download(catalog::URL, to, JSON_MAX, &[]).and_then(|_| fs::read(to).map_err(|e| e.to_string()));
    let _ = fs::remove_file(to);
    Some(got)
}

#[cfg(not(feature = "net"))]
fn catalog_now() -> Option<Result<Vec<u8>, String>> {
    None
}
