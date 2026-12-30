//! Linux's side of the menu: the picture through fbdev or KMS, the terminals, event devices, the log over the boot
//! logo, and the kernel's messages off the screen.
use crate::theme;
use psboot_rt::log;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::thread::{self, JoinHandle, sleep};
use std::time::Duration;

pub(crate) mod beep;
mod device;
mod devices;
#[cfg(feature = "svg")]
pub(crate) mod draw_svg;
mod fb;
pub(crate) mod files;
mod kms;
pub(crate) mod logo;
mod pixels;
mod stdin;
mod tty;

pub(crate) use devices::{Inputs, Term};
pub use devices::{Listening, ahead, held, key_down, key_held, listen};
pub(crate) use pixels::Pixels;
pub use psboot_core::option;
pub(crate) use std::fs::File as Tty;
pub(crate) use std::time::Instant;
pub(crate) use stdin::Stdin;
pub(crate) use tty::size;

const TTY: &str = "/dev/tty0";
const CONSOLE: &str = "/dev/console";

/// The menu's modules, loading in the background.
pub struct Screen {
    loading: Option<JoinHandle<bool>>,
    up: bool,
}

/// `load` loads the screen's and the input's drivers; it returns the ones that failed.
pub fn start(load: impl FnOnce() -> Vec<String> + Send + 'static) -> Screen {
    // Kernel messages would write over the menu.
    quiet(true);
    let loading = thread::spawn(move || {
        for m in load() {
            log!("could not load {m}");
        }
        (0..50).any(|_| {
            connected() || {
                sleep(Duration::from_millis(100));
                false
            }
        })
    });
    Screen { loading: Some(loading), up: false }
}

impl Screen {
    /// Whether a TV shows the console, or it is a serial port.
    pub fn up(&mut self) -> bool {
        if let Some(t) = self.loading.take() {
            self.up = t.join().unwrap_or(false);
            if !self.up && serial() {
                log!("no screen; the boot menu on the serial console");
                self.up = true;
            } else if !self.up {
                settle();
                log!("no screen; no boot menu");
            }
        }
        self.up
    }
}

/// /dev/console is a serial port: the last console= is no virtual terminal.
pub(crate) fn serial() -> bool {
    let active = fs::read_to_string("/sys/class/tty/console/active").unwrap_or_default();
    active
        .split_whitespace()
        .last()
        .is_some_and(|c| !c.strip_prefix("tty").is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())))
}

pub(crate) static QUIET: AtomicBool = AtomicBool::new(false);

pub(crate) static POWER: OnceLock<fn()> = OnceLock::new();

/// What the power button (KEY_POWER: ACPI's or a platform driver's) does wherever the menu reads keys.
pub fn on_power(f: fn()) {
    let _ = POWER.set(f);
}

/// Drivers' kernel lines off the console too until the menu or a failure ([`quiet`]), unless psboot.quiet=0: a
/// boot logo stays.
pub fn hush() {
    if psboot_rt::hushed() && !QUIET.swap(true, Ordering::Relaxed) {
        printk(true);
    }
}

/// Kernel lines off the console while the menu has it; back on for a shell or what went wrong, and then
/// psboot's own lines too ([`psboot_rt::loud`]), on a screen that is the console's again ([`logo_log`]).
pub fn quiet(on: bool) {
    if !on {
        logo::stop();
        psboot_rt::loud();
    }
    if QUIET.swap(on, Ordering::Relaxed) != on {
        printk(on);
    }
}

/// The menu's quiet over, nothing having failed: as psboot.quiet has it ([`hush`]), the console's otherwise.
pub(crate) fn settle() {
    if !psboot_rt::hushed() {
        quiet(false);
    }
}

