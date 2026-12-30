//! psboot's own directory, as GRUB's prefix: `psboot` at the top of the partition its image was started from, as
//! the Boot Loader Interface's variables name it, or what `psboot.dir=<spec>[:<dir>]` on the kernel command line
//! names (no `<dir>`: `psboot` at the top of `<spec>`, which has no `:`).
use crate::disk;
use psboot_rt::{efivar, log};
use std::cell::Cell;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};
use std::sync::{Mutex, OnceLock};

/// Its directory at the top of its partition.
const TOP: &str = "psboot";

struct Home {
    /// By [`set`]: not looked for.
    given: bool,
    /// The device, and the directory on it.
    at: Option<(PathBuf, PathBuf)>,
}

static HOME: Mutex<Home> = Mutex::new(Home { given: false, at: None });

/// The whole disk [`HOME`]'s device is on, which [`holds_own_dir`] reads without the lock.
static DISK: AtomicPtr<String> = AtomicPtr::new(std::ptr::null_mut());

thread_local! {
    /// This thread is in [`find`], whose look ranks every disk.
    static FINDING: Cell<bool> = const { Cell::new(false) };
}

/// Keeps the disk of `at` in [`DISK`].
fn keep(at: Option<&(PathBuf, PathBuf)>) {
    let disk = at.and_then(|(dev, _)| dev.file_name()?.to_str()).map(psboot_blk::root::disk_of);
    if disk.as_ref() == known() {
        return;
    }
    // Leaked: a reader may still have the one before, and it changes only when the device does.
    DISK.store(disk.map_or(std::ptr::null_mut(), |d| Box::into_raw(Box::new(d))), Ordering::Release);
}

fn known() -> Option<&'static String> {
    // What it points to is never freed.
    unsafe { DISK.load(Ordering::Acquire).as_ref() }
}

/// `dir` on `dev`, exactly, as a plugin knows it.
pub fn set(dev: PathBuf, dir: PathBuf) {
    let mut h = HOME.lock().unwrap();
    *h = Home { given: true, at: clean(&dir).map(|dir| (dev, dir)) };
    keep(h.at.as_ref());
}

/// Whether the block device `name` (`sda`, `sda2`) is on the disk psboot's own directory is on: [`set`]'s device,
/// else the one [`find`] found last, which is psboot.dir='s, else the partition its image was started from. False
/// while none is known, and on the thread that is looking for it. It waits for no lock.
pub fn holds_own_dir(name: &str) -> bool {
    !FINDING.get() && known().is_some_and(|disk| *disk == psboot_blk::root::disk_of(name))
}

/// Its device, when that is there.
pub fn device() -> Option<PathBuf> {
    find();
    HOME.lock().unwrap().at.as_ref().map(|a| a.0.clone())
}

/// Whether `dev` is its device.
pub fn is(dev: &Path) -> bool {
    HOME.lock().unwrap().at.as_ref().is_some_and(|a| a.0 == dev)
}

/// Looks for its device, before the disks are scanned, unless it was [`set`].
pub fn find() {
    static PLACE: OnceLock<Option<(String, PathBuf)>> = OnceLock::new();
    static MISSED: AtomicBool = AtomicBool::new(false);
    let mut h = HOME.lock().unwrap();
    if h.given {
        return;
    }
    let Some((spec, dir)) = PLACE.get_or_init(place) else { return };
    FINDING.set(true);
    let at = disk::node(spec).map(|dev| (dev, dir.clone()));
    FINDING.set(false);
    match &at {
        Some((dev, dir)) if at != h.at => log!("its directory: /{} on {}", dir.display(), dev.display()),
        Some(_) => {}
        None if h.at.is_some() || !MISSED.swap(true, Ordering::Relaxed) => {
            log!("no {spec}, which its directory is on")
        }
        None => {}
    }
    h.at = at;
    keep(h.at.as_ref());
}

/// Its directory on `dev`, which is mounted on `root`, when that is its device and no part of the directory
/// that is there is a link or a file.
pub fn on(dev: &Path, root: &Path) -> Option<PathBuf> {
    let h = HOME.lock().unwrap();
    let (_, dir) = h.at.as_ref().filter(|a| a.0 == dev)?;
    let dir = within(root, dir, disk::subvolume(root).as_deref());
    plain(root, &dir).then_some(dir)
}

/// `dir` on the btrfs subvolume mounted on `root`, when it is there by its path from the top level, or is to be made there.
fn within(root: &Path, dir: &Path, subvolume: Option<&str>) -> PathBuf {
    let inside = subvolume.and_then(|s| dir.strip_prefix(s.trim_matches('/')).ok());
    inside.filter(|d| root.join(d).is_dir() || !root.join(dir).is_dir()).unwrap_or(dir).into()
}

