//! loader.conf's console-mode, and LoaderConfigConsoleMode before it, as systemd-boot sets the text console's mode
//! for its menu: here before the kernel starts, which takes the screen over as the firmware left it.
use crate::addon::{self, ascii};
use crate::efi;
use crate::text::Path;
use crate::vars::LOADER;
use alloc::string::String;
use psboot_formats::loader::{self, Asked, Conf};
use uefi_raw::protocol::console::{GraphicsOutputProtocol, InputKey, SimpleTextInputProtocol};
use uefi_raw::protocol::loaded_image::LoadedImageProtocol;
use uefi_raw::table::boot::BootServices;
use uefi_raw::table::system::SystemTable;
use uefi_raw::{Boolean, Status};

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

/// The last `psboot.menu=` in psboot's config.
fn own_menu(config: &str) -> Option<u64> {
    let words = config.split_whitespace();
    words.filter_map(|w| w.strip_prefix("psboot.menu=")?.parse().ok()).next_back()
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

/// A short text variable of the loader's, `name` with its NUL.
unsafe fn var<const N: usize>(st: &SystemTable, name: &[u8; N]) -> Option<String> {
    let name = name.map(u16::from);
    let (mut v, mut attr) = ([0u16; 24], Default::default());
    let mut len = size_of_val(&v);
    let rt = unsafe { &*st.runtime_services };
    let s = unsafe { (rt.get_variable)(name.as_ptr(), &LOADER, &mut attr, &mut len, v.as_mut_ptr().cast()) };
    let text = v[..len.min(size_of_val(&v)) / 2].split(|&c| c == 0).next()?;
    (s == Status::SUCCESS).then(|| String::from_utf16(text).ok()).flatten()
}

const LOADER_CONF: &str = "\\loader\\loader.conf";

/// The text file at `path` beside the image `li`.
unsafe fn file(bs: &BootServices, li: &LoadedImageProtocol, path: &str) -> Option<String> {
    unsafe {
        let root = addon::root(bs, li)?;
        let mut p = Path::new();
        p.extend(ascii(path));
        let text = addon::read(bs, root, &p);
        let _ = ((*root).close)(root);
        text.and_then(|t| {
            let s = core::str::from_utf8(t).ok().map(String::from);
            efi::free_pages(bs, t.as_ptr() as *mut u8, t.len());
            s
        })
    }
}

/// Whether the menu is to show ([`loader::choose`]). psboot looks again, at all its options.
pub unsafe fn menu(st: &SystemTable, bs: &BootServices, li: &LoadedImageProtocol) -> bool {
    unsafe {
        let own = file(bs, li, "\\psboot\\config").and_then(|t| own_menu(&t));
        let conf = file(bs, li, LOADER_CONF).map(|t| Conf::parse(&t)).unwrap_or_default();
        let asked = Asked {
            menu_once: var(st, b"LoaderConfigTimeoutOneShot\0").and_then(|t| Asked::once(&t)),
            menu: var(st, b"LoaderConfigTimeout\0").and_then(|t| loader::timeout(&t)),
            ..Default::default()
        };
        loader::choose(None, own, &asked, &conf).menu != 0
    }
}

unsafe fn wanted(st: &SystemTable, bs: &BootServices, li: &LoadedImageProtocol) -> Mode {
    unsafe {
        // LoaderConfigConsoleMode: the mode the menu's keys kept.
        if let Some(n) = var(st, b"LoaderConfigConsoleMode\0").and_then(|t| number(t.encode_utf16())) {
            return Mode::Number(n);
        }
        file(bs, li, LOADER_CONF).map_or(Mode::Keep, |t| conf(&t))
    }
}

/// The screen's size, when there is one to draw on.
unsafe fn screen(bs: &BootServices) -> Option<(u32, u32)> {
    unsafe {
        let go = efi::locate::<GraphicsOutputProtocol>(bs, &GraphicsOutputProtocol::GUID)?;
        let info = (*go).mode.as_ref()?.info.as_ref()?;
        Some((info.horizontal_resolution, info.vertical_resolution))
    }
}

/// Sets the mode asked for, when one is; a mode the firmware refuses gives way to the next.
pub unsafe fn set(st: &SystemTable, bs: &BootServices, li: &LoadedImageProtocol) {
    unsafe {
        let out = st.stdout;
        let Some(state) = out.as_ref().and_then(|o| o.mode.as_ref()) else { return };
        let (max, now) = (state.max_mode, state.mode);
        let text = || {
            let (mut x, mut y) = (0, 0);
            match ((*out).query_mode)(out, now.max(0) as usize, &mut x, &mut y) {
                Status::SUCCESS => (x, y),
                _ => (80, if now == 1 { 50 } else { 25 }),
            }
        };
        let Some((mut target, direction)) = first(wanted(st, bs, li), now, max, || auto(screen(bs), text(), now, max))
        else {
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

/// Whether a key is pressed or held at the firmware's console as the stub starts, for systemd-boot's hidden menu:
/// psboot looks again once Linux has its keyboards, which on some machines come seconds late. Only a key a person
/// types counts: a serial line without a terminal reads as 0xff.
pub unsafe fn key(st: &SystemTable, bs: &BootServices) -> bool {
    let input = st.stdin;
    if input.is_null() {
        return false;
    }
    (0..5).any(|_| {
        let mut k = InputKey::default();
        let got = unsafe { ((*input).read_key_stroke)(input, &mut k) } == Status::SUCCESS;
        if !got {
            let _ = unsafe { (bs.stall)(10_000) };
        }
        got && (k.scan_code != 0 || (0x08..0x7f).contains(&k.unicode_char))
    })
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
    fn psboots_own_menu() {
        let m =
            ["psboot.wait=5\nquiet", "psboot.menu=0 a psboot.menu=5\n", "psboot.menu=5 psboot.menu=0", "psboot.menu=x"];
        assert_eq!(m.map(own_menu), [None, Some(5), Some(0), None]);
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
