//! What loader.conf, psboot's config, the firmware's variables and SMBIOS ask of this boot.
use crate::efi;
use crate::file::{self, File};
use crate::vars;
use crate::vm;
use alloc::string::String;
use alloc::vec::Vec;
use psboot_formats::loader::{self, Asked, Choice, Conf, Want};
use psboot_formats::smbios::oem_strings;
use psboot_formats::uki::decoded;
use uefi_raw::protocol::loaded_image::LoadedImageProtocol;
use uefi_raw::table::boot::BootServices;
use uefi_raw::table::system::SystemTable;

/// The last `<key>=` in `words` that `f` takes.
fn own<'a, T>(words: impl Iterator<Item = &'a str>, key: &str, f: impl Fn(&str) -> Option<T>) -> Option<T> {
    words.filter_map(|w| f(w.strip_prefix(key)?.strip_prefix('=')?)).last()
}

/// What says how this boot goes, beside psboot and in the firmware's variables.
pub struct Asks {
    /// The words of the stub's own command line, and whether Secure Boot is on.
    pub given: String,
    pub sb: bool,
    /// psboot's config.
    pub config: String,
    /// loader.conf, as it is and as it reads.
    pub text: Option<Vec<u8>>,
    pub conf: Conf,
    /// One of the two is there and does not read.
    pub unread: Option<&'static str>,
    pub asked: Asked,
    /// LoaderEntrySysFail, once an update of the firmware failed: before any other.
    pub sysfail: Option<String>,
    /// The SMBIOS table, whose settings for the boot loader psboot's Linux does not know, nor may a confidential VM's host
    /// give any.
    smbios: Option<&'static [u8]>,
    /// psboot's Linux is not there to start anything: what the menu says of that, which may be nothing.
    pub alone: Option<String>,
}

/// The most of a configuration file that is read.
const MAX: u64 = 64 << 10;

const NO_CONFIG: &str = "psboot's config does not read";

impl Asks {
    pub unsafe fn read(
        st: &SystemTable,
        bs: &BootServices,
        li: &LoadedImageProtocol,
        given: String,
        sb: bool,
        alone: bool,
    ) -> Asks {
        let root = unsafe { File::root(bs, li.device_handle) };
        let mut unread = None;
        let mut file = |p: &str, why| {
            let f = root.as_ref()?.find(&file::path(p)?);
            let read = f.map(|f| f.map(|mut f| f.read(MAX)));
            unread = unread.or((!matches!(read, Ok(None | Some(Some(_))))).then_some(why));
            read.ok()??
        };
        let text = file("\\loader\\loader.conf", "loader.conf does not read");
        let config = file("\\psboot\\config", NO_CONFIG).unwrap_or_default();
        // As psboot's Linux: the whole file or nothing of it.
        let config = String::from_utf8(config).map_err(|_| unread = Some(NO_CONFIG)).unwrap_or_default();
        let var = |name: &str| unsafe { vars::text(st, name) };
        let smbios = efi::smbios(st).filter(|_| !vm::confidential());
        let timeout = smbios.filter(|_| alone).and_then(|t| oem_strings(t, "io.systemd.boot.timeout=").next());
        let timeout = timeout.and_then(|t| loader::timeout(str::from_utf8(t).ok()?));
        Asks {
            given,
            sb,
            config,
            conf: text.as_deref().map(|t| Conf::parse(&String::from_utf8_lossy(t))).unwrap_or_default(),
            text,
            unread,
            asked: Asked {
                entry: var("LoaderEntryOneShot"),
                menu_once: var(vars::MENU_ONCE).and_then(|t| Asked::once(&t)),
                preferred: var("LoaderEntryPreferred"),
                default: var("LoaderEntryDefault"),
                menu: timeout.or_else(|| loader::timeout(&var("LoaderConfigTimeout")?)),
                last: var("LoaderEntryLastBooted"),
            },
            sysfail: var("LoaderSysFailReason").and_then(|_| var("LoaderEntrySysFail")),
            smbios,
            alone: alone.then(String::new),
        }
    }

