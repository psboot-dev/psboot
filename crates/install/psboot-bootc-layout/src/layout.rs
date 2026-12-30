//! bootc's systems as psboot's menu reads them: an entry's id and tree, and a composefs image mounted to read it.
use crate::{Bootc, DEPLOY, Deployment, STATE_VAR, var};
use psboot_core::bls::Layout;
use psboot_core::disk::{mount_ro, umount};
use std::ffi::{CStr, OsStr};
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

/// composefs' images and objects, relative to the root.
pub(crate) const IMAGES: &str = "composefs/images";
pub(crate) const OBJECTS: &str = "composefs/objects";

/// A stateroot's or a deployment's name: one that leads to no other directory.
pub(crate) fn plain(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('.') && !name.contains('/')
}

fn arg<'a>(args: &[&'a str], key: &str) -> Option<&'a str> {
    args.iter().find_map(|a| a.strip_prefix(key))
}

/// The digest of a composefs entry's image.
fn image(args: &[&str]) -> Option<String> {
    match Deployment::of(&args.join(" "))? {
        // A file name in composefs/images: hexadecimal, as composefs names its images.
        Deployment::Composefs(d) => Some(d).filter(|d| !d.is_empty() && d.bytes().all(|c| c.is_ascii_hexdigit())),
        Deployment::Ostree(_) => None,
    }
}

impl Layout for Bootc {
    fn id(&self, root: &Path, args: &[&str]) -> Option<String> {
        let deployment = arg(args, "ostree=")
            .and_then(|p| {
                let p = Path::new(p.trim_start_matches('/'));
                fs::read_link(psboot_core::rooted::real(root, p.parent()?).ok()?.join(p.file_name()?)).ok()
            })
            .and_then(|l| Some(l.file_name()?.to_string_lossy().into_owned()));
        deployment.or_else(|| image(args))
    }

    fn tree(&self, args: &[&str]) -> Option<String> {
        arg(args, "ostree=").map(String::from)
    }

    fn mounted_tree(&self, args: &[&str]) -> Option<String> {
        image(args)
    }

    fn read_tree(&self, top: &Path, args: &[&str], read: &mut dyn FnMut(&Path)) -> Option<io::Result<()>> {
        Some(read_image(top, &format!("{IMAGES}/{}", image(args)?), OBJECTS, read))
    }

    fn var(&self, args: &[&str]) -> Option<String> {
        var(args).map(|v| v.to_string_lossy().into_owned())
    }

    fn vars(&self, top: &Path) -> Vec<PathBuf> {
        let stateroots = fs::read_dir(top.join(DEPLOY)).into_iter().flatten().flatten().map(|e| e.path().join("var"));
        stateroots.chain([top.join(STATE_VAR)]).filter(|v| v.is_dir()).collect()
    }

    /// ostree's deployments. composefs' are EROFS images, and its state/deploy holds only their /etc.
    fn trees(&self, top: &Path) -> Vec<PathBuf> {
        let dirs = |p: PathBuf| fs::read_dir(p).into_iter().flatten().flatten().map(|e| e.path()).collect::<Vec<_>>();
        dirs(top.join(DEPLOY)).into_iter().flat_map(|os| dirs(os.join("deploy"))).collect()
    }
}

/// Where an entry's EROFS image is mounted, and its tree, the image with its files' data.
const IMAGE: &CStr = c"/tmp/psboot-image";
const IMAGE_TREE: &CStr = c"/tmp/psboot-image-tree";

fn text(c: &CStr) -> &Path {
    Path::new(OsStr::from_bytes(c.to_bytes()))
}

/// The overlay options that make a composefs image's tree, beside its lower layers ([`lower`]).
pub(crate) const OVERLAY: &str = "metacopy=on,redirect_dir=on";

/// The overlay's lower layers for a composefs image mounted on `image` whose files' data are in `objects`: the
/// objects as a data-only layer.
pub(crate) fn lower(image: &Path, objects: &Path) -> String {
    format!("lowerdir={}::{}", image.display(), objects.display())
}

