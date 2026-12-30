//! How an entry looks in the menu.
use crate::uki::osrel;
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::sync::Arc;
use alloc::vec::Vec;
use alloc::{format, vec};

#[derive(Clone, Default, PartialEq)]
pub struct Look {
    /// os-release NAME.
    pub name: String,
    /// 0xRRGGBB, from ANSI_COLOR.
    pub color: Option<u32>,
    /// A PNG, SVG or ICNS file's bytes.
    pub icon: Option<Arc<[u8]>>,
    /// The icon is the file system's own (.VolumeIcon), before a theme's.
    pub own: bool,
    /// Names a theme's icons go by: os-release ID with VARIANT_ID, ID, ID_LIKE; or "network", "locked".
    pub ids: Vec<String>,
}

impl Look {
    /// What the os-release `rel` says, with no picture of its own.
    pub fn of(rel: &str) -> Look {
        let key = |k| osrel(rel, k).unwrap_or_default();
        let id = key("ID");
        let like = key("ID_LIKE").split_whitespace().take(LIKE_MAX);
        let ids = [(!key("VARIANT_ID").is_empty()).then(|| format!("{id}-{}", key("VARIANT_ID")))]
            .into_iter()
            .flatten()
            .chain([id].into_iter().chain(like).filter(|s| !s.is_empty()).map(String::from))
            .collect();
        Look { name: key("NAME").into(), color: osrel(rel, "ANSI_COLOR").and_then(ansi), ids, ..Default::default() }
    }

    /// An entry's: the os-release of its `tree`, else its UKI's, `uki`; its picture the `volume`'s own, else its logo.
    pub fn read(volume: &dyn Tree, tree: &dyn Tree, uki: Option<&str>) -> Look {
        let rel = RELEASES.iter().find_map(|f| tree.read(f, RELEASE_MAX));
        let rel = rel.map(|b| String::from_utf8_lossy(&b).into_owned()).or(uki.map(String::from)).unwrap_or_default();
        let own = [".VolumeIcon.png", ".VolumeIcon.svg", ".VolumeIcon.icns"].iter().find_map(|f| volume.read(f, MAX));
        let is_own = own.is_some();
        let icon = own.or_else(|| logo(tree, osrel(&rel, "LOGO")?)).map(Arc::from);
        Look { own: is_own, icon, ..Look::of(&rel) }
    }

    /// A theme's icon, else a letter on `color`.
    pub fn system(id: &str, name: &str, color: u32) -> Look {
        Look { name: name.into(), color: Some(color), ids: vec![id.into()], ..Default::default() }
    }
}

/// Where an os-release is.
pub const RELEASES: [&str; 2] = ["etc/os-release", "usr/lib/os-release"];

/// The most of an os-release that is read.
pub(crate) const RELEASE_MAX: u64 = 16 << 10;
/// The most words of an os-release's ID_LIKE that are taken.
const LIKE_MAX: usize = 8;

/// The largest picture read.
pub const MAX: u64 = 2 << 20;
/// The most bytes of pictures that the looks of one menu have.
const PICTURES_MAX: usize = 32 << 20;

/// The looks of one menu's entries, each read once: by `K`, all that a look depends on.
pub struct Looks<K> {
    seen: BTreeMap<K, Look>,
    pictures: Vec<Arc<[u8]>>,
    room: usize,
}

impl<K> Default for Looks<K> {
    fn default() -> Self {
        Looks { seen: BTreeMap::new(), pictures: vec![], room: PICTURES_MAX }
    }
}

impl<K: Ord> Looks<K> {
    pub fn get(&self, key: &K) -> Option<&Look> {
        self.seen.get(key)
    }

    /// The look known by `key`, else the one `read` makes: equal pictures are kept once, one past [`PICTURES_MAX`] is
    /// left out.
    pub fn look(&mut self, key: K, read: impl FnOnce() -> Look) -> Look {
        if let Some(l) = self.get(&key) {
            return l.clone();
        }
        let mut l = read();
        if let Some(new) = l.icon.take() {
            l.icon = self.pictures.iter().find(|i| **i == new).cloned().or_else(|| {
                self.room = self.room.checked_sub(new.len())?;
                self.pictures.push(new.clone());
                Some(new)
            });
            l.own &= l.icon.is_some();
        }
        self.seen.insert(key, l.clone());
        l
    }
}

/// A file system or an entry's tree on it, its links followed as if it were /.
pub trait Tree {
    /// The file `rel`, of `max` bytes at most.
    fn read(&self, rel: &str, max: u64) -> Option<Vec<u8>>;
    /// The names in the directory `rel`.
    fn names(&self, rel: &str) -> Vec<String>;
}

