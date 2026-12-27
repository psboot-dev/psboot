//! Roots on the disks: finding them by their partitions and file systems.
use super::entries::{Choice, Root, spec};
use super::look::{Looks, look};
use super::mount::{peek, peek_as, umount};
use super::system::Systems;
use crate::bls;
use psboot_blk::gpt;
use psboot_blk::probe::probe;
use psboot_blk::root::{Disks, Sysfs};
use psboot_formats::bls::{loader_id, options, vercmp};
use psboot_rt::{MNT, MNT_C, mapped};
use std::fs;
use std::path::{Path, PathBuf};

/// A file system with BLS entries on it.
pub fn bootable(dev: &Path) -> bool {
    fs::create_dir_all(MNT).ok();
    if peek(dev).is_err() {
        return false;
    }
    let ok = bls::mounted().found();
    umount(MNT_C);
    ok
}

/// The root spec names; when its entries are not on it, the XBOOTLDR or ESP on its disk that has them, where the Boot
/// Loader Specification puts them. Of several, one whose entries name it by root=, else one whose entries name no root:
/// not one whose entries are another root's, as on a disk with several systems, each with an ESP of its own.
pub fn find(spec: &str) -> Option<PathBuf> {
    let tested = std::cell::RefCell::new(None);
    let test = |d: &Path| {
        let ok = bootable(d);
        *tested.borrow_mut() = Some((d.to_path_buf(), ok));
        ok
    };
    let dev = Sysfs.find(spec, &test)?;
    let known = tested.take().filter(|(d, _)| *d == dev).map(|(_, ok)| ok);
    if known.unwrap_or_else(|| bootable(&dev)) {
        return Some(dev);
    }
    boot_partition(&Sysfs, &dev, &roots_named, &|r| node(r).as_deref() == Some(dev.as_path())).or(Some(dev))
}

/// The XBOOTLDR or ESP on the disk of the root `dev` for it ([`for_root`]), the root= of each entry on a partition as
/// `roots` reads them, `is` saying whether a root= names `dev`.
pub fn boot_partition(
    disks: &dyn Disks,
    dev: &Path,
    roots: &dyn Fn(&Path) -> Vec<Option<String>>,
    is: &dyn Fn(&str) -> bool,
) -> Option<PathBuf> {
    let fits = |want: bool| move |b: &Path| for_root(&roots(b), is) == Some(want);
    disks.colocated(dev, &fits(true)).or_else(|| disks.colocated(dev, &fits(false)))
}

/// Whether entries whose root= are `roots` go with a root: Some(true) when one names it (`is`), Some(false) when none
/// names any root, None when there are none or they name others.
pub fn for_root(roots: &[Option<String>], is: &dyn Fn(&str) -> bool) -> Option<bool> {
    if roots.iter().flatten().any(|r| is(r)) {
        return Some(true);
    }
    (!roots.is_empty() && roots.iter().all(Option::is_none)).then_some(false)
}

/// The root= of each entry on `dev`; none where it has no entries.
fn roots_named(dev: &Path) -> Vec<Option<String>> {
    fs::create_dir_all(MNT).ok();
    if peek(dev).is_err() {
        return vec![];
    }
    let roots = bls::mounted()
        .entries()
        .iter()
        .filter(|(_, e)| !e.missing)
        .map(|(_, e)| bls::root_of(&options(e)).map(String::from))
        .collect();
    umount(MNT_C);
    roots
}

/// The first root, disk by disk, by its partition type: /boot on its own, ESP, root, Linux data.
pub fn by_type() -> Option<PathBuf> {
    Sysfs.by_type(&bootable)
}

/// [`by_type`] among the file systems that boot without entries ([`bls::Mounted::unlisted`]).
pub fn by_type_unlisted() -> Option<PathBuf> {
    Sysfs.by_type(&|dev| {
        if peek(dev).is_err() {
            return false;
        }
        let ok = !bls::mounted().entries().is_empty();
        umount(MNT_C);
        ok
    })
}

/// The root systemd-gpt-auto-generator would mount from the disk `dev` is on. It goes by the loader's EFI variable
/// naming that disk, which a kexec cannot pass, so entries from an ESP need it as root=.
pub fn gpt_auto_root(dev: &Path) -> Option<String> {
    Sysfs.disks().into_iter().find_map(|(disk, sector)| {
        let table = gpt::table(&disk, sector);
        table
            .iter()
            .any(|e| Sysfs.partition(&disk, e.n).as_deref() == Some(dev))
            .then(|| newest_root(&table).map(|e| format!("root=PARTUUID={}", e.uuid)))?
    })
}

