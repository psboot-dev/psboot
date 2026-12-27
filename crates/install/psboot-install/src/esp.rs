//! The ESP that a composefs system in free space shares with psboot, which was started from it: bootc puts the
//! system's kernels under `EFI/Linux` there and its entries in `loader/entries`, which the system owns; psboot's files
//! stay as they are. What is on it is read here before an install. What is the system's is deleted here after a
//! failed install and on `remove`: the files under `EFI/Linux` that its entries name and no other does, then those
//! entries, which name its root by `root=UUID=` (in `loader/entries` and an upgrade's `loader/entries.staged`), then
//! the directories that left empty under `EFI/Linux`, `loader/entries.staged` and `loader/entries`. After a failed
//! install also bootc's directories of kernels that were not there before it. Nothing else.
use crate::{Res, dev_name, log, mounts, sysfs};
use psboot_blk::gpt::{self, Entry};
use psboot_blk::probe::probe;
use psboot_formats::bls;
use psboot_images::settings::{Filesystem, SharedEsp};
use std::ffi::CString;
use std::fs;
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::FileTypeExt;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

pub const ENTRIES: &str = "loader/entries";
pub const STAGED: &str = "loader/entries.staged";
const LOADER_CONF: &str = "loader/loader.conf";
/// Where bootc puts the kernels: only files under it are deleted.
const KERNELS: &str = "EFI/Linux";
/// What bootc's directories there start with.
const BOOTC: &str = "bootc_composefs-";
/// The most an entry may be.
const ENTRY_MAX: u64 = 64 << 10;

/// The partition number of `esp` on `disk` (`/dev/nvme0n1`), if it is one of its partitions.
pub fn number_on(esp: &str, disk: &str) -> Option<u32> {
    let (name, disk) = (dev_name(esp)?, dev_name(disk)?);
    (psboot_blk::root::disk_of(&name) == disk).then_some(())?;
    sysfs(esp, "partition")?.parse().ok()
}

/// What `esp` is to a composefs system in the free space of `disk`, whose GPT has `table`: read with it mounted
/// read-only, where it is FAT and mounted nowhere; and bootc's [`kernels`] on it. Writes nothing.
pub fn found(esp: &str, disk: &str, table: &[Entry]) -> Res<(SharedEsp, Vec<String>)> {
    let n = number_on(esp, disk);
    let kind = |e: &&Entry| Some(e.n) == n && e.kind.eq_ignore_ascii_case(gpt::ESP);
    let mut s = SharedEsp {
        esp: table.iter().any(|e| kind(&e)),
        fat: probe(Path::new(esp)).is_some_and(|f| f.kind == "vfat"),
        same_drive: n.is_some(),
        mounted: mounts::of(esp).first().map(|m| m.display().to_string()),
        ..SharedEsp::default()
    };
    let mut there = vec![];
    if s.esp && s.fat && s.mounted.is_none() {
        (s.entries, s.loader_conf, s.free, there) =
            mounted(esp, true, |top| Ok((has_entries(top), top.join(LOADER_CONF).exists(), free(top)?, kernels(top))))?;
    }
    Ok((s, there))
}

/// bootc's directories of kernels on the ESP at `top`, by paths from there.
fn kernels(top: &Path) -> Vec<String> {
    let dirs = fs::read_dir(top.join(KERNELS)).into_iter().flatten().flatten();
    let dirs = dirs.filter(|d| d.file_type().is_ok_and(|t| t.is_dir()));
    let names = dirs.map(|d| d.file_name().to_string_lossy().into_owned());
    let bootcs = names.filter(|n| n.get(..BOOTC.len()).is_some_and(|start| same(start, BOOTC)));
    bootcs.map(|n| format!("{KERNELS}/{n}")).collect()
}

/// `loader/entries` has a `.conf`, or `loader/entries.staged` is there.
fn has_entries(top: &Path) -> bool {
    let conf = |e: fs::DirEntry| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("conf"));
    fs::read_dir(top.join(ENTRIES)).into_iter().flatten().flatten().any(conf) || top.join(STAGED).exists()
}

/// The file system UUID of the root on `part`, which its entries name; none where it has no root's file system.
pub fn root_uuid(part: &str) -> Option<String> {
    let f = probe(Path::new(part))?;
    (Filesystem::named(f.kind).is_ok() && !f.uuid.is_empty()).then_some(f.uuid)
}