/// The largest picture of icon `name`, a scalable one before small ones.
pub fn logo(tree: &dyn Tree, name: &str) -> Option<Vec<u8>> {
    if name.contains(['/', '\\']) {
        return None;
    }
    let theme = |size: &str, ext: &'static str| {
        let dir = format!("usr/share/icons/hicolor/{size}");
        contexts(tree, &dir).into_iter().map(move |c| format!("{dir}/{c}/{name}.{ext}"))
    };
    ["512x512", "256x256"]
        .iter()
        .flat_map(|s| theme(s, "png"))
        .chain(theme("scalable", "svg"))
        .chain(["192x192", "128x128", "96x96", "64x64", "48x48"].iter().flat_map(|s| theme(s, "png")))
        .chain(["png", "svg"].iter().map(|e| format!("usr/share/pixmaps/{name}.{e}")))
        .find_map(|f| tree.read(&f, MAX))
}

/// Where psbootctl and the menu of psboot's Linux keep the systems' logos for psboot-stub, which may not read their
/// roots: on psboot's partition, by [`crate::bls::kept_as`] and one of [`EXTENSIONS`]. Removed, it is made again.
pub const CACHE: &str = "psboot/cache/icons";
pub const EXTENSIONS: [&str; 3] = ["png", "svg", "icns"];

/// The logo kept as `name` on psboot's partition `tree`.
pub fn kept(tree: &dyn Tree, name: &str) -> Option<Vec<u8>> {
    EXTENSIONS.iter().find_map(|e| tree.read(&format!("{CACHE}/{name}.{e}"), MAX))
}

/// The one of [`EXTENSIONS`] for the picture `b`.
pub fn extension(b: &[u8]) -> &'static str {
    match b {
        [0x89, b'P', b'N', b'G', ..] => "png",
        [b'i', b'c', b'n', b's', ..] => "icns",
        _ => "svg",
    }
}

/// The folders of `dir`, a theme's icons of one size: apps first, then the others (a logo may be in places).
fn contexts(tree: &dyn Tree, dir: &str) -> Vec<String> {
    let mut others: Vec<String> = tree.names(dir).into_iter().filter(|n| n != "apps").collect();
    others.sort();
    [String::from("apps")].into_iter().chain(others).collect()
}

/// "0;38;2;R;G;B" or a plain ANSI colour such as "1;34".
fn ansi(s: &str) -> Option<u32> {
    let n: Vec<u32> = s.split(';').filter_map(|x| x.trim().parse().ok()).collect();
    if let Some(i) = n.windows(2).position(|w| w == [38, 2]) {
        let [r, g, b] = n.get(i + 2..i + 5)?.try_into().ok()?;
        return Some((r.min(255) << 16) | (g.min(255) << 8) | b.min(255));
    }
    const BASIC: [u32; 8] = [0x555555, 0xd03a3a, 0x3fae49, 0xc9a227, 0x3a6fd0, 0xa347c2, 0x2fa8b5, 0xb0b0b0];
    n.iter().rev().find(|&&c| (30..38).contains(&c) || (90..98).contains(&c)).map(|c| BASIC[(c % 10) as usize])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors() {
        assert_eq!(ansi("0;38;2;138;43;226"), Some(0x8a2be2));
        assert_eq!(ansi("1;34"), Some(0x3a6fd0));
        assert_eq!(ansi("0"), None);
    }

    #[test]
    fn an_os_release_of_many_words() {
        let l = Look::of(&format!("ID=x\nID_LIKE=\"{}\"", "a ".repeat(5000)));
        assert_eq!(l.ids.len(), 1 + LIKE_MAX);
    }

    #[test]
    fn pictures_kept_once_and_only_so_many() {
        let mut looks = Looks::default();
        let of = |b: u8| Look { icon: Some(vec![b; MAX as usize].into()), own: true, ..Default::default() };
        let (a, again) = (looks.look(0, || of(0)), looks.look(0, || panic!("read twice")));
        let same = looks.look(1, || of(0));
        let ptr = |l: &Look| Arc::as_ptr(l.icon.as_ref().unwrap());
        assert!(core::ptr::eq(ptr(&a), ptr(&again)) && core::ptr::eq(ptr(&a), ptr(&same)));
        let with = (2..50).filter(|&n| looks.look(n, || of(n as u8)).own).count();
        assert_eq!(with + 1, PICTURES_MAX / MAX as usize);
        assert!(looks.look(99, || of(0)).own, "one that is there already");
    }
}
