//! Roots and their entries as the menu shows them.
use super::{Kind, System};
use crate::{bls, icon};
use psboot_blk::probe::Fs;
use psboot_blk::root::Part;
use psboot_formats::bls::loader_id;
use psboot_rt::MNT;
use std::path::{Path, PathBuf};

pub struct Root {
    pub dev: PathBuf,
    /// How psboot.root= names it.
    pub spec: String,
    pub name: String,
    /// In psboot.entry= order.
    pub entries: Vec<Choice>,
    /// The one of them that boots when none is asked for ([`bls::Mounted::default`]).
    pub default: usize,
}

impl Root {
    pub fn kind(&self) -> Kind {
        Kind::of(&self.dev)
    }
}

/// One of a root's entries as the menu offers it.
#[derive(Default)]
pub struct Choice {
    pub id: String,
    /// systemd-boot's name for it ([`loader_id`]).
    pub name: String,
    pub title: String,
    pub version: String,
    /// What it is a version of; None: only itself.
    pub system: Option<System>,
    pub look: icon::Look,
    /// Its logo's name in psboot's cache ([`icon::keep`]); None: not one to keep.
    pub kept: Option<String>,
    /// Its `uki-url`: what it boots is fetched from there.
    pub uki_url: Option<String>,
    /// Out of tries: LoaderEntryPreferred passes it over.
    pub bad: bool,
    /// An EFI program that is not Linux ([`psboot_formats::bls::Entry::program`]).
    pub program: bool,
}

/// How psboot.root= names a file system: PARTUUID=, else UUID=, else its node.
pub(super) fn spec(dev: &Path, part: Option<&Part>, f: &Fs) -> String {
    match part.filter(|p| !p.entry.uuid.is_empty()) {
        Some(p) => format!("PARTUUID={}", p.entry.uuid),
        None if !f.uuid.is_empty() => format!("UUID={}", f.uuid),
        None => dev.display().to_string(),
    }
}

/// How the menu names a file system: its label, else its partition's name, else its node.
pub fn name(dev: &Path, part: Option<&Part>, f: &Fs) -> String {
    let named = [f.label.as_str(), part.map_or("", |p| p.entry.name.as_str())].into_iter().find(|n| !n.is_empty());
    named.map_or_else(|| dev.display().to_string(), String::from)
}

/// A directory with BLS entries (fetched from the network, say) as a root, each entry looking like `look`.
pub fn dir_root(dir: &Path, name: &str, look: &icon::Look) -> Option<Root> {
    // An entry without a title is named by its file, as it is when the directory is on /mnt to boot it.
    let file = |c: &Path| Path::new(MNT).join(c.strip_prefix(dir).unwrap_or(c));
    let id = bls::Mounted(dir).entry_ids();
    let entries: Vec<Choice> = bls::Mounted(dir)
        .entries()
        .iter()
        .map(|(c, e)| Choice {
            id: id(c, e),
            name: loader_id(c, e),
            title: bls::title(&file(c), e),
            version: e.version.clone().unwrap_or_default(),
            system: None,
            look: look.clone(),
            kept: None,
            uki_url: e.uki_url.clone(),
            bad: e.tries.is_some_and(|t| t.0 == 0),
            program: e.program,
        })
        .collect();
    let spec = dir.display().to_string();
    (!entries.is_empty()).then(|| Root { dev: dir.into(), spec, name: name.into(), entries, default: 0 })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn a_directory_as_a_root() {
        let d = std::env::temp_dir().join(format!("psboot-dir-root-{}", std::process::id()));
        fs::create_dir_all(d.join("loader/entries")).unwrap();
        fs::write(d.join("loader/entries/t.conf"), "title T\nlinux /k\n").unwrap();
        fs::write(d.join("loader/entries/n.conf"), "linux /k\n").unwrap();
        let look = icon::Look::system("network", "Network", 0);
        let r = dir_root(&d, "Network", &look).unwrap();
        let got: Vec<_> = r.entries.iter().map(|e| (e.id.as_str(), e.title.as_str())).collect();
        assert_eq!(got, [("t", "T"), ("n", "/mnt/loader/entries/n.conf")]);
        assert_eq!((r.dev.as_path(), r.spec, r.name.as_str()), (d.as_path(), d.display().to_string(), "Network"));
        assert!(dir_root(&d.join("loader"), "Network", &look).is_none());
        fs::remove_dir_all(d).unwrap();
    }
}
