//! `--rollback` and `--finish`: the new install or the old one deleted, and the composefs boot files with it.
use super::esp::{drop_composefs_boot, no_loader};
use super::moving::{
    Aside, At, FINISH_STOPPED, ROLLBACK_STOPPED, deployment, drop_old, put_back, resume_says, waiting,
};
use super::old::old_install;
use super::{Drive, SAVED, other};
use crate::bootc::Backend;
use crate::sys::{Res, ask, log, probe, run, unused, with_mounted};
use std::path::Path;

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
    let uuid = probe(&d.root)?.1;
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
            At::Gone => return Err(FINISH_STOPPED.into()),
            At::Back => {
                format!("finishes putting the old {} install back, which an earlier --rollback stopped in", from.name())
            }
        };
        ask(yes, &format!("This {what}."), "ROLLBACK")?;
        put_back(
            m,
            (aside, at),
            || if to == Backend::Composefs { drop_composefs_boot(&d.esp, &uuid) } else { Ok(()) },
        )?;
        unsafe { libc::sync() };
        log(&format!("the old {} install is back", from.name()));
        if to == Backend::Composefs && d.format_esp && no_loader(&d.esp) {
            log(&format!(
                "warning: {} has no boot loader: the conversion formatted it. Put the platform's boot files there \
                 before you start from it",
                d.esp
            ));
        }
        Ok(())
    })
}

pub fn finish(d: &Drive, yes: bool) -> Res {
    let uuid = probe(&d.root)?.1;
    with_root(&d.root, |m, half| {
        if let Some((Aside { backend: from, dir, .. }, at)) = half.filter(|h| h.1 != At::Gone) {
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
        if let Some(old) = half {
            let composefs = old.0.backend == Backend::Composefs;
            drop_old(m, old, || if composefs { drop_composefs_boot(&d.esp, &uuid) } else { Ok(()) })?;
        }
        if m.join(SAVED).is_dir() {
            run("btrfs", &["subvolume", "delete", &m.join(SAVED).to_string_lossy()])?;
        }
        log("the old install and ext4's copy are gone");
        Ok(())
    })
}