/// What of the ESP at `top` is the root's whose file system has `uuid`, by paths from `top`: its entries, and the
/// files under [`KERNELS`] that they name, or that are in a directory of `left`, and no other entry names.
#[derive(Debug, Default, PartialEq)]
pub struct Owned {
    pub entries: Vec<String>,
    pub files: Vec<String>,
}

/// A path an entry names, from the top: none with `..` or out of it. FAT does not tell case apart.
fn named(p: &str) -> Option<String> {
    let p = p.trim_start_matches('/');
    let ok = !p.is_empty() && Path::new(p).components().all(|c| matches!(c, Component::Normal(_)));
    ok.then(|| p.to_string())
}

fn same(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

/// The entry files in `dir` under `top`: their paths and, where they read as one, the entries.
fn entries_in(top: &Path, dir: &str) -> Vec<(String, Option<bls::Entry>)> {
    let mut v: Vec<(String, Option<bls::Entry>)> = fs::read_dir(top.join(dir))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x.eq_ignore_ascii_case("conf")))
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .map(|e| {
            let text = psboot_rt::read_text(e.path(), ENTRY_MAX).ok();
            let entry = text.and_then(|t| bls::parse(&t).ok().flatten());
            (format!("{dir}/{}", e.file_name().to_string_lossy()), entry)
        })
        .collect();
    v.sort_by(|a, b| a.0.cmp(&b.0));
    v
}

/// An entry's `root=UUID=` names `uuid`.
fn names_root(e: &bls::Entry, uuid: &str) -> bool {
    bls::words(e).any(|w| w.strip_prefix("root=UUID=").is_some_and(|u| u.eq_ignore_ascii_case(uuid)))
}

pub fn owned(top: &Path, uuid: &str, left: &[String]) -> Owned {
    let all: Vec<(String, Option<bls::Entry>)> = [ENTRIES, STAGED].iter().flat_map(|d| entries_in(top, d)).collect();
    let (mine, others): (Vec<_>, Vec<_>) =
        all.into_iter().partition(|(_, e)| e.as_ref().is_some_and(|e| names_root(e, uuid)));
    let theirs: Vec<String> =
        others.iter().flat_map(|(_, e)| e.iter().flat_map(bls::entry_files)).filter_map(|p| named(&p)).collect();
    let kernels = format!("{KERNELS}/");
    let mut files: Vec<String> = vec![];
    let within = |d: &String| {
        let names = fs::read_dir(top.join(d)).into_iter().flatten().flatten().map(|f| f.file_name());
        names.map(|n| format!("{d}/{}", n.to_string_lossy())).collect::<Vec<_>>()
    };
    let by_entry = mine.iter().flat_map(|(_, e)| e.iter().flat_map(bls::entry_files)).filter_map(|p| named(&p));
    for p in by_entry.chain(left.iter().flat_map(within)) {
        let under = p.len() > kernels.len() && p.get(..kernels.len()).is_some_and(|start| same(start, &kernels));
        if under && !theirs.iter().any(|t| same(t, &p)) && !files.iter().any(|f| same(f, &p)) {
            files.push(p);
        }
    }
    files.retain(|f| fs::symlink_metadata(top.join(f)).is_ok_and(|m| m.is_file()));
    Owned { entries: mine.into_iter().map(|(p, _)| p).collect(), files }
}

/// [`owned`] deleted from the ESP at `top`, then the directories that left empty: those of the files under
/// [`KERNELS`], `loader/entries.staged` and `loader/entries`. After a failed install, `before` it the [`kernels`]
/// there: those made since go too, which bootc writes before the entry that names them. What was deleted, by paths from
/// `top`.
pub fn clean(top: &Path, uuid: &str, before: Option<&[String]>) -> Res<Vec<String>> {
    let new = |before: &[String]| kernels(top).into_iter().filter(|d| !before.iter().any(|b| same(b, d))).collect();
    let left: Vec<String> = before.map(new).unwrap_or_default();
    let o = owned(top, uuid, &left);
    let mut gone = vec![];
    // The entries last: a run that is cut short finds the rest by them.
    for p in o.files.iter().chain(&o.entries) {
        fs::remove_file(top.join(p)).map_err(|e| format!("{p}: {e}; deleted: {}", list(&gone)))?;
        gone.push(p.clone());
    }
    let mut dirs: Vec<PathBuf> = left.iter().map(PathBuf::from).collect();
    for f in &o.files {
        let mut d = Path::new(f).parent();
        while let Some(p) = d.filter(|p| p.components().count() > Path::new(KERNELS).components().count()) {
            if !dirs.contains(&p.to_path_buf()) {
                dirs.push(p.to_path_buf());
            }
            d = p.parent();
        }
    }
    dirs.sort_by_key(|d| std::cmp::Reverse(d.components().count()));
    let from = |d: &str| o.entries.iter().any(|e| Path::new(e).parent() == Some(Path::new(d)));
    dirs.extend([STAGED, ENTRIES].into_iter().filter(|d| from(d)).map(PathBuf::from));
    for d in dirs {
        match fs::remove_dir(top.join(&d)) {
            Ok(()) => gone.push(format!("{}/", d.display())),
            Err(e) if e.kind() == io::ErrorKind::DirectoryNotEmpty || e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("{}: {e}; deleted: {}", d.display(), list(&gone))),
        }
    }
    let t = fs::File::open(top).map_err(|e| format!("{}: {e}", top.display()))?;
    if unsafe { libc::syncfs(t.as_raw_fd()) } != 0 {
        return Err(format!("syncing: {}; deleted: {}", io::Error::last_os_error(), list(&gone)));
    }
    Ok(gone)
}

