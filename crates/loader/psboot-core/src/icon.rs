//! How an entry looks in the menu: .VolumeIcon.{png,svg,icns} on its file system, as macOS and rEFInd have it; else the
//! theme's icon for one of its ids; else its os-release LOGO from the entry's hicolor icon theme or pixmaps; else none,
//! and the menu draws a letter in its ANSI_COLOR.
use crate::rooted;
pub use psboot_formats::look::Look;
use psboot_formats::look::{self, CACHE, EXTENSIONS, RELEASES, Tree, extension};
use std::path::Path;
use std::{fs, io};

/// `volume` is the top of the entry's file system, `tree` the entry's tree (/mnt, or where a layout puts it); `uki`
/// the os-release of its unified kernel image, when it has one.
pub fn look(volume: &Path, tree: &Path, uki: Option<&str>) -> Look {
    let look = Look::read(&Below(volume), &Below(tree), uki);
    if look.icon.is_none() {
        psboot_rt::debug!("{}: no picture of {:?}", tree.display(), look.name);
    }
    look
}

/// Whether `tree` has an os-release, links followed as if `tree` were / ([`rooted::real`]).
pub(crate) fn has_release(tree: &Path) -> bool {
    RELEASES.iter().any(|f| rooted::real(tree, f).is_ok_and(|p| p.exists()))
}

/// The logo kept as `name` in psboot's cache on its partition `top`.
pub fn kept(top: &Path, name: &str) -> Option<Vec<u8>> {
    look::kept(&Below(top), name)
}

/// Left free on psboot's partition: a second of psboot's largest file, as an update writes one.
const SPARE: u64 = 20 << 20;
/// The logos kept at most.
const LOGOS: usize = 32;

/// Whether a logo of `len` bytes may be kept on the partition mounted on `top`.
pub fn fits(top: &Path, len: usize) -> io::Result<()> {
    let free = crate::disk::free(top)?;
    match free < SPARE + len as u64 {
        true => Err(io::Error::other(format!("only {} KiB free", free >> 10))),
        false => Ok(()),
    }
}

/// Keeps `icon` as the logo `name` in psboot's cache on its partition `top`, in place of the one there; none: takes that
/// out. Whether it was written: one that is there gets a new time alone. Of more than [`LOGOS`] the oldest go.
pub fn keep(top: &Path, name: &str, icon: Option<&[u8]>) -> io::Result<bool> {
    let of = |e: &str| top.join(format!("{CACHE}/{name}.{e}"));
    let new = icon.map(|b| (of(extension(b)), b));
    let changed = new.as_ref().filter(|(to, b)| !fs::read(to).is_ok_and(|was| was == *b));
    if let Some((to, b)) = changed {
        fits(top, b.len())?;
        crate::config::parent_in(top, to.strip_prefix(top).unwrap_or(to))?;
        crate::config::replace(to, b)?;
    } else if let Some((to, _)) = &new {
        fs::File::open(to).and_then(|f| f.set_modified(std::time::SystemTime::now())).ok();
    }
    for old in EXTENSIONS.map(of).iter().filter(|p| new.as_ref().is_none_or(|(to, _)| to != *p) && p.is_file()) {
        fs::remove_file(old)?;
    }
    if let Some((to, _)) = changed {
        let mut others: Vec<_> =
            psboot_rt::listed(top.join(CACHE))?.map(|e| e.path()).filter(|p| p != to && p.is_file()).collect();
        others.sort_by_cached_key(|p| std::cmp::Reverse(fs::metadata(p).and_then(|m| m.modified()).ok()));
        others.iter().skip(LOGOS - 1).try_for_each(fs::remove_file)?;
    }
    Ok(changed.is_some())
}

/// What is below a directory, links followed as if it were / ([`rooted::real`]).
struct Below<'a>(&'a Path);

