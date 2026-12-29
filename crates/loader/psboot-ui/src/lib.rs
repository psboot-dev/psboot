//! The boot menu: a picture on the screen, else text on the console; input from keyboards, pads, pointers and the
//! serial console. What it takes from the system it runs on is in [`linux`].
#![allow(clippy::too_many_arguments)]
pub use psboot_formats::look::Look;

mod bind;
mod dialogs;
mod evdev;
mod frame;
mod gfx;
mod icons;
mod input;
pub mod keymap;
mod line;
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

pub use bind::{Hot, keys};
pub use dialogs::{Busy, busy, confirm, confirm_to, read, show, tell};
pub use linux::beep::beeps;
pub use linux::logo::{entry as logo_entry, now as logo_log_now, start as logo_log};
use linux::{
    Inputs, Instant, Pixels, QUIET, Stdin, Term, Tty, beep, connected, console_tty, disk_svg, logo, menu_tty, option,
    screen, screen_tty, serial, settle, size,
};
pub use linux::{Listening, Screen, held, hush, key_down, key_held, listen, on_power, quiet, start};
pub use menu::{Bar, Choice, Item, Menu, Os, Role, Typed, choose, leave, let_go};
pub use typing::{Console, Edited, ask, edit, edit_entry, secret, secret_or_skip};

/// The themes installed, and the one the menu uses.
pub mod themes {
    pub use crate::theme::{FILE, Installed, MAX, current, installed, installed_in, name_ok, pick, shown};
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
