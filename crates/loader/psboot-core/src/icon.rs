//! How an entry looks in the menu: .VolumeIcon.{png,svg,icns} on its file system, as macOS and rEFInd have it; else the
//! theme's icon for one of its ids; else its os-release LOGO from the entry's hicolor icon theme or pixmaps; else none,
//! and the menu draws a letter in its ANSI_COLOR.
use crate::{rooted, uki::osrel};
pub use psboot_formats::look::Look;
use std::path::Path;
use std::sync::Arc;

const MAX: u64 = 2 << 20;

/// `volume` is the top of the entry's file system, `tree` the entry's tree (/mnt, or where a layout puts it); `uki`
/// the os-release of its unified kernel image, when it has one.
pub fn look(volume: &Path, tree: &Path, uki: Option<&str>) -> Look {
    let rel = ["etc/os-release", "usr/lib/os-release"].iter().find_map(|f| read(tree, f));
    let rel = rel.map(|b| String::from_utf8_lossy(&b).into_owned()).or(uki.map(String::from));
    let rel = rel.unwrap_or_else(|| {
        psboot_rt::debug!("{}: no os-release", tree.display());
        String::new()
    });
    let own = [".VolumeIcon.png", ".VolumeIcon.svg", ".VolumeIcon.icns"].iter().find_map(|f| read(volume, f));
    let is_own = own.is_some();
    let icon = own.or_else(|| logo(tree, osrel(&rel, "LOGO")?)).map(Arc::from);
    Look { own: is_own, icon, ..Look::of(&rel) }
}

/// Whether `tree` has an os-release, links followed as if `tree` were / ([`rooted::real`]).
pub fn has_release(tree: &Path) -> bool {
    ["etc/os-release", "usr/lib/os-release"].iter().any(|f| rooted::real(tree, f).is_ok_and(|p| p.exists()))
}

/// The largest picture of icon `name`, a scalable one before small ones.
fn logo(tree: &Path, name: &str) -> Option<Vec<u8>> {
    if name.contains('/') {
        return None;
    }
    let theme = |size: &str, ext: &'static str| {
        let dir = format!("usr/share/icons/hicolor/{size}");
        contexts(tree, &dir).into_iter().map(move |c| format!("{dir}/{c}/{name}.{ext}"))
    };
    let found = ["512x512", "256x256"]
        .iter()
        .flat_map(|s| theme(s, "png"))
        .chain(theme("scalable", "svg"))
        .chain(["192x192", "128x128", "96x96", "64x64", "48x48"].iter().flat_map(|s| theme(s, "png")))
        .chain(["png", "svg"].iter().map(|e| format!("usr/share/pixmaps/{name}.{e}")))
        .find_map(|f| read(tree, &f));
    if found.is_none() {
        psboot_rt::debug!("{}: no picture of its logo {name}", tree.display());
    }
    found
}

/// The folders of `dir`, a theme's icons of one size: apps first, then the others (a logo may be in places).
fn contexts(tree: &Path, dir: &str) -> Vec<String> {
    let found = rooted::real(tree, dir).and_then(std::fs::read_dir).into_iter().flatten().flatten();
    let mut others: Vec<String> =
        found.filter_map(|e| e.file_name().into_string().ok()).filter(|n| n != "apps").collect();
    others.sort();
    [String::from("apps")].into_iter().chain(others).collect()
}

/// `rel` in `tree`, links followed as if `tree` were / ([`rooted::real`]).
fn read(tree: &Path, rel: &str) -> Option<Vec<u8>> {
    let f = psboot_rt::open_file(&rooted::real(tree, rel).ok()?, 0).ok()?;
    psboot_rt::read_all(f, MAX).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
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
        assert_eq!(logo(&t, "distro-logo").as_deref(), Some(&b"png"[..]));
        assert_eq!(logo(&t, "bad"), None);
        // A folder that is a link out of the tree.
        let out = top.join("out");
        fs::create_dir_all(out.join("apps")).unwrap();
        fs::write(out.join("apps/secret.png"), b"S").unwrap();
        std::os::unix::fs::symlink(&out, t.join("usr/share/icons/hicolor/512x512")).unwrap();
        assert_eq!(logo(&t, "secret"), None);
        // Bazzite's, a link in places beside what it names.
        let places = t.join("usr/share/icons/hicolor/scalable/places");
        fs::create_dir_all(&places).unwrap();
        fs::write(places.join("distributor-logo.svg"), b"svg").unwrap();
        std::os::unix::fs::symlink("distributor-logo.svg", places.join("bazzite-logo.svg")).unwrap();
        assert_eq!(logo(&t, "bazzite-logo").as_deref(), Some(&b"svg"[..]));
        // apps before the other folders of a size.
        fs::create_dir_all(t.join("usr/share/icons/hicolor/scalable/apps")).unwrap();
        fs::write(t.join("usr/share/icons/hicolor/scalable/apps/bazzite-logo.svg"), b"app").unwrap();
        assert_eq!(logo(&t, "bazzite-logo").as_deref(), Some(&b"app"[..]));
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
