//! Where a root's file system moves the files its entries name, and where its boot partition's top is.
use std::fs;
use std::path::Path;

/// The top of the boot partition below the file system on `root`, relative to it: `""` when the file system is a
/// partition mounted as /boot (an ESP, an XBOOTLDR, a distribution's own), which is one with no boot directory of its
/// own (a `boot -> .` link is none) or with EFI or loader at the top; else `"boot"`.
pub fn boot_top(root: &Path) -> &'static str {
    let boot = fs::symlink_metadata(root.join("boot")).is_ok_and(|m| m.is_dir());
    let part = !boot || ["EFI", "loader"].iter().any(|d| root.join(d).is_dir());
    if part { "" } else { "boot" }
}

/// The paths `p` (relative to /boot or the root) may have on a root mounted as the btrfs subvolume `subvolume`
/// (its path from the top level): as it is, then without the subvolume in front, for entries that name their
/// files from the top level (/root/boot/vmlinuz on a root in the subvolume `root`).
pub fn paths<'a>(p: &'a str, subvolume: Option<&str>) -> impl Iterator<Item = &'a str> {
    let inside = subvolume.and_then(|s| p.strip_prefix(s.trim_matches('/'))?.strip_prefix('/'));
    std::iter::once(p).chain(inside)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn from_the_top_level_only_in_a_subvolume() {
        let all = |p, s| paths(p, s).collect::<Vec<_>>();
        assert_eq!(all("root/boot/vmlinuz", Some("/root")), ["root/boot/vmlinuz", "boot/vmlinuz"]);
        assert_eq!(all("a/b/vmlinuz", Some("/a/b")), ["a/b/vmlinuz", "vmlinuz"]);
        assert_eq!(all("rootfs/vmlinuz", Some("/root")), ["rootfs/vmlinuz"]);
        assert_eq!(all("root/boot/vmlinuz", None), ["root/boot/vmlinuz"]);
        assert_eq!(all("EFI/Linux/a.efi", Some("/@")), ["EFI/Linux/a.efi"]);
    }

    #[test]
    fn the_boot_partitions_top() {
        let d = std::env::temp_dir().join(format!("psboot-boot-top-{}", std::process::id()));
        fs::create_dir_all(d.join("boot")).unwrap();
        assert_eq!(boot_top(&d), "boot");
        // An ESP that has entries, and a psboot directory from before.
        fs::create_dir_all(d.join("loader/entries")).unwrap();
        assert_eq!(boot_top(&d), "");
        fs::remove_dir_all(&d).unwrap();
        // A /boot partition of its own, with the link some distributions put there.
        fs::create_dir_all(&d).unwrap();
        assert_eq!(boot_top(&d), "");
        std::os::unix::fs::symlink(".", d.join("boot")).unwrap();
        assert_eq!(boot_top(&d), "");
        fs::remove_dir_all(&d).unwrap();
    }
}
