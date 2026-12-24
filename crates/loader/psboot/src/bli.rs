//! systemd's Boot Loader Interface: the EFI variables bootctl and systemctl set for the next boot, and loader.conf,
//! as systemd-boot takes them; where psboot stands in for the firmware, also the entries there are and the one
//! booted. And psboot's own PsbootOptionsOneShot.
use crate::{Opts, Want, log};
use psboot_rt::efivar;
use std::path::Path;
use std::sync::{Mutex, OnceLock};

/// A timeout of menu-force: the menu waits.
pub const FOREVER: u64 = u64::MAX;

/// A timeout of menu-disabled, as it is read: no menu, whatever key is held.
const DISABLED: u64 = u64::MAX - 1;

/// The pseudo-entry for the one booted last.
const SAVED: &str = "@saved";

#[derive(Clone, Default)]
struct Asked {
    entry: Option<String>,
    menu_once: Option<u64>,
    /// LoaderEntryPreferred.
    preferred: Option<String>,
    default: Option<String>,
    /// LoaderEntrySysFail, when the stub found the last firmware update failed (LoaderSysFailReason).
    sysfail: Option<String>,
    menu: Option<u64>,
    /// LoaderEntryLastBooted.
    last: Option<String>,
    /// PsbootOptionsOneShot's kernel arguments ([`crate::one_shot`]).
    args: Vec<String>,
}

static ASKED: OnceLock<Asked> = OnceLock::new();

/// Read the first time; the one-shot ones are removed then, so a boot they break is not tried again.
fn asked() -> &'static Asked {
    ASKED.get_or_init(|| {
        if !efivar::there() {
            return Asked::default();
        }
        let once = |name: &str, guid: &str| {
            let var = efivar::name(name, guid);
            let v = efivar::text_of(&var)?;
            if let Err(e) = efivar::unset(&efivar::path(&var)) {
                log!("cannot remove {name} ({e}); not using it");
                return None;
            }
            Some(v)
        };
        let a = Asked {
            entry: once("LoaderEntryOneShot", efivar::LOADER),
            // It shows the menu: with no time, the menu waits.
            menu_once: once("LoaderConfigTimeoutOneShot", efivar::LOADER)
                .and_then(|t| timeout(&t))
                .map(|t| if t == 0 || t == DISABLED { FOREVER } else { t }),
            preferred: efivar::text("LoaderEntryPreferred"),
            default: efivar::text("LoaderEntryDefault"),
            sysfail: efivar::text("LoaderSysFailReason").and_then(|why| {
                log!("the firmware reports a failure: {why}");
                efivar::text("LoaderEntrySysFail")
            }),
            menu: efivar::text("LoaderConfigTimeout").and_then(|t| timeout(&t)),
            last: efivar::text("LoaderEntryLastBooted"),
            args: once(efivar::OPTIONS_ONE_SHOT, efivar::PSBOOT).map(|w| crate::one_shot(&w)).unwrap_or_default(),
        };
        if let Some(e) = &a.entry {
            log!("booting {e} once, as LoaderEntryOneShot asks");
        }
        a
    })
}

/// LoaderEntryPreferred and LoaderEntryDefault, once the menu has set them ([`vars::prefer`]).
static PREFERRED: Mutex<Option<[Option<String>; 2]>> = Mutex::new(None);

/// [`asked`] with what the menu has set since.
fn now() -> Asked {
    let mut a = asked().clone();
    if let Some([preferred, default]) = PREFERRED.lock().unwrap().clone() {
        (a.preferred, a.default) = (preferred, default);
    }
    a
}

/// What was asked of this boot, before the options are read again: loader.conf ([`read_conf`]), and the
/// variables. `dev` is the root the menu starts on.
pub fn read(dev: Option<&Path>) {
    read_conf(dev);
    // loader.conf's level, else the machine's (SMBIOS).
    let machine = || psboot_core::extras::smbios_loglevel().and_then(|l| psboot_rt::level(&l));
    if let Some(l) = CONF.get().and_then(|c| c.level).or_else(machine) {
        psboot_rt::set_level(l);
    }
    asked();
}

