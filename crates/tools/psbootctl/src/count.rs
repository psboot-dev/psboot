//! Boot counting from the booted system, as systemd-bless-boot does it with LoaderBootCountPath: psboot names the
//! entry file it counted in `psboot.counted=`, and `bless good` takes the counter off once boot-complete.target
//! is reached; `health` runs the checks before that target.
use psboot_bootc_layout::counted::{bad, good};
use psboot_core::bls::rename_new;
use std::ffi::CString;
use std::fs::{self, File};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

use crate::Result;

/// Where `bless` mounts the file system psboot.counted= names, and `update` the ESP psboot was started from.
const MNT: &str = "/run/psbootctl";
/// How long a health check may take: systemd's default for a unit's start.
const CHECK_TIMEOUT: Duration = Duration::from_secs(90);
/// The checks, /etc's in place of /usr/lib's of the same name.
const HEALTH: [&str; 2] = ["/usr/lib/psboot/health.d", "/etc/psboot/health.d"];

/// `psboot.counted=<file system UUID>:<path from its top>`: the file psboot renamed when it counted this boot.
fn counted(cmdline: &str) -> Option<(String, PathBuf)> {
    let v = cmdline.split_whitespace().rev().find_map(|a| a.strip_prefix("psboot.counted="))?;
    let (uuid, path) = v.split_once(':')?;
    let path = PathBuf::from(path);
    let plain = path.components().skip(1).all(|c| matches!(c, Component::Normal(_)));
    let ok = path.has_root() && plain && path.extension().is_some_and(|e| e == "conf") && !uuid.contains('/');
    ok.then(|| (uuid.to_string(), path))
}

/// Renames the counted file under `top` to the name `to` gives it; already done when only that is there.
fn mark_in(top: &Path, path: &Path, to: fn(&Path) -> Option<PathBuf>) -> std::io::Result<Option<PathBuf>> {
    let file = top.join(path.strip_prefix("/").unwrap_or(path));
    let Some(to) = to(&file).filter(|t| *t != file) else { return Ok(None) };
    if fs::symlink_metadata(&file).is_err() && fs::symlink_metadata(&to).is_ok() {
        return Ok(None);
    }
    if fs::symlink_metadata(&to).is_ok() {
        return Err(std::io::Error::other(format!("{} is there already", to.display())));
    }
    rename_new(&file, &to)?;
    File::open(to.parent().unwrap())?.sync_all()?;
    Ok(Some(to))
}

/// What systemd-bless-boot status says of the counted file under `top`.
fn status_in(top: &Path, path: &Path) -> std::io::Result<&'static str> {
    let file = top.join(path.strip_prefix("/").unwrap_or(path));
    let there = |p: Option<PathBuf>| p.is_some_and(|p| fs::symlink_metadata(p).is_ok());
    if fs::symlink_metadata(&file).is_ok() {
        Ok("indeterminate")
    } else if there(good(&file)) {
        Ok("good")
    } else if there(bad(&file)) {
        Ok("bad")
    } else {
        Err(std::io::Error::new(std::io::ErrorKind::NotFound, "neither it nor its good or bad name is there"))
    }
}

/// The file system with the UUID `uuid` on [`MNT`] while `f` runs: a btrfs one's top level, from which
/// psboot.counted= names the path.
fn on_fs<T>(uuid: &str, rw: bool, f: impl FnOnce(&Path) -> std::io::Result<T>) -> Result<T> {
    on_dev(&Path::new("/dev/disk/by-uuid").join(uuid), rw, f)
}

