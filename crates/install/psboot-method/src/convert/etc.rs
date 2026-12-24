//! The old install's changes to /etc, laid over the new deployment's /etc.
use super::err;
use crate::sys::{Res, log, out};
use std::fs::{self, File};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;

/// A file in [`Aside`](super::moving::Aside)'s directory, beside the old install. It says that the old install's /etc
/// changes are in the new deployment ([`carry_etc_once`]).
pub(super) const ETC_CARRIED: &str = ".convert-etc-carried";

/// What changed in old, a deployment's /etc, against base, its /usr/etc, relative to both.
struct Changes {
    copy: Vec<PathBuf>,
    delete: Vec<PathBuf>,
    /// Directories on both sides whose mode or owner changed.
    dirs: Vec<PathBuf>,
}

fn etc_changes(old: &Path, base: &Path) -> io::Result<Changes> {
    let (mut copy, mut delete, mut dirs) = (vec![], vec![], vec![]);
    let mut walk = vec![PathBuf::new()];
    while let Some(rel) = walk.pop() {
        let mut names: Vec<_> = fs::read_dir(old.join(&rel))?.flatten().map(|e| e.file_name()).collect();
        names.sort();
        for n in names {
            let r = rel.join(&n);
            let om = fs::symlink_metadata(old.join(&r))?;
            match fs::symlink_metadata(base.join(&r)) {
                Ok(bm) if om.is_dir() && bm.is_dir() => {
                    if mode_owner(&om) != mode_owner(&bm) {
                        dirs.push(r.clone());
                    }
                    walk.push(r)
                }
                Ok(bm) if same(&old.join(&r), &om, &base.join(&r), &bm) => {}
                _ => copy.push(r),
            }
        }
        for e in fs::read_dir(base.join(&rel))?.flatten() {
            let r = rel.join(e.file_name());
            if fs::symlink_metadata(old.join(&r)).is_err() {
                delete.push(r);
            }
        }
    }
    delete.sort();
    dirs.sort();
    Ok(Changes { copy, delete, dirs })
}

fn mode_owner(m: &fs::Metadata) -> (u32, u32, u32) {
    (m.mode(), m.uid(), m.gid())
}

fn same(a: &Path, am: &fs::Metadata, b: &Path, bm: &fs::Metadata) -> bool {
    if mode_owner(am) != mode_owner(bm) {
        return false;
    }
    if am.is_symlink() {
        return fs::read_link(a).ok() == fs::read_link(b).ok();
    }
    am.is_file() && am.len() == bm.len() && fs::read(a).ok() == fs::read(b).ok()
}

/// Applies to new, the new deployment's /etc, the changes that old, the old deployment's /etc, has against base, its
/// /usr/etc.
fn carry_etc(old: &Path, base: &Path, new: &Path) -> Res {
    let Changes { copy, delete, dirs } = etc_changes(old, base).map_err(|e| format!("/etc changes: {e}"))?;
    log(&format!(
        "/etc: {} changed or added, {} deleted, {} directories with another mode or owner",
        copy.len(),
        delete.len(),
        dirs.len()
    ));
    log("/etc: SELinux labels are not compared: what is not copied has the new image's");
    let rm = |p: &Path| match fs::symlink_metadata(p) {
        Ok(m) if m.is_dir() => fs::remove_dir_all(p).map_err(err(p)),
        Ok(_) => fs::remove_file(p).map_err(err(p)),
        Err(_) => Ok(()),
    };
    for d in &delete {
        out(&format!("  deleted: /etc/{}", d.display()));
        rm(&new.join(d))?;
    }
    for c in &copy {
        out(&format!("  copied: /etc/{}", c.display()));
        let (src, dst) = (fs::symlink_metadata(old.join(c)), fs::symlink_metadata(new.join(c)));
        if let (Ok(s), Ok(d)) = (src, dst)
            && (s.is_dir() != d.is_dir() || !s.is_dir())
        {
            rm(&new.join(c))?;
        }
    }
    // GNU cp keeps owners, modes and xattrs (SELinux labels).
    for chunk in copy.chunks(200) {
        let o = Command::new("cp")
            .args(["-a", "--parents", "-t"])
            .arg(new)
            .arg("--")
            .args(chunk)
            .current_dir(old)
            .output()
            .map_err(|e| format!("cp: {e}"))?;
        String::from_utf8_lossy(&o.stderr).lines().for_each(out);
        if !o.status.success() {
            return Err(format!("copying /etc changes failed ({})", o.status));
        }
    }
    // chmod and chown, as cp would copy the directory's files too.
    for r in &dirs {
        let (o, n) = (old.join(r), new.join(r));
        if !fs::symlink_metadata(&n).is_ok_and(|m| m.is_dir()) {
            continue;
        }
        out(&format!("  mode and owner: /etc/{}", r.display()));
        let m = fs::symlink_metadata(&o).map_err(err(&o))?;
        std::os::unix::fs::chown(&n, Some(m.uid()), Some(m.gid())).map_err(err(&n))?;
        fs::set_permissions(&n, fs::Permissions::from_mode(m.mode() & 0o7777)).map_err(err(&n))?;
    }
    Ok(())
}

