//! Drivers as udev would load them: modprobe for each device's MODALIAS, now and as devices show up. The kernel
//! asks /sbin/modprobe for file systems and the like itself.
use psboot_rt::log;
use std::fs;
use std::io;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// When a device last came or went or a driver was last loaded, and the modprobes that run.
static STIRRED: Mutex<Option<Instant>> = Mutex::new(None);
static LOADING: AtomicUsize = AtomicUsize::new(0);

/// [`autoload_disks`]' look at the devices there are, until [`first`] waited for it.
static FIRST: Mutex<Option<JoinHandle<()>>> = Mutex::new(None);

/// Only the disks' drivers load ([`autoload_disks`]), until [`all`].
static DISKS_ONLY: AtomicBool = AtomicBool::new(false);
/// Of those NVMe's alone, until [`first`]: a module's start waits for every port of a SATA controller that starts too.
static NVME_ONLY: AtomicBool = AtomicBool::new(false);
/// Held while [`all`] loads them; [`wait_all`] waits on it.
static ALL: (Mutex<()>, Condvar) = (Mutex::new(()), Condvar::new());

/// What [`all`] does first.
static BEFORE_ALL: OnceLock<fn()> = OnceLock::new();

/// Has [`all`] call `f` before it loads the drivers, for more of them to be there. `f` may not call [`all`].
pub fn before_all(f: fn()) {
    let _ = BEFORE_ALL.set(f);
}

pub fn disks_only() -> bool {
    DISKS_ONLY.load(Ordering::Acquire)
}

/// [`autoload`] for the disks' controllers and disks alone (`nvme`: NVMe's, until [`first`]): the other devices stay as
/// the firmware left them. It returns at once, as a disk is there before the last controller's driver: `first` waits,
/// and [`settled`] says no until then.
pub fn autoload_disks(nvme: bool) {
    NVME_ONLY.store(nvme, Ordering::Release);
    DISKS_ONLY.store(true, Ordering::Release);
    LOADING.fetch_add(1, Ordering::Relaxed);
    let first = thread::spawn(|| {
        autoload();
        LOADING.fetch_sub(1, Ordering::Relaxed);
    });
    *FIRST.lock().unwrap_or_else(|e| e.into_inner()) = Some(first);
}

/// Waits until the drivers of all disks there are loaded, after [`autoload_disks`]; false when something did before.
pub fn first() -> bool {
    let Some(first) = FIRST.lock().unwrap_or_else(|e| e.into_inner()).take() else { return false };
    let _ = first.join();
    if NVME_ONLY.swap(false, Ordering::AcqRel) {
        coldplug();
    }
    true
}

/// No device came or went for this long: those there are now were found, a USB keyboard too.
pub const QUIET: Duration = Duration::from_millis(300);
/// How long [`settle`] waits at most.
const SETTLE: Duration = Duration::from_secs(3);

/// Waits until the devices [`settled`] for `quiet`, 3 s at most.
pub fn settle(quiet: Duration) {
    let end = Instant::now() + SETTLE;
    while Instant::now() < end && !settled(quiet) {
        thread::sleep(Duration::from_millis(50));
    }
}

/// With the disks' drivers alone, waits for every disk there is; false when all drivers load anyway.
pub fn every_disk() -> bool {
    if !disks_only() {
        return false;
    }
    first();
    settle(QUIET);
    true
}

/// After [`autoload_disks`] the other devices' drivers too, from now on; else nothing. They are loaded once it returns.
pub fn all() {
    let _loading = ALL.0.lock().unwrap_or_else(|e| e.into_inner());
    if DISKS_ONLY.swap(false, Ordering::AcqRel) {
        // modprobe does not wait for a module that another one is loading.
        NVME_ONLY.store(false, Ordering::Release);
        first();
        if let Some(f) = BEFORE_ALL.get() {
            f();
        }
        log!("the drivers of all devices");
        coldplug();
        ALL.1.notify_all();
    }
}

/// Waits until something else asks for [`all`], which may be never: for what only a menu shows.
pub fn wait_all() {
    let loading = ALL.0.lock().unwrap_or_else(|e| e.into_inner());
    drop(ALL.1.wait_while(loading, |()| disks_only()));
}

/// Whether the device is a disk or a controller of some, or leads to one: PCI's class 01 (NVMe, AHCI, RAID, VMD),
/// virtio's PCI devices, its block devices and SCSI hosts, and what is on SCSI.
fn disk(alias: &str) -> bool {
    match alias.split_once(':') {
        Some(("pci", a)) => a.contains("bc01") || a.starts_with("v00001AF4"),
        Some(("virtio", a)) => ["d00000002", "d00000008"].iter().any(|d| a.starts_with(d)),
        Some((bus, _)) => bus == "scsi",
        None => false,
    }
}

/// Whether the device is an NVMe disk or a controller that may have some behind it: PCI's classes 0108 and 0104 (VMD).
fn nvme(alias: &str) -> bool {
    alias.starts_with("pci:") && ["bc01sc08", "bc01sc04"].iter().any(|c| alias.contains(c))
}

fn stir() {
    *STIRRED.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
}

/// No device came or went and no driver loaded for `quiet`, as udev's settle waits for: the devices there are now
/// have their drivers, and those found the disks behind them.
pub fn settled(quiet: Duration) -> bool {
    let at = *STIRRED.lock().unwrap_or_else(|e| e.into_inner());
    LOADING.load(Ordering::Relaxed) == 0 && at.is_none_or(|t| t.elapsed() >= quiet)
}

