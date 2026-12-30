//! bootc's systems. ostree: an entry's tree is the deployment its ostree= links to, whose name stays after
//! updates. composefs: composefs= or composefs.digest= names the image, which is the id; the tree is the image
//! itself, its files' data in the repository's objects.
//!
//! Without the `core` feature the crate has no Layout and does not need psboot-core, for a program that has none (the
//! PS5's payload).
use psboot_formats::bls::stateroot;
use std::path::{Path, PathBuf};

mod deployment;
pub use deployment::Deployment;
#[cfg(feature = "core")]
mod layout;

pub struct Bootc;

/// Kernel arguments of a system that booted this way that are no other entry's to get.
pub const NOT_PASSED: &[&str] = &["ostree", "composefs", "composefs.digest"];

/// Where bootc keeps things, relative to the root: ostree's stateroots, composefs' /var.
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

#[cfg(test)]
mod tests {
    use super::*;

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
