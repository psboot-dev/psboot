//! loader.conf and the keys beside it, as systemd-boot reads them.
use crate::{log, scratch, ui};
use psboot_core::disk;
use psboot_formats::loader::{Conf, Enroll, Mode};
use std::path::Path;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::{fs, io};

const CONF_MAX: u64 = 64 << 10;
/// An authenticated variable: a key list, signed.
const AUTH_MAX: u64 = 1 << 20;

/// loader.conf and what is beside it.
#[derive(Default)]
pub(super) struct Read {
    pub(super) conf: Conf,
    /// As read, which systemd-boot measures.
    pub(super) text: Option<Vec<u8>>,
    keys: Vec<Keys>,
}

/// loader.conf's `editor`, once it is read.
pub fn editor() -> bool {
    CONF.get().is_none_or(|c| c.conf.editor)
}

/// loader.conf's `beep`.
pub fn beep() -> bool {
    CONF.get().is_some_and(|c| c.conf.beep)
}

/// Whether `item` is in the menu: loader.conf's auto-firmware, auto-reboot and auto-poweroff take theirs away,
/// auto-entries the others with an id of systemd-boot's, `auto-` and more (Windows).
pub fn shown(item: &ui::Item) -> bool {
    CONF.get().is_none_or(|c| hides(&c.conf.auto, item) != Some(true))
}

pub(super) fn hides(auto: &[Option<bool>; 4], item: &ui::Item) -> Option<bool> {
    let [entries, firmware, reboot, poweroff] = *auto;
    let on = match item.role {
        ui::Role::Firmware => firmware,
        ui::Role::Restart => reboot,
        ui::Role::PowerOff => poweroff,
        _ if item.id.starts_with("auto-") => entries,
        _ => None,
    };
    on.map(|on| !on)
}

/// A directory of loader/keys/: its name and the authenticated variables in it (db.auth and so on), read.
pub struct Keys {
    pub name: String,
    pub vars: Vec<(&'static str, Vec<u8>)>,
}

/// The keys of loader/keys/ under `at`, each directory's with its db, KEK and PK at least, in name order.
fn keys_in(at: &Path) -> Vec<Keys> {
    let Ok(dirs) = fs::read_dir(at) else { return vec![] };
    let mut v: Vec<Keys> = dirs
        .flatten()
        .filter(|d| d.path().is_dir() && !d.file_name().to_string_lossy().starts_with('.'))
        .filter_map(|d| {
            let vars: Vec<_> = ["db", "dbx", "KEK", "PK"]
                .into_iter()
                .filter_map(|v| Some((v, psboot_rt::read_file(d.path().join(format!("{v}.auth")), AUTH_MAX).ok()?)))
                .collect();
            let have = |n| vars.iter().any(|(v, _)| *v == n);
            (have("db") && have("KEK") && have("PK"))
                .then(|| Keys { name: d.file_name().to_string_lossy().into(), vars })
        })
        .collect();
    v.sort_by(|a, b| a.name.cmp(&b.name));
    v
}

/// What loader.conf says of enrolling Secure Boot keys.
pub fn enroll() -> &'static Enroll {
    &conf_read().conf.enroll
}

/// loader/keys/, unless loader.conf turns enrolling off.
pub fn keys() -> &'static [Keys] {
    &conf_read().keys
}

/// loader.conf as read.
pub fn loader_conf() -> Option<&'static [u8]> {
    conf_read().text.as_deref()
}

pub(super) static CONF: OnceLock<Read> = OnceLock::new();

/// loader.conf as read, else none so far: a root that comes behind the menu has its own read then.
pub(super) fn conf_read() -> &'static Read {
    static NONE: OnceLock<Read> = OnceLock::new();
    CONF.get().unwrap_or_else(|| NONE.get_or_init(Read::default))
}

/// loader.conf and the keys beside it, read once, as systemd-boot reads them: on the ESP psboot was started
/// from; where that has neither, on `root` (an ESP or XBOOTLDR, or a root's /boot).
pub(super) fn read_conf(root: Option<&Path>) {
    static ESP_SEEN: AtomicBool = AtomicBool::new(false);
    if CONF.get().is_some() {
        return;
    }
    if !ESP_SEEN.load(Ordering::Relaxed)
        && let Some(esp) = psboot_core::home::started_node()
    {
        ESP_SEEN.store(true, Ordering::Relaxed);
        if let Some(c) = conf_on(&esp) {
            log!("loader.conf from {}, which psboot was started from", esp.display());
            let _ = CONF.set(c);
            return;
        }
    }
    if let Some(r) = root {
        let _ = CONF.set(conf_on(r).unwrap_or_default());
    }
}

/// [`conf_in`] of `dev`.
fn conf_on(dev: &Path) -> Option<Read> {
    if disk::Kind::of(dev) != disk::Kind::Disk
        || std::fs::create_dir_all(scratch::LOADER).is_err()
        || disk::peek_at(dev, scratch::LOADER, false).is_err()
    {
        return None;
    }
    let c = conf_in(Path::new(scratch::LOADER));
    if let Ok(at) = std::ffi::CString::new(scratch::LOADER) {
        disk::umount(&at);
    }
    c
}

/// loader.conf and the keys in the loader directory of the file system on `top`; none when it has neither.
pub(super) fn conf_in(top: &Path) -> Option<Read> {
    let at = ["loader", "boot/loader"].iter().map(|d| top.join(d)).find(|d| d.is_dir())?;
    let file = at.join("loader.conf");
    let text = psboot_rt::read_file(&file, CONF_MAX).map_err(|e| {
        if e.kind() != io::ErrorKind::NotFound {
            log!("{}: not read: {e}", file.display());
        }
    });
    let text = text.ok();
    if text.is_none() && !at.join("keys").is_dir() {
        return None;
    }
    let conf = text.as_deref().map(|t| Conf::parse(&String::from_utf8_lossy(t))).unwrap_or_default();
    let keys = if conf.enroll.mode == Mode::Off { vec![] } else { keys_in(&at.join("keys")) };
    Some(Read { conf, text, keys })
}
