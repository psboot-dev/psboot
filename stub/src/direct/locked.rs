//! LUKS volumes, as psboot's Linux has them where that is not there: a passphrase opens one, and what is in it boots as
//! from any other partition.
use super::menu::{TITLE, WATCHDOG, ready};
use super::{Why, all, given};
use crate::asks::Asks;
use crate::fs::crypt::{self, Came};
use crate::key::has_keyboard;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::ptr::null;
use psboot_formats::uki::LINUX;
use psboot_luks::{Header, Secret};
use psboot_ui as ui;
use uefi_raw::Handle;
use uefi_raw::protocol::loaded_image::LoadedImageProtocol;
use uefi_raw::table::boot::BootServices;
use uefi_raw::table::system::SystemTable;

/// Asks for a passphrase until one of the volumes opens with it: whether one did. `picked` in the menu, Esc goes back
/// there; else the boot goes on without them.
pub(super) unsafe fn unlock(bs: &BootServices, picked: bool) -> bool {
    let locked = crypt::locked(bs);
    let name = |(_, h): &(Handle, Header)| if h.label.is_empty() { h.uuid.clone() } else { h.label.clone() };
    let names: Vec<String> = locked.iter().map(name).collect();
    if names.is_empty() {
        ui::tell(TITLE, "No volume that opens here", "");
        return false;
    }
    let label = format!("Passphrase for {}", names.join(", "));
    psboot_rt::log!("{label}?");
    let mut note = String::new();
    for _ in 0..3 {
        let ask = if picked { ui::secret } else { ui::secret_or_skip };
        let Some(pass) = ask(TITLE, &label, &note) else { return false };
        let pass = Secret::new(pass.into_bytes());
        drop(ui::busy(TITLE, "Trying the passphrase", "This may take some seconds."));
        let (mut opened, mut why) = (false, None);
        for ((dev, header), name) in locked.iter().zip(&names) {
            match unsafe { crypt::unlock(bs, *dev, header, &pass) } {
                Ok(Came::Open) => {
                    psboot_rt::log!("{name} is open");
                    opened = true;
                }
                Ok(Came::Wrong) => {}
                Ok(Came::Unread) => {
                    why = Some(format!("What is in {name} only psboot's Linux reads: it needs {LINUX}."))
                }
                Err(e) => why = Some(format!("{name}: {e}")),
            }
        }
        if opened {
            return true;
        }
        if let Some(why) = why {
            ui::tell(TITLE, "No volume opened", &why);
            return false;
        }
        psboot_rt::log!("wrong passphrase");
        note = "Wrong passphrase".into();
    }
    ui::tell(TITLE, "No volume opened with that passphrase", "");
    false
}

/// [`unlock`] before a boot that has nothing else to start.
pub(super) unsafe fn before(st: &SystemTable, bs: &BootServices, li: &LoadedImageProtocol, asks: &Asks) {
    if crypt::locked(bs).is_empty() {
        return;
    }
    let all: Result<_, Why> = unsafe { all::all(bs, &given(bs, li, asks), None, true) };
    if !all.is_ok_and(|all| all.on.is_empty()) || !has_keyboard(st, bs) {
        return;
    }
    let _ = unsafe { (bs.set_watchdog_timer)(0, WATCHDOG.1, 0, null()) };
    ready(asks);
    unsafe { unlock(bs, false) };
}
