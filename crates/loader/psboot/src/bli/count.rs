//! Boot counting: the tries left in an entry's file name, counted down before its boot.
use super::conf::CONF;
use crate::{bls, log};
use psboot_core::disk;
use psboot_formats::loader::OnError;
use psboot_rt::efivar;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

/// The tries the entry whose boot was counted ([`count`]) had left before it; none counted: `u32::MAX`.
static TRIES_LEFT: AtomicU32 = AtomicU32::new(u32::MAX);

/// Whether to restart after the entry did not start.
pub fn restart_on_error() -> bool {
    let left = Some(TRIES_LEFT.load(Ordering::Relaxed)).filter(|l| *l != u32::MAX);
    restarts(CONF.get().map_or(OnError::Auto, |c| c.conf.on_error), left)
}

pub(super) fn restarts(on_error: OnError, tries_left: Option<u32>) -> bool {
    on_error == OnError::Yes || (on_error == OnError::Auto && tries_left.is_some_and(|l| l > 0))
}

/// The entry whose boot was counted: its file under its new name, and the kernel argument naming it.
pub struct Counted {
    pub file: PathBuf,
    pub arg: Option<String>,
}

/// How the system that boots is told which entry to mark good.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) struct Tell {
    /// LoaderBootCountPath, systemd-bless-boot's.
    pub(super) var: bool,
    /// psboot.counted=.
    pub(super) arg: bool,
}

const COUNT_PATH: &str = "LoaderBootCountPath";

/// Whether whoever started psboot marks entries good by psboot.counted=.
fn always() -> bool {
    psboot_core::option("count").as_deref() == Some("always")
}

/// A boot is counted only when the system can be told, which is known before the entry is renamed: there are
/// EFI variables (`var`), or psboot.counted= can name the file and reach the kernel (`arg`) and is asked for
/// (`always`). Else an entry no one marks good would run out of tries. psboot.counted= goes only where asked for.
pub(super) fn tell(var: bool, arg: bool, always: bool) -> Result<Tell, &'static str> {
    match (var, arg, always) {
        (true, ..) => Ok(Tell { var, arg: arg && always }),
        (false, true, true) => Ok(Tell { var, arg }),
        (false, _, false) => Err("no EFI variables to tell systemd-bless-boot"),
        (false, false, true) => Err("no psboot.counted= for it (no file system UUID, a space, or a signed UKI)"),
    }
}

/// `psboot.counted=<file system UUID>:<path>` for the system to find `file`, on the root of `dev` mounted on
/// `root`: its path from the file system's top (a btrfs one's top level). A word of the command line, which
/// nothing would unquote.
fn counted_arg(dev: &Path, root: &Path, file: &Path) -> Option<String> {
    let uuid = psboot_blk::probe::probe(dev).map(|f| f.uuid).filter(|u| !u.is_empty())?;
    let (top, rel) = (disk::fs_root(root)?, file.strip_prefix(root).ok()?.to_str()?);
    let arg = format!("psboot.counted={uuid}:{}/{rel}", top.trim_end_matches('/'));
    (!arg.contains(|c: char| c.is_whitespace() || c.is_control() || "\"'\\".contains(c))).then_some(arg)
}

/// Before anything boots: the LoaderBootCountPath of an earlier boot goes, which systemd-bless-boot would mark
/// good for this one. psboot sets it from Linux, so it is not volatile as systemd-boot's.
pub fn forget_counted() {
    let var = efivar::path(&efivar::loader(COUNT_PATH));
    if efivar::there()
        && var.exists()
        && let Err(e) = efivar::unset(&var)
    {
        log!("cannot remove {COUNT_PATH}: {e}");
    }
}

/// Before the entry in `file`, on the root on /mnt, boots: its boot counted, when its name has a counter and
/// the system can be told ([`tell`]; `arg_ok`: it may get a kernel argument), and the random seed of its boot
/// partition used and replaced ([`psboot_core::seed`]); both write to its disk, `dev`. A directory (a network's
/// entries) is no disk: nothing there is written, nor on one [`disk::unwritable`].
pub fn before_boot(dev: &Path, file: &Path, arg_ok: bool) -> Option<Counted> {
    let root = Path::new(psboot_rt::MNT);
    if disk::Kind::of(dev) != disk::Kind::Disk {
        return None;
    }
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    let how = bls::counter(&name).1.and_then(|_| {
        let var = efivar::there() && bls::loader_path(root, file).is_some();
        let arg = arg_ok && counted_arg(dev, root, file).is_some();
        tell(var, arg, always()).inspect_err(|why| log!("not counting the boot of {name}: {why}")).ok()
    });
    // A boot partition's (an ESP, XBOOTLDR), as systemd-boot keeps it: not in a root's /boot.
    let seed = Some(bls::top(root)).filter(|t| t == root).map(|t| t.join("loader"));
    let seed = seed.filter(|l| fs::symlink_metadata(l).is_ok_and(|m| m.is_dir()));
    if how.is_none() && seed.is_none() {
        return None;
    }
    if let Some(why) = disk::unwritable(psboot_rt::MNT_C) {
        log!("not counting this boot or using a random seed: {why}");
        return None;
    }
    if !disk::remount_rw_at(psboot_rt::MNT_C) {
        log!("not counting this boot or using a random seed: {} is read-only", root.display());
        return None;
    }
    match seed.as_ref().map(|_| psboot_core::seed::refresh(root)) {
        Some(Ok(Some(true))) => log!("random seed used and replaced"),
        Some(Ok(Some(false))) => log!("random seed made"),
        Some(Err(e)) => log!("cannot use the random seed: {e}"),
        _ => {}
    }
    let counted = how.and_then(|how| count(dev, root, file, how));
    unsafe { libc::sync() };
    disk::remount_ro_at(psboot_rt::MNT_C);
    counted
}

/// Counts the boot of the entry in `file`: renames it as systemd-boot does and tells the system as `how` says,
/// systemd-bless-boot in LoaderBootCountPath, which renames it to the name without a counter once the system
/// is up. When the system could not be told after all, the file gets its name back.
fn count(dev: &Path, root: &Path, file: &Path, how: Tell) -> Option<Counted> {
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    let to = match bls::count_boot(file)? {
        Ok(to) => to,
        Err(e) => {
            log!("cannot count the boot of {name}: {e}");
            return None;
        }
    };
    let path = bls::loader_path(root, &to).filter(|_| how.var);
    let var = path.as_ref().is_some_and(|p| {
        let set = efivar::set_loader(COUNT_PATH, &efivar::utf16([p.as_str()]));
        set.inspect_err(|e| log!("cannot set {COUNT_PATH}: {e}")).is_ok()
    });
    let arg = counted_arg(dev, root, &to).filter(|_| how.arg);
    if !var && !(arg.is_some() && always()) {
        match bls::rename_new(&to, file) {
            Ok(()) => log!("not counting the boot of {name}: the system cannot be told"),
            Err(e) => log!("the boot of {name} is counted, but the system cannot be told ({e})"),
        }
        return None;
    }
    let left = bls::counter(&name).1.map_or(u32::MAX, |t| t.0);
    TRIES_LEFT.store(left, Ordering::Relaxed);
    log!("counting this boot of {name}: {}", path.unwrap_or_else(|| to.display().to_string()));
    Some(Counted { file: to, arg })
}
