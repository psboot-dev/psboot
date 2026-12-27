//! A kernel bundle's files read from a tree; the format itself is [`psboot_formats::kernel_bundle`].
use crate::rooted::real;
use psboot_formats::kernel_bundle::native_in;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};

/// More than a kernel's configuration has, some 300 kB.
const CONFIG_MAX: u64 = 4 << 20;

/// The configurations there are of a tree's kernels: `release`'s, else every kernel's in usr/lib/modules, and those
/// Debian and Ubuntu keep in /boot.
pub fn configs(tree: &Path, release: Option<&str>) -> Vec<PathBuf> {
    const MODULES: &str = "usr/lib/modules";
    let config = |r: &OsStr| Path::new(MODULES).join(r).join("config");
    let all = match release {
        Some(r) => vec![config(r.as_ref())],
        None => {
            let names = |dir: &str| {
                let dir = real(tree, dir).and_then(fs::read_dir);
                dir.into_iter().flatten().flatten().map(|e| e.file_name()).collect::<Vec<_>>()
            };
            let boot = names("boot").into_iter().filter(|n| n.as_encoded_bytes().starts_with(b"config-"));
            let boot = boot.map(|n| Path::new("boot").join(n));
            names(MODULES).iter().map(|r| config(r)).chain(boot).collect()
        }
    };
    all.iter().filter_map(|c| real(tree, c).ok()).collect()
}

/// The configurations of kernel `release` booted with `tree`: [`configs`], then `config-<release>` beside its kernel
/// file `kernel`, as Debian and Ubuntu have it.
pub fn kernel_configs(tree: &Path, release: &str, kernel: &Path) -> Vec<PathBuf> {
    let mut v = configs(tree, Some(release));
    v.push(kernel.with_file_name(format!("config-{release}")));
    v
}

/// Whether one of `configs` sets one of `symbols` (`CONFIG_<name>`), built in or as a module: the kernel is one the
/// machine runs. None when none can be read.
pub fn native(configs: &[PathBuf], symbols: &[String]) -> Option<bool> {
    let read: Vec<String> = configs.iter().filter_map(|c| psboot_rt::read_text(c, CONFIG_MAX).ok()).collect();
    native_in(&read, symbols)
}

/// More than a script that ends in systemd has.
const SCRIPT_MAX: u64 = 64 << 10;

/// Whether the system in `tree`, booted with `options`, has another init than systemd. Not when there is none to be
/// seen: its /usr may be a file system of its own; nor when it is a script that starts systemd (NixOS' `init=`).
pub fn other_init<S: AsRef<str>>(tree: &Path, options: &[S]) -> bool {
    let named = options.iter().rev().find_map(|o| o.as_ref().strip_prefix("init="));
    let init = real(tree, named.unwrap_or("sbin/init"));
    let script = |p: &Path| {
        let text = psboot_rt::read_text(p, SCRIPT_MAX);
        text.is_ok_and(|t| t.starts_with("#!") && t.contains("/systemd/systemd"))
    };
    init.is_ok_and(|p| p.is_file() && p.file_name().is_some_and(|n| n != "systemd") && !script(&p))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_init_of_a_tree() {
        use std::os::unix::fs::symlink;
        let t = std::env::temp_dir().join(format!("psboot-kernel-bundle-init-{}", std::process::id()));
        let _ = fs::remove_dir_all(&t);
        for d in ["sbin", "bin", "usr/lib/systemd"] {
            fs::create_dir_all(t.join(d)).unwrap();
        }
        let none: [&str; 0] = [];
        assert!(!other_init(&t, &none));
        symlink("/usr/lib/systemd/systemd", t.join("sbin/init")).unwrap();
        assert!(!other_init(&t, &none), "/usr not there");
        fs::write(t.join("usr/lib/systemd/systemd"), "").unwrap();
        fs::write(t.join("bin/busybox"), "").unwrap();
        assert!(!other_init(&t, &none) && other_init(&t, &["root=x", "init=/bin/busybox"]));
        let script = |ends: &str| fs::write(t.join("bin/start"), format!("#!/bin/sh\nexec {ends} \"$@\"\n")).unwrap();
        script("/run/current-system/systemd/lib/systemd/systemd");
        assert!(!other_init(&t, &["init=/bin/start"]));
        script("/bin/busybox init");
        assert!(other_init(&t, &["init=/bin/start"]));
        fs::remove_file(t.join("sbin/init")).unwrap();
        symlink("/bin/busybox", t.join("sbin/init")).unwrap();
        assert!(other_init(&t, &none) && !other_init(&t, &["init=/usr/lib/systemd/systemd"]));
        fs::remove_dir_all(&t).unwrap();
    }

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
        // Debian's: beside the kernel in /boot, which may be on a file system of its own.
        fs::create_dir_all(t.join("boot")).unwrap();
        fs::write(t.join("boot/config-6.12.1"), "CONFIG_DRM_ASAHI=y\n").unwrap();
        let debian = kernel_configs(&t, "6.12.1", &t.join("boot/vmlinuz-6.12.1"));
        assert_eq!(debian, [t.join("boot/config-6.12.1")]);
        assert_eq!(native(&debian, &asahi), Some(true));
        fs::remove_dir_all(&m).unwrap();
        assert_eq!(native(&configs(&t, None), &asahi), Some(true));
        fs::remove_dir_all(&t).unwrap();
    }

    /// A config that is a link out of the tree, a device, or too long, is none.
    #[test]
    fn only_a_trees_own_files() {
        use std::os::unix::fs::symlink;
        let t = std::env::temp_dir().join(format!("psboot-kernel-bundle-links-{}", std::process::id()));
        let _ = fs::remove_dir_all(&t);
        let m = t.join("tree/usr/lib/modules");
        for d in ["out", "zero", "long", "in"] {
            fs::create_dir_all(m.join(d)).unwrap();
        }
        fs::write(t.join("config"), "CONFIG_A=y\n").unwrap();
        symlink("../../../../../config", m.join("out/config")).unwrap();
        symlink("/dev/zero", m.join("zero/config")).unwrap();
        fs::File::create(m.join("long/config")).unwrap().set_len(CONFIG_MAX + 1).unwrap();
        let of = |r| native(&configs(&t.join("tree"), r), &["CONFIG_A".into()]);
        assert_eq!((of(Some("out")), of(Some("../../../../..")), of(None)), (None, None, None));
        fs::write(t.join("tree/config"), "CONFIG_A=m\n").unwrap();
        symlink("/config", m.join("in/config")).unwrap();
        assert_eq!((of(Some("in")), of(None)), (Some(true), Some(true)), "a link as the tree has it");
        // Beside the kernel nothing says where its tree ends: no link at all.
        symlink("/dev/zero", t.join("config-1")).unwrap();
        assert_eq!(native(&kernel_configs(&t, "1", &t.join("vmlinuz-1")), &[]), None);
        fs::remove_dir_all(&t).unwrap();
    }
}
