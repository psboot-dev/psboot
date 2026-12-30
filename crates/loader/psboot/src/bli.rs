//! systemd's Boot Loader Interface: the EFI variables bootctl and systemctl set for the next boot, and loader.conf,
//! as systemd-boot takes them; where psboot stands in for the firmware, also the entries there are and the one
//! booted. And psboot's own PsbootOptionsOneShot.
use crate::{Opts, Want, log};
use psboot_formats::loader::{self, timeout};
pub use psboot_formats::loader::{DISABLED, FOREVER};
use psboot_rt::efivar;
use std::path::Path;
use std::sync::{Mutex, Once, OnceLock};

/// What the variables ask ([`loader::Asked`]), and what only psboot takes of them.
#[derive(Clone, Default)]
struct Asked {
    of: loader::Asked,
    /// LoaderEntrySysFail, when the stub found the last firmware update failed (LoaderSysFailReason).
    sysfail: Option<String>,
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
        let of = loader::Asked {
            entry: once("LoaderEntryOneShot", efivar::LOADER),
            menu_once: once("LoaderConfigTimeoutOneShot", efivar::LOADER).and_then(|t| loader::Asked::once(&t)),
            preferred: efivar::text("LoaderEntryPreferred"),
            default: efivar::text("LoaderEntryDefault"),
            menu: efivar::text("LoaderConfigTimeout").and_then(|t| timeout(&t)),
            last: efivar::text("LoaderEntryLastBooted"),
        };
        if let Some(e) = &of.entry {
            log!("booting {e} once, as LoaderEntryOneShot asks");
        }
        Asked {
            of,
            sysfail: efivar::text("LoaderSysFailReason").and_then(|why| {
                log!("the firmware reports a failure: {why}");
                efivar::text("LoaderEntrySysFail")
            }),
            args: once(efivar::OPTIONS_ONE_SHOT, efivar::PSBOOT).map(|w| crate::one_shot(&w)).unwrap_or_default(),
        }
    })
}

/// LoaderEntryPreferred, LoaderEntryDefault and LoaderConfigTimeout, once the menu has set one ([`vars::prefer`],
/// [`vars::step_timeout`], [`vars::put`]).
static SET: Mutex<Option<[Option<String>; 3]>> = Mutex::new(None);

/// [`asked`] with what the menu has set since.
fn now() -> loader::Asked {
    let mut a = asked().of.clone();
    if let Some([preferred, default, menu]) = SET.lock().unwrap().clone() {
        (a.preferred, a.default, a.menu) = (preferred, default, menu.and_then(|t| timeout(&t)));
    }
    a
}

/// Seconds the menu waits at each boot, as the variable, else loader.conf says; 0: hidden.
pub(crate) fn timeout_now() -> u64 {
    now().menu.or(conf_read().conf.menu).unwrap_or(0)
}

/// The entry the variables have boot by itself at each boot, by its id or a glob; none: loader.conf decides.
pub(crate) fn default_now() -> Option<String> {
    default_of(now(), &conf_read().conf)
}

/// loader.conf's `preferred` comes before the variable's default, as in [`loader::choose`].
fn default_of(a: loader::Asked, c: &loader::Conf) -> Option<String> {
    a.preferred.or(a.default.filter(|_| c.preferred.is_none()))
}

/// What was asked of this boot, before the options are read again: loader.conf ([`read_conf`]), and the
/// variables. `dev` is the root the menu starts on.
pub fn read(dev: Option<&Path>) {
    read_conf(dev);
    // loader.conf's level, else the machine's (SMBIOS).
    let machine = || psboot_core::extras::smbios_loglevel().and_then(|l| psboot_rt::level(&l));
    if let Some(l) = CONF.get().and_then(|c| c.conf.level).or_else(machine) {
        psboot_rt::set_level(l);
    }
    asked();
    static SAID: Once = Once::new();
    SAID.call_once(|| {
        if let Some(why) = not_direct() {
            log!("psboot-stub did not start the entry itself: {why}");
        }
    });
}

/// Why psboot-stub, this boot, started psboot's Linux and not the entry itself.
pub fn not_direct() -> Option<String> {
    efivar::text_of(&efivar::name("StubNotDirect", efivar::PSBOOT))
}

/// The boot loader that starts next is told which entry of its own it boots, without its menu; until this is dropped, as
/// it is when nothing starts.
pub(crate) struct Told;

impl Told {
    const VARS: [&str; 2] = ["LoaderEntryOneShot", "LoaderConfigTimeoutOneShot"];

    pub(crate) fn entry(at: &str) -> Result<Told, String> {
        let told = Told;
        for (name, text) in Told::VARS.into_iter().zip([at, "menu-disabled"]) {
            efivar::set_loader(name, &efivar::utf16([text])).map_err(|e| format!("cannot set {name}: {e}"))?;
        }
        Ok(told)
    }
}

