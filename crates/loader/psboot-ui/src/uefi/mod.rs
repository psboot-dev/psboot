//! The firmware's side of the menu: the picture through GOP, the firmware's keyboard and pointers. Without a screen
//! there is no menu here, and nothing is said in text: psboot's Linux has those.
use crate::line::History;
use std::io;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use uefi_raw::table::boot::BootServices;
use uefi_raw::table::system::SystemTable;
use uefi_raw::{Guid, Handle, Status};

mod clock;
pub(crate) mod files;
mod gop;
mod inputs;
mod seed;

pub(crate) use clock::Instant;
pub(crate) use gop::{Pixels, connected};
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

/// No terminal.
pub(crate) struct Tty;

impl io::Write for Tty {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        Ok(b.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

pub(crate) fn size(_: &Tty) -> (usize, usize) {
    (25, 80)
}

pub(crate) fn menu_tty() -> Option<(Tty, bool)> {
    connected().then_some((Tty, true))
}

pub(crate) fn screen_tty() -> io::Result<Tty> {
    Ok(Tty)
}

pub(crate) fn console_tty() -> io::Result<Tty> {
    Err(io::ErrorKind::Unsupported.into())
}

pub(crate) fn serial() -> bool {
    false
}

pub(crate) fn screen(_: &Tty) -> Option<Pixels> {
    Pixels::open()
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

/// No speaker.
pub(crate) mod beep {
    pub(crate) fn beep(_: usize) {}
    pub(crate) fn stop() {}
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

/// An SVG icon from a disk is a letter: nothing limits here how long one takes to draw, and in how much memory.
pub(crate) mod disk_svg {
    pub(crate) fn png(_: &[u8]) -> Option<std::sync::Arc<[u8]>> {
        None
    }
}
