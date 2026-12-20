//! loader.conf and the keys beside it, as systemd-boot reads them.
use super::{DISABLED, FOREVER};
use crate::{log, scratch};
use psboot_core::disk;
use std::fs;
use std::path::Path;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

const CONF_MAX: u64 = 64 << 10;
/// loader.conf's keys for the items it may take away, in the order of `Conf::auto`.
const AUTO: [&str; 4] = ["auto-entries", "auto-firmware", "auto-reboot", "auto-poweroff"];
/// An authenticated variable: a key list, signed.
const AUTH_MAX: u64 = 1 << 20;

/// loader.conf's, and the Secure Boot keys beside it.
pub(super) struct Conf {
    pub(super) preferred: Option<String>,
    pub(super) default: Option<String>,
    pub(super) menu: Option<u64>,
    /// `editor`: false takes the editor and the command line away.
    pub(super) editor: bool,
    pub(super) enroll: Enroll,
    /// [`AUTO`]'s, where it says: psboot shows them all.
    pub(super) auto: [Option<bool>; 4],
    pub(super) on_error: OnError,
    pub(super) beep: bool,
    /// `log-level`, as [`psboot_core::level`] numbers it.
    pub(super) level: Option<u8>,
    /// As read, which systemd-boot measures.
    pub(super) text: Option<String>,
}

impl Default for Conf {
    fn default() -> Self {
        Conf {
            preferred: None,
            default: None,
            menu: None,
            editor: true,
            enroll: Enroll::default(),
            auto: [None; 4],
            on_error: OnError::Auto,
            beep: false,
            level: None,
            text: None,
        }
    }
}

/// loader.conf's `editor`, once it is read.
pub fn editor() -> bool {
    CONF.get().is_none_or(|c| c.editor)
}

/// loader.conf's `beep`.
pub fn beep() -> bool {
    CONF.get().is_some_and(|c| c.beep)
}

/// loader.conf's `reboot-on-error`: what follows an entry that did not start.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum OnError {
    /// Restart.
    Yes,
    /// Back to psboot's menu.
    No,
    /// Restart when the entry's boot was counted and it had tries left before it; the default, as systemd-boot's.
    Auto,
}

/// Whether the item with systemd-boot's `id` is in the menu: loader.conf's auto-firmware, auto-reboot and
/// auto-poweroff take theirs away, auto-entries the other `auto-` ones (Windows).
pub fn shown(id: &str) -> bool {
    CONF.get().is_none_or(|c| hides(&c.auto, id) != Some(true))
}

pub(super) fn hides(auto: &[Option<bool>; 4], id: &str) -> Option<bool> {
    let [entries, firmware, reboot, poweroff] = *auto;
    let on = match id {
        "auto-reboot-to-firmware-setup" => firmware,
        "auto-reboot" => reboot,
        "auto-poweroff" => poweroff,
        _ if id.starts_with("auto-") => entries,
        _ => None,
    };
    on.map(|on| !on)
}

/// loader.conf's secure-boot-enroll, -action and -timeout-sec, and loader/keys/: as systemd-boot reads them.
pub struct Enroll {
    pub mode: Mode,
    pub shut_down: bool,
    /// Seconds to change one's mind where it is not safe; none: not asked.
    pub wait: Option<u64>,
    pub keys: Vec<Keys>,
}

impl Default for Enroll {
    fn default() -> Self {
        Enroll { mode: Mode::IfSafe, shut_down: false, wait: Some(15), keys: vec![] }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mode {
    Off,
    Manual,
    IfSafe,
    Force,
}

/// A directory of loader/keys/: its name and the authenticated variables in it (db.auth and so on), read.
pub struct Keys {
    pub name: String,
    pub vars: Vec<(&'static str, Vec<u8>)>,
}

/// The keys of loader/keys/ under `at`, each directory's with its db, KEK and PK at least, in name order.
fn keys(at: &Path) -> Vec<Keys> {
    let Ok(dirs) = fs::read_dir(at) else { return vec![] };
    let mut v: Vec<Keys> = dirs
        .flatten()
        .filter(|d| d.path().is_dir() && !d.file_name().to_string_lossy().starts_with('.'))
        .filter_map(|d| {
            let vars: Vec<_> = ["db", "dbx", "KEK", "PK"]
                .into_iter()
                .filter_map(|v| Some((v, psboot_core::read_file(d.path().join(format!("{v}.auth")), AUTH_MAX).ok()?)))
                .collect();
            let have = |n| vars.iter().any(|(v, _)| *v == n);
            (have("db") && have("KEK") && have("PK"))
                .then(|| Keys { name: d.file_name().to_string_lossy().into(), vars })
        })
        .collect();
    v.sort_by(|a, b| a.name.cmp(&b.name));
    v
}

/// What loader.conf and loader/keys/ say of enrolling Secure Boot keys.
pub fn enroll() -> &'static Enroll {
    &conf_read().enroll
}

/// loader.conf as read.
pub fn loader_conf() -> Option<&'static str> {
    conf_read().text.as_deref()
}
pub(super) static CONF: OnceLock<Conf> = OnceLock::new();

/// loader.conf as read, else none so far: a root that comes behind the menu has its own read then.
pub(super) fn conf_read() -> &'static Conf {
    static NONE: OnceLock<Conf> = OnceLock::new();
    CONF.get().unwrap_or_else(|| NONE.get_or_init(Conf::default))
}