fn plain(root: &Path, dir: &Path) -> bool {
    let mut p = root.to_path_buf();
    dir.components().all(|c| {
        p.push(c);
        fs::symlink_metadata(&p).map_or(true, |m| m.is_dir())
    })
}

fn place() -> Option<(String, PathBuf)> {
    psboot_rt::efivarfs();
    place_in(&psboot_rt::kernel_cmdline(), Path::new(psboot_rt::text(psboot_rt::EFIVARS)))
}

/// Its file system as psboot.root= names one, and the directory on it: the option on `kernel`, the kernel's own
/// command line (empty: none), else the partition the variables in `vars` name.
fn place_in(kernel: &str, vars: &Path) -> Option<(String, PathBuf)> {
    if let Some(v) = psboot_rt::option_in(kernel, "dir") {
        let (spec, dir) = v.split_once(':').map_or((v.as_str(), Path::new(TOP)), |(s, d)| (s, Path::new(d)));
        return Some((spec.to_string(), clean(dir)?)).filter(|_| !spec.is_empty());
    }
    // PartMBR is psboot-stub's own: an MBR disk's partition, as Linux's PARTUUID has it.
    let parts = [
        ("StubDevicePartUUID", efivar::LOADER),
        ("StubDevicePartMBR", efivar::PSBOOT),
        ("LoaderDevicePartUUID", efivar::LOADER),
    ];
    let part = parts.iter().find_map(|(part, guid)| text(vars, &format!("{part}-{guid}")))?;
    Some((format!("PARTUUID={part}"), TOP.into()))
}

/// The file psboot was started from: the file system as psboot.root= names it, and the path on it. As the stub
/// said: StubImageIdentifier on StubDevicePartUUID or StubDevicePartMBR; none where no stub said (psboot's kernel
/// started without UEFI, or over the network), and from a file system on no partition (a whole-disk FAT), which
/// the stub names nothing on: no PARTUUID names it.
pub fn image() -> Option<(String, PathBuf)> {
    psboot_rt::efivarfs();
    image_in(Path::new(psboot_rt::text(psboot_rt::EFIVARS)))
}

fn image_in(vars: &Path) -> Option<(String, PathBuf)> {
    let file = text(vars, &efivar::loader("StubImageIdentifier"))?;
    let parts = [("StubDevicePartUUID", efivar::LOADER), ("StubDevicePartMBR", efivar::PSBOOT)];
    let part = parts.iter().find_map(|(part, guid)| text(vars, &format!("{part}-{guid}")))?;
    let file = clean(Path::new(&file.replace('\\', "/")))?;
    (!file.as_os_str().is_empty()).then(|| (format!("PARTUUID={part}"), file))
}

/// The partition the running psboot was started from, as psboot.root= names one: the stub's (as [`image`] has it),
/// else the loader's LoaderDevicePartUUID; never psboot.dir='s, which may be another. psboot-install's update writes
/// psboot's new files there.
pub fn started_on() -> Option<String> {
    psboot_rt::efivarfs();
    started_on_in(Path::new(psboot_rt::text(psboot_rt::EFIVARS)))
}

/// The device node of [`started_on`].
pub fn started_node() -> Option<PathBuf> {
    started_on().and_then(|s| disk::node(&s))
}

/// The partition psboot was started from, by its LoaderDevicePartUUID, where that is a FAT not on a USB drive: on a
/// disk with several ESPs, as a Mac's, the system may have none mounted, or another system's. For the OS, which has
/// udev's links.
pub fn started_from() -> Option<PathBuf> {
    let uuid = efivar::text("LoaderDevicePartUUID")?.to_lowercase();
    psboot_blk::gpt::parse_guid(&uuid)?;
    let dev = fs::canonicalize(format!("/dev/disk/by-partuuid/{uuid}")).ok()?;
    let sys = fs::canonicalize(Path::new("/sys/class/block").join(dev.file_name()?)).ok()?;
    let usb = sys.components().any(|c| c.as_os_str().to_string_lossy().starts_with("usb"));
    (!usb && psboot_blk::probe::probe(&dev).is_some_and(|f| f.kind == "vfat")).then_some(dev)
}

/// Where UEFI looks for a boot loader, and the release's zip has psboot.efi.
pub const REMOVABLE: &str =
    if cfg!(target_arch = "aarch64") { "EFI/BOOT/BOOTAA64.EFI" } else { "EFI/BOOT/BOOTX64.EFI" };

/// The file `name` that comes with the psboot.efi `src`: beside it, else in `dir` of the release's zip `src` is in.
pub fn comes_with(src: &Path, name: &str, dir: &str) -> PathBuf {
    let beside = src.with_file_name(name);
    let src = fs::canonicalize(src).unwrap_or(src.into());
    let top = src.ancestors().nth(3).filter(|_| src.ends_with(REMOVABLE));
    let zip = top.map(|t| t.join(dir).join(name)).filter(|z| !beside.is_file() && z.is_file());
    zip.unwrap_or(beside)
}

