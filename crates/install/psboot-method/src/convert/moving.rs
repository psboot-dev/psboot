//! The old install moved aside at the top of the root, and the new install's deployment and /var found there.
use super::{SAVED, err};
use crate::bootc::Backend;
use crate::sys::{Res, log};
use std::fs::{self, File};
use std::io;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};

/// Where an old install waits, at the top of the root, while the new one is tried.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Aside {
    /// The old install's.
    pub(super) backend: Backend,
    /// The directory it waits in.
    pub(super) dir: &'static str,
    /// The directory it is moved into, which takes `dir`'s name once all of it is there.
    moving: &'static str,
}

const OSTREE: Aside = Aside { backend: Backend::Ostree, dir: ".convert-old-ostree", moving: ".convert-moving-ostree" };
const COMPOSEFS: Aside =
    Aside { backend: Backend::Composefs, dir: ".convert-old-composefs", moving: ".convert-moving-composefs" };
/// 0.1's method's names, on a root that it left half way through a conversion.
const OSTREE_3: Aside = Aside { backend: Backend::Ostree, dir: "ps5-ostree", moving: "ps5-ostree.tmp" };
const COMPOSEFS_3: Aside = Aside { backend: Backend::Composefs, dir: "ps5-composefs", moving: "ps5-composefs.tmp" };
const ALL: [Aside; 4] = [OSTREE, COMPOSEFS, OSTREE_3, COMPOSEFS_3];

impl Aside {
    /// For a conversion that starts now.
    pub(super) fn new(old: Backend) -> Aside {
        match old {
            Backend::Ostree => OSTREE,
            Backend::Composefs => COMPOSEFS,
        }
    }
}

/// The old install that waits on `m`, and whether an earlier run stopped while it moved it there. Two are refused:
/// which one the root's other files belong to cannot be told.
pub(super) fn waiting(m: &Path) -> Res<Option<(Aside, bool)>> {
    let dirs = ALL.into_iter().flat_map(|a| [(a, false), (a, true)]);
    let name = |(a, moving): &(Aside, bool)| if *moving { a.moving } else { a.dir };
    let found: Vec<_> = dirs.filter(|w| m.join(name(w)).is_dir()).collect();
    match found[..] {
        [] => Ok(None),
        [one] => Ok(Some(one)),
        _ => Err(format!(
            "more than one old install at the top of the root: {}; nothing written",
            found.iter().map(name).collect::<Vec<_>>().join(", ")
        )),
    }
}

/// Top-level entries that are not the new install's.
pub(super) fn keep() -> impl Iterator<Item = &'static str> {
    ALL.into_iter().flat_map(|a| [a.dir, a.moving]).chain([SAVED, "lost+found"])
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

/// Top-level entries but [`keep`]'s.
pub(super) fn new_entries(root: &Path) -> Res<Vec<PathBuf>> {
    let rd = fs::read_dir(root).map_err(err(root))?;
    Ok(rd.flatten().filter(|e| !keep().any(|k| e.file_name() == k)).map(|e| e.path()).collect())
}

/// Moves the old install at the top of `t` into `aside.dir` by way of `aside.moving`. A run that stopped half way
/// leaves `aside.moving` behind. What is at the top then is still the old install's, and it follows the rest.
pub(super) fn move_old(t: &Path, aside: Aside) -> Res {
    let (moving, old_root) = (t.join(aside.moving), t.join(aside.dir));
    mutable(t)?;
    if !moving.is_dir() {
        fs::create_dir(&moving).map_err(err(&moving))?;
    }
    for e in new_entries(t)? {
        let to = moving.join(e.file_name().unwrap());
        fs::rename(&e, &to).map_err(err(&e))?;
    }
    fs::rename(&moving, &old_root).map_err(err(&moving))?;
    log(&format!("the old install is in /{} now", aside.dir));
    Ok(())
}

/// What [`resume_move`] does, for a question.
pub(super) fn resume_says(aside: Aside) -> String {
    format!("finishes moving the old install to /{}, which an earlier convert stopped in", aside.dir)
}

/// Finishes a move of the old install that an earlier run did not finish.
pub(super) fn resume_move(m: &Path, aside: Aside) -> Res {
    log(&format!("an earlier convert stopped while it moved the old install to /{}: going on", aside.dir));
    move_old(m, aside)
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
        let m = std::env::temp_dir().join(format!("psboot-method-move-{}", std::process::id()));
        let names = |d: &Path| {
            let mut v: Vec<_> = fs::read_dir(d).unwrap().map(|e| e.unwrap().file_name()).collect();
            v.sort();
            v
        };
        for (aside, dir, moving) in [
            (Aside::new(Backend::Ostree), ".convert-old-ostree", ".convert-moving-ostree"),
            (Aside::new(Backend::Composefs), ".convert-old-composefs", ".convert-moving-composefs"),
            (OSTREE_3, "ps5-ostree", "ps5-ostree.tmp"),
            (COMPOSEFS_3, "ps5-composefs", "ps5-composefs.tmp"),
        ] {
            let _ = fs::remove_dir_all(&m);
            // A run stopped after it had moved home. boot and ostree still belong to the old install.
            for d in ["boot/loader/entries", "ostree/deploy", "lost+found", &format!("{moving}/home")] {
                fs::create_dir_all(m.join(d)).unwrap();
            }
            assert_eq!(new_entries(&m).unwrap().len(), 2);
            assert_eq!(waiting(&m), Ok(Some((aside, true))));
            resume_move(&m, aside).unwrap();
            assert!(names(&m).len() == 2 && m.join("lost+found").is_dir());
            assert_eq!(names(&m.join(dir)), ["boot", "home", "ostree"]);
            assert!(m.join(dir).join("boot/loader/entries").is_dir());
            assert_eq!(waiting(&m), Ok(Some((aside, false))));
            assert!(new_entries(&m).unwrap().is_empty());
        }
        fs::remove_dir_all(&m).unwrap();
    }

    #[test]
    fn two_old_installs_are_refused() {
        let m = std::env::temp_dir().join(format!("psboot-method-two-{}", std::process::id()));
        let _ = fs::remove_dir_all(&m);
        fs::create_dir_all(m.join("state/deploy")).unwrap();
        assert_eq!(waiting(&m), Ok(None));
        for (one, two) in [("ps5-ostree", ".convert-old-ostree"), ("ps5-composefs", "ps5-composefs.tmp")] {
            fs::create_dir(m.join(one)).unwrap();
            assert!(waiting(&m).is_ok_and(|w| w.is_some_and(|(a, moving)| a.dir == one && !moving)));
            fs::create_dir(m.join(two)).unwrap();
            let e = waiting(&m).unwrap_err();
            assert!(e.contains(one) && e.contains(two) && e.ends_with("nothing written"), "{e}");
            fs::remove_dir(m.join(one)).unwrap();
            fs::remove_dir(m.join(two)).unwrap();
        }
        fs::remove_dir_all(&m).unwrap();
    }
}