impl Tree for Below<'_> {
    fn read(&self, rel: &str, max: u64) -> Option<Vec<u8>> {
        let f = psboot_rt::open_file(&rooted::real(self.0, rel).ok()?, 0).ok()?;
        psboot_rt::read_all(f, max).ok()
    }

    fn names(&self, rel: &str) -> Vec<String> {
        let found = rooted::real(self.0, rel).and_then(psboot_rt::listed).into_iter().flatten();
        found.filter_map(|e| e.file_name().into_string().ok()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use psboot_formats::look::logo;
    use std::fs;

    #[test]
    fn theme_links_stay_in_the_tree() {
        let top = std::env::temp_dir().join(format!("psboot-icon-{}", std::process::id()));
        let t = top.join("tree");
        let apps = t.join("usr/share/icons/hicolor/256x256/apps");
        fs::create_dir_all(&apps).unwrap();
        fs::create_dir_all(t.join("usr/share/pixmaps")).unwrap();
        fs::write(t.join("usr/share/pixmaps/real.png"), b"png").unwrap();
        std::os::unix::fs::symlink("/usr/share/pixmaps/real.png", apps.join("distro-logo.png")).unwrap();
        std::os::unix::fs::symlink("../../../../../../../../etc/passwd", apps.join("bad.png")).unwrap();
        assert_eq!(logo(&Below(&t), "distro-logo").as_deref(), Some(&b"png"[..]));
        assert_eq!(logo(&Below(&t), "bad"), None);
        // A folder that is a link out of the tree.
        let out = top.join("out");
        fs::create_dir_all(out.join("apps")).unwrap();
        fs::write(out.join("apps/secret.png"), b"S").unwrap();
        std::os::unix::fs::symlink(&out, t.join("usr/share/icons/hicolor/512x512")).unwrap();
        assert_eq!(logo(&Below(&t), "secret"), None);
        // Bazzite's, a link in places beside what it names.
        let places = t.join("usr/share/icons/hicolor/scalable/places");
        fs::create_dir_all(&places).unwrap();
        fs::write(places.join("distributor-logo.svg"), b"svg").unwrap();
        std::os::unix::fs::symlink("distributor-logo.svg", places.join("bazzite-logo.svg")).unwrap();
        assert_eq!(logo(&Below(&t), "bazzite-logo").as_deref(), Some(&b"svg"[..]));
        // apps before the other folders of a size.
        fs::create_dir_all(t.join("usr/share/icons/hicolor/scalable/apps")).unwrap();
        fs::write(t.join("usr/share/icons/hicolor/scalable/apps/bazzite-logo.svg"), b"app").unwrap();
        assert_eq!(logo(&Below(&t), "bazzite-logo").as_deref(), Some(&b"app"[..]));
        fs::remove_dir_all(&top).unwrap();
    }

    #[test]
    fn one_logo_a_system() {
        let top = std::env::temp_dir().join(format!("psboot-logos-{}", std::process::id()));
        fs::create_dir_all(&top).unwrap();
        let there = || {
            let all = fs::read_dir(top.join(CACHE)).unwrap().flatten();
            let mut v: Vec<_> = all.map(|e| e.file_name().into_string().unwrap()).collect();
            v.sort();
            v
        };
        let png = b"\x89PNG and more";
        assert!(keep(&top, "UUID=a", Some(png)).unwrap());
        assert!(!keep(&top, "UUID=a", Some(png)).unwrap());
        assert!(keep(&top, "UUID=b", Some(b"<svg/>")).unwrap());
        assert_eq!(there(), ["UUID=a.png", "UUID=b.svg"]);
        assert_eq!(kept(&top, "UUID=a").as_deref(), Some(&png[..]));
        assert!(keep(&top, "UUID=a", Some(b"<svg/>")).unwrap());
        assert!(!keep(&top, "UUID=b", None).unwrap());
        assert_eq!(there(), ["UUID=a.svg"]);
        let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1);
        fs::File::open(top.join(CACHE).join("UUID=a.svg")).unwrap().set_modified(old).unwrap();
        (0..LOGOS).for_each(|n| assert!(keep(&top, &format!("UUID=n{n}"), Some(png)).unwrap()));
        assert_eq!((there().len(), kept(&top, "UUID=a")), (LOGOS, None), "the oldest is out");
        // Kept again, the oldest is the newest.
        for n in 0..LOGOS as u64 {
            let f = fs::File::open(top.join(CACHE).join(format!("UUID=n{n}.png"))).unwrap();
            f.set_modified(old + std::time::Duration::from_secs(10 * n)).unwrap();
        }
        assert!(!keep(&top, "UUID=n0", Some(png)).unwrap() && keep(&top, "UUID=new", Some(png)).unwrap());
        assert_eq!((kept(&top, "UUID=n0").is_some(), kept(&top, "UUID=n1")), (true, None));
        fs::remove_dir_all(&top).unwrap();
    }

    #[test]
    fn an_os_release_in_the_tree() {
        let top = std::env::temp_dir().join(format!("psboot-icon-release-{}", std::process::id()));
        let t = top.join("tree");
        fs::create_dir_all(t.join("etc")).unwrap();
        fs::create_dir_all(t.join("usr/lib")).unwrap();
        // An absolute link names a file of the tree, not one of psboot's own.
        let outside = top.join("os-release");
        fs::write(&outside, "ID=other\n").unwrap();
        std::os::unix::fs::symlink(&outside, t.join("etc/os-release")).unwrap();
        assert!(!has_release(&t));
        fs::write(t.join("usr/lib/os-release"), "ID=x\n").unwrap();
        assert!(has_release(&t));
        fs::remove_dir_all(&top).unwrap();
    }
}
