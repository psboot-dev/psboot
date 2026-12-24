//! Installs a Linux image from an image list (psboot-images' catalog) on a platform's drive: the runtime that makes
//! the root with the list's method, image stores, the network, and `auto`, the install a loader starts with
//! settings. A platform ([`Platform`]) brings its targets, its boot files and its names; its installer program
//! (psboot-ps5's ps5-install) is [`main_with`] it. psboot-install, this crate's own, has the generic platform
//! ([`GENERIC`]), whose one target adds a partition in a drive's free space. A platform names what it uses at this
//! root; the modules are the crate's own.
mod auto;
mod backends;
mod blkpg;
mod chosen;
mod clock;
mod config;
mod esp;
mod free;
mod generic;
mod kernel;
mod kmod;
mod live;
mod method;
mod mounts;
mod nbd;
mod net;
mod partition;
mod platform;
mod program;
mod root;
mod runtime;
mod signature;
mod store;
mod target;
mod udev;
mod update;

// What a platform's installer uses, by these names.
pub use auto::{EXIT_NO_NETWORK, cancel_point};
pub use blkpg::kernel_parts;
pub use chosen::Chosen;
pub use config::{Config, config, hook as test_hook};
pub use generic::{COMMANDS as GENERIC_COMMANDS, GENERIC};
pub use kmod::{DIR as MODULES_DIR, load as load_modules};
pub use live::{make as make_live, make_split as make_live_split};
pub use partition::{Divided, command as partition};
pub use platform::{Bundle, Drive, Names, Platform, names, set as set_platform};
pub use program::{Args, Program, as_root, main_with, usage_error};
pub use psboot_core::config::replace;
pub use psboot_images::installer::{CANCEL, Words};
pub use root::{PSBOOT_EFI, Root, find_runtime, image_psboot};
pub use runtime::{PLATFORM as METHOD_PLATFORM, get_partitioner};
pub use store::{on_disk as store_on_disk, pick as pick_stored};
pub use target::{Target, fs_on, install, named as named_drive, unfinished};
pub use udev::{props as udev_props, write_db as write_udev_db};

use mounts::mount_points;
use std::collections::VecDeque;
use std::fs::{self, File, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, OpenOptionsExt};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::thread::sleep;
use std::time::{Duration, Instant};

pub const BLKRRPART: libc::Ioctl = 0x125f;

pub type Res<T = ()> = Result<T, String>;

pub static LOG_FILE: OnceLock<File> = OnceLock::new();

pub fn out(line: &str) {
    println!("{line}");
    if let Some(mut f) = LOG_FILE.get() {
        let _ = writeln!(f, "{line}");
    }
}

fn name() -> &'static str {
    static NAME: OnceLock<String> = OnceLock::new();
    NAME.get_or_init(|| {
        me().file_name().map_or_else(|| names().words.command.into(), |n| n.to_string_lossy().into_owned())
    })
}

/// A line of the log, after the program's name.
pub fn log(msg: &str) {
    out(&format!("{}: {msg}", name()));
}

/// What it does now, in a few words, for a screen that shows that rather than the log
/// ([`psboot_images::installer::Said`]); a line of the log too.
pub fn step(text: &str) {
    SEEN.lock().unwrap_or_else(|e| e.into_inner()).clear();
    log(&psboot_images::installer::step(text));
}

/// What went wrong without stopping the install, for a screen to show once it ended
/// ([`psboot_images::installer::Said`]); a line of the log too.
pub fn warn(text: &str) {
    log(&psboot_images::installer::warning(text));
}

/// The step's progress lines of the last [`PACE`]: when, and how much was done.
static SEEN: Mutex<VecDeque<(Instant, u64)>> = Mutex::new(VecDeque::new());
/// How long the speed is the average of.
const PACE: Duration = Duration::from_secs(3);

/// How far the step is, `done` bytes of `total`, and how fast over the last seconds: a line for a program that reads
/// the output, not a terminal, and not in the log file; at most five a second.
pub fn progress(done: u64, total: Option<u64>) {
    static TERMINAL: OnceLock<bool> = OnceLock::new();
    if *TERMINAL.get_or_init(|| unsafe { libc::isatty(1) } == 1) {
        return;
    }
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    match seen.back() {
        // Less than before: another download.
        Some(&(_, was)) if done < was => seen.clear(),
        Some(&(at, _)) if now - at < Duration::from_millis(200) => return,
        _ => {}
    }
    while seen.front().is_some_and(|&(at, _)| now - at > PACE) {
        seen.pop_front();
    }
    // Over a second at least, not to flicker.
    let per_s = seen.front().filter(|&&(at, _)| now - at >= Duration::from_secs(1));
    let per_s = per_s.map_or(0, |&(at, was)| ((done - was) as f64 / (now - at).as_secs_f64()) as u64);
    seen.push_back((now, done));
    println!("{}: {}", name(), psboot_images::installer::progress(done, total, per_s));
}

/// psboot-registry's: its lines in the log, its downloads' progress as [`progress`].
pub fn registry_hooks() -> psboot_registry::Hooks {
    psboot_registry::Hooks { log, progress: |done, total, _| progress(done, Some(total)), tick: || {} }
}

/// The words the installer runs its own program with: `serve-log`, the progress page ([`auto`]), and udhcpc's
/// events ([`net::dhcp_event`]). [`main_with`] tries them first: Some, with the result, for one of them.
pub(crate) fn dispatch(words: &[&str]) -> Option<Res> {
    match words {
        ["serve-log"] => Some(auto::serve_log()),
        [event @ ("deconfig" | "bound" | "renew" | "leasefail" | "nak")] => {
            net::dhcp_event(event);
            Some(Ok(()))
        }
        _ => None,
    }
}

