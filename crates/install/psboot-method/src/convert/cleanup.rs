//! `--rollback` and `--finish`: the new install or the old one deleted, and the composefs boot files with it.
use super::etc::ETC_CARRIED;
use super::moving::{deployment, new_entries, old_dir, pending_move, remove, resume_move, unlock_ostree, var_of};
use super::old::{Old, old_install};
use super::{Drive, SAVED, err, other};
use crate::bootc::Backend;
use crate::sys::{Res, ask, log, run, unused, with_mounted};
use std::fs;
use std::path::{Component, Path, PathBuf};

/// Runs f with the root mounted, the backend whose old install waits there, if any, and the move of it that an earlier
/// convert did not finish ([`pending_move`]), which f asks about before it finishes it.
fn with_root(root: &str, f: impl FnOnce(&Path, Option<Backend>, Option<String>) -> Res) -> Res {
    unused(root)?;
    with_mounted(root, |m| {
        let (moving, pending) = pending_move(m).unzip();
        let half = moving.or_else(|| Backend::ALL.into_iter().find(|&b| m.join(old_dir(b)).is_dir()));
        if half.is_none() && !m.join(SAVED).is_dir() {
            return Err(format!("{root} has no old install and no {SAVED}: nothing converted"));
        }
        f(m, half, pending)
    })
}

/// Back to the old install; the file system stays (btrfs -> ext4 is a convert of its own).
pub fn rollback(d: &Drive, yes: bool) -> Res {
    let mut dropped = None;
    with_root(&d.root, |m, half, pending| {
        let Some(from) = half else {
            return Err("no old install waits there: --filesystem ext4 brings back ext4".into());
        };
        let old_root = m.join(old_dir(from));
        // Half way through a move, the old install is read once it is all in old_root.
        let old = if pending.is_none() { Some(old_install(&old_root, from, &[])?) } else { None };
        let to = other(from);
        dropped = Some(to);
        let first = pending.as_ref().map_or(String::new(), |p| format!("{p}, then "));
        ask(
            yes,
            &format!("This {first}deletes the {} install and puts the old {} one back.", to.name(), from.name()),
            "ROLLBACK",
        )?;
        resume_move(m)?;
        let old = match old {
            Some(o) => o,
            None => old_install(&old_root, from, &[])?,
        };
        put_back(m, from, &old)?;
        unsafe { libc::sync() };
        log(&format!("the old {} install is back", from.name()));
        Ok(())
    })?;
    if dropped == Some(Backend::Composefs) {
        drop_composefs_boot(&d.esp)?;
    }
    Ok(())
}

/// Deletes the new install and moves the old one back with its /var. The old install is `from`'s, and it waits in
/// [`old_dir`] as `old`.
fn put_back(m: &Path, from: Backend, old: &Old) -> Res {
    let (old_root, to) = (m.join(old_dir(from)), other(from));
    let old_var = old_root.join(&old.var);
    if let Some(dep) = deployment(m, to) {
        let new_var = var_of(m, &dep, to);
        if !old_var.exists() && new_var.is_dir() {
            fs::rename(&new_var, &old_var).map_err(err(&new_var))?;
        }
    }
    unlock_ostree(m)?;
    for e in new_entries(m)? {
        remove(&e)?;
    }
    let _ = fs::remove_file(old_root.join(ETC_CARRIED));
    for e in fs::read_dir(&old_root).map_err(err(&old_root))?.flatten() {
        fs::rename(e.path(), m.join(e.file_name())).map_err(err(&e.path()))?;
    }
    fs::remove_dir(&old_root).map_err(err(&old_root))
}

pub fn finish(d: &Drive, yes: bool) -> Res {
    let mut from = None;
    with_root(&d.root, |m, half, pending| {
        from = half;
        if let Some(from) = half {
            let old_root = m.join(old_dir(from));
            // The old install is moved before the new one is installed.
            if pending.is_some() || deployment(m, other(from)).is_none() {
                return Err(format!("no {} deployment: run convert first", other(from).name()));
            }
            let old = old_install(&old_root, from, &[])?;
            if old_root.join(&old.var).is_dir() {
                return Err(format!("{} is still there: run convert again to move /var", old.var.display()));
            }
        }
        ask(yes, "This deletes the old install and ext4's copy, where there are, for good.", "DELETE")?;
        if let Some(from) = half {
            let old_root = m.join(old_dir(from));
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
    use super::super::moving::ostree_deployments;
    use super::*;

    #[test]
    fn esp_files() {
        let m = Path::new("/mnt");
        assert_eq!(esp_file(m, " /EFI/Linux/a/vmlinuz "), Some(m.join("EFI/Linux/a/vmlinuz")));
        assert_eq!(esp_file(m, "./initrd"), Some(m.join("initrd")));
        assert_eq!(esp_file(m, "/../etc/shadow"), None);
        assert_eq!(esp_file(m, "EFI/../../etc/shadow"), None);
    }

    #[test]
    fn rollback_from_ostree() {
        let m = std::env::temp_dir().join(format!("ps5-convert-rollback-{}", std::process::id()));
        let _ = fs::remove_dir_all(&m);
        let old = m.join("ps5-composefs");
        fs::create_dir_all(old.join("state/deploy/abc")).unwrap();
        fs::create_dir_all(old.join("state/os/default")).unwrap();
        fs::create_dir_all(old.join("composefs")).unwrap();
        fs::write(old.join(ETC_CARRIED), "").unwrap();
        let dep = m.join("ostree/deploy/default/deploy/123.0");
        fs::create_dir_all(dep.join("etc")).unwrap();
        fs::write(dep.with_extension("0.origin"), "").unwrap();
        fs::create_dir_all(m.join("ostree/deploy/default/var/home")).unwrap();
        fs::create_dir_all(m.join("boot/loader/entries")).unwrap();
        fs::create_dir(m.join("lost+found")).unwrap();
        assert_eq!(ostree_deployments(&m).collect::<Vec<_>>(), [dep]);

        let o = old_install(&old, Backend::Composefs, &[]).unwrap();
        put_back(&m, Backend::Composefs, &o).unwrap();
        let mut top: Vec<_> = fs::read_dir(&m).unwrap().map(|e| e.unwrap().file_name()).collect();
        top.sort();
        assert_eq!(top, ["composefs", "lost+found", "state"]);
        assert!(m.join("state/deploy/abc").is_dir() && m.join("state/os/default/var/home").is_dir());
        fs::remove_dir_all(&m).unwrap();
    }
}
