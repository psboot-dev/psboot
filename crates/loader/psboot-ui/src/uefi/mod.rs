//! The firmware's side of the menu: the picture through GOP or text on the firmware's console, which a serial line has
//! too, and the firmware's keyboard and pointers.
use crate::line::History;
use crate::theme;
use std::io;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use uefi_raw::table::boot::BootServices;
use uefi_raw::table::system::SystemTable;
use uefi_raw::{Guid, Handle, Status};

pub(crate) mod beep;
mod clock;
mod con;
#[cfg(feature = "svg")]
pub(crate) mod draw_svg;
pub(crate) mod files;
mod gop;
mod inputs;
mod seed;

pub(crate) use clock::Instant;
pub(crate) use con::{Tty, size};
pub(crate) use gop::Pixels;
pub use inputs::typed_before;
pub(crate) use inputs::{Inputs, Term};
pub(crate) use psboot_rt::kernel_option as option;
pub use seed::seed;

/// The program's, whose std has it.
fn table() -> &'static SystemTable {
    unsafe { std::os::uefi::env::system_table().cast().as_ref() }
}

fn services() -> &'static BootServices {
    unsafe { &*table().boot_services }
}

/// The handles that have the protocol `guid`.
fn handles(guid: &Guid) -> Vec<Handle> {
    let (mut n, mut all) = (0, null_mut());
    // By protocol.
    if unsafe { (services().locate_handle_buffer)(2, guid, null(), &mut n, &mut all) } != Status::SUCCESS {
        return vec![];
    }
    let found = unsafe { std::slice::from_raw_parts(all, n) }.to_vec();
    let _ = unsafe { (services().free_pool)(all.cast()) };
    found
}

fn protocol<T>(h: Handle, guid: &Guid) -> Option<*mut T> {
    let mut p = null_mut();
    let s = unsafe { (services().handle_protocol)(h, guid, &mut p) };
    (s == Status::SUCCESS && !p.is_null()).then_some(p.cast())
}

/// Whether the menu is a picture.
fn pictured() -> bool {
    gop::there() && theme::in_text().is_none()
}

/// Whether there is something to show the menu on.
pub(crate) fn connected() -> bool {
    gop::there() || con::there()
}

pub(crate) fn menu_tty() -> Option<(Tty, bool)> {
    connected().then(|| (Tty::new(), gop::there()))
}

pub(crate) fn screen_tty() -> io::Result<Tty> {
    Ok(Tty::new())
}

pub(crate) fn console_tty() -> io::Result<Tty> {
    Err(io::ErrorKind::Unsupported.into())
}

pub(crate) fn serial() -> bool {
    false
}

pub(crate) fn screen(_: &Tty) -> Option<Pixels> {
    pictured().then(Pixels::open).flatten()
}

pub(crate) static QUIET: AtomicBool = AtomicBool::new(false);

pub fn quiet(on: bool) {
    QUIET.store(on, Ordering::Relaxed);
}

pub(crate) fn settle() {}

/// No stdin.
#[derive(Default)]
pub(crate) struct Stdin;

impl Stdin {
    pub(crate) fn is_tty() -> bool {
        false
    }

    pub(crate) fn line(
        &mut self,
        _: &str,
        _: &str,
        _: bool,
        _: &mut History,
        _: &dyn Fn(&str) -> Vec<String>,
    ) -> Option<String> {
        None
    }

    pub(crate) fn piped(_: &str) -> Option<String> {
        None
    }
}

/// No log over a boot logo: the last picture stays until the kernel that boots draws.
pub(crate) mod logo {
    use super::Pixels;
    use crate::turn::Turn;

    pub(crate) fn on() -> bool {
        false
    }
    pub(crate) fn park(_: Pixels, _: Turn) {}
    pub(crate) fn stop() {}
}