/// loader.conf and the keys beside it, read once, as systemd-boot reads them: on the ESP psboot was started
/// from; where that has neither, on `root` (an ESP or XBOOTLDR, or a root's /boot).
pub(super) fn read_conf(root: Option<&Path>) {
    static ESP_SEEN: AtomicBool = AtomicBool::new(false);
    if CONF.get().is_some() {
        return;
    }
    if !ESP_SEEN.load(Ordering::Relaxed)
        && let Some(esp) = psboot_core::home::started_on().and_then(|s| disk::node(&s))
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
fn conf_on(dev: &Path) -> Option<Conf> {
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
pub(super) fn conf_in(top: &Path) -> Option<Conf> {
    let at = ["loader", "boot/loader"].iter().map(|d| top.join(d)).find(|d| d.is_dir())?;
    let text = psboot_core::read_text(at.join("loader.conf"), CONF_MAX).ok();
    if text.is_none() && !at.join("keys").is_dir() {
        return None;
    }
    let mut c = text.as_deref().map(conf).unwrap_or_default();
    c.text = text;
    if c.enroll.mode != Mode::Off {
        c.enroll.keys = keys(&at.join("keys"));
    }
    Some(c)
}

pub(super) fn conf(text: &str) -> Conf {
    let mut c = Conf::default();
    for line in text.lines().map(str::trim).filter(|l| !l.starts_with('#')) {
        match line.split_once(char::is_whitespace).map(|(k, v)| (k, v.trim())) {
            Some(("preferred", v)) => c.preferred = Some(v.into()),
            Some(("default", v)) => c.default = Some(v.into()),
            Some(("timeout", v)) => c.menu = timeout(v),
            Some(("editor", v)) => c.editor = psboot_core::boolean(v).unwrap_or(c.editor),
            Some(("beep", v)) => c.beep = psboot_core::boolean(v).unwrap_or(c.beep),
            Some(("log-level", v)) => c.level = psboot_core::level(v).or(c.level),
            Some((k, v)) if AUTO.contains(&k) => {
                let n = AUTO.iter().position(|a| *a == k).unwrap_or_default();
                c.auto[n] = psboot_core::boolean(v).or(c.auto[n]);
            }
            Some(("reboot-on-error", v)) => {
                c.on_error = match (v, psboot_core::boolean(v)) {
                    ("auto", _) => OnError::Auto,
                    (_, Some(true)) => OnError::Yes,
                    (_, Some(false)) => OnError::No,
                    _ => c.on_error,
                }
            }
            Some(("secure-boot-enroll", v)) => {
                c.enroll.mode = match v {
                    "off" => Mode::Off,
                    "manual" => Mode::Manual,
                    "if-safe" => Mode::IfSafe,
                    "force" => Mode::Force,
                    _ => c.enroll.mode,
                }
            }
            Some(("secure-boot-enroll-action", v)) => c.enroll.shut_down = v == "shutdown",
            Some(("secure-boot-enroll-timeout-sec", v)) => match v {
                "hidden" => c.enroll.wait = None,
                n => match n.parse() {
                    Ok(0) => c.enroll.wait = None,
                    Ok(s) => c.enroll.wait = Some(s),
                    Err(_) => {}
                },
            },
            _ => {}
        }
    }
    c
}

/// systemd-boot's timeout: seconds, or menu-force (the menu waits), menu-hidden (0: none, unless a key is held)
/// and menu-disabled ([`DISABLED`]).
pub(super) fn timeout(t: &str) -> Option<u64> {
    match t {
        "menu-force" => Some(FOREVER),
        "menu-hidden" => Some(0),
        "menu-disabled" => Some(DISABLED),
        n => n.parse().ok(),
    }
}
