//! loader.conf's console-mode, and LoaderConfigConsoleMode before it, as systemd-boot sets the text console's mode
//! for its menu: here before the kernel starts, which takes the screen over as the firmware left it.
use crate::efi;
use crate::file::{self, File};
use crate::pad;
use crate::vars;
use crate::vm;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::ptr::null_mut;
use core::sync::atomic::{AtomicI32, Ordering::Relaxed};
use psboot_formats::loader::{self, Asked, Choice, Conf, Want};
use psboot_formats::smbios::oem_strings;
use psboot_formats::uki::decoded;
use uefi_raw::protocol::console::{
    GraphicsOutputProtocol, InputKey, KeyData, KeyShiftState, SimpleTextInputExProtocol, SimpleTextInputProtocol,
};
use uefi_raw::protocol::loaded_image::LoadedImageProtocol;
use uefi_raw::table::boot::{BootServices, EventType, TimerDelay, Tpl};
use uefi_raw::table::system::SystemTable;
use uefi_raw::{Boolean, Event, Status};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mode {
    /// The firmware's.
    Keep,
    Auto,
    /// The highest-numbered.
    Max,
    Number(i32),
}

/// The last valid console-mode of loader.conf's `text`.
pub fn conf(text: &str) -> Mode {
    let mode = |v: &str| match v {
        "auto" => Some(Mode::Auto),
        "max" => Some(Mode::Max),
        "keep" => Some(Mode::Keep),
        v => number(v.encode_utf16()).map(Mode::Number),
    };
    loader::last(text, "console-mode", mode).unwrap_or(Mode::Keep)
}

/// The last `<key>=` in `words` that `f` takes.
fn own<'a, T>(words: impl Iterator<Item = &'a str>, key: &str, f: impl Fn(&str) -> Option<T>) -> Option<T> {
    words.filter_map(|w| f(w.strip_prefix(key)?.strip_prefix('=')?)).last()
}

/// Decimal digits, as a mode's number can be.
pub fn number(digits: impl Iterator<Item = u16>) -> Option<i32> {
    let mut n: Option<i32> = None;
    for c in digits {
        let d = (c as u8 as char).to_digit(10).filter(|_| c < 128)? as i32;
        n = Some(n.unwrap_or(0).checked_mul(10)?.checked_add(d)?);
    }
    n
}

/// The mode after `mode` of `max` in `direction` (1 or -1), around from either end.
fn next(mode: i32, direction: i32, max: i32) -> i32 {
    match direction {
        1 if mode < 0 || mode >= max - 1 => 0,
        -1 if mode <= 0 || mode > max - 1 => max - 1,
        d => mode + d,
    }
}

/// systemd-boot's choice: the mode as it is on a screen up to 1920x1080, or where the text (in the firmware's
/// 8x19 font, `text` columns and rows) covers more than a tenth of a larger one; else the firmware's first mode of
/// its own (2), else 80x50, else 80x25.
fn auto(screen: Option<(u32, u32)>, text: (usize, usize), now: i32, max: i32) -> i32 {
    if let Some((w, h)) = screen {
        let (screen, text) = (w as u64 * h as u64, 8 * 19 * text.0 as u64 * text.1 as u64);
        if (w <= 1920 && h <= 1080) || (text != 0 && screen / text < 10) {
            return now;
        }
    }
    (max - 1).clamp(0, 2)
}

/// The mode to try first and the direction to go on in when the firmware refuses it; none: nothing to do, which
/// the mode the console is in (`now`) is too, so that what the firmware drew stays.
fn first(want: Mode, now: i32, max: i32, auto: impl FnOnce() -> i32) -> Option<(i32, i32)> {
    let first = match want {
        _ if max <= 0 => return None,
        Mode::Keep => return None,
        Mode::Auto => (auto(), 1),
        Mode::Max => (max - 1, -1),
        Mode::Number(n) => (n, 1),
    };
    (first.0 != now).then_some(first)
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
    loader::choose(entry, own(words, "psboot.menu", |v| v.parse().ok()), asked, conf)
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
pub const MENU: &[u8] = b"psboot.menu=18446744073709551615";

/// Whether the boot menu shows.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Shows {
    No,
    /// For this boot only, by a key or LoaderConfigTimeoutOneShot, where else none would.
    Once,
    Always,
}

/// Why no entry starts from here, whichever it is; `keyboard`: [`has_keyboard`].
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

/// The mode the menu's keys kept.
const KEPT: &str = "LoaderConfigConsoleMode";

