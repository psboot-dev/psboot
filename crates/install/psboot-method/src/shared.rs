//! `install --shared-esp ESP` puts composefs's kernels and entries on an ESP that holds the platform's loader
//! (psboot's, on a Mac) and keeps that loader. The ESP is never formatted, and bootc's `bootctl install` writes nothing
//! there ([`Bootctl`]). Every file that was on it before bootc ran is there after it, the same, or the install fails;
//! a file that bootc changed is put back from a copy, where there is one ([`COPIES`]).
use crate::sys::{Res, log, output, probe, with_mounted_as};
use std::ffi::CString;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// The least room free on the shared ESP: a kernel and its initrd, which are 110 MB (CentOS Stream) to 290 MB (Bazzite).
/// An update needs as much again, which [`Kept::after`] looks at once their size is known. The installer checks the same
/// (psboot-images' `settings::ESP_ROOM`).
pub const ROOM: u64 = 320 << 20;
/// The most the copies of the ESP's files take, which are in RAM. The smallest files are copied. The others are compared
/// by size and time.
const COPIES: u64 = 512 << 20;
/// bootc's entries, which a composefs system owns, its upgrades' staged entries, and the loader's config. bootc writes
/// the config over with the image's when the image ships one.
const ENTRIES: &str = "loader/entries";
const STAGED: &str = "loader/entries.staged";
const LOADER_CONF: &str = "loader/loader.conf";
/// How the ESP is mounted here.
const RO: &[&str] = &["-o", "ro,nodev,nosuid,noexec"];
const RW: &[&str] = &["-o", "nodev,nosuid,noexec"];

/// Each file on the ESP, from its top, and its SHA-256, or [`stamp`] when it has no copy.
pub type Files = Vec<(String, String)>;

/// The ESP's files as they were before bootc, and copies in a directory in /tmp, which is removed when this is
/// dropped.
pub struct Kept {
    esp: String,
    files: Files,
    copy: PathBuf,
    /// Bytes free on it.
    free: u64,
}

impl Drop for Kept {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.copy);
    }
}

/// Checks, before anything is written, that `esp` is FAT, holds no system's entries and no loader.conf, and has
/// [`ROOM`] free. Returns its files, their hashes and their copies.
pub fn before(esp: &str) -> Res<Kept> {
    match probe(esp)?.0.as_str() {
        "vfat" => {}
        k => return Err(format!("{esp} has {k}, not FAT: not an ESP; not installing")),
    }
    let copy = Path::new("/tmp").join(format!("method.esp.{}", std::process::id()));
    let mut kept = Kept { esp: esp.into(), files: vec![], copy, free: 0 };
    with_mounted_as(esp, RO, |top| {
        kept.free = free(top)?;
        refused(top, kept.free, &[], false).map_err(|e| format!("{esp}: {e}; not installing"))?;
        kept.files =
            copied(top, &kept.copy, COPIES).map_err(|e| format!("{esp}: no copy of its files: {e}; not installing"))?;
        Ok(())
    })?;
    let big: Vec<&str> = kept.files.iter().filter(|f| f.1.contains(' ')).map(|f| f.0.as_str()).collect();
    log(&format!(
        "{esp}: {} files, each to be there as it is after bootc; copies of {} are kept until then",
        kept.files.len(),
        kept.files.len() - big.len()
    ));
    if !big.is_empty() {
        log(&format!("{esp}: too large for a copy, compared by size and time: {}", big.join(", ")));
    }
    Ok(kept)
}

/// Checks, before anything is written, that `esp`, which is not formatted, takes the composefs system of a conversion.
/// `ours` finds the entries and files that an earlier run left there, which are deleted before bootc runs. `again`:
/// there was such a run, and a loader.conf is its bootc's.
pub fn takes_one(esp: &str, again: bool, ours: impl Fn(&Path) -> Res<(Vec<PathBuf>, Vec<PathBuf>)>) -> Res {
    match probe(esp)?.0.as_str() {
        "vfat" => {}
        k => return Err(format!("{esp} has {k}, not FAT: not an ESP; nothing written")),
    }
    with_mounted_as(esp, RO, |top| {
        let (entries, files) = ours(top)?;
        let theirs: u64 = files.iter().filter_map(|f| fs::metadata(f).ok()).map(|m| m.len()).sum();
        refused(top, free(top)? + theirs, &entries, again).map_err(|e| format!("{esp}: {e}; nothing written"))
    })
}