/// Only emergencies on the console while `quiet`; else its level as it was before.
fn printk(quiet: bool) {
    const PRINTK: &str = "/proc/sys/kernel/printk";
    static WAS: Mutex<Option<String>> = Mutex::new(None);
    let mut was = WAS.lock().unwrap_or_else(|e| e.into_inner());
    if quiet {
        if was.is_none() {
            *was = fs::read_to_string(PRINTK).ok().and_then(|l| Some(l.split_whitespace().next()?.to_string()));
        }
        let _ = fs::write(PRINTK, "1");
    } else if let Some(level) = was.take() {
        let _ = fs::write(PRINTK, level);
    }
}

pub(crate) fn connected() -> bool {
    // A console on a framebuffer; a kernel without FB_DEVICE has no /proc/fb.
    let fb = fs::read_to_string("/proc/fb");
    let drm: Vec<_> = fs::read_dir("/sys/class/drm").into_iter().flatten().flatten().map(|c| c.path()).collect();
    if drm.iter().any(|c| fs::read_to_string(c.join("status")).is_ok_and(|s| s.trim() == "connected")) {
        return fb.map_or(true, |s| !s.trim().is_empty());
    }
    // No DRM, and a framebuffer of a driver's own, not the firmware's a DRM
    // driver will take over (a browser's: unkernel's kwfb).
    let firmware = ["EFI VGA", "VESA VGA", "simple"];
    !drm.iter().any(|c| c.join("dev").exists())
        && fb.is_ok_and(|s| s.lines().any(|l| l.split_once(' ').is_some_and(|(_, n)| !firmware.contains(&n.trim()))))
}

/// The terminal for a menu or editor that may be text on the serial console, and whether there is a screen.
pub(crate) fn menu_tty() -> Option<(File, bool)> {
    let screen = connected();
    let tty = if screen { screen_tty() } else { console_tty() };
    Some((tty.ok()?, screen))
}

/// The screen's terminal: its virtual terminal, else the console, which is all a screen without virtual terminals
/// (unkernel's, a kernel without CONFIG_VT) has.
pub(crate) fn screen_tty() -> io::Result<File> {
    OpenOptions::new().write(true).open(TTY).or_else(|_| console_tty())
}

pub(crate) fn console_tty() -> io::Result<File> {
    OpenOptions::new().write(true).open(CONSOLE)
}

/// The screen for a picture: the last one's, still showing it, else /dev/fb0, else through KMS; psboot.ui=kms tries
/// KMS first, psboot.ui=fb fb0 first. None in text mode ([`theme::in_text`]), or when neither opens: the console's font
/// is one that reads on a TV.
pub(crate) fn screen(tty: &File) -> Option<Pixels> {
    if theme::in_text().is_some() {
        drop(logo::unpark());
        return in_text(tty);
    }
    if let Some(px) = logo::unpark() {
        logo::stop();
        return Some(px);
    }
    let ui = option("ui");
    let order: &[&str] = match ui.as_deref() {
        Some("kms") => &["kms", "fb"],
        Some("fb") => &["fb", "kms"],
        other => {
            // `text` until a theme was picked in the menu.
            if let Some(v) = other.filter(|v| !v.is_empty() && *v != "text") {
                log!("psboot.ui={}: not text, kms or fb", theme::shown(v));
            }
            match fb::copied() {
                // The kernel takes what is written to such an fb0 to the screen only every 50 ms.
                Some(name) => {
                    log!("fb0 is {name}'s copy: KMS first");
                    &["kms", "fb"]
                }
                None => &["fb", "kms"],
            }
        }
    };
    for how in order {
        match Pixels::open(how, tty) {
            Ok(p) => {
                // The log over the boot logo stops once the picture has the screen: no console between.
                logo::stop();
                log!("menu through {how}");
                return Some(p);
            }
            Err(e) => log!("no {how} menu: {e}"),
        }
    }
    in_text(tty)
}

fn in_text(tty: &File) -> Option<Pixels> {
    logo::stop();
    tty::big_font(tty);
    log!("menu in text, as {}'s", theme::text().name());
    None
}