unsafe fn wanted(st: &SystemTable, asks: &Asks) -> Mode {
    if let Some(n) = unsafe { vars::text(st, KEPT) }.and_then(|t| number(t.encode_utf16())) {
        return Mode::Number(n);
    }
    asks.text.as_ref().map_or(Mode::Keep, |t| conf(&String::from_utf8_lossy(t)))
}

/// The screen's size, when there is one to draw on. A GPU without a display may have no mode, whatever the current one
/// says.
unsafe fn screen(bs: &BootServices) -> Option<(u32, u32)> {
    let id = &GraphicsOutputProtocol::GUID;
    efi::Handles::new(bs, Some(id)).iter().find_map(|h| unsafe {
        let mode = (*efi::protocol::<GraphicsOutputProtocol>(bs, h, id)?).mode.as_ref()?;
        let info = mode.info.as_ref()?;
        (mode.max_mode != 0).then_some((info.horizontal_resolution, info.vertical_resolution))
    })
}

/// Whether there is a screen to draw on.
#[cfg_attr(not(target_os = "uefi"), allow(dead_code))]
pub fn has_screen(bs: &BootServices) -> bool {
    unsafe { screen(bs) }.is_some()
}

/// Whether the screen is higher than wide: likely a panel turned in its case (a handheld's), and the firmware does not
/// say which way, as Linux does.
#[cfg_attr(not(target_os = "uefi"), allow(dead_code))]
pub fn upright(bs: &BootServices) -> bool {
    unsafe { screen(bs) }.is_some_and(|(w, h)| h > w)
}

/// The mode the firmware started psboot in.
static FIRMWARES: AtomicI32 = AtomicI32::new(0);

/// The console's mode, and how many it has.
unsafe fn modes(st: &SystemTable) -> Option<(i32, i32)> {
    let mode = unsafe { st.stdout.as_ref()?.mode.as_ref()? };
    Some((mode.mode, mode.max_mode))
}

/// Sets the mode asked for, when one is.
pub unsafe fn set(st: &SystemTable, bs: &BootServices, asks: &Asks) {
    let Some((now, _)) = (unsafe { modes(st) }) else { return };
    FIRMWARES.store(now, Relaxed);
    unsafe { change(st, bs, wanted(st, asks)) };
}

/// systemd-boot's `r`, the next mode from now on, or `R`, the one of loader.conf or the firmware again. What to say.
#[cfg_attr(not(target_os = "uefi"), allow(dead_code))]
pub unsafe fn step(st: &SystemTable, bs: &BootServices, asks: &Asks, on: bool) -> String {
    let Some((now, max)) = (unsafe { modes(st) }) else { return "The firmware has no console.".into() };
    unsafe {
        let kept = if on {
            change(st, bs, Mode::Number(next(now, 1, max)));
            let mode = modes(st).map_or(now, |m| m.0);
            vars::keep(st, KEPT, Some(&mode.to_string()))
        } else {
            let kept = vars::keep(st, KEPT, None);
            let mode = match wanted(st, asks) {
                Mode::Keep => Mode::Number(FIRMWARES.load(Relaxed)),
                m => m,
            };
            change(st, bs, mode);
            kept
        };
        let mode = modes(st).map_or(now, |m| m.0);
        match (kept, on) {
            (Err(s), _) => format!("Console mode {mode}, for now: the firmware says {:#x}.", s.0),
            (_, true) => format!("Console mode {mode} (0 to {}).", max - 1),
            (_, false) => format!("Console mode {mode}, the default one."),
        }
    }
}

/// Sets `mode`; one that the firmware refuses gives way to the next.
unsafe fn change(st: &SystemTable, bs: &BootServices, mode: Mode) {
    unsafe {
        let out = st.stdout;
        let Some((now, max)) = modes(st) else { return };
        let text = || {
            let (mut x, mut y) = (0, 0);
            match ((*out).query_mode)(out, now.max(0) as usize, &mut x, &mut y) {
                Status::SUCCESS => (x, y),
                _ => (80, if now == 1 { 50 } else { 25 }),
            }
        };
        let Some((mut target, direction)) = first(mode, now, max, || auto(screen(bs), text(), now, max)) else {
            return;
        };
        for _ in 0..max {
            let old = (*out).mode.as_ref().map_or(0, |m| m.mode.max(0));
            if ((*out).set_mode)(out, target as usize) == Status::SUCCESS {
                return;
            }
            // The screen may be a mess now: back to the mode before, or the one every firmware has.
            if ((*out).set_mode)(out, old as usize) != Status::SUCCESS {
                let _ = ((*out).reset)(out, Boolean::TRUE);
                let _ = ((*out).set_mode)(out, 0);
            }
            target = next(target, direction, max);
        }
    }
}

