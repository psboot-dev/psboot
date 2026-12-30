//! The switch to an entry's root without a kexec: its initrd unpacked over psboot's, then its init.
use super::{failed_boot, late_key_menu};
use crate::{log, measure, modules, scratch, stop};
use std::fs;
use std::io;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, exit};

/// The archive `initrd` over `root`. It is unpacked whole in `staged` first, a new directory on `root`'s file system,
/// so that one that does not unpack (no archive, no memory left for it) leaves `root` as it was; then its files are
/// moved over `root`'s.
#[cfg_attr(not(feature = "plugins"), allow(dead_code))]
pub(super) fn unpack_over(initrd: &Path, root: &Path, staged: &Path) -> io::Result<()> {
    let _ = fs::remove_dir_all(staged);
    let moved = fs::create_dir_all(staged)
        .and_then(|()| psboot_core::cpio::unpack_file(initrd, staged))
        .and_then(|()| move_over(staged, root, false))
        .and_then(|()| move_over(staged, root, true));
    let _ = fs::remove_dir_all(staged);
    moved
}

/// Moves what is in `from` over what is in `to` when `go`, else only says whether all of it can go there. A
/// directory goes into the one there, through `to`'s own links as an unpack there would; a file or a link takes
/// the place of one.
fn move_over(from: &Path, to: &Path, go: bool) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    let refused = |at: &Path, why: &str| io::Error::other(format!("{}: {why}", at.display()));
    let one_fs = fs::metadata(from)?.dev() == fs::metadata(to)?.dev();
    for e in fs::read_dir(from)? {
        let e = e?;
        let (src, dst) = (e.path(), to.join(e.file_name()));
        match (e.file_type()?.is_dir(), fs::symlink_metadata(&dst).ok()) {
            (true, Some(_)) if dst.is_dir() => move_over(&src, &dst, go)?,
            (true, Some(_)) => return Err(refused(&dst, "not a directory")),
            (false, Some(there)) if there.is_dir() => return Err(refused(&dst, "a directory")),
            _ if !one_fs => return Err(refused(&dst, "on another file system")),
            _ if go => fs::rename(&src, &dst)?,
            _ => {}
        }
    }
    Ok(())
}

/// Boots the archive `initrd` on the kernel that runs, without kexec: its files over psboot's initramfs, then its
/// /init as the first process, with no mount of psboot's but /dev, /proc and /sys. psboot is that process, or the
/// one that started psboot said in PSBOOT_SWITCH which exit status has it start /init in its own place (psboot-build's
/// /init does). Returns why not.
#[cfg_attr(not(feature = "plugins"), allow(dead_code))]
pub(crate) fn switch(title: &str, initrd: &Path) -> String {
    let code: Option<i32> = std::env::var("PSBOOT_SWITCH").ok().and_then(|c| c.parse().ok());
    if std::process::id() != 1 && code.is_none() {
        return "psboot's kernel runs only what psboot is the first process of, or its /init's PSBOOT_SWITCH".into();
    }
    log!("booting {title} on psboot's kernel");
    modules::all();
    late_key_menu();
    let measured = match measure::switched(initrd) {
        Ok(m) => m,
        Err(e) => return format!("{}: {e}", initrd.display()),
    };
    if let Err(e) = unpack_over(&measured, Path::new("/"), Path::new(scratch::SWITCH)) {
        return format!("{}: {e}", initrd.display());
    }
    let _ = fs::remove_file(initrd);
    let _ = fs::remove_file(measured);
    stop();
    crate::connection::forget();
    // What starts here gets no passphrase, so it finds no volume open either: the initrd that had one goes before
    // /tmp may be detached, the volumes after what may hold them is.
    #[cfg(feature = "luks")]
    let volumes_open = psboot_dm::luks::kept();
    #[cfg(feature = "luks")]
    if let Err(e) = psboot_dm::luks::forget() {
        log!("{}: {e}", psboot_dm::luks::KEYED);
    }
    #[cfg(feature = "luks")]
    super::forget_wrapped();
    let mounts = fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
    let mut points: Vec<String> = psboot_blk::mounts::mounts(&mounts).map(|m| m.at).collect();
    let kept =
        |p: &str| p == "/" || ["/dev", "/proc", "/sys"].iter().any(|k| p == *k || p.starts_with(&format!("{k}/")));
    points.retain(|p| !kept(p));
    // Mounts under others first.
    points.sort_by_key(|p| std::cmp::Reverse(p.len()));
    for p in points {
        let _ = std::ffi::CString::new(p).map(|c| unsafe { libc::umount2(c.as_ptr(), libc::MNT_DETACH) });
    }
    #[cfg(feature = "luks")]
    if volumes_open {
        for e in psboot_dm::dm::remove_made() {
            log!("{e}: stays");
        }
    }
    unsafe { libc::sync() };
    if let Some(c) = code.filter(|_| std::process::id() != 1) {
        exit(c);
    }
    let e = Command::new("/init").exec();
    failed_boot(format!("/init: {e}"))
}