fn started_on_in(vars: &Path) -> Option<String> {
    let loader = || text(vars, &format!("LoaderDevicePartUUID-{}", efivar::LOADER)).map(|p| format!("PARTUUID={p}"));
    image_in(vars).map(|(spec, _)| spec).or_else(loader)
}

/// A path for below a mount point: no `/` first, each `..` taking the name before it away; None where none is.
fn clean(path: &Path) -> Option<PathBuf> {
    let mut p = PathBuf::new();
    for c in path.components() {
        match c {
            Component::Normal(n) => p.push(n),
            Component::ParentDir if p.pop() => {}
            Component::ParentDir => return None,
            Component::RootDir | Component::CurDir | Component::Prefix(_) => {}
        }
    }
    Some(p)
}

/// A variable's text, by its efivarfs name, from the efivarfs at `vars`.
fn text(vars: &Path, name: &str) -> Option<String> {
    efivar::decode(&fs::read(vars.join(name)).ok()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn var(vars: &Path, name: &str, text: &str) {
        var_in(vars, &efivar::loader(name), text);
    }

    /// By its efivarfs name.
    fn var_in(vars: &Path, file: &str, text: &str) {
        let mut b = vec![6, 0, 0, 0];
        text.encode_utf16().chain([0]).for_each(|c| b.extend(c.to_le_bytes()));
        fs::write(vars.join(file), b).unwrap();
    }

    #[test]
    fn its_directory_in_a_subvolume() {
        let root = std::env::temp_dir().join(format!("psboot-home-subvolume-{}", std::process::id()));
        fs::create_dir_all(root.join("boot/psboot")).unwrap();
        let on = |dir: &str, s: Option<&str>| within(&root, Path::new(dir), s).display().to_string();
        assert_eq!(on("root/boot/psboot", Some("/root")), "boot/psboot");
        assert_eq!(on("boot/psboot", Some("/root")), "boot/psboot");
        assert_eq!(on("root/none/psboot", Some("/root")), "none/psboot");
        // Not there yet: where the option says. In the subvolume's own directory of that name once it is there.
        assert_eq!(on("root/psboot", Some("/root")), "psboot");
        fs::create_dir_all(root.join("root/psboot")).unwrap();
        assert_eq!(on("root/psboot", Some("/root")), "root/psboot");
        assert_eq!(on("root/boot/psboot", None), "root/boot/psboot");
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn psboot_on_the_stubs_partition_then_the_loaders_unless_the_option() {
        let d = std::env::temp_dir().join(format!("psboot-home-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        let at = |spec: &str, dir: &str| Some((spec.to_string(), PathBuf::from(dir)));
        assert_eq!(place_in("quiet", &d), None);
        // The image's own path does not matter.
        var(&d, "LoaderImageIdentifier", "\\EFI\\systemd\\systemd-bootx64.efi");
        assert_eq!(place_in("quiet", &d), None);
        var(&d, "LoaderDevicePartUUID", "6B6F6F74-0000-4000-8000-000000000001");
        assert_eq!(place_in("quiet", &d), at("PARTUUID=6B6F6F74-0000-4000-8000-000000000001", "psboot"));
        // Under the loader's GUID it is not psboot-stub's.
        var(&d, "StubDevicePartMBR", "1a2b3c4d-01");
        assert_eq!(place_in("", &d), at("PARTUUID=6B6F6F74-0000-4000-8000-000000000001", "psboot"));
        var_in(&d, &format!("StubDevicePartMBR-{}", efivar::PSBOOT), "5e6f7a8b-02");
        assert_eq!(place_in("", &d), at("PARTUUID=5e6f7a8b-02", "psboot"));
        var(&d, "StubDevicePartUUID", "6b6f6f74-0000-4000-8000-000000000002");
        var(&d, "StubImageIdentifier", "\\EFI\\Linux\\psboot.efi");
        assert_eq!(place_in("", &d), at("PARTUUID=6b6f6f74-0000-4000-8000-000000000002", "psboot"));
        // The option's directory exactly, else psboot at the top of its file system.
        assert_eq!(place_in("psboot.dir=LABEL=BOOT:/boot/psboot/ quiet", &d), at("LABEL=BOOT", "boot/psboot"));
        assert_eq!(place_in("psboot.dir=LABEL=BOOT:EFI/../own", &d), at("LABEL=BOOT", "own"));
        assert_eq!(place_in("psboot.dir=LABEL=BOOT:../own", &d), None);
        assert_eq!(place_in("psboot.dir=LABEL=BOOT:/", &d), at("LABEL=BOOT", ""));
        assert_eq!(place_in("psboot.dir=UUID=1 psboot.dir=/dev/sda1", &d), at("/dev/sda1", "psboot"));
        assert_eq!(place_in("psboot.dir=LABEL=a:b", &d), at("LABEL=a", "b"));
        assert_eq!(place_in("psboot.dir=", &d), None);
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn the_file_it_was_started_from_as_the_stub_said() {
        let d = std::env::temp_dir().join(format!("psboot-home-image-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        let at = |spec: &str, file: &str| Some((spec.to_string(), PathBuf::from(file)));
        // A loader's own are not the stub's.
        var(&d, "LoaderImageIdentifier", "\\EFI\\systemd\\systemd-bootx64.efi");
        var(&d, "LoaderDevicePartUUID", "6B6F6F74-0000-4000-8000-000000000001");
        assert_eq!(image_in(&d), None);
        var(&d, "StubImageIdentifier", "\\EFI\\Linux\\..\\psboot.efi");
        assert_eq!(image_in(&d), None);
        var_in(&d, &format!("StubDevicePartMBR-{}", efivar::PSBOOT), "5e6f7a8b-02");
        assert_eq!(image_in(&d), at("PARTUUID=5e6f7a8b-02", "EFI/psboot.efi"));
        var(&d, "StubImageIdentifier", "\\..\\psboot.efi");
        assert_eq!(image_in(&d), None);
        var(&d, "StubImageIdentifier", "\\EFI\\Linux\\psboot.efi");
        assert_eq!(image_in(&d), at("PARTUUID=5e6f7a8b-02", "EFI/Linux/psboot.efi"));
        var(&d, "StubDevicePartUUID", "6b6f6f74-0000-4000-8000-000000000002");
        assert_eq!(image_in(&d), at("PARTUUID=6b6f6f74-0000-4000-8000-000000000002", "EFI/Linux/psboot.efi"));
        var(&d, "StubImageIdentifier", "\\");
        assert_eq!(image_in(&d), None);
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn started_on_the_stubs_partition_else_the_loaders() {
        let d = std::env::temp_dir().join(format!("psboot-home-started-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        assert_eq!(started_on_in(&d), None);
        var(&d, "LoaderDevicePartUUID", "6B6F6F74-0000-4000-8000-000000000001");
        assert_eq!(started_on_in(&d).as_deref(), Some("PARTUUID=6B6F6F74-0000-4000-8000-000000000001"));
        var(&d, "StubDevicePartUUID", "6b6f6f74-0000-4000-8000-000000000002");
        var(&d, "StubImageIdentifier", "\\EFI\\BOOT\\BOOTAA64.EFI");
        assert_eq!(started_on_in(&d).as_deref(), Some("PARTUUID=6b6f6f74-0000-4000-8000-000000000002"));
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn one_directory_through_no_link() {
        let d = std::env::temp_dir().join(format!("psboot-home-on-{}", std::process::id()));
        fs::create_dir_all(d.join("EFI/psboot")).unwrap();
        fs::create_dir_all(d.join("real")).unwrap();
        let dev = Path::new("/dev/psboot-test");
        let on = |dir: &str| {
            set(dev.into(), dir.into());
            super::on(dev, &d)
        };
        // Not yet there: save makes it.
        assert_eq!(on("psboot"), Some("psboot".into()));
        fs::create_dir_all(d.join("psboot")).unwrap();
        assert_eq!(on("psboot"), Some("psboot".into()));
        assert_eq!(on("/EFI/psboot"), Some("EFI/psboot".into()));
        assert_eq!(on(""), Some("".into()));
        std::os::unix::fs::symlink("real", d.join("link")).unwrap();
        assert_eq!(on("link"), None);
        assert_eq!(on("link/psboot"), None);
        fs::write(d.join("file"), "").unwrap();
        assert_eq!(on("file/psboot"), None);
        assert_eq!(super::on(Path::new("/dev/other"), &d), None);
        // Its disk is known while the lock is held, but not to the thread that looks for it.
        let held = HOME.lock().unwrap();
        assert!(holds_own_dir("psboot-test") && !holds_own_dir("psboot-other"));
        FINDING.set(true);
        assert!(!holds_own_dir("psboot-test"));
        FINDING.set(false);
        drop(held);
        *HOME.lock().unwrap() = Home { given: false, at: None };
        keep(None);
        assert!(!holds_own_dir("psboot-test"));
        fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn no_option_from_a_disk() {
        crate::config::once("psboot.dir=LABEL=other");
        assert_eq!(crate::option("dir").as_deref(), Some("LABEL=other"));
        assert_eq!(place_in(&psboot_rt::kernel_cmdline(), Path::new("/nonexistent")), None);
    }
}
