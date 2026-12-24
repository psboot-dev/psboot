//! Which entries are versions of one system: a rollback image, another kernel.
use super::scan::{gpt_auto_root, node};
use crate::bls;
use psboot_formats::bls::{Entry, options};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// The system an entry boots: entries with the same one share a root, and are one in the menu.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct System {
    /// Its root's node, else as root= names it.
    pub root: PathBuf,
    /// Its /var on that root, where a [`bls::Layout`] knows it: that of the images of one install.
    pub var: Option<String>,
    /// The subvolume it is in, a snapshot's the one it is of.
    pub subvol: String,
    /// Its title, when nothing but the disk it is on says what its root is.
    pub name: String,
}

/// Looks a scan's systems up, each root= once.
#[derive(Default)]
pub(super) struct Systems {
    nodes: HashMap<String, PathBuf>,
    auto: Option<(PathBuf, Option<String>)>,
}

impl Systems {
    /// Entry `e`'s, titled `title`, on the file system `dev`; None for one on no disk of its own.
    pub fn of(&mut self, dev: &Path, title: &str, e: &Entry) -> Option<System> {
        if e.program || e.uki_url.is_some() {
            return None;
        }
        let options = options(e);
        let named = value(&options, "root=").map(String::from);
        let root = match &named {
            Some(r) => r.clone(),
            None => self.auto(dev)?,
        };
        if !on_disk(&root) {
            return None;
        }
        let root = self.nodes.entry(root).or_insert_with_key(|r| node(r).unwrap_or_else(|| r.into())).clone();
        let var = bls::var_of(&options);
        let name = if named.is_none() && var.is_none() { title.into() } else { String::new() };
        Some(System { root, var, subvol: subvol(&options), name })
    }

    fn auto(&mut self, dev: &Path) -> Option<String> {
        if self.auto.as_ref().is_none_or(|(d, _)| d != dev) {
            self.auto = Some((dev.into(), gpt_auto_root(dev).and_then(|r| r.strip_prefix("root=").map(String::from))));
        }
        self.auto.as_ref()?.1.clone()
    }
}

fn value<'a>(options: &'a [String], key: &str) -> Option<&'a str> {
    options.iter().rev().find_map(|a| a.strip_prefix(key))
}

/// Whether root= names a file system of a disk's, not a live image, an initramfs or a server.
fn on_disk(root: &str) -> bool {
    const TAGS: [&str; 6] = ["UUID=", "PARTUUID=", "LABEL=", "PARTLABEL=", "ZFS=", "zfs:"];
    // In memory, or a server's.
    const NOT: [&str; 4] = ["nfs", "ram", "zram", "nbd"];
    let of =
        |name: &str| !NOT.iter().any(|n| name.strip_prefix(n).is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit())));
    TAGS.iter().any(|t| root.starts_with(t)) || root.strip_prefix("/dev/").is_some_and(of)
}

/// The subvolume of rootflags=, by its name, else `id:` and its number.
fn subvol(options: &[String]) -> String {
    let flags = value(options, "rootflags=").unwrap_or_default();
    let flag = |k: &str| flags.split(',').find_map(|o| o.strip_prefix(k));
    let Some(name) = flag("subvol=") else {
        return flag("subvolid=").map(|id| format!("id:{id}")).unwrap_or_default();
    };
    // Snapper's snapshots of a subvolume are in its .snapshots.
    let of = name.split('/').filter(|d| !d.is_empty()).take_while(|d| *d != ".snapshots");
    of.collect::<Vec<_>>().join("/")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(options: &str) -> Entry {
        Entry { options: vec![options.into()], ..Default::default() }
    }

    #[test]
    fn one_system_a_root_and_subvolume() {
        let mut s = Systems::default();
        let mut of = |options: &str| s.of(Path::new("/dev/psboot-none"), "Linux", &entry(options));
        let a = of("root=UUID=psboot-none ro").unwrap();
        assert_eq!(a.root, Path::new("UUID=psboot-none"));
        assert_eq!(of("root=UUID=psboot-none quiet"), Some(a.clone()));
        assert_ne!(of("root=UUID=psboot-other"), Some(a.clone()));
        let sub = of("root=UUID=psboot-none rootflags=subvol=root,compress=zstd:1");
        assert_ne!(sub, Some(a));
        assert_eq!(of("root=UUID=psboot-none rootflags=subvol=/root"), sub);
        assert_ne!(of("root=UUID=psboot-none rootflags=subvol=home2"), sub);
        // A number alone is no name.
        assert_eq!(of("root=UUID=psboot-none rootflags=subvolid=256,subvol=root"), sub);
        let id = of("root=UUID=psboot-none rootflags=subvolid=256");
        assert_eq!(id.as_ref().unwrap().subvol, "id:256");
        assert_ne!(id, of("root=UUID=psboot-none rootflags=subvol=256"));
        assert_eq!(of(""), None);
    }

    #[test]
    fn roots_on_a_disk() {
        for root in [
            "UUID=x",
            "PARTUUID=x",
            "LABEL=x",
            "PARTLABEL=x",
            "ZFS=pool/root",
            "zfs:pool/root",
            "/dev/sda1",
            "/dev/mapper/ram",
            "/dev/mapper/nbd-root",
        ] {
            assert!(on_disk(root), "{root}");
        }
        for root in ["", "live:CDLABEL=x", "nfs:server:/x", "/dev/nfs", "/dev/ram0", "/dev/zram0", "/dev/nbd0"] {
            assert!(!on_disk(root), "{root}");
        }
    }

    #[test]
    fn a_snapshot_is_of_its_subvolume() {
        let of = |s: &str| subvol(&[format!("rootflags=subvol={s}")]);
        assert_eq!((of("@/.snapshots/12/snapshot"), of("/@/.snapshots/3/snapshot")), ("@".into(), "@".into()));
        assert_eq!((of("@"), of("/"), of(".snapshots/1/snapshot")), ("@".into(), "".into(), "".into()));
        assert_eq!(of("data.snapshots/x"), "data.snapshots/x");
    }
}
