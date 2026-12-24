//! `--rollback` and `--finish`: the new install or the old one deleted, and the composefs boot files with it.
use super::moving::{Aside, At, ROLLBACK_STOPPED, deployment, put_back, remove, resume_says, unlock_ostree, waiting};
use super::old::old_install;
use super::{Drive, SAVED, err, other};
use crate::bootc::Backend;
use crate::sys::{Res, ask, log, run, unused, with_mounted};
use std::fs;
use std::path::{Component, Path, PathBuf};

/// Runs f with the root mounted and the old install that waits there, if one does.
fn with_root(root: &str, f: impl FnOnce(&Path, Option<(Aside, At)>) -> Res) -> Res {
    unused(root)?;
    with_mounted(root, |m| {
        let half = waiting(m)?;
        if half.is_none() && !m.join(SAVED).is_dir() {
            return Err(format!("{root} has no old install and no {SAVED}: nothing converted"));
        }
        f(m, half)
    })
}

/// Back to the old install; the file system stays (btrfs -> ext4 is a convert of its own).
pub fn rollback(d: &Drive, yes: bool) -> Res {
    with_root(&d.root, |m, half| {
        let Some((aside, at)) = half else {
            return Err("no old install waits there: --filesystem ext4 brings back ext4".into());
        };
        let (from, to) = (aside.backend, other(aside.backend));
        let what = format!("deletes the {} install and puts the old {} one back", to.name(), from.name());
        let what = match at {
            At::Moving => format!("{}, then {what}", resume_says(aside)),
            At::Aside => {
                // Refused before the question where it cannot be read.
                old_install(&m.join(aside.dir), from, &[])?;
                what
            }
            At::Back => {
                format!("finishes putting the old {} install back, which an earlier --rollback stopped in", from.name())
            }
        };
        ask(yes, &format!("This {what}."), "ROLLBACK")?;
        put_back(m, (aside, at), || if to == Backend::Composefs { drop_composefs_boot(&d.esp) } else { Ok(()) })?;
        unsafe { libc::sync() };
        log(&format!("the old {} install is back", from.name()));
        Ok(())
    })
}

pub fn finish(d: &Drive, yes: bool) -> Res {
    let mut from = None;
    with_root(&d.root, |m, half| {
        from = half.map(|(a, _)| a.backend);
        if let Some((Aside { backend: from, dir, .. }, at)) = half {
            let old_root = m.join(dir);
            // The old install is moved before the new one is installed.
            if at == At::Back {
                return Err(ROLLBACK_STOPPED.into());
            }
            if at == At::Moving || deployment(m, other(from)).is_none() {
                return Err(format!("no {} deployment: run convert first", other(from).name()));
            }
            let old = old_install(&old_root, from, &[])?;
            if old_root.join(&old.var).is_dir() {
                return Err(format!("{} is still there: run convert again to move /var", old.var.display()));
            }
        }
        ask(yes, "This deletes the old install and ext4's copy, where there are, for good.", "DELETE")?;
        if let Some((aside, _)) = half {
            let old_root = m.join(aside.dir);
            unlock_ostree(&old_root)?;
            fs::remove_dir_all(&old_root).map_err(err(&old_root))?;
        }
        if m.join(SAVED).is_dir() {
            run("btrfs", &["subvolume", "delete", &m.join(SAVED).to_string_lossy()])?;
        }
        log("the old install and ext4's copy are gone");
        Ok(())
    })?;
    if from == Some(Backend::Composefs) {
        drop_composefs_boot(&d.esp)?;
    }
    Ok(())
}

/// An entry's linux or initrd file, if it stays inside the ESP at m.
fn esp_file(m: &Path, f: &str) -> Option<PathBuf> {
    let rel = Path::new(f.trim().trim_start_matches('/'));
    rel.components().all(|c| matches!(c, Component::Normal(_) | Component::CurDir)).then(|| m.join(rel))
}

/// Deletes the composefs install's entries on the ESP and the kernels they name. The root's own entries are the ones
/// that boot it now.
fn drop_composefs_boot(esp: &str) -> Res {
    with_mounted(esp, |m| {
        for e in fs::read_dir(m.join("loader/entries")).into_iter().flatten().flatten() {
            let text = fs::read_to_string(e.path()).unwrap_or_default();
            let composefs = |w: &str| w.starts_with("composefs=") || w.starts_with("composefs.digest=");
            if !text.lines().any(|l| l.strip_prefix("options ").is_some_and(|o| o.split_whitespace().any(composefs))) {
                continue;
            }
            for l in text.lines() {
                let Some(("linux" | "initrd", f)) = l.split_once(char::is_whitespace) else { continue };
                if let Some(f) = esp_file(m, f).filter(|f| f.is_file()) {
                    remove(&f)?;
                    // The kernel's directory goes too when it held only that kernel.
                    if let Some(d) = f.parent().filter(|d| *d != m) {
                        let _ = fs::remove_dir(d);
                    }
                }
            }
            remove(&e.path())?;
        }
        for e in fs::read_dir(m.join("EFI/Linux")).into_iter().flatten().flatten() {
            if e.file_name().to_string_lossy().starts_with("bootc_composefs-") {
                remove(&e.path())?;
            }
        }
        log(&format!("{esp}: the composefs install's kernels and entries are gone"));
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn esp_files() {
        let m = Path::new("/mnt");
        assert_eq!(esp_file(m, " /EFI/Linux/a/vmlinuz "), Some(m.join("EFI/Linux/a/vmlinuz")));
        assert_eq!(esp_file(m, "./initrd"), Some(m.join("initrd")));
        assert_eq!(esp_file(m, "/../etc/shadow"), None);
        assert_eq!(esp_file(m, "EFI/../../etc/shadow"), None);
    }
}
