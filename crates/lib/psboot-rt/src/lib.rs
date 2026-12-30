//! What every psboot program takes from the system it runs on, and nothing of the loader: its log lines, the
//! kernel's command line, capped reads of files that are not trusted, the memory left, its mount points, device mapper
//! nodes and EFI variables.
#[cfg(unix)]
pub mod efivar;

use std::alloc::{GlobalAlloc, Layout, System};
use std::ffi::CStr;
use std::fs::{self, File};
use std::io::{self, Read};
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};

/// Where a root is mounted while it is looked at.
pub const MNT_C: &CStr = c"/mnt";
/// [`MNT_C`] as text.
pub const MNT: &str = text(MNT_C);

/// Where psboot writes the files it boots: kernels and initrds split out of UKIs, a uki-url's image, joined initrds.
pub const SCRATCH: &str = "/tmp/psboot";

/// Where efivarfs is.
pub const EFIVARS: &CStr = c"/sys/firmware/efi/efivars";

/// A mount point as text: each is named once, as mount(2) takes it.
pub const fn text(at: &CStr) -> &str {
    match at.to_str() {
        Ok(s) => s,
        Err(_) => panic!("a mount point that is not text"),
    }
}

/// Where themes and icon packs are, from the initramfs, plugins or psboot's directory (psboot-core's `home`).
pub const SHARE: &str = "usr/share/psboot";

/// What psboot's directory gives psboot, copied by the plugins' loader (psboot-psb): the theme's name, Bluetooth
/// pairings and Wi-Fi networks, the keys the remote shell lets in.
pub const THEME: &str = "/etc/psboot/theme";
pub const CONNECTIONS: &str = "/etc/psboot/connection.json";
pub const KEYS: &str = "/etc/psboot/authorized_keys";

static NAME: OnceLock<&'static str> = OnceLock::new();

pub use psboot_formats::loader::{boolean, level};

/// What an on/off option says: alone it is on, else its value's [`boolean`].
pub fn switch(value: Option<&str>) -> Option<bool> {
    value.map_or(Some(true), boolean)
}

/// Zeroes `b`, in writes the compiler keeps: a passphrase is not left in memory that the next system can read.
pub fn wipe<T: Copy + Default>(b: &mut [T]) {
    for x in b.iter_mut() {
        unsafe { std::ptr::write_volatile(x, T::default()) };
    }
    std::sync::atomic::compiler_fence(Ordering::SeqCst);
}

/// [`wipe`] for text, the room it had past its end too.
pub fn wipe_text(s: String) {
    let mut b = s.into_bytes();
    b.resize(b.capacity(), 0);
    wipe(&mut b);
}

static WIPING: AtomicUsize = AtomicUsize::new(0);

/// Until it is dropped, [`Heap`] zeroes what is freed: for work that copies a passphrase in places of its own.
pub struct Wiping(());

impl Wiping {
    pub fn on() -> Wiping {
        WIPING.fetch_add(1, Ordering::SeqCst);
        Wiping(())
    }
}

impl Drop for Wiping {
    fn drop(&mut self) {
        WIPING.fetch_sub(1, Ordering::SeqCst);
    }
}

/// What [`Heap`] does with a block before it is freed.
unsafe fn leave(p: *mut u8, l: Layout) {
    if WIPING.load(Ordering::Relaxed) != 0 {
        (0..l.size()).for_each(|i| unsafe { p.add(i).write_volatile(0) });
    }
}

/// The system's allocator, as [`Wiping`] has it.
pub struct Heap;

unsafe impl GlobalAlloc for Heap {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        unsafe { System.alloc(l) }
    }

    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
        unsafe { System.alloc_zeroed(l) }
    }

    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        unsafe {
            leave(p, l);
            System.dealloc(p, l)
        }
    }

    unsafe fn realloc(&self, p: *mut u8, l: Layout, size: usize) -> *mut u8 {
        if WIPING.load(Ordering::Relaxed) == 0 {
            return unsafe { System.realloc(p, l, size) };
        }
        // The system's may move it and free what it was in.
        unsafe {
            let new = self.alloc(Layout::from_size_align_unchecked(size, l.align()));
            if !new.is_null() {
                std::ptr::copy_nonoverlapping(p, new, l.size().min(size));
                self.dealloc(p, l);
            }
            new
        }
    }
}