fn list(v: &[String]) -> String {
    if v.is_empty() { "nothing".into() } else { v.join(", ") }
}

/// What on `esp` is the root's on `part` ([`owned`]), read with it mounted read-only; none when `part` has no root's
/// file system. Refused while `esp` is mounted elsewhere.
pub fn owned_on(esp: &str, part: &str) -> Res<Option<(String, Owned)>> {
    let Some(uuid) = root_uuid(part) else { return Ok(None) };
    esp_ok(esp, "reading")?;
    let o = mounted(esp, true, |top| Ok(owned(top, &uuid, &[])))?;
    Ok(Some((uuid, o)))
}

/// [`clean`] on `esp` for the root of file system `uuid`, mounted on a directory of psboot-install's own; logged.
pub fn clean_on(esp: &str, uuid: &str, before: Option<&[String]>) -> Res {
    esp_ok(esp, "cleaning")?;
    let gone = mounted(esp, false, |top| clean(top, uuid, before)).map_err(|e| format!("{esp}: {e}"))?;
    match gone.is_empty() {
        true => log(&format!("{esp}: nothing of the root's (root=UUID={uuid})")),
        false => log(&format!("{esp}: deleted the root's {}", gone.join(", "))),
    }
    Ok(())
}

/// Free bytes on the file system at `top`.
pub(crate) fn free(top: &Path) -> Res<u64> {
    let c = CString::new(top.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
        return Err(format!("{}: {}", top.display(), io::Error::last_os_error()));
    }
    Ok(s.f_bavail as u64 * s.f_frsize as u64)
}

/// The ESP `dev` mounted on a directory of psboot-install's own, read-only or not, for f.
pub(crate) fn mounted<T>(dev: &str, ro: bool, f: impl FnOnce(&Path) -> Res<T>) -> Res<T> {
    static N: AtomicU32 = AtomicU32::new(0);
    let n = N.fetch_add(1, Ordering::Relaxed);
    let at = Path::new("/run").join(format!("psboot-install.esp.{}.{n}", std::process::id()));
    fs::create_dir_all("/run").and_then(|_| fs::create_dir(&at)).map_err(|e| format!("{}: {e}", at.display()))?;
    let c = |p: &Path| CString::new(p.as_os_str().as_bytes()).map_err(|e| e.to_string());
    let (cdev, cat) = (c(Path::new(dev))?, c(&at)?);
    let flags = libc::MS_NODEV | libc::MS_NOSUID | libc::MS_NOEXEC | if ro { libc::MS_RDONLY } else { 0 };
    let r = unsafe { libc::mount(cdev.as_ptr(), cat.as_ptr(), c"vfat".as_ptr(), flags, std::ptr::null()) };
    if r != 0 {
        let e = io::Error::last_os_error();
        let _ = fs::remove_dir(&at);
        return Err(match e.raw_os_error() {
            Some(libc::EBUSY) => format!("{dev} is in use: it is mounted"),
            _ => format!("mounting {dev}: {e}"),
        });
    }
    let r = match at.join("EFI").is_dir() {
        true => f(&at),
        false => Err(format!("{dev} has no EFI/ directory: not an ESP")),
    };
    // EBUSY: a child another thread forked holds a file of it until it execs; what f wrote is synced.
    let u = match unsafe { libc::umount(cat.as_ptr()) } {
        0 => Ok(()),
        _ if io::Error::last_os_error().raw_os_error() == Some(libc::EBUSY)
            && unsafe { libc::umount2(cat.as_ptr(), libc::MNT_DETACH) } == 0 =>
        {
            Ok(())
        }
        _ => Err(format!("unmounting {dev}: {}", io::Error::last_os_error())),
    };
    let _ = fs::remove_dir(&at);
    let v = r?;
    u.map(|_| v)
}