/// Why an ESP mounted at `top` with `free` bytes free takes no composefs system. The entries `ours` are no other
/// system's, and with `again` a loader.conf is none's.
fn refused(top: &Path, free: u64, ours: &[PathBuf], again: bool) -> Res {
    let others = |dir: &str| confs(&top.join(dir)).any(|p| !ours.contains(&p));
    if others(ENTRIES) || others(STAGED) || (ours.is_empty() && top.join(STAGED).exists()) {
        return Err(format!(
            "another system's boot entries are in {ENTRIES}, which a composefs system owns: one composefs system per ESP"
        ));
    }
    if !again && top.join(LOADER_CONF).exists() {
        return Err(format!("it has {LOADER_CONF}, which bootc writes over with the image's when the image ships one"));
    }
    if free < ROOM {
        return Err(format!("{} MiB free, and a composefs system needs {} MiB there", free >> 20, ROOM >> 20));
    }
    Ok(())
}

/// The `.conf` files in dir.
fn confs(dir: &Path) -> impl Iterator<Item = PathBuf> {
    let files = fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path());
    files.filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("conf")))
}

fn free(top: &Path) -> Res<u64> {
    let c = CString::new(top.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    match unsafe { libc::statvfs(c.as_ptr(), &mut s) } {
        0 => Ok(s.f_bavail as u64 * s.f_frsize as u64),
        _ => Err(format!("{}: {}", top.display(), std::io::Error::last_os_error())),
    }
}

/// Every file under `top`, by its path from there, sorted.
fn files(top: &Path) -> Res<Vec<String>> {
    let mut v = vec![];
    let mut dirs = vec![PathBuf::new()];
    while let Some(d) = dirs.pop() {
        let list = fs::read_dir(top.join(&d)).map_err(|e| format!("{}: {e}", top.join(&d).display()))?;
        for e in list.flatten() {
            let rel = d.join(e.file_name());
            match e.file_type() {
                Ok(t) if t.is_dir() => dirs.push(rel),
                _ => v.push(rel.to_string_lossy().into_owned()),
            }
        }
    }
    v.sort();
    Ok(v)
}

fn sha256(file: &Path) -> Res<String> {
    let path = file.to_string_lossy();
    let out = output("sha256sum", &["--", &path])?;
    out.split_whitespace().next().map(String::from).ok_or_else(|| format!("sha256sum {path}: no sum"))
}

/// A file's size and time, which stand for its SHA-256 where there is no copy of it.
fn stamp(file: &Path) -> Res<String> {
    let m = fs::metadata(file).map_err(|e| format!("{}: {e}", file.display()))?;
    Ok(format!("{} {}", m.len(), m.mtime()))
}

#[cfg(test)]
fn hashed(top: &Path) -> Res<Files> {
    files(top)?.into_iter().map(|f| sha256(&top.join(&f)).map(|h| (f, h))).collect()
}

/// Copies the smallest files under `top`, `most` bytes of them, to `to`, a new directory only root can read (the ESP may hold the loader's Wi-Fi
/// passwords). Returns the copies' hashes, so that what is put back is what is compared, and the other
/// files' [`stamp`]s.
fn copied(top: &Path, to: &Path, most: u64) -> Res<Files> {
    let io = |p: &Path, e: std::io::Error| format!("{}: {e}", p.display());
    fs::DirBuilder::new().mode(0o700).create(to).map_err(|e| io(to, e))?;
    let size = |f: &String| fs::metadata(top.join(f)).map_or(0, |m| m.len());
    let mut list: Vec<(u64, String)> = files(top)?.into_iter().map(|f| (size(&f), f)).collect();
    list.sort();
    let (mut kept, mut room) = (vec![], most);
    for (size, f) in list {
        if size > room {
            let s = stamp(&top.join(&f))?;
            kept.push((f, s));
            continue;
        }
        room -= size;
        let dst = to.join(&f);
        let dir = dst.parent().unwrap_or(to);
        fs::create_dir_all(dir).map_err(|e| io(dir, e))?;
        fs::copy(top.join(&f), &dst).map_err(|e| io(&dst, e))?;
        let sum = sha256(&dst)?;
        kept.push((f, sum));
    }
    kept.sort();
    Ok(kept)
}

/// The files of `was` that are not on the ESP at `top` as they were.
fn changed(top: &Path, was: &Files) -> Vec<String> {
    let differs = |(f, h): &&(String, String)| {
        let now = if h.contains(' ') { stamp(&top.join(f)) } else { sha256(&top.join(f)) };
        now.ok().as_ref() != Some(h)
    };
    was.iter().filter(differs).map(|(f, _)| f.clone()).collect()
}

impl Kept {
    /// Puts `changed` back on the ESP at `top` from their copies. Returns the files that are still not as they were.
    fn put_back(&self, top: &Path, changed: &[String]) -> Vec<String> {
        for f in changed {
            let to = top.join(f);
            let copy = fs::create_dir_all(to.parent().unwrap_or(top)).and_then(|_| fs::copy(self.copy.join(f), &to));
            if let Err(e) = copy {
                log(&format!("{}: {f}: not put back: {e}", self.esp));
            }
        }
        self::changed(top, &self.files)
    }

    /// Runs after bootc, however it went (`bootc`). Each file that is not as it was is put back from its copy. A
    /// loader.conf that bootc put there is removed (there was none before, see [`refused`]) because the platform's
    /// loader reads it for every system on the ESP. bootc's failure stays the failure, and a bootc that succeeded must
    /// have left its entries.
    pub fn after(&self, bootc: Res) -> Res {
        let ours = self.as_it_was(bootc.is_ok());
        match (bootc, ours) {
            (Err(b), Err(o)) => Err(format!("{b}; and {o}")),
            (b, o) => b.and(o),
        }
    }

    fn as_it_was(&self, done: bool) -> Res {
        let esp = self.esp.as_str();
        let (mut changed, mut conf, mut entries, mut left_free) = (vec![], false, false, 0);
        let mut look = |top: &Path| {
            changed = self::changed(top, &self.files);
            conf = top.join(LOADER_CONF).exists();
            entries = confs(&top.join(ENTRIES)).next().is_some();
            left_free = free(top)?;
            Ok(())
        };
        // A bootc that failed may have left the ESP mounted writable, and a read-only mount is refused then.
        with_mounted_as(esp, RO, &mut look).or_else(|_| with_mounted_as(esp, RW, &mut look))?;
        let (mut left, mut written) = (changed.clone(), Ok(()));
        if !changed.is_empty() || conf {
            written = with_mounted_as(esp, RW, |top| {
                left = self.put_back(top, &changed);
                match conf {
                    true => fs::remove_file(top.join(LOADER_CONF)).map_err(|e| format!("{esp}: {LOADER_CONF}: {e}")),
                    false => Ok(()),
                }
            });
        }
        if !left.is_empty() {
            return Err(format!(
                "bootc changed or removed what was on {esp}, which it was to keep, and these could not be put back: \
                 {}; check them before you start from it",
                left.join(", ")
            ));
        }
        written?;
        if conf {
            log(&format!("{esp}: the image's {LOADER_CONF} removed: it would be the loader's for every system there"));
        }
        match changed.is_empty() {
            true => log(&format!("{esp}: its {} files are as they were", self.files.len())),
            false => log(&format!(
                "{esp}: bootc changed or removed {}, which it was to keep: put back as they were",
                changed.join(", ")
            )),
        }
        if !done {
            return Ok(());
        }
        if !entries {
            return Err(format!("bootc wrote no boot entry in {ENTRIES} on {esp}"));
        }
        if let Some(w) = no_update(self.free, left_free) {
            log(&format!("warning: {esp}: {w}"));
        }
        Ok(())
    }
}

/// What to say of an ESP that had `before` bytes free and has `after` with the system's boot files on it, when an
/// update's do not fit beside them.
fn no_update(before: u64, after: u64) -> Option<String> {
    let used = before.saturating_sub(after);
    (after < used).then(|| {
        format!(
            "the system's kernel and initrd take {} MiB there and {} MiB are left: an update, which puts its own beside \
             them, will not fit",
            used.div_ceil(1 << 20),
            after >> 20
        )
    })
}

/// A directory with a `bootctl` that bootc finds first in PATH. Its `install` and `update` (of systemd-boot itself)
/// succeed and only make the directory of the loader.conf that bootc may copy there: the ESP's loader is the
/// platform's, and most images have no systemd-boot. `status`, `is-installed`, `list` and
/// options alone (`--version`) run the real bootctl, which only reads. Anything else is refused because it could
/// write there. The directory is removed when this is dropped.
pub struct Bootctl(PathBuf);

impl Bootctl {
    pub fn new() -> Res<Bootctl> {
        let real = which("bootctl").unwrap_or_default();
        if real.contains('\'') {
            return Err(format!("{real}: a bootctl with a quote in its path"));
        }
        let dir = Path::new("/tmp").join(format!("method.bootctl.{}", std::process::id()));
        let file = dir.join("bootctl");
        fs::create_dir_all(&dir)
            .and_then(|_| fs::write(&file, script(&real)))
            .and_then(|_| fs::set_permissions(&file, fs::Permissions::from_mode(0o755)))
            .map_err(|e| format!("{}: {e}", file.display()))?;
        Ok(Bootctl(dir))
    }

    /// PATH with this directory first.
    pub fn path(&self) -> String {
        let rest = std::env::var("PATH").unwrap_or_else(|_| "/usr/sbin:/usr/bin".into());
        format!("{}:{rest}", self.0.display())
    }
}

impl Drop for Bootctl {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The program `name` in PATH.
fn which(name: &str) -> Option<String> {
    let path = std::env::var("PATH").ok()?;
    path.split(':').map(|d| Path::new(d).join(name)).find(|p| p.is_file()).map(|p| p.to_string_lossy().into_owned())
}

fn script(real: &str) -> String {
    let run = match real {
        "" => "echo \"bootctl $*: no bootctl here\" >&2\nexit 1".to_string(),
        r => format!("exec '{r}' \"$@\""),
    };
    format!(
        "#!/bin/sh\n# bootc's bootctl: the ESP's loader is the platform's (psboot-method).\n\
         for a; do case $a in install|update) echo \"bootctl $a: not run: the ESP's loader is the platform's\" >&2\n\
         root= esp=; while [ $# -gt 0 ]; do case $1 in --root) root=$2;; --esp-path) esp=$2;; esac; shift; done\n\
         [ -z \"$esp\" ] || mkdir -p \"$root$esp/loader\"; exit;; esac; done\n\
         for a; do case $a in -*|status|is-installed|list) ;; *) echo \"bootctl $*: not run: the ESP's loader is \
         the platform's\" >&2; exit 1;; esac; done\n{run}\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn refusals() {
        let t = std::env::temp_dir().join(format!("psboot-method-shared-{}", std::process::id()));
        fs::create_dir_all(t.join(ENTRIES)).unwrap();
        fs::write(t.join(ENTRIES).join("README"), "").unwrap();
        assert_eq!(refused(&t, ROOM, &[], false), Ok(()));
        assert_eq!(
            refused(&t, ROOM - 1, &[], false),
            Err("319 MiB free, and a composefs system needs 320 MiB there".into())
        );
        fs::write(t.join(LOADER_CONF), "timeout 3\n").unwrap();
        assert!(refused(&t, ROOM, &[], false).unwrap_err().starts_with("it has loader/loader.conf"));
        assert_eq!(refused(&t, ROOM, &[], true), Ok(()));
        fs::remove_file(t.join(LOADER_CONF)).unwrap();
        fs::create_dir_all(t.join(STAGED)).unwrap();
        assert!(refused(&t, ROOM, &[], false).unwrap_err().ends_with("one composefs system per ESP"));
        fs::remove_dir(t.join(STAGED)).unwrap();
        fs::write(t.join(ENTRIES).join("other.conf"), "").unwrap();
        assert!(refused(&t, ROOM, &[], false).unwrap_err().ends_with("one composefs system per ESP"));
        // What an earlier run of the same conversion left is no other system's.
        let ours = [t.join(ENTRIES).join("other.conf")];
        assert_eq!(refused(&t, ROOM, &ours, true), Ok(()));
        fs::create_dir_all(t.join(STAGED)).unwrap();
        fs::write(t.join(STAGED).join("third.conf"), "").unwrap();
        assert!(refused(&t, ROOM, &ours, true).is_err());
        fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn room_for_an_update() {
        let mib = |n: u64| n << 20;
        assert_eq!(no_update(mib(1000), mib(720)), None);
        assert_eq!(no_update(mib(560), mib(280)), None);
        let said = no_update(mib(320), mib(45)).unwrap();
        assert!(said.contains("take 275 MiB there and 45 MiB are left"), "{said}");
    }

    #[test]
    fn kept_files() {
        let t = std::env::temp_dir().join(format!("psboot-method-kept-{}", std::process::id()));
        fs::create_dir_all(t.join("EFI/BOOT")).unwrap();
        fs::create_dir_all(t.join("m1n1")).unwrap();
        fs::write(t.join("EFI/BOOT/BOOTAA64.EFI"), "psboot").unwrap();
        fs::write(t.join("m1n1/boot.bin"), "m1n1").unwrap();
        let was = hashed(&t).unwrap();
        assert_eq!(was.iter().map(|f| f.0.as_str()).collect::<Vec<_>>(), ["EFI/BOOT/BOOTAA64.EFI", "m1n1/boot.bin"]);
        assert!(was.iter().all(|f| f.1.len() == 64 && f.1.bytes().all(|c| c.is_ascii_hexdigit())));
        assert_ne!(was[0].1, was[1].1);
        fs::create_dir_all(t.join("EFI/Linux/bootc_composefs-ab")).unwrap();
        fs::write(t.join("EFI/Linux/bootc_composefs-ab/vmlinuz"), "k").unwrap();
        assert!(changed(&t, &was).is_empty());
        fs::write(t.join("m1n1/boot.bin"), "other").unwrap();
        fs::remove_file(t.join("EFI/BOOT/BOOTAA64.EFI")).unwrap();
        assert_eq!(changed(&t, &was), ["EFI/BOOT/BOOTAA64.EFI", "m1n1/boot.bin"]);
        fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn put_back() {
        let t = std::env::temp_dir().join(format!("psboot-method-put-back-{}", std::process::id()));
        let (esp, copy) = (t.join("esp"), t.join("copy"));
        fs::create_dir_all(esp.join("EFI/BOOT")).unwrap();
        fs::create_dir_all(esp.join("m1n1")).unwrap();
        fs::write(esp.join("EFI/BOOT/BOOTAA64.EFI"), "psboot").unwrap();
        fs::write(esp.join("m1n1/boot.bin"), "m1n1").unwrap();
        fs::write(esp.join("same"), "same").unwrap();
        let kept = Kept { esp: "esp".into(), files: copied(&esp, &copy, COPIES).unwrap(), copy: copy.clone(), free: 0 };
        assert_eq!(fs::metadata(&copy).unwrap().permissions().mode() & 0o777, 0o700);
        // What a bootc that failed half way leaves: a file changed, a directory gone, files of its own.
        fs::write(esp.join("m1n1/boot.bin"), "other").unwrap();
        fs::remove_dir_all(esp.join("EFI")).unwrap();
        fs::create_dir_all(esp.join("loader/entries")).unwrap();
        fs::write(esp.join("loader/entries/new.conf"), "title new\n").unwrap();
        let changed = changed(&esp, &kept.files);
        assert_eq!(changed, ["EFI/BOOT/BOOTAA64.EFI", "m1n1/boot.bin"]);
        assert!(kept.put_back(&esp, &changed).is_empty());
        let read = |f: &str| fs::read_to_string(esp.join(f)).unwrap();
        assert_eq!((read("EFI/BOOT/BOOTAA64.EFI"), read("m1n1/boot.bin")), ("psboot".into(), "m1n1".into()));
        assert_eq!(read("loader/entries/new.conf"), "title new\n");
        // A directory where the file was is not removed: the file is named.
        fs::remove_file(esp.join("same")).unwrap();
        fs::create_dir(esp.join("same")).unwrap();
        assert_eq!(kept.put_back(&esp, &["same".into()]), ["same"]);
        drop(kept);
        assert!(!copy.exists());
        fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn files_too_large_for_a_copy() {
        let t = std::env::temp_dir().join(format!("psboot-method-large-{}", std::process::id()));
        let _ = fs::remove_dir_all(&t);
        let (esp, copy) = (t.join("esp"), t.join("copy"));
        fs::create_dir_all(&esp).unwrap();
        fs::write(esp.join("a.iso"), "0123456789").unwrap();
        fs::write(esp.join("psboot.efi"), "psboot").unwrap();
        fs::write(esp.join("small"), "x").unwrap();
        let kept = Kept { esp: "esp".into(), files: copied(&esp, &copy, 8).unwrap(), copy: copy.clone(), free: 0 };
        assert!(copy.join("psboot.efi").is_file() && copy.join("small").is_file() && !copy.join("a.iso").exists());
        assert!(changed(&esp, &kept.files).is_empty());
        fs::write(esp.join("a.iso"), "0123").unwrap();
        fs::write(esp.join("psboot.efi"), "other").unwrap();
        let changed = changed(&esp, &kept.files);
        assert_eq!(changed, ["a.iso", "psboot.efi"]);
        assert_eq!(kept.put_back(&esp, &changed), ["a.iso"]);
        assert_eq!(fs::read_to_string(esp.join("a.iso")).unwrap(), "0123");
        drop(kept);
        fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn stand_in() {
        let t = std::env::temp_dir().join(format!("psboot-method-bootctl-{}", std::process::id()));
        fs::create_dir_all(&t).unwrap();
        let (file, real) = (t.join("bootctl"), t.join("real"));
        fs::write(&real, "#!/bin/sh\necho \"$*\"\n").unwrap();
        fs::set_permissions(&real, fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(&file, script(&real.to_string_lossy())).unwrap();
        let run = |args: &[&str]| {
            let o = Command::new("sh").arg(&file).args(args).output().unwrap();
            (o.status.code(), String::from_utf8_lossy(&o.stdout).trim().to_string())
        };
        let root = t.join("a root").to_string_lossy().into_owned();
        assert_eq!(run(&["install", "--root", &root, "--esp-path", "/boot", "--no-variables"]), (Some(0), "".into()));
        assert!(t.join("a root/boot/loader").is_dir());
        assert_eq!(run(&["--root=/r", "update"]), (Some(0), "".into()));
        assert_eq!(run(&["--version"]), (Some(0), "--version".into()));
        assert_eq!(run(&["status", "--esp-path=/boot"]), (Some(0), "status --esp-path=/boot".into()));
        assert_eq!(run(&["remove"]).0, Some(1));
        assert_eq!(run(&["random-seed"]).0, Some(1));
        assert_eq!(run(&["--esp-path", "/boot", "status"]).0, Some(1));
        fs::write(&file, script("")).unwrap();
        assert_eq!(run(&["--version"]).0, Some(1));
        assert_eq!(run(&["install"]).0, Some(0));
        fs::remove_dir_all(&t).unwrap();
    }
}