/// Runs [`carry_etc`] once. It makes the file `done` when it is through. A later run finds that file and leaves the
/// new /etc as the user has it by then.
pub(super) fn carry_etc_once(done: &Path, old: &Path, base: &Path, new: &Path) -> Res {
    if done.exists() {
        log("/etc: the old install's changes came along in an earlier run; not again");
        return Ok(());
    }
    carry_etc(old, base, new)?;
    // The copied files reach the disk before the file that says they were copied.
    let dir = File::open(new).map_err(err(new))?;
    if unsafe { libc::syncfs(dir.as_raw_fd()) } != 0 {
        return Err(format!("{}: {}", new.display(), io::Error::last_os_error()));
    }
    File::create(done).map(drop).map_err(err(done))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn etc() {
        let d = std::env::temp_dir().join(format!("psboot-method-etc-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let (old, base) = (d.join("etc"), d.join("usr/etc"));
        for root in [&old, &base] {
            fs::create_dir_all(root.join("a/b")).unwrap();
            fs::write(root.join("same"), "x").unwrap();
            fs::write(root.join("a/b/same"), "x").unwrap();
            std::os::unix::fs::symlink("same", root.join("link")).unwrap();
        }
        fs::write(old.join("changed"), "new").unwrap();
        fs::write(base.join("changed"), "old").unwrap();
        fs::write(old.join("a/added"), "").unwrap();
        fs::create_dir(old.join("newdir")).unwrap();
        fs::write(old.join("newdir/f"), "").unwrap();
        fs::write(base.join("a/b/gone"), "").unwrap();
        fs::create_dir(base.join("gonedir")).unwrap();
        fs::set_permissions(old.join("a"), fs::Permissions::from_mode(0o700)).unwrap();
        fs::set_permissions(base.join("a"), fs::Permissions::from_mode(0o755)).unwrap();
        let Changes { copy, delete, dirs } = etc_changes(&old, &base).unwrap();
        let s = |v: Vec<PathBuf>| {
            let mut v: Vec<String> = v.into_iter().map(|p| p.display().to_string()).collect();
            v.sort();
            v
        };
        assert_eq!(s(copy), ["a/added", "changed", "newdir"]);
        assert_eq!(s(delete), ["a/b/gone", "gonedir"]);
        assert_eq!(s(dirs), ["a"]);
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn etc_named_like_an_option() {
        let d = std::env::temp_dir().join(format!("psboot-method-etc-dash-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let (old, base, new) = (d.join("old/etc"), d.join("old/usr/etc"), d.join("new/etc"));
        for etc in [&old, &base, &new] {
            fs::create_dir_all(etc).unwrap();
        }
        fs::write(old.join("-n"), "kept").unwrap();
        carry_etc(&old, &base, &new).unwrap();
        assert_eq!(fs::read_to_string(new.join("-n")).unwrap(), "kept");
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn etc_directory_mode() {
        let d = std::env::temp_dir().join(format!("psboot-method-etc-mode-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let (old, base, new) = (d.join("old/etc"), d.join("old/usr/etc"), d.join("new/etc"));
        for (etc, mode) in [(&old, 0o700), (&base, 0o755), (&new, 0o755)] {
            fs::create_dir_all(etc.join("ssl")).unwrap();
            fs::write(etc.join("ssl/cert"), "").unwrap();
            fs::set_permissions(etc.join("ssl"), fs::Permissions::from_mode(mode)).unwrap();
        }
        fs::write(new.join("ssl/new-cert"), "").unwrap();
        carry_etc(&old, &base, &new).unwrap();
        assert_eq!(fs::metadata(new.join("ssl")).unwrap().mode() & 0o7777, 0o700);
        // Only the directory: what the new image has in it stays.
        assert!(new.join("ssl/new-cert").is_file());
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn etc_carried_once() {
        let d = std::env::temp_dir().join(format!("psboot-method-etc-once-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        let (old, base, new, done) = (d.join("old/etc"), d.join("old/usr/etc"), d.join("new/etc"), d.join("done"));
        for (etc, shadow) in [(&old, "old password"), (&base, "image"), (&new, "image")] {
            fs::create_dir_all(etc).unwrap();
            fs::write(etc.join("shadow"), shadow).unwrap();
        }
        carry_etc_once(&done, &old, &base, &new).unwrap();
        assert_eq!(fs::read_to_string(new.join("shadow")).unwrap(), "old password");
        assert!(done.is_file());
        // The new system was started and the password changed there: convert again keeps it.
        fs::write(new.join("shadow"), "new password").unwrap();
        carry_etc_once(&done, &old, &base, &new).unwrap();
        assert_eq!(fs::read_to_string(new.join("shadow")).unwrap(), "new password");
        fs::remove_dir_all(&d).unwrap();
    }
}