    /// What SMBIOS has for the boot loader as `key`, where psboot's Linux is not there.
    pub fn told(&self, key: &str) -> impl Iterator<Item = String> {
        let table = self.smbios.filter(|_| self.alone.is_some()).unwrap_or_default();
        oem_strings(table, key).map(decoded)
    }

    /// psboot's command line as its Linux reads it, the last word counting: the stub's own, and the config's after it. Under
    /// Secure Boot the config's come first, and only psboot's options.
    pub fn words(&self) -> impl Iterator<Item = &str> + Clone {
        words(&self.config, &self.given, self.sb)
    }

    /// Of these, psboot's command line `words` and psboot.entry= in `entry`.
    pub fn choice<'a>(&self, words: impl Iterator<Item = &'a str>, entry: Option<String>) -> Choice {
        let mut c = choice(words, entry, &self.asked, &self.conf);
        if let Some(name) = &self.sysfail {
            let first = [Some(name.clone()), c.entry.take()].into_iter().flatten();
            let first: Vec<Want> = first.map(|name| Want { name, good: false, once: false }).collect();
            c.default.splice(0..0, first);
        }
        c
    }

    /// What is known before anything else of the stub's runs.
    pub fn first(&self) -> First {
        let of = |asked: &Asked| look(self.words(), |words| choice(words, None, asked, &self.conf));
        let later = Asked { menu_once: None, ..self.asked.clone() };
        First { once: self.asked.menu_once.is_some() && of(&later).no_menu, ..of(&self.asked) }
    }
}

fn choice<'a>(words: impl Iterator<Item = &'a str>, entry: Option<String>, asked: &Asked, conf: &Conf) -> Choice {
    loader::choose(entry, own(words, "psboot.menu", loader::menu_option), asked, conf)
}

fn words<'a>(config: &'a str, given: &'a str, sb: bool) -> impl Iterator<Item = &'a str> + Clone {
    let given = |here: bool| given.split_whitespace().filter(move |_| here);
    let config = loader::config_words(config).filter(move |w| !sb || w.starts_with("psboot."));
    given(!sb).chain(config).chain(given(sb))
}

/// [`Asks::first`]'s.
pub struct First {
    /// No menu is to show ([`loader::choose`]).
    pub no_menu: bool,
    /// Without LoaderConfigTimeoutOneShot none would show.
    pub once: bool,
    /// A key shows it: not where `menu-disabled` or psboot.menu=0 says no menu.
    pub keys: bool,
    /// No psboot.disk_first=0.
    pub disk_first: bool,
}

/// psboot's menu, without a countdown.
pub const MENU: &[u8] = b"psboot.menu=menu-force";

/// Whether the boot menu shows.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Shows {
    No,
    /// For this boot only, by a key or LoaderConfigTimeoutOneShot, where else none would.
    Once,
    Always,
}

/// Why no entry starts from here, whichever it is; `keyboard`: [`crate::key::has_keyboard`].
pub fn not_direct(first: &First, uboot: bool, keyboard: bool) -> Option<&'static str> {
    match first {
        // Its keyboards are missed, and another kernel that the machine may need is not seen.
        _ if uboot => Some("U-Boot is the firmware"),
        First { keys: true, .. } if !keyboard => Some("the firmware has no keyboard to ask for the menu with"),
        _ => None,
    }
}