/// Removes `file`, if it is there, zeros written over it first: in memory, its pages are freed as they are.
#[cfg(unix)]
pub fn remove_wiped(file: impl AsRef<Path>) -> io::Result<()> {
    let file = file.as_ref();
    let open = File::options().write(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(file);
    let wiped = match open.and_then(|f| Ok((f.metadata()?, f))) {
        Ok((m, mut f)) if m.is_file() => io::copy(&mut io::repeat(0).take(m.len()), &mut f).map(drop),
        _ => Ok(()),
    };
    match fs::remove_file(file) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => wiped,
    }
}

/// `data` as a new file that only its owner reads, in place of one that is there.
#[cfg(unix)]
pub fn write_private(file: impl AsRef<Path>, data: &[u8]) -> io::Result<()> {
    let file = file.as_ref();
    let _ = fs::remove_file(file);
    let mut f = File::options().write(true).create_new(true).mode(0o600).open(file)?;
    io::Write::write_all(&mut f, data)
}

/// The name in front of every line it prints.
pub fn set_name(name: &'static str) {
    let _ = NAME.set(name);
}

pub fn name() -> &'static str {
    NAME.get().copied().unwrap_or("psboot")
}

#[macro_export]
macro_rules! log {
    ($($a:tt)*) => { $crate::say(&format!($($a)*)) };
}

/// A line for the kernel's log alone (dmesg), at its debug level: what psboot passed over, and why.
#[macro_export]
macro_rules! debug {
    ($($a:tt)*) => { $crate::say_debug(&format!($($a)*)) };
}

pub fn say_debug(line: &str) {
    if shows(LEVEL.load(Ordering::Relaxed), DEBUG) {
        return say(line);
    }
    let _ = kmsg(7, line);
}

/// The most of a line one record of the kernel's log takes, under its own limit with the prefix.
#[cfg(unix)]
const RECORD: usize = 900;

/// The firmware keeps no log: a quiet line is gone.
#[cfg(not(unix))]
fn kmsg(_: u8, _: &str) -> io::Result<()> {
    Ok(())
}

#[cfg(unix)]
fn kmsg(level: u8, line: &str) -> io::Result<()> {
    records(&mut fs::OpenOptions::new().write(true).open("/dev/kmsg")?, level, line)
}

/// One write(2) is one record in /dev/kmsg, its level in front: a long line goes as several.
#[cfg(unix)]
fn records(k: &mut impl io::Write, level: u8, line: &str) -> io::Result<()> {
    let mut rest = line;
    loop {
        let mut n = rest.len().min(RECORD);
        while !rest.is_char_boundary(n) {
            n -= 1;
        }
        let (part, more) = rest.split_at(n);
        k.write_all(format!("<{level}>{}: {part}", name()).as_bytes())?;
        if more.is_empty() {
            return Ok(());
        }
        rest = more;
    }
}

static LOUD: AtomicBool = AtomicBool::new(false);

/// Of systemd-boot's levels ([`level`]), [`log!`]'s lines and [`debug!`]'s.
const INFO: u8 = 6;
const DEBUG: u8 = 7;

/// loader.conf's log-level, as syslog numbers it.
static LEVEL: AtomicU8 = AtomicU8::new(INFO);

/// Whether a line of level `line` shows when `most` is the level set: systemd-boot's rule.
fn shows(most: u8, line: u8) -> bool {
    line <= most
}

/// The most that shows from now on, as [`level`] numbers it: below `info`, [`log!`]'s lines are in the kernel's log
/// only, as with psboot.quiet=1, until [`loud`]; with `debug`, [`debug!`]'s go where [`log!`]'s do.
pub fn set_level(level: u8) {
    LEVEL.store(level, Ordering::Relaxed);
}

