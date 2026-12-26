//! The old install moved aside at the top of the root, and the new install's deployment and /var found there.
use super::etc::ETC_CARRIED;
use super::old::old_install;
use super::{SAVED, err, other};
use crate::bootc::{Backend, has_entry};
use crate::sys::{Res, log, syncfs};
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
    /// `dir`'s name once the new install is deleted, while the old one is moved back.
    back: &'static str,
    /// `dir`'s name while `--finish` deletes it.
    gone: &'static str,
}

/// How far the old install is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum At {
    /// A convert stopped while it moved it aside: what is at the top is still the old install's.
    Moving,
    /// All of it is in [`Aside::dir`].
    Aside,
    /// A rollback stopped while it moved it back: what is at the top is the old install's again.
    Back,
    /// A `--finish` stopped while it deleted it.
    Gone,
}

/// What convert and `--finish` say to [`At::Back`].
pub(super) const ROLLBACK_STOPPED: &str = "an earlier --rollback stopped half way: run --rollback again";
/// What convert and `--rollback` say to [`At::Gone`].
pub(super) const FINISH_STOPPED: &str =
    "an earlier --finish stopped while it deleted the old install: run --finish again";

const OSTREE: Aside = Aside {
    backend: Backend::Ostree,
    dir: ".convert-old-ostree",
    moving: ".convert-moving-ostree",
    back: ".convert-back-ostree",
    gone: ".convert-gone-ostree",
};
const COMPOSEFS: Aside = Aside {
    backend: Backend::Composefs,
    dir: ".convert-old-composefs",
    moving: ".convert-moving-composefs",
    back: ".convert-back-composefs",
    gone: ".convert-gone-composefs",
};
/// 0.1's method's names, on a root that it left half way through a conversion.
const OSTREE_3: Aside = Aside {
    backend: Backend::Ostree,
    dir: "ps5-ostree",
    moving: "ps5-ostree.tmp",
    back: "ps5-ostree.back",
    gone: "ps5-ostree.gone",
};
const COMPOSEFS_3: Aside = Aside {
    backend: Backend::Composefs,
    dir: "ps5-composefs",
    moving: "ps5-composefs.tmp",
    back: "ps5-composefs.back",
    gone: "ps5-composefs.gone",
};
const ALL: [Aside; 4] = [OSTREE, COMPOSEFS, OSTREE_3, COMPOSEFS_3];

impl Aside {
    /// For a conversion that starts now.
    pub(super) fn new(old: Backend) -> Aside {
        match old {
            Backend::Ostree => OSTREE,
            Backend::Composefs => COMPOSEFS,
        }
    }

    fn name(&self, at: At) -> &'static str {
        match at {
            At::Moving => self.moving,
            At::Aside => self.dir,
            At::Back => self.back,
            At::Gone => self.gone,
        }
    }
}

/// Whether the top of `m` has what only an install of `b` has there.
fn holds(m: &Path, b: Backend) -> bool {
    match b {
        Backend::Ostree => m.join("ostree/deploy").exists(),
        Backend::Composefs => m.join("composefs").exists() || m.join("state").exists(),
    }
}

/// The old install that waits on `m`, and how far it is. Two are refused: which one the root's other files belong to
/// cannot be told.
pub(super) fn waiting(m: &Path) -> Res<Option<(Aside, At)>> {
    let dirs = ALL.into_iter().flat_map(|a| [At::Moving, At::Aside, At::Back, At::Gone].map(|at| (a, at)));
    let name = |(a, at): &(Aside, At)| a.name(*at);
    let found: Vec<_> = dirs.filter(|w| m.join(name(w)).is_dir()).collect();
    match found[..] {
        [] => Ok(None),
        // 0.1's rollback moves the old install back out of `dir` itself.
        [(a, At::Aside)] if [OSTREE_3, COMPOSEFS_3].contains(&a) && holds(m, a.backend) => Ok(Some((a, At::Back))),
        [one] => Ok(Some(one)),
        _ => Err(format!(
            "more than one old install at the top of the root: {}; nothing written",
            found.iter().map(name).collect::<Vec<_>>().join(", ")
        )),
    }
}