/// Whether a key is pressed or held at the firmware's console in the stub's first [`KEY_WAIT`], for systemd-boot's
/// hidden menu, other work going on meanwhile. psboot's Linux, where it boots, looks again.
pub struct Key {
    /// Signaled once the time is over; none where the firmware gave none.
    timer: Option<Event>,
    over: bool,
    /// Keys say nothing ([`First::keys`]).
    pub off: bool,
    /// The console's, which tells a held Shift; none under U-Boot, or where the firmware has none.
    ex: Option<*mut SimpleTextInputExProtocol>,
    /// The key pressed first, by its scan code and character, and whether one was, or was held.
    pub first: Option<(u16, u16)>,
    pub pressed: bool,
    pub menu: Shows,
    /// Why the stub starts no entry itself, whichever it is.
    pub not_direct: Option<&'static str>,
}

/// systemd-boot's 100 ms, in the firmware's 100 ns: a PS/2 keyboard repeats a held key every 92 ms.
const KEY_WAIT: u64 = 1_000_000;

/// Shift, Ctrl and Alt, of either side.
const HELD: KeyShiftState = KeyShiftState::from_bits_retain(0x3f);

/// Only a key a person types: a serial line without a terminal reads as 0xff.
fn typed(k: &InputKey) -> bool {
    k.scan_code != 0 || (0x08..0x7f).contains(&k.unicode_char)
}

/// Whether what ReadKeyStrokeEx gave has a key, or a [`HELD`] one: NOT_READY, without a keystroke, comes with the
/// state of these too.
fn holds(s: Status, k: &KeyData) -> bool {
    let shift = k.key_state.key_shift_state;
    s == Status::SUCCESS && typed(&k.key)
        || matches!(s, Status::SUCCESS | Status::NOT_READY)
            && shift.contains(KeyShiftState::VALID)
            && shift.intersects(HELD)
}

impl Key {
    pub unsafe fn new(st: &SystemTable, bs: &BootServices) -> Key {
        let mut timer = null_mut();
        let set = unsafe {
            (bs.create_event)(EventType::TIMER, Tpl::APPLICATION, None, null_mut(), &mut timer) == Status::SUCCESS
                && (bs.set_timer)(timer, TimerDelay::RELATIVE, KEY_WAIT) == Status::SUCCESS
        };
        let ex = (!efi::uboot(st) && !st.stdin_handle.is_null())
            .then(|| unsafe { efi::protocol(bs, st.stdin_handle, &SimpleTextInputExProtocol::GUID) });
        Key {
            timer: set.then_some(timer),
            over: false,
            off: false,
            ex: ex.flatten(),
            first: None,
            pressed: false,
            menu: Shows::No,
            not_direct: None,
        }
    }

    /// One until now, or Shift, Ctrl or Alt held alone. SetState could have those come as keystrokes, but it sets the
    /// lock keys too.
    pub unsafe fn now(&mut self, st: &SystemTable) -> bool {
        let input = st.stdin;
        if self.off || input.is_null() {
            return false;
        }
        let mut k = InputKey::default();
        match (unsafe { ((*input).read_key_stroke)(input, &mut k) }, self.ex) {
            (Status::SUCCESS, _) => {
                if typed(&k) {
                    self.first = self.first.or(Some((k.scan_code, k.unicode_char)));
                }
                typed(&k)
            }
            (Status::NOT_READY, Some(ex)) => {
                let mut k = KeyData::default();
                holds(unsafe { ((*ex).read_key_stroke_ex)(ex, &mut k) }, &k)
            }
            _ => false,
        }
    }

    /// Whether a pad's button is held: a look of its own, inside the time where a pad answers.
    pub unsafe fn pad(&self, bs: &BootServices) -> bool {
        !self.off && unsafe { pad::held(bs) }
    }

    /// One until the time is over, waiting for what is left of it.
    pub unsafe fn waited(&mut self, st: &SystemTable, bs: &BootServices) -> bool {
        if self.off {
            return false;
        }
        // As many looks as fill the time where there is no timer.
        for _ in 0..10 {
            if unsafe { self.now(st) } {
                return true;
            }
            self.over |= self.timer.is_some_and(|t| unsafe { (bs.check_event)(t) } == Status::SUCCESS);
            if self.over {
                return false;
            }
            let _ = unsafe { (bs.stall)(10_000) };
        }
        self.over = true;
        unsafe { self.now(st) }
    }
}