/// PsbootOptionsOneShot's kernel arguments, for the entry booted.
pub fn one_shot_args() -> &'static [String] {
    &asked().args
}

/// `o` with what was asked: the entry once before psboot.entry=; the timeout once before psboot.menu=, and
/// the variable's and loader.conf's after it, a 0 of theirs being systemd-boot's hidden menu (`Opts::hidden`);
/// where the menu starts when no entry is named, in systemd-boot's order: the preferred entry that has tries
/// left, the variable's before loader.conf's, then the default one.
pub fn apply(o: &mut Opts) {
    with(o, &now(), conf_read());
}

fn with(o: &mut Opts, a: &Asked, c: &Conf) {
    o.once = a.entry.is_some();
    o.entry = a.entry.clone().or(o.entry.take());
    let want = |name: &Option<String>, good| {
        let name = if name.as_deref() == Some(SAVED) { a.last.clone() } else { name.clone() };
        name.map(|name| Want { name, good, once: false })
    };
    let wants = [want(&a.preferred, true), want(&c.preferred, true), want(&a.default, false), want(&c.default, false)];
    o.default = wants.into_iter().flatten().collect();
    // Nothing says: systemd-boot's own 0.
    let (own, theirs) = (a.menu_once.or(o.menu), a.menu.or(c.menu).unwrap_or(0));
    o.hidden = own.is_none() && theirs == 0;
    o.menu = Some(own.unwrap_or(theirs)).map(|t| if t == DISABLED { 0 } else { t });
}

/// The entries asked for by name, as [`apply`] takes them, and LoaderEntrySysFail.
#[cfg(feature = "net")]
pub(crate) fn names() -> Vec<String> {
    let (a, c) = (now(), conf_read());
    let saved = |n: &Option<String>| if n.as_deref() == Some(SAVED) { a.last.clone() } else { n.clone() };
    let named = [a.entry.clone(), a.preferred.clone(), c.preferred.clone(), saved(&a.default), saved(&c.default)];
    named.into_iter().chain([a.sysfail.clone()]).flatten().collect()
}

/// LoaderEntrySysFail after a failure of the firmware: before anything else asked for.
pub fn sysfail() -> Option<Want> {
    asked().sysfail.clone().map(|name| Want { name, good: false, once: false })
}

/// Whether the default is the entry booted last, and LoaderEntryLastBooted is to be kept: systemd-boot writes
/// it then only.
fn saving() -> bool {
    let c = conf_read();
    now().default.as_deref().or(c.default.as_deref()) == Some(SAVED)
}

mod conf;
mod count;
mod vars;
use conf::{CONF, Conf, conf_read, read_conf, timeout};
pub use conf::{Keys, Mode, beep, editor, enroll, loader_conf, shown};
pub use count::{before_boot, forget_counted, restart_on_error};
pub use vars::{exec_time, report};
pub(crate) use vars::{keep_timeout, loader_info, prefer};

#[cfg(test)]
mod tests {
    use super::conf::{OnError, conf, conf_in, hides};
    use super::count::{Tell, restarts, tell};
    use super::vars::exec_usec;
    use super::*;
    use crate::ui::{self, Role};
    use std::fs;

