//! bootc's systems. ostree: an entry's tree is the deployment its ostree= links to, whose name stays after
//! updates. composefs: composefs= or composefs.digest= names the image, which is the id; the tree is the image
//! itself, its files' data in the repository's objects.
//!
//! Without the `core` feature the crate has no mounting and no `next`, `count` or `reboot`, and does not need
//! psboot-core, for a program that has none (the PS5's payload).
use psboot_formats::bls::stateroot;
use std::path::{Path, PathBuf};

mod deployment;
pub use deployment::Deployment;
#[cfg(feature = "core")]
pub mod count;
pub mod counted;
#[cfg(feature = "core")]
mod layout;
#[cfg(feature = "core")]
pub mod next;
pub mod origin;
#[cfg(feature = "core")]
pub mod reboot;

pub struct Bootc;

/// Kernel arguments of a system that booted this way that are no other entry's to get.
pub const NOT_PASSED: &[&str] = &["ostree", "composefs", "composefs.digest"];

/// Where bootc keeps things, relative to the root: ostree's stateroots, composefs' /var, images and objects.
const DEPLOY: &str = "ostree/deploy";
const STATE_VAR: &str = "state/os/default/var";
/// An entry of the composefs backend.
pub fn composefs(args: &[impl AsRef<str>]) -> bool {
    args.iter().any(|a| a.as_ref().starts_with("composefs=") || a.as_ref().starts_with("composefs.digest="))
}

/// The entry's /var, relative to the root: its stateroot's, which `ostree=/ostree/boot.<n>/<stateroot>/…` names,
/// or composefs' state.
pub fn var(args: &[impl AsRef<str>]) -> Option<PathBuf> {
    if args.iter().any(|a| a.as_ref().starts_with("ostree=")) {
        return stateroot(args).map(stateroot_var);
    }
    composefs(args).then(|| stateroot_var(""))
}

/// The same of a system by its `System::stateroot`, which is empty for composefs.
pub fn stateroot_var(stateroot: &str) -> PathBuf {
    if stateroot.is_empty() { STATE_VAR.into() } else { Path::new(DEPLOY).join(stateroot).join("var") }
}

/// The /var of a root mounted on `root`: an ostree install's (its one stateroot's), a composefs install's, else the
/// root's own.
pub fn root_var(root: &Path) -> Result<PathBuf, String> {
    let deploy = root.join(DEPLOY);
    if deploy.is_dir() {
        let states: Vec<PathBuf> = std::fs::read_dir(&deploy)
            .map_err(|e| format!("{}: {e}", deploy.display()))?
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.join("var").is_dir())
            .collect();
        return match &states[..] {
            [one] => Ok(one.join("var")),
            _ => Err(format!("{}: not one stateroot with a /var", deploy.display())),
        };
    }
    let composefs = root.join(STATE_VAR);
    if root.join("composefs").is_dir() || composefs.is_dir() {
        return Ok(composefs);
    }
    Ok(root.join("var"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_var_of_each_root() {
        let t = std::env::temp_dir().join(format!("psboot-bootc-var-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&t);
        let (ostree, composefs, plain) = (t.join("ostree-root"), t.join("composefs-root"), t.join("plain"));
        let mk = |p: PathBuf| std::fs::create_dir_all(p).unwrap();
        mk(ostree.join("ostree/deploy/default/var"));
        mk(ostree.join("ostree/deploy/default/deploy"));
        mk(composefs.join("composefs"));
        mk(plain.join("var"));
        assert_eq!(root_var(&ostree), Ok(ostree.join("ostree/deploy/default/var")));
        assert_eq!(root_var(&composefs), Ok(composefs.join("state/os/default/var")));
        assert_eq!(root_var(&plain), Ok(plain.join("var")));
        mk(ostree.join("ostree/deploy/other/var"));
        assert!(root_var(&ostree).is_err());
        std::fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn vars() {
        let ostree = ["root=LABEL=x", "ostree=/ostree/boot.1/fedora/abc/0", "rw"];
        assert_eq!(var(&ostree), Some("ostree/deploy/fedora/var".into()));
        assert_eq!(var(&["ostree=/ostree/boot.0/default"]), Some("ostree/deploy/default/var".into()));
        for cfs in [&["rw", "composefs=fed"][..], &["composefs.digest=v1-sha512-12:fed"]] {
            assert!(super::composefs(cfs));
            assert_eq!(var(cfs), Some("state/os/default/var".into()));
        }
        assert!(!super::composefs(&ostree));
        for none in [&["root=/dev/sda2"][..], &["ostree=/ostree/boot.1"], &["ostree=/sysroot/x/y", "composefs=fed"]] {
            assert_eq!(var(none), None, "{none:?}");
        }
        for none in
            [&["ostree=/ostree/boot.1/../x/0"][..], &["ostree=/ostree/boot.1/./x/0"], &["ostree=/ostree/boot.1//x"]]
        {
            assert_eq!(var(none), None, "{none:?}");
        }
        assert_eq!(var(&[String::from("composefs=fed")]), Some("state/os/default/var".into()));
    }
}