impl Drop for Told {
    fn drop(&mut self) {
        for name in Told::VARS {
            let var = efivar::path(&efivar::loader(name));
            if var.exists()
                && let Err(e) = efivar::unset(&var)
            {
                log!("cannot remove {name}: {e}");
            }
        }
    }
}

/// PsbootOptionsOneShot's kernel arguments, for the entry booted.
pub fn one_shot_args() -> &'static [String] {
    &asked().args
}

/// `o` with what was asked ([`loader::choose`]).
pub fn apply(o: &mut Opts) {
    let c = loader::choose(o.entry.take(), o.menu, &now(), &conf_read().conf);
    (o.entry, o.once, o.default) = (c.entry, c.once, c.default);
    (o.menu, o.hidden) = (Some(c.menu), c.hidden);
}

/// The entries asked for by name, as [`apply`] takes them, and LoaderEntrySysFail.
#[cfg(feature = "net")]
pub(crate) fn names() -> Vec<String> {
    let (a, c) = (now(), &conf_read().conf);
    let saved =
        |n: &Option<String>| if n.as_deref().is_some_and(loader::is_saved) { a.last.clone() } else { n.clone() };
    let named = [a.entry.clone(), saved(&a.preferred), saved(&c.preferred), saved(&a.default), saved(&c.default)];
    named.into_iter().chain([asked().sysfail.clone()]).flatten().collect()
}

/// LoaderEntrySysFail after a failure of the firmware: before anything else asked for.
pub fn sysfail() -> Option<Want> {
    asked().sysfail.clone().map(|name| Want { name, good: false, once: false })
}

/// Whether LoaderEntryLastBooted is to be kept ([`loader::saving`]).
fn saving() -> bool {
    loader::saving(&now(), &conf_read().conf)
}

mod conf;
mod count;
mod vars;
use conf::{CONF, conf_read, read_conf};
pub use conf::{Keys, beep, editor, enroll, keys, loader_conf, shown};
pub use count::{always, before_boot, forget_counted, restart_on_error};
pub(crate) use vars::{Efi, loader_info, prefer, put, save_last, step_timeout};
pub use vars::{exec_time, report};

#[cfg(test)]
mod tests {
    use super::conf::{conf_in, hides};
    use super::count::{Tell, tell};
    use super::default_of;
    use super::vars::exec_usec;
    use crate::ui::{self, Role};
    use psboot_formats::loader::{Asked, Conf};
    use std::fs;

    #[test]
    fn conf_where_it_is() {
        let d = std::env::temp_dir().join(format!("psboot-loader-conf-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(d.join("EFI/BOOT")).unwrap();
        assert!(conf_in(&d).is_none());
        fs::create_dir_all(d.join("loader/entries")).unwrap();
        assert!(conf_in(&d).is_none());
        // In Latin-1, as systemd-boot takes it.
        fs::write(d.join("loader/loader.conf"), b"# \xe9\ndefault fedora*\ntimeout 3\n").unwrap();
        let c = conf_in(&d).unwrap();
        assert_eq!((c.conf.default.as_deref(), c.conf.menu), (Some("fedora*"), Some(3)));
        fs::remove_file(d.join("loader/loader.conf")).unwrap();
        fs::create_dir_all(d.join("loader/keys")).unwrap();
        assert!(conf_in(&d).is_some_and(|c| c.text.is_none()));
        let _ = fs::remove_dir_all(&d);
    }

    #[test]
    fn the_default_picked() {
        let asked = |preferred: &str, default: &str| {
            let some = |s: &str| (!s.is_empty()).then(|| s.to_string());
            Asked { preferred: some(preferred), default: some(default), ..Default::default() }
        };
        let of = |a, conf: &str| default_of(a, &Conf::parse(conf)).unwrap_or_default();
        assert_eq!(of(asked("", ""), "default a.conf\n"), "");
        assert_eq!(of(asked("", "b.conf"), "default a.conf\n"), "b.conf");
        assert_eq!(of(asked("c.conf", "b.conf"), "preferred a.conf\n"), "c.conf");
        assert_eq!(of(asked("", "b.conf"), "preferred a.conf\n"), "", "a.conf boots");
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
    fn what_loader_conf_hides() {
        // What loader.conf does not say stays as psboot shows it.
        let c = Conf::parse("auto-reboot no\nauto-entries off\n");
        let named = |id: &str| ui::Item { id: id.into(), ..Default::default() };
        let does = |role| ui::Item { role, ..named("auto-x") };
        let hidden = |i| hides(&c.auto, &i) == Some(true);
        assert!(hidden(does(Role::Restart)) && hidden(named("auto-windows")) && hidden(does(Role::Shell)));
        assert!(!hidden(does(Role::PowerOff)) && !hidden(does(Role::Firmware)) && !hidden(named("a.conf")));
        assert_eq!(hides(&Conf::parse("auto-firmware no").auto, &does(Role::Firmware)), Some(true));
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