/// [`on_fs`] for the device `dev`. Mounted already, a file system other than btrfs is mounted again as it is, since
/// the kernel refuses a second mount of it read-write beside a read-only one; one only read is then made read-only
/// on [`MNT`] alone.
pub(crate) fn on_dev<T>(dev: &Path, rw: bool, f: impl FnOnce(&Path) -> std::io::Result<T>) -> Result<T> {
    let fs = psboot_blk::probe::probe(dev).ok_or_else(|| format!("{}: no file system", dev.display()))?;
    let now = match fs.kind {
        "btrfs" => None,
        _ => {
            let rdev = fs::metadata(dev).map_err(|e| format!("{}: {e}", dev.display()))?.rdev();
            let mountinfo = fs::read_to_string("/proc/thread-self/mountinfo").unwrap_or_default();
            mounted_read_only(&mountinfo, (libc::major(rdev), libc::minor(rdev)))
        }
    };
    if rw && now == Some(true) {
        return Err(format!("{}: mounted read-only elsewhere; not changing it", dev.display()));
    }
    let ro = now.unwrap_or(!rw);
    let _ = fs::create_dir_all(MNT);
    let _ = fs::set_permissions(MNT, fs::Permissions::from_mode(0o700));
    own_mounts()?;
    let c = |s: &[u8]| CString::new(s).map_err(|e| e.to_string());
    let (node, at, kind) = (c(dev.as_os_str().as_bytes())?, c(MNT.as_bytes())?, c(fs.kind.as_bytes())?);
    let data = c(b"subvolid=5")?;
    let data = if fs.kind == "btrfs" { data.as_ptr().cast() } else { std::ptr::null() };
    let flags = libc::MS_NOSUID | libc::MS_NODEV | libc::MS_NOEXEC;
    let ro_flag = if ro { libc::MS_RDONLY } else { 0 };
    if unsafe { libc::mount(node.as_ptr(), at.as_ptr(), kind.as_ptr(), flags | ro_flag, data) } != 0 {
        return Err(format!("{}: not mounted: {}", dev.display(), std::io::Error::last_os_error()));
    }
    let only_read = flags | libc::MS_REMOUNT | libc::MS_BIND | libc::MS_RDONLY;
    let null = std::ptr::null();
    let r = match rw || ro || unsafe { libc::mount(null, at.as_ptr(), null, only_read, null.cast()) } == 0 {
        true => f(Path::new(MNT)),
        false => Err(std::io::Error::last_os_error()),
    };
    unsafe { libc::sync() };
    // Busy while a child another thread has forked holds a file f opened there, until the child execs.
    let end = Instant::now() + Duration::from_secs(2);
    while unsafe { libc::umount(at.as_ptr()) } != 0
        && std::io::Error::last_os_error().raw_os_error() == Some(libc::EBUSY)
        && Instant::now() < end
    {
        std::thread::sleep(Duration::from_millis(10));
    }
    r.map_err(|e| e.to_string())
}

/// A mount namespace of this process, so that `bless` and `update`, which run in one second of a boot, do not see each
/// other's [`MNT`]. What the system mounts still comes in: its automounts work.
fn own_mounts() -> Result {
    let null = std::ptr::null();
    let flags = libc::MS_REC | libc::MS_SLAVE;
    let done = unsafe {
        libc::unshare(libc::CLONE_NEWNS) == 0 && libc::mount(null, c"/".as_ptr(), null, flags, null.cast()) == 0
    };
    done.then_some(()).ok_or_else(|| format!("no mounts of its own: {}", std::io::Error::last_os_error()))
}

/// Whether the file system on the device `dev` (major, minor) is mounted read-only, as mountinfo's super options
/// say; None when it is not mounted.
fn mounted_read_only(mountinfo: &str, dev: (u32, u32)) -> Option<bool> {
    let dev = format!("{}:{}", dev.0, dev.1);
    mountinfo.lines().find_map(|l| {
        let (mount, sb) = l.split_once(" - ")?;
        (mount.split(' ').nth(2)? == dev).then(|| sb.split(' ').nth(2).is_some_and(|o| o.split(',').any(|o| o == "ro")))
    })
}

/// `psbootctl bless good|bad|status`, as systemd-bless-boot: the entry file psboot.counted= names loses its
/// counter, has no tries left, or is told.
pub fn bless(verb: &str) -> Result {
    let Some((uuid, path)) = counted(&psboot_rt::kernel_cmdline()) else {
        if verb == "status" {
            println!("clean");
            return Ok(());
        }
        return Err("not booted with boot counting in effect (no psboot.counted=)".into());
    };
    let at = |e: String| format!("{}: {e}", path.display());
    match verb {
        "status" => println!("{}", on_fs(&uuid, false, |top| status_in(top, &path)).map_err(at)?),
        _ => {
            let to = if verb == "good" { good } else { bad };
            if let Some(to) = on_fs(&uuid, true, |top| mark_in(top, &path, to)).map_err(at)? {
                println!("{}: {verb}", path.with_file_name(to.file_name().unwrap_or_default()).display());
            }
        }
    }
    Ok(())
}