    #[test]
    fn conf_where_it_is() {
        let d = std::env::temp_dir().join(format!("psboot-loader-conf-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("EFI/BOOT")).unwrap();
        assert!(conf_in(&d).is_none());
        fs::create_dir_all(d.join("loader/entries")).unwrap();
        assert!(conf_in(&d).is_none());
        fs::write(d.join("loader/loader.conf"), "default fedora*\ntimeout 3\n").unwrap();
        let c = conf_in(&d).unwrap();
        assert_eq!((c.default.as_deref(), c.menu), (Some("fedora*"), Some(3)));
        fs::remove_file(d.join("loader/loader.conf")).unwrap();
        fs::create_dir_all(d.join("loader/keys")).unwrap();
        assert!(conf_in(&d).is_some_and(|c| c.text.is_none()));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn exec_time() {
        assert_eq!(exec_usec(1_000, 400_000, 2_000_000), Some(2_400_000));
        // systemd refuses 0, before LoaderTimeInitUSec, and more than an hour after it.
        assert_eq!((exec_usec(0, 0, 0), exec_usec(5, 1, 1)), (None, None));
        assert_eq!((exec_usec(0, 3_600_000_000, 0), exec_usec(0, 3_600_000_000, 1)), (Some(3_600_000_000), None));
        assert_eq!(exec_usec(0, u64::MAX, 1), None);
    }

    #[test]
    fn what_was_asked_and_the_options() {
        let o = |entry: Option<&str>, menu: Option<u64>| Opts {
            entry: entry.map(String::from),
            menu,
            ..Default::default()
        };
        let asked = |entry: Option<&str>, once: Option<u64>, default: Option<&str>, menu: Option<u64>| Asked {
            entry: entry.map(String::from),
            menu_once: once,
            default: default.map(String::from),
            menu,
            last: Some("last.conf".into()),
            ..Default::default()
        };
        let names = |o: &Opts| o.default.iter().map(|w| (w.name.clone(), w.good)).collect::<Vec<_>>();
        let none = Conf::default();
        let mut x = o(Some("cmdline"), Some(3));
        with(&mut x, &asked(Some("once"), None, Some("def"), Some(9)), &none);
        assert_eq!((x.entry.as_deref(), x.once, x.menu), (Some("once"), true, Some(3)));
        assert_eq!(names(&x), [("def".to_string(), false)]);
        let mut x = o(None, None);
        with(&mut x, &asked(None, None, None, Some(9)), &none);
        assert_eq!((x.entry, x.menu), (None, Some(9)));
        let mut x = o(None, Some(0));
        with(&mut x, &asked(None, Some(FOREVER), None, Some(9)), &none);
        assert_eq!(x.menu, Some(FOREVER));
        // loader.conf after the variables; @saved is the entry booted last.
        let c = conf("# c\ntimeout 4\ndefault @saved\neditor no\n");
        assert!(!c.editor && Conf::default().editor && conf("editor yes").editor);
        let mut x = o(None, None);
        with(&mut x, &asked(None, None, None, None), &c);
        assert_eq!((names(&x), x.menu), (vec![("last.conf".to_string(), false)], Some(4)));
        let mut x = o(Some("cmdline"), Some(2));
        with(&mut x, &asked(None, None, Some("def"), None), &c);
        assert_eq!((x.entry.as_deref(), x.once, x.menu), (Some("cmdline"), false, Some(2)));
        assert_eq!(names(&x), [("def".to_string(), false), ("last.conf".to_string(), false)]);
        // The preferred entries first, which pass over one out of tries: the variable's, then loader.conf's.
        let c = conf("preferred conf-*\ndefault @saved\nauto-reboot no\nauto-entries off\nreboot-on-error auto\n");
        let a = Asked { preferred: Some("@saved".into()), ..asked(None, None, None, None) };
        let mut x = o(None, None);
        with(&mut x, &a, &c);
        let want: Vec<_> =
            [("last.conf", true), ("conf-*", true), ("last.conf", false)].map(|(n, g)| (n.into(), g)).into();
        assert_eq!(names(&x), want);
        assert_eq!((c.auto, c.on_error), ([Some(false), None, Some(false), None], OnError::Auto));
        assert_eq!(conf("reboot-on-error yes").on_error, OnError::Yes);
        assert_eq!((conf("reboot-on-error x").on_error, Conf::default().on_error), (OnError::Auto, OnError::Auto));
        assert_eq!(conf("reboot-on-error no").on_error, OnError::No);
        // What loader.conf does not say stays as psboot shows it.
        let named = |id: &str| ui::Item { id: id.into(), ..Default::default() };
        let does = |role| ui::Item { role, ..named("auto-x") };
        let hidden = |i| hides(&c.auto, &i) == Some(true);
        assert!(hidden(does(Role::Restart)) && hidden(named("auto-windows")) && hidden(does(Role::Shell)));
        assert!(!hidden(does(Role::PowerOff)) && !hidden(does(Role::Firmware)) && !hidden(named("a.conf")));
        assert_eq!(hides(&conf("auto-firmware no").auto, &does(Role::Firmware)), Some(true));
        // A restart after an entry that did not start: when asked for, or its boot was counted and tries are left.
        assert!(restarts(OnError::Yes, None) && restarts(OnError::Auto, Some(2)));
        assert!(!restarts(OnError::Auto, Some(0)) && !restarts(OnError::Auto, None) && !restarts(OnError::No, Some(2)));
        let c = conf(
            "secure-boot-enroll force\nsecure-boot-enroll-action shutdown\nsecure-boot-enroll-timeout-sec hidden\n",
        );
        assert_eq!((c.enroll.mode, c.enroll.shut_down, c.enroll.wait), (Mode::Force, true, None));
        let c = conf("secure-boot-enroll-timeout-sec 5\n");
        assert_eq!((c.enroll.mode, c.enroll.shut_down, c.enroll.wait), (Mode::IfSafe, false, Some(5)));
        // A word it does not know keeps what an earlier line said, as systemd-boot does.
        assert_eq!(conf("secure-boot-enroll off\nsecure-boot-enroll of\n").enroll.mode, Mode::Off);
        assert_eq!(conf("secure-boot-enroll off\nsecure-boot-enroll if-safe\n").enroll.mode, Mode::IfSafe);
        assert_eq!(
            [timeout("menu-force"), timeout("menu-hidden"), timeout("menu-disabled"), timeout("5"), timeout("x")],
            [Some(FOREVER), Some(0), Some(DISABLED), Some(5), None]
        );
        // systemd-boot's hidden menu is a 0 of the variable's or loader.conf's: not psboot.menu=0, not menu-disabled.
        let hidden = |menu: Option<u64>, var: Option<u64>, conf: &str| {
            let mut x = o(None, menu);
            with(&mut x, &asked(None, None, None, var), &self::conf(conf));
            (x.menu, x.hidden)
        };
        assert_eq!(hidden(None, None, "timeout 0"), (Some(0), true));
        assert_eq!(hidden(None, Some(0), "timeout 5"), (Some(0), true));
        assert_eq!(hidden(None, None, "timeout menu-disabled"), (Some(0), false));
        assert_eq!(hidden(Some(0), None, "timeout menu-hidden"), (Some(0), false));
        assert_eq!(hidden(None, None, ""), (Some(0), true));
        let mut x = o(None, None);
        with(&mut x, &asked(None, Some(FOREVER), None, Some(0)), &none);
        assert_eq!((x.menu, x.hidden), (Some(FOREVER), false));
        let c = self::conf("beep yes\nlog-level warning\nlog-level loud\n");
        assert_eq!((c.beep, c.level), (true, Some(4)));
        assert_eq!((none.beep, none.level, self::conf("beep x").beep), (false, None, false));
    }

    #[test]
    fn a_boot_is_counted_only_when_the_system_is_told() {
        // (EFI variables, psboot.counted= possible, psboot.count=always)
        assert_eq!(tell(true, true, false), Ok(Tell { var: true, arg: false }));
        assert_eq!(tell(true, true, true), Ok(Tell { var: true, arg: true }));
        assert_eq!(tell(true, false, false), Ok(Tell { var: true, arg: false }));
        assert_eq!(tell(false, true, true), Ok(Tell { var: false, arg: true }));
        // A signed UKI's own command line takes no argument: without variables no one would mark it good.
        assert!(tell(false, false, true).is_err());
        assert!(tell(false, true, false).is_err() && tell(false, false, false).is_err());
    }
}