/// Of the root partitions of this architecture, as systemd's dissect-image.c picks: none marked no-auto, none that
/// systemd-sysupdate labelled empty, and the one with the newest version in its label, the first of equals.
fn newest_root(table: &[gpt::Entry]) -> Option<&gpt::Entry> {
    let usable = |e: &&gpt::Entry| e.kind == gpt::ROOT && e.attrs & gpt::NO_AUTO == 0 && e.name != "_empty";
    table.iter().filter(usable).reduce(|a, b| if vercmp(&b.name, &a.name).is_gt() { b } else { a })
}

/// A root= value's node: LABEL=, UUID=, PARTUUID=, /dev/disk/by-*, /dev/mapper/<name>, /dev/<vg>/<lv>.
/// Without udev, by-id and by-path name nothing.
pub fn node(spec: &str) -> Option<PathBuf> {
    let by = [
        ("/dev/disk/by-label/", "LABEL="),
        ("/dev/disk/by-uuid/", "UUID="),
        ("/dev/disk/by-partuuid/", "PARTUUID="),
        ("/dev/disk/by-partlabel/", "PARTLABEL="),
    ];
    if let Some(s) = by.iter().find_map(|(dir, key)| spec.strip_prefix(dir).map(|v| format!("{key}{v}"))) {
        return Sysfs.find(&s, &|_| true);
    }
    if let Some(n) = spec.strip_prefix("/dev/mapper/") {
        return mapped(n);
    }
    if let Some((vg, lv)) = spec.strip_prefix("/dev/").and_then(|r| r.split_once('/'))
        && let Some(d) = mapped(&format!("{}-{}", vg.replace('-', "--"), lv.replace('-', "--")))
    {
        return Some(d);
    }
    Sysfs.find(spec, &|_| true)
}