/// Calls `read` with the tree of `image` on the root at `top`, mounted as composefs mounts it: an overlay of the
/// image whose files' data are in the directory `data`.
fn read_image(top: &Path, image: &str, data: &str, read: &mut dyn FnMut(&Path)) -> io::Result<()> {
    for d in [IMAGE, IMAGE_TREE] {
        fs::create_dir_all(text(d)).ok();
    }
    let options = format!("{},{OVERLAY}", lower(text(IMAGE), &top.join(data)));
    let erofs = mount_ro(&top.join(image).to_string_lossy(), IMAGE, c"erofs", None);
    let tree = erofs
        .and_then(|()| mount_ro("composefs", IMAGE_TREE, c"overlay", Some(&options)).inspect_err(|_| umount(IMAGE)));
    if let Err(e) = tree {
        return Err(io::Error::new(e.kind(), format!("{image}: not mounted ({e})")));
    }
    read(text(IMAGE_TREE));
    umount(IMAGE_TREE);
    umount(IMAGE);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_and_trees() {
        let d = std::env::temp_dir().join(format!("psboot-bootc-{}", std::process::id()));
        fs::create_dir_all(d.join("ostree/boot.1/os/abc")).unwrap();
        std::os::unix::fs::symlink("../../../deploy/os/deploy/abcdef.0", d.join("ostree/boot.1/os/abc/0")).unwrap();
        let ostree = ["ostree=/ostree/boot.1/os/abc/0", "rw"];
        assert_eq!(Bootc.id(&d, &ostree), Some("abcdef.0".into()));
        assert_eq!(Bootc.tree(&ostree), Some("/ostree/boot.1/os/abc/0".into()));
        assert_eq!(
            (Bootc.id(&d, &["composefs=fed", "quiet"]), Bootc.tree(&["composefs=fed"])),
            (Some("fed".into()), None)
        );
        let v1 = ["root=UUID=2a52", "rw", "composefs.digest=?v1-sha512-12:fed"];
        assert_eq!(Bootc.id(&d, &v1), Some("fed".into()));
        assert_eq!(Bootc.mounted_tree(&v1), Some("fed".into()));
        assert_eq!(Bootc.mounted_tree(&ostree), None);
        assert_eq!(Bootc.mounted_tree(&["composefs=../../x"]), None);
        assert_eq!(Bootc.id(&d, &["root=/dev/sda2"]), None);
        fs::create_dir_all(d.join("ostree/deploy/fedora/deploy/abc.0")).unwrap();
        assert_eq!(Bootc.trees(&d), [d.join("ostree/deploy/fedora/deploy/abc.0")]);
        assert!(Bootc.vars(&d).is_empty());
        for var in ["ostree/deploy/fedora/var", "state/os/default/var"] {
            fs::create_dir_all(d.join(var)).unwrap();
        }
        assert_eq!(Bootc.vars(&d), [d.join("ostree/deploy/fedora/var"), d.join("state/os/default/var")]);
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn read_trees() {
        let (top, mut n) = (Path::new("/nonexistent"), 0);
        assert!(Bootc.read_tree(top, &["ostree=/ostree/boot.1/os/abc/0"], &mut |_| n += 1).is_none());
        let e = Bootc.read_tree(top, &["composefs=fed"], &mut |_| n += 1).unwrap().unwrap_err();
        assert!(e.to_string().starts_with("composefs/images/fed: not mounted ("), "{e}");
        assert_eq!(n, 0);
    }

    #[test]
    fn composefs() {
        let d = std::env::temp_dir().join(format!("psboot-bootc-cfs-{}", std::process::id()));
        fs::create_dir_all(d.join("composefs/images")).unwrap();
        fs::write(d.join("composefs/images/fed"), "").unwrap();
        fs::create_dir_all(d.join("state/deploy/fed/etc")).unwrap();
        assert!(Bootc.trees(&d).is_empty());
        fs::remove_dir_all(d).unwrap();
    }
}
