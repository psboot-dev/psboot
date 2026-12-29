//! How a root's entries look: read from the trees they boot.
use super::mount::{kind, peek_as, peek_subvolid, umount};
use super::scan::node;
use crate::{bls, icon};
use psboot_formats::bls::{Entry, options};
use psboot_formats::look;
use psboot_rt::{MNT, log, text};
use std::ffi::CStr;
use std::fs;
use std::path::{Path, PathBuf};

/// Where another root is mounted to look at it.
const OTHER: &CStr = c"/tmp/psboot-root";

/// The looks read in one scan: by device, subvolume, its id, tree and the UKI's os-release.
pub(super) type Looks = look::Looks<(PathBuf, [Option<String>; 4])>;

/// How the entry looks: from its own tree when that has an os-release, else from the root= it names (a root apart from
/// /boot, in a subvolume, on LVM, in an opened LUKS volume), mounted read-only for it.
pub(super) fn look(e: &Entry, dev: &Path, seen: &mut Looks) -> icon::Look {
    let opts = options(e);
    let rel = bls::tree_of(&opts);
    let (tree, uki) = (tree_on(Path::new(MNT), rel.as_deref()), e.osrel.as_deref());
    let released = tree.as_deref().is_some_and(icon::has_release);
    let other = (!released).then(|| bls::root_of(&opts).and_then(node)).flatten().filter(|d| d != dev);
    let tree = tree.unwrap_or_else(|| MNT.into());
    // A root's entries mostly name the one tree: it is read once.
    let named = rel.clone().or_else(|| bls::mounted_tree_of(&opts));
    let key = |d: &Path, subvol: Option<&str>, id: Option<&str>| {
        (d.to_path_buf(), [subvol.map(String::from), id.map(String::from), named.clone(), uki.map(String::from)])
    };
    let own = key(dev, None, None);
    let Some(d) = other else { return seen.look(own, || look_on(Path::new(MNT), rel.as_deref(), &opts, uki)) };
    let (subvol, id) = match bls::subvolume_of(&opts) {
        Some(bls::Subvolume::Name(n)) => (Some(n), None),
        Some(bls::Subvolume::Id(n)) => (None, Some(n)),
        None => (None, None),
    };
    let key = key(&d, subvol, id);
    if let Some(l) = seen.get(&key) {
        return l.clone();
    }
    fs::create_dir_all(text(OTHER)).ok();
    let mounted = match id {
        Some(id) => peek_subvolid(&d, OTHER, id, kind(&d)),
        None => peek_as(&d, OTHER, subvol.is_some(), kind(&d)),
    };
    if let Err(e) = mounted {
        psboot_rt::debug!("{}: not mounted to read how its entries look ({e})", d.display());
        return seen.look(own, || icon::look(Path::new(MNT), &tree, uki));
    }
    let Some(top) = tree_on(Path::new(text(OTHER)), subvol) else {
        umount(OTHER);
        return seen.look(own, || icon::look(Path::new(MNT), &tree, uki));
    };
    let l = seen.look(key, || look_on(&top, rel.as_deref(), &opts, uki));
    umount(OTHER);
    l
}

/// The directory `rel` (a tree or a subvolume an entry names) of the root at `top`, as the root sees it, never
/// out of it; the root itself without one. None when it is not there.
fn tree_on(top: &Path, rel: Option<&str>) -> Option<PathBuf> {
    let Some(rel) = rel else { return Some(top.into()) };
    crate::rooted::real(top, rel).inspect_err(|e| psboot_rt::debug!("{}: {rel}: {e}", top.display())).ok()
}

/// How the entry's tree on the root at `top` looks: `rel` ([`bls::tree_of`]), else the tree a layout mounts
/// ([`bls::read_tree`]); else the root.
fn look_on(top: &Path, rel: Option<&str>, args: &[String], uki: Option<&str>) -> icon::Look {
    let mut look = None;
    let mounted = match rel {
        None => bls::read_tree(top, args, &mut |tree| look = Some(icon::look(Path::new(MNT), tree, uki))),
        Some(_) => None,
    };
    match (mounted, look) {
        (None, _) => icon::look(Path::new(MNT), &tree_on(top, rel).unwrap_or_else(|| top.into()), uki),
        (Some(Err(e)), _) => {
            log!("{e}; its look is the root's");
            icon::look(Path::new(MNT), top, uki)
        }
        (Some(Ok(())), l) => l.unwrap_or_else(|| icon::look(Path::new(MNT), top, uki)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_entrys_tree_is_in_its_root() {
        let d = std::env::temp_dir().join(format!("psboot-tree-on-{}", std::process::id()));
        let root = d.join("root");
        fs::create_dir_all(root.join("a/tree")).unwrap();
        fs::create_dir_all(d.join("outside")).unwrap();
        assert_eq!(tree_on(&root, None), Some(root.clone()));
        assert_eq!(tree_on(&root, Some("/a/tree")), Some(root.join("a/tree")));
        assert_eq!(tree_on(&root, Some("../outside")), None);
        fs::remove_dir_all(&d).unwrap();
    }
}