static HEARD: OnceLock<fn(&str)> = OnceLock::new();

/// Every line of [`log!`] goes to `f` too, as it is given: a screen that shows the log itself.
pub fn listen(f: fn(&str)) {
    let _ = HEARD.set(f);
}

/// A line of [`log!`]: on the console, or [`hushed`] only in the kernel's log (a boot logo stays) until [`loud`].
/// Not psboot/config's: reading it logs.
pub fn say(line: &str) {
    if let Some(f) = HEARD.get() {
        f(line);
    }
    let low = !shows(LEVEL.load(Ordering::Relaxed), INFO) && !LOUD.load(Ordering::Relaxed);
    // Below the console's own level without `quiet`: only in the kernel's log.
    if (hushed() && kmsg(5, line).is_ok()) || (low && kmsg(7, line).is_ok()) {
        return;
    }
    println!("{}: {line}", name());
}

/// psboot.quiet on the kernel's command line, else [`hush_by_default`]'s, and no [`loud`] yet.
pub fn hushed() -> bool {
    !LOUD.load(Ordering::Relaxed) && kernel_switch("quiet").unwrap_or(HUSH.load(Ordering::Relaxed))
}

static HUSH: AtomicBool = AtomicBool::new(false);

/// [`hushed`] unless psboot.quiet=0: psboot's own default, not that of a program in the OS that logs.
pub fn hush_by_default() {
    HUSH.store(true, Ordering::Relaxed);
}

/// [`log!`] on the console from now on: a shell has it, or something failed.
pub fn loud() {
    LOUD.store(true, Ordering::Relaxed);
}

/// [`loud`] was asked for.
pub fn is_loud() -> bool {
    LOUD.load(Ordering::Relaxed)
}

/// The last `psboot.<key>=` on [`kernel_cmdline`] alone.
pub fn kernel_option(key: &str) -> Option<String> {
    option_in(&kernel_cmdline(), key)
}

/// The last `psboot.<key>=` of the command line `s`.
pub fn option_in(s: &str, key: &str) -> Option<String> {
    s.split_whitespace().rev().find_map(|a| {
        let (k, Some(v)) = key_value(a) else { return None };
        (k.strip_prefix("psboot.")? == key).then(|| v.to_string())
    })
}

/// What the last `psboot.<key>` of the command line `s` that is a [`switch`] says; None without one.
pub fn switch_in(s: &str, key: &str) -> Option<bool> {
    s.split_whitespace().rev().find_map(|a| {
        let (k, v) = key_value(a);
        (k.strip_prefix("psboot.")? == key).then(|| switch(v))?
    })
}

/// [`switch_in`] of [`kernel_cmdline`] alone.
pub fn kernel_switch(key: &str) -> Option<bool> {
    switch_in(&kernel_cmdline(), key)
}

/// A command line word's key, and its value when it has one.
pub fn key_value(w: &str) -> (&str, Option<&str>) {
    w.split_once('=').map_or((w, None), |(k, v)| (k, Some(v)))
}

static KERNEL_CMDLINE: Mutex<Option<String>> = Mutex::new(None);

fn proc_cmdline() -> String {
    static PROC: OnceLock<String> = OnceLock::new();
    PROC.get_or_init(|| fs::read_to_string("/proc/cmdline").unwrap_or_default().trim().into()).clone()
}

/// [`set_kernel_cmdline`]'s, else /proc/cmdline.
pub fn given_cmdline() -> String {
    let set = KERNEL_CMDLINE.lock().unwrap_or_else(|e| e.into_inner()).clone();
    set.map_or_else(proc_cmdline, |s| s.trim().into())
}