/// Loads the drivers of the devices there are, then keeps loading them for new ones. Nothing without modules.alias.
pub fn autoload() {
    let rel = fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
    if !Path::new("/lib/modules").join(rel.trim()).join("modules.alias").exists() {
        return;
    }
    // Before the walk, so a device that comes in between is not missed.
    let sock = uevents();
    coldplug();
    let Some(fd) = sock else { return log!("no uevents; drivers only for the devices there were") };
    thread::spawn(move || {
        let mut b = [0u8; 8192];
        loop {
            // The devices that came together, in one modprobe.
            let (mut aliases, mut flags) = (vec![], 0);
            loop {
                let n = unsafe { libc::recv(fd, b.as_mut_ptr().cast(), b.len(), flags) };
                match (n, io::Error::last_os_error().raw_os_error()) {
                    (1.., _) => {
                        stir();
                        aliases.extend(added(&b[..n as usize]).map(String::from));
                    }
                    (0, _) => {}
                    (_, Some(libc::EAGAIN)) if flags != 0 => break,
                    (_, Some(libc::EINTR)) => continue,
                    // Events were lost: the devices there are, again.
                    (_, Some(libc::ENOBUFS)) => coldplug(),
                    (_, e) => return log!("uevents: error {e:?}; no drivers for new devices"),
                }
                flags = libc::MSG_DONTWAIT;
            }
            load(aliases);
        }
    });
}

/// Loads the drivers of the devices there are, as after a plugin brought more.
pub fn coldplug() {
    let mut aliases = vec![];
    walk(Path::new("/sys/devices"), &mut aliases);
    load(aliases);
}

fn load(mut aliases: Vec<String>) {
    if disks_only() {
        let nvme_only = NVME_ONLY.load(Ordering::Acquire);
        aliases.retain(|a| if nvme_only { nvme(a) } else { disk(a) });
    }
    aliases.sort();
    aliases.dedup();
    modprobe(&aliases);
}

/// The kernel's uevents.
fn uevents() -> Option<libc::c_int> {
    let fd =
        unsafe { libc::socket(libc::AF_NETLINK, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, libc::NETLINK_KOBJECT_UEVENT) };
    let mut a: libc::sockaddr_nl = unsafe { std::mem::zeroed() };
    a.nl_family = libc::AF_NETLINK as _;
    a.nl_groups = 1;
    let len = size_of::<libc::sockaddr_nl>() as _;
    (fd >= 0 && unsafe { libc::bind(fd, (&raw const a).cast(), len) } == 0).then_some(fd)
}

/// MODALIAS of an "add" uevent.
fn added(msg: &[u8]) -> Option<&str> {
    let mut f = msg.split(|&c| c == 0).filter_map(|f| std::str::from_utf8(f).ok());
    f.next()?.starts_with("add@").then(|| f.find_map(|kv| kv.strip_prefix("MODALIAS=")))?
}

fn walk(dir: &Path, out: &mut Vec<String>) {
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        let Ok(t) = e.file_type() else { continue };
        if t.is_dir() {
            walk(&e.path(), out);
        } else if e.file_name() == "modalias"
            && let Ok(a) = fs::read_to_string(e.path())
        {
            out.extend(a.lines().filter(|a| !a.is_empty()).map(String::from));
        }
    }
}

/// Quietly: most aliases have no driver.
pub fn modprobe(names: &[impl AsRef<str>]) {
    if !names.is_empty() {
        LOADING.fetch_add(1, Ordering::Relaxed);
        let names = names.iter().map(AsRef::as_ref);
        Command::new("modprobe").args(["-q", "-a"]).args(names).stderr(Stdio::null()).status().ok();
        stir();
        LOADING.fetch_sub(1, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settles() {
        stir();
        assert!(!settled(Duration::from_secs(3600)) && settled(Duration::ZERO));
        LOADING.fetch_add(1, Ordering::Relaxed);
        assert!(!settled(Duration::ZERO));
        LOADING.fetch_sub(1, Ordering::Relaxed);
    }

    #[test]
    fn a_disks_aliases() {
        for a in [
            "pci:v0000144Dd0000A80Asv0000144Dsd0000A801bc01sc08i02",
            "pci:v00008086d00009A0Bsv00000000sd00000000bc01sc04i00",
            "pci:v00001AF4d00001042sv00001AF4sd00001100bc01sc00i00",
            "virtio:d00000002v00001AF4",
            "scsi:t-0x00",
        ] {
            assert!(disk(a), "{a}");
            assert_eq!(nvme(a), a.contains("sc08") || a.contains("sc04"), "{a}");
        }
        for a in [
            "pci:v00008086d0000A0EDsv00000000sd00000000bc0Csc03i30",
            "pci:v0000BC01d0000BC01sv00000000sd00000000bc02sc00i00",
            "virtio:d00000001v00001AF4",
            "usb:v0627p0001d0000dc00dsc00dp00ic03isc01ip01in00",
            "acpi:PNP0303:",
            "platform:pcspkr",
        ] {
            assert!(!disk(a), "{a}");
        }
    }

    #[test]
    fn uevent() {
        let add = b"add@/devices/pci0000:00/0000:00:04.0\0ACTION=add\0SUBSYSTEM=pci\0MODALIAS=pci:v00001B36d00000010\0SEQNUM=9\0";
        assert_eq!(added(add), Some("pci:v00001B36d00000010"));
        assert_eq!(added(b"remove@/devices/x\0ACTION=remove\0MODALIAS=pci:v1\0"), None);
        assert_eq!(added(b"add@/devices/x\0ACTION=add\0SUBSYSTEM=block\0"), None);
    }
}
