//! A root that is the image itself, not a tree of a layout's: a distribution installed from its packages.
use super::{MNT, VAR, VAR_C, disk, on_root, read_only};
use psboot_core::{kernel_bundle, rooted, uki};
use std::fs;
use std::path::{Path, PathBuf};

/// The root the entry's `options` name and its /var, when `has` finds what it looks for there: on /mnt, else mounted on
/// [`super::ROOT`] and, a /var that is a subvolume or a file system of its own, on [`VAR`].
pub fn root_and_var(options: &[String], has: &dyn Fn(&Path) -> bool) -> Option<(PathBuf, PathBuf)> {
    let var_of = |tree: &Path| Some(tree.join("var")).filter(|v| has(v));
    let subvol = value(options, "rootflags=").and_then(subvol);
    let mnt = Path::new(MNT);
    let inside = disk::subvolume(mnt).unwrap_or_default();
    if (subvol.is_none() || subvol == Some(inside.trim_matches('/')))
        && let Some(var) = var_of(mnt)
    {
        return Some((mnt.into(), var));
    }
    let dev = value(options, "root=").and_then(disk::node)?;
    on_root(&dev, subvol.is_some(), |root, replay| {
        let tree = rooted::real(root, subvol.unwrap_or(".")).ok()?;
        let var = var_of(&tree).or_else(|| own_var(&tree, replay, has))?;
        Some((tree, var))
    })
}

/// The /var of the root `tree` that its fstab mounts, when `has` finds what it looks for there.
fn own_var(tree: &Path, replay: bool, has: &dyn Fn(&Path) -> bool) -> Option<PathBuf> {
    let fstab = fs::read_to_string(rooted::real(tree, "etc/fstab").ok()?).ok()?;
    let (spec, subvol) = var_in(&fstab)?;
    let dev = disk::node(spec)?;
    if !read_only(&dev, VAR, subvol.is_some(), replay) {
        return None;
    }
    let var = rooted::real(Path::new(VAR), subvol.unwrap_or(".")).ok().filter(|v| has(v));
    if var.is_none() {
        disk::umount(VAR_C);
    }
    var
}

/// The configurations of `kernel`, a kernel's file or a UKI, booted with the root `tree`: of its release, in the
/// modules' directory or beside it, as Debian and Ubuntu have it; of every kernel in the tree when it does not say.
pub fn configs(tree: &Path, kernel: &Path) -> Vec<PathBuf> {
    let Some(release) = release(kernel) else { return kernel_bundle::configs(tree, None) };
    kernel_bundle::kernel_configs(tree, &release, kernel)
}

/// The configuration beside `kernel`, where that says its release: without its root.
pub fn beside(kernel: &Path) -> Vec<PathBuf> {
    release(kernel).map(|r| kernel.with_file_name(format!("config-{r}"))).into_iter().collect()
}

/// The release of a UKI, or of a kernel named as distributions install them: `vmlinuz-<release>`, `<release>/linux`
/// (BLS Type 1 as kernel-install lays it out), or `modules/<release>/vmlinuz` (openSUSE links /boot's to it).
fn release(kernel: &Path) -> Option<String> {
    let name = kernel.file_name()?.to_str()?;
    if let Some(r) = name.strip_prefix("vmlinuz-") {
        return Some(r.to_string());
    }
    if name.to_ascii_lowercase().ends_with(".efi") {
        let uname = uki::section(&mut psboot_rt::open_file(kernel, 0).ok()?, 0, ".uname", 4096).ok()??;
        return Some(String::from_utf8_lossy(&uname).trim_end_matches('\0').trim().into());
    }
    let dir = kernel.parent()?;
    let modules = || dir.parent().and_then(Path::file_name).is_some_and(|d| d == "modules");
    (name == "linux" || name == "vmlinuz" && modules()).then(|| dir.file_name()?.to_str().map(String::from))?
}

/// What /var is mounted from in `fstab`, and the subvolume.
fn var_in(fstab: &str) -> Option<(&str, Option<&str>)> {
    fstab.lines().map(|l| l.split_whitespace().collect::<Vec<_>>()).find_map(|f| match f[..] {
        [spec, "/var", _, options, ..] if !spec.starts_with('#') => Some((spec, subvol(options))),
        _ => None,
    })
}

fn subvol(options: &str) -> Option<&str> {
    options.split(',').find_map(|o| o.strip_prefix("subvol=")).map(|s| s.trim_matches('/'))
}

pub fn value<'a>(options: &'a [String], key: &str) -> Option<&'a str> {
    options.iter().rev().find_map(|a| a.strip_prefix(key))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kernels_release() {
        let of = |p: &str| release(Path::new(p));
        assert_eq!(of("/mnt/boot/vmlinuz-6.12.48+deb13-amd64").as_deref(), Some("6.12.48+deb13-amd64"));
        assert_eq!(of("/mnt/boot/abc/7.3.9-200.fc44.x86_64/linux").as_deref(), Some("7.3.9-200.fc44.x86_64"));
        assert_eq!(of("/mnt/usr/lib/modules/7.3.2-1-default/vmlinuz").as_deref(), Some("7.3.2-1-default"));
        for none in ["/mnt/boot/vmlinuz", "/mnt/boot/bzImage", "/mnt/EFI/Linux/none.efi"] {
            assert_eq!(of(none), None, "{none}");
        }
    }

    #[test]
    fn a_var_of_its_own() {
        let fedora = "# /etc/fstab\nUUID=a / btrfs subvol=root,compress=zstd:1 0 0\n\
            #UUID=x /var ext4 defaults 0 0\nUUID=a\t/var btrfs compress=zstd:1,subvol=/var 0 0\n";
        assert_eq!(var_in(fedora), Some(("UUID=a", Some("var"))));
        assert_eq!(var_in("/dev/vg/var /var xfs defaults 0 0\n"), Some(("/dev/vg/var", None)));
        assert_eq!(var_in("UUID=a / ext4 defaults\nUUID=b /var/log ext4 defaults 0 0\n/var\n"), None);
    }
}