/// The part of psboot-core's `cmdline` that whoever started psboot gave it: [`given_cmdline`], with PSBOOT_CMDLINE in
/// place of /proc/cmdline in tests.
pub fn kernel_cmdline() -> String {
    let set = KERNEL_CMDLINE.lock().unwrap_or_else(|e| e.into_inner()).is_some();
    match std::env::var("PSBOOT_CMDLINE") {
        Ok(t) if !set => t.trim().into(),
        _ => given_cmdline(),
    }
}

/// Has [`kernel_cmdline`] give `line` from now on: for a program that starts psboot with a command line of its own.
pub fn set_kernel_cmdline(line: &str) {
    *KERNEL_CMDLINE.lock().unwrap_or_else(|e| e.into_inner()) = Some(line.to_string());
}

/// A regular file opened to read: a link on a disk may lead to a FIFO or a device, which is an error, not a wait.
#[cfg(unix)]
pub fn open_file(path: &Path, flags: i32) -> io::Result<File> {
    let f = File::options().read(true).custom_flags(flags | libc::O_NONBLOCK | libc::O_CLOEXEC).open(path)?;
    if f.metadata()?.is_file() { Ok(f) } else { Err(io::Error::other("not a regular file")) }
}

/// [`open_file`], not through a link. The firmware's file systems have none.
pub fn open_own(path: &Path) -> io::Result<File> {
    #[cfg(unix)]
    return open_file(path, libc::O_NOFOLLOW);
    #[cfg(not(unix))]
    File::open(path)
}

/// All that `r` gives; an error past `cap` bytes.
pub fn read_all(r: impl Read, cap: u64) -> io::Result<Vec<u8>> {
    let mut b = vec![];
    if r.take(cap.saturating_add(1)).read_to_end(&mut b)? as u64 > cap {
        return Err(io::Error::other(format!("more than {cap} bytes")));
    }
    Ok(b)
}

/// A small file of a disk that is not trusted: a regular file, not a link, of at most `cap` bytes.
pub fn read_file(path: impl AsRef<Path>, cap: u64) -> io::Result<Vec<u8>> {
    read_all(open_own(path.as_ref())?, cap)
}

pub fn read_text(path: impl AsRef<Path>, cap: u64) -> io::Result<String> {
    String::from_utf8(read_file(path, cap)?).map_err(io::Error::other)
}

/// What is in `dir` but for hidden names, which start with a dot: macOS leaves a `._<name>` beside each file it writes to
/// a FAT, and .DS_Store, .Trashes and the like.
pub fn listed(dir: impl AsRef<Path>) -> io::Result<impl Iterator<Item = fs::DirEntry>> {
    Ok(fs::read_dir(dir)?.flatten().filter(|e| !e.file_name().as_encoded_bytes().starts_with(b".")))
}

/// A /proc/meminfo value ("MemAvailable") in bytes.
pub fn meminfo(key: &str) -> Option<u64> {
    let s = fs::read_to_string("/proc/meminfo").ok()?;
    let kb =
        s.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix(':')?.split_whitespace().next()?.parse::<u64>().ok());
    Some(kb? << 10)
}

/// What unpacking (a plugin, a kernel) may come to: half the memory that is free.
pub fn room() -> u64 {
    meminfo("MemAvailable").map_or(512 << 20, |m| m / 2)
}