/// The partition `dev` when it is a FAT one mounted nowhere: a second mount of it would share the mounted one's
/// state, and the kernel refuses one read-write beside one read-only. `doing` it is refused otherwise.
fn esp_ok(dev: &str, doing: &str) -> Res {
    let m = fs::metadata(dev).map_err(|e| format!("{dev}: {e}"))?;
    if !m.file_type().is_block_device() {
        return Err(format!("{dev}: not a partition"));
    }
    match probe(Path::new(dev)).map(|f| f.kind) {
        Some("vfat") => {}
        k => return Err(format!("{dev} is not FAT ({}): not an ESP", k.unwrap_or("no file system"))),
    }
    match mounts::of(dev).first() {
        Some(m) => Err(format!("{dev} is mounted on {}; not {doing} it while it is", m.display())),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn tree(top: &Path, files: &[(&str, &str)]) {
        for (p, text) in files {
            fs::create_dir_all(top.join(p).parent().unwrap()).unwrap();
            fs::write(top.join(p), text).unwrap();
        }
    }

    /// Every file and directory under top, by its path from there.
    fn all(top: &Path) -> Vec<String> {
        let mut v = vec![];
        let mut dirs = vec![PathBuf::new()];
        while let Some(d) = dirs.pop() {
            for e in fs::read_dir(top.join(&d)).unwrap().flatten() {
                let rel = d.join(e.file_name());
                if e.file_type().unwrap().is_dir() {
                    v.push(format!("{}/", rel.display()));
                    dirs.push(rel);
                } else {
                    v.push(rel.display().to_string());
                }
            }
        }
        v.sort();
        v
    }

    const A: &str = "2a527c94-8e2c-4bb8-b908-4523641de005";
    const B: &str = "0f0e0d0c-0b0a-0908-0706-050403020100";

    fn entry(dir: &str, uuid: &str) -> String {
        format!(
            "title A\nlinux /EFI/Linux/{dir}/vmlinuz\ninitrd /EFI/Linux/{dir}/initrd\noptions root=UUID={uuid} rw \
             composefs=ab\n"
        )
    }

    /// psboot's files, a system's two deployments sharing a kernel, an upgrade staged, a foreign entry, and files
    /// that look like bootc's but no entry of the system names: only the system's entries and kernels go.
    #[test]
    fn the_roots_own() {
        let t = std::env::temp_dir().join(format!("psboot-install-esp-{}", std::process::id()));
        let _ = fs::remove_dir_all(&t);
        let psboot = [
            ("EFI/BOOT/BOOTAA64.EFI", "psboot"),
            ("m1n1/boot.bin", "m1n1"),
            ("psboot/config", "x"),
            ("EFI/Linux/other.efi", "a UKI"),
            ("EFI/Linux/bootc_composefs-zz/vmlinuz", "named by nothing"),
        ];
        tree(&t, &psboot);
        let mut before = all(&t);
        // The directory bootc made entries in stays.
        before.push("loader/".into());
        before.sort();
        let a1 = entry("bootc_composefs-a1", A);
        // The second deployment boots the first one's kernel.
        let a2 = a1.replace("title A", "title A 2");
        let staged = entry("bootc_composefs-a3", &A.to_uppercase());
        tree(
            &t,
            &[
                ("loader/entries/bootc_composefs-a1.conf", &a1),
                ("loader/entries/bootc_composefs-a2+3-0.conf", &a2),
                ("loader/entries.staged/bootc_composefs-a3.conf", &staged),
                ("EFI/Linux/bootc_composefs-a1/vmlinuz", "k1"),
                ("EFI/Linux/bootc_composefs-a1/initrd", "i1"),
                ("EFI/Linux/bootc_composefs-a3/vmlinuz", "k3"),
                ("EFI/Linux/bootc_composefs-a3/initrd", "i3"),
            ],
        );
        let o = owned(&t, A, &[]);
        assert_eq!(
            o.entries,
            [
                "loader/entries/bootc_composefs-a1.conf",
                "loader/entries/bootc_composefs-a2+3-0.conf",
                "loader/entries.staged/bootc_composefs-a3.conf"
            ]
        );
        assert_eq!(
            o.files,
            [
                "EFI/Linux/bootc_composefs-a1/vmlinuz",
                "EFI/Linux/bootc_composefs-a1/initrd",
                "EFI/Linux/bootc_composefs-a3/vmlinuz",
                "EFI/Linux/bootc_composefs-a3/initrd"
            ]
        );
        assert_eq!(owned(&t, B, &[]), Owned::default());
        clean(&t, A, None).unwrap();
        assert_eq!(all(&t), before);
        fs::remove_dir_all(&t).unwrap();
    }

    /// Another root's entry that names the same kernel keeps it, and the directories; an entry naming a file out of
    /// EFI/Linux, or out of the ESP, does not have it deleted; unreadable entries stay.
    #[test]
    fn shared_and_foreign() {
        let t = std::env::temp_dir().join(format!("psboot-install-esp-shared-{}", std::process::id()));
        let _ = fs::remove_dir_all(&t);
        let odd = format!("linux /EFI/BOOT/BOOTAA64.EFI\ninitrd /../x\noptions root=UUID={A}\n");
        tree(
            &t,
            &[
                ("EFI/BOOT/BOOTAA64.EFI", "psboot"),
                ("loader/entries/a.conf", &entry("k", A)),
                ("loader/entries/b.conf", &entry("k", B)),
                ("loader/entries/odd.conf", &odd),
                ("loader/entries/junk.conf", "not an entry\n"),
                ("EFI/Linux/k/vmlinuz", "k"),
                ("EFI/Linux/k/initrd", "i"),
            ],
        );
        let o = owned(&t, A, &[]);
        assert_eq!(o.entries, ["loader/entries/a.conf", "loader/entries/odd.conf"]);
        assert!(o.files.is_empty());
        let gone = clean(&t, A, None).unwrap();
        assert_eq!(gone, ["loader/entries/a.conf", "loader/entries/odd.conf"]);
        let left = all(&t);
        for f in ["EFI/BOOT/BOOTAA64.EFI", "EFI/Linux/k/vmlinuz", "loader/entries/b.conf", "loader/entries/junk.conf"] {
            assert!(left.contains(&f.to_string()), "{f}: {left:?}");
        }
        // Then b's: its kernel goes, and the directories it leaves empty; junk.conf keeps loader/entries.
        clean(&t, B, None).unwrap();
        assert_eq!(
            all(&t),
            [
                "EFI/",
                "EFI/BOOT/",
                "EFI/BOOT/BOOTAA64.EFI",
                "EFI/Linux/",
                "loader/",
                "loader/entries/",
                "loader/entries/junk.conf"
            ]
        );
        fs::remove_dir_all(&t).unwrap();
    }

    /// bootc stopped before its entry: what it made goes, what was there before it, or another entry names, stays.
    #[test]
    fn an_install_that_stopped() {
        let t = std::env::temp_dir().join(format!("psboot-install-esp-stopped-{}", std::process::id()));
        let _ = fs::remove_dir_all(&t);
        tree(
            &t,
            &[
                ("EFI/Linux/other.efi", "a UKI"),
                ("EFI/Linux/bootc_composefs-old/vmlinuz", "k"),
                ("loader/entries/b.conf", &entry("bootc_composefs-b", B)),
            ],
        );
        let before = kernels(&t);
        assert_eq!(before, ["EFI/Linux/bootc_composefs-old"]);
        tree(&t, &[("EFI/Linux/bootc_composefs-b/vmlinuz", "k")]);
        let there = all(&t);
        tree(&t, &[("EFI/Linux/bootc_composefs-a/vmlinuz", "k"), ("EFI/Linux/bootc_composefs-a/.tmp1", "i")]);
        fs::create_dir(t.join("EFI/Linux/bootc_composefs-empty")).unwrap();
        assert!(clean(&t, A, None).unwrap().is_empty(), "remove's");
        clean(&t, A, Some(&before)).unwrap();
        assert_eq!(all(&t), there);
        fs::remove_dir_all(&t).unwrap();
    }

    /// A path whose tenth byte is inside a character is not under EFI/Linux/: only the entry goes.
    #[test]
    fn a_name_that_is_not_ascii() {
        let t = std::env::temp_dir().join(format!("psboot-install-esp-utf8-{}", std::process::id()));
        let _ = fs::remove_dir_all(&t);
        let entry = format!("linux /EFI/Linuxé/vmlinuz\ninitrd /EFI/Linux/ü/initrd\noptions root=UUID={A}\n");
        tree(&t, &[("loader/entries/a.conf", &entry), ("EFI/Linuxé/vmlinuz", "k"), ("EFI/Linux/ü/initrd", "i")]);
        let o = owned(&t, A, &[]);
        assert_eq!(
            (o.entries, o.files),
            (vec!["loader/entries/a.conf".to_string()], vec!["EFI/Linux/ü/initrd".into()])
        );
        fs::remove_dir_all(&t).unwrap();
    }

    #[test]
    fn names() {
        assert_eq!(named("/EFI/Linux/a/vmlinuz").as_deref(), Some("EFI/Linux/a/vmlinuz"));
        for bad in ["/", "/EFI/../x", "//"] {
            assert_eq!(named(bad), None, "{bad}");
        }
    }

    fn have(cmd: &str) -> bool {
        Command::new("sh").args(["-c", &format!("command -v {cmd}")]).output().is_ok_and(|o| o.status.success())
    }

    /// A file system on a loop device.
    struct Fat {
        dev: String,
        dir: PathBuf,
    }

    impl Fat {
        fn new(name: &str, mkfs: &[&str]) -> Option<Fat> {
            let dir = std::env::temp_dir().join(format!("psboot-install-esp-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            let img = dir.join("esp.img");
            fs::File::create(&img).unwrap().set_len(64 << 20).unwrap();
            assert!(Command::new(mkfs[0]).args(&mkfs[1..]).arg(&img).output().unwrap().status.success());
            let o = Command::new("losetup").args(["-f", "--show"]).arg(&img).output().ok()?;
            let dev = String::from_utf8_lossy(&o.stdout).trim().to_string();
            if !o.status.success() || dev.is_empty() {
                return None;
            }
            Some(Fat { dev, dir })
        }

        fn mount(&self) -> PathBuf {
            let at = self.dir.join("mnt");
            fs::create_dir_all(&at).unwrap();
            assert!(Command::new("mount").arg(&self.dev).arg(&at).status().unwrap().success());
            at
        }

        fn umount(&self) {
            let _ = Command::new("umount").arg(self.dir.join("mnt")).status();
        }
    }

    impl Drop for Fat {
        fn drop(&mut self) {
            self.umount();
            let _ = Command::new("losetup").args(["-d", &self.dev]).status();
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    /// Refused: mounted, without EFI/, not FAT, not a partition. Unmounted while a child forked by another thread still
    /// holds one of its files, as one spawned beside it can.
    #[test]
    #[ignore = "needs root, losetup, mkfs.vfat and vfat"]
    fn an_esp_on_a_loop_device() {
        let fat = fs::read_to_string("/proc/filesystems").unwrap_or_default().contains("vfat");
        if unsafe { libc::geteuid() } != 0 || !fat || !have("mkfs.vfat") || !have("mkfs.ext4") {
            return;
        }
        let Some(esp) = Fat::new("busy", &["mkfs.vfat", "-n", "ESP"]) else { return };
        let at = esp.mount();
        assert_eq!(
            esp_ok(&esp.dev, "reading").unwrap_err(),
            format!("{} is mounted on {}; not reading it while it is", esp.dev, at.display())
        );
        esp.umount();
        esp_ok(&esp.dev, "reading").unwrap();
        assert_eq!(
            mounted(&esp.dev, true, |_| Ok(())).unwrap_err(),
            format!("{} has no EFI/ directory: not an ESP", esp.dev)
        );
        let Some(ext4) = Fat::new("ext4", &["mkfs.ext4", "-q", "-F"]) else { return };
        let e = esp_ok(&ext4.dev, "reading").unwrap_err();
        assert_eq!(e, format!("{} is not FAT (ext4): not an ESP", ext4.dev));
        assert_eq!(esp_ok("/dev/null", "reading").unwrap_err(), "/dev/null: not a partition");
        tree(&esp.mount(), &[("EFI/BOOT/BOOTX64.EFI", "psboot")]);
        esp.umount();
        let mut child = mounted(&esp.dev, true, |top| {
            let p = CString::new(top.join("EFI/BOOT/BOOTX64.EFI").as_os_str().as_bytes()).unwrap();
            let fd = unsafe { libc::open(p.as_ptr(), libc::O_RDONLY) };
            assert!(fd >= 0);
            let child = Command::new("sleep").arg("10").spawn().unwrap();
            unsafe { libc::close(fd) };
            Ok(child)
        })
        .unwrap();
        assert!(mounts::of(&esp.dev).is_empty());
        let _ = child.kill();
        let _ = child.wait();
    }
}
