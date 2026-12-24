//! The old install moved aside at the top of the root, and the new install's deployment and /var found there.
use super::{SAVED, err};
use crate::bootc::Backend;
use crate::ps5::{MOVING_COMPOSEFS, MOVING_OSTREE, OLD_COMPOSEFS, OLD_OSTREE};
use crate::sys::{Res, log};
use std::fs::{self, File};
use std::io;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};

/// Top-level entries that are not the new install's.
pub(super) const KEEP: [&str; 6] = [OLD_OSTREE, OLD_COMPOSEFS, MOVING_OSTREE, MOVING_COMPOSEFS, SAVED, "lost+found"];

/// Where the old install waits while the new one is tried.
pub(super) fn old_dir(b: Backend) -> &'static str {
    match b {
        Backend::Ostree => OLD_OSTREE,
        Backend::Composefs => OLD_COMPOSEFS,
    }
}

/// Where the old install is moved to: it takes [`old_dir`]'s name once all of it is there.
pub(super) fn moving_dir(b: Backend) -> &'static str {
    match b {
        Backend::Ostree => MOVING_OSTREE,
        Backend::Composefs => MOVING_COMPOSEFS,
    }
}

const FS_IOC_GETFLAGS: libc::Ioctl = 0x8008_6601u32 as _;
const FS_IOC_SETFLAGS: libc::Ioctl = 0x4008_6602u32 as _;
const FS_IMMUTABLE_FL: i32 = 0x10;

/// chattr -i.
pub(super) fn mutable(p: &Path) -> Res {
    let f = File::open(p).map_err(err(p))?;
    let mut flags: i32 = 0;
    if unsafe { libc::ioctl(f.as_raw_fd(), FS_IOC_GETFLAGS, &mut flags) } != 0 || flags & FS_IMMUTABLE_FL == 0 {
        return Ok(());
    }
    flags &= !FS_IMMUTABLE_FL;
    match unsafe { libc::ioctl(f.as_raw_fd(), FS_IOC_SETFLAGS, &flags) } {
        0 => Ok(()),
        _ => Err(format!("{}: {}", p.display(), io::Error::last_os_error())),
    }
}

/// Top-level entries but [`KEEP`].
pub(super) fn new_entries(root: &Path) -> Res<Vec<PathBuf>> {
    let rd = fs::read_dir(root).map_err(err(root))?;
    Ok(rd.flatten().filter(|e| !KEEP.iter().any(|k| e.file_name() == *k)).map(|e| e.path()).collect())
}

/// Moves the old install of `from`, at the top of `t`, into [`old_dir`] by way of [`moving_dir`]. A run that stopped
/// half way leaves [`moving_dir`] behind. What is at the top then is still the old install's, and it follows the rest.
pub(super) fn move_old(t: &Path, from: Backend) -> Res {
    let (moving, old_root) = (t.join(moving_dir(from)), t.join(old_dir(from)));
    mutable(t)?;
    if !moving.is_dir() {
        fs::create_dir(&moving).map_err(err(&moving))?;
    }
    for e in new_entries(t)? {
        let to = moving.join(e.file_name().unwrap());
        fs::rename(&e, &to).map_err(err(&e))?;
    }
    fs::rename(&moving, &old_root).map_err(err(&moving))?;
    log(&format!("the old install is in /{} now", old_dir(from)));
    Ok(())
}

/// The backend whose old install [`resume_move`] finishes moving on `m`, and what that does, for a question.
pub(super) fn pending_move(m: &Path) -> Option<(Backend, String)> {
    let b = Backend::ALL.into_iter().find(|&b| m.join(moving_dir(b)).is_dir())?;
    Some((b, format!("finishes moving the old install to /{}, which an earlier convert stopped in", old_dir(b))))
}

/// Finishes a move of the old install that an earlier run did not finish.
pub(super) fn resume_move(m: &Path) -> Res {
    for b in Backend::ALL.into_iter().filter(|&b| m.join(moving_dir(b)).is_dir()) {
        log(&format!("an earlier convert stopped while it moved the old install to /{}: going on", old_dir(b)));
        move_old(m, b)?;
    }
    Ok(())
}

pub(super) fn remove(p: &Path) -> Res {
    let m = fs::symlink_metadata(p).map_err(err(p))?;
    if m.is_dir() { fs::remove_dir_all(p) } else { fs::remove_file(p) }.map_err(err(p))
}

fn subdirs(d: PathBuf) -> impl Iterator<Item = PathBuf> {
    fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir())
}

/// root's ostree/deploy/<stateroot>/deploy/<deployment>.
pub(super) fn ostree_deployments(root: &Path) -> impl Iterator<Item = PathBuf> {
    subdirs(root.join("ostree/deploy")).flat_map(|s| subdirs(s.join("deploy")))
}

/// chattr -i on root and its ostree deployments, which ostree makes immutable.
pub(super) fn unlock_ostree(root: &Path) -> Res {
    mutable(root)?;
    ostree_deployments(root).try_for_each(|d| mutable(&d))
}

/// The new install's deployment, if bootc got that far: in state/deploy, or ostree/deploy/<stateroot>/deploy.
pub(super) fn deployment(root: &Path, b: Backend) -> Option<PathBuf> {
    match b {
        Backend::Composefs => subdirs(root.join("state/deploy")).next(),
        Backend::Ostree => ostree_deployments(root).next(),
    }
}

/// The new install's /var, beside its deployment dep.
pub(super) fn var_of(root: &Path, dep: &Path, b: Backend) -> PathBuf {
    match b {
        Backend::Composefs => root.join("state/os/default/var"),
        // ostree/deploy/<stateroot>/deploy/<deployment>
        Backend::Ostree => dep.parent().and_then(Path::parent).unwrap_or(root).join("var"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_install_moved_over_two_runs() {
        let m = std::env::temp_dir().join(format!("ps5-convert-move-{}", std::process::id()));
        let _ = fs::remove_dir_all(&m);
        // A run stopped after it had moved home. boot and ostree still belong to the old install.
        for d in ["boot/loader/entries", "ostree/deploy", "lost+found", "ps5-ostree.tmp/home"] {
            fs::create_dir_all(m.join(d)).unwrap();
        }
        let names = |d: &Path| {
            let mut v: Vec<_> = fs::read_dir(d).unwrap().map(|e| e.unwrap().file_name()).collect();
            v.sort();
            v
        };
        assert_eq!(new_entries(&m).unwrap().len(), 2);
        resume_move(&m).unwrap();
        assert_eq!(names(&m), ["lost+found", "ps5-ostree"]);
        assert_eq!(names(&m.join("ps5-ostree")), ["boot", "home", "ostree"]);
        assert!(m.join("ps5-ostree/boot/loader/entries").is_dir());
        resume_move(&m).unwrap();
        assert_eq!(names(&m), ["lost+found", "ps5-ostree"]);
        // When an old install is there twice, nothing of either is written over.
        fs::create_dir_all(m.join("ps5-composefs.tmp/state")).unwrap();
        fs::create_dir_all(m.join("ps5-composefs/state")).unwrap();
        assert!(resume_move(&m).is_err());
        assert!(m.join("ps5-composefs.tmp/state").is_dir() && m.join("ps5-ostree/ostree").is_dir());
        fs::remove_dir_all(&m).unwrap();
    }
}