/// mount(2).
#[cfg(unix)]
pub fn sys_mount(
    src: Option<&CStr>,
    at: &CStr,
    kind: Option<&CStr>,
    flags: libc::c_ulong,
    data: Option<&CStr>,
) -> io::Result<()> {
    let p = |s: Option<&CStr>| s.map_or(std::ptr::null(), CStr::as_ptr);
    let r = unsafe { libc::mount(p(src), at.as_ptr(), p(kind), flags, p(data).cast()) };
    if r == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

/// The device mapper devices: their names and nodes.
#[cfg(unix)]
pub fn all_mapped() -> impl Iterator<Item = (String, std::path::PathBuf)> {
    fs::read_dir("/sys/block").into_iter().flatten().flatten().filter_map(|e| {
        let name = fs::read_to_string(e.path().join("dm/name")).ok()?;
        Some((name.trim().into(), std::path::PathBuf::from("/dev").join(e.file_name())))
    })
}

/// The device mapper's name for the logical volume `lv` of the volume group `vg`.
pub fn dm_name(vg: &str, lv: &str) -> String {
    format!("{}-{}", vg.replace('-', "--"), lv.replace('-', "--"))
}

/// The node of the device mapper device `name`, when there is one.
#[cfg(unix)]
pub fn mapped(name: &str) -> Option<std::path::PathBuf> {
    all_mapped().find(|(n, _)| n == name).map(|(_, node)| node)
}

/// Mounts efivarfs, unless it is (it has variables).
#[cfg(unix)]
pub fn efivarfs() {
    if fs::read_dir(text(EFIVARS)).is_ok_and(|mut d| d.next().is_some()) {
        return;
    }
    let _ = sys_mount(Some(c"efivarfs"), EFIVARS, Some(c"efivarfs"), 0, None);
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Writes(Vec<Vec<u8>>);

    impl io::Write for Writes {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            self.0.push(b.to_vec());
            Ok(b.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn what_is_freed_while_wiping_is_zeroed() {
        let mut b = *b"password";
        let l = Layout::for_value(&b);
        unsafe { leave(b.as_mut_ptr(), l) };
        assert_eq!(&b, b"password");
        let on = Wiping::on();
        unsafe {
            let p = Heap.alloc(l);
            p.copy_from_nonoverlapping(b.as_ptr(), 8);
            let p = Heap.realloc(p, l, 4096);
            assert_eq!(std::slice::from_raw_parts(p, 8), b"password");
            Heap.dealloc(p, Layout::from_size_align(4096, 1).unwrap());
            leave(b.as_mut_ptr(), l);
        }
        drop(on);
        assert_eq!(b, [0; 8]);
    }

    #[test]
    fn memory_wiped() {
        let mut s = b"psboot test".to_vec();
        wipe(&mut s);
        assert!(s.iter().all(|&b| b == 0));
    }

    #[test]
    fn a_logical_volume_s_name() {
        assert_eq!(dm_name("my-vg", "root"), "my--vg-root");
    }

    #[test]
    fn a_file_removed_is_zeroed() {
        let file = std::env::temp_dir().join(format!("psboot-rt-wiped-{}", std::process::id()));
        fs::write(&file, b"initrd, passphrase").unwrap();
        let mut held = File::open(&file).unwrap();
        remove_wiped(&file).unwrap();
        let mut left = vec![];
        held.read_to_end(&mut left).unwrap();
        assert_eq!(left, [0; 18]);
        assert!(!file.exists() && remove_wiped(&file).is_ok());
        // A link goes, what it leads to stays.
        let other = file.with_extension("other");
        fs::write(&other, "x").unwrap();
        std::os::unix::fs::symlink(&other, &file).unwrap();
        remove_wiped(&file).unwrap();
        assert!(fs::symlink_metadata(&file).is_err() && fs::read(&other).unwrap() == b"x");
        fs::remove_file(other).unwrap();
    }

    #[test]
    fn a_private_file_replaces_what_is_there() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let file = std::env::temp_dir().join(format!("psboot-rt-private-{}", std::process::id()));
        let other = file.with_extension("other");
        fs::write(&other, "x").unwrap();
        fs::set_permissions(&other, fs::Permissions::from_mode(0o644)).unwrap();
        fs::copy(&other, &file).unwrap();
        for text in ["over a file", "over a link"] {
            write_private(&file, text.as_bytes()).unwrap();
            let m = fs::symlink_metadata(&file).unwrap();
            assert!(m.is_file() && m.permissions().mode() & 0o777 == 0o600);
            assert_eq!(fs::read_to_string(&file).unwrap(), text);
            fs::remove_file(&file).unwrap();
            symlink(&other, &file).unwrap();
        }
        assert_eq!(fs::read(&other).unwrap(), b"x");
        fs::remove_file(file).unwrap();
        fs::remove_file(other).unwrap();
    }

    #[test]
    fn a_kernel_command_line_set_stands_in_for_the_kernel_s() {
        set_kernel_cmdline(" ro psboot.set-test=1 ");
        assert_eq!(kernel_cmdline(), "ro psboot.set-test=1");
        assert_eq!(kernel_option("set-test").as_deref(), Some("1"));
    }

    #[test]
    fn an_on_off_option_takes_the_same_words_everywhere() {
        let x = |s| switch_in(s, "x");
        for on in
            ["psboot.x", "psboot.x=1", "psboot.x=yes", "psboot.x=On", "psboot.x=0 psboot.x=true", "psboot.x=1 x=0"]
        {
            assert_eq!(x(on), Some(true), "{on}");
        }
        for off in ["psboot.x=0", "psboot.x=off", "psboot.x psboot.x=no", "psboot.x=0 psboot.x=maybe psboot.xy"] {
            assert_eq!(x(off), Some(false), "{off}");
        }
        for none in ["", "x", "x=1", "psboot.x=", "psboot.x=2", "psboot.xy=1"] {
            assert_eq!(x(none), None, "{none}");
        }
    }

    #[test]
    fn a_line_is_one_record_with_its_level() {
        let mut k = Writes(vec![]);
        records(&mut k, 5, "root: /dev/sda2").unwrap();
        assert_eq!(k.0, [format!("<5>{}: root: /dev/sda2", name()).into_bytes()]);
    }

    #[test]
    fn log_levels_as_systemd_boot_names_and_shows_them() {
        assert_eq!(
            [level("emerg"), level("warning"), level("info"), level("debug")],
            [Some(0), Some(4), Some(6), Some(7)]
        );
        assert_eq!([level("INFO"), level("trace"), level("")], [None; 3]);
        // log!'s lines are info, debug!'s debug.
        assert_eq!(
            [shows(6, INFO), shows(6, DEBUG), shows(7, DEBUG), shows(5, INFO), shows(0, INFO)],
            [true, false, true, false, false]
        );
    }

    #[test]
    fn a_long_line_is_cut_between_characters() {
        let mut k = Writes(vec![]);
        let line = format!("a{}", "가".repeat(RECORD));
        records(&mut k, 7, &line).unwrap();
        assert_eq!(k.0.len(), 4);
        let prefix = format!("<7>{}: ", name());
        let parts: Vec<&str> =
            k.0.iter().map(|w| std::str::from_utf8(w).unwrap().strip_prefix(&prefix).unwrap()).collect();
        assert!(parts.iter().all(|p| p.len() <= RECORD));
        assert_eq!(parts.concat(), line);
    }

    #[test]
    fn files_of_a_disk_are_small_and_regular() {
        let dir = std::env::temp_dir().join(format!("psboot-read-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let at = |n: &str| dir.join(n);
        fs::write(at("file"), "12345").unwrap();
        std::os::unix::fs::symlink("file", at("link")).unwrap();
        std::os::unix::fs::symlink("/dev/zero", at("zero")).unwrap();
        let fifo = std::ffi::CString::new(at("fifo").to_str().unwrap()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o600) }, 0);
        assert_eq!(read_text(at("file"), 5).unwrap(), "12345");
        for (n, cap) in [("file", 4), ("link", 5), ("zero", 5), ("fifo", 5), ("none", 5)] {
            assert!(read_file(at(n), cap).is_err(), "{n}");
        }
        // A kernel may be a link to one, not to a device or a FIFO.
        assert!(open_file(&at("link"), 0).is_ok());
        assert!(open_file(&at("zero"), 0).is_err() && open_file(&at("fifo"), 0).is_err());
        assert!(read_all(&[0u8; 9][..], 8).is_err() && read_all(&[0u8; 8][..], 8).is_ok());
        fs::remove_dir_all(dir).unwrap();
    }
}
