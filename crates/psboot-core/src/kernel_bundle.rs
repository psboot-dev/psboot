//! A kernel bundle's files read from a tree; the format itself is [`psboot_formats::kernel_bundle`].
pub use psboot_formats::kernel_bundle::*;
use std::fs;
use std::path::{Path, PathBuf};

/// The configurations of a tree's kernels: `release`'s, else every kernel's in usr/lib/modules.
pub fn configs(tree: &Path, release: Option<&str>) -> Vec<PathBuf> {
    let modules = tree.join("usr/lib/modules");
    match release {
        Some(r) => vec![modules.join(r).join("config")],
        None => fs::read_dir(modules).into_iter().flatten().flatten().map(|d| d.path().join("config")).collect(),
    }
}

/// Whether one of `configs` sets one of `symbols` (`CONFIG_<name>`), built in or as a module: the kernel is one the
/// machine runs. None when none can be read.
pub fn native(configs: &[PathBuf], symbols: &[String]) -> Option<bool> {
    let read: Vec<String> = configs.iter().filter_map(|c| fs::read_to_string(c).ok()).collect();
    native_in(&read, symbols)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_trees_kernel() {
        let t = std::env::temp_dir().join(format!("psboot-kernel-bundle-{}", std::process::id()));
        let _ = fs::remove_dir_all(&t);
        let m = t.join("usr/lib/modules");
        for (kver, config) in
            [("7.3.8-300.fc45.aarch64", "CONFIG_ARCH_APPLE=y\n"), ("7.3.4-401.asahi", "CONFIG_DRM_ASAHI=m\n")]
        {
            fs::create_dir_all(m.join(kver)).unwrap();
            fs::write(m.join(kver).join("config"), config).unwrap();
        }
        let asahi = ["CONFIG_DRM_ASAHI".to_string()];
        assert_eq!(native(&configs(&t, Some("7.3.8-300.fc45.aarch64")), &asahi), Some(false));
        assert_eq!(native(&configs(&t, Some("7.3.4-401.asahi")), &asahi), Some(true));
        assert_eq!(native(&configs(&t, None), &asahi), Some(true));
        assert_eq!(native(&configs(&t, Some("gone")), &asahi), None);
        assert_eq!(native(&configs(&t, None), &["CONFIG_ARCH_APPLE_X".into()]), Some(false));
        fs::remove_dir_all(&t).unwrap();
    }
}