/// Whether the firmware has a console input of a device beside the one that joins them all: a fast boot may leave the
/// USB keyboards alone, and then no key says nothing. Never under U-Boot, which misses keyboards (a Mac's, a PS5's).
pub fn has_keyboard(st: &SystemTable, bs: &BootServices) -> bool {
    !efi::uboot(st) && efi::Handles::new(bs, Some(&SimpleTextInputProtocol::GUID)).iter().count() > 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loader_conf() {
        assert_eq!(conf(""), Mode::Keep);
        assert_eq!(conf("timeout 3\nconsole-mode max\n"), Mode::Max);
        assert_eq!(conf("console-mode\tauto\r\n"), Mode::Auto);
        assert_eq!(conf("  console-mode   2  \n"), Mode::Number(2));
        assert_eq!(conf("console-mode \"1\"\n"), Mode::Number(1));
        // The last one counts; one that is no mode, or a comment, changes nothing.
        assert_eq!(conf("console-mode max\nconsole-mode keep"), Mode::Keep);
        assert_eq!(
            conf("console-mode 0\nconsole-mode big\nconsole-mode 2147483648\n#console-mode max\n"),
            Mode::Number(0)
        );
        assert_eq!(conf("console-mode-x max\nconsole-modemax\n"), Mode::Keep);
    }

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
        let menu = |w| own(w, "psboot.menu", |v| v.parse().ok());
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

    #[test]
    fn keys_that_count() {
        let key = |s, scan_code, unicode_char, shift| {
            let mut k = KeyData { key: InputKey { scan_code, unicode_char }, ..Default::default() };
            k.key_state.key_shift_state = KeyShiftState::from_bits_retain(shift);
            holds(s, &k)
        };
        let (got, none) = (Status::SUCCESS, Status::NOT_READY);
        // Esc and a space; not a serial line's noise, nor the last key's rest without a new one.
        assert!(key(got, 0x17, 0, 0) && key(got, 0, 0x20, 0x8000_0000));
        assert!(!key(got, 0, 0xff, 0x8000_0000) && !key(none, 0, 0x20, 0));
        // Shift, Ctrl and Alt of either side, as a state or a keystroke of their own.
        assert!((0..6).all(|b| key(none, 0, 0, 0x8000_0000 | 1 << b) && key(got, 0, 0, 0x8000_0000 | 1 << b)));
        // A state that is not valid, no key, the logo key, and a console that does not read.
        assert!(!key(none, 0, 0, 2) && !key(none, 0, 0, 0x8000_0000) && !key(none, 0, 0, 0x8000_0040));
        assert!(!key(Status::DEVICE_ERROR, 0x17, 0x20, 0x8000_0002));
    }

    #[test]
    fn numbers() {
        let n = |s: &str| number(s.encode_utf16());
        assert_eq!([n("0"), n("17"), n("2147483647")], [Some(0), Some(17), Some(i32::MAX)]);
        assert_eq!([n(""), n("-1"), n("2147483648"), n("1x"), n("\u{0661}")], [None; 5]);
    }

    #[test]
    fn which_mode() {
        assert_eq!(first(Mode::Keep, 0, 4, || 9), None);
        assert_eq!(first(Mode::Max, 0, 0, || 9), None);
        assert_eq!(first(Mode::Max, 0, 4, || 9), Some((3, -1)));
        assert_eq!(first(Mode::Auto, 0, 4, || 9), Some((9, 1)));
        assert_eq!(first(Mode::Number(7), -1, 4, || 9), Some((7, 1)));
        // The mode it is in already is left alone.
        assert_eq!(
            [first(Mode::Max, 3, 4, || 9), first(Mode::Auto, 2, 4, || 2), first(Mode::Number(0), 0, 4, || 9)],
            [None; 3]
        );
        // Around from either end, and from a mode there is none of.
        assert_eq!([next(0, 1, 4), next(3, 1, 4), next(7, 1, 4), next(-1, 1, 4)], [1, 0, 0, 0]);
        assert_eq!([next(3, -1, 4), next(0, -1, 4), next(7, -1, 4)], [2, 3, 3]);
    }

    #[test]
    fn auto_mode() {
        // A screen up to 1920x1080 stays; a larger one too when its text covers more than a tenth of it.
        assert_eq!(auto(Some((1920, 1080)), (80, 25), 0, 4), 0);
        assert_eq!(auto(Some((3840, 2160)), (240, 56), 3, 4), 3);
        // 80x25 on 3840x2160 is a twenty-seventh: the firmware's own first mode, else 80x50, else 80x25.
        assert_eq!(auto(Some((3840, 2160)), (80, 25), 0, 4), 2);
        assert_eq!(auto(Some((3840, 2160)), (80, 25), 0, 2), 1);
        assert_eq!(auto(None, (80, 25), 0, 1), 0);
    }
}