/// Top-level entries that are not the new install's.
pub(super) fn keep() -> impl Iterator<Item = &'static str> {
    ALL.into_iter().flat_map(|a| [a.dir, a.moving, a.back, a.gone]).chain([SAVED, "lost+found"])
}

/// A file in [`Aside`]'s directory, beside [`ETC_CARRIED`]: bootc's install beside the old one is whole.
const INSTALLED: &str = ".convert-installed";

/// Whether the new install is whole, with the old one in `old_root` and its /var at `old_var` there. Once /var has
/// moved into the new install it is, with or without the file.
pub(super) fn installed(old_root: &Path, old_var: &Path) -> bool {
    old_root.join(INSTALLED).exists() || !old_root.join(old_var).is_dir()
}

/// Runs `install`, which installs `to` at the top of `t`, unless an earlier run did ([`installed`]). What a run that
/// stopped in it left is deleted first. Returns the new deployment.
pub(super) fn install_once(
    t: &Path,
    old_root: &Path,
    old_var: &Path,
    to: Backend,
    install: impl FnOnce() -> Res,
) -> Res<PathBuf> {
    if installed(old_root, old_var) {
        return deployment(t, to).ok_or_else(|| {
            format!("the {} install has no deployment with an /etc: --rollback goes back to the old one", to.name())
        });
    }
    let _ = fs::remove_file(old_root.join(ETC_CARRIED));
    unlock_ostree(t)?;
    for e in new_entries(t)? {
        remove(&e)?;
    }
    install()?;
    let dep = deployment(t, to).ok_or("bootc made no deployment")?;
    if to == Backend::Ostree {
        has_entry(t)?;
    }
    // The install reaches the disk before the file that says it is whole.
    syncfs(t)?;
    let done = old_root.join(INSTALLED);
    File::create(&done).map_err(err(&done))?;
    Ok(dep)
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
        rename(&e, &moving.join(e.file_name().unwrap()))?;
    }
    rename(&moving, &old_root)?;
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

/// Deletes the new install and moves the old one back to the top with its /var, from where an earlier run stopped.
/// `boot` then deletes the new install's boot files.
pub(super) fn put_back(m: &Path, (aside, at): (Aside, At), boot: impl FnOnce() -> Res) -> Res {
    let (old_root, back) = (m.join(aside.dir), m.join(aside.back));
    if at == At::Moving {
        resume_move(m, aside)?;
    }
    if at != At::Back {
        let (old, to) = (old_install(&old_root, aside.backend, &[])?, other(aside.backend));
        let old_var = old_root.join(&old.var);
        if let Some(new_var) = new_var(m, to).filter(|_| !old_var.exists()) {
            rename(&new_var, &old_var)?;
        }
        // From here on the new install is not whole: a convert after a cut installs it again.
        for f in [ETC_CARRIED, INSTALLED] {
            let _ = fs::remove_file(old_root.join(f));
        }
        syncfs(m)?;
        unlock_ostree(m)?;
        for e in new_entries(m)? {
            remove(&e)?;
        }
    }
    if !back.is_dir() {
        rename(&old_root, &back)?;
    }
    for e in fs::read_dir(&back).map_err(err(&back))?.flatten() {
        rename(&e.path(), &m.join(e.file_name()))?;
    }
    boot()?;
    remove(&back)
}

/// Deletes the old install, from where an earlier run stopped, its boot files with `boot`.
pub(super) fn drop_old(m: &Path, (aside, at): (Aside, At), boot: impl FnOnce() -> Res) -> Res {
    let gone = m.join(aside.gone);
    if at != At::Gone {
        rename(&m.join(aside.dir), &gone)?;
    }
    // The old install is on the disk as gone before its boot files are.
    syncfs(m)?;
    boot()?;
    unlock_ostree(&gone)?;
    remove(&gone)
}

