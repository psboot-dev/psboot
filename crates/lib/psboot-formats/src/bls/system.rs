//! Which entries are versions of one system: a rollback image, another kernel.
use super::{Entry, options};
use crate::gpt::crc32;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// The system an entry boots: entries with the same one share a root, and are one in the menu.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct System {
    /// Its root's node, where that is known, else as root= names it.
    pub root: String,
    /// Its /var on that root, that of the images of one install ([`var`]).
    pub var: Option<String>,
    /// The subvolume it is in, a snapshot's the one it is of.
    pub subvol: String,
    /// Its title, when nothing but the disk it is on says what its root is.
    pub name: String,
}

impl System {
    /// Entry `e`'s, titled `title`; None for one on no disk of its own. `auto` gives the root= of one that names none,
    /// `node` what a root= is.
    pub fn of(
        title: &str,
        e: &Entry,
        auto: impl FnOnce() -> Option<String>,
        node: impl FnOnce(String) -> String,
    ) -> Option<System> {
        if e.program || e.uki_url.is_some() {
            return None;
        }
        let options = options(e);
        let named = root_of(&options).map(String::from);
        let is_named = named.is_some();
        let root = named.or_else(auto).filter(|r| on_disk(r))?;
        let var = var(&options);
        let name = if is_named || var.is_some() { String::new() } else { title.into() };
        Some(System { root: node(root), var, subvol: subvol(&options), name })
    }
}

/// What names the system that starts with `options` in a file's name, for what psbootctl keeps of it: its root= as it is
/// there, else `auto`'s, its subvolume and its ostree stateroot, in lower case as FAT knows no other, and a hash of them as
/// they are. None for one on no disk of its own.
pub fn kept_as(options: &[String], auto: impl FnOnce() -> Option<String>) -> Option<String> {
    let root = root_of(options).map(String::from).or_else(auto).filter(|r| on_disk(r))?;
    let more = [subvol(options), stateroot(options).unwrap_or_default().into()];
    let name = more.iter().filter(|s| !s.is_empty()).fold(root, |name, s| format!("{name},{s}"));
    let hash = crc32(name.as_bytes());
    // What FAT takes.
    let kept = |c: char| c.is_ascii_alphanumeric() || "-._=@,".contains(c);
    let name: String = name.chars().map(|c| if kept(c) { c.to_ascii_lowercase() } else { '_' }).collect();
    (name.len() <= 200).then(|| format!("{name}-{hash:08x}"))
}

/// The stateroot that ostree=/ostree/boot.<n>/<stateroot>/... names.
fn stateroot(options: &[String]) -> Option<&str> {
    value(options, "ostree=")?.strip_prefix("/ostree/boot.")?.split('/').nth(1)
}

/// The /var of an entry that boots an image, relative to its root: its stateroot's, which
/// `ostree=/ostree/boot.<n>/<stateroot>/…` names, or composefs' state. None: the root's own.
pub fn var(options: &[impl AsRef<str>]) -> Option<String> {
    let mut options = options.iter().map(AsRef::as_ref);
    match options.clone().find_map(|a| a.strip_prefix("ostree=")) {
        Some(tree) => {
            let plain = |s: &&str| !s.is_empty() && !s.starts_with('.');
            let stateroot = tree.strip_prefix("/ostree/boot.")?.split('/').nth(1).filter(plain)?;
            Some(format!("ostree/deploy/{stateroot}/var"))
        }
        None => options
            .any(|a| a.starts_with("composefs=") || a.starts_with("composefs.digest="))
            .then(|| "state/os/default/var".into()),
    }
}

/// The root= of an entry's `options`: the last counts.
pub fn root_of(options: &[String]) -> Option<&str> {
    value(options, "root=")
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
    use alloc::vec;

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
    fn stateroots_on_one_root() {
        let of = |o: &str| {
            let e = Entry { options: vec![format!("root=UUID=1 {o}")], ..Default::default() };
            System::of("Linux", &e, || None, |r| r)
        };
        let a = of("ostree=/ostree/boot.1/a/12/0");
        assert_eq!(a.as_ref().unwrap().var.as_deref(), Some("ostree/deploy/a/var"));
        assert_eq!(of("ostree=/ostree/boot.0/a/34/1"), a);
        assert_ne!(of("ostree=/ostree/boot.1/b/12/0"), a);
        assert_eq!(of("composefs=12"), of("composefs.digest=34"));
    }

    #[test]
    fn a_file_name_for_a_system() {
        let of = |o: &str, auto: Option<&str>| {
            kept_as(&o.split(' ').map(String::from).collect::<Vec<_>>(), || auto.map(String::from))
        };
        let part = Some("PARTUUID=12-ab");
        assert_eq!(of("root=UUID=12-ab ro", part).as_deref(), Some("uuid=12-ab-93ac93a1"));
        // Without the hash.
        let named = |o: &str, auto| of(o, auto).map(|n| String::from(n.rsplit_once('-').unwrap().0));
        assert_eq!(named("root=UUID=1 rootflags=subvol=/@/root", None).as_deref(), Some("uuid=1,@_root"));
        assert_eq!(named("root=/dev/mapper/a\\b:c", None).as_deref(), Some("_dev_mapper_a_b_c"));
        assert_eq!((named("quiet", part).as_deref(), of("quiet", None)), (Some("partuuid=12-ab"), None));
        let ostree = |s: &str| of(&format!("root=UUID=1 ostree=/ostree/boot.1/{s}/ab12/0"), None).unwrap();
        assert!(ostree("fedora").starts_with("uuid=1,fedora-") && ostree("fedora") != ostree("other"));
        // What FAT, or a file's name, takes for one.
        assert_ne!(of("root=LABEL=Root", None), of("root=LABEL=root", None));
        assert_ne!(of("root=LABEL=a:b", None), of("root=LABEL=a_b", None));
        assert_eq!(of("root=live:CDLABEL=x", part), None);
        assert_eq!(of(&format!("root=LABEL={}", "x".repeat(300)), None), None);
    }

    #[test]
    fn a_snapshot_is_of_its_subvolume() {
        let of = |s: &str| subvol(&[format!("rootflags=subvol={s}")]);
        assert_eq!((of("@/.snapshots/12/snapshot"), of("/@/.snapshots/3/snapshot")), ("@".into(), "@".into()));
        assert_eq!((of("@"), of("/"), of(".snapshots/1/snapshot")), ("@".into(), "".into(), "".into()));
        assert_eq!(of("data.snapshots/x"), "data.snapshots/x");
    }
}