pub fn confirm(yes: bool, what: &str) -> Res {
    ask(yes, what, "ERASE")
}

pub fn ask(yes: bool, what: &str, word: &str) -> Res {
    if yes {
        return Ok(());
    }
    print!("{what} Type {word} to go on: ");
    let _ = std::io::stdout().flush();
    let mut answer = String::new();
    let _ = std::io::stdin().read_line(&mut answer);
    (answer.trim() == word).then_some(()).ok_or_else(|| "nothing written".into())
}

pub fn sysfs(dev: &str, file: &str) -> Option<String> {
    let name = dev_name(dev)?;
    fs::read_to_string(format!("/sys/class/block/{name}/{file}")).ok().map(|s| s.trim().to_string())
}

/// What was made just now labelled for an image with SELinux; what has a label keeps it. Not where it cannot
/// be: a file system without labels, or an updater that may not (its system labels).
pub(crate) fn label(path: &Path, label: &str) -> Res {
    let p = std::ffi::CString::new(path.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
    let (name, v) = (c"security.selinux".as_ptr(), format!("{label}\0"));
    let set = unsafe { libc::setxattr(p.as_ptr(), name, v.as_ptr().cast(), v.len(), libc::XATTR_CREATE) };
    match std::io::Error::last_os_error() {
        _ if set == 0 => Ok(()),
        e if matches!(e.raw_os_error(), Some(libc::EEXIST | libc::ENOTSUP | libc::EPERM)) => Ok(()),
        e => Err(format!("the label of {}: {e}", path.display())),
    }
}

/// The counters of a block device's sysfs `stat`, in its order.
pub(crate) fn block_stat(dev: &str) -> Option<Vec<u64>> {
    let stat = fs::read_to_string(format!("/sys/class/block/{}/stat", dev_name(dev)?)).ok()?;
    Some(stat.split_whitespace().filter_map(|w| w.parse().ok()).collect())
}

pub struct Dev {
    pub f: File,
    pub size: u64,
    pub block: bool,
}

/// O_EXCL makes it fail on a block device while anything on it is mounted. Read-only unless writing: when a
/// writer closes a disk, udev re-reads its partitions, and a platform's table may be one only its own kernel reads.
pub fn open(path: &str, missing: &str, write: bool) -> Res<Dev> {
    let block = fs::metadata(path).map_err(|_| format!("no {path}: {missing}"))?.file_type().is_block_device();
    let mut o = OpenOptions::new();
    o.read(true).write(write);
    if block {
        o.custom_flags(libc::O_EXCL);
    }
    let mut f = o.open(path).map_err(|e| match e.raw_os_error() {
        Some(libc::EBUSY) => format!("{path} is in use: something on it is mounted"),
        _ => format!("{path}: {e}"),
    })?;
    let size = f.seek(SeekFrom::End(0)).map_err(|e| format!("{path}: {e}"))?;
    Ok(Dev { f, size, block })
}

pub fn mounted(dir: &Path) -> bool {
    mount_points().iter().any(|m| m == dir)
}

pub fn run(cmd: &str, args: &[&str], ok_up_to: i32) -> Res {
    let o = Command::new(cmd).args(args).output().map_err(|e| format!("{cmd}: {e}"))?;
    String::from_utf8_lossy(&[o.stdout, o.stderr].concat()).lines().for_each(out);
    let s = o.status;
    match s.code() {
        Some(c) if c <= ok_up_to => Ok(()),
        _ => Err(format!("{cmd} {} failed ({s})", args.join(" "))),
    }
}

pub fn ok(cmd: &str, args: &[&str]) -> bool {
    Command::new(cmd).args(args).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

/// Polls there until it is true, for up to secs seconds.
pub fn wait_for(secs: u32, mut there: impl FnMut() -> bool) -> bool {
    const POLL: Duration = Duration::from_millis(100);
    let until = Instant::now() + Duration::from_secs(secs.into());
    loop {
        if there() {
            return true;
        }
        if Instant::now() >= until {
            return false;
        }
        sleep(POLL);
    }
}

pub fn me() -> std::path::PathBuf {
    std::env::current_exe().unwrap_or_else(|_| Path::new("/").join(names().installer))
}

pub use psboot_blk::root::part_path;

/// The kernel's name for a block device, as in /sys/class/block: `nvme0n1p1` for `/dev/disk/by-label/x`.
pub fn dev_name(path: impl AsRef<Path>) -> Option<String> {
    Some(fs::canonicalize(path).ok()?.file_name()?.to_string_lossy().into_owned())
}

/// Runs f with dev mounted on a new directory in /run, not /tmp, where another user could plant a symlink.
pub fn with_mounted(dev: &str, f: impl FnOnce(&Path) -> Res) -> Res {
    with_mounted_as(dev, &[], f)
}

/// [`with_mounted`] with mount's options, such as `-o ro`.
pub fn with_mounted_as(dev: &str, opts: &[&str], f: impl FnOnce(&Path) -> Res) -> Res {
    static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let m = Path::new("/run").join(format!("psboot-install.{}.{n}", std::process::id()));
    fs::create_dir_all("/run").and_then(|_| fs::create_dir(&m)).map_err(|e| format!("{}: {e}", m.display()))?;
    let dir = m.to_string_lossy().into_owned();
    let r = run("mount", &[opts, &[dev, &dir]].concat(), 0).and_then(|_| {
        let r = f(&m);
        r.and(run("umount", &[&dir], 0))
    });
    let _ = fs::remove_dir(&m);
    r
}

#[cfg(test)]
mod tests {
    #[test]
    fn part_path() {
        assert_eq!(super::part_path("/dev/nvme0n1", 2), "/dev/nvme0n1p2");
        assert_eq!(super::part_path("/dev/sda", 1), "/dev/sda1");
    }
}