/// Every root with entries; `each` sees every file system, mounted on /mnt. A root that only boots without
/// entries ([`bls::Mounted::unlisted`]) is left out when another's entries boot it: those are its own.
pub fn scan(each: &mut dyn FnMut(&Path, &Path)) -> Vec<Root> {
    let parts = Sysfs.partitions();
    let (mut roots, mut looks, mut systems) = (vec![], Looks::new(), Systems::default());
    // The roots without entries, and the root= of the others' entries, each with its device.
    let (mut unlisted, mut named): (Vec<PathBuf>, Vec<(PathBuf, Option<String>)>) = (vec![], vec![]);
    let mut shared = vec![];
    crate::home::find();
    for dev in Sysfs.devices() {
        let Some(f) = probe(&dev) else { continue };
        // One file system on several devices is one root.
        if f.devices > 1 {
            if shared.contains(&f.uuid) {
                continue;
            }
            shared.push(f.uuid.clone());
        }
        if peek_as(&dev, MNT_C, false, Some(f.kind)).is_err() {
            continue;
        }
        each(&dev, Path::new(MNT));
        crate::config::found(&dev, Path::new(MNT), crate::home::on(&dev, Path::new(MNT)).as_deref());
        let (list, listed) = bls::mounted().entries_listed();
        let list: Vec<_> = list.into_iter().filter(|(_, e)| !e.missing).collect();
        if !list.is_empty() {
            if !listed {
                unlisted.push(dev.clone());
            } else {
                for (_, e) in &list {
                    let root = bls::root_of(&options(e)).map(String::from);
                    if !named.iter().any(|(d, r)| *d == dev && *r == root) {
                        named.push((dev.clone(), root));
                    }
                }
            }
            let part = parts.iter().find(|p| p.dev == dev);
            let spec = spec(&dev, part, &f);
            let name = [f.label.as_str(), part.map_or("", |p| p.entry.name.as_str())]
                .into_iter()
                .find(|n| !n.is_empty())
                .map_or_else(|| dev.display().to_string(), String::from);
            let entries = list
                .iter()
                .map(|(c, e)| Choice {
                    id: bls::mounted().entry_id(c, e),
                    name: loader_id(c, e),
                    // As systemd-boot sorts it: last, out of tries.
                    title: match e.tries {
                        Some((0, _)) => format!("{} (failed)", bls::title(c, e)),
                        _ => bls::title(c, e),
                    },
                    version: e.version.clone().unwrap_or_default(),
                    system: systems.of(&dev, &bls::title(c, e), e),
                    look: look(e, &dev, &mut looks),
                    uki_url: e.uki_url.clone(),
                    bad: e.tries.is_some_and(|t| t.0 == 0),
                    program: e.program,
                })
                .collect();
            roots.push(Root { dev: dev.clone(), spec, name, entries, default: bls::mounted().default(&list) });
        }
        umount(MNT_C);
    }
    if !unlisted.is_empty() {
        // An entry without a root= gets its disk's ([`gpt_auto_root`]).
        let auto = |dev: &Path| gpt_auto_root(dev)?.strip_prefix("root=").map(String::from);
        let theirs: Vec<PathBuf> =
            named.into_iter().filter_map(|(dev, root)| node(&root.or_else(|| auto(&dev))?)).collect();
        roots.retain(|r| !(unlisted.contains(&r.dev) && theirs.contains(&r.dev)));
    }
    roots
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A disk image whose partitions are /fake/p<n>.
    struct Image(PathBuf);

    impl Disks for Image {
        fn disks(&self) -> Vec<(PathBuf, u64)> {
            vec![(self.0.clone(), 512)]
        }
        fn partition(&self, _: &Path, n: u32) -> Option<PathBuf> {
            Some(PathBuf::from(format!("/fake/p{n}")))
        }
        fn devices(&self) -> Vec<PathBuf> {
            vec![]
        }
    }

    #[test]
    fn the_root_systemd_would_mount() {
        let part = |n, kind: &str, name: &str, attrs| gpt::Entry {
            n,
            kind: kind.into(),
            uuid: n.to_string(),
            name: name.into(),
            first_lba: 0,
            last_lba: 0,
            attrs,
        };
        let picked = |t: &[gpt::Entry]| newest_root(t).map(|e| e.n);
        let (esp, a, b) = (part(1, gpt::ESP, "z", 0), part(2, gpt::ROOT, "os_9", 0), part(3, gpt::ROOT, "os_10", 0));
        assert_eq!(picked(&[esp.clone(), a.clone(), b.clone()]), Some(3));
        assert_eq!(picked(&[b.clone(), a.clone()]), Some(3));
        assert_eq!(picked(&[a.clone(), part(4, gpt::ROOT, "os_9", 0)]), Some(2), "the first of equals");
        assert_eq!(picked(&[a, part(5, gpt::ROOT, "os_11", gpt::NO_AUTO), part(6, gpt::ROOT, "_empty", 0)]), Some(2));
        assert_eq!(picked(&[esp, part(7, gpt::ROOT, "os", gpt::NO_AUTO)]), None);
    }

    /// A Mac's disk with psboot's ESP and two systems, each a root with an ESP of its own: each root's entries are
    /// on its own ESP, found by their root=; an ESP whose entries name no root goes with any; another's never.
    #[test]
    fn each_root_its_own_esp() {
        use std::io::Write;
        let img = std::env::temp_dir().join(format!("psboot-core-esps-{}.img", std::process::id()));
        fs::File::create(&img).unwrap().set_len(16 << 20).unwrap();
        let mut c = std::process::Command::new("sfdisk")
            .arg("--quiet")
            .arg(&img)
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let script = format!(
            "label: gpt\nstart=2048, size=2048, type=uefi\nsize=2048, type=uefi\nsize=2048, type={r}\nsize=2048, \
             type=uefi\nsize=2048, type={r}\nsize=2048, type={r}\n",
            r = gpt::ROOT_AARCH64
        );
        c.stdin.take().unwrap().write_all(script.as_bytes()).unwrap();
        assert!(c.wait().unwrap().success());
        let d = Image(img.clone());
        let p = |n: u32| PathBuf::from(format!("/fake/p{n}"));
        let entries = |b: &Path| match b.to_str().unwrap() {
            "/fake/p2" => vec![Some("UUID=a".to_string())],
            "/fake/p4" => vec![Some("UUID=b".to_string()), Some("UUID=b".to_string())],
            _ => vec![],
        };
        let found = |root: u32, uuid: &'static str, roots: &dyn Fn(&Path) -> Vec<Option<String>>| {
            boot_partition(&d, &p(root), roots, &|r: &str| r == format!("UUID={uuid}"))
        };
        assert_eq!(found(3, "a", &entries), Some(p(2)));
        assert_eq!(found(5, "b", &entries), Some(p(4)));
        // A third root, whose entries are nowhere: not another's ESP.
        assert_eq!(found(6, "c", &entries), None);
        // Entries without root=, as before images named the root: the first such ESP, for any root.
        let unnamed = |b: &Path| if b == p(4) { vec![None] } else { entries(b) };
        assert_eq!(found(6, "c", &unnamed), Some(p(4)));
        assert_eq!(found(3, "a", &unnamed), Some(p(2)));
        assert_eq!(for_root(&[], &|_| true), None);
        assert_eq!(for_root(&[None, Some("UUID=x".into())], &|_| false), None);
        let _ = fs::remove_file(&img);
    }
}
