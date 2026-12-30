//! The boot menu: a picture on the screen, else text on the console; input from keyboards, pads, pointers and the
//! serial console. What it takes from what it runs on is
//! in `linux`, and in `uefi` for a program of the firmware.
#![allow(clippy::too_many_arguments)]
// std::os::uefi; and what only Linux has input or a console for.
#![cfg_attr(target_os = "uefi", feature(uefi_std), allow(dead_code))]
#![cfg_attr(all(target_os = "uefi", target_arch = "x86_64"), feature(rt, update_panic_count))]
pub use psboot_formats::look::Look;

mod bind;
mod dialogs;
mod disk_svg;
mod entries;
mod evdev;
mod frame;
mod gfx;
mod icons;
mod input;
pub mod keymap;
mod line;
#[cfg(target_os = "linux")]
mod linux;
mod menu;
mod osk;
mod out;
pub mod pad;
mod pointer;
mod render;
mod styled;
mod theme;
mod tree;
mod turn;
mod typing;
#[cfg(target_os = "uefi")]
mod uefi;
#[cfg(any(target_os = "uefi", test))]
mod vt;

pub use bind::{Hot, keys};
pub use dialogs::{Busy, busy, confirm, confirm_to, read, show, tell};
pub use entries::{Group, Keys, Listed, grouped, kind, power_role, shortcut, typed_key};
#[cfg(target_os = "linux")]
use linux as sys;
#[cfg(target_os = "linux")]
pub use linux::{
    Listening, Screen, ahead, beep::beeps, held, hush, key_down, key_held, listen, logo::entry as logo_entry,
    logo::now as logo_log_now, logo::start as logo_log, on_power, start,
};
#[cfg(target_os = "uefi")]
use uefi as sys;
#[cfg(target_os = "uefi")]
pub use uefi::{beep::beeps, seed, typed_before};

pub use sys::quiet;
use sys::{
    Inputs, Instant, Pixels, QUIET, Stdin, Term, Tty, beep, connected, console_tty, files, logo, menu_tty, option,
    screen, screen_tty, serial, settle, size,
};

pub use menu::{Bar, Choice, Drive, Item, Menu, Os, Part, PartKind, Pick, Role, Steps, Typed, choose, leave, let_go};
pub use typing::{Console, Edited, ask, edit, edit_entry, secret, secret_or_skip};

/// The themes installed, and the one the menu uses.
pub mod themes {
    pub use crate::theme::{
        FILE, Installed, MAX, Text, current, in_text, installed, installed_in, name_ok, pick, pick_text, shown,
    };
}

/// The colours of icons that are no entry's.
pub mod accent {
    /// psboot's own: Advanced, power, the command line.
    pub const SYSTEM: u32 = 0x6b7280;
    /// Devices and what plugins bring: Bluetooth, Wi-Fi, disks.
    pub const DEVICE: u32 = 0x2463b5;
    /// The wired network and its entries.
    pub const NETWORK: u32 = 0x2f7d6d;
}