fn look<'a, I: Iterator<Item = &'a str> + Clone>(words: I, choice: impl Fn(I) -> Choice) -> First {
    let c = choice(words.clone());
    let disk_first = own(words, "psboot.disk_first", loader::boolean) != Some(false);
    First { no_menu: c.menu == 0, once: false, keys: c.menu != 0 || c.hidden, disk_first }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn psboots_own_command_line() {
        let w = |c, g, sb| words(c, g, sb).collect::<Vec<_>>().join(" ");
        assert_eq!(w("a=1 # b\npsboot.x", "quiet c", false), "quiet c a=1 psboot.x");
        // Under Secure Boot the disk's words neither come last nor are kernel arguments.
        assert_eq!(w("a=1 -- psboot.x", "quiet c", true), "psboot.x quiet c");
    }

    /// Whether no menu shows, a key shows it, and the disks' drivers may come first.
    fn at_first(config: &str, given: &str, sb: bool, loader_conf: &str) -> (bool, bool, bool) {
        let conf = Conf::parse(loader_conf);
        let menu = |w| own(w, "psboot.menu", loader::menu_option);
        let f = look(words(config, given, sb), |w| loader::choose(None, menu(w), &Asked::default(), &conf));
        (f.no_menu, f.keys, f.disk_first)
    }

    #[test]
    fn the_menu_and_its_key() {
        let menu = |c, g, sb, l| {
            let (no_menu, keys, _) = at_first(c, g, sb, l);
            (!no_menu, keys)
        };
        // Of the stub's own command line too; the config after it, but under Secure Boot.
        assert_eq!(menu("", "quiet psboot.menu=5", false, ""), (true, true));
        assert_eq!(menu("psboot.menu=0", "psboot.menu=5", false, ""), (false, false));
        assert_eq!(menu("psboot.menu=0", "psboot.menu=5", true, ""), (true, true));
        assert_eq!(menu("psboot.menu=x", "psboot.menu=5 psboot.menu=0", false, "timeout 3"), (false, false));
        // A hidden menu has a key, a disabled one none.
        assert_eq!(menu("psboot.menu=menu-hidden", "", false, "timeout 3"), (false, true));
        assert_eq!(menu("", "quiet", false, ""), (false, true));
        assert_eq!(menu("", "", false, "timeout menu-hidden"), (false, true));
        assert_eq!(menu("", "", false, "timeout menu-disabled"), (false, false));
    }

    #[test]
    fn boots_that_no_entry_may_start_from_here_for() {
        let why = |no_menu, once, keys, uboot, keyboard| {
            not_direct(&First { no_menu, once, keys, disk_first: false }, uboot, keyboard).map(|w| &w[..8])
        };
        assert_eq!([why(true, false, true, false, true), why(false, true, true, false, true)], [None, None]);
        assert_eq!(why(false, false, true, false, true), None);
        // A key could say so only where the menu is hidden, not where there is none.
        assert_eq!(why(true, false, true, false, false), Some("the firm"));
        assert_eq!(why(true, false, false, false, false), None);
        // Under U-Boot never, with no menu to ask for neither.
        assert_eq!([why(true, false, false, true, false), why(true, false, true, true, true)], [Some("U-Boot i"); 2]);
    }

    #[test]
    fn a_menu_for_one_boot() {
        let once = |menu_once, given: &str, conf: &str| {
            let asked = Asked { menu_once, ..Default::default() };
            let given = given.into();
            let asks = Asks {
                given,
                sb: false,
                config: String::new(),
                text: None,
                unread: None,
                conf: Conf::parse(conf),
                asked,
                sysfail: None,
                smbios: None,
                alone: None,
            };
            let f = asks.first();
            (f.no_menu, f.once)
        };
        assert_eq!(once(Some(10), "quiet", ""), (false, true));
        assert_eq!(once(Some(10), "quiet", "timeout 5"), (false, false));
        assert_eq!(once(Some(10), "psboot.menu=5", ""), (false, false));
        assert_eq!(once(None, "quiet", ""), (true, false));
    }

    #[test]
    fn all_the_drivers_at_once() {
        let disk_first = |c, g, sb| at_first(c, g, sb, "").2;
        assert!(disk_first("", "", false) && disk_first("", "psboot.disk_first=nvme", false));
        assert!(!disk_first("psboot.disk_first=0", "", false) && !disk_first("", "psboot.disk_first=no", true));
        assert!(disk_first("psboot.disk_first=1", "psboot.disk_first=0", false));
        assert!(!disk_first("psboot.disk_first=1", "psboot.disk_first=0", true));
    }
}
