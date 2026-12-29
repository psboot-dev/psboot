//! Which entries are versions of one system: a rollback image, another kernel.
use super::scan::{gpt_auto_root, node};
use crate::bls;
use psboot_formats::bls::{Entry, System, kept_as, options};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Looks a scan's systems up, each root= once.
#[derive(Default)]
pub(super) struct Systems {
    nodes: HashMap<String, String>,
    auto: Option<(PathBuf, Option<String>)>,
}

impl Systems {
    /// Entry `e`'s, titled `title`, on the file system `dev`; None for one on no disk of its own.
    pub fn of(&mut self, dev: &Path, title: &str, e: &Entry) -> Option<System> {
        let Systems { nodes, auto } = self;
        let auto = || auto_of(auto, dev);
        let known = |r: &String| node(r).map_or_else(|| r.clone(), |n| n.display().to_string());
        let node = |r: String| nodes.entry(r).or_insert_with_key(known).clone();
        System::of(title, e, auto, node, bls::var_of)
    }

    /// What names the system of entry `e`, on the file system `dev`, in a file's name ([`kept_as`]); None for a program.
    pub fn kept(&mut self, dev: &Path, e: &Entry) -> Option<String> {
        if e.program { None } else { kept_as(&options(e), || auto_of(&mut self.auto, dev)) }
    }
}

fn auto_of(auto: &mut Option<(PathBuf, Option<String>)>, dev: &Path) -> Option<String> {
    if auto.as_ref().is_none_or(|(d, _)| d != dev) {
        let root = gpt_auto_root(dev).and_then(|r| r.strip_prefix("root=").map(String::from));
        *auto = Some((dev.into(), root));
    }
    auto.as_ref()?.1.clone()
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
        assert_eq!(a.root, "UUID=psboot-none");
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
}