/// Runs one check: an error when it fails, or has not ended after `limit` (it is killed, with what it started: its
/// process group). fork and execv, as gunzip, for std::process's size.
fn check(file: &Path, limit: Duration) -> Result {
    let f = CString::new(file.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
    let argv = [f.as_ptr(), std::ptr::null()];
    // SAFETY: the child calls only setpgid, execv and _exit.
    let pid = unsafe {
        match libc::fork() {
            0 => {
                libc::setpgid(0, 0);
                libc::execv(f.as_ptr(), argv.as_ptr());
                libc::_exit(127)
            }
            pid => pid,
        }
    };
    if pid < 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    let (end, mut st) = (Instant::now() + limit, 0);
    loop {
        match unsafe { libc::waitpid(pid, &mut st, libc::WNOHANG) } {
            0 if Instant::now() < end => std::thread::sleep(Duration::from_millis(100)),
            0 => {
                unsafe {
                    libc::kill(-pid, libc::SIGKILL);
                    libc::waitpid(pid, &mut st, 0);
                }
                return Err(format!("not done after {} s", limit.as_secs()));
            }
            p if p == pid => break,
            _ => return Err(std::io::Error::last_os_error().to_string()),
        }
    }
    match (libc::WIFEXITED(st), libc::WEXITSTATUS(st)) {
        (true, 0) => Ok(()),
        (true, n) => Err(format!("exit status: {n}")),
        _ => Err(format!("signal: {}", libc::WTERMSIG(st))),
    }
}

/// `psbootctl health`: what /usr/lib/psboot/health.d and /etc/psboot/health.d hold (/etc's in place of one of
/// the same name) runs before boot-complete.target; one that fails keeps the boot from counting as good.
pub fn health() -> Result {
    health_in(&HEALTH.map(Path::new), CHECK_TIMEOUT)
}

fn health_in(dirs: &[&Path], limit: Duration) -> Result {
    let mut checks = std::collections::BTreeMap::new();
    for dir in dirs {
        for f in fs::read_dir(dir).into_iter().flatten().flatten() {
            checks.insert(f.file_name(), f.path());
        }
    }
    let mut failed = vec![];
    for file in checks.values() {
        let ok = fs::metadata(file).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0);
        if !ok {
            continue;
        }
        match check(file, limit) {
            Ok(()) => println!("{}: good", file.display()),
            Err(e) => {
                eprintln!("psbootctl: {}: failed: {e}", file.display());
                failed.push(file.display().to_string());
            }
        }
    }
    if failed.is_empty() { Ok(()) } else { Err(format!("failed: {}", failed.join(" "))) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp(name: &str) -> PathBuf {
        let t = std::env::temp_dir().join(format!("psbootctl-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&t);
        fs::create_dir_all(&t).unwrap();
        t
    }

    // The fixtures and answers of psboot-ps5's count.rs as of 4a7892c: counted_arg, blessed, health_checks.

    #[test]
    fn counted_arg() {
        let c = |s: &str| counted(s);
        let file = "/root/boot/loader/entries/ostree-2+2-1.conf";
        assert_eq!(c(&format!("rw psboot.counted=ab-cd:{file}")), Some(("ab-cd".into(), file.into())));
        assert_eq!(c("psboot.counted=ab:/loader/entries/../../etc/x.conf"), None);
        assert_eq!(c("psboot.counted=ab:loader/entries/x+1.conf"), None);
        assert_eq!(c("psboot.counted=ab:/loader/entries/x+1"), None);
        assert_eq!(c("rw quiet"), None);
    }

    #[test]
    fn blessed() {
        let t = tmp("bless");
        let entries = t.join("loader/entries");
        fs::create_dir_all(&entries).unwrap();
        fs::write(entries.join("a+1-2.conf"), "x").unwrap();
        let p = Path::new("/loader/entries/a+1-2.conf");
        assert_eq!(mark_in(&t, p, good).unwrap(), Some(entries.join("a.conf")));
        assert_eq!(mark_in(&t, p, good).unwrap(), None, "done before");
        fs::write(entries.join("b+0-3.conf"), "x").unwrap();
        fs::write(entries.join("b.conf"), "x").unwrap();
        assert!(mark_in(&t, Path::new("/loader/entries/b+0-3.conf"), good).is_err());
        assert_eq!(mark_in(&t, Path::new("/loader/entries/c.conf"), good).unwrap(), None);
        fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn health_checks() {
        let t = tmp("health");
        let (lib, etc) = (t.join("lib"), t.join("etc"));
        let script = |dir: &Path, name: &str, body: &str| {
            fs::create_dir_all(dir).unwrap();
            fs::write(dir.join(name), format!("#!/bin/sh\n{body}\n")).unwrap();
            fs::set_permissions(dir.join(name), fs::Permissions::from_mode(0o755)).unwrap();
        };
        let run = || health_in(&[&lib, &etc], Duration::from_millis(300));
        assert_eq!(run(), Ok(()), "no checks");
        script(&lib, "10-ok", "true");
        script(&lib, "20-net", "exit 3");
        fs::write(lib.join("notes"), "not a check").unwrap();
        assert!(run().unwrap_err().ends_with("lib/20-net"));
        script(&etc, "20-net", "true");
        assert_eq!(run(), Ok(()), "/etc's in its place");
        script(&etc, "30-hangs", "sleep 30");
        let start = Instant::now();
        assert!(run().unwrap_err().ends_with("etc/30-hangs"));
        assert!(start.elapsed() < Duration::from_secs(5));
        fs::remove_dir_all(&t).unwrap();
    }

    // systemd-bless-boot's bad and status, which the psboot-ps5 command has not.

    #[test]
    fn bad_and_status() {
        let t = tmp("bad");
        let entries = t.join("loader/entries");
        fs::create_dir_all(&entries).unwrap();
        let (a, b) = (Path::new("/loader/entries/a+1-2.conf"), Path::new("/loader/entries/b+2.conf"));
        fs::write(entries.join("a+1-2.conf"), "x").unwrap();
        fs::write(entries.join("b+2.conf"), "x").unwrap();
        assert_eq!(status_in(&t, a).unwrap(), "indeterminate");
        assert_eq!(mark_in(&t, a, bad).unwrap(), Some(entries.join("a+0-2.conf")));
        assert_eq!(status_in(&t, a).unwrap(), "bad");
        assert_eq!(mark_in(&t, a, bad).unwrap(), None, "done before");
        assert_eq!(mark_in(&t, b, bad).unwrap(), Some(entries.join("b+0.conf")), "none done: no -0");
        assert_eq!(mark_in(&t, Path::new("/loader/entries/b+0.conf"), bad).unwrap(), None, "bad already");
        fs::write(entries.join("c+1-1.conf"), "x").unwrap();
        let c = Path::new("/loader/entries/c+1-1.conf");
        assert_eq!(mark_in(&t, c, good).unwrap(), Some(entries.join("c.conf")));
        assert_eq!(status_in(&t, c).unwrap(), "good");
        assert!(status_in(&t, Path::new("/loader/entries/d+1.conf")).is_err());
        fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn mounted_and_how() {
        let m = "29 1 259:2 / / rw,relatime shared:1 - ext4 /dev/nvme0n1p2 rw\n\
                 31 29 259:1 /EFI /boot/efi ro,nosuid master:2 - vfat /dev/nvme0n1p1 ro,fmask=0077\n\
                 32 29 7:0 / /mnt ro - ext4 /dev/loop0 rw\n";
        assert_eq!(mounted_read_only(m, (259, 2)), Some(false));
        assert_eq!(mounted_read_only(m, (259, 1)), Some(true));
        assert_eq!(mounted_read_only(m, (7, 0)), Some(false), "the super block's options, not the mount's");
        assert_eq!(mounted_read_only(m, (259, 3)), None);
    }

    /// An ext4 file system mounted elsewhere, read-write then read-only: told and blessed beside the first mount,
    /// refused blessing beside a read-only one.
    #[test]
    #[ignore = "needs root, losetup and ext4"]
    fn a_file_system_mounted_already() {
        // What on_dev copies would keep the mounts below.
        own_mounts().unwrap();
        let t = tmp("mounted");
        let img = t.join("fs.img");
        File::create(&img).unwrap().set_len(32 << 20).unwrap();
        let run = |cmd: &str, args: &[&str]| {
            let o = std::process::Command::new(cmd).args(args).output().unwrap();
            assert!(o.status.success(), "{cmd} {args:?}: {}", String::from_utf8_lossy(&o.stderr));
            String::from_utf8_lossy(&o.stdout).trim().to_string()
        };
        let img_s = img.to_str().unwrap();
        run("mkfs.ext4", &["-q", "-F", img_s]);
        let dev = run("losetup", &["-f", "--show", img_s]);
        let dir = t.join("elsewhere");
        fs::create_dir_all(&dir).unwrap();
        let dir_s = dir.to_str().unwrap();
        run("mount", &[&dev, dir_s]);
        fs::create_dir_all(dir.join("loader/entries")).unwrap();
        fs::write(dir.join("loader/entries/a+1.conf"), "x").unwrap();
        let p = Path::new("/loader/entries/a+1.conf");
        let told = on_dev(Path::new(&dev), false, |top| status_in(top, p));
        let blessed = on_dev(Path::new(&dev), true, |top| mark_in(top, p, good));
        run("umount", &[dir_s]);
        run("mount", &["-o", "ro", &dev, dir_s]);
        let refused = on_dev(Path::new(&dev), true, |top| mark_in(top, p, good));
        run("umount", &[dir_s]);
        run("losetup", &["-d", &dev]);
        fs::remove_dir_all(&t).unwrap();
        assert_eq!(told, Ok("indeterminate"));
        assert_eq!(blessed, Ok(Some(Path::new(MNT).join("loader/entries/a.conf"))));
        assert_eq!(refused, Err(format!("{dev}: mounted read-only elsewhere; not changing it")));
    }

    #[test]
    #[ignore = "needs root"]
    fn mounts_of_its_own() {
        let t = tmp("mounts");
        fs::create_dir_all(&t).unwrap();
        let at = CString::new(t.as_os_str().as_bytes()).unwrap();
        let inside = std::thread::spawn({
            let t = t.clone();
            move || {
                own_mounts().unwrap();
                let tmpfs = c"tmpfs".as_ptr();
                assert_eq!(unsafe { libc::mount(tmpfs, at.as_ptr(), tmpfs, 0, std::ptr::null()) }, 0);
                fs::write(t.join("x"), "").unwrap();
            }
        });
        inside.join().unwrap();
        assert!(!t.join("x").exists());
        fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn a_check_that_is_not_there_or_killed() {
        let t = tmp("check");
        assert!(check(&t.join("none"), Duration::from_secs(1)).is_err());
        let f = t.join("sig");
        fs::write(&f, "#!/bin/sh\nkill -9 $$\n").unwrap();
        fs::set_permissions(&f, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(check(&f, Duration::from_secs(5)), Err("signal: 9".into()));
        let (f, child) = (t.join("hangs"), t.join("child"));
        fs::write(&f, format!("#!/bin/sh\nsleep 30 &\necho $! > {}\nwait\n", child.display())).unwrap();
        fs::set_permissions(&f, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(check(&f, Duration::from_millis(500)), Err("not done after 0 s".into()));
        let child = fs::read_to_string(&child).unwrap();
        // Killed: gone, or a zombie where nothing reaps it, once the kernel has run it for the last time.
        let stat = || fs::read_to_string(format!("/proc/{}/stat", child.trim())).unwrap_or_default();
        let gone = |s: &str| s.is_empty() || s.contains(") Z ");
        let end = std::time::Instant::now() + Duration::from_secs(2);
        while !gone(&stat()) && std::time::Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(gone(&stat()), "{}", stat());
        fs::remove_dir_all(&t).unwrap();
    }
}