fn rename(from: &Path, to: &Path) -> Res {
    #[cfg(test)]
    tests::cut()?;
    fs::rename(from, to).map_err(err(from))
}

pub(super) fn remove(p: &Path) -> Res {
    #[cfg(test)]
    tests::cut()?;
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

/// The new install's deployments: in state/deploy, or ostree/deploy/<stateroot>/deploy.
pub(super) fn deployments(root: &Path, b: Backend) -> Vec<PathBuf> {
    match b {
        Backend::Composefs => subdirs(root.join("state/deploy")).collect(),
        Backend::Ostree => ostree_deployments(root).collect(),
    }
}

/// A deployment of the new install with an /etc: an update that was cut short leaves one without.
pub(super) fn deployment(root: &Path, b: Backend) -> Option<PathBuf> {
    deployments(root, b).into_iter().find(|d| d.join("etc").is_dir())
}

/// The new install's /var, whatever its deployments are like.
fn new_var(root: &Path, b: Backend) -> Option<PathBuf> {
    match b {
        Backend::Composefs => Some(root.join("state/os/default/var")).filter(|v| v.is_dir()),
        Backend::Ostree => subdirs(root.join("ostree/deploy")).map(|s| s.join("var")).find(|v| v.is_dir()),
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
    use std::cell::Cell;

    thread_local!(static STEPS: Cell<usize> = const { Cell::new(usize::MAX) });

    /// Fails once the test's steps are used up, as a power cut there.
    pub(super) fn cut() -> Res {
        STEPS.with(|s| {
            s.set(s.get().checked_sub(1).ok_or("cut")?);
            Ok(())
        })
    }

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
            assert_eq!(waiting(&m), Ok(Some((aside, At::Moving))));
            resume_move(&m, aside).unwrap();
            assert!(names(&m).len() == 2 && m.join("lost+found").is_dir());
            assert_eq!(names(&m.join(dir)), ["boot", "home", "ostree"]);
            assert!(m.join(dir).join("boot/loader/entries").is_dir());
            assert_eq!(waiting(&m), Ok(Some((aside, At::Aside))));
            assert!(new_entries(&m).unwrap().is_empty());
        }
        fs::remove_dir_all(&m).unwrap();
    }

    #[test]
    fn two_old_installs_are_refused() {
        let m = std::env::temp_dir().join(format!("psboot-method-two-{}", std::process::id()));
        let _ = fs::remove_dir_all(&m);
        fs::create_dir_all(m.join("boot")).unwrap();
        assert_eq!(waiting(&m), Ok(None));
        for (one, two) in [("ps5-ostree", ".convert-old-ostree"), ("ps5-composefs", "ps5-composefs.tmp")] {
            fs::create_dir(m.join(one)).unwrap();
            assert!(waiting(&m).is_ok_and(|w| w.is_some_and(|(a, at)| a.dir == one && at == At::Aside)));
            fs::create_dir(m.join(two)).unwrap();
            let e = waiting(&m).unwrap_err();
            assert!(e.contains(one) && e.contains(two) && e.ends_with("nothing written"), "{e}");
            fs::remove_dir(m.join(one)).unwrap();
            fs::remove_dir(m.join(two)).unwrap();
        }
        fs::remove_dir_all(&m).unwrap();
    }

    /// A small install of `b` in `root`: its files, in directories, and what makes [`old_install`] find it.
    fn an_install(root: &Path, b: Backend, var: bool) {
        let text = |p: &str, t: &str| {
            let p = root.join(p);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, t).unwrap();
        };
        match b {
            Backend::Ostree => {
                text("ostree/deploy/default/deploy/1.0/etc/of", "ostree");
                text("ostree/repo/config", "");
                fs::create_dir_all(root.join("ostree/boot.0")).unwrap();
                std::os::unix::fs::symlink("../deploy/default/deploy/1.0", root.join("ostree/boot.0/0")).unwrap();
                text("boot/loader/entries/a.conf", "version 1\noptions ostree=/ostree/boot.0/0\n");
            }
            Backend::Composefs => {
                text("state/deploy/ab/etc/of", "composefs");
                text("composefs/images/ab", "");
                // As bootc makes for both backends.
                text("ostree/bootc/x", "");
            }
        }
        text(".bootc-aleph.json", b.name());
        let at = if b == Backend::Ostree { "ostree/deploy/default" } else { "state/os/default" };
        fs::create_dir_all(root.join(at)).unwrap();
        if var {
            text(&format!("{at}/var/kept"), "");
        }
    }

    /// Every path under `d` with a file's text.
    fn tree(d: &Path) -> Vec<(PathBuf, String)> {
        let mut all = vec![];
        let mut dirs = vec![d.to_path_buf()];
        while let Some(at) = dirs.pop() {
            for e in fs::read_dir(at).unwrap().map(|e| e.unwrap().path()) {
                let is_dir = fs::symlink_metadata(&e).unwrap().is_dir();
                let text = if is_dir { String::new() } else { fs::read_to_string(&e).unwrap_or_default() };
                all.push((e.strip_prefix(d).unwrap().to_path_buf(), text));
                if is_dir {
                    dirs.push(e);
                }
            }
        }
        all.sort();
        all
    }

    /// Runs [`put_back`] with `steps` renames and deletions.
    fn put_back_for(m: &Path, steps: usize) -> Res {
        let old = waiting(m)?.expect("an old install");
        STEPS.set(steps);
        let r = put_back(m, old, || {
            let entry = m.join("lost+found/entry");
            if entry.exists() { remove(&entry) } else { cut() }
        });
        STEPS.set(usize::MAX);
        r
    }

    #[test]
    fn a_rollback_cut_short_at_each_step() {
        let dir = std::env::temp_dir().join(format!("psboot-method-back-{}", std::process::id()));
        let (m, want) = (dir.join("root"), dir.join("want"));
        for aside in ALL {
            for at in [At::Moving, At::Aside] {
                let mut cuts = 0;
                loop {
                    let _ = fs::remove_dir_all(&dir);
                    let old = m.join(aside.name(at));
                    // The new install has the old one's /var.
                    an_install(&want, aside.backend, true);
                    fs::create_dir_all(want.join("lost+found")).unwrap();
                    an_install(&old, aside.backend, at == At::Moving);
                    fs::create_dir_all(m.join("lost+found")).unwrap();
                    fs::write(m.join("lost+found/entry"), "").unwrap();
                    match at {
                        At::Moving => fs::rename(old.join("ostree"), m.join("ostree")).unwrap(),
                        _ => {
                            fs::write(old.join(ETC_CARRIED), "").unwrap();
                            fs::write(old.join(INSTALLED), "").unwrap();
                            an_install(&m, other(aside.backend), true);
                        }
                    }
                    let first = put_back_for(&m, cuts);
                    if first.is_ok() {
                        break;
                    }
                    assert_eq!(first, Err("cut".into()));
                    let _ = put_back_for(&m, 1);
                    put_back_for(&m, usize::MAX).unwrap();
                    assert_eq!(tree(&m), tree(&want), "{aside:?} {at:?}, cut after {cuts} steps");
                    cuts += 1;
                }
                assert_eq!(tree(&m), tree(&want));
                assert!(cuts > 6, "{cuts}");
            }
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_finish_cut_short_at_each_step() {
        let m = std::env::temp_dir().join(format!("psboot-method-finish-{}", std::process::id()));
        for aside in ALL {
            let want = [Ok(None), Ok(Some((aside, At::Aside))), Ok(Some((aside, At::Gone)))];
            for (steps, left) in [(0, &want[1]), (1, &want[2]), (2, &want[2]), (3, &want[0])] {
                let _ = fs::remove_dir_all(&m);
                an_install(&m, other(aside.backend), true);
                let new = tree(&m);
                an_install(&m.join(aside.dir), aside.backend, false);
                STEPS.set(steps);
                let r = drop_old(&m, (aside, At::Aside), cut);
                STEPS.set(usize::MAX);
                assert_eq!((r.is_ok(), &waiting(&m)), (steps == 3, left), "{aside:?}, cut after {steps} steps");
                if let Some(old) = waiting(&m).unwrap() {
                    drop_old(&m, old, || Ok(())).unwrap();
                }
                assert_eq!(tree(&m), new);
            }
        }
        fs::remove_dir_all(&m).unwrap();
    }

    /// The new install as bootc leaves it.
    fn bootc(m: &Path, b: Backend) -> Res {
        cut()?;
        let at = if b == Backend::Ostree { "ostree/deploy/default/deploy/1.0/etc" } else { "state/deploy/ab/etc" };
        fs::create_dir_all(m.join(at)).unwrap();
        cut()?;
        an_install(m, b, false);
        let var = new_var_dir(m, b);
        fs::create_dir_all(&var).unwrap();
        fs::write(var.join("image"), "").unwrap();
        Ok(())
    }

    fn new_var_dir(m: &Path, b: Backend) -> PathBuf {
        m.join(if b == Backend::Ostree { "ostree/deploy/default/var" } else { "state/os/default/var" })
    }

    fn old_var(b: Backend) -> &'static Path {
        Path::new(if b == Backend::Ostree { "ostree/deploy/default/var" } else { "state/os/default/var" })
    }

    #[test]
    fn an_install_cut_short_at_each_step() {
        let dir = std::env::temp_dir().join(format!("psboot-method-install-{}", std::process::id()));
        let (m, want) = (dir.join("root"), dir.join("want"));
        for aside in ALL {
            let (to, old) = (other(aside.backend), m.join(aside.dir));
            let once = |steps| {
                STEPS.set(steps);
                let r = install_once(&m, &old, old_var(aside.backend), to, || bootc(&m, to));
                STEPS.set(usize::MAX);
                r
            };
            let mut cuts = 0;
            loop {
                let _ = fs::remove_dir_all(&dir);
                bootc(&want, to).unwrap();
                an_install(&old, aside.backend, true);
                // What an earlier run left: an /etc with nothing in it.
                let _ = once(1);
                assert!(!installed(&old, old_var(aside.backend)));
                let first = once(cuts);
                if first.is_ok() {
                    break;
                }
                assert_eq!(first, Err("cut".into()));
                assert!(!installed(&old, old_var(aside.backend)), "{aside:?}, cut after {cuts} steps");
                once(usize::MAX).unwrap();
                let whole = tree(&m).into_iter().filter(|(p, _)| !p.starts_with(aside.dir)).collect::<Vec<_>>();
                assert_eq!(whole, tree(&want), "{aside:?}, cut after {cuts} steps");
                cuts += 1;
            }
            assert!(cuts > 2, "{cuts}");
            // Whole: not installed again.
            install_once(&m, &old, old_var(aside.backend), to, || Err("installed again".into())).unwrap();
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_ostree_install_without_an_entry_is_not_whole() {
        let m = std::env::temp_dir().join(format!("psboot-method-no-entry-{}", std::process::id()));
        let _ = fs::remove_dir_all(&m);
        let old = m.join(COMPOSEFS.dir);
        an_install(&old, Backend::Composefs, true);
        let r = install_once(&m, &old, old_var(Backend::Composefs), Backend::Ostree, || {
            an_install(&m, Backend::Ostree, true);
            fs::remove_file(m.join("boot/loader/entries/a.conf")).unwrap();
            Ok(())
        });
        assert!(r.unwrap_err().starts_with("bootc wrote no boot entry"));
        assert!(!installed(&old, old_var(Backend::Composefs)));
        fs::remove_dir_all(&m).unwrap();
    }

    /// The user's /var is in the new install, and an update that was cut short left a deployment without an /etc.
    #[test]
    fn a_var_that_moved_is_never_deleted() {
        let m = std::env::temp_dir().join(format!("psboot-method-var-moved-{}", std::process::id()));
        for aside in ALL {
            let (to, old) = (other(aside.backend), m.join(aside.dir));
            let deploys = m.join(if to == Backend::Ostree { "ostree/deploy/default/deploy" } else { "state/deploy" });
            for marked in [true, false] {
                let _ = fs::remove_dir_all(&m);
                an_install(&old, aside.backend, false);
                an_install(&m, to, true);
                for n in ["0.0", "zz"] {
                    fs::create_dir_all(deploys.join(n).join("usr")).unwrap();
                }
                if marked {
                    fs::write(old.join(INSTALLED), "").unwrap();
                }
                let before = tree(&m);
                let again = || install_once(&m, &old, old_var(aside.backend), to, || Err("installed again".into()));
                assert!(again().unwrap().join("etc/of").is_file());
                // No deployment has an /etc: refused, and a rollback still brings /var back.
                let whole = deployment(&m, to).unwrap();
                fs::rename(whole.join("etc"), m.join("lost")).unwrap();
                assert!(again().unwrap_err().contains("--rollback"));
                fs::rename(m.join("lost"), whole.join("etc")).unwrap();
                assert_eq!(tree(&m), before);
                fs::remove_dir_all(whole.join("etc")).unwrap();
                put_back(&m, (aside, At::Aside), || Ok(())).unwrap();
                assert!(m.join(old_var(aside.backend)).join("kept").is_file(), "{aside:?}");
            }
        }
        fs::remove_dir_all(&m).unwrap();
    }

    /// A rollback cut short after it brought /var back leaves an install that convert makes again.
    #[test]
    fn a_convert_after_a_rollback_cut_short() {
        let m = std::env::temp_dir().join(format!("psboot-method-back-convert-{}", std::process::id()));
        for aside in [OSTREE, COMPOSEFS] {
            let (to, old) = (other(aside.backend), m.join(aside.dir));
            let _ = fs::remove_dir_all(&m);
            an_install(&old, aside.backend, false);
            fs::write(old.join(INSTALLED), "").unwrap();
            an_install(&m, to, true);
            assert_eq!(put_back_for(&m, 2), Err("cut".into()));
            assert!(!installed(&old, old_var(aside.backend)));
            install_once(&m, &old, old_var(aside.backend), to, || bootc(&m, to)).unwrap();
            assert!(old.join(old_var(aside.backend)).join("kept").is_file());
        }
        fs::remove_dir_all(&m).unwrap();
    }

    #[test]
    fn a_new_ostree_install_with_a_composefs_directory() {
        let m = std::env::temp_dir().join(format!("psboot-method-unified-{}", std::process::id()));
        let _ = fs::remove_dir_all(&m);
        an_install(&m.join(COMPOSEFS.dir), Backend::Composefs, false);
        an_install(&m, Backend::Ostree, true);
        fs::create_dir(m.join("composefs")).unwrap();
        assert_eq!(waiting(&m), Ok(Some((COMPOSEFS, At::Aside))));
        fs::remove_dir_all(&m).unwrap();
    }

    #[test]
    fn a_rollback_0_1_cut_short() {
        let dir = std::env::temp_dir().join(format!("psboot-method-back-3-{}", std::process::id()));
        let (m, want) = (dir.join("root"), dir.join("want"));
        for (aside, back) in [(OSTREE_3, "ostree"), (COMPOSEFS_3, "composefs"), (COMPOSEFS_3, "state")] {
            let _ = fs::remove_dir_all(&dir);
            an_install(&want, aside.backend, true);
            an_install(&m.join(aside.dir), aside.backend, true);
            fs::rename(m.join(aside.dir).join(back), m.join(back)).unwrap();
            assert_eq!(waiting(&m), Ok(Some((aside, At::Back))));
            put_back(&m, (aside, At::Back), || Ok(())).unwrap();
            assert_eq!(tree(&m), tree(&want));
        }
        fs::remove_dir_all(&dir).unwrap();
    }
}
